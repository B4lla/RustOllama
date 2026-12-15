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
pub use registered::{RegisteredCollector, RegisteredGitRecovery, RegisteredRun};

#[cfg(any(target_os = "linux", all(windows, feature = "windows-process-tree")))]
pub mod contained_git;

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

/// Exact revision-bound plan for a custodied Git dispatch whose launch
/// did not yield a registered physical handle. Local management only.
#[cfg(target_os = "linux")]
#[derive(Clone,PartialEq,Eq)]
pub struct UnregisteredGitRecoveryPlan {
    grant: Grant,
    revisions: (u64,u64),
    effect: super::recovery::Effect,
}
#[cfg(target_os = "linux")]
impl UnregisteredGitRecoveryPlan {
    pub fn grant(&self)->Grant { self.grant }
    pub fn revisions(&self)->(u64,u64) { self.revisions }
    pub fn effect(&self)->&super::recovery::Effect { &self.effect }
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
    #[cfg(target_os = "linux")]
    git_custody: contained_git::staging::cleanup::restart::CustodySlot,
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
            #[cfg(target_os = "linux")]
            git_custody: contained_git::staging::cleanup::restart::CustodySlot::new(),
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

    /// The one custody slot owned by the authority. The outer daemon
    /// keeps a clone across service restarts; it cannot substitute a
    /// different slot on launch.
    #[cfg(target_os = "linux")]
    pub fn git_custody(&self) -> contained_git::staging::cleanup::restart::CustodySlot {
        self.git_custody.clone()
    }

    /// Reattach the exact slot after successful anchored startup recovery.
    /// No replacement while a physical execution or journal is pending.
    #[cfg(target_os = "linux")]
    pub(crate) fn restore_git_custody(
        &mut self, slot: &contained_git::staging::cleanup::restart::CustodySlot,
    ) -> Result<(), Error> {
        if self.available() || self.reconciliation_required() || slot.occupied() {
            return Err(Error::Recovery);
        }
        self.git_custody = slot.clone();
        Ok(())
    }

