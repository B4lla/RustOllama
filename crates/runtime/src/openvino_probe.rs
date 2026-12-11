//! Strict reader for opt-in native OpenVINO diagnostic protocol OVP1.
//! Captures are observations, not compatibility, identity, authorization or cleanup.
use crate::accelerator::{self, Digest};
use sha2::{Digest as Hash, Sha256};
use std::collections::BTreeSet;

pub const MAX_CAPTURE_BYTES: usize = 256 * 1024;
pub const MAX_COMPILED_BLOB_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_ROUNDTRIP_BYTES: usize = MAX_CAPTURE_BYTES * 2 + 128;
pub const MAX_DEVICES: usize = 32;
pub const MAX_ELEMENTS: usize = 4096;
pub const TRIALS: usize = 6;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Limit,
    Framing,
    Version,
    Device,
    Duplicate,
    Shape,
    Value,
    Sequence,
    Incomparable,
    Tolerance,
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "OVP1 capture rejected: {self:?}")
    }
}
impl std::error::Error for Error {}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    Cpu,
    Gpu,
    Npu,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub id: String,
    pub family: Family,
    pub reported_name: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inventory {
    pub runtime_build: String,
    pub devices: Vec<Device>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Graph,
    Ir,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Trial {
    pub elapsed_ns: u64,
    pub outputs: Vec<f32>,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    runtime_build: String,
    kind: Kind,
    device: String,
    family: Family,
    input_shape: Vec<usize>,
    output_shape: Vec<usize>,
    read_ns: u64,
    compile_ns: u64,
    trials: Vec<Trial>,
}
impl Run {
    pub fn runtime_build(&self) -> &str {
        &self.runtime_build
    }
    pub fn kind(&self) -> Kind {
        self.kind
    }
    pub fn device(&self) -> &str {
        &self.device
    }
    pub fn family(&self) -> Family {
        self.family
    }
    pub fn input_shape(&self) -> &[usize] {
        &self.input_shape
    }
    pub fn output_shape(&self) -> &[usize] {
        &self.output_shape
    }
    pub fn read_ns(&self) -> u64 {
        self.read_ns
    }
    pub fn compile_ns(&self) -> u64 {
        self.compile_ns
    }
    pub fn trials(&self) -> &[Trial] {
        &self.trials
    }
    /// Warmup (index 0) excluded.
    pub fn median_ns(&self) -> u64 {
        let mut v: [u64; 5] = std::array::from_fn(|i| self.trials[i + 1].elapsed_ns);
        v.sort_unstable();
        v[2]
    }
}
#[derive(Debug, Clone, PartialEq)]
pub enum Capture {
    Inventory(Inventory),
    Run(Run),
}
/// Classifies an exact OVP1 device ID; composite selectors are invalid.
pub fn device_family(id: &str) -> Result<Family, Error> {
    for (prefix, kind) in [
        ("CPU", Family::Cpu),
        ("GPU", Family::Gpu),
        ("NPU", Family::Npu),
    ] {
        if id == prefix {
            return Ok(kind);
        }
        if let Some(s) = id.strip_prefix(prefix).and_then(|s| s.strip_prefix('.')) {
            if !s.is_empty() && s.len() <= 5 && s.bytes().all(|b| b.is_ascii_digit()) {
                return Ok(kind);
            }
        }
    }
    Err(Error::Device)
}
fn fields(line: &str, n: usize) -> Result<Vec<&str>, Error> {
    let f: Vec<_> = line.split('\t').collect();
    if f.len() != n || f.iter().any(|s| s.is_empty()) {
        return Err(Error::Framing);
    }
    Ok(f)
}
fn number(s: &str) -> Result<u64, Error> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Error::Value);
    }
    s.parse().map_err(|_| Error::Value)
}
fn positive(s: &str) -> Result<u64, Error> {
    let v = number(s)?;
    if v == 0 { Err(Error::Value) } else { Ok(v) }
}
fn hex(s: &str) -> bool {
    s.bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}
