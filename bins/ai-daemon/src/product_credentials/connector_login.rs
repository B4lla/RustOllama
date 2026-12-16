//! Foreground product login/discovery, before transfer of the bearer into F18.
//! The caller owns an authenticated local Host, private browser handoff,
//! exclusive manager/Book and real cancellation. No automatic retry.
use super::{ProductCredentials,connector_oauth_adoption};
use ai_domain::SessionId;
use ai_persistence::{CasNamespace,CasObject,CasPhysicalLimits,ConnectorAccountKey,
    ConnectorEnvironment,Instance,PreferenceScope,PolicyDecision,ToolAction};
use ai_provider_gateway::{AccountId,AccountKey,ProviderId,credential_broker::{
    host::{Clock,SystemClock,Service},mcp_adapter::route::Slot as RouteSlot},
    credential_vault::{OsStore,Purpose,Slot}};
use ai_tool_broker::{Action,Approval,Policy,Request,connector_oauth::{Binding,custody::Book,
    broker_record::{Record,Stage}},connector_session::{self,Host,DiscoverySelection},
    connectors::{self,ConnectorManager,Manifest,Transport,invocation::dispatcher::mcp::{
        ReviewedCatalog,ReviewedToolSpec,Session,discovery::Discovery}},
    marketplace_catalog::{self,Entry},mcp_discovery::Target,web_policy::RemotePolicy};
use sha2::{Digest,Sha256};
use std::future::Future;

#[derive(Debug)]
pub enum Error {Denied,Expired,Reconcile,Store(ai_persistence::StoreError),
    Protocol(connector_session::Error),Product(super::Error),Adoption(connector_oauth_adoption::Error)}
