//! F21 repeated benchmark evidence. Never converts aggregates into a physical receipt.
use crate::planning::{Cache, Digest, Key, PoolId, Receipt};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_TRIALS: usize = 256;
pub const MAX_POOLS: usize = 128;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    Timeout,
    Oom,
    Cancelled,
    Backend,
    CleanupUnknown,
    Quality,
    Other,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Success(Box<Receipt>),
    Failed(Failure),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trial {
    pub artifact: Digest,
    pub observed_at: u64,
    pub warmup: bool,
    pub outcome: Outcome,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scenario {
    pub key: Key,
    pub cache: Cache,
    pub output_tokens: u64,
    /// Exact physical pool IDs, supplied by a trusted future collector.
    pub pools: Vec<PoolId>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    pub now: u64,
    pub max_age: u64,
    pub min_repeats: usize,
    /// Candidate threshold; minimum 20 observations even if policy asks for less.
    pub p95_min_samples: usize,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Limit,
    Duplicate,
    Drift,
    Stale,
    Incomplete,
    Quality,
    PeakMismatch,
    Sequence,
    Overflow,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Distribution {
    pub count: usize,
    pub min: u64,
    pub median: u64,
    pub max: u64,
    pub p95: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    pub scenario: Scenario,
    pub warmups: usize,
    pub repetitions: usize,
    pub failures: Vec<(Digest, Failure)>,
    pub usable: bool,
    pub load_us: Option<Distribution>,
    pub prefill_us: Option<Distribution>,
    pub decode_us: Option<Distribution>,
    pub total_us: Option<Distribution>,
    pub power_mw: Option<Distribution>,
    pub worst_peaks: Vec<(PoolId, u64)>,
    pub observed_from: u64,
    pub observed_to: u64,
}
fn distribution(mut v: Vec<u64>, p95_min: usize) -> Option<Distribution> {
    if v.is_empty() {
        return None;
    }
    v.sort_unstable();
    let n = v.len();
    let median = if n % 2 == 0 {
        ((u128::from(v[n / 2 - 1]) + u128::from(v[n / 2])) / 2) as u64
    } else {
        v[n / 2]
    };
    let p95 = (n >= p95_min.max(20)).then(|| v[(n * 95).div_ceil(100) - 1]);
    Some(Distribution {
        count: n,
        min: v[0],
        median,
        max: v[n - 1],
        p95,
    })
}
/// Warmup trials are recorded separately. Any failure (including warmup),
/// insufficient repeat count, or unconfirmed cleanup prevents planning use.
pub fn summarize(scenario: &Scenario, trials: &[Trial], policy: Policy) -> Result<Summary, Error> {
    if trials.is_empty()
        || trials.len() > MAX_TRIALS
        || scenario.pools.is_empty()
        || scenario.pools.len() > MAX_POOLS
    {
        return Err(Error::Limit);
    }
    if scenario.key.workload == [0; 32]
        || scenario.key.environment == [0; 32]
        || scenario.key.context == 0
        || scenario.output_tokens == 0
        || policy.max_age == 0
        || !(5..=MAX_TRIALS).contains(&policy.min_repeats)
        || policy.p95_min_samples > MAX_TRIALS
    {
        return Err(Error::Invalid);
    }
    let pools: BTreeSet<_> = scenario.pools.iter().copied().collect();
    if pools.len() != scenario.pools.len() || pools.contains(&0) {
        return Err(Error::Duplicate);
    }
    let mut artifacts = BTreeSet::new();
    let mut failures = Vec::new();
    let (mut load, mut prefill, mut decode, mut total, mut power) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut peaks = BTreeMap::<PoolId, u64>::new();
    let (mut warmups, mut repeats) = (0usize, 0usize);
    let mut last = None;
    for t in trials {
        if t.artifact == [0; 32] || !artifacts.insert(t.artifact) {
            return Err(Error::Duplicate);
        }
        if t.observed_at > policy.now || policy.now - t.observed_at > policy.max_age {
            return Err(Error::Stale);
        }
        if last.is_some_and(|v| t.observed_at < v) || (t.warmup && repeats != 0) {
            return Err(Error::Sequence);
        }
        last = Some(t.observed_at);
        if t.warmup {
            warmups += 1;
        } else {
            repeats += 1;
        }
        let receipt = match &t.outcome {
            Outcome::Failed(f) => {
                failures.push((t.artifact, *f));
                continue;
            }
            Outcome::Success(r) => r,
        };
        if receipt.key != scenario.key
            || receipt.cache != scenario.cache
            || receipt.observed_at != t.observed_at
            || receipt.evidence != t.artifact
            || receipt.timing.output_tokens != scenario.output_tokens
        {
            return Err(Error::Drift);
        }
        if !receipt.completed_and_cleaned {
            return Err(Error::Incomplete);
        }
        if !receipt.quality_accepted_by_host || receipt.quality_evidence == [0; 32] {
            return Err(Error::Quality);
        }
        if receipt.peaks.len() != pools.len() {
            return Err(Error::PeakMismatch);
        }
        let mut seen = BTreeSet::new();
        for &(id, bytes) in &receipt.peaks {
            if bytes == 0 || !pools.contains(&id) || !seen.insert(id) {
                return Err(Error::PeakMismatch);
            }
            let old = peaks.entry(id).or_default();
            *old = (*old).max(bytes);
        }
        let timing = receipt.timing;
        if timing.prefill_us == 0 || timing.decode_us == 0 || timing.average_power_mw == Some(0) {
            return Err(Error::Invalid);
        }
        let sum = timing
            .load_us
            .checked_add(timing.prefill_us)
            .and_then(|x| x.checked_add(timing.decode_us))
            .ok_or(Error::Overflow)?;
        if t.warmup {
            continue;
        }
        load.push(timing.load_us);
        prefill.push(timing.prefill_us);
        decode.push(timing.decode_us);
        total.push(sum);
        if let Some(p) = timing.average_power_mw {
            power.push(p);
        }
    }
    let usable = warmups > 0
        && repeats >= policy.min_repeats
        && failures.is_empty()
        && total.len() == repeats;
    let power_mw = if power.len() == total.len() {
        distribution(power, policy.p95_min_samples)
    } else {
        None
    };
    Ok(Summary {
        scenario: scenario.clone(),
        warmups,
        repetitions: repeats,
        failures,
        usable,
        load_us: distribution(load, policy.p95_min_samples),
        prefill_us: distribution(prefill, policy.p95_min_samples),
        decode_us: distribution(decode, policy.p95_min_samples),
        total_us: distribution(total, policy.p95_min_samples),
        power_mw,
        worst_peaks: peaks.into_iter().collect(),
        observed_from: trials[0].observed_at,
        observed_to: trials[trials.len() - 1].observed_at,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Objective {
    TotalLatency,
    DecodeLatency,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Comparison {
    CandidateWins,
    BaselineWins,
    OverlappingOrBelowThreshold,
}
/// Require equivalent workloads, cache and context, verified summaries with
/// non-overlapping observed ranges and explicit improvement margin. This is a
/// conservative diagnostic gate, not a significance test or auto-placement.
pub fn compare(
    baseline: &Summary,
    candidate: &Summary,
    objective: Objective,
    margin_bps: u16,
) -> Result<Comparison, Error> {
    if margin_bps == 0 || margin_bps >= 10_000 {
        return Err(Error::Invalid);
    }
    if !baseline.usable || !candidate.usable {
        return Err(Error::Incomplete);
    }
    if baseline.scenario.key.workload != candidate.scenario.key.workload
        || baseline.scenario.key.context != candidate.scenario.key.context
        || baseline.scenario.cache != candidate.scenario.cache
        || baseline.scenario.output_tokens != candidate.scenario.output_tokens
    {
        return Err(Error::Drift);
    }
    let metric = |s: &Summary| match objective {
        Objective::TotalLatency => s.total_us,
        Objective::DecodeLatency => s.decode_us,
    };
    let a = metric(baseline).ok_or(Error::Incomplete)?;
    let b = metric(candidate).ok_or(Error::Incomplete)?;
    if a.median == 0 || b.median == 0 {
        return Err(Error::Invalid);
    }
    let wins = |fast: Distribution, slow: Distribution| {
        fast.max < slow.min
            && u128::from(fast.median) * 10_000
                <= u128::from(slow.median) * u128::from(10_000 - margin_bps)
    };
    Ok(if wins(b, a) {
        Comparison::CandidateWins
    } else if wins(a, b) {
        Comparison::BaselineWins
    } else {
        Comparison::OverlappingOrBelowThreshold
    })
}
