//! F23 isolated evidence and credit accounting. No sockets, wire protocol,
//! network configuration, physical allocation, authorization or feature activation.
use std::collections::BTreeMap;

pub type Digest = [u8; 32];
fn present(value: Digest) -> bool {
    value != [0; 32]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    NotComparable,
    MissingEvidence,
    Stale,
    Busy,
    Backpressure,
    UnknownTicket,
    CleanupUnconfirmed,
    Exhausted,
}

/// The host must attest an actual bound IP path in both directions. A nominal
/// adapter speed, cable type or RDMA advertisement is not evidence of a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinkTrial {
    pub peer_pair: Digest,
    pub route: Digest,
    pub method: Digest,
    pub evidence: Digest,
    pub observed_at: u64,
    pub streams: u32,
    pub outbound_bps: u64,
    pub inbound_bps: u64,
    pub rtt_micros: u64,
    pub both_endpoints_bound: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinkComparison {
    pub baseline_bottleneck_bps: u64,
    pub candidate_bottleneck_bps: u64,
    pub baseline_rtt_micros: u64,
    pub candidate_rtt_micros: u64,
}

/// Compare separate paths for a future session; never selects or migrates one.
/// `method` must bind measurement duration, load, protocol and stream count.
pub fn compare_links(
    baseline: LinkTrial,
    candidate: LinkTrial,
    now: u64,
    max_age: u64,
) -> Result<LinkComparison, Error> {
    if max_age == 0 {
        return Err(Error::Invalid);
    }
    for t in [baseline, candidate] {
        if ![t.peer_pair, t.route, t.method, t.evidence]
            .into_iter()
            .all(present)
            || t.streams == 0
            || t.outbound_bps == 0
            || t.inbound_bps == 0
            || t.rtt_micros == 0
        {
            return Err(Error::Invalid);
        }
        if !t.both_endpoints_bound {
            return Err(Error::MissingEvidence);
        }
        if now
            .checked_sub(t.observed_at)
            .is_none_or(|age| age > max_age)
        {
            return Err(Error::Stale);
        }
    }
    if baseline.peer_pair != candidate.peer_pair
        || baseline.method != candidate.method
        || baseline.streams != candidate.streams
        || baseline.route == candidate.route
        || baseline.evidence == candidate.evidence
    {
        return Err(Error::NotComparable);
    }
    Ok(LinkComparison {
        baseline_bottleneck_bps: baseline.outbound_bps.min(baseline.inbound_bps),
        candidate_bottleneck_bps: candidate.outbound_bps.min(candidate.inbound_bps),
        baseline_rtt_micros: baseline.rtt_micros,
        candidate_rtt_micros: candidate.rtt_micros,
    })
}

/// Identical model, workload, hardware, runtime, route, measurement procedure,
/// quality policy and stability protocol are bound in `scenario` by the host.
/// Variant describes exactly the changed optimization configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Trial {
    pub scenario: Digest,
    pub variant: Digest,
    pub evidence: Digest,
    pub observed_at: u64,
    pub completed: u32,
    pub attempted: u32,
    pub elapsed_micros: u64,
    pub energy_millijoules: Option<u64>,
    pub quality_passed: Option<bool>,
    pub stability_passed: Option<bool>,
}

/// No defaults: the caller supplies the approved measurement policy. Integer
/// basis points are exact, and zero improvement is not accepted as a gain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    pub min_runs: u32,
    pub min_time_gain_bps: u16,
    pub max_energy_increase_bps: u16,
    pub max_age: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    KeepDisabled,
    RejectQualityOrStability,
    RejectPerformance,
    RejectEnergy,
    EligibleForReview,
}

