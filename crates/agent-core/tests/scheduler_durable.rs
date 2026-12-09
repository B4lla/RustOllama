#![allow(clippy::unwrap_used)]
use ai_agent_core::scheduler::*;
use ai_agent_core::scheduler::durable::*;
use ai_domain::{OwnerId, WorkspaceId, ProjectId};
use ai_tool_broker::Scope;
use std::{cell::RefCell, rc::Rc};

fn scope() -> Scope {
    Scope { owner: OwnerId::parse("owner").unwrap(), workspace: WorkspaceId::parse("ws").unwrap(),
        project: Some(ProjectId::parse("p").unwrap()), conversation: None }
}
fn job(id: &str) -> Job {
    Job { id: id.into(), revision: [1;32], policy: [2;32], prompt: [3;32],
        target: Target::Local { model: "fixture".into() }, context: Context::Snapshot([4;32]),
        timezone: "Europe/Madrid".into(), recurring: false,
        occurrences: vec![Occurrence { due_ms: 10, latest_start_ms: 20 }],
        missed: Missed::Skip, expires_ms: 100, max_tokens: 1000, max_runtime_ms: 10,
        cost: None, max_attempts: 2, retry_delay_ms: 2, notify_local: false }
}
fn auth(s: &Scope, j: &Job) -> Authorization {
    Authorization { scope: s.clone(), job: j.id.clone(), revision: j.revision, policy: j.policy,
        target: j.target.clone(), preapproved: true, valid_until_ms: 90 }
}
#[derive(Default)]
struct Memory { bytes: Option<Vec<u8>>, fail_after_commit: bool, stall_after_commit: bool }
#[derive(Clone, Default)]
struct Fixture(Rc<RefCell<Memory>>);
impl CheckpointStore for Fixture {
    async fn load(&mut self) -> Result<Option<Vec<u8>>, StoreFailure> {
        Ok(self.0.borrow().bytes.clone())
    }
    async fn compare_and_swap(&mut self, expected: Option<&[u8]>, replacement: &[u8]) -> Result<(), StoreFailure> {
        let (fail, stall) = {
            let mut s = self.0.borrow_mut();
            if s.bytes.as_deref() != expected { return Err(StoreFailure::Conflict); }
            s.bytes = Some(replacement.to_vec());
            (s.fail_after_commit, s.stall_after_commit)
        };
        if stall { std::future::pending::<()>().await; }
        if fail { Err(StoreFailure::Unavailable) } else { Ok(()) }
    }
}

#[tokio::test]
async fn restart_preserves_pause_retry_attempt_and_terminal_tombstone() {
    let s = scope(); let j = job("a"); let a = auth(&s, &j);
    let mut q = DurableScheduler::initialize(Fixture::default(), s.clone(), 0, 1).await.unwrap();
    q.register(&s, j.clone()).await.unwrap(); q.advance(10).await.unwrap();
    let l1 = q.claim(&s, "a", 10, "w", 50, &a).await.unwrap();
    q.reject_before_dispatch(&s, &l1).await.unwrap(); q.pause(&s, "a", true).await.unwrap();
    let mut q = DurableScheduler::restore(q.into_store(), s.clone(), 12).await.unwrap();
    assert!(q.ready(&s).unwrap().is_empty()); q.pause(&s, "a", false).await.unwrap();
    let l2 = q.claim(&s, "a", 10, "w", 50, &a).await.unwrap();
    assert_eq!(l2.attempt, 2);
    assert_eq!(q.start(&s, &l1, &a).await, Err(DurableError::Scheduler(Error::Stale)));
    q.start(&s, &l2, &a).await.unwrap();
    q.reconcile(&s, &l2, Outcome::Success, true).await.unwrap();
    let mut q = DurableScheduler::restore(q.into_store(), s.clone(), 101).await.unwrap();
    assert_eq!(q.state(&s, "a", 10), Ok(State::Succeeded));
    assert!(q.register(&s, j).await.is_err());
    assert!(q.ready(&s).unwrap().is_empty());
}

