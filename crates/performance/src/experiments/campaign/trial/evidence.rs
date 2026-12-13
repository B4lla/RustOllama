//! Async boundary for the existing shared CAS. No new storage or trust
//! authority is created by the trial supervisor.
use super::{Error, Record, State, adapter::Ticket, provenance, Raw};
use crate::transport::Digest;
use std::future::Future;

/// Canonical receipt bytes bound to the exact active trial. This object is
/// never constructed from a caller-selected scope or path.
pub struct Object {
    scope: Digest,
    reservation: Digest,
    execution: Digest,
    digest: Digest,
    observed_at: u64,
    bytes: Vec<u8>,
}
impl Object {
    pub(super) fn new(record: &Record, ticket: Ticket, raw: &Raw, digest: Digest)
        -> Result<Self, Error>
    {
        if record.state != State::Running || record.plan.digest()? != record.reservation
            || ticket.step != record.plan.step || ticket.reservation != record.reservation
            || record.execution != Some(ticket.execution)
            || raw.receipt.step != ticket.step || raw.actual_variant != ticket.step.variant
            || !raw.receipt.cleanup_confirmed || !raw.receipt.completed || !raw.receipt.quality_passed
            || raw.receipt.observed_at >= record.plan.deadline
        {
            return Err(Error::Drift);
        }
        let bytes = provenance::encode_raw(raw).map_err(|_| Error::Corrupt)?;
        if super::codec::hash(&bytes) != digest { return Err(Error::Corrupt); }
        Ok(Self { scope: record.plan.scope, reservation: ticket.reservation,
            execution: ticket.execution, digest, observed_at: raw.receipt.observed_at, bytes })
    }
    pub fn scope(&self) -> Digest { self.scope }
    pub fn reservation(&self) -> Digest { self.reservation }
    pub fn execution(&self) -> Digest { self.execution }
    pub fn digest(&self) -> Digest { self.digest }
    pub fn observed_at(&self) -> u64 { self.observed_at }
    pub fn bytes(&self) -> &[u8] { &self.bytes }
}

/// Trusted local storage service. Persist an exact scoped reference and
/// verify the read-back bytes, not just a successful write response. Failure
/// leaves the physical reservation quarantined by the supervisor.
pub trait Store {
    fn persist<'a>(&'a mut self, object: &'a Object) -> impl Future<Output = bool> + 'a;
}

/// Compatibility for callers whose synchronous Authority already owns CAS.
/// Never used as the stored-path sink.
pub(super) struct Legacy;
impl Store for Legacy {
    async fn persist(&mut self, _: &Object) -> bool { false }
}

/// Bounded historical read through an owner-scoped live reference.
pub trait Reader {
    fn read(&mut self, scope: Digest, digest: Digest, max: usize)
        -> impl Future<Output = Option<Vec<u8>>> + '_;
}

pub(super) struct SyncReader<F>(pub F);
impl<F: FnMut(Digest, Digest, usize) -> Option<Vec<u8>>> Reader for SyncReader<F> {
    async fn read(&mut self, scope: Digest, digest: Digest, max: usize) -> Option<Vec<u8>> {
        (self.0)(scope, digest, max)
    }
}

/** Canonical campaign root, produced only from the supervisor's SQL-checked
 * completed worklist. Bytes alone are not authorization or eligibility. */
pub struct Root {
    scope: Digest,
    campaign: Digest,
    digest: Digest,
    bytes: Vec<u8>,
}
impl Root {
    pub(super) fn new(bundle: super::super::collector::Bundle, bytes: Vec<u8>)
        -> Result<Self, FinalizeError>
    {
        if bundle.manifest.key.scope == [0; 32] || bundle.campaign == [0; 32]
            || bundle.evidence == [0; 32] || bytes.is_empty()
            || bytes.len() > super::codec::MAX_BUNDLE_BYTES
            || super::codec::hash(&bytes) != bundle.evidence
        {
            return Err(FinalizeError::Integrity);
        }
        Ok(Self { scope: bundle.manifest.key.scope, campaign: bundle.campaign,
            digest: bundle.evidence, bytes })
    }
    pub fn scope(&self) -> Digest { self.scope }
    pub fn campaign(&self) -> Digest { self.campaign }
    pub fn digest(&self) -> Digest { self.digest }
    pub fn bytes(&self) -> &[u8] { &self.bytes }
}

/// Existing scoped CAS, with a separate root reference and verified readback.
/// The host must authorize the scope and enforce quotas. No activation.
pub trait RootStore: Reader {
    fn persist_root<'a>(&'a mut self, root: &'a Root) -> impl Future<Output = bool> + 'a;
    fn read_root(&mut self, scope: Digest, digest: Digest, max: usize)
        -> impl Future<Output = Option<Vec<u8>>> + '_;
}

