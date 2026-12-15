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
async fn verified_version(db:&Instance,uid:u32,scope:&PreferenceScope,id:&str,
    record:&store::ReviewedRevision)->Result<Version,Error>{
    let raw=db.read_cas_bytes(uid,scope,&ai_persistence::CasObject{
        namespace:ai_persistence::CasNamespace::Artifact,id:record.manifest_ref.clone()
    },record.revision.manifest_hash,remote_manifest::MAX_BYTES as u64).await.map_err(|_|Error::Reconcile)?;
    let entry=remote_manifest::decode(&raw,record.revision.manifest_hash)?;
    if entry.key.id!=id||entry.key.version!=record.revision.version{return Err(Error::Reconcile);}
    let digest=catalog::entry_digest(&entry)?;
    Ok(Version{revision:record.revision.number,installed:Installed{
        key:entry.key,digest,manifest:record.revision.manifest_hash}})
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
pub async fn stage_f01(db:&mut Instance,uid:u32,scope:&Scope,catalog:&Catalog,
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
