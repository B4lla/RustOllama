//! Persistent, explicitly reviewed static-IR cache, separate from product routing.
use super::ir::Model;
use ai_runtime::accelerator::Digest as Hash;
use ai_runtime::artifact_cache::{
    self as cache, Cache, Expected, Insert, Key, Limits, Namespace, NativeOvKey, Space,
};
use ai_runtime::native_probe::{Helper, arg, err, publish};
use ai_runtime::openvino_probe::{self, Capture, Kind, Run};
use sha2::{Digest, Sha256};
use std::ffi::OsStr;
use std::io::{self, Read as _};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

const LIMITS: Limits = Limits {
    max_entry_bytes: openvino_probe::MAX_COMPILED_BLOB_BYTES,
    max_total_bytes: 256 * 1024 * 1024,
    max_entries: 32,
};
const MAX_PACKET: usize =
    openvino_probe::MAX_CAPTURE_BYTES + openvino_probe::MAX_COMPILED_BLOB_BYTES as usize + 128;

fn digest(bytes: &[u8]) -> Hash {
    Sha256::digest(bytes).into()
}

fn hex(hash: Hash) -> String {
    format!("{:x}", sha2::digest::Output::<Sha256>::from(hash))
}

fn hash(raw: &str) -> io::Result<Hash> {
    if raw.len() != 64
        || !raw
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    {
        return Err(err("cache requires reviewed lowercase SHA-256"));
    }
    let mut result = [0; 32];
    for (i, b) in result.iter_mut().enumerate() {
        *b = u8::from_str_radix(&raw[2 * i..2 * i + 2], 16)
            .map_err(|_| err("invalid cache digest"))?;
    }
    if result == [0; 32] {
        return Err(err("zero cache digest"));
    }
    Ok(result)
}

fn positive(raw: &str) -> io::Result<u64> {
    if raw.is_empty() || raw.len() > 20 || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(err("invalid cache integer"));
    }
    raw.parse::<u64>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| err("invalid cache integer"))
}

fn now() -> io::Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .map_err(|_| err("invalid cache clock"))
}

fn cache_err(e: cache::Error) -> io::Error {
    io::Error::other(e)
}

#[derive(Clone, Copy)]
pub struct Receipt {
    id: Hash,
    bytes: u64,
    blob: Hash,
    output: Hash,
}

impl Receipt {
    pub fn parse(raw: &OsStr) -> io::Result<Self> {
        let raw = arg(raw)?;
        if raw.len() > 256 {
            return Err(err("invalid cache receipt"));
        }
        let fields: Vec<_> = raw.split(':').collect();
        let ["OVK1", id, bytes, blob, output] = fields.as_slice() else {
            return Err(err("invalid cache receipt"));
        };
        let bytes = positive(bytes)?;
        if bytes > LIMITS.max_entry_bytes {
            return Err(err("cache receipt exceeds limits"));
        }
        Ok(Self {
            id: hash(id)?,
            bytes,
            blob: hash(blob)?,
            output: hash(output)?,
        })
    }

    fn wire(self) -> String {
        format!(
            "OVK1:{}:{}:{}:{}",
            hex(self.id),
            self.bytes,
            hex(self.blob),
            hex(self.output)
        )
    }

    fn expected(self) -> Expected {
        let mut h = Sha256::new();
        h.update(b"rustollama:openvino-reviewed-cache:v1\0");
        h.update(self.id);
        h.update(self.output);
        Expected {
            bytes: self.bytes,
            sha256: self.blob,
            provenance: h.finalize().into(),
        }
    }
}

pub struct Profile<'a> {
    root: &'a Path,
    space: Space,
    device: &'a str,
    device_review: Hash,
    driver_review: Hash,
}

impl<'a> Profile<'a> {
    pub fn parse(
        device: &'a OsStr,
        root: &'a OsStr,
        scope: &OsStr,
        node: &OsStr,
        hw: &OsStr,
        driver: &OsStr,
    ) -> io::Result<Self> {
        let device = arg(device)?;
        openvino_probe::device_family(device).map_err(|_| err("invalid exact device"))?;
        let root = Path::new(root);
        if !root.is_absolute() {
            return Err(err("absolute private cache directory required"));
        }
        Ok(Self {
            root,
            device,
            space: Space {
                namespace: Namespace::OpenVinoCompiled,
                scope: hash(arg(scope)?)?,
                node: positive(arg(node)?)?,
            },
            device_review: hash(arg(hw)?)?,
            driver_review: hash(arg(driver)?)?,
        })
    }

    fn key(&self, helper: &Helper, model: &Model, build: &str) -> Key {
        Key::NativeOpenVino(NativeOvKey {
            model: model.digest(),
            helper: helper.digest(),
            build: digest(build.as_bytes()),
            exact_device: digest(self.device.as_bytes()),
            device_review: self.device_review,
            driver_review: self.driver_review,
            configuration: digest(
                b"openvino-native-ir-static-f32,default-compile-properties,deterministic-input-v1",
            ),
        })
    }

