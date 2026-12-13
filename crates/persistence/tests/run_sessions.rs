use ai_domain::{
    ConversationId, CorrelationId, Origin, OwnerId, ProjectId, RunEvent, RunEventInput, RunId,
    RunState, SessionId, Version, WorkspaceId,
};
use ai_persistence::{Instance, StoreError};
use std::error::Error;
type TestResult = Result<(), Box<dyn Error>>;
fn event(owner: &str, run: &str, seq: u64, state: RunState) -> Result<RunEvent, Box<dyn Error>> {
    Ok(RunEvent::new(RunEventInput {
        owner: OwnerId::parse(owner)?,
        run: RunId::parse(run)?,
        correlation: CorrelationId::parse("corr")?,
        created_ms: 102,
        timestamp_ms: 102 + seq,
        sequence: seq,
        version: Version::V1,
        origin: Origin::Local,
        state,
    })?)
}
async fn setup(db: &mut Instance) -> TestResult {
    db.bind_local_owner(42, &OwnerId::parse("alice")?).await?;
    db.create_workspace(42, &WorkspaceId::parse("w")?).await?;
    db.create_project(42, &ProjectId::parse("p")?, &WorkspaceId::parse("w")?)
        .await?;
    db.create_conversation(42, &ConversationId::parse("chat")?, 100)
        .await?;
    db.bind_conversation_project(42, &ConversationId::parse("chat")?, &ProjectId::parse("p")?)
        .await?;
    db.create_session(
        42,
        &SessionId::parse("s")?,
        &ConversationId::parse("chat")?,
        101,
    )
    .await?;
    Ok(())
}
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
async fn atomic_binding_and_owner_isolation() -> TestResult {
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    setup(&mut db).await?;
    let session = SessionId::parse("s")?;
    let queued = event("alice", "r", 1, RunState::Queued)?;
    assert!(matches!(
        db.append_session_start(43, &session, &queued).await,
        Err(StoreError::RunBinding)
    ));
    assert!(
        db.append_session_start(42, &session, &event("bob", "r", 1, RunState::Queued)?)
            .await
            .is_err()
    );
    assert!(
        db.append_session_start(42, &SessionId::parse("missing")?, &queued)
            .await
            .is_err()
    );
    assert_eq!(db.status().await?.run_count, 0);
    db.append_session_start(42, &session, &queued).await?;
    assert!(
        db.append_session_start(42, &session, &queued)
            .await
            .is_err()
    );
    assert!(db.run_session(43, queued.run()).await?.is_none());
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    let reference = db
        .run_session(42, queued.run())
        .await?
        .ok_or(StoreError::Integrity)?;
    assert_eq!(reference.session, session);
    assert_eq!(reference.conversation, ConversationId::parse("chat")?);
    assert_eq!(
        reference.project.ok_or(StoreError::Integrity)?.project,
        ProjectId::parse("p")?
    );
    assert_eq!(
        db.events_after(queued.owner(), queued.run(), 0, 10)
            .await?
            .len(),
        1
    );
    db.close().await;
    Instance::check(dir.path()).await?;
    Ok(())
}
#[tokio::test]
async fn lifecycle_recovery_and_legacy_unlinked() -> TestResult {
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    setup(&mut db).await?;
    let s = SessionId::parse("s")?;
    let q = event("alice", "r", 1, RunState::Queued)?;
    db.append_session_start(42, &s, &q).await?;
    assert!(db.close_session(42, &s, 110).await.is_err());
    assert_eq!(db.recover_interrupted(110).await?.interrupted, 0); // queued stays queued
    db.append_event(&event("alice", "r", 2, RunState::Preparing)?)
        .await?;
    assert_eq!(db.recover_interrupted(111).await?.interrupted, 1);
    assert!(db.close_session(42, &s, 110).await.is_err());
    db.close_session(42, &s, 111).await?;
    assert!(
        db.append_session_start(42, &s, &event("alice", "new", 1, RunState::Queued)?)
            .await
            .is_err()
    );
    db.delete_conversation(42, &ConversationId::parse("chat")?, 112)
        .await?;
    db.retire_project(42, &ProjectId::parse("p")?).await?;
    assert!(db.run_session(42, q.run()).await?.is_some());
    let old = event("alice", "legacy", 1, RunState::Queued)?;
    db.append_event(&old).await?;
    assert!(db.run_session(42, old.run()).await?.is_none());
    assert!(db.append_session_start(42, &s, &old).await.is_err());
    db.close().await;
    Instance::check(dir.path()).await?;
    Ok(())
}
#[tokio::test]
async fn explicit_v8_upgrade_does_not_assign_old_runs() -> TestResult {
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
        include_str!("../migrations/0004_replay_grants.sql"),
        include_str!("../migrations/0005_maintenance_jobs.sql"),
        include_str!("../migrations/0006_conversation_history.sql"),
        include_str!("../migrations/0007_conversation_sessions.sql"),
        include_str!("../migrations/0008_project_catalog.sql"),
    ] {
        sqlx::raw_sql(migration).execute(&pool).await?;
    }
    sqlx::query("INSERT INTO run VALUES('alice','old','corr',1,1,1,'queued')")
        .execute(&pool)
        .await?;
    sqlx::query("INSERT INTO run_event VALUES('alice','old',1,1,1,0,'local','queued')")
        .execute(&pool)
        .await?;
    sqlx::query("PRAGMA user_version=8").execute(&pool).await?;
    pool.close().await;
    assert!(matches!(
        Instance::open(dir.path()).await,
        Err(StoreError::UnsupportedSchema(8))
    ));
    Instance::upgrade(dir.path()).await?;
    let db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.status().await?.schema_version,
        ai_persistence::CURRENT_SCHEMA_VERSION
    );
    assert_eq!(db.status().await?.run_count, 1);
    assert!(db.run_session(42, &RunId::parse("old")?).await?.is_none());
    db.close().await;
    Ok(())
}