type Result<T>=std::result::Result<T,Error>;
pub struct Login<'a>{
    pub installation_scope:&'a PreferenceScope,pub session:&'a SessionId,
    pub binding:&'a Binding,pub environment:ConnectorEnvironment,
    pub target_hash:[u8;32],pub issuer:&'a str,pub client_id:&'a str,pub scopes:Vec<String>,
    pub deadline:u64,
}
fn now(floor:u64,deadline:u64)->Result<u64>{
    let at=SystemClock.now_ms().map_err(|_|Error::Denied)?;
    if at<floor||at>=deadline{return Err(Error::Expired);}Ok(at)
}
fn fresh()->Result<[u8;32]>{
    let mut value=[0;32];getrandom::fill(&mut value).map_err(|_|Error::Denied)?;
    if value==[0;32]{return Err(Error::Denied);}Ok(value)
}
fn account(b:&Binding)->Result<AccountKey>{
    if !matches!(b.connector.as_str(),"vercel"|"neon"|"stripe"){return Err(Error::Denied);}
    Ok(AccountKey{owner:b.scope.owner.clone(),provider:ProviderId::parse(&b.connector).map_err(|_|Error::Denied)?,
        account:AccountId::parse(&b.account).map_err(|_|Error::Denied)?})
}
fn environment(e:ConnectorEnvironment)->connectors::Environment{
    match e{ConnectorEnvironment::Development=>connectors::Environment::Development,
        ConnectorEnvironment::Test=>connectors::Environment::Test,ConnectorEnvironment::Production=>connectors::Environment::Production}
}
impl Login<'_>{
    pub fn request(&self)->Request{
        let b=self.binding;let mut h=Sha256::new();h.update(b"rustollama.product.mcp.login.v1");
        fn field(h:&mut Sha256,s:&str){h.update((s.len() as u64).to_be_bytes());h.update(s.as_bytes());}
        match self.installation_scope{
            PreferenceScope::Global=>h.update([0]),
            PreferenceScope::Workspace(id)=>{h.update([1]);field(&mut h,id.as_str());},
            PreferenceScope::Project(id)=>{h.update([2]);field(&mut h,id.as_str());},
            PreferenceScope::Session(id)=>{h.update([3]);field(&mut h,id.as_str());},
        }
        for s in [b.scope.owner.as_str(),b.scope.workspace.as_str(),b.scope.project.as_ref().map_or("",|p|p.as_str()),
            b.scope.conversation.as_ref().map_or("",|c|c.as_str()),self.session.as_str(),b.connector.as_str(),b.account.as_str(),
            self.issuer,self.client_id]{field(&mut h,s);}
        h.update((self.scopes.len() as u64).to_be_bytes());for s in &self.scopes{field(&mut h,s);}
        h.update(b.manifest);h.update(b.account_epoch.to_be_bytes());h.update(b.policy_revision.to_be_bytes());
        h.update(self.target_hash);h.update(self.deadline.to_be_bytes());
        h.update([match self.environment{ConnectorEnvironment::Development=>1,ConnectorEnvironment::Test=>2,ConnectorEnvironment::Production=>3}]);
        Request{scope:b.scope.clone(),action:Action::Credential,fingerprint:h.finalize().into()}
    }
}
async fn canonical_entry(db:&Instance,uid:u32,scope:&PreferenceScope,b:&Binding,at:u64)->Result<Entry>{
    let r=db.remote_installation_record(uid,b.scope.owner.as_str(),scope,&b.connector,at)
        .await.map_err(|_|Error::Denied)?.ok_or(Error::Denied)?;
    if r.active.revision.manifest_hash!=b.manifest{return Err(Error::Denied);}
    let bytes=db.read_cas_bytes(uid,scope,&CasObject{namespace:CasNamespace::Artifact,
        id:r.active.manifest_ref},b.manifest,16*1024).await.map_err(Error::Store)?;
    let entry=marketplace_catalog::remote_manifest::decode(&bytes,b.manifest).map_err(|_|Error::Denied)?;
    marketplace_catalog::initial::matches_canonical(&entry).map_err(|_|Error::Denied)?;
    if entry.key.id!=b.connector||entry.key.version!=r.active.revision.version{return Err(Error::Denied);}
    Ok(entry)
}
async fn context<B:OsStore>(db:&Instance,uid:u32,broker:&mut Service<B>,l:&Login<'_>,at:u64)->Result<(Entry,[[u8;32];2])>{
    let b=l.binding;
    if b.scope.project.is_none()||b.scope.conversation.is_none()||b.policy_revision==0||l.target_hash==[0;32]
        ||!matches!(l.installation_scope,PreferenceScope::Workspace(_)|PreferenceScope::Project(_)){
        return Err(Error::Denied);
    }
    db.verify_live_tool_scope(uid,&b.scope).await.map_err(Error::Store)?;
    db.brokered_connector_login_ready(uid,l.installation_scope,l.session,&b.scope,&b.connector,&b.account,
        b.account_epoch,b.manifest,at).await.map_err(Error::Store)?;
    if !db.connector_dispatch_clear(uid,&b.scope).await.map_err(Error::Store)?{return Err(Error::Denied);}
    let a=account(b)?;
    let inv=broker.account_inventory(at,&a,0).await.map_err(|_|Error::Denied)?;
    if !inv.available||inv.revoked||broker.dispatch_held()||!inv.slots.is_empty(){return Err(Error::Denied);}
    let entry=canonical_entry(db,uid,l.installation_scope,b,at).await?;
    let mut policies=[[0;32];2];
    for (i,action) in [ToolAction::Credential,ToolAction::Network].into_iter().enumerate(){
        let p=db.evaluate_tool_policy(uid,l.session,action,l.target_hash,at).await.map_err(Error::Store)?;
        if p.decision==PolicyDecision::Deny||p.workspace_revision.is_none(){return Err(Error::Denied);}
        policies[i]=p.hash;
    }
    Ok((entry,policies))
}
/// Latch the same local wall/monotonic deadline across consent, DNS, browser
/// and exchange. Host.current must independently check peer/actor policy.
struct Fenced<'a,H>{host:&'a mut H,last:u64,deadline:u64,until:tokio::time::Instant,blocked:bool}
impl<H:Host> Host for Fenced<'_,H>{
    fn current(&mut self)->Option<u64>{
        if self.blocked||tokio::time::Instant::now()>=self.until{self.blocked=true;return None;}
        let sampled=self.host.current().and_then(|host|SystemClock.now_ms().ok().filter(|at|
            *at>=self.last&&*at>=host&&*at-host<=1000&&*at<self.deadline));
        match sampled{Some(at)=>{self.last=at;Some(at)},None=>{self.blocked=true;None}}
    }
    fn approve(&mut self,r:&Request,description:&str,deadline:u64)->std::result::Result<Approval,connector_session::Error>{
        self.current().ok_or(connector_session::Error::Expired)?;
        let deadline=deadline.min(self.deadline);
        let a=self.host.approve(r,description,deadline)?;
        self.current().ok_or(connector_session::Error::Expired)?;
        if a.expires_ms()>deadline{return Err(connector_session::Error::Denied);}Ok(a)
    }
    fn open_authorization(&mut self,url:&str)->std::result::Result<(),connector_session::Error>{
        self.current().ok_or(connector_session::Error::Expired)?;
        self.host.open_authorization(url)?;
        self.current().ok_or(connector_session::Error::Expired)?;Ok(())
    }
}
/// Completed login, discovery and F01 publication, not yet executable.
pub struct Connected{
    pub key:ConnectorAccountKey,pub catalog_key:ai_persistence::CatalogKey,
    pub record:Record,pub target:Target,pub discovery:Discovery,pub catalog:ReviewedCatalog,
}
impl ProductCredentials{
    /// The host reviews exact tool specs (including output disclosure)
    /// after actual tools/list, then separate vault and publication reviews.
    /// No credentials or raw response are returned to a model.
    pub async fn login_and_discover_connector<H,C,F,R>(&mut self,l:Login<'_>,
        manager:&mut ConnectorManager,book:&mut Book,remote:&RemotePolicy,policy:&Policy,
        approval:Approval,host:&mut H,mut cancel:F,review_tools:R,limits:CasPhysicalLimits,
    )->Result<Connected>
    where H:Host,C:Future<Output=()>,F:FnMut()->C,
        R:FnOnce(&Target,&Discovery,u64)->Result<Vec<ReviewedToolSpec>>{
        let uid=ai_ipc::linux::local_uid().map_err(|_|Error::Denied)?;
        let b=l.binding;let first=now(1,l.deadline)?;
        if l.deadline-first>300_000||l.deadline>approval.expires_ms()||manager.scope()!=&b.scope
            ||l.scopes.len()>64||l.scopes.iter().any(|s|s=="offline_access"){return Err(Error::Denied);}
        let (entry,policies)={
            let (db,broker)=self.ready_parts().map_err(Error::Product)?;
            context(db.as_ref(),uid,broker,&l,first).await?
        };
        let request=l.request();
        ai_tool_broker::installation_journal::require_review(&request,policy,approval,now(first,l.deadline)?)
            .map_err(|_|Error::Denied)?;
        book.preflight_login(manager,b,now(first,l.deadline)?,true).map_err(|_|Error::Denied)?;
        let mut host=Fenced{host,last:first,deadline:l.deadline,
            until:tokio::time::Instant::now()+std::time::Duration::from_millis(l.deadline-first),blocked:false};
        let result=async{
            let metadata=connector_session::discover_oauth_metadata(manager,b,&entry,
                DiscoverySelection{issuer:l.issuer,client_id:l.client_id,scopes:l.scopes.clone()},
                remote,policy,l.deadline,&mut host,true,&mut cancel).await.map_err(Error::Protocol)?;
            let view=connector_session::connect(manager,book,&entry,b,metadata,remote,policy,l.deadline,
                &mut host,true,&mut cancel).await.map_err(Error::Protocol)?;
            let at=host.current().ok_or(Error::Expired)?;
            let live=book.broker_login_ready(manager,b,at).map_err(|_|Error::Denied)?;
            if live!=view{return Err(Error::Reconcile);}
            let target=Target{scope:b.scope.clone(),binding:connectors::Binding{
                key:connectors::AccountKey{connector:b.connector.clone(),account:b.account.clone()},
                manifest_sha256:b.manifest,target_sha256:l.target_hash,environment:environment(l.environment),
                policy_revision:b.policy_revision},account_epoch:b.account_epoch,
                endpoint:entry.endpoint.clone().ok_or(Error::Denied)?,
                authorization:view.authorization.ok_or(Error::Denied)?,
                manifest:Manifest{connector:b.connector.clone(),version:entry.key.version.clone(),
                    manifest_sha256:b.manifest,transport:Transport::RemoteHttp}};
            let snapshot=connector_session::discover(manager,book,b,&target,remote,policy,l.deadline,
                &mut host,true,&mut cancel).await.map_err(Error::Protocol)?;
            let discovery=Discovery::Stateless(snapshot);
            let at=host.current().ok_or(Error::Expired)?;
            let specs=review_tools(&target,&discovery,at)?;
            let at=host.current().ok_or(Error::Expired)?;
            let catalog=discovery.review(Session{binding:target.binding.clone(),incarnation:fresh()?,
                protocol_revision:discovery.version().to_owned()},&target,specs,at).map_err(|_|Error::Denied)?;
            {
                let (db,broker)=self.ready_parts().map_err(Error::Product)?;
                if context(db.as_ref(),uid,broker,&l,at).await?!=(entry.clone(),policies){return Err(Error::Reconcile);}
            }
            let at=host.current().ok_or(Error::Expired)?;
            let expires=view.expires_ms.ok_or(Error::Denied)?;
            let slot=Slot{locator:fresh()?,generation:1,account:account(b)?,purpose:Purpose::Connector,expires_ms:expires};
            let deadline=l.deadline.min(expires).min(discovery.snapshot().expires_ms()).min(at.saturating_add(60_000));
            let adoption=connector_oauth_adoption::review(l.installation_scope,l.session,b,&view,&slot,l.environment,deadline)
                .map_err(Error::Adoption)?;
            let approval=host.approve(&adoption,"Store this reviewed OAuth account in the local credential vault",deadline)
                .map_err(Error::Protocol)?;
            let (key,record)=self.adopt_connector_oauth(l.installation_scope,l.session,b,manager,book,slot,
                l.environment,policy,approval,deadline,limits).await.map_err(Error::Adoption)?;
            let at=host.current().ok_or(Error::Reconcile)?;
            let deadline=deadline.min(at.saturating_add(60_000));
            let request=super::connector_discovery_review(l.installation_scope,l.session,&key,&record,l.environment,
                0,&discovery,&catalog,deadline);
            let approval=host.approve(&request,"Publish reviewed tool schemas with every exposure Off",deadline)
                .map_err(Error::Protocol)?;
            let catalog_key=self.seal_connector_discovery(l.installation_scope,l.session,&key,&record,l.environment,0,
                &target,&discovery,&catalog,policy,approval,deadline,limits).await.map_err(Error::Product)?;
            Ok(Connected{key,catalog_key,record,target,discovery,catalog})
        }.await;
        if result.is_err(){
            // Never reopen a browser or repeat a token exchange after uncertainty.
            // If still in Book, wipe the token and retire the epoch.
            let _=book.abandon_broker_login(manager,b);
            let _=manager.disconnect(&connectors::AccountKey{connector:b.connector.clone(),account:b.account.clone()});
        }
        result
    }
}

