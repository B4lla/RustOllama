//! Synchronous one-step worker for a dedicated OS thread, not UI/daemon.
//! Caller owns consent, time, metadata, cancellation and repeated dispatch.
//! Blocking reqwest runs outside the current-thread async SQLite executor.
use super::{DownloadJob, Error, JobOutcome, JobState, Limits, Result, Scope, SharedCas};
use crate::{
    acquisition::{self, Decision, Review},
    remote::http::{Egress, with_download_response},
};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkerEffect {
    Received,
    RetryScheduled,
    Paused,
    Blocked,
    Ready,
    Interrupted,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerReport {
    pub job: DownloadJob,
    pub effect: WorkerEffect,
}
/// One claim and at most one HTTP response. No sleep, detached tasks or
/// automatic publication. A hard crash leaves Running for reconciliation.
/// Call only from a dedicated thread not entered in any Tokio runtime.
pub fn run_step(
    root: &Path,
    scope: &Scope,
    expected: &DownloadJob,
    metadata: &[u8],
    license: &str,
    review: Review,
    policy: &Egress,
    limits: Limits,
    claim_ms: u64,
    mut now: impl FnMut() -> u64,
    jitter_ms: u64,
    mut progress: impl FnMut(u64) -> bool,
) -> Result<WorkerReport> {
    if tokio::runtime::Handle::try_current().is_ok() {
        return Err(Error::State);
    }
    if jitter_ms > 1000 {
        return Err(Error::Limit);
    }
    policy.validate()?;
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let mut cas = rt.block_on(SharedCas::open(root))?;
    let o = rt.block_on(cas.remote_transfer(scope, &expected.transfer_id))?;
    // Verify the license and exact plan before claiming or connecting.
    let p = crate::remote::download_plan(
        &o.transfer.plan.selection.query,
        metadata,
        &o.transfer.plan.selection.artifact.name,
        &o.transfer.plan.spec.etag,
        review,
        license,
        true,
    )?;
    if p != o.transfer.plan {
        return Err(Error::Stale);
    }
    if !progress(o.partial_bytes) {
        return Err(Error::Cancelled);
    }
    let claim =
        rt.block_on(cas.claim_download(scope, expected, metadata, review, claim_ms, limits))?;
    let observed = with_download_response(
        &p,
        metadata,
        license,
        review,
        policy,
        &claim.request,
        |response, body| match acquisition::decide(&p.spec, claim.request.offset, response)? {
            Decision::Receive { .. } => {
                let progress = rt.block_on(cas.receive_remote_transfer(
                    scope,
                    &expected.transfer_id,
                    metadata,
                    review,
                    limits,
                    &claim.request,
                    response,
                    body,
                    &mut progress,
                ))?;
                Ok(JobOutcome::Received(progress))
            }
            Decision::RetryTransient => Ok(JobOutcome::Transient),
            Decision::RestartRequired => Ok(JobOutcome::RestartRequired),
            Decision::Reject | Decision::VerifyComplete => Ok(JobOutcome::Rejected),
        },
    );
    // Preserve safe diagnostics by type only. No raw reqwest URL or secret.
    // Unknown transport/I/O failure pauses, not automatic retry.
    let outcome = match observed {
        Ok(v) => v,
        Err(Error::Cancelled) => JobOutcome::Interrupted,
        Err(_) => JobOutcome::Interrupted,
    };
    let job = rt.block_on(cas.finish_download(scope, &claim, outcome, now(), jitter_ms))?;
    let effect = match job.state {
        JobState::Ready => WorkerEffect::Ready,
        JobState::Retry => WorkerEffect::RetryScheduled,
        JobState::Blocked => WorkerEffect::Blocked,
        JobState::Paused if outcome == JobOutcome::Interrupted => WorkerEffect::Interrupted,
        JobState::Paused => WorkerEffect::Paused,
        _ => WorkerEffect::Received,
    };
    rt.block_on(cas.close())?;
    Ok(WorkerReport { job, effect })
}
