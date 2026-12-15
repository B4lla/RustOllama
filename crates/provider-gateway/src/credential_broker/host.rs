//! Principal service: serialized ownership of both durable journals.
//! An authenticated F01 exclusive lease and real OS/anchor backends must
//! already be held by the caller for the entire service lifetime. This
//! module does not obtain OS identity, mTLS or a cross-process lease.
//! Do not expose this service directly as IPC; callers must authenticate
//! users, peers and live observations before invoking it.
use super::{
    Access, CredentialRef, Dispatch, Error as BrokerError, Grant, Hash, Live, Node, Operation,
    Outcome, Phase, Review, connector_adapter, git_adapter,
    journal::{DurableBroker, JournalError},
    maintenance, native_adapter, remote_result, supervised,
};
use crate::AccountKey;
use crate::credential_vault::{
    OsStore, Purpose, Secret, Slot,
    journal::DurableVault,
    lifecycle::{Health, Rotation, Status},
};
use ai_domain::{EvidenceId, JobId};
use std::{sync::Arc, time::Duration};
use tokio::sync::{Mutex, watch};

mod registered;
pub use registered::{RegisteredCollector, RegisteredRun};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Authority(JournalError),
    Unanchored,
    Recovery,
    Clock,
    StopFailed,
    Configuration,
}
impl From<JournalError> for Error {
    fn from(e: JournalError) -> Self {
        Self::Authority(e)
    }
}

/// Authenticated principal-local metadata. A revoked account cannot
/// select even a still-present slot. No secret bytes or remote endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountInventory {
    pub account: AccountKey,
    pub revoked: bool,
    pub available: bool,
    pub slots: Vec<Status>,
}

/// A linear, revision-bound review of physical removal of local Git and
/// connector credentials. Official native session logout is separate.
/// No serialization or automatic retry.
pub struct AccountCleanup {
    account: AccountKey,
    revisions: (u64, u64),
    slots: Vec<Slot>,
}
impl AccountCleanup {
    pub fn account(&self) -> &AccountKey {
        &self.account
    }
    pub fn slots(&self) -> &[Slot] {
        &self.slots
    }
}

/// Exact, local-only review of a stopped registered execution. The
/// private fields prevent constructing a recovery plan from IPC flags.
#[derive(Clone, PartialEq, Eq)]
pub struct RegisteredRecoveryPlan {
    grant: Grant,
    handle: Hash,
    revisions: (u64, u64),
}
impl RegisteredRecoveryPlan {
    pub fn grant(&self) -> Grant {
        self.grant
    }
    pub fn handle(&self) -> Hash {
        self.handle
    }
    pub fn revisions(&self) -> (u64, u64) {
        self.revisions
    }
}

/// No mutable journal references are exposed. A single host lock serializes
/// maintenance, grants, revocations and adapter effects in this process.
pub struct Service<B> {
    broker: DurableBroker,
    vault: DurableVault<B>,
    emergency: Vec<Grant>,
    requested: Vec<Grant>,
    git_outcome: Option<(Grant, Outcome)>,
    stop_registry: StopRegistry,
}

impl<B: OsStore> Service<B> {
    pub fn new(broker: DurableBroker, vault: DurableVault<B>) -> Result<Self, Error> {
        if !broker.anchored() || !vault.anchored() {
            return Err(Error::Unanchored);
        }
        broker.check_pair(&vault)?;
        if broker.recovery_required() || vault.pending().is_some() {
            return Err(Error::Recovery);
        }
        Ok(Self {
            broker,
            vault,
            emergency: Vec::new(),
            requested: Vec::new(),
            git_outcome: None,
            stop_registry: StopRegistry::default(),
        })
    }