pub enum Assessment<'a> {
    Speed { budget: super::super::Budget, policy: crate::experiments::ExperimentPolicy },
    Capacity {
        shortfall: super::super::capacity::LocalShortfall,
        quality: super::super::capacity::QualityReference,
        limits: super::super::capacity::Limits,
        domains: &'a [super::super::capacity::Limit],
    },
}
impl Assessment<'_> {
    pub(super) fn goal(&self) -> super::super::Goal {
        match self {
            Self::Speed { .. } => super::super::Goal::Speed,
            Self::Capacity { .. } => super::super::Goal::Capacity,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinalizeError {
    Trial(Error),
    Storage,
    Integrity,
    Binding,
    Expired,
    Codec(super::codec::Error),
    Collection(super::super::collector::Error),
    Registry(super::super::sqlite::Error),
}
impl From<Error> for FinalizeError {
    fn from(e: Error) -> Self { Self::Trial(e) }
}
enum Outcome {
    Speed(super::super::Eligible),
    Capacity(super::super::capacity::Eligible),
}
/// A successful independent assessment of a stored root. Not a launch permit.
/// Private fields prevent substituting a caller-selected attempt or root.
pub struct Finalized {
    campaign: Digest,
    root: Digest,
    assessed_at: u64,
    spec: super::runner::Spec,
    boot: Digest,
    pool_snapshot: Digest,
    max_age: u64,
    support: super::super::Capability,
    outcome: Outcome,
}
impl Finalized {
    pub(super) fn assess(
        bundle: super::super::collector::Bundle,
        collected: super::super::collector::Collected,
        assessment: Assessment<'_>, now: u64,
        spec: super::runner::Spec, boot: Digest, pool_snapshot: Digest, max_age: u64,
    ) -> Result<Self, FinalizeError> {
        if bundle.campaign != spec.campaign || bundle.manifest != spec.manifest
            || boot == [0; 32] || pool_snapshot == [0; 32] || max_age == 0
            || now >= spec.deadline
        {
            return Err(FinalizeError::Binding);
        }
        let outcome = match assessment {
            Assessment::Speed { budget, policy } => Outcome::Speed(
                collected.assess_speed(budget, policy, now).map_err(FinalizeError::Collection)?),
            Assessment::Capacity { shortfall, quality, limits, domains } => Outcome::Capacity(
                collected.assess_capacity(shortfall, quality, limits, domains, now)
                    .map_err(FinalizeError::Collection)?),
        };
        Ok(Self { campaign: bundle.campaign, root: bundle.evidence, assessed_at: now,
            spec, boot, pool_snapshot, max_age, support: bundle.support, outcome })
    }
    pub fn campaign(&self) -> Digest { self.campaign }
    pub fn root(&self) -> Digest { self.root }
    pub fn manifest(&self) -> super::super::Manifest {
        match &self.outcome {
            Outcome::Speed(e) => e.manifest(),
            Outcome::Capacity(e) => e.manifest(),
        }
    }
    pub fn valid_until(&self) -> u64 {
        match &self.outcome {
            Outcome::Speed(e) => e.valid_until(),
            Outcome::Capacity(e) => e.valid_until(),
        }
    }

    /// Same boot, pool snapshot and exact live catalog/settings as the
    /// assessment. An old result is not a permission to register or launch.
    /// No implicit startup/quarantine and no retry after ambiguous SQL.
    #[allow(clippy::too_many_arguments)]
    pub async fn register(
        self, journal: &mut super::super::sqlite::Journal, boot: Digest,
        authority: &mut impl super::Authority,
        clock: &mut impl FnMut() -> u64,
        refresh: &mut impl FnMut() -> Option<super::PollSnapshot>,
    ) -> Result<(), FinalizeError> {
        if journal.scope() != self.manifest().key.scope || boot != self.boot {
            return Err(FinalizeError::Binding);
        }
        if journal.entries().map_err(FinalizeError::Registry)?.iter().any(|entry|
            matches!(entry.state, super::super::State::Admitted |
                super::super::State::Stopping | super::super::State::Unknown))
        {
            return Err(FinalizeError::Trial(Error::RecoveryRequired));
        }
        let fresh = refresh().ok_or(FinalizeError::Trial(Error::Unauthorized))?;
        let now = clock();
        if now < self.assessed_at || now > self.valid_until() || now >= self.spec.deadline {
            return Err(FinalizeError::Expired);
        }
        if fresh.manifest != self.spec.manifest
            || fresh.catalog.revision() != self.spec.catalog_revision
            || fresh.settings.revision() != self.spec.settings_revision
            || fresh.catalog.capability(fresh.manifest.key) != Some(self.support)
        {
            return Err(FinalizeError::Binding);
        }
        if fresh.settings.effective(fresh.manifest.key, &fresh.catalog, now, self.max_age)
            == super::super::integration::Mode::Off
            || !authority.global_ready(self.boot, self.pool_snapshot)
        {
            return Err(FinalizeError::Trial(Error::Unauthorized));
        }
        // This is a historical decision only, not a launch permit. A change
        // during SQL commit cannot activate the strategy; future admission
        // must independently revalidate the current permissions.
        match self.outcome {
            Outcome::Speed(e) => journal.register_speed(self.campaign, e).await,
            Outcome::Capacity(e) => journal.register_capacity(self.campaign, e).await,
        }.map_err(FinalizeError::Registry)
    }
}
