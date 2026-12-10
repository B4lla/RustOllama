//! Conservative model-store volume admission. Logical lengths and outstanding
//! reservations are NOT allocated filesystem blocks or a global volume quota.
//! Host must account for other writers, identify the volume and serialize policy.
use super::{Store,Error,Result,Limits,Imported,storage::Usage};
use std::{fs,path::Path};
const MAX_ITEMS:usize=32768;
// Budget for checkpoint, manifest and atomic replacement metadata, separate
// from the payload. Candidate, not a physical block allocation guarantee.
const METADATA_HEADROOM:u64=256*1024;
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct Policy{
    pub max_store_bytes:u64,
    pub min_free_bytes:u64,
    pub inventory_limit:usize,
}
impl Policy{
    fn validate(self)->Result<()>{
        if self.max_store_bytes==0||self.min_free_bytes==0||!(1..=MAX_ITEMS).contains(&self.inventory_limit){return Err(Error::Limit);}
        Ok(())
    }
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct Demand{
    /// New partial reservation; zero when the job already exists.
    pub additional_reservation:u64,
    /// Full temporary copy for import/publication, even for dedup.
    pub staging_copy:u64,
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct Assessment{
    pub logical_current:u64,pub outstanding_reserved:u64,
    pub projected_peak:u64,pub required_free:u64,pub free_observed:u64,
    pub within_store_limit:bool,pub within_free_limit:bool,
}
impl Assessment{pub fn admitted(self)->bool{self.within_store_limit&&self.within_free_limit}}
fn sum(values:&[u64])->Result<u64>{values.iter().try_fold(0u64,|a,b|a.checked_add(*b).ok_or(Error::Limit))}
/// Pure accounting, separately testable without mocking the filesystem.
/// Reservations already present on disk must not be double counted.
pub fn assess(policy:Policy,u:Usage,auxiliary_bytes:u64,demand:Demand)->Result<Assessment>{
    policy.validate()?;
    let outstanding=u.download_reserved.checked_sub(u.download_bytes).ok_or(Error::Integrity)?;
    let logical_current=sum(&[u.committed,u.manifest_bytes,u.tag_bytes,u.staging_bytes,u.download_bytes,auxiliary_bytes])?;
    let future=sum(&[outstanding,demand.additional_reservation,demand.staging_copy,METADATA_HEADROOM])?;
    let projected_peak=sum(&[logical_current,future])?;
    let required_free=sum(&[future,policy.min_free_bytes])?;
    Ok(Assessment{logical_current,outstanding_reserved:outstanding,projected_peak,required_free,free_observed:u.available,
        within_store_limit:projected_peak<=policy.max_store_bytes,within_free_limit:required_free<=u.available})
}
impl Store{
    /// Count GC ledger separately; reject unknown entries. This remains
    /// model-store logical accounting, not an OS allocation measurement.
    fn auxiliary_bytes(&self)->Result<u64>{
        let mut total=super::existing(&self.root.join("model-store.lock"))?.len();
        let root=self.root.join("gc");
        match fs::symlink_metadata(&root){
            Ok(_)=>{
                super::private_dir(&root)?;
                for e in fs::read_dir(root)?{
                    let e=e?;if e.file_name().to_str()!=Some("marks.json"){return Err(Error::Integrity);}
                    total=total.checked_add(super::existing(&e.path())?.len()).ok_or(Error::Limit)?;
                }
            },
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
            Err(e)=>return Err(e.into()),
        }Ok(total)
    }
    pub fn assess_volume(&self,policy:Policy,demand:Demand,cancelled:impl FnMut()->bool)->Result<Assessment>{
        policy.validate()?;
        let i=self.storage_inventory(policy.inventory_limit,cancelled)?;
        assess(policy,i.usage(),self.auxiliary_bytes()?,demand)
    }
    pub(crate) fn require_volume(&self,policy:Policy,demand:Demand)->Result<Assessment>{
        let a=self.assess_volume(policy,demand,||false)?;
        if !a.admitted(){return Err(Error::Quota);}Ok(a)
    }
    /// Opt-in admission path for local imports, reserves full staging even
    /// if a blob might be reused. Existing laboratory import remains available.
    pub fn import_with_quota(&mut self,source_path:&Path,source:Option<&str>,expected:Option<&str>,
        limits:Limits,policy:Policy,confirmed:bool,progress:impl FnMut(u64)->bool)->Result<Imported>{
        if !confirmed{return Err(Error::Integrity);}
        let bytes=super::existing(source_path)?.len();
        if bytes==0||bytes>limits.max_import_bytes{return Err(Error::Limit);}
        self.require_volume(policy,Demand{additional_reservation:0,staging_copy:bytes})?;
        // Bound copy to the admitted size; existing import checks hash and
        // exact source length. No guarantee against noncooperating disk users.
        let limits=Limits{max_import_bytes:bytes,..limits};
        self.import(source_path,source,expected,limits,progress)
    }
}