    pub fn shared(self) -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(self))
    }
    /// One registry for the full lifetime of this service. A clone shares
    /// the exact signal slot; never construct a second registry for it.
    pub fn stop_registry(&self) -> StopRegistry {
        self.stop_registry.clone()
    }

    pub fn available(&self) -> bool {
        self.broker.available()
    }
    pub fn dispatch_held(&self) -> bool {
        self.broker.dispatch_held()
    }

    /// Shutdown/lease release must account for both journals and the
    /// physical registry, including a registration retained after a
    /// durable close. A poisoned registry is never considered idle.
    pub fn reconciliation_required(&self) -> bool {
        self.dispatch_held()
            || self.vault.pending().is_some()
            || !self.stop_registry.empty().unwrap_or(false)
    }

    /// Verify the suspended authority and both journals before releasing
    /// the host lease. External cleanup must already be reconciled.
    pub async fn shutdown_ready(&mut self) -> Result<bool, Error> {
        self.verify().await?;
        Ok(!self.available() && !self.reconciliation_required())
    }

    pub fn revisions(&self) -> (u64, u64) {
        (self.broker.revision(), self.vault.revision())
    }
    /// In-memory display only. For management decisions verify both
    /// anchors using account_inventory/plan_account_cleanup first.
    pub fn inspect(&self, now: u64, warning_ms: u64) -> Result<Vec<Status>, Error> {
        let mut slots = self
            .vault
            .inspect(now, warning_ms)
            .map_err(|_| Error::Authority(JournalError::Vault))?;
        for entry in &mut slots {
            if matches!(
                entry.health,
                Health::Active | Health::Expiring | Health::Expired
            ) && (self.broker.account_revoked(&entry.slot.account)
                || self.broker.locator_revoked(entry.slot.locator))
            {
                entry.health = Health::Revoked;
            }
        }
        Ok(slots)
    }

    fn check_account(&self, account: &AccountKey) -> Result<(), Error> {
        if &account.owner != self.broker.owner() {
            return Err(JournalError::Broker(BrokerError::Scope).into());
        }
        Ok(())
    }

    /// Verified, scoped inventory includes tombstones for generation history.
    /// Available reflects the principal, not provider login or network state.
    pub async fn account_inventory(
        &mut self,
        now: u64,
        account: &AccountKey,
        warning_ms: u64,
    ) -> Result<AccountInventory, Error> {
        self.check_account(account)?;
        self.verify().await?;
        let slots = self
            .inspect(now, warning_ms)?
            .into_iter()
            .filter(|status| &status.slot.account == account)
            .collect();
        Ok(AccountInventory {
            account: account.clone(),
            revoked: self.broker.account_revoked(account),
            available: self.broker.available(),
            slots,
        })
    }

    /// Resolve exactly one current local slot, without reading secret bytes.
    /// No implicit default account, cross-purpose substitution or provider
    /// OAuth/session handling. The resulting reference is NOT authorization:
    /// review/issue/redeem must still validate fresh live evidence.
    pub async fn select_credential(
        &mut self,
        now: u64,
        account: &AccountKey,
        purpose: Purpose,
    ) -> Result<CredentialRef, Error> {
        let inventory = self.account_inventory(now, account, 0).await?;
        if inventory.revoked
            || !inventory.available
            || self.broker.dispatch_held()
            || purpose == Purpose::NativeProvider
        {
            return Err(JournalError::Broker(BrokerError::Denied).into());
        }
        let mut candidates = inventory.slots.iter().filter(|s| {
            s.slot.purpose == purpose && matches!(s.health, Health::Active | Health::Expiring)
        });
        let slot = &candidates.next().ok_or(JournalError::Vault)?.slot;
        if candidates.next().is_some() {
            return Err(JournalError::Vault.into());
        }
        let service = match purpose {
            Purpose::Git => super::Service::Git,
            Purpose::Connector => super::Service::Connector,
            Purpose::NativeProvider => return Err(JournalError::Vault.into()),
        };
        let reference = CredentialRef {
            id: slot.locator,
            generation: slot.generation,
            account: account.clone(),
            service,
        };
        if !self.vault.is_current(&reference, now) {
            return Err(JournalError::Vault.into());
        }
        Ok(reference)
    }

    /// Review only after durable account revocation and no outstanding
    /// dispatch or vault intent. This never accesses the OS store.
    pub async fn plan_account_cleanup(
        &mut self,
        now: u64,
        account: &AccountKey,
    ) -> Result<AccountCleanup, Error> {
        let inventory = self.account_inventory(now, account, 0).await?;
        // A terminal/stop registration can outlive the durable dispatch.
        // Do not remove any credential until that exact registration closes.
        self.require_idle_registry()?;
        if !inventory.revoked || self.broker.dispatch_held() || self.vault.pending().is_some() {
            return Err(JournalError::Busy.into());
        }
        let slots = inventory
            .slots
            .into_iter()
            .filter(|status| {
                status.health != Health::Deleted && status.slot.purpose != Purpose::NativeProvider
            })
            .map(|status| status.slot)
            .collect();
        Ok(AccountCleanup {
            account: account.clone(),
            revisions: self.revisions(),
            slots,
        })
    }

    /// Consume the exact reviewed plan. Each slot is journaled and verified
    /// separately. On any failure stop, keep durable revocation, and require
    /// a new inventory/review (and recovery if necessary). Not atomic across
    /// the OS store; earlier verified deletions remain committed.
    pub async fn cleanup_account(
        &mut self,
        now: u64,
        plan: AccountCleanup,
        confirmed: bool,
    ) -> Result<usize, Error> {
        if !confirmed {
            return Err(JournalError::Broker(BrokerError::Denied).into());
        }
        let current = self.plan_account_cleanup(now, &plan.account).await?;
        if plan.revisions != current.revisions || plan.slots != current.slots {
            return Err(JournalError::Stale.into());
        }
        let count = plan.slots.len();
        for slot in &plan.slots {
            self.remove(now, slot, true).await?;
        }
        Ok(count)
    }

    fn fail_closed(&mut self) {
        for grant in self.broker.emergency_stop() {
            if !self.emergency.contains(&grant) {
                self.emergency.push(grant);
            }
        }
        // This service owns exactly one registry. A poisoned authority
        // must stop its registered effect even if its journal is unreadable.
        self.stop_registry.request_active_stop();
    }

    fn signal_registered_stops(&self) {
        self.broker.signal_stops();
        for grant in self.broker.stop_required() {
            self.stop_registry.request_if_matches(&grant);
        }
    }

    fn require_idle_registry(&self) -> Result<(), Error> {
        if self.stop_registry.empty()? {
            Ok(())
        } else {
            Err(Error::Recovery)
        }
    }

    // Stop requests are latched independently from the broker's Control.
    // Even a previously collected terminal cannot override a stop.
    fn check_registered_stop(&mut self, now: u64, grant: &Grant) -> Result<(), Error> {
        match self.stop_registry.stopped_for(grant) {
            Ok(false) => Ok(()),
            Ok(true) => {
                if self.broker.interrupt(now, grant).is_err() {
                    self.fail_closed();
                }
                self.signal_registered_stops();
                Err(Error::Recovery)
            }
            Err(error) => {
                self.fail_closed();
                Err(error)
            }
        }
    }

    async fn verify(&mut self) -> Result<(), Error> {
        let result = async {
            self.broker.check_pair(&self.vault)?;
            self.broker.verify_current().await?;
            self.vault
                .verify_current()
                .await
                .map_err(|_| JournalError::Vault)?;
            Ok::<(), JournalError>(())
        }
        .await;
        if let Err(e) = result {
            self.fail_closed();
            return Err(e.into());
        }
        Ok(())
    }

    /// The native session is verified through the official supervisor,
    /// never through a generic vault read. Git/connector operations on this
    /// service require a current registered local slot in addition to Live.
    fn admit(&self, now: u64, access: &Access) -> Result<(), Error> {
        if !self.broker.available() {
            return Err(JournalError::Broker(BrokerError::Offline).into());
        }
        if &access.credential.account.owner != self.broker.owner() {
            return Err(JournalError::Broker(BrokerError::Scope).into());
        }
        if !matches!(&access.operation, Operation::Native(_))
            && !self.vault.is_current(&access.credential, now)
        {
            return Err(JournalError::Broker(BrokerError::Denied).into());
        }
        Ok(())
    }

    pub async fn review(
        &mut self,
        now: u64,
        access: Access,
        live: &Live,
        evidence: EvidenceId,
        ttl: u64,
    ) -> Result<Review, Error> {
        self.verify().await?;
        self.require_idle_registry()?;
        self.admit(now, &access)?;
        Ok(self.broker.review(now, access, live, evidence, ttl)?)
    }
    pub async fn issue(
        &mut self,
        now: u64,
        review: Review,
        live: &Live,
        nonce: Hash,
        confirmed: bool,
        push_confirmed: bool,
    ) -> Result<Grant, Error> {
        self.verify().await?;
        self.require_idle_registry()?;
        self.admit(now, review.access())?;
        Ok(self
            .broker
            .issue(now, review, live, nonce, confirmed, push_confirmed)
            .await?)
    }
    pub async fn redeem(
        &mut self,
        now: u64,
        grant: Grant,
        peer: Node,
        live: &Live,
    ) -> Result<Dispatch, Error> {
        self.verify().await?;
        // A reconciled journal does not by itself clear the physical stop
        // registration. Every redemption path must respect that barrier.
        self.require_idle_registry()?;
        self.admit(now, &live.access)?;
        let dispatch = self.broker.redeem(now, grant, peer, live).await?;
        self.git_outcome = None;
        Ok(dispatch)
    }
    /// Synchronous laboratory adapter; does not support concurrent stops.
    pub async fn execute_git(
        &mut self,
        now: u64,
        d: &Dispatch,
        live: &Live,
        repo: &git_adapter::Repository,
        request: &git_adapter::Request,
        host: &git_adapter::HostObservation,
        adapter: &mut impl git_adapter::LocalGitAdapter,
    ) -> Result<Outcome, Error> {
        self.verify().await?;
        self.admit(now, d.access())?;
        let outcome = self
            .broker
            .execute_git(now, d, live, repo, request, host, adapter)?;
        self.git_outcome = Some((d.grant(), outcome));
        Ok(outcome)
    }
    /// Synchronous laboratory adapter; use launch_connector for supervision.
    pub async fn execute_connector(
        &mut self,
        now: u64,
        d: &Dispatch,
        live: &Live,
        request: &connector_adapter::Request,
        host: &connector_adapter::HostObservation,
        adapter: &mut impl connector_adapter::LocalConnectorAdapter,
    ) -> Result<Outcome, Error> {
        self.verify().await?;
        self.admit(now, d.access())?;
        Ok(self
            .broker
            .execute_connector(&mut self.vault, now, d, live, request, host, adapter)
            .await?)
    }
    /// Synchronous laboratory adapter; use launch_native for supervision.
    pub async fn execute_native(
        &mut self,
        now: u64,
        d: &Dispatch,
        live: &Live,
        request: &[u8],
        host: &native_adapter::HostObservation,
        adapter: &mut impl native_adapter::LocalNativeAdapter,
    ) -> Result<native_adapter::Terminal, Error> {
        self.verify().await?;
        self.admit(now, d.access())?;
        Ok(self
            .broker
            .execute_native(now, d, live, request, host, adapter)?)
    }
    /// Preferred production-facing contract: launch briefly under the
    /// service lock, then let the external supervisor run independently.
    /// The caller must release the mutex after each launch/terminal call.
    pub async fn launch_git(
        &mut self,
        now: u64,
        d: &Dispatch,
        live: &Live,
        repo: &git_adapter::Repository,
        request: &git_adapter::Request,
        host: &git_adapter::HostObservation,
        supervisor: &mut impl supervised::GitSupervisor,
    ) -> Result<supervised::Ticket, Error> {
        self.verify().await?;
        self.admit(now, d.access())?;
        let deadline = self
            .vault
            .current_deadline(&d.access().credential, now)
            .ok_or(JournalError::Vault)?;
        let result = self
            .broker
            .launch_git(now, d, live, repo, request, host, deadline, supervisor);
        self.signal_registered_stops();
        Ok(result?)
    }
    /// Explicit mutation path; no use of the synchronous Git adapter.
    pub async fn launch_push(
        &mut self,
        now: u64,
        d: &Dispatch,
        live: &Live,
        repo: &git_adapter::Repository,
        plan: &git_adapter::PushPlan,
        host: &git_adapter::PushObservation,
        supervisor: &mut impl supervised::PushSupervisor,
    ) -> Result<supervised::Ticket, Error> {
        self.verify().await?;
        self.admit(now, d.access())?;
        let deadline = self
            .vault
            .current_deadline(&d.access().credential, now)
            .ok_or(JournalError::Vault)?;
        let result = self
            .broker
            .launch_push(now, d, live, repo, plan, host, deadline, supervisor);
        self.signal_registered_stops();
        Ok(result?)
    }

    pub async fn launch_connector(
        &mut self,
        now: u64,
        d: &Dispatch,
        live: &Live,
        request: &connector_adapter::Request,
        host: &connector_adapter::HostObservation,
        supervisor: &mut impl supervised::ConnectorSupervisor,
    ) -> Result<supervised::Ticket, Error> {
        self.verify().await?;
        self.admit(now, d.access())?;
        let deadline = self
            .vault
            .current_deadline(&d.access().credential, now)
            .ok_or(JournalError::Vault)?;
        let result = self
            .broker
            .launch_connector(
                &mut self.vault,
                now,
                d,
                live,
                request,
                host,
                deadline,
                supervisor,
            )
            .await;
        self.signal_registered_stops();
        Ok(result?)
    }
    pub async fn launch_native(
        &mut self,
        now: u64,
        d: &Dispatch,
        live: &Live,
        request: &[u8],
        host: &native_adapter::HostObservation,
        supervisor: &mut impl supervised::NativeSupervisor,
    ) -> Result<supervised::Ticket, Error> {
        self.verify().await?;
        self.admit(now, d.access())?;
        let result = self
            .broker
            .launch_native(now, d, live, request, host, supervisor);
        self.signal_registered_stops();
        Ok(result?)
    }
    pub async fn accept_terminal(
        &mut self,
        now: u64,
        d: &Dispatch,
        live: &Live,
        ticket: supervised::Ticket,
        event: supervised::Observation,
    ) -> Result<Outcome, Error> {
        self.verify().await?;
        let grant = d.grant();
        self.check_registered_stop(now, &grant)?;
        if !matches!(&d.access().operation, Operation::Native(_))
            && !self
                .vault
                .current_for_completion(&d.access().credential, &grant, now)
        {
            let interrupted = self.broker.interrupt(now, &grant);
            self.signal_registered_stops();
            interrupted?;
            return Err(JournalError::Broker(BrokerError::Evidence).into());
        }
        let result = self.broker.accept_terminal(now, d, live, ticket, event);
        self.signal_registered_stops();
        let result = result?;
        if matches!(&d.access().operation, Operation::Git(_)) {
            self.git_outcome = Some((grant, result));
        }
        Ok(result)
    }

    pub async fn complete(
        &mut self,
        now: u64,
        d: Dispatch,
        evidence: EvidenceId,
        result: remote_result::Completion,
        live: &Live,
    ) -> Result<remote_result::PendingReceipt, Error> {
        self.verify().await?;
        let grant = d.grant();
        self.check_registered_stop(now, &grant)?;
        if (!matches!(&d.access().operation, Operation::Native(_))
            && !self
                .vault
                .current_for_completion(&d.access().credential, &grant, now))
            || (matches!(&d.access().operation, Operation::Git(_))
                && self.git_outcome != Some((grant, result.outcome)))
        {
            let interrupted = self.broker.interrupt(now, &grant);
            self.signal_registered_stops();
            interrupted?;
            return Err(JournalError::Broker(BrokerError::Evidence).into());
        }
        let result = self
            .broker
            .complete_remote(now, d, evidence, result, live)
            .await;
        self.signal_registered_stops();
        let receipt = result?;
        if let Err(error) = self.broker.close_dispatch(&mut self.vault, &grant).await {
            self.fail_closed();
            return Err(error.into());
        }
        self.git_outcome = None;
        Ok(receipt)
    }
    pub async fn publish(
        &mut self,
        now: u64,
        receipt: remote_result::PendingReceipt,
        peer: Node,
        live: &Live,
    ) -> Result<Vec<u8>, Error> {
        self.verify().await?;
        self.require_idle_registry()?;
        self.admit(now, &live.access)?;
        Ok(self.broker.publish_remote(now, receipt, peer, live)?)
    }

    pub async fn create(
        &mut self,
        now: u64,
        slot: Slot,
        secret: Secret,
        confirmed: bool,
    ) -> Result<(), Error> {
        self.verify().await?;
        self.require_idle_registry()?;
        if !self.broker.available() || self.broker.dispatch_held() {
            return Err(JournalError::Busy.into());
        }
        self.broker.check_new_slot(&slot)?;
        self.vault
            .create(now, slot, secret, confirmed)
            .await
            .map_err(|_| JournalError::Vault.into())
    }
    pub async fn rotate(
        &mut self,
        now: u64,
        old: &Slot,
        new: Slot,
        secret: Secret,
        mode: Rotation,
        confirmed: bool,
    ) -> Result<(), Error> {
        self.verify().await?;
        self.require_idle_registry()?;
        let result = self
            .broker
            .rotate_vault(&mut self.vault, now, old, new, secret, mode, confirmed)
            .await;
        self.signal_registered_stops();
        Ok(result?)
    }
    pub async fn remove(&mut self, now: u64, slot: &Slot, confirmed: bool) -> Result<(), Error> {
        self.verify().await?;
        // Removal may revoke an active credential before returning Busy.
        // Never block revocation merely because the stop registry is active.
        let result = self
            .broker
            .remove_vault(&mut self.vault, now, slot, confirmed)
            .await;
        self.signal_registered_stops();
        Ok(result?)
    }
    pub async fn revoke_account(
        &mut self,
        now: u64,
        account: &AccountKey,
    ) -> Result<Vec<Grant>, Error> {
        self.check_account(account)?;
        self.verify().await?;
        let result = self.broker.revoke_account(now, account).await;
        self.signal_registered_stops();
        Ok(result?)
    }
    pub async fn revoke_node(&mut self, now: u64, node: Hash) -> Result<Vec<Grant>, Error> {
        self.verify().await?;
        let result = self.broker.revoke_node(now, node).await;
        self.signal_registered_stops();
        Ok(result?)
    }
    pub async fn revoke_job(&mut self, now: u64, job: &JobId) -> Result<Vec<Grant>, Error> {
        self.verify().await?;
        let result = self.broker.revoke_job(now, job).await;
        self.signal_registered_stops();
        Ok(result?)
    }
    pub async fn interrupt(&mut self, now: u64, grant: &Grant) -> Result<(), Error> {
        self.verify().await?;
        let result = self.broker.interrupt(now, grant);
        self.signal_registered_stops();
        Ok(result?)
    }
    /// Stop request acceptance is not evidence that effects have stopped.
    /// Only the trusted host/operator may reconcile with fresh evidence.
    pub async fn reconcile(
        &mut self,
        now: u64,
        grant: &Grant,
        evidence: EvidenceId,
        confirmed: bool,
        effects_resolved: bool,
        zero_additional_cost: bool,
    ) -> Result<(), Error> {
        self.verify().await?;
        let result = self.broker
            .reconcile_live(
                now,
                grant,
                evidence,
                confirmed,
                effects_resolved,
                zero_additional_cost,
            )
            .await;
        self.signal_registered_stops();
        result?;
        if let Err(error) = self.broker.close_dispatch(&mut self.vault, grant).await {
            self.fail_closed();
            return Err(error.into());
        }
        self.git_outcome = None;
        Ok(())
    }
    pub async fn set_available(
        &mut self,
        now: u64,
        available: bool,
        confirmed: bool,
    ) -> Result<Vec<Grant>, Error> {
        self.verify().await?;
        if available {
            self.require_idle_registry()?;
        }
        let result = self.broker.set_available(now, available, confirmed).await;
        self.signal_registered_stops();
        Ok(result?)
    }

    /// Observe abandonment independently of the caller collecting a
    /// terminal. A latched stop is not proof of cleanup; it moves the
    /// live effect to Unknown, retaining both journals for recovery.
    async fn observe_registered_stop(&mut self, now: u64) -> Result<(), Error> {
        let stopped = match self.stop_registry.stopped_identity() {
            Ok(stopped) => stopped,
            Err(error) => {
                self.fail_closed();
                return Err(error);
            }
        };
        if let Some((grant, _)) = stopped {
            match self.broker.phase(&grant) {
                Some(Phase::Dispatched | Phase::Unknown) if self.dispatch_held() => {
                    if let Err(error) = self.broker.record_registered_stop(now, &grant).await {
                        self.fail_closed();
                        return Err(error.into());
                    }
                    self.signal_registered_stops();
                }
                Some(Phase::Reconciled) if !self.dispatch_held() => {
                    // Legacy two-step reconciliation may still own the
                    // physical registration until explicit clear.
                }
                _ => {
                    self.fail_closed();
                    return Err(Error::Recovery);
                }
            }
        }
        Ok(())
    }

    /// Explicit cancellation for the exact registered execution.
    /// The physical stop is latched before persisting Unknown. Caller
    /// must keep the runtime/lease until independent cleanup evidence.
    pub async fn request_registered_stop(
        &mut self,
        now: u64,
        grant: &Grant,
        handle: Hash,
    ) -> Result<(), Error> {
        self.verify().await?;
        if !self.dispatch_held()
            || !matches!(self.broker.phase(grant), Some(Phase::Dispatched | Phase::Unknown))
        {
            return Err(Error::Recovery);
        }
        self.stop_registry.request_exact_stop(grant, handle)?;
        self.observe_registered_stop(now).await
    }

    /// Obtain the exact stopped execution and both current journal
    /// revisions. The caller still owes trusted cleanup/cost evidence.
    pub async fn plan_registered_recovery(
        &mut self,
        now: u64,
    ) -> Result<RegisteredRecoveryPlan, Error> {
        self.verify().await?;
        self.observe_registered_stop(now).await?;
        let (grant, handle) = self.stop_registry.stopped_identity()?.ok_or(Error::Recovery)?;
        if !self.dispatch_held() || self.broker.phase(&grant) != Some(Phase::Unknown) {
            return Err(Error::Recovery);
        }
        Ok(RegisteredRecoveryPlan {
            grant,
            handle,
            revisions: self.revisions(),
        })
    }

    /// Trusted host/operator only. Revalidate the exact plan before
    /// consuming cleanup evidence; never infer cleanup from a stop bit
    /// or from a direct child exit. Keep the registry on any failure.
    pub async fn reconcile_registered(
        &mut self,
        now: u64,
        plan: RegisteredRecoveryPlan,
        evidence: EvidenceId,
        confirmed: bool,
        effects_resolved: bool,
        zero_additional_cost: bool,
    ) -> Result<(), Error> {
        let current = self.plan_registered_recovery(now).await?;
        if current != plan {
            return Err(JournalError::Stale.into());
        }
        self.reconcile(
            now,
            &plan.grant,
            evidence,
            confirmed,
            effects_resolved,
            zero_additional_cost,
        ).await?;
        let registry = self.stop_registry();
        if let Err(error) = registry.clear_reconciled(self, &plan.grant, plan.handle).await {
            self.fail_closed();
            return Err(error);
        }
        Ok(())
    }

    async fn tick(&mut self, now: u64, warning_ms: u64) -> Result<maintenance::Report, Error> {
        self.verify().await?;
        self.observe_registered_stop(now).await?;
        match self
            .broker
            .maintenance_tick(&mut self.vault, now, warning_ms)
            .await
        {
            Ok(report) => {
                self.signal_registered_stops();
                Ok(report)
            }
            Err(error) => {
                self.fail_closed();
                Err(error.into())
            }
        }
    }
    fn pending_stops(&mut self) -> Vec<Grant> {
        let mut stops = self.broker.stop_required();
        for grant in &self.emergency {
            if !stops.contains(grant) {
                stops.push(*grant);
            }
        }
        self.requested.retain(|grant| stops.contains(grant));
        stops.retain(|grant| !self.requested.contains(grant));
        stops
    }
    fn send_stops(&mut self, stopper: &mut impl Stopper) -> Result<(), Error> {
        let mut failed = false;
        for grant in self.pending_stops() {
            // At most one automatic request per unresolved grant. Failure
            // also requires explicit operator action, not an automatic loop.
            self.requested.push(grant);
            if stopper.request_stop(&grant).is_err() {
                failed = true;
            }
        }
        if failed {
            self.fail_closed();
            return Err(Error::StopFailed);
        }
        Ok(())
    }
}