    pub async fn store(&self, helper: &Helper, model: &Model, build: &str) -> io::Result<()> {
        let key = self.key(helper, model, build);
        let id = cache::identity(self.space, key).map_err(cache_err)?;
        let (xml, bin) = model.paths()?;
        let packet = helper
            .capture(&["ir-cache-export", self.device, xml, bin], MAX_PACKET)
            .await?;
        let (run_data, blob) = export_packet(&packet)?;
        let fresh = exact_run(run_data, self.device, build)?;
        let output = fingerprint(&fresh);
        // Verify a separate native process accepts the freshly produced blob
        // before any publication. A failed import creates no new artifact.
        let imported = self.import(helper, build, blob).await?;
        if fingerprint(&imported) != output {
            return Err(err("imported output differs from fresh compilation"));
        }
        let receipt = Receipt {
            id,
            bytes: blob.len() as u64,
            blob: digest(blob),
            output,
        };
        let mut store = match self.root.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                Cache::initialize(self.root, self.space, LIMITS)
            }
            Err(e) => return Err(e),
            Ok(_) => Cache::open(self.root, self.space, LIMITS),
        }
        .map_err(cache_err)?;
        let state = match store
            .insert(key, receipt.expected(), now()?, blob, |_| true)
            .map_err(cache_err)?
        {
            Insert::Published(_) => "published",
            Insert::Existing(_) => "already_verified",
        };
        let line = format!(
            "OVS1\t{state}\t{}\tcompile_ns={}\timport_ns={}\n",
            receipt.wire(),
            fresh.compile_ns(),
            imported.compile_ns()
        );
        publish(line.as_bytes())
    }

    pub async fn load(
        &self,
        helper: &Helper,
        model: &Model,
        build: &str,
        max_age: &OsStr,
        receipt: Receipt,
    ) -> io::Result<()> {
        let key = self.key(helper, model, build);
        if cache::identity(self.space, key).map_err(cache_err)? != receipt.id {
            return Err(err(
                "cache receipt does not match model, build, node or reviewed device/driver",
            ));
        }
        let mut store = Cache::open(self.root, self.space, LIMITS).map_err(cache_err)?;
        let Some(mut item) = store
            .lookup(key, receipt.expected(), now()?, positive(arg(max_age)?)?)
            .map_err(cache_err)?
        else {
            return Err(err("reviewed compiled artifact missing"));
        };
        let mut bytes = Vec::with_capacity(receipt.bytes as usize);
        item.read_to_end(&mut bytes)?;
        if bytes.len() as u64 != receipt.bytes || digest(&bytes) != receipt.blob {
            return Err(err("reviewed compiled artifact changed"));
        }
        // Keep the cache/reader lease through import; never try a fresh compile as fallback.
        let imported = self.import(helper, build, &bytes).await;
        drop(item);
        let imported = imported?;
        if fingerprint(&imported) != receipt.output {
            return Err(err("imported output does not match the reviewed receipt"));
        }
        publish(
            format!(
                "OVH1\t{}\tcompiled_bytes={}\timport_ns={}\tmedian_ns={}\n",
                self.device,
                receipt.bytes,
                imported.compile_ns(),
                imported.median_ns()
            )
            .as_bytes(),
        )
    }

    async fn import(&self, helper: &Helper, build: &str, blob: &[u8]) -> io::Result<Run> {
        let data = helper
            .capture_with_input(
                &["ir-cache-import", self.device],
                openvino_probe::MAX_CAPTURE_BYTES,
                Some(blob),
            )
            .await?;
        exact_run(&data, self.device, build)
    }
}

fn export_packet(data: &[u8]) -> io::Result<(&[u8], &[u8])> {
    let end = data
        .iter()
        .take(128)
        .position(|b| *b == b'\n')
        .ok_or_else(|| err("invalid native export header"))?;
    let header =
        std::str::from_utf8(&data[..end]).map_err(|_| err("invalid native export header"))?;
    let fields: Vec<_> = header.split('\t').collect();
    let ["OVX1", capture, blob] = fields.as_slice() else {
        return Err(err("invalid native export header"));
    };
    let capture = positive(capture)?;
    let blob = positive(blob)?;
    let data = &data[end + 1..];
    if capture > openvino_probe::MAX_CAPTURE_BYTES as u64
        || blob > LIMITS.max_entry_bytes
        || capture + blob != data.len() as u64
    {
        return Err(err("native export length does not match bounded packet"));
    }
    Ok(data.split_at(capture as usize))
}

fn exact_run(data: &[u8], device: &str, build: &str) -> io::Result<Run> {
    match openvino_probe::parse(data).map_err(|_| err("invalid cache OVP1 capture"))? {
        Capture::Run(run)
            if run.kind() == Kind::Ir && run.runtime_build() == build && run.device() == device =>
        {
            Ok(run)
        }
        _ => Err(err(
            "cache capture does not match reviewed device and build",
        )),
    }
}

fn fingerprint(run: &Run) -> Hash {
    // All lengths are small and checked by the parser. Hash static shapes and
    // raw float bits in trial order, not device timings or text representations.
    let mut h = Sha256::new();
    h.update(b"rustollama:openvino-ir-exact-output:v1\0");
    for dims in [run.input_shape(), run.output_shape()] {
        h.update((dims.len() as u64).to_be_bytes());
        for d in dims {
            h.update((*d as u64).to_be_bytes());
        }
    }
    for trial in run.trials() {
        for v in &trial.outputs {
            h.update(v.to_bits().to_be_bytes());
        }
    }
    h.finalize().into()
}
