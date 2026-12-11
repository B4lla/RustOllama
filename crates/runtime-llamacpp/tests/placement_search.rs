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
            SelectionMode::Manual(&ranges)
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
            SelectionMode::Manual(&gap)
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
            SelectionMode::Manual(&ranges)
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
            SelectionMode::Automatic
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
            SelectionMode::Automatic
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

mod admission {
    use super::*;
    use ai_runtime_llamacpp::{
        distributed::{Limits, LinkReceipt},
        rpc_admission::{
            ActiveSnapshot, Error, Inputs, Peer, ReservationReceipt, ReviewedPlan, review,
        },
        rpc_supervisor::{
            self, Absence, DataGrant, Fence, Intent, Participant, Phase, RunId, Supervisor,
        },
    };

    const ID: RunId = RunId {
        incarnation: 1,
        job: 42,
    };

    struct Fixture {
        devices: [DeviceCost; 2],
        budgets: [Budget; 2],
        routes: [RouteCost; 1],
        remote: Vec<RemoteOverhead>,
        peers: [Peer; 2],
        links: [LinkReceipt; 1],
    }

    impl Fixture {
        fn new() -> Self {
            Self {
                devices: [
                    device(1, 1, 1, Backend::Cuda, 20),
                    device(2, 2, 2, Backend::Cpu, 30),
                ],
                budgets: [budget(1, 1, 190), budget(2, 2, 190)],
                routes: [route(2, 1_000_000)],
                remote: overhead(2, 2),
                peers: [
                    Peer {
                        node: 1,
                        epoch: 11,
                        observed_at: 100,
                        evidence: [10; 32],
                    },
                    Peer {
                        node: 2,
                        epoch: 12,
                        observed_at: 100,
                        evidence: [11; 32],
                    },
                ],
                links: [LinkReceipt {
                    id: 21,
                    remote: 2,
                    route_evidence: [8; 32],
                }],
            }
        }

        fn plan(&self) -> Result<ReviewedPlan, Error> {
            review(
                Inputs {
                    workload: work(),
                    devices: &self.devices,
                    budgets: &self.budgets,
                    routes: &self.routes,
                    overhead: &self.remote,
                    peers: &self.peers,
                    links: &self.links,
                    policy: policy(),
                },
                ID,
                &[1, 2],
                SelectionMode::Automatic,
                [20; 32],
            )
        }

        fn active(&self) -> ActiveSnapshot<'_> {
            ActiveSnapshot {
                peers: &self.peers,
                links: &self.links,
            }
        }

