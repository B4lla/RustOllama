//! Explicit foreground retirement coordinator for Codex workers.
//! Uses only owned process handles; no PID lookup, account fallback,
//! automatic replay, credential deletion or implicit release of holds.
//! The principal supplies real physical cleanup and effect reconciliation.
use super::{DirectExit, Error, ExitReview, ExitScope, Process};
use crate::lifecycle::{Phase, Pool, State, Stop, Surface, View, WorkerId};
use crate::{
    AccountKey,
    codex::{
        checkpoint::Anchor,
        profile_journal::{AnchorStore, Error as JournalError, Journal, Status},
    },
};
use ai_domain::EvidenceId;

const MAX_REVIEW_MS: u64 = 60_000;

/// Fresh principal review of a confirmed exact account revocation.
/// Central admission must already be disabled before the local mutation.
pub struct RevocationReview {
    pub account: AccountKey,
    pub generation: u64,
    pub anchor: Anchor,
    pub evidence: EvidenceId,
    pub observed_ms: u64,
    pub expires_ms: u64,
    pub confirmed: bool,
    pub central_revocation_verified: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    Process(Error),
    Journal(JournalError),
    MissingHandle,
    DuplicateHandle,
}
impl From<Error> for Failure {
    fn from(e: Error) -> Self {
        Self::Process(e)
    }
}
impl From<JournalError> for Failure {
    fn from(e: JournalError) -> Self {
        Self::Journal(e)
    }
}

/// The caller must not interpret a successful signal as a verified exit.
/// A successful exit still leaves retired uncertain effects and journal holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerReport {
    pub worker: WorkerId,
    pub fence: Result<(), Failure>,
    pub stop: Result<Stop, Failure>,
    pub signal: Result<(), Failure>,
    pub exit: Option<Result<DirectExit, Failure>>,
}
pub struct RevocationReport {
    pub publication: Result<Anchor, JournalError>,
    pub workers: Vec<WorkerReport>,
}

/// A clean retained close is distinct from a stop or account revocation.
/// Publication failure means the process is gone but the durable hold
/// still requires reconciliation. Never treat direct exit as release.
pub struct CloseReport {
    pub direct: DirectExit,
    pub publication: Result<Anchor, JournalError>,
}
pub trait RetainedExitAuthority: Host {
    fn review_retained_exit(
        &mut self,
        retention: &super::reuse::Retention,
        generation: u64,
        direct: DirectExit,
        physical_evidence: &EvidenceId,
        now: u64,
    ) -> Result<crate::codex::profile_journal::ParkExitReview, JournalError>;
}

/// Retirement-only capability. No access to Process, stdio or RPC.
pub struct RetiringProcess {
    process: Option<Process>,
    worker: WorkerId,
}
impl RetiringProcess {
    pub(super) fn new(process: Process) -> Self {
        let worker = process.worker();
        Self {
            process: Some(process),
            worker,
        }
    }
    pub fn worker(&self) -> WorkerId {
        self.worker
    }
    pub fn finished(&self) -> bool {
        self.process.is_none()
    }
    pub async fn stop(
        &mut self,
        pool: &mut Pool,
        mut clock: impl FnMut() -> u64,
        review: impl FnOnce(&ExitScope, DirectExit, u64) -> Result<ExitReview, Error>,
    ) -> Result<DirectExit, Failure> {
        let process = self.process.as_mut().ok_or(Error::State)?;
        let now = clock();
        let stop = match stop_intent(pool, now, self.worker) {
            Ok(stop) => stop,
            Err(error) => {
                let _ = process.emergency_stop(self.worker);
                return Err(error);
            }
        };
        let direct = process.stop_reviewed(pool, stop, clock, review).await?;
        self.process.take();
        Ok(direct)
    }
}
impl Drop for RetiringProcess {
    fn drop(&mut self) {
        if let Some(process) = &mut self.process {
            let _ = process.emergency_stop(self.worker);
        }
    }
}

/// No defaults: the caller must produce independent cleanup evidence and
/// fresh fence evidence. An absent handle never becomes a synthetic exit.
pub trait Host {
    /// Independently confirm the current central revocation of this exact
    /// account/generation even if the local anchor is unavailable. A
    /// caller-supplied flag alone is insufficient to stop another account.
    fn verify_revocation(&mut self, review: &RevocationReview, now: u64) -> Result<(), Error>;
    fn fence_evidence(&mut self, worker: &View, now: u64) -> Result<EvidenceId, Error>;
    fn review_exit(
        &mut self,
        scope: &ExitScope,
        direct: DirectExit,
        now: u64,
    ) -> Result<ExitReview, Error>;
}

