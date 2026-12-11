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
type Hash=[u8;32];
#[derive(Debug)]
pub enum Error{Denied,Missing,Disabled,Stale,Storage(db::Error),Selection(default_model::Error),Cas(CasError),Catalog(ai_model_store::marketplace::Error)}
impl From<db::Error> for Error{fn from(e:db::Error)->Self{Self::Storage(e)}}
impl From<default_model::Error> for Error{fn from(e:default_model::Error)->Self{Self::Selection(e)}}
impl From<CasError> for Error{fn from(e:CasError)->Self{Self::Cas(e)}}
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
impl Library{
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
    /// Resolve exact preferred manifest. No tag fallback, auto-load or
    /// admission claim. Rehash under the same CAS lock and recheck both
    /// preference and binding after the observation.
    pub async fn verify_preferred(&self,instance:&Instance,host:&mut impl Host,scope:&PreferenceScope,
        mut progress:impl FnMut(u64)->bool)->Result<VerifiedObservation>{
        self.recheck(instance,host).await?;
        let selected=instance.default_model(self.uid,scope).await?.effective.ok_or(Error::Missing)?;
        if !selected.library_enabled||selected.selection.library!=self.snapshot.binding.library
            ||selected.library_revision!=Some(self.snapshot.revision){return Err(Error::Stale);}
        let manifest:String=selected.selection.manifest.iter().map(|b|format!("{b:02x}")).collect::<Vec<_>>().join("");
        let inventory=self.store.installed_models(self.identity,quota(self.snapshot.policy).inventory_limit,true,||!progress(0))?;
        let observed=self.store.verify_installed(self.identity,&inventory,&manifest,true,&mut progress)?;
        if instance.default_model(self.uid,scope).await?.effective.as_ref()!=Some(&selected){return Err(Error::Stale);}
        self.recheck(instance,host).await?;Ok(observed)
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
