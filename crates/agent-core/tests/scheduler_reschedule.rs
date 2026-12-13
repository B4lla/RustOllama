#![allow(clippy::unwrap_used)]
use ai_agent_core::scheduler::*;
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
fn job(id: &str, rev: u8) -> Job {
    Job {
        id: id.into(),
        revision: [rev; 32],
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
                due_ms: 10,
                latest_start_ms: 12,
            },
            Occurrence {
                due_ms: 30,
                latest_start_ms: 32,
            },
        ],
        missed: Missed::RunOnceWithin { grace_ms: 5 },
        expires_ms: 100,
        max_tokens: 10,
        max_runtime_ms: 10,
        cost: None,
        max_attempts: 2,
        retry_delay_ms: 1,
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
#[test]
fn explicit_grace_boundary_and_wakeup() {
    let s = scope();
    let mut q = Scheduler::new(s.clone(), 0, 1).unwrap();
    let j = job("a", 1);
    q.register(&s, j.clone()).unwrap();
    q.advance(15).unwrap();
    assert_eq!(q.ready(&s).unwrap(), vec![("a".into(), 10)]);
    assert_eq!(q.next_wakeup(&s), Ok(Some(16)));
    q.advance(16).unwrap();
    assert_eq!(q.state(&s, "a", 10), Ok(State::Skipped));
    q.advance(35).unwrap();
    assert_eq!(q.ready(&s).unwrap(), vec![("a".into(), 30)]);
    q.advance(36).unwrap();
    assert_eq!(q.state(&s, "a", 30), Ok(State::Skipped));
}
#[test]
fn coalesces_only_latest_and_denies_late_start() {
    let s = scope();
    let mut q = Scheduler::new(s.clone(), 0, 1).unwrap();
    let mut j = job("a", 1);
    j.missed = Missed::RunOnceWithin { grace_ms: 40 };
    q.register(&s, j.clone()).unwrap();
    q.advance(10).unwrap();
    let lease = q.claim(&s, "a", 10, "w", 80, &auth(&s, &j)).unwrap();
    q.advance(30).unwrap();
    assert_eq!(q.start(&s, &lease, &auth(&s, &j)), Err(Error::Denied));
    q.reject_before_dispatch(&s, &lease).unwrap();
    assert_eq!(q.state(&s, "a", 10), Ok(State::Failed));
    assert_eq!(q.ready(&s).unwrap(), vec![("a".into(), 30)]);
}
#[test]
fn pause_does_not_extend_grace_and_zero_grace_rejected() {
    let s = scope();
    let mut q = Scheduler::new(s.clone(), 0, 1).unwrap();
    let mut j = job("a", 1);
    j.missed = Missed::RunOnceWithin { grace_ms: 0 };
    assert_eq!(q.register(&s, j.clone()), Err(Error::Invalid));
    j.missed = Missed::RunOnceWithin { grace_ms: 5 };
    q.register(&s, j).unwrap();
    q.pause(&s, "a", true).unwrap();
    q.advance(16).unwrap();
    q.pause(&s, "a", false).unwrap();
    assert_eq!(q.state(&s, "a", 10), Ok(State::Skipped));
    assert!(q.ready(&s).unwrap().is_empty());
}
#[test]
fn replacement_is_atomic_new_id_paused_old_terminal_retained() {
    let s = scope();
    let mut q = Scheduler::new(s.clone(), 0, 1).unwrap();
    let a = job("a", 1);
    q.register(&s, a.clone()).unwrap();
    q.cancel(&s, "a", 10).unwrap();
    let mut b = job("b", 4);
    b.occurrences = vec![Occurrence {
        due_ms: 40,
        latest_start_ms: 42,
    }];
    let p = q.preview_replacement(&s, "a", a.revision, &b).unwrap();
    assert_eq!(p.cancel_pending, vec![30]);
    assert_eq!(p.retain_terminal, vec![10]);
    assert_eq!(q.state(&s, "a", 30), Ok(State::Pending));
    assert_eq!(
        q.replace_pending(&s, "a", [9; 32], b.clone()),
        Err(Error::Stale)
    );
    assert_eq!(
        q.replace_pending(&s, "a", a.revision, b.clone()).unwrap(),
        p
    );
    assert_eq!(q.state(&s, "a", 30), Ok(State::Cancelled));
    assert_eq!(q.state(&s, "a", 10), Ok(State::Cancelled));
    q.advance(40).unwrap();
    assert!(q.ready(&s).unwrap().is_empty());
    q.pause(&s, "b", false).unwrap();
    assert_eq!(q.ready(&s).unwrap(), vec![("b".into(), 40)]);
    assert_eq!(
        q.claim(&s, "b", 40, "w", 10, &auth(&s, &a)),
        Err(Error::Denied)
    );
    assert!(q.claim(&s, "b", 40, "w", 10, &auth(&s, &b)).is_ok());
}
#[test]
fn refuses_active_unknown_duplicate_terminal_date_and_wrong_scope() {
    let s = scope();
    let mut q = Scheduler::new(s.clone(), 0, 1).unwrap();
    let a = job("a", 1);
    let mut b = job("b", 4);
    q.register(&s, a.clone()).unwrap();
    q.cancel(&s, "a", 30).unwrap();
    assert_eq!(
        q.preview_replacement(&s, "a", a.revision, &b),
        Err(Error::State)
    );
    b.occurrences = vec![Occurrence {
        due_ms: 40,
        latest_start_ms: 42,
    }];
    let mut wrong = s.clone();
    wrong.workspace = WorkspaceId::parse("other").unwrap();
    assert_eq!(
        q.preview_replacement(&wrong, "a", a.revision, &b),
        Err(Error::Scope)
    );
    q.advance(10).unwrap();
    q.claim(&s, "a", 10, "w", 50, &auth(&s, &a)).unwrap();
    assert_eq!(
        q.replace_pending(&s, "a", a.revision, b.clone()),
        Err(Error::State)
    );
    q.recover(&s).unwrap();
    assert_eq!(q.replace_pending(&s, "a", a.revision, b), Err(Error::State));
    assert_eq!(q.state(&s, "a", 10), Ok(State::Unknown));
}

