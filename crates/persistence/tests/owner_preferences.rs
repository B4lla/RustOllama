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

#[tokio::test]
async fn atomic_preference_snapshot_inherits_and_survives_restart() -> TestResult {
    use ai_persistence::PreferenceChange::{Inherit, Set};

    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    db.bind_local_owner(42, &OwnerId::parse("alice")?).await?;
    let workspace = WorkspaceId::parse("w")?;
    let project = ProjectId::parse("project")?;
    let sibling = ProjectId::parse("sibling")?;
    db.create_workspace(42, &workspace).await?;
    db.create_project(42, &project, &workspace).await?;
    db.create_project(42, &sibling, &workspace).await?;
    let global = PreferenceScope::Global;
    let project_scope = PreferenceScope::Project(project.clone());
    let workspace_scope = PreferenceScope::Workspace(workspace);
    assert_eq!(db.owner_preference_snapshot(42, &global).await?.theme, None);
    let global_patch = [
        Set(Setting::Theme(Theme::Dark)),
        Set(Setting::Language(Language::English)),
    ];
    db.apply_owner_preferences(42, &global, &global_patch)
        .await?;
    db.apply_owner_preferences(42, &workspace_scope, &[Set(Setting::Theme(Theme::Light))])
        .await?;
    let project_patch = [
        Set(Setting::Theme(Theme::System)),
        Set(Setting::Language(Language::Spanish)),
    ];
    let saved = db
        .apply_owner_preferences(42, &project_scope, &project_patch)
        .await?;
    assert_eq!(
        saved.theme,
        Some(ResolvedPreference {
            value: Setting::Theme(Theme::System),
            source: project_scope.clone()
        })
    );
    assert_eq!(
        saved.language,
        Some(ResolvedPreference {
            value: Setting::Language(Language::Spanish),
            source: project_scope.clone()
        })
    );
    let sibling = db
        .owner_preference_snapshot(42, &PreferenceScope::Project(sibling))
        .await?;
    assert_eq!(
        sibling.theme.ok_or(StoreError::Integrity)?.source,
        workspace_scope
    );
    assert_eq!(
        sibling.language.ok_or(StoreError::Integrity)?.source,
        global
    );
    assert!(matches!(
        db.apply_owner_preferences(42, &project_scope, &[]).await,
        Err(StoreError::InvalidPreferencePatch)
    ));
    assert!(matches!(
        db.apply_owner_preferences(
            42,
            &project_scope,
            &[
                Set(Setting::Theme(Theme::Light)),
                Inherit(SettingKey::Theme)
            ]
        )
        .await,
        Err(StoreError::InvalidPreferencePatch)
    ));
    assert!(
        db.apply_owner_preferences(43, &project_scope, &project_patch)
            .await
            .is_err()
    );
    assert!(
        db.owner_preference_snapshot(43, &project_scope)
            .await
            .is_err()
    );
    db.close().await;

    let mut db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.owner_preference_snapshot(42, &project_scope).await?,
        saved
    );
    let inherited = db
        .apply_owner_preferences(42, &project_scope, &[Inherit(SettingKey::Theme)])
        .await?;
    assert_eq!(
        inherited.theme.ok_or(StoreError::Integrity)?.source,
        workspace_scope
    );
    assert_eq!(inherited.language, saved.language);
    db.retire_project(42, &project).await?;
    assert!(
        db.owner_preference_snapshot(42, &project_scope)
            .await
            .is_err()
    );
    assert!(
        db.apply_owner_preferences(42, &project_scope, &project_patch)
            .await
            .is_err()
    );
    db.close().await;
    Instance::check(dir.path()).await?;
    Ok(())
}

#[tokio::test]
async fn failed_second_key_rolls_back_first_key() -> TestResult {
    use ai_persistence::PreferenceChange::Set;
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    db.bind_local_owner(42, &OwnerId::parse("alice")?).await?;
    db.set_owner_preference(42, &PreferenceScope::Global, Setting::Theme(Theme::Dark))
        .await?;
    let before = db
        .owner_preference_snapshot(42, &PreferenceScope::Global)
        .await?;
    db.close().await;

    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(SqliteConnectOptions::new().filename(dir.path().join("state.sqlite3")))
        .await?;
    sqlx::raw_sql(
        "CREATE TRIGGER reject_test_language BEFORE INSERT ON owner_preference
         WHEN NEW.key='language' BEGIN SELECT RAISE(ABORT,'test failure'); END;",
    )
    .execute(&pool)
    .await?;
    pool.close().await;

    let mut db = Instance::open(dir.path()).await?;
    assert!(
        db.apply_owner_preferences(
            42,
            &PreferenceScope::Global,
            &[
                Set(Setting::Theme(Theme::Light)),
                Set(Setting::Language(Language::Spanish))
            ]
        )
        .await
        .is_err()
    );
    assert_eq!(
        db.owner_preference_snapshot(42, &PreferenceScope::Global)
            .await?,
        before
    );
    db.close().await;
    Ok(())
}
