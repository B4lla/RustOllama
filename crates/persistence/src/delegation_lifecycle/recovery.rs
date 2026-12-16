//! Historical F01/F21 recovery under the trusted local instance lease.
//! Readback cannot authorize a new dispatch; all writes require independent
//! cessation and release evidence. No second attempt ledger.
use super::*;
use crate::{AgentPlacement, NodeKey, ResourceReservation};
use ai_domain::WorkspaceId;
use sqlx::Row;

struct Loaded {
    key: DelegationAttemptKey,
    binding: RemoteAgentBinding,
    state: String,
    seq: u64,
    status: RemoteAgentRecoveryStatus,
}

async fn historical_owner(
    tx: &mut Transaction<'_, Sqlite>, uid: u32, session: &SessionId, run: &RunId,
) -> Result<String> {
    // Cleanup is intentionally independent from the live session preference
    // scope; session closure must not make an occupied node unrecoverable.
    sqlx::query_scalar(
        "SELECT l.owner_id FROM local_owner l JOIN run_session rs USING(owner_id)
         JOIN delegation_budget b ON b.owner_id=rs.owner_id AND b.run_id=rs.run_id AND b.session_id=rs.session_id
         WHERE l.singleton=1 AND l.linux_uid=? AND rs.session_id=? AND rs.run_id=?"
    ).bind(i64::from(uid)).bind(session.as_str()).bind(run.as_str())
     .fetch_optional(&mut **tx).await?.ok_or(StoreError::DelegationTransition)
}

