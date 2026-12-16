#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_runtime::{BackendRequest, resident::*};

const EPOCH: Digest = [1; 32];
const GPU: Digest = [2; 32];
const GPU2: Digest = [3; 32];
fn policy() -> Policy {
    Policy {
        max_runners: 4,
        max_queue: 8,
        budget_max_age_ms: 100,
        health_max_age_ms: 100,
        age_after_ms: 10,
        stop_timeout_ms: 5,
    }
}
fn key(model: u8, gpu: Option<Digest>) -> Key {
    Key {
        isolation_scope: [10; 32],
        model: [model; 32],
        runtime: [11; 32],
        configuration: [12; 32],
        backend: if gpu.is_some() {
            BackendRequest::Cuda
        } else {
            BackendRequest::Cpu
        },
        device: gpu,
    }
}
fn req(model: u8, gpu: Option<Digest>, ram: u64, vram: u64, priority: Priority) -> Request {
    Request {
        key: key(model, gpu),
        memory: Memory { ram, vram },
        reservation_evidence: [8; 32],
        priority,
        queue_deadline_ms: 100,
        startup_timeout_ms: 15,
        lease_ms: 20,
        keep_alive_ms: 30,
    }
}
fn budget(now: u64, ram: u64, vram: u64) -> Budget {
    Budget {
        evidence: [u8::try_from(now + 20).unwrap(); 32],
        observed_ms: now,
        ram,
        dedicated_vram: [(GPU, vram), (GPU2, vram)].into_iter().collect(),
    }
}
fn pool(ram: u64, vram: u64) -> Pool {
    let mut p = Pool::new(EPOCH, policy(), 0).unwrap();
    p.update_budget(0, budget(0, ram, vram)).unwrap();
    p
}
fn start(p: &mut Pool, now: u64) -> Start {
    match p.dispatch(now).unwrap() {
        Dispatch::Start(s) => *s,
        other => panic!("expected start, got {other:?}"),
    }
}
fn health(s: Start, seq: u64) -> Health {
    Health {
        runner: s.runner,
        effective_key: s.key,
        measured: s.reservation,
        sequence: seq,
        evidence: [u8::try_from(seq + 40).unwrap(); 32],
    }
}
fn ready(p: &mut Pool, s: Start, now: u64) -> Lease {
    match p.report_ready(now, s, health(s, 1)).unwrap() {
        Ready::Granted(l) => l,
        other => panic!("expected lease, got {other:?}"),
    }
}
fn load(p: &mut Pool, now: u64, request: Request) -> (Start, Lease) {
    p.enqueue(now, request).unwrap();
    let s = start(p, now);
    let l = ready(p, s, now);
    (s, l)
}
fn finish(p: &mut Pool, now: u64, s: Start, l: Lease, seq: u64) {
    p.finish(now, l, Finish::Completed, Some(health(s, seq)))
        .unwrap();
}
fn exit(p: &mut Pool, now: u64, runner: RunnerId) {
    p.report_exit(
        now,
        Exit {
            runner,
            resources_released: true,
            evidence: [99; 32],
        },
    )
    .unwrap();
}
#[test]
fn vulkan_is_not_admitted_to_cpu_cuda_resident_pool() {
    let mut p = pool(100, 100);
    for (device, vram) in [(None, 0), (Some(GPU), 60)] {
        let mut r = req(20, device, 30, vram, Priority::Interactive);
        r.key.backend = BackendRequest::Vulkan;
        assert_eq!(p.enqueue(1, r), Err(Error::Invalid));
    }
    assert_eq!(p.dispatch(1), Ok(Dispatch::Idle));
    assert_eq!(p.reserved().unwrap().ram, 0);
}

