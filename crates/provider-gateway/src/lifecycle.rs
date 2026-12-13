//! F12/F12a host-side admission and lazy adapter lifecycle.
//! No authentication, credentials, subprocesses, network, or provider APIs.
//! All observations and reviews must originate from a trusted host.
pub mod dispatch;
pub mod process;
pub mod sessions;
use crate::{AccountKey, AccountSnapshot, Billing, Binding, Mode, Negotiated, ThreadBinding};
use ai_domain::{EvidenceId, RunId, Support};
use std::collections::{BTreeMap, BTreeSet};

pub type Digest = [u8; 32];
const MAX_WORKERS: usize = 32;
const MAX_RUN_IDS: usize = 4096;
const MAX_TTL_MS: u64 = 3_600_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Limit,
    Clock,
    Stale,
    Denied,
    Budget,
    Isolation,
    State,
    Evidence,
    Overflow,
}
fn nonzero(d: Digest) -> bool {
    d != [0; 32]
}
fn ttl(n: u64) -> bool {
    (1..=MAX_TTL_MS).contains(&n)
}

/// App-owned supervised adapter surfaces, not vendor capability claims.
/// A native human CLI is intentionally NOT an adapter in this module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    CodexAppServer,
    ClaudeSdk,
    LocalInference,
}