/// Host clock must be an authenticated local clock, never a worker timestamp.
pub trait Clock {
    fn now_ms(&self) -> Result<u64, Error>;
}

/// Production-facing wall clock for the principal-local scheduler. The
/// durable journals still reject regression across restarts; supervisor
/// deadlines independently use monotonic elapsed time. Never use a remote
/// peer's timestamp in place of this clock.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;
impl Clock for SystemClock {
    fn now_ms(&self) -> Result<u64, Error> {
        let elapsed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| Error::Clock)?;
        u64::try_from(elapsed.as_millis()).map_err(|_| Error::Clock)
    }
}
/// Must be a bounded, nonblocking request to the real process supervisor.
/// Returning Ok means request accepted only, not process death or cleanup.
pub trait Stopper {
    fn request_stop(&mut self, grant: &Grant) -> Result<(), Error>;
}

/// A local stop signal, not a terminal observation or bearer grant.
#[derive(Clone)]
pub struct StopSignal {
    grant: Grant,
    handle: Hash,
    sender: watch::Sender<bool>,
}
impl StopSignal {
    pub fn new(grant: Grant, handle: Hash, sender: watch::Sender<bool>) -> Result<Self, Error> {
        if handle == [0; 32] {
            return Err(Error::StopFailed);
        }
        Ok(Self {
            grant,
            handle,
            sender,
        })
    }

