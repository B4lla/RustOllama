//! Durable execution of a fixed, internal SQLite integrity check. Offline trusted
//! operator only; this does not authorize shell commands, sandboxed jobs or IPC.
use crate::{Instance, Result, StoreError, storage::integrity};
use ai_domain::JobId;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckJobState { Queued, Running, Passed, Failed, Cancelled, Unknown }
impl CheckJobState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued", Self::Running => "running", Self::Passed => "passed",
            Self::Failed => "failed", Self::Cancelled => "cancelled", Self::Unknown => "unknown",
        }
    }
    fn parse(value: &str) -> Result<Self> {
        match value {
            "queued" => Ok(Self::Queued), "running" => Ok(Self::Running), "passed" => Ok(Self::Passed),
            "failed" => Ok(Self::Failed), "cancelled" => Ok(Self::Cancelled), "unknown" => Ok(Self::Unknown),
            _ => Err(StoreError::Integrity),
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckJob {
    pub state: CheckJobState,
    pub created_ms: u64,
    pub updated_ms: u64,
    pub started_ms: Option<u64>,
}
/// Explicit UTC start window, inclusive start and exclusive expiry. The
/// immutable job identity is retained; no retry or rescheduling of that ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckWindow { pub not_before_ms: u64, pub expires_ms: u64 }
impl CheckWindow {
    pub fn eligibility(self, at_ms: u64) -> &'static str {
        if at_ms < self.not_before_ms { "future" }
        else if at_ms >= self.expires_ms { "expired" }
        else { "eligible" }
    }
}
/// Bounded offline inventory, ordered by immutable job ID, not queue priority.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckJobRecord { pub id: JobId, pub job: CheckJob }
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckJobPage { pub records: Vec<CheckJobRecord>, pub next: Option<JobId> }
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CheckJobSummary {
    pub queued: u64, pub running: u64, pub passed: u64,
    pub failed: u64, pub cancelled: u64, pub unknown: u64,
}
/// Consistent read-only projection of the fixed queue at a supplied UTC time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckQueueSnapshot {
    pub at_ms: u64,
    pub queued: u64,
    pub eligible: u64,
    pub future: u64,
    pub expired: u64,
    pub running: u64,
    pub next_window_ms: Option<u64>,
}
impl CheckQueueSnapshot {
    pub fn dispatch_available(self) -> bool { self.running == 0 && self.eligible > 0 }
}

