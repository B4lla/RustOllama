//! Durable local download manager. One cooperating CAS root lock, one
//! outstanding claim, no automatic network, authorization or OS reservation.
use super::{
    Error, Limits, MAX_PAGE, Result, Scope, SharedCas, TransferObservation, TransferPhase, db,
    digest, disk_blobs, number, staging_bytes, sum, unsigned,
};
use crate::{
    RECORD_MAX,
    acquisition::{self, Decision, Progress, Request, Review},
    require_id,
};
use serde::Serialize;
use sqlx::SqliteConnection;

const MAX_JOBS: i64 = 4096;
const MAX_JITTER_MS: u64 = 1000;
const BASE_MS: u64 = 1000;
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum JobState {
    Queued,
    Running,
    Retry,
    Paused,
    Ready,
    Blocked,
    Published,
    Cancelled,
}
impl JobState {
    fn parse(s: &str) -> Result<Self> {
        match s {
            "queued" => Ok(Self::Queued),
            "running" => Ok(Self::Running),
            "retry" => Ok(Self::Retry),
            "paused" => Ok(Self::Paused),
            "ready" => Ok(Self::Ready),
            "blocked" => Ok(Self::Blocked),
            "published" => Ok(Self::Published),
            "cancelled" => Ok(Self::Cancelled),
            _ => Err(Error::Integrity),
        }
    }
    fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Retry => "retry",
            Self::Paused => "paused",
            Self::Ready => "ready",
            Self::Blocked => "blocked",
            Self::Published => "published",
            Self::Cancelled => "cancelled",
        }
    }
    fn terminal(self) -> bool {
        matches!(self, Self::Published | Self::Cancelled)
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DownloadJob {
    pub scope_sha256: String,
    pub transfer_id: String,
    pub priority: u32,
    pub budget_bytes: u64,
    pub created_ms: u64,
    pub updated_ms: u64,
    pub revision: u64,
    pub state: JobState,
    pub retries: u32,
    pub next_ms: Option<u64>,
    pub claim_offset: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct JobClaim {
    pub job: DownloadJob,
    pub request: Request,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobOutcome {
    Received(Progress),
    Transient,
    RestartRequired,
    Rejected,
    Interrupted,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobControl {
    Pause,
    Resume,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct QueueUsage {
    pub jobs: u64,
    pub reserved_future_bytes: u64,
    pub observed_staging_bytes: u64,
    pub physical_reservation: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct JobPage {
    pub jobs: Vec<DownloadJob>,
    pub next: Option<String>,
}
/// Metadata-only joined projection. The caller must independently resolve
/// Scope and hold its authority across the read. No URL, headers, raw plan,
/// credentials or execution handle are returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadStatus {
    pub job: DownloadJob,
    pub transfer_phase: TransferPhase,
    pub expected_bytes: u64,
    pub partial_bytes: u64,
    pub partial_present: bool,
    pub manifest_id: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadStatusPage {
    pub jobs: Vec<DownloadStatus>,
    pub next: Option<String>,
}
/// Existing-only read connection under the normal cooperating CAS lock.
/// The inner store is deliberately private: no mutation methods exposed.
pub struct DownloadReview {
    store: SharedCas,
}
impl DownloadReview {
    pub async fn open(root: &std::path::Path) -> Result<Self> {
        use sqlx::{Connection, sqlite::SqliteConnectOptions};
        if !root.is_absolute() {
            return Err(Error::UnsafePath);
        }
        let (root, lock) = super::lock_with_create(root, false)?;
        super::check_root(&root, false)?;
        super::existing(&root.join("index.sqlite"))?;
        super::private_dir(&root.join("blobs"))?;
        super::private_dir(&root.join("staging"))?;
        // Never attempt crash recovery on a read-only observation. A writer
        // must reconcile a remaining rollback journal independently.
        if super::regular(&root.join("index.sqlite-journal"))?.is_some() {
            return Err(Error::State);
        }
        let opts = SqliteConnectOptions::new()
            .filename(root.join("index.sqlite"))
            .read_only(true)
            .create_if_missing(false)
            .foreign_keys(true);
        let mut conn = SqliteConnection::connect_with(&opts).await.map_err(db)?;
        super::schema(&mut conn, 10).await?;
        let integrity: String = sqlx::query_scalar("PRAGMA quick_check(1)")
            .fetch_one(&mut conn)
            .await
            .map_err(db)?;
        if integrity != "ok" {
            return Err(Error::Integrity);
        }
        Ok(Self {
            store: SharedCas {
                conn,
                root,
                _lock: lock,
            },
        })
    }
    pub async fn page(
        &mut self,
        scope: &Scope,
        after: Option<&str>,
        limit: u32,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<DownloadStatusPage> {
        if cancelled() {
            return Err(Error::Cancelled);
        }
        let page = self.store.download_jobs(scope, after, limit).await?;
        let mut jobs = Vec::with_capacity(page.jobs.len());
        for job in page.jobs {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            let observed = self.store.remote_transfer(scope, &job.transfer_id).await?;
            let transfer = observed.transfer;
            let expected_bytes = transfer.plan.spec.bytes;
            if transfer.id != job.transfer_id
                || transfer.scope_sha256 != job.scope_sha256
                || observed.partial_bytes > expected_bytes
                || expected_bytes == 0
                || observed.hash_verified
            {
                return Err(Error::Integrity);
            }
            jobs.push(DownloadStatus {
                job,
                transfer_phase: transfer.phase,
                expected_bytes,
                partial_bytes: observed.partial_bytes,
                partial_present: observed.partial_present,
                manifest_id: transfer.manifest_id,
            });
        }
        if cancelled() {
            return Err(Error::Cancelled);
        }
        Ok(DownloadStatusPage {
            jobs,
            next: page.next,
        })
    }
    pub async fn close(self) -> Result<()> {
        self.store.close().await
    }
}
type Row = (
    String,
    i64,
    i64,
    i64,
    i64,
    i64,
    String,
    i64,
    Option<i64>,
    Option<i64>,
);
const SELECT: &str = "SELECT transfer_id,priority,budget_bytes,created_ms,updated_ms,revision,state,retries,next_ms,claim_offset FROM cas_download_job";
fn budget(bytes: u64) -> Result<u64> {
    bytes
        .checked_mul(2)
        .and_then(|n| n.checked_add(RECORD_MAX))
        .ok_or(Error::Limit)
}
fn decode(scope: &str, row: Row) -> Result<DownloadJob> {
    let (id, priority, b, created, updated, revision, state, retries, next, offset) = row;
    require_id(&id)?;
    let j = DownloadJob {
        scope_sha256: digest(scope.as_bytes()),
        transfer_id: id,
        priority: u32::try_from(priority).map_err(|_| Error::Integrity)?,
        budget_bytes: unsigned(b)?,
        created_ms: unsigned(created)?,
        updated_ms: unsigned(updated)?,
        revision: unsigned(revision)?,
        state: JobState::parse(&state)?,
        retries: u32::try_from(retries).map_err(|_| Error::Integrity)?,
        next_ms: next.map(unsigned).transpose()?,
        claim_offset: offset.map(unsigned).transpose()?,
    };
    if j.priority > 100
        || j.retries > acquisition::MAX_RETRIES
        || j.revision == 0
        || j.budget_bytes == 0
        || j.updated_ms < j.created_ms
        || (j.state == JobState::Running) != j.claim_offset.is_some()
        || (j.state == JobState::Retry) != j.next_ms.is_some()
        || j.next_ms.is_some_and(|n| n < j.updated_ms)
    {
        return Err(Error::Integrity);
    }
    Ok(j)
}
async fn load(conn: &mut SqliteConnection, scope: &str, id: &str) -> Result<Option<DownloadJob>> {
    require_id(id)?;
    let row: Option<Row> = sqlx::query_as(&format!("{SELECT} WHERE scope=? AND transfer_id=?"))
        .bind(scope)
        .bind(id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(db)?;
    row.map(|r| decode(scope, r)).transpose()
}
pub(super) async fn check(conn: &mut SqliteConnection) -> Result<()> {
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM cas_download_job")
        .fetch_one(&mut *conn)
        .await
        .map_err(db)?;
    if n > MAX_JOBS {
        return Err(Error::Limit);
    }
    let keys: Vec<(String, String)> =
        sqlx::query_as("SELECT scope,transfer_id FROM cas_download_job ORDER BY scope,transfer_id")
            .fetch_all(&mut *conn)
            .await
            .map_err(db)?;
    for (s, id) in keys {
        let scope: Scope = serde_json::from_str(&s)?;
        if scope.key()? != s {
            return Err(Error::Integrity);
        }
        let j = load(conn, &s, &id).await?.ok_or(Error::Integrity)?;
        let (phase, raw, created): (String, String, i64) = sqlx::query_as(
            "SELECT phase,record_json,created_ms FROM cas_remote_transfer WHERE scope=? AND id=?",
        )
        .bind(&s)
        .bind(&id)
        .fetch_one(&mut *conn)
        .await
        .map_err(db)?;
        // Transfer ledger has already validated record hash, identity and plan.
        let record: serde_json::Value = serde_json::from_str(&raw)?;
        let bytes = record
            .pointer("/plan/spec/bytes")
            .and_then(|v| v.as_u64())
            .ok_or(Error::Integrity)?;
        if j.budget_bytes != budget(bytes)?
            || j.created_ms < unsigned(created)?
            || j.claim_offset.is_some_and(|o| o >= bytes)
            || (j.state == JobState::Published && phase != "published")
            || (j.state == JobState::Cancelled && phase != "abandoned")
        {
            return Err(Error::Integrity);
        }
        // Nonterminal job + terminal transfer is a recoverable commit gap.
    }
    Ok(())
}
async fn transition(
    conn: &mut SqliteConnection,
    scope: &str,
    old: &DownloadJob,
    state: JobState,
    retries: u32,
    next: Option<u64>,
    offset: Option<u64>,
    at: u64,
) -> Result<DownloadJob> {
    if old.scope_sha256 != digest(scope.as_bytes()) || at < old.updated_ms {
        return Err(Error::Stale);
    }
    let revision = old.revision.checked_add(1).ok_or(Error::Limit)?;
    let r=sqlx::query("UPDATE cas_download_job SET state=?,revision=?,updated_ms=?,retries=?,next_ms=?,claim_offset=?
        WHERE scope=? AND transfer_id=? AND revision=?")
        .bind(state.as_str()).bind(number(revision)?).bind(number(at)?).bind(i64::from(retries))
        .bind(next.map(number).transpose()?).bind(offset.map(number).transpose()?)
        .bind(scope).bind(&old.transfer_id).bind(number(old.revision)?).execute(&mut *conn).await.map_err(db)?;
    if r.rows_affected() != 1 {
        return Err(Error::Stale);
    }
    load(conn, scope, &old.transfer_id)
        .await?
        .ok_or(Error::Integrity)
}
fn phase_state(o: &TransferObservation) -> Option<JobState> {
    match o.transfer.phase {
        TransferPhase::Published => Some(JobState::Published),
        TransferPhase::Abandoned => Some(JobState::Cancelled),
        TransferPhase::Active => None,
    }
}
fn ready_or(o: &TransferObservation, state: JobState) -> JobState {
    if o.partial_bytes == o.transfer.plan.spec.bytes {
        JobState::Ready
    } else {
        state
    }
}
impl SharedCas {
    pub async fn download_job(&mut self, scope: &Scope, id: &str) -> Result<DownloadJob> {
        load(&mut self.conn, &scope.key()?, id)
            .await?
            .ok_or(Error::Missing)
    }
    pub(super) async fn optional_download_job(
        &mut self,
        scope: &Scope,
        id: &str,
    ) -> Result<Option<DownloadJob>> {
        load(&mut self.conn, &scope.key()?, id).await
    }
    async fn exact_job(
        &mut self,
        scope: &Scope,
        expected: &DownloadJob,
        at: u64,
    ) -> Result<DownloadJob> {
        let j = self.download_job(scope, &expected.transfer_id).await?;
        if &j != expected || at < j.updated_ms {
            return Err(Error::Stale);
        }
        Ok(j)
    }
    pub async fn download_jobs(
        &mut self,
        scope: &Scope,
        after: Option<&str>,
        limit: u32,
    ) -> Result<JobPage> {
        if limit == 0 || limit > MAX_PAGE {
            return Err(Error::Limit);
        }
        if let Some(a) = after {
            require_id(a)?;
        }
        let key = scope.key()?;
        let rows: Vec<Row> = sqlx::query_as(&format!(
            "{SELECT} WHERE scope=? AND transfer_id>? ORDER BY transfer_id LIMIT ?"
        ))
        .bind(&key)
        .bind(after.unwrap_or(""))
        .bind(i64::from(limit) + 1)
        .fetch_all(&mut self.conn)
        .await
        .map_err(db)?;
        let mut jobs = rows
            .into_iter()
            .map(|r| decode(&key, r))
            .collect::<Result<Vec<_>>>()?;
        let next = if jobs.len() > limit as usize {
            let _ = jobs.pop();
            jobs.last().map(|j| j.transfer_id.clone())
        } else {
            None
        };
        Ok(JobPage { jobs, next })
    }
    /// Whole-root operator-only accounting. Subtract observed partial from
    /// fixed peak budget; bytes already on disk are counted in staging.
    /// No promise against unrelated raw CAS writes or external disk usage.
    pub async fn download_queue_usage(&mut self) -> Result<QueueUsage> {
        self.queue_usage_except(None).await
    }
    pub(super) async fn queue_future_except(
        &mut self,
        exclude: Option<(&Scope, &str)>,
    ) -> Result<u64> {
        Ok(self
            .queue_usage_except(exclude)
            .await?
            .reserved_future_bytes)
    }
    async fn queue_usage_except(&mut self, exclude: Option<(&Scope, &str)>) -> Result<QueueUsage> {
        let excluded = exclude
            .map(|(scope, id)| scope.key().map(|s| (s, id)))
            .transpose()?;
        let rows: Vec<(String, String, i64)> = sqlx::query_as(
            "SELECT scope,transfer_id,budget_bytes FROM cas_download_job
            WHERE state NOT IN ('published','cancelled') ORDER BY scope,transfer_id LIMIT 4097",
        )
        .fetch_all(&mut self.conn)
        .await
        .map_err(db)?;
        if rows.len() > MAX_JOBS as usize {
            return Err(Error::Limit);
        }
        let mut future = 0_u64;
        for (s, id, b) in &rows {
            let scope: Scope = serde_json::from_str(s)?;
            let o = self.remote_transfer(&scope, id).await?;
            if unsigned(*b)? != budget(o.transfer.plan.spec.bytes)? {
                return Err(Error::Integrity);
            }
            // Until reconciled, terminal transfer retains its job budget.
            if excluded
                .as_ref()
                .is_some_and(|(key, transfer)| key == s && *transfer == id.as_str())
            {
                continue;
            }
            future = future
                .checked_add(
                    unsigned(*b)?
                        .checked_sub(o.partial_bytes)
                        .ok_or(Error::Integrity)?,
                )
                .ok_or(Error::Limit)?;
        }
        Ok(QueueUsage {
            jobs: rows.len() as u64,
            reserved_future_bytes: future,
            observed_staging_bytes: staging_bytes(&self.root)?,
            physical_reservation: false,
        })
    }
    async fn queue_capacity(&mut self, extra: u64, limits: Limits) -> Result<()> {
        let u = self.download_queue_usage().await?;
        let normal = self.reservation_usage().await?.bytes;
        let need = u
            .reserved_future_bytes
            .checked_add(normal)
            .and_then(|n| n.checked_add(extra))
            .ok_or(Error::Limit)?;
        let physical = sum(disk_blobs(&self.root)?.values().copied())?;
        if physical
            .checked_add(u.observed_staging_bytes)
            .and_then(|n| n.checked_add(need))
            .ok_or(Error::Limit)?
            > limits.max_library_bytes
            || fs2::available_space(&self.root)?
                < need
                    .checked_add(limits.free_margin_bytes)
                    .ok_or(Error::Limit)?
        {
            return Err(Error::Quota);
        }
        Ok(())
    }
    pub async fn enqueue_download(
        &mut self,
        scope: &Scope,
        id: &str,
        priority: u32,
        at: u64,
        limits: Limits,
        confirmed: bool,
    ) -> Result<DownloadJob> {
        if !confirmed {
            return Err(Error::State);
        }
        if priority > 100 {
            return Err(Error::Limit);
        }
        let o = self.remote_transfer(scope, id).await?;
        if o.transfer.phase != TransferPhase::Active || at < o.transfer.updated_ms {
            return Err(Error::Stale);
        }
        let key = scope.key()?;
        if let Some(old) = load(&mut self.conn, &key, id).await? {
            if old.priority != priority || old.created_ms != at {
                return Err(Error::Exists);
            }
            return Ok(old);
        }
        let bytes = o.transfer.plan.spec.bytes;
        if bytes > limits.max_blob_bytes {
            return Err(Error::Quota);
        }
        let b = budget(bytes)?;
        self.queue_capacity(
            b.checked_sub(o.partial_bytes).ok_or(Error::Integrity)?,
            limits,
        )
        .await?;
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM cas_download_job")
            .fetch_one(&mut self.conn)
            .await
            .map_err(db)?;
        if count >= MAX_JOBS {
            return Err(Error::Limit);
        }
        let state = ready_or(&o, JobState::Queued);
        sqlx::query("INSERT INTO cas_download_job VALUES(?,?,?,?,?,?,1,?,0,NULL,NULL)")
            .bind(&key)
            .bind(id)
            .bind(i64::from(priority))
            .bind(number(b)?)
            .bind(number(at)?)
            .bind(number(at)?)
            .bind(state.as_str())
            .execute(&mut self.conn)
            .await
            .map_err(db)?;
        self.download_job(scope, id).await
    }
    /// Deterministic scope-local ordering, highest priority then oldest.
    /// Root-wide running index prevents two simultaneous claims. Selection
    /// is read-only and doesn't grant permission to download.
    pub async fn next_download(&mut self, scope: &Scope, at: u64) -> Result<Option<DownloadJob>> {
        let key = scope.key()?;
        let row: Option<Row> = sqlx::query_as(&format!(
            "{SELECT} WHERE scope=? AND (state='queued' OR (state='retry' AND next_ms<=?))
            AND updated_ms<=? ORDER BY priority DESC,created_ms,transfer_id LIMIT 1"
        ))
        .bind(&key)
        .bind(number(at)?)
        .bind(number(at)?)
        .fetch_optional(&mut self.conn)
        .await
        .map_err(db)?;
        row.map(|r| decode(&key, r)).transpose()
    }
    pub async fn claim_download(
        &mut self,
        scope: &Scope,
        expected: &DownloadJob,
        metadata: &[u8],
        review: Review,
        at: u64,
        limits: Limits,
    ) -> Result<JobClaim> {
        let j = self.exact_job(scope, expected, at).await?;
        if !matches!(j.state, JobState::Queued | JobState::Retry)
            || j.next_ms.is_some_and(|n| at < n)
        {
            return Err(Error::State);
        }
        let running: i64 =
            sqlx::query_scalar("SELECT count(*) FROM cas_download_job WHERE state='running'")
                .fetch_one(&mut self.conn)
                .await
                .map_err(db)?;
        if running != 0 {
            return Err(Error::Busy);
        }
        self.queue_capacity(0, limits).await?;
        let req = self
            .remote_transfer_request(scope, &j.transfer_id, metadata, review, limits)
            .await?;
        if req.verify_only {
            return Err(Error::State);
        } // reconcile to Ready, don't request bytes
        let job = transition(
            &mut self.conn,
            &scope.key()?,
            &j,
            JobState::Running,
            j.retries,
            None,
            Some(req.offset),
            at,
        )
        .await?;
        Ok(JobClaim { job, request: req })
    }
    /// Finish only the matching claim. Actual bytes, not a worker's claimed
    /// count, decide progression. No-progress and transient responses share
    /// a maximum three-retry budget; progress resets it. Never auto-restart.
    pub async fn finish_download(
        &mut self,
        scope: &Scope,
        claim: &JobClaim,
        outcome: JobOutcome,
        at: u64,
        jitter_ms: u64,
    ) -> Result<DownloadJob> {
        let j = self.exact_job(scope, &claim.job, at).await?;
        if j.state != JobState::Running
            || j.claim_offset != Some(claim.request.offset)
            || jitter_ms > MAX_JITTER_MS
        {
            return Err(Error::State);
        }
        let o = self.remote_transfer(scope, &j.transfer_id).await?;
        if o.transfer.plan.spec.request(claim.request.offset)? != claim.request {
            return Err(Error::Stale);
        }
        if let Some(state) = phase_state(&o) {
            return transition(
                &mut self.conn,
                &scope.key()?,
                &j,
                state,
                j.retries,
                None,
                None,
                at,
            )
            .await;
        }
        if o.partial_bytes < claim.request.offset {
            return Err(Error::Integrity);
        }
        let advanced = o.partial_bytes > claim.request.offset;
        let mut retries = j.retries;
        let mut next = None;
        let state = match outcome {
            JobOutcome::Received(p) => {
                let offset = match p {
                    Progress::Incomplete { offset }
                    | Progress::Complete { offset }
                    | Progress::Cancelled { offset } => offset,
                };
                if offset != o.partial_bytes
                    || matches!(p, Progress::Complete { .. })
                        != (offset == o.transfer.plan.spec.bytes)
                        && !matches!(p, Progress::Cancelled { .. })
                {
                    return Err(Error::Integrity);
                }
                if matches!(p, Progress::Cancelled { .. }) {
                    JobState::Paused
                } else if offset == o.transfer.plan.spec.bytes {
                    retries = 0;
                    JobState::Ready
                } else if advanced {
                    retries = 0;
                    JobState::Queued
                } else {
                    retry_state(&mut retries, &mut next, at, jitter_ms)?
                }
            }
            JobOutcome::Transient if !advanced => {
                retry_state(&mut retries, &mut next, at, jitter_ms)?
            }
            JobOutcome::Transient => JobState::Paused, // uncertain writer: explicit review
            JobOutcome::RestartRequired | JobOutcome::Rejected => JobState::Blocked,
            JobOutcome::Interrupted => JobState::Paused,
        };
        transition(
            &mut self.conn,
            &scope.key()?,
            &j,
            state,
            retries,
            next,
            None,
            at,
        )
        .await
    }
    pub async fn control_download(
        &mut self,
        scope: &Scope,
        expected: &DownloadJob,
        action: JobControl,
        at: u64,
        confirmed: bool,
    ) -> Result<DownloadJob> {
        if !confirmed {
            return Err(Error::State);
        }
        let j = self.exact_job(scope, expected, at).await?;
        let o = self.remote_transfer(scope, &j.transfer_id).await?;
        if phase_state(&o).is_some() {
            return Err(Error::State);
        }
        let (state, retries) = match action {
            JobControl::Pause
                if matches!(
                    j.state,
                    JobState::Queued | JobState::Retry | JobState::Ready | JobState::Blocked
                ) =>
            {
                (JobState::Paused, j.retries)
            }
            JobControl::Resume if matches!(j.state, JobState::Paused | JobState::Blocked) => {
                (ready_or(&o, JobState::Queued), 0)
            }
            _ => return Err(Error::State),
        };
        transition(
            &mut self.conn,
            &scope.key()?,
            &j,
            state,
            retries,
            None,
            None,
            at,
        )
        .await
    }
    /// A cancelled job abandons its transfer first. If interrupted between
    /// the two commits, reconcile observes the terminal transfer next time.
    /// Never deletes partials or retires previously staged refs.
    pub async fn cancel_download(
        &mut self,
        scope: &Scope,
        expected: &DownloadJob,
        offset: u64,
        at: u64,
        confirmed: bool,
    ) -> Result<DownloadJob> {
        if !confirmed {
            return Err(Error::State);
        }
        let j = self.exact_job(scope, expected, at).await?;
        if j.state.terminal() || j.state == JobState::Running {
            return Err(Error::Busy);
        }
        self.abandon_remote_transfer(scope, &j.transfer_id, offset, at, true)
            .await?;
        transition(
            &mut self.conn,
            &scope.key()?,
            &j,
            JobState::Cancelled,
            j.retries,
            None,
            None,
            at,
        )
        .await
    }
    /// Explicit reconciliation after process restart or publication.
    /// Interrupted claims become paused; complete partials only become Ready
    /// when a queued/retry job is reconciled, never hash-verified implicitly.
    pub async fn reconcile_download(
        &mut self,
        scope: &Scope,
        expected: &DownloadJob,
        at: u64,
        confirmed: bool,
    ) -> Result<DownloadJob> {
        if !confirmed {
            return Err(Error::State);
        }
        let j = self.exact_job(scope, expected, at).await?;
        let o = self.remote_transfer(scope, &j.transfer_id).await?;
        if j.state.terminal() {
            if phase_state(&o) != Some(j.state) {
                return Err(Error::Integrity);
            }
            return Ok(j);
        }
        let state = if let Some(s) = phase_state(&o) {
            s
        } else if j.state == JobState::Running {
            JobState::Paused
        } else if matches!(j.state, JobState::Queued | JobState::Retry)
            && o.partial_bytes == o.transfer.plan.spec.bytes
        {
            JobState::Ready
        } else if j.state == JobState::Ready && o.partial_bytes != o.transfer.plan.spec.bytes {
            JobState::Blocked
        } else {
            return Ok(j);
        };
        transition(
            &mut self.conn,
            &scope.key()?,
            &j,
            state,
            j.retries,
            None,
            None,
            at,
        )
        .await
    }
}
fn retry_state(
    retries: &mut u32,
    next: &mut Option<u64>,
    at: u64,
    jitter: u64,
) -> Result<JobState> {
    if let Some(delay) =
        acquisition::retry_delay(Decision::RetryTransient, *retries, BASE_MS, jitter)
    {
        *retries += 1;
        *next = Some(at.checked_add(delay).ok_or(Error::Limit)?);
        Ok(JobState::Retry)
    } else {
        Ok(JobState::Blocked)
    }
}
