//! F18/F19 local resource observation. No reservation, process launch or remote telemetry.
use crate::inventory::{Limit, Memory};
#[cfg(target_os = "linux")]
use crate::inventory::{parse_limit, parse_meminfo};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct CpuQuota {
    pub quota_us: u64,
    pub period_us: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum CpuLimit {
    Unlimited,
    Quota(CpuQuota),
}

pub fn cpu_max(text: &str) -> Option<CpuLimit> {
    let mut fields = text.split_whitespace();
    let quota = fields.next()?;
    let period_us = fields.next()?.parse::<u64>().ok()?;
    if period_us == 0 || fields.next().is_some() {
        return None;
    }
    if quota == "max" {
        return Some(CpuLimit::Unlimited);
    }
    let quota_us = quota.parse::<u64>().ok()?;
    (quota_us > 0).then_some(CpuLimit::Quota(CpuQuota {
        quota_us,
        period_us,
    }))
}

/// Compare ratios without rounding or overflowing u64 products.
pub fn effective_cpu_limit(levels: &[CpuLimit]) -> Option<CpuLimit> {
    if levels.is_empty() {
        return None;
    }
    let mut min: Option<CpuQuota> = None;
    for limit in levels {
        if let CpuLimit::Quota(q) = limit {
            if q.quota_us == 0 || q.period_us == 0 {
                return None;
            }
            if min.is_none_or(|old| {
                u128::from(q.quota_us) * u128::from(old.period_us)
                    < u128::from(old.quota_us) * u128::from(q.period_us)
            }) {
                min = Some(*q);
            }
        }
    }
    Some(min.map_or(CpuLimit::Unlimited, CpuLimit::Quota))
}

/// Count canonical Linux cpulist ranges without allocating one entry per CPU.
pub fn cpuset_count(text: &str) -> Option<u64> {
    let text = text.trim();
    if text.is_empty() || text.len() > 16_384 {
        return None;
    }
    let mut end = None;
    let mut count = 0u64;
    for item in text.split(',') {
        let mut parts = item.split('-');
        let a = parts.next()?.parse::<u32>().ok()?;
        let b = match parts.next() {
            Some(s) => s.parse::<u32>().ok()?,
            None => a,
        };
        if parts.next().is_some() || a > b || end.is_some_and(|e| a <= e) {
            return None;
        }
        count = count.checked_add(u64::from(b) - u64::from(a) + 1)?;
        end = Some(b);
    }
    Some(count)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct MemoryLevel {
    pub hard: Limit,
    pub high: Limit,
    pub current: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct VisibleMemoryLimits {
    pub hard: Limit,
    pub high: Limit,
    pub hard_headroom: Option<u64>,
    pub high_headroom: Option<u64>,
}
pub fn memory_limits(levels: &[MemoryLevel]) -> Option<VisibleMemoryLimits> {
    if levels.is_empty() {
        return None;
    }
    fn reduce(iter: impl Iterator<Item = (Limit, u64)>) -> (Limit, Option<u64>) {
        let mut cap: Option<u64> = None;
        let mut room: Option<u64> = None;
        for (limit, current) in iter {
            if let Limit::Bytes(n) = limit {
                cap = Some(cap.map_or(n, |v| v.min(n)));
                let r = n.saturating_sub(current);
                room = Some(room.map_or(r, |v| v.min(r)));
            }
        }
        (cap.map_or(Limit::Unlimited, Limit::Bytes), room)
    }
    let (hard, hard_headroom) = reduce(levels.iter().map(|l| (l.hard, l.current)));
    let (high, high_headroom) = reduce(levels.iter().map(|l| (l.high, l.current)));
    Some(VisibleMemoryLimits {
        hard,
        high,
        hard_headroom,
        high_headroom,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Headroom {
    pub observed_upper_bound: u64,
    pub after_explicit_reserve: u64,
}
/// Diagnostic bound only: hidden ancestors, concurrent allocations, OS and driver
/// reservations can reduce it. Unknown coverage is not equivalent to unlimited.
pub fn headroom(
    memory: Option<Memory>,
    limits: Option<VisibleMemoryLimits>,
    reserve: u64,
) -> Option<Headroom> {
    let memory = memory?;
    let limits = limits?;
    if memory.visible_bytes == 0 || memory.available_bytes > memory.visible_bytes {
        return None;
    }
    let bound = memory
        .available_bytes
        .min(limits.hard_headroom.unwrap_or(u64::MAX))
        .min(limits.high_headroom.unwrap_or(u64::MAX));
    Some(Headroom {
        observed_upper_bound: bound,
        after_explicit_reserve: bound.saturating_sub(reserve),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct CpuCounters {
    pub total: u64,
    pub idle_and_wait: u64,
}
/// /proc/stat aggregate CPU: guest and guest_nice already included in user/nice.
pub fn cpu_counters(text: &str) -> Option<CpuCounters> {
    let mut lines = text
        .lines()
        .filter(|l| l.split_whitespace().next() == Some("cpu"));
    let mut fields = lines.next()?.split_whitespace().skip(1);
    if lines.next().is_some() {
        return None;
    }
    let mut values = [0u64; 8];
    for v in &mut values {
        *v = fields.next()?.parse().ok()?;
    }
    // Accept zero, one or two guest counters, not unknown future formats.
    for (i, v) in fields.enumerate() {
        if i >= 2 || v.parse::<u64>().is_err() {
            return None;
        }
    }
    let total = values.iter().try_fold(0u64, |a, b| a.checked_add(*b))?;
    let idle_and_wait = values[3].checked_add(values[4])?;
    Some(CpuCounters {
        total,
        idle_and_wait,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NetworkCounters {
    pub interface: String,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
}
/// Local aggregate interface counters only; no addresses or per-job attribution.
pub fn network_counters(text: &str) -> Option<Vec<NetworkCounters>> {
    if text.len() > 256 * 1024 {
        return None;
    }
    let mut lines = text.lines();
    if !lines.next()?.contains("Inter-|") || !lines.next()?.contains("bytes") {
        return None;
    }
    let mut result = Vec::new();
    for line in lines {
        let (name, data) = line.split_once(':')?;
        let name = name.trim();
        if name.is_empty()
            || name.len() > 64
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        {
            return None;
        }
        if result.len() >= 256 || result.iter().any(|r: &NetworkCounters| r.interface == name) {
            return None;
        }
        let values = data
            .split_whitespace()
            .map(str::parse::<u64>)
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        if values.len() != 16 {
            return None;
        }
        result.push(NetworkCounters {
            interface: name.to_owned(),
            rx_bytes: values[0],
            tx_bytes: values[8],
        });
    }
    result.sort_by(|a, b| a.interface.cmp(&b.interface));
    Some(result)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Sample {
    pub epoch: u64,
    pub elapsed_ms: u64,
    pub cpu: Option<CpuCounters>,
    pub network: Option<Vec<NetworkCounters>>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NetworkRate {
    pub interface: String,
    pub rx_bytes_per_second: u64,
    pub tx_bytes_per_second: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Delta {
    pub duration_ms: u64,
    pub cpu_busy_basis_points: Option<u16>,
    pub interfaces: Option<Vec<NetworkRate>>,
}
/// Never subtract across a collector incarnation or time regression. Individual
/// reset/disappeared counters become unknown; no counter is silently clamped.
pub fn delta(before: &Sample, after: &Sample) -> Option<Delta> {
    if before.epoch == 0 || before.epoch != after.epoch {
        return None;
    }
    let duration_ms = after.elapsed_ms.checked_sub(before.elapsed_ms)?;
    if duration_ms == 0 {
        return None;
    }
    let cpu_busy_basis_points = (|| {
        let (a, b) = (before.cpu?, after.cpu?);
        if a.idle_and_wait > a.total || b.idle_and_wait > b.total {
            return None;
        }
        let total = b.total.checked_sub(a.total)?;
        let idle = b.idle_and_wait.checked_sub(a.idle_and_wait)?;
        let busy = total.checked_sub(idle)?;
        if total == 0 {
            return None;
        }
        u16::try_from(u128::from(busy) * 10_000 / u128::from(total)).ok()
    })();
    let interfaces = (|| {
        let (a, b) = (before.network.as_ref()?, after.network.as_ref()?);
        if a.len() != b.len() || a.len() > 256 {
            return None;
        }
        let mut seen = std::collections::BTreeSet::new();
        let mut result = Vec::new();
        for (x, y) in a.iter().zip(b) {
            if x.interface != y.interface || !seen.insert(&x.interface) {
                return None;
            }
            let rate = |old: u64, new: u64| -> Option<u64> {
                u64::try_from(u128::from(new.checked_sub(old)?) * 1000 / u128::from(duration_ms))
                    .ok()
            };
            result.push(NetworkRate {
                interface: x.interface.clone(),
                rx_bytes_per_second: rate(x.rx_bytes, y.rx_bytes)?,
                tx_bytes_per_second: rate(x.tx_bytes, y.tx_bytes)?,
            });
        }
        Some(result)
    })();
    Some(Delta {
        duration_ms,
        cpu_busy_basis_points,
        interfaces,
    })
}

#[derive(Debug, Serialize)]
pub struct ResourceObservation {
    pub schema_version: u32,
    pub os: &'static str,
    pub kernel_memory: Option<Memory>,
    pub visible_memory_limits: Option<VisibleMemoryLimits>,
    pub visible_cpu_limit: Option<CpuLimit>,
    pub effective_cpuset_count: Option<u64>,
    pub cpu: Option<CpuCounters>,
    pub network: Option<Vec<NetworkCounters>>,
    pub hidden_ancestors_verified: bool,
    pub reservable_bytes: Option<u64>,
}

pub fn observe() -> ResourceObservation {
    #[cfg(target_os = "linux")]
    {
        linux::observe()
    }
    #[cfg(not(target_os = "linux"))]
    {
        ResourceObservation {
            schema_version: 1,
            os: std::env::consts::OS,
            kernel_memory: None,
            visible_memory_limits: None,
            visible_cpu_limit: None,
            effective_cpuset_count: None,
            cpu: None,
            network: None,
            hidden_ancestors_verified: false,
            reservable_bytes: None,
        }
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
    const ROOT: &str = "/sys/fs/cgroup";
    fn read(path: impl AsRef<Path>) -> Option<String> {
        let mut s = String::new();
        File::open(path)
            .ok()?
            .take(256 * 1024 + 1)
            .read_to_string(&mut s)
            .ok()?;
        (s.len() <= 256 * 1024).then_some(s)
    }
    fn limits() -> Option<(Option<VisibleMemoryLimits>, Option<CpuLimit>, Option<u64>)> {
        let mounts = read("/proc/self/mountinfo")?;
        let mut found = 0;
        for l in mounts.lines() {
            let (left, right) = l.split_once(" - ")?;
            let mut fields = left.split_whitespace();
            let root = fields.nth(3)?;
            let target = fields.next()?;
            if target == ROOT {
                if root != "/" || right.split_whitespace().next() != Some("cgroup2") {
                    return None;
                }
                found += 1;
            }
        }
        if found != 1 {
            return None;
        }
        let membership = read("/proc/self/cgroup")?;
        let mut groups = membership.lines().filter_map(|l| l.strip_prefix("0::"));
        let raw = groups.next()?;
        if groups.next().is_some()
            || !raw.starts_with('/')
            || raw.contains('\\')
            || raw.split('/').any(|p| p == "." || p == "..")
        {
            return None;
        }
        let rel = Path::new(raw).strip_prefix("/").ok()?;
        if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
            return None;
        }
        let root = Path::new(ROOT);
        let group = root.join(rel);
        let cpuset = read(group.join("cpuset.cpus.effective")).and_then(|s| cpuset_count(&s));
        let mut memory = Vec::new();
        let mut cpu = Vec::new();
        let (mut mem_complete, mut cpu_complete) = (true, true);
        for p in group.ancestors() {
            if !p.starts_with(root) {
                break;
            }
            let m = (|| {
                Some(MemoryLevel {
                    hard: parse_limit(&read(p.join("memory.max"))?)?,
                    high: parse_limit(&read(p.join("memory.high"))?)?,
                    current: read(p.join("memory.current"))?.trim().parse().ok()?,
                })
            })();
            if let Some(m) = m {
                memory.push(m);
            } else {
                mem_complete = false;
            }
            if let Some(c) = read(p.join("cpu.max")).and_then(|s| cpu_max(&s)) {
                cpu.push(c);
            } else {
                cpu_complete = false;
            }
            if p == root {
                break;
            }
        }
        if read("/proc/self/mountinfo")? != mounts || read("/proc/self/cgroup")? != membership {
            return None;
        }
        Some((
            if mem_complete {
                memory_limits(&memory)
            } else {
                None
            },
            if cpu_complete {
                effective_cpu_limit(&cpu)
            } else {
                None
            },
            cpuset,
        ))
    }
    pub(super) fn observe() -> ResourceObservation {
        let (visible_memory_limits, visible_cpu_limit, effective_cpuset_count) =
            limits().unwrap_or((None, None, None));
        ResourceObservation {
            schema_version: 1,
            os: std::env::consts::OS,
            kernel_memory: read("/proc/meminfo").and_then(|s| parse_meminfo(&s)),
            visible_memory_limits,
            visible_cpu_limit,
            effective_cpuset_count,
            cpu: read("/proc/stat").and_then(|s| cpu_counters(&s)),
            network: read("/proc/net/dev").and_then(|s| network_counters(&s)),
            hidden_ancestors_verified: false,
            reservable_bytes: None,
        }
    }
}
