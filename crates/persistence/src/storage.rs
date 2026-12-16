use crate::{Result, StoreError};
use fs2::FileExt;
use sha2::{Digest, Sha256};
use sqlx::{
    SqliteConnection, SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous},
};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

pub(crate) const SCHEMA: i64 = 48;
pub const CURRENT_SCHEMA_VERSION: i64 = SCHEMA;
const MIGRATION_15: &str = include_str!("../migrations/0015_model_workspace_revisions.sql");
const MIGRATION_16: &str = include_str!("../migrations/0016_scheduler_metadata.sql");
const MIGRATION_17: &str = include_str!("../migrations/0017_question_broker_metadata.sql");
const MIGRATION_19: &str = include_str!("../migrations/0019_context_ledger.sql");
const MIGRATION_20: &str = include_str!("../migrations/0020_attachment_retrieval_metadata.sql");
const MIGRATION_21: &str = include_str!("../migrations/0021_extension_catalog.sql");
const MIGRATION_23: &str = include_str!("../migrations/0023_node_resource_registry.sql");
const MIGRATION_24: &str = include_str!("../migrations/0024_delegation_memory.sql");
const MIGRATION_25: &str = include_str!("../migrations/0025_workspace_sync_metadata.sql");
const MIGRATION_27: &str = include_str!("../migrations/0027_model_weight_binding.sql");
const MIGRATION_28: &str = include_str!("../migrations/0028_retrieval_workspace_binding.sql");
const MIGRATION_29: &str = include_str!("../migrations/0029_context_attachment_binding.sql");
const MIGRATION_30: &str = include_str!("../migrations/0030_context_compaction_policy.sql");
const MIGRATION_31: &str = include_str!("../migrations/0031_connector_schema_binding.sql");
const MIGRATION_33: &str = include_str!("../migrations/0033_delegated_placement.sql");
const MIGRATION_34: &str = include_str!("../migrations/0034_delegated_inputs_context.sql");
const MIGRATION_35: &str = include_str!("../migrations/0035_delegation_workflow.sql");
const MIGRATION_36: &str = include_str!("../migrations/0036_workspace_manifest.sql");
const MIGRATION_37: &str = include_str!("../migrations/0037_test_managed_lifecycle.sql");
const MIGRATION_39: &str = include_str!("../migrations/0039_node_workspace_authority.sql");
const MIGRATION_40: &str = include_str!("../migrations/0040_credential_broker.sql");
const MIGRATION_41: &str = include_str!("../migrations/0041_cas_quota_retention.sql");
const MIGRATION_42: &str = include_str!("../migrations/0042_project_display_name.sql");
const MIGRATION_43: &str = include_str!("../migrations/0043_conversation_title.sql");
const MIGRATION_45: &str = include_str!("../migrations/0045_provider_compaction_receipt.sql");
const MIGRATION_46: &str = include_str!("../migrations/0046_provider_turn_capability.sql");
const MIGRATION_47: &str = include_str!("../migrations/0047_windows_local_owner.sql");
const MIGRATION_48: &str = include_str!("../migrations/0048_provider_selection.sql");
const MIGRATION_44: &str = include_str!("../migrations/0044_credential_journal.sql");
const MIGRATION_38: &str = include_str!("../migrations/0038_workspace_receive.sql");
const MIGRATION_32: &str = include_str!("../migrations/0032_connector_call_binding.sql");
const MIGRATION_26: &str = include_str!("../migrations/0026_test_job_metadata.sql");
const MIGRATION_22: &str = include_str!("../migrations/0022_provider_account_metadata.sql");
const MIGRATION_18: &str = include_str!("../migrations/0018_tool_authority_journal.sql");
const MIGRATION_14: &str = include_str!("../migrations/0014_scoped_cas.sql");
const MIGRATION_13: &str = include_str!("../migrations/0013_maintenance_cancel_reason.sql");
const MIGRATION_12: &str = include_str!("../migrations/0012_maintenance_windows.sql");
const MIGRATION_11: &str = include_str!("../migrations/0011_maintenance_history.sql");
const MIGRATION_10: &str = include_str!("../migrations/0010_owner_preferences.sql");
const MIGRATION_9: &str = include_str!("../migrations/0009_run_session.sql");
const MIGRATION_8: &str = include_str!("../migrations/0008_project_catalog.sql");
const MIGRATION_7: &str = include_str!("../migrations/0007_conversation_sessions.sql");
const MIGRATION_6: &str = include_str!("../migrations/0006_conversation_history.sql");
const MIGRATION_5: &str = include_str!("../migrations/0005_maintenance_jobs.sql");
const MIGRATION_4: &str = include_str!("../migrations/0004_replay_grants.sql");
const MIGRATION_3: &str = include_str!("../migrations/0003_local_owner.sql");
const MIGRATION_2: &str = include_str!("../migrations/0002_product_policy.sql");
const MIGRATION: &str = include_str!("../migrations/0001_initial.sql");
const DATABASE: &str = "state.sqlite3";

/// The local directory must be private and trusted by the operator. File locking
/// prevents cooperating processes from racing; it is NOT user authentication.
pub(super) struct Lease {
    _file: File,
}

fn reject_link(meta: &fs::Metadata) -> Result<()> {
    if meta.file_type().is_symlink() {
        return Err(StoreError::UnsafePath);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(StoreError::UnsafePath);
        }
    }
    Ok(())
}
// Use the kernel's SO_PEERCRED on a private socket pair, never USER/UID
// environment variables. These checks address other local users, not hostile
// concurrent path replacement by the same UID or authenticated app identity.
#[cfg(target_os = "linux")]
pub(super) fn local_uid() -> Result<u32> {
    let (a, _b) = tokio::net::UnixStream::pair()?;
    Ok(a.peer_cred()?.uid())
}

