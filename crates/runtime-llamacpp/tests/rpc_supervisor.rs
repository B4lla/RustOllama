#![allow(clippy::unwrap_used)]
use ai_runtime_llamacpp::{
    distributed::{
        Backend, Cache, CacheReceipt, Cleanup, Counter, DeviceReceipt, LayerRange, Limits,
        LinkReceipt, Outcome, Phase as TrafficPhase, PhaseReceipt, Placement, RunReceipt, Snapshot,
        Workload,
    },
    rpc_supervisor::*,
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
        start_deadline: 100,
        run_deadline: 300,
        heartbeat_ttl: 50,
        placement_limits: Limits {
            devices: 8,
            ranges: 16,
            links: 2,
        },
        quality_policy: [5; 32],
    }
}
fn spec() -> Spec {
    let id = RunId {
        incarnation: 1,
        job: 9,
    };
    let d = |id, node, backend| DeviceReceipt {
        id,
        node,
        backend,
        runtime_revision: [2; 32],
        protocol_revision: [3; 32],
        build_evidence: [6; 32],
    };
    let expected = Placement {
        coordinator: 1,
        devices: vec![
            d(1, 1, Backend::Cuda),
            d(2, 2, Backend::Vulkan),
            d(3, 3, Backend::Cpu),
        ],
        ranges: vec![
            LayerRange {
                start: 0,
                end: 2,
                device: 1,
            },
            LayerRange {
                start: 2,
                end: 3,
                device: 2,
            },
            LayerRange {
                start: 3,
                end: 4,
                device: 3,
            },
        ],
        links: vec![
            LinkReceipt {
                id: 12,
                remote: 2,
                route_evidence: [12; 32],
            },
            LinkReceipt {
                id: 13,
                remote: 3,
                route_evidence: [13; 32],
            },
        ],
        evidence: [7; 32],
    };
    let participants = (1u64..=3)
        .map(|node| Participant {
            fence: Fence {
                run: id,
                node,
                peer_epoch: 1,
                generation: node,
            },
            reservation: [node as u8; 32],
            expires_at: 200,
            data: (node != 1).then_some(DataGrant {
                link: 10 + node,
                route_evidence: [(10 + node) as u8; 32],
                grant: [(20 + node) as u8; 32],
                isolation_review: [30; 32],
            }),
        })
        .collect();
    Spec {
        id,
        workload: work(),
        expected,
        participants,
        policy: policy(),
    }
}
fn participant(node: u64) -> Participant {
    spec().participants[(node - 1) as usize]
}
fn ready(node: u64) -> Ready {
    let p = participant(node);
    Ready {
        fence: p.fence,
        reservation: p.reservation,
        data: p.data,
        runtime_revision: [2; 32],
        protocol_revision: [3; 32],
        process_evidence: [31; 32],
        data_ready_evidence: p.data.map(|_| [32; 32]),
    }
}
fn absence(node: u64) -> Absence {
    let p = participant(node);
    Absence {
        fence: p.fence,
        reservation: p.reservation,
        data: p.data,
        process_absence: [33; 32],
        data_closed: p.data.map(|_| [34; 32]),
        reservation_release: [35; 32],
    }
}
fn new() -> Supervisor {
    Supervisor::new(spec(), 10).unwrap()
}
fn observed() -> Placement {
    let mut p = spec().expected;
    p.evidence = [40; 32];
    p
}
fn to_verifying() -> Supervisor {
    let mut s = new();
    s.poll(11).unwrap();
    s.ready(ready(2), 12).unwrap();
    s.ready(ready(3), 13).unwrap();
    s.poll(14).unwrap();
    s.ready(ready(1), 15).unwrap();
    s
}
fn running() -> Supervisor {
    let mut s = to_verifying();
    s.observe_placement(observed(), 16).unwrap();
    s
}
fn receipt() -> RunReceipt {
    let boundaries = (0..4)
        .map(|i| Snapshot {
            micros: 100 + i * 100,
            counters: vec![
                Counter {
                    link: 12,
                    epoch: 1,
                    sent: i * 100,
                    received: i * 50,
                },
                Counter {
                    link: 13,
                    epoch: 1,
                    sent: i * 50,
                    received: i * 10,
                },
            ],
        })
        .collect();
    RunReceipt {
        id: 9,
        workload: work(),
        placement: observed(),
        cache: CacheReceipt {
            condition: Cache::Cold,
            evidence: [41; 32],
            hit_bytes: None,
        },
        evidence: [42; 32],
        outcome: Outcome::Completed,
        cleanup: Cleanup::Unconfirmed,
        boundaries,
        phases: vec![
            PhaseReceipt {
                phase: TrafficPhase::Load,
                tokens: 0,
            },
            PhaseReceipt {
                phase: TrafficPhase::Prefill,
                tokens: 10,
            },
            PhaseReceipt {
                phase: TrafficPhase::Decode,
                tokens: 20,
            },
        ],
    }
}
fn quality() -> Quality {
    Quality {
        policy: [5; 32],
        evidence: [43; 32],
        accepted: true,
    }
}
#[test]
fn workers_first_once_then_coordinator() {
    let mut s = new();
    let a = s.poll(11).unwrap();
    assert_eq!(a.len(), 2);
    assert!(a.iter().all(|i| matches!(
        i,
        Intent::Start {
            role: Role::Worker,
            ..
        }
    )));
    assert!(s.poll(12).unwrap().is_empty());
    assert_eq!(s.ready(ready(1), 13), Err(Error::State));
    s.ready(ready(2), 14).unwrap();
    assert!(s.poll(15).unwrap().is_empty());
    s.ready(ready(3), 16).unwrap();
    assert_eq!(
        s.poll(17).unwrap(),
        vec![Intent::Start {
            participant: participant(1),
            role: Role::Coordinator
        }]
    );
    assert!(s.poll(18).unwrap().is_empty());
    s.ready(ready(1), 19).unwrap();
    assert_eq!(s.view().phase, Phase::VerifyingPlacement);
}
#[test]
fn spec_checks_route_reservation_and_identity() {
    let mut p = spec();
    p.participants[1].data = None;
    assert_eq!(p.validate(10), Err(Error::Binding));
    let mut p = spec();
    p.participants[1].reservation = p.participants[0].reservation;
    assert_eq!(p.validate(10), Err(Error::Duplicate));
    let mut p = spec();
    p.participants[2].data.as_mut().unwrap().route_evidence = [99; 32];
    assert_eq!(p.validate(10), Err(Error::Binding));
    let mut p = spec();
    p.participants[1].fence.run.job = 10;
    assert_eq!(p.validate(10), Err(Error::Binding));
}
#[test]
fn ready_requires_exact_runtime_and_data() {
    let mut s = new();
    s.poll(11).unwrap();
    let mut r = ready(2);
    r.data_ready_evidence = None;
    assert_eq!(s.ready(r, 12), Err(Error::Evidence));
    assert_eq!(s.view().end, Some(End::LaunchFailed));
    assert_eq!(s.poll(13).unwrap().len(), 3);
}
#[test]
fn readiness_fence_replay_rejected() {
    let mut s = new();
    s.poll(11).unwrap();
    let mut r = ready(2);
    r.fence.peer_epoch = 2;
    assert_eq!(s.ready(r, 12), Err(Error::Stale));
    s.ready(ready(2), 13).unwrap();
    assert_eq!(s.ready(ready(2), 14), Err(Error::State));
}
#[test]
fn actual_placement_required_and_no_silent_fallback() {
    let mut s = to_verifying();
    let mut p = observed();
    p.devices[1].backend = Backend::Cpu;
    assert_eq!(s.observe_placement(p, 16), Err(Error::Placement));
    assert_eq!(s.view().end, Some(End::PlacementMismatch));
    let mut s = to_verifying();
    assert_eq!(
        s.observe_placement(spec().expected, 16),
        Err(Error::Placement)
    );
}
#[test]
fn success_pending_all_cleanup() {
    let mut s = running();
    s.completed(&receipt(), quality(), 17).unwrap();
    assert_eq!(s.view().phase, Phase::Stopping);
    assert_eq!(s.view().end, Some(End::Completed));
    s.absent(absence(1), 18).unwrap();
    s.absent(absence(2), 19).unwrap();
    assert_eq!(s.view().phase, Phase::Stopping);
    assert_eq!(s.poll(20).unwrap().len(), 1);
    s.absent(absence(3), 21).unwrap();
    assert_eq!(s.view().phase, Phase::Terminal);
    assert!(s.poll(22).unwrap().is_empty());
}
#[test]
fn failed_quality_or_unbound_receipt_stops_all() {
    let mut s = running();
    let mut q = quality();
    q.accepted = false;
    assert_eq!(s.completed(&receipt(), q, 17), Err(Error::Evidence));
    assert_eq!(s.view().end, Some(End::Failed));
    let mut s = running();
    let mut r = receipt();
    r.cleanup = Cleanup::ConfirmedByHost;
    assert_eq!(s.completed(&r, quality(), 17), Err(Error::Evidence));
}
#[test]
fn cancel_before_launch_still_releases_reservations() {
    let mut s = new();
    s.cancel(11).unwrap();
    assert_eq!(s.poll(12).unwrap().len(), 3);
    for n in 1..=3 {
        s.absent(absence(n), 13 + n).unwrap();
    }
    assert_eq!(s.view().phase, Phase::Terminal);
    assert_eq!(s.view().end, Some(End::Cancelled));
}
#[test]
fn heartbeat_sequence_and_exact_ttl() {
    let mut s = running();
    let p = Pulse {
        fence: participant(2).fence,
        sequence: 1,
    };
    s.heartbeat(p, 20).unwrap();
    assert_eq!(s.heartbeat(p, 21), Err(Error::Sequence));
    assert_eq!(s.poll(62).unwrap().len(), 0);
    assert_eq!(s.poll(63).unwrap().len(), 3);
    assert_eq!(s.view().end, Some(End::HeartbeatLost));
}
#[test]
fn late_start_and_lease_expiry_cannot_revive() {
    let mut s = new();
    s.poll(11).unwrap();
    assert!(s.ready(ready(2), 100).is_err());
    assert_eq!(s.view().end, Some(End::Deadline));
    let mut spec = spec();
    spec.participants[1].expires_at = 30;
    let mut s = Supervisor::new(spec, 10).unwrap();
    s.poll(11).unwrap();
    let p = participant(2);
    let r = Renewal {
        fence: p.fence,
        reservation: p.reservation,
        data: p.data,
        new_expiry: 250,
        evidence: [44; 32],
    };
    assert_eq!(s.renew(r, 30), Err(Error::State));
    assert_eq!(s.view().end, Some(End::LeaseExpired));
}
#[test]
fn renewal_exact_scope_and_no_route_change() {
    let mut s = running();
    let p = participant(2);
    let r = Renewal {
        fence: p.fence,
        reservation: p.reservation,
        data: p.data,
        new_expiry: 250,
        evidence: [44; 32],
    };
    let mut bad = r;
    bad.data.as_mut().unwrap().grant = [99; 32];
    assert_eq!(s.renew(bad, 17), Err(Error::Binding));
    s.renew(r, 18).unwrap();
    assert_eq!(s.view().nodes[1].participant.expires_at, 250);
    assert_eq!(s.renew(r, 19), Err(Error::Expired));
}
#[test]
fn disconnect_no_restart_or_implicit_release() {
    let mut s = running();
    s.lost(participant(2).fence, 17).unwrap();
    assert_eq!(s.view().nodes[1].state, NodeState::Uncertain);
    assert_eq!(s.view().end, Some(End::Disconnected));
    assert!(
        s.poll(18)
            .unwrap()
            .iter()
            .all(|i| matches!(i, Intent::Stop { .. }))
    );
    s.absent(absence(1), 19).unwrap();
    s.absent(absence(3), 20).unwrap();
    assert_eq!(s.view().phase, Phase::Stopping);
    s.absent(absence(2), 21).unwrap();
    assert_eq!(s.view().phase, Phase::Terminal);
}
#[test]
fn revocation_and_exact_absence_receipt() {
    let mut s = running();
    s.revoked(participant(3).fence, 17).unwrap();
    assert_eq!(s.view().end, Some(End::Revoked));
    let mut a = absence(3);
    a.data_closed = None;
    assert_eq!(s.absent(a, 18), Err(Error::Evidence));
    let a = absence(3);
    s.absent(a, 19).unwrap();
    s.absent(a, 20).unwrap();
    let mut changed = a;
    changed.reservation_release = [99; 32];
    assert_eq!(s.absent(changed, 21), Err(Error::Evidence));
}
#[test]
fn recovery_never_reissues_start() {
    let mut s = new();
    s.poll(11).unwrap();
    let cp = s.checkpoint();
    let mut recovered = Supervisor::recover(cp, 12).unwrap();
    assert_eq!(recovered.view().end, Some(End::RecoveredUnknown));
    assert!(
        recovered
            .view()
            .nodes
            .iter()
            .all(|n| n.state == NodeState::Uncertain)
    );
    assert!(
        recovered
            .poll(13)
            .unwrap()
            .iter()
            .all(|i| matches!(i, Intent::Stop { .. }))
    );
}
#[test]
fn recovery_preserves_released_participant() {
    let mut s = running();
    s.cancel(17).unwrap();
    s.absent(absence(1), 18).unwrap();
    let mut r = Supervisor::recover(s.checkpoint(), 19).unwrap();
    assert_eq!(r.poll(20).unwrap().len(), 2);
    assert_eq!(r.view().nodes[0].state, NodeState::Absent);
    assert_eq!(r.poll(19), Err(Error::Clock));
}
#[test]
fn terminal_checkpoint_is_not_replayed() {
    let mut s = new();
    s.cancel(11).unwrap();
    for n in 1..=3 {
        s.absent(absence(n), 12 + n).unwrap();
    }
    let mut r = Supervisor::recover(s.checkpoint(), 20).unwrap();
    assert_eq!(r.view().end, Some(End::Cancelled));
    assert!(r.poll(21).unwrap().is_empty());
}

