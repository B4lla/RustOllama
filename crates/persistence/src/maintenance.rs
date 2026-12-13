//! Durable execution of a fixed, internal SQLite integrity check. Offline trusted
//! operator only; this does not authorize shell commands, sandboxed jobs or IPC.
use crate::{Instance, Result, StoreError, events::guarded_clock_in_tx, storage::integrity};
use ai_domain::JobId;
use std::{
    collections::BTreeSet,
    time::{SystemTime, UNIX_EPOCH},
};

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

/// The laboratory batch limit is the existing inventory page bound.
pub const CHECK_BATCH_LIMIT: usize = 16;
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckAdmission {
    pub id: JobId,
    pub window: Option<CheckWindow>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckInventory {
    All,
    Pending,
    Scheduled,
}
impl CheckInventory {
    fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Pending => "pending",
            Self::Scheduled => "scheduled",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckJobDetail {
    pub id: JobId,
    pub job: CheckJob,
    pub window: Option<CheckWindow>,
}
impl CheckJobDetail {
    /// Time classification only; this does not reserve a job or authorize dispatch.
    pub fn eligibility(&self, at_ms: u64) -> &'static str {
        if self.job.state != CheckJobState::Queued {
            return "terminal_or_running";
        }
        match self.window {
            None => "unscheduled",
            Some(window) => window.eligibility(at_ms),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckDetailPage {
    pub records: Vec<CheckJobDetail>,
    pub next: Option<JobId>,
}

/// Compatibility with the scheduled-window inventory in PR-05.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduledCheckRecord {
    pub id: JobId,
    pub job: CheckJob,
    pub window: CheckWindow,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduledCheckPage {
    pub records: Vec<ScheduledCheckRecord>,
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
/// Read-only classification of the fixed queue, using one statement and UTC instant.
/// Due is temporal eligibility, not permission; a running job blocks dispatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckQueueSnapshot {
    pub observed_ms: u64,
    pub queued: u64,
    pub running: u64,
    pub unscheduled: u64,
    pub due: u64,
    pub future: u64,
    pub expired: u64,
    pub next_window_ms: Option<u64>,
    /// Observed candidate only; the durable claim must revalidate it.
    pub next_job: Option<JobId>,
}
impl CheckQueueSnapshot {
    pub fn dispatch_pending(&self) -> bool {
        self.next_job.is_some()
    }
    /// Combined time-eligible count, corresponding to PR-01 eligible / PR-05 ready.
    pub fn eligible(&self) -> u64 {
        self.unscheduled.saturating_add(self.due)
    }
    pub fn queued_total(&self) -> u64 {
        self.queued
    }
    pub fn next_due(&self) -> Option<&JobId> {
        self.next_job.as_ref()
    }
}
/// Atomic mutation and its post-state at the same caller-supplied UTC instant.
/// The snapshot is observational, not a reservation or clock authorization.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckQueueMutation {
    pub changed: u64,
    pub snapshot: CheckQueueSnapshot,
}
/// Result of choosing and claiming the next fixed check within one transaction.
/// Idle is observational, not a failed execution or a retryable claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckDispatchOutcome {
    Idle(CheckQueueSnapshot),
    Completed { id: JobId, state: CheckJobState },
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

type DetailRow = (
    String,
    String,
    i64,
    i64,
    Option<i64>,
    Option<i64>,
    Option<i64>,
);
type SnapshotRow = (i64, i64, i64, i64, i64, i64, Option<i64>, Option<String>);

fn decode_detail(row: DetailRow) -> Result<CheckJobDetail> {
    let (id, state, created, updated, started, start, end) = row;
    let job = decode_job(&state, created, updated, started)?;
    let window = match (start, end) {
        (None, None) => None,
        (Some(start), Some(end))
            if start >= created
                && end > start
                && !started.is_some_and(|value| value < start || value >= end)
                && (job.state != CheckJobState::Queued || updated < end) =>
        {
            Some(CheckWindow {
                not_before_ms: unsigned(start)?,
                expires_ms: unsigned(end)?,
            })
        }
        _ => return Err(StoreError::Integrity),
    };
    Ok(CheckJobDetail {
        id: JobId::parse(&id).map_err(|_| StoreError::Integrity)?,
        job,
        window,
    })
}

fn validate_batch<'a>(ids: impl IntoIterator<Item = &'a JobId>, count: usize) -> Result<()> {
    if !(1..=CHECK_BATCH_LIMIT).contains(&count) {
        return Err(StoreError::InvalidJobBatch);
    }
    let mut seen = BTreeSet::new();
    for id in ids {
        if !seen.insert(id.as_str()) {
            return Err(StoreError::InvalidJobBatch);
        }
    }
    Ok(())
}

impl Instance {
    /// A duplicate job ID is rejected, including terminal IDs. A new task needs
    /// a new explicit operator-selected ID. IDs are not credentials.
    pub async fn queue_check_job(&self, id: &JobId, created_ms: u64) -> Result<()> {
        self.admit_check_jobs(
            &[CheckAdmission {
                id: id.clone(),
                window: None,
            }],
            created_ms,
        )
        .await
    }
    /// Atomically create the job and its immutable window, without dispatch.
    pub async fn schedule_check_job(
        &self,
        id: &JobId,
        created_ms: u64,
        window: CheckWindow,
    ) -> Result<()> {
        self.admit_check_jobs(
            &[CheckAdmission {
                id: id.clone(),
                window: Some(window),
            }],
            created_ms,
        )
        .await
    }
    /// All-or-nothing admission of explicit IDs and optional immutable windows.
    /// No replacement, recurrence, automatic retry or arbitrary executable.
    pub async fn admit_check_jobs(&self, jobs: &[CheckAdmission], created_ms: u64) -> Result<()> {
        validate_batch(jobs.iter().map(|job| &job.id), jobs.len())?;
        let created = integer(created_ms)?;
        for job in jobs {
            if let Some(window) = job.window {
                if created_ms > window.not_before_ms || window.not_before_ms >= window.expires_ms {
                    return Err(StoreError::JobTransition);
                }
                integer(window.not_before_ms)?;
                integer(window.expires_ms)?;
            }
        }
        let mut tx = self.pool.begin().await?;
        for job in jobs {
            let inserted = sqlx::query(include_str!("../queries/queue_check_job.sql"))
                .bind(job.id.as_str())
                .bind(created)
                .bind(created)
                .execute(&mut *tx)
                .await?;
            if inserted.rows_affected() != 1 {
                return Err(StoreError::JobTransition);
            }
            if let Some(window) = job.window {
                sqlx::query(
                    "INSERT INTO maintenance_window(job_id,not_before_ms,expires_ms) VALUES(?,?,?)",
                )
                .bind(job.id.as_str())
                .bind(integer(window.not_before_ms)?)
                .bind(integer(window.expires_ms)?)
                .execute(&mut *tx)
                .await?;
            }
        }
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
    /// Expire one bounded batch and read the resulting queue in the same transaction.
    pub async fn expire_check_queue(&self, at_ms: u64) -> Result<CheckQueueMutation> {
        let at = integer(at_ms)?;
        let mut tx = self.pool.begin().await?;
        let changed = sqlx::query(include_str!("../queries/expire_check_windows_v13.sql"))
            .bind(at)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        let row: SnapshotRow = sqlx::query_as(include_str!("../queries/check_queue_snapshot.sql"))
            .bind(at)
            .fetch_one(&mut *tx)
            .await?;
        let snapshot = decode_snapshot(row, at_ms)?;
        tx.commit().await?;
        Ok(CheckQueueMutation { changed, snapshot })
    }
    /// Supervisor/offline production-facing expiry sample. The UTC observation,
    /// durable floor, cancellation and returned snapshot share one transaction.
    /// A rejected clock sample or stop request leaves the queue unchanged.
    pub async fn expire_check_queue_guarded(
        &mut self,
        observe: impl FnOnce(u64) -> Result<()>,
    ) -> Result<CheckQueueMutation> {
        let mut tx = self.pool.begin().await?;
        let at_ms = guarded_clock_in_tx(&mut tx, || {
            let at = unsigned(now_ms()?)?;
            observe(at)?;
            Ok(at)
        })
        .await?;
        let now = integer(at_ms)?;
        let changed = sqlx::query(include_str!("../queries/expire_check_windows_v13.sql"))
            .bind(now)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        let row: SnapshotRow = sqlx::query_as(include_str!("../queries/check_queue_snapshot.sql"))
            .bind(now)
            .fetch_one(&mut *tx)
            .await?;
        let snapshot = decode_snapshot(row, at_ms)?;
        tx.commit().await?;
        Ok(CheckQueueMutation { changed, snapshot })
    }

    /// Compatibility with the PR-04 clock guard consumer.
    pub async fn expire_check_windows_guarded(
        &mut self,
        observe: impl FnOnce(u64) -> Result<()>,
    ) -> Result<u64> {
        Ok(self.expire_check_queue_guarded(observe).await?.changed)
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
        let row: Option<(String, i64, i64, Option<i64>)> =
            sqlx::query_as(include_str!("../queries/check_job_status.sql"))
                .bind(id.as_str())
                .fetch_optional(&self.pool)
                .await?;
        row.map(|(state, created, updated, started)| decode_job(&state, created, updated, started))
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
        self.check_job_page(after, limit, false).await
    }
    /// Pending durable records only, including expired windows until cancelled.
    /// Keyset ordering is by ID; each page is a new observation, not a reservation.
    pub async fn list_pending_check_jobs(
        &self,
        after: Option<&JobId>,
        limit: u32,
    ) -> Result<CheckJobPage> {
        self.check_job_page(after, limit, true).await
    }
    async fn check_job_page(
        &self,
        after: Option<&JobId>,
        limit: u32,
        pending_only: bool,
    ) -> Result<CheckJobPage> {
        if !(1..=16).contains(&limit) {
            return Err(StoreError::InvalidJobPage);
        }
        let query = if pending_only {
            include_str!("../queries/list_pending_check_jobs.sql")
        } else {
            include_str!("../queries/list_check_jobs.sql")
        };
        let rows: Vec<(String, String, i64, i64, Option<i64>)> = sqlx::query_as(query)
            .bind(after.map_or("", JobId::as_str))
            .bind(i64::from(limit) + 1)
            .fetch_all(&self.pool)
            .await?;
        let mut records: Vec<CheckJobRecord> = rows
            .into_iter()
            .map(|(id, state, created, updated, started)| {
                Ok(CheckJobRecord {
                    id: JobId::parse(&id).map_err(|_| StoreError::Integrity)?,
                    job: decode_job(&state, created, updated, started)?,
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
    /// Joined observation of a single job and its optional immutable window.
    pub async fn check_job_detail(&self, id: &JobId) -> Result<Option<CheckJobDetail>> {
        let row: Option<DetailRow> =
            sqlx::query_as(include_str!("../queries/check_job_detail.sql"))
                .bind(id.as_str())
                .fetch_optional(&self.pool)
                .await?;
        row.map(decode_detail).transpose()
    }

    /// One joined query, bounded by the existing page limit; no N+1 reads.
    /// Each page is a new observation, not a transaction spanning pages.
    pub async fn list_check_details(
        &self,
        mode: CheckInventory,
        after: Option<&JobId>,
        limit: u32,
    ) -> Result<CheckDetailPage> {
        if !(1..=16).contains(&limit) {
            return Err(StoreError::InvalidJobPage);
        }
        let rows: Vec<DetailRow> =
            sqlx::query_as(include_str!("../queries/list_check_details.sql"))
                .bind(after.map_or("", JobId::as_str))
                .bind(i64::from(limit) + 1)
                .bind(mode.as_str())
                .fetch_all(&self.pool)
                .await?;
        let mut records = rows
            .into_iter()
            .map(decode_detail)
            .collect::<Result<Vec<_>>>()?;
        let next = if records.len() > limit as usize {
            let _ = records.pop();
            Some(records.last().ok_or(StoreError::Integrity)?.id.clone())
        } else {
            None
        };
        Ok(CheckDetailPage { records, next })
    }
    pub async fn list_scheduled_checks(
        &self,
        after: Option<&JobId>,
        limit: u32,
    ) -> Result<ScheduledCheckPage> {
        let page = self
            .list_check_details(CheckInventory::Scheduled, after, limit)
            .await?;
        let records = page
            .records
            .into_iter()
            .map(|record| {
                Ok(ScheduledCheckRecord {
                    id: record.id,
                    job: record.job,
                    window: record.window.ok_or(StoreError::Integrity)?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(ScheduledCheckPage {
            records,
            next: page.next,
        })
    }

    /// One SQLite snapshot; no expiry materialization, recovery or claim.
    pub async fn check_queue_snapshot(&self, at_ms: u64) -> Result<CheckQueueSnapshot> {
        let row: SnapshotRow = sqlx::query_as(include_str!("../queries/check_queue_snapshot.sql"))
            .bind(integer(at_ms)?)
            .fetch_one(&self.pool)
            .await?;
        decode_snapshot(row, at_ms)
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

    /// Only queued jobs may be cancelled. There is no interrupt claim for the
    /// SQLite worker: an in-flight check cannot be reported as cancelled.
    pub async fn cancel_check_job(&self, id: &JobId, at_ms: u64) -> Result<()> {
        self.cancel_check_jobs(&[id.clone()], at_ms).await
    }
    /// Cancel only explicitly named queued IDs. A missing, active or terminal
    /// job aborts the whole batch. No wildcard, interrupt or replay.
    pub async fn cancel_check_jobs(&self, ids: &[JobId], at_ms: u64) -> Result<()> {
        validate_batch(ids.iter(), ids.len())?;
        let at = integer(at_ms)?;
        let mut tx = self.pool.begin().await?;
        for id in ids {
            let result = sqlx::query(include_str!("../queries/cancel_check_job_v13.sql"))
                .bind(at)
                .bind(id.as_str())
                .execute(&mut *tx)
                .await?;
            if result.rows_affected() != 1 {
                return Err(StoreError::JobTransition);
            }
        }
        tx.commit().await?;
        Ok(())
    }
    /// Conservative supervised-dispatch check across process restarts. The
    /// persisted projection is a lower bound, not an authoritative UTC source.
    /// No state is mutated; recovery may still mark interrupted jobs unknown.
    pub async fn ensure_check_clock_floor(&self, at_ms: u64) -> Result<()> {
        let floor: Option<i64> = sqlx::query_scalar("SELECT max(updated_ms) FROM maintenance_job")
            .fetch_one(&self.pool)
            .await?;
        if let Some(floor) = floor {
            if unsigned(floor)? > at_ms {
                return Err(StoreError::MaintenanceClock);
            }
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
    /// For an abnormal exit after startup recovery, under the exclusive lease.
    /// No reliable UTC sample is required: keep the previous projection time
    /// and record only the fact that the physical outcome is unknown.
    /// The existing transition journal records that projection, not a new audit time.
    pub async fn recover_check_jobs_preserving_timestamp(&mut self) -> Result<u64> {
        let mut tx = self.pool.begin().await?;
        crate::events::validate_recovery_preflight(&mut tx).await?;
        let changed =
            sqlx::query("UPDATE maintenance_job SET state='unknown' WHERE state='running'")
                .execute(&mut *tx)
                .await?
                .rows_affected();
        tx.commit().await?;
        Ok(changed)
    }

    /// Recover interrupted fixed jobs and observe the resulting queue atomically.
    /// Does not recover other run types or dispatch new work.
    pub async fn recover_check_queue(&mut self, at_ms: u64) -> Result<CheckQueueMutation> {
        let at = integer(at_ms)?;
        let mut tx = self.pool.begin().await?;
        let changed = sqlx::query(include_str!("../queries/recover_check_jobs.sql"))
            .bind(at)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        let row: SnapshotRow = sqlx::query_as(include_str!("../queries/check_queue_snapshot.sql"))
            .bind(at)
            .fetch_one(&mut *tx)
            .await?;
        let snapshot = decode_snapshot(row, at_ms)?;
        tx.commit().await?;
        Ok(CheckQueueMutation { changed, snapshot })
    }
    /// Select a single queued fixed maintenance job in stable order. No claim
    /// is implied: run_check_job still performs the durable conditional claim.
    /// Call only under the trusted instance lease, after startup recovery.
    pub async fn next_check_job(&self) -> Result<Option<JobId>> {
        self.next_check_job_at(unsigned(now_ms()?)?).await
    }
    pub async fn next_check_job_at(&self, at_ms: u64) -> Result<Option<JobId>> {
        Ok(self.check_queue_snapshot(at_ms).await?.next_job)
    }
    /// Execute the real existing integrity routine. Durable claim is committed
    /// before the check. A crash or failed result write leaves a running job for
    /// explicit recovery as unknown; a terminal ID cannot be executed again.
    /// Exclusive &mut self prevents same-instance recovery while this runs.
    pub async fn run_check_job(&mut self, id: &JobId) -> Result<CheckJobState> {
        self.run_check_job_guarded(id, |_| Ok(())).await
    }

    /// The trusted supervisor may reject the actual wall-clock sample immediately
    /// before claim or finish. It cannot supply a substitute time. Rejection
    /// before claim rolls back; after claim it leaves the job running for
    /// conservative recovery as unknown. This is not a permission grant.
    pub async fn run_check_job_guarded(
        &mut self,
        id: &JobId,
        observe: impl FnMut(u64) -> Result<()>,
    ) -> Result<CheckJobState> {
        match self.dispatch_check_job(Some(id), observe).await? {
            CheckDispatchOutcome::Completed { state, .. } => Ok(state),
            CheckDispatchOutcome::Idle(_) => Err(StoreError::Integrity),
        }
    }

    /// Select and claim using one SQLite transaction and the same real UTC
    /// sample. A previously observed candidate is never used as authority.
    /// No eligible candidate is a normal idle outcome; no job is replayed.
    pub async fn run_next_check_job_guarded(
        &mut self,
        observe: impl FnMut(u64) -> Result<()>,
    ) -> Result<CheckDispatchOutcome> {
        self.dispatch_check_job(None, observe).await
    }

    async fn dispatch_check_job(
        &mut self,
        explicit: Option<&JobId>,
        mut observe: impl FnMut(u64) -> Result<()>,
    ) -> Result<CheckDispatchOutcome> {
        let mut tx = self.pool.begin().await?;
        let claim_ms = integer(
            guarded_clock_in_tx(&mut tx, || {
                let at = unsigned(now_ms()?)?;
                observe(at)?;
                Ok(at)
            })
            .await?,
        )?;
        let id = match explicit {
            Some(id) => id.clone(),
            None => {
                let row: SnapshotRow =
                    sqlx::query_as(include_str!("../queries/check_queue_snapshot.sql"))
                        .bind(claim_ms)
                        .fetch_one(&mut *tx)
                        .await?;
                let snapshot = decode_snapshot(row, unsigned(claim_ms)?)?;
                match snapshot.next_job.as_ref() {
                    Some(id) => id.clone(),
                    None => {
                        tx.commit().await?;
                        return Ok(CheckDispatchOutcome::Idle(snapshot));
                    }
                }
            }
        };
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
        let mut tx = self.pool.begin().await?;
        let finish_ms = integer(
            guarded_clock_in_tx(&mut tx, || {
                let at = unsigned(now_ms()?)?;
                observe(at)?;
                Ok(at)
            })
            .await?,
        )?;
        let result = sqlx::query(include_str!("../queries/finish_check_job.sql"))
            .bind(state.as_str())
            .bind(finish_ms)
            .bind(id.as_str())
            .bind(started)
            .execute(&mut *tx)
            .await?;
        if result.rows_affected() != 1 {
            return Err(StoreError::JobTransition);
        }
        tx.commit().await?;
        Ok(CheckDispatchOutcome::Completed { id, state })
    }
}

fn decode_snapshot(row: SnapshotRow, at_ms: u64) -> Result<CheckQueueSnapshot> {
    let (queued, running, unscheduled, due, future, expired, next, candidate) = row;
    let snapshot = CheckQueueSnapshot {
        observed_ms: at_ms,
        queued: unsigned(queued)?,
        running: unsigned(running)?,
        unscheduled: unsigned(unscheduled)?,
        due: unsigned(due)?,
        future: unsigned(future)?,
        expired: unsigned(expired)?,
        next_window_ms: next.map(unsigned).transpose()?,
        next_job: candidate
            .map(|id| JobId::parse(&id).map_err(|_| StoreError::Integrity))
            .transpose()?,
    };
    let classified = snapshot
        .unscheduled
        .checked_add(snapshot.due)
        .and_then(|n| n.checked_add(snapshot.future))
        .and_then(|n| n.checked_add(snapshot.expired));
    if classified != Some(snapshot.queued)
        || snapshot.running > 1
        || (snapshot.future == 0) != snapshot.next_window_ms.is_none()
        || snapshot.next_window_ms.is_some_and(|next| next <= at_ms)
        || snapshot.next_job.is_some()
            != (snapshot.running == 0 && (snapshot.unscheduled != 0 || snapshot.due != 0))
    {
        return Err(StoreError::Integrity);
    }
    Ok(snapshot)
}

/// Proven cancellation causes. Historical cancellations remain None.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckCancelReason {
    Operator,
    WindowExpired,
    RestoreQuarantine,
}
impl CheckCancelReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Operator => "operator",
            Self::WindowExpired => "window_expired",
            Self::RestoreQuarantine => "restore_quarantine",
        }
    }
}
impl Instance {
    pub async fn check_cancel_reason(&self, id: &JobId) -> Result<Option<CheckCancelReason>> {
        let row: Option<(String, Option<String>)> =
            sqlx::query_as("SELECT state,cancel_reason FROM maintenance_job WHERE job_id=?")
                .bind(id.as_str())
                .fetch_optional(&self.pool)
                .await?;
        let (state, reason) = row.ok_or(StoreError::JobTransition)?;
        match (state.as_str(), reason.as_deref()) {
            (_, None) => Ok(None),
            ("cancelled", Some("operator")) => Ok(Some(CheckCancelReason::Operator)),
            ("cancelled", Some("window_expired")) => Ok(Some(CheckCancelReason::WindowExpired)),
            ("cancelled", Some("restore_quarantine")) => {
                Ok(Some(CheckCancelReason::RestoreQuarantine))
            }
            _ => Err(StoreError::Integrity),
        }
    }
}
