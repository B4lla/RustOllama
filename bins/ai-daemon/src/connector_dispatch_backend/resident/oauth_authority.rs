//! Concrete local OAuth producer for DaemonBackend. The caller owns the
//! authenticated F01 lease and the existing F18 Service; no alternate vault.
//! The reviewed account map is installed by trusted catalog/login code,
//! never from model-supplied tool arguments. LocalHost supplies the real
//! peer/job/approval/egress and physical evidence; no synthesized flags.
use super::{Authority,RegisteredStop,Result,action,environment,settlement};
use ai_persistence::{Instance,CatalogKey,DispatchIdentity,connector_dispatch::Classification};
use ai_provider_gateway::{credential_broker::{Access,CredentialRef,Grant,Live,
    host::{Clock,Error as HostError,Service,McpSettlement},
    mcp_adapter::{McpOperation,TerminalEvidence,oauth::{self,Registered,Observations},
        route::{Slot,Route}}},
    credential_vault::{OsStore,Purpose}};
use ai_tool_broker::{Action,Decision,Scope,connectors::{Binding,invocation::{Output,dispatcher::{
    Intent,JournalError,Permissions,ScopedRule,f01::{Projection,Reservation},
    mcp::{Session,SdkSession}}}},toolset::ToolKey,connector_oauth::broker_record::Stage};
use ai_domain::{EvidenceId,RunId,SessionId};
use std::{cell::RefCell,collections::BTreeMap,future::Future};
use tokio::{runtime::{Runtime,Handle},sync::Mutex};

