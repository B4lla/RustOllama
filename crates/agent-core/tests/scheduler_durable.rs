#![allow(clippy::unwrap_used)]
use ai_agent_core::scheduler::durable::*;
use ai_agent_core::scheduler::*;
use ai_domain::{OwnerId, ProjectId, WorkspaceId};
use ai_tool_broker::Scope;
use std::{cell::RefCell, rc::Rc};

fn scope() -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: Some(ProjectId::parse("p").unwrap()),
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
        context: Context::Snapshot([4; 32]),
        timezone: "Europe/Madrid".into(),
        recurring: false,
        occurrences: vec![Occurrence {
            due_ms: 10,
            latest_start_ms: 20,
        }],
        missed: Missed::Skip,
        expires_ms: 100,
        max_tokens: 1000,
        max_runtime_ms: 10,
        cost: None,
        max_attempts: 2,
        retry_delay_ms: 2,
        notify_local: false,
    }
}
fn auth(s: &Scope, j: &Job) -> Authorization {
    Authorization {
        scope: s.clone(),
        job: j.id.clone(),
        revision: j.revision,
        policy: j.policy,
        target: j.target.clone(),
        preapproved: true,
        valid_until_ms: 90,
    }
}
#[derive(Default)]
struct Memory {
    bytes: Option<Vec<u8>>,
    fail_after_commit: bool,
    stall_after_commit: bool,
}
#[derive(Clone, Default)]
struct Fixture(Rc<RefCell<Memory>>);
impl CheckpointStore for Fixture {
    async fn load(&mut self) -> Result<Option<Vec<u8>>, StoreFailure> {
        Ok(self.0.borrow().bytes.clone())
    }
    async fn compare_and_swap(
        &mut self,
        expected: Option<&[u8]>,
        replacement: &[u8],
    ) -> Result<(), StoreFailure> {
        let (fail, stall) = {
            let mut s = self.0.borrow_mut();
            if s.bytes.as_deref() != expected {
                return Err(StoreFailure::Conflict);
            }
            s.bytes = Some(replacement.to_vec());
            (s.fail_after_commit, s.stall_after_commit)
        };
        if stall {
            std::future::pending::<()>().await;
        }
        if fail {
            Err(StoreFailure::Unavailable)
        } else {
            Ok(())
        }
    }
}

#[tokio::test]
async fn restart_preserves_pause_retry_attempt_and_terminal_tombstone() {
    let s = scope();
    let j = job("a");
    let a = auth(&s, &j);
    let mut q = DurableScheduler::initialize(Fixture::default(), s.clone(), 0, 1)
        .await
        .unwrap();
    q.register(&s, j.clone()).await.unwrap();
    q.advance(10).await.unwrap();
    let l1 = q.claim(&s, "a", 10, "w", 50, &a).await.unwrap();
    q.reject_before_dispatch(&s, &l1).await.unwrap();
    q.pause(&s, "a", true).await.unwrap();
    let mut q = DurableScheduler::restore(q.into_store(), s.clone(), 12)
        .await
        .unwrap();
    assert!(q.ready(&s).unwrap().is_empty());
    q.pause(&s, "a", false).await.unwrap();
    let l2 = q.claim(&s, "a", 10, "w", 50, &a).await.unwrap();
    assert_eq!(l2.attempt, 2);
    assert_eq!(
        q.start(&s, &l1, &a).await,
        Err(DurableError::Scheduler(Error::Stale))
    );
    q.start(&s, &l2, &a).await.unwrap();
    q.reconcile(&s, &l2, Outcome::Success, true).await.unwrap();
    let mut q = DurableScheduler::restore(q.into_store(), s.clone(), 101)
        .await
        .unwrap();
    assert_eq!(q.state(&s, "a", 10), Ok(State::Succeeded));
    assert!(q.register(&s, j).await.is_err());
    assert!(q.ready(&s).unwrap().is_empty());
}

