//! Trusted in-process F17 preparation and staging adapter.
//! Not an IPC endpoint: the resident host must supply live policy and reviews.
//! F18 activation/credential fence is intentionally not bypassed.
use ai_persistence::{Instance,PreferenceScope,CasPhysicalLimits,remote_installation as store};
use ai_tool_broker::{Scope,Policy,Approval,connectors::ConnectorManager,
    marketplace_catalog::{self as catalog,Catalog,Change,Review,Operation,Installed,remote_manifest},
    installation_journal::{Plan,Head,Version}};
use std::time::{SystemTime,UNIX_EPOCH};

#[derive(Debug)]
pub enum Error { Denied,Expired,Reconcile,Store(store::Error),Catalog(catalog::Error),Journal(ai_tool_broker::installation_journal::Error) }
impl From<store::Error> for Error{fn from(e:store::Error)->Self{Self::Store(e)}}
impl From<catalog::Error> for Error{fn from(e:catalog::Error)->Self{Self::Catalog(e)}}
impl From<ai_tool_broker::installation_journal::Error> for Error{fn from(e:ai_tool_broker::installation_journal::Error)->Self{Self::Journal(e)}}
fn clock()->Result<u64,Error>{
    u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_|Error::Expired)?.as_millis())
        .map_err(|_|Error::Expired)
}
fn scope_for(scope:&Scope)->PreferenceScope{
    match &scope.project{Some(p)=>PreferenceScope::Project(p.clone()),None=>PreferenceScope::Workspace(scope.workspace.clone())}
}
async fn live(db:&Instance,uid:u32,scope:&Scope)->Result<(),Error>{
    db.verify_live_tool_scope(uid,scope).await.map_err(|_|Error::Denied)
}
async fn verified_entry(db:&Instance,uid:u32,scope:&PreferenceScope,id:&str,
    record:&store::ReviewedRevision)->Result<(Version,catalog::Entry),Error>{
    let raw=db.read_cas_bytes(uid,scope,&ai_persistence::CasObject{
        namespace:ai_persistence::CasNamespace::Artifact,id:record.manifest_ref.clone()
    },record.revision.manifest_hash,remote_manifest::MAX_BYTES as u64).await.map_err(|_|Error::Reconcile)?;
    let entry=remote_manifest::decode(&raw,record.revision.manifest_hash)?;
    if entry.key.id!=id||entry.key.version!=record.revision.version{return Err(Error::Reconcile);}
    let digest=catalog::entry_digest(&entry)?;
    Ok((Version{revision:record.revision.number,installed:Installed{
        key:entry.key.clone(),digest,manifest:record.revision.manifest_hash}},entry))
}
async fn verified_version(db:&Instance,uid:u32,scope:&PreferenceScope,id:&str,
    record:&store::ReviewedRevision)->Result<Version,Error>{
    Ok(verified_entry(db,uid,scope,id,record).await?.0)
}