/// One reviewed connector account and its exact F01 catalog. Persistent
/// credential_ref is deliberately explicit: cred_<64 lowercase hex>.
/// Legacy/unknown locator encodings are not guessed or accepted.
pub struct ReviewedAccount {
    pub installation_scope:ai_persistence::PreferenceScope,
    pub session:Session,
    pub catalog:CatalogKey,
    pub credential:CredentialRef,
    pub stage:Stage,
    pub route:Slot,
    pub tools:BTreeMap<ToolKey,String>,
    pub expires_ms:u64,
}
pub fn credential_ref(c:&CredentialRef)->String{
    use std::fmt::Write;
    let mut s=String::from("cred_");
    for b in c.id{let _=write!(s,"{b:02x}");}s
}
impl ReviewedAccount {
    fn wrap<S:SdkSession,C:Clock>(&self,sdk:S,clock:C)->Result<Route<S,C>>{
        if sdk.live().ok().as_ref()!=Some(&self.session){return Err(JournalError);}
        Ok(Route::new(sdk,clock,self.route.clone()))
    }
    fn check(&self,scope:&Scope,now:u64)->Result<()>{
        let r=self.stage.record();let b=r.binding();let s=&self.session.binding;
        if now>=self.expires_ms||self.expires_ms>r.expires_ms()||self.catalog.account.epoch!=b.account_epoch
            ||&b.scope!=scope||b.connector!=s.key.connector||b.account!=s.key.account
            ||self.catalog.account.account!=b.account||self.catalog.account.installation!=b.connector
            ||!matches!(b.connector.as_str(),"vercel"|"neon"|"stripe")
            ||b.manifest!=s.manifest_sha256||b.policy_revision!=s.policy_revision
            ||self.credential.account.owner!=scope.owner
            ||self.credential.account.provider.as_str()!=b.connector
            ||self.credential.account.account.as_str()!=b.account
            ||self.credential.id!=r.locator()||self.credential.generation!=r.generation()
            ||self.tools.len()>256
            ||self.tools.keys().any(|k|k.connector!=b.connector||k.account!=b.account){
            return Err(JournalError);
        }
        Ok(())
    }
}
/// Produced by a distinct authenticated F18 confirmation, tied to the
/// exact operation. It is consumed once by register; no auto-approval.
pub struct ApprovedAccess {
    pub access:Access,
    pub evidence:EvidenceId,
    pub nonce:[u8;32],
}
pub trait LocalHost:Clock+Observations{
    fn actor(&self,scope:&Scope,run:&RunId,now:u64)->Result<String>;
    fn approve(&mut self,operation:&McpOperation,now:u64)->Result<ApprovedAccess>;
    fn physical_terminal(&mut self,operation:&McpOperation,grant:&Grant,output:&Output,now:u64)
        ->Result<TerminalEvidence>;
    fn delivery(&self,r:&Reservation,op:&McpOperation,g:&Grant,o:&Output,now:u64)->Result<()>;
}
enum Held { Registered(Registered), Settled { reservation:Reservation, settlement:McpSettlement } }
pub struct LocalOAuthAuthority<'a,B,H>{
    db:&'a Instance,
    uid:u32,
    scope:Scope,
    service:&'a Mutex<&'a mut Service<B>>,
    host:RefCell<H>,
    runtime:Runtime,
    accounts:BTreeMap<(String,String),ReviewedAccount>,
    // Immutable reviewed F01 projection for this run, not a second policy store.
    mounted:Option<(RunId,SessionId)>,
    identities:BTreeMap<ToolKey,DispatchIdentity>,
    exposures:BTreeMap<ToolKey,(CatalogKey,ai_persistence::ExposureSelection)>,
    held:Option<Held>,
    completed:Option<([u8;32],Grant,Output)>,
}
impl<B:OsStore+Send,H:LocalHost> LocalOAuthAuthority<'_,B,H>{
    fn wait<T:Send,E:Send>(&self,f:impl Future<Output=std::result::Result<T,E>>+Send)->Result<T>{
        if Handle::try_current().is_ok(){
            std::thread::scope(|s|{
                let rt=&self.runtime;
                std::thread::Builder::new().name("mcp-authority-check".into())
                    .spawn_scoped(s,move||rt.block_on(f)).map_err(|_|JournalError)?
                    .join().map_err(|_|JournalError)?.map_err(|_|JournalError)
            })
        }else{self.runtime.block_on(f).map_err(|_|JournalError)}
    }
    /// Verify the actual current F18 slot, not just the host's opaque
    /// reference. Ambiguous active slots, revocation and disabled service
    /// all deny; no fallback to another credential generation.
    fn current_credential(&self,account:&ReviewedAccount,now:u64)->Result<()>{
        let (_,session)=self.mounted.as_ref().ok_or(JournalError)?;
        let reference=credential_ref(&account.credential);
        self.wait(self.db.verify_brokered_connector_record(self.uid,&account.installation_scope,
            session,&account.catalog.account,account.stage.record(),
            environment(account.session.binding.environment),&reference,now))?;
        let service=&self.service;
        let key=&account.credential.account;
        let selected=self.wait(async move{
            service.lock().await.select_credential(now,key,Purpose::Connector).await
        })?;
        if selected!=account.credential{return Err(JournalError);}
        Ok(())
    }
    fn account(&self,b:&Binding,now:u64)->Result<&ReviewedAccount>{
        let a=self.accounts.get(&(b.key.connector.clone(),b.key.account.clone())).ok_or(JournalError)?;
        a.check(&self.scope,now)?;
        if &a.session.binding!=b{return Err(JournalError);}Ok(a)
    }
    fn local_now(&self,floor:u64)->Result<u64>{
        self.now_ms().ok().filter(|n|*n>=floor).ok_or(JournalError)
    }
}
impl<'a,B:OsStore+Send,H:LocalHost> LocalOAuthAuthority<'a,B,H>{
    pub(crate) fn new(db:&'a Instance,uid:u32,scope:Scope,service:&'a Mutex<&'a mut Service<B>>,host:H)->Result<Self>{
        if Handle::try_current().is_ok()||scope.project.is_none()||scope.conversation.is_none()
            ||ai_ipc::linux::local_uid().ok()!=Some(uid){
            return Err(JournalError);
        }
        let runtime=tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_|JournalError)?;
        Ok(Self{db,uid,scope,service,host:RefCell::new(host),runtime,accounts:BTreeMap::new(),
            mounted:None,identities:BTreeMap::new(),exposures:BTreeMap::new(),held:None,completed:None})
    }
    /// Install before attaching the F01 journal/router. A changed identity
    /// requires reconnect, never overwrite a live account's stage or route.
    fn install(&mut self,account:ReviewedAccount,now:u64)->Result<()>{
        account.check(&self.scope,now)?;
        self.current_credential(&account,now)?;
        let b=&account.session.binding;
        let k=(b.key.connector.clone(),b.key.account.clone());
        if self.held.is_some()||self.accounts.len()>=32||self.accounts.contains_key(&k){
            return Err(JournalError);
        }
        self.accounts.insert(k,account);Ok(())
    }
}
impl<B,H:Clock> Clock for LocalOAuthAuthority<'_,B,H>{
    fn now_ms(&self)->std::result::Result<u64,HostError>{
        // A stopped authenticated host must also close the dispatcher
        // clock gate; do not keep advertising tools on a bare wall clock.
        let observed=self.host.try_borrow().map_err(|_|HostError::Recovery)?.now_ms()?;
        let now=HostClock.now_ms()?;
        if now<observed||now-observed>1000{return Err(HostError::Clock);}
        Ok(now)
    }
}
impl<B:OsStore+Send,H:LocalHost> Authority for LocalOAuthAuthority<'_,B,H>{
    fn permissions(&self,scope:&Scope)->Result<Permissions>{
        if scope!=&self.scope{return Err(JournalError);}
        let (run,session)=self.mounted.as_ref().ok_or(JournalError)?;
        let now=self.now_ms().map_err(|_|JournalError)?;
        if self.held.is_none(){
            // Before a new turn/confirmation, re-read each mounted tool's
            // exact F01 identity. Revocation or any policy/catalog change
            // invalidates this mount; remount rather than silently widening.
            let rs=self.wait(self.db.run_session(self.uid,run))?.ok_or(JournalError)?;
            let project=rs.project.ok_or(JournalError)?;
            if &rs.session!=session||Some(&rs.conversation)!=scope.conversation.as_ref()
                ||project.workspace!=scope.workspace||Some(&project.project)!=scope.project.as_ref(){
                return Err(JournalError);
            }
            // A locally revoked F18 account must not remain advertised even
            // if the F01 revocation CAS has not yet been completed.
            for account in self.accounts.values(){
                account.check(scope,now)?;
                self.current_credential(account,now)?;
            }
            // Include Off rows: an activation outside this mount changes
            // the complete reviewed projection and requires a remount.
            for (key,(catalog,expected)) in &self.exposures{
                let mode=self.wait(self.db.current_tool_exposure(self.uid,
                    &ai_persistence::PreferenceScope::Session(session.clone()),catalog,&key.name,now))?;
                if mode.as_ref()!=Some(expected){return Err(JournalError);}
            }
            for (key,expected) in &self.identities{
                let account=self.accounts.get(&(key.connector.clone(),key.account.clone())).ok_or(JournalError)?;
                account.check(scope,now)?;
                let tool=account.tools.get(key).ok_or(JournalError)?;
                let actual=self.wait(self.db.connector_dispatch_identity(self.uid,session,&account.catalog,
                    tool,account.session.binding.target_sha256,now))?;
                if &actual!=expected{return Err(JournalError);}
            }
        }
        // While a grant is registered, F01 active()/terminal() already
        // re-read the exact current reservation. Do not query all unrelated
        // accounts during each physical I/O checkpoint. Every mounted read
        // remains Ask, regardless of an F01 Allow (A3 cannot be bypassed).
        let mut permissions=Permissions::new(scope.clone());
        let rules=self.identities.keys().map(|key|ScopedRule{
            scope:scope.clone(),key:key.clone(),action:Action::Read,decision:Decision::Ask,
        }).collect();
        permissions.replace(0,rules).map_err(|_|JournalError)?;
        Ok(permissions)
    }
    fn project(&mut self,i:&Intent,b:&Binding,now:u64)->Result<Projection>{
        let (mounted_run,mounted_session)=self.mounted.as_ref().ok_or(JournalError)?;
        if i.scope!=self.scope||&i.run!=mounted_run||i.review.request.action!=Action::Read{return Err(JournalError);}
        let a=self.account(b,now)?;
        let tool=a.tools.get(&i.key).ok_or(JournalError)?;
        let run=self.wait(self.db.run_session(self.uid,&i.run))?.ok_or(JournalError)?;
        let project=run.project.ok_or(JournalError)?;
        if &run.session!=mounted_session||project.workspace!=self.scope.workspace||Some(&project.project)!=self.scope.project.as_ref()
            ||Some(&run.conversation)!=self.scope.conversation.as_ref(){return Err(JournalError);}
        let identity=self.wait(self.db.connector_dispatch_identity(self.uid,&run.session,
            &a.catalog,tool,i.target_sha256,now))?;
        if self.identities.get(&i.key)!=Some(&identity)
            ||identity.manifest_hash!=b.manifest_sha256||identity.manifest_version!=i.key.version
            ||identity.schema_hash!=i.review.schema_sha256||identity.action!=action(i.review.request.action)
            ||identity.spec.environment!=environment(b.environment)
            ||identity.credential_ref!=credential_ref(&a.credential)||now>=identity.expires_ms{return Err(JournalError);}
        let fresh=self.local_now(now)?;
        a.check(&self.scope,fresh)?;
        let actor_ref=self.host.try_borrow().map_err(|_|JournalError)?.actor(&self.scope,&i.run,fresh)?;
        Ok(Projection{scope:self.scope.clone(),run:i.run.clone(),session:run.session,binding:b.clone(),
            installation_id:a.catalog.account.installation.clone(),account_id:a.catalog.account.account.clone(),
            account_epoch:a.catalog.account.epoch,catalog_no:a.catalog.revision,
            activation_version:identity.spec.activation_version,exposure_version:identity.spec.exposure_version,
            tool_id:tool.clone(),policy_hash:identity.policy_hash,workspace_revision:identity.workspace_revision,
            permission_revision:i.permission_revision,actor_ref})
    }
    fn mcp_identity(&mut self,r:&Reservation,now:u64)->Result<(Session,CredentialRef)>{
        if self.project(&r.intent,&r.live.binding,now)?!=r.live{return Err(JournalError);}
        let a=self.account(&r.live.binding,now)?;
        self.current_credential(a,now)?;
        a.check(&self.scope,self.local_now(now)?)?;
        Ok((a.session.clone(),a.credential.clone()))
    }
    fn admit(&mut self,r:&Reservation,op:&McpOperation,now:u64)->Result<RegisteredStop>{
        if Handle::try_current().is_ok()||self.held.is_some()||!op.matches_reservation(r){return Err(JournalError);}
        self.wait(self.db.authoritative_connector_dispatch_active(self.uid,r,now))?;
        let a=self.account(&r.live.binding,now)?;
        let (stage,route)=(a.stage.clone(),a.route.clone());
        let approved=self.host.try_borrow_mut().map_err(|_|JournalError)?.approve(op,now)?;
        let fresh=self.local_now(now)?;
        self.wait(self.db.authoritative_connector_dispatch_active(self.uid,r,fresh))?;
        // Host observation is borrowed only while registering; checkpoints
        // run later. The same Stage/Slot is shared with the physical route.
        let mut host=self.host.try_borrow_mut().map_err(|_|JournalError)?;
        let service=&self.service;
        let registered=self.runtime.block_on(async{
            let mut s=service.lock().await;
            oauth::register(&mut **s,&HostClock,&mut *host,op.clone(),approved.access,
                stage,route,approved.evidence,approved.nonce,true).await
        }).map_err(|_|JournalError)?;
        drop(host);
        let fresh=self.local_now(fresh)?;
        let stop=RegisteredStop::from_registration(op,registered.registration(),fresh)?;
        self.completed=None;self.held=Some(Held::Registered(registered));Ok(stop)
    }
    fn current(&self,r:&Reservation,op:&McpOperation,g:&Grant,now:u64)->Result<()>{
        let Some(Held::Registered(reg))=&self.held else{return Err(JournalError);};
        let result=(||{
            if !op.matches_reservation(r)||reg.operation()!=op||reg.grant()!=*g{return Err(JournalError);}
            let live=self.host.try_borrow_mut().map_err(|_|JournalError)?.live(reg.access(),now).map_err(|_|JournalError)?;
            let fresh=self.local_now(now)?;
            // Only Send metadata and the canonical service enter the joined
            // worker; no Rc staging/route/credential crosses thread boundaries.
            let registration=reg.registration();
            let service=&self.service;
            self.wait(async move{
                service.lock().await.current_mcp(fresh,registration,op,&live).await
            })?;
            let after=self.local_now(fresh)?;
            if after>=op.deadline_ms()||registration.observer().stopped(){return Err(JournalError);}
            Ok(())
        })();
        // Observation errors and clock regression must signal the same
        // registered stop, not merely return before the cleanup branch.
        if result.is_err(){reg.stop();}
        result
    }
    fn stop(&self,r:&Reservation){
        match &self.held{
            Some(Held::Registered(reg)) if reg.operation().matches_reservation(r)=>reg.stop(),
            Some(Held::Settled{reservation,settlement}) if reservation==r=>settlement.request_stop(),
            _=>{}
        }
    }
    fn terminal(&mut self,r:&Reservation,op:&McpOperation,g:&Grant,o:&Output,now:u64)->Result<()>{
        self.current(r,op,g,now)?;
        if Handle::try_current().is_ok(){return Err(JournalError);}
        let terminal=self.host.try_borrow_mut().map_err(|_|JournalError)?.physical_terminal(op,g,o,now)?;
        if terminal.audit!=*o||terminal.grant!=*g||terminal.operation!=op.digest(){return Err(JournalError);}
        let Some(Held::Registered(reg))=self.held.take() else{return Err(JournalError);};
        let mut host=self.host.try_borrow_mut().map_err(|_|JournalError)?;
        let settlement=self.runtime.block_on(async{
            reg.finish(&mut **self.service.lock().await,&HostClock,&mut *host,terminal).await
        }).map_err(|_|JournalError)?;
        self.held=Some(Held::Settled{reservation:r.clone(),settlement});Ok(())
    }
    fn settle(&mut self,instance:&Instance,uid:u32,r:&Reservation,op:&McpOperation,g:&Grant,o:&Output,_now:u64)->Result<()>{
        if !std::ptr::eq(instance,self.db)||uid!=self.uid||Handle::try_current().is_ok(){return Err(JournalError);}
        let Some(Held::Settled{reservation,settlement:s})=self.held.take() else{return Err(JournalError);};
        if &reservation!=r{return Err(JournalError);}
        self.runtime.block_on(async{
            settlement::close(&mut **self.service.lock().await,&HostClock,s,instance,uid,r,op,g,o).await
        }).map_err(|_|JournalError)?;
        self.completed=Some((op.digest(),*g,o.clone()));Ok(())
    }
    fn reconcile(&mut self,_r:&Reservation,_o:&Output,_now:u64)->Result<Classification>{
        // Physical recovery requires the existing F18 operator recovery
        // procedure. Never guess a classification or release either hold.
        Err(JournalError)
    }
    fn delivery(&self,r:&Reservation,op:&McpOperation,g:&Grant,o:&Output,now:u64)->Result<()>{
        if self.held.is_some()||!op.matches_reservation(r)
            ||self.completed.as_ref()!=Some(&(op.digest(),*g,o.clone())){return Err(JournalError);}
        self.host.try_borrow().map_err(|_|JournalError)?.delivery(r,op,g,o,now)
    }
}
/// Use the system clock of the authenticated local daemon, never a remote
/// timestamp. Host implementations must use this same clock domain.
struct HostClock;
impl Clock for HostClock{
    fn now_ms(&self)->std::result::Result<u64,HostError>{
        ai_provider_gateway::credential_broker::host::SystemClock.now_ms()
    }
}