#[tokio::test]
async fn recovered_claim_holds_slot_and_exact_lease_until_release() {
    let s = scope(); let j = job("a"); let b = job("b");
    let mut q = DurableScheduler::initialize(Fixture::default(), s.clone(), 0, 1).await.unwrap();
    q.register(&s, j.clone()).await.unwrap(); q.register(&s, b.clone()).await.unwrap(); q.advance(10).await.unwrap();
    let l = q.claim(&s, "a", 10, "w", 50, &auth(&s, &j)).await.unwrap();
    let mut q = DurableScheduler::restore(q.into_store(), s.clone(), 11).await.unwrap();
    assert_eq!(q.uncertain_leases(&s).unwrap(), vec![l.clone()]);
    assert_eq!(q.state(&s, "a", 10), Ok(State::Unknown));
    assert_eq!(q.claim(&s, "b", 10, "other", 50, &auth(&s, &b)).await, Err(DurableError::Scheduler(Error::Limit)));
    assert_eq!(q.start(&s, &l, &auth(&s, &j)).await, Err(DurableError::Scheduler(Error::State)));
    let mut wrong = l.clone(); wrong.worker = "wrong".into();
    assert_eq!(q.reconcile(&s, &wrong, Outcome::Failure, true).await, Err(DurableError::Scheduler(Error::Stale)));
    assert_eq!(q.reconcile(&s, &l, Outcome::Failure, false).await, Err(DurableError::Scheduler(Error::Denied)));
    q.reconcile(&s, &l, Outcome::Failure, true).await.unwrap();
    assert!(q.claim(&s, "b", 10, "other", 50, &auth(&s, &b)).await.is_ok());
}

#[tokio::test]
async fn clock_rollback_is_durable_and_wrong_scope_fails_closed() {
    let s = scope(); let store = Fixture::default();
    let mut q = DurableScheduler::initialize(store.clone(), s.clone(), 0, 1).await.unwrap();
    q.register(&s, job("a")).await.unwrap(); q.advance(10).await.unwrap();
    assert_eq!(q.advance(9).await, Err(DurableError::Scheduler(Error::Clock)));
    let mut wrong = s.clone(); wrong.project = None;
    assert!(matches!(DurableScheduler::restore(store.clone(), wrong, 10).await, Err(DurableError::Scheduler(Error::Scope))));
    let mut q = DurableScheduler::restore(store, s.clone(), 8).await.unwrap();
    assert_eq!(q.ready(&s), Err(DurableError::Scheduler(Error::Clock)));
    q.advance(10).await.unwrap(); assert_eq!(q.ready(&s).unwrap(), vec![("a".into(),10)]);
}

#[tokio::test]
async fn stale_writer_and_commit_without_ack_poison_the_live_instance() {
    let s = scope(); let store = Fixture::default(); let j = job("a");
    let mut old = DurableScheduler::initialize(store.clone(), s.clone(), 0, 1).await.unwrap();
    old.register(&s, j.clone()).await.unwrap();
    let mut q = DurableScheduler::restore(store.clone(), s.clone(), 10).await.unwrap();
    assert_eq!(old.advance(10).await, Err(DurableError::Store(StoreFailure::Conflict)));
    assert_eq!(old.ready(&s), Err(DurableError::Poisoned));
    store.0.borrow_mut().fail_after_commit = true;
    assert_eq!(q.claim(&s, "a", 10, "w", 50, &auth(&s, &j)).await, Err(DurableError::Store(StoreFailure::Unavailable)));
    assert_eq!(q.ready(&s), Err(DurableError::Poisoned));
    store.0.borrow_mut().fail_after_commit = false;
    let q = DurableScheduler::restore(store, s.clone(), 11).await.unwrap();
    assert_eq!(q.state(&s, "a", 10), Ok(State::Unknown));
    assert_eq!(q.uncertain_leases(&s).unwrap().len(), 1);
}

#[tokio::test]
async fn dropped_transition_future_does_not_allow_stale_dispatch() {
    let s = scope(); let store = Fixture::default(); let j = job("a");
    let mut q = DurableScheduler::initialize(store.clone(), s.clone(), 0, 1).await.unwrap();
    q.register(&s, j.clone()).await.unwrap(); q.advance(10).await.unwrap();
    store.0.borrow_mut().stall_after_commit = true;
    let a = auth(&s, &j);
    assert!(tokio::time::timeout(std::time::Duration::from_millis(5), q.claim(&s, "a", 10, "w", 50, &a)).await.is_err());
    assert_eq!(q.state(&s, "a", 10), Err(DurableError::Poisoned));
    store.0.borrow_mut().stall_after_commit = false;
    let q = DurableScheduler::restore(store, s.clone(), 11).await.unwrap();
    assert_eq!(q.state(&s, "a", 10), Ok(State::Unknown));
}