/// Recover only durable metadata in a fresh process-local catalog/manager.
/// All records and previously activated manifests must verify before
/// publishing any projection. No cache-derived trust or OAuth restoration.
pub async fn restore_f01(db:&Instance,uid:u32,scope:&Scope,catalog:&mut Catalog,
    manager:&mut ConnectorManager,expected:u64,deadline:u64)->Result<u64,Error>{
    let first=clock()?;
    let budget=deadline.checked_sub(first).filter(|v|*v>0&&*v<=60_000).ok_or(Error::Expired)?;
    let until=tokio::time::Instant::now()+std::time::Duration::from_millis(budget);
    live(db,uid,scope).await?;
    let preference=scope_for(scope);
    let records=tokio::time::timeout_at(until,async{
        let snapshot=db.remote_installation_inventory(uid,scope.owner.as_str(),&preference,first).await?;
        let mut result=Vec::with_capacity(snapshot.len());
        for r in &snapshot{
            let (active,entry)=verified_entry(db,uid,&preference,&r.installation,&r.active).await?;
            let mut history=Vec::with_capacity(r.history.len());
            for old in &r.history{
                let (version,entry)=verified_entry(db,uid,&preference,&r.installation,old).await?;
                history.push((version.installed,entry));
            }
            result.push(catalog::RemoteInstallation{head:Head{installation:r.installation.clone(),
                revision:r.head.revision,activation:r.head.activation,active:Some(active),retired:false},
                entry,history});
        }
        live(db,uid,scope).await?;
        let at=clock()?;
        if at<first||at>=deadline||db.remote_installation_inventory(uid,scope.owner.as_str(),&preference,at).await?!=snapshot{
            return Err(Error::Reconcile);
        }
        Ok::<_,Error>(result)
    }).await.map_err(|_|Error::Expired)??;
    let at=clock()?;
    if at<first||at>=deadline||tokio::time::Instant::now()>=until{return Err(Error::Expired);}
    Ok(catalog.restore_remote_installations(scope,expected,manager,records,at,true)?)
}
fn to_store(h:&Head)->store::Head{
    store::Head{revision:h.revision,activation:h.activation,retired:h.retired,
        active:h.active.as_ref().map(|v|store::Revision{number:v.revision,
            version:v.installed.key.version.clone(),manifest_hash:v.installed.manifest})}
}
/// Reuse #23 F01 inventory to derive a plan. The caller must independently
/// review permissions and supply the review reference, not infer them from CAS.
pub async fn prepare_f01(db:&Instance,uid:u32,scope:&Scope,change:&Change,
    new_review:Option<([u8;32],String)>)->Result<Plan,Error>{
    if &change.request().scope!=scope{return Err(Error::Denied);}
    live(db,uid,scope).await?;
    let preference=scope_for(scope);
    let id=&change.previous().or(change.next()).ok_or(Error::Denied)?.key.id;
    let now=clock()?;
    let prior=db.remote_installation_record(uid,scope.owner.as_str(),&preference,id,now).await?;
    let head=match &prior{
        Some(r)=>{
            let v=verified_version(db,uid,&preference,id,&r.active).await?;
            if Some(&v.installed)!=change.previous(){return Err(Error::Reconcile);}
            Some(Head{installation:id.clone(),revision:r.head.revision,activation:r.head.activation,
                active:Some(v),retired:false})
        }
        None if change.previous().is_none()=>None,
        None=>return Err(Error::Reconcile),
    };
    let (rollback,reference,permissions,review_ref)=match change.operation(){
        Operation::Install|Operation::Update=>{
            let entry=change.entry().ok_or(Error::Denied)?;
            let (permissions,review_ref)=new_review.ok_or(Error::Denied)?;
            (None,remote_manifest::reference(entry)?,permissions,review_ref)
        }
        Operation::Rollback=>{
            if new_review.is_some(){return Err(Error::Denied);}
            let target=change.next().ok_or(Error::Denied)?;
            let old=prior.as_ref().and_then(|r|r.history.iter().find(|r|
                r.revision.version==target.key.version&&r.revision.manifest_hash==target.manifest))
                .ok_or(Error::Reconcile)?;
            let v=verified_version(db,uid,&preference,id,old).await?;
            if &v.installed!=target{return Err(Error::Reconcile);}
            (Some(v),old.manifest_ref.clone(),old.permissions,old.review_ref.clone())
        }
        Operation::Remove=>{
            let (permissions,review_ref)=new_review.ok_or(Error::Denied)?;
            (None,String::new(),permissions,review_ref)
        }
    };
    live(db,uid,scope).await?;
    let at=clock()?;
    if at<now||db.remote_installation_record(uid,scope.owner.as_str(),&preference,id,at).await?!=prior{
        return Err(Error::Reconcile);
    }
    Ok(Plan::prepare(scope,change,head,rollback,&reference,permissions,&review_ref,false)?)
}