#[cfg(target_os = "linux")]
fn check_linux_directory(path: &Path, uid: u32) -> Result<()> {
    use std::{os::unix::fs::MetadataExt, path::Component};
    let absolute = std::path::absolute(path)?;
    if absolute
        .components()
        .any(|part| matches!(part, Component::ParentDir))
    {
        return Err(StoreError::UnsafePath);
    }
    let final_meta = fs::symlink_metadata(&absolute)?;
    if !final_meta.is_dir() || final_meta.uid() != uid || final_meta.mode() & 0o077 != 0 {
        return Err(StoreError::UnsafePath);
    }
    // Inspect the lexical ancestors as well: canonicalizing first would hide
    // symlinks. Root-owned sticky ancestors such as /tmp are allowed.
    for ancestor in absolute.ancestors() {
        let meta = fs::symlink_metadata(ancestor)?;
        let root_sticky = meta.uid() == 0 && meta.mode() & 0o1000 != 0;
        if !meta.is_dir()
            || (meta.uid() != uid && meta.uid() != 0)
            || (meta.mode() & 0o022 != 0 && !root_sticky)
        {
            return Err(StoreError::UnsafePath);
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn check_linux_regular(meta: &fs::Metadata, uid: u32) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    // A legacy read bit is tolerated only inside the already checked private
    // directory. Never accept another owner's file or a writable shared file.
    if !meta.is_file() || meta.uid() != uid || meta.nlink() != 1 || meta.mode() & 0o022 != 0 {
        return Err(StoreError::UnsafePath);
    }
    Ok(())
}

pub(super) fn private_directory(path: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(path)?;
    reject_link(&meta)?;
    if !meta.is_dir() {
        return Err(StoreError::UnsafePath);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err(StoreError::UnsafePath);
        }
    }
    #[cfg(target_os = "linux")]
    check_linux_directory(path, local_uid()?)?;
    // Windows ACL/owner verification is not implemented. See ADR-002.
    Ok(())
}
/// Set the mode before creating any database bytes in a fresh staging directory.
fn private_staging(dir: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    private_directory(dir)
}
pub(super) fn regular_if_exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            reject_link(&meta)?;
            if !meta.is_file() {
                return Err(StoreError::UnsafePath);
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if meta.nlink() != 1 {
                    return Err(StoreError::UnsafePath);
                }
            }
            #[cfg(target_os = "linux")]
            check_linux_regular(&meta, local_uid()?)?;
            Ok(true)
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err.into()),
    }
}
pub(super) fn lease(dir: &Path) -> Result<Lease> {
    lease_with_create(dir, true)
}
fn lease_with_create(dir: &Path, create: bool) -> Result<Lease> {
    private_directory(dir)?;
    let path = dir.join("instance.lock");
    if !regular_if_exists(&path)? && !create {
        return Err(StoreError::MissingDatabase);
    }
    let mut options = OpenOptions::new();
    options
        .read(true)
        .write(true)
        .create(create)
        .truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(windows)]
    if !create {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x00200000).share_mode(0x1 | 0x2);
    }
    let file = options.open(&path)?;
    #[cfg(windows)]
    if !create {
        use std::os::windows::fs::MetadataExt;
        let opened = file.metadata()?;
        if !opened.is_file() || opened.file_attributes() & 0x400 != 0 {
            return Err(StoreError::UnsafePath);
        }
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        let uid = local_uid()?;
        let opened = file.metadata()?;
        let named = fs::symlink_metadata(&path)?;
        check_linux_regular(&opened, uid)?;
        check_linux_regular(&named, uid)?;
        if (opened.dev(), opened.ino()) != (named.dev(), named.ino()) {
            return Err(StoreError::UnsafePath);
        }
    }
    match FileExt::try_lock_exclusive(&file) {
        Ok(()) => Ok(Lease { _file: file }),
        Err(err) if err.raw_os_error() == fs2::lock_contended_error().raw_os_error() => {
            Err(StoreError::Busy)
        }
        Err(err) => Err(err.into()),
    }
}
fn validate_db_files(dir: &Path) -> Result<bool> {
    for suffix in ["-wal", "-shm", "-journal"] {
        regular_if_exists(&dir.join(format!("{DATABASE}{suffix}")))?;
    }
    regular_if_exists(&dir.join(DATABASE))
}
/// A standalone snapshot must not share a basename with SQLite companion
/// files. Do not follow, delete or reuse companions (even an empty one).
fn require_no_companions(path: &Path) -> Result<()> {
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut name = path.as_os_str().to_os_string();
        name.push(suffix);
        match fs::symlink_metadata(PathBuf::from(name)) {
            Ok(_) => return Err(StoreError::UnsafePath),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

// Observational seal of a trusted standalone fixture, not a MAC or a
// guarantee against a malicious same-UID writer. Hash only the initial length;
// a growing input cannot keep the reader alive indefinitely.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct SourceStamp {
    len: u64,
    modified: SystemTime,
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
}
pub(super) fn source_stamp(meta: &fs::Metadata) -> Result<SourceStamp> {
    reject_link(meta)?;
    if !meta.is_file() {
        return Err(StoreError::UnsafePath);
    }
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    #[cfg(unix)]
    if meta.nlink() != 1 {
        return Err(StoreError::UnsafePath);
    }
    #[cfg(target_os = "linux")]
    check_linux_regular(meta, local_uid()?)?;
    Ok(SourceStamp {
        len: meta.len(),
        modified: meta.modified()?,
        #[cfg(unix)]
        identity: (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec()),
    })
}
#[derive(Debug, PartialEq, Eq)]
struct SourceSeal {
    stamp: SourceStamp,
    digest: [u8; 32],
}
fn seal_source(path: &Path) -> Result<SourceSeal> {
    require_no_companions(path)?;
    let before = source_stamp(&fs::symlink_metadata(path)?)?;
    let mut file = File::open(path)?;
    if source_stamp(&file.metadata()?)? != before {
        return Err(StoreError::SourceChanged);
    }
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut remaining = before.len;
    while remaining > 0 {
        let chunk = remaining.min(buffer.len() as u64) as usize;
        let read = file.read(&mut buffer[..chunk])?;
        if read == 0 {
            return Err(StoreError::SourceChanged);
        }
        hasher.update(&buffer[..read]);
        remaining -= read as u64;
    }
    if file.read(&mut buffer[..1])? != 0
        || source_stamp(&file.metadata()?)? != before
        || source_stamp(&fs::symlink_metadata(path)?)? != before
    {
        return Err(StoreError::SourceChanged);
    }
    require_no_companions(path)?;
    Ok(SourceSeal {
        stamp: before,
        digest: hasher.finalize().into(),
    })
}
fn verify_source(path: &Path, expected: &SourceSeal) -> Result<()> {
    if &seal_source(path)? != expected {
        return Err(StoreError::SourceChanged);
    }
    Ok(())
}

/// The file is already published at this point. Do not retry by replacing it
/// or report that the operation was rolled back if the directory sync fails.
pub(super) fn sync_published_parent(parent: &Path) -> Result<()> {
    #[cfg(target_os = "linux")]
    File::open(parent)
        .and_then(|directory| directory.sync_all())
        .map_err(StoreError::PublicationDurabilityUnknown)?;
    #[cfg(not(target_os = "linux"))]
    let _ = parent; // No directory durability guarantee on other platforms.
    Ok(())
}

const BUNDLE_RESTORE_STAGING: &str = ".bundle-restore-";
/// Reserved non-secret native registration receipts. Presence (including a
/// malformed entry) blocks synthetic fixture copies and initialization.
pub const NATIVE_REGISTRY_DIR: &str = "native-provider-registry-v1";
pub(super) fn native_registry_present(dir: &Path) -> Result<bool> {
    match fs::symlink_metadata(dir.join(NATIVE_REGISTRY_DIR)) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}
fn ensure_new_db(dir: &Path) -> Result<()> {
    if native_registry_present(dir)? {
        return Err(StoreError::HistorySnapshotBlocked);
    }
    for entry in fs::read_dir(dir)? {
        if entry?
            .file_name()
            .to_string_lossy()
            .starts_with(BUNDLE_RESTORE_STAGING)
        {
            return Err(StoreError::HistorySnapshotBlocked);
        }
    }
    if crate::physical_cas::cas_layout_present(dir)? {
        return Err(StoreError::HistorySnapshotBlocked);
    }
    if validate_db_files(dir)? {
        return Err(io::Error::from(io::ErrorKind::AlreadyExists).into());
    }
    for suffix in ["-wal", "-shm", "-journal"] {
        if regular_if_exists(&dir.join(format!("{DATABASE}{suffix}")))? {
            return Err(StoreError::Integrity);
        }
    }
    Ok(())
}
async fn connect(path: &Path, read_only: bool) -> Result<SqlitePool> {
    let mut options = SqliteConnectOptions::new()
        .filename(path)
        .read_only(read_only)
        .create_if_missing(false)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(5));
    if !read_only {
        options = options
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Full);
    }
    Ok(SqlitePoolOptions::new()
        .max_connections(1)
        .min_connections(0)
        .connect_with(options)
        .await?)
}
async fn schema_version(pool: &SqlitePool) -> Result<i64> {
    Ok(sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(pool)
        .await?)
}
async fn verify_schema_on(conn: &mut SqliteConnection) -> Result<()> {
    let version = sqlx::query_scalar::<_, i64>("PRAGMA user_version")
        .fetch_one(&mut *conn)
        .await?;
    if !matches!(version, 1..=SCHEMA) {
        return Err(StoreError::UnsupportedSchema(version));
    }
    // Verify the required tables/columns exist; this is not authentication of a backup.
    for query in [
        "SELECT kind,id,parent_kind,parent_id FROM scope LIMIT 0",
        "SELECT scope_kind,scope_id,key,value FROM setting LIMIT 0",
        "SELECT owner_id,run_id,correlation_id,created_ms,last_ms,last_seq,state FROM run LIMIT 0",
        "SELECT owner_id,run_id,seq,timestamp_ms,version_major,version_minor,origin,state FROM run_event LIMIT 0",
    ] {
        sqlx::query(query).execute(&mut *conn).await?;
    }
    if version >= 2 {
        let values: Vec<(i64, i64)> =
            sqlx::query_as("SELECT singleton,autostart_requested FROM product_preference LIMIT 2")
                .fetch_all(&mut *conn)
                .await?;
        if !matches!(values.as_slice(), [(1, 0)] | [(1, 1)]) {
            return Err(StoreError::Integrity);
        }
        sqlx::query("SELECT owner_id,run_id,client_id,last_seq FROM event_cursor LIMIT 0")
            .execute(&mut *conn)
            .await?;
    }
    if version >= 3 {
        let rows: Vec<(i64, i64, String)> =
            sqlx::query_as("SELECT singleton,linux_uid,owner_id FROM local_owner LIMIT 2")
                .fetch_all(&mut *conn)
                .await?;
        match rows.as_slice() {
            [] => {}
            [(1, uid, owner)]
                if u32::try_from(*uid).is_ok() && ai_domain::OwnerId::parse(owner).is_ok() => {}
            _ => return Err(StoreError::Integrity),
        }
    }
    if version >= 4 {
        sqlx::query("SELECT owner_id,run_id,client_id,revoked FROM replay_grant LIMIT 0")
            .execute(&mut *conn)
            .await?;
    }
    if version >= 5 {
        sqlx::query("SELECT job_id,kind,state,created_ms,updated_ms,started_ms FROM maintenance_job LIMIT 0").execute(&mut *conn).await?;
        let active: i64 =
            sqlx::query_scalar("SELECT count(*) FROM maintenance_job WHERE state='running'")
                .fetch_one(&mut *conn)
                .await?;
        if active > 1 {
            return Err(StoreError::Integrity);
        }
    }
    if version >= 6 {
        sqlx::query(
            "SELECT owner_id,conversation_id,created_ms,deleted_ms FROM conversation LIMIT 0",
        )
        .execute(&mut *conn)
        .await?;
        sqlx::query("SELECT owner_id,conversation_id,seq,message_id,role,body,created_ms FROM conversation_message LIMIT 0").execute(&mut *conn).await?;
    }
    if version >= 7 {
        sqlx::query("SELECT owner_id,session_id,conversation_id,created_ms,closed_ms FROM conversation_session LIMIT 0").execute(&mut *conn).await?;
    }
    if version >= 8 {
        for query in [
            "SELECT owner_id,workspace_id,retired FROM owner_workspace LIMIT 0",
            "SELECT owner_id,project_id,workspace_id,retired FROM owner_project LIMIT 0",
            "SELECT owner_id,conversation_id,project_id FROM conversation_project LIMIT 0",
        ] {
            sqlx::query(query).execute(&mut *conn).await?;
        }
    }
    if version >= 9 {
        sqlx::query("SELECT owner_id,run_id,session_id FROM run_session LIMIT 0")
            .execute(&mut *conn)
            .await?;
    }
    if version >= 10 {
        sqlx::query("SELECT owner_id,scope_kind,scope_id,key,value FROM owner_preference LIMIT 0")
            .execute(&mut *conn)
            .await?;
        sqlx::query("SELECT owner_id,kind,id,workspace_id,project_id,live FROM owner_preference_scope LIMIT 0").execute(&mut *conn).await?;
    }
    if version >= 11 {
        sqlx::query("SELECT job_id,seq,source,state,recorded_ms,started_ms FROM maintenance_history LIMIT 0").execute(&mut *conn).await?;
        sqlx::query("SELECT job_id FROM maintenance_history_invalid LIMIT 0")
            .execute(&mut *conn)
            .await?;
        let guards: i64 = sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE type='trigger' AND name IN ('maintenance_job_insert_guard','maintenance_job_record_insert','maintenance_job_transition_guard','maintenance_job_record_update','maintenance_job_delete_guard','maintenance_history_update_guard','maintenance_history_delete_guard')").fetch_one(&mut *conn).await?;
        if guards != 7 {
            return Err(StoreError::Integrity);
        }
    }
    if version >= 12 {
        sqlx::query("SELECT job_id,not_before_ms,expires_ms FROM maintenance_window LIMIT 0")
            .execute(&mut *conn)
            .await?;
        let guards: i64 = sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE type='trigger' AND name IN ('maintenance_window_birth','maintenance_window_no_update','maintenance_window_no_delete','maintenance_window_claim_guard')").fetch_one(&mut *conn).await?;
        if guards != 4 {
            return Err(StoreError::Integrity);
        }
    }
    if version >= 13 {
        sqlx::query("SELECT cancel_reason FROM maintenance_job LIMIT 0")
            .execute(&mut *conn)
            .await?;
        let guard: i64 = sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE type='trigger' AND name='maintenance_cancel_reason_guard'").fetch_one(&mut *conn).await?;
        if guard != 1 {
            return Err(StoreError::Integrity);
        }
    }
    if version >= 14 {
        for query in [
            "SELECT hash,bytes,committed_ms FROM cas_blob LIMIT 0",
            "SELECT owner_id,scope_kind,scope_id,namespace,object_id,blob_hash,created_ms,deleted_ms,pinned FROM cas_ref LIMIT 0",
            "SELECT owner_id,scope_kind,scope_id,namespace,object_id,lease_id,acquired_ms,expires_ms,released_ms FROM cas_lease LIMIT 0",
        ] {
            sqlx::query(query).execute(&mut *conn).await?;
        }
        let guards: i64 = sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE type='trigger' AND name IN ('cas_blob_birth','cas_blob_no_update','cas_blob_no_delete','cas_ref_birth','cas_ref_transition','cas_ref_no_delete','cas_lease_birth','cas_lease_release','cas_lease_no_delete')")
            .fetch_one(&mut *conn).await?;
        if guards != 9 {
            return Err(StoreError::Integrity);
        }
    }
    crate::backup_inventory::verify_canonical_metadata(conn, version).await?;
    Ok(())
}
pub(crate) async fn integrity_on(conn: &mut SqliteConnection) -> Result<()> {
    verify_schema_on(conn).await?;
    let version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&mut *conn)
        .await?;
    // Bound diagnostic output: only the first integrity error is needed.
    let message: String = sqlx::query_scalar("PRAGMA integrity_check(1)")
        .fetch_one(&mut *conn)
        .await?;
    if message != "ok" {
        return Err(StoreError::Integrity);
    }
    if sqlx::query("PRAGMA foreign_key_check")
        .fetch_optional(&mut *conn)
        .await?
        .is_some()
    {
        return Err(StoreError::Integrity);
    }
    let bad: i64 = sqlx::query_scalar(include_str!("../queries/journal_integrity.sql"))
        .fetch_one(&mut *conn)
        .await?;
    if bad != 0 {
        return Err(StoreError::Integrity);
    }
    if version >= 6 {
        let bad: i64 = sqlx::query_scalar(include_str!("../queries/history_integrity.sql"))
            .fetch_one(&mut *conn)
            .await?;
        if bad != 0 {
            return Err(StoreError::Integrity);
        }
    }
    if version >= 7 {
        let bad: i64 = sqlx::query_scalar(include_str!("../queries/session_integrity.sql"))
            .fetch_one(&mut *conn)
            .await?;
        if bad != 0 {
            return Err(StoreError::Integrity);
        }
    }
    if version >= 8 {
        let bad: i64 = sqlx::query_scalar(include_str!("../queries/catalog_integrity.sql"))
            .fetch_one(&mut *conn)
            .await?;
        if bad != 0 {
            return Err(StoreError::Integrity);
        }
    }
    if version >= 9 {
        let bad: i64 = sqlx::query_scalar(include_str!("../queries/run_session_integrity.sql"))
            .fetch_one(&mut *conn)
            .await?;
        if bad != 0 {
            return Err(StoreError::Integrity);
        }
    }
    if version >= 10 {
        let bad: i64 =
            sqlx::query_scalar(include_str!("../queries/owner_preference_integrity.sql"))
                .fetch_one(&mut *conn)
                .await?;
        if bad != 0 {
            return Err(StoreError::Integrity);
        }
    }
    if version >= 11 {
        let bad: i64 =
            sqlx::query_scalar(include_str!("../queries/maintenance_history_integrity.sql"))
                .fetch_one(&mut *conn)
                .await?;
        if bad != 0 {
            return Err(StoreError::Integrity);
        }
    }
    if version >= 12 {
        let bad: i64 =
            sqlx::query_scalar(include_str!("../queries/maintenance_window_integrity.sql"))
                .fetch_one(&mut *conn)
                .await?;
        if bad != 0 {
            return Err(StoreError::Integrity);
        }
    }
    if version >= 13 {
        let bad: i64 = sqlx::query_scalar(include_str!(
            "../queries/maintenance_cancel_reason_integrity.sql"
        ))
        .fetch_one(&mut *conn)
        .await?;
        if bad != 0 {
            return Err(StoreError::Integrity);
        }
    }
    if version >= 14 {
        let bad: i64 = sqlx::query_scalar(include_str!("../queries/cas_metadata_integrity.sql"))
            .fetch_one(&mut *conn)
            .await?;
        if bad != 0 {
            return Err(StoreError::Integrity);
        }
    }
    for (since, query) in [
        (
            15,
            include_str!("../queries/revision_metadata_integrity.sql"),
        ),
        (
            16,
            include_str!("../queries/scheduler_metadata_integrity.sql"),
        ),
        (
            17,
            include_str!("../queries/question_metadata_integrity.sql"),
        ),
        (18, include_str!("../queries/tool_authority_integrity.sql")),
        (19, include_str!("../queries/context_ledger_integrity.sql")),
        (
            20,
            include_str!("../queries/retrieval_metadata_integrity.sql"),
        ),
        (
            21,
            include_str!("../queries/extension_catalog_integrity.sql"),
        ),
        (
            22,
            include_str!("../queries/provider_metadata_integrity.sql"),
        ),
        (23, include_str!("../queries/node_resource_integrity.sql")),
        (
            24,
            include_str!("../queries/delegation_memory_integrity.sql"),
        ),
        (25, include_str!("../queries/workspace_sync_integrity.sql")),
        (26, include_str!("../queries/test_job_integrity.sql")),
        (
            27,
            include_str!("../queries/model_weight_binding_integrity.sql"),
        ),
        (
            28,
            include_str!("../queries/retrieval_workspace_binding_integrity.sql"),
        ),
        (
            29,
            include_str!("../queries/context_attachment_binding_integrity.sql"),
        ),
        (
            30,
            include_str!("../queries/context_compaction_policy_integrity.sql"),
        ),
        (
            31,
            include_str!("../queries/connector_schema_binding_integrity.sql"),
        ),
        (
            32,
            include_str!("../queries/connector_call_binding_integrity.sql"),
        ),
        (
            33,
            include_str!("../queries/delegated_placement_integrity.sql"),
        ),
        (
            34,
            include_str!("../queries/delegated_inputs_context_integrity.sql"),
        ),
        (
            35,
            include_str!("../queries/delegation_workflow_integrity.sql"),
        ),
        (
            36,
            include_str!("../queries/workspace_manifest_integrity.sql"),
        ),
        (
            37,
            include_str!("../queries/test_managed_lifecycle_integrity.sql"),
        ),
        (
            38,
            include_str!("../queries/workspace_receive_integrity.sql"),
        ),
        (
            39,
            include_str!("../queries/node_workspace_authority_integrity.sql"),
        ),
        (
            40,
            include_str!("../queries/credential_broker_integrity.sql"),
        ),
        (
            41,
            include_str!("../queries/cas_quota_retention_integrity.sql"),
        ),
        (
            45,
            include_str!("../queries/provider_compaction_integrity.sql"),
        ),
    ] {
        if version >= since {
            let bad: i64 = sqlx::query_scalar(query).fetch_one(&mut *conn).await?;
            if bad != 0 {
                return Err(StoreError::Integrity);
            }
        }
    }
    if version >= 43 {
        let retired_titles: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM conversation_title JOIN conversation USING(owner_id,conversation_id) WHERE deleted_ms IS NOT NULL",
        ).fetch_one(&mut *conn).await?;
        if retired_titles != 0 {
            return Err(StoreError::Integrity);
        }
    }
    if version >= 44 {
        let invalid: i64 = sqlx::query_scalar(
            "SELECT (SELECT count(*) FROM credential_registry) > 1 OR EXISTS(SELECT 1 FROM credential_authority a WHERE NOT EXISTS(SELECT 1 FROM credential_registry r WHERE r.owner_id=a.owner_id)) OR EXISTS(SELECT 1 FROM credential_registry r JOIN local_owner l ON l.owner_id<>r.owner_id)",
        ).fetch_one(&mut *conn).await?;
        if invalid != 0 {
            return Err(StoreError::Integrity);
        }
    }
    if version >= 47 {
        let invalid:i64=sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM local_windows_owner w WHERE EXISTS(SELECT 1 FROM local_owner) OR EXISTS(SELECT 1 FROM credential_registry r WHERE r.owner_id<>w.owner_id) OR EXISTS(SELECT 1 FROM credential_authority a WHERE a.owner_id<>w.owner_id) OR EXISTS(SELECT 1 FROM provider_account_epoch p WHERE p.owner_id<>w.owner_id OR p.provider<>'claude' OR p.billing_kind<>'subscription' OR p.credential_ref IS NULL OR p.credential_ref NOT GLOB 'native-*'))"
        ).fetch_one(&mut *conn).await?;
        if invalid!=0{return Err(StoreError::Integrity);}
    }
    if version >= 48 {
        let invalid:i64=sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM provider_selection_revision r WHERE NOT EXISTS(SELECT 1 FROM local_windows_owner w WHERE w.owner_id=r.owner_id) OR r.revision<>(SELECT count(*) FROM provider_selection_revision p WHERE p.owner_id=r.owner_id AND p.session_id=r.session_id AND p.revision<=r.revision) OR EXISTS(SELECT 1 FROM provider_selection_revision p WHERE p.owner_id=r.owner_id AND p.session_id=r.session_id AND p.revision<r.revision AND p.recorded_ms>r.recorded_ms))"
        ).fetch_one(&mut *conn).await?;
        if invalid!=0{return Err(StoreError::Integrity);}
    }
    Ok(())
}
async fn verify_schema(pool: &SqlitePool) -> Result<()> {
    let mut conn = pool.acquire().await?;
    verify_schema_on(&mut conn).await
}
pub(crate) async fn integrity(pool: &SqlitePool) -> Result<()> {
    let mut conn = pool.acquire().await?;
    integrity_on(&mut conn).await
}
async fn initialize_schema(pool: &SqlitePool) -> Result<()> {
    let mut tx = pool.begin().await?;
    let version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&mut *tx)
        .await?;
    if version != 0 {
        return Err(StoreError::UnsupportedSchema(version));
    }
    sqlx::raw_sql(MIGRATION).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_2).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_3).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_4).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_5).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_6).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_7).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_8).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_9).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_10).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_11).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_12).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_13).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_14).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_15).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_16).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_17).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_18).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_19).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_20).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_21).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_22).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_23).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_24).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_25).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_26).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_27).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_28).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_29).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_30).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_31).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_32).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_33).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_34).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_35).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_36).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_37).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_38).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_39).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_40).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_41).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_42).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_43).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_44).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_45).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_46).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_47).execute(&mut *tx).await?;
    sqlx::raw_sql(MIGRATION_48).execute(&mut *tx).await?;
    sqlx::query("PRAGMA user_version=48")
        .execute(&mut *tx)
        .await?;
    integrity_on(&mut tx).await?;
    tx.commit().await?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    pub schema_version: i64,
    pub wal_enabled: bool,
    pub run_count: i64,
    pub interrupted_count: i64,
}

