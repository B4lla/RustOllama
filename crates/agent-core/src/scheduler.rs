//! F16 isolated scheduler contract. No timers, storage, execution, or authority.
//! All inputs (including calendar occurrences, clock and release evidence) are
//! supplied by the trusted host. A lease is a correlation key, not permission.
use crate::Revision;
use ai_tool_broker::Scope;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
pub mod control;
pub mod coordinator;
pub mod durable;
#[cfg(feature = "scheduler-lab-calendar")]
pub mod maintenance;
pub mod presentation;
pub mod timeline;
use control::Control;
use coordinator::SharedPolicy;
use timeline::{CalendarPlan, Lineage, LinkKind};
#[cfg(feature = "scheduler-lab-calendar")]
pub mod calendar;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Scope,
    Duplicate,
    Missing,
    Clock,
    State,
    Denied,
    Limit,
    Stale,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Missed {
    Skip,
    /// Legacy lab contract, retained for wire compatibility. New calendar
    /// consumers should select an explicit grace or Skip.
    RunOnce,
    RunOnceWithin {
        grace_ms: u64,
    },
}
impl Missed {
    fn coalesces(self) -> bool {
        !matches!(self, Self::Skip)
    }
    fn first_deadline(self, o: Occurrence) -> Option<u64> {
        match self {
            Self::Skip => Some(o.latest_start_ms),
            Self::RunOnce => None,
            Self::RunOnceWithin { grace_ms } => {
                Some(o.latest_start_ms.max(o.due_ms.saturating_add(grace_ms)))
            }
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Context {
    Live,
    Snapshot(Revision),
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Target {
    Local { model: String },
    Provider { model: String, account: String },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MoneyLimit {
    pub currency: String,
    pub micros: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Occurrence {
    pub due_ms: u64,
    pub latest_start_ms: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Job {
    pub id: String,
    pub revision: Revision,
    pub policy: Revision,
    pub prompt: Revision,
    pub target: Target,
    pub context: Context,
    pub timezone: String,
    pub recurring: bool,
    pub occurrences: Vec<Occurrence>,
    pub missed: Missed,
    pub expires_ms: u64,
    pub max_tokens: u64,
    pub max_runtime_ms: u64,
    pub cost: Option<MoneyLimit>,
    /// Total attempts, including the first; retries only before dispatch.
    pub max_attempts: u32,
    pub retry_delay_ms: u64,
    pub notify_local: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum State {
    Pending,
    Claimed,
    Running,
    CancelRequested,
    Unknown,
    Succeeded,
    Failed,
    Skipped,
    Cancelled,
    Expired,
}
impl State {
    fn occupies_slot(self) -> bool {
        matches!(
            self,
            Self::Claimed | Self::Running | Self::CancelRequested | Self::Unknown
        )
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lease {
    pub job: String,
    pub due_ms: u64,
    pub attempt: u32,
    pub worker: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Success,
    Failure,
    Cancelled,
}
/// Host revalidates the exact configuration and live permission/account state
/// before both claim and dispatch. Destructive tools still require live review.
pub struct Authorization {
    pub scope: Scope,
    pub job: String,
    pub revision: Revision,
    pub policy: Revision,
    pub target: Target,
    pub preapproved: bool,
    pub valid_until_ms: u64,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    occurrence: Occurrence,
    state: State,
    attempt: u32,
    retry_at: u64,
    lease: Option<Lease>,
    lease_until: u64,
    run_until: u64,
}
#[derive(Clone)]
struct Entry {
    job: Job,
    paused: bool,
    records: BTreeMap<u64, Record>,
    plan: Option<CalendarPlan>,
    lineage: Option<Lineage>,
    control: Option<Control>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplacementPreview {
    pub old_job: String,
    pub old_revision: Revision,
    pub new_job: String,
    pub new_revision: Revision,
    pub cancel_pending: Vec<u64>,
    pub retain_terminal: Vec<u64>,
    pub new_occurrences: Vec<u64>,
}
/// Finite calendar horizon; host resolves TZ IANA/DST outside this module.
/// Each (job ID, UTC due) remains reserved until the instance is dropped.
#[derive(Clone)]
pub struct Scheduler {
    scope: Scope,
    now: u64,
    parallel: usize,
    clock_blocked: bool,
    jobs: BTreeMap<String, Entry>,
    shared: Option<SharedPolicy>,
}
fn id_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}
fn text_ok(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 256 && !s.chars().any(char::is_control)
}
impl Job {
    fn valid(&self, now: u64) -> bool {
        let target_ok = match &self.target {
            Target::Local { model } => text_ok(model),
            Target::Provider { model, account } => {
                text_ok(model) && id_ok(account) && self.cost.is_some()
            }
        };
        let cost_ok = self.cost.as_ref().is_none_or(|c| {
            c.currency.len() == 3
                && c.currency.bytes().all(|b| b.is_ascii_uppercase())
                && c.micros > 0
        });
        id_ok(&self.id)
            && self.revision != [0; 32]
            && self.policy != [0; 32]
            && self.prompt != [0; 32]
            && !matches!(self.context, Context::Snapshot(r) if r == [0; 32])
            && target_ok
            && cost_ok
            && text_ok(&self.timezone)
            && self.expires_ms > now
            && !matches!(self.missed, Missed::RunOnceWithin { grace_ms: 0 })
            && (match self.missed {
                Missed::RunOnceWithin { grace_ms } => self
                    .occurrences
                    .iter()
                    .all(|o| o.due_ms.checked_add(grace_ms).is_some()),
                _ => true,
            })
            && self.max_tokens > 0
            && self.max_runtime_ms > 0
            && (1..=16).contains(&self.max_attempts)
            && self.retry_delay_ms > 0
            && (1..=128).contains(&self.occurrences.len())
            && (self.recurring || self.occurrences.len() == 1)
            && self
                .occurrences
                .windows(2)
                .all(|w| w[0].due_ms < w[1].due_ms)
            && self
                .occurrences
                .iter()
                .all(|o| o.due_ms <= o.latest_start_ms && o.latest_start_ms < self.expires_ms)
    }
}
impl Scheduler {
    pub fn new(scope: Scope, now: u64, parallel: usize) -> Result<Self, Error> {
        if !(1..=32).contains(&parallel) {
            return Err(Error::Limit);
        }
        Ok(Self {
            scope,
            now,
            parallel,
            clock_blocked: false,
            jobs: BTreeMap::new(),
            shared: None,
        })
    }
    fn check(&self, scope: &Scope) -> Result<(), Error> {
        if self.scope != *scope {
            Err(Error::Scope)
        } else {
            Ok(())
        }
    }
    pub fn register(&mut self, scope: &Scope, job: Job) -> Result<(), Error> {
        self.check(scope)?;
        if self.clock_blocked {
            return Err(Error::Clock);
        }
        if !job.valid(self.now) {
            return Err(Error::Invalid);
        }
        if self.jobs.contains_key(&job.id) {
            return Err(Error::Duplicate);
        }
        if self.jobs.len() >= 128 {
            return Err(Error::Limit);
        }
        let records = job
            .occurrences
            .iter()
            .map(|&o| {
                (
                    o.due_ms,
                    Record {
                        occurrence: o,
                        state: State::Pending,
                        attempt: 0,
                        retry_at: o.due_ms,
                        lease: None,
                        lease_until: 0,
                        run_until: 0,
                    },
                )
            })
            .collect();
        self.jobs.insert(
            job.id.clone(),
            Entry {
                job,
                paused: false,
                records,
                plan: None,
                lineage: None,
                control: None,
            },
        );
        self.refresh();
        Ok(())
    }
    /// Conservative laboratory reschedule: a fresh ID and revision, future
    /// dates only, no active/uncertain lease. Retain all old identities.
    /// No grant is copied; the replacement starts paused.
    pub fn preview_replacement(
        &self,
        scope: &Scope,
        old: &str,
        expected: Revision,
        new: &Job,
    ) -> Result<ReplacementPreview, Error> {
        self.check(scope)?;
        if self.clock_blocked {
            return Err(Error::Clock);
        }
        let entry = self.jobs.get(old).ok_or(Error::Missing)?;
        if entry.job.revision != expected {
            return Err(Error::Stale);
        }
        if self.has_successor(old) || entry.control.is_some() {
            return Err(Error::State);
        }
        if !new.valid(self.now)
            || new.id == old
            || new.revision == expected
            || new.occurrences.iter().any(|o| o.due_ms <= self.now)
        {
            return Err(Error::Invalid);
        }
        if self.jobs.contains_key(&new.id) {
            return Err(Error::Duplicate);
        }
        if self.jobs.len() >= 128 {
            return Err(Error::Limit);
        }
        if entry.records.values().any(|r| r.state.occupies_slot()) {
            return Err(Error::State);
        }
        let mut cancel_pending = Vec::new();
        let mut retain_terminal = Vec::new();
        for r in entry.records.values() {
            if r.state == State::Pending {
                cancel_pending.push(r.occurrence.due_ms);
            } else {
                retain_terminal.push(r.occurrence.due_ms);
            }
        }
        // No repeated replacement of an already retired job and no replay of
        // old terminal dates, including manually cancelled future dates.
        if cancel_pending.is_empty()
            || new.occurrences.iter().any(|o| {
                retain_terminal.binary_search(&o.due_ms).is_ok()
                    || self.ancestor_has_due(old, o.due_ms)
            })
        {
            return Err(Error::State);
        }
        Ok(ReplacementPreview {
            old_job: old.into(),
            old_revision: expected,
            new_job: new.id.clone(),
            new_revision: new.revision,
            cancel_pending,
            retain_terminal,
            new_occurrences: new.occurrences.iter().map(|o| o.due_ms).collect(),
        })
    }

    /// Recompute the preview at application; no partial mutation on rejection.
    /// This is atomic in memory and through DurableScheduler, not authorization.
    pub fn replace_pending(
        &mut self,
        scope: &Scope,
        old: &str,
        expected: Revision,
        new: Job,
    ) -> Result<ReplacementPreview, Error> {
        let preview = self.preview_replacement(scope, old, expected, &new)?;
        // Both existing and new entries are known, distinct and validated.
        let records = new
            .occurrences
            .iter()
            .map(|&o| {
                (
                    o.due_ms,
                    Record {
                        occurrence: o,
                        state: State::Pending,
                        attempt: 0,
                        retry_at: o.due_ms,
                        lease: None,
                        lease_until: 0,
                        run_until: 0,
                    },
                )
            })
            .collect();
        let entry = self.jobs.get_mut(old).ok_or(Error::Missing)?;
        entry.paused = true;
        for r in entry.records.values_mut() {
            if r.state == State::Pending {
                r.state = State::Cancelled;
            }
        }
        self.jobs.insert(
            new.id.clone(),
            Entry {
                job: new,
                paused: true,
                records,
                plan: None,
                lineage: Some(Lineage {
                    predecessor: old.into(),
                    predecessor_revision: expected,
                    kind: LinkKind::Replacement,
                }),
                control: None,
            },
        );
        Ok(preview)
    }

    /// Advance wall clock supplied by host. Backwards time fails closed; the
    /// production host must use monotonic deadlines and handle clock changes.
    pub fn advance(&mut self, now: u64) -> Result<(), Error> {
        if now < self.now {
            self.clock_blocked = true;
            self.quarantine_controlled();
            return Err(Error::Clock);
        }
        self.now = now;
        self.clock_blocked = false;
        self.refresh();
        Ok(())
    }
    fn refresh(&mut self) {
        let now = self.now;
        for entry in self.jobs.values_mut() {
            let latest_due = entry
                .records
                .values()
                .filter(|r| r.occurrence.due_ms <= now)
                .map(|r| r.occurrence.due_ms)
                .max();
            for r in entry.records.values_mut() {
                match r.state {
                    State::Pending if now >= entry.job.expires_ms => r.state = State::Expired,
                    State::Pending if r.occurrence.due_ms <= now && r.attempt == 0 => {
                        if entry
                            .job
                            .missed
                            .first_deadline(r.occurrence)
                            .is_some_and(|end| now > end)
                            || (entry.job.missed.coalesces()
                                && Some(r.occurrence.due_ms) != latest_due)
                        {
                            r.state = State::Skipped;
                        }
                    }
                    State::Pending if r.attempt > 0 && now > r.occurrence.latest_start_ms => {
                        r.state = State::Expired
                    }
                    State::Pending
                        if entry.job.missed.coalesces()
                            && r.occurrence.due_ms <= now
                            && Some(r.occurrence.due_ms) != latest_due =>
                    {
                        r.state = State::Skipped
                    }
                    State::Claimed | State::Running | State::CancelRequested
                        if now >= r.lease_until =>
                    {
                        r.state = State::Unknown
                    }
                    State::Claimed if now >= entry.job.expires_ms => {
                        r.state = State::CancelRequested
                    }
                    State::Running if now >= r.run_until || now >= entry.job.expires_ms => {
                        r.state = State::CancelRequested
                    }
                    _ => {}
                }
            }
        }
        self.refresh_control();
    }
    pub fn state(&self, scope: &Scope, job: &str, due: u64) -> Result<State, Error> {
        self.check(scope)?;
        Ok(self
            .jobs
            .get(job)
            .and_then(|e| e.records.get(&due))
            .ok_or(Error::Missing)?
            .state)
    }
    /// Earliest strictly future transition. Handle ready() and external
    /// capacity/authorization changes as events, not by spinning on due work.
    pub fn next_wakeup(&self, scope: &Scope) -> Result<Option<u64>, Error> {
        self.check(scope)?;
        if self.clock_blocked {
            return Err(Error::Clock);
        }
        let mut next = None;
        let mut consider = |t: u64| {
            if t > self.now {
                next = Some(next.map_or(t, |old: u64| old.min(t)));
            }
        };
        for e in self.jobs.values() {
            if let Some(c) = &e.control {
                for t in c.wall_events(self.now) {
                    consider(t);
                }
            }
            for r in e.records.values() {
                match r.state {
                    State::Pending => {
                        consider(e.job.expires_ms);
                        consider(r.occurrence.due_ms);
                        if !e.paused {
                            consider(r.retry_at);
                        }
                        let end = if r.attempt > 0 {
                            Some(r.occurrence.latest_start_ms)
                        } else {
                            e.job.missed.first_deadline(r.occurrence)
                        };
                        if let Some(t) = end.and_then(|v| v.checked_add(1)) {
                            consider(t);
                        }
                    }
                    State::Claimed => {
                        consider(r.lease_until);
                        consider(e.job.expires_ms);
                    }
                    State::CancelRequested => consider(r.lease_until),
                    State::Running => {
                        consider(r.lease_until);
                        consider(r.run_until);
                        consider(e.job.expires_ms);
                    }
                    _ => {}
                }
            }
        }
        Ok(next)
    }
    /// Snapshot of dispatch candidates. Capacity and authorization are checked
    /// again by claim. Ordered by ready time, then job ID and occurrence.
    pub fn ready(&self, scope: &Scope) -> Result<Vec<(String, u64)>, Error> {
        self.check(scope)?;
        if self.clock_blocked {
            return Err(Error::Clock);
        }
        if self.shared.as_ref().is_some_and(|p| p.draining) {
            return Ok(Vec::new());
        }
        let occupied = self
            .jobs
            .values()
            .flat_map(|e| e.records.values())
            .filter(|r| r.state.occupies_slot())
            .count();
        if occupied >= self.parallel {
            return Ok(Vec::new());
        }
        let mut candidates = Vec::new();
        for (id, e) in &self.jobs {
            if e.paused
                || e.records.values().any(|r| r.state.occupies_slot())
                || !self.shared_allows(&e.job)
            {
                continue;
            }
            for r in e.records.values() {
                if r.state == State::Pending
                    && r.retry_at <= self.now
                    && e.control.as_ref().map_or(self.shared.is_none(), |c| {
                        c.eligible(&e.job, r.occurrence.due_ms, self.now)
                    })
                {
                    candidates.push((r.retry_at, id.clone(), r.occurrence.due_ms));
                }
            }
        }
        candidates.sort();
        Ok(candidates
            .into_iter()
            .map(|(_, id, due)| (id, due))
            .collect())
    }
    pub fn pause(&mut self, scope: &Scope, job: &str, paused: bool) -> Result<(), Error> {
        self.check(scope)?;
        if !paused && self.has_successor(job) {
            return Err(Error::State);
        }
        self.jobs.get_mut(job).ok_or(Error::Missing)?.paused = paused;
        self.refresh();
        Ok(())
    }
    fn authorized(scope: &Scope, entry: &Entry, auth: &Authorization, now: u64) -> bool {
        auth.scope == *scope
            && auth.job == entry.job.id
            && auth.revision == entry.job.revision
            && auth.policy == entry.job.policy
            && auth.target == entry.job.target
            && auth.preapproved
            && now < auth.valid_until_ms
            && now < entry.job.expires_ms
    }
    pub fn claim(
        &mut self,
        scope: &Scope,
        job: &str,
        due: u64,
        worker: &str,
        lease_ms: u64,
        auth: &Authorization,
    ) -> Result<Lease, Error> {
        self.check(scope)?;
        if self.shared.is_some() || self.jobs.get(job).is_some_and(|e| e.control.is_some()) {
            return Err(Error::Denied);
        }
        self.claim_inner(scope, job, due, worker, lease_ms, auth)
    }
    fn claim_inner(
        &mut self,
        scope: &Scope,
        job: &str,
        due: u64,
        worker: &str,
        lease_ms: u64,
        auth: &Authorization,
    ) -> Result<Lease, Error> {
        self.check(scope)?;
        if self.clock_blocked {
            return Err(Error::Clock);
        }
        self.refresh();
        if !id_ok(worker) || lease_ms == 0 {
            return Err(Error::Invalid);
        }
        let until = self.now.checked_add(lease_ms).ok_or(Error::Invalid)?;
        let occupied = self
            .jobs
            .values()
            .flat_map(|e| e.records.values())
            .filter(|r| r.state.occupies_slot())
            .count();
        if occupied >= self.parallel {
            return Err(Error::Limit);
        }
        if self
            .jobs
            .values()
            .flat_map(|e| e.records.values())
            .any(|r| {
                r.state.occupies_slot() && r.lease.as_ref().is_some_and(|l| l.worker == worker)
            })
        {
            return Err(Error::Limit);
        }
        let entry = self.jobs.get_mut(job).ok_or(Error::Missing)?;
        if entry.paused || entry.records.values().any(|r| r.state.occupies_slot()) {
            return Err(Error::State);
        }
        if !Self::authorized(scope, entry, auth, self.now) {
            return Err(Error::Denied);
        }
        let r = entry.records.get_mut(&due).ok_or(Error::Missing)?;
        if r.state != State::Pending || self.now < r.retry_at || r.attempt >= entry.job.max_attempts
        {
            return Err(Error::State);
        }
        r.attempt += 1;
        let lease = Lease {
            job: job.into(),
            due_ms: due,
            attempt: r.attempt,
            worker: worker.into(),
        };
        r.lease = Some(lease.clone());
        r.lease_until = until;
        r.state = State::Claimed;
        Ok(lease)
    }
    fn record_mut<'a>(entry: &'a mut Entry, lease: &Lease) -> Result<&'a mut Record, Error> {
        let r = entry.records.get_mut(&lease.due_ms).ok_or(Error::Missing)?;
        if r.lease.as_ref() != Some(lease) {
            return Err(Error::Stale);
        }
        Ok(r)
    }
    pub fn start(
        &mut self,
        scope: &Scope,
        lease: &Lease,
        auth: &Authorization,
    ) -> Result<(), Error> {
        self.check(scope)?;
        if self.shared.is_some()
            || self
                .jobs
                .get(&lease.job)
                .is_some_and(|e| e.control.is_some())
        {
            return Err(Error::Denied);
        }
        self.start_inner(scope, lease, auth)
    }
    fn start_inner(
        &mut self,
        scope: &Scope,
        lease: &Lease,
        auth: &Authorization,
    ) -> Result<(), Error> {
        self.check(scope)?;
        if self.clock_blocked {
            return Err(Error::Clock);
        }
        self.refresh();
        let e = self.jobs.get_mut(&lease.job).ok_or(Error::Missing)?;
        if e.paused || !Self::authorized(scope, e, auth, self.now) {
            return Err(Error::Denied);
        }
        let deadline = self
            .now
            .checked_add(e.job.max_runtime_ms)
            .ok_or(Error::Invalid)?
            .min(e.job.expires_ms)
            .min(auth.valid_until_ms);
        let missed = e.job.missed;
        let latest_due = e
            .records
            .range(..=self.now)
            .next_back()
            .map(|(due, _)| *due);
        let r = Self::record_mut(e, lease)?;
        if r.state != State::Claimed {
            return Err(Error::State);
        }
        let end = if r.attempt > 1 {
            Some(r.occurrence.latest_start_ms)
        } else {
            missed.first_deadline(r.occurrence)
        };
        if end.is_some_and(|end| self.now > end)
            || (missed.coalesces() && latest_due != Some(r.occurrence.due_ms))
        {
            return Err(Error::Denied);
        }
        r.run_until = deadline;
        r.state = State::Running;
        Ok(())
    }
    /// Revalidate a live dispatch without extending deadlines or leases.
    /// The host must stop effects on any error and reconcile before reuse.
    pub fn authorize_running(
        &mut self,
        scope: &Scope,
        lease: &Lease,
        auth: &Authorization,
    ) -> Result<(), Error> {
        self.check(scope)?;
        // The F20 legacy bridge must not bypass F16 controlled admission.
        if self.shared.is_some()
            || self
                .jobs
                .get(&lease.job)
                .is_some_and(|e| e.control.is_some())
        {
            return Err(Error::Denied);
        }
        if self.clock_blocked {
            return Err(Error::Clock);
        }
        self.refresh();
        let e = self.jobs.get_mut(&lease.job).ok_or(Error::Missing)?;
        if e.paused || !Self::authorized(scope, e, auth, self.now) {
            return Err(Error::Denied);
        }
        let r = Self::record_mut(e, lease)?;
        if r.state != State::Running {
            return Err(Error::State);
        }
        r.run_until = r.run_until.min(auth.valid_until_ms);
        Ok(())
    }

    /// Renew an unexpired lease with fresh host authorization. A stale or
    /// quarantined lease cannot be resurrected. Runtime deadline never extends.
    pub fn renew(
        &mut self,
        scope: &Scope,
        lease: &Lease,
        lease_ms: u64,
        auth: &Authorization,
    ) -> Result<(), Error> {
        self.check(scope)?;
        if self.shared.is_some()
            || self
                .jobs
                .get(&lease.job)
                .is_some_and(|e| e.control.is_some())
        {
            return Err(Error::Denied);
        }
        self.renew_inner(scope, lease, lease_ms, auth)
    }
    fn renew_inner(
        &mut self,
        scope: &Scope,
        lease: &Lease,
        lease_ms: u64,
        auth: &Authorization,
    ) -> Result<(), Error> {
        self.check(scope)?;
        if self.clock_blocked {
            return Err(Error::Clock);
        }
        self.refresh();
        if lease_ms == 0 {
            return Err(Error::Invalid);
        }
        let e = self.jobs.get_mut(&lease.job).ok_or(Error::Missing)?;
        if !Self::authorized(scope, e, auth, self.now) {
            return Err(Error::Denied);
        }
        let until = self.now.checked_add(lease_ms).ok_or(Error::Invalid)?;
        let r = Self::record_mut(e, lease)?;
        if !matches!(r.state, State::Claimed | State::Running) {
            return Err(Error::State);
        }
        if r.state == State::Running {
            r.run_until = r.run_until.min(auth.valid_until_ms);
        }
        r.lease_until = until;
        Ok(())
    }
    /// Only call after a trusted supervisor proves nothing was dispatched and
    /// releases the worker. Never retry a Running or Unknown execution.
    pub fn reject_before_dispatch(&mut self, scope: &Scope, lease: &Lease) -> Result<(), Error> {
        self.check(scope)?;
        if self.shared.is_some()
            || self
                .jobs
                .get(&lease.job)
                .is_some_and(|e| e.control.is_some())
        {
            return Err(Error::Denied);
        }
        self.reject_before_dispatch_inner(scope, lease)
    }
    fn reject_before_dispatch_inner(&mut self, scope: &Scope, lease: &Lease) -> Result<(), Error> {
        self.check(scope)?;
        if self.clock_blocked {
            return Err(Error::Clock);
        }
        self.refresh();
        let e = self.jobs.get_mut(&lease.job).ok_or(Error::Missing)?;
        let retry = self
            .now
            .checked_add(e.job.retry_delay_ms)
            .ok_or(Error::Invalid)?;
        let max_attempts = e.job.max_attempts;
        let expires = e.job.expires_ms;
        let r = Self::record_mut(e, lease)?;
        if r.state != State::Claimed {
            return Err(Error::State);
        }
        r.state =
            if r.attempt < max_attempts && retry <= r.occurrence.latest_start_ms && retry < expires
            {
                State::Pending
            } else {
                State::Failed
            };
        r.retry_at = retry;
        r.lease = None;
        Ok(())
    }
    pub fn cancel(&mut self, scope: &Scope, job: &str, due: u64) -> Result<(), Error> {
        self.check(scope)?;
        let r = self
            .jobs
            .get_mut(job)
            .and_then(|e| e.records.get_mut(&due))
            .ok_or(Error::Missing)?;
        match r.state {
            State::Pending => r.state = State::Cancelled,
            State::Claimed | State::Running => r.state = State::CancelRequested,
            State::CancelRequested | State::Unknown => {}
            _ => return Err(Error::State),
        }
        Ok(())
    }
    /// Recovery quarantines all live leases; no automatic replay or slot reuse.
    /// Persistence and reconstruction of this exact state are host work.
    pub fn recover(&mut self, scope: &Scope) -> Result<(), Error> {
        self.check(scope)?;
        for r in self.jobs.values_mut().flat_map(|e| e.records.values_mut()) {
            if r.state.occupies_slot() {
                r.state = State::Unknown;
            }
        }
        Ok(())
    }
    /// Restore a positively released distributed occurrence after restart.
    /// Only the F20 durable completion adapter may call this. A different
    /// revision, live lease or prior attempt is not silently overwritten.
    #[cfg(all(unix, feature = "agent-distributed-lab"))]
    pub(crate) fn restore_distributed_result(
        &mut self,
        scope: &Scope,
        binding: &ai_runtime_llamacpp::rpc_store::ScheduleBinding,
        outcome: Outcome,
    ) -> Result<(), Error> {
        self.check(scope)?;
        // Controlled F16 attempts require their own durable reconciliation.
        if self.shared.is_some()
            || self
                .jobs
                .get(&binding.job)
                .is_some_and(|e| e.control.is_some())
        {
            return Err(Error::Denied);
        }
        let entry = self.jobs.get_mut(&binding.job).ok_or(Error::Missing)?;
        if entry.job.revision != binding.revision
            || entry.job.policy != binding.policy
            || !matches!(&entry.job.target, Target::Local { .. })
            || binding.attempt == 0
            || binding.attempt > entry.job.max_attempts
        {
            return Err(Error::Stale);
        }
        let record = entry
            .records
            .get_mut(&binding.due_ms)
            .ok_or(Error::Missing)?;
        let terminal = match outcome {
            Outcome::Success => State::Succeeded,
            Outcome::Failure => State::Failed,
            Outcome::Cancelled => State::Cancelled,
        };
        if record.state == terminal && record.attempt == binding.attempt && record.lease.is_none() {
            return Ok(());
        }
        let restored = record.attempt == 0
            && record.lease.is_none()
            && matches!(
                record.state,
                State::Pending | State::Skipped | State::Expired
            );
        let exact_lease = record.lease.as_ref().is_some_and(|lease| {
            lease.job == binding.job
                && lease.due_ms == binding.due_ms
                && lease.attempt == binding.attempt
                && lease.worker == binding.worker
        }) && record.state.occupies_slot();
        if !restored && !exact_lease {
            return Err(Error::State);
        }
        record.attempt = binding.attempt;
        record.state = terminal;
        record.lease = None;
        Ok(())
    }

    /// Host must prove worker exit/release and outcome for this exact lease.
    pub fn reconcile(
        &mut self,
        scope: &Scope,
        lease: &Lease,
        outcome: Outcome,
        released: bool,
    ) -> Result<(), Error> {
        self.check(scope)?;
        if self.shared.is_some()
            || self
                .jobs
                .get(&lease.job)
                .is_some_and(|e| e.control.is_some())
        {
            return Err(Error::Denied);
        }
        self.reconcile_inner(scope, lease, outcome, released)
    }
    fn reconcile_inner(
        &mut self,
        scope: &Scope,
        lease: &Lease,
        outcome: Outcome,
        released: bool,
    ) -> Result<(), Error> {
        self.check(scope)?;
        if !released {
            return Err(Error::Denied);
        }
        let e = self.jobs.get_mut(&lease.job).ok_or(Error::Missing)?;
        let r = Self::record_mut(e, lease)?;
        if !matches!(
            r.state,
            State::Running | State::CancelRequested | State::Unknown
        ) {
            return Err(Error::State);
        }
        r.state = match outcome {
            Outcome::Success => State::Succeeded,
            Outcome::Failure => State::Failed,
            Outcome::Cancelled => State::Cancelled,
        };
        r.lease = None;
        Ok(())
    }
}
