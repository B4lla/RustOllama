use ai_domain::{ConversationId, OwnerId, SessionId};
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
async fn sessions_persist_and_block_deletion_until_closed() -> TestResult {
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let chat = ConversationId::parse("chat")?;
    let session = SessionId::parse("session")?;
    db.bind_local_owner(42, &OwnerId::parse("alice")?).await?;
    db.create_conversation(42, &chat, 100).await?;
    db.create_session(42, &session, &chat, 90).await?;
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    let rows = db.list_sessions(42, None, 1).await?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].created_ms, 100);
    assert_eq!(rows[0].closed_ms, None);
    assert!(matches!(
        db.delete_conversation(42, &chat, 150).await,
        Err(StoreError::HistoryUnavailable)
    ));
    db.close_session(42, &session, 200).await?;
    db.delete_conversation(42, &chat, 150).await?;
    assert_eq!(db.list_sessions(42, None, 1).await?[0].closed_ms, Some(200));
    assert!(db.create_session(42, &session, &chat, 300).await.is_err());
    assert!(db.close_session(42, &session, 300).await.is_err());
    db.close().await;
    Instance::check(dir.path()).await?;
    Ok(())
}
#[tokio::test]
async fn owner_scope_and_page_limits() -> TestResult {
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let chat = ConversationId::parse("chat")?;
    let session = SessionId::parse("s1")?;
    db.bind_local_owner(42, &OwnerId::parse("alice")?).await?;
    db.create_conversation(42, &chat, 100).await?;
    assert!(db.create_session(43, &session, &chat, 100).await.is_err());
    db.create_session(42, &session, &chat, 100).await?;
    assert!(db.close_session(43, &session, 200).await.is_err());
    assert!(db.list_sessions(43, None, 1).await?.is_empty());
    assert!(db.list_sessions(42, Some(&session), 1).await?.is_empty());
    assert!(db.list_sessions(42, None, 0).await.is_err());
    assert!(db.list_sessions(42, None, 17).await.is_err());
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn explicit_v6_upgrade_preserves_conversation() -> TestResult {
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
    ] {
        sqlx::raw_sql(migration).execute(&pool).await?;
    }
    sqlx::query("INSERT INTO local_owner VALUES(1,42,'alice')")
        .execute(&pool)
        .await?;
    sqlx::query("INSERT INTO conversation VALUES('alice','chat',100,NULL)")
        .execute(&pool)
        .await?;
    sqlx::query("PRAGMA user_version=6").execute(&pool).await?;
    pool.close().await;
    assert!(matches!(
        Instance::open(dir.path()).await,
        Err(StoreError::UnsupportedSchema(6))
    ));
    Instance::upgrade(dir.path()).await?;
    let mut db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.status().await?.schema_version,
        ai_persistence::CURRENT_SCHEMA_VERSION
    );
    db.create_session(
        42,
        &SessionId::parse("session")?,
        &ConversationId::parse("chat")?,
        100,
    )
    .await?;
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn browser_scope_is_authoritative_live_and_project_bound() -> TestResult {
    use ai_domain::{ProjectId, WorkspaceId};
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let owner = OwnerId::parse("alice")?;
    let chat = ConversationId::parse("chat")?;
    let unbound = ConversationId::parse("unbound")?;
    let workspace = WorkspaceId::parse("workspace")?;
    let project = ProjectId::parse("project")?;
    let session = SessionId::parse("session")?;
    let unbound_session = SessionId::parse("unbound-session")?;
    db.bind_local_owner(42, &owner).await?;
    db.create_workspace(42, &workspace).await?;
    db.create_project(42, &project, &workspace).await?;
    db.create_conversation(42, &chat, 100).await?;
    db.create_conversation(42, &unbound, 100).await?;
    db.bind_conversation_project(42, &chat, &project).await?;
    db.create_session(42, &session, &chat, 101).await?;
    db.create_session(42, &unbound_session, &unbound, 101)
        .await?;
    let row = db
        .browser_session_scope(42, &session)
        .await?
        .ok_or(StoreError::Integrity)?;
    assert_eq!(
        (
            row.owner,
            row.conversation,
            row.workspace,
            row.project,
            row.session
        ),
        (owner, chat, workspace, project, session.clone())
    );
    assert!(db.browser_session_scope(43, &session).await?.is_none());
    assert!(
        db.browser_session_scope(42, &unbound_session)
            .await?
            .is_none()
    );
    db.close_session(42, &session, 102).await?;
    assert!(db.browser_session_scope(42, &session).await?.is_none());
    db.close().await;
    Ok(())
}
