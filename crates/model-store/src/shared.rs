//! F03 shared CAS lab. Single trusted local root, cooperating exclusive
//! lock, SQLite references. Scope is not authentication. No runtime, automatic GC,
//! cross-owner API, network, OS sandbox or product DB.
use super::{
    Error, Result, Store, copy_hash, digest, ensure_dir, existing, private_dir, publish, regular,
    require_id, verify_file,
};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use sqlx::{
    Connection, SqliteConnection,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqliteSynchronous},
};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

mod files;
mod migration;
pub use files::{FileExportReceipt, FileImportReview, QuotaReview};
mod backup;
mod catalog;
mod download_queue;
#[cfg(feature = "remote-worker-lab")]
pub mod download_worker;
mod maintenance;
mod recovery;
mod replication;
mod snapshot;
mod staging_review;
mod transfer;
pub use backup::incremental::{
    IncrementalPlan, IncrementalReceipt, RestoreConflict, RestoreReview, RetentionEntry,
    RetentionPlan, retention_preview,
};
pub use backup::schedule::{BackupDue, BackupSchedule, backup_due};
#[cfg(feature = "encrypted-backup-lab")]
pub use backup::sealed::authority::{
    MultiAuthorityReview, MultiDeltaAuthorityReview, PeerAuthorityReview, PeerDeltaAuthorityReview,
};
#[cfg(feature = "encrypted-backup-lab")]
pub use backup::sealed::delta::{EncryptedDelta, EncryptedDeltaPlan, EncryptedDeltaReview};
#[cfg(feature = "encrypted-backup-lab")]
pub use backup::sealed::journal::managed::purge::{PurgeFile, PurgePlan, PurgeReceipt};
#[cfg(feature = "encrypted-backup-lab")]
pub use backup::sealed::journal::managed::rotation::{KeyDependencyReview, RotationReceipt};
#[cfg(feature = "encrypted-backup-lab")]
pub use backup::sealed::journal::managed::{
    BackupKeyBroker, BackupKeyPurpose, BackupManager, BackupPolicySettings, ManagedBackupMode,
    ManagedBackupPolicy, ManagedBackupReceipt, ManagedRetentionReview,
};
#[cfg(feature = "encrypted-backup-lab")]
pub use backup::sealed::journal::{
    BackupFailure, BackupJournal, BackupJournalView, BackupRun, BackupRunState,
};
#[cfg(feature = "encrypted-backup-lab")]
pub use backup::sealed::key_recovery::KeyRecoveryReceipt;
#[cfg(feature = "encrypted-backup-lab")]
pub use backup::sealed::{BackupKey, EncryptedBackup, EncryptedRestoreReview};
pub use backup::{BackupPlan, BackupReceipt};
pub use catalog::admission::{
    AdmissionPlan, CollisionKind, MergeCollision, MergePlan, ModelPage, ModelPair,
};
pub use catalog::reconciliation::{
    MetadataAction, MetadataChoice, MetadataDecision, MetadataKind, MetadataPlan, MetadataReceipt,
};
pub use catalog::routing::{LibraryEndpoint, LibrarySelection, SelectionAction, SelectionPlan};
pub use catalog::{
    CatalogActivation, CatalogRevision, CutoverPreview, SharedCatalogPage, SharedCatalogView,
};
pub use download_queue::{
    DownloadJob, DownloadReview, DownloadStatus, DownloadStatusPage, JobClaim, JobControl,
    JobOutcome, JobPage, JobState, QueueUsage,
};
pub use maintenance::{
    CandidateKind, CleanupCandidate, CleanupPlan, GRACE_MS, Reservation, ReservationUsage,
};
pub use migration::{MigrationItem, MigrationPlan, MigrationReport, MigrationVerification};
pub use recovery::{Operation, OperationKind, Phase, RecoveryPage};
pub use replication::{
    NodeBinding, NodeRegistry, ReplicaDestination, ReplicaObservation, ReplicationAction,
    ReplicationItem, ReplicationPlan, RetirementReceipt,
};
pub use snapshot::{Snapshot, SnapshotItem, SnapshotPage, SnapshotPlan};
pub use staging_review::{StagingEntry, StagingKind, StagingReview};
pub use transfer::{
    PublicationReview, RemoteTransfer, RemoteTransferPage, TransferObservation, TransferPhase,
};

const SCHEMA: &str = include_str!("../../persistence/labs/f03/shared_cas.sql");
const APP: i64 = 1380143937;
const V2: &str = include_str!("../../persistence/labs/f03/shared_cas_v2.sql");
const V3: &str = include_str!("../../persistence/labs/f03/shared_cas_v3.sql");
const V4: &str = include_str!("../../persistence/labs/f03/shared_cas_v4.sql");
const V5: &str = include_str!("../../persistence/labs/f03/shared_cas_v5.sql");
const V6: &str = include_str!("../../persistence/labs/f03/shared_cas_v6.sql");
const V7: &str = include_str!("../../persistence/labs/f03/shared_cas_v7.sql");
const V8: &str = include_str!("../../persistence/labs/f03/shared_cas_v8.sql");
const V9: &str = include_str!("../../persistence/labs/f03/shared_cas_v9.sql");
const V10: &str = include_str!("../../persistence/labs/f03/shared_cas_v10.sql");
pub const MAX_ROWS: i64 = 16384;
pub const MAX_PAGE: u32 = 64;