fn process_index(processes: &[Process], worker: WorkerId) -> Result<usize, Failure> {
    let mut matched = processes
        .iter()
        .enumerate()
        .filter(|(_, p)| p.worker() == worker);
    let (index, _) = matched.next().ok_or(Failure::MissingHandle)?;
    if matched.next().is_some() {
        return Err(Failure::DuplicateHandle);
    }
    Ok(index)
}
fn stop_intent(pool: &mut Pool, now: u64, worker: WorkerId) -> Result<Stop, Failure> {
    pool.advance(now).map_err(Error::from)?;
    let w = pool.worker(worker).map_err(Error::from)?;
    if w.review.surface != Surface::CodexAppServer {
        return Err(Error::Review.into());
    }
    if let State::Stopping(stop) = &w.state {
        return Ok(*stop);
    }
    pool.stop(now, worker)
        .map_err(Error::from)
        .map_err(Failure::from)
}

async fn drain(
    pool: &mut Pool,
    processes: &mut [Process],
    targets: Vec<(View, Result<(), Failure>)>,
    host: &mut impl Host,
    clock: &mut impl FnMut() -> u64,
) -> Vec<WorkerReport> {
    let mut reports = Vec::with_capacity(targets.len());
    // Issue all stop signals before waiting for a single child.
    for (view, fence) in targets {
        let now = clock();
        let stop = stop_intent(pool, now, view.worker);
        let signal = match stop {
            Ok(stop) => process_index(processes, view.worker).and_then(|i| {
                processes[i]
                    .request_stop(pool, now, stop)
                    .map_err(Failure::from)
            }),
            Err(_) => process_index(processes, view.worker).and_then(|i| {
                processes[i]
                    .emergency_stop(view.worker)
                    .map_err(Failure::from)
            }),
        };
        reports.push(WorkerReport {
            worker: view.worker,
            fence,
            stop,
            signal,
            exit: None,
        });
    }
    for report in &mut reports {
        let (Ok(stop), Ok(())) = (report.stop, report.signal) else {
            continue;
        };
        let result = match process_index(processes, report.worker) {
            Ok(i) => processes[i]
                .stop_reviewed(pool, stop, &mut *clock, |scope, direct, now| {
                    host.review_exit(scope, direct, now)
                })
                .await
                .map_err(Failure::from),
            Err(e) => Err(e),
        };
        report.exit = Some(result);
    }
    reports
}

/// Revocation is a security operation, not a transaction that rolls back
/// when I/O fails. Once exact identity and central revocation are verified,
/// try durable publication, then latch Pool revocation and stop all affected
/// handles even when publication fails. No hold is released here.
pub async fn revoke_and_stop(
    pool: &mut Pool,
    processes: &mut [Process],
    journal: &mut Journal,
    store: &mut impl AnchorStore,
    review: &RevocationReview,
    host: &mut impl Host,
    mut clock: impl FnMut() -> u64,
) -> Result<RevocationReport, Failure> {
    let now = clock();
    pool.advance(now).map_err(Error::from)?;
    if review.account.provider.as_str() != "codex"
        || !review.confirmed
        || !review.central_revocation_verified
        || review.observed_ms > now
        || now >= review.expires_ms
        || review.expires_ms.saturating_sub(review.observed_ms) > MAX_REVIEW_MS
    {
        return Err(JournalError::Review.into());
    }
    host.verify_revocation(review, now)?;
    // An independently verified central revocation remains binding when
    // local storage is unavailable or stale. Never write an unreviewed
    // anchor, but also never leave a known-revoked account running.
    let publication = (|| {
        if journal.require_published(store)? != review.anchor {
            return Err(JournalError::Stale);
        }
        let slot = journal.view(&review.account)?.ok_or(JournalError::State)?;
        if slot.generation != review.generation
            || matches!(
                slot.status,
                Status::Removed | Status::LoggedOut | Status::LoggingOut
            )
        {
            return Err(JournalError::Stale);
        }
        if slot.status == Status::Revoked {
            Ok(review.anchor)
        } else {
            journal.commit_revoke(
                store,
                now,
                &review.account,
                review.generation,
                true,
                &review.evidence,
            )
        }
    })();
    // A failed append/CAS does not make the centrally revoked account safe.
    let pool_result = pool.revoke(now, &review.account).map_err(Error::from);
    let mut targets = Vec::new();
    for view in pool.views().into_iter().filter(|w| {
        w.surface == Surface::CodexAppServer
            && w.thread.binding().selection().account == review.account
    }) {
        let fence = publication
            .as_ref()
            .map(|_| ())
            .map_err(|e| Failure::Journal(*e))
            .and(
                pool_result
                    .as_ref()
                    .map(|_| ())
                    .map_err(|e| Failure::Process(*e)),
            );
        targets.push((view, fence));
    }
    // Even if Pool's revocation index hit a limit, stop the exact handles.
    // The failed fence is visible and the principal must block admission.
    let workers = drain(pool, processes, targets, host, &mut clock).await;
    Ok(RevocationReport {
        publication,
        workers,
    })
}

