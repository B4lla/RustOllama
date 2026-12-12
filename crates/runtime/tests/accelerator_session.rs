#![allow(clippy::unwrap_used)]
use ai_runtime::{
    accelerator::{
        Backend, CacheState, Device, Format, Key, Observation, Outcome, Quality, Receipt,
        SharedBudget, Support, Task,
    },
    accelerator_session::*,
};
fn key(device: Device) -> Key {
    Key {
        node: 1,
        device_id: [if device == Device::IntelNpu { 1 } else { 2 }; 32],
        device,
        backend: Backend::OpenVinoGenAi,
        format: Format::OpenVinoIr,
        model: [3; 32],
        runtime: [4; 32],
        driver: [5; 32],
        configuration: [6; 32],
        task: Task::Embedding,
    }
}
fn target(device: Device) -> Target {
    Target {
        observation: Observation {
            key: key(device),
            detected: true,
            support: Support::Verified,
            observed_at: 10,
            evidence: [7; 32],
        },
        measured_peak: 50,
        peak_evidence: [8; 32],
    }
}
fn memory() -> MemoryObservation {
    MemoryObservation {
        node: 1,
        pool: [9; 32],
        evidence: [10; 32],
        observed_at: 10,
        budget: SharedBudget {
            budget_bytes: 100,
            reserve_bytes: 10,
            margin_bytes: 10,
            active: false,
        },
    }
}
fn request() -> Request {
    Request {
        job: 1,
        workload: [11; 32],
        policy: [12; 32],
        deadline: 100,
        attempt_timeout: 20,
        max_age: 100,
        primary: target(Device::IntelNpu),
        fallback: Some(key(Device::Cpu)),
    }
}
fn session() -> Session {
    Session::new(1, request(), 10).unwrap()
}
fn receipt(k: Key, outcome: Outcome, cleanup: bool, at: u64) -> Receipt {
    Receipt {
        requested: k,
        effective: Some(k),
        workload: [11; 32],
        quality: Some(Quality {
            policy: [12; 32],
            evidence: [13; 32],
            accepted: true,
        }),
        outcome,
        cleanup_confirmed: cleanup,
        observed_at: at,
        elapsed_ns: 100,
        cache: CacheState::Cold,
        shared_peak_bytes: Some(50),
    }
}
#[test]
fn exact_npu_completion() {
    let mut s = session();
    let l = s.start(memory(), 10).unwrap();
    s.started(l.fence, l.key, 11).unwrap();
    s.report(l.fence, receipt(l.key, Outcome::Completed, true, 12), 12)
        .unwrap();
    assert_eq!(s.terminal(), Some(Terminal::Completed));
}
#[test]
fn hidden_cpu_fallback_rejected() {
    let mut s = session();
    let l = s.start(memory(), 10).unwrap();
    assert_eq!(
        s.started(l.fence, key(Device::Cpu), 11),
        Err(Error::Evidence)
    );
    assert_eq!(s.tick(11).unwrap(), Action::Stop(l.fence));
}
#[test]
fn timeout_fallback_once_same_pool() {
    let mut s = session();
    let l = s.start(memory(), 10).unwrap();
    assert_eq!(s.tick(30).unwrap(), Action::Stop(l.fence));
    s.report(l.fence, receipt(l.key, Outcome::Timeout, true, 31), 31)
        .unwrap();
    assert_eq!(s.state(), State::AwaitingFallback);
    let mut m = memory();
    m.observed_at = 32;
    let mut alternate = target(Device::Cpu);
    alternate.observation.observed_at = 32;
    let f = s.start_fallback(alternate, m, 32).unwrap();
    assert_eq!(f.fence.attempt, 2);
    assert_eq!(f.deadline, 52);
    s.started(f.fence, f.key, 33).unwrap();
    s.report(
        f.fence,
        receipt(f.key, Outcome::RuntimeFailure, true, 34),
        34,
    )
    .unwrap();
    assert_eq!(s.terminal(), Some(Terminal::Failed));
}
#[test]
fn cancellation_no_fallback() {
    let mut s = session();
    let l = s.start(memory(), 10).unwrap();
    s.cancel(11).unwrap();
    s.report(
        l.fence,
        receipt(l.key, Outcome::RuntimeFailure, true, 12),
        12,
    )
    .unwrap();
    assert_eq!(s.terminal(), Some(Terminal::Cancelled));
}
#[test]
fn cleanup_uncertain_blocks_replay() {
    let mut s = session();
    let l = s.start(memory(), 10).unwrap();
    assert!(
        s.report(
            l.fence,
            receipt(l.key, Outcome::RuntimeFailure, false, 11),
            11
        )
        .is_err()
    );
    assert_eq!(s.state(), State::Uncertain(l));
    assert!(s.start_fallback(target(Device::Cpu), memory(), 12).is_err());
    s.reconcile_absent(l.fence, [14; 32], 13).unwrap();
    assert_eq!(s.terminal(), Some(Terminal::ReconciledUnknown));
}
#[test]
fn loss_and_stale_fence() {
    let mut s = session();
    let l = s.start(memory(), 10).unwrap();
    let mut f = l.fence;
    f.incarnation = 2;
    assert_eq!(s.lost(f, 11), Err(Error::Stale));
    s.lost(l.fence, 12).unwrap();
    assert_eq!(s.state(), State::Uncertain(l));
    assert!(
        s.report(l.fence, receipt(l.key, Outcome::Completed, true, 13), 13)
            .is_err()
    );
}
#[test]
fn shared_ram_pressure() {
    let mut s = session();
    let mut m = memory();
    m.budget.active = true;
    assert!(s.start(m, 10).is_err());
    m.budget.active = false;
    m.budget.budget_bytes = 60;
    assert!(s.start(m, 11).is_err());
    assert_eq!(s.state(), State::Idle);
}
#[test]
fn new_fallback_memory_and_identity_required() {
    let mut s = session();
    let l = s.start(memory(), 10).unwrap();
    s.report(
        l.fence,
        receipt(l.key, Outcome::RuntimeFailure, true, 11),
        11,
    )
    .unwrap();
    let mut m = memory();
    m.pool = [99; 32];
    assert_eq!(
        s.start_fallback(target(Device::Cpu), m, 12),
        Err(Error::Policy)
    );
    assert!(
        s.start_fallback(target(Device::IntelArc), memory(), 13)
            .is_err()
    );
    assert_eq!(s.state(), State::AwaitingFallback);
}
#[test]
fn deadline_and_clock() {
    let mut s = session();
    assert_eq!(s.tick(9), Err(Error::Clock));
    s.tick(100).unwrap();
    assert_eq!(s.terminal(), Some(Terminal::Deadline));
}
#[test]
fn quality_policy_and_start_required() {
    let mut s = session();
    let l = s.start(memory(), 10).unwrap();
    s.started(l.fence, l.key, 11).unwrap();
    let mut r = receipt(l.key, Outcome::Completed, true, 12);
    r.quality.as_mut().unwrap().policy = [99; 32];
    assert_eq!(s.report(l.fence, r, 12), Err(Error::Evidence));
    assert_eq!(s.terminal(), Some(Terminal::Failed));
}
#[test]
fn late_completion_not_success() {
    let mut s = session();
    let l = s.start(memory(), 10).unwrap();
    s.started(l.fence, l.key, 11).unwrap();
    s.report(l.fence, receipt(l.key, Outcome::Completed, true, 30), 30)
        .unwrap();
    assert_eq!(s.terminal(), Some(Terminal::Deadline));
}

