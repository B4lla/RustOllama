//! Product orchestration for recovered tools/list. Reuse F18's typed
//! DiscoveryOperation, supervisor, vault-use journal and F01 catalog CAS.
//! No raw token, second broker, automatic refresh or retry.
use super::{ProductCredentials,RestoredConnector,Connected,Error,Result,Login,now,fresh,account,canonical_entry,recovery_head};
use ai_domain::RunId;
use ai_persistence::{Instance,PolicyDecision,ToolAction,CasPhysicalLimits,CatalogKey,ConnectorAccountKey};
use ai_provider_gateway::credential_broker::{Access,CredentialRef,Node,Job,Limits,Grant,
    host::{Clock,Error as HostError,DiscoveryFlight,DiscoveryTerminal},
    mcp_adapter::{discovery::Operation,oauth::Observations}};
use ai_provider_gateway::credential_vault::Purpose;
use ai_tool_broker::{Action,Approval,Request,Policy,connector_session::{Host,Error as ProtocolError,brokered_discovery::{Plan,DiscoveryStage}},
    connectors::{ConnectorManager,invocation::dispatcher::mcp::{ReviewedToolSpec,Session,discovery::Discovery}},
    mcp_discovery::{Snapshot,Target},web_policy::RemotePolicy};
use sha2::{Digest,Sha256};
use std::future::Future;

