//! Local runtime intents for one exact Codex run. No prompt, credentials,
//! native thread IDs, host evidence, approval flags or arbitrary RPC.
use ai_domain::{RunId,SessionId,JobId};
use crate::control::ControlError;
pub const VERSION:u32=1;
#[derive(Clone,Copy,Debug,PartialEq,Eq,prost::Enumeration)]
#[repr(i32)]
pub enum Operation{Unknown=0,Status=1,Propose=2,Withdraw=3}
#[derive(Clone,Copy,Debug,PartialEq,Eq,prost::Enumeration)]
#[repr(i32)]
pub enum Action{Unknown=0,RefreshQuota=1,Interrupt=2}
#[derive(Clone,Copy,Debug,PartialEq,Eq,prost::Enumeration)]
#[repr(i32)]
pub enum Phase{Unknown=0,Ready=1,Running=2,Terminal=3}
#[derive(Clone,Copy,Debug,PartialEq,Eq,prost::Enumeration)]
#[repr(i32)]
pub enum Code{Unknown=0,Ok=1,Unavailable=2}
#[derive(Clone,PartialEq,prost::Message)]
pub struct Request{
    #[prost(uint32,tag="1")]pub version:u32,
    #[prost(uint64,tag="2")]pub sequence:u64,
    #[prost(enumeration="Operation",tag="3")]pub operation:i32,
    #[prost(string,tag="4")]pub session:String,
    #[prost(string,tag="5")]pub run:String,
    #[prost(uint64,tag="6")]pub revision:u64,
    #[prost(enumeration="Action",tag="7")]pub action:i32,
}
#[derive(Clone,PartialEq,prost::Message)]
pub struct Reply{
    #[prost(uint32,tag="1")]pub version:u32,
    #[prost(uint64,tag="2")]pub sequence:u64,
    #[prost(enumeration="Code",tag="3")]pub code:i32,
    #[prost(string,tag="4")]pub session:String,
    #[prost(string,tag="5")]pub run:String,
    #[prost(uint64,tag="6")]pub revision:u64,
    #[prost(enumeration="Phase",tag="7")]pub phase:i32,
    #[prost(enumeration="Action",repeated,tag="8")]pub allowed:Vec<i32>,
    #[prost(enumeration="Action",tag="9")]pub pending:i32,
    #[prost(string,tag="10")]pub account:String,
    #[prost(uint64,tag="11")]pub account_epoch:u64,
    #[prost(uint64,tag="12")]pub observed_ms:u64,
    #[prost(uint64,tag="13")]pub expires_ms:u64,
}
fn action(a:i32)->bool{matches!(Action::try_from(a),Ok(Action::RefreshQuota|Action::Interrupt))}
pub fn validate_request(r:&Request)->Result<Operation,ControlError>{
    if r.version!=VERSION||r.sequence==0{return Err(ControlError::Invalid);}
    SessionId::parse(&r.session).map_err(|_|ControlError::Invalid)?;
    RunId::parse(&r.run).map_err(|_|ControlError::Invalid)?;
    match Operation::try_from(r.operation).map_err(|_|ControlError::Unsupported)?{
        Operation::Status if r.revision==0&&r.action==0=>Ok(Operation::Status),
        op @ (Operation::Propose|Operation::Withdraw) if r.revision>0&&action(r.action)=>Ok(op),
        _=>Err(ControlError::Invalid),
    }
}
pub fn validate_reply(sequence:u64,r:&Reply)->Result<(),ControlError>{
    let invalid=ControlError::Invalid;
    if r.version!=VERSION||sequence==0||r.sequence!=sequence{return Err(invalid);}
    match Code::try_from(r.code).map_err(|_|ControlError::Invalid)?{
        Code::Unavailable if r.session.is_empty()&&r.run.is_empty()&&r.revision==0&&r.phase==0
            &&r.allowed.is_empty()&&r.pending==0&&r.account.is_empty()&&r.account_epoch==0
            &&r.observed_ms==0&&r.expires_ms==0=>Ok(()),
        Code::Ok=>{
            SessionId::parse(&r.session).map_err(|_|ControlError::Invalid)?;
            RunId::parse(&r.run).map_err(|_|ControlError::Invalid)?;
            JobId::parse(&r.account).map_err(|_|ControlError::Invalid)?;
            let p=Phase::try_from(r.phase).map_err(|_|ControlError::Invalid)?;
            if p==Phase::Unknown||r.revision==0||r.account_epoch==0||r.expires_ms<=r.observed_ms
                ||r.allowed.len()>2{return Err(invalid);}
            let fits=|a:i32|match Action::try_from(a){
                Ok(Action::RefreshQuota)=>p==Phase::Ready,
                Ok(Action::Interrupt)=>p==Phase::Running,_=>false};
            for(i,a)in r.allowed.iter().enumerate(){
                if !fits(*a)||r.allowed[..i].contains(a){return Err(invalid);}
            }
            if r.pending!=0&&(!fits(r.pending)||!r.allowed.is_empty()){return Err(invalid);}
            Ok(())
        }
        _=>Err(invalid),
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn status_requires_exact_run_and_intents_have_revisions(){
        let mut r=Request{version:VERSION,sequence:1,operation:Operation::Status as i32,
            session:"session".into(),run:"run".into(),..Default::default()};
        assert!(validate_request(&r).is_ok());
        r.operation=Operation::Propose as i32;r.action=Action::Interrupt as i32;
        assert!(validate_request(&r).is_err());r.revision=1;assert!(validate_request(&r).is_ok());
        r.run.clear();assert!(validate_request(&r).is_err());
    }
}
