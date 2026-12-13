//! Quiescent whole-root plaintext backup. Cooperating exclusive locks only,
//! no live backup, cross-owner export, encryption, or in-place restore.
use super::{
    Error, MAX_ROWS, Payload, Result, SharedCas, connect, db, digest, disk_blobs, lock, number,
    schema, sum, unsigned,
};
use crate::{copy_hash, ensure_dir, existing, private_dir, publish, regular, require_id};
use serde::{Deserialize, Serialize};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

const VERSION: u32 = 1;
pub(super) mod incremental;
pub(super) mod schedule;
#[cfg(feature = "encrypted-backup-lab")]
pub(super) mod sealed;
const SCHEMA_VERSION: i64 = 10;
const MAX_MANIFEST: u64 = 4 * 1024 * 1024;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupPlan {
    pub version: u32,
    pub schema_version: i64,
    pub recorded_ms: u64,
    pub source_root_sha256: String,
    pub database: Payload,
    pub blobs: Vec<Payload>,
    pub total_bytes: u64,
    pub plan_sha256: String,
    pub plaintext: bool,
    pub routing_reactivated: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BackupReceipt {
    pub plan: BackupPlan,
    pub files: u64,
    pub verified_bytes: u64,
    pub source_retained: bool,
    pub routing_reactivated: bool,
}
fn hash_plan(p: &BackupPlan) -> Result<String> {
    Ok(digest(&serde_json::to_vec(&(
        "rust-ai-cas-backup-v1",
        p.version,
        p.schema_version,
        p.recorded_ms,
        &p.source_root_sha256,
        &p.database,
        &p.blobs,
        p.total_bytes,
        p.plaintext,
        p.routing_reactivated,
    ))?))
}
fn validate(p: &BackupPlan, max_bytes: u64) -> Result<()> {
    if p.version != VERSION
        || !matches!(p.schema_version, 9 | SCHEMA_VERSION)
        || !p.plaintext
        || p.routing_reactivated
        || p.blobs.len() > MAX_ROWS as usize
    {
        return Err(Error::Schema);
    }
    require_id(&p.source_root_sha256)?;
    p.database.validate()?;
    number(p.recorded_ms)?;
    if p.database.bytes == 0 || p.blobs.windows(2).any(|w| w[0].sha256 >= w[1].sha256) {
        return Err(Error::Integrity);
    }
    for b in &p.blobs {
        b.validate()?;
    }
    let n = sum(p.blobs.iter().map(|b| b.bytes))?
        .checked_add(p.database.bytes)
        .ok_or(Error::Limit)?;
    if n != p.total_bytes || p.plan_sha256 != hash_plan(p)? {
        return Err(Error::Integrity);
    }
    if n > max_bytes {
        return Err(Error::Quota);
    }
    Ok(())
}
fn blob_path(root: &Path, sha: &str) -> Result<PathBuf> {
    require_id(sha)?;
    let d = root.join("blobs").join(&sha[..2]);
    private_dir(&d)?;
    Ok(d.join(sha))
}
async fn quiescent(conn: &mut SqliteConnection, version: i64) -> Result<()> {
    if !matches!(version, 9 | SCHEMA_VERSION) {
        return Err(Error::Schema);
    }
    schema(conn, version).await?;
    let integrity: String = sqlx::query_scalar("PRAGMA quick_check(1)")
        .fetch_one(&mut *conn)
        .await
        .map_err(db)?;
    if integrity != "ok" {
        return Err(Error::Integrity);
    }
    let busy:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM cas_lease WHERE released_ms IS NULL)
        OR EXISTS(SELECT 1 FROM cas_reservation WHERE closed_ms IS NULL)
        OR EXISTS(SELECT 1 FROM cas_recovery WHERE phase IN ('prepared','quarantined','purge_intent'))
        OR EXISTS(SELECT 1 FROM cas_remote_transfer WHERE phase='active')
        OR EXISTS(SELECT 1 FROM cas_download_job WHERE state NOT IN ('published','cancelled'))")
        .fetch_one(&mut *conn).await.map_err(db)?;
    if busy != 0 {
        return Err(Error::Busy);
    }
    Ok(())
}
async fn registered_blobs(conn: &mut SqliteConnection) -> Result<Vec<Payload>> {
    // Preserve all registered bytes, including retired-but-not-purged
    // history; terminal purge tombstones remain in the database.
    let rows:Vec<(String,i64)>=sqlx::query_as("SELECT b.sha256,b.bytes FROM cas_blob b
        WHERE NOT EXISTS(SELECT 1 FROM cas_recovery o WHERE o.sha256=b.sha256 AND o.kind='retired' AND o.phase='completed')
        ORDER BY b.sha256 LIMIT 16385").fetch_all(&mut *conn).await.map_err(db)?;
    if rows.len() > MAX_ROWS as usize {
        return Err(Error::Limit);
    }
    let mut blobs = Vec::new();
    for (sha, n) in rows {
        let p = Payload {
            sha256: sha,
            bytes: unsigned(n)?,
        };
        p.validate()?;
        blobs.push(p);
    }
    Ok(blobs)
}
async fn expected_blobs(conn: &mut SqliteConnection, root: &Path) -> Result<Vec<Payload>> {
    let blobs = registered_blobs(conn).await?;
    let expected: BTreeMap<_, _> = blobs.iter().map(|b| (b.sha256.clone(), b.bytes)).collect();
    if expected != disk_blobs(root)? {
        return Err(Error::Integrity);
    }
    Ok(blobs)
}
fn fingerprint(path: &Path, max: u64, progress: impl FnMut(u64) -> bool) -> Result<Payload> {
    let size = existing(path)?.len();
    if size > max {
        return Err(Error::Quota);
    }
    let (bytes, sha256) = copy_hash(File::open(path)?, io::sink(), size, progress)?;
    if bytes != size {
        return Err(Error::Integrity);
    }
    Ok(Payload { sha256, bytes })
}
fn verify(path: &Path, p: &Payload, progress: impl FnMut(u64) -> bool) -> Result<()> {
    if fingerprint(path, p.bytes, progress)? != *p {
        return Err(Error::Integrity);
    }
    Ok(())
}
fn separate(a: &Path, b: &Path) -> Result<()> {
    if a.starts_with(b) || b.starts_with(a) {
        return Err(Error::UnsafePath);
    }
    Ok(())
}
fn empty_locked(root: &Path) -> Result<()> {
    for item in fs::read_dir(root)? {
        let item = item?;
        if item.file_name() != "shared-cas.lock" {
            return Err(Error::Exists);
        }
        existing(&item.path())?;
    }
    Ok(())
}
fn copy_exact(
    src: &Path,
    dst: &Path,
    p: &Payload,
    progress: impl FnMut(u64) -> bool,
) -> Result<()> {
    if existing(src)?.len() != p.bytes || regular(dst)?.is_some() {
        return Err(Error::Stale);
    }
    let parent = dst.parent().ok_or(Error::UnsafePath)?;
    private_dir(parent)?;
    let mut temp = NamedTempFile::new_in(parent)?;
    let (n, h) = copy_hash(File::open(src)?, temp.as_file_mut(), p.bytes, progress)?;
    if n != p.bytes || h != p.sha256 {
        return Err(Error::Integrity);
    }
    publish(temp, dst)
}
fn create_blob_dir(root: &Path, sha: &str) -> Result<PathBuf> {
    require_id(sha)?;
    let d = root.join("blobs").join(&sha[..2]);
    ensure_dir(&d)?;
    Ok(d.join(sha))
}
fn capacity(root: &Path, p: &BackupPlan, margin: u64) -> Result<()> {
    if fs2::available_space(root)?
        < p.total_bytes
            .checked_add(MAX_MANIFEST)
            .and_then(|n| n.checked_add(margin))
            .ok_or(Error::Limit)?
    {
        return Err(Error::Quota);
    }
    Ok(())
}
fn receipt(p: BackupPlan) -> BackupReceipt {
    BackupReceipt {
        files: p.blobs.len() as u64 + 1,
        verified_bytes: p.total_bytes,
        plan: p,
        source_retained: true,
        routing_reactivated: false,
    }
}
async fn verify_locked(
    root: &Path,
    max_bytes: u64,
    mut progress: impl FnMut(usize, u64) -> bool,
) -> Result<BackupPlan> {
    for item in fs::read_dir(root)? {
        let item = item?;
        match item.file_name().to_str().ok_or(Error::UnsafePath)? {
            "shared-cas.lock" | "manifest.json" | "index.sqlite" => {
                existing(&item.path())?;
            }
            "blobs" => private_dir(&item.path())?,
            _ => return Err(Error::UnsafePath),
        }
    }
    let path = root.join("manifest.json");
    if existing(&path)?.len() > MAX_MANIFEST {
        return Err(Error::Limit);
    }
    let mut raw = Vec::new();
    File::open(path)?
        .take(MAX_MANIFEST + 1)
        .read_to_end(&mut raw)?;
    if raw.len() as u64 > MAX_MANIFEST {
        return Err(Error::Limit);
    }
    let p: BackupPlan = serde_json::from_slice(&raw)?;
    validate(&p, max_bytes)?;
    verify(&root.join("index.sqlite"), &p.database, |n| progress(0, n))?;
    let opts = SqliteConnectOptions::new()
        .filename(root.join("index.sqlite"))
        .read_only(true)
        .create_if_missing(false)
        .foreign_keys(true);
    let mut conn = SqliteConnection::connect_with(&opts).await.map_err(db)?;
    quiescent(&mut conn, p.schema_version).await?;
    if expected_blobs(&mut conn, root).await? != p.blobs {
        return Err(Error::Integrity);
    }
    conn.close().await.map_err(db)?;
    for (i, b) in p.blobs.iter().enumerate() {
        verify(&blob_path(root, &b.sha256)?, b, |n| progress(i + 1, n))?;
    }
    Ok(p)
}
impl SharedCas {
    /// Review all immutable bytes and the quiescent DELETE-journal database.
    /// Reject even empty staging files; no hidden cleanup or auto-quiesce.
    pub async fn preview_backup(
        &mut self,
        at: u64,
        max_bytes: u64,
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<BackupPlan> {
        quiescent(&mut self.conn, SCHEMA_VERSION).await?;
        if fs::read_dir(self.root.join("staging"))?.next().is_some()
            || regular(&self.root.join("index.sqlite-journal"))?.is_some()
        {
            return Err(Error::Busy);
        }
        let blobs = expected_blobs(&mut self.conn, &self.root).await?;
        let size = existing(&self.root.join("index.sqlite"))?.len();
        let total = sum(blobs.iter().map(|b| b.bytes))?
            .checked_add(size)
            .ok_or(Error::Limit)?;
        if total > max_bytes {
            return Err(Error::Quota);
        }
        let database = fingerprint(&self.root.join("index.sqlite"), size, |n| progress(0, n))?;
        for (i, b) in blobs.iter().enumerate() {
            verify(&blob_path(&self.root, &b.sha256)?, b, |n| {
                progress(i + 1, n)
            })?;
        }
        let mut p = BackupPlan {
            version: VERSION,
            schema_version: SCHEMA_VERSION,
            recorded_ms: at,
            source_root_sha256: digest(self.root.as_os_str().as_encoded_bytes()),
            database,
            blobs,
            total_bytes: total,
            plan_sha256: String::new(),
            plaintext: true,
            routing_reactivated: false,
        };
        p.plan_sha256 = hash_plan(&p)?;
        validate(&p, max_bytes)?;
        Ok(p)
    }
    /// Manifest is published last; incomplete destination is never a valid
    /// backup. Whole-root private export requires explicit plaintext consent.
    pub async fn export_backup(
        &mut self,
        destination: &Path,
        expected: &BackupPlan,
        max_bytes: u64,
        margin: u64,
        confirmed_plaintext: bool,
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<BackupReceipt> {
        if !confirmed_plaintext {
            return Err(Error::State);
        }
        private_dir(destination)?;
        let dst = destination.canonicalize()?;
        separate(&self.root, &dst)?;
        let (dst, _lock) = lock(&dst)?;
        empty_locked(&dst)?;
        let fresh = self
            .preview_backup(expected.recorded_ms, max_bytes, &mut progress)
            .await?;
        if &fresh != expected {
            return Err(Error::Stale);
        }
        capacity(&dst, &fresh, margin)?;
        ensure_dir(&dst.join("blobs"))?;
        copy_exact(
            &self.root.join("index.sqlite"),
            &dst.join("index.sqlite"),
            &fresh.database,
            |n| progress(0, n),
        )?;
        for (i, b) in fresh.blobs.iter().enumerate() {
            copy_exact(
                &blob_path(&self.root, &b.sha256)?,
                &create_blob_dir(&dst, &b.sha256)?,
                b,
                |n| progress(i + 1, n),
            )?;
        }
        #[cfg(unix)]
        File::open(dst.join("blobs"))?.sync_all()?;
        let raw = serde_json::to_vec(&fresh)?;
        if raw.len() as u64 > MAX_MANIFEST {
            return Err(Error::Limit);
        }
        let mut temp = NamedTempFile::new_in(&dst)?;
        temp.write_all(&raw)?;
        publish(temp, &dst.join("manifest.json"))?;
        let verified = verify_locked(&dst, max_bytes, |_, _| true).await?;
        if verified != fresh {
            return Err(Error::Integrity);
        }
        Ok(receipt(verified))
    }
    pub async fn verify_backup(
        bundle: &Path,
        max_bytes: u64,
        progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<BackupReceipt> {
        let (root, _lock) = lock(bundle)?;
        Ok(receipt(verify_locked(&root, max_bytes, progress).await?))
    }
    /// Restore only to an existing empty private root, under locks on both
    /// roots. Never overwrite, route runtime, or delete source. No backup
    /// authenticity claim; host must trust the reviewed manifest out of band.
    pub async fn restore_backup(
        bundle: &Path,
        destination: &Path,
        expected_sha256: &str,
        max_bytes: u64,
        margin: u64,
        confirmed: bool,
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<Self> {
        if !confirmed {
            return Err(Error::State);
        }
        require_id(expected_sha256)?;
        private_dir(bundle)?;
        private_dir(destination)?;
        let src = bundle.canonicalize()?;
        let dst = destination.canonicalize()?;
        separate(&src, &dst)?;
        let (src, _source_lock) = lock(&src)?;
        let (dst, dest_lock) = lock(&dst)?;
        empty_locked(&dst)?;
        let p = verify_locked(&src, max_bytes, &mut progress).await?;
        if p.plan_sha256 != expected_sha256 {
            return Err(Error::Stale);
        }
        if p.schema_version != SCHEMA_VERSION {
            return Err(Error::Schema);
        }
        capacity(&dst, &p, margin)?;
        ensure_dir(&dst.join("blobs"))?;
        ensure_dir(&dst.join("staging"))?;
        // Publish the index last. A cancelled or interrupted blob copy
        // must never leave a normally openable, incomplete CAS root.
        for (i, b) in p.blobs.iter().enumerate() {
            copy_exact(
                &blob_path(&src, &b.sha256)?,
                &create_blob_dir(&dst, &b.sha256)?,
                b,
                |n| progress(i + 1, n),
            )?;
        }
        #[cfg(unix)]
        {
            File::open(dst.join("blobs"))?.sync_all()?;
            File::open(&dst)?.sync_all()?;
        }
        copy_exact(
            &src.join("index.sqlite"),
            &dst.join("index.sqlite"),
            &p.database,
            |n| progress(0, n),
        )?;
        verify(&dst.join("index.sqlite"), &p.database, |_| true)?;
        let mut conn = connect(&dst).await?;
        quiescent(&mut conn, p.schema_version).await?;
        if expected_blobs(&mut conn, &dst).await? != p.blobs {
            return Err(Error::Integrity);
        }
        Ok(Self {
            _lock: dest_lock,
            root: dst,
            conn,
        })
    }
}
