//! Concrete Linux credential startup for the product provider hosts.
//! Uses the existing F01 exclusive lease, authenticated local session bus,
//! independent application-backup witness and native Secret Service store.
//! Trusted local composition only; never expose parameters as IPC authority.
use ai_persistence::{Instance, ProviderAccountKey, ProviderAccountPage, StoreError};
use ai_provider_gateway::credential_broker::{
    Hash,
    host::{self, Clock, SystemClock},
    recovery,
    startup::{self, LeasedStore, Started},
};
use ai_provider_gateway::credential_vault::linux_store::LinuxStore;
use std::{path::Path, sync::Arc};

pub type Broker = host::Service<LeasedStore<LinuxStore>>;

#[cfg(feature="claude-native-linux-lab")]
pub mod claude;

#[derive(Debug)]
pub enum Error {
    Store(StoreError),
    Startup(startup::Error),
    Recovery(recovery::Error),
    Host(host::Error),
    Directory,
    Denied,
}
/// Keep the exact originating instance and broker together across startup
/// and recovery. No second database open or synthetic credential backend.
pub struct ProductCredentials {
    state: Started<LinuxStore>,
    instance: Arc<Instance>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Summary {
    pub recovery_required: bool,
    pub available: bool,
    pub dispatch_held: Option<bool>,
}
impl ProductCredentials {
    /// Reopen existing authority only. Neither a missing witness nor a
    /// missing OS vault is permission to provision a new authority.
    /// The caller independently authenticates the persistent, non-synced
    /// collection boundary and stable installation ID outside app backups.
    pub async fn reopen(
        dir: &Path,
        installation: Hash,
        witness_collection: &str,
        vault_collection: &str,
        boundary_confirmed: bool,
    ) -> Result<Self, Error> {
        Self::start(
            dir,
            installation,
            witness_collection,
            vault_collection,
            boundary_confirmed,
            false,
        )
        .await
    }
    /// Explicit first provisioning only. The existing startup authority
    /// rejects nonempty journals or preexisting witness stamps.
    pub async fn provision(
        dir: &Path,
        installation: Hash,
        witness_collection: &str,
        vault_collection: &str,
        boundary_confirmed: bool,
        provision_confirmed: bool,
    ) -> Result<Self, Error> {
        if !provision_confirmed {
            return Err(Error::Denied);
        }
        Self::start(
            dir,
            installation,
            witness_collection,
            vault_collection,
            boundary_confirmed,
            true,
        )
        .await
    }
    async fn start(
        dir: &Path,
        installation: Hash,
        witness_collection: &str,
        vault_collection: &str,
        boundary_confirmed: bool,
        provision: bool,
    ) -> Result<Self, Error> {
        if !configuration_valid(
            installation,
            witness_collection,
            vault_collection,
            boundary_confirmed,
        ) {
            return Err(Error::Denied);
        }
        let dir = ai_ipc::linux::checked_directory(dir).map_err(|_| Error::Directory)?;
        let db = Instance::open(&dir).await.map_err(Error::Store)?;
        let (instance, configuration) = db
            .attach_linux_credential_host(
                installation,
                witness_collection,
                vault_collection,
                boundary_confirmed,
            )
            .await
            .map_err(Error::Store)?;
        let state = if provision {
            configuration
                .provision_linux(&SystemClock, true, vault_collection, true)
                .await
        } else {
            configuration
                .reopen_linux(&SystemClock, vault_collection, true)
                .await
        }
        .map_err(Error::Startup)?;
        Ok(Self { state, instance })
    }
    /// Retain the same F01 lease for the independent native registry.
    /// This handle is not an authorization to launch or mutate credentials.
    pub fn instance_handle(&self) -> Arc<Instance> {
        Arc::clone(&self.instance)
    }
    /// Optional inventory surface for the actual retained product owner.
    /// No second instance lease, broker, enable operation or background task.
    pub fn bind_inventory(&self)->Result<CredentialInventory,ai_ipc::control::ControlError>{
        Ok(CredentialInventory{
            instance:Arc::clone(&self.instance),
            listener:linux::Listener::bind_product_credentials(self.instance.instance_directory())?,
        })
    }
    /// Register the verified Codex selection before creating the first
    /// canonical run. Selection is only a Book binding, never execution.
    #[allow(clippy::too_many_arguments)]
    pub async fn select_codex_new(
        &mut self,session:&ai_domain::SessionId,key:&ProviderAccountKey,
        journal:&ai_provider_gateway::codex::profile_journal::Journal,
        store:&mut impl ai_provider_gateway::codex::profile_journal::AnchorStore,
        pool:&mut ai_provider_gateway::lifecycle::Pool,book:&mut ai_provider_gateway::lifecycle::sessions::Book,
        target:ai_provider_gateway::lifecycle::sessions::Segment,
        review:&ai_provider_gateway::codex::profile_journal::SelectionReview,
        negotiated:&ai_provider_gateway::Negotiated,capability:&crate::codex_selection::CapabilityReview,
        evidence:ai_domain::EvidenceId,terminal:&mut crate::provider_auth_launcher::Terminal,
    )->Result<(),crate::codex_selection::Error>{
        use crate::codex_selection::Error as E;
        let (db,broker)=self.ready_parts().map_err(|_|E::Review)?;
        let uid=linux::local_uid().map_err(|_|E::Review)?;
        let description=format!("Select Codex account {} epoch {} / session {} / model {}. No provider request or account transfer.",
            key.id.escape_default(),key.epoch,session.as_str().escape_default(),
            target.thread.binding().selection().model.as_str().escape_default());
        if !terminal.challenge(&description,std::time::Duration::from_secs(20)).await.map_err(|_|E::Review)?{
            return Err(E::Review);
        }
        crate::codex_selection::select_new(db,uid,session,key,broker,journal,store,pool,book,target,
            review,negotiated,capability,evidence,||SystemClock.now_ms().unwrap_or(u64::MAX)).await?;
        // A selected conversation must be explicitly visible before admission.
        book.visible(&review.scope,true)?;
        Ok(())
    }
    /// Reserve a real first process after the exact model run is created.
    /// The returned non-clone owner retains the journal hold; physical
    /// launch still requires independently reviewed paths and cgroup.
    pub async fn reserve_codex_first_run(
        &mut self,pool:&mut ai_provider_gateway::lifecycle::Pool,book:&mut ai_provider_gateway::lifecycle::sessions::Book,
        journal:&mut ai_provider_gateway::codex::profile_journal::Journal,
        store:&mut impl ai_provider_gateway::codex::profile_journal::AnchorStore,
        authority:&mut impl ai_provider_gateway::lifecycle::process::admission::Authority,
        request:crate::codex_admission::FirstRun,terminal:&mut crate::provider_auth_launcher::Terminal,
    )->Result<crate::codex_admission::Reserved,crate::codex_admission::Error>{
        use crate::codex_admission::Error as E;
        let (db,broker)=self.ready_parts().map_err(|_|E::Review)?;
        let uid=linux::local_uid().map_err(|_|E::Review)?;
        let now=SystemClock.now_ms().map_err(E::Broker)?;
        let deadline=request.selection.expires_ms.min(request.access.expires_at_ms);
        let remaining=deadline.checked_sub(now).ok_or(E::Review)?;
        if remaining==0{return Err(E::Review);}
        let description=format!("Reserve first Codex process: account {} epoch {} / session {} / run {} / model {}.",
            request.account.id.escape_default(),request.account.epoch,request.session.as_str().escape_default(),
            request.selection.run.as_str().escape_default(),request.negotiation.model.as_str().escape_default());
        if !terminal.challenge(&description,std::time::Duration::from_millis(remaining.min(20_000))).await.map_err(|_|E::Review)?{
            return Err(E::Review);
        }
        crate::codex_admission::reserve(db,uid,broker,pool,book,journal,store,authority,request,
            ||SystemClock.now_ms().unwrap_or(u64::MAX)).await
    }
    /// Create the first canonical run and reserve the native process in
    /// one operator workflow, using the same product owner. Never rerun
    /// after a partial effect: inspect F01 and the native journal instead.
    #[allow(clippy::too_many_arguments)]
    pub async fn create_and_reserve_codex_first_run(
        &mut self,pool:&mut ai_provider_gateway::lifecycle::Pool,book:&mut ai_provider_gateway::lifecycle::sessions::Book,
        journal:&mut ai_provider_gateway::codex::profile_journal::Journal,
        store:&mut impl ai_provider_gateway::codex::profile_journal::AnchorStore,
        authority:&mut impl ai_provider_gateway::lifecycle::process::admission::Authority,
        request:crate::codex_admission::FirstRun,correlation:&ai_domain::CorrelationId,
        terminal:&mut crate::provider_auth_launcher::Terminal,
    )->Result<crate::codex_admission::Reserved,crate::codex_admission::Error>{
        use crate::codex_admission::Error as E;
        let (db,broker)=self.ready_parts().map_err(|_|E::Review)?;
        let uid=linux::local_uid().map_err(|_|E::Review)?;
        let now=SystemClock.now_ms().map_err(E::Broker)?;
        let remaining=request.selection.expires_ms.min(request.access.expires_at_ms)
            .checked_sub(now).ok_or(E::Review)?;
        if remaining==0{return Err(E::Review);}
        let description=format!("Create and reserve first Codex run {} in session {} using account {} epoch {} / model {}. No automatic account fallback.",
            request.selection.run.as_str().escape_default(),request.session.as_str().escape_default(),
            request.account.id.escape_default(),request.account.epoch,request.negotiation.model.as_str().escape_default());
        if !terminal.challenge(&description,std::time::Duration::from_millis(remaining.min(20_000))).await.map_err(|_|E::Review)?{
            return Err(E::Review);
        }
        crate::codex_admission::create_and_reserve(db,uid,broker,pool,book,journal,store,authority,request,
            correlation,||SystemClock.now_ms().unwrap_or(u64::MAX)).await
    }
    /// Restore a cold saved conversation from the actual protected
    /// checkpoint and reserve a new process using the same account.
    #[allow(clippy::too_many_arguments)]
    pub async fn restore_codex_after_restart(
        &mut self,pool:&mut ai_provider_gateway::lifecycle::Pool,book:&mut ai_provider_gateway::lifecycle::sessions::Book,
        journal:&mut ai_provider_gateway::codex::profile_journal::Journal,
        store:&mut impl ai_provider_gateway::codex::profile_journal::AnchorStore,
        authority:&mut impl ai_provider_gateway::lifecycle::process::admission::Authority,
        request:crate::codex_admission::ColdResume,correlation:&ai_domain::CorrelationId,
        terminal:&mut crate::provider_auth_launcher::Terminal,
    )->Result<crate::codex_admission::Reserved,crate::codex_admission::Error>{
        use crate::codex_admission::Error as E;
        self.maintain_once().await.map_err(|_|E::Review)?;
        let (db,broker)=self.ready_parts().map_err(|_|E::Review)?;
        let uid=linux::local_uid().map_err(|_|E::Review)?;
        crate::codex_admission::restore_and_reserve(db,uid,broker,pool,book,journal,store,authority,
            request,correlation,terminal,||SystemClock.now_ms().unwrap_or(u64::MAX)).await
    }
    /// Resume the official native thread and complete history verification
    /// before publishing any send-capable IPC surface.
    #[allow(clippy::too_many_arguments)]
    pub async fn resume_restored_codex_thread<A,S>(
        &mut self,opening:&mut crate::codex_admission::RestoredThread,
        run:&mut ai_provider_gateway::lifecycle::process::managed::ActiveRun<'_,A,S>,
        decoder:&mut ai_provider_gateway::codex::wire_v2::Decoder,
        review:ai_provider_gateway::codex::wire_v2::threads::Review,
        terminal:&mut crate::provider_auth_launcher::Terminal,
        verify_history:impl FnOnce(&ai_provider_gateway::codex::wire_v2::history::Snapshot,&ai_provider_gateway::lifecycle::sessions::Segment)
            ->Result<bool,crate::codex_admission::Error>,
    )->Result<Vec<ai_domain::EvidenceId>,crate::codex_admission::Error>
    where A:ai_provider_gateway::codex::wire_v2::journal_host::Authority,
          S:ai_provider_gateway::codex::profile_journal::AnchorStore,
    {
        use crate::codex_admission::Error as E;
        self.maintain_once().await.map_err(|_|E::Review)?;
        let (db,broker)=self.ready_parts().map_err(|_|E::Review)?;
        let uid=linux::local_uid().map_err(|_|E::Review)?;
        opening.resume_and_verify(db,uid,broker,run,decoder,review,terminal,verify_history,
            ||SystemClock.now_ms().unwrap_or(u64::MAX)).await
    }
    /// Real native onboarding entrypoint on the retained product owner.
    /// The caller must supply independently verified physical custody and
    /// release/profile/identity authority. No fallback or automatic enable.
    pub async fn launch_codex_login<'a, H, S>(
        &'a mut self,
        prepared: ai_provider_gateway::lifecycle::process::onboarding::Prepared,
        scope: ai_provider_gateway::Scope,
        journal: &'a mut ai_provider_gateway::codex::profile_journal::Journal,
        store: &'a mut S,
        decoder: &ai_provider_gateway::codex::wire_v2::Decoder,
        authority: &'a mut H,
        group: ai_provider_gateway::lifecycle::process::cgroup::Group,
        terminal: &mut crate::provider_auth_launcher::Terminal,
    ) -> Result<crate::provider_auth_launcher::HostedLogin<'a, H, S, LeasedStore<LinuxStore>>, crate::provider_auth_launcher::Error>
    where
        H: ai_provider_gateway::lifecycle::process::onboarding::Host,
        S: ai_provider_gateway::codex::profile_journal::AnchorStore,
    {
        let (db, broker) = self.ready_parts().map_err(|_| crate::provider_auth_launcher::Error::Denied)?;
        crate::provider_auth_launcher::HostedLogin::launch(
            db, prepared, scope, journal, store, decoder, authority, group,
            terminal, broker, || SystemClock.now_ms().unwrap_or(u64::MAX),
        ).await
    }
    /// Open, acknowledge and publish the exact first native thread on the
    /// retained product credentials. The caller retains the ActiveRun and
    /// FirstThread state even if the operation is cancelled or uncertain.
    #[allow(clippy::too_many_arguments)]
    pub async fn open_first_codex_thread<A,S>(
        &mut self,opening:&mut crate::codex_admission::FirstThread,
        run:&mut ai_provider_gateway::lifecycle::process::managed::ActiveRun<'_,A,S>,
        decoder:&mut ai_provider_gateway::codex::wire_v2::Decoder,
        review:ai_provider_gateway::codex::wire_v2::threads::Review,
        terminal:&mut crate::provider_auth_launcher::Terminal,
        map:impl FnOnce(&ai_provider_gateway::lifecycle::process::managed::UnboundThread)
            ->Result<ai_provider_gateway::lifecycle::dispatch::NativeLink,crate::codex_admission::Error>,
    )->Result<(),crate::codex_admission::Error>
    where A:ai_provider_gateway::codex::wire_v2::journal_host::Authority,
          S:ai_provider_gateway::codex::profile_journal::AnchorStore,
    {
        use crate::codex_admission::Error as E;
        self.maintain_once().await.map_err(|_|E::Review)?;
        let (db,broker)=self.ready_parts().map_err(|_|E::Review)?;
        let uid=linux::local_uid().map_err(|_|E::Review)?;
        opening.open_and_publish(db,uid,broker,run,decoder,review,terminal,map,
            ||SystemClock.now_ms().unwrap_or(u64::MAX)).await
    }
    /// Bind the native Codex runtime and its local history surface to the
    /// exact product lease. An authenticated native ActiveRun is still
    /// required to drive the runtime; this method creates no worker.
    pub async fn bind_codex_runtime<'a>(
        &mut self,
        expected: crate::codex_provider::ExpectedBinding,
        terminal: &mut crate::provider_auth_launcher::Terminal,
    ) -> Result<crate::codex_provider::runtime_host::HostedRuntime<'a>,
                crate::codex_provider::runtime_host::HostError> {
        use crate::codex_provider::Error as RuntimeError;
        let (db, broker) = self.ready_parts().map_err(|_|RuntimeError::Binding)?;
        let uid = linux::local_uid()?;
        let scope = db.browser_session_scope(uid,&expected.session).await
            .map_err(RuntimeError::from)?.ok_or(RuntimeError::Scope)?;
        let account = db.provider_account(uid,&expected.account).await
            .map_err(RuntimeError::from)?.ok_or(RuntimeError::Binding)?;
        if expected.account.epoch!=1 || account.provider!=ai_persistence::ProviderKind::Codex ||
            account.billing!=ai_persistence::BillingKind::Subscription ||
            account.revoked_ms.is_some() ||
            !db.is_latest_provider_epoch(uid,&expected.account).await.map_err(RuntimeError::from)? {
            return Err(RuntimeError::Binding.into());
        }
        let link=db.run_session(uid,&expected.run).await.map_err(RuntimeError::from)?.ok_or(RuntimeError::Scope)?;
        if link.session!=expected.session||link.conversation!=scope.conversation
            ||link.project.as_ref().is_none_or(|p|p.workspace!=scope.workspace||p.project!=scope.project){
            return Err(RuntimeError::Scope.into());
        }
        let observed=SystemClock.now_ms().map_err(|_|RuntimeError::Binding)?;
        let saved=db.inspect_provider_session(uid,&expected.session,observed).await
            .map_err(RuntimeError::from)?.ok_or(RuntimeError::Binding)?;
        let capability=db.current_provider_capability(uid,&expected.account,observed).await
            .map_err(RuntimeError::from)?.ok_or(RuntimeError::Binding)?;
        if saved.state!=ai_persistence::ProviderSessionState::Saved||saved.provider!=ai_persistence::ProviderKind::Codex
            ||saved.binding.account!=expected.account||saved.binding.capability_revision!=expected.capability_revision
            ||capability.revision!=expected.capability_revision||capability.hash!=expected.capability_hash{
            return Err(RuntimeError::Binding.into());
        }
        let description=format!("Bind Codex runtime account {} / epoch {} / session {} / run {} / local conversation {}",
            expected.account.id.escape_default(),expected.account.epoch,expected.session.as_str().escape_default(),
            expected.run.as_str().escape_default(),scope.conversation.as_str().escape_default());
        if !terminal.challenge(&description,std::time::Duration::from_secs(20)).await
            .map_err(|_|RuntimeError::Binding)? {return Err(RuntimeError::Binding.into());}
        if db.browser_session_scope(uid,&expected.session).await.map_err(RuntimeError::from)?.as_ref()!=Some(&scope)
            || db.provider_account(uid,&expected.account).await.map_err(RuntimeError::from)?.as_ref()!=Some(&account)
            || !db.is_latest_provider_epoch(uid,&expected.account).await.map_err(RuntimeError::from)? {
            return Err(RuntimeError::Binding.into());
        }
        let now=SystemClock.now_ms().map_err(|_|RuntimeError::Binding)?;
        if account.bound_ms>now||now<observed
            ||db.inspect_provider_session(uid,&expected.session,now).await.map_err(RuntimeError::from)?.as_ref()!=Some(&saved)
            ||db.current_provider_capability(uid,&expected.account,now).await.map_err(RuntimeError::from)?.as_ref()!=Some(&capability)
            ||db.run_session(uid,&expected.run).await.map_err(RuntimeError::from)?.as_ref()!=Some(&link){
            return Err(RuntimeError::Binding.into());
        }
        let key=ai_provider_gateway::AccountKey {
            owner:scope.owner,
            provider:ai_provider_gateway::ProviderId::parse("codex").map_err(|_|RuntimeError::Binding)?,
            account:ai_provider_gateway::AccountId::parse(&expected.account.id).map_err(|_|RuntimeError::Binding)?,
        };
        crate::canonical_auth::check_native_broker(broker,&key,now).await
            .map_err(|_|RuntimeError::Binding)?;
        crate::codex_provider::runtime_host::HostedRuntime::bind_with_history(
            Arc::clone(db),expected,now,
        ).await
    }
    /// Check the exact native subscription broker on each product cycle,
    /// including during the independent terminal review. Never infer
    /// authorization merely from the product-wide enabled flag.
    async fn codex_gate(&mut self,key:&ai_provider_gateway::AccountKey)
        ->Result<(),crate::codex_provider::runtime_host::HostError>{
        use crate::codex_provider::Error as RuntimeError;
        self.maintain_once().await.map_err(|_|RuntimeError::Binding)?;
        let (_,broker)=self.ready_parts().map_err(|_|RuntimeError::Binding)?;
        let now=SystemClock.now_ms().map_err(|_|RuntimeError::Binding)?;
        crate::canonical_auth::check_native_broker(broker,key,now).await
            .map_err(|_|RuntimeError::Binding.into())
    }
    /// Drive the product's exact admitted Codex owner with the real local
    /// terminal confirmation adapter. The caller retains the ActiveRun,
    /// its independent physical authority and all cleanup obligations.
    pub async fn drive_codex_terminal<A,S>(
        &mut self,
        runtime:&mut crate::codex_provider::runtime_host::HostedRuntime<'_>,
        run:&mut ai_provider_gateway::lifecycle::process::managed::ActiveRun<'_,A,S>,
        decoder:&mut ai_provider_gateway::codex::wire_v2::Decoder,
        terminal:&mut crate::provider_auth_launcher::Terminal,
    )->Result<crate::codex_provider::runtime_host::ActiveTick,crate::codex_provider::runtime_host::HostError>
    where A:ai_provider_gateway::codex::wire_v2::journal_host::Authority,
          S:ai_provider_gateway::codex::profile_journal::AnchorStore,
    {
        let db=self.instance_handle();
        let key=run.segment().thread.binding().selection().account.clone();
        runtime.drive_active_terminal_guarded(&db,run,decoder,terminal,
            ||SystemClock.now_ms().unwrap_or(u64::MAX),async ||self.codex_gate(&key).await).await
    }
    /// Complete the exact native turn and optionally store all reviewed
    /// completed assistant messages using the existing canonical transaction.
    pub async fn finish_codex_terminal<A,S>(
        &mut self,runtime:&mut crate::codex_provider::runtime_host::HostedRuntime<'_>,
        run:&mut ai_provider_gateway::lifecycle::process::managed::ActiveRun<'_,A,S>,
        decoder:&ai_provider_gateway::codex::wire_v2::Decoder,store_text:bool,
        terminal:&mut crate::provider_auth_launcher::Terminal,
    )->Result<Option<crate::codex_provider::ImportedHistory>,crate::codex_provider::runtime_host::HostError>
    where A:ai_provider_gateway::codex::wire_v2::journal_host::Authority,
          S:ai_provider_gateway::codex::profile_journal::AnchorStore,
    {
        let db=self.instance_handle();
        let key=run.segment().thread.binding().selection().account.clone();
        runtime.finish_terminal_guarded(&db,run,decoder,store_text,terminal,
            ||SystemClock.now_ms().unwrap_or(u64::MAX),async ||self.codex_gate(&key).await).await
    }
    /// Foreground product supervisor for one already admitted turn.
    /// Keep the native owner and broker borrowed for the whole loop.
    /// Stop is latched at safe boundaries; never cancel native I/O or a
    /// durable write with a racing select. No retry or implicit new turn.
    #[allow(clippy::too_many_arguments)]
    pub async fn supervise_codex_turn<A,S>(
        &mut self,runtime:&mut crate::codex_provider::runtime_host::HostedRuntime<'_>,
        run:&mut ai_provider_gateway::lifecycle::process::managed::ActiveRun<'_,A,S>,
        decoder:&mut ai_provider_gateway::codex::wire_v2::Decoder,
        terminal:&mut crate::provider_auth_launcher::Terminal,
        inventory:Option<&CredentialInventory>,store_text:bool,
        stop:impl std::future::Future<Output=()>,
        exit_review:impl FnOnce(&ai_provider_gateway::lifecycle::process::ExitScope,
            ai_provider_gateway::lifecycle::process::DirectExit,u64)
            ->Result<ai_provider_gateway::lifecycle::process::ExitReview,ai_provider_gateway::lifecycle::process::Error>,
    )->Result<CodexTurnEnd,CodexSupervisorFailure>
    where A:ai_provider_gateway::codex::wire_v2::journal_host::Authority,
          S:ai_provider_gateway::codex::profile_journal::AnchorStore,
    {
        use crate::codex_provider::{Error as RuntimeError,runtime_host::HostError};
        use ai_provider_gateway::codex::Outcome;
        use std::{cell::Cell,future::poll_fn,task::Poll,time::Duration};
        let db=self.instance_handle();
        runtime.claim_supervision(&db,run).map_err(CodexSupervisorFailure::not_claimed)?;
        let key=run.segment().thread.binding().selection().account.clone();
        let stopped=Cell::new(false);
        let inventory_fault=Cell::new(false);
        tokio::pin!(stop);
        let mut gate=async ||->Result<(),HostError>{
            // Poll once, not a blocking wait, and retain the stop future
            // across all cycles. Even during review no new action after stop.
            if stopped.get()||poll_fn(|cx|Poll::Ready(std::future::Future::poll(stop.as_mut(),cx).is_ready())).await{
                stopped.set(true);return Err(RuntimeError::Busy.into());
            }
            self.codex_gate(&key).await?;
            if let Some(inventory)=inventory{
                // A disconnected or malformed read-only peer must never
                // terminate an otherwise healthy native run.
                if inventory.serve_once(self).await.is_err(){inventory_fault.set(true);}
            }
            if poll_fn(|cx|Poll::Ready(std::future::Future::poll(stop.as_mut(),cx).is_ready())).await{
                stopped.set(true);return Err(RuntimeError::Busy.into());
            }
            Ok(())
        };
        let result=async{
            let mut ticks=tokio::time::interval(Duration::from_millis(20));
            ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop{
                ticks.tick().await;
                runtime.drive_active_terminal_guarded(&db,run,decoder,terminal,
                    ||SystemClock.now_ms().unwrap_or(u64::MAX),&mut gate).await?;
                if let Some(outcome)=run.terminal(){
                    // A terminal receipt is not a storage grant. Unknown
                    // outcome cannot become a successful local terminal.
                    if outcome==Outcome::Unknown{return Err(RuntimeError::ReconciliationRequired.into());}
                    // Interrupt ACK can arrive after terminal. Continue
                    // native polling only until its outstanding reply drains.
                    if run.native_reply_pending(){continue;}
                    let saved=runtime.finish_terminal_guarded(&db,run,decoder,
                        store_text&&outcome==Outcome::Completed,terminal,
                        ||SystemClock.now_ms().unwrap_or(u64::MAX),&mut gate).await?;
                    return Ok::<_,HostError>(match saved{
                        Some(history)=>CodexTurnEnd::Published{history,inventory_fault:inventory_fault.get()},
                        None=>CodexTurnEnd::ReviewDeclined{inventory_fault:inventory_fault.get()},
                    });
                }
            }
        }.await;
        drop(gate);
        if let Ok(end)=result{return Ok(end);}
        let cause=result.err();
        // Always attempt both fences and physical cleanup; preserve both
        // failures rather than overwriting the original cause. Direct
        // child exit is NOT evidence that the durable hold is released.
        runtime.fence_supervision();
        let broker_error=self.suspend().await.err();
        let physical=runtime.stop_owned(run,true,||SystemClock.now_ms().unwrap_or(u64::MAX),exit_review).await;
        match (stopped.get(),broker_error,physical){
            (true,None,Ok(exit))=>Ok(CodexTurnEnd::Stopped{exit,inventory_fault:inventory_fault.get()}),
            (_,broker,physical)=>Err(CodexSupervisorFailure{
                cause,broker,physical:Some(physical),stop_requested:stopped.get(),inventory_fault:inventory_fault.get(),
            }),
        }
    }
    /// Connect canonical terminal publication to the existing native park
    /// operation. The host supplies independent checkpoint evidence;
    /// neither publication nor a UI request alone grants retention.
    pub async fn park_codex_completed<A,S>(
        &mut self,runtime:&mut crate::codex_provider::runtime_host::HostedRuntime<'_>,
        run:&mut ai_provider_gateway::lifecycle::process::managed::ActiveRun<'_,A,S>,
        observation:ai_provider_gateway::lifecycle::Observation,
        checkpoint:ai_provider_gateway::lifecycle::sessions::Checkpoint,
        decoder:&ai_provider_gateway::codex::wire_v2::Decoder,
    )->Result<(),crate::codex_provider::runtime_host::HostError>
    where A:ai_provider_gateway::codex::wire_v2::journal_host::Authority,
          S:ai_provider_gateway::codex::profile_journal::AnchorStore,
    {
        let key=run.segment().thread.binding().selection().account.clone();
        let db=self.instance_handle();
        self.codex_gate(&key).await?;
        runtime.check_product_instance(&db)?;
        runtime.park_completed(run,observation,checkpoint,decoder,
            ||SystemClock.now_ms().unwrap_or(u64::MAX))?;
        if let Err(e)=self.codex_gate(&key).await{runtime.fence_supervision();return Err(e);}
        Ok(())
    }
    /// Keep the already parked conversation and read-only inventory
    /// available between explicit product actions using the same owner.
    /// No new turn, no automatic compact, no native polling.
    pub async fn serve_codex_retained_once<A,S>(
        &mut self,runtime:&mut crate::codex_provider::runtime_host::HostedRuntime<'_>,
        run:&mut ai_provider_gateway::lifecycle::process::managed::ActiveRun<'_,A,S>,
        decoder:&ai_provider_gateway::codex::wire_v2::Decoder,
        inventory:Option<&CredentialInventory>,
    )->Result<(bool,bool),crate::codex_provider::runtime_host::HostError>
    where A:ai_provider_gateway::codex::wire_v2::journal_host::Authority,
          S:ai_provider_gateway::codex::profile_journal::AnchorStore,
    {
        let db=self.instance_handle();
        runtime.check_product_instance(&db)?;
        let key=run.segment().thread.binding().selection().account.clone();
        if let Err(e)=self.codex_gate(&key).await{runtime.fence_supervision();return Err(e);}
        let handled=runtime.serve_retained_idle(&db,run,decoder,
            ||SystemClock.now_ms().unwrap_or(u64::MAX)).await?;
        let inventory_fault=if let Some(inventory)=inventory{inventory.serve_once(self).await.is_err()}else{false};
        if let Err(e)=self.codex_gate(&key).await{runtime.fence_supervision();return Err(e);}
        Ok((handled,inventory_fault))
    }
    /// Same-account continuation on the exact retained native thread.
    #[allow(clippy::too_many_arguments)]
    pub async fn resume_codex_successor<A,S>(
        &mut self,runtime:&mut crate::codex_provider::runtime_host::HostedRuntime<'_>,
        run:&mut ai_provider_gateway::lifecycle::process::managed::ActiveRun<'_,A,S>,
        decoder:&ai_provider_gateway::codex::wire_v2::Decoder,next_run:ai_domain::RunId,
        correlation:&ai_domain::CorrelationId,access:ai_provider_gateway::lifecycle::AccessReview,
        resume:ai_provider_gateway::lifecycle::sessions::ResumeReview,frame_limit:usize,
        terminal:&mut crate::provider_auth_launcher::Terminal,
        review:impl FnOnce(&ai_provider_gateway::lifecycle::process::reuse::Retention,&ai_provider_gateway::lifecycle::Lease)
            ->Result<ai_provider_gateway::lifecycle::process::reuse::Review,ai_provider_gateway::lifecycle::process::Error>,
    )->Result<(),crate::codex_provider::runtime_host::HostError>
    where A:ai_provider_gateway::codex::wire_v2::journal_host::Authority,
          S:ai_provider_gateway::codex::profile_journal::AnchorStore,
    {
        use crate::codex_provider::Error as RuntimeError;
        self.maintain_once().await.map_err(|_|RuntimeError::Binding)?;
        let (db,broker)=self.ready_parts().map_err(|_|RuntimeError::Binding)?;
        runtime.resume_successor_terminal(db,broker,run,decoder,next_run,correlation,access,resume,frame_limit,
            terminal,||SystemClock.now_ms().unwrap_or(u64::MAX),review).await
    }

    /// Offer manual compaction only on the exact already-retained worker
    /// with a canonical maintenance run and the product's live broker.
    pub async fn prepare_codex_maintenance<A,S>(
        &mut self,runtime:&mut crate::codex_provider::runtime_host::HostedRuntime<'_>,
        run:&mut ai_provider_gateway::lifecycle::process::managed::ActiveRun<'_,A,S>,
        decoder:&ai_provider_gateway::codex::wire_v2::Decoder,maintenance:ai_domain::RunId,
    )->Result<(),crate::codex_provider::runtime_host::HostError>
    where A:ai_provider_gateway::codex::wire_v2::journal_host::Authority,
          S:ai_provider_gateway::codex::profile_journal::AnchorStore,
    {
        use crate::codex_provider::Error as RuntimeError;
        let key=run.segment().thread.binding().selection().account.clone();
        let db=self.instance_handle();
        runtime.check_product_instance(&db)?;
        self.codex_gate(&key).await?;
        let mut nonce=[0u8;32];getrandom::fill(&mut nonce).map_err(|_|RuntimeError::Binding)?;
        runtime.enter_maintenance(&db,maintenance,run,decoder,nonce,
            ||SystemClock.now_ms().unwrap_or(u64::MAX)).await?;
        if let Err(e)=self.codex_gate(&key).await{runtime.fence_supervision();return Err(e);}
        Ok(())
    }
    /// Stage a new maintenance proposal owned by the trusted product
    /// caller. No canonical run exists until the local operator approves.
    pub async fn offer_codex_maintenance<A,S>(
        &mut self,runtime:&mut crate::codex_provider::runtime_host::HostedRuntime<'_>,
        run:&mut ai_provider_gateway::lifecycle::process::managed::ActiveRun<'_,A,S>,
        decoder:&ai_provider_gateway::codex::wire_v2::Decoder,maintenance:ai_domain::RunId,
        correlation:ai_domain::CorrelationId,
    )->Result<(),crate::codex_provider::runtime_host::HostError>
    where A:ai_provider_gateway::codex::wire_v2::journal_host::Authority,
          S:ai_provider_gateway::codex::profile_journal::AnchorStore,
    {
        use crate::codex_provider::Error as RuntimeError;
        let key=run.segment().thread.binding().selection().account.clone();
        let db=self.instance_handle();
        runtime.check_product_instance(&db)?;
        self.codex_gate(&key).await?;
        let mut nonce=[0u8;32];getrandom::fill(&mut nonce).map_err(|_|RuntimeError::Binding)?;
        runtime.enter_deferred_maintenance(&db,maintenance,correlation,run,decoder,nonce,
            ||SystemClock.now_ms().unwrap_or(u64::MAX)).await?;
        if let Err(e)=self.codex_gate(&key).await{runtime.fence_supervision();return Err(e);}
        Ok(())
    }
    /// Generate owner-local identifiers for an explicit new maintenance
    /// offer. Do not trust a peer-supplied run or correlation identifier.
    /// No persistence or provider dispatch occurs until reviewed admission.
    pub async fn offer_fresh_codex_maintenance<A,S>(
        &mut self,runtime:&mut crate::codex_provider::runtime_host::HostedRuntime<'_>,
        run:&mut ai_provider_gateway::lifecycle::process::managed::ActiveRun<'_,A,S>,
        decoder:&ai_provider_gateway::codex::wire_v2::Decoder,
    )->Result<ai_domain::RunId,crate::codex_provider::runtime_host::HostError>
    where A:ai_provider_gateway::codex::wire_v2::journal_host::Authority,
          S:ai_provider_gateway::codex::profile_journal::AnchorStore,
    {
        use crate::codex_provider::Error as RuntimeError;
        use std::fmt::Write as _;
        let mut bytes=[0u8;32];getrandom::fill(&mut bytes).map_err(|_|RuntimeError::Binding)?;
        if bytes==[0;32]{return Err(RuntimeError::Binding.into());}
        let mut run_id=String::from("maintenance-");
        let mut corr_id=String::from("maintenance-corr-");
        for byte in &bytes[..16]{write!(&mut run_id,"{byte:02x}").map_err(|_|RuntimeError::Binding)?;}
        for byte in &bytes[16..]{write!(&mut corr_id,"{byte:02x}").map_err(|_|RuntimeError::Binding)?;}
        let maintenance=ai_domain::RunId::parse(&run_id).map_err(|_|RuntimeError::Binding)?;
        let correlation=ai_domain::CorrelationId::parse(&corr_id).map_err(|_|RuntimeError::Binding)?;
        self.offer_codex_maintenance(runtime,run,decoder,maintenance.clone(),correlation).await?;
        Ok(maintenance)
    }
    /// Discard an unadmitted offer after withdrawal or expiry, retaining
    /// the exact previous native owner and canonical conversation.
    pub async fn discard_codex_maintenance<A,S>(
        &mut self,runtime:&mut crate::codex_provider::runtime_host::HostedRuntime<'_>,
        run:&mut ai_provider_gateway::lifecycle::process::managed::ActiveRun<'_,A,S>,
        decoder:&ai_provider_gateway::codex::wire_v2::Decoder,
    )->Result<(),crate::codex_provider::runtime_host::HostError>
    where A:ai_provider_gateway::codex::wire_v2::journal_host::Authority,
          S:ai_provider_gateway::codex::profile_journal::AnchorStore,
    {
        let key=run.segment().thread.binding().selection().account.clone();
        let db=self.instance_handle();
        runtime.check_product_instance(&db)?;
        self.codex_gate(&key).await?;
        runtime.discard_deferred_maintenance(&db,run,decoder,
            ||SystemClock.now_ms().unwrap_or(u64::MAX)).await?;
        if let Err(e)=self.codex_gate(&key).await{runtime.fence_supervision();return Err(e);}
        Ok(())
    }
    /// Drive the maintenance proposal and publish a distinct canonical
    /// receipt. Only independent local approval can admit a deferred run;
    /// the caller retains physical authority and fresh reviews.
    #[allow(clippy::too_many_arguments)]
    pub async fn drive_codex_maintenance<A,S>(
        &mut self,runtime:&mut crate::codex_provider::runtime_host::HostedRuntime<'_>,
        run:&mut ai_provider_gateway::lifecycle::process::managed::ActiveRun<'_,A,S>,
        decoder:&ai_provider_gateway::codex::wire_v2::Decoder,
        compact_gate:&mut ai_provider_gateway::compaction::Gate,
        access:ai_provider_gateway::lifecycle::AccessReview,
        resume:ai_provider_gateway::lifecycle::sessions::ResumeReview,
        expected_sequence:u64,timeout_ms:u64,
        terminal:&mut crate::provider_auth_launcher::Terminal,
        review:impl FnOnce(&ai_provider_gateway::lifecycle::process::reuse::Retention,&ai_provider_gateway::lifecycle::Lease)
            ->Result<(ai_provider_gateway::lifecycle::process::reuse::Review,ai_provider_gateway::compaction::Live,ai_provider_gateway::compaction::Review),ai_provider_gateway::lifecycle::process::Error>,
    )->Result<Option<crate::codex_provider::CompactResult>,crate::codex_provider::runtime_host::HostError>
    where A:ai_provider_gateway::codex::wire_v2::journal_host::Authority+ai_provider_gateway::lifecycle::process::compact::Host,
          S:ai_provider_gateway::codex::profile_journal::AnchorStore,
    {
        self.drive_codex_maintenance_with_inventory(runtime,run,decoder,compact_gate,access,resume,
            expected_sequence,timeout_ms,terminal,None,review).await.map(|(result,_)|result)
    }
    /// Same maintenance driver with concurrent read-only inventory. A
    /// malformed inventory peer is reported separately, not as provider
    /// failure; no second owner, socket or review loop.
    #[allow(clippy::too_many_arguments)]
    pub async fn drive_codex_maintenance_with_inventory<A,S>(
        &mut self,runtime:&mut crate::codex_provider::runtime_host::HostedRuntime<'_>,
        run:&mut ai_provider_gateway::lifecycle::process::managed::ActiveRun<'_,A,S>,
        decoder:&ai_provider_gateway::codex::wire_v2::Decoder,
        compact_gate:&mut ai_provider_gateway::compaction::Gate,
        access:ai_provider_gateway::lifecycle::AccessReview,
        resume:ai_provider_gateway::lifecycle::sessions::ResumeReview,
        expected_sequence:u64,timeout_ms:u64,
        terminal:&mut crate::provider_auth_launcher::Terminal,
        inventory:Option<&CredentialInventory>,
        review:impl FnOnce(&ai_provider_gateway::lifecycle::process::reuse::Retention,&ai_provider_gateway::lifecycle::Lease)
            ->Result<(ai_provider_gateway::lifecycle::process::reuse::Review,ai_provider_gateway::compaction::Live,ai_provider_gateway::compaction::Review),ai_provider_gateway::lifecycle::process::Error>,
    )->Result<(Option<crate::codex_provider::CompactResult>,bool),crate::codex_provider::runtime_host::HostError>
    where A:ai_provider_gateway::codex::wire_v2::journal_host::Authority+ai_provider_gateway::lifecycle::process::compact::Host,
          S:ai_provider_gateway::codex::profile_journal::AnchorStore,
    {
        let db=self.instance_handle();
        runtime.check_product_instance(&db)?;
        let key=run.segment().thread.binding().selection().account.clone();
        let inventory_fault=std::cell::Cell::new(false);
        let result=runtime.drive_maintenance_terminal_guarded(&db,run,decoder,compact_gate,access,resume,
            expected_sequence,timeout_ms,terminal,||SystemClock.now_ms().unwrap_or(u64::MAX),
            async ||{
                self.codex_gate(&key).await?;
                if let Some(inventory)=inventory{
                    if inventory.serve_once(self).await.is_err(){inventory_fault.set(true);}
                }
                self.codex_gate(&key).await
            },review).await?;
        Ok((result,inventory_fault.get()))
    }
    /// Prepare an offer on the exact retained product instance from
    /// already-authorized F09 text derivatives. The file selection/import
    /// authority is deliberately separate from this native dispatch.
    #[cfg(feature="codex-attachment-service")]
    #[allow(clippy::too_many_arguments)]
    pub async fn prepare_codex_attachments<'a,A,S>(
        &mut self,runtime:&mut crate::codex_provider::runtime_host::HostedRuntime<'a>,
        run:&mut ai_provider_gateway::lifecycle::process::managed::ActiveRun<'_,A,S>,
        decoder:&ai_provider_gateway::codex::wire_v2::Decoder,batch:ai_domain::JobId,
        message:&ai_domain::MessageId,sequence:u64,
        selected:&[ai_context_engine::attachment_export::codex::Attachment<'a,'_>],
        registry:&ai_context_engine::attachment_lifecycle::Registry,
        resolve_destination:impl FnOnce(&ai_provider_gateway::lifecycle::process::managed::TextRoute)
            ->Result<ai_context_engine::attachment_export::Destination,ai_context_engine::attachment_export::codex::Error>,
        check_read:impl FnMut(&ai_provider_gateway::lifecycle::process::managed::TextRoute,&ai_context_engine::attachment_context::Prepared<'_>)
            ->Result<bool,ai_context_engine::attachment_export::codex::Error>,
        expires_ms:u64,
    )->Result<(),crate::codex_provider::runtime_host::HostError>
    where A:ai_provider_gateway::codex::wire_v2::journal_host::Authority,S:ai_provider_gateway::codex::profile_journal::AnchorStore,
    {
        use crate::codex_provider::Error as RuntimeError;
        self.maintain_once().await.map_err(|_|RuntimeError::Binding)?;
        let (db,broker)=self.ready_parts().map_err(|_|RuntimeError::Binding)?;
        let now=SystemClock.now_ms().map_err(|_|RuntimeError::Binding)?;
        let route=run.review_text_route(now,decoder).map_err(RuntimeError::from)?;
        crate::canonical_auth::check_native_broker(broker,&route.account().key,now).await.map_err(|_|RuntimeError::Binding)?;
        let key=route.account().key.clone();
        runtime.prepare_attachment_offer(db,run,decoder,batch,message,sequence,selected,registry,
            resolve_destination,check_read,expires_ms,||SystemClock.now_ms().unwrap_or(u64::MAX)).await?;
        if let Err(e)=self.codex_gate(&key).await{
            runtime.fence_supervision();
            return Err(e);
        }
        Ok(())
    }
    /// Supervise an already prepared batch and perform the independently
    /// reviewed exact export. A failure cannot fall back to plain text.
    #[cfg(feature="codex-attachment-service")]
    #[allow(clippy::too_many_arguments)]
    pub async fn drive_codex_attachments<A,S>(
        &mut self,runtime:&mut crate::codex_provider::runtime_host::HostedRuntime<'_>,
        run:&mut ai_provider_gateway::lifecycle::process::managed::ActiveRun<'_,A,S>,
        decoder:&mut ai_provider_gateway::codex::wire_v2::Decoder,
        registry:&ai_context_engine::attachment_lifecycle::Registry,
        current:&[ai_context_engine::attachment_export::codex::Attachment<'_,'_>],
        policy:&ai_tool_broker::Policy,
        resolve_destination:impl FnOnce(&ai_provider_gateway::lifecycle::process::managed::TextRoute)
            ->Result<ai_context_engine::attachment_export::Destination,ai_context_engine::attachment_export::codex::Error>,
        check_acl:impl FnMut(&ai_provider_gateway::lifecycle::process::managed::TextRoute,&ai_context_engine::attachment_context::Prepared<'_>)
            ->Result<(bool,bool),ai_context_engine::attachment_export::codex::Error>,
        terminal:&mut crate::provider_auth_launcher::Terminal,
    )->Result<crate::codex_provider::runtime_host::AttachmentTick,crate::codex_provider::runtime_host::HostError>
    where A:ai_provider_gateway::codex::wire_v2::journal_host::Authority,S:ai_provider_gateway::codex::profile_journal::AnchorStore,
    {
        let db=self.instance_handle();
        let key=run.segment().thread.binding().selection().account.clone();
        runtime.drive_attachments_terminal_guarded(&db,run,decoder,registry,current,policy,
            resolve_destination,check_acl,terminal,||SystemClock.now_ms().unwrap_or(u64::MAX),
            async ||self.codex_gate(&key).await).await
    }
    /// Product local revocation uses the same durable broker, including
    /// registered stop delivery. Never interprets revocation as logout.
    pub async fn revoke_codex<S:ai_provider_gateway::codex::profile_journal::AnchorStore>(
        &mut self,
        journal:&mut ai_provider_gateway::codex::profile_journal::Journal,
        store:&mut S,
        key:&ai_provider_gateway::AccountKey,
        epoch:&ProviderAccountKey,
        generation:u64,
        evidence:&ai_domain::EvidenceId,
        terminal:&mut crate::provider_auth_launcher::Terminal,
    )->Result<Vec<ai_provider_gateway::credential_broker::Grant>,crate::canonical_auth::Error>{
        use crate::canonical_auth::Error as AuthError;
        let (db,broker)=self.management_parts().map_err(|_|AuthError::Mismatch)?;
        let description=format!("Revoke Codex account {} epoch {} generation {}. Stops admission and requests registered worker cleanup; not provider logout.",
            key.account.as_str().escape_default(),epoch.epoch,generation);
        if !terminal.challenge(&description,std::time::Duration::from_secs(20)).await.map_err(|_|AuthError::Mismatch)?{
            return Err(AuthError::Mismatch);
        }
        let now=SystemClock.now_ms().map_err(AuthError::Broker)?;
        crate::canonical_auth::revoke_codex_with_broker(db,journal,store,broker,key,epoch,generation,now,true,evidence).await
    }
    /// Dedicated native logout after local revocation and independently
    /// established physical absence. No automatic re-login or retry.
    #[allow(clippy::too_many_arguments)]
    pub async fn logout_codex<S,H>(
        &mut self,
        journal:&mut ai_provider_gateway::codex::profile_journal::Journal,
        store:&mut S,
        epoch:&ProviderAccountKey,
        original_generation:u64,
        prepared:ai_provider_gateway::lifecycle::process::logout::Prepared,
        decoder:&ai_provider_gateway::codex::wire_v2::Decoder,
        host:&mut H,
        group:ai_provider_gateway::lifecycle::process::cgroup::Group,
        terminal:&mut crate::provider_auth_launcher::Terminal,
        timeout_ms:u64,
    )->Result<ai_domain::EvidenceId,crate::canonical_auth::Error>
    where S:ai_provider_gateway::codex::profile_journal::AnchorStore,
          H:ai_provider_gateway::lifecycle::process::logout::Host,
    {
        use crate::canonical_auth::Error as AuthError;
        let (db,broker)=self.management_parts().map_err(|_|AuthError::Mismatch)?;
        let review=prepared.review();
        let now=SystemClock.now_ms().map_err(AuthError::Broker)?;
        let remaining=review.expires_ms.checked_sub(now).ok_or(AuthError::Mismatch)?;
        if remaining==0{return Err(AuthError::Mismatch);}
        let description=format!("Run dedicated official Codex logout for account {} epoch {} generation {}. Profile {:?}; executable {:?}. Requires prior durable revocation and no held worker.",
            review.account.account.as_str().escape_default(),epoch.epoch,review.generation,prepared.profile(),prepared.executable());
        if !terminal.challenge(&description,std::time::Duration::from_millis(remaining.min(20_000))).await.map_err(|_|AuthError::Mismatch)?{
            return Err(AuthError::Mismatch);
        }
        crate::canonical_auth::logout_codex_with_broker(db,journal,store,broker,epoch,original_generation,
            prepared,decoder,host,group,timeout_ms,||SystemClock.now_ms().unwrap_or(u64::MAX)).await
    }
    /// Publish an independently authenticated Claude profile into the
    /// exact product account catalogue. Selection retains its journal lease.
    /// This is not a native login method; it never reads the login token.
    #[cfg(feature = "claude-profile-lab")]
    pub async fn register_claude<A: ai_provider_gateway::claude::manual::authorization::Authority>(
        &mut self,
        session: &ai_domain::SessionId,
        selection: &mut ai_provider_gateway::claude::manual::native::catalog::Selection<A>,
        terminal: &mut crate::provider_auth_launcher::Terminal,
        native_clock: impl FnMut() -> u64,
    ) -> Result<ProviderAccountKey, crate::claude_accounts::Error> {
        let (db, broker) = self.ready_parts().map_err(|_| crate::claude_accounts::Error::Review)?;
        let uid = linux::local_uid().map_err(|_| crate::claude_accounts::Error::Review)?;
        let description = format!(
            "Register native Claude subscription account {} / owner {} / session {}",
            selection.account().account.as_str(), selection.account().owner.as_str(), session.as_str()
        );
        let approved = terminal.challenge(&description, std::time::Duration::from_secs(20))
            .await.map_err(|_| crate::claude_accounts::Error::Review)?;
        crate::claude_accounts::register(db, uid, session, broker, selection, approved, native_clock).await
    }
    /// Transfer the exact broker and database to the shared registered
    /// Claude host. No second database open, vault or credential startup.
    /// On refusal return the original owner (including recovery state).
    #[cfg(feature = "claude-native-linux-lab")]
    pub fn into_shared(self) -> Result<SharedProductCredentials, Self> {
        if !self.summary().available || self.summary().dispatch_held != Some(false) {
            return Err(self);
        }
        let Self { state, instance } = self;
        match state {
            Started::Suspended(broker) => Ok(SharedProductCredentials {
                instance,
                credentials: Arc::new(tokio::sync::Mutex::new(broker)),
            }),
            state @ Started::Recovery(_) => Err(Self {state, instance}),
        }
    }
    pub fn recovery_required(&self) -> bool {
        matches!(&self.state, Started::Recovery(_))
    }
    /// Bounded historical account metadata, never a native login claim.
    /// The caller can inspect the catalog even during startup recovery.
    pub async fn accounts(
        &self,
        after: Option<&ProviderAccountKey>,
        limit: u32,
    ) -> Result<ProviderAccountPage, Error> {
        let uid = ai_ipc::linux::local_uid().map_err(|_| Error::Denied)?;
        self.instance
            .list_provider_accounts(uid, after, limit)
            .await
            .map_err(Error::Store)
    }
    pub async fn current_accounts(&self, after: Option<&str>, limit: u32) -> Result<ProviderAccountPage, Error> {
        let uid = ai_ipc::linux::local_uid().map_err(|_| Error::Denied)?;
        self.instance.list_current_provider_accounts(uid, None, after, limit).await.map_err(Error::Store)
    }
    pub fn summary(&self) -> Summary {
        match &self.state {
            Started::Recovery(_) => Summary {
                recovery_required: true,
                available: false,
                dispatch_held: None,
            },
            Started::Suspended(broker) => Summary {
                recovery_required: false,
                available: broker.available(),
                dispatch_held: Some(broker.dispatch_held()),
            },
        }
    }
    pub async fn recovery_plan(&self) -> Result<recovery::Plan, Error> {
        match &self.state {
            Started::Recovery(session) => session.plan().await.map_err(Error::Recovery),
            _ => Err(Error::Denied),
        }
    }
    /// Consumes the owner on reconciliation failure, as required by the
    /// durable recovery protocol. A successful result remains suspended.
    /// Approval must come from independent physical recovery review.
    pub async fn reconcile(self, approval: recovery::Approval) -> Result<Self, Error> {
        let Self { state, instance } = self;
        let Started::Recovery(session) = state else {
            return Err(Error::Denied);
        };
        let now = SystemClock.now_ms().map_err(Error::Host)?;
        let broker = session
            .reconcile(now, approval)
            .await
            .map_err(Error::Recovery)?;
        Ok(Self {
            state: Started::Suspended(broker),
            instance,
        })
    }
    /// One complete foreground cycle. Recovery has no maintenance mutation;
    /// recheck the independent anchors/plan instead.
    pub async fn maintain_once(&mut self) -> Result<(), Error> {
        match &mut self.state {
            Started::Recovery(session) => session.plan().await.map(|_| ()).map_err(Error::Recovery),
            Started::Suspended(broker) => broker
                .maintain_once(&SystemClock, 0)
                .await
                .map_err(Error::Host),
        }
    }
    /// Trusted operator action only, after independently verifying product
    /// supervisors and cleanup. Recovery cannot be bypassed by enabling.
    pub async fn enable(&mut self, confirmed: bool) -> Result<(), Error> {
        if !confirmed {
            return Err(Error::Denied);
        }
        let Started::Suspended(broker) = &mut self.state else {
            return Err(Error::Denied);
        };
        if broker.dispatch_held() {
            return Err(Error::Denied);
        }
        let now = SystemClock.now_ms().map_err(Error::Host)?;
        broker
            .set_available(now, true, true)
            .await
            .map_err(Error::Host)?;
        Ok(())
    }
    /// Explicit shutdown fence. Even an anchor failure may queue emergency
    /// stops, so attempt registered delivery before reporting the error.
    /// Delivery is not terminal evidence; the owner remains available for
    /// independent reconciliation.
    pub async fn suspend(&mut self) -> Result<(), Error> {
        let Started::Suspended(broker) = &mut self.state else {
            return Err(Error::Denied);
        };
        let fenced = match SystemClock.now_ms() {
            Ok(now) => broker.set_available(now, false, false).await,
            Err(e) => Err(e),
        };
        let delivered = broker.deliver_registered_stops();
        match (fenced, delivered) {
            (Ok(_), Ok(())) => Ok(()),
            (Err(e), _) | (_, Err(e)) => Err(Error::Host(e)),
        }
    }
    /// Privileged cleanup/recovery access for a retained service even when
    /// suspended or holding a dispatch. This is not a launch authorization.
    /// The native launchers still enforce their own anchored live gates.
    pub fn management_parts(&mut self) -> Result<(&Arc<Instance>, &mut Broker), Error> {
        match &mut self.state {
            Started::Suspended(broker) => Ok((&self.instance, broker)),
            _ => Err(Error::Denied),
        }
    }
    /// Exact pair for the Codex/Claude product library launchers. Retain
    /// this owner throughout all native work and do not substitute a broker.
    /// A clone of the Arc does not authorize dispatch by itself.
    pub fn ready_parts(&mut self) -> Result<(&Arc<Instance>, &mut Broker), Error> {
        match &mut self.state {
            Started::Suspended(broker) if broker.available() && !broker.dispatch_held() => {
                Ok((&self.instance, broker))
            }
            _ => Err(Error::Denied),
        }
    }
}
/// Owns the sole product credential broker while registered Claude services
/// borrow it. Reclaiming exclusive access is impossible while a service
/// (including an unresolved cleanup owner) still holds a broker reference.
#[cfg(feature = "claude-native-linux-lab")]
pub struct SharedProductCredentials {
    instance: Arc<Instance>,
    credentials: crate::claude_service::SharedCredentials<LeasedStore<LinuxStore>>,
}
#[cfg(feature = "claude-native-linux-lab")]
impl SharedProductCredentials {
    /// Require suspension as well as exclusive ownership. A reference
    /// count alone is not evidence that a dropped native owner cleaned up.
    /// The returned owner must independently review cleanup before enabling.
    pub fn try_into_exclusive(self) -> Result<ProductCredentials, Self> {
        let suspended = self.credentials.try_lock().is_ok_and(|broker| !broker.available());
        if !suspended {return Err(self);}
        let Self {instance, credentials} = self;
        match Arc::try_unwrap(credentials) {
            Ok(broker) => Ok(ProductCredentials {instance, state: Started::Suspended(broker.into_inner())}),
            Err(credentials) => Err(Self {instance, credentials}),
        }
    }
    /// Maintain the same durable broker, even when the native host is idle.
    pub async fn maintain_once(&self) -> Result<(), Error> {
        let mut broker = tokio::time::timeout(std::time::Duration::from_millis(250), self.credentials.lock())
            .await.map_err(|_| Error::Denied)?;
        broker.maintain_once(&SystemClock, 0).await.map_err(Error::Host)
    }
    /// Fence admission on the shared owner and request registered stops.
    /// Native service still has to drain and prove physical release.
    pub async fn suspend(&self) -> Result<(), Error> {
        let mut broker = tokio::time::timeout(std::time::Duration::from_millis(250), self.credentials.lock())
            .await.map_err(|_| Error::Denied)?;
        let fenced = match SystemClock.now_ms() {
            Ok(now) => broker.set_available(now, false, false).await,
            Err(e) => Err(e),
        };
        let delivered = broker.deliver_registered_stops();
        match (fenced, delivered) {
            (Ok(_), Ok(())) => Ok(()),
            (Err(e), _) | (_, Err(e)) => Err(Error::Host(e)),
        }
    }
    /// Physical authority/launcher and authenticated UI are mandatory.
    /// The native host opens from the existing F01 and F18 owners; failure
    /// after a partial listener bind returns the retained service for drain.
    pub async fn open_claude<L, V, A, U>(
        &self,
        request: crate::claude_service::pinned::NativeRequest,
        account: &ProviderAccountKey,
        session: &ai_domain::SessionId,
        clock: ai_provider_gateway::claude::manual::live_surface::SessionClock,
        launcher: L,
        painter: V,
        authority: A,
        observer: Box<dyn ai_provider_gateway::claude::manual::config_review::Observer>,
        ui: U,
        revision: u64,
    ) -> Result<
        (crate::claude_service::pinned::HostedPinnedService<L,V,A,U,LeasedStore<LinuxStore>>,
         ai_provider_gateway::claude::manual::dispatch::control::wire::worker::linux::broker::Revocation<ai_provider_gateway::claude::manual::live_surface::SessionClock,U>),
        crate::claude_service::pinned::HostedOpenError<
          crate::claude_service::pinned::RegisteredPinnedService<L,V,A,U,LeasedStore<LinuxStore>>,
          ai_provider_gateway::claude::manual::dispatch::control::wire::worker::linux::broker::Revocation<ai_provider_gateway::claude::manual::live_surface::SessionClock,U>>,
    >
    where
        L: ai_provider_gateway::claude::manual::linux_platform::AtomicLauncher,
        V: ai_provider_gateway::claude::manual::live_surface::local_panel::Painter,
        A: ai_provider_gateway::claude::manual::authorization::Authority,
        U: ai_provider_gateway::claude::manual::dispatch::control::wire::worker::linux::broker::NativeUi,
    {
        crate::claude_service::pinned::open_hosted_shared(
            Arc::clone(&self.instance), request, account, session, Arc::clone(&self.credentials),
            clock, launcher, painter, authority, observer, ui, revision,
        ).await
    }
}
fn configuration_valid(installation: Hash, witness: &str, vault: &str, confirmed: bool) -> bool {
    confirmed
        && installation != [0; 32]
        && !witness.trim().is_empty()
        && !vault.trim().is_empty()
        && witness != vault
}
/// Explicit daemon entrypoint. Startup commands change startup journals.
/// Serve retains the same lease and exposes only read-only metadata.
/// Never accept credentials or provider secrets here.
pub const CLI_HELP: &str = "\nLinux product credential startup (opt-in, offline exclusive lease):\n  ai-daemon product-credentials reopen <dir> <installation-hex> <witness-collection> <vault-collection> --reviewed-boundary\n  ai-daemon product-credentials provision <dir> <installation-hex> <witness-collection> <vault-collection> --reviewed-boundary\n  ai-daemon product-credentials serve <dir> <installation-hex> <witness-collection> <vault-collection> --reviewed-boundary\n  ai-daemon product-credentials status <dir>\n  ai-daemon product-credentials recover-socket <dir> --confirm (offline only)\n  ai-daemon product-credentials accounts <dir> [<after-id> <after-epoch>]\n  ai-daemon product-credentials current-accounts <dir> [<after-id>]\n  ai-daemon product-credentials claude-diagnostic <dir> <profile-id> (read-only, explicitly published sample)\n  ai-daemon product-credentials claude-profiles <dir> [<after-profile-id>] (native metadata only)\n  Startup requires fresh controlling-terminal confirmation. Serve keeps the broker suspended and publishes read-only IPC until SIGINT/SIGTERM. Status/accounts do not reopen the database.\n";
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StartupAction {
    Reopen,
    Provision,
    Serve,
}
fn installation_hex(raw: &str) -> Option<Hash> {
    if raw.len() != 64
        || !raw
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    let mut result = [0; 32];
    for (i, pair) in raw.as_bytes().chunks_exact(2).enumerate() {
        let text = std::str::from_utf8(pair).ok()?;
        result[i] = u8::from_str_radix(text, 16).ok()?;
    }
    (result != [0; 32]).then_some(result)
}
fn collection_path(raw: &str) -> bool {
    raw.strip_prefix("/org/freedesktop/secrets/collection/")
        .is_some_and(|id| {
            !id.is_empty()
                && id.len() <= 160
                && id != "session"
                && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
}
fn cli_error() -> std::io::Error {
    std::io::Error::other("product credential startup refused")
}
pub async fn run_cli(args: &[std::ffi::OsString]) -> Result<bool, std::io::Error> {
    if !args.first().is_some_and(|a| a == "product-credentials") {
        return Ok(false);
    }
    if args.len() == 2 && args[1] == "--help" {
        print!("{CLI_HELP}");
        #[cfg(feature="claude-native-linux-lab")]
        print!("{}",claude::NATIVE_CLI_HELP);
        return Ok(true);
    }
    if args.get(1).is_some_and(|a| a == "recover-socket") {
        let [_, _, dir, confirm] = args else {
            return Err(cli_error());
        };
        if confirm != "--confirm" {
            return Err(cli_error());
        }
        let dir = linux::checked_directory(Path::new(dir)).map_err(|_| cli_error())?;
        let instance = Instance::open(&dir).await.map_err(|_| cli_error())?;
        let uid = linux::local_uid().map_err(|_| cli_error())?;
        if instance
            .local_owner_id(uid)
            .await
            .map_err(|_| cli_error())?
            .is_none()
        {
            return Err(cli_error());
        }
        let removed = linux::remove_abandoned_product_credentials_socket(&dir)
            .await
            .map_err(|_| cli_error())?;
        instance.close().await;
        println!("credential_inventory_socket_removed={removed}");
        return Ok(true);
    }
    if args
        .get(1)
        .is_some_and(|a| a == "status" || a == "accounts" || a == "current-accounts" || a=="claude-diagnostic" || a=="claude-profiles")
    {
        return inventory_cli(args).await;
    }
    // Native maintenance extends this exact reviewed credential startup,
    // never a second broker or a concurrent database owner.
    #[cfg(feature="claude-native-linux-lab")]
    let native_action=if args.get(1).is_some_and(|a|a=="claude-native"){
        Some(claude::NativeCli::parse(args.get(7..).ok_or_else(cli_error)?).ok_or_else(cli_error)?)
    }else{None};
    #[cfg(feature="claude-native-linux-lab")]
    let args=if native_action.is_some(){&args[..7]}else{args};
    let [_, action, dir, installation, witness, vault, confirmation] = args else {
        return Err(cli_error());
    };
    let action = match action.to_str() {
        #[cfg(feature="claude-native-linux-lab")]
        Some("claude-native")=>StartupAction::Reopen,
        Some("reopen") => StartupAction::Reopen,
        Some("provision") => StartupAction::Provision,
        Some("serve") => StartupAction::Serve,
        _ => return Err(cli_error()),
    };
    if confirmation != "--reviewed-boundary" {
        return Err(cli_error());
    }
    let installation_text = installation.to_str().ok_or_else(cli_error)?;
    let installation = installation_hex(installation_text).ok_or_else(cli_error)?;
    let witness = witness
        .to_str()
        .filter(|s| collection_path(s))
        .ok_or_else(cli_error)?;
    let vault = vault
        .to_str()
        .filter(|s| collection_path(s))
        .ok_or_else(cli_error)?;
    if witness == vault {
        return Err(cli_error());
    }
    let dir = ai_ipc::linux::checked_directory(Path::new(dir)).map_err(|_| cli_error())?;
    // Escape the displayed local path; an operator-visible confirmation must
    // not include terminal control sequences from filesystem names.
    let description = format!(
        "Credential authority {:?}\nDirectory: {:?}\nInstallation: {}\nWitness: {}\nVault: {}\nConfirm that the installation identity is stable outside app backups, both collections are private, persistent and excluded from backup/sync. This changes startup journals and leaves the broker suspended.",
        action, dir, installation_text, witness, vault
    );
    // Register before the startup effect so termination during confirmation
    // or a durable reopen is observed before the endpoint is published.
    let mut signals = if action == StartupAction::Serve {
        Some(ServiceSignals::register()?)
    } else {
        None
    };
    let mut terminal = crate::provider_auth_launcher::Terminal::open().map_err(|_| cli_error())?;
    if !terminal
        .challenge(&description, std::time::Duration::from_secs(20))
        .await
        .map_err(|_| cli_error())?
    {
        return Err(cli_error());
    }
    if let Some(signals) = signals.as_mut() {
        if signals.pending().await {
            return Err(cli_error());
        }
    }
    let mut owner = match action {
        StartupAction::Reopen | StartupAction::Serve => {
            ProductCredentials::reopen(&dir, installation, witness, vault, true).await
        }
        StartupAction::Provision => {
            ProductCredentials::provision(&dir, installation, witness, vault, true, true).await
        }
    }
    .map_err(|_| cli_error())?;
    let status = owner.summary();
    if status.available {
        return Err(cli_error());
    }
    // No raw recovery plan, vault locator, installation or provider identity
    // is printed. Recovery stays pending for an independent trusted host.
    println!(
        "credential_startup={:?} recovery_required={} available=false dispatch_held={}",
        action,
        status.recovery_required,
        status
            .dispatch_held
            .map_or("unknown", |v| if v { "true" } else { "false" })
    );
    #[cfg(feature="claude-native-linux-lab")]
    if let Some(native_action)=native_action{
        claude::run_native_cli(owner,native_action,&mut terminal).await?;
        return Ok(true);
    }
    if let Some(signals) = signals.as_mut() {
        serve_inventory(&mut owner, &dir, signals).await?;
    }
    Ok(true)
}
use ai_ipc::{control::ControlError, linux, product_credentials as wire};
struct ServiceSignals {
    interrupt: tokio::signal::unix::Signal,
    terminate: tokio::signal::unix::Signal,
}
impl ServiceSignals {
    fn register() -> Result<Self, std::io::Error> {
        use tokio::signal::unix::{SignalKind, signal};
        Ok(Self {
            interrupt: signal(SignalKind::interrupt())?,
            terminate: signal(SignalKind::terminate())?,
        })
    }
    async fn wait(&mut self) {
        tokio::select! {_=self.interrupt.recv()=>{},_=self.terminate.recv()=>{}}
    }
    async fn pending(&mut self) -> bool {
        tokio::select! {biased;_=self.wait()=>true,_=std::future::ready(())=>false}
    }
}
/// Bounded, read-only exchange driven by the existing product supervisor.
/// A published turn still needs explicit physical checkpoint/retirement.
pub enum CodexTurnEnd{
    Published{history:crate::codex_provider::ImportedHistory,inventory_fault:bool},
    ReviewDeclined{inventory_fault:bool},
    Stopped{exit:ai_provider_gateway::lifecycle::process::DirectExit,inventory_fault:bool},
}
#[derive(Debug)]
pub struct CodexSupervisorFailure{
    pub cause:Option<crate::codex_provider::runtime_host::HostError>,
    pub broker:Option<Error>,
    pub physical:Option<Result<ai_provider_gateway::lifecycle::process::DirectExit,crate::codex_provider::runtime_host::HostError>>,
    pub stop_requested:bool,
    pub inventory_fault:bool,
}
impl CodexSupervisorFailure{
    fn not_claimed(cause:crate::codex_provider::runtime_host::HostError)->Self{
        Self{cause:Some(cause),broker:None,physical:None,stop_requested:false,inventory_fault:false}
    }
}
pub struct CredentialInventory{
    instance:Arc<Instance>,
    listener:linux::Listener,
}
impl CredentialInventory{
    pub async fn serve_once(&self,owner:&ProductCredentials)->Result<bool,ai_ipc::control::ControlError>{
        if !Arc::ptr_eq(&self.instance,&owner.instance){return Err(ControlError::Identity);}
        self.serve_summary(owner.summary()).await
    }
    #[cfg(feature="claude-native-linux-lab")]
    pub async fn serve_shared_once(&self,owner:&SharedProductCredentials)->Result<bool,ControlError>{
        if !Arc::ptr_eq(&self.instance,&owner.instance){return Err(ControlError::Identity);}
        let summary={
            let broker=owner.credentials.try_lock().map_err(|_|ControlError::Unavailable)?;
            Summary{recovery_required:false,available:broker.available(),dispatch_held:Some(broker.dispatch_held())}
        };
        // Do not hold the shared broker during read-only SQLite or peer I/O.
        self.serve_summary(summary).await
    }
    async fn serve_summary(&self,summary:Summary)->Result<bool,ControlError>{
        self.serve_with(|uid,request|inventory_reply(&self.instance,summary,uid,request)).await
    }
    async fn serve_with<F,Fut>(&self,handler:F)->Result<bool,ControlError>
    where F:FnOnce(u32,wire::Request)->Fut,Fut:std::future::Future<Output=wire::Reply>{
        let peer=match tokio::time::timeout(std::time::Duration::from_millis(5),self.listener.accept()).await{
            Err(_)=>return Ok(false),Ok(Err(e))=>return Err(e),Ok(Ok(peer))=>peer,
        };
        match tokio::time::timeout(std::time::Duration::from_millis(100),
            linux::product_credentials_session(peer,handler)).await{
            Err(_)=>Ok(false),Ok(Err(e))=>Err(e),Ok(Ok(()))=>Ok(true),
        }
    }
}
async fn inventory_reply(
    db: &Instance,
    summary: Summary,
    uid: u32,
    request: wire::Request,
) -> wire::Reply {
    let mut reply = wire::Reply {
        version: wire::VERSION,
        sequence: request.sequence,
        state: wire::State::Unavailable as i32,
        ..Default::default()
    };
    if linux::local_uid().ok() != Some(uid) {
        return reply;
    }
    let state = if summary.recovery_required {
        wire::State::Recovery
    } else if summary.available {
        if summary.dispatch_held!=Some(false){return reply;}
        wire::State::Ready
    } else {
        wire::State::Suspended
    };
    match wire::validate_request(&request) {
        Ok(wire::Operation::Status) => {}
        #[cfg(feature="claude-native-linux-lab")]
        Ok(wire::Operation::ClaudeProfiles)=>{
            if state!=wire::State::Suspended||summary.dispatch_held!=Some(false){return reply;}
            let Ok((rows,more))=claude::native_profile_page(db,uid,&request.after_id).await else{return reply;};
            reply.claude_profiles=rows;
            reply.more=more;
        }
        Ok(op @ (wire::Operation::Accounts | wire::Operation::CurrentAccounts)) => {
            let cursor = (!request.after_id.is_empty()).then_some(ProviderAccountKey {
                id: request.after_id.clone(),
                epoch: request.after_epoch,
            });
            let page = if op == wire::Operation::CurrentAccounts {
                db.list_current_provider_accounts(uid,None,(!request.after_id.is_empty()).then_some(request.after_id.as_str()),wire::PAGE_LIMIT).await
            } else {db.list_provider_accounts(uid,cursor.as_ref(),wire::PAGE_LIMIT).await};
            let Ok(page) = page else {
                return reply;
            };
            reply.more = page.next.is_some();
            reply.accounts = page
                .records
                .into_iter()
                .map(|r| wire::Account {
                    id: r.key.id,
                    epoch: r.key.epoch,
                    provider: r.provider.as_str().into(),
                    billing: match r.billing {
                        ai_persistence::BillingKind::Subscription => "subscription",
                        ai_persistence::BillingKind::Local => "local",
                        ai_persistence::BillingKind::Api => "api",
                    }
                    .into(),
                    bound_ms: r.bound_ms,
                    revoked_ms: r.revoked_ms,
                })
                .collect();
        }
        _ => return reply,
    }
    reply.state = state as i32;
    reply
}
/// Only metadata reads may be cancelled by shutdown. Journal maintenance
/// runs outside select, so a signal cannot interrupt its durable writes.
/// No spawned/unbounded task, no auto-enable, no retry after anchor failure.
async fn serve_inventory(
    owner: &mut ProductCredentials,
    dir: &Path,
    signals: &mut ServiceSignals,
) -> Result<(), std::io::Error> {
    // All exits, including pre-bind failures and early termination, pass
    // through the shutdown fence. The listener is scoped to the admission
    // future and is dropped before that fence runs.
    let result=async{
        if signals.pending().await{return Ok(());}
        owner.maintain_once().await.map_err(|_|cli_error())?;
        if signals.pending().await{return Ok(());}
        let listener=linux::Listener::bind_product_credentials(dir).map_err(|_|cli_error())?;
        println!("product_credentials_ready=true authentication_enabled=false");
        let mut next=tokio::time::Instant::now()+std::time::Duration::from_secs(1);
        loop{
            if signals.pending().await{break;}
            if tokio::time::Instant::now()>=next{
                owner.maintain_once().await.map_err(|_|cli_error())?;
                next=tokio::time::Instant::now()+std::time::Duration::from_secs(1);
                continue;
            }
            tokio::select!{
                biased;
                _=signals.wait()=>break,
                _=tokio::time::sleep_until(next)=>{},
                peer=listener.accept()=>{
                    match peer{
                        Ok(peer)=>{
                            // A single slow peer is bounded by the earlier
                            // maintenance deadline and transport deadline.
                            let stopped=tokio::select!{
                                biased;
                                _=signals.wait()=>true,
                                _=tokio::time::sleep_until(next)=>false,
                                _=linux::product_credentials_session(peer,|uid,request|inventory_reply(&owner.instance,owner.summary(),uid,request))=>false,
                            };
                            if stopped{break;}
                        }
                        Err(ControlError::Identity)=>{},
                        Err(_)=>return Err(cli_error()),
                    }
                }
            }
        }
        Ok(())
    }.await;
    // Remove endpoint before shutdown fencing. Recovery owner is already
    // suspended and must not reconcile without separate physical evidence.
    let stopped = if owner.recovery_required() {
        Ok(())
    } else {
        owner.suspend().await.map_err(|_| cli_error())
    };
    result.and(stopped)
}
async fn inventory_cli(args: &[std::ffi::OsString]) -> Result<bool, std::io::Error> {
    if let [_,cmd,dir,id]=args{
        if cmd=="claude-diagnostic"{
            let id=id.to_str().ok_or_else(cli_error)?;
            let snapshot=linux::product_claude_diagnostic_request(Path::new(dir),id,1)
                .await.map_err(|_|cli_error())?;
            let report=snapshot.current(id).ok_or_else(cli_error)?;
            println!("profile={} reported_login={} reported_plan={} identity_present={} expiry_present={} authorization=unverified",
                report.profile_id.escape_default(),report.login,report.plan,report.identity_present,report.expiry_present);
            return Ok(true);
        }
    }
    let native=match args{
        [_,cmd,dir] if cmd=="claude-profiles"=>Some((dir,"")),
        [_,cmd,dir,id] if cmd=="claude-profiles"=>Some((dir,id.to_str().ok_or_else(cli_error)?)),
        _=>None,
    };
    if let Some((dir,after))=native{
        let page=linux::product_claude_profiles_request(Path::new(dir),after,1)
            .await.map_err(|_|cli_error())?;
        println!("native_profiles_only=true authorization=unverified");
        for row in page.profiles(){
            println!("profile={} paths_available={} private_paths_ready={}",
                row.profile_id.escape_default(),row.paths_available,row.private_paths_ready);
        }
        if let Some(cursor)=page.next_after(){println!("next_profile={}",cursor.escape_default());}
        return Ok(true);
    }
    let (dir, operation, after_id, after_epoch) = match args {
        [_, cmd, dir] if cmd == "status" => (dir, wire::Operation::Status, String::new(), 0),
        [_, cmd, dir] if cmd == "accounts" => (dir, wire::Operation::Accounts, String::new(), 0),
        [_, cmd, dir] if cmd == "current-accounts" => (dir, wire::Operation::CurrentAccounts, String::new(), 0),
        [_, cmd, dir, id] if cmd == "current-accounts" => (dir, wire::Operation::CurrentAccounts, id.to_str().ok_or_else(cli_error)?.to_owned(), 0),
        [_, cmd, dir, id, epoch] if cmd == "accounts" => (
            dir,
            wire::Operation::Accounts,
            id.to_str().ok_or_else(cli_error)?.to_owned(),
            epoch
                .to_str()
                .ok_or_else(cli_error)?
                .parse::<u64>()
                .map_err(|_| cli_error())?,
        ),
        _ => return Err(cli_error()),
    };
    let request = wire::Request {
        version: wire::VERSION,
        sequence: 1,
        operation: operation as i32,
        after_id,
        after_epoch,
    };
    let reply = linux::product_credentials_request(Path::new(dir), request)
        .await
        .map_err(|_| cli_error())?;
    let state = wire::State::try_from(reply.state).map_err(|_| cli_error())?;
    if state == wire::State::Unavailable {
        return Err(cli_error());
    }
    println!("credential_state={state:?} authentication_enabled={} native_login_verified=false",state==wire::State::Ready);
    for account in &reply.accounts {
        println!(
            "account={} epoch={} provider={} billing={} bound_ms={} revoked_ms={}",
            account.id,
            account.epoch,
            account.provider,
            account.billing,
            account.bound_ms,
            account
                .revoked_ms
                .map_or_else(|| "none".into(), |v| v.to_string())
        );
    }
    if reply.more {
        let last = reply.accounts.last().ok_or_else(cli_error)?;
        if operation==wire::Operation::CurrentAccounts {println!("next_account={}",last.id);}
        else {println!("next_account={} next_epoch={}", last.id, last.epoch);}
    }
    Ok(true)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cli_identifiers_are_canonical_and_nonzero() {
        assert_eq!(installation_hex(&"01".repeat(32)), Some([1; 32]));
        assert!(installation_hex(&"00".repeat(32)).is_none());
        assert!(installation_hex(&"AA".repeat(32)).is_none());
        assert!(installation_hex("123").is_none());
        assert!(collection_path(
            "/org/freedesktop/secrets/collection/rustollama"
        ));
        for bad in [
            "default",
            "/org/freedesktop/secrets/collection/session",
            "/org/freedesktop/secrets/collection/a/b",
            "/org/freedesktop/secrets/collection/a\n",
        ] {
            assert!(!collection_path(bad));
        }
    }
    #[test]
    fn refuses_implicit_or_shared_collection_boundary() {
        assert!(!configuration_valid([0; 32], "w", "v", true));
        assert!(!configuration_valid([1; 32], "same", "same", true));
        assert!(!configuration_valid([1; 32], " ", "v", true));
        assert!(!configuration_valid([1; 32], "w", "v", false));
        assert!(configuration_valid([1; 32], "w", "v", true));
    }
}
