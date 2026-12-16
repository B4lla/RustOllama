#![allow(clippy::unwrap_used)]
#![cfg(feature = "scheduler-lab-calendar")]
use ai_agent_core::scheduler::{durable::*, maintenance::*, timeline::*, *};
use ai_domain::{OwnerId, WorkspaceId};
use ai_tool_broker::Scope;
use chrono::DateTime;
fn scope() -> Scope {
    Scope {
        owner: OwnerId::parse("o").unwrap(),
        workspace: WorkspaceId::parse("w").unwrap(),
        project: None,
        conversation: None,
    }
}
fn ms(s: &str) -> u64 {
    DateTime::parse_from_rfc3339(s).unwrap().timestamp_millis() as u64
}
const DAY: u64 = 86_400_000;
fn draft() -> CalendarDraft {
    CalendarDraft {
        start_local: "2026-03-28T02:30:00".into(),
        zone: "Europe/Madrid".into(),
        rule: Some("FREQ=DAILY;COUNT=4".into()),
        gap: GapChoice::Skip,
        overlap: OverlapChoice::First,
        from_ms: ms("2026-03-28T00:00:00Z"),
        until_ms: ms("2026-03-30T00:00:00Z"),
        start_window_ms: 1000,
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
        occurrences: vec![Occurrence {
            due_ms: 1,
            latest_start_ms: 2,
        }],
        missed: Missed::Skip,
        expires_ms: ms("2027-04-10T00:00:00Z"),
        max_tokens: 10,
        max_runtime_ms: 100,
        cost: None,
        max_attempts: 2,
        retry_delay_ms: 1,
        notify_local: false,
    }
}
fn policy() -> RenewalPolicy {
    RenewalPolicy {
        lead_ms: DAY,
        lookahead_ms: 4 * DAY,
    }
}
#[test]
fn renewal_event_preserves_global_count_and_missed_state() {
    let s = scope();
    let d = draft();
    let mut q = Scheduler::new(s.clone(), d.from_ms - 1, 1).unwrap();
    q.register_calendar(&s, job("a"), d.clone(), Missed::Skip)
        .unwrap();
    let p = q.renewal_plan(&s, policy()).unwrap();
    assert_eq!(p.next_wall_ms, Some(d.until_ms - DAY));
    assert!(p.selected.is_none());
    q.advance(d.until_ms + DAY + 3600_000).unwrap();
    let choice = q.renewal_plan(&s, policy()).unwrap().selected.unwrap();
    let update = q.renew_selected(&s, policy(), &choice).unwrap();
    assert_eq!(update.added.len(), 3);
    assert_eq!(
        q.state(&s, "a", ms("2026-03-30T00:30:00Z")),
        Ok(State::Skipped)
    );
    assert_eq!(
        q.state(&s, "a", ms("2026-03-31T00:30:00Z")),
        Ok(State::Skipped)
    );
    assert_eq!(q.renew_selected(&s, policy(), &choice), Err(Error::Stale));
    assert_eq!(q.timeline(&s, "a").unwrap().occurrence_count, 4);
}
#[test]
fn paused_and_full_preview_do_not_starve_other_calendars() {
    let s = scope();
    let d = draft();
    let mut q = Scheduler::new(s.clone(), d.from_ms - 1, 2).unwrap();
    let mut full = d.clone();
    full.rule = Some("FREQ=DAILY".into());
    q.register_calendar(&s, job("a"), full, Missed::Skip)
        .unwrap();
    q.register_calendar(&s, job("b"), d.clone(), Missed::Skip)
        .unwrap();
    q.register_calendar(&s, job("c"), d.clone(), Missed::Skip)
        .unwrap();
    q.pause(&s, "b", true).unwrap();
    q.advance(d.until_ms).unwrap();
    let p = q
        .renewal_plan(
            &s,
            RenewalPolicy {
                lead_ms: DAY,
                lookahead_ms: 180 * DAY,
            },
        )
        .unwrap();
    assert_eq!(p.selected.unwrap().job, "c");
    assert!(
        p.blocked
            .iter()
            .any(|i| i.job == "a" && i.reason == RenewalBlocked::CapacityOrScan)
    );
    assert!(
        p.blocked
            .iter()
            .any(|i| i.job == "b" && i.reason == RenewalBlocked::Paused)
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
#[tokio::test]
async fn durable_renewal_rechecks_generation_and_restores_cursor() {
    let s = scope();
    let d = draft();
    let mut q = DurableScheduler::initialize(Memory::default(), s.clone(), d.from_ms - 1, 1)
        .await
        .unwrap();
    q.register_calendar(&s, job("a"), d.clone(), Missed::Skip)
        .await
        .unwrap();
    q.advance(d.until_ms).await.unwrap();
    let p = q.renewal_plan(&s, policy()).unwrap();
    let choice = p.plan.selected.unwrap();
    q.advance(d.until_ms).await.unwrap();
    assert_eq!(
        q.renew_selected(&s, p.generation, policy(), &choice).await,
        Err(DurableError::Scheduler(Error::Stale))
    );
    let g = q.generation().unwrap();
    q.renew_selected(&s, g, policy(), &choice).await.unwrap();
    let q = DurableScheduler::restore(q.into_store(), s.clone(), d.until_ms)
        .await
        .unwrap();
    assert_eq!(
        q.timeline(&s, "a").unwrap().plan.unwrap().through_ms(),
        choice.through_ms
    );
}
#[test]
fn invalid_policy_rollback_and_draining_fail_closed() {
    let s = scope();
    let d = draft();
    let mut q = Scheduler::new(s.clone(), d.from_ms - 1, 1).unwrap();
    q.register_calendar(&s, job("a"), d.clone(), Missed::Skip)
        .unwrap();
    assert_eq!(
        q.renewal_plan(
            &s,
            RenewalPolicy {
                lead_ms: DAY,
                lookahead_ms: DAY
            }
        ),
        Err(Error::Invalid)
    );
    q.enable_coordinator(
        &s,
        ai_agent_core::scheduler::control::Budget {
            total_tokens: 100,
            total_runtime_ms: 1000,
        },
    )
    .unwrap();
    q.advance(d.until_ms).unwrap();
    q.drain(&s).unwrap();
    let p = q.renewal_plan(&s, policy()).unwrap();
    assert!(p.selected.is_none());
    assert_eq!(p.blocked[0].reason, RenewalBlocked::Draining);
    assert_eq!(q.advance(d.from_ms), Err(Error::Clock));
    assert_eq!(q.renewal_plan(&s, policy()), Err(Error::Clock));
}