impl ProductCredentials {
    /// Consume the exact freshly sealed discovery, constructing the shared
    /// one-use Stage/Route pair for LocalOAuthAuthority. No new secret read,
    /// no caller-supplied credential locator or tool exposure map.
    pub async fn prepare_connector_mount<A>(&mut self,installation_scope:&PreferenceScope,
        session:&SessionId,connected:Connected,network_policy:Policy,remote_policy:RemotePolicy,
        network_authority:A,deadline:u64)
        ->Result<crate::connector_dispatch_backend::resident::oauth_authority::RemoteAccount<A>>
    where A:ai_tool_broker::connectors::invocation::dispatcher::mcp::remote::Authority+'static{
        use crate::connector_dispatch_backend::resident::oauth_authority::{RemoteAccount,ReviewedAccount,credential_ref};
        let uid=ai_ipc::linux::local_uid().map_err(|_|Error::Denied)?;
        let at=now(1,deadline)?;
        if deadline-at>60_000{return Err(Error::Denied);}
        let Connected{key,catalog_key,record,target,discovery,catalog}=connected;
        let b=record.binding();
        let expiry=record.expires_ms().min(discovery.snapshot().expires_ms());
        if deadline>expiry||key!=catalog_key.account||b.connector!=key.installation
            ||b.account!=key.account||b.account_epoch!=key.epoch||b.scope!=target.scope
            ||b.manifest!=target.binding.manifest_sha256||b.policy_revision!=target.binding.policy_revision
            ||record.authorization()!=target.authorization||record.resource()!=target.endpoint
            ||catalog.session().binding!=target.binding||catalog.session().protocol_revision!=discovery.version(){
            return Err(Error::Denied);
        }
        let env=match target.binding.environment{
            connectors::Environment::Development=>ConnectorEnvironment::Development,
            connectors::Environment::Test=>ConnectorEnvironment::Test,
            connectors::Environment::Production=>ConnectorEnvironment::Production,
        };
        let (db,broker)=self.ready_parts().map_err(Error::Product)?;
        db.verify_live_tool_scope(uid,&b.scope).await.map_err(Error::Store)?;
        let credential=broker.select_credential(at,&account(b)?,Purpose::Connector).await.map_err(|_|Error::Denied)?;
        if credential.id!=record.locator()||credential.generation!=record.generation(){return Err(Error::Reconcile);}
        let reference=credential_ref(&credential);
        db.verify_brokered_connector_record(uid,installation_scope,session,&key,&record,env,&reference,at)
            .await.map_err(Error::Store)?;
        let saved=db.read_connector_catalog(uid,installation_scope,&key,at).await.map_err(Error::Store)?
            .ok_or(Error::Denied)?;
        if saved.key!=catalog_key||saved.hash!=discovery.reviewed_digest(&catalog)
            ||saved.expires_ms>expiry||saved.tools.len()!=catalog.descriptors().len()
            ||catalog.descriptors().iter().any(|d|!saved.tools.iter().any(|t|
                t.id==d.key.name&&t.schema_hash==d.schema_sha256&&t.action==ToolAction::Read)){
            return Err(Error::Reconcile);
        }
        let fresh=now(at,deadline)?;
        let again=broker.select_credential(fresh,&account(b)?,Purpose::Connector).await.map_err(|_|Error::Denied)?;
        if again!=credential{return Err(Error::Reconcile);}
        db.verify_live_tool_scope(uid,&b.scope).await.map_err(Error::Store)?;
        let end=now(fresh,deadline)?;
        let stage=Stage::new(record,end).map_err(|_|Error::Denied)?;
        Ok(RemoteAccount{account:ReviewedAccount{installation_scope:installation_scope.clone(),
            session:catalog.session().clone(),catalog:catalog_key,credential,stage,route:RouteSlot::new(),
            tools:std::collections::BTreeMap::new(),expires_ms:expiry.min(saved.expires_ms)},
            catalog,target,discovery,network_policy,remote_policy,network_authority})
    }
}