pub struct Instance {
    // Drop the pool before releasing the process lease. Prefer explicit close().
    pub(crate) pool: SqlitePool,
    _lease: Lease,
    pub(super) directory: PathBuf,
}
/// Offline Windows owner of the existing product lock; no SQLite handle.
#[cfg(windows)]
pub struct OfflineLease { _lease: Lease }
impl Instance {
    #[cfg(windows)]
    pub fn lock_existing_offline(dir: &Path) -> Result<OfflineLease> {
        let lease = lease_with_create(dir, false)?;
        if !validate_db_files(dir)? { return Err(StoreError::MissingDatabase); }
        Ok(OfflineLease { _lease: lease })
    }
    /// Directory of the existing exclusive instance lease, not a new grant.
    pub fn instance_directory(&self) -> &Path {
        &self.directory
    }
    /// Explicitly initialize a NEW database in a pre-existing private directory.
    pub async fn initialize(dir: &Path) -> Result<Self> {
        let lease = lease(dir)?;
        ensure_new_db(dir)?;
        let path = dir.join(DATABASE);
        // Stage a complete standalone database on the same filesystem. A failed
        // migration must not publish an empty state.sqlite3 that blocks retries.
        let staging = tempfile::Builder::new().prefix(".init-").tempdir_in(dir)?;
        private_staging(staging.path())?;
        let staged = tempfile::NamedTempFile::new_in(staging.path())?.into_temp_path();
        let staged_path: &Path = staged.as_ref();
        let options = SqliteConnectOptions::new()
            .filename(staged_path)
            .create_if_missing(false)
            .foreign_keys(true)
            .journal_mode(SqliteJournalMode::Delete)
            .synchronous(SqliteSynchronous::Full);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await?;
        let result = initialize_schema(&pool).await;
        pool.close().await;
        result?;
        // DELETE mode must leave a self-contained database. Never publish if
        // a journal or other unexpected entry remains in the private staging dir.
        let entries = fs::read_dir(staging.path())?.collect::<io::Result<Vec<_>>>()?;
        if entries.len() != 1 {
            return Err(StoreError::Integrity);
        }
        OpenOptions::new()
            .read(true)
            .write(true)
            .open(staged_path)?
            .sync_all()?;
        staged
            .persist_noclobber(&path)
            .map_err(|error| error.error)?;
        sync_published_parent(dir)?;
        // If opening WAL fails after publication, the valid database remains;
        // the operator can retry open/status, not replace it with a new DB.
        let pool = connect(&path, false).await?;
        Ok(Self {
            pool,
            _lease: lease,
            directory: dir.to_owned(),
        })
    }
    /// Open an existing database; refuse unknown schema instead of migrating blindly.
    pub async fn open(dir: &Path) -> Result<Self> {
        Self::open_with_lease(dir,lease(dir)?).await
    }
    /// Existing instance only: do not recreate a removed lock during
    /// trusted product credential startup.
    #[cfg(windows)]
    pub async fn open_existing(dir:&Path)->Result<Self>{
        Self::open_with_lease(dir,lease_with_create(dir,false)?).await
    }
    async fn open_with_lease(dir:&Path,lease:Lease)->Result<Self>{
        if !validate_db_files(dir)? {
            return Err(StoreError::MissingDatabase);
        }
        // Inspect schema in read-only mode first, so an unsupported version is not
        // converted to WAL before it is rejected.
        let path = dir.join(DATABASE);
        let readonly = connect(&path, true).await?;
        let checked = async {
            verify_schema(&readonly).await?;
            let version = schema_version(&readonly).await?;
            if version != SCHEMA {
                return Err(StoreError::UnsupportedSchema(version));
            }
            Ok::<(), StoreError>(())
        }
        .await;
        readonly.close().await;
        checked?;
        let pool = connect(&path, false).await?;
        Ok(Self {
            pool,
            _lease: lease,
            directory: dir.to_owned(),
        })
    }
    /// Explicit additive upgrade of a trusted v1/v2/v3/v4/v5/v6/v7/v8/v9/v10/v11 lab database. Never migrates
    /// implicitly, never replaces an existing DB, refuses unknown versions.
    /// The caller should preserve a trusted offline copy before this operation.
    pub async fn upgrade(dir: &Path) -> Result<()> {
        let _lease = lease(dir)?;
        if !validate_db_files(dir)? {
            return Err(StoreError::MissingDatabase);
        }
        let path = dir.join(DATABASE);
        let readonly = connect(&path, true).await?;
        let checked = async {
            integrity(&readonly).await?;
            schema_version(&readonly).await
        }
        .await;
        readonly.close().await;
        let version = checked?;
        if !(1..SCHEMA).contains(&version) {
            return Err(StoreError::UnsupportedSchema(version));
        }
        let pool = connect(&path, false).await?;
        let result = async {
            let mut tx = pool.begin().await?;
            let actual: i64 = sqlx::query_scalar("PRAGMA user_version")
                .fetch_one(&mut *tx)
                .await?;
            if actual != version {
                return Err(StoreError::UnsupportedSchema(actual));
            }
            if actual == 1 {
                sqlx::raw_sql(MIGRATION_2).execute(&mut *tx).await?;
            }
            if actual < 3 {
                sqlx::raw_sql(MIGRATION_3).execute(&mut *tx).await?;
            }
            if actual < 4 {
                sqlx::raw_sql(MIGRATION_4).execute(&mut *tx).await?;
            }
            if actual < 5 {
                sqlx::raw_sql(MIGRATION_5).execute(&mut *tx).await?;
            }
            if actual < 6 {
                sqlx::raw_sql(MIGRATION_6).execute(&mut *tx).await?;
            }
            if actual < 7 {
                sqlx::raw_sql(MIGRATION_7).execute(&mut *tx).await?;
            }
            if actual < 8 {
                sqlx::raw_sql(MIGRATION_8).execute(&mut *tx).await?;
            }
            if actual < 9 {
                sqlx::raw_sql(MIGRATION_9).execute(&mut *tx).await?;
            }
            if actual < 10 {
                sqlx::raw_sql(MIGRATION_10).execute(&mut *tx).await?;
            }
            if actual < 11 {
                sqlx::raw_sql(MIGRATION_11).execute(&mut *tx).await?;
            }
            if actual < 12 {
                sqlx::raw_sql(MIGRATION_12).execute(&mut *tx).await?;
            }
            if actual < 13 {
                sqlx::raw_sql(MIGRATION_13).execute(&mut *tx).await?;
            }
            if actual < 14 {
                sqlx::raw_sql(MIGRATION_14).execute(&mut *tx).await?;
            }
            if actual < 15 {
                sqlx::raw_sql(MIGRATION_15).execute(&mut *tx).await?;
            }
            if actual < 16 {
                sqlx::raw_sql(MIGRATION_16).execute(&mut *tx).await?;
            }
            if actual < 17 {
                sqlx::raw_sql(MIGRATION_17).execute(&mut *tx).await?;
            }
            if actual < 18 {
                sqlx::raw_sql(MIGRATION_18).execute(&mut *tx).await?;
            }
            if actual < 19 {
                sqlx::raw_sql(MIGRATION_19).execute(&mut *tx).await?;
            }
            if actual < 20 {
                sqlx::raw_sql(MIGRATION_20).execute(&mut *tx).await?;
            }
            if actual < 21 {
                sqlx::raw_sql(MIGRATION_21).execute(&mut *tx).await?;
            }
            if actual < 22 {
                sqlx::raw_sql(MIGRATION_22).execute(&mut *tx).await?;
            }
            if actual < 23 {
                sqlx::raw_sql(MIGRATION_23).execute(&mut *tx).await?;
            }
            if actual < 24 {
                sqlx::raw_sql(MIGRATION_24).execute(&mut *tx).await?;
            }
            if actual < 25 {
                sqlx::raw_sql(MIGRATION_25).execute(&mut *tx).await?;
            }
            if actual < 26 {
                sqlx::raw_sql(MIGRATION_26).execute(&mut *tx).await?;
            }
            if actual < 27 {
                sqlx::raw_sql(MIGRATION_27).execute(&mut *tx).await?;
            }
            if actual < 28 {
                sqlx::raw_sql(MIGRATION_28).execute(&mut *tx).await?;
            }
            if actual < 29 {
                sqlx::raw_sql(MIGRATION_29).execute(&mut *tx).await?;
            }
            if actual < 30 {
                sqlx::raw_sql(MIGRATION_30).execute(&mut *tx).await?;
            }
            if actual < 31 {
                sqlx::raw_sql(MIGRATION_31).execute(&mut *tx).await?;
            }
            if actual < 32 {
                sqlx::raw_sql(MIGRATION_32).execute(&mut *tx).await?;
            }
            if actual < 33 {
                sqlx::raw_sql(MIGRATION_33).execute(&mut *tx).await?;
            }
            if actual < 34 {
                sqlx::raw_sql(MIGRATION_34).execute(&mut *tx).await?;
            }
            if actual < 35 {
                sqlx::raw_sql(MIGRATION_35).execute(&mut *tx).await?;
            }
            if actual < 36 {
                sqlx::raw_sql(MIGRATION_36).execute(&mut *tx).await?;
            }
            if actual < 37 {
                sqlx::raw_sql(MIGRATION_37).execute(&mut *tx).await?;
            }
            if actual < 38 {
                sqlx::raw_sql(MIGRATION_38).execute(&mut *tx).await?;
            }
            if actual < 39 {
                sqlx::raw_sql(MIGRATION_39).execute(&mut *tx).await?;
            }
            if actual < 40 {
                sqlx::raw_sql(MIGRATION_40).execute(&mut *tx).await?;
            }
            if actual < 41 {
                sqlx::raw_sql(MIGRATION_41).execute(&mut *tx).await?;
            }
            if actual < 42 {
                sqlx::raw_sql(MIGRATION_42).execute(&mut *tx).await?;
            }
            if actual < 43 {
                sqlx::raw_sql(MIGRATION_43).execute(&mut *tx).await?;
            }
            if actual < 44 {
                sqlx::raw_sql(MIGRATION_44).execute(&mut *tx).await?;
            }
            if actual < 45 {
                sqlx::raw_sql(MIGRATION_45).execute(&mut *tx).await?;
            }
            if actual < 46 {
                sqlx::raw_sql(MIGRATION_46).execute(&mut *tx).await?;
            }
            if actual < 47 {
                sqlx::raw_sql(MIGRATION_47).execute(&mut *tx).await?;
            }
            if actual < 48 {
                sqlx::raw_sql(MIGRATION_48).execute(&mut *tx).await?;
            }
            sqlx::query("PRAGMA user_version=48")
                .execute(&mut *tx)
                .await?;
            // Run all semantic checks against the uncommitted schema on the
            // SAME connection; on failure the transaction rolls back DDL/version.
            integrity_on(&mut tx).await?;
            tx.commit().await?;
            Ok(())
        }
        .await;
        pool.close().await;
        result
    }
    pub async fn status(&self) -> Result<Status> {
        let mode: String = sqlx::query_scalar("PRAGMA journal_mode")
            .fetch_one(&self.pool)
            .await?;
        let counts: (i64, i64) = sqlx::query_as(
            "SELECT count(*), count(CASE WHEN state='interrupted' THEN 1 END) FROM run",
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(Status {
            schema_version: schema_version(&self.pool).await?,
            wal_enabled: mode.eq_ignore_ascii_case("wal"),
            run_count: counts.0,
            interrupted_count: counts.1,
        })
    }
    /// Offline diagnostic: acquire the directory lease and inspect the existing
    /// database read-only. Never repairs data or converts its journal mode.
    /// SQLite may still access WAL/SHM and the lease file may be created.
    pub async fn check(dir: &Path) -> Result<()> {
        let _lease = lease(dir)?;
        if !validate_db_files(dir)? {
            return Err(StoreError::MissingDatabase);
        }
        let pool = connect(&dir.join(DATABASE), true).await?;
        let result = integrity(&pool).await;
        pool.close().await;
        result
    }
    /// Offline, read-only SQLite inventory under the same cooperative directory
    /// lease. Does not create a snapshot or discover the separate CAS.
    pub async fn backup_preflight(dir: &Path) -> Result<crate::BackupPreflight> {
        let _lease = lease(dir)?;
        if !validate_db_files(dir)? {
            return Err(StoreError::MissingDatabase);
        }
        let pool = connect(&dir.join(DATABASE), true).await?;
        let result = async {
            let mut tx = pool.begin().await?;
            let version: i64 = sqlx::query_scalar("PRAGMA user_version")
                .fetch_one(&mut *tx)
                .await?;
            let mut report = crate::backup_inventory::inventory(&mut tx, version).await?;
            report.fixture_blocked |=
                crate::physical_cas::cas_layout_present(dir)? || native_registry_present(dir)?;
            integrity_on(&mut tx).await?;
            tx.commit().await?;
            Ok::<_, StoreError>(report)
        }
        .await;
        pool.close().await;
        result
    }
    /// UNENCRYPTED laboratory snapshot for non-sensitive fixtures only. Not the A4 backup service.
    /// Standalone consistent SQLite snapshot, not a copy of the live main file.
    /// Read metadata and verify candidate blobs in one transaction under a
    /// cooperative offline lease. No output file, payload export or authority.
    pub async fn backup_content_preflight(
        dir: &Path,
        uid: u32,
        limits: crate::CasAuditLimits,
    ) -> Result<crate::BackupContentPreflight> {
        let _lease = lease(dir)?;
        if !validate_db_files(dir)? {
            return Err(StoreError::MissingDatabase);
        }
        let pool = connect(&dir.join(DATABASE), true).await?;
        let result = async {
            let mut tx = pool.begin().await?;
            let version: i64 = sqlx::query_scalar("PRAGMA user_version")
                .fetch_one(&mut *tx)
                .await?;
            if version != SCHEMA {
                return Err(StoreError::UnsupportedSchema(version));
            }
            let mut sqlite = crate::backup_inventory::inventory(&mut tx, version).await?;
            if crate::physical_cas::cas_layout_present(dir)? || native_registry_present(dir)? {
                sqlite.fixture_blocked = true;
            }
            integrity_on(&mut tx).await?;
            let set = crate::backup_content::candidates(&mut tx, uid, limits).await?;
            let (verified_blobs, missing_blobs, corrupt_blobs) =
                crate::physical_cas::verify_backup_candidates(dir, &set.blobs)?;
            tx.commit().await?;
            Ok(crate::BackupContentPreflight {
                sqlite,
                candidate_refs: set.candidates,
                excluded_refs: set.excluded,
                unique_blobs: set.blobs.len(),
                expected_bytes: set.bytes,
                verified_blobs,
                missing_blobs,
                corrupt_blobs,
            })
        }
        .await;
        pool.close().await;
        result
    }
    pub async fn backup(&self, destination: &Path) -> Result<()> {
        self.export_fixture_snapshot(destination).await.map(|_| ())
    }
    /// Export a validated, standalone synthetic fixture and exact receipt.
    pub async fn export_fixture_snapshot(
        &self,
        destination: &Path,
    ) -> Result<FixtureSnapshotReceipt> {
        let parent = destination.parent().ok_or(StoreError::UnsafePath)?;
        if fs::canonicalize(parent)? == fs::canonicalize(&self.directory)? {
            return Err(StoreError::UnsafePath);
        }
        let _destination_lease = lease(parent)?;
        if crate::physical_cas::cas_layout_present(&self.directory)?
            || crate::physical_cas::cas_layout_present(parent)?
            || native_registry_present(&self.directory)?
            || native_registry_present(parent)?
        {
            return Err(StoreError::HistorySnapshotBlocked);
        }
        let prepared = prepare_snapshot(&self.pool, destination, false).await?;
        let receipt =
            receipt_from_seal(prepared.schema, &seal_source(prepared.temporary.as_ref())?);
        prepared.publish(destination)?;
        Ok(receipt)
    }
    pub async fn close(self) {
        self.pool.close().await;
    }
}

/// Keep the fixture guard and schema inventory together; do not snapshot
/// unknown schema extensions that may contain arbitrary user content.
async fn fixture_snapshot_guard(pool: &SqlitePool) -> Result<()> {
    let mut tx = pool.begin().await?;
    let version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&mut *tx)
        .await?;
    crate::backup_inventory::verify_inventory(&mut tx, version).await?;
    for (since, query) in [
        (6, include_str!("../queries/history_snapshot_blocked.sql")),
        (8, include_str!("../queries/catalog_snapshot_blocked.sql")),
        (
            10,
            include_str!("../queries/owner_preference_snapshot_blocked.sql"),
        ),
        (12, "SELECT EXISTS(SELECT 1 FROM maintenance_window)"),
    ] {
        if version >= since {
            let blocked: i64 = sqlx::query_scalar(query).fetch_one(&mut *tx).await?;
            if blocked != 0 {
                return Err(StoreError::HistorySnapshotBlocked);
            }
        }
    }
    if crate::backup_inventory::canonical_metadata_present(&mut tx, version).await? {
        return Err(StoreError::HistorySnapshotBlocked);
    }
    tx.commit().await?;
    Ok(())
}

