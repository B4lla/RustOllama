//! Trusted daemon-side bridge between the existing prepared Runner and
//! the F01/F21 attempt. No transport, model/process spawn, or peer authentication.
//! A logical admission precedes physical effects; uncertainty retains holds.
use ai_agent_core::tools::ToolKind;
use ai_domain::{RunId, RunState, SessionId};
use ai_node_agent::{control::Coordinator, remote_runner::{Backend, Cleanup, Job, Live, Mirror, Phase,
    Ready, Release, ResultRecord, Runner, Start}};
use ai_persistence::{AgentStop, CasPhysicalLimits, DelegatedResultDraft, DelegationAttemptKey, DelegationFence, Instance, RemoteAgentBinding,
    SnapshotDraft, StoreError, TransferDraft};
use sha2::{Digest, Sha256};

mod custody;
mod physical;
pub use custody::{CustodySlot, RecoveryObservation};
pub use physical::{CleanupReview, DispatchRef, DispatchReview, LocalTreeCustody, ProcessObservation};

/// Only produced by the bound host's finish path, after the original
/// runner has consumed its custody and independently reviewed cleanup.
#[must_use]
pub struct Finished {
    report: ResultRecord,
    checkpoint: [u8; 32],
}
impl Finished {
    pub fn report(&self) -> &ResultRecord { &self.report }
}

#[derive(Debug)]
pub enum Error {
    Binding,
    Store(StoreError),
    Runner(ai_node_agent::remote_runner::Error),
    Custody(crate::agent_catalog::Error),
    /// The caller must reconcile the original runner and durable attempt.
    Uncertain,
}
impl From<StoreError> for Error {
    fn from(e: StoreError) -> Self { Self::Store(e) }
}
impl From<ai_node_agent::remote_runner::Error> for Error {
    fn from(e: ai_node_agent::remote_runner::Error) -> Self { Self::Runner(e) }
}

impl From<crate::agent_catalog::Error> for Error {
    fn from(e: crate::agent_catalog::Error) -> Self { Self::Custody(e) }
}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self { Self::Custody(crate::agent_catalog::Error::Io(e)) }
}

/// The trusted host supplies the exact reviewed job and mapping evidence
/// from its independent authenticated transport and manifest verification.
/// Neither this evidence nor the digest below authenticates a peer.
pub struct Reviewed<'a> {
    pub job: &'a Job,
    pub authenticated_spki: [u8; 32],
    pub mapping_evidence: [u8; 32],
}
async fn check_scope(db: &Instance, uid: u32, session: &SessionId, job: &Job) -> Result<(), Error> {
    let scope = db.browser_session_scope(uid, session).await?.ok_or(Error::Binding)?;
    if job.scope.owner != scope.owner || job.scope.workspace != scope.workspace
        || job.scope.project.as_ref() != Some(&scope.project)
        || job.scope.conversation.as_ref() != Some(&scope.conversation) {
        return Err(Error::Binding);
    }
    Ok(())
}
fn field(h: &mut Sha256, value: &str) {
    h.update((value.len() as u64).to_be_bytes());
    h.update(value.as_bytes());
}
fn protocol_binding(start: &Start, review: &Reviewed<'_>) -> Result<[u8; 32], Error> {
    let j = &start.job;
    let l = &start.lease;
    if &start.job != review.job || review.mapping_evidence == [0; 32]
        || review.authenticated_spki == [0; 32] {
        return Err(Error::Binding);
    }
    let mut h = Sha256::new();
    h.update(b"rustollama/f19b/daemon-start/v1\0");
    for id in [j.scope.owner.as_str(), j.scope.workspace.as_str(),
        j.scope.project.as_ref().ok_or(Error::Binding)?.as_str(),
        j.scope.conversation.as_ref().ok_or(Error::Binding)?.as_str(),
        j.parent.as_str(), j.run.as_str(), j.job.as_str(), l.job.as_str()] {
        field(&mut h, id);
    }
    for hash in [review.authenticated_spki, review.mapping_evidence, j.session.peer,
        j.sync_scope.workspace, j.sync_scope.project, j.sync_scope.policy, j.sync_scope.epoch,
        j.snapshot, j.task, j.model.weights, j.model.runtime, j.model.configuration,
        j.policy_revision, j.reservation, l.node.id, l.node.epoch, l.revision,
        l.scope.workspace, l.scope.project, l.scope.policy, l.scope.epoch] {
        h.update(hash);
    }
    h.update([match j.model.backend {
        Backend::Cpu => 1, Backend::Cuda => 2, Backend::Vulkan => 3,
        Backend::Sycl => 4, Backend::OpenVino => 5,
    }]);
    match j.model.device {
        Some(device) => { h.update([1]); h.update(device); }
        None => h.update([0]),
    }
    for number in [j.session.epoch, u64::from(j.budget.steps), u64::from(j.budget.calls),
        j.budget.tokens, u64::from(j.budget.repeats), j.budget.context, j.deadline_ms,
        start.generation, start.admitted_at_ms, l.incarnation, l.sequence, l.fence,
        l.deadline_ms, l.logical_bytes] {
        h.update(number.to_be_bytes());
    }
    h.update((j.tools.len() as u64).to_be_bytes());
    for kind in &j.tools {
        h.update([match kind {
            ToolKind::Read => 1, ToolKind::Search => 2,
            _ => return Err(Error::Binding),
        }]);
    }
    Ok(h.finalize().into())
}

