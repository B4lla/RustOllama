//! Actual F18-gated SDK dispatch for the F10 router. The host stages its
//! credential in the transport before installing the armed operation. This
//! module does not claim that a particular SDK is contained or has egress.
use super::{McpOperation,Dispatch};
use crate::credential_broker::host::{Clock,McpArm};
use ai_tool_broker::connectors::invocation::dispatcher::mcp::{Call,Error,Reply,ReplyKind,ProjectedReceipt,SdkSession,Session};
use ai_tool_broker::connectors::invocation::{Outcome,Output};
use ai_domain::EvidenceId;
use std::{cell::RefCell,rc::Rc};

pub struct Flight { pub operation:McpOperation, pub dispatch:Dispatch, pub arm:McpArm }
struct Returned{flight:Box<Flight>,evidence:EvidenceId,outcome:Outcome,projection:Option<ProjectedReceipt>}
enum State { Empty, Armed(Box<Flight>), Running, Returned(Returned), Closed }
#[derive(Clone)]
pub struct Slot(Rc<RefCell<State>>);
impl Slot {
    pub fn new()->Self{Self(Rc::new(RefCell::new(State::Empty)))}
    /// Trusted host only, after durable F01 reservation and F18 staging.
    pub fn install(&self,flight:Flight,now:u64)->Result<(),Error>{
        let mut state=self.0.try_borrow_mut().map_err(|_|Error::Stale)?;
        if !matches!(&*state,State::Empty)||!flight.arm.matches(&flight.dispatch,&flight.operation,now){
            // Retire any previously installed arm, never leave it usable
            // after a conflicting admission. Drop requests registered stop.
            *state=State::Closed;
            return Err(Error::Stale);
        }
        *state=State::Armed(Box::new(flight));Ok(())
    }
    /// Consume the original F18 arm for settlement only after the SDK reply.
    /// No new arm/dispatch may be reconstructed from the result.
    pub fn take_terminal(&self,audit:&Output)->Result<Flight,Error>{
        let mut state=self.0.try_borrow_mut().map_err(|_|Error::Stale)?;
        if !matches!(&*state,State::Returned(f) if f.flight.operation.fingerprint()==audit.fingerprint
            &&f.projection.as_ref().is_some_and(|p|p.matches(audit))){
            *state=State::Closed;
            return Err(Error::Stale);
        }
        match std::mem::replace(&mut *state,State::Empty){
            State::Returned(f)=>Ok(*f.flight),_=>Err(Error::Stale)
        }
    }
    fn closed(&self)->bool{
        self.0.try_borrow().map(|state|matches!(&*state,State::Closed)).unwrap_or(true)
    }
    pub fn close(&self){
        if let Ok(mut state)=self.0.try_borrow_mut(){*state=State::Closed;}
        // Dropping an Armed/Returned arm signals the original registered
        // stop. Running has temporarily moved ownership to the route.
    }
}
impl Default for Slot{fn default()->Self{Self::new()}}

pub struct Route<S,C>{ sdk:S, clock:C, slot:Slot, closed:bool }
impl<S:SdkSession,C:Clock> Route<S,C>{
    pub fn new(sdk:S,clock:C,slot:Slot)->Self{Self{sdk,clock,slot,closed:false}}
    fn fail(&mut self,id:[u8;32])->Error{
        self.closed=true;self.slot.close();self.sdk.quarantine(id);Error::Stale
    }
}
impl<S:SdkSession,C:Clock> SdkSession for Route<S,C>{
    fn live(&self)->Result<Session,Error>{
        if self.closed||self.slot.closed(){Err(Error::Closed)}else{self.sdk.live()}
    }
    fn call_once(&mut self,call:Call<'_>)->Result<Reply,Error>{
        let id=call.request_id;
        if self.closed{return Err(Error::Closed);}
        if self.slot.closed(){return Err(self.fail(id));}
        let selected={
            let mut state=self.slot.0.try_borrow_mut().map_err(|_|Error::Stale)?;
            match std::mem::replace(&mut *state,State::Running){
                State::Armed(f) if f.operation.fingerprint()==id=>Some(f),
                _=>{*state=State::Closed;None}
            }
        };
        let Some(mut f)=selected else{return Err(self.fail(id));};
        let now=match self.clock.now_ms(){Ok(n)=>n,Err(_)=>return Err(self.fail(id))};
        let result=f.arm.invoke(now,&f.dispatch,&f.operation,call,&mut self.sdk);
        let Ok(reply)=result else{return Err(self.fail(id));};
        let fresh=self.clock.now_ms().ok().filter(|n|*n>=now&&*n<f.arm.deadline_ms());
        if fresh.is_none()||f.arm.control().stop_requested(){return Err(self.fail(id));}
        let outcome=match &reply.kind{
            ReplyKind::Result{is_error:false,..} if reply.effects_resolved=>Outcome::Completed,
            ReplyKind::Result{is_error:true,..} if reply.effects_resolved=>Outcome::FailedClean,
            _=>return Err(self.fail(id)),
        };
        let returned=Returned{flight:f,evidence:reply.evidence.clone(),outcome,projection:None};
        let stored={
            let mut state=self.slot.0.try_borrow_mut().map_err(|_|Error::Stale)?;
            if matches!(&*state,State::Running){*state=State::Returned(returned);true}else{false}
        };
        if !stored{return Err(self.fail(id));}
        Ok(reply)
    }
    fn projected(&mut self,receipt:ProjectedReceipt)->Result<(),Error>{
        let id=receipt.fingerprint();
        if self.closed{return Err(Error::Closed);}
        let now=self.clock.now_ms().map_err(|_|Error::Stale)?;
        let live=self.sdk.live()?;
        let accepted={
            let mut state=self.slot.0.try_borrow_mut().map_err(|_|Error::Stale)?;
            match &mut *state{
                State::Returned(f) if f.projection.is_none()&&f.flight.operation.fingerprint()==id
                    &&receipt.session()==&live&&receipt.evidence()==&f.evidence
                    &&receipt.outcome()==f.outcome&&now<f.flight.arm.deadline_ms()
                    &&!f.flight.arm.control().stop_requested()=>{
                    f.projection=Some(receipt);true
                },
                _=>false,
            }
        };
        if !accepted{return Err(self.fail(id));}
        Ok(())
    }
    fn quarantine(&mut self,id:[u8;32]){let _=self.fail(id);}
}
impl<S,C> Drop for Route<S,C>{fn drop(&mut self){self.slot.close();}}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn invalid_terminal_retires_shared_route(){
        let slot=Slot::new();let clone=slot.clone();
        assert!(!slot.closed());
        let audit=Output{call:1,fingerprint:[1;32],outcome:Outcome::Completed,
            evidence:EvidenceId::parse("test-evidence").expect("valid ID"),output_sha256:[2;32],output_bytes:1};
        assert!(slot.take_terminal(&audit).is_err());
        assert!(clone.closed());
        assert!(clone.take_terminal(&audit).is_err());
    }
}
