//! F17/D30: pull-based host coordination for existing download jobs.
//! No resident task, timers, credentials, network approval or second queue.
use crate::{Store,download::{Budget,Error,JobInventory,JobSummary,PartialState,Session,Spec},
    download_retry::State,volume_quota::{Policy,Demand}};
use sha2::{Digest,Sha256};
type Hash=[u8;32];
type Result<T>=std::result::Result<T,Error>;
const REVIEW_MS:u64=60_000;

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Readiness{Ready,WaitingUntil(u64),Paused,ReviewRequired,RecoverPartial,VerifyComplete}
pub fn readiness(j:&JobSummary,now:u64)->Readiness{
    if now==0{return Readiness::ReviewRequired;}
    if matches!(j.state,PartialState::CrashTail|PartialState::MissingEmptyPart){return Readiness::RecoverPartial;}
    if j.state==PartialState::CompleteUnverified{return Readiness::VerifyComplete;}
    if j.paused{return Readiness::Paused;}
    match j.retry_state{
        State::Ready=>Readiness::Ready,
        State::Waiting{not_before_ms,..} if now>=not_before_ms=>Readiness::Ready,
        State::Waiting{not_before_ms,..}=>Readiness::WaitingUntil(not_before_ms),
        _=>Readiness::ReviewRequired,
    }
}
/// Projection is advisory. Explicit job selection, not an automatic priority
/// policy; no dispatch is allowed from stale or incomplete inventory.
pub struct Review{
    owner:Hash, inventory:Hash, job:JobSummary, issued:u64, expires:u64,
    max:usize, fingerprint:Hash, resume:bool,
}
impl Review{
    pub fn fingerprint(&self)->Hash{self.fingerprint}
    pub fn job(&self)->&JobSummary{&self.job}
    pub fn expires_ms(&self)->u64{self.expires}
}
impl Store{
    pub fn preview_dispatch(&self,owner:Hash,job:&str,max:usize,now:u64,nonce:Hash,
        authorized:bool,cancelled:impl FnMut()->bool)->Result<Review>{
        self.preview_work(owner,job,max,now,nonce,false,authorized,cancelled)
    }
    /// Resume only a paused, intact partial; stopped jobs require a
    /// separate restart review. A cancelled attempt consumes retry budget.
    pub fn preview_resume(&self,owner:Hash,job:&str,max:usize,now:u64,nonce:Hash,
        authorized:bool,cancelled:impl FnMut()->bool)->Result<Review>{
        self.preview_work(owner,job,max,now,nonce,true,authorized,cancelled)
    }
    fn preview_work(&self,owner:Hash,job:&str,max:usize,now:u64,nonce:Hash,resume:bool,
        authorized:bool,cancelled:impl FnMut()->bool)->Result<Review>{
        if !authorized||now==0||nonce==[0;32]{return Err(Error::Denied);}
        let inventory=self.pending_downloads(owner,max,true,cancelled)?;
        let selected=inventory.jobs.iter().find(|j|j.id==job).ok_or(Error::Invalid)?;
        if !eligible(selected,now,resume){return Err(Error::Denied);}
        let expires=now.checked_add(REVIEW_MS).ok_or(Error::Capacity)?;
        let mut h=Sha256::new();h.update(b"f17-download-dispatch-v1");h.update(owner);
        h.update(inventory.fingerprint);h.update(selected.id.as_bytes());h.update(selected.generation.to_le_bytes());
        h.update((max as u64).to_le_bytes());h.update(now.to_le_bytes());h.update(expires.to_le_bytes());h.update(nonce);h.update([u8::from(resume)]);
        Ok(Review{owner,inventory:inventory.fingerprint,job:selected.clone(),issued:now,expires,max,fingerprint:h.finalize().into(),resume})
    }
}
fn eligible(j:&JobSummary,now:u64,resume:bool)->bool{
    if !resume{return readiness(j,now)==Readiness::Ready;}
    readiness(j,now)==Readiness::Paused&&matches!(j.retry_state,
        State::Ready|State::Waiting{..}|State::Cancelled{..})
}
/// Bind host review to the registered library, both policy revisions,
/// and exact effective transfer budget. Caller supplies an opaque nonce.
pub fn library_work_nonce(nonce:Hash,library:Hash,revision:u64,settings:u64,budget:Budget)->Result<Hash>{
    if nonce==[0;32]||library==[0;32]||revision==0||settings==0{return Err(Error::Denied);}
    let mut h=Sha256::new();h.update(b"f17-registered-library-work-v1");h.update(nonce);
    h.update(library);h.update(revision.to_le_bytes());h.update(settings.to_le_bytes());
    h.update(budget.reserved_bytes.to_le_bytes());h.update((budget.jobs as u64).to_le_bytes());
    h.update(budget.chunk_bytes.to_le_bytes());Ok(h.finalize().into())
}
impl Review{
    /// Consume the review, reopen only the existing exact job with a live
    /// upstream Spec and quota, then fence previous range approvals.
    /// Returned Session retains the exclusive Store borrow; DNS/GET and
    /// installation still require their own live authorization.
    pub fn claim<'a>(self,store:&'a mut Store,spec:Spec,budget:Budget,quota:Policy,
        confirmed:Hash,now:u64,authorized:bool,mut cancelled:impl FnMut()->bool)->Result<Session<'a>>{
        if !authorized||confirmed!=self.fingerprint||now<self.issued||now>=self.expires
            ||spec.owner()!=self.owner||spec.id()!=self.job.id||spec.bytes()!=self.job.progress.total{
            return Err(Error::Denied);
        }
        let inventory:JobInventory=store.pending_downloads(self.owner,self.max,true,&mut cancelled)?;
        if inventory.fingerprint!=self.inventory||!inventory.jobs.contains(&self.job)
            ||!eligible(&self.job,now,self.resume){return Err(Error::Stale);}
        if cancelled(){return Err(Error::Cancelled);}
        let mut session=Session::open_upstream(store,spec,budget,quota,now,true,|_|!cancelled())?;
        if session.progress()!=self.job.progress||session.checkpoint_generation()!=self.job.generation
            ||session.is_paused()!=self.resume||cancelled(){return Err(Error::Stale);}
        if self.resume{
            let progress=session.progress();let generation=session.checkpoint_generation();
            if matches!(session.retry_state(),State::Cancelled{..}){
                session.resume_cancelled(progress,generation,now,true)?;
            }else{
                session.set_paused(progress,generation,false,true)?;
            }
        }else{session.fence_dispatch()?;}
        Ok(session)
    }
}

