use ai_domain::{ConversationId, OwnerId};
use ai_persistence::{CasInventory, Instance, StoreError};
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
async fn preflight_counts_tombstones_and_never_authorizes() -> TestResult {
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    assert!(matches!(
        Instance::backup_preflight(dir.path()).await,
        Err(StoreError::Busy)
    ));
    db.bind_local_owner(42, &OwnerId::parse("alice")?).await?;
    let chat = ConversationId::parse("chat")?;
    db.create_conversation(42, &chat, 100).await?;
    db.delete_conversation(42, &chat, 101).await?;
    db.close().await;
    let report = Instance::backup_preflight(dir.path()).await?;
    assert_eq!(report.sqlite_schema, 44);
    assert!(report.sqlite_allocated_bytes > 0);
    assert_eq!(report.cas, CasInventory::Unknown);
    assert!(report.fixture_blocked);
    assert!(!report.backup_authorized());
    assert_eq!(
        report
            .tables
            .iter()
            .find(|t| t.table == "conversation")
            .map(|t| t.rows),
        Some(1)
    );
    assert_eq!(
        report
            .tables
            .iter()
            .find(|t| t.table == "conversation_message")
            .map(|t| t.rows),
        Some(0)
    );
    Ok(())
}

#[tokio::test]
async fn schema_extension_is_not_silently_copied() -> TestResult {
    for ddl in [
        "CREATE TABLE extra(secret TEXT)",
        "ALTER TABLE setting ADD COLUMN extra TEXT",
        "CREATE VIEW extra AS SELECT 1",
    ] {
        let dir = private_dir()?;
        let dest = private_dir()?;
        Instance::initialize(dir.path()).await?.close().await;
        let options = SqliteConnectOptions::new().filename(dir.path().join("state.sqlite3"));
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await?;
        sqlx::query(ddl).execute(&pool).await?;
        pool.close().await;
        assert!(matches!(
            Instance::backup_preflight(dir.path()).await,
            Err(StoreError::BackupInventoryUnavailable)
        ));
        let db = Instance::open(dir.path()).await?;
        let target = dest.path().join("snapshot.sqlite3");
        assert!(matches!(
            db.backup(&target).await,
            Err(StoreError::BackupInventoryUnavailable)
        ));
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
    assert!(!report.fixture_blocked);
    assert_eq!(report.cas, CasInventory::Unknown);
    assert!(!report.backup_authorized());
    Ok(())
}

#[tokio::test]
async fn logical_cas_rows_block_fixture_backup_and_restore_audit() -> TestResult {
    let dir = private_dir()?;
    let dest = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    db.bind_local_owner(42, &OwnerId::parse("alice")?).await?;
    db.close().await;
    let options = SqliteConnectOptions::new().filename(dir.path().join("state.sqlite3"));
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?;
    sqlx::query("INSERT INTO cas_blob(hash,bytes,committed_ms) VALUES(?,1,1)")
        .bind(vec![1_u8; 32])
        .execute(&pool)
        .await?;
    pool.close().await;
    let report = Instance::backup_preflight(dir.path()).await?;
    assert!(report.fixture_blocked);
    assert_eq!(report.cas, CasInventory::Unknown);
    assert_eq!(
        report
            .tables
            .iter()
            .find(|t| t.table == "cas_blob")
            .map(|t| t.rows),
        Some(1)
    );
    let mut db = Instance::open(dir.path()).await?;
    let target = dest.path().join("snapshot.sqlite3");
    assert!(matches!(
        db.backup(&target).await,
        Err(StoreError::HistorySnapshotBlocked)
    ));
    assert!(!target.exists());
    let mut candidate = Instance::initialize(dest.path()).await?;
    candidate
        .bind_local_owner(42, &OwnerId::parse("alice")?)
        .await?;
    assert!(matches!(
        db.audit_restore_candidate(&mut candidate).await,
        Err(StoreError::RestoreAuditUnavailable)
    ));
    Ok(())
}

#[tokio::test]
async fn canonical_policy_without_cas_still_blocks_fixture_backup_and_audit() -> TestResult {
    let dir = private_dir()?;
    let dest = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    db.bind_local_owner(42, &OwnerId::parse("alice")?).await?;
    db.close().await;
    let options = SqliteConnectOptions::new()
        .filename(dir.path().join("state.sqlite3"))
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?;
    sqlx::query("INSERT INTO tool_policy_revision(owner_id,scope_kind,scope_id,revision_no,policy_hash,created_ms) VALUES('alice',0,'global',1,?,1)")
        .bind(vec![1_u8; 32]).execute(&pool).await?;
    pool.close().await;
    let report = Instance::backup_preflight(dir.path()).await?;
    assert!(report.fixture_blocked);
    assert_eq!(
        report
            .tables
            .iter()
            .find(|t| t.table == "tool_policy_revision")
            .map(|t| t.rows),
        Some(1)
    );
    let mut db = Instance::open(dir.path()).await?;
    let target = dest.path().join("snapshot.sqlite3");
    assert!(matches!(
        db.backup(&target).await,
        Err(StoreError::HistorySnapshotBlocked)
    ));
    assert!(!target.exists());
    let mut candidate = Instance::initialize(dest.path()).await?;
    candidate
        .bind_local_owner(42, &OwnerId::parse("alice")?)
        .await?;
    assert!(matches!(
        db.audit_restore_candidate(&mut candidate).await,
        Err(StoreError::RestoreAuditUnavailable)
    ));
    Ok(())
}

#[tokio::test]
async fn revoked_provider_epoch_without_cas_blocks_fixture_backup_and_restore_audit() -> TestResult
{
    let dir = private_dir()?;
    let dest = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    db.bind_local_owner(42, &OwnerId::parse("alice")?).await?;
    db.close().await;
    let options = SqliteConnectOptions::new()
        .filename(dir.path().join("state.sqlite3"))
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?;
    sqlx::query("INSERT INTO provider_account_epoch(owner_id,account_id,epoch,provider,billing_kind,credential_ref,bound_ms) VALUES('alice','account',1,'codex','subscription','opaque-ref',1)")
        .execute(&pool).await?;
    sqlx::query("UPDATE provider_account_epoch SET revoked_ms=2 WHERE owner_id='alice' AND account_id='account'").execute(&pool).await?;
    pool.close().await;
    let report = Instance::backup_preflight(dir.path()).await?;
    assert!(report.fixture_blocked);
    assert_eq!(
        report
            .tables
            .iter()
            .find(|t| t.table == "provider_account_epoch")
            .map(|t| t.rows),
        Some(1)
    );
    let mut db = Instance::open(dir.path()).await?;
    let target = dest.path().join("snapshot.sqlite3");
    assert!(matches!(
        db.backup(&target).await,
        Err(StoreError::HistorySnapshotBlocked)
    ));
    assert!(!target.exists());
    let mut candidate = Instance::initialize(dest.path()).await?;
    candidate
        .bind_local_owner(42, &OwnerId::parse("alice")?)
        .await?;
    assert!(matches!(
        db.audit_restore_candidate(&mut candidate).await,
        Err(StoreError::RestoreAuditUnavailable)
    ));
    Ok(())
}

#[tokio::test]
async fn revoked_node_identity_blocks_fixture_backup_and_restore_audit() -> TestResult {
    let dir = private_dir()?;
    let dest = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    db.bind_local_owner(42, &OwnerId::parse("alice")?).await?;
    db.close().await;
    let options = SqliteConnectOptions::new()
        .filename(dir.path().join("state.sqlite3"))
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?;
    sqlx::query("INSERT INTO node_identity_epoch(owner_id,node_id,epoch,spki_hash,review_ref,paired_ms,expires_ms) VALUES('alice','node',1,?,'review',1,10)")
        .bind(vec![1_u8; 32]).execute(&pool).await?;
    sqlx::query(
        "UPDATE node_identity_epoch SET revoked_ms=2 WHERE owner_id='alice' AND node_id='node'",
    )
    .execute(&pool)
    .await?;
    pool.close().await;
    let report = Instance::backup_preflight(dir.path()).await?;
    assert!(report.fixture_blocked);
    assert_eq!(
        report
            .tables
            .iter()
            .find(|t| t.table == "node_identity_epoch")
            .map(|t| t.rows),
        Some(1)
    );
    let mut db = Instance::open(dir.path()).await?;
    let target = dest.path().join("snapshot.sqlite3");
    assert!(matches!(
        db.backup(&target).await,
        Err(StoreError::HistorySnapshotBlocked)
    ));
    assert!(!target.exists());
    let mut candidate = Instance::initialize(dest.path()).await?;
    candidate
        .bind_local_owner(42, &OwnerId::parse("alice")?)
        .await?;
    assert!(matches!(
        db.audit_restore_candidate(&mut candidate).await,
        Err(StoreError::RestoreAuditUnavailable)
    ));
    Ok(())
}

#[tokio::test]
async fn credential_checkpoint_without_cas_blocks_fixture_backup_and_restore_audit() -> TestResult {
    let dir = private_dir()?;
    let dest = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    db.bind_local_owner(42, &OwnerId::parse("alice")?).await?;
    db.close().await;
    let options = SqliteConnectOptions::new()
        .filename(dir.path().join("state.sqlite3"))
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?;
    sqlx::query(
        "INSERT INTO credential_registry(owner_id,revision,snapshot) VALUES('alice',0,'{}')",
    )
    .execute(&pool)
    .await?;
    sqlx::query("INSERT INTO credential_authority(singleton,owner_id,revision,snapshot) VALUES(1,'alice',0,'{}')")
        .execute(&pool).await?;
    assert!(sqlx::query("INSERT OR REPLACE INTO credential_authority(singleton,owner_id,revision,snapshot) VALUES(1,'alice',0,'{}')").execute(&pool).await.is_err());
    pool.close().await;
    let report = Instance::backup_preflight(dir.path()).await?;
    assert!(report.fixture_blocked);
    assert_eq!(
        report
            .tables
            .iter()
            .find(|t| t.table == "credential_authority")
            .map(|t| t.rows),
        Some(1)
    );
    let mut db = Instance::open(dir.path()).await?;
    let target = dest.path().join("snapshot.sqlite3");
    assert!(matches!(
        db.backup(&target).await,
        Err(StoreError::HistorySnapshotBlocked)
    ));
    assert!(!target.exists());
    let mut candidate = Instance::initialize(dest.path()).await?;
    candidate
        .bind_local_owner(42, &OwnerId::parse("alice")?)
        .await?;
    assert!(matches!(
        db.audit_restore_candidate(&mut candidate).await,
        Err(StoreError::RestoreAuditUnavailable)
    ));
    Ok(())
}
