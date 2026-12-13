#![cfg(feature = "scheduler-lab-calendar")]
#![allow(clippy::unwrap_used)]
use ai_agent_core::scheduler::{calendar::*, *};
use ai_domain::{OwnerId, WorkspaceId};
use ai_tool_broker::Scope;
use chrono::{DateTime, Utc};

fn ms(s: &str) -> u64 {
    u64::try_from(DateTime::parse_from_rfc3339(s).unwrap().timestamp_millis()).unwrap()
}
fn calendar(start: &str, zone: &str, rule: &str) -> Calendar {
    Calendar::new(
        start,
        zone,
        Rule::parse(rule).unwrap(),
        DstPolicy::default(),
    )
    .unwrap()
}
fn dates(p: &Preview) -> Vec<String> {
    p.instants
        .iter()
        .map(|i| i.local.format("%Y-%m-%d").to_string())
        .collect()
}
fn utc_dates(p: &Preview) -> Vec<String> {
    p.instants
        .iter()
        .map(|i| {
            DateTime::<Utc>::from_timestamp_millis(i.due_ms as i64)
                .unwrap()
                .to_rfc3339()
        })
        .collect()
}
#[test]
fn rejects_unsupported_duplicate_and_conflicting_rrule_fields() {
    for rule in [
        "FREQ=HOURLY",
        "FREQ=WEEKLY;BYDAY=1MO",
        "FREQ=DAILY;BYDAY=MO",
        "FREQ=MONTHLY;BYMONTHDAY=-1",
        "FREQ=DAILY;INTERVAL=0",
        "FREQ=DAILY;COUNT=0",
        "FREQ=DAILY;COUNT=2;UNTIL=20270101T000000Z",
        "FREQ=DAILY;COUNT=2;COUNT=3",
        "FREQ=DAILY;WKST=SU",
        "FREQ=MONTHLY;BYMONTHDAY=32",
        "FREQ=DAILY;UNTIL=20270101",
        "FREQ=DAILY;",
        "FREQ=WEEKLY;BYDAY=MO,MO",
    ] {
        assert!(Rule::parse(rule).is_err(), "{rule}");
    }
    assert!(
        Calendar::new(
            "2026-03-30T10:00:00",
            "Invalid/Zone",
            Rule::once(),
            DstPolicy::default()
        )
        .is_err()
    );
    assert!(
        Calendar::new(
            "2026-02-30T10:00:00",
            "UTC",
            Rule::once(),
            DstPolicy::default()
        )
        .is_err()
    );
    assert_eq!(
        Calendar::new(
            "2026-03-30T10:00:00",
            "UTC",
            Rule::parse("FREQ=WEEKLY;BYDAY=TU").unwrap(),
            DstPolicy::default()
        )
        .unwrap_err(),
        CalendarError::AnchorMismatch
    );
}
#[test]
fn one_shot_and_half_open_preview() {
    let c = Calendar::new(
        "2026-12-09T12:00:00",
        "Europe/Madrid",
        Rule::once(),
        DstPolicy::default(),
    )
    .unwrap();
    let due = ms("2026-12-09T11:00:00Z");
    assert!(c.preview(due - 1000, due, 4).unwrap().instants.is_empty());
    assert_eq!(c.preview(due, due + 1, 4).unwrap().instants[0].due_ms, due);
    assert!(c.preview(due + 1, due + 2, 4).unwrap().instants.is_empty());
}
#[test]
fn madrid_spring_gap_is_skipped_without_consuming_count() {
    let c = calendar("2026-03-28T02:30:00", "Europe/Madrid", "FREQ=DAILY;COUNT=3");
    let p = c
        .preview(ms("2026-03-27T00:00:00Z"), ms("2026-04-03T00:00:00Z"), 8)
        .unwrap();
    assert_eq!(dates(&p), ["2026-03-28", "2026-03-30", "2026-03-31"]);
    assert_eq!(p.gaps_skipped, 1);
    assert_eq!(
        utc_dates(&p),
        [
            "2026-03-28T01:30:00+00:00",
            "2026-03-30T00:30:00+00:00",
            "2026-03-31T00:30:00+00:00"
        ]
    );
    let reject = Calendar::new(
        "2026-03-29T02:30:00",
        "Europe/Madrid",
        Rule::once(),
        DstPolicy {
            gap: Gap::Reject,
            overlap: Overlap::First,
        },
    )
    .unwrap();
    assert_eq!(
        reject.preview(ms("2026-03-28T00:00:00Z"), ms("2026-03-30T00:00:00Z"), 4),
        Err(CalendarError::Nonexistent)
    );
}
#[test]
fn madrid_autumn_overlap_exactly_one_first_or_last() {
    let start = "2026-10-25T02:30:00";
    let from = ms("2026-10-24T00:00:00Z");
    let to = ms("2026-10-26T00:00:00Z");
    for (policy, due, offset) in [
        (Overlap::First, "2026-10-25T00:30:00Z", 7200),
        (Overlap::Last, "2026-10-25T01:30:00Z", 3600),
    ] {
        let c = Calendar::new(
            start,
            "Europe/Madrid",
            Rule::once(),
            DstPolicy {
                gap: Gap::Skip,
                overlap: policy,
            },
        )
        .unwrap();
        let p = c.preview(from, to, 8).unwrap();
        assert_eq!(p.instants.len(), 1);
        assert_eq!(p.overlaps_resolved, 1);
        assert_eq!(p.instants[0].due_ms, ms(due));
        assert_eq!(p.instants[0].offset_seconds, offset);
    }
    let reject = Calendar::new(
        start,
        "Europe/Madrid",
        Rule::once(),
        DstPolicy {
            gap: Gap::Skip,
            overlap: Overlap::Reject,
        },
    )
    .unwrap();
    assert_eq!(reject.preview(from, to, 8), Err(CalendarError::Ambiguous));
}
#[test]
fn weekly_interval_monday_anchor_and_multiple_days() {
    let c = calendar(
        "2026-12-07T10:00:00",
        "UTC",
        "RRULE:FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,WE,FR;COUNT=5",
    );
    let p = c
        .preview(ms("2026-12-07T00:00:00Z"), ms("2027-01-10T00:00:00Z"), 8)
        .unwrap();
    assert_eq!(
        dates(&p),
        [
            "2026-12-07",
            "2026-12-09",
            "2026-12-11",
            "2026-12-21",
            "2026-12-23"
        ]
    );
}
#[test]
fn month_end_and_leap_day_skip_invalid_dates() {
    let c = calendar(
        "2027-01-31T09:00:00",
        "UTC",
        "FREQ=MONTHLY;BYMONTHDAY=31;COUNT=4",
    );
    let p = c
        .preview(ms("2027-01-01T00:00:00Z"), ms("2027-08-01T00:00:00Z"), 8)
        .unwrap();
    assert_eq!(
        dates(&p),
        ["2027-01-31", "2027-03-31", "2027-05-31", "2027-07-31"]
    );
    let c = calendar(
        "2024-02-29T09:00:00",
        "UTC",
        "FREQ=MONTHLY;INTERVAL=12;COUNT=2",
    );
    let p = c
        .preview(ms("2024-01-01T00:00:00Z"), ms("2029-01-01T00:00:00Z"), 8)
        .unwrap();
    assert_eq!(dates(&p), ["2024-02-29", "2028-02-29"]);
}
#[test]
fn count_is_global_and_until_inclusive() {
    let c = calendar("2026-12-01T09:00:00", "UTC", "FREQ=DAILY;COUNT=3");
    assert_eq!(
        dates(
            &c.preview(ms("2026-12-03T00:00:00Z"), ms("2026-12-06T00:00:00Z"), 8)
                .unwrap()
        ),
        ["2026-12-03"]
    );
    let c = calendar(
        "2026-12-01T09:00:00",
        "UTC",
        "FREQ=DAILY;UNTIL=20261203T090000Z",
    );
    assert_eq!(
        dates(
            &c.preview(ms("2026-12-01T00:00:00Z"), ms("2026-12-06T00:00:00Z"), 8)
                .unwrap()
        ),
        ["2026-12-01", "2026-12-02", "2026-12-03"]
    );
}
#[test]
fn zone_change_keeps_local_clock_not_utc() {
    let a = calendar("2026-12-09T10:00:00", "Europe/Madrid", "FREQ=DAILY;COUNT=1");
    let b = calendar(
        "2026-12-09T10:00:00",
        "America/New_York",
        "FREQ=DAILY;COUNT=1",
    );
    let from = ms("2026-12-09T00:00:00Z");
    let to = ms("2026-12-10T00:00:00Z");
    let a = a.preview(from, to, 1).unwrap().instants.remove(0);
    let b = b.preview(from, to, 1).unwrap().instants.remove(0);
    assert_eq!(a.local, b.local);
    assert_eq!(b.due_ms - a.due_ms, 6 * 3_600_000);
}
#[test]
fn preview_truncation_and_materialization_fail_closed() {
    let c = calendar("2026-01-01T09:00:00", "UTC", "FREQ=DAILY");
    let from = ms("2026-01-01T00:00:00Z");
    let to = ms("2027-01-01T00:00:00Z");
    let p = c.preview(from, to, 4).unwrap();
    assert_eq!(p.instants.len(), 4);
    assert!(p.truncated);
    assert_eq!(
        c.materialize(from, to, 1000, to),
        Err(CalendarError::Truncated)
    );
    assert_eq!(c.preview(from, to, 0), Err(CalendarError::Limit));
    let c = calendar("1970-01-02T09:00:00", "UTC", "FREQ=DAILY");
    assert_eq!(
        c.preview(ms("2080-01-01T00:00:00Z"), ms("2080-01-02T00:00:00Z"), 1),
        Err(CalendarError::Limit)
    );
}
#[test]
fn materialize_and_fill_draft_uses_inclusive_window_and_scheduler() {
    let due = ms("2026-12-09T09:00:00Z");
    let end = due + 1001;
    let c = Calendar::new(
        "2026-12-09T10:00:00",
        "Europe/Madrid",
        Rule::once(),
        DstPolicy::default(),
    )
    .unwrap();
    let mut j = Job {
        id: "calendar".into(),
        revision: [1; 32],
        policy: [2; 32],
        prompt: [3; 32],
        target: Target::Local {
            model: "fixture".into(),
        },
        context: Context::Live,
        timezone: "UTC".into(),
        recurring: true,
        occurrences: vec![],
        missed: Missed::Skip,
        expires_ms: end,
        max_tokens: 10,
        max_runtime_ms: 100,
        cost: None,
        max_attempts: 1,
        retry_delay_ms: 1,
        notify_local: false,
    };
    assert_eq!(
        c.fill_job(&mut j, due, end, 10, Missed::RunOnce),
        Err(CalendarError::JobMismatch)
    );
    assert_eq!(
        c.fill_job(
            &mut j,
            due,
            end,
            10,
            Missed::RunOnceWithin { grace_ms: 100 }
        ),
        Err(CalendarError::JobMismatch)
    );
    assert!(j.occurrences.is_empty());
    c.fill_job(&mut j, due, end, 9999, Missed::Skip).unwrap();
    assert_eq!(
        j.occurrences,
        vec![Occurrence {
            due_ms: due,
            latest_start_ms: end - 1
        }]
    );
    assert!(!j.recurring);
    assert_eq!(j.timezone, "Europe/Madrid");
    let s = Scope {
        owner: OwnerId::parse("o").unwrap(),
        workspace: WorkspaceId::parse("w").unwrap(),
        project: None,
        conversation: None,
    };
    let mut q = Scheduler::new(s.clone(), due - 1, 1).unwrap();
    q.register(&s, j).unwrap();
    assert_eq!(q.next_wakeup(&s), Ok(Some(due)));
    q.advance(due).unwrap();
    assert_eq!(q.ready(&s).unwrap(), vec![("calendar".into(), due)]);
    q.advance(end).unwrap();
    assert_eq!(q.state(&s, "calendar", due), Ok(State::Expired));
}