/// An integrity comparison for trusted local test fixtures. Not authentication,
/// encryption, permission to copy user data, or proof of provenance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FixtureSnapshotReceipt {
    pub schema: i64,
    pub bytes: u64,
    pub sha256: [u8; 32],
}

fn receipt_from_seal(schema: i64, seal: &SourceSeal) -> FixtureSnapshotReceipt {
    FixtureSnapshotReceipt {
        schema,
        bytes: seal.stamp.len,
        sha256: seal.digest,
    }
}

fn trusted_fixture_source_lease(source: &Path) -> Result<Lease> {
    let parent = source.parent().ok_or(StoreError::UnsafePath)?;
    let source_lease = lease(parent)?;
    if crate::physical_cas::cas_layout_present(parent)? || native_registry_present(parent)? {
        return Err(StoreError::HistorySnapshotBlocked);
    }
    if !regular_if_exists(source)? {
        return Err(StoreError::MissingDatabase);
    }
    Ok(source_lease)
}

/// Review a trusted standalone fixture under its directory lease, without
/// altering its SQLite content or creating a restore destination.
pub async fn review_fixture_snapshot(source: &Path) -> Result<FixtureSnapshotReceipt> {
    let _source_lease = trusted_fixture_source_lease(source)?;
    review_fixture_snapshot_leased(source).await
}

