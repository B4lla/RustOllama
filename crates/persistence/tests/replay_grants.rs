use ai_domain::{
    ClientId, CorrelationId, Origin, OwnerId, RunEvent, RunEventInput, RunId, RunState, Version,
};
use ai_persistence::{Instance, StoreError, restore_new};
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
async fn seed(db: &Instance) -> TestResult {
    for owner in ["alice", "bob"] {
        for (sequence, state) in [(1, RunState::Queued), (2, RunState::Preparing)] {
            db.append_event(&RunEvent::new(RunEventInput {
                run: RunId::parse("run")?,
                owner: OwnerId::parse(owner)?,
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
    }
    db.bind_local_owner(42, &OwnerId::parse("alice")?).await?;
    Ok(())
}
#[tokio::test]
async fn replay_is_explicit_scoped_read_only_and_resumes_after_ack() -> TestResult {
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    seed(&db).await?;
    let run = RunId::parse("run")?;
    let client = ClientId::parse("ui")?;
    assert!(db.replay_next_local(42, &run, &client).await?.is_none());
    assert!(db.grant_replay(43, &run, &client).await.is_err());
    db.grant_replay(42, &run, &client).await?;
    db.grant_replay(42, &run, &client).await?;
    assert!(db.replay_next_local(43, &run, &client).await?.is_none());
    assert!(
        db.replay_next_local(42, &run, &ClientId::parse("other")?)
            .await?
            .is_none()
    );
    let before = db
        .replay_next_local(42, &run, &client)
        .await?
        .ok_or(StoreError::ReplayGrant)?;
    assert_eq!(before.acknowledged, 0);
    assert_eq!(before.next.as_ref().map(|e| e.sequence), Some(1));
    assert_eq!(db.replay_next_local(42, &run, &client).await?, Some(before));
    assert!(
        db.acknowledge_local_replay(42, &run, &client, 2)
            .await
            .is_err()
    );
    db.acknowledge_local_replay(42, &run, &client, 1).await?;
    db.acknowledge_local_replay(42, &run, &client, 1).await?;
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    let after = db
        .replay_next_local(42, &run, &client)
        .await?
        .ok_or(StoreError::ReplayGrant)?;
    assert_eq!(after.acknowledged, 1);
    assert_eq!(after.next.map(|e| e.sequence), Some(2));
    db.acknowledge_local_replay(42, &run, &client, 2).await?;
    assert!(
        db.replay_next_local(42, &run, &client)
            .await?
            .ok_or(StoreError::ReplayGrant)?
            .next
            .is_none()
    );
    db.revoke_replay(42, &run, &client).await?;
    assert!(db.replay_next_local(42, &run, &client).await?.is_none());
    assert!(
        db.acknowledge_local_replay(42, &run, &client, 2)
            .await
            .is_err()
    );
    assert!(db.grant_replay(42, &run, &client).await.is_err());
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn restored_snapshot_cannot_reactivate_replay_grants() -> TestResult {
    let dir = private_dir()?;
    let backups = private_dir()?;
    let restored = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    seed(&db).await?;
    let run = RunId::parse("run")?;
    let client = ClientId::parse("ui")?;
    db.grant_replay(42, &run, &client).await?;
    db.acknowledge_local_replay(42, &run, &client, 1).await?;
    let snapshot = backups.path().join("snapshot.sqlite3");
    db.backup(&snapshot).await?;
    db.revoke_replay(42, &run, &client).await?;
    db.close().await;
    restore_new(&snapshot, restored.path()).await?;
    let db = Instance::open(restored.path()).await?;
    assert!(db.replay_next_local(42, &run, &client).await?.is_none());
    assert!(db.grant_replay(42, &run, &client).await.is_err());
    assert_eq!(
        db.cursor(&OwnerId::parse("alice")?, &run, &client).await?,
        1
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn v3_upgrade_preserves_binding_without_grants() -> TestResult {
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
    let dir = private_dir()?;
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(dir.path().join("state.sqlite3"))
                .create_if_missing(true),
        )
        .await?;
    for migration in [
        include_str!("../migrations/0001_initial.sql"),
        include_str!("../migrations/0002_product_policy.sql"),
        include_str!("../migrations/0003_local_owner.sql"),
    ] {
        sqlx::raw_sql(migration).execute(&pool).await?;
    }
    sqlx::query("INSERT INTO local_owner VALUES(1,42,'alice')")
        .execute(&pool)
        .await?;
    sqlx::query("PRAGMA user_version=3").execute(&pool).await?;
    pool.close().await;
    assert!(matches!(
        Instance::open(dir.path()).await,
        Err(StoreError::UnsupportedSchema(3))
    ));
    Instance::upgrade(dir.path()).await?;
    let db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.status().await?.schema_version,
        ai_persistence::CURRENT_SCHEMA_VERSION
    );
    assert!(
        db.replay_next_local(42, &RunId::parse("run")?, &ClientId::parse("ui")?)
            .await?
            .is_none()
    );
    assert!(db.local_owner_summary(42).await?.is_some());
    db.close().await;
    Ok(())
}
