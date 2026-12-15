//! Offline pause of an existing job under the cooperating Store lock.
//! No upstream URL or Spec required; never resumes, dispatches or deletes.
//! Recovery and active cancellation remain separate operations.
use super::{Store,Error,Result,Hash,JobSummary,PartialState,Checkpoint,Progress,read_checkpoint,save,field};
use crate::download_retry::{Gate,State};
use sha2::{Digest,Sha256};

pub struct PauseReview {
    owner:Hash,max:usize,inventory:Hash,job:JobSummary,issued:u64,expires:u64,fingerprint:Hash,
}
impl PauseReview{
    pub fn job(&self)->&JobSummary{&self.job}
    pub fn fingerprint(&self)->Hash{self.fingerprint}
    pub fn expires_ms(&self)->u64{self.expires}
}
fn eligible(j:&JobSummary)->bool{
    !j.paused&&matches!(j.state,PartialState::Empty|PartialState::Incomplete)
        &&matches!(j.retry_state,State::Ready|State::Waiting{..}|State::Stopped)
}
impl Store{
    /// A pause is a restrictive local metadata operation. It does not need
    /// valid upstream credentials or a new download review. Active sessions
    /// must first release their exclusive Store lock; never force takeover.
    pub fn preview_offline_pause(&self,owner:Hash,id:&str,max:usize,now:u64,nonce:Hash,
        authorized:bool,cancelled:impl FnMut()->bool)->Result<PauseReview>{
        if !authorized||now==0||nonce==[0;32]{return Err(Error::Denied);}
        let inventory=self.pending_downloads(owner,max,true,cancelled)?;
        let job=inventory.jobs.iter().find(|j|j.id==id).ok_or(Error::Invalid)?;
        if !eligible(job){return Err(Error::Denied);}
        let expires=now.checked_add(60_000).ok_or(Error::Capacity)?;
        let mut h=Sha256::new();h.update(b"f17-download-offline-pause-v1");h.update(owner);
        h.update(inventory.fingerprint);field(&mut h,id.as_bytes());h.update((max as u64).to_le_bytes());
        h.update(now.to_le_bytes());h.update(expires.to_le_bytes());h.update(nonce);
        Ok(PauseReview{owner,max,inventory:inventory.fingerprint,job:job.clone(),issued:now,expires,fingerprint:h.finalize().into()})
    }
}
impl PauseReview{
    pub fn apply(self,store:&mut Store,confirmed:Hash,now:u64,authorized:bool,
        mut cancelled:impl FnMut()->bool)->Result<Progress>{
        if !authorized||confirmed!=self.fingerprint||now<self.issued||now>=self.expires{return Err(Error::Denied);}
        let inventory=store.pending_downloads(self.owner,self.max,true,&mut cancelled)?;
        if inventory.fingerprint!=self.inventory||!inventory.jobs.contains(&self.job)||!eligible(&self.job){return Err(Error::Stale);}
        let dir=store.root.join("downloads").join(&self.job.id);
        let c=read_checkpoint(&dir)?;
        let p=Progress{received:c.received,total:c.total,checkpoint:c.prefix};
        if c.owner!=self.owner||c.generation!=self.job.generation||c.paused||p!=self.job.progress{
            return Err(Error::Stale);
        }
        let retry=Gate::restore(p,c.retry.as_ref()).map_err(|_|Error::Integrity)?;
        if retry.state()!=self.job.retry_state{return Err(Error::Stale);}
        let actual=crate::existing(&dir.join("part"))?.len();
        if actual!=p.received||actual!=self.job.on_disk_bytes{return Err(Error::Integrity);}
        if cancelled(){return Err(Error::Cancelled);}
        if read_checkpoint(&dir)?!=c{return Err(Error::Stale);}
        let generation=c.generation.checked_add(1).ok_or(Error::Capacity)?;
        // Interrupted attempts remain stopped. No retry budget reset or
        // change to the prefix, ETag, part, reservation or origin.
        save(&dir,&Checkpoint{paused:true,generation,retry:retry.snapshot(),..c},false)?;
        Ok(p)
    }
}


/// Domain-separated review nonce for a registered library. A review from
/// another library or policy revision cannot be replayed as a new preview.
/// The original operator nonce still must be fresh and nonzero.
pub fn library_pause_nonce(nonce:Hash,library:Hash,revision:u64)->Result<Hash>{
    if nonce==[0;32]||library==[0;32]||revision==0{return Err(Error::Denied);}
    let mut h=Sha256::new();
    h.update(b"f17-registered-library-pause-v1");
    h.update(nonce);
    h.update(library);
    h.update(revision.to_le_bytes());
    Ok(h.finalize().into())
}

/// Separate domain from pause. Recovery can discard an uncommitted tail,
/// so a restrictive pause review must not authorize it.
pub fn library_recovery_nonce(nonce:Hash,library:Hash,revision:u64)->Result<Hash>{
    if nonce==[0;32]||library==[0;32]||revision==0{return Err(Error::Denied);}
    let mut h=Sha256::new();
    h.update(b"f17-registered-library-recovery-v1");
    h.update(nonce);
    h.update(library);
    h.update(revision.to_le_bytes());
    Ok(h.finalize().into())
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn library_pause_nonce_binds_revision_and_library()->Result<()>{
        let first=library_pause_nonce([1;32],[2;32],1)?;
        assert_ne!(first,library_pause_nonce([1;32],[2;32],2)?);
        assert_ne!(first,library_pause_nonce([1;32],[3;32],1)?);
        assert!(library_pause_nonce([0;32],[2;32],1).is_err());
        let recovery=library_recovery_nonce([1;32],[2;32],1)?;
        assert_ne!(first,recovery);
        assert_ne!(recovery,library_recovery_nonce([1;32],[2;32],2)?);
        assert_ne!(recovery,library_recovery_nonce([1;32],[3;32],1)?);
        assert!(library_recovery_nonce([0;32],[2;32],1).is_err());
        Ok(())
    }
}
