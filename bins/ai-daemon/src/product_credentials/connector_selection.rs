//! Reviewed exposure changes under the same F01/F18 lease, never an execution grant.
use super::{ProductCredentials,Error};
use ai_persistence::{CatalogKey,ConnectorEnvironment,ExposureMode,ExposureSelection,PreferenceScope};
use ai_tool_broker::{Action,Approval,Policy,Request,connector_oauth::broker_record::Record};
use ai_domain::SessionId;
use sha2::{Digest,Sha256};
use ai_provider_gateway::credential_broker::host::{Clock,SystemClock};
pub struct Selection<'a>{
    pub installation_scope:&'a PreferenceScope,pub session:&'a SessionId,pub key:&'a CatalogKey,
    pub record:&'a Record,pub environment:ConnectorEnvironment,pub catalog_hash:[u8;32],
    pub target_hash:[u8;32],pub tool:&'a str,pub schema_hash:[u8;32],
    pub expected:ExposureSelection,pub mode:ExposureMode,pub deadline:u64,
}
impl Selection<'_>{
    pub fn request(&self)->Request{
        let mut h=Sha256::new();h.update(b"rustollama.product.mcp.selection.v1");
        fn field(h:&mut Sha256,s:&str){h.update((s.len() as u64).to_be_bytes());h.update(s.as_bytes());}
        match self.installation_scope{
            PreferenceScope::Global=>h.update([0]),
            PreferenceScope::Workspace(id)=>{h.update([1]);field(&mut h,id.as_str());},
            PreferenceScope::Project(id)=>{h.update([2]);field(&mut h,id.as_str());},
            PreferenceScope::Session(id)=>{h.update([3]);field(&mut h,id.as_str());},
        }
        for s in [self.session.as_str(),self.key.account.installation.as_str(),self.key.account.account.as_str(),self.tool]{field(&mut h,s);}
        h.update(self.key.account.epoch.to_be_bytes());h.update(self.key.revision.to_be_bytes());
        h.update(self.record.fingerprint());h.update(self.catalog_hash);h.update(self.target_hash);h.update(self.schema_hash);
        h.update(self.expected.version.to_be_bytes());h.update(self.deadline.to_be_bytes());
        let mode=|m|match m{ExposureMode::Off=>0,ExposureMode::OnDemand=>1,ExposureMode::AlwaysExposed=>2};
        h.update([mode(self.expected.mode),mode(self.mode),match self.environment{
            ConnectorEnvironment::Development=>1,ConnectorEnvironment::Test=>2,ConnectorEnvironment::Production=>3}]);
        Request{scope:self.record.binding().scope.clone(),action:Action::Write,fingerprint:h.finalize().into()}
    }
}
impl ProductCredentials{
    pub async fn select_connector_tool(&mut self,change:Selection<'_>,policy:&Policy,approval:Approval)->Result<u64,Error>{
        let uid=ai_ipc::linux::local_uid().map_err(|_|Error::Denied)?;
        let (db,broker)=self.ready_parts()?;
        let first=SystemClock.now_ms().map_err(Error::Host)?;
        if change.deadline.checked_sub(first).is_none_or(|d|d==0||d>60_000)
            ||change.deadline>approval.expires_ms()||change.deadline>change.record.expires_ms(){return Err(Error::Denied);}
        let b=change.record.binding();
        if !matches!(b.connector.as_str(),"vercel"|"neon"|"stripe"){return Err(Error::Denied);}
        db.verify_live_tool_scope(uid,&b.scope).await.map_err(Error::Store)?;
        let account=ai_provider_gateway::AccountKey{owner:b.scope.owner.clone(),
            provider:ai_provider_gateway::ProviderId::parse(&b.connector).map_err(|_|Error::Denied)?,
            account:ai_provider_gateway::AccountId::parse(&b.account).map_err(|_|Error::Denied)?};
        let credential=broker.select_credential(first,&account,ai_provider_gateway::credential_vault::Purpose::Connector)
            .await.map_err(Error::Host)?;
        if credential.id!=change.record.locator()||credential.generation!=change.record.generation(){return Err(Error::Denied);}
        let now=SystemClock.now_ms().map_err(Error::Host)?;
        if now<first||now>=change.deadline{return Err(Error::Denied);}
        ai_tool_broker::installation_journal::require_review(&change.request(),policy,approval,now).map_err(|_|Error::Denied)?;
        let next=db.select_brokered_mcp_tool(uid,change.installation_scope,change.session,change.key,change.record,
            change.environment,change.catalog_hash,change.target_hash,change.tool,change.schema_hash,&change.expected,
            change.mode,now).await.map_err(Error::Store)?;
        let end=SystemClock.now_ms().map_err(Error::Host)?;
        if end<now||end>=change.deadline{return Err(Error::Denied);}
        let observed=db.current_tool_exposure(uid,&PreferenceScope::Session(change.session.clone()),change.key,change.tool,end)
            .await.map_err(Error::Store)?;
        if observed!=Some(ExposureSelection{version:next,mode:change.mode}){return Err(Error::Denied);}
        Ok(next)
    }
}
