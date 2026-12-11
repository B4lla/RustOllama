//! Read-only, best-effort observations. Unknown is never zero or compatible.
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Limit {
    Unlimited,
    Bytes(u64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Memory {
    /// Kernel-visible MemTotal, not installed physical RAM.
    pub visible_bytes: u64,
    pub available_bytes: u64,
}

pub fn parse_meminfo(text: &str) -> Option<Memory> {
    fn field(text: &str, name: &str) -> Option<u64> {
        let mut lines = text.lines().filter_map(|line| {
            let (key, value) = line.split_once(':')?;
            (key == name).then_some(value)
        });
        let mut fields = lines.next()?.split_whitespace();
        let amount = fields.next()?.parse::<u64>().ok()?;
        if lines.next().is_some() || fields.next()? != "kB" || fields.next().is_some() {
            return None;
        }
        amount.checked_mul(1024)
    }
    let visible_bytes = field(text, "MemTotal")?;
    let available_bytes = field(text, "MemAvailable")?;
    if visible_bytes == 0 || available_bytes > visible_bytes {
        return None;
    }
    Some(Memory {
        visible_bytes,
        available_bytes,
    })
}

pub fn parse_limit(text: &str) -> Option<Limit> {
    if text.trim() == "max" {
        Some(Limit::Unlimited)
    } else {
        Some(Limit::Bytes(text.trim().parse().ok()?))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct CgroupMemory {
    /// Smallest finite hard limit among visible ancestors (not hidden host limits).
    pub visible_limit: Limit,
    /// Smallest remaining headroom among finite visible ancestor limits.
    pub visible_headroom_bytes: Option<u64>,
}

/// Inputs must include every visible ancestor; missing observations invalidate the result.
pub fn cgroup_memory(levels: &[(Limit, u64)]) -> Option<CgroupMemory> {
    if levels.is_empty() {
        return None;
    }
    let mut limit = None::<u64>;
    let mut headroom = None::<u64>;
    for &(cap, current) in levels {
        if let Limit::Bytes(bytes) = cap {
            limit = Some(limit.map_or(bytes, |old| old.min(bytes)));
            let remaining = bytes.saturating_sub(current);
            headroom = Some(headroom.map_or(remaining, |old| old.min(remaining)));
        }
    }
    Some(CgroupMemory {
        visible_limit: limit.map_or(Limit::Unlimited, Limit::Bytes),
        visible_headroom_bytes: headroom,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum MemoryPool {
    HostShared,
    Dedicated,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcceleratorKind {
    Gpu,
    Npu,
}

/// Descriptors are supplied by a future trusted OS adapter, not by peers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Accelerator {
    pub stable_id: String,
    pub kind: AcceleratorKind,
    pub pool: MemoryPool,
    pub reported_bytes: Option<u64>,
}

/// Do not add shared iGPU/NPU capacity to CPU RAM. Unknown pools and duplicate
/// identities invalidate the dedicated sum, rather than advertising extra capacity.
pub fn dedicated_bytes(devices: &[Accelerator]) -> Option<u64> {
    let mut total = 0u64;
    for (index, device) in devices.iter().enumerate() {
        if device.stable_id.is_empty()
            || devices[..index]
                .iter()
                .any(|d| d.stable_id == device.stable_id)
        {
            return None;
        }
        match device.pool {
            MemoryPool::HostShared => {}
            MemoryPool::Unknown => return None,
            MemoryPool::Dedicated => total = total.checked_add(device.reported_bytes?)?,
        }
    }
    Some(total)
}

#[derive(Debug, Serialize)]
pub struct Inventory {
    pub schema_version: u32,
    pub os: &'static str,
    pub arch: &'static str,
    pub logical_parallelism: Option<usize>,
    pub avx2: Option<bool>,
    pub fma: Option<bool>,
    pub kernel_memory: Option<Memory>,
    pub cgroup_v2_memory: Option<CgroupMemory>,
    // No OS adapters or physical benchmark yet. Null is deliberate.
    pub accelerator_inventory: Option<()>,
    pub backend_validation: Option<()>,
    pub reservable_bytes: Option<u64>,
}

pub fn local_inventory() -> Inventory {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    let (avx2, fma) = (
        Some(std::is_x86_feature_detected!("avx2")),
        Some(std::is_x86_feature_detected!("fma")),
    );
    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
    let (avx2, fma) = (None, None);
    #[cfg(target_os = "linux")]
    let (kernel_memory, cgroup_v2_memory) = linux::observe();
    #[cfg(not(target_os = "linux"))]
    let (kernel_memory, cgroup_v2_memory) = (None, None);
    Inventory {
        schema_version: 1,
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        logical_parallelism: std::thread::available_parallelism().ok().map(|n| n.get()),
        avx2,
        fma,
        kernel_memory,
        cgroup_v2_memory,
        accelerator_inventory: None,
        backend_validation: None,
        reservable_bytes: None,
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::{
        fs::File,
        io::Read,
        path::{Component, Path},
    };
    const CAP: u64 = 256 * 1024;
    const ROOT: &str = "/sys/fs/cgroup";

    fn read(path: impl AsRef<Path>) -> Option<String> {
        let mut value = String::new();
        File::open(path)
            .ok()?
            .take(CAP + 1)
            .read_to_string(&mut value)
            .ok()?;
        (value.len() as u64 <= CAP).then_some(value)
    }

    fn visible_cgroup() -> Option<CgroupMemory> {
        // Only the canonical, unescaped root mount is supported in this spike.
        // Other mount layouts are unknown, not silently mapped to the wrong group.
        let mounts = read("/proc/self/mountinfo")?;
        let mut found = 0;
        for line in mounts.lines() {
            let (left, right) = line.split_once(" - ")?;
            let fields: Vec<_> = left.split_whitespace().collect();
            if fields.get(4) == Some(&ROOT) {
                if fields.get(3) != Some(&"/") || right.split_whitespace().next() != Some("cgroup2")
                {
                    return None;
                }
                found += 1;
            }
        }
        if found != 1 {
            return None;
        }
        let membership = read("/proc/self/cgroup")?;
        let mut groups = membership
            .lines()
            .filter_map(|line| line.strip_prefix("0::"));
        let raw = groups.next()?;
        if groups.next().is_some()
            || !raw.starts_with('/')
            || raw.contains('\\')
            || raw.split('/').any(|p| p == "." || p == "..")
        {
            return None;
        }
        let relative = Path::new(raw).strip_prefix("/").ok()?;
        if relative
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
        {
            return None;
        }
        let root = Path::new(ROOT);
        let mut levels = Vec::new();
        let group = root.join(relative);
        for path in group.ancestors() {
            if !path.starts_with(root) {
                break;
            }
            // Some real root cgroups lack memory controller files: fail closed.
            let cap = parse_limit(&read(path.join("memory.max"))?)?;
            let current = read(path.join("memory.current"))?
                .trim()
                .parse::<u64>()
                .ok()?;
            levels.push((cap, current));
            if path == root {
                break;
            }
        }
        // Detect membership changes during the read; not an atomic snapshot.
        if read("/proc/self/cgroup")? != membership || read("/proc/self/mountinfo")? != mounts {
            return None;
        }
        cgroup_memory(&levels)
    }

    pub(super) fn observe() -> (Option<Memory>, Option<CgroupMemory>) {
        (
            read("/proc/meminfo").and_then(|s| parse_meminfo(&s)),
            visible_cgroup(),
        )
    }
}
