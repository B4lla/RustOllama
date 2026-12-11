#![allow(clippy::unwrap_used)]
use ai_runtime_llamacpp::{
    distributed::{Backend, LayerRange, Workload},
    placement_search::*,
};
fn work() -> Workload {
    Workload {
        model: [1; 32],
        runtime_revision: [2; 32],
        protocol_revision: [3; 32],
        configuration: [4; 32],
        layer_count: 4,
    }
}
fn policy() -> Policy {
    Policy {
        coordinator: 1,
        now: 100,
        max_age: 90,
        max_devices: 3,
        max_nodes: 3,
        evaluation_budget: 10000,
        top_k: 16,
    }
}
fn device(id: u64, node: u64, pool: u64, backend: Backend, compute: u64) -> DeviceCost {
    DeviceCost {
        id,
        node,
        pool,
        backend,
        workload: work(),
        build_evidence: [5; 32],
        calibration: [6; 32],
        observed_at: 90,
        fixed_bytes: 10,
        layers: vec![
            LayerCost {
                weights: 60,
                kv: 20,
                scratch: 10,
                predicted_prefill_us: compute,
                predicted_decode_us: compute
            };
            4
        ],
    }
}
fn budget(pool: u64, node: u64, bytes: u64) -> Budget {
    Budget {
        pool,
        node,
        available_bytes: bytes,
        evidence: [7; 32],
        observed_at: 90,
    }
}
fn route(node: u64, rate: u64) -> RouteCost {
    RouteCost {
        remote: node,
        evidence: [8; 32],
        observed_at: 90,
        send_bytes_per_second: rate,
        receive_bytes_per_second: rate,
        round_trip_us: 10,
    }
}
fn overhead(id: u64, node: u64) -> Vec<RemoteOverhead> {
    let mut v = vec![];
    for start in 0..4 {
        for end in start + 1..=4 {
            v.push(RemoteOverhead {
                remote: node,
                start,
                end,
                device: id,
                prefill: TrafficEstimate {
                    send_bytes: 100,
                    receive_bytes: 100,
                    round_trips: 1,
                },
                decode: TrafficEstimate {
                    send_bytes: 100,
                    receive_bytes: 100,
                    round_trips: 1,
                },
                evidence: [9; 32],
            });
        }
    }
    v
}
#[test]
fn local_baseline_and_exact_capacity() {
    let d = device(1, 1, 1, Backend::Cuda, 20);
    let r = search(
        work(),
        &[d.clone()],
        &[budget(1, 1, 370)],
        &[],
        &[],
        policy(),
    )
    .unwrap();
    assert!(r.complete);
    assert_eq!(r.candidates.len(), 1);
    assert_eq!(r.candidates[0].pools, vec![(1, 370)]);
    assert!(
        search(work(), &[d], &[budget(1, 1, 369)], &[], &[], policy())
            .unwrap()
            .candidates
            .is_empty()
    );
}
#[test]
fn distributed_capacity_even_if_local_cannot_fit() {
    let r = search(
        work(),
        &[
            device(1, 1, 1, Backend::Cuda, 20),
            device(2, 2, 2, Backend::Cpu, 100),
        ],
        &[budget(1, 1, 200), budget(2, 2, 200)],
        &[route(2, 1_000_000)],
        &overhead(2, 2),
        policy(),
    )
    .unwrap();
    assert!(!r.candidates.is_empty());
    assert!(
        r.candidates
            .iter()
            .all(|c| c.nodes == 2 && c.ranges.len() == 2)
    );
    assert!(r.candidates.iter().all(|c| c.ranges[0].end == 2));
}
#[test]
fn shared_pool_not_additive() {
    let d = [
        device(1, 1, 1, Backend::Cpu, 20),
        device(2, 1, 1, Backend::Vulkan, 10),
    ];
    let r = search(work(), &d, &[budget(1, 1, 300)], &[], &[], policy()).unwrap();
    assert!(r.candidates.is_empty());
}
#[test]
fn slow_route_favors_local_prediction() {
    let d = [
        device(1, 1, 1, Backend::Cuda, 50),
        device(2, 2, 2, Backend::Vulkan, 1),
    ];
    let b = [budget(1, 1, 1000), budget(2, 2, 1000)];
    let r = search(work(), &d, &b, &[route(2, 100)], &overhead(2, 2), policy()).unwrap();
    assert_eq!(r.candidates[0].nodes, 1);
}
#[test]
fn missing_segment_calibration_excludes_remote() {
    let r = search(
        work(),
        &[
            device(1, 1, 1, Backend::Cuda, 20),
            device(2, 2, 2, Backend::Vulkan, 10),
        ],
        &[budget(1, 1, 1000), budget(2, 2, 1000)],
        &[route(2, 1_000_000)],
        &[],
        policy(),
    )
    .unwrap();
    assert_eq!(r.candidates.len(), 1);
    assert!(r.excluded_calibration > 0);
}
#[test]
fn missing_route_stale_and_revision() {
    let a = device(1, 1, 1, Backend::Cuda, 20);
    let mut b = device(2, 2, 2, Backend::Vulkan, 10);
    let budgets = [budget(1, 1, 1000), budget(2, 2, 1000)];
    assert_eq!(
        search(
            work(),
            &[a.clone(), b.clone()],
            &budgets,
            &[],
            &[],
            policy()
        ),
        Err(Error::MissingRoute)
    );
    b.observed_at = 1;
    assert_eq!(
        search(
            work(),
            &[a.clone(), b.clone()],
            &budgets,
            &[route(2, 100)],
            &[],
            policy()
        ),
        Err(Error::Stale)
    );
    b.observed_at = 90;
    b.workload.configuration = [99; 32];
    assert_eq!(
        search(work(), &[a, b], &budgets, &[route(2, 100)], &[], policy()),
        Err(Error::Revision)
    );
}
#[test]
fn physical_pool_owner_checked() {
    assert_eq!(
        search(
            work(),
            &[device(1, 1, 1, Backend::Cuda, 20)],
            &[budget(1, 2, 1000)],
            &[],
            &[],
            policy()
        ),
        Err(Error::Incompatible)
    );
}
#[test]
fn evaluation_budget_reports_incomplete() {
    let mut p = policy();
    p.evaluation_budget = 1;
    let r = search(
        work(),
        &[
            device(1, 1, 1, Backend::Cuda, 20),
            device(2, 2, 2, Backend::Cpu, 30),
        ],
        &[budget(1, 1, 1000), budget(2, 2, 1000)],
        &[route(2, 100)],
        &overhead(2, 2),
        p,
    )
    .unwrap();
    assert!(!r.complete);
    assert_eq!(r.examined, 1);
}
#[test]
fn coordinator_required_and_three_nodes() {
    let d = [
        device(1, 1, 1, Backend::Cuda, 20),
        device(2, 2, 2, Backend::Vulkan, 10),
        device(3, 3, 3, Backend::Cpu, 100),
    ];
    let mut t = overhead(2, 2);
    t.extend(overhead(3, 3));
    let r = search(
        work(),
        &d,
        &[budget(1, 1, 200), budget(2, 2, 100), budget(3, 3, 100)],
        &[route(2, 1000), route(3, 1000)],
        &t,
        policy(),
    )
    .unwrap();
    assert!(!r.candidates.is_empty());
    assert!(r.candidates.iter().all(|c| c.nodes == 3));
}
#[test]
fn memory_overflow_and_duplicate() {
    let mut d = device(1, 1, 1, Backend::Cuda, 20);
    d.layers[0].weights = u64::MAX;
    assert_eq!(
        search(work(), &[d], &[budget(1, 1, 1000)], &[], &[], policy()),
        Err(Error::Overflow)
    );
    let d = device(1, 1, 1, Backend::Cuda, 20);
    assert_eq!(
        search(
            work(),
            &[d.clone(), d],
            &[budget(1, 1, 1000)],
            &[],
            &[],
            policy()
        ),
        Err(Error::Duplicate)
    );
}