#[test]
fn exact_warm_reuse_does_not_double_reserve() {
    let mut p = pool(100, 100);
    let r = req(20, Some(GPU), 30, 70, Priority::Interactive);
    let (s, l) = load(&mut p, 1, r);
    finish(&mut p, 2, s, l, 2);
    let id = p.enqueue(3, r).unwrap();
    let Dispatch::Lease(warm) = p.dispatch(3).unwrap() else {
        panic!("expected warm lease")
    };
    assert_eq!(warm.runner, s.runner);
    assert_eq!(warm.request_id, id);
    assert_ne!(warm.request_id, l.request_id);
    assert_eq!(p.reserved().unwrap().ram, 30);
    assert_eq!(p.reserved().unwrap().dedicated_vram[&GPU], 70);
    assert_eq!(
        p.finish(4, l, Finish::Completed, Some(health(s, 3))),
        Err(Error::Stale)
    );
}
#[test]
fn scope_config_and_backend_are_not_implicitly_reused() {
    let mut p = pool(100, 100);
    let r = req(20, None, 20, 0, Priority::Interactive);
    let (s, l) = load(&mut p, 1, r);
    finish(&mut p, 2, s, l, 2);
    let mut other = r;
    other.key.isolation_scope = [13; 32];
    let (s2, l2) = load(&mut p, 3, other);
    finish(&mut p, 4, s2, l2, 2);
    assert_ne!(s.runner, s2.runner);
    other.key.configuration = [14; 32];
    let (s3, l3) = load(&mut p, 5, other);
    finish(&mut p, 6, s3, l3, 2);
    assert_ne!(s2.runner, s3.runner);
    assert_eq!(p.reserved().unwrap().ram, 60);
}
#[test]
fn reservations_cover_starting_busy_stopping_and_quarantine() {
    let mut p = pool(100, 100);
    let r = req(20, Some(GPU), 60, 80, Priority::Interactive);
    p.enqueue(1, r).unwrap();
    let s = start(&mut p, 1);
    assert_eq!(p.reserved().unwrap().ram, 60);
    p.advance(16).unwrap();
    assert_eq!(p.views()[0].uncertain, Some(Uncertain::StartupExpired));
    assert_eq!(p.reserved().unwrap().ram, 60);
    let stop = p.stop_idle_or_uncertain(17, s.runner).unwrap();
    assert_eq!(p.views()[0].phase, Phase::Stopping);
    assert_eq!(p.reserved().unwrap().dedicated_vram[&GPU], 80);
    p.advance(stop.deadline_ms).unwrap();
    assert_eq!(p.views()[0].uncertain, Some(Uncertain::StopExpired));
    assert_eq!(
        p.report_exit(
            23,
            Exit {
                runner: s.runner,
                resources_released: false,
                evidence: [99; 32]
            }
        ),
        Err(Error::Evidence)
    );
    assert_eq!(p.reserved().unwrap().ram, 60);
    exit(&mut p, 24, s.runner);
    assert_eq!(p.reserved().unwrap().ram, 0);
    assert_eq!(p.dispatch(24), Ok(Dispatch::Idle));
}
#[test]
fn dedicated_gpu_pressure_evicts_only_relevant_idle_runner() {
    let mut p = pool(100, 100);
    let (cpu, l) = load(&mut p, 1, req(20, None, 10, 0, Priority::Interactive));
    finish(&mut p, 2, cpu, l, 2);
    let (gpu, l) = load(&mut p, 3, req(21, Some(GPU), 20, 80, Priority::Interactive));
    finish(&mut p, 4, gpu, l, 2);
    let (gpu2, l) = load(
        &mut p,
        5,
        req(22, Some(GPU2), 20, 80, Priority::Interactive),
    );
    finish(&mut p, 6, gpu2, l, 2);
    p.enqueue(7, req(23, Some(GPU), 20, 50, Priority::Interactive))
        .unwrap();
    let Dispatch::Stop(stop) = p.dispatch(7).unwrap() else {
        panic!("expected eviction")
    };
    assert_eq!(stop.runner, gpu.runner);
    assert!(matches!(
        p.dispatch(8),
        Ok(Dispatch::Blocked {
            reason: Blocked::AwaitingExit,
            ..
        })
    ));
    assert_eq!(p.reserved().unwrap().ram, 50);
    exit(&mut p, 9, stop.runner);
    let new = start(&mut p, 9);
    assert_eq!(new.key.model, [23; 32]);
    assert_eq!(p.reserved().unwrap().dedicated_vram[&GPU2], 80);
}
#[test]
fn active_lease_cannot_be_evicted_and_same_key_is_serial() {
    let mut p = pool(100, 100);
    let r = req(20, None, 80, 0, Priority::Interactive);
    let (s, l) = load(&mut p, 1, r);
    p.enqueue(2, r).unwrap();
    assert!(matches!(
        p.dispatch(2),
        Ok(Dispatch::Blocked {
            reason: Blocked::SameKeyBusy,
            ..
        })
    ));
    assert_eq!(p.stop_idle_or_uncertain(2, s.runner), Err(Error::State));
    finish(&mut p, 3, s, l, 2);
    assert!(matches!(p.dispatch(3), Ok(Dispatch::Lease(_))));
}
#[test]
fn expired_lease_does_not_make_runner_reusable() {
    let mut p = pool(100, 100);
    let r = req(20, None, 50, 0, Priority::Interactive);
    let (s, l) = load(&mut p, 1, r);
    p.enqueue(2, r).unwrap();
    p.advance(l.deadline_ms).unwrap();
    assert_eq!(p.views()[0].uncertain, Some(Uncertain::LeaseExpired));
    assert_eq!(
        p.finish(22, l, Finish::Completed, Some(health(s, 2))),
        Err(Error::State)
    );
    assert!(matches!(
        p.dispatch(22),
        Ok(Dispatch::Blocked {
            reason: Blocked::AwaitingExit,
            ..
        })
    ));
    assert_eq!(p.reserved().unwrap().ram, 50);
}
#[test]
fn mismatch_in_effective_backend_or_memory_quarantines() {
    for case in 0..2 {
        let mut p = pool(100, 100);
        p.enqueue(1, req(20, Some(GPU), 40, 60, Priority::Interactive))
            .unwrap();
        let s = start(&mut p, 1);
        let mut h = health(s, 1);
        if case == 0 {
            h.effective_key = key(20, None);
        } else {
            h.measured.vram = 61;
        }
        assert_eq!(p.report_ready(2, s, h), Err(Error::Evidence));
        assert_eq!(p.views()[0].uncertain, Some(Uncertain::ObservationMismatch));
        assert_eq!(p.reserved().unwrap().dedicated_vram[&GPU], 60);
        assert_eq!(p.report_ready(3, s, health(s, 2)), Err(Error::State));
    }
}
#[test]
fn priority_aging_and_fifo_prevent_small_request_bypass() {
    let mut p = pool(100, 100);
    let bg = p
        .enqueue(1, req(20, None, 10, 0, Priority::Background))
        .unwrap();
    let interactive = p
        .enqueue(2, req(21, None, 10, 0, Priority::Interactive))
        .unwrap();
    assert_eq!(start(&mut p, 2).request_id, interactive);
    p.enqueue(10, req(22, None, 10, 0, Priority::Interactive))
        .unwrap();
    assert_eq!(start(&mut p, 11).request_id, bg);
    let mut p = pool(100, 100);
    let (s, _) = load(&mut p, 1, req(20, None, 70, 0, Priority::Interactive));
    let large = p
        .enqueue(2, req(21, None, 60, 0, Priority::Interactive))
        .unwrap();
    p.enqueue(3, req(22, None, 10, 0, Priority::Interactive))
        .unwrap();
    assert_eq!(
        p.dispatch(3),
        Ok(Dispatch::Blocked {
            request_id: large,
            reason: Blocked::Capacity
        })
    );
    assert_eq!(p.views().len(), 1);
    assert_eq!(p.views()[0].runner, s.runner);
}
#[test]
fn impossible_request_never_evicts_unrelated_warm_runner() {
    let mut p = pool(100, 100);
    let (s, l) = load(&mut p, 1, req(20, None, 10, 0, Priority::Interactive));
    finish(&mut p, 2, s, l, 2);
    let id = p
        .enqueue(3, req(21, Some(GPU), 30, 101, Priority::Interactive))
        .unwrap();
    assert_eq!(
        p.dispatch(3),
        Ok(Dispatch::Blocked {
            request_id: id,
            reason: Blocked::Capacity
        })
    );
    assert_eq!(p.views()[0].phase, Phase::Idle);
}
#[test]
fn idle_lru_and_keepalive_require_physical_release() {
    let mut p = pool(100, 100);
    let (a, l) = load(&mut p, 1, req(20, None, 40, 0, Priority::Interactive));
    finish(&mut p, 2, a, l, 2);
    let (b, l) = load(&mut p, 3, req(21, None, 40, 0, Priority::Interactive));
    finish(&mut p, 4, b, l, 2);
    assert_eq!(p.dispatch(31), Ok(Dispatch::Idle));
    let Dispatch::Stop(stop) = p.dispatch(32).unwrap() else {
        panic!("expected idle expiry")
    };
    assert_eq!(stop.runner, a.runner);
    assert_eq!(p.reserved().unwrap().ram, 80);
    exit(&mut p, 33, a.runner);
    p.enqueue(33, req(22, None, 80, 0, Priority::Interactive))
        .unwrap();
    let Dispatch::Stop(stop) = p.dispatch(33).unwrap() else {
        panic!("expected lru")
    };
    assert_eq!(stop.runner, b.runner);
}
#[test]
fn stale_budget_and_shrinking_budget_block_admission() {
    let mut p = Pool::new(EPOCH, policy(), 0).unwrap();
    let id = p
        .enqueue(1, req(20, None, 20, 0, Priority::Interactive))
        .unwrap();
    assert_eq!(
        p.dispatch(1),
        Ok(Dispatch::Blocked {
            request_id: id,
            reason: Blocked::BudgetStale
        })
    );
    p.update_budget(1, budget(1, 100, 100)).unwrap();
    assert_eq!(p.update_budget(2, budget(1, 200, 200)), Err(Error::Stale));
    let s = start(&mut p, 2);
    p.update_budget(3, budget(3, 10, 100)).unwrap();
    assert_eq!(p.report_ready(3, s, health(s, 1)), Ok(Ready::BudgetChanged));
    assert_eq!(p.views()[0].phase, Phase::Idle);
    assert_eq!(p.reserved().unwrap().ram, 20);
}
#[test]
fn cancellation_fences_old_request_and_requires_exit_confirmation() {
    let mut p = pool(100, 100);
    let (s, l) = load(&mut p, 1, req(20, None, 30, 0, Priority::Interactive));
    assert_eq!(
        p.cancel_active(2, s.runner, l.request_id + 1),
        Err(Error::Stale)
    );
    let stop = p.cancel_active(2, s.runner, l.request_id).unwrap();
    assert_eq!(stop.runner, s.runner);
    assert_eq!(
        p.finish(3, l, Finish::Completed, Some(health(s, 2))),
        Err(Error::State)
    );
    assert_eq!(p.reserved().unwrap().ram, 30);
    exit(&mut p, 4, s.runner);
    assert_eq!(
        p.report_exit(
            4,
            Exit {
                runner: s.runner,
                resources_released: true,
                evidence: [99; 32]
            }
        ),
        Err(Error::Stale)
    );
    let (new, _) = load(&mut p, 5, req(20, None, 30, 0, Priority::Interactive));
    assert_ne!(new.runner, s.runner);
}
#[test]
fn health_replay_and_clock_rollback_do_not_extend_freshness() {
    let mut p = Pool::new(
        EPOCH,
        Policy {
            health_max_age_ms: 5,
            ..policy()
        },
        0,
    )
    .unwrap();
    p.update_budget(0, budget(0, 100, 100)).unwrap();
    let (s, l) = load(&mut p, 1, req(20, None, 30, 0, Priority::Interactive));
    p.report_health(2, health(s, 2)).unwrap();
    assert_eq!(p.report_health(3, health(s, 1)), Err(Error::Stale));
    assert_eq!(p.advance(2), Err(Error::Clock));
    p.advance(8).unwrap();
    assert_eq!(p.views()[0].uncertain, Some(Uncertain::HealthExpired));
    assert_eq!(
        p.finish(8, l, Finish::Completed, Some(health(s, 3))),
        Err(Error::State)
    );
}
#[test]
fn queue_expiry_and_cancel_do_not_allocate_resources() {
    let mut p = pool(100, 100);
    let mut r = req(20, None, 20, 0, Priority::Background);
    r.queue_deadline_ms = 4;
    let a = p.enqueue(1, r).unwrap();
    let b = p.enqueue(2, r).unwrap();
    p.cancel_queued(2, b).unwrap();
    assert_eq!(p.dispatch(4), Ok(Dispatch::Expired { request_id: a }));
    assert_eq!(p.dispatch(4), Ok(Dispatch::Idle));
    assert_eq!(p.reserved().unwrap().ram, 0);
}
#[test]
fn foreign_epoch_and_invalid_keys_are_rejected() {
    let mut p = pool(100, 100);
    let mut r = req(20, Some(GPU), 20, 20, Priority::Interactive);
    r.key.device = None;
    assert_eq!(p.enqueue(1, r), Err(Error::Invalid));
    let (s, _) = load(&mut p, 2, req(20, None, 20, 0, Priority::Interactive));
    let mut foreign = s.runner;
    foreign.epoch = [9; 32];
    assert_eq!(
        p.report_exit(
            3,
            Exit {
                runner: foreign,
                resources_released: true,
                evidence: [99; 32]
            }
        ),
        Err(Error::Stale)
    );
    assert_eq!(p.reserved().unwrap().ram, 20);
}
#[test]
fn ambiguous_finish_never_requeues_or_releases() {
    let mut p = pool(100, 100);
    let (s, l) = load(&mut p, 1, req(20, None, 30, 0, Priority::Interactive));
    p.finish(2, l, Finish::Ambiguous, None).unwrap();
    assert_eq!(p.views()[0].uncertain, Some(Uncertain::RuntimeFailure));
    assert_eq!(p.queued(), 0);
    assert_eq!(p.dispatch(2), Ok(Dispatch::Idle));
    assert_eq!(p.reserved().unwrap().ram, 30);
    exit(&mut p, 3, s.runner);
    assert_eq!(p.dispatch(3), Ok(Dispatch::Idle));
}

