#![cfg(feature = "scheduler-lab-sqlite")]
#![allow(clippy::unwrap_used)]
use ai_agent_core::scheduler::{durable::sqlite::*, durable::*, *};
use ai_domain::{OwnerId, WorkspaceId};
use ai_tool_broker::Scope;
use sqlx::{Connection, SqliteConnection};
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
        recurring: false,
        occurrences: vec![Occurrence {
            due_ms: 100,
            latest_start_ms: 110,
        }],
        missed: Missed::Skip,
        expires_ms: 1000,
        max_tokens: 10,
        max_runtime_ms: 100,
        cost: None,
        max_attempts: 2,
        retry_delay_ms: 1,
        notify_local: false,
    }
}
#[tokio::test]
async fn archive_prefix_is_pinned_and_digest_detects_corruption() {
    let s = scope();
    let mut conn = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    let store = SqliteCheckpointStore::install(&mut conn).await.unwrap();
    let mut q = DurableScheduler::initialize(store, s.clone(), 0, 1)
        .await
        .unwrap();
    q.register(&s, job("a")).await.unwrap();
    q.pause(&s, "a", true).await.unwrap();
    let mut store = q.into_store();
    let b = store.archive_boundary(&s).await.unwrap();
    let usage = store.journal_usage(&s).await.unwrap();
    let mut q = DurableScheduler::restore(store, s.clone(), 1)
        .await
        .unwrap();
    q.register(&s, job("b")).await.unwrap();
    let mut store = q.into_store();
    let mut after = None;
    let mut total = 0;
    let mut verifier = ArchiveVerifier::new(b.clone()).unwrap();
    for _ in 0..64 {
        let p = store.archive_page(&s, &b, after.as_ref(), 2).await.unwrap();
        assert!(p.verify_digest().unwrap());
        assert!(
            p.records
                .iter()
                .all(|r| r.key.generation <= b.through_generation)
        );
        let mut bad = p.clone();
        bad.page_sha256[0] ^= 1;
        assert!(!bad.verify_digest().unwrap());
        verifier.accept(&p).unwrap();
        assert_eq!(verifier.accept(&p), Err(StoreFailure::Invalid));
        total += p.records.len() as u64;
        after = p.next;
        if after.is_none() {
            break;
        }
    }
    assert!(after.is_none());
    assert!(verifier.complete());
    assert_eq!(total, usage.history_rows);
    assert_eq!(b.history_rows, usage.history_rows);
    assert_eq!(b.history_payload_bytes, usage.history_payload_bytes);
    let mut wrong = s.clone();
    wrong.workspace = WorkspaceId::parse("wrong").unwrap();
    assert_eq!(
        store.archive_page(&wrong, &b, None, 4).await,
        Err(StoreFailure::Invalid)
    );
    let mut bad = b.clone();
    bad.checkpoint_sha256[0] ^= 1;
    assert_eq!(
        store.archive_page(&s, &bad, None, 4).await,
        Err(StoreFailure::Invalid)
    );
}
#[tokio::test]
async fn soft_quota_rolls_back_admission_but_preserves_cancellation() {
    let s = scope();
    let mut conn = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    let store = SqliteCheckpointStore::install(&mut conn).await.unwrap();
    let mut q = DurableScheduler::initialize(store, s.clone(), 0, 1)
        .await
        .unwrap();
    q.register(&s, job("a")).await.unwrap();
    let mut store = q.into_store();
    store
        .set_admission_limits(AdmissionLimits {
            max_history_rows: 1,
            max_history_payload_bytes: 1,
        })
        .unwrap();
    let mut q = DurableScheduler::restore(store, s.clone(), 1)
        .await
        .unwrap();
    q.cancel(&s, "a", 100).await.unwrap();
    let g = q.generation().unwrap();
    assert_eq!(
        q.register(&s, job("b")).await,
        Err(DurableError::Store(StoreFailure::Quota))
    );
    assert_eq!(q.generation(), Err(DurableError::Poisoned));
    let mut store = q.into_store();
    let b = store.archive_boundary(&s).await.unwrap();
    assert_eq!(b.through_generation, g);
    let q = DurableScheduler::restore(store, s.clone(), 2)
        .await
        .unwrap();
    assert_eq!(q.state(&s, "a", 100), Ok(State::Cancelled));
    assert_eq!(
        q.state(&s, "b", 100),
        Err(DurableError::Scheduler(Error::Missing))
    );
}
#[tokio::test]
async fn archived_cursor_must_exist_and_page_limit_is_bounded() {
    let s = scope();
    let mut conn = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    let store = SqliteCheckpointStore::install(&mut conn).await.unwrap();
    let q = DurableScheduler::initialize(store, s.clone(), 0, 1)
        .await
        .unwrap();
    let mut store = q.into_store();
    let b = store.archive_boundary(&s).await.unwrap();
    let c = ArchiveCursor {
        generation: b.first_generation,
        kind: 5,
        job: "missing".into(),
        due_ms: -1,
        entity: "none".into(),
        attempt: 0,
    };
    assert_eq!(
        store.archive_page(&s, &b, Some(&c), 4).await,
        Err(StoreFailure::Invalid)
    );
    assert_eq!(
        store.archive_page(&s, &b, None, 65).await,
        Err(StoreFailure::Invalid)
    );
    assert_eq!(
        store.archive_page(&s, &b, None, 0).await,
        Err(StoreFailure::Invalid)
    );
    assert_eq!(
        store.set_admission_limits(AdmissionLimits {
            max_history_rows: 0,
            max_history_payload_bytes: 1
        }),
        Err(StoreFailure::Invalid)
    );
}

#[tokio::test]
async fn verifier_rejects_missing_prefix_wrong_totals_and_corrupt_page() {
    let s = scope();
    let mut conn = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    let store = SqliteCheckpointStore::install(&mut conn).await.unwrap();
    let mut q = DurableScheduler::initialize(store, s.clone(), 0, 1)
        .await
        .unwrap();
    q.register(&s, job("a")).await.unwrap();
    let mut store = q.into_store();
    let b = store.archive_boundary(&s).await.unwrap();
    let p = store.archive_page(&s, &b, None, 1).await.unwrap();
    let second = store
        .archive_page(&s, &b, p.next.as_ref(), 1)
        .await
        .unwrap();
    let mut verifier = ArchiveVerifier::new(b.clone()).unwrap();
    assert_eq!(verifier.accept(&second), Err(StoreFailure::Invalid));
    let mut corrupt = p.clone();
    corrupt.records[0].record.push(' ');
    assert_eq!(verifier.accept(&corrupt), Err(StoreFailure::Invalid));
    verifier.accept(&p).unwrap();
    assert!(!verifier.complete());
    verifier.accept(&second).unwrap();
    let mut wrong = b;
    wrong.history_rows += 1;
    assert_eq!(
        store.archive_page(&s, &wrong, None, 1).await,
        Err(StoreFailure::Invalid)
    );
}
