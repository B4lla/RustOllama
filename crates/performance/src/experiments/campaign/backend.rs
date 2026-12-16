//! F24 durable backend coordinator. Reuses the existing F21 Ledger and
//! SQLite Journal. The host owns the single global ledger, process supervisor,
//! physical leases, authenticated receipts and instance lease. No UI or RPC.
use super::{
    Capability, Manifest, Review, State, codec,
    integration::{Catalog, MAX_DEMANDS, Mode, Settings},
    registry::{self, Reservation},
    sqlite,
};
use crate::{experiments::strategy_state::placement, planning, transport::Digest};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Drift,
    Disabled,
    Expired,
    Busy,
    RecoveryRequired,
    Unauthorized,
    Duplicate,
    Missing,
    Ledger(planning::Error),
    Journal(sqlite::Error),
    Placement(crate::experiments::strategy_state::Error),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub attempt: Digest,
    pub boot: Digest,
    pub pool_snapshot: Digest,
    pub job: u64,
    pub catalog_revision: u64,
    pub settings_revision: u64,
    pub expires_at: u64,
    pub demands: Vec<planning::Demand>,
    /// Exact reviewed hybrid/tensor topology; None preserves legacy v1 digest.
    pub topology: Option<Digest>,
}
impl Plan {
    /// Canonical, versioned fixed-width encoding. One demand per physical pool;
    /// order is canonicalized, duplicate aliases rejected rather than summed.
    pub fn digest(&self) -> Result<Digest, Error> {
        if ![self.attempt, self.boot, self.pool_snapshot]
            .into_iter()
            .all(super::present)
            || self.job == 0
            || self.catalog_revision == 0
            || self.settings_revision == 0
            || self.expires_at == 0
            || self.demands.is_empty()
            || self.demands.len() > MAX_DEMANDS
        {
            return Err(Error::Invalid);
        }
        let mut demands = self.demands.clone();
        demands.sort_unstable_by_key(|d| d.pool);
        let mut seen = BTreeSet::new();
        let mut bytes = match self.topology {
            None => b"rustollama/f24/reservation/v1\0".to_vec(),
            Some(t) if super::present(t) => {
                let mut v = b"rustollama/f24/reservation/v2\0".to_vec();
                v.extend_from_slice(&t);
                v
            }
            Some(_) => return Err(Error::Invalid),
        };
        for d in [self.attempt, self.boot, self.pool_snapshot] {
            bytes.extend_from_slice(&d);
        }
        for n in [
            self.job,
            self.catalog_revision,
            self.settings_revision,
            self.expires_at,
            demands.len() as u64,
        ] {
            bytes.extend_from_slice(&n.to_le_bytes());
        }
        for d in demands {
            if d.pool == 0 || !seen.insert(d.pool) {
                return Err(Error::Invalid);
            }
            let total = d
                .weights
                .checked_add(d.kv)
                .and_then(|v| v.checked_add(d.scratch))
                .and_then(|v| v.checked_add(d.other))
                .ok_or(Error::Invalid)?;
            if total == 0 {
                return Err(Error::Invalid);
            }
            for n in [d.pool, d.weights, d.kv, d.scratch, d.other] {
                bytes.extend_from_slice(&n.to_le_bytes());
            }
        }
        Ok(codec::hash(&bytes))
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Authorization {
    pub receipt: Digest,
    pub plan: Digest,
    pub boot: Digest,
    pub setting_review: Digest,
    pub review: Review,
    pub support: Capability,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cleanup {
    pub attempt: Digest,
    pub scope: Digest,
    pub stable_config: Digest,
    pub reservation: Reservation,
    pub receipt: Digest,
    pub physical_released: bool,
}
/// These methods are a trusted-host boundary, not user inputs. The host must
/// resolve exact signed/authorized evidence, the active pool lease and global
/// recovery barrier; never implement them with untrusted runtime booleans.
pub trait Authority {
    fn global_ready(&mut self, boot: Digest, pool_snapshot: Digest) -> bool;
    fn authorize(&mut self, authorization: &Authorization, plan: &Plan, current: Manifest) -> bool;
    fn cleanup(&mut self, cleanup: &Cleanup, recovery_boot: Digest) -> bool;
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Held {
    reservation: Reservation,
    stable_config: Digest,
    setting: super::integration::Setting,
    expires_at: u64,
}
/// Single-use dispatch intent, returned only after durable commit. It is not
/// Clone and cannot be reconstructed from journal data after restart.
#[derive(Debug, PartialEq, Eq)]
pub struct LaunchPermit {
    attempt: Digest,
    launch: Digest,
    reservation: Reservation,
    prepared_at: u64,
    expires_at: u64,
}
impl LaunchPermit {
    pub fn attempt(&self) -> Digest {
        self.attempt
    }
    pub fn launch(&self) -> Digest {
        self.launch
    }
    pub fn reservation(&self) -> Reservation {
        self.reservation
    }
    pub fn expires_at(&self) -> u64 {
        self.expires_at
    }
}
/// Separate trusted supervisor boundary: verifies launch intent and the
/// actual runtime execution acknowledgement against the physical lease.
pub trait LaunchAuthority {
    fn authorize_launch(
        &mut self,
        attempt: Digest,
        launch: Digest,
        reservation: Reservation,
        current: Manifest,
    ) -> bool;
    fn confirm_started(
        &mut self,
        attempt: Digest,
        launch: Digest,
        execution: Digest,
        reservation: Reservation,
    ) -> bool;
}
pub struct Coordinator {
    journal: sqlite::Journal,
    boot: Digest,
    pool_snapshot: Digest,
    held: BTreeMap<Digest, Held>,
    placements: BTreeMap<Digest, placement::Placement>,
    uncertain: bool,
}
impl Coordinator {
    pub fn new(
        journal: sqlite::Journal,
        boot: Digest,
        pool_snapshot: Digest,
    ) -> Result<Self, Error> {
        if !super::present(boot) || !super::present(pool_snapshot) {
            return Err(Error::Invalid);
        }
        journal.entries().map_err(Error::Journal)?;
        Ok(Self {
            journal,
            boot,
            pool_snapshot,
            held: BTreeMap::new(),
            placements: BTreeMap::new(),
            uncertain: false,
        })
    }
    pub fn entries(&self) -> Result<&[registry::Entry], Error> {
        if self.uncertain {
            return Err(Error::RecoveryRequired);
        }
        self.journal.entries().map_err(Error::Journal)
    }
    pub async fn register_speed(&mut self, id: Digest, e: super::Eligible) -> Result<(), Error> {
        self.entries()?;
        self.journal
            .register_speed(id, e)
            .await
            .map_err(Error::Journal)
    }
    pub async fn register_capacity(
        &mut self,
        id: Digest,
        e: super::capacity::Eligible,
    ) -> Result<(), Error> {
        self.entries()?;
        self.journal
            .register_capacity(id, e)
            .await
            .map_err(Error::Journal)
    }
    pub async fn discard(
        &mut self,
        id: Digest,
        m: Manifest,
        evidence: Digest,
        reason: registry::DiscardReason,
    ) -> Result<(), Error> {
        self.entries()?;
        self.journal
            .discard(id, m, evidence, reason)
            .await
            .map_err(Error::Journal)
    }
    fn unresolved(&self) -> Result<bool, Error> {
        Ok(self.entries()?.iter().any(|e| {
            matches!(e.state, State::Stopping | State::Unknown)
                || (e.state == State::Admitted && !self.held.contains_key(&e.attempt))
        }))
    }
    /// The caller passes the SAME global F21 ledger used by other jobs.
    /// No physical process may start before this durable admission returns.
    /// Dropping the future after reserve leaves the coordinator quarantined.
    #[allow(clippy::too_many_arguments)]
    pub async fn admit(
        &mut self,
        ledger: &mut planning::Ledger,
        catalog: &Catalog,
        settings: &Settings,
        current: Manifest,
        auth: Authorization,
        plan: &Plan,
        authority: &mut impl Authority,
        now: u64,
        max_age: u64,
    ) -> Result<registry::Admission, Error> {
        // Hybrid/tensor require a consumed, independently authenticated
        // topology. A raw memory-only Plan is insufficient for either.
        if plan.topology.is_some()
            || matches!(
                current.key.kind,
                super::Kind::HybridPlacement | super::Kind::Tensor
            )
        {
            return Err(Error::Unauthorized);
        }
        self.admit_inner(
            ledger, catalog, settings, current, auth, plan, authority, now, max_age,
        )
        .await
    }

    /// Bind the independently reviewed topology to the actual durable
    /// reservation, then use the same journal, global barrier and F21 ledger.
    /// No second reservation, no alternate launch or physical dispatch.
    #[allow(clippy::too_many_arguments)]
    pub async fn admit_placement(
        &mut self,
        ledger: &mut planning::Ledger,
        catalog: &Catalog,
        settings: &Settings,
        current: Manifest,
        auth: Authorization,
        placement: placement::Placement,
        placement_authority: &mut impl placement::Authority,
        authority: &mut impl Authority,
        now: u64,
        max_age: u64,
    ) -> Result<registry::Admission, Error> {
        if self.uncertain || self.unresolved()? {
            return Err(Error::RecoveryRequired);
        }
        let binding = placement.binding();
        let plan = placement
            .durable_plan(self.boot)
            .map_err(Error::Placement)?;
        if binding.key != current.key
            || !matches!(
                current.key.kind,
                super::Kind::HybridPlacement | super::Kind::Tensor
            )
            || binding.review != auth.review.approval
            || auth.plan != plan.digest()?
        {
            return Err(Error::Drift);
        }
        let reservation = placement
            .revalidate(now, placement_authority)
            .map_err(Error::Placement)?;
        if reservation.review.scheduler_receipt != auth.receipt
            || reservation.review.attempt != auth.review.attempt
            || reservation.review.key != current.key
            || plan.topology != Some(binding.plan_digest)
            || reservation.review.plan != binding.plan_digest
            || reservation.demands != plan.demands
        {
            return Err(Error::Drift);
        }
        let admission = self
            .admit_inner(
                ledger, catalog, settings, current, auth, &plan, authority, now, max_age,
            )
            .await?;
        self.placements.insert(plan.attempt, placement);
        Ok(admission)
    }

    #[allow(clippy::too_many_arguments)]
    async fn admit_inner(
        &mut self,
        ledger: &mut planning::Ledger,
        catalog: &Catalog,
        settings: &Settings,
        current: Manifest,
        auth: Authorization,
        plan: &Plan,
        authority: &mut impl Authority,
        now: u64,
        max_age: u64,
    ) -> Result<registry::Admission, Error> {
        if self.uncertain || self.unresolved()? {
            return Err(Error::RecoveryRequired);
        }
        if !authority.global_ready(self.boot, self.pool_snapshot) {
            return Err(Error::RecoveryRequired);
        }
        let review = auth.review;
        if review.manifest != current
            || review.attempt != plan.attempt
            || plan.boot != self.boot
            || auth.boot != self.boot
            || plan.pool_snapshot != self.pool_snapshot
            || plan.catalog_revision != catalog.revision()
            || plan.settings_revision != settings.revision()
            || auth.plan != plan.digest()?
            || catalog.capability(current.key) != Some(auth.support)
            || current.key.scope != self.journal.scope()
        {
            return Err(Error::Drift);
        }
        if now >= review.expires_at || now >= plan.expires_at || review.expires_at > plan.expires_at
        {
            return Err(Error::Expired);
        }
        if settings.effective(current.key, catalog, now, max_age) != Mode::ReviewedUse {
            return Err(Error::Disabled);
        }
        let setting = settings.setting(current.key).ok_or(Error::Disabled)?;
        if auth.setting_review != setting.review
            || review.expires_at > setting.expires_at
            || !super::present(auth.receipt)
        {
            return Err(Error::Drift);
        }
        if self.held.contains_key(&plan.attempt) {
            return Err(Error::Duplicate);
        }
        let entry = self
            .entries()?
            .iter()
            .find(|e| e.attempt == plan.attempt)
            .ok_or(Error::Missing)?;
        if entry.state != State::AwaitingReview {
            return Err(Error::Busy);
        }
        if !authority.authorize(&auth, plan, current) {
            return Err(Error::Unauthorized);
        }
        let reservation = Reservation {
            boot: self.boot,
            pool_snapshot: self.pool_snapshot,
            plan: auth.plan,
            job: plan.job,
            setting_review: setting.review,
            catalog_revision: plan.catalog_revision,
            settings_revision: plan.settings_revision,
        };
        ledger
            .reserve(plan.job, &plan.demands)
            .map_err(Error::Ledger)?;
        self.held.insert(
            plan.attempt,
            Held {
                reservation,
                stable_config: current.stable_config,
                setting,
                expires_at: review.expires_at,
            },
        );
        // Fail closed on cancellation, conflict or ambiguous durable result.
        self.uncertain = true;
        match self
            .journal
            .admit_reserved(
                review,
                current,
                auth.support,
                auth.receipt,
                reservation,
                now,
            )
            .await
        {
            Ok(permit) => {
                self.uncertain = false;
                Ok(permit)
            }
            Err(
                e @ sqlite::Error::Journal(
                    registry::Error::Invalid
                    | registry::Error::Duplicate
                    | registry::Error::Missing
                    | registry::Error::WrongState
                    | registry::Error::Drift
                    | registry::Error::Disabled
                    | registry::Error::Expired
                    | registry::Error::Busy
                    | registry::Error::Full,
                ),
            ) => {
                // These errors precede SQL commit. No permit or physical effect.
                ledger.release(plan.job, true).map_err(Error::Ledger)?;
                self.held.remove(&plan.attempt);
                self.uncertain = false;
                Err(Error::Journal(e))
            }
            Err(e) => Err(Error::Journal(e)),
        }
    }
    /// Persist a unique dispatch intent immediately before the host starts a
    /// runtime. Recheck flags, support, global recovery and exact admission.
    /// The host must consume the permit once, before expiry; after crash or
    /// ambiguity it must reconcile, never replay the durable intent.
    #[allow(clippy::too_many_arguments)]
    pub async fn prepare_launch(
        &mut self,
        permit: registry::Admission,
        launch: Digest,
        current: Manifest,
        catalog: &Catalog,
        settings: &Settings,
        authority: &mut impl Authority,
        supervisor: &mut impl LaunchAuthority,
        now: u64,
        max_age: u64,
    ) -> Result<LaunchPermit, Error> {
        if self.placements.contains_key(&permit.attempt())
            || matches!(
                current.key.kind,
                super::Kind::HybridPlacement | super::Kind::Tensor
            )
        {
            return Err(Error::Unauthorized);
        }
        self.prepare_launch_inner(
            permit, launch, current, catalog, settings, authority, supervisor, now, max_age,
        )
        .await
    }
    /// A topology-aware launch must reauthenticate the same retained plan.
    /// No generic launch bypass and no reconstruction from a durable hash alone.
    #[allow(clippy::too_many_arguments)]
    pub async fn prepare_placement_launch(
        &mut self,
        permit: registry::Admission,
        launch: Digest,
        current: Manifest,
        catalog: &Catalog,
        settings: &Settings,
        authority: &mut impl Authority,
        placement_authority: &mut impl placement::Authority,
        supervisor: &mut impl LaunchAuthority,
        now: u64,
        max_age: u64,
    ) -> Result<LaunchPermit, Error> {
        if self.uncertain || self.unresolved()? {
            return Err(Error::RecoveryRequired);
        }
        let id = permit.attempt();
        let reviewed = self.placements.get(&id).ok_or(Error::Unauthorized)?;
        let held = self.held.get(&id).ok_or(Error::Missing)?;
        let plan = reviewed.durable_plan(self.boot).map_err(Error::Placement)?;
        if reviewed.binding().key != current.key
            || plan.digest()? != held.reservation.plan
            || !matches!(
                current.key.kind,
                super::Kind::HybridPlacement | super::Kind::Tensor
            )
        {
            return Err(Error::Drift);
        }
        reviewed
            .revalidate(now, placement_authority)
            .map_err(Error::Placement)?;
        self.prepare_launch_inner(
            permit, launch, current, catalog, settings, authority, supervisor, now, max_age,
        )
        .await
    }
    #[allow(clippy::too_many_arguments)]
    async fn prepare_launch_inner(
        &mut self,
        permit: registry::Admission,
        launch: Digest,
        current: Manifest,
        catalog: &Catalog,
        settings: &Settings,
        authority: &mut impl Authority,
        supervisor: &mut impl LaunchAuthority,
        now: u64,
        max_age: u64,
    ) -> Result<LaunchPermit, Error> {
        if self.uncertain
            || self.unresolved()?
            || !authority.global_ready(self.boot, self.pool_snapshot)
        {
            return Err(Error::RecoveryRequired);
        }
        if !super::present(launch) || now >= permit.expires_at() {
            return Err(Error::Expired);
        }
        let id = permit.attempt();
        let h = self.held.get(&id).copied().ok_or(Error::Missing)?;
        let e = self
            .entries()?
            .iter()
            .find(|e| e.attempt == id)
            .ok_or(Error::Missing)?;
        let b = e.decision.binding().ok_or(Error::Drift)?;
        if e.state != State::Admitted || e.launch.is_some() {
            return Err(Error::Busy);
        }
        if current != b.manifest
            || permit.key() != current.key
            || e.approval != Some(permit.approval())
            || e.scheduler_receipt != Some(permit.scheduler_receipt())
            || e.reservation != Some(h.reservation)
            || catalog.capability(current.key) != Some(b.support)
            || settings.setting(current.key) != Some(h.setting)
            || catalog.revision() != h.reservation.catalog_revision
            || settings.revision() != h.reservation.settings_revision
        {
            return Err(Error::Drift);
        }
        if settings.effective(current.key, catalog, now, max_age) != Mode::ReviewedUse {
            return Err(Error::Disabled);
        }
        if !supervisor.authorize_launch(id, launch, h.reservation, current) {
            return Err(Error::Unauthorized);
        }
        self.uncertain = true;
        self.journal
            .prepare_launch(id, h.reservation, launch, now)
            .await
            .map_err(Error::Journal)?;
        self.uncertain = false;
        Ok(LaunchPermit {
            attempt: id,
            launch,
            reservation: h.reservation,
            prepared_at: now,
            expires_at: permit.expires_at(),
        })
    }
    /// Called only after the external physical start. Consumes the permit;
    /// uncertain acknowledgements leave the reservation fenced.
    pub async fn confirm_started(
        &mut self,
        permit: LaunchPermit,
        execution: Digest,
        supervisor: &mut impl LaunchAuthority,
        now: u64,
    ) -> Result<(), Error> {
        self.entries()?;
        let e = self
            .entries()?
            .iter()
            .find(|e| e.attempt == permit.attempt)
            .ok_or(Error::Missing)?;
        if e.state != State::Admitted
            || e.launch != Some(permit.launch)
            || e.reservation != Some(permit.reservation)
        {
            return Err(Error::Drift);
        }
        if now < permit.prepared_at
            || now >= permit.expires_at
            || !super::present(execution)
            || !supervisor.confirm_started(
                permit.attempt,
                permit.launch,
                execution,
                permit.reservation,
            )
            || self
                .entries()?
                .iter()
                .any(|entry| entry.execution == Some(execution))
        {
            // Persist Unknown instead of permanently disabling local cleanup.
            // A storage failure still poisons the coordinator until recovery.
            self.uncertain = true;
            self.journal
                .lost(permit.attempt)
                .await
                .map_err(Error::Journal)?;
            self.uncertain = false;
            return Err(Error::Unauthorized);
        }
        self.uncertain = true;
        self.journal
            .confirm_started(permit.attempt, permit.launch, execution)
            .await
            .map_err(Error::Journal)?;
        self.uncertain = false;
        Ok(())
    }
    /// Determine which admitted jobs must stop after flag/support/TTL changes.
    /// No runtime stop is implied; the host sends the actual stop request.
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
                let Some(h) = self.held.get(&e.attempt) else {
                    return true;
                };
                let Some(b) = e.decision.binding() else {
                    return true;
                };
                now >= h.expires_at
                    || now >= b.valid_until
                    || catalog.revision() != h.reservation.catalog_revision
                    || settings.revision() != h.reservation.settings_revision
                    || catalog.capability(b.manifest.key) != Some(b.support)
                    || settings.setting(b.manifest.key) != Some(h.setting)
                    || settings.effective(b.manifest.key, catalog, now, max_age)
                        != Mode::ReviewedUse
            })
            .map(|e| e.attempt)
            .collect())
    }
    pub async fn stop(&mut self, id: Digest) -> Result<(), Error> {
        self.entries()?;
        self.journal.stop(id).await.map_err(Error::Journal)
    }
    pub async fn lost(&mut self, id: Digest) -> Result<(), Error> {
        self.entries()?;
        self.journal.lost(id).await.map_err(Error::Journal)
    }
    /// Commit cleanup before releasing accounting. A receipt must bind the
    /// entire durable reservation, not simply a job ID or a boolean.
    pub async fn finish(
        &mut self,
        ledger: &mut planning::Ledger,
        c: Cleanup,
        authority: &mut impl Authority,
    ) -> Result<(), Error> {
        self.entries()?;
        let h = self.held.get(&c.attempt).copied().ok_or(Error::Missing)?;
        let e = self
            .entries()?
            .iter()
            .find(|e| e.attempt == c.attempt)
            .ok_or(Error::Missing)?;
        if !matches!(e.state, State::Stopping | State::Unknown) {
            return Err(Error::Busy);
        }
        if e.reservation != Some(h.reservation) {
            return Err(Error::Drift);
        }
        if self.entries()?.iter().any(|e| e.cleanup == Some(c.receipt)) {
            return Err(Error::Duplicate);
        }
        if c.scope != self.journal.scope()
            || c.reservation != h.reservation
            || c.stable_config != h.stable_config
        {
            return Err(Error::Drift);
        }
        if !c.physical_released || !super::present(c.receipt) || !authority.cleanup(&c, self.boot) {
            return Err(Error::Unauthorized);
        }
        self.uncertain = true;
        self.journal
            .rollback(c.attempt, c.stable_config, c.receipt, true)
            .await
            .map_err(Error::Journal)?;
        ledger
            .release(c.reservation.job, true)
            .map_err(Error::Ledger)?;
        self.held.remove(&c.attempt);
        self.placements.remove(&c.attempt);
        self.uncertain = false;
        Ok(())
    }
    /// After restart, durable reservations remain quarantined. A new boot's
    /// ledger is rebuilt by the host; never release an old job ID in it.
    /// Legacy admissions lacking a durable reservation require separate
    /// operator reconciliation and are not accepted here.
    pub async fn reconcile_reopened(
        &mut self,
        c: Cleanup,
        authority: &mut impl Authority,
    ) -> Result<(), Error> {
        if self.uncertain || self.held.contains_key(&c.attempt) {
            return Err(Error::RecoveryRequired);
        }
        let e = self
            .entries()?
            .iter()
            .find(|e| e.attempt == c.attempt)
            .ok_or(Error::Missing)?;
        if e.state != State::Unknown
            || e.reservation != Some(c.reservation)
            || c.scope != self.journal.scope()
            || e.decision.manifest().stable_config != c.stable_config
            || c.reservation.boot == self.boot
        {
            return Err(Error::Drift);
        }
        if !c.physical_released || !super::present(c.receipt) || !authority.cleanup(&c, self.boot) {
            return Err(Error::Unauthorized);
        }
        self.journal
            .rollback(c.attempt, c.stable_config, c.receipt, true)
            .await
            .map_err(Error::Journal)
    }
}