async fn load_on(
    tx: &mut Transaction<'_, Sqlite>, owner: &str, session: &SessionId,
    run: &RunId, locator: &RemoteAgentRecoveryRef, now: u64,
) -> Result<Loaded> {
    if [&locator.task, &locator.attempt, &locator.lease_id, &locator.snapshot_id]
        .iter().any(|id| !valid_id(id))
        || !valid_hash(&locator.authenticated_spki) || !valid_hash(&locator.protocol_binding) {
        return Err(StoreError::DelegationTransition);
    }
    let row = sqlx::query(
        "SELECT l.node_id,l.epoch,l.inventory_no,l.domain_id,l.bytes AS resource_bytes,
         l.acquired_ms AS resource_acquired,l.expires_ms AS resource_expires,
         l.released_ms AS resource_released,l.release_evidence AS resource_evidence,
         p.device_id,p.capability_hash,p.model_hash,t.model_selector_hash,
         s.workspace_id,s.revision_id,s.policy_hash,s.bytes AS snapshot_bytes,
         s.acquired_ms AS snapshot_acquired,s.expires_ms AS snapshot_expires,
         s.released_ms AS snapshot_released,s.release_evidence AS snapshot_evidence,
         x.receipt_id,x.manifest_hash,x.bytes_received,x.evidence_hash,
         x.recorded_ms AS transfer_recorded,n.spki_hash
         FROM delegated_attempt a JOIN delegation_budget b USING(owner_id,run_id)
         JOIN delegated_task t USING(owner_id,run_id,task_id)
         JOIN delegated_placement p USING(owner_id,run_id,task_id)
         JOIN resource_lease l ON l.owner_id=a.owner_id AND l.lease_id=a.lease_id
         JOIN workspace_snapshot_lease s ON s.owner_id=a.owner_id AND s.work_ref=a.attempt_id
              AND s.node_id=l.node_id AND s.epoch=l.epoch
         JOIN workspace_transfer_receipt x ON x.owner_id=s.owner_id AND x.snapshot_id=s.snapshot_id
         JOIN workspace_revision w ON w.owner_id=s.owner_id AND w.workspace_id=s.workspace_id AND w.revision_id=s.revision_id
         JOIN node_identity_epoch n ON n.owner_id=l.owner_id AND n.node_id=l.node_id AND n.epoch=l.epoch
         WHERE a.owner_id=?1 AND a.run_id=?2 AND a.task_id=?3 AND a.attempt_id=?4
         AND a.lease_id=?5 AND b.session_id=?6 AND s.snapshot_id=?7
         AND l.kind='agent' AND l.work_ref=a.attempt_id AND p.remote=1
         AND p.node_id=l.node_id AND p.epoch=l.epoch AND p.inventory_no=l.inventory_no AND p.domain_id=l.domain_id
         AND s.workspace_id=b.workspace_id AND s.revision_id=b.revision_id AND s.policy_hash=b.policy_hash
         AND x.status='verified' AND x.manifest_hash=w.manifest_hash AND x.bytes_received=s.bytes
         AND n.spki_hash=?8"
    ).bind(owner).bind(run.as_str()).bind(&locator.task).bind(&locator.attempt)
     .bind(&locator.lease_id).bind(session.as_str()).bind(&locator.snapshot_id)
     .bind(locator.authenticated_spki.as_slice())
     .fetch_optional(&mut **tx).await?.ok_or(StoreError::DelegationTransition)?;
    let number = |name: &str| -> Result<u64> { uint(row.try_get::<i64, _>(name)?) };
    let hash = |name: &str| -> Result<[u8; 32]> { decode_hash(row.try_get::<Vec<u8>, _>(name)?) };
    let node = NodeKey { id: row.try_get("node_id")?, epoch: number("epoch")? };
    let lease = ResourceReservation {
        id: locator.lease_id.clone(), node: node.clone(), inventory: number("inventory_no")?,
        domain: row.try_get("domain_id")?, work_ref: locator.attempt.clone(), kind: ResourceKind::Agent,
        bytes: number("resource_bytes")?, acquired_ms: number("resource_acquired")?,
        expires_ms: number("resource_expires")?,
    };
    let key = DelegationAttemptKey {
        task: locator.task.clone(), attempt: locator.attempt.clone(),
        placement: AgentPlacement {
            node: node.clone(), inventory: lease.inventory, domain: lease.domain.clone(),
            device: row.try_get("device_id")?, capability_hash: hash("capability_hash")?,
            model_hash: hash("model_hash")?, model_selector_hash: hash("model_selector_hash")?,
            bytes: lease.bytes, remote: true,
        }, lease,
    };
    let binding = RemoteAgentBinding {
        snapshot: SnapshotDraft {
            id: locator.snapshot_id.clone(),
            workspace: WorkspaceId::parse(&row.try_get::<String, _>("workspace_id")?)
                .map_err(|_| StoreError::Integrity)?,
            revision: row.try_get("revision_id")?, node, work_ref: locator.attempt.clone(),
            policy_hash: hash("policy_hash")?, bytes: number("snapshot_bytes")?,
            acquired_ms: number("snapshot_acquired")?, expires_ms: number("snapshot_expires")?,
        },
        transfer: TransferDraft {
            id: row.try_get("receipt_id")?, manifest_hash: hash("manifest_hash")?,
            bytes_received: number("bytes_received")?, status: TransferStatus::Verified,
            evidence_hash: hash("evidence_hash")?,
        },
        authenticated_spki: hash("spki_hash")?, protocol_binding: locator.protocol_binding,
    };
    let (state, seq) = attempt_on(tx, owner, session, run, &key, now).await?;
    if key.lease.acquired_ms > now || binding.snapshot.acquired_ms > now
        || number("transfer_recorded")? > now {
        return Err(StoreError::DelegationTransition);
    }
    let started: Option<(Option<Vec<u8>> ,)> = sqlx::query_as(
        "SELECT evidence_hash FROM delegated_event WHERE owner_id=? AND run_id=? AND task_id=? AND state='running'"
    ).bind(owner).bind(run.as_str()).bind(&key.task).fetch_optional(&mut **tx).await?;
    let bound = match started {
        Some((Some(digest),)) => {
            if decode_hash(digest)? != binding.digest(&key)? {
                return Err(StoreError::DelegationTransition);
            }
            true
        },
        // A legacy running event is not a recoverable bound remote job.
        Some(_) => return Err(StoreError::DelegationTransition),
        None => {
            // No committed start digest. Only one snapshot in the entire
            // attempt history permits this conservative reconciliation;
            // otherwise require explicit operator investigation.
            let count: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM workspace_snapshot_lease WHERE owner_id=? AND work_ref=? AND node_id=? AND epoch=?"
            ).bind(owner).bind(&key.attempt).bind(&key.lease.node.id)
             .bind(int(key.lease.node.epoch)?).fetch_one(&mut **tx).await?;
            if count != 1 { return Err(StoreError::DelegationTransition); }
            false
        }
    };
    let released: Option<i64> = row.try_get("resource_released")?;
    let snapshot_released: Option<i64> = row.try_get("snapshot_released")?;
    let resource_evidence: Option<Vec<u8>> = row.try_get("resource_evidence")?;
    let snapshot_evidence: Option<Vec<u8>> = row.try_get("snapshot_evidence")?;
    let status = match (released, snapshot_released, resource_evidence, snapshot_evidence) {
        (None, None, None, None)
            if matches!(state.as_str(), "reserved" | "running" | "cancel_requested" | "unknown") =>
            RemoteAgentRecoveryStatus::Held { bound },
        (Some(at), Some(snapshot_at), Some(e), Some(se)) if at == snapshot_at && e == se => {
            let at = uint(at)?;
            let evidence = decode_hash(e)?;
            if at > now || !valid_hash(&evidence) {
                return Err(StoreError::Integrity);
            }
            match state.as_str() {
                "failed" | "cancelled" => {
                    let terminal: (i64, Option<Vec<u8>>) = sqlx::query_as(
                        "SELECT recorded_ms,evidence_hash FROM delegated_event WHERE owner_id=? AND run_id=? AND task_id=? AND seq=?"
                    ).bind(owner).bind(run.as_str()).bind(&key.task).bind(int(seq)?).fetch_one(&mut **tx).await?;
                    if uint(terminal.0)? != at || terminal.1.as_deref() != Some(evidence.as_slice()) {
                        return Err(StoreError::DelegationTransition);
                    }
                    RemoteAgentRecoveryStatus::Stopped {
                        bound, stop: if state == "failed" { AgentStop::Failed } else { AgentStop::Cancelled },
                        evidence, recorded_ms: at,
                    }
                }
                "awaiting_review" | "accepted" | "rejected" if bound => {
                    let (result, model, recorded, review_at): (Vec<u8>, Vec<u8>, i64, i64) = sqlx::query_as(
                        "SELECT r.result_hash,r.model_hash,r.recorded_ms,e.recorded_ms FROM delegated_result r
                         JOIN delegated_event e USING(owner_id,run_id,task_id)
                         WHERE r.owner_id=? AND r.run_id=? AND r.task_id=? AND r.session_id=?
                         AND e.state='awaiting_review' AND r.patch_hash IS NULL"
                    ).bind(owner).bind(run.as_str()).bind(&key.task).bind(session.as_str()).fetch_one(&mut **tx).await?;
                    if uint(recorded)? != at || uint(review_at)? != at || decode_hash(model)? != key.placement.model_hash {
                        return Err(StoreError::DelegationTransition);
                    }
                    RemoteAgentRecoveryStatus::ResultRecorded {
                        result_hash: decode_hash(result)?, evidence, recorded_ms: at,
                    }
                }
                _ => return Err(StoreError::DelegationTransition),
            }
        }
        // Inconsistent or out-of-band partial releases are never repaired
        // or silently interpreted as success by this recovery path.
        _ => return Err(StoreError::DelegationTransition),
    };
    Ok(Loaded { key, binding, state, seq, status })
}
fn recovery_evidence(loaded: &Loaded, physical: [u8; 32], bound: bool) -> Result<[u8; 32]> {
    if !valid_hash(&physical) { return Err(StoreError::DelegationTransition); }
    if bound { return Ok(physical); }
    // With no original start event, at least bind this explicit settlement
    // to the exact proposed checkpoint and physical observation. The digest
    // is not evidence that the start was ever committed.
    let mut hash = Sha256::new();
    hash.update(b"rustollama/f21/unstarted-remote-stop/v1\0");
    hash.update(loaded.binding.digest(&loaded.key)?);
    hash.update(physical);
    Ok(hash.finalize().into())
}