#[tokio::test]
async fn malformed_version_duplicate_and_forged_lease_are_rejected() {
    let s = scope(); let store = Fixture::default(); let j = job("a");
    let mut q = DurableScheduler::initialize(store.clone(), s.clone(), 0, 1).await.unwrap();
    q.register(&s, j.clone()).await.unwrap(); q.advance(10).await.unwrap();
    q.claim(&s, "a", 10, "w", 50, &auth(&s, &j)).await.unwrap();
    let original = store.0.borrow().bytes.clone().unwrap();
    let base: serde_json::Value = serde_json::from_slice(&original).unwrap();
    for variant in 0..5 {
        let mut v = base.clone();
        match variant {
            0 => v["version"] = 2.into(),
            1 => { let first = v["jobs"][0].clone(); v["jobs"].as_array_mut().unwrap().push(first); },
            2 => v["jobs"][0]["records"][0]["lease"]["attempt"] = 2.into(),
            3 => v["jobs"][0]["records"][0]["occurrence"]["due_ms"] = 11.into(),
            _ => v["unexpected"] = true.into(),
        }
        store.0.borrow_mut().bytes = Some(serde_json::to_vec(&v).unwrap());
        assert!(matches!(DurableScheduler::restore(store.clone(), s.clone(), 11).await, Err(DurableError::InvalidCheckpoint)));
    }
    store.0.borrow_mut().bytes = Some(vec![0; MAX_CHECKPOINT_BYTES + 1]);
    assert!(matches!(DurableScheduler::restore(store, s, 11).await, Err(DurableError::TooLarge)));
}

#[cfg(feature = "scheduler-lab-sqlite")]
#[tokio::test]
async fn sqlite_reopen_and_conflict_with_two_connections() {
    use ai_agent_core::scheduler::durable::sqlite::SqliteCheckpointStore;
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    let d = tempfile::tempdir().unwrap();
    let options = SqliteConnectOptions::new().filename(d.path().join("lab.sqlite3")).create_if_missing(true);
    let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
    let store = SqliteCheckpointStore::install(&mut conn).await.unwrap();
    let s = scope(); let j = job("a");
    let mut q = DurableScheduler::initialize(store, s.clone(), 0, 1).await.unwrap();
    q.register(&s, j.clone()).await.unwrap(); q.advance(10).await.unwrap();
    let l = q.claim(&s, "a", 10, "w", 50, &auth(&s, &j)).await.unwrap();
    q.start(&s, &l, &auth(&s, &j)).await.unwrap();
    let mut other = SqliteConnection::connect_with(&options).await.unwrap();
    let store2 = SqliteCheckpointStore::open(&mut other).await.unwrap();
    let mut second = DurableScheduler::restore(store2, s.clone(), 11).await.unwrap();
    assert_eq!(second.uncertain_leases(&s).unwrap(), vec![l.clone()]);
    assert_eq!(q.advance(12).await, Err(DurableError::Store(StoreFailure::Conflict)));
    drop(q);
    conn.close().await.unwrap();
    second.reconcile(&s, &l, Outcome::Failure, true).await.unwrap();
    drop(second); other.close().await.unwrap();
    let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
    assert!(matches!(SqliteCheckpointStore::install(&mut conn).await, Err(StoreFailure::Invalid)));
    let store = SqliteCheckpointStore::open(&mut conn).await.unwrap();
    let q = DurableScheduler::restore(store, s.clone(), 12).await.unwrap();
    assert_eq!(q.state(&s, "a", 10), Ok(State::Failed)); assert!(q.ready(&s).unwrap().is_empty());
}

#[cfg(feature = "scheduler-lab-sqlite")]
#[tokio::test]
async fn sqlite_adapter_refuses_non_lab_schema_and_overwrite() {
    use ai_agent_core::scheduler::durable::sqlite::SqliteCheckpointStore;
    use sqlx::{Connection, SqliteConnection};
    let mut conn = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    sqlx::query("CREATE TABLE product_fixture(id INTEGER)").execute(&mut conn).await.unwrap();
    assert!(matches!(SqliteCheckpointStore::install(&mut conn).await, Err(StoreFailure::Invalid)));
    assert!(matches!(SqliteCheckpointStore::open(&mut conn).await, Err(StoreFailure::Invalid)));
    let mut conn = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    let mut store = SqliteCheckpointStore::install(&mut conn).await.unwrap();
    store.compare_and_swap(None, b"first").await.unwrap();
    assert_eq!(store.compare_and_swap(None, b"other").await, Err(StoreFailure::Conflict));
    assert_eq!(store.compare_and_swap(Some(b"wrong"), b"other").await, Err(StoreFailure::Conflict));
    assert_eq!(store.load().await.unwrap(), Some(b"first".to_vec()));
}
