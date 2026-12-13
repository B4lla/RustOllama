//! F21/F21a offline ranking and admission. No measurement, execution or I/O.
//! IDs, pool topology and receipts are supplied by a future trusted collector.
use std::collections::{BTreeMap, BTreeSet};

pub type Digest = [u8; 32];
pub type PoolId = u64;
pub type CandidateId = u64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Limit,
    Duplicate,
    Overflow,
    UnknownPool,
    Insufficient,
    UnknownJob,
    ReleaseUnconfirmed,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PoolKind {
    DedicatedVram,
    HostRam,
}
/// CPU, iGPU and NPU sharing RAM MUST use the same physical pool ID.
/// Remote RAM is a separate pool, never added to local RAM. SSD is not a pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pool {
    pub id: PoolId,
    pub node: u64,
    pub kind: PoolKind,
    /// Host-verified total budget for this ledger, before explicit reserves.
    /// Not total installed RAM, nor an instantaneous free-memory counter.
    pub budget: u64,
    pub os_reserve: u64,
    pub margin: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Demand {
    pub pool: PoolId,
    pub weights: u64,
    pub kv: u64,
    pub scratch: u64,
    pub other: u64,
}
impl Demand {
    fn total(self) -> Result<u64, Error> {
        let total = self
            .weights
            .checked_add(self.kv)
            .and_then(|v| v.checked_add(self.scratch))
            .and_then(|v| v.checked_add(self.other))
            .ok_or(Error::Overflow)?;
        if total == 0 {
            return Err(Error::Invalid);
        }
        Ok(total)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub pools: usize,
    pub demands: usize,
    pub candidates: usize,
    pub jobs: usize,
}
#[derive(Debug)]
struct Allocation {
    by_pool: BTreeMap<PoolId, u64>,
    active: bool,
}
/// Single-owner, immutable budget snapshot. Never reconstruct while jobs exist.
/// Released job IDs remain fenced for the lifetime of the ledger.
#[derive(Debug)]
pub struct Ledger {
    pools: BTreeMap<PoolId, Pool>,
    jobs: BTreeMap<u64, Allocation>,
    limits: Limits,
}
/// Borrowed proof of an exact active accounting allocation. It cannot
/// outlive the ledger borrow or be constructed from untrusted pool IDs.
pub struct ActiveAllocation<'a> {
    job: u64,
    totals: &'a BTreeMap<PoolId, u64>,
    pools: &'a BTreeMap<PoolId, Pool>,
}
impl ActiveAllocation<'_> {
    pub fn job(&self) -> u64 {
        self.job
    }
    /// Physical node, pool and reserved byte count.
    pub fn pools(&self) -> impl Iterator<Item = (u64, PoolId, u64)> + '_ {
        self.totals
            .iter()
            .filter_map(|(&id, &bytes)| self.pools.get(&id).map(|p| (p.node, id, bytes)))
    }
}
impl Ledger {
    /// Verify the actual F21 reservation rather than creating a second ledger.
    pub fn active_allocation(
        &self,
        job: u64,
        demands: &[Demand],
    ) -> Result<ActiveAllocation<'_>, Error> {
        let expected = self.aggregate(demands)?;
        let allocation = self.jobs.get(&job).ok_or(Error::UnknownJob)?;
        if !allocation.active {
            return Err(Error::UnknownJob);
        }
        if allocation.by_pool != expected {
            return Err(Error::Invalid);
        }
        Ok(ActiveAllocation {
            job,
            totals: &allocation.by_pool,
            pools: &self.pools,
        })
    }

    pub fn new(pools: &[Pool], limits: Limits) -> Result<Self, Error> {
        if pools.is_empty()
            || pools.len() > limits.pools
            || limits.demands == 0
            || limits.jobs == 0
            || limits.candidates == 0
        {
            return Err(Error::Limit);
        }
        let mut map = BTreeMap::new();
        let mut host_nodes = BTreeSet::new();
        for p in pools {
            if p.id == 0
                || p.node == 0
                || p.budget == 0
                || p.os_reserve
                    .checked_add(p.margin)
                    .is_none_or(|v| v > p.budget)
            {
                return Err(Error::Invalid);
            }
            if p.kind == PoolKind::HostRam && !host_nodes.insert(p.node) {
                return Err(Error::Duplicate);
            }
            if map.insert(p.id, *p).is_some() {
                return Err(Error::Duplicate);
            }
        }
        Ok(Self {
            pools: map,
            jobs: BTreeMap::new(),
            limits,
        })
    }
    fn aggregate(&self, demands: &[Demand]) -> Result<BTreeMap<PoolId, u64>, Error> {
        if demands.is_empty() || demands.len() > self.limits.demands {
            return Err(Error::Limit);
        }
        let mut totals: BTreeMap<PoolId, u64> = BTreeMap::new();
        for d in demands {
            if !self.pools.contains_key(&d.pool) {
                return Err(Error::UnknownPool);
            }
            let sum = totals.entry(d.pool).or_default();
            *sum = sum.checked_add(d.total()?).ok_or(Error::Overflow)?;
        }
        Ok(totals)
    }
    pub fn available(&self, id: PoolId) -> Result<u64, Error> {
        let p = self.pools.get(&id).ok_or(Error::UnknownPool)?;
        let mut free = p.budget - p.os_reserve - p.margin;
        for job in self.jobs.values().filter(|j| j.active) {
            free = free
                .checked_sub(job.by_pool.get(&id).copied().unwrap_or(0))
                .ok_or(Error::Insufficient)?;
        }
        Ok(free)
    }
    fn check(&self, totals: &BTreeMap<PoolId, u64>) -> Result<(), Error> {
        for (&id, &bytes) in totals {
            if bytes > self.available(id)? {
                return Err(Error::Insufficient);
            }
        }
        Ok(())
    }
    /// Memory-only reservation, not launch authorization or an OS allocation.
    pub fn reserve(&mut self, job: u64, demands: &[Demand]) -> Result<(), Error> {
        if job == 0 {
            return Err(Error::Invalid);
        }
        if self.jobs.contains_key(&job) {
            return Err(Error::Duplicate);
        }
        if self.jobs.len() >= self.limits.jobs {
            return Err(Error::Limit);
        }
        let totals = self.aggregate(demands)?;
        self.check(&totals)?;
        self.jobs.insert(
            job,
            Allocation {
                by_pool: totals,
                active: true,
            },
        );
        Ok(())
    }
    /// Cancellation, timeout and disconnect do not prove physical release.
    pub fn release(&mut self, job: u64, confirmed_by_host: bool) -> Result<(), Error> {
        let entry = self.jobs.get_mut(&job).ok_or(Error::UnknownJob)?;
        if !entry.active {
            return Err(Error::UnknownJob);
        }
        if !confirmed_by_host {
            return Err(Error::ReleaseUnconfirmed);
        }
        entry.active = false;
        Ok(())
    }
}

