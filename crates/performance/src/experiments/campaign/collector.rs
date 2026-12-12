//! F24 bridge from completed worklists and authenticated raw receipts to
//! existing speed/capacity evaluators. No invented measurements or runtime I/O.
use super::{
    Budget, Capability, Eligible, Goal, Kind, Manifest, Pair, Sample, Soak, capacity, runner,
};
use crate::experiments::{Experiment, ExperimentPolicy, Measurement, Strategy, Workload};
use crate::transport::{Digest, Trial};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_TTFT_PER_RUN: usize = 4096;
pub const MAX_TTFT_TOTAL: usize = 65_536;
pub const MAX_DOMAINS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Incomplete,
    Drift,
    Duplicate,
    Missing,
    Unauthenticated,
    Overflow,
    InsufficientSamples,
    Strategy,
    Budget,
    Evaluation(super::Error),
}

/// Every phase is independently attributed. Counter scope, quality corpus and
/// observed placement are pinned by the authenticated bundle and methodology.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Raw {
    pub receipt: runner::Receipt,
    pub actual_variant: Digest,
    pub counter_scope: Digest,
    pub placement_evidence: Digest,
    pub quality_evidence: Digest,
    pub committed_tokens: u64,
    pub prefill_wire_bytes: u64,
    pub decode_wire_bytes: u64,
    pub prefill_micros: u64,
    pub decode_micros: u64,
    pub ttft_samples_micros: Vec<u64>,
    pub peak_ram_bytes: u64,
    pub peak_vram_bytes: u64,
    pub peaks: Vec<capacity::Limit>,
    pub energy_millijoules: Option<u64>,
    /// None for baseline and warmups. Candidate repeats and soak carry their
    /// actual strategy evidence, not a feature name or an advertised capability.
    pub strategy: Option<Strategy>,
    pub strategy_evidence: Option<Digest>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Bundle {
    pub campaign: Digest,
    pub manifest: Manifest,
    pub workload: Workload,
    pub support: Capability,
    pub baseline_aggregate: Option<Digest>,
    pub candidate_aggregate: Digest,
    pub evidence: Digest,
}
/// Trust boundary: implementer must resolve the immutable signed/CAS evidence
/// and check every typed field, ordered receipt and digest against it. A digest
/// or an untrusted runtime self-assertion alone is not authentication.
pub trait Verify {
    fn verify(&mut self, bundle: &Bundle, raw: &[Raw]) -> bool;
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CollectionPolicy {
    /// Caller-selected minimum number of FIRST-token observations per measured
    /// run; do not manufacture a p95 from fewer observations.
    pub min_ttft_samples: usize,
    /// Expected complete per-domain memory coverage, including shared RAM once.
    pub max_age: u64,
}
#[derive(Debug)]
pub struct Collected {
    bundle: Bundle,
    warmup: Digest,
    oldest: u64,
    soak: Soak,
    soak_peaks: Vec<capacity::Limit>,
    pairs: Vec<Pair>,
    baseline: Option<Measurement>,
    candidate: Experiment,
    runs: Vec<capacity::Run>,
}
impl Collected {
    pub fn baseline(&self) -> Option<Measurement> {
        self.baseline
    }
    pub fn candidate(&self) -> Experiment {
        self.candidate
    }
    pub fn pairs(&self) -> &[Pair] {
        &self.pairs
    }
    pub fn assess_speed(
        self,
        budget: Budget,
        policy: ExperimentPolicy,
        now: u64,
    ) -> Result<Eligible, Error> {
        if self.bundle.manifest.goal != Goal::Speed {
            return Err(Error::Drift);
        }
        if !super::fresh(
            self.oldest,
            now,
            budget.max_age.min(policy.comparison.max_age),
        ) {
            return Err(Error::Evaluation(super::Error::Stale));
        }
        let mut eligible = super::assess(
            self.bundle.manifest,
            self.bundle.support,
            budget,
            policy,
            self.baseline.ok_or(Error::Missing)?,
            self.candidate,
            self.warmup,
            self.soak,
            &self.pairs,
            self.bundle.evidence,
            now,
        )
        .map_err(Error::Evaluation)?;
        let expiry = self
            .oldest
            .checked_add(budget.max_age.min(policy.comparison.max_age))
            .ok_or(Error::Overflow)?;
        eligible.valid_until = eligible.valid_until.min(expiry);
        Ok(eligible)
    }
    pub fn assess_capacity(
        self,
        shortfall: capacity::LocalShortfall,
        quality: capacity::QualityReference,
        limits: capacity::Limits,
        domains: &[capacity::Limit],
        now: u64,
    ) -> Result<capacity::Eligible, Error> {
        if self.bundle.manifest.goal != Goal::Capacity {
            return Err(Error::Drift);
        }
        if !super::fresh(self.oldest, now, limits.max_age) {
            return Err(Error::Evaluation(super::Error::Stale));
        }
        let mut eligible = capacity::assess(
            self.bundle.manifest,
            self.bundle.support,
            shortfall,
            quality,
            self.candidate,
            limits,
            domains,
            self.warmup,
            self.soak,
            &self.soak_peaks,
            &self.runs,
            self.bundle.evidence,
            now,
        )
        .map_err(Error::Evaluation)?;
        eligible.valid_until = eligible.valid_until.min(
            self.oldest
                .checked_add(limits.max_age)
                .ok_or(Error::Overflow)?,
        );
        Ok(eligible)
    }
}
fn add(a: u64, b: u64) -> Result<u64, Error> {
    a.checked_add(b).ok_or(Error::Overflow)
}
fn percentile(values: &mut [u64]) -> Result<u64, Error> {
    if values.is_empty() || values.contains(&0) {
        return Err(Error::InsufficientSamples);
    }
    values.sort_unstable();
    // Exact nearest-rank p95, not an interpolation or a percentile of p95s.
    let index = values
        .len()
        .checked_mul(95)
        .ok_or(Error::Overflow)?
        .div_ceil(100)
        - 1;
    Ok(values[index])
}
fn sample(r: &Raw) -> Result<Sample, Error> {
    Ok(Sample {
        trace: r.receipt.trace,
        observed_at: r.receipt.observed_at,
        elapsed_micros: r.receipt.elapsed_micros,
        committed_tokens: r.committed_tokens,
        wire_bytes: add(r.prefill_wire_bytes, r.decode_wire_bytes)?,
        peak_ram_bytes: r.peak_ram_bytes,
        peak_vram_bytes: r.peak_vram_bytes,
        quality_passed: r.receipt.quality_passed,
        cleanup_confirmed: r.receipt.cleanup_confirmed,
    })
}
fn check_strategy(s: Strategy, raw: &Raw, bundle: Bundle) -> Result<(), Error> {
    if Kind::from(s) != bundle.manifest.key.kind {
        return Err(Error::Strategy);
    }
    crate::experiments::strategy_gate(s, bundle.workload).map_err(|_| Error::Strategy)?;
    match s {
        Strategy::Pipeline {
            rpc_gate_failed, ..
        } if bundle.manifest.custom_stage
            && Some(rpc_gate_failed) != bundle.manifest.f23a_failure =>
        {
            Err(Error::Strategy)
        }
        Strategy::Speculative {
            accepted,
            coordination_micros,
            ..
        } if accepted > raw.committed_tokens
            || coordination_micros > raw.receipt.elapsed_micros =>
        {
            Err(Error::Strategy)
        }
        Strategy::Moe {
            expert_weight_bytes,
            ..
        } if expert_weight_bytes > add(raw.prefill_wire_bytes, raw.decode_wire_bytes)? => {
            Err(Error::Strategy)
        }
        _ => Ok(()),
    }
}
/// Aggregate only additive strategy counters. Static strategy configuration
/// must be identical across runs; no averaging away failed consistency gates.
fn merge_strategy(a: Strategy, b: Strategy) -> Result<Strategy, Error> {
    match (a, b) {
        (
            Strategy::DistributedKv {
                transfer_micros: at,
                rebuild_micros: ar,
                isolation_passed: ai,
            },
            Strategy::DistributedKv {
                transfer_micros: bt,
                rebuild_micros: br,
                isolation_passed: bi,
            },
        ) if ai == Some(true) && bi == Some(true) => Ok(Strategy::DistributedKv {
            transfer_micros: add(at, bt)?,
            rebuild_micros: add(ar, br)?,
            isolation_passed: ai,
        }),
        (
            Strategy::Speculative {
                proposed: ap,
                accepted: aa,
                coordination_micros: ac,
                verifier_passed: av,
            },
            Strategy::Speculative {
                proposed: bp,
                accepted: ba,
                coordination_micros: bc,
                verifier_passed: bv,
            },
        ) if av == Some(true) && bv == Some(true) => Ok(Strategy::Speculative {
            proposed: add(ap, bp)?,
            accepted: add(aa, ba)?,
            coordination_micros: add(ac, bc)?,
            verifier_passed: av,
        }),
        (
            Strategy::Moe {
                activated_experts: ae,
                expert_weight_bytes: aw,
                routed_tokens: at,
                routing_preserved: ar,
                all_experts_available: ax,
                per_token_weight_streaming: ap,
                target_is_1gbe: ag,
            },
            Strategy::Moe {
                activated_experts: be,
                expert_weight_bytes: bw,
                routed_tokens: bt,
                routing_preserved: br,
                all_experts_available: bx,
                per_token_weight_streaming: bp,
                target_is_1gbe: bg,
            },
        ) if ar == Some(true)
            && br == Some(true)
            && ax == Some(true)
            && bx == Some(true)
            && ag == bg =>
        {
            Ok(Strategy::Moe {
                activated_experts: add(ae, be)?,
                expert_weight_bytes: add(aw, bw)?,
                routed_tokens: add(at, bt)?,
                routing_preserved: ar,
                all_experts_available: ax,
                per_token_weight_streaming: ap || bp,
                target_is_1gbe: ag,
            })
        }
        (a, b) if a == b => Ok(a),
        _ => Err(Error::Strategy),
    }
}
fn aggregate(
    bundle: Bundle,
    variant: Digest,
    evidence: Digest,
    runs: &[&Raw],
) -> Result<Measurement, Error> {
    let (mut elapsed, mut tokens, mut prefill_bytes, mut decode_bytes, mut prefill, mut decode) =
        (0, 0, 0, 0, 0, 0);
    let mut energy = Some(0);
    let mut ttft = Vec::new();
    let mut observed = u64::MAX;
    for r in runs {
        elapsed = add(elapsed, r.receipt.elapsed_micros)?;
        tokens = add(tokens, r.committed_tokens)?;
        prefill_bytes = add(prefill_bytes, r.prefill_wire_bytes)?;
        decode_bytes = add(decode_bytes, r.decode_wire_bytes)?;
        prefill = add(prefill, r.prefill_micros)?;
        decode = add(decode, r.decode_micros)?;
        energy = match (energy, r.energy_millijoules) {
            (Some(a), Some(b)) => Some(add(a, b)?),
            _ => None,
        };
        if ttft
            .len()
            .checked_add(r.ttft_samples_micros.len())
            .is_none_or(|n| n > MAX_TTFT_TOTAL)
        {
            return Err(Error::Budget);
        }
        ttft.extend_from_slice(&r.ttft_samples_micros);
        observed = observed.min(r.receipt.observed_at);
    }
    let count = u32::try_from(runs.len()).map_err(|_| Error::Overflow)?;
    if count == 0 {
        return Err(Error::Missing);
    }
    Ok(Measurement {
        trial: Trial {
            scenario: bundle.manifest.scenario,
            variant,
            evidence,
            observed_at: observed,
            completed: count,
            attempted: count,
            elapsed_micros: elapsed,
            energy_millijoules: energy,
            quality_passed: Some(true),
            stability_passed: Some(true),
        },
        workload: bundle.workload,
        generated_tokens: tokens,
        prefill_wire_bytes: prefill_bytes,
        decode_wire_bytes: decode_bytes,
        prefill_micros: prefill,
        decode_micros: decode,
        ttft_p95_micros: percentile(&mut ttft)?,
    })
}

/// Build from the complete runner, not from caller-provided totals. Every raw
/// receipt must exactly match a successful runner receipt, in original order.
/// This function is independent of the physical adapter's protocol.
pub fn collect(
    campaign: &runner::Campaign,
    bundle: Bundle,
    raw: &[Raw],
    policy: CollectionPolicy,
    verifier: &mut impl Verify,
    now: u64,
) -> Result<Collected, Error> {
    if campaign.state() != runner::State::Complete {
        return Err(Error::Incomplete);
    }
    let spec = campaign.spec();
    if bundle.campaign != spec.campaign
        || bundle.manifest != spec.manifest
        || bundle.support.key != spec.manifest.key
        || raw.len() != campaign.steps().len()
        || raw.len() != campaign.receipts().len()
        || (spec.manifest.goal == Goal::Speed) != bundle.baseline_aggregate.is_some()
    {
        return Err(Error::Drift);
    }
    if policy.min_ttft_samples == 0
        || policy.min_ttft_samples > MAX_TTFT_PER_RUN
        || policy.max_age == 0
    {
        return Err(Error::Invalid);
    }
    super::capability(spec.manifest.key, bundle.support, now, policy.max_age)
        .map_err(Error::Evaluation)?;
    let mut seen = BTreeSet::new();
    for d in [
        bundle.evidence,
        bundle.candidate_aggregate,
        bundle.support.upstream,
        bundle.support.physical,
    ]
    .into_iter()
    .chain(bundle.baseline_aggregate)
    {
        if !super::present(d) || !seen.insert(d) {
            return Err(Error::Duplicate);
        }
    }
    let mut base = BTreeMap::new();
    let mut cand = BTreeMap::new();
    let (mut warmup, mut soak) = (None, None);
    let mut strategy = None;
    let mut oldest = bundle.support.observed_at;
    let mut sample_count = 0usize;
    let mut energy_measured: Option<bool> = None;
    for (r, expected) in raw.iter().zip(campaign.receipts()) {
        if r.receipt != *expected
            || r.actual_variant != expected.step.variant
            || !super::fresh(expected.observed_at, now, policy.max_age)
        {
            return Err(Error::Drift);
        }
        oldest = oldest.min(expected.observed_at);
        if !expected.completed
            || !expected.quality_passed
            || !expected.cleanup_confirmed
            || !super::present(r.counter_scope)
            || !super::present(r.placement_evidence)
            || !super::present(r.quality_evidence)
            || r.peak_ram_bytes == 0
            || r.energy_millijoules == Some(0)
            || r.peaks.is_empty()
            || r.peaks.len() > MAX_DOMAINS
            || r.ttft_samples_micros.len() > MAX_TTFT_PER_RUN
        {
            return Err(Error::Invalid);
        }
        if !seen.insert(expected.trace) {
            return Err(Error::Duplicate);
        }
        let mut domains = BTreeSet::new();
        for p in &r.peaks {
            if !super::present(p.domain) || !domains.insert(p.domain) {
                return Err(Error::Duplicate);
            }
        }
        let is_candidate = matches!(
            expected.step.phase,
            runner::Phase::Candidate(_) | runner::Phase::Soak
        );
        match (is_candidate, r.strategy, r.strategy_evidence) {
            (true, Some(s), Some(d)) if super::present(d) => {
                if !seen.insert(d) {
                    return Err(Error::Duplicate);
                }
                check_strategy(s, r, bundle)?;
                if matches!(expected.step.phase, runner::Phase::Candidate(_)) {
                    strategy = Some(match strategy {
                        Some(a) => merge_strategy(a, s)?,
                        None => s,
                    });
                }
            }
            (false, None, None) => (),
            _ => return Err(Error::Strategy),
        }
        if matches!(
            expected.step.phase,
            runner::Phase::Baseline(_) | runner::Phase::Candidate(_)
        ) {
            // Do not turn partial measured regressions into an unknown-energy
            // comparison by dropping one run. Speed requires all-or-none.
            if spec.manifest.goal == Goal::Speed {
                let measured = r.energy_millijoules.is_some();
                if energy_measured.is_some_and(|prior| prior != measured) {
                    return Err(Error::Drift);
                }
                energy_measured = Some(measured);
            }
            if r.committed_tokens == 0
                || r.prefill_micros == 0
                || r.decode_micros == 0
                || r.prefill_micros > expected.elapsed_micros
                || r.decode_micros > expected.elapsed_micros
                || r.ttft_samples_micros.len() < policy.min_ttft_samples
                || r.ttft_samples_micros
                    .iter()
                    .any(|&t| t == 0 || t > expected.elapsed_micros)
            {
                return Err(Error::InsufficientSamples);
            }
            sample_count = sample_count
                .checked_add(r.ttft_samples_micros.len())
                .ok_or(Error::Overflow)?;
            if sample_count > MAX_TTFT_TOTAL {
                return Err(Error::Budget);
            }
        }
        match expected.step.phase {
            runner::Phase::WarmupBaseline => (),
            runner::Phase::WarmupCandidate => warmup = Some(expected.trace),
            runner::Phase::Baseline(i) => {
                if base.insert(i, r).is_some() {
                    return Err(Error::Duplicate);
                }
            }
            runner::Phase::Candidate(i) => {
                if cand.insert(i, r).is_some() {
                    return Err(Error::Duplicate);
                }
            }
            runner::Phase::Soak => soak = Some(r),
        }
    }
    if cand.len() != spec.repeats
        || (spec.manifest.goal == Goal::Speed && base.len() != spec.repeats)
        || (spec.manifest.goal == Goal::Capacity && !base.is_empty())
    {
        return Err(Error::Incomplete);
    }
    if !verifier.verify(&bundle, raw) {
        return Err(Error::Unauthenticated);
    }
    let mut pairs = Vec::new();
    let mut runs = Vec::new();
    let mut ordered = Vec::new();
    let mut ordered_base = Vec::new();
    for i in 0..spec.repeats as u16 {
        let c = *cand.get(&i).ok_or(Error::Missing)?;
        ordered.push(c);
        let s = sample(c)?;
        if spec.manifest.goal == Goal::Speed {
            let b = *base.get(&i).ok_or(Error::Missing)?;
            ordered_base.push(b);
            let bs = sample(b)?;
            if bs.committed_tokens != s.committed_tokens {
                return Err(Error::Drift);
            }
            pairs.push(Pair {
                baseline: bs,
                candidate: s,
            });
        }
        let mut t = c.ttft_samples_micros.clone();
        runs.push(capacity::Run {
            sample: s,
            peaks: c.peaks.clone(),
            ttft_p95_micros: percentile(&mut t)?,
            energy_millijoules: c.energy_millijoules,
        });
    }
    let candidate = aggregate(
        bundle,
        spec.manifest.key.variant,
        bundle.candidate_aggregate,
        &ordered,
    )?;
    let baseline = match bundle.baseline_aggregate {
        Some(d) => Some(aggregate(
            bundle,
            spec.manifest.baseline_variant,
            d,
            &ordered_base,
        )?),
        None => None,
    };
    let s = soak.ok_or(Error::Missing)?;
    Ok(Collected {
        bundle,
        warmup: warmup.ok_or(Error::Missing)?,
        oldest,
        soak: Soak {
            key: spec.manifest.key,
            scenario: spec.manifest.scenario,
            trace: s.receipt.trace,
            observed_at: s.receipt.observed_at,
            elapsed_micros: s.receipt.elapsed_micros,
            stable: s.receipt.completed,
            quality_passed: s.receipt.quality_passed,
            cleanup_confirmed: s.receipt.cleanup_confirmed,
            peak_ram_bytes: s.peak_ram_bytes,
            peak_vram_bytes: s.peak_vram_bytes,
        },
        soak_peaks: s.peaks.clone(),
        pairs,
        baseline,
        candidate: Experiment {
            strategy: strategy.ok_or(Error::Missing)?,
            runtime_supported: Some(true),
            model_compatible: Some(true),
            support_evidence: bundle.support.physical,
            candidate,
        },
        runs,
    })
}
