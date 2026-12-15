//! Windows local human-only service composition. No default provider,
//! native platform, consent UI, durability barrier or auto-start.
use ai_persistence::{Instance,StoreError};
use ai_provider_gateway::{AccountId,AccountKey,ProviderId,Scope,claude::manual::{
    EpochId,authorization::{self,AuthorizedHost},config_review,
    dispatch::{self,control::{self,Control,wire::{self,worker::{self,Worker,
        windows::{self,Security,Endpoint}}}}},
    host::{Platform,PreparedHost},
    native::catalog::{self,ProfileStatus,windows::{Access,WindowsCatalog,ManagedInventory,
        principal::Principal,secure_pipe::PipeName}},observed::ObservedHost,
}};
use std::{future::Future,path::{Path,PathBuf},time::Duration};
use tokio::time::{Instant,MissedTickBehavior,interval};

const TICK:Duration=Duration::from_millis(20);
const DRAIN_LIMIT:Duration=Duration::from_secs(10);

/// Move an owner only after its synchronous readiness gate. In particular,
/// constructing/dropping a borrowed async close future must not consume an
/// active service before it has even been polled.
fn take_ready<T,E>(slot:&mut Option<T>,gate:impl FnOnce(&T)->Result<(),E>,missing:impl Fn()->E)->Result<T,E>{
    let owner=slot.as_ref().ok_or_else(&missing)?;
    gate(owner)?;
    slot.take().ok_or_else(missing)
}
type NativeHost<P,A>=AuthorizedHost<ObservedHost<PreparedHost<P>>,A>;

