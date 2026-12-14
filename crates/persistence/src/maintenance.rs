//! Durable execution of a fixed, internal SQLite integrity check. Offline trusted
//! operator only; this does not authorize shell commands, sandboxed jobs or IPC.
use crate::{Instance, Result, StoreError, storage::integrity};
use ai_domain::JobId;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckJobState {
    Queued,
    Running,
    Passed,
    Failed,
    Cancelled,
    Unknown,
}
impl CheckJobState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Unknown => "unknown",
        }
    }
    fn parse(value: &str) -> Result<Self> {
        match value {
            "queued" => Ok(Self::Queued),
            "running" => Ok(Self::Running),
            "passed" => Ok(Self::Passed),
            "failed" => Ok(Self::Failed),
            "cancelled" => Ok(Self::Cancelled),
            "unknown" => Ok(Self::Unknown),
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
    pub cancel_reason: Option<CheckCancelReason>,
}
/// A legacy cancellation has no recorded cause; non-cancelled jobs have None.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckCancelReason {
    Operator,
    WindowExpired,
    RestoreQuarantine,
    Unknown,
}
impl CheckCancelReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Operator => "operator",
            Self::WindowExpired => "window_expired",
            Self::RestoreQuarantine => "restore_quarantine",
            Self::Unknown => "unknown",
        }
    }
    fn decode(state: CheckJobState, value: Option<&str>) -> Result<Option<Self>> {
        match (state, value) {
            (CheckJobState::Cancelled, Some("operator")) => Ok(Some(Self::Operator)),
            (CheckJobState::Cancelled, Some("window_expired")) => Ok(Some(Self::WindowExpired)),
            (CheckJobState::Cancelled, Some("restore_quarantine")) => {
                Ok(Some(Self::RestoreQuarantine))
            }
            (CheckJobState::Cancelled, None) => Ok(Some(Self::Unknown)),
            (_, None) => Ok(None),
            _ => Err(StoreError::Integrity),
        }
    }
}
/// Explicit UTC start window, inclusive start and exclusive expiry. The
/// immutable job identity is retained; no retry or rescheduling of that ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckWindow {
    pub not_before_ms: u64,
    pub expires_ms: u64,
}
impl CheckWindow {
    pub fn eligibility(self, at_ms: u64) -> &'static str {
        if at_ms < self.not_before_ms {
            "future"
        } else if at_ms >= self.expires_ms {
            "expired"
        } else {
            "eligible"
        }
    }
}
/// Bounded offline inventory, ordered by immutable job ID, not queue priority.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckJobRecord {
    pub id: JobId,
    pub job: CheckJob,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckJobPage {
    pub records: Vec<CheckJobRecord>,
    pub next: Option<JobId>,
}
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CheckJobSummary {
    pub queued: u64,
    pub running: u64,
    pub passed: u64,
    pub failed: u64,
    pub cancelled: u64,
    pub unknown: u64,
}
/// Read-only, point-in-time partition of queued fixed maintenance jobs.
/// Eligibility is temporal, not permission to dispatch; a running job blocks
/// next_due. All fields are observed in one SQLite read transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckQueueSnapshot {
    pub observed_ms: u64,
    pub queued_total: u64,
    pub eligible: u64,
    pub future: u64,
    pub expired: u64,
    pub running: u64,
    pub next_window_ms: Option<u64>,
    pub next_due: Option<JobId>,
}
/// A legacy snapshot records only the last state visible at migration, not an
/// execution event. Recorded time is the durable projection time, not an audit clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckHistorySource {
    LegacySnapshot,
    Queued,
    Transition,
}
impl CheckHistorySource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LegacySnapshot => "legacy_snapshot",
            Self::Queued => "queued",
            Self::Transition => "transition",
        }
    }
    fn parse(value: &str) -> Result<Self> {
        match value {
            "legacy_snapshot" => Ok(Self::LegacySnapshot),
            "queued" => Ok(Self::Queued),
            "transition" => Ok(Self::Transition),
            _ => Err(StoreError::Integrity),
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckHistoryEvent {
    pub seq: u64,
    pub source: CheckHistorySource,
    pub state: CheckJobState,
    pub recorded_ms: u64,
    pub started_ms: Option<u64>,
}
pub(crate) fn decode_job(
    state: &str,
    created: i64,
    updated: i64,
    started: Option<i64>,
    reason: Option<&str>,
) -> Result<CheckJob> {
    let state = CheckJobState::parse(state)?;
    if updated < created
        || started.is_some_and(|s| s < created || s > updated)
        || (started.is_none() != matches!(state, CheckJobState::Queued | CheckJobState::Cancelled))
    {
        return Err(StoreError::Integrity);
    }
    Ok(CheckJob {
        state,
        created_ms: unsigned(created)?,
        updated_ms: unsigned(updated)?,
        started_ms: started.map(unsigned).transpose()?,
        cancel_reason: CheckCancelReason::decode(state, reason)?,
    })
}
fn integer(value: u64) -> Result<i64> {
    i64::try_from(value).map_err(|_| StoreError::IntegerRange)
}
fn unsigned(value: i64) -> Result<u64> {
    u64::try_from(value).map_err(|_| StoreError::Integrity)
}
fn now_ms() -> Result<i64> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| StoreError::IntegerRange)?;
    i64::try_from(elapsed.as_millis()).map_err(|_| StoreError::IntegerRange)
}

