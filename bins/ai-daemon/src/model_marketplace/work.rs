//! One foreground range from an existing registered download. Reuses
//! model-store's durable queue, retry gate, quota and redirect transport.
//! No second scheduler, raw URL, caller-selected quota, or ambient grants.
use super::{Library,Host,Error as LibraryError,Hash,quota};
use crate::{catalog_sync,operational_policy::Effective};
use ai_model_store::{download::{self,Budget,Spec,Session,Progress,MAX_RANGE},
    download_dispatch,download_retry::State,redirect_download as transport};
use ai_persistence::Instance;
use ai_tool_broker::{Scope,Request,Action,Decision,Approval,web_policy::RemotePolicy};
use std::{future::Future,net::{IpAddr,Ipv4Addr},time::Duration};

#[derive(Debug)]
pub enum Error{
    Denied,Expired,Library(LibraryError),Download(download::Error),
    Transport(transport::Error),Upstream(ai_model_store::upstream::Error),
    Catalog(ai_model_store::marketplace::Error),ReconciliationRequired,
}
type Result<T>=std::result::Result<T,Error>;
impl From<LibraryError> for Error{fn from(e:LibraryError)->Self{Self::Library(e)}}
impl From<download::Error> for Error{fn from(e:download::Error)->Self{Self::Download(e)}}
impl From<transport::Error> for Error{fn from(e:transport::Error)->Self{Self::Transport(e)}}
#[derive(Debug)]
pub struct Step{
    pub progress:Progress,pub generation:u64,pub paused:bool,pub retry:State,
    pub transferred:bool,
}
fn step(s:&Session<'_>,transferred:bool)->Step{
    Step{progress:s.progress(),generation:s.checkpoint_generation(),paused:s.is_paused(),
        retry:s.retry_state(),transferred}
}
struct Clock{last:u64,deadline:u64,wall:tokio::time::Instant,blocked:bool}
impl Clock{
    fn observe(&mut self,host:&mut impl catalog_sync::Host,scope:&Scope,revision:u64)->Option<u64>{
        if self.blocked||tokio::time::Instant::now()>=self.wall{self.blocked=true;return None;}
        match host.current(scope,revision).filter(|n|*n>=self.last&&*n<self.deadline){
            Some(n)=>{self.last=n;Some(n)},
            None=>{self.blocked=true;None},
        }
    }
}
async fn until<C:Future<Output=()>>(cancel:C,deadline:tokio::time::Instant){
    tokio::select!{biased;_=cancel=>{},_=tokio::time::sleep_until(deadline)=>{}}
}
async fn ask(host:&mut impl catalog_sync::Host,clock:&mut Clock,scope:&Scope,effective:&Effective,
    req:&Request,description:&str,deadline:u64)->Result<(Approval,u64)>{
    if &req.scope!=scope||effective.policy.decide(req)!=Decision::Ask{return Err(Error::Denied);}
    clock.observe(host,scope,effective.revision).ok_or(Error::Expired)?;
    let approval=host.approve(req,description,deadline).await.map_err(|_|Error::Denied)?;
    let now=clock.observe(host,scope,effective.revision).filter(|n|*n<deadline).ok_or(Error::Expired)?;
    Ok((approval,now))
}

