#![allow(clippy::unwrap_used)]
use ai_agent_core::scheduler::durable::*;
use ai_agent_core::scheduler::{timeline::*, *};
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
fn job(id: &str, revision: u8) -> Job {
    Job {
        id: id.into(),
        revision: [revision; 32],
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
            latest_start_ms: 15,
        }],
        missed: Missed::Skip,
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
        valid_until_ms: u64::MAX,
    }
}
fn request(id: &str, rev: u8) -> ManualRecovery {
    ManualRecovery {
        new_job: id.into(),
        new_revision: [rev; 32],
        due_ms: 110,
        latest_start_ms: 115,
        expires_ms: 150,
    }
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

#[test]
fn manual_missed_recovery_preserves_terminal_and_requires_new_auth() {
    let s = scope();
    let a = job("a", 1);
    let mut q = Scheduler::new(s.clone(), 0, 1).unwrap();
    q.register(&s, a.clone()).unwrap();
    q.advance(16).unwrap();
    assert_eq!(q.state(&s, "a", 10), Ok(State::Skipped));
    let l = q
        .recover_missed(&s, "a", a.revision, request("b", 4))
        .unwrap();
    assert_eq!(l.kind, LinkKind::ManualMissed);
    assert_eq!(q.timeline(&s, "a").unwrap().successor.as_deref(), Some("b"));
    assert_eq!(
        q.recover_missed(&s, "a", a.revision, request("c", 5)),
        Err(Error::State)
    );
    assert_eq!(q.pause(&s, "a", false), Err(Error::State));
    q.advance(110).unwrap();
    assert!(q.ready(&s).unwrap().is_empty());
    q.pause(&s, "b", false).unwrap();
    assert_eq!(
        q.claim(&s, "b", 110, "worker", 20, &auth(&s, &a)),
        Err(Error::Denied)
    );
    let mut b = a.clone();
    b.id = "b".into();
    b.revision = [4; 32];
    b.expires_ms = 150;
    assert!(q.claim(&s, "b", 110, "worker", 20, &auth(&s, &b)).is_ok());
    assert_eq!(q.state(&s, "a", 10), Ok(State::Skipped));
}
#[test]
fn rejects_cancelled_attempted_and_unknown_recovery() {
    let s = scope();
    let mut q = Scheduler::new(s.clone(), 0, 2).unwrap();
    let a = job("a", 1);
    let b = job("b", 2);
    q.register(&s, a.clone()).unwrap();
    q.register(&s, b.clone()).unwrap();
    q.cancel(&s, "a", 10).unwrap();
    q.advance(10).unwrap();
    let l = q.claim(&s, "b", 10, "w", 50, &auth(&s, &b)).unwrap();
    q.recover(&s).unwrap();
    assert_eq!(
        q.recover_missed(&s, "a", a.revision, request("c", 4)),
        Err(Error::State)
    );
    assert_eq!(
        q.recover_missed(&s, "b", b.revision, request("c", 4)),
        Err(Error::State)
    );
    q.reconcile(&s, &l, Outcome::Failure, true).unwrap();
    assert_eq!(
        q.recover_missed(&s, "b", b.revision, request("c", 4)),
        Err(Error::State)
    );
}
#[tokio::test]
async fn missed_lineage_survives_restore_and_tampered_parent_is_rejected() {
    let s = scope();
    let a = job("a", 1);
    let mut q = DurableScheduler::initialize(Memory::default(), s.clone(), 0, 1)
        .await
        .unwrap();
    q.register(&s, a.clone()).await.unwrap();
    q.advance(101).await.unwrap();
    q.recover_missed(&s, "a", a.revision, request("b", 4))
        .await
        .unwrap();
    let mut q = DurableScheduler::restore(q.into_store(), s.clone(), 102)
        .await
        .unwrap();
    assert_eq!(
        q.timeline(&s, "b").unwrap().lineage.unwrap().predecessor,
        "a"
    );
    assert_eq!(q.state(&s, "a", 10), Ok(State::Expired));
    assert_eq!(
        q.recover_missed(&s, "a", a.revision, request("c", 5)).await,
        Err(DurableError::Scheduler(Error::State))
    );
    let mut store = q.into_store();
    let mut v: serde_json::Value = serde_json::from_slice(&store.0.clone().unwrap()).unwrap();
    assert_eq!(v["version"], 2);
    v["jobs"][1]["lineage"]["predecessor"] = "missing".into();
    store.0 = Some(serde_json::to_vec(&v).unwrap());
    assert!(matches!(
        DurableScheduler::restore(store, s, 102).await,
        Err(DurableError::InvalidCheckpoint)
    ));
}
#[tokio::test]
async fn old_wire_remains_legacy_until_new_metadata_exists() {
    let s = scope();
    let a = job("a", 1);
    let mut q = DurableScheduler::initialize(Memory::default(), s.clone(), 0, 1)
        .await
        .unwrap();
    q.register(&s, a).await.unwrap();
    let store = q.into_store();
    let v: serde_json::Value = serde_json::from_slice(store.0.as_deref().unwrap()).unwrap();
    assert_eq!(v["version"], 1);
    assert!(v["jobs"][0].get("lineage").is_none());
    let q = DurableScheduler::restore(store, s.clone(), 0)
        .await
        .unwrap();
    assert!(q.timeline(&s, "a").unwrap().plan.is_none());
}

#[cfg(feature = "scheduler-lab-calendar")]
mod calendar_tests {
    use super::*;
    use chrono::DateTime;
    fn ms(s: &str) -> u64 {
        DateTime::parse_from_rfc3339(s).unwrap().timestamp_millis() as u64
    }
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
    fn scheduled() -> Job {
        let mut j = job("a", 1);
        j.expires_ms = ms("2026-04-10T00:00:00Z");
        j
    }
    #[test]
    fn horizon_append_uses_global_count_and_dst_preserves_initial_revision() {
        let s = scope();
        let j = scheduled();
        let draft = draft();
        let initial = draft.until_ms;
        let mut q = Scheduler::new(s.clone(), draft.from_ms - 1, 1).unwrap();
        q.register_calendar(&s, j.clone(), draft, Missed::Skip)
            .unwrap();
        let before = q.timeline(&s, "a").unwrap();
        assert_eq!(before.occurrence_count, 1);
        let through = ms("2026-04-02T00:00:00Z");
        let p = q
            .extend_horizon(&s, "a", j.revision, initial, through)
            .unwrap();
        assert_eq!(
            p.added.iter().map(|o| o.due_ms).collect::<Vec<_>>(),
            vec![
                ms("2026-03-30T00:30:00Z"),
                ms("2026-03-31T00:30:00Z"),
                ms("2026-04-01T00:30:00Z")
            ]
        );
        assert_eq!(q.timeline(&s, "a").unwrap().occurrence_count, 4);
        assert_eq!(
            q.extend_horizon(&s, "a", j.revision, initial, through),
            Err(Error::Stale)
        );
        let p = q
            .extend_horizon(&s, "a", j.revision, through, through + 86_400_000)
            .unwrap();
        assert!(p.added.is_empty());
        assert_eq!(q.timeline(&s, "a").unwrap().occurrence_count, 4);
    }
    #[test]
    fn late_extension_records_missed_not_replay() {
        let s = scope();
        let j = scheduled();
        let draft = draft();
        let initial = draft.until_ms;
        let mut q = Scheduler::new(s.clone(), draft.from_ms - 1, 1).unwrap();
        q.register_calendar(&s, j.clone(), draft, Missed::Skip)
            .unwrap();
        q.advance(ms("2026-03-31T01:00:00Z")).unwrap();
        q.extend_horizon(&s, "a", j.revision, initial, ms("2026-04-02T00:00:00Z"))
            .unwrap();
        assert_eq!(
            q.state(&s, "a", ms("2026-03-30T00:30:00Z")),
            Ok(State::Skipped)
        );
        assert_eq!(
            q.state(&s, "a", ms("2026-03-31T00:30:00Z")),
            Ok(State::Skipped)
        );
        assert!(q.ready(&s).unwrap().is_empty());
    }
    #[tokio::test]
    async fn calendar_metadata_and_extended_records_survive_restore() {
        let s = scope();
        let j = scheduled();
        let draft = draft();
        let from = draft.from_ms;
        let initial = draft.until_ms;
        let mut q = DurableScheduler::initialize(Memory::default(), s.clone(), from - 1, 1)
            .await
            .unwrap();
        q.register_calendar(&s, j.clone(), draft, Missed::Skip)
            .await
            .unwrap();
        let through = ms("2026-04-02T00:00:00Z");
        q.extend_horizon(&s, "a", j.revision, initial, through)
            .await
            .unwrap();
        let q = DurableScheduler::restore(q.into_store(), s.clone(), from)
            .await
            .unwrap();
        let info = q.timeline(&s, "a").unwrap();
        assert_eq!(info.occurrence_count, 4);
        let p = info.plan.unwrap();
        assert_eq!(p.through_ms(), through);
        assert_eq!(p.rule(), Some("FREQ=DAILY;COUNT=4"));
        assert_eq!(
            p.tzdb_version(),
            ai_agent_core::scheduler::calendar::TZDB_VERSION
        );
        let mut store = q.into_store();
        let mut v: serde_json::Value = serde_json::from_slice(store.0.as_deref().unwrap()).unwrap();
        v["jobs"][0]["plan"]["tzdb_version"] = "other".into();
        store.0 = Some(serde_json::to_vec(&v).unwrap());
        assert!(matches!(
            DurableScheduler::restore(store, s, from).await,
            Err(DurableError::InvalidCheckpoint)
        ));
    }
    #[test]
    fn horizon_limit_and_active_lease_fail_without_mutation() {
        let s = scope();
        let mut j = scheduled();
        let mut draft = draft();
        draft.rule = Some("FREQ=DAILY".into());
        j.expires_ms = ms("2027-04-01T00:00:00Z");
        let initial = draft.until_ms;
        let mut q = Scheduler::new(s.clone(), draft.from_ms - 1, 1).unwrap();
        q.register_calendar(&s, j.clone(), draft, Missed::Skip)
            .unwrap();
        assert_eq!(
            q.extend_horizon(&s, "a", j.revision, initial, j.expires_ms),
            Err(Error::Limit)
        );
        let due = ms("2026-03-28T01:30:00Z");
        q.advance(due).unwrap();
        q.claim(&s, "a", due, "worker", 5000, &auth(&s, &j))
            .unwrap();
        assert_eq!(
            q.extend_horizon(&s, "a", j.revision, initial, ms("2026-04-01T00:00:00Z")),
            Err(Error::State)
        );
        assert_eq!(
            q.timeline(&s, "a").unwrap().plan.unwrap().through_ms(),
            initial
        );
    }
    #[test]
    fn successor_extension_cannot_reintroduce_retired_ancestor_dates() {
        let s = scope();
        let a = scheduled();
        let mut first = draft();
        first.until_ms = ms("2026-04-02T00:00:00Z");
        let from = first.from_ms;
        let mut q = Scheduler::new(s.clone(), from - 1, 1).unwrap();
        q.register_calendar(&s, a.clone(), first, Missed::Skip)
            .unwrap();
        let mut b = a.clone();
        b.id = "b".into();
        b.revision = [4; 32];
        let second = draft();
        let initial = second.until_ms;
        q.replace_calendar(&s, "a", a.revision, b.clone(), second, Missed::Skip)
            .unwrap();
        let info = q.timeline(&s, "b").unwrap();
        assert_eq!(info.occurrence_count, 1);
        assert_eq!(
            q.extend_horizon(&s, "b", b.revision, initial, ms("2026-04-02T00:00:00Z")),
            Err(Error::Invalid)
        );
        assert_eq!(q.timeline(&s, "b").unwrap(), info);
        assert_eq!(q.pause(&s, "a", false), Err(Error::State));
    }
    #[cfg(feature = "scheduler-lab-sqlite")]
    #[tokio::test]
    async fn sql_projection_retains_revision_and_extended_occurrences() {
        use ai_agent_core::scheduler::durable::sqlite::SqliteCheckpointStore;
        use sqlx::{Connection, SqliteConnection};
        let mut conn = SqliteConnection::connect("sqlite::memory:").await.unwrap();
        let store = SqliteCheckpointStore::install(&mut conn).await.unwrap();
        let s = scope();
        let j = scheduled();
        let draft = draft();
        let from = draft.from_ms;
        let initial = draft.until_ms;
        let mut q = DurableScheduler::initialize(store, s.clone(), from - 1, 1)
            .await
            .unwrap();
        q.register_calendar(&s, j.clone(), draft, Missed::Skip)
            .await
            .unwrap();
        let through = ms("2026-04-02T00:00:00Z");
        q.extend_horizon(&s, "a", j.revision, initial, through)
            .await
            .unwrap();
        let mut store = q.into_store();
        assert_eq!(
            store
                .revision(&s, "a", j.revision)
                .await
                .unwrap()
                .unwrap()
                .occurrences
                .len(),
            1
        );
        assert_eq!(
            store
                .occurrences(&s, "a", None, 64)
                .await
                .unwrap()
                .records
                .len(),
            4
        );
        assert_eq!(
            store
                .timeline(&s, "a")
                .await
                .unwrap()
                .plan
                .unwrap()
                .through_ms(),
            through
        );
        let q = DurableScheduler::restore(store, s.clone(), from)
            .await
            .unwrap();
        assert_eq!(q.timeline(&s, "a").unwrap().occurrence_count, 4);
    }
}

#[cfg(feature = "scheduler-lab-sqlite")]
#[tokio::test]
async fn sql_lineage_cannot_be_removed_and_manual_recovery_is_atomic() {
    use ai_agent_core::scheduler::durable::sqlite::SqliteCheckpointStore;
    use sqlx::{Connection, SqliteConnection};
    let mut conn = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    let store = SqliteCheckpointStore::install(&mut conn).await.unwrap();
    let s = scope();
    let a = job("a", 1);
    let mut q = DurableScheduler::initialize(store, s.clone(), 0, 1)
        .await
        .unwrap();
    q.register(&s, a.clone()).await.unwrap();
    q.advance(16).await.unwrap();
    q.recover_missed(&s, "a", a.revision, request("b", 4))
        .await
        .unwrap();
    let mut store = q.into_store();
    assert_eq!(
        store.timeline(&s, "a").await.unwrap().successor.as_deref(),
        Some("b")
    );
    let old = store.load().await.unwrap().unwrap();
    let mut changed: serde_json::Value = serde_json::from_slice(&old).unwrap();
    changed["generation"] = (changed["generation"].as_u64().unwrap() + 1).into();
    changed["version"] = 1.into();
    changed["jobs"][1]
        .as_object_mut()
        .unwrap()
        .remove("lineage");
    let bytes = serde_json::to_vec(&changed).unwrap();
    assert_eq!(
        store.compare_and_swap(Some(&old), &bytes).await,
        Err(StoreFailure::Invalid)
    );
    assert_eq!(store.load().await.unwrap(), Some(old));
}
