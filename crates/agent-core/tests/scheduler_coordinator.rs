#![allow(clippy::unwrap_used)]
use ai_agent_core::scheduler::{control::*, coordinator::*, durable::*, *};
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
fn job(id: &str, model: &str) -> Job {
    Job {
        id: id.into(),
        revision: [1; 32],
        policy: [2; 32],
        prompt: [3; 32],
        target: Target::Local {
            model: model.into(),
        },
        context: Context::Live,
        timezone: "UTC".into(),
        recurring: false,
        occurrences: vec![Occurrence {
            due_ms: 100,
            latest_start_ms: 10_000,
        }],
        missed: Missed::Skip,
        expires_ms: 100_000,
        max_tokens: 10,
        max_runtime_ms: 40_000,
        cost: None,
        max_attempts: 2,
        retry_delay_ms: 5,
        notify_local: false,
    }
}
fn budget(n: u64) -> Budget {
    Budget {
        total_tokens: 10 * n,
        total_runtime_ms: 40_000 * n,
    }
}
fn grant(j: &Job) -> GrantRef {
    GrantRef {
        id: "g".into(),
        due_ms: 100,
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
fn worker(id: &str, model: &str, preference: u16) -> Worker {
    Worker {
        id: id.into(),
        session: format!("{id}-session"),
        monotonic_ms: 1000,
        availability: Availability::Idle,
        preference,
        targets: vec![Target::Local {
            model: model.into(),
        }],
    }
}
fn offer(job: &str, w: &Worker) -> Offer {
    Offer {
        job: job.into(),
        due_ms: 100,
        grant: "g".into(),
        worker: w.id.clone(),
        session: w.session.clone(),
        evidence: live(),
    }
}
fn inventory(wall: u64, workers: Vec<Worker>, offers: Vec<Offer>) -> Inventory {
    Inventory {
        wall_ms: wall,
        broker_online: true,
        interactive_waiting: false,
        workers,
        offers,
    }
}
fn setup(n: u64) -> (Scope, Scheduler) {
    let s = scope();
    let mut q = Scheduler::new(s.clone(), 0, 2).unwrap();
    for j in [job("a", "alpha"), job("b", "beta")] {
        q.register(&s, j.clone()).unwrap();
        q.enable_control(&s, &j.id, j.revision, budget(2)).unwrap();
        q.add_grant_ref(&s, &j.id, grant(&j)).unwrap();
    }
    q.enable_coordinator(&s, budget(n)).unwrap();
    q.advance(100).unwrap();
    (s, q)
}
fn selected(q: &Scheduler, s: &Scope, i: &Inventory) -> ClaimRequest {
    q.coordinator_plan(s, i).unwrap().dispatch.unwrap()
}

#[test]
fn exact_model_and_preference_skip_unavailable_head() {
    let (s, q) = setup(2);
    let mut a = worker("a-offline", "alpha", 0);
    a.availability = Availability::Offline;
    let b = worker("b-fast", "beta", 1);
    let c = worker("c-slow", "beta", 9);
    let i = inventory(
        100,
        vec![c.clone(), a.clone(), b.clone()],
        vec![
            offer("a", &a),
            offer("b", &c),
            offer("b", &b),
            offer("a", &b),
        ],
    );
    let p = q.coordinator_plan(&s, &i).unwrap();
    assert_eq!(p.dispatch.unwrap().worker, "b-fast");
}
#[test]
fn shared_budget_cannot_be_bypassed_by_direct_claim_or_reset() {
    let (s, mut q) = setup(1);
    let a = worker("a", "alpha", 0);
    let b = worker("b", "beta", 1);
    let i = inventory(
        100,
        vec![a.clone(), b.clone()],
        vec![offer("a", &a), offer("b", &b)],
    );
    let first = selected(&q, &s, &i);
    let f = q.claim_selected(&s, &first, &i).unwrap();
    let direct = ClaimRequest {
        job: "b".into(),
        due_ms: 100,
        worker: b.id,
        grant: "g".into(),
        clock: ClockSample {
            session: b.session,
            monotonic_ms: 1000,
            wall_ms: 100,
        },
        evidence: live(),
    };
    assert_eq!(q.controlled_claim(&s, direct.clone()), Err(Error::Denied));
    assert_eq!(
        q.coordinator_plan(&s, &i).unwrap().blocked,
        Some(Blocked::SharedBudget)
    );
    q.worker_lost(&s, &f).unwrap();
    q.controlled_reconcile(&s, &f, Outcome::Failure, true)
        .unwrap();
    assert_eq!(q.controlled_claim(&s, direct), Err(Error::Denied));
    assert_eq!(q.enable_coordinator(&s, budget(10)), Err(Error::State));
    assert_eq!(q.shared_info(&s).unwrap().charged_tokens, 10);
    assert_eq!(
        q.coordinator_plan(&s, &i).unwrap().blocked,
        Some(Blocked::SharedBudget)
    );
}
#[test]
fn fresh_inventory_rejects_stale_dispatch_and_broker_offline() {
    let (s, mut q) = setup(2);
    let a = worker("a", "alpha", 0);
    let i = inventory(100, vec![a.clone()], vec![offer("a", &a)]);
    let selected = selected(&q, &s, &i);
    let mut offline = i.clone();
    offline.broker_online = false;
    assert_eq!(q.claim_selected(&s, &selected, &offline), Err(Error::Stale));
    assert_eq!(
        q.coordinator_plan(&s, &offline).unwrap().blocked,
        Some(Blocked::BrokerOffline)
    );
    let mut busy = i.clone();
    busy.interactive_waiting = true;
    assert_eq!(
        q.coordinator_plan(&s, &busy).unwrap().blocked,
        Some(Blocked::Interactive)
    );
    let mut stale = i.clone();
    stale.wall_ms = 101;
    assert_eq!(q.coordinator_plan(&s, &stale), Err(Error::Stale));
    assert_eq!(q.shared_info(&s).unwrap().charged_tokens, 0);
}
#[test]
fn lost_worker_keeps_slot_and_other_worker_can_progress() {
    let (s, mut q) = setup(2);
    let a = worker("a", "alpha", 0);
    let b = worker("b", "beta", 1);
    let i = inventory(
        100,
        vec![a.clone(), b.clone()],
        vec![offer("a", &a), offer("b", &b)],
    );
    let choice = selected(&q, &s, &i);
    let f = q.claim_selected(&s, &choice, &i).unwrap();
    let offline = inventory(100, vec![b.clone()], vec![offer("b", &b)]);
    let p = q.coordinator_plan(&s, &offline).unwrap();
    assert_eq!(p.attention[0].kind, AttentionKind::WorkerLost);
    assert_eq!(p.dispatch.unwrap().job, "b");
    q.worker_lost(&s, &f).unwrap();
    assert_eq!(q.shared_info(&s).unwrap().occupied, 1);
    assert_eq!(
        q.coordinator_plan(&s, &offline).unwrap().attention[0].kind,
        AttentionKind::Reconcile
    );
    assert_eq!(
        q.controlled_reconcile(&s, &f, Outcome::Failure, false),
        Err(Error::Denied)
    );
}
#[test]
fn timer_relative_to_worker_session_and_drain_lifecycle() {
    let (s, mut q) = setup(2);
    let a = worker("a", "alpha", 0);
    let i = inventory(100, vec![a.clone()], vec![offer("a", &a)]);
    let choice = selected(&q, &s, &i);
    let f = q.claim_selected(&s, &choice, &i).unwrap();
    q.controlled_start(
        &s,
        &f,
        &ClockSample {
            session: a.session.clone(),
            monotonic_ms: 1000,
            wall_ms: 100,
        },
        live(),
    )
    .unwrap();
    let mut active = a.clone();
    active.availability = Availability::Busy;
    let i = inventory(100, vec![active.clone()], vec![]);
    assert_eq!(
        q.coordinator_plan(&s, &i).unwrap().wait,
        Wait::MonotonicAfter(5000)
    );
    active.monotonic_ms = 6000;
    let i = inventory(100, vec![active], vec![]);
    assert_eq!(
        q.coordinator_plan(&s, &i).unwrap().attention[0].kind,
        AttentionKind::Heartbeat
    );
    q.drain(&s).unwrap();
    assert_eq!(q.resume_coordinator(&s), Err(Error::State));
    let p = q.coordinator_plan(&s, &i).unwrap();
    assert!(!p.drain_complete);
    assert_eq!(p.blocked, Some(Blocked::Draining));
    q.controlled_reconcile(&s, &f, Outcome::Success, true)
        .unwrap();
    assert!(q.coordinator_plan(&s, &i).unwrap().drain_complete);
    q.resume_coordinator(&s).unwrap();
}
#[test]
fn idle_external_event_without_polling_and_inventory_limits() {
    let s = scope();
    let mut q = Scheduler::new(s.clone(), 0, 1).unwrap();
    q.enable_coordinator(&s, budget(1)).unwrap();
    let i = inventory(0, vec![], vec![]);
    let p = q.coordinator_plan(&s, &i).unwrap();
    assert_eq!(p.wait, Wait::ExternalEvent);
    assert_eq!(p.blocked, Some(Blocked::NoReady));
    let a = worker("a", "alpha", 0);
    let dup = inventory(0, vec![a.clone(), a], vec![]);
    assert_eq!(q.coordinator_plan(&s, &dup), Err(Error::Invalid));
}
#[test]
fn coordinator_disables_legacy_and_requires_explicit_control() {
    let s = scope();
    let j = job("a", "alpha");
    let mut q = Scheduler::new(s.clone(), 0, 1).unwrap();
    q.register(&s, j.clone()).unwrap();
    q.enable_coordinator(&s, budget(1)).unwrap();
    q.advance(100).unwrap();
    let auth = Authorization {
        scope: s.clone(),
        job: j.id.clone(),
        revision: j.revision,
        policy: j.policy,
        target: j.target.clone(),
        preapproved: true,
        valid_until_ms: 90_000,
    };
    assert_eq!(
        q.claim(&s, "a", 100, "worker", 100, &auth),
        Err(Error::Denied)
    );
    assert!(q.ready(&s).unwrap().is_empty());
    assert_eq!(
        q.controlled_claim(
            &s,
            ClaimRequest {
                job: "a".into(),
                due_ms: 100,
                worker: "worker".into(),
                grant: "g".into(),
                clock: ClockSample {
                    session: "host".into(),
                    monotonic_ms: 1,
                    wall_ms: 100
                },
                evidence: live()
            }
        ),
        Err(Error::Denied)
    );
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
async fn populate<S: CheckpointStore>(store: S, s: &Scope) -> DurableScheduler<S> {
    let mut q = DurableScheduler::initialize(store, s.clone(), 0, 2)
        .await
        .unwrap();
    for j in [job("a", "alpha"), job("b", "beta")] {
        q.register(s, j.clone()).await.unwrap();
        q.enable_control(s, &j.id, j.revision, budget(2))
            .await
            .unwrap();
        q.add_grant_ref(s, &j.id, grant(&j)).await.unwrap();
    }
    q.enable_coordinator(s, budget(1)).await.unwrap();
    q.advance(100).await.unwrap();
    q
}
#[tokio::test]
async fn durable_generation_and_restore_drain_preserve_reservation() {
    let s = scope();
    let mut q = populate(Memory::default(), &s).await;
    let a = worker("a", "alpha", 0);
    let i = inventory(100, vec![a.clone()], vec![offer("a", &a)]);
    let p = q.coordinator_plan(&s, &i).unwrap();
    let selected = p.plan.dispatch.unwrap();
    q.advance(100).await.unwrap();
    assert_eq!(
        q.claim_selected(&s, p.generation, &selected, &i).await,
        Err(DurableError::Scheduler(Error::Stale))
    );
    let generation = q.generation().unwrap();
    let f = q
        .claim_selected(&s, generation, &selected, &i)
        .await
        .unwrap();
    let mut q = DurableScheduler::restore(q.into_store(), s.clone(), 101)
        .await
        .unwrap();
    assert!(q.shared_info(&s).unwrap().draining);
    assert_eq!(q.shared_info(&s).unwrap().charged_tokens, 10);
    assert_eq!(q.state(&s, "a", 100), Ok(State::Unknown));
    assert_eq!(
        q.resume_coordinator(&s).await,
        Err(DurableError::Scheduler(Error::State))
    );
    q.controlled_reconcile(&s, &f, Outcome::Failure, true)
        .await
        .unwrap();
    q.resume_coordinator(&s).await.unwrap();
    assert_eq!(q.shared_info(&s).unwrap().charged_tokens, 10);
}
#[cfg(feature = "scheduler-lab-sqlite")]
#[tokio::test]
async fn sql_shared_policy_cannot_be_removed_or_increased() {
    use ai_agent_core::scheduler::durable::sqlite::SqliteCheckpointStore;
    use sqlx::{Connection, SqliteConnection};
    let mut conn = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    let s = scope();
    let store = SqliteCheckpointStore::install(&mut conn).await.unwrap();
    let q = populate(store, &s).await;
    let mut store = q.into_store();
    let old = store.load().await.unwrap().unwrap();
    let mut v: serde_json::Value = serde_json::from_slice(&old).unwrap();
    assert_eq!(v["version"], 4);
    v["generation"] = (v["generation"].as_u64().unwrap() + 1).into();
    v["shared"]["budget"]["total_tokens"] = 1000.into();
    assert_eq!(
        store
            .compare_and_swap(Some(&old), &serde_json::to_vec(&v).unwrap())
            .await,
        Err(StoreFailure::Invalid)
    );
    v.as_object_mut().unwrap().remove("shared");
    v["version"] = 3.into();
    assert_eq!(
        store
            .compare_and_swap(Some(&old), &serde_json::to_vec(&v).unwrap())
            .await,
        Err(StoreFailure::Invalid)
    );
    assert_eq!(store.load().await.unwrap(), Some(old));
}

#[test]
fn fresh_clock_is_used_and_session_change_rejects_old_choice() {
    let (s, mut q) = setup(2);
    let a = worker("a", "alpha", 0);
    let i = inventory(100, vec![a.clone()], vec![offer("a", &a)]);
    let chosen = selected(&q, &s, &i);
    let mut restarted = a.clone();
    restarted.session = "new-session".into();
    let changed = inventory(100, vec![restarted.clone()], vec![offer("a", &restarted)]);
    assert_eq!(q.claim_selected(&s, &chosen, &changed), Err(Error::Stale));
    let mut fresh = a.clone();
    fresh.monotonic_ms = 2000;
    let refreshed = inventory(100, vec![fresh.clone()], vec![offer("a", &fresh)]);
    let f = q.claim_selected(&s, &chosen, &refreshed).unwrap();
    assert_eq!(q.heartbeat_due(&s, &f), Ok(7000));
}