/// Existing library and exact policy fence are owned by the authenticated
/// host. Fresh Spec must come from the upstream reviewed catalog; this
/// consumer cannot mint one. The cancellation source must remain signalled
/// across all calls (including redirected hops). No publish or runtime load.
/// Require authoritative quiescence/volume exclusion; the Linux observer
/// deliberately cannot claim it. Revalidate the binding before and after.
pub async fn run_existing_range<H,C,F>(
    library:&mut Library,instance:&Instance,host:&mut H,scope:&Scope,effective:&Effective,
    mut remote:RemotePolicy,spec:Spec,resume:bool,nonce:Hash,attempt_nonce:Hash,
    deadline:u64,mut cancelled:impl FnMut()->bool,mut cancel:F,
)->Result<Step>
where H:Host+catalog_sync::Host,C:Future<Output=()>,F:FnMut()->C{
    if scope.conversation.is_none()||scope.owner.as_str()!=library.owner.as_str()
        ||spec.owner()!=library.identity.owner||nonce==[0;32]||attempt_nonce==[0;32]
        ||!effective.restrictions.remote_network||!effective.restrictions.filesystem_writes
        ||!effective.restrictions.installation
        ||!host.quiescent(library.uid,&library.owner,library.snapshot.binding){
        return Err(Error::Denied);
    }
    library.recheck(instance,host).await?;
    effective.restrict_browser(&mut remote,scope,true).map_err(|_|Error::Denied)?;
    let(enabled,_,limits)=remote.settings(scope,true).map_err(|_|Error::Denied)?;
    let chunk=MAX_RANGE.min(limits.wire_bytes).min(limits.decoded_bytes);
    if !enabled||chunk==0{return Err(Error::Denied);}
    let start=host.current(scope,effective.revision).filter(|n|*n>0).ok_or(Error::Expired)?;
    let remaining=deadline.checked_sub(start).filter(|n|*n>0&&*n<=300_000).ok_or(Error::Expired)?;
    let mut clock=Clock{last:start,deadline,wall:tokio::time::Instant::now()+Duration::from_millis(remaining),blocked:false};
    let owner=library.identity.owner;
    let budget=Budget{reserved_bytes:library.snapshot.policy.max_store_bytes,jobs:64,chunk_bytes:chunk};
    let quota=quota(library.snapshot.policy);
    let nonce=download_dispatch::library_work_nonce(nonce,library.snapshot.binding.library,
        library.snapshot.revision,effective.revision,budget)?;
    let job=spec.id().to_owned();
    library.store.installed_models(library.identity,quota.inventory_limit,true,&mut cancelled)
        .map_err(LibraryError::Cas)?;
    let now=clock.observe(host,scope,effective.revision).ok_or(Error::Expired)?;
    let review=if resume{
        library.store.preview_resume(owner,&job,budget.jobs,now,nonce,true,&mut cancelled)?
    }else{
        library.store.preview_dispatch(owner,&job,budget.jobs,now,nonce,true,&mut cancelled)?
    };
    let fingerprint=review.fingerprint();
    let review_deadline=deadline.min(review.expires_ms());
    let req=Request{scope:scope.clone(),action:Action::Write,fingerprint};
    let description=format!("{} existing download {} at generation {}, received {} of {} bytes; range cap {} bytes",
        if resume{"Resume"}else{"Claim"},job,review.job().generation,
        review.job().progress.received,review.job().progress.total,chunk);
    let(approval,_)=ask(host,&mut clock,scope,effective,&req,&description,review_deadline).await?;
    library.recheck(instance,host).await?;
    if !host.quiescent(library.uid,&library.owner,library.snapshot.binding)||cancelled(){return Err(Error::Denied);}
    let now=clock.observe(host,scope,effective.revision).filter(|n|*n<review_deadline).ok_or(Error::Expired)?;
    let approval_deadline=review_deadline.min(approval.expires_ms());
    let auth=effective.policy.authorize(&req,Some(approval),now).map_err(|_|Error::Denied)?;
    if !auth.matches(&req,now)||now>=approval_deadline{return Err(Error::Denied);}
    let result:Result<Step>=async{
        let mut session=review.claim(&mut library.store,spec,budget,quota,fingerprint,now,true,
            ||cancelled()||clock.observe(host,scope,effective.revision).is_none_or(|t|t>=approval_deadline))?;
        let now=clock.observe(host,scope,effective.revision).ok_or(Error::Expired)?;
        // Cancelled resumption can require a retry delay. Do not sleep
        // while holding the library lock or silently reset the retry gate.
        match session.retry_state(){
            State::Waiting{not_before_ms,..} if now<not_before_ms=>return Ok(step(&session,false)),
            State::Ready|State::Waiting{..}=>{},
            _=>return Err(Error::Denied),
        }
        if cancelled(){return Ok(step(&session,false));}
        let range=session.next()?;
        let mut hop=transport::Hop::start(&mut session,range,owner,now,attempt_nonce)?;
        loop{
            let prepared=async{
                let now=clock.observe(host,scope,effective.revision).ok_or(Error::Expired)?;
                let dns=transport::dns(&remote,scope,&session,&hop,owner,now)?;
                let domain=hop.domain()?;
                let(a,t)=ask(host,&mut clock,scope,effective,dns.request(),
                    &format!("Resolve reviewed download host {domain}"),deadline).await?;
                let auth=effective.policy.authorize(dns.request(),Some(a),t).map_err(|_|Error::Denied)?;
                let answers=transport::resolve(dns,auth,t,until(cancel(),clock.wall)).await?;
                let peer=answers.iter().find_map(|ip|match ip{IpAddr::V4(v)=>Some(*v),_=>None})
                    .ok_or(Error::Denied)?;
                let t=clock.observe(host,scope,effective.revision).ok_or(Error::Expired)?;
                let req=transport::request(&remote,scope,&session,&hop,owner,t,&answers,peer)?;
                let(a,_)=ask(host,&mut clock,scope,effective,&req,
                    &format!("GET reviewed range via {domain} ({peer}:443), hop {}",hop.count()),deadline).await?;
                Ok::<(Vec<IpAddr>,Ipv4Addr,Approval),Error>((answers,peer,a))
            }.await;
            let(answers,peer,approval)=match prepared{
                Ok(p)=>p,
                Err(e)=>{
                    // A consumed approval or denied DNS never leaves an
                    // outstanding attempt eligible for automatic replay.
                    hop.cancel(&mut session,clock.last).map_err(|_|Error::ReconciliationRequired)?;
                    return Err(e);
                }
            };
            let approval_end=approval.expires_ms().min(deadline);
            let now=match clock.observe(host,scope,effective.revision).filter(|n|*n<approval_end){
                Some(n)=>n,
                None=>{
                    hop.cancel(&mut session,clock.last).map_err(|_|Error::ReconciliationRequired)?;
                    return Err(Error::Expired);
                }
            };
            let wall=clock.wall.min(tokio::time::Instant::now()+Duration::from_millis(approval_end-now));
            match transport::fetch(&remote,scope,&mut session,hop,owner,&answers,peer,&effective.policy,approval,
                ||clock.observe(host,scope,effective.revision).filter(|n|*n<approval_end),until(cancel(),wall)).await?{
                transport::Outcome::Redirect(next)=>hop=next,
                transport::Outcome::Appended(_)=>return Ok(step(&session,true)),
            }
        }
    }.await;
    library.recheck(instance,host).await.map_err(|_|Error::ReconciliationRequired)?;
    if clock.observe(host,scope,effective.revision).is_none(){return Err(Error::ReconciliationRequired);}
    result
}