/// Foreground IPC variant of the existing login pipeline. The UI receives
/// the exact consent challenges, while the browser URL stays in the private
/// browser handoff. No new login or discovery implementation.
impl ProductCredentials{
    pub async fn login_connector_with_consent<C,F,R,V,B>(&mut self,l:Login<'_>,
        manager:&mut ConnectorManager,book:&mut Book,remote:&RemotePolicy,policy:&Policy,
        current:V,browser:B,cancel:F,review_tools:R,limits:CasPhysicalLimits,
    )->Result<Connected>
    where C:Future<Output=()>,F:FnMut()->C,
        R:FnOnce(&Target,&Discovery,u64)->Result<Vec<ReviewedToolSpec>>,
        V:FnMut()->Option<u64>,B:FnMut(&str)->std::result::Result<(),connector_session::Error>{
        let uid=ai_ipc::linux::local_uid().map_err(|_|Error::Denied)?;
        let first=now(1,l.deadline)?;
        // Initial consent must remain valid through this operation. IPC
        // limits individual consent to 60 s; do not silently extend it.
        if l.deadline-first>60_000{return Err(Error::Denied);}
        let (entry,_)={
            let (db,broker)=self.ready_parts().map_err(Error::Product)?;
            context(db.as_ref(),uid,broker,&l,first).await?
        };
        let request=l.request();
        let description=format!("Connect {} account {} at {}. Issuer: {}. OAuth client: {}. Requested scopes: {}. Read-only discovery; separate approval before local custody and publication.",
            entry.key.id,l.binding.account,entry.endpoint.as_deref().ok_or(Error::Denied)?,
            l.issuer,l.client_id,l.scopes.join(", "));
        let mut consent=self.open_connector_consent(l.binding.scope.clone(),l.deadline).await.map_err(Error::Product)?;
        let mut host=super::connector_consent::ConsentHost{channel:consent.channel(),policy,current,browser};
        let approval=host.approve(&request,&description,l.deadline).map_err(Error::Protocol)?;
        self.login_and_discover_connector(l,manager,book,remote,policy,approval,&mut host,cancel,review_tools,limits).await
    }
}

