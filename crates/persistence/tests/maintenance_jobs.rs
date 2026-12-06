use ai_domain::JobId;
use ai_persistence::{CheckJobState, Instance, StoreError, restore_new};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};
use std::{error::Error, path::Path};
type TestResult = Result<(), Box<dyn Error>>;
fn private_dir() -> std::io::Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)] {
        use std::{fs, os::unix::fs::PermissionsExt};
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    Ok(dir)
}
async fn fixture_pool(dir: &Path) -> Result<SqlitePool, sqlx::Error> {
    SqlitePoolOptions::new().max_connections(1).connect_with(
        SqliteConnectOptions::new().filename(dir.join("state.sqlite3")).create_if_missing(true),
    ).await
}
#[tokio::test]
async fn real_check_runs_once_and_cancelled_job_cannot_start() -> TestResult {
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let a = JobId::parse("a")?;
    let b = JobId::parse("b")?;
    db.queue_check_job(&a, 100).await?;
    db.queue_check_job(&b, 100).await?;
    assert!(matches!(db.queue_check_job(&a, 100).await, Err(StoreError::JobTransition)));
    db.cancel_check_job(&b, 90).await?;
    assert!(db.run_check_job(&b).await.is_err());
    assert_eq!(db.run_check_job(&a).await?, CheckJobState::Passed);
    assert!(db.run_check_job(&a).await.is_err());
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    let status = db.check_job_status(&a).await?.ok_or(StoreError::Integrity)?;
    assert_eq!(status.state, CheckJobState::Passed);
    assert!(status.started_ms.is_some());
    assert_eq!(db.check_job_status(&b).await?.ok_or(StoreError::Integrity)?.state, CheckJobState::Cancelled);
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn corrupt_journal_does_not_pass_real_check() -> TestResult {
    let dir = private_dir()?;
    Instance::initialize(dir.path()).await?.close().await;
    // Deliberately malformed fixture; not a production mutation API.
    let pool = fixture_pool(dir.path()).await?;
    sqlx::query("INSERT INTO run VALUES('owner','run','corr',100,100,1,'queued')").execute(&pool).await?;
    pool.close().await;
    let mut db = Instance::open(dir.path()).await?;
    let a = JobId::parse("a")?;
    db.queue_check_job(&a, 100).await?;
    assert_eq!(db.run_check_job(&a).await?, CheckJobState::Failed);
    assert_eq!(db.check_job_status(&a).await?.ok_or(StoreError::Integrity)?.state, CheckJobState::Failed);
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
    sqlx::query(include_str!("../queries/claim_check_job.sql")).bind(110_i64).bind("a").execute(&pool).await?;
    pool.close().await;
    let mut db = Instance::open(dir.path()).await?;
    assert!(db.run_check_job(&b).await.is_err());
    let snapshot = copies.path().join("snapshot.sqlite3");
    db.backup(&snapshot).await?;
    let report = db.recover_interrupted(120).await?;
    assert_eq!(report.unknown_maintenance_jobs, 1);
    assert_eq!(db.recover_check_jobs(130).await?, 0);
    assert!(db.run_check_job(&a).await.is_err());
    assert_eq!(db.check_job_status(&a).await?.ok_or(StoreError::Integrity)?.state, CheckJobState::Unknown);
    assert_eq!(db.check_job_status(&b).await?.ok_or(StoreError::Integrity)?.state, CheckJobState::Queued);
    db.close().await;
    restore_new(&snapshot, restored.path()).await?;
    let mut db = Instance::open(restored.path()).await?;
    assert_eq!(db.check_job_status(&a).await?.ok_or(StoreError::Integrity)?.state, CheckJobState::Unknown);
    assert_eq!(db.check_job_status(&b).await?.ok_or(StoreError::Integrity)?.state, CheckJobState::Cancelled);
    assert!(db.run_check_job(&b).await.is_err());
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn explicit_v4_upgrade_preserves_existing_data() -> TestResult {
    let dir = private_dir()?;
    let pool = fixture_pool(dir.path()).await?;
    for migration in [include_str!("../migrations/0001_initial.sql"), include_str!("../migrations/0002_product_policy.sql"),
        include_str!("../migrations/0003_local_owner.sql"), include_str!("../migrations/0004_replay_grants.sql")] {
        sqlx::raw_sql(migration).execute(&pool).await?;
    }
    sqlx::query("UPDATE product_preference SET autostart_requested=1").execute(&pool).await?;
    sqlx::query("PRAGMA user_version=4").execute(&pool).await?;
    pool.close().await;
    assert!(matches!(Instance::open(dir.path()).await, Err(StoreError::UnsupportedSchema(4))));
    Instance::upgrade(dir.path()).await?;
    let db = Instance::open(dir.path()).await?;
    assert_eq!(db.status().await?.schema_version, 11);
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
    assert!(matches!(db.list_check_jobs(None, 0).await, Err(StoreError::InvalidJobPage)));
    assert!(matches!(db.list_check_jobs(None, 17).await, Err(StoreError::InvalidJobPage)));
    for i in (0..17).rev() {
        db.queue_check_job(&JobId::parse(&format!("job-{i:02}"))?, 100).await?;
    }
    let first = JobId::parse("job-00")?;
    db.cancel_check_job(&first, 120).await?;
    let passed = JobId::parse("job-01")?;
    db.run_check_job(&passed).await?;
    db.close().await;
    let pool = fixture_pool(dir.path()).await?;
    sqlx::query(include_str!("../queries/claim_check_job.sql")).bind(130_i64).bind("job-02").execute(&pool).await?;
    pool.close().await;
    let db = Instance::open(dir.path()).await?;
    let summary = db.summarize_check_jobs().await?;
    assert_eq!((summary.queued, summary.running, summary.passed, summary.cancelled, summary.unknown), (14, 1, 1, 1, 0));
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
    let events = db.check_job_history(&done).await?.ok_or(StoreError::Integrity)?;
    assert_eq!(events.iter().map(|e| (e.seq,e.source,e.state)).collect::<Vec<_>>(), vec![
        (1,CheckHistorySource::Queued,CheckJobState::Queued),
        (2,CheckHistorySource::Transition,CheckJobState::Running),
        (3,CheckHistorySource::Transition,CheckJobState::Passed),
    ]);
    assert_eq!(events[1].started_ms, events[2].started_ms);
    let file = copies.path().join("snapshot.sqlite3");
    db.backup(&file).await?;
    db.close().await;
    restore_new(&file, restored.path()).await?;
    let db = Instance::open(restored.path()).await?;
    assert_eq!(db.check_job_history(&done).await?, Some(events));
    let events = db.check_job_history(&pending).await?.ok_or(StoreError::Integrity)?;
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
    for migration in [include_str!("../migrations/0001_initial.sql"), include_str!("../migrations/0002_product_policy.sql"),
        include_str!("../migrations/0003_local_owner.sql"), include_str!("../migrations/0004_replay_grants.sql"),
        include_str!("../migrations/0005_maintenance_jobs.sql"), include_str!("../migrations/0006_conversation_history.sql"),
        include_str!("../migrations/0007_conversation_sessions.sql"), include_str!("../migrations/0008_project_catalog.sql"),
        include_str!("../migrations/0009_run_session.sql"), include_str!("../migrations/0010_owner_preferences.sql")] {
        sqlx::raw_sql(migration).execute(&pool).await?;
    }
    sqlx::query("INSERT INTO maintenance_job VALUES('old','integrity_check','running',100,110,110)").execute(&pool).await?;
    sqlx::query("PRAGMA user_version=10").execute(&pool).await?;
    pool.close().await;
    Instance::upgrade(dir.path()).await?;
    let mut db = Instance::open(dir.path()).await?;
    let old = JobId::parse("old")?;
    let events = db.check_job_history(&old).await?.ok_or(StoreError::Integrity)?;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].source, CheckHistorySource::LegacySnapshot);
    assert_eq!(events[0].state, CheckJobState::Running);
    db.recover_check_jobs(120).await?;
    let events = db.check_job_history(&old).await?.ok_or(StoreError::Integrity)?;
    assert_eq!(events.len(), 2);
    assert_eq!(events[1].state, CheckJobState::Unknown);
    db.close().await;
    Ok(())
}
