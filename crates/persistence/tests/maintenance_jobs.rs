use ai_domain::JobId;
use ai_persistence::{CheckJobState, Instance, StoreError, restore_new};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};
use std::{error::Error, path::Path};
type TestResult = Result<(), Box<dyn Error>>;
fn private_dir() -> std::io::Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::{fs, os::unix::fs::PermissionsExt};
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    Ok(dir)
}
async fn fixture_pool(dir: &Path) -> Result<SqlitePool, sqlx::Error> {
    SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(dir.join("state.sqlite3"))
                .create_if_missing(true),
        )
        .await
}
#[tokio::test]
async fn real_check_runs_once_and_cancelled_job_cannot_start() -> TestResult {
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let a = JobId::parse("a")?;
    let b = JobId::parse("b")?;
    db.queue_check_job(&a, 100).await?;
    db.queue_check_job(&b, 100).await?;
    assert!(matches!(
        db.queue_check_job(&a, 100).await,
        Err(StoreError::JobTransition)
    ));
    db.cancel_check_job(&b, 90).await?;
    assert!(db.run_check_job(&b).await.is_err());
    assert_eq!(db.run_check_job(&a).await?, CheckJobState::Passed);
    assert!(db.run_check_job(&a).await.is_err());
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    let status = db
        .check_job_status(&a)
        .await?
        .ok_or(StoreError::Integrity)?;
    assert_eq!(status.state, CheckJobState::Passed);
    assert!(status.started_ms.is_some());
    assert_eq!(
        db.check_job_status(&b)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Cancelled
    );
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn corrupt_journal_does_not_pass_real_check() -> TestResult {
    let dir = private_dir()?;
    Instance::initialize(dir.path()).await?.close().await;
    // Deliberately malformed fixture; not a production mutation API.
    let pool = fixture_pool(dir.path()).await?;
    sqlx::query("INSERT INTO run VALUES('owner','run','corr',100,100,1,'queued')")
        .execute(&pool)
        .await?;
    pool.close().await;
    let mut db = Instance::open(dir.path()).await?;
    let a = JobId::parse("a")?;
    db.queue_check_job(&a, 100).await?;
    assert_eq!(db.run_check_job(&a).await?, CheckJobState::Failed);
    assert_eq!(
        db.check_job_status(&a)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Failed
    );
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn startup_recovery_never_retries_uncertain_job_and_restore_cancels_queue() -> TestResult {
    let dir = private_dir()?;
    let copies = private_dir()?;
    let restored = private_dir()?;
    let a = JobId::parse("a")?;
    let b = JobId::parse("b")?;
    let db = Instance::initialize(dir.path()).await?;
    db.queue_check_job(&a, 100).await?;
    db.queue_check_job(&b, 100).await?;
    db.close().await;
    let pool = fixture_pool(dir.path()).await?;
    sqlx::query(include_str!("../queries/claim_check_job.sql"))
        .bind(110_i64)
        .bind("a")
        .execute(&pool)
        .await?;
    pool.close().await;
    let mut db = Instance::open(dir.path()).await?;
    assert!(db.run_check_job(&b).await.is_err());
    let snapshot = copies.path().join("snapshot.sqlite3");
    db.backup(&snapshot).await?;
    let report = db.recover_interrupted(120).await?;
    assert_eq!(report.unknown_maintenance_jobs, 1);
    assert_eq!(db.recover_check_jobs(130).await?, 0);
    assert!(db.run_check_job(&a).await.is_err());
    assert_eq!(
        db.check_job_status(&a)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Unknown
    );
    assert_eq!(
        db.check_job_status(&b)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Queued
    );
    db.close().await;
    restore_new(&snapshot, restored.path()).await?;
    let mut db = Instance::open(restored.path()).await?;
    assert_eq!(
        db.check_job_status(&a)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Unknown
    );
    assert_eq!(
        db.check_job_status(&b)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Cancelled
    );
    assert!(db.run_check_job(&b).await.is_err());
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn explicit_v4_upgrade_preserves_existing_data() -> TestResult {
    let dir = private_dir()?;
    let pool = fixture_pool(dir.path()).await?;
    for migration in [
        include_str!("../migrations/0001_initial.sql"),
        include_str!("../migrations/0002_product_policy.sql"),
        include_str!("../migrations/0003_local_owner.sql"),
        include_str!("../migrations/0004_replay_grants.sql"),
    ] {
        sqlx::raw_sql(migration).execute(&pool).await?;
    }
    sqlx::query("UPDATE product_preference SET autostart_requested=1")
        .execute(&pool)
        .await?;
    sqlx::query("PRAGMA user_version=4").execute(&pool).await?;
    pool.close().await;
    assert!(matches!(
        Instance::open(dir.path()).await,
        Err(StoreError::UnsupportedSchema(4))
    ));
    Instance::upgrade(dir.path()).await?;
    let db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.status().await?.schema_version,
        ai_persistence::CURRENT_SCHEMA_VERSION
    );
    assert!(db.product_preferences().await?.autostart_requested);
    assert!(db.check_job_status(&JobId::parse("a")?).await?.is_none());
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn next_check_job_is_stable_and_never_selects_terminal_ids() -> TestResult {
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let a = JobId::parse("a")?;
    let b = JobId::parse("b")?;
    let c = JobId::parse("c")?;
    db.queue_check_job(&b, 200).await?;
    db.queue_check_job(&a, 200).await?;
    db.queue_check_job(&c, 100).await?;
    assert_eq!(db.next_check_job().await?, Some(c.clone()));
    db.cancel_check_job(&c, 300).await?;
    assert_eq!(db.next_check_job().await?, Some(a.clone()));
    assert_eq!(db.run_check_job(&a).await?, CheckJobState::Passed);
    assert_eq!(db.next_check_job().await?, Some(b.clone()));
    assert_eq!(db.run_check_job(&b).await?, CheckJobState::Passed);
    assert_eq!(db.next_check_job().await?, None);
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn inventory_is_bounded_and_does_not_recover_or_mutate_jobs() -> TestResult {
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    assert_eq!(db.summarize_check_jobs().await?, Default::default());
    assert!(matches!(
        db.list_check_jobs(None, 0).await,
        Err(StoreError::InvalidJobPage)
    ));
    assert!(matches!(
        db.list_check_jobs(None, 17).await,
        Err(StoreError::InvalidJobPage)
    ));
    for i in (0..17).rev() {
        db.queue_check_job(&JobId::parse(&format!("job-{i:02}"))?, 100)
            .await?;
    }
    let first = JobId::parse("job-00")?;
    db.cancel_check_job(&first, 120).await?;
    let passed = JobId::parse("job-01")?;
    db.run_check_job(&passed).await?;
    db.close().await;
    let pool = fixture_pool(dir.path()).await?;
    sqlx::query(include_str!("../queries/claim_check_job.sql"))
        .bind(130_i64)
        .bind("job-02")
        .execute(&pool)
        .await?;
    pool.close().await;
    let db = Instance::open(dir.path()).await?;
    let summary = db.summarize_check_jobs().await?;
    assert_eq!(
        (
            summary.queued,
            summary.running,
            summary.passed,
            summary.cancelled,
            summary.unknown
        ),
        (14, 1, 1, 1, 0)
    );
    let page = db.list_check_jobs(None, 16).await?;
    assert_eq!(page.records.len(), 16);
    assert_eq!(page.records[0].id, first);
    assert_eq!(page.next, Some(JobId::parse("job-15")?));
    let last = db.list_check_jobs(page.next.as_ref(), 16).await?;
    assert_eq!(last.records.len(), 1);
    assert_eq!(last.records[0].id, JobId::parse("job-16")?);
    assert!(last.next.is_none());
    assert_eq!(db.summarize_check_jobs().await?, summary);
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn journal_captures_fixed_attempt_and_restore_without_replay() -> TestResult {
    use ai_persistence::CheckHistorySource;
    let dir = private_dir()?;
    let copies = private_dir()?;
    let restored = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let done = JobId::parse("done")?;
    let pending = JobId::parse("pending")?;
    assert!(db.check_job_history(&done).await?.is_none());
    db.queue_check_job(&done, 100).await?;
    db.run_check_job(&done).await?;
    db.queue_check_job(&pending, 200).await?;
    let events = db
        .check_job_history(&done)
        .await?
        .ok_or(StoreError::Integrity)?;
    assert_eq!(
        events
            .iter()
            .map(|e| (e.seq, e.source, e.state))
            .collect::<Vec<_>>(),
        vec![
            (1, CheckHistorySource::Queued, CheckJobState::Queued),
            (2, CheckHistorySource::Transition, CheckJobState::Running),
            (3, CheckHistorySource::Transition, CheckJobState::Passed),
        ]
    );
    assert_eq!(events[1].started_ms, events[2].started_ms);
    let file = copies.path().join("snapshot.sqlite3");
    db.backup(&file).await?;
    db.close().await;
    restore_new(&file, restored.path()).await?;
    let db = Instance::open(restored.path()).await?;
    assert_eq!(db.check_job_history(&done).await?, Some(events));
    let events = db
        .check_job_history(&pending)
        .await?
        .ok_or(StoreError::Integrity)?;
    assert_eq!(events.len(), 2);
    assert_eq!(events[1].state, CheckJobState::Cancelled);
    assert_eq!(events[1].recorded_ms, 200); // restore preserves projection timestamp
    assert_eq!(
        db.check_job_status(&pending)
            .await?
            .ok_or(StoreError::Integrity)?
            .cancel_reason,
        Some(ai_persistence::CheckCancelReason::RestoreQuarantine)
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn v10_upgrade_records_baseline_not_fictitious_events() -> TestResult {
    use ai_persistence::CheckHistorySource;
    let dir = private_dir()?;
    let pool = fixture_pool(dir.path()).await?;
    for migration in [
        include_str!("../migrations/0001_initial.sql"),
        include_str!("../migrations/0002_product_policy.sql"),
        include_str!("../migrations/0003_local_owner.sql"),
        include_str!("../migrations/0004_replay_grants.sql"),
        include_str!("../migrations/0005_maintenance_jobs.sql"),
        include_str!("../migrations/0006_conversation_history.sql"),
        include_str!("../migrations/0007_conversation_sessions.sql"),
        include_str!("../migrations/0008_project_catalog.sql"),
        include_str!("../migrations/0009_run_session.sql"),
        include_str!("../migrations/0010_owner_preferences.sql"),
    ] {
        sqlx::raw_sql(migration).execute(&pool).await?;
    }
    sqlx::query(
        "INSERT INTO maintenance_job VALUES('old','integrity_check','running',100,110,110)",
    )
    .execute(&pool)
    .await?;
    sqlx::query("PRAGMA user_version=10").execute(&pool).await?;
    pool.close().await;
    Instance::upgrade(dir.path()).await?;
    let mut db = Instance::open(dir.path()).await?;
    let old = JobId::parse("old")?;
    let events = db
        .check_job_history(&old)
        .await?
        .ok_or(StoreError::Integrity)?;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].source, CheckHistorySource::LegacySnapshot);
    assert_eq!(events[0].state, CheckJobState::Running);
    db.recover_check_jobs(120).await?;
    let events = db
        .check_job_history(&old)
        .await?
        .ok_or(StoreError::Integrity)?;
    assert_eq!(events.len(), 2);
    assert_eq!(events[1].state, CheckJobState::Unknown);
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn scheduled_window_persists_and_expiry_is_terminal() -> TestResult {
    use ai_persistence::CheckWindow;
    let dir = private_dir()?;
    let job = JobId::parse("scheduled")?;
    let window = CheckWindow {
        not_before_ms: 200,
        expires_ms: 300,
    };
    let db = Instance::initialize(dir.path()).await?;
    db.schedule_check_job(&job, 100, window).await?;
    assert!(db.schedule_check_job(&job, 100, window).await.is_err());
    let invalid = JobId::parse("invalid")?;
    assert!(db.schedule_check_job(&invalid, 201, window).await.is_err());
    assert!(db.check_job_status(&invalid).await?.is_none());
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    assert_eq!(db.check_job_window(&job).await?, Some(window));
    assert_eq!(db.next_check_window_start(199).await?, Some(200));
    assert_eq!(db.next_check_job_at(199).await?, None);
    assert_eq!(db.next_check_job_at(200).await?, Some(job.clone()));
    assert_eq!(db.next_check_job_at(299).await?, Some(job.clone()));
    assert_eq!(db.next_check_job_at(300).await?, None);
    // Real wall clock is long past this fixture window: direct dispatch rejects.
    assert!(matches!(
        db.run_check_job(&job).await,
        Err(StoreError::JobTransition)
    ));
    assert_eq!(db.expire_check_windows(299).await?, 0);
    assert!(db.has_expired_check_windows(300).await?);
    assert_eq!(db.expire_check_windows(300).await?, 1);
    assert!(!db.has_expired_check_windows(300).await?);
    assert_eq!(db.expire_check_windows(301).await?, 0);
    assert_eq!(db.next_check_job_at(250).await?, None); // backwards clock does not reopen terminal ID
    let history = db
        .check_job_history(&job)
        .await?
        .ok_or(StoreError::Integrity)?;
    assert_eq!(history.len(), 2);
    assert_eq!(history[1].state, CheckJobState::Cancelled);
    assert_eq!(history[1].recorded_ms, 300);
    assert_eq!(
        db.check_job_status(&job)
            .await?
            .ok_or(StoreError::Integrity)?
            .cancel_reason,
        Some(ai_persistence::CheckCancelReason::WindowExpired)
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn current_claim_sql_and_trigger_enforce_half_open_window() -> TestResult {
    use ai_persistence::CheckWindow;
    let dir = private_dir()?;
    let job = JobId::parse("scheduled")?;
    let db = Instance::initialize(dir.path()).await?;
    db.schedule_check_job(
        &job,
        100,
        CheckWindow {
            not_before_ms: 200,
            expires_ms: 300,
        },
    )
    .await?;
    db.close().await;
    let pool = fixture_pool(dir.path()).await?;
    for t in [199_i64, 300] {
        let claim = sqlx::query(include_str!("../queries/claim_due_check_job.sql"))
            .bind(t)
            .bind(job.as_str())
            .execute(&pool)
            .await?;
        assert_eq!(claim.rows_affected(), 0);
    }
    assert!(sqlx::query("UPDATE maintenance_job SET state='running',started_ms=199,updated_ms=199 WHERE job_id='scheduled'").execute(&pool).await.is_err());
    assert!(
        sqlx::query("UPDATE maintenance_window SET expires_ms=400 WHERE job_id='scheduled'")
            .execute(&pool)
            .await
            .is_err()
    );
    let claim = sqlx::query(include_str!("../queries/claim_due_check_job.sql"))
        .bind(200_i64)
        .bind(job.as_str())
        .execute(&pool)
        .await?;
    assert_eq!(claim.rows_affected(), 1);
    pool.close().await;
    let mut db = Instance::open(dir.path()).await?;
    assert_eq!(db.recover_check_jobs(201).await?, 1);
    assert_eq!(db.next_check_job_at(202).await?, None);
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn scheduled_windows_block_unencrypted_snapshot_and_incomplete_audit() -> TestResult {
    use ai_domain::OwnerId;
    use ai_persistence::CheckWindow;
    let dir = private_dir()?;
    let copies = private_dir()?;
    let candidate = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let mut other = Instance::initialize(candidate.path()).await?;
    let owner = OwnerId::parse("alice")?;
    db.bind_local_owner(42, &owner).await?;
    other.bind_local_owner(42, &owner).await?;
    db.schedule_check_job(
        &JobId::parse("scheduled")?,
        100,
        CheckWindow {
            not_before_ms: 200,
            expires_ms: 300,
        },
    )
    .await?;
    db.expire_check_windows(300).await?;
    let target = copies.path().join("snapshot.sqlite3");
    assert!(matches!(
        db.backup(&target).await,
        Err(StoreError::HistorySnapshotBlocked)
    ));
    assert!(!target.exists());
    assert!(matches!(
        db.audit_restore_candidate(&mut other).await,
        Err(StoreError::RestoreAuditUnavailable)
    ));
    db.close().await;
    other.close().await;
    let report = Instance::backup_preflight(dir.path()).await?;
    assert!(report.fixture_blocked);
    assert_eq!(
        report
            .tables
            .iter()
            .find(|t| t.table == "maintenance_window")
            .map(|t| t.rows),
        Some(1)
    );
    Ok(())
}

#[tokio::test]
async fn queue_snapshot_partitions_at_exact_boundaries_without_mutation() -> TestResult {
    use ai_persistence::CheckWindow;
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    let plain = JobId::parse("plain")?;
    let first = JobId::parse("first")?;
    let later = JobId::parse("later")?;
    let cancelled = JobId::parse("cancelled")?;
    db.queue_check_job(&plain, 100).await?;
    db.schedule_check_job(
        &first,
        101,
        CheckWindow {
            not_before_ms: 200,
            expires_ms: 300,
        },
    )
    .await?;
    db.schedule_check_job(
        &later,
        102,
        CheckWindow {
            not_before_ms: 400,
            expires_ms: 500,
        },
    )
    .await?;
    db.schedule_check_job(
        &cancelled,
        103,
        CheckWindow {
            not_before_ms: 400,
            expires_ms: 500,
        },
    )
    .await?;
    db.cancel_check_job(&cancelled, 150).await?;
    for (at, eligible, future, expired, next) in [
        (199, 1, 2, 0, Some(200)),
        (200, 2, 1, 0, Some(400)),
        (299, 2, 1, 0, Some(400)),
        (300, 1, 1, 1, Some(400)),
        (400, 2, 0, 1, None),
        (500, 1, 0, 2, None),
    ] {
        let q = db.check_queue_snapshot(at).await?;
        assert_eq!(
            (
                q.observed_ms,
                q.queued_total,
                q.eligible,
                q.future,
                q.expired,
                q.running
            ),
            (at, 3, eligible, future, expired, 0)
        );
        assert_eq!(q.next_window_ms, next);
        assert_eq!(q.next_due, Some(plain.clone()));
    }
    assert_eq!(
        db.check_job_status(&first)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Queued
    );
    assert_eq!(db.expire_check_windows(500).await?, 2);
    let q = db.check_queue_snapshot(199).await?;
    assert_eq!(
        (q.queued_total, q.eligible, q.future, q.expired),
        (1, 1, 0, 0)
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn queue_snapshot_separates_temporal_eligibility_from_active_claim() -> TestResult {
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    let empty = db.check_queue_snapshot(100).await?;
    assert_eq!(
        (
            empty.queued_total,
            empty.eligible,
            empty.future,
            empty.expired,
            empty.running
        ),
        (0, 0, 0, 0, 0)
    );
    assert!(empty.next_due.is_none());
    assert!(empty.next_window_ms.is_none());
    let active = JobId::parse("active")?;
    let waiting = JobId::parse("waiting")?;
    db.queue_check_job(&active, 100).await?;
    db.queue_check_job(&waiting, 101).await?;
    db.close().await;
    let pool = fixture_pool(dir.path()).await?;
    let claim = sqlx::query(include_str!("../queries/claim_due_check_job.sql"))
        .bind(110_i64)
        .bind(active.as_str())
        .execute(&pool)
        .await?;
    assert_eq!(claim.rows_affected(), 1);
    pool.close().await;
    let mut db = Instance::open(dir.path()).await?;
    let blocked = db.check_queue_snapshot(120).await?;
    assert_eq!(
        (blocked.queued_total, blocked.eligible, blocked.running),
        (1, 1, 1)
    );
    assert!(blocked.next_due.is_none());
    db.recover_check_jobs(121).await?;
    let ready = db.check_queue_snapshot(122).await?;
    assert_eq!((ready.running, ready.eligible), (0, 1));
    assert_eq!(ready.next_due, Some(waiting));
    assert!(matches!(
        db.check_queue_snapshot(u64::MAX).await,
        Err(StoreError::IntegerRange)
    ));
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn operator_reason_is_terminal_and_invalid_transitions_are_rejected() -> TestResult {
    use ai_persistence::CheckCancelReason;
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    let job = JobId::parse("manual")?;
    let pending = JobId::parse("pending")?;
    db.queue_check_job(&job, 100).await?;
    db.queue_check_job(&pending, 100).await?;
    assert_eq!(
        db.check_job_status(&pending)
            .await?
            .ok_or(StoreError::Integrity)?
            .cancel_reason,
        None
    );
    db.cancel_check_job(&job, 120).await?;
    db.close().await;
    let pool = fixture_pool(dir.path()).await?;
    for statement in [
        "UPDATE maintenance_job SET cancel_reason='restore_quarantine' WHERE job_id='manual'",
        "UPDATE maintenance_job SET state='cancelled' WHERE job_id='pending'",
        "UPDATE maintenance_job SET state='cancelled',cancel_reason='window_expired' WHERE job_id='pending'",
        "UPDATE maintenance_job SET state='cancelled',cancel_reason='restore_quarantine',updated_ms=130 WHERE job_id='pending'",
    ] {
        assert!(sqlx::query(statement).execute(&pool).await.is_err());
    }
    pool.close().await;
    let db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.check_job_status(&job)
            .await?
            .ok_or(StoreError::Integrity)?
            .cancel_reason,
        Some(CheckCancelReason::Operator)
    );
    assert_eq!(
        db.check_job_status(&pending)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Queued
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn rejected_claim_clock_never_starts_or_changes_journal() -> TestResult {
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let job = JobId::parse("guarded")?;
    db.queue_check_job(&job, 100).await?;
    let before = db.check_job_history(&job).await?;
    let outcome = db
        .run_check_job_guarded(&job, |_| Err(StoreError::MaintenanceClock))
        .await;
    assert!(matches!(outcome, Err(StoreError::MaintenanceClock)));
    assert_eq!(
        db.check_job_status(&job)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Queued
    );
    assert_eq!(db.check_job_history(&job).await?, before);
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    assert_eq!(db.run_check_job(&job).await?, CheckJobState::Passed);
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn rejected_finish_clock_is_recovered_as_unknown_without_replay() -> TestResult {
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let job = JobId::parse("guarded")?;
    db.queue_check_job(&job, 100).await?;
    let mut observations = 0;
    let outcome = db
        .run_check_job_guarded(&job, |_| {
            observations += 1;
            if observations == 1 {
                Ok(())
            } else {
                Err(StoreError::MaintenanceClock)
            }
        })
        .await;
    assert_eq!(observations, 2);
    assert!(matches!(outcome, Err(StoreError::MaintenanceClock)));
    let running = db
        .check_job_status(&job)
        .await?
        .ok_or(StoreError::Integrity)?;
    assert_eq!(running.state, CheckJobState::Running);
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    assert_eq!(db.recover_check_jobs(running.updated_ms).await?, 1);
    assert_eq!(
        db.check_job_status(&job)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Unknown
    );
    assert!(matches!(
        db.run_check_job(&job).await,
        Err(StoreError::JobTransition)
    ));
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn exact_recovery_is_observational_then_fenced_and_never_replays() -> TestResult {
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let job = JobId::parse("reviewed")?;
    let untouched = JobId::parse("untouched")?;
    db.queue_check_job(&job, 100).await?;
    db.queue_check_job(&untouched, 100).await?;
    assert_eq!(db.preview_check_recovery(&job).await?, None);
    let mut samples = 0;
    let interrupted = db
        .run_check_job_guarded(&job, |_| {
            samples += 1;
            if samples == 1 {
                Ok(())
            } else {
                Err(StoreError::MaintenanceClock)
            }
        })
        .await;
    assert!(matches!(interrupted, Err(StoreError::MaintenanceClock)));
    let before = db
        .check_job_history(&job)
        .await?
        .ok_or(StoreError::Integrity)?;
    let preview = db
        .preview_check_recovery(&job)
        .await?
        .ok_or(StoreError::Integrity)?;
    assert_eq!(preview.history_seq, 2);
    assert_eq!(db.check_job_history(&job).await?, Some(before.clone()));
    assert_eq!(db.preview_check_recovery(&untouched).await?, None);
    db.close().await;

    let mut db = Instance::open(dir.path()).await?;
    let mut stale = preview.clone();
    stale.updated_ms += 1;
    assert!(matches!(
        db.recover_check_job_exact(&stale, 0).await,
        Err(StoreError::CheckRecoveryStale)
    ));
    stale = preview.clone();
    stale.history_seq -= 1;
    assert!(matches!(
        db.recover_check_job_exact(&stale, 0).await,
        Err(StoreError::CheckRecoveryStale)
    ));
    assert_eq!(db.check_job_history(&job).await?, Some(before.clone()));

    let receipt = db.recover_check_job_exact(&preview, 0).await?;
    assert_eq!(receipt.history_seq, 3);
    assert_eq!(receipt.recorded_ms, preview.updated_ms);
    assert!(matches!(
        db.recover_check_job_exact(&preview, 0).await,
        Err(StoreError::CheckRecoveryStale)
    ));
    assert!(matches!(
        db.run_check_job(&job).await,
        Err(StoreError::JobTransition)
    ));
    db.close().await;

    let db = Instance::open(dir.path()).await?;
    let after = db
        .check_job_history(&job)
        .await?
        .ok_or(StoreError::Integrity)?;
    assert_eq!(after.len(), before.len() + 1);
    assert_eq!(
        after.as_slice().get(..before.len()),
        Some(before.as_slice())
    );
    assert_eq!(
        after.last().map(|event| event.state),
        Some(CheckJobState::Unknown)
    );
    assert_eq!(
        db.check_job_status(&untouched)
            .await?
            .map(|status| status.state),
        Some(CheckJobState::Queued)
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn exact_recovery_rolls_back_if_its_receipt_cannot_be_written() -> TestResult {
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    let job = JobId::parse("reviewed")?;
    db.queue_check_job(&job, 100).await?;
    db.close().await;
    let pool = fixture_pool(dir.path()).await?;
    sqlx::query(include_str!("../queries/claim_check_job.sql"))
        .bind(110_i64)
        .bind(job.as_str())
        .execute(&pool)
        .await?;
    sqlx::query(
        "CREATE TRIGGER test_fail_unknown BEFORE INSERT ON maintenance_history
        WHEN NEW.state = 'unknown' BEGIN SELECT RAISE(ABORT, 'fixture failure'); END",
    )
    .execute(&pool)
    .await?;
    pool.close().await;

    let mut db = Instance::open(dir.path()).await?;
    let preview = db
        .preview_check_recovery(&job)
        .await?
        .ok_or(StoreError::Integrity)?;
    let before = db.check_job_history(&job).await?;
    assert!(matches!(
        db.recover_check_job_exact(&preview, 120).await,
        Err(StoreError::Sql(_))
    ));
    assert_eq!(db.preview_check_recovery(&job).await?, Some(preview));
    assert_eq!(db.check_job_history(&job).await?, before);
    db.close().await;
    Ok(())
}
