//! F24 reviewable campaigns. No process, network, scheduler or activation I/O.
//! All evidence references must be authenticated and resolved by the host.
use super::{Experiment, ExperimentPolicy, Measurement, Outcome, Strategy};
use crate::transport::Digest;
use std::collections::BTreeSet;

pub const MIN_REPEATS: usize = 5;
pub const MIN_SOAK_MICROS: u64 = 30 * 60 * 1_000_000;
pub const MAX_REPEATS: usize = 128;

fn present(d: Digest) -> bool {
    d != [0; 32]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Kind {
    Layer,
    Pipeline,
    Tensor,
    DataParallel,
    HybridPlacement,
    PrefillDecode,
    DistributedKv,
    Speculative,
    Moe,
}
impl From<Strategy> for Kind {
    fn from(s: Strategy) -> Self {
        match s {
            Strategy::Layer => Self::Layer,
            Strategy::Pipeline { .. } => Self::Pipeline,
            Strategy::Tensor { .. } => Self::Tensor,
            Strategy::DataParallel => Self::DataParallel,
            Strategy::HybridPlacement => Self::HybridPlacement,
            Strategy::PrefillDecode { .. } => Self::PrefillDecode,
            Strategy::DistributedKv { .. } => Self::DistributedKv,
            Strategy::Speculative { .. } => Self::Speculative,
            Strategy::Moe { .. } => Self::Moe,
        }
    }
}

/// Digests are exact identities, not labels or advertised capabilities.
/// Scope binds project/workspace and authorized experiment owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Key {
    pub scope: Digest,
    pub kind: Kind,
    pub model: Digest,
    pub architecture: Digest,
    pub quantization: Digest,
    pub runtime: Digest,
    pub driver: Digest,
    pub placement: Digest,
    pub route: Digest,
    pub variant: Digest,
}
impl Key {
    fn valid(self) -> bool {
        [
            self.scope,
            self.model,
            self.architecture,
            self.quantization,
            self.runtime,
            self.driver,
            self.placement,
            self.route,
            self.variant,
        ]
        .into_iter()
        .all(present)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Support {
    Unknown,
    Unsupported,
    UpstreamOnly,
    Physical,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Capability {
    pub key: Key,
    pub support: Support,
    pub upstream: Digest,
    pub physical: Digest,
    pub observed_at: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Temperature {
    Cold,
    Warm,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Goal {
    Speed,
    Capacity,
}

/// The host resolves these evidence IDs to exact authenticated manifests.
/// F23a failure is required only for a custom stage executor, not upstream
/// pipeline functionality (the existing F24 evaluator has its own RPC gate).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Manifest {
    pub key: Key,
    pub scenario: Digest,
    pub baseline_variant: Digest,
    pub stable_config: Digest,
    pub methodology: Digest,
    pub quality_corpus: Digest,
    pub f21_gate: Digest,
    pub f23_gate: Digest,
    pub f23a_failure: Option<Digest>,
    pub custom_stage: bool,
    pub temperature: Temperature,
    pub goal: Goal,
}
impl Manifest {
    fn valid(self) -> bool {
        self.key.valid()
            && [
                self.scenario,
                self.baseline_variant,
                self.stable_config,
                self.methodology,
                self.quality_corpus,
                self.f21_gate,
                self.f23_gate,
            ]
            .into_iter()
            .all(present)
            && self.baseline_variant != self.key.variant
            && self.f23a_failure.is_none_or(present)
            && (!self.custom_stage
                || (self.key.kind == Kind::Pipeline && self.f23a_failure.is_some()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    /// Per-domain enforcement belongs to F21; these are campaign-wide caps.
    pub ram_bytes: u64,
    pub vram_bytes: u64,
    pub wire_bytes_per_token: u64,
    pub repeats: usize,
    pub max_age: u64,
    /// Additional margin over D190's 10% minimum, derived by caller from noise.
    pub noise_bps: u16,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sample {
    pub trace: Digest,
    pub observed_at: u64,
    pub elapsed_micros: u64,
    pub committed_tokens: u64,
    pub wire_bytes: u64,
    pub peak_ram_bytes: u64,
    pub peak_vram_bytes: u64,
    pub quality_passed: bool,
    pub cleanup_confirmed: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pair {
    pub baseline: Sample,
    pub candidate: Sample,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Soak {
    pub key: Key,
    pub scenario: Digest,
    pub trace: Digest,
    pub observed_at: u64,
    pub elapsed_micros: u64,
    pub stable: bool,
    pub quality_passed: bool,
    pub cleanup_confirmed: bool,
    pub peak_ram_bytes: u64,
    pub peak_vram_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Stale,
    MissingSupport,
    Unsupported,
    Drift,
    DuplicateEvidence,
    WorkMismatch,
    BudgetExceeded,
    QualityOrCleanup,
    NoiseOrPerformance,
    CapacityNeedsSeparateBaseline,
    Evaluation(Outcome),
    WrongState,
    ApprovalMismatch,
    Expired,
    CleanupUnconfirmed,
}
fn fresh(at: u64, now: u64, age: u64) -> bool {
    now.checked_sub(at).is_some_and(|delta| delta <= age)
}
fn capability(key: Key, c: Capability, now: u64, age: u64) -> Result<(), Error> {
    if c.key != key {
        return Err(Error::Drift);
    }
    match c.support {
        Support::Unsupported => return Err(Error::Unsupported),
        Support::Physical => (),
        _ => return Err(Error::MissingSupport),
    }
    if !present(c.upstream) || !present(c.physical) || c.upstream == c.physical {
        return Err(Error::MissingSupport);
    }
    if !fresh(c.observed_at, now, age) {
        return Err(Error::Stale);
    }
    Ok(())
}
fn memory(ram: u64, vram: u64, b: Budget) -> bool {
    ram <= b.ram_bytes && vram <= b.vram_bytes
}
fn validate_sample(
    s: Sample,
    b: Budget,
    now: u64,
    seen: &mut BTreeSet<Digest>,
) -> Result<(), Error> {
    if !present(s.trace)
        || s.elapsed_micros == 0
        || s.committed_tokens == 0
        || s.peak_ram_bytes == 0
    {
        return Err(Error::Invalid);
    }
    if !seen.insert(s.trace) {
        return Err(Error::DuplicateEvidence);
    }
    if !fresh(s.observed_at, now, b.max_age) {
        return Err(Error::Stale);
    }
    if !s.quality_passed || !s.cleanup_confirmed {
        return Err(Error::QualityOrCleanup);
    }
    if !memory(s.peak_ram_bytes, s.peak_vram_bytes, b)
        || u128::from(s.wire_bytes)
            > u128::from(s.committed_tokens) * u128::from(b.wire_bytes_per_token)
    {
        return Err(Error::BudgetExceeded);
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Report {
    pub repeats: usize,
    /// Median elapsed: upper middle for even counts, documented conservative statistic.
    pub baseline_median_micros: u64,
    pub candidate_median_micros: u64,
    pub baseline_min_micros: u64,
    pub candidate_max_micros: u64,
    pub comparison: super::Comparison,
}

/// Sealed to this module: callers cannot construct eligibility from a bare bool.
/// This is still only review eligibility, not authenticated authorization.
#[derive(Debug, PartialEq, Eq)]
pub struct Eligible {
    manifest: Manifest,
    support: Capability,
    evidence: Digest,
    report: Report,
    valid_until: u64,
    assessed_at: u64,
}
impl Eligible {
    pub fn report(&self) -> Report {
        self.report
    }
    pub fn manifest(&self) -> Manifest {
        self.manifest
    }
    pub fn valid_until(&self) -> u64 {
        self.valid_until
    }
}
fn check_totals(m: Measurement, samples: impl Iterator<Item = Sample>) -> Result<(), Error> {
    let (mut elapsed, mut tokens, mut bytes) = (0u64, 0u64, 0u64);
    for s in samples {
        elapsed = elapsed
            .checked_add(s.elapsed_micros)
            .ok_or(Error::Invalid)?;
        tokens = tokens
            .checked_add(s.committed_tokens)
            .ok_or(Error::Invalid)?;
        bytes = bytes.checked_add(s.wire_bytes).ok_or(Error::Invalid)?;
    }
    if elapsed != m.trial.elapsed_micros
        || tokens != m.generated_tokens
        || Some(bytes) != m.prefill_wire_bytes.checked_add(m.decode_wire_bytes)
    {
        return Err(Error::WorkMismatch);
    }
    Ok(())
}

/// Each invocation covers exactly one cold OR warm scenario. The host stores
/// both separately, and must prove equivalent prompts/seed/quality corpus.
/// Capacity experiments remain a distinct goal; no speed-based promotion.
#[allow(clippy::too_many_arguments)]
pub fn assess(
    manifest: Manifest,
    support: Capability,
    budget: Budget,
    policy: ExperimentPolicy,
    baseline: Measurement,
    candidate: Experiment,
    warmup_trace: Digest,
    soak: Soak,
    pairs: &[Pair],
    evidence: Digest,
    now: u64,
) -> Result<Eligible, Error> {
    if !manifest.valid()
        || !present(evidence)
        || !present(warmup_trace)
        || budget.ram_bytes == 0
        || budget.max_age == 0
        || !(MIN_REPEATS..=MAX_REPEATS).contains(&budget.repeats)
        || pairs.len() != budget.repeats
        || policy.comparison.min_runs < MIN_REPEATS as u32
        || policy.comparison.min_time_gain_bps < 1000
        || u32::from(policy.comparison.min_time_gain_bps) + u32::from(budget.noise_bps) >= 10_000
    {
        return Err(Error::Invalid);
    }
    if manifest.goal == Goal::Capacity {
        return Err(Error::CapacityNeedsSeparateBaseline);
    }
    capability(manifest.key, support, now, budget.max_age)?;
    if manifest.key.kind != Kind::from(candidate.strategy)
        || baseline.trial.scenario != manifest.scenario
        || candidate.candidate.trial.scenario != manifest.scenario
        || baseline.trial.variant != manifest.baseline_variant
        || candidate.candidate.trial.variant != manifest.key.variant
        || candidate.support_evidence != support.physical
        || soak.key != manifest.key
        || soak.scenario != manifest.scenario
    {
        return Err(Error::Drift);
    }
    if manifest.custom_stage
        && !matches!(candidate.strategy,
        Strategy::Pipeline { rpc_gate_failed, .. } if Some(rpc_gate_failed) == manifest.f23a_failure)
    {
        return Err(Error::Drift);
    }
    if !present(soak.trace) || soak.elapsed_micros < MIN_SOAK_MICROS {
        return Err(Error::Invalid);
    }
    if !fresh(soak.observed_at, now, budget.max_age) {
        return Err(Error::Stale);
    }
    if !soak.stable || !soak.quality_passed || !soak.cleanup_confirmed {
        return Err(Error::QualityOrCleanup);
    }
    if soak.peak_ram_bytes == 0 || !memory(soak.peak_ram_bytes, soak.peak_vram_bytes, budget) {
        return Err(Error::BudgetExceeded);
    }
    let count = pairs.len() as u32;
    if [baseline, candidate.candidate]
        .into_iter()
        .any(|m| m.trial.attempted != count || m.trial.completed != count)
    {
        return Err(Error::WorkMismatch);
    }
    let mut seen = BTreeSet::new();
    for d in [
        evidence,
        warmup_trace,
        soak.trace,
        support.upstream,
        support.physical,
        baseline.trial.evidence,
        candidate.candidate.trial.evidence,
    ] {
        if !present(d) {
            return Err(Error::Invalid);
        }
        if !seen.insert(d) {
            return Err(Error::DuplicateEvidence);
        }
    }
    let mut base_times = Vec::with_capacity(pairs.len());
    let mut candidate_times = Vec::with_capacity(pairs.len());
    let max_age = budget.max_age.min(policy.comparison.max_age);
    let mut oldest = support
        .observed_at
        .min(soak.observed_at)
        .min(baseline.trial.observed_at)
        .min(candidate.candidate.trial.observed_at);
    let mut strict_budget = budget;
    strict_budget.max_age = max_age;
    for pair in pairs {
        validate_sample(pair.baseline, strict_budget, now, &mut seen)?;
        validate_sample(pair.candidate, strict_budget, now, &mut seen)?;
        if pair.baseline.committed_tokens != pair.candidate.committed_tokens {
            return Err(Error::WorkMismatch);
        }
        oldest = oldest
            .min(pair.baseline.observed_at)
            .min(pair.candidate.observed_at);
        base_times.push(pair.baseline.elapsed_micros);
        candidate_times.push(pair.candidate.elapsed_micros);
    }
    check_totals(baseline, pairs.iter().map(|p| p.baseline))?;
    check_totals(candidate.candidate, pairs.iter().map(|p| p.candidate))?;
    let outcome = super::evaluate(baseline, candidate, policy, now, true);
    let Outcome::EligibleForReview(comparison) = outcome else {
        return Err(Error::Evaluation(outcome));
    };
    base_times.sort_unstable();
    candidate_times.sort_unstable();
    let baseline_min = base_times[0];
    let candidate_max = candidate_times[pairs.len() - 1];
    let gain = u128::from(policy.comparison.min_time_gain_bps) + u128::from(budget.noise_bps);
    // Deliberately conservative: even slowest candidate beats fastest baseline.
    if u128::from(candidate_max) * 10_000 > u128::from(baseline_min) * (10_000 - gain) {
        return Err(Error::NoiseOrPerformance);
    }
    let valid_until = oldest.checked_add(max_age).ok_or(Error::Invalid)?;
    if now > valid_until {
        return Err(Error::Stale);
    }
    Ok(Eligible {
        manifest,
        support,
        evidence,
        valid_until,
        assessed_at: now,
        report: Report {
            repeats: pairs.len(),
            baseline_median_micros: base_times[pairs.len() / 2],
            candidate_median_micros: candidate_times[pairs.len() / 2],
            baseline_min_micros: baseline_min,
            candidate_max_micros: candidate_max,
            comparison: *comparison,
        },
    })
}

/// One gate per campaign attempt. Durable replay prevention and authenticated
/// approval are host responsibilities. No method starts or stops a runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    AwaitingReview,
    Admitted,
    Stopping,
    RolledBack,
    Rejected,
    Unknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Review {
    pub manifest: Manifest,
    pub evidence: Digest,
    pub attempt: Digest,
    pub approval: Digest,
    pub expires_at: u64,
}
#[derive(Debug, PartialEq, Eq)]
pub struct Gate {
    eligible: Eligible,
    attempt: Digest,
    state: State,
}
impl Gate {
    pub fn new(eligible: Eligible, attempt: Digest) -> Result<Self, Error> {
        if !present(attempt) {
            return Err(Error::Invalid);
        }
        Ok(Self {
            eligible,
            attempt,
            state: State::AwaitingReview,
        })
    }
    pub fn state(&self) -> State {
        self.state
    }
    pub fn reject(&mut self) -> Result<(), Error> {
        if self.state != State::AwaitingReview {
            return Err(Error::WrongState);
        }
        self.state = State::Rejected;
        Ok(())
    }
    pub fn admit(
        &mut self,
        review: Review,
        current: Manifest,
        support: Capability,
        explicit_opt_in: bool,
        now: u64,
    ) -> Result<(), Error> {
        if self.state != State::AwaitingReview {
            return Err(Error::WrongState);
        }
        if !explicit_opt_in
            || !present(review.approval)
            || review.attempt != self.attempt
            || review.manifest != self.eligible.manifest
            || review.evidence != self.eligible.evidence
        {
            return Err(Error::ApprovalMismatch);
        }
        if current != self.eligible.manifest || support != self.eligible.support {
            return Err(Error::Drift);
        }
        if now < self.eligible.assessed_at
            || now > review.expires_at
            || now > self.eligible.valid_until
        {
            return Err(Error::Expired);
        }
        self.state = State::Admitted;
        Ok(())
    }
    pub fn stop(&mut self) -> Result<(), Error> {
        if self.state != State::Admitted {
            return Err(Error::WrongState);
        }
        self.state = State::Stopping;
        Ok(())
    }
    pub fn lost(&mut self) -> Result<(), Error> {
        if !matches!(self.state, State::Admitted | State::Stopping) {
            return Err(Error::WrongState);
        }
        self.state = State::Unknown;
        Ok(())
    }
    /// Acknowledgement must match the attempt and restored stable configuration.
    /// No implicit release on timeout, and no reuse of a terminal gate.
    pub fn confirm_rollback(
        &mut self,
        attempt: Digest,
        stable_config: Digest,
        cleanup_evidence: Digest,
        cleanup_confirmed: bool,
    ) -> Result<(), Error> {
        if !matches!(self.state, State::Stopping | State::Unknown) {
            return Err(Error::WrongState);
        }
        if attempt != self.attempt || stable_config != self.eligible.manifest.stable_config {
            return Err(Error::Drift);
        }
        if !cleanup_confirmed || !present(cleanup_evidence) {
            return Err(Error::CleanupUnconfirmed);
        }
        self.state = State::RolledBack;
        Ok(())
    }
}

/// Separate capacity-only evaluation.
pub mod capacity;
/// Versioned append-only registry and reviewed one-shot admission.
pub mod registry;

/// F21 ledger, exact compatibility/settings and Workbench projection.
pub mod integration;
/// Bounded campaign worklist and step correlation.
pub mod runner;

/// Runtime-neutral single-step adapter lifecycle.
pub mod adapter;
/// Authenticated raw receipt collection and evaluator bridge.
pub mod collector;

/// Canonical scoped evidence, event and settings documents.
pub mod codec;
/// Optional adapter over the existing SQLite pool (central migration required).
#[cfg(feature = "sqlite-experiments")]
pub mod sqlite;

/// Durable backend coordinator over the existing F21 ledger and SQLx journal.
#[cfg(feature = "sqlite-experiments")]
pub mod backend;

/// Scoped node provenance and artifact verification over trusted host sources.
pub mod provenance;

/// Durable trial-only execution supervisor and per-step reservation journal.
#[cfg(feature = "sqlite-experiments")]
pub mod trial;
