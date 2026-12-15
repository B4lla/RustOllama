//! Foreground connector consent protocol. No bearer, authorization code,
//! credential locator, arbitrary command, model reply or serialized Approval.
use crate::control::ControlError;
use ai_domain::{OwnerId,WorkspaceId,ProjectId,ConversationId};
pub const VERSION:u32=1;
#[derive(Clone,Copy,Debug,PartialEq,Eq,prost::Enumeration)]
#[repr(i32)]
pub enum Action{Unknown=0,Read=1,Write=2,Execute=3,Network=4,Credential=5,Delete=6,GitMutation=7,Install=8}
#[derive(Clone,Copy,Debug,PartialEq,Eq,prost::Enumeration)]
#[repr(i32)]
pub enum Decision{Unknown=0,Approve=1,Deny=2}
#[derive(Clone,PartialEq,prost::Message)]
pub struct Challenge{
    #[prost(uint32,tag="1")]pub version:u32,
    #[prost(uint64,tag="2")]pub sequence:u64,
    #[prost(bytes="vec",tag="3")]pub nonce:Vec<u8>,
    #[prost(bytes="vec",tag="4")]pub fingerprint:Vec<u8>,
    #[prost(string,tag="5")]pub owner:String,
    #[prost(string,tag="6")]pub workspace:String,
    #[prost(string,tag="7")]pub project:String,
    #[prost(string,tag="8")]pub conversation:String,
    #[prost(enumeration="Action",tag="9")]pub action:i32,
    /// Host-rendered review text only, not a raw remote response/secret.
    #[prost(string,tag="10")]pub description:String,
    #[prost(uint64,tag="11")]pub issued_ms:u64,
    #[prost(uint64,tag="12")]pub expires_ms:u64,
}
#[derive(Clone,PartialEq,prost::Message)]
pub struct Answer{
    #[prost(uint32,tag="1")]pub version:u32,
    #[prost(uint64,tag="2")]pub sequence:u64,
    #[prost(bytes="vec",tag="3")]pub nonce:Vec<u8>,
    #[prost(bytes="vec",tag="4")]pub fingerprint:Vec<u8>,
    #[prost(enumeration="Decision",tag="5")]pub decision:i32,
}
impl Answer{
    pub fn for_challenge(c:&Challenge,approved:bool)->Self{
        Self{version:VERSION,sequence:c.sequence,nonce:c.nonce.clone(),fingerprint:c.fingerprint.clone(),
            decision:if approved{Decision::Approve as i32}else{Decision::Deny as i32}}
    }
}
fn digest(v:&[u8])->bool{v.len()==32&&v.iter().any(|b|*b!=0)}
pub fn validate_challenge(c:&Challenge)->Result<(),ControlError>{
    if c.version!=VERSION||c.sequence==0||!digest(&c.nonce)||!digest(&c.fingerprint)
        ||OwnerId::parse(&c.owner).is_err()||WorkspaceId::parse(&c.workspace).is_err()
        ||ProjectId::parse(&c.project).is_err()||ConversationId::parse(&c.conversation).is_err()
        ||Action::try_from(c.action).ok().is_none_or(|a|a==Action::Unknown)
        ||c.description.trim().is_empty()||c.description.len()>2048||c.description.chars().any(|ch|ch.is_control())
        ||c.issued_ms==0||c.expires_ms.checked_sub(c.issued_ms).is_none_or(|d|d==0||d>60_000){
        return Err(ControlError::Invalid);
    }Ok(())
}
pub fn validate_answer(c:&Challenge,a:&Answer)->Result<bool,ControlError>{
    validate_challenge(c)?;
    if a.version!=VERSION||a.sequence!=c.sequence||a.nonce!=c.nonce||a.fingerprint!=c.fingerprint{
        return Err(ControlError::Invalid);
    }
    match Decision::try_from(a.decision).ok(){
        Some(Decision::Approve)=>Ok(true),Some(Decision::Deny)=>Ok(false),_=>Err(ControlError::Invalid)
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn exact_challenge_only(){
        let c=Challenge{version:VERSION,sequence:1,nonce:vec![1;32],fingerprint:vec![2;32],
            owner:"owner".into(),workspace:"workspace".into(),project:"project".into(),conversation:"chat".into(),
            action:Action::Read as i32,description:"Read reviewed tool".into(),issued_ms:10,expires_ms:1000};
        let a=Answer::for_challenge(&c,true);
        assert!(matches!(validate_answer(&c,&a),Ok(true)));
        let mut stale=c.clone();stale.sequence=2;
        assert!(validate_answer(&stale,&a).is_err());
        let mut mismatch=a.clone();mismatch.fingerprint[0]^=1;
        assert!(validate_answer(&c,&mismatch).is_err());
        assert!(matches!(validate_answer(&c,&Answer::for_challenge(&c,false)),Ok(false)));
    }
}