/// Consume both exact reviews, verify the live scope and expected head,
/// then stage only the content-addressed manifest. Rollback is read-only.
/// No installation commit, account change, dispatch or automatic retry.
pub async fn stage_f01(db:&Instance,uid:u32,scope:&Scope,catalog:&Catalog,
    manager:&ConnectorManager,change:&Change,plan:&Plan,policy:&Policy,
    review:Review,journal_review:Approval,deadline:u64,limits:CasPhysicalLimits)->Result<(),Error>{
    if !plan.matches_change(scope,change){return Err(Error::Denied);}
    let first=clock()?;
    let deadline=deadline.min(journal_review.expires_ms());
    let budget=deadline.checked_sub(first).filter(|v|*v>0&&*v<=60_000).ok_or(Error::Expired)?;
    let until=tokio::time::Instant::now()+std::time::Duration::from_millis(budget);
    // Never trust a previously constructed Plan merely because it has the
    // right fingerprint. Re-derive it from the current F01 head and exact
    // historical CAS reference before consuming the reviews.
    let new_review=match change.operation(){
        Operation::Rollback=>None,
        _=>Some((plan.step().permissions,plan.step().review_ref.clone())),
    };
    let current=tokio::time::timeout_at(until,prepare_f01(db,uid,scope,change,new_review))
        .await.map_err(|_|Error::Expired)??;
    if current.step()!=plan.step()||current.prior()!=plan.prior(){return Err(Error::Reconcile);}
    live(db,uid,scope).await?;
    let now=clock()?;
    if now<first||now>=deadline||tokio::time::Instant::now()>=until{return Err(Error::Expired);}
    catalog.authorize_manifest_stage(scope,change,review,manager,policy,now,deadline)?;
    plan.authorize_commit(scope,policy,journal_review,now)?;
    let stage=remote_manifest::ManifestStage::from_plan(plan)?.ok_or(Error::Denied)?;
    let preference=scope_for(scope);
    let head=plan.prior().map(to_store);
    let readback=tokio::time::timeout_at(until,db.stage_remote_manifest(uid,scope.owner.as_str(),
        &preference,&plan.step().installation,head.as_ref(),&stage.reference,stage.hash,&stage.bytes,
        now,matches!(stage.operation,Operation::Install|Operation::Update),limits))
        .await.map_err(|_|Error::Reconcile)??;
    stage.verify_readback(&readback)?;
    live(db,uid,scope).await?;
    let at=clock()?;
    if at<now||at>=deadline||tokio::time::Instant::now()>=until{return Err(Error::Reconcile);}
    Ok(())
}

