//! Non-destructive relocation preparation for a quiescent private CAS.
//! Both cooperating Store locks must be held; no host binding switch or
//! authority over external runtime consumers. Never deletes source bytes.
use super::{Store,Error,Result,copy_hash,existing,private_dir,read_record,publish,regular};
use crate::versioned_tags::Identity;
use sha2::{Digest,Sha256};
use std::{collections::BTreeMap,fs::{self,File},io,path::Path};
use tempfile::NamedTempFile;
type Hash=[u8;32];
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct Limits{pub max_items:usize,pub max_bytes:u64,pub min_free_bytes:u64}
#[derive(Debug,Clone,PartialEq,Eq)]
struct Item{dir:String,name:String,bytes:u64,digest:String}
type Items=BTreeMap<(String,String),Item>;
pub struct Review{
    identity:Identity,limits:Limits,source:Items,destination:Items,
    source_inventory:Hash,source_root:Hash,destination_root:Hash,missing:u64,total:u64,
    issued:u64,expires:u64,fingerprint:Hash,
}
impl Review{
    pub fn fingerprint(&self)->Hash{self.fingerprint}
    pub fn bytes_to_copy(&self)->u64{self.missing}
    pub fn total_bytes(&self)->u64{self.total}
    pub fn item_count(&self)->usize{self.source.len()}
    pub fn expires_ms(&self)->u64{self.expires}
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Copied{pub inventory:Hash,pub items:usize,pub bytes:u64}
fn root_hash(s:&Store)->Hash{Sha256::digest(s.root.as_os_str().as_encoded_bytes()).into()}
fn ensure_pair(a:&Store,b:&Store)->Result<()>{
    if a.root.starts_with(&b.root)||b.root.starts_with(&a.root){return Err(Error::UnsafePath);}Ok(())
}
fn check_layout(s:&Store)->Result<()>{
    for item in fs::read_dir(&s.root)?{
        let item=item?;let name=item.file_name();
        match name.to_str(){
            Some("model-store.lock")=>{existing(&item.path())?;},
            Some("blobs"|"manifests"|"tags")=>private_dir(&item.path())?,
            Some("staging"|"downloads")=>{
                private_dir(&item.path())?;
                if fs::read_dir(item.path())?.next().is_some(){return Err(Error::Busy);}
            },
            // Never migrate GC marks or uncertain jobs; reconcile them first.
            _=>return Err(Error::Integrity),
        }
    }Ok(())
}
fn items(s:&Store,limit:usize,mut cancelled:impl FnMut()->bool)->Result<Items>{
    check_layout(s)?;
    let mut result=BTreeMap::new();
    for dir in ["blobs","manifests","tags"]{
        let base=s.root.join(dir);private_dir(&base)?;
        for entry in fs::read_dir(base)?{
            if cancelled(){return Err(Error::Cancelled);}
            if result.len()>=limit{return Err(Error::Limit);}
            let entry=entry?;let name=entry.file_name().into_string().map_err(|_|Error::UnsafePath)?;
            let bytes=existing(&entry.path())?.len();
            let digest=if dir=="tags"{
                let tag=name.strip_prefix("tag-").ok_or(Error::InvalidTag)?;
                if !crate::tag_valid(tag){return Err(Error::InvalidTag);}
                crate::digest(&read_record(&entry.path())?)
            }else{
                crate::require_id(&name)?;name.clone()
            };
            result.insert((dir.into(),name.clone()),Item{dir:dir.into(),name,bytes,digest});
        }
    }Ok(result)
}
fn sum(items:&Items)->Result<u64>{items.values().try_fold(0u64,|a,b|a.checked_add(b.bytes).ok_or(Error::Limit))}
fn subset(source:&Items,dest:&Items)->Result<()>{
    if dest.iter().any(|(k,v)|source.get(k)!=Some(v)){return Err(Error::Integrity);}Ok(())
}
fn field(h:&mut Sha256,b:&[u8]){h.update((b.len() as u64).to_le_bytes());h.update(b);}
fn feed(h:&mut Sha256,items:&Items){
    h.update((items.len() as u64).to_le_bytes());
    for x in items.values(){field(h,x.dir.as_bytes());field(h,x.name.as_bytes());h.update(x.bytes.to_le_bytes());field(h,x.digest.as_bytes());}
}
fn admit(dest:&Store,l:Limits,total:u64,missing:u64)->Result<()>{
    if total>l.max_bytes||fs2::available_space(&dest.root)?<missing.checked_add(l.min_free_bytes).ok_or(Error::Limit)?{
        return Err(Error::Quota);
    }Ok(())
}
impl Store{
    /// Prepare a copy to an empty or exact-subset destination. Tags keep
    /// the same library identity; no second active library is authorized.
    pub fn preview_relocation(&self,dest:&Store,identity:Identity,limits:Limits,now:u64,nonce:Hash,
        host_quiescent:bool,mut cancelled:impl FnMut()->bool)->Result<Review>{
        if !host_quiescent||identity.owner==[0;32]||identity.library==[0;32]||now==0||nonce==[0;32]
            ||!(1..=32768).contains(&limits.max_items)||limits.max_bytes==0||limits.min_free_bytes==0{return Err(Error::Integrity);}
        ensure_pair(self,dest)?;
        let source=items(self,limits.max_items,&mut cancelled)?;
        let destination=items(dest,limits.max_items,&mut cancelled)?;
        subset(&source,&destination)?;
        // Validate every manifest and historical tag binding before copy.
        self.named_models(identity,limits.max_items,true,&mut cancelled)?;
        let inventory=self.storage_inventory(limits.max_items,&mut cancelled)?;
        let total=sum(&source)?;let missing=total.checked_sub(sum(&destination)?).ok_or(Error::Integrity)?;
        admit(dest,limits,total,missing)?;
        let source_root=root_hash(self);let destination_root=root_hash(dest);
        let expires=now.checked_add(300_000).ok_or(Error::Limit)?;
        let mut h=Sha256::new();h.update(b"f17-relocation-copy-v1");h.update(identity.owner);h.update(identity.library);
        h.update(source_root);h.update(destination_root);h.update(inventory.fingerprint());
        feed(&mut h,&source);feed(&mut h,&destination);h.update((limits.max_items as u64).to_le_bytes());
        h.update(limits.max_bytes.to_le_bytes());h.update(limits.min_free_bytes.to_le_bytes());
        h.update(now.to_le_bytes());h.update(expires.to_le_bytes());h.update(nonce);
        Ok(Review{identity,limits,source,destination,source_inventory:inventory.fingerprint(),
            source_root,destination_root,missing,total,issued:now,expires,fingerprint:h.finalize().into()})
    }
}
impl Review{
    pub fn apply(self,source:&Store,dest:&mut Store,confirmed:Hash,now:u64,host_quiescent:bool,
        mut current:impl FnMut()->Option<u64>,mut progress:impl FnMut(u64,u64)->bool)->Result<Copied>{
        if !host_quiescent||confirmed!=self.fingerprint||now<self.issued||now>=self.expires
            ||root_hash(source)!=self.source_root||root_hash(dest)!=self.destination_root{return Err(Error::Integrity);}
        ensure_pair(source,dest)?;
        let mut last=now;
        let mut live=||{let Some(t)=current()else{return false;};if t<last||t>=self.expires{return false;}last=t;true};
        let limits=self.limits;
        if items(source,limits.max_items,||!live())?!=self.source
            ||items(dest,limits.max_items,||!live())?!=self.destination{return Err(Error::Integrity);}
        if source.storage_inventory(limits.max_items,||!live())?.fingerprint()!=self.source_inventory{return Err(Error::Integrity);}
        admit(dest,limits,self.total,self.missing)?;
        // Order is blobs, manifests, tags. A failure leaves only a prefix of
        // immutable publications, safe to re-review as an exact subset.
        let mut done=0u64;let mut remaining=self.missing;
        for (key,item) in &self.source{
            if !live()||!progress(done,self.total){return Err(Error::Cancelled);}
            let src=source.root.join(&item.dir).join(&item.name);
            let dst=dest.root.join(&item.dir).join(&item.name);
            if existing(&src)?.len()!=item.bytes{return Err(Error::Integrity);}
            let mut verify=|path:&Path|->Result<()>{
                if existing(path)?.len()!=item.bytes{return Err(Error::Integrity);}
                let(n,d)=copy_hash(File::open(path)?,io::sink(),item.bytes,|_|live())?;
                if n!=item.bytes||d!=item.digest{return Err(Error::Integrity);}Ok(())
            };
            if self.destination.contains_key(key){
                verify(&src)?;verify(&dst)?;
            }else{
                if regular(&dst)?.is_some(){return Err(Error::Exists);}
                admit(dest,limits,self.total,remaining)?;
                let mut temp=NamedTempFile::new_in(dest.root.join("staging"))?;
                let(n,d)=copy_hash(File::open(&src)?,temp.as_file_mut(),item.bytes,
                    |n|live()&&done.checked_add(n).is_some_and(|p|progress(p,self.total)))?;
                if n!=item.bytes||d!=item.digest{return Err(Error::Integrity);}
                if !live(){return Err(Error::Cancelled);}
                publish(temp,&dst)?;
                remaining=remaining.checked_sub(item.bytes).ok_or(Error::Integrity)?;
            }
            done=done.checked_add(item.bytes).ok_or(Error::Limit)?;
        }
        if !live()||!progress(done,self.total){return Err(Error::Cancelled);}
        if items(dest,limits.max_items,||!live())?!=self.source||items(source,limits.max_items,||!live())?!=self.source{
            return Err(Error::Integrity);
        }
        dest.named_models(self.identity,limits.max_items,true,||!live())?;
        let i=dest.storage_inventory(limits.max_items,||!live())?;
        if i.fingerprint()!=self.source_inventory{return Err(Error::Integrity);}
        Ok(Copied{inventory:i.fingerprint(),items:self.source.len(),bytes:done})
    }
}
