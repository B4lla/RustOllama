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
    Transport(transport::Error),ReconciliationRequired,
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
fn ask(host:&mut impl catalog_sync::Host,clock:&mut Clock,scope:&Scope,effective:&Effective,
    req:&Request,description:&str,deadline:u64)->Result<(Approval,u64)>{
    if &req.scope!=scope||effective.policy.decide(req)!=Decision::Ask{return Err(Error::Denied);}
    clock.observe(host,scope,effective.revision).ok_or(Error::Expired)?;
    let approval=host.approve(req,description,deadline).map_err(|_|Error::Denied)?;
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
    let(approval,_)=ask(host,&mut clock,scope,effective,&req,&description,review_deadline)?;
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
                    &format!("Resolve reviewed download host {domain}"),deadline)?;
                let auth=effective.policy.authorize(dns.request(),Some(a),t).map_err(|_|Error::Denied)?;
                let answers=transport::resolve(dns,auth,t,until(cancel(),clock.wall)).await?;
                let peer=answers.iter().find_map(|ip|match ip{IpAddr::V4(v)=>Some(*v),_=>None})
                    .ok_or(Error::Denied)?;
                let t=clock.observe(host,scope,effective.revision).ok_or(Error::Expired)?;
                let req=transport::request(&remote,scope,&session,&hop,owner,t,&answers,peer)?;
                let(a,_)=ask(host,&mut clock,scope,effective,&req,
                    &format!("GET reviewed range via {domain} ({peer}:443), hop {}",hop.count()),deadline)?;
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
