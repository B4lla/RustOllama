//! Offline lifecycle for exact v33 placements. Evidence/usage and cessation
//! are host declarations; no runner, authenticated worker or actual effects.
use crate::cas_metadata::{decode_hash, valid_hash, valid_id};
use crate::delegation_fan_in::input_summary_on;
use crate::delegation_workflow::{GateState, gate_on};
use crate::physical_cas::put_physical_ref_on;
use crate::revision_metadata::current_workspace_snapshot_on;
use crate::scheduled_jobs::{int, owner, uint};
use crate::sync_metadata::{check_remote_agent_snapshot_on, release_snapshot_on};
use crate::{
    CasNamespace, CasObject, CasPhysicalLimits, DelegationAttemptKey, DelegationFence, Instance,
    PreferenceScope, ResourceKind, Result, SnapshotDraft, StoreError, TransferDraft, TransferStatus, VerifiedBlob,
};
use ai_domain::{RunId, SessionId};
use sha2::{Digest, Sha256};
use sqlx::{Sqlite, Transaction};

mod recovery;

const MAX_RESULT: u64 = 65536;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentStop {
    Failed,
    Cancelled,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DelegatedResultDraft {
    pub artifact_id: String,
    pub tokens: u64,
    pub release_evidence: [u8; 32],
}
/// Trusted-host mapping of one protocol job to the F01 snapshot and F21
/// attempt. protocol_binding commits to the independently verified job,
/// sync scope/revision, control session and reservation fence. Not a bearer
/// credential, authenticated channel or proof of physical isolation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteAgentBinding {
    pub snapshot: SnapshotDraft,
    pub transfer: TransferDraft,
    pub authenticated_spki: [u8; 32],
    pub protocol_binding: [u8; 32],
}
impl RemoteAgentBinding {
    fn digest(&self, k: &DelegationAttemptKey) -> Result<[u8; 32]> {
        let s = &self.snapshot;
        let t = &self.transfer;
        if !k.placement.remote || s.node != k.lease.node || s.work_ref != k.attempt
            || t.status != TransferStatus::Verified
            || !valid_hash(&self.authenticated_spki) || !valid_hash(&self.protocol_binding)
        {
            return Err(StoreError::DelegationTransition);
        }
        let mut h = Sha256::new();
        h.update(b"rustollama/f21/remote-agent-binding/v1\0");
        for field in [k.task.as_str(), k.attempt.as_str(), k.lease.id.as_str(),
                      s.id.as_str(), s.workspace.as_str(), s.revision.as_str(),
                      s.node.id.as_str(), s.work_ref.as_str(), t.id.as_str()] {
            h.update((field.len() as u64).to_be_bytes());
            h.update(field.as_bytes());
        }
        for number in [s.node.epoch, s.bytes, s.acquired_ms, s.expires_ms, t.bytes_received] {
            h.update(number.to_be_bytes());
        }
        for hash in [s.policy_hash, t.manifest_hash, t.evidence_hash,
                     self.authenticated_spki, self.protocol_binding] {
            h.update(hash);
        }
        Ok(h.finalize().into())
    }
}
/// Nonsecret locator retained by the local custody checkpoint. F01
/// reconstructs every immutable reservation/snapshot field; no caller can
/// substitute a placement, policy, transfer or terminal state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteAgentRecoveryRef {
    pub task: String,
    pub attempt: String,
    pub lease_id: String,
    pub snapshot_id: String,
    pub authenticated_spki: [u8; 32],
    pub protocol_binding: [u8; 32],
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteAgentRecoveryStatus {
    /// Holds remain. bound=false means no running event was ever committed,
    /// not physical absence or proof that an external host did nothing.
    Held { bound: bool },
    Stopped { bound: bool, stop: AgentStop, evidence: [u8; 32], recorded_ms: u64 },
    ResultRecorded { result_hash: [u8; 32], evidence: [u8; 32], recorded_ms: u64 },
}
pub struct DelegatedResultContent {
    pub task: String,
    pub hash: [u8; 32],
    pub model_hash: [u8; 32],
    pub tokens: u64,
    text: String,
}
impl DelegatedResultContent {
    pub fn text(&self) -> &str {
        &self.text
    }
}
fn check_text(text: &str) -> Result<()> {
    if text.trim().is_empty()
        || text.len() as u64 > MAX_RESULT
        || text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(StoreError::DelegationTransition);
    }
    Ok(())
}
async fn attempt_on(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    session: &SessionId,
    run: &RunId,
    k: &DelegationAttemptKey,
    now: u64,
) -> Result<(String, u64)> {
    let l = &k.lease;
    let p = &k.placement;
    if l.kind != ResourceKind::Agent
        || l.node != p.node
        || l.inventory != p.inventory
        || l.domain != p.domain
        || l.bytes != p.bytes
        || l.work_ref != k.attempt
    {
        return Err(StoreError::DelegationTransition);
    }
    let row:Option<(String,i64,i64)>=sqlx::query_as("SELECT s.state,coalesce(max(e.seq),0),coalesce(max(e.recorded_ms),0) FROM delegated_attempt a JOIN delegated_placement p USING(owner_id,run_id,task_id) JOIN delegated_task t USING(owner_id,run_id,task_id) JOIN delegation_budget b USING(owner_id,run_id) JOIN delegated_task_status s USING(owner_id,run_id,task_id) JOIN resource_lease l ON l.owner_id=a.owner_id AND l.lease_id=a.lease_id JOIN delegated_event e USING(owner_id,run_id,task_id) WHERE a.owner_id=? AND a.run_id=? AND a.task_id=? AND b.session_id=? AND a.attempt_id=? AND a.lease_id=? AND l.node_id=? AND l.epoch=? AND l.inventory_no=? AND l.domain_id=? AND l.bytes=? AND l.acquired_ms=? AND l.expires_ms=? AND l.work_ref=a.attempt_id AND l.kind='agent' AND p.device_id=? AND p.capability_hash=? AND p.model_hash=? AND p.remote=? AND t.model_selector_hash=? GROUP BY s.state")
        .bind(owner).bind(run.as_str()).bind(&k.task).bind(session.as_str()).bind(&k.attempt).bind(&l.id).bind(&l.node.id).bind(int(l.node.epoch)?).bind(int(l.inventory)?).bind(&l.domain).bind(int(l.bytes)?).bind(int(l.acquired_ms)?).bind(int(l.expires_ms)?).bind(&p.device).bind(p.capability_hash.as_slice()).bind(p.model_hash.as_slice()).bind(if p.remote{1_i64}else{0_i64}).bind(p.model_selector_hash.as_slice()).fetch_optional(&mut **tx).await?;
    let (state, seq, last) = row.ok_or(StoreError::DelegationTransition)?;
    if last > int(now)? {
        return Err(StoreError::DelegationTransition);
    }
    Ok((state, uint(seq)?))
}
async fn current_on(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    session: &SessionId,
    run: &RunId,
    k: &DelegationAttemptKey,
    f: &DelegationFence,
    now: u64,
    require_held: bool,
) -> Result<()> {
    if gate_on(tx, owner, run, &k.task, now).await? != GateState::Ready
        || current_workspace_snapshot_on(tx, owner, &PreferenceScope::Session(session.clone()))
            .await?
            .as_ref()
            != Some(&f.workspace)
    {
        return Err(StoreError::DelegationTransition);
    }
    let at = int(now)?;
    let n:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM delegation_budget b JOIN delegated_task t USING(owner_id,run_id) JOIN delegated_attempt a USING(owner_id,run_id,task_id) JOIN delegated_placement p USING(owner_id,run_id,task_id) JOIN run r USING(owner_id,run_id) JOIN resource_lease l ON l.owner_id=a.owner_id AND l.lease_id=a.lease_id JOIN node_identity_epoch n ON n.owner_id=l.owner_id AND n.node_id=l.node_id AND n.epoch=l.epoch JOIN node_inventory_revision i ON i.owner_id=l.owner_id AND i.node_id=l.node_id AND i.epoch=l.epoch AND i.revision_no=l.inventory_no WHERE b.owner_id=?1 AND b.run_id=?2 AND t.task_id=?3 AND b.session_id=?4 AND b.workspace_id=?5 AND b.revision_id=?6 AND b.policy_hash=?7 AND t.spec_hash=?8 AND t.model_selector_hash=?9 AND t.grants_hash=?10 AND t.access='read_only' AND r.state NOT IN ('completed','failed','cancelled','interrupted') AND r.last_ms<=?11 AND t.deadline_ms>?11 AND b.deadline_ms>?11 AND (?12=0 OR (l.released_ms IS NULL AND l.expires_ms>?11 AND n.revoked_ms IS NULL AND n.paired_ms<=?11 AND n.expires_ms>?11 AND i.observed_ms<=?11 AND ?11-i.observed_ms<=p.max_age_ms AND i.revision_no=(SELECT max(q.revision_no) FROM node_inventory_revision q WHERE q.owner_id=i.owner_id AND q.node_id=i.node_id AND q.epoch=i.epoch))))")
        .bind(owner).bind(run.as_str()).bind(&k.task).bind(session.as_str()).bind(&f.workspace.workspace_id).bind(&f.workspace.head.id).bind(f.policy_hash.as_slice()).bind(f.spec_hash.as_slice()).bind(f.model_selector_hash.as_slice()).bind(f.grants_hash.as_slice()).bind(at).bind(if require_held{1_i64}else{0_i64}).fetch_one(&mut **tx).await?;
    if n != 1 {
        return Err(StoreError::DelegationTransition);
    }
    Ok(())
}
async fn event(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    run: &RunId,
    k: &DelegationAttemptKey,
    seq: u64,
    state: &str,
    now: u64,
    evidence: Option<[u8; 32]>,
) -> Result<()> {
    sqlx::query("INSERT INTO delegated_event(owner_id,run_id,task_id,seq,state,recorded_ms,evidence_hash) VALUES(?,?,?,?,?,?,?)")
        .bind(owner).bind(run.as_str()).bind(&k.task).bind(int(seq.checked_add(1).ok_or(StoreError::IntegerRange)?)?).bind(state).bind(int(now)?).bind(evidence.as_ref().map(|h|h.as_slice())).execute(&mut **tx).await?;
    Ok(())
}
async fn release(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    k: &DelegationAttemptKey,
    evidence: [u8; 32],
    now: u64,
) -> Result<()> {
    if !valid_hash(&evidence) {
        return Err(StoreError::DelegationTransition);
    }
    let n=sqlx::query("UPDATE resource_lease SET released_ms=?,release_evidence=? WHERE owner_id=? AND lease_id=? AND released_ms IS NULL").bind(int(now)?).bind(evidence.as_slice()).bind(owner).bind(&k.lease.id).execute(&mut **tx).await?.rows_affected();
    if n != 1 {
        return Err(StoreError::DelegationTransition);
    }
    Ok(())
}
// Confirm the exact registered certificate and the narrowest live F21
// deadline. Inventory is not an authenticated online heartbeat.
async fn peer_deadline_on(
    tx: &mut Transaction<'_, Sqlite>, owner: &str, session: &SessionId,
    run: &RunId, k: &DelegationAttemptKey, authenticated_spki: [u8; 32], now: u64,
) -> Result<u64> {
        // Confirm the same registered certificate and the narrowest live
        // lease deadline; never treat inventory as an online heartbeat.
        let deadline:Option<i64>=sqlx::query_scalar("SELECT min(l.expires_ms,n.expires_ms,t.deadline_ms,b.deadline_ms)
            FROM delegated_attempt a JOIN delegated_task t USING(owner_id,run_id,task_id)
            JOIN delegation_budget b USING(owner_id,run_id)
            JOIN resource_lease l ON l.owner_id=a.owner_id AND l.lease_id=a.lease_id
            JOIN node_identity_epoch n ON n.owner_id=l.owner_id AND n.node_id=l.node_id AND n.epoch=l.epoch
            JOIN run_session rs ON rs.owner_id=a.owner_id AND rs.run_id=a.run_id
            JOIN conversation_session cs ON cs.owner_id=rs.owner_id AND cs.session_id=rs.session_id
            JOIN conversation c ON c.owner_id=cs.owner_id AND c.conversation_id=cs.conversation_id
            WHERE a.owner_id=?1 AND a.run_id=?2 AND a.task_id=?3 AND a.attempt_id=?4 AND a.lease_id=?5
            AND b.session_id=?6 AND rs.session_id=b.session_id AND cs.closed_ms IS NULL AND c.deleted_ms IS NULL
            AND n.spki_hash=?7 AND n.revoked_ms IS NULL AND n.paired_ms<=?8 AND n.expires_ms>?8
            AND l.released_ms IS NULL AND l.acquired_ms<=?8 AND l.expires_ms>?8")
            .bind(owner).bind(run.as_str()).bind(&k.task).bind(&k.attempt).bind(&k.lease.id)
            .bind(session.as_str()).bind(authenticated_spki.as_slice()).bind(int(now)?)
            .fetch_optional(&mut **tx).await?;
        let deadline=uint(deadline.ok_or(StoreError::DelegationTransition)?)?;
        if now>=deadline{return Err(StoreError::DelegationTransition);}
    Ok(deadline)
}
async fn check_remote_binding_on(
    tx: &mut Transaction<'_, Sqlite>, uid: u32, owner: &str, session: &SessionId,
    run: &RunId, k: &DelegationAttemptKey, f: &DelegationFence,
    binding: &RemoteAgentBinding, now: u64,
) -> Result<u64> {
    let _ = binding.digest(k)?;
    if binding.snapshot.policy_hash != f.policy_hash {
        return Err(StoreError::DelegationTransition);
    }
    check_remote_agent_snapshot_on(tx, uid, owner, &f.workspace, &binding.snapshot,
        &binding.transfer, &k.lease, now).await?;
    let deadline = peer_deadline_on(tx, owner, session, run, k, binding.authenticated_spki, now).await?;
    Ok(deadline.min(binding.snapshot.expires_ms))
}

/// A bound attempt cannot use the unbound lab result/stop transitions.
async fn require_remote_binding_on(
    tx: &mut Transaction<'_, Sqlite>, owner: &str, run: &RunId,
    k: &DelegationAttemptKey, binding: Option<&RemoteAgentBinding>,
) -> Result<()> {
    let recorded: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT evidence_hash FROM delegated_event WHERE owner_id=? AND run_id=? AND task_id=? AND state='running'"
    ).bind(owner).bind(run.as_str()).bind(&k.task)
     .fetch_optional(&mut **tx).await?.flatten();
    let expected = binding.map(|b| b.digest(k)).transpose()?;
    if recorded.as_deref() != expected.as_ref().map(|h| h.as_slice()) {
        return Err(StoreError::DelegationTransition);
    }
    Ok(())
}
impl Instance {
    pub async fn record_agent_started(
        &mut self,
        uid: u32,
        session: &SessionId,
        run: &RunId,
        k: &DelegationAttemptKey,
        f: &DelegationFence,
        now: u64,
    ) -> Result<()> {
        self.record_agent_started_inner(uid, session, run, k, f, None, now).await
    }

