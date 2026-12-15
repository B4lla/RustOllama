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
        Ok(ProductClaude{host,revocation,ended:false,feed_issued:false})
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
        Ok(ClaudeEnd{service,broker_fault,revocation_fault,inventory_fault,quiescent:self.host.quiescent()})
    }
    /// The caller retains this owner even when shutdown failed. Physical
    /// reconciliation remains explicit and independent of account validity.
    pub fn recover(&mut self)->Result<(),claude_runtime::Error>{
        if !self.ended{return Err(claude_runtime::Error::Denied);}
        self.host.recover()
    }
    /// Release only through the existing quiescence check; on failure the
    /// caller receives the original native owner and paired revocation.
    pub async fn close(self)->Result<(),(Registered<L,V,A,U>,Revoker<U>)>{
        let Self{host,revocation,..}=self;
        match host.close().await{
            Ok(())=>Ok(()),Err(owner)=>Err((owner,revocation)),
        }
    }
}
