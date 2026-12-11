use ai_domain::{ConversationId, OwnerId, ProjectId, SessionId, WorkspaceId};
use ai_persistence::{
    Instance, Language, PreferenceScope, ResolvedPreference, Scope, Setting, SettingKey,
    StoreError, Theme,
};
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
async fn precedence_clear_and_reopen() -> TestResult {
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let w = WorkspaceId::parse("w")?;
    let p = ProjectId::parse("p")?;
    let c = ConversationId::parse("chat")?;
    let s = SessionId::parse("s")?;
    db.bind_local_owner(42, &OwnerId::parse("alice")?).await?;
    db.create_workspace(42, &w).await?;
    db.create_project(42, &p, &w).await?;
    db.create_conversation(42, &c, 100).await?;
    db.bind_conversation_project(42, &c, &p).await?;
    db.create_session(42, &s, &c, 101).await?;
    let target = PreferenceScope::Session(s);
    let scopes = [
        PreferenceScope::Global,
        PreferenceScope::Workspace(w),
        PreferenceScope::Project(p),
        target.clone(),
    ];
    let themes = [Theme::System, Theme::Light, Theme::Dark, Theme::Light];
    for (scope, theme) in scopes.iter().zip(themes) {
        let value = Setting::Theme(theme);
        db.set_owner_preference(42, scope, value).await?;
        assert_eq!(
            db.resolve_owner_preference(42, &target, SettingKey::Theme)
                .await?,
            Some(ResolvedPreference {
                value,
                source: scope.clone()
            })
        );
    }
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    for (scope, theme) in scopes.iter().zip(themes).rev() {
        assert_eq!(
            db.resolve_owner_preference(42, &target, SettingKey::Theme)
                .await?,
            Some(ResolvedPreference {
                value: Setting::Theme(theme),
                source: scope.clone()
            })
        );
        db.clear_owner_preference(42, scope, SettingKey::Theme)
            .await?;
    }
    assert_eq!(
        db.resolve_owner_preference(42, &target, SettingKey::Theme)
            .await?,
        None
    );
    db.close().await;
    Instance::check(dir.path()).await?;
    Ok(())
}
#[tokio::test]
async fn owner_legacy_and_snapshot_boundaries() -> TestResult {
    let dir = private_dir()?;
    let dest = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let g = PreferenceScope::Global;
    assert!(matches!(
        db.resolve_owner_preference(42, &g, SettingKey::Theme).await,
        Err(StoreError::InvalidScope)
    ));
    db.bind_local_owner(42, &OwnerId::parse("alice")?).await?;
    db.set_setting(&Scope::Global, Setting::Theme(Theme::Dark))
        .await?;
    assert_eq!(
        db.resolve_owner_preference(42, &g, SettingKey::Theme)
            .await?,
        None
    );
    db.set_owner_preference(42, &g, Setting::Language(Language::English))
        .await?;
    assert!(
        db.set_owner_preference(43, &g, Setting::Language(Language::Spanish))
            .await
            .is_err()
    );
    assert!(
        db.clear_owner_preference(43, &g, SettingKey::Language)
            .await
            .is_err()
    );
    assert!(
        db.resolve_owner_preference(43, &g, SettingKey::Language)
            .await
            .is_err()
    );
    assert!(matches!(
        db.backup(&dest.path().join("backup.sqlite3")).await,
        Err(StoreError::HistorySnapshotBlocked)
    ));
    assert_eq!(
        db.resolve_setting(&Scope::Global, SettingKey::Theme)
            .await?,
        Some((Setting::Theme(Theme::Dark), 0))
    );
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn closed_session_no_longer_resolves() -> TestResult {
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    db.bind_local_owner(42, &OwnerId::parse("alice")?).await?;
    let chat = ConversationId::parse("chat")?;
    let session = SessionId::parse("s")?;
    db.create_conversation(42, &chat, 100).await?;
    db.create_session(42, &session, &chat, 101).await?;
    let scope = PreferenceScope::Session(session.clone());
    db.set_owner_preference(42, &scope, Setting::Theme(Theme::Dark))
        .await?;
    db.close_session(42, &session, 102).await?;
    assert!(
        db.resolve_owner_preference(42, &scope, SettingKey::Theme)
            .await
            .is_err()
    );
    assert!(
        db.set_owner_preference(42, &scope, Setting::Theme(Theme::Light))
            .await
            .is_err()
    );
    assert!(
        db.clear_owner_preference(42, &scope, SettingKey::Theme)
            .await
            .is_err()
    );
    db.close().await;
    Instance::check(dir.path()).await?;
    Ok(())
}