#[cfg(all(unix, feature = "rpc-journal"))]
mod durable_host {
    use super::*;
    use ai_runtime_llamacpp::rpc_journal::{
        DispatchUnconfirmed, Error as JournalError, Event, Journal,
    };
    use std::{fs, os::unix::fs::PermissionsExt};

    fn private() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        dir
    }

    #[test]
    fn workers_then_coordinator_then_placement_then_result_and_cleanup() {
        let dir = private();
        let mut j = Journal::begin(dir.path(), spec(), 10).unwrap();
        let w = j.drive(11, |_| Ok(())).unwrap();
        assert_eq!(w.observations.len(), 2);
        assert!(w.observations.iter().all(|o| matches!(
            o.intent,
            Intent::Start {
                role: Role::Worker,
                ..
            }
        )));
        assert!(j.poll(12).unwrap().intents.is_empty());
        j.event(Event::Ready(ready(2)), 13).unwrap();
        assert!(j.poll(14).unwrap().intents.is_empty());
        j.event(Event::Ready(ready(3)), 15).unwrap();
        let c = j.drive(16, |_| Ok(())).unwrap();
        assert_eq!(c.observations.len(), 1);
        assert!(matches!(
            c.observations[0].intent,
            Intent::Start {
                role: Role::Coordinator,
                ..
            }
        ));
        j.event(Event::Ready(ready(1)), 17).unwrap();
        assert_eq!(j.view().unwrap().phase, Phase::VerifyingPlacement);
        j.event(Event::Placement(observed()), 18).unwrap();
        assert_eq!(j.view().unwrap().phase, Phase::Running);
        j.event(
            Event::Finished {
                receipt: &receipt(),
                quality: quality(),
            },
            19,
        )
        .unwrap();
        assert_eq!(j.drive(20, |_| Ok(())).unwrap().observations.len(), 3);
        j.event(Event::Absent(absence(2)), 21).unwrap();
        j.event(Event::Absent(absence(1)), 22).unwrap();
        assert_eq!(j.view().unwrap().phase, Phase::Stopping);
        j.event(Event::Absent(absence(3)), 23).unwrap();
        assert_eq!(j.view().unwrap().phase, Phase::Terminal);
        drop(j);
        let mut j = Journal::recover(dir.path(), 1).unwrap();
        assert_eq!(j.view().unwrap().end, Some(End::Completed));
        assert!(j.poll(24).unwrap().intents.is_empty());
    }

    #[test]
    fn journal_tick_persists_expiry_without_dispatching_start() {
        let dir = private();
        let mut j = Journal::begin(dir.path(), spec(), 10).unwrap();
        j.tick(11).unwrap();
        assert_eq!(j.view().unwrap().phase, Phase::Preparing);
        assert!(j.view().unwrap().nodes.iter().all(|n| n.state == NodeState::Reserved));
        assert_eq!(j.poll(12).unwrap().intents.len(), 2);
        j.tick(62).unwrap();
        let view = j.view().unwrap();
        assert_eq!(view.phase, Phase::Stopping);
        assert_eq!(view.end, Some(End::HeartbeatLost));
        drop(j);
        let (_, saved) = ai_runtime_llamacpp::rpc_journal::inspect(dir.path()).unwrap();
        assert_eq!(saved.phase, Phase::Stopping);
        assert_eq!(saved.end, Some(End::HeartbeatLost));
        let mut j = Journal::recover(dir.path(), 62).unwrap();
        assert!(j.poll(63).unwrap().intents.iter().all(|i| matches!(i, Intent::Stop { .. })));
    }

    #[test]
    fn launch_uncertainty_stops_every_node_and_skips_unsent_workers() {
        let dir = private();
        let mut j = Journal::begin(dir.path(), spec(), 10).unwrap();
        let stopped = j
            .drive(11, |i| match i {
                Intent::Start { .. } => Err(DispatchUnconfirmed),
                Intent::Stop { fence, .. } if fence.node == 2 => Err(DispatchUnconfirmed),
                Intent::Stop { .. } => Ok(()),
            })
            .unwrap();
        assert_eq!(stopped.observations.len(), 4);
        assert!(matches!(
            stopped.observations[0].intent,
            Intent::Start {
                role: Role::Worker,
                ..
            }
        ));
        assert!(
            stopped.observations[1..]
                .iter()
                .all(|x| matches!(x.intent, Intent::Stop { .. }))
        );
        assert_eq!(stopped.view.end, Some(End::LaunchFailed));
        assert_eq!(j.poll(12).unwrap().intents.len(), 3);
    }

    #[test]
    fn reboot_after_emitting_launch_issues_only_stop_and_accepts_exact_absence() {
        let dir = private();
        let mut j = Journal::begin(dir.path(), spec(), 10).unwrap();
        let sent = j.poll(11).unwrap();
        assert_eq!(sent.intents.len(), 2);
        drop(j);
        let mut j = Journal::recover(dir.path(), 1).unwrap();
        assert_eq!(j.view().unwrap().end, Some(End::RecoveredUnknown));
        assert_eq!(j.view().unwrap().now, 11);
        let after = j.poll(12).unwrap();
        assert!(after.revision > sent.revision);
        assert_eq!(after.intents.len(), 3);
        assert!(
            after
                .intents
                .iter()
                .all(|i| matches!(i, Intent::Stop { .. }))
        );
        assert!(matches!(
            j.event(Event::Ready(ready(2)), 13),
            Err(JournalError::Supervisor(Error::State))
        ));
        let mut bad = absence(2);
        bad.reservation = [99; 32];
        assert!(matches!(
            j.event(Event::Absent(bad), 14),
            Err(JournalError::Supervisor(Error::Evidence))
        ));
        j.event(Event::Absent(absence(2)), 15).unwrap();
        drop(j);
        let mut j = Journal::recover(dir.path(), 1).unwrap();
        let stops = j.poll(16).unwrap();
        assert_eq!(stops.intents.len(), 2);
        assert!(
            stops
                .intents
                .iter()
                .all(|i| matches!(i, Intent::Stop { fence, .. } if fence.node != 2))
        );
    }

    #[test]
    fn journal_lock_is_exclusive_and_begin_cannot_overwrite() {
        let dir = private();
        let j = Journal::begin(dir.path(), spec(), 10).unwrap();
        assert!(matches!(
            Journal::recover(dir.path(), 11),
            Err(JournalError::Busy)
        ));
        assert!(matches!(
            Journal::begin(dir.path(), spec(), 10),
            Err(JournalError::Busy)
        ));
        drop(j);
        assert!(matches!(
            Journal::begin(dir.path(), spec(), 10),
            Err(JournalError::Exists)
        ));
        assert!(Journal::recover(dir.path(), 11).is_ok());
    }

    #[test]
    fn offline_inspector_does_not_take_over_or_modify_the_record() {
        use std::process::Command;
        let dir = private();
        let mut j = Journal::begin(dir.path(), spec(), 10).unwrap();
        j.poll(11).unwrap();
        let exe = env!("CARGO_BIN_EXE_rpc-journal-inspect");
        let active = Command::new(exe).arg(dir.path()).output().unwrap();
        assert!(!active.status.success());
        drop(j);
        let state = dir.path().join("rpc-journal.json");
        let before = fs::read(&state).unwrap();
        let output = Command::new(exe).arg(dir.path()).output().unwrap();
        assert!(output.status.success());
        let shown = String::from_utf8(output.stdout).unwrap();
        assert!(shown.contains("revision=2 run_incarnation=1 job=9 phase=StartingWorkers"));
        assert!(shown.contains("node=2 peer_epoch=1 generation=2 state=Starting"));
        assert_eq!(fs::read(&state).unwrap(), before);
    }

    #[test]
    fn write_failure_never_calls_host_and_quarantines_handle() {
        let dir = private();
        let mut j = Journal::begin(dir.path(), spec(), 10).unwrap();
        let state = dir.path().join("rpc-journal.json");
        fs::rename(&state, dir.path().join("previous.json")).unwrap();
        fs::create_dir(&state).unwrap();
        let mut host_calls = 0;
        assert!(matches!(
            j.drive(11, |_| {
                host_calls += 1;
                Ok(())
            }),
            Err(JournalError::UnsafeDirectory)
        ));
        assert_eq!(host_calls, 0);
        assert!(matches!(j.poll(12), Err(JournalError::Quarantined)));
        assert!(matches!(j.view(), Err(JournalError::Quarantined)));
    }

    #[test]
    fn corrupt_oversized_and_unknown_version_never_resume() {
        let dir = private();
        let j = Journal::begin(dir.path(), spec(), 10).unwrap();
        drop(j);
        let state = dir.path().join("rpc-journal.json");
        let bytes = fs::read(&state).unwrap();
        let mut data: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        data["payload"] = serde_json::json!("substituted");
        fs::write(&state, serde_json::to_vec(&data).unwrap()).unwrap();
        assert!(matches!(
            Journal::recover(dir.path(), 11),
            Err(JournalError::Corrupt)
        ));
        data["version"] = serde_json::json!(42);
        fs::write(&state, serde_json::to_vec(&data).unwrap()).unwrap();
        assert!(matches!(
            Journal::recover(dir.path(), 11),
            Err(JournalError::Version)
        ));
        fs::write(&state, vec![b' '; 262_145]).unwrap();
        assert!(matches!(
            Journal::recover(dir.path(), 11),
            Err(JournalError::Limit)
        ));
    }

    #[test]
    fn non_private_or_symlink_directory_and_missing_record_are_rejected() {
        let dir = private();
        assert!(matches!(
            Journal::recover(dir.path(), 11),
            Err(JournalError::Missing)
        ));
        let alias_dir = private();
        let alias = alias_dir.path().join("alias");
        std::os::unix::fs::symlink(dir.path(), &alias).unwrap();
        assert!(matches!(
            Journal::begin(&alias, spec(), 10),
            Err(JournalError::UnsafeDirectory)
        ));
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(
            Journal::begin(dir.path(), spec(), 10),
            Err(JournalError::UnsafeDirectory)
        ));
    }

    #[test]
    fn execution_window_follows_exact_pulse_and_stops_after_cancel() {
        let dir = private();
        let mut j = Journal::begin(dir.path(), spec(), 10).unwrap();
        let p = participant(2);
        assert!(j.execution_heartbeat_window(p).is_err());
        j.poll(11).unwrap();
        assert_eq!(j.execution_heartbeat_window(p).unwrap(), (36, 61));
        j.event(Event::Ready(ready(2)), 12).unwrap();
        assert_eq!(j.execution_heartbeat_window(p).unwrap(), (37, 62));
        let changed = Participant { reservation: [91;32], ..p };
        assert!(j.execution_heartbeat_window(changed).is_err());
        j.event(Event::Heartbeat(Pulse { fence: p.fence, sequence: 1 }), 30).unwrap();
        assert_eq!(j.execution_heartbeat_window(p).unwrap(), (55, 80));
        j.event(Event::Cancel, 31).unwrap();
        assert!(j.execution_heartbeat_window(p).is_err());
        drop(j);
        let j = Journal::recover(dir.path(), 32).unwrap();
        assert!(j.execution_heartbeat_window(p).is_err());
    }

    #[test]
    fn rejected_placement_moves_to_durable_cleanup_and_never_resumes_generation() {
        let dir = private();
        let mut j = Journal::begin(dir.path(), spec(), 10).unwrap();
        j.poll(11).unwrap();
        j.event(Event::Ready(ready(2)), 12).unwrap();
        j.event(Event::Ready(ready(3)), 13).unwrap();
        j.poll(14).unwrap();
        j.event(Event::Ready(ready(1)), 15).unwrap();
        assert!(matches!(
            j.event(Event::Placement(spec().expected), 16),
            Err(JournalError::Supervisor(Error::Placement))
        ));
        assert_eq!(j.view().unwrap().end, Some(End::PlacementMismatch));
        drop(j);
        let mut j = Journal::recover(dir.path(), 17).unwrap();
        assert_eq!(j.view().unwrap().phase, Phase::Stopping);
        assert!(
            j.poll(18)
                .unwrap()
                .intents
                .iter()
                .all(|i| matches!(i, Intent::Stop { .. }))
        );
    }
}
