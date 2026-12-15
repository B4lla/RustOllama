use ai_domain::{ConversationId, OwnerId};
use ai_persistence::{CasInventory, Instance, StoreError};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use std::error::Error;
type TestResult = Result<(), Box<dyn Error>>;
fn private_dir() -> std::io::Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)] {
        use std::{fs, os::unix::fs::PermissionsExt};
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    Ok(dir)
}
#[tokio::test]
async fn preflight_counts_tombstones_and_never_authorizes() -> TestResult {
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    assert!(matches!(Instance::backup_preflight(dir.path()).await, Err(StoreError::Busy)));
    db.bind_local_owner(42, &OwnerId::parse("alice")?).await?;
    let chat = ConversationId::parse("chat")?;
    db.create_conversation(42, &chat, 100).await?;
    db.delete_conversation(42, &chat, 101).await?;
    db.close().await;
    let report = Instance::backup_preflight(dir.path()).await?;
    assert_eq!(report.sqlite_schema, ai_persistence::CURRENT_SCHEMA_VERSION);
    assert!(report.sqlite_allocated_bytes > 0);
    assert_eq!(report.cas, CasInventory::Unknown);
    assert!(report.fixture_blocked);
    assert!(!report.backup_authorized());
    assert_eq!(report.tables.iter().find(|t| t.table == "conversation").map(|t| t.rows), Some(1));
    assert_eq!(report.tables.iter().find(|t| t.table == "conversation_message").map(|t| t.rows), Some(0));
    Ok(())
}

#[tokio::test]
async fn schema_extension_is_not_silently_copied() -> TestResult {
    for ddl in ["CREATE TABLE extra(secret TEXT)", "ALTER TABLE setting ADD COLUMN extra TEXT", "CREATE VIEW extra AS SELECT 1"] {
        let dir = private_dir()?;
        let dest = private_dir()?;
        Instance::initialize(dir.path()).await?.close().await;
        let options = SqliteConnectOptions::new().filename(dir.path().join("state.sqlite3"));
        let pool = SqlitePoolOptions::new().max_connections(1).connect_with(options).await?;
        sqlx::query(ddl).execute(&pool).await?;
        pool.close().await;
        assert!(matches!(Instance::backup_preflight(dir.path()).await, Err(StoreError::BackupInventoryUnavailable)));
        let db = Instance::open(dir.path()).await?;
        let target = dest.path().join("snapshot.sqlite3");
        assert!(matches!(db.backup(&target).await, Err(StoreError::BackupInventoryUnavailable)));
        assert!(!target.exists());
        db.close().await;
    }
    Ok(())
}

#[tokio::test]
async fn fixture_inventory_stays_unknown_for_cas_even_if_sqlite_empty() -> TestResult {
    let dir = private_dir()?;
    Instance::initialize(dir.path()).await?.close().await;
    let report = Instance::backup_preflight(dir.path()).await?;
    assert_eq!(report.tables.len(), 133);
    assert_eq!(report.tables.iter().find(|t| t.table == "conversation_title").map(|t| t.rows), Some(0));
    assert_eq!(report.tables.iter().find(|t| t.table == "owner_project_name").map(|t| t.rows), Some(0));
    assert!(!report.fixture_blocked);
    assert_eq!(report.cas, CasInventory::Unknown);
    assert!(!report.backup_authorized());
    Ok(())
}

