//! Foreground product composition for one explicitly selected native Claude
//! session. The actual launcher, native UI and authority remain independent.
//! No unofficial authentication, automated terminal injection or API fallback.
use super::{SharedProductCredentials,CredentialInventory,Error,LeasedStore,LinuxStore};
use crate::{claude_observations,claude_runtime,claude_service::pinned,provider_auth_launcher::Terminal};
use ai_domain::SessionId;
use ai_persistence::ProviderAccountKey;
use ai_provider_gateway::claude::manual::{
    authorization,config_review,
    linux_platform::AtomicLauncher,
    live_surface::{SessionClock,local_panel::Painter},
    dispatch::control::wire::worker::linux::broker::{NativeUi,Revocation},
};
use std::future::Future;

type Store=LeasedStore<LinuxStore>;
type Hosted<L,V,A,U>=pinned::HostedPinnedService<L,V,A,U,Store>;
type Registered<L,V,A,U>=pinned::RegisteredPinnedService<L,V,A,U,Store>;
type Revoker<U>=Revocation<SessionClock,U>;

/// Keep the revoker paired with the exact native host returned from open;
/// a caller cannot accidentally stop the physical UI of another account.
pub struct ProductClaude<L:AtomicLauncher,V:Painter,A:authorization::Authority,U:NativeUi>{
    host:Hosted<L,V,A,U>,
    revocation:Revoker<U>,
    ended:bool,
    feed_issued:bool,
    ui_revoked:bool,
}
/// One-use, same-product handoff after proven native release. This is
/// not a login grant, a credential transfer or permission to resume text.
/// Keeping these references also prevents exclusive broker reclamation
/// while the handoff is pending.
pub struct ReleasedClaude{
    instance:std::sync::Arc<ai_persistence::Instance>,
    credentials:crate::claude_service::SharedCredentials<Store>,
    previous_session:SessionId,
    previous_account:String,
    previous_conversation:ai_domain::ConversationId,
}
impl ReleasedClaude{
    pub fn previous_session(&self)->&SessionId{&self.previous_session}
    pub fn previous_account(&self)->&str{&self.previous_account}
    pub fn previous_conversation(&self)->&ai_domain::ConversationId{&self.previous_conversation}
    fn permits(&self,owner:&SharedProductCredentials,account:&ProviderAccountKey,session:&SessionId)->bool{
        std::sync::Arc::ptr_eq(&self.instance,&owner.instance)
            &&std::sync::Arc::ptr_eq(&self.credentials,&owner.credentials)
            &&account.epoch==1&&account.id!=self.previous_account
            &&session!=&self.previous_session
    }
}
/// Refusal retains the original owner. If the underlying close refuses,
/// preserve the exact registered service and revoker for reconciliation.
pub enum ClaudeReleaseError<L:AtomicLauncher,V:Painter,A:authorization::Authority,U:NativeUi>{
    Retained{owner:ProductClaude<L,V,A,U>,error:claude_runtime::Error},
    Close{owner:Registered<L,V,A,U>,revocation:Revoker<U>},
}
#[derive(Debug)]
pub struct ClaudeEnd{
    pub service:Result<(),claude_runtime::RunFailure>,
    pub broker_fault:Option<Error>,
    pub revocation_fault:Option<claude_service_error::BrokerError>,
    pub inventory_fault:bool,
    pub quiescent:bool,
}
// Reuse the daemon's typed error rather than publishing raw terminal data.
mod claude_service_error{
    pub type BrokerError=crate::claude_service::Error;
}
impl SharedProductCredentials{
    /// Same owner, same registered account and canonical session. A bind
    /// failure retains the original owner/revocation pair for cleanup.
    #[allow(clippy::too_many_arguments)]
    pub async fn open_supervised_claude<L:AtomicLauncher,V:Painter,A:authorization::Authority,U:NativeUi>(
        &self,request:pinned::NativeRequest,account:&ProviderAccountKey,session:&SessionId,
        clock:SessionClock,launcher:L,painter:V,authority:A,
        observer:Box<dyn config_review::Observer>,ui:U,revision:u64,
    )->Result<ProductClaude<L,V,A,U>,pinned::HostedOpenError<Registered<L,V,A,U>,Revoker<U>>>{
        let (host,revocation)=self.open_claude(request,account,session,clock,launcher,painter,
            authority,observer,ui,revision).await?;
        Ok(ProductClaude{host,revocation,ended:false,feed_issued:false,ui_revoked:false})
    }
    /// Explicit second account selection after a released owner. Consume
    /// the handoff even on refusal; no automatic retry or prompt transfer.
    /// The normal registered open rechecks F01/F18 and native authority.
    #[allow(clippy::too_many_arguments)]
    pub async fn open_next_claude<L:AtomicLauncher,V:Painter,A:authorization::Authority,U:NativeUi>(
        &self,released:ReleasedClaude,request:pinned::NativeRequest,account:&ProviderAccountKey,
        session:&SessionId,clock:SessionClock,launcher:L,painter:V,authority:A,
        observer:Box<dyn config_review::Observer>,ui:U,
    )->Result<ProductClaude<L,V,A,U>,pinned::HostedOpenError<Registered<L,V,A,U>,Revoker<U>>>{
        let denied=||pinned::HostedOpenError::Open(crate::claude_service::Error::Canonical(
            crate::claude_accounts::Error::Review));
        if !released.permits(self,account,session)||account.id!=request.session.account.as_str(){
            return Err(denied());
        }
        // Random lifetime revision; no reuse of the previous UI controls.
        let mut bytes=[0u8;8];
        getrandom::fill(&mut bytes).map_err(|_|denied())?;
        let revision=(u64::from_le_bytes(bytes)>>1).max(1);
        self.maintain_once().await.map_err(|_|denied())?;
        self.open_supervised_claude(request,account,session,clock,launcher,painter,
            authority,observer,ui,revision).await
    }
}
impl<L:AtomicLauncher,V:Painter,A:authorization::Authority,U:NativeUi> ProductClaude<L,V,A,U>{
    /// Issue one local observation publisher/receiver pair for this exact
    /// registered owner before the foreground loop starts. The trusted
    /// native reviewer retains the publisher; supervise consumes the feed.
    /// No account transfer, automated native read or external IPC.
    pub fn review_feed(&mut self)->Result<(claude_observations::ReviewPublisher,claude_observations::ReviewFeed),claude_runtime::Error>{
        if self.ended||self.feed_issued{return Err(claude_runtime::Error::Denied);}
        let pair=self.host.review_feed()?;
        self.feed_issued=true;
        Ok(pair)
    }
    /// Do not hold the broker mutex across the native terminal, observation
    /// or input lifetime. The registered service itself rechecks the exact
    /// F01/F18 account/session on each tick and physical gesture.
    pub async fn supervise(
        &mut self,owner:&SharedProductCredentials,inventory:Option<&CredentialInventory>,
        source:&mut impl claude_observations::Observer,terminal:&mut Terminal,stop:impl Future<Output=()>,
    )->Result<ClaudeEnd,Error>{
        if self.ended||!self.host.same_product(&owner.instance,&owner.credentials){
            return Err(Error::Denied);
        }
        self.ended=true;
        let mut broker_fault=None;
        let mut revocation_fault=None;
        let mut inventory_fault=false;
        let revoker=&self.revocation;
        let service=self.host.run_until_terminal_guarded(source,terminal,stop,
            async ||{
                if let Err(e)=owner.maintain_once().await{
                    broker_fault=Some(e);
                    return Err(claude_runtime::Error::Denied);
                }
                if let Some(inventory)=inventory{
                    if inventory.serve_shared_once(owner).await.is_err(){inventory_fault=true;}
                }
                Ok(())
            },||{
                revocation_fault=revoker.revoke().err().map(crate::claude_service::Error::Broker);
            }).await;
        self.ui_revoked=revocation_fault.is_none();
        // On failed supervision/cleanup, fence the same shared broker.
        // Do not infer native release from the broker fence.
        if service.is_err()||revocation_fault.is_some()||!self.host.quiescent(){
            if let Err(e)=owner.suspend().await{
                if broker_fault.is_none(){broker_fault=Some(e);}
            }
        }
        Ok(ClaudeEnd{service,broker_fault,revocation_fault,inventory_fault,quiescent:self.host.quiescent()})
    }
    /// Explicit shutdown of this owner, also before the supervisor starts.
    /// Revocation/stop/drain are independently attempted; a failed step
    /// leaves the original owner available to the caller for recovery.
    pub async fn stop_owned(&mut self,owner:&SharedProductCredentials,confirmed:bool)
        ->Result<ClaudeEnd,Error>{
        if !confirmed||!self.host.same_product(&owner.instance,&owner.credentials){
            return Err(Error::Denied);
        }
        self.ended=true;
        let revocation_fault=self.revocation.revoke().err().map(crate::claude_service::Error::Broker);
        self.ui_revoked=revocation_fault.is_none();
        let cleanup=self.host.drain().await.err();
        let service=if cleanup.is_some(){Err(claude_runtime::RunFailure{cause:None,cleanup})}else{Ok(())};
        let broker_fault=if service.is_err()||revocation_fault.is_some()||!self.host.quiescent(){
            owner.suspend().await.err()
        }else{None};
        Ok(ClaudeEnd{service,broker_fault,revocation_fault,inventory_fault:false,quiescent:self.host.quiescent()})
    }
    /// Explicit local account revocation, not provider-side logout. This
    /// uses the existing registered F01/F18 operation, then always drains.
    pub async fn revoke_owned_account(&mut self,owner:&SharedProductCredentials,confirmed:bool)
        ->Result<ClaudeEnd,Error>{
        if !confirmed||!self.host.same_product(&owner.instance,&owner.credentials){
            return Err(Error::Denied);
        }
        self.ended=true;
        let revocation_fault=self.revocation.revoke().err().map(crate::claude_service::Error::Broker);
        self.ui_revoked=revocation_fault.is_none();
        let cause=self.host.revoke_and_stop(true).await.err();
        let cleanup=self.host.drain().await.err();
        let service=if cause.is_some()||cleanup.is_some(){
            Err(claude_runtime::RunFailure{cause,cleanup})
        }else{Ok(())};
        let broker_fault=if service.is_err()||revocation_fault.is_some()||!self.host.quiescent(){
            owner.suspend().await.err()
        }else{None};
        Ok(ClaudeEnd{service,broker_fault,revocation_fault,inventory_fault:false,quiescent:self.host.quiescent()})
    }
    /// Release the old owner before selecting a different account. No
    /// implicit cross-account native history or context reuse.
    pub async fn release_for_switch(mut self,owner:&SharedProductCredentials,confirmed:bool)
        ->Result<ReleasedClaude,ClaudeReleaseError<L,V,A,U>>{
        if !confirmed||!self.ended||!self.host.quiescent()
            ||!self.host.same_product(&owner.instance,&owner.credentials){
            return Err(ClaudeReleaseError::Retained{owner:self,error:claude_runtime::Error::Denied});
        }
        if !self.ui_revoked{
            if let Err(e)=self.revocation.revoke(){
                return Err(ClaudeReleaseError::Retained{owner:self,
                    error:claude_runtime::Error::Service(crate::claude_service::Error::Broker(e))});
            }
            self.ui_revoked=true;
        }
        let (session,account,conversation)=self.host.registered_identity();
        let released=ReleasedClaude{instance:owner.instance.clone(),credentials:owner.credentials.clone(),
            previous_session:session.clone(),previous_account:account.into(),previous_conversation:conversation.clone()};
        let Self{host,revocation,..}=self;
        match host.close().await{
            Ok(())=>Ok(released),
            Err(owner)=>Err(ClaudeReleaseError::Close{owner,revocation}),
        }
    }
    /// The caller retains this owner even when shutdown failed. Physical
    /// reconciliation remains explicit and independent of account validity.
    pub fn recover(&mut self)->Result<(),claude_runtime::Error>{
        if !self.ended{return Err(claude_runtime::Error::Denied);}
        self.host.recover()
    }
    /// Release only through the existing quiescence check; on failure the
    /// caller receives the original native owner and paired revocation.
    pub async fn close(mut self)->Result<(),(Registered<L,V,A,U>,Revoker<U>)>{
        // Even callers which bypass supervise must retire the local UI
        // principal before releasing the underlying registered owner.
        if !self.ui_revoked&&self.revocation.revoke().is_err(){
            let Self{host,revocation,..}=self;
            let mut owner=host.into_owner();
            let _=owner.stop_admission();
            return Err((owner,revocation));
        }
        self.ui_revoked=true;
        let Self{host,revocation,..}=self;
        match host.close().await{
            Ok(())=>Ok(()),Err(owner)=>Err((owner,revocation)),
        }
    }
}
