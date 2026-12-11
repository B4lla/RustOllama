//! F20/F20a offline evidence contracts. Never starts RPC or authorizes a node.
//! Receipts are supplied by a trusted future collector; structural checks are not
//! proof of physical placement, isolation, provenance or numerical quality.
use std::collections::{BTreeMap, BTreeSet};

pub type Digest = [u8; 32];
pub type Node = u64;
pub type Device = u64;
pub type Link = u64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Limit,
    Duplicate,
    Revision,
    Placement,
    Counters,
    Phase,
    Incomplete,
    NotComparable,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "rpc-journal", derive(serde::Serialize, serde::Deserialize))]
pub enum Backend {
    Cpu,
    Cuda,
    Vulkan,
    Sycl,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cache {
    Cold,
    Warm,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Completed,
    Interrupted,
    Failed,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cleanup {
    Unconfirmed,
    ConfirmedByHost,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "rpc-journal", derive(serde::Serialize, serde::Deserialize))]
pub struct Limits {
    pub devices: usize,
    pub ranges: usize,
    pub links: usize,
}

/// Digests refer to external evidence, not an asserted upstream version string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "rpc-journal", derive(serde::Serialize, serde::Deserialize))]
pub struct Workload {
    pub model: Digest,
    pub runtime_revision: Digest,
    pub protocol_revision: Digest,
    // Canonical workload (prompt, tokenizer/template, quant, sampling, seed,
    // context, batch, output budget); canonical encoding remains a pending ADR.
    pub configuration: Digest,
    pub layer_count: u32,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "rpc-journal", derive(serde::Serialize, serde::Deserialize))]
pub struct DeviceReceipt {
    pub id: Device,
    pub node: Node,
    pub backend: Backend,
    pub runtime_revision: Digest,
    pub protocol_revision: Digest,
    pub build_evidence: Digest,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "rpc-journal", derive(serde::Serialize, serde::Deserialize))]
pub struct LayerRange {
    pub start: u32,
    pub end: u32,
    pub device: Device,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "rpc-journal", derive(serde::Serialize, serde::Deserialize))]
pub struct LinkReceipt {
    pub id: Link,
    pub remote: Node,
    pub route_evidence: Digest,
}