async fn review_fixture_snapshot_leased(source: &Path) -> Result<FixtureSnapshotReceipt> {
    let seal = seal_source(source)?;
    let pool = connect(source, true).await?;
    let result = async {
        fixture_snapshot_guard(&pool).await?;
        integrity(&pool).await?;
        schema_version(&pool).await
    }
    .await;
    pool.close().await;
    let schema = result?;
    verify_source(source, &seal)?;
    Ok(receipt_from_seal(schema, &seal))
}

fn read_standalone_lab_file(source: &Path, max: usize) -> Result<zeroize::Zeroizing<Vec<u8>>> {
    require_no_companions(source)?;
    let before = source_stamp(&fs::symlink_metadata(source)?)?;
    let len = usize::try_from(before.len)
        .ok()
        .filter(|n| *n <= max)
        .ok_or(StoreError::BackupEnvelope(
            crate::BackupEnvelopeError::Limit,
        ))?;
    let mut file = File::open(source)?;
    if source_stamp(&file.metadata()?)? != before {
        return Err(StoreError::SourceChanged);
    }
    let mut bytes = zeroize::Zeroizing::new(vec![0; len]);
    file.read_exact(&mut bytes[..])?;
    if file.read(&mut [0])? != 0
        || source_stamp(&file.metadata()?)? != before
        || source_stamp(&fs::symlink_metadata(source)?)? != before
    {
        return Err(StoreError::SourceChanged);
    }
    require_no_companions(source)?;
    Ok(bytes)
}

