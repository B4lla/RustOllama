use ai_performance::{
    experiments::*,
    transport::{Policy, Trial},
};

fn measurement(candidate: bool) -> Measurement {
    Measurement {
        trial: Trial {
            scenario: [1; 32],
            variant: [if candidate { 3 } else { 2 }; 32],
            evidence: [if candidate { 5 } else { 4 }; 32],
            observed_at: 90,
            completed: 5,
            attempted: 5,
            elapsed_micros: if candidate { 800 } else { 1000 },
            energy_millijoules: Some(100),
            quality_passed: Some(true),
            stability_passed: Some(true),
        },
        workload: Workload::SingleGeneration,
        generated_tokens: 100,
        prefill_wire_bytes: 40,
        decode_wire_bytes: if candidate { 200 } else { 100 },
        prefill_micros: 100,
        decode_micros: 500,
        ttft_p95_micros: 100,
    }
}
fn experiment(strategy: Strategy) -> Experiment {
    Experiment {
        strategy,
        runtime_supported: Some(true),
        model_compatible: Some(true),
        support_evidence: [6; 32],
        candidate: measurement(true),
    }
}
fn policy() -> ExperimentPolicy {
    ExperimentPolicy {
        comparison: Policy {
            min_runs: 5,
            min_time_gain_bps: 1000,
            max_energy_increase_bps: 0,
            max_age: 20,
        },
        max_ttft_increase_bps: 0,
        require_kv_transfer_gain: true,
    }
}
fn run(e: Experiment) -> Outcome {
    evaluate(measurement(false), e, policy(), 100, true)
}
fn moe() -> Strategy {
    Strategy::Moe {
        activated_experts: 300,
        expert_weight_bytes: 0,
        routed_tokens: 100,
        routing_preserved: Some(true),
        all_experts_available: Some(true),
        per_token_weight_streaming: false,
        target_is_1gbe: true,
    }
}
#[test]
fn disabled_without_opt_in() {
    let mut e = experiment(Strategy::Layer);
    e.runtime_supported = None;
    assert_eq!(
        evaluate(measurement(false), e, policy(), 100, false),
        Outcome::KeepDisabled
    );
}
#[test]
fn unknown_or_incompatible_support() {
    let mut e = experiment(Strategy::Layer);
    e.runtime_supported = None;
    assert_eq!(run(e), Outcome::MissingEvidence);
    e.model_compatible = Some(false);
    assert_eq!(run(e), Outcome::Incompatible);
    e.runtime_supported = Some(true);
    e.model_compatible = Some(true);
    e.support_evidence = [0; 32];
    assert_eq!(run(e), Outcome::MissingEvidence);
}
#[test]
fn layer_reports_exact_traffic_ratio_without_activating() {
    let Outcome::EligibleForReview(c) = run(experiment(Strategy::Layer)) else {
        panic!("expected review");
    };
    assert_eq!(
        c.baseline_decode_bytes_per_token,
        Ratio {
            numerator: 100,
            denominator: 100
        }
    );
    assert_eq!(
        c.candidate_decode_bytes_per_token,
        Ratio {
            numerator: 200,
            denominator: 100
        }
    );
    assert_eq!(c.draft_acceptance, None);
    assert_eq!(
        c.candidate_total_bytes_per_token,
        Ratio {
            numerator: 240,
            denominator: 100
        }
    );
}
#[test]
fn different_scenario_and_stale_evidence() {
    let mut e = experiment(Strategy::HybridPlacement);
    e.candidate.trial.scenario = [8; 32];
    assert_eq!(run(e), Outcome::NotComparable);
    e.candidate.trial.scenario = [1; 32];
    e.candidate.trial.observed_at = 79;
    assert_eq!(run(e), Outcome::StaleEvidence);
}
#[test]
fn malformed_counts_and_overflow() {
    let mut e = experiment(Strategy::Layer);
    e.candidate.generated_tokens = 0;
    assert_eq!(run(e), Outcome::InvalidEvidence);
    e.candidate.generated_tokens = 1;
    e.candidate.prefill_wire_bytes = u64::MAX;
    assert_eq!(run(e), Outcome::InvalidEvidence);
}
#[test]
fn data_parallel_is_not_distributed_generation() {
    let mut e = experiment(Strategy::DataParallel);
    assert_eq!(run(e), Outcome::NotComparable);
    e.candidate.workload = Workload::IndependentJobs;
    assert_eq!(run(e), Outcome::NotComparable);
    let mut base = measurement(false);
    base.workload = Workload::IndependentJobs;
    assert!(matches!(
        evaluate(base, e, policy(), 100, true),
        Outcome::EligibleForReview(_)
    ));
}
#[test]
fn pipeline_requires_concurrent_work_and_rpc_failure() {
    let mut e = experiment(Strategy::Pipeline {
        microbatches: 2,
        rpc_gate_failed: [0; 32],
    });
    assert_eq!(run(e), Outcome::NotComparable);
    let mut base = measurement(false);
    base.workload = Workload::ConcurrentGenerations;
    e.candidate.workload = base.workload;
    assert_eq!(
        evaluate(base, e, policy(), 100, true),
        Outcome::MissingEvidence
    );
    e.strategy = Strategy::Pipeline {
        microbatches: 2,
        rpc_gate_failed: [7; 32],
    };
    assert!(matches!(
        evaluate(base, e, policy(), 100, true),
        Outcome::EligibleForReview(_)
    ));
}
#[test]
fn tensor_requires_link_evidence() {
    assert_eq!(
        run(experiment(Strategy::Tensor {
            suitable_link_evidence: [0; 32]
        })),
        Outcome::MissingEvidence
    );
    assert!(matches!(
        run(experiment(Strategy::Tensor {
            suitable_link_evidence: [7; 32]
        })),
        Outcome::EligibleForReview(_)
    ));
}
#[test]
fn speculative_requires_verification_and_valid_counts() {
    let mut e = experiment(Strategy::Speculative {
        proposed: 10,
        accepted: 11,
        coordination_micros: 2,
        verifier_passed: Some(true),
    });
    assert_eq!(run(e), Outcome::InvalidEvidence);
    e.strategy = Strategy::Speculative {
        proposed: 10,
        accepted: 7,
        coordination_micros: 2,
        verifier_passed: None,
    };
    assert_eq!(run(e), Outcome::MissingEvidence);
    e.strategy = Strategy::Speculative {
        proposed: 10,
        accepted: 7,
        coordination_micros: 2,
        verifier_passed: Some(false),
    };
    assert_eq!(run(e), Outcome::RejectConsistency);
    e.strategy = Strategy::Speculative {
        proposed: 10,
        accepted: 7,
        coordination_micros: 2,
        verifier_passed: Some(true),
    };
    let Outcome::EligibleForReview(c) = run(e) else {
        panic!("expected review");
    };
    assert_eq!(
        c.draft_acceptance,
        Some(Ratio {
            numerator: 7,
            denominator: 10
        })
    );
    e.candidate.generated_tokens = 6;
    assert_eq!(run(e), Outcome::InvalidEvidence);
}
#[test]
fn kv_compares_transfer_to_rebuild_and_checks_isolation() {
    let mut e = experiment(Strategy::DistributedKv {
        transfer_micros: 20,
        rebuild_micros: 10,
        isolation_passed: Some(true),
    });
    assert_eq!(run(e), Outcome::RejectPerformance);
    let mut p = policy();
    p.require_kv_transfer_gain = false;
    let Outcome::EligibleForReview(c) = evaluate(measurement(false), e, p, 100, true) else {
        panic!("expected review");
    };
    assert_eq!(c.kv_transfer_faster_than_rebuild, Some(false));
    e.strategy = Strategy::DistributedKv {
        transfer_micros: 5,
        rebuild_micros: 10,
        isolation_passed: Some(false),
    };
    assert_eq!(run(e), Outcome::RejectConsistency);
}
#[test]
fn prefill_decode_needs_consistency() {
    assert_eq!(
        run(experiment(Strategy::PrefillDecode {
            consistency_passed: None
        })),
        Outcome::MissingEvidence
    );
    assert_eq!(
        run(experiment(Strategy::PrefillDecode {
            consistency_passed: Some(false)
        })),
        Outcome::RejectConsistency
    );
}
#[test]
fn moe_preserves_experts_and_routing() {
    let e = experiment(moe());
    assert!(matches!(run(e), Outcome::EligibleForReview(_)));
    let mut e = e;
    e.strategy = Strategy::Moe {
        activated_experts: 300,
        expert_weight_bytes: 10,
        routed_tokens: 100,
        routing_preserved: Some(false),
        all_experts_available: Some(true),
        per_token_weight_streaming: false,
        target_is_1gbe: true,
    };
    assert_eq!(run(e), Outcome::RejectConsistency);
    e.strategy = Strategy::Moe {
        activated_experts: 300,
        expert_weight_bytes: 10,
        routed_tokens: 100,
        routing_preserved: Some(true),
        all_experts_available: Some(false),
        per_token_weight_streaming: false,
        target_is_1gbe: true,
    };
    assert_eq!(run(e), Outcome::RejectConsistency);
}
#[test]
fn moe_rejects_per_token_weight_streaming_on_1gbe() {
    let e = experiment(Strategy::Moe {
        activated_experts: 300,
        expert_weight_bytes: 10,
        routed_tokens: 100,
        routing_preserved: Some(true),
        all_experts_available: Some(true),
        per_token_weight_streaming: true,
        target_is_1gbe: true,
    });
    assert_eq!(run(e), Outcome::RejectTargetTopology);
}
#[test]
fn quality_stability_energy_and_latency_are_gates() {
    let mut e = experiment(Strategy::Layer);
    e.candidate.trial.quality_passed = Some(false);
    assert_eq!(run(e), Outcome::RejectQualityOrStability);
    e.candidate.trial.quality_passed = Some(true);
    e.candidate.trial.stability_passed = None;
    assert_eq!(run(e), Outcome::MissingEvidence);
    e.candidate.trial.stability_passed = Some(true);
    e.candidate.trial.energy_millijoules = Some(101);
    assert_eq!(run(e), Outcome::RejectEnergy);
    e.candidate.trial.energy_millijoules = Some(100);
    e.candidate.ttft_p95_micros = 101;
    assert_eq!(run(e), Outcome::RejectPerformance);
    let mut p = policy();
    p.max_ttft_increase_bps = 100;
    assert!(matches!(
        evaluate(measurement(false), e, p, 100, true),
        Outcome::EligibleForReview(_)
    ));
}
#[test]
fn no_speed_gain_is_rejected() {
    let mut e = experiment(Strategy::Layer);
    e.candidate.trial.elapsed_micros = 901;
    assert_eq!(run(e), Outcome::RejectPerformance);
}

