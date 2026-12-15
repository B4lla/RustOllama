//! Trusted in-process model-library adapter. The caller must implement an
//! authenticated host resolver and hold the appropriate host fence. Read-only
//! observations require stable identity; mutations require exclusion of
//! policy changes, relocation, runtime consumers and volume reservations.
//! No caller-supplied path, guessed device ID, automatic initialization,
//! network action, runtime activation or deletion.
use ai_model_store::{Store,Error as CasError,installed::{Inventory,VerifiedObservation},
    versioned_tags::Identity,volume_quota::{Policy as Quota,Demand,Assessment}};
use ai_persistence::{Instance,PreferenceScope,library_settings as db,default_model};
use std::path::PathBuf;
use ai_persistence::portable_settings::{self,execution::{self,RuntimeProfile,RunBudget,Ceilings}};
use ai_model_store::{download::{self,JobInventory,JobSummary,Progress},download_dispatch::{self,Readiness}};
type Hash=[u8;32];
#[derive(Debug)]
pub enum Error{Denied,Missing,Disabled,Stale,Storage(db::Error),Selection(default_model::Error),Cas(CasError),Catalog(ai_model_store::marketplace::Error),Download(download::Error),Clock,ReconciliationRequired,Execution(execution::ResolveError),ModelContextUnavailable,ModelContextExceeded}
impl From<db::Error> for Error{fn from(e:db::Error)->Self{Self::Storage(e)}}
impl From<default_model::Error> for Error{fn from(e:default_model::Error)->Self{Self::Selection(e)}}
impl From<CasError> for Error{fn from(e:CasError)->Self{Self::Cas(e)}}
impl From<download::Error> for Error{fn from(e:download::Error)->Self{Self::Download(e)}}
type Result<T>=std::result::Result<T,Error>;
/// Host-only resolver contract. Implementations must verify the live
/// canonical private directory, owner, stable volume/locator identity
/// and authoritative runtime/volume exclusion. These values must not
/// originate from IPC payloads or model output.
pub struct Location{pub identity:Identity,pub binding:db::Binding,pub root:PathBuf}
pub trait Host{
    fn resolve(&mut self,uid:u32,owner:&str,binding:db::Binding)->Result<Location>;
    fn quiescent(&mut self,uid:u32,owner:&str,binding:db::Binding)->bool;
}
fn validate_location(l:&Location,b:db::Binding)->Result<()>{
    if l.binding!=b||l.identity.owner==[0;32]||l.identity.library!=b.library||!l.root.is_absolute(){return Err(Error::Denied);}
    Ok(())
}
fn quota(p:db::Policy)->Quota{
    Quota{max_store_bytes:p.max_store_bytes,min_free_bytes:p.min_free_bytes,inventory_limit:p.inventory_limit as usize}
}
/// Holds the cooperating CAS lock until dropped. Host fence is external;
/// this type is NOT a runtime lease or authority to access arbitrary paths.
pub struct Library{
    uid:u32,owner:String,snapshot:db::Snapshot,identity:Identity,store:Store,
}
/// Bounded local clock. No caller-supplied timestamp can extend a review.
fn download_now()->Result<u64>{
    let ms=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
        .map_err(|_|Error::Clock)?.as_millis();
    u64::try_from(ms).ok().filter(|n|*n>0).ok_or(Error::Clock)
}
#[derive(Debug)]
pub struct DownloadView{
    pub revision:u64,
    pub observed_ms:u64,
    pub inventory:JobInventory,
}
impl DownloadView{
    pub fn readiness(&self,job:&JobSummary)->Readiness{
        download_dispatch::readiness(job,self.observed_ms)
    }
}
/// Exact restrictive offline review. The underlying Store review already
/// binds owner, full inventory, job, issue time and nonce.
pub struct PauseView{
    pub revision:u64,
    pub issued_ms:u64,
    review:download::offline::PauseReview,
}
impl PauseView{
    pub fn job(&self)->&JobSummary{self.review.job()}
    pub fn fingerprint(&self)->Hash{self.review.fingerprint()}
    pub fn expires_ms(&self)->u64{self.review.expires_ms()}
}
/// A recovery preview is inert and identifies exactly the uncommitted tail.
/// It is not approval to restart, discard the job, or fetch network data.
pub struct RecoveryView{
    pub revision:u64,
    pub issued_ms:u64,
    review:download::RecoveryReview,
}
impl RecoveryView{
    pub fn job(&self)->&JobSummary{self.review.job()}
    pub fn fingerprint(&self)->Hash{self.review.fingerprint()}
    pub fn expires_ms(&self)->u64{self.review.expires_ms()}
    pub fn discarded_tail_bytes(&self)->u64{self.review.discarded_tail_bytes()}
}
/// Convert a reviewed wall-clock interval into an additional monotonic
/// deadline. The callback also rejects a backwards wall clock.
fn review_deadline(issued:u64,expires:u64)->Result<(u64,std::time::Instant)>{
    let now=download_now()?;
    if now<issued||now>=expires{return Err(Error::Clock);}
    let deadline=std::time::Instant::now().checked_add(std::time::Duration::from_millis(expires-now))
        .ok_or(Error::Clock)?;
    Ok((now,deadline))
}
fn review_alive(last:&mut u64,expires:u64,deadline:std::time::Instant)->bool{
    if std::time::Instant::now()>=deadline{return false;}
    match download_now(){
        Ok(now) if now>=*last&&now<expires=>{*last=now;true},
        _=>false,
    }
}
impl Library{
    /// Recover only inactive partials in the same registered private library.
    /// The caller holds the instance/policy fence and exclusive Store lock.
    pub async fn preview_download_recovery(&self,instance:&Instance,host:&mut impl Host,
        job:&str,max:usize,nonce:Hash,mut cancelled:impl FnMut()->bool)->Result<RecoveryView>{
        self.recheck(instance,host).await?;
        self.store.installed_models(self.identity,quota(self.snapshot.policy).inventory_limit,true,&mut cancelled)?;
        let issued_ms=download_now()?;
        let nonce=download::offline::library_recovery_nonce(nonce,self.snapshot.binding.library,self.snapshot.revision)?;
        let review=self.store.preview_partial_recovery(self.identity.owner,job,max,issued_ms,nonce,true,&mut cancelled)?;
        self.recheck(instance,host).await?;
        review_deadline(issued_ms,review.expires_ms())?;
        if cancelled(){return Err(Error::Download(download::Error::Cancelled));}
        Ok(RecoveryView{revision:self.snapshot.revision,issued_ms,review})
    }

