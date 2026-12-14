//! Trusted daemon adapter for an admitted gateway task, not a provider tool.
use super::{
    Error as WorkerError, Files, Generation, Progress, ProgressReceiver, Running, prepare, release,
    report, review_progress, spawn,
};
use crate::{
    agent_catalog,
    delegation_worker::{elapsed_ms, reap},
};
use ai_agent_core::delegation::{
    Completion, State,
    orchestration::{
        Digest, Dispatch,
        gateway::{self as g, ExportReview, Gateway, Handle, Live, Session},
        history::CapturedTask,
    },
};
use ai_domain::EvidenceId;
use ai_ipc::delegation::Correlation;
use ai_tool_broker::Scope;
use sha2::{Digest as _, Sha256};
use std::{
    future::Future,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    io::AsyncWrite,
    sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot},
    time::{sleep_until, timeout_at},
};

mod cancellation;

pub use cancellation::{CancelControl, CancelStatus};

const MAX_ACTIVE_VIEWS: usize = 2;
const VIEW_QUEUE: usize = 4;

#[derive(Debug)]
pub enum Error {
    Worker(WorkerError),
    Gateway(g::Error),
    Scope,
    UnconfirmedExit,
    StopCheckpoint {
        error: agent_catalog::Error,
        pending: Box<PendingStop>,
    },
}

impl From<WorkerError> for Error {
    fn from(error: WorkerError) -> Self {
        Self::Worker(error)
    }
}
impl From<g::Error> for Error {
    fn from(error: g::Error) -> Self {
        Self::Gateway(error)
    }
}

#[must_use]
pub struct GatewayRun {
    running: Running,
    handle: Handle,
    session: Session,
    catalog: PathBuf,
    correlation: Correlation,
    views: Option<ViewRequests>,
    cancellation: Option<cancellation::Inbox>,
}

/// A private host inbox for this worker only. Not a client transport;
/// neither the correlation key nor pipe input can submit a request.
#[derive(Clone)]
pub struct LiveViews {
    send: mpsc::Sender<ViewRequest>,
    deadline: Instant,
}

#[derive(Debug)]
pub enum ViewError {
    Closed,
    Busy,
    Denied,
}

struct ViewRequest {
    session: Session,
    handle: Handle,
    reply: oneshot::Sender<Result<LiveView, ViewError>>,
}

struct ViewRequests {
    queue: mpsc::Receiver<ViewRequest>,
    slots: Arc<Semaphore>,
}

/// A single write-only relay. Holding or dropping a view has no effect on
/// inference, approval or cancellation.
#[must_use]
pub struct LiveView {
    relay: super::CorrelatedProgress,
    _slot: OwnedSemaphorePermit,
}

impl LiveView {
    /// The trusted host supplies the client-close signal (for example
    /// waiting on its native process). An idle pipe alone cannot detect
    /// a closed reader until a write, and would hold the slot needlessly.
    pub async fn relay_to_native(
        self,
        pipe: impl AsyncWrite + Unpin,
        disconnected: impl Future<Output = ()>,
    ) -> std::io::Result<()> {
        tokio::select! {
            biased;
            _ = disconnected => Err(std::io::ErrorKind::ConnectionAborted.into()),
            result = self.relay.relay_to_native(pipe) => result,
        }
    }
}

impl LiveViews {
    pub async fn attach(&self, session: &Session, handle: &Handle) -> Result<LiveView, ViewError> {
        if Instant::now() >= self.deadline {
            return Err(ViewError::Closed);
        }
        let (reply, result) = oneshot::channel();
        self.send
            .try_send(ViewRequest {
                session: session.clone(),
                handle: handle.clone(),
                reply,
            })
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => ViewError::Busy,
                mpsc::error::TrySendError::Closed(_) => ViewError::Closed,
            })?;
        timeout_at(self.deadline.into(), result)
            .await
            .map_err(|_| ViewError::Closed)?
            .map_err(|_| ViewError::Closed)?
    }
}

async fn next_view(views: &mut Option<ViewRequests>) -> ViewRequest {
    if let Some(inbox) = views {
        if let Some(request) = inbox.queue.recv().await {
            return request;
        }
    }
    // A disconnected host must not turn a closed inbox into a busy loop.
    std::future::pending().await
}

pub enum Outcome {
    AwaitingReview(Box<PendingOutput>),
    Cancelled,
    TimedOut,
    Failed,
    AuthorizationLost,
}

fn elapsed(started: Instant) -> Result<u64, Error> {
    Ok(elapsed_ms(started).map_err(WorkerError::Host)?)
}