/// Foreground sweep for expired, disconnected, quarantined and idle-expired
/// Codex workers. Never starts a process, retries a turn or touches Claude.
/// A clean idle timeout retains its durable checkpoint until verified release.
pub async fn sweep(
    pool: &mut Pool,
    processes: &mut [Process],
    journal: &mut Journal,
    store: &mut impl AnchorStore,
    host: &mut impl Host,
    mut clock: impl FnMut() -> u64,
) -> Result<Vec<WorkerReport>, Failure> {
    let now = clock();
    pool.advance(now).map_err(Error::from)?;
    let mut targets = Vec::new();
    for view in pool
        .views()
        .into_iter()
        .filter(|w| w.surface == Surface::CodexAppServer)
    {
        let idle_expired = matches!(&pool.worker(view.worker).map_err(Error::from)?.state,
            State::Idle { until_ms } if now >= *until_ms);
        if view.phase != Phase::Quarantined && view.phase != Phase::Stopping && !idle_expired {
            continue;
        }
        let fence = if view.phase == Phase::Quarantined {
            host.fence_evidence(&view, now)
                .map_err(Failure::from)
                .and_then(|e| {
                    journal
                        .commit_worker_fence(store, now, &view, &e)
                        .map(|_| ())
                        .map_err(Failure::from)
                })
        } else {
            Ok(())
        };
        targets.push((view, fence));
    }
    Ok(drain(pool, processes, targets, host, &mut clock).await)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    struct Store {
        head: Anchor,
        unavailable: bool,
    }
    impl AnchorStore for Store {
        fn current(&mut self) -> Result<Anchor, JournalError> {
            if self.unavailable {
                Err(JournalError::Io)
            } else {
                Ok(self.head)
            }
        }
        fn compare_and_swap(&mut self, _: Anchor, _: Anchor) -> Result<(), JournalError> {
            Err(JournalError::Uncertain)
        }
    }
    struct Principal {
        allowed: bool,
        calls: usize,
    }
    impl Host for Principal {
        fn verify_revocation(&mut self, _: &RevocationReview, _: u64) -> Result<(), Error> {
            self.calls += 1;
            if self.allowed {
                Ok(())
            } else {
                Err(Error::Review)
            }
        }
        fn fence_evidence(&mut self, _: &View, _: u64) -> Result<EvidenceId, Error> {
            Err(Error::Review)
        }
        fn review_exit(
            &mut self,
            _: &ExitScope,
            _: DirectExit,
            _: u64,
        ) -> Result<ExitReview, Error> {
            panic!("missing handle cannot produce a receipt")
        }
    }
    #[tokio::test]
    async fn central_revocation_is_not_suppressed_by_unavailable_anchor() {
        let (mut pool, start, account, _) = super::super::tests::fixture();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap().join("journal");
        let mut journal = Journal::create(&path, [9; 32]).unwrap();
        let head = journal.anchor().unwrap();
        let mut store = Store {
            head,
            unavailable: true,
        };
        let review = RevocationReview {
            account: account.key,
            generation: 1,
            anchor: head,
            evidence: EvidenceId::parse("central").unwrap(),
            observed_ms: 2,
            expires_ms: 10,
            confirmed: true,
            central_revocation_verified: true,
        };
        let mut principal = Principal {
            allowed: false,
            calls: 0,
        };
        assert!(matches!(
            revoke_and_stop(
                &mut pool,
                &mut [],
                &mut journal,
                &mut store,
                &review,
                &mut principal,
                || 2
            )
            .await,
            Err(Failure::Process(Error::Review))
        ));
        assert_eq!(pool.views()[0].phase, Phase::Starting);
        principal.allowed = true;
        let result = revoke_and_stop(
            &mut pool,
            &mut [],
            &mut journal,
            &mut store,
            &review,
            &mut principal,
            || 3,
        )
        .await
        .unwrap();
        assert_eq!(result.publication, Err(JournalError::Io));
        assert_eq!(result.workers.len(), 1);
        assert_eq!(result.workers[0].worker, start.worker);
        assert_eq!(result.workers[0].signal, Err(Failure::MissingHandle));
        assert!(result.workers[0].exit.is_none());
        assert_eq!(pool.views()[0].phase, Phase::Stopping);
        assert_eq!(principal.calls, 2);
    }
    #[test]
    fn missing_process_handle_is_never_an_exit_receipt() {
        let worker = WorkerId {
            epoch: [1; 32],
            id: 1,
        };
        assert_eq!(process_index(&[], worker), Err(Failure::MissingHandle));
    }
}
