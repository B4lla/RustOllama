//! Offline tool intent, decision and audit metadata. NO dispatch API, token,
//! effective grant, authenticated actor, or tool invocation. Never interpret
//! an approved declaration as permission to execute a tool.
use crate::cas_metadata::{decode_hash, valid_hash, valid_id};
use crate::scheduled_jobs::{int, owner, uint};
use crate::{Instance, PreferenceScope, Result, StoreError, ToolAction};
use ai_domain::{RunId, SessionId};
use sqlx::{Sqlite, Transaction};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolIntent {
    pub call_id: String,
    pub run: RunId,
    pub session: SessionId,
    pub idempotency_key: String,
    pub tool_id: String,
    pub action: ToolAction,
    pub schema_hash: [u8; 32],
    pub args_hash: [u8; 32],
    pub target_hash: [u8; 32],
    pub policy_hash: [u8; 32],
    pub workspace_revision: Option<[u8; 32]>,
    pub account_epoch: Option<u64>,
    pub created_ms: u64,
    pub deadline_ms: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeclaredDecision {
    Approved,
    Denied,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolDecision {
    pub approval_id: String,
    pub actor_ref: String,
    pub decision: DeclaredDecision,
    pub issued_ms: u64,
    pub expires_ms: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolJournalState {
    Pending,
    Denied,
    DispatchIntent,
    Unknown,
    Succeeded,
    Failed,
    Cancelled,
}
impl ToolJournalState {
    fn parse(s: &str) -> Result<Self> {
        match s {
            "pending" => Ok(Self::Pending),
            "denied" => Ok(Self::Denied),
            "dispatch_intent" => Ok(Self::DispatchIntent),
            "unknown" => Ok(Self::Unknown),
            "succeeded" => Ok(Self::Succeeded),
            "failed" => Ok(Self::Failed),
            "cancelled" => Ok(Self::Cancelled),
            _ => Err(StoreError::Integrity),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolIntentSummary {
    pub call_id: String,
    pub run: RunId,
    pub action: ToolAction,
    pub state: ToolJournalState,
    pub created_ms: u64,
    pub deadline_ms: u64,
    pub decision: Option<DeclaredDecision>,
    pub decision_expires_ms: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolIntentPage {
    pub records: Vec<ToolIntentSummary>,
    pub next: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolAuditEvent {
    pub sequence: u64,
    pub state: ToolJournalState,
    pub recorded_ms: u64,
    pub has_approval: bool,
    pub has_evidence: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolRecoveryReport {
    pub quarantined: u64,
    pub closed_pending: u64,
    pub more: bool,
}

pub(super) fn validate_intent(d: &ToolIntent) -> Result<()> {
    if !valid_id(&d.call_id)
        || !valid_id(&d.idempotency_key)
        || !valid_id(&d.tool_id)
        || [&d.schema_hash, &d.args_hash, &d.target_hash, &d.policy_hash]
            .iter()
            .any(|h| !valid_hash(h))
        || d.workspace_revision
            .as_ref()
            .is_some_and(|h| !valid_hash(h))
        || d.account_epoch == Some(0)
        || d.deadline_ms <= d.created_ms
    {
        return Err(StoreError::AuthorityTransition);
    }
    int(d.deadline_ms)?;
    d.account_epoch.map(int).transpose()?;
    Ok(())
}
async fn session_owner(
    tx: &mut Transaction<'_, Sqlite>,
    uid: u32,
    session: &SessionId,
) -> Result<String> {
    owner(tx, uid, &PreferenceScope::Session(session.clone())).await
}
/// Compare the complete reviewed intent, not only an ID or a hash.
pub(super) async fn exact_intent(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    d: &ToolIntent,
) -> Result<bool> {
    let n:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tool_call_intent WHERE owner_id=? AND call_id=? AND run_id=? AND session_id=? AND idempotency_key=? AND tool_id=? AND action=? AND schema_hash=? AND args_hash=? AND target_hash=? AND effective_policy_hash=? AND workspace_revision_hash IS ? AND account_epoch IS ? AND created_ms=? AND deadline_ms=?)")
        .bind(owner).bind(&d.call_id).bind(d.run.as_str()).bind(d.session.as_str()).bind(&d.idempotency_key).bind(&d.tool_id)
        .bind(d.action.as_str()).bind(d.schema_hash.as_slice()).bind(d.args_hash.as_slice()).bind(d.target_hash.as_slice()).bind(d.policy_hash.as_slice())
        .bind(d.workspace_revision.as_ref().map(|h|h.as_slice())).bind(d.account_epoch.map(int).transpose()?)
        .bind(int(d.created_ms)?).bind(int(d.deadline_ms)?).fetch_one(&mut **tx).await?;
    Ok(n == 1)
}
async fn require_call(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    session: &SessionId,
    call: &str,
) -> Result<()> {
    if !valid_id(call) {
        return Err(StoreError::AuthorityTransition);
    }
    let n:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tool_call_intent WHERE owner_id=? AND session_id=? AND call_id=?)")
        .bind(owner).bind(session.as_str()).bind(call).fetch_one(&mut **tx).await?;
    if n == 1 {
        Ok(())
    } else {
        Err(StoreError::AuthorityTransition)
    }
}
fn decision(s: &str) -> Result<DeclaredDecision> {
    match s {
        "approved" => Ok(DeclaredDecision::Approved),
        "denied" => Ok(DeclaredDecision::Denied),
        _ => Err(StoreError::Integrity),
    }
}
impl Instance {
    /// Returns true for a new immutable intent, false for an exact retry.
    /// A reused ID/key with any changed reviewed field fails closed.
    pub async fn record_tool_intent(&mut self, uid: u32, d: &ToolIntent) -> Result<bool> {
        validate_intent(d)?;
        let mut tx = self.pool.begin().await?;
        let owner = session_owner(&mut tx, uid, &d.session).await?;
        if exact_intent(&mut tx, &owner, d).await? {
            tx.commit().await?;
            return Ok(false);
        }
        sqlx::query("INSERT INTO tool_call_intent(owner_id,call_id,run_id,session_id,idempotency_key,tool_id,action,schema_hash,args_hash,target_hash,effective_policy_hash,workspace_revision_hash,account_epoch,created_ms,deadline_ms) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)")
            .bind(&owner).bind(&d.call_id).bind(d.run.as_str()).bind(d.session.as_str()).bind(&d.idempotency_key).bind(&d.tool_id)
            .bind(d.action.as_str()).bind(d.schema_hash.as_slice()).bind(d.args_hash.as_slice()).bind(d.target_hash.as_slice()).bind(d.policy_hash.as_slice())
            .bind(d.workspace_revision.as_ref().map(|h|h.as_slice())).bind(d.account_epoch.map(int).transpose()?)
            .bind(int(d.created_ms)?).bind(int(d.deadline_ms)?).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(true)
    }

    /// Record one declared decision against the complete reviewed intent.
    /// Approved remains pending (not runnable); denial and its first audit
    /// event commit together. This method cannot authenticate the actor.
    pub async fn record_tool_decision(
        &mut self,
        uid: u32,
        reviewed: &ToolIntent,
        d: &ToolDecision,
    ) -> Result<()> {
        validate_intent(reviewed)?;
        // Connector decisions must use the exact catalog/schema/argument path.
        if reviewed.account_epoch.is_some() {
            return Err(StoreError::AuthorityTransition);
        }
        if !valid_id(&d.approval_id)
            || !valid_id(&d.actor_ref)
            || d.issued_ms < reviewed.created_ms
            || d.expires_ms > reviewed.deadline_ms
            || d.expires_ms <= d.issued_ms
            || d.expires_ms - d.issued_ms > 300_000
        {
            return Err(StoreError::AuthorityTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = session_owner(&mut tx, uid, &reviewed.session).await?;
        if !exact_intent(&mut tx, &owner, reviewed).await? {
            return Err(StoreError::AuthorityTransition);
        }
        let active:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tool_call_intent i JOIN run r USING(owner_id,run_id) JOIN tool_call_status s USING(owner_id,call_id) WHERE i.owner_id=? AND i.call_id=? AND s.state='pending' AND r.state NOT IN ('completed','failed','cancelled','interrupted') AND r.last_ms<=?)")
            .bind(&owner).bind(&reviewed.call_id).bind(int(d.issued_ms)?).fetch_one(&mut *tx).await?;
        if active != 1 {
            return Err(StoreError::AuthorityTransition);
        }
        sqlx::query("INSERT INTO tool_approval(owner_id,approval_id,call_id,actor_ref,decision,issued_ms,expires_ms) VALUES(?,?,?,?,?,?,?)")
            .bind(&owner).bind(&d.approval_id).bind(&reviewed.call_id).bind(&d.actor_ref)
            .bind(match d.decision { DeclaredDecision::Approved=>"approved",DeclaredDecision::Denied=>"denied" })
            .bind(int(d.issued_ms)?).bind(int(d.expires_ms)?).execute(&mut *tx).await?;
        if d.decision == DeclaredDecision::Denied {
            sqlx::query("INSERT INTO tool_call_event(owner_id,call_id,seq,state,recorded_ms) VALUES(?,?,1,'denied',?)")
                .bind(&owner).bind(&reviewed.call_id).bind(int(d.issued_ms)?).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Withdraw a pending intent, even if a decision was declared. The
    /// immutable approval remains in history, but terminal intent cannot
    /// dispatch. This is not revocation of a runtime grant or cancellation
    /// of an already-dispatched operation.
    pub async fn cancel_tool_intent(
        &mut self,
        uid: u32,
        reviewed: &ToolIntent,
        now: u64,
    ) -> Result<()> {
        validate_intent(reviewed)?;
        let mut tx = self.pool.begin().await?;
        let owner = session_owner(&mut tx, uid, &reviewed.session).await?;
        if !exact_intent(&mut tx, &owner, reviewed).await? {
            return Err(StoreError::AuthorityTransition);
        }
        let n=sqlx::query("INSERT INTO tool_call_event(owner_id,call_id,seq,state,recorded_ms) SELECT i.owner_id,i.call_id,1,'cancelled',?1 FROM tool_call_intent i JOIN tool_call_status s USING(owner_id,call_id) WHERE i.owner_id=?2 AND i.call_id=?3 AND s.state='pending' AND i.created_ms<=?1 AND NOT EXISTS(SELECT 1 FROM tool_approval a WHERE a.owner_id=i.owner_id AND a.call_id=i.call_id AND a.issued_ms>?1)")
            .bind(int(now)?).bind(&owner).bind(&reviewed.call_id).execute(&mut *tx).await?.rows_affected();
        if n != 1 {
            return Err(StoreError::AuthorityTransition);
        }
        tx.commit().await?;
        Ok(())
    }

    /// Offline recovery, before admission, only under the instance lease.
    /// Dispatch intents become unknown, never successful, failed or replayed.
    /// Close pending declarations past absolute deadline or approval expiry.
    /// One shared bounded batch; closed sessions need a separate future API.
    pub async fn recover_tool_journal(
        &mut self,
        uid: u32,
        session: &SessionId,
        now: u64,
        limit: u32,
    ) -> Result<ToolRecoveryReport> {
        if !(1..=128).contains(&limit) {
            return Err(StoreError::AuthorityTransition);
        }
        let now = int(now)?;
        let mut tx = self.pool.begin().await?;
        let owner = session_owner(&mut tx, uid, session).await?;
        let reversed:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tool_call_event e JOIN tool_call_intent i USING(owner_id,call_id) JOIN tool_call_status s USING(owner_id,call_id) WHERE i.owner_id=? AND i.session_id=? AND s.state='dispatch_intent' AND e.recorded_ms>?)")
            .bind(&owner).bind(session.as_str()).bind(now).fetch_one(&mut *tx).await?;
        if reversed != 0 {
            return Err(StoreError::AuthorityTransition);
        }
        let quarantined=sqlx::query("INSERT INTO tool_call_event(owner_id,call_id,seq,state,recorded_ms) SELECT i.owner_id,i.call_id,2,'unknown',?1 FROM tool_call_intent i JOIN tool_call_status s USING(owner_id,call_id) WHERE i.owner_id=?2 AND i.session_id=?3 AND s.state='dispatch_intent' ORDER BY i.call_id LIMIT ?4")
            .bind(now).bind(&owner).bind(session.as_str()).bind(i64::from(limit)).execute(&mut *tx).await?.rows_affected();
        let remaining = u64::from(limit)
            .checked_sub(quarantined)
            .ok_or(StoreError::Integrity)?;
        let closed_pending=sqlx::query("INSERT INTO tool_call_event(owner_id,call_id,seq,state,recorded_ms) SELECT i.owner_id,i.call_id,1,'cancelled',?1 FROM tool_call_intent i JOIN tool_call_status s USING(owner_id,call_id) LEFT JOIN tool_approval a USING(owner_id,call_id) WHERE i.owner_id=?2 AND i.session_id=?3 AND s.state='pending' AND (i.deadline_ms<=?1 OR a.expires_ms<=?1) AND i.created_ms<=?1 AND (a.issued_ms IS NULL OR a.issued_ms<=?1) ORDER BY i.call_id LIMIT ?4")
            .bind(now).bind(&owner).bind(session.as_str()).bind(int(remaining)?).execute(&mut *tx).await?.rows_affected();
        let more:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tool_call_intent i JOIN tool_call_status s USING(owner_id,call_id) LEFT JOIN tool_approval a USING(owner_id,call_id) WHERE i.owner_id=?1 AND i.session_id=?2 AND (s.state='dispatch_intent' OR (s.state='pending' AND (i.deadline_ms<=?3 OR a.expires_ms<=?3))))")
            .bind(&owner).bind(session.as_str()).bind(now).fetch_one(&mut *tx).await?;
        tx.commit().await?;
        Ok(ToolRecoveryReport {
            quarantined,
            closed_pending,
            more: more != 0,
        })
    }

    /// Redacted metadata, exact live session, keyset paging. No args, hashes,
    /// actor identifiers, approvals as tokens, or evidence payloads.
    pub async fn list_tool_intents(
        &self,
        uid: u32,
        session: &SessionId,
        after: Option<&str>,
        limit: u32,
    ) -> Result<ToolIntentPage> {
        if !(1..=64).contains(&limit) || after.is_some_and(|v| !valid_id(v)) {
            return Err(StoreError::AuthorityTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = session_owner(&mut tx, uid, session).await?;
        let rows:Vec<(String,String,String,String,i64,i64,Option<String>,Option<i64>)>=sqlx::query_as("SELECT i.call_id,i.run_id,i.action,s.state,i.created_ms,i.deadline_ms,a.decision,a.expires_ms FROM tool_call_intent i JOIN tool_call_status s USING(owner_id,call_id) LEFT JOIN tool_approval a USING(owner_id,call_id) WHERE i.owner_id=? AND i.session_id=? AND i.call_id>? ORDER BY i.call_id LIMIT ?")
            .bind(&owner).bind(session.as_str()).bind(after.unwrap_or("")).bind(i64::from(limit)+1).fetch_all(&mut *tx).await?;
        let mut records = Vec::new();
        for (call_id, run, action, state, created, deadline, d, expires) in rows {
            if !valid_id(&call_id)
                || deadline <= created
                || d.is_some() != expires.is_some()
                || expires.is_some_and(|t| t > deadline || t <= created)
            {
                return Err(StoreError::Integrity);
            }
            records.push(ToolIntentSummary {
                call_id,
                run: RunId::parse(&run).map_err(|_| StoreError::Integrity)?,
                action: ToolAction::parse(&action)?,
                state: ToolJournalState::parse(&state)?,
                created_ms: uint(created)?,
                deadline_ms: uint(deadline)?,
                decision: d.as_deref().map(decision).transpose()?,
                decision_expires_ms: expires.map(uint).transpose()?,
            });
        }
        let next = if records.len() > limit as usize {
            let _ = records.pop();
            Some(records.last().ok_or(StoreError::Integrity)?.call_id.clone())
        } else {
            None
        };
        tx.commit().await?;
        Ok(ToolIntentPage { records, next })
    }

    /// v18 allows at most dispatch/unknown/terminal (three rows); no payload.
    pub async fn list_tool_audit(
        &self,
        uid: u32,
        session: &SessionId,
        call: &str,
    ) -> Result<Vec<ToolAuditEvent>> {
        let mut tx = self.pool.begin().await?;
        let owner = session_owner(&mut tx, uid, session).await?;
        require_call(&mut tx, &owner, session, call).await?;
        let rows:Vec<(i64,String,i64,Option<String>,Option<Vec<u8>>)>=sqlx::query_as("SELECT seq,state,recorded_ms,approval_id,evidence_hash FROM tool_call_event WHERE owner_id=? AND call_id=? ORDER BY seq LIMIT 4")
            .bind(&owner).bind(call).fetch_all(&mut *tx).await?;
        if rows.len() > 3 {
            return Err(StoreError::Integrity);
        }
        let mut records: Vec<ToolAuditEvent> = Vec::new();
        for (seq, state, at, approval, evidence) in rows {
            let state = ToolJournalState::parse(&state)?;
            let sequence = uint(seq)?;
            let recorded_ms = uint(at)?;
            let legal = match records.last().map(|r| r.state) {
                None => matches!(
                    state,
                    ToolJournalState::Denied
                        | ToolJournalState::Cancelled
                        | ToolJournalState::DispatchIntent
                ),
                Some(ToolJournalState::DispatchIntent) => matches!(
                    state,
                    ToolJournalState::Unknown
                        | ToolJournalState::Succeeded
                        | ToolJournalState::Failed
                        | ToolJournalState::Cancelled
                ),
                Some(ToolJournalState::Unknown) => matches!(
                    state,
                    ToolJournalState::Succeeded
                        | ToolJournalState::Failed
                        | ToolJournalState::Cancelled
                ),
                _ => false,
            };
            if !legal
                || sequence != records.len() as u64 + 1
                || records.last().is_some_and(|r| r.recorded_ms > recorded_ms)
                || approval.is_some() != (state == ToolJournalState::DispatchIntent)
                || approval.as_deref().is_some_and(|a| !valid_id(a))
                || (sequence > 1
                    && matches!(
                        state,
                        ToolJournalState::Succeeded
                            | ToolJournalState::Failed
                            | ToolJournalState::Cancelled
                    )
                    && evidence.is_none())
            {
                return Err(StoreError::Integrity);
            }
            let has_evidence = evidence.map(decode_hash).transpose()?.is_some();
            records.push(ToolAuditEvent {
                sequence,
                state,
                recorded_ms,
                has_approval: approval.is_some(),
                has_evidence,
            });
        }
        tx.commit().await?;
        Ok(records)
    }
}