    /// The underlying recovery rehashes the committed prefix before writing
    /// a new generation fence and truncating only the uncommitted tail (or
    /// recreating a missing empty partial). It preserves the retry budget.
    pub async fn apply_download_recovery(&mut self,instance:&Instance,host:&mut impl Host,
        job:&str,max:usize,nonce:Hash,issued_ms:u64,expected_revision:u64,confirmed:Hash,
        mut cancelled:impl FnMut()->bool)->Result<Progress>{
        if self.snapshot.revision!=expected_revision{return Err(Error::Stale);}
        self.recheck(instance,host).await?;
        self.store.installed_models(self.identity,quota(self.snapshot.policy).inventory_limit,true,&mut cancelled)?;
        let nonce=download::offline::library_recovery_nonce(nonce,self.snapshot.binding.library,self.snapshot.revision)?;
        let review=self.store.preview_partial_recovery(self.identity.owner,job,max,issued_ms,nonce,true,&mut cancelled)?;
        if review.fingerprint()!=confirmed{return Err(Error::Denied);}
        let before=review.job().clone();
        let generation=before.generation.checked_add(1).ok_or(Error::Stale)?;
        self.recheck(instance,host).await?;
        let expires=review.expires_ms();
        let (now,deadline)=review_deadline(issued_ms,expires)?;
        let mut last=now;
        let result=review.apply(&mut self.store,confirmed,now,true,
            ||cancelled()||!review_alive(&mut last,expires,deadline));
        let progress=match result{
            Ok(p)=>p,
            Err(download::Error::Io(_)|download::Error::Store(_))=>return Err(Error::ReconciliationRequired),
            Err(e)=>return Err(e.into()),
        };
        self.recheck(instance,host).await.map_err(|_|Error::ReconciliationRequired)?;
        let observed=self.store.pending_downloads(self.identity.owner,max,true,||false)
            .map_err(|_|Error::ReconciliationRequired)?;
        if !observed.jobs.iter().any(|j|j.id==job&&j.generation==generation&&j.progress==progress
            &&j.progress==before.progress&&j.on_disk_bytes==progress.received&&j.paused==before.paused
            &&j.retry_state==before.retry_state
            &&!matches!(j.state,download::PartialState::CrashTail|download::PartialState::MissingEmptyPart)){
            return Err(Error::ReconciliationRequired);
        }
        Ok(progress)
    }
    /// Real pending jobs in the registered, already opened library. No
    /// filesystem paths, remote URLs, ETags, account secrets or claims of
    /// live worker activity. The exclusive Store lock prevents a concurrent
    /// cooperating writer; Busy must never be treated as an empty inventory.
    pub async fn downloads(&self,instance:&Instance,host:&mut impl Host,max:usize,
        mut cancelled:impl FnMut()->bool)->Result<DownloadView>{
        self.recheck(instance,host).await?;
        self.store.installed_models(self.identity,quota(self.snapshot.policy).inventory_limit,true,&mut cancelled)?;
        let inventory=self.store.pending_downloads(self.identity.owner,max,true,&mut cancelled)?;
        self.recheck(instance,host).await?;
        if cancelled(){return Err(Error::Download(download::Error::Cancelled));}
        Ok(DownloadView{revision:self.snapshot.revision,observed_ms:download_now()?,inventory})
    }

