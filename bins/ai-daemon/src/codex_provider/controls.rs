//! Host-owned, single-run control queue. An IPC request can propose an
//! inert action only; the supervisor must confirm and revalidate it.
use super::*;
use ai_ipc::{provider_runtime as wire,linux::{self,Listener},control::ControlError};

const TTL:u64=15_000;
#[derive(Clone,PartialEq,Eq)]
struct Stamp{
    route:TextRoute,
    turn:Option<pg::codex::NativeTurnRef>,
    phase:wire::Phase,
    allowed:Vec<wire::Action>,
}
impl Stamp{
    fn from_live(live:&LiveUsage)->Self{
        let phase=if live.receipt().is_some_and(|r|r.terminal().is_some()){wire::Phase::Terminal}
            else if live.phase==Phase::Running{wire::Phase::Running}else{wire::Phase::Ready};
        let mut allowed=Vec::new();
        if phase==wire::Phase::Ready&&live.refresh_available{allowed.push(wire::Action::RefreshQuota);}
        if phase==wire::Phase::Running&&live.interrupt_available{allowed.push(wire::Action::Interrupt);}
        Self{route:live.route().clone(),turn:live.native_turn().cloned(),phase,allowed}
    }
}
#[derive(Clone,PartialEq,Eq)]
pub struct Intent{
    revision:u64,action:wire::Action,expires_ms:u64,session:SessionId,run:RunId,
}
impl Intent{
    pub fn action(&self)->wire::Action{self.action}
    pub fn session(&self)->&SessionId{&self.session}
    pub fn run(&self)->&RunId{&self.run}
    pub fn revision(&self)->u64{self.revision}
    pub fn expires_ms(&self)->u64{self.expires_ms}
}
pub trait Confirmation{
    /// Independent local human review of this exact intent. Never infer
    /// confirmation from the presence of the request or from peer UID.
    fn confirm(&mut self,intent:&Intent,now:u64)->bool;
}
struct Sample{stamp:Stamp,observed:u64,expires:u64}
pub struct Endpoint{
    expected:ExpectedBinding,uid:u32,revision:u64,last_now:u64,
    sample:Option<Sample>,pending:Option<Intent>,
}
impl Endpoint{
    /// Called only by the owner that already holds the run and F01 lease.
    pub fn new(expected:ExpectedBinding,now:u64)->Result<Self,Error>{
        let uid=linux::local_uid().map_err(|_|Error::Scope)?;
        Ok(Self{expected,uid,revision:1,last_now:now,sample:None,pending:None})
    }
    fn advance(&mut self)->Result<(),Error>{
        self.revision=self.revision.checked_add(1).ok_or(Error::Binding)?;Ok(())
    }
    fn clock(&mut self,now:u64)->Result<(),Error>{
        if now<self.last_now{return Err(Error::Binding);}
        self.last_now=now;Ok(())
    }
    fn invalidate(&mut self)->Result<(),Error>{
        self.sample=None;self.pending=None;self.advance()
    }
    /// The host explicitly refreshes status from the live owner. No native
    /// RPC, and any pending intent is invalidated if its scope changes.
    pub async fn sample<A:Authority,S:AnchorStore>(&mut self,db:&mut Instance,
        run:&mut ActiveRun<'_,A,S>,decoder:&Decoder,mut clock:impl FnMut()->u64)->Result<UsageView,Error>{
        let live=match resolve(db,self.uid,&self.expected,run,decoder,&mut clock,true).await{
            Ok(l)=>l,Err(e)=>{self.invalidate()?;return Err(e);}
        };
        let now=clock();self.clock(now)?;
        let stamp=Stamp::from_live(&live);
        let expires=now.checked_add(TTL).ok_or(Error::Binding)?
            .min(stamp.route.lease().deadline_ms).min(stamp.route.account().valid_until_ms)
            .min(stamp.route.negotiated().valid_until_ms);
        if now>=expires{self.invalidate()?;return Err(Error::Binding);}
        if self.sample.as_ref().is_none_or(|s|s.stamp!=stamp||now>=s.expires){
            self.invalidate()?;
        }
        self.sample=Some(Sample{stamp,observed:now,expires});
        Ok(project(&live,&self.expected))
    }
    pub fn pending(&self)->Option<&Intent>{self.pending.as_ref()}
    fn request(&mut self,uid:u32,r:&wire::Request,now:u64)->Result<wire::Reply,Error>{
        if uid!=self.uid||r.session!=self.expected.session.as_str()||r.run!=self.expected.run.as_str(){
            return Err(Error::Scope);
        }
        let op=wire::validate_request(r).map_err(|_|Error::Binding)?;
        self.clock(now)?;
        if self.sample.as_ref().is_none_or(|s|now>=s.expires){self.invalidate()?;return Err(Error::Binding);}
        if self.pending.as_ref().is_some_and(|p|now>=p.expires_ms){self.pending=None;self.advance()?;}
        if op!=wire::Operation::Status{
            if r.revision!=self.revision{return Err(Error::Binding);}
            let action=wire::Action::try_from(r.action).map_err(|_|Error::Binding)?;
            match op{
                wire::Operation::Propose if self.pending.is_none()&&self.sample.as_ref()
                    .is_some_and(|s|s.stamp.allowed.contains(&action))=>{
                    let expires=self.sample.as_ref().ok_or(Error::Binding)?.expires;
                    self.advance()?;
                    self.pending=Some(Intent{revision:self.revision,action,expires_ms:expires,
                        session:self.expected.session.clone(),run:self.expected.run.clone()});
                }
                wire::Operation::Withdraw if self.pending.as_ref().is_some_and(|p|p.action==action)=>{
                    self.pending=None;self.advance()?;
                }
                _=>return Err(Error::Binding),
            }
        }
        let s=self.sample.as_ref().ok_or(Error::Binding)?;
        Ok(wire::Reply{version:wire::VERSION,sequence:r.sequence,code:wire::Code::Ok as i32,
            session:r.session.clone(),run:r.run.clone(),revision:self.revision,phase:s.stamp.phase as i32,
            allowed:if self.pending.is_none(){s.stamp.allowed.iter().map(|a|*a as i32).collect()}else{vec![]},
            pending:self.pending.as_ref().map_or(0,|p|p.action as i32),account:self.expected.account.id.clone(),
            account_epoch:self.expected.account.epoch,observed_ms:s.observed,expires_ms:s.expires})
    }
    pub fn dispatch(&mut self,uid:u32,r:wire::Request,now:u64)->wire::Reply{
        match self.request(uid,&r,now){
            Ok(reply)=>reply,Err(_)=>wire::Reply{version:wire::VERSION,sequence:r.sequence,
                code:wire::Code::Unavailable as i32,..Default::default()},
        }
    }
    pub async fn serve_one(&mut self,listener:&Listener,mut clock:impl FnMut()->u64)->Result<(),ControlError>{
        let peer=listener.accept().await?;
        linux::provider_runtime_session(peer,|uid,r|self.dispatch(uid,r,clock())).await
    }
    /// Consume the intent before any await. The exact native turn and
    /// physical route must still match; a failed write cannot replay it.
    pub async fn execute<A:Authority,S:AnchorStore>(&mut self,intent:&Intent,confirm:&mut impl Confirmation,
        db:&mut Instance,run:&mut ActiveRun<'_,A,S>,decoder:&Decoder,timeout:u64,
        mut clock:impl FnMut()->u64)->Result<Ticket,Error>{
        let now=clock();self.clock(now)?;
        if self.pending.as_ref()!=Some(intent)||now>=intent.expires_ms{return Err(Error::Binding);}
        let sample=self.sample.take().ok_or(Error::Binding)?;
        self.pending=None;self.advance()?;
        if now>=sample.expires||!confirm.confirm(intent,now){return Err(Error::Binding);}
        let fresh=resolve(db,self.uid,&self.expected,run,decoder,&mut clock,true).await?;
        let at=clock();
        if at<now||at>=intent.expires_ms||Stamp::from_live(&fresh)!=sample.stamp
            ||!sample.stamp.allowed.contains(&intent.action){return Err(Error::Binding);}
        let budget=timeout.min(intent.expires_ms-at);
        if budget==0{return Err(Error::Binding);}
        match intent.action{
            wire::Action::RefreshQuota=>run.refresh_reviewed_quota(fresh.route(),decoder,budget,clock).await,
            wire::Action::Interrupt=>run.interrupt(decoder,budget,clock).await,
            wire::Action::Unknown=>return Err(Error::Binding),
        }.map_err(|_|Error::ReconciliationRequired)
    }
}
