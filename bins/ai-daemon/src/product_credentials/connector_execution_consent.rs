//! Bind independently observed F18 execution and existing HTTPS authority
//! to the same foreground consent channel. No manufactured scheduler/node
//! state, terminal facts, costs or credentials. All source observations must
//! originate in the authenticated principal's actual supervisors.
use super::{ProductCredentials,connector_consent::ScopedConsent};
use crate::connector_dispatch_backend::resident::oauth_authority::{
    LocalHost,ApprovedAccess,RemoteAccount,LocalService};
use ai_provider_gateway::credential_broker::{
    Access,Live,Node,Job,Limits,Grant,
    host::{Clock,Error as HostError,SystemClock},
    mcp_adapter::{McpOperation,TerminalEvidence,oauth::Observations}};
use ai_tool_broker::{Action,Approval,Policy,Request,Scope,connector_session::{Host,Error as ProtocolError},
    connectors::invocation::{Output,dispatcher::{JournalError,f01::Reservation,mcp::{Session,remote::Authority}}}};
use ai_tool_broker::mcp_discovery::Target;
use ai_domain::{EvidenceId,RunId};
use std::{cell::RefCell,rc::Rc};
use sha2::{Digest,Sha256};
type Result<T>=std::result::Result<T,JournalError>;

/// Existing live observations, not another grant or consent interface.
/// An implementation must obtain Node/Job/fence from the real execution
/// owner and terminal facts from physical supervision, not from IPC claims.
pub trait ExecutionSource:Observations+Clock{
    fn actor(&self,scope:&Scope,run:&RunId,now:u64)->Result<String>;
    fn execution(&mut self,operation:&McpOperation,now:u64)->Result<(Node,Job,Limits)>;
    fn physical_terminal(&mut self,operation:&McpOperation,grant:&Grant,output:&Output,now:u64)
        ->Result<TerminalEvidence>;
    fn delivery(&self,r:&Reservation,op:&McpOperation,g:&Grant,o:&Output,now:u64)->Result<()>;
}
type Consent=Rc<RefCell<ScopedConsent>>;
fn hex(hash:[u8;32])->String{
    use std::fmt::Write as _;
    let mut s=String::new();for b in hash{let _=write!(s,"{b:02x}");}s
}
fn available(c:&Consent)->bool{
    c.try_borrow_mut().is_ok_and(|mut c|c.channel().available())
}
fn fresh(floor:u64,deadline:u64)->Result<u64>{
    let now=SystemClock.now_ms().map_err(|_|JournalError)?;
    if now<floor||now>=deadline{return Err(JournalError);}Ok(now)
}
pub(super) fn live_exact(access:&Access,live:&Live,now:u64)->bool{
    &live.access==access&&live.observed_ms<=now&&now<live.valid_until_ms
        &&now<access.job.deadline_ms&&live.authenticated_peer&&live.node_online
        &&live.job_active&&live.credential_current&&live.principal_ready&&live.target_reviewed
        &&live.provider.is_none()
}
/// F18 review binds the original F01 reservation PLUS the independently
/// observed node, scheduler lease and resource limits. A network approval
/// or the earlier F10 review cannot be replayed as this request.
pub fn access_request(op:&McpOperation,access:&Access)->Request{
    let mut h=Sha256::new();h.update(b"rustollama.product.mcp.f18-consent.v1");
    fn field(h:&mut Sha256,s:&str){h.update((s.len() as u64).to_be_bytes());h.update(s.as_bytes());}
    h.update(op.digest());h.update(access.node.id);h.update(access.node.certificate_spki);
    h.update(access.node.epoch.to_be_bytes());field(&mut h,access.job.id.as_str());
    h.update(access.job.revision);h.update(access.job.fence.to_be_bytes());
    h.update(access.job.deadline_ms.to_be_bytes());h.update(access.limits.max_result_bytes.to_be_bytes());
    h.update(access.limits.effect_ms.to_be_bytes());
    Request{scope:op.reservation().intent.scope.clone(),action:Action::Credential,fingerprint:h.finalize().into()}
}
pub struct ConsentedHost<S>{
    source:S,consent:Consent,policy:Rc<Policy>,
}
impl<S:ExecutionSource> Clock for ConsentedHost<S>{
    fn now_ms(&self)->std::result::Result<u64,HostError>{
        if !available(&self.consent){return Err(HostError::Recovery);}
        let observed=self.source.now_ms()?;let now=SystemClock.now_ms()?;
        if now<observed||now-observed>1000{return Err(HostError::Clock);}Ok(now)
    }
}
impl<S:ExecutionSource> Observations for ConsentedHost<S>{
    fn live(&mut self,access:&Access,now:u64)->std::result::Result<Live,HostError>{
        if !available(&self.consent){return Err(HostError::Recovery);}
        let observed=self.source.live(access,now)?;
        let at=self.now_ms()?;
        if at<now||!live_exact(access,&observed,at){return Err(HostError::Recovery);}
        Ok(observed)
    }
}
impl<S:ExecutionSource> LocalHost for ConsentedHost<S>{
    fn actor(&self,scope:&Scope,run:&RunId,now:u64)->Result<String>{
        if !available(&self.consent){return Err(JournalError);}
        self.source.actor(scope,run,now)
    }
    fn approve(&mut self,op:&McpOperation,now:u64)->Result<ApprovedAccess>{
        let r=op.reservation();let deadline=op.deadline_ms();
        let at=fresh(now,deadline)?;
        if self.actor(&r.intent.scope,&r.intent.run,at)?!=r.live.actor_ref{return Err(JournalError);}
        let (node,job,limits)=self.source.execution(op,at)?;
        let access=op.access(node,job,limits,at).map_err(|_|JournalError)?;
        // Never allow an approval window to exceed the real job lease.
        if deadline>access.job.deadline_ms{return Err(JournalError);}
        self.live(&access,at).map_err(|_|JournalError)?;
        let request=access_request(op,&access);
        let description=format!("Authorize credential use for {} / {} / {}. Run: {}. Job: {}. Node: {}. Fence: {}. Arguments SHA-256: {}. Output cap: {} bytes. Effect limit: {} ms. Read-only; independent network and terminal checks still required.",
            r.intent.key.connector,r.intent.key.account,r.intent.key.name,r.intent.run.as_str(),
            access.job.id.as_str(),hex(access.node.id),access.job.fence,hex(r.intent.review.arguments_sha256),
            access.limits.max_result_bytes,access.limits.effect_ms);
        let approval=self.consent.try_borrow_mut().map_err(|_|JournalError)?.channel()
            .approve(&self.policy,&request,&description,deadline).map_err(|_|JournalError)?;
        let after=fresh(at,deadline)?;
        // The F18 operation carries the deadline; do not silently discard a
        // shorter consent expiry when translating to its linear review.
        if approval.expires_ms()!=deadline{return Err(JournalError);}
        ai_tool_broker::installation_journal::require_review(&request,&self.policy,approval,after)
            .map_err(|_|JournalError)?;
        if self.actor(&r.intent.scope,&r.intent.run,after)?!=r.live.actor_ref{return Err(JournalError);}
        let (node,job,limits)=self.source.execution(op,after)?;
        if op.access(node,job,limits,after).map_err(|_|JournalError)?!=access{return Err(JournalError);}
        let live=self.live(&access,after).map_err(|_|JournalError)?;
        let mut nonce=[0u8;32];getrandom::fill(&mut nonce).map_err(|_|JournalError)?;
        if nonce==[0;32]{return Err(JournalError);}
        Ok(ApprovedAccess{access,evidence:live.evidence,nonce})
    }
    fn physical_terminal(&mut self,op:&McpOperation,g:&Grant,o:&Output,now:u64)->Result<TerminalEvidence>{
        if !available(&self.consent){return Err(JournalError);}
        let result=self.source.physical_terminal(op,g,o,now)?;
        if result.grant!=*g||result.operation!=op.digest()||result.audit!=*o
            ||!result.effects_resolved||!result.zero_additional_cost||!result.redaction_verified{
            return Err(JournalError);
        }
        fresh(now,op.deadline_ms())?;Ok(result)
    }
    fn delivery(&self,r:&Reservation,op:&McpOperation,g:&Grant,o:&Output,now:u64)->Result<()>{
        if !available(&self.consent){return Err(JournalError);}
        self.source.delivery(r,op,g,o,now)?;
        fresh(now,op.deadline_ms())?;Ok(())
    }
}
/// Replace only the consent part of an existing network authority. Actual
/// session admission, peer/egress observations and terminal evidence are
/// still mandatory; this adapter cannot create them.
struct ConsentedNetwork<A>{source:A,consent:Consent,policy:Rc<Policy>}
impl<A:Authority> Host for ConsentedNetwork<A>{
    fn current(&mut self)->Option<u64>{
        if !available(&self.consent){return None;}
        let observed=self.source.current()?;let now=SystemClock.now_ms().ok()?;
        (now>=observed&&now-observed<=1000).then_some(now)
    }
    fn approve(&mut self,r:&Request,description:&str,deadline:u64)->std::result::Result<Approval,ProtocolError>{
        self.current().ok_or(ProtocolError::Denied)?;
        let approved=self.consent.try_borrow_mut().map_err(|_|ProtocolError::Denied)?.channel()
            .approve(&self.policy,r,description,deadline)?;
        self.current().ok_or(ProtocolError::Denied)?;Ok(approved)
    }
    fn open_authorization(&mut self,_:&str)->std::result::Result<(),ProtocolError>{Err(ProtocolError::Denied)}
}
impl<A:Authority> Authority for ConsentedNetwork<A>{
    fn admits(&mut self,s:&Session,t:&Target,snapshot:[u8;32])->bool{
        self.current().is_some()&&self.source.admits(s,t,snapshot)&&self.current().is_some()
    }
    fn terminal_evidence(&mut self,s:&Session,fingerprint:[u8;32],is_error:bool,deadline:u64)->Option<EvidenceId>{
        self.current().filter(|n|*n<deadline)?;
        let evidence=self.source.terminal_evidence(s,fingerprint,is_error,deadline)?;
        self.current().filter(|n|*n<deadline)?;Some(evidence)
    }
    fn retired(&mut self,s:&Session,fingerprint:[u8;32]){self.source.retired(s,fingerprint);}
}
impl ProductCredentials{
    /// Consume the one scoped consent channel into the existing resident
    /// mount. Both F18 and every network route use it; no second listener
    /// or broker. The source remains responsible for actual physical proof.
    pub fn with_consented_connector_service<S,A,T>(&mut self,scope:Scope,run:RunId,epoch:[u8;32],
        consent:ScopedConsent,policy:Policy,source:S,accounts:Vec<RemoteAccount<A>>,
        consume:impl for<'a> FnOnce(&mut LocalService<'a,
            ai_provider_gateway::credential_broker::startup::LeasedStore<
                ai_provider_gateway::credential_vault::linux_store::LinuxStore>,ConsentedHost<S>>)->Result<T>
    )->Result<T>
    where S:ExecutionSource,A:Authority+'static{
        if !consent.belongs_to(&self.instance,&scope)||accounts.is_empty(){return Err(JournalError);}
        let consent=Rc::new(RefCell::new(consent));let policy=Rc::new(policy);
        let accounts=accounts.into_iter().map(|a|{
            let RemoteAccount{account,catalog,target,discovery,network_policy,remote_policy,network_authority}=a;
            RemoteAccount{account,catalog,target,discovery,network_policy,remote_policy,
                network_authority:ConsentedNetwork{source:network_authority,consent:consent.clone(),policy:policy.clone()}}
        }).collect();
        let host=ConsentedHost{source,consent,policy};
        self.with_mounted_connector_service(scope,run,epoch,host,accounts,consume)
    }
}

mod delegation;
pub use delegation::DelegatedExecutionSource;