/// A positive result is eligibility for review only, never permission to turn
/// on an optimization. F21/F22, security and actual physical gates remain open.
pub fn evaluate(
    baseline: Trial,
    candidate: Trial,
    policy: Policy,
    now: u64,
    experiment_opt_in: bool,
) -> Result<Decision, Error> {
    if !experiment_opt_in {
        return Ok(Decision::KeepDisabled);
    }
    if policy.min_runs == 0
        || policy.max_age == 0
        || policy.min_time_gain_bps == 0
        || policy.min_time_gain_bps > 10_000
        || policy.max_energy_increase_bps > 10_000
    {
        return Err(Error::Invalid);
    }
    for t in [baseline, candidate] {
        if ![t.scenario, t.variant, t.evidence].into_iter().all(present)
            || t.attempted < policy.min_runs
            || t.completed > t.attempted
            || t.elapsed_micros == 0
            || t.energy_millijoules == Some(0)
        {
            return Err(Error::Invalid);
        }
        if now
            .checked_sub(t.observed_at)
            .is_none_or(|age| age > policy.max_age)
        {
            return Err(Error::Stale);
        }
    }
    if baseline.scenario != candidate.scenario
        || baseline.variant == candidate.variant
        || baseline.evidence == candidate.evidence
        || baseline.attempted != candidate.attempted
    {
        return Err(Error::NotComparable);
    }
    for t in [baseline, candidate] {
        if t.completed != t.attempted
            || t.quality_passed == Some(false)
            || t.stability_passed == Some(false)
        {
            return Ok(Decision::RejectQualityOrStability);
        }
        if t.quality_passed.is_none() || t.stability_passed.is_none() {
            return Err(Error::MissingEvidence);
        }
    }
    let (Some(base_energy), Some(candidate_energy)) =
        (baseline.energy_millijoules, candidate.energy_millijoules)
    else {
        return Err(Error::MissingEvidence);
    };
    if u128::from(candidate.elapsed_micros) * 10_000
        > u128::from(baseline.elapsed_micros) * (10_000 - u128::from(policy.min_time_gain_bps))
    {
        return Ok(Decision::RejectPerformance);
    }
    if u128::from(candidate_energy) * 10_000
        > u128::from(base_energy) * (10_000 + u128::from(policy.max_energy_increase_bps))
    {
        return Ok(Decision::RejectEnergy);
    }
    Ok(Decision::EligibleForReview)
}

/// Single-owner accounting for outstanding binary buffer credits, not an
/// allocator. Caller must charge actual allocation capacity, including copies.
/// One window per future session; tickets never repeat within a window.
#[derive(Debug)]
pub struct CreditWindow {
    max_bytes: u64,
    max_in_flight: usize,
    max_chunk: u64,
    used: u64,
    next: u64,
    stopped: bool,
    pending: BTreeMap<u64, u64>,
}
impl CreditWindow {
    pub fn new(max_bytes: u64, max_in_flight: usize, max_chunk: u64) -> Result<Self, Error> {
        if max_bytes == 0 || max_in_flight == 0 || max_chunk == 0 || max_chunk > max_bytes {
            return Err(Error::Invalid);
        }
        Ok(Self {
            max_bytes,
            max_in_flight,
            max_chunk,
            used: 0,
            next: 1,
            stopped: false,
            pending: BTreeMap::new(),
        })
    }
    pub fn reserve(&mut self, bytes: u64) -> Result<u64, Error> {
        if self.stopped {
            return Err(Error::Busy);
        }
        if bytes == 0 || bytes > self.max_chunk {
            return Err(Error::Invalid);
        }
        if self.pending.len() >= self.max_in_flight || bytes > self.max_bytes - self.used {
            return Err(Error::Backpressure);
        }
        let ticket = self.next;
        self.next = self.next.checked_add(1).ok_or(Error::Exhausted)?;
        self.pending.insert(ticket, bytes);
        self.used += bytes;
        Ok(ticket)
    }
    /// A timeout/cancellation/route loss does not release outstanding credits.
    pub fn stop(&mut self) {
        self.stopped = true;
    }
    pub fn release(&mut self, ticket: u64, cleanup_confirmed: bool) -> Result<(), Error> {
        if !self.pending.contains_key(&ticket) {
            return Err(Error::UnknownTicket);
        }
        if !cleanup_confirmed {
            return Err(Error::CleanupUnconfirmed);
        }
        let bytes = self.pending.remove(&ticket).ok_or(Error::UnknownTicket)?;
        self.used -= bytes;
        Ok(())
    }
    pub fn used_bytes(&self) -> u64 {
        self.used
    }
    pub fn drained(&self) -> bool {
        self.pending.is_empty()
    }
}