#[test]
fn explicit_manual_split_uses_calibration_and_shared_capacity() {
    let devices = [
        device(1, 1, 1, Backend::Cuda, 20),
        device(2, 2, 2, Backend::Cpu, 100),
    ];
    let budgets = [budget(1, 1, 190), budget(2, 2, 190)];
    let routes = [route(2, 1_000_000)];
    let remote = overhead(2, 2);
    let ranges = [
        LayerRange {
            start: 0,
            end: 2,
            device: 1,
        },
        LayerRange {
            start: 2,
            end: 4,
            device: 2,
        },
    ];
    let selected = select(
        work(),
        &devices,
        &budgets,
        &routes,
        &remote,
        policy(),
        &[1, 2],
        SelectionMode::Manual(&ranges),
    )
    .unwrap();
    assert_eq!(selected.ranges, ranges);
    assert_eq!(selected.pools, vec![(1, 190), (2, 190)]);
    let too_small = [budget(1, 1, 189), budget(2, 2, 190)];
    assert_eq!(
        select(
            work(),
            &devices,
            &too_small,
            &routes,
            &remote,
            policy(),
            &[1, 2],
            SelectionMode::Manual(&ranges),
        ),
        Err(SelectionError::NoFeasiblePlacement)
    );
    let gap = [
        ranges[0],
        LayerRange {
            start: 3,
            ..ranges[1]
        },
    ];
    assert_eq!(
        select(
            work(),
            &devices,
            &budgets,
            &routes,
            &remote,
            policy(),
            &[1, 2],
            SelectionMode::Manual(&gap),
        ),
        Err(SelectionError::InvalidSelection)
    );
    assert_eq!(
        select(
            work(),
            &devices,
            &budgets,
            &routes,
            &remote,
            policy(),
            &[1],
            SelectionMode::Manual(&ranges),
        ),
        Err(SelectionError::InvalidSelection)
    );
}

