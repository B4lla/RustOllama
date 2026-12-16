//! Durable CAS quotas and retention receipts, trusted local host only.
//! Physical collection is restricted to never-registered rollback orphans.
use crate::cas_metadata::{decode_hash, valid_hash, valid_id};
use crate::scheduled_jobs::{int, owner, uint};
use crate::{CasNamespace, CasObject, Instance, PreferenceScope, Result, StoreError, VerifiedBlob};
use sha2::{Digest, Sha256};
use sqlx::{Sqlite, Transaction};

pub const CAS_ORPHAN_GRACE_MS: u64 = 86_400_000;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CasVolumeQuota {
    /// Combined committed+staging peak, not SQLite or other volume files.
    pub max_total_bytes: u64,
    pub max_staging_bytes: u64,
    pub max_blob_bytes: u64,
    pub max_entries: u32,
    pub min_free_bytes: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CasQuotaDraft {
    pub max_logical_bytes: u64,
    pub max_refs: u64,
    pub volume: Option<CasVolumeQuota>,
    pub actor_ref: String,
    pub evidence_hash: [u8; 32],
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CasQuotaStatus {
    pub revision: Option<u64>,
    pub policy: Option<CasQuotaDraft>,
    pub recorded_ms: Option<u64>,
    pub logical_bytes: u64,
    pub refs: u64,
    pub over_quota: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CasRetirementCandidate {
    pub object: CasObject,
    pub hash: [u8; 32],
    pub bytes: u64,
    pub created_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CasRetirementReceipt {
    pub object: CasObject,
    pub hash: [u8; 32],
    pub created_ms: u64,
    pub retired_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CasOrphanCandidate {
    pub blob: VerifiedBlob,
    pub preview_hash: [u8; 32],
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CasCleanupPreview {
    pub candidates: Vec<CasOrphanCandidate>,
    pub tracked_unreferenced: u64,
    pub tracked_unreferenced_bytes: u64,
    pub staging_entries: u64,
    pub staging_bytes: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CasOrphanMark {
    pub id: String,
    pub candidate: CasOrphanCandidate,
    pub marked_ms: u64,
    pub eligible_ms: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CasOrphanState {
    Marked,
    SweepPending,
    Cancelled,
    Retained,
    AbsenceObserved,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CasOrphanStatus {
    pub mark: CasOrphanMark,
    pub state: CasOrphanState,
    pub sweep_ms: Option<u64>,
    pub ended_ms: Option<u64>,
}
fn check_volume(v: CasVolumeQuota) -> bool {
    v.max_total_bytes > 0
        && v.max_staging_bytes > 0
        && v.max_blob_bytes > 0
        && v.max_staging_bytes <= v.max_total_bytes
        && v.max_blob_bytes <= v.max_staging_bytes
        && (1..=100_000).contains(&v.max_entries)
}
fn volume_from(
    total: Option<i64>,
    staging: Option<i64>,
    blob: Option<i64>,
    entries: Option<i64>,
    free: Option<i64>,
) -> Result<Option<CasVolumeQuota>> {
    match (total, staging, blob, entries, free) {
        (None, None, None, None, None) => Ok(None),
        (Some(t), Some(s), Some(b), Some(e), Some(f)) => {
            let v = CasVolumeQuota {
                max_total_bytes: uint(t)?,
                max_staging_bytes: uint(s)?,
                max_blob_bytes: uint(b)?,
                max_entries: u32::try_from(e).map_err(|_| StoreError::Integrity)?,
                min_free_bytes: uint(f)?,
            };
            if !check_volume(v) {
                return Err(StoreError::Integrity);
            }
            Ok(Some(v))
        }
        _ => Err(StoreError::Integrity),
    }
}
/// Same logical charge as SQL trigger, before physical staging. Physical
/// bytes are checked separately against the on-disk inventory and free space.
pub(super) async fn quota_on(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    scope: &PreferenceScope,
    expected: VerifiedBlob,
    now: u64,
    retry: bool,
) -> Result<Option<CasVolumeQuota>> {
    let (kind, id) = scope.parts();
    let at = int(now)?;
    let bytes = int(expected.bytes)?;
    let blocked:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM cas_orphan_pending WHERE hash=? UNION ALL SELECT 1 FROM cas_quota_current q LEFT JOIN cas_quota_usage u USING(owner_id,scope_kind,scope_id) WHERE q.owner_id=? AND (q.scope_kind=0 OR (q.scope_kind=? AND q.scope_id=?)) AND (q.recorded_ms>? OR (?=0 AND (coalesce(u.refs,0)>=q.max_refs OR ?>q.max_logical_bytes-coalesce(u.bytes,0)))))")
        .bind(expected.hash.as_slice()).bind(owner).bind(kind).bind(id).bind(at).bind(if retry{1_i64}else{0_i64}).bind(bytes).fetch_one(&mut **tx).await?;
    if blocked != 0 {
        return Err(StoreError::CasLimit);
    }
    let row:Option<(Option<i64>,Option<i64>,Option<i64>,Option<i64>,Option<i64>)>=sqlx::query_as("SELECT max_total_bytes,max_staging_bytes,max_blob_bytes,max_entries,min_free_bytes FROM cas_quota_current WHERE owner_id=? AND scope_kind=0 AND scope_id='global'")
        .bind(owner).fetch_optional(&mut **tx).await?;
    match row {
        Some((t, s, b, e, f)) => volume_from(t, s, b, e, f),
        None => Ok(None),
    }
}
impl Instance {
    /// Explicit revision, no implicit product default or automatic eviction.
    /// A lower quota is allowed, but further growth fails closed. Global
    /// logical charge counts all refs; exact non-global scope is independent.
    pub async fn record_cas_quota(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        expected: u64,
        d: &CasQuotaDraft,
        now: u64,
    ) -> Result<u64> {
        if !valid_id(&d.actor_ref)
            || !valid_hash(&d.evidence_hash)
            || matches!(scope, PreferenceScope::Global) != d.volume.is_some()
            || d.volume.is_some_and(|v| !check_volume(v))
        {
            return Err(StoreError::CasLimit);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let (kind, id) = scope.parts();
        let rev = expected.checked_add(1).ok_or(StoreError::IntegerRange)?;
        sqlx::query("INSERT INTO cas_quota_revision VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?)")
            .bind(&owner)
            .bind(kind)
            .bind(id)
            .bind(int(rev)?)
            .bind(int(d.max_logical_bytes)?)
            .bind(int(d.max_refs)?)
            .bind(d.volume.map(|v| int(v.max_total_bytes)).transpose()?)
            .bind(d.volume.map(|v| int(v.max_staging_bytes)).transpose()?)
            .bind(d.volume.map(|v| int(v.max_blob_bytes)).transpose()?)
            .bind(d.volume.map(|v| i64::from(v.max_entries)))
            .bind(d.volume.map(|v| int(v.min_free_bytes)).transpose()?)
            .bind(&d.actor_ref)
            .bind(d.evidence_hash.as_slice())
            .bind(int(now)?)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(rev)
    }
    pub async fn cas_quota_status(
        &self,
        uid: u32,
        scope: &PreferenceScope,
        now: u64,
    ) -> Result<CasQuotaStatus> {
        use sqlx::Row;
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let (kind, id) = scope.parts();
        let row = sqlx::query(
            "SELECT * FROM cas_quota_current WHERE owner_id=? AND scope_kind=? AND scope_id=?",
        )
        .bind(&owner)
        .bind(kind)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        let usage:Option<(i64,i64)>=sqlx::query_as("SELECT refs,bytes FROM cas_quota_usage WHERE owner_id=? AND scope_kind=? AND scope_id=?")
            .bind(&owner).bind(kind).bind(id).fetch_optional(&mut *tx).await?;
        let (refs, bytes) = usage.unwrap_or((0, 0));
        let refs = uint(refs)?;
        let bytes = uint(bytes)?;
        let (revision, policy, recorded_ms) = if let Some(row) = row {
            let at = uint(row.try_get("recorded_ms")?)?;
            if at > now {
                return Err(StoreError::CasTransition);
            }
            let d = CasQuotaDraft {
                max_logical_bytes: uint(row.try_get("max_logical_bytes")?)?,
                max_refs: uint(row.try_get("max_refs")?)?,
                volume: volume_from(
                    row.try_get("max_total_bytes")?,
                    row.try_get("max_staging_bytes")?,
                    row.try_get("max_blob_bytes")?,
                    row.try_get("max_entries")?,
                    row.try_get("min_free_bytes")?,
                )?,
                actor_ref: row.try_get("actor_ref")?,
                evidence_hash: decode_hash(row.try_get("evidence_hash")?)?,
            };
            (Some(uint(row.try_get("revision_no")?)?), Some(d), Some(at))
        } else {
            (None, None, None)
        };
        let over_quota = policy
            .as_ref()
            .is_some_and(|p| bytes > p.max_logical_bytes || refs > p.max_refs);
        tx.commit().await?;
        Ok(CasQuotaStatus {
            revision,
            policy,
            recorded_ms,
            logical_bytes: bytes,
            refs,
            over_quota,
        })
    }
    /// Candidate inspection only. Age is creation time, not LRU; FK and
    /// domain consumers may still veto tombstoning. No implicit eviction.
    pub async fn review_cas_retirement(
        &self,
        uid: u32,
        scope: &PreferenceScope,
        namespace: CasNamespace,
        before: u64,
        now: u64,
        after: Option<&str>,
        limit: u32,
    ) -> Result<Vec<CasRetirementCandidate>> {
        if before > now || !(1..=64).contains(&limit) || after.is_some_and(|v| !valid_id(v)) {
            return Err(StoreError::CasTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let (kind, id) = scope.parts();
        let rows:Vec<(String,Vec<u8>,i64,i64)>=sqlx::query_as("SELECT r.object_id,r.blob_hash,b.bytes,r.created_ms FROM cas_ref r JOIN cas_blob b ON b.hash=r.blob_hash WHERE r.owner_id=?1 AND r.scope_kind=?2 AND r.scope_id=?3 AND r.namespace=?4 AND r.object_id>?5 AND r.deleted_ms IS NULL AND r.pinned=0 AND r.created_ms<=?6 AND NOT EXISTS(SELECT 1 FROM cas_lease l WHERE l.owner_id=r.owner_id AND l.scope_kind=r.scope_kind AND l.scope_id=r.scope_id AND l.namespace=r.namespace AND l.object_id=r.object_id AND (l.released_ms IS NULL OR l.released_ms>?7)) ORDER BY r.object_id LIMIT ?8")
            .bind(&owner).bind(kind).bind(id).bind(namespace.as_str()).bind(after.unwrap_or("")).bind(int(before)?).bind(int(now)?).bind(i64::from(limit)).fetch_all(&mut *tx).await?;
        let mut out = Vec::new();
        for (id, h, b, c) in rows {
            out.push(CasRetirementCandidate {
                object: CasObject { namespace, id },
                hash: decode_hash(h)?,
                bytes: uint(b)?,
                created_ms: uint(c)?,
            });
        }
        tx.commit().await?;
        Ok(out)
    }
    /// Explicit single-object retirement, rechecks exact hash, creation,
    /// length, pin and leases. Existing FK guards still apply atomically.
    pub async fn retire_reviewed_cas_reference(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        c: &CasRetirementCandidate,
        now: u64,
    ) -> Result<()> {
        if !valid_id(&c.object.id) || !valid_hash(&c.hash) || now < c.created_ms {
            return Err(StoreError::CasTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let (kind, id) = scope.parts();
        let changed=sqlx::query("UPDATE cas_ref SET blob_hash=NULL,deleted_ms=?1 WHERE owner_id=?2 AND scope_kind=?3 AND scope_id=?4 AND namespace=?5 AND object_id=?6 AND blob_hash=?7 AND created_ms=?8 AND deleted_ms IS NULL AND pinned=0 AND EXISTS(SELECT 1 FROM cas_blob b WHERE b.hash=?7 AND b.bytes=?9)")
            .bind(int(now)?).bind(&owner).bind(kind).bind(id).bind(c.object.namespace.as_str()).bind(&c.object.id).bind(c.hash.as_slice()).bind(int(c.created_ms)?).bind(int(c.bytes)?).execute(&mut *tx).await?.rows_affected();
        if changed != 1 {
            return Err(StoreError::CasTransition);
        }
        tx.commit().await?;
        Ok(())
    }
    pub async fn list_cas_retirement_receipts(
        &self,
        uid: u32,
        scope: &PreferenceScope,
        namespace: CasNamespace,
        after: Option<&str>,
        limit: u32,
    ) -> Result<Vec<CasRetirementReceipt>> {
        if !(1..=64).contains(&limit) || after.is_some_and(|v| !valid_id(v)) {
            return Err(StoreError::CasTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let (kind, id) = scope.parts();
        let rows:Vec<(String,Vec<u8>,i64,i64)>=sqlx::query_as("SELECT object_id,blob_hash,created_ms,retired_ms FROM cas_retirement_receipt WHERE owner_id=? AND scope_kind=? AND scope_id=? AND namespace=? AND object_id>? ORDER BY object_id LIMIT ?")
            .bind(&owner).bind(kind).bind(id).bind(namespace.as_str()).bind(after.unwrap_or("")).bind(i64::from(limit)).fetch_all(&mut *tx).await?;
        let mut out = Vec::new();
        for (id, h, c, t) in rows {
            out.push(CasRetirementReceipt {
                object: CasObject { namespace, id },
                hash: decode_hash(h)?,
                created_ms: uint(c)?,
                retired_ms: uint(t)?,
            });
        }
        tx.commit().await?;
        Ok(out)
    }
}
fn field(h: &mut Sha256, b: &[u8]) {
    h.update((b.len() as u64).to_be_bytes());
    h.update(b);
}
pub(super) fn orphan_preview(owner: &str, blob: VerifiedBlob) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"rust-ai/cas-orphan-preview/v1");
    field(&mut h, owner.as_bytes());
    h.update(blob.hash);
    h.update(blob.bytes.to_be_bytes());
    h.finalize().into()
}
pub(super) fn orphan_review(owner: &str, m: &CasOrphanMark) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"rust-ai/cas-orphan-sweep/v1");
    field(&mut h, owner.as_bytes());
    field(&mut h, m.id.as_bytes());
    h.update(m.candidate.preview_hash);
    h.update(m.candidate.blob.hash);
    h.update(m.candidate.blob.bytes.to_be_bytes());
    h.update(m.marked_ms.to_be_bytes());
    h.update(m.eligible_ms.to_be_bytes());
    h.finalize().into()
}
pub(super) async fn orphan_status_on(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    id: &str,
) -> Result<CasOrphanStatus> {
    use sqlx::Row;
    if !valid_id(id) {
        return Err(StoreError::CasTransition);
    }
    let row=sqlx::query("SELECT m.*,s.recorded_ms AS sweep_ms,e.recorded_ms AS ended_ms,e.outcome FROM cas_orphan_mark m LEFT JOIN cas_orphan_sweep s USING(owner_id,mark_id) LEFT JOIN cas_orphan_end e USING(owner_id,mark_id) WHERE m.owner_id=? AND m.mark_id=?")
        .bind(owner).bind(id).fetch_optional(&mut **tx).await?.ok_or(StoreError::CasTransition)?;
    let blob = VerifiedBlob {
        hash: decode_hash(row.try_get("hash")?)?,
        bytes: uint(row.try_get("bytes")?)?,
    };
    let mark = CasOrphanMark {
        id: id.into(),
        candidate: CasOrphanCandidate {
            blob,
            preview_hash: decode_hash(row.try_get("preview_hash")?)?,
        },
        marked_ms: uint(row.try_get("marked_ms")?)?,
        eligible_ms: uint(row.try_get("eligible_ms")?)?,
    };
    if mark.candidate.preview_hash != orphan_preview(owner, blob)
        || mark.marked_ms.checked_add(CAS_ORPHAN_GRACE_MS) != Some(mark.eligible_ms)
    {
        return Err(StoreError::Integrity);
    }
    let sweep_ms = row
        .try_get::<Option<i64>, _>("sweep_ms")?
        .map(uint)
        .transpose()?;
    let ended_ms = row
        .try_get::<Option<i64>, _>("ended_ms")?
        .map(uint)
        .transpose()?;
    let outcome: Option<String> = row.try_get("outcome")?;
    let state = match (outcome.as_deref(), sweep_ms, ended_ms) {
        (None, None, None) => CasOrphanState::Marked,
        (None, Some(_), None) => CasOrphanState::SweepPending,
        (Some("cancelled"), None, Some(_)) => CasOrphanState::Cancelled,
        (Some("retained"), Some(_), Some(_)) => CasOrphanState::Retained,
        (Some("absence_observed"), Some(_), Some(_)) => CasOrphanState::AbsenceObserved,
        _ => return Err(StoreError::Integrity),
    };
    Ok(CasOrphanStatus {
        mark,
        state,
        sweep_ms,
        ended_ms,
    })
}
pub(super) async fn never_tracked(
    tx: &mut Transaction<'_, Sqlite>,
    blob: VerifiedBlob,
) -> Result<()> {
    if !valid_hash(&blob.hash) {
        return Err(StoreError::CasTransition);
    }
    let n: i64 = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM cas_blob WHERE hash=?)")
        .bind(blob.hash.as_slice())
        .fetch_one(&mut **tx)
        .await?;
    if n != 0 {
        return Err(StoreError::CasTransition);
    }
    Ok(())
}
