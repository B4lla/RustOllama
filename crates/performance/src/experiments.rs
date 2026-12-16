//! F24 isolated experimental evidence. No inference, routing, cache or activation.
use crate::transport::{self, Decision, Digest, Policy, Trial};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Workload {
    SingleGeneration,
    ConcurrentGenerations,
    IndependentJobs,
}

/// Each variant describes one experiment, not a combination of untested changes.
/// Digests refer to evidence supplied and authenticated by a future host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Strategy {
    Layer,
    Pipeline {
        microbatches: u32,
        rpc_gate_failed: Digest,
    },
    Tensor {
        suitable_link_evidence: Digest,
    },
    DataParallel,
    HybridPlacement,
    PrefillDecode {
        consistency_passed: Option<bool>,
    },
    DistributedKv {
        transfer_micros: u64,
        rebuild_micros: u64,
        isolation_passed: Option<bool>,
    },
    Speculative {
        proposed: u64,
        accepted: u64,
        coordination_micros: u64,
        verifier_passed: Option<bool>,
    },
    Moe {
        activated_experts: u64,
        expert_weight_bytes: u64,
        routed_tokens: u64,
        routing_preserved: Option<bool>,
        all_experts_available: Option<bool>,
        per_token_weight_streaming: bool,
        target_is_1gbe: bool,
    },
}

/// Traffic counts are measured wire bytes for the same bounded inference scope;
/// generated tokens count only committed output, not draft or rejected tokens.
/// Phase totals and timing method must be bound by trial.scenario.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Measurement {
    pub trial: Trial,
    pub workload: Workload,
    pub generated_tokens: u64,
    pub prefill_wire_bytes: u64,
    pub decode_wire_bytes: u64,
    pub prefill_micros: u64,
    pub decode_micros: u64,
    pub ttft_p95_micros: u64,
}