/// Start never upgrades model-proposed context. The caller supplies the
/// already-authorized frozen bytes; the exact scope/snapshot is checked again.
#[expect(
    clippy::too_many_arguments,
    reason = "The exact live approval, task, route and payload belong at the host boundary."
)]
pub fn start(
    gateway: &mut Gateway,
    live: &Live,
    handle: &Handle,
    dispatch: &Dispatch,
    catalog: &Path,
    files: &Files,
    parent_start: Instant,
    prompt: String,
) -> Result<GatewayRun, Error> {
    let catalog = std::path::absolute(catalog).map_err(|error| journal(error.into()))?;
    if dispatch.candidate.configuration != super::configuration() {
        return Err(WorkerError::Identity.into());
    }
    let r = &dispatch.reservation;
    if handle.instance != gateway.instance()
        || handle.task != r.task
        || handle.epoch != r.epoch
        || live.session.snapshot != r.snapshot
    {
        return Err(Error::Scope);
    }
    let deadline = prepare(files, dispatch, parent_start, &prompt)?.min(
        parent_start
            .checked_add(Duration::from_millis(
                live.session.expires_ms.min(live.valid_until_ms),
            ))
            .ok_or(Error::Scope)?,
    );
    let now = elapsed(parent_start)?;
    gateway.status(now, live, handle)?;
    let intent = gateway.checkpoint_dispatch(now, live, dispatch)?;
    let budget = intent.intent().token_budget();
    let correlation = Correlation::new(intent.intent().run_key(), intent.intent().task())
        .map_err(|_| WorkerError::Identity)?;
    if budget < 2 || Instant::now() >= deadline {
        return Err(WorkerError::Invalid.into());
    }
    agent_catalog::record_dispatch_intent(&catalog, &r.scope, &intent).map_err(journal)?;
    gateway.checkpoint_dispatch(elapsed(parent_start)?, live, dispatch)?;
    let running = spawn(files, dispatch, parent_start, prompt, deadline, budget)?;
    running.record_launch(&catalog, &intent)?;
    Ok(GatewayRun {
        running,
        handle: handle.clone(),
        session: live.session.clone(),
        catalog,
        correlation,
        views: None,
        cancellation: None,
    })
}

fn journal(error: agent_catalog::Error) -> Error {
    WorkerError::Host(crate::delegation_worker::Error::Journal(error)).into()
}

impl GatewayRun {
    /// Opt in before driving finish; attach calls are serviced by that
    /// supervisor while the same worker is generating. Existing local
    /// observers still work without this inbox.
    pub fn enable_live_views(&mut self) -> Result<LiveViews, ViewError> {
        if self.views.is_some() {
            return Err(ViewError::Busy);
        }
        let (send, queue) = mpsc::channel(VIEW_QUEUE);
        self.views = Some(ViewRequests {
            queue,
            slots: Arc::new(Semaphore::new(MAX_ACTIVE_VIEWS)),
        });
        Ok(LiveViews {
            send,
            deadline: self.running.deadline,
        })
    }

    /// Installs a separate host-only control, not a view or a wire endpoint.
    /// The caller services it concurrently with this worker's `finish`.
    pub fn enable_cancellation(&mut self) -> Result<CancelControl, CancelStatus> {
        if self.cancellation.is_some() {
            return Err(CancelStatus::Busy);
        }
        let deadline = self.running.deadline;
        let reply_by = deadline
            .checked_add(crate::delegation_worker::REAP)
            .ok_or(CancelStatus::TooLate)?;
        let (control, inbox) = cancellation::channel(deadline, reply_by);
        self.cancellation = Some(inbox);
        Ok(control)
    }

    /// An exact, live handle is required at subscription time. The receiver
    /// stays inside the trusted local host and is never offered to providers.
    pub fn subscribe_progress(
        &self,
        gateway: &mut Gateway,
        live: &Live,
        handle: &Handle,
    ) -> Result<ProgressReceiver, Error> {
        if self.handle != *handle
            || self.session != live.session
            || gateway.instance() != self.handle.instance
        {
            return Err(Error::Scope);
        }
        let status = gateway.status(elapsed(self.running.parent_start)?, live, handle)?;
        if status.state != State::Running || status.waiting_for_user {
            return Err(g::Error::Busy.into());
        }
        Ok(self.running.subscribe_progress())
    }

    /// Creates a local, read-only client relay with an exact history selector.
    /// No API accepts the selector as an admission or result export grant.
    pub fn subscribe_correlated(
        &self,
        gateway: &mut Gateway,
        live: &Live,
        handle: &Handle,
    ) -> Result<super::CorrelatedProgress, Error> {
        let progress = self.subscribe_progress(gateway, live, handle)?;
        Ok(super::CorrelatedProgress::new(
            self.correlation.clone(),
            progress,
        ))
    }

