//! Whole-root operator-only staging inventory. Unknown bytes are not silently
//! adopted, deleted, moved or considered a verified checkpoint.
use super::{Error, MAX_ROWS, Result, Scope, SharedCas, TransferPhase, db, digest};
use crate::{copy_hash, existing, require_id};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum StagingKind {
    ActivePartial,
    TerminalPartial,
    UntrackedPartial,
    RecoveryFile,
    Unknown,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StagingEntry {
    pub name: String,
    pub bytes: u64,
    pub kind: StagingKind,
    pub sha256: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StagingReview {
    pub entries: Vec<StagingEntry>,
    pub total_bytes: u64,
    pub untracked_bytes: u64,
    pub deletion_authorized: bool,
    pub review_sha256: String,
}
fn partial_id(name: &str) -> Option<&str> {
    name.strip_prefix("remote-")?
        .strip_suffix(".partial")
        .filter(|s| require_id(s).is_ok())
}
impl SharedCas {
    pub async fn review_staging(
        &mut self,
        max_fingerprint_bytes: u64,
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<StagingReview> {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT scope,id FROM cas_remote_transfer ORDER BY scope,id LIMIT 16385",
        )
        .fetch_all(&mut self.conn)
        .await
        .map_err(db)?;
        if rows.len() > MAX_ROWS as usize {
            return Err(Error::Limit);
        }
        let mut tracked = BTreeMap::new();
        for (s, id) in rows {
            let scope: Scope = serde_json::from_str(&s)?;
            let o = self.remote_transfer(&scope, &id).await?;
            if tracked.insert(id, o.transfer.phase).is_some() {
                return Err(Error::Integrity);
            }
        }
        let recovery_ids: Vec<String> =
            sqlx::query_scalar("SELECT id FROM cas_recovery LIMIT 16385")
                .fetch_all(&mut self.conn)
                .await
                .map_err(db)?;
        if recovery_ids.len() > MAX_ROWS as usize {
            return Err(Error::Limit);
        }
        let recovery: std::collections::BTreeSet<_> = recovery_ids
            .into_iter()
            .flat_map(|id| {
                let h = digest(id.as_bytes());
                [format!("recovery-{h}.old"), format!("recovery-{h}.new")]
            })
            .collect();
        let mut files = Vec::new();
        for entry in fs::read_dir(self.root.join("staging"))? {
            if files.len() >= MAX_ROWS as usize {
                return Err(Error::Limit);
            }
            let entry = entry?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| Error::UnsafePath)?;
            files.push((name, entry.path()));
        }
        files.sort_by(|a, b| a.0.cmp(&b.0));
        let mut entries = Vec::new();
        let mut total = 0_u64;
        let mut untracked = 0_u64;
        let mut fingerprinted = 0_u64;
        for (i, (name, path)) in files.into_iter().enumerate() {
            let bytes = existing(&path)?.len();
            if !progress(i, 0) {
                return Err(Error::Cancelled);
            }
            let kind = if let Some(id) = partial_id(&name) {
                match tracked.get(id) {
                    Some(TransferPhase::Active) => StagingKind::ActivePartial,
                    Some(_) => StagingKind::TerminalPartial,
                    None => StagingKind::UntrackedPartial,
                }
            } else if recovery.contains(&name) {
                StagingKind::RecoveryFile
            } else {
                StagingKind::Unknown
            };
            let sha256 = if matches!(kind, StagingKind::UntrackedPartial | StagingKind::Unknown) {
                untracked = untracked.checked_add(bytes).ok_or(Error::Limit)?;
                if fingerprinted.checked_add(bytes).ok_or(Error::Limit)? <= max_fingerprint_bytes {
                    let (n, hash) =
                        copy_hash(File::open(&path)?, io::sink(), bytes, |n| progress(i, n))?;
                    if n != bytes {
                        return Err(Error::Integrity);
                    }
                    fingerprinted = fingerprinted.checked_add(n).ok_or(Error::Limit)?;
                    Some(hash)
                } else {
                    None
                }
            } else {
                None
            };
            total = total.checked_add(bytes).ok_or(Error::Limit)?;
            entries.push(StagingEntry {
                name,
                bytes,
                kind,
                sha256,
            });
        }
        let review_sha256 = digest(&serde_json::to_vec(&(
            "rust-ai-staging-review-v1",
            &entries,
            total,
            untracked,
        ))?);
        Ok(StagingReview {
            entries,
            total_bytes: total,
            untracked_bytes: untracked,
            deletion_authorized: false,
            review_sha256,
        })
    }
    /// Explicit discard of an untracked remote partial only, after reviewing
    /// exact name/length/hash and rechecking absence of any ledger row.
    /// No generic temp or recovery-file deletion, no auto-GC.
    pub async fn discard_untracked_partial(
        &mut self,
        expected: &StagingEntry,
        confirmed: bool,
        progress: impl FnMut(u64) -> bool,
    ) -> Result<()> {
        if !confirmed || expected.kind != StagingKind::UntrackedPartial {
            return Err(Error::State);
        }
        let id = partial_id(&expected.name).ok_or(Error::InvalidId)?;
        let hash = expected.sha256.as_ref().ok_or(Error::State)?;
        require_id(hash)?;
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM cas_remote_transfer WHERE id=?")
            .bind(id)
            .fetch_one(&mut self.conn)
            .await
            .map_err(db)?;
        if n != 0 {
            return Err(Error::Busy);
        }
        let path = self.root.join("staging").join(&expected.name);
        if existing(&path)?.len() != expected.bytes {
            return Err(Error::Stale);
        }
        let (bytes, actual) = copy_hash(File::open(&path)?, io::sink(), expected.bytes, progress)?;
        if bytes != expected.bytes || &actual != hash {
            return Err(Error::Stale);
        }
        fs::remove_file(path)?;
        #[cfg(unix)]
        File::open(self.root.join("staging"))?.sync_all()?;
        Ok(())
    }
}
