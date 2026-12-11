//! Trusted daemon adapter for an admitted gateway task, not a provider tool.
use super::{Error as WorkerError, Files, Generation, Running, prepare, release, report, spawn};
use crate::{
    agent_catalog,
    delegation_worker::{elapsed_ms, reap},
};
use ai_agent_core::delegation::{
    Completion, State,
    orchestration::{
        Digest, Dispatch,
        gateway::{self as g, ExportReview, Gateway, Handle, Live, Session},
    },
};
use ai_domain::EvidenceId;
use sha2::{Digest as _, Sha256};
use std::{
    future::Future,
    path::Path,
    time::{Duration, Instant},
};
use tokio::time::sleep_until;

#[derive(Debug)]
pub enum Error {
    Worker(WorkerError),
    Gateway(g::Error),
    Scope,
    UnconfirmedExit,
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
    if budget < 2 || Instant::now() >= deadline {
        return Err(WorkerError::Invalid.into());
    }
    agent_catalog::record_dispatch_intent(catalog, &r.scope, &intent)
        .map_err(crate::delegation_worker::Error::Journal)
        .map_err(WorkerError::Host)?;
    gateway.checkpoint_dispatch(elapsed(parent_start)?, live, dispatch)?;
    let running = spawn(files, dispatch, parent_start, prompt, deadline, budget)?;
    running.record_launch(catalog, &intent)?;
    Ok(GatewayRun {
        running,
        handle: handle.clone(),
        session: live.session.clone(),
    })
}

impl GatewayRun {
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
        tokio::pin!(cancel);
        if live.session == self.session
            && gateway
                .checkpoint_dispatch(now, live, &running.dispatch)
                .is_ok()
        {
            tokio::select! {
                biased;
                _ = &mut cancel => outcome = Outcome::Cancelled,
                _ = sleep_until(running.deadline.into()) => outcome = Outcome::TimedOut,
                result = super::generate(&mut running.child, running.prompt.as_bytes(), running.budget) =>
                    match result {
                        Ok(g) => generated = Some(g),
                        Err(_) => outcome = Outcome::Failed,
                    }
            }
        }
        if !reap(&mut running.child).await {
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
                return Ok(Outcome::AwaitingReview(Box::new(PendingOutput {
                    generation,
                    bytes,
                    digest,
                    result,
                    task: self.handle,
                    session: self.session,
                })));
            }
        }
        if matches!(outcome, Outcome::Failed) {
            gateway.confirm_stop(receipt, Completion::Failed)?;
        } else {
            gateway.abandon_reaped(receipt)?;
        }
        Ok(outcome)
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
