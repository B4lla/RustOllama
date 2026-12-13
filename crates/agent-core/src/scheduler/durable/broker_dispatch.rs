//! F16 controlled execution boundary. Consumes the actual tool-broker
//! linear authorization, not a model's boolean. The host still owns peer
//! authentication, provider negotiation, result persistence and physical
//! release evidence. No network or provider effects in this module.
use super::{
    CheckpointStore, DurableError, DurableScheduler, ScopeWire,
    messages::{MessageError, MessageStore, ResolvedMessage},
};
use crate::scheduler::{
    Context, Job, Outcome, State, Target,
    control::{ClaimRequest, ClockSample, CostEvidence, Effect, Fence, LiveEvidence, TokenUsage},
    coordinator::Inventory,
};
use ai_tool_broker::{Action, Approval, Policy, Request, Scope};
use serde::Serialize;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrokerError {
    Denied,
    Invalid,
    Uncertain,
    Scheduler(DurableError),
    Message(MessageError),
}
impl From<DurableError> for BrokerError {
    fn from(e: DurableError) -> Self {
        Self::Scheduler(e)
    }
}
impl From<MessageError> for BrokerError {
    fn from(e: MessageError) -> Self {
        Self::Message(e)
    }
}
pub type Result<T> = std::result::Result<T, BrokerError>;

