//! F16 coordinator contract. No OS timers, IPC, sockets, processes or
//! provider calls. All inventory/evidence is supplied by a trusted host.
use super::control::{Budget, ClaimRequest, ClockSample, Fence, HEARTBEAT_MS, LiveEvidence};
use super::{Error, Job, Scheduler, State, Target, id_ok, text_ok};
use ai_tool_broker::Scope;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_WORKERS: usize = 128;
pub const MAX_OFFERS: usize = 512;
pub const MAX_ATTENTION: usize = 32;

/// Immutable lifetime reservation limit for one exact scheduler scope.
/// Drain is reversible only through explicit resume; restore drains.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SharedPolicy {
    pub(super) budget: Budget,
    pub(super) draining: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SharedInfo {
    pub budget: Budget,
    pub charged_tokens: u64,
    pub charged_runtime_ms: u64,
    pub draining: bool,
    pub occupied: usize,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Availability {
    Idle,
    Busy,
    Offline,
    Unknown,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worker {
    pub id: String,
    pub session: String,
    pub monotonic_ms: u64,
    pub availability: Availability,
    /// Host-defined order, lower first. No performance inferred from labels.
    pub preference: u16,
    pub targets: Vec<Target>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub job: String,
    pub due_ms: u64,
    pub grant: String,
    pub worker: String,
    pub session: String,
    pub evidence: LiveEvidence,
}
/// Inventory is a complete observation at one wall time. Missing worker is
/// unavailable, never evidence of physical release. Offers are exact and
/// not persisted; the broker must regenerate them for each dispatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inventory {
    pub wall_ms: u64,
    pub broker_online: bool,
    pub interactive_waiting: bool,
    pub workers: Vec<Worker>,
    pub offers: Vec<Offer>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttentionKind {
    Reconcile,
    WorkerLost,
    Cancel,
    Heartbeat,
    ObserveDeadline,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attention {
    pub fence: Fence,
    pub kind: AttentionKind,
    /// Present only if the matching worker session can be observed.
    pub clock: Option<ClockSample>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocked {
    Draining,
    Clock,
    BrokerOffline,
    Interactive,
    Capacity,
    SharedBudget,
    NoReady,
    NoEligibleWorker,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wait {
    /// Host converts UTC to its local timer and rechecks on wake.
    WallAt(u64),
    /// Relative delay from the current inventory, not comparable absolute
    /// monotonic timestamps across different hosts.
    MonotonicAfter(u64),
    /// Wait for inventory, authorization, capacity, UI or shutdown event.
    ExternalEvent,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub dispatch: Option<ClaimRequest>,
    pub blocked: Option<Blocked>,
    pub attention: Vec<Attention>,
    pub wait: Wait,
    pub shared: SharedInfo,
    /// True only when draining and no slot occupied; not OS shutdown proof.
    pub drain_complete: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    pub generation: u64,
    pub plan: Plan,
}

fn valid_target(t: &Target) -> bool {
    match t {
        Target::Local { model } => text_ok(model),
        Target::Provider { model, account } => text_ok(model) && id_ok(account),
    }
}
impl Inventory {
    pub(super) fn validate(&self) -> Result<BTreeMap<&str, &Worker>, Error> {
        if self.workers.len() > MAX_WORKERS || self.offers.len() > MAX_OFFERS {
            return Err(Error::Limit);
        }
        let mut workers = BTreeMap::new();
        for w in &self.workers {
            if !id_ok(&w.id)
                || !id_ok(&w.session)
                || w.targets.len() > 64
                || !w.targets.iter().all(valid_target)
                || workers.insert(w.id.as_str(), w).is_some()
            {
                return Err(Error::Invalid);
            }
        }
        let mut offers = BTreeSet::new();
        for o in &self.offers {
            if !id_ok(&o.job)
                || !id_ok(&o.grant)
                || !id_ok(&o.worker)
                || !id_ok(&o.session)
                || !offers.insert((&o.job, o.due_ms, &o.grant, &o.worker, &o.session))
            {
                return Err(Error::Invalid);
            }
            if workers
                .get(o.worker.as_str())
                .is_none_or(|w| w.session != o.session)
            {
                return Err(Error::Stale);
            }
        }
        Ok(workers)
    }
}
impl Scheduler {
    fn shared_charges(&self) -> Result<(u64, u64), Error> {
        self.jobs
            .values()
            .filter_map(|e| e.control.as_ref())
            .try_fold((0_u64, 0_u64), |(t, r), c| {
                let (ct, cr) = c.charges();
                Ok((
                    t.checked_add(ct).ok_or(Error::Limit)?,
                    r.checked_add(cr).ok_or(Error::Limit)?,
                ))
            })
    }
    pub(super) fn shared_allows(&self, job: &Job) -> bool {
        let Some(p) = &self.shared else {
            return true;
        };
        self.shared_charges().is_ok_and(|(t, r)| {
            t.checked_add(job.max_tokens)
                .is_some_and(|v| v <= p.budget.total_tokens)
                && r.checked_add(job.max_runtime_ms)
                    .is_some_and(|v| v <= p.budget.total_runtime_ms)
        })
    }
    pub(super) fn validate_shared(&self) -> Result<(), Error> {
        let Some(p) = &self.shared else {
            return Ok(());
        };
        let (tokens, runtime) = self.shared_charges()?;
        if p.budget.total_tokens == 0
            || p.budget.total_runtime_ms == 0
            || tokens > p.budget.total_tokens
            || runtime > p.budget.total_runtime_ms
            || self
                .jobs
                .values()
                .any(|e| e.control.is_none() && e.records.values().any(|r| r.attempt != 0))
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
    pub fn enable_coordinator(&mut self, scope: &Scope, budget: Budget) -> Result<(), Error> {
        self.check(scope)?;
        if self.clock_blocked {
            return Err(Error::Clock);
        }
        if self.shared.is_some() {
            return Err(Error::State);
        }
        let (t, r) = self.shared_charges()?;
        if budget.total_tokens == 0
            || budget.total_runtime_ms == 0
            || t > budget.total_tokens
            || r > budget.total_runtime_ms
        {
            return Err(Error::Limit);
        }
        if self.jobs.values().any(|e| {
            e.records.values().any(|r| r.state.occupies_slot())
                || (e.control.is_none() && e.records.values().any(|r| r.attempt != 0))
        }) {
            return Err(Error::State);
        }
        self.shared = Some(SharedPolicy {
            budget,
            draining: false,
        });
        Ok(())
    }
    pub fn shared_info(&self, scope: &Scope) -> Result<SharedInfo, Error> {
        self.check(scope)?;
        let p = self.shared.as_ref().ok_or(Error::State)?;
        let (charged_tokens, charged_runtime_ms) = self.shared_charges()?;
        Ok(SharedInfo {
            budget: p.budget,
            charged_tokens,
            charged_runtime_ms,
            draining: p.draining,
            occupied: self
                .jobs
                .values()
                .flat_map(|e| e.records.values())
                .filter(|r| r.state.occupies_slot())
                .count(),
        })
    }
    /// Drain does not cancel already running workers; claim/start stop.
    /// Closing a UI is deliberately not a drain event (A5).
    pub fn drain(&mut self, scope: &Scope) -> Result<(), Error> {
        self.check(scope)?;
        self.shared.as_mut().ok_or(Error::State)?.draining = true;
        Ok(())
    }
    pub fn resume_coordinator(&mut self, scope: &Scope) -> Result<(), Error> {
        self.check(scope)?;
        if self.clock_blocked {
            return Err(Error::Clock);
        }
        let info = self.shared_info(scope)?;
        if info.occupied != 0 {
            return Err(Error::State);
        }
        self.shared.as_mut().ok_or(Error::State)?.draining = false;
        Ok(())
    }
    /// Exact worker-loss event: quarantine without freeing resources.
    pub fn worker_lost(&mut self, scope: &Scope, f: &Fence) -> Result<(), Error> {
        self.check(scope)?;
        self.exact_fence(f)?;
        let r = self
            .jobs
            .get_mut(&f.lease.job)
            .and_then(|e| e.records.get_mut(&f.lease.due_ms))
            .ok_or(Error::Missing)?;
        if !r.state.occupies_slot() {
            return Err(Error::State);
        }
        r.state = State::Unknown;
        Ok(())
    }
    /// Pure planning from a bounded authoritative inventory. The caller must
    /// advance UTC on a wall event first; no fixed polling or automatic effects.
    /// Attention is sorted and never authorizes release. One claim per plan.
    pub fn coordinator_plan(&self, scope: &Scope, input: &Inventory) -> Result<Plan, Error> {
        self.check(scope)?;
        let shared = self.shared_info(scope)?;
        if input.wall_ms != self.now {
            return Err(Error::Stale);
        }
        let workers = input.validate()?;
        let mut attention = Vec::new();
        let mut mono_wait: Option<u64> = None;
        let mut busy = BTreeSet::new();
        for e in self.jobs.values() {
            let Some(c) = &e.control else {
                continue;
            };
            let Some(f) = c.active_fence() else {
                continue;
            };
            busy.insert(f.lease.worker.as_str());
            let state = e.records.get(&f.lease.due_ms).ok_or(Error::State)?.state;
            let worker = workers.get(f.lease.worker.as_str()).copied().filter(|w| {
                w.session == f.session
                    && matches!(w.availability, Availability::Idle | Availability::Busy)
            });
            let clock = worker.map(|w| ClockSample {
                session: w.session.clone(),
                monotonic_ms: w.monotonic_ms,
                wall_ms: input.wall_ms,
            });
            let (last, expiry, runtime) = c.active_deadline().ok_or(Error::State)?;
            let kind = if state == State::Unknown {
                Some(AttentionKind::Reconcile)
            } else if worker.is_none_or(|w| w.monotonic_ms < last || w.monotonic_ms >= expiry) {
                Some(AttentionKind::WorkerLost)
            } else if state == State::CancelRequested
                || !input.broker_online
                || (shared.draining && state == State::Claimed)
            {
                Some(AttentionKind::Cancel)
            } else if let Some(w) = worker {
                if runtime.is_some_and(|t| w.monotonic_ms >= t) {
                    Some(AttentionKind::ObserveDeadline)
                } else {
                    let due = expiry
                        .saturating_sub(super::control::LEASE_MS)
                        .saturating_add(HEARTBEAT_MS);
                    if w.monotonic_ms >= due {
                        Some(AttentionKind::Heartbeat)
                    } else {
                        let next = runtime.map_or(due, |t| t.min(due)).min(expiry);
                        let delta = next.saturating_sub(w.monotonic_ms);
                        mono_wait = Some(mono_wait.map_or(delta, |old| old.min(delta)));
                        None
                    }
                }
            } else {
                None
            };
            if let Some(kind) = kind {
                attention.push(Attention {
                    fence: f.clone(),
                    kind,
                    clock,
                });
            }
        }
        if attention.len() > MAX_ATTENTION {
            return Err(Error::Limit);
        }
        attention.sort_by(|a, b| {
            let rank = |kind| match kind {
                AttentionKind::WorkerLost => 0,
                AttentionKind::Cancel => 1,
                AttentionKind::ObserveDeadline => 2,
                AttentionKind::Reconcile => 3,
                AttentionKind::Heartbeat => 4,
            };
            (rank(a.kind), &a.fence.lease.job, a.fence.lease.due_ms).cmp(&(
                rank(b.kind),
                &b.fence.lease.job,
                b.fence.lease.due_ms,
            ))
        });
        let mut dispatch = None;
        let mut blocked = if self.clock_blocked {
            Some(Blocked::Clock)
        } else if shared.draining {
            Some(Blocked::Draining)
        } else if !input.broker_online {
            Some(Blocked::BrokerOffline)
        } else if input.interactive_waiting {
            Some(Blocked::Interactive)
        } else if shared.occupied >= self.parallel {
            Some(Blocked::Capacity)
        } else {
            None
        };
        if blocked.is_none() {
            // ready() is ordered by retry time, job ID, and occurrence.
            // Skip blocked jobs, never let one offline model block another.
            let ready = self.ready(scope)?;
            'jobs: for (id, due) in ready {
                let e = self.jobs.get(&id).ok_or(Error::State)?;
                let Some(c) = &e.control else {
                    continue;
                };
                let mut candidates: Vec<_> = input
                    .offers
                    .iter()
                    .filter_map(|o| {
                        if o.job != id
                            || o.due_ms != due
                            || !o.evidence.permits(&e.job.target)
                            || o.evidence.interactive_waiting
                            || c.grant(&o.grant, due, self.now).is_err()
                        {
                            return None;
                        }
                        let w = workers.get(o.worker.as_str()).copied()?;
                        if w.availability != Availability::Idle
                            || busy.contains(w.id.as_str())
                            || !w.targets.contains(&e.job.target)
                        {
                            return None;
                        }
                        Some((w, o))
                    })
                    .collect();
                candidates.sort_by(|(a, x), (b, y)| {
                    (a.preference, &a.id, &x.grant).cmp(&(b.preference, &b.id, &y.grant))
                });
                if let Some((w, o)) = candidates.first() {
                    dispatch = Some(ClaimRequest {
                        job: id,
                        due_ms: due,
                        worker: w.id.clone(),
                        grant: o.grant.clone(),
                        clock: ClockSample {
                            session: w.session.clone(),
                            monotonic_ms: w.monotonic_ms,
                            wall_ms: self.now,
                        },
                        evidence: o.evidence,
                    });
                    break 'jobs;
                }
            }
            if dispatch.is_none() {
                let budget_blocked = self.jobs.values().any(|e| {
                    !e.paused
                        && e.control.as_ref().is_some_and(|c| {
                            e.records.values().any(|r| {
                                r.state == State::Pending
                                    && r.retry_at <= self.now
                                    && c.eligible(&e.job, r.occurrence.due_ms, self.now)
                            })
                        })
                        && !self.shared_allows(&e.job)
                });
                blocked = Some(if budget_blocked {
                    Blocked::SharedBudget
                } else if self.ready(scope)?.is_empty() {
                    Blocked::NoReady
                } else {
                    Blocked::NoEligibleWorker
                });
            }
        }
        let wall = if self.clock_blocked {
            None
        } else {
            self.next_wakeup(scope)?
        };
        let wait = match (wall, mono_wait) {
            (Some(w), Some(m)) if w.saturating_sub(self.now) > m => Wait::MonotonicAfter(m),
            (Some(w), _) => Wait::WallAt(w),
            (None, Some(m)) => Wait::MonotonicAfter(m),
            _ => Wait::ExternalEvent,
        };
        Ok(Plan {
            dispatch,
            blocked,
            attention,
            wait,
            shared,
            drain_complete: shared.draining && shared.occupied == 0,
        })
    }

    /// Replan against fresh host evidence; stale choices are never dispatched.
    pub fn claim_selected(
        &mut self,
        scope: &Scope,
        selected: &ClaimRequest,
        input: &Inventory,
    ) -> Result<Fence, Error> {
        let plan = self.coordinator_plan(scope, input)?;
        let fresh = plan.dispatch.ok_or(Error::Stale)?;
        if fresh.job != selected.job
            || fresh.due_ms != selected.due_ms
            || fresh.worker != selected.worker
            || fresh.grant != selected.grant
            || fresh.clock.session != selected.clock.session
        {
            return Err(Error::Stale);
        }
        // Use the new observation, not the previously displayed clock/evidence.
        self.controlled_claim_inner(scope, fresh)
    }
}