        fn receipts(&self, plan: &ReviewedPlan) -> Vec<ReservationReceipt> {
            plan.allocations()
                .iter()
                .map(|allocation| ReservationReceipt {
                    participant: Participant {
                        fence: Fence {
                            run: ID,
                            node: allocation.node,
                            peer_epoch: allocation.peer_epoch,
                            generation: 1,
                        },
                        reservation: [allocation.node as u8; 32],
                        expires_at: 250,
                        data: (allocation.node == 2).then_some(DataGrant {
                            link: self.links[0].id,
                            route_evidence: self.links[0].route_evidence,
                            grant: [30; 32],
                            isolation_review: [31; 32],
                        }),
                    },
                    review: plan.review(),
                    peer_evidence: allocation.peer_evidence,
                    pools: allocation.pools.clone(),
                })
                .collect()
        }
    }

    fn lifecycle_policy() -> rpc_supervisor::Policy {
        rpc_supervisor::Policy {
            start_deadline: 200,
            run_deadline: 300,
            heartbeat_ttl: 30,
            placement_limits: Limits {
                devices: 8,
                ranges: 16,
                links: 2,
            },
            quality_policy: [22; 32],
        }
    }

    #[test]
    fn exact_reservations_feed_supervisor_and_disconnect_requires_release() {
        let f = Fixture::new();
        let plan = f.plan().unwrap();
        assert_eq!(plan.allocations().len(), 2);
        let receipts = f.receipts(&plan);
        let spec = plan
            .admit(&receipts, f.active(), lifecycle_policy(), 100)
            .unwrap();
        let mut supervisor = Supervisor::new(spec, 100).unwrap();
        assert_eq!(
            supervisor.poll(101).unwrap(),
            vec![Intent::Start {
                participant: receipts[1].participant,
                role: rpc_supervisor::Role::Worker,
            }]
        );
        supervisor.lost(receipts[1].participant.fence, 102).unwrap();
        assert_eq!(supervisor.view().phase, Phase::Stopping);
        assert_eq!(supervisor.poll(103).unwrap().len(), 2);
        for (i, receipt) in receipts.iter().enumerate() {
            let participant = receipt.participant;
            supervisor
                .absent(
                    Absence {
                        fence: participant.fence,
                        reservation: participant.reservation,
                        data: participant.data,
                        process_absence: [32; 32],
                        data_closed: participant.data.map(|_| [33; 32]),
                        reservation_release: [34; 32],
                    },
                    104 + i as u64,
                )
                .unwrap();
        }
        assert_eq!(supervisor.view().phase, Phase::Terminal);
    }

    #[test]
    fn rejects_partial_duplicate_and_underfunded_reservations() {
        let f = Fixture::new();
        let plan = f.plan().unwrap();
        let receipts = f.receipts(&plan);
        assert_eq!(
            plan.admit(&receipts[..1], f.active(), lifecycle_policy(), 100),
            Err(Error::Reservation)
        );
        let mut wrong = receipts.clone();
        wrong[0].pools[0].1 -= 1;
        assert_eq!(
            plan.admit(&wrong, f.active(), lifecycle_policy(), 100),
            Err(Error::Reservation)
        );
        let mut wrong = receipts.clone();
        wrong[0].participant.fence.run.job += 1;
        assert_eq!(
            plan.admit(&wrong, f.active(), lifecycle_policy(), 100),
            Err(Error::Reservation)
        );
        let mut wrong = receipts.clone();
        wrong[1] = wrong[0].clone();
        assert_eq!(
            plan.admit(&wrong, f.active(), lifecycle_policy(), 100),
            Err(Error::Reservation)
        );
        let mut wrong = receipts;
        wrong[1].review = [99; 32];
        assert_eq!(
            plan.admit(&wrong, f.active(), lifecycle_policy(), 100),
            Err(Error::Reservation)
        );
    }

    #[test]
    fn refuses_disconnected_repaired_expired_and_rerouted_peers() {
        let mut f = Fixture::new();
        let plan = f.plan().unwrap();
        let receipts = f.receipts(&plan);
        assert_eq!(
            plan.admit(
                &receipts,
                ActiveSnapshot {
                    peers: &f.peers[..1],
                    links: &f.links,
                },
                lifecycle_policy(),
                100,
            ),
            Err(Error::Identity)
        );
        f.peers[1].epoch += 1;
        assert_eq!(
            plan.admit(&receipts, f.active(), lifecycle_policy(), 100),
            Err(Error::Identity)
        );
        f.peers[1].epoch -= 1;
        f.links[0].id += 1;
        assert_eq!(
            plan.admit(&receipts, f.active(), lifecycle_policy(), 100),
            Err(Error::Route)
        );
        f.links[0].id -= 1;
        assert_eq!(
            plan.admit(&receipts, f.active(), lifecycle_policy(), 181),
            Err(Error::Identity)
        );
    }

    #[test]
    fn local_plan_never_enters_distributed_supervisor() {
        let mut f = Fixture::new();
        f.budgets[0].available_bytes = 370;
        let plan = review(
            Inputs {
                workload: work(),
                devices: &f.devices,
                budgets: &f.budgets,
                routes: &[],
                overhead: &[],
                peers: &f.peers[..1],
                links: &[],
                policy: policy(),
            },
            ID,
            &[1, 2],
            SelectionMode::LocalOnly,
            [20; 32],
        )
        .unwrap();
        assert!(plan.is_local());
        assert_eq!(
            plan.admit(&[], f.active(), lifecycle_policy(), 100),
            Err(Error::LocalOnly)
        );
    }

    #[cfg(all(unix, feature = "rpc-journal"))]
    #[test]
    fn admitted_journal_recovers_stop_only_after_restart() {
        use ai_runtime_llamacpp::rpc_journal::{Event, Journal};
        let f = Fixture::new();
        let plan = f.plan().unwrap();
        let receipts = f.receipts(&plan);
        let spec = plan
            .admit(&receipts, f.active(), lifecycle_policy(), 100)
            .unwrap();
        use std::{fs, os::unix::fs::PermissionsExt};
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let mut journal = Journal::begin(dir.path(), spec, 100).unwrap();
        assert_eq!(journal.poll(101).unwrap().intents.len(), 1);
        drop(journal);

        let mut recovered = Journal::recover(dir.path(), 102).unwrap();
        assert_eq!(recovered.view().unwrap().phase, Phase::Stopping);
        let batch = recovered.poll(103).unwrap();
        assert_eq!(batch.intents.len(), 2);
        assert!(
            batch
                .intents
                .iter()
                .all(|i| matches!(i, Intent::Stop { .. }))
        );
        for (i, receipt) in receipts.iter().enumerate() {
            let participant = receipt.participant;
            recovered
                .event(
                    Event::Absent(Absence {
                        fence: participant.fence,
                        reservation: participant.reservation,
                        data: participant.data,
                        process_absence: [32; 32],
                        data_closed: participant.data.map(|_| [33; 32]),
                        reservation_release: [34; 32],
                    }),
                    104 + i as u64,
                )
                .unwrap();
        }
        assert_eq!(recovered.view().unwrap().phase, Phase::Terminal);
        assert!(recovered.poll(106).unwrap().intents.is_empty());
    }

    #[cfg(all(unix, feature = "rpc-journal"))]
    fn private_root() -> tempfile::TempDir {
        use std::{fs, os::unix::fs::PermissionsExt};
        let root = tempfile::tempdir().unwrap();
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        root
    }

    #[cfg(all(unix, feature = "rpc-journal"))]
    #[test]
    fn admission_store_excludes_concurrent_and_abandoned_attempts() {
        use ai_runtime_llamacpp::rpc_store::{Error as StoreError, RunStore, inspect_intent};
        let f = Fixture::new();
        let plan = f.plan().unwrap();
        let root = private_root();
        let mut store = RunStore::open(root.path()).unwrap();
        assert!(matches!(RunStore::open(root.path()), Err(StoreError::Busy)));
        let pending = store.prepare(&plan).unwrap();
        let intent = inspect_intent(&root.path().join("rpc-runs/1-42"), ID).unwrap();
        assert_eq!(intent.allocations, plan.allocations());
        assert_eq!(intent.review, plan.review());
        drop(pending);
        drop(store);
        let mut reopened = RunStore::open(root.path()).unwrap();
        assert!(reopened.prepare(&plan).is_err());
        assert!(reopened.recover(ID, 101).is_err());
    }

    #[cfg(all(unix, feature = "rpc-journal"))]
    #[test]
    fn failed_admission_keeps_durable_reservation_intent() {
        use ai_runtime_llamacpp::rpc_store::{Error as StoreError, RunStore, inspect_intent};
        let f = Fixture::new();
        let plan = f.plan().unwrap();
        let root = private_root();
        let mut store = RunStore::open(root.path()).unwrap();
        let pending = store.prepare(&plan).unwrap();
        assert!(matches!(
            pending.admit(&[], f.active(), lifecycle_policy(), 100),
            Err(StoreError::Admission(Error::Reservation))
        ));
        assert!(inspect_intent(&root.path().join("rpc-runs/1-42"), ID).is_ok());
        assert!(store.prepare(&plan).is_err());
    }

    #[cfg(all(unix, feature = "rpc-journal"))]
    #[test]
    fn admitted_store_recovers_only_to_stop_and_blocks_until_released() {
        use ai_runtime_llamacpp::{rpc_journal::Event, rpc_store::RunStore};
        let f = Fixture::new();
        let plan = f.plan().unwrap();
        let receipts = f.receipts(&plan);
        let root = private_root();
        let mut store = RunStore::open(root.path()).unwrap();
        let pending = store.prepare(&plan).unwrap();
        let mut journal = pending
            .admit(&receipts, f.active(), lifecycle_policy(), 100)
            .unwrap();
        assert_eq!(journal.poll(101).unwrap().intents.len(), 1);
        assert!(store.prepare(&plan).is_err());
        drop(journal);
        drop(store);

        let mut store = RunStore::open(root.path()).unwrap();
        let mut journal = store.recover(ID, 102).unwrap();
        assert_eq!(journal.view().unwrap().phase, Phase::Stopping);
        for (i, receipt) in receipts.iter().enumerate() {
            let participant = receipt.participant;
            journal
                .event(
                    Event::Absent(Absence {
                        fence: participant.fence,
                        reservation: participant.reservation,
                        data: participant.data,
                        process_absence: [32; 32],
                        data_closed: participant.data.map(|_| [33; 32]),
                        reservation_release: [34; 32],
                    }),
                    103 + i as u64,
                )
                .unwrap();
        }
        assert_eq!(journal.view().unwrap().phase, Phase::Terminal);
        drop(journal);
        // The same incarnation/job remains reserved even after cleanup.
        assert!(store.prepare(&plan).is_err());
    }

    #[cfg(all(unix, feature = "rpc-journal"))]
    #[test]
    fn partial_release_requires_every_exact_allocation_and_preserves_run_id() {
        use ai_runtime_llamacpp::rpc_store::{
            ReleasedAllocation, ReservationRelease, RunStore, inspect_release,
        };
        let f = Fixture::new();
        let plan = f.plan().unwrap();
        let root = private_root();
        let mut store = RunStore::open(root.path()).unwrap();
        let pending = store.prepare(&plan).unwrap();
        drop(pending);
        let path = root.path().join("rpc-runs/1-42");
        assert!(store.check_admission().is_err());
        let mut release = ReservationRelease {
            version: 1,
            id: ID,
            review: plan.review(),
            released: plan
                .allocations()
                .iter()
                .map(|allocation| ReleasedAllocation {
                    allocation: allocation.clone(),
                    reservation_absence: [51; 32],
                    grant_absence: [52; 32],
                    acquisition_fenced: [53; 32],
                })
                .collect(),
        };
        let complete = release.clone();
        release.released.pop();
        assert!(store.reconcile_pending(&release).is_err());
        assert!(inspect_release(&path, ID).unwrap().is_none());
        release = complete.clone();
        release.released[0].acquisition_fenced = [0; 32];
        assert!(store.reconcile_pending(&release).is_err());
        release = complete.clone();
        release.released[0].allocation.pools[0].1 += 1;
        assert!(store.reconcile_pending(&release).is_err());
        store.reconcile_pending(&complete).unwrap();
        store.reconcile_pending(&complete).unwrap();
        assert!(store.check_admission().is_ok());
        assert_eq!(inspect_release(&path, ID).unwrap(), Some(complete.clone()));
        release = complete;
        release.released[0].grant_absence = [54; 32];
        assert!(store.reconcile_pending(&release).is_err());
        drop(store);
        let mut store = RunStore::open(root.path()).unwrap();
        assert!(store.check_admission().is_ok());
        assert!(store.prepare(&plan).is_err());
        assert!(store.recover(ID, 101).is_err());
    }

    #[cfg(all(unix, feature = "rpc-journal"))]
    #[test]
    fn partial_release_cannot_replace_a_live_journal() {
        use ai_runtime_llamacpp::rpc_store::{
            ReleasedAllocation, ReservationRelease, RunStore, inspect_release,
        };
        let f = Fixture::new();
        let plan = f.plan().unwrap();
        let receipts = f.receipts(&plan);
        let root = private_root();
        let mut store = RunStore::open(root.path()).unwrap();
        let pending = store.prepare(&plan).unwrap();
        let journal = pending
            .admit(&receipts, f.active(), lifecycle_policy(), 100)
            .unwrap();
        let release = ReservationRelease {
            version: 1,
            id: ID,
            review: plan.review(),
            released: plan
                .allocations()
                .iter()
                .map(|allocation| ReleasedAllocation {
                    allocation: allocation.clone(),
                    reservation_absence: [51; 32],
                    grant_absence: [52; 32],
                    acquisition_fenced: [53; 32],
                })
                .collect(),
        };
        assert!(store.reconcile_pending(&release).is_err());
        drop(journal);
        assert!(store.reconcile_pending(&release).is_err());
        let path = root.path().join("rpc-runs/1-42");
        assert!(inspect_release(&path, ID).unwrap().is_none());
    }

    #[cfg(all(unix, feature = "rpc-node-control"))]
    fn control_fixture() -> (
        Fixture,
        ai_node_agent::control::Coordinator,
        ai_runtime_llamacpp::rpc_node_control::RamBinding,
    ) {
        use ai_node_agent::control::{
            self, Coordinator, Endpoint, Heartbeat, LinkMetrics, Metrics,
        };
        let mut f = Fixture::new();
        let mut control = Coordinator::new(control::Limits {
            peers: 3,
            pending: 3,
            routes_per_peer: 3,
            pairing_ttl: 30,
            heartbeat_ttl: 30,
            measurement_ttl: 30,
        })
        .unwrap();
        control.tick(100).unwrap();
        let peer = f.peers[1].evidence;
        let challenge = control.begin_pairing(peer).unwrap();
        control.confirm_pairing(challenge, peer).unwrap();
        let session = control.open_session(peer).unwrap();
        control
            .heartbeat(
                session,
                Heartbeat {
                    sequence: 1,
                    metrics: Some(Metrics {
                        cpu_basis_points: None,
                        ram_installed_bytes: Some(4096),
                        ram_available_bytes: Some(2048),
                        ram_reservable_bytes: Some(190),
                        gpu_vram_bytes: None,
                        uptime_seconds: None,
                    }),
                },
            )
            .unwrap();
        let route = control
            .add_route(
                session,
                Endpoint {
                    interface: 1,
                    source: "192.0.2.1".parse().unwrap(),
                    destination: "192.0.2.2:1234".parse().unwrap(),
                },
            )
            .unwrap();
        control
            .record_measurement(
                session,
                route,
                100,
                LinkMetrics {
                    rtt_micros: 10,
                    jitter_micros: None,
                    loss_basis_points: None,
                    outbound_bps: 1_000_000,
                    inbound_bps: 1_000_000,
                },
                true,
            )
            .unwrap();
        f.peers[1].epoch = session.epoch;
        f.links[0].id = route;
        let binding = ai_runtime_llamacpp::rpc_node_control::RamBinding {
            node: 2,
            session,
            pool: 2,
        };
        (f, control, binding)
    }

    #[cfg(all(unix, feature = "rpc-node-control"))]
    #[test]
    fn node_control_admission_and_loss_are_durable() {
        use ai_node_agent::control::Objective;
        use ai_runtime_llamacpp::{
            rpc_journal::Event,
            rpc_node_control::{self, RemoteReceipt},
            rpc_store::RunStore,
        };
        let (f, mut control, binding) = control_fixture();
        let plan = f.plan().unwrap();
        let root = private_root();
        let mut store = RunStore::open(root.path()).unwrap();
        let pending = store.prepare(&plan).unwrap();
        let memory =
            rpc_node_control::reserve_remote_ram(&pending, &mut control, binding, 250).unwrap();
        assert_eq!(memory.request.bytes, 190);
        assert!(
            rpc_node_control::reserve_remote_ram(&pending, &mut control, binding, 250).is_err()
        );
        let data = control
            .grant_data(binding.session, f.links[0].id, Objective::Activations, 245)
            .unwrap();
        let remote = RemoteReceipt {
            binding,
            memory,
            data,
            physical_reservation: [41; 32],
            transport_grant: [42; 32],
            isolation_review: [43; 32],
        };
        let local = f.receipts(&plan)[0].clone();
        let mut journal = rpc_node_control::admit(
            pending,
            &control,
            f.peers[0],
            local.clone(),
            &[remote],
            &f.links,
            lifecycle_policy(),
        )
        .unwrap();
        let participant = journal.view().unwrap().nodes[1].participant;
        assert_eq!(participant.expires_at, 245);
        assert_eq!(participant.fence.generation, memory.generation);
        assert_eq!(journal.poll(101).unwrap().intents.len(), 1);
        control.tick(101).unwrap();
        rpc_node_control::revalidate_remote(&mut journal, &control, remote).unwrap();
        control.disconnected(binding.session).unwrap();
        assert!(rpc_node_control::revalidate_remote(&mut journal, &control, remote).is_err());
        assert_eq!(journal.view().unwrap().phase, Phase::Stopping);
        assert_eq!(journal.poll(102).unwrap().intents.len(), 2);
        assert_eq!(control.uncertain_memory(binding.session.peer), Some(memory));
        assert_eq!(control.uncertain_transfer(binding.session.peer), Some(data));
        control.confirmed_stopped(data).unwrap();
        control.confirmed_memory_released(memory, [44; 32]).unwrap();
        for p in [local.participant, participant] {
            journal
                .event(
                    Event::Absent(Absence {
                        fence: p.fence,
                        reservation: p.reservation,
                        data: p.data,
                        process_absence: [45; 32],
                        data_closed: p.data.map(|_| [46; 32]),
                        reservation_release: [44; 32],
                    }),
                    103,
                )
                .unwrap();
        }
        assert_eq!(journal.view().unwrap().phase, Phase::Terminal);
        drop(journal);
        assert!(store.check_admission().is_ok());
    }

    #[cfg(all(unix, feature = "rpc-node-control"))]
    #[test]
    fn node_control_rejects_stale_session_and_preserves_partial_marker() {
        use ai_node_agent::control::Objective;
        use ai_runtime_llamacpp::{
            rpc_node_control::{self, RemoteReceipt},
            rpc_store::RunStore,
        };
        let (f, mut control, binding) = control_fixture();
        let plan = f.plan().unwrap();
        let root = private_root();
        let mut store = RunStore::open(root.path()).unwrap();
        let pending = store.prepare(&plan).unwrap();
        let mut wrong = binding;
        wrong.pool = 1;
        assert!(rpc_node_control::reserve_remote_ram(&pending, &mut control, wrong, 250).is_err());
        let memory =
            rpc_node_control::reserve_remote_ram(&pending, &mut control, binding, 250).unwrap();
        let data = control
            .grant_data(binding.session, f.links[0].id, Objective::Activations, 250)
            .unwrap();
        control.disconnected(binding.session).unwrap();
        let remote = RemoteReceipt {
            binding,
            memory,
            data,
            physical_reservation: [41; 32],
            transport_grant: [42; 32],
            isolation_review: [43; 32],
        };
        assert!(
            rpc_node_control::admit(
                pending,
                &control,
                f.peers[0],
                f.receipts(&plan)[0].clone(),
                &[remote],
                &f.links,
                lifecycle_policy(),
            )
            .is_err()
        );
        assert!(store.check_admission().is_err());
        assert!(store.recover(ID, 101).is_err());
        assert_eq!(control.uncertain_memory(binding.session.peer), Some(memory));
    }

    #[cfg(all(unix, feature = "rpc-node-control"))]
    #[test]
    fn managed_dispatch_never_starts_after_loss_and_requires_exact_cleanup() {
        use ai_node_agent::control::Objective;
        use ai_runtime_llamacpp::{
            rpc_journal::{DispatchUnconfirmed, Event},
            rpc_node_control::{self, ManagedRun, RemoteReceipt},
            rpc_store::RunStore,
        };
        let (f, mut control, binding) = control_fixture();
        let plan = f.plan().unwrap();
        let root = private_root();
        let mut store = RunStore::open(root.path()).unwrap();
        let pending = store.prepare(&plan).unwrap();
        let memory =
            rpc_node_control::reserve_remote_ram(&pending, &mut control, binding, 250).unwrap();
        let data = control
            .grant_data(binding.session, f.links[0].id, Objective::Activations, 245)
            .unwrap();
        let remote = RemoteReceipt {
            binding,
            memory,
            data,
            physical_reservation: [41; 32],
            transport_grant: [42; 32],
            isolation_review: [43; 32],
        };
        let local = f.receipts(&plan)[0].clone();
        let mut run = ManagedRun::begin(
            pending,
            &control,
            f.peers[0],
            local.clone(),
            &[remote],
            &f.links,
            lifecycle_policy(),
        )
        .unwrap();
        let participant = run.view().unwrap().nodes[1].participant;
        control.tick(101).unwrap();
        control.disconnected(binding.session).unwrap();
        let report = run
            .drive(&control, |intent| {
                assert!(matches!(intent, Intent::Stop { .. }));
                Err(DispatchUnconfirmed)
            })
            .unwrap();
        assert_eq!(report.view.phase, Phase::Stopping);
        assert_eq!(report.observations.len(), 2);
        let remote_absence = Absence {
            fence: participant.fence,
            reservation: participant.reservation,
            data: participant.data,
            process_absence: [45; 32],
            data_closed: Some([46; 32]),
            reservation_release: [44; 32],
        };
        assert!(run.event(&control, Event::Absent(remote_absence)).is_err());
        let mut wrong = remote_absence;
        wrong.reservation_release = [0; 32];
        assert!(run.remote_absent(&mut control, wrong).is_err());
        assert_eq!(control.uncertain_memory(binding.session.peer), Some(memory));
        assert_eq!(control.uncertain_transfer(binding.session.peer), Some(data));
        run.remote_absent(&mut control, remote_absence).unwrap();
        assert_eq!(control.uncertain_memory(binding.session.peer), None);
        assert_eq!(control.uncertain_transfer(binding.session.peer), None);
        let local = local.participant;
        run.event(
            &control,
            Event::Absent(Absence {
                fence: local.fence,
                reservation: local.reservation,
                data: None,
                process_absence: [45; 32],
                data_closed: None,
                reservation_release: [44; 32],
            }),
        )
        .unwrap();
        assert_eq!(run.view().unwrap().phase, Phase::Terminal);
        drop(run);
        assert!(store.check_admission().is_ok());
    }

    #[cfg(all(unix, feature = "rpc-journal"))]
    #[test]
    fn recovery_step_never_starts_and_only_releases_confirmed_nodes() {
        use ai_runtime_llamacpp::{
            rpc_recovery::{self, RecoveryHost, StopRequest},
            rpc_store::{ReservationIntent, ReservationRelease, RunStore},
        };

        struct Host {
            confirm: bool,
            requests: Vec<StopRequest>,
        }
        impl RecoveryHost for Host {
            fn stop(&mut self, request: StopRequest) -> Option<Absence> {
                self.requests.push(request);
                self.confirm.then_some(Absence {
                    fence: request.fence,
                    reservation: request.reservation,
                    data: request.data,
                    process_absence: [51; 32],
                    data_closed: request.data.map(|_| [52; 32]),
                    reservation_release: [53; 32],
                })
            }

            fn reconcile_acquisition(
                &mut self,
                _: &ReservationIntent,
            ) -> Option<ReservationRelease> {
                None
            }
        }

        let f = Fixture::new();
        let plan = f.plan().unwrap();
        let root = private_root();
        let mut store = RunStore::open(root.path()).unwrap();
        let pending = store.prepare(&plan).unwrap();
        let mut journal = pending
            .admit(&f.receipts(&plan), f.active(), lifecycle_policy(), 100)
            .unwrap();
        assert_eq!(journal.poll(101).unwrap().intents.len(), 1);
        drop(journal);
        let mut host = Host {
            confirm: false,
            requests: Vec::new(),
        };
        let report = rpc_recovery::step(&mut store, ID, 0, &mut host).unwrap();
        assert!(!report.released);
        assert_eq!(report.stop_requests, 2);
        assert_eq!(report.confirmed_absences, 0);
        assert!(store.check_admission().is_err());
        host.confirm = true;
        host.requests.clear();
        let report = rpc_recovery::step(&mut store, ID, 0, &mut host).unwrap();
        assert!(report.released);
        assert_eq!(report.confirmed_absences, 2);
        assert!(store.check_admission().is_ok());
        host.requests.clear();
        let report = rpc_recovery::step(&mut store, ID, 0, &mut host).unwrap();
        assert!(report.released);
        assert!(host.requests.is_empty());
    }
}