/// The same registered library, authoritative settings and reservation
/// used by the range worker. No separate queue or user-provided quota.
async fn admission<H:Host+catalog_sync::Host>(
    library:&Library,instance:&Instance,host:&mut H,scope:&Scope,effective:&Effective,
    spec:Spec,mode:download_dispatch::OpenMode,nonce:Hash,deadline:u64,
    mut cancelled:impl FnMut()->bool,
)->Result<(download_dispatch::OpenReview,Clock,u64)>{
    if scope.conversation.is_none()||scope.owner.as_str()!=library.owner.as_str()
        ||spec.owner()!=library.identity.owner||!effective.restrictions.filesystem_writes
        ||!effective.restrictions.installation
        ||!host.quiescent(library.uid,&library.owner,library.snapshot.binding){
        return Err(Error::Denied);
    }
    library.recheck(instance,host).await?;
    let start=host.current(scope,effective.revision).filter(|n|*n>0).ok_or(Error::Expired)?;
    let remaining=deadline.checked_sub(start).filter(|n|*n>0&&*n<=300_000).ok_or(Error::Expired)?;
    let mut clock=Clock{last:start,deadline,wall:tokio::time::Instant::now()+Duration::from_millis(remaining),blocked:false};
    let budget=Budget{reserved_bytes:library.snapshot.policy.max_store_bytes,jobs:64,chunk_bytes:MAX_RANGE};
    let quota=quota(library.snapshot.policy);
    let nonce=download_dispatch::library_work_nonce(nonce,library.snapshot.binding.library,
        library.snapshot.revision,effective.revision,budget)?;
    library.store.installed_models(library.identity,quota.inventory_limit,true,&mut cancelled)
        .map_err(LibraryError::Cas)?;
    let now=clock.observe(host,scope,effective.revision).ok_or(Error::Expired)?;
    let review=library.store.preview_open(spec,budget,quota,mode,now,nonce,true,&mut cancelled)?;
    let expires=deadline.min(review.expires_ms());
    let req=Request{scope:scope.clone(),action:Action::Write,fingerprint:review.fingerprint()};
    let description=format!("{mode:?} download {} ({} bytes); library revision {}; reserve full verified staging copy",
        review.job(),review.bytes(),library.snapshot.revision);
    let(approval,_)=ask(host,&mut clock,scope,effective,&req,&description,expires).await?;
    let approval_end=expires.min(approval.expires_ms());
    library.recheck(instance,host).await?;
    if !host.quiescent(library.uid,&library.owner,library.snapshot.binding)||cancelled(){return Err(Error::Denied);}
    let now=clock.observe(host,scope,effective.revision).filter(|t|*t<approval_end).ok_or(Error::Expired)?;
    let auth=effective.policy.authorize(&req,Some(approval),now).map_err(|_|Error::Denied)?;
    if !auth.matches(&req,now){return Err(Error::Denied);}
    Ok((review,clock,approval_end))
}

