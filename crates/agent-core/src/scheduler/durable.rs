//! F16 isolated write-ahead checkpoint protocol. No provider, worker, grant,
//! or product database integration. A successful commit is necessary but not
//! sufficient authority to dispatch; a trusted host must fence actual workers.
use super::control::{
    Budget, ClaimRequest, ClockSample, Control, ControlInfo, Fence, GrantRef, LiveEvidence,
    TokenUsage,
};
#[cfg(feature = "scheduler-lab-calendar")]
use super::timeline::{CalendarDraft, HorizonUpdate};
use super::timeline::{CalendarPlan, Lineage, ManualRecovery, TimelineInfo};
use super::{
    Authorization, Entry, Error, Job, Lease, Outcome, Record, ReplacementPreview, Scheduler, State,
    id_ok,
};
use crate::Revision;
use ai_tool_broker::Scope;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[cfg(feature = "scheduler-lab-operator")]
pub mod broker_dispatch;
#[cfg(feature = "scheduler-lab-operator")]
pub mod dispatch;
#[cfg(feature = "scheduler-lab-operator")]
pub mod editor;
#[cfg(feature = "scheduler-lab-operator")]
pub mod local_setup;
#[cfg(feature = "scheduler-lab-operator")]
pub mod messages;
#[cfg(feature = "scheduler-lab-operator")]
pub mod recovery;
#[cfg(feature = "scheduler-lab-sqlite")]
pub mod sqlite;
#[cfg(feature = "scheduler-lab-operator")]
pub mod worker_protocol;
#[cfg(feature = "scheduler-lab-operator")]
pub mod worker_transport;

const LEGACY_VERSION: u32 = 1;
const TIMELINE_VERSION: u32 = 2;
const CONTROL_VERSION: u32 = 3;
const COORDINATOR_VERSION: u32 = 4;
use super::coordinator::{Inventory, Planned, SharedInfo, SharedPolicy};
pub const MAX_CHECKPOINT_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreFailure {
    Conflict,
    Unavailable,
    Invalid,
    Quota,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DurableError {
    Scheduler(Error),
    Store(StoreFailure),
    InvalidCheckpoint,
    TooLarge,
    Missing,
    Poisoned,
    GenerationExhausted,
}

/// Metadata about a scheduler transition, never a permission or evidence of
/// physical execution. The store may persist it alongside the checkpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Initialize,
    Restore,
    Register,
    Advance,
    Pause,
    Claim,
    Start,
    Renew,
    RejectBeforeDispatch,
    Cancel,
    Reconcile,
    Unspecified,
    ReplacePending,
    RegisterCalendar,
    ReplaceCalendar,
    ExtendHorizon,
    RecoverMissed,
    EnableCoordinator,
    Drain,
    ResumeCoordinator,
    WorkerLost,
    ClaimSelected,
    EnableControl,
    AddGrantRef,
    RevokeGrantRef,
    ControlledClaim,
    ObserveControl,
    ControlledStart,
    ControlledHeartbeat,
    ControlledReject,
    ControlledReconcile,
}
impl Operation {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Initialize => "initialize",
            Self::Restore => "restore",
            Self::Register => "register",
            Self::Advance => "advance",
            Self::Pause => "pause",
            Self::Claim => "claim",
            Self::Start => "start",
            Self::Renew => "renew",
            Self::RejectBeforeDispatch => "reject_before_dispatch",
            Self::Cancel => "cancel",
            Self::Reconcile => "reconcile",
            Self::Unspecified => "unspecified",
            Self::ReplacePending => Self::Register.as_str(),
            Self::RegisterCalendar => Self::Register.as_str(),
            Self::ReplaceCalendar => Self::Register.as_str(),
            Self::ExtendHorizon => Self::Register.as_str(),
            Self::RecoverMissed => Self::Register.as_str(),
            Self::EnableCoordinator => Self::Register.as_str(),
            Self::Drain => Self::Pause.as_str(),
            Self::ResumeCoordinator => Self::Pause.as_str(),
            Self::WorkerLost => Self::Advance.as_str(),
            Self::ClaimSelected => Self::Claim.as_str(),
            Self::EnableControl => Self::Register.as_str(),
            Self::AddGrantRef => Self::Register.as_str(),
            Self::RevokeGrantRef => Self::Cancel.as_str(),
            Self::ControlledClaim => Self::Claim.as_str(),
            Self::ObserveControl => Self::Advance.as_str(),
            Self::ControlledStart => Self::Start.as_str(),
            Self::ControlledHeartbeat => Self::Renew.as_str(),
            Self::ControlledReject => Self::RejectBeforeDispatch.as_str(),
            Self::ControlledReconcile => Self::Reconcile.as_str(),
        }
    }
    pub const fn detail(self) -> &'static str {
        match self {
            Self::ReplacePending => "replace_pending",
            Self::RegisterCalendar => "register_calendar",
            Self::ReplaceCalendar => "replace_calendar",
            Self::ExtendHorizon => "extend_horizon",
            Self::RecoverMissed => "recover_missed",
            Self::EnableCoordinator => "enable_coordinator",
            Self::Drain => "drain",
            Self::ResumeCoordinator => "resume_coordinator",
            Self::WorkerLost => "worker_lost",
            Self::ClaimSelected => "claim_selected",
            Self::EnableControl => "enable_control",
            Self::AddGrantRef => "add_grant_ref",
            Self::RevokeGrantRef => "revoke_grant_ref",
            Self::ControlledClaim => "controlled_claim",
            Self::ObserveControl => "observe_control",
            Self::ControlledStart => "controlled_start",
            Self::ControlledHeartbeat => "controlled_heartbeat",
            Self::ControlledReject => "controlled_reject",
            Self::ControlledReconcile => "controlled_reconcile",
            other => other.as_str(),
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommitMetadata {
    pub operation: Operation,
    pub rejection: Option<Error>,
}
impl CommitMetadata {
    pub const fn rejection_code(self) -> Option<&'static str> {
        match self.rejection {
            None => None,
            Some(Error::Invalid) => Some("invalid"),
            Some(Error::Scope) => Some("scope"),
            Some(Error::Duplicate) => Some("duplicate"),
            Some(Error::Missing) => Some("missing"),
            Some(Error::Clock) => Some("clock"),
            Some(Error::State) => Some("state"),
            Some(Error::Denied) => Some("denied"),
            Some(Error::Limit) => Some("limit"),
            Some(Error::Stale) => Some("stale"),
        }
    }
}