fn db(_: sqlx::Error) -> Error {
    Error::Database
}
fn number(n: u64) -> Result<i64> {
    i64::try_from(n).map_err(|_| Error::Limit)
}
fn unsigned(n: i64) -> Result<u64> {
    u64::try_from(n).map_err(|_| Error::Integrity)
}
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}
fn id(id: &str) -> Result<()> {
    if valid_id(id) {
        Ok(())
    } else {
        Err(Error::InvalidId)
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    pub owner: String,
    pub workspace: String,
    pub project: Option<String>,
    pub conversation: Option<String>,
}
impl Scope {
    fn key(&self) -> Result<String> {
        if !valid_id(&self.owner)
            || !valid_id(&self.workspace)
            || self.project.as_ref().is_some_and(|s| !valid_id(s))
            || self.conversation.as_ref().is_some_and(|s| !valid_id(s))
        {
            return Err(Error::Scope);
        }
        Ok(serde_json::to_string(self)?)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Namespace {
    Model,
    Attachment,
    Revision,
    Artifact,
}
impl Namespace {
    fn as_str(self) -> &'static str {
        match self {
            Self::Model => "model",
            Self::Attachment => "attachment",
            Self::Revision => "revision",
            Self::Artifact => "artifact",
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RefKey {
    pub namespace: Namespace,
    pub id: String,
}
impl RefKey {
    fn validate(&self) -> Result<()> {
        id(&self.id)
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Payload {
    pub sha256: String,
    pub bytes: u64,
}
impl Payload {
    fn validate(&self) -> Result<()> {
        require_id(&self.sha256)?;
        number(self.bytes)?;
        Ok(())
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub max_blob_bytes: u64,
    pub max_library_bytes: u64,
    pub free_margin_bytes: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Reference {
    pub key: RefKey,
    pub payload: Payload,
    pub created_ms: u64,
    pub retired_ms: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Receipt {
    pub reference: Reference,
    pub reused_blob: bool,
    pub already_registered: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Lease {
    pub key: RefKey,
    pub id: String,
    pub scope_sha256: String,
    pub acquired_ms: u64,
    pub released_ms: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Page {
    pub records: Vec<Reference>,
    pub next: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TransferPlan {
    pub key: RefKey,
    pub payload: Payload,
    pub source_created_ms: u64,
    pub scope_sha256: String,
    pub source_retained: bool,
    pub cutover_authorized: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Inventory {
    pub registered_blobs: u64,
    pub physical_blobs: u64,
    pub physical_bytes: u64,
    pub unregistered: Vec<Payload>,
    pub missing_or_wrong_size: Vec<Payload>,
    pub live_refs: u64,
    pub retired_refs: u64,
    pub active_leases: u64,
    pub staging_bytes: u64,
    pub deletion_authorized: bool,
    /// Terminal logical deletion; bytes must be absent from the active blob tree.
    pub purged_blobs: Vec<Payload>,
    /// Registered removals awaiting explicit reconciliation (not confirmed deletion).
    pub pending_retirements: Vec<Payload>,
}
pub struct SharedCas {
    conn: SqliteConnection,
    root: PathBuf,
    _lock: File,
}
fn lock(root: &Path) -> Result<(PathBuf, File)> {
    lock_with_create(root, true)
}
fn lock_with_create(root: &Path, create: bool) -> Result<(PathBuf, File)> {
    private_dir(root)?;
    let root = root.canonicalize()?;
    let p = root.join("shared-cas.lock");
    if regular(&p)?.is_none() && !create {
        return Err(Error::Missing);
    }
    let mut opts = OpenOptions::new();
    opts.read(true).write(true).create(create).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let f = opts.open(p)?;
    match FileExt::try_lock_exclusive(&f) {
        Ok(()) => Ok((root, f)),
        Err(e) if e.raw_os_error() == fs2::lock_contended_error().raw_os_error() => {
            Err(Error::Busy)
        }
        Err(e) => Err(e.into()),
    }
}
fn check_root(root: &Path, initial: bool) -> Result<()> {
    for item in fs::read_dir(root)? {
        let item = item?;
        let n = item.file_name();
        let n = n.to_str().ok_or(Error::UnsafePath)?;
        match n {
            "shared-cas.lock" => {
                existing(&item.path())?;
            }
            "index.sqlite" if !initial => {
                existing(&item.path())?;
            }
            "index.sqlite-journal" if !initial => {
                existing(&item.path())?;
            }
            "blobs" | "staging" if !initial => {
                private_dir(&item.path())?;
            }
            _ => return Err(Error::UnsafePath),
        }
    }
    Ok(())
}
async fn connect(root: &Path) -> Result<SqliteConnection> {
    let opts = SqliteConnectOptions::new()
        .filename(root.join("index.sqlite"))
        .create_if_missing(false)
        .foreign_keys(true)
        .journal_mode(SqliteJournalMode::Delete)
        .synchronous(SqliteSynchronous::Full);
    SqliteConnection::connect_with(&opts).await.map_err(db)
}
async fn schema(conn: &mut SqliteConnection, want: i64) -> Result<()> {
    let app: i64 = sqlx::query_scalar("PRAGMA application_id")
        .fetch_one(&mut *conn)
        .await
        .map_err(db)?;
    let version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&mut *conn)
        .await
        .map_err(db)?;
    let fk: i64 = sqlx::query_scalar("PRAGMA foreign_keys")
        .fetch_one(&mut *conn)
        .await
        .map_err(db)?;
    if app != APP || version != want || fk != 1 {
        return Err(Error::Schema);
    }
    let actual:Vec<(String,String)>=sqlx::query_as("SELECT type,name FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%' ORDER BY type,name LIMIT 128")
        .fetch_all(&mut *conn).await.map_err(db)?;
    let mut expected = vec![
        ("table", "cas_blob"),
        ("table", "cas_ref"),
        ("table", "cas_lease"),
        ("index", "cas_ref_blob"),
        ("trigger", "cas_blob_no_update"),
        ("trigger", "cas_blob_no_delete"),
        ("trigger", "cas_ref_no_delete"),
        ("trigger", "cas_ref_retire"),
        ("trigger", "cas_ref_insert"),
        ("trigger", "cas_lease_insert"),
        ("trigger", "cas_lease_no_delete"),
        ("trigger", "cas_lease_release"),
    ];
    if want >= 2 {
        expected.extend([
            ("table", "cas_maintenance"),
            ("table", "cas_mark"),
            ("table", "cas_reservation"),
            ("index", "cas_reservation_active_ref"),
            ("index", "cas_reservation_active_blob"),
            ("trigger", "cas_maintenance_no_delete"),
            ("trigger", "cas_maintenance_clock"),
            ("trigger", "cas_reservation_no_delete"),
            ("trigger", "cas_reservation_insert"),
            ("trigger", "cas_reservation_close"),
            ("trigger", "cas_mark_ref"),
            ("trigger", "cas_mark_blob"),
            ("trigger", "cas_mark_reservation"),
        ]);
    }
    if want >= 3 {
        expected.extend([
            ("table", "cas_recovery"),
            ("index", "cas_recovery_active_blob"),
            ("trigger", "cas_recovery_no_delete"),
            ("trigger", "cas_recovery_insert"),
            ("trigger", "cas_recovery_transition"),
            ("trigger", "cas_recovery_block_blob"),
            ("trigger", "cas_recovery_block_ref"),
            ("trigger", "cas_recovery_block_reservation"),
            ("trigger", "cas_recovery_block_lease"),
            ("trigger", "cas_recovery_invalidate_mark"),
        ]);
    }
    if want >= 4 {
        expected.push(("index", "cas_recovery_retired_tombstone"));
    }
    if want >= 5 {
        expected.extend([
            ("table", "cas_catalog"),
            ("table", "cas_catalog_member"),
            ("table", "cas_catalog_event"),
            ("trigger", "cas_catalog_insert"),
            ("trigger", "cas_catalog_no_update"),
            ("trigger", "cas_catalog_no_delete"),
            ("trigger", "cas_catalog_member_insert"),
            ("trigger", "cas_catalog_member_no_update"),
            ("trigger", "cas_catalog_member_no_delete"),
            ("trigger", "cas_catalog_protect_ref"),
            ("trigger", "cas_catalog_event_insert"),
            ("trigger", "cas_catalog_event_no_update"),
            ("trigger", "cas_catalog_event_no_delete"),
        ]);
    }
    if want >= 6 {
        expected.extend([
            ("table", "cas_catalog_admission"),
            ("trigger", "cas_catalog_admission_insert"),
            ("trigger", "cas_catalog_admission_no_update"),
            ("trigger", "cas_catalog_admission_no_delete"),
            ("trigger", "cas_catalog_event_after_admission"),
        ]);
    }
    if want >= 7 {
        expected.extend([
            ("table", "cas_catalog_reconcile"),
            ("trigger", "cas_catalog_reconcile_insert"),
            ("trigger", "cas_catalog_reconcile_no_update"),
            ("trigger", "cas_catalog_reconcile_no_delete"),
            ("table", "cas_library_selection"),
            ("trigger", "cas_library_selection_insert"),
            ("trigger", "cas_library_selection_no_update"),
            ("trigger", "cas_library_selection_no_delete"),
        ]);
    }
    if want >= 8 {
        expected.extend([
            ("table", "cas_remote_transfer"),
            ("trigger", "cas_remote_transfer_insert"),
            ("trigger", "cas_remote_transfer_no_delete"),
            ("trigger", "cas_remote_transfer_transition"),
        ]);
    }
    if want >= 9 {
        expected.extend([
            ("table", "cas_download_job"),
            ("index", "cas_download_one_running"),
            ("trigger", "cas_download_job_insert"),
            ("trigger", "cas_download_job_transition"),
            ("trigger", "cas_download_job_no_delete"),
        ]);
    }
    if want >= 10 {
        expected.extend([
            ("table", "cas_snapshot"),
            ("table", "cas_snapshot_member"),
            ("index", "cas_snapshot_member_ref"),
            ("trigger", "cas_snapshot_insert"),
            ("trigger", "cas_snapshot_transition"),
            ("trigger", "cas_snapshot_no_delete"),
            ("trigger", "cas_snapshot_member_insert"),
            ("trigger", "cas_snapshot_member_no_update"),
            ("trigger", "cas_snapshot_member_no_delete"),
            ("trigger", "cas_snapshot_protect_ref"),
        ]);
    }
    expected.sort_unstable();
    if actual
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect::<Vec<_>>()
        != expected
    {
        return Err(Error::Schema);
    }
    let bad: Option<(String, Option<i64>, String, i64)> =
        sqlx::query_as("PRAGMA foreign_key_check")
            .fetch_optional(&mut *conn)
            .await
            .map_err(db)?;
    if bad.is_some() {
        return Err(Error::Integrity);
    }
    let (b,r,l):(i64,i64,i64)=sqlx::query_as("SELECT (SELECT count(*) FROM cas_blob),(SELECT count(*) FROM cas_ref),(SELECT count(*) FROM cas_lease)")
        .fetch_one(&mut *conn).await.map_err(db)?;
    if [b, r, l].iter().any(|n| *n > MAX_ROWS) {
        return Err(Error::Limit);
    }
    let scopes: Vec<String> = sqlx::query_scalar("SELECT DISTINCT scope FROM cas_ref LIMIT 16385")
        .fetch_all(&mut *conn)
        .await
        .map_err(db)?;
    for key in scopes {
        let parsed: Scope = serde_json::from_str(&key).map_err(|_| Error::Integrity)?;
        if parsed.key().map_err(|_| Error::Integrity)? != key {
            return Err(Error::Integrity);
        }
    }
    let bad:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM cas_lease l JOIN cas_ref r ON l.scope=r.scope AND l.namespace=r.namespace AND l.ref_id=r.id WHERE l.acquired_ms<r.created_ms OR (r.retired_ms IS NOT NULL AND (l.released_ms IS NULL OR l.released_ms>r.retired_ms)))")
        .fetch_one(&mut *conn).await.map_err(db)?;
    if bad != 0 {
        return Err(Error::Integrity);
    }
    if want >= 2 {
        maintenance::check(&mut *conn).await?;
    }
    if want >= 3 {
        recovery::check(&mut *conn, want >= 4).await?;
    }
    if want >= 5 {
        catalog::check(&mut *conn, want >= 6).await?;
    }
    if want >= 7 {
        catalog::reconciliation::check(&mut *conn).await?;
        catalog::routing::check(&mut *conn).await?;
    }
    if want >= 8 {
        transfer::check(&mut *conn).await?;
    }
    if want >= 9 {
        download_queue::check(&mut *conn).await?;
    }
    if want >= 10 {
        snapshot::check(&mut *conn).await?;
    }
    Ok(())
}
fn disk_blobs(root: &Path) -> Result<BTreeMap<String, u64>> {
    let dir = root.join("blobs");
    private_dir(&dir)?;
    let mut out = BTreeMap::new();
    let mut prefixes = 0;
    for prefix in fs::read_dir(dir)? {
        prefixes += 1;
        if prefixes > 256 {
            return Err(Error::Limit);
        }
        let prefix = prefix?;
        let name = prefix
            .file_name()
            .into_string()
            .map_err(|_| Error::Integrity)?;
        if name.len() != 2
            || !name
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(Error::Integrity);
        }
        private_dir(&prefix.path())?;
        for entry in fs::read_dir(prefix.path())? {
            if out.len() >= MAX_ROWS as usize {
                return Err(Error::Limit);
            }
            let entry = entry?;
            let hash = entry
                .file_name()
                .into_string()
                .map_err(|_| Error::Integrity)?;
            require_id(&hash)?;
            if !hash.starts_with(&name) {
                return Err(Error::Integrity);
            }
            out.insert(hash, existing(&entry.path())?.len());
        }
    }
    Ok(out)
}
fn sum(mut items: impl Iterator<Item = u64>) -> Result<u64> {
    items.try_fold(0_u64, |n, v| n.checked_add(v).ok_or(Error::Limit))
}
fn staging_bytes(root: &Path) -> Result<u64> {
    let mut total = 0_u64;
    for (i, e) in fs::read_dir(root.join("staging"))?.enumerate() {
        if i >= MAX_ROWS as usize {
            return Err(Error::Limit);
        }
        total = total
            .checked_add(existing(&e?.path())?.len())
            .ok_or(Error::Limit)?;
    }
    Ok(total)
}
impl SharedCas {
    /// Initialize only an explicitly existing empty private root. No silent
    /// overwrite of a product/legacy DB or retry after failed initialization.
    pub async fn initialize(root: &Path) -> Result<Self> {
        let (root, lock) = lock(root)?;
        check_root(&root, true)?;
        ensure_dir(&root.join("blobs"))?;
        ensure_dir(&root.join("staging"))?;
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        opts.open(root.join("index.sqlite"))?.sync_all()?;
        let mut conn = connect(&root).await?;
        let mut tx = conn.begin().await.map_err(db)?;
        sqlx::raw_sql(SCHEMA).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 1).await?;
        sqlx::raw_sql(V2).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 2).await?;
        sqlx::raw_sql(V3).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 3).await?;
        sqlx::raw_sql(V4).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 4).await?;
        sqlx::raw_sql(V5).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 5).await?;
        sqlx::raw_sql(V6).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 6).await?;
        sqlx::raw_sql(V7).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 7).await?;
        sqlx::raw_sql(V8).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 8).await?;
        sqlx::raw_sql(V9).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 9).await?;
        sqlx::raw_sql(V10).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 10).await?;
        tx.commit().await.map_err(db)?;
        #[cfg(unix)]
        File::open(&root)?.sync_all()?;
        Ok(Self {
            _lock: lock,
            root,
            conn,
        })
    }
    /// Explicit non-destructive upgrade. No age or reservation inferred from v1.
    pub async fn upgrade_v1(root: &Path) -> Result<Self> {
        let (root, lock) = lock(root)?;
        check_root(&root, false)?;
        existing(&root.join("index.sqlite"))?;
        private_dir(&root.join("blobs"))?;
        private_dir(&root.join("staging"))?;
        let mut conn = connect(&root).await?;
        let mut tx = conn.begin().await.map_err(db)?;
        schema(&mut tx, 1).await?;
        sqlx::raw_sql(V2).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 2).await?;
        sqlx::raw_sql(V3).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 3).await?;
        sqlx::raw_sql(V4).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 4).await?;
        sqlx::raw_sql(V5).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 5).await?;
        sqlx::raw_sql(V6).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 6).await?;
        sqlx::raw_sql(V7).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 7).await?;
        sqlx::raw_sql(V8).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 8).await?;
        sqlx::raw_sql(V9).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 9).await?;
        sqlx::raw_sql(V10).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 10).await?;
        tx.commit().await.map_err(db)?;
        Ok(Self {
            _lock: lock,
            root,
            conn,
        })
    }
    /// Explicit v2 -> v10. No filesystem operation is inferred or executed.
    pub async fn upgrade_v2(root: &Path) -> Result<Self> {
        let (root, lock) = lock(root)?;
        check_root(&root, false)?;
        existing(&root.join("index.sqlite"))?;
        private_dir(&root.join("blobs"))?;
        private_dir(&root.join("staging"))?;
        let mut conn = connect(&root).await?;
        let mut tx = conn.begin().await.map_err(db)?;
        schema(&mut tx, 2).await?;
        sqlx::raw_sql(V3).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 3).await?;
        sqlx::raw_sql(V4).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 4).await?;
        sqlx::raw_sql(V5).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 5).await?;
        sqlx::raw_sql(V6).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 6).await?;
        sqlx::raw_sql(V7).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 7).await?;
        sqlx::raw_sql(V8).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 8).await?;
        sqlx::raw_sql(V9).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 9).await?;
        sqlx::raw_sql(V10).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 10).await?;
        tx.commit().await.map_err(db)?;
        Ok(Self {
            _lock: lock,
            root,
            conn,
        })
    }
    /// Explicit v3 -> v10. Preserve all recovery intents, history and refs;
    /// no physical removal occurs during migration.
    pub async fn upgrade_v3(root: &Path) -> Result<Self> {
        let (root, lock) = lock(root)?;
        check_root(&root, false)?;
        existing(&root.join("index.sqlite"))?;
        private_dir(&root.join("blobs"))?;
        private_dir(&root.join("staging"))?;
        let mut conn = connect(&root).await?;
        let mut tx = conn.begin().await.map_err(db)?;
        schema(&mut tx, 3).await?;
        sqlx::raw_sql(V4).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 4).await?;
        sqlx::raw_sql(V5).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 5).await?;
        sqlx::raw_sql(V6).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 6).await?;
        sqlx::raw_sql(V7).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 7).await?;
        sqlx::raw_sql(V8).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 8).await?;
        sqlx::raw_sql(V9).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 9).await?;
        sqlx::raw_sql(V10).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 10).await?;
        tx.commit().await.map_err(db)?;
        Ok(Self {
            _lock: lock,
            root,
            conn,
        })
    }
    /// Explicit v4 -> v10. No catalog inferred from a copied archive.
    pub async fn upgrade_v4(root: &Path) -> Result<Self> {
        let (root, lock) = lock(root)?;
        check_root(&root, false)?;
        existing(&root.join("index.sqlite"))?;
        private_dir(&root.join("blobs"))?;
        private_dir(&root.join("staging"))?;
        let mut conn = connect(&root).await?;
        let mut tx = conn.begin().await.map_err(db)?;
        schema(&mut tx, 4).await?;
        sqlx::raw_sql(V5).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 5).await?;
        sqlx::raw_sql(V6).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 6).await?;
        sqlx::raw_sql(V7).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 7).await?;
        sqlx::raw_sql(V8).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 8).await?;
        sqlx::raw_sql(V9).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 9).await?;
        sqlx::raw_sql(V10).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 10).await?;
        tx.commit().await.map_err(db)?;
        Ok(Self {
            _lock: lock,
            root,
            conn,
        })
    }
    /// Explicit v5 -> v6. No new members or catalogs inferred.
    pub async fn upgrade_v5(root: &Path) -> Result<Self> {
        let (root, lock) = lock(root)?;
        check_root(&root, false)?;
        existing(&root.join("index.sqlite"))?;
        private_dir(&root.join("blobs"))?;
        private_dir(&root.join("staging"))?;
        let mut conn = connect(&root).await?;
        let mut tx = conn.begin().await.map_err(db)?;
        schema(&mut tx, 5).await?;
        sqlx::raw_sql(V6).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 6).await?;
        sqlx::raw_sql(V7).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 7).await?;
        sqlx::raw_sql(V8).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 8).await?;
        sqlx::raw_sql(V9).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 9).await?;
        sqlx::raw_sql(V10).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 10).await?;
        tx.commit().await.map_err(db)?;
        Ok(Self {
            _lock: lock,
            root,
            conn,
        })
    }
    /// Explicit v6 -> v7. No metadata merge or library selection inferred.
    pub async fn upgrade_v6(root: &Path) -> Result<Self> {
        let (root, lock) = lock(root)?;
        check_root(&root, false)?;
        existing(&root.join("index.sqlite"))?;
        private_dir(&root.join("blobs"))?;
        private_dir(&root.join("staging"))?;
        let mut conn = connect(&root).await?;
        let mut tx = conn.begin().await.map_err(db)?;
        schema(&mut tx, 6).await?;
        sqlx::raw_sql(V7).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 7).await?;
        sqlx::raw_sql(V8).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 8).await?;
        sqlx::raw_sql(V9).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 9).await?;
        sqlx::raw_sql(V10).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 10).await?;
        tx.commit().await.map_err(db)?;
        Ok(Self {
            _lock: lock,
            root,
            conn,
        })
    }
    /// Explicit v7 -> v8. No transfer or authorization inferred.
    pub async fn upgrade_v7(root: &Path) -> Result<Self> {
        let (root, lock) = lock(root)?;
        check_root(&root, false)?;
        existing(&root.join("index.sqlite"))?;
        private_dir(&root.join("blobs"))?;
        private_dir(&root.join("staging"))?;
        let mut conn = connect(&root).await?;
        let mut tx = conn.begin().await.map_err(db)?;
        schema(&mut tx, 7).await?;
        sqlx::raw_sql(V8).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 8).await?;
        sqlx::raw_sql(V9).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 9).await?;
        sqlx::raw_sql(V10).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 10).await?;
        tx.commit().await.map_err(db)?;
        Ok(Self {
            _lock: lock,
            root,
            conn,
        })
    }
    /// Explicit v8 -> v9. Existing transfers are not enqueued automatically.
    pub async fn upgrade_v8(root: &Path) -> Result<Self> {
        let (root, lock) = lock(root)?;
        check_root(&root, false)?;
        existing(&root.join("index.sqlite"))?;
        private_dir(&root.join("blobs"))?;
        private_dir(&root.join("staging"))?;
        let mut conn = connect(&root).await?;
        let mut tx = conn.begin().await.map_err(db)?;
        schema(&mut tx, 8).await?;
        sqlx::raw_sql(V9).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 9).await?;
        sqlx::raw_sql(V10).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 10).await?;
        tx.commit().await.map_err(db)?;
        Ok(Self {
            _lock: lock,
            root,
            conn,
        })
    }
    /// Explicit v9 -> v10. No snapshot inferred from historical refs.
    pub async fn upgrade_v9(root: &Path) -> Result<Self> {
        let (root, lock) = lock(root)?;
        check_root(&root, false)?;
        existing(&root.join("index.sqlite"))?;
        private_dir(&root.join("blobs"))?;
        private_dir(&root.join("staging"))?;
        let mut conn = connect(&root).await?;
        let mut tx = conn.begin().await.map_err(db)?;
        schema(&mut tx, 9).await?;
        sqlx::raw_sql(V10).execute(&mut *tx).await.map_err(db)?;
        schema(&mut tx, 10).await?;
        tx.commit().await.map_err(db)?;
        Ok(Self {
            _lock: lock,
            root,
            conn,
        })
    }
    pub async fn open(root: &Path) -> Result<Self> {
        let (root, lock) = lock(root)?;
        check_root(&root, false)?;
        existing(&root.join("index.sqlite"))?;
        private_dir(&root.join("blobs"))?;
        private_dir(&root.join("staging"))?;
        let mut conn = connect(&root).await?;
        schema(&mut conn, 10).await?;
        let integrity: String = sqlx::query_scalar("PRAGMA quick_check(1)")
            .fetch_one(&mut conn)
            .await
            .map_err(db)?;
        if integrity != "ok" {
            return Err(Error::Integrity);
        }
        Ok(Self {
            _lock: lock,
            root,
            conn,
        })
    }
    pub async fn close(self) -> Result<()> {
        self.conn.close().await.map_err(db)
    }
    fn path(&self, sha: &str) -> Result<PathBuf> {
        require_id(sha)?;
        let dir = self.root.join("blobs").join(&sha[..2]);
        // Missing prefix is legitimate before first publication.
        match fs::symlink_metadata(&dir) {
            Ok(_) => private_dir(&dir)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        Ok(dir.join(sha))
    }
    async fn lookup(&mut self, scope: &Scope, key: &RefKey) -> Result<Option<Reference>> {
        let scope = scope.key()?;
        key.validate()?;
        let row:Option<(String,i64,i64,Option<i64>)>=sqlx::query_as(
            "SELECT r.sha256,b.bytes,r.created_ms,r.retired_ms FROM cas_ref r JOIN cas_blob b USING(sha256)
             WHERE r.scope=? AND r.namespace=? AND r.id=?")
            .bind(scope).bind(key.namespace.as_str()).bind(&key.id).fetch_optional(&mut self.conn).await.map_err(db)?;
        row.map(|(sha, bytes, created, retired)| {
            let payload = Payload {
                sha256: sha,
                bytes: unsigned(bytes)?,
            };
            payload.validate()?;
            Ok(Reference {
                key: key.clone(),
                payload,
                created_ms: unsigned(created)?,
                retired_ms: retired.map(unsigned).transpose()?,
            })
        })
        .transpose()
    }
    pub async fn reference(&mut self, scope: &Scope, key: &RefKey) -> Result<Reference> {
        self.lookup(scope, key).await?.ok_or(Error::Missing)
    }
    async fn live(&mut self, scope: &Scope, key: &RefKey) -> Result<Reference> {
        let r = self.reference(scope, key).await?;
        if r.retired_ms.is_some() {
            return Err(Error::Missing);
        }
        Ok(r)
    }
    /// Read only through exact live reference. Verify full bytes, rewind same
    /// handle, never expose a path/hash-only read API. Returned file must
    /// stay under trusted Store lifetime and caller must not race external
    /// writes; this is not a physical runtime lease.
    pub async fn read_verified(&mut self, scope: &Scope, key: &RefKey) -> Result<Verified<'_>> {
        let r = self.live(scope, key).await?;
        self.require_recovery_idle(&r.payload.sha256).await?;
        let path = self.path(&r.payload.sha256)?;
        if existing(&path)?.len() != r.payload.bytes {
            return Err(Error::Integrity);
        }
        let mut file = File::open(path)?;
        let (n, hash) = copy_hash(&mut file, io::sink(), r.payload.bytes, |_| true)?;
        if n != r.payload.bytes || hash != r.payload.sha256 {
            return Err(Error::Integrity);
        }
        file.seek(SeekFrom::Start(0))?;
        Ok(Verified { file, _store: self })
    }
    /// Even dedup requires proof of bytes supplied by caller: no grant by
    /// hash alone. Publish verified file first, then atomic blob/ref insert.
    /// Crash after publish leaves an unregistered file, never a dangling ref.
    pub async fn put(
        &mut self,
        scope: &Scope,
        key: &RefKey,
        payload: &Payload,
        created_ms: u64,
        limits: Limits,
        source: impl Read,
        progress: impl FnMut(u64) -> bool,
    ) -> Result<Receipt> {
        self.put_inner(
            scope, key, payload, created_ms, limits, None, None, source, progress,
        )
        .await
    }
    async fn put_inner(
        &mut self,
        scope: &Scope,
        key: &RefKey,
        payload: &Payload,
        created_ms: u64,
        limits: Limits,
        reservation: Option<&Reservation>,
        transfer_credit: Option<&str>,
        source: impl Read,
        progress: impl FnMut(u64) -> bool,
    ) -> Result<Receipt> {
        let scope_key = scope.key()?;
        key.validate()?;
        payload.validate()?;
        let created = number(created_ms)?;
        self.require_recovery_idle(&payload.sha256).await?;
        let active = self.active_reservation(scope, key).await?;
        if active.as_ref() != reservation {
            return Err(Error::Busy);
        }
        if let Some(res) = reservation {
            if &res.payload != payload || created_ms < res.created_ms {
                return Err(Error::Stale);
            }
        }
        let reserved = self
            .reservation_usage()
            .await?
            .bytes
            .checked_sub(reservation.map_or(0, |r| r.payload.bytes))
            .ok_or(Error::Integrity)?
            .checked_add(
                self.queue_future_except(transfer_credit.map(|id| (scope, id)))
                    .await?,
            )
            .ok_or(Error::Limit)?;
        if limits.max_blob_bytes == 0
            || limits.max_library_bytes == 0
            || payload.bytes > limits.max_blob_bytes
        {
            return Err(Error::Quota);
        }
        let prior = self.lookup(scope, key).await?;
        if let Some(r) = &prior {
            if r.retired_ms.is_some() || r.payload != *payload || r.created_ms != created_ms {
                return Err(Error::Stale);
            }
        }
        let path = self.path(&payload.sha256)?;
        let reused = regular(&path)?.is_some();
        let physical = disk_blobs(&self.root)?;
        let physical_bytes = sum(physical.values().copied())?;
        let staging = staging_bytes(&self.root)?;
        // Conservative peak logical bytes: one full staging copy even on dedup.
        if physical_bytes
            .checked_add(staging)
            .and_then(|n| n.checked_add(reserved))
            .and_then(|n| n.checked_add(payload.bytes))
            .ok_or(Error::Limit)?
            > limits.max_library_bytes
            || fs2::available_space(&self.root)?
                < payload
                    .bytes
                    .checked_add(reserved)
                    .and_then(|n| n.checked_add(limits.free_margin_bytes))
                    .ok_or(Error::Limit)?
        {
            return Err(Error::Quota);
        }
        let mut temp = NamedTempFile::new_in(self.root.join("staging"))?;
        let (n, hash) = copy_hash(source, temp.as_file_mut(), payload.bytes, progress)?;
        if n != payload.bytes || hash != payload.sha256 {
            return Err(Error::Integrity);
        }
        if reused {
            verify_file(&path, payload.bytes, &payload.sha256)?;
        }
        if let Some(r) = prior {
            if !reused {
                return Err(Error::Integrity);
            }
            return Ok(Receipt {
                reference: r,
                reused_blob: true,
                already_registered: true,
            });
        }
        // Refuse to silently heal a registered missing blob; require recovery.
        let registered: Option<i64> =
            sqlx::query_scalar("SELECT bytes FROM cas_blob WHERE sha256=?")
                .bind(&payload.sha256)
                .fetch_optional(&mut self.conn)
                .await
                .map_err(db)?;
        if registered.is_some_and(|n| unsigned(n).ok() != Some(payload.bytes))
            || (registered.is_some() && !reused)
        {
            return Err(Error::Integrity);
        }
        let refs: i64 = sqlx::query_scalar("SELECT count(*) FROM cas_ref")
            .fetch_one(&mut self.conn)
            .await
            .map_err(db)?;
        let blobs: i64 = sqlx::query_scalar("SELECT count(*) FROM cas_blob")
            .fetch_one(&mut self.conn)
            .await
            .map_err(db)?;
        if refs >= MAX_ROWS
            || (registered.is_none() && blobs >= MAX_ROWS)
            || (!reused && physical.len() >= MAX_ROWS as usize)
        {
            return Err(Error::Limit);
        }
        if !reused {
            ensure_dir(path.parent().ok_or(Error::UnsafePath)?)?;
            #[cfg(unix)]
            File::open(self.root.join("blobs"))?.sync_all()?;
            publish(temp, &path)?;
        }
        let mut tx = self.conn.begin().await.map_err(db)?;
        sqlx::query("INSERT INTO cas_blob VALUES(?,?,?) ON CONFLICT(sha256) DO NOTHING")
            .bind(&payload.sha256)
            .bind(number(payload.bytes)?)
            .bind(created)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        sqlx::query("INSERT INTO cas_ref VALUES(?,?,?,?,?,NULL)")
            .bind(scope_key)
            .bind(key.namespace.as_str())
            .bind(&key.id)
            .bind(&payload.sha256)
            .bind(created)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        if let Some(res) = reservation {
            let result=sqlx::query("UPDATE cas_reservation SET closed_ms=?,outcome='consumed' WHERE scope=? AND id=? AND closed_ms IS NULL")
                .bind(created).bind(scope.key()?).bind(&res.id).execute(&mut *tx).await.map_err(db)?;
            if result.rows_affected() != 1 {
                return Err(Error::Stale);
            }
        }
        tx.commit().await.map_err(db)?;
        Ok(Receipt {
            reference: Reference {
                key: key.clone(),
                payload: payload.clone(),
                created_ms,
                retired_ms: None,
            },
            reused_blob: reused,
            already_registered: false,
        })
    }
    /// Logical lease. No TTL-driven release; physical release is host assertion.
    pub async fn acquire(
        &mut self,
        scope: &Scope,
        key: &RefKey,
        lease_id: &str,
        now_ms: u64,
    ) -> Result<Lease> {
        id(lease_id)?;
        let r = self.live(scope, key).await?;
        self.require_recovery_idle(&r.payload.sha256).await?;
        if now_ms < r.created_ms {
            return Err(Error::State);
        }
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM cas_lease")
            .fetch_one(&mut self.conn)
            .await
            .map_err(db)?;
        if n >= MAX_ROWS {
            return Err(Error::Limit);
        }
        let found:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM cas_lease WHERE scope=? AND namespace=? AND ref_id=? AND id=?)")
            .bind(scope.key()?).bind(key.namespace.as_str()).bind(&key.id).bind(lease_id).fetch_one(&mut self.conn).await.map_err(db)?;
        if found != 0 {
            return Err(Error::Exists);
        }
        verify_file(
            &self.path(&r.payload.sha256)?,
            r.payload.bytes,
            &r.payload.sha256,
        )?;
        sqlx::query("INSERT INTO cas_lease VALUES(?,?,?,?,?,NULL)")
            .bind(scope.key()?)
            .bind(key.namespace.as_str())
            .bind(&key.id)
            .bind(lease_id)
            .bind(number(now_ms)?)
            .execute(&mut self.conn)
            .await
            .map_err(db)?;
        Ok(Lease {
            key: key.clone(),
            id: lease_id.into(),
            scope_sha256: digest(scope.key()?.as_bytes()),
            acquired_ms: now_ms,
            released_ms: None,
        })
    }
    pub async fn release(
        &mut self,
        scope: &Scope,
        lease: &Lease,
        now_ms: u64,
        host_released: bool,
    ) -> Result<()> {
        if !host_released || lease.released_ms.is_some() || now_ms < lease.acquired_ms {
            return Err(Error::State);
        }
        lease.key.validate()?;
        id(&lease.id)?;
        if lease.scope_sha256 != digest(scope.key()?.as_bytes()) {
            return Err(Error::Stale);
        }
        let result=sqlx::query("UPDATE cas_lease SET released_ms=? WHERE scope=? AND namespace=? AND ref_id=? AND id=? AND acquired_ms=? AND released_ms IS NULL")
            .bind(number(now_ms)?).bind(scope.key()?).bind(lease.key.namespace.as_str()).bind(&lease.key.id)
            .bind(&lease.id).bind(number(lease.acquired_ms)?).execute(&mut self.conn).await.map_err(db)?;
        if result.rows_affected() != 1 {
            return Err(Error::Stale);
        }
        Ok(())
    }
    pub async fn retire(
        &mut self,
        scope: &Scope,
        key: &RefKey,
        expected: &Payload,
        now_ms: u64,
        confirmed: bool,
    ) -> Result<()> {
        if !confirmed {
            return Err(Error::State);
        }
        let r = self.live(scope, key).await?;
        if r.payload != *expected || now_ms < r.created_ms {
            return Err(Error::Stale);
        }
        let s = scope.key()?;
        let protected:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM cas_catalog_member WHERE scope=? AND namespace=? AND ref_id=?)
            OR EXISTS(SELECT 1 FROM cas_snapshot_member m JOIN cas_snapshot s ON s.scope=m.scope AND s.id=m.snapshot_id
            WHERE m.scope=? AND m.namespace=? AND m.ref_id=? AND (s.released_ms IS NULL OR s.released_ms>?))")
            .bind(&s).bind(key.namespace.as_str()).bind(&key.id).bind(&s).bind(key.namespace.as_str()).bind(&key.id)
            .bind(number(now_ms)?).fetch_one(&mut self.conn).await.map_err(db)?;
        if protected != 0 {
            return Err(Error::Busy);
        }
        let blocked:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM cas_lease WHERE scope=? AND namespace=? AND ref_id=? AND (released_ms IS NULL OR released_ms>?))")
            .bind(&s).bind(key.namespace.as_str()).bind(&key.id).bind(number(now_ms)?).fetch_one(&mut self.conn).await.map_err(db)?;
        if blocked != 0 {
            return Err(Error::Busy);
        }
        let result=sqlx::query("UPDATE cas_ref SET retired_ms=? WHERE scope=? AND namespace=? AND id=? AND sha256=? AND retired_ms IS NULL")
            .bind(number(now_ms)?).bind(s).bind(key.namespace.as_str()).bind(&key.id).bind(&expected.sha256).execute(&mut self.conn).await.map_err(db)?;
        if result.rows_affected() != 1 {
            return Err(Error::Stale);
        }
        Ok(())
    }
    pub async fn list(
        &mut self,
        scope: &Scope,
        namespace: Namespace,
        after: Option<&str>,
        limit: u32,
        include_retired: bool,
    ) -> Result<Page> {
        if limit == 0 || limit > MAX_PAGE {
            return Err(Error::Limit);
        }
        if let Some(a) = after {
            id(a)?;
        }
        let rows:Vec<(String,String,i64,i64,Option<i64>)>=sqlx::query_as(
            "SELECT r.id,r.sha256,b.bytes,r.created_ms,r.retired_ms FROM cas_ref r JOIN cas_blob b USING(sha256)
             WHERE scope=? AND namespace=? AND id>? AND (? OR retired_ms IS NULL) ORDER BY id LIMIT ?")
            .bind(scope.key()?).bind(namespace.as_str()).bind(after.unwrap_or("")).bind(include_retired).bind(i64::from(limit)+1)
            .fetch_all(&mut self.conn).await.map_err(db)?;
        let mut records = rows
            .into_iter()
            .map(|(id, sha, bytes, created, retired)| {
                let key = RefKey { namespace, id };
                key.validate()?;
                let payload = Payload {
                    sha256: sha,
                    bytes: unsigned(bytes)?,
                };
                payload.validate()?;
                Ok(Reference {
                    key,
                    payload,
                    created_ms: unsigned(created)?,
                    retired_ms: retired.map(unsigned).transpose()?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let next = if records.len() > limit as usize {
            let _ = records.pop();
            records.last().map(|r| r.key.id.clone())
        } else {
            None
        };
        Ok(Page { records, next })
    }
    /// Whole-root maintenance view, for trusted local operator only, not a
    /// scope/user UI or proof of hash integrity. No age/GC authorization.
    pub async fn maintenance_inventory(&mut self) -> Result<Inventory> {
        let physical = disk_blobs(&self.root)?;
        let physical_bytes = sum(physical.values().copied())?;
        let rows: Vec<(String, i64)> =
            sqlx::query_as("SELECT sha256,bytes FROM cas_blob ORDER BY sha256 LIMIT 16385")
                .fetch_all(&mut self.conn)
                .await
                .map_err(db)?;
        if rows.len() > MAX_ROWS as usize {
            return Err(Error::Limit);
        }
        let retired:Vec<(String,String)>=sqlx::query_as("SELECT sha256,phase FROM cas_recovery WHERE kind='retired' AND phase IN ('prepared','quarantined','purge_intent','completed') ORDER BY sha256")
            .fetch_all(&mut self.conn).await.map_err(db)?;
        let retired: BTreeMap<_, _> = retired.into_iter().collect();
        let mut registered = BTreeMap::new();
        let mut missing = Vec::new();
        let mut purged_blobs = Vec::new();
        let mut pending_retirements = Vec::new();
        for (sha, n) in rows {
            let p = Payload {
                sha256: sha,
                bytes: unsigned(n)?,
            };
            p.validate()?;
            match retired.get(&p.sha256).map(String::as_str) {
                Some("completed") => {
                    purged_blobs.push(p.clone());
                    // Unexpected reappearance is an anomaly, not an orphan or a new candidate.
                    if physical.contains_key(&p.sha256) {
                        missing.push(p.clone());
                    }
                }
                Some(_) => pending_retirements.push(p.clone()),
                None => {
                    if physical.get(&p.sha256) != Some(&p.bytes) {
                        missing.push(p.clone());
                    }
                }
            }
            registered.insert(p.sha256, p.bytes);
        }
        let unregistered = physical
            .iter()
            .filter(|(h, _)| !registered.contains_key(*h))
            .map(|(h, n)| Payload {
                sha256: h.clone(),
                bytes: *n,
            })
            .collect();
        let (live,retired):(i64,i64)=sqlx::query_as("SELECT count(*) FILTER(WHERE retired_ms IS NULL),count(*) FILTER(WHERE retired_ms IS NOT NULL) FROM cas_ref")
            .fetch_one(&mut self.conn).await.map_err(db)?;
        let leases: i64 =
            sqlx::query_scalar("SELECT count(*) FROM cas_lease WHERE released_ms IS NULL")
                .fetch_one(&mut self.conn)
                .await
                .map_err(db)?;
        Ok(Inventory {
            registered_blobs: registered.len() as u64,
            physical_blobs: physical.len() as u64,
            physical_bytes,
            unregistered,
            missing_or_wrong_size: missing,
            live_refs: unsigned(live)?,
            retired_refs: unsigned(retired)?,
            active_leases: unsigned(leases)?,
            staging_bytes: staging_bytes(&self.root)?,
            deletion_authorized: false,
            purged_blobs,
            pending_retirements,
        })
    }
    pub async fn transfer_plan(&mut self, scope: &Scope, key: &RefKey) -> Result<TransferPlan> {
        let r = self.live(scope, key).await?;
        Ok(TransferPlan {
            key: key.clone(),
            payload: r.payload,
            source_created_ms: r.created_ms,
            scope_sha256: digest(scope.key()?.as_bytes()),
            source_retained: true,
            cutover_authorized: false,
        })
    }
    /// Copy an exact live reference to a separate locked root. No source
    /// removal, lease migration, scope change or switch of runtime location.
    pub async fn copy_to(
        &mut self,
        destination: &mut SharedCas,
        scope: &Scope,
        plan: &TransferPlan,
        limits: Limits,
        progress: impl FnMut(u64) -> bool,
    ) -> Result<Receipt> {
        if self.root.starts_with(&destination.root) || destination.root.starts_with(&self.root) {
            return Err(Error::UnsafePath);
        }
        if &self.transfer_plan(scope, &plan.key).await? != plan {
            return Err(Error::Stale);
        }
        let reader = self.read_verified(scope, &plan.key).await?;
        destination
            .put(
                scope,
                &plan.key,
                &plan.payload,
                plan.source_created_ms,
                limits,
                reader,
                progress,
            )
            .await
    }
}
/// Reader borrows the lock owner. No path and no way to outlive the lock.
pub struct Verified<'a> {
    file: File,
    _store: &'a mut SharedCas,
}
impl Read for Verified<'_> {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        self.file.read(b)
    }
}