    fn matches(&self, grant: &Grant, handle: Hash) -> bool {
        self.grant == *grant && self.handle == handle
    }
}

/// Request the exact physical stop on abandonment, even when the registry
/// retains a sender. Never release the registration or durable hold here.
struct StopOnDrop(Option<StopSignal>);
impl StopOnDrop {
    fn request(&self) {
        if let Some(signal) = &self.0 {
            signal.sender.send_replace(true);
        }
    }

    fn disarm(&mut self) {
        self.0 = None;
    }
}
impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.request();
    }
}

/// One independent cancellation signal per principal-wide dispatch.
/// The scheduler may clone this registry without borrowing the running
/// supervisor. Uncertain effects retain their registration until recovery.
#[derive(Clone, Default)]
pub struct StopRegistry {
    active: Arc<std::sync::Mutex<Option<StopSignal>>>,
}
impl StopRegistry {
    fn same_instance(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.active, &other.active)
    }

    fn empty(&self) -> Result<bool, Error> {
        Ok(self.active.lock().map_err(|_| Error::StopFailed)?.is_none())
    }

    fn request_if_matches(&self, grant: &Grant) {
        // A missing registered signal is normal for laboratory adapters.
        // A poisoned mutex must not prevent best-effort cancellation.
        let active = self.active.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(signal) = active.as_ref().filter(|s| s.grant == *grant) {
            signal.sender.send_replace(true);
        }
    }

    fn request_active_stop(&self) {
        let active = self.active.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(signal) = active.as_ref() {
            signal.sender.send_replace(true);
        }
    }

    fn stopped_for(&self, grant: &Grant) -> Result<bool, Error> {
        let active = self.active.lock().map_err(|_| Error::StopFailed)?;
        match active.as_ref() {
            None => Ok(false),
            Some(signal) if signal.grant == *grant => Ok(*signal.sender.borrow()),
            Some(_) => Err(Error::StopFailed),
        }
    }

    fn request_exact_stop(&self, grant: &Grant, handle: Hash) -> Result<(), Error> {
        let active = self.active.lock().map_err(|_| Error::StopFailed)?;
        let signal = active.as_ref().filter(|s| s.matches(grant, handle))
            .ok_or(Error::StopFailed)?;
        signal.sender.send_replace(true);
        Ok(())
    }

    fn stopped_identity(&self) -> Result<Option<(Grant, Hash)>, Error> {
        let active = self.active.lock().map_err(|_| Error::StopFailed)?;
        Ok(active.as_ref().and_then(|signal| {
            if *signal.sender.borrow() {
                Some((signal.grant, signal.handle))
            } else {
                None
            }
        }))
    }

    pub fn register(&self, grant: &Grant, handle: Hash, signal: StopSignal) -> Result<(), Error> {
        let mut active = self.active.lock().map_err(|_| Error::StopFailed)?;
        if active.is_some() || !signal.matches(grant, handle) || *signal.sender.borrow() {
            return Err(Error::StopFailed);
        }
        *active = Some(signal);
        Ok(())
    }

    fn release_completed(&self, grant: &Grant, handle: Hash) -> Result<(), Error> {
        let mut active = self.active.lock().map_err(|_| Error::StopFailed)?;
        if !active.as_ref().is_some_and(|s| s.matches(grant, handle) && !*s.sender.borrow()) {
            // A stop racing the durable close must suppress publication.
            return Err(Error::StopFailed);
        }
        *active = None;
        Ok(())
    }

    fn release(&self, grant: &Grant, handle: Hash) -> Result<(), Error> {
        let mut active = self.active.lock().map_err(|_| Error::StopFailed)?;
        if !active.as_ref().is_some_and(|s| s.matches(grant, handle)) {
            return Err(Error::StopFailed);
        }
        *active = None;
        Ok(())
    }

    /// Requires the same service lock as launch and an already reconciled
    /// durable hold. A signal acknowledgement is never proof of cleanup.
    pub async fn clear_reconciled<B: OsStore>(
        &self,
        service: &mut Service<B>,
        grant: &Grant,
        handle: Hash,
    ) -> Result<(), Error> {
        if !self.same_instance(&service.stop_registry) {
            return Err(Error::StopFailed);
        }
        service.verify().await?;
        if service.dispatch_held()
            || service.broker.phase(grant) != Some(Phase::Reconciled)
            || self.stopped_identity()? != Some((*grant, handle))
        {
            return Err(Error::Recovery);
        }
        self.release(grant, handle)
    }
}
impl Stopper for StopRegistry {
    fn request_stop(&mut self, grant: &Grant) -> Result<(), Error> {
        let active = self.active.lock().map_err(|_| Error::StopFailed)?;
        let signal = active.as_ref().ok_or(Error::StopFailed)?;
        if signal.grant != *grant {
            return Err(Error::StopFailed);
        }
        signal.sender.send_replace(true);
        Ok(())
    }
}