#[derive(Debug)]
pub enum Error{
    Directory,Owner,Store(StoreError),
    Catalog(catalog::Error),Dispatch(dispatch::Error),Control(control::Error),
    Endpoint(windows::Error),Broker(wire::Error),Clock,Unresolved,InvalidSwitch,
}
/// Parameters supplied by trusted application code after explicit account
/// selection. No network request decoder or caller-supplied identity grant.
#[derive(Clone)]
pub struct Request{
    pub account:AccountId,pub scope:Scope,pub epoch:EpochId,
}
impl Request{
    fn switch_to(&self,account:AccountId,epoch:EpochId)->Result<Self,Error>{
        if account==self.account||epoch==self.epoch{return Err(Error::InvalidSwitch);}
        Ok(Self{account,scope:self.scope.clone(),epoch})
    }
}
/// Single-use local handoff, issued only after the previous endpoint and
/// instance have been closed. It carries no authorization or native session.
#[must_use]
pub struct SwitchReady{dir:PathBuf,request:Request}
impl SwitchReady{
    pub fn account(&self)->&AccountId{&self.request.account}
    /// Fresh provider authority, broker, observer and platform are required.
    /// No implicit fallback if the selected account fails authentication.
    pub async fn open<P:Platform,A:authorization::Authority,B:wire::Authority,C:Security>(
        self,platform:P,authority:A,observer:Box<dyn config_review::Observer>,broker:B,admission:C,
        access:impl Access+Send+'static)
        ->Result<Service<P,A,B,C>,Error>{
        Service::open(&self.dir,self.request,platform,authority,observer,broker,admission,access).await
    }
}
/// Owns both the SQLite instance lease and the journal lease (inside the
/// dispatcher). The endpoint is dropped before the instance. A caller must
/// retain this service when shutdown reports Unresolved, and continue
/// privileged cleanup. A drop is not a release proof.
pub struct Service<P:Platform,A:authorization::Authority,B:wire::Authority,C:Security>{
    endpoint:Endpoint<NativeHost<P,A>,B,C>,
    instance:Instance,
    dir:PathBuf,
    selected:Request,
    inventory:ManagedInventory,
    switch:Option<Request>,
    stopping:bool,
    next_inventory_check:Instant,
}
impl<P:Platform,A:authorization::Authority,B:wire::Authority,C:Security> Service<P,A,B,C>{
    /// Explicit activation; the caller must supply independently authenticated
    /// human admission/approval and physical native platform. The platform
    /// and broker must use the same monotonic time domain and bounded effects.
    /// No default, mock, or unauthenticated fallback can be constructed here.
    pub async fn open(dir:&Path,request:Request,platform:P,authority:A,
        observer:Box<dyn config_review::Observer>,broker:B,admission:C,
        mut access:impl Access+Send+'static)->Result<Self,Error>{
        // The private directory/catalog is SID-bound. SQLite provides the
        // exclusive instance lease, not a Linux UID mapping.
        let dir=std::fs::canonicalize(dir).map_err(|_|Error::Directory)?;
        let principal=Principal::current().map_err(|_|Error::Owner)?;
        let owner=principal.owner().clone();
        if owner!=request.scope.owner{return Err(Error::Owner);}
        WindowsCatalog::check_store_before_open(&dir,&mut access,&owner).map_err(Error::Catalog)?;
        let instance=Instance::open(&dir).await.map_err(Error::Store)?;
        principal.recheck().map_err(|_|Error::Owner)?;
        let key=AccountKey{owner,provider:ProviderId::parse("claude").map_err(|_|Error::Owner)?,
            account:request.account.clone()};
        let catalog=WindowsCatalog::open(&dir,access).map_err(Error::Catalog)?;
        let (selection,inventory)=catalog.select_managed(&key,&request.scope,authority,||Ok(platform.now_ms()))
            .map_err(Error::Catalog)?;
        let before=platform.now_ms();
        let dispatcher=selection.into_dispatcher(platform,observer,request.epoch.clone())
            .map_err(Error::Dispatch)?;
        let now=broker.now_ms().map_err(|_|Error::Clock)?;
        if now<before{return Err(Error::Clock);}
        let control=Control::new(dispatcher,request.epoch.clone(),now).map_err(Error::Control)?;
        let worker=Worker::new(control,broker);
        // No reachable pipe before trusted launcher requests the name.
        let endpoint=Endpoint::new(worker,admission);
        Ok(Self{endpoint,instance,dir,selected:request,inventory,switch:None,stopping:false,
            next_inventory_check:Instant::now()})
    }
    pub fn arm(&mut self)->Result<PipeName,Error>{
        if self.stopping{return Err(Error::Unresolved);}
        self.endpoint.arm().map_err(Error::Endpoint)
    }
    pub fn quiescent(&self)->bool{self.endpoint.quiescent()}
    pub fn stopping(&self)->bool{self.stopping}
    pub fn selected_account(&self)->&AccountId{&self.selected.account}
    /// Expected identity for the local UI's authenticated transport, not a credential.
    pub fn connection_binding(&self)->wire::ConnectionBinding{
        wire::ConnectionBinding::new(self.selected.scope.owner.clone(),self.selected.account.clone(),self.selected.epoch.clone())
    }
    /// Trusted local selector only; reports fresh directory availability, never login.
    pub fn profile_statuses(&self)->Vec<ProfileStatus>{self.inventory.status()}
    pub fn pending_account(&self)->Option<&AccountId>{
        self.switch.as_ref().map(|request|&request.account)
    }
    /// Trusted UI action only: select one explicit different account for the
    /// same scope and a fresh epoch. Retain the old owner even if stop fails.
    /// No credentials, grant, prompt or terminal state crosses this boundary.
    pub fn begin_account_switch(&mut self,account:AccountId,epoch:EpochId)->Result<(),Error>{
        if self.stopping||self.switch.is_some(){return Err(Error::InvalidSwitch);}
        let request=self.selected.switch_to(account,epoch)?;
        let key=AccountKey{owner:request.scope.owner.clone(),
            provider:ProviderId::parse("claude").map_err(|_|Error::Owner)?,
            account:request.account.clone()};
        // Reject unknown or unavailable targets before interrupting the
        // active service. Reopen still independently checks the catalog.
        self.inventory.check(&key).map_err(Error::Catalog)?;
        self.switch=Some(request);
        self.stop_admission()
    }
    /// Borrow the owner's slot until the synchronous quiescence check
    /// succeeds. Cancellation before polling or refusal retains the owner
    /// and pending target; cancellation during DB close can lose the
    /// handoff, but cannot abandon an active native process.
    pub async fn finish_account_switch(slot:&mut Option<Self>)->Result<SwitchReady,Error>{
        let mut service=take_ready(slot,|s|{
            if !s.stopping||!s.quiescent(){return Err(Error::Unresolved);}
            if s.switch.is_none(){return Err(Error::InvalidSwitch);}
            Ok(())
        },||Error::Unresolved)?;
        let Some(request)=service.switch.take() else{return Err(Error::InvalidSwitch);};
        let Self{endpoint,instance,dir,..}=service;
        drop(endpoint);
        instance.close().await;
        Ok(SwitchReady{dir,request})
    }
    /// Trusted local UI event only, not a daemon IPC or tool action.
    /// Broker authenticates the exact physical gesture and session.
    pub fn local_terminal(&mut self,key:&control::SessionKey,sequence:u64,
        action:ai_provider_gateway::claude::manual::live_surface::local_panel::LocalAction)
        ->Result<ai_provider_gateway::claude::manual::live_surface::local_panel::LocalResult,Error>{
        if self.stopping{return Err(Error::Unresolved);}
        self.endpoint.local_terminal(key,sequence,action).map_err(Error::Endpoint)
    }
    /// Poll one bounded unit of work. A socket or ownership error closes
    /// admission; cleanup can continue through the same retained service.
    pub fn tick(&mut self)->Result<worker::Progress,Error>{
        if !self.stopping&&Instant::now()>=self.next_inventory_check{
            let key=AccountKey{owner:self.selected.scope.owner.clone(),
                provider:ProviderId::parse("claude").map_err(|_|Error::Owner)?,
                account:self.selected.account.clone()};
            if let Err(e)=self.inventory.check(&key){
                let _=self.stop_admission();return Err(Error::Catalog(e));
            }
            self.next_inventory_check=Instant::now()+Duration::from_secs(1);
        }
        match self.endpoint.tick(){
            Ok(progress)=>Ok(progress),
            Err(error)=>{
                let _=self.stop_admission();
                Err(Error::Endpoint(error))
            }
        }
    }
    pub fn stop_admission(&mut self)->Result<(),Error>{
        self.stopping=true;
        self.endpoint.shutdown().map_err(Error::Endpoint)
    }
    /// Privileged host recovery, never a request exposed on the socket.
    /// No new account or session may be admitted after shutdown.
    pub fn recover(&mut self)->Result<(),Error>{
        if !self.stopping{return Err(Error::Unresolved);}
        self.endpoint.recover().map_err(Error::Endpoint)
    }
    /// Drive the actual socket and independent ownership polling until an
    /// external shutdown future resolves or an error occurs. Skip missed
    /// ticks rather than burst; a stalled caller cannot create a catch-up
    /// loop. Cancelling this borrowed future does not drop the service.
    pub async fn serve_until(&mut self,stop:impl Future<Output=()>)->Result<(),Error>{
        if self.stopping{return Err(Error::Unresolved);}
        tokio::pin!(stop);
        let mut ticks=interval(TICK);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop{
            tokio::select!{
                biased;
                _=&mut stop=>{
                    let stopped=self.stop_admission();
                    let drained=self.drain().await;
                    stopped?;
                    return drained;
                }
                _=ticks.tick()=>{
                    if let Err(error)=self.tick(){
                        let _=self.drain().await;
                        return Err(error);
                    }
                }
            }
        }
    }
    /// Bounded drain attempt. On timeout, keep leases and native ownership
    /// in self, report Unresolved and let the trusted host reconcile. A
    /// successful return means worker quiescence, not completion of a task.
    pub async fn drain(&mut self)->Result<(),Error>{
        if !self.stopping{return Err(Error::Unresolved);}
        let until=Instant::now()+DRAIN_LIMIT;
        let mut ticks=interval(TICK);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop{
            if self.quiescent(){return Ok(());}
            if Instant::now()>=until{return Err(Error::Unresolved);}
            tokio::select!{
                biased;
                _=tokio::time::sleep_until(until)=>return Err(Error::Unresolved),
                _=ticks.tick()=>{let _=self.endpoint.tick();}
            }
        }
    }
    /// Only release both leases after shutdown and proven native release.
    /// A borrowed slot preserves unresolved ownership on refusal or
    /// cancellation before the first poll.
    pub async fn close(slot:&mut Option<Self>)->Result<(),Error>{
        let service=take_ready(slot,|s|{
            if !s.stopping||!s.quiescent(){return Err(Error::Unresolved);}
            Ok(())
        },||Error::Unresolved)?;
        let Self{endpoint,instance,..}=service;
        drop(endpoint);
        instance.close().await;
        Ok(())
    }
}


/// Actual process-pinned broker composition with exact account/scope/epoch.
/// A native Platform, Access and NativeUi remain mandatory.
pub mod pinned{
    use super::*;
    use ai_provider_gateway::claude::manual::{ProcessRef,live_surface::SessionClock,
        dispatch::control::wire::worker::windows::broker::{self,Admit,Broker,NativeUi,Revocation}};
    pub type PinnedService<P,A,U> = Service<P,A,Broker<SessionClock,U>,Admit<SessionClock,U>>;
    pub struct NativeRequest{
        pub session:Request,pub ui_process:ProcessRef,pub ui_executable:PathBuf,
    }
    pub async fn open<P:Platform,A:authorization::Authority,U:NativeUi>(
        dir:&Path,request:NativeRequest,clock:SessionClock,platform:P,authority:A,
        observer:Box<dyn config_review::Observer>,ui:U,access:impl Access+Send+'static)
        ->Result<(PinnedService<P,A,U>,Revocation<SessionClock,U>),Error>{
        let account=AccountKey{owner:request.session.scope.owner.clone(),
            provider:ProviderId::parse("claude").map_err(|_|Error::Owner)?,
            account:request.session.account.clone()};
        let (admit,broker,revoke)=broker::bind(clock,ui,account,request.session.scope.clone(),
            request.session.epoch.clone(),request.ui_process,request.ui_executable).map_err(Error::Broker)?;
        let service=Service::open(dir,request.session,platform,authority,observer,broker,admit,access).await?;
        Ok((service,revoke))
    }
    pub fn begin_switch<P:Platform,A:authorization::Authority,U:NativeUi>(
        service:&mut PinnedService<P,A,U>,revoke:&Revocation<SessionClock,U>,
        account:AccountId,epoch:EpochId)->Result<(),Error>{
        let was_stopping=service.stopping();
        let result=service.begin_account_switch(account,epoch);
        if !was_stopping&&service.stopping(){
            let revoked=revoke.revoke().map_err(Error::Broker);
            return result.and(revoked);
        }
        result
    }
    pub async fn open_after_switch<P:Platform,A:authorization::Authority,U:NativeUi>(
        ready:SwitchReady,ui_process:ProcessRef,ui_executable:PathBuf,clock:SessionClock,
        platform:P,authority:A,observer:Box<dyn config_review::Observer>,ui:U,
        access:impl Access+Send+'static)
        ->Result<(PinnedService<P,A,U>,Revocation<SessionClock,U>),Error>{
        let SwitchReady{dir,request}=ready;
        open(&dir,NativeRequest{session:request,ui_process,ui_executable},clock,platform,
            authority,observer,ui,access).await
    }
}
#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests{
    use super::*;
    #[test]
    fn refusing_owner_gate_keeps_slot(){
        let mut slot=Some(7);
        assert!(take_ready(&mut slot,|_|Err(()),||()).is_err());
        assert_eq!(slot,Some(7));
        assert_eq!(take_ready(&mut slot,|_|Ok::<(),()>(()),||()).unwrap(),7);
        assert!(slot.is_none());
    }
}
