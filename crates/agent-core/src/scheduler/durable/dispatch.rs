//! Explicit local, serial, model-only dispatcher. No provider, external tools,
//! implicit authorization, live conversation context or physical fence proof.
use super::{
    CheckpointStore, DurableError, DurableScheduler, Operation, ScopeWire, decode,
    messages::{MessageError, MessageStore, ResolvedMessage},
};
use crate::scheduler::{Authorization, Context, Error, Job, Lease, Outcome, State, Target};
use ai_tool_broker::Scope;
use serde::Serialize;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DispatchError {
    Denied,
    Invalid,
    Unavailable,
    Uncertain,
    Scheduler(DurableError),
    Message(MessageError),
}
impl From<DurableError> for DispatchError {
    fn from(e: DurableError) -> Self {
        Self::Scheduler(e)
    }
}
impl From<MessageError> for DispatchError {
    fn from(e: MessageError) -> Self {
        Self::Message(e)
    }
}
pub type Result<T> = std::result::Result<T, DispatchError>;
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct JobBinding {
    pub sha256: String,
    pub job: String,
    pub model: String,
    pub max_tokens: u64,
    pub max_runtime_ms: u64,
    pub expires_ms: u64,
}
pub fn job_binding(scope: &Scope, j: &Job) -> Result<JobBinding> {
    // Standalone text only: never silently ignore conversation/snapshot data.
    if scope.conversation.is_some()
        || !matches!(j.context, Context::Live)
        || j.cost.is_some()
        || !matches!(j.target, Target::Local { .. })
    {
        return Err(DispatchError::Denied);
    }
    let Target::Local { model } = &j.target else {
        return Err(DispatchError::Denied);
    };
    let raw = serde_json::to_vec(&("rustollama-local-dispatch-v1", ScopeWire::from(scope), j))
        .map_err(|_| DispatchError::Invalid)?;
    Ok(JobBinding {
        sha256: format!("{:x}", Sha256::digest(raw)),
        job: j.id.clone(),
        model: model.clone(),
        max_tokens: j.max_tokens,
        max_runtime_ms: j.max_runtime_ms,
        expires_ms: j.expires_ms,
    })
}
/// Read-only checkpoint review; no recovery, generation bump or lease claim.
pub async fn inspect_binding<S: CheckpointStore>(
    mut store: S,
    scope: &Scope,
    id: &str,
) -> Result<JobBinding> {
    let bytes = store
        .load()
        .await
        .map_err(DurableError::Store)?
        .ok_or(DurableError::Missing)?;
    let (state, _) = decode(scope, &bytes)?;
    if state.shared.is_some() || state.jobs.values().any(|e| e.control.is_some()) {
        return Err(DispatchError::Denied);
    }
    let e = state.jobs.get(id).ok_or(DispatchError::Denied)?;
    job_binding(scope, &e.job)
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    pub job: String,
    pub binding_sha256: String,
    pub valid_until_ms: u64,
    pub worker: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Execution {
    Completed,
    Uncertain,
    CancelledUncertain,
}
/// A host may return Completed only after bounded output persisted and its
/// execution and cleanup confirmed. Any ambiguity (including failure to
/// persist) returns Uncertain. No replay. This trait is NOT authentication.
#[allow(async_fn_in_trait)]
pub trait Executor {
    /// A host can reject before Claim (no prompt exposure). Not a grant.
    fn preflight(&mut self, _binding: &JobBinding, _runtime_ms: u64) -> Result<()> {
        Ok(())
    }
    async fn execute(
        &mut self,
        message: ResolvedMessage,
        max_tokens: u64,
        runtime_ms: u64,
    ) -> Execution;
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Idle { next_ms: Option<u64> },
    Completed { lease: Lease },
    NeedsReview { lease: Lease },
}
impl<S: CheckpointStore> DurableScheduler<S> {
    pub fn dispatch_binding(&self, scope: &Scope, id: &str) -> Result<JobBinding> {
        self.healthy()?;
        self.state.check(scope).map_err(DurableError::Scheduler)?;
        if self.state.shared.is_some() {
            return Err(DispatchError::Denied);
        }
        let e = self.state.jobs.get(id).ok_or(DispatchError::Denied)?;
        if e.control.is_some() {
            return Err(DispatchError::Denied);
        }
        job_binding(scope, &e.job)
    }
    /// Exact worker loss quarantine for this isolated serial dispatcher;
    /// does not manufacture release evidence or return a slot to the queue.
    async fn quarantine_local(&mut self, scope: &Scope, lease: &Lease) -> Result<()> {
        self.transition(Operation::Restore, |q| {
            q.check(scope)?;
            if q.shared.is_some() {
                return Err(Error::Denied);
            }
            let e = q.jobs.get_mut(&lease.job).ok_or(Error::Missing)?;
            if e.control.is_some() {
                return Err(Error::Denied);
            }
            let r = crate::scheduler::Scheduler::record_mut(e, lease)?;
            if !r.state.occupies_slot() {
                return Err(Error::State);
            }
            r.state = State::Unknown;
            Ok(())
        })
        .await?;
        Ok(())
    }
    /// One exact approved local job; no implicit selection of other jobs.
    /// Caller supplies fresh wall clock and a trusted, explicitly approved host.
    pub async fn dispatch_step<E: Executor>(
        &mut self,
        scope: &Scope,
        grant: &Grant,
        messages: &MessageStore,
        executor: &mut E,
        now: u64,
    ) -> Result<Step> {
        self.healthy()?;
        self.state.check(scope).map_err(DurableError::Scheduler)?;
        if self.state.shared.is_some()
            || self
                .state
                .jobs
                .values()
                .any(|e| e.control.is_some() || e.records.values().any(|r| r.state.occupies_slot()))
        {
            return Err(DispatchError::Uncertain);
        }
        let b = self.dispatch_binding(scope, &grant.job)?;
        if b.sha256 != grant.binding_sha256
            || now >= grant.valid_until_ms
            || grant.valid_until_ms > b.expires_ms
        {
            return Err(DispatchError::Denied);
        }
        let job = self
            .state
            .jobs
            .get(&grant.job)
            .ok_or(DispatchError::Denied)?
            .job
            .clone();
        let runtime = job
            .max_runtime_ms
            .min(grant.valid_until_ms - now)
            .min(job.expires_ms - now);
        if runtime == 0 {
            return Err(DispatchError::Denied);
        }
        self.advance(now).await?;
        let Some((_, due)) = self
            .ready(scope)?
            .into_iter()
            .find(|(id, _)| id == &grant.job)
        else {
            return Ok(Step::Idle {
                next_ms: self.next_wakeup(scope)?,
            });
        };
        // Host preflight may reject without consuming an attempt or exposing text.
        executor.preflight(&b, runtime)?;
        // Verify material BEFORE claiming, then verify again at durable Start.
        messages.verify(scope, &job)?;
        let auth = Authorization {
            scope: scope.clone(),
            job: job.id.clone(),
            revision: job.revision,
            policy: job.policy,
            target: job.target.clone(),
            preapproved: true,
            valid_until_ms: grant.valid_until_ms,
        };
        let lease = self
            .claim(scope, &job.id, due, &grant.worker, runtime, &auth)
            .await?;
        let message = match self
            .start_with_message(scope, &lease, &auth, messages)
            .await
        {
            Ok(m) => m,
            Err(e) => {
                // A failed CAS may have committed; never release it on a guess.
                if self.healthy().is_ok() {
                    self.quarantine_local(scope, &lease).await?;
                }
                return Err(e.into());
            }
        };
        match executor.execute(message, job.max_tokens, runtime).await {
            Execution::Completed => {
                self.reconcile(scope, &lease, Outcome::Success, true)
                    .await?;
                Ok(Step::Completed { lease })
            }
            Execution::CancelledUncertain => {
                // The worker has requested cancellation and returned after
                // its bounded direct-child cleanup attempt. Descendants may
                // still be live; retain the exact lease in Unknown.
                self.cancel(scope, &lease.job, lease.due_ms).await?;
                self.quarantine_local(scope, &lease).await?;
                Ok(Step::NeedsReview { lease })
            }
            Execution::Uncertain => {
                self.quarantine_local(scope, &lease).await?;
                Ok(Step::NeedsReview { lease })
            }
        }
    }
}
