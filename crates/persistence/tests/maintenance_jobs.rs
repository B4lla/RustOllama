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
async fn queue_snapshot_classifies_without_mutating_and_excludes_terminal_jobs() -> TestResult {
    use ai_persistence::CheckWindow;
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    let manual = JobId::parse("manual")?;
    let scheduled = JobId::parse("scheduled")?;
    let terminal = JobId::parse("terminal")?;
    db.queue_check_job(&manual, 100).await?;
    db.schedule_check_job(
        &scheduled,
        100,
        CheckWindow {
            not_before_ms: 200,
            expires_ms: 300,
        },
    )
    .await?;
    db.schedule_check_job(
        &terminal,
        100,
        CheckWindow {
            not_before_ms: 200,
            expires_ms: 300,
        },
    )
    .await?;
    db.cancel_check_job(&terminal, 150).await?;
    for (at, due, future, expired, next) in [
        (199, 0, 1, 0, Some(200)),
        (200, 1, 0, 0, None),
        (299, 1, 0, 0, None),
        (300, 0, 0, 1, None),
    ] {
        let queue = db.check_queue_snapshot(at).await?;
        assert_eq!((queue.queued, queue.running, queue.unscheduled), (2, 0, 1));
        assert_eq!(
            (queue.due, queue.future, queue.expired, queue.next_window_ms),
            (due, future, expired, next)
        );
        assert_eq!(queue.observed_ms, at);
        assert!(queue.dispatch_pending());
    }
    assert_eq!(
        db.check_job_status(&scheduled)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Queued
    );
    assert_eq!(db.expire_check_windows(300).await?, 1);
    let queue = db.check_queue_snapshot(250).await?;
    assert_eq!((queue.queued, queue.due, queue.expired), (1, 0, 0));
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn queue_candidate_and_pending_page_survive_reopen_and_recovery() -> TestResult {
    use ai_persistence::CheckWindow;
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    let a = JobId::parse("a")?;
    let b = JobId::parse("b")?;
    let c = JobId::parse("c")?;
    let future = JobId::parse("future")?;
    db.queue_check_job(&b, 100).await?;
    db.queue_check_job(&a, 100).await?;
    db.queue_check_job(&c, 100).await?;
    db.schedule_check_job(
        &future,
        50,
        CheckWindow {
            not_before_ms: 200,
            expires_ms: 300,
        },
    )
    .await?;
    let empty = db.list_pending_check_jobs(Some(&future), 1).await?;
    assert!(empty.records.is_empty() && empty.next.is_none());
    assert!(matches!(
        db.list_pending_check_jobs(None, 0).await,
        Err(StoreError::InvalidJobPage)
    ));
    assert!(matches!(
        db.list_pending_check_jobs(None, 17).await,
        Err(StoreError::InvalidJobPage)
    ));
    assert_eq!(
        db.check_queue_snapshot(199).await?.next_job,
        Some(a.clone())
    );
    assert_eq!(
        db.check_queue_snapshot(200).await?.next_job,
        Some(future.clone())
    );
    assert_eq!(db.next_check_job_at(300).await?, Some(a.clone()));
    db.cancel_check_job(&c, 150).await?;
    let page = db.list_pending_check_jobs(None, 2).await?;
    assert_eq!(
        page.records
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        vec!["a", "b"]
    );
    assert_eq!(page.next, Some(b.clone()));
    let last = db.list_pending_check_jobs(page.next.as_ref(), 2).await?;
    assert_eq!(last.records[0].id, future);
    assert!(last.next.is_none());
    db.close().await;

    let pool = fixture_pool(dir.path()).await?;
    let claim = sqlx::query(include_str!("../queries/claim_due_check_job.sql"))
        .bind(160_i64)
        .bind(a.as_str())
        .execute(&pool)
        .await?;
    assert_eq!(claim.rows_affected(), 1);
    pool.close().await;

    let mut db = Instance::open(dir.path()).await?;
    let blocked = db.check_queue_snapshot(200).await?;
    assert_eq!(blocked.running, 1);
    assert!(blocked.next_job.is_none() && !blocked.dispatch_pending());
    assert!(db.next_check_job_at(200).await?.is_none());
    assert_eq!(db.recover_check_jobs(201).await?, 1);
    assert_eq!(db.recover_check_jobs(202).await?, 0);
    assert_eq!(
        db.check_job_status(&a)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Unknown
    );
    assert_eq!(
        db.check_queue_snapshot(202).await?.next_job,
        Some(future.clone())
    );
    assert_eq!(db.expire_check_windows(300).await?, 1);
    assert_eq!(
        db.check_queue_snapshot(250).await?.next_job,
        Some(b.clone())
    );
    let page = db.list_pending_check_jobs(None, 16).await?;
    assert_eq!(page.records.len(), 1);
    assert_eq!(page.records[0].id, b);
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn atomic_mixed_admission_rolls_back_on_conflict_and_invalid_window() -> TestResult {
    use ai_persistence::{CHECK_BATCH_LIMIT, CheckAdmission, CheckWindow};
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    let a = JobId::parse("a")?;
    let b = JobId::parse("b")?;
    let existing = JobId::parse("existing")?;
    db.queue_check_job(&existing, 100).await?;
    let entry = |id: &JobId, window| CheckAdmission {
        id: id.clone(),
        window,
    };
    let window = Some(CheckWindow {
        not_before_ms: 200,
        expires_ms: 300,
    });
    assert!(matches!(
        db.admit_check_jobs(&[], 100).await,
        Err(StoreError::InvalidJobBatch)
    ));
    assert!(matches!(
        db.admit_check_jobs(&[entry(&a, None), entry(&a, window)], 100)
            .await,
        Err(StoreError::InvalidJobBatch)
    ));
    let too_many = (0..=CHECK_BATCH_LIMIT)
        .map(|i| {
            Ok(CheckAdmission {
                id: JobId::parse(&format!("extra-{i}"))?,
                window: None,
            })
        })
        .collect::<Result<Vec<_>, Box<dyn Error>>>()?;
    assert!(matches!(
        db.admit_check_jobs(&too_many, 100).await,
        Err(StoreError::InvalidJobBatch)
    ));
    assert!(
        db.admit_check_jobs(&[entry(&a, window), entry(&existing, None)], 100)
            .await
            .is_err()
    );
    assert!(db.check_job_detail(&a).await?.is_none());
    assert!(db.check_job_history(&a).await?.is_none());
    assert!(db.check_job_window(&a).await?.is_none());
    assert!(
        db.admit_check_jobs(
            &[
                entry(&a, None),
                entry(
                    &b,
                    Some(CheckWindow {
                        not_before_ms: 99,
                        expires_ms: 200
                    })
                )
            ],
            100
        )
        .await
        .is_err()
    );
    assert!(db.check_job_status(&a).await?.is_none());
    db.admit_check_jobs(&[entry(&a, window), entry(&b, None)], 100)
        .await?;
    assert_eq!(db.check_queue_snapshot(150).await?.queued, 3);
    assert_eq!(
        db.check_job_detail(&a)
            .await?
            .ok_or(StoreError::Integrity)?
            .window,
        window
    );
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.check_job_history(&a)
            .await?
            .ok_or(StoreError::Integrity)?
            .len(),
        1
    );
    assert!(db.admit_check_jobs(&[entry(&a, None)], 100).await.is_err());
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn atomic_cancellation_rejects_missing_terminal_running_and_duplicate_ids() -> TestResult {
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    let a = JobId::parse("a")?;
    let b = JobId::parse("b")?;
    let c = JobId::parse("c")?;
    let missing = JobId::parse("missing")?;
    for id in [&a, &b, &c] {
        db.queue_check_job(id, 100).await?;
    }
    db.cancel_check_job(&c, 110).await?;
    for ids in [
        vec![a.clone(), missing],
        vec![a.clone(), c.clone()],
        vec![a.clone(), a.clone()],
    ] {
        assert!(db.cancel_check_jobs(&ids, 120).await.is_err());
        assert_eq!(
            db.check_job_status(&a)
                .await?
                .ok_or(StoreError::Integrity)?
                .state,
            CheckJobState::Queued
        );
    }
    db.close().await;
    let pool = fixture_pool(dir.path()).await?;
    sqlx::query(include_str!("../queries/claim_due_check_job.sql"))
        .bind(130_i64)
        .bind(b.as_str())
        .execute(&pool)
        .await?;
    pool.close().await;
    let mut db = Instance::open(dir.path()).await?;
    assert!(
        db.cancel_check_jobs(&[a.clone(), b.clone()], 140)
            .await
            .is_err()
    );
    assert_eq!(
        db.check_job_history(&a)
            .await?
            .ok_or(StoreError::Integrity)?
            .len(),
        1
    );
    assert_eq!(db.recover_check_queue(150).await?.changed, 1);
    db.queue_check_job(&JobId::parse("d")?, 160).await?;
    db.cancel_check_jobs(&[a.clone(), JobId::parse("d")?], 170)
        .await?;
    assert_eq!(
        db.check_job_history(&a)
            .await?
            .ok_or(StoreError::Integrity)?
            .len(),
        2
    );
    assert_eq!(
        db.check_job_status(&b)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Unknown
    );
    assert_eq!(db.check_queue_snapshot(180).await?.queued, 0);
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn joined_inventory_keeps_terminal_windows_and_pages_without_mutation() -> TestResult {
    use ai_persistence::{CheckInventory, CheckWindow};
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    let manual = JobId::parse("a")?;
    let expired = JobId::parse("b")?;
    let terminal = JobId::parse("c")?;
    let future = JobId::parse("d")?;
    db.queue_check_job(&manual, 100).await?;
    for (id, start, end) in [
        (&expired, 120, 140),
        (&terminal, 200, 300),
        (&future, 200, 300),
    ] {
        db.schedule_check_job(
            id,
            100,
            CheckWindow {
                not_before_ms: start,
                expires_ms: end,
            },
        )
        .await?;
    }
    db.cancel_check_job(&terminal, 110).await?;
    let before = db.check_queue_snapshot(150).await?;
    assert_eq!(before.eligible(), 1);
    assert_eq!(before.queued_total(), 3);
    assert_eq!(before.next_due(), Some(&manual));
    let all = db.list_check_details(CheckInventory::All, None, 2).await?;
    assert_eq!(
        all.records
            .iter()
            .map(|r| r.eligibility(150))
            .collect::<Vec<_>>(),
        vec!["unscheduled", "expired"]
    );
    assert_eq!(all.next, Some(expired.clone()));
    let next = db
        .list_check_details(CheckInventory::All, all.next.as_ref(), 2)
        .await?;
    assert_eq!(
        next.records
            .iter()
            .map(|r| r.eligibility(150))
            .collect::<Vec<_>>(),
        vec!["terminal_or_running", "future"]
    );
    assert!(next.next.is_none());
    let pending = db
        .list_check_details(CheckInventory::Pending, None, 16)
        .await?;
    assert_eq!(
        pending
            .records
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        vec!["a", "b", "d"]
    );
    let scheduled = db.list_scheduled_checks(None, 16).await?;
    assert_eq!(
        scheduled
            .records
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        vec!["b", "c", "d"]
    );
    assert!(matches!(
        db.list_check_details(CheckInventory::All, None, 17).await,
        Err(StoreError::InvalidJobPage)
    ));
    assert_eq!(db.check_queue_snapshot(150).await?, before);
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn expiry_and_recovery_reports_match_committed_state_and_never_replay() -> TestResult {
    use ai_persistence::CheckWindow;
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    for i in 0..129 {
        db.schedule_check_job(
            &JobId::parse(&format!("expired-{i:03}"))?,
            100,
            CheckWindow {
                not_before_ms: 120,
                expires_ms: 140,
            },
        )
        .await?;
    }
    let active = JobId::parse("active")?;
    let next = JobId::parse("next")?;
    db.queue_check_job(&active, 100).await?;
    db.queue_check_job(&next, 110).await?;
    db.close().await;
    let pool = fixture_pool(dir.path()).await?;
    sqlx::query(include_str!("../queries/claim_due_check_job.sql"))
        .bind(130_i64)
        .bind(active.as_str())
        .execute(&pool)
        .await?;
    pool.close().await;
    let mut db = Instance::open(dir.path()).await?;
    let first = db.expire_check_queue(150).await?;
    assert_eq!(first.changed, 128);
    assert_eq!(first.snapshot.expired, 1);
    assert_eq!(first.snapshot.running, 1);
    assert!(!first.snapshot.dispatch_pending());
    assert_eq!(first.snapshot, db.check_queue_snapshot(150).await?);
    let recovery = db.recover_check_queue(151).await?;
    assert_eq!(recovery.changed, 1);
    assert_eq!(recovery.snapshot.next_job, Some(next.clone()));
    assert_eq!(db.recover_check_queue(152).await?.changed, 0);
    let final_batch = db.expire_check_queue(153).await?;
    assert_eq!(final_batch.changed, 1);
    assert_eq!(final_batch.snapshot.expired, 0);
    assert_eq!(final_batch.snapshot.next_job, Some(next.clone()));
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    assert_eq!(db.check_queue_snapshot(154).await?.next_job, Some(next));
    assert_eq!(
        db.check_job_status(&active)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Unknown
    );
    assert_eq!(db.summarize_check_jobs().await?.cancelled, 129);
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
async fn durable_clock_floor_blocks_dispatch_after_backward_restart() -> TestResult {
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    db.ensure_check_clock_floor(0).await?;
    let job = JobId::parse("future-projection")?;
    db.queue_check_job(&job, 500).await?;
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    assert!(matches!(
        db.ensure_check_clock_floor(499).await,
        Err(StoreError::MaintenanceClock)
    ));
    assert_eq!(db.recover_check_jobs(499).await?, 0);
    assert_eq!(
        db.check_job_status(&job)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Queued
    );
    db.ensure_check_clock_floor(500).await?;
    db.ensure_check_clock_floor(501).await?;
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn backward_restart_can_recover_unknown_without_lowering_floor() -> TestResult {
    let dir = private_dir()?;
    let job = JobId::parse("interrupted-clock")?;
    let db = Instance::initialize(dir.path()).await?;
    db.queue_check_job(&job, 100).await?;
    db.close().await;
    let pool = fixture_pool(dir.path()).await?;
    sqlx::query(include_str!("../queries/claim_check_job.sql"))
        .bind(500_i64)
        .bind(job.as_str())
        .execute(&pool)
        .await?;
    pool.close().await;
    let mut db = Instance::open(dir.path()).await?;
    assert_eq!(db.recover_check_jobs(499).await?, 1);
    assert_eq!(db.recover_check_jobs(499).await?, 0);
    let status = db
        .check_job_status(&job)
        .await?
        .ok_or(StoreError::Integrity)?;
    assert_eq!(status.state, CheckJobState::Unknown);
    assert_eq!(status.updated_ms, 500);
    assert!(matches!(
        db.ensure_check_clock_floor(499).await,
        Err(StoreError::MaintenanceClock)
    ));
    db.ensure_check_clock_floor(500).await?;
    assert_eq!(db.next_check_job_at(500).await?, None);
    assert!(matches!(
        db.run_check_job(&job).await,
        Err(StoreError::JobTransition)
    ));
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn guarded_expiry_rejection_preserves_queue_and_history() -> TestResult {
    use ai_persistence::CheckWindow;
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let job = JobId::parse("expiry-guard")?;
    db.schedule_check_job(
        &job,
        100,
        CheckWindow {
            not_before_ms: 200,
            expires_ms: 300,
        },
    )
    .await?;
    let before = db.check_job_history(&job).await?;
    assert!(matches!(
        db.expire_check_windows_guarded(|_| Err(StoreError::MaintenanceClock))
            .await,
        Err(StoreError::MaintenanceClock)
    ));
    assert_eq!(db.check_job_history(&job).await?, before);
    assert_eq!(
        db.check_job_status(&job)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Queued
    );
    assert_eq!(db.expire_check_windows_guarded(|_| Ok(())).await?, 1);
    assert_eq!(db.expire_check_windows_guarded(|_| Ok(())).await?, 0);
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn guarded_expiry_rejects_durable_floor_ahead_of_clock() -> TestResult {
    use ai_persistence::CheckWindow;
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let expired = JobId::parse("expired")?;
    let future = JobId::parse("future-floor")?;
    db.schedule_check_job(
        &expired,
        100,
        CheckWindow {
            not_before_ms: 200,
            expires_ms: 300,
        },
    )
    .await?;
    db.queue_check_job(&future, i64::MAX as u64).await?;
    assert!(matches!(
        db.expire_check_windows_guarded(|_| Ok(())).await,
        Err(StoreError::MaintenanceClock)
    ));
    assert_eq!(
        db.check_job_status(&expired)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Queued
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn abnormal_recovery_preserves_projection_and_never_replays() -> TestResult {
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let job = JobId::parse("unknown-outcome")?;
    db.queue_check_job(&job, 100).await?;
    let mut observations = 0;
    assert!(matches!(
        db.run_check_job_guarded(&job, |_| {
            observations += 1;
            if observations == 1 {
                Ok(())
            } else {
                Err(StoreError::MaintenanceClock)
            }
        })
        .await,
        Err(StoreError::MaintenanceClock)
    ));
    let running = db
        .check_job_status(&job)
        .await?
        .ok_or(StoreError::Integrity)?;
    assert_eq!(running.state, CheckJobState::Running);
    assert_eq!(db.recover_check_jobs_preserving_timestamp().await?, 1);
    assert_eq!(db.recover_check_jobs_preserving_timestamp().await?, 0);
    let status = db
        .check_job_status(&job)
        .await?
        .ok_or(StoreError::Integrity)?;
    assert_eq!(status.state, CheckJobState::Unknown);
    assert_eq!(status.updated_ms, running.updated_ms);
    assert_eq!(status.started_ms, running.started_ms);
    let journal = db
        .check_job_history(&job)
        .await?
        .ok_or(StoreError::Integrity)?;
    assert_eq!(journal.len(), 3);
    assert_eq!(journal[2].state, CheckJobState::Unknown);
    assert_eq!(journal[2].recorded_ms, running.updated_ms);
    assert!(matches!(
        db.run_check_job(&job).await,
        Err(StoreError::JobTransition)
    ));
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    assert_eq!(db.recover_check_jobs_preserving_timestamp().await?, 0);
    assert_eq!(db.check_job_status(&job).await?, Some(status));
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn guarded_queue_receipt_uses_real_sample_and_keeps_backlog_atomic() -> TestResult {
    use ai_persistence::CheckWindow;
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    for i in 0..129 {
        db.schedule_check_job(
            &JobId::parse(&format!("expired-{i:03}"))?,
            100,
            CheckWindow {
                not_before_ms: 200,
                expires_ms: 300,
            },
        )
        .await?;
    }
    let job = JobId::parse("ready")?;
    db.queue_check_job(&job, 100).await?;
    let before = db.check_queue_snapshot(301).await?;
    assert!(matches!(
        db.expire_check_queue_guarded(|_| Err(StoreError::MaintenanceClock))
            .await,
        Err(StoreError::MaintenanceClock)
    ));
    assert_eq!(db.check_queue_snapshot(301).await?, before);
    let mut sampled = None;
    let report = db
        .expire_check_queue_guarded(|at| {
            sampled = Some(at);
            Ok(())
        })
        .await?;
    assert_eq!(report.changed, 128);
    assert_eq!(Some(report.snapshot.observed_ms), sampled);
    assert_eq!(report.snapshot.expired, 1);
    assert_eq!(report.snapshot.next_job, Some(job.clone()));
    let final_batch = db.expire_check_queue_guarded(|_| Ok(())).await?;
    assert_eq!(final_batch.changed, 1);
    assert_eq!(final_batch.snapshot.expired, 0);
    assert_eq!(db.summarize_check_jobs().await?.cancelled, 129);
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn guarded_claim_rejects_future_projection_from_another_job() -> TestResult {
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let job = JobId::parse("ready")?;
    db.queue_check_job(&job, 100).await?;
    db.queue_check_job(&JobId::parse("future-floor")?, i64::MAX as u64)
        .await?;
    let before = db.check_job_history(&job).await?;
    assert!(matches!(
        db.run_check_job_guarded(&job, |_| Ok(())).await,
        Err(StoreError::MaintenanceClock)
    ));
    assert_eq!(db.check_job_history(&job).await?, before);
    assert_eq!(
        db.check_job_status(&job)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Queued
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn atomic_next_dispatch_skips_expired_and_terminal_jobs_in_stable_order() -> TestResult {
    use ai_persistence::{CheckDispatchOutcome, CheckWindow};
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let expired = JobId::parse("expired")?;
    let first = JobId::parse("a")?;
    let second = JobId::parse("b")?;
    let terminal = JobId::parse("terminal")?;
    db.schedule_check_job(
        &expired,
        50,
        CheckWindow {
            not_before_ms: 60,
            expires_ms: 70,
        },
    )
    .await?;
    db.queue_check_job(&second, 100).await?;
    db.queue_check_job(&first, 100).await?;
    db.queue_check_job(&terminal, 80).await?;
    db.cancel_check_job(&terminal, 90).await?;
    for id in [&first, &second] {
        assert_eq!(
            db.run_next_check_job_guarded(|_| Ok(())).await?,
            CheckDispatchOutcome::Completed {
                id: id.clone(),
                state: CheckJobState::Passed
            }
        );
        assert_eq!(
            db.check_job_history(id)
                .await?
                .ok_or(StoreError::Integrity)?
                .len(),
            3
        );
    }
    let idle = db.run_next_check_job_guarded(|_| Ok(())).await?;
    let CheckDispatchOutcome::Idle(snapshot) = idle else {
        return Err(StoreError::Integrity.into());
    };
    assert_eq!(snapshot.expired, 1);
    assert!(!snapshot.dispatch_pending());
    assert_eq!(
        db.check_job_history(&expired)
            .await?
            .ok_or(StoreError::Integrity)?
            .len(),
        1
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn atomic_next_dispatch_idle_and_preclaim_veto_are_observational() -> TestResult {
    use ai_persistence::CheckDispatchOutcome;
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let mut sample = None;
    let CheckDispatchOutcome::Idle(snapshot) = db
        .run_next_check_job_guarded(|at| {
            sample = Some(at);
            Ok(())
        })
        .await?
    else {
        return Err(StoreError::Integrity.into());
    };
    assert_eq!(Some(snapshot.observed_ms), sample);
    assert_eq!(snapshot.queued, 0);
    let id = JobId::parse("ready")?;
    db.queue_check_job(&id, 100).await?;
    let before = db.check_job_history(&id).await?;
    assert!(matches!(
        db.run_next_check_job_guarded(|_| Err(StoreError::MaintenanceClock))
            .await,
        Err(StoreError::MaintenanceClock)
    ));
    assert_eq!(db.check_job_history(&id).await?, before);
    assert_eq!(
        db.check_job_status(&id)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Queued
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn atomic_next_dispatch_never_retries_uncertain_claim_after_finish_veto() -> TestResult {
    use ai_persistence::CheckDispatchOutcome;
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let first = JobId::parse("first")?;
    let second = JobId::parse("second")?;
    db.queue_check_job(&first, 100).await?;
    db.queue_check_job(&second, 101).await?;
    let mut samples = 0;
    assert!(matches!(
        db.run_next_check_job_guarded(|_| {
            samples += 1;
            if samples == 1 {
                Ok(())
            } else {
                Err(StoreError::MaintenanceClock)
            }
        })
        .await,
        Err(StoreError::MaintenanceClock)
    ));
    let CheckDispatchOutcome::Idle(blocked) = db.run_next_check_job_guarded(|_| Ok(())).await?
    else {
        return Err(StoreError::Integrity.into());
    };
    assert_eq!(blocked.running, 1);
    assert!(!blocked.dispatch_pending());
    assert_eq!(db.recover_check_jobs_preserving_timestamp().await?, 1);
    assert_eq!(
        db.run_next_check_job_guarded(|_| Ok(())).await?,
        CheckDispatchOutcome::Completed {
            id: second,
            state: CheckJobState::Passed
        }
    );
    assert_eq!(
        db.check_job_status(&first)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Unknown
    );
    assert_eq!(
        db.check_job_history(&first)
            .await?
            .ok_or(StoreError::Integrity)?
            .len(),
        3
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn guarded_startup_with_unreliable_clock_recovers_runs_and_jobs_atomically() -> TestResult {
    use ai_domain::{
        CorrelationId, Origin, OwnerId, RunEvent, RunEventInput, RunId, RunState, Version,
    };
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let owner = OwnerId::parse("owner")?;
    let run = RunId::parse("active")?;
    let queued = RunId::parse("queued-run")?;
    let correlation = CorrelationId::parse("corr")?;
    for (id, seq, timestamp, state) in [
        (&run, 1, 100, RunState::Queued),
        (&run, 2, 200, RunState::RunningTool),
        (&queued, 1, 110, RunState::Queued),
    ] {
        db.append_event(&RunEvent::new(RunEventInput {
            run: id.clone(),
            owner: owner.clone(),
            correlation: correlation.clone(),
            version: Version::V1,
            sequence: seq,
            created_ms: 100,
            timestamp_ms: timestamp,
            origin: Origin::Local,
            state,
        })?)
        .await?;
    }
    let job = JobId::parse("active-check")?;
    db.queue_check_job(&job, 100).await?;
    let mut samples = 0;
    assert!(matches!(
        db.run_check_job_guarded(&job, |_| {
            samples += 1;
            if samples == 1 {
                Ok(())
            } else {
                Err(StoreError::MaintenanceClock)
            }
        })
        .await,
        Err(StoreError::MaintenanceClock)
    ));
    let prior = db
        .check_job_status(&job)
        .await?
        .ok_or(StoreError::Integrity)?;
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    let recovery = db
        .recover_interrupted_guarded(|| Err(StoreError::MaintenanceClock))
        .await?;
    assert!(recovery.clock_blocked);
    assert_eq!(recovery.report.interrupted, 1);
    assert_eq!(recovery.report.unknown_maintenance_jobs, 1);
    let records = db.events_after(&owner, &run, 0, 10).await?;
    assert_eq!(records.len(), 3);
    assert_eq!(records[2].event.state(), RunState::Interrupted);
    assert_eq!(records[2].event.timestamp_ms(), 200);
    assert_eq!(db.events_after(&owner, &queued, 0, 10).await?.len(), 1);
    let status = db
        .check_job_status(&job)
        .await?
        .ok_or(StoreError::Integrity)?;
    assert_eq!(status.state, CheckJobState::Unknown);
    assert_eq!(status.updated_ms, prior.updated_ms);
    let repeated = db
        .recover_interrupted_guarded(|| Err(StoreError::MaintenanceClock))
        .await?;
    assert!(repeated.clock_blocked);
    assert_eq!(repeated.report.interrupted, 0);
    assert_eq!(repeated.report.unknown_maintenance_jobs, 0);
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn guarded_startup_rejects_future_run_floor_and_keeps_projection_time() -> TestResult {
    use ai_domain::{
        CorrelationId, Origin, OwnerId, RunEvent, RunEventInput, RunId, RunState, Version,
    };
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let owner = OwnerId::parse("owner")?;
    let run = RunId::parse("future-run")?;
    let correlation = CorrelationId::parse("corr")?;
    for (sequence, timestamp_ms, state) in [(1, 100, RunState::Queued), (2, 500, RunState::Model)] {
        db.append_event(&RunEvent::new(RunEventInput {
            run: run.clone(),
            owner: owner.clone(),
            correlation: correlation.clone(),
            version: Version::V1,
            sequence,
            created_ms: 100,
            timestamp_ms,
            origin: Origin::Local,
            state,
        })?)
        .await?;
    }
    let recovery = db.recover_interrupted_guarded(|| Ok(499)).await?;
    assert!(recovery.clock_blocked);
    assert_eq!(recovery.report.interrupted, 1);
    let records = db.events_after(&owner, &run, 0, 10).await?;
    assert_eq!(records[2].event.timestamp_ms(), 500);
    assert_eq!(records[2].event.state(), RunState::Interrupted);
    let recovery = db.recover_interrupted_guarded(|| Ok(500)).await?;
    assert!(!recovery.clock_blocked);
    assert_eq!(recovery.report.interrupted, 0);
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn guarded_startup_database_failure_never_commits_partial_recovery() -> TestResult {
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    let job = JobId::parse("active-check")?;
    db.queue_check_job(&job, 100).await?;
    db.close().await;
    let pool = fixture_pool(dir.path()).await?;
    sqlx::query(include_str!("../queries/claim_check_job.sql"))
        .bind(110_i64)
        .bind(job.as_str())
        .execute(&pool)
        .await?;
    // Active run without matching journal: preflight must refuse before sample.
    sqlx::query("INSERT INTO run VALUES('owner','bad','corr',100,200,2,'model')")
        .execute(&pool)
        .await?;
    pool.close().await;
    let mut db = Instance::open(dir.path()).await?;
    let mut sampled = false;
    let result = db
        .recover_interrupted_guarded(|| {
            sampled = true;
            Ok(300)
        })
        .await;
    assert!(matches!(result, Err(StoreError::Integrity)));
    assert!(!sampled);
    // A parent-side or abnormal-exit fallback must not bypass preflight.
    assert!(matches!(
        db.recover_check_jobs_preserving_timestamp().await,
        Err(StoreError::Integrity)
    ));
    assert_eq!(
        db.check_job_status(&job)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Running
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn queue_snapshot_partitions_temporal_states_without_mutating_history() -> TestResult {
    use ai_persistence::CheckWindow;
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    let immediate = JobId::parse("immediate")?;
    let scheduled = JobId::parse("scheduled")?;
    db.queue_check_job(&immediate, 100).await?;
    db.schedule_check_job(
        &scheduled,
        100,
        CheckWindow {
            not_before_ms: 200,
            expires_ms: 300,
        },
    )
    .await?;
    let before = db.check_job_history(&scheduled).await?;
    for (time, eligible, future, expired, next) in [
        (199, 1, 1, 0, Some(200)),
        (200, 2, 0, 0, None),
        (299, 2, 0, 0, None),
        (300, 1, 0, 1, None),
    ] {
        let snapshot = db.check_queue_snapshot(time).await?;
        assert_eq!(
            (
                snapshot.observed_ms,
                snapshot.queued,
                snapshot.eligible(),
                snapshot.future,
                snapshot.expired,
                snapshot.next_window_ms
            ),
            (time, 2, eligible, future, expired, next)
        );
        assert!(snapshot.dispatch_pending());
    }
    assert_eq!(db.check_job_history(&scheduled).await?, before);
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn queue_snapshot_distinguishes_eligible_from_available_while_running() -> TestResult {
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    db.queue_check_job(&JobId::parse("active")?, 100).await?;
    db.queue_check_job(&JobId::parse("queued")?, 100).await?;
    db.close().await;
    let pool = fixture_pool(dir.path()).await?;
    sqlx::query(include_str!("../queries/claim_check_job.sql"))
        .bind(110_i64)
        .bind("active")
        .execute(&pool)
        .await?;
    pool.close().await;
    let db = Instance::open(dir.path()).await?;
    let snapshot = db.check_queue_snapshot(120).await?;
    assert_eq!(
        (snapshot.queued, snapshot.eligible(), snapshot.running),
        (1, 1, 1)
    );
    assert!(!snapshot.dispatch_pending());
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn guarded_claim_rejects_future_floor_without_changing_history() -> TestResult {
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let job = JobId::parse("normal")?;
    db.queue_check_job(&job, 100).await?;
    db.queue_check_job(&JobId::parse("future")?, i64::MAX as u64)
        .await?;
    let before = db.check_job_history(&job).await?;
    assert!(matches!(
        db.run_check_job_guarded(&job, |_| Ok(())).await,
        Err(StoreError::MaintenanceClock)
    ));
    assert_eq!(db.check_job_history(&job).await?, before);
    assert_eq!(
        db.check_job_status(&job)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Queued
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn stale_run_completion_cannot_cross_recovery_fence_or_recreate_run() -> TestResult {
    use ai_domain::{
        CorrelationId, Origin, OwnerId, RunEvent, RunEventInput, RunId, RunState, Version,
    };
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    let owner = OwnerId::parse("owner")?;
    let run = RunId::parse("active")?;
    let missing = RunId::parse("missing")?;
    let correlation = CorrelationId::parse("corr")?;
    let event = |run: &RunId, sequence, timestamp_ms, state| {
        RunEvent::new(RunEventInput {
            run: run.clone(),
            owner: owner.clone(),
            correlation: correlation.clone(),
            version: Version::V1,
            sequence,
            created_ms: 100,
            timestamp_ms,
            origin: Origin::ExternalProvider,
            state,
        })
    };
    let start = event(&run, 1, 100, RunState::Queued)?;
    let running = event(&run, 2, 200, RunState::Model)?;
    let finish = event(&run, 3, 300, RunState::Completed)?;
    db.append_event(&start).await?;
    assert!(matches!(
        db.append_event_if_current(&running, 1, RunState::Preparing)
            .await,
        Err(StoreError::InvalidEvent)
    ));
    db.append_event_if_current(&running, 1, RunState::Queued)
        .await?;
    assert!(matches!(
        db.append_event_if_current(&running, 1, RunState::Queued)
            .await,
        Err(StoreError::InvalidEvent)
    ));
    let missing_finish = event(&missing, 2, 200, RunState::Completed)?;
    assert!(matches!(
        db.append_event_if_current(&missing_finish, 1, RunState::Queued)
            .await,
        Err(StoreError::InvalidEvent)
    ));
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    let recovery = db.recover_interrupted_guarded(|| Ok(250)).await?;
    assert_eq!(recovery.report.interrupted, 1);
    assert!(matches!(
        db.append_event_if_current(&finish, 2, RunState::Model)
            .await,
        Err(StoreError::InvalidEvent)
    ));
    assert!(matches!(
        db.append_event(&finish).await,
        Err(StoreError::InvalidEvent)
    ));
    let after = db.events_after(&owner, &run, 0, 10).await?;
    assert_eq!(after.len(), 3);
    assert_eq!(after[2].event.state(), RunState::Interrupted);
    assert!(db.events_after(&owner, &missing, 0, 10).await?.is_empty());
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn fenced_run_update_is_scoped_to_owner_and_exact_predecessor() -> TestResult {
    use ai_domain::{
        CorrelationId, Origin, OwnerId, RunEvent, RunEventInput, RunId, RunState, Version,
    };
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    let a = OwnerId::parse("owner-a")?;
    let b = OwnerId::parse("owner-b")?;
    let run = RunId::parse("same-run")?;
    let correlation = CorrelationId::parse("corr")?;
    let event = |owner: &OwnerId, sequence, timestamp_ms, state| {
        RunEvent::new(RunEventInput {
            run: run.clone(),
            owner: owner.clone(),
            correlation: correlation.clone(),
            version: Version::V1,
            sequence,
            created_ms: 100,
            timestamp_ms,
            origin: Origin::Local,
            state,
        })
    };
    for owner in [&a, &b] {
        db.append_event(&event(owner, 1, 100, RunState::Queued)?)
            .await?;
    }
    db.append_event_if_current(&event(&a, 2, 200, RunState::Model)?, 1, RunState::Queued)
        .await?;
    db.append_event_if_current(&event(&a, 3, 300, RunState::Completed)?, 2, RunState::Model)
        .await?;
    assert!(matches!(
        db.append_event_if_current(&event(&b, 3, 300, RunState::Completed)?, 2, RunState::Model)
            .await,
        Err(StoreError::InvalidEvent)
    ));
    assert_eq!(db.events_after(&a, &run, 0, 10).await?.len(), 3);
    assert_eq!(db.events_after(&b, &run, 0, 10).await?.len(), 1);
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn run_writer_admits_once_and_cannot_resume_after_drop_or_recovery() -> TestResult {
    use ai_domain::{
        CorrelationId, Origin, OwnerId, RunEvent, RunEventInput, RunId, RunState, Version,
    };
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let owner = OwnerId::parse("owner")?;
    let run = RunId::parse("run")?;
    db.append_event(&RunEvent::new(RunEventInput {
        run: run.clone(),
        owner: owner.clone(),
        correlation: CorrelationId::parse("corr")?,
        version: Version::V1,
        sequence: 1,
        created_ms: 100,
        timestamp_ms: 100,
        origin: Origin::Local,
        state: RunState::Queued,
    })?)
    .await?;
    {
        let mut writer = db.admit_run_writer(&owner, &run, 110).await?;
        assert_eq!(writer.state(), RunState::Preparing);
        assert_eq!(writer.sequence(), 2);
        assert!(matches!(
            writer.record(109, Origin::Local, RunState::Model).await,
            Err(StoreError::InvalidEvent)
        ));
        writer
            .record(120, Origin::ExternalProvider, RunState::Model)
            .await?;
        assert!(matches!(
            writer
                .record(130, Origin::Local, RunState::Interrupted)
                .await,
            Err(StoreError::InvalidEvent)
        ));
        assert_eq!(writer.sequence(), 3);
    }
    assert!(matches!(
        db.admit_run_writer(&owner, &run, 130).await,
        Err(StoreError::InvalidEvent)
    ));
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    let report = db.recover_interrupted_guarded(|| Ok(140)).await?;
    assert_eq!(report.report.interrupted, 1);
    assert!(matches!(
        db.admit_run_writer(&owner, &run, 150).await,
        Err(StoreError::InvalidEvent)
    ));
    let events = db.events_after(&owner, &run, 0, 10).await?;
    assert_eq!(events.len(), 4);
    assert_eq!(events[3].event.state(), RunState::Interrupted);
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn run_writer_terminal_result_seals_writer_and_keeps_other_owner_queued() -> TestResult {
    use ai_domain::{
        CorrelationId, Origin, OwnerId, RunEvent, RunEventInput, RunId, RunState, Version,
    };
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let a = OwnerId::parse("a")?;
    let b = OwnerId::parse("b")?;
    let run = RunId::parse("same")?;
    for owner in [&a, &b] {
        db.append_event(&RunEvent::new(RunEventInput {
            run: run.clone(),
            owner: owner.clone(),
            correlation: CorrelationId::parse("corr")?,
            version: Version::V1,
            sequence: 1,
            created_ms: 100,
            timestamp_ms: 100,
            origin: Origin::Local,
            state: RunState::Queued,
        })?)
        .await?;
    }
    {
        let mut writer = db.admit_run_writer(&a, &run, 110).await?;
        writer.record(120, Origin::Local, RunState::Model).await?;
        writer
            .record(130, Origin::RemoteNode, RunState::Completed)
            .await?;
        assert!(matches!(
            writer
                .record(140, Origin::RemoteNode, RunState::Completed)
                .await,
            Err(StoreError::InvalidEvent)
        ));
        assert_eq!(writer.sequence(), 4);
    }
    assert!(matches!(
        db.admit_run_writer(&a, &run, 150).await,
        Err(StoreError::InvalidEvent)
    ));
    assert_eq!(db.events_after(&a, &run, 0, 10).await?.len(), 4);
    assert_eq!(db.events_after(&b, &run, 0, 10).await?.len(), 1);
    assert_eq!(
        db.recover_interrupted_guarded(|| Ok(150))
            .await?
            .report
            .interrupted,
        0
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn readiness_rechecks_combined_run_floor_after_recovery() -> TestResult {
    use ai_domain::{
        CorrelationId, Origin, OwnerId, RunEvent, RunEventInput, RunId, RunState, Version,
    };
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let owner = OwnerId::parse("owner")?;
    let run = RunId::parse("future-run")?;
    db.recover_interrupted_guarded(|| Ok(100)).await?;
    db.append_event(&RunEvent::new(RunEventInput {
        run: run.clone(),
        owner: owner.clone(),
        correlation: CorrelationId::parse("corr")?,
        version: Version::V1,
        sequence: 1,
        created_ms: 500,
        timestamp_ms: 500,
        origin: Origin::Local,
        state: RunState::Queued,
    })?)
    .await?;
    assert!(matches!(
        db.verify_recovery_clock(|| Ok(499)).await,
        Err(StoreError::MaintenanceClock)
    ));
    db.verify_recovery_clock(|| Ok(500)).await?;
    assert_eq!(db.events_after(&owner, &run, 0, 10).await?.len(), 1);
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn live_writer_uses_combined_floor_and_cannot_bypass_guard() -> TestResult {
    use ai_domain::{
        CorrelationId, Origin, OwnerId, RunEvent, RunEventInput, RunId, RunState, Version,
    };
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let owner = OwnerId::parse("owner")?;
    let run = RunId::parse("producer")?;
    db.append_event(&RunEvent::new(RunEventInput {
        run: run.clone(),
        owner: owner.clone(),
        correlation: CorrelationId::parse("corr")?,
        version: Version::V1,
        sequence: 1,
        created_ms: 100,
        timestamp_ms: 100,
        origin: Origin::Local,
        state: RunState::Queued,
    })?)
    .await?;
    db.queue_check_job(&JobId::parse("other-job")?, 500).await?;
    assert!(matches!(
        db.admit_run_writer_guarded(&owner, &run, || Ok(499)).await,
        Err(StoreError::MaintenanceClock)
    ));
    assert_eq!(db.events_after(&owner, &run, 0, 10).await?.len(), 1);
    {
        let mut writer = db
            .admit_run_writer_guarded(&owner, &run, || Ok(500))
            .await?;
        assert!(matches!(
            writer.record(501, Origin::Local, RunState::Model).await,
            Err(StoreError::MaintenanceClock)
        ));
        writer
            .record_guarded(|| Ok(501), Origin::ExternalProvider, RunState::Model)
            .await?;
        writer
            .record_guarded(|| Ok(502), Origin::ExternalProvider, RunState::Completed)
            .await?;
        assert_eq!(writer.sequence(), 4);
    }
    assert_eq!(db.events_after(&owner, &run, 0, 10).await?.len(), 4);
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn live_writer_failure_seals_attempt_until_recovery() -> TestResult {
    use ai_domain::{
        CorrelationId, Origin, OwnerId, RunEvent, RunEventInput, RunId, RunState, Version,
    };
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let owner = OwnerId::parse("owner")?;
    let run = RunId::parse("producer")?;
    db.append_event(&RunEvent::new(RunEventInput {
        run: run.clone(),
        owner: owner.clone(),
        correlation: CorrelationId::parse("corr")?,
        version: Version::V1,
        sequence: 1,
        created_ms: 100,
        timestamp_ms: 100,
        origin: Origin::Local,
        state: RunState::Queued,
    })?)
    .await?;
    {
        let mut writer = db
            .admit_run_writer_guarded(&owner, &run, || Ok(110))
            .await?;
        writer
            .record_guarded(|| Ok(120), Origin::Local, RunState::Model)
            .await?;
        assert!(matches!(
            writer
                .record_guarded(
                    || Err(StoreError::MaintenanceClock),
                    Origin::RemoteNode,
                    RunState::Completed
                )
                .await,
            Err(StoreError::MaintenanceClock)
        ));
        assert!(matches!(
            writer
                .record_guarded(|| Ok(140), Origin::RemoteNode, RunState::Completed)
                .await,
            Err(StoreError::MaintenanceClock)
        ));
        assert_eq!(writer.sequence(), 3);
    }
    assert_eq!(
        db.recover_interrupted_guarded(|| Ok(150))
            .await?
            .report
            .interrupted,
        1
    );
    let events = db.events_after(&owner, &run, 0, 10).await?;
    assert_eq!(events.len(), 4);
    assert_eq!(events[3].event.state(), RunState::Interrupted);
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn guarded_maintenance_rejects_future_run_floor_at_each_entry() -> TestResult {
    use ai_domain::{
        CorrelationId, Origin, OwnerId, RunEvent, RunEventInput, RunId, RunState, Version,
    };
    use ai_persistence::CheckWindow;
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let id = JobId::parse("expired")?;
    db.schedule_check_job(
        &id,
        100,
        CheckWindow {
            not_before_ms: 200,
            expires_ms: 300,
        },
    )
    .await?;
    let pending = JobId::parse("pending")?;
    db.queue_check_job(&pending, 100).await?;
    db.append_event(&RunEvent::new(RunEventInput {
        run: RunId::parse("future-run")?,
        owner: OwnerId::parse("owner")?,
        correlation: CorrelationId::parse("corr")?,
        version: Version::V1,
        sequence: 1,
        created_ms: i64::MAX as u64,
        timestamp_ms: i64::MAX as u64,
        origin: Origin::Local,
        state: RunState::Queued,
    })?)
    .await?;
    assert!(matches!(
        db.expire_check_queue_guarded(|_| Ok(())).await,
        Err(StoreError::MaintenanceClock)
    ));
    assert!(matches!(
        db.run_check_job_guarded(&pending, |_| Ok(())).await,
        Err(StoreError::MaintenanceClock)
    ));
    assert!(matches!(
        db.run_next_check_job_guarded(|_| Ok(())).await,
        Err(StoreError::MaintenanceClock)
    ));
    for job in [&id, &pending] {
        assert_eq!(
            db.check_job_status(job)
                .await?
                .ok_or(StoreError::Integrity)?
                .state,
            CheckJobState::Queued
        );
        assert_eq!(
            db.check_job_history(job)
                .await?
                .ok_or(StoreError::Integrity)?
                .len(),
            1
        );
    }
    db.close().await;
    Ok(())
}
