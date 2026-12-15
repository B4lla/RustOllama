//! Principal service: serialized ownership of both durable journals.
//! An authenticated F01 exclusive lease and real OS/anchor backends must
//! already be held by the caller for the entire service lifetime. This
//! module does not obtain OS identity, mTLS or a cross-process lease.
//! Do not expose this service directly as IPC; callers must authenticate
//! users, peers and live observations before invoking it.
use super::{
    Access, CredentialRef, Dispatch, Error as BrokerError, Grant, Hash, Live, Node, Operation,
    Outcome, Review, connector_adapter, git_adapter,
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

/// Redacted, anchored inventory for a separate principal-wide account review.
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct ConnectorRetirementInventory {
    pub accounts: Vec<String>,
    pub pending: Vec<String>,
    pub revisions: (u64,u64),
}

/// A linear, borrowed F18 barrier for the exact F01 connector lifecycle.
/// No token material or implicit revocation. Holds the existing service lock.
pub struct ConnectorRetirementFence<'a, B> {
    service: &'a mut Service<B>,
    owner: ai_domain::OwnerId,
    provider: crate::ProviderId,
    accounts: Vec<String>,
    revisions: (u64,u64),
}
impl<B: OsStore> ConnectorRetirementFence<'_,B> {
    pub fn matches(&self, owner:&str, provider:&str, accounts:&[String])->bool {
        self.owner.as_str()==owner && self.provider.as_str()==provider
            && self.accounts.as_slice()==accounts
    }
    pub async fn recheck(&mut self, now:u64)->Result<(),Error>{
        self.service.verify_connector_retirement(now,&self.owner,&self.provider,&self.accounts).await?;
        if self.service.revisions()!=self.revisions { return Err(Error::Recovery); }
        Ok(())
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

    /// Merge all known F18 account identities with exact F01 account rows.
    /// No vault aliases, secrets, mutation or implicit review are returned.
    pub async fn connector_retirement_inventory(&mut self,now:u64,owner:&ai_domain::OwnerId,
        provider:&crate::ProviderId,f01:&[String])->Result<ConnectorRetirementInventory,Error>{
        self.verify().await?;
        if self.broker.owner()!=owner||self.available()||self.dispatch_held()
            ||self.vault.pending().is_some()||!self.emergency.is_empty()||!self.broker.stop_required().is_empty()
            ||!matches!(provider.as_str(),"vercel"|"neon"|"stripe")||f01.len()>4096{
            return Err(Error::Recovery);
        }
        let mut ids=std::collections::BTreeSet::new();
        for (principal,_,id) in self.broker.connector_account_indices(provider.as_str()){
            if principal!=owner.as_str(){return Err(Error::Recovery);}
            ids.insert(id);
        }
        for status in self.inspect(now,0)?{
            if status.slot.account.provider==*provider{
                if status.slot.account.owner!=*owner||status.health==Health::Uncertain{return Err(Error::Recovery);}
                ids.insert(status.slot.account.account.as_str().to_owned());
            }
        }
        ids.extend(f01.iter().cloned());
        if ids.len()>4096{return Err(Error::Configuration);}
        let mut pending=Vec::new();
        for id in &ids{
            let key=AccountKey{owner:owner.clone(),provider:provider.clone(),
                account:crate::AccountId::parse(id).map_err(|_|Error::Configuration)?};
            if !self.broker.account_revoked(&key){pending.push(id.clone());}
        }
        Ok(ConnectorRetirementInventory{accounts:ids.into_iter().collect(),pending,revisions:self.revisions()})
    }
    async fn verify_connector_retirement(&mut self, now:u64, owner:&ai_domain::OwnerId,
        provider:&crate::ProviderId, accounts:&[String])->Result<(),Error>{
        self.verify().await?;
        if self.broker.owner()!=owner || self.available() || self.dispatch_held()
            || self.vault.pending().is_some() || !self.emergency.is_empty()
            || !self.broker.stop_required().is_empty()
            || !matches!(provider.as_str(),"vercel"|"neon"|"stripe")
            || !self.broker.connector_accounts_retired(provider.as_str())
            || accounts.len()>4096 || accounts.windows(2).any(|w|w[0]>=w[1]) {
            return Err(Error::Recovery);
        }
        for id in accounts {
            let account=AccountKey{owner:owner.clone(),provider:provider.clone(),
                account:crate::AccountId::parse(id).map_err(|_|Error::Configuration)?};
            if !self.broker.account_revoked(&account){return Err(Error::Recovery);}
        }
        for status in self.inspect(now,0)? {
            if status.slot.account.provider==*provider
                && (!self.broker.account_revoked(&status.slot.account)
                    || status.health==Health::Uncertain){
                return Err(Error::Recovery);
            }
        }
        Ok(())
    }
    /// No automatic principal-wide revocation or reactivation. Account
    /// retirement is a separately reviewed effect; stop delivery is not proof.
    pub async fn connector_retirement_fence(&mut self,now:u64,owner:&ai_domain::OwnerId,
        provider:&crate::ProviderId,accounts:Vec<String>)->Result<ConnectorRetirementFence<'_,B>,Error>{
        self.verify_connector_retirement(now,owner,provider,&accounts).await?;
        let revisions=self.revisions();
        Ok(ConnectorRetirementFence{service:self,owner:owner.clone(),provider:provider.clone(),accounts,revisions})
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
        self.admit(now, &live.access)?;
        let dispatch = self.broker.redeem(now, grant, peer, live).await?;
        self.git_outcome = None;
        Ok(dispatch)
    }
    /// Synchronous laboratory adapter; does not support concurrent stops.
    #[expect(
        clippy::too_many_arguments,
        reason = "Keep authenticated inputs and operation evidence explicit at this boundary"
    )]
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
    #[expect(
        clippy::too_many_arguments,
        reason = "Keep authenticated inputs and operation evidence explicit at this boundary"
    )]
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
        self.broker.signal_stops();
        Ok(result?)
    }
    /// Explicit mutation path; no use of the synchronous Git adapter.
    #[expect(
        clippy::too_many_arguments,
        reason = "Keep authenticated inputs and operation evidence explicit at this boundary"
    )]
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
        self.broker.signal_stops();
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
        self.broker.signal_stops();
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
        self.broker.signal_stops();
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
        if !matches!(&d.access().operation, Operation::Native(_))
            && !self
                .vault
                .current_for_completion(&d.access().credential, &grant, now)
        {
            self.broker.interrupt(now, &grant)?;
            return Err(JournalError::Broker(BrokerError::Evidence).into());
        }
        let result = self.broker.accept_terminal(now, d, live, ticket, event)?;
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
        if (!matches!(&d.access().operation, Operation::Native(_))
            && !self
                .vault
                .current_for_completion(&d.access().credential, &grant, now))
            || (matches!(&d.access().operation, Operation::Git(_))
                && self.git_outcome != Some((grant, result.outcome)))
        {
            self.broker.interrupt(now, &grant)?;
            return Err(JournalError::Broker(BrokerError::Evidence).into());
        }
        let receipt = self
            .broker
            .complete_remote(now, d, evidence, result, live)
            .await?;
        self.broker.close_dispatch(&mut self.vault, &grant).await?;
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
        Ok(self
            .broker
            .rotate_vault(&mut self.vault, now, old, new, secret, mode, confirmed)
            .await?)
    }
    pub async fn remove(&mut self, now: u64, slot: &Slot, confirmed: bool) -> Result<(), Error> {
        self.verify().await?;
        Ok(self
            .broker
            .remove_vault(&mut self.vault, now, slot, confirmed)
            .await?)
    }
    pub async fn revoke_account(
        &mut self,
        now: u64,
        account: &AccountKey,
    ) -> Result<Vec<Grant>, Error> {
        self.check_account(account)?;
        self.verify().await?;
        let result = self.broker.revoke_account(now, account).await;
        self.broker.signal_stops();
        Ok(result?)
    }
    pub async fn revoke_node(&mut self, now: u64, node: Hash) -> Result<Vec<Grant>, Error> {
        self.verify().await?;
        let result = self.broker.revoke_node(now, node).await;
        self.broker.signal_stops();
        Ok(result?)
    }
    pub async fn revoke_job(&mut self, now: u64, job: &JobId) -> Result<Vec<Grant>, Error> {
        self.verify().await?;
        let result = self.broker.revoke_job(now, job).await;
        self.broker.signal_stops();
        Ok(result?)
    }
    pub async fn interrupt(&mut self, now: u64, grant: &Grant) -> Result<(), Error> {
        self.verify().await?;
        let result = self.broker.interrupt(now, grant);
        self.broker.signal_stops();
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
        self.broker
            .reconcile_live(
                now,
                grant,
                evidence,
                confirmed,
                effects_resolved,
                zero_additional_cost,
            )
            .await?;
        self.broker.signal_stops();
        self.broker.close_dispatch(&mut self.vault, grant).await?;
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
        let result = self.broker.set_available(now, available, confirmed).await;
        self.broker.signal_stops();
        Ok(result?)
    }

    /// Foreground owner shutdown: close admission even if the local clock
    /// or durable fence fails, and always attempt supervisor stop delivery.
    /// A failed fence remains an error; no synthetic terminal evidence.
    pub async fn suspend_registered(&mut self, clock: &impl Clock) -> Result<(), Error> {
        let fenced = match clock.now_ms() {
            Ok(now) => self.set_available(now, false, false).await.map(|_| ()),
            Err(error) => Err(error),
        };
        if fenced.is_err() {
            self.fail_closed();
        }
        let delivered = self.deliver_registered_stops();
        fenced.and(delivered)
    }

    async fn tick(&mut self, now: u64, warning_ms: u64) -> Result<maintenance::Report, Error> {
        self.verify().await?;
        match self
            .broker
            .maintenance_tick(&mut self.vault, now, warning_ms)
            .await
        {
            Ok(report) => Ok(report),
            Err(error) => {
                self.fail_closed();
                Err(error.into())
            }
        }
    }
    /// One complete maintenance cycle for a foreground product owner.
    /// Always attempt delivery of queued stops, even on a failed clock or
    /// journal check. The caller must not cancel this future mid-write.
    pub async fn maintain_once(
        &mut self,
        clock: &impl Clock,
        warning_ms: u64,
    ) -> Result<(), Error> {
        let result = match clock.now_ms() {
            Ok(now) => self.tick(now, warning_ms).await.map(|_| ()),
            Err(error) => {
                self.fail_closed();
                Err(error)
            }
        };
        let delivery = self.deliver_registered_stops();
        result.and(delivery)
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
    /// Deliver pending stop requests through this service's actual supervisor
    /// registry. Delivery is not terminal evidence; durable holds remain.
    pub fn deliver_registered_stops(&mut self) -> Result<(), Error> {
        let mut registry = self.stop_registry();
        self.send_stops(&mut registry)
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

/// One independent cancellation signal per principal-wide dispatch.
/// The scheduler may clone this registry without borrowing the running
/// supervisor. Uncertain effects retain their registration until recovery.
#[derive(Clone, Default)]
pub struct StopRegistry {
    active: Arc<std::sync::Mutex<Option<StopSignal>>>,
}
impl StopRegistry {
    /// Process-local identity of the actual broker-owned supervisor registry.
    /// A clone matches; an independently created registry never matches.
    /// This is not a persisted installation or principal identity.
    pub fn same_instance(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.active, &other.active)
    }

    fn empty(&self) -> Result<bool, Error> {
        Ok(self.active.lock().map_err(|_| Error::StopFailed)?.is_none())
    }

    pub fn register(&self, grant: &Grant, handle: Hash, signal: StopSignal) -> Result<(), Error> {
        let mut active = self.active.lock().map_err(|_| Error::StopFailed)?;
        if active.is_some() || !signal.matches(grant, handle) {
            return Err(Error::StopFailed);
        }
        *active = Some(signal);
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
        if service.dispatch_held() {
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
    #[expect(
        clippy::too_many_arguments,
        reason = "Keep authenticated inputs and operation evidence explicit at this boundary"
    )]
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
    #[expect(
        clippy::too_many_arguments,
        reason = "Keep authenticated inputs and operation evidence explicit at this boundary"
    )]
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

    #[expect(
        clippy::too_many_arguments,
        reason = "Keep authenticated inputs and operation evidence explicit at this boundary"
    )]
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
        let (dispatch, ticket) = {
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
            if let Some(registry) = &registry {
                let registered = supervisor
                    .stop_signal()
                    .ok_or(Error::StopFailed)
                    .and_then(|signal| registry.register(&grant, ticket.handle, signal));
                if let Err(error) = registered {
                    let _ = authority.interrupt(now, &grant).await;
                    authority.fail_closed();
                    return Err(error);
                }
            }
            (dispatch, ticket)
        };
        Ok(Self {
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
            if let Err(error) = registry.release(&grant, handle) {
                authority.fail_closed();
                return Err(error);
            }
        }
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

#[cfg(test)]
mod registry_identity_tests {
    use super::StopRegistry;
    #[test]
    fn registry_identity_requires_the_same_live_service() {
        let registry = StopRegistry::default();
        assert!(registry.same_instance(&registry.clone()));
        assert!(!registry.same_instance(&StopRegistry::default()));
    }
}