/// Encrypt an already existing, reviewed non-sensitive fixture. No plaintext
/// file is created by this operation. Real instance storage stays blocked.
pub async fn seal_reviewed_fixture_file(
    source: &Path,
    destination: &Path,
    expected: FixtureSnapshotReceipt,
    key: &crate::BackupLabKey,
) -> Result<()> {
    seal_reviewed_fixture_using(source, destination, expected, |bytes| {
        crate::seal_lab_backup(key, bytes, &[]).map_err(StoreError::BackupEnvelope)
    })
    .await
}

/// As for the explicit-key fixture writer, but use the vault's active
/// generation and store its authenticated selector in the envelope.
pub async fn seal_versioned_fixture_file(
    source: &Path,
    destination: &Path,
    expected: FixtureSnapshotReceipt,
    vault: &dyn crate::LabBackupVault,
) -> Result<()> {
    seal_reviewed_fixture_using(source, destination, expected, |bytes| {
        crate::seal_versioned_lab_backup(vault, bytes, &[])
    })
    .await
}

async fn seal_reviewed_fixture_using(
    source: &Path,
    destination: &Path,
    expected: FixtureSnapshotReceipt,
    seal: impl FnOnce(&[u8]) -> Result<Vec<u8>>,
) -> Result<()> {
    let _source_lease = trusted_fixture_source_lease(source)?;
    let source_dir = source.parent().ok_or(StoreError::UnsafePath)?;
    let destination_dir = destination.parent().ok_or(StoreError::UnsafePath)?;
    if fs::canonicalize(source_dir)? == fs::canonicalize(destination_dir)? {
        return Err(StoreError::UnsafePath);
    }
    let _destination_lease = lease(destination_dir)?;
    if crate::physical_cas::cas_layout_present(destination_dir)?
        || native_registry_present(destination_dir)?
    {
        return Err(StoreError::HistorySnapshotBlocked);
    }
    if regular_if_exists(destination)? {
        return Err(io::Error::from(io::ErrorKind::AlreadyExists).into());
    }
    require_no_companions(destination)?;
    // Bound the file before the SQLite review and compare exactly what will
    // be encrypted to the same receipt, not a separately opened copy.
    let bytes = read_standalone_lab_file(source, crate::MAX_LAB_BACKUP_BYTES)?;
    let actual_digest: [u8; 32] = Sha256::digest(&bytes[..]).into();
    if actual_digest != expected.sha256
        || bytes.len() as u64 != expected.bytes
        || review_fixture_snapshot_leased(source).await? != expected
    {
        return Err(StoreError::SnapshotReceiptMismatch);
    }
    let sealed = seal(&bytes)?;
    publish_encrypted_fixture(destination, destination_dir, &sealed)
}

fn publish_encrypted_fixture(
    destination: &Path,
    destination_dir: &Path,
    sealed: &[u8],
) -> Result<()> {
    use std::io::Write;
    let mut pending = tempfile::NamedTempFile::new_in(destination_dir)?;
    pending.write_all(sealed)?;
    pending.as_file().sync_all()?;
    require_no_companions(destination)?;
    pending
        .persist_noclobber(destination)
        .map_err(|error| error.error)?;
    sync_published_parent(destination_dir)
}

/// Summary of the assembled fixture, not evidence of restoration authority.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LabBundleReceipt {
    pub sqlite: FixtureSnapshotReceipt,
    pub blobs: usize,
    pub blob_bytes: u64,
}

// A matching inventory of names and columns is not proof that the schema
// has the original constraints or trigger/view definitions. Compare the
// SQL itself with a fresh in-memory application of our ordered registry.
async fn verify_fixture_bundle_schema(conn: &mut SqliteConnection) -> Result<()> {
    type SchemaEntry = (String, String, String, Option<String>);
    const SCHEMA_SQL: &str =
        "SELECT type,name,tbl_name,sql FROM sqlite_schema ORDER BY type,name LIMIT ?";
    let reference = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .in_memory(true)
                .foreign_keys(true),
        )
        .await?;
    let expected = async {
        initialize_schema(&reference).await?;
        let entries = sqlx::query_as::<_, SchemaEntry>(SCHEMA_SQL)
            .bind(4097_i64)
            .fetch_all(&reference)
            .await?;
        if entries.len() > 4096 {
            return Err(StoreError::BackupInventoryUnavailable);
        }
        Ok::<_, StoreError>(entries)
    }
    .await;
    reference.close().await;
    let expected = expected?;
    let actual = sqlx::query_as::<_, SchemaEntry>(SCHEMA_SQL)
        .bind((expected.len() + 1) as i64)
        .fetch_all(conn)
        .await?;
    if actual != expected {
        return Err(StoreError::BackupInventoryUnavailable);
    }
    Ok(())
}

async fn inspect_fixture_bundle(
    pool: &SqlitePool,
    uid: u32,
) -> Result<crate::backup_content::CandidateSet> {
    let mut tx = pool.begin().await?;
    let version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&mut *tx)
        .await?;
    if version != SCHEMA {
        return Err(StoreError::UnsupportedSchema(version));
    }
    verify_fixture_bundle_schema(&mut tx).await?;
    let report = crate::backup_inventory::inventory(&mut tx, version).await?;
    if report.sqlite_allocated_bytes > crate::MAX_LAB_BACKUP_BYTES as u64 {
        return Err(StoreError::BackupEnvelope(
            crate::BackupEnvelopeError::Limit,
        ));
    }

    // Only the explicit synthetic fixture profile is allowed. No application
    // history, leases, provider data, attachments, settings or tombstones.
    if report.tables.iter().any(|table| {
        table.rows != 0
            && !matches!(
                table.table,
                "scope"
                    | "product_preference"
                    | "local_owner"
                    | "owner_workspace"
                    | "cas_blob"
                    | "cas_ref"
            )
    }) {
        return Err(StoreError::HistorySnapshotBlocked);
    }
    let supported: i64 = sqlx::query_scalar(
        "SELECT
           (SELECT count(*)=1 FROM scope WHERE kind=0 AND id='global')
           AND (SELECT count(*)=1 FROM scope)
           AND (SELECT count(*)=1 FROM product_preference WHERE singleton=1 AND autostart_requested=0)
           AND (SELECT count(*)=1 FROM local_owner WHERE owner_id='backup-fixture' AND linux_uid=?)
           AND (SELECT count(*)=1 FROM owner_workspace WHERE owner_id='backup-fixture' AND workspace_id='fixture-workspace' AND retired=0)
           AND (SELECT count(*)=1 FROM owner_workspace)
           AND NOT EXISTS(SELECT 1 FROM cas_ref WHERE owner_id<>'backup-fixture' OR scope_kind<>1 OR scope_id<>'fixture-workspace' OR namespace<>'artifact' OR deleted_ms IS NOT NULL OR pinned<>0)"
    ).bind(i64::from(uid)).fetch_one(&mut *tx).await?;
    if supported != 1 {
        return Err(StoreError::HistorySnapshotBlocked);
    }

    integrity_on(&mut tx).await?;
    let set = crate::backup_content::candidates(
        &mut tx,
        uid,
        crate::CasAuditLimits {
            max_entries: crate::MAX_LAB_BACKUP_BLOBS,
            max_verify_bytes: crate::MAX_LAB_BACKUP_BYTES as u64,
        },
    )
    .await?;
    let stored = report
        .tables
        .iter()
        .find(|table| table.table == "cas_blob")
        .ok_or(StoreError::Integrity)?
        .rows;
    if set.excluded > 0 || set.blobs.is_empty() || stored != set.blobs.len() as u64 {
        return Err(StoreError::HistorySnapshotBlocked);
    }
    let framing = (12 + set.blobs.len() * 36) as u64;
    if report
        .sqlite_allocated_bytes
        .checked_add(set.bytes)
        .and_then(|n| n.checked_add(framing))
        .is_none_or(|n| n > crate::MAX_LAB_BACKUP_BYTES as u64)
    {
        return Err(StoreError::BackupEnvelope(
            crate::BackupEnvelopeError::Limit,
        ));
    }
    tx.commit().await?;
    Ok(set)
}

/// Seal the standalone SQLite snapshot and exactly its verified synthetic
/// CAS objects from one cooperatively leased offline instance. Explicit test
/// profile only: never use this path for real product data.
pub async fn export_versioned_fixture_bundle(
    directory: &Path,
    destination: &Path,
    uid: u32,
    vault: &dyn crate::LabBackupVault,
) -> Result<LabBundleReceipt> {
    let _source_lease = lease(directory)?;
    if native_registry_present(directory)? {
        return Err(StoreError::HistorySnapshotBlocked);
    }
    if !validate_db_files(directory)? {
        return Err(StoreError::MissingDatabase);
    }
    let parent = destination.parent().ok_or(StoreError::UnsafePath)?;
    if destination.extension().is_none_or(|ext| ext != "sealed") {
        return Err(StoreError::UnsafePath);
    }
    let canonical_source = fs::canonicalize(directory)?;
    let canonical_parent = fs::canonicalize(parent)?;
    if canonical_parent.starts_with(&canonical_source) {
        return Err(StoreError::UnsafePath);
    }
    let _destination_lease = lease(parent)?;
    if crate::physical_cas::cas_layout_present(parent)?
        || native_registry_present(parent)?
        || validate_db_files(parent)?
    {
        return Err(StoreError::UnsafePath);
    }
    if regular_if_exists(destination)? {
        return Err(io::Error::from(io::ErrorKind::AlreadyExists).into());
    }
    require_no_companions(destination)?;

    // The test SQLite snapshot briefly exists in an owned private directory.
    // Product export will need a separate non-persistent plaintext strategy.
    let staging = tempfile::Builder::new()
        .prefix(".bundle-fixture-")
        .tempdir_in(parent)?;
    private_staging(staging.path())?;
    let temp = tempfile::NamedTempFile::new_in(staging.path())?.into_temp_path();
    let staged: &Path = temp.as_ref();
    let path_name = staged.to_str().ok_or(StoreError::UnsafePath)?;
    let source = connect(&directory.join(DATABASE), true).await?;
    let capture = async {
        let candidates = inspect_fixture_bundle(&source, uid).await?;
        sqlx::query("VACUUM INTO ?")
            .bind(path_name)
            .execute(&source)
            .await?;
        Ok::<_, StoreError>(candidates)
    }
    .await;
    source.close().await;
    let expected = capture?;

    let snapshot = connect(staged, true).await?;
    let from_snapshot = inspect_fixture_bundle(&snapshot, uid).await;
    snapshot.close().await;
    if from_snapshot? != expected {
        return Err(StoreError::SourceChanged);
    }
    let sqlite = read_standalone_lab_file(staged, crate::MAX_LAB_BACKUP_BYTES)?;
    drop(temp);
    staging.close()?;

    let blobs = crate::physical_cas::read_backup_candidates(directory, &expected.blobs)?;
    let refs: Vec<_> = blobs.iter().map(|bytes| bytes.as_slice()).collect();
    let sealed = crate::seal_versioned_lab_backup(vault, &sqlite, &refs)?;
    let archive = crate::open_versioned_lab_backup(vault, &sealed)?;
    let output = describe_bundle(&archive)?;
    if output.sqlite.sha256 != <[u8; 32]>::from(Sha256::digest(&sqlite[..]))
        || !archive
            .blobs()
            .map(|(hash, data)| (*hash, data.len() as u64))
            .eq(expected.blobs.iter().map(|blob| (blob.hash, blob.bytes)))
    {
        return Err(StoreError::Integrity);
    }
    publish_encrypted_fixture(destination, parent, &sealed)?;
    Ok(output)
}

