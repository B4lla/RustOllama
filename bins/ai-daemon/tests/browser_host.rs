#![cfg(all(target_os = "linux", feature = "browser-session-lab"))]
use ai_context_engine::{Binding, Budget};
use ai_daemon::browser_host::BrowserHost;
use ai_domain::{ConversationId, OwnerId, ProjectId, SessionId, WorkspaceId};
use ai_persistence::Instance;

#[tokio::test]
async fn browser_host_freezes_active_context_and_rejects_foreign_or_revoked_sessions()
-> Result<(), Box<dyn std::error::Error>> {
    use std::{fs, os::unix::fs::PermissionsExt};
    let dir = tempfile::tempdir()?;
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    let mut db = Instance::initialize(dir.path()).await?;
    let owner = OwnerId::parse("alice")?;
    let workspace = WorkspaceId::parse("workspace")?;
    let project = ProjectId::parse("project")?;
    let chat = ConversationId::parse("chat")?;
    let session = SessionId::parse("session")?;
    db.bind_local_owner(42, &owner).await?;
    db.create_workspace(42, &workspace).await?;
    db.create_project(42, &project, &workspace).await?;
    db.create_conversation(42, &chat, 100).await?;
    db.bind_conversation_project(42, &chat, &project).await?;
    db.create_session(42, &session, &chat, 101).await?;
    let binding = Binding {
        model: [1; 32],
        tokenizer: [2; 32],
        template_and_tools: [3; 32],
    };
    let budget = Budget {
        window: 4096,
        output_reserve: 512,
        margin: 128,
    };
    let mut host = BrowserHost::default();
    let mut other = BrowserHost::default();
    assert!(
        host.open(&db, 43, &session, binding, budget, Vec::new(), 1)
            .await
            .is_err()
    );
    let h = host
        .open(&db, 42, &session, binding, budget, Vec::new(), 2)
        .await?;
    assert!(
        host.open(&db, 42, &session, binding, budget, Vec::new(), 3)
            .await
            .is_err()
    );
    let foreign = other
        .open(&db, 42, &session, binding, budget, Vec::new(), 3)
        .await?;
    assert!(
        host.with_idle(&db, 42, foreign, 4, |_, _, _| Ok(()))
            .await
            .is_err()
    );
    let lease = host.begin_model(&db, 42, h, 5).await?;
    assert!(
        host.with_idle(&db, 42, h, 6, |_, _, _| Ok(()))
            .await
            .is_err()
    );
    assert!(host.close(&db, 42, h, 6).await.is_err());
    assert_eq!(host.expire_idle(600_010)?, 0);
    assert!(host.model_live(&db, 42, &lease, 600_011).await);
    db.close_session(42, &session, 200).await?;
    assert!(!host.model_live(&db, 42, &lease, 600_012).await);
    assert_eq!(host.expire_idle(1_200_013)?, 0);
    assert!(other.finish_model(&lease, 1_200_013).is_err());
    host.finish_model(&lease, 1_200_014)?;
    assert!(host.finish_model(&lease, 1_200_015).is_err());
    assert!(
        host.with_idle(&db, 42, h, 1_200_016, |_, _, _| Ok(()))
            .await
            .is_err()
    );
    db.close().await;
    Ok(())
}