#[cfg(feature="linux-product-credentials")]
pub(crate) async fn commit_f01<B:ai_provider_gateway::credential_vault::OsStore>(
    db:&Instance,uid:u32,broker:&mut ai_provider_gateway::credential_broker::host::Service<B>,
    scope:&Scope,catalog:&mut Catalog,manager:&mut ConnectorManager,
    book:&mut ai_tool_broker::connector_oauth::custody::Book,
    change:Change,plan:Plan,policy:&Policy,review:Review,journal_review:Approval,deadline:u64,
)->Result<u64,Error>{
    if !plan.matches_change(scope,&change){return Err(Error::Denied);}
    let id=plan.step().installation.clone();
    if !matches!(id.as_str(),"vercel"|"neon"|"stripe")||!book.connector_quiescent(scope,&id){
        return Err(Error::Denied);
    }
    // Only the typed connector registry, not arbitrary endpoints using its name.
    let profile=catalog::initial::profile(&id).ok_or(Error::Denied)?;
    if change.entry().is_some_and(|e|e.endpoint.as_deref()!=Some(profile.endpoint)
        ||e.channel!=catalog::Channel::RemoteHttp){return Err(Error::Denied);}
    let first=clock()?;
    let deadline=deadline.min(journal_review.expires_ms());
    let budget=deadline.checked_sub(first).filter(|v|*v>0&&*v<=60_000).ok_or(Error::Expired)?;
    let until=tokio::time::Instant::now()+std::time::Duration::from_millis(budget);
    let time=||->Result<u64,Error>{
        let at=clock()?;
        if at<first||at>=deadline||tokio::time::Instant::now()>=until{return Err(Error::Expired);}
        Ok(at)
    };
    let new_review=match change.operation(){
        Operation::Rollback=>None,
        _=>Some((plan.step().permissions,plan.step().review_ref.clone())),
    };
    let current=prepare_f01(db,uid,scope,&change,new_review).await?;
    if current.step()!=plan.step()||current.prior()!=plan.prior(){return Err(Error::Reconcile);}
    let preference=scope_for(scope);
    // Verify the previous endpoint as well as the new one. An older
    // untyped/custom manifest must not be retired using a typed F18 fence.
    if let Some(prior)=db.remote_installation_record(uid,scope.owner.as_str(),&preference,&id,time()?).await?{
        let raw=db.read_cas_bytes(uid,&preference,&ai_persistence::CasObject{
            namespace:ai_persistence::CasNamespace::Artifact,id:prior.active.manifest_ref.clone()
        },prior.active.revision.manifest_hash,remote_manifest::MAX_BYTES as u64).await.map_err(|_|Error::Reconcile)?;
        let entry=remote_manifest::decode(&raw,prior.active.revision.manifest_hash)?;
        if entry.key.id!=id||entry.endpoint.as_deref()!=Some(profile.endpoint)
            ||Some(&prior.head)!=plan.prior().map(to_store).as_ref(){return Err(Error::Denied);}
    } else if plan.prior().is_some(){return Err(Error::Reconcile);}
    let accounts=db.remote_installation_live_accounts(uid,scope.owner.as_str(),&preference,&id).await?;
    let provider=ai_provider_gateway::ProviderId::parse(&id).map_err(|_|Error::Denied)?;
    let mut fence=broker.connector_retirement_fence(time()?,&scope.owner,&provider,store::account_ids(&accounts))
        .await.map_err(|_|Error::Denied)?;
    let stage=remote_manifest::ManifestStage::from_plan(&plan)?;
    if let Some(stage)=&stage{
        let raw=db.read_cas_bytes(uid,&preference,&ai_persistence::CasObject{
            namespace:ai_persistence::CasNamespace::Artifact,id:stage.reference.clone()
        },stage.hash,remote_manifest::MAX_BYTES as u64).await.map_err(|_|Error::Reconcile)?;
        stage.verify_readback(&raw)?;
    }
    let step=plan.step();
    let command=store::Step{
        installation:id.clone(),
        operation:match step.operation{
            Operation::Install=>store::Operation::Install,Operation::Update=>store::Operation::Update,
            Operation::Rollback=>store::Operation::Rollback,Operation::Remove=>store::Operation::Remove,
        },
        expected:plan.prior().map(to_store),
        target:match (&step.next,step.target_revision){
            (Some(i),Some(number))=>Some(store::Revision{number,version:i.key.version.clone(),manifest_hash:i.manifest}),
            (None,None)=>None,_=>return Err(Error::Denied),
        },
        manifest_ref:step.manifest_ref.clone(),manifest_bytes:stage.as_ref().map(|s|s.bytes.len() as u64),
        permissions:step.permissions,review_ref:step.review_ref.clone(),fingerprint:step.fingerprint,
        expected_accounts:accounts,
    };
    live(db,uid,scope).await?;
    let now=time()?;
    let permit=catalog.authorize_remote_commit(scope,change,review,manager,policy,now,deadline)?;
    plan.authorize_commit(scope,policy,journal_review,now)?;
    // No cancel/timeout of the write future: uncertain effects are never retried.
    // Invalidate only the process-local projection before attempting commit.
    book.invalidate_connector(manager,&id,now,true).map_err(|_|Error::Reconcile)?;
    let result=async{
        let at=time()?;
        let committed=db.commit_remote_installation(uid,scope.owner.as_str(),&preference,&command,at,deadline,&mut fence).await?;
        let at=time()?;
        fence.recheck(at).await.map_err(|_|Error::Reconcile)?;
        live(db,uid,scope).await?;
        if db.remote_installation_head(uid,scope.owner.as_str(),&preference,&id).await?.as_ref()!=Some(&committed.head)
            ||!db.remote_installation_live_accounts(uid,scope.owner.as_str(),&preference,&id).await?.is_empty(){
            return Err(Error::Reconcile);
        }
        if committed.head.active!=command.target||!committed.accounts_revoked{return Err(Error::Reconcile);}
        let active=match (committed.head.active,&plan.step().next){
            (Some(r),Some(i))=>Some(Version{revision:r.number,installed:i.clone()}),
            (None,None)=>None,_=>return Err(Error::Reconcile),
        };
        let receipt=plan.confirm(scope,ai_tool_broker::installation_journal::Committed{
            step:command.fingerprint,head:Head{installation:id.clone(),revision:committed.head.revision,
                activation:committed.head.activation,active,retired:committed.head.retired},
            evidence:committed.evidence,accounts_revoked:committed.accounts_revoked,
        },true)?;
        Ok(catalog.project_remote_commit(scope,permit,manager,receipt,time()?)?)
    }.await;
    match result{
        Ok(revision)=>Ok(revision),
        Err(_)=>{let _=manager.uninstall(&id);Err(Error::Reconcile)}
    }
}

