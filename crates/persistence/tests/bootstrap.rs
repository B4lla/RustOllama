use ai_persistence::{CURRENT_SCHEMA_VERSION, Instance, StartupState, StoreError};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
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

#[tokio::test]
async fn bootstraps_once_and_reopens_under_the_same_lease() -> TestResult {
    let dir = private_dir()?;
    let (db, startup) = Instance::open_or_initialize(dir.path()).await?;
    assert_eq!(startup, StartupState::Created);
    assert_eq!(db.status().await?.schema_version, CURRENT_SCHEMA_VERSION);
    assert!(matches!(
        Instance::open_or_initialize(dir.path()).await,
        Err(StoreError::Busy)
    ));
    db.set_autostart_preference(true).await?;
    db.close().await;

    let (db, startup) = Instance::open_or_initialize(dir.path()).await?;
    assert_eq!(startup, StartupState::Existing);
    assert!(db.product_preferences().await?.autostart_requested);
    assert!(db.status().await?.wal_enabled);
    db.close().await;
    Instance::check(dir.path()).await?;
    Ok(())
}

#[tokio::test]
async fn bootstrap_does_not_upgrade_existing_legacy_database() -> TestResult {
    let dir = private_dir()?;
    let path = dir.path().join("state.sqlite3");
    let mut sqlite = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true),
    )
    .await?;
    sqlx::raw_sql(include_str!("../migrations/0001_initial.sql"))
        .execute(&mut sqlite)
        .await?;
    sqlx::query("PRAGMA user_version=1")
        .execute(&mut sqlite)
        .await?;
    sqlite.close().await?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    }
    let before = fs::read(&path)?;
    assert!(matches!(
        Instance::open_or_initialize(dir.path()).await,
        Err(StoreError::UnsupportedSchema(1))
    ));
    assert_eq!(fs::read(&path)?, before);
    assert!(!dir.path().join("state.sqlite3-wal").exists());

    Instance::upgrade(dir.path()).await?;
    let (db, startup) = Instance::open_or_initialize(dir.path()).await?;
    assert_eq!(startup, StartupState::Existing);
    assert_eq!(db.status().await?.schema_version, CURRENT_SCHEMA_VERSION);
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn bootstrap_refuses_orphan_companions_without_discard() -> TestResult {
    let dir = private_dir()?;
    let wal = dir.path().join("state.sqlite3-wal");
    fs::write(&wal, b"fixture kept")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&wal, fs::Permissions::from_mode(0o600))?;
    }
    assert!(matches!(
        Instance::open_or_initialize(dir.path()).await,
        Err(StoreError::Integrity)
    ));
    assert!(!dir.path().join("state.sqlite3").exists());
    assert_eq!(fs::read(wal)?, b"fixture kept");
    Ok(())
}

#[tokio::test]
async fn bootstrap_never_replaces_unreadable_sqlite_content() -> TestResult {
    let dir = private_dir()?;
    let path = dir.path().join("state.sqlite3");
    fs::write(&path, b"not a database")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    }
    assert!(Instance::open_or_initialize(dir.path()).await.is_err());
    assert_eq!(fs::read(path)?, b"not a database");
    Ok(())
}
