#![allow(clippy::unwrap_used)]
use ai_agent_core::scheduler::{control::*, durable::*, *};
use ai_domain::{OwnerId, WorkspaceId};
use ai_tool_broker::Scope;

fn scope() -> Scope {
    Scope {
        owner: OwnerId::parse("o").unwrap(),
        workspace: WorkspaceId::parse("w").unwrap(),
        project: None,
        conversation: None,
    }
}
fn job(id: &str) -> Job {
    Job {
        id: id.into(),
        revision: [1; 32],
        policy: [2; 32],
        prompt: [3; 32],
        target: Target::Local {
            model: "fixture".into(),
        },
        context: Context::Live,
        timezone: "UTC".into(),
        recurring: true,
        occurrences: vec![
            Occurrence {
                due_ms: 100,
                latest_start_ms: 10_000,
            },
            Occurrence {
                due_ms: 20_000,
                latest_start_ms: 30_000,
            },
        ],
        missed: Missed::Skip,
        expires_ms: 100_000,
        max_tokens: 10,
        max_runtime_ms: 40_000,
        cost: None,
        max_attempts: 3,
        retry_delay_ms: 5,
        notify_local: false,
    }
}
fn budget(attempts: u64) -> Budget {
    Budget {
        total_tokens: 10 * attempts,
        total_runtime_ms: 40_000 * attempts,
    }
}
fn grant(j: &Job, id: &str, due: u64) -> GrantRef {
    GrantRef {
        id: id.into(),
        due_ms: due,
        revision: j.revision,
        policy: j.policy,
        target: j.target.clone(),
        valid_from_ms: 0,
        valid_until_ms: 90_000,
    }
}
fn live() -> LiveEvidence {
    LiveEvidence {
        account_valid: true,
        broker_valid: true,
        cost: CostEvidence::LocalNoExtra,
        effect: Effect::ModelOnly,
        interactive_waiting: false,
    }
}
fn clock(wall: u64, mono: u64) -> ClockSample {
    ClockSample {
        session: "host-a".into(),
        monotonic_ms: mono,
        wall_ms: wall,
    }
}
fn req(j: &Job, wall: u64, mono: u64) -> ClaimRequest {
    ClaimRequest {
        job: j.id.clone(),
        due_ms: 100,
        worker: "worker".into(),
        grant: "g".into(),
        clock: clock(wall, mono),
        evidence: live(),
    }
}
fn setup(n: u64) -> (Scope, Job, Scheduler) {
    let s = scope();
    let j = job("a");
    let mut q = Scheduler::new(s.clone(), 0, 1).unwrap();
    q.register(&s, j.clone()).unwrap();
    q.enable_control(&s, "a", j.revision, budget(n)).unwrap();
    q.add_grant_ref(&s, "a", grant(&j, "g", 100)).unwrap();
    (s, j, q)
}
fn legacy(s: &Scope, j: &Job) -> Authorization {
    Authorization {
        scope: s.clone(),
        job: j.id.clone(),
        revision: j.revision,
        policy: j.policy,
        target: j.target.clone(),
        preapproved: true,
        valid_until_ms: 90_000,
    }
}

