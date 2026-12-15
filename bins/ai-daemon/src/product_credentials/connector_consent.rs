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
}
pub fn channel(peer:ConnectorConsentPeer,scope:Scope)->Result<(ConsentChannel,ConsentWorker),Error>{
    // Construct only after resolving scope against the canonical F01
    // session at the product boundary, not from a UI claim.
    if scope.project.is_none()||scope.conversation.is_none()
        ||ai_ipc::linux::local_uid().ok()!=Some(peer.uid()){return Err(Error::Denied);}
    let (tx,rx)=tokio::sync::mpsc::channel(1);let closed=Arc::new(AtomicBool::new(false));
    Ok((ConsentChannel{tx,closed:closed.clone(),next:1,scope},
        ConsentWorker{peer,rx,closed}))
}
impl Drop for ConsentWorker{fn drop(&mut self){self.closed.store(true,Ordering::Release);}}
impl Drop for ConsentChannel{fn drop(&mut self){self.closed.store(true,Ordering::Release);}}
impl ConsentWorker{
    /// Run under the independently owned UI IPC task. Stop on disconnect,
    /// expiration or protocol mismatch. Never retry a consent.
    pub async fn run(mut self){
        while let Some(p)=self.rx.recv().await{
            if self.closed.load(Ordering::Acquire){break;}
            let Ok(now)=SystemClock.now_ms() else{break;};
            let Some(ms)=p.challenge.expires_ms.checked_sub(now).filter(|ms|*ms>0&&*ms<=60_000) else{break;};
            match self.peer.review(&p.challenge,Duration::from_millis(ms)).await{
                Ok(approved)=>{
                    if SystemClock.now_ms().ok().is_none_or(|at|at<now||at>=p.challenge.expires_ms)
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
        channel(peer,scope).map_err(|_|super::Error::Denied)
    }
}