fn describe_bundle(archive: &crate::OpenedLabBackup) -> Result<LabBundleReceipt> {
    let mut blob_bytes = 0u64;
    for (_, blob) in archive.blobs() {
        blob_bytes = blob_bytes
            .checked_add(blob.len() as u64)
            .ok_or(StoreError::Integrity)?;
    }
    Ok(LabBundleReceipt {
        sqlite: FixtureSnapshotReceipt {
            schema: i64::from(archive.schema()),
            bytes: archive.sqlite_bytes().len() as u64,
            sha256: Sha256::digest(archive.sqlite_bytes()).into(),
        },
        blobs: archive.blobs().len(),
        blob_bytes,
    })
}

/// Authenticate a fixture bundle without extracting or opening any SQLite.
/// This is a byte-level description, not a restore or a compatibility check.
pub fn review_versioned_fixture_bundle(
    source: &Path,
    vault: &dyn crate::LabBackupVault,
) -> Result<LabBundleReceipt> {
    let _source_lease = trusted_fixture_source_lease(source)?;
    let bytes = read_standalone_lab_file(source, crate::MAX_LAB_BACKUP_BYTES + 128)?;
    let archive = crate::open_versioned_lab_backup(vault, &bytes)?;
    if archive.blobs().len() == 0 {
        return Err(StoreError::BackupEnvelope(
            crate::BackupEnvelopeError::Payload,
        ));
    }
    describe_bundle(&archive)
}

/// Authenticate a sealed SQLite-only fixture and return the receipt without
/// writing or opening its plaintext as a database. Not a restore command.
pub fn review_sealed_fixture_file(
    source: &Path,
    key: &crate::BackupLabKey,
) -> Result<FixtureSnapshotReceipt> {
    review_sealed_fixture_using(source, |bytes| {
        crate::open_lab_backup(key, bytes).map_err(StoreError::BackupEnvelope)
    })
}

pub fn review_versioned_fixture_file(
    source: &Path,
    vault: &dyn crate::LabBackupVault,
) -> Result<FixtureSnapshotReceipt> {
    review_sealed_fixture_using(source, |bytes| {
        crate::open_versioned_lab_backup(vault, bytes)
    })
}

fn review_sealed_fixture_using(
    source: &Path,
    open: impl FnOnce(&[u8]) -> Result<crate::OpenedLabBackup>,
) -> Result<FixtureSnapshotReceipt> {
    let _source_lease = trusted_fixture_source_lease(source)?;
    let bytes = read_standalone_lab_file(source, crate::MAX_LAB_BACKUP_BYTES + 128)?;
    let opened = open(&bytes)?;
    if opened.blobs().len() != 0 {
        return Err(StoreError::BackupEnvelope(
            crate::BackupEnvelopeError::Payload,
        ));
    }
    Ok(FixtureSnapshotReceipt {
        schema: i64::from(opened.schema()),
        bytes: opened.sqlite_bytes().len() as u64,
        sha256: Sha256::digest(opened.sqlite_bytes()).into(),
    })
}

struct PreparedSnapshot {
    schema: i64,
    // Drop the temporary file before its owned directory on error.
    temporary: tempfile::TempPath,
    _staging: tempfile::TempDir,
}
impl PreparedSnapshot {
    fn publish(self, destination: &Path) -> Result<()> {
        let parent = destination.parent().ok_or(StoreError::UnsafePath)?;
        private_directory(parent)?;
        require_no_companions(destination)?;
        self.temporary
            .persist_noclobber(destination)
            .map_err(|error| error.error)?;
        sync_published_parent(parent)
    }
}

async fn prepare_snapshot(
    pool: &SqlitePool,
    destination: &Path,
    revoke_grants: bool,
) -> Result<PreparedSnapshot> {
    fixture_snapshot_guard(pool).await?;
    let parent = destination.parent().ok_or(StoreError::UnsafePath)?;
    private_directory(parent)?;
    if regular_if_exists(destination)? {
        return Err(io::Error::from(io::ErrorKind::AlreadyExists).into());
    }
    require_no_companions(destination)?;
    // Keep SQLite's temporary main file and any rollback/WAL companions inside
    // a dedicated directory. RAII cleanup owns only this newly created staging
    // directory, never files adjacent to the final backup name.
    let staging = tempfile::Builder::new()
        .prefix(".snapshot-")
        .tempdir_in(parent)?;
    private_staging(staging.path())?;
    let temporary = tempfile::NamedTempFile::new_in(staging.path())?.into_temp_path();
    let path: &Path = temporary.as_ref();
    let name = path.to_str().ok_or(StoreError::UnsafePath)?;
    // The target is an empty temporary file. VACUUM INTO produces a transactionally
    // consistent snapshot including committed WAL data. Do not copy DB/WAL separately.
    sqlx::query("VACUUM INTO ?")
        .bind(name)
        .execute(pool)
        .await?;
    // Restoring an old snapshot must not silently reactivate grants or pending work.
    // Modify only the unpublished temporary copy, with rollback journal mode.
    if revoke_grants {
        quarantine_fixture(path).await?;
    }
    verify_prepared_fixture(temporary, staging).await
}

async fn quarantine_fixture(path: &Path) -> Result<()> {
    let options = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(false)
        .foreign_keys(true)
        .journal_mode(SqliteJournalMode::Delete)
        .synchronous(SqliteSynchronous::Full);
    let restored = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?;
    let result = async {
        fixture_snapshot_guard(&restored).await?;
        integrity(&restored).await?;
        let version = schema_version(&restored).await?;
        let mut tx = restored.begin().await?;
        let exhausted: i64 = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM run WHERE state NOT IN ('completed','failed','cancelled','interrupted') AND last_seq=9223372036854775807)").fetch_one(&mut *tx).await?;
        if exhausted != 0 { return Err(StoreError::Integrity); }
        let inserted = sqlx::query(include_str!("../queries/restore_interrupt_events.sql")).execute(&mut *tx).await?;
        let updated = sqlx::query(include_str!("../queries/restore_interrupt_runs.sql")).execute(&mut *tx).await?;
        if inserted.rows_affected() != updated.rows_affected() { return Err(StoreError::Integrity); }
        if version >= 2 {
            sqlx::query("UPDATE product_preference SET autostart_requested=0 WHERE singleton=1").execute(&mut *tx).await?;
        }
        if version >= 4 {
            sqlx::query("UPDATE replay_grant SET revoked=1 WHERE revoked=0").execute(&mut *tx).await?;
        }
        if version >= 13 {
            sqlx::query(include_str!("../queries/restore_check_jobs_v13.sql")).execute(&mut *tx).await?;
        } else if version >= 5 {
            sqlx::query(include_str!("../queries/restore_check_jobs.sql")).execute(&mut *tx).await?;
        }
        let pending: i64 = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM run WHERE state NOT IN ('completed','failed','cancelled','interrupted'))").fetch_one(&mut *tx).await?;
        if pending != 0 { return Err(StoreError::Integrity); }
        for (minimum, query) in [
            (2, "SELECT EXISTS(SELECT 1 FROM product_preference WHERE autostart_requested<>0)"),
            (4, "SELECT EXISTS(SELECT 1 FROM replay_grant WHERE revoked<>1)"),
            (5, "SELECT EXISTS(SELECT 1 FROM maintenance_job WHERE state IN ('queued','running'))"),
        ] {
            if version >= minimum {
                let pending: i64 = sqlx::query_scalar(query).fetch_one(&mut *tx).await?;
                if pending != 0 { return Err(StoreError::Integrity); }
            }
        }
        tx.commit().await?;
        Ok::<(), StoreError>(())
    }.await;
    restored.close().await;
    result
}

async fn verify_prepared_fixture(
    temporary: tempfile::TempPath,
    staging: tempfile::TempDir,
) -> Result<PreparedSnapshot> {
    let path: &Path = temporary.as_ref();
    let check = connect(path, true).await?;
    let result = async {
        fixture_snapshot_guard(&check).await?;
        integrity(&check).await?;
        schema_version(&check).await
    }
    .await;
    check.close().await;
    let schema = result?;
    // All SQLite pools are closed before publication. A surviving companion
    // or unknown file means the copy is not proven standalone.
    require_no_companions(path)?;
    let mut entries = fs::read_dir(staging.path())?;
    if entries.next().transpose()?.is_none() || entries.next().transpose()?.is_some() {
        return Err(StoreError::Integrity);
    }
    if !regular_if_exists(path)? {
        return Err(StoreError::Integrity);
    }
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)?
        .sync_all()?;
    Ok(PreparedSnapshot {
        schema,
        temporary,
        _staging: staging,
    })
}

/// Restore only into an empty, private, leased directory; never replace a DB.
/// Source must be a trusted standalone snapshot; no untrusted import API.
pub async fn restore_new(source: &Path, dir: &Path) -> Result<()> {
    restore_fixture(source, dir, None).await
}

