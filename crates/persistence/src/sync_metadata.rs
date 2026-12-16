//! Offline roots, delta/snapshot leases and patch review metadata.
//! Never resolves paths, transfers bytes, grants access or applies a patch.
use crate::cas_metadata::{decode_hash, valid_hash, valid_id};
use crate::scheduled_jobs::{int, owner, uint};
use crate::{Instance, NodeKey, PreferenceScope, ResourceKind, ResourceReservation, Result, ScheduleArtifact, StoreError, WorkspaceSnapshot};
use ai_domain::{ProjectId, WorkspaceId};
use sqlx::{Sqlite, Transaction};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootDraft {
    pub id: String,
    pub identity_hash: [u8; 32],
    pub policy_hash: [u8; 32],
    pub review_ref: String,
    pub retired: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootRecord {
    pub id: String,
    pub revision: u64,
    pub identity_hash: [u8; 32],
    pub policy_hash: [u8; 32],
    pub retired: bool,
    pub recorded_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootPage {
    pub records: Vec<RootRecord>,
    pub next: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeltaDraft {
    pub id: String,
    pub base: String,
    pub target: String,
    pub manifest: ScheduleArtifact,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotDraft {
    pub id: String,
    pub workspace: WorkspaceId,
    pub revision: String,
    pub node: NodeKey,
    pub work_ref: String,
    pub policy_hash: [u8; 32],
    pub bytes: u64,
    pub acquired_ms: u64,
    pub expires_ms: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferStatus {
    Verified,
    Failed,
    Unknown,
}
impl TransferStatus {
    fn name(self) -> &'static str {
        match self {
            Self::Verified => "verified",
            Self::Failed => "failed",
            Self::Unknown => "unknown",
        }
    }
    fn parse(s: &str) -> Result<Self> {
        match s {
            "verified" => Ok(Self::Verified),
            "failed" => Ok(Self::Failed),
            "unknown" => Ok(Self::Unknown),
            _ => Err(StoreError::Integrity),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferDraft {
    pub id: String,
    pub manifest_hash: [u8; 32],
    pub bytes_received: u64,
    pub status: TransferStatus,
    pub evidence_hash: [u8; 32],
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotRecord {
    pub id: String,
    pub revision: String,
    pub node: NodeKey,
    pub bytes: u64,
    pub acquired_ms: u64,
    pub expires_ms: u64,
    pub released_ms: Option<u64>,
    pub transfer: Option<TransferStatus>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotPage {
    pub records: Vec<SnapshotRecord>,
    pub next: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchDraft {
    pub id: String,
    pub snapshot_id: String,
    pub base_revision: String,
    pub patch: ScheduleArtifact,
    pub precondition_hash: [u8; 32],
    pub postcondition_hash: [u8; 32],
    pub evidence_hash: [u8; 32],
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchDecision {
    Accepted,
    Rejected,
}
impl PatchDecision {
    fn name(self) -> &'static str {
        match self {
            Self::Accepted => "accepted",
            Self::Rejected => "rejected",
        }
    }
    fn parse(s: &str) -> Result<Self> {
        match s {
            "accepted" => Ok(Self::Accepted),
            "rejected" => Ok(Self::Rejected),
            _ => Err(StoreError::Integrity),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchReviewDraft {
    pub id: String,
    pub actor_ref: String,
    pub decision: PatchDecision,
    pub review_hash: [u8; 32],
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchState {
    Unreviewed,
    Rejected,
    Accepted,
    ApplyPending,
    ApplyUnknown,
    Applied,
    Conflict,
    Failed,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchRecord {
    pub id: String,
    pub base_revision: String,
    pub state: PatchState,
    pub result_revision: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchPage {
    pub records: Vec<PatchRecord>,
    pub next: Option<String>,
}
fn next(current: i64, expected: u64) -> Result<i64> {
    if current != int(expected)? {
        return Err(StoreError::SyncTransition);
    }
    current.checked_add(1).ok_or(StoreError::IntegerRange)
}
fn artifact(a: &ScheduleArtifact) -> bool {
    valid_id(&a.id) && valid_hash(&a.hash)
}
fn snapshot_ok(d: &SnapshotDraft) -> bool {
    valid_id(&d.id)
        && valid_id(&d.revision)
        && valid_id(&d.node.id)
        && d.node.epoch > 0
        && valid_id(&d.work_ref)
        && valid_hash(&d.policy_hash)
        && d.expires_ms > d.acquired_ms
}
async fn exact_snapshot(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    d: &SnapshotDraft,
) -> Result<()> {
    let n:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM workspace_snapshot_lease WHERE owner_id=? AND snapshot_id=? AND workspace_id=? AND revision_id=? AND node_id=? AND epoch=? AND work_ref=? AND policy_hash=? AND bytes=? AND acquired_ms=? AND expires_ms=? AND released_ms IS NULL)")
        .bind(owner).bind(&d.id).bind(d.workspace.as_str()).bind(&d.revision).bind(&d.node.id).bind(int(d.node.epoch)?).bind(&d.work_ref).bind(d.policy_hash.as_slice()).bind(int(d.bytes)?).bind(int(d.acquired_ms)?).bind(int(d.expires_ms)?).fetch_one(&mut **tx).await?;
    if n == 1 {
        Ok(())
    } else {
        Err(StoreError::SyncTransition)
    }
}
/// Shared F01 fence. Call inside the caller's transaction so the attempt
/// transition and snapshot observation cannot observe different DB states.
pub(super) async fn check_remote_agent_snapshot_on(
    tx: &mut Transaction<'_, Sqlite>, uid: u32, expected_owner: &str,
    head: &WorkspaceSnapshot, snapshot: &SnapshotDraft, transfer: &TransferDraft,
    reservation: &ResourceReservation, now: u64,
) -> Result<()> {
        if !snapshot_ok(snapshot)
            || snapshot.workspace.as_str() != head.workspace_id
            || snapshot.revision != head.head.id
            || snapshot.node != reservation.node
            || snapshot.work_ref != reservation.work_ref
            || reservation.kind != ResourceKind::Agent
            || reservation.bytes == 0
            || !valid_id(&reservation.id)
            || !valid_id(&reservation.domain)
            || reservation.inventory == 0
            || snapshot.acquired_ms > now
            || now >= snapshot.expires_ms
            || reservation.acquired_ms > now
            || now >= reservation.expires_ms
            || transfer.status != TransferStatus::Verified
            || transfer.manifest_hash != head.manifest_hash
            || transfer.bytes_received != snapshot.bytes
            || !valid_id(&transfer.id)
            || !valid_hash(&transfer.evidence_hash)
        {
            return Err(StoreError::SyncTransition);
        }
        let scope = PreferenceScope::Workspace(snapshot.workspace.clone());
        let owner_id = owner(tx, uid, &scope).await?;
        if owner_id != expected_owner {
            return Err(StoreError::SyncTransition);
        }
        if crate::revision_metadata::current_workspace_snapshot_on(tx, &owner_id, &scope)
            .await?.as_ref() != Some(head)
        {
            return Err(StoreError::SyncTransition);
        }
        exact_snapshot(tx, &owner_id, snapshot).await?;
        let at = int(now)?;
        let observed: i64 = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM workspace_transfer_receipt t
             JOIN workspace_snapshot_lease s USING(owner_id,snapshot_id)
             JOIN node_identity_epoch n ON n.owner_id=s.owner_id AND n.node_id=s.node_id AND n.epoch=s.epoch
             JOIN resource_lease r ON r.owner_id=s.owner_id AND r.node_id=s.node_id AND r.epoch=s.epoch AND r.work_ref=s.work_ref
             WHERE t.owner_id=?1 AND t.snapshot_id=?2 AND t.receipt_id=?3
             AND t.manifest_hash=?4 AND t.bytes_received=?5 AND t.evidence_hash=?6 AND t.status='verified'
             AND t.recorded_ms<=?7 AND s.released_ms IS NULL AND s.acquired_ms<=?7 AND ?7<s.expires_ms
             AND n.revoked_ms IS NULL AND n.paired_ms<=?7 AND ?7<n.expires_ms
             AND r.lease_id=?8 AND r.inventory_no=?9 AND r.domain_id=?10 AND r.kind='agent'
             AND r.bytes=?11 AND r.acquired_ms=?12 AND r.expires_ms=?13
             AND r.released_ms IS NULL AND r.acquired_ms<=?7 AND ?7<r.expires_ms)"
        )
        .bind(&owner_id).bind(&snapshot.id).bind(&transfer.id)
        .bind(transfer.manifest_hash.as_slice()).bind(int(transfer.bytes_received)?)
        .bind(transfer.evidence_hash.as_slice()).bind(at)
        .bind(&reservation.id).bind(int(reservation.inventory)?).bind(&reservation.domain)
        .bind(int(reservation.bytes)?).bind(int(reservation.acquired_ms)?).bind(int(reservation.expires_ms)?)
        .fetch_one(&mut **tx).await?;
        if observed != 1 {
            return Err(StoreError::SyncTransition);
        }
        Ok(())
}
pub(super) async fn release_snapshot_on(
    tx: &mut Transaction<'_, Sqlite>, owner: &str, d: &SnapshotDraft,
    evidence: [u8; 32], now: u64,
) -> Result<()> {
        if !snapshot_ok(d) || !valid_hash(&evidence) || now < d.acquired_ms {
            return Err(StoreError::SyncTransition);
        }
        exact_snapshot(tx, owner, d).await?;
        let n=sqlx::query("UPDATE workspace_snapshot_lease SET released_ms=?,release_evidence=? WHERE owner_id=? AND snapshot_id=? AND released_ms IS NULL")
            .bind(int(now)?).bind(evidence.as_slice()).bind(owner).bind(&d.id).execute(&mut **tx).await?.rows_affected();
        if n != 1 {
            return Err(StoreError::SyncTransition);
        }
    Ok(())
}
impl Instance {
    /// Append root identity/policy declaration. Retired IDs cannot be revived.
    pub async fn append_project_root(
        &mut self,
        uid: u32,
        project: &ProjectId,
        expected: u64,
        d: &RootDraft,
        now: u64,
    ) -> Result<u64> {
        if !valid_id(&d.id)
            || !valid_id(&d.review_ref)
            || !valid_hash(&d.identity_hash)
            || !valid_hash(&d.policy_hash)
        {
            return Err(StoreError::SyncTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Project(project.clone())).await?;
        let current:i64=sqlx::query_scalar("SELECT coalesce(max(revision_no),0) FROM project_root_revision WHERE owner_id=? AND project_id=? AND root_id=?").bind(&owner).bind(project.as_str()).bind(&d.id).fetch_one(&mut *tx).await?;
        let rev = next(current, expected)?;
        sqlx::query("INSERT INTO project_root_revision VALUES(?,?,?,?,?,?,?,?,?)")
            .bind(&owner)
            .bind(project.as_str())
            .bind(&d.id)
            .bind(rev)
            .bind(d.identity_hash.as_slice())
            .bind(d.policy_hash.as_slice())
            .bind(&d.review_ref)
            .bind(int(now)?)
            .bind(if d.retired { 1_i64 } else { 0_i64 })
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        uint(rev)
    }
    pub async fn list_project_roots(
        &self,
        uid: u32,
        project: &ProjectId,
        after: Option<&str>,
        limit: u32,
    ) -> Result<RootPage> {
        if !(1..=64).contains(&limit) || after.is_some_and(|s| !valid_id(s)) {
            return Err(StoreError::SyncTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Project(project.clone())).await?;
        let rows:Vec<(String,i64,Vec<u8>,Vec<u8>,i64,i64)>=sqlx::query_as("SELECT r.root_id,r.revision_no,r.root_identity_hash,r.policy_hash,r.retired,r.recorded_ms FROM project_root_revision r WHERE r.owner_id=? AND r.project_id=? AND r.root_id>? AND r.revision_no=(SELECT max(p.revision_no) FROM project_root_revision p WHERE p.owner_id=r.owner_id AND p.project_id=r.project_id AND p.root_id=r.root_id) ORDER BY r.root_id LIMIT ?").bind(&owner).bind(project.as_str()).bind(after.unwrap_or("")).bind(i64::from(limit)+1).fetch_all(&mut *tx).await?;
        let mut records = Vec::new();
        for (id, rev, identity, policy, retired, at) in rows {
            if !valid_id(&id) || rev <= 0 || !matches!(retired, 0 | 1) {
                return Err(StoreError::Integrity);
            }
            records.push(RootRecord {
                id,
                revision: uint(rev)?,
                identity_hash: decode_hash(identity)?,
                policy_hash: decode_hash(policy)?,
                retired: retired == 1,
                recorded_ms: uint(at)?,
            });
        }
        let next = if records.len() > limit as usize {
            let _ = records.pop();
            Some(records.last().ok_or(StoreError::Integrity)?.id.clone())
        } else {
            None
        };
        tx.commit().await?;
        Ok(RootPage { records, next })
    }
    pub async fn record_workspace_delta(
        &mut self,
        uid: u32,
        w: &WorkspaceId,
        d: &DeltaDraft,
        now: u64,
    ) -> Result<()> {
        if !valid_id(&d.id)
            || !valid_id(&d.base)
            || !valid_id(&d.target)
            || d.base == d.target
            || !artifact(&d.manifest)
        {
            return Err(StoreError::SyncTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Workspace(w.clone())).await?;
        sqlx::query("INSERT INTO workspace_delta(owner_id,workspace_id,delta_id,base_revision,target_revision,manifest_ref,manifest_hash,created_ms) VALUES(?,?,?,?,?,?,?,?)")
            .bind(&owner).bind(w.as_str()).bind(&d.id).bind(&d.base).bind(&d.target).bind(&d.manifest.id).bind(d.manifest.hash.as_slice()).bind(int(now)?).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }
    /// Logical lease only. It does not publish or transfer a snapshot.
    pub async fn record_snapshot_lease(&mut self, uid: u32, d: &SnapshotDraft) -> Result<()> {
        if !snapshot_ok(d) {
            return Err(StoreError::SyncTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(
            &mut tx,
            uid,
            &PreferenceScope::Workspace(d.workspace.clone()),
        )
        .await?;
        sqlx::query("INSERT INTO workspace_snapshot_lease(owner_id,snapshot_id,workspace_id,revision_id,node_id,epoch,work_ref,policy_hash,bytes,acquired_ms,expires_ms) VALUES(?,?,?,?,?,?,?,?,?,?,?)")
            .bind(&owner).bind(&d.id).bind(d.workspace.as_str()).bind(&d.revision).bind(&d.node.id).bind(int(d.node.epoch)?).bind(&d.work_ref).bind(d.policy_hash.as_slice()).bind(int(d.bytes)?).bind(int(d.acquired_ms)?).bind(int(d.expires_ms)?).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }
    /// Host-declared receipt, not cryptographic or physical verification.
    /// For verified, require full declared byte count as well as schema checks.
    pub async fn record_transfer_receipt(
        &mut self,
        uid: u32,
        d: &SnapshotDraft,
        r: &TransferDraft,
        now: u64,
    ) -> Result<()> {
        if !snapshot_ok(d)
            || !valid_id(&r.id)
            || !valid_hash(&r.manifest_hash)
            || !valid_hash(&r.evidence_hash)
            || r.bytes_received > d.bytes
            || (r.status == TransferStatus::Verified && r.bytes_received != d.bytes)
        {
            return Err(StoreError::SyncTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(
            &mut tx,
            uid,
            &PreferenceScope::Workspace(d.workspace.clone()),
        )
        .await?;
        exact_snapshot(&mut tx, &owner, d).await?;
        sqlx::query("INSERT INTO workspace_transfer_receipt VALUES(?,?,?,?,?,?,?,?)")
            .bind(&owner)
            .bind(&d.id)
            .bind(&r.id)
            .bind(r.manifest_hash.as_slice())
            .bind(int(r.bytes_received)?)
            .bind(r.status.name())
            .bind(r.evidence_hash.as_slice())
            .bind(int(now)?)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
    /// Pre-dispatch logical fence for a remote agent. Read the canonical
    /// head, verified transfer, live node and exact resource reservation in
    /// one F01 transaction. No physical proof or permission to launch is
    /// returned. The host must map the protocol identity independently and
    /// recheck the authority before external effects; clocks are F01 time.
    pub async fn check_remote_agent_snapshot(
        &self,
        uid: u32,
        head: &WorkspaceSnapshot,
        snapshot: &SnapshotDraft,
        transfer: &TransferDraft,
        reservation: &ResourceReservation,
        now: u64,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        let owner_id = owner(&mut tx, uid, &PreferenceScope::Workspace(snapshot.workspace.clone())).await?;
        check_remote_agent_snapshot_on(&mut tx, uid, &owner_id, head, snapshot, transfer, reservation, now).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Expiry or revoked node never implies release. Host must independently
    /// establish cessation; this API stores only the asserted evidence hash.
    pub async fn record_snapshot_release(
        &mut self,
        uid: u32,
        d: &SnapshotDraft,
        evidence: [u8; 32],
        now: u64,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        let owner = owner(
            &mut tx,
            uid,
            &PreferenceScope::Workspace(d.workspace.clone()),
        )
        .await?;
        release_snapshot_on(&mut tx, &owner, d, evidence, now).await?;
        tx.commit().await?;
        Ok(())
    }
    pub async fn list_snapshot_leases(
        &self,
        uid: u32,
        w: &WorkspaceId,
        after: Option<&str>,
        limit: u32,
    ) -> Result<SnapshotPage> {
        if !(1..=64).contains(&limit) || after.is_some_and(|s| !valid_id(s)) {
            return Err(StoreError::SyncTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Workspace(w.clone())).await?;
        let rows:Vec<(String,String,String,i64,i64,i64,i64,Option<i64>,Option<String>)>=sqlx::query_as("SELECT l.snapshot_id,l.revision_id,l.node_id,l.epoch,l.bytes,l.acquired_ms,l.expires_ms,l.released_ms,r.status FROM workspace_snapshot_lease l LEFT JOIN workspace_transfer_receipt r USING(owner_id,snapshot_id) WHERE l.owner_id=? AND l.workspace_id=? AND l.snapshot_id>? ORDER BY l.snapshot_id LIMIT ?").bind(&owner).bind(w.as_str()).bind(after.unwrap_or("")).bind(i64::from(limit)+1).fetch_all(&mut *tx).await?;
        let mut records = Vec::new();
        for (id, rev, node, epoch, b, a, x, r, t) in rows {
            if !valid_id(&id)
                || !valid_id(&rev)
                || !valid_id(&node)
                || epoch <= 0
                || x <= a
                || r.is_some_and(|r| r < a)
            {
                return Err(StoreError::Integrity);
            }
            records.push(SnapshotRecord {
                id,
                revision: rev,
                node: NodeKey {
                    id: node,
                    epoch: uint(epoch)?,
                },
                bytes: uint(b)?,
                acquired_ms: uint(a)?,
                expires_ms: uint(x)?,
                released_ms: r.map(uint).transpose()?,
                transfer: t.as_deref().map(TransferStatus::parse).transpose()?,
            });
        }
        let next = if records.len() > limit as usize {
            let _ = records.pop();
            Some(records.last().ok_or(StoreError::Integrity)?.id.clone())
        } else {
            None
        };
        tx.commit().await?;
        Ok(SnapshotPage { records, next })
    }
    pub async fn record_patch_bundle(
        &mut self,
        uid: u32,
        w: &WorkspaceId,
        d: &PatchDraft,
        now: u64,
    ) -> Result<()> {
        if !valid_id(&d.id)
            || !valid_id(&d.snapshot_id)
            || !valid_id(&d.base_revision)
            || !artifact(&d.patch)
            || [
                &d.precondition_hash,
                &d.postcondition_hash,
                &d.evidence_hash,
            ]
            .iter()
            .any(|h| !valid_hash(h))
        {
            return Err(StoreError::SyncTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Workspace(w.clone())).await?;
        sqlx::query("INSERT INTO patch_bundle(owner_id,workspace_id,patch_id,snapshot_id,base_revision,patch_ref,patch_hash,precondition_hash,postcondition_hash,evidence_hash,created_ms) VALUES(?,?,?,?,?,?,?,?,?,?,?)")
            .bind(&owner).bind(w.as_str()).bind(&d.id).bind(&d.snapshot_id).bind(&d.base_revision).bind(&d.patch.id).bind(d.patch.hash.as_slice()).bind(d.precondition_hash.as_slice()).bind(d.postcondition_hash.as_slice()).bind(d.evidence_hash.as_slice()).bind(int(now)?).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }
    /// Review binds exact immutable bundle metadata, not permission to apply.
    pub async fn record_patch_review(
        &mut self,
        uid: u32,
        w: &WorkspaceId,
        d: &PatchDraft,
        r: &PatchReviewDraft,
        now: u64,
    ) -> Result<()> {
        if !valid_id(&r.id) || !valid_id(&r.actor_ref) || !valid_hash(&r.review_hash) {
            return Err(StoreError::SyncTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Workspace(w.clone())).await?;
        let n=sqlx::query("INSERT INTO patch_review(owner_id,workspace_id,patch_id,review_id,actor_ref,decision,review_hash,recorded_ms) SELECT owner_id,workspace_id,patch_id,?1,?2,?3,?4,?5 FROM patch_bundle WHERE owner_id=?6 AND workspace_id=?7 AND patch_id=?8 AND snapshot_id=?9 AND base_revision=?10 AND patch_ref=?11 AND patch_hash=?12 AND precondition_hash=?13 AND postcondition_hash=?14 AND evidence_hash=?15")
            .bind(&r.id).bind(&r.actor_ref).bind(r.decision.name()).bind(r.review_hash.as_slice()).bind(int(now)?).bind(&owner).bind(w.as_str()).bind(&d.id).bind(&d.snapshot_id).bind(&d.base_revision).bind(&d.patch.id).bind(d.patch.hash.as_slice()).bind(d.precondition_hash.as_slice()).bind(d.postcondition_hash.as_slice()).bind(d.evidence_hash.as_slice()).execute(&mut *tx).await?.rows_affected();
        if n != 1 {
            return Err(StoreError::SyncTransition);
        }
        tx.commit().await?;
        Ok(())
    }
    /// No apply writer exposed. Observe durable historical apply receipts only;
    /// missing receipt after dispatch never means successful application.
    pub async fn list_patch_bundles(
        &self,
        uid: u32,
        w: &WorkspaceId,
        after: Option<&str>,
        limit: u32,
    ) -> Result<PatchPage> {
        if !(1..=64).contains(&limit) || after.is_some_and(|s| !valid_id(s)) {
            return Err(StoreError::SyncTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Workspace(w.clone())).await?;
        let rows:Vec<(String,String,Option<String>,Option<String>,Option<String>,Option<String>,Option<String>)>=sqlx::query_as("SELECT p.patch_id,p.base_revision,v.decision,i.call_id,z.state,r.status,r.result_revision FROM patch_bundle p LEFT JOIN patch_review v USING(owner_id,workspace_id,patch_id) LEFT JOIN patch_apply_intent i USING(owner_id,workspace_id,patch_id) LEFT JOIN tool_call_status z ON z.owner_id=i.owner_id AND z.call_id=i.call_id LEFT JOIN patch_apply_receipt r ON r.owner_id=p.owner_id AND r.workspace_id=p.workspace_id AND r.patch_id=p.patch_id WHERE p.owner_id=? AND p.workspace_id=? AND p.patch_id>? ORDER BY p.patch_id LIMIT ?").bind(&owner).bind(w.as_str()).bind(after.unwrap_or("")).bind(i64::from(limit)+1).fetch_all(&mut *tx).await?;
        let mut records = Vec::new();
        for (id, base, decision, call, tool, status, result) in rows {
            if !valid_id(&id) || !valid_id(&base) || result.as_ref().is_some_and(|r| !valid_id(r)) {
                return Err(StoreError::Integrity);
            }
            let decision = decision.as_deref().map(PatchDecision::parse).transpose()?;
            let state = match (
                decision,
                call.is_some(),
                tool.as_deref(),
                status.as_deref(),
                result.is_some(),
            ) {
                (None, false, None, None, false) => PatchState::Unreviewed,
                (Some(PatchDecision::Rejected), false, None, None, false) => PatchState::Rejected,
                (Some(PatchDecision::Accepted), false, None, None, false) => PatchState::Accepted,
                (Some(PatchDecision::Accepted), true, Some("dispatch_intent"), None, false) => {
                    PatchState::ApplyPending
                }
                (
                    Some(PatchDecision::Accepted),
                    true,
                    Some("unknown" | "succeeded" | "failed" | "cancelled"),
                    None,
                    false,
                ) => PatchState::ApplyUnknown,
                (Some(PatchDecision::Accepted), true, Some("succeeded"), Some("applied"), true) => {
                    PatchState::Applied
                }
                (
                    Some(PatchDecision::Accepted),
                    true,
                    Some("failed" | "cancelled"),
                    Some("conflict"),
                    false,
                ) => PatchState::Conflict,
                (
                    Some(PatchDecision::Accepted),
                    true,
                    Some("failed" | "cancelled"),
                    Some("failed"),
                    false,
                ) => PatchState::Failed,
                _ => return Err(StoreError::Integrity),
            };
            records.push(PatchRecord {
                id,
                base_revision: base,
                state,
                result_revision: result,
            });
        }
        let next = if records.len() > limit as usize {
            let _ = records.pop();
            Some(records.last().ok_or(StoreError::Integrity)?.id.clone())
        } else {
            None
        };
        tx.commit().await?;
        Ok(PatchPage { records, next })
    }
}
