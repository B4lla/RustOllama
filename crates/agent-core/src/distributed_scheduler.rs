//! Opt-in scheduler adapter for a reviewed distributed attempt.
//! Scheduler wall-clock milliseconds and F19 monotonic time are distinct.
//! Host owns authenticated scope, model pin, both clocks and physical effects.
use crate::scheduler::{self, Authorization, Lease, Outcome, Scheduler, Target};
use ai_node_agent::control::Coordinator;
use ai_runtime_llamacpp::{
    distributed::{Digest, LinkReceipt},
    rpc_admission::{Peer, ReservationReceipt, ReviewedPlan},
    rpc_journal::{DispatchUnconfirmed, DriveReport, Event},
    rpc_node_control::{self, ManagedRun, RemoteReceipt},
    rpc_store::{self, PendingRun, RunStore, ScheduleBinding, ScheduledOutcome},
    rpc_supervisor::{Absence, End, Intent, NodeState, Phase, Policy, RunId, View},
};
use ai_tool_broker::Scope;
use sha2::{Digest as _, Sha256};

#[derive(Debug)]
pub enum Error {
    Binding,
    Scheduler(scheduler::Error),
    Store(rpc_store::Error),
    Run(rpc_node_control::Error),
}

impl From<scheduler::Error> for Error {
    fn from(error: scheduler::Error) -> Self {
        Self::Scheduler(error)
    }
}
impl From<rpc_store::Error> for Error {
    fn from(error: rpc_store::Error) -> Self {
        Self::Store(error)
    }
}
impl From<rpc_node_control::Error> for Error {
    fn from(error: rpc_node_control::Error) -> Self {
        Self::Run(error)
    }
}

/// Versioned, length-prefixed identity of the complete authenticated scope.
pub fn scope_digest(scope: &Scope) -> Digest {
    let mut hash = Sha256::new();
    hash.update(b"f20-schedule-scope-v1\\0");
    for value in [
        Some(scope.owner.as_str()),
        Some(scope.workspace.as_str()),
        scope.project.as_ref().map(|id| id.as_str()),
        scope.conversation.as_ref().map(|id| id.as_str()),
    ] {
        match value {
            Some(value) => {
                hash.update([1]);
                hash.update((value.len() as u64).to_be_bytes());
                hash.update(value.as_bytes());
            }
            None => hash.update([0]),
        }
    }
    hash.finalize().into()
}

/// Trusted host resolves the authorized model name to an exact content pin.
/// The model digest must match the reviewed workload, never a model proposal.
pub struct Claim<'a> {
    pub job: &'a str,
    pub due_ms: u64,
    pub worker: &'a str,
    pub lease_ms: u64,
    pub model: Digest,
}

#[must_use]
pub struct ScheduledAdmission<'a> {
    pending: PendingRun<'a>,
    scope: Scope,
    lease: Lease,
}

/// Trusted inputs to bind the physical reservations after scheduling.
pub struct Acquired<'a> {
    pub local_peer: Peer,
    pub local: ReservationReceipt,
    pub remotes: &'a [RemoteReceipt],
    pub active_links: &'a [LinkReceipt],
    pub policy: Policy,
}

impl<'a> ScheduledAdmission<'a> {
    /// Check durable blockers before consuming a scheduler slot. Once claimed,
    /// any failure is conservative: no implicit retry or release of the slot.
    /// Physical acquisition must not start until this returns successfully.
    pub fn prepare(
        store: &'a mut RunStore,
        scheduler: &mut Scheduler,
        scope: &Scope,
        claim: Claim<'_>,
        auth: &Authorization,
        plan: &ReviewedPlan,
    ) -> Result<Self, Error> {
        if !matches!(&auth.target, Target::Local { .. })
            || plan.is_local()
            || claim.model == [0; 32]
            || claim.model != plan.workload().model
        {
            return Err(Error::Binding);
        }
        let identity = scope_digest(scope);
        store.check_occurrence(identity, claim.job, claim.due_ms)?;
        let lease = scheduler.claim(
            scope,
            claim.job,
            claim.due_ms,
            claim.worker,
            claim.lease_ms,
            auth,
        )?;
        let pending = store.prepare_scheduled(
            plan,
            &ScheduleBinding {
                version: 1,
                id: plan.id(),
                review: plan.review(),
                scope: identity,
                job: lease.job.clone(),
                due_ms: lease.due_ms,
                attempt: lease.attempt,
                worker: lease.worker.clone(),
                revision: auth.revision,
                policy: auth.policy,
                model: claim.model,
            },
        )?;
        scheduler.start(scope, &lease, auth)?;
        Ok(Self {
            pending,
            scope: scope.clone(),
            lease,
        })
    }

