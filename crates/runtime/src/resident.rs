//! F02 resident runner admission and lifecycle, single trusted host.
//! No process, hardware, network, OS identity, CAS lease or durable I/O.
//! Capacity and physical observations must be supplied by a trusted adapter.
use super::BackendRequest;
use std::collections::{BTreeMap, VecDeque};

pub type Digest = [u8; 32];
const MAX_RUNNERS: usize = 32;
const MAX_QUEUE: usize = 256;
const MAX_DEVICES: usize = 16;
const MAX_DURATION_MS: u64 = 86_400_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Limit,
    Clock,
    Stale,
    State,
    Evidence,
    Capacity,
    Overflow,
}

fn nonzero(d: Digest) -> bool {
    d != [0; 32]
}
fn duration(n: u64) -> bool {
    (1..=MAX_DURATION_MS).contains(&n)
}

/// Exact reuse identity. Isolation scope is an opaque host-owned digest of
/// authorized tenancy/cache boundary. A model hash alone never permits reuse.
/// Configuration includes context, batch, KV, template, adapter and placement
/// parameters; runtime includes binary/version and device/driver identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    pub isolation_scope: Digest,
    pub model: Digest,
    pub runtime: Digest,
    pub configuration: Digest,
    pub backend: BackendRequest,
    /// Dedicated GPU only. Shared iGPU/NPU and distributed routes are
    /// intentionally unsupported until a unified physical pool is verified.
    pub device: Option<Digest>,
}
impl Key {
    fn valid(self) -> bool {
        [
            self.isolation_scope,
            self.model,
            self.runtime,
            self.configuration,
        ]
        .into_iter()
        .all(nonzero)
            && match (self.backend, self.device) {
                (BackendRequest::Cpu, None) => true,
                (BackendRequest::Cuda, Some(id)) => nonzero(id),
                _ => false,
            }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Memory {
    pub ram: u64,
    pub vram: u64,
}
impl Memory {
    fn valid(self, key: Key) -> bool {
        self.ram > 0
            && match key.backend {
                BackendRequest::Cpu => self.vram == 0,
                BackendRequest::Cuda => self.vram > 0,
                BackendRequest::Vulkan => false,
            }
    }
    fn covers(self, measured: Self) -> bool {
        measured.ram <= self.ram && measured.vram <= self.vram
    }
}
/// Total *managed* capacity envelope, not raw free memory or device totals.
/// Host must account for OS reserve, external allocations and uncertainty
/// before supplying it; existing managed reservations are subtracted here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Budget {
    pub evidence: Digest,
    pub observed_ms: u64,
    pub ram: u64,
    pub dedicated_vram: BTreeMap<Digest, u64>,
}
impl Budget {
    fn valid(&self) -> bool {
        nonzero(self.evidence)
            && self.ram > 0
            && self.dedicated_vram.len() <= MAX_DEVICES
            && self
                .dedicated_vram
                .iter()
                .all(|(id, bytes)| nonzero(*id) && *bytes > 0)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    pub max_runners: usize,
    pub max_queue: usize,
    pub budget_max_age_ms: u64,
    pub health_max_age_ms: u64,
    pub age_after_ms: u64,
    pub stop_timeout_ms: u64,
}
impl Policy {
    fn valid(self) -> bool {
        (1..=MAX_RUNNERS).contains(&self.max_runners)
            && (1..=MAX_QUEUE).contains(&self.max_queue)
            && [
                self.budget_max_age_ms,
                self.health_max_age_ms,
                self.age_after_ms,
                self.stop_timeout_ms,
            ]
            .into_iter()
            .all(duration)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    Background,
    Interactive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Request {
    pub key: Key,
    /// Conservative full peak reservation including load, weights, KV,
    /// buffers and generation; not estimated from parameter count here.
    pub memory: Memory,
    pub reservation_evidence: Digest,
    pub priority: Priority,
    pub queue_deadline_ms: u64,
    pub startup_timeout_ms: u64,
    pub lease_ms: u64,
    pub keep_alive_ms: u64,
}
impl Request {
    fn valid(self, now: u64) -> bool {
        self.key.valid()
            && self.memory.valid(self.key)
            && nonzero(self.reservation_evidence)
            && self
                .queue_deadline_ms
                .checked_sub(now)
                .is_some_and(duration)
            && duration(self.startup_timeout_ms)
            && duration(self.lease_ms)
            && self.keep_alive_ms <= MAX_DURATION_MS
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Queued {
    id: u64,
    enqueued_ms: u64,
    request: Request,
}

/// Host instance epoch must be unique across supervisor restarts.
/// IDs are never recycled within a pool. These are correlation handles,
/// not credentials; a restarted pool must reconcile all prior OS processes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunnerId {
    pub epoch: Digest,
    pub id: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lease {
    pub runner: RunnerId,
    pub request_id: u64,
    pub deadline_ms: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Start {
    pub runner: RunnerId,
    pub request_id: u64,
    pub key: Key,
    pub reservation: Memory,
    pub reservation_evidence: Digest,
    pub deadline_ms: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stop {
    pub runner: RunnerId,
    pub attempt: u64,
    pub deadline_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocked {
    BudgetStale,
    Capacity,
    SameKeyBusy,
    AwaitingExit,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dispatch {
    Idle,
    Expired { request_id: u64 },
    Blocked { request_id: u64, reason: Blocked },
    Start(Box<Start>),
    Lease(Lease),
    Stop(Stop),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Starting,
    Idle,
    Busy,
    Stopping,
    Quarantined,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Uncertain {
    StartupExpired,
    LeaseExpired,
    HealthExpired,
    StopExpired,
    ObservationMismatch,
    RuntimeFailure,
}
#[derive(Debug, Clone, Copy)]
enum State {
    Starting {
        request_id: u64,
        deadline_ms: u64,
        lease_ms: u64,
        keep_alive_ms: u64,
    },
    Idle {
        since_ms: u64,
        keep_until_ms: u64,
    },
    Busy {
        lease: Lease,
        keep_alive_ms: u64,
    },
    Stopping {
        stop: Stop,
    },
    Quarantined {
        reason: Uncertain,
    },
}
impl State {
    fn phase(self) -> Phase {
        match self {
            Self::Starting { .. } => Phase::Starting,
            Self::Idle { .. } => Phase::Idle,
            Self::Busy { .. } => Phase::Busy,
            Self::Stopping { .. } => Phase::Stopping,
            Self::Quarantined { .. } => Phase::Quarantined,
        }
    }
}
#[derive(Debug, Clone, Copy)]
struct Runner {
    key: Key,
    reservation: Memory,
    reservation_evidence: Digest,
    state: State,
    last_health_ms: Option<u64>,
    last_health_evidence: Option<Digest>,
    last_health_sequence: u64,
    /// Retained even when a pending or active request becomes uncertain.
    last_request_id: u64,
    uncertain_resources: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunnerView {
    pub runner: RunnerId,
    pub key: Key,
    pub reservation: Memory,
    pub reservation_evidence: Digest,
    pub phase: Phase,
    pub uncertain: Option<Uncertain>,
    /// Remains true through subsequent stop attempts until physical exit.
    pub uncertain_resources: bool,
    pub last_request_id: u64,
    pub last_health_ms: Option<u64>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Health {
    pub runner: RunnerId,
    pub effective_key: Key,
    pub measured: Memory,
    /// Monotonic observation sequence for this exact runner incarnation.
    pub sequence: u64,
    /// Positive adapter evidence for actual readiness/placement and memory.
    pub evidence: Digest,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Exit {
    pub runner: RunnerId,
    /// Host must establish that *all* resources charged to this placement
    /// have been released, including owned descendants and GPU allocations.
    pub resources_released: bool,
    pub evidence: Digest,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ready {
    Granted(Lease),
    BudgetChanged,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Finish {
    Completed,
    FailedClean,
    Ambiguous,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reserved {
    pub ram: u64,
    pub dedicated_vram: BTreeMap<Digest, u64>,
}

pub struct Pool {
    epoch: Digest,
    policy: Policy,
    now: u64,
    budget: Option<Budget>,
    next_id: u64,
    next_request: u64,
    next_stop: u64,
    queue: VecDeque<Queued>,
    runners: BTreeMap<u64, Runner>,
}
impl Pool {
    pub fn new(epoch: Digest, policy: Policy, now: u64) -> Result<Self, Error> {
        if !nonzero(epoch) || !policy.valid() {
            return Err(Error::Invalid);
        }
        Ok(Self {
            epoch,
            policy,
            now,
            budget: None,
            next_id: 0,
            next_request: 0,
            next_stop: 0,
            queue: VecDeque::new(),
            runners: BTreeMap::new(),
        })
    }
    fn handle(&self, id: u64) -> RunnerId {
        RunnerId {
            epoch: self.epoch,
            id,
        }
    }
    fn runner(&self, handle: RunnerId) -> Result<&Runner, Error> {
        if handle.epoch != self.epoch {
            return Err(Error::Stale);
        }
        self.runners.get(&handle.id).ok_or(Error::Stale)
    }
    fn runner_mut(&mut self, handle: RunnerId) -> Result<&mut Runner, Error> {
        if handle.epoch != self.epoch {
            return Err(Error::Stale);
        }
        self.runners.get_mut(&handle.id).ok_or(Error::Stale)
    }
    /// Monotonic host clock; expiry is not a physical resource release.
    pub fn advance(&mut self, now: u64) -> Result<(), Error> {
        if now < self.now {
            return Err(Error::Clock);
        }
        self.now = now;
        for r in self.runners.values_mut() {
            let reason = match r.state {
                State::Starting { deadline_ms, .. } if now >= deadline_ms => {
                    Some(Uncertain::StartupExpired)
                }
                State::Busy { lease, .. } if now >= lease.deadline_ms => {
                    Some(Uncertain::LeaseExpired)
                }
                State::Stopping { stop } if now >= stop.deadline_ms => Some(Uncertain::StopExpired),
                State::Idle { .. } | State::Busy { .. }
                    if r.last_health_ms
                        .is_none_or(|t| now - t > self.policy.health_max_age_ms) =>
                {
                    Some(Uncertain::HealthExpired)
                }
                _ => None,
            };
            if let Some(reason) = reason {
                r.state = State::Quarantined { reason };
                r.uncertain_resources = true;
            }
        }
        Ok(())
    }
    pub fn update_budget(&mut self, now: u64, budget: Budget) -> Result<(), Error> {
        self.advance(now)?;
        if !budget.valid()
            || now
                .checked_sub(budget.observed_ms)
                .is_none_or(|age| age > self.policy.budget_max_age_ms)
        {
            return Err(Error::Evidence);
        }
        if self.budget.as_ref().is_some_and(|old| {
            budget.observed_ms <= old.observed_ms || budget.evidence == old.evidence
        }) {
            return Err(Error::Stale);
        }
        self.budget = Some(budget);
        Ok(())
    }
    fn fresh_budget(&self) -> Option<&Budget> {
        self.budget
            .as_ref()
            .filter(|b| self.now - b.observed_ms <= self.policy.budget_max_age_ms)
    }
    pub fn reserved(&self) -> Result<Reserved, Error> {
        let mut totals = Reserved {
            ram: 0,
            dedicated_vram: BTreeMap::new(),
        };
        for r in self.runners.values() {
            totals.ram = totals
                .ram
                .checked_add(r.reservation.ram)
                .ok_or(Error::Overflow)?;
            if let Some(id) = r.key.device {
                let vram = totals.dedicated_vram.entry(id).or_default();
                *vram = vram
                    .checked_add(r.reservation.vram)
                    .ok_or(Error::Overflow)?;
            }
        }
        Ok(totals)
    }
    fn fits(&self, budget: &Budget, add: Option<(Key, Memory)>) -> Result<bool, Error> {
        let mut totals = self.reserved()?;
        if let Some((key, memory)) = add {
            totals.ram = totals.ram.checked_add(memory.ram).ok_or(Error::Overflow)?;
            if let Some(id) = key.device {
                let vram = totals.dedicated_vram.entry(id).or_default();
                *vram = vram.checked_add(memory.vram).ok_or(Error::Overflow)?;
            }
        }
        Ok(totals.ram <= budget.ram
            && totals
                .dedicated_vram
                .iter()
                .all(|(id, used)| budget.dedicated_vram.get(id).is_some_and(|cap| used <= cap)))
    }
    pub fn views(&self) -> Vec<RunnerView> {
        self.runners
            .iter()
            .map(|(id, r)| RunnerView {
                runner: self.handle(*id),
                key: r.key,
                reservation: r.reservation,
                reservation_evidence: r.reservation_evidence,
                phase: r.state.phase(),
                uncertain: match r.state {
                    State::Quarantined { reason } => Some(reason),
                    _ => None,
                },
                last_request_id: r.last_request_id,
                last_health_ms: r.last_health_ms,
                uncertain_resources: r.uncertain_resources,
            })
            .collect()
    }
    /// Correlation only; the supervisor must additionally verify physical
    /// ownership and authenticated endpoint before dispatching any request.
    pub fn epoch(&self) -> Digest {
        self.epoch
    }
    pub fn check_start(&mut self, now: u64, start: Start) -> Result<(), Error> {
        self.advance(now)?;
        let r = self.runner(start.runner)?;
        match r.state {
            State::Starting {
                request_id,
                deadline_ms,
                ..
            } if request_id == start.request_id
                && deadline_ms == start.deadline_ms
                && r.key == start.key
                && r.reservation == start.reservation
                && r.reservation_evidence == start.reservation_evidence =>
            {
                Ok(())
            }
            _ => Err(Error::Stale),
        }
    }
    pub fn check_lease(&mut self, now: u64, lease: Lease, key: Key) -> Result<(), Error> {
        self.advance(now)?;
        let r = self.runner(lease.runner)?;
        match r.state {
            State::Busy { lease: active, .. } if active == lease && r.key == key => Ok(()),
            _ => Err(Error::Stale),
        }
    }
    pub fn queued(&self) -> usize {
        self.queue.len()
    }
    pub fn enqueue(&mut self, now: u64, request: Request) -> Result<u64, Error> {
        self.advance(now)?;
        if !request.valid(now) {
            return Err(Error::Invalid);
        }
        if self.queue.len() >= self.policy.max_queue {
            return Err(Error::Limit);
        }
        self.next_request = self.next_request.checked_add(1).ok_or(Error::Overflow)?;
        self.queue.push_back(Queued {
            id: self.next_request,
            enqueued_ms: now,
            request,
        });
        Ok(self.next_request)
    }
    pub fn cancel_queued(&mut self, now: u64, request_id: u64) -> Result<(), Error> {
        self.advance(now)?;
        let i = self
            .queue
            .iter()
            .position(|q| q.id == request_id)
            .ok_or(Error::Stale)?;
        self.queue.remove(i).ok_or(Error::State)?;
        Ok(())
    }
    fn selected(&self) -> Option<usize> {
        // Interactive first, but aged background work joins the same
        // FIFO class. Strict head-of-line: do not starve a large request
        // by continuously admitting smaller ones behind it.
        self.queue
            .iter()
            .enumerate()
            .min_by_key(|(_, q)| {
                let urgent = q.request.priority == Priority::Interactive
                    || self.now - q.enqueued_ms >= self.policy.age_after_ms;
                (!urgent, q.enqueued_ms, q.id)
            })
            .map(|(i, _)| i)
    }
    fn make_stop(&mut self, id: u64) -> Result<Stop, Error> {
        let handle = self.handle(id);
        if matches!(self.runner(handle)?.state, State::Stopping { .. }) {
            return Err(Error::State);
        }
        let deadline_ms = self
            .now
            .checked_add(self.policy.stop_timeout_ms)
            .ok_or(Error::Overflow)?;
        self.next_stop = self.next_stop.checked_add(1).ok_or(Error::Overflow)?;
        let stop = Stop {
            runner: handle,
            attempt: self.next_stop,
            deadline_ms,
        };
        let runner = self.runner_mut(handle)?;
        if matches!(runner.state, State::Starting { .. } | State::Busy { .. }) {
            runner.uncertain_resources = true;
        }
        runner.state = State::Stopping { stop };
        Ok(stop)
    }
    fn idle_lru(&self, only_expired: bool, device: Option<Digest>) -> Option<u64> {
        self.runners
            .iter()
            .filter_map(|(id, r)| match r.state {
                State::Idle {
                    since_ms,
                    keep_until_ms,
                } if (!only_expired || self.now >= keep_until_ms)
                    && device.is_none_or(|d| r.key.device == Some(d)) =>
                {
                    Some((since_ms, *id))
                }
                _ => None,
            })
            .min()
            .map(|(_, id)| id)
    }
    /// Produce at most one effect intent. Never launch, kill, or free resources.
    /// Caller must durably record intent before physical action in product.
    pub fn dispatch(&mut self, now: u64) -> Result<Dispatch, Error> {
        self.advance(now)?;
        if let Some(i) = self
            .queue
            .iter()
            .position(|q| now >= q.request.queue_deadline_ms)
        {
            let q = self.queue.remove(i).ok_or(Error::State)?;
            return Ok(Dispatch::Expired { request_id: q.id });
        }
        let Some(index) = self.selected() else {
            return if let Some(id) = self.idle_lru(true, None) {
                Ok(Dispatch::Stop(self.make_stop(id)?))
            } else {
                Ok(Dispatch::Idle)
            };
        };
        let q = *self.queue.get(index).ok_or(Error::State)?;
        let blocked = |reason| {
            Ok(Dispatch::Blocked {
                request_id: q.id,
                reason,
            })
        };
        // Once a runner is uncertain its actual resource use can exceed
        // the recorded reservation. Block every new start/lease until a
        // trusted adapter establishes physical release. Existing leases
        // are not magically cancelled by this metadata transition.
        if self.runners.values().any(|r| r.uncertain_resources) {
            return blocked(Blocked::AwaitingExit);
        }
        let Some(budget) = self.fresh_budget() else {
            return blocked(Blocked::BudgetStale);
        };
        // Impossible even with every managed runner released. Do not evict
        // an unrelated warm model for a request that cannot fit.
        if q.request.memory.ram > budget.ram
            || q.request.key.device.is_some_and(|d| {
                budget
                    .dedicated_vram
                    .get(&d)
                    .is_none_or(|cap| q.request.memory.vram > *cap)
            })
        {
            return blocked(Blocked::Capacity);
        }
        let same = self
            .runners
            .iter()
            .find(|(_, r)| r.key == q.request.key)
            .map(|(id, r)| (*id, *r));
        if let Some((id, r)) = same {
            match r.state {
                State::Idle { .. }
                    if r.reservation == q.request.memory && self.fits(budget, None)? =>
                {
                    let lease = Lease {
                        runner: self.handle(id),
                        request_id: q.id,
                        deadline_ms: now.checked_add(q.request.lease_ms).ok_or(Error::Overflow)?,
                    };
                    let r = self.runner_mut(lease.runner)?;
                    r.state = State::Busy {
                        lease,
                        keep_alive_ms: q.request.keep_alive_ms,
                    };
                    r.last_request_id = q.id;
                    self.queue.remove(index).ok_or(Error::State)?;
                    return Ok(Dispatch::Lease(lease));
                }
                State::Idle { .. } => return Ok(Dispatch::Stop(self.make_stop(id)?)),
                State::Starting { .. } | State::Busy { .. } => {
                    return blocked(Blocked::SameKeyBusy);
                }
                State::Stopping { .. } | State::Quarantined { .. } => {
                    return blocked(Blocked::AwaitingExit);
                }
            }
        }
        if self.runners.len() < self.policy.max_runners
            && self.fits(budget, Some((q.request.key, q.request.memory)))?
        {
            let deadline_ms = now
                .checked_add(q.request.startup_timeout_ms)
                .ok_or(Error::Overflow)?
                .min(q.request.queue_deadline_ms);
            self.next_id = self.next_id.checked_add(1).ok_or(Error::Overflow)?;
            let id = self.next_id;
            let start = Start {
                runner: self.handle(id),
                request_id: q.id,
                key: q.request.key,
                reservation: q.request.memory,
                reservation_evidence: q.request.reservation_evidence,
                deadline_ms,
            };
            self.runners.insert(
                id,
                Runner {
                    key: q.request.key,
                    reservation: q.request.memory,
                    reservation_evidence: q.request.reservation_evidence,
                    state: State::Starting {
                        request_id: q.id,
                        deadline_ms,
                        lease_ms: q.request.lease_ms,
                        keep_alive_ms: q.request.keep_alive_ms,
                    },
                    last_health_ms: None,
                    last_health_evidence: None,
                    last_health_sequence: 0,
                    last_request_id: q.id,
                    uncertain_resources: false,
                },
            );
            self.queue.remove(index).ok_or(Error::State)?;
            return Ok(Dispatch::Start(Box::new(start)));
        }
        // Do not cascade evictions while a prior stop is still pending.
        if self
            .runners
            .values()
            .any(|r| matches!(r.state, State::Stopping { .. }))
        {
            return blocked(Blocked::AwaitingExit);
        }
        // Prefer idle runners on a pressured dedicated GPU; do not evict
        // CPU-only models when only VRAM is missing. For RAM or slot
        // pressure, the global LRU can help.
        let totals = self.reserved()?;
        let device = q.request.key.device.filter(|id| {
            let used = totals.dedicated_vram.get(id).copied().unwrap_or(0);
            let cap = budget.dedicated_vram.get(id).copied().unwrap_or(0);
            used.checked_add(q.request.memory.vram)
                .is_none_or(|n| n > cap)
        });
        if let Some(id) = self.idle_lru(false, device) {
            return Ok(Dispatch::Stop(self.make_stop(id)?));
        }
        blocked(if self.runners.values().any(|r| r.uncertain_resources) {
            Blocked::AwaitingExit
        } else {
            Blocked::Capacity
        })
    }
    fn health_check(r: &Runner, observation: Health) -> bool {
        observation.effective_key == r.key
            && nonzero(observation.evidence)
            && observation.measured.valid(r.key)
            && r.reservation.covers(observation.measured)
            && observation.sequence > r.last_health_sequence
            && r.last_health_evidence != Some(observation.evidence)
    }
    fn update_health(r: &mut Runner, now: u64, observation: Health) {
        r.last_health_ms = Some(now);
        r.last_health_evidence = Some(observation.evidence);
        r.last_health_sequence = observation.sequence;
    }
    /// Accept actual ready evidence only for the exact pending start.
    /// No implicit CPU fallback. On mismatch keep all reservations charged.
    pub fn report_ready(
        &mut self,
        now: u64,
        start: Start,
        observation: Health,
    ) -> Result<Ready, Error> {
        self.advance(now)?;
        let r = *self.runner(start.runner)?;
        let State::Starting {
            request_id,
            deadline_ms,
            lease_ms,
            keep_alive_ms,
        } = r.state
        else {
            return Err(Error::State);
        };
        if start.request_id != request_id
            || start.key != r.key
            || start.reservation != r.reservation
            || start.reservation_evidence != r.reservation_evidence
            || start.deadline_ms != deadline_ms
            || observation.runner != start.runner
        {
            return Err(Error::Stale);
        }
        if !Self::health_check(&r, observation) {
            let r = self.runner_mut(start.runner)?;
            r.state = State::Quarantined {
                reason: Uncertain::ObservationMismatch,
            };
            r.uncertain_resources = true;
            return Err(Error::Evidence);
        }
        let ready_budget = !self.runners.values().any(|r| r.uncertain_resources)
            && match self.fresh_budget() {
                Some(b) => self.fits(b, None)?,
                None => false,
            };
        let lease = Lease {
            runner: start.runner,
            request_id,
            deadline_ms: now.checked_add(lease_ms).ok_or(Error::Overflow)?,
        };
        let r = self.runner_mut(start.runner)?;
        Self::update_health(r, now, observation);
        if !ready_budget {
            r.state = State::Idle {
                since_ms: now,
                keep_until_ms: now,
            };
            return Ok(Ready::BudgetChanged);
        }
        r.state = State::Busy {
            lease,
            keep_alive_ms,
        };
        Ok(Ready::Granted(lease))
    }
    /// Health is an observation, never a lease extension or recovery from
    /// quarantine. A replayed observation cannot extend the freshness clock.
    pub fn report_health(&mut self, now: u64, observation: Health) -> Result<(), Error> {
        self.advance(now)?;
        let r = self.runner_mut(observation.runner)?;
        if !matches!(r.state, State::Idle { .. } | State::Busy { .. }) {
            return Err(Error::State);
        }
        if observation.sequence <= r.last_health_sequence
            || r.last_health_evidence == Some(observation.evidence)
        {
            return Err(Error::Stale);
        }
        if !Self::health_check(r, observation) {
            r.state = State::Quarantined {
                reason: Uncertain::ObservationMismatch,
            };
            r.uncertain_resources = true;
            return Err(Error::Evidence);
        }
        Self::update_health(r, now, observation);
        Ok(())
    }
    /// Completion must attest that generation has ended and the runner is
    /// healthy/idle. Ambiguous failure leaves it quarantined, not reusable.
    pub fn finish(
        &mut self,
        now: u64,
        lease: Lease,
        outcome: Finish,
        observation: Option<Health>,
    ) -> Result<(), Error> {
        self.advance(now)?;
        let r = self.runner_mut(lease.runner)?;
        let State::Busy {
            lease: active,
            keep_alive_ms,
        } = r.state
        else {
            return Err(Error::State);
        };
        if lease != active {
            return Err(Error::Stale);
        }
        if outcome == Finish::Ambiguous {
            r.state = State::Quarantined {
                reason: Uncertain::RuntimeFailure,
            };
            r.uncertain_resources = true;
            return Ok(());
        }
        let valid = observation.filter(|h| h.runner == lease.runner && Self::health_check(r, *h));
        let Some(health) = valid else {
            r.state = State::Quarantined {
                reason: Uncertain::ObservationMismatch,
            };
            r.uncertain_resources = true;
            return Err(Error::Evidence);
        };
        let keep_until_ms = now.checked_add(keep_alive_ms).ok_or(Error::Overflow)?;
        Self::update_health(r, now, health);
        r.state = State::Idle {
            since_ms: now,
            keep_until_ms,
        };
        Ok(())
    }
    /// Explicit host cancellation for a live lease or pending start.
    /// No replay and no release. A stale cancellation cannot stop new work.
    pub fn cancel_active(
        &mut self,
        now: u64,
        runner: RunnerId,
        request_id: u64,
    ) -> Result<Stop, Error> {
        self.advance(now)?;
        let r = self.runner(runner)?;
        let active = match r.state {
            State::Starting { request_id, .. } => request_id,
            State::Busy { lease, .. } => lease.request_id,
            _ => return Err(Error::State),
        };
        if active != request_id {
            return Err(Error::Stale);
        }
        self.make_stop(runner.id)
    }
    /// Explicit stop for idle/quarantined runners; no automatic retry
    /// after a stop timeout. Active work must use cancel_active.
    pub fn stop_idle_or_uncertain(&mut self, now: u64, runner: RunnerId) -> Result<Stop, Error> {
        self.advance(now)?;
        if !matches!(
            self.runner(runner)?.state,
            State::Idle { .. } | State::Quarantined { .. }
        ) {
            return Err(Error::State);
        }
        self.make_stop(runner.id)
    }
    /// Only positive physical release evidence can remove a reservation.
    /// A process exit code, elapsed deadline, or dropped lease is not enough.
    /// No automatic restart/replay of interrupted work.
    pub fn report_exit(&mut self, now: u64, exit: Exit) -> Result<RunnerView, Error> {
        self.advance(now)?;
        let r = *self.runner(exit.runner)?;
        if !exit.resources_released || !nonzero(exit.evidence) {
            return Err(Error::Evidence);
        }
        let view = RunnerView {
            runner: exit.runner,
            key: r.key,
            reservation: r.reservation,
            reservation_evidence: r.reservation_evidence,
            phase: r.state.phase(),
            last_request_id: r.last_request_id,
            last_health_ms: r.last_health_ms,
            uncertain: match r.state {
                State::Quarantined { reason } => Some(reason),
                _ => None,
            },
            uncertain_resources: r.uncertain_resources,
        };
        self.runners.remove(&exit.runner.id).ok_or(Error::Stale)?;
        Ok(view)
    }
}