impl Instance {
    /// Resolve historical authority by local UID, original run/session and
    /// immutable DB rows. Does not read result bodies or issue live leases.
    pub async fn inspect_remote_agent_recovery(
        &self, uid: u32, session: &SessionId, run: &RunId,
        locator: &RemoteAgentRecoveryRef, now: u64,
    ) -> Result<RemoteAgentRecoveryStatus> {
        let mut tx = self.pool.begin().await?;
        let owner = historical_owner(&mut tx, uid, session, run).await?;
        let loaded = load_on(&mut tx, &owner, session, run, locator, now).await?;
        tx.commit().await?;
        Ok(loaded.status)
    }

    /// Explicit stopped-tree recovery only; no result synthesis or replay.
    /// Exact repeat of a previously committed cleanup returns its readback
    /// without writing another event. Never converts a reviewed result.
    pub async fn reconcile_remote_agent_recovery_stop(
        &mut self, uid: u32, session: &SessionId, run: &RunId,
        locator: &RemoteAgentRecoveryRef, stop: AgentStop, physical: [u8; 32], now: u64,
    ) -> Result<RemoteAgentRecoveryStatus> {
        let mut tx = self.pool.begin().await?;
        let owner = historical_owner(&mut tx, uid, session, run).await?;
        let loaded = load_on(&mut tx, &owner, session, run, locator, now).await?;
        let bound = match &loaded.status {
            RemoteAgentRecoveryStatus::Held { bound } => *bound,
            RemoteAgentRecoveryStatus::Stopped { bound, stop: previous, evidence, .. } => {
                if *previous != stop || *evidence != recovery_evidence(&loaded, physical, *bound)? {
                    return Err(StoreError::DelegationTransition);
                }
                tx.commit().await?;
                return Ok(loaded.status);
            }
            RemoteAgentRecoveryStatus::ResultRecorded { .. } => return Err(StoreError::DelegationTransition),
        };
        let evidence = recovery_evidence(&loaded, physical, bound)?;
        let mut seq = loaded.seq;
        if loaded.state != "unknown" {
            event(&mut tx, &owner, run, &loaded.key, seq, "unknown", now, None).await?;
            seq = seq.checked_add(1).ok_or(StoreError::IntegerRange)?;
        }
        release_snapshot_on(&mut tx, &owner, &loaded.binding.snapshot, evidence, now).await?;
        release(&mut tx, &owner, &loaded.key, evidence, now).await?;
        event(&mut tx, &owner, run, &loaded.key, seq,
            if stop == AgentStop::Failed { "failed" } else { "cancelled" }, now, Some(evidence)).await?;
        tx.commit().await?;
        Ok(RemoteAgentRecoveryStatus::Stopped { bound, stop, evidence, recorded_ms: now })
    }
}
