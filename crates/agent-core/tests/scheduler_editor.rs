#![cfg(feature = "scheduler-lab-operator")]
#![allow(clippy::unwrap_used)]
use ai_agent_core::scheduler::durable::{
    DurableError, DurableScheduler, StoreFailure,
    editor::{Edit, EditorSession},
    sqlite::SqliteCheckpointStore,
};
use ai_agent_core::scheduler::presentation::UiAction;
use ai_agent_core::scheduler::timeline::{CalendarDraft, GapChoice, OverlapChoice};
use ai_agent_core::scheduler::*;
use ai_domain::{OwnerId, ProjectId, WorkspaceId};
use ai_tool_broker::Scope;
use sqlx::{Connection, SqliteConnection};
fn scope() -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: Some(ProjectId::parse("p").unwrap()),
        conversation: None,
    }
}
fn job(id: &str, due: u64) -> Job {
    Job {
        id: id.into(),
        revision: [1; 32],
        policy: [2; 32],
        prompt: [3; 32],
        target: Target::Local {
            model: "local".into(),
        },
        context: Context::Snapshot([4; 32]),
        timezone: "UTC".into(),
        recurring: false,
        occurrences: vec![Occurrence {
            due_ms: due,
            latest_start_ms: due + 10,
        }],
        missed: Missed::Skip,
        expires_ms: due + 100,
        max_tokens: 100,
        max_runtime_ms: 100,
        cost: None,
        max_attempts: 1,
        retry_delay_ms: 1,
        notify_local: true,
    }
}
async fn init(conn: &mut SqliteConnection) -> SqliteCheckpointStore<'_> {
    let s = scope();
    let store = SqliteCheckpointStore::install(conn).await.unwrap();
    DurableScheduler::initialize(store, s, 0, 1)
        .await
        .unwrap()
        .into_store()
}
#[tokio::test]
async fn review_apply_pause_resume_cancel_and_reopen() {
    let mut conn = SqliteConnection::connect(":memory:").await.unwrap();
    let mut e = EditorSession::open(init(&mut conn).await, scope())
        .await
        .unwrap();
    let action = Edit::Register {
        job: job("a", 10),
        calendar: None,
    };
    let p = e.preview(&action).unwrap();
    assert_eq!(e.generation(), 1);
    assert_eq!(
        e.apply(&action, 1, &p.review_sha256, false).await,
        Err(DurableError::Scheduler(Error::Denied))
    );
    e.apply(&action, 1, &p.review_sha256, true).await.unwrap();
    assert!(e.apply(&action, 1, &p.review_sha256, true).await.is_err());
    for a in [
        UiAction::Pause,
        UiAction::Resume,
        UiAction::RequestCancel { due_ms: 10 },
    ] {
        let change = Edit::Control {
            job: "a".into(),
            revision: [1; 32],
            action: a,
        };
        let p = e.preview(&change).unwrap();
        e.apply(&change, p.generation, &p.review_sha256, true)
            .await
            .unwrap();
    }
    drop(e);
    let mut store = SqliteCheckpointStore::open(&mut conn).await.unwrap();
    let h = store
        .occurrence_history(&scope(), "a", 10, 0, 32)
        .await
        .unwrap();
    assert_eq!(h.records.last().unwrap().state, "Cancelled");
    assert_eq!(
        store.jobs(&scope(), None, 32).await.unwrap().records.len(),
        1
    );
}
#[tokio::test]
async fn replacement_preserves_terminal_and_starts_paused() {
    let mut conn = SqliteConnection::connect(":memory:").await.unwrap();
    let mut e = EditorSession::open(init(&mut conn).await, scope())
        .await
        .unwrap();
    let a = Edit::Register {
        job: job("old", 10),
        calendar: None,
    };
    let p = e.preview(&a).unwrap();
    e.apply(&a, p.generation, &p.review_sha256, true)
        .await
        .unwrap();
    let mut new = job("new", 20);
    new.revision = [9; 32];
    new.target = Target::Provider {
        model: "fixture".into(),
        account: "account".into(),
    };
    new.cost = Some(MoneyLimit {
        currency: "EUR".into(),
        micros: 100,
    });
    let action = Edit::Replace {
        old: "old".into(),
        expected_revision: [1; 32],
        job: new,
        calendar: None,
    };
    let p = e.preview(&action).unwrap();
    assert!(p.jobs.iter().any(|j| j.id == "new" && j.paused));
    assert!(
        p.jobs
            .iter()
            .any(|j| j.id == "old" && j.terminal.contains(&(10, State::Cancelled)))
    );
    e.apply(&action, p.generation, &p.review_sha256, true)
        .await
        .unwrap();
    drop(e);
    let mut store = SqliteCheckpointStore::open(&mut conn).await.unwrap();
    let j = store
        .revision(&scope(), "new", [9; 32])
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(j.target,Target::Provider{account,..} if account=="account"));
}
#[tokio::test]
async fn calendar_recurrence_and_wrong_scope() {
    let mut conn = SqliteConnection::connect(":memory:").await.unwrap();
    let mut e = EditorSession::open(init(&mut conn).await, scope())
        .await
        .unwrap();
    let mut j = job("rec", 10);
    j.expires_ms = 300_000_000;
    let a = Edit::Register {
        job: j,
        calendar: Some(CalendarDraft {
            start_local: "1970-01-02T00:00:00".into(),
            zone: "UTC".into(),
            rule: Some("FREQ=DAILY;COUNT=2".into()),
            gap: GapChoice::Skip,
            overlap: OverlapChoice::First,
            from_ms: 1,
            until_ms: 200_000_000,
            start_window_ms: 1000,
        }),
    };
    let p = e.preview(&a).unwrap();
    assert!(p.jobs[0].recurring);
    assert_eq!(p.jobs[0].pending.len(), 2);
    e.apply(&a, p.generation, &p.review_sha256, true)
        .await
        .unwrap();
    drop(e);
    let mut other = scope();
    other.project = None;
    let store = SqliteCheckpointStore::open(&mut conn).await.unwrap();
    assert!(matches!(
        EditorSession::open(store, other).await,
        Err(DurableError::Scheduler(Error::Scope))
    ));
}
#[tokio::test]
async fn active_lease_blocks_offline_editor() {
    let mut conn = SqliteConnection::connect(":memory:").await.unwrap();
    let store = init(&mut conn).await;
    let s = scope();
    let j = job("a", 10);
    let mut q = DurableScheduler::restore(store, s.clone(), 0)
        .await
        .unwrap();
    q.register(&s, j.clone()).await.unwrap();
    q.advance(10).await.unwrap();
    let auth = Authorization {
        scope: s.clone(),
        job: j.id.clone(),
        revision: j.revision,
        policy: j.policy,
        target: j.target,
        preapproved: true,
        valid_until_ms: 50,
    };
    q.claim(&s, "a", 10, "w", 10, &auth).await.unwrap();
    assert!(matches!(
        EditorSession::open(q.into_store(), s).await,
        Err(DurableError::Scheduler(Error::State))
    ));
}