#[test]
fn legacy_paths_cannot_bypass_control_and_grant_is_occurrence_bound() {
    let (s, j, mut q) = setup(2);
    q.advance(100).unwrap();
    assert_eq!(
        q.claim(&s, "a", 100, "worker", 100, &legacy(&s, &j)),
        Err(Error::Denied)
    );
    let f = q.controlled_claim(&s, req(&j, 100, 1000)).unwrap();
    assert_eq!(q.start(&s, &f.lease, &legacy(&s, &j)), Err(Error::Denied));
    assert_eq!(
        q.renew(&s, &f.lease, 100, &legacy(&s, &j)),
        Err(Error::Denied)
    );
    assert_eq!(q.reject_before_dispatch(&s, &f.lease), Err(Error::Denied));
    assert_eq!(
        q.reconcile(&s, &f.lease, Outcome::Failure, true),
        Err(Error::Denied)
    );
    q.controlled_start(&s, &f, &clock(101, 1001), live())
        .unwrap();
    q.controlled_reconcile(&s, &f, Outcome::Success, true)
        .unwrap();
    let mut request = req(&j, 20_000, 20_000);
    request.due_ms = 20_000;
    assert_eq!(q.controlled_claim(&s, request), Err(Error::Denied));
    assert!(q.ready(&s).unwrap().is_empty());
}
#[test]
fn paid_unknown_external_and_interactive_are_denied_before_reservation() {
    let (s, j, mut q) = setup(2);
    for e in [
        LiveEvidence {
            cost: CostEvidence::Billable,
            ..live()
        },
        LiveEvidence {
            cost: CostEvidence::Unknown,
            ..live()
        },
        LiveEvidence {
            effect: Effect::ExternalWrite,
            ..live()
        },
        LiveEvidence {
            effect: Effect::Destructive,
            ..live()
        },
        LiveEvidence {
            interactive_waiting: true,
            ..live()
        },
        LiveEvidence {
            broker_valid: false,
            ..live()
        },
    ] {
        let mut r = req(&j, 100, 100);
        r.evidence = e;
        assert_eq!(q.controlled_claim(&s, r), Err(Error::Denied));
    }
    assert_eq!(q.control_info(&s, "a").unwrap().charged_tokens, 0);
}
#[test]
fn grant_revocation_requests_cancel_and_preserves_reservation() {
    let (s, j, mut q) = setup(2);
    let f = q.controlled_claim(&s, req(&j, 100, 1000)).unwrap();
    q.controlled_start(&s, &f, &clock(101, 1001), live())
        .unwrap();
    q.revoke_grant_ref(&s, "a", "g").unwrap();
    assert_eq!(q.state(&s, "a", 100), Ok(State::CancelRequested));
    assert_eq!(
        q.controlled_heartbeat(&s, &f, &clock(102, 1002), live(), TokenUsage::Known(1)),
        Err(Error::State)
    );
    assert_eq!(
        q.controlled_reconcile(&s, &f, Outcome::Cancelled, false),
        Err(Error::Denied)
    );
    assert_eq!(q.control_info(&s, "a").unwrap().active, Some(f.clone()));
    q.controlled_reconcile(&s, &f, Outcome::Cancelled, true)
        .unwrap();
    assert_eq!(q.control_info(&s, "a").unwrap().charged_tokens, 10);
    assert_eq!(
        q.add_grant_ref(&s, "a", grant(&j, "g", 100)),
        Err(Error::State)
    );
}
#[test]
fn monotonic_timeout_even_with_frozen_wall_and_no_release_on_unknown() {
    let (s, j, mut q) = setup(2);
    let f = q.controlled_claim(&s, req(&j, 100, 1000)).unwrap();
    assert_eq!(q.heartbeat_due(&s, &f), Ok(6000));
    q.controlled_start(&s, &f, &clock(100, 1001), live())
        .unwrap();
    q.controlled_heartbeat(&s, &f, &clock(100, 6000), live(), TokenUsage::Known(3))
        .unwrap();
    assert_eq!(q.heartbeat_due(&s, &f), Ok(11_000));
    assert_eq!(
        q.observe_control(&s, &f, &clock(100, 26_000)),
        Ok(State::Unknown)
    );
    assert_eq!(
        q.controlled_reject(&s, &f, &clock(100, 26_001), true, true, 0),
        Err(Error::State)
    );
    assert!(q.control_info(&s, "a").unwrap().active.is_some());
}
#[test]
fn session_change_and_wall_rollback_quarantine() {
    let (s, j, mut q) = setup(2);
    let f = q.controlled_claim(&s, req(&j, 100, 1000)).unwrap();
    let other = ClockSample {
        session: "host-b".into(),
        ..clock(101, 1001)
    };
    assert_eq!(q.observe_control(&s, &f, &other), Err(Error::Clock));
    assert_eq!(q.state(&s, "a", 100), Ok(State::Unknown));
    let (s, j, mut q) = setup(2);
    let _ = q.controlled_claim(&s, req(&j, 100, 1000)).unwrap();
    assert_eq!(q.advance(99), Err(Error::Clock));
    assert_eq!(q.state(&s, "a", 100), Ok(State::Unknown));
}
#[test]
fn retry_backoff_fencing_and_aggregate_budget() {
    let (s, j, mut q) = setup(2);
    let a = q.controlled_claim(&s, req(&j, 100, 1000)).unwrap();
    assert_eq!(
        q.controlled_reject(&s, &a, &clock(101, 1001), true, false, 0),
        Err(Error::Denied)
    );
    q.controlled_reject(&s, &a, &clock(101, 1001), true, true, 2)
        .unwrap();
    assert_eq!(
        q.controlled_claim(&s, req(&j, 107, 1007)),
        Err(Error::State)
    );
    let b = q.controlled_claim(&s, req(&j, 108, 1008)).unwrap();
    assert_eq!(b.epoch, 2);
    assert_eq!(
        q.controlled_start(&s, &a, &clock(108, 1008), live()),
        Err(Error::Stale)
    );
    q.controlled_reject(&s, &b, &clock(109, 1009), true, true, 0)
        .unwrap();
    assert_eq!(q.state(&s, "a", 100), Ok(State::Failed));
    assert_eq!(q.control_info(&s, "a").unwrap().charged_tokens, 20);
    assert_eq!(
        q.controlled_claim(&s, req(&j, 110, 1010)),
        Err(Error::Limit)
    );
}
#[test]
fn unknown_or_regressive_usage_requests_cancel() {
    for usage in [
        TokenUsage::Unknown,
        TokenUsage::Known(11),
        TokenUsage::Known(1),
    ] {
        let (s, j, mut q) = setup(2);
        let f = q.controlled_claim(&s, req(&j, 100, 1000)).unwrap();
        q.controlled_start(&s, &f, &clock(101, 1001), live())
            .unwrap();
        q.controlled_heartbeat(&s, &f, &clock(102, 1002), live(), TokenUsage::Known(2))
            .unwrap();
        assert_eq!(
            q.controlled_heartbeat(&s, &f, &clock(103, 1003), live(), usage),
            Err(Error::Limit)
        );
        assert_eq!(q.state(&s, "a", 100), Ok(State::CancelRequested));
    }
}
#[test]
fn provider_subscription_only_and_fresh_live_check() {
    let s = scope();
    let mut j = job("p");
    j.target = Target::Provider {
        model: "fixture".into(),
        account: "account".into(),
    };
    j.cost = Some(MoneyLimit {
        currency: "EUR".into(),
        micros: 1,
    });
    let mut q = Scheduler::new(s.clone(), 0, 1).unwrap();
    q.register(&s, j.clone()).unwrap();
    q.enable_control(&s, "p", j.revision, budget(1)).unwrap();
    q.add_grant_ref(&s, "p", grant(&j, "g", 100)).unwrap();
    assert_eq!(
        q.controlled_claim(&s, req(&j, 100, 1000)),
        Err(Error::Denied)
    );
    let mut r = req(&j, 100, 1000);
    r.evidence.cost = CostEvidence::SubscriptionNoExtra;
    let f = q.controlled_claim(&s, r).unwrap();
    assert_eq!(
        q.controlled_start(
            &s,
            &f,
            &clock(101, 1001),
            LiveEvidence {
                cost: CostEvidence::SubscriptionNoExtra,
                account_valid: false,
                ..live()
            }
        ),
        Err(Error::Denied)
    );
    assert_eq!(q.state(&s, "p", 100), Ok(State::CancelRequested));
}
#[derive(Default)]
struct Memory(Option<Vec<u8>>);
impl CheckpointStore for Memory {
    async fn load(&mut self) -> Result<Option<Vec<u8>>, StoreFailure> {
        Ok(self.0.clone())
    }
    async fn compare_and_swap(
        &mut self,
        expected: Option<&[u8]>,
        replacement: &[u8],
    ) -> Result<(), StoreFailure> {
        if self.0.as_deref() != expected {
            return Err(StoreFailure::Conflict);
        }
        self.0 = Some(replacement.to_vec());
        Ok(())
    }
}
#[tokio::test]
async fn control_checkpoint_restores_unknown_and_budget_and_rejects_bad_epoch() {
    let s = scope();
    let j = job("a");
    let mut q = DurableScheduler::initialize(Memory::default(), s.clone(), 0, 1)
        .await
        .unwrap();
    q.register(&s, j.clone()).await.unwrap();
    q.enable_control(&s, "a", j.revision, budget(2))
        .await
        .unwrap();
    q.add_grant_ref(&s, "a", grant(&j, "g", 100)).await.unwrap();
    let f = q.controlled_claim(&s, req(&j, 100, 1000)).await.unwrap();
    let mut q = DurableScheduler::restore(q.into_store(), s.clone(), 101)
        .await
        .unwrap();
    assert_eq!(q.state(&s, "a", 100), Ok(State::Unknown));
    assert_eq!(q.control_info(&s, "a").unwrap().active, Some(f.clone()));
    assert_eq!(
        q.controlled_reconcile(&s, &f, Outcome::Failure, false)
            .await,
        Err(DurableError::Scheduler(Error::Denied))
    );
    q.controlled_reconcile(&s, &f, Outcome::Failure, true)
        .await
        .unwrap();
    let mut store = q.into_store();
    let mut v: serde_json::Value = serde_json::from_slice(store.0.as_deref().unwrap()).unwrap();
    assert_eq!(v["version"], 3);
    v["jobs"][0]["control"]["epoch"] = 0.into();
    store.0 = Some(serde_json::to_vec(&v).unwrap());
    assert!(matches!(
        DurableScheduler::restore(store, s, 102).await,
        Err(DurableError::InvalidCheckpoint)
    ));
}
#[cfg(feature = "scheduler-lab-sqlite")]
#[tokio::test]
async fn sqlite_control_revocation_and_no_metadata_downgrade() {
    use ai_agent_core::scheduler::durable::sqlite::SqliteCheckpointStore;
    use sqlx::{Connection, SqliteConnection};
    let mut conn = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    let store = SqliteCheckpointStore::install(&mut conn).await.unwrap();
    let s = scope();
    let j = job("a");
    let mut q = DurableScheduler::initialize(store, s.clone(), 0, 1)
        .await
        .unwrap();
    q.register(&s, j.clone()).await.unwrap();
    q.enable_control(&s, "a", j.revision, budget(2))
        .await
        .unwrap();
    q.add_grant_ref(&s, "a", grant(&j, "g", 100)).await.unwrap();
    let f = q.controlled_claim(&s, req(&j, 100, 1000)).await.unwrap();
    q.controlled_start(&s, &f, &clock(101, 1001), live())
        .await
        .unwrap();
    q.revoke_grant_ref(&s, "a", "g").await.unwrap();
    q.controlled_reconcile(&s, &f, Outcome::Cancelled, true)
        .await
        .unwrap();
    let mut store = q.into_store();
    let old = store.load().await.unwrap().unwrap();
    let mut v: serde_json::Value = serde_json::from_slice(&old).unwrap();
    v["generation"] = (v["generation"].as_u64().unwrap() + 1).into();
    v["jobs"][0]["control"]["grants"]["g"]["revoked"] = false.into();
    assert_eq!(
        store
            .compare_and_swap(Some(&old), &serde_json::to_vec(&v).unwrap())
            .await,
        Err(StoreFailure::Invalid)
    );
    v["jobs"][0].as_object_mut().unwrap().remove("control");
    v["version"] = 1.into();
    assert_eq!(
        store
            .compare_and_swap(Some(&old), &serde_json::to_vec(&v).unwrap())
            .await,
        Err(StoreFailure::Invalid)
    );
    assert_eq!(store.load().await.unwrap(), Some(old));
}