#[derive(Debug)]
pub struct Queued{pub job:String,pub state:Step}
/// Create exactly one absent checkpoint/reservation from a fresh upstream
/// Spec. The ordinary range worker consumes this same durable job later.
/// No DNS or transfer at admission; no implicit dispatch.
pub async fn enqueue<H:Host+catalog_sync::Host>(
    library:&mut Library,instance:&Instance,host:&mut H,scope:&Scope,effective:&Effective,
    spec:Spec,nonce:Hash,deadline:u64,mut cancelled:impl FnMut()->bool,
)->Result<Queued>{
    let(review,mut clock,approval_end)=admission(library,instance,host,scope,effective,spec,
        download_dispatch::OpenMode::Create,nonce,deadline,&mut cancelled).await?;
    let job=review.job().to_owned();let fingerprint=review.fingerprint();
    let now=clock.observe(host,scope,effective.revision).filter(|t|*t<approval_end).ok_or(Error::Expired)?;
    let result=review.open(&mut library.store,fingerprint,now,true,
        ||cancelled()||clock.observe(host,scope,effective.revision).is_none_or(|t|t>=approval_end))
        .map(|session|step(&session,false));
    let state=result.map_err(|_|Error::ReconciliationRequired)?;
    library.recheck(instance,host).await.map_err(|_|Error::ReconciliationRequired)?;
    let inventory=library.store.pending_downloads(library.identity.owner,64,true,||false)
        .map_err(|_|Error::ReconciliationRequired)?;
    if !inventory.jobs.iter().any(|j|j.id==job&&j.progress==state.progress&&j.generation==state.generation
        &&j.state==download::PartialState::Empty&&!j.paused&&j.retry_state==State::Ready)
        ||clock.observe(host,scope,effective.revision).is_none(){return Err(Error::ReconciliationRequired);}
    Ok(Queued{job,state})
}