/// Trusted collector paired with its actual local supervisor. The returned
/// future must be cancellation-safe: dropping the wait cannot lose the
/// running task or consume its terminal result.
pub trait ConnectorCollector: supervised::ConnectorSupervisor {
    fn collect_terminal(
        &mut self,
        grant: Grant,
        handle: Hash,
    ) -> impl std::future::Future<Output = Result<supervised::Observation, Error>> + '_;

    fn stop_signal(&self) -> Option<StopSignal> {
        None
    }
}

/// Local-only linear execution session. Owns the exact service, dispatch,
/// ticket and supervisor; never exposes credential bytes or arbitrary
/// completion flags. Do not serialize or accept it over IPC.
///
/// Waiting for a result never holds the service mutex. Dropping this
/// session does not release the durable hold: the supervisor must stop
/// on drop (or when Control closes) and the host must reconcile uncertain
/// effects. Do not abort an in-progress durable journal write.
pub struct ConnectorRun<B, S> {
    stop: StopOnDrop,
    service: Arc<Mutex<Service<B>>>,
    dispatch: Dispatch,
    ticket: supervised::Ticket,
    supervisor: S,
    terminal: Option<supervised::Observation>,
    collection_failed: bool,
    registry: Option<StopRegistry>,
}

impl<B: OsStore, S: ConnectorCollector> ConnectorRun<B, S> {
    /// Redeem and launch under the same service lock. Host evidence must
    /// be independently obtained from an authenticated registry. A
    /// fresh clock sample after redemption bounds the actual launch.
    pub async fn start(
        service: Arc<Mutex<Service<B>>>,
        clock: &impl Clock,
        grant: Grant,
        peer: Node,
        live: &Live,
        request: &connector_adapter::Request,
        host: &connector_adapter::HostObservation,
        supervisor: S,
    ) -> Result<Self, Error> {
        Self::start_inner(
            service, clock, grant, peer, live, request, host, supervisor, None,
        )
        .await
    }