#[test]
fn quarantine_blocks_other_models_even_after_stop_intent_until_release() {
    let mut p = pool(100, 100);
    let r = req(20, None, 10, 0, Priority::Interactive);
    let (a, l) = load(&mut p, 1, r);
    finish(&mut p, 2, a, l, 2);
    let (b, l) = load(&mut p, 3, req(21, Some(GPU), 10, 10, Priority::Interactive));
    p.finish(4, l, Finish::Ambiguous, None).unwrap();
    let id = p.enqueue(5, r).unwrap();
    assert_eq!(
        p.dispatch(5),
        Ok(Dispatch::Blocked {
            request_id: id,
            reason: Blocked::AwaitingExit
        })
    );
    p.stop_idle_or_uncertain(6, b.runner).unwrap();
    assert!(
        p.views()
            .iter()
            .any(|v| v.runner == b.runner && v.uncertain_resources)
    );
    assert_eq!(
        p.dispatch(6),
        Ok(Dispatch::Blocked {
            request_id: id,
            reason: Blocked::AwaitingExit
        })
    );
    exit(&mut p, 7, b.runner);
    let Dispatch::Lease(warm) = p.dispatch(7).unwrap() else {
        panic!("expected warm reuse")
    };
    assert_eq!(warm.runner, a.runner);
}
#[test]
fn already_starting_other_runner_does_not_grant_during_quarantine() {
    let mut p = pool(100, 100);
    let (a, l) = load(&mut p, 1, req(20, None, 10, 0, Priority::Interactive));
    p.enqueue(2, req(21, None, 10, 0, Priority::Interactive))
        .unwrap();
    let b = start(&mut p, 2);
    p.finish(3, l, Finish::Ambiguous, None).unwrap();
    assert_eq!(p.report_ready(4, b, health(b, 1)), Ok(Ready::BudgetChanged));
    assert_eq!(p.reserved().unwrap().ram, 20);
    assert_eq!(p.views()[1].phase, Phase::Idle);
    exit(&mut p, 5, a.runner);
}
#[test]
fn start_preserves_exact_reservation_evidence() {
    let mut p = pool(100, 100);
    let r = req(20, None, 10, 0, Priority::Interactive);
    p.enqueue(1, r).unwrap();
    let s = start(&mut p, 1);
    assert_eq!(s.reservation_evidence, r.reservation_evidence);
    let mut changed = s;
    changed.reservation_evidence = [9; 32];
    assert_eq!(p.report_ready(2, changed, health(s, 1)), Err(Error::Stale));
    assert_eq!(p.views()[0].reservation_evidence, r.reservation_evidence);
    ready(&mut p, s, 2);
}
