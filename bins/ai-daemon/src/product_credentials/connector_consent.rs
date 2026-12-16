//! Local consent adapter for the existing connector_session::Host.
//! The private IPC peer is authenticated by SO_PEERCRED. The independent
//! UI task must run on a different runtime thread from the blocking
//! connector host. No provider/tool arguments can answer a challenge.
use ai_ipc::{connector_consent as wire,linux::ConnectorConsentPeer};
use ai_provider_gateway::credential_broker::host::{Clock,SystemClock};
use ai_tool_broker::{Action,Approval,Decision,Policy,Request,Scope,connector_session::{Host,Error}};
use std::{sync::{Arc,atomic::{AtomicBool,Ordering},mpsc},time::Duration};
struct Pending{challenge:wire::Challenge,reply:mpsc::SyncSender<bool>}
pub struct ConsentChannel{
    tx:tokio::sync::mpsc::Sender<Pending>,closed:Arc<AtomicBool>,next:u64,scope:Scope,
}
pub struct ConsentWorker{
    peer:ConnectorConsentPeer,rx:tokio::sync::mpsc::Receiver<Pending>,closed:Arc<AtomicBool>,
    instance:Arc<ai_persistence::Instance>,scope:Scope,
}
fn channel(peer:ConnectorConsentPeer,scope:Scope,instance:Arc<ai_persistence::Instance>)
    ->Result<(ConsentChannel,ConsentWorker),Error>{
    // Construct only after resolving scope against the canonical F01
    // session at the product boundary, not from a UI claim.
    if scope.project.is_none()||scope.conversation.is_none()
        ||ai_ipc::linux::local_uid().ok()!=Some(peer.uid()){return Err(Error::Denied);}
    let (tx,rx)=tokio::sync::mpsc::channel(1);let closed=Arc::new(AtomicBool::new(false));
    Ok((ConsentChannel{tx,closed:closed.clone(),next:1,scope:scope.clone()},
        ConsentWorker{peer,rx,closed,instance,scope}))
}
impl Drop for ConsentWorker{fn drop(&mut self){self.closed.store(true,Ordering::Release);}}
impl Drop for ConsentChannel{fn drop(&mut self){self.closed.store(true,Ordering::Release);}}
impl ConsentWorker{
    /// Run under the independently owned UI IPC task. Stop on disconnect,
    /// expiration or protocol mismatch. Never retry a consent.
    pub async fn run(mut self){
        loop{
            let p=tokio::select!{
                biased;
                _=self.peer.idle_input()=>break,
                pending=self.rx.recv()=>match pending{Some(p)=>p,None=>break},
            };
            if self.closed.load(Ordering::Acquire){break;}
            if self.instance.verify_live_tool_scope(self.peer.uid(),&self.scope).await.is_err(){break;}
            let Ok(now)=SystemClock.now_ms() else{break;};
            let Some(ms)=p.challenge.expires_ms.checked_sub(now).filter(|ms|*ms>0&&*ms<=60_000) else{break;};
            match self.peer.review(&p.challenge,Duration::from_millis(ms)).await{
                Ok(approved)=>{
                    if self.closed.load(Ordering::Acquire)
                        ||self.instance.verify_live_tool_scope(self.peer.uid(),&self.scope).await.is_err()
                        ||SystemClock.now_ms().ok().is_none_or(|at|at<now||at>=p.challenge.expires_ms)
                        ||p.reply.send(approved).is_err(){break;}
                },
                Err(_)=>break,
            }
        }
        self.closed.store(true,Ordering::Release);
    }
}
fn action(a:Action)->wire::Action{
    match a{Action::Read=>wire::Action::Read,Action::Write=>wire::Action::Write,Action::Execute=>wire::Action::Execute,
        Action::Network=>wire::Action::Network,Action::Credential=>wire::Action::Credential,Action::Delete=>wire::Action::Delete,
        Action::GitMutation=>wire::Action::GitMutation,Action::Install=>wire::Action::Install}
}
impl ConsentChannel{
    pub fn available(&self)->bool{!self.closed.load(Ordering::Acquire)&&!self.tx.is_closed()}
    pub fn approve(&mut self,policy:&Policy,request:&Request,description:&str,deadline:u64)
        ->Result<Approval,Error>{
        if !self.available()||request.scope!=self.scope||policy.decide(request)!=Decision::Ask{
            return Err(Error::Denied);
        }
        let at=SystemClock.now_ms().map_err(|_|Error::Expired)?;
        let expires=deadline.min(at.saturating_add(60_000));
        if expires<=at{return Err(Error::Expired);}
        let mut nonce=[0u8;32];getrandom::fill(&mut nonce).map_err(|_|Error::Random)?;
        let challenge=wire::Challenge{version:wire::VERSION,sequence:self.next,nonce:nonce.to_vec(),
            fingerprint:request.fingerprint.to_vec(),owner:self.scope.owner.as_str().into(),
            workspace:self.scope.workspace.as_str().into(),project:self.scope.project.as_ref().ok_or(Error::Denied)?.as_str().into(),
            conversation:self.scope.conversation.as_ref().ok_or(Error::Denied)?.as_str().into(),
            action:action(request.action) as i32,description:description.into(),issued_ms:at,expires_ms:expires};
        wire::validate_challenge(&challenge).map_err(|_|Error::Denied)?;
        let (reply,rx)=mpsc::sync_channel(1);
        self.tx.try_send(Pending{challenge,reply}).map_err(|_|Error::Denied)?;
        self.next=self.next.checked_add(1).ok_or(Error::Denied)?;
        let accepted=rx.recv_timeout(Duration::from_millis(expires-at));
        let fresh=SystemClock.now_ms().map_err(|_|Error::Expired)?;
        if accepted.is_err()||fresh<at||fresh>=expires||!self.available(){
            self.closed.store(true,Ordering::Release);return Err(Error::Expired);
        }
        if accepted!=Ok(true){return Err(Error::Denied);}
        // This is the only approval minting step, after exact authenticated
        // reply, fresh time and current policy. Nothing serialized is a grant.
        policy.approve(request,fresh,expires).map_err(|_|Error::Denied)
    }
}
pub struct ConsentHost<'a,C,B>{
    pub channel:&'a mut ConsentChannel,pub policy:&'a Policy,
    pub current:C,pub browser:B,
}
impl<C:FnMut()->Option<u64>,B:FnMut(&str)->Result<(),Error>> Host for ConsentHost<'_,C,B>{
    fn current(&mut self)->Option<u64>{
        if !self.channel.available(){return None;}(self.current)()
    }
    fn approve(&mut self,r:&Request,description:&str,deadline:u64)->Result<Approval,Error>{
        self.current().ok_or(Error::Denied)?;
        let a=self.channel.approve(self.policy,r,description,deadline)?;
        self.current().ok_or(Error::Denied)?;Ok(a)
    }
    fn open_authorization(&mut self,url:&str)->Result<(),Error>{
        self.current().ok_or(Error::Denied)?;
        // Private local browser handoff; do not send a PKCE URL in consent IPC.
        (self.browser)(url)?;
        self.current().ok_or(Error::Denied)?;Ok(())
    }
}
impl super::ProductCredentials{
    /// Bind consent to a real live F01 conversation under the original
    /// ProductCredentials lease. Caller owns the private UI worker lifetime.
    pub async fn connector_consent_channel(&mut self,peer:ConnectorConsentPeer,scope:Scope)
        ->Result<(ConsentChannel,ConsentWorker),super::Error>{
        let uid=peer.uid();
        let (db,_)=self.ready_parts()?;
        db.verify_live_tool_scope(uid,&scope).await.map_err(super::Error::Store)?;
        channel(peer,scope,Arc::clone(db)).map_err(|_|super::Error::Denied)
    }
}