impl Instance {
    /// A duplicate job ID is rejected, including terminal IDs. A new task needs
    /// a new explicit operator-selected ID. IDs are not credentials.
    pub async fn queue_check_job(&self, id: &JobId, created_ms: u64) -> Result<()> {
        let created = integer(created_ms)?;
        let result = sqlx::query(include_str!("../queries/queue_check_job.sql"))
            .bind(id.as_str())
            .bind(created)
            .bind(created)
            .execute(&self.pool)
            .await?;
        if result.rows_affected() != 1 {
            return Err(StoreError::JobTransition);
        }
        Ok(())
    }
    /// Atomically create the job and its immutable window, without dispatch.
    pub async fn schedule_check_job(
        &self,
        id: &JobId,
        created_ms: u64,
        window: CheckWindow,
    ) -> Result<()> {
        if created_ms > window.not_before_ms || window.not_before_ms >= window.expires_ms {
            return Err(StoreError::JobTransition);
        }
        let created = integer(created_ms)?;
        let start = integer(window.not_before_ms)?;
        let end = integer(window.expires_ms)?;
        let mut tx = self.pool.begin().await?;
        let inserted = sqlx::query(include_str!("../queries/queue_check_job.sql"))
            .bind(id.as_str())
            .bind(created)
            .bind(created)
            .execute(&mut *tx)
            .await?;
        if inserted.rows_affected() != 1 {
            return Err(StoreError::JobTransition);
        }
        sqlx::query(
            "INSERT INTO maintenance_window(job_id,not_before_ms,expires_ms) VALUES(?,?,?)",
        )
        .bind(id.as_str())
        .bind(start)
        .bind(end)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }
    pub async fn check_job_window(&self, id: &JobId) -> Result<Option<CheckWindow>> {
        let row: Option<(i64, i64)> = sqlx::query_as(
            "SELECT not_before_ms,expires_ms FROM maintenance_window WHERE job_id=?",
        )
        .bind(id.as_str())
        .fetch_optional(&self.pool)
        .await?;
        row.map(|(start, end)| {
            if end <= start {
                return Err(StoreError::Integrity);
            }
            Ok(CheckWindow {
                not_before_ms: unsigned(start)?,
                expires_ms: unsigned(end)?,
            })
        })
        .transpose()
    }
    /// Terminally cancel at most 128 expired queued windows. The job journal
    /// records cancellation; neither an expired nor a cancelled ID is retried.
    pub async fn expire_check_windows(&self, at_ms: u64) -> Result<u64> {
        Ok(
            sqlx::query(include_str!("../queries/expire_check_windows_v13.sql"))
                .bind(integer(at_ms)?)
                .execute(&self.pool)
                .await?
                .rows_affected(),
        )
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
        let row: Option<(String, i64, i64, Option<i64>, Option<String>)> = sqlx::query_as(
            "SELECT state,created_ms,updated_ms,started_ms,cancel_reason FROM maintenance_job WHERE job_id=? AND kind='integrity_check'")
            .bind(id.as_str()).fetch_optional(&self.pool).await?;
        row.map(|(state, created, updated, started, reason)| {
            decode_job(&state, created, updated, started, reason.as_deref())
        })
        .transpose()
    }
    /// Bounded, consistent read under the existing offline instance lease.
    /// None means no such job; a missing or inconsistent ledger is an error.
    pub async fn check_job_history(&self, id: &JobId) -> Result<Option<Vec<CheckHistoryEvent>>> {
        let mut tx = self.pool.begin().await?;
        let exists: i64 =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM maintenance_job WHERE job_id=?)")
                .bind(id.as_str())
                .fetch_one(&mut *tx)
                .await?;
        if exists == 0 {
            tx.commit().await?;
            return Ok(None);
        }
        let invalid: i64 = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM maintenance_history_invalid WHERE job_id=?)",
        )
        .bind(id.as_str())
        .fetch_one(&mut *tx)
        .await?;
        if invalid != 0 {
            return Err(StoreError::Integrity);
        }
        let rows: Vec<(i64, String, String, i64, Option<i64>)> =
            sqlx::query_as(include_str!("../queries/read_check_job_history.sql"))
                .bind(id.as_str())
                .fetch_all(&mut *tx)
                .await?;
        if !(1..=3).contains(&rows.len()) {
            return Err(StoreError::Integrity);
        }
        let events = rows
            .into_iter()
            .map(|(seq, source, state, recorded, started)| {
                Ok(CheckHistoryEvent {
                    seq: unsigned(seq)?,
                    source: CheckHistorySource::parse(&source)?,
                    state: CheckJobState::parse(&state)?,
                    recorded_ms: unsigned(recorded)?,
                    started_ms: started.map(unsigned).transpose()?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        tx.commit().await?;
        Ok(Some(events))
    }
    /// Offline observation only. A cursor is not a credential or snapshot;
    /// newly inserted IDs before it require a fresh scan from the beginning.
    pub async fn list_check_jobs(&self, after: Option<&JobId>, limit: u32) -> Result<CheckJobPage> {
        if !(1..=16).contains(&limit) {
            return Err(StoreError::InvalidJobPage);
        }
        let rows: Vec<(String, String, i64, i64, Option<i64>, Option<String>)> = sqlx::query_as(
            "SELECT job_id,state,created_ms,updated_ms,started_ms,cancel_reason FROM maintenance_job WHERE job_id>?1 ORDER BY job_id LIMIT ?2")
            .bind(after.map_or("", JobId::as_str)).bind(i64::from(limit) + 1).fetch_all(&self.pool).await?;
        let mut records: Vec<CheckJobRecord> = rows
            .into_iter()
            .map(|(id, state, created, updated, started, reason)| {
                Ok(CheckJobRecord {
                    id: JobId::parse(&id).map_err(|_| StoreError::Integrity)?,
                    job: decode_job(&state, created, updated, started, reason.as_deref())?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let next = if records.len() > limit as usize {
            let _ = records.pop();
            Some(records.last().ok_or(StoreError::Integrity)?.id.clone())
        } else {
            None
        };
        Ok(CheckJobPage { records, next })
    }
    /// One statement, fixed six-state output, no execution or recovery effect.
    pub async fn summarize_check_jobs(&self) -> Result<CheckJobSummary> {
        let rows: Vec<(String, i64)> =
            sqlx::query_as(include_str!("../queries/summarize_check_jobs.sql"))
                .fetch_all(&self.pool)
                .await?;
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
        if summary.running > 1 {
            return Err(StoreError::Integrity);
        }
        Ok(summary)
    }

    /// Observe the fixed queue without expiring, claiming, or recovering jobs.
    /// The caller supplies one UTC observation time; the database snapshot is
    /// local, and this result never authorizes or reserves a future claim.
    pub async fn check_queue_snapshot(&self, at_ms: u64) -> Result<CheckQueueSnapshot> {
        let at = integer(at_ms)?;
        let mut tx = self.pool.begin().await?;
        let (total, eligible, future, expired, running, next): (
            i64,
            i64,
            i64,
            i64,
            i64,
            Option<i64>,
        ) = sqlx::query_as(include_str!("../queries/check_queue_snapshot.sql"))
            .bind(at)
            .fetch_one(&mut *tx)
            .await?;
        let raw: Option<String> =
            sqlx::query_scalar(include_str!("../queries/next_due_check_job.sql"))
                .bind(at)
                .fetch_optional(&mut *tx)
                .await?;
        let next_due = raw
            .map(|id| JobId::parse(&id).map_err(|_| StoreError::Integrity))
            .transpose()?;
        let snapshot = CheckQueueSnapshot {
            observed_ms: at_ms,
            queued_total: unsigned(total)?,
            eligible: unsigned(eligible)?,
            future: unsigned(future)?,
            expired: unsigned(expired)?,
            running: unsigned(running)?,
            next_window_ms: next.map(unsigned).transpose()?,
            next_due,
        };
        let partition = snapshot
            .eligible
            .checked_add(snapshot.future)
            .and_then(|n| n.checked_add(snapshot.expired));
        if partition != Some(snapshot.queued_total)
            || snapshot.running > 1
            || (snapshot.future == 0) != snapshot.next_window_ms.is_none()
            || snapshot.next_window_ms.is_some_and(|next| next <= at_ms)
            || snapshot.next_due.is_some() != (snapshot.running == 0 && snapshot.eligible > 0)
        {
            return Err(StoreError::Integrity);
        }
        tx.commit().await?;
        Ok(snapshot)
    }

    /// Only queued jobs may be cancelled. There is no interrupt claim for the
    /// SQLite worker: an in-flight check cannot be reported as cancelled.
    pub async fn cancel_check_job(&self, id: &JobId, at_ms: u64) -> Result<()> {
        let result = sqlx::query(include_str!("../queries/cancel_check_job_v13.sql"))
            .bind(integer(at_ms)?)
            .bind(id.as_str())
            .execute(&self.pool)
            .await?;
        if result.rows_affected() != 1 {
            return Err(StoreError::JobTransition);
        }
        Ok(())
    }
    /// Startup/offline recovery only, under the exclusive instance lease, before
    /// starting tasks. Never replays work and never claims a physical outcome.
    pub async fn recover_check_jobs(&mut self, at_ms: u64) -> Result<u64> {
        let result = sqlx::query(include_str!("../queries/recover_check_jobs.sql"))
            .bind(integer(at_ms)?)
            .execute(&self.pool)
            .await?;
        Ok(result.rows_affected())
    }
    /// Select a single queued fixed maintenance job in stable order. No claim
    /// is implied: run_check_job still performs the durable conditional claim.
    /// Call only under the trusted instance lease, after startup recovery.
    pub async fn next_check_job(&self) -> Result<Option<JobId>> {
        self.next_check_job_at(unsigned(now_ms()?)?).await
    }
    pub async fn next_check_job_at(&self, at_ms: u64) -> Result<Option<JobId>> {
        let raw: Option<String> =
            sqlx::query_scalar(include_str!("../queries/next_due_check_job.sql"))
                .bind(integer(at_ms)?)
                .fetch_optional(&self.pool)
                .await?;
        raw.map(|id| JobId::parse(&id).map_err(|_| StoreError::Integrity))
            .transpose()
    }
    /// Execute the real existing integrity routine. Durable claim is committed
    /// before the check. A crash or failed result write leaves a running job for
    /// explicit recovery as unknown; a terminal ID cannot be executed again.
    /// Exclusive &mut self prevents same-instance recovery while this runs.
    pub async fn run_check_job(&mut self, id: &JobId) -> Result<CheckJobState> {
        self.run_check_job_guarded(id, |_| Ok(())).await
    }

    /// The trusted local caller may veto the actual clock sample used by SQL.
    /// Before claim no job transition is written. After claim, a veto leaves
    /// the job running until explicit recovery records Unknown, never replay.
    pub async fn run_check_job_guarded(
        &mut self,
        id: &JobId,
        mut observe: impl FnMut(u64) -> Result<()>,
    ) -> Result<CheckJobState> {
        let mut tx = self.pool.begin().await?;
        let claim_ms = now_ms()?;
        observe(unsigned(claim_ms)?)?;
        let result = sqlx::query(include_str!("../queries/claim_due_check_job.sql"))
            .bind(claim_ms)
            .bind(id.as_str())
            .execute(&mut *tx)
            .await?;
        if result.rows_affected() != 1 {
            return Err(StoreError::JobTransition);
        }
        let started: i64 = sqlx::query_scalar(
            "SELECT started_ms FROM maintenance_job WHERE job_id=? AND state='running'",
        )
        .bind(id.as_str())
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        let state = if integrity(&self.pool).await.is_ok() {
            CheckJobState::Passed
        } else {
            CheckJobState::Failed
        };
        let finish_ms = now_ms()?;
        observe(unsigned(finish_ms)?)?;
        let result = sqlx::query(include_str!("../queries/finish_check_job.sql"))
            .bind(state.as_str())
            .bind(finish_ms)
            .bind(id.as_str())
            .bind(started)
            .execute(&self.pool)
            .await?;
        if result.rows_affected() != 1 {
            return Err(StoreError::JobTransition);
        }
        Ok(state)
    }
}
