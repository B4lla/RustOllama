//! D28: reviewed versioned tags, compatible with the original 64-byte
//! create-only tag. One atomic record per tag; no deletion of tag history,
//! manifests or blobs. This is a private single-writer CAS lab, not a
//! substitute for authoritative SQLite refs or runtime leases.
use super::{Store,Error,Result};
use serde::{Deserialize,Serialize};
use sha2::{Sha256,Digest};
use std::io::Write;
use tempfile::NamedTempFile;

pub type Hash=[u8;32];
const MAX_HISTORY:usize=64;
const REVIEW_MS:u64=300_000;

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct Identity{pub owner:Hash,pub library:Hash}
impl Identity{fn valid(self)->bool{self.owner!=[0;32]&&self.library!=[0;32]}}
#[derive(Debug,Clone,PartialEq,Eq)]
pub enum Change{Create(String),Adopt,Update(String),Rollback(u64),Retire}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum Operation{Adopt,Create,Update,Rollback,Retire}
#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Version{pub revision:u64,pub operation:Operation,pub target:Option<String>,pub rollback_of:Option<u64>,pub observed_ms:u64}
#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Record{schema:u32,owner:Hash,library:Hash,tag:String,versions:Vec<Version>}
impl Record{
    fn validate(&self,tag:&str)->Result<()>{
        if self.schema!=1||!super::tag_valid(tag)||self.tag!=tag||!self.identity().valid()
            ||self.versions.is_empty()||self.versions.len()>MAX_HISTORY{return Err(Error::Integrity);}
        for(i,v)in self.versions.iter().enumerate(){
            if v.revision!=i as u64+1||v.observed_ms==0{return Err(Error::Integrity);}
            if let Some(id)=&v.target{super::require_id(id)?;}
            let prior=i.checked_sub(1).and_then(|n|self.versions.get(n));
            if prior.is_some_and(|p|p.observed_ms>v.observed_ms||p.target.is_none()){return Err(Error::Integrity);}
            match(v.operation,prior){
                (Operation::Adopt|Operation::Create,None) if v.target.is_some()&&v.rollback_of.is_none()=>{},
                (Operation::Update,Some(p)) if v.target.is_some()&&v.target!=p.target&&v.rollback_of.is_none()=>{},
                (Operation::Rollback,Some(p)) if v.target.is_some()&&v.target!=p.target=>{
                    let n=v.rollback_of.and_then(|r|r.checked_sub(1)).and_then(|r|usize::try_from(r).ok()).ok_or(Error::Integrity)?;
                    if n>=i||self.versions.get(n).and_then(|x|x.target.as_ref())!=v.target.as_ref(){return Err(Error::Integrity);}
                },
                (Operation::Retire,Some(_)) if v.target.is_none()&&v.rollback_of.is_none()=>{},
                _=>return Err(Error::Integrity),
            }
        }Ok(())
    }
    fn identity(&self)->Identity{Identity{owner:self.owner,library:self.library}}
    fn current(&self)->Result<&Version>{self.versions.last().ok_or(Error::Integrity)}
    fn encode(&self)->Result<Vec<u8>>{
        self.validate(&self.tag)?;let raw=serde_json::to_vec(self)?;
        if raw.len() as u64>super::RECORD_MAX{return Err(Error::Limit);}Ok(raw)
    }
}
enum Existing{Missing,Legacy(String),Versioned(Record)}
fn hash(b:&[u8])->Hash{Sha256::digest(b).into()}
fn field(h:&mut Sha256,b:&[u8]){h.update((b.len() as u64).to_le_bytes());h.update(b);}
fn read(store:&Store,tag:&str)->Result<(Existing,Hash)>{
    let path=store.tag_path(tag)?;
    super::private_dir(&store.root.join("tags"))?;
    if super::regular(&path)?.is_none(){return Ok((Existing::Missing,[0;32]));}
    let raw=super::read_record(&path)?;
    let digest=hash(&raw);
    if raw.len()==64{
        let id=String::from_utf8(raw).map_err(|_|Error::InvalidId)?;
        super::require_id(&id)?;return Ok((Existing::Legacy(id),digest));
    }
    let record:Record=serde_json::from_slice(&raw)?;
    record.validate(tag)?;
    if record.encode()?!=raw{return Err(Error::Integrity);}
    Ok((Existing::Versioned(record),digest))
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Snapshot{pub tag:String,pub revision:u64,pub current:Option<String>,pub legacy:bool,pub versions:Vec<Version>,pub fingerprint:Hash}
fn snapshot(tag:&str,e:&Existing,fingerprint:Hash)->Result<Snapshot>{
    let(revision,current,legacy,versions)=match e{
        Existing::Missing=>(0,None,false,Vec::new()),
        Existing::Legacy(id)=>(0,Some(id.clone()),true,Vec::new()),
        Existing::Versioned(r)=>{let v=r.current()?;(v.revision,v.target.clone(),false,r.versions.clone())}
    };
    Ok(Snapshot{tag:tag.into(),revision,current,legacy,versions,fingerprint})
}
pub(super) fn resolve(store:&Store,tag:&str)->Result<String>{
    let(e,d)=read(store,tag)?;
    snapshot(tag,&e,d)?.current.ok_or(Error::InvalidTag)
}
/// Protect every historical target, not merely the current head. Labels
/// are UI metadata; current aliases remain compatible with existing UI.
pub(super) fn references(store:&Store,tag:&str)->Result<(Vec<(String,String)>,Hash)>{
    let(e,d)=read(store,tag)?;
    let mut refs=Vec::new();
    match e{
        Existing::Missing=>return Err(Error::Integrity),
        Existing::Legacy(id)=>refs.push((id,tag.to_owned())),
        Existing::Versioned(r)=>{
            let current=r.current()?.revision;
            for v in r.versions{
                if let Some(id)=v.target{
                    let label=if v.revision==current{tag.to_owned()}else{format!("{tag}@{}",v.revision)};
                    refs.push((id,label));
                }
            }
        },
    }Ok((refs,d))
}
pub struct Review{
    identity:Identity,tag:String,prior:Hash,next:Record,issued:u64,expires:u64,fingerprint:Hash,
}
impl Review{
    pub fn fingerprint(&self)->Hash{self.fingerprint}
    pub fn proposed(&self)->Result<Snapshot>{
        let d=hash(&self.next.encode()?);snapshot(&self.tag,&Existing::Versioned(self.next.clone()),d)
    }
}
impl Store{
    /// Read all named versions in the private library, including retired
    /// aliases. Legacy aliases are explicitly unbound; foreign versioned
    /// identity rejects the whole projection instead of silently omitting.
    pub fn named_models(&self,identity:Identity,max:usize,authorized:bool,
        mut cancelled:impl FnMut()->bool)->Result<Vec<Snapshot>>{
        if !authorized||!identity.valid(){return Err(Error::Integrity);}
        if !(1..=32768).contains(&max){return Err(Error::Limit);}
        super::private_dir(&self.root.join("tags"))?;
        let mut out=Vec::new();
        for item in std::fs::read_dir(self.root.join("tags"))?{
            if cancelled(){return Err(Error::Cancelled);}
            if out.len()>=max{return Err(Error::Limit);}
            let item=item?;let name=item.file_name();let name=name.to_str().ok_or(Error::InvalidTag)?;
            let tag=name.strip_prefix("tag-").ok_or(Error::InvalidTag)?;
            let s=self.tag_history(identity,tag,true)?;
            if s.revision==0&&!s.legacy{return Err(Error::Integrity);}
            if let Some(id)=&s.current{self.inspect(id)?;}
            for v in &s.versions{if let Some(id)=&v.target{self.inspect(id)?;}}
            out.push(s);
        }
        if cancelled(){return Err(Error::Cancelled);}
        out.sort_by(|a,b|a.tag.cmp(&b.tag));Ok(out)
    }
    pub fn tag_history(&self,identity:Identity,tag:&str,authorized:bool)->Result<Snapshot>{
        if !authorized||!identity.valid(){return Err(Error::Integrity);}
        let(e,d)=read(self,tag)?;
        if matches!(&e,Existing::Versioned(r) if r.identity()!=identity){return Err(Error::Integrity);}
        snapshot(tag,&e,d)
    }
    /// Adopt legacy separately, never silently change its target. A retired
    /// alias is terminal (no reuse), and full history requires explicit
    /// future lifecycle work rather than eviction of rollback references.
    pub fn preview_tag_change(&self,identity:Identity,tag:&str,expected:Hash,change:Change,
        now:u64,authorized:bool)->Result<Review>{
        if !authorized||!identity.valid()||now==0{return Err(Error::Integrity);}
        let(e,prior)=read(self,tag)?;
        if prior!=expected{return Err(Error::Integrity);}
        let mut next=match &e{
            Existing::Versioned(r) if r.identity()==identity=>r.clone(),
            Existing::Versioned(_)=>return Err(Error::Integrity),
            _=>Record{schema:1,owner:identity.owner,library:identity.library,tag:tag.into(),versions:Vec::new()},
        };
        if next.versions.len()>=MAX_HISTORY{return Err(Error::Limit);}
        if let Some(v)=next.versions.last(){if now<v.observed_ms||v.target.is_none(){return Err(Error::Integrity);}}
        let(operation,target,rollback_of)=match(change,e){
            (Change::Create(id),Existing::Missing)=>(Operation::Create,Some(id),None),
            (Change::Adopt,Existing::Legacy(id))=>(Operation::Adopt,Some(id),None),
            (Change::Update(id),Existing::Versioned(_))=>(Operation::Update,Some(id),None),
            (Change::Rollback(rev),Existing::Versioned(_))=>{
                let target=next.versions.iter().find(|v|v.revision==rev).and_then(|v|v.target.clone()).ok_or(Error::Integrity)?;
                (Operation::Rollback,Some(target),Some(rev))
            },
            (Change::Retire,Existing::Versioned(_))=>(Operation::Retire,None,None),
            _=>return Err(Error::Integrity),
        };
        let revision=next.versions.len() as u64+1;
        if let Some(id)=&target{self.inspect(id)?;}
        next.versions.push(Version{revision,operation,target,rollback_of,observed_ms:now});
        let raw=next.encode()?;
        let expires=now.checked_add(REVIEW_MS).ok_or(Error::Limit)?;
        let mut h=Sha256::new();h.update(b"f17-versioned-tag-review-v1");h.update(identity.owner);h.update(identity.library);
        field(&mut h,tag.as_bytes());h.update(prior);h.update(hash(&raw));h.update(now.to_le_bytes());h.update(expires.to_le_bytes());
        Ok(Review{identity,tag:tag.into(),prior,next,issued:now,expires,fingerprint:h.finalize().into()})
    }
    /// Rehash chosen model and check all historic manifests; atomic replace
    /// under the existing Store lock. No auto-activation or destructive GC.
    /// The host owns authentication/confirmation and serializes consumers.
    pub fn apply_tag_change(&mut self,identity:Identity,review:Review,confirmed:Hash,now:u64,
        authorized:bool,mut current:impl FnMut()->Option<u64>,mut progress:impl FnMut(u64)->bool)->Result<Snapshot>{
        if !authorized||identity!=review.identity||confirmed!=review.fingerprint||now<review.issued||now>=review.expires{
            return Err(Error::Integrity);
        }
        let(_,prior)=read(self,&review.tag)?;
        if prior!=review.prior{return Err(Error::Integrity);}
        for v in &review.next.versions{if let Some(id)=&v.target{self.inspect(id)?;}}
        if let Some(id)=&review.next.current()?.target{
            let m=self.inspect(id)?;let p=self.blob(&m.blob_sha256)?;
            if super::existing(&p)?.len()!=m.bytes{return Err(Error::Integrity);}
            let(n,d)=super::copy_hash(std::fs::File::open(p)?,std::io::sink(),m.bytes,&mut progress)?;
            if n!=m.bytes||d!=m.blob_sha256{return Err(Error::Integrity);}
        }
        let raw=review.next.encode()?;
        let path=self.tag_path(&review.tag)?;
        let mut temp=NamedTempFile::new_in(self.root.join("staging"))?;
        temp.write_all(&raw)?;temp.as_file().sync_all()?;
        if !progress(0){return Err(Error::Cancelled);}
        let t=current().ok_or(Error::Integrity)?;
        if t<now||t>=review.expires||read(self,&review.tag)?.1!=prior{return Err(Error::Integrity);}
        if prior==[0;32]{super::publish(temp,&path)?;}else{
            super::existing(&path)?;
            temp.persist(&path).map_err(|e|Error::Io(e.error))?;
            #[cfg(unix)]{std::fs::File::open(self.root.join("tags"))?.sync_all()?;}
        }
        snapshot(&review.tag,&Existing::Versioned(review.next),hash(&raw))
    }
}