/// The foreground listener and IPC worker live on one independently driven
/// I/O runtime. The product owner never releases its existing F01 lease to
/// open another DB, nor enables a suspended F18 broker to obtain consent.
pub struct ScopedConsent{
    channel:ConsentChannel,
    worker:WorkerGuard,
    instance:Arc<ai_persistence::Instance>,
}
impl ScopedConsent{
    pub fn channel(&mut self)->&mut ConsentChannel{&mut self.channel}
    pub(crate) fn available(&self)->bool{self.channel.available()}
    pub(crate) fn belongs_to(&self,instance:&Arc<ai_persistence::Instance>,scope:&Scope)->bool{
        Arc::ptr_eq(&self.instance,instance)&&&self.channel.scope==scope&&self.channel.available()
    }
}
struct WorkerGuard{
    stop:tokio::sync::watch::Sender<bool>,
    thread:Option<std::thread::JoinHandle<()>>,
}
impl Drop for WorkerGuard{
    fn drop(&mut self){
        let _=self.stop.send(true);
        if let Some(thread)=self.thread.take(){let _=thread.join();}
    }
}
impl Drop for ScopedConsent{
    fn drop(&mut self){
        self.channel.closed.store(true,Ordering::Release);
        let _=self.worker.stop.send(true);
    }
}
impl super::ProductCredentials{
    /// Bind exactly one peer for an explicitly initiated operation. The
    /// read-only inventory daemon stays suspended and never opens this socket.
    /// On cancellation or normal exit, stop the worker and remove its socket.
    pub async fn open_connector_consent(&mut self,scope:Scope,accept_until:u64)
        ->Result<ScopedConsent,super::Error>{
        let uid=ai_ipc::linux::local_uid().map_err(|_|super::Error::Denied)?;
        let at=SystemClock.now_ms().map_err(super::Error::Host)?;
        let wait=accept_until.checked_sub(at).filter(|ms|*ms>0&&*ms<=60_000)
            .ok_or(super::Error::Denied)?;
        let (db,_)=self.ready_parts()?;
        db.verify_live_tool_scope(uid,&scope).await.map_err(super::Error::Store)?;
        let instance=Arc::clone(db);
        let dir=instance.instance_directory().to_path_buf();
        let (stop,mut stopped)=tokio::sync::watch::channel(false);
        let (ready,rx)=tokio::sync::oneshot::channel::<ConsentChannel>();
        let thread=std::thread::Builder::new().name("mcp-consent-ui".into()).spawn(move||{
            let Ok(runtime)=tokio::runtime::Builder::new_current_thread().enable_all().build() else{return;};
            runtime.block_on(async move{
                let operation=async move{
                    let listener=match ai_ipc::linux::Listener::bind_connector_consent(&dir){
                        Ok(l)=>l,Err(_)=>return,
                    };
                    let deadline=tokio::time::Instant::now()+Duration::from_millis(wait);
                    let peer=match tokio::time::timeout_at(deadline,listener.accept()).await{
                        Ok(Ok(peer)) if peer.uid()==uid=>peer,_=>return,
                    };
                    if SystemClock.now_ms().ok().is_none_or(|n|n<at||n>=accept_until)
                        ||instance.verify_live_tool_scope(uid,&scope).await.is_err(){return;}
                    let Ok((channel,worker))=channel(ConnectorConsentPeer::new(peer),scope,instance) else{return;};
                    if ready.send(channel).is_err(){return;}
                    // Listener remains leased to this one worker; no second
                    // accept or reconnection while consent is outstanding.
                    worker.run().await;
                    drop(listener);
                };
                if *stopped.borrow(){return;}
                tokio::select!{biased;_=stopped.changed()=>{},_=operation=>{}}
            });
        }).map_err(|_|super::Error::Denied)?;
        let worker=WorkerGuard{stop,thread:Some(thread)};
        let remaining=accept_until.checked_sub(SystemClock.now_ms().map_err(super::Error::Host)?)
            .filter(|ms|*ms>0).ok_or(super::Error::Denied)?;
        let channel=tokio::time::timeout(Duration::from_millis(remaining),rx).await
            .map_err(|_|super::Error::Denied)?.map_err(|_|super::Error::Denied)?;
        // Recheck after the actual peer acceptance, before returning access.
        let (db,_)=self.ready_parts()?;
        db.verify_live_tool_scope(uid,&channel.scope).await.map_err(super::Error::Store)?;
        if !channel.available()||SystemClock.now_ms().ok().is_none_or(|n|n<at||n>=accept_until){
            return Err(super::Error::Denied);
        }
        Ok(ScopedConsent{channel,worker,instance:Arc::clone(db)})
    }
}