    /// Register the actual cancellation channel before releasing the
    /// durable service mutex. Collection remains outside that mutex.
    pub async fn start_registered(
        service: Arc<Mutex<Service<B>>>,
        clock: &impl Clock,
        grant: Grant,
        peer: Node,
        live: &Live,
        request: &connector_adapter::Request,
        host: &connector_adapter::HostObservation,
        supervisor: S,
        registry: StopRegistry,
    ) -> Result<Self, Error> {
        Self::start_inner(
            service,
            clock,
            grant,
            peer,
            live,
            request,
            host,
            supervisor,
            Some(registry),
        )
        .await
    }

    async fn start_inner(
        service: Arc<Mutex<Service<B>>>,
        clock: &impl Clock,
        grant: Grant,
        peer: Node,
        live: &Live,
        request: &connector_adapter::Request,
        host: &connector_adapter::HostObservation,
        mut supervisor: S,
        registry: Option<StopRegistry>,
    ) -> Result<Self, Error> {
        let (dispatch, ticket, stop) = {
            let mut authority = service.lock().await;
            if let Some(registry) = &registry {
                if !registry.same_instance(&authority.stop_registry) {
                    return Err(Error::StopFailed);
                }
            }
            // Even the laboratory entrypoint cannot overtake a retained
            // signal while the previous effect needs reconciliation.
            if !authority.stop_registry.empty()? {
                return Err(Error::Recovery);
            }
            let now = match clock.now_ms() {
                Ok(now) => now,
                Err(_) => {
                    authority.fail_closed();
                    return Err(Error::Clock);
                }
            };
            let dispatch = authority.redeem(now, grant, peer, live).await?;
            let now = match clock.now_ms() {
                Ok(now) => now,
                Err(_) => {
                    authority.fail_closed();
                    return Err(Error::Clock);
                }
            };
            let ticket = match authority
                .launch_connector(now, &dispatch, live, request, host, &mut supervisor)
                .await
            {
                Ok(ticket) => ticket,
                Err(error) => {
                    // Redemption already owns the durable hold. Do not
                    // release or automatically retry even a failed launch.
                    if authority.interrupt(now, &grant).await.is_err() {
                        authority.fail_closed();
                    }
                    return Err(error);
                }
            };
            let stop = if let Some(registry) = &registry {
                let signal = match supervisor.stop_signal() {
                    Some(signal) if signal.matches(&grant, ticket.handle) => signal,
                    _ => {
                        let _ = authority.interrupt(now, &grant).await;
                        authority.fail_closed();
                        return Err(Error::StopFailed);
                    }
                };
                let stop = StopOnDrop(Some(signal.clone()));
                if let Err(error) = registry.register(&grant, ticket.handle, signal) {
                    let _ = authority.interrupt(now, &grant).await;
                    authority.fail_closed();
                    return Err(error);
                }
                stop
            } else {
                StopOnDrop(None)
            };
            (dispatch, ticket, stop)
        };
        Ok(Self {
            stop,
            service,
            dispatch,
            ticket,
            supervisor,
            terminal: None,
            collection_failed: false,
            registry,
        })
    }

    pub fn deadline_ms(&self) -> u64 {
        self.ticket.deadline_ms()
    }

    /// Stop the registered physical effect and persist its interruption.
    /// Does not collect, publish or clear the registration. The legacy
    /// unregistered lab path cannot use this host cancellation API.
    pub async fn request_stop(&self, clock: &impl Clock) -> Result<(), Error> {
        if self.registry.is_none() {
            return Err(Error::StopFailed);
        }
        self.stop.request();
        let mut authority = self.service.lock().await;
        let now = match clock.now_ms() {
            Ok(now) => now,
            Err(_) => {
                authority.fail_closed();
                return Err(Error::Clock);
            }
        };
        authority.request_registered_stop(now, &self.dispatch.grant(), self.ticket.handle).await
    }

    /// Wait outside the authority lock. Cancellation of this wait leaves
    /// the collector and ticket intact. A returned collector error, unlike
    /// cancellation of the wait, is terminal uncertainty and forbids retry.
    pub async fn collect(&mut self) -> Result<(), Error> {
        if self.collection_failed || self.terminal.is_some() {
            return Err(Error::Recovery);
        }
        match self
            .supervisor
            .collect_terminal(self.dispatch.grant(), self.ticket.handle)
            .await
        {
            Ok(event) => {
                self.terminal = Some(event);
                Ok(())
            }
            Err(error) => {
                self.collection_failed = true;
                self.stop.request();
                Err(error)
            }
        }
    }