    /// Preview an offline pause. No network, checkpoint write or runtime
    /// action. This can only address a job belonging to the registered CAS.
    pub async fn preview_download_pause(&self,instance:&Instance,host:&mut impl Host,
        job:&str,max:usize,nonce:Hash,mut cancelled:impl FnMut()->bool)->Result<PauseView>{
        self.recheck(instance,host).await?;
        self.store.installed_models(self.identity,quota(self.snapshot.policy).inventory_limit,true,&mut cancelled)?;
        let issued_ms=download_now()?;
        let nonce=download::offline::library_pause_nonce(nonce,self.snapshot.binding.library,self.snapshot.revision)?;
        let review=self.store.preview_offline_pause(self.identity.owner,job,max,issued_ms,nonce,true,&mut cancelled)?;
        self.recheck(instance,host).await?;
        let now=download_now()?;
        if now<issued_ms||now>=review.expires_ms(){return Err(Error::Clock);}
        if cancelled(){return Err(Error::Download(download::Error::Cancelled));}
        Ok(PauseView{revision:self.snapshot.revision,issued_ms,review})
    }

    /// Reconstruct and apply an exact reviewed pause under the cooperating
    /// writer lock. Unlike recovery/relocation, pause only marks an inactive
    /// checkpoint and cannot change partial bytes, runtime leases, aliases,
    /// reservations or permissions. No quiescence claim is made. The host
    /// still must hold its authenticated library/policy fence.
    pub async fn apply_download_pause(&mut self,instance:&Instance,host:&mut impl Host,
        job:&str,max:usize,nonce:Hash,issued_ms:u64,expected_revision:u64,confirmed:Hash,
        mut cancelled:impl FnMut()->bool)->Result<Progress>{
        if self.snapshot.revision!=expected_revision{return Err(Error::Stale);}
        self.recheck(instance,host).await?;
        self.store.installed_models(self.identity,quota(self.snapshot.policy).inventory_limit,true,&mut cancelled)?;
        let nonce=download::offline::library_pause_nonce(nonce,self.snapshot.binding.library,self.snapshot.revision)?;
        let review=self.store.preview_offline_pause(self.identity.owner,job,max,issued_ms,nonce,true,&mut cancelled)?;
        if review.fingerprint()!=confirmed{return Err(Error::Denied);}
        let before=review.job().clone();
        let generation=before.generation.checked_add(1).ok_or(Error::Stale)?;
        self.recheck(instance,host).await?;
        let expires=review.expires_ms();
        let (now,deadline)=review_deadline(issued_ms,expires)?;
        let mut last=now;
        let result=review.apply(&mut self.store,confirmed,now,true,
            ||cancelled()||!review_alive(&mut last,expires,deadline));
        // Once the checkpoint write is attempted, no implicit retry or
        // rollback if the authority or durable outcome becomes uncertain.
        let progress=match result{
            Ok(p)=>p,
            Err(download::Error::Io(_)|download::Error::Store(_))=>return Err(Error::ReconciliationRequired),
            Err(e)=>return Err(e.into()),
        };
        self.recheck(instance,host).await.map_err(|_|Error::ReconciliationRequired)?;
        let observed=self.store.pending_downloads(self.identity.owner,max,true,||false)
            .map_err(|_|Error::ReconciliationRequired)?;
        if !observed.jobs.iter().any(|j|j.id==job&&j.paused&&j.generation==generation
            &&j.progress==progress&&j.progress==before.progress&&j.on_disk_bytes==before.on_disk_bytes
            &&j.retry_state==before.retry_state){
            return Err(Error::ReconciliationRequired);
        }
        Ok(progress)
    }
    pub fn snapshot(&self)->db::Snapshot{self.snapshot}
    async fn recheck(&self,instance:&Instance,host:&mut impl Host)->Result<()>{
        let live=instance.model_library_for_owner(self.uid,&self.owner,self.snapshot.binding.library).await?
            .ok_or(Error::Missing)?;
        if live!=self.snapshot||!live.policy.enabled{return Err(Error::Stale);}
        let location=host.resolve(self.uid,&self.owner,live.binding)?;
        validate_location(&location,live.binding)?;
        if location.identity!=self.identity||!self.store.matches_root(&location.root)?{return Err(Error::Stale);}
        Ok(())
    }
    /// Observation only. Repeat authorization and acquire authoritative
    /// reservations before any future download or load.
    pub async fn assess(&self,instance:&Instance,host:&mut impl Host,demand:Demand,mut cancelled:impl FnMut()->bool)->Result<Assessment>{
        self.recheck(instance,host).await?;
        let result=self.store.assess_volume(quota(self.snapshot.policy),demand,&mut cancelled)?;
        self.recheck(instance,host).await?;
        Ok(result)
    }
    pub async fn inventory(&self,instance:&Instance,host:&mut impl Host,mut cancelled:impl FnMut()->bool)->Result<Inventory>{
        self.recheck(instance,host).await?;
        let inventory=self.store.installed_models(self.identity,quota(self.snapshot.policy).inventory_limit,true,&mut cancelled)?;
        self.recheck(instance,host).await?;Ok(inventory)
    }
    /// Refresh the local observation of an inert model catalog under the
    /// same library lock and owner identity. Never interpret a catalog
    /// match as a verified blob or a runtime lease.
    pub async fn refresh_catalog(&self,instance:&Instance,host:&mut impl Host,
        catalog:&mut ai_model_store::marketplace::Catalog,now:u64,mut cancelled:impl FnMut()->bool)->Result<u64>{
        self.recheck(instance,host).await?;
        self.store.installed_models(self.identity,quota(self.snapshot.policy).inventory_limit,true,&mut cancelled)?;
        let rev=catalog.refresh_local(self.identity.owner,catalog.revision(),&self.store,now,&mut cancelled).map_err(Error::Catalog)?;
        self.recheck(instance,host).await?;Ok(rev)
    }
    /// Verify a particular immutable model in this registered library,
    /// independently of current default settings. The lock remains held.
    async fn verify_selection(&self,instance:&Instance,host:&mut impl Host,selection:default_model::Selection,
        mut progress:impl FnMut(u64)->bool)->Result<VerifiedObservation>{
        self.recheck(instance,host).await?;
        if selection.library!=self.snapshot.binding.library||selection.manifest==[0;32]{return Err(Error::Denied);}
        let manifest:String=selection.manifest.iter().map(|b|format!("{b:02x}")).collect::<Vec<_>>().join("");
        let inventory=self.store.installed_models(self.identity,quota(self.snapshot.policy).inventory_limit,true,||!progress(0))?;
        let verified=self.store.verify_installed(self.identity,&inventory,&manifest,true,&mut progress)?;
        self.recheck(instance,host).await?;
        Ok(verified)
    }
    /// Preview saving a real installed default, using the existing preference
    /// CAS transaction rather than introducing a second preference store.
    pub async fn preview_verified_default(&self,instance:&Instance,host:&mut impl Host,scope:&PreferenceScope,
        expected:u64,manifest:Hash,mut progress:impl FnMut(u64)->bool)->Result<VerifiedDefault>{
        let selection=default_model::Selection{library:self.snapshot.binding.library,manifest};
        let review=instance.preview_default_model(self.uid,scope,expected,Some(selection)).await?;
        let projected=review.projected().ok_or(Error::Stale)?;
        if projected.selection!=selection||!projected.library_enabled
            ||projected.library_revision!=Some(self.snapshot.revision){return Err(Error::Stale);}
        let observed=self.verify_selection(instance,host,selection,&mut progress).await?;
        let current=instance.preview_default_model(self.uid,scope,expected,Some(selection)).await?;
        if current.fingerprint()!=review.fingerprint(){return Err(Error::Stale);}
        self.recheck(instance,host).await?;
        Ok(VerifiedDefault{review:current,observed,uid:self.uid,owner:self.owner.clone(),
            library:self.snapshot,scope:scope.clone()})
    }
    /// Apply only an exact reviewed default for an installed model. This
    /// writes the preference, not a model alias, runtime lease or activation.
    pub async fn apply_verified_default(&self,instance:&mut Instance,host:&mut impl Host,pending:VerifiedDefault,
        confirmed:Hash,authorized:bool,mut progress:impl FnMut(u64)->bool)->Result<default_model::Snapshot>{
        if !authorized||pending.uid!=self.uid||pending.owner!=self.owner||pending.library!=self.snapshot
            ||pending.fingerprint()!=confirmed{return Err(Error::Denied);}
        let selection=pending.review.requested().ok_or(Error::Denied)?;
        let observed=self.verify_selection(instance,host,selection,&mut progress).await?;
        if observed!=pending.observed{return Err(Error::Stale);}
        self.recheck(instance,host).await?;
        if !progress(observed.bytes){return Err(Error::Denied);}
        let preference_confirmation=pending.review.fingerprint();
        let result=instance.apply_default_model(self.uid,pending.review,preference_confirmation,true).await?;
        let current=instance.default_model(self.uid,&pending.scope).await.map_err(|_|Error::ReconciliationRequired)?;
        if current!=result||result.direct!=Some(selection){return Err(Error::ReconciliationRequired);}
        self.recheck(instance,host).await.map_err(|_|Error::ReconciliationRequired)?;
        Ok(result)
    }
    /// Resolve exact preferred manifest. No tag fallback, auto-load or
    /// admission claim. Rehash under the same CAS lock and recheck both
    /// preference and binding after the observation.
    pub async fn verify_preferred(&self,instance:&Instance,host:&mut impl Host,scope:&PreferenceScope,
        mut progress:impl FnMut(u64)->bool)->Result<VerifiedObservation>{
        self.recheck(instance,host).await?;
        let selected=instance.default_model(self.uid,scope).await?.effective.ok_or(Error::Missing)?;
        if !selected.library_enabled||selected.selection.library!=self.snapshot.binding.library
            ||selected.library_revision!=Some(self.snapshot.revision){return Err(Error::Stale);}
        let observed=self.verify_selection(instance,host,selected.selection,&mut progress).await?;
        if instance.default_model(self.uid,scope).await?.effective.as_ref()!=Some(&selected){return Err(Error::Stale);}
        self.recheck(instance,host).await?;Ok(observed)
    }
    /// Resolve installed preferred model and inherited execution settings
    /// together. Bound the request by the model's declared context and
    /// caller-supplied host ceilings. No resource reservation or dispatch.
    pub async fn prepare_preferred_execution(&self,instance:&Instance,host:&mut impl Host,scope:&PreferenceScope,
        base:RuntimeProfile,margin:u32,budget:RunBudget,mut ceilings:Ceilings,
        mut progress:impl FnMut(u64)->bool)->Result<PreferredExecution>{
        self.recheck(instance,host).await?;
        let selected=instance.default_model(self.uid,scope).await?.effective.ok_or(Error::Missing)?;
        let before=instance.effective_settings(self.uid,scope).await
            .map_err(|e|Error::Execution(execution::ResolveError::Settings(e)))?;
        let observed=self.verify_preferred(instance,host,scope,&mut progress).await?;
        let metadata=self.store.inspect(&observed.manifest)?;
        if metadata.blob_sha256!=observed.blob||metadata.bytes!=observed.bytes{return Err(Error::Stale);}
        let declared=metadata.metadata.context_length.ok_or(Error::ModelContextUnavailable)?;
        ceilings.context=context_ceiling(ceilings.context,declared)?;
        let resolved=instance.prepare_scoped_execution(self.uid,scope,base,margin,budget,ceilings).await
            .map_err(Error::Execution)?;
        if !same_settings(&before,&resolved.effective){return Err(Error::Stale);}
        if u64::from(resolved.prepared.runtime().context)>declared{return Err(Error::ModelContextExceeded);}
        let current=instance.default_model(self.uid,scope).await?.effective.ok_or(Error::Stale)?;
        let settings=instance.effective_settings(self.uid,scope).await
            .map_err(|e|Error::Execution(execution::ResolveError::Settings(e)))?;
        if current!=selected||!same_settings(&settings,&resolved.effective)||!progress(observed.bytes){
            return Err(Error::Stale);
        }
        self.recheck(instance,host).await?;
        Ok(PreferredExecution{selected,observed,declared_context:declared,execution:resolved})
    }
}
/// A review holds the verified immutable selection and original preference
/// snapshot, but grants no access to the runtime or external storage paths.
pub struct VerifiedDefault{
    review:default_model::Review,observed:VerifiedObservation,uid:u32,owner:String,
    library:db::Snapshot,scope:PreferenceScope,
}
impl VerifiedDefault{
    pub fn fingerprint(&self)->Hash{
        // Bind the ordinary DB preference review to the verified inventory
        // and registered physical library. The old metadata-only review
        // hash is not interchangeable with this command's confirmation.
        verified_default_fingerprint(self.review.fingerprint(),self.library,&self.observed)
    }
    pub fn previous(&self)->&default_model::Snapshot{self.review.previous()}
    pub fn projected(&self)->Option<&default_model::Resolved>{self.review.projected()}
    pub fn observed(&self)->&VerifiedObservation{&self.observed}
}
fn verified_default_fingerprint(preference:Hash,library:db::Snapshot,observed:&VerifiedObservation)->Hash{
    let mut bytes=b"f17-verified-default-v1".to_vec();
    bytes.extend_from_slice(&preference);
    bytes.extend_from_slice(&library.binding.library);
    bytes.extend_from_slice(&library.binding.volume);
    bytes.extend_from_slice(&library.binding.locator);
    bytes.extend_from_slice(&library.revision.to_le_bytes());
    bytes.extend_from_slice(&observed.inventory);
    bytes.extend_from_slice(&observed.bytes.to_le_bytes());
    for id in [&observed.manifest,&observed.blob]{
        bytes.extend_from_slice(&(id.len() as u64).to_le_bytes());
        bytes.extend_from_slice(id.as_bytes());
    }
    ai_persistence::marketplace_cache::payload_digest(&bytes)
}
pub struct PreferredExecution{
    pub selected:default_model::Resolved,pub observed:VerifiedObservation,pub declared_context:u64,
    pub execution:execution::ScopedExecution,
}
fn same_settings(a:&portable_settings::EffectiveSettings,b:&portable_settings::EffectiveSettings)->bool{
    a.advanced_schema==b.advanced_schema&&a.profile==b.profile&&a.sources==b.sources
}
fn context_ceiling(host:u32,declared:u64)->Result<u32>{
    if declared<128{return Err(Error::ModelContextUnavailable);}
    Ok(u64::from(host).min(declared) as u32)
}
#[cfg(test)]
mod execution_connection_tests{
    use super::*;
    #[test]
    fn verified_default_confirmation_binds_inventory_and_library(){
        let mut library=db::Snapshot{binding:db::Binding{library:[1;32],volume:[2;32],locator:[3;32]},
            revision:1,policy:db::Policy{max_store_bytes:1024,min_free_bytes:1,inventory_limit:1,enabled:true}};
        let mut observed=VerifiedObservation{manifest:"a".repeat(64),blob:"b".repeat(64),bytes:512,inventory:[4;32]};
        let preference=[5;32];
        let first=verified_default_fingerprint(preference,library,&observed);
        assert_ne!(first,preference);
        observed.inventory=[6;32];
        assert_ne!(first,verified_default_fingerprint(preference,library,&observed));
        observed.inventory=[4;32];
        library.revision=2;
        assert_ne!(first,verified_default_fingerprint(preference,library,&observed));
    }
    #[test]
    fn model_context_can_only_narrow_host_ceiling(){
        assert_eq!(context_ceiling(8192,4096).ok(),Some(4096));
        assert_eq!(context_ceiling(4096,8192).ok(),Some(4096));
        assert_eq!(context_ceiling(8192,u64::MAX).ok(),Some(8192));
        assert!(context_ceiling(8192,0).is_err());
    }
}
/// Host must authenticate UID and owner and retain its fence until all
/// operations finish. Disabled or absent library never opens the CAS.
pub async fn open(instance:&Instance,host:&mut impl Host,uid:u32,owner:&str,library:Hash,host_authorized:bool)->Result<Library>{
    if !host_authorized{return Err(Error::Denied);}
    let snapshot=instance.model_library_for_owner(uid,owner,library).await?.ok_or(Error::Missing)?;
    if !snapshot.policy.enabled{return Err(Error::Disabled);}
    let location=host.resolve(uid,owner,snapshot.binding)?;
    validate_location(&location,snapshot.binding)?;
    let store=Store::open_existing(&location.root)?;
    let result=Library{uid,owner:owner.to_owned(),snapshot,identity:location.identity,store};
    result.recheck(instance,host).await?;Ok(result)
}
/// Prepare or update metadata for an established CAS, not an arbitrary
/// directory. Keep both host fence and CAS lock through the commit. This
/// does not relocate an existing binding, initialize storage or erase data.
pub struct PolicyReview{
    uid:u32,owner:String,binding:db::Binding,identity:Identity,store:Store,review:db::Review,
}
impl PolicyReview{
    pub fn fingerprint(&self)->Hash{self.review.fingerprint()}
    pub fn previous(&self)->Option<db::Snapshot>{self.review.previous()}
    pub fn requested(&self)->db::Policy{self.review.requested()}
    pub async fn apply(self,instance:&mut Instance,host:&mut impl Host,confirmed:Hash,host_authorized:bool)->Result<db::Snapshot>{
        if !host_authorized||!host.quiescent(self.uid,&self.owner,self.binding){return Err(Error::Denied);}
        let l=host.resolve(self.uid,&self.owner,self.binding)?;
        validate_location(&l,self.binding)?;
        if l.identity!=self.identity||!self.store.matches_root(&l.root)?{return Err(Error::Stale);}
        if instance.model_library_for_owner(self.uid,&self.owner,self.binding.library).await?!=self.review.previous(){return Err(Error::Stale);}
        // Never enable an over-quota library. Disabling remains allowed
        // even when new limits cannot accommodate the existing content.
        let p=self.review.requested();
        if p.enabled&&!self.store.assess_volume(quota(p),Demand{additional_reservation:0,staging_copy:0},||false)?.admitted(){
            return Err(Error::Denied);
        }
        Ok(instance.apply_model_library(self.uid,self.review,confirmed,true).await?)
    }
}
pub async fn preview_policy(instance:&Instance,host:&mut impl Host,uid:u32,owner:&str,binding:db::Binding,
    expected:u64,requested:db::Policy,host_authorized:bool)->Result<PolicyReview>{
    if !host_authorized||!host.quiescent(uid,owner,binding){return Err(Error::Denied);}
    let previous=instance.model_library_for_owner(uid,owner,binding.library).await?;
    if previous.map_or(0,|p|p.revision)!=expected||previous.is_some_and(|p|p.binding!=binding){return Err(Error::Stale);}
    let location=host.resolve(uid,owner,binding)?;
    validate_location(&location,binding)?;
    let store=Store::open_existing(&location.root)?;
    store.installed_models(location.identity,quota(requested).inventory_limit,true,||false)?;
    if requested.enabled&&!store.assess_volume(quota(requested),Demand{additional_reservation:0,staging_copy:0},||false)?.admitted(){
        return Err(Error::Denied);
    }
    let review=instance.preview_model_library(uid,binding,expected,requested,true).await?;
    Ok(PolicyReview{uid,owner:owner.to_owned(),binding,identity:location.identity,store,review})
}

#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(all(target_os = "linux",feature = "marketplace-sync-lab"))]
pub mod work;