    pub fn pending(&self) -> &PendingRun<'a> {
        &self.pending
    }

    pub fn lease(&self) -> &Lease {
        &self.lease
    }

    /// Recheck live scheduler permission after resource acquisition, before
    /// writing the execution journal. Errors preserve the pending marker and
    /// occupied slot; the host must reconcile externally.
    pub fn begin(
        self,
        scheduler: &mut Scheduler,
        auth: &Authorization,
        control: &Coordinator,
        acquired: Acquired<'_>,
    ) -> Result<ScheduledRun, Error> {
        scheduler.authorize_running(&self.scope, &self.lease, auth)?;
        let run = ManagedRun::begin(
            self.pending,
            control,
            acquired.local_peer,
            acquired.local,
            acquired.remotes,
            acquired.active_links,
            acquired.policy,
        )?;
        Ok(ScheduledRun {
            run,
            scope: self.scope,
            lease: self.lease,
        })
    }
}

/// Non-cloneable association of the scheduler occurrence and admitted run.
/// The host must persist/reconstruct the scheduler separately; a restart
/// of the RPC journal is always stop-only, never an automatic retry.
pub struct ScheduledRun {
    run: ManagedRun,
    scope: Scope,
    lease: Lease,
}

impl ScheduledRun {
    pub fn view(&self) -> Result<View, Error> {
        Ok(self.run.view()?)
    }

    pub fn lease(&self) -> &Lease {
        &self.lease
    }

    /// Advance the scheduler's own clock before calling this method.
    /// No Start is dispatched after permission, lease or deadline loss.
    /// Stop remains allowed even when the scheduler is blocked.
    pub fn drive(
        &mut self,
        scheduler: &mut Scheduler,
        auth: &Authorization,
        control: &Coordinator,
        dispatch: impl FnMut(Intent) -> Result<(), DispatchUnconfirmed>,
    ) -> Result<DriveReport, Error> {
        self.guard(scheduler, auth, control)?;
        Ok(self.run.drive(control, dispatch)?)
    }

    fn guard(
        &mut self,
        scheduler: &mut Scheduler,
        auth: &Authorization,
        control: &Coordinator,
    ) -> Result<(), Error> {
        if !matches!(self.view()?.phase, Phase::Stopping | Phase::Terminal)
            && scheduler
                .authorize_running(&self.scope, &self.lease, auth)
                .is_err()
        {
            self.run.event(control, Event::Cancel)?;
        }
        Ok(())
    }

    pub fn event(
        &mut self,
        scheduler: &mut Scheduler,
        auth: &Authorization,
        control: &Coordinator,
        event: Event<'_>,
    ) -> Result<(), Error> {
        self.guard(scheduler, auth, control)?;
        Ok(self.run.event(control, event)?)
    }

    pub fn remote_absent(
        &mut self,
        control: &mut Coordinator,
        absence: Absence,
    ) -> Result<(), Error> {
        Ok(self.run.remote_absent(control, absence)?)
    }

    /// A scheduler slot is released only after the durable run is terminal
    /// and every participant has positive absence evidence. The outcome is
    /// derived from the runtime, not a caller-supplied success flag.
    pub fn reconcile(&self, scheduler: &mut Scheduler) -> Result<(), Error> {
        let view = self.view()?;
        if view.phase != Phase::Terminal
            || view
                .nodes
                .iter()
                .any(|node| node.state != NodeState::Absent || node.absence.is_none())
        {
            return Err(Error::Binding);
        }
        let outcome = match view.end {
            Some(End::Completed) => Outcome::Success,
            Some(End::Cancelled) => Outcome::Cancelled,
            Some(_) => Outcome::Failure,
            None => return Err(Error::Binding),
        };
        Ok(scheduler.reconcile(&self.scope, &self.lease, outcome, true)?)
    }
}


/// Restore a released occurrence into a reconstructed scheduler. Requires
/// the exact authenticated scope, historical job revision and model pin.
/// Does not resume a live run or confer any permission to dispatch it.
pub fn reconcile_recovered(
    store: &RunStore,
    scheduler: &mut Scheduler,
    scope: &Scope,
    id: RunId,
    model: Digest,
) -> Result<(), Error> {
    let (binding, outcome) = store.schedule_completion(id)?;
    if binding.scope != scope_digest(scope) || binding.model != model {
        return Err(Error::Binding);
    }
    let outcome = match outcome {
        ScheduledOutcome::Success => Outcome::Success,
        ScheduledOutcome::Failed => Outcome::Failure,
        ScheduledOutcome::Cancelled => Outcome::Cancelled,
    };
    Ok(scheduler.restore_distributed_result(scope, &binding, outcome)?)
}