/// None means not established; Some(false) means the runtime is incompatible.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Experiment {
    pub strategy: Strategy,
    pub runtime_supported: Option<bool>,
    pub model_compatible: Option<bool>,
    pub support_evidence: Digest,
    pub candidate: Measurement,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    KeepDisabled,
    Incompatible,
    MissingEvidence,
    InvalidEvidence,
    NotComparable,
    StaleEvidence,
    RejectConsistency,
    RejectTargetTopology,
    RejectQualityOrStability,
    RejectPerformance,
    RejectEnergy,
    EligibleForReview(Box<Comparison>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Ratio {
    pub numerator: u64,
    pub denominator: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExperimentPolicy {
    pub comparison: Policy,
    pub max_ttft_increase_bps: u16,
    pub require_kv_transfer_gain: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Comparison {
    pub strategy: Strategy,
    pub baseline_total_bytes_per_token: Ratio,
    pub candidate_total_bytes_per_token: Ratio,
    pub baseline_decode_bytes_per_token: Ratio,
    pub candidate_decode_bytes_per_token: Ratio,
    pub baseline_ttft_p95_micros: u64,
    pub candidate_ttft_p95_micros: u64,
    pub baseline_prefill_wire_bytes: u64,
    pub candidate_prefill_wire_bytes: u64,
    pub baseline_prefill_micros: u64,
    pub candidate_prefill_micros: u64,
    pub baseline_decode_micros: u64,
    pub candidate_decode_micros: u64,
    /// Measured baseline/candidate totals; None means no energy comparison.
    /// Omit None to keep previously encoded v1 journal events canonical.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub energy_millijoules: Option<(u64, u64)>,
    pub draft_acceptance: Option<Ratio>,
    pub kv_transfer_faster_than_rebuild: Option<bool>,
}

fn measured(m: Measurement) -> bool {
    m.generated_tokens > 0
        && m.prefill_micros > 0
        && m.decode_micros > 0
        && m.ttft_p95_micros > 0
        && m.prefill_wire_bytes
            .checked_add(m.decode_wire_bytes)
            .is_some()
}

enum StrategyRejection {
    MissingEvidence,
    InvalidEvidence,
    NotComparable,
    Consistency,
    TargetTopology,
}

fn check(value: Option<bool>) -> Result<(), StrategyRejection> {
    match value {
        Some(true) => Ok(()),
        Some(false) => Err(StrategyRejection::Consistency),
        None => Err(StrategyRejection::MissingEvidence),
    }
}

impl From<StrategyRejection> for Outcome {
    fn from(rejection: StrategyRejection) -> Self {
        match rejection {
            StrategyRejection::MissingEvidence => Outcome::MissingEvidence,
            StrategyRejection::InvalidEvidence => Outcome::InvalidEvidence,
            StrategyRejection::NotComparable => Outcome::NotComparable,
            StrategyRejection::Consistency => Outcome::RejectConsistency,
            StrategyRejection::TargetTopology => Outcome::RejectTargetTopology,
        }
    }
}

fn strategy_gate(s: Strategy, w: Workload) -> Result<(), StrategyRejection> {
    match s {
        Strategy::DataParallel if w != Workload::IndependentJobs => {
            Err(StrategyRejection::NotComparable)
        }
        Strategy::Pipeline {
            microbatches,
            rpc_gate_failed,
        } => {
            if w != Workload::ConcurrentGenerations || microbatches < 2 {
                return Err(StrategyRejection::NotComparable);
            }
            if rpc_gate_failed == [0; 32] {
                return Err(StrategyRejection::MissingEvidence);
            }
            Ok(())
        }
        Strategy::Tensor {
            suitable_link_evidence,
        } if suitable_link_evidence == [0; 32] => Err(StrategyRejection::MissingEvidence),
        Strategy::PrefillDecode { consistency_passed } => check(consistency_passed),
        Strategy::DistributedKv {
            transfer_micros,
            rebuild_micros,
            isolation_passed,
        } => {
            if transfer_micros == 0 || rebuild_micros == 0 {
                return Err(StrategyRejection::InvalidEvidence);
            }
            check(isolation_passed)
        }
        Strategy::Speculative {
            proposed,
            accepted,
            coordination_micros,
            verifier_passed,
        } => {
            if proposed == 0 || accepted > proposed || coordination_micros == 0 {
                return Err(StrategyRejection::InvalidEvidence);
            }
            check(verifier_passed)
        }
        Strategy::Moe {
            activated_experts,
            expert_weight_bytes,
            routed_tokens,
            routing_preserved,
            all_experts_available,
            per_token_weight_streaming,
            target_is_1gbe,
        } => {
            if activated_experts == 0
                || routed_tokens == 0
                || (per_token_weight_streaming && expert_weight_bytes == 0)
            {
                return Err(StrategyRejection::InvalidEvidence);
            }
            check(routing_preserved)?;
            check(all_experts_available)?;
            if per_token_weight_streaming && target_is_1gbe {
                return Err(StrategyRejection::TargetTopology);
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// F24 D190/D197: compare energy only when measured for both variants.
/// F23 retains its stricter transport policy unchanged. No sentinel or
/// fabricated energy measurements are passed to that evaluator.
fn compare_trials(
    baseline: Trial,
    candidate: Trial,
    policy: Policy,
    now: u64,
) -> Result<Decision, transport::Error> {
    match (baseline.energy_millijoules, candidate.energy_millijoules) {
        (Some(_), Some(_)) => return transport::evaluate(baseline, candidate, policy, now, true),
        (Some(_), None) | (None, Some(_)) => return Err(transport::Error::MissingEvidence),
        (None, None) => (),
    }
    if policy.min_runs == 0
        || policy.max_age == 0
        || policy.min_time_gain_bps == 0
        || policy.min_time_gain_bps > 10_000
        || policy.max_energy_increase_bps > 10_000
    {
        return Err(transport::Error::Invalid);
    }
    for t in [baseline, candidate] {
        if [t.scenario, t.variant, t.evidence].contains(&[0; 32])
            || t.attempted < policy.min_runs
            || t.completed > t.attempted
            || t.elapsed_micros == 0
        {
            return Err(transport::Error::Invalid);
        }
        if now
            .checked_sub(t.observed_at)
            .is_none_or(|age| age > policy.max_age)
        {
            return Err(transport::Error::Stale);
        }
    }
    if baseline.scenario != candidate.scenario
        || baseline.variant == candidate.variant
        || baseline.evidence == candidate.evidence
        || baseline.attempted != candidate.attempted
    {
        return Err(transport::Error::NotComparable);
    }
    for t in [baseline, candidate] {
        if t.completed != t.attempted
            || t.quality_passed == Some(false)
            || t.stability_passed == Some(false)
        {
            return Ok(Decision::RejectQualityOrStability);
        }
        if t.quality_passed.is_none() || t.stability_passed.is_none() {
            return Err(transport::Error::MissingEvidence);
        }
    }
    if u128::from(candidate.elapsed_micros) * 10_000
        > u128::from(baseline.elapsed_micros) * (10_000 - u128::from(policy.min_time_gain_bps))
    {
        return Ok(Decision::RejectPerformance);
    }
    Ok(Decision::EligibleForReview)
}

/// Only recommends review. F21/F23, provenance and release gates are external.
/// The host binds equal work, model, route, sampling and quality policy in scenario.
/// No automatic enablement, no default thresholds and no extrapolation from mocks.
pub fn evaluate(
    baseline: Measurement,
    experiment: Experiment,
    policy: ExperimentPolicy,
    now: u64,
    opt_in: bool,
) -> Outcome {
    if !opt_in {
        return Outcome::KeepDisabled;
    }
    if policy.max_ttft_increase_bps > 10_000 {
        return Outcome::InvalidEvidence;
    }
    match (experiment.runtime_supported, experiment.model_compatible) {
        (Some(false), _) | (_, Some(false)) => return Outcome::Incompatible,
        (Some(true), Some(true)) => (),
        _ => return Outcome::MissingEvidence,
    }
    if experiment.support_evidence == [0; 32] {
        return Outcome::MissingEvidence;
    }
    let candidate = experiment.candidate;
    if !measured(baseline) || !measured(candidate) {
        return Outcome::InvalidEvidence;
    }
    if baseline.workload != candidate.workload {
        return Outcome::NotComparable;
    }
    if matches!(experiment.strategy, Strategy::Speculative { accepted, .. } if accepted > candidate.generated_tokens)
    {
        return Outcome::InvalidEvidence;
    }
    if let Err(rejection) = strategy_gate(experiment.strategy, candidate.workload) {
        return rejection.into();
    }
    match compare_trials(baseline.trial, candidate.trial, policy.comparison, now) {
        Ok(Decision::EligibleForReview) => (),
        Ok(Decision::KeepDisabled) => return Outcome::KeepDisabled,
        Ok(Decision::RejectQualityOrStability) => return Outcome::RejectQualityOrStability,
        Ok(Decision::RejectPerformance) => return Outcome::RejectPerformance,
        Ok(Decision::RejectEnergy) => return Outcome::RejectEnergy,
        Err(transport::Error::MissingEvidence) => return Outcome::MissingEvidence,
        Err(transport::Error::NotComparable) => return Outcome::NotComparable,
        Err(transport::Error::Stale) => return Outcome::StaleEvidence,
        Err(_) => return Outcome::InvalidEvidence,
    }
    // The host supplies the approved tolerance; no product default is implied.
    if u128::from(candidate.ttft_p95_micros) * 10_000
        > u128::from(baseline.ttft_p95_micros) * (10_000 + u128::from(policy.max_ttft_increase_bps))
    {
        return Outcome::RejectPerformance;
    }
    if policy.require_kv_transfer_gain
        && matches!(experiment.strategy, Strategy::DistributedKv { transfer_micros, rebuild_micros, .. } if transfer_micros >= rebuild_micros)
    {
        return Outcome::RejectPerformance;
    }
    Outcome::EligibleForReview(Box::new(Comparison {
        strategy: experiment.strategy,
        baseline_total_bytes_per_token: Ratio {
            numerator: baseline.prefill_wire_bytes + baseline.decode_wire_bytes,
            denominator: baseline.generated_tokens,
        },
        candidate_total_bytes_per_token: Ratio {
            numerator: candidate.prefill_wire_bytes + candidate.decode_wire_bytes,
            denominator: candidate.generated_tokens,
        },
        baseline_decode_bytes_per_token: Ratio {
            numerator: baseline.decode_wire_bytes,
            denominator: baseline.generated_tokens,
        },
        candidate_decode_bytes_per_token: Ratio {
            numerator: candidate.decode_wire_bytes,
            denominator: candidate.generated_tokens,
        },
        baseline_ttft_p95_micros: baseline.ttft_p95_micros,
        candidate_ttft_p95_micros: candidate.ttft_p95_micros,
        baseline_prefill_wire_bytes: baseline.prefill_wire_bytes,
        candidate_prefill_wire_bytes: candidate.prefill_wire_bytes,
        baseline_prefill_micros: baseline.prefill_micros,
        candidate_prefill_micros: candidate.prefill_micros,
        baseline_decode_micros: baseline.decode_micros,
        candidate_decode_micros: candidate.decode_micros,
        energy_millijoules: baseline
            .trial
            .energy_millijoules
            .zip(candidate.trial.energy_millijoules),
        draft_acceptance: match experiment.strategy {
            Strategy::Speculative {
                proposed, accepted, ..
            } => Some(Ratio {
                numerator: accepted,
                denominator: proposed,
            }),
            _ => None,
        },
        kv_transfer_faster_than_rebuild: match experiment.strategy {
            Strategy::DistributedKv {
                transfer_micros,
                rebuild_micros,
                ..
            } => Some(transfer_micros < rebuild_micros),
            _ => None,
        },
    }))
}

/// Reviewable repeated experiment campaigns and explicit rollback gate.
pub mod campaign;

/// Bounded KV, speculative and MoE strategy state contracts.
pub mod strategy_state;