/// As for restore_new, with an explicit receipt and a dedicated target directory.
/// A mismatch never publishes a candidate or changes the original fixture.
pub async fn restore_reviewed_fixture(
    source: &Path,
    dir: &Path,
    expected: FixtureSnapshotReceipt,
) -> Result<()> {
    restore_fixture(source, dir, Some(expected)).await
}

/// Authenticate a previously reviewed, SQLite-only test fixture and restore it
/// to an empty isolated instance. Plaintext is staged only after authentication
/// and exact receipt comparison; it is rechecked and quarantined before publication.
pub async fn restore_sealed_fixture_file(
    source: &Path,
    dir: &Path,
    expected: FixtureSnapshotReceipt,
    key: &crate::BackupLabKey,
) -> Result<()> {
    restore_sealed_fixture_using(source, dir, expected, |bytes| {
        crate::open_lab_backup(key, bytes).map_err(StoreError::BackupEnvelope)
    })
    .await
}

pub async fn restore_versioned_fixture_file(
    source: &Path,
    dir: &Path,
    expected: FixtureSnapshotReceipt,
    vault: &dyn crate::LabBackupVault,
) -> Result<()> {
    restore_sealed_fixture_using(source, dir, expected, |bytes| {
        crate::open_versioned_lab_backup(vault, bytes)
    })
    .await
}

/// Restore a previously reviewed SQLite/CAS fixture to a private, empty
/// instance. SQLite is the activation marker: CAS is verified, installed
/// and synced first, and a cooperating reader can never open half a bundle.
pub async fn restore_versioned_fixture_bundle(
    source: &Path,
    dir: &Path,
    expected: LabBundleReceipt,
    uid: u32,
    vault: &dyn crate::LabBackupVault,
) -> Result<()> {
    use std::io::Write;

    let _target_lease = lease(dir)?;
    ensure_new_db(dir)?;
    require_isolated_bundle_target(dir, None)?;
    let parent = source.parent().ok_or(StoreError::UnsafePath)?;
    let target = fs::canonicalize(dir)?;
    let origin = fs::canonicalize(parent)?;
    if target.starts_with(&origin) || origin.starts_with(&target) {
        return Err(StoreError::UnsafePath);
    }

    let _source_lease = trusted_fixture_source_lease(source)?;
    let encrypted = read_standalone_lab_file(source, crate::MAX_LAB_BACKUP_BYTES + 128)?;
    let archive = crate::open_versioned_lab_backup(vault, &encrypted)?;
    if archive.blobs().len() == 0 {
        return Err(StoreError::BackupEnvelope(
            crate::BackupEnvelopeError::Payload,
        ));
    }
    if describe_bundle(&archive)? != expected {
        return Err(StoreError::SnapshotReceiptMismatch);
    }

    let staging = tempfile::Builder::new()
        .prefix(BUNDLE_RESTORE_STAGING)
        .tempdir_in(dir)?;
    private_staging(staging.path())?;
    let mut temporary = tempfile::NamedTempFile::new_in(staging.path())?;
    temporary.write_all(archive.sqlite_bytes())?;
    temporary.as_file().sync_all()?;
    let temporary = temporary.into_temp_path();
    let path: &Path = temporary.as_ref();
    let seal = seal_source(path)?;
    if seal.digest != expected.sqlite.sha256 || seal.stamp.len != expected.sqlite.bytes {
        return Err(StoreError::SnapshotReceiptMismatch);
    }

    // Authentication alone does not permit importing live history or
    // authority. Verify the same exact synthetic profile as at export.
    let pool = connect(path, true).await?;
    let checked = inspect_fixture_bundle(&pool, uid).await;
    pool.close().await;
    let checked = checked?;
    verify_source(path, &seal)?;
    if !archive
        .blobs()
        .map(|(digest, blob)| (*digest, blob.len() as u64))
        .eq(checked.blobs.iter().map(|blob| (blob.hash, blob.bytes)))
    {
        return Err(StoreError::CasContentMismatch);
    }
    crate::physical_cas::stage_fixture_bundle_objects(staging.path(), &archive)?;
    drop(archive);
    let unchanged = read_standalone_lab_file(source, crate::MAX_LAB_BACKUP_BYTES + 128)?;
    if unchanged[..] != encrypted[..] {
        return Err(StoreError::SourceChanged);
    }
    require_isolated_bundle_target(dir, Some(staging.path()))?;
    require_no_companions(&dir.join(DATABASE))?;

    // Once installation starts, leave an incomplete CAS in place on error.
    // New/open cannot activate it without the DB marker, nor can a retry
    // overwrite it. A post-publication sync error remains ambiguous.
    crate::physical_cas::publish_fixture_bundle_objects(staging.path(), dir)?;
    PreparedSnapshot {
        schema: expected.sqlite.schema,
        temporary,
        _staging: staging,
    }
    .publish(&dir.join(DATABASE))
}

fn require_isolated_bundle_target(dir: &Path, staging: Option<&Path>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_name() != "instance.lock" && staging.is_none_or(|path| entry.path() != path) {
            return Err(StoreError::UnsafePath);
        }
    }
    Ok(())
}

async fn restore_sealed_fixture_using(
    source: &Path,
    dir: &Path,
    expected: FixtureSnapshotReceipt,
    open: impl FnOnce(&[u8]) -> Result<crate::OpenedLabBackup>,
) -> Result<()> {
    use std::io::Write;
    let _lease = lease(dir)?;
    ensure_new_db(dir)?;
    let source_dir = source.parent().ok_or(StoreError::UnsafePath)?;
    if fs::canonicalize(source_dir)? == fs::canonicalize(dir)? {
        return Err(StoreError::UnsafePath);
    }
    for entry in fs::read_dir(dir)? {
        if entry?.file_name() != "instance.lock" {
            return Err(StoreError::UnsafePath);
        }
    }

    let _source_lease = trusted_fixture_source_lease(source)?;
    let encrypted = read_standalone_lab_file(source, crate::MAX_LAB_BACKUP_BYTES + 128)?;
    let opened = open(&encrypted)?;
    if opened.blobs().len() != 0 {
        return Err(StoreError::BackupEnvelope(
            crate::BackupEnvelopeError::Payload,
        ));
    }
    let digest: [u8; 32] = Sha256::digest(opened.sqlite_bytes()).into();
    if expected.schema != i64::from(opened.schema())
        || expected.bytes != opened.sqlite_bytes().len() as u64
        || expected.sha256 != digest
    {
        return Err(StoreError::SnapshotReceiptMismatch);
    }

    let staging = tempfile::Builder::new()
        .prefix(".sealed-restore-")
        .tempdir_in(dir)?;
    private_staging(staging.path())?;
    let mut temporary = tempfile::NamedTempFile::new_in(staging.path())?;
    temporary.write_all(opened.sqlite_bytes())?;
    temporary.as_file().sync_all()?;
    drop(opened);
    let temporary = temporary.into_temp_path();
    let path: &Path = temporary.as_ref();

    // A holder of the encryption key can encrypt arbitrary bytes. Never
    // treat valid AEAD as permission to import history, CAS or live authority.
    let actual = review_fixture_snapshot_leased(path).await?;
    if actual != expected {
        return Err(StoreError::SnapshotReceiptMismatch);
    }
    quarantine_fixture(path).await?;
    let prepared = verify_prepared_fixture(temporary, staging).await?;
    if prepared.schema != expected.schema {
        return Err(StoreError::SnapshotReceiptMismatch);
    }
    let current = read_standalone_lab_file(source, crate::MAX_LAB_BACKUP_BYTES + 128)?;
    if current[..] != encrypted[..] {
        return Err(StoreError::SourceChanged);
    }
    prepared.publish(&dir.join(DATABASE))
}

async fn restore_fixture(
    source: &Path,
    dir: &Path,
    expected: Option<FixtureSnapshotReceipt>,
) -> Result<()> {
    let _lease = lease(dir)?;
    ensure_new_db(dir)?;
    if crate::physical_cas::cas_layout_present(dir)? {
        return Err(StoreError::HistorySnapshotBlocked);
    }
    let source_parent = source.parent().ok_or(StoreError::UnsafePath)?;
    private_directory(source_parent)?;
    if fs::canonicalize(source_parent)? == fs::canonicalize(dir)? {
        return Err(StoreError::UnsafePath);
    }
    if expected.is_some() {
        for entry in fs::read_dir(dir)? {
            if entry?.file_name() != "instance.lock" {
                return Err(StoreError::UnsafePath);
            }
        }
    }
    let _source_lease = trusted_fixture_source_lease(source)?;
    let seal = seal_source(source)?;
    if expected
        .is_some_and(|receipt| receipt.bytes != seal.stamp.len || receipt.sha256 != seal.digest)
    {
        return Err(StoreError::SnapshotReceiptMismatch);
    }
    let source_pool = connect(source, true).await?;
    let destination = dir.join(DATABASE);
    let result = async {
        if let Some(expected) = expected {
            if schema_version(&source_pool).await? != expected.schema {
                return Err(StoreError::SnapshotReceiptMismatch);
            }
        }
        integrity(&source_pool).await?;
        prepare_snapshot(&source_pool, &destination, true).await
    }
    .await;
    source_pool.close().await;
    let prepared = result?;
    // Verify the source again only after SQLite has released its handles.
    // The isolated candidate remains unpublished until both checks succeed.
    verify_source(source, &seal)?;
    prepared.publish(&destination)
}

#[cfg(test)]
mod seal_tests {
    use super::*;

    #[tokio::test]
    async fn seal_detects_same_length_change_and_companion() -> Result<()> {
        let dir = tempfile::tempdir()?;
        private_staging(dir.path())?;
        let path = dir.path().join("fixture");
        fs::write(&path, b"one")?;
        let seal = seal_source(&path)?;
        verify_source(&path, &seal)?;
        fs::write(&path, b"two")?;
        assert!(matches!(
            verify_source(&path, &seal),
            Err(StoreError::SourceChanged)
        ));
        fs::write(dir.path().join("fixture-wal"), b"")?;
        assert!(matches!(seal_source(&path), Err(StoreError::UnsafePath)));
        Ok(())
    }
}

#[cfg(any(target_os = "linux",all(windows,feature="credential-windows")))]
mod offline_review;
#[cfg(any(target_os = "linux",all(windows,feature="credential-windows")))]
pub use offline_review::{
    OfflineProviderSession, OfflineRequest, OfflineSnapshot, review_existing,
};