    fn custody_occupied(&self) -> bool {
        #[cfg(target_os = "linux")]
        { self.git_custody.occupied() }
        #[cfg(not(target_os = "linux"))]
        { false }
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
            || self.custody_occupied()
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
        if self.stop_registry.empty()? && !self.custody_occupied() {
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
        self.redeem_checked(now, grant, peer, live).await
    }

    // Only the registered physical HTTPS route may redeem with a retained
    // but as-yet unclaimed inventory, and only for its exact grant/Access.
    #[cfg(target_os = "linux")]
    async fn redeem_custodied_git(
        &mut self, now: u64, grant: Grant, peer: Node, live: &Live,
        slot: &contained_git::staging::cleanup::restart::CustodySlot,
    ) -> Result<Dispatch, Error> {
        self.verify().await?;
        if !self.stop_registry.empty()? || !self.git_custody.same_slot(slot) {
            return Err(Error::Recovery);
        }
        self.admit(now,&live.access)?;
        let inventory=slot.require_unclaimed(&grant,&live.access)?;
        let dispatch=self.broker.redeem_with_inventory(now,grant,peer,live,Some(inventory)).await?;
        self.git_outcome=None;
        Ok(dispatch)
    }

    /// Discard a reservation only when BOTH anchored journals and the
    /// physical registry confirm idle and the service is suspended.
    /// No generic slot access can discard a redeemed inventory.
    #[cfg(target_os="linux")]
    pub async fn discard_unstarted_git(&mut self,grant:&Grant,confirmed:bool)->Result<(),Error>{
        self.verify().await?;
        if !confirmed || self.available() || self.dispatch_held()
            || self.vault.pending().is_some() || !self.stop_registry.empty()?
        {return Err(Error::Recovery);}
        self.git_custody.discard_unclaimed(grant)
    }

    /// Startup may have failed before the redemption CAS. With no hold
    /// on either authenticated journal, clear ONLY a never-claimed
    /// reservation and reattach the same slot while suspended.
    #[cfg(target_os="linux")]
    pub(crate) async fn restore_unstarted_git_custody(
        &mut self,slot:&contained_git::staging::cleanup::restart::CustodySlot,
        grant:&Grant,confirmed:bool,
    )->Result<(),Error>{
        self.verify().await?;
        if !confirmed || self.available() || self.reconciliation_required() {
            return Err(Error::Recovery);
        }
        slot.discard_unclaimed(grant)?;
        self.restore_git_custody(slot)
    }

    /// Retire a sealed residual only after authenticated reopen with
    /// both journals idle and no live stop registry. Never replays Git.
    #[cfg(target_os="linux")]
    pub(crate) async fn restore_closed_git_custody(
        &mut self,slot:&contained_git::staging::cleanup::restart::CustodySlot,
        grant:&Grant,confirmed:bool,
    )->Result<(),Error>{
        self.verify().await?;
        if !confirmed || self.available() || self.reconciliation_required() {
            return Err(Error::Recovery);
        }
        slot.release_sealed(grant)?;
        self.restore_git_custody(slot)
    }

    async fn redeem_checked(
        &mut self, now:u64, grant:Grant, peer:Node, live:&Live,
    ) -> Result<Dispatch,Error> {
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

    /// Vault-backed Git clone/fetch with a scoped local delivery
    /// supervisor. No generic secret-returning host API.
    pub async fn launch_vault_git(
        &mut self,
        now: u64,
        d: &Dispatch,
        live: &Live,
        repo: &git_adapter::Repository,
        request: &git_adapter::Request,
        host: &git_adapter::HostObservation,
        supervisor: &mut impl supervised::VaultGitSupervisor,
    ) -> Result<supervised::Ticket, Error> {
        self.verify().await?;
        self.admit(now, d.access())?;
        let deadline = self.vault.current_deadline(&d.access().credential, now)
            .ok_or(JournalError::Vault)?;
        let result = self.broker.launch_vault_git(&mut self.vault, now, d, live,
            repo, request, host, deadline, supervisor).await;
        self.signal_registered_stops();
        Ok(result?)
    }

    /// Vault-backed push. The broker still checks the exact lease,
    /// confirmation, credential generation and remote terminal separately.
    pub async fn launch_vault_push(
        &mut self,
        now: u64,
        d: &Dispatch,
        live: &Live,
        repo: &git_adapter::Repository,
        plan: &git_adapter::PushPlan,
        host: &git_adapter::PushObservation,
        supervisor: &mut impl supervised::VaultPushSupervisor,
    ) -> Result<supervised::Ticket, Error> {
        self.verify().await?;
        self.admit(now, d.access())?;
        let deadline = self.vault.current_deadline(&d.access().credential, now)
            .ok_or(JournalError::Vault)?;
        let result = self.broker.launch_vault_push(&mut self.vault, now, d, live,
            repo, plan, host, deadline, supervisor).await;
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
        self.reconcile_checked(now,grant,evidence,confirmed,effects_resolved,
            zero_additional_cost,false).await
    }

    async fn reconcile_checked(
        &mut self, now:u64, grant:&Grant, evidence:EvidenceId,
        confirmed:bool, effects_resolved:bool, zero_additional_cost:bool,
        physical_git_recovered:bool,
    )->Result<(),Error>{
        self.verify().await?;
        if self.custody_occupied() && !physical_git_recovered {
            return Err(Error::Recovery);
        }
        #[cfg(target_os="linux")]
        let git_effect=if physical_git_recovered {
            let effect=self.broker.live_custodied_git_effect(grant)?;
            if let Some(effect)=&effect{
                self.git_custody.require_sealed(grant,effect)?;
                if effect.vault_use && (!self.vault.matches_interrupted_git_use(grant,effect)
                    || !self.vault.recovery_evidence_available(&evidence)){
                    return Err(Error::Recovery);
                }
            }
            effect
        }else{None};
        let result = self.broker
            .reconcile_live_checked(
                now,
                grant,
                evidence.clone(),
                confirmed,
                effects_resolved,
                zero_additional_cost,
                physical_git_recovered,
            )
            .await;
        self.signal_registered_stops();
        result?;
        #[cfg(target_os="linux")]
        let closed=match git_effect.as_ref().filter(|effect|effect.vault_use){
            Some(effect)=>self.broker.close_reconciled_git(&mut self.vault,now,grant,effect,evidence).await,
            None=>self.broker.close_dispatch(&mut self.vault,grant).await,
        };
        #[cfg(not(target_os="linux"))]
        let closed=self.broker.close_dispatch(&mut self.vault,grant).await;
        if let Err(error) = closed {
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

    /// Review the exact interrupted dispatch if no physical handle was
    /// registered. Suspend first (this moves any Dispatched grant to
    /// Unknown). A live registry entry must use registered recovery.
    #[cfg(target_os = "linux")]
    pub async fn plan_unregistered_git_recovery(
        &mut self,grant:&Grant,
    )->Result<UnregisteredGitRecoveryPlan,Error>{
        self.verify().await?;
        if self.available() || !self.stop_registry.empty()?{
            return Err(Error::Recovery);
        }
        let effect=self.broker.unregistered_git_effect(grant)?;
        if effect.vault_use {
            // A matching live Use or the exact idle slot is recoverable.
            // A foreign intent or missing slot still fails closed.
            if !self.vault.matches_interrupted_git_use(grant,&effect){
                return Err(Error::Recovery);
            }
        } else if self.vault.pending().is_some(){
            return Err(Error::Recovery);
        }
        self.git_custody.review_unregistered(grant,&effect)?;
        Ok(UnregisteredGitRecoveryPlan{grant:*grant,revisions:self.revisions(),effect})
    }

    /// Physical cleanup without a registered process handle. The
    /// authenticated host keeps the service mutex throughout this
    /// bounded recovery; Boundary must not re-enter this service.
    /// No new execution, network call or vault secret read. Retire the
    /// exact interrupted locator if the token Use dependency was set.
    #[cfg(target_os = "linux")]
    pub async fn reconcile_unregistered_git(
        &mut self,now:u64,plan:UnregisteredGitRecoveryPlan,evidence:EvidenceId,
        confirmed:bool,
        boundary:&mut impl contained_git::staging::cleanup::restart::Boundary,
    )->Result<(),Error>{
        if !confirmed{return Err(Error::Configuration);}
        let current=self.plan_unregistered_git_recovery(&plan.grant).await?;
        if current!=plan{return Err(JournalError::Stale.into());}
        if !self.broker.recovery_evidence_available(&evidence){
            return Err(Error::Recovery);
        }
        self.git_custody.clear_unregistered(&plan.grant,&plan.effect,boundary).await?;
        // The common registered/unregistered close verifies the seal,
        // writes the authority tombstone and quarantines the vault.
        self.reconcile_checked(now,&plan.grant,evidence,confirmed,true,false,true).await?;
        if let Err(error)=self.git_custody.release_unregistered(&plan.grant,&plan.effect){
            self.fail_closed();
            return Err(error);
        }
        Ok(())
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
        self.reconcile_registered_checked(now,plan,evidence,confirmed,effects_resolved,
            zero_additional_cost,false).await
    }

    async fn reconcile_registered_checked(
        &mut self,now:u64,plan:RegisteredRecoveryPlan,evidence:EvidenceId,
        confirmed:bool,effects_resolved:bool,zero_additional_cost:bool,
        physical_git_recovered:bool,
    )->Result<(),Error>{
        let current = self.plan_registered_recovery(now).await?;
        if current != plan {
            return Err(JournalError::Stale.into());
        }
        self.reconcile_checked(
            now,
            &plan.grant,
            evidence,
            confirmed,
            effects_resolved,
            zero_additional_cost,
            physical_git_recovered,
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