#[derive(Debug)]
pub struct Published{
    pub job:String,pub manifest:String,pub blob:String,pub bytes:u64,pub reused_blob:bool,
}
/// Publish a fully downloaded existing job. Opening verifies the complete
/// prefix; a separate exact Install approval authorizes CAS publication.
/// Retain the partial, never tag, delete, activate or load the runtime.
pub async fn publish_completed<H:Host+catalog_sync::Host>(
    library:&mut Library,instance:&Instance,host:&mut H,scope:&Scope,effective:&Effective,
    spec:Spec,nonce:Hash,install_nonce:Hash,deadline:u64,mut cancelled:impl FnMut()->bool,
)->Result<Published>{
    if install_nonce==[0;32]||install_nonce==nonce{return Err(Error::Denied);}
    let(review,mut clock,approval_end)=admission(library,instance,host,scope,effective,spec,
        download_dispatch::OpenMode::Complete,nonce,deadline,&mut cancelled).await?;
    let job=review.job().to_owned();let fingerprint=review.fingerprint();let bytes=review.bytes();
    let limits=ai_model_store::Limits{max_import_bytes:bytes,
        max_committed_blob_bytes:library.snapshot.policy.max_store_bytes,metadata_bytes:64*1024*1024};
    let budget=Budget{reserved_bytes:library.snapshot.policy.max_store_bytes,jobs:64,chunk_bytes:MAX_RANGE};
    let install_nonce=download_dispatch::library_work_nonce(install_nonce,library.snapshot.binding.library,
        library.snapshot.revision,effective.revision,budget)?;
    let uid=library.uid;let owner=library.owner.clone();let snapshot=library.snapshot;
    let now=clock.observe(host,scope,effective.revision).filter(|t|*t<approval_end).ok_or(Error::Expired)?;
    let result:Result<ai_model_store::Imported>=async{
        let mut session=review.open(&mut library.store,fingerprint,now,true,
            ||cancelled()||clock.observe(host,scope,effective.revision).is_none_or(|t|t>=approval_end))?;
        let now=clock.observe(host,scope,effective.revision).ok_or(Error::Expired)?;
        let review=session.preview_install(limits,now,install_nonce,true)?;
        let fingerprint=review.fingerprint();
        let expires=deadline.min(review.expires_ms());
        let req=Request{scope:scope.clone(),action:Action::Install,fingerprint};
        let description=format!("Publish verified download {} as inert manifest {} ({} bytes); keep partial",
            job,review.manifest_id(),bytes);
        let(approval,_)=ask(host,&mut clock,scope,effective,&req,&description,expires).await?;
        let approval_end=expires.min(approval.expires_ms());
        // Session owns the Store borrow. Revalidate the authoritative DB
        // policy and host reservation without opening a second Store.
        let live=instance.model_library_for_owner(uid,&owner,snapshot.binding.library).await
            .map_err(LibraryError::Storage)?;
        if live!=Some(snapshot)||!host.quiescent(uid,&owner,snapshot.binding)||cancelled(){return Err(Error::Denied);}
        let now=clock.observe(host,scope,effective.revision).filter(|t|*t<approval_end).ok_or(Error::Expired)?;
        let auth=effective.policy.authorize(&req,Some(approval),now).map_err(|_|Error::Denied)?;
        if !auth.matches(&req,now){return Err(Error::Denied);}
        session.apply_install(review,fingerprint,now,true,
            ||clock.observe(host,scope,effective.revision).filter(|t|*t<approval_end),
            |_|!cancelled()).map_err(|_|Error::ReconciliationRequired)
    }.await;
    library.recheck(instance,host).await.map_err(|_|Error::ReconciliationRequired)?;
    let imported=result?;
    let inventory=library.store.installed_models(library.identity,snapshot.policy.inventory_limit as usize,true,&mut cancelled)
        .map_err(|_|Error::ReconciliationRequired)?;
    let verified=library.store.verify_installed(library.identity,&inventory,&imported.manifest_sha256,true,
        |_|!cancelled()&&clock.observe(host,scope,effective.revision).is_some())
        .map_err(|_|Error::ReconciliationRequired)?;
    if verified.blob!=imported.manifest.blob_sha256||verified.bytes!=bytes{
        return Err(Error::ReconciliationRequired);
    }
    library.recheck(instance,host).await.map_err(|_|Error::ReconciliationRequired)?;
    if clock.observe(host,scope,effective.revision).is_none(){return Err(Error::ReconciliationRequired);}
    Ok(Published{job,manifest:verified.manifest,blob:verified.blob,bytes:verified.bytes,reused_blob:imported.reused_blob})
}


