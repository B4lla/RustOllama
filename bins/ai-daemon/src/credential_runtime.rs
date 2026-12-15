//! Compose the authenticated F01 instance with the principal-local broker.
//! No default backend, implicit provisioning, grant issuance or readiness
//! claim. The production host must supply an independent anchor and real
//! OS credential backend. The canonical writer lease remains held by
//! the runtime and all live service/recovery guards.
use ai_domain::EvidenceId;
use ai_persistence::{Instance, StoreError};
use ai_provider_gateway::{
    credential_broker::{Hash, anchor, host, recovery, startup},
    credential_vault::{BackendError, OsStore},
};
use std::sync::Arc;
use tokio::sync::{Mutex, watch};

#[derive(Debug)]
pub enum Error {
    Storage(StoreError),
    Startup(startup::Error),
}

pub enum Startup<B> {
    Suspended(Runtime<B>),
    Recovery {
        instance: Arc<Instance>,
        session: recovery::Session<startup::LeasedStore<B>>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shutdown {
    Suspended,
    ReconciliationRequired,
}

pub struct Runtime<B> {
    service: Arc<Mutex<host::Service<startup::LeasedStore<B>>>>,
    instance: Arc<Instance>,
    installation: Hash,
}

impl<B: OsStore> Runtime<B> {
    /// Reopen existing journals, retaining the already-held F01 lease.
    /// Missing anchors must not trigger first-install provisioning.
    pub async fn reopen(
        instance: Instance,
        installation: Hash,
        witness: Arc<dyn anchor::Store>,
        clock: &impl host::Clock,
        backend: impl FnOnce() -> Result<B, BackendError>,
    ) -> Result<Startup<B>, Error> {
        let (instance, config) = instance
            .attach_credential_host(installation, witness)
            .await
            .map_err(Error::Storage)?;
        let started = config.reopen(clock, backend).await.map_err(Error::Startup)?;
        Ok(Self::classify(instance, installation, started))
    }

    /// Explicit first installation; no fallback from failed reopen.
    pub async fn provision(
        instance: Instance,
        installation: Hash,
        witness: Arc<dyn anchor::Store>,
        clock: &impl host::Clock,
        confirmed: bool,
        backend: impl FnOnce() -> Result<B, BackendError>,
    ) -> Result<Startup<B>, Error> {
        let (instance, config) = instance
            .attach_credential_host(installation, witness)
            .await
            .map_err(Error::Storage)?;
        let started = config.provision(clock, confirmed, backend).await.map_err(Error::Startup)?;
        Ok(Self::classify(instance, installation, started))
    }

    fn classify(instance: Arc<Instance>, installation: Hash, started: startup::Started<B>) -> Startup<B> {
        match started {
            startup::Started::Suspended(service) => Startup::Suspended(Self {
                service: service.shared(),
                instance,
                installation,
            }),
            startup::Started::Recovery(session) => Startup::Recovery { instance, session },
        }
    }

    /// Trusted supervisors use the same service/registry, never an alternate
    /// broker instance. Do not expose this handle to a remote caller.
    pub fn service(&self) -> Arc<Mutex<host::Service<startup::LeasedStore<B>>>> {
        self.service.clone()
    }

    pub fn installation(&self) -> Hash { self.installation }

    pub fn instance(&self) -> &Instance {
        &self.instance
    }

    /// Trusted local recovery only, under the canonical F01 lease.
    pub async fn plan_registered_recovery(&self, clock: &impl host::Clock)
        -> Result<host::RegisteredRecoveryPlan, host::Error> {
        let mut service = self.service.lock().await;
        let now = clock.now_ms()?;
        service.plan_registered_recovery(now).await
    }

    pub async fn reconcile_registered(&self, clock: &impl host::Clock,
        plan: host::RegisteredRecoveryPlan, evidence: EvidenceId, confirmed: bool,
        effects_resolved: bool, zero_additional_cost: bool) -> Result<(), host::Error> {
        let mut service = self.service.lock().await;
        if service.available() {
            return Err(host::Error::Recovery);
        }
        let now = clock.now_ms()?;
        service.reconcile_registered(now, plan, evidence, confirmed,
            effects_resolved, zero_additional_cost).await
    }

    /// The daemon shutdown coordinator owns the watch sender. Await this
    /// future to completion; never abort it during a durable write. A pending
    /// dispatch is NOT evidence of clean shutdown. Keep this runtime/lease
    /// until trusted supervisors have provided reconciliation evidence.
    pub async fn maintain_until_shutdown(
        &mut self,
        clock: &impl host::Clock,
        schedule: host::Schedule,
        shutdown: watch::Receiver<bool>,
    ) -> Result<Shutdown, host::Error> {
        host::maintain_registered(self.service.clone(), clock, schedule, shutdown).await?;
        let mut service = self.service.lock().await;
        Ok(if service.shutdown_ready().await? {
            Shutdown::Suspended
        } else {
            Shutdown::ReconciliationRequired
        })
    }
}

#[cfg(feature = "credential-linux")]
impl Runtime<ai_provider_gateway::credential_vault::linux_store::LinuxStore> {
    /// Explicit local operator startup only. The same F01 instance owns
    /// both journals throughout the lifetime of the concrete OS adapter.
    pub async fn linux(
        instance: Instance,
        installation: Hash,
        witness_collection: &str,
        vault_collection: &str,
        boundary_confirmed: bool,
        provision: bool,
        clock: &impl host::Clock,
    ) -> Result<Startup<ai_provider_gateway::credential_vault::linux_store::LinuxStore>, Error> {
        let (instance, config) = instance.attach_linux_credential_host(
            installation, witness_collection, vault_collection, boundary_confirmed,
        ).await.map_err(Error::Storage)?;
        let started = if provision {
            config.provision_linux(clock, boundary_confirmed, vault_collection, boundary_confirmed).await
        } else {
            config.reopen_linux(clock, vault_collection, boundary_confirmed).await
        }.map_err(Error::Startup)?;
        Ok(Self::classify(instance, installation, started))
    }
}


// Only this already-authenticated local Runtime can supply both the
// canonical Instance and its paired F18 Service to the product composition.
// A suspended/recovery startup is not an implicit authorization to run MCP.
#[cfg(feature="credential-mcp-oauth")]
impl<B:OsStore+Send> Runtime<B>{
    pub fn mount_oauth_mcp<H,A>(&self,uid:u32,scope:ai_tool_broker::Scope,
        run:ai_domain::RunId,host:H,accounts:Vec<crate::connector_dispatch_backend::RemoteAccount<A>>)
        ->std::result::Result<
            crate::connector_dispatch_backend::LocalService<'_,startup::LeasedStore<B>,H>,
            ai_tool_broker::connectors::invocation::dispatcher::JournalError>
    where H:crate::connector_dispatch_backend::LocalHost,
        A:ai_tool_broker::connectors::invocation::dispatcher::mcp::remote::Authority+'static
    {
        use ai_tool_broker::connectors::invocation::dispatcher::JournalError;
        use crate::connector_dispatch_backend::{LocalOAuthAuthority,mount};
        use ai_provider_gateway::credential_broker::host::Clock;
        // The caller must be a trusted host with the authenticated UID.
        // Never call this from an arbitrary IPC payload or async task.
        if tokio::runtime::Handle::try_current().is_ok(){return Err(JournalError);}
        let now=host::SystemClock.now_ms().map_err(|_|JournalError)?;
        let mut epoch=[0;32];
        getrandom::fill(&mut epoch).map_err(|_|JournalError)?;
        if epoch==[0;32]{return Err(JournalError);}
        let runtime=tokio::runtime::Builder::new_current_thread().enable_all()
            .build().map_err(|_|JournalError)?;
        runtime.block_on(async{
            if self.instance.local_owner_summary(uid).await.map_err(|_|JournalError)?.is_none()
                ||!self.instance.connector_dispatch_clear(uid,&scope).await.map_err(|_|JournalError)?{
                return Err(JournalError);
            }
            let service=self.service.lock().await;
            if !service.available()||service.dispatch_held(){return Err(JournalError);}
            Ok(())
        })?;
        let authority=LocalOAuthAuthority::new(self.instance(),uid,scope,self.service(),host)?;
        mount(authority,run,epoch,accounts,now)
    }
}


/// Explicit, principal-wide revocation of a reviewed OAuth account, not
/// a conversation visibility change. The existing F18 cleanup plan owns
/// physical deletion and needs separate confirmation after effects settle.
#[cfg(feature="credential-mcp-oauth")]
#[derive(Debug)]
pub enum McpRevocationError {
    Denied,
    Storage(StoreError),
    Authority(host::Error),
    /// F18 revocation succeeded, but F01 CAS could not be completed.
    /// Exposure must stay disabled; authenticate a new recovery review.
    F01Pending(StoreError),
    /// F18 deletion completed, but metadata retention needs an explicit
    /// fresh cleanup review. Never restore the deleted credential.
    MetadataPending{removed:usize,cause:StoreError},
    /// The deletion call completed, but its final inventory/clock check
    /// could not establish the postcondition. Keep metadata pinned.
    CleanupPostcheck{removed:usize},
}
#[cfg(feature="credential-mcp-oauth")]
pub struct McpRevocation {
    pub stopped_grants:Vec<ai_provider_gateway::credential_broker::Grant>,
}
/// Single-use local account-wide revocation review. Never serialize the
/// credential reference or accept a review reconstructed from IPC fields.
#[cfg(feature="credential-mcp-oauth")]
pub struct McpRevocationReview{
    uid:u32,
    scope:ai_persistence::PreferenceScope,
    key:ai_persistence::ConnectorAccountKey,
    credential:ai_provider_gateway::credential_broker::CredentialRef,
    saved:(ai_domain::OwnerId,ai_tool_broker::connector_oauth::broker_record::StoredSlot),
    revisions:(u64,u64),
    already_revoked:bool,
    reviewed_ms:u64,
    until:std::time::Instant,
}
#[cfg(feature="credential-mcp-oauth")]
impl McpRevocationReview{
    pub fn account_key(&self)->&ai_persistence::ConnectorAccountKey{&self.key}
    /// True means F18 was revoked at review time, not F01 or remote OAuth.
    pub fn already_revoked_locally(&self)->bool{self.already_revoked}
    pub fn reviewed_ms(&self)->u64{self.reviewed_ms}
}
#[cfg(feature="credential-mcp-oauth")]
fn revocation_review_fresh(reviewed:u64,now:u64,until:std::time::Instant)->bool{
    now.checked_sub(reviewed).is_some_and(|age|age<60_000)&&std::time::Instant::now()<until
}
#[cfg(feature="credential-mcp-oauth")]
impl<B:OsStore> Runtime<B>{
    /// Prepare a local account-wide revoke using only the selected F01
    /// identity. Expired slots and an F18-revoked/F01-live split are valid
    /// review targets. No mutation, secret retrieval or implicit approval.
    pub async fn plan_oauth_mcp_revocation(&self,uid:u32,scope:&ai_persistence::PreferenceScope,
        key:&ai_persistence::ConnectorAccountKey,clock:&impl host::Clock)
        ->std::result::Result<McpRevocationReview,McpRevocationError>{
        use ai_provider_gateway::credential_vault::Purpose;
        use McpRevocationError as E;
        let before=clock.now_ms().map_err(E::Authority)?;
        let saved=self.instance.brokered_connector_status_slot(uid,scope,key,before).await.map_err(E::Storage)?;
        let credential=self.resolve_mcp_slot_hint(key,&saved,before,clock).await?;
        let mut service=self.service.lock().await;
        let now=clock.now_ms().map_err(E::Authority)?;
        if now<before{return Err(E::Denied);}
        let inventory=service.account_inventory(now,&credential.account,0).await.map_err(E::Authority)?;
        if inventory.slots.iter().filter(|s|s.slot.locator==credential.id
            &&s.slot.generation==credential.generation&&s.slot.account==credential.account
            &&s.slot.purpose==Purpose::Connector&&s.slot.expires_ms==saved.1.expires_ms).count()!=1{
            return Err(E::Denied);
        }
        let at=clock.now_ms().map_err(E::Authority)?;
        if at<now||self.instance.brokered_connector_status_slot(uid,scope,key,at).await.map_err(E::Storage)?!=saved{
            return Err(E::Denied);
        }
        let reviewed_ms=clock.now_ms().map_err(E::Authority)?;
        if reviewed_ms<at{return Err(E::Denied);}
        let until=std::time::Instant::now().checked_add(std::time::Duration::from_secs(60)).ok_or(E::Denied)?;
        Ok(McpRevocationReview{uid,scope:scope.clone(),key:key.clone(),credential,saved,
            revisions:service.revisions(),already_revoked:inventory.revoked,reviewed_ms,until})
    }

    /// Consume the exact review after fresh authenticated confirmation.
    /// If either journal changed, require a new review. When F18 was
    /// already revoked, finish only the outstanding F01 publication.
    pub async fn confirm_oauth_mcp_revocation(&self,uid:u32,review:McpRevocationReview,
        clock:&impl host::Clock,confirmed:bool)->std::result::Result<McpRevocation,McpRevocationError>{
        if !confirmed||uid!=review.uid{return Err(McpRevocationError::Denied);}
        self.revoke_oauth_mcp_account_inner(uid,&review.scope,&review.key,&review.credential,clock,true,Some(&review)).await
    }

    /// Trusted operator path, using the canonical service lock. No tool
    /// permission or active exposure is required to revoke. The exact
    /// credential reference and epoch are rechecked before either write.
    /// A retry of the F01 half requires a NEW explicit confirmation; an
    /// already revoked F18 account never receives another grant here.
    pub async fn revoke_oauth_mcp_account(&self,uid:u32,installation_scope:&ai_persistence::PreferenceScope,
        key:&ai_persistence::ConnectorAccountKey,
        credential:&ai_provider_gateway::credential_broker::CredentialRef,
        clock:&impl host::Clock,confirmed:bool)->std::result::Result<McpRevocation,McpRevocationError>{
        self.revoke_oauth_mcp_account_inner(uid,installation_scope,key,credential,clock,confirmed,None).await
    }

    async fn revoke_oauth_mcp_account_inner(&self,uid:u32,installation_scope:&ai_persistence::PreferenceScope,
        key:&ai_persistence::ConnectorAccountKey,
        credential:&ai_provider_gateway::credential_broker::CredentialRef,
        clock:&impl host::Clock,confirmed:bool,review:Option<&McpRevocationReview>)
        ->std::result::Result<McpRevocation,McpRevocationError>{
        use ai_provider_gateway::{credential_broker::Service as PurposeService,credential_vault::Purpose};
        use crate::connector_dispatch_backend::credential_ref;
        use McpRevocationError as E;
        if !confirmed||credential.service!=PurposeService::Connector||credential.id==[0;32]
            ||credential.generation==0||credential.account.account.as_str()!=key.account{return Err(E::Denied);}
        let before=clock.now_ms().map_err(E::Authority)?;
        let (owner,reference)=self.instance.connector_revocation_reference(uid,installation_scope,key,before)
            .await.map_err(E::Storage)?;
        if owner!=credential.account.owner||reference!=credential_ref(credential){return Err(E::Denied);}
        let mut service=self.service.lock().await;
        let observed=clock.now_ms().map_err(E::Authority)?;
        if observed<before{return Err(E::Denied);}
        let inventory=service.account_inventory(observed,&credential.account,0).await.map_err(E::Authority)?;
        // An expired or revoked exact slot may still need removal; do not
        // substitute an unrelated generation. Cleanup remains separate.
        if inventory.slots.iter().filter(|status|status.slot.locator==credential.id
            &&status.slot.generation==credential.generation
            &&status.slot.account==credential.account&&status.slot.purpose==Purpose::Connector
            &&review.is_none_or(|r|status.slot.expires_ms==r.saved.1.expires_ms)).count()!=1{
            return Err(E::Denied);
        }
        let at=clock.now_ms().map_err(E::Authority)?;
        if at<observed{return Err(E::Denied);}
        let current=self.instance.connector_revocation_reference(uid,installation_scope,key,at)
            .await.map_err(E::Storage)?;
        if current!=(owner.clone(),reference.clone()){return Err(E::Denied);}
        if let Some(r)=review{
            if r.uid!=uid||&r.scope!=installation_scope||&r.key!=key||&r.credential!=credential
                ||r.revisions!=service.revisions()||r.already_revoked!=inventory.revoked
                ||!revocation_review_fresh(r.reviewed_ms,at,r.until)
                ||self.instance.brokered_connector_status_slot(uid,installation_scope,key,at).await.map_err(E::Storage)?!=r.saved{
                return Err(E::Denied);
            }
        }
        let write_at=clock.now_ms().map_err(E::Authority)?;
        if write_at<at||review.is_some_and(|r|!revocation_review_fresh(r.reviewed_ms,write_at,r.until)){
            return Err(E::Denied);
        }
        // This is the existing durable, anchored revocation and stop
        // registry. Never replace it with a flag in the marketplace.
        let stopped_grants=if inventory.revoked{Vec::new()}else{
            service.revoke_account(write_at,&credential.account).await.map_err(E::Authority)?
        };
        // If the process crashes here, F18 remains revoked. All mounted
        // permissions/credential selection fail closed. No rollback of F18.
        // Clock failure after this point is a partial publication, not
        // a rejected preflight. A new review can finish F01 only.
        let recorded=clock.now_ms().map_err(|_|E::F01Pending(StoreError::IntegerRange))?;
        if recorded<write_at{return Err(E::F01Pending(StoreError::IntegerRange));}
        self.instance.revoke_connector_account_exact(uid,installation_scope,key,&owner,&reference,recorded)
            .await.map_err(E::F01Pending)?;
        Ok(McpRevocation{stopped_grants})
    }
}


/// Linear second review after local revocation. No token material; the
/// existing F18 plan binds the vault and broker revisions. Not serializable.
#[cfg(feature="credential-mcp-oauth")]
pub struct McpCleanup {
    uid:u32,
    scope:ai_persistence::PreferenceScope,
    key:ai_persistence::ConnectorAccountKey,
    credential:ai_provider_gateway::credential_broker::CredentialRef,
    plan:host::AccountCleanup,
    reviewed_ms:u64,
    until:std::time::Instant,
}
#[cfg(feature="credential-mcp-oauth")]
impl McpCleanup {
    pub fn slots(&self)->&[ai_provider_gateway::credential_vault::Slot]{self.plan.slots()}
    /// Safe preview for the local marketplace: no locator or vault details.
    pub fn account_key(&self)->&ai_persistence::ConnectorAccountKey{&self.key}
    pub fn removal_count(&self)->usize{self.plan.slots().len()}
    pub fn reviewed_ms(&self)->u64{self.reviewed_ms}
}
#[cfg(feature="credential-mcp-oauth")]
impl<B:OsStore> Runtime<B>{
    /// Explicit second review of the original local OAuth slot. Reuses
    /// F18 account cleanup, but never expands an exact connector removal
    /// into other purposes or credential generations. Multiple slots
    /// require the existing principal-wide operator cleanup workflow.
    pub async fn plan_oauth_mcp_cleanup(&self,uid:u32,scope:&ai_persistence::PreferenceScope,
        key:&ai_persistence::ConnectorAccountKey,
        credential:&ai_provider_gateway::credential_broker::CredentialRef,
        clock:&impl host::Clock)->std::result::Result<McpCleanup,McpRevocationError>{
        use ai_provider_gateway::{credential_broker::Service as PurposeService,credential_vault::Purpose};
        use crate::connector_dispatch_backend::credential_ref;
        use McpRevocationError as E;
        if credential.service!=PurposeService::Connector||credential.id==[0;32]||credential.generation==0
            ||credential.account.account.as_str()!=key.account{
            return Err(E::Denied);
        }
        let before=clock.now_ms().map_err(E::Authority)?;
        let service=&mut *self.service.lock().await;
        let now=clock.now_ms().map_err(E::Authority)?;
        if now<before{return Err(E::Denied);}
        self.instance.connector_cleanup_ready(uid,scope,key,&credential.account.owner,
            &credential_ref(credential),now).await.map_err(E::Storage)?;
        let inventory=service.account_inventory(now,&credential.account,0).await.map_err(E::Authority)?;
        let exact=|slot:&ai_provider_gateway::credential_vault::Slot|slot.locator==credential.id
            &&slot.generation==credential.generation&&slot.account==credential.account
            &&slot.purpose==Purpose::Connector;
        if !inventory.revoked||!inventory.slots.iter().any(|status|exact(&status.slot)){
            return Err(E::Denied);
        }
        let plan=service.plan_account_cleanup(now,&credential.account).await.map_err(E::Authority)?;
        if plan.slots().iter().any(|slot|!exact(slot)){return Err(E::Denied);}
        let reviewed_ms=clock.now_ms().map_err(E::Authority)?;
        if reviewed_ms<now{return Err(E::Denied);}
        let until=std::time::Instant::now().checked_add(std::time::Duration::from_secs(60)).ok_or(E::Denied)?;
        Ok(McpCleanup{uid,scope:scope.clone(),key:key.clone(),credential:credential.clone(),
            plan,reviewed_ms,until})
    }

    /// The same authenticated UID must confirm the linear plan. Recheck
    /// F01's historical reference, pending effects and F18 CAS while
    /// holding the canonical service lock. No remote OAuth operation,
    /// automatic retry or rollback. The F18 vault records and verifies
    /// physical deletion; a partial/uncertain result stays revoked.
    pub async fn cleanup_oauth_mcp_account(&self,uid:u32,review:McpCleanup,
        clock:&impl host::Clock,confirmed:bool)->std::result::Result<usize,McpRevocationError>{
        use crate::connector_dispatch_backend::credential_ref;
        use McpRevocationError as E;
        if !confirmed||uid!=review.uid||std::time::Instant::now()>=review.until{return Err(E::Denied);}
        let service=&mut *self.service.lock().await;
        let now=clock.now_ms().map_err(E::Authority)?;
        if now<review.reviewed_ms||now-review.reviewed_ms>=60_000||std::time::Instant::now()>=review.until{
            return Err(E::Denied);
        }
        self.instance.connector_cleanup_ready(uid,&review.scope,&review.key,&review.credential.account.owner,
            &credential_ref(&review.credential),now).await.map_err(E::Storage)?;
        let at=clock.now_ms().map_err(E::Authority)?;
        if at<now||at-review.reviewed_ms>=60_000||std::time::Instant::now()>=review.until{
            return Err(E::Denied);
        }
        let removed=service.cleanup_account(at,review.plan,true).await.map_err(E::Authority)?;
        // Re-read the canonical anchored inventory, not merely the
        // removal count (a fresh retry may have zero slots to remove).
        let fresh=clock.now_ms().map_err(|_|E::CleanupPostcheck{removed})?;
        if fresh<at{return Err(E::CleanupPostcheck{removed});}
        let inventory=service.account_inventory(fresh,&review.credential.account,0).await
            .map_err(|_|E::CleanupPostcheck{removed})?;
        use ai_provider_gateway::credential_vault::{Purpose,lifecycle::Health};
        if !inventory.revoked||service.reconciliation_required()
            ||!inventory.slots.iter().any(|status|status.slot.locator==review.credential.id
                &&status.slot.generation==review.credential.generation
                &&status.slot.account==review.credential.account
                &&status.slot.purpose==Purpose::Connector&&status.health==Health::Deleted){
            return Err(E::CleanupPostcheck{removed});
        }
        let recorded=clock.now_ms().map_err(|_|E::CleanupPostcheck{removed})?;
        if recorded<fresh{return Err(E::CleanupPostcheck{removed});}
        self.instance.release_brokered_record_pin(uid,&review.scope,&review.key,
            &review.credential.account.owner,&credential_ref(&review.credential),recorded)
            .await.map_err(|cause|E::MetadataPending{removed,cause})?;
        Ok(removed)
    }
}


/// Non-secret handoff result for reviewed discovery and construction of the
/// existing RemoteAccount. F01 stores only digest-bound non-secret metadata;
/// explicit restoration still requires fresh verified issuer metadata.
#[cfg(feature="credential-mcp-oauth")]
pub struct McpLogin {
    pub installation_scope:ai_persistence::PreferenceScope,
    pub key:ai_persistence::ConnectorAccountKey,
    pub credential:ai_provider_gateway::credential_broker::CredentialRef,
    pub record:ai_tool_broker::connector_oauth::broker_record::Record,
}
/// In-process recovery review issued only by the original login handoff.
/// No bearer, serialized grant, or ability to create another vault slot.
/// Keep it local; after a crash without this receipt, use orphan cleanup.
#[cfg(feature="credential-mcp-oauth")]
pub struct McpPendingLogin {
    installation:[u8;32],
    uid:u32,
    scope:ai_persistence::PreferenceScope,
    session:ai_domain::SessionId,
    key:ai_persistence::ConnectorAccountKey,
    environment:ai_persistence::ConnectorEnvironment,
    credential:ai_provider_gateway::credential_broker::CredentialRef,
    record:ai_tool_broker::connector_oauth::broker_record::Record,
}
#[cfg(feature="credential-mcp-oauth")]
impl std::fmt::Debug for McpPendingLogin {
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{
        f.debug_struct("McpPendingLogin").field("key",&self.key)
            .field("expires_ms",&self.record.expires_ms()).finish_non_exhaustive()
    }
}
#[cfg(feature="credential-mcp-oauth")]
impl McpPendingLogin {
    pub fn credential(&self)->&ai_provider_gateway::credential_broker::CredentialRef{&self.credential}
    pub fn key(&self)->&ai_persistence::ConnectorAccountKey{&self.key}
}
#[cfg(feature="credential-mcp-oauth")]
#[derive(Debug)]
pub enum McpLoginError {
    Denied,
    OAuth(ai_tool_broker::connector_oauth::Error),
    Session(ai_tool_broker::connector_session::Error),
    Storage(StoreError),
    Authority(host::Error),
    /// OS credential creation succeeded, but F01 publication did not.
    /// Preserve the exact locator for a new operator recovery review;
    /// never replay login or mint a substitute account.
    PublicationPending {
        pending:Box<McpPendingLogin>,
        cause:Option<StoreError>,
    },
    /// A failed vault write may have created the slot. The exact locator
    /// is retained for existing F18 inventory/recovery, never auto-retry.
    CreationUncertain {
        pending:Box<McpPendingLogin>,
        cause:host::Error,
    },
}
/// A new login may follow verified deletion, never a live/uncertain slot
/// or principal-wide account revocation. Keep F18 generation monotonic.
#[cfg(feature="credential-mcp-oauth")]
fn next_oauth_generation(inventory:&host::AccountInventory)->Option<u64>{
    use ai_provider_gateway::credential_vault::{Purpose,lifecycle::Health};
    if inventory.revoked||!inventory.available||inventory.slots.iter().any(|status|
        status.slot.purpose!=Purpose::Connector||status.health!=Health::Deleted){
        return None;
    }
    inventory.slots.iter().map(|status|status.slot.generation).max().unwrap_or(0).checked_add(1)
}
#[cfg(feature="credential-mcp-oauth")]
impl<B:OsStore> Runtime<B>{
    /// Connect the existing connector_session::connect/Book login to the
    /// canonical F18 vault and F01 account binding. The trusted caller has
    /// independently verified the provider account identity (a token alone
    /// does not prove which account logged in) and reviewed this installation.
    /// Initial access-only profile, no refresh or automatic re-login.
    #[allow(clippy::too_many_arguments)]
    pub async fn adopt_oauth_mcp_login(&self,uid:u32,installation_scope:&ai_persistence::PreferenceScope,
        session:&ai_domain::SessionId,installation:&str,
        binding:&ai_tool_broker::connector_oauth::Binding,
        environment:ai_persistence::ConnectorEnvironment,
        manager:&mut ai_tool_broker::connectors::ConnectorManager,
        book:&mut ai_tool_broker::connector_oauth::custody::Book,
        clock:&impl host::Clock,account_identity_confirmed:bool,limits:ai_persistence::CasPhysicalLimits)
        ->std::result::Result<McpLogin,McpLoginError>{
        use ai_provider_gateway::{AccountKey,AccountId,ProviderId,
            credential_broker::{CredentialRef,Service as PurposeService,mcp_adapter::oauth},
            credential_vault::{Slot,Purpose}};
        use ai_tool_broker::connector_oauth::custody::State;
        use crate::connector_dispatch_backend::credential_ref;
        use McpLoginError as E;
        if !account_identity_confirmed||manager.scope()!=&binding.scope{return Err(E::Denied);}
        let before=clock.now_ms().map_err(E::Authority)?;
        self.instance.brokered_connector_login_ready(uid,installation_scope,session,&binding.scope,
            installation,&binding.account,binding.account_epoch,binding.manifest,before)
            .await.map_err(E::Storage)?;
        let account=AccountKey{owner:binding.scope.owner.clone(),
            provider:ProviderId::parse(&binding.connector).map_err(|_|E::Denied)?,
            account:AccountId::parse(&binding.account).map_err(|_|E::Denied)?};
        let service=&mut *self.service.lock().await;
        let now=clock.now_ms().map_err(E::Authority)?;
        if now<before||!service.available()||service.dispatch_held(){return Err(E::Denied);}
        let inventory=service.account_inventory(now,&account,0).await.map_err(E::Authority)?;
        // No overwrite of a live or uncertain slot. Deleted history is
        // retained; the next login uses a strictly higher generation.
        let generation=next_oauth_generation(&inventory).ok_or(E::Denied)?;
        let view=book.view(binding,now).map_err(E::OAuth)?;
        if view.state!=State::Connected||view.generation!=Some(0){return Err(E::Denied);}
        let expires_ms=view.expires_ms.filter(|n|*n>now).ok_or(E::Denied)?;
        let mut locator=[0;32];getrandom::fill(&mut locator).map_err(|_|E::Denied)?;
        if locator==[0;32]{return Err(E::Denied);}
        let slot=Slot{locator,generation,account:account.clone(),purpose:Purpose::Connector,expires_ms};
        let credential=CredentialRef{id:locator,generation,account,service:PurposeService::Connector};
        // No resident Book token after take; no raw bearer leaves the
        // typed F18 prepare_secret/Service::create path.
        let token=book.take_broker_login(manager,binding,now,true).map_err(E::OAuth)?;
        let (record,secret)=oauth::prepare_secret(token,&slot,now).map_err(E::Authority)?;
        let at=clock.now_ms().map_err(E::Authority)?;
        if at<now||at>=expires_ms{return Err(E::Denied);}
        self.instance.brokered_connector_login_ready(uid,installation_scope,session,&binding.scope,
            installation,&binding.account,binding.account_epoch,binding.manifest,at)
            .await.map_err(E::Storage)?;
        let pending=Box::new(McpPendingLogin{installation:self.installation,uid,scope:installation_scope.clone(),
            session:session.clone(),key:ai_persistence::ConnectorAccountKey{
                installation:installation.into(),account:binding.account.clone(),epoch:binding.account_epoch},
            environment,credential,record});
        if let Err(cause)=service.create(at,slot,secret,true).await{
            return Err(E::CreationUncertain{pending,cause});
        }
        let recorded=match clock.now_ms(){
            Ok(n) if n>=at&&n<expires_ms=>n,
            _=>return Err(E::PublicationPending{pending,cause:None}),
        };
        let key=match self.instance.record_brokered_connector_account(uid,installation_scope,session,&binding.scope,
            installation,&binding.account,binding.account_epoch,binding.manifest,environment,
            &credential_ref(&pending.credential),recorded,&pending.record,limits).await{
            Ok(key)=>key,
            Err(cause)=>return Err(E::PublicationPending{pending,cause:Some(cause)}),
        };
        Ok(McpLogin{installation_scope:pending.scope.clone(),key,
            credential:pending.credential.clone(),record:pending.record.clone()})
    }
}


#[cfg(feature="credential-mcp-oauth")]
impl<B:OsStore> Runtime<B>{
    /// Foreground entrypoint for the existing OAuth browser/PKCE exchange.
    /// F01 and F18 admission checked BEFORE opening the browser; no
    /// principal service mutex held while the user is authenticating.
    /// Host must retain exclusive reviewed account ownership and implement
    /// the provider-specific identity verification separately. The exchange
    /// itself does not prove that the expected provider account logged in.
    #[allow(clippy::too_many_arguments)]
    pub async fn connect_oauth_mcp_login<H,C,F>(
        &self,uid:u32,installation_scope:&ai_persistence::PreferenceScope,
        session:&ai_domain::SessionId,installation:&str,
        binding:&ai_tool_broker::connector_oauth::Binding,
        environment:ai_persistence::ConnectorEnvironment,
        manager:&mut ai_tool_broker::connectors::ConnectorManager,
        book:&mut ai_tool_broker::connector_oauth::custody::Book,
        entry:&ai_tool_broker::marketplace_catalog::Entry,
        metadata:ai_tool_broker::connector_oauth::Metadata,
        remote:&ai_tool_broker::web_policy::RemotePolicy,policy:&ai_tool_broker::Policy,
        deadline:u64,clock:&impl host::Clock,network:&mut H,
        confirmed:bool,cancel:F,limits:ai_persistence::CasPhysicalLimits,
        verify_account:impl FnOnce(&ai_tool_broker::connector_oauth::Binding,
            &ai_tool_broker::connector_oauth::custody::View)->bool,
    )->std::result::Result<McpLogin,McpLoginError>
    where H:ai_tool_broker::connector_session::Host,
        C:std::future::Future<Output=()>,F:FnMut()->C
    {
        let (login,_)=self.connect_oauth_mcp_login_with_discovery(uid,installation_scope,session,
            installation,binding,environment,manager,book,entry,metadata,remote,policy,
            deadline,clock,network,confirmed,cancel,limits,verify_account,None).await?;
        Ok(login)
    }

    /// The initial OAuth exchange may immediately perform reviewed discovery
    /// using its temporary Book BEFORE the token is handed to F18. This is
    /// not a way to retrieve a token from an existing or revoked vault slot.
    /// No tools are exposed; later publication and selection require review.
    #[allow(clippy::too_many_arguments)]
    pub async fn connect_oauth_mcp_login_with_discovery<H,C,F>(
        &self,uid:u32,installation_scope:&ai_persistence::PreferenceScope,
        session:&ai_domain::SessionId,installation:&str,
        binding:&ai_tool_broker::connector_oauth::Binding,
        environment:ai_persistence::ConnectorEnvironment,
        manager:&mut ai_tool_broker::connectors::ConnectorManager,
        book:&mut ai_tool_broker::connector_oauth::custody::Book,
        entry:&ai_tool_broker::marketplace_catalog::Entry,
        metadata:ai_tool_broker::connector_oauth::Metadata,
        remote:&ai_tool_broker::web_policy::RemotePolicy,policy:&ai_tool_broker::Policy,
        deadline:u64,clock:&impl host::Clock,network:&mut H,
        confirmed:bool,mut cancel:F,limits:ai_persistence::CasPhysicalLimits,
        verify_account:impl FnOnce(&ai_tool_broker::connector_oauth::Binding,
            &ai_tool_broker::connector_oauth::custody::View)->bool,
        discover:Option<McpLoginDiscovery>,
    )->std::result::Result<(McpLogin,Option<McpDiscovered>),McpLoginError>
    where H:ai_tool_broker::connector_session::Host,
        C:std::future::Future<Output=()>,F:FnMut()->C
    {
        use ai_provider_gateway::{AccountKey,AccountId,ProviderId};
        use ai_tool_broker::connector_session;
        use McpLoginError as E;
        if !confirmed||manager.scope()!=&binding.scope{return Err(E::Denied);}
        let now=clock.now_ms().map_err(E::Authority)?;
        if deadline<=now||deadline-now>300_000{return Err(E::Denied);}
        self.instance.brokered_connector_login_ready(uid,installation_scope,session,&binding.scope,
            installation,&binding.account,binding.account_epoch,binding.manifest,now)
            .await.map_err(E::Storage)?;
        let account=AccountKey{owner:binding.scope.owner.clone(),
            provider:ProviderId::parse(&binding.connector).map_err(|_|E::Denied)?,
            account:AccountId::parse(&binding.account).map_err(|_|E::Denied)?};
        {
            let service=&mut *self.service.lock().await;
            let at=clock.now_ms().map_err(E::Authority)?;
            if at<now||at>=deadline||!service.available()||service.dispatch_held(){return Err(E::Denied);}
            let inventory=service.account_inventory(at,&account,0).await.map_err(E::Authority)?;
            next_oauth_generation(&inventory).ok_or(E::Denied)?;
        }
        let resource=metadata.resource().to_owned();
        if let Some(request)=&discover{
            if request.binding.key.connector!=binding.connector
                ||request.binding.key.account!=binding.account
                ||request.binding.manifest_sha256!=binding.manifest
                ||request.binding.policy_revision!=binding.policy_revision
                ||request.binding.target_sha256==[0;32]
                ||crate::connector_dispatch_backend::environment(request.binding.environment)!=environment
                ||request.manifest.connector!=binding.connector
                ||request.manifest.manifest_sha256!=binding.manifest
                ||request.manifest.version!=entry.key.version
                ||request.manifest.transport!=ai_tool_broker::connectors::Transport::RemoteHttp
                ||entry.endpoint.as_deref()!=Some(resource.as_str()){
                return Err(E::Denied);
            }
        }
        let view=connector_session::connect(manager,book,entry,binding,metadata,remote,
            policy,deadline,network,true,&mut cancel).await.map_err(E::Session)?;
        // From here the exchange may have created a token. Never expose
        // tools on a failed adoption, or retry with the old epoch.
        let result=async{
            let at=clock.now_ms().map_err(E::Authority)?;
            if at<now||at>=deadline||!verify_account(binding,&view){return Err(E::Denied);}
            let discovered=if let Some(request)=discover{
                use ai_tool_broker::connectors::invocation::dispatcher::mcp::remote::Discovery;
                self.instance.brokered_connector_login_ready(uid,installation_scope,session,&binding.scope,
                    installation,&binding.account,binding.account_epoch,binding.manifest,at)
                    .await.map_err(E::Storage)?;
                let target=ai_tool_broker::mcp_discovery::Target{
                    scope:binding.scope.clone(),binding:request.binding,account_epoch:binding.account_epoch,
                    endpoint:resource,authorization:view.authorization.ok_or(E::Denied)?,manifest:request.manifest,
                };
                let until=deadline.min(view.expires_ms.ok_or(E::Denied)?);
                if at>=until{return Err(E::Denied);}
                let discovery=match request.profile{
                    McpDiscoveryProfile::Stateless=>Discovery::Stateless(
                        connector_session::discover(manager,book,binding,&target,remote,policy,
                            until,network,true,&mut cancel).await.map_err(E::Session)?),
                    McpDiscoveryProfile::Streamable2025(version)=>Discovery::Streamable2025(
                        connector_session::discover_legacy(manager,book,binding,&target,version,remote,policy,
                            until,network,true,&mut cancel).await.map_err(E::Session)?),
                };
                let fresh=clock.now_ms().map_err(E::Authority)?;
                if fresh<at||fresh>=until||fresh>=discovery.snapshot().expires_ms(){
                    return Err(E::Denied);
                }
                Some(McpDiscovered{target,discovery})
            }else{None};
            let login=self.adopt_oauth_mcp_login(uid,installation_scope,session,installation,binding,
                environment,manager,book,clock,true,limits).await?;
            Ok((login,discovered))
        }.await;
        if result.is_err(){
            let _=book.abandon_broker_login(manager,binding);
        }
        result
    }
}


#[cfg(feature="credential-mcp-oauth")]
impl<B:OsStore> Runtime<B>{
    /// Explicit local restoration after restart. Reads metadata only, not
    /// the OS secret; a real grant is required for every subsequent use.
    /// No implicit refresh, fallback, discovery or tool exposure.
    #[allow(clippy::too_many_arguments)]
    pub async fn restore_oauth_mcp_login(&self,uid:u32,scope:&ai_persistence::PreferenceScope,
        session:&ai_domain::SessionId,key:&ai_persistence::ConnectorAccountKey,
        binding:ai_tool_broker::connector_oauth::Binding,
        metadata:ai_tool_broker::connector_oauth::Metadata,
        environment:ai_persistence::ConnectorEnvironment,clock:&impl host::Clock,confirmed:bool)
        ->std::result::Result<McpLogin,McpLoginError>{
        use ai_provider_gateway::{AccountKey,AccountId,ProviderId,credential_vault::Purpose};
        use crate::connector_dispatch_backend::credential_ref;
        use McpLoginError as E;
        if !confirmed||binding.account!=key.account||binding.account_epoch!=key.epoch{return Err(E::Denied);}
        let account=AccountKey{owner:binding.scope.owner.clone(),
            provider:ProviderId::parse(&binding.connector).map_err(|_|E::Denied)?,
            account:AccountId::parse(&binding.account).map_err(|_|E::Denied)?};
        let before=clock.now_ms().map_err(E::Authority)?;
        let service=&mut *self.service.lock().await;
        let now=clock.now_ms().map_err(E::Authority)?;
        if now<before||!service.available()||service.dispatch_held(){return Err(E::Denied);}
        let credential=service.select_credential(now,&account,Purpose::Connector).await.map_err(E::Authority)?;
        let record=self.instance.restore_brokered_connector_record(uid,scope,session,key,binding,metadata,
            environment,&credential_ref(&credential),now).await.map_err(E::Storage)?;
        let fresh=clock.now_ms().map_err(E::Authority)?;
        if fresh<now||fresh>=record.expires_ms()||record.locator()!=credential.id
            ||record.generation()!=credential.generation{return Err(E::Denied);}
        if service.select_credential(fresh,&account,Purpose::Connector).await.map_err(E::Authority)?!=credential{
            return Err(E::Denied);
        }
        Ok(McpLogin{installation_scope:scope.clone(),key:key.clone(),credential,record})
    }
}


#[cfg(feature="credential-mcp-oauth")]
impl McpLogin{
    /// Consume the actual adopted/restored account when constructing the
    /// existing mount input. Discovery and tool-id mapping must already be
    /// independently reviewed and committed in F01. No additional vault,
    /// implicit exposure, or second account credential is constructed.
    pub fn into_reviewed_account(self,catalog:ai_persistence::CatalogKey,
        session:ai_tool_broker::connectors::invocation::dispatcher::mcp::Session,
        tools:std::collections::BTreeMap<ai_tool_broker::toolset::ToolKey,String>,
        expires_ms:u64,now:u64)->std::result::Result<
            crate::connector_dispatch_backend::ReviewedAccount,McpLoginError>{
        use ai_provider_gateway::credential_broker::mcp_adapter::route::Slot;
        use ai_tool_broker::connector_oauth::broker_record::Stage;
        let b=self.record.binding();let s=&session.binding;
        if catalog.account!=self.key||now>=expires_ms||expires_ms>self.record.expires_ms()
            ||s.key.connector!=b.connector||s.key.account!=b.account||s.manifest_sha256!=b.manifest
            ||s.policy_revision!=b.policy_revision||tools.len()>256
            ||tools.iter().any(|(k,id)|k.connector!=b.connector||k.account!=b.account||id!=&k.name){
            return Err(McpLoginError::Denied);
        }
        let stage=Stage::new(self.record,now).map_err(McpLoginError::OAuth)?;
        Ok(crate::connector_dispatch_backend::ReviewedAccount{
            installation_scope:self.installation_scope,session,catalog,credential:self.credential,
            stage,route:Slot::new(),tools,expires_ms,
        })
    }
}


#[cfg(feature="credential-mcp-oauth")]
impl<B:OsStore> Runtime<B>{
    /// Publish the exact reviewed discovery using the same login record,
    /// F18 selection and F01 lease. New catalog is always Off. The host
    /// must review each schema/output projection and choose exposure
    /// separately; no server or model can activate a tool here.
    #[allow(clippy::too_many_arguments)]
    pub async fn publish_oauth_mcp_discovery(&self,uid:u32,session:&ai_domain::SessionId,
        login:&McpLogin,environment:ai_persistence::ConnectorEnvironment,
        target:&ai_tool_broker::mcp_discovery::Target,
        discovery:&ai_tool_broker::connectors::invocation::dispatcher::mcp::remote::Discovery,
        specs:Vec<ai_tool_broker::connectors::invocation::dispatcher::mcp::ReviewedToolSpec>,
        expected_catalog:u64,clock:&impl host::Clock,confirmed:bool,limits:ai_persistence::CasPhysicalLimits)
        ->std::result::Result<(ai_persistence::CatalogKey,
            ai_tool_broker::connectors::invocation::dispatcher::mcp::ReviewedCatalog),McpLoginError>{
        use ai_provider_gateway::credential_vault::Purpose;
        use ai_tool_broker::connectors::invocation::dispatcher::mcp::Session;
        use McpLoginError as E;
        if !confirmed{return Err(E::Denied);}
        let now=clock.now_ms().map_err(E::Authority)?;
        let mut incarnation=[0;32];getrandom::fill(&mut incarnation).map_err(|_|E::Denied)?;
        if incarnation==[0;32]{return Err(E::Denied);}
        let catalog=discovery.review(Session{binding:target.binding.clone(),incarnation,
            protocol_revision:discovery.version().to_owned()},target,specs,now).map_err(|_|E::Denied)?;
        let service=&mut *self.service.lock().await;
        let at=clock.now_ms().map_err(E::Authority)?;
        if at<now||!service.available()||service.dispatch_held()
            ||service.select_credential(at,&login.credential.account,Purpose::Connector).await.map_err(E::Authority)?!=login.credential{
            return Err(E::Denied);
        }
        let key=self.instance.seal_brokered_mcp_catalog(uid,&login.installation_scope,session,&login.key,
            &login.record,environment,expected_catalog,target,discovery,&catalog,at,limits).await.map_err(E::Storage)?;
        Ok((key,catalog))
    }
}


/// Explicitly reviewed protocol for initial discovery; no automatic
/// fallback after initialize/tools/list errors.
#[cfg(feature="credential-mcp-oauth")]
pub enum McpDiscoveryProfile {
    Stateless,
    Streamable2025(ai_tool_broker::mcp_legacy::Version),
}
#[cfg(feature="credential-mcp-oauth")]
pub struct McpLoginDiscovery{
    pub binding:ai_tool_broker::connectors::Binding,
    pub manifest:ai_tool_broker::connectors::Manifest,
    pub profile:McpDiscoveryProfile,
}
/// Carries the existing opaque protocol session into later publication
/// and mount. No access token or wire session identifier exposed.
#[cfg(feature="credential-mcp-oauth")]
pub struct McpDiscovered{
    pub target:ai_tool_broker::mcp_discovery::Target,
    pub discovery:ai_tool_broker::connectors::invocation::dispatcher::mcp::remote::Discovery,
}


#[cfg(feature="credential-mcp-oauth")]
impl<B:OsStore> Runtime<B>{
    /// Change one tool's persisted exposure after explicit local review.
    /// No grant, network I/O or model invocation. A mounted dispatcher
    /// sees the new exposure revision as stale and must be remounted.
    #[allow(clippy::too_many_arguments)]
    pub async fn select_oauth_mcp_tool(&self,uid:u32,session:&ai_domain::SessionId,
        login:&McpLogin,environment:ai_persistence::ConnectorEnvironment,
        key:&ai_persistence::CatalogKey,
        target:&ai_tool_broker::mcp_discovery::Target,
        discovery:&ai_tool_broker::connectors::invocation::dispatcher::mcp::remote::Discovery,
        catalog:&ai_tool_broker::connectors::invocation::dispatcher::mcp::ReviewedCatalog,
        tool:&ai_tool_broker::toolset::ToolKey,expected:u64,mode:ai_persistence::ExposureMode,
        clock:&impl host::Clock,confirmed:bool)->std::result::Result<u64,McpLoginError>{
        use ai_provider_gateway::credential_vault::Purpose;
        use ai_persistence::{ExposureMode,PreferenceScope,PolicyDecision,ToolAction};
        use crate::connector_dispatch_backend::{credential_ref,environment as current_environment};
        use McpLoginError as E;
        let b=login.record.binding();
        if !confirmed||key.account!=login.key||catalog.session().binding!=target.binding
            ||catalog.session().protocol_revision!=discovery.version()
            ||target.scope!=b.scope||target.account_epoch!=b.account_epoch
            ||target.binding.key.connector!=b.connector||target.binding.key.account!=b.account
            ||target.binding.manifest_sha256!=b.manifest||target.binding.policy_revision!=b.policy_revision
            ||target.endpoint!=login.record.resource()||target.authorization!=login.record.authorization()
            ||current_environment(target.binding.environment)!=environment{
            return Err(E::Denied);
        }
        let descriptor=catalog.descriptors().iter().find(|d|&d.key==tool&&d.action==ai_tool_broker::Action::Read)
            .ok_or(E::Denied)?;
        let before=clock.now_ms().map_err(E::Authority)?;
        let service=&mut *self.service.lock().await;
        let now=clock.now_ms().map_err(E::Authority)?;
        if now<before||now>=login.record.expires_ms()||!service.available(){return Err(E::Denied);}
        // Restrict activation to idle broker; disabling can be persisted
        // while a call is active, making its F01 checkpoint deny.
        if mode!=ExposureMode::Off{
            if service.dispatch_held()||service.select_credential(now,&login.credential.account,Purpose::Connector)
                .await.map_err(E::Authority)?!=login.credential{return Err(E::Denied);}
        }
        self.instance.verify_brokered_connector_record(uid,&login.installation_scope,session,&login.key,
            &login.record,environment,&credential_ref(&login.credential),now).await.map_err(E::Storage)?;
        let saved=self.instance.read_connector_catalog(uid,&login.installation_scope,&login.key,now)
            .await.map_err(E::Storage)?.ok_or(E::Denied)?;
        if &saved.key!=key||saved.hash!=discovery.reviewed_digest(catalog)
            ||saved.expires_ms>discovery.snapshot().expires_ms()
            ||!saved.tools.iter().any(|t|t.id==tool.name&&t.schema_hash==descriptor.schema_sha256
                &&t.action==ToolAction::Read){
            return Err(E::Denied);
        }
        let scope=PreferenceScope::Session(session.clone());
        let current=self.instance.current_tool_exposure(uid,&scope,key,&tool.name,now)
            .await.map_err(E::Storage)?.ok_or(E::Denied)?;
        if current.version!=expected{return Err(E::Denied);}
        let at=clock.now_ms().map_err(E::Authority)?;
        if at<now||at>=saved.expires_ms||at>=login.record.expires_ms(){return Err(E::Denied);}
        let raw=catalog.input_schema(tool).ok_or(E::Denied)?;
        if discovery.snapshot().schema(target,&tool.name,descriptor.schema_sha256,at,true)
            .map_err(|_|E::Denied)?!=raw.as_bytes(){return Err(E::Denied);}
        if mode!=ExposureMode::Off{
            let effective=self.instance.evaluate_tool_policy(uid,session,ToolAction::Read,target.binding.target_sha256,at)
                .await.map_err(E::Storage)?;
            if effective.decision==PolicyDecision::Deny{return Err(E::Denied);}
        }
        // Existing F01 CAS and SQL triggers are authoritative for exposure;
        // every later invocation independently re-evaluates policy.
        let version=self.instance.set_tool_exposure(uid,&scope,key,&tool.name,expected,mode,at)
            .await.map_err(E::Storage)?;
        Ok(version)
    }
}


#[cfg(feature="credential-mcp-oauth")]
impl McpLogin{
    /// Compose the existing reviewed account and remote route directly.
    /// The mount derives all exposure choices from F01; callers no longer
    /// construct an independent map of tool IDs or pass a second Stage.
    pub fn into_remote_account<A>(self,key:ai_persistence::CatalogKey,
        catalog:ai_tool_broker::connectors::invocation::dispatcher::mcp::ReviewedCatalog,
        discovered:McpDiscovered,network_policy:ai_tool_broker::Policy,
        remote_policy:ai_tool_broker::web_policy::RemotePolicy,network_authority:A,now:u64)
        ->std::result::Result<crate::connector_dispatch_backend::RemoteAccount<A>,McpLoginError>{
        let expiry=self.record.expires_ms().min(discovered.discovery.snapshot().expires_ms());
        let b=self.record.binding();
        if discovered.target.binding!=catalog.session().binding
            ||discovered.target.scope!=b.scope||discovered.target.account_epoch!=b.account_epoch
            ||discovered.target.endpoint!=self.record.resource()
            ||discovered.target.authorization!=self.record.authorization()
            ||catalog.session().protocol_revision!=discovered.discovery.version(){
            return Err(McpLoginError::Denied);
        }
        let account=self.into_reviewed_account(key,catalog.session().clone(),
            std::collections::BTreeMap::new(),expiry,now)?;
        Ok(crate::connector_dispatch_backend::RemoteAccount{account,catalog,
            target:discovered.target,discovery:discovered.discovery,
            network_policy,remote_policy,network_authority})
    }
}


#[cfg(feature="credential-mcp-oauth")]
impl<B:OsStore> Runtime<B>{
    /// Explicit recovery of the original login publication only. Reuses
    /// the authenticated F01 context and original F18 slot; does not open
    /// a browser, retrieve a secret, issue a grant or redo an OS write.
    /// If creation was uncertain, the existing anchored F18 recovery must
    /// first establish a current, unambiguous slot.
    pub async fn recover_oauth_mcp_publication(&self,uid:u32,pending:&McpPendingLogin,
        clock:&impl host::Clock,confirmed:bool,limits:ai_persistence::CasPhysicalLimits)
        ->std::result::Result<McpLogin,McpLoginError>{
        use ai_provider_gateway::credential_vault::{Purpose,lifecycle::Health};
        use crate::connector_dispatch_backend::credential_ref;
        use McpLoginError as E;
        if !confirmed||uid!=pending.uid||pending.installation!=self.installation{return Err(E::Denied);}
        let b=pending.record.binding();
        let credential=&pending.credential;
        if b.scope.owner!=credential.account.owner||b.connector!=credential.account.provider.as_str()
            ||b.account!=credential.account.account.as_str()||b.account!=pending.key.account
            ||b.account_epoch!=pending.key.epoch||pending.record.locator()!=credential.id
            ||pending.record.generation()!=credential.generation{return Err(E::Denied);}
        let before=clock.now_ms().map_err(E::Authority)?;
        let service=&mut *self.service.lock().await;
        let now=clock.now_ms().map_err(E::Authority)?;
        if now<before||now>=pending.record.expires_ms()||!service.available()
            ||service.reconciliation_required(){return Err(E::Denied);}
        let inventory=service.account_inventory(now,&credential.account,0).await.map_err(E::Authority)?;
        if inventory.revoked||inventory.slots.iter().filter(|s|s.health!=Health::Deleted).count()!=1
            ||!inventory.slots.iter().any(|status|
            status.slot.locator==credential.id&&status.slot.generation==credential.generation
            &&status.slot.account==credential.account&&status.slot.purpose==Purpose::Connector
            &&status.slot.expires_ms==pending.record.expires_ms()
            &&matches!(status.health,Health::Active|Health::Expiring)){
            return Err(E::Denied);
        }
        let at=clock.now_ms().map_err(E::Authority)?;
        if at<now||at>=pending.record.expires_ms()
            ||service.select_credential(at,&credential.account,Purpose::Connector).await.map_err(E::Authority)?!=*credential{
            return Err(E::Denied);
        }
        let reference=credential_ref(credential);
        // Distinguish an already committed publication from an absent
        // one. Any incompatible existing row or alias is a hard denial.
        let key=self.instance.recover_brokered_connector_publication(uid,&pending.scope,&pending.session,
            &pending.key,&pending.record,pending.environment,&reference,at,limits)
            .await.map_err(E::Storage)?;
        let fresh=clock.now_ms().map_err(E::Authority)?;
        if fresh<at||fresh>=pending.record.expires_ms(){return Err(E::Denied);}
        self.instance.verify_brokered_connector_record(uid,&pending.scope,&pending.session,&key,
            &pending.record,pending.environment,&reference,fresh).await.map_err(E::Storage)?;
        Ok(McpLogin{installation_scope:pending.scope.clone(),key,credential:credential.clone(),
            record:pending.record.clone()})
    }
}


/// Local, linear orphan removal review. Created only after F01 confirms
/// no historical publication and F18 reports the exact existing slot.
/// This is not a principal-wide account revoke or a remote OAuth logout.
#[cfg(feature="credential-mcp-oauth")]
pub struct McpOrphanCleanup {
    installation:[u8;32],
    uid:u32,
    credential:ai_provider_gateway::credential_broker::CredentialRef,
    slot:ai_provider_gateway::credential_vault::Slot,
    revisions:(u64,u64),
    reviewed_ms:u64,
    until:std::time::Instant,
}
#[cfg(feature="credential-mcp-oauth")]
impl McpOrphanCleanup{
    pub fn slot(&self)->&ai_provider_gateway::credential_vault::Slot{&self.slot}
}
#[cfg(feature="credential-mcp-oauth")]
impl<B:OsStore> Runtime<B>{
    /// After restart, a missing pending-login receipt cannot be recreated
    /// from a bare token. Permit only removal of the exact unpublished slot
    /// using canonical F18 removal and an independent operator confirmation.
    pub async fn plan_oauth_mcp_orphan_cleanup(&self,uid:u32,
        credential:&ai_provider_gateway::credential_broker::CredentialRef,clock:&impl host::Clock)
        ->std::result::Result<McpOrphanCleanup,McpRevocationError>{
        use ai_provider_gateway::{credential_broker::Service as PurposeService,
            credential_vault::{Purpose,lifecycle::Health}};
        use crate::connector_dispatch_backend::credential_ref;
        use McpRevocationError as E;
        if credential.service!=PurposeService::Connector||credential.id==[0;32]||credential.generation==0{
            return Err(E::Denied);
        }
        let before=clock.now_ms().map_err(E::Authority)?;
        let service=&mut *self.service.lock().await;
        let now=clock.now_ms().map_err(E::Authority)?;
        if now<before||service.reconciliation_required(){return Err(E::Denied);}
        self.instance.brokered_connector_orphan_ready(uid,&credential.account.owner,
            &credential_ref(credential)).await.map_err(E::Storage)?;
        let inventory=service.account_inventory(now,&credential.account,0).await.map_err(E::Authority)?;
        let status=inventory.slots.iter().find(|status|status.slot.locator==credential.id
            &&status.slot.generation==credential.generation&&status.slot.account==credential.account
            &&status.slot.purpose==Purpose::Connector
            &&matches!(status.health,Health::Active|Health::Expiring|Health::Expired|Health::Revoked))
            .ok_or(E::Denied)?;
        let at=clock.now_ms().map_err(E::Authority)?;
        if at<now||service.reconciliation_required(){return Err(E::Denied);}
        let until=std::time::Instant::now().checked_add(std::time::Duration::from_secs(60)).ok_or(E::Denied)?;
        Ok(McpOrphanCleanup{installation:self.installation,uid,credential:credential.clone(),
            slot:status.slot.clone(),revisions:service.revisions(),reviewed_ms:at,until})
    }

    pub async fn cleanup_oauth_mcp_orphan(&self,uid:u32,review:McpOrphanCleanup,
        clock:&impl host::Clock,confirmed:bool)->std::result::Result<(),McpRevocationError>{
        use ai_provider_gateway::credential_vault::lifecycle::Health;
        use crate::connector_dispatch_backend::credential_ref;
        use McpRevocationError as E;
        if !confirmed||uid!=review.uid||self.installation!=review.installation
            ||std::time::Instant::now()>=review.until{return Err(E::Denied);}
        let service=&mut *self.service.lock().await;
        let now=clock.now_ms().map_err(E::Authority)?;
        if now<review.reviewed_ms||now-review.reviewed_ms>=60_000
            ||service.reconciliation_required()||service.revisions()!=review.revisions{
            return Err(E::Denied);
        }
        let inventory=service.account_inventory(now,&review.credential.account,0).await.map_err(E::Authority)?;
        if !inventory.slots.iter().any(|status|status.slot==review.slot
            &&matches!(status.health,Health::Active|Health::Expiring|Health::Expired|Health::Revoked)){
            return Err(E::Denied);
        }
        self.instance.brokered_connector_orphan_ready(uid,&review.credential.account.owner,
            &credential_ref(&review.credential)).await.map_err(E::Storage)?;
        let at=clock.now_ms().map_err(E::Authority)?;
        if at<now||at-review.reviewed_ms>=60_000||std::time::Instant::now()>=review.until
            ||service.reconciliation_required()||service.revisions()!=review.revisions{return Err(E::Denied);}
        // Exact locator revocation + durable physical deletion. No
        // principal-wide account revoke or mutation of another generation.
        service.remove(at,&review.slot,true).await.map_err(E::Authority)?;
        let fresh=clock.now_ms().map_err(|_|E::CleanupPostcheck{removed:1})?;
        if fresh<at{return Err(E::CleanupPostcheck{removed:1});}
        let inventory=service.account_inventory(fresh,&review.credential.account,0).await
            .map_err(|_|E::CleanupPostcheck{removed:1})?;
        if service.reconciliation_required()||!inventory.slots.iter().any(|s|
            s.slot==review.slot&&s.health==Health::Deleted){
            return Err(E::CleanupPostcheck{removed:1});
        }
        self.instance.brokered_connector_orphan_ready(uid,&review.credential.account.owner,
            &credential_ref(&review.credential)).await.map_err(|cause|E::MetadataPending{removed:1,cause})?;
        Ok(())
    }
}

/// Local F18 observation, not a provider login check or an executable grant.
/// No locator, secret, endpoint, or grant is exported in this projection.
#[cfg(feature="credential-mcp-oauth")]
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum McpCredentialState{Active,Expired,Revoked,Uncertain,Deleted}
#[cfg(feature="credential-mcp-oauth")]
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct McpCredentialObservation{
    pub state:McpCredentialState,
    pub observed_ms:u64,
    pub expires_ms:u64,
    pub broker_available:bool,
    pub reconciliation_required:bool,
}
#[cfg(feature="credential-mcp-oauth")]
impl<B:OsStore> Runtime<B>{
    // Only a lookup hint; all consumers must verify anchored inventory
    // and exact F01 identity again before a projection or mutation.
    async fn resolve_mcp_slot_hint(&self,key:&ai_persistence::ConnectorAccountKey,
        saved:&(ai_domain::OwnerId,ai_tool_broker::connector_oauth::broker_record::StoredSlot),
        floor:u64,clock:&impl host::Clock)
        ->std::result::Result<ai_provider_gateway::credential_broker::CredentialRef,McpRevocationError>{
        use ai_provider_gateway::{credential_broker::{CredentialRef,Service as PurposeService},
            credential_vault::Purpose};
        use McpRevocationError as E;
        let (owner,slot)=saved;
        let service=self.service.lock().await;
        let now=clock.now_ms().map_err(E::Authority)?;
        if now<floor{return Err(E::Denied);}
        let hints=service.inspect(now,0).map_err(E::Authority)?;
        let mut candidates=hints.iter().filter(|s|s.slot.locator==slot.locator
            &&s.slot.generation==slot.generation&&s.slot.expires_ms==slot.expires_ms
            &&s.slot.account.owner==*owner&&s.slot.account.account.as_str()==key.account
            &&s.slot.purpose==Purpose::Connector);
        let account=candidates.next().ok_or(E::Denied)?.slot.account.clone();
        if candidates.next().is_some(){return Err(E::Denied);}
        Ok(CredentialRef{id:slot.locator,generation:slot.generation,account,service:PurposeService::Connector})
    }

    /// Prepare physical cleanup using only the revoked F01 account key.
    /// The existing linear F18 plan owns confirmation, revisions and TTL.
    /// A lost review can be reconstructed after restart while the original
    /// metadata remains pinned; it cannot select a newer generation.
    pub async fn plan_oauth_mcp_account_cleanup(&self,uid:u32,scope:&ai_persistence::PreferenceScope,
        key:&ai_persistence::ConnectorAccountKey,clock:&impl host::Clock)
        ->std::result::Result<McpCleanup,McpRevocationError>{
        use McpRevocationError as E;
        let before=clock.now_ms().map_err(E::Authority)?;
        let saved=self.instance.brokered_connector_cleanup_slot(uid,scope,key,before).await.map_err(E::Storage)?;
        let credential=self.resolve_mcp_slot_hint(key,&saved,before,clock).await?;
        let plan=self.plan_oauth_mcp_cleanup(uid,scope,key,&credential,clock).await?;
        let at=clock.now_ms().map_err(E::Authority)?;
        if plan.reviewed_ms<before||at<plan.reviewed_ms||std::time::Instant::now()>=plan.until
            ||self.instance.brokered_connector_cleanup_slot(uid,scope,key,at).await.map_err(E::Storage)?!=saved{
            return Err(E::Denied);
        }
        Ok(plan)
    }

    /// Read local credential health using only the selected F01 account
    /// identity. No locator or provider ID is supplied by the UI. The
    /// in-memory F18 inventory is only a lookup hint: its exact account is
    /// re-read through the anchored inventory before projecting health.
    pub async fn inspect_oauth_mcp_account(&self,uid:u32,scope:&ai_persistence::PreferenceScope,
        key:&ai_persistence::ConnectorAccountKey,clock:&impl host::Clock)
        ->std::result::Result<McpCredentialObservation,McpRevocationError>{
        use McpRevocationError as E;
        let before=clock.now_ms().map_err(E::Authority)?;
        let saved=self.instance.brokered_connector_status_slot(uid,scope,key,before).await.map_err(E::Storage)?;
        let slot=&saved.1;
        let credential=self.resolve_mcp_slot_hint(key,&saved,before,clock).await?;
        // The existing inspection verifies the anchors and rechecks the
        // actual slot under the service lock. No nested lock is retained.
        let observation=self.inspect_oauth_mcp_credential(uid,scope,key,&credential,clock).await?;
        if observation.observed_ms<before||observation.expires_ms!=slot.expires_ms{
            return Err(E::Denied);
        }
        let at=clock.now_ms().map_err(E::Authority)?;
        if at<observation.observed_ms||self.instance.brokered_connector_status_slot(uid,scope,key,at).await.map_err(E::Storage)?!=saved{
            return Err(E::Denied);
        }
        // Never promote an earlier observation into a new readiness claim.
        Ok(observation)
    }

    /// Trusted local marketplace host only. Correlate an exact, previously
    /// reviewed F01 account with its F18 credential, under the canonical
    /// Instance lease and service lock. No discovery, token retrieval,
    /// authorization, automatic selection, or mutation.
    pub async fn inspect_oauth_mcp_credential(&self,uid:u32,scope:&ai_persistence::PreferenceScope,
        key:&ai_persistence::ConnectorAccountKey,
        credential:&ai_provider_gateway::credential_broker::CredentialRef,
        clock:&impl host::Clock)->std::result::Result<McpCredentialObservation,McpRevocationError>{
        use ai_provider_gateway::{credential_broker::Service as PurposeService,
            credential_vault::{Purpose,lifecycle::Health}};
        use crate::connector_dispatch_backend::credential_ref;
        use McpRevocationError as E;
        if credential.service!=PurposeService::Connector||credential.id==[0;32]
            ||credential.generation==0||credential.account.account.as_str()!=key.account{return Err(E::Denied);}
        let before=clock.now_ms().map_err(E::Authority)?;
        let reference=self.instance.connector_revocation_reference(uid,scope,key,before).await.map_err(E::Storage)?;
        if reference.0!=credential.account.owner||reference.1!=credential_ref(credential){return Err(E::Denied);}
        let service=&mut *self.service.lock().await;
        let now=clock.now_ms().map_err(E::Authority)?;
        if now<before{return Err(E::Denied);}
        let inventory=service.account_inventory(now,&credential.account,0).await.map_err(E::Authority)?;
        let mut exact=inventory.slots.iter().filter(|s|s.slot.locator==credential.id
            &&s.slot.generation==credential.generation&&s.slot.account==credential.account&&s.slot.purpose==Purpose::Connector);
        let status=exact.next().ok_or(E::Denied)?;
        if exact.next().is_some(){return Err(E::Denied);}
        let at=clock.now_ms().map_err(E::Authority)?;
        if at<now||self.instance.connector_revocation_reference(uid,scope,key,at).await.map_err(E::Storage)?!=reference{
            return Err(E::Denied);
        }
        let observed=clock.now_ms().map_err(E::Authority)?;
        if observed<at{return Err(E::Denied);}
        let expires_ms=status.slot.expires_ms;
        let state=match status.health{
            Health::Deleted=>McpCredentialState::Deleted,
            Health::Uncertain=>McpCredentialState::Uncertain,
            Health::Revoked=>McpCredentialState::Revoked,
            _ if inventory.revoked=>McpCredentialState::Revoked,
            Health::Expired=>McpCredentialState::Expired,
            Health::Active|Health::Expiring if observed>=expires_ms=>McpCredentialState::Expired,
            Health::Active|Health::Expiring=>McpCredentialState::Active,
        };
        Ok(McpCredentialObservation{state,observed_ms:observed,expires_ms,
            broker_available:inventory.available,reconciliation_required:service.reconciliation_required()})
    }
}

#[cfg(all(test,feature="credential-mcp-oauth"))]
mod mcp_revocation_review_tests{
    use super::revocation_review_fresh;
    #[test]
    fn review_requires_both_clock_fences(){
        let until=std::time::Instant::now()+std::time::Duration::from_secs(60);
        assert!(revocation_review_fresh(100,100,until));
        assert!(revocation_review_fresh(100,60_099,until));
        assert!(!revocation_review_fresh(100,60_100,until));
        assert!(!revocation_review_fresh(100,99,until));
        assert!(!revocation_review_fresh(100,100,std::time::Instant::now()));
    }
}