/// Host-owned actual job and terminal observers; never a model callback.
/// Host also provides independent DNS/POST/operation approvals.
pub trait RediscoverySource:Host+Observations+Clock{
    fn execution(&mut self,operation:&Operation,now:u64)->Result<(Node,Job,Limits)>;
    fn terminal(&mut self,flight:&DiscoveryFlight,now:u64)->Result<DiscoveryTerminal>;
}
#[derive(Clone,PartialEq,Eq)]
struct PolicyFence{hashes:[[u8;32];3],workspace:[u8;32]}
async fn current(db:&Instance,uid:u32,r:&RestoredConnector,run:&RunId,credential:&CredentialRef,
    expected:u64,at:u64)->Result<PolicyFence>{
    let b=r.record.binding();
    db.verify_live_tool_scope(uid,&b.scope).await.map_err(Error::Store)?;
    let rs=db.run_session(uid,run).await.map_err(Error::Store)?.ok_or(Error::Denied)?;
    let project=rs.project.ok_or(Error::Denied)?;
    if rs.session!=r.session||Some(&rs.conversation)!=b.scope.conversation.as_ref()
        ||project.workspace!=b.scope.workspace||Some(&project.project)!=b.scope.project.as_ref()
        ||db.model_run_sequence(uid,&r.session,run).await.map_err(Error::Store)?.is_none()
        ||!db.connector_dispatch_clear(uid,&b.scope).await.map_err(Error::Store)?{
        return Err(Error::Denied);
    }
    let entry=canonical_entry(db,uid,&r.installation_scope,b,at).await?;
    if entry.endpoint.as_deref()!=Some(r.target.endpoint.as_str())||entry.key.version!=r.target.manifest.version{
        return Err(Error::Denied);
    }
    let reference=crate::connector_dispatch_backend::resident::oauth_authority::credential_ref(credential);
    let (head,digest)=db.brokered_connector_recovery_head(uid,&r.installation_scope,&r.session,&r.key,b,
        r.environment,&reference,at).await.map_err(Error::Store)?;
    if head!=expected||digest!=<[u8;32]>::from(Sha256::digest(r.record.metadata_bytes(at).map_err(|_|Error::Denied)?)){
        return Err(Error::Reconcile);
    }
    let mut hashes=[[0;32];3];let mut workspace=None;
    for (i,action) in [ToolAction::Credential,ToolAction::Network,ToolAction::Read].into_iter().enumerate(){
        let p=db.evaluate_tool_policy(uid,&r.session,action,r.target.binding.target_sha256,at)
            .await.map_err(Error::Store)?;
        let w=p.workspace_revision.ok_or(Error::Denied)?;
        if p.decision==PolicyDecision::Deny||workspace.is_some_and(|prior|prior!=w){return Err(Error::Denied);}
        workspace=Some(w);hashes[i]=p.hash;
    }
    Ok(PolicyFence{hashes,workspace:workspace.ok_or(Error::Denied)?})
}
fn review_request(op:&Operation,access:&Access)->Request{
    let mut h=Sha256::new();h.update(b"rustollama.product.mcp.rediscovery-consent.v1");h.update(op.digest());
    h.update(access.node.id);h.update(access.node.certificate_spki);h.update(access.node.epoch.to_be_bytes());
    let id=access.job.id.as_str().as_bytes();h.update((id.len() as u64).to_be_bytes());h.update(id);
    h.update(access.job.revision);h.update(access.job.fence.to_be_bytes());h.update(access.job.deadline_ms.to_be_bytes());
    h.update(access.limits.max_result_bytes.to_be_bytes());h.update(access.limits.effect_ms.to_be_bytes());
    Request{scope:op.plan().target().scope.clone(),action:Action::Credential,fingerprint:h.finalize().into()}
}
fn tick(host:&mut impl RediscoverySource,floor:u64,deadline:u64,until:tokio::time::Instant)->Result<u64>{
    let observed=host.current().ok_or(Error::Expired)?;
    let time=host.now_ms().map_err(|_|Error::Expired)?;
    let at=now(floor,deadline)?;
    if observed>time||time-observed>1000||time>at||at-time>1000||tokio::time::Instant::now()>=until{
        return Err(Error::Expired);
    }
    Ok(at)
}
impl ProductCredentials{
    /// Complete a recovered account with actual supervised tools/list,
    /// exact receipt, independent physical terminal and F01 publication.
    /// A failed post-grant operation is uncertain; never reissue or replay.
    pub async fn rediscover_connector<H,C,F,R>(&mut self,r:RestoredConnector,run:RunId,
        manager:&mut ConnectorManager,remote:&RemotePolicy,policy:&Policy,host:&mut H,
        deadline:u64,cancel:F,review_tools:R,limits:CasPhysicalLimits)->Result<Connected>
    where H:RediscoverySource,C:Future<Output=()>,F:FnMut()->C,
        R:FnOnce(&Target,&Snapshot,u64)->Result<Vec<ReviewedToolSpec>>{
        let uid=ai_ipc::linux::local_uid().map_err(|_|Error::Denied)?;
        let first=now(1,deadline)?;
        if deadline-first>60_000||deadline>r.record.expires_ms()||manager.scope()!=&r.target.scope{
            return Err(Error::Denied);
        }
        let until=tokio::time::Instant::now()+std::time::Duration::from_millis(deadline-first);
        let (db,broker)=self.ready_parts().map_err(Error::Product)?;
        let db=db.as_ref();
        let credential=broker.select_credential(first,&account(r.record.binding())?,Purpose::Connector)
            .await.map_err(|_|Error::Denied)?;
        if credential.id!=r.record.locator()||credential.generation!=r.record.generation(){return Err(Error::Reconcile);}
        let fence=current(db,uid,&r,&run,&credential,r.expected,first).await?;
        let at=tick(host,first,deadline,until)?;
        let plan=Plan::new(&r.record,&r.target,fresh()?,at,deadline).map_err(Error::Protocol)?;
        let metadata=Sha256::digest(r.record.metadata_bytes(at).map_err(|_|Error::Denied)?).into();
        let op=Operation::new(plan.clone(),credential.clone(),run.clone(),r.session.clone(),
            r.expected,metadata,fence.hashes[0],fence.workspace,at).map_err(|_|Error::Denied)?;
        let (node,job,bounds)=host.execution(&op,at)?;
        let access=op.access(node,job,bounds,at).map_err(|_|Error::Denied)?;
        let request=review_request(&op,&access);
        let text=format!("Rediscover tools/list for {} / {} at {}. Run: {}. Job: {}. Existing catalog revision: {}. No tools/call, token export or automatic activation.",
            r.key.installation,r.key.account,r.target.endpoint,run.as_str(),access.job.id.as_str(),r.expected);
        let approval=host.approve(&request,&text,deadline).map_err(Error::Protocol)?;
        let at=tick(host,at,deadline,until)?;
        if approval.expires_ms()!=deadline||current(db,uid,&r,&run,&credential,r.expected,at).await?!=fence{
            return Err(Error::Reconcile);
        }
        ai_tool_broker::installation_journal::require_review(&request,policy,approval,at).map_err(|_|Error::Denied)?;
        let (node,job,bounds)=host.execution(&op,at)?;
        if op.access(node,job,bounds,at).map_err(|_|Error::Denied)?!=access{return Err(Error::Denied);}
        let live=host.live(&access,at).map_err(|_|Error::Denied)?;
        let review=broker.review(at,access.clone(),&live,live.evidence.clone(),deadline-at)
            .await.map_err(|_|Error::Denied)?;
        let at=tick(host,at,deadline,until)?;
        if current(db,uid,&r,&run,&credential,r.expected,at).await?!=fence{return Err(Error::Reconcile);}
        let live=host.live(&access,at).map_err(|_|Error::Denied)?;
        let grant=broker.issue(at,review,&live,fresh()?,true,false).await.map_err(|_|Error::Reconcile)?;
        let result=async{
            let at=tick(host,at,deadline,until)?;
            if current(db,uid,&r,&run,&credential,r.expected,at).await?!=fence{return Err(Error::Reconcile);}
            let live=host.live(&access,at).map_err(|_|Error::Reconcile)?;
            let dispatch=broker.redeem(at,grant,access.node,&live).await.map_err(|_|Error::Reconcile)?;
            let stage=DiscoveryStage::new(plan,r.record.clone(),at).map_err(Error::Protocol)?;
            let flight=broker.discover_mcp(dispatch,op.clone(),stage,manager,remote,policy,host,cancel)
                .await.map_err(|_|Error::Reconcile)?;
            let at=tick(host,at,deadline,until)?;
            let receipt=flight.receipt().clone();
            if !flight.current(at){return Err(Error::Reconcile);}
            let publication_deadline=deadline.min(receipt.expires_ms()).min(flight.deadline_ms());
            let discovery=Discovery::Stateless(flight.snapshot().copy_stateless(&r.target,at).map_err(|_|Error::Denied)?);
            let specs=review_tools(&r.target,discovery.snapshot(),at)?;
            let at=tick(host,at,deadline,until)?;
            let catalog=discovery.review(Session{binding:r.target.binding.clone(),incarnation:fresh()?,
                protocol_revision:discovery.version().to_owned()},&r.target,specs,at).map_err(|_|Error::Denied)?;
            let request=super::super::connector_discovery_review(&r.installation_scope,&r.session,&r.key,
                &r.record,r.environment,r.expected,&discovery,&catalog,publication_deadline);
            let approval=host.approve(&request,"Publish freshly reviewed tool schemas. All exposures start Off.",publication_deadline)
                .map_err(Error::Protocol)?;
            let at=tick(host,at,publication_deadline,until)?;
            if approval.expires_ms()<publication_deadline||!flight.current(at)
                ||current(db,uid,&r,&run,&credential,r.expected,at).await?!=fence{return Err(Error::Reconcile);}
            ai_tool_broker::installation_journal::require_review(&request,policy,approval,at).map_err(|_|Error::Denied)?;
            let terminal=host.terminal(&flight,at)?;
            if terminal.grant!=grant||terminal.operation!=op.digest()||terminal.receipt!=receipt{
                return Err(Error::Reconcile);
            }
            let settled=broker.finish_discovery(flight,host,terminal).await.map_err(|_|Error::Reconcile)?;
            let at=tick(host,at,publication_deadline,until)?;
            // ready_parts() cannot be re-entered while the F18 hold exists.
            // Use the already leased Instance, never a second broker/DB.
            if current(db,uid,&r,&run,&credential,r.expected,at).await?!=fence{return Err(Error::Reconcile);}
            let at=tick(host,at,publication_deadline.min(settled.deadline_ms()),until)?;
            if !settled.current(at){return Err(Error::Reconcile);}
            let key=db.seal_brokered_mcp_catalog(uid,&r.installation_scope,&r.session,&r.key,&r.record,
                r.environment,r.expected,&r.target,&discovery,&catalog,at,limits).await.map_err(Error::Store)?;
            if key.account!=r.key||r.expected.checked_add(1)!=Some(key.revision){return Err(Error::Reconcile);}
            let at=tick(host,at,publication_deadline,until)?;
            let snapshot=broker.close_discovery_after_f01(host,settled,|actual,actual_receipt|async{
                if actual!=op||actual_receipt!=receipt||actual_receipt.snapshot()!=discovery.snapshot().digest(){
                    return Err(HostError::Recovery);
                }
                let fresh=now(at,publication_deadline).map_err(|_|HostError::Clock)?;
                if tokio::time::Instant::now()>=until
                    ||current(db,uid,&r,&run,&credential,key.revision,fresh).await.map_err(|_|HostError::Recovery)?!=fence{
                    return Err(HostError::Recovery);
                }
                db.verify_brokered_mcp_publication(uid,&r.installation_scope,&r.session,&key,&r.record,
                    r.environment,&r.target,&discovery,&catalog,fresh).await.map_err(|_|HostError::Recovery)?;
                Ok(())
            }).await.map_err(|_|Error::Reconcile)?;
            closed=true;
            let at=tick(host,at,publication_deadline,until)?;
            let selected=broker.select_credential(at,&account(r.record.binding())?,Purpose::Connector)
                .await.map_err(|_|Error::Reconcile)?;
            if selected!=credential||snapshot.digest()!=receipt.snapshot()
                ||current(db,uid,&r,&run,&credential,key.revision,at).await?!=fence{
                return Err(Error::Reconcile);
            }
            Ok((key,Discovery::Stateless(snapshot),catalog))
        }.await;
        match result{
            Ok((key,discovery,catalog))=>Ok(Connected{key:r.key,catalog_key:key,record:r.record,target:r.target,discovery,catalog}),
            Err(_)=>{
                // Keep the original F18 grant/hold for explicit recovery.
                // A failed F01 readback may already have published; do not
                // roll back or pretend the effect never happened.
                // After a successful close, an egress failure denies the
                // result but does not reopen or interrupt the settled grant.
                if !closed{
                    if let Ok(at)=host.now_ms(){let _=broker.interrupt(at,&grant).await;}
                    let _=broker.deliver_registered_stops();
                }
                Err(Error::Reconcile)
            }
        }
    }
}