/// Connect the output of the existing catalog_sync::model_query consumer
/// to the exact Spec used by enqueue/range/publish. A cached offline
/// snapshot cannot become a reviewed candidate. Catalog promotion is
/// transient here; saved marketplace cache remains independently reviewed.
/// No automatic provider signature inference or URL supplied by a caller.
pub async fn review_spec<H:Host+catalog_sync::Host>(
    library:&Library,instance:&Instance,host:&mut H,scope:&Scope,effective:&Effective,
    snapshot:&ai_model_store::upstream::Snapshot,proposed:ai_model_store::upstream::Review,
    nonce:Hash,deadline:u64,
)->Result<Spec>{
    if scope.conversation.is_none()||scope.owner.as_str()!=library.owner.as_str()
        ||!effective.restrictions.installation{return Err(Error::Denied);}
    library.recheck(instance,host).await?;
    let owner=library.identity.owner;
    let budget=Budget{reserved_bytes:library.snapshot.policy.max_store_bytes,jobs:64,chunk_bytes:MAX_RANGE};
    let nonce=download_dispatch::library_work_nonce(nonce,library.snapshot.binding.library,
        library.snapshot.revision,effective.revision,budget)?;
    let start=host.current(scope,effective.revision).filter(|n|*n>0).ok_or(Error::Expired)?;
    let remaining=deadline.checked_sub(start).filter(|n|*n>0&&*n<=300_000).ok_or(Error::Expired)?;
    let mut clock=Clock{last:start,deadline,wall:tokio::time::Instant::now()+Duration::from_millis(remaining),blocked:false};
    let fingerprint=snapshot.attestation_fingerprint(owner,&proposed,nonce,start).map_err(Error::Upstream)?;
    let artifact=match snapshot.payload(){
        ai_model_store::upstream::Payload::Hf{artifacts,..}|
        ai_model_store::upstream::Payload::Ollama{artifacts,standalone_candidate:true,..}=>artifacts
            .iter().find(|a|a.name==proposed.artifact).ok_or(Error::Denied)?,
        _=>return Err(Error::Denied),
    };
    let request=Request{scope:scope.clone(),action:Action::Install,fingerprint};
    let description=format!("Attest independent provenance and standalone GGUF: artifact {:?}, publisher {:?}, license {:?}, architecture {:?}, quantization {:?}, bytes {}, SHA-256 {}, provenance {:?}",
        proposed.artifact,proposed.publisher,proposed.license,proposed.architecture,
        proposed.quantization,artifact.bytes,artifact.digest,proposed.provenance);
    let(a,_)=ask(host,&mut clock,scope,effective,&request,&description,deadline).await?;
    let attestation_end=a.expires_ms().min(deadline);
    library.recheck(instance,host).await?;
    let now=clock.observe(host,scope,effective.revision).filter(|t|*t<attestation_end).ok_or(Error::Expired)?;
    if !effective.policy.authorize(&request,Some(a),now).map_err(|_|Error::Denied)?.matches(&request,now){
        return Err(Error::Denied);
    }
    let candidate=snapshot.review(owner,proposed,now,true).map_err(Error::Upstream)?;
    let mut catalog=ai_model_store::marketplace::Catalog::new(owner,snapshot.fingerprint()).map_err(Error::Catalog)?;
    let rev=catalog.merge_upstream(owner,0,std::slice::from_ref(&candidate),now,true).map_err(Error::Catalog)?;
    let review=candidate.preview_download(owner,now,true).map_err(Error::Upstream)?;
    let fingerprint=review.fingerprint();
    // Distinct consent binds the library and both settings revisions as
    // well as the original immutable origin, exact hash and license.
    let bound=download_dispatch::library_work_nonce(fingerprint,library.snapshot.binding.library,
        library.snapshot.revision,effective.revision,budget)?;
    let request=Request{scope:scope.clone(),action:Action::Install,fingerprint:bound};
    let description=format!("Acquire reviewed model SHA-256 {}, {} bytes, license {:?}, immutable origin {:?}; library quota {} bytes",
        review.entry().blob_sha256,review.entry().bytes,review.entry().license,review.origin(),budget.reserved_bytes);
    let expires=deadline.min(review.expires_ms()).min(attestation_end);
    let(a,_)=ask(host,&mut clock,scope,effective,&request,&description,expires).await?;
    let consent_end=a.expires_ms().min(expires);
    library.recheck(instance,host).await?;
    let now=clock.observe(host,scope,effective.revision).filter(|t|*t<consent_end).ok_or(Error::Expired)?;
    if !effective.policy.authorize(&request,Some(a),now).map_err(|_|Error::Denied)?.matches(&request,now){
        return Err(Error::Denied);
    }
    let spec=catalog.upstream_download_spec(owner,rev,review,fingerprint,now,true).map_err(Error::Catalog)?;
    Ok(spec.restrict_upstream_until(consent_end)?)
}