#[test]
fn monotonic_runtime_and_grant_wall_expiry_are_independent() {
    let (s, j, mut q) = setup(2);
    let f = q.controlled_claim(&s, req(&j, 100, 1000)).unwrap();
    q.controlled_start(&s, &f, &clock(100, 1001), live())
        .unwrap();
    for t in [10_000, 20_000, 30_000, 40_000] {
        q.controlled_heartbeat(&s, &f, &clock(100, t), live(), TokenUsage::Known(1))
            .unwrap();
    }
    assert_eq!(
        q.observe_control(&s, &f, &clock(100, 41_001)),
        Ok(State::CancelRequested)
    );
    let (s, j, mut q) = setup(2);
    let mut g = grant(&j, "short", 100);
    g.valid_until_ms = 200;
    q.add_grant_ref(&s, "a", g).unwrap();
    let mut r = req(&j, 100, 1000);
    r.grant = "short".into();
    let f = q.controlled_claim(&s, r).unwrap();
    q.advance(200).unwrap();
    assert_eq!(q.state(&s, "a", 100), Ok(State::CancelRequested));
    assert_eq!(
        q.controlled_start(&s, &f, &clock(200, 1001), live()),
        Err(Error::State)
    );
}
#[test]
fn control_cannot_be_reset_or_bypassed_by_replacement() {
    let (s, j, mut q) = setup(1);
    assert_eq!(
        q.enable_control(&s, "a", j.revision, budget(9)),
        Err(Error::State)
    );
    let mut next = job("b");
    next.revision = [9; 32];
    assert_eq!(
        q.replace_pending(&s, "a", j.revision, next),
        Err(Error::State)
    );
    let mut g = grant(&j, "bad", 100);
    g.revision = [9; 32];
    assert_eq!(q.add_grant_ref(&s, "a", g), Err(Error::Invalid));
}

