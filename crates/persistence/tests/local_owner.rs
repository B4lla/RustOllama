use ai_domain::{
    CorrelationId, Origin, OwnerId, RunEvent, RunEventInput, RunId, RunState, Version,
};
use ai_persistence::{Instance, OwnerSummary, StoreError};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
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
async fn binding_is_explicit_immutable_and_durable() -> TestResult {
    let dir = private_dir()?;
    let owner = OwnerId::parse("alice")?;
    let other = OwnerId::parse("bob")?;
    let db = Instance::initialize(dir.path()).await?;
    assert_eq!(db.local_owner_summary(42).await?, None);
    db.bind_local_owner(42, &owner).await?;
    db.bind_local_owner(42, &owner).await?;
    assert!(matches!(
        db.bind_local_owner(43, &owner).await,
        Err(StoreError::OwnerBinding)
    ));
    assert!(matches!(
        db.bind_local_owner(42, &other).await,
        Err(StoreError::OwnerBinding)
    ));
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.local_owner_summary(42).await?,
        Some(OwnerSummary {
            runs: 0,
            interrupted: 0
        })
    );
    assert_eq!(db.local_owner_summary(43).await?, None);
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn counts_only_bound_owner_with_shared_run_id() -> TestResult {
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    for name in ["alice", "bob"] {
        let owner = OwnerId::parse(name)?;
        let run = RunId::parse("same-run")?;
        db.append_event(&RunEvent::new(RunEventInput {
            run: run.clone(),
            owner: owner.clone(),
            correlation: CorrelationId::parse("corr")?,
            version: Version::V1,
            sequence: 1,
            created_ms: 100,
            timestamp_ms: 101,
            origin: Origin::Local,
            state: RunState::Queued,
        })?)
        .await?;
        if name == "alice" {
            db.append_event(&RunEvent::new(RunEventInput {
                run,
                owner,
                correlation: CorrelationId::parse("corr")?,
                version: Version::V1,
                sequence: 2,
                created_ms: 100,
                timestamp_ms: 102,
                origin: Origin::Local,
                state: RunState::Preparing,
            })?)
            .await?;
        }
    }
    db.bind_local_owner(42, &OwnerId::parse("alice")?).await?;
    db.recover_interrupted(103).await?;
    assert_eq!(db.status().await?.run_count, 2);
    assert_eq!(
        db.local_owner_summary(42).await?,
        Some(OwnerSummary {
            runs: 1,
            interrupted: 1
        })
    );
    assert_eq!(db.local_owner_summary(43).await?, None);
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn v2_upgrade_preserves_preferences_and_requires_new_binding() -> TestResult {
    let dir = private_dir()?;
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(dir.path().join("state.sqlite3"))
                .create_if_missing(true),
        )
        .await?;
    sqlx::raw_sql(include_str!("../migrations/0001_initial.sql"))
        .execute(&pool)
        .await?;
    sqlx::raw_sql(include_str!("../migrations/0002_product_policy.sql"))
        .execute(&pool)
        .await?;
    sqlx::query("UPDATE product_preference SET autostart_requested=1")
        .execute(&pool)
        .await?;
    sqlx::query("PRAGMA user_version=2").execute(&pool).await?;
    pool.close().await;
    assert!(matches!(
        Instance::open(dir.path()).await,
        Err(StoreError::UnsupportedSchema(2))
    ));
    Instance::upgrade(dir.path()).await?;
    let db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.status().await?.schema_version,
        ai_persistence::CURRENT_SCHEMA_VERSION
    );
    assert!(db.product_preferences().await?.autostart_requested);
    assert_eq!(db.local_owner_summary(42).await?, None);
    db.close().await;
    Ok(())
}