#[tokio::test]
async fn unlinked_cas_metadata_alone_blocks_fixture_backup() -> TestResult {
    let dir = private_dir()?;
    let dest = private_dir()?;
    Instance::initialize(dir.path()).await?.close().await;
    let pool = SqlitePoolOptions::new().max_connections(1).connect_with(
        SqliteConnectOptions::new().filename(dir.path().join("state.sqlite3")).foreign_keys(true)
    ).await?;
    sqlx::query("INSERT INTO cas_blob(hash,bytes,committed_ms) VALUES(zeroblob(32),5,100)").execute(&pool).await?;
    pool.close().await;
    let report = Instance::backup_preflight(dir.path()).await?;
    assert_eq!(report.tables.iter().find(|t| t.table == "cas_blob").map(|t| t.rows), Some(1));
    assert!(report.fixture_blocked);
    assert_eq!(report.cas, CasInventory::Unknown);
    let db = Instance::open(dir.path()).await?;
    let target = dest.path().join("snapshot.sqlite3");
    assert!(matches!(db.backup(&target).await, Err(StoreError::HistorySnapshotBlocked)));
    assert!(!target.exists());
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn provider_metadata_alone_blocks_fixture_backup() -> TestResult {
    let dir = private_dir()?;
    let dest = private_dir()?;
    Instance::initialize(dir.path()).await?.close().await;
    let pool = SqlitePoolOptions::new().max_connections(1).connect_with(
        SqliteConnectOptions::new().filename(dir.path().join("state.sqlite3")).foreign_keys(true)
    ).await?;
    sqlx::query("INSERT INTO local_owner VALUES(1,42,'alice')").execute(&pool).await?;
    sqlx::query("INSERT INTO provider_account_epoch(owner_id,account_id,epoch,provider,billing_kind,bound_ms) VALUES('alice','local',1,'local','local',100)").execute(&pool).await?;
    pool.close().await;
    let report = Instance::backup_preflight(dir.path()).await?;
    assert!(report.fixture_blocked);
    assert_eq!(report.tables.iter().find(|t| t.table == "provider_account_epoch").map(|t| t.rows), Some(1));
    let db = Instance::open(dir.path()).await?;
    let target = dest.path().join("snapshot.sqlite3");
    assert!(matches!(db.backup(&target).await, Err(StoreError::HistorySnapshotBlocked)));
    assert!(!target.exists());
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn node_identity_alone_blocks_fixture_backup() -> TestResult {
    let dir = private_dir()?;
    let dest = private_dir()?;
    Instance::initialize(dir.path()).await?.close().await;
    let pool = SqlitePoolOptions::new().max_connections(1).connect_with(
        SqliteConnectOptions::new().filename(dir.path().join("state.sqlite3")).foreign_keys(true)
    ).await?;
    sqlx::query("INSERT INTO local_owner VALUES(1,42,'alice')").execute(&pool).await?;
    sqlx::query("INSERT INTO node_identity_epoch(owner_id,node_id,epoch,spki_hash,review_ref,paired_ms,expires_ms) VALUES('alice','node',1,zeroblob(32),'review',100,200)").execute(&pool).await?;
    pool.close().await;
    let report = Instance::backup_preflight(dir.path()).await?;
    assert!(report.fixture_blocked);
    assert_eq!(report.tables.iter().find(|t| t.table == "node_identity_epoch").map(|t| t.rows), Some(1));
    let db = Instance::open(dir.path()).await?;
    let target = dest.path().join("snapshot.sqlite3");
    assert!(matches!(db.backup(&target).await, Err(StoreError::HistorySnapshotBlocked)));
    assert!(!target.exists());
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn credential_checkpoint_blocks_fixture_backup_even_after_revocation() -> TestResult {
    let dir = private_dir()?;
    let dest = private_dir()?;
    Instance::initialize(dir.path()).await?.close().await;
    let pool = SqlitePoolOptions::new().max_connections(1).connect_with(
        SqliteConnectOptions::new().filename(dir.path().join("state.sqlite3")).foreign_keys(true)
    ).await?;
    sqlx::query("INSERT INTO credential_registry VALUES('alice',0,'{}')").execute(&pool).await?;
    sqlx::query("INSERT INTO credential_authority VALUES(1,'alice',0,'{}')").execute(&pool).await?;
    pool.close().await;
    let report = Instance::backup_preflight(dir.path()).await?;
    assert!(report.fixture_blocked);
    for name in ["credential_registry", "credential_authority"] {
        assert_eq!(report.tables.iter().find(|t| t.table == name).map(|t| t.rows), Some(1));
    }
    let db = Instance::open(dir.path()).await?;
    let target = dest.path().join("snapshot.sqlite3");
    assert!(matches!(db.backup(&target).await, Err(StoreError::HistorySnapshotBlocked)));
    assert!(!target.exists());
    db.close().await;
    Ok(())
}