    /// The host must signal cancellation if the live grant is revoked before
    /// expiry. This worker cannot refresh the old grant or resume execution.
    pub async fn finish(
        mut self,
        gateway: &mut Gateway,
        live: &Live,
        cancel: impl Future<Output = ()>,
    ) -> Result<Outcome, Error> {
        if gateway.instance() != self.handle.instance {
            // Dropping the handle kills best-effort; do not reconcile against
            // an unrelated gateway. The durable intention remains pending.
            return Err(Error::Scope);
        }
        let running = &mut self.running;
        let now = elapsed(running.parent_start)?;
        let mut outcome = Outcome::AuthorizationLost;
        let mut generated = None;
        let mut stop_reply = None;
        tokio::pin!(cancel);
        if live.session == self.session
            && gateway
                .checkpoint_dispatch(now, live, &running.dispatch)
                .is_ok()
        {
            let deadline = sleep_until(running.deadline.into());
            let generation = super::generate(
                &mut running.child,
                running.prompt.as_bytes(),
                running.budget,
                &running.progress,
            );
            tokio::pin!(deadline, generation);
            loop {
                tokio::select! {
                    biased;
                    _ = &mut cancel => { outcome = Outcome::Cancelled; break; }
                    _ = &mut deadline => { outcome = Outcome::TimedOut; break; }
                    request = cancellation::next(&mut self.cancellation) => {
                        if request.reply.is_closed() {
                            continue;
                        }
                        if request.session != self.session || request.handle != self.handle {
                            let _ = request.reply.send(CancelStatus::Denied);
                            continue;
                        }
                        if Instant::now() >= running.deadline {
                            let _ = request.reply.send(CancelStatus::TooLate);
                            continue;
                        }
                        let now = elapsed(running.parent_start)?;
                        if gateway.checkpoint_dispatch(now, live, &running.dispatch).is_err()
                            || !matches!(gateway.cancel(now, live, &self.handle, true),
                                Ok(Some(dispatch)) if dispatch == running.dispatch)
                        {
                            let _ = request.reply.send(CancelStatus::Denied);
                            continue;
                        }
                        stop_reply = Some(request.reply);
                        outcome = Outcome::Cancelled;
                        break;
                    }
                    result = &mut generation => {
                        match result {
                            Ok(value) => generated = Some(value),
                            Err(_) => outcome = Outcome::Failed,
                        }
                        break;
                    }
                    request = next_view(&mut self.views) => {
                        let Some(inbox) = &self.views else { continue; };
                        if request.reply.is_closed() {
                            continue;
                        }
                        let view = (|| {
                            if request.session != self.session || request.handle != self.handle {
                                return Err(ViewError::Denied);
                            }
                            let now = elapsed(running.parent_start).map_err(|_| ViewError::Denied)?;
                            let status = gateway.status(now, live, &self.handle)
                                .map_err(|_| ViewError::Denied)?;
                            if status.state != State::Running || status.waiting_for_user {
                                return Err(ViewError::Denied);
                            }
                            if Instant::now() >= running.deadline {
                                return Err(ViewError::Closed);
                            }
                            let slot = inbox.slots.clone().try_acquire_owned()
                                .map_err(|_| ViewError::Busy)?;
                            Ok(LiveView {
                                relay: super::CorrelatedProgress::new(
                                    self.correlation.clone(),
                                    running.progress.subscribe(),
                                ),
                                _slot: slot,
                            })
                        })();
                        let _ = request.reply.send(view);
                    }
                }
            }
        }
        // Once generation has ended (including cancel/expiry), do not admit
        // new readers while awaiting a physical exit or a review.
        drop(self.views.take());
        cancellation::close(self.cancellation.take());
        if !reap(&mut running.child).await {
            if let Some(reply) = stop_reply {
                let _ = reply.send(CancelStatus::Unconfirmed);
            }
            gateway.lost(elapsed(running.parent_start)?, &running.dispatch)?;
            return Err(Error::UnconfirmedExit);
        }
        let receipt = release(&running.dispatch)?;
        let now = elapsed(running.parent_start)?;
        if let Some(generation) = generated {
            let cancelled = tokio::select! {
                biased;
                _ = &mut cancel => true,
                _ = std::future::ready(()) => false,
            };
            if cancelled {
                outcome = Outcome::Cancelled;
            } else if Instant::now() >= running.deadline {
                outcome = Outcome::TimedOut;
            } else if gateway
                .checkpoint_dispatch(now, live, &running.dispatch)
                .is_ok()
            {
                let (report, bytes) = report(&running.dispatch, &generation)?;
                let result = report.result.evidence.clone();
                let digest = Sha256::digest(&bytes).into();
                gateway.report(now, live, receipt, report)?;
                running.progress.publish(review_progress(&generation));
                return Ok(Outcome::AwaitingReview(Box::new(PendingOutput {
                    generation,
                    bytes,
                    digest,
                    result,
                    task: self.handle,
                    session: self.session,
                    catalog: self.catalog,
                })));
            }
        }
        let (completion, phase) = match outcome {
            Outcome::Cancelled => (Completion::Cancelled, Progress::Cancelled),
            Outcome::TimedOut => (Completion::Cancelled, Progress::TimedOut),
            Outcome::Failed => (Completion::Failed, Progress::Failed),
            Outcome::AuthorizationLost => (Completion::Cancelled, Progress::AuthorizationLost),
            Outcome::AwaitingReview(_) => return Err(g::Error::State.into()),
        };
        let captured = gateway.settle_reaped_without_result(receipt, completion)?;
        let pending = PendingStop {
            catalog: self.catalog,
            scope: self.session.scope,
            captured,
            phase,
        };
        let saved = pending.checkpoint();
        // This is the observed live outcome, not a promise that the journal
        // was updated. Only the exact receipt can be retried if it was not.
        running.progress.publish(phase);
        if let Some(reply) = stop_reply {
            let status = if saved.is_ok() {
                CancelStatus::Stopped
            } else {
                CancelStatus::StoppedReceiptPending
            };
            let _ = reply.send(status);
        }
        if let Err(error) = saved {
            return Err(Error::StopCheckpoint {
                error,
                pending: Box::new(pending),
            });
        }
        Ok(outcome)
    }
}

