//! F18 typed MCP authorization profile. This is not a generic HTTP adapter,
//! credential export or physical launch. It binds the existing F01 durable
//! reservation and reviewed MCP session to the existing F18 grant lifecycle.
//! Only authenticated principal-local code may supply these metadata objects.
//! Generic connector execution/completion is deliberately unavailable for MCP
//! until a specialized, correlated supervisor and custody path are installed.
use super::{Access, AccountKey, CredentialRef, Dispatch, Error, Grant, Hash, Job, Limits, Node, Operation, Service, ResultMetadata, Outcome,
    connector_adapter::ConnectorOperation};
use ai_tool_broker::{Action, connectors::invocation::{MAX_OUTPUT_BYTES,
    dispatcher::{f01::Reservation, mcp::{Call, Session}}}};
use sha2::{Digest,Sha256};

const MAX_TTL_MS:u64=60_000;
fn field(h:&mut Sha256,b:&[u8]) { h.update((b.len() as u64).to_be_bytes());h.update(b); }
fn id(s:&str)->bool{
    !s.is_empty()&&s.len()<=128&&s.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'_'|b'-'))
}
fn hex(hash:Hash)->String {
    use std::fmt::Write;
    let mut s=String::with_capacity(64);
    for b in hash {let _=write!(s,"{b:02x}");}s
}