#[must_use]
pub struct BoundAttempt {
    uid: u32,
    session: SessionId,
    parent: RunId,
    key: DelegationAttemptKey,
    fence: DelegationFence,
    binding: RemoteAgentBinding,
    start: Start,
    custody: CustodySlot,
    checkpoint: custody::Record,
}
impl BoundAttempt {
    /// Called only after logical Runner::start_prepared, before dispatch.
    /// A legacy start without custody cannot enter this path. The host
    /// must keep the original runner, coordinate the scratch directory and
    /// independently establish physical isolation and authorization.
    pub async fn admit(
        db: &mut Instance, runner: &mut Runner, uid: u32, session: &SessionId,
        parent: &RunId, key: &DelegationAttemptKey, fence: &DelegationFence,
        start: &Start, snapshot: SnapshotDraft, transfer: TransferDraft,
        review: Reviewed<'_>, custody: CustodySlot, f01_clock: impl Fn() -> u64,
    ) -> Result<Self, Error> {
        let result = async {
            let status = runner.status().ok_or(Error::Binding)?;
            if status.start != *start || status.phase != Phase::Starting {
                return Err(Error::Binding);
            }
            let path = runner.active_snapshot_path(start)?;
            let j = &start.job;
            // Host-reviewed mapping still has to agree with the canonical
            // session, parent, attempt, policy, task and model selection.
            check_scope(db, uid, session, j).await?;
            if &j.parent != parent || j.job != key.attempt || j.task != fence.spec_hash
                || j.policy_revision != fence.policy_hash || j.model.weights != key.placement.model_hash
            {
                return Err(Error::Binding);
            }
            // Create the recoverable path reference before the F01 intent.
            // If either write is uncertain, keep both holds and the marker.
            let checkpoint = custody.prepare(db, uid, session, parent, key, &snapshot,
                review.authenticated_spki, protocol_binding(start, &review)?, j.reservation, path)?;
            let locator = checkpoint.locator()?;
            let binding = RemoteAgentBinding {
                snapshot, transfer, authenticated_spki: review.authenticated_spki,
                protocol_binding: locator.protocol_binding,
            };
            db.record_remote_agent_started(uid, session, parent, key, fence, &binding, f01_clock()).await?;
            // No replay or launch on uncertain commit/readback.
            check_scope(db, uid, session, j).await?;
            db.running_remote_agent_lease(uid, session, parent, key, fence, &binding, f01_clock()).await?;
            custody.require_present(db, uid, &checkpoint)?;
            Ok(Self {
                uid, session: session.clone(), parent: parent.clone(), key: key.clone(),
                fence: fence.clone(), binding, start: start.clone(), custody, checkpoint,
            })
        }.await;
        if result.is_err() && runner.status().is_some_and(|s| s.start == *start) {
            runner.lost(start).map_err(|_| Error::Uncertain)?;
        }
        result
    }