#[test]
fn overlap_reject_detects_earlier_fold_inside_utc_window() {
    let c = Calendar::new(
        "2026-10-25T02:30:00",
        "Europe/Madrid",
        Rule::once(),
        DstPolicy {
            gap: Gap::Skip,
            overlap: Overlap::Reject,
        },
    )
    .unwrap();
    let from = ms("2026-10-25T00:00:00Z");
    assert_eq!(
        c.preview(from, ms("2026-10-25T00:20:00Z"), 1)
            .unwrap()
            .instants
            .len(),
        0
    );
    assert_eq!(
        c.preview(from, ms("2026-10-25T01:15:00Z"), 1),
        Err(CalendarError::Ambiguous)
    );
}
#[test]
fn until_limits_dst_diagnostics_and_out_of_range_is_rejected() {
    let c = Calendar::new(
        "2026-03-28T02:30:00",
        "Europe/Madrid",
        Rule::parse("FREQ=DAILY;UNTIL=20260328T013000Z").unwrap(),
        DstPolicy {
            gap: Gap::Reject,
            overlap: Overlap::Reject,
        },
    )
    .unwrap();
    let p = c
        .preview(ms("2026-03-27T00:00:00Z"), ms("2026-04-03T00:00:00Z"), 8)
        .unwrap();
    assert_eq!(p.instants.len(), 1);
    assert_eq!(p.gaps_skipped, 0);
    assert_eq!(p.tzdb_version, chrono_tz::IANA_TZDB_VERSION);
    assert_eq!(c.preview(0, u64::MAX, 1), Err(CalendarError::Range));
}
