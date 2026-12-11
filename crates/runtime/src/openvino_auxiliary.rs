//! Opt-in native OpenVINO auxiliary IR adapter, not production admission.
//! A direct-child capture does not prove physical device identity or cleanup.
use crate::accelerator::{Backend, Device, Digest, Format, Key};
use crate::auxiliary_task::{Output, Prepared};
use crate::native_probe::{Helper, err, reviewed_file};
use crate::openvino_probe::{Family, device_family};
use sha2::{Digest as Hash, Sha256};
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

const MAX_ELEMENTS: usize = 4096;
const MAX_CAPTURE: usize = 64 * 1024;
const MAX_XML: u64 = 64 * 1024 * 1024;
const MAX_BIN: u64 = 4 * 1024 * 1024 * 1024;

/// Fixed layout: named i64 inputs, static rank two, already-pooled f32 output.
pub fn adapter_options() -> Digest {
    Sha256::digest(b"rustollama:openvino-aux-ir:static-i64-ids-mask:f32-row-output:v1").into()
}

/// Bind the native helper and exact build, not the SDK libraries or driver.
pub fn runtime_identity(helper: Digest, build: &str) -> Digest {
    let mut hash = Sha256::new();
    hash.update(b"rustollama:openvino-aux-runtime:v1\0");
    hash.update(helper);
    hash.update(build.as_bytes());
    hash.finalize().into()
}

fn hex(digest: Digest) -> String {
    format!("{:x}", sha2::digest::Output::<Sha256>::from(digest))
}

fn path_arg<'a>(path: &'a Path, extension: &str) -> io::Result<&'a str> {
    let raw = path.to_str().ok_or_else(|| err("non-ASCII IR path"))?;
    if raw.len() > 4096
        || !raw.bytes().all(|b| (32..127).contains(&b))
        || path.extension() != Some(OsStr::new(extension))
    {
        return Err(err("invalid reviewed IR path"));
    }
    Ok(raw)
}

pub struct ReviewedModel {
    xml: PathBuf,
    bin: PathBuf,
    xml_digest: Digest,
    bin_digest: Digest,
    digest: Digest,
}

impl ReviewedModel {
    pub fn new(xml: &OsStr, x: &OsStr, bin: &OsStr, b: &OsStr) -> io::Result<Self> {
        let (xml, xml_digest) = reviewed_file(xml, x, 1..=MAX_XML)?;
        let (bin, bin_digest) = reviewed_file(bin, b, 0..=MAX_BIN)?;
        path_arg(&xml, "xml")?;
        path_arg(&bin, "bin")?;
        let mut hash = Sha256::new();
        hash.update(b"rustollama:openvino-ir:v1\0");
        hash.update(xml_digest);
        hash.update(bin_digest);
        Ok(Self {
            xml,
            bin,
            xml_digest,
            bin_digest,
            digest: hash.finalize().into(),
        })
    }

    pub fn digest(&self) -> Digest {
        self.digest
    }

    fn recheck(&self) -> io::Result<()> {
        // Detect ordinary changes, not malicious swaps during SDK reads.
        for (path, digest, range) in [
            (&self.xml, self.xml_digest, 1..=MAX_XML),
            (&self.bin, self.bin_digest, 0..=MAX_BIN),
        ] {
            let expected = hex(digest);
            let (current, _) = reviewed_file(path.as_os_str(), OsStr::new(&expected), range)?;
            if current.as_path() != path.as_path() {
                return Err(err("reviewed IR path changed"));
            }
        }
        Ok(())
    }
}

