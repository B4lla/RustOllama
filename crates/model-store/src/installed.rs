//! Owner/library-bound read-only projection of local CAS manifests.
//! Includes untagged imports, but never asserts runtime activation or
//! publisher trust. No persistent verification badge from file metadata.
use crate::{Store,Error,Result,versioned_tags::Identity};
use sha2::{Sha256,Digest};
use std::collections::BTreeMap;
type Hash=[u8;32];

#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Model{
    pub manifest:String,pub blob:String,pub bytes:u64,
    pub architecture:Option<String>,pub context:Option<u64>,pub file_type:Option<u32>,
    pub license:Option<String>,pub active_aliases:Vec<String>,
    pub historical_aliases:Vec<String>,pub legacy_aliases:Vec<String>,
    pub shared_manifests:usize,
}
/// Snapshot private to the trusted host. A row is structurally observed,
/// not rehashed. Do not serialize arbitrary source labels into UI/IPC.
pub struct Inventory{
    identity:Identity,max:usize,fingerprint:Hash,rows:Vec<Model>,unique_bytes:u64,
}
impl Inventory{
    pub fn fingerprint(&self)->Hash{self.fingerprint}
    pub fn rows(&self)->&[Model]{&self.rows}
    pub fn unique_model_bytes(&self)->u64{self.unique_bytes}
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct VerifiedObservation{
    pub manifest:String,pub blob:String,pub bytes:u64,pub inventory:Hash,
}
impl Store{
    /// Enumerate complete bounded storage and alias history, rejecting any
    /// foreign versioned identity. Legacy and untagged manifests are only
    /// attributed to the private library by the trusted host, not by CAS.
    pub fn installed_models(&self,identity:Identity,max:usize,authorized:bool,
        mut cancelled:impl FnMut()->bool)->Result<Inventory>{
        if !authorized||identity.owner==[0;32]||identity.library==[0;32]{return Err(Error::Integrity);}
        let inventory=self.storage_inventory(max,&mut cancelled)?;
        let aliases=self.named_models(identity,max,true,&mut cancelled)?;
        let mut rows=BTreeMap::new();
        let blob_counts:BTreeMap<_,_>=inventory.blobs().map(|b|(b.id.as_str(),b.manifests.len())).collect();
        let mut unique_bytes=0u64;
        for b in inventory.blobs().filter(|b|!b.manifests.is_empty()){
            unique_bytes=unique_bytes.checked_add(b.bytes).ok_or(Error::Limit)?;
        }
        for m in inventory.manifests(){
            if cancelled(){return Err(Error::Cancelled);}
            let manifest=self.inspect(&m.id)?;
            let count=*blob_counts.get(m.blob.as_str()).ok_or(Error::Integrity)?;
            rows.insert(m.id.clone(),Model{manifest:m.id.clone(),blob:m.blob.clone(),bytes:m.bytes,
                architecture:manifest.metadata.architecture,context:manifest.metadata.context_length,
                file_type:manifest.metadata.file_type,license:manifest.metadata.license,
                active_aliases:Vec::new(),historical_aliases:Vec::new(),legacy_aliases:Vec::new(),shared_manifests:count});
        }
        for alias in aliases{
            if cancelled(){return Err(Error::Cancelled);}
            if alias.legacy{
                let id=alias.current.as_ref().ok_or(Error::Integrity)?;
                rows.get_mut(id).ok_or(Error::Integrity)?.legacy_aliases.push(alias.tag);
                continue;
            }
            if let Some(id)=&alias.current{
                rows.get_mut(id).ok_or(Error::Integrity)?.active_aliases.push(alias.tag.clone());
            }
            for v in alias.versions{
                if v.revision==alias.revision{continue;}
                if let Some(id)=v.target{
                    rows.get_mut(&id).ok_or(Error::Integrity)?.historical_aliases.push(format!("{}@{}",alias.tag,v.revision));
                }
            }
        }
        if cancelled(){return Err(Error::Cancelled);}
        let mut h=Sha256::new();h.update(b"f17-installed-inventory-v1");h.update(identity.owner);h.update(identity.library);
        h.update(inventory.fingerprint());h.update((max as u64).to_le_bytes());
        Ok(Inventory{identity,max,fingerprint:h.finalize().into(),rows:rows.into_values().collect(),unique_bytes})
    }
    /// Rehash exactly one selected model; evidence is a point-in-time
    /// observation under the current Store lock, not a lease for execution.
    pub fn verify_installed(&self,identity:Identity,inventory:&Inventory,manifest:&str,
        authorized:bool,mut progress:impl FnMut(u64)->bool)->Result<VerifiedObservation>{
        if !authorized||identity!=inventory.identity{return Err(Error::Integrity);}
        let row=inventory.rows.iter().find(|r|r.manifest==manifest).ok_or(Error::InvalidId)?;
        if self.installed_models(identity,inventory.max,true,||!progress(0))?.fingerprint!=inventory.fingerprint{
            return Err(Error::Integrity);
        }
        let m=self.inspect(manifest)?;
        if m.blob_sha256!=row.blob||m.bytes!=row.bytes{return Err(Error::Integrity);}
        let path=self.blob(&row.blob)?;
        if crate::existing(&path)?.len()!=row.bytes{return Err(Error::Integrity);}
        let(n,d)=crate::copy_hash(std::fs::File::open(path)?,std::io::sink(),row.bytes,&mut progress)?;
        if n!=row.bytes||d!=row.blob{return Err(Error::Integrity);}
        if !progress(n){return Err(Error::Cancelled);}
        let mut h=Sha256::new();h.update(b"f17-installed-inventory-v1");h.update(identity.owner);h.update(identity.library);
        h.update(self.storage_inventory(inventory.max,||!progress(n))?.fingerprint());h.update((inventory.max as u64).to_le_bytes());
        let current:Hash=h.finalize().into();
        if current!=inventory.fingerprint{return Err(Error::Integrity);}
        Ok(VerifiedObservation{manifest:row.manifest.clone(),blob:row.blob.clone(),bytes:n,inventory:current})
    }
}