#[tokio::test]
async fn recovered_claim_holds_slot_and_exact_lease_until_release() {
    let s = scope();
    let j = job("a");
    let b = job("b");
    let mut q = DurableScheduler::initialize(Fixture::default(), s.clone(), 0, 1)
        .await
        .unwrap();
    q.register(&s, j.clone()).await.unwrap();
    q.register(&s, b.clone()).await.unwrap();
    q.advance(10).await.unwrap();
    let l = q.claim(&s, "a", 10, "w", 50, &auth(&s, &j)).await.unwrap();
    let mut q = DurableScheduler::restore(q.into_store(), s.clone(), 11)
        .await
        .unwrap();
    assert_eq!(q.uncertain_leases(&s).unwrap(), vec![l.clone()]);
    assert_eq!(q.state(&s, "a", 10), Ok(State::Unknown));
    assert_eq!(
        q.claim(&s, "b", 10, "other", 50, &auth(&s, &b)).await,
        Err(DurableError::Scheduler(Error::Limit))
    );
    assert_eq!(
        q.start(&s, &l, &auth(&s, &j)).await,
        Err(DurableError::Scheduler(Error::State))
    );
    let mut wrong = l.clone();
    wrong.worker = "wrong".into();
    assert_eq!(
        q.reconcile(&s, &wrong, Outcome::Failure, true).await,
        Err(DurableError::Scheduler(Error::Stale))
    );
    assert_eq!(
        q.reconcile(&s, &l, Outcome::Failure, false).await,
        Err(DurableError::Scheduler(Error::Denied))
    );
    q.reconcile(&s, &l, Outcome::Failure, true).await.unwrap();
    assert!(
        q.claim(&s, "b", 10, "other", 50, &auth(&s, &b))
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn clock_rollback_is_durable_and_wrong_scope_fails_closed() {
    let s = scope();
    let store = Fixture::default();
    let mut q = DurableScheduler::initialize(store.clone(), s.clone(), 0, 1)
        .await
        .unwrap();
    q.register(&s, job("a")).await.unwrap();
    q.advance(10).await.unwrap();
    assert_eq!(
        q.advance(9).await,
        Err(DurableError::Scheduler(Error::Clock))
    );
    let mut wrong = s.clone();
    wrong.project = None;
    assert!(matches!(
        DurableScheduler::restore(store.clone(), wrong, 10).await,
        Err(DurableError::Scheduler(Error::Scope))
    ));
    let mut q = DurableScheduler::restore(store, s.clone(), 8)
        .await
        .unwrap();
    assert_eq!(q.ready(&s), Err(DurableError::Scheduler(Error::Clock)));
    q.advance(10).await.unwrap();
    assert_eq!(q.ready(&s).unwrap(), vec![("a".into(), 10)]);
}

#[tokio::test]
async fn stale_writer_and_commit_without_ack_poison_the_live_instance() {
    let s = scope();
    let store = Fixture::default();
    let j = job("a");
    let mut old = DurableScheduler::initialize(store.clone(), s.clone(), 0, 1)
        .await
        .unwrap();
    old.register(&s, j.clone()).await.unwrap();
    let mut q = DurableScheduler::restore(store.clone(), s.clone(), 10)
        .await
        .unwrap();
    assert_eq!(
        old.advance(10).await,
        Err(DurableError::Store(StoreFailure::Conflict))
    );
    assert_eq!(old.ready(&s), Err(DurableError::Poisoned));
    store.0.borrow_mut().fail_after_commit = true;
    assert_eq!(
        q.claim(&s, "a", 10, "w", 50, &auth(&s, &j)).await,
        Err(DurableError::Store(StoreFailure::Unavailable))
    );
    assert_eq!(q.ready(&s), Err(DurableError::Poisoned));
    store.0.borrow_mut().fail_after_commit = false;
    let q = DurableScheduler::restore(store, s.clone(), 11)
        .await
        .unwrap();
    assert_eq!(q.state(&s, "a", 10), Ok(State::Unknown));
    assert_eq!(q.uncertain_leases(&s).unwrap().len(), 1);
}

#[tokio::test]
async fn dropped_transition_future_does_not_allow_stale_dispatch() {
    let s = scope();
    let store = Fixture::default();
    let j = job("a");
    let mut q = DurableScheduler::initialize(store.clone(), s.clone(), 0, 1)
        .await
        .unwrap();
    q.register(&s, j.clone()).await.unwrap();
    q.advance(10).await.unwrap();
    store.0.borrow_mut().stall_after_commit = true;
    let a = auth(&s, &j);
    assert!(
        tokio::time::timeout(
            std::time::Duration::from_millis(5),
            q.claim(&s, "a", 10, "w", 50, &a)
        )
        .await
        .is_err()
    );
    assert_eq!(q.state(&s, "a", 10), Err(DurableError::Poisoned));
    store.0.borrow_mut().stall_after_commit = false;
    let q = DurableScheduler::restore(store, s.clone(), 11)
        .await
        .unwrap();
    assert_eq!(q.state(&s, "a", 10), Ok(State::Unknown));
}

#[tokio::test]
async fn malformed_version_duplicate_and_forged_lease_are_rejected() {
    let s = scope();
    let store = Fixture::default();
    let j = job("a");
    let mut q = DurableScheduler::initialize(store.clone(), s.clone(), 0, 1)
        .await
        .unwrap();
    q.register(&s, j.clone()).await.unwrap();
    q.advance(10).await.unwrap();
    q.claim(&s, "a", 10, "w", 50, &auth(&s, &j)).await.unwrap();
    let original = store.0.borrow().bytes.clone().unwrap();
    let base: serde_json::Value = serde_json::from_slice(&original).unwrap();
    for variant in 0..5 {
        let mut v = base.clone();
        match variant {
            0 => v["version"] = 2.into(),
            1 => {
                let first = v["jobs"][0].clone();
                v["jobs"].as_array_mut().unwrap().push(first);
            }
            2 => v["jobs"][0]["records"][0]["lease"]["attempt"] = 2.into(),
            3 => v["jobs"][0]["records"][0]["occurrence"]["due_ms"] = 11.into(),
            _ => v["unexpected"] = true.into(),
        }
        store.0.borrow_mut().bytes = Some(serde_json::to_vec(&v).unwrap());
        assert!(matches!(
            DurableScheduler::restore(store.clone(), s.clone(), 11).await,
            Err(DurableError::InvalidCheckpoint)
        ));
    }
    store.0.borrow_mut().bytes = Some(vec![0; MAX_CHECKPOINT_BYTES + 1]);
    assert!(matches!(
        DurableScheduler::restore(store, s, 11).await,
        Err(DurableError::TooLarge)
    ));
}

#[cfg(feature = "scheduler-lab-sqlite")]
#[tokio::test]
async fn sqlite_reopen_and_conflict_with_two_connections() {
    use ai_agent_core::scheduler::durable::sqlite::SqliteCheckpointStore;
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    let d = tempfile::tempdir().unwrap();
    let options = SqliteConnectOptions::new()
        .filename(d.path().join("lab.sqlite3"))
        .create_if_missing(true);
    let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
    let store = SqliteCheckpointStore::install(&mut conn).await.unwrap();
    let s = scope();
    let j = job("a");
    let mut q = DurableScheduler::initialize(store, s.clone(), 0, 1)
        .await
        .unwrap();
    q.register(&s, j.clone()).await.unwrap();
    q.advance(10).await.unwrap();
    let l = q.claim(&s, "a", 10, "w", 50, &auth(&s, &j)).await.unwrap();
    q.start(&s, &l, &auth(&s, &j)).await.unwrap();
    let mut other = SqliteConnection::connect_with(&options).await.unwrap();
    let store2 = SqliteCheckpointStore::open(&mut other).await.unwrap();
    let mut second = DurableScheduler::restore(store2, s.clone(), 11)
        .await
        .unwrap();
    assert_eq!(second.uncertain_leases(&s).unwrap(), vec![l.clone()]);
    assert_eq!(
        q.advance(12).await,
        Err(DurableError::Store(StoreFailure::Conflict))
    );
    drop(q);
    conn.close().await.unwrap();
    second
        .reconcile(&s, &l, Outcome::Failure, true)
        .await
        .unwrap();
    drop(second);
    other.close().await.unwrap();
    let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
    assert!(matches!(
        SqliteCheckpointStore::install(&mut conn).await,
        Err(StoreFailure::Invalid)
    ));
    let store = SqliteCheckpointStore::open(&mut conn).await.unwrap();
    let q = DurableScheduler::restore(store, s.clone(), 12)
        .await
        .unwrap();
    assert_eq!(q.state(&s, "a", 10), Ok(State::Failed));
    assert!(q.ready(&s).unwrap().is_empty());
}

#[cfg(feature = "scheduler-lab-sqlite")]
#[tokio::test]
async fn sqlite_adapter_refuses_non_lab_schema_and_overwrite() {
    use ai_agent_core::scheduler::durable::sqlite::SqliteCheckpointStore;
    use sqlx::{Connection, SqliteConnection};
    let mut conn = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    sqlx::query("CREATE TABLE product_fixture(id INTEGER)")
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(matches!(
        SqliteCheckpointStore::install(&mut conn).await,
        Err(StoreFailure::Invalid)
    ));
    assert!(matches!(
        SqliteCheckpointStore::open(&mut conn).await,
        Err(StoreFailure::Invalid)
    ));
    let mut conn = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    let store = SqliteCheckpointStore::install(&mut conn).await.unwrap();
    let q = DurableScheduler::initialize(store, scope(), 0, 1)
        .await
        .unwrap();
    let mut store = q.into_store();
    let first = store.load().await.unwrap().unwrap();
    assert_eq!(
        store.compare_and_swap(None, &first).await,
        Err(StoreFailure::Conflict)
    );
    assert_eq!(
        store.compare_and_swap(Some(b"wrong"), &first).await,
        Err(StoreFailure::Conflict)
    );
    assert_eq!(
        store.compare_and_swap(Some(&first), b"malformed").await,
        Err(StoreFailure::Invalid)
    );
    assert_eq!(store.load().await.unwrap(), Some(first));
}

#[cfg(feature = "scheduler-lab-sqlite")]
#[tokio::test]
async fn normalized_journal_records_retry_pause_rejection_and_recovery() {
    use ai_agent_core::scheduler::durable::sqlite::SqliteCheckpointStore;
    use sqlx::{Connection, SqliteConnection};
    let mut conn = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    let store = SqliteCheckpointStore::install(&mut conn).await.unwrap();
    let s = scope();
    let j = job("a");
    let a = auth(&s, &j);
    let mut q = DurableScheduler::initialize(store, s.clone(), 0, 1)
        .await
        .unwrap();
    q.register(&s, j.clone()).await.unwrap();
    q.advance(10).await.unwrap();
    let l1 = q.claim(&s, "a", 10, "w1", 50, &a).await.unwrap();
    q.reject_before_dispatch(&s, &l1).await.unwrap();
    q.pause(&s, "a", true).await.unwrap();
    q.pause(&s, "a", false).await.unwrap();
    q.advance(12).await.unwrap();
    let l2 = q.claim(&s, "a", 10, "w2", 50, &a).await.unwrap();
    assert_eq!(
        q.start(&s, &l1, &a).await,
        Err(DurableError::Scheduler(Error::Stale))
    );
    q.start(&s, &l2, &a).await.unwrap();
    let mut q = DurableScheduler::restore(q.into_store(), s.clone(), 13)
        .await
        .unwrap();
    q.reconcile(&s, &l2, Outcome::Success, true).await.unwrap();
    let mut store = q.into_store();
    let first = store.history(&s, 0, 3).await.unwrap();
    assert_eq!(
        first
            .records
            .iter()
            .map(|e| e.operation.as_str())
            .collect::<Vec<_>>(),
        vec!["initialize", "register", "advance"]
    );
    assert_eq!(first.next, Some(3));
    let rest = store.history(&s, 3, 64).await.unwrap();
    assert!(
        rest.records
            .iter()
            .any(|e| e.rejection.as_deref() == Some("stale"))
    );
    assert_eq!(rest.records.last().unwrap().operation, "reconcile");
    let history = store.occurrence_history(&s, "a", 10, 0, 64).await.unwrap();
    assert_eq!(
        history
            .records
            .iter()
            .map(|e| (e.state.as_str(), e.attempt))
            .collect::<Vec<_>>(),
        vec![
            ("Pending", 0),
            ("Claimed", 1),
            ("Pending", 1),
            ("Claimed", 2),
            ("Running", 2),
            ("Unknown", 2),
            ("Succeeded", 2)
        ]
    );
    let attempts = store.attempts(&s, "a", 10).await.unwrap();
    assert_eq!(
        attempts
            .iter()
            .map(|a| (a.attempt, a.worker.as_deref(), a.baseline))
            .collect::<Vec<_>>(),
        vec![(1, Some("w1"), false), (2, Some("w2"), false)]
    );
    let mut wrong = s.clone();
    wrong.project = None;
    assert_eq!(
        store.history(&wrong, 0, 10).await,
        Err(StoreFailure::Invalid)
    );
    assert_eq!(store.history(&s, 0, 65).await, Err(StoreFailure::Invalid));
    drop(store);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM scheduler_lab_job_event")
        .fetch_one(&mut conn)
        .await
        .unwrap();
    assert_eq!(count, 3);
}

#[cfg(feature = "scheduler-lab-sqlite")]
#[tokio::test]
async fn v1_upgrade_baseline_does_not_invent_prior_attempts() {
    use ai_agent_core::scheduler::durable::sqlite::SqliteCheckpointStore;
    use sqlx::{Connection, SqliteConnection};
    let s = scope();
    let j = job("a");
    let a = auth(&s, &j);
    let mut q = DurableScheduler::initialize(Fixture::default(), s.clone(), 0, 1)
        .await
        .unwrap();
    q.register(&s, j).await.unwrap();
    q.advance(10).await.unwrap();
    let l = q.claim(&s, "a", 10, "old", 50, &a).await.unwrap();
    q.reject_before_dispatch(&s, &l).await.unwrap();
    q.advance(12).await.unwrap();
    let l2 = q.claim(&s, "a", 10, "new", 50, &a).await.unwrap();
    let generation = q.generation().unwrap();
    let mut fixture = q.into_store();
    let bytes = fixture.load().await.unwrap().unwrap();
    let mut conn = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    sqlx::raw_sql(include_str!("../../persistence/labs/f16/checkpoint.sql"))
        .execute(&mut conn)
        .await
        .unwrap();
    sqlx::query("INSERT INTO scheduler_lab_checkpoint VALUES(1,?)")
        .bind(&bytes)
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(matches!(
        SqliteCheckpointStore::open(&mut conn).await,
        Err(StoreFailure::Invalid)
    ));
    let mut wrong = s.clone();
    wrong.project = None;
    assert!(matches!(
        SqliteCheckpointStore::upgrade(&mut conn, &wrong).await,
        Err(StoreFailure::Invalid)
    ));
    let version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&mut conn)
        .await
        .unwrap();
    assert_eq!(version, 1);
    let mut store = SqliteCheckpointStore::upgrade(&mut conn, &s).await.unwrap();
    let h = store.history(&s, 0, 64).await.unwrap();
    assert_eq!(h.records.len(), 1);
    assert_eq!(h.records[0].source, "baseline");
    assert_eq!(h.records[0].generation, generation);
    let attempts = store.attempts(&s, "a", 10).await.unwrap();
    assert_eq!(attempts.len(), 1);
    assert_eq!(attempts[0].attempt, 2);
    assert!(attempts[0].baseline);
    let q = DurableScheduler::restore(store, s.clone(), 13)
        .await
        .unwrap();
    assert_eq!(q.uncertain_leases(&s).unwrap(), vec![l2]);
}

#[cfg(feature = "scheduler-lab-sqlite")]
#[tokio::test]
async fn projection_corruption_and_mutated_revision_fail_closed() {
    use ai_agent_core::scheduler::durable::sqlite::SqliteCheckpointStore;
    use sqlx::{Connection, SqliteConnection};
    let s = scope();
    let mut conn = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    let store = SqliteCheckpointStore::install(&mut conn).await.unwrap();
    let mut q = DurableScheduler::initialize(store, s.clone(), 0, 1)
        .await
        .unwrap();
    q.register(&s, job("a")).await.unwrap();
    let mut store = q.into_store();
    let old = store.load().await.unwrap().unwrap();
    let mut changed: serde_json::Value = serde_json::from_slice(&old).unwrap();
    let generation = changed["generation"].as_u64().unwrap();
    changed["generation"] = (generation + 1).into();
    changed["jobs"][0]["job"]["revision"] = serde_json::to_value([9_u8; 32]).unwrap();
    assert_eq!(
        store
            .compare_and_swap(Some(&old), &serde_json::to_vec(&changed).unwrap())
            .await,
        Err(StoreFailure::Invalid)
    );
    assert_eq!(store.load().await.unwrap(), Some(old));
    drop(store);
    assert!(
        sqlx::query("DELETE FROM scheduler_lab_generation")
            .execute(&mut conn)
            .await
            .is_err()
    );
    sqlx::query("UPDATE scheduler_lab_job SET paused=1")
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(matches!(
        SqliteCheckpointStore::open(&mut conn).await,
        Err(StoreFailure::Invalid)
    ));
}

#[cfg(feature = "scheduler-lab-sqlite")]
#[tokio::test]
async fn inventory_pages_and_revision_lookup_preserve_exact_scope_and_due_zero() {
    use ai_agent_core::scheduler::durable::sqlite::SqliteCheckpointStore;
    use sqlx::{Connection, SqliteConnection};
    let mut conn = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    let store = SqliteCheckpointStore::install(&mut conn).await.unwrap();
    let s = scope();
    let mut j = job("a");
    j.recurring = true;
    j.occurrences.insert(
        0,
        Occurrence {
            due_ms: 0,
            latest_start_ms: 5,
        },
    );
    let mut q = DurableScheduler::initialize(store, s.clone(), 0, 1)
        .await
        .unwrap();
    q.register(&s, job("b")).await.unwrap();
    q.register(&s, j.clone()).await.unwrap();
    q.pause(&s, "a", true).await.unwrap();
    let mut store = q.into_store();
    let p = store.jobs(&s, None, 1).await.unwrap();
    assert_eq!(p.records[0].job_id, "a");
    assert_eq!(p.records[0].occurrences, 2);
    assert!(p.records[0].paused);
    assert_eq!(p.next.as_deref(), Some("a"));
    let p = store.jobs(&s, p.next.as_deref(), 1).await.unwrap();
    assert_eq!(p.records[0].job_id, "b");
    assert!(p.next.is_none());
    let p = store.occurrences(&s, "a", None, 1).await.unwrap();
    assert_eq!(p.records[0].due_ms, 0);
    assert_eq!(p.next, Some(0));
    let p = store.occurrences(&s, "a", p.next, 1).await.unwrap();
    assert_eq!(p.records[0].due_ms, 10);
    assert!(p.next.is_none());
    let rev = store.revision(&s, "a", j.revision).await.unwrap().unwrap();
    assert_eq!(rev.prompt, j.prompt);
    assert_eq!(rev.occurrences, j.occurrences);
    assert!(store.revision(&s, "a", [9; 32]).await.unwrap().is_none());
    let h = store.pause_history(&s, "a", 0, 64).await.unwrap();
    assert_eq!(
        h.records.iter().map(|e| e.paused).collect::<Vec<_>>(),
        vec![false, true]
    );
    let mut wrong = s.clone();
    wrong.project = None;
    assert_eq!(
        store.jobs(&wrong, None, 1).await,
        Err(StoreFailure::Invalid)
    );
}
