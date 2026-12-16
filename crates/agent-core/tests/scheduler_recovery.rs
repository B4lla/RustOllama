#![cfg(feature = "scheduler-lab-operator")]
#![allow(clippy::unwrap_used)]
use ai_agent_core::scheduler::durable::{
    DurableError, DurableScheduler,
    recovery::{Action, RecoverySession},
    sqlite::SqliteCheckpointStore,
};
use ai_agent_core::scheduler::*;
use ai_domain::{OwnerId, WorkspaceId};
use ai_tool_broker::Scope;
use sqlx::{Connection, SqliteConnection};
fn scope() -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: None,
        conversation: None,
    }
}
fn job() -> Job {
    Job {
        id: "j".into(),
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
            due_ms: 10,
            latest_start_ms: 20,
        }],
        missed: Missed::Skip,
        expires_ms: 100,
        max_tokens: 100,
        max_runtime_ms: 10,
        cost: None,
        max_attempts: 1,
        retry_delay_ms: 1,
        notify_local: true,
    }
}
async fn running(conn: &mut SqliteConnection) -> SqliteCheckpointStore<'_> {
    let s = scope();
    let j = job();
    let store = SqliteCheckpointStore::install(conn).await.unwrap();
    let mut q = DurableScheduler::initialize(store, s.clone(), 0, 1)
        .await
        .unwrap();
    q.register(&s, j.clone()).await.unwrap();
    q.advance(10).await.unwrap();
    let a = Authorization {
        scope: s.clone(),
        job: j.id.clone(),
        revision: j.revision,
        policy: j.policy,
        target: j.target,
        preapproved: true,
        valid_until_ms: 90,
    };
    let l = q.claim(&s, "j", 10, "local-probe", 20, &a).await.unwrap();
    q.start(&s, &l, &a).await.unwrap();
    q.into_store()
}
#[tokio::test]
async fn quarantine_then_review_result_requires_fresh_digest_and_explicit_release() {
    let mut c = SqliteConnection::connect(":memory:").await.unwrap();
    let mut q = RecoverySession::open(running(&mut c).await, scope())
        .await
        .unwrap();
    let h = "a".repeat(64);
    assert_eq!(q.attempt("j", 10).unwrap().state, State::Running);
    assert!(q.preview("j", 10, Action::AcceptResult, Some(&h)).is_err());
    let r = q.preview("j", 10, Action::Quarantine, Some(&h)).unwrap();
    assert_eq!(
        q.apply(
            "j",
            10,
            Action::Quarantine,
            Some(&h),
            &r.review_sha256,
            false
        )
        .await,
        Err(DurableError::Scheduler(Error::Denied))
    );
    q.apply(
        "j",
        10,
        Action::Quarantine,
        Some(&h),
        &r.review_sha256,
        true,
    )
    .await
    .unwrap();
    assert_eq!(q.attempt("j", 10).unwrap().state, State::Unknown);
    assert!(q.preview("j", 10, Action::Fail, Some(&h)).is_err());
    assert!(q.preview("j", 10, Action::AcceptResult, None).is_err());
    let review = q.preview("j", 10, Action::AcceptResult, Some(&h)).unwrap();
    assert!(
        q.apply(
            "j",
            10,
            Action::AcceptResult,
            Some(&"b".repeat(64)),
            &review.review_sha256,
            true
        )
        .await
        .is_err()
    );
    drop(q);
    let mut q = RecoverySession::open(SqliteCheckpointStore::open(&mut c).await.unwrap(), scope())
        .await
        .unwrap();
    q.apply(
        "j",
        10,
        Action::AcceptResult,
        Some(&h),
        &review.review_sha256,
        true,
    )
    .await
    .unwrap();
    let a = q.attempt("j", 10).unwrap();
    assert_eq!(a.state, State::Succeeded);
    assert!(!a.retained_lease);
    assert!(q.preview("j", 10, Action::AcceptResult, Some(&h)).is_err());
}
#[tokio::test]
async fn missing_result_can_fail_but_never_retry() {
    let mut c = SqliteConnection::connect(":memory:").await.unwrap();
    let mut q = RecoverySession::open(running(&mut c).await, scope())
        .await
        .unwrap();
    let r = q.preview("j", 10, Action::Quarantine, None).unwrap();
    q.apply("j", 10, Action::Quarantine, None, &r.review_sha256, true)
        .await
        .unwrap();
    let r = q.preview("j", 10, Action::Fail, None).unwrap();
    q.apply("j", 10, Action::Fail, None, &r.review_sha256, true)
        .await
        .unwrap();
    assert_eq!(q.attempt("j", 10).unwrap().state, State::Failed);
    drop(q);
    let q = DurableScheduler::restore(
        SqliteCheckpointStore::open(&mut c).await.unwrap(),
        scope(),
        11,
    )
    .await
    .unwrap();
    assert!(q.ready(&scope()).unwrap().is_empty());
}