/// Recovered local account identity. Holds only non-secret record and
/// canonical discovery target; it is not a mounted session or a bearer.
pub struct RestoredConnector{
    installation_scope:PreferenceScope,session:SessionId,key:ConnectorAccountKey,
    record:Record,target:Target,environment:ConnectorEnvironment,expected:u64,
}
impl RestoredConnector{
    pub fn key(&self)->&ConnectorAccountKey{&self.key}
    pub fn target(&self)->&Target{&self.target}
    pub fn catalog_revision(&self)->u64{self.expected}
    pub fn expires_ms(&self)->u64{self.record.expires_ms()}
    /// A caller must obtain a fresh discovery using an independently
    /// authorized path. Never reconstruct a live discovery from F01 hashes
    /// or use the previous process's incarnation. Review each tool again.
    pub fn review_discovery(self,discovery:Discovery,specs:Vec<ReviewedToolSpec>,at:u64,deadline:u64)
        ->Result<RecoveredDiscovery>{
        if deadline.checked_sub(at).is_none_or(|d|d==0||d>60_000)
            ||deadline>self.record.expires_ms()||deadline>discovery.snapshot().expires_ms(){
            return Err(Error::Denied);
        }
        let catalog=discovery.review(Session{binding:self.target.binding.clone(),incarnation:fresh()?,
            protocol_revision:discovery.version().to_owned()},&self.target,specs,at).map_err(|_|Error::Denied)?;
        let request=super::connector_discovery_review(&self.installation_scope,&self.session,&self.key,
            &self.record,self.environment,self.expected,&discovery,&catalog,deadline);
        Ok(RecoveredDiscovery{restored:self,discovery,catalog,request,deadline})
    }
}
pub struct RecoveredDiscovery{
    restored:RestoredConnector,discovery:Discovery,catalog:ReviewedCatalog,
    request:Request,deadline:u64,
}
impl RecoveredDiscovery{
    pub fn request(&self)->&Request{&self.request}
    pub fn deadline_ms(&self)->u64{self.deadline}
}
impl ProductCredentials{
    /// Recover after a restart using F18's current actual slot and the
    /// matching physical F01 metadata. The host supplies independently
    /// reviewed issuer metadata (obtained again, not a restored bearer).
    /// Revoked/ambiguous/expired credentials and unresolved calls deny.
    pub async fn restore_connector_account(&mut self,installation_scope:&PreferenceScope,session:&SessionId,
        key:&ConnectorAccountKey,binding:Binding,metadata:ai_tool_broker::connector_oauth::Metadata,
        env:ConnectorEnvironment,target_hash:[u8;32],deadline:u64)->Result<RestoredConnector>{
        let uid=ai_ipc::linux::local_uid().map_err(|_|Error::Denied)?;
        let at=now(1,deadline)?;
        if deadline-at>60_000||target_hash==[0;32]||binding.connector!=key.installation
            ||binding.account!=key.account||binding.account_epoch!=key.epoch||binding.policy_revision==0
            ||binding.scope.project.is_none()||binding.scope.conversation.is_none()
            ||!matches!(installation_scope,PreferenceScope::Workspace(_)|PreferenceScope::Project(_)){
            return Err(Error::Denied);
        }
        let (db,broker)=self.ready_parts().map_err(Error::Product)?;
        db.verify_live_tool_scope(uid,&binding.scope).await.map_err(Error::Store)?;
        if !db.connector_dispatch_clear(uid,&binding.scope).await.map_err(Error::Store)?{return Err(Error::Reconcile);}
        let account=account(&binding)?;
        let selected=broker.select_credential(at,&account,Purpose::Connector).await.map_err(|_|Error::Denied)?;
        let reference=crate::connector_dispatch_backend::resident::oauth_authority::credential_ref(&selected);
        let entry=canonical_entry(db.as_ref(),uid,installation_scope,&binding,at).await?;
        let endpoint=entry.endpoint.clone().ok_or(Error::Denied)?;
        if entry.key.id!=binding.connector||metadata.resource()!=endpoint{return Err(Error::Denied);}
        let fresh=now(at,deadline)?;
        let (record,expected)=db.restore_brokered_connector_snapshot(uid,installation_scope,session,key,binding,
            metadata,env,&reference,fresh).await.map_err(Error::Store)?;
        let b=record.binding();
        if record.resource()!=endpoint||deadline>record.expires_ms()
            ||selected.id!=record.locator()||selected.generation!=record.generation(){return Err(Error::Reconcile);}
        // Metadata recovery never bypasses the live F01 read/network policy.
        for action in [ToolAction::Read,ToolAction::Network]{
            let p=db.evaluate_tool_policy(uid,session,action,target_hash,fresh).await.map_err(Error::Store)?;
            if p.decision==PolicyDecision::Deny||p.workspace_revision.is_none(){return Err(Error::Denied);}
        }
        let end=now(fresh,deadline)?;
        let current=broker.select_credential(end,&account,Purpose::Connector).await.map_err(|_|Error::Denied)?;
        if current!=selected{return Err(Error::Reconcile);}
        db.verify_brokered_connector_record(uid,installation_scope,session,key,&record,env,&reference,end)
            .await.map_err(Error::Store)?;
        if !db.connector_dispatch_clear(uid,&b.scope).await.map_err(Error::Store)?{return Err(Error::Reconcile);}
        now(end,deadline)?;
        let target=Target{scope:b.scope.clone(),binding:connectors::Binding{
            key:connectors::AccountKey{connector:b.connector.clone(),account:b.account.clone()},
            manifest_sha256:b.manifest,target_sha256:target_hash,environment:environment(env),policy_revision:b.policy_revision},
            account_epoch:b.account_epoch,endpoint,authorization:record.authorization(),
            manifest:Manifest{connector:b.connector.clone(),version:entry.key.version,
                manifest_sha256:b.manifest,transport:Transport::RemoteHttp}};
        Ok(RestoredConnector{installation_scope:installation_scope.clone(),session:session.clone(),key:key.clone(),
            record,target,environment:env,expected})
    }
    /// Reuse the same atomic seal and exact expected revision for a
    /// freshly reviewed discovery. All new exposures start Off; old
    /// selections never inherit authority across process/session changes.
    pub async fn publish_recovered_connector(&mut self,review:RecoveredDiscovery,
        policy:&Policy,approval:Approval,limits:CasPhysicalLimits)->Result<Connected>{
        let RecoveredDiscovery{restored,discovery,catalog,request,deadline}=review;
        let at=now(1,deadline)?;
        let uid=ai_ipc::linux::local_uid().map_err(|_|Error::Denied)?;
        {
            let (db,_)=self.ready_parts().map_err(Error::Product)?;
            if !db.connector_dispatch_clear(uid,&restored.target.scope).await.map_err(Error::Store)?{
                return Err(Error::Reconcile);
            }
        }
        if request!=super::connector_discovery_review(&restored.installation_scope,&restored.session,&restored.key,
            &restored.record,restored.environment,restored.expected,&discovery,&catalog,deadline){
            return Err(Error::Denied);
        }
        let key=self.seal_connector_discovery(&restored.installation_scope,&restored.session,&restored.key,
            &restored.record,restored.environment,restored.expected,&restored.target,&discovery,&catalog,
            policy,approval,deadline,limits).await.map_err(Error::Product)?;
        if key.account!=restored.key||restored.expected.checked_add(1)!=Some(key.revision){
            return Err(Error::Reconcile);
        }
        now(at,deadline)?;
        Ok(Connected{key:restored.key,catalog_key:key,record:restored.record,target:restored.target,discovery,catalog})
    }
}

