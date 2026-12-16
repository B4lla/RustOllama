//! Durable DAG authoring, read-only status and conservative offline recovery.
//! No attempt creation, dispatch, result acceptance or patch application.
use crate::cas_metadata::{valid_hash, valid_id};
use crate::scheduled_jobs::{int, owner, uint};
use crate::{Instance, PreferenceScope, Result, StoreError};
use ai_domain::{RunId, SessionId, WorkspaceId};
use sqlx::{Sqlite, Transaction};
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DelegationBudgetDraft {
    pub workspace: WorkspaceId,
    pub revision_id: String,
    pub max_tasks: u32,
    pub max_parallel: u32,
    pub token_budget: u64,
    pub deadline_ms: u64,
    pub policy_hash: [u8; 32],
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DelegatedAccess {
    ReadOnly,
    IsolatedWrite,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DelegatedTaskDraft {
    pub id: String,
    pub idempotency_key: String,
    pub agent_ref: String,
    pub spec_hash: [u8; 32],
    pub model_selector_hash: [u8; 32],
    pub grants_hash: [u8; 32],
    pub access: DelegatedAccess,
    pub tokens: u64,
    pub deadline_ms: u64,
    pub dependencies: Vec<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DelegatedState {
    Queued,
    Reserved,
    Running,
    CancelRequested,
    Unknown,
    AwaitingReview,
    Accepted,
    Rejected,
    Failed,
    Blocked,
    Cancelled,
}
impl DelegatedState {
    fn parse(s: &str) -> Result<Self> {
        match s {
            "queued" => Ok(Self::Queued),
            "reserved" => Ok(Self::Reserved),
            "running" => Ok(Self::Running),
            "cancel_requested" => Ok(Self::CancelRequested),
            "unknown" => Ok(Self::Unknown),
            "awaiting_review" => Ok(Self::AwaitingReview),
            "accepted" => Ok(Self::Accepted),
            "rejected" => Ok(Self::Rejected),
            "failed" => Ok(Self::Failed),
            "blocked" => Ok(Self::Blocked),
            "cancelled" => Ok(Self::Cancelled),
            _ => Err(StoreError::Integrity),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DelegatedTaskRecord {
    pub id: String,
    pub ordinal: u64,
    pub state: DelegatedState,
    pub tokens: u64,
    pub deadline_ms: u64,
    pub sealed: bool,
    pub dependencies: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DelegationPage {
    pub records: Vec<DelegatedTaskRecord>,
    pub next: Option<u64>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DelegationRecovery {
    pub unknown: u64,
    pub expired: u64,
    pub more: bool,
}
async fn require_run(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    session: &SessionId,
    run: &RunId,
) -> Result<()> {
    let n:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM delegation_budget WHERE owner_id=? AND session_id=? AND run_id=?)")
        .bind(owner).bind(session.as_str()).bind(run.as_str()).fetch_one(&mut **tx).await?;
    if n == 1 {
        Ok(())
    } else {
        Err(StoreError::DelegationTransition)
    }
}
impl Instance {
    /// Budget binds exact run/session and current workspace revision; hashes
    /// are declarations, not grants.
    pub async fn record_delegation_budget(
        &mut self,
        uid: u32,
        session: &SessionId,
        run: &RunId,
        d: &DelegationBudgetDraft,
        now: u64,
    ) -> Result<()> {
        if !valid_id(&d.revision_id)
            || !valid_hash(&d.policy_hash)
            || !(1..=128).contains(&d.max_tasks)
            || d.max_parallel == 0
            || d.max_parallel > d.max_tasks
            || d.token_budget == 0
            || d.deadline_ms <= now
        {
            return Err(StoreError::DelegationTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(session.clone())).await?;
        let current:Option<String>=sqlx::query_scalar("SELECT revision_id FROM workspace_revision WHERE owner_id=? AND workspace_id=? ORDER BY epoch DESC,seq DESC LIMIT 1").bind(&owner).bind(d.workspace.as_str()).fetch_optional(&mut *tx).await?;
        if current.as_deref() != Some(d.revision_id.as_str()) {
            return Err(StoreError::DelegationTransition);
        }
        sqlx::query("INSERT INTO delegation_budget VALUES(?,?,?,?,?,?,?,?,?,?,?)")
            .bind(&owner)
            .bind(run.as_str())
            .bind(session.as_str())
            .bind(d.workspace.as_str())
            .bind(&d.revision_id)
            .bind(i64::from(d.max_tasks))
            .bind(i64::from(d.max_parallel))
            .bind(int(d.token_budget)?)
            .bind(int(now)?)
            .bind(int(d.deadline_ms)?)
            .bind(d.policy_hash.as_slice())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
    /// Append ordered tasks as a single transaction, with dependencies only on
    /// earlier sealed tasks. Trigger enforces aggregate count/token budget.
    pub async fn append_delegated_tasks(
        &mut self,
        uid: u32,
        session: &SessionId,
        run: &RunId,
        expected: u64,
        tasks: &[DelegatedTaskDraft],
        now: u64,
    ) -> Result<u64> {
        if tasks.is_empty() || tasks.len() > 128 {
            return Err(StoreError::DelegationTransition);
        }
        for d in tasks {
            if !valid_id(&d.id)
                || !valid_id(&d.idempotency_key)
                || !valid_id(&d.agent_ref)
                || d.tokens == 0
                || d.deadline_ms <= now
                || [&d.spec_hash, &d.model_selector_hash, &d.grants_hash]
                    .iter()
                    .any(|h| !valid_hash(h))
                || d.dependencies.len() > 128
                || d.dependencies.iter().any(|id| !valid_id(id) || id == &d.id)
                || d.dependencies.iter().collect::<BTreeSet<_>>().len() != d.dependencies.len()
            {
                return Err(StoreError::DelegationTransition);
            }
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(session.clone())).await?;
        require_run(&mut tx, &owner, session, run).await?;
        let mut current: i64 = sqlx::query_scalar(
            "SELECT coalesce(max(ordinal),0) FROM delegated_task WHERE owner_id=? AND run_id=?",
        )
        .bind(&owner)
        .bind(run.as_str())
        .fetch_one(&mut *tx)
        .await?;
        if current != int(expected)? {
            return Err(StoreError::DelegationTransition);
        }
        let at = int(now)?;
        for d in tasks {
            current = current.checked_add(1).ok_or(StoreError::IntegerRange)?;
            sqlx::query("INSERT INTO delegated_task VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)")
                .bind(&owner)
                .bind(run.as_str())
                .bind(&d.id)
                .bind(current)
                .bind(&d.idempotency_key)
                .bind(&d.agent_ref)
                .bind(d.spec_hash.as_slice())
                .bind(d.model_selector_hash.as_slice())
                .bind(d.grants_hash.as_slice())
                .bind(match d.access {
                    DelegatedAccess::ReadOnly => "read_only",
                    DelegatedAccess::IsolatedWrite => "isolated_write",
                })
                .bind(int(d.tokens)?)
                .bind(at)
                .bind(int(d.deadline_ms)?)
                .execute(&mut *tx)
                .await?;
            for dependency in &d.dependencies {
                let sealed:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM delegated_task_seal WHERE owner_id=? AND run_id=? AND task_id=? AND sealed_ms<=?)")
                    .bind(&owner).bind(run.as_str()).bind(dependency).bind(at).fetch_one(&mut *tx).await?;
                if sealed != 1 {
                    return Err(StoreError::DelegationTransition);
                }
                sqlx::query("INSERT INTO delegated_dependency VALUES(?,?,?,?)")
                    .bind(&owner)
                    .bind(run.as_str())
                    .bind(&d.id)
                    .bind(dependency)
                    .execute(&mut *tx)
                    .await?;
            }
            sqlx::query("INSERT INTO delegated_task_seal VALUES(?,?,?,?)")
                .bind(&owner)
                .bind(run.as_str())
                .bind(&d.id)
                .bind(at)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        uint(current)
    }
    /// Cancel only an unstarted sealed task, never an actual process.
    pub async fn cancel_delegated_draft(
        &mut self,
        uid: u32,
        session: &SessionId,
        run: &RunId,
        task: &str,
        now: u64,
    ) -> Result<()> {
        if !valid_id(task) {
            return Err(StoreError::DelegationTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(session.clone())).await?;
        require_run(&mut tx, &owner, session, run).await?;
        let n=sqlx::query("INSERT INTO delegated_event(owner_id,run_id,task_id,seq,state,recorded_ms) SELECT s.owner_id,s.run_id,s.task_id,1,'cancelled',?1 FROM delegated_task_status s JOIN delegated_task_seal z USING(owner_id,run_id,task_id) WHERE s.owner_id=?2 AND s.run_id=?3 AND s.task_id=?4 AND s.state='queued' AND NOT EXISTS(SELECT 1 FROM delegated_attempt a WHERE a.owner_id=s.owner_id AND a.run_id=s.run_id AND a.task_id=s.task_id)")
            .bind(int(now)?).bind(&owner).bind(run.as_str()).bind(task).execute(&mut *tx).await?.rows_affected();
        if n != 1 {
            return Err(StoreError::DelegationTransition);
        }
        tx.commit().await?;
        Ok(())
    }
    /// Explicit offline recovery before admission, under instance lease.
    /// Never release resource leases or infer a result. Only unstarted sealed
    /// tasks past deadline can be cancelled automatically by this sweep.
    pub async fn recover_delegation(
        &mut self,
        uid: u32,
        session: &SessionId,
        run: &RunId,
        now: u64,
        limit: u32,
    ) -> Result<DelegationRecovery> {
        if !(1..=128).contains(&limit) {
            return Err(StoreError::DelegationTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(session.clone())).await?;
        require_run(&mut tx, &owner, session, run).await?;
        let at = int(now)?;
        let reverse:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM delegated_event e JOIN delegated_task_status s USING(owner_id,run_id,task_id) WHERE e.owner_id=? AND e.run_id=? AND s.state IN ('reserved','running','cancel_requested') AND e.recorded_ms>?)").bind(&owner).bind(run.as_str()).bind(at).fetch_one(&mut *tx).await?;
        if reverse != 0 {
            return Err(StoreError::DelegationTransition);
        }
        let unknown=sqlx::query("INSERT INTO delegated_event(owner_id,run_id,task_id,seq,state,recorded_ms) SELECT s.owner_id,s.run_id,s.task_id,(SELECT max(e.seq)+1 FROM delegated_event e WHERE e.owner_id=s.owner_id AND e.run_id=s.run_id AND e.task_id=s.task_id),'unknown',?1 FROM delegated_task_status s WHERE s.owner_id=?2 AND s.run_id=?3 AND s.state IN ('reserved','running','cancel_requested') ORDER BY s.task_id LIMIT ?4")
            .bind(at).bind(&owner).bind(run.as_str()).bind(i64::from(limit)).execute(&mut *tx).await?.rows_affected();
        let remaining = u64::from(limit)
            .checked_sub(unknown)
            .ok_or(StoreError::Integrity)?;
        let expired=sqlx::query("INSERT INTO delegated_event(owner_id,run_id,task_id,seq,state,recorded_ms) SELECT s.owner_id,s.run_id,s.task_id,1,'cancelled',?1 FROM delegated_task_status s JOIN delegated_task t USING(owner_id,run_id,task_id) JOIN delegated_task_seal z USING(owner_id,run_id,task_id) WHERE s.owner_id=?2 AND s.run_id=?3 AND s.state='queued' AND t.deadline_ms<=?1 AND NOT EXISTS(SELECT 1 FROM delegated_attempt a WHERE a.owner_id=s.owner_id AND a.run_id=s.run_id AND a.task_id=s.task_id) ORDER BY t.ordinal LIMIT ?4")
            .bind(at).bind(&owner).bind(run.as_str()).bind(int(remaining)?).execute(&mut *tx).await?.rows_affected();
        let more:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM delegated_task_status s JOIN delegated_task t USING(owner_id,run_id,task_id) WHERE s.owner_id=?1 AND s.run_id=?2 AND (s.state IN ('reserved','running','cancel_requested') OR (s.state='queued' AND t.deadline_ms<=?3)))")
            .bind(&owner).bind(run.as_str()).bind(at).fetch_one(&mut *tx).await?;
        tx.commit().await?;
        Ok(DelegationRecovery {
            unknown,
            expired,
            more: more != 0,
        })
    }
    pub async fn list_delegated_tasks(
        &self,
        uid: u32,
        session: &SessionId,
        run: &RunId,
        after: u64,
        limit: u32,
    ) -> Result<DelegationPage> {
        if !(1..=64).contains(&limit) {
            return Err(StoreError::DelegationTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(session.clone())).await?;
        require_run(&mut tx, &owner, session, run).await?;
        let rows:Vec<(String,i64,String,i64,i64,Option<i64>)>=sqlx::query_as("SELECT t.task_id,t.ordinal,s.state,t.tokens,t.deadline_ms,z.sealed_ms FROM delegated_task t JOIN delegated_task_status s USING(owner_id,run_id,task_id) LEFT JOIN delegated_task_seal z USING(owner_id,run_id,task_id) WHERE t.owner_id=? AND t.run_id=? AND t.ordinal>? ORDER BY t.ordinal LIMIT ?")
            .bind(&owner).bind(run.as_str()).bind(int(after)?).bind(i64::from(limit)+1).fetch_all(&mut *tx).await?;
        let mut records = Vec::new();
        let mut previous = after;
        for (id, ord, state, tokens, deadline, sealed) in rows {
            let ordinal = uint(ord)?;
            if previous.checked_add(1) != Some(ordinal) || !valid_id(&id) {
                return Err(StoreError::Integrity);
            }
            previous = ordinal;
            let deps:Vec<String>=sqlx::query_scalar("SELECT depends_on FROM delegated_dependency WHERE owner_id=? AND run_id=? AND task_id=? ORDER BY depends_on LIMIT 129").bind(&owner).bind(run.as_str()).bind(&id).fetch_all(&mut *tx).await?;
            if deps.len() > 128 || deps.iter().any(|d| !valid_id(d)) {
                return Err(StoreError::Integrity);
            }
            records.push(DelegatedTaskRecord {
                id,
                ordinal,
                state: DelegatedState::parse(&state)?,
                tokens: uint(tokens)?,
                deadline_ms: uint(deadline)?,
                sealed: sealed.is_some(),
                dependencies: deps,
            });
        }
        let next = if records.len() > limit as usize {
            let _ = records.pop();
            Some(records.last().ok_or(StoreError::Integrity)?.ordinal)
        } else {
            None
        };
        tx.commit().await?;
        Ok(DelegationPage { records, next })
    }
}
