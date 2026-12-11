use ai_domain::{
    ClientId, CorrelationId, Origin, OwnerId, RunEvent, RunEventInput, RunId, RunState, Version,
};
use ai_persistence::{Instance, StoreError};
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
async fn preferences_persist_and_default_off() -> TestResult {
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    assert!(!db.product_preferences().await?.autostart_requested);
    db.set_autostart_preference(true).await?;
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    assert!(db.product_preferences().await?.autostart_requested);
    db.set_autostart_preference(false).await?;
    assert!(!db.product_preferences().await?.autostart_requested);
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn cursor_is_durable_and_isolated() -> TestResult {
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    let owner = OwnerId::parse("owner")?;
    let run = RunId::parse("run")?;
    let client = ClientId::parse("client")?;
    let other = ClientId::parse("other")?;
    for (sequence, state) in [(1, RunState::Queued), (2, RunState::Preparing)] {
        db.append_event(&RunEvent::new(RunEventInput {
            run: run.clone(),
            owner: owner.clone(),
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
    assert_eq!(db.replay_for(&owner, &run, &client, 10).await?.len(), 2);
    assert_eq!(db.cursor(&owner, &run, &client).await?, 0);
    assert!(matches!(
        db.acknowledge(&owner, &run, &client, 2).await,
        Err(StoreError::InvalidEvent)
    ));
    db.acknowledge(&owner, &run, &client, 1).await?;
    db.acknowledge(&owner, &run, &client, 1).await?;
    assert_eq!(db.cursor(&owner, &run, &other).await?, 0);
    assert!(
        db.acknowledge(&OwnerId::parse("other")?, &run, &client, 1)
            .await
            .is_err()
    );
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.replay_for(&owner, &run, &client, 10).await?[0]
            .event
            .sequence(),
        2
    );
    db.acknowledge(&owner, &run, &client, 2).await?;
    assert!(db.acknowledge(&owner, &run, &client, 1).await.is_err());
    assert!(db.acknowledge(&owner, &run, &client, 3).await.is_err());
    assert!(db.replay_for(&owner, &run, &client, 10).await?.is_empty());
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn upgrade_v1_is_explicit_and_preserves_settings() -> TestResult {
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
    sqlx::query("INSERT INTO setting VALUES(0,'global','theme','dark')")
        .execute(&pool)
        .await?;
    sqlx::query("PRAGMA user_version=1").execute(&pool).await?;
    pool.close().await;
    Instance::check(dir.path()).await?;
    assert!(matches!(
        Instance::open(dir.path()).await,
        Err(StoreError::UnsupportedSchema(1))
    ));
    Instance::upgrade(dir.path()).await?;
    let upgraded = Instance::open(dir.path()).await?;
    let version = upgraded.status().await?.schema_version;
    assert!(version > 1);
    upgraded.close().await;
    assert!(matches!(
        Instance::upgrade(dir.path()).await,
        Err(StoreError::UnsupportedSchema(actual)) if actual == version
    ));
    let db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.resolve_setting(
            &ai_persistence::Scope::Global,
            ai_persistence::SettingKey::Theme
        )
        .await?,
        Some((
            ai_persistence::Setting::Theme(ai_persistence::Theme::Dark),
            0
        ))
    );
    assert!(!db.product_preferences().await?.autostart_requested);
    db.close().await;
    Ok(())
}
