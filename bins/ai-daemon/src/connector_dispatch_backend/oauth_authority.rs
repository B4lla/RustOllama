//! Concrete local OAuth producer for DaemonBackend. The caller owns the
//! authenticated F01 lease and the existing F18 Service; no alternate vault.
//! The reviewed account map is installed by trusted catalog/login code,
//! never from model-supplied tool arguments. LocalHost supplies the real
//! peer/job/approval/egress and physical evidence; no synthesized flags.
use super::{Authority,RegisteredStop,Result,action,environment,settlement};
use ai_persistence::{Instance,CatalogKey,connector_dispatch::Classification};
use ai_provider_gateway::{credential_broker::{Access,CredentialRef,Grant,Live,
    host::{Clock,Error as HostError,Service,McpSettlement},
    mcp_adapter::{McpOperation,TerminalEvidence,oauth::{self,Registered,Observations},
        route::{Slot,Route}}},
    credential_vault::OsStore};
use ai_tool_broker::{Scope,connectors::{Binding,invocation::{Output,dispatcher::{
    Intent,JournalError,Permissions,f01::{Projection,Reservation},
    mcp::{Session,SdkSession}}}},toolset::ToolKey,connector_oauth::broker_record::Stage};
use ai_domain::{EvidenceId,RunId};
use std::{cell::RefCell,collections::BTreeMap,sync::Arc,future::Future};
use tokio::{runtime::{Runtime,Handle},sync::Mutex};

