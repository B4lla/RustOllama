use ai_domain::{ConversationId, OwnerId, ProjectId, SessionId, WorkspaceId};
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
async fn catalog_refs_persist_and_retire_in_dependency_order() -> TestResult {
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let workspace = WorkspaceId::parse("workspace")?;
    let project = ProjectId::parse("project")?;
    let chat = ConversationId::parse("chat")?;
    let session = SessionId::parse("session")?;
    db.bind_local_owner(42, &OwnerId::parse("alice")?).await?;
    db.create_workspace(42, &workspace).await?;
    db.create_project(42, &project, &workspace).await?;
    db.create_conversation(42, &chat, 100).await?;
    db.bind_conversation_project(42, &chat, &project).await?;
    db.create_session(42, &session, &chat, 101).await?;
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    let reference = db
        .session_project(42, &session)
        .await?
        .ok_or(StoreError::Integrity)?;
    assert_eq!(reference.workspace, workspace);
    assert_eq!(reference.project, project);
    assert_eq!(
        db.conversation_project(42, &chat).await?,
        Some(reference.clone())
    );
    assert!(db.session_project(43, &session).await?.is_none());
    assert!(db.retire_project(42, &project).await.is_err());
    assert!(db.retire_workspace(42, &workspace).await.is_err());
    db.close_session(42, &session, 102).await?;
    db.delete_conversation(42, &chat, 103).await?;
    db.retire_project(42, &project).await?;
    db.retire_workspace(42, &workspace).await?;
    assert!(db.list_workspaces(42, None, 1).await?[0].retired);
    assert!(db.list_projects(42, &workspace, None, 1).await?[0].retired);
    assert!(db.create_workspace(42, &workspace).await.is_err());
    assert_eq!(db.session_project(42, &session).await?, Some(reference));
    db.close().await;
    Instance::check(dir.path()).await?;
    Ok(())
}
#[tokio::test]
async fn wrong_uid_invalid_page_and_catalog_only_snapshot_block() -> TestResult {
    let dir = private_dir()?;
    let backup = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let workspace = WorkspaceId::parse("w")?;
    db.bind_local_owner(42, &OwnerId::parse("alice")?).await?;
    assert!(db.create_workspace(43, &workspace).await.is_err());
    db.create_workspace(42, &workspace).await?;
    assert!(db.list_workspaces(43, None, 16).await?.is_empty());
    assert!(db.list_workspaces(42, None, 0).await.is_err());
    assert!(db.list_workspaces(42, None, 17).await.is_err());
    assert!(matches!(
        db.backup(&backup.path().join("snapshot.sqlite3")).await,
        Err(StoreError::HistorySnapshotBlocked)
    ));
    assert!(!backup.path().join("snapshot.sqlite3").exists());
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn explicit_v7_upgrade_preserves_unscoped_session() -> TestResult {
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
    ] {
        sqlx::raw_sql(migration).execute(&pool).await?;
    }
    sqlx::query("INSERT INTO local_owner VALUES(1,42,'alice')")
        .execute(&pool)
        .await?;
    sqlx::query("INSERT INTO conversation VALUES('alice','chat',100,NULL)")
        .execute(&pool)
        .await?;
    sqlx::query("INSERT INTO conversation_session VALUES('alice','session','chat',101,NULL)")
        .execute(&pool)
        .await?;
    sqlx::query("PRAGMA user_version=7").execute(&pool).await?;
    pool.close().await;
    assert!(matches!(
        Instance::open(dir.path()).await,
        Err(StoreError::UnsupportedSchema(7))
    ));
    Instance::upgrade(dir.path()).await?;
    let mut db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.status().await?.schema_version,
        ai_persistence::CURRENT_SCHEMA_VERSION
    );
    assert_eq!(db.list_sessions(42, None, 16).await?.len(), 1);
    assert!(
        db.session_project(42, &SessionId::parse("session")?)
            .await?
            .is_none()
    );
    let workspace = WorkspaceId::parse("w")?;
    let project = ProjectId::parse("p")?;
    db.create_workspace(42, &workspace).await?;
    db.create_project(42, &project, &workspace).await?;
    assert!(
        db.bind_conversation_project(42, &ConversationId::parse("chat")?, &project)
            .await
            .is_err()
    );
    db.close().await;
    Ok(())
}

