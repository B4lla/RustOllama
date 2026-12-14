use ai_domain::JobId;
use ai_persistence::{CheckJobState, CheckWindow, Instance, StoreError};
use std::error::Error;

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

#[tokio::test]
async fn queue_snapshot_partitions_time_and_matches_dispatch_order() -> TestResult {
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    let empty = db.check_queue_snapshot(100).await?;
    assert_eq!(
        (empty.queued_total(), empty.running, empty.next_job),
        (0, 0, None)
    );
    let plain = JobId::parse("plain")?;
    let a = JobId::parse("a")?;
    let b = JobId::parse("b")?;
    db.queue_check_job(&plain, 100).await?;
    db.schedule_check_job(
        &a,
        90,
        CheckWindow {
            not_before_ms: 200,
            expires_ms: 300,
        },
    )
    .await?;
    db.schedule_check_job(
        &b,
        80,
        CheckWindow {
            not_before_ms: 400,
            expires_ms: 500,
        },
    )
    .await?;
    for (time, ready, future, expired) in [
        (199, 1, 2, 0),
        (200, 2, 1, 0),
        (299, 2, 1, 0),
        (300, 1, 1, 1),
        (500, 1, 0, 2),
    ] {
        let s = db.check_queue_snapshot(time).await?;
        assert_eq!(
            (
                s.observed_ms,
                s.queued_total(),
                s.eligible(),
                s.future,
                s.expired
            ),
            (time, 3, ready, future, expired)
        );
        assert_eq!(s.next_job, db.next_check_job_at(time).await?);
        assert_eq!(s.next_window_ms, db.next_check_window_start(time).await?);
    }
    assert_eq!(
        db.check_queue_snapshot(200).await?.next_job,
        Some(a.clone())
    );
    assert_eq!(
        db.check_job_status(&a)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Queued
    );
    assert_eq!(db.expire_check_windows(500).await?, 2);
    let s = db.check_queue_snapshot(200).await?;
    assert_eq!(
        (
            s.queued_total(),
            s.eligible(),
            s.future,
            s.expired,
            s.next_job
        ),
        (1, 1, 0, 0, Some(plain))
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn running_job_blocks_candidate_but_not_eligibility_count() -> TestResult {
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    db.queue_check_job(&JobId::parse("active")?, 100).await?;
    db.queue_check_job(&JobId::parse("queued")?, 100).await?;
    db.close().await;
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(SqliteConnectOptions::new().filename(dir.path().join("state.sqlite3")))
        .await?;
    sqlx::query(include_str!("../queries/claim_due_check_job.sql"))
        .bind(110_i64)
        .bind("active")
        .execute(&pool)
        .await?;
    pool.close().await;
    let mut db = Instance::open(dir.path()).await?;
    let s = db.check_queue_snapshot(120).await?;
    assert_eq!((s.running, s.eligible(), s.next_job), (1, 1, None));
    assert_eq!(db.recover_check_jobs(121).await?, 1);
    let s = db.check_queue_snapshot(122).await?;
    assert_eq!(
        (s.running, s.eligible(), s.next_job),
        (0, 1, Some(JobId::parse("queued")?))
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn scheduled_inventory_is_bounded_includes_terminal_and_survives_reopen() -> TestResult {
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    let window = CheckWindow {
        not_before_ms: 200,
        expires_ms: 300,
    };
    for i in (0..17).rev() {
        db.schedule_check_job(&JobId::parse(&format!("job-{i:02}"))?, 100, window)
            .await?;
    }
    db.queue_check_job(&JobId::parse("ordinary")?, 100).await?;
    db.cancel_check_job(&JobId::parse("job-00")?, 150).await?;
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    assert!(matches!(
        db.list_scheduled_checks(None, 0).await,
        Err(StoreError::InvalidJobPage)
    ));
    assert!(matches!(
        db.list_scheduled_checks(None, 17).await,
        Err(StoreError::InvalidJobPage)
    ));
    let first = db.list_scheduled_checks(None, 16).await?;
    assert_eq!(first.records.len(), 16);
    assert_eq!(first.records[0].job.state, CheckJobState::Cancelled);
    assert!(first.records.iter().all(|r| r.window == window));
    assert_eq!(first.next, Some(JobId::parse("job-15")?));
    let second = db.list_scheduled_checks(first.next.as_ref(), 16).await?;
    assert_eq!(second.records.len(), 1);
    assert_eq!(second.records[0].id, JobId::parse("job-16")?);
    assert!(second.next.is_none());
    assert_eq!(db.check_queue_snapshot(300).await?.expired, 16);
    assert!(matches!(
        db.check_queue_snapshot(u64::MAX).await,
        Err(StoreError::IntegerRange)
    ));
    db.close().await;
    Ok(())
}