/// Opaque operation identity. Holds only reviewed metadata, never OAuth
/// tokens, arguments, URLs, schema bodies or tool output. No serde or IPC.
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct McpOperation {
    reservation:Reservation,
    session:Session,
    credential:CredentialRef,
    deadline_ms:u64,
    max_output_bytes:u64,
    digest:Hash,
}
impl McpOperation {
    /// F01 declaration must be independently authenticated and durably
    /// reserved by the host; constructing this object does not prove that.
    /// Restrict first profile to reviewed reads and an exact principal-owned
    /// credential account. No implicit mapping from login name to account.
    pub fn new(r:&Reservation,s:&Session,credential:&CredentialRef,
        now:u64,max_output_bytes:u64)->Result<Self,Error>{
        let i=&r.intent;let p=&r.live;let review=&i.review;
        let fingerprint=hex(review.request.fingerprint);
        let deadline=i.approval_expires_ms.min(review.deadline_ms);
        if i.scope.conversation.is_none()||i.scope.project.is_none()
            ||i.scope!=p.scope||i.run!=p.run||review.request.scope!=i.scope
            ||review.request.action!=Action::Read||review.id==0||review.turn==0
            ||i.key.connector!=p.binding.key.connector||i.key.account!=p.binding.key.account
            ||i.target_sha256!=p.binding.target_sha256||p.binding!=s.binding
            ||p.permission_revision!=i.permission_revision||i.permission_revision==0
            ||p.binding.policy_revision==0||s.incarnation==[0;32]
            ||!matches!(s.protocol_revision.as_str(),"2025-06-18"|"2025-11-25"|"2026-07-28")
            ||!matches!(i.key.connector.as_str(),"vercel"|"neon"|"stripe")
            ||credential.service!=Service::Connector||credential.id==[0;32]||credential.generation==0
            ||credential.account.owner!=i.scope.owner
            ||credential.account.provider.as_str()!=i.key.connector
            ||credential.account.account.as_str()!=i.key.account
            ||[p.account_epoch,p.catalog_no,p.activation_version,p.exposure_version].contains(&0)
            ||[&p.installation_id,&p.account_id,&p.tool_id,&p.actor_ref].iter().any(|v|!id(v))
            ||[review.request.fingerprint,review.schema_sha256,review.arguments_sha256,
                i.target_sha256,p.policy_hash,p.binding.manifest_sha256].contains(&[0;32])
            ||p.workspace_revision.is_none_or(|v|v==[0;32])
            ||r.call_id!=format!("call_{fingerprint}")||r.idempotency_key!=format!("mcp_{fingerprint}")
            ||r.approval_id!=format!("approval_{fingerprint}")
            ||r.created_ms!=i.approval_issued_ms||r.dispatch_ms<r.created_ms
            ||r.dispatch_ms>now||i.approval_expires_ms>review.deadline_ms
            ||deadline.checked_sub(now).is_none_or(|d|d==0||d>MAX_TTL_MS)
            ||!(1..=MAX_OUTPUT_BYTES as u64).contains(&max_output_bytes) {
            return Err(Error::Denied);
        }
        let mut h=Sha256::new();
        h.update(b"rustollama.f18.mcp.read.v1");
        for v in [i.scope.owner.as_str(),i.scope.workspace.as_str(),
            i.scope.project.as_ref().map_or("",|x|x.as_str()),
            i.scope.conversation.as_ref().map_or("",|x|x.as_str()),
            i.run.as_str(),p.session.as_str(),i.key.connector.as_str(),i.key.account.as_str(),
            i.key.name.as_str(),i.key.version.as_str(),p.installation_id.as_str(),
            p.account_id.as_str(),p.tool_id.as_str(),p.actor_ref.as_str(),
            r.call_id.as_str(),r.idempotency_key.as_str(),r.approval_id.as_str(),
            s.protocol_revision.as_str(),credential.account.owner.as_str(),
            credential.account.provider.as_str(),credential.account.account.as_str()] {
            field(&mut h,v.as_bytes());
        }
        for v in [review.request.fingerprint,review.schema_sha256,review.arguments_sha256,
            i.target_sha256,p.policy_hash,p.binding.manifest_sha256,p.workspace_revision.ok_or(Error::Scope)?,
            s.incarnation,credential.id] { h.update(v); }
        h.update([match p.binding.environment {
            ai_tool_broker::connectors::Environment::Development=>1,
            ai_tool_broker::connectors::Environment::Test=>2,
            ai_tool_broker::connectors::Environment::Production=>3,
        }]);
        for v in [review.id,review.turn,p.account_epoch,p.catalog_no,p.activation_version,
            p.exposure_version,p.binding.policy_revision,i.permission_revision,credential.generation,
            r.created_ms,r.dispatch_ms,i.approval_issued_ms,i.approval_expires_ms,
            review.deadline_ms,deadline,max_output_bytes] {h.update(v.to_be_bytes());}
        Ok(Self{reservation:r.clone(),session:s.clone(),credential:credential.clone(),
            deadline_ms:deadline,max_output_bytes,digest:h.finalize().into()})
    }
    pub fn digest(&self)->Hash{self.digest}
    /// Immutable reviewed identity for the authenticated host's independent F18 consent.
    pub fn reservation(&self)->&Reservation{&self.reservation}
    pub fn account(&self)->&AccountKey{&self.credential.account}
    pub fn deadline_ms(&self)->u64{self.deadline_ms}
    pub fn fingerprint(&self)->Hash{self.reservation.intent.review.request.fingerprint}
    pub fn operation(&self)->Operation{Operation::Connector(ConnectorOperation::from_mcp(self.clone()))}
    pub fn matches_reservation(&self,r:&Reservation)->bool{&self.reservation==r}
    /// Factory for the existing F18 review/issue/redeem path. All normal
    /// F18 authentication, lease, node, conflict and approval checks remain.
    pub fn access(&self,node:Node,job:Job,limits:Limits,now:u64)->Result<Access,Error>{
        let a=Access{node,job,limits,credential:self.credential.clone(),
            operation:self.operation(),policy_revision:self.reservation.live.policy_hash};
        if !self.valid_access(&a,now){return Err(Error::Scope);}
        Ok(a)
    }
    pub(super) fn valid_access(&self,a:&Access,now:u64)->bool{
        let r=&self.reservation;let i=&r.intent;let p=&r.live;
        now>=r.dispatch_ms&&now<self.deadline_ms&&a.credential==self.credential
            &&a.policy_revision==p.policy_hash&&a.job.run==i.run
            &&a.job.scope.owner==i.scope.owner&&a.job.scope.workspace==i.scope.workspace
            &&a.job.scope.project==i.scope.project
            &&Some(&a.job.scope.conversation)==i.scope.conversation.as_ref()
            &&Some(a.job.revision)==p.workspace_revision
            &&a.job.fence>0&&a.job.deadline_ms>now
            &&a.limits.effect_ms>0&&a.limits.effect_ms<=MAX_TTL_MS
            &&a.limits.max_result_bytes>0&&a.limits.max_result_bytes<=self.max_output_bytes
            &&matches!(&a.operation,Operation::Connector(op) if op.mcp()==Some(self))
    }
    /// Correlate a real redeemed F18 dispatch; this is not itself a launch.
    pub fn matches_dispatch(&self,d:&Dispatch,now:u64)->bool{
        self.valid_access(d.access(),now)&&d.grant().audience==d.access().node
            &&now<d.deadline_ms()&&d.deadline_ms()<=self.deadline_ms
            &&d.deadline_ms()<=d.grant().expires_ms
    }
    /// Check the exact authorized F10 Call before a future specialized
    /// supervisor sends it. Does NOT create a launch ticket or grant.
    pub fn matches_call(&self,call:&Call<'_>,now:u64)->bool{
        let i=&self.reservation.intent;
        now>=self.reservation.dispatch_ms&&now<call.deadline_ms&&call.deadline_ms<=self.deadline_ms
            &&call.session==&self.session&&call.request_id==self.fingerprint()
            &&call.name==i.key.name&&call.arguments.len()<=64*1024
            &&<[u8;32]>::from(Sha256::digest(call.arguments.as_bytes()))==i.review.arguments_sha256
            &&call.max_output_bytes>0&&call.max_output_bytes as u64<=self.max_output_bytes
    }
}


