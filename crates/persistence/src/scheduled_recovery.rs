//! Conservative offline scheduler inspection and expiry/recovery. No dispatch,
//! lease grant, physical outcome or automatically retried work.
use crate::scheduled_jobs::{int, job_state, owner, uint};
use crate::{Instance, PreferenceScope, Result, StoreError};
use ai_domain::JobId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttemptState {
    Reserved,
    Running,
    CancelRequested,
    Unknown,
    ReleasedBeforeDispatch,
    Succeeded,
    Failed,
    Cancelled,
}
impl AttemptState {
    fn parse(s: &str) -> Result<Self> {
        match s {
            "reserved" => Ok(Self::Reserved),
            "running" => Ok(Self::Running),
            "cancel_requested" => Ok(Self::CancelRequested),
            "unknown" => Ok(Self::Unknown),
            "released_before_dispatch" => Ok(Self::ReleasedBeforeDispatch),
            "succeeded" => Ok(Self::Succeeded),
            "failed" => Ok(Self::Failed),
            "cancelled" => Ok(Self::Cancelled),
            _ => Err(StoreError::Integrity),
        }
    }
    fn occupies(self) -> bool {
        matches!(
            self,
            Self::Reserved | Self::Running | Self::CancelRequested | Self::Unknown
        )
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttemptRecord {
    pub number: u32,
    pub attempt_id: String,
    pub worker_id: String,
    pub state: AttemptState,
    pub created_ms: u64,
    pub updated_ms: u64,
    pub lease_until_ms: u64,
    pub released_ms: Option<u64>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScheduleRecoveryReport {
    pub quarantined: u64,
    pub expired_pending: u64,
    pub more: bool,
}
impl Instance {
    /// Exact occurrence history, bounded by the schema's three-attempt maximum.
    /// Worker labels and attempt IDs are correlations, not credentials.
    pub async fn list_schedule_attempts(
        &self,
        uid: u32,
        scope: &PreferenceScope,
        job: &JobId,
        due_ms: u64,
    ) -> Result<Vec<AttemptRecord>> {
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        job_state(&mut tx, &owner, scope, job).await?;
        let due = int(due_ms)?;
        let exists: i64 = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM scheduled_occurrence WHERE owner_id=? AND job_id=? AND due_ms=?)")
            .bind(&owner).bind(job.as_str()).bind(due).fetch_one(&mut *tx).await?;
        if exists != 1 {
            return Err(StoreError::ScheduleTransition);
        }
        let rows: Vec<(i64,String,String,String,i64,i64,i64,Option<i64>)> = sqlx::query_as(
            "SELECT attempt_no,attempt_id,worker_id,state,created_ms,updated_ms,lease_until_ms,released_ms FROM scheduled_attempt WHERE owner_id=? AND job_id=? AND due_ms=? ORDER BY attempt_no LIMIT 4")
            .bind(&owner).bind(job.as_str()).bind(due).fetch_all(&mut *tx).await?;
        if rows.len() > 3 {
            return Err(StoreError::Integrity);
        }
        let mut records: Vec<AttemptRecord> = Vec::new();
        for (number, attempt_id, worker_id, state, created, updated, lease, released) in rows {
            let state = AttemptState::parse(&state)?;
            if number != records.len() as i64 + 1
                || JobId::parse(&attempt_id).is_err()
                || JobId::parse(&worker_id).is_err()
                || created < 0
                || updated < created
                || lease <= created
                || released.is_none() != state.occupies()
                || released.is_some_and(|r| r != updated)
                || records.last().is_some_and(|r| {
                    r.state != AttemptState::ReleasedBeforeDispatch || r.updated_ms > created as u64
                })
            {
                return Err(StoreError::Integrity);
            }
            records.push(AttemptRecord {
                number: u32::try_from(number).map_err(|_| StoreError::Integrity)?,
                attempt_id,
                worker_id,
                state,
                created_ms: uint(created)?,
                updated_ms: uint(updated)?,
                lease_until_ms: uint(lease)?,
                released_ms: released.map(uint).transpose()?,
            });
        }
        tx.commit().await?;
        Ok(records)
    }

    /// Explicit offline maintenance under the instance lease, before any worker
    /// admission. Quarantine expired attempts WITHOUT releasing their slots.
    /// Expire only pending occurrences past their absolute expiry, not a guessed
    /// missed-run policy. Never automatically dispatch, reconcile or retry.
    /// The caller supplies observed UTC; this is not a trusted clock source.
    pub async fn recover_schedule_scope(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        now: u64,
        limit: u32,
    ) -> Result<ScheduleRecoveryReport> {
        if !(1..=128).contains(&limit) {
            return Err(StoreError::ScheduleTransition);
        }
        let now = int(now)?;
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let (kind, scope_id) = scope.parts();
        // An observation older than an existing relevant update cannot be used
        // to make a temporal transition. No timestamp clamping or silent replay.
        let reversed:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM scheduled_attempt a JOIN scheduled_job j USING(owner_id,job_id) WHERE j.owner_id=? AND j.scope_kind=? AND j.scope_id=? AND a.released_ms IS NULL AND a.updated_ms>?)")
            .bind(&owner).bind(kind).bind(scope_id).bind(now).fetch_one(&mut *tx).await?;
        if reversed != 0 {
            return Err(StoreError::ScheduleTransition);
        }
        let quarantined=sqlx::query("UPDATE scheduled_attempt SET state='unknown',updated_ms=? WHERE (owner_id,job_id,due_ms,attempt_no) IN (SELECT a.owner_id,a.job_id,a.due_ms,a.attempt_no FROM scheduled_attempt a JOIN scheduled_job j USING(owner_id,job_id) WHERE j.owner_id=? AND j.scope_kind=? AND j.scope_id=? AND a.state IN ('reserved','running','cancel_requested') AND a.lease_until_ms<=? ORDER BY a.lease_until_ms,a.job_id,a.due_ms,a.attempt_no LIMIT ?)")
            .bind(now).bind(&owner).bind(kind).bind(scope_id).bind(now).bind(i64::from(limit)).execute(&mut *tx).await?.rows_affected();
        let remaining = u64::from(limit)
            .checked_sub(quarantined)
            .ok_or(StoreError::Integrity)?;
        let expired_pending=sqlx::query("UPDATE scheduled_occurrence SET close_reason='expired',closed_ms=? WHERE (owner_id,job_id,due_ms) IN (SELECT o.owner_id,o.job_id,o.due_ms FROM scheduled_occurrence o JOIN scheduled_job j USING(owner_id,job_id) JOIN scheduled_occurrence_status s USING(owner_id,job_id,due_ms,revision_no) WHERE j.owner_id=? AND j.scope_kind=? AND j.scope_id=? AND s.state='pending' AND o.expires_ms<=? AND o.created_ms<=? AND NOT EXISTS(SELECT 1 FROM scheduled_attempt a WHERE a.owner_id=o.owner_id AND a.job_id=o.job_id AND a.due_ms=o.due_ms AND a.updated_ms>?) ORDER BY o.expires_ms,o.job_id,o.due_ms LIMIT ?)")
            .bind(now).bind(&owner).bind(kind).bind(scope_id).bind(now).bind(now).bind(now).bind(int(remaining)?).execute(&mut *tx).await?.rows_affected();
        // A pending item with an inconsistent future timestamp stays visible as
        // remaining rather than being silently counted as recovered.
        let more:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM scheduled_attempt a JOIN scheduled_job j USING(owner_id,job_id) WHERE j.owner_id=?1 AND j.scope_kind=?2 AND j.scope_id=?3 AND a.state IN ('reserved','running','cancel_requested') AND a.lease_until_ms<=?4) OR EXISTS(SELECT 1 FROM scheduled_occurrence o JOIN scheduled_job j USING(owner_id,job_id) JOIN scheduled_occurrence_status s USING(owner_id,job_id,due_ms,revision_no) WHERE j.owner_id=?1 AND j.scope_kind=?2 AND j.scope_id=?3 AND s.state='pending' AND o.expires_ms<=?4)")
            .bind(&owner).bind(kind).bind(scope_id).bind(now).fetch_one(&mut *tx).await?;
        tx.commit().await?;
        Ok(ScheduleRecoveryReport {
            quarantined,
            expired_pending,
            more: more != 0,
        })
    }
}
