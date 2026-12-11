#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_runtime_llamacpp::distributed::*;

const LIMITS: Limits = Limits {
    devices: 4,
    ranges: 16,
    links: 2,
};
fn run() -> RunReceipt {
    let workload = Workload {
        model: [1; 32],
        runtime_revision: [2; 32],
        protocol_revision: [3; 32],
        configuration: [4; 32],
        layer_count: 8,
    };
    let device = |id, node, backend| DeviceReceipt {
        id,
        node,
        backend,
        runtime_revision: workload.runtime_revision,
        protocol_revision: workload.protocol_revision,
        build_evidence: [5; 32],
    };
    let snapshot = |micros, sent, received| Snapshot {
        micros,
        counters: vec![Counter {
            link: 7,
            epoch: 1,
            sent,
            received,
        }],
    };
    RunReceipt {
        id: 1,
        workload,
        placement: Placement {
            coordinator: 1,
            devices: vec![device(1, 1, Backend::Cuda), device(2, 2, Backend::Cpu)],
            ranges: vec![
                LayerRange {
                    start: 0,
                    end: 4,
                    device: 1,
                },
                LayerRange {
                    start: 4,
                    end: 8,
                    device: 2,
                },
            ],
            links: vec![LinkReceipt {
                id: 7,
                remote: 2,
                route_evidence: [6; 32],
            }],
            evidence: [7; 32],
        },
        cache: CacheReceipt {
            condition: Cache::Cold,
            evidence: [8; 32],
            hit_bytes: None,
        },
        evidence: [9; 32],
        outcome: Outcome::Completed,
        cleanup: Cleanup::ConfirmedByHost,
        boundaries: vec![
            snapshot(1, 100, 10),
            snapshot(1001, 1100, 110),
            snapshot(2001, 1300, 160),
            snapshot(3001, 1330, 180),
        ],
        phases: vec![
            PhaseReceipt {
                phase: Phase::Load,
                tokens: 0,
            },
            PhaseReceipt {
                phase: Phase::Prefill,
                tokens: 8,
            },
            PhaseReceipt {
                phase: Phase::Decode,
                tokens: 3,
            },
        ],
    }
}
#[test]
fn phase_deltas_are_not_weight_estimates() {
    let s = run().summarize(LIMITS).unwrap();
    assert_eq!(s.placement.nodes, 2);
    assert_eq!(
        s.phases[0].traffic[0],
        Traffic {
            link: 7,
            sent: 1000,
            received: 100
        }
    );
    assert_eq!(s.phases[1].traffic[0].sent, 200);
    assert_eq!(s.phases[2].bytes_per_token(), Some((50, 3)));
    assert_eq!(s.phases[0].bytes_per_token(), None);
}
#[test]
fn rejects_gap_overlap_unknown_device() {
    for range in [
        LayerRange {
            start: 5,
            end: 8,
            device: 2,
        },
        LayerRange {
            start: 3,
            end: 8,
            device: 2,
        },
        LayerRange {
            start: 4,
            end: 8,
            device: 9,
        },
    ] {
        let mut r = run();
        r.placement.ranges[1] = range;
        assert_eq!(r.summarize(LIMITS), Err(Error::Placement));
    }
}
#[test]
fn detects_noncontiguous_actual_placement() {
    let mut r = run();
    r.placement.ranges = vec![
        LayerRange {
            start: 0,
            end: 2,
            device: 1,
        },
        LayerRange {
            start: 2,
            end: 6,
            device: 2,
        },
        LayerRange {
            start: 6,
            end: 8,
            device: 1,
        },
    ];
    assert!(!r.summarize(LIMITS).unwrap().placement.contiguous_per_device);
}
#[test]
fn rejects_protocol_and_runtime_mismatch() {
    let mut r = run();
    r.placement.devices[1].protocol_revision = [9; 32];
    assert_eq!(r.summarize(LIMITS), Err(Error::Revision));
    let mut r = run();
    r.placement.devices[1].runtime_revision = [9; 32];
    assert_eq!(r.summarize(LIMITS), Err(Error::Revision));
}
#[test]
fn rejects_duplicate_devices_and_missing_links() {
    let mut r = run();
    r.placement.devices.push(r.placement.devices[0]);
    assert_eq!(r.summarize(LIMITS), Err(Error::Duplicate));
    let mut r = run();
    r.placement.links.clear();
    assert_eq!(r.summarize(LIMITS), Err(Error::Placement));
}
#[test]
fn counters_require_exact_links_and_epoch() {
    let mut r = run();
    r.boundaries[2].counters[0].epoch = 2;
    assert_eq!(r.summarize(LIMITS), Err(Error::Counters));
    let mut r = run();
    r.boundaries[2].counters[0].link = 9;
    assert_eq!(r.summarize(LIMITS), Err(Error::Counters));
}
#[test]
fn rejects_counter_reset_and_zero_interval() {
    let mut r = run();
    r.boundaries[2].counters[0].sent = 0;
    assert_eq!(r.summarize(LIMITS), Err(Error::Counters));
    let mut r = run();
    r.boundaries[2].micros = r.boundaries[1].micros;
    assert_eq!(r.summarize(LIMITS), Err(Error::Counters));
}
#[test]
fn rejects_missing_or_out_of_order_phase() {
    let mut r = run();
    r.phases.swap(1, 2);
    assert_eq!(r.summarize(LIMITS), Err(Error::Phase));
    let mut r = run();
    r.phases.pop();
    r.boundaries.pop();
    assert_eq!(r.summarize(LIMITS), Err(Error::Incomplete));
}
#[test]
fn interrupted_prefix_is_not_success_or_release() {
    let mut r = run();
    r.phases.pop();
    r.boundaries.pop();
    r.outcome = Outcome::Interrupted;
    r.cleanup = Cleanup::Unconfirmed;
    let s = r.summarize(LIMITS).unwrap();
    assert_eq!(s.outcome, Outcome::Interrupted);
    assert_eq!(s.cleanup, Cleanup::Unconfirmed);
    assert_eq!(s.phases.len(), 2);
}
#[test]
fn local_baseline_does_not_claim_distributed() {
    let mut r = run();
    r.placement.devices.pop();
    r.placement.ranges = vec![LayerRange {
        start: 0,
        end: 8,
        device: 1,
    }];
    r.placement.links.clear();
    for b in &mut r.boundaries {
        b.counters.clear();
    }
    assert_eq!(r.summarize(LIMITS).unwrap().placement.nodes, 1);
}
fn warm(cold: &RunReceipt) -> RunReceipt {
    let mut w = cold.clone();
    w.id = 2;
    w.evidence = [10; 32];
    w.cache.condition = Cache::Warm;
    w.cache.evidence = [11; 32];
    w
}
#[test]
fn cold_warm_requires_same_workload_and_topology() {
    let c = run();
    let mut w = warm(&c);
    assert!(compare_cache(&c, &w, LIMITS).is_ok());
    w.workload.configuration = [12; 32];
    assert_eq!(compare_cache(&c, &w, LIMITS), Err(Error::NotComparable));
    let mut w = warm(&c);
    w.placement.links[0].route_evidence = [12; 32];
    assert_eq!(compare_cache(&c, &w, LIMITS), Err(Error::NotComparable));
}
#[test]
fn comparison_rejects_reuse_and_uncertain_cleanup() {
    let c = run();
    let mut w = warm(&c);
    w.evidence = c.evidence;
    assert_eq!(compare_cache(&c, &w, LIMITS), Err(Error::NotComparable));
    let mut w = warm(&c);
    w.cleanup = Cleanup::Unconfirmed;
    assert_eq!(compare_cache(&c, &w, LIMITS), Err(Error::NotComparable));
}
#[test]
fn rejects_caps_and_missing_provenance() {
    let mut r = run();
    r.cache.evidence = [0; 32];
    assert_eq!(r.summarize(LIMITS), Err(Error::Invalid));
    assert_eq!(
        run().summarize(Limits {
            devices: 1,
            ..LIMITS
        }),
        Err(Error::Limit)
    );
}
#[test]
fn baseline_comparison_requires_local_run_and_quality_artifact() {
    let d = run();
    let mut l = d.clone();
    l.id = 2;
    l.evidence = [13; 32];
    l.placement.devices.pop();
    l.placement.ranges = vec![LayerRange {
        start: 0,
        end: 8,
        device: 1,
    }];
    l.placement.links.clear();
    for b in &mut l.boundaries {
        b.counters.clear();
    }
    assert!(compare_baseline(&l, &d, [14; 32], LIMITS).is_ok());
    assert_eq!(
        compare_baseline(&l, &d, [0; 32], LIMITS),
        Err(Error::NotComparable)
    );
    l.phases[1].tokens += 1;
    assert_eq!(
        compare_baseline(&l, &d, [14; 32], LIMITS),
        Err(Error::NotComparable)
    );
}
#[test]
fn no_division_by_zero_or_integer_truncation() {
    let mut r = run();
    r.phases[2].tokens = 0;
    assert_eq!(r.summarize(LIMITS), Err(Error::Phase));
    let s = PhaseSummary {
        phase: Phase::Decode,
        elapsed_micros: 1,
        tokens: 3,
        traffic: vec![Traffic {
            link: 7,
            sent: u64::MAX,
            received: u64::MAX,
        }],
    };
    assert_eq!(s.bytes_per_token(), Some((2 * u128::from(u64::MAX), 3)));
}
