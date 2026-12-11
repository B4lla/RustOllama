//! Durable, metadata-only script attempt lifecycle in the dedicated skill DB.
//! A started attempt is never replayed, even if a crash happened before spawn.
use super::{
    scripts::{OwnedExecution, Plan},
    store::{Store, StoreError, Version},
};
use crate::skills::Error;
use ai_domain::RunId;
use ai_tool_broker::{Approval, Policy, Scope};
use sha2::{Digest, Sha256};
use sqlx::Row;
use std::{future::Future, time::Duration};
use tokio::{
    sync::watch,
    time::{Instant, sleep, sleep_until, timeout},
};

const SCHEMA: &str = include_str!("script_attempt.sql");
const MAX_ATTEMPTS: i64 = 10_000;
// Allow bounded engine cleanup after stopping, not additional script runtime.
const STOP_GRACE: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(100);
#[derive(Debug)]
pub enum JournalError {
    Store(StoreError),
    Sql(sqlx::Error),
    Skill(Error),
    Conflict,
    Integrity,
    Unavailable,
}
impl From<StoreError> for JournalError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}
impl From<sqlx::Error> for JournalError {
    fn from(e: sqlx::Error) -> Self {
        Self::Sql(e)
    }
}
impl From<Error> for JournalError {
    fn from(e: Error) -> Self {
        Self::Skill(e)
    }
}
type Result<T> = std::result::Result<T, JournalError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i64)]
pub enum State {
    Running = 0,
    CancelRequested = 1,
    Succeeded = 2,
    Failed = 3,
    Cancelled = 4,
    TimedOut = 5,
    Reconciliation = 6,
}
impl State {
    fn parse(value: i64) -> Result<Self> {
        match value {
            0 => Ok(Self::Running),
            1 => Ok(Self::CancelRequested),
            2 => Ok(Self::Succeeded),
            3 => Ok(Self::Failed),
            4 => Ok(Self::Cancelled),
            5 => Ok(Self::TimedOut),
            6 => Ok(Self::Reconciliation),
            _ => Err(JournalError::Integrity),
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    User,
    Timeout,
    Revoked,
    StorageUnavailable,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Exited(i32),
    Cancelled,
    TimedOut,
    OutputLimit,
    Failed,
}
/// The executor is trusted to report actual process-tree cleanup. Output is
/// transient, never written to the journal. Do not log this type.
pub struct Report {
    pub outcome: Outcome,
    pub process_tree_reaped: bool,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub run: RunId,
    pub attempt: u64,
    pub state: State,
    pub started_ms: u64,
    pub changed_ms: u64,
    pub output_hash: Option<[u8; 32]>,
    pub output_bytes: Option<usize>,
    pub exit_code: Option<i32>,
}
pub struct Completed {
    pub record: Record,
    /// Absent if the executor failed, exceeded its contract, or could not
    /// establish that the full process tree was reaped.
    pub output: Option<Report>,
}
pub struct Journal<'a> {
    store: &'a Store,
}
struct Key {
    scope: Scope,
    run: RunId,
    attempt: i64,
    fingerprint: [u8; 32],
}
impl Key {
    fn new(scope: &Scope, run: &RunId, attempt: u64, fingerprint: [u8; 32]) -> Result<Self> {
        if scope.conversation.is_none() || attempt == 0 {
            return Err(JournalError::Unavailable);
        }
        Ok(Self {
            scope: scope.clone(),
            run: run.clone(),
            attempt: i64::try_from(attempt).map_err(|_| JournalError::Integrity)?,
            fingerprint,
        })
    }
    fn project(&self) -> &str {
        self.scope
            .project
            .as_ref()
            .map(|p| p.as_str())
            .unwrap_or("")
    }
    fn chat(&self) -> Result<&str> {
        self.scope
            .conversation
            .as_ref()
            .map(|c| c.as_str())
            .ok_or(JournalError::Unavailable)
    }
}
fn clock(now: u64) -> Result<i64> {
    i64::try_from(now).map_err(|_| JournalError::Integrity)
}
fn hash_output(out: &Report) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"rust-ai-script-output-v1");
    for bytes in [&out.stdout, &out.stderr] {
        h.update((bytes.len() as u64).to_le_bytes());
        h.update(bytes);
    }
    h.finalize().into()
}
impl<'a> Journal<'a> {
    /// Explicit idempotent install in the dedicated skill database. Existing
    /// journals are preserved; never install in the daemon's shared schema.
    pub async fn install(store: &'a Store) -> Result<Self> {
        sqlx::query(SCHEMA).execute(store.pool()).await?;
        Ok(Self { store })
    }
    fn check(&self, scope: &Scope, member: &impl Fn(&Scope) -> bool) -> Result<()> {
        if scope.owner != self.store.scope().owner
            || scope.workspace != self.store.scope().workspace
            || scope.conversation.is_none()
            || !member(self.store.scope())
            || !member(scope)
        {
            return Err(JournalError::Unavailable);
        }
        Ok(())
    }
    async fn claim(&self, key: &Key, version: Version, now: u64) -> Result<()> {
        // One write statement checks the live library CAS and cap, and claims
        // the unique attempt. A duplicate always fails (including terminal).
        let n = sqlx::query("INSERT INTO skill_script_attempt (owner,workspace,project,conversation,run,attempt,fingerprint,generation,state_hash,state,started_ms,changed_ms) SELECT owner,workspace,?,?,?,?,?,generation,state_hash,0,?,? FROM skill_state WHERE owner=? AND workspace=? AND generation=? AND state_hash=? AND (SELECT count(*) FROM skill_script_attempt WHERE owner=? AND workspace=?) < ? ON CONFLICT(owner,workspace,run,attempt) DO NOTHING")
            .bind(key.project()).bind(key.chat()?).bind(key.run.as_str()).bind(key.attempt).bind(key.fingerprint.as_slice())
            .bind(clock(now)?).bind(clock(now)?).bind(key.scope.owner.as_str()).bind(key.scope.workspace.as_str())
            .bind(version.generation()).bind(version.fingerprint().as_slice())
            .bind(key.scope.owner.as_str()).bind(key.scope.workspace.as_str()).bind(MAX_ATTEMPTS)
            .execute(self.store.pool()).await?.rows_affected();
        if n != 1 {
            return Err(JournalError::Conflict);
        }
        Ok(())
    }
    async fn live_version(&self, expected: Version) -> Result<bool> {
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM skill_state WHERE owner=? AND workspace=? AND generation=? AND state_hash=?")
            .bind(self.store.scope().owner.as_str()).bind(self.store.scope().workspace.as_str())
            .bind(expected.generation()).bind(expected.fingerprint().as_slice())
            .fetch_one(self.store.pool()).await?;
        Ok(n == 1)
    }
    /// Idempotent cancellation request for the exact run and conversation.
    /// This does not claim the process has stopped.
    pub async fn cancel(
        &self,
        scope: &Scope,
        run: &RunId,
        attempt: u64,
        now: u64,
        member: impl Fn(&Scope) -> bool,
    ) -> Result<bool> {
        self.check(scope, &member)?;
        let key = Key::new(scope, run, attempt, [0; 32])?;
        let n = sqlx::query("UPDATE skill_script_attempt SET state=1,changed_ms=max(changed_ms,?) WHERE owner=? AND workspace=? AND project=? AND conversation=? AND run=? AND attempt=? AND state=0")
            .bind(clock(now)?).bind(scope.owner.as_str()).bind(scope.workspace.as_str()).bind(key.project()).bind(key.chat()?)
            .bind(run.as_str()).bind(key.attempt).execute(self.store.pool()).await?.rows_affected();
        Ok(n == 1)
    }
    pub async fn record(
        &self,
        scope: &Scope,
        run: &RunId,
        attempt: u64,
        member: impl Fn(&Scope) -> bool,
    ) -> Result<Option<Record>> {
        self.check(scope, &member)?;
        let key = Key::new(scope, run, attempt, [0; 32])?;
        self.read(&key).await
    }
    async fn read(&self, key: &Key) -> Result<Option<Record>> {
        let row = sqlx::query("SELECT state,started_ms,changed_ms,output_hash,output_bytes,exit_code FROM skill_script_attempt WHERE owner=? AND workspace=? AND project=? AND conversation=? AND run=? AND attempt=?")
            .bind(key.scope.owner.as_str()).bind(key.scope.workspace.as_str()).bind(key.project()).bind(key.chat()?)
            .bind(key.run.as_str()).bind(key.attempt).fetch_optional(self.store.pool()).await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let started: i64 = row.try_get("started_ms")?;
        let changed: i64 = row.try_get("changed_ms")?;
        let hash: Option<Vec<u8>> = row.try_get("output_hash")?;
        let bytes: Option<i64> = row.try_get("output_bytes")?;
        let exit: Option<i64> = row.try_get("exit_code")?;
        Ok(Some(Record {
            run: key.run.clone(),
            attempt: key.attempt as u64,
            state: State::parse(row.try_get("state")?)?,
            started_ms: u64::try_from(started).map_err(|_| JournalError::Integrity)?,
            changed_ms: u64::try_from(changed).map_err(|_| JournalError::Integrity)?,
            output_hash: hash
                .map(|h| h.try_into().map_err(|_| JournalError::Integrity))
                .transpose()?,
            output_bytes: bytes
                .map(|b| usize::try_from(b).map_err(|_| JournalError::Integrity))
                .transpose()?,
            exit_code: exit
                .map(|c| i32::try_from(c).map_err(|_| JournalError::Integrity))
                .transpose()?,
        }))
    }
    async fn finish(
        &self,
        key: &Key,
        now: u64,
        state: State,
        output: Option<&Report>,
    ) -> Result<Record> {
        let hash = output.map(hash_output);
        let bytes = output.map(|o| (o.stdout.len() + o.stderr.len()) as i64);
        let exit = output.and_then(|o| match o.outcome {
            Outcome::Exited(c) => Some(i64::from(c)),
            _ => None,
        });
        let n = sqlx::query("UPDATE skill_script_attempt SET state=?,changed_ms=max(changed_ms,?),output_hash=?,output_bytes=?,exit_code=? WHERE owner=? AND workspace=? AND project=? AND conversation=? AND run=? AND attempt=? AND fingerprint=? AND state IN (0,1)")
            .bind(state as i64).bind(clock(now)?).bind(hash.as_ref().map(|h| h.as_slice())).bind(bytes).bind(exit)
            .bind(key.scope.owner.as_str()).bind(key.scope.workspace.as_str()).bind(key.project()).bind(key.chat()?)
            .bind(key.run.as_str()).bind(key.attempt).bind(key.fingerprint.as_slice())
            .execute(self.store.pool()).await?.rows_affected();
        if n != 1 {
            return Err(JournalError::Conflict);
        }
        self.read(key).await?.ok_or(JournalError::Integrity)
    }
    /// Only call at startup after the host has excluded every prior runner
    /// (exclusive daemon lease). Unknown attempts require reconciliation;
    /// neither process termination nor absence of side effects is inferred.
    pub async fn recover_interrupted(
        &self,
        now: u64,
        member: impl Fn(&Scope) -> bool,
    ) -> Result<u64> {
        if !member(self.store.scope()) {
            return Err(JournalError::Unavailable);
        }
        let n = sqlx::query("UPDATE skill_script_attempt SET state=6,changed_ms=max(changed_ms,?) WHERE owner=? AND workspace=? AND state IN (0,1)")
            .bind(clock(now)?).bind(self.store.scope().owner.as_str()).bind(self.store.scope().workspace.as_str())
            .execute(self.store.pool()).await?.rows_affected();
        Ok(n)
    }
    /// The caller supplies an independently isolated, trusted async executor.
    /// A stop signal is a request to terminate the entire process tree; only
    /// positive cleanup evidence is accepted. No automatic retry or fallback.
    /// 'live' must check current interpreter/sandbox binding, approval expiry
    /// and revocation. 'now' is the trusted host wall clock.
    #[allow(clippy::too_many_arguments)]
    pub async fn execute<F, Fut>(
        &self,
        plan: Plan,
        expected: Version,
        member: impl Fn(&Scope) -> bool,
        current_binding: [u8; 32],
        policy: &Policy,
        approval: Approval,
        now: impl Fn() -> u64,
        live: impl Fn() -> bool,
        executor: F,
    ) -> Result<Completed>
    where
        F: FnOnce(OwnedExecution, watch::Receiver<Option<Stop>>) -> Fut,
        Fut: Future<Output = std::result::Result<Report, Error>>,
    {
        let request = plan.request().clone();
        self.check(&request.scope, &member)?;
        let snapshot = self.store.load(&member).await?;
        if snapshot.version() != expected || !live() {
            return Err(JournalError::Conflict);
        }
        let job =
            plan.authorize_owned(snapshot.library(), current_binding, policy, approval, now())?;
        let key = Key::new(&request.scope, &job.run, job.attempt, request.fingerprint)?;
        self.claim(&key, expected, now()).await?;
        // Never start after a known cancel, membership loss or version drift.
        let running = self
            .read(&key)
            .await?
            .is_some_and(|r| r.state == State::Running);
        if !running
            || !live()
            || self.check(&request.scope, &member).is_err()
            || !self.live_version(expected).await?
        {
            let record = self.finish(&key, now(), State::Cancelled, None).await?;
            return Ok(Completed {
                record,
                output: None,
            });
        }
        let limit = job.limits.output_bytes;
        let deadline = Instant::now() + Duration::from_millis(job.limits.timeout_ms);
        let (sender, receiver) = watch::channel(None);
        let future = executor(job, receiver);
        tokio::pin!(future);
        let mut requested_stop = None;
        let result = loop {
            let stop = tokio::select! {
                biased;
                _ = sleep_until(deadline) => Stop::Timeout,
                report = &mut future => break Some(report),
                _ = sleep(POLL) => {
                    // Bound polling so an unavailable DB cannot indefinitely
                    // block delivery of a cancellation signal.
                    if !live() || self.check(&request.scope, &member).is_err() { Stop::Revoked }
                    else {
                        match timeout(POLL, async {
                            let version = self.live_version(expected).await?;
                            let row = self.read(&key).await?.ok_or(JournalError::Integrity)?;
                            Ok::<_,JournalError>((version,row.state))
                        }).await {
                            Ok(Ok((true,State::Running))) => continue,
                            Ok(Ok((_,State::CancelRequested))) => Stop::User,
                            Ok(Ok(_)) => Stop::Revoked,
                            _ => Stop::StorageUnavailable,
                        }
                    }
                }
            };
            requested_stop = Some(stop);
            sender.send_replace(Some(stop));
            // Never report successful cleanup just because the future timed
            // out. The host must reconcile a possibly still-running process.
            break timeout(STOP_GRACE, &mut future).await.ok();
        };
        let (state, output) = match result {
            Some(Ok(report))
                if report.process_tree_reaped
                    && report
                        .stdout
                        .len()
                        .checked_add(report.stderr.len())
                        .is_some_and(|n| n <= limit) =>
            {
                // A successful exit after a stop request does not prove that
                // cancellation won the race; preserve ambiguity instead.
                let state = match (requested_stop, report.outcome) {
                    (Some(_), Outcome::Exited(_)) => State::Reconciliation,
                    (_, Outcome::Exited(0)) => State::Succeeded,
                    (_, Outcome::Cancelled) => State::Cancelled,
                    (_, Outcome::TimedOut) => State::TimedOut,
                    _ => State::Failed,
                };
                if state == State::Reconciliation {
                    (state, None)
                } else {
                    (state, Some(report))
                }
            }
            _ => (State::Reconciliation, None),
        };
        let record = self.finish(&key, now(), state, output.as_ref()).await?;
        Ok(Completed { record, output })
    }
}
