//! Isolated F16 execution control. Inputs are trusted host observations,
//! not credentials, model proposals, authenticated workers or real grants.
//! No I/O, timer, provider dispatch, tool execution, or financial action.
use super::{Authorization, Error, Job, Lease, Outcome, Scheduler, State, Target, id_ok};
use crate::Revision;
use ai_tool_broker::Scope;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const HEARTBEAT_MS: u64 = 5_000;
pub const LEASE_MS: u64 = 20_000;
pub const MAX_GRANTS: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Budget {
    pub total_tokens: u64,
    pub total_runtime_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GrantRef {
    pub id: String,
    pub due_ms: u64,
    pub revision: Revision,
    pub policy: Revision,
    pub target: Target,
    pub valid_from_ms: u64,
    pub valid_until_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct GrantRecord {
    reference: GrantRef,
    revoked: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum CostEvidence {
    LocalNoExtra,
    SubscriptionNoExtra,
    Billable,
    Unknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Effect {
    ModelOnly,
    ReadOnly,
    ExternalWrite,
    Destructive,
    Unknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct LiveEvidence {
    pub account_valid: bool,
    pub broker_valid: bool,
    pub cost: CostEvidence,
    pub effect: Effect,
    pub interactive_waiting: bool,
}
impl LiveEvidence {
    pub(super) fn permits(self, target: &Target) -> bool {
        self.account_valid
            && self.broker_valid
            && matches!(self.effect, Effect::ModelOnly | Effect::ReadOnly)
            && matches!(
                (target, self.cost),
                (Target::Local { .. }, CostEvidence::LocalNoExtra)
                    | (Target::Provider { .. }, CostEvidence::SubscriptionNoExtra)
            )
    }
}
/// Host monotonic epoch; elapsed is meaningful only within this exact session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ClockSample {
    pub session: String,
    pub monotonic_ms: u64,
    pub wall_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fence {
    pub lease: Lease,
    pub epoch: u64,
    pub grant: String,
    pub session: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Active {
    fence: Fence,
    last_mono: u64,
    heartbeat_until: u64,
    runtime_until: Option<u64>,
    tokens: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Control {
    budget: Budget,
    charged_tokens: u64,
    charged_runtime_ms: u64,
    epoch: u64,
    grants: BTreeMap<String, GrantRecord>,
    active: Option<Active>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlInfo {
    pub budget: Budget,
    pub charged_tokens: u64,
    pub charged_runtime_ms: u64,
    pub epoch: u64,
    pub active: Option<Fence>,
    pub grants: Vec<(GrantRef, bool)>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ClaimRequest {
    pub job: String,
    pub due_ms: u64,
    pub worker: String,
    pub grant: String,
    pub clock: ClockSample,
    pub evidence: LiveEvidence,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum TokenUsage {
    Known(u64),
    Unknown,
}

impl Control {
    fn new(budget: Budget, job: &Job) -> Result<Self, Error> {
        if budget.total_tokens < job.max_tokens
            || budget.total_runtime_ms < job.max_runtime_ms
            || job.max_attempts > 3
        {
            return Err(Error::Invalid);
        }
        Ok(Self {
            budget,
            charged_tokens: 0,
            charged_runtime_ms: 0,
            epoch: 0,
            grants: BTreeMap::new(),
            active: None,
        })
    }
    pub(super) fn remaining(&self, job: &Job) -> bool {
        self.charged_tokens
            .checked_add(job.max_tokens)
            .is_some_and(|v| v <= self.budget.total_tokens)
            && self
                .charged_runtime_ms
                .checked_add(job.max_runtime_ms)
                .is_some_and(|v| v <= self.budget.total_runtime_ms)
    }
    pub(super) fn grant(&self, id: &str, due: u64, now: u64) -> Result<&GrantRef, Error> {
        let g = self.grants.get(id).ok_or(Error::Denied)?;
        if g.revoked
            || g.reference.due_ms != due
            || now < g.reference.valid_from_ms
            || now >= g.reference.valid_until_ms
        {
            return Err(Error::Denied);
        }
        Ok(&g.reference)
    }
    #[cfg(feature = "scheduler-lab-sqlite")]
    pub(super) fn grant_count(&self) -> usize {
        self.grants.len()
    }
    pub(super) fn charges(&self) -> (u64, u64) {
        (self.charged_tokens, self.charged_runtime_ms)
    }
    pub(super) fn active_fence(&self) -> Option<&Fence> {
        self.active.as_ref().map(|a| &a.fence)
    }
    pub(super) fn active_deadline(&self) -> Option<(u64, u64, Option<u64>)> {
        self.active
            .as_ref()
            .map(|a| (a.last_mono, a.heartbeat_until, a.runtime_until))
    }
    pub(super) fn eligible(&self, job: &Job, due: u64, now: u64) -> bool {
        self.remaining(job)
            && self
                .grants
                .keys()
                .any(|id| self.grant(id, due, now).is_ok())
    }
    pub(super) fn wall_events(&self, now: u64) -> Vec<u64> {
        self.grants
            .values()
            .filter(|g| !g.revoked && g.reference.valid_until_ms > now)
            .flat_map(|g| [g.reference.valid_from_ms, g.reference.valid_until_ms])
            .collect()
    }
    pub(super) fn validate(
        &self,
        job: &Job,
        records: &BTreeMap<u64, super::Record>,
        now: u64,
        clock_blocked: bool,
    ) -> Result<(), Error> {
        Self::new(self.budget, job)?;
        if self.grants.len() > MAX_GRANTS
            || self.charged_tokens > self.budget.total_tokens
            || self.charged_runtime_ms > self.budget.total_runtime_ms
            || self.epoch.checked_mul(job.max_tokens) != Some(self.charged_tokens)
            || self.epoch.checked_mul(job.max_runtime_ms) != Some(self.charged_runtime_ms)
            || records.values().map(|r| u64::from(r.attempt)).sum::<u64>() != self.epoch
        {
            return Err(Error::Invalid);
        }
        for (id, g) in &self.grants {
            let x = &g.reference;
            if id != &x.id || !valid_grant(job, records, x) {
                return Err(Error::Invalid);
            }
        }
        let occupied = records.values().find(|r| r.state.occupies_slot());
        match (&self.active, occupied) {
            (None, None) => Ok(()),
            (Some(a), Some(r)) => {
                let g = self.grants.get(&a.fence.grant).ok_or(Error::Invalid)?;
                if r.lease.as_ref() != Some(&a.fence.lease)
                    || a.fence.epoch != self.epoch
                    || self.epoch == 0
                    || !id_ok(&a.fence.session)
                    || g.reference.due_ms != r.occurrence.due_ms
                    || a.heartbeat_until < a.last_mono
                    || a.tokens > job.max_tokens
                    || (matches!(r.state, State::Claimed | State::Running)
                        && (clock_blocked
                            || g.revoked
                            || now < g.reference.valid_from_ms
                            || now >= g.reference.valid_until_ms))
                    || (r.state == State::Running && a.runtime_until.is_none())
                    || (r.state == State::Claimed && a.runtime_until.is_some())
                {
                    return Err(Error::Invalid);
                }
                Ok(())
            }
            _ => Err(Error::Invalid),
        }
    }
    #[cfg(feature = "scheduler-lab-sqlite")]
    pub(super) fn can_evolve(&self, next: &Self) -> bool {
        self.budget == next.budget
            && next.epoch >= self.epoch
            && next.epoch - self.epoch <= 1
            && self.grants.iter().all(|(id, g)| {
                next.grants
                    .get(id)
                    .is_some_and(|n| g.reference == n.reference && (!g.revoked || n.revoked))
            })
            && (next.epoch != self.epoch
                || match (&self.active, &next.active) {
                    (None, None) | (Some(_), None) => true,
                    (Some(a), Some(b)) => {
                        a.fence == b.fence
                            && b.last_mono >= a.last_mono
                            && b.tokens >= a.tokens
                            && match (a.runtime_until, b.runtime_until) {
                                (None, _) => true,
                                (Some(x), Some(y)) => x == y,
                                _ => false,
                            }
                    }
                    _ => false,
                })
    }
}
fn valid_grant(job: &Job, records: &BTreeMap<u64, super::Record>, g: &GrantRef) -> bool {
    id_ok(&g.id)
        && records.contains_key(&g.due_ms)
        && g.revision == job.revision
        && g.policy == job.policy
        && g.target == job.target
        && g.valid_from_ms < g.valid_until_ms
        && g.valid_until_ms <= job.expires_ms
}
fn authorization(scope: &Scope, job: &Job, g: &GrantRef) -> Authorization {
    Authorization {
        scope: scope.clone(),
        job: job.id.clone(),
        revision: g.revision,
        policy: g.policy,
        target: g.target.clone(),
        preapproved: true,
        valid_until_ms: g.valid_until_ms,
    }
}

impl Scheduler {
    pub(super) fn quarantine_controlled(&mut self) {
        for e in self.jobs.values_mut().filter(|e| e.control.is_some()) {
            for r in e.records.values_mut().filter(|r| r.state.occupies_slot()) {
                r.state = State::Unknown;
            }
        }
    }
    pub(super) fn refresh_control(&mut self) {
        for e in self.jobs.values_mut() {
            let Some(c) = &e.control else { continue };
            let Some(a) = &c.active else { continue };
            if c.grant(&a.fence.grant, a.fence.lease.due_ms, self.now)
                .is_err()
            {
                if let Some(r) = e.records.get_mut(&a.fence.lease.due_ms) {
                    if matches!(r.state, State::Claimed | State::Running) {
                        r.state = State::CancelRequested;
                    }
                }
            }
        }
    }

    /// Opt in before any attempt. No disabling or budget reset.
    pub fn enable_control(
        &mut self,
        scope: &Scope,
        id: &str,
        revision: Revision,
        budget: Budget,
    ) -> Result<(), Error> {
        self.check(scope)?;
        if self.clock_blocked {
            return Err(Error::Clock);
        }
        if self.has_successor(id) {
            return Err(Error::State);
        }
        let e = self.jobs.get_mut(id).ok_or(Error::Missing)?;
        if e.job.revision != revision {
            return Err(Error::Stale);
        }
        if e.control.is_some()
            || e.records
                .values()
                .any(|r| r.attempt != 0 || r.state.occupies_slot())
        {
            return Err(Error::State);
        }
        e.control = Some(Control::new(budget, &e.job)?);
        Ok(())
    }
    /// Trusted host records a non-secret reference to its preapproval.
    /// This does not create an authentic grant or authenticate that host.
    pub fn add_grant_ref(&mut self, scope: &Scope, id: &str, g: GrantRef) -> Result<(), Error> {
        self.check(scope)?;
        if self.clock_blocked {
            return Err(Error::Clock);
        }
        let e = self.jobs.get_mut(id).ok_or(Error::Missing)?;
        if !valid_grant(&e.job, &e.records, &g) || g.valid_until_ms <= self.now {
            return Err(Error::Invalid);
        }
        if e.records
            .get(&g.due_ms)
            .is_none_or(|r| r.state != State::Pending)
        {
            return Err(Error::State);
        }
        let c = e.control.as_mut().ok_or(Error::State)?;
        if c.grants.contains_key(&g.id) {
            return Err(Error::Duplicate);
        }
        if c.grants.len() >= MAX_GRANTS {
            return Err(Error::Limit);
        }
        c.grants.insert(
            g.id.clone(),
            GrantRecord {
                reference: g,
                revoked: false,
            },
        );
        Ok(())
    }
    pub fn revoke_grant_ref(&mut self, scope: &Scope, id: &str, grant: &str) -> Result<(), Error> {
        self.check(scope)?;
        let c = self
            .jobs
            .get_mut(id)
            .ok_or(Error::Missing)?
            .control
            .as_mut()
            .ok_or(Error::State)?;
        c.grants.get_mut(grant).ok_or(Error::Missing)?.revoked = true;
        self.refresh_control();
        Ok(())
    }
    pub fn control_info(&self, scope: &Scope, id: &str) -> Result<ControlInfo, Error> {
        self.check(scope)?;
        let c = self
            .jobs
            .get(id)
            .ok_or(Error::Missing)?
            .control
            .as_ref()
            .ok_or(Error::State)?;
        Ok(ControlInfo {
            budget: c.budget,
            charged_tokens: c.charged_tokens,
            charged_runtime_ms: c.charged_runtime_ms,
            epoch: c.epoch,
            active: c.active.as_ref().map(|a| a.fence.clone()),
            grants: c
                .grants
                .values()
                .map(|g| (g.reference.clone(), g.revoked))
                .collect(),
        })
    }
    /// Claim charges the full per-attempt reservation, even when dispatch
    /// never happens. This conservative ledger cannot overspend or refund
    /// uncertain usage; it is not a measurement of actual consumption.
    pub fn controlled_claim(
        &mut self,
        scope: &Scope,
        request: ClaimRequest,
    ) -> Result<Fence, Error> {
        self.check(scope)?;
        if self.shared.is_some() {
            return Err(Error::Denied);
        }
        self.controlled_claim_inner(scope, request)
    }
    pub(super) fn controlled_claim_inner(
        &mut self,
        scope: &Scope,
        request: ClaimRequest,
    ) -> Result<Fence, Error> {
        self.check(scope)?;
        if !id_ok(&request.clock.session) {
            return Err(Error::Invalid);
        }
        self.advance(request.clock.wall_ms)?;
        let e = self.jobs.get(&request.job).ok_or(Error::Missing)?;
        let c = e.control.as_ref().ok_or(Error::State)?;
        if !request.evidence.permits(&e.job.target) || request.evidence.interactive_waiting {
            return Err(Error::Denied);
        }
        if self.shared.as_ref().is_some_and(|p| p.draining) {
            return Err(Error::State);
        }
        if !self.shared_allows(&e.job) {
            return Err(Error::Limit);
        }
        if !c.remaining(&e.job) {
            return Err(Error::Limit);
        }
        if c.active.is_some() {
            return Err(Error::State);
        }
        let g = c.grant(&request.grant, request.due_ms, self.now)?;
        let auth = authorization(scope, &e.job, g);
        let epoch = c.epoch.checked_add(1).ok_or(Error::Limit)?;
        let tokens = c
            .charged_tokens
            .checked_add(e.job.max_tokens)
            .ok_or(Error::Limit)?;
        let runtime = c
            .charged_runtime_ms
            .checked_add(e.job.max_runtime_ms)
            .ok_or(Error::Limit)?;
        let heartbeat_until = request
            .clock
            .monotonic_ms
            .checked_add(LEASE_MS)
            .ok_or(Error::Clock)?;
        let lease = self.claim_inner(
            scope,
            &request.job,
            request.due_ms,
            &request.worker,
            LEASE_MS,
            &auth,
        )?;
        let fence = Fence {
            lease,
            epoch,
            grant: request.grant,
            session: request.clock.session,
        };
        let c = self
            .jobs
            .get_mut(&request.job)
            .and_then(|e| e.control.as_mut())
            .ok_or(Error::State)?;
        c.epoch = epoch;
        c.charged_tokens = tokens;
        c.charged_runtime_ms = runtime;
        c.active = Some(Active {
            fence: fence.clone(),
            last_mono: request.clock.monotonic_ms,
            heartbeat_until,
            runtime_until: None,
            tokens: 0,
        });
        Ok(fence)
    }
    pub(super) fn exact_fence(&self, f: &Fence) -> Result<(), Error> {
        let c = self
            .jobs
            .get(&f.lease.job)
            .ok_or(Error::Missing)?
            .control
            .as_ref()
            .ok_or(Error::State)?;
        if c.active.as_ref().is_none_or(|a| a.fence != *f) {
            return Err(Error::Stale);
        }
        Ok(())
    }
    fn request_cancel(&mut self, f: &Fence) {
        if let Some(r) = self
            .jobs
            .get_mut(&f.lease.job)
            .and_then(|e| e.records.get_mut(&f.lease.due_ms))
        {
            if matches!(r.state, State::Claimed | State::Running) {
                r.state = State::CancelRequested;
            }
        }
    }
    /// Exact fence, wall refresh and monotonic observation. Wrong session or
    /// backwards elapsed quarantines, never releases. A timed-out heartbeat
    /// likewise requires physical release evidence.
    pub fn observe_control(
        &mut self,
        scope: &Scope,
        f: &Fence,
        clock: &ClockSample,
    ) -> Result<State, Error> {
        self.check(scope)?;
        self.exact_fence(f)?;
        self.advance(clock.wall_ms)?;
        let e = self.jobs.get_mut(&f.lease.job).ok_or(Error::Missing)?;
        let a = e
            .control
            .as_mut()
            .and_then(|c| c.active.as_mut())
            .ok_or(Error::State)?;
        let r = e.records.get_mut(&f.lease.due_ms).ok_or(Error::Missing)?;
        if clock.session != f.session || clock.monotonic_ms < a.last_mono {
            r.state = State::Unknown;
            return Err(Error::Clock);
        }
        if r.state == State::Unknown {
            return Ok(State::Unknown);
        }
        if clock.monotonic_ms >= a.heartbeat_until {
            r.state = State::Unknown;
            return Ok(State::Unknown);
        }
        a.last_mono = clock.monotonic_ms;
        if a.runtime_until.is_some_and(|t| clock.monotonic_ms >= t)
            && matches!(r.state, State::Running | State::Claimed)
        {
            r.state = State::CancelRequested;
        }
        Ok(r.state)
    }
    fn fresh_auth(
        &self,
        scope: &Scope,
        f: &Fence,
        evidence: LiveEvidence,
    ) -> Result<Authorization, Error> {
        let e = self.jobs.get(&f.lease.job).ok_or(Error::Missing)?;
        if !evidence.permits(&e.job.target) {
            return Err(Error::Denied);
        }
        let g =
            e.control
                .as_ref()
                .ok_or(Error::State)?
                .grant(&f.grant, f.lease.due_ms, self.now)?;
        Ok(authorization(scope, &e.job, g))
    }
    pub fn controlled_start(
        &mut self,
        scope: &Scope,
        f: &Fence,
        clock: &ClockSample,
        evidence: LiveEvidence,
    ) -> Result<(), Error> {
        if self.observe_control(scope, f, clock)? != State::Claimed {
            return Err(Error::State);
        }
        if self.shared.as_ref().is_some_and(|p| p.draining) {
            self.request_cancel(f);
            return Err(Error::State);
        }
        let auth = match self.fresh_auth(scope, f, evidence) {
            Ok(a) => a,
            Err(e) => {
                self.request_cancel(f);
                return Err(e);
            }
        };
        if evidence.interactive_waiting {
            self.request_cancel(f);
            return Err(Error::Denied);
        }
        let max = self
            .jobs
            .get(&f.lease.job)
            .ok_or(Error::Missing)?
            .job
            .max_runtime_ms;
        let deadline = clock.monotonic_ms.checked_add(max).ok_or(Error::Clock)?;
        self.start_inner(scope, &f.lease, &auth)?;
        let a = self
            .jobs
            .get_mut(&f.lease.job)
            .and_then(|e| e.control.as_mut())
            .and_then(|c| c.active.as_mut())
            .ok_or(Error::State)?;
        a.runtime_until = Some(deadline);
        Ok(())
    }
    /// Revalidate live permission/cost and report cumulative trusted tokens.
    /// Unknown or over-limit usage requests cancellation, never frees a slot.
    pub fn controlled_heartbeat(
        &mut self,
        scope: &Scope,
        f: &Fence,
        clock: &ClockSample,
        evidence: LiveEvidence,
        usage: TokenUsage,
    ) -> Result<(), Error> {
        let state = self.observe_control(scope, f, clock)?;
        if !matches!(state, State::Claimed | State::Running) {
            return Err(Error::State);
        }
        let auth = match self.fresh_auth(scope, f, evidence) {
            Ok(a) => a,
            Err(e) => {
                self.request_cancel(f);
                return Err(e);
            }
        };
        let e = self.jobs.get(&f.lease.job).ok_or(Error::Missing)?;
        let a = e
            .control
            .as_ref()
            .and_then(|c| c.active.as_ref())
            .ok_or(Error::State)?;
        let valid = match usage {
            TokenUsage::Known(n)
                if n >= a.tokens
                    && n <= e.job.max_tokens
                    && (state == State::Running || n == 0) =>
            {
                Some(n)
            }
            _ => None,
        };
        let Some(tokens) = valid else {
            self.request_cancel(f);
            return Err(Error::Limit);
        };
        let deadline = clock
            .monotonic_ms
            .checked_add(LEASE_MS)
            .ok_or(Error::Clock)?;
        self.renew_inner(scope, &f.lease, LEASE_MS, &auth)?;
        let a = self
            .jobs
            .get_mut(&f.lease.job)
            .and_then(|e| e.control.as_mut())
            .and_then(|c| c.active.as_mut())
            .ok_or(Error::State)?;
        a.tokens = tokens;
        a.heartbeat_until = deadline;
        Ok(())
    }
    /// Local pinned runtime: full reservation charged before Start.
    /// Liveness is NOT measured usage. Never available to providers.
    #[cfg(feature = "scheduler-lab-operator")]
    pub(super) fn controlled_local_liveness(
        &mut self,
        scope: &Scope,
        f: &Fence,
        clock: &ClockSample,
        evidence: LiveEvidence,
        cap: u64,
    ) -> Result<(), Error> {
        if self.observe_control(scope, f, clock)? != State::Running {
            return Err(Error::State);
        }
        let e = self.jobs.get(&f.lease.job).ok_or(Error::Missing)?;
        if self.shared.is_some()
            || !matches!(e.job.target, Target::Local { .. })
            || e.job.cost.is_some()
            || cap == 0
            || cap > e.job.max_tokens
            || evidence.effect != Effect::ModelOnly
            || evidence.interactive_waiting
        {
            self.request_cancel(f);
            return Err(Error::Denied);
        }
        let auth = match self.fresh_auth(scope, f, evidence) {
            Ok(a) => a,
            Err(err) => {
                self.request_cancel(f);
                return Err(err);
            }
        };
        let deadline = clock
            .monotonic_ms
            .checked_add(LEASE_MS)
            .ok_or(Error::Clock)?;
        self.renew_inner(scope, &f.lease, LEASE_MS, &auth)?;
        let a = self
            .jobs
            .get_mut(&f.lease.job)
            .and_then(|e| e.control.as_mut())
            .and_then(|c| c.active.as_mut())
            .ok_or(Error::State)?;
        a.heartbeat_until = deadline;
        Ok(())
    }
    /// Relative monotonic timer hint for this host session, not a timer.
    pub fn heartbeat_due(&self, scope: &Scope, f: &Fence) -> Result<u64, Error> {
        self.check(scope)?;
        self.exact_fence(f)?;
        let e = self.jobs.get(&f.lease.job).ok_or(Error::Missing)?;
        let a = e
            .control
            .as_ref()
            .and_then(|c| c.active.as_ref())
            .ok_or(Error::State)?;
        if !e
            .records
            .get(&f.lease.due_ms)
            .is_some_and(|r| matches!(r.state, State::Claimed | State::Running))
        {
            return Err(Error::State);
        }
        let due = a
            .heartbeat_until
            .saturating_sub(LEASE_MS)
            .saturating_add(HEARTBEAT_MS);
        Ok(a.runtime_until.map_or(due, |t| t.min(due)))
    }

    /// Only confirmed no-dispatch AND release may retry. The caller supplies
    /// bounded jitter; exponential backoff stays inside the original window.
    /// Reservation remains charged. Running/Unknown never automatically retry.
    pub fn controlled_reject(
        &mut self,
        scope: &Scope,
        f: &Fence,
        clock: &ClockSample,
        released: bool,
        no_dispatch: bool,
        jitter_ms: u64,
    ) -> Result<(), Error> {
        self.check(scope)?;
        self.exact_fence(f)?;
        if !released || !no_dispatch {
            return Err(Error::Denied);
        }
        if self.observe_control(scope, f, clock)? != State::Claimed {
            return Err(Error::State);
        }
        let e = self.jobs.get_mut(&f.lease.job).ok_or(Error::Missing)?;
        let c = e.control.as_mut().ok_or(Error::State)?;
        let r = e.records.get_mut(&f.lease.due_ms).ok_or(Error::Missing)?;
        let base = e
            .job
            .retry_delay_ms
            .checked_mul(
                1_u64
                    .checked_shl(r.attempt.saturating_sub(1))
                    .ok_or(Error::Invalid)?,
            )
            .ok_or(Error::Invalid)?;
        if jitter_ms > base {
            return Err(Error::Invalid);
        }
        let retry = self
            .now
            .checked_add(base)
            .and_then(|n| n.checked_add(jitter_ms))
            .ok_or(Error::Invalid)?;
        r.retry_at = retry;
        r.state = if r.attempt < e.job.max_attempts
            && retry <= r.occurrence.latest_start_ms
            && retry < e.job.expires_ms
            && c.remaining(&e.job)
        {
            State::Pending
        } else {
            State::Failed
        };
        r.lease = None;
        c.active = None;
        Ok(())
    }
    /// Release is an explicit trusted host assertion, not a proven physical
    /// fence. Even after restart, the old exact token is needed to reconcile.
    pub fn controlled_reconcile(
        &mut self,
        scope: &Scope,
        f: &Fence,
        outcome: Outcome,
        released: bool,
    ) -> Result<(), Error> {
        self.check(scope)?;
        self.exact_fence(f)?;
        self.reconcile_inner(scope, &f.lease, outcome, released)?;
        let c = self
            .jobs
            .get_mut(&f.lease.job)
            .and_then(|e| e.control.as_mut())
            .ok_or(Error::State)?;
        c.active = None;
        Ok(())
    }
}