    /// Revalidate the canonical observation before each host effect. This
    /// does not refresh Live or certify physical authority. F01 and runner
    /// monotonic clocks remain separate. Failure requests reconciliation.
    pub async fn check_before_effect(
        &self, db: &Instance, runner: &mut Runner, f01_clock: impl FnOnce() -> u64,
    ) -> Result<(u64, u64), Error> {
        if self.checkpoint.check_running().is_err()
            || runner.status().is_none_or(|status| status.start != self.start || status.phase != Phase::Running) {
            return Err(Error::Binding);
        }
        self.check_lease(db, runner, f01_clock).await
    }

    async fn check_lease(
        &self, db: &Instance, runner: &mut Runner, f01_clock: impl FnOnce() -> u64,
    ) -> Result<(u64, u64), Error> {
        let status = runner.status().ok_or(Error::Binding)?;
        if status.start != self.start || !matches!(status.phase, Phase::Starting | Phase::Running) {
            return Err(Error::Binding);
        }
        let result = async {
            self.custody.require_present(db, self.uid, &self.checkpoint)?;
            check_scope(db, self.uid, &self.session, &self.start.job).await?;
            Ok::<_, Error>(db.running_remote_agent_lease(self.uid, &self.session, &self.parent,
                &self.key, &self.fence, &self.binding, f01_clock()).await?)
        }.await;
        if result.is_err() {
            runner.lost(&self.start).map_err(|_| Error::Uncertain)?;
        }
        Ok(result?)
    }

    /// Record a one-shot launch intent before the driver can dispatch.
    /// The caller must fence the physical supervisor and reservation first;
    /// no repeat launch is authorized after this durable write, even on error.
    pub async fn begin_dispatch(
        &mut self, db: &Instance, runner: &mut Runner, review: DispatchReview,
        f01_clock: impl Fn() -> u64,
    ) -> Result<DispatchRef, Error> {
        let result = async {
            if runner.status().is_none_or(|s| s.start != self.start || s.phase != Phase::Starting) {
                return Err(Error::Binding);
            }
            self.check_lease(db, runner, &f01_clock).await?;
            let dispatch = review.bind(self.binding.protocol_binding, self.start.job.reservation)?;
            self.checkpoint = self.custody.record_dispatch(db, self.uid, &self.checkpoint, dispatch)?;
            // Revalidate after the durable write; an expired/revoked lease
            // leaves the marker for reconciliation but returns no permit.
            self.check_lease(db, runner, &f01_clock).await?;
            Ok(dispatch)
        }.await;
        if result.is_err() && runner.status().is_some_and(|s| s.start == self.start) {
            runner.lost(&self.start).map_err(|_| Error::Uncertain)?;
        }
        result
    }

    /// Persist the concrete process identity before readiness or any model
    /// effects. A bad effective backend or stale lease cannot erase it.
    pub async fn record_ready(
        &mut self, db: &Instance, runner: &mut Runner, coordinator: &mut Coordinator,
        mirror: &mut Mirror, dispatch: DispatchRef, ready: Ready, live: &Live,
        runner_now: u64, f01_clock: impl FnOnce() -> u64,
    ) -> Result<(), Error> {
        let result = async {
            if ready.start != self.start || !ready.process_and_isolation_verified
                || ready.evidence == [0; 32] || ready.process == [0; 32] {
                return Err(Error::Binding);
            }
            self.checkpoint = self.custody.record_process(db, self.uid, &self.checkpoint,
                dispatch, ProcessObservation::Observed(ready.process), true)?;
            runner.observe_process(&self.start, ready.process)?;
            self.check_lease(db, runner, f01_clock).await?;
            runner.ready(runner_now, coordinator, mirror, ready, live)?;
            Ok(())
        }.await;
        if result.is_err() && runner.status().is_some_and(|s| s.start == self.start) {
            runner.lost(&self.start).map_err(|_| Error::Uncertain)?;
        }
        result
    }