#[test]
fn old_receipt_cannot_confirm_cleanup_of_new_attempt() {
    let mut s = session();
    let l = s.start(memory(), 20).unwrap();
    let r = receipt(l.key, Outcome::RuntimeFailure, true, 19);
    assert_eq!(s.report(l.fence, r, 21), Err(Error::Evidence));
    assert_eq!(s.state(), State::Uncertain(l));
    assert!(s.start_fallback(target(Device::Cpu), memory(), 22).is_err());
}

#[test]
fn completion_before_effective_start_is_uncertain() {
    let mut s = session();
    let l = s.start(memory(), 10).unwrap();
    s.started(l.fence, l.key, 12).unwrap();
    let r = receipt(l.key, Outcome::Completed, true, 11);
    assert_eq!(s.report(l.fence, r, 13), Err(Error::Evidence));
    assert_eq!(s.state(), State::Uncertain(l));
}

#[test]
fn fallback_requires_memory_sample_after_cleanup_and_fences_old_receipts() {
    let mut s = session();
    let l = s.start(memory(), 10).unwrap();
    s.report(
        l.fence,
        receipt(l.key, Outcome::RuntimeFailure, true, 11),
        11,
    )
    .unwrap();
    let mut m = memory();
    m.observed_at = 11;
    assert_eq!(
        s.start_fallback(target(Device::Cpu), m, 12),
        Err(Error::Stale)
    );
    assert_eq!(s.state(), State::AwaitingFallback);
    m.observed_at = 12;
    let mut alternate = target(Device::Cpu);
    alternate.observation.observed_at = 12;
    let f = s.start_fallback(alternate, m, 13).unwrap();
    assert_eq!(f.fence.attempt, 2);
    let r = receipt(f.key, Outcome::RuntimeFailure, true, 12);
    assert_eq!(s.report(f.fence, r, 14), Err(Error::Evidence));
    assert_eq!(s.state(), State::Uncertain(f));
}

#[test]
fn fallback_policy_is_checked_before_primary_launch() {
    for alternate in [
        key(Device::IntelNpu),
        Key {
            task: Task::Classification,
            ..key(Device::Cpu)
        },
        Key {
            node: 2,
            ..key(Device::Cpu)
        },
    ] {
        let mut r = request();
        r.fallback = Some(alternate);
        assert!(Session::new(1, r, 10).is_err());
    }
}

