//! AGP1 strict capture parser and numeric fixture checks. An exact native
//! backend selection is not a physical Intel identity or full LLM placement.
use crate::distributed::Digest;
use std::collections::BTreeSet;

pub const MAX_CAPTURE: usize = 256 * 1024;
const MAX_DEVICES: usize = 32;
const TRIALS: usize = 6;
const K: usize = 64;
const M: usize = 8;
const N: usize = 4;
const OUTPUT: usize = M * N;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Backend {
    Cpu,
    Vulkan,
    Sycl,
}
impl Backend {
    pub fn parse(s: &str) -> Result<Self, Error> {
        match s {
            "CPU" => Ok(Self::Cpu),
            "VULKAN" => Ok(Self::Vulkan),
            "SYCL" => Ok(Self::Sycl),
            _ => Err(Error::Format),
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Cpu => "CPU",
            Self::Vulkan => "VULKAN",
            Self::Sycl => "SYCL",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Cpu,
    Gpu,
    IntegratedGpu,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Limit,
    Format,
    Duplicate,
    Revision,
    Device,
    MissingIdentity,
    Numeric,
    Stale,
    Binding,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Revision(String);
impl Revision {
    pub fn parse(s: &str) -> Result<Self, Error> {
        if s.len() != 40 || !s.bytes().all(lower_hex) {
            return Err(Error::Revision);
        }
        Ok(Self(s.to_owned()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
fn lower_hex(b: u8) -> bool {
    b.is_ascii_digit() || matches!(b, b'a'..=b'f')
}
pub fn token(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub backend: Backend,
    pub kind: Kind,
    pub name: String,
    pub description: Option<String>,
    /// Runtime-reported opaque ID, possibly PCI BDF; not a verified OS identity.
    pub runtime_id: Option<String>,
    /// Runtime-reported (total, free), not additive/reservable memory.
    pub memory: Option<(u64, u64)>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inventory {
    revision: Revision,
    variant: Backend,
    devices: Vec<Device>,
}
impl Inventory {
    pub fn revision(&self) -> &Revision {
        &self.revision
    }
    pub fn variant(&self) -> Backend {
        self.variant
    }
    pub fn devices(&self) -> &[Device] {
        &self.devices
    }
}
#[derive(Debug, Clone, PartialEq)]
pub struct Trial {
    pub upload_ns: u64,
    pub compute_ns: u64,
    pub download_ns: u64,
    pub output: [f32; OUTPUT],
}
#[derive(Debug, Clone, PartialEq)]
pub struct Graph {
    revision: Revision,
    variant: Backend,
    device: Device,
    setup_ns: u64,
    buffer_bytes: u64,
    trials: Vec<Trial>,
}
impl Graph {
    pub fn revision(&self) -> &Revision {
        &self.revision
    }
    pub fn variant(&self) -> Backend {
        self.variant
    }
    pub fn device(&self) -> &Device {
        &self.device
    }
    pub fn setup_ns(&self) -> u64 {
        self.setup_ns
    }
    pub fn buffer_bytes(&self) -> u64 {
        self.buffer_bytes
    }
    pub fn trials(&self) -> &[Trial] {
        &self.trials
    }
    /// Median of five synchronized compute durations; excludes warmup,
    /// upload/download and setup. Not end-to-end inference throughput.
    pub fn median_compute_ns(&self) -> u64 {
        let mut values: Vec<_> = self.trials.iter().skip(1).map(|t| t.compute_ns).collect();
        values.sort_unstable();
        values[2]
    }
}
#[derive(Debug, Clone, PartialEq)]
pub enum Capture {
    Inventory(Inventory),
    Graph(Graph),
}
fn string(s: &str, max: usize) -> Result<Option<String>, Error> {
    if s == "-" {
        return Ok(None);
    }
    if s.is_empty() || s.len() > max * 2 || s.len() % 2 != 0 || !s.bytes().all(lower_hex) {
        return Err(Error::Format);
    }
    let bytes = (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).map_err(|_| Error::Format))
        .collect::<Result<Vec<_>, _>>()?;
    let value = String::from_utf8(bytes).map_err(|_| Error::Format)?;
    if value.chars().any(char::is_control) {
        return Err(Error::Format);
    }
    Ok(Some(value))
}
fn number(s: &str) -> Result<u64, Error> {
    if s.is_empty()
        || s.len() > 20
        || !s.bytes().all(|b| b.is_ascii_digit())
        || s.len() > 1 && s.starts_with('0')
    {
        return Err(Error::Format);
    }
    s.parse().map_err(|_| Error::Format)
}
fn device(line: &str, variant: Backend) -> Result<Device, Error> {
    let fields: Vec<_> = line.split('\t').collect();
    let ["D", backend, kind, name, description, id, total, free] = fields.as_slice() else {
        return Err(Error::Format);
    };
    let backend = Backend::parse(backend)?;
    let kind = match *kind {
        "CPU" => Kind::Cpu,
        "GPU" => Kind::Gpu,
        "IGPU" => Kind::IntegratedGpu,
        _ => return Err(Error::Device),
    };
    if (backend == Backend::Cpu) != (kind == Kind::Cpu)
        || backend != Backend::Cpu && backend != variant
    {
        return Err(Error::Device);
    }
    let name = string(name, 128)?
        .filter(|s| token(s))
        .ok_or(Error::Device)?;
    let description = string(description, 512)?;
    let runtime_id = string(id, 128)?;
    if runtime_id.as_ref().is_some_and(|s| !token(s)) {
        return Err(Error::Device);
    }
    let memory = if *total == "-" && *free == "-" {
        None
    } else {
        let t = number(total)?;
        let f = number(free)?;
        if t == 0 || f > t {
            return Err(Error::Device);
        }
        Some((t, f))
    };
    Ok(Device {
        backend,
        kind,
        name,
        description,
        runtime_id,
        memory,
    })
}
fn trial(line: &str, seq: usize) -> Result<Trial, Error> {
    let f: Vec<_> = line.split('\t').collect();
    if f.len() != 5 + OUTPUT || f[0] != "T" || number(f[1])? != seq as u64 {
        return Err(Error::Format);
    }
    let mut output = [0.0; OUTPUT];
    for (i, s) in f[5..].iter().enumerate() {
        if s.len() != 8 || !s.bytes().all(lower_hex) {
            return Err(Error::Format);
        }
        let bits = u32::from_str_radix(s, 16).map_err(|_| Error::Format)?;
        let value = f32::from_bits(bits);
        if !value.is_finite() {
            return Err(Error::Numeric);
        }
        output[i] = value;
    }
    Ok(Trial {
        upload_ns: number(f[2])?,
        compute_ns: number(f[3])?,
        download_ns: number(f[4])?,
        output,
    })
}
pub fn parse(input: &[u8]) -> Result<Capture, Error> {
    if input.is_empty() || input.len() > MAX_CAPTURE {
        return Err(Error::Limit);
    }
    let text = std::str::from_utf8(input).map_err(|_| Error::Format)?;
    if !text.ends_with('\n') {
        return Err(Error::Format);
    }
    let mut lines = text.lines();
    let header = lines.next().ok_or(Error::Format)?;
    let fields: Vec<_> = header.split('\t').collect();
    let ["AGP1", revision, variant, mode] = fields.as_slice() else {
        return Err(Error::Format);
    };
    let revision = Revision::parse(revision)?;
    let variant = Backend::parse(variant)?;
    match *mode {
        "INVENTORY" => {
            let mut devices = Vec::new();
            let mut seen = BTreeSet::new();
            loop {
                let line = lines.next().ok_or(Error::Format)?;
                if line == "END" {
                    break;
                }
                if devices.len() >= MAX_DEVICES {
                    return Err(Error::Limit);
                }
                let d = device(line, variant)?;
                if !seen.insert((d.backend, d.name.clone())) {
                    return Err(Error::Duplicate);
                }
                devices.push(d);
            }
            if devices.is_empty() || lines.next().is_some() {
                return Err(Error::Format);
            }
            Ok(Capture::Inventory(Inventory {
                revision,
                variant,
                devices,
            }))
        }
        "GRAPH" => {
            let device = device(lines.next().ok_or(Error::Format)?, variant)?;
            if device.backend != Backend::Cpu && device.runtime_id.is_none() {
                return Err(Error::MissingIdentity);
            }
            let setup: Vec<_> = lines.next().ok_or(Error::Format)?.split('\t').collect();
            let ["G", setup, bytes] = setup.as_slice() else {
                return Err(Error::Format);
            };
            let setup_ns = number(setup)?;
            let buffer_bytes = number(bytes)?;
            if buffer_bytes == 0 || buffer_bytes > 1 << 30 {
                return Err(Error::Limit);
            }
            let mut trials = Vec::with_capacity(TRIALS);
            for seq in 0..TRIALS {
                trials.push(trial(lines.next().ok_or(Error::Format)?, seq)?);
            }
            if lines.next() != Some("END") || lines.next().is_some() {
                return Err(Error::Format);
            }
            Ok(Capture::Graph(Graph {
                revision,
                variant,
                device,
                setup_ns,
                buffer_bytes,
                trials,
            }))
        }
        _ => Err(Error::Format),
    }
}
fn reference(t: usize, n: usize, m: usize) -> f32 {
    (0..K)
        .map(|k| {
            let a = ((m * 3 + k + t) % 11) as i32 - 5;
            let b = ((n * 7 + k * 2 + t * 3) % 13) as i32 - 6;
            a * b
        })
        .sum::<i32>() as f32
}
/// Small exact integer-valued F32 fixture, not a model-quality measure.
/// A user-supplied tolerance is bounded to prevent a meaningless pass.
pub fn verify(g: &Graph, tolerance: f32) -> Result<(), Error> {
    if !tolerance.is_finite() || !(0.0..=0.25).contains(&tolerance) {
        return Err(Error::Numeric);
    }
    for (t, trial) in g.trials.iter().enumerate() {
        for n in 0..N {
            for m in 0..M {
                if (trial.output[n * M + m] - reference(t, n, m)).abs() > tolerance {
                    return Err(Error::Numeric);
                }
            }
        }
    }
    Ok(())
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Comparison {
    pub cpu_median_ns: u64,
    pub gpu_median_ns: u64,
}
/// Same source revision and fixture; CPU vs explicit GPU backend.
/// Not build/driver equivalence or physical throughput certification.
pub fn compare(cpu: &Graph, gpu: &Graph, tolerance: f32) -> Result<Comparison, Error> {
    if cpu.revision != gpu.revision {
        return Err(Error::Revision);
    }
    if cpu.device.backend != Backend::Cpu || gpu.device.backend == Backend::Cpu {
        return Err(Error::Device);
    }
    verify(cpu, tolerance)?;
    verify(gpu, tolerance)?;
    for (a, b) in cpu.trials.iter().zip(&gpu.trials) {
        if a.output
            .iter()
            .zip(b.output)
            .any(|(x, y)| (*x - y).abs() > tolerance)
        {
            return Err(Error::Numeric);
        }
    }
    Ok(Comparison {
        cpu_median_ns: cpu.median_compute_ns(),
        gpu_median_ns: gpu.median_compute_ns(),
    })
}
/// Trusted external OS adapter correlation. No OS/driver lookup here.
/// Require the exact reported runtime alias, stable physical ID and Intel
/// PCI vendor ID 0x8086, with a current review and separate driver digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntelReview {
    pub revision: Revision,
    pub backend: Backend,
    pub runtime_name: String,
    pub runtime_id: String,
    pub physical_id: Digest,
    pub driver: Digest,
    pub os_evidence: Digest,
    pub vendor_id: u16,
    pub observed_at: u64,
}
pub fn bind_intel(
    g: &Graph,
    review: &IntelReview,
    now: u64,
    max_age: u64,
) -> Result<Digest, Error> {
    if max_age == 0
        || review.observed_at == 0
        || now
            .checked_sub(review.observed_at)
            .is_none_or(|n| n > max_age)
    {
        return Err(Error::Stale);
    }
    if g.device.backend == Backend::Cpu
        || review.vendor_id != 0x8086
        || [review.physical_id, review.driver, review.os_evidence].contains(&[0; 32])
    {
        return Err(Error::Binding);
    }
    if g.revision != review.revision
        || g.device.backend != review.backend
        || g.device.name != review.runtime_name
        || g.device.runtime_id.as_deref() != Some(review.runtime_id.as_str())
    {
        return Err(Error::Device);
    }
    Ok(review.physical_id)
}

/// Reviewed AGP1 enumeration tied to the exact binary/runtime key, physical
/// Intel identity and capture bytes. Runtime-reported memory is diagnostic
/// only and must never be treated as available reservation capacity.
#[cfg(feature = "arc-lab")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InventoryReview<'a> {
    pub key: ai_runtime::accelerator::Key,
    pub intel: &'a IntelReview,
    pub capture_sha256: Digest,
    pub observed_at: u64,
}

#[cfg(feature = "arc-lab")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReviewedInventory {
    pub observation: ai_runtime::accelerator::Observation,
    pub reported_memory: Option<(u64, u64)>,
}

#[cfg(feature = "arc-lab")]
pub fn reviewed_inventory(
    raw: &[u8],
    review: InventoryReview<'_>,
    now: u64,
    max_age: u64,
) -> Result<ReviewedInventory, Error> {
    use ai_runtime::accelerator::{Backend as Route, Device as Target, Observation, Support};
    use sha2::{Digest as Hash, Sha256};

    let key = review.key;
    let identity = key.digest().map_err(|_| Error::Binding)?;
    let intel = review.intel;
    let expected = match key.backend {
        Route::LlamaVulkan => Backend::Vulkan,
        Route::LlamaSycl => Backend::Sycl,
        _ => return Err(Error::Binding),
    };
    if key.device != Target::IntelArc
        || intel.backend != expected
        || intel.vendor_id != 0x8086
        || key.device_id != intel.physical_id
        || key.driver != intel.driver
        || intel.os_evidence == [0; 32]
        || review.capture_sha256 == [0; 32]
        || !token(&intel.runtime_name)
        || !token(&intel.runtime_id)
    {
        return Err(Error::Binding);
    }
    for at in [intel.observed_at, review.observed_at] {
        if at == 0 || max_age == 0 || now.checked_sub(at).is_none_or(|age| age > max_age) {
            return Err(Error::Stale);
        }
    }
    if raw.len() > MAX_CAPTURE {
        return Err(Error::Limit);
    }
    let capture_hash: Digest = Sha256::digest(raw).into();
    if capture_hash != review.capture_sha256 {
        return Err(Error::Binding);
    }
    let Capture::Inventory(inventory) = parse(raw)? else {
        return Err(Error::Format);
    };
    if inventory.revision != intel.revision || inventory.variant != expected {
        return Err(Error::Revision);
    }
    let mut by_id = inventory.devices.iter().filter(|device| {
        device.backend == expected
            && device.runtime_id.as_deref() == Some(intel.runtime_id.as_str())
    });
    let selected = by_id.next();
    if by_id.next().is_some() {
        return Err(Error::Duplicate);
    }
    let alias = inventory
        .devices
        .iter()
        .find(|device| device.backend == expected && device.name == intel.runtime_name);
    if selected != alias {
        // Alias reuse or rename requires a new OS/runtime correlation.
        return Err(Error::Device);
    }
    let mut hash = Sha256::new();
    hash.update(b"rustollama:arc-inventory-review:v1\0");
    hash.update(identity);
    hash.update(capture_hash);
    hash.update(intel.os_evidence);
    hash.update(intel.observed_at.to_be_bytes());
    hash.update(review.observed_at.to_be_bytes());
    Ok(ReviewedInventory {
        observation: Observation {
            key,
            detected: selected.is_some(),
            support: Support::Unknown,
            observed_at: intel.observed_at.min(review.observed_at),
            evidence: hash.finalize().into(),
        },
        reported_memory: selected.and_then(|device| device.memory),
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use std::fmt::Write as _;
    const REV: &str = "0123456789abcdef0123456789abcdef01234567";
    const CPU: &str = "D\tCPU\tCPU\t435055\t-\t-\t1000\t100\n";
    const GPU: &str = "D\tVULKAN\tIGPU\t56756c6b616e30\t-\t303030303a30303a30322e30\t2000\t0\n";
    fn fixture(cpu: bool) -> String {
        let mut s = format!(
            "AGP1\t{REV}\t{}\tGRAPH\n{}G\t5\t4096\n",
            if cpu { "CPU" } else { "VULKAN" },
            if cpu { CPU } else { GPU }
        );
        for t in 0..TRIALS {
            write!(&mut s, "T\t{t}\t1\t{}\t2", 100 + t).unwrap();
            for n in 0..N {
                for m in 0..M {
                    write!(&mut s, "\t{:08x}", reference(t, n, m).to_bits()).unwrap();
                }
            }
            s.push('\n');
        }
        s + "END\n"
    }
    fn graph(s: &str) -> Graph {
        let Capture::Graph(g) = parse(s.as_bytes()).unwrap() else {
            panic!("graph")
        };
        g
    }
    #[test]
    fn inventory_unknown_memory_and_id() {
        let s = format!(
            "AGP1\t{REV}\tCPU\tINVENTORY\n{}END\n",
            CPU.replace("1000\t100", "-\t-")
        );
        let Capture::Inventory(i) = parse(s.as_bytes()).unwrap() else {
            panic!("inventory")
        };
        assert_eq!(i.devices()[0].runtime_id, None);
        assert_eq!(i.devices()[0].memory, None);
    }
    #[test]
    fn duplicate_or_wrong_backend() {
        let s = format!("AGP1\t{REV}\tVULKAN\tINVENTORY\n{GPU}{GPU}END\n");
        assert_eq!(parse(s.as_bytes()), Err(Error::Duplicate));
        let s = format!("AGP1\t{REV}\tSYCL\tINVENTORY\n{GPU}END\n");
        assert_eq!(parse(s.as_bytes()), Err(Error::Device));
    }
    #[test]
    fn strict_header_and_end() {
        for s in [
            fixture(false).replace(REV, "bad"),
            fixture(false) + "extra\n",
            fixture(false).replace("END\n", "END"),
        ] {
            assert!(parse(s.as_bytes()).is_err());
        }
        assert!(parse(fixture(false).replace("\n", "\r\n").as_bytes()).is_ok());
    }
    #[test]
    fn exact_graph_and_median() {
        let g = graph(&fixture(false));
        verify(&g, 0.0).unwrap();
        assert_eq!(g.median_compute_ns(), 103);
        assert_eq!(g.buffer_bytes(), 4096);
    }
    #[test]
    fn compare_cpu_and_gpu() {
        let c = graph(&fixture(true));
        let g = graph(&fixture(false));
        assert_eq!(
            compare(&c, &g, 0.0).unwrap(),
            Comparison {
                cpu_median_ns: 103,
                gpu_median_ns: 103
            }
        );
        assert_eq!(compare(&g, &c, 0.0), Err(Error::Device));
    }
    #[test]
    fn reject_changed_result_and_bad_tolerance() {
        let mut g = graph(&fixture(false));
        g.trials[5].output[31] += 1.0;
        assert_eq!(verify(&g, 0.0), Err(Error::Numeric));
        assert!(verify(&g, f32::NAN).is_err());
        assert!(verify(&g, 1.0).is_err());
    }
    #[test]
    fn finite_and_sequence_required() {
        let s = fixture(false).replace("T\t3\t", "T\t2\t");
        assert!(parse(s.as_bytes()).is_err());
        let s = fixture(false);
        let mut lines: Vec<_> = s.lines().map(str::to_owned).collect();
        let mut t: Vec<_> = lines[3].split('\t').map(str::to_owned).collect();
        t[5] = "7f800000".into();
        lines[3] = t.join("\t");
        assert_eq!(
            parse((lines.join("\n") + "\n").as_bytes()),
            Err(Error::Numeric)
        );
    }
    #[test]
    fn gpu_missing_runtime_id_rejected() {
        let s = fixture(false).replace("303030303a30303a30322e30", "-");
        assert_eq!(parse(s.as_bytes()), Err(Error::MissingIdentity));
    }
    #[test]
    fn wrong_memory_and_control_character_rejected() {
        assert_eq!(
            parse(fixture(false).replace("2000\t0", "1\t2").as_bytes()),
            Err(Error::Device)
        );
        assert!(parse(fixture(false).replace("56756c6b616e30", "0a").as_bytes()).is_err());
    }
    #[test]
    fn intel_identity_needs_os_correlation() {
        let g = graph(&fixture(false));
        let mut r = IntelReview {
            revision: g.revision.clone(),
            backend: Backend::Vulkan,
            runtime_name: "Vulkan0".into(),
            runtime_id: "0000:00:02.0".into(),
            physical_id: [1; 32],
            driver: [2; 32],
            os_evidence: [3; 32],
            vendor_id: 0x8086,
            observed_at: 10,
        };
        assert_eq!(bind_intel(&g, &r, 15, 5), Ok([1; 32]));
        assert_eq!(bind_intel(&g, &r, 16, 5), Err(Error::Stale));
        r.vendor_id = 0x10de;
        assert_eq!(bind_intel(&g, &r, 15, 5), Err(Error::Binding));
        r.vendor_id = 0x8086;
        r.runtime_id = "0000:00:03.0".into();
        assert_eq!(bind_intel(&g, &r, 15, 5), Err(Error::Device));
    }
    #[cfg(feature = "arc-lab")]
    fn route_key(backend: Backend) -> ai_runtime::accelerator::Key {
        use ai_runtime::accelerator::{Backend as Route, Device, Format, Key, Task};
        Key {
            node: 1,
            device_id: [1; 32],
            device: Device::IntelArc,
            backend: match backend {
                Backend::Vulkan => Route::LlamaVulkan,
                Backend::Sycl => Route::LlamaSycl,
                Backend::Cpu => Route::Cpu,
            },
            format: Format::Gguf,
            model: [4; 32],
            runtime: [5; 32],
            driver: [2; 32],
            configuration: [6; 32],
            task: Task::Generation,
        }
    }

    #[cfg(feature = "arc-lab")]
    fn inventory_binding(backend: Backend) -> IntelReview {
        IntelReview {
            revision: Revision::parse(REV).unwrap(),
            backend,
            runtime_name: "Vulkan0".into(),
            runtime_id: "0000:00:02.0".into(),
            physical_id: [1; 32],
            driver: [2; 32],
            os_evidence: [3; 32],
            vendor_id: 0x8086,
            observed_at: 10,
        }
    }

    #[cfg(feature = "arc-lab")]
    fn review_capture(raw: &[u8], intel: &IntelReview) -> Result<ReviewedInventory, Error> {
        use sha2::{Digest as Hash, Sha256};
        reviewed_inventory(
            raw,
            InventoryReview {
                key: route_key(intel.backend),
                intel,
                capture_sha256: Sha256::digest(raw).into(),
                observed_at: 12,
            },
            13,
            5,
        )
    }

    #[cfg(feature = "arc-lab")]
    #[test]
    fn both_arc_backends_report_unknown_support_and_nonreservable_memory() {
        use ai_runtime::accelerator::{self, Support};
        for backend in [Backend::Vulkan, Backend::Sycl] {
            let device = GPU.replace("VULKAN", backend.label());
            let raw = format!("AGP1\t{REV}\t{}\tINVENTORY\n{device}END\n", backend.label());
            let intel = inventory_binding(backend);
            let observed = review_capture(raw.as_bytes(), &intel).unwrap();
            assert!(observed.observation.detected);
            assert_eq!(observed.observation.support, Support::Unknown);
            assert_eq!(observed.observation.observed_at, 10);
            assert_eq!(observed.reported_memory, Some((2000, 0)));
            assert_eq!(
                accelerator::eligible(route_key(backend), observed.observation, 13, 5),
                Err(accelerator::Error::Unverified)
            );
        }
    }

    #[cfg(feature = "arc-lab")]
    #[test]
    fn arc_inventory_requires_unique_os_correlation() {
        let intel = inventory_binding(Backend::Vulkan);
        let duplicate = GPU.replace("56756c6b616e30", "56756c6b616e31");
        let raw = format!("AGP1\t{REV}\tVULKAN\tINVENTORY\n{GPU}{duplicate}END\n");
        assert_eq!(
            review_capture(raw.as_bytes(), &intel),
            Err(Error::Duplicate)
        );
        let raw = format!("AGP1\t{REV}\tVULKAN\tINVENTORY\n{duplicate}END\n");
        assert_eq!(review_capture(raw.as_bytes(), &intel), Err(Error::Device));
        let raw = format!("AGP1\t{REV}\tVULKAN\tINVENTORY\n{CPU}END\n");
        let absent = review_capture(raw.as_bytes(), &intel).unwrap();
        assert!(!absent.observation.detected);
        assert_eq!(absent.reported_memory, None);
    }

    #[cfg(feature = "arc-lab")]
    #[test]
    fn arc_inventory_rejects_stale_and_non_intel_reviews() {
        let raw = format!("AGP1\t{REV}\tVULKAN\tINVENTORY\n{GPU}END\n");
        let mut intel = inventory_binding(Backend::Vulkan);
        intel.vendor_id = 0x10de;
        assert_eq!(review_capture(raw.as_bytes(), &intel), Err(Error::Binding));
        intel.vendor_id = 0x8086;
        intel.observed_at = 7;
        assert_eq!(review_capture(raw.as_bytes(), &intel), Err(Error::Stale));
    }

    #[test]
    fn capture_size_bounded() {
        assert_eq!(parse(&vec![0; MAX_CAPTURE + 1]), Err(Error::Limit));
    }
}
