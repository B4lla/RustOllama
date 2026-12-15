//! Distinct F18 tools/list identity. Not a tool call, generic fixed HTTPS
//! request or credential export. The authenticated F01 host must bind the
//! exact recovered metadata/catalog head before issuing its own review.
use super::super::{Access,AccountKey,CredentialRef,Dispatch,Error,Hash,Job,Limits,Node,Service,
    Operation as BrokerOperation,connector_adapter::ConnectorOperation};
use ai_tool_broker::connector_session::brokered_discovery::Plan;
use ai_domain::{RunId,SessionId};
use sha2::{Digest,Sha256};
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Operation{
    plan:Plan,credential:CredentialRef,run:RunId,session:SessionId,
    expected_catalog:u64,metadata:Hash,policy:Hash,workspace:Hash,digest:Hash,
}
impl Operation{
    pub fn new(plan:Plan,credential:CredentialRef,run:RunId,session:SessionId,expected_catalog:u64,
        metadata:Hash,policy:Hash,workspace:Hash,now:u64)->Result<Self,Error>{
        let target=plan.target();
        if credential.service!=Service::Connector||credential.id==[0;32]||credential.generation==0
            ||credential.account.owner!=target.scope.owner
            ||credential.account.provider.as_str()!=target.binding.key.connector
            ||credential.account.account.as_str()!=target.binding.key.account
            ||[metadata,policy,workspace].contains(&[0;32])
            ||plan.deadline_ms().checked_sub(now).is_none_or(|ms|ms==0||ms>60_000){
            return Err(Error::Denied);
        }
        let mut h=Sha256::new();h.update(b"rustollama.f18.mcp.discovery.v1");h.update(plan.digest());
        for v in [run.as_str(),session.as_str()]{h.update((v.len() as u64).to_be_bytes());h.update(v.as_bytes());}
        h.update(credential.id);h.update(credential.generation.to_be_bytes());
        h.update(expected_catalog.to_be_bytes());h.update(metadata);h.update(policy);h.update(workspace);
        let digest=h.finalize().into();
        Ok(Self{plan,credential,run,session,expected_catalog,metadata,policy,workspace,digest})
    }
    pub fn plan(&self)->&Plan{&self.plan}
    pub fn matches_record(&self,record:&ai_tool_broker::connector_oauth::broker_record::Record,now:u64)->bool{
        self.plan.matches(record,now)&&record.locator()==self.credential.id
            &&record.generation()==self.credential.generation
            &&record.metadata_bytes(now).is_ok_and(|bytes|<[u8;32]>::from(Sha256::digest(bytes))==self.metadata)
    }
    pub fn account(&self)->&AccountKey{&self.credential.account}
    pub fn digest(&self)->Hash{self.digest}
    pub fn deadline_ms(&self)->u64{self.plan.deadline_ms()}
    pub fn session(&self)->&SessionId{&self.session}
    pub fn run(&self)->&RunId{&self.run}
    pub fn expected_catalog(&self)->u64{self.expected_catalog}
    pub fn metadata_digest(&self)->Hash{self.metadata}
    pub fn operation(&self)->BrokerOperation{BrokerOperation::Connector(ConnectorOperation::from_discovery(self.clone()))}
    pub fn access(&self,node:Node,job:Job,limits:Limits,now:u64)->Result<Access,Error>{
        let access=Access{node,job,limits,credential:self.credential.clone(),operation:self.operation(),
            policy_revision:self.policy};
        if !self.valid_access(&access,now){return Err(Error::Scope);}Ok(access)
    }
    pub(in crate::credential_broker) fn valid_access(&self,a:&Access,now:u64)->bool{
        let scope=&self.plan.target().scope;
        now<self.deadline_ms()&&a.credential==self.credential&&a.policy_revision==self.policy
            &&a.job.run==self.run&&a.job.scope.owner==scope.owner&&a.job.scope.workspace==scope.workspace
            &&a.job.scope.project==scope.project&&Some(&a.job.scope.conversation)==scope.conversation.as_ref()
            &&a.job.revision==self.workspace&&a.job.fence>0&&a.job.deadline_ms>=self.deadline_ms()
            &&a.limits.effect_ms>0&&a.limits.effect_ms<=60_000
            &&a.limits.max_result_bytes>=32&&a.limits.max_result_bytes<=256*1024
            &&matches!(&a.operation,BrokerOperation::Connector(c) if c.discovery()==Some(self))
    }
    pub fn matches_dispatch(&self,d:&Dispatch,now:u64)->bool{
        self.valid_access(d.access(),now)&&d.grant().audience==d.access().node
            &&now<d.deadline_ms()&&d.deadline_ms()<=self.deadline_ms()&&d.deadline_ms()<=d.grant().expires_ms
    }
}