/// All inputs are independently reviewed, principal-local values. The
/// discovery object carries the negotiated wire session (not an ID from
/// the model). The transport gets the EXACT same Stage and Route as the
/// F18 producer. No arbitrary SDK or independently created staging slot.
pub struct RemoteAccount<A>{
    pub account:ReviewedAccount,
    pub catalog:ai_tool_broker::connectors::invocation::dispatcher::mcp::ReviewedCatalog,
    pub target:ai_tool_broker::mcp_discovery::Target,
    pub discovery:ai_tool_broker::connectors::invocation::dispatcher::mcp::remote::Discovery,
    pub network_policy:ai_tool_broker::Policy,
    pub remote_policy:ai_tool_broker::web_policy::RemotePolicy,
    pub network_authority:A,
}
pub type LocalService<'a,B,H>=ai_tool_broker::connectors::invocation::dispatcher::mcp::service::Service<
    ai_tool_broker::connectors::invocation::dispatcher::f01::F01Journal<super::DaemonBackend<'a,LocalOAuthAuthority<'a,B,H>>>>;

/// Assemble the actual conversation dispatcher from persistent F01
/// identities, the canonical F18 service and reviewed OAuth accounts.
/// The host must keep its lease and authentication current. If ANY
/// account or exposure mismatches, discard the entire unmounted service.
pub fn mount<'a,B:OsStore+Send,H:LocalHost,A:ai_tool_broker::connectors::invocation::dispatcher::mcp::remote::Authority+'static>(
    mut authority:LocalOAuthAuthority<'a,B,H>,run:RunId,epoch:[u8;32],
    inputs:Vec<RemoteAccount<A>>,now:u64)->Result<LocalService<'a,B,H>>{
    use ai_tool_broker::connectors::{Manifest,invocation::dispatcher::mcp::{
        remote::RemoteSession,service::Service as ToolService,ReviewedCatalog}};
    use ai_tool_broker::toolset::ToolExposureMode;
    if inputs.len()>32||epoch==[0;32]{return Err(JournalError);}
    let db=authority.db;let uid=authority.uid;let scope=authority.scope.clone();
    let observed=authority.local_now(now)?;
    let run_ref=authority.wait(db.run_session(uid,&run))?.ok_or(JournalError)?;
    let project=run_ref.project.ok_or(JournalError)?;
    if project.workspace!=scope.workspace||Some(&project.project)!=scope.project.as_ref()
        ||Some(&run_ref.conversation)!=scope.conversation.as_ref(){return Err(JournalError);}
    authority.mounted=Some((run.clone(),run_ref.session.clone()));
    authority.wait(db.verify_live_tool_scope(uid,&scope))?;
    let mut manifests=BTreeMap::<String,Manifest>::new();
    let mut prepared:Vec<(ReviewedCatalog,Box<dyn SdkSession>,u64,Vec<(ToolKey,ToolExposureMode)>)>=Vec::new();
    for input in inputs{
        let RemoteAccount{mut account,catalog,target,discovery,network_policy,remote_policy,network_authority}=input;
        let fresh=authority.local_now(observed)?;
        account.check(&scope,fresh)?;
        if catalog.session()!=&account.session||target.binding!=account.session.binding
            ||target.scope!=scope||target.account_epoch!=account.catalog.account.epoch{
            return Err(JournalError);
        }
        // The F01 catalog must describe this exact discovery, not merely
        // contain a tool with the same name and input schema.
        let saved=authority.wait(db.read_connector_catalog(uid,&account.installation_scope,
            &account.catalog.account,fresh))?.ok_or(JournalError)?;
        if saved.key!=account.catalog||saved.hash!=discovery.reviewed_digest(&catalog)
            ||saved.expires_ms>discovery.snapshot().expires_ms()
            ||saved.expires_ms>account.stage.record().expires_ms(){return Err(JournalError);}
        account.expires_ms=account.expires_ms.min(saved.expires_ms);
        let manifest=target.manifest.clone();
        let saved_install=authority.wait(db.remote_installation_record(uid,scope.owner.as_str(),&account.installation_scope,
            &manifest.connector,fresh))?.ok_or(JournalError)?;
        if saved_install.active.revision.manifest_hash!=manifest.manifest_sha256
            ||saved_install.active.revision.version!=manifest.version{return Err(JournalError);}
        let raw=authority.wait(db.read_cas_bytes(uid,&account.installation_scope,&ai_persistence::CasObject{
            namespace:ai_persistence::CasNamespace::Artifact,id:saved_install.active.manifest_ref
        },manifest.manifest_sha256,16*1024))?;
        let entry=ai_tool_broker::marketplace_catalog::remote_manifest::decode(&raw,manifest.manifest_sha256).map_err(|_|JournalError)?;
        let profile=ai_tool_broker::marketplace_catalog::initial::profile(&manifest.connector).ok_or(JournalError)?;
        if entry.key.id!=manifest.connector||entry.key.version!=manifest.version
            ||entry.endpoint.as_deref()!=Some(profile.endpoint)||target.endpoint!=profile.endpoint{return Err(JournalError);}
        if let Some(existing)=manifests.get(&manifest.connector){
            if existing!=&manifest{return Err(JournalError);}
        }else{manifests.insert(manifest.connector.clone(),manifest);}
        // Derive the entire selected map from F01, including Off rows,
        // rather than allowing a supplied map to alias a different tool.
        if saved.tools.len()!=catalog.descriptors().len(){return Err(JournalError);}
        let mut selected=BTreeMap::new();
        for descriptor in catalog.descriptors(){
            let key=&descriptor.key;
            if !saved.tools.iter().any(|t|t.id==key.name&&t.schema_hash==descriptor.schema_sha256
                &&t.action==action(descriptor.action)) {return Err(JournalError);}
            let mode=authority.wait(db.current_tool_exposure(uid,
                &ai_persistence::PreferenceScope::Session(run_ref.session.clone()),
                &account.catalog,&key.name,fresh))?.ok_or(JournalError)?;
            if mode.mode!=ai_persistence::ExposureMode::Off{
                selected.insert(key.clone(),key.name.clone());
            }
            if authority.exposures.len()>=256||authority.exposures.insert(key.clone(),
                (account.catalog.clone(),mode)).is_some(){return Err(JournalError);}
        }
        // A nonempty caller map is an expected projection, never authority.
        // Empty means derive from F01, including the all-Off case.
        if !account.tools.is_empty()&&account.tools!=selected{return Err(JournalError);}
        account.tools=selected;
        let mut selections=Vec::new();
        for (key,tool) in &account.tools{
            let descriptor=catalog.descriptors().iter().find(|d|&d.key==key).ok_or(JournalError)?;
            let identity=authority.wait(db.connector_dispatch_identity(uid,&run_ref.session,
                &account.catalog,tool,account.session.binding.target_sha256,fresh))?;
            let expected=authority.exposures.get(key).ok_or(JournalError)?;
            if identity.spec.exposure_version!=expected.1.version||identity.exposure_mode!=expected.1.mode
                ||identity.manifest_hash!=account.session.binding.manifest_sha256
                ||identity.manifest_version!=key.version||identity.schema_hash!=descriptor.schema_sha256
                ||descriptor.action!=Action::Read||identity.action!=action(descriptor.action)
                ||identity.spec.environment!=environment(account.session.binding.environment)
                ||identity.credential_ref!=credential_ref(&account.credential){
                return Err(JournalError);
            }
            account.expires_ms=account.expires_ms.min(identity.expires_ms);
            let mode=match identity.exposure_mode{
                ai_persistence::ExposureMode::OnDemand=>ToolExposureMode::OnDemand,
                ai_persistence::ExposureMode::AlwaysExposed=>ToolExposureMode::AlwaysExposed,
                ai_persistence::ExposureMode::Off=>return Err(JournalError),
            };
            // Bound the complete conversation registry, not merely each account.
            if authority.identities.len()>=256||authority.identities.insert(key.clone(),identity).is_some(){
                return Err(JournalError);
            }
            selections.push((key.clone(),mode));
        }
        let sdk=RemoteSession::new_brokered(&catalog,target,account.stage.record().binding().clone(),
            account.stage.clone(),discovery,network_policy,remote_policy,network_authority)
            .map_err(|_|JournalError)?;
        account.expires_ms=account.expires_ms.min(sdk.expires_ms());
        let expiry=account.expires_ms;
        let route=account.wrap(sdk,HostClock)?;
        authority.install(account,authority.local_now(fresh)?)?;
        prepared.push((catalog,Box::new(route),expiry,selections));
    }
    let fresh=authority.local_now(observed)?;
    let journal=super::DaemonBackend::attach(db,uid,scope.clone(),authority)?;
    let mut service=ToolService::new(scope,epoch,run,journal).map_err(|_|JournalError)?;
    // Install each manifest once BEFORE connecting accounts; installation
    // invalidates existing accounts for that connector.
    for manifest in manifests.into_values(){
        let revision=service.marketplace(fresh).map_err(|_|JournalError)?.revision;
        service.install(revision,manifest,fresh).map_err(|_|JournalError)?;
    }
    for (catalog,sdk,expires,selections) in prepared{
        let binding=catalog.session().binding.clone();
        let now=HostClock.now_ms().map_err(|_|JournalError)?;
        if now<fresh||now>=expires{return Err(JournalError);}
        let revision=service.marketplace(now).map_err(|_|JournalError)?.revision;
        service.connect(revision,catalog,sdk,now,expires).map_err(|_|JournalError)?;
        for (key,mode) in selections{
            let now=HostClock.now_ms().map_err(|_|JournalError)?;
            let revision=service.marketplace(now).map_err(|_|JournalError)?.revision;
            service.select(revision,&binding,&key,mode,now).map_err(|_|JournalError)?;
        }
    }
    Ok(service)
}