    /// Durable pre-effect intent for one exact remote job. The host must
    /// independently check model, scope translation, control and physical
    /// isolation; this state transition is not evidence that a worker ran.
    pub async fn record_remote_agent_started(
        &mut self, uid: u32, session: &SessionId, run: &RunId,
        k: &DelegationAttemptKey, f: &DelegationFence, binding: &RemoteAgentBinding, now: u64,
    ) -> Result<()> {
        self.record_agent_started_inner(uid, session, run, k, f, Some(binding), now).await
    }

    async fn record_agent_started_inner(
        &mut self, uid: u32, session: &SessionId, run: &RunId,
        k: &DelegationAttemptKey, f: &DelegationFence, binding: Option<&RemoteAgentBinding>, now: u64,
    ) -> Result<()> {
        let (expected, limits) = self
            .verify_reserved_inputs(uid, session, run, &k.task, f, now, "reserved")
            .await?;
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(session.clone())).await?;
        let (state, seq) = attempt_on(&mut tx, &owner, session, run, k, now).await?;
        if state != "reserved" {
            return Err(StoreError::DelegationTransition);
        }
        current_on(&mut tx, &owner, session, run, k, f, now, true).await?;
        if input_summary_on(
            &mut tx, uid, session, run, &k.task, f, now, limits, "reserved",
        )
        .await?
            != expected
        {
            return Err(StoreError::DelegationTransition);
        }
        let evidence = if let Some(binding) = binding {
            check_remote_binding_on(&mut tx, uid, &owner, session, run, k, f, binding, now).await?;
            Some(binding.digest(k)?)
        } else {
            // Compatibility path for offline placement laboratory. It
            // cannot be used with the bound remote lease consumer.
            None
        };
        event(&mut tx, &owner, run, k, seq, "running", now, evidence).await?;
        tx.commit().await?;
        Ok(())
    }
    pub async fn request_agent_cancel(
        &mut self,
        uid: u32,
        session: &SessionId,
        run: &RunId,
        k: &DelegationAttemptKey,
        now: u64,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(session.clone())).await?;
        let (state, seq) = attempt_on(&mut tx, &owner, session, run, k, now).await?;
        if !matches!(state.as_str(), "reserved" | "running") {
            return Err(StoreError::DelegationTransition);
        }
        event(&mut tx, &owner, run, k, seq, "cancel_requested", now, None).await?;
        tx.commit().await?;
        Ok(())
    }
    /// Explicit cessation declaration, even for expired/revoked/unknown nodes.
    /// No automatic release on cancellation request, loss or TTL.
    pub async fn reconcile_agent_stop(
        &mut self,
        uid: u32,
        session: &SessionId,
        run: &RunId,
        k: &DelegationAttemptKey,
        stop: AgentStop,
        evidence: [u8; 32],
        now: u64,
    ) -> Result<()> {
        self.reconcile_agent_stop_inner(uid, session, run, k, None, stop, evidence, now).await
    }

    /// The host has independently confirmed exact tree absence, cessation
    /// and snapshot cleanup. Release both durable holds in one transaction
    /// even if the original node or lease expired. Never infer cessation.
    pub async fn reconcile_remote_agent_stop(
        &mut self, uid: u32, session: &SessionId, run: &RunId,
        k: &DelegationAttemptKey, binding: &RemoteAgentBinding,
        stop: AgentStop, evidence: [u8; 32], now: u64,
    ) -> Result<()> {
        self.reconcile_agent_stop_inner(uid, session, run, k, Some(binding), stop, evidence, now).await
    }

    async fn reconcile_agent_stop_inner(
        &mut self, uid: u32, session: &SessionId, run: &RunId,
        k: &DelegationAttemptKey, binding: Option<&RemoteAgentBinding>,
        stop: AgentStop, evidence: [u8; 32], now: u64,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(session.clone())).await?;
        let (state, seq) = attempt_on(&mut tx, &owner, session, run, k, now).await?;
        if !matches!(
            state.as_str(),
            "reserved" | "running" | "cancel_requested" | "unknown"
        ) || (stop == AgentStop::Cancelled && state == "running")
        {
            return Err(StoreError::DelegationTransition);
        }
        require_remote_binding_on(&mut tx, &owner, run, k, binding).await?;
        if let Some(binding) = binding {
            release_snapshot_on(&mut tx, &owner, &binding.snapshot, evidence, now).await?;
        }
        release(&mut tx, &owner, k, evidence, now).await?;
        event(
            &mut tx,
            &owner,
            run,
            k,
            seq,
            if stop == AgentStop::Failed {
                "failed"
            } else {
                "cancelled"
            },
            now,
            Some(evidence),
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }
    /// Release declaration, physical result, review state commit together.
    /// No patches or automatic injection. Unknown usage cannot be submitted.
    pub async fn record_agent_result(
        &mut self,
        uid: u32,
        session: &SessionId,
        run: &RunId,
        k: &DelegationAttemptKey,
        f: &DelegationFence,
        d: &DelegatedResultDraft,
        text: &str,
        now: u64,
        limits: CasPhysicalLimits,
    ) -> Result<[u8; 32]> {
        self.record_agent_result_inner(uid, session, run, k, f, None, d, text, now, limits).await
    }

    /// Remote review candidate: exact bound job, current F01/F21 authority,
    /// separately observed physical cleanup and result. Both logical holds
    /// and review publication commit together, without automatic acceptance.
    pub async fn record_remote_agent_result(
        &mut self, uid: u32, session: &SessionId, run: &RunId,
        k: &DelegationAttemptKey, f: &DelegationFence, binding: &RemoteAgentBinding,
        d: &DelegatedResultDraft, text: &str, now: u64, limits: CasPhysicalLimits,
    ) -> Result<[u8; 32]> {
        self.record_agent_result_inner(uid, session, run, k, f, Some(binding), d, text, now, limits).await
    }

    async fn record_agent_result_inner(
        &mut self, uid: u32, session: &SessionId, run: &RunId,
        k: &DelegationAttemptKey, f: &DelegationFence, binding: Option<&RemoteAgentBinding>,
        d: &DelegatedResultDraft, text: &str, now: u64, limits: CasPhysicalLimits,
    ) -> Result<[u8; 32]> {
        check_text(text)?;
        if !valid_id(&d.artifact_id) || !valid_hash(&d.release_evidence) {
            return Err(StoreError::DelegationTransition);
        }
        let (expected, limits_inputs) = self
            .verify_reserved_inputs(uid, session, run, &k.task, f, now, "running")
            .await?;
        let scope = PreferenceScope::Session(session.clone());
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &scope).await?;
        let (state, seq) = attempt_on(&mut tx, &owner, session, run, k, now).await?;
        if state != "running" {
            return Err(StoreError::DelegationTransition);
        }
        current_on(&mut tx, &owner, session, run, k, f, now, true).await?;
        if input_summary_on(
            &mut tx,
            uid,
            session,
            run,
            &k.task,
            f,
            now,
            limits_inputs,
            "running",
        )
        .await?
            != expected
        {
            return Err(StoreError::DelegationTransition);
        }
        require_remote_binding_on(&mut tx, &owner, run, k, binding).await?;
        if let Some(binding) = binding {
            check_remote_binding_on(&mut tx, uid, &owner, session, run, k, f, binding, now).await?;
        }
        let budget: i64 = sqlx::query_scalar(
            "SELECT tokens FROM delegated_task WHERE owner_id=? AND run_id=? AND task_id=?",
        )
        .bind(&owner)
        .bind(run.as_str())
        .bind(&k.task)
        .fetch_one(&mut *tx)
        .await?;
        if int(d.tokens)? > budget {
            return Err(StoreError::DelegationTransition);
        }
        let exists:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM cas_ref WHERE owner_id=? AND scope_kind=3 AND scope_id=? AND namespace='artifact' AND object_id=?)").bind(&owner).bind(session.as_str()).bind(&d.artifact_id).fetch_one(&mut *tx).await?;
        if exists != 0 {
            return Err(StoreError::DelegationTransition);
        }
        let hash: [u8; 32] = Sha256::digest(text.as_bytes()).into();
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
                bytes: text.len() as u64,
            },
            now,
            false,
            limits,
            text.as_bytes(),
            |_| true,
            |_| Ok(()),
        )
        .await?;
        if let Some(binding) = binding {
            release_snapshot_on(&mut tx, &owner, &binding.snapshot, d.release_evidence, now).await?;
        }
        release(&mut tx, &owner, k, d.release_evidence, now).await?;
        sqlx::query("INSERT INTO delegated_result(owner_id,run_id,task_id,session_id,result_ref,result_hash,model_hash,tokens,recorded_ms) VALUES(?,?,?,?,?,?,?,?,?)")
            .bind(&owner).bind(run.as_str()).bind(&k.task).bind(session.as_str()).bind(&d.artifact_id).bind(hash.as_slice()).bind(k.placement.model_hash.as_slice()).bind(int(d.tokens)?).bind(int(now)?).execute(&mut *tx).await?;
        event(&mut tx, &owner, run, k, seq, "awaiting_review", now, None).await?;
        tx.commit()
            .await
            .map_err(|_| StoreError::CasMetadataCommitUnknown)?;
        Ok(hash)
    }
    /// Explicit result digest and review evidence. Acceptance requires current
    /// workspace/policy tuple and physical payload; rejection is allowed stale.
    pub async fn review_agent_result(
        &mut self,
        uid: u32,
        session: &SessionId,
        run: &RunId,
        k: &DelegationAttemptKey,
        f: &DelegationFence,
        expected: [u8; 32],
        accepted: bool,
        evidence: [u8; 32],
        now: u64,
    ) -> Result<()> {
        if !valid_hash(&expected) || !valid_hash(&evidence) {
            return Err(StoreError::DelegationTransition);
        }
        if accepted {
            let content = self
                .read_agent_result(uid, session, run, &k.task, expected, false, MAX_RESULT)
                .await?;
            if content.model_hash != k.placement.model_hash {
                return Err(StoreError::DelegationTransition);
            }
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(session.clone())).await?;
        let (state, seq) = attempt_on(&mut tx, &owner, session, run, k, now).await?;
        if state != "awaiting_review" {
            return Err(StoreError::DelegationTransition);
        }
        let hash: Vec<u8> = sqlx::query_scalar(
            "SELECT result_hash FROM delegated_result WHERE owner_id=? AND run_id=? AND task_id=?",
        )
        .bind(&owner)
        .bind(run.as_str())
        .bind(&k.task)
        .fetch_one(&mut *tx)
        .await?;
        if decode_hash(hash)? != expected {
            return Err(StoreError::DelegationTransition);
        }
        if accepted {
            current_on(&mut tx, &owner, session, run, k, f, now, false).await?;
        }
        event(
            &mut tx,
            &owner,
            run,
            k,
            seq,
            if accepted { "accepted" } else { "rejected" },
            now,
            Some(evidence),
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }
    /// Local inspection of v33 results. No context injection/patch application.
    pub async fn read_agent_result(
        &self,
        uid: u32,
        session: &SessionId,
        run: &RunId,
        task: &str,
        expected: [u8; 32],
        accepted_only: bool,
        max_bytes: u64,
    ) -> Result<DelegatedResultContent> {
        if !valid_id(task) || !valid_hash(&expected) || max_bytes == 0 || max_bytes > MAX_RESULT {
            return Err(StoreError::DelegationTransition);
        }
        let scope = PreferenceScope::Session(session.clone());
        let mut tx = self.pool.begin().await?;
        let owner_id = owner(&mut tx, uid, &scope).await?;
        let query = "SELECT r.result_ref,r.result_hash,r.model_hash,r.tokens FROM delegated_result r JOIN delegated_placement p USING(owner_id,run_id,task_id) JOIN delegated_task_status s USING(owner_id,run_id,task_id) WHERE r.owner_id=? AND r.run_id=? AND r.task_id=? AND r.session_id=? AND r.model_hash=p.model_hash AND r.patch_hash IS NULL AND (s.state='accepted' OR (?=0 AND s.state='awaiting_review'))";
        let row: Option<(String, Vec<u8>, Vec<u8>, i64)> = sqlx::query_as(query)
            .bind(&owner_id)
            .bind(run.as_str())
            .bind(task)
            .bind(session.as_str())
            .bind(if accepted_only { 1_i64 } else { 0_i64 })
            .fetch_optional(&mut *tx)
            .await?;
        let (id, hash, model, tokens) = row.ok_or(StoreError::DelegationTransition)?;
        if decode_hash(hash)? != expected {
            return Err(StoreError::DelegationTransition);
        }
        tx.commit().await?;
        let bytes = self
            .read_cas_bytes(
                uid,
                &scope,
                &CasObject {
                    namespace: CasNamespace::Artifact,
                    id: id.clone(),
                },
                expected,
                max_bytes,
            )
            .await?;
        let text = String::from_utf8(bytes).map_err(|_| StoreError::DelegationTransition)?;
        check_text(&text)?;
        let mut tx = self.pool.begin().await?;
        let current = owner(&mut tx, uid, &scope).await?;
        let row: Option<(String, Vec<u8>, Vec<u8>, i64)> = sqlx::query_as(query)
            .bind(&current)
            .bind(run.as_str())
            .bind(task)
            .bind(session.as_str())
            .bind(if accepted_only { 1_i64 } else { 0_i64 })
            .fetch_optional(&mut *tx)
            .await?;
        if current != owner_id
            || row.as_ref() != Some(&(id, expected.to_vec(), model.clone(), tokens))
        {
            return Err(StoreError::DelegationTransition);
        }
        tx.commit().await?;
        Ok(DelegatedResultContent {
            task: task.into(),
            hash: expected,
            model_hash: decode_hash(model)?,
            tokens: uint(tokens)?,
            text,
        })
    }
}