fn encode(prepared: &Prepared) -> io::Result<Vec<u8>> {
    let (rows, columns) = prepared.shape();
    let width = prepared.output_width();
    if rows * columns > MAX_ELEMENTS || rows * width > MAX_ELEMENTS {
        return Err(err("auxiliary native tensor limit"));
    }
    let mut bytes = Vec::with_capacity(16 + rows * columns * 5);
    bytes.extend_from_slice(b"OVA1");
    for value in [rows, columns, width] {
        let value = u32::try_from(value).map_err(|_| err("auxiliary dimension limit"))?;
        bytes.extend_from_slice(&value.to_be_bytes());
    }
    for token in prepared.tokens() {
        bytes.extend_from_slice(&token.to_be_bytes());
    }
    bytes.extend_from_slice(prepared.attention_mask());
    Ok(bytes)
}

#[derive(Debug)]
pub struct Run {
    pub output: Output,
    pub capture_sha256: Digest,
    pub read_ns: u64,
    pub compile_ns: u64,
    pub infer_ns: u64,
}

fn positive(s: &str) -> io::Result<u64> {
    if s.is_empty() || s.len() > 20 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(err("invalid auxiliary capture number"));
    }
    s.parse::<u64>()
        .ok()
        .filter(|&value| value != 0)
        .ok_or_else(|| err("invalid auxiliary capture number"))
}