/// Requested split ratios are intentionally absent: this is observed placement.
/// Ranges are half-open, in effective order, and cover transformer layers only.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "rpc-journal", derive(serde::Serialize, serde::Deserialize))]
pub struct Placement {
    pub coordinator: Node,
    pub devices: Vec<DeviceReceipt>,
    pub ranges: Vec<LayerRange>,
    pub links: Vec<LinkReceipt>,
    pub evidence: Digest, // raw placement including KV, head, buffers, etc. separately
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacementSummary {
    pub nodes: usize,
    pub layer_devices: usize,
    pub contiguous_per_device: bool,
}
fn valid_digest(d: Digest) -> bool {
    d != [0; 32]
}

impl Placement {
    pub fn validate(&self, workload: Workload, limits: Limits) -> Result<PlacementSummary, Error> {
        if self.devices.len() > limits.devices
            || self.ranges.len() > limits.ranges
            || self.links.len() > limits.links
        {
            return Err(Error::Limit);
        }
        if self.coordinator == 0
            || workload.layer_count == 0
            || !valid_digest(self.evidence)
            || ![
                workload.model,
                workload.runtime_revision,
                workload.protocol_revision,
                workload.configuration,
            ]
            .into_iter()
            .all(valid_digest)
        {
            return Err(Error::Invalid);
        }
        let mut devices = BTreeMap::new();
        for d in &self.devices {
            if d.id == 0 || d.node == 0 || !valid_digest(d.build_evidence) {
                return Err(Error::Invalid);
            }
            if d.runtime_revision != workload.runtime_revision
                || d.protocol_revision != workload.protocol_revision
            {
                return Err(Error::Revision);
            }
            if devices.insert(d.id, d.node).is_some() {
                return Err(Error::Duplicate);
            }
        }
        let mut nodes = BTreeSet::new();
        let mut used = BTreeSet::new();
        let mut previous = None;
        let mut contiguous = true;
        let mut cursor = 0;
        for r in &self.ranges {
            if r.start != cursor || r.end <= r.start || r.end > workload.layer_count {
                return Err(Error::Placement);
            }
            let node = devices.get(&r.device).ok_or(Error::Placement)?;
            nodes.insert(*node);
            if previous != Some(r.device) && !used.insert(r.device) {
                contiguous = false;
            }
            previous = Some(r.device);
            cursor = r.end;
        }
        if cursor != workload.layer_count
            || used.len() != devices.len()
            || !nodes.contains(&self.coordinator)
        {
            return Err(Error::Placement);
        }
        // Lab candidate: coordinator plus at most two workers, one measured
        // coordinator route per worker. No striping or worker-to-worker claims.
        if nodes.len() > 3 {
            return Err(Error::Limit);
        }
        let mut link_ids = BTreeSet::new();
        let mut remotes = BTreeSet::new();
        for l in &self.links {
            if l.id == 0
                || l.remote == self.coordinator
                || !nodes.contains(&l.remote)
                || !valid_digest(l.route_evidence)
            {
                return Err(Error::Invalid);
            }
            if !link_ids.insert(l.id) || !remotes.insert(l.remote) {
                return Err(Error::Duplicate);
            }
        }
        if remotes.len() != nodes.len() - 1 {
            return Err(Error::Placement);
        }
        Ok(PlacementSummary {
            nodes: nodes.len(),
            layer_devices: used.len(),
            contiguous_per_device: contiguous,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Load,
    Prefill,
    Decode,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Counter {
    pub link: Link,
    pub epoch: u64,
    pub sent: u64,
    pub received: u64,
}
/// A snapshot is one boundary of a measured interval; time is monotonic on the
/// collector, not synchronized wall time across workers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub micros: u64,
    pub counters: Vec<Counter>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhaseReceipt {
    pub phase: Phase,
    pub tokens: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CacheReceipt {
    pub condition: Cache,
    pub evidence: Digest,
    pub hit_bytes: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunReceipt {
    pub id: u64,
    pub workload: Workload,
    pub placement: Placement,
    pub cache: CacheReceipt,
    pub evidence: Digest, // raw counters/timing, logs and quality artifacts
    pub outcome: Outcome,
    pub cleanup: Cleanup,
    pub boundaries: Vec<Snapshot>,
    pub phases: Vec<PhaseReceipt>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Traffic {
    pub link: Link,
    pub sent: u64,
    pub received: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhaseSummary {
    pub phase: Phase,
    pub elapsed_micros: u64,
    pub tokens: u64,
    pub traffic: Vec<Traffic>,
}
impl PhaseSummary {
    // Exact numerator/denominator, not integer-truncated or theoretical bytes/token.
    // Sum coordinator-observed directions per link once; not a tensor payload count.
    pub fn bytes_per_token(&self) -> Option<(u128, u64)> {
        if self.phase != Phase::Decode || self.tokens == 0 || self.traffic.is_empty() {
            return None;
        }
        let bytes = self
            .traffic
            .iter()
            .map(|t| u128::from(t.sent) + u128::from(t.received))
            .sum();
        Some((bytes, self.tokens))
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunSummary {
    pub placement: PlacementSummary,
    pub phases: Vec<PhaseSummary>,
    pub outcome: Outcome,
    pub cleanup: Cleanup,
}

fn counter_map(
    snapshot: &Snapshot,
    links: &BTreeSet<Link>,
) -> Result<BTreeMap<Link, Counter>, Error> {
    if snapshot.counters.len() != links.len() {
        return Err(Error::Counters);
    }
    let mut result = BTreeMap::new();
    for c in &snapshot.counters {
        if c.epoch == 0 || !links.contains(&c.link) || result.insert(c.link, *c).is_some() {
            return Err(Error::Counters);
        }
    }
    Ok(result)
}
impl RunReceipt {
    pub fn summarize(&self, limits: Limits) -> Result<RunSummary, Error> {
        if self.id == 0 || !valid_digest(self.evidence) || !valid_digest(self.cache.evidence) {
            return Err(Error::Invalid);
        }
        let placement = self.placement.validate(self.workload, limits)?;
        let count = self.phases.len();
        if count > 3 || self.boundaries.len() != count + 1 {
            return Err(Error::Phase);
        }
        if self.outcome == Outcome::Completed && count != 3 {
            return Err(Error::Incomplete);
        }
        let links = self.placement.links.iter().map(|l| l.id).collect();
        let mut previous = counter_map(&self.boundaries[0], &links)?;
        let mut summaries = Vec::with_capacity(count);
        let order = [Phase::Load, Phase::Prefill, Phase::Decode];
        for (i, phase) in self.phases.iter().enumerate() {
            if phase.phase != order[i]
                || (phase.phase == Phase::Load && phase.tokens != 0)
                || (phase.phase != Phase::Load && phase.tokens == 0)
            {
                return Err(Error::Phase);
            }
            let end = &self.boundaries[i + 1];
            let elapsed = end
                .micros
                .checked_sub(self.boundaries[i].micros)
                .filter(|n| *n > 0)
                .ok_or(Error::Counters)?;
            let current = counter_map(end, &links)?;
            let mut traffic = Vec::with_capacity(links.len());
            for (id, c) in &current {
                let p = previous.get(id).ok_or(Error::Counters)?;
                if p.epoch != c.epoch {
                    return Err(Error::Counters);
                }
                traffic.push(Traffic {
                    link: *id,
                    sent: c.sent.checked_sub(p.sent).ok_or(Error::Counters)?,
                    received: c.received.checked_sub(p.received).ok_or(Error::Counters)?,
                });
            }
            summaries.push(PhaseSummary {
                phase: phase.phase,
                elapsed_micros: elapsed,
                tokens: phase.tokens,
                traffic,
            });
            previous = current;
        }
        Ok(RunSummary {
            placement,
            phases: summaries,
            outcome: self.outcome,
            cleanup: self.cleanup,
        })
    }
}

/// Cold/warm pair must differ only in cache condition and run evidence. No cache
/// hit inference, no speedup promise and no automatic quality/compatibility gate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheComparison {
    pub cold_load: PhaseSummary,
    pub warm_load: PhaseSummary,
}
pub fn compare_cache(
    cold: &RunReceipt,
    warm: &RunReceipt,
    limits: Limits,
) -> Result<CacheComparison, Error> {
    let c = cold.summarize(limits)?;
    let w = warm.summarize(limits)?;
    if cold.id == warm.id
        || cold.evidence == warm.evidence
        || cold.cache.evidence == warm.cache.evidence
        || cold.workload != warm.workload
        || cold.placement.coordinator != warm.placement.coordinator
        || cold.placement.devices != warm.placement.devices
        || cold.placement.ranges != warm.placement.ranges
        || cold.placement.links != warm.placement.links
        || cold.cache.condition != Cache::Cold
        || warm.cache.condition != Cache::Warm
        || c.outcome != Outcome::Completed
        || w.outcome != Outcome::Completed
        || c.cleanup != Cleanup::ConfirmedByHost
        || w.cleanup != Cleanup::ConfirmedByHost
        || c.phases[1].tokens != w.phases[1].tokens
    {
        return Err(Error::NotComparable);
    }
    Ok(CacheComparison {
        cold_load: c.phases[0].clone(),
        warm_load: w.phases[0].clone(),
    })
}

/// The host must review logits/tokens and task quality separately. A reference
/// to quality artifacts is required, but this function cannot judge their content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaselineComparison {
    pub local: RunSummary,
    pub distributed: RunSummary,
    pub quality_evidence: Digest,
}
pub fn compare_baseline(
    local: &RunReceipt,
    distributed: &RunReceipt,
    quality_evidence: Digest,
    limits: Limits,
) -> Result<BaselineComparison, Error> {
    let l = local.summarize(limits)?;
    let d = distributed.summarize(limits)?;
    if !valid_digest(quality_evidence)
        || local.id == distributed.id
        || local.evidence == distributed.evidence
        || local.workload != distributed.workload
        || local.cache.condition != distributed.cache.condition
        || local.placement.coordinator != distributed.placement.coordinator
        || l.placement.nodes != 1
        || d.placement.nodes < 2
        || l.outcome != Outcome::Completed
        || d.outcome != Outcome::Completed
        || l.cleanup != Cleanup::ConfirmedByHost
        || d.cleanup != Cleanup::ConfirmedByHost
        || l.phases[1].tokens != d.phases[1].tokens
    {
        return Err(Error::NotComparable);
    }
    Ok(BaselineComparison {
        local: l,
        distributed: d,
        quality_evidence,
    })
}