/// An exact terminal metadata receipt held only if publication failed.
/// This is intentionally not serializable and cannot launch or stop a worker.
pub struct PendingStop {
    catalog: PathBuf,
    scope: Scope,
    captured: CapturedTask,
    phase: Progress,
}

impl PendingStop {
    pub fn phase(&self) -> Progress {
        self.phase
    }

    /// Retrying writes the same row into its original catalog and does not
    /// call the scheduler, gateway, worker, or user reviewer again.
    pub fn checkpoint(&self) -> Result<(), agent_catalog::Error> {
        agent_catalog::record_terminal_task(&self.catalog, &self.scope, &self.captured)
    }
}

impl std::fmt::Debug for PendingStop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingStop")
            .field("phase", &self.phase)
            .finish_non_exhaustive()
    }
}

/// In-memory, exact artifact for the host's local reviewer. Not a grant and
/// not serializable; rejects cross-session and changed-artifact requests.
pub struct PendingOutput {
    generation: Generation,
    bytes: Vec<u8>,
    digest: Digest,
    result: EvidenceId,
    task: Handle,
    session: Session,
    catalog: PathBuf,
}

impl PendingOutput {
    pub fn for_local_review(&self) -> &Generation {
        &self.generation
    }
    pub fn result_evidence(&self) -> &EvidenceId {
        &self.result
    }
    pub fn artifact_digest(&self) -> Digest {
        self.digest
    }
    pub fn artifact_bytes(&self) -> u64 {
        self.bytes.len() as u64
    }

    /// Store the exact local review on the catalog that admitted this task.
    /// The caller must review first; retrying a failed write neither repeats
    /// the review nor exposes the result. A receipt is not an export grant.
    pub fn checkpoint_reviewed(
        &self,
        gateway: &mut Gateway,
        now: u64,
        live: &Live,
    ) -> Result<(), Error> {
        if self.task.instance != gateway.instance() || self.session != live.session {
            return Err(Error::Scope);
        }
        let status = gateway.status(now, live, &self.task)?;
        if !matches!(status.state, State::Accepted | State::Rejected) || status.waiting_for_user {
            return Err(g::Error::State.into());
        }
        let receipt = gateway.capture_terminal_task(now, live, &self.task)?;
        let [task] = receipt.record().tasks() else {
            return Err(g::Error::State.into());
        };
        if task.result_evidence.as_deref() != Some(self.result.as_str()) {
            return Err(Error::Scope);
        }
        agent_catalog::record_terminal_task(&self.catalog, &self.session.scope, &receipt)
            .map_err(journal)
    }

    /// The caller can return these exact reviewed bytes to the parent only
    /// after a second explicit export authorization. Does not send anywhere.
    pub fn release_to_parent(
        &self,
        gateway: &mut Gateway,
        now: u64,
        live: &Live,
        review: ExportReview,
    ) -> Result<&[u8], Error> {
        if self.task.instance != gateway.instance()
            || self.task != review.task
            || self.session != review.session
            || self.session != live.session
            || self.result != review.result_evidence
            || self.digest != review.artifact
            || review.offset != 0
            || review.bytes != self.artifact_bytes()
        {
            return Err(Error::Scope);
        }
        let status = gateway.status(now, live, &self.task)?;
        if status.state != State::Accepted || status.waiting_for_user {
            return Err(g::Error::State.into());
        }
        gateway.export_range(now, live, review)?;
        Ok(&self.bytes)
    }
}