#[test]
fn completed_attempt_requires_measured_peak_within_reservation() {
    for peak in [None, Some(0), Some(51)] {
        let mut s = session();
        let l = s.start(memory(), 10).unwrap();
        s.started(l.fence, l.key, 11).unwrap();
        let mut r = receipt(l.key, Outcome::Completed, true, 12);
        r.shared_peak_bytes = peak;
        assert_eq!(s.report(l.fence, r, 12), Err(Error::Evidence));
        assert_eq!(s.terminal(), Some(Terminal::Failed));
    }
}

#[test]
fn fallback_requires_new_compatibility_observation() {
    let mut s = session();
    let l = s.start(memory(), 10).unwrap();
    s.report(
        l.fence,
        receipt(l.key, Outcome::RuntimeFailure, true, 11),
        11,
    )
    .unwrap();
    let mut m = memory();
    m.observed_at = 12;
    let mut alternate = target(Device::Cpu);
    assert_eq!(s.start_fallback(alternate, m, 12), Err(Error::Stale));
    alternate.observation.observed_at = 12;
    assert!(s.start_fallback(alternate, m, 12).is_ok());
}

#[test]
fn pool_serializes_devices_and_requires_fresh_sample_after_retirement() {
    let mut pool = PoolCoordinator::new(1, memory().pool).unwrap();
    let l = pool.begin(1, request(), memory(), 10).unwrap();
    let mut cpu = request();
    cpu.job = 2;
    cpu.primary = target(Device::Cpu);
    cpu.fallback = None;
    assert_eq!(pool.begin(2, cpu, memory(), 10), Err(Error::Busy));
    pool.started(l.fence, l.key, 11).unwrap();
    pool.report(l.fence, receipt(l.key, Outcome::Completed, true, 12), 12)
        .unwrap();
    assert_eq!(pool.begin(2, cpu, memory(), 12), Err(Error::Busy));
    assert_eq!(pool.retire(1, 13), Ok(Terminal::Completed));
    assert_eq!(pool.begin(2, cpu, memory(), 14), Err(Error::Stale));
    let mut m = memory();
    m.observed_at = 14;
    assert_eq!(pool.begin(1, cpu, m, 14), Err(Error::Stale));
    let next = pool.begin(2, cpu, m, 14).unwrap();
    assert_eq!(pool.cancel(1, 15), Err(Error::Stale));
    assert_eq!(pool.retire(1, 15), Err(Error::Stale));
    assert_eq!(pool.state(), Some(State::Starting(next)));
}

#[test]
fn pool_quarantines_loss_until_positive_reconciliation() {
    let mut pool = PoolCoordinator::new(1, memory().pool).unwrap();
    let l = pool.begin(1, request(), memory(), 10).unwrap();
    pool.lost(l.fence, 11).unwrap();
    assert_eq!(pool.retire(1, 12), Err(Error::Busy));
    assert_eq!(pool.begin(2, request(), memory(), 12), Err(Error::Busy));
    assert_eq!(
        pool.reconcile_absent(l.fence, [0; 32], 13),
        Err(Error::Evidence)
    );
    pool.reconcile_absent(l.fence, [14; 32], 14).unwrap();
    assert_eq!(pool.retire(1, 15), Ok(Terminal::ReconciledUnknown));
    assert_eq!(pool.state(), None);
}

#[test]
fn pool_holds_fallback_and_rejects_other_pool() {
    let mut pool = PoolCoordinator::new(1, memory().pool).unwrap();
    let l = pool.begin(1, request(), memory(), 10).unwrap();
    pool.report(
        l.fence,
        receipt(l.key, Outcome::RuntimeFailure, true, 11),
        11,
    )
    .unwrap();
    assert_eq!(pool.retire(1, 12), Err(Error::Busy));
    assert_eq!(pool.begin(2, request(), memory(), 12), Err(Error::Busy));
    let mut m = memory();
    m.observed_at = 12;
    m.pool = [99; 32];
    let mut alternate = target(Device::Cpu);
    alternate.observation.observed_at = 12;
    assert_eq!(pool.start_fallback(1, alternate, m, 12), Err(Error::Policy));
    m.pool = memory().pool;
    let f = pool.start_fallback(1, alternate, m, 12).unwrap();
    assert_eq!(f.fence.attempt, 2);
    assert_eq!(pool.state(), Some(State::Starting(f)));
}

#[test]
fn pool_rejects_invalid_budget_without_occupying_slot() {
    let mut pool = PoolCoordinator::new(1, memory().pool).unwrap();
    let mut m = memory();
    m.budget.active = true;
    assert!(pool.begin(1, request(), m, 10).is_err());
    assert_eq!(pool.state(), None);
    m.budget.active = false;
    assert!(pool.begin(1, request(), m, 10).is_ok());
}
