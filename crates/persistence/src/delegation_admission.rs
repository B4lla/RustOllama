//! Offline placement, atomic logical reservation and dependency propagation.
//! No worker launch, transport, measured compatibility or authenticated grants.
use crate::cas_metadata::{decode_hash, valid_hash, valid_id};
use crate::delegation_fan_in::input_summary_on;
use crate::delegation_workflow::{GateState, gate_on};
use crate::revision_metadata::current_workspace_snapshot_on;
use crate::scheduled_jobs::{int, owner, uint};
use crate::{
    FanInLimits, Instance, NodeKey, PreferenceScope, ResourceKind, ResourceReservation, Result,
    StoreError, WorkspaceSnapshot,
};
use ai_domain::{RunId, SessionId};
use sqlx::{Sqlite, Transaction};
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DelegationFence {
    pub workspace: WorkspaceSnapshot,
    pub policy_hash: [u8; 32],
    pub spec_hash: [u8; 32],
    pub model_selector_hash: [u8; 32],
    pub grants_hash: [u8; 32],
}
/// Host-reviewed candidate. Compatibility, remote/local classification and
/// requested bytes are host declarations, not inferred from device type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentPlacement {
    pub node: NodeKey,
    pub inventory: u64,
    pub domain: String,
    pub device: String,
    pub capability_hash: [u8; 32],
    pub model_hash: [u8; 32],
    pub model_selector_hash: [u8; 32],
    pub bytes: u64,
    pub remote: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlacementMode {
    RemoteFirst,
    LocalOnly,
    RemoteOnly,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacementChoice {
    pub placement: AgentPlacement,
    pub reservable_bytes: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DelegationAttemptKey {
    pub task: String,
    pub attempt: String,
    pub lease: ResourceReservation,
    pub placement: AgentPlacement,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DelegationReadiness {
    Ready,
    WaitingDependencies,
    WaitingForUser,
    Blocked,
    ParallelLimit,
    Stale,
    Expired,
    Terminal,
    UnsupportedWrite,
}
fn placement_ok(p: &AgentPlacement) -> bool {
    valid_id(&p.node.id)
        && p.node.epoch > 0
        && p.inventory > 0
        && valid_id(&p.domain)
        && valid_id(&p.device)
        && p.bytes > 0
        && [&p.capability_hash, &p.model_hash, &p.model_selector_hash]
            .iter()
            .all(|h| valid_hash(h))
}
pub(super) async fn readiness_on(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    session: &SessionId,
    run: &RunId,
    task: &str,
    f: &DelegationFence,
    now: u64,
) -> Result<DelegationReadiness> {
    if !valid_id(task)
        || [
            &f.policy_hash,
            &f.spec_hash,
            &f.model_selector_hash,
            &f.grants_hash,
        ]
        .iter()
        .any(|h| !valid_hash(h))
    {
        return Err(StoreError::DelegationTransition);
    }
    let row:Option<(String,String,i64,i64,Vec<u8>,Vec<u8>,Vec<u8>,Vec<u8>,String,String,i64,i64,i64,String,String)>=sqlx::query_as(
        "SELECT b.workspace_id,b.revision_id,b.deadline_ms,t.deadline_ms,b.policy_hash,t.spec_hash,t.model_selector_hash,t.grants_hash,t.access,s.state,r.last_ms,z.sealed_ms,b.max_parallel,r.state,b.session_id FROM delegation_budget b JOIN delegated_task t USING(owner_id,run_id) JOIN delegated_task_status s USING(owner_id,run_id,task_id) JOIN delegated_task_seal z USING(owner_id,run_id,task_id) JOIN run r USING(owner_id,run_id) WHERE b.owner_id=? AND b.run_id=? AND t.task_id=?")
        .bind(owner).bind(run.as_str()).bind(task).fetch_optional(&mut **tx).await?;
    let (
        workspace,
        revision,
        deadline,
        task_deadline,
        policy,
        spec,
        model,
        grants,
        access,
        state,
        last,
        sealed,
        parallel,
        run_state,
        sid,
    ) = row.ok_or(StoreError::DelegationTransition)?;
    if sid != session.as_str() {
        return Err(StoreError::DelegationTransition);
    }
    let at = int(now)?;
    if last > at || sealed > at {
        return Err(StoreError::DelegationTransition);
    }
    if state != "queued"
        || matches!(
            run_state.as_str(),
            "completed" | "failed" | "cancelled" | "interrupted"
        )
    {
        return Ok(DelegationReadiness::Terminal);
    }
    if at >= deadline || at >= task_deadline {
        return Ok(DelegationReadiness::Expired);
    }
    if workspace != f.workspace.workspace_id
        || revision != f.workspace.head.id
        || decode_hash(policy)? != f.policy_hash
        || decode_hash(spec)? != f.spec_hash
        || decode_hash(model)? != f.model_selector_hash
        || decode_hash(grants)? != f.grants_hash
        || current_workspace_snapshot_on(tx, owner, &PreferenceScope::Session(session.clone()))
            .await?
            .as_ref()
            != Some(&f.workspace)
    {
        return Ok(DelegationReadiness::Stale);
    }
    if access != "read_only" {
        return Ok(DelegationReadiness::UnsupportedWrite);
    }
    match gate_on(tx, owner, run, task, now).await? {
        GateState::Ready => {}
        GateState::Waiting => return Ok(DelegationReadiness::WaitingForUser),
        GateState::Blocked => return Ok(DelegationReadiness::Blocked),
    }
    let (bad,waiting):(i64,i64)=sqlx::query_as("SELECT coalesce(max(s.state IN ('rejected','failed','blocked','cancelled')),0),coalesce(max(s.state<>'accepted'),0) FROM delegated_dependency d JOIN delegated_task_status s ON s.owner_id=d.owner_id AND s.run_id=d.run_id AND s.task_id=d.depends_on WHERE d.owner_id=? AND d.run_id=? AND d.task_id=?")
        .bind(owner).bind(run.as_str()).bind(task).fetch_one(&mut **tx).await?;
    if bad != 0 {
        return Ok(DelegationReadiness::Blocked);
    }
    if waiting != 0 {
        return Ok(DelegationReadiness::WaitingDependencies);
    }
    let missing:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM delegated_dependency d WHERE d.owner_id=? AND d.run_id=? AND d.task_id=? AND NOT EXISTS(SELECT 1 FROM delegated_result x JOIN delegated_placement p USING(owner_id,run_id,task_id) WHERE x.owner_id=d.owner_id AND x.run_id=d.run_id AND x.task_id=d.depends_on AND x.model_hash=p.model_hash AND x.patch_hash IS NULL))").bind(owner).bind(run.as_str()).bind(task).fetch_one(&mut **tx).await?;
    if missing != 0 {
        return Ok(DelegationReadiness::Stale);
    }
    // Unknown counts against parallelism until explicit reconciliation even
    // if a legacy caller released its resource lease prematurely.
    let occupied:i64=sqlx::query_scalar("SELECT count(*) FROM delegated_task_status WHERE owner_id=? AND run_id=? AND state IN ('reserved','running','cancel_requested','unknown')")
        .bind(owner).bind(run.as_str()).fetch_one(&mut **tx).await?;
    if occupied >= parallel {
        return Ok(DelegationReadiness::ParallelLimit);
    }
    Ok(DelegationReadiness::Ready)
}
async fn capacity_on(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    p: &AgentPlacement,
    now: u64,
    max_age: u64,
    expires: u64,
) -> Result<Option<u64>> {
    if !placement_ok(p) || max_age == 0 || expires <= now {
        return Err(StoreError::DelegationTransition);
    }
    let row:Option<i64>=sqlx::query_scalar("SELECT d.reservable_bytes FROM node_memory_domain d JOIN node_device v USING(owner_id,node_id,epoch,revision_no,domain_id) JOIN node_inventory_revision i USING(owner_id,node_id,epoch,revision_no) JOIN node_inventory_seal z USING(owner_id,node_id,epoch,revision_no) JOIN node_identity_epoch n USING(owner_id,node_id,epoch) WHERE d.owner_id=?1 AND d.node_id=?2 AND d.epoch=?3 AND d.revision_no=?4 AND d.domain_id=?5 AND v.device_id=?6 AND v.capability_hash=?7 AND d.observation='measured' AND d.reservable_bytes>=?8 AND n.revoked_ms IS NULL AND n.paired_ms<=?9 AND n.expires_ms>=?10 AND i.observed_ms<=?9 AND ?9-i.observed_ms<=?11 AND z.sealed_ms<=?9 AND i.revision_no=(SELECT max(q.revision_no) FROM node_inventory_revision q WHERE q.owner_id=i.owner_id AND q.node_id=i.node_id AND q.epoch=i.epoch) AND NOT EXISTS(SELECT 1 FROM resource_lease l WHERE l.owner_id=d.owner_id AND l.node_id=d.node_id AND l.released_ms IS NULL) AND NOT EXISTS(SELECT 1 FROM delegated_attempt a JOIN resource_lease l ON l.owner_id=a.owner_id AND l.lease_id=a.lease_id JOIN delegated_task_status s ON s.owner_id=a.owner_id AND s.run_id=a.run_id AND s.task_id=a.task_id WHERE a.owner_id=d.owner_id AND l.node_id=d.node_id AND s.state IN ('reserved','running','cancel_requested','unknown'))")
        .bind(owner).bind(&p.node.id).bind(int(p.node.epoch)?).bind(int(p.inventory)?).bind(&p.domain).bind(&p.device).bind(p.capability_hash.as_slice()).bind(int(p.bytes)?).bind(int(now)?).bind(int(expires)?).bind(int(max_age)?).fetch_optional(&mut **tx).await?;
    row.map(uint).transpose()
}
impl Instance {
    pub async fn assess_delegation(
        &self,
        uid: u32,
        session: &SessionId,
        run: &RunId,
        task: &str,
        fence: &DelegationFence,
        now: u64,
    ) -> Result<DelegationReadiness> {
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(session.clone())).await?;
        let result = readiness_on(&mut tx, &owner, session, run, task, fence, now).await?;
        tx.commit().await?;
        Ok(result)
    }
    /// Rank explicit compatible candidates only. One occupied node excludes
    /// all its domains conservatively, including supervisor/test/transfer.
    /// No implicit model downgrade or fallback to an external provider.
    pub async fn choose_agent_placement(
        &self,
        uid: u32,
        session: &SessionId,
        run: &RunId,
        task: &str,
        fence: &DelegationFence,
        candidates: &[AgentPlacement],
        mode: PlacementMode,
        now: u64,
        max_age: u64,
        expires: u64,
    ) -> Result<Option<PlacementChoice>> {
        if candidates.len() > 128 || max_age == 0 || expires <= now {
            return Err(StoreError::DelegationTransition);
        }
        let mut unique = BTreeSet::new();
        for p in candidates {
            if !placement_ok(p)
                || p.model_selector_hash != fence.model_selector_hash
                || !unique.insert((&p.node.id, p.node.epoch, p.inventory, &p.device, &p.domain))
            {
                return Err(StoreError::DelegationTransition);
            }
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(session.clone())).await?;
        if readiness_on(&mut tx, &owner, session, run, task, fence, now).await?
            != DelegationReadiness::Ready
        {
            tx.commit().await?;
            return Ok(None);
        }
        let deadline: i64 = sqlx::query_scalar(
            "SELECT deadline_ms FROM delegated_task WHERE owner_id=? AND run_id=? AND task_id=?",
        )
        .bind(&owner)
        .bind(run.as_str())
        .bind(task)
        .fetch_one(&mut *tx)
        .await?;
        if int(expires)? > deadline {
            return Err(StoreError::DelegationTransition);
        }
        let mut choices = Vec::new();
        for p in candidates {
            if (mode == PlacementMode::LocalOnly && p.remote)
                || (mode == PlacementMode::RemoteOnly && !p.remote)
            {
                continue;
            }
            if let Some(reservable_bytes) =
                capacity_on(&mut tx, &owner, p, now, max_age, expires).await?
            {
                choices.push(PlacementChoice {
                    placement: p.clone(),
                    reservable_bytes,
                });
            }
        }
        choices.sort_by(|a, b| {
            b.placement
                .remote
                .cmp(&a.placement.remote)
                .then_with(|| {
                    (b.reservable_bytes - b.placement.bytes)
                        .cmp(&(a.reservable_bytes - a.placement.bytes))
                })
                .then_with(|| a.placement.node.id.cmp(&b.placement.node.id))
                .then_with(|| a.placement.device.cmp(&b.placement.device))
                .then_with(|| a.placement.domain.cmp(&b.placement.domain))
        });
        tx.commit().await?;
        Ok(choices.into_iter().next())
    }
    /// One transaction for lease, attempt, immutable placement and event.
    /// A declaration only, not a fencing token that can launch a runner.
    pub async fn reserve_agent_attempt(
        &mut self,
        uid: u32,
        session: &SessionId,
        run: &RunId,
        task: &str,
        fence: &DelegationFence,
        placement: &AgentPlacement,
        attempt: &str,
        lease_id: &str,
        now: u64,
        expires: u64,
        max_age: u64,
    ) -> Result<DelegationAttemptKey> {
        // Compatibility path for roots only. A nonempty dependency set
        // requires explicit caller-reviewed digest and aggregate limits.
        self.reserve_agent_attempt_inner(
            uid,
            session,
            run,
            task,
            fence,
            placement,
            attempt,
            lease_id,
            now,
            expires,
            max_age,
            FanInLimits {
                max_sources: 1,
                max_bytes: 1,
                max_reported_tokens: 0,
            },
            None,
        )
        .await
    }
    pub async fn reserve_agent_attempt_with_inputs(
        &mut self,
        uid: u32,
        session: &SessionId,
        run: &RunId,
        task: &str,
        fence: &DelegationFence,
        placement: &AgentPlacement,
        attempt: &str,
        lease_id: &str,
        now: u64,
        expires: u64,
        max_age: u64,
        limits: FanInLimits,
        expected_digest: [u8; 32],
    ) -> Result<DelegationAttemptKey> {
        self.reserve_agent_attempt_inner(
            uid,
            session,
            run,
            task,
            fence,
            placement,
            attempt,
            lease_id,
            now,
            expires,
            max_age,
            limits,
            Some(expected_digest),
        )
        .await
    }
    async fn reserve_agent_attempt_inner(
        &mut self,
        uid: u32,
        session: &SessionId,
        run: &RunId,
        task: &str,
        fence: &DelegationFence,
        placement: &AgentPlacement,
        attempt: &str,
        lease_id: &str,
        now: u64,
        expires: u64,
        max_age: u64,
        limits: FanInLimits,
        expected: Option<[u8; 32]>,
    ) -> Result<DelegationAttemptKey> {
        if !valid_id(attempt)
            || !valid_id(lease_id)
            || placement.model_selector_hash != fence.model_selector_hash
        {
            return Err(StoreError::DelegationTransition);
        }
        let inputs = self
            .collect_agent_dependencies(uid, session, run, task, fence, now, limits)
            .await?;
        if expected.is_some_and(|h| h != inputs.digest)
            || (expected.is_none() && (!inputs.results.is_empty() || !inputs.questions.is_empty()))
        {
            return Err(StoreError::DelegationTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(session.clone())).await?;
        if readiness_on(&mut tx, &owner, session, run, task, fence, now).await?
            != DelegationReadiness::Ready
            || capacity_on(&mut tx, &owner, placement, now, max_age, expires)
                .await?
                .is_none()
        {
            return Err(StoreError::DelegationTransition);
        }
        let deadline: i64 = sqlx::query_scalar(
            "SELECT deadline_ms FROM delegated_task WHERE owner_id=? AND run_id=? AND task_id=?",
        )
        .bind(&owner)
        .bind(run.as_str())
        .bind(task)
        .fetch_one(&mut *tx)
        .await?;
        if int(expires)? > deadline {
            return Err(StoreError::DelegationTransition);
        }
        let summary = input_summary_on(
            &mut tx, uid, session, run, task, fence, now, limits, "queued",
        )
        .await?;
        if summary.digest != inputs.digest
            || summary.count != inputs.results.len() as u64
            || summary.bytes != inputs.total_bytes
            || summary.tokens != inputs.reported_tokens
        {
            return Err(StoreError::DelegationTransition);
        }
        let p = placement;
        sqlx::query("INSERT INTO resource_lease(owner_id,lease_id,node_id,epoch,inventory_no,domain_id,work_ref,kind,bytes,acquired_ms,expires_ms) VALUES(?,?,?,?,?,?,?,'agent',?,?,?)")
            .bind(&owner).bind(lease_id).bind(&p.node.id).bind(int(p.node.epoch)?).bind(int(p.inventory)?).bind(&p.domain).bind(attempt).bind(int(p.bytes)?).bind(int(now)?).bind(int(expires)?).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO delegated_attempt VALUES(?,?,?,?,?,?)")
            .bind(&owner)
            .bind(run.as_str())
            .bind(task)
            .bind(attempt)
            .bind(lease_id)
            .bind(int(now)?)
            .execute(&mut *tx)
            .await?;
        sqlx::query("INSERT INTO delegated_placement(owner_id,run_id,task_id,node_id,epoch,inventory_no,device_id,domain_id,capability_hash,model_hash,remote,max_age_ms) VALUES(?,?,?,?,?,?,?,?,?,?,?,?)")
            .bind(&owner).bind(run.as_str()).bind(task).bind(&p.node.id).bind(int(p.node.epoch)?).bind(int(p.inventory)?).bind(&p.device).bind(&p.domain).bind(p.capability_hash.as_slice()).bind(p.model_hash.as_slice()).bind(if p.remote{1_i64}else{0_i64}).bind(int(max_age)?).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO delegated_input_receipt(owner_id,run_id,task_id,input_hash,source_count,total_bytes,reported_tokens,max_sources,max_bytes,max_reported_tokens,recorded_ms) VALUES(?,?,?,?,?,?,?,?,?,?,?)")
            .bind(&owner).bind(run.as_str()).bind(task).bind(summary.digest.as_slice()).bind(int(summary.count)?).bind(int(summary.bytes)?).bind(int(summary.tokens)?)
            .bind(i64::from(limits.max_sources)).bind(int(limits.max_bytes)?).bind(int(limits.max_reported_tokens)?).bind(int(now)?).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO delegated_event(owner_id,run_id,task_id,seq,state,recorded_ms) VALUES(?,?,?,1,'reserved',?)")
            .bind(&owner).bind(run.as_str()).bind(task).bind(int(now)?).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(DelegationAttemptKey {
            task: task.into(),
            attempt: attempt.into(),
            lease: ResourceReservation {
                id: lease_id.into(),
                node: p.node.clone(),
                inventory: p.inventory,
                domain: p.domain.clone(),
                work_ref: attempt.into(),
                kind: ResourceKind::Agent,
                bytes: p.bytes,
                acquired_ms: now,
                expires_ms: expires,
            },
            placement: p.clone(),
        })
    }
    /// Permanently block descendants only of terminal negative dependencies.
    /// Unknown/cancel_requested wait, retaining resources until reconciliation.
    /// Ordinal order allows bounded cascading in a single transaction.
    pub async fn propagate_delegation_blocks(
        &mut self,
        uid: u32,
        session: &SessionId,
        run: &RunId,
        now: u64,
        limit: u32,
    ) -> Result<u64> {
        if !(1..=128).contains(&limit) {
            return Err(StoreError::DelegationTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(session.clone())).await?;
        let exists:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM delegation_budget WHERE owner_id=? AND run_id=? AND session_id=?)").bind(&owner).bind(run.as_str()).bind(session.as_str()).fetch_one(&mut *tx).await?;
        if exists != 1 {
            return Err(StoreError::DelegationTransition);
        }
        let at = int(now)?;
        let reversed:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM delegated_event WHERE owner_id=? AND run_id=? AND recorded_ms>?)").bind(&owner).bind(run.as_str()).bind(at).fetch_one(&mut *tx).await?;
        if reversed != 0 {
            return Err(StoreError::DelegationTransition);
        }
        let mut count = 0u64;
        for _ in 0..limit {
            let next:Option<String>=sqlx::query_scalar("SELECT t.task_id FROM delegated_task t JOIN delegated_task_status s USING(owner_id,run_id,task_id) JOIN delegated_task_seal z USING(owner_id,run_id,task_id) WHERE t.owner_id=? AND t.run_id=? AND s.state='queued' AND z.sealed_ms<=? AND NOT EXISTS(SELECT 1 FROM delegated_attempt a WHERE a.owner_id=t.owner_id AND a.run_id=t.run_id AND a.task_id=t.task_id) AND (EXISTS(SELECT 1 FROM delegated_dependency d JOIN delegated_task_status p ON p.owner_id=d.owner_id AND p.run_id=d.run_id AND p.task_id=d.depends_on WHERE d.owner_id=t.owner_id AND d.run_id=t.run_id AND d.task_id=t.task_id AND p.state IN ('rejected','failed','blocked','cancelled')) OR EXISTS(SELECT 1 FROM delegated_question_state g WHERE g.owner_id=t.owner_id AND g.run_id=t.run_id AND g.task_id=t.task_id AND g.updated_ms<=?4 AND (g.gate_state='blocked' OR (g.gate_state='waiting' AND g.expires_ms<=?4)))) ORDER BY t.ordinal LIMIT 1")
                .bind(&owner).bind(run.as_str()).bind(at).bind(at).fetch_optional(&mut *tx).await?;
            let Some(task) = next else {
                break;
            };
            sqlx::query("INSERT INTO delegated_event(owner_id,run_id,task_id,seq,state,recorded_ms) VALUES(?,?,?,1,'blocked',?)").bind(&owner).bind(run.as_str()).bind(task).bind(at).execute(&mut *tx).await?;
            count += 1;
        }
        tx.commit().await?;
        Ok(count)
    }
}