#[test]
fn local_only_excludes_unavailable_remote_and_auto_requires_complete_search() {
    let devices = [
        device(1, 1, 1, Backend::Cuda, 20),
        device(2, 2, 2, Backend::Cpu, 1),
    ];
    let budgets = [budget(1, 1, 370), budget(2, 2, 370)];
    let local = select(
        work(),
        &devices,
        &budgets,
        &[],
        &[],
        policy(),
        &[1, 2],
        SelectionMode::LocalOnly,
    )
    .unwrap();
    assert_eq!(local.nodes, 1);
    assert_eq!(local.ranges[0].device, 1);
    let mut limited = policy();
    limited.evaluation_budget = 1;
    assert_eq!(
        select(
            work(),
            &devices,
            &budgets,
            &[route(2, 1000)],
            &overhead(2, 2),
            limited,
            &[1, 2],
            SelectionMode::Automatic,
        ),
        Err(SelectionError::IncompleteSearch)
    );
    assert_eq!(
        select(
            work(),
            &devices,
            &budgets,
            &[],
            &[],
            policy(),
            &[1, 1],
            SelectionMode::Automatic,
        ),
        Err(SelectionError::InvalidSelection)
    );
}

#[cfg(feature = "rpc-journal")]
#[test]
fn saved_profile_revalidates_current_identity_and_capacity() {
    use ai_runtime_llamacpp::placement_profile::{Mode, Profile, ProfileError};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("placement.json");
    let profile = Profile {
        version: 1,
        workload: work(),
        coordinator: 1,
        allowed_devices: vec![1],
        mode: Mode::LocalOnly,
    };
    profile.save(&path).unwrap();
    let loaded = Profile::load(&path).unwrap();
    assert_eq!(profile, loaded);
    let devices = [device(1, 1, 1, Backend::Cuda, 20)];
    let budgets = [budget(1, 1, 370)];
    assert_eq!(
        loaded
            .plan(work(), &devices, &budgets, &[], &[], policy())
            .unwrap()
            .nodes,
        1
    );
    let too_small = [budget(1, 1, 369)];
    assert!(matches!(
        loaded.plan(work(), &devices, &too_small, &[], &[], policy()),
        Err(ProfileError::Selection(SelectionError::NoFeasiblePlacement))
    ));
    let mut changed = work();
    changed.model = [99; 32];
    assert!(matches!(
        loaded.plan(changed, &devices, &budgets, &[], &[], policy()),
        Err(ProfileError::Mismatch)
    ));
    let mut invalid = profile.clone();
    invalid.allowed_devices.push(1);
    assert!(invalid.save(&path).is_err());
    assert_eq!(Profile::load(&path).unwrap(), profile);
    std::fs::write(&path, vec![b' '; 64 * 1024 + 1]).unwrap();
    assert!(matches!(Profile::load(&path), Err(ProfileError::Limit)));
}