fn lower_hex(s: &str) -> bool {
    s.bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

fn decode(
    raw: &[u8],
    prepared: &Prepared,
    key: Key,
    device: &str,
    build: &str,
) -> io::Result<Run> {
    use std::fmt::Write as _;
    if raw.len() > MAX_CAPTURE {
        return Err(err("auxiliary capture limit"));
    }
    let text = std::str::from_utf8(raw).map_err(|_| err("invalid auxiliary capture"))?;
    if !text.ends_with('\n') {
        return Err(err("truncated auxiliary capture"));
    }
    let mut lines = text.lines();
    let fields: Vec<_> = lines.next().unwrap_or("").split('\t').collect();
    let ["OVA1", version, effective, rows, width, read, compile, infer] = fields.as_slice() else {
        return Err(err("invalid auxiliary capture header"));
    };
    let mut expected_version = String::with_capacity(build.len() * 2);
    for byte in build.bytes() {
        write!(&mut expected_version, "{byte:02x}").map_err(|_| err("invalid build"))?;
    }
    let (expected_rows, _) = prepared.shape();
    let expected_width = prepared.output_width();
    if *effective != device
        || *version != expected_version
        || positive(rows)? != expected_rows as u64
        || positive(width)? != expected_width as u64
        || expected_rows * expected_width > MAX_ELEMENTS
    {
        return Err(err("auxiliary capture identity or shape mismatch"));
    }
    let values = lines.next().ok_or_else(|| err("missing auxiliary values"))?;
    if values.len() != expected_rows * expected_width * 8
        || !lower_hex(values)
        || lines.next() != Some("END")
        || lines.next().is_some()
    {
        return Err(err("invalid auxiliary capture body"));
    }
    let mut output = Vec::with_capacity(expected_rows * expected_width);
    for offset in (0..values.len()).step_by(8) {
        let word = u32::from_str_radix(&values[offset..offset + 8], 16)
            .map_err(|_| err("invalid auxiliary value"))?;
        output.push(f32::from_bits(word));
    }
    let output = prepared
        .finish(key, &output)
        .map_err(|_| err("invalid auxiliary output"))?;
    Ok(Run {
        output,
        capture_sha256: Sha256::digest(raw).into(),
        read_ns: positive(read)?,
        compile_ns: positive(compile)?,
        infer_ns: positive(infer)?,
    })
}

/// Explicit lab invocation. Caller must authenticate physical device review,
/// acquire external admission and keep model, helper and SDK immutable.
/// No automatic fallback or physical cleanup claim.
pub async fn infer(
    helper: &Helper,
    model: &ReviewedModel,
    prepared: &Prepared,
    key: Key,
    device: &str,
    build: &str,
) -> io::Result<Run> {
    prepared.check_key(key).map_err(|_| err("auxiliary key mismatch"))?;
    let spec = prepared.model_spec();
    let family = device_family(device).map_err(|_| err("invalid exact device"))?;
    if key.backend != Backend::OpenVinoGenAi
        || key.format != Format::OpenVinoIr
        || key.model != model.digest()
        || spec.adapter_options != adapter_options()
        || build.is_empty()
        || build.len() > 512
        || build.chars().any(char::is_control)
        || key.runtime != runtime_identity(helper.digest(), build)
        || !matches!(
            (key.device, family),
            (Device::Cpu, Family::Cpu)
                | (Device::IntelArc, Family::Gpu)
                | (Device::IntelNpu, Family::Npu)
        )
    {
        return Err(err("auxiliary adapter review mismatch"));
    }
    let input = encode(prepared)?;
    model.recheck()?;
    let helper_sha = hex(helper.digest());
    reviewed_file(
        helper.executable().as_os_str(),
        OsStr::new(&helper_sha),
        1..=1024 * 1024 * 1024,
    )?;
    let raw = helper
        .capture_with_input(
            &[
                "aux-ir",
                device,
                path_arg(&model.xml, "xml")?,
                path_arg(&model.bin, "bin")?,
            ],
            MAX_CAPTURE,
            Some(&input),
        )
        .await?;
    model.recheck()?;
    reviewed_file(
        helper.executable().as_os_str(),
        OsStr::new(&helper_sha),
        1..=1024 * 1024 * 1024,
    )?;
    decode(&raw, prepared, key, device, build)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::accelerator::Task;
    use crate::auxiliary_task::{Decision, ModelSpec, OutputSpec};

    fn fixture() -> (Prepared, Key) {
        let spec = ModelSpec {
            model: [1; 32],
            source: [2; 32],
            conversion: [3; 32],
            precision: [4; 32],
            tokenizer: [5; 32],
            provenance: [6; 32],
            adapter_options: adapter_options(),
            format: Format::OpenVinoIr,
            vocabulary: 100,
            max_tokens: 8,
            pad_token: 0,
            output: OutputSpec::Classification { classes: 2 },
        };
        let key = Key {
            node: 1,
            device_id: [7; 32],
            device: Device::IntelNpu,
            backend: Backend::OpenVinoGenAi,
            format: Format::OpenVinoIr,
            model: spec.model,
            runtime: runtime_identity([8; 32], "v1"),
            driver: [9; 32],
            configuration: spec.configuration().unwrap(),
            task: Task::Classification,
        };
        (Prepared::new(spec, key, &[&[1, 2], &[3]]).unwrap(), key)
    }

    #[test]
    fn wire_preserves_tokens_masks_and_dimensions() {
        let (prepared, _) = fixture();
        let data = encode(&prepared).unwrap();
        assert_eq!(&data[..16], b"OVA1\0\0\0\x02\0\0\0\x02\0\0\0\x02");
        assert_eq!(&data[16..32], &[0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0, 0]);
        assert_eq!(&data[32..], &[1, 1, 1, 0]);
    }

    #[test]
    fn exact_output_decodes_and_classifies() {
        let (prepared, key) = fixture();
        let raw = b"OVA1\t7631\tNPU\t2\t2\t1\t2\t3\n3f800000000000000000000040000000\nEND\n";
        let result = decode(raw, &prepared, key, "NPU", "v1").unwrap();
        assert_eq!(result.infer_ns, 3);
        assert_eq!(result.output.decision(), &Decision::Classes(vec![0, 1]));
    }

    #[test]
    fn malformed_wrong_device_and_nonfinite_outputs_rejected() {
        let (prepared, key) = fixture();
        let raw = "OVA1\t7631\tNPU\t2\t2\t1\t2\t3\n3f800000000000000000000040000000\nEND\n";
        for bad in [
            raw.replace("NPU", "CPU"),
            raw.replace("7631", "7632"),
            raw.replace("3f800000", "7fc00000"),
            raw.replace("END\n", ""),
            format!("{raw}extra\n"),
        ] {
            assert!(decode(bad.as_bytes(), &prepared, key, "NPU", "v1").is_err());
        }
    }
}
