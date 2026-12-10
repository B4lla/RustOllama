//! Read-only storage accounting and reclamation preview. No destructive
//! GC, tag mutation or claim that a process has released its model.
use super::{Store,Error,Result};
use sha2::{Sha256,Digest};
use std::{collections::{BTreeMap,BTreeSet},fs,path::Path};
const MAX_ITEMS:usize=32768;
pub type Hash=[u8;32];
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Blob{pub id:String,pub bytes:u64,pub manifests:Vec<String>}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Manifest{pub id:String,pub blob:String,pub bytes:u64,pub tags:Vec<String>}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct Usage{
    pub committed:u64,pub manifest_bytes:u64,pub tag_bytes:u64,pub staging_bytes:u64,
    pub download_bytes:u64,pub download_reserved:u64,pub available:u64,
}
pub struct Inventory{blobs:BTreeMap<String,Blob>,manifests:BTreeMap<String,Manifest>,usage:Usage,fingerprint:Hash}
impl Inventory{
    pub fn blobs(&self)->impl Iterator<Item=&Blob>{self.blobs.values()}
    pub fn manifests(&self)->impl Iterator<Item=&Manifest>{self.manifests.values()}
    pub fn usage(&self)->Usage{self.usage}
    pub fn fingerprint(&self)->Hash{self.fingerprint}
}
fn field(h:&mut Sha256,b:&[u8]){h.update((b.len() as u64).to_le_bytes());h.update(b);}
fn add(n:&mut u64,v:u64)->Result<()>{*n=n.checked_add(v).ok_or(Error::Limit)?;Ok(())}
fn walk(path:&Path,count:&mut usize,max:usize,mut cancelled:impl FnMut()->bool,mut visit:impl FnMut(&Path,&str,u64)->Result<()>)->Result<()>{
    super::private_dir(path)?;
    for item in fs::read_dir(path)?{
        if cancelled(){return Err(Error::Cancelled);}
        let item=item?;*count=count.checked_add(1).ok_or(Error::Limit)?;
        if *count>max{return Err(Error::Limit);}
        let name=item.file_name().into_string().map_err(|_|Error::UnsafePath)?;
        let len=super::existing(&item.path())?.len();visit(&item.path(),&name,len)?;
    }Ok(())
}
impl Store{
    /// Counts physical blob bytes once, plus manifest/tag/staging/partial
    /// logical lengths. Does not report filesystem allocation or verify
    /// every blob hash unless audit_blobs is explicitly requested.
    pub fn storage_inventory(&self,max:usize,mut cancelled:impl FnMut()->bool)->Result<Inventory>{
        if !(1..=MAX_ITEMS).contains(&max){return Err(Error::Limit);}
        let mut count=0;let mut blobs=BTreeMap::new();let mut manifests=BTreeMap::new();let mut tag_digests=BTreeMap::new();let mut tag_refs=0usize;
        let mut u=Usage{committed:0,manifest_bytes:0,tag_bytes:0,staging_bytes:0,download_bytes:0,download_reserved:0,available:0};
        walk(&self.root.join("blobs"),&mut count,max,&mut cancelled,|_,id,n|{
            super::require_id(id)?;add(&mut u.committed,n)?;
            blobs.insert(id.to_owned(),Blob{id:id.into(),bytes:n,manifests:Vec::new()});Ok(())
        })?;
        walk(&self.root.join("manifests"),&mut count,max,&mut cancelled,|_,id,n|{
            let m=self.inspect(id)?;let b=blobs.get_mut(&m.blob_sha256).ok_or(Error::Integrity)?;
            if b.bytes!=m.bytes{return Err(Error::Integrity);}
            b.manifests.push(id.to_owned());add(&mut u.manifest_bytes,n)?;
            manifests.insert(id.to_owned(),Manifest{id:id.into(),blob:m.blob_sha256,bytes:m.bytes,tags:Vec::new()});Ok(())
        })?;
        walk(&self.root.join("tags"),&mut count,max,&mut cancelled,|_,name,n|{
            let tag=name.strip_prefix("tag-").ok_or(Error::InvalidTag)?;
            let(refs,digest)=super::versioned_tags::references(self,tag)?;
            tag_refs=tag_refs.checked_add(refs.len()).ok_or(Error::Limit)?;
            if tag_refs>max{return Err(Error::Limit);}
            for(id,label)in refs{manifests.get_mut(&id).ok_or(Error::Integrity)?.tags.push(label);}
            tag_digests.insert(tag.to_owned(),digest);add(&mut u.tag_bytes,n)
        })?;
        walk(&self.root.join("staging"),&mut count,max,&mut cancelled,|_,_,n|add(&mut u.staging_bytes,n))?;
        let root=self.root.join("downloads");
        match fs::symlink_metadata(&root){
            Ok(m)=>{super::no_link(&m)?;super::private_dir(&root)?;
                for item in fs::read_dir(&root)?{
                    if cancelled(){return Err(Error::Cancelled);}
                    let item=item?;count=count.checked_add(1).ok_or(Error::Limit)?;if count>max{return Err(Error::Limit);}
                    super::private_dir(&item.path())?;
                    let (reserved,received)=super::download::accounting(&item.path()).map_err(|_|Error::Integrity)?;
                    add(&mut u.download_reserved,reserved)?;add(&mut u.download_bytes,received)?;
                    // Includes checkpoint and partial only; unexpected
                    // temporary files are conservatively refused.
                    walk(&item.path(),&mut count,max,&mut cancelled,|_,name,n|{
                        match name{"part"=>Ok(()),"checkpoint"=>add(&mut u.staging_bytes,n),_=>Err(Error::Integrity)}
                    })?;
                }
            },
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
            Err(e)=>return Err(e.into()),
        }
        for b in blobs.values_mut(){b.manifests.sort();}
        for m in manifests.values_mut(){m.tags.sort();}
        u.available=fs2::available_space(&self.root)?;
        let mut h=Sha256::new();h.update(b"f17-storage-inventory-v2");
        for(tag,digest)in tag_digests{field(&mut h,tag.as_bytes());h.update(digest);}
        for b in blobs.values(){field(&mut h,b.id.as_bytes());h.update(b.bytes.to_le_bytes());}
        for m in manifests.values(){field(&mut h,m.id.as_bytes());field(&mut h,m.blob.as_bytes());for t in &m.tags{field(&mut h,t.as_bytes());}h.update([0]);}
        for n in [u.committed,u.manifest_bytes,u.tag_bytes,u.staging_bytes,u.download_bytes,u.download_reserved]{h.update(n.to_le_bytes());}
        Ok(Inventory{blobs,manifests,usage:u,fingerprint:h.finalize().into()})
    }
    /// Full rehash once per unique blob, with byte-level cancellation.
    /// No repair, activation or deletion; corrupt or changed bytes fail.
    pub fn audit_blobs(&self,inventory:&Inventory,max:usize,mut progress:impl FnMut(u64,u64)->bool)->Result<u64>{
        if self.storage_inventory(max,||false)?.fingerprint()!=inventory.fingerprint(){return Err(Error::Integrity);}
        let mut done=0u64;let total=inventory.usage.committed;
        for b in inventory.blobs.values(){
            let p=self.blob(&b.id)?;if super::existing(&p)?.len()!=b.bytes{return Err(Error::Integrity);}
            let (n,d)=super::copy_hash(fs::File::open(p)?,std::io::sink(),b.bytes,|n|done.checked_add(n).is_some_and(|v|progress(v,total)))?;
            if n!=b.bytes||d!=b.id{return Err(Error::Integrity);}add(&mut done,n)?;
        }
        if !progress(done,total){return Err(Error::Cancelled);}Ok(done)
    }
}
/// Host-supplied reference snapshot from the authoritative lease/pin/job
/// manager. Coverage is not established by this module, nor by a hash.
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct References{pub owner:Hash,pub revision:u64,pub complete:bool,pub manifest_pins:Vec<String>,pub blob_pins:Vec<String>}
#[derive(Debug,Clone,PartialEq,Eq)]
pub enum Blocker{IncompleteReferences,Tag(String),ManifestPin,BlobPin,RetainedManifest}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Candidate{pub id:String,pub blockers:Vec<Blocker>}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct BlobCandidate{pub id:String,pub bytes:u64,pub blockers:Vec<Blocker>}
pub struct Preview{pub manifests:Vec<Candidate>,pub blobs:Vec<BlobCandidate>,pub possible_blob_bytes:u64,pub fingerprint:Hash}
impl Inventory{
    /// Explicit selected manifests; no automatic removal of all unused
    /// models. Orphan blobs appear only when explicitly selected. Preview
    /// is informational, NOT an authorization or executable delete plan.
    pub fn preview_reclaim(&self,refs:&References,owner:Hash,selected:&[String],orphans:&[String])->Result<Preview>{
        if owner==[0;32]||refs.owner!=owner||refs.revision==0{return Err(Error::Integrity);}
        if selected.len().checked_add(orphans.len()).is_none_or(|n|n==0||n>MAX_ITEMS)
            ||refs.manifest_pins.len()>MAX_ITEMS||refs.blob_pins.len()>MAX_ITEMS{return Err(Error::Limit);}
        let s:BTreeSet<_>=selected.iter().cloned().collect();let o:BTreeSet<_>=orphans.iter().cloned().collect();
        if s.len()!=selected.len()||o.len()!=orphans.len(){return Err(Error::Integrity);}
        let mp:BTreeSet<_>=refs.manifest_pins.iter().collect();let bp:BTreeSet<_>=refs.blob_pins.iter().collect();
        if mp.iter().any(|id|!self.manifests.contains_key(*id))||bp.iter().any(|id|!self.blobs.contains_key(*id)){return Err(Error::Integrity);}
        let mut manifests=Vec::new();let mut eligible=BTreeSet::new();let mut targets=o.clone();
        for id in &s{
            let m=self.manifests.get(id).ok_or(Error::InvalidId)?;targets.insert(m.blob.clone());
            let mut blockers=Vec::new();
            if !refs.complete{blockers.push(Blocker::IncompleteReferences);}
            if mp.contains(id){blockers.push(Blocker::ManifestPin);}
            if bp.contains(&m.blob){blockers.push(Blocker::BlobPin);}
            blockers.extend(m.tags.iter().cloned().map(Blocker::Tag));
            if blockers.is_empty(){eligible.insert(id.clone());}
            manifests.push(Candidate{id:id.clone(),blockers});
        }
        for id in &o{if !self.blobs.get(id).ok_or(Error::InvalidId)?.manifests.is_empty(){return Err(Error::Integrity);}}
        let mut blobs=Vec::new();let mut possible_blob_bytes=0;
        for id in targets{
            let b=self.blobs.get(&id).ok_or(Error::Integrity)?;let mut blockers=Vec::new();
            if !refs.complete{blockers.push(Blocker::IncompleteReferences);}
            if bp.contains(&id){blockers.push(Blocker::BlobPin);}
            if b.manifests.iter().any(|m|!eligible.contains(m)){blockers.push(Blocker::RetainedManifest);}
            if blockers.is_empty(){add(&mut possible_blob_bytes,b.bytes)?;}
            blobs.push(BlobCandidate{id,bytes:b.bytes,blockers});
        }
        let mut h=Sha256::new();h.update(b"f17-storage-reclaim-preview-v1");h.update(self.fingerprint);h.update(owner);
        h.update(refs.revision.to_le_bytes());h.update([u8::from(refs.complete)]);
        for ids in [&s,&o]{h.update((ids.len() as u64).to_le_bytes());for id in ids{field(&mut h,id.as_bytes());}}
        for ids in [&mp,&bp]{h.update((ids.len() as u64).to_le_bytes());for id in ids{field(&mut h,id.as_bytes());}}
        Ok(Preview{manifests,blobs,possible_blob_bytes,fingerprint:h.finalize().into()})
    }
}