#[cfg(feature = "scheduler-lab-sqlite")]
#[tokio::test]
async fn replacement_persists_both_sides_in_one_generation() {
    use ai_agent_core::scheduler::durable::DurableScheduler;
    use ai_agent_core::scheduler::durable::sqlite::SqliteCheckpointStore;
    use sqlx::{Connection, SqliteConnection};
    let mut conn = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    let store = SqliteCheckpointStore::install(&mut conn).await.unwrap();
    let s = scope();
    let a = job("a", 1);
    let mut b = job("b", 4);
    b.occurrences = vec![Occurrence {
        due_ms: 40,
        latest_start_ms: 42,
    }];
    let mut q = DurableScheduler::initialize(store, s.clone(), 0, 1)
        .await
        .unwrap();
    q.register(&s, a.clone()).await.unwrap();
    q.cancel(&s, "a", 10).await.unwrap();
    q.replace_pending(&s, "a", a.revision, b.clone())
        .await
        .unwrap();
    let generation = q.generation().unwrap();
    let mut store = q.into_store();
    let a_history = store.occurrence_history(&s, "a", 30, 0, 64).await.unwrap();
    let b_history = store.occurrence_history(&s, "b", 40, 0, 64).await.unwrap();
    assert_eq!(a_history.records.last().unwrap().generation, generation);
    assert_eq!(b_history.records.last().unwrap().generation, generation);
    let jobs = store.jobs(&s, None, 16).await.unwrap();
    assert!(jobs.records.iter().all(|j| j.paused));
    let mut q = DurableScheduler::restore(store, s.clone(), 40)
        .await
        .unwrap();
    assert_eq!(q.state(&s, "a", 30), Ok(State::Cancelled));
    assert!(q.ready(&s).unwrap().is_empty());
    q.pause(&s, "b", false).await.unwrap();
    assert_eq!(q.ready(&s).unwrap(), vec![("b".into(), 40)]);
}