/// Concrete local human client. No DB open, broker activation, automated
/// decision or login initiation. It answers only the daemon's exact pending
/// challenge for the independently supplied active conversation.
pub(crate) async fn run_client_cli(args:&[std::ffi::OsString])->Result<bool,std::io::Error>{
    let refused=||std::io::Error::other("connector consent refused or closed");
    let [_,_,dir,owner,workspace,project,conversation]=args else{return Err(refused());};
    let scope=wire::ReviewScope::parse(owner.to_str().ok_or_else(refused)?,
        workspace.to_str().ok_or_else(refused)?,project.to_str().ok_or_else(refused)?,
        conversation.to_str().ok_or_else(refused)?).map_err(|_|refused())?;
    let mut terminal=crate::provider_auth_launcher::Terminal::open().map_err(|_|refused())?;
    let mut client=ai_ipc::linux::ConnectorConsentClient::connect(std::path::Path::new(dir))
        .await.map_err(|_|refused())?;
    loop{
        let challenge=match client.next_scoped_review(&scope,||SystemClock.now_ms().ok()).await{
            Ok(c)=>c,
            Err(ai_ipc::control::ControlError::Io(e)) if e.kind()==std::io::ErrorKind::UnexpectedEof=>return Ok(true),
            Err(_)=>return Err(refused()),
        };
        let observed=SystemClock.now_ms().map_err(|_|refused())?;
        let remaining=wire::remaining(&challenge,observed).map_err(|_|refused())?;
        let end=tokio::time::Instant::now()+remaining;
        let action=wire::Action::try_from(challenge.action).map_err(|_|refused())?;
        let fingerprint=challenge.fingerprint.iter().map(|b|format!("{b:02x}")).collect::<Vec<_>>().join("");
        let text=format!("Connector consent #{sequence}\nOwner: {owner}\nWorkspace: {workspace}\nProject: {project}\nConversation: {conversation}\nAction: {action:?}\nFingerprint: {fingerprint}\n{description}",
            sequence=challenge.sequence,owner=challenge.owner,workspace=challenge.workspace,
            project=challenge.project,conversation=challenge.conversation,description=challenge.description);
        let approved=terminal.challenge(&text,remaining).await.map_err(|_|refused())?;
        let fresh=SystemClock.now_ms().map_err(|_|refused())?;
        if fresh<observed||tokio::time::Instant::now()>=end||wire::remaining(&challenge,fresh).is_err(){
            return Err(refused());
        }
        client.respond(&challenge,approved).await.map_err(|_|refused())?;
        if !approved{return Ok(true);}
    }
}