    /// Consume the collected evidence and commit the exact matching
    /// result. A fresh live observation must be supplied by the host;
    /// neither the original preflight nor HTTP success bypasses revocation.
    /// No result is published here. Publication is a separate fresh gate.
    pub async fn finish(
        self,
        clock: &impl Clock,
        live: &Live,
        evidence: EvidenceId,
    ) -> Result<remote_result::PendingReceipt, Error> {
        let Self {
            mut stop,
            service,
            dispatch,
            ticket,
            supervisor: _supervisor,
            terminal,
            collection_failed,
            registry,
        } = self;
        let mut authority = service.lock().await;
        let now = match clock.now_ms() {
            Ok(now) => now,
            Err(_) => {
                authority.fail_closed();
                return Err(Error::Clock);
            }
        };
        let grant = dispatch.grant();
        let event = match terminal {
            Some(event) if !collection_failed => event,
            _ => {
                if authority.interrupt(now, &grant).await.is_err() {
                    authority.fail_closed();
                }
                return Err(Error::Recovery);
            }
        };
        let handle = ticket.handle;
        let outcome = authority
            .accept_terminal(now, &dispatch, live, ticket, event)
            .await?;
        // Obtain time again: the terminal could have been accepted just
        // before expiry. The durable completion gate revalidates the
        // exact dispatch and accepted connector outcome.
        let now = match clock.now_ms() {
            Ok(now) => now,
            Err(_) => {
                authority.fail_closed();
                return Err(Error::Clock);
            }
        };
        let receipt = authority
            .complete(
                now,
                dispatch,
                evidence,
                remote_result::Completion {
                    outcome,
                    tokens: None,
                    zero_additional_cost: true,
                    effects_resolved: true,
                },
                live,
            )
            .await?;
        if let Some(registry) = registry {
            if let Err(error) = registry.release_completed(&grant, handle) {
                authority.fail_closed();
                return Err(error);
            }
        }
        stop.disarm();
        Ok(receipt)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Schedule {
    max_poll_ms: u64,
    warning_ms: u64,
}
impl Schedule {
    pub fn new(max_poll_ms: u64, warning_ms: u64) -> Result<Self, Error> {
        if !(100..=60_000).contains(&max_poll_ms) || warning_ms > 30 * 24 * 60 * 60 * 1000 {
            return Err(Error::Configuration);
        }
        Ok(Self {
            max_poll_ms,
            warning_ms,
        })
    }
}

/// The production host uses the registry owned by the service itself.
/// This future must be awaited through shutdown, not aborted.
pub async fn maintain_registered<B: OsStore>(
    service: Arc<Mutex<Service<B>>>,
    clock: &impl Clock,
    schedule: Schedule,
    shutdown: watch::Receiver<bool>,
) -> Result<(), Error> {
    let mut registry = service.lock().await.stop_registry();
    maintain(service, clock, &mut registry, schedule, shutdown).await
}

/// Run until shutdown or failure, without cancellation of a journal write.
/// The caller must await this future rather than abort the task. Closing
/// the watch sender also requests shutdown. No background task is spawned.
/// A failed clock/storage/stop closes the in-memory service and returns an
/// error; the supervisor must not start another service without recovery.
pub async fn maintain<B: OsStore>(
    service: Arc<Mutex<Service<B>>>,
    clock: &impl Clock,
    stopper: &mut impl Stopper,
    schedule: Schedule,
    mut shutdown: watch::Receiver<bool>,
) -> Result<(), Error> {
    loop {
        let delay = {
            let mut service = service.lock().await;
            // A shutdown may arrive while another operation holds the lock.
            // Observe it after acquiring the lock, before any maintenance.
            let stop = *shutdown.borrow() || shutdown.has_changed().is_err();
            let now = match clock.now_ms() {
                Ok(now) => now,
                Err(_) => {
                    service.fail_closed();
                    service.send_stops(stopper)?;
                    return Err(Error::Clock);
                }
            };
            if stop {
                let result = service.set_available(now, false, false).await;
                if result.is_err() {
                    service.fail_closed();
                }
                service.send_stops(stopper)?;
                return result.map(|_| ());
            }
            let report = service.tick(now, schedule.warning_ms).await;
            service.send_stops(stopper)?;
            let report = report?;
            report
                .next_deadline_ms
                .map_or(schedule.max_poll_ms, |deadline| {
                    deadline
                        .saturating_sub(now)
                        .max(100)
                        .min(schedule.max_poll_ms)
                })
        };
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_millis(delay)) => {},
            _ = shutdown.changed() => {},
        }
    }
}


