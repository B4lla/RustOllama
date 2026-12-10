//! Offline SQLite/CAS diagnostic, not an export manifest or authorizer.
use crate::{BackupPreflight, CasAuditLimits, Result, StoreError, VerifiedBlob};
use sqlx::{Sqlite, Transaction};
use std::collections::BTreeMap;

#[derive(Debug, PartialEq, Eq)]
pub struct BackupContentPreflight {
    pub sqlite: BackupPreflight,
    pub candidate_refs: usize,
    pub excluded_refs: usize,
    pub unique_blobs: usize,
    pub expected_bytes: u64,
    pub verified_blobs: usize,
    pub missing_blobs: usize,
    pub corrupt_blobs: usize,
}

impl BackupContentPreflight {
    pub fn all_candidates_verified(&self) -> bool {
        self.missing_blobs == 0
            && self.corrupt_blobs == 0
            && self.verified_blobs == self.unique_blobs
    }

    pub fn backup_authorized(&self) -> bool {
        false
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct CandidateSet {
    pub candidates: usize,
    pub excluded: usize,
    pub bytes: u64,
    pub blobs: Vec<VerifiedBlob>,
}

type InventoryRow = (
    String,
    Option<i64>,
    Option<i64>,
    i64,
    Option<Vec<u8>>,
    Option<i64>,
);

pub(super) async fn candidates(
    tx: &mut Transaction<'_, Sqlite>,
    uid: u32,
    limits: CasAuditLimits,
) -> Result<CandidateSet> {
    crate::physical_cas::check_entries(limits.max_entries)?;
    if limits.max_verify_bytes == 0 {
        return Err(StoreError::CasLimit);
    }
    let owner = crate::scheduled_jobs::owner(tx, uid, &crate::PreferenceScope::Global).await?;
    let pending: i64 = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM cas_orphan_pending)")
        .fetch_one(&mut **tx)
        .await?;
    if pending != 0 {
        return Err(StoreError::BackupInventoryUnavailable);
    }
    let rows: Vec<InventoryRow> =
        sqlx::query_as(include_str!("../queries/backup_cas_candidates.sql"))
            .bind((limits.max_entries + 1) as i64)
            .fetch_all(&mut **tx)
            .await?;
    if rows.len() > limits.max_entries {
        return Err(StoreError::CasLimit);
    }
    let mut blobs = BTreeMap::new();
    let (mut included, mut excluded, mut bytes) = (0, 0, 0_u64);
    for (row_owner, live, deleted, available, hash, size) in rows {
        if row_owner != owner || !matches!(live, Some(0 | 1)) || !matches!(available, 0 | 1) {
            return Err(StoreError::BackupInventoryUnavailable);
        }
        let blob = match (hash, size, deleted) {
            (Some(hash), Some(size), None) => Some(VerifiedBlob {
                hash: crate::cas_metadata::decode_hash(hash)?,
                bytes: crate::scheduled_jobs::uint(size)?,
            }),
            (None, None, Some(_)) => None,
            _ => return Err(StoreError::Integrity),
        };
        if let (Some(blob), Some(1), 1) = (blob, live, available) {
            included += 1;
            match blobs.insert(blob.hash, blob) {
                Some(previous) if previous != blob => return Err(StoreError::Integrity),
                Some(_) => (),
                None => bytes = bytes.checked_add(blob.bytes).ok_or(StoreError::CasLimit)?,
            }
        } else {
            excluded += 1;
        }
    }
    if bytes > limits.max_verify_bytes {
        return Err(StoreError::CasLimit);
    }
    Ok(CandidateSet {
        candidates: included,
        excluded,
        bytes,
        blobs: blobs.into_values().collect(),
    })
}