fn hex_text(s: &str) -> Result<String, Error> {
    if s.is_empty() || s.len() > 1024 || s.len() % 2 != 0 || !hex(s) {
        return Err(Error::Value);
    }
    let bytes = (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).map_err(|_| Error::Value))
        .collect::<Result<Vec<_>, _>>()?;
    let text = String::from_utf8(bytes).map_err(|_| Error::Value)?;
    if text.chars().any(char::is_control) {
        return Err(Error::Value);
    }
    Ok(text)
}
fn shape(s: &str) -> Result<(Vec<usize>, usize), Error> {
    let mut dims = Vec::new();
    let mut size = 1usize;
    for d in s.split(',') {
        if dims.len() >= 8 {
            return Err(Error::Shape);
        }
        let n = usize::try_from(positive(d)?).map_err(|_| Error::Shape)?;
        size = size
            .checked_mul(n)
            .filter(|&v| v <= MAX_ELEMENTS)
            .ok_or(Error::Shape)?;
        dims.push(n);
    }
    Ok((dims, size))
}
fn values(s: &str, n: usize) -> Result<Vec<f32>, Error> {
    if s.len() != n * 8 || !hex(s) {
        return Err(Error::Value);
    }
    let mut result = Vec::with_capacity(n);
    for i in (0..s.len()).step_by(8) {
        let v = f32::from_bits(u32::from_str_radix(&s[i..i + 8], 16).map_err(|_| Error::Value)?);
        if !v.is_finite() {
            return Err(Error::Value);
        }
        result.push(v);
    }
    Ok(result)
}
/// Only for complete stdout from a successful reviewed probe process.
/// Accept Windows CRLF; require terminal newline and exact END.
pub fn parse(raw: &[u8]) -> Result<Capture, Error> {
    if raw.len() > MAX_CAPTURE_BYTES {
        return Err(Error::Limit);
    }
    if raw.last() != Some(&b'\n') {
        return Err(Error::Framing);
    }
    let text = std::str::from_utf8(raw).map_err(|_| Error::Framing)?;
    let mut lines = text.lines();
    let h = fields(lines.next().ok_or(Error::Framing)?, 3)?;
    if h[0] != "OVP1" {
        return Err(Error::Version);
    }
    let build = hex_text(h[2])?;
    if h[1] == "inventory" {
        let mut devices = Vec::new();
        let mut seen = BTreeSet::new();
        loop {
            let l = lines.next().ok_or(Error::Framing)?;
            if l.starts_with("END\t") {
                let end = fields(l, 2)?;
                if number(end[1])? != devices.len() as u64 || lines.next().is_some() {
                    return Err(Error::Sequence);
                }
                break;
            }
            if devices.len() >= MAX_DEVICES {
                return Err(Error::Limit);
            }
            let f = fields(l, 3)?;
            if f[0] != "D" {
                return Err(Error::Framing);
            }
            let kind = device_family(f[1])?;
            if !seen.insert(f[1]) {
                return Err(Error::Duplicate);
            }
            devices.push(Device {
                id: f[1].to_owned(),
                family: kind,
                reported_name: if f[2] == "-" {
                    None
                } else {
                    Some(hex_text(f[2])?)
                },
            });
        }
        return Ok(Capture::Inventory(Inventory {
            runtime_build: build,
            devices,
        }));
    }
    let kind = match h[1] {
        "graph" => Kind::Graph,
        "ir" => Kind::Ir,
        _ => return Err(Error::Version),
    };
    let s = fields(lines.next().ok_or(Error::Framing)?, 6)?;
    if s[0] != "S" {
        return Err(Error::Framing);
    }
    let family = device_family(s[1])?;
    let (input_shape, _) = shape(s[2])?;
    let (output_shape, n) = shape(s[3])?;
    if kind == Kind::Graph && (input_shape != [1, 16] || output_shape != [1, 16]) {
        return Err(Error::Shape);
    }
    let mut trials = Vec::with_capacity(TRIALS);
    for i in 0..TRIALS {
        let t = fields(lines.next().ok_or(Error::Framing)?, 4)?;
        if t[0] != "T" || number(t[1])? != i as u64 {
            return Err(Error::Sequence);
        }
        trials.push(Trial {
            elapsed_ns: positive(t[2])?,
            outputs: values(t[3], n)?,
        });
    }
    let end = fields(lines.next().ok_or(Error::Framing)?, 2)?;
    if end[0] != "END" || number(end[1])? != TRIALS as u64 || lines.next().is_some() {
        return Err(Error::Sequence);
    }
    Ok(Capture::Run(Run {
        runtime_build: build,
        kind,
        device: s[1].to_owned(),
        family,
        input_shape,
        output_shape,
        read_ns: positive(s[4])?,
        compile_ns: positive(s[5])?,
        trials,
    }))
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tolerance {
    pub absolute: f64,
    pub relative: f64,
}
impl Tolerance {
    fn validate(self) -> Result<(), Error> {
        if !self.absolute.is_finite()
            || !self.relative.is_finite()
            || self.absolute < 0.0
            || self.relative < 0.0
            || self.relative > 1.0
        {
            return Err(Error::Tolerance);
        }
        Ok(())
    }
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Comparison {
    pub compared_values: usize,
    pub mismatches: usize,
    pub max_absolute_error: f64,
    pub baseline_median_ns: u64,
    pub candidate_median_ns: u64,
}
fn check(reference: f32, actual: f32, t: Tolerance) -> (f64, bool) {
    let a = f64::from(reference);
    let b = f64::from(actual);
    let error = (a - b).abs();
    (error, error <= t.absolute + t.relative * a.abs())
}
/// Verify fixed graph analytical output across all six trials. Not task quality.
pub fn verify_graph(run: &Run, tolerance: Tolerance) -> Result<usize, Error> {
    tolerance.validate()?;
    if run.kind != Kind::Graph {
        return Err(Error::Incomparable);
    }
    let mut mismatches = 0;
    for trial in &run.trials {
        for (i, &v) in trial.outputs.iter().enumerate() {
            let expected = (((i % 17) as i32 - 8) as f32 / 8.0).max(0.0);
            if !check(expected, v, tolerance).1 {
                mismatches += 1;
            }
        }
    }
    Ok(mismatches)
}
/// Host must independently bind model (XML/BIN or graph revision), probe and
/// capture bytes. No cryptographic verification or authorization here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Binding {
    pub model: Digest,
    pub probe: Digest,
    pub artifact: Digest,
}
pub fn compare_cpu(
    baseline: &Run,
    a: Binding,
    candidate: &Run,
    b: Binding,
    tolerance: Tolerance,
) -> Result<Comparison, Error> {
    tolerance.validate()?;
    if [a.model, a.probe, a.artifact, b.model, b.probe, b.artifact].contains(&[0; 32])
        || a.model != b.model
        || a.probe != b.probe
        || a.artifact == b.artifact
        || baseline.runtime_build != candidate.runtime_build
        || baseline.kind != candidate.kind
        || baseline.family != Family::Cpu
        || candidate.family == Family::Cpu
        || baseline.input_shape != candidate.input_shape
        || baseline.output_shape != candidate.output_shape
    {
        return Err(Error::Incomparable);
    }
    Ok(compare_trials(baseline, candidate, tolerance))
}

fn compare_trials(baseline: &Run, candidate: &Run, tolerance: Tolerance) -> Comparison {
    let mut result = Comparison {
        compared_values: 0,
        mismatches: 0,
        max_absolute_error: 0.0,
        baseline_median_ns: baseline.median_ns(),
        candidate_median_ns: candidate.median_ns(),
    };
    for reference in &baseline.trials {
        for actual in &candidate.trials {
            for (&x, &y) in reference.outputs.iter().zip(&actual.outputs) {
                let (error, ok) = check(x, y, tolerance);
                result.compared_values += 1;
                result.max_absolute_error = result.max_absolute_error.max(error);
                if !ok {
                    result.mismatches += 1;
                }
            }
        }
    }
    result
}

/// Checked observations from a same-process export/import of a private compiled
/// blob. The native helper owns the blob; the protocol never transports it.
#[derive(Debug, Clone, PartialEq)]
pub struct Roundtrip {
    blob_bytes: u64,
    export_ns: u64,
    fresh: Run,
    imported: Run,
}

impl Roundtrip {
    pub fn blob_bytes(&self) -> u64 {
        self.blob_bytes
    }
    pub fn export_ns(&self) -> u64 {
        self.export_ns
    }
    pub fn fresh(&self) -> &Run {
        &self.fresh
    }
    pub fn imported(&self) -> &Run {
        &self.imported
    }

    /// Check all fresh/imported sample pairs using the reviewed tolerance.
    /// This does not authenticate device identity or certify a cache hit.
    pub fn compare(
        &self,
        device: &str,
        build: &str,
        tolerance: Tolerance,
    ) -> Result<Comparison, Error> {
        tolerance.validate()?;
        if self.fresh.device != device || self.fresh.runtime_build != build {
            return Err(Error::Incomparable);
        }
        Ok(compare_trials(&self.fresh, &self.imported, tolerance))
    }
}

/// OVR1 wraps two complete OVP1 IR frames. The imported frame's read/build
/// fields record stream preparation and import, not a second model compile.
pub fn parse_roundtrip(raw: &[u8]) -> Result<Roundtrip, Error> {
    if raw.len() > MAX_ROUNDTRIP_BYTES {
        return Err(Error::Limit);
    }
    let Some(header_end) = raw.iter().position(|&b| b == b'\n') else {
        return Err(Error::Framing);
    };
    if header_end > 128 {
        return Err(Error::Limit);
    }
    let header = std::str::from_utf8(&raw[..header_end]).map_err(|_| Error::Framing)?;
    let f = fields(header.strip_suffix('\r').unwrap_or(header), 3)?;
    if f[0] != "OVR1" {
        return Err(Error::Version);
    }
    let blob_bytes = positive(f[1])?;
    if blob_bytes > MAX_COMPILED_BLOB_BYTES {
        return Err(Error::Limit);
    }
    let export_ns = positive(f[2])?;
    let body = &raw[header_end + 1..];
    let end = body
        .iter()
        .enumerate()
        .filter(|(_, b)| **b == b'\n')
        .nth(TRIALS + 2)
        .ok_or(Error::Framing)?
        .0
        + 1;
    let (fresh, imported) = body.split_at(end);
    let (Capture::Run(fresh), Capture::Run(imported)) = (parse(fresh)?, parse(imported)?) else {
        return Err(Error::Incomparable);
    };
    if fresh.kind != Kind::Ir
        || imported.kind != Kind::Ir
        || fresh.runtime_build != imported.runtime_build
        || fresh.device != imported.device
        || fresh.input_shape != imported.input_shape
        || fresh.output_shape != imported.output_shape
    {
        return Err(Error::Incomparable);
    }
    Ok(Roundtrip {
        blob_bytes,
        export_ns,
        fresh,
        imported,
    })
}

/// Host-reviewed binding of an exact OpenVINO alias to a physical device.
/// The caller must authenticate OS identity, driver, runtime and capture
/// provenance. An alias or marketing name alone is not a hardware identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InventoryReview<'a> {
    pub key: accelerator::Key,
    pub alias: &'a str,
    pub runtime_build: &'a str,
    pub capture_sha256: Digest,
    pub identity_evidence: Digest,
    pub observed_at: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewError {
    Invalid,
    Capture,
    Identity,
    Stale,
    Task,
}

/// The exact capture must be bound to the reviewed alias and build. Missing
/// aliases are reported as undetected, not proof of physical absence.
/// Enumeration never grants task compatibility, even for an Intel NPU.
pub fn reviewed_inventory(
    raw: &[u8],
    review: InventoryReview<'_>,
    now: u64,
    max_age: u64,
) -> Result<accelerator::Observation, ReviewError> {
    use accelerator::{Backend, Device, Observation, Support};
    review.key.validate().map_err(|_| ReviewError::Invalid)?;
    if !matches!(
        review.key.backend,
        Backend::OpenVinoGenAi | Backend::OpenVinoGguf
    ) || review.identity_evidence == [0; 32]
        || review.capture_sha256 == [0; 32]
        || review.runtime_build.is_empty()
    {
        return Err(ReviewError::Invalid);
    }
    if max_age == 0
        || review.observed_at == 0
        || now
            .checked_sub(review.observed_at)
            .is_none_or(|age| age > max_age)
    {
        return Err(ReviewError::Stale);
    }
    let family = device_family(review.alias).map_err(|_| ReviewError::Identity)?;
    if !matches!(
        (review.key.device, family),
        (Device::Cpu, Family::Cpu)
            | (Device::IntelArc, Family::Gpu)
            | (Device::IntelNpu, Family::Npu)
    ) {
        return Err(ReviewError::Identity);
    }
    if raw.len() > MAX_CAPTURE_BYTES {
        return Err(ReviewError::Capture);
    }
    let digest: Digest = Sha256::digest(raw).into();
    if digest != review.capture_sha256 {
        return Err(ReviewError::Capture);
    }
    let Capture::Inventory(inventory) = parse(raw).map_err(|_| ReviewError::Capture)? else {
        return Err(ReviewError::Capture);
    };
    if inventory.runtime_build != review.runtime_build {
        return Err(ReviewError::Identity);
    }
    let detected = inventory
        .devices
        .iter()
        .any(|device| device.id == review.alias && device.family == family);
    // Canonically bind both pieces of reviewed evidence to the exact alias
    // and physical identity. No compatibility or authorization is inferred.
    let mut hash = Sha256::new();
    hash.update(b"rustollama:openvino-inventory-review:v1\0");
    hash.update(digest);
    hash.update(review.identity_evidence);
    hash.update(review.key.node.to_be_bytes());
    hash.update(review.key.device_id);
    hash.update(review.key.runtime);
    hash.update(review.key.driver);
    hash.update(review.alias.as_bytes());
    Ok(Observation {
        key: review.key,
        detected,
        support: Support::Unknown,
        observed_at: review.observed_at,
        evidence: hash.finalize().into(),
    })
}

/// A separate, reviewed compatibility result for the full model/task key.
/// This contract checks binding and freshness, not authenticity or quality.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskReview {
    pub key: accelerator::Key,
    pub inventory_evidence: Digest,
    pub task_evidence: Digest,
    pub observed_at: u64,
    pub support: accelerator::Support,
}

