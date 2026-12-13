#![cfg(feature = "scheduler-lab-sqlite")]
#![allow(clippy::unwrap_used)]
use ai_agent_core::scheduler::{durable::sqlite::*, durable::*, presentation::Notice, *};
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
fn job(id: &str, enabled: bool) -> Job {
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
        notify_local: enabled,
    }
}

#[tokio::test]
async fn notices_are_opt_in_aggregated_and_pinned() {
    let s = scope();
    let mut conn = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    let store = SqliteCheckpointStore::install(&mut conn).await.unwrap();
    let mut q = DurableScheduler::initialize(store, s.clone(), 0, 1)
        .await
        .unwrap();
    q.register(&s, job("a", true)).await.unwrap();
    q.register(&s, job("b", true)).await.unwrap();
    q.register(&s, job("silent", false)).await.unwrap();
    let before = q.generation().unwrap();
    q.advance(111).await.unwrap();
    let through = q.generation().unwrap();
    let mut store = q.into_store();
    let p = store.notice_batch(&s, 0, before).await.unwrap();
    assert!(p.records.is_empty());
    let expected = vec![NoticeCount {
        generation: through,
        notice: Notice::Skipped,
        count: 2,
    }];
    let p = store.notice_batch(&s, before, through).await.unwrap();
    assert_eq!(p.records, expected);
    assert_eq!(p.scanned_through, through);
    assert!(
        store
            .notice_batch(&s, through, through)
            .await
            .unwrap()
            .records
            .is_empty()
    );
    let mut q = DurableScheduler::restore(store, s.clone(), 112)
        .await
        .unwrap();
    q.advance(113).await.unwrap();
    let latest = q.generation().unwrap();
    let mut store = q.into_store();
    assert_eq!(
        store
            .notice_batch(&s, before, through)
            .await
            .unwrap()
            .records,
        expected
    );
    assert!(
        store
            .notice_batch(&s, through, latest)
            .await
            .unwrap()
            .records
            .is_empty()
    );
}

#[tokio::test]
async fn empty_batches_advance_and_scope_and_bounds_fail_closed() {
    let s = scope();
    let mut conn = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    let store = SqliteCheckpointStore::install(&mut conn).await.unwrap();
    let mut q = DurableScheduler::initialize(store, s.clone(), 0, 1)
        .await
        .unwrap();
    for now in 1..=35 {
        q.advance(now).await.unwrap();
    }
    q.register(&s, job("a", true)).await.unwrap();
    q.cancel(&s, "a", 100).await.unwrap();
    let through = q.generation().unwrap();
    let mut store = q.into_store();
    let mut after = 0;
    let mut seen = Vec::new();
    while after < through {
        let p = store.notice_batch(&s, after, through).await.unwrap();
        assert!(p.scanned_through > after);
        assert!(p.scanned_through - after <= MAX_NOTICE_GENERATIONS);
        seen.extend(p.records);
        after = p.scanned_through;
    }
    assert_eq!(
        seen,
        vec![NoticeCount {
            generation: through,
            notice: Notice::Cancelled,
            count: 1
        }]
    );
    let mut wrong = s.clone();
    wrong.workspace = WorkspaceId::parse("wrong").unwrap();
    assert_eq!(
        store.notice_batch(&wrong, 0, through).await,
        Err(StoreFailure::Invalid)
    );
    assert_eq!(
        store.notice_batch(&s, 0, through + 1).await,
        Err(StoreFailure::Invalid)
    );
    assert_eq!(
        store.notice_batch(&s, through, through - 1).await,
        Err(StoreFailure::Invalid)
    );
    assert_eq!(
        store.notice_batch(&s, 0, 0).await,
        Err(StoreFailure::Invalid)
    );
}

#[tokio::test]
async fn initial_terminal_observation_is_not_a_transition() {
    let s = scope();
    let mut conn = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    let store = SqliteCheckpointStore::install(&mut conn).await.unwrap();
    let mut q = DurableScheduler::initialize(store, s.clone(), 111, 1)
        .await
        .unwrap();
    q.register(&s, job("already_missed", true)).await.unwrap();
    assert_eq!(q.state(&s, "already_missed", 100), Ok(State::Skipped));
    let g = q.generation().unwrap();
    let mut store = q.into_store();
    assert!(
        store
            .notice_batch(&s, 0, g)
            .await
            .unwrap()
            .records
            .is_empty()
    );
}
