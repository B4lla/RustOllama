//! Explicit local file ingestion and export for the isolated CAS.
//! Private cooperating roots, no product authority or physical reservation.
use super::{
    Error, Limits, Payload, Receipt, RefKey, Result, Scope, SharedCas, copy_hash, digest,
    disk_blobs, staging_bytes, sum,
};
use crate::{existing, private_dir, publish, regular};
use serde::Serialize;
use std::{
    fs::File,
    io,
    path::{Component, Path, PathBuf},
};
use tempfile::NamedTempFile;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileImportReview {
    pub key: RefKey,
    pub scope_sha256: String,
    pub payload: Payload,
    pub review_sha256: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileExportReceipt {
    pub payload: Payload,
    pub source_retained: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct QuotaReview {
    pub physical_bytes: u64,
    pub staging_bytes: u64,
    pub reservation_bytes: u64,
    pub queued_bytes: u64,
    pub available_filesystem_bytes: u64,
    pub candidate_bytes: u64,
    pub projected_library_bytes: u64,
    pub required_filesystem_bytes: u64,
    pub within_limits: bool,
}
fn outside(root: &Path, path: &Path, exists: bool) -> Result<PathBuf> {
    let absolute = std::path::absolute(path)?;
    if absolute
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(Error::UnsafePath);
    }
    let parent = absolute.parent().ok_or(Error::UnsafePath)?;
    // Reject links/reparse points in every lexical directory component.
    for a in parent.ancestors() {
        let m = std::fs::symlink_metadata(a)?;
        crate::no_link(&m)?;
        if !m.is_dir() {
            return Err(Error::UnsafePath);
        }
    }
    let name = absolute.file_name().ok_or(Error::UnsafePath)?;
    let parent = parent.canonicalize()?;
    let target = parent.join(name);
    if target.starts_with(root) || root.starts_with(&target) {
        return Err(Error::UnsafePath);
    }
    if exists {
        existing(&target)?;
    } else {
        private_dir(&parent)?;
        if regular(&target)?.is_some() {
            return Err(Error::Exists);
        }
    }
    Ok(target)
}
fn review(scope: &Scope, key: &RefKey, payload: Payload) -> Result<FileImportReview> {
    key.validate()?;
    payload.validate()?;
    let scope_sha256 = digest(scope.key()?.as_bytes());
    let review_sha256 = digest(&serde_json::to_vec(&(
        "rustollama-file-import-v1",
        &scope_sha256,
        key,
        &payload,
    ))?);
    Ok(FileImportReview {
        key: key.clone(),
        scope_sha256,
        payload,
        review_sha256,
    })
}
impl SharedCas {
    /// Inspect bytes without admitting or copying them into the CAS.
    pub fn preview_file(
        &self,
        scope: &Scope,
        key: &RefKey,
        source: &Path,
        max: u64,
        progress: impl FnMut(u64) -> bool,
    ) -> Result<FileImportReview> {
        if max == 0 {
            return Err(Error::Quota);
        }
        scope.key()?;
        key.validate()?;
        let path = outside(&self.root, source, true)?;
        let size = existing(&path)?.len();
        if size > max {
            return Err(Error::Quota);
        }
        let (bytes, sha256) = copy_hash(File::open(path)?, io::sink(), max, progress)?;
        if bytes != size {
            return Err(Error::Integrity);
        }
        review(scope, key, Payload { sha256, bytes })
    }
    /// Recompute review binding and hash the actual admitted bytes in put.
    /// No grant by digest alone. Source changes are rejected before publication.
    pub async fn import_file(
        &mut self,
        scope: &Scope,
        key: &RefKey,
        source: &Path,
        expected: &FileImportReview,
        created_ms: u64,
        limits: Limits,
        confirmed: bool,
        progress: impl FnMut(u64) -> bool,
    ) -> Result<Receipt> {
        if !confirmed {
            return Err(Error::State);
        }
        if &review(scope, key, expected.payload.clone())? != expected {
            return Err(Error::Stale);
        }
        let path = outside(&self.root, source, true)?;
        if existing(&path)?.len() != expected.payload.bytes {
            return Err(Error::Stale);
        }
        self.put(
            scope,
            key,
            &expected.payload,
            created_ms,
            limits,
            File::open(path)?,
            progress,
        )
        .await
    }
    /// Informational peak admission estimate, not a reservation or guarantee.
    /// Dedup still requires full staging proof, matching put_inner's checks.
    pub async fn quota_review(&mut self, candidate: u64, limits: Limits) -> Result<QuotaReview> {
        let physical_bytes = sum(disk_blobs(&self.root)?.values().copied())?;
        let staging_bytes = staging_bytes(&self.root)?;
        let reservation_bytes = self.reservation_usage().await?.bytes;
        let queued_bytes = self.queue_future_except(None).await?;
        let available_filesystem_bytes = fs2::available_space(&self.root)?;
        let reserved = reservation_bytes
            .checked_add(queued_bytes)
            .ok_or(Error::Limit)?;
        let projected_library_bytes = physical_bytes
            .checked_add(staging_bytes)
            .and_then(|n| n.checked_add(reserved))
            .and_then(|n| n.checked_add(candidate))
            .ok_or(Error::Limit)?;
        let required_filesystem_bytes = candidate
            .checked_add(reserved)
            .and_then(|n| n.checked_add(limits.free_margin_bytes))
            .ok_or(Error::Limit)?;
        let within_limits = limits.max_blob_bytes > 0
            && limits.max_library_bytes > 0
            && candidate <= limits.max_blob_bytes
            && projected_library_bytes <= limits.max_library_bytes
            && available_filesystem_bytes >= required_filesystem_bytes;
        Ok(QuotaReview {
            physical_bytes,
            staging_bytes,
            reservation_bytes,
            queued_bytes,
            available_filesystem_bytes,
            candidate_bytes: candidate,
            projected_library_bytes,
            required_filesystem_bytes,
            within_limits,
        })
    }
    /// Export through a live scope-bound reference, verified again during
    /// copying. Private external parent, no overwrite, no path inside CAS.
    pub async fn export_file(
        &mut self,
        scope: &Scope,
        key: &RefKey,
        destination: &Path,
        expected: &Payload,
        max: u64,
        free_margin: u64,
        confirmed: bool,
        progress: impl FnMut(u64) -> bool,
    ) -> Result<FileExportReceipt> {
        if !confirmed {
            return Err(Error::State);
        }
        expected.validate()?;
        let path = outside(&self.root, destination, false)?;
        let parent = path.parent().ok_or(Error::UnsafePath)?;
        let r = self.live(scope, key).await?;
        if &r.payload != expected {
            return Err(Error::Stale);
        }
        if max == 0
            || expected.bytes > max
            || fs2::available_space(parent)?
                < expected
                    .bytes
                    .checked_add(free_margin)
                    .ok_or(Error::Limit)?
        {
            return Err(Error::Quota);
        }
        let mut staged = NamedTempFile::new_in(parent)?;
        let reader = self.read_verified(scope, key).await?;
        let (n, hash) = copy_hash(reader, staged.as_file_mut(), expected.bytes, progress)?;
        if n != expected.bytes || hash != expected.sha256 {
            return Err(Error::Integrity);
        }
        publish(staged, &path)?;
        Ok(FileExportReceipt {
            payload: expected.clone(),
            source_retained: true,
        })
    }
}