    /// Join the physical review and the original runner finish. The mirror
    /// release must still be verified by the runner. The review is trusted
    /// host input; independent OS/authenticated verification is external.
    pub fn finish(
        &mut self, db: &Instance, runner: &mut Runner, coordinator: &mut Coordinator,
        mirror: &mut Mirror, review: CleanupReview, pin_release: Release, runner_now: u64,
    ) -> Result<Finished, Error> {
        let result = (|| {
            if runner.status().is_none_or(|s| s.start != self.start) {
                return Err(Error::Binding);
            }
            let evidence = self.checkpoint.review_cleanup(&review)?;
            self.checkpoint = self.custody.record_process(db, self.uid, &self.checkpoint,
                review.dispatch, review.process, false)?;
            let process = match review.process {
                ProcessObservation::Observed(id) => {
                    runner.observe_process(&self.start, id)?;
                    Some(id)
                }
                ProcessObservation::NeverLaunched => None,
            };
            let report = runner.finish(runner_now, coordinator, mirror, Cleanup {
                start: self.start.clone(), process, evidence, pin_release,
                tree_absent: true, reservation_released: true, effects_resolved: true,
            })?;
            Ok(Finished { report, checkpoint: self.binding.protocol_binding })
        })();
        if result.is_err() && runner.status().is_some_and(|s| s.start == self.start) {
            runner.lost(&self.start).map_err(|_| Error::Uncertain)?;
        }
        result
    }

    /// Persist the cancellation intent before asking the physical runner
    /// to stop. A failed write is not a reason to keep a worker running.
    pub async fn request_cancel(&self, db: &mut Instance, now: u64) -> Result<(), Error> {
        Ok(db.request_agent_cancel(self.uid, &self.session, &self.parent, &self.key, now).await?)
    }

    /// Consume the original runner's finish receipt only after independently
    /// verified cleanup. The runner must have released its local mirror pin
    /// and physical reservation, not the F01 logical holds. An uncertain
    /// SQL commit is reconciled, never automatically retried as a new job.
    pub async fn persist_finished(
        &self, db: &mut Instance, runner: &Runner, finished: &Finished,
        artifact_id: &str, now: u64, limits: CasPhysicalLimits,
    ) -> Result<Option<[u8; 32]>, Error> {
        let report = finished.report();
        if finished.checkpoint != self.binding.protocol_binding || report.start != self.start || runner.status().is_some()
            || report.cleanup_evidence == [0; 32] {
            return Err(Error::Binding);
        }
        self.custody.require_absent(db, self.uid, &self.checkpoint)?;
        match report.final_state {
            RunState::Completed => {
                check_scope(db, self.uid, &self.session, &self.start.job).await?;
                let text = report.text.as_deref().ok_or(Error::Binding)?;
                let review = report.completion.as_ref().ok_or(Error::Binding)?;
                let hash: [u8; 32] = Sha256::digest(text.as_bytes()).into();
                if !report.usage_known || report.result_sha256 != Some(hash)
                    || review.start != self.start || review.result_sha256 != hash
                    || review.confirmed_tokens != report.confirmed_tokens {
                    return Err(Error::Binding);
                }
                let d = DelegatedResultDraft {
                    artifact_id: artifact_id.into(), tokens: report.confirmed_tokens,
                    release_evidence: report.cleanup_evidence,
                };
                let result = db.record_remote_agent_result(self.uid, &self.session, &self.parent,
                    &self.key, &self.fence, &self.binding, &d, text, now, limits).await?;
                self.custody.clear_bound(db, self.uid, &self.checkpoint, report.cleanup_evidence,
                    Some(result), None, now).await?;
                Ok(Some(result))
            }
            RunState::Failed | RunState::Cancelled | RunState::Interrupted => {
                if report.text.is_some() || report.result_sha256.is_some() || report.completion.is_some() {
                    return Err(Error::Binding);
                }
                // Cancelled requires the pre-existing F21 cancellation
                // request (or unknown state); lost/failed never imply success.
                let stop = if report.final_state == RunState::Cancelled { AgentStop::Cancelled }
                    else { AgentStop::Failed };
                db.reconcile_remote_agent_stop(self.uid, &self.session, &self.parent, &self.key,
                    &self.binding, stop, report.cleanup_evidence, now).await?;
                self.custody.clear_bound(db, self.uid, &self.checkpoint, report.cleanup_evidence,
                    None, Some(stop), now).await?;
                Ok(None)
            }
            _ => Err(Error::Binding),
        }
    }

    /// Exact metadata for the host's supervised cleanup or result path.
    /// Merely holding this reference is not proof of process cessation.
    pub fn binding(&self) -> &RemoteAgentBinding { &self.binding }
    pub fn start(&self) -> &Start { &self.start }
}