/// The workload digest covers model hash, quantization, tokenizer, prompt,
/// sampling, batch/slots, KV and requested token counts, excluding context.
/// Environment covers runtime/protocol, drivers, hardware, route/link and
/// exact placement/configuration. Canonical encoding is not defined here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    pub workload: Digest,
    pub environment: Digest,
    pub context: u32,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cache {
    Cold,
    Warm,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timing {
    pub load_us: u64,
    pub prefill_us: u64,
    pub decode_us: u64,
    pub output_tokens: u64,
    pub average_power_mw: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Receipt {
    pub key: Key,
    pub evidence: Digest,
    pub quality_evidence: Digest,
    pub observed_at: u64,
    pub completed_and_cleaned: bool,
    pub quality_accepted_by_host: bool,
    pub cache: Cache,
    pub timing: Timing,
    /// Peak incremental allocation measured per physical pool, including all
    /// weights, KV, temporaries and other runtime bytes. No duplicate aliases.
    pub peaks: Vec<(PoolId, u64)>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub id: CandidateId,
    pub key: Key,
    pub coordinator: u64,
    /// Host-supplied effective topology, not inferred from memory size.
    pub nodes: Vec<u64>,
    pub demands: Vec<Demand>,
    pub receipt: Option<Receipt>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Profile {
    MaximumPerformance,
    MaximumCapacity,
    #[default]
    Balanced,
    LowPower,
    MinimumLatency,
    Manual(CandidateId),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Request {
    pub workload: Digest,
    pub context: u32,
    pub cache: Cache,
    pub output_tokens: u64,
    pub now: u64,
    pub max_age: u64,
    /// Number of equivalent requests amortizing a measured initial load.
    pub amortize_over: u64,
    pub top_k: usize,
    pub profile: Profile,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exclusion {
    InvalidTopology,
    Workload,
    MissingEvidence,
    StaleEvidence,
    ChangedEnvironment,
    Quality,
    Incomplete,
    NotComparable,
    Memory(Error),
    MissingPower,
    PeakMismatch,
    NotManualChoice,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ranked {
    pub id: CandidateId,
    pub context: u32,
    pub local: bool,
    pub score: u128,
}
#[derive(Debug, PartialEq, Eq)]
pub struct Plan {
    pub ranked: Vec<Ranked>,
    pub excluded: Vec<(CandidateId, Exclusion)>,
}

fn evaluate(ledger: &Ledger, c: &Candidate, r: Request) -> Result<Ranked, Exclusion> {
    if c.nodes.len() > ledger.limits.pools {
        return Err(Exclusion::InvalidTopology);
    }
    let nodes: BTreeSet<_> = c.nodes.iter().copied().collect();
    if c.id == 0
        || c.coordinator == 0
        || nodes.contains(&0)
        || !nodes.contains(&c.coordinator)
        || nodes.len() != c.nodes.len()
        || nodes.len() > ledger.limits.pools
    {
        return Err(Exclusion::InvalidTopology);
    }
    if c.key.workload != r.workload
        || c.key.environment == [0; 32]
        || c.key.context == 0
        || (if r.profile == Profile::MaximumCapacity {
            c.key.context < r.context
        } else {
            c.key.context != r.context
        })
    {
        return Err(Exclusion::Workload);
    }
    if let Profile::Manual(id) = r.profile {
        if id != c.id {
            return Err(Exclusion::NotManualChoice);
        }
    }
    let receipt = c.receipt.as_ref().ok_or(Exclusion::MissingEvidence)?;
    if receipt.key != c.key {
        return Err(Exclusion::ChangedEnvironment);
    }
    if receipt.evidence == [0; 32] {
        return Err(Exclusion::MissingEvidence);
    }
    if receipt.observed_at > r.now || r.now - receipt.observed_at > r.max_age {
        return Err(Exclusion::StaleEvidence);
    }
    if !receipt.completed_and_cleaned {
        return Err(Exclusion::Incomplete);
    }
    if !receipt.quality_accepted_by_host || receipt.quality_evidence == [0; 32] {
        return Err(Exclusion::Quality);
    }
    let t = receipt.timing;
    if receipt.cache != r.cache
        || t.output_tokens != r.output_tokens
        || t.prefill_us == 0
        || t.decode_us == 0
    {
        return Err(Exclusion::NotComparable);
    }
    let totals = ledger.aggregate(&c.demands).map_err(Exclusion::Memory)?;
    let demand_nodes: BTreeSet<_> = totals
        .keys()
        .filter_map(|id| ledger.pools.get(id).map(|p| p.node))
        .collect();
    if nodes != demand_nodes {
        return Err(Exclusion::InvalidTopology);
    }
    if receipt.peaks.len() != totals.len() {
        return Err(Exclusion::PeakMismatch);
    }
    let mut seen = BTreeSet::new();
    for &(id, peak) in &receipt.peaks {
        if peak == 0 || !seen.insert(id) || totals.get(&id).is_none_or(|&reserved| reserved < peak)
        {
            return Err(Exclusion::PeakMismatch);
        }
    }
    ledger.check(&totals).map_err(Exclusion::Memory)?;
    let load = u128::from(t.load_us).div_ceil(u128::from(r.amortize_over));
    let score = match r.profile {
        Profile::MaximumPerformance => u128::from(t.decode_us), // fixed output count, measured throughput
        Profile::MaximumCapacity => u128::from(u32::MAX - c.key.context), // greatest tested context
        Profile::LowPower => u128::from(
            t.average_power_mw
                .filter(|&p| p > 0)
                .ok_or(Exclusion::MissingPower)?,
        ),
        Profile::MinimumLatency => {
            u128::from(t.load_us) + u128::from(t.prefill_us) + u128::from(t.decode_us)
        }
        Profile::Balanced | Profile::Manual(_) => {
            load + u128::from(t.prefill_us) + u128::from(t.decode_us)
        }
    };
    Ok(Ranked {
        id: c.id,
        context: c.key.context,
        local: nodes.len() == 1,
        score,
    })
}

/// Ranks only supplied, exact measured candidates. No topology generation,
/// extrapolation, automatic migration or fallback to an unmeasured candidate.
pub fn rank(ledger: &Ledger, candidates: &[Candidate], request: Request) -> Result<Plan, Error> {
    if request.workload == [0; 32]
        || request.context == 0
        || request.output_tokens == 0
        || request.amortize_over == 0
        || request.top_k == 0
    {
        return Err(Error::Invalid);
    }
    if candidates.len() > ledger.limits.candidates || request.top_k > ledger.limits.candidates {
        return Err(Error::Limit);
    }
    let mut ids = BTreeSet::new();
    let mut plan = Plan {
        ranked: Vec::new(),
        excluded: Vec::new(),
    };
    for c in candidates {
        if !ids.insert(c.id) {
            return Err(Error::Duplicate);
        }
        match evaluate(ledger, c, request) {
            Ok(v) => plan.ranked.push(v),
            Err(e) => plan.excluded.push((c.id, e)),
        }
    }
    // Local wins ties, never overrides a faster measured configuration.
    plan.ranked.sort_by_key(|v| (v.score, !v.local, v.id));
    plan.ranked.truncate(request.top_k);
    Ok(plan)
}