/// Reviewed opening of an absent or fully downloaded job. This is separate
/// from claim/resume: an existing incomplete job must never be recreated,
/// and opening for publication may not repair a partial implicitly.
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum OpenMode{Create,Complete}
pub struct OpenReview{
    spec:Spec,budget:Budget,quota:Policy,inventory:Hash,prior:Option<JobSummary>,
    mode:OpenMode,issued:u64,expires:u64,fingerprint:Hash,
}
fn open_eligible(mode:OpenMode,prior:Option<&JobSummary>)->bool{
    match(mode,prior){
        (OpenMode::Create,None)=>true,
        (OpenMode::Complete,Some(j))=>j.state==PartialState::CompleteUnverified
            &&j.progress.received==j.progress.total&&j.on_disk_bytes==j.progress.total
            &&!j.paused&&j.retry_state==State::Complete,
        _=>false,
    }
}
impl Store{
    pub fn preview_open(&self,spec:Spec,budget:Budget,quota:Policy,mode:OpenMode,now:u64,
        nonce:Hash,authorized:bool,mut cancelled:impl FnMut()->bool)->Result<OpenReview>{
        let(i,e)=spec.upstream_window().ok_or(Error::Denied)?;
        if !authorized||now==0||now<i||now>=e||nonce==[0;32]||spec.owner()==[0;32]
            ||spec.bytes()==0||spec.bytes()>budget.reserved_bytes||budget.chunk_bytes==0
            ||budget.chunk_bytes>crate::download::MAX_RANGE{return Err(Error::Denied);}
        let inventory=self.pending_downloads(spec.owner(),budget.jobs,true,&mut cancelled)?;
        let prior=inventory.jobs.iter().find(|j|j.id==spec.id()).cloned();
        if !open_eligible(mode,prior.as_ref()){return Err(Error::Stale);}
        let additional=if mode==OpenMode::Create{spec.bytes()}else{0};
        if mode==OpenMode::Create&&inventory.jobs.len()>=budget.jobs{return Err(Error::Capacity);}
        if inventory.reserved_bytes.checked_add(additional).is_none_or(|n|n>budget.reserved_bytes){
            return Err(Error::Capacity);
        }
        let demand=Demand{additional_reservation:additional,staging_copy:spec.bytes()};
        if !self.assess_volume(quota,demand,&mut cancelled)?.admitted(){return Err(Error::Capacity);}
        if cancelled(){return Err(Error::Cancelled);}
        let expires=e.min(now.checked_add(REVIEW_MS).ok_or(Error::Capacity)?);
        let mut h=Sha256::new();h.update(b"f17-download-open-v1");h.update(spec.owner());
        h.update(spec.id().as_bytes());h.update(spec.entry_digest());h.update(spec.bytes().to_le_bytes());
        h.update(i.to_le_bytes());h.update(e.to_le_bytes());h.update(inventory.fingerprint);
        h.update([if mode==OpenMode::Create{0}else{1}]);h.update(budget.reserved_bytes.to_le_bytes());
        h.update((budget.jobs as u64).to_le_bytes());h.update(budget.chunk_bytes.to_le_bytes());
        h.update(quota.max_store_bytes.to_le_bytes());h.update(quota.min_free_bytes.to_le_bytes());
        h.update((quota.inventory_limit as u64).to_le_bytes());h.update(now.to_le_bytes());h.update(expires.to_le_bytes());h.update(nonce);
        Ok(OpenReview{spec,budget,quota,inventory:inventory.fingerprint,prior,mode,issued:now,expires,fingerprint:h.finalize().into()})
    }
}
impl OpenReview{
    pub fn job(&self)->&str{self.spec.id()}
    pub fn bytes(&self)->u64{self.spec.bytes()}
    pub fn fingerprint(&self)->Hash{self.fingerprint}
    pub fn expires_ms(&self)->u64{self.expires}
    pub fn open<'a>(self,store:&'a mut Store,confirmed:Hash,now:u64,authorized:bool,
        mut cancelled:impl FnMut()->bool)->Result<Session<'a>>{
        if !authorized||confirmed!=self.fingerprint||now<self.issued||now>=self.expires{
            return Err(Error::Denied);
        }
        let inventory=store.pending_downloads(self.spec.owner(),self.budget.jobs,true,&mut cancelled)?;
        let prior=inventory.jobs.iter().find(|j|j.id==self.spec.id());
        if inventory.fingerprint!=self.inventory||prior!=self.prior.as_ref()||!open_eligible(self.mode,prior){
            return Err(Error::Stale);
        }
        if cancelled(){return Err(Error::Cancelled);}
        let session=Session::open_upstream(store,self.spec,self.budget,self.quota,now,true,|_|!cancelled())?;
        if cancelled(){return Err(Error::Cancelled);}
        match self.prior{
            None if session.progress().received==0&&session.checkpoint_generation()==0
                &&!session.is_paused()&&session.retry_state()==State::Ready=>{},
            Some(j) if session.progress()==j.progress&&session.checkpoint_generation()==j.generation
                &&!session.is_paused()&&session.retry_state()==State::Complete=>{},
            _=>return Err(Error::Stale),
        }
        Ok(session)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use crate::download::Progress;
    fn job()->JobSummary{
        JobSummary{id:"a".repeat(64),generation:0,progress:Progress{received:32,total:100,checkpoint:[1;32]},
            on_disk_bytes:32,state:PartialState::Incomplete,paused:false,retry_state:State::Ready}
    }
    #[test]
    fn readiness_never_dispatches_paused_stopped_crash_or_complete(){
        let mut j=job();assert_eq!(readiness(&j,1),Readiness::Ready);
        j.paused=true;assert_eq!(readiness(&j,1),Readiness::Paused);
        assert!(eligible(&j,1,true));assert!(!eligible(&j,1,false));
        j.retry_state=State::Stopped;assert!(!eligible(&j,1,true));
        j.retry_state=State::Cancelled{attempt:1};assert!(eligible(&j,1,true));
        j.paused=false;assert!(!eligible(&j,1,true));
        j.retry_state=State::Stopped;assert_eq!(readiness(&j,1),Readiness::ReviewRequired);
        j.retry_state=State::Cancelled{attempt:1};assert_eq!(readiness(&j,1),Readiness::ReviewRequired);
        j.state=PartialState::CrashTail;assert_eq!(readiness(&j,1),Readiness::RecoverPartial);
        j.state=PartialState::CompleteUnverified;assert_eq!(readiness(&j,1),Readiness::VerifyComplete);
    }
    #[test]
    fn opening_never_replaces_existing_or_repairs_partial(){
        let mut j=job();
        assert!(open_eligible(OpenMode::Create,None));
        assert!(!open_eligible(OpenMode::Create,Some(&j)));
        assert!(!open_eligible(OpenMode::Complete,None));
        assert!(!open_eligible(OpenMode::Complete,Some(&j)));
        j.progress.received=j.progress.total;j.on_disk_bytes=j.progress.total;
        j.state=PartialState::CompleteUnverified;j.retry_state=State::Complete;
        assert!(open_eligible(OpenMode::Complete,Some(&j)));
        j.state=PartialState::CrashTail;
        assert!(!open_eligible(OpenMode::Complete,Some(&j)));
    }
    #[test]
    fn deadline_is_advisory_and_unknown_clock_blocks(){
        let mut j=job();j.retry_state=State::Waiting{retry:1,not_before_ms:100};
        assert_eq!(readiness(&j,0),Readiness::ReviewRequired);
        assert_eq!(readiness(&j,99),Readiness::WaitingUntil(100));
        assert_eq!(readiness(&j,100),Readiness::Ready);
    }
}