pub fn reviewed_task(
    detection: accelerator::Observation,
    review: TaskReview,
    now: u64,
    max_age: u64,
) -> Result<accelerator::Observation, ReviewError> {
    use accelerator::{Observation, Support};
    detection.key.validate().map_err(|_| ReviewError::Invalid)?;
    if detection.key != review.key
        || detection.support != Support::Unknown
        || !detection.detected
        || detection.evidence == [0; 32]
        || review.inventory_evidence != detection.evidence
        || review.task_evidence == [0; 32]
        || review.support == Support::Unknown
    {
        return Err(ReviewError::Task);
    }
    if max_age == 0
        || detection.observed_at == 0
        || review.observed_at < detection.observed_at
        || now
            .checked_sub(detection.observed_at)
            .is_none_or(|age| age > max_age)
        || now
            .checked_sub(review.observed_at)
            .is_none_or(|age| age > max_age)
    {
        return Err(ReviewError::Stale);
    }
    let mut hash = Sha256::new();
    hash.update(b"rustollama:openvino-task-review:v1\0");
    hash.update(detection.evidence);
    hash.update(review.task_evidence);
    // Keep the older inventory timestamp, so a fresh task review cannot
    // extend the lifetime of stale hardware identity evidence.
    Ok(Observation {
        support: review.support,
        evidence: hash.finalize().into(),
        ..detection
    })
}