/// The trusted store must compare exact old bytes (None means absent), write
/// atomically and acknowledge only after commit. Any error is treated as
/// uncertain: the caller must discard its live scheduler and reopen the store.
/// This trait cannot prove filesystem durability, authenticity or exclusivity.
#[allow(async_fn_in_trait)]
pub trait CheckpointStore {
    async fn load(&mut self) -> Result<Option<Vec<u8>>, StoreFailure>;
    async fn compare_and_swap(
        &mut self,
        expected: Option<&[u8]>,
        replacement: &[u8],
    ) -> Result<(), StoreFailure>;
    /// Backward-compatible hook for stores that support a durable journal.
    async fn commit(
        &mut self,
        expected: Option<&[u8]>,
        replacement: &[u8],
        _metadata: CommitMetadata,
    ) -> Result<(), StoreFailure> {
        self.compare_and_swap(expected, replacement).await
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct ScopeWire {
    owner: String,
    workspace: String,
    project: Option<String>,
    conversation: Option<String>,
}
impl From<&Scope> for ScopeWire {
    fn from(s: &Scope) -> Self {
        Self {
            owner: s.owner.as_str().into(),
            workspace: s.workspace.as_str().into(),
            project: s.project.as_ref().map(|id| id.as_str().into()),
            conversation: s.conversation.as_ref().map(|id| id.as_str().into()),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct JobWire {
    job: Job,
    paused: bool,
    records: Vec<Record>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    plan: Option<CalendarPlan>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lineage: Option<Lineage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    control: Option<Control>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    version: u32,
    generation: u64,
    scope: ScopeWire,
    observed_ms: u64,
    parallel: usize,
    clock_blocked: bool,
    jobs: Vec<JobWire>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    shared: Option<SharedPolicy>,
}

fn encode(q: &Scheduler, generation: u64) -> Result<Vec<u8>, DurableError> {
    let version = if q.shared.is_some() {
        COORDINATOR_VERSION
    } else if q.jobs.values().any(|e| e.control.is_some()) {
        CONTROL_VERSION
    } else if q
        .jobs
        .values()
        .any(|e| e.plan.is_some() || e.lineage.is_some())
    {
        TIMELINE_VERSION
    } else {
        LEGACY_VERSION
    };
    let wire = Wire {
        version,
        generation,
        scope: ScopeWire::from(&q.scope),
        observed_ms: q.now,
        parallel: q.parallel,
        clock_blocked: q.clock_blocked,
        shared: q.shared.clone(),
        jobs: q
            .jobs
            .values()
            .map(|e| JobWire {
                job: e.job.clone(),
                paused: e.paused,
                records: e.records.values().cloned().collect(),
                plan: e.plan.clone(),
                lineage: e.lineage.clone(),
                control: e.control.clone(),
            })
            .collect(),
    };
    let bytes = serde_json::to_vec(&wire).map_err(|_| DurableError::InvalidCheckpoint)?;
    if bytes.len() > MAX_CHECKPOINT_BYTES {
        return Err(DurableError::TooLarge);
    }
    Ok(bytes)
}

fn decode(scope: &Scope, bytes: &[u8]) -> Result<(Scheduler, u64), DurableError> {
    use DurableError::InvalidCheckpoint as Bad;
    if bytes.len() > MAX_CHECKPOINT_BYTES {
        return Err(DurableError::TooLarge);
    }
    let wire: Wire = serde_json::from_slice(bytes).map_err(|_| Bad)?;
    let expected_version = if wire.shared.is_some() {
        COORDINATOR_VERSION
    } else if wire.jobs.iter().any(|e| e.control.is_some()) {
        CONTROL_VERSION
    } else if wire
        .jobs
        .iter()
        .any(|e| e.plan.is_some() || e.lineage.is_some())
    {
        TIMELINE_VERSION
    } else {
        LEGACY_VERSION
    };
    if wire.version != expected_version || wire.generation == 0 || wire.jobs.len() > 128 {
        return Err(Bad);
    }
    if wire.scope != ScopeWire::from(scope) {
        return Err(DurableError::Scheduler(Error::Scope));
    }
    let mut q = Scheduler::new(scope.clone(), wire.observed_ms, wire.parallel).map_err(|_| Bad)?;
    q.clock_blocked = wire.clock_blocked;
    q.shared = wire.shared;
    let mut workers = BTreeSet::new();
    let mut occupied = 0usize;
    for e in wire.jobs {
        // Expired jobs must remain as tombstones. Validate static configuration
        // independently of the checkpoint wall clock (registration rejects expiry).
        if !e.job.valid(0) {
            return Err(Bad);
        }
        let expected = match &e.plan {
            Some(p) => p.validate(&e.job).map_err(|_| Bad)?,
            None => e.job.occurrences.clone(),
        };
        if e.records.len() != expected.len() || expected.len() > 128 {
            return Err(Bad);
        }
        let mut records = BTreeMap::new();
        let mut active_for_job = false;
        // Exact calendar order also rejects duplicate or substituted occurrence IDs.
        for (r, occurrence) in e.records.into_iter().zip(&expected) {
            if r.occurrence != *occurrence
                || r.attempt > e.job.max_attempts
                || r.retry_at < occurrence.due_ms
                || (r.attempt == 0 && r.retry_at != occurrence.due_ms)
                || r.run_until > e.job.expires_ms
                || (r.state == State::Pending
                    && (r.attempt >= e.job.max_attempts
                        || r.run_until != 0
                        || (r.attempt > 0 && r.retry_at > occurrence.latest_start_ms)))
                || (r.state == State::Running && r.run_until == 0)
                || (matches!(r.state, State::Failed | State::Succeeded) && r.attempt == 0)
            {
                return Err(Bad);
            }
            if r.state.occupies_slot() {
                let lease = r.lease.as_ref().ok_or(Bad)?;
                if active_for_job
                    || r.attempt == 0
                    || lease.job != e.job.id
                    || lease.due_ms != occurrence.due_ms
                    || lease.attempt != r.attempt
                    || !id_ok(&lease.worker)
                    || r.lease_until <= occurrence.due_ms
                    || !workers.insert(lease.worker.clone())
                    || (r.state == State::Claimed && r.run_until != 0)
                {
                    return Err(Bad);
                }
                active_for_job = true;
                occupied += 1;
            } else if r.lease.is_some() {
                return Err(Bad);
            }
            if records.insert(occurrence.due_ms, r).is_some() {
                return Err(Bad);
            }
        }
        if let Some(c) = &e.control {
            c.validate(&e.job, &records, wire.observed_ms, wire.clock_blocked)
                .map_err(|_| Bad)?;
        }
        let id = e.job.id.clone();
        if q.jobs
            .insert(
                id,
                Entry {
                    job: e.job,
                    paused: e.paused,
                    records,
                    plan: e.plan,
                    lineage: e.lineage,
                    control: e.control,
                },
            )
            .is_some()
        {
            return Err(Bad);
        }
    }
    if occupied > q.parallel {
        return Err(Bad);
    }
    q.validate_lineage().map_err(|_| Bad)?;
    q.validate_shared().map_err(|_| Bad)?;
    Ok((q, wire.generation))
}

/// Exact state is private. Every transition, even a rejected clock advance
/// that sets the rollback guard, is persisted before returning its result.
/// No public mutation closure: external effects belong outside this adapter.
/// Ready/state are observations, not authorizations or claims.
pub struct DurableScheduler<S> {
    store: S,
    state: Scheduler,
    generation: u64,
    bytes: Vec<u8>,
    poisoned: bool,
}
impl<S: CheckpointStore> DurableScheduler<S> {
    /// Explicit new scope; never overwrites an existing checkpoint.
    pub async fn initialize(
        mut store: S,
        scope: Scope,
        now: u64,
        parallel: usize,
    ) -> Result<Self, DurableError> {
        let state = Scheduler::new(scope, now, parallel).map_err(DurableError::Scheduler)?;
        let bytes = encode(&state, 1)?;
        store
            .commit(
                None,
                &bytes,
                CommitMetadata {
                    operation: Operation::Initialize,
                    rejection: None,
                },
            )
            .await
            .map_err(DurableError::Store)?;
        Ok(Self {
            store,
            state,
            generation: 1,
            bytes,
            poisoned: false,
        })
    }

    /// On every reopen all occupied leases become Unknown BEFORE exposing
    /// any candidate. A backwards wall clock stays blocked at the saved mark.
    /// No grant, prompt, or worker is restored from this checkpoint.
    pub async fn restore(mut store: S, scope: Scope, now: u64) -> Result<Self, DurableError> {
        let previous = store
            .load()
            .await
            .map_err(DurableError::Store)?
            .ok_or(DurableError::Missing)?;
        let (mut state, generation) = decode(&scope, &previous)?;
        state.recover(&scope).map_err(DurableError::Scheduler)?;
        if let Some(p) = state.shared.as_mut() {
            p.draining = true;
        }
        let rejection = match state.advance(now) {
            Ok(()) => None,
            Err(Error::Clock) => Some(Error::Clock),
            Err(e) => return Err(DurableError::Scheduler(e)),
        };
        let generation = generation
            .checked_add(1)
            .ok_or(DurableError::GenerationExhausted)?;
        let bytes = encode(&state, generation)?;
        store
            .commit(
                Some(&previous),
                &bytes,
                CommitMetadata {
                    operation: Operation::Restore,
                    rejection,
                },
            )
            .await
            .map_err(DurableError::Store)?;
        Ok(Self {
            store,
            state,
            generation,
            bytes,
            poisoned: false,
        })
    }

    fn healthy(&self) -> Result<(), DurableError> {
        if self.poisoned {
            Err(DurableError::Poisoned)
        } else {
            Ok(())
        }
    }
    pub fn generation(&self) -> Result<u64, DurableError> {
        self.healthy()?;
        Ok(self.generation)
    }
    pub fn into_store(self) -> S {
        self.store
    }

    async fn transition<T>(
        &mut self,
        operation: Operation,
        change: impl FnOnce(&mut Scheduler) -> Result<T, Error>,
    ) -> Result<T, DurableError> {
        self.healthy()?;
        let generation = self
            .generation
            .checked_add(1)
            .ok_or(DurableError::GenerationExhausted)?;
        let mut next = self.state.clone();
        let result = change(&mut next);
        let bytes = encode(&next, generation)?;
        // Fail closed on cancellation of this future as well as store error:
        // the transaction might have committed without a response.
        self.poisoned = true;
        self.store
            .commit(
                Some(&self.bytes),
                &bytes,
                CommitMetadata {
                    operation,
                    rejection: result.as_ref().err().copied(),
                },
            )
            .await
            .map_err(DurableError::Store)?;
        self.state = next;
        self.bytes = bytes;
        self.generation = generation;
        self.poisoned = false;
        result.map_err(DurableError::Scheduler)
    }

    pub fn ui_jobs(
        &self,
        scope: &Scope,
        filter: super::presentation::Filter,
        after: Option<&str>,
        limit: u32,
        inventory: Option<&Inventory>,
    ) -> Result<super::presentation::Observed<super::presentation::JobList>, DurableError> {
        self.healthy()?;
        Ok(super::presentation::Observed {
            generation: self.generation,
            value: self
                .state
                .ui_jobs(scope, filter, after, limit, inventory)
                .map_err(DurableError::Scheduler)?,
        })
    }
    pub fn ui_detail(
        &self,
        scope: &Scope,
        id: &str,
        after: Option<u64>,
        limit: u32,
        inventory: Option<&Inventory>,
    ) -> Result<super::presentation::Observed<super::presentation::JobDetail>, DurableError> {
        self.healthy()?;
        Ok(super::presentation::Observed {
            generation: self.generation,
            value: self
                .state
                .ui_detail(scope, id, after, limit, inventory)
                .map_err(DurableError::Scheduler)?,
        })
    }
    pub fn ui_calendar(
        &self,
        scope: &Scope,
        from: u64,
        to: u64,
        after: Option<&super::presentation::CalendarCursor>,
        limit: u32,
    ) -> Result<super::presentation::Observed<super::presentation::CalendarPage>, DurableError>
    {
        self.healthy()?;
        Ok(super::presentation::Observed {
            generation: self.generation,
            value: self
                .state
                .ui_calendar(scope, from, to, after, limit)
                .map_err(DurableError::Scheduler)?,
        })
    }
    pub fn ui_review(
        &self,
        scope: &Scope,
        id: &str,
        revision: Revision,
        action: super::presentation::UiAction,
    ) -> Result<super::presentation::Observed<super::presentation::ActionReview>, DurableError>
    {
        self.healthy()?;
        Ok(super::presentation::Observed {
            generation: self.generation,
            value: self
                .state
                .ui_review(scope, id, revision, action)
                .map_err(DurableError::Scheduler)?,
        })
    }
    /// Lab-only mutation after a trusted host's explicit confirmation.
    /// Neither the review nor this method authenticates the host.
    pub async fn ui_apply_review(
        &mut self,
        scope: &Scope,
        review: &super::presentation::Observed<super::presentation::ActionReview>,
        confirmed: bool,
    ) -> Result<(), DurableError> {
        use super::presentation::UiAction;
        self.healthy()?;
        if !confirmed {
            return Err(DurableError::Scheduler(Error::Denied));
        }
        if review.generation != self.generation {
            return Err(DurableError::Scheduler(Error::Stale));
        }
        let a = &review.value;
        if self
            .state
            .ui_review(scope, &a.job, a.revision, a.action.clone())
            .map_err(DurableError::Scheduler)?
            != *a
        {
            return Err(DurableError::Scheduler(Error::Stale));
        }
        match &a.action {
            UiAction::Pause => self.pause(scope, &a.job, true).await,
            UiAction::Resume => self.pause(scope, &a.job, false).await,
            UiAction::RequestCancel { due_ms } => self.cancel(scope, &a.job, *due_ms).await,
        }
    }
    pub fn state(&self, scope: &Scope, job: &str, due: u64) -> Result<State, DurableError> {
        self.healthy()?;
        self.state
            .state(scope, job, due)
            .map_err(DurableError::Scheduler)
    }
    pub fn ready(&self, scope: &Scope) -> Result<Vec<(String, u64)>, DurableError> {
        self.healthy()?;
        self.state.ready(scope).map_err(DurableError::Scheduler)
    }
    pub fn next_wakeup(&self, scope: &Scope) -> Result<Option<u64>, DurableError> {
        self.healthy()?;
        self.state
            .next_wakeup(scope)
            .map_err(DurableError::Scheduler)
    }
    pub async fn register(&mut self, scope: &Scope, job: Job) -> Result<(), DurableError> {
        self.transition(Operation::Register, |q| q.register(scope, job))
            .await
    }
    pub fn preview_replacement(
        &self,
        scope: &Scope,
        old: &str,
        expected: Revision,
        new: &Job,
    ) -> Result<ReplacementPreview, DurableError> {
        self.healthy()?;
        self.state
            .preview_replacement(scope, old, expected, new)
            .map_err(DurableError::Scheduler)
    }
    /// One registration transaction retires the old pending occurrences
    /// and records the explicit predecessor in the checkpoint.
    pub async fn replace_pending(
        &mut self,
        scope: &Scope,
        old: &str,
        expected: Revision,
        new: Job,
    ) -> Result<ReplacementPreview, DurableError> {
        self.transition(Operation::ReplacePending, |q| {
            q.replace_pending(scope, old, expected, new)
        })
        .await
    }
    pub fn timeline(&self, scope: &Scope, id: &str) -> Result<TimelineInfo, DurableError> {
        self.healthy()?;
        self.state
            .timeline(scope, id)
            .map_err(DurableError::Scheduler)
    }
    #[cfg(feature = "scheduler-lab-calendar")]
    pub async fn register_calendar(
        &mut self,
        scope: &Scope,
        job: Job,
        draft: CalendarDraft,
        missed: super::Missed,
    ) -> Result<(), DurableError> {
        self.transition(Operation::RegisterCalendar, |q| {
            q.register_calendar(scope, job, draft, missed)
        })
        .await
    }
    #[cfg(feature = "scheduler-lab-calendar")]
    pub async fn replace_calendar(
        &mut self,
        scope: &Scope,
        old: &str,
        expected: Revision,
        job: Job,
        draft: CalendarDraft,
        missed: super::Missed,
    ) -> Result<ReplacementPreview, DurableError> {
        self.transition(Operation::ReplaceCalendar, |q| {
            q.replace_calendar(scope, old, expected, job, draft, missed)
        })
        .await
    }
    #[cfg(feature = "scheduler-lab-calendar")]
    pub async fn extend_horizon(
        &mut self,
        scope: &Scope,
        id: &str,
        expected: Revision,
        expected_through: u64,
        through: u64,
    ) -> Result<HorizonUpdate, DurableError> {
        self.transition(Operation::ExtendHorizon, |q| {
            q.extend_horizon(scope, id, expected, expected_through, through)
        })
        .await
    }
    #[cfg(feature = "scheduler-lab-calendar")]
    pub fn renewal_plan(
        &self,
        scope: &Scope,
        policy: super::maintenance::RenewalPolicy,
    ) -> Result<super::maintenance::PlannedRenewal, DurableError> {
        self.healthy()?;
        Ok(super::maintenance::PlannedRenewal {
            generation: self.generation,
            plan: self
                .state
                .renewal_plan(scope, policy)
                .map_err(DurableError::Scheduler)?,
        })
    }
    #[cfg(feature = "scheduler-lab-calendar")]
    pub async fn renew_selected(
        &mut self,
        scope: &Scope,
        generation: u64,
        policy: super::maintenance::RenewalPolicy,
        selected: &super::maintenance::RenewalCandidate,
    ) -> Result<HorizonUpdate, DurableError> {
        self.healthy()?;
        if generation != self.generation {
            return Err(DurableError::Scheduler(Error::Stale));
        }
        self.transition(Operation::ExtendHorizon, |q| {
            q.renew_selected(scope, policy, selected)
        })
        .await
    }
    pub async fn recover_missed(
        &mut self,
        scope: &Scope,
        id: &str,
        expected: Revision,
        request: ManualRecovery,
    ) -> Result<Lineage, DurableError> {
        self.transition(Operation::RecoverMissed, |q| {
            q.recover_missed(scope, id, expected, request)
        })
        .await
    }
    pub fn shared_info(&self, scope: &Scope) -> Result<SharedInfo, DurableError> {
        self.healthy()?;
        self.state
            .shared_info(scope)
            .map_err(DurableError::Scheduler)
    }
    pub fn coordinator_plan(
        &self,
        scope: &Scope,
        input: &Inventory,
    ) -> Result<Planned, DurableError> {
        self.healthy()?;
        Ok(Planned {
            generation: self.generation,
            plan: self
                .state
                .coordinator_plan(scope, input)
                .map_err(DurableError::Scheduler)?,
        })
    }
    pub async fn enable_coordinator(
        &mut self,
        scope: &Scope,
        budget: Budget,
    ) -> Result<(), DurableError> {
        self.transition(Operation::EnableCoordinator, |q| {
            q.enable_coordinator(scope, budget)
        })
        .await
    }
    pub async fn drain(&mut self, scope: &Scope) -> Result<(), DurableError> {
        self.transition(Operation::Drain, |q| q.drain(scope)).await
    }
    pub async fn resume_coordinator(&mut self, scope: &Scope) -> Result<(), DurableError> {
        self.transition(Operation::ResumeCoordinator, |q| {
            q.resume_coordinator(scope)
        })
        .await
    }
    pub async fn worker_lost(&mut self, scope: &Scope, f: &Fence) -> Result<(), DurableError> {
        self.transition(Operation::WorkerLost, |q| q.worker_lost(scope, f))
            .await
    }
    pub async fn claim_selected(
        &mut self,
        scope: &Scope,
        generation: u64,
        selected: &ClaimRequest,
        input: &Inventory,
    ) -> Result<Fence, DurableError> {
        self.healthy()?;
        if generation != self.generation {
            return Err(DurableError::Scheduler(Error::Stale));
        }
        self.transition(Operation::ClaimSelected, |q| {
            q.claim_selected(scope, selected, input)
        })
        .await
    }
    pub fn control_info(&self, scope: &Scope, id: &str) -> Result<ControlInfo, DurableError> {
        self.healthy()?;
        self.state
            .control_info(scope, id)
            .map_err(DurableError::Scheduler)
    }
    pub fn heartbeat_due(&self, scope: &Scope, f: &Fence) -> Result<u64, DurableError> {
        self.healthy()?;
        self.state
            .heartbeat_due(scope, f)
            .map_err(DurableError::Scheduler)
    }
    pub async fn enable_control(
        &mut self,
        scope: &Scope,
        id: &str,
        revision: Revision,
        budget: Budget,
    ) -> Result<(), DurableError> {
        self.transition(Operation::EnableControl, |q| {
            q.enable_control(scope, id, revision, budget)
        })
        .await
    }
    pub async fn add_grant_ref(
        &mut self,
        scope: &Scope,
        id: &str,
        g: GrantRef,
    ) -> Result<(), DurableError> {
        self.transition(Operation::AddGrantRef, |q| q.add_grant_ref(scope, id, g))
            .await
    }
    pub async fn revoke_grant_ref(
        &mut self,
        scope: &Scope,
        id: &str,
        grant: &str,
    ) -> Result<(), DurableError> {
        self.transition(Operation::RevokeGrantRef, |q| {
            q.revoke_grant_ref(scope, id, grant)
        })
        .await
    }
    pub async fn controlled_claim(
        &mut self,
        scope: &Scope,
        request: ClaimRequest,
    ) -> Result<Fence, DurableError> {
        self.transition(Operation::ControlledClaim, |q| {
            q.controlled_claim(scope, request)
        })
        .await
    }
    pub async fn observe_control(
        &mut self,
        scope: &Scope,
        f: &Fence,
        clock: &ClockSample,
    ) -> Result<State, DurableError> {
        self.transition(Operation::ObserveControl, |q| {
            q.observe_control(scope, f, clock)
        })
        .await
    }
    pub async fn controlled_start(
        &mut self,
        scope: &Scope,
        f: &Fence,
        clock: &ClockSample,
        evidence: LiveEvidence,
    ) -> Result<(), DurableError> {
        self.transition(Operation::ControlledStart, |q| {
            q.controlled_start(scope, f, clock, evidence)
        })
        .await
    }
    #[cfg(feature = "scheduler-lab-operator")]
    async fn controlled_local_liveness(
        &mut self,
        scope: &Scope,
        f: &Fence,
        clock: &ClockSample,
        evidence: LiveEvidence,
        cap: u64,
    ) -> Result<(), DurableError> {
        self.transition(Operation::ControlledHeartbeat, |q| {
            q.controlled_local_liveness(scope, f, clock, evidence, cap)
        })
        .await
    }
    pub async fn controlled_heartbeat(
        &mut self,
        scope: &Scope,
        f: &Fence,
        clock: &ClockSample,
        evidence: LiveEvidence,
        usage: TokenUsage,
    ) -> Result<(), DurableError> {
        self.transition(Operation::ControlledHeartbeat, |q| {
            q.controlled_heartbeat(scope, f, clock, evidence, usage)
        })
        .await
    }
    pub async fn controlled_reject(
        &mut self,
        scope: &Scope,
        f: &Fence,
        clock: &ClockSample,
        released: bool,
        no_dispatch: bool,
        jitter_ms: u64,
    ) -> Result<(), DurableError> {
        self.transition(Operation::ControlledReject, |q| {
            q.controlled_reject(scope, f, clock, released, no_dispatch, jitter_ms)
        })
        .await
    }
    pub async fn controlled_reconcile(
        &mut self,
        scope: &Scope,
        f: &Fence,
        outcome: Outcome,
        released: bool,
    ) -> Result<(), DurableError> {
        self.transition(Operation::ControlledReconcile, |q| {
            q.controlled_reconcile(scope, f, outcome, released)
        })
        .await
    }
    pub async fn advance(&mut self, now: u64) -> Result<(), DurableError> {
        self.transition(Operation::Advance, |q| q.advance(now))
            .await
    }
    pub async fn pause(
        &mut self,
        scope: &Scope,
        job: &str,
        paused: bool,
    ) -> Result<(), DurableError> {
        self.transition(Operation::Pause, |q| q.pause(scope, job, paused))
            .await
    }
    pub async fn claim(
        &mut self,
        scope: &Scope,
        job: &str,
        due: u64,
        worker: &str,
        lease_ms: u64,
        auth: &Authorization,
    ) -> Result<Lease, DurableError> {
        self.transition(Operation::Claim, |q| {
            q.claim(scope, job, due, worker, lease_ms, auth)
        })
        .await
    }
    pub async fn start(
        &mut self,
        scope: &Scope,
        lease: &Lease,
        auth: &Authorization,
    ) -> Result<(), DurableError> {
        self.transition(Operation::Start, |q| q.start(scope, lease, auth))
            .await
    }
    pub async fn renew(
        &mut self,
        scope: &Scope,
        lease: &Lease,
        lease_ms: u64,
        auth: &Authorization,
    ) -> Result<(), DurableError> {
        self.transition(Operation::Renew, |q| q.renew(scope, lease, lease_ms, auth))
            .await
    }
    pub async fn reject_before_dispatch(
        &mut self,
        scope: &Scope,
        lease: &Lease,
    ) -> Result<(), DurableError> {
        self.transition(Operation::RejectBeforeDispatch, |q| {
            q.reject_before_dispatch(scope, lease)
        })
        .await
    }
    pub async fn cancel(&mut self, scope: &Scope, job: &str, due: u64) -> Result<(), DurableError> {
        self.transition(Operation::Cancel, |q| q.cancel(scope, job, due))
            .await
    }
    pub async fn reconcile(
        &mut self,
        scope: &Scope,
        lease: &Lease,
        outcome: Outcome,
        released: bool,
    ) -> Result<(), DurableError> {
        self.transition(Operation::Reconcile, |q| {
            q.reconcile(scope, lease, outcome, released)
        })
        .await
    }
    /// Recovery needs the exact retained lease even when the previous host
    /// died before returning it. Scope and release evidence are host inputs.
    pub fn uncertain_leases(&self, scope: &Scope) -> Result<Vec<Lease>, DurableError> {
        self.healthy()?;
        self.state.check(scope).map_err(DurableError::Scheduler)?;
        Ok(self
            .state
            .jobs
            .values()
            .flat_map(|e| e.records.values())
            .filter(|r| r.state == State::Unknown)
            .filter_map(|r| r.lease.clone())
            .collect())
    }
}