/// One authenticated foreground peer for the entire account recovery and
/// discovery. Reuse the physical source's observations but never its
/// approval method: every credential/network/publication review is issued
/// by the same private consent channel. No browser path in recovery.
struct ConsentedRediscovery<'a,H>{
    source:&'a mut H,
    consent:&'a mut super::super::connector_consent::ScopedConsent,
    policy:&'a Policy,
    floor:u64,
    deadline:u64,
    until:tokio::time::Instant,
    active:Option<(Operation,Access)>,
    closed:bool,
}
impl<H:RediscoverySource> ConsentedRediscovery<'_,H>{
    fn gate(&mut self)->Option<u64>{
        if self.closed||!self.consent.channel().available()
            ||tokio::time::Instant::now()>=self.until{self.closed=true;return None;}
        let observed=self.source.current();
        let checked=self.now_ms().ok().filter(|at|*at>=self.floor
            &&observed.is_some_and(|o|o<=*at&&*at-o<=1000));
        match checked{
            Some(at)=>{self.floor=at;Some(at)},
            None=>{self.closed=true;None}
        }
    }
}
impl<H:RediscoverySource> Clock for ConsentedRediscovery<'_,H>{
    fn now_ms(&self)->std::result::Result<u64,HostError>{
        if self.closed||!self.consent.available()||tokio::time::Instant::now()>=self.until{
            return Err(HostError::Recovery);
        }
        let observed=self.source.now_ms()?;
        let at=ai_provider_gateway::credential_broker::host::SystemClock.now_ms()?;
        if at<observed||at-observed>1000||at<self.floor||at>=self.deadline{
            return Err(HostError::Clock);
        }
        Ok(at)
    }
}
impl<H:RediscoverySource> Host for ConsentedRediscovery<'_,H>{
    fn current(&mut self)->Option<u64>{self.gate()}
    fn approve(&mut self,r:&Request,description:&str,deadline:u64)->std::result::Result<Approval,ProtocolError>{
        self.gate().ok_or(ProtocolError::Expired)?;
        let deadline=deadline.min(self.deadline);
        let result=self.consent.channel().approve(self.policy,r,description,deadline);
        let Some(at)=self.gate() else{return Err(ProtocolError::Expired);};
        let approval=result?;
        if approval.expires_ms()<=at||approval.expires_ms()>deadline{return Err(ProtocolError::Denied);}
        Ok(approval)
    }
    fn open_authorization(&mut self,_:&str)->std::result::Result<(),ProtocolError>{Err(ProtocolError::Denied)}
}
impl<H:RediscoverySource> Observations for ConsentedRediscovery<'_,H>{
    fn live(&mut self,access:&Access,at:u64)->std::result::Result<ai_provider_gateway::credential_broker::Live,HostError>{
        let before=self.gate().filter(|n|*n>=at).ok_or(HostError::Recovery)?;
        let Some((op,expected))=&self.active else{return Err(HostError::Recovery);};
        if expected!=access||before>=op.deadline_ms(){return Err(HostError::Recovery);}
        let live=self.source.live(access,before)?;
        let after=self.gate().ok_or(HostError::Recovery)?;
        if !super::super::connector_execution_consent::live_exact(access,&live,after){
            self.closed=true;return Err(HostError::Recovery);
        }
        Ok(live)
    }
}
impl<H:RediscoverySource> RediscoverySource for ConsentedRediscovery<'_,H>{
    fn execution(&mut self,op:&Operation,at:u64)->Result<(Node,Job,Limits)>{
        let before=self.gate().filter(|n|*n>=at).ok_or(Error::Expired)?;
        if op.deadline_ms()>self.deadline{return Err(Error::Denied);}
        let (node,job,limits)=self.source.execution(op,before)?;
        let after=self.gate().ok_or(Error::Expired)?;
        let access=op.access(node,job.clone(),limits,after).map_err(|_|Error::Denied)?;
        if self.active.as_ref().is_some_and(|(o,a)|o!=op||a!=&access){
            self.closed=true;return Err(Error::Reconcile);
        }
        self.active=Some((op.clone(),access));
        Ok((node,job,limits))
    }
    fn terminal(&mut self,flight:&DiscoveryFlight,at:u64)->Result<DiscoveryTerminal>{
        let before=self.gate().filter(|n|*n>=at).ok_or(Error::Expired)?;
        let Some((op,access))=&self.active else{return Err(Error::Denied);};
        if op!=flight.operation()||flight.grant().audience!=access.node||!flight.current(before){
            return Err(Error::Reconcile);
        }
        // Terminal remains an independent observation from the actual
        // supervisor; the IPC review is not a substitute for these facts.
        let terminal=self.source.terminal(flight,before)?;
        let after=self.gate().ok_or(Error::Expired)?;
        if terminal.grant!=flight.grant()||terminal.operation!=flight.operation().digest()
            ||&terminal.receipt!=flight.receipt()||!terminal.effects_resolved
            ||!terminal.zero_additional_cost||!terminal.redaction_verified||!flight.current(after){
            self.closed=true;return Err(Error::Reconcile);
        }
        Ok(terminal)
    }
}
impl ProductCredentials{
    /// Recover and rediscover an existing account through one private
    /// foreground channel and one wall/elapsed deadline. No repeated
    /// browser exchange, no additional lease, and no retry on ambiguity.
    pub async fn recover_and_rediscover_with_consent<H,C,F,R>(&mut self,l:Login<'_>,key:&ConnectorAccountKey,
        run:RunId,manager:&mut ConnectorManager,remote:&RemotePolicy,policy:&Policy,source:&mut H,
        mut cancel:F,review_tools:R,limits:CasPhysicalLimits)->Result<Connected>
    where H:RediscoverySource,C:Future<Output=()>,F:FnMut()->C,
        R:FnOnce(&Target,&Snapshot,u64)->Result<Vec<ReviewedToolSpec>>{
        let uid=ai_ipc::linux::local_uid().map_err(|_|Error::Denied)?;
        let first=now(1,l.deadline)?;
        let deadline=l.deadline;
        if deadline-first>60_000||manager.scope()!=&l.binding.scope||l.scopes.len()>64
            ||l.scopes.iter().any(|s|s=="offline_access"){return Err(Error::Denied);}
        let until=tokio::time::Instant::now()+std::time::Duration::from_millis(deadline-first);
        let head={
            let (db,broker)=self.ready_parts().map_err(Error::Product)?;
            let rs=db.run_session(uid,&run).await.map_err(Error::Store)?.ok_or(Error::Denied)?;
            let project=rs.project.ok_or(Error::Denied)?;
            if &rs.session!=l.session||Some(&rs.conversation)!=l.binding.scope.conversation.as_ref()
                ||project.workspace!=l.binding.scope.workspace||Some(&project.project)!=l.binding.scope.project.as_ref()
                ||db.model_run_sequence(uid,l.session,&run).await.map_err(Error::Store)?.is_none(){
                return Err(Error::Denied);
            }
            recovery_head(db.as_ref(),uid,broker,&l,key,first).await?
        };
        let mut consent=self.open_connector_consent(l.binding.scope.clone(),deadline).await.map_err(Error::Product)?;
        if !consent.belongs_to(&self.instance,&l.binding.scope){return Err(Error::Denied);}
        let mut host=ConsentedRediscovery{source,consent:&mut consent,policy,floor:first,deadline,until,
            active:None,closed:false};
        let restored=self.restore_connector_using_host(l,key,manager,remote,policy,&mut host,first,until,head,&mut cancel).await?;
        host.gate().ok_or(Error::Expired)?;
        self.rediscover_connector(restored,run,manager,remote,policy,&mut host,deadline,cancel,review_tools,limits).await
    }
}
