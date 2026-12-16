//! F22 bounded accelerator attempts and shared-memory fencing. Pure host-side
//! coordinator: no process, SDK, model download, physical reservation or authority.
use crate::accelerator::{
    self, CacheState, Digest, Key, Observation, Outcome, Receipt, SharedBudget,
};
use sha2::{Digest as Hash, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Busy,
    Clock,
    Stale,
    State,
    Deadline,
    Policy,
    Evidence,
    Limit,
    Accelerator(accelerator::Error),
}
impl From<accelerator::Error> for Error {
    fn from(e: accelerator::Error) -> Self {
        Self::Accelerator(e)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    pub observation: Observation,
    pub measured_peak: u64,
    pub peak_evidence: Digest,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Request {
    pub job: u64,
    pub workload: Digest,
    pub policy: Digest,
    pub deadline: u64,
    pub attempt_timeout: u64,
    pub max_age: u64,
    pub primary: Target,
    pub fallback: Option<Key>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryObservation {
    pub node: u64,
    pub pool: Digest,
    pub evidence: Digest,
    pub observed_at: u64,
    pub budget: SharedBudget,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fence {
    pub incarnation: u64,
    pub job: u64,
    pub attempt: u8,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Launch {
    pub fence: Fence,
    pub key: Key,
    pub deadline: u64,
    pub pool: Digest,
    pub peak: u64,
}
/// Host-authenticated positive absence review. Separate sources must establish
/// that the whole attempt's process tree, driver allocations and pool usage
/// are clear. A digest is a reference to evidence, not proof by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AbsenceReview {
    pub launch: Launch,
    pub workload: Digest,
    pub observed_at: u64,
    pub process_tree: Digest,
    pub driver_release: Digest,
    pub pool_release: Digest,
}

/// Positive host review of a failed attempt, including cleanup and a distinct
/// authenticated observation of the failure. Mere absence cannot authorize retry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FailureReview {
    pub absence: AbsenceReview,
    pub outcome: Outcome,
    pub failure_evidence: Digest,
    pub elapsed_ns: u64,
    pub cache: CacheState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Idle,
    Starting(Launch),
    Running(Launch),
    Stopping(Launch),
    Uncertain(Launch),
    AwaitingFallback,
    Terminal,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Terminal {
    Completed,
    Failed,
    Cancelled,
    Deadline,
    ReconciledUnknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    None,
    Stop(Fence),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StopReason {
    Cancel,
    Deadline,
}
pub struct Session {
    incarnation: u64,
    request: Request,
    state: State,
    last_time: u64,
    receipt_not_before: u64,
    dispatch_claimed: bool,
    pool: Digest,
    reason: Option<StopReason>,
    failed: Option<Receipt>,
    terminal: Option<Terminal>,
}
fn valid(d: Digest) -> bool {
    d != [0; 32]
}
fn fresh(at: u64, now: u64, age: u64) -> bool {
    at != 0 && age != 0 && now.checked_sub(at).is_some_and(|a| a <= age)
}
impl Session {
    /// Caller must provide unique durable incarnation and serialize all consumers
    /// of the physical pool; this struct does not acquire OS or distributed leases.
    pub fn new(incarnation: u64, request: Request, now: u64) -> Result<Self, Error> {
        if incarnation == 0
            || request.job == 0
            || !valid(request.workload)
            || !valid(request.policy)
            || request.deadline <= now
            || request.attempt_timeout == 0
            || request.max_age == 0
        {
            return Err(Error::Invalid);
        }
        request.primary.observation.key.validate()?;
        if let Some(k) = request.fallback {
            accelerator::validate_fallback(request.primary.observation.key, k)?;
        }
        Ok(Self {
            incarnation,
            request,
            state: State::Idle,
            last_time: now,
            receipt_not_before: now,
            dispatch_claimed: false,
            pool: [0; 32],
            reason: None,
            failed: None,
            terminal: None,
        })
    }
    pub fn state(&self) -> State {
        self.state
    }
    pub fn terminal(&self) -> Option<Terminal> {
        self.terminal
    }
    fn time(&mut self, now: u64) -> Result<(), Error> {
        if now < self.last_time {
            return Err(Error::Clock);
        }
        self.last_time = now;
        Ok(())
    }
    fn finish(&mut self, terminal: Terminal) {
        self.state = State::Terminal;
        self.terminal = Some(terminal);
    }
    fn prepare(
        &self,
        target: Target,
        mem: MemoryObservation,
        now: u64,
        attempt: u8,
    ) -> Result<Launch, Error> {
        if now >= self.request.deadline {
            return Err(Error::Deadline);
        }
        if !valid(target.peak_evidence)
            || target.measured_peak == 0
            || !valid(mem.pool)
            || !valid(mem.evidence)
            || mem.node != target.observation.key.node
        {
            return Err(Error::Evidence);
        }
        if !fresh(mem.observed_at, now, self.request.max_age) {
            return Err(Error::Stale);
        }
        accelerator::eligible(
            target.observation.key,
            target.observation,
            now,
            self.request.max_age,
        )?;
        accelerator::serial_memory_check(mem.budget, Some(target.measured_peak))?;
        let deadline = now
            .checked_add(self.request.attempt_timeout)
            .ok_or(Error::Limit)?
            .min(self.request.deadline);
        Ok(Launch {
            fence: Fence {
                incarnation: self.incarnation,
                job: self.request.job,
                attempt,
            },
            key: target.observation.key,
            deadline,
            pool: mem.pool,
            peak: target.measured_peak,
        })
    }
    pub fn start(&mut self, mem: MemoryObservation, now: u64) -> Result<Launch, Error> {
        self.time(now)?;
        if self.state != State::Idle {
            return Err(Error::Busy);
        }
        let l = self.prepare(self.request.primary, mem, now, 1)?;
        self.pool = l.pool;
        self.receipt_not_before = now;
        self.state = State::Starting(l);
        Ok(l)
    }
    pub fn started(&mut self, fence: Fence, effective: Key, now: u64) -> Result<(), Error> {
        self.time(now)?;
        let State::Starting(l) = self.state else {
            return Err(Error::State);
        };
        if l.fence != fence {
            return Err(Error::Stale);
        }
        if now >= l.deadline || effective != l.key {
            self.state = State::Stopping(l);
            self.reason = Some(if now >= l.deadline {
                StopReason::Deadline
            } else {
                StopReason::Cancel
            });
            return Err(if now >= l.deadline {
                Error::Deadline
            } else {
                Error::Evidence
            });
        }
        self.receipt_not_before = now;
        self.state = State::Running(l);
        Ok(())
    }
    pub fn tick(&mut self, now: u64) -> Result<Action, Error> {
        self.time(now)?;
        match self.state {
            State::Starting(l) | State::Running(l) if now >= l.deadline => {
                self.state = State::Stopping(l);
                self.reason = Some(StopReason::Deadline);
                Ok(Action::Stop(l.fence))
            }
            State::Stopping(l) => Ok(Action::Stop(l.fence)),
            State::Idle | State::AwaitingFallback if now >= self.request.deadline => {
                self.finish(Terminal::Deadline);
                Ok(Action::None)
            }
            _ => Ok(Action::None),
        }
    }
    pub fn cancel(&mut self, now: u64) -> Result<Action, Error> {
        self.time(now)?;
        match self.state {
            State::Starting(l) | State::Running(l) | State::Stopping(l) => {
                self.reason = Some(StopReason::Cancel);
                self.state = State::Stopping(l);
                Ok(Action::Stop(l.fence))
            }
            State::Idle | State::AwaitingFallback => {
                self.finish(Terminal::Cancelled);
                Ok(Action::None)
            }
            State::Uncertain(_) => {
                self.reason = Some(StopReason::Cancel);
                Ok(Action::None)
            }
            State::Terminal => Ok(Action::None),
        }
    }
    pub fn lost(&mut self, fence: Fence, now: u64) -> Result<(), Error> {
        self.time(now)?;
        let l = match self.state {
            State::Starting(l) | State::Running(l) | State::Stopping(l) | State::Uncertain(l) => l,
            _ => return Err(Error::State),
        };
        if l.fence != fence {
            return Err(Error::Stale);
        }
        self.state = State::Uncertain(l);
        Ok(())
    }
    /// Receipt and cleanup must match exact attempt. Loss never enters fallback.
    /// A report with uncertain cleanup leaves the pool fenced.
    pub fn report(&mut self, fence: Fence, r: Receipt, now: u64) -> Result<(), Error> {
        self.time(now)?;
        let l = match self.state {
            State::Starting(l) | State::Running(l) | State::Stopping(l) => l,
            _ => return Err(Error::State),
        };
        if l.fence != fence {
            return Err(Error::Stale);
        }
        if r.requested != l.key
            || r.workload != self.request.workload
            || r.observed_at < self.receipt_not_before
            || !fresh(r.observed_at, now, self.request.max_age)
        {
            self.state = State::Uncertain(l);
            return Err(Error::Evidence);
        }
        if !r.cleanup_confirmed {
            self.state = State::Uncertain(l);
            return Err(Error::Accelerator(accelerator::Error::Cleanup));
        }
        if self.reason == Some(StopReason::Cancel) {
            self.finish(Terminal::Cancelled);
            return Ok(());
        }
        if now >= self.request.deadline {
            self.finish(Terminal::Deadline);
            return Ok(());
        }
        if r.outcome == Outcome::Completed {
            if now >= l.deadline || self.reason == Some(StopReason::Deadline) {
                self.finish(Terminal::Deadline);
                return Ok(());
            }
            if self.state != State::Running(l)
                || r.quality.is_none_or(|q| q.policy != self.request.policy)
                || r.shared_peak_bytes
                    .is_none_or(|peak| peak == 0 || peak > l.peak)
                || accelerator::completed(r, now, self.request.max_age).is_err()
            {
                self.finish(Terminal::Failed);
                return Err(Error::Evidence);
            }
            self.finish(Terminal::Completed);
            return Ok(());
        }
        if r.outcome == Outcome::Cancelled {
            self.finish(Terminal::Cancelled);
            return Ok(());
        }
        if l.fence.attempt == 1
            && self.request.fallback.is_some()
            && matches!(r.outcome, Outcome::Timeout | Outcome::RuntimeFailure)
        {
            self.failed = Some(r);
            self.state = State::AwaitingFallback;
            self.reason = None;
            return Ok(());
        }
        self.finish(if self.reason == Some(StopReason::Deadline) {
            Terminal::Deadline
        } else {
            Terminal::Failed
        });
        Ok(())
    }
    /// At most one fallback, exact user-reviewed key and same physical pool.
    /// New memory and compatibility observations are mandatory; no implicit retry.
    pub fn start_fallback(
        &mut self,
        target: Target,
        mem: MemoryObservation,
        now: u64,
    ) -> Result<Launch, Error> {
        self.time(now)?;
        if self.state != State::AwaitingFallback {
            return Err(Error::State);
        }
        let failed = self.failed.ok_or(Error::State)?;
        let key = accelerator::fallback(
            failed,
            self.request.fallback,
            target.observation,
            now,
            self.request.max_age,
        )?;
        if key != target.observation.key || mem.pool != self.pool {
            return Err(Error::Policy);
        }
        // A pre-cleanup memory sample cannot establish the available pool
        // for the next attempt, even if it is still within the freshness TTL.
        if mem.observed_at <= failed.observed_at
            || target.observation.observed_at <= failed.observed_at
        {
            return Err(Error::Stale);
        }
        let l = self.prepare(target, mem, now, 2)?;
        self.receipt_not_before = now;
        self.state = State::Starting(l);
        self.dispatch_claimed = false;
        self.failed = None;
        Ok(l)
    }
    /// Host-supplied positive reconciliation, not timeout or missing PID alone.
    /// Reconciled unknown is terminal and does not permit replay.
    pub fn reconcile_absent(
        &mut self,
        fence: Fence,
        evidence: Digest,
        now: u64,
    ) -> Result<(), Error> {
        self.time(now)?;
        let State::Uncertain(l) = self.state else {
            return Err(Error::State);
        };
        if l.fence != fence {
            return Err(Error::Stale);
        }
        if !valid(evidence) {
            return Err(Error::Evidence);
        }
        self.finish(Terminal::ReconciledUnknown);
        Ok(())
    }
}

/// One cooperating in-memory owner of a reviewed physical shared-memory pool.
/// The scheduler must supply exactly one coordinator per physical pool (not one
/// per logical device) and unify admission with other runtimes before product
/// use. Incarnations must increase, including across restart via durable host
/// state. No OS lease, persistence or process ownership is implied.
pub struct PoolCoordinator {
    node: u64,
    pool: Digest,
    last_incarnation: u64,
    retired_at: Option<u64>,
    session: Option<Session>,
}

impl PoolCoordinator {
    pub fn new(node: u64, pool: Digest) -> Result<Self, Error> {
        if node == 0 || !valid(pool) {
            return Err(Error::Invalid);
        }
        Ok(Self {
            node,
            pool,
            last_incarnation: 0,
            retired_at: None,
            session: None,
        })
    }

    /// Restore a retired high-water mark supplied by a cooperating durable
    /// owner. An outstanding admission must never be restored as retired.
    pub(crate) fn restore_retired(
        node: u64,
        pool: Digest,
        incarnation: u64,
        retired_at: Option<u64>,
    ) -> Result<Self, Error> {
        if (incarnation == 0) != retired_at.is_none() {
            return Err(Error::Invalid);
        }
        let mut coordinator = Self::new(node, pool)?;
        coordinator.last_incarnation = incarnation;
        coordinator.retired_at = retired_at;
        Ok(coordinator)
    }

    pub fn state(&self) -> Option<State> {
        self.session.as_ref().map(Session::state)
    }

    fn check_pool(&self, mem: MemoryObservation) -> Result<(), Error> {
        if mem.node != self.node || mem.pool != self.pool {
            return Err(Error::Policy);
        }
        Ok(())
    }

    fn active(&mut self) -> Result<&mut Session, Error> {
        self.session.as_mut().ok_or(Error::State)
    }

    fn check_incarnation(&self, incarnation: u64) -> Result<(), Error> {
        if incarnation == 0 || incarnation != self.last_incarnation {
            return Err(Error::Stale);
        }
        Ok(())
    }

    pub fn terminal(&self) -> Option<Terminal> {
        self.session.as_ref().and_then(Session::terminal)
    }

    /// Consume the one dispatch grant of this exact attempt. Dropping the
    /// grant never releases the pool; the host must reconcile uncertain work.
    pub(crate) fn claim_dispatch(
        &mut self,
        launch: Launch,
        workload: Digest,
        now: u64,
    ) -> Result<(), Error> {
        self.check_incarnation(launch.fence.incarnation)?;
        let session = self.active()?;
        if session.state != State::Starting(launch) || session.request.workload != workload {
            return Err(Error::Evidence);
        }
        session.time(now)?;
        if now >= launch.deadline {
            return Err(Error::Deadline);
        }
        if session.dispatch_claimed {
            return Err(Error::Busy);
        }
        session.dispatch_claimed = true;
        Ok(())
    }

    // Routing must use the active request's workload and approved fallback,
    // not a replacement supplied by a caller after the primary attempt.
    pub(crate) fn request_for(&self, incarnation: u64) -> Result<Request, Error> {
        self.check_incarnation(incarnation)?;
        self.session
            .as_ref()
            .map(|session| session.request)
            .ok_or(Error::State)
    }

    /// The caller holds exclusive mutable access for admission and transitions.
    /// A failed admission produces no launch and does not occupy the pool.
    pub fn begin(
        &mut self,
        incarnation: u64,
        request: Request,
        mem: MemoryObservation,
        now: u64,
    ) -> Result<Launch, Error> {
        if self.session.is_some() {
            return Err(Error::Busy);
        }
        if incarnation <= self.last_incarnation {
            return Err(Error::Stale);
        }
        self.check_pool(mem)?;
        if self.retired_at.is_some_and(|at| now < at) {
            return Err(Error::Clock);
        }
        if self.retired_at.is_some_and(|at| mem.observed_at <= at) {
            return Err(Error::Stale);
        }
        let mut session = Session::new(incarnation, request, now)?;
        let launch = session.start(mem, now)?;
        self.last_incarnation = incarnation;
        self.session = Some(session);
        Ok(launch)
    }

    pub fn started(&mut self, fence: Fence, effective: Key, now: u64) -> Result<(), Error> {
        self.check_incarnation(fence.incarnation)?;
        self.active()?.started(fence, effective, now)
    }

    pub fn report(&mut self, fence: Fence, receipt: Receipt, now: u64) -> Result<(), Error> {
        self.check_incarnation(fence.incarnation)?;
        self.active()?.report(fence, receipt, now)
    }

    pub fn tick(&mut self, now: u64) -> Result<Action, Error> {
        self.active()?.tick(now)
    }

    pub fn cancel(&mut self, incarnation: u64, now: u64) -> Result<Action, Error> {
        self.check_incarnation(incarnation)?;
        self.active()?.cancel(now)
    }

    /// An attempt-specific stop cannot affect an approved fallback or a
    /// subsequent job. Job-wide cancellation remains a separate operation.
    pub fn cancel_attempt(&mut self, fence: Fence, now: u64) -> Result<Action, Error> {
        self.check_incarnation(fence.incarnation)?;
        let session = self.active()?;
        let active = match session.state {
            State::Starting(l) | State::Running(l) | State::Stopping(l) | State::Uncertain(l) => l,
            _ => return Err(Error::State),
        };
        if active.fence != fence {
            return Err(Error::Stale);
        }
        session.cancel(now)
    }

    pub fn lost(&mut self, fence: Fence, now: u64) -> Result<(), Error> {
        self.check_incarnation(fence.incarnation)?;
        self.active()?.lost(fence, now)
    }

    pub fn start_fallback(
        &mut self,
        incarnation: u64,
        target: Target,
        mem: MemoryObservation,
        now: u64,
    ) -> Result<Launch, Error> {
        self.check_incarnation(incarnation)?;
        self.check_pool(mem)?;
        self.active()?.start_fallback(target, mem, now)
    }

    pub fn reconcile_absent(
        &mut self,
        fence: Fence,
        evidence: Digest,
        now: u64,
    ) -> Result<(), Error> {
        self.check_incarnation(fence.incarnation)?;
        self.active()?.reconcile_absent(fence, evidence, now)
    }

    /// Validate the complete current attempt and recent authenticated absence
    /// references. No state transition is made on invalid review.
    fn absence_evidence(
        &mut self,
        review: AbsenceReview,
        now: u64,
        uncertain_only: bool,
    ) -> Result<Digest, Error> {
        self.check_incarnation(review.launch.fence.incarnation)?;
        let session = self.active()?;
        let active = match session.state {
            State::Uncertain(l) => l,
            State::Starting(l) | State::Running(l) | State::Stopping(l) if !uncertain_only => l,
            _ => return Err(Error::Evidence),
        };
        if active != review.launch || session.request.workload != review.workload {
            return Err(Error::Evidence);
        }
        if !fresh(review.observed_at, now, session.request.max_age)
            || review.observed_at < session.last_time
            || review.observed_at < session.receipt_not_before
        {
            return Err(Error::Stale);
        }
        if [
            review.process_tree,
            review.driver_release,
            review.pool_release,
        ]
        .contains(&[0; 32])
        {
            return Err(Error::Evidence);
        }
        let mut hash = Sha256::new();
        hash.update(b"rustollama:accelerator-absence-review:v1\0");
        hash.update(review.launch.key.digest()?);
        hash.update(review.launch.fence.incarnation.to_be_bytes());
        hash.update(review.launch.fence.job.to_be_bytes());
        hash.update([review.launch.fence.attempt]);
        hash.update(review.launch.deadline.to_be_bytes());
        hash.update(review.launch.peak.to_be_bytes());
        hash.update(review.launch.pool);
        hash.update(review.workload);
        hash.update(review.observed_at.to_be_bytes());
        for digest in [
            review.process_tree,
            review.driver_release,
            review.pool_release,
        ] {
            hash.update(digest);
        }
        Ok(hash.finalize().into())
    }

    /// An absence review without a known failure never allows fallback.
    pub fn reconcile_review(&mut self, review: AbsenceReview, now: u64) -> Result<Digest, Error> {
        let evidence = self.absence_evidence(review, now, true)?;
        self.active()?
            .reconcile_absent(review.launch.fence, evidence, now)?;
        Ok(evidence)
    }

    /// Recover a known unsuccessful outcome after independent positive cleanup.
    /// No successful receipt or effective device is fabricated. A prior stop
    /// reason remains authoritative, and only the already approved alternate
    /// may subsequently be considered by the normal routing checks.
    pub fn review_failure(&mut self, review: FailureReview, now: u64) -> Result<Digest, Error> {
        let tag = match review.outcome {
            Outcome::Timeout => 1,
            Outcome::RuntimeFailure => 2,
            Outcome::Cancelled => 3,
            Outcome::Completed => return Err(Error::Evidence),
        };
        if review.failure_evidence == [0; 32] || review.elapsed_ns == 0 {
            return Err(Error::Evidence);
        }
        let absence = self.absence_evidence(review.absence, now, false)?;
        let a = review.absence;
        let mut hash = Sha256::new();
        hash.update(b"rustollama:accelerator-failure-review:v1\0");
        hash.update(absence);
        hash.update(review.failure_evidence);
        hash.update(review.elapsed_ns.to_be_bytes());
        hash.update([
            tag,
            match review.cache {
                CacheState::Cold => 1,
                CacheState::Warm => 2,
            },
        ]);
        let evidence = hash.finalize().into();
        let session = self.active()?;
        if session.state == State::Uncertain(a.launch) {
            // Only the validated positive failure + absence path may leave
            // quarantine for an unsuccessful receipt. Preserve stop reason.
            session.state = State::Stopping(a.launch);
        }
        session.report(
            a.launch.fence,
            Receipt {
                requested: a.launch.key,
                effective: None,
                workload: a.workload,
                quality: None,
                outcome: review.outcome,
                cleanup_confirmed: true,
                observed_at: a.observed_at,
                elapsed_ns: review.elapsed_ns,
                cache: review.cache,
                shared_peak_bytes: None,
            },
            now,
        )?;
        Ok(evidence)
    }

    /// A timeout, loss or outstanding fallback never frees the pool. Retire
    /// only a terminal session, after its positive cleanup/reconciliation or
    /// cancellation without outstanding execution. The next job needs a newer
    /// memory observation; a former job cannot cancel or retire its successor.
    pub fn retire(&mut self, incarnation: u64, now: u64) -> Result<Terminal, Error> {
        self.check_incarnation(incarnation)?;
        let session = self.active()?;
        let terminal = session.terminal().ok_or(Error::Busy)?;
        session.tick(now)?;
        self.session = None;
        self.retired_at = Some(now);
        Ok(terminal)
    }
}