/// One reviewed connector account and its exact F01 catalog. Persistent
/// credential_ref is deliberately explicit: cred_<64 lowercase hex>.
/// Legacy/unknown locator encodings are not guessed or accepted.
pub struct ReviewedAccount {
    pub session:Session,
    pub catalog:CatalogKey,
    pub credential:CredentialRef,
    pub stage:Stage,
    pub route:Slot,
    pub tools:BTreeMap<ToolKey,String>,
    pub expires_ms:u64,
}
fn credential_ref(c:&CredentialRef)->String{
    use std::fmt::Write;
    let mut s=String::from("cred_");
    for b in c.id{let _=write!(s,"{b:02x}");}s
}
impl ReviewedAccount {
    pub fn wrap<S:SdkSession,C:Clock>(&self,sdk:S,clock:C)->Result<Route<S,C>>{
        if sdk.live().ok().as_ref()!=Some(&self.session){return Err(JournalError);}
        Ok(Route::new(sdk,clock,self.route.clone()))
    }
    fn check(&self,scope:&Scope,now:u64)->Result<()>{
        let r=self.stage.record();let b=r.binding();let s=&self.session.binding;
        if now>=self.expires_ms||self.expires_ms>r.expires_ms()||self.catalog.account.epoch!=b.account_epoch
            ||&b.scope!=scope||b.connector!=s.key.connector||b.account!=s.key.account
            ||b.manifest!=s.manifest_sha256||b.policy_revision!=s.policy_revision
            ||self.credential.account.owner!=scope.owner
            ||self.credential.account.provider.as_str()!=b.connector
            ||self.credential.account.account.as_str()!=b.account
            ||self.credential.id!=r.locator()||self.credential.generation!=r.generation()
            ||self.tools.is_empty()||self.tools.len()>256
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
    fn permissions(&self,scope:&Scope)->Result<Permissions>;
    fn actor(&self,scope:&Scope,run:&RunId,now:u64)->Result<String>;
    fn approve(&mut self,operation:&McpOperation,now:u64)->Result<ApprovedAccess>;
    fn physical_terminal(&mut self,operation:&McpOperation,grant:&Grant,output:&Output,now:u64)
        ->Result<TerminalEvidence>;
    fn delivery(&self,r:&Reservation,op:&McpOperation,g:&Grant,o:&Output,now:u64)->Result<()>;
}
enum Held { Registered(Registered), Settled(McpSettlement) }
pub struct LocalOAuthAuthority<'a,B,H>{
    db:&'a Instance,
    uid:u32,
    scope:Scope,
    service:Arc<Mutex<Service<B>>>,
    host:RefCell<H>,
    runtime:Runtime,
    accounts:BTreeMap<(String,String),ReviewedAccount>,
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
    pub fn new(db:&'a Instance,uid:u32,scope:Scope,service:Arc<Mutex<Service<B>>>,host:H)->Result<Self>{
        if Handle::try_current().is_ok()||scope.project.is_none()||scope.conversation.is_none(){
            return Err(JournalError);
        }
        let runtime=tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_|JournalError)?;
        Ok(Self{db,uid,scope,service,host:RefCell::new(host),runtime,accounts:BTreeMap::new(),
            held:None,completed:None})
    }
    /// Install before attaching the F01 journal/router. A changed identity
    /// requires reconnect, never overwrite a live account's stage or route.
    pub fn install(&mut self,account:ReviewedAccount,now:u64)->Result<()>{
        account.check(&self.scope,now)?;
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
        self.host.try_borrow().map_err(|_|HostError::Recovery)?.now_ms()
    }
}
impl<B:OsStore+Send,H:LocalHost> Authority for LocalOAuthAuthority<'_,B,H>{
    fn permissions(&self,scope:&Scope)->Result<Permissions>{
        if scope!=&self.scope{return Err(JournalError);}
        self.host.try_borrow().map_err(|_|JournalError)?.permissions(scope)
    }
    fn project(&mut self,i:&Intent,b:&Binding,now:u64)->Result<Projection>{
        if i.scope!=self.scope{return Err(JournalError);}
        let a=self.account(b,now)?;
        let tool=a.tools.get(&i.key).ok_or(JournalError)?;
        let run=self.wait(self.db.run_session(self.uid,&i.run))?.ok_or(JournalError)?;
        let project=run.project.ok_or(JournalError)?;
        if project.workspace!=self.scope.workspace||Some(&project.project)!=self.scope.project.as_ref()
            ||Some(&run.conversation)!=self.scope.conversation.as_ref(){return Err(JournalError);}
        let identity=self.wait(self.db.connector_dispatch_identity(self.uid,&run.session,
            &a.catalog,tool,i.target_sha256,now))?;
        if identity.manifest_hash!=b.manifest_sha256||identity.manifest_version!=i.key.version
            ||identity.schema_hash!=i.review.schema_sha256||identity.action!=action(i.review.request.action)
            ||identity.spec.environment!=environment(b.environment)
            ||identity.credential_ref!=credential_ref(&a.credential){return Err(JournalError);}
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
            oauth::register(&mut *s,&HostClock,&mut *host,op.clone(),approved.access,
                stage,route,approved.evidence,approved.nonce,true).await
        }).map_err(|_|JournalError)?;
        drop(host);
        let fresh=self.local_now(fresh)?;
        let stop=RegisteredStop::from_registration(op,registered.registration(),fresh)?;
        self.completed=None;self.held=Some(Held::Registered(registered));Ok(stop)
    }
    fn current(&self,r:&Reservation,op:&McpOperation,g:&Grant,now:u64)->Result<()>{
        let Some(Held::Registered(reg))=&self.held else{return Err(JournalError);};
        if !op.matches_reservation(r)||reg.operation()!=op||reg.grant()!=*g{return Err(JournalError);}
        let live=self.host.try_borrow_mut().map_err(|_|JournalError)?.live(reg.access(),now).map_err(|_|JournalError)?;
        let fresh=self.local_now(now)?;
        // Only Send metadata and the canonical service enter the joined
        // worker; no Rc staging/route/credential crosses thread boundaries.
        let registration=reg.registration();
        let service=&self.service;
        let result=self.wait(async move{
            service.lock().await.current_mcp(fresh,registration,op,&live).await
        });
        if result.is_err(){reg.stop();}
        result
    }
    fn stop(&self,r:&Reservation){
        if let Some(Held::Registered(reg))=&self.held{
            if reg.operation().matches_reservation(r){reg.stop();}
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
            reg.finish(&mut *self.service.lock().await,&HostClock,&mut *host,terminal).await
        }).map_err(|_|JournalError)?;
        self.held=Some(Held::Settled(settlement));Ok(())
    }
    fn settle(&mut self,instance:&Instance,uid:u32,r:&Reservation,op:&McpOperation,g:&Grant,o:&Output,_now:u64)->Result<()>{
        if !std::ptr::eq(instance,self.db)||uid!=self.uid||Handle::try_current().is_ok(){return Err(JournalError);}
        let Some(Held::Settled(s))=self.held.take() else{return Err(JournalError);};
        self.runtime.block_on(async{
            settlement::close(&mut *self.service.lock().await,&HostClock,s,instance,uid,r,op,g,o).await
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
