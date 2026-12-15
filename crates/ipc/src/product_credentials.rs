//! Read-only product credential status and account inventory.
//! No activation, login, secret, credential locator or recovery approval.
use crate::control::ControlError;
use ai_domain::JobId;
pub const VERSION: u32 = 1;
pub const PAGE_LIMIT: u32 = 8;
#[derive(Clone, Copy, Debug, PartialEq, Eq, prost::Enumeration)]
#[repr(i32)]
pub enum Operation {
    Unknown = 0,
    Status = 1,
    Accounts = 2,
    /// Latest epoch per account, compatible with the PR32 catalogue.
    CurrentAccounts = 3,
    /// Exact historical account lookup, never activation.
    Account = 4,
    /// Redacted diagnostic only; never activation or login.
    ClaudeDiagnostic = 5,
    /// Local native profile catalogue, separate from registered accounts.
    ClaudeProfiles = 6,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, prost::Enumeration)]
#[repr(i32)]
pub enum State {
    Unknown = 0,
    Suspended = 1,
    Recovery = 2,
    Unavailable = 3,
    /// Broker available with no held dispatch; not provider login proof.
    Ready = 4,
}
#[derive(Clone, PartialEq, prost::Message)]
pub struct Request {
    #[prost(uint32, tag = "1")]
    pub version: u32,
    #[prost(uint64, tag = "2")]
    pub sequence: u64,
    #[prost(enumeration = "Operation", tag = "3")]
    pub operation: i32,
    /// Keyset cursor for Accounts; exact account ID for Account.
    #[prost(string, tag = "4")]
    pub after_id: String,
    #[prost(uint64, tag = "5")]
    pub after_epoch: u64,
}
#[derive(Clone, PartialEq, prost::Message)]
pub struct Account {
    #[prost(string, tag = "1")]
    pub id: String,
    #[prost(uint64, tag = "2")]
    pub epoch: u64,
    #[prost(string, tag = "3")]
    pub provider: String,
    #[prost(string, tag = "4")]
    pub billing: String,
    #[prost(uint64, tag = "5")]
    pub bound_ms: u64,
    #[prost(uint64, optional, tag = "6")]
    pub revoked_ms: Option<u64>,
}
/// Diagnostic only: a local CLI claim, not identity, entitlement, or
/// a canonical registered account epoch. No provider identifiers or paths.
#[derive(Clone, PartialEq, prost::Message)]
pub struct ClaudeDiagnostic {
    #[prost(string, tag="1")]
    pub profile_id:String,
    #[prost(string, tag="2")]
    pub login:String,
    #[prost(string, tag="3")]
    pub plan:String,
    #[prost(bool, tag="4")]
    pub identity_present:bool,
    #[prost(bool, tag="5")]
    pub expiry_present:bool,
    #[prost(uint32, tag="6")]
    pub remaining_ms:u32,
}
/// Native profile metadata only. Neither filesystem readiness nor the
/// local identifier proves login, isolation or a registered account.
#[derive(Clone, PartialEq, prost::Message)]
pub struct ClaudeProfile {
    #[prost(string, tag="1")]
    pub profile_id:String,
    #[prost(bool, tag="2")]
    pub paths_available:bool,
    #[prost(bool, tag="3")]
    pub private_paths_ready:bool,
}
#[derive(Clone, PartialEq, prost::Message)]
pub struct Reply {
    #[prost(uint32, tag = "1")]
    pub version: u32,
    #[prost(uint64, tag = "2")]
    pub sequence: u64,
    #[prost(enumeration = "State", tag = "3")]
    pub state: i32,
    #[prost(message, repeated, tag = "4")]
    pub accounts: Vec<Account>,
    #[prost(bool, tag = "5")]
    pub more: bool,
    #[prost(message, optional, tag="6")]
    pub claude_diagnostic:Option<ClaudeDiagnostic>,
    #[prost(message, repeated, tag="7")]
    pub claude_profiles:Vec<ClaudeProfile>,
}
/// A validated live page of local profile metadata. Not a stable catalog
/// snapshot; a new request must recheck the current host and native lease.
pub struct ClaudeProfilePage{
    profiles:Vec<ClaudeProfile>,
    more:bool,
}
impl ClaudeProfilePage{
    pub fn from_reply(request:&Request,reply:Reply)->Result<Self,ControlError>{
        if validate_request(request)?!=Operation::ClaudeProfiles{return Err(ControlError::Invalid);}
        validate_reply(request,&reply)?;
        if reply.state!=State::Suspended as i32{return Err(ControlError::Unavailable);}
        Ok(Self{profiles:reply.claude_profiles,more:reply.more})
    }
    pub fn profiles(&self)->&[ClaudeProfile]{&self.profiles}
    pub fn next_after(&self)->Option<&str>{
        if !self.more{return None;}
        self.profiles.last().map(|row|row.profile_id.as_str())
    }
}
/// Client-side lifetime starts before the exchange, never after receipt.
pub struct ClaudeDiagnosticSnapshot{
    diagnostic:ClaudeDiagnostic,
    requested_at:std::time::Instant,
}
impl ClaudeDiagnosticSnapshot{
    pub fn from_reply(request:&Request,reply:Reply,requested_at:std::time::Instant)->Result<Self,ControlError>{
        if validate_request(request)?!=Operation::ClaudeDiagnostic{return Err(ControlError::Invalid);}
        validate_reply(request,&reply)?;
        let diagnostic=reply.claude_diagnostic.ok_or(ControlError::Unavailable)?;
        let sample=Self{diagnostic,requested_at};
        if sample.current(&request.after_id).is_none(){return Err(ControlError::Unavailable);}
        Ok(sample)
    }
    pub fn remaining(&self)->std::time::Duration{
        std::time::Duration::from_millis(u64::from(self.diagnostic.remaining_ms)).saturating_sub(self.requested_at.elapsed())
    }
    pub fn current(&self,profile_id:&str)->Option<&ClaudeDiagnostic>{
        (profile_id==self.diagnostic.profile_id&&
            self.requested_at.elapsed()<std::time::Duration::from_millis(u64::from(self.diagnostic.remaining_ms)))
            .then_some(&self.diagnostic)
    }
}
fn valid_id(id: &str) -> bool {
    JobId::parse(id).is_ok()
}
pub fn validate_request(r: &Request) -> Result<Operation, ControlError> {
    if r.version != VERSION || r.sequence == 0 {
        return Err(ControlError::Invalid);
    }
    let op = Operation::try_from(r.operation).map_err(|_| ControlError::Unsupported)?;
    let empty = r.after_id.is_empty() && r.after_epoch == 0;
    match op {
        Operation::Status if empty => Ok(op),
        Operation::Accounts if empty || (valid_id(&r.after_id) && r.after_epoch > 0) => Ok(op),
        Operation::CurrentAccounts if empty || (valid_id(&r.after_id) && r.after_epoch == 0) => Ok(op),
        Operation::Account if valid_id(&r.after_id) && r.after_epoch > 0 => Ok(op),
        Operation::ClaudeDiagnostic if valid_id(&r.after_id) && r.after_epoch==0 => Ok(op),
        Operation::ClaudeProfiles if empty||(valid_id(&r.after_id)&&r.after_epoch==0)=>Ok(op),
        _ => Err(ControlError::Invalid),
    }
}
pub fn validate_reply(request: &Request, r: &Reply) -> Result<(), ControlError> {
    let op = validate_request(request)?;
    if r.version != VERSION || r.sequence != request.sequence {
        return Err(ControlError::Invalid);
    }
    let state = State::try_from(r.state).map_err(|_| ControlError::Invalid)?;
    if op==Operation::ClaudeProfiles{
        if !r.accounts.is_empty()||r.claude_diagnostic.is_some()||
            r.claude_profiles.len()>PAGE_LIMIT as usize||
            (r.more&&r.claude_profiles.len()!=PAGE_LIMIT as usize){
            return Err(ControlError::Invalid);
        }
        if state==State::Unavailable{
            return if r.claude_profiles.is_empty()&&!r.more{Ok(())}else{Err(ControlError::Invalid)};
        }
        if state!=State::Suspended{return Err(ControlError::Invalid);}
        let mut previous=request.after_id.as_str();
        for row in &r.claude_profiles{
            if !valid_id(&row.profile_id)||row.profile_id.as_str()<=previous||
                (row.private_paths_ready&&!row.paths_available){
                return Err(ControlError::Invalid);
            }
            previous=&row.profile_id;
        }
        return Ok(());
    }
    if !r.claude_profiles.is_empty(){return Err(ControlError::Invalid);}
    if state == State::Unknown
        || r.accounts.len() > PAGE_LIMIT as usize
        || (r.more && r.accounts.len() != PAGE_LIMIT as usize)
        || ((state == State::Unavailable || op == Operation::Status)
            && (!r.accounts.is_empty() || r.more))
    {
        return Err(ControlError::Invalid);
    }
    if op==Operation::ClaudeDiagnostic{
        if !r.accounts.is_empty()||r.more{return Err(ControlError::Invalid);}
        return match (state,&r.claude_diagnostic){
            (State::Unavailable,None)=>Ok(()),
            (State::Suspended,Some(d)) if d.profile_id==request.after_id
                &&(1..=30_000).contains(&d.remaining_ms)
                &&matches!(d.login.as_str(),"signed_out"|"reported_claude_ai"|"other_method"|"unknown")
                &&matches!(d.plan.as_str(),"free"|"pro"|"max"|"ultra"|"team"|"enterprise"|"unknown")
                &&(d.login=="reported_claude_ai"||(d.plan=="unknown"&&!d.identity_present&&!d.expiry_present))=>Ok(()),
            _=>Err(ControlError::Invalid),
        };
    }
    if r.claude_diagnostic.is_some(){return Err(ControlError::Invalid);}
    if op == Operation::Account && (r.more || r.accounts.len() > 1) {
        return Err(ControlError::Invalid);
    }
    let mut previous = (request.after_id.as_str(), request.after_epoch);
    for a in &r.accounts {
        if !valid_id(&a.id)
            || a.epoch == 0
            || if op == Operation::Account {
                a.id != request.after_id || a.epoch != request.after_epoch
            } else if op == Operation::CurrentAccounts {
                a.id.as_str() <= previous.0
            } else {
                (a.id.as_str(), a.epoch) <= previous
            }
            || !matches!(a.provider.as_str(), "codex" | "claude" | "local" | "other")
            || !matches!(a.billing.as_str(), "subscription" | "local" | "api")
            || a.revoked_ms.is_some_and(|at| at < a.bound_ms)
        {
            return Err(ControlError::Invalid);
        }
        previous = (a.id.as_str(), a.epoch);
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_profile_client_distinguishes_empty_from_unavailable(){
        let q=Request{version:VERSION,sequence:1,operation:Operation::ClaudeProfiles as i32,..Default::default()};
        let mut r=Reply{version:VERSION,sequence:1,state:State::Unavailable as i32,..Default::default()};
        assert!(ClaudeProfilePage::from_reply(&q,r.clone()).is_err());
        r.state=State::Suspended as i32;
        let empty=ClaudeProfilePage::from_reply(&q,r.clone()).expect("valid empty page");
        assert!(empty.profiles().is_empty());assert!(empty.next_after().is_none());
        for i in 1..=PAGE_LIMIT{
            r.claude_profiles.push(ClaudeProfile{profile_id:format!("p-{i}"),
                paths_available:true,private_paths_ready:false});
        }
        r.more=true;
        let page=ClaudeProfilePage::from_reply(&q,r).expect("valid page");
        assert_eq!(page.next_after(),Some("p-8"));
    }
    #[test]
    fn native_profiles_are_paged_separately_and_fail_closed(){
        let q=Request{version:VERSION,sequence:1,operation:Operation::ClaudeProfiles as i32,
            after_id:"a".into(),..Default::default()};
        let mut r=Reply{version:VERSION,sequence:1,state:State::Suspended as i32,
            claude_profiles:vec![ClaudeProfile{profile_id:"b".into(),paths_available:true,private_paths_ready:true}],
            ..Default::default()};
        assert!(validate_reply(&q,&r).is_ok());
        r.claude_profiles[0].paths_available=false;
        assert!(validate_reply(&q,&r).is_err());
        r.claude_profiles[0].private_paths_ready=false;
        assert!(validate_reply(&q,&r).is_ok());
        r.claude_profiles[0].profile_id="a".into();
        assert!(validate_reply(&q,&r).is_err());
        r.claude_profiles[0].profile_id="b".into();
        r.more=true;assert!(validate_reply(&q,&r).is_err());r.more=false;
        r.state=State::Ready as i32;assert!(validate_reply(&q,&r).is_err());
        r.state=State::Unavailable as i32;assert!(validate_reply(&q,&r).is_err());
        r.claude_profiles.clear();assert!(validate_reply(&q,&r).is_ok());
        r.state=State::Suspended as i32;
        assert!(validate_reply(&q,&r).is_ok()); // valid empty page differs from unavailable
        let ordinary=Request{operation:Operation::CurrentAccounts as i32,..q};
        r.claude_profiles.push(ClaudeProfile{profile_id:"b".into(),paths_available:true,private_paths_ready:true});
        assert!(validate_reply(&ordinary,&r).is_err());
    }
    #[test]
    fn native_diagnostic_is_exact_read_only_and_bounded(){
        let q=Request{version:VERSION,sequence:1,operation:Operation::ClaudeDiagnostic as i32,
            after_id:"one".into(),..Default::default()};
        let mut r=Reply{version:VERSION,sequence:1,state:State::Suspended as i32,
            claude_diagnostic:Some(ClaudeDiagnostic{profile_id:"one".into(),login:"reported_claude_ai".into(),
                plan:"max".into(),identity_present:true,expiry_present:false,remaining_ms:10_000}),..Default::default()};
        assert!(validate_reply(&q,&r).is_ok());
        let Some(d)=r.claude_diagnostic.as_mut()else{panic!("missing diagnostic");};
        d.profile_id="two".into();
        assert!(validate_reply(&q,&r).is_err());
        let Some(d)=r.claude_diagnostic.as_mut()else{panic!("missing diagnostic");};
        d.profile_id="one".into();d.remaining_ms=30_001;
        assert!(validate_reply(&q,&r).is_err());
        let Some(d)=r.claude_diagnostic.as_mut()else{panic!("missing diagnostic");};
        d.remaining_ms=100;d.login="signed_out".into();
        assert!(validate_reply(&q,&r).is_err());
        r.claude_diagnostic=None;r.state=State::Unavailable as i32;
        assert!(validate_reply(&q,&r).is_ok());
    }
    #[test]
    fn client_diagnostic_cannot_outlive_exchange_or_change_profile(){
        use std::time::{Duration,Instant};
        let q=Request{version:VERSION,sequence:1,operation:Operation::ClaudeDiagnostic as i32,
            after_id:"one".into(),..Default::default()};
        let r=Reply{version:VERSION,sequence:1,state:State::Suspended as i32,
            claude_diagnostic:Some(ClaudeDiagnostic{profile_id:"one".into(),login:"signed_out".into(),
                plan:"unknown".into(),identity_present:false,expiry_present:false,remaining_ms:10_000}),..Default::default()};
        let sample=ClaudeDiagnosticSnapshot::from_reply(&q,r.clone(),Instant::now())
            .expect("fresh exact diagnostic");
        assert!(sample.current("one").is_some());
        assert!(sample.current("two").is_none());
        assert!(ClaudeDiagnosticSnapshot::from_reply(&q,r.clone(),Instant::now()-Duration::from_secs(11)).is_err());
        let ordinary=Request{operation:Operation::CurrentAccounts as i32,after_id:String::new(),..q};
        assert!(validate_reply(&ordinary,&r).is_err());
    }
    #[test]
    fn current_catalogue_is_compatible_and_rejects_duplicate_ids() {
        let q = Request { version: VERSION, sequence: 1, operation: 3, ..Default::default() };
        assert_eq!(validate_request(&q).ok(), Some(Operation::CurrentAccounts));
        let old_exact = Request { after_id: "a".into(), after_epoch: 2, ..q.clone() };
        assert!(validate_request(&old_exact).is_err());
        let row = Account { id: "a".into(), epoch: 2, provider: "codex".into(), billing: "subscription".into(), bound_ms: 10, revoked_ms: None };
        let mut r = Reply { version: VERSION, sequence: 1, state: State::Ready as i32, accounts: vec![row.clone()], more: false, ..Default::default() };
        assert!(validate_reply(&q, &r).is_ok());
        r.accounts.push(Account { epoch: 3, ..row });
        assert!(validate_reply(&q, &r).is_err());
    }
    #[test]
    fn ready_inventory_remains_metadata_only() {
        let q = Request { version: VERSION, sequence: 1, operation: Operation::Status as i32, ..Default::default() };
        let mut r = Reply { version: VERSION, sequence: 1, state: State::Ready as i32, ..Default::default() };
        assert!(validate_reply(&q, &r).is_ok());
        r.more = true;
        assert!(validate_reply(&q, &r).is_err());
    }
    #[test]
    fn exact_lookup_cannot_return_another_account_or_epoch() {
        let q = Request {
            version: VERSION, sequence: 1, operation: Operation::Account as i32,
            after_id: "a".into(), after_epoch: 2,
        };
        let row = Account {
            id: "a".into(), epoch: 2, provider: "codex".into(),
            billing: "subscription".into(), bound_ms: 10, revoked_ms: None,
        };
        let mut r = Reply {
            version: VERSION, sequence: 1, state: State::Suspended as i32,
            accounts: vec![row.clone()], more: false,
            ..Default::default()
        };
        assert!(validate_reply(&q, &r).is_ok());
        r.accounts[0].epoch = 3;
        assert!(validate_reply(&q, &r).is_err());
        r.accounts[0] = row.clone();
        r.accounts[0].id = "b".into();
        assert!(validate_reply(&q, &r).is_err());
        r.accounts[0] = row.clone();
        r.accounts.push(row);
        assert!(validate_reply(&q, &r).is_err());
        r.accounts.clear();
        assert!(validate_reply(&q, &r).is_ok());
        let missing = Request { after_epoch: 0, ..q };
        assert!(validate_request(&missing).is_err());
    }
    #[test]
    fn refuses_uncorrelated_or_nonmonotonic_pages() {
        let q = Request {
            version: VERSION,
            sequence: 1,
            operation: Operation::Accounts as i32,
            after_id: "a".into(),
            after_epoch: 1,
        };
        let row = Account {
            id: "a".into(),
            epoch: 2,
            provider: "codex".into(),
            billing: "subscription".into(),
            bound_ms: 10,
            revoked_ms: None,
        };
        let mut r = Reply {
            version: VERSION,
            sequence: 1,
            state: State::Suspended as i32,
            accounts: vec![row.clone()],
            more: false,
            ..Default::default()
        };
        assert!(validate_reply(&q, &r).is_ok());
        r.accounts.push(row);
        assert!(validate_reply(&q, &r).is_err());
        r.accounts.pop();
        r.more = true;
        assert!(validate_reply(&q, &r).is_err());
        r.more = false;
        r.sequence = 2;
        assert!(validate_reply(&q, &r).is_err());
    }
}
