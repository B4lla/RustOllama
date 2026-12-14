//! Review an exact pinned test input and the host's declared transfer receipt.
//! This is not a remote attestation, resource lease, executable profile parser,
//! permission or dispatch. A stale live head is reported, not silently replaced.
use crate::cas_metadata::{decode_hash, valid_hash, valid_id};
use crate::scheduled_jobs::{int, uint};
use crate::workspace_manifest::{head_on, load_on, root_on};
use crate::{
    CasNamespace, CasObject, Instance, PreferenceScope, Result, ScheduleArtifact, SnapshotDraft,
    StoreError, TestArch, TestOs, TestProfileRecord, TransferDraft, TransferStatus,
    WorkspaceManifestLimits, WorkspaceRootFence, WorkspaceSnapshot,
};
use ai_domain::ProjectId;
use sha2::{Digest, Sha256};
use sqlx::{Sqlite, Transaction};

const MAX_PROFILE: u64 = 65536;
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestInputReview {
    pub job: String,
    pub snapshot: WorkspaceSnapshot,
    pub current: WorkspaceSnapshot,
    pub stale: bool,
    pub profile: TestProfileRecord,
    pub profile_bytes: u64,
    pub declared_transfer_id: String,
    pub logical_bytes: u64,
    pub digest: [u8; 32],
    /// Immutable input identity, excluding observation time and live head.
    pub pinned_digest: [u8; 32],
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct Inputs {
    profile: TestProfileRecord,
    created: u64,
    deadline: u64,
    receipt_ms: u64,
}
pub(super) fn os_name(o: TestOs) -> &'static str {
    match o {
        TestOs::Windows => "windows",
        TestOs::Linux => "linux",
        TestOs::Macos => "macos",
    }
}
pub(super) fn arch_name(a: TestArch) -> &'static str {
    match a {
        TestArch::X86_64 => "x86_64",
        TestArch::Aarch64 => "aarch64",
    }
}
fn parse_os(s: &str) -> Result<TestOs> {
    match s {
        "windows" => Ok(TestOs::Windows),
        "linux" => Ok(TestOs::Linux),
        "macos" => Ok(TestOs::Macos),
        _ => Err(StoreError::Integrity),
    }
}
fn parse_arch(s: &str) -> Result<TestArch> {
    match s {
        "x86_64" => Ok(TestArch::X86_64),
        "aarch64" => Ok(TestArch::Aarch64),
        _ => Err(StoreError::Integrity),
    }
}
type InputRow = (
    String,
    i64,
    String,
    Vec<u8>,
    Vec<u8>,
    String,
    String,
    i64,
    i64,
    i64,
    i64,
);
async fn input_on(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    p: &ProjectId,
    job: &str,
    s: &SnapshotDraft,
    r: &TransferDraft,
    os: TestOs,
    arch: TestArch,
    now: u64,
    state: &str,
) -> Result<Inputs> {
    let row:Option<InputRow>=sqlx::query_as("SELECT j.profile_id,j.profile_revision,p.profile_ref,p.profile_hash,p.policy_hash,p.os,p.arch,p.timeout_ms,j.created_ms,j.deadline_ms,t.recorded_ms FROM test_job j JOIN test_job_status z USING(owner_id,job_id) JOIN test_profile_revision p ON p.owner_id=j.owner_id AND p.project_id=j.project_id AND p.profile_id=j.profile_id AND p.revision_no=j.profile_revision JOIN workspace_snapshot_lease s ON s.owner_id=j.owner_id AND s.workspace_id=j.workspace_id AND s.revision_id=j.revision_id JOIN workspace_transfer_receipt t ON t.owner_id=s.owner_id AND t.snapshot_id=s.snapshot_id JOIN workspace_revision w ON w.owner_id=j.owner_id AND w.workspace_id=j.workspace_id AND w.revision_id=j.revision_id JOIN node_identity_epoch n ON n.owner_id=s.owner_id AND n.node_id=s.node_id AND n.epoch=s.epoch WHERE j.owner_id=?1 AND j.project_id=?2 AND j.job_id=?3 AND j.workspace_id=?4 AND j.revision_id=?5 AND z.state=?20 AND (?20<>'queued' OR NOT EXISTS(SELECT 1 FROM test_job_attempt a WHERE a.owner_id=j.owner_id AND a.job_id=j.job_id)) AND p.revision_no=(SELECT max(x.revision_no) FROM test_profile_revision x WHERE x.owner_id=p.owner_id AND x.project_id=p.project_id AND x.profile_id=p.profile_id) AND p.os=?6 AND p.arch=?7 AND j.created_ms<=?8 AND j.deadline_ms>?8 AND s.snapshot_id=?9 AND s.node_id=?10 AND s.epoch=?11 AND s.work_ref=?12 AND s.policy_hash=?13 AND s.bytes=?14 AND s.acquired_ms=?15 AND s.expires_ms=?16 AND s.released_ms IS NULL AND s.acquired_ms<=?8 AND s.expires_ms>?8 AND s.expires_ms<=j.deadline_ms AND n.revoked_ms IS NULL AND n.paired_ms<=s.acquired_ms AND n.expires_ms>=s.expires_ms AND t.receipt_id=?17 AND t.manifest_hash=?18 AND t.manifest_hash=w.manifest_hash AND t.bytes_received=?14 AND t.status='verified' AND t.evidence_hash=?19 AND t.recorded_ms<=?8")
        .bind(owner).bind(p.as_str()).bind(job).bind(s.workspace.as_str()).bind(&s.revision).bind(os_name(os)).bind(arch_name(arch)).bind(int(now)?)
        .bind(&s.id).bind(&s.node.id).bind(int(s.node.epoch)?).bind(&s.work_ref).bind(s.policy_hash.as_slice()).bind(int(s.bytes)?).bind(int(s.acquired_ms)?).bind(int(s.expires_ms)?)
        .bind(&r.id).bind(r.manifest_hash.as_slice()).bind(r.evidence_hash.as_slice()).bind(state).fetch_optional(&mut **tx).await?;
    let (id, revision, reference, hash, policy, os, arch, timeout, created, deadline, receipt_ms) =
        row.ok_or(StoreError::TestTransition)?;
    let policy = decode_hash(policy)?;
    if !valid_id(&id)
        || !valid_id(&reference)
        || !valid_hash(&policy)
        || revision <= 0
        || timeout <= 0
    {
        return Err(StoreError::Integrity);
    }
    Ok(Inputs {
        profile: TestProfileRecord {
            id,
            revision: uint(revision)?,
            profile: ScheduleArtifact {
                id: reference,
                hash: decode_hash(hash)?,
            },
            policy_hash: policy,
            os: parse_os(&os)?,
            arch: parse_arch(&arch)?,
            timeout_ms: uint(timeout)?,
        },
        created: uint(created)?,
        deadline: uint(deadline)?,
        receipt_ms: uint(receipt_ms)?,
    })
}
fn field(h: &mut Sha256, s: &str) {
    h.update((s.len() as u64).to_be_bytes());
    h.update(s.as_bytes());
}
/// Rebuild the same proof under the transaction that admits or starts work.
pub(super) async fn review_on(
    tx: &mut Transaction<'_, Sqlite>,
    uid: u32,
    p: &ProjectId,
    job: &str,
    s: &SnapshotDraft,
    r: &TransferDraft,
    root: &WorkspaceRootFence,
    os: TestOs,
    arch: TestArch,
    now: u64,
    limits: WorkspaceManifestLimits,
    max_profile_bytes: u64,
    state: &str,
) -> Result<TestInputReview> {
    if !matches!(state, "queued" | "reserved" | "running")
        || !valid_id(job)
        || !valid_id(&s.id)
        || !valid_id(&s.revision)
        || !valid_id(&s.node.id)
        || !valid_id(&s.work_ref)
        || !valid_id(&r.id)
        || s.node.epoch == 0
        || r.status != TransferStatus::Verified
        || r.bytes_received != s.bytes
        || !valid_hash(&s.policy_hash)
        || !valid_hash(&r.evidence_hash)
        || !valid_hash(&r.manifest_hash)
        || !(1..=MAX_PROFILE).contains(&max_profile_bytes)
    {
        return Err(StoreError::TestTransition);
    }
    let owner = root_on(tx, uid, p, &s.workspace, root, now).await?;
    let i = input_on(tx, &owner, p, job, s, r, os, arch, now, state).await?;
    let m = load_on(tx, &owner, p, &s.workspace, &s.revision, root, now, limits).await?;
    if m.total_bytes != s.bytes || m.snapshot.manifest_hash != r.manifest_hash {
        return Err(StoreError::TestTransition);
    }
    let current = crate::revision_metadata::current_workspace_snapshot_on(
        tx,
        &owner,
        &PreferenceScope::Project(p.clone()),
    )
    .await?
    .ok_or(StoreError::TestTransition)?;
    if head_on(tx, &owner, &s.workspace).await?.as_ref() != Some(&current.head)
        || current.workspace_id != s.workspace.as_str()
    {
        return Err(StoreError::TestTransition);
    }
    let head_time:i64=sqlx::query_scalar("SELECT created_ms FROM workspace_revision WHERE owner_id=? AND workspace_id=? AND revision_id=?").bind(&owner).bind(s.workspace.as_str()).bind(&current.head.id).fetch_one(&mut **tx).await?;
    if head_time > int(now)? {
        return Err(StoreError::TestTransition);
    }
    let profile_bytes:Option<i64>=sqlx::query_scalar("SELECT b.bytes FROM cas_ref c JOIN cas_blob b ON b.hash=c.blob_hash WHERE c.owner_id=? AND c.scope_kind=2 AND c.scope_id=? AND c.namespace='artifact' AND c.object_id=? AND c.blob_hash=? AND c.deleted_ms IS NULL AND c.created_ms<=?")
        .bind(&owner).bind(p.as_str()).bind(&i.profile.profile.id).bind(i.profile.profile.hash.as_slice()).bind(int(now)?).fetch_optional(&mut **tx).await?;
    let profile_bytes = uint(profile_bytes.ok_or(StoreError::TestTransition)?)?;
    if profile_bytes == 0 || profile_bytes > max_profile_bytes {
        return Err(StoreError::TestTransition);
    }
    let mut h = Sha256::new();
    h.update(b"rust-ai/test-pinned-input/v1");
    for text in [
        owner.as_str(),
        p.as_str(),
        job,
        s.workspace.as_str(),
        s.revision.as_str(),
        s.id.as_str(),
        s.node.id.as_str(),
        s.work_ref.as_str(),
        r.id.as_str(),
        i.profile.id.as_str(),
        i.profile.profile.id.as_str(),
        root.root_id.as_str(),
        os_name(os),
        arch_name(arch),
    ] {
        field(&mut h, text);
    }
    for n in [
        s.node.epoch,
        s.bytes,
        s.acquired_ms,
        s.expires_ms,
        i.profile.revision,
        i.profile.timeout_ms,
        i.created,
        i.deadline,
        i.receipt_ms,
        root.revision,
        profile_bytes,
        m.snapshot.head.epoch,
        m.snapshot.head.sequence,
    ] {
        h.update(n.to_be_bytes());
    }
    for hash in [
        s.policy_hash,
        r.manifest_hash,
        r.evidence_hash,
        i.profile.profile.hash,
        i.profile.policy_hash,
        root.identity_hash,
        root.policy_hash,
    ] {
        h.update(hash);
    }
    let pinned_digest: [u8; 32] = h.finalize().into();
    let mut h = Sha256::new();
    h.update(b"rust-ai/test-input-review/v2");
    h.update(pinned_digest);
    field(&mut h, &current.head.id);
    h.update(current.head.epoch.to_be_bytes());
    h.update(current.head.sequence.to_be_bytes());
    h.update(current.manifest_hash);
    h.update(now.to_be_bytes());
    let digest = h.finalize().into();
    let stale = m.snapshot != current;
    Ok(TestInputReview {
        job: job.into(),
        snapshot: m.snapshot,
        current,
        stale,
        profile: i.profile,
        profile_bytes,
        declared_transfer_id: r.id.clone(),
        logical_bytes: s.bytes,
        digest,
        pinned_digest,
    })
}
impl Instance {
    /// Verifies the pinned local manifest and profile payload, then rechecks
    /// the live metadata. Remote receipt and platform remain declarations.
    pub async fn review_test_inputs(
        &self,
        uid: u32,
        p: &ProjectId,
        job: &str,
        s: &SnapshotDraft,
        r: &TransferDraft,
        root: &WorkspaceRootFence,
        os: TestOs,
        arch: TestArch,
        now: u64,
        limits: WorkspaceManifestLimits,
        max_profile_bytes: u64,
    ) -> Result<TestInputReview> {
        self.review_test_inputs_state(
            uid,
            p,
            job,
            s,
            r,
            root,
            os,
            arch,
            now,
            limits,
            max_profile_bytes,
            "queued",
        )
        .await
    }
    pub(super) async fn review_test_inputs_state(
        &self,
        uid: u32,
        p: &ProjectId,
        job: &str,
        s: &SnapshotDraft,
        r: &TransferDraft,
        root: &WorkspaceRootFence,
        os: TestOs,
        arch: TestArch,
        now: u64,
        limits: WorkspaceManifestLimits,
        max_profile_bytes: u64,
        state: &str,
    ) -> Result<TestInputReview> {
        let mut tx = self.pool.begin().await?;
        let initial = review_on(
            &mut tx,
            uid,
            p,
            job,
            s,
            r,
            root,
            os,
            arch,
            now,
            limits,
            max_profile_bytes,
            state,
        )
        .await?;
        tx.commit().await?;
        let verified = self
            .read_workspace_manifest(uid, p, &s.workspace, &s.revision, root, now, limits)
            .await?;
        if verified.snapshot != initial.snapshot || verified.total_bytes != initial.logical_bytes {
            return Err(StoreError::TestTransition);
        }
        let profile = self
            .read_cas_bytes(
                uid,
                &PreferenceScope::Project(p.clone()),
                &CasObject {
                    namespace: CasNamespace::Artifact,
                    id: initial.profile.profile.id.clone(),
                },
                initial.profile.profile.hash,
                max_profile_bytes,
            )
            .await?;
        if profile.len() as u64 != initial.profile_bytes {
            return Err(StoreError::TestTransition);
        }
        let mut tx = self.pool.begin().await?;
        let current = review_on(
            &mut tx,
            uid,
            p,
            job,
            s,
            r,
            root,
            os,
            arch,
            now,
            limits,
            max_profile_bytes,
            state,
        )
        .await?;
        if current != initial {
            return Err(StoreError::TestTransition);
        }
        tx.commit().await?;
        Ok(current)
    }
}