/// Read-only durable observation of an existing local agent attempt.
/// This is not a launch, peer authentication, credential grant or proof
/// of physical effects. The principal must still observe those separately.
impl Instance {
    pub async fn running_agent_lease(&self,uid:u32,session:&SessionId,run:&RunId,
        k:&DelegationAttemptKey,f:&DelegationFence,authenticated_spki:[u8;32],now:u64)
        ->Result<(u64,u64)>{
        if k.placement.remote||!valid_hash(&authenticated_spki)||k.lease.acquired_ms>now{
            return Err(StoreError::DelegationTransition);
        }
        let mut tx=self.pool.begin().await?;
        let owner=owner(&mut tx,uid,&PreferenceScope::Session(session.clone())).await?;
        let (state,seq)=attempt_on(&mut tx,&owner,session,run,k,now).await?;
        if state!="running"||seq==0{return Err(StoreError::DelegationTransition);}
        current_on(&mut tx,&owner,session,run,k,f,now,true).await?;
        let deadline = peer_deadline_on(&mut tx, &owner, session, run, k, authenticated_spki, now).await?;
        tx.commit().await?;Ok((seq,deadline))
    }
}

impl Instance {
    /// Fresh F01/F21 observation for the original bound remote job only.
    /// No resume/replay, authentication or permission is created by a read.
    pub async fn running_remote_agent_lease(
        &self, uid: u32, session: &SessionId, run: &RunId,
        k: &DelegationAttemptKey, f: &DelegationFence, binding: &RemoteAgentBinding, now: u64,
    ) -> Result<(u64, u64)> {
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(session.clone())).await?;
        let (state, seq) = attempt_on(&mut tx, &owner, session, run, k, now).await?;
        if state != "running" || seq == 0 {
            return Err(StoreError::DelegationTransition);
        }
        current_on(&mut tx, &owner, session, run, k, f, now, true).await?;
        require_remote_binding_on(&mut tx, &owner, run, k, Some(binding)).await?;
        let deadline = check_remote_binding_on(&mut tx, uid, &owner, session, run, k, f, binding, now).await?;
        tx.commit().await?;
        Ok((seq, deadline))
    }
}
