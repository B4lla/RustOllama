//! Client-side protocol owner. One request in flight, no automatic retries,
//! no raw terminal IO or approval fields. Host owns authenticated transport,
//! write/read deadlines and connection closure on any ambiguous delivery.
//! Sampled states are display hints, not permission or execution evidence.
use super::{ConnectionBinding,Error,Response,WireBinding,WireKey,WireStage,MAX_FRAME,VERSION};
use super::super::{SessionKey,Snapshot,Stage};
use serde::Serialize;

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Operation{Status,Open,Confirm,Resume,Stop}
#[derive(Serialize)]
#[serde(tag="op",rename_all="snake_case")]
enum Command{
    Status{},Open{},Confirm{session:WireKey},Resume{session:WireKey},Stop{session:WireKey},
}
#[derive(Serialize)]
struct Request{version:u16,sequence:u64,binding:WireBinding,action:Command}
struct Pending{sequence:u64,operation:Operation,session:Option<SessionKey>}
pub struct Client{
    next_sequence:u64,pending:Option<Pending>,snapshot:Option<Snapshot>,
    last_session:Option<SessionKey>,binding:ConnectionBinding,closed:bool,
}
impl Client{
    pub fn new(binding:ConnectionBinding)->Self{Self{next_sequence:1,pending:None,snapshot:None,last_session:None,binding,closed:false}}
    pub fn binding(&self)->&ConnectionBinding{&self.binding}
    pub fn closed(&self)->bool{self.closed}
    /// Never expose cached actionable state after disconnect or ambiguous IO.
    pub fn snapshot(&self)->Option<&Snapshot>{
        if self.closed||self.pending.is_some(){None}else{self.snapshot.as_ref()}
    }
    pub fn close(&mut self){self.closed=true;self.pending=None;self.snapshot=None;}
    /// Local UI enablement only; server still checks every action and human consent.
    pub fn can_request(&self,operation:Operation)->bool{
        if self.closed||self.pending.is_some(){return false;}
        match operation{
            Operation::Status=>true,
            Operation::Open=>self.snapshot().is_some_and(|s|s.stage==Stage::Idle&&s.session.is_none()),
            Operation::Confirm=>self.snapshot().is_some_and(|s|s.can_confirm),
            Operation::Resume=>self.snapshot().is_some_and(|s|s.can_resume),
            Operation::Stop=>self.snapshot().is_some_and(|s|s.can_stop),
        }
    }
    /// Returns exactly one length-prefixed bounded request. The caller must
    /// close on partial/failed delivery and never resend this frame.
    pub fn request(&mut self,operation:Operation)->Result<Vec<u8>,Error>{
        if self.closed{return Err(Error::Closed);}
        if self.pending.is_some(){return Err(Error::Busy);}
        let state=self.snapshot.as_ref();
        let key=state.and_then(|s|s.session.as_ref());
        let action=match operation{
            Operation::Status=>Command::Status{},
            Operation::Open if state.is_some_and(|s|s.stage==Stage::Idle&&s.session.is_none())=>Command::Open{},
            Operation::Confirm if state.is_some_and(|s|s.can_confirm)=>Command::Confirm{session:WireKey::from(key.ok_or(Error::Session)?)},
            Operation::Resume if state.is_some_and(|s|s.can_resume)=>Command::Resume{session:WireKey::from(key.ok_or(Error::Session)?)},
            Operation::Stop if state.is_some_and(|s|s.can_stop)=>Command::Stop{session:WireKey::from(key.ok_or(Error::Session)?)},
            _=>return Err(Error::Busy),
        };
        let next=self.next_sequence.checked_add(1).ok_or(Error::Limit)?;
        let payload=serde_json::to_vec(&Request{version:VERSION,sequence:self.next_sequence,binding:WireBinding::from(&self.binding),action}).map_err(|_|Error::Frame)?;
        if payload.is_empty()||payload.len()>MAX_FRAME{return Err(Error::Frame);}
        let mut frame=Vec::with_capacity(payload.len()+4);
        frame.extend_from_slice(&(payload.len() as u32).to_be_bytes());frame.extend_from_slice(&payload);
        self.pending=Some(Pending{sequence:self.next_sequence,operation,session:key.cloned()});
        self.next_sequence=next;Ok(frame)
    }
    /// Consumes exactly one already assembled frame. Any malformed, stale,
    /// unexpected or uncorrelated reply permanently poisons this connection.
    pub fn accept(&mut self,frame:&[u8])->Result<&Snapshot,Error>{
        if self.closed{return Err(Error::Closed);}
        let result=self.decode(frame);
        match result{
            Ok(snapshot)=>{
                if let Some(key)=&snapshot.session{self.last_session=Some(key.clone());}
                self.snapshot=Some(snapshot);self.pending=None;
                self.snapshot.as_ref().ok_or(Error::Uncertain)
            }
            Err(e)=>{self.close();Err(e)}
        }
    }
    fn decode(&self,frame:&[u8])->Result<Snapshot,Error>{
        let pending=self.pending.as_ref().ok_or(Error::Sequence)?;
        if frame.len()<5||frame.len()>MAX_FRAME+4{return Err(Error::Frame);}
        let header:[u8;4]=frame[..4].try_into().map_err(|_|Error::Frame)?;
        if u32::from_be_bytes(header) as usize!=frame.len()-4{return Err(Error::Frame);}
        let reply:Response=serde_json::from_slice(&frame[4..]).map_err(|_|Error::Frame)?;
        if reply.version!=VERSION{return Err(Error::Version);}
        if reply.sequence!=pending.sequence{return Err(Error::Sequence);}
        if reply.binding!=WireBinding::from(&self.binding){return Err(Error::Session);}
        let raw=reply.snapshot;
        let stage=match raw.stage{
            WireStage::Idle=>Stage::Idle,WireStage::Review=>Stage::Review,
            WireStage::Preparing=>Stage::Preparing,WireStage::Suspended=>Stage::Suspended,
            WireStage::Interactive=>Stage::Interactive,WireStage::Stopping=>Stage::Stopping,
            WireStage::Uncertain=>Stage::Uncertain,WireStage::RecoveryRequired=>Stage::RecoveryRequired,
        };
        let session=raw.session.map(WireKey::parse).transpose()?;
        if session.as_ref().is_some_and(|key|key.epoch()!=self.binding.epoch()){return Err(Error::Session);}
        if self.snapshot.as_ref().is_some_and(|s|raw.sampled_at_ms<s.sampled_at_ms){return Err(Error::Clock);}
        if raw.disconnected{return Err(Error::Closed);}
        if (stage==Stage::Idle&&session.is_some())||
            (matches!(stage,Stage::Review|Stage::Preparing|Stage::Suspended|Stage::Interactive|Stage::Stopping)&&session.is_none())||
            (raw.can_confirm&&(stage!=Stage::Review||session.is_none()))||
            (raw.can_resume&&(stage!=Stage::Suspended||session.is_none()))||
            (raw.human_input_observed&&(stage!=Stage::Interactive||session.is_none()))||
            (raw.can_stop&&(session.is_none()||matches!(stage,Stage::Idle|Stage::Stopping)))||
            (stage==Stage::Review&&raw.preview_expires_at_ms.is_none())||
            (raw.can_confirm&&raw.preview_expires_at_ms.is_none_or(|t|t<=raw.sampled_at_ms)){
            return Err(Error::Frame);
        }
        match pending.operation{
            Operation::Open=>{
                let key=session.as_ref().ok_or(Error::Session)?;
                if stage!=Stage::Review{return Err(Error::Session);}
                if self.last_session.as_ref().is_some_and(|last|last.epoch()!=key.epoch()||last.serial()>=key.serial()){
                    return Err(Error::Session);
                }
            }
            _=>{
                // Only an explicit Open can introduce a new session. Status
                // may observe release, never adopt a session from elsewhere.
                if session.is_some()&&session!=pending.session{return Err(Error::Session);}
            }
        }
        Ok(Snapshot{session,stage,sampled_at_ms:raw.sampled_at_ms,preview_expires_at_ms:raw.preview_expires_at_ms,
            human_input_observed:raw.human_input_observed,can_confirm:raw.can_confirm,
            can_resume:raw.can_resume,can_stop:raw.can_stop,disconnected:false})
    }
}
#[cfg(test)]
#[allow(clippy::unwrap_used,clippy::expect_used)]
mod tests{
    use super::*;
    use serde_json::{json,Value};
    use ai_domain::OwnerId;
    use crate::{AccountId,claude::manual::EpochId};
    fn binding()->ConnectionBinding{ConnectionBinding::new(OwnerId::parse("owner").unwrap(),AccountId::parse("account").unwrap(),EpochId::parse("epoch").unwrap())}
    fn response(seq:u64,stage:&str,key:Value,now:u64)->Vec<u8>{
        let raw=serde_json::to_vec(&json!({"version":2,"sequence":seq,"binding":WireBinding::from(&binding()),"snapshot":{
            "session":key,"stage":stage,"sampled_at_ms":now,
            "preview_expires_at_ms":if stage=="review"{Some(20)}else{None},
            "human_input_observed":stage=="interactive","can_confirm":stage=="review",
            "can_resume":stage=="suspended","can_stop":matches!(stage,"review"|"suspended"|"interactive"),
            "disconnected":false}})).unwrap();
        let mut frame=(raw.len() as u32).to_be_bytes().to_vec();frame.extend(raw);frame
    }
    fn key(serial:u64)->Value{json!({"epoch":"epoch","serial":serial})}
    fn ready()->Client{
        let mut c=Client::new(binding());c.request(Operation::Status).unwrap();
        c.accept(&response(1,"idle",Value::Null,1)).unwrap();c
    }
    #[test]
    fn typed_ordered_lifecycle_never_sends_raw_input(){
        let mut c=ready();let req=c.request(Operation::Open).unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&req[4..]).unwrap(),
            json!({"version":2,"sequence":2,"binding":WireBinding::from(&binding()),"action":{"op":"open"}}));
        assert!(c.snapshot().is_none());assert_eq!(c.request(Operation::Status),Err(Error::Busy));
        c.accept(&response(2,"review",key(1),2)).unwrap();
        assert_eq!(c.request(Operation::Resume),Err(Error::Busy));
        let req=c.request(Operation::Confirm).unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&req[4..]).unwrap()["action"],
            json!({"op":"confirm","session":key(1)}));
        c.accept(&response(3,"suspended",key(1),3)).unwrap();
        c.request(Operation::Resume).unwrap();c.accept(&response(4,"interactive",key(1),4)).unwrap();
        c.request(Operation::Stop).unwrap();c.accept(&response(5,"idle",Value::Null,5)).unwrap();
        assert_eq!(c.snapshot().unwrap().stage,Stage::Idle);
    }
    #[test]
    fn foreign_session_or_unsolicited_response_poison_client(){
        let mut c=ready();c.request(Operation::Status).unwrap();
        assert_eq!(c.accept(&response(2,"review",key(1),2)),Err(Error::Session));
        assert!(c.closed());assert!(c.snapshot().is_none());
        let mut c=ready();assert_eq!(c.accept(&response(2,"idle",Value::Null,2)),Err(Error::Sequence));
        assert!(c.closed());
    }
    #[test]
    fn malformed_or_rollback_response_closes_without_retry(){
        let mut c=ready();c.request(Operation::Status).unwrap();
        assert_eq!(c.accept(&response(2,"idle",Value::Null,0)),Err(Error::Clock));
        assert_eq!(c.request(Operation::Status),Err(Error::Closed));
        let mut c=ready();c.request(Operation::Status).unwrap();
        let mut bad=response(2,"idle",Value::Null,2);bad.push(0);
        assert_eq!(c.accept(&bad),Err(Error::Frame));assert!(c.closed());
    }
    #[test]
    fn foreign_account_or_worker_reply_poison_client(){
        for field in ["account","epoch","owner"]{
            let mut c=ready();c.request(Operation::Status).unwrap();
            let original=response(2,"idle",Value::Null,2);
            let mut raw:Value=serde_json::from_slice(&original[4..]).unwrap();
            raw["binding"][field]=json!("foreign");
            let body=serde_json::to_vec(&raw).unwrap();
            let mut frame=(body.len() as u32).to_be_bytes().to_vec();frame.extend(body);
            assert_eq!(c.accept(&frame),Err(Error::Session));
            assert!(c.closed());assert!(!c.can_request(Operation::Open));
        }
    }
    #[test]
    fn first_session_cannot_claim_another_epoch_and_actions_follow_snapshot(){
        let mut c=Client::new(binding());
        assert!(!c.can_request(Operation::Open));assert!(c.can_request(Operation::Status));
        c.request(Operation::Status).unwrap();assert!(!c.can_request(Operation::Status));
        c.accept(&response(1,"idle",Value::Null,1)).unwrap();assert!(c.can_request(Operation::Open));
        c.request(Operation::Open).unwrap();
        assert_eq!(c.accept(&response(2,"review",json!({"epoch":"foreign","serial":1}),2)),Err(Error::Session));
        assert!(c.closed());
    }
    #[test]
    fn released_session_serial_cannot_be_reused(){
        let mut c=ready();c.request(Operation::Open).unwrap();
        c.accept(&response(2,"review",key(1),2)).unwrap();
        c.request(Operation::Stop).unwrap();c.accept(&response(3,"idle",Value::Null,3)).unwrap();
        c.request(Operation::Open).unwrap();
        assert_eq!(c.accept(&response(4,"review",key(1),4)),Err(Error::Session));
        assert!(c.closed());
    }
}

/// Desktop-facing lifecycle over the actual consuming IPC transports.
pub mod desktop;

#[cfg(all(target_os="linux",feature="claude-linux-ipc-lab"))]
pub mod linux;

#[cfg(all(windows,feature="claude-windows-ipc-lab"))]
pub mod windows;
