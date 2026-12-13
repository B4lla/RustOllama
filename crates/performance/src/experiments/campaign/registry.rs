//! Versioned, bounded experiment journal and opt-in admission. The production
//! store must authenticate records, enforce append CAS and be crash durable.
//! No filesystem/SQL implementation, scheduler dispatch or runtime effects.
use super::{Capability, Eligible, Goal, Key, Manifest, Review, State, capacity};
use crate::transport::Digest;

pub const JOURNAL_VERSION: u16 = 1;
pub const MAX_EVENTS: usize = 4096;
pub const MAX_ATTEMPTS: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DiscardReason {
    Incompatible,
    Quality,
    Stability,
    Performance,
    Capacity,
    Security,
    Superseded,
    Other,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Binding {
    pub manifest: Manifest,
    pub support: Capability,
    pub evidence: Digest,
    pub assessed_at: u64,
    pub valid_until: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Decision {
    Speed {
        binding: Binding,
        report: super::Report,
    },
    Capacity {
        binding: Binding,
        report: capacity::Report,
    },
    Discarded {
        manifest: Manifest,
        evidence: Digest,
        reason: DiscardReason,
    },
}
impl Decision {
    pub(super) fn manifest(self) -> Manifest {
        match self {
            Self::Speed { binding, .. } | Self::Capacity { binding, .. } => binding.manifest,
            Self::Discarded { manifest, .. } => manifest,
        }
    }
    pub(super) fn binding(self) -> Option<Binding> {
        match self {
            Self::Speed { binding, .. } | Self::Capacity { binding, .. } => Some(binding),
            Self::Discarded { .. } => None,
        }
    }
    fn valid(self) -> bool {
        if !self.manifest().valid() {
            return false;
        }
        match self {
            Self::Discarded { evidence, .. } => super::present(evidence),
            Self::Speed { binding, report } => {
                binding.manifest.goal == Goal::Speed
                    && valid_binding(binding)
                    && report.repeats >= super::MIN_REPEATS
                    && report.repeats <= super::MAX_REPEATS
                    && report.baseline_min_micros > 0
                    && report.candidate_max_micros > 0
            }
            Self::Capacity { binding, report } => {
                binding.manifest.goal == Goal::Capacity
                    && valid_binding(binding)
                    && report.repeats >= super::MIN_REPEATS
                    && report.repeats <= super::MAX_REPEATS
                    && report.missing_local_bytes > 0
                    && report.committed_tokens > 0
                    && report.worst_elapsed_micros > 0
            }
        }
    }
}
fn valid_binding(b: Binding) -> bool {
    super::present(b.evidence)
        && b.valid_until >= b.assessed_at
        && b.support.key == b.manifest.key
        && b.support.observed_at <= b.assessed_at
        && super::capability(b.manifest.key, b.support, b.assessed_at, u64::MAX).is_ok()
}
/// Durable identity of the scheduler reservation. Full ordered demands are
/// resolved from the authenticated plan digest by the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Reservation {
    pub boot: Digest,
    pub pool_snapshot: Digest,
    pub plan: Digest,
    pub job: u64,
    pub setting_review: Digest,
    pub catalog_revision: u64,
    pub settings_revision: u64,
}
impl Reservation {
    fn valid(self) -> bool {
        [
            self.boot,
            self.pool_snapshot,
            self.plan,
            self.setting_review,
        ]
        .into_iter()
        .all(super::present)
            && self.job > 0
            && self.catalog_revision > 0
            && self.settings_revision > 0
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Action {
    Register {
        attempt: Digest,
        decision: Decision,
    },
    Admit {
        review: Review,
        scheduler_receipt: Digest,
        at: u64,
    },
    AdmitReserved {
        review: Review,
        scheduler_receipt: Digest,
        reservation: Reservation,
        at: u64,
    },
    Launch {
        attempt: Digest,
        reservation: Reservation,
        launch: Digest,
        at: u64,
    },
    Started {
        attempt: Digest,
        launch: Digest,
        execution: Digest,
    },
    Reject {
        attempt: Digest,
        reason: DiscardReason,
        evidence: Digest,
    },
    Stop {
        attempt: Digest,
    },
    Lost {
        attempt: Digest,
    },
    Rollback {
        attempt: Digest,
        stable_config: Digest,
        cleanup: Digest,
    },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Event {
    pub version: u16,
    pub revision: u64,
    pub action: Action,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    pub attempt: Digest,
    pub decision: Decision,
    pub state: State,
    pub approval: Option<Digest>,
    pub scheduler_receipt: Option<Digest>,
    pub reservation: Option<Reservation>,
    pub admitted_at: Option<u64>,
    pub admission_expires_at: Option<u64>,
    pub launch: Option<Digest>,
    pub execution: Option<Digest>,
    pub rejection: Option<(DiscardReason, Digest)>,
    pub cleanup: Option<Digest>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreError {
    Conflict,
    Unavailable,
    Corrupt,
    Uncertain,
}
/// load must bound allocation before decoding, verify version, authenticity and
/// sequence, return the whole non-compacted journal, and reject partial tails.
/// append must atomically compare the current revision and persist the event
/// before returning success. A failure can be ambiguous: caller must reopen.
pub trait Store {
    fn load(&mut self, max_events: usize) -> Result<Vec<Event>, StoreError>;
    fn append(&mut self, expected_revision: u64, event: Event) -> Result<(), StoreError>;
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Duplicate,
    Missing,
    WrongState,
    Drift,
    Disabled,
    Expired,
    Busy,
    Corrupt,
    Full,
    ReloadRequired,
    Storage(StoreError),
}
#[derive(Debug, Clone)]
struct Projection {
    revision: u64,
    entries: Vec<Entry>,
}
fn same_slot(a: Key, b: Key) -> bool {
    // Conservatively exclude another experimental attempt for this model in
    // this scope even if driver/runtime/route/strategy changed.
    a.scope == b.scope && a.model == b.model
}
fn occupied(s: State) -> bool {
    matches!(s, State::Admitted | State::Stopping | State::Unknown)
}
impl Projection {
    fn apply(&mut self, event: Event) -> Result<(), Error> {
        if event.version != JOURNAL_VERSION || self.revision.checked_add(1) != Some(event.revision)
        {
            return Err(Error::Corrupt);
        }
        if event.revision > MAX_EVENTS as u64 {
            return Err(Error::Full);
        }
        match event.action {
            Action::Register { attempt, decision } => {
                if !super::present(attempt) || !decision.valid() {
                    return Err(Error::Invalid);
                }
                if self.entries.len() >= MAX_ATTEMPTS {
                    return Err(Error::Full);
                }
                if self.entries.iter().any(|e| e.attempt == attempt) {
                    return Err(Error::Duplicate);
                }
                let state = if decision.binding().is_some() {
                    State::AwaitingReview
                } else {
                    State::Rejected
                };
                self.entries.push(Entry {
                    attempt,
                    decision,
                    state,
                    approval: None,
                    scheduler_receipt: None,
                    reservation: None,
                    admitted_at: None,
                    admission_expires_at: None,
                    launch: None,
                    execution: None,
                    rejection: match decision {
                        Decision::Discarded {
                            reason, evidence, ..
                        } => Some((reason, evidence)),
                        _ => None,
                    },
                    cleanup: None,
                });
            }
            Action::Admit {
                review,
                scheduler_receipt,
                at,
            }
            | Action::AdmitReserved {
                review,
                scheduler_receipt,
                at,
                ..
            } => {
                let reservation = match event.action {
                    Action::AdmitReserved { reservation, .. } => {
                        if !reservation.valid() {
                            return Err(Error::Invalid);
                        }
                        if self.entries.iter().any(|e| {
                            e.reservation.is_some_and(|r| {
                                r.plan == reservation.plan
                                    || (r.boot == reservation.boot && r.job == reservation.job)
                            })
                        }) {
                            return Err(Error::Duplicate);
                        }
                        Some(reservation)
                    }
                    _ => None,
                };
                let idx = self
                    .entries
                    .iter()
                    .position(|e| e.attempt == review.attempt)
                    .ok_or(Error::Missing)?;
                let e = self.entries[idx];
                if e.state != State::AwaitingReview {
                    return Err(Error::WrongState);
                }
                let b = e.decision.binding().ok_or(Error::WrongState)?;
                if review.manifest != b.manifest
                    || review.evidence != b.evidence
                    || !super::present(review.approval)
                    || !super::present(scheduler_receipt)
                {
                    return Err(Error::Drift);
                }
                if at < b.assessed_at || at > b.valid_until || at > review.expires_at {
                    return Err(Error::Expired);
                }
                if self.entries.iter().any(|o| {
                    o.approval == Some(review.approval)
                        || o.scheduler_receipt == Some(scheduler_receipt)
                }) {
                    return Err(Error::Duplicate);
                }
                if self.entries.iter().any(|o| {
                    occupied(o.state) && same_slot(o.decision.manifest().key, b.manifest.key)
                }) {
                    return Err(Error::Busy);
                }
                self.entries[idx].approval = Some(review.approval);
                self.entries[idx].scheduler_receipt = Some(scheduler_receipt);
                self.entries[idx].reservation = reservation;
                self.entries[idx].admitted_at = Some(at);
                self.entries[idx].admission_expires_at = Some(b.valid_until.min(review.expires_at));
                self.entries[idx].state = State::Admitted;
            }
            Action::Launch {
                attempt,
                reservation,
                launch,
                at,
            } => {
                if !super::present(launch) || self.entries.iter().any(|e| e.launch == Some(launch))
                {
                    return Err(Error::Duplicate);
                }
                let e = self.entry_mut(attempt)?;
                if e.state != State::Admitted || e.launch.is_some() {
                    return Err(Error::WrongState);
                }
                if e.reservation != Some(reservation) {
                    return Err(Error::Drift);
                }
                if e.admitted_at.is_none_or(|t| at < t)
                    || e.admission_expires_at.is_none_or(|t| at >= t)
                {
                    return Err(Error::Expired);
                }
                e.launch = Some(launch);
            }
            Action::Started {
                attempt,
                launch,
                execution,
            } => {
                if !super::present(execution)
                    || self.entries.iter().any(|e| e.execution == Some(execution))
                {
                    return Err(Error::Duplicate);
                }
                let e = self.entry_mut(attempt)?;
                if e.state != State::Admitted || e.execution.is_some() {
                    return Err(Error::WrongState);
                }
                if e.launch != Some(launch) {
                    return Err(Error::Drift);
                }
                e.execution = Some(execution);
            }
            Action::Reject {
                attempt,
                reason,
                evidence,
            } => {
                let e = self.entry_mut(attempt)?;
                if e.state != State::AwaitingReview {
                    return Err(Error::WrongState);
                }
                if !super::present(evidence) {
                    return Err(Error::Invalid);
                }
                e.state = State::Rejected;
                e.rejection = Some((reason, evidence));
            }
            Action::Stop { attempt } => {
                let e = self.entry_mut(attempt)?;
                if e.state != State::Admitted {
                    return Err(Error::WrongState);
                }
                e.state = State::Stopping;
            }
            Action::Lost { attempt } => {
                let e = self.entry_mut(attempt)?;
                if !matches!(e.state, State::Admitted | State::Stopping) {
                    return Err(Error::WrongState);
                }
                e.state = State::Unknown;
            }
            Action::Rollback {
                attempt,
                stable_config,
                cleanup,
            } => {
                if self.entries.iter().any(|e| e.cleanup == Some(cleanup)) {
                    return Err(Error::Duplicate);
                }
                let e = self.entry_mut(attempt)?;
                if !matches!(e.state, State::Stopping | State::Unknown) {
                    return Err(Error::WrongState);
                }
                if stable_config != e.decision.manifest().stable_config || !super::present(cleanup)
                {
                    return Err(Error::Drift);
                }
                e.cleanup = Some(cleanup);
                e.state = State::RolledBack;
            }
        }
        self.revision = event.revision;
        Ok(())
    }
    fn entry_mut(&mut self, attempt: Digest) -> Result<&mut Entry, Error> {
        self.entries
            .iter_mut()
            .find(|e| e.attempt == attempt)
            .ok_or(Error::Missing)
    }
}
/// Non-Clone, one-shot admission metadata for a host scheduler. Receiving this
/// is not execution permission without its own authenticated policy/budget gate.
#[derive(Debug, PartialEq, Eq)]
pub struct Admission {
    attempt: Digest,
    key: Key,
    approval: Digest,
    scheduler_receipt: Digest,
    expires_at: u64,
}
impl Admission {
    pub fn attempt(&self) -> Digest {
        self.attempt
    }
    pub fn key(&self) -> Key {
        self.key
    }
    pub fn approval(&self) -> Digest {
        self.approval
    }
    pub fn scheduler_receipt(&self) -> Digest {
        self.scheduler_receipt
    }
    pub fn expires_at(&self) -> u64 {
        self.expires_at
    }
}
pub struct Registry<S: Store> {
    store: S,
    projection: Projection,
    poisoned: bool,
}
impl<S: Store> Registry<S> {
    // Replay the exact committed projection without generating recovery events.
    fn replay(store: &mut S) -> Result<Projection, Error> {
        let events = store.load(MAX_EVENTS).map_err(Error::Storage)?;
        if events.len() > MAX_EVENTS {
            return Err(Error::Full);
        }
        let mut projection = Projection {
            revision: 0,
            entries: Vec::new(),
        };
        for e in events {
            projection.apply(e).map_err(|_| Error::Corrupt)?;
        }
        Ok(projection)
    }

    /// Diagnostic view only: no Store::append and no recovery transitions.
    pub(super) fn inspect(mut store: S) -> Result<Vec<Entry>, Error> {
        Ok(Self::replay(&mut store)?.entries)
    }

    pub fn open(mut store: S) -> Result<Self, Error> {
        let projection = Self::replay(&mut store)?;
        let mut registry = Self {
            store,
            projection,
            poisoned: false,
        };
        // Do not reissue admissions after restart. Persist uncertainty first.
        let interrupted: Vec<Digest> = registry
            .projection
            .entries
            .iter()
            .filter(|e| matches!(e.state, State::Admitted | State::Stopping))
            .map(|e| e.attempt)
            .collect();
        for attempt in interrupted {
            registry.commit(Action::Lost { attempt })?;
        }
        Ok(registry)
    }
    fn usable(&self) -> Result<(), Error> {
        if self.poisoned {
            Err(Error::ReloadRequired)
        } else {
            Ok(())
        }
    }
    fn commit(&mut self, action: Action) -> Result<(), Error> {
        self.usable()?;
        let revision = self.projection.revision.checked_add(1).ok_or(Error::Full)?;
        let event = Event {
            version: JOURNAL_VERSION,
            revision,
            action,
        };
        // Validate on a staged projection before durable mutation.
        let mut next = self.projection.clone();
        next.apply(event)?;
        if let Err(e) = self.store.append(self.projection.revision, event) {
            self.poisoned = true;
            return Err(Error::Storage(e));
        }
        self.projection = next;
        Ok(())
    }
    pub fn entries(&self) -> Result<&[Entry], Error> {
        self.usable()?;
        Ok(&self.projection.entries)
    }
    pub fn register_speed(&mut self, attempt: Digest, eligible: Eligible) -> Result<(), Error> {
        let binding = Binding {
            manifest: eligible.manifest,
            support: eligible.support,
            evidence: eligible.evidence,
            assessed_at: eligible.assessed_at,
            valid_until: eligible.valid_until,
        };
        self.commit(Action::Register {
            attempt,
            decision: Decision::Speed {
                binding,
                report: eligible.report,
            },
        })
    }
    pub fn register_capacity(
        &mut self,
        attempt: Digest,
        eligible: capacity::Eligible,
    ) -> Result<(), Error> {
        let binding = Binding {
            manifest: eligible.manifest,
            support: eligible.support,
            evidence: eligible.evidence,
            assessed_at: eligible.assessed_at,
            valid_until: eligible.valid_until,
        };
        self.commit(Action::Register {
            attempt,
            decision: Decision::Capacity {
                binding,
                report: eligible.report,
            },
        })
    }
    pub fn record_discard(
        &mut self,
        attempt: Digest,
        manifest: Manifest,
        evidence: Digest,
        reason: DiscardReason,
    ) -> Result<(), Error> {
        self.commit(Action::Register {
            attempt,
            decision: Decision::Discarded {
                manifest,
                evidence,
                reason,
            },
        })
    }
    /// Default off. Every attempt needs an exact reviewed opt-in, current
    /// configuration/support and a fresh scheduler/policy receipt (host verifies).
    pub fn admit(
        &mut self,
        review: Review,
        current: Manifest,
        support: Capability,
        scheduler_receipt: Digest,
        explicit_opt_in: bool,
        now: u64,
    ) -> Result<Admission, Error> {
        if !explicit_opt_in {
            return Err(Error::Disabled);
        }
        if !super::present(scheduler_receipt) {
            return Err(Error::Invalid);
        }
        let e = self
            .entries()?
            .iter()
            .find(|e| e.attempt == review.attempt)
            .ok_or(Error::Missing)?;
        let b = e.decision.binding().ok_or(Error::WrongState)?;
        if current != b.manifest || support != b.support {
            return Err(Error::Drift);
        }
        let expires_at = b.valid_until.min(review.expires_at);
        self.commit(Action::Admit {
            review,
            scheduler_receipt,
            at: now,
        })?;
        Ok(Admission {
            attempt: review.attempt,
            key: current.key,
            approval: review.approval,
            scheduler_receipt,
            expires_at,
        })
    }
    #[cfg(feature = "sqlite-experiments")]
    pub(super) fn admit_reserved(
        &mut self,
        review: Review,
        current: Manifest,
        support: Capability,
        scheduler_receipt: Digest,
        reservation: Reservation,
        now: u64,
    ) -> Result<Admission, Error> {
        let e = self
            .entries()?
            .iter()
            .find(|e| e.attempt == review.attempt)
            .ok_or(Error::Missing)?;
        let b = e.decision.binding().ok_or(Error::WrongState)?;
        if current != b.manifest || support != b.support {
            return Err(Error::Drift);
        }
        let expires_at = b.valid_until.min(review.expires_at);
        self.commit(Action::AdmitReserved {
            review,
            scheduler_receipt,
            reservation,
            at: now,
        })?;
        Ok(Admission {
            attempt: review.attempt,
            key: current.key,
            approval: review.approval,
            scheduler_receipt,
            expires_at,
        })
    }
    pub fn reject(
        &mut self,
        attempt: Digest,
        reason: DiscardReason,
        evidence: Digest,
    ) -> Result<(), Error> {
        self.commit(Action::Reject {
            attempt,
            reason,
            evidence,
        })
    }
    pub fn disable(&mut self, attempt: Digest) -> Result<(), Error> {
        self.commit(Action::Stop { attempt })
    }
    pub fn lost(&mut self, attempt: Digest) -> Result<(), Error> {
        self.commit(Action::Lost { attempt })
    }
    pub fn confirm_rollback(
        &mut self,
        attempt: Digest,
        stable_config: Digest,
        cleanup: Digest,
        cleanup_confirmed: bool,
    ) -> Result<(), Error> {
        if !cleanup_confirmed {
            return Err(Error::Invalid);
        }
        self.commit(Action::Rollback {
            attempt,
            stable_config,
            cleanup,
        })
    }
    #[cfg(feature = "sqlite-experiments")]
    pub(super) fn prepare_launch(
        &mut self,
        attempt: Digest,
        reservation: Reservation,
        launch: Digest,
        at: u64,
    ) -> Result<(), Error> {
        self.commit(Action::Launch {
            attempt,
            reservation,
            launch,
            at,
        })
    }
    #[cfg(feature = "sqlite-experiments")]
    pub(super) fn confirm_started(
        &mut self,
        attempt: Digest,
        launch: Digest,
        execution: Digest,
    ) -> Result<(), Error> {
        self.commit(Action::Started {
            attempt,
            launch,
            execution,
        })
    }
    #[cfg(feature = "sqlite-experiments")]
    pub(super) fn store_mut(&mut self) -> &mut S {
        &mut self.store
    }
    pub fn into_store(self) -> S {
        self.store
    }
}