/// Trusted, principal-local terminal observation. It is not a wire response.
/// Evidence must come from actual cleanup/effects and cost verification.
/// The consumer must attest redaction of the bounded output independently.
pub struct TerminalEvidence {
    pub grant: Grant,
    pub operation: Hash,
    pub audit: ai_tool_broker::connectors::invocation::Output,
    pub effects_resolved: bool,
    pub zero_additional_cost: bool,
    pub redaction_verified: bool,
}
impl TerminalEvidence {
    pub(super) fn checked(&self,op:&McpOperation,d:&Dispatch,now:u64)->Result<ResultMetadata,Error>{
        use ai_tool_broker::connectors::invocation::Outcome as F10;
        if !op.matches_dispatch(d,now)||self.grant!=d.grant()||self.operation!=op.digest()
            ||self.audit.fingerprint!=op.fingerprint()
            ||self.audit.call!=op.reservation.intent.review.id
            ||self.audit.output_sha256==[0;32]
            ||self.audit.output_bytes as u64>d.access().limits.max_result_bytes
            ||!self.effects_resolved||!self.zero_additional_cost||!self.redaction_verified{
            return Err(Error::Evidence);
        }
        let outcome=match self.audit.outcome{
            F10::Completed=>Outcome::Completed,F10::FailedClean=>Outcome::FailedClean,
            F10::CancelledClean=>Outcome::CancelledClean,F10::Ambiguous=>return Err(Error::Evidence),
        };
        Ok(ResultMetadata{grant:self.grant,outcome,evidence:self.audit.evidence.clone(),
            result_sha256:self.audit.output_sha256,result_bytes:self.audit.output_bytes as u64,
            tokens:None,zero_additional_cost:true,redaction_verified:true,effects_resolved:true})
    }
}
/// Stage only into the authenticated local supervisor. No network/process
/// start inside stage; the F10 Call and F18 registered stop must be checked
/// at actual I/O. No generic secret getter, IPC or reusable token handoff.
pub trait Custody {
    fn stage(&mut self,op:&McpOperation,secret:&[u8],
        stop:super::supervised::StopObservation)->Result<(),()>;
}

/// Host-local handoff between the durable journal producer and the SDK route.
/// Single thread by design: the dispatcher runs on a dedicated blocking
/// host thread. The F01 checkpoint must NOT borrow this slot recursively;
/// it uses independently held grant/stop metadata. No secret in this slot.
pub mod route;


#[cfg(feature="connector-mcp-oauth")]
pub mod oauth;

#[cfg(feature="connector-mcp-oauth")]
pub mod discovery;