#[test]
fn d190_unmeasured_energy_is_not_fabricated_and_other_gates_remain() {
    let mut b = measurement(false);
    let mut e = experiment(Strategy::Layer);
    b.trial.energy_millijoules = None;
    e.candidate.trial.energy_millijoules = None;
    let Outcome::EligibleForReview(report) = evaluate(b, e, policy(), 100, true) else {
        panic!("expected review");
    };
    assert_eq!(report.energy_millijoules, None);
    e.candidate.trial.quality_passed = Some(false);
    assert_eq!(
        evaluate(b, e, policy(), 100, true),
        Outcome::RejectQualityOrStability
    );
    e.candidate.trial.quality_passed = Some(true);
    e.candidate.trial.elapsed_micros = b.trial.elapsed_micros;
    assert_eq!(
        evaluate(b, e, policy(), 100, true),
        Outcome::RejectPerformance
    );
}
#[test]
fn d190_partial_or_measured_regression_cannot_bypass_energy_gate() {
    let b = measurement(false);
    let mut e = experiment(Strategy::Layer);
    e.candidate.trial.energy_millijoules = None;
    assert_eq!(
        evaluate(b, e, policy(), 100, true),
        Outcome::MissingEvidence
    );
    e.candidate.trial.energy_millijoules = Some(101);
    assert_eq!(evaluate(b, e, policy(), 100, true), Outcome::RejectEnergy);
    e.candidate.trial.energy_millijoules = Some(100);
    let Outcome::EligibleForReview(report) = evaluate(b, e, policy(), 100, true) else {
        panic!("expected review");
    };
    assert_eq!(report.energy_millijoules, Some((100, 100)));
}
