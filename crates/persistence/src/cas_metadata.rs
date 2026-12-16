//! Logical CAS inventory, never a physical blob publisher or garbage collector.
//! Callers are trusted offline hosts. UID, hashes and lease labels are not grants.
use crate::scheduled_jobs::{int, owner, uint};
use crate::{Instance, PreferenceScope, Result, StoreError};
use ai_domain::JobId;
use sqlx::{Sqlite, Transaction};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CasNamespace {
    Model,
    Attachment,
    Revision,
    Artifact,
}
impl CasNamespace {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Model => "model",
            Self::Attachment => "attachment",
            Self::Revision => "revision",
            Self::Artifact => "artifact",
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CasObject {
    pub namespace: CasNamespace,
    pub id: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlobMetadata {
    pub hash: [u8; 32],
    pub bytes: u64,
    pub committed_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CasReference {
    pub object: CasObject,
    pub hash: Option<[u8; 32]>,
    pub bytes: Option<u64>,
    pub created_ms: u64,
    pub deleted_ms: Option<u64>,
    pub pinned: bool,
    pub unreleased_leases: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CasReferencePage {
    pub records: Vec<CasReference>,
    pub next: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CasLeaseRecord {
    pub id: String,
    pub acquired_ms: u64,
    pub expires_ms: u64,
    pub released_ms: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CasLeasePage {
    pub records: Vec<CasLeaseRecord>,
    pub next: Option<String>,
}

pub(super) fn valid_id(s: &str) -> bool {
    JobId::parse(s).is_ok()
}
pub(super) fn valid_hash(hash: &[u8; 32]) -> bool {
    *hash != [0; 32]
}
pub(super) fn decode_hash(value: Vec<u8>) -> Result<[u8; 32]> {
    let h: [u8; 32] = value.try_into().map_err(|_| StoreError::Integrity)?;
    if !valid_hash(&h) {
        return Err(StoreError::Integrity);
    }
    Ok(h)
}
fn require_object(o: &CasObject) -> Result<()> {
    if valid_id(&o.id) {
        Ok(())
    } else {
        Err(StoreError::CasTransition)
    }
}
async fn require_live(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    scope: &PreferenceScope,
    o: &CasObject,
    expected: &[u8; 32],
) -> Result<()> {
    require_object(o)?;
    if !valid_hash(expected) {
        return Err(StoreError::CasTransition);
    }
    let (kind, id) = scope.parts();
    let n:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM cas_ref WHERE owner_id=? AND scope_kind=? AND scope_id=? AND namespace=? AND object_id=? AND blob_hash=? AND deleted_ms IS NULL)")
        .bind(owner).bind(kind).bind(id).bind(o.namespace.as_str()).bind(&o.id).bind(expected.as_slice()).fetch_one(&mut **tx).await?;
    if n == 1 {
        Ok(())
    } else {
        Err(StoreError::CasTransition)
    }
}
impl Instance {
    /// Record host-supplied metadata and its exact scoped reference atomically.
    /// The caller must independently verify a physical blob before product use.
    /// Global deduplication reuses immutable size/commit metadata, not authority.
    /// A duplicate object ID (including tombstone) is never replaced.
    pub async fn record_cas_reference(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        o: &CasObject,
        blob: BlobMetadata,
        now: u64,
        pinned: bool,
    ) -> Result<()> {
        require_object(o)?;
        if !valid_hash(&blob.hash) || blob.committed_ms > now {
            return Err(StoreError::CasTransition);
        }
        let now = int(now)?;
        let bytes = int(blob.bytes)?;
        let committed = int(blob.committed_ms)?;
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let existing: Option<(i64, i64)> =
            sqlx::query_as("SELECT bytes,committed_ms FROM cas_blob WHERE hash=?")
                .bind(blob.hash.as_slice())
                .fetch_optional(&mut *tx)
                .await?;
        match existing {
            Some((size, time)) if size == bytes && time >= 0 && time <= committed => {}
            Some(_) => return Err(StoreError::CasTransition),
            None => {
                sqlx::query("INSERT INTO cas_blob(hash,bytes,committed_ms) VALUES(?,?,?)")
                    .bind(blob.hash.as_slice())
                    .bind(bytes)
                    .bind(committed)
                    .execute(&mut *tx)
                    .await?;
            }
        }
        let (kind, id) = scope.parts();
        sqlx::query("INSERT INTO cas_ref(owner_id,scope_kind,scope_id,namespace,object_id,blob_hash,created_ms,pinned) VALUES(?,?,?,?,?,?,?,?)")
            .bind(&owner).bind(kind).bind(id).bind(o.namespace.as_str()).bind(&o.id).bind(blob.hash.as_slice())
            .bind(now).bind(if pinned {1_i64}else{0_i64}).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Compare hash and previous pin state, including no-op requests.
    pub async fn set_cas_pin(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        o: &CasObject,
        expected_hash: [u8; 32],
        expected_pin: bool,
        pinned: bool,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        require_live(&mut tx, &owner, scope, o, &expected_hash).await?;
        let (kind, id) = scope.parts();
        let n=sqlx::query("UPDATE cas_ref SET pinned=? WHERE owner_id=? AND scope_kind=? AND scope_id=? AND namespace=? AND object_id=? AND blob_hash=? AND deleted_ms IS NULL AND pinned=?")
            .bind(if pinned {1_i64}else{0_i64}).bind(&owner).bind(kind).bind(id).bind(o.namespace.as_str()).bind(&o.id)
            .bind(expected_hash.as_slice()).bind(if expected_pin {1_i64}else{0_i64}).execute(&mut *tx).await?.rows_affected();
        if n != 1 {
            return Err(StoreError::CasTransition);
        }
        tx.commit().await?;
        Ok(())
    }

    /// Register a metadata lease only; no file handle or access authorization.
    /// Even after UTC expiry an unreleased lease blocks tombstoning.
    pub async fn acquire_cas_lease(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        o: &CasObject,
        expected_hash: [u8; 32],
        lease: &str,
        now: u64,
        expires: u64,
    ) -> Result<()> {
        if !valid_id(lease) || expires <= now {
            return Err(StoreError::CasTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        require_live(&mut tx, &owner, scope, o, &expected_hash).await?;
        let (kind, id) = scope.parts();
        sqlx::query("INSERT INTO cas_lease(owner_id,scope_kind,scope_id,namespace,object_id,lease_id,acquired_ms,expires_ms) VALUES(?,?,?,?,?,?,?,?)")
            .bind(&owner).bind(kind).bind(id).bind(o.namespace.as_str()).bind(&o.id).bind(lease).bind(int(now)?).bind(int(expires)?)
            .execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Explicit offline release after the trusted host has independently
    /// confirmed use ceased. Exact object, hash and acquisition are required.
    /// A timestamp, expired lease or label alone never proves quiescence.
    pub async fn release_cas_lease(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        o: &CasObject,
        expected_hash: [u8; 32],
        lease: &str,
        acquired: u64,
        now: u64,
    ) -> Result<()> {
        if !valid_id(lease) || now < acquired {
            return Err(StoreError::CasTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        require_live(&mut tx, &owner, scope, o, &expected_hash).await?;
        let (kind, id) = scope.parts();
        let n=sqlx::query("UPDATE cas_lease SET released_ms=? WHERE owner_id=? AND scope_kind=? AND scope_id=? AND namespace=? AND object_id=? AND lease_id=? AND acquired_ms=? AND released_ms IS NULL")
            .bind(int(now)?).bind(&owner).bind(kind).bind(id).bind(o.namespace.as_str()).bind(&o.id).bind(lease).bind(int(acquired)?)
            .execute(&mut *tx).await?.rows_affected();
        if n != 1 {
            return Err(StoreError::CasTransition);
        }
        tx.commit().await?;
        Ok(())
    }

    /// Logical tombstone only. SQL triggers retain pinned/unreleased references;
    /// foreign keys retain manifests and other dependent references. No unlink.
    pub async fn tombstone_cas_reference(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        o: &CasObject,
        expected_hash: [u8; 32],
        now: u64,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        require_live(&mut tx, &owner, scope, o, &expected_hash).await?;
        let (kind, id) = scope.parts();
        let n=sqlx::query("UPDATE cas_ref SET blob_hash=NULL,deleted_ms=? WHERE owner_id=? AND scope_kind=? AND scope_id=? AND namespace=? AND object_id=? AND blob_hash=? AND pinned=0 AND deleted_ms IS NULL")
            .bind(int(now)?).bind(&owner).bind(kind).bind(id).bind(o.namespace.as_str()).bind(&o.id).bind(expected_hash.as_slice())
            .execute(&mut *tx).await?.rows_affected();
        if n != 1 {
            return Err(StoreError::CasTransition);
        }
        tx.commit().await?;
        Ok(())
    }

    /// Exact live scope and namespace; keyset paging includes tombstones.
    /// Never exposes unrelated global blob inventory or filesystem locations.
    pub async fn list_cas_references(
        &self,
        uid: u32,
        scope: &PreferenceScope,
        namespace: CasNamespace,
        after: Option<&str>,
        limit: u32,
    ) -> Result<CasReferencePage> {
        if !(1..=64).contains(&limit) || after.is_some_and(|s| !valid_id(s)) {
            return Err(StoreError::CasTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let (kind, id) = scope.parts();
        let rows:Vec<(String,Option<Vec<u8>>,Option<i64>,i64,Option<i64>,i64,i64)>=sqlx::query_as(
            "SELECT r.object_id,r.blob_hash,b.bytes,r.created_ms,r.deleted_ms,r.pinned,(SELECT count(*) FROM cas_lease l WHERE l.owner_id=r.owner_id AND l.scope_kind=r.scope_kind AND l.scope_id=r.scope_id AND l.namespace=r.namespace AND l.object_id=r.object_id AND l.released_ms IS NULL) FROM cas_ref r LEFT JOIN cas_blob b ON b.hash=r.blob_hash WHERE r.owner_id=? AND r.scope_kind=? AND r.scope_id=? AND r.namespace=? AND r.object_id>? ORDER BY r.object_id LIMIT ?")
            .bind(&owner).bind(kind).bind(id).bind(namespace.as_str()).bind(after.unwrap_or("")).bind(i64::from(limit)+1)
            .fetch_all(&mut *tx).await?;
        let mut records = Vec::new();
        for (object, hash, bytes, created, deleted, pin, leases) in rows {
            if !valid_id(&object)
                || !matches!(pin, 0 | 1)
                || hash.is_none() != deleted.is_some()
                || hash.is_some() != bytes.is_some()
                || deleted.is_some_and(|d| d < created || pin != 0 || leases != 0)
            {
                return Err(StoreError::Integrity);
            }
            records.push(CasReference {
                object: CasObject {
                    namespace,
                    id: object,
                },
                hash: hash.map(decode_hash).transpose()?,
                bytes: bytes.map(uint).transpose()?,
                created_ms: uint(created)?,
                deleted_ms: deleted.map(uint).transpose()?,
                pinned: pin == 1,
                unreleased_leases: uint(leases)?,
            });
        }
        let next = if records.len() > limit as usize {
            let _ = records.pop();
            Some(
                records
                    .last()
                    .ok_or(StoreError::Integrity)?
                    .object
                    .id
                    .clone(),
            )
        } else {
            None
        };
        tx.commit().await?;
        Ok(CasReferencePage { records, next })
    }

    /// Bounded exact-object history; expired but unreleased is not free.
    pub async fn list_cas_leases(
        &self,
        uid: u32,
        scope: &PreferenceScope,
        o: &CasObject,
        after: Option<&str>,
        limit: u32,
    ) -> Result<CasLeasePage> {
        require_object(o)?;
        if !(1..=64).contains(&limit) || after.is_some_and(|s| !valid_id(s)) {
            return Err(StoreError::CasTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let (kind, id) = scope.parts();
        let exists:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM cas_ref WHERE owner_id=? AND scope_kind=? AND scope_id=? AND namespace=? AND object_id=?)")
            .bind(&owner).bind(kind).bind(id).bind(o.namespace.as_str()).bind(&o.id).fetch_one(&mut *tx).await?;
        if exists != 1 {
            return Err(StoreError::CasTransition);
        }
        let rows:Vec<(String,i64,i64,Option<i64>)>=sqlx::query_as("SELECT lease_id,acquired_ms,expires_ms,released_ms FROM cas_lease WHERE owner_id=? AND scope_kind=? AND scope_id=? AND namespace=? AND object_id=? AND lease_id>? ORDER BY lease_id LIMIT ?")
            .bind(&owner).bind(kind).bind(id).bind(o.namespace.as_str()).bind(&o.id).bind(after.unwrap_or("")).bind(i64::from(limit)+1).fetch_all(&mut *tx).await?;
        let mut records = Vec::new();
        for (id, acquired, expires, released) in rows {
            if !valid_id(&id) || expires <= acquired || released.is_some_and(|r| r < acquired) {
                return Err(StoreError::Integrity);
            }
            records.push(CasLeaseRecord {
                id,
                acquired_ms: uint(acquired)?,
                expires_ms: uint(expires)?,
                released_ms: released.map(uint).transpose()?,
            });
        }
        let next = if records.len() > limit as usize {
            let _ = records.pop();
            Some(records.last().ok_or(StoreError::Integrity)?.id.clone())
        } else {
            None
        };
        tx.commit().await?;
        Ok(CasLeasePage { records, next })
    }
}