#[tokio::test]
async fn restore_rejects_revoked_active_grant_and_preserves_rollback_quarantine() {
    let s = scope();
    let j = job("a");
    let mut q = DurableScheduler::initialize(Memory::default(), s.clone(), 0, 1)
        .await
        .unwrap();
    q.register(&s, j.clone()).await.unwrap();
    q.enable_control(&s, "a", j.revision, budget(2))
        .await
        .unwrap();
    q.add_grant_ref(&s, "a", grant(&j, "g", 100)).await.unwrap();
    let f = q.controlled_claim(&s, req(&j, 100, 1000)).await.unwrap();
    let mut store = q.into_store();
    let saved = store.0.clone().unwrap();
    let mut v: serde_json::Value = serde_json::from_slice(&saved).unwrap();
    v["jobs"][0]["control"]["grants"]["g"]["revoked"] = true.into();
    store.0 = Some(serde_json::to_vec(&v).unwrap());
    assert!(matches!(
        DurableScheduler::restore(store, s.clone(), 100).await,
        Err(DurableError::InvalidCheckpoint)
    ));
    let mut q = DurableScheduler::restore(Memory(Some(saved)), s.clone(), 99)
        .await
        .unwrap();
    assert_eq!(q.state(&s, "a", 100), Ok(State::Unknown));
    assert_eq!(q.control_info(&s, "a").unwrap().active, Some(f.clone()));
    assert_eq!(q.ready(&s), Err(DurableError::Scheduler(Error::Clock)));
    q.controlled_reconcile(&s, &f, Outcome::Failure, true)
        .await
        .unwrap();
    assert_eq!(q.control_info(&s, "a").unwrap().charged_tokens, 10);
}
