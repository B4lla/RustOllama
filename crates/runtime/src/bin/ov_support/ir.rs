//! Local reviewed OpenVINO IR diagnostics with an explicit CPU reference.
use ai_runtime::accelerator::Digest as Hash;
use ai_runtime::native_probe::{Helper, arg, err, publish, reviewed_file};
use ai_runtime::openvino_probe::{self, Binding, Capture, Family, Kind, Run, Tolerance};
use sha2::{Digest, Sha256};
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

const MAX_XML: u64 = 64 * 1024 * 1024;
const MAX_BIN: u64 = 4 * 1024 * 1024 * 1024;

pub struct Model {
    xml: PathBuf,
    bin: PathBuf,
    digest: Hash,
}

impl Model {
    pub fn reviewed(
        xml: &OsStr,
        xml_sha: &OsStr,
        bin: &OsStr,
        bin_sha: &OsStr,
    ) -> io::Result<Self> {
        let (xml, x) = reviewed_file(xml, xml_sha, 1..=MAX_XML)?;
        let (bin, b) = reviewed_file(bin, bin_sha, 0..=MAX_BIN)?;
        path_arg(&xml, "xml")?;
        path_arg(&bin, "bin")?;
        let mut h = Sha256::new();
        h.update(b"rustollama:openvino-ir:v1\0");
        h.update(x);
        h.update(b);
        Ok(Self {
            xml,
            bin,
            digest: h.finalize().into(),
        })
    }

    pub fn digest(&self) -> Hash {
        self.digest
    }

    pub fn paths(&self) -> io::Result<(&str, &str)> {
        Ok((path_arg(&self.xml, "xml")?, path_arg(&self.bin, "bin")?))
    }

    async fn run(&self, helper: &Helper, build: &str, device: &str) -> io::Result<(Run, Vec<u8>)> {
        let data = helper
            .capture(
                &[
                    "ir",
                    device,
                    path_arg(&self.xml, "xml")?,
                    path_arg(&self.bin, "bin")?,
                ],
                openvino_probe::MAX_CAPTURE_BYTES,
            )
            .await?;
        let capture = openvino_probe::parse(&data).map_err(|_| err("invalid OVP1 capture"))?;
        match capture {
            Capture::Run(run)
                if run.kind() == Kind::Ir
                    && run.runtime_build() == build
                    && run.device() == device =>
            {
                Ok((run, data))
            }
            _ => Err(err(
                "IR capture does not match request or reviewed runtime build",
            )),
        }
    }

    pub async fn capture(&self, helper: &Helper, build: &str, device: &str) -> io::Result<()> {
        let (_, data) = self.run(helper, build, device).await?;
        publish(&data)
    }

    pub async fn roundtrip(
        &self,
        helper: &Helper,
        build: &str,
        device: &str,
        policy: Tolerance,
    ) -> io::Result<()> {
        let data = helper
            .capture(
                &[
                    "ir-roundtrip",
                    device,
                    path_arg(&self.xml, "xml")?,
                    path_arg(&self.bin, "bin")?,
                ],
                openvino_probe::MAX_ROUNDTRIP_BYTES,
            )
            .await?;
        let observed = openvino_probe::parse_roundtrip(&data)
            .map_err(|_| err("invalid compiled IR roundtrip"))?;
        let result = observed
            .compare(device, build, policy)
            .map_err(|_| err("roundtrip does not match reviewed device, build or tolerance"))?;
        if result.mismatches != 0 {
            return Err(err("roundtrip exceeded reviewed tolerance"));
        }
        let summary = format!(
            "OVC1\t{device}\tmodel_sha256={:x}\thelper_sha256={:x}\tcompiled_bytes={}\tcompile_ns={}\texport_ns={}\timport_ns={}\tfresh_median_ns={}\timported_median_ns={}\tabs={}\trel={}\tvalues={}\tmax_abs_error={}\n",
            sha2::digest::Output::<Sha256>::from(self.digest),
            sha2::digest::Output::<Sha256>::from(helper.digest()),
            observed.blob_bytes(),
            observed.fresh().compile_ns(),
            observed.export_ns(),
            observed.imported().compile_ns(),
            result.baseline_median_ns,
            result.candidate_median_ns,
            policy.absolute,
            policy.relative,
            result.compared_values,
            result.max_absolute_error,
        );
        publish(summary.as_bytes())
    }

    pub async fn compare(
        &self,
        helper: &Helper,
        build: &str,
        device: &str,
        policy: Tolerance,
    ) -> io::Result<()> {
        let (cpu, cpu_data) = self.run(helper, build, "CPU").await?;
        let (candidate, candidate_data) = self.run(helper, build, device).await?;
        let bind = |bytes: &[u8]| Binding {
            model: self.digest,
            probe: helper.digest(),
            artifact: Sha256::digest(bytes).into(),
        };
        let report = openvino_probe::compare_cpu(
            &cpu,
            bind(&cpu_data),
            &candidate,
            bind(&candidate_data),
            policy,
        )
        .map_err(|_| err("IR outputs are not comparable"))?;
        if report.mismatches != 0 {
            return Err(err("IR comparison exceeded reviewed tolerance"));
        }

        // Reproducible diagnostic summary, not an attestation of model quality.
        let summary = format!(
            "OVI1\t{device}\tmodel_sha256={:x}\tprobe_sha256={:x}\tcpu_capture_sha256={:x}\tcandidate_capture_sha256={:x}\tabs={}\trel={}\tvalues={}\tmax_abs_error={}\tCPU_median_ns={}\tcandidate_median_ns={}\n",
            sha2::digest::Output::<Sha256>::from(self.digest),
            sha2::digest::Output::<Sha256>::from(helper.digest()),
            Sha256::digest(&cpu_data),
            Sha256::digest(&candidate_data),
            policy.absolute,
            policy.relative,
            report.compared_values,
            report.max_absolute_error,
            report.baseline_median_ns,
            report.candidate_median_ns,
        );
        publish(summary.as_bytes())
    }
}

fn path_arg<'a>(path: &'a Path, extension: &str) -> io::Result<&'a str> {
    let raw = path
        .to_str()
        .ok_or_else(|| err("IR requires a reviewed ASCII path"))?;
    if raw.len() > 4096
        || !raw.bytes().all(|b| (32..127).contains(&b))
        || path.extension() != Some(OsStr::new(extension))
    {
        return Err(err("invalid reviewed IR path or extension"));
    }
    Ok(raw)
}

pub fn candidate(raw: &OsStr) -> io::Result<&str> {
    let device = arg(raw)?;
    if !matches!(
        openvino_probe::device_family(device),
        Ok(Family::Gpu | Family::Npu)
    ) {
        return Err(err("comparison requires an exact GPU or NPU device"));
    }
    Ok(device)
}

pub fn tolerance(absolute: &OsStr, relative: &OsStr) -> io::Result<Tolerance> {
    fn number(raw: &OsStr) -> io::Result<f64> {
        arg(raw)?
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite() && *n >= 0.0)
            .ok_or_else(|| err("invalid IR comparison tolerance"))
    }
    let t = Tolerance {
        absolute: number(absolute)?,
        relative: number(relative)?,
    };
    if t.relative > 1.0 {
        return Err(err("invalid IR comparison tolerance"));
    }
    Ok(t)
}