/// Only non-secret metadata is recovered here. The physical tools/list
/// producer must still use a specialized F18 discovery authorization;
/// a restored Record is never a way to export or use a bearer directly.
#[derive(PartialEq,Eq)]
struct RecoveryHead{
    entry:Entry,credential:ai_provider_gateway::credential_broker::CredentialRef,
    catalog:u64,metadata:[u8;32],policies:[[u8;32];3],
}
async fn recovery_head<B:OsStore>(db:&Instance,uid:u32,broker:&mut Service<B>,
    l:&Login<'_>,key:&ConnectorAccountKey,at:u64)->Result<RecoveryHead>{
    let b=l.binding;
    if b.scope.project.is_none()||b.scope.conversation.is_none()||b.policy_revision==0
        ||l.target_hash==[0;32]||key.installation!=b.connector||key.account!=b.account
        ||key.epoch!=b.account_epoch||!matches!(l.installation_scope,PreferenceScope::Workspace(_)|PreferenceScope::Project(_)){
        return Err(Error::Denied);
    }
    db.verify_live_tool_scope(uid,&b.scope).await.map_err(Error::Store)?;
    if !db.connector_dispatch_clear(uid,&b.scope).await.map_err(Error::Store)?{return Err(Error::Reconcile);}
    let credential=broker.select_credential(at,&account(b)?,Purpose::Connector).await.map_err(|_|Error::Denied)?;
    let reference=crate::connector_dispatch_backend::resident::oauth_authority::credential_ref(&credential);
    let entry=canonical_entry(db,uid,l.installation_scope,b,at).await?;
    let (catalog,metadata)=db.brokered_connector_recovery_head(uid,l.installation_scope,l.session,key,b,
        l.environment,&reference,at).await.map_err(Error::Store)?;
    let mut policies=[[0;32];3];
    for (i,action) in [ToolAction::Read,ToolAction::Network,ToolAction::Credential].into_iter().enumerate(){
        let p=db.evaluate_tool_policy(uid,l.session,action,l.target_hash,at).await.map_err(Error::Store)?;
        if p.decision==PolicyDecision::Deny||p.workspace_revision.is_none(){return Err(Error::Denied);}
        policies[i]=p.hash;
    }
    Ok(RecoveryHead{entry,credential,catalog,metadata,policies})
}
fn recovery_request(l:&Login<'_>,head:&RecoveryHead)->Request{
    let mut h=Sha256::new();h.update(b"rustollama.product.mcp.metadata-recovery.v1");
    h.update(l.request().fingerprint);h.update(head.credential.id);
    h.update(head.credential.generation.to_be_bytes());h.update(head.catalog.to_be_bytes());
    h.update(head.metadata);for p in head.policies{h.update(p);}
    Request{scope:l.binding.scope.clone(),action:Action::Credential,fingerprint:h.finalize().into()}
}
impl ProductCredentials{
    /// Recover issuer metadata through the existing HTTPS review path.
    /// No OAuth exchange, browser, refresh, automatic retry or vault read.
    /// A separate exact approval binds the current durable account and
    /// catalog head before any remote metadata request.
    pub async fn restore_connector_with_consent<C,F,V>(&mut self,l:Login<'_>,key:&ConnectorAccountKey,
        manager:&ConnectorManager,remote:&RemotePolicy,policy:&Policy,current:V,cancel:F)
        ->Result<RestoredConnector>
    where C:Future<Output=()>,F:FnMut()->C,V:FnMut()->Option<u64>{
        let uid=ai_ipc::linux::local_uid().map_err(|_|Error::Denied)?;
        let first=now(1,l.deadline)?;
        if l.deadline-first>60_000||manager.scope()!=&l.binding.scope||l.scopes.len()>64
            ||l.scopes.iter().any(|s|s=="offline_access"){return Err(Error::Denied);}
        // Keep one elapsed-time fence from preflight through peer accept,
        // remote metadata and publication; wall-clock regression or time
        // spent opening consent cannot renew the operation.
        let until=tokio::time::Instant::now()+std::time::Duration::from_millis(l.deadline-first);
        let head={
            let (db,broker)=self.ready_parts().map_err(Error::Product)?;
            recovery_head(db.as_ref(),uid,broker,&l,key,first).await?
        };
        let mut consent=self.open_connector_consent(l.binding.scope.clone(),l.deadline).await.map_err(Error::Product)?;
        let mut base=super::connector_consent::ConsentHost{channel:consent.channel(),policy,current,
            browser:|_:&str|->std::result::Result<(),connector_session::Error>{Err(connector_session::Error::Denied)}};
        self.restore_connector_using_host(l,key,manager,remote,policy,&mut base,first,until,head,cancel).await
    }

