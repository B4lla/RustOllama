//! Local human-only Claude control service. Selection, storage leases,
//! native lifecycle and actual Linux IPC are composed in one owner.
//! No default login, authority, platform, remote/model route or auto-start.
use ai_persistence::{Instance,StoreError};
use ai_provider_gateway::{AccountId,AccountKey,ProviderId,Scope,claude::manual::{
    EpochId,authorization::{self,AuthorizedHost},config_review,
    dispatch::{self,control::{self,Control,wire::{self,worker::{self,Worker,
        linux::{self,Admission,Endpoint,Listener}}}}},
    host::{Platform,PreparedHost},journal::{self,Journal},
    native::catalog::{self,Catalog,ProfileStatus,SwitchInventory},observed::ObservedHost,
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
    Directory,Owner,Store(StoreError),Journal(journal::Error),
    Catalog(catalog::Error),Dispatch(dispatch::Error),Control(control::Error),
    Endpoint(linux::Error),Broker(wire::Error),Clock,Unresolved,InvalidSwitch,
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
    pub async fn open<P:Platform,A:authorization::Authority,B:wire::Authority,C:Admission>(
        self,platform:P,authority:A,observer:Box<dyn config_review::Observer>,broker:B,admission:C)
        ->Result<Service<P,A,B,C>,Error>{
        Service::open(&self.dir,self.request,platform,authority,observer,broker,admission).await
    }
}
/// Owns both the SQLite instance lease and the journal lease (inside the
/// dispatcher). The endpoint is dropped before the instance. A caller must
/// retain this service when shutdown reports Unresolved, and continue
/// privileged cleanup. A drop is not a release proof.
pub struct Service<P:Platform,A:authorization::Authority,B:wire::Authority,C:Admission>{
    endpoint:Endpoint<NativeHost<P,A>,B,C>,
    instance:Instance,
    dir:PathBuf,
    selected:Request,
    inventory:SwitchInventory,
    switch:Option<Request>,
    stopping:bool,
}
impl<P:Platform,A:authorization::Authority,B:wire::Authority,C:Admission> Service<P,A,B,C>{
    /// Explicit activation; the caller must supply independently authenticated
    /// human admission/approval and physical native platform. The platform
    /// and broker must use the same monotonic time domain and bounded effects.
    /// No default, mock, or unauthenticated fallback can be constructed here.
    pub async fn open(dir:&Path,request:Request,platform:P,authority:A,
        observer:Box<dyn config_review::Observer>,broker:B,admission:C)->Result<Self,Error>{
        let dir=ai_ipc::linux::checked_directory(dir).map_err(|_|Error::Directory)?;
        let uid=ai_ipc::linux::local_uid().map_err(|_|Error::Owner)?;
        let instance=Instance::open(&dir).await.map_err(Error::Store)?;
        let owner=instance.local_owner_id(uid).await.map_err(Error::Store)?.ok_or(Error::Owner)?;
        if owner!=request.scope.owner{return Err(Error::Owner);}
        let key=AccountKey{owner:owner.clone(),provider:ProviderId::parse("claude").map_err(|_|Error::Owner)?,
            account:request.account.clone()};
        let journal=Journal::open(&dir).map_err(Error::Journal)?;
        let mut catalog=Catalog::open(journal,owner).map_err(Error::Catalog)?;
        let inventory=catalog.linux_switch_inventory().map_err(Error::Catalog)?;
        inventory.check(&key).map_err(Error::Catalog)?;
        // Selection takes the same lease into the dispatcher. It rejects
        // pending reservations; never select a new account during recovery.
        let selection=catalog.select(&key,&request.scope,authority,||Ok(platform.now_ms()))
            .map_err(Error::Catalog)?;
        let before=platform.now_ms();
        let dispatcher=selection.into_dispatcher(platform,observer,request.epoch.clone())
            .map_err(Error::Dispatch)?;
        let now=broker.now_ms().map_err(|_|Error::Clock)?;
        if now<before{return Err(Error::Clock);}
        let control=Control::new(dispatcher,request.epoch.clone(),now).map_err(Error::Control)?;
        let worker=Worker::new(control,broker);
        // Bind only after account, storage and control are ready. Failed bind
        // cannot leave an externally reachable half-configured service.
        let listener=Listener::bind(&dir).map_err(Error::Endpoint)?;
        let endpoint=Endpoint::new(listener,worker,admission);
        Ok(Self{endpoint,instance,dir,selected:request,inventory,switch:None,stopping:false})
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

/// Separate offline startup recovery owner. It does not construct a selected
/// dispatcher or bind a listener, and does not require the old account to
/// be logged in. Native release must still be independently established.
pub struct RecoveryService<P:Platform>{
    recovery:ai_provider_gateway::claude::manual::recovery::Recovery<P>,
    instance:Instance,
}
#[derive(Debug)]
pub enum RecoveryError{
    Directory,Owner,Store(StoreError),Journal(journal::Error),
    Native(ai_provider_gateway::claude::manual::recovery::Error),Unresolved,
}
impl<P:Platform> RecoveryService<P>{
    pub async fn open(dir:&Path,epoch:EpochId,platform:P)->Result<Self,RecoveryError>{
        let dir=ai_ipc::linux::checked_directory(dir).map_err(|_|RecoveryError::Directory)?;
        let uid=ai_ipc::linux::local_uid().map_err(|_|RecoveryError::Owner)?;
        let instance=Instance::open(&dir).await.map_err(RecoveryError::Store)?;
        let owner=instance.local_owner_id(uid).await.map_err(RecoveryError::Store)?
            .ok_or(RecoveryError::Owner)?;
        let journal=Journal::open(&dir).map_err(RecoveryError::Journal)?;
        let recovery=ai_provider_gateway::claude::manual::recovery::Recovery::open(
            journal,&owner,epoch,platform).map_err(RecoveryError::Native)?;
        Ok(Self{recovery,instance})
    }
    pub fn status(&self)->ai_provider_gateway::claude::manual::recovery::Status{self.recovery.status()}
    pub fn reconcile(&mut self)->Result<(),RecoveryError>{
        self.recovery.reconcile().map_err(RecoveryError::Native)
    }
    pub async fn close(slot:&mut Option<Self>)->Result<(),RecoveryError>{
        let service=take_ready(slot,|s|{
            if !s.recovery.resolved(){return Err(RecoveryError::Unresolved);}
            Ok(())
        },||RecoveryError::Unresolved)?;
        let Self{recovery,instance}=service;
        drop(recovery);instance.close().await;Ok(())
    }
}

/// Explicit offline socket cleanup. It is intentionally forbidden while
/// a native reservation is pending, even if the old socket is unreachable.
pub async fn remove_stale_socket(dir:&Path)->Result<bool,Error>{
    let dir=ai_ipc::linux::checked_directory(dir).map_err(|_|Error::Directory)?;
    let uid=ai_ipc::linux::local_uid().map_err(|_|Error::Owner)?;
    let instance=Instance::open(&dir).await.map_err(Error::Store)?;
    instance.local_owner_id(uid).await.map_err(Error::Store)?.ok_or(Error::Owner)?;
    let journal=Journal::open(&dir).map_err(Error::Journal)?;
    if journal.pending().map_err(Error::Journal)?{return Err(Error::Unresolved);}
    let result=linux::remove_abandoned_socket(&dir).await.map_err(Error::Endpoint);
    drop(journal);instance.close().await;result
}

/// Composition helper for the actual Linux platform adapters. This does
/// not instantiate an AtomicLauncher, authorization broker or GUI.
#[cfg(feature="claude-native-linux-lab")]
pub async fn open_native_linux<L,C,V,A,B,D>(dir:&Path,request:Request,
    launcher:L,clock:C,painter:V,parent:std::path::PathBuf,
    size:ai_provider_gateway::claude::manual::live_surface::linux_pty::Size,
    authority:A,observer:Box<dyn config_review::Observer>,broker:B,admission:D)
    ->Result<Service<ai_provider_gateway::claude::manual::linux_platform::LinuxPlatform<L,C,V>,A,B,D>,Error>
where
    L:ai_provider_gateway::claude::manual::linux_platform::AtomicLauncher,
    C:ai_provider_gateway::claude::manual::live_surface::Clock+Clone,
    V:ai_provider_gateway::claude::manual::live_surface::local_panel::Painter,
    A:authorization::Authority,B:wire::Authority,D:Admission,
{
    let platform=ai_provider_gateway::claude::manual::linux_platform::LinuxPlatform::new(
        launcher,clock,painter,parent,size);
    Service::open(dir,request,platform,authority,observer,broker,admission).await
}

/// Concrete process-pinned broker composition for the trusted application.
/// The same clock must have been supplied to account/config observers before
/// selection. No default launcher, approval UI or synthetic event source.
#[cfg(feature="claude-native-linux-lab")]
pub mod pinned {
    use super::*;
    use ai_provider_gateway::claude::manual::{
        ProcessRef,linux_platform::{AtomicLauncher,LinuxPlatform},
        live_surface::{SessionClock,local_panel::Painter,linux_pty::Size},
        dispatch::control::wire::worker::linux::broker::{self,Admit,Broker,NativeUi,Revocation},
    };
    pub type PinnedService<L,V,A,U> = Service<LinuxPlatform<L,SessionClock,V>,A,
        Broker<SessionClock,U>,Admit<SessionClock,U>>;
    pub struct NativeRequest {
        pub session:Request,
        pub ui_process:ProcessRef,
        pub ui_executable:std::path::PathBuf,
        pub delegated_parent:std::path::PathBuf,
        pub size:Size,
    }
    /// The caller obtains UI process identity from its trusted launcher,
    /// not from an IPC request. Service::open verifies the persisted owner.
    pub async fn open<L:AtomicLauncher,V:Painter,A:authorization::Authority,U:NativeUi>(
        dir:&Path,request:NativeRequest,clock:SessionClock,launcher:L,painter:V,
        authority:A,observer:Box<dyn config_review::Observer>,ui:U)
        ->Result<(PinnedService<L,V,A,U>,Revocation<SessionClock,U>),Error>{
        let (admit,broker,revoke)=broker::bind(clock.clone(),ui,request.session.scope.owner.clone(),
            request.ui_process,request.ui_executable).map_err(Error::Broker)?;
        let service=open_native_linux(dir,request.session,launcher,clock,painter,
            request.delegated_parent,request.size,authority,observer,broker,admit).await?;
        Ok((service,revoke))
    }
    /// Trusted UI selection: revoke the old broker as soon as the switch
    /// starts, including when native shutdown reports an uncertain effect.
    /// Invalid targets leave the current connection and broker alone.
    pub fn begin_switch<L:AtomicLauncher,V:Painter,A:authorization::Authority,U:NativeUi>(
        service:&mut PinnedService<L,V,A,U>,revoke:&Revocation<SessionClock,U>,
        account:AccountId,epoch:EpochId)->Result<(),Error>{
        let was_stopping=service.stopping();
        let result=service.begin_account_switch(account,epoch);
        if !was_stopping&&service.stopping(){
            let revoked=revoke.revoke().map_err(Error::Broker);
            return result.and(revoked);
        }
        result
    }
    /// Reopen the exact chosen account using a new process-pinned broker.
    /// The prior service has already closed; no old approval can be reused.
    pub async fn open_after_switch<L:AtomicLauncher,V:Painter,A:authorization::Authority,U:NativeUi>(
        ready:SwitchReady,ui_process:ProcessRef,ui_executable:PathBuf,delegated_parent:PathBuf,
        size:Size,clock:SessionClock,launcher:L,painter:V,authority:A,
        observer:Box<dyn config_review::Observer>,ui:U)
        ->Result<(PinnedService<L,V,A,U>,Revocation<SessionClock,U>),Error>{
        let SwitchReady{dir,request}=ready;
        open(&dir,NativeRequest{session:request,ui_process,ui_executable,delegated_parent,size},
            clock,launcher,painter,authority,observer,ui).await
    }
    /// Explicit owner loss/shutdown. Do not rely on the next poll alone.
    /// Both revocation and stop admission run even if one of them fails.
    /// The caller still owns service and must drain/reconcile before close.
    pub fn revoke_and_stop<L:AtomicLauncher,V:Painter,A:authorization::Authority,U:NativeUi>(
        service:&mut PinnedService<L,V,A,U>,revoke:&Revocation<SessionClock,U>)->Result<(),Error>{
        let denied=revoke.revoke().map_err(Error::Broker);
        let stopped=service.stop_admission();
        stopped.and(denied)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod switch_tests{
    use super::*;
    use ai_domain::{OwnerId,WorkspaceId,ConversationId};
    fn request()->Request{
        Request{account:AccountId::parse("first").unwrap(),epoch:EpochId::parse("old").unwrap(),
            scope:Scope{owner:OwnerId::parse("owner").unwrap(),workspace:WorkspaceId::parse("workspace").unwrap(),
                project:None,conversation:ConversationId::parse("conversation").unwrap()}}
    }
    #[test]
    fn cancelled_unpolled_close_and_failed_gate_retain_owner(){
        use std::{cell::Cell,rc::Rc};
        struct Owner(Rc<Cell<usize>>);
        impl Drop for Owner{fn drop(&mut self){self.0.set(self.0.get()+1);}}
        let drops=Rc::new(Cell::new(0));
        let mut slot=Some(Owner(drops.clone()));
        let future=async{
            let _=take_ready(&mut slot,|_|Ok::<(),()>(()),||());
        };
        drop(future);
        assert!(slot.is_some());assert_eq!(drops.get(),0);
        assert!(take_ready(&mut slot,|_|Err(()),||()).is_err());
        assert!(slot.is_some());assert_eq!(drops.get(),0);
        let owner=take_ready(&mut slot,|_|Ok::<(),()>(()),||()).unwrap();
        assert!(slot.is_none());assert_eq!(drops.get(),0);
        drop(owner);assert_eq!(drops.get(),1);
    }
    #[test]
    fn switch_requires_different_account_and_epoch_and_keeps_scope(){
        let old=request();
        let other=AccountId::parse("second").unwrap();
        let fresh=EpochId::parse("new").unwrap();
        assert!(matches!(old.switch_to(old.account.clone(),fresh.clone()),Err(Error::InvalidSwitch)));
        assert!(matches!(old.switch_to(other.clone(),old.epoch.clone()),Err(Error::InvalidSwitch)));
        let next=old.switch_to(other.clone(),fresh.clone()).unwrap();
        assert_eq!(next.account,other);assert_eq!(next.epoch,fresh);assert_eq!(next.scope,old.scope);
    }
}
