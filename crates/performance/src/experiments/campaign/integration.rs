//! F24 catalog, reviewed settings and F21 ledger integration.
//! The caller authenticates evidence, owns the sole scheduler/registry and
//! obtains actual physical reservations before sending any runtime command.
use super::registry::{self, Decision, Entry, Registry, Store};
use super::{Capability, Goal, Key, Manifest, Review, State, Support};
use crate::{planning, transport::Digest};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_CATALOG: usize = 512;
pub const MAX_RESERVATIONS: usize = 512;
pub const MAX_DEMANDS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Duplicate,
    Full,
    Drift,
    Disabled,
    Stale,
    Unsupported,
    Missing,
    Busy,
    RecoveryRequired,
    Ledger(planning::Error),
    Journal(registry::Error),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Availability {
    Unknown,
    Unsupported,
    UpstreamOnly,
    Physical,
    Stale,
}

/// Exact model/runtime/driver/placement/variant keys; no wildcard matching.
/// A newer snapshot replaces the whole catalog atomically.
#[derive(Debug)]
pub struct Catalog {
    revision: u64,
    entries: Vec<Capability>,
}
impl Catalog {
    pub fn new(revision: u64, entries: Vec<Capability>) -> Result<Self, Error> {
        if revision == 0 || entries.len() > MAX_CATALOG {
            return Err(Error::Invalid);
        }
        for (i, c) in entries.iter().enumerate() {
            if !c.key.valid() || entries[..i].iter().any(|e| e.key == c.key) {
                return Err(Error::Duplicate);
            }
            let valid = match c.support {
                Support::Unknown => !super::present(c.upstream) && !super::present(c.physical),
                Support::Unsupported => super::present(c.upstream) && !super::present(c.physical),
                Support::UpstreamOnly => super::present(c.upstream) && !super::present(c.physical),
                Support::Physical => {
                    super::present(c.upstream)
                        && super::present(c.physical)
                        && c.upstream != c.physical
                }
            };
            if !valid {
                return Err(Error::Invalid);
            }
        }
        Ok(Self { revision, entries })
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn replace(&mut self, expected: u64, next: Self) -> Result<(), Error> {
        if expected != self.revision || next.revision <= expected {
            return Err(Error::Drift);
        }
        *self = next;
        Ok(())
    }
    pub(super) fn snapshot(&self) -> &[Capability] {
        &self.entries
    }
    pub fn capability(&self, key: Key) -> Option<Capability> {
        self.entries.iter().find(|e| e.key == key).copied()
    }
    pub fn availability(&self, key: Key, now: u64, max_age: u64) -> Availability {
        let Some(c) = self.capability(key) else {
            return Availability::Unknown;
        };
        if max_age == 0 || !super::fresh(c.observed_at, now, max_age) {
            return Availability::Stale;
        }
        match c.support {
            Support::Unknown => Availability::Unknown,
            Support::Unsupported => Availability::Unsupported,
            Support::UpstreamOnly => Availability::UpstreamOnly,
            Support::Physical => Availability::Physical,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Mode {
    Off,
    TrialOnly,
    ReviewedUse,
}
/// Settings do not authorize execution. An exact reviewed update is required;
/// both topology and catalog revision are pinned. Empty catalog is default off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Setting {
    pub key: Key,
    pub mode: Mode,
    pub catalog_revision: u64,
    pub review: Digest,
    pub expires_at: u64,
}
#[derive(Debug, Default)]
pub struct Settings {
    revision: u64,
    entries: Vec<Setting>,
}
impl Settings {
    pub(super) fn snapshot(&self) -> &[Setting] {
        &self.entries
    }
    pub(super) fn restore_disabled(revision: u64, mut entries: Vec<Setting>) -> Self {
        for entry in &mut entries {
            entry.mode = Mode::Off;
        }
        Self { revision, entries }
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn update(
        &mut self,
        expected: u64,
        setting: Setting,
        catalog: &Catalog,
        now: u64,
        max_age: u64,
    ) -> Result<(), Error> {
        if expected != self.revision || setting.catalog_revision != catalog.revision() {
            return Err(Error::Drift);
        }
        if !setting.key.valid() || !super::present(setting.review) || setting.expires_at <= now {
            return Err(Error::Invalid);
        }
        let status = catalog.availability(setting.key, now, max_age);
        match (setting.mode, status) {
            (Mode::Off, _)
            | (Mode::TrialOnly, Availability::UpstreamOnly | Availability::Physical)
            | (Mode::ReviewedUse, Availability::Physical) => (),
            (_, Availability::Stale) => return Err(Error::Stale),
            _ => return Err(Error::Unsupported),
        }
        let index = self.entries.iter().position(|e| e.key == setting.key);
        if index.is_none() && self.entries.len() >= MAX_CATALOG {
            return Err(Error::Full);
        }
        let next = self.revision.checked_add(1).ok_or(Error::Full)?;
        if let Some(i) = index {
            self.entries[i] = setting;
        } else {
            self.entries.push(setting);
        }
        self.revision = next;
        Ok(())
    }
    pub fn effective(&self, key: Key, catalog: &Catalog, now: u64, max_age: u64) -> Mode {
        let Some(s) = self.entries.iter().find(|e| e.key == key) else {
            return Mode::Off;
        };
        if s.catalog_revision != catalog.revision() || now >= s.expires_at {
            return Mode::Off;
        }
        match (s.mode, catalog.availability(key, now, max_age)) {
            (Mode::TrialOnly, Availability::UpstreamOnly | Availability::Physical) => {
                Mode::TrialOnly
            }
            (Mode::ReviewedUse, Availability::Physical) => Mode::ReviewedUse,
            _ => Mode::Off,
        }
    }
    pub fn setting(&self, key: Key) -> Option<Setting> {
        self.entries.iter().find(|e| e.key == key).copied()
    }
}

/// Receipt binds the exact review, attempt, plan and F21 pool snapshot.
/// Authentication, physical allocations and global admission remain external.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReservationReview {
    pub attempt: Digest,
    pub key: Key,
    pub catalog_revision: u64,
    pub settings_revision: u64,
    pub pool_snapshot: Digest,
    pub plan: Digest,
    pub scheduler_receipt: Digest,
    pub job: u64,
    pub expires_at: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReservationPlan {
    pub review: ReservationReview,
    pub demands: Vec<planning::Demand>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cleanup {
    pub attempt: Digest,
    pub job: u64,
    pub pool_snapshot: Digest,
    pub stable_config: Digest,
    pub receipt: Digest,
    pub physical_released: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Held {
    job: u64,
    pool_snapshot: Digest,
    stable_config: Digest,
    setting: Setting,
    expires_at: u64,
}
/// Sole owner of an existing F21 accounting ledger and F24 journal. No second
/// independent budget calculator. Opening with unresolved journal entries
/// blocks every new admission until host reconciles physical state.
pub struct Scheduler<S: Store> {
    registry: Registry<S>,
    ledger: planning::Ledger,
    pool_snapshot: Digest,
    held: BTreeMap<Digest, Held>,
    used_jobs: BTreeSet<u64>,
    reload: bool,
}
impl<S: Store> Scheduler<S> {
    pub fn new(
        registry: Registry<S>,
        ledger: planning::Ledger,
        pool_snapshot: Digest,
    ) -> Result<Self, Error> {
        if !super::present(pool_snapshot) {
            return Err(Error::Invalid);
        }
        Ok(Self {
            registry,
            ledger,
            pool_snapshot,
            held: BTreeMap::new(),
            used_jobs: BTreeSet::new(),
            reload: false,
        })
    }
    pub fn entries(&self) -> Result<&[Entry], Error> {
        if self.reload {
            return Err(Error::RecoveryRequired);
        }
        self.registry.entries().map_err(Error::Journal)
    }
    pub fn available(&self, pool: planning::PoolId) -> Result<u64, Error> {
        if self.reload {
            return Err(Error::RecoveryRequired);
        }
        self.ledger.available(pool).map_err(Error::Ledger)
    }
    pub fn register_speed(&mut self, id: Digest, e: super::Eligible) -> Result<(), Error> {
        if self.reload {
            return Err(Error::RecoveryRequired);
        }
        self.registry.register_speed(id, e).map_err(Error::Journal)
    }
    pub fn register_capacity(
        &mut self,
        id: Digest,
        e: super::capacity::Eligible,
    ) -> Result<(), Error> {
        if self.reload {
            return Err(Error::RecoveryRequired);
        }
        self.registry
            .register_capacity(id, e)
            .map_err(Error::Journal)
    }
    fn unresolved(&self) -> Result<bool, Error> {
        Ok(self.entries()?.iter().any(|e| {
            matches!(e.state, State::Admitted | State::Stopping | State::Unknown)
                && !self.held.contains_key(&e.attempt)
        }))
    }
    /// Reserve F21 memory first, then append journal admission. If append
    /// failed ambiguously, keep the reservation and stop all new admissions.
    /// No dispatch is performed here. A successful permit must still be
    /// consumed by the authenticated host before its expiry.
    #[allow(clippy::too_many_arguments)]
    pub fn admit(
        &mut self,
        catalog: &Catalog,
        settings: &Settings,
        current: Manifest,
        review: Review,
        plan: &ReservationPlan,
        now: u64,
        max_age: u64,
    ) -> Result<registry::Admission, Error> {
        // The legacy synchronous path cannot persist or revalidate topology
        // through launch. Require the durable backend for these strategies.
        if matches!(
            current.key.kind,
            super::Kind::HybridPlacement | super::Kind::Tensor
        ) {
            return Err(Error::Unsupported);
        }
        if self.reload || self.unresolved()? {
            return Err(Error::RecoveryRequired);
        }
        let p = plan.review;
        if review.attempt != p.attempt
            || current.key != p.key
            || review.manifest != current
            || p.catalog_revision != catalog.revision()
            || p.settings_revision != settings.revision()
            || p.pool_snapshot != self.pool_snapshot
        {
            return Err(Error::Drift);
        }
        if !super::present(p.plan)
            || !super::present(p.scheduler_receipt)
            || p.job == 0
            || plan.demands.is_empty()
            || plan.demands.len() > MAX_DEMANDS
        {
            return Err(Error::Invalid);
        }
        if p.expires_at <= now || p.expires_at < review.expires_at {
            return Err(Error::Stale);
        }
        if settings.effective(current.key, catalog, now, max_age) != Mode::ReviewedUse {
            return Err(Error::Disabled);
        }
        let s = settings.setting(current.key).ok_or(Error::Disabled)?;
        if review.expires_at > s.expires_at {
            return Err(Error::Stale);
        }
        let support = catalog.capability(current.key).ok_or(Error::Missing)?;
        if self.held.contains_key(&p.attempt) || self.used_jobs.contains(&p.job) {
            return Err(Error::Duplicate);
        }
        if self.used_jobs.len() >= MAX_RESERVATIONS {
            return Err(Error::Full);
        }
        self.ledger
            .reserve(p.job, &plan.demands)
            .map_err(Error::Ledger)?;
        self.used_jobs.insert(p.job);
        self.held.insert(
            p.attempt,
            Held {
                job: p.job,
                pool_snapshot: p.pool_snapshot,
                stable_config: current.stable_config,
                setting: s,
                expires_at: review.expires_at,
            },
        );
        match self
            .registry
            .admit(review, current, support, p.scheduler_receipt, true, now)
        {
            Ok(permit) => Ok(permit),
            Err(e @ (registry::Error::Storage(_) | registry::Error::ReloadRequired)) => {
                self.reload = true;
                Err(Error::Journal(e))
            }
            Err(e) => {
                // No permit escaped and no effect was dispatched.
                if let Err(le) = self.ledger.release(p.job, true) {
                    self.reload = true;
                    return Err(Error::Ledger(le));
                }
                self.held.remove(&p.attempt);
                Err(Error::Journal(e))
            }
        }
    }
    pub fn stop(&mut self, attempt: Digest) -> Result<(), Error> {
        if self.reload {
            return Err(Error::RecoveryRequired);
        }
        self.registry.disable(attempt).map_err(Error::Journal)
    }
    pub fn lost(&mut self, attempt: Digest) -> Result<(), Error> {
        if self.reload {
            return Err(Error::RecoveryRequired);
        }
        self.registry.lost(attempt).map_err(Error::Journal)
    }
    /// Stop/disable intent for every active entry whose exact flag or catalog
    /// expired or changed. Caller must send stop and later confirm cleanup.
    pub fn invalidated(
        &self,
        catalog: &Catalog,
        settings: &Settings,
        now: u64,
        max_age: u64,
    ) -> Result<Vec<Digest>, Error> {
        Ok(self
            .entries()?
            .iter()
            .filter(|e| {
                if e.state != State::Admitted {
                    return false;
                }
                let b = match e.decision {
                    Decision::Speed { binding, .. } | Decision::Capacity { binding, .. } => binding,
                    Decision::Discarded { .. } => return true,
                };
                self.held.get(&e.attempt).is_none_or(|h| {
                    now >= h.expires_at || settings.setting(b.manifest.key) != Some(h.setting)
                }) || now > b.valid_until
                    || catalog.capability(b.manifest.key) != Some(b.support)
                    || settings.effective(b.manifest.key, catalog, now, max_age)
                        != Mode::ReviewedUse
            })
            .map(|e| e.attempt)
            .collect())
    }
    pub fn confirm_cleanup(&mut self, c: Cleanup) -> Result<(), Error> {
        if self.reload {
            return Err(Error::RecoveryRequired);
        }
        let h = self.held.get(&c.attempt).copied().ok_or(Error::Missing)?;
        if c.job != h.job
            || c.pool_snapshot != h.pool_snapshot
            || c.stable_config != h.stable_config
        {
            return Err(Error::Drift);
        }
        if !c.physical_released || !super::present(c.receipt) {
            return Err(Error::Invalid);
        }
        // Journal first, memory ledger second. If accounting fails, quarantine
        // locally; don't allow more allocations against inconsistent state.
        self.registry
            .confirm_rollback(c.attempt, c.stable_config, c.receipt, true)
            .map_err(Error::Journal)?;
        if let Err(e) = self.ledger.release(c.job, true) {
            self.reload = true;
            return Err(Error::Ledger(e));
        }
        self.held.remove(&c.attempt);
        Ok(())
    }
    /// Only for a reopened journal with an externally reconstructed ledger.
    /// The host must attest cleanup on the previous physical reservation.
    pub fn reconcile_reopened(
        &mut self,
        attempt: Digest,
        stable_config: Digest,
        cleanup: Digest,
        physical_released: bool,
    ) -> Result<(), Error> {
        if self.reload || self.held.contains_key(&attempt) {
            return Err(Error::RecoveryRequired);
        }
        self.registry
            .confirm_rollback(attempt, stable_config, cleanup, physical_released)
            .map_err(Error::Journal)
    }
    /// No new scheduler should be constructed from these parts until the
    /// physical allocation/restart reconciliation protocol has completed.
    pub fn into_parts(self) -> (Registry<S>, planning::Ledger) {
        (self.registry, self.ledger)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Metrics {
    None,
    Speed {
        baseline_median_us: u64,
        candidate_median_us: u64,
        repeats: usize,
    },
    Capacity {
        missing_local_bytes: u64,
        median_us: u64,
        repeats: usize,
    },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row {
    pub attempt: Digest,
    pub key: Key,
    pub goal: Goal,
    pub state: State,
    pub availability: Availability,
    pub mode: Mode,
    pub metrics: Metrics,
    pub rejection: Option<registry::DiscardReason>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Page {
    pub offset: usize,
    pub limit: usize,
}

/// Bounded, scope-filtered UI projection. No tokens, credentials or activation
/// capability. Speed and capacity metrics remain different variants.
pub fn rows(
    entries: &[Entry],
    catalog: &Catalog,
    settings: &Settings,
    scope: Digest,
    now: u64,
    max_age: u64,
    page: Page,
) -> Result<Vec<Row>, Error> {
    let Page { offset, limit } = page;
    if !super::present(scope) || limit == 0 || limit > 100 || entries.len() > registry::MAX_ATTEMPTS
    {
        return Err(Error::Invalid);
    }
    Ok(entries
        .iter()
        .filter_map(|e| {
            let (m, metrics) = match e.decision {
                Decision::Speed { binding, report } => (
                    binding.manifest,
                    Metrics::Speed {
                        baseline_median_us: report.baseline_median_micros,
                        candidate_median_us: report.candidate_median_micros,
                        repeats: report.repeats,
                    },
                ),
                Decision::Capacity { binding, report } => (
                    binding.manifest,
                    Metrics::Capacity {
                        missing_local_bytes: report.missing_local_bytes,
                        median_us: report.median_elapsed_micros,
                        repeats: report.repeats,
                    },
                ),
                Decision::Discarded { manifest, .. } => (manifest, Metrics::None),
            };
            if m.key.scope != scope {
                return None;
            }
            Some(Row {
                attempt: e.attempt,
                key: m.key,
                goal: m.goal,
                state: e.state,
                availability: catalog.availability(m.key, now, max_age),
                mode: settings.effective(m.key, catalog, now, max_age),
                metrics,
                rejection: e.rejection.map(|(r, _)| r),
            })
        })
        .skip(offset)
        .take(limit)
        .collect())
}