    /// Shared recovery phase. The combined recovery/discovery path retains
    /// the original foreground peer rather than opening a second listener.
    async fn restore_connector_using_host<H,C,F>(&mut self,l:Login<'_>,key:&ConnectorAccountKey,
        manager:&ConnectorManager,remote:&RemotePolicy,policy:&Policy,base:&mut H,
        first:u64,until:tokio::time::Instant,head:RecoveryHead,cancel:F)->Result<RestoredConnector>
    where H:Host,C:Future<Output=()>,F:FnMut()->C{
        let uid=ai_ipc::linux::local_uid().map_err(|_|Error::Denied)?;
        let request=recovery_request(&l,&head);
        let description=format!("Recover reviewed OAuth metadata for {} / {} at {}. Issuer: {}. OAuth client: {}. Requested scopes: {}. Existing catalog revision: {}. No login or credential export.",
            head.entry.key.id,l.binding.account,head.entry.endpoint.as_deref().ok_or(Error::Denied)?,
            l.issuer,l.client_id,l.scopes.join(", "),head.catalog);
        let mut host=Fenced{host:base,last:first,deadline:l.deadline,until,blocked:false};
        host.current().ok_or(Error::Expired)?;
        let approval=host.approve(&request,&description,l.deadline).map_err(Error::Protocol)?;
        let at=host.current().ok_or(Error::Expired)?;
        if approval.expires_ms()!=l.deadline{return Err(Error::Denied);}
        ai_tool_broker::installation_journal::require_review(&request,policy,approval,at).map_err(|_|Error::Denied)?;
        {
            let (db,broker)=self.ready_parts().map_err(Error::Product)?;
            if recovery_head(db.as_ref(),uid,broker,&l,key,at).await?!=head{return Err(Error::Reconcile);}
        }
        let metadata=connector_session::discover_oauth_metadata(manager,l.binding,&head.entry,
            DiscoverySelection{issuer:l.issuer,client_id:l.client_id,scopes:l.scopes.clone()},
            remote,policy,l.deadline,&mut host,true,cancel).await.map_err(Error::Protocol)?;
        let at=host.current().ok_or(Error::Expired)?;
        {
            let (db,broker)=self.ready_parts().map_err(Error::Product)?;
            if recovery_head(db.as_ref(),uid,broker,&l,key,at).await?!=head{return Err(Error::Reconcile);}
        }
        let restored=self.restore_connector_account(l.installation_scope,l.session,key,l.binding.clone(),metadata,
            l.environment,l.target_hash,l.deadline).await?;
        let at=host.current().ok_or(Error::Expired)?;
        let bytes=restored.record.metadata_bytes(at).map_err(|_|Error::Reconcile)?;
        if restored.expected!=head.catalog||restored.record.locator()!=head.credential.id
            ||restored.record.generation()!=head.credential.generation
            ||<[u8;32]>::from(Sha256::digest(bytes))!=head.metadata{return Err(Error::Reconcile);}
        Ok(restored)
    }
}

mod rediscovery;
pub use rediscovery::RediscoverySource;