// Dedicated, principal-local MCP arming and settlement. Neither object is
// serializable or reconstructible from an audit record. Abandonment requests
// stop and retains the durable hold. No generic remote receipt is created.
#[cfg(feature = "connector-mcp")]
pub struct McpArm {
    stop:StopOnDrop,
    ticket:supervised::Ticket,
    control:supervised::Control,
    operation:Hash,
    staged:bool,
    started:bool,
}
#[cfg(feature = "connector-mcp")]
impl McpArm {
    pub fn control(&self)->&supervised::Control{&self.control}
    #[cfg(feature="connector-mcp-oauth")]
    pub(crate) fn registration(&self)->Result<McpRegistration,Error>{
        let signal=self.stop.0.as_ref().ok_or(Error::Recovery)?.clone();
        Ok(McpRegistration{signal,operation:self.operation,observer:self.control.stop_observation()})
    }
    pub fn deadline_ms(&self)->u64{self.ticket.deadline_ms()}
    pub fn matches(&self,d:&Dispatch,op:&super::mcp_adapter::McpOperation,now:u64)->bool{
        self.ticket.grant==d.grant()&&self.operation==op.digest()
            &&op.matches_dispatch(d,now)&&now<self.deadline_ms()&&!self.control.stop_requested()
    }
    /// Linear local admission immediately before the exact physical call.
    /// The transport still owns I/O deadlines, egress and cancellation.
    fn begin_call(&mut self,now:u64,d:&Dispatch,op:&super::mcp_adapter::McpOperation,
        call:&mut ai_tool_broker::connectors::invocation::dispatcher::mcp::Call<'_>)->Result<(),Error>{
        if self.started||!self.staged||!self.matches(d,op,now)
            ||!op.matches_call(call,now)||call.deadline_ms>self.deadline_ms()
            ||!call.checkpoint()||self.control.stop_requested(){
            self.stop.request();return Err(Error::Recovery);
        }
        self.started=true;Ok(())
    }
    /// Run exactly one real SDK call under the original F10 and F18 fences.
    /// The caller still owes independent terminal evidence and both durable
    /// completions. No retry or release on a transport error.
    pub fn invoke(&mut self,now:u64,d:&Dispatch,op:&super::mcp_adapter::McpOperation,
        mut call:ai_tool_broker::connectors::invocation::dispatcher::mcp::Call<'_>,
        sdk:&mut impl ai_tool_broker::connectors::invocation::dispatcher::mcp::SdkSession)
        ->Result<ai_tool_broker::connectors::invocation::dispatcher::mcp::Reply,Error>{
        use ai_tool_broker::connectors::invocation::dispatcher::mcp::{Error as McpError,ReplyKind};
        let id=call.request_id;let incarnation=call.session.incarnation;
        let deadline=call.deadline_ms.min(self.deadline_ms());
        let cap=usize::try_from(d.access().limits.max_result_bytes).unwrap_or(usize::MAX)
            .min(call.max_output_bytes);
        let observer=self.control.stop_observation();
        let result=call.with_limits(deadline,cap,||!observer.stopped(),|mut exact|{
            self.begin_call(now,d,op,&mut exact).map_err(|_|McpError::Stale)?;
            if sdk.live().ok().as_ref()!=Some(exact.session){return Err(McpError::Stale);}
            sdk.call_once(exact)
        });
        match result{
            Ok(reply) if !observer.stopped()&&reply.request_id==id&&reply.incarnation==incarnation
                &&reply.effects_resolved&&matches!(&reply.kind,ReplyKind::Result{output,..} if output.len()<=cap)=>Ok(reply),
            _=>{self.stop.request();sdk.quarantine(id);Err(Error::Recovery)}
        }
    }
}
#[cfg(feature = "connector-mcp")]
pub struct McpSettlement {
    stop:StopOnDrop,
    grant:Grant,
    handle:Hash,
    operation:Hash,
    audit:ai_tool_broker::connectors::invocation::Output,
    deadline_ms:u64,
    observer:supervised::StopObservation,
}
#[cfg(feature = "connector-mcp")]
impl McpSettlement {
    pub fn audit(&self)->&ai_tool_broker::connectors::invocation::Output{&self.audit}
    /// A failed F01 terminal write must stop the retained F18 registration immediately.
    pub fn request_stop(&self){self.stop.request();}
    pub fn matches(&self,grant:&Grant,operation:Hash)->bool{
        &self.grant==grant&&self.operation==operation
    }
}
#[cfg(feature = "connector-mcp")]
impl<B:OsStore> Service<B>{
    /// Caller already committed F01 reservation and redeemed F18 grant.
    /// No physical I/O or credential read before registration succeeds.
    pub async fn arm_mcp(&mut self,now:u64,d:&Dispatch,live:&Live,
        op:&super::mcp_adapter::McpOperation)->Result<McpArm,Error>{
        self.verify().await?;
        self.require_idle_registry()?;
        self.admit(now,d.access())?;
        let deadline=self.vault.current_deadline(&d.access().credential,now).ok_or(JournalError::Vault)?;
        let (ticket,control,signal)=self.broker.arm_mcp(now,d,live,op,deadline)?;
        let stop=StopOnDrop(Some(signal.clone()));
        if let Err(e)=self.stop_registry.register(&d.grant(),ticket.handle,signal){
            let _=self.broker.interrupt(now,&d.grant());
            self.fail_closed();return Err(e);
        }
        Ok(McpArm{stop,ticket,control,operation:op.digest(),staged:false,started:false})
    }
    pub async fn stage_mcp(&mut self,now:u64,d:&Dispatch,live:&Live,
        op:&super::mcp_adapter::McpOperation,arm:&mut McpArm,
        custody:&mut impl super::mcp_adapter::Custody)->Result<(),Error>{
        self.verify().await?;
        self.check_registered_stop(now,&d.grant())?;
        if arm.staged||arm.started||!arm.matches(d,op,now){
            arm.stop.request();return Err(Error::Recovery);
        }
        let result=self.broker.stage_mcp(&mut self.vault,now,d,live,op,&arm.ticket,&arm.control,custody).await;
        self.signal_registered_stops();
        if result.is_err(){arm.stop.request();}
        result?;
        arm.staged=true;Ok(())
    }
    /// Persist F18 terminal metadata while retaining the vault-use intent,
    /// stop source and principal-wide hold. No result or receipt publication.
    pub async fn finish_mcp(&mut self,now:u64,d:Dispatch,live:&Live,
        op:&super::mcp_adapter::McpOperation,arm:McpArm,
        terminal:super::mcp_adapter::TerminalEvidence)->Result<McpSettlement,Error>{
        self.verify().await?;
        let grant=d.grant();
        self.check_registered_stop(now,&grant)?;
        if !arm.started||!arm.matches(&d,op,now)||!self.vault.current_for_completion(&d.access().credential,&grant,now){
            let _=self.broker.interrupt(now,&grant);
            return Err(Error::Recovery);
        }
        let McpArm{stop,ticket,control,operation,..}=arm;
        let handle=ticket.handle;let deadline_ms=ticket.deadline_ms();
        let observer=control.stop_observation();
        self.broker.finish_mcp(now,d,live,op,ticket,&terminal).await?;
        if observer.stopped(){self.fail_closed();return Err(Error::Recovery);}
        Ok(McpSettlement{stop,grant,handle,operation,audit:terminal.audit,deadline_ms,observer})
    }
    /// The authenticated F01 host must re-read the exact persisted terminal
    /// under the existing lease. The callback is a trusted database query,
    /// not model input or an acknowledgement bit received over IPC.
    pub async fn close_mcp_after_f01<F:std::future::Future<Output=Result<(),Error>>>(
        &mut self,clock:&impl Clock,mut settled:McpSettlement,
        verify_f01:impl FnOnce(ai_tool_broker::connectors::invocation::Output)->F)
        ->Result<(),Error>{
        self.verify().await?;
        let before=clock.now_ms()?;
        if before>=settled.deadline_ms||settled.observer.stopped(){
            return Err(Error::Recovery);
        }
        self.check_registered_stop(before,&settled.grant)?;
        verify_f01(settled.audit.clone()).await?;
        let after=clock.now_ms()?;
        if after<before||after>=settled.deadline_ms||settled.observer.stopped(){
            return Err(Error::Recovery);
        }
        self.check_registered_stop(after,&settled.grant)?;
        if let Err(e)=self.broker.close_dispatch(&mut self.vault,&settled.grant).await{
            self.fail_closed();return Err(e.into());
        }
        if settled.observer.stopped()||!clock.now_ms().is_ok_and(|n|n>=after&&n<settled.deadline_ms){
            self.fail_closed();return Err(Error::Recovery);
        }
        if let Err(e)=self.stop_registry.release_completed(&settled.grant,settled.handle){
            self.fail_closed();return Err(e);
        }
        settled.stop.disarm();
        Ok(())
    }
}


/// Exact registered grant and original stop source. No ability to launch,
/// reset the deadline or manufacture a new registration.
#[cfg(feature="connector-mcp-oauth")]
pub struct McpRegistration {
    signal:StopSignal,
    operation:Hash,
    observer:supervised::StopObservation,
}
#[cfg(feature="connector-mcp-oauth")]
impl McpRegistration {
    pub fn grant(&self)->Grant{self.signal.grant}
    pub fn operation(&self)->Hash{self.operation}
    pub fn observer(&self)->supervised::StopObservation{self.observer.clone()}
    pub fn request_stop(&self){self.signal.sender.send_replace(true);}
}
#[cfg(feature="connector-mcp-oauth")]
impl<B:OsStore> Service<B>{
    /// Fresh authority for an already staged exact MCP flight. Works while
    /// the linear dispatch is held by the SDK wrapper, not by the caller.
    pub async fn current_mcp(&mut self,now:u64,registration:&McpRegistration,
        op:&super::mcp_adapter::McpOperation,live:&Live)->Result<(),Error>{
        self.verify().await?;
        let grant=registration.grant();
        self.check_registered_stop(now,&grant)?;
        if registration.operation()!=op.digest()||registration.observer.stopped()
            ||!self.vault.current_for_completion(&live.access.credential,&grant,now){
            registration.request_stop();return Err(Error::Recovery);
        }
        let result=self.broker.current_mcp(now,&grant,registration.signal.handle,op,live);
        if result.is_err(){registration.request_stop();}
        self.signal_registered_stops();Ok(result?)
    }
}
