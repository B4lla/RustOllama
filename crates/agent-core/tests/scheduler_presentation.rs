#![allow(clippy::unwrap_used)]
use ai_agent_core::scheduler::{coordinator::*, durable::*, presentation::*, *};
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
fn job(id: &str, due: u64) -> Job {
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
            due_ms: due,
            latest_start_ms: due + 10,
        }],
        missed: Missed::Skip,
        expires_ms: 1000,
        max_tokens: 10,
        max_runtime_ms: 100,
        cost: None,
        max_attempts: 2,
        retry_delay_ms: 1,
        notify_local: true,
    }
}
#[test]
fn lists_scope_filter_and_stable_calendar_pages() {
    let s = scope();
    let mut q = Scheduler::new(s.clone(), 0, 1).unwrap();
    for (id, due) in [("c", 10), ("a", 10), ("b", 20)] {
        q.register(&s, job(id, due)).unwrap();
    }
    let p = q.ui_jobs(&s, Filter::All, None, 2, None).unwrap();
    assert_eq!(
        p.rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
        vec!["a", "b"]
    );
    assert_eq!(
        q.ui_jobs(&s, Filter::All, p.next.as_deref(), 2, None)
            .unwrap()
            .rows[0]
            .id,
        "c"
    );
    q.pause(&s, "a", true).unwrap();
    assert_eq!(
        q.ui_jobs(&s, Filter::Paused, None, 32, None)
            .unwrap()
            .rows
            .len(),
        1
    );
    let p = q.ui_calendar(&s, 10, 20, None, 1).unwrap();
    assert_eq!(p.rows[0].job, "a");
    let p = q.ui_calendar(&s, 10, 20, p.next.as_ref(), 1).unwrap();
    assert_eq!(p.rows[0].job, "c");
    assert!(p.next.is_none());
    let mut wrong = s.clone();
    wrong.workspace = WorkspaceId::parse("wrong").unwrap();
    assert_eq!(
        q.ui_jobs(&wrong, Filter::All, None, 32, None),
        Err(Error::Scope)
    );
    assert_eq!(q.ui_calendar(&s, 0, 20, None, 33), Err(Error::Limit));
}
#[test]
fn worker_availability_is_not_authorization_and_stale_inventory_rejected() {
    let s = scope();
    let mut q = Scheduler::new(s.clone(), 0, 1).unwrap();
    q.register(&s, job("a", 10)).unwrap();
    let mut i = Inventory {
        wall_ms: 0,
        broker_online: true,
        interactive_waiting: false,
        workers: vec![Worker {
            id: "w".into(),
            session: "session".into(),
            monotonic_ms: 0,
            availability: Availability::Offline,
            preference: 0,
            targets: vec![Target::Local {
                model: "fixture".into(),
            }],
        }],
        offers: vec![],
    };
    let d = q.ui_detail(&s, "a", None, 32, Some(&i)).unwrap();
    assert_eq!(d.job.worker, WorkerStatus::Offline);
    assert_eq!(d.job.permission, PermissionStatus::NotConfigured);
    i.workers[0].availability = Availability::Idle;
    assert_eq!(
        q.ui_detail(&s, "a", None, 32, Some(&i)).unwrap().job.worker,
        WorkerStatus::Available
    );
    i.wall_ms = 1;
    assert_eq!(q.ui_detail(&s, "a", None, 32, Some(&i)), Err(Error::Stale));
}
#[test]
fn notice_is_opt_in_generic_and_terminal_not_repeated() {
    assert_eq!(notice(false, State::Running, State::Succeeded), None);
    assert_eq!(notice(true, State::Succeeded, State::Succeeded), None);
    assert_eq!(
        notice(true, State::Running, State::Unknown),
        Some(Notice::NeedsReview)
    );
    assert_eq!(Notice::NeedsReview.text(), "A scheduled task needs review.");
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
async fn review_requires_confirmation_revision_and_generation() {
    let s = scope();
    let j = job("a", 10);
    let mut q = DurableScheduler::initialize(Memory::default(), s.clone(), 0, 1)
        .await
        .unwrap();
    q.register(&s, j.clone()).await.unwrap();
    let r = q.ui_review(&s, "a", j.revision, UiAction::Pause).unwrap();
    assert_eq!(
        q.ui_apply_review(&s, &r, false).await,
        Err(DurableError::Scheduler(Error::Denied))
    );
    q.advance(1).await.unwrap();
    assert_eq!(
        q.ui_apply_review(&s, &r, true).await,
        Err(DurableError::Scheduler(Error::Stale))
    );
    let r = q.ui_review(&s, "a", j.revision, UiAction::Pause).unwrap();
    q.ui_apply_review(&s, &r, true).await.unwrap();
    let r = q
        .ui_review(&s, "a", j.revision, UiAction::RequestCancel { due_ms: 10 })
        .unwrap();
    let mut forged = r.clone();
    forged.value.effect = ActionEffect::RequestWorkerCancellation;
    assert_eq!(
        q.ui_apply_review(&s, &forged, true).await,
        Err(DurableError::Scheduler(Error::Stale))
    );
    q.ui_apply_review(&s, &r, true).await.unwrap();
    assert_eq!(q.state(&s, "a", 10), Ok(State::Cancelled));
}
#[cfg(feature = "scheduler-lab-calendar")]
mod editor_tests {
    use super::*;
    use ai_agent_core::scheduler::{
        presentation::editor::*,
        timeline::{GapChoice, OverlapChoice},
    };
    use chrono::DateTime;
    fn ms(s: &str) -> u64 {
        DateTime::parse_from_rfc3339(s).unwrap().timestamp_millis() as u64
    }
    fn form() -> Form {
        Form {
            start_local: "2026-03-28T02:30:00".into(),
            zone: "Europe/Madrid".into(),
            repeat: Repeat::Daily { every: 1 },
            end: End::Count(3),
            gap: GapChoice::Skip,
            overlap: OverlapChoice::First,
            context: ContextMode::Snapshot,
            missed: Missed::Skip,
            from_ms: ms("2026-03-28T00:00:00Z"),
            through_ms: ms("2026-04-04T00:00:00Z"),
            expires_ms: ms("2026-04-05T00:00:00Z"),
            start_window_ms: 1000,
            notify_local: false,
        }
    }
    #[test]
    fn madrid_preview_preserves_dst_and_explicit_context() {
        let f = form();
        let p = f.preview(10).unwrap();
        assert_eq!(p.rows.len(), 3);
        assert_eq!(p.gaps_skipped, 1);
        assert_eq!(p.context, ContextMode::Snapshot);
        assert!(p.requires_permission_review);
        assert_eq!(p.rows[1].offset_seconds, 7200);
        assert_eq!(f.calendar_draft().unwrap().rule, p.rrule);
        let review = f.draft_review().unwrap();
        assert_eq!(review.context, ContextMode::Snapshot);
        assert!(!review.notify_local);
    }
    #[test]
    fn empty_pending_calendar_needs_coverage_not_finished() {
        let s = scope();
        let mut f = form();
        f.through_ms = ms("2026-03-29T00:00:00Z");
        let mut j = job("calendar", 10);
        j.expires_ms = f.expires_ms;
        let mut q = Scheduler::new(s.clone(), f.from_ms - 1, 1).unwrap();
        q.register_calendar(&s, j, f.calendar_draft().unwrap(), Missed::Skip)
            .unwrap();
        q.advance(f.through_ms).unwrap();
        let row = q.ui_detail(&s, "calendar", None, 32, None).unwrap().job;
        assert_eq!(row.status, JobStatus::CoveragePending);
        assert!(row.can_pause);
        assert!(row.next_due_ms.is_none());
        q.pause(&s, "calendar", true).unwrap();
        let row = q.ui_detail(&s, "calendar", None, 32, None).unwrap().job;
        assert_eq!(row.status, JobStatus::Paused);
        assert!(row.can_resume);
    }
    #[test]
    fn invalid_form_and_truncated_preview_are_not_save_commands() {
        let mut f = form();
        assert!(f.preview(1).unwrap().truncated);
        f.repeat = Repeat::Weekly {
            every: 1,
            days: vec![Day::Sat, Day::Sat],
        };
        assert_eq!(f.preview(10), Err(FormError::Recurrence));
        f.repeat = Repeat::Once;
        f.end = End::JobExpiry;
        f.missed = Missed::RunOnce;
        assert_eq!(f.preview(10), Err(FormError::Missed));
    }
}
#[cfg(feature = "scheduler-lab-sqlite")]
#[tokio::test]
async fn history_uses_pinned_generation_and_omits_raw_records() {
    use ai_agent_core::scheduler::durable::sqlite::SqliteCheckpointStore;
    use sqlx::{Connection, SqliteConnection};
    let s = scope();
    let mut conn = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    let store = SqliteCheckpointStore::install(&mut conn).await.unwrap();
    let mut q = DurableScheduler::initialize(store, s.clone(), 0, 1)
        .await
        .unwrap();
    q.register(&s, job("a", 10)).await.unwrap();
    let g = q.generation().unwrap();
    q.cancel(&s, "a", 10).await.unwrap();
    let mut store = q.into_store();
    let h = store
        .ui_occurrence_history(&s, "a", 10, g, 0, 32)
        .await
        .unwrap();
    assert_eq!(h.records.len(), 1);
    assert_eq!(h.records[0].state, "Pending");
    assert_eq!(
        store
            .ui_occurrence_history(&s, "a", 10, g + 100, 0, 32)
            .await,
        Err(StoreFailure::Invalid)
    );
}
