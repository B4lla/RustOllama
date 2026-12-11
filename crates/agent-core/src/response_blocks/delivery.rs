//! One-shot in-process handoff for a trusted provider adapter. Not a network
//! implementation, authenticated IPC endpoint or provider-specific schema.
//! The host must bind the original question to an independently verified
//! provider/account/session/request route, and enforce export policy.
use super::{Content,Error,Key,valid};
use super::conversation::Conversation;
use super::consumer::AnswerError;
use crate::{Harness,Revision,questions};
use ai_domain::{EvidenceId,OwnerId,RunId,RunState};
use ai_tool_broker::Scope;
use serde::Serialize;
use std::collections::BTreeMap;

const MAX_PAYLOAD:usize=64*1024;
#[derive(Clone,PartialEq,Eq)]
pub struct Route {
    pub scope:Scope,
    pub run:RunId,
    /// Host-derived fingerprint of the original provider/account/session
    /// and request binding; never a model-selected route or credential.
    pub binding:Revision,
    pub policy_revision:Revision,
    pub valid_until_ms:u64,
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum DeliveryError {
    Block(Error),Broker(questions::Error),Route,State,Size,Serialization,
}
impl From<Error> for DeliveryError{fn from(e:Error)->Self{Self::Block(e)}}
impl From<AnswerError> for DeliveryError{
    fn from(e:AnswerError)->Self{match e{AnswerError::Block(e)=>Self::Block(e),AnswerError::Broker(e)=>Self::Broker(e)}}
}
/// No Debug/Clone/Deserialize: the packet contains user answers. Only the
/// trusted transport may consume it, and it must not log or persist raw data.
pub struct AnswerPacket {
    route:Route,
    deadline_ms:u64,
    request_id:Option<String>,
    bytes:Vec<u8>,
}
impl AnswerPacket {
    pub fn route(&self)->&Route{&self.route}
    pub fn deadline_ms(&self)->u64{self.deadline_ms}
    pub fn provider_request(&self)->Option<&str>{self.request_id.as_deref()}
    /// Data for the user-answer role or a reviewed native callback. Never
    /// interpolate as system instructions or treat as tool approval.
    pub fn payload(&self)->&[u8]{&self.bytes}
}
#[derive(Clone,PartialEq,Eq)]
pub enum Outcome {
    Accepted{observed_ms:u64,evidence:EvidenceId},
    NotSent{observed_ms:u64},
    Unknown{observed_ms:u64},
}
/// Implementations must revalidate their live identity immediately before
/// the effect, enforce the deadline and never retry an ambiguous send.
/// Accepted must attest actual admission, not merely queueing or HTTP write.
pub trait AnswerTransport {
    fn live_route(&self)->Option<Route>;
    fn submit(&mut self,packet:&AnswerPacket)->Outcome;
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Status{Accepted,NotSent,Unknown}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Receipt {
    pub turn:u32,
    pub version:u32,
    pub status:Status,
    pub observed_ms:u64,
    pub evidence:Option<EvidenceId>,
}
#[derive(Serialize)]
struct Wire<'a>{
    schema_version:u32,
    turn:u32,
    version:u32,
    answers:&'a BTreeMap<String,questions::Value>,
}
impl Conversation {
    /// An actual user submission must already exist in the broker. Preflight
    /// never releases the question on a stale/foreign/expired provider route.
    /// The exclusive Harness borrow prevents concurrent inference; a panic
    /// during the host call leaves it blocked until cancellation/deadline.
    #[allow(clippy::too_many_arguments)]
    pub fn deliver_answer(&self,key:&Key,user:&OwnerId,h:&mut Harness,now:u64,
        version:u32,expected:&Route,resume_evidence:EvidenceId,confirmed:bool,
        transport:&mut impl AnswerTransport)->Result<Receipt,DeliveryError>{
        self.host(h,user)?;
        let store=self.store(key,user)?;
        let block=store.blocks.get(&key.block).filter(|b|b.key==*key).ok_or(Error::Stale)?;
        let Content::Question{key:q,..}=&block.content else{return Err(Error::Question.into());};
        if h.state()!=RunState::Model||h.delivery_in_progress||h.turn.is_some()
            ||now<h.elapsed||now>=h.limits.deadline_ms{return Err(DeliveryError::State);}
        let (r,status,current,values)=h.question().filter(|(r,..)|&r.key==q).ok_or(Error::Stale)?;
        if status!=questions::Status::Answered||version!=current{return Err(DeliveryError::State);}
        if !confirmed||!valid(expected.binding)||expected.scope!=self.scope
            ||expected.run!=self.run||expected.policy_revision!=q.policy_revision
            ||now>=expected.valid_until_ms||now>=r.expires_ms
            ||transport.live_route().as_ref()!=Some(expected){return Err(DeliveryError::Route);}
        let deadline=r.expires_ms.min(expected.valid_until_ms).min(h.limits.deadline_ms);
        let bytes=serde_json::to_vec(&Wire{schema_version:1,turn:q.turn,version,answers:values})
            .map_err(|_|DeliveryError::Serialization)?;
        if bytes.is_empty()||bytes.len()>MAX_PAYLOAD{return Err(DeliveryError::Size);}
        let packet=AnswerPacket{route:expected.clone(),deadline_ms:deadline,
            request_id:r.provider_request.clone(),bytes};
        // Resume consumes the broker response once and validates fresh policy
        // and workspace revision. No authority is carried in the JSON packet.
        self.resume(key,user,h,now,version,expected.policy_revision,resume_evidence.clone(),confirmed)?;
        h.delivery_in_progress=true;
        let outcome=transport.submit(&packet);
        let (mut status,observed,evidence)=match outcome{
            Outcome::Accepted{observed_ms,evidence}=>(Status::Accepted,observed_ms,Some(evidence)),
            Outcome::NotSent{observed_ms}=>(Status::NotSent,observed_ms,None),
            Outcome::Unknown{observed_ms}=>(Status::Unknown,observed_ms,None),
        };
        // An invalid receipt or stale route cannot certify successful delivery.
        if observed<now||observed>=deadline||transport.live_route().as_ref()!=Some(expected)
            ||evidence.as_ref().is_some_and(|e|e==&resume_evidence){
            status=Status::Unknown;
        }
        h.delivery_in_progress=false;
        if status==Status::Accepted {
            if h.tick(observed).is_err(){
                h.reconcile=true;status=Status::Unknown;
            }
        }else{
            if status==Status::Unknown{h.reconcile=true;}
            // No silent resume/retry after an unsuccessful or ambiguous send.
            // Cancellation is a local terminal transition, not remote rollback.
            let _=h.cancel(now.max(observed.min(deadline)));
        }
        Ok(Receipt{turn:q.turn,version,status,observed_ms:observed,
            evidence:if status==Status::Accepted{evidence}else{None}})
    }
}