/// Exact reviewed identity for a supported installation and account profile.
/// Digests are opaque host references, not secrets or paths. The host must
/// independently verify the release, actual native account and isolation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessReview {
    pub binding: Binding,
    pub surface: Surface,
    pub release: Digest,
    pub profile_root: Digest,
    pub native_identity: Digest,
    pub policy_revision: Digest,
    pub evidence: EvidenceId,
    pub reviewed_at_ms: u64,
    pub expires_at_ms: u64,
    /// Host must verify this distribution, subscription and integration
    /// are permitted before presenting a review to the operator.
    pub distribution_authorized: bool,
}
impl AccessReview {
    fn check(
        &self,
        thread: &ThreadBinding,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        now_ms: u64,
        confirmed: bool,
    ) -> Result<(), Error> {
        if !confirmed || !self.distribution_authorized {
            return Err(Error::Denied);
        }
        if &self.binding != thread.binding() {
            return Err(Error::Stale);
        }
        if self.reviewed_at_ms > now_ms
            || now_ms >= self.expires_at_ms
            || !self
                .expires_at_ms
                .checked_sub(self.reviewed_at_ms)
                .is_some_and(ttl)
        {
            return Err(Error::Stale);
        }
        if ![
            self.release,
            self.profile_root,
            self.native_identity,
            self.policy_revision,
        ]
        .into_iter()
        .all(nonzero)
        {
            return Err(Error::Invalid);
        }
        self.binding
            .revalidate(account, negotiated, now_ms)
            .map_err(|_| Error::Stale)?;
        // Approved project budget: no additional API spending. No guesses
        // about free credits, unknown billing or subscription entitlement.
        match self.binding.billing() {
            Billing::Api | Billing::Unknown => return Err(Error::Budget),
            Billing::Local
                if self.surface == Surface::LocalInference
                    && self.binding.selection().mode == Mode::Inference => {}
            Billing::Subscription
                if self.surface == Surface::CodexAppServer
                    && self.binding.selection().mode == Mode::NativeAgent => {}
            _ => return Err(Error::Denied),
        }
        Ok(())
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub workers: usize,
    pub startup_ms: u64,
    pub run_ms: u64,
    pub idle_ms: u64,
    pub stop_ms: u64,
}
impl Limits {
    fn valid(self) -> bool {
        (1..=MAX_WORKERS).contains(&self.workers)
            && [self.startup_ms, self.run_ms, self.idle_ms, self.stop_ms]
                .into_iter()
                .all(ttl)
    }
}
/// Host epoch must be durable and unique at product integration time.
/// Never use these IDs as authentication or cross-process bearer tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkerId {
    pub epoch: Digest,
    pub id: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Start {
    pub worker: WorkerId,
    pub run: RunId,
    pub deadline_ms: u64,
    pub surface: Surface,
    pub release: Digest,
    pub profile_root: Digest,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lease {
    pub worker: WorkerId,
    pub run: RunId,
    pub deadline_ms: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stop {
    pub worker: WorkerId,
    pub attempt: u64,
    pub deadline_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Admission {
    Start(Start),
    Reuse(Lease),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Starting,
    Running,
    Idle,
    Stopping,
    Quarantined,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Uncertain {
    StartupExpired,
    RunExpired,
    StopExpired,
    IdentityMismatch,
    Revoked,
    Disconnected,
    Ambiguous,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Completed,
    FailedClean,
    CancelledClean,
    Ambiguous,
}

#[derive(Debug, Clone)]
enum State {
    Starting(Start),
    Running(Lease),
    Idle { until_ms: u64 },
    Stopping(Stop),
    Quarantined(Uncertain),
}
impl State {
    fn phase(&self) -> Phase {
        match self {
            Self::Starting(_) => Phase::Starting,
            Self::Running(_) => Phase::Running,
            Self::Idle { .. } => Phase::Idle,
            Self::Stopping(_) => Phase::Stopping,
            Self::Quarantined(_) => Phase::Quarantined,
        }
    }
}
#[derive(Clone)]
struct Worker {
    thread: ThreadBinding,
    review: AccessReview,
    state: State,
    last_run: RunId,
    last_sequence: u64,
    last_evidence: Option<EvidenceId>,
    uncertain: bool,
    maintenance: Option<u64>,
    dispatch_claimed: bool,
    launch_claimed: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    pub worker: WorkerId,
    pub thread: ThreadBinding,
    pub surface: Surface,
    pub phase: Phase,
    pub last_run: RunId,
    pub uncertainty: Option<Uncertain>,
    pub requires_reconciliation: bool,
}
/// Positive host observation from the actual adapter, not its own
/// unverified account claim. The release, profile and identity must match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observation {
    pub worker: WorkerId,
    pub release: Digest,
    pub profile_root: Digest,
    pub native_identity: Digest,
    pub policy_revision: Digest,
    pub sequence: u64,
    pub evidence: EvidenceId,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exit {
    pub worker: WorkerId,
    pub resources_released: bool,
    pub evidence: EvidenceId,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reconcile {
    pub worker: WorkerId,
    pub run: RunId,
    pub evidence: EvidenceId,
    /// Host has verified the terminal run outcome and any filesystem/tool
    /// effects. Does not grant retry or change an unknown run to success.
    pub effects_resolved: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Retired {
    pub worker: WorkerId,
    pub account: AccountKey,
    pub thread: ThreadBinding,
    pub run: RunId,
    pub exit_evidence: EvidenceId,
    pub reconciliation: Option<EvidenceId>,
}
// Identity history survives worker exit within this epoch. Bounded by
// admitted run IDs; not a replacement for durable account/vault registry.
type AccountIndex = (String, String, String);
fn account_index(key: &AccountKey) -> AccountIndex {
    (
        key.owner.as_str().to_owned(),
        key.provider.as_str().to_owned(),
        key.account.as_str().to_owned(),
    )
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct ProfileIdentity {
    surface: Surface,
    release: Digest,
    root: Digest,
    native: Digest,
}
impl ProfileIdentity {
    fn from_review(r: &AccessReview) -> Self {
        Self {
            surface: r.surface,
            release: r.release,
            root: r.profile_root,
            native: r.native_identity,
        }
    }
}
pub struct Pool {
    epoch: Digest,
    limits: Limits,
    now: u64,
    next_worker: u64,
    next_stop: u64,
    workers: BTreeMap<u64, Worker>,
    // Retain uncertain effect bindings after physical exit. Do not silently
    // restart or resume this thread until trusted reconciliation.
    retired: BTreeMap<u64, Retired>,
    seen_runs: BTreeSet<String>,
    profiles: BTreeMap<AccountIndex, ProfileIdentity>,
    threads: BTreeMap<String, ThreadBinding>,
    revoked: BTreeSet<AccountIndex>,
    admission_blocked: bool,
}
impl Pool {
    pub fn new(epoch: Digest, limits: Limits, now_ms: u64) -> Result<Self, Error> {
        if !nonzero(epoch) || !limits.valid() {
            return Err(Error::Invalid);
        }
        Ok(Self {
            epoch,
            limits,
            now: now_ms,
            next_worker: 0,
            next_stop: 0,
            workers: BTreeMap::new(),
            retired: BTreeMap::new(),
            seen_runs: BTreeSet::new(),
            profiles: BTreeMap::new(),
            threads: BTreeMap::new(),
            revoked: BTreeSet::new(),
            admission_blocked: false,
        })
    }
    // Internal candidate only; never export a second live Pool authority.
    pub(crate) fn stage(&self) -> Self {
        Self {
            epoch: self.epoch,
            limits: self.limits,
            now: self.now,
            next_worker: self.next_worker,
            next_stop: self.next_stop,
            workers: self.workers.clone(),
            retired: self.retired.clone(),
            seen_runs: self.seen_runs.clone(),
            profiles: self.profiles.clone(),
            threads: self.threads.clone(),
            revoked: self.revoked.clone(),
            admission_blocked: self.admission_blocked,
        }
    }
    fn handle(&self, id: u64) -> WorkerId {
        WorkerId {
            epoch: self.epoch,
            id,
        }
    }
    fn worker(&self, id: WorkerId) -> Result<&Worker, Error> {
        if id.epoch != self.epoch {
            return Err(Error::Stale);
        }
        self.workers.get(&id.id).ok_or(Error::Stale)
    }
    fn worker_mut(&mut self, id: WorkerId) -> Result<&mut Worker, Error> {
        if id.epoch != self.epoch {
            return Err(Error::Stale);
        }
        self.workers.get_mut(&id.id).ok_or(Error::Stale)
    }
    fn quarantine(w: &mut Worker, reason: Uncertain) {
        w.uncertain = true;
        w.state = State::Quarantined(reason);
    }
    pub fn advance(&mut self, now: u64) -> Result<(), Error> {
        if now < self.now {
            return Err(Error::Clock);
        }
        self.now = now;
        for w in self.workers.values_mut() {
            let reason = match &w.state {
                State::Starting(s) if now >= s.deadline_ms => Some(Uncertain::StartupExpired),
                State::Running(l) if now >= l.deadline_ms => Some(Uncertain::RunExpired),
                State::Stopping(s) if now >= s.deadline_ms => Some(Uncertain::StopExpired),
                State::Starting(_) | State::Running(_) | State::Idle { .. }
                    if now >= w.review.expires_at_ms || now >= w.review.binding.valid_until_ms =>
                {
                    Some(Uncertain::Revoked)
                }
                _ => None,
            };
            if let Some(reason) = reason {
                Self::quarantine(w, reason);
            }
        }
        Ok(())
    }
    /// A failed revocation index write disables admission for this epoch.
    pub fn admission_blocked(&self) -> bool {
        self.admission_blocked
    }
    pub fn views(&self) -> Vec<View> {
        self.workers
            .iter()
            .map(|(id, w)| View {
                worker: self.handle(*id),
                thread: w.thread.clone(),
                surface: w.review.surface,
                phase: w.state.phase(),
                last_run: w.last_run.clone(),
                uncertainty: match w.state {
                    State::Quarantined(r) => Some(r),
                    _ => None,
                },
                requires_reconciliation: w.uncertain,
            })
            .collect()
    }
    pub fn retired(&self) -> impl Iterator<Item = &Retired> {
        self.retired.values()
    }
    fn same_profile(a: &AccessReview, b: &AccessReview) -> bool {
        a.profile_root == b.profile_root
            && a.native_identity == b.native_identity
            && a.surface == b.surface
            && a.release == b.release
    }
    fn isolation(&self, review: &AccessReview) -> Result<(), Error> {
        let key = account_index(&review.binding.selection().account);
        let candidate = ProfileIdentity::from_review(review);
        if self.admission_blocked || self.revoked.contains(&key) {
            return Err(Error::Denied);
        }
        for (account, profile) in &self.profiles {
            if account == &key && profile != &candidate
                || account != &key
                    && (profile.root == candidate.root || profile.native == candidate.native)
            {
                return Err(Error::Isolation);
            }
        }
        Ok(())
    }
    /// Explicit user selection only. No account discovery or auto-routing.
    /// No adapter starts for an empty tab. A fresh exact review is required
    /// for each start or reuse; previous approval is not carried to a run.
    pub fn admit(
        &mut self,
        now: u64,
        run: RunId,
        thread: ThreadBinding,
        review: AccessReview,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        confirmed: bool,
    ) -> Result<Admission, Error> {
        self.advance(now)?;
        review.check(&thread, account, negotiated, now, confirmed)?;
        if self.seen_runs.contains(run.as_str()) {
            return Err(Error::Stale);
        }
        if self.seen_runs.len() >= MAX_RUN_IDS {
            return Err(Error::Limit);
        }
        self.isolation(&review)?;
        if self
            .threads
            .get(thread.id().as_str())
            .is_some_and(|prior| prior != &thread)
        {
            return Err(Error::Stale);
        }
        // Identity collisions may remain after physical worker termination.
        // Never reuse an unresolved thread or auto-switch account.
        if self
            .retired
            .values()
            .any(|r| r.thread.id() == thread.id() && r.reconciliation.is_none())
        {
            return Err(Error::State);
        }
        if self.retired.values().any(|r| {
            r.reconciliation.is_none()
                && (r.thread.binding().selection().scope == review.binding.selection().scope
                    || review.binding.billing() == Billing::Subscription
                        && r.account == review.binding.selection().account)
        }) {
            return Err(Error::State);
        }
        let existing = self
            .workers
            .iter()
            .find(|(_, w)| w.thread.id() == thread.id())
            .map(|(id, _)| *id);
        if let Some(id) = existing {
            let worker = self.handle(id);
            let current = self.worker(worker)?;
            if current.thread != thread
                || !Self::same_profile(&current.review, &review)
                || current.review.policy_revision != review.policy_revision
            {
                return Err(Error::Stale);
            }
            if !matches!(current.state, State::Idle { until_ms } if now < until_ms)
                || current.uncertain
            {
                return Err(Error::State);
            }
            let deadline_ms = now
                .checked_add(self.limits.run_ms)
                .ok_or(Error::Overflow)?
                .min(review.expires_at_ms)
                .min(review.binding.valid_until_ms);
            let lease = Lease {
                worker,
                run: run.clone(),
                deadline_ms,
            };
            let current = self.worker_mut(worker)?;
            current.review = review;
            current.last_run = run.clone();
            current.state = State::Running(lease.clone());
            self.seen_runs.insert(run.as_str().to_owned());
            return Ok(Admission::Reuse(lease));
        }
        // Until audited multiplexing exists, a single physical worker per
        // subscription profile and conversation. Idle workers must exit
        // before switching; an unresolved effect also retains the fence.
        let selection = review.binding.selection();
        if self.workers.values().any(|w| {
            let other = w.review.binding.selection();
            (review.binding.billing() == Billing::Subscription
                && other.account == selection.account)
                || other.scope == selection.scope
        }) {
            return Err(Error::State);
        }
        if self.workers.len() >= self.limits.workers {
            return Err(Error::Limit);
        }
        self.next_worker = self.next_worker.checked_add(1).ok_or(Error::Overflow)?;
        let worker = self.handle(self.next_worker);
        let deadline_ms = now
            .checked_add(self.limits.startup_ms)
            .ok_or(Error::Overflow)?
            .min(review.expires_at_ms)
            .min(review.binding.valid_until_ms);
        let start = Start {
            worker,
            run: run.clone(),
            deadline_ms,
            surface: review.surface,
            release: review.release,
            profile_root: review.profile_root,
        };
        self.profiles.insert(
            account_index(&review.binding.selection().account),
            ProfileIdentity::from_review(&review),
        );
        self.threads
            .insert(thread.id().as_str().to_owned(), thread.clone());
        self.workers.insert(
            worker.id,
            Worker {
                thread,
                review,
                state: State::Starting(start.clone()),
                last_run: run.clone(),
                last_sequence: 0,
                last_evidence: None,
                uncertain: false,
                maintenance: None,
                dispatch_claimed: false,
                launch_claimed: false,
            },
        );
        self.seen_runs.insert(run.as_str().to_owned());
        Ok(Admission::Start(start))
    }
    fn check_observation(w: &Worker, obs: &Observation) -> bool {
        obs.release == w.review.release
            && obs.profile_root == w.review.profile_root
            && obs.native_identity == w.review.native_identity
            && obs.policy_revision == w.review.policy_revision
            && obs.sequence > w.last_sequence
            && w.last_evidence.as_ref() != Some(&obs.evidence)
    }
    fn record(w: &mut Worker, obs: Observation) {
        w.last_sequence = obs.sequence;
        w.last_evidence = Some(obs.evidence);
    }
    /// Revalidate live account and negotiated capabilities before dispatching
    /// the first run; no implicit permission to launch provider tools.
    pub fn ready(
        &mut self,
        now: u64,
        start: &Start,
        obs: Observation,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
    ) -> Result<Lease, Error> {
        self.advance(now)?;
        let w = self.worker(start.worker)?;
        if !matches!(&w.state, State::Starting(s) if s == start) || obs.worker != start.worker {
            return Err(Error::Stale);
        }
        if w.review
            .check(&w.thread, account, negotiated, now, true)
            .is_err()
        {
            Self::quarantine(self.worker_mut(start.worker)?, Uncertain::Revoked);
            return Err(Error::Denied);
        }
        if !Self::check_observation(w, &obs) {
            Self::quarantine(self.worker_mut(start.worker)?, Uncertain::IdentityMismatch);
            return Err(Error::Evidence);
        }
        let deadline_ms = now
            .checked_add(self.limits.run_ms)
            .ok_or(Error::Overflow)?
            .min(w.review.expires_at_ms)
            .min(w.review.binding.valid_until_ms);
        let lease = Lease {
            worker: start.worker,
            run: start.run.clone(),
            deadline_ms,
        };
        let w = self.worker_mut(start.worker)?;
        Self::record(w, obs);
        w.state = State::Running(lease.clone());
        Ok(lease)
    }
    /// Must be called at every new host-controlled dispatch or permission
    /// response. This cannot intercept native tools outside host control.
    pub fn revalidate(
        &mut self,
        now: u64,
        lease: &Lease,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        policy_revision: Digest,
    ) -> Result<(), Error> {
        self.advance(now)?;
        let w = self.worker(lease.worker)?;
        if !matches!(&w.state, State::Running(l) if l == lease) {
            return Err(Error::Stale);
        }
        if w.review.policy_revision != policy_revision
            || w.review
                .check(&w.thread, account, negotiated, now, true)
                .is_err()
        {
            Self::quarantine(self.worker_mut(lease.worker)?, Uncertain::Revoked);
            return Err(Error::Denied);
        }
        Ok(())
    }
    /// A clean outcome requires trusted evidence that the worker is idle,
    /// no tool/permission callback remains active, and the run is terminal.
    /// Host must verify those facts outside the pure contract.
    pub fn finish(
        &mut self,
        now: u64,
        lease: &Lease,
        outcome: Outcome,
        obs: Option<Observation>,
    ) -> Result<(), Error> {
        self.advance(now)?;
        let idle_ms = self.limits.idle_ms;
        let w = self.worker_mut(lease.worker)?;
        if !matches!(&w.state, State::Running(l) if l == lease) {
            return Err(Error::Stale);
        }
        if outcome == Outcome::Ambiguous {
            Self::quarantine(w, Uncertain::Ambiguous);
            return Ok(());
        }
        if w.maintenance.is_some() || w.dispatch_claimed {
            return Err(Error::State);
        }
        let Some(obs) = obs.filter(|o| o.worker == lease.worker && Self::check_observation(w, o))
        else {
            Self::quarantine(w, Uncertain::IdentityMismatch);
            return Err(Error::Evidence);
        };
        let until_ms = now
            .checked_add(idle_ms)
            .ok_or(Error::Overflow)?
            .min(w.review.expires_at_ms)
            .min(w.review.binding.valid_until_ms);
        Self::record(w, obs);
        w.state = State::Idle { until_ms };
        Ok(())
    }
    /// One maintenance claim per existing lifecycle lease, never a
    /// second worker or independent account grant. The host must route
    /// all native effects through its serialized per-chat dispatcher.
    pub(crate) fn claim_maintenance(
        &mut self,
        now: u64,
        lease: &Lease,
        session: &crate::compaction::Session,
        instance: u64,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
    ) -> Result<(), Error> {
        self.check_maintenance_identity(now, lease, session, account, negotiated)?;
        let w = self.worker_mut(lease.worker)?;
        if w.maintenance.is_some() || w.dispatch_claimed {
            return Err(Error::State);
        }
        w.maintenance = Some(instance);
        Ok(())
    }
    fn check_maintenance_identity(
        &mut self,
        now: u64,
        lease: &Lease,
        session: &crate::compaction::Session,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
    ) -> Result<(), Error> {
        self.revalidate(now, lease, account, negotiated, session.policy_revision)?;
        let w = self.worker(lease.worker)?;
        if w.thread != session.thread
            || w.review.surface != session.surface
            || w.review.release != session.release
        {
            return Err(Error::Stale);
        }
        Ok(())
    }
    pub(crate) fn check_maintenance(
        &mut self,
        now: u64,
        lease: &Lease,
        session: &crate::compaction::Session,
        instance: u64,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
    ) -> Result<(), Error> {
        self.check_maintenance_identity(now, lease, session, account, negotiated)?;
        if self.worker(lease.worker)?.maintenance != Some(instance) {
            return Err(Error::State);
        }
        Ok(())
    }
    pub(crate) fn finish_maintenance(
        &mut self,
        now: u64,
        lease: &Lease,
        instance: u64,
        outcome: Outcome,
        obs: Observation,
    ) -> Result<(), Error> {
        self.advance(now)?;
        let w = self.worker_mut(lease.worker)?;
        if !matches!(&w.state, State::Running(l) if l == lease) || w.maintenance != Some(instance) {
            return Err(Error::Stale);
        }
        w.maintenance = None;
        self.finish(now, lease, outcome, Some(obs))
    }
    /// Quarantine only the exact claimed lease. Late notifications must
    /// not touch a different incarnation or a later ordinary run.
    pub(crate) fn quarantine_maintenance(
        &mut self,
        now: u64,
        lease: &Lease,
        instance: u64,
    ) -> Result<(), Error> {
        self.advance(now)?;
        if let Ok(w) = self.worker_mut(lease.worker) {
            if matches!(&w.state, State::Running(current) if current == lease)
                && w.maintenance == Some(instance)
            {
                Self::quarantine(w, Uncertain::Ambiguous);
            }
        }
        Ok(())
    }
    /// The caller can inspect this hold before sending a normal turn.
    pub fn maintenance_claimed(&self, lease: &Lease) -> Result<bool, Error> {
        let w = self.worker(lease.worker)?;
        if !matches!(&w.state, State::Running(l) if l == lease) {
            return Err(Error::Stale);
        }
        Ok(w.maintenance.is_some())
    }
    fn stop_intent(&mut self, worker: WorkerId) -> Result<Stop, Error> {
        if matches!(self.worker(worker)?.state, State::Stopping(_)) {
            return Err(Error::State);
        }
        let deadline_ms = self
            .now
            .checked_add(self.limits.stop_ms)
            .ok_or(Error::Overflow)?;
        self.next_stop = self.next_stop.checked_add(1).ok_or(Error::Overflow)?;
        let stop = Stop {
            worker,
            attempt: self.next_stop,
            deadline_ms,
        };
        let w = self.worker_mut(worker)?;
        if matches!(w.state, State::Starting(_) | State::Running(_)) {
            w.uncertain = true;
        }
        w.state = State::Stopping(stop);
        Ok(stop)
    }
    /// A cancellation request does not prove that native cancellation has
    /// completed. Explicit stop is a distinct physical host action.
    pub fn cancel(&mut self, now: u64, lease: &Lease) -> Result<Stop, Error> {
        self.advance(now)?;
        let w = self.worker(lease.worker)?;
        if !matches!(&w.state, State::Running(l) if l == lease) {
            return Err(Error::Stale);
        }
        if w.review.binding.capabilities().cancellation != Support::Supported {
            return Err(Error::Denied);
        }
        self.stop_intent(lease.worker)
    }
    pub fn disconnect(&mut self, now: u64, worker: WorkerId) -> Result<(), Error> {
        self.advance(now)?;
        let w = self.worker_mut(worker)?;
        Self::quarantine(w, Uncertain::Disconnected);
        Ok(())
    }
    /// Explicit stop for a specific incarnation. Stop requests are never
    /// automatic retries of effects. Caller must supervise actual exit.
    pub fn stop(&mut self, now: u64, worker: WorkerId) -> Result<Stop, Error> {
        self.advance(now)?;
        self.stop_intent(worker)
    }
    /// One idle-expiry intent per call, no timers or background process.
    pub fn expire_idle(&mut self, now: u64) -> Result<Option<Stop>, Error> {
        self.advance(now)?;
        let id = self.workers.iter().find_map(|(id, w)| {
            matches!(w.state, State::Idle { until_ms } if now >= until_ms).then_some(*id)
        });
        id.map(|id| self.stop_intent(self.handle(id))).transpose()
    }
    /// Revoke all workers for exactly the selected account. No fallback to
    /// another account or provider, no automatic retry. Physical stop remains
    /// explicit. In-flight native effects may already have occurred.
    pub fn revoke(&mut self, now: u64, account: &AccountKey) -> Result<Vec<WorkerId>, Error> {
        self.advance(now)?;
        let key = account_index(account);
        let full = !self.revoked.contains(&key) && self.revoked.len() >= MAX_RUN_IDS;
        if full {
            self.admission_blocked = true;
        }
        // Latch revocation even after the last worker is gone. This lab
        // has no authenticated re-enrollment; a new reconciled epoch is
        // required rather than trusting a formerly valid snapshot.
        if !full {
            self.revoked.insert(key);
        }
        let mut affected = Vec::new();
        for (id, w) in &mut self.workers {
            if &w.review.binding.selection().account == account {
                // Do not invalidate an already-issued physical stop
                // receipt when revocation arrives during shutdown.
                if matches!(w.state, State::Stopping(_)) {
                    w.uncertain = true;
                } else {
                    Self::quarantine(w, Uncertain::Revoked);
                }
                affected.push(WorkerId {
                    epoch: self.epoch,
                    id: *id,
                });
            }
        }
        if full {
            return Err(Error::Limit);
        }
        Ok(affected)
    }
    /// Retire an admitted reservation which never claimed a launch.
    /// The principal has independently verified absence of processes and
    /// callbacks. A claimed launch must use the physical retirement path.
    pub(crate) fn abandon_unlaunched(
        &mut self,
        now: u64,
        worker: WorkerId,
        thread: &ThreadBinding,
        run: &RunId,
        evidence: EvidenceId,
    ) -> Result<(), Error> {
        self.advance(now)?;
        let w = self.worker_mut(worker)?;
        if w.review.surface != Surface::CodexAppServer
            || &w.thread != thread
            || &w.last_run != run
            || w.launch_claimed
            || w.dispatch_claimed
            || !matches!(&w.state, State::Starting(_) | State::Quarantined(_))
        {
            return Err(Error::Denied);
        }
        Self::quarantine(w, Uncertain::Ambiguous);
        self.exit(
            now,
            Exit {
                worker,
                resources_released: true,
                evidence,
            },
        )
    }

    /// Process exit alone does not establish that all descendants and
    /// callbacks are gone. Trusted physical cleanup is mandatory.
    pub fn exit(&mut self, now: u64, receipt: Exit) -> Result<(), Error> {
        self.advance(now)?;
        let w = self.worker(receipt.worker)?;
        if !receipt.resources_released || w.last_evidence.as_ref() == Some(&receipt.evidence) {
            return Err(Error::Evidence);
        }
        let unresolved = w.uncertain || matches!(w.state, State::Starting(_) | State::Running(_));
        if unresolved {
            let retired = Retired {
                worker: receipt.worker,
                account: w.review.binding.selection().account.clone(),
                thread: w.thread.clone(),
                run: w.last_run.clone(),
                exit_evidence: receipt.evidence,
                reconciliation: None,
            };
            self.retired.insert(receipt.worker.id, retired);
        }
        self.workers
            .remove(&receipt.worker.id)
            .ok_or(Error::Stale)?;
        Ok(())
    }
    /// Review exact retired incarnation/run. No replay, no re-opening a
    /// terminal run, no transfer of native history between accounts.
    pub fn reconcile(&mut self, receipt: Reconcile, confirmed: bool) -> Result<(), Error> {
        if !confirmed || !receipt.effects_resolved || receipt.worker.epoch != self.epoch {
            return Err(Error::Denied);
        }
        let r = self
            .retired
            .get_mut(&receipt.worker.id)
            .ok_or(Error::Stale)?;
        if r.run != receipt.run || r.reconciliation.is_some() || r.exit_evidence == receipt.evidence
        {
            return Err(Error::Stale);
        }
        r.reconciliation = Some(receipt.evidence);
        Ok(())
    }
}