/// Private host-side evidence supplied by the actual adapter, not by a
/// model or remote worker. No constructor claims to authenticate the peer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CompletionEvidence {
    pub result_sha256: [u8; 32],
    pub cumulative_tokens: u64,
    pub result_persisted: bool,
    pub worker_released: bool,
    /// Optional independent host evidence digest (required by worker protocol).
    pub release_evidence_sha256: Option<[u8; 32]>,
}
fn exact_request<T: Serialize>(
    scope: &Scope,
    j: &Job,
    generation: u64,
    phase: &str,
    evidence: &T,
) -> Result<Request> {
    // No implicit live conversation, snapshot, native agent or tool access.
    if scope.conversation.is_some() || j.context != Context::Live {
        return Err(BrokerError::Denied);
    }
    let action = match &j.target {
        Target::Local { .. } => Action::Execute,
        Target::Provider { .. } => Action::Network,
    };
    let raw = serde_json::to_vec(&(
        "rustollama-controlled-model-dispatch-v1",
        ScopeWire::from(scope),
        j,
        generation,
        phase,
        evidence,
    ))
    .map_err(|_| BrokerError::Invalid)?;
    Ok(Request {
        scope: scope.clone(),
        action,
        fingerprint: Sha256::digest(raw).into(),
    })
}
fn permits(job: &Job, e: LiveEvidence) -> bool {
    // Narrow the legacy observation gate: controlled messages are model
    // only, no read-only tools or native agents. Actual adapter must enforce.
    e.account_valid
        && e.broker_valid
        && !e.interactive_waiting
        && e.effect == Effect::ModelOnly
        && matches!(
            (&job.target, e.cost),
            (Target::Local { .. }, CostEvidence::LocalNoExtra)
                | (Target::Provider { .. }, CostEvidence::SubscriptionNoExtra)
        )
}
fn consume(policy: &Policy, request: &Request, approval: Option<Approval>, now: u64) -> Result<()> {
    let authorized = policy
        .authorize(request, approval, now)
        .map_err(|_| BrokerError::Denied)?;
    if !authorized.matches(request, now) {
        return Err(BrokerError::Denied);
    }
    Ok(())
}
impl<S: CheckpointStore> DurableScheduler<S> {
    fn broker_job(&self, scope: &Scope, id: &str) -> Result<Job> {
        self.healthy()?;
        self.state.check(scope).map_err(DurableError::Scheduler)?;
        let e = self.state.jobs.get(id).ok_or(BrokerError::Denied)?;
        if e.control.is_none() {
            return Err(BrokerError::Denied);
        }
        Ok(e.job.clone())
    }
    pub(super) fn broker_fenced_job(&self, scope: &Scope, f: &Fence) -> Result<Job> {
        let job = self.broker_job(scope, &f.lease.job)?;
        self.state.exact_fence(f).map_err(DurableError::Scheduler)?;
        Ok(job)
    }
    /// Exact occurrence, grant, worker, session, generation and observations.
    /// Build this on the trusted host for actual policy review.
    pub fn broker_claim_request(&self, scope: &Scope, claim: &ClaimRequest) -> Result<Request> {
        let job = self.broker_job(scope, &claim.job)?;
        if !permits(&job, claim.evidence) {
            return Err(BrokerError::Denied);
        }
        exact_request(scope, &job, self.generation, "claim", claim)
    }
    /// Recompute current coordinator selection and fingerprint, not a
    /// cached UI selection. Noncoordinated use passes None.
    pub async fn broker_claim(
        &mut self,
        scope: &Scope,
        claim: ClaimRequest,
        inventory: Option<&Inventory>,
        messages: &MessageStore,
        policy: &Policy,
        approval: Option<Approval>,
    ) -> Result<Fence> {
        let selected = if let Some(input) = inventory {
            let planned = self.coordinator_plan(scope, input)?;
            let fresh = planned.plan.dispatch.ok_or(BrokerError::Denied)?;
            if fresh != claim {
                return Err(BrokerError::Denied);
            }
            fresh
        } else {
            claim
        };
        let request = self.broker_claim_request(scope, &selected)?;
        consume(policy, &request, approval, selected.clock.wall_ms)?;
        let job = self.broker_job(scope, &selected.job)?;
        messages.verify(scope, &job)?;
        if let Some(input) = inventory {
            Ok(self
                .claim_selected(scope, self.generation, &selected, input)
                .await?)
        } else {
            Ok(self.controlled_claim(scope, selected).await?)
        }
    }
    pub fn broker_start_request(
        &self,
        scope: &Scope,
        f: &Fence,
        clock: &ClockSample,
        e: LiveEvidence,
    ) -> Result<Request> {
        let job = self.broker_fenced_job(scope, f)?;
        if !permits(&job, e) || clock.session != f.session {
            return Err(BrokerError::Denied);
        }
        exact_request(scope, &job, self.generation, "start", &(f, clock, e))
    }
    /// Failed authorization/material/Start leaves the lease quarantined.
    /// No prompt is returned until the durable Start CAS acknowledges.
    pub async fn broker_start(
        &mut self,
        scope: &Scope,
        f: &Fence,
        clock: &ClockSample,
        e: LiveEvidence,
        messages: &MessageStore,
        policy: &Policy,
        approval: Option<Approval>,
    ) -> Result<ResolvedMessage> {
        let job = self.broker_fenced_job(scope, f)?;
        let prepared = (|| {
            let req = self.broker_start_request(scope, f, clock, e)?;
            consume(policy, &req, approval, clock.wall_ms)?;
            messages
                .stage(scope, &job, &f.lease)
                .map_err(BrokerError::from)
        })();
        let staged = match prepared {
            Ok(m) => m,
            Err(err) => {
                self.worker_lost(scope, f).await?;
                return Err(err);
            }
        };
        if let Err(err) = self.controlled_start(scope, f, clock, e).await {
            if self.healthy().is_ok() {
                self.worker_lost(scope, f).await?;
            }
            return Err(err.into());
        }
        Ok(staged)
    }
    pub fn broker_heartbeat_request(
        &self,
        scope: &Scope,
        f: &Fence,
        clock: &ClockSample,
        e: LiveEvidence,
        usage: TokenUsage,
    ) -> Result<Request> {
        let job = self.broker_fenced_job(scope, f)?;
        if !permits(&job, e) || clock.session != f.session {
            return Err(BrokerError::Denied);
        }
        exact_request(
            scope,
            &job,
            self.generation,
            "heartbeat",
            &(f, clock, e, usage),
        )
    }
    pub async fn broker_heartbeat(
        &mut self,
        scope: &Scope,
        f: &Fence,
        clock: &ClockSample,
        e: LiveEvidence,
        usage: TokenUsage,
        policy: &Policy,
        approval: Option<Approval>,
    ) -> Result<()> {
        self.broker_fenced_job(scope, f)?;
        let permit = self
            .broker_heartbeat_request(scope, f, clock, e, usage)
            .and_then(|req| consume(policy, &req, approval, clock.wall_ms));
        if let Err(err) = permit {
            self.worker_lost(scope, f).await?;
            return Err(err);
        }
        if let Err(err) = self.controlled_heartbeat(scope, f, clock, e, usage).await {
            if self.healthy().is_ok() {
                self.worker_lost(scope, f).await?;
            }
            return Err(err.into());
        }
        Ok(())
    }
    pub(super) fn local_liveness_request(
        &self,
        scope: &Scope,
        f: &Fence,
        clock: &ClockSample,
        e: LiveEvidence,
        cap: u64,
    ) -> Result<Request> {
        let job = self.broker_fenced_job(scope, f)?;
        if !matches!(job.target, Target::Local { .. })
            || job.cost.is_some()
            || cap == 0
            || cap > job.max_tokens
            || !permits(&job, e)
            || clock.session != f.session
        {
            return Err(BrokerError::Denied);
        }
        exact_request(
            scope,
            &job,
            self.generation,
            "local-liveness",
            &(f, clock, e, cap),
        )
    }
    pub(super) async fn local_liveness(
        &mut self,
        scope: &Scope,
        f: &Fence,
        clock: &ClockSample,
        e: LiveEvidence,
        cap: u64,
        policy: &Policy,
        approval: Option<Approval>,
    ) -> Result<()> {
        self.broker_fenced_job(scope, f)?;
        let permit = self
            .local_liveness_request(scope, f, clock, e, cap)
            .and_then(|req| consume(policy, &req, approval, clock.wall_ms));
        if let Err(err) = permit {
            self.worker_lost(scope, f).await?;
            return Err(err);
        }
        if let Err(err) = self
            .controlled_local_liveness(scope, f, clock, e, cap)
            .await
        {
            if self.healthy().is_ok() {
                self.worker_lost(scope, f).await?;
            }
            return Err(err.into());
        }
        Ok(())
    }
    /// The host must verify its real result and release receipts before
    /// supplying this evidence. A valid policy is not proof of release.
    pub fn broker_completion_request(
        &self,
        scope: &Scope,
        f: &Fence,
        clock: &ClockSample,
        e: LiveEvidence,
        result: &CompletionEvidence,
    ) -> Result<Request> {
        let job = self.broker_fenced_job(scope, f)?;
        if !permits(&job, e)
            || clock.session != f.session
            || !result.result_persisted
            || !result.worker_released
            || result.result_sha256 == [0; 32]
            || result.release_evidence_sha256 == Some([0; 32])
            || result.cumulative_tokens > job.max_tokens
            || self.state(scope, &f.lease.job, f.lease.due_ms)? != State::Running
        {
            return Err(BrokerError::Denied);
        }
        exact_request(
            scope,
            &job,
            self.generation,
            "complete",
            &(f, clock, e, result),
        )
    }
    /// Success only after fresh authorization, durable final usage and
    /// explicit host release confirmation. Any ambiguity retains the fence.
    pub async fn broker_complete(
        &mut self,
        scope: &Scope,
        f: &Fence,
        clock: &ClockSample,
        e: LiveEvidence,
        result: &CompletionEvidence,
        policy: &Policy,
        approval: Option<Approval>,
    ) -> Result<()> {
        self.broker_fenced_job(scope, f)?;
        let permit = self
            .broker_completion_request(scope, f, clock, e, result)
            .and_then(|req| consume(policy, &req, approval, clock.wall_ms));
        if let Err(err) = permit {
            self.worker_lost(scope, f).await?;
            return Err(err);
        }
        if let Err(err) = self
            .controlled_heartbeat(
                scope,
                f,
                clock,
                e,
                TokenUsage::Known(result.cumulative_tokens),
            )
            .await
        {
            if self.healthy().is_ok() {
                self.worker_lost(scope, f).await?;
            }
            return Err(err.into());
        }
        self.controlled_reconcile(scope, f, Outcome::Success, true)
            .await?;
        Ok(())
    }
    /// Cancellation is not permission to release. Host must stop worker
    /// out of band and reconcile with separately established proof.
    pub async fn broker_lost(&mut self, scope: &Scope, f: &Fence) -> Result<()> {
        self.broker_fenced_job(scope, f)?;
        self.worker_lost(scope, f).await?;
        Ok(())
    }
}
