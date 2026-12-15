//! Adopt a previously reviewed access-only OAuth login using the existing F01/F18 lease.
use ai_persistence::{CasObject,CasNamespace,CasPhysicalLimits,ConnectorAccountKey,ConnectorEnvironment,
    Instance,PreferenceScope};
use ai_provider_gateway::{AccountId,AccountKey,ProviderId,credential_broker::{
    host::{Clock,Service,SystemClock},mcp_adapter::oauth::prepare_secret},
    credential_vault::{OsStore,Purpose,Slot}};
use ai_tool_broker::{Action,Approval,Policy,Request,connector_oauth::{
    Binding,custody::{Book,State,View},broker_record::Record},connectors::ConnectorManager};
use ai_domain::SessionId;
use sha2::{Digest,Sha256};
#[derive(Debug)]
pub enum Error {Denied,Reconcile,Store(ai_persistence::StoreError)}
type Result<T>=std::result::Result<T,Error>;
fn time(floor:u64,deadline:u64)->Result<u64>{
    let now=SystemClock.now_ms().map_err(|_|Error::Denied)?;
    if now<floor||now>=deadline{return Err(Error::Denied);}Ok(now)
}
fn locator(id:[u8;32])->String{
    use std::fmt::Write as _;
    let mut out=String::from("cred_");
    for byte in id{let _=write!(&mut out,"{byte:02x}");}out
}
fn account(b:&Binding)->Result<AccountKey>{
    if !matches!(b.connector.as_str(),"vercel"|"neon"|"stripe"){return Err(Error::Denied);}
    Ok(AccountKey{owner:b.scope.owner.clone(),provider:ProviderId::parse(&b.connector).map_err(|_|Error::Denied)?,
        account:AccountId::parse(&b.account).map_err(|_|Error::Denied)?})
}
pub fn review(scope:&PreferenceScope,session:&SessionId,b:&Binding,view:&View,
    slot:&Slot,environment:ConnectorEnvironment,deadline:u64)->Result<Request>{
    if b.scope.project.is_none()||b.scope.conversation.is_none()||view.state!=State::Connected
        ||view.account_epoch!=b.account_epoch||view.generation!=Some(0)
        ||view.expires_ms!=Some(slot.expires_ms)||slot.generation!=1||slot.locator==[0;32]
        ||slot.account!=account(b)?||slot.purpose!=Purpose::Connector||deadline>slot.expires_ms{
        return Err(Error::Denied);
    }
    let authorization=view.authorization.filter(|h|*h!=[0;32]).ok_or(Error::Denied)?;
    let mut h=Sha256::new();h.update(b"rustollama.product.mcp.oauth-adoption.v1");
    fn field(h:&mut Sha256,s:&str){h.update((s.len() as u64).to_be_bytes());h.update(s.as_bytes());}
    match scope{
        PreferenceScope::Workspace(id)=>{h.update([1]);field(&mut h,id.as_str());}
        PreferenceScope::Project(id)=>{h.update([2]);field(&mut h,id.as_str());}
        _=>return Err(Error::Denied),
    }
    for id in [b.scope.owner.as_str(),b.scope.workspace.as_str(),b.scope.project.as_ref().map_or("",|p|p.as_str()),
        b.scope.conversation.as_ref().map_or("",|c|c.as_str()),session.as_str(),b.connector.as_str(),b.account.as_str()]{field(&mut h,id);}
    h.update(b.manifest);h.update(b.account_epoch.to_be_bytes());h.update(b.policy_revision.to_be_bytes());
    h.update(authorization);h.update(slot.locator);h.update(slot.generation.to_be_bytes());
    h.update(slot.expires_ms.to_be_bytes());h.update(deadline.to_be_bytes());
    h.update([match environment{ConnectorEnvironment::Development=>1,ConnectorEnvironment::Test=>2,ConnectorEnvironment::Production=>3}]);
    Ok(Request{scope:b.scope.clone(),action:Action::Credential,fingerprint:h.finalize().into()})
}
async fn installed(db:&Instance,uid:u32,scope:&PreferenceScope,session:&SessionId,b:&Binding,now:u64)->Result<String>{
    db.verify_live_tool_scope(uid,&b.scope).await.map_err(Error::Store)?;
    db.brokered_connector_login_ready(uid,scope,session,&b.scope,&b.connector,&b.account,b.account_epoch,b.manifest,now)
        .await.map_err(Error::Store)?;
    let r=db.remote_installation_record(uid,b.scope.owner.as_str(),scope,&b.connector,now)
        .await.map_err(|_|Error::Denied)?.ok_or(Error::Denied)?;
    if r.active.revision.manifest_hash!=b.manifest{return Err(Error::Denied);}
    let raw=db.read_cas_bytes(uid,scope,&CasObject{namespace:CasNamespace::Artifact,id:r.active.manifest_ref},
        b.manifest,16*1024).await.map_err(Error::Store)?;
    use ai_tool_broker::marketplace_catalog as catalog;
    let entry=catalog::remote_manifest::decode(&raw,b.manifest).map_err(|_|Error::Denied)?;
    let profile=catalog::initial::profile(&b.connector).ok_or(Error::Denied)?;
    if entry.key.id!=b.connector||entry.channel!=catalog::Channel::RemoteHttp
        ||entry.endpoint.as_deref()!=Some(profile.endpoint){return Err(Error::Denied);}
    Ok(profile.endpoint.to_owned())
}
pub(crate) async fn adopt<B:OsStore>(db:&Instance,uid:u32,broker:&mut Service<B>,
    scope:&PreferenceScope,session:&SessionId,b:&Binding,manager:&mut ConnectorManager,book:&mut Book,
    slot:Slot,environment:ConnectorEnvironment,policy:&Policy,approval:Approval,deadline:u64,
    limits:CasPhysicalLimits)->Result<(ConnectorAccountKey,Record)>{
    let first=time(1,deadline)?;
    if deadline-first>60_000||deadline>approval.expires_ms()||manager.scope()!=&b.scope{return Err(Error::Denied);}
    let until=tokio::time::Instant::now()+std::time::Duration::from_millis(deadline-first);
    let sample=|floor|{if tokio::time::Instant::now()>=until{return Err(Error::Denied);}time(floor,deadline)};
    let view=book.view(b,first).map_err(|_|Error::Denied)?;
    let request=review(scope,session,b,&view,&slot,environment,deadline)?;
    let endpoint=installed(db,uid,scope,session,b,first).await?;
    let inventory=broker.account_inventory(sample(first)?,&slot.account,0).await.map_err(|_|Error::Denied)?;
    if !inventory.available||inventory.revoked||broker.dispatch_held()||!inventory.slots.is_empty(){
        return Err(Error::Denied);
    }
    let now=sample(first)?;
    if book.view(b,now).map_err(|_|Error::Denied)?!=view{return Err(Error::Denied);}
    ai_tool_broker::installation_journal::require_review(&request,policy,approval,now).map_err(|_|Error::Denied)?;
    let token=book.take_broker_login(manager,b,now,true).map_err(|_|Error::Denied)?;
    // Original epoch retired. No retry of any possibly committed write.
    let result=async{
        let (record,secret)=prepare_secret(token,&slot,now).map_err(|_|Error::Reconcile)?;
        if record.binding()!=b||record.resource()!=endpoint||Some(record.authorization())!=view.authorization{
            return Err(Error::Reconcile);
        }
        let fresh=sample(now)?;
        if installed(db,uid,scope,session,b,fresh).await?!=endpoint{return Err(Error::Reconcile);}
        let fresh=sample(fresh)?;
        broker.create(fresh,slot.clone(),secret,true).await.map_err(|_|Error::Reconcile)?;
        let checked=sample(fresh)?;
        let credential=broker.select_credential(checked,&slot.account,Purpose::Connector).await.map_err(|_|Error::Reconcile)?;
        if credential.id!=slot.locator||credential.generation!=slot.generation{return Err(Error::Reconcile);}
        let reference=locator(slot.locator);
        let at=sample(checked)?;
        let key=db.record_brokered_connector_account(uid,scope,session,&b.scope,&b.connector,&b.account,b.account_epoch,
            b.manifest,environment,&reference,at,&record,limits).await.map_err(Error::Store)?;
        let verified=sample(at)?;
        db.verify_brokered_connector_record(uid,scope,session,&key,&record,environment,&reference,verified)
            .await.map_err(Error::Store)?;
        let end=sample(verified)?;
        let credential=broker.select_credential(end,&slot.account,Purpose::Connector).await.map_err(|_|Error::Reconcile)?;
        if credential.id!=slot.locator||credential.generation!=slot.generation{return Err(Error::Reconcile);}
        book.finish_broker_login(manager,b,&record,sample(end)?).map_err(|_|Error::Reconcile)?;
        Ok((key,record))
    }.await;
    result.map_err(|_:Error|Error::Reconcile)
}