/// A legacy snapshot records only the last state visible at migration, not an
/// execution event. Recorded time is the durable projection time, not an audit clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckHistorySource { LegacySnapshot, Queued, Transition }
impl CheckHistorySource {
    pub const fn as_str(self) -> &'static str {
        match self { Self::LegacySnapshot => "legacy_snapshot", Self::Queued => "queued", Self::Transition => "transition" }
    }
    fn parse(value: &str) -> Result<Self> {
        match value {
            "legacy_snapshot" => Ok(Self::LegacySnapshot), "queued" => Ok(Self::Queued),
            "transition" => Ok(Self::Transition), _ => Err(StoreError::Integrity),
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckHistoryEvent {
    pub seq: u64, pub source: CheckHistorySource, pub state: CheckJobState,
    pub recorded_ms: u64, pub started_ms: Option<u64>,
}
pub(crate) fn decode_job(state: &str, created: i64, updated: i64, started: Option<i64>) -> Result<CheckJob> {
    let state = CheckJobState::parse(state)?;
    if updated < created || started.is_some_and(|s| s < created || s > updated)
        || (started.is_none() != matches!(state, CheckJobState::Queued | CheckJobState::Cancelled)) {
        return Err(StoreError::Integrity);
    }
    Ok(CheckJob { state, created_ms: unsigned(created)?, updated_ms: unsigned(updated)?, started_ms: started.map(unsigned).transpose()? })
}
fn integer(value: u64) -> Result<i64> { i64::try_from(value).map_err(|_| StoreError::IntegerRange) }
fn unsigned(value: i64) -> Result<u64> { u64::try_from(value).map_err(|_| StoreError::Integrity) }
fn now_ms() -> Result<i64> {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| StoreError::IntegerRange)?;
    i64::try_from(elapsed.as_millis()).map_err(|_| StoreError::IntegerRange)
}

impl Instance {
    /// A duplicate job ID is rejected, including terminal IDs. A new task needs
    /// a new explicit operator-selected ID. IDs are not credentials.
    pub async fn queue_check_job(&self, id: &JobId, created_ms: u64) -> Result<()> {
        let created = integer(created_ms)?;
        let result = sqlx::query(include_str!("../queries/queue_check_job.sql"))
            .bind(id.as_str()).bind(created).bind(created).execute(&self.pool).await?;
        if result.rows_affected() != 1 { return Err(StoreError::JobTransition); }
        Ok(())
    }
    /// Atomically create the job and its immutable window, without dispatch.
    pub async fn schedule_check_job(&self, id: &JobId, created_ms: u64, window: CheckWindow) -> Result<()> {
        if created_ms > window.not_before_ms || window.not_before_ms >= window.expires_ms {
            return Err(StoreError::JobTransition);
        }
        let created = integer(created_ms)?;
        let start = integer(window.not_before_ms)?;
        let end = integer(window.expires_ms)?;
        let mut tx = self.pool.begin().await?;
        let inserted = sqlx::query(include_str!("../queries/queue_check_job.sql"))
            .bind(id.as_str()).bind(created).bind(created).execute(&mut *tx).await?;
        if inserted.rows_affected() != 1 { return Err(StoreError::JobTransition); }
        sqlx::query("INSERT INTO maintenance_window(job_id,not_before_ms,expires_ms) VALUES(?,?,?)")
            .bind(id.as_str()).bind(start).bind(end).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }
    pub async fn check_job_window(&self, id: &JobId) -> Result<Option<CheckWindow>> {
        let row: Option<(i64,i64)> = sqlx::query_as("SELECT not_before_ms,expires_ms FROM maintenance_window WHERE job_id=?")
            .bind(id.as_str()).fetch_optional(&self.pool).await?;
        row.map(|(start,end)| {
            if end <= start { return Err(StoreError::Integrity); }
            Ok(CheckWindow { not_before_ms: unsigned(start)?, expires_ms: unsigned(end)? })
        }).transpose()
    }
    /// Terminally cancel at most 128 expired queued windows. The job journal
    /// records cancellation; neither an expired nor a cancelled ID is retried.
    pub async fn expire_check_windows(&self, at_ms: u64) -> Result<u64> {
        Ok(sqlx::query(include_str!("../queries/expire_check_windows.sql"))
            .bind(integer(at_ms)?).execute(&self.pool).await?.rows_affected())
    }
    /// Supervisor-only expiry using a real UTC sample inside the transaction.
    /// Check the durable floor before allowing terminal cancellation. A rejected
    /// observation or floor check rolls the transaction back without effects.
    pub async fn expire_check_windows_guarded(
        &mut self, observe: impl FnOnce(u64) -> Result<()>,
    ) -> Result<u64> {
        let mut tx = self.pool.begin().await?;
        let floor: Option<i64> = sqlx::query_scalar("SELECT max(updated_ms) FROM maintenance_job")
            .fetch_one(&mut *tx).await?;
        let now = now_ms()?;
        observe(unsigned(now)?)?;
        if floor.is_some_and(|floor| floor > now) { return Err(StoreError::MaintenanceClock); }
        let expired = sqlx::query(include_str!("../queries/expire_check_windows.sql"))
            .bind(now).execute(&mut *tx).await?.rows_affected();
        tx.commit().await?;
        Ok(expired)
    }

    pub async fn has_expired_check_windows(&self, at_ms: u64) -> Result<bool> {
        let pending: i64 = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM maintenance_window w JOIN maintenance_job j ON j.job_id=w.job_id WHERE j.state='queued' AND w.expires_ms<=?)")
            .bind(integer(at_ms)?).fetch_one(&self.pool).await?;
        Ok(pending != 0)
    }
    /// Earliest future window among queued jobs. No timer or permission implied.
    pub async fn next_check_window_start(&self, at_ms: u64) -> Result<Option<u64>> {
        let time: Option<i64> = sqlx::query_scalar("SELECT min(w.not_before_ms) FROM maintenance_window w JOIN maintenance_job j ON j.job_id=w.job_id WHERE j.state='queued' AND w.not_before_ms>?")
            .bind(integer(at_ms)?).fetch_one(&self.pool).await?;
        time.map(unsigned).transpose()
    }
    pub async fn check_job_status(&self, id: &JobId) -> Result<Option<CheckJob>> {
        let row: Option<(String, i64, i64, Option<i64>)> = sqlx::query_as(include_str!("../queries/check_job_status.sql"))
            .bind(id.as_str()).fetch_optional(&self.pool).await?;
        row.map(|(state, created, updated, started)| decode_job(&state, created, updated, started)).transpose()
    }
    /// Bounded, consistent read under the existing offline instance lease.
    /// None means no such job; a missing or inconsistent ledger is an error.
    pub async fn check_job_history(&self, id: &JobId) -> Result<Option<Vec<CheckHistoryEvent>>> {
        let mut tx = self.pool.begin().await?;
        let exists: i64 = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM maintenance_job WHERE job_id=?)")
            .bind(id.as_str()).fetch_one(&mut *tx).await?;
        if exists == 0 { tx.commit().await?; return Ok(None); }
        let invalid: i64 = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM maintenance_history_invalid WHERE job_id=?)")
            .bind(id.as_str()).fetch_one(&mut *tx).await?;
        if invalid != 0 { return Err(StoreError::Integrity); }
        let rows: Vec<(i64, String, String, i64, Option<i64>)> = sqlx::query_as(include_str!("../queries/read_check_job_history.sql"))
            .bind(id.as_str()).fetch_all(&mut *tx).await?;
        if !(1..=3).contains(&rows.len()) { return Err(StoreError::Integrity); }
        let events = rows.into_iter().map(|(seq, source, state, recorded, started)| {
            Ok(CheckHistoryEvent { seq: unsigned(seq)?, source: CheckHistorySource::parse(&source)?,
                state: CheckJobState::parse(&state)?, recorded_ms: unsigned(recorded)?,
                started_ms: started.map(unsigned).transpose()? })
        }).collect::<Result<Vec<_>>>()?;
        tx.commit().await?;
        Ok(Some(events))
    }
    /// Offline observation only. A cursor is not a credential or snapshot;
    /// newly inserted IDs before it require a fresh scan from the beginning.
    pub async fn list_check_jobs(&self, after: Option<&JobId>, limit: u32) -> Result<CheckJobPage> {
        if !(1..=16).contains(&limit) { return Err(StoreError::InvalidJobPage); }
        let rows: Vec<(String, String, i64, i64, Option<i64>)> = sqlx::query_as(include_str!("../queries/list_check_jobs.sql"))
            .bind(after.map_or("", JobId::as_str)).bind(i64::from(limit) + 1).fetch_all(&self.pool).await?;
        let mut records: Vec<CheckJobRecord> = rows.into_iter().map(|(id, state, created, updated, started)| {
            Ok(CheckJobRecord { id: JobId::parse(&id).map_err(|_| StoreError::Integrity)?, job: decode_job(&state, created, updated, started)? })
        }).collect::<Result<Vec<_>>>()?;
        let next = if records.len() > limit as usize {
            let _ = records.pop();
            Some(records.last().ok_or(StoreError::Integrity)?.id.clone())
        } else { None };
        Ok(CheckJobPage { records, next })
    }
    /// One statement, fixed six-state output, no execution or recovery effect.
    pub async fn summarize_check_jobs(&self) -> Result<CheckJobSummary> {
        let rows: Vec<(String, i64)> = sqlx::query_as(include_str!("../queries/summarize_check_jobs.sql"))
            .fetch_all(&self.pool).await?;
        let mut summary = CheckJobSummary::default();
        for (state, count) in rows {
            let count = unsigned(count)?;
            match CheckJobState::parse(&state)? {
                CheckJobState::Queued => summary.queued = count,
                CheckJobState::Running => summary.running = count,
                CheckJobState::Passed => summary.passed = count,
                CheckJobState::Failed => summary.failed = count,
                CheckJobState::Cancelled => summary.cancelled = count,
                CheckJobState::Unknown => summary.unknown = count,
            }
        }
        if summary.running > 1 { return Err(StoreError::Integrity); }
        Ok(summary)
    }

    /// One SQLite statement: counts and nearest future window share a snapshot.
    /// Eligibility is temporal only and does not authorize or claim execution.
    pub async fn check_queue_snapshot(&self, at_ms: u64) -> Result<CheckQueueSnapshot> {
        let (queued, eligible, future, expired, running, next): (i64, i64, i64, i64, i64, Option<i64>) =
            sqlx::query_as("SELECT \
                count(CASE WHEN j.state='queued' THEN 1 END), \
                count(CASE WHEN j.state='queued' AND (w.job_id IS NULL OR (w.not_before_ms<=?1 AND ?1<w.expires_ms)) THEN 1 END), \
                count(CASE WHEN j.state='queued' AND w.not_before_ms>?1 THEN 1 END), \
                count(CASE WHEN j.state='queued' AND w.expires_ms<=?1 THEN 1 END), \
                count(CASE WHEN j.state='running' THEN 1 END), \
                min(CASE WHEN j.state='queued' AND w.not_before_ms>?1 THEN w.not_before_ms END) \
                FROM maintenance_job j LEFT JOIN maintenance_window w ON w.job_id=j.job_id")
                .bind(integer(at_ms)?).fetch_one(&self.pool).await?;
        let snapshot = CheckQueueSnapshot { at_ms, queued: unsigned(queued)?, eligible: unsigned(eligible)?,
            future: unsigned(future)?, expired: unsigned(expired)?, running: unsigned(running)?,
            next_window_ms: next.map(unsigned).transpose()? };
        if snapshot.running > 1
            || snapshot.eligible.checked_add(snapshot.future).and_then(|n| n.checked_add(snapshot.expired)) != Some(snapshot.queued)
            || (snapshot.future == 0) != snapshot.next_window_ms.is_none() {
            return Err(StoreError::Integrity);
        }
        Ok(snapshot)
    }

    /// Only queued jobs may be cancelled. There is no interrupt claim for the
    /// SQLite worker: an in-flight check cannot be reported as cancelled.
    pub async fn cancel_check_job(&self, id: &JobId, at_ms: u64) -> Result<()> {
        let result = sqlx::query(include_str!("../queries/cancel_check_job.sql"))
            .bind(integer(at_ms)?).bind(id.as_str()).execute(&self.pool).await?;
        if result.rows_affected() != 1 { return Err(StoreError::JobTransition); }
        Ok(())
    }
    /// Conservative supervised-dispatch check across process restarts. The
    /// persisted projection is a lower bound, not an authoritative UTC source.
    /// No state is mutated; recovery may still mark interrupted jobs unknown.
    pub async fn ensure_check_clock_floor(&self, at_ms: u64) -> Result<()> {
        let floor: Option<i64> = sqlx::query_scalar("SELECT max(updated_ms) FROM maintenance_job")
            .fetch_one(&self.pool).await?;
        if let Some(floor) = floor {
            if unsigned(floor)? > at_ms { return Err(StoreError::MaintenanceClock); }
        }
        Ok(())
    }

    /// Startup/offline recovery only, under the exclusive instance lease, before
    /// starting tasks. Never replays work and never claims a physical outcome.
    pub async fn recover_check_jobs(&mut self, at_ms: u64) -> Result<u64> {
        let result = sqlx::query(include_str!("../queries/recover_check_jobs.sql"))
            .bind(integer(at_ms)?).execute(&self.pool).await?;
        Ok(result.rows_affected())
    }
    /// For an abnormal exit after startup recovery, under the exclusive lease.
    /// No reliable UTC sample is required: keep the previous projection time
    /// and record only the fact that the physical outcome is unknown.
    /// The existing transition journal records that projection, not a new audit time.
    pub async fn recover_check_jobs_preserving_timestamp(&mut self) -> Result<u64> {
        let mut tx = self.pool.begin().await?;
        crate::events::validate_recovery_preflight(&mut tx).await?;
        let count = sqlx::query("UPDATE maintenance_job SET state='unknown' WHERE state='running'")
            .execute(&mut *tx).await?.rows_affected();
        tx.commit().await?;
        Ok(count)
    }

    /// Select a single queued fixed maintenance job in stable order. No claim
    /// is implied: run_check_job still performs the durable conditional claim.
    /// Call only under the trusted instance lease, after startup recovery.
    pub async fn next_check_job(&self) -> Result<Option<JobId>> {
        self.next_check_job_at(unsigned(now_ms()?)?).await
    }
    pub async fn next_check_job_at(&self, at_ms: u64) -> Result<Option<JobId>> {
        let raw: Option<String> = sqlx::query_scalar(include_str!("../queries/next_due_check_job.sql"))
            .bind(integer(at_ms)?).fetch_optional(&self.pool).await?;
        raw.map(|id| JobId::parse(&id).map_err(|_| StoreError::Integrity)).transpose()
    }
    /// Execute the real existing integrity routine. Durable claim is committed
    /// before the check. A crash or failed result write leaves a running job for
    /// explicit recovery as unknown; a terminal ID cannot be executed again.
    /// Exclusive &mut self prevents same-instance recovery while this runs.
    pub async fn run_check_job(&mut self, id: &JobId) -> Result<CheckJobState> {
        self.run_check_job_inner(id, |_| Ok(()), false).await
    }

    /// The trusted supervisor may reject the actual wall-clock sample immediately
    /// before claim or finish. It cannot supply a substitute time. Rejection
    /// before claim rolls back; after claim it leaves the job running for
    /// conservative recovery as unknown. This is not a permission grant.
    pub async fn run_check_job_guarded(
        &mut self, id: &JobId, observe: impl FnMut(u64) -> Result<()>,
    ) -> Result<CheckJobState> {
        self.run_check_job_inner(id, observe, true).await
    }

    async fn run_check_job_inner(
        &mut self, id: &JobId, mut observe: impl FnMut(u64) -> Result<()>, guarded: bool,
    ) -> Result<CheckJobState> {
        let mut tx = self.pool.begin().await?;
        let floor: Option<i64> = if guarded {
            sqlx::query_scalar("SELECT max(updated_ms) FROM maintenance_job").fetch_one(&mut *tx).await?
        } else { None };
        let claim_ms = now_ms()?;
        observe(unsigned(claim_ms)?)?;
        if floor.is_some_and(|floor| floor > claim_ms) { return Err(StoreError::MaintenanceClock); }
        let result = sqlx::query(include_str!("../queries/claim_due_check_job.sql"))
            .bind(claim_ms).bind(id.as_str()).execute(&mut *tx).await?;
        if result.rows_affected() != 1 { return Err(StoreError::JobTransition); }
        let started: i64 = sqlx::query_scalar("SELECT started_ms FROM maintenance_job WHERE job_id=? AND state='running'")
            .bind(id.as_str()).fetch_one(&mut *tx).await?;
        tx.commit().await?;
        let state = if integrity(&self.pool).await.is_ok() { CheckJobState::Passed } else { CheckJobState::Failed };
        let mut finish = self.pool.begin().await?;
        let finish_ms = now_ms()?;
        observe(unsigned(finish_ms)?)?;
        if guarded && finish_ms < started { return Err(StoreError::MaintenanceClock); }
        let result = sqlx::query(include_str!("../queries/finish_check_job.sql"))
            .bind(state.as_str()).bind(finish_ms).bind(id.as_str()).bind(started).execute(&mut *finish).await?;
        if result.rows_affected() != 1 { return Err(StoreError::JobTransition); }
        finish.commit().await?;
        Ok(state)
    }
}
