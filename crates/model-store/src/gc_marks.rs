//! D28 offline CAS mark journal. Never unlinks a blob, manifest or tag.
//! A trusted host must establish authoritative refs and continuous coverage
//! (including runtime, snapshots, reservations and concurrent consumers).
use super::{Store,Error,Result,storage::{Inventory,References}};
use serde::{Deserialize,Serialize};
use sha2::{Sha256,Digest};
use std::{collections::{BTreeMap,BTreeSet},fs::{self,File},io::{Read,Write},path::Path};
use tempfile::NamedTempFile;

pub type Hash=[u8;32];
pub const GRACE_MS:u64=24*60*60*1000;
const MAX_RECORD:u64=4*1024*1024;
const MAX_MARKS:usize=32768;
const REVIEW_MS:u64=300_000;

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct Coverage{
    /// Owner and persistent CAS library identity from authenticated host.
    pub owner:Hash,pub library:Hash,
    /// Change on any lost coverage/restart without continuity evidence.
    /// Must also change if a blob could have become referenced between scans
    /// without its reference being represented in the current snapshot.
    pub epoch:Hash,
    pub continuous:bool,
}
impl Coverage{
    fn valid(&self)->bool{self.owner!=[0;32]&&self.library!=[0;32]&&self.epoch!=[0;32]}
}
#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Mark{bytes:u64,first_ms:u64,last_ms:u64}
#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Ledger{
    schema:u32,owner:Hash,library:Hash,epoch:Hash,revision:u64,
    observed:u64,refs_revision:u64,inventory:Hash,refs:Hash,
    continuous:bool,marks:BTreeMap<String,Mark>,
}
impl Ledger{
    fn validate(&self)->Result<()>{
        if self.schema!=1||self.owner==[0;32]||self.library==[0;32]||self.epoch==[0;32]||self.revision==0
            ||self.refs_revision==0||self.inventory==[0;32]||self.refs==[0;32]||self.marks.len()>MAX_MARKS
            ||(!self.continuous&&!self.marks.is_empty()){return Err(Error::Integrity);}
        for(id,m)in &self.marks{
            super::require_id(id)?;
            if m.bytes==0||m.first_ms>m.last_ms||m.last_ms!=self.observed{return Err(Error::Integrity);}
        }Ok(())
    }
    fn bytes(&self)->Result<Vec<u8>>{
        self.validate()?;let bytes=serde_json::to_vec(self)?;
        if bytes.len() as u64>MAX_RECORD{return Err(Error::Limit);}Ok(bytes)
    }
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct MarkedBlob{pub id:String,pub bytes:u64,pub first_unreferenced_ms:u64,pub eligible_after_ms:u64}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Snapshot{
    pub revision:u64,pub observed_ms:u64,pub coverage_epoch:Hash,pub complete:bool,
    pub marks:Vec<MarkedBlob>,pub fingerprint:Hash,
}
fn hash(b:&[u8])->Hash{Sha256::digest(b).into()}
fn field(h:&mut Sha256,b:&[u8]){h.update((b.len() as u64).to_le_bytes());h.update(b);}
fn ref_hash(refs:&References,coverage:&Coverage,inventory:&Inventory)->Result<Hash>{
    if !coverage.valid()||refs.owner!=coverage.owner||refs.revision==0{return Err(Error::Integrity);}
    if refs.manifest_pins.len()>MAX_MARKS||refs.blob_pins.len()>MAX_MARKS{return Err(Error::Limit);}
    let mp:BTreeSet<_>=refs.manifest_pins.iter().collect();let bp:BTreeSet<_>=refs.blob_pins.iter().collect();
    if mp.len()!=refs.manifest_pins.len()||bp.len()!=refs.blob_pins.len(){return Err(Error::Integrity);}
    let manifests:BTreeSet<_>=inventory.manifests().map(|m|m.id.as_str()).collect();
    let blobs:BTreeSet<_>=inventory.blobs().map(|b|b.id.as_str()).collect();
    if mp.iter().any(|id|!manifests.contains(id.as_str()))||bp.iter().any(|id|!blobs.contains(id.as_str())){return Err(Error::Integrity);}
    let mut h=Sha256::new();h.update(b"f17-gc-refs-v1");h.update(coverage.owner);h.update(coverage.library);
    h.update(coverage.epoch);h.update(refs.revision.to_le_bytes());h.update([u8::from(refs.complete),u8::from(coverage.continuous)]);
    for ids in [&mp,&bp]{h.update((ids.len() as u64).to_le_bytes());for id in ids{field(&mut h,id.as_bytes());}}
    Ok(h.finalize().into())
}
fn load(root:&Path)->Result<Option<Ledger>>{
    match fs::symlink_metadata(root){
        Ok(_)=>super::private_dir(root)?,
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Ok(None),
        Err(e)=>return Err(e.into()),
    }
    let path=root.join("marks.json");
    for item in fs::read_dir(root)?{
        if item?.file_name().to_str()!=Some("marks.json"){return Err(Error::Integrity);}
    }
    let Some(meta)=super::regular(&path)?else{return Ok(None);};
    if meta.len()>MAX_RECORD{return Err(Error::Limit);}
    let mut bytes=Vec::new();File::open(&path)?.take(MAX_RECORD+1).read_to_end(&mut bytes)?;
    if bytes.len() as u64>MAX_RECORD{return Err(Error::Limit);}
    let l:Ledger=serde_json::from_slice(&bytes)?;
    if l.bytes()?!=bytes{return Err(Error::Integrity);}Ok(Some(l))
}
fn save(root:&Path,ledger:&Ledger,create:bool)->Result<()>{
    let bytes=ledger.bytes()?;super::ensure_dir(root)?;
    // Temp on the destination volume; if a crash leaves unknown files,
    // load refuses to continue until the trusted host reconciles them.
    let mut f=NamedTempFile::new_in(root)?;f.write_all(&bytes)?;f.as_file().sync_all()?;
    let path=root.join("marks.json");
    if create{super::publish(f,&path)?;}else{
        super::existing(&path)?;
        f.persist(&path).map_err(|e|Error::Io(e.error))?;
        #[cfg(unix)]{File::open(root)?.sync_all()?;}
    }Ok(())
}
fn snapshot(l:&Ledger)->Result<Snapshot>{
    let mut marks=Vec::new();
    for(id,m)in &l.marks{
        marks.push(MarkedBlob{id:id.clone(),bytes:m.bytes,first_unreferenced_ms:m.first_ms,
            eligible_after_ms:m.first_ms.checked_add(GRACE_MS).ok_or(Error::Limit)?});
    }
    Ok(Snapshot{revision:l.revision,observed_ms:l.observed,coverage_epoch:l.epoch,complete:l.continuous,
        marks,fingerprint:hash(&l.bytes()?)})
}
fn identity(l:&Ledger,c:&Coverage)->Result<()>{
    if !c.valid()||l.owner!=c.owner||l.library!=c.library{return Err(Error::Integrity);}Ok(())
}
impl Store{
    /// Reopen existing journal read-only. Missing journal does not prove
    /// absence of prior marks; host must bind library identity durably.
    pub fn gc_marks(&self,coverage:&Coverage)->Result<Option<Snapshot>>{
        if !coverage.valid(){return Err(Error::Integrity);}
        load(&self.root.join("gc"))?.map(|l|{identity(&l,coverage)?;snapshot(&l)}).transpose()
    }
    /// Observe all currently orphaned blobs, not manifests. Any known pin,
    /// manifest, incomplete refs or coverage epoch loss restarts grace.
    /// Expected revision is CAS under the existing cooperating writer lock.
    /// No background schedule or filesystem deletion.
    pub fn observe_gc(&mut self,coverage:&Coverage,refs:&References,expected:u64,now:u64,
        max:usize,host_authorized:bool,mut cancelled:impl FnMut()->bool)->Result<Snapshot>{
        if !host_authorized||!coverage.valid()||now==0{return Err(Error::Integrity);}
        let root=self.root.join("gc");
        let prior=load(&root)?;
        if prior.as_ref().map_or(0,|l|l.revision)!=expected{return Err(Error::Integrity);}
        if let Some(l)=&prior{
            identity(l,coverage)?;
            if now<l.observed||refs.revision<l.refs_revision{return Err(Error::Integrity);}
        }
        let inventory=self.storage_inventory(max,&mut cancelled)?;
        let refs_hash=ref_hash(refs,coverage,&inventory)?;
        if let Some(l)=&prior{
            // Same ref revision must be immutable within its coverage epoch.
            if l.epoch==coverage.epoch&&l.continuous==(coverage.continuous&&refs.complete)
                &&refs.revision==l.refs_revision&&refs_hash!=l.refs{return Err(Error::Integrity);}
        }
        let complete=coverage.continuous&&refs.complete;
        let reuse=prior.as_ref().filter(|l|complete&&l.continuous&&l.epoch==coverage.epoch);
        let pins:BTreeSet<_>=refs.blob_pins.iter().collect();
        let mut marks=BTreeMap::new();
        if complete{
            for b in inventory.blobs(){
                if cancelled(){return Err(Error::Cancelled);}
                if b.manifests.is_empty()&&!pins.contains(&b.id){
                    let first=reuse.and_then(|l|l.marks.get(&b.id)).filter(|m|m.bytes==b.bytes).map_or(now,|m|m.first_ms);
                    first.checked_add(GRACE_MS).ok_or(Error::Limit)?;
                    marks.insert(b.id.clone(),Mark{bytes:b.bytes,first_ms:first,last_ms:now});
                }
            }
        }
        let ledger=Ledger{schema:1,owner:coverage.owner,library:coverage.library,epoch:coverage.epoch,
            revision:expected.checked_add(1).ok_or(Error::Limit)?,observed:now,refs_revision:refs.revision,
            inventory:inventory.fingerprint(),refs:refs_hash,continuous:complete,marks};
        let result=snapshot(&ledger)?;
        if cancelled(){return Err(Error::Cancelled);}
        save(&root,&ledger,prior.is_none())?;Ok(result)
    }
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub enum Blocker{Grace,Referenced,Pin,Unmarked,Missing}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Candidate{pub id:String,pub bytes:u64,pub blockers:Vec<Blocker>}
pub struct SweepPreview{
    ledger:Hash,inventory:Hash,refs:Hash,owner:Hash,library:Hash,epoch:Hash,
    issued:u64,expires:u64,selected:Vec<String>,candidates:Vec<Candidate>,fingerprint:Hash,possible:u64,
}
impl SweepPreview{
    pub fn candidates(&self)->&[Candidate]{&self.candidates}
    pub fn possible_bytes(&self)->u64{self.possible}
    pub fn fingerprint(&self)->Hash{self.fingerprint}
    pub fn expires_ms(&self)->u64{self.expires}
}
impl Store{
    /// Dry run only. Explicit IDs, immutable ledger revision, full live
    /// inventory and references. No sweep token that can delete anything.
    pub fn preview_sweep(&self,coverage:&Coverage,refs:&References,expected:Hash,selected:&[String],now:u64,
        max:usize,mut cancelled:impl FnMut()->bool)->Result<SweepPreview>{
        if !coverage.valid()||!coverage.continuous||!refs.complete||selected.is_empty()||selected.len()>MAX_MARKS{
            return Err(Error::Integrity);
        }
        let l=load(&self.root.join("gc"))?.ok_or(Error::Integrity)?;
        identity(&l,coverage)?;
        if !l.continuous||l.epoch!=coverage.epoch||now<l.observed||refs.revision<l.refs_revision||hash(&l.bytes()?)!=expected{
            return Err(Error::Integrity);
        }
        let inventory=self.storage_inventory(max,&mut cancelled)?;
        let refs_digest=ref_hash(refs,coverage,&inventory)?;
        if refs.revision==l.refs_revision&&refs_digest!=l.refs{return Err(Error::Integrity);}
        let ids:BTreeSet<_>=selected.iter().cloned().collect();
        if ids.len()!=selected.len(){return Err(Error::Integrity);}
        let blobs:BTreeMap<_,_>=inventory.blobs().map(|b|(b.id.as_str(),b)).collect();
        let pins:BTreeSet<_>=refs.blob_pins.iter().collect();
        let mut possible=0u64;let mut candidates=Vec::new();
        for id in &ids{
            if cancelled(){return Err(Error::Cancelled);}
            super::require_id(id)?;
            let mut blockers=Vec::new();
            let bytes=if let Some(b)=blobs.get(id.as_str()){
                if !b.manifests.is_empty(){blockers.push(Blocker::Referenced);}
                if pins.contains(id){blockers.push(Blocker::Pin);}
                match l.marks.get(id){
                    Some(m) if m.bytes==b.bytes=>{
                        if now<m.first_ms.checked_add(GRACE_MS).ok_or(Error::Limit)?{blockers.push(Blocker::Grace);}
                    },
                    _=>blockers.push(Blocker::Unmarked),
                }b.bytes
            }else{blockers.push(Blocker::Missing);0};
            if blockers.is_empty(){possible=possible.checked_add(bytes).ok_or(Error::Limit)?;}
            candidates.push(Candidate{id:id.clone(),bytes,blockers});
        }
        let expires=now.checked_add(REVIEW_MS).ok_or(Error::Limit)?;
        let mut h=Sha256::new();h.update(b"f17-gc-sweep-review-v1");h.update(expected);h.update(inventory.fingerprint());h.update(refs_digest);
        h.update(coverage.owner);h.update(coverage.library);h.update(coverage.epoch);h.update(now.to_le_bytes());h.update(expires.to_le_bytes());
        for id in &ids{field(&mut h,id.as_bytes());}
        Ok(SweepPreview{ledger:expected,inventory:inventory.fingerprint(),refs:refs_digest,owner:coverage.owner,library:coverage.library,
            epoch:coverage.epoch,issued:now,expires,selected:ids.into_iter().collect(),candidates,fingerprint:h.finalize().into(),possible})
    }
    /// Recheck reviewed candidate list against current authoritative refs and
    /// complete store inventory. Returns bytes only; deliberately no unlink.
    pub fn revalidate_sweep(&self,coverage:&Coverage,refs:&References,preview:&SweepPreview,reviewed:Hash,
        now:u64,max:usize,host_authorized:bool,cancelled:impl FnMut()->bool)->Result<u64>{
        if !host_authorized||reviewed!=preview.fingerprint||coverage.owner!=preview.owner||coverage.library!=preview.library
            ||coverage.epoch!=preview.epoch||now<preview.issued||now>=preview.expires{return Err(Error::Integrity);}
        let fresh=self.preview_sweep(coverage,refs,preview.ledger,&preview.selected,now,max,cancelled)?;
        if fresh.inventory!=preview.inventory||fresh.refs!=preview.refs||fresh.candidates!=preview.candidates||fresh.possible!=preview.possible
            ||fresh.candidates.iter().any(|c|!c.blockers.is_empty()){return Err(Error::Integrity);}
        Ok(fresh.possible)
    }
}
