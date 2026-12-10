use ai_domain::{
    CorrelationId, Origin, OwnerId, RunEvent, RunEventInput, RunId, RunState, Version,
};
use ai_persistence::{Instance, StoreError, restore_new};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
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

async fn seed(path: &Path) -> TestResult {
    let db = Instance::initialize(path).await?;
    for (sequence, state) in [
        (1, RunState::Queued),
        (2, RunState::Preparing),
        (3, RunState::Model),
    ] {
        db.append_event(&RunEvent::new(RunEventInput {
            run: RunId::parse("run")?,
            owner: OwnerId::parse("owner")?,
            correlation: CorrelationId::parse("corr")?,
            version: Version::V1,
            sequence,
            created_ms: 100,
            timestamp_ms: 100 + sequence,
            origin: Origin::Local,
            state,
        })?)
        .await?;
    }
    db.close().await;
    Ok(())
}

// Deliberate out-of-band mutation of a closed test database, not a product API.
async fn tamper(path: &Path, sql: &str) -> TestResult {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(SqliteConnectOptions::new().filename(path.join("state.sqlite3")))
        .await?;
    sqlx::raw_sql(sql).execute(&pool).await?;
    pool.close().await;
    Ok(())
}

#[tokio::test]
async fn offline_check_accepts_valid_journal_and_respects_lease() -> TestResult {
    let dir = private_dir()?;
    seed(dir.path()).await?;
    Instance::check(dir.path()).await?;
    let db = Instance::open(dir.path()).await?;
    assert!(matches!(
        Instance::check(dir.path()).await,
        Err(StoreError::Busy)
    ));
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn semantic_corruption_is_rejected_by_check_and_backup() -> TestResult {
    let dir = private_dir()?;
    let destination = private_dir()?;
    seed(dir.path()).await?;
    tamper(
        dir.path(),
        "UPDATE run_event SET timestamp_ms=104 WHERE seq=2",
    )
    .await?;
    assert!(matches!(
        Instance::check(dir.path()).await,
        Err(StoreError::Integrity)
    ));
    let db = Instance::open(dir.path()).await?;
    let file = destination.path().join("snapshot.sqlite3");
    assert!(matches!(db.backup(&file).await, Err(StoreError::Integrity)));
    assert!(!file.exists());
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn replay_rejects_gap_and_wrong_version() -> TestResult {
    for mutation in [
        "DELETE FROM run_event WHERE seq=2",
        "PRAGMA ignore_check_constraints=ON; UPDATE run_event SET version_minor=1 WHERE seq=2",
    ] {
        let dir = private_dir()?;
        seed(dir.path()).await?;
        tamper(dir.path(), mutation).await?;
        let db = Instance::open(dir.path()).await?;
        assert!(matches!(
            db.events_after(&OwnerId::parse("owner")?, &RunId::parse("run")?, 0, 10)
                .await,
            Err(StoreError::Integrity)
        ));
        db.close().await;
    }
    Ok(())
}

#[tokio::test]
async fn recovery_does_not_append_to_inconsistent_active_projection() -> TestResult {
    let dir = private_dir()?;
    seed(dir.path()).await?;
    tamper(dir.path(), "UPDATE run SET last_ms=104").await?;
    let db = Instance::open(dir.path()).await?;
    assert!(matches!(
        db.recover_interrupted(200).await,
        Err(StoreError::Integrity)
    ));
    assert_eq!(db.status().await?.interrupted_count, 0);
    assert_eq!(
        db.events_after(&OwnerId::parse("owner")?, &RunId::parse("run")?, 0, 10)
            .await?
            .len(),
        3
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn restore_rejects_semantically_invalid_snapshot() -> TestResult {
    let source = private_dir()?;
    let target = private_dir()?;
    seed(source.path()).await?;
    tamper(
        source.path(),
        "UPDATE run_event SET state='completed' WHERE seq=2",
    )
    .await?;
    assert!(matches!(
        restore_new(&source.path().join("state.sqlite3"), target.path()).await,
        Err(StoreError::Integrity)
    ));
    assert!(!target.path().join("state.sqlite3").exists());
    Ok(())
}
