#![allow(clippy::unwrap_used)]
use ai_performance::{
    planning::{Cache, Key, Receipt, Timing},
    series::*,
};
fn scenario(environment: u8) -> Scenario {
    Scenario {
        key: Key {
            workload: [1; 32],
            environment: [environment; 32],
            context: 2048,
        },
        cache: Cache::Warm,
        output_tokens: 32,
        pools: vec![1, 2],
    }
}
fn policy() -> Policy {
    Policy {
        now: 100,
        max_age: 100,
        min_repeats: 5,
        p95_min_samples: 20,
    }
}
fn trials(s: &Scenario, latency: u64, repeats: usize) -> Vec<Trial> {
    (0..=repeats)
        .map(|i| {
            let artifact = [(i + 1) as u8; 32];
            Trial {
                artifact,
                observed_at: i as u64,
                warmup: i == 0,
                outcome: Outcome::Success(Box::new(Receipt {
                    key: s.key,
                    evidence: artifact,
                    quality_evidence: [99; 32],
                    observed_at: i as u64,
                    completed_and_cleaned: true,
                    quality_accepted_by_host: true,
                    cache: s.cache,
                    timing: Timing {
                        load_us: 0,
                        prefill_us: 10,
                        decode_us: latency + i as u64,
                        output_tokens: s.output_tokens,
                        average_power_mw: Some(1000),
                    },
                    peaks: vec![(1, 100 + i as u64), (2, 200)],
                })),
            }
        })
        .collect()
}
#[test]
fn five_repeats_and_warmup_separate() {
    let s = scenario(2);
    let r = summarize(&s, &trials(&s, 100, 5), policy()).unwrap();
    assert!(r.usable);
    assert_eq!(r.warmups, 1);
    assert_eq!(r.repetitions, 5);
    assert_eq!(r.decode_us.unwrap().median, 103);
    assert_eq!(r.decode_us.unwrap().p95, None);
    assert_eq!(r.worst_peaks, vec![(1, 105), (2, 200)]);
}
#[test]
fn p95_only_when_enough_repeats() {
    let s = scenario(2);
    let r = summarize(&s, &trials(&s, 100, 20), policy()).unwrap();
    assert_eq!(r.decode_us.unwrap().p95, Some(119));
}
#[test]
fn failures_preserved_no_selection() {
    let s = scenario(2);
    let mut t = trials(&s, 100, 5);
    t[3].outcome = Outcome::Failed(Failure::Oom);
    let r = summarize(&s, &t, policy()).unwrap();
    assert!(!r.usable);
    assert_eq!(r.failures.len(), 1);
    assert_eq!(r.decode_us.unwrap().count, 4);
}
#[test]
fn missing_warmup_or_repeats_not_usable() {
    let s = scenario(2);
    let mut t = trials(&s, 100, 5);
    t.remove(0);
    assert!(!summarize(&s, &t, policy()).unwrap().usable);
    assert!(!summarize(&s, &trials(&s, 100, 4), policy()).unwrap().usable);
}
#[test]
fn duplicate_artifact_and_order_rejected() {
    let s = scenario(2);
    let mut t = trials(&s, 100, 5);
    t[2] = t[1].clone();
    assert_eq!(summarize(&s, &t, policy()), Err(Error::Duplicate));
    let mut t = trials(&s, 100, 5);
    t[3].warmup = true;
    assert_eq!(summarize(&s, &t, policy()), Err(Error::Sequence));
}
#[test]
fn receipt_drift_and_quality_rejected() {
    let s = scenario(2);
    let mut t = trials(&s, 100, 5);
    if let Outcome::Success(r) = &mut t[1].outcome {
        r.key.environment = [3; 32];
    }
    assert_eq!(summarize(&s, &t, policy()), Err(Error::Drift));
    let mut t = trials(&s, 100, 5);
    if let Outcome::Success(r) = &mut t[1].outcome {
        r.quality_accepted_by_host = false;
    }
    assert_eq!(summarize(&s, &t, policy()), Err(Error::Quality));
}
#[test]
fn absent_power_not_zero_or_partial_average() {
    let s = scenario(2);
    let mut t = trials(&s, 100, 5);
    if let Outcome::Success(r) = &mut t[1].outcome {
        r.timing.average_power_mw = None;
    }
    let r = summarize(&s, &t, policy()).unwrap();
    assert!(r.usable);
    assert_eq!(r.power_mw, None);
}
#[test]
fn pool_coverage_and_cleanup_required() {
    let s = scenario(2);
    let mut t = trials(&s, 100, 5);
    if let Outcome::Success(r) = &mut t[1].outcome {
        r.peaks[0].0 = 2;
    }
    assert_eq!(summarize(&s, &t, policy()), Err(Error::PeakMismatch));
    let mut t = trials(&s, 100, 5);
    if let Outcome::Success(r) = &mut t[1].outcome {
        r.completed_and_cleaned = false;
    }
    assert_eq!(summarize(&s, &t, policy()), Err(Error::Incomplete));
}
#[test]
fn stale_and_overflow_rejected() {
    let s = scenario(2);
    let mut p = policy();
    p.max_age = 1;
    assert_eq!(summarize(&s, &trials(&s, 100, 5), p), Err(Error::Stale));
    let mut t = trials(&s, 100, 5);
    if let Outcome::Success(r) = &mut t[1].outcome {
        r.timing.load_us = u64::MAX;
    }
    assert_eq!(summarize(&s, &t, policy()), Err(Error::Overflow));
}
#[test]
fn comparison_rejects_noise_and_requires_margin() {
    let a = scenario(2);
    let b = scenario(3);
    let a = summarize(&a, &trials(&a, 100, 5), policy()).unwrap();
    let fast = summarize(&b, &trials(&b, 60, 5), policy()).unwrap();
    let near = summarize(&b, &trials(&b, 98, 5), policy()).unwrap();
    assert_eq!(
        compare(&a, &fast, Objective::TotalLatency, 1000),
        Ok(Comparison::CandidateWins)
    );
    assert_eq!(
        compare(&a, &near, Objective::DecodeLatency, 1000),
        Ok(Comparison::OverlappingOrBelowThreshold)
    );
}
