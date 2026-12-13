//! Managed test metadata lifecycle. All worker/cessation evidence is
//! host-declared; no runner, authenticated transport or permission grant.
use crate::cas_metadata::{decode_hash, valid_hash, valid_id};
use crate::physical_cas::put_physical_ref_on;
use crate::scheduled_jobs::{int, owner, uint};
use crate::test_input_review::{arch_name, os_name, review_on};
use crate::{
    CasNamespace, CasObject, CasPhysicalLimits, Instance, PreferenceScope, ResourceKind,
    ResourceReservation, Result, ScheduleArtifact, SnapshotDraft, StoreError, TestArch,
    TestInputReview, TestOs, TestResultRecord, TransferDraft, VerifiedBlob,
    WorkspaceManifestLimits, WorkspaceRootFence, WorkspaceSnapshot,
};
use ai_domain::ProjectId;
use ai_domain::WorkspaceId;
use sha2::{Digest, Sha256};
use sqlx::{Row, Sqlite, Transaction};

const MAX_OUTPUT: u64 = 1024 * 1024;
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestAttemptDraft {
    pub job: String,
    pub snapshot: SnapshotDraft,
    pub transfer: TransferDraft,
    pub root: WorkspaceRootFence,
    pub lease: ResourceReservation,
    pub environment_hash: [u8; 32],
    pub os: TestOs,
    pub arch: TestArch,
    pub max_inventory_age_ms: u64,
    pub manifest_limits: WorkspaceManifestLimits,
    pub max_profile_bytes: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestAttemptKey {
    pub draft: TestAttemptDraft,
    pub pinned_digest: [u8; 32],
    pub review_digest: [u8; 32],
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestStop {
    Failed,
    Cancelled,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TestStopEvidence {
    pub resource: [u8; 32],
    pub snapshot: [u8; 32],
    pub outcome: [u8; 32],
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestOutputDraft {
    pub artifact_id: String,
    pub exit_code: i32,
    pub duration_ms: u64,
    pub evidence: TestStopEvidence,
}
/// Physical result, not proof of actual remote execution. Output remains
/// untrusted and scoped; callers must not log or export it implicitly.
pub struct VerifiedTestOutput {
    pub record: TestResultRecord,
    pub tested: WorkspaceSnapshot,
    pub current: WorkspaceSnapshot,
    pub stale: bool,
    output: Vec<u8>,
}
impl VerifiedTestOutput {
    pub fn output(&self) -> &[u8] {
        &self.output
    }
}
fn check(d: &TestAttemptDraft) -> Result<()> {
    let l = &d.lease;
    let s = &d.snapshot;
    if !valid_id(&d.job)
        || !valid_id(&l.id)
        || !valid_id(&l.domain)
        || !valid_id(&l.work_ref)
        || !valid_id(&s.id)
        || l.node != s.node
        || l.work_ref != s.work_ref
        || l.kind != ResourceKind::Test
        || l.bytes == 0
        || l.inventory == 0
        || l.acquired_ms < s.acquired_ms
        || l.expires_ms <= l.acquired_ms
        || l.expires_ms > s.expires_ms
        || !valid_hash(&d.environment_hash)
        || d.max_inventory_age_ms == 0
        || d.max_profile_bytes == 0
        || d.max_profile_bytes > 65536
        || !(1..=4096).contains(&d.manifest_limits.max_files)
        || d.manifest_limits.max_file_bytes == 0
        || d.manifest_limits.max_total_bytes == 0
    {
        return Err(StoreError::TestTransition);
    }
    Ok(())
}
async fn reviewed(
    db: &Instance,
    uid: u32,
    p: &ProjectId,
    d: &TestAttemptDraft,
    now: u64,
    state: &str,
) -> Result<TestInputReview> {
    check(d)?;
    db.review_test_inputs_state(
        uid,
        p,
        &d.job,
        &d.snapshot,
        &d.transfer,
        &d.root,
        d.os,
        d.arch,
        now,
        d.manifest_limits,
        d.max_profile_bytes,
        state,
    )
    .await
}
async fn reviewed_on(
    tx: &mut Transaction<'_, Sqlite>,
    uid: u32,
    p: &ProjectId,
    d: &TestAttemptDraft,
    now: u64,
    state: &str,
) -> Result<TestInputReview> {
    review_on(
        tx,
        uid,
        p,
        &d.job,
        &d.snapshot,
        &d.transfer,
        &d.root,
        d.os,
        d.arch,
        now,
        d.manifest_limits,
        d.max_profile_bytes,
        state,
    )
    .await
}
async fn capacity_on(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    d: &TestAttemptDraft,
    now: u64,
    held: bool,
) -> Result<()> {
    let l = &d.lease;
    let at = int(now)?;
    let n:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM node_memory_domain m JOIN node_inventory_revision i USING(owner_id,node_id,epoch,revision_no) JOIN node_inventory_seal z USING(owner_id,node_id,epoch,revision_no) JOIN node_identity_epoch n USING(owner_id,node_id,epoch) WHERE m.owner_id=?1 AND m.node_id=?2 AND m.epoch=?3 AND m.revision_no=?4 AND m.domain_id=?5 AND m.observation='measured' AND m.reservable_bytes>=?6 AND n.revoked_ms IS NULL AND n.paired_ms<=?7 AND n.expires_ms>=?8 AND i.observed_ms<=?7 AND ?7-i.observed_ms<=?9 AND z.sealed_ms<=?7 AND m.revision_no=(SELECT max(x.revision_no) FROM node_inventory_revision x WHERE x.owner_id=m.owner_id AND x.node_id=m.node_id AND x.epoch=m.epoch) AND NOT EXISTS(SELECT 1 FROM resource_lease l WHERE l.owner_id=m.owner_id AND l.node_id=m.node_id AND l.released_ms IS NULL AND (?10=0 OR l.lease_id<>?11)) AND NOT EXISTS(SELECT 1 FROM delegated_attempt a JOIN resource_lease l ON l.owner_id=a.owner_id AND l.lease_id=a.lease_id JOIN delegated_task_status s ON s.owner_id=a.owner_id AND s.run_id=a.run_id AND s.task_id=a.task_id WHERE a.owner_id=m.owner_id AND l.node_id=m.node_id AND s.state IN ('reserved','running','cancel_requested','unknown')) AND NOT EXISTS(SELECT 1 FROM test_job_attempt a JOIN resource_lease l ON l.owner_id=a.owner_id AND l.lease_id=a.lease_id JOIN test_job_status s USING(owner_id,job_id) WHERE a.owner_id=m.owner_id AND l.node_id=m.node_id AND s.state IN ('reserved','running','cancel_requested','unknown') AND (?10=0 OR a.job_id<>?12)))")
        .bind(owner).bind(&l.node.id).bind(int(l.node.epoch)?).bind(int(l.inventory)?).bind(&l.domain).bind(int(l.bytes)?).bind(at).bind(int(l.expires_ms)?).bind(int(d.max_inventory_age_ms)?)
        .bind(if held{1_i64}else{0_i64}).bind(&l.id).bind(&d.job).fetch_one(&mut **tx).await?;
    if n != 1 || l.expires_ms <= now {
        return Err(StoreError::TestTransition);
    }
    Ok(())
}
async fn attempt_on(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    p: &ProjectId,
    k: &TestAttemptKey,
    now: u64,
) -> Result<(String, u64, u64)> {
    let d = &k.draft;
    check(d)?;
    let l = &d.lease;
    let s = &d.snapshot;
    if d.transfer.status != crate::TransferStatus::Verified {
        return Err(StoreError::TestTransition);
    }
    let row:Option<(String,i64,i64)>=sqlx::query_as("SELECT z.state,e.seq,e.recorded_ms FROM test_job j JOIN test_job_attempt a USING(owner_id,job_id) JOIN test_managed_attempt m USING(owner_id,job_id) JOIN test_job_status z USING(owner_id,job_id) JOIN test_job_event e ON e.owner_id=j.owner_id AND e.job_id=j.job_id AND e.seq=(SELECT max(x.seq) FROM test_job_event x WHERE x.owner_id=j.owner_id AND x.job_id=j.job_id) JOIN resource_lease l ON l.owner_id=a.owner_id AND l.lease_id=a.lease_id JOIN workspace_snapshot_lease s ON s.owner_id=a.owner_id AND s.snapshot_id=a.snapshot_id JOIN workspace_transfer_receipt t ON t.owner_id=s.owner_id AND t.snapshot_id=s.snapshot_id JOIN project_root_revision r ON r.owner_id=j.owner_id AND r.project_id=j.project_id AND r.root_id=m.root_id AND r.revision_no=m.root_revision WHERE j.owner_id=?1 AND j.project_id=?2 AND j.job_id=?3 AND j.workspace_id=?4 AND j.revision_id=?5 AND a.attempt_id=?6 AND a.environment_hash=?7 AND a.os=?8 AND a.arch=?9 AND l.lease_id=?10 AND l.node_id=?11 AND l.epoch=?12 AND l.inventory_no=?13 AND l.domain_id=?14 AND l.bytes=?15 AND l.acquired_ms=?16 AND l.expires_ms=?17 AND l.kind='test' AND l.work_ref=a.attempt_id AND s.snapshot_id=?18 AND s.node_id=l.node_id AND s.epoch=l.epoch AND s.work_ref=a.attempt_id AND s.policy_hash=?19 AND s.bytes=?20 AND s.acquired_ms=?21 AND s.expires_ms=?22 AND m.root_id=?23 AND m.root_revision=?24 AND m.pinned_hash=?25 AND m.review_hash=?26 AND m.max_inventory_age_ms=?27 AND m.max_files=?28 AND m.max_file_bytes=?29 AND m.max_total_bytes=?30 AND m.max_profile_bytes=?31 AND r.root_identity_hash=?32 AND r.policy_hash=?33 AND t.receipt_id=?34 AND t.manifest_hash=?35 AND t.bytes_received=?36 AND t.status='verified' AND t.evidence_hash=?37 AND l.released_ms IS NULL AND s.released_ms IS NULL")
        .bind(owner).bind(p.as_str()).bind(&d.job).bind(s.workspace.as_str()).bind(&s.revision).bind(&s.work_ref).bind(d.environment_hash.as_slice()).bind(os_name(d.os)).bind(arch_name(d.arch))
        .bind(&l.id).bind(&l.node.id).bind(int(l.node.epoch)?).bind(int(l.inventory)?).bind(&l.domain).bind(int(l.bytes)?).bind(int(l.acquired_ms)?).bind(int(l.expires_ms)?)
        .bind(&s.id).bind(s.policy_hash.as_slice()).bind(int(s.bytes)?).bind(int(s.acquired_ms)?).bind(int(s.expires_ms)?).bind(&d.root.root_id).bind(int(d.root.revision)?)
        .bind(k.pinned_digest.as_slice()).bind(k.review_digest.as_slice()).bind(int(d.max_inventory_age_ms)?).bind(i64::from(d.manifest_limits.max_files)).bind(int(d.manifest_limits.max_file_bytes)?).bind(int(d.manifest_limits.max_total_bytes)?).bind(int(d.max_profile_bytes)?)
        .bind(d.root.identity_hash.as_slice()).bind(d.root.policy_hash.as_slice()).bind(&d.transfer.id).bind(d.transfer.manifest_hash.as_slice()).bind(int(d.transfer.bytes_received)?).bind(d.transfer.evidence_hash.as_slice())
        .fetch_optional(&mut **tx).await?;
    let (state, seq, at) = row.ok_or(StoreError::TestTransition)?;
    if at > int(now)? {
        return Err(StoreError::TestTransition);
    }
    Ok((state, uint(seq)?, uint(at)?))
}
async fn event(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    job: &str,
    seq: u64,
    state: &str,
    now: u64,
    evidence: Option<[u8; 32]>,
) -> Result<()> {
    sqlx::query("INSERT INTO test_job_event(owner_id,job_id,seq,state,recorded_ms,evidence_hash) VALUES(?,?,?,?,?,?)")
        .bind(owner).bind(job).bind(int(seq.checked_add(1).ok_or(StoreError::IntegerRange)?)?).bind(state).bind(int(now)?).bind(evidence.as_ref().map(|h|h.as_slice())).execute(&mut **tx).await?;
    Ok(())
}
fn evidence_ok(e: TestStopEvidence) -> bool {
    valid_hash(&e.resource) && valid_hash(&e.snapshot) && valid_hash(&e.outcome)
}
async fn stop_on(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    k: &TestAttemptKey,
    outcome: &str,
    e: TestStopEvidence,
    now: u64,
) -> Result<()> {
    if !evidence_ok(e) {
        return Err(StoreError::TestTransition);
    }
    sqlx::query("INSERT INTO test_managed_stop VALUES(?,?,?,?,?,?,?)")
        .bind(owner)
        .bind(&k.draft.job)
        .bind(outcome)
        .bind(e.resource.as_slice())
        .bind(e.snapshot.as_slice())
        .bind(e.outcome.as_slice())
        .bind(int(now)?)
        .execute(&mut **tx)
        .await?;
    let l=sqlx::query("UPDATE resource_lease SET released_ms=?,release_evidence=? WHERE owner_id=? AND lease_id=? AND released_ms IS NULL")
        .bind(int(now)?).bind(e.resource.as_slice()).bind(owner).bind(&k.draft.lease.id).execute(&mut **tx).await?.rows_affected();
    let s=sqlx::query("UPDATE workspace_snapshot_lease SET released_ms=?,release_evidence=? WHERE owner_id=? AND snapshot_id=? AND released_ms IS NULL")
        .bind(int(now)?).bind(e.snapshot.as_slice()).bind(owner).bind(&k.draft.snapshot.id).execute(&mut **tx).await?.rows_affected();
    if l != 1 || s != 1 {
        return Err(StoreError::TestTransition);
    }
    Ok(())
}
impl Instance {
    /// Recover the exact managed key after reopening, including revoked or
    /// expired attempts. This is identity recovery only; no new permission,
    /// dispatch, retry or implication that the worker has stopped.
    pub async fn load_test_attempt_key(
        &self,
        uid: u32,
        p: &ProjectId,
        job: &str,
        now: u64,
    ) -> Result<TestAttemptKey> {
        if !valid_id(job) {
            return Err(StoreError::TestTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Project(p.clone())).await?;
        let row=sqlx::query("SELECT j.workspace_id,j.revision_id,a.attempt_id,a.environment_hash,a.os,a.arch,l.lease_id,l.node_id,l.epoch,l.inventory_no,l.domain_id,l.bytes AS resource_bytes,l.acquired_ms AS resource_acquired,l.expires_ms AS resource_expires,s.snapshot_id,s.policy_hash AS snapshot_policy,s.bytes AS snapshot_bytes,s.acquired_ms AS snapshot_acquired,s.expires_ms AS snapshot_expires,t.receipt_id,t.manifest_hash,t.bytes_received,t.evidence_hash AS transfer_evidence,m.root_id,m.root_revision,r.root_identity_hash,r.policy_hash AS root_policy,m.pinned_hash,m.review_hash,m.max_inventory_age_ms,m.max_files,m.max_file_bytes,m.max_total_bytes,m.max_profile_bytes FROM test_job j JOIN test_job_attempt a USING(owner_id,job_id) JOIN test_managed_attempt m USING(owner_id,job_id) JOIN test_job_status z USING(owner_id,job_id) JOIN resource_lease l ON l.owner_id=a.owner_id AND l.lease_id=a.lease_id JOIN workspace_snapshot_lease s ON s.owner_id=a.owner_id AND s.snapshot_id=a.snapshot_id JOIN workspace_transfer_receipt t ON t.owner_id=s.owner_id AND t.snapshot_id=s.snapshot_id JOIN project_root_revision r ON r.owner_id=j.owner_id AND r.project_id=j.project_id AND r.root_id=m.root_id AND r.revision_no=m.root_revision WHERE j.owner_id=? AND j.project_id=? AND j.job_id=? AND z.state IN ('reserved','running','cancel_requested','unknown') AND t.status='verified'")
            .bind(&owner).bind(p.as_str()).bind(job).fetch_optional(&mut *tx).await?.ok_or(StoreError::TestTransition)?;
        let workspace = WorkspaceId::parse(&row.try_get::<String, _>("workspace_id")?)
            .map_err(|_| StoreError::Integrity)?;
        let node = crate::NodeKey {
            id: row.try_get("node_id")?,
            epoch: uint(row.try_get("epoch")?)?,
        };
        let attempt: String = row.try_get("attempt_id")?;
        let os = match row.try_get::<String, _>("os")?.as_str() {
            "windows" => TestOs::Windows,
            "linux" => TestOs::Linux,
            "macos" => TestOs::Macos,
            _ => return Err(StoreError::Integrity),
        };
        let arch = match row.try_get::<String, _>("arch")?.as_str() {
            "x86_64" => TestArch::X86_64,
            "aarch64" => TestArch::Aarch64,
            _ => return Err(StoreError::Integrity),
        };
        let d = TestAttemptDraft {
            job: job.into(),
            snapshot: SnapshotDraft {
                id: row.try_get("snapshot_id")?,
                workspace,
                revision: row.try_get("revision_id")?,
                node: node.clone(),
                work_ref: attempt.clone(),
                policy_hash: decode_hash(row.try_get("snapshot_policy")?)?,
                bytes: uint(row.try_get("snapshot_bytes")?)?,
                acquired_ms: uint(row.try_get("snapshot_acquired")?)?,
                expires_ms: uint(row.try_get("snapshot_expires")?)?,
            },
            transfer: TransferDraft {
                id: row.try_get("receipt_id")?,
                manifest_hash: decode_hash(row.try_get("manifest_hash")?)?,
                bytes_received: uint(row.try_get("bytes_received")?)?,
                status: crate::TransferStatus::Verified,
                evidence_hash: decode_hash(row.try_get("transfer_evidence")?)?,
            },
            root: WorkspaceRootFence {
                root_id: row.try_get("root_id")?,
                revision: uint(row.try_get("root_revision")?)?,
                identity_hash: decode_hash(row.try_get("root_identity_hash")?)?,
                policy_hash: decode_hash(row.try_get("root_policy")?)?,
            },
            lease: ResourceReservation {
                id: row.try_get("lease_id")?,
                node,
                inventory: uint(row.try_get("inventory_no")?)?,
                domain: row.try_get("domain_id")?,
                work_ref: attempt,
                kind: ResourceKind::Test,
                bytes: uint(row.try_get("resource_bytes")?)?,
                acquired_ms: uint(row.try_get("resource_acquired")?)?,
                expires_ms: uint(row.try_get("resource_expires")?)?,
            },
            environment_hash: decode_hash(row.try_get("environment_hash")?)?,
            os,
            arch,
            max_inventory_age_ms: uint(row.try_get("max_inventory_age_ms")?)?,
            manifest_limits: WorkspaceManifestLimits {
                max_files: u32::try_from(row.try_get::<i64, _>("max_files")?)
                    .map_err(|_| StoreError::Integrity)?,
                max_file_bytes: uint(row.try_get("max_file_bytes")?)?,
                max_total_bytes: uint(row.try_get("max_total_bytes")?)?,
            },
            max_profile_bytes: uint(row.try_get("max_profile_bytes")?)?,
        };
        let k = TestAttemptKey {
            draft: d,
            pinned_digest: decode_hash(row.try_get("pinned_hash")?)?,
            review_digest: decode_hash(row.try_get("review_hash")?)?,
        };
        let _ = attempt_on(&mut tx, &owner, p, &k, now).await?;
        tx.commit().await?;
        Ok(k)
    }
    /// Reserve one test attempt against an explicit input review at exactly
    /// now. Stale head requires a separate explicit opt-in, not substitution.
    pub async fn reserve_test_attempt(
        &mut self,
        uid: u32,
        p: &ProjectId,
        d: &TestAttemptDraft,
        expected_review: [u8; 32],
        allow_stale: bool,
        now: u64,
    ) -> Result<TestAttemptKey> {
        check(d)?;
        if d.lease.acquired_ms != now || !valid_hash(&expected_review) {
            return Err(StoreError::TestTransition);
        }
        let proof = reviewed(self, uid, p, d, now, "queued").await?;
        if proof.digest != expected_review || (proof.stale && !allow_stale) {
            return Err(StoreError::TestTransition);
        }
        let scope = PreferenceScope::Project(p.clone());
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &scope).await?;
        if reviewed_on(&mut tx, uid, p, d, now, "queued").await? != proof {
            return Err(StoreError::TestTransition);
        }
        capacity_on(&mut tx, &owner, d, now, false).await?;
        let l = &d.lease;
        sqlx::query("INSERT INTO resource_lease(owner_id,lease_id,node_id,epoch,inventory_no,domain_id,work_ref,kind,bytes,acquired_ms,expires_ms) VALUES(?,?,?,?,?,?,?,'test',?,?,?)")
            .bind(&owner).bind(&l.id).bind(&l.node.id).bind(int(l.node.epoch)?).bind(int(l.inventory)?).bind(&l.domain).bind(&l.work_ref).bind(int(l.bytes)?).bind(int(now)?).bind(int(l.expires_ms)?).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO test_job_attempt VALUES(?,?,?,?,?,?,?,?,?)")
            .bind(&owner)
            .bind(&d.job)
            .bind(&l.work_ref)
            .bind(&l.id)
            .bind(&d.snapshot.id)
            .bind(d.environment_hash.as_slice())
            .bind(os_name(d.os))
            .bind(arch_name(d.arch))
            .bind(int(now)?)
            .execute(&mut *tx)
            .await?;
        sqlx::query("INSERT INTO test_managed_attempt VALUES(?,?,?,?,?,?,?,?,?,?,?,?)")
            .bind(&owner)
            .bind(&d.job)
            .bind(&d.root.root_id)
            .bind(int(d.root.revision)?)
            .bind(proof.pinned_digest.as_slice())
            .bind(proof.digest.as_slice())
            .bind(int(d.max_inventory_age_ms)?)
            .bind(i64::from(d.manifest_limits.max_files))
            .bind(int(d.manifest_limits.max_file_bytes)?)
            .bind(int(d.manifest_limits.max_total_bytes)?)
            .bind(int(d.max_profile_bytes)?)
            .bind(int(now)?)
            .execute(&mut *tx)
            .await?;
        event(&mut tx, &owner, &d.job, 0, "reserved", now, None).await?;
        tx.commit().await?;
        Ok(TestAttemptKey {
            draft: d.clone(),
            pinned_digest: proof.pinned_digest,
            review_digest: proof.digest,
        })
    }
    /// Revalidate physical input and measured capacity before declaring start.
    pub async fn record_test_started(
        &mut self,
        uid: u32,
        p: &ProjectId,
        k: &TestAttemptKey,
        now: u64,
    ) -> Result<()> {
        let d = &k.draft;
        let proof = reviewed(self, uid, p, d, now, "reserved").await?;
        if proof.pinned_digest != k.pinned_digest {
            return Err(StoreError::TestTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Project(p.clone())).await?;
        let (state, seq, _) = attempt_on(&mut tx, &owner, p, k, now).await?;
        if state != "reserved" || reviewed_on(&mut tx, uid, p, d, now, "reserved").await? != proof {
            return Err(StoreError::TestTransition);
        }
        capacity_on(&mut tx, &owner, d, now, true).await?;
        event(&mut tx, &owner, &d.job, seq, "running", now, None).await?;
        tx.commit().await?;
        Ok(())
    }
    pub async fn request_test_cancel(
        &mut self,
        uid: u32,
        p: &ProjectId,
        k: &TestAttemptKey,
        now: u64,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Project(p.clone())).await?;
        let (state, seq, _) = attempt_on(&mut tx, &owner, p, k, now).await?;
        if !matches!(state.as_str(), "reserved" | "running") {
            return Err(StoreError::TestTransition);
        }
        event(
            &mut tx,
            &owner,
            &k.draft.job,
            seq,
            "cancel_requested",
            now,
            None,
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }
    /// Reconcile failed/cancelled even if node is revoked or lease expired.
    /// No success from unknown, no release without explicit stop declaration.
    pub async fn reconcile_test_stop(
        &mut self,
        uid: u32,
        p: &ProjectId,
        k: &TestAttemptKey,
        stop: TestStop,
        e: TestStopEvidence,
        now: u64,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Project(p.clone())).await?;
        let (state, seq, at) = attempt_on(&mut tx, &owner, p, k, now).await?;
        if !matches!(
            state.as_str(),
            "reserved" | "running" | "cancel_requested" | "unknown"
        ) || now <= at
            || (stop == TestStop::Cancelled && state == "running")
        {
            return Err(StoreError::TestTransition);
        }
        let outcome = if stop == TestStop::Failed {
            "failed"
        } else {
            "cancelled"
        };
        stop_on(&mut tx, &owner, k, outcome, e, now).await?;
        event(
            &mut tx,
            &owner,
            &k.draft.job,
            seq,
            outcome,
            now,
            Some(e.outcome),
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }
    /// Store bounded opaque output and declared exit/duration, release both
    /// leases and write terminal event in one transaction. Zero is success
    /// only for this exact running attempt; no retries or physical proof.
    pub async fn record_test_output(
        &mut self,
        uid: u32,
        p: &ProjectId,
        k: &TestAttemptKey,
        d: &TestOutputDraft,
        output: &[u8],
        now: u64,
        limits: CasPhysicalLimits,
    ) -> Result<[u8; 32]> {
        if !valid_id(&d.artifact_id) || !evidence_ok(d.evidence) || output.len() as u64 > MAX_OUTPUT
        {
            return Err(StoreError::TestTransition);
        }
        let proof = reviewed(self, uid, p, &k.draft, now, "running").await?;
        if proof.pinned_digest != k.pinned_digest {
            return Err(StoreError::TestTransition);
        }
        let scope = PreferenceScope::Project(p.clone());
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &scope).await?;
        let (state, seq, at) = attempt_on(&mut tx, &owner, p, k, now).await?;
        if state != "running"
            || now <= at
            || d.duration_ms > now - at
            || d.duration_ms > proof.profile.timeout_ms
            || reviewed_on(&mut tx, uid, p, &k.draft, now, "running").await? != proof
        {
            return Err(StoreError::TestTransition);
        }
        capacity_on(&mut tx, &owner, &k.draft, now, true).await?;
        let exists:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM cas_ref WHERE owner_id=? AND scope_kind=2 AND scope_id=? AND namespace='artifact' AND object_id=?)")
            .bind(&owner).bind(p.as_str()).bind(&d.artifact_id).fetch_one(&mut *tx).await?;
        if exists != 0 {
            return Err(StoreError::TestTransition);
        }
        let hash: [u8; 32] = Sha256::digest(output).into();
        put_physical_ref_on(
            &self.directory,
            &mut tx,
            &owner,
            &scope,
            &CasObject {
                namespace: CasNamespace::Artifact,
                id: d.artifact_id.clone(),
            },
            VerifiedBlob {
                hash,
                bytes: output.len() as u64,
            },
            now,
            false,
            limits,
            output,
            |_| true,
            |_| Ok(()),
        )
        .await?;
        let outcome = if d.exit_code == 0 {
            "completed"
        } else {
            "failed"
        };
        stop_on(&mut tx, &owner, k, outcome, d.evidence, now).await?;
        sqlx::query("INSERT INTO test_job_result(owner_id,job_id,project_id,result_ref,result_hash,exit_code,duration_ms,recorded_ms) VALUES(?,?,?,?,?,?,?,?)")
            .bind(&owner).bind(&k.draft.job).bind(p.as_str()).bind(&d.artifact_id).bind(hash.as_slice()).bind(i64::from(d.exit_code)).bind(int(d.duration_ms)?).bind(int(now)?).execute(&mut *tx).await?;
        event(
            &mut tx,
            &owner,
            &k.draft.job,
            seq,
            outcome,
            now,
            Some(d.evidence.outcome),
        )
        .await?;
        tx.commit()
            .await
            .map_err(|_| StoreError::CasMetadataCommitUnknown)?;
        Ok(hash)
    }
}
async fn output_on(
    tx: &mut Transaction<'_, Sqlite>,
    uid: u32,
    p: &ProjectId,
    job: &str,
    expected: [u8; 32],
) -> Result<(TestResultRecord, WorkspaceSnapshot, WorkspaceSnapshot, bool)> {
    let scope = PreferenceScope::Project(p.clone());
    let owner = owner(tx, uid, &scope).await?;
    let row:Option<(String,Vec<u8>,i64,i64,i64,String,String,i64,i64,Vec<u8>,i64)>=sqlx::query_as("SELECT r.result_ref,r.result_hash,r.exit_code,r.duration_ms,r.recorded_ms,j.workspace_id,j.revision_id,w.epoch,w.seq,w.manifest_hash,CASE WHEN j.profile_revision=(SELECT max(x.revision_no) FROM test_profile_revision x WHERE x.owner_id=j.owner_id AND x.project_id=j.project_id AND x.profile_id=j.profile_id) AND m.root_revision=(SELECT max(x.revision_no) FROM project_root_revision x WHERE x.owner_id=j.owner_id AND x.project_id=j.project_id AND x.root_id=m.root_id) AND EXISTS(SELECT 1 FROM project_root_revision x WHERE x.owner_id=j.owner_id AND x.project_id=j.project_id AND x.root_id=m.root_id AND x.revision_no=m.root_revision AND x.retired=0) THEN 0 ELSE 1 END FROM test_job_result r JOIN test_job j USING(owner_id,job_id,project_id) JOIN test_managed_attempt m USING(owner_id,job_id) JOIN test_managed_stop s USING(owner_id,job_id) JOIN test_job_status z USING(owner_id,job_id) JOIN workspace_revision w ON w.owner_id=j.owner_id AND w.workspace_id=j.workspace_id AND w.revision_id=j.revision_id WHERE r.owner_id=? AND r.project_id=? AND r.job_id=? AND r.result_hash=? AND r.recorded_ms=s.recorded_ms AND z.state=s.outcome AND ((z.state='completed' AND r.exit_code=0) OR (z.state='failed' AND r.exit_code<>0))")
        .bind(&owner).bind(p.as_str()).bind(job).bind(expected.as_slice()).fetch_optional(&mut **tx).await?;
    let (
        reference,
        hash,
        exit,
        duration,
        at,
        workspace,
        revision,
        epoch,
        seq,
        manifest,
        policy_stale,
    ) = row.ok_or(StoreError::TestTransition)?;
    let tested = WorkspaceSnapshot {
        workspace_id: workspace,
        head: crate::WorkspaceHead {
            id: revision,
            epoch: uint(epoch)?,
            sequence: uint(seq)?,
        },
        manifest_hash: decode_hash(manifest)?,
    };
    let current = crate::revision_metadata::current_workspace_snapshot_on(tx, &owner, &scope)
        .await?
        .ok_or(StoreError::TestTransition)?;
    let stale = tested != current || policy_stale != 0;
    let record = TestResultRecord {
        result: ScheduleArtifact {
            id: reference,
            hash: decode_hash(hash)?,
        },
        exit_code: Some(i32::try_from(exit).map_err(|_| StoreError::Integrity)?),
        duration_ms: Some(uint(duration)?),
        recorded_ms: uint(at)?,
    };
    Ok((record, tested, current, stale))
}
impl Instance {
    /// Read exact managed result and flag changed head, root or profile.
    /// Historical output is not reclassified as current merely by equal bytes.
    pub async fn read_verified_test_output(
        &self,
        uid: u32,
        p: &ProjectId,
        job: &str,
        expected: [u8; 32],
        max_bytes: u64,
    ) -> Result<VerifiedTestOutput> {
        if !valid_id(job) || !valid_hash(&expected) || max_bytes == 0 || max_bytes > MAX_OUTPUT {
            return Err(StoreError::TestTransition);
        }
        let mut tx = self.pool.begin().await?;
        let before = output_on(&mut tx, uid, p, job, expected).await?;
        tx.commit().await?;
        let output = self
            .read_cas_bytes(
                uid,
                &PreferenceScope::Project(p.clone()),
                &CasObject {
                    namespace: CasNamespace::Artifact,
                    id: before.0.result.id.clone(),
                },
                expected,
                max_bytes,
            )
            .await?;
        let mut tx = self.pool.begin().await?;
        let after = output_on(&mut tx, uid, p, job, expected).await?;
        if after != before {
            return Err(StoreError::TestTransition);
        }
        tx.commit().await?;
        let (record, tested, current, stale) = after;
        Ok(VerifiedTestOutput {
            record,
            tested,
            current,
            stale,
            output,
        })
    }
}
