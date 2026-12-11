use ai_domain::{
    ConversationId, CorrelationId, Origin, OwnerId, ProjectId, RunEvent, RunEventInput, RunId,
    RunState, Version, WorkspaceId,
};
use ai_persistence::{
    Instance, Language, Scope, Setting, SettingKey, StoreError, Theme, restore_new,
};
use std::{error::Error, fs};

type TestResult = Result<(), Box<dyn Error>>;
fn private_dir() -> std::io::Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    Ok(dir)
}
fn event(owner: &str, run: &str, seq: u64, state: RunState) -> Result<RunEvent, Box<dyn Error>> {
    Ok(RunEvent::new(RunEventInput {
        owner: OwnerId::parse(owner)?,
        run: RunId::parse(run)?,
        correlation: CorrelationId::parse("correlation")?,
        created_ms: 100,
        timestamp_ms: 100 + seq,
        sequence: seq,
        version: Version::V1,
        origin: Origin::Local,
        state,
    })?)
}

#[tokio::test]
async fn configuration_inherits_and_survives_reopen() -> TestResult {
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    let w = Scope::Workspace(WorkspaceId::parse("w")?);
    let p = Scope::Project(ProjectId::parse("p")?);
    let s = Scope::Session(ConversationId::parse("s")?);
    let w2 = Scope::Workspace(WorkspaceId::parse("w2")?);
    db.register_scope(&w, &Scope::Global).await?;
    db.register_scope(&w2, &Scope::Global).await?;
    db.register_scope(&p, &w).await?;
    db.register_scope(&s, &p).await?;
    assert!(matches!(
        db.register_scope(&p, &w2).await,
        Err(StoreError::InvalidScope)
    ));
    assert!(matches!(
        db.register_scope(&s, &w).await,
        Err(StoreError::InvalidScope)
    ));
    assert_eq!(db.resolve_setting(&s, SettingKey::Theme).await?, None);
    db.set_setting(&Scope::Global, Setting::Theme(Theme::System))
        .await?;
    db.set_setting(&w, Setting::Theme(Theme::Dark)).await?;
    db.set_setting(&p, Setting::Theme(Theme::Light)).await?;
    db.set_setting(&s, Setting::Theme(Theme::Dark)).await?;
    db.set_setting(&s, Setting::Language(Language::English))
        .await?;
    assert_eq!(
        db.resolve_setting(&s, SettingKey::Theme).await?,
        Some((Setting::Theme(Theme::Dark), 3))
    );
    assert_eq!(
        db.resolve_setting(&w2, SettingKey::Theme).await?,
        Some((Setting::Theme(Theme::System), 0))
    );
    db.clear_setting(&s, SettingKey::Theme).await?;
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.resolve_setting(&s, SettingKey::Theme).await?,
        Some((Setting::Theme(Theme::Light), 2))
    );
    assert_eq!(
        db.resolve_setting(&s, SettingKey::Language).await?,
        Some((Setting::Language(Language::English), 3))
    );
    assert!(db.status().await?.wal_enabled);
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn invalid_scope_is_not_global() -> TestResult {
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    let missing = Scope::Workspace(WorkspaceId::parse("missing")?);
    db.set_setting(&Scope::Global, Setting::Theme(Theme::Dark))
        .await?;
    assert!(matches!(
        db.resolve_setting(&missing, SettingKey::Theme).await,
        Err(StoreError::InvalidScope)
    ));
    assert!(matches!(
        db.set_setting(&missing, Setting::Theme(Theme::Light)).await,
        Err(StoreError::InvalidScope)
    ));
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn exclusive_directory_lease_and_no_overwrite() -> TestResult {
    let dir = private_dir()?;
    assert!(matches!(
        Instance::open(dir.path()).await,
        Err(StoreError::MissingDatabase)
    ));
    let db = Instance::initialize(dir.path()).await?;
    assert!(matches!(
        Instance::open(dir.path()).await,
        Err(StoreError::Busy)
    ));
    assert!(matches!(
        Instance::initialize(dir.path()).await,
        Err(StoreError::Busy)
    ));
    db.close().await;
    assert!(Instance::initialize(dir.path()).await.is_err());
    Instance::open(dir.path()).await?.close().await;
    Ok(())
}

#[tokio::test]
async fn event_sequence_and_owner_are_isolated() -> TestResult {
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    db.append_event(&event("one", "r", 1, RunState::Queued)?)
        .await?;
    assert!(matches!(
        db.append_event(&event("one", "r", 1, RunState::Queued)?)
            .await,
        Err(StoreError::InvalidEvent)
    ));
    assert!(matches!(
        db.append_event(&event("one", "r", 3, RunState::Model)?)
            .await,
        Err(StoreError::InvalidEvent)
    ));
    db.append_event(&event("one", "r", 2, RunState::Preparing)?)
        .await?;
    db.append_event(&event("two", "r", 1, RunState::Queued)?)
        .await?;
    let run = RunId::parse("r")?;
    let owner = OwnerId::parse("one")?;
    assert_eq!(
        db.events_after(&owner, &run, 0, 1).await?[0]
            .event
            .sequence(),
        1
    );
    assert_eq!(
        db.events_after(&owner, &run, 1, 1).await?[0]
            .event
            .sequence(),
        2
    );
    assert!(
        db.events_after(&OwnerId::parse("other")?, &run, 0, 10)
            .await?
            .is_empty()
    );
    assert!(db.events_after(&owner, &run, 0, 0).await.is_err());
    db.append_event(&event("one", "r", 3, RunState::Completed)?)
        .await?;
    assert!(
        db.append_event(&event("one", "r", 4, RunState::Model)?)
            .await
            .is_err()
    );
    assert_eq!(db.status().await?.run_count, 2);
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn recovery_is_transactional_and_idempotent() -> TestResult {
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    for r in ["active", "queued", "finished"] {
        db.append_event(&event("owner", r, 1, RunState::Queued)?)
            .await?;
    }
    db.append_event(&event("owner", "active", 2, RunState::RunningTool)?)
        .await?;
    db.append_event(&event("owner", "finished", 2, RunState::Completed)?)
        .await?;
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    assert_eq!(db.recover_interrupted(99).await?.interrupted, 1);
    assert_eq!(db.recover_interrupted(500).await?.interrupted, 0);
    let owner = OwnerId::parse("owner")?;
    let rows = db
        .events_after(&owner, &RunId::parse("active")?, 2, 10)
        .await?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].event.state(), RunState::Interrupted);
    assert_eq!(rows[0].event.timestamp_ms(), 102);
    assert_eq!(db.status().await?.interrupted_count, 1);
    assert_eq!(
        db.events_after(&owner, &RunId::parse("queued")?, 0, 10)
            .await?
            .len(),
        1
    );
    assert_eq!(
        db.events_after(&owner, &RunId::parse("finished")?, 0, 10)
            .await?
            .len(),
        2
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn snapshot_includes_committed_state_and_restore_never_overwrites() -> TestResult {
    let source = private_dir()?;
    let backup_dir = private_dir()?;
    let target = private_dir()?;
    let db = Instance::initialize(source.path()).await?;
    db.set_setting(&Scope::Global, Setting::Language(Language::Spanish))
        .await?;
    db.append_event(&event("owner", "r", 1, RunState::Queued)?)
        .await?;
    let backup = backup_dir.path().join("snapshot.sqlite3");
    db.backup(&backup).await?;
    db.set_setting(&Scope::Global, Setting::Language(Language::English))
        .await?;
    assert!(db.backup(&backup).await.is_err());
    assert!(
        db.backup(&source.path().join("instance.lock"))
            .await
            .is_err()
    );
    restore_new(&backup, target.path()).await?;
    let restored = Instance::open(target.path()).await?;
    assert_eq!(
        restored
            .resolve_setting(&Scope::Global, SettingKey::Language)
            .await?,
        Some((Setting::Language(Language::Spanish), 0))
    );
    assert_eq!(restored.status().await?.run_count, 1);
    restored.close().await;
    assert!(restore_new(&backup, target.path()).await.is_err());
    assert_eq!(
        db.resolve_setting(&Scope::Global, SettingKey::Language)
            .await?,
        Some((Setting::Language(Language::English), 0))
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn restore_rejects_bad_source_without_publishing_database() -> TestResult {
    let source = private_dir()?;
    let target = private_dir()?;
    let file = source.path().join("bad.sqlite3");
    fs::write(&file, b"not sqlite")?;
    assert!(restore_new(&file, target.path()).await.is_err());
    assert!(!target.path().join("state.sqlite3").exists());
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn rejects_public_directory_and_symlink_database() -> TestResult {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = private_dir()?;
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755))?;
    assert!(matches!(
        Instance::initialize(dir.path()).await,
        Err(StoreError::UnsafePath)
    ));
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    let file = dir.path().join("unrelated");
    fs::write(&file, b"sentinel")?;
    symlink(&file, dir.path().join("state.sqlite3"))?;
    assert!(matches!(
        Instance::initialize(dir.path()).await,
        Err(StoreError::UnsafePath)
    ));
    assert_eq!(fs::read(&file)?, b"sentinel");
    Ok(())
}

#[tokio::test]
async fn snapshot_refuses_destination_companions_without_touching_them() -> TestResult {
    let source = private_dir()?;
    let copies = private_dir()?;
    let db = Instance::initialize(source.path()).await?;
    let destination = copies.path().join("snapshot.sqlite3");
    for suffix in ["-wal", "-shm", "-journal"] {
        let sidecar = copies.path().join(format!("snapshot.sqlite3{suffix}"));
        fs::write(&sidecar, b"unrelated")?;
        assert!(matches!(
            db.backup(&destination).await,
            Err(StoreError::UnsafePath)
        ));
        assert_eq!(fs::read(&sidecar)?, b"unrelated");
        assert!(!destination.exists());
        fs::remove_file(sidecar)?;
    }
    db.backup(&destination).await?;
    assert_eq!(fs::read_dir(copies.path())?.count(), 2);
    assert!(copies.path().join("instance.lock").is_file());
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn restore_refuses_source_companions_without_touching_them() -> TestResult {
    let source = private_dir()?;
    let copies = private_dir()?;
    let target = private_dir()?;
    let db = Instance::initialize(source.path()).await?;
    let snapshot = copies.path().join("snapshot.sqlite3");
    db.backup(&snapshot).await?;
    db.close().await;
    let companion = copies.path().join("snapshot.sqlite3-wal");
    fs::write(&companion, b"untrusted companion")?;
    assert!(matches!(
        restore_new(&snapshot, target.path()).await,
        Err(StoreError::UnsafePath)
    ));
    assert_eq!(fs::read(&companion)?, b"untrusted companion");
    assert!(!target.path().join("state.sqlite3").exists());
    fs::remove_file(companion)?;
    restore_new(&snapshot, target.path()).await?;
    assert!(target.path().join("state.sqlite3").exists());
    assert!(
        !fs::read_dir(target.path())?
            .filter_map(Result::ok)
            .any(|entry| entry
                .file_name()
                .to_string_lossy()
                .starts_with(".snapshot-"))
    );
    Ok(())
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn storage_rejects_symlink_and_writable_ancestors() -> TestResult {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let outer = private_dir()?;
    let child = outer.path().join("child");
    fs::create_dir(&child)?;
    fs::set_permissions(&child, fs::Permissions::from_mode(0o700))?;
    let link = outer.path().join("alias");
    symlink(outer.path(), &link)?;
    assert!(matches!(
        Instance::initialize(&link.join("child")).await,
        Err(StoreError::UnsafePath)
    ));
    fs::set_permissions(outer.path(), fs::Permissions::from_mode(0o770))?;
    assert!(matches!(
        Instance::initialize(&child).await,
        Err(StoreError::UnsafePath)
    ));
    assert!(!child.join("instance.lock").exists());
    fs::set_permissions(outer.path(), fs::Permissions::from_mode(0o700))?;
    let db = Instance::initialize(&child).await?;
    db.close().await;
    Ok(())
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn storage_rejects_writable_shared_lease_database_and_sidecars() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let dir = private_dir()?;
    Instance::initialize(dir.path()).await?.close().await;
    for name in ["instance.lock", "state.sqlite3"] {
        let path = dir.path().join(name);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o660))?;
        assert!(matches!(
            Instance::open(dir.path()).await,
            Err(StoreError::UnsafePath)
        ));
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    }
    let sidecar = dir.path().join("state.sqlite3-wal");
    // Preserve a sentinel; rejection must precede any SQLite open.
    fs::write(&sidecar, b"sentinel")?;
    fs::set_permissions(&sidecar, fs::Permissions::from_mode(0o666))?;
    assert!(matches!(
        Instance::open(dir.path()).await,
        Err(StoreError::UnsafePath)
    ));
    assert_eq!(fs::read(&sidecar)?, b"sentinel");
    fs::remove_file(sidecar)?;
    Instance::open(dir.path()).await?.close().await;
    Ok(())
}

#[tokio::test]
async fn backup_and_restore_refuse_busy_peer_directory() -> TestResult {
    let source = private_dir()?;
    let copies = private_dir()?;
    let target = private_dir()?;
    let db = Instance::initialize(source.path()).await?;
    let peer = Instance::initialize(copies.path()).await?;
    let file = copies.path().join("snapshot.sqlite3");
    assert!(matches!(db.backup(&file).await, Err(StoreError::Busy)));
    assert!(!file.exists());
    peer.close().await;
    db.backup(&file).await?;
    let peer = Instance::open(copies.path()).await?;
    assert!(matches!(
        restore_new(&file, target.path()).await,
        Err(StoreError::Busy)
    ));
    assert!(!target.path().join("state.sqlite3").exists());
    peer.close().await;
    restore_new(&file, target.path()).await?;
    db.close().await;
    Ok(())
}
