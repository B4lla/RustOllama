//! Process-pinned local human broker. A trusted launcher supplies the exact
//! UI identity; kernel SO_PEERCRED is a prerequisite, never human consent.
//! The native UI implementation must authenticate actual focus/user presence
//! and explicitly approve the reviewed target. No default approving backend.
use super::{Admission,Error as AdmissionError,PeerIdentity};
use crate::claude::manual::{AttemptId,ProcessRef,os_identity::{self,ProcessState},
    dispatch::control::{Principal,SessionKey,wire::{Action,Authority,Error,Grant,Intent,OpenGrant}},
    live_surface::{Clock,local_panel::LocalAction}};
use ai_domain::{EvidenceId,OwnerId};
use std::{cell::RefCell,path::PathBuf,rc::Rc};

const APPROVAL_MS:u64=15_000;
const REVIEW_MS:u64=120_000;
const MAX_APPROVALS:usize=256;

/// Trusted native UI boundary. The methods must be bounded and must not
/// open model/web routes, record keys, or approve from wire fields alone.
/// A real native UI and event-origin implementation are still required.
pub trait NativeUi {
    fn present(&mut self,intent:&Intent)->Result<(),Error>;
    fn present_and_approve(&mut self,intent:&Intent)->Result<(),Error>;
    fn verify_event(&mut self,session:&SessionKey,sequence:u64,action:&LocalAction)->Result<(),Error>;
    fn present_is_live(&mut self)->Result<(),Error>;
}
struct State<C:Clock,U:NativeUi>{
    clock:C,ui:U,owner:OwnerId,uid:u32,process:ProcessRef,executable:PathBuf,
    principal:Option<Principal>,last_now:u64,revoked:bool,admitted:bool,
    last_approval:u64,approval_count:usize,last_event:Option<(SessionKey,u64)>,
}
/// The two halves share one state in the owning local event loop. No
/// threads, cross-process secret or serializable bearer ticket.
pub struct Admit<C:Clock,U:NativeUi>(Rc<RefCell<State<C,U>>>);
pub struct Broker<C:Clock,U:NativeUi>(Rc<RefCell<State<C,U>>>);
pub struct Revocation<C:Clock,U:NativeUi>(Rc<RefCell<State<C,U>>>);
fn nonce(prefix:&str)->Result<String,Error>{
    let mut random=[0u8;16];getrandom::fill(&mut random).map_err(|_|Error::Denied)?;
    let mut value=String::from(prefix);
    for b in random{use std::fmt::Write;write!(&mut value,"{b:02x}").map_err(|_|Error::Denied)?;}
    Ok(value)
}
impl<C:Clock,U:NativeUi> State<C,U>{
    fn sample(&mut self)->Result<u64,Error>{
        let now=self.clock.now_ms().map_err(|_|Error::Clock)?;
        if now<self.last_now{self.revoked=true;return Err(Error::Clock);}
        self.last_now=now;Ok(now)
    }
    fn process_live(&self)->Result<(),Error>{
        if self.revoked{return Err(Error::Denied);}
        let live=os_identity::sample_executable(self.process.pid,&self.executable).map_err(|_|Error::Denied)?;
        if live.process!=self.process||live.state==ProcessState::ZombieOrDead{return Err(Error::Denied);}
        Ok(())
    }
    fn authenticate(&mut self,p:&Principal)->Result<u64,Error>{
        let result=(||{
            if self.principal.as_ref()!=Some(p)||p.owner!=self.owner{return Err(Error::Denied);}
            self.process_live()?;
            self.sample()?;
            self.ui.present_is_live()?;
            self.process_live()?;
            self.sample()
        })();
        if result.is_err(){self.revoked=true;}
        result
    }
}
/// Construct from trusted launcher metadata, not client-supplied PID/path.
/// One connection per broker lifetime; reconnect requires a new owner after
/// independent session release. All callbacks execute on the owning loop.
pub fn bind<C:Clock,U:NativeUi>(clock:C,ui:U,owner:OwnerId,process:ProcessRef,executable:PathBuf)
    ->Result<(Admit<C,U>,Broker<C,U>,Revocation<C,U>),Error>{
    let uid=ai_ipc::linux::local_uid().map_err(|_|Error::Denied)?;
    let now=clock.now_ms().map_err(|_|Error::Clock)?;
    let mut state=State{clock,ui,owner,uid,process,executable,principal:None,last_now:now,
        revoked:false,admitted:false,last_approval:0,approval_count:0,last_event:None};
    state.process_live()?;
    state.ui.present_is_live()?;
    state.process_live()?;
    state.sample()?;
    let shared=Rc::new(RefCell::new(state));
    Ok((Admit(shared.clone()),Broker(shared.clone()),Revocation(shared)))
}
impl<C:Clock,U:NativeUi> Admission for Admit<C,U>{
    fn principal(&mut self,peer:PeerIdentity)->Result<Principal,AdmissionError>{
        let mut s=self.0.try_borrow_mut().map_err(|_|AdmissionError::Denied)?;
        if s.revoked||s.admitted||peer.uid!=s.uid||u32::try_from(peer.pid).ok()!=Some(s.process.pid){
            return Err(AdmissionError::Denied);
        }
        s.process_live().map_err(|_|AdmissionError::Denied)?;
        s.ui.present_is_live().map_err(|_|AdmissionError::Denied)?;
        s.process_live().map_err(|_|AdmissionError::Denied)?;
        s.sample().map_err(|_|AdmissionError::Denied)?;
        let connection=EvidenceId::parse(&nonce("claude-peer-").map_err(|_|AdmissionError::Denied)?)
            .map_err(|_|AdmissionError::Denied)?;
        let principal=Principal{owner:s.owner.clone(),connection};
        s.admitted=true;s.principal=Some(principal.clone());
        Ok(principal)
    }
}
impl<C:Clock,U:NativeUi> Authority for Broker<C,U>{
    fn now_ms(&self)->Result<u64,Error>{
        let mut s=self.0.try_borrow_mut().map_err(|_|Error::Busy)?;
        s.sample()
    }
    fn authenticate_local_human(&mut self,p:&Principal)->Result<(),Error>{
        self.0.try_borrow_mut().map_err(|_|Error::Busy)?.authenticate(p).map(|_|())
    }
    fn connection_closed(&mut self,p:&Principal)->Result<(),Error>{
        let mut s=self.0.try_borrow_mut().map_err(|_|Error::Busy)?;
        // A prior explicit revocation already destroyed the principal.
        if s.revoked&&s.principal.is_none(){return Ok(());}
        if s.principal.as_ref()!=Some(p){return Err(Error::Denied);}
        s.revoked=true;s.principal=None;s.last_event=None;
        Ok(())
    }
    fn authorize(&mut self,intent:&Intent)->Result<Grant,Error>{
        let mut s=self.0.try_borrow_mut().map_err(|_|Error::Busy)?;
        let before=s.authenticate(&intent.principal)?;
        if intent.account.owner!=s.owner||intent.scope.owner!=s.owner||
            intent.account!=intent.reviewed.verified().account.key||
            intent.scope!=intent.reviewed.verified().account.scope||
            intent.sequence==0||intent.sequence<=s.last_approval||s.approval_count>=MAX_APPROVALS{
            return Err(Error::Denied);
        }
        match &intent.action{
            Action::Open=>{},
            Action::Confirm(key)|Action::Resume(key) if key.epoch()==&intent.worker_epoch=>{},
            _=>return Err(Error::Denied),
        }
        // Consume before UI effect. A denial, timeout or lost receipt is
        // never retried with the same sequence.
        s.last_approval=intent.sequence;s.approval_count+=1;
        s.ui.present(intent)?;
        s.ui.present_and_approve(intent)?;
        let after=s.authenticate(&intent.principal)?;
        if after>=before.checked_add(APPROVAL_MS).ok_or(Error::Clock)?{return Err(Error::Expired);}
        let verified=intent.reviewed.verified();
        let limit=verified.valid_until_ms.min(verified.account.valid_until_ms);
        let valid_until_ms=after.checked_add(APPROVAL_MS).ok_or(Error::Clock)?.min(limit);
        if after>=valid_until_ms{return Err(Error::Expired);}
        let evidence=EvidenceId::parse(&nonce("claude-human-")?).map_err(|_|Error::Denied)?;
        let open=if matches!(&intent.action,Action::Open){
            // Wire requires review <= grant expiry. Keep this explicit and
            // bounded by the short approval lifetime, not a renewed login.
            Some(OpenGrant{attempt:AttemptId::parse(&nonce("claude-attempt-")?).map_err(|_|Error::Denied)?,
                review_expires_at_ms:after.checked_add(REVIEW_MS).ok_or(Error::Clock)?.min(valid_until_ms)})
        }else{None};
        Ok(Grant{intent:intent.clone(),evidence,valid_until_ms,open})
    }
    fn authenticate_terminal_event(&mut self,p:&Principal,key:&SessionKey,sequence:u64,action:&LocalAction)
        ->Result<(),Error>{
        let mut s=self.0.try_borrow_mut().map_err(|_|Error::Busy)?;
        s.authenticate(p)?;
        if sequence==0||!action.valid()||s.last_event.as_ref().is_some_and(|(k,n)|
            k.epoch()!=key.epoch()||k.serial()>key.serial()||(k==key&&sequence<=*n)){
            return Err(Error::Sequence);
        }
        s.last_event=Some((key.clone(),sequence));
        s.ui.verify_event(key,sequence,action)?;
        s.authenticate(p)?;
        Ok(())
    }
}
impl<C:Clock,U:NativeUi> Revocation<C,U>{
    /// Explicit local UI focus/owner loss. Next worker authentication fails;
    /// the service must continue polling and stopping retained resources.
    pub fn revoke(&self)->Result<(),Error>{
        let mut s=self.0.try_borrow_mut().map_err(|_|Error::Busy)?;
        s.revoked=true;s.principal=None;s.last_event=None;Ok(())
    }
}