#[cfg(feature="linux-product-credentials")]
pub struct RetirementReview {
    request:ai_tool_broker::Request,
    head:Option<store::Head>,
    generations:Vec<(String,u64)>,
    inventory:ai_provider_gateway::credential_broker::host::ConnectorRetirementInventory,
    provider:String,
    expires:u64,
}
#[cfg(feature="linux-product-credentials")]
impl RetirementReview {
    pub fn request(&self)->&ai_tool_broker::Request{&self.request}
    pub fn accounts(&self)->&[String]{&self.inventory.accounts}
    pub fn pending(&self)->&[String]{&self.inventory.pending}
    pub fn expires_ms(&self)->u64{self.expires}
}
#[cfg(feature="linux-product-credentials")]
pub(crate) async fn preview_retirement<B:ai_provider_gateway::credential_vault::OsStore>(
    db:&Instance,uid:u32,broker:&mut ai_provider_gateway::credential_broker::host::Service<B>,
    scope:&Scope,provider:&str,deadline:u64,
)->Result<RetirementReview,Error>{
    use sha2::{Digest,Sha256};
    let now=clock()?;
    if deadline.checked_sub(now).is_none_or(|v|v==0||v>60_000)
        ||!matches!(provider,"vercel"|"neon"|"stripe"){return Err(Error::Denied);}
    live(db,uid,scope).await?;
    let preference=scope_for(scope);
    let record=db.remote_installation_record(uid,scope.owner.as_str(),&preference,provider,now).await?;
    if let Some(record)=&record{
        let (_,entry)=verified_entry(db,uid,&preference,provider,&record.active).await?;
        if entry.endpoint.as_deref()!=catalog::initial::profile(provider).map(|p|p.endpoint){
            return Err(Error::Denied);
        }
    }
    let head=record.map(|r|r.head);
    let generations=db.remote_installation_live_accounts(uid,scope.owner.as_str(),&preference,provider).await?;
    let typed=ai_provider_gateway::ProviderId::parse(provider).map_err(|_|Error::Denied)?;
    let inventory=broker.connector_retirement_inventory(now,&scope.owner,&typed,&store::account_ids(&generations))
        .await.map_err(|_|Error::Denied)?;
    live(db,uid,scope).await?;
    if db.remote_installation_head(uid,scope.owner.as_str(),&preference,provider).await?!=head
        ||db.remote_installation_live_accounts(uid,scope.owner.as_str(),&preference,provider).await?!=generations
        ||clock()? >= deadline{return Err(Error::Reconcile);}
    let mut h=Sha256::new();
    h.update(b"rustollama.connector.principal-retirement.v1");
    fn field(h:&mut Sha256,s:&str){h.update((s.len() as u64).to_le_bytes());h.update(s.as_bytes());}
    for id in [scope.owner.as_str(),scope.workspace.as_str(),scope.project.as_ref().map_or("",|p|p.as_str()),
        scope.conversation.as_ref().map_or("",|c|c.as_str()),provider]{field(&mut h,id);}
    h.update(deadline.to_le_bytes());h.update(inventory.revisions.0.to_le_bytes());h.update(inventory.revisions.1.to_le_bytes());
    if let Some(head)=&head{
        h.update([1]);h.update(head.revision.to_le_bytes());h.update(head.activation.to_le_bytes());
        if let Some(active)=&head.active{h.update(active.manifest_hash);}
    }else{h.update([0]);}
    h.update((generations.len() as u64).to_le_bytes());
    for (id,epoch) in &generations{field(&mut h,id);h.update(epoch.to_le_bytes());}
    for list in [&inventory.accounts,&inventory.pending]{
        h.update((list.len() as u64).to_le_bytes());for id in list{field(&mut h,id);}
    }
    Ok(RetirementReview{request:ai_tool_broker::Request{scope:scope.clone(),action:ai_tool_broker::Action::Credential,
        fingerprint:h.finalize().into()},head,generations,inventory,provider:provider.into(),expires:deadline})
}
#[cfg(feature="linux-product-credentials")]
pub(crate) async fn retire_reviewed<B:ai_provider_gateway::credential_vault::OsStore>(
    db:&Instance,uid:u32,broker:&mut ai_provider_gateway::credential_broker::host::Service<B>,
    scope:&Scope,manager:&mut ConnectorManager,book:&mut ai_tool_broker::connector_oauth::custody::Book,
    review:RetirementReview,policy:&Policy,approval:Approval,
)->Result<usize,Error>{
    if &review.request.scope!=scope||manager.scope()!=scope||!book.connector_quiescent(scope,&review.provider){
        return Err(Error::Denied);
    }
    let start=clock()?;
    let deadline=review.expires.min(approval.expires_ms());
    let budget=deadline.checked_sub(start).filter(|v|*v>0&&*v<=60_000).ok_or(Error::Expired)?;
    let until=tokio::time::Instant::now()+std::time::Duration::from_millis(budget);
    let now=||->Result<u64,Error>{let at=clock()?;if at<start||at>=deadline||tokio::time::Instant::now()>=until{
        return Err(Error::Expired);}Ok(at)};
    let current=preview_retirement(db,uid,broker,scope,&review.provider,review.expires).await?;
    if current.request!=review.request||current.head!=review.head||current.generations!=review.generations
        ||current.inventory!=review.inventory{return Err(Error::Reconcile);}
    ai_tool_broker::installation_journal::require_review(&review.request,policy,approval,now()?)?;
    let typed=ai_provider_gateway::ProviderId::parse(&review.provider).map_err(|_|Error::Denied)?;
    let preference=scope_for(scope);
    book.invalidate_connector(manager,&review.provider,now()?,true).map_err(|_|Error::Reconcile)?;
    let result=async{
        for id in &review.inventory.pending{
            live(db,uid,scope).await?;
            if db.remote_installation_head(uid,scope.owner.as_str(),&preference,&review.provider).await?!=review.head
                ||db.remote_installation_live_accounts(uid,scope.owner.as_str(),&preference,&review.provider).await?!=review.generations{
                return Err(Error::Reconcile);
            }
            let account=ai_provider_gateway::AccountKey{owner:scope.owner.clone(),provider:typed.clone(),
                account:ai_provider_gateway::AccountId::parse(id).map_err(|_|Error::Denied)?};
            // No cancellation or retry of anchored revocation writes.
            let stops=broker.revoke_account(now()?,&account).await.map_err(|_|Error::Reconcile)?;
            broker.deliver_registered_stops().map_err(|_|Error::Reconcile)?;
            if !stops.is_empty(){return Err(Error::Reconcile);}
        }
        let final_state=broker.connector_retirement_inventory(now()?,&scope.owner,&typed,&store::account_ids(&review.generations))
            .await.map_err(|_|Error::Reconcile)?;
        if final_state.accounts!=review.inventory.accounts||!final_state.pending.is_empty(){return Err(Error::Reconcile);}
        live(db,uid,scope).await?;
        if db.remote_installation_head(uid,scope.owner.as_str(),&preference,&review.provider).await?!=review.head
            ||db.remote_installation_live_accounts(uid,scope.owner.as_str(),&preference,&review.provider).await?!=review.generations{
            return Err(Error::Reconcile);
        }
        now()?;
        Ok(review.inventory.pending.len())
    }.await;
    result.map_err(|_|Error::Reconcile)
}
