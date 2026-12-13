//! Bounded offline source/receive journal and private snapshot materialization.
//! No sockets, remote identity/grants, remote receipt, runner or live writes.
//! The operator controls the private instance directory; not a sandbox.
use crate::cas_metadata::{decode_hash, valid_hash, valid_id};
use crate::physical_cas::put_physical_ref_on;
use crate::scheduled_jobs::{int, owner, uint};
use crate::storage::private_directory;
use crate::workspace_manifest::{encode, load_on, root_on};
use crate::{
    CasNamespace, CasObject, CasPhysicalLimits, Instance, PreferenceScope, Result, SnapshotDraft,
    StoreError, VerifiedBlob, VerifiedWorkspaceManifest, WorkspaceManifestLimits,
    WorkspaceRootFence, WorkspaceSnapshot,
};
use ai_domain::ProjectId;
use sha2::{Digest, Sha256};
use sqlx::{Sqlite, Transaction};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
};

const MAX_CHUNK: u64 = 1024 * 1024;
const MAX_CHUNKS: u32 = 65536;
const MAX_MANIFEST: u64 = 4 * 1024 * 1024;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkspaceReceiveLimits {
    pub chunk_bytes: u64,
    pub max_chunks: u32,
    pub manifest: WorkspaceManifestLimits,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceiveBlob {
    pub ordinal: u64,
    pub hash: [u8; 32],
    pub bytes: u64,
    pub reuse: bool,
    pub chunks: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceReceivePlan {
    pub snapshot: WorkspaceSnapshot,
    pub snapshot_id: String,
    pub digest: [u8; 32],
    pub limits: WorkspaceReceiveLimits,
    pub logical_bytes: u64,
    pub receive_bytes: u64,
    pub chunks: u64,
    pub blobs: Vec<ReceiveBlob>,
    pub created_ms: u64,
}
/// Host-facing wire offer inputs. Plan identity and manifest bytes are
/// verified locally; this descriptor grants no permission to export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceReceiveOffer {
    pub plan: WorkspaceReceivePlan,
    pub manifest_bytes: u64,
    pub manifest_chunks: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReceiveOutcome {
    Receiving,
    VerifiedLocal,
    Cancelled,
}
/// No Debug or serialization of the payload.
pub struct ReceiveChunk {
    pub ordinal: u64,
    pub index: u64,
    pub offset: u64,
    pub hash: [u8; 32],
    bytes: Vec<u8>,
}
impl ReceiveChunk {
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceiveProgress {
    pub plan: WorkspaceReceivePlan,
    pub outcome: ReceiveOutcome,
    pub received_chunks: u64,
    pub received_bytes: u64,
    /// Missing (representative manifest ordinal, zero-based chunk index).
    pub missing: Vec<(u64, u64)>,
}
/// The directory contains only newly created copies, no mutable hardlinks or
/// shared live files. It is an ephemeral lab snapshot, not an execution
/// sandbox, durable pathname, or grant. Drop cleanup is best effort.
pub struct MaterializedWorkspace {
    directory: tempfile::TempDir,
    pub snapshot: WorkspaceSnapshot,
    pub plan_digest: [u8; 32],
    pub logical_bytes: u64,
    pub file_count: u64,
}
impl MaterializedWorkspace {
    pub fn path(&self) -> &Path {
        self.directory.path()
    }
    pub fn close(self) -> Result<()> {
        self.directory.close()?;
        Ok(())
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct ChunkRef {
    ordinal: u64,
    index: u64,
    id: String,
    hash: [u8; 32],
    bytes: u64,
    at: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct State {
    owner: String,
    manifest: VerifiedWorkspaceManifest,
    plan: WorkspaceReceivePlan,
    chunks: Vec<ChunkRef>,
    end: Option<(ReceiveOutcome, [u8; 32], u64)>,
}
fn check(s: &SnapshotDraft, limits: WorkspaceReceiveLimits, now: u64) -> Result<()> {
    if !valid_id(&s.id)
        || !valid_id(&s.revision)
        || !valid_id(&s.node.id)
        || !valid_id(&s.work_ref)
        || s.node.epoch == 0
        || !valid_hash(&s.policy_hash)
        || s.acquired_ms > now
        || s.expires_ms <= now
        || !(1..=MAX_CHUNK).contains(&limits.chunk_bytes)
        || !(1..=MAX_CHUNKS).contains(&limits.max_chunks)
        || !(1..=4096).contains(&limits.manifest.max_files)
        || limits.manifest.max_file_bytes == 0
        || limits.manifest.max_total_bytes == 0
    {
        return Err(StoreError::SyncTransition);
    }
    Ok(())
}
async fn source_on(
    tx: &mut Transaction<'_, Sqlite>,
    uid: u32,
    p: &ProjectId,
    s: &SnapshotDraft,
    root: &WorkspaceRootFence,
    limits: WorkspaceReceiveLimits,
    now: u64,
) -> Result<(String, VerifiedWorkspaceManifest)> {
    check(s, limits, now)?;
    let owner = root_on(tx, uid, p, &s.workspace, root, now).await?;
    let at = int(now)?;
    let exact:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM workspace_snapshot_lease s JOIN node_identity_epoch n ON n.owner_id=s.owner_id AND n.node_id=s.node_id AND n.epoch=s.epoch WHERE s.owner_id=?1 AND s.snapshot_id=?2 AND s.workspace_id=?3 AND s.revision_id=?4 AND s.node_id=?5 AND s.epoch=?6 AND s.work_ref=?7 AND s.policy_hash=?8 AND s.bytes=?9 AND s.acquired_ms=?10 AND s.expires_ms=?11 AND s.released_ms IS NULL AND s.acquired_ms<=?12 AND s.expires_ms>?12 AND n.revoked_ms IS NULL AND n.paired_ms<=s.acquired_ms AND n.expires_ms>=s.expires_ms)")
        .bind(&owner).bind(&s.id).bind(s.workspace.as_str()).bind(&s.revision).bind(&s.node.id).bind(int(s.node.epoch)?).bind(&s.work_ref).bind(s.policy_hash.as_slice()).bind(int(s.bytes)?).bind(int(s.acquired_ms)?).bind(int(s.expires_ms)?).bind(at).fetch_one(&mut **tx).await?;
    if exact != 1 {
        return Err(StoreError::SyncTransition);
    }
    let manifest = load_on(
        tx,
        &owner,
        p,
        &s.workspace,
        &s.revision,
        root,
        now,
        limits.manifest,
    )
    .await?;
    if manifest.total_bytes != s.bytes {
        return Err(StoreError::SyncTransition);
    }
    Ok((owner, manifest))
}
fn field(h: &mut Sha256, s: &str) {
    h.update((s.len() as u64).to_be_bytes());
    h.update(s.as_bytes());
}
fn count(bytes: u64, chunk: u64) -> u64 {
    if bytes == 0 {
        0
    } else {
        1 + (bytes - 1) / chunk
    }
}
fn slot(b: &ReceiveBlob, chunk: u64, index: u64) -> Result<(u64, u64)> {
    if b.reuse || index >= b.chunks {
        return Err(StoreError::SyncTransition);
    }
    let offset = index.checked_mul(chunk).ok_or(StoreError::IntegerRange)?;
    let bytes = b
        .bytes
        .checked_sub(offset)
        .ok_or(StoreError::Integrity)?
        .min(chunk);
    if bytes == 0 {
        return Err(StoreError::Integrity);
    }
    Ok((offset, bytes))
}
fn make_plan(
    owner: &str,
    p: &ProjectId,
    s: &SnapshotDraft,
    root: &WorkspaceRootFence,
    m: &VerifiedWorkspaceManifest,
    reuse: &BTreeSet<u64>,
    limits: WorkspaceReceiveLimits,
    created: u64,
) -> Result<WorkspaceReceivePlan> {
    let mut seen = BTreeMap::new();
    let mut blobs = Vec::new();
    let mut chunks = 0u64;
    let mut receive_bytes = 0u64;
    let mut selected = BTreeSet::new();
    for (i, f) in m.files.iter().enumerate() {
        let ordinal = i as u64 + 1;
        if let Some(old) = seen.insert(f.sha256, f.bytes) {
            if old != f.bytes {
                return Err(StoreError::Integrity);
            }
            continue;
        }
        let reuse_blob = reuse.contains(&ordinal);
        let n = if reuse_blob {
            selected.insert(ordinal);
            0
        } else {
            count(f.bytes, limits.chunk_bytes)
        };
        chunks = chunks.checked_add(n).ok_or(StoreError::IntegerRange)?;
        if !reuse_blob {
            receive_bytes = receive_bytes
                .checked_add(f.bytes)
                .ok_or(StoreError::IntegerRange)?;
        }
        if chunks > u64::from(limits.max_chunks) {
            return Err(StoreError::SyncTransition);
        }
        blobs.push(ReceiveBlob {
            ordinal,
            hash: f.sha256,
            bytes: f.bytes,
            reuse: reuse_blob,
            chunks: n,
        });
    }
    if &selected != reuse {
        return Err(StoreError::SyncTransition);
    }
    let mut h = Sha256::new();
    h.update(b"rust-ai/workspace-receive/v1");
    for t in [
        owner,
        p.as_str(),
        s.workspace.as_str(),
        s.revision.as_str(),
        s.id.as_str(),
        s.node.id.as_str(),
        s.work_ref.as_str(),
        root.root_id.as_str(),
    ] {
        field(&mut h, t);
    }
    for n in [
        s.node.epoch,
        s.bytes,
        s.acquired_ms,
        s.expires_ms,
        root.revision,
        limits.chunk_bytes,
        u64::from(limits.max_chunks),
        u64::from(limits.manifest.max_files),
        limits.manifest.max_file_bytes,
        limits.manifest.max_total_bytes,
        created,
        blobs.len() as u64,
        chunks,
        receive_bytes,
    ] {
        h.update(n.to_be_bytes());
    }
    for v in [
        s.policy_hash,
        root.identity_hash,
        root.policy_hash,
        m.snapshot.manifest_hash,
    ] {
        h.update(v);
    }
    for b in &blobs {
        h.update(b.ordinal.to_be_bytes());
        h.update(b.hash);
        h.update(b.bytes.to_be_bytes());
        h.update([u8::from(b.reuse)]);
        h.update(b.chunks.to_be_bytes());
    }
    Ok(WorkspaceReceivePlan {
        snapshot: m.snapshot.clone(),
        snapshot_id: s.id.clone(),
        digest: h.finalize().into(),
        limits,
        logical_bytes: m.total_bytes,
        receive_bytes,
        chunks,
        blobs,
        created_ms: created,
    })
}
fn chunk_id(owner: &str, s: &SnapshotDraft, plan: [u8; 32], ordinal: u64, index: u64) -> String {
    let mut h = Sha256::new();
    h.update(b"rust-ai/workspace-chunk-ref/v1");
    field(&mut h, owner);
    field(&mut h, &s.id);
    h.update(plan);
    h.update(ordinal.to_be_bytes());
    h.update(index.to_be_bytes());
    format!("rx-{:x}", h.finalize())
}
fn blob<'a>(plan: &'a WorkspaceReceivePlan, ordinal: u64) -> Result<&'a ReceiveBlob> {
    plan.blobs
        .binary_search_by_key(&ordinal, |b| b.ordinal)
        .ok()
        .and_then(|i| plan.blobs.get(i))
        .ok_or(StoreError::SyncTransition)
}
fn file(m: &VerifiedWorkspaceManifest, ordinal: u64) -> Result<&crate::WorkspaceFile> {
    let i = ordinal.checked_sub(1).ok_or(StoreError::Integrity)?;
    m.files
        .get(usize::try_from(i).map_err(|_| StoreError::IntegerRange)?)
        .ok_or(StoreError::Integrity)
}
type PlanRow = (
    String,
    String,
    String,
    String,
    i64,
    Vec<u8>,
    Vec<u8>,
    i64,
    i64,
    i64,
    i64,
    i64,
    i64,
    i64,
    i64,
    i64,
);
async fn state_on(
    tx: &mut Transaction<'_, Sqlite>,
    uid: u32,
    p: &ProjectId,
    s: &SnapshotDraft,
    root: &WorkspaceRootFence,
    limits: WorkspaceReceiveLimits,
    expected: [u8; 32],
    now: u64,
) -> Result<State> {
    let (owner, m) = source_on(tx, uid, p, s, root, limits, now).await?;
    let row:Option<PlanRow>=sqlx::query_as("SELECT project_id,workspace_id,revision_id,root_id,root_revision,manifest_hash,plan_hash,chunk_bytes,max_chunks,max_files,max_file_bytes,max_total_bytes,blob_count,chunk_count,receive_bytes,created_ms FROM workspace_receive_plan WHERE owner_id=? AND snapshot_id=?")
        .bind(&owner).bind(&s.id).fetch_optional(&mut **tx).await?;
    let (
        project,
        workspace,
        revision,
        root_id,
        root_rev,
        manifest_hash,
        hash,
        chunk,
        max_chunks,
        max_files,
        max_file,
        max_total,
        blobs,
        chunks,
        receive,
        created,
    ) = row.ok_or(StoreError::SyncTransition)?;
    if project != p.as_str()
        || workspace != s.workspace.as_str()
        || revision != s.revision
        || root_id != root.root_id
        || uint(root_rev)? != root.revision
        || decode_hash(manifest_hash)? != m.snapshot.manifest_hash
        || decode_hash(hash)? != expected
        || uint(chunk)? != limits.chunk_bytes
        || uint(max_chunks)? != u64::from(limits.max_chunks)
        || uint(max_files)? != u64::from(limits.manifest.max_files)
        || uint(max_file)? != limits.manifest.max_file_bytes
        || uint(max_total)? != limits.manifest.max_total_bytes
        || created > int(now)?
    {
        return Err(StoreError::SyncTransition);
    }
    let rows:Vec<(i64,Vec<u8>,i64,i64,i64)>=sqlx::query_as("SELECT file_ordinal,file_hash,bytes,reuse,chunk_count FROM workspace_receive_blob WHERE owner_id=? AND snapshot_id=? ORDER BY file_ordinal LIMIT 4097")
        .bind(&owner).bind(&s.id).fetch_all(&mut **tx).await?;
    if rows.len() > 4096 || rows.len() as i64 != blobs {
        return Err(StoreError::Integrity);
    }
    let mut stored = Vec::with_capacity(rows.len());
    let mut reused = BTreeSet::new();
    for (ordinal, hash, bytes, reuse, n) in rows {
        if !matches!(reuse, 0 | 1) {
            return Err(StoreError::Integrity);
        }
        let ordinal = uint(ordinal)?;
        if reuse == 1 {
            reused.insert(ordinal);
        }
        stored.push(ReceiveBlob {
            ordinal,
            hash: decode_hash(hash)?,
            bytes: uint(bytes)?,
            reuse: reuse == 1,
            chunks: uint(n)?,
        });
    }
    let plan = make_plan(&owner, p, s, root, &m, &reused, limits, uint(created)?)?;
    if plan.digest != expected
        || plan.blobs != stored
        || plan.chunks != uint(chunks)?
        || plan.receive_bytes != uint(receive)?
    {
        return Err(StoreError::Integrity);
    }
    let rows:Vec<(i64,i64,String,Vec<u8>,i64,i64)>=sqlx::query_as("SELECT file_ordinal,chunk_no,chunk_ref,chunk_hash,bytes,recorded_ms FROM workspace_receive_chunk WHERE owner_id=? AND snapshot_id=? ORDER BY file_ordinal,chunk_no LIMIT ?")
        .bind(&owner).bind(&s.id).bind(i64::from(limits.max_chunks)+1).fetch_all(&mut **tx).await?;
    if rows.len() as u64 > plan.chunks {
        return Err(StoreError::Integrity);
    }
    let mut chunks = Vec::with_capacity(rows.len());
    for (ordinal, index, id, hash, bytes, at) in rows {
        let ordinal = uint(ordinal)?;
        let index = uint(index)?;
        let bytes = uint(bytes)?;
        let at = uint(at)?;
        let (_, expected_bytes) = slot(blob(&plan, ordinal)?, limits.chunk_bytes, index)?;
        if expected_bytes != bytes
            || id != chunk_id(&owner, s, expected, ordinal, index)
            || at < plan.created_ms
            || at > now
        {
            return Err(StoreError::SyncTransition);
        }
        chunks.push(ChunkRef {
            ordinal,
            index,
            id,
            hash: decode_hash(hash)?,
            bytes,
            at,
        });
    }
    let end:Option<(String,Vec<u8>,Vec<u8>,i64)>=sqlx::query_as("SELECT outcome,plan_hash,evidence_hash,recorded_ms FROM workspace_receive_end WHERE owner_id=? AND snapshot_id=?").bind(&owner).bind(&s.id).fetch_optional(&mut **tx).await?;
    let end = if let Some((outcome, h, e, at)) = end {
        if decode_hash(h)? != expected
            || at > int(now)?
            || at < created
            || chunks.iter().any(|c| c.at > at as u64)
        {
            return Err(StoreError::SyncTransition);
        }
        Some((
            match outcome.as_str() {
                "verified_local" => ReceiveOutcome::VerifiedLocal,
                "cancelled" => ReceiveOutcome::Cancelled,
                _ => return Err(StoreError::Integrity),
            },
            decode_hash(e)?,
            uint(at)?,
        ))
    } else {
        None
    };
    if matches!(end, Some((ReceiveOutcome::VerifiedLocal, _, _)))
        && chunks.len() as u64 != plan.chunks
    {
        return Err(StoreError::Integrity);
    }
    Ok(State {
        owner,
        manifest: m,
        plan,
        chunks,
        end,
    })
}
fn progress(st: &State) -> Result<ReceiveProgress> {
    let present: BTreeSet<_> = st.chunks.iter().map(|c| (c.ordinal, c.index)).collect();
    if present.len() != st.chunks.len() {
        return Err(StoreError::Integrity);
    }
    let mut missing = Vec::new();
    let mut bytes = 0u64;
    for c in &st.chunks {
        bytes = bytes.checked_add(c.bytes).ok_or(StoreError::IntegerRange)?;
    }
    for b in &st.plan.blobs {
        for i in 0..b.chunks {
            if !present.contains(&(b.ordinal, i)) {
                missing.push((b.ordinal, i));
            }
        }
    }
    if missing.len() as u64 + st.chunks.len() as u64 != st.plan.chunks
        || bytes > st.plan.receive_bytes
    {
        return Err(StoreError::Integrity);
    }
    Ok(ReceiveProgress {
        plan: st.plan.clone(),
        outcome: st.end.map_or(ReceiveOutcome::Receiving, |e| e.0),
        received_chunks: st.chunks.len() as u64,
        received_bytes: bytes,
        missing,
    })
}
impl Instance {
    async fn receive_manifest_bytes(
        &self,
        uid: u32,
        p: &ProjectId,
        s: &SnapshotDraft,
        root: &WorkspaceRootFence,
        m: &VerifiedWorkspaceManifest,
    ) -> Result<Vec<u8>> {
        let bytes = self
            .read_cas_bytes(
                uid,
                &PreferenceScope::Workspace(s.workspace.clone()),
                &CasObject {
                    namespace: CasNamespace::Revision,
                    id: m.manifest.id.clone(),
                },
                m.manifest.hash,
                MAX_MANIFEST,
            )
            .await?;
        if bytes != encode(p, &s.workspace, &m.snapshot.head, root, &m.files)? {
            return Err(StoreError::SyncTransition);
        }
        Ok(bytes)
    }
    async fn verify_receive_manifest(
        &self,
        uid: u32,
        p: &ProjectId,
        s: &SnapshotDraft,
        root: &WorkspaceRootFence,
        m: &VerifiedWorkspaceManifest,
    ) -> Result<()> {
        self.receive_manifest_bytes(uid, p, s, root, m).await?;
        Ok(())
    }
    /// Export only descriptor metadata for a live exact receive plan. Host
    /// maps these fields to the negotiated wire profile and must reject a
    /// mismatched chunk size or grant; no network or new remote plan here.
    pub async fn describe_workspace_receive(
        &self,
        uid: u32,
        p: &ProjectId,
        s: &SnapshotDraft,
        root: &WorkspaceRootFence,
        limits: WorkspaceReceiveLimits,
        expected: [u8; 32],
        now: u64,
    ) -> Result<WorkspaceReceiveOffer> {
        let mut tx = self.pool.begin().await?;
        let st = state_on(&mut tx, uid, p, s, root, limits, expected, now).await?;
        if st.end.is_some() {
            return Err(StoreError::SyncTransition);
        }
        tx.commit().await?;
        let bytes = self
            .receive_manifest_bytes(uid, p, s, root, &st.manifest)
            .await?;
        let manifest_bytes = bytes.len() as u64;
        let manifest_chunks = count(manifest_bytes, limits.chunk_bytes);
        let mut tx = self.pool.begin().await?;
        if state_on(&mut tx, uid, p, s, root, limits, expected, now).await? != st {
            return Err(StoreError::SyncTransition);
        }
        tx.commit().await?;
        Ok(WorkspaceReceiveOffer {
            plan: st.plan,
            manifest_bytes,
            manifest_chunks,
        })
    }
    /// Ordinal zero is the exact canonical manifest, not an ordinary file
    /// or staged v38 chunk. Verify complete bytes before returning one part.
    /// No implicit share/permission or cross-database import.
    pub async fn read_workspace_receive_manifest_chunk(
        &self,
        uid: u32,
        p: &ProjectId,
        s: &SnapshotDraft,
        root: &WorkspaceRootFence,
        limits: WorkspaceReceiveLimits,
        expected: [u8; 32],
        index: u64,
        now: u64,
    ) -> Result<ReceiveChunk> {
        let mut tx = self.pool.begin().await?;
        let st = state_on(&mut tx, uid, p, s, root, limits, expected, now).await?;
        if st.end.is_some() {
            return Err(StoreError::SyncTransition);
        }
        tx.commit().await?;
        let bytes = self
            .receive_manifest_bytes(uid, p, s, root, &st.manifest)
            .await?;
        let offset = index
            .checked_mul(limits.chunk_bytes)
            .ok_or(StoreError::IntegerRange)?;
        if offset >= bytes.len() as u64 {
            return Err(StoreError::SyncTransition);
        }
        let end = offset
            .checked_add(limits.chunk_bytes)
            .ok_or(StoreError::IntegerRange)?
            .min(bytes.len() as u64);
        let data = bytes[usize::try_from(offset).map_err(|_| StoreError::IntegerRange)?
            ..usize::try_from(end).map_err(|_| StoreError::IntegerRange)?]
            .to_vec();
        let mut tx = self.pool.begin().await?;
        if state_on(&mut tx, uid, p, s, root, limits, expected, now).await? != st {
            return Err(StoreError::SyncTransition);
        }
        tx.commit().await?;
        Ok(ReceiveChunk {
            ordinal: 0,
            index,
            offset,
            hash: Sha256::digest(&data).into(),
            bytes: data,
        })
    }
    async fn verify_reuse(
        &self,
        uid: u32,
        s: &SnapshotDraft,
        m: &VerifiedWorkspaceManifest,
        plan: &WorkspaceReceivePlan,
    ) -> Result<()> {
        for b in &plan.blobs {
            if b.reuse {
                let f = file(m, b.ordinal)?;
                let verified = self
                    .verify_cas_blob(
                        uid,
                        &PreferenceScope::Workspace(s.workspace.clone()),
                        &CasObject {
                            namespace: CasNamespace::Artifact,
                            id: f.object_id.clone(),
                        },
                        f.sha256,
                        plan.limits.manifest.max_file_bytes,
                    )
                    .await?;
                if verified.bytes != b.bytes {
                    return Err(StoreError::SyncTransition);
                }
            }
        }
        Ok(())
    }
    /// Begin once per snapshot. Only explicit canonical representative
    /// ordinals may be reused, and their scoped local bytes must verify.
    /// The non-reused source files may be absent from the local physical CAS.
    pub async fn begin_workspace_receive(
        &mut self,
        uid: u32,
        p: &ProjectId,
        s: &SnapshotDraft,
        root: &WorkspaceRootFence,
        reuse_ordinals: &[u64],
        limits: WorkspaceReceiveLimits,
        now: u64,
    ) -> Result<WorkspaceReceivePlan> {
        check(s, limits, now)?;
        if reuse_ordinals.len() > 4096 {
            return Err(StoreError::SyncTransition);
        }
        let reuse: BTreeSet<_> = reuse_ordinals.iter().copied().collect();
        if reuse.len() != reuse_ordinals.len() {
            return Err(StoreError::SyncTransition);
        }
        let mut tx = self.pool.begin().await?;
        let (owner, m) = source_on(&mut tx, uid, p, s, root, limits, now).await?;
        let plan = make_plan(&owner, p, s, root, &m, &reuse, limits, now)?;
        tx.commit().await?;
        self.verify_receive_manifest(uid, p, s, root, &m).await?;
        self.verify_reuse(uid, s, &m, &plan).await?;
        let mut tx = self.pool.begin().await?;
        if source_on(&mut tx, uid, p, s, root, limits, now).await? != (owner.clone(), m.clone()) {
            return Err(StoreError::SyncTransition);
        }
        for b in &plan.blobs {
            sqlx::query("INSERT INTO workspace_receive_blob VALUES(?,?,?,?,?,?,?,?,?)")
                .bind(&owner)
                .bind(&s.id)
                .bind(s.workspace.as_str())
                .bind(&s.revision)
                .bind(int(b.ordinal)?)
                .bind(b.hash.as_slice())
                .bind(int(b.bytes)?)
                .bind(i64::from(b.reuse))
                .bind(int(b.chunks)?)
                .execute(&mut *tx)
                .await?;
        }
        sqlx::query(
            "INSERT INTO workspace_receive_plan VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        )
        .bind(&owner)
        .bind(&s.id)
        .bind(p.as_str())
        .bind(s.workspace.as_str())
        .bind(&s.revision)
        .bind(&root.root_id)
        .bind(int(root.revision)?)
        .bind(m.snapshot.manifest_hash.as_slice())
        .bind(plan.digest.as_slice())
        .bind(int(limits.chunk_bytes)?)
        .bind(i64::from(limits.max_chunks))
        .bind(i64::from(limits.manifest.max_files))
        .bind(int(limits.manifest.max_file_bytes)?)
        .bind(int(limits.manifest.max_total_bytes)?)
        .bind(int(plan.blobs.len() as u64)?)
        .bind(int(plan.chunks)?)
        .bind(int(plan.receive_bytes)?)
        .bind(int(now)?)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(plan)
    }
    /// Read one source chunk without returning any bytes before verifying the
    /// full file hash. Rehashing the source per chunk is deliberately a lab
    /// baseline, not a measured efficient wire implementation.
    pub async fn read_workspace_receive_chunk(
        &self,
        uid: u32,
        p: &ProjectId,
        s: &SnapshotDraft,
        root: &WorkspaceRootFence,
        limits: WorkspaceReceiveLimits,
        expected: [u8; 32],
        ordinal: u64,
        index: u64,
        now: u64,
    ) -> Result<ReceiveChunk> {
        let mut tx = self.pool.begin().await?;
        let st = state_on(&mut tx, uid, p, s, root, limits, expected, now).await?;
        if st.end.is_some() {
            return Err(StoreError::SyncTransition);
        }
        let b = blob(&st.plan, ordinal)?;
        let (offset, len) = slot(b, limits.chunk_bytes, index)?;
        let f = file(&st.manifest, ordinal)?.clone();
        tx.commit().await?;
        let (_, bytes) = self
            .inspect_verified_cas_blob(
                uid,
                &PreferenceScope::Workspace(s.workspace.clone()),
                &CasObject {
                    namespace: CasNamespace::Artifact,
                    id: f.object_id,
                },
                f.sha256,
                limits.manifest.max_file_bytes,
                |input| {
                    input.seek(SeekFrom::Start(offset))?;
                    let mut out =
                        vec![0; usize::try_from(len).map_err(|_| StoreError::IntegerRange)?];
                    input.read_exact(&mut out)?;
                    Ok(out)
                },
            )
            .await?;
        let mut tx = self.pool.begin().await?;
        if state_on(&mut tx, uid, p, s, root, limits, expected, now).await? != st {
            return Err(StoreError::SyncTransition);
        }
        tx.commit().await?;
        let hash = Sha256::digest(&bytes).into();
        Ok(ReceiveChunk {
            ordinal,
            index,
            offset,
            hash,
            bytes,
        })
    }
    /// Stage a chunk under an exact plan. Out-of-order delivery is accepted;
    /// replay of the same bytes is a no-op, conflicting replay fails closed.
    pub async fn stage_workspace_receive_chunk(
        &mut self,
        uid: u32,
        p: &ProjectId,
        s: &SnapshotDraft,
        root: &WorkspaceRootFence,
        limits: WorkspaceReceiveLimits,
        expected: [u8; 32],
        ordinal: u64,
        index: u64,
        expected_chunk: [u8; 32],
        bytes: &[u8],
        now: u64,
        cas_limits: CasPhysicalLimits,
    ) -> Result<bool> {
        if bytes.is_empty()
            || bytes.len() as u64 > MAX_CHUNK
            || !valid_hash(&expected_chunk)
            || <[u8; 32]>::from(Sha256::digest(bytes)) != expected_chunk
        {
            return Err(StoreError::SyncTransition);
        }
        let mut tx = self.pool.begin().await?;
        let st = state_on(&mut tx, uid, p, s, root, limits, expected, now).await?;
        if st.end.is_some() {
            return Err(StoreError::SyncTransition);
        }
        let (_, len) = slot(blob(&st.plan, ordinal)?, limits.chunk_bytes, index)?;
        if len != bytes.len() as u64 {
            return Err(StoreError::SyncTransition);
        }
        let id = chunk_id(&st.owner, s, expected, ordinal, index);
        let scope = PreferenceScope::Workspace(s.workspace.clone());
        let object = CasObject {
            namespace: CasNamespace::Artifact,
            id: id.clone(),
        };
        if let Some(c) = st
            .chunks
            .iter()
            .find(|c| c.ordinal == ordinal && c.index == index)
        {
            if c.hash != expected_chunk || c.bytes != len || c.id != id {
                return Err(StoreError::SyncTransition);
            }
            tx.commit().await?;
            if self
                .read_cas_bytes(uid, &scope, &object, expected_chunk, len)
                .await?
                != bytes
            {
                return Err(StoreError::SyncTransition);
            }
            return Ok(false);
        }
        let exists:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM cas_ref WHERE owner_id=? AND scope_kind=1 AND scope_id=? AND namespace='artifact' AND object_id=?)")
            .bind(&st.owner).bind(s.workspace.as_str()).bind(&id).fetch_one(&mut *tx).await?;
        if exists != 0 {
            return Err(StoreError::SyncTransition);
        }
        put_physical_ref_on(
            &self.directory,
            &mut tx,
            &st.owner,
            &scope,
            &object,
            VerifiedBlob {
                hash: expected_chunk,
                bytes: len,
            },
            now,
            false,
            cas_limits,
            bytes,
            |_| true,
            |_| Ok(()),
        )
        .await?;
        sqlx::query("INSERT INTO workspace_receive_chunk(owner_id,snapshot_id,file_ordinal,workspace_id,chunk_no,chunk_ref,chunk_hash,bytes,recorded_ms) VALUES(?,?,?,?,?,?,?,?,?)")
            .bind(&st.owner).bind(&s.id).bind(int(ordinal)?).bind(s.workspace.as_str()).bind(int(index)?).bind(&id).bind(expected_chunk.as_slice()).bind(int(len)?).bind(int(now)?).execute(&mut *tx).await?;
        tx.commit()
            .await
            .map_err(|_| StoreError::CasMetadataCommitUnknown)?;
        Ok(true)
    }
    /// Recover immutable plan parameters by exact live snapshot/root after
    /// reopening, without relying on an in-memory digest or limits.
    /// Returned progress is still subject to the same physical rechecks.
    pub async fn load_workspace_receive(
        &self,
        uid: u32,
        p: &ProjectId,
        s: &SnapshotDraft,
        root: &WorkspaceRootFence,
        now: u64,
    ) -> Result<ReceiveProgress> {
        let mut tx = self.pool.begin().await?;
        let owner = root_on(&mut tx, uid, p, &s.workspace, root, now).await?;
        let row:Option<(Vec<u8>,i64,i64,i64,i64,i64)>=sqlx::query_as("SELECT plan_hash,chunk_bytes,max_chunks,max_files,max_file_bytes,max_total_bytes FROM workspace_receive_plan WHERE owner_id=? AND project_id=? AND snapshot_id=? AND workspace_id=? AND revision_id=?")
            .bind(&owner).bind(p.as_str()).bind(&s.id).bind(s.workspace.as_str()).bind(&s.revision).fetch_optional(&mut *tx).await?;
        let (hash, chunk, chunks, files, file, total) = row.ok_or(StoreError::SyncTransition)?;
        let limits = WorkspaceReceiveLimits {
            chunk_bytes: uint(chunk)?,
            max_chunks: u32::try_from(chunks).map_err(|_| StoreError::Integrity)?,
            manifest: WorkspaceManifestLimits {
                max_files: u32::try_from(files).map_err(|_| StoreError::Integrity)?,
                max_file_bytes: uint(file)?,
                max_total_bytes: uint(total)?,
            },
        };
        tx.commit().await?;
        self.resume_workspace_receive(uid, p, s, root, limits, decode_hash(hash)?, now)
            .await
    }
    /// Resume view rehashes retained chunks and explicit reuse sources.
    /// Never calls damaged chunks complete or silently replaces them.
    pub async fn resume_workspace_receive(
        &self,
        uid: u32,
        p: &ProjectId,
        s: &SnapshotDraft,
        root: &WorkspaceRootFence,
        limits: WorkspaceReceiveLimits,
        expected: [u8; 32],
        now: u64,
    ) -> Result<ReceiveProgress> {
        let mut tx = self.pool.begin().await?;
        let st = state_on(&mut tx, uid, p, s, root, limits, expected, now).await?;
        tx.commit().await?;
        if matches!(st.end, Some((ReceiveOutcome::Cancelled, _, _))) {
            return Ok(progress(&st)?);
        }
        self.verify_receive_manifest(uid, p, s, root, &st.manifest)
            .await?;
        self.verify_reuse(uid, s, &st.manifest, &st.plan).await?;
        let scope = PreferenceScope::Workspace(s.workspace.clone());
        for c in &st.chunks {
            let v = self
                .verify_cas_blob(
                    uid,
                    &scope,
                    &CasObject {
                        namespace: CasNamespace::Artifact,
                        id: c.id.clone(),
                    },
                    c.hash,
                    c.bytes,
                )
                .await?;
            if v.bytes != c.bytes {
                return Err(StoreError::SyncTransition);
            }
        }
        let mut tx = self.pool.begin().await?;
        if state_on(&mut tx, uid, p, s, root, limits, expected, now).await? != st {
            return Err(StoreError::SyncTransition);
        }
        tx.commit().await?;
        progress(&st)
    }
    /// Terminal cancellation metadata, allowed even for expired/revoked
    /// snapshots. Does not release the snapshot or delete retained bytes.
    pub async fn cancel_workspace_receive(
        &mut self,
        uid: u32,
        p: &ProjectId,
        snapshot_id: &str,
        expected: [u8; 32],
        evidence: [u8; 32],
        now: u64,
    ) -> Result<()> {
        if !valid_id(snapshot_id) || !valid_hash(&expected) || !valid_hash(&evidence) {
            return Err(StoreError::SyncTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Project(p.clone())).await?;
        let n=sqlx::query("INSERT INTO workspace_receive_end(owner_id,snapshot_id,outcome,plan_hash,evidence_hash,recorded_ms) SELECT owner_id,snapshot_id,'cancelled',plan_hash,?1,?2 FROM workspace_receive_plan WHERE owner_id=?3 AND project_id=?4 AND snapshot_id=?5 AND plan_hash=?6")
            .bind(evidence.as_slice()).bind(int(now)?).bind(&owner).bind(p.as_str()).bind(snapshot_id).bind(expected.as_slice()).execute(&mut *tx).await?.rows_affected();
        if n != 1 {
            return Err(StoreError::SyncTransition);
        }
        tx.commit().await?;
        Ok(())
    }
    /// Assemble every file to a newly created private directory. No path is
    /// returned until full-file SHA-256, exact manifest and scope/lease checks
    /// pass. VerifiedLocal is NOT a v25 verified remote transfer receipt.
    /// A completed journal may be rematerialized while its lease is valid.
    pub async fn materialize_workspace_receive(
        &mut self,
        uid: u32,
        p: &ProjectId,
        s: &SnapshotDraft,
        root: &WorkspaceRootFence,
        limits: WorkspaceReceiveLimits,
        expected: [u8; 32],
        now: u64,
    ) -> Result<MaterializedWorkspace> {
        let mut tx = self.pool.begin().await?;
        let st = state_on(&mut tx, uid, p, s, root, limits, expected, now).await?;
        tx.commit().await?;
        let status = progress(&st)?;
        if status.outcome == ReceiveOutcome::Cancelled
            || !status.missing.is_empty()
            || status.received_bytes != st.plan.receive_bytes
        {
            return Err(StoreError::SyncTransition);
        }
        self.verify_receive_manifest(uid, p, s, root, &st.manifest)
            .await?;
        self.verify_reuse(uid, s, &st.manifest, &st.plan).await?;
        private_directory(&self.directory)?;
        let mut staging = tempfile::Builder::new();
        staging.prefix("snapshot-");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            staging.permissions(fs::Permissions::from_mode(0o700));
        }
        let directory = staging.tempdir_in(&self.directory)?;
        private_directory(directory.path())?;
        let by_hash: BTreeMap<_, _> = st.plan.blobs.iter().map(|b| (b.hash, b)).collect();
        let chunks: BTreeMap<_, _> = st
            .chunks
            .iter()
            .map(|c| ((c.ordinal, c.index), c))
            .collect();
        let scope = PreferenceScope::Workspace(s.workspace.clone());
        for f in &st.manifest.files {
            // Manifest parser already validates every path and prefix. All
            // output paths are derived inside this newly owned directory.
            let destination = directory.path().join(&f.path);
            let parent = destination.parent().ok_or(StoreError::UnsafePath)?;
            let mut parents = fs::DirBuilder::new();
            parents.recursive(true);
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
                parents.mode(0o700);
                options.mode(0o600);
            }
            parents.create(parent)?;
            let mut out = options.open(&destination)?;
            let b = by_hash.get(&f.sha256).ok_or(StoreError::Integrity)?;
            if b.reuse {
                let source = file(&st.manifest, b.ordinal)?;
                let (_, copied) = self
                    .inspect_verified_cas_blob(
                        uid,
                        &scope,
                        &CasObject {
                            namespace: CasNamespace::Artifact,
                            id: source.object_id.clone(),
                        },
                        b.hash,
                        limits.manifest.max_file_bytes,
                        |input| Ok(io::copy(input, &mut out)?),
                    )
                    .await?;
                if copied != f.bytes {
                    return Err(StoreError::SyncTransition);
                }
            } else {
                for i in 0..b.chunks {
                    let c = chunks.get(&(b.ordinal, i)).ok_or(StoreError::Integrity)?;
                    let bytes = self
                        .read_cas_bytes(
                            uid,
                            &scope,
                            &CasObject {
                                namespace: CasNamespace::Artifact,
                                id: c.id.clone(),
                            },
                            c.hash,
                            c.bytes,
                        )
                        .await?;
                    if bytes.len() as u64 != c.bytes {
                        return Err(StoreError::SyncTransition);
                    }
                    out.write_all(&bytes)?;
                }
            }
            out.sync_all()?;
            drop(out);
            let mut read = File::open(&destination)?;
            let mut hash = Sha256::new();
            let mut total = 0u64;
            let mut buf = [0u8; 65536];
            loop {
                let n = read.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                total = total
                    .checked_add(n as u64)
                    .ok_or(StoreError::IntegerRange)?;
                if total > f.bytes {
                    return Err(StoreError::SyncTransition);
                }
                hash.update(&buf[..n]);
            }
            if total != f.bytes || <[u8; 32]>::from(hash.finalize()) != f.sha256 {
                return Err(StoreError::SyncTransition);
            }
            // Preserve only the explicit executable bit on Unix. Windows
            // cannot represent that Unix permission; fail closed if requested.
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(
                    &destination,
                    fs::Permissions::from_mode(if f.executable { 0o700 } else { 0o600 }),
                )?;
            }
            #[cfg(not(unix))]
            if f.executable {
                return Err(StoreError::SyncTransition);
            }
        }
        let mut tx = self.pool.begin().await?;
        if state_on(&mut tx, uid, p, s, root, limits, expected, now).await? != st {
            return Err(StoreError::SyncTransition);
        }
        let mut h = Sha256::new();
        h.update(b"rust-ai/workspace-local-assembly/v1");
        h.update(expected);
        h.update(st.manifest.snapshot.manifest_hash);
        for c in &st.chunks {
            h.update(c.ordinal.to_be_bytes());
            h.update(c.index.to_be_bytes());
            h.update(c.hash);
            h.update(c.bytes.to_be_bytes());
        }
        let evidence: [u8; 32] = h.finalize().into();
        if let Some((outcome, old, _)) = st.end {
            if outcome != ReceiveOutcome::VerifiedLocal || old != evidence {
                return Err(StoreError::SyncTransition);
            }
        } else {
            sqlx::query("INSERT INTO workspace_receive_end VALUES(?,?,'verified_local',?,?,?)")
                .bind(&st.owner)
                .bind(&s.id)
                .bind(expected.as_slice())
                .bind(evidence.as_slice())
                .bind(int(now)?)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(MaterializedWorkspace {
            directory,
            snapshot: st.manifest.snapshot,
            plan_digest: expected,
            logical_bytes: st.plan.logical_bytes,
            file_count: st.manifest.files.len() as u64,
        })
    }
}