#[cfg(feature = "tool-scope")]
#[tokio::test]
async fn tool_scope_rejects_wrong_owner_project_and_deleted_chat() -> TestResult {
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let owner = OwnerId::parse("alice")?;
    let workspace = WorkspaceId::parse("workspace")?;
    let project = ProjectId::parse("project")?;
    let chat = ConversationId::parse("chat")?;
    db.bind_local_owner(42, &owner).await?;
    db.create_workspace(42, &workspace).await?;
    db.create_project(42, &project, &workspace).await?;
    db.create_conversation(42, &chat, 100).await?;
    assert!(db.live_tool_scope(42, &chat).await?.is_none());
    db.bind_conversation_project(42, &chat, &project).await?;
    let scope = db
        .live_tool_scope(42, &chat)
        .await?
        .ok_or(StoreError::Integrity)?;
    assert_eq!(scope.owner, owner);
    assert_eq!(scope.workspace, workspace);
    assert_eq!(scope.project.as_ref(), Some(&project));
    assert_eq!(scope.conversation.as_ref(), Some(&chat));
    db.verify_live_tool_scope(42, &scope).await?;
    assert!(db.verify_live_tool_scope(43, &scope).await.is_err());
    let mut forged = scope.clone();
    forged.project = Some(ProjectId::parse("other")?);
    assert!(db.verify_live_tool_scope(42, &forged).await.is_err());
    forged = scope.clone();
    forged.owner = OwnerId::parse("other")?;
    assert!(db.verify_live_tool_scope(42, &forged).await.is_err());
    db.delete_conversation(42, &chat, 101).await?;
    assert!(db.verify_live_tool_scope(42, &scope).await.is_err());
    db.close().await;
    Ok(())
}

#[cfg(feature = "tool-scope")]
#[tokio::test]
async fn scheduler_scope_is_project_only_and_fails_after_retirement() -> TestResult {
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let owner = OwnerId::parse("alice")?;
    let workspace = WorkspaceId::parse("workspace")?;
    let project = ProjectId::parse("project")?;
    db.bind_local_owner(42, &owner).await?;
    db.create_workspace(42, &workspace).await?;
    db.create_project(42, &project, &workspace).await?;
    let scope = db
        .live_scheduler_scope(42, &project)
        .await?
        .ok_or(StoreError::Integrity)?;
    assert_eq!(scope.owner, owner);
    assert_eq!(scope.workspace, workspace);
    assert_eq!(scope.project.as_ref(), Some(&project));
    assert!(scope.conversation.is_none());
    db.verify_live_scheduler_scope(42, &scope).await?;
    assert!(db.verify_live_scheduler_scope(43, &scope).await.is_err());
    let mut forged = scope.clone();
    forged.conversation = Some(ConversationId::parse("chat")?);
    assert!(db.verify_live_scheduler_scope(42, &forged).await.is_err());
    forged = scope.clone();
    forged.workspace = WorkspaceId::parse("other")?;
    assert!(db.verify_live_scheduler_scope(42, &forged).await.is_err());
    db.retire_project(42, &project).await?;
    assert!(db.verify_live_scheduler_scope(42, &scope).await.is_err());
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn project_display_name_keeps_identity_and_respects_retirement() -> TestResult {
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    db.bind_local_owner(42, &OwnerId::parse("alice")?).await?;
    let w = WorkspaceId::parse("w")?;
    let p = ProjectId::parse("p")?;
    db.create_workspace(42, &w).await?;
    db.create_project(42, &p, &w).await?;
    assert_eq!(
        db.list_projects(42, &w, None, 1).await?[0].display_name,
        "p"
    );
    assert!(db.rename_project(43, &p, "foreign").await.is_err());
    for name in ["", " spaced ", "bad\nname", &"é".repeat(129)] {
        assert!(matches!(
            db.rename_project(42, &p, name).await,
            Err(StoreError::InvalidProjectName)
        ));
    }
    db.rename_project(42, &p, "Proyecto de IA").await?;
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    let row = db.list_projects(42, &w, None, 1).await?.remove(0);
    assert_eq!(row.id, p);
    assert_eq!(row.workspace, w);
    assert_eq!(row.display_name, "Proyecto de IA");
    db.retire_project(42, &p).await?;
    assert!(db.rename_project(42, &p, "retired").await.is_err());
    assert_eq!(
        db.list_projects(42, &w, None, 1).await?[0].display_name,
        "Proyecto de IA"
    );
    db.close().await;
    Ok(())
}
