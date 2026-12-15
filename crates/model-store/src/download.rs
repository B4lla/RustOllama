//! F03/F17 bounded resumable model acquisition in the existing private CAS.
//! One cooperating Store writer; no runtime activation or destructive blob GC.
//! Trusted host authenticates the owner, catalog provenance and approvals.
use super::{Store,Limits,Imported,marketplace::{Entry,Hash},Error as StoreError};
use serde::{Deserialize,Serialize};
use sha2::{Sha256,Digest};
use std::{fs::{self,File,OpenOptions},io::{Read,Write,Seek,SeekFrom,BufReader},path::{Path,PathBuf}};
use tempfile::NamedTempFile;
pub mod offline;
pub const MAX_RANGE:u64=8*1024*1024;
const MAX_JOBS:usize=64;
#[derive(Debug)]
pub enum Error{Invalid,Denied,Stale,Integrity,Capacity,Incomplete,Cancelled,Io(std::io::Error),Store(StoreError)}
impl From<std::io::Error> for Error{fn from(e:std::io::Error)->Self{Self::Io(e)}}
impl From<StoreError> for Error{fn from(e:StoreError)->Self{Self::Store(e)}}
type Result<T>=std::result::Result<T,Error>;
fn hex(h:Hash)->String{h.iter().map(|b|format!("{b:02x}")).collect::<Vec<_>>().join("")}
fn hash(b:&[u8])->Hash{Sha256::digest(b).into()}
fn field(h:&mut Sha256,b:&[u8]){h.update((b.len() as u64).to_le_bytes());h.update(b);}
pub(crate) fn etag_valid(s:&str)->bool{
    s.len()>=2&&s.len()<=256&&s.starts_with('"')&&s.ends_with('"')&&s[1..s.len()-1].bytes().all(|b|b==0x21||(0x23..=0x7e).contains(&b))
}
/// Exact fresh catalog entry, direct HTTPS artifact and reviewed provenance.
/// No credentials, query strings, redirect endpoints or mutable URL aliases
/// are inferred from the catalog homepage.
pub struct Spec{owner:Hash,entry:Entry,entry_digest:Hash,url:String,id:String,upstream_window:Option<(u64,u64)>}
impl Spec{
    pub(crate) fn new(owner:Hash,entry:Entry,entry_digest:Hash,url:&str,provenance:Hash,confirmed:bool)->Result<Self>{
        if !confirmed||owner==[0;32]||provenance==[0;32]||entry_digest==[0;32]{return Err(Error::Denied);}
        if !super::marketplace::url(url)||!url.strip_prefix("https://").is_some_and(|s|s.split_once('/').is_some_and(|(_,p)|!p.is_empty())){return Err(Error::Invalid);}
        let mut h=Sha256::new();h.update(b"f17-model-download-v1");h.update(owner);h.update(entry_digest);h.update(provenance);field(&mut h,url.as_bytes());
        Ok(Self{owner,entry,entry_digest,url:url.to_owned(),id:hex(h.finalize().into()),upstream_window:None})
    }
    pub(crate) fn new_upstream(owner:Hash,entry:Entry,entry_digest:Hash,url:&str,provenance:Hash,issued:u64,expires:u64)->Result<Self>{
        if issued>=expires{return Err(Error::Denied);}
        // Only the internally derived Ollama digest path admits a colon.
        // Never allow arbitrary colon, query or mutable alias.
        let normalized=if let Some((prefix,digest))=url.rsplit_once("/blobs/sha256:"){
            if !prefix.starts_with("https://registry.ollama.ai/v2/")||digest!=entry.blob_sha256{return Err(Error::Invalid);}
            format!("{prefix}/blobs/sha256-{digest}")
        }else{
            if !url.starts_with("https://huggingface.co/"){return Err(Error::Invalid);}url.to_owned()
        };
        let mut spec=Self::new(owner,entry,entry_digest,&normalized,provenance,true)?;
        let mut h=Sha256::new();h.update(b"f17-upstream-job-v1");field(&mut h,spec.id.as_bytes());field(&mut h,url.as_bytes());
        spec.id=hex(h.finalize().into());spec.url=url.to_owned();spec.upstream_window=Some((issued,expires));Ok(spec)
    }
    pub fn id(&self)->&str{&self.id}
    pub fn bytes(&self)->u64{self.entry.bytes}
    pub fn owner(&self)->Hash{self.owner}
    pub fn entry_digest(&self)->Hash{self.entry_digest}
    pub(crate) fn upstream_window(&self)->Option<(u64,u64)>{self.upstream_window}
    /// Narrow an already reviewed upstream Spec to an outer consent
    /// deadline. Cannot extend the lease or change the durable job ID.
    pub fn restrict_upstream_until(mut self,deadline:u64)->Result<Self>{
        let(i,e)=self.upstream_window.ok_or(Error::Denied)?;
        let expires=e.min(deadline);
        if expires<=i{return Err(Error::Denied);}
        self.upstream_window=Some((i,expires));Ok(self)
    }
}
#[derive(Debug,Clone,Copy)]
pub struct Budget{pub reserved_bytes:u64,pub jobs:usize,pub chunk_bytes:u64}
impl Budget{fn valid(self)->bool{self.reserved_bytes>0&&(1..=MAX_JOBS).contains(&self.jobs)&&(1..=MAX_RANGE).contains(&self.chunk_bytes)}}
#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Checkpoint{version:u32,id:String,owner:Hash,total:u64,received:u64,prefix:Hash,etag:Option<String>,#[serde(default)] generation:u64,#[serde(default)] paused:bool,#[serde(default)] retry:Option<super::download_retry::Snapshot>}
impl Checkpoint{
    fn valid(&self)->bool{self.version==1&&super::id_valid(&self.id)&&self.owner!=[0;32]&&self.total>0&&self.received<=self.total
        &&(!self.paused||self.received<self.total)
        &&super::download_retry::Gate::restore(Progress{received:self.received,total:self.total,checkpoint:self.prefix},self.retry.as_ref()).is_ok()
        &&if self.received==0{self.etag.is_none()&&self.prefix==hash(b"")}else{self.etag.as_deref().is_some_and(etag_valid)}}
}
fn read_checkpoint(dir:&Path)->Result<Checkpoint>{
    let c:Checkpoint=serde_json::from_slice(&super::read_record(&dir.join("checkpoint"))?).map_err(|_|Error::Integrity)?;
    if !c.valid()||dir.file_name().and_then(|s|s.to_str())!=Some(c.id.as_str()){return Err(Error::Integrity);}Ok(c)
}
fn save(dir:&Path,c:&Checkpoint,create:bool)->Result<()>{
    let mut f=NamedTempFile::new_in(dir)?;
    f.write_all(&serde_json::to_vec(c).map_err(|_|Error::Integrity)?)?;
    f.as_file().sync_all()?;
    if create{super::publish(f,&dir.join("checkpoint"))?;}else{
        let _=super::existing(&dir.join("checkpoint"))?;
        f.persist(dir.join("checkpoint")).map_err(|e|Error::Io(e.error))?;
        #[cfg(unix)]{File::open(dir)?.sync_all()?;}
    }Ok(())
}
fn reserve(root:&Path,owner:Hash,spec:&Spec,b:Budget)->Result<()>{
    let mut total=0u64;let mut jobs=0usize;let mut exists=false;
    for item in fs::read_dir(root)?{
        let item=item?;jobs+=1;if jobs>b.jobs{return Err(Error::Capacity);}
        super::private_dir(&item.path())?;
        let c=read_checkpoint(&item.path())?;
        if c.owner!=owner{return Err(Error::Denied);}
        if c.id==spec.id{exists=true;if c.total!=spec.bytes(){return Err(Error::Stale);}}
        if let Some(m)=super::regular(&item.path().join("part"))?{
            if m.len()>c.total||m.len()<c.received{return Err(Error::Integrity);}
        }else if c.received!=0{return Err(Error::Integrity);}
        total=total.checked_add(c.total).ok_or(Error::Capacity)?;
    }
    if !exists{jobs+=1;total=total.checked_add(spec.bytes()).ok_or(Error::Capacity)?;}
    if jobs>b.jobs||total>b.reserved_bytes{return Err(Error::Capacity);}Ok(())
}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Progress{pub received:u64,pub total:u64,pub checkpoint:Hash}
/// Exact range request; ETag is private to the adapter and never logged.
pub struct Range{job:String,url:String,owner:Hash,start:u64,end:u64,total:u64,etag:Option<String>,checkpoint:Hash,upstream_window:Option<(u64,u64)>,generation:u64}
impl Range{
    pub fn url(&self)->&str{&self.url}
    pub fn start(&self)->u64{self.start}
    pub fn end(&self)->u64{self.end}
    pub fn bytes(&self)->u64{self.end-self.start+1}
    #[cfg(feature="download-http-lab")]
    pub(crate) fn total(&self)->u64{self.total}
    #[cfg(feature="download-http-lab")]
    pub(crate) fn is_upstream(&self)->bool{self.upstream_window.is_some()}
    #[cfg(feature="download-http-lab")]
    pub(crate) fn upstream_live(&self,now:u64)->bool{self.upstream_window.is_some_and(|(i,e)|i<=now&&now<e)}
    pub fn fingerprint(&self)->Hash{
        let mut h=Sha256::new();h.update(b"f17-model-range-v1");field(&mut h,self.job.as_bytes());h.update(self.owner);
        field(&mut h,self.url.as_bytes());h.update(self.start.to_le_bytes());h.update(self.end.to_le_bytes());h.update(self.total.to_le_bytes());
        h.update(self.checkpoint);h.update(self.generation.to_le_bytes());if let Some((i,e))=self.upstream_window{h.update([1]);h.update(i.to_le_bytes());h.update(e.to_le_bytes());}else{h.update([0]);}if let Some(e)=&self.etag{h.update(hash(e.as_bytes()));}h.finalize().into()
    }
    pub(crate) fn etag(&self)->Option<&str>{self.etag.as_deref()}
}
pub struct Session<'a>{store:&'a mut Store,spec:Spec,dir:PathBuf,c:Checkpoint,hasher:Sha256,budget:Budget,failed:bool,quota:Option<super::volume_quota::Policy>,retry:super::download_retry::Gate}
impl<'a> Session<'a>{
    /// Explicit resume under the existing exclusive Store lock. Rehash
    /// checkpointed prefix once; truncate only uncommitted crash tail.
    pub fn open(store:&'a mut Store,spec:Spec,budget:Budget,confirmed:bool,progress:impl FnMut(u64)->bool)->Result<Self>{
        if spec.upstream_window.is_some(){return Err(Error::Denied);}
        Self::open_inner(store,spec,budget,confirmed,progress)
    }
    fn open_inner(store:&'a mut Store,spec:Spec,budget:Budget,confirmed:bool,mut progress:impl FnMut(u64)->bool)->Result<Self>{
        if !confirmed{return Err(Error::Denied);}
        if !budget.valid()||spec.bytes()>budget.reserved_bytes{return Err(Error::Capacity);}
        if !progress(0){return Err(Error::Cancelled);}
        let root=store.root.join("downloads");super::ensure_dir(&root)?;
        reserve(&root,spec.owner,&spec,budget)?;
        let dir=root.join(&spec.id);
        let present=match fs::symlink_metadata(&dir){Ok(_)=>{super::private_dir(&dir)?;true},Err(e) if e.kind()==std::io::ErrorKind::NotFound=>false,Err(e)=>return Err(e.into())};
        let mut c=if present{read_checkpoint(&dir)?}else{
            if !progress(0){return Err(Error::Cancelled);}
            super::ensure_dir(&dir)?;
            let c=Checkpoint{version:1,id:spec.id.clone(),owner:spec.owner,total:spec.bytes(),received:0,prefix:hash(b""),etag:None,generation:0,paused:false,retry:None};
            save(&dir,&c,true)?;c
        };
        if c.owner!=spec.owner||c.total!=spec.bytes(){return Err(Error::Denied);}
        for item in fs::read_dir(&dir)?{let item=item?;if !matches!(item.file_name().to_str(),Some("part"|"checkpoint")){return Err(Error::Integrity);}super::existing(&item.path())?;}
        let path=dir.join("part");
        let mut options=OpenOptions::new();options.read(true).write(true);
        if super::regular(&path)?.is_none(){if c.received!=0{return Err(Error::Integrity);}options.create_new(true);}
        #[cfg(unix)]{use std::os::unix::fs::OpenOptionsExt;options.mode(0o600);}
        let mut file=options.open(&path)?;
        let size=file.metadata()?.len();
        if size<c.received||size>c.total{return Err(Error::Integrity);}
        let mut hasher=Sha256::new();let mut left=c.received;let mut buffer=[0;65536];
        if !progress(0){return Err(Error::Cancelled);}
        while left>0{
            let n=left.min(buffer.len() as u64) as usize;file.read_exact(&mut buffer[..n])?;
            hasher.update(&buffer[..n]);left-=n as u64;if !progress(c.received-left){return Err(Error::Cancelled);}
        }
        let prefix:Hash=hasher.clone().finalize().into();
        if prefix!=c.prefix{return Err(Error::Integrity);}
        if !progress(c.received){return Err(Error::Cancelled);}
        if size>c.received{file.set_len(c.received)?;file.sync_all()?;}
        #[cfg(unix)]{File::open(&dir)?.sync_all()?;}
        let retry=super::download_retry::Gate::restore(Progress{received:c.received,total:c.total,checkpoint:c.prefix},c.retry.as_ref()).map_err(|_|Error::Integrity)?;
        let normalized=retry.snapshot();
        if normalized!=c.retry{c.retry=normalized;save(&dir,&c,false)?;}
        Ok(Self{store,spec,dir,c,hasher,budget,failed:false,quota:None,retry})
    }
    /// Product candidate: reserve the outstanding partial and second
    /// staging copy before any checkpoint or payload write. Revalidate
    /// volume admission at each append and install.
    pub fn open_with_quota(store:&'a mut Store,spec:Spec,budget:Budget,quota:super::volume_quota::Policy,
        confirmed:bool,progress:impl FnMut(u64)->bool)->Result<Self>{
        if spec.upstream_window.is_some(){return Err(Error::Denied);}
        Self::open_quota_inner(store,spec,budget,quota,confirmed,progress)
    }
    /// Upstream jobs always need a live review and volume quota.
    pub fn open_upstream(store:&'a mut Store,spec:Spec,budget:Budget,quota:super::volume_quota::Policy,
        now:u64,confirmed:bool,progress:impl FnMut(u64)->bool)->Result<Self>{
        if !spec.upstream_window.is_some_and(|(i,e)|i<=now&&now<e){return Err(Error::Denied);}
        Self::open_quota_inner(store,spec,budget,quota,confirmed,progress)
    }
    fn open_quota_inner(store:&'a mut Store,spec:Spec,budget:Budget,quota:super::volume_quota::Policy,
        confirmed:bool,progress:impl FnMut(u64)->bool)->Result<Self>{
        if !confirmed{return Err(Error::Denied);}
        if !budget.valid()||spec.bytes()>budget.reserved_bytes{return Err(Error::Capacity);}
        let root=store.root.join("downloads");let dir=root.join(&spec.id);
        let existing=match fs::symlink_metadata(&root){
            Ok(_)=>{
                super::private_dir(&root)?;
                match fs::symlink_metadata(&dir){
                    Ok(_)=>{
                        super::private_dir(&dir)?;let c=read_checkpoint(&dir)?;
                        if c.owner!=spec.owner||c.total!=spec.bytes(){return Err(Error::Denied);}true
                    },
                    Err(e) if e.kind()==std::io::ErrorKind::NotFound=>false,
                    Err(e)=>return Err(e.into()),
                }
            },
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>false,
            Err(e)=>return Err(e.into()),
        };
        store.require_volume(quota,super::volume_quota::Demand{
            additional_reservation:if existing{0}else{spec.bytes()},staging_copy:spec.bytes()})?;
        let mut session=Self::open_inner(store,spec,budget,confirmed,progress)?;
        session.quota=Some(quota);Ok(session)
    }
    fn check_quota(&self)->Result<()>{
        if let Some(policy)=self.quota{
            self.store.require_volume(policy,super::volume_quota::Demand{additional_reservation:0,staging_copy:self.c.total})?;
        }Ok(())
    }
    /// Replace the review only for this exact stable job, never its
    /// checkpoint or origin. Outstanding ranges become stale by window.
    pub fn renew_upstream(&mut self,spec:Spec,now:u64,confirmed:bool)->Result<()>{
        if !confirmed||self.failed||self.quota.is_none()||matches!(self.retry.state(),super::download_retry::State::InFlight{..}){return Err(Error::Denied);}
        let(i,e)=spec.upstream_window.ok_or(Error::Denied)?;
        let(old_i,old_e)=self.spec.upstream_window.ok_or(Error::Denied)?;
        if i<old_i||e<=old_e||now<i||now>=e||spec.id!=self.spec.id||spec.owner!=self.spec.owner
            ||spec.entry_digest!=self.spec.entry_digest||spec.url!=self.spec.url||spec.entry!=self.spec.entry{
            return Err(Error::Stale);
        }
        self.check_quota()?;self.spec=spec;Ok(())
    }
    pub fn owner(&self)->Hash{self.spec.owner}
    pub fn retry_state(&self)->super::download_retry::State{self.retry.state()}
    pub fn is_paused(&self)->bool{self.c.paused}
    /// Pause/resume at an exact checkpoint between attempts. The generation
    /// changes even when no bytes change, invalidating earlier range reviews.
    /// Resume preserves the retry budget and does not authorize network I/O.
    pub fn set_paused(&mut self,expected:Progress,generation:u64,paused:bool,confirmed:bool)->Result<Progress>{
        if !confirmed{return Err(Error::Denied);}
        if self.failed||self.c.received==self.c.total||self.c.paused==paused
            ||self.c.generation!=generation||self.progress()!=expected
            ||matches!(self.retry.state(),super::download_retry::State::InFlight{..})
            ||read_checkpoint(&self.dir)?!=self.c{return Err(Error::Stale);}
        if !paused{
            if matches!(self.retry.state(),super::download_retry::State::Cancelled{..}){return Err(Error::Denied);}
            self.check_quota()?;
        }
        let next=Checkpoint{paused,generation:generation.checked_add(1).ok_or(Error::Capacity)?,..self.c.clone()};
        self.replace_checkpoint(next)?;Ok(self.progress())
    }
    /// Explicit resume of a known pre-append cancellation, without losing
    /// verified prefix or granting new network authority.
    pub fn resume_cancelled(&mut self,expected:Progress,generation:u64,now:u64,confirmed:bool)->Result<Progress>{
        if !confirmed||!self.c.paused||self.failed||self.progress()!=expected||self.c.generation!=generation
            ||!self.spec.upstream_window.is_some_and(|(i,e)|i<=now&&now<e){return Err(Error::Denied);}
        self.check_quota()?;
        let generation=generation.checked_add(1).ok_or(Error::Capacity)?;
        self.retry.resume_cancelled(now).map_err(|_|Error::Stale)?;
        let next=Checkpoint{paused:false,generation,retry:self.retry.snapshot(),..self.c.clone()};
        self.replace_checkpoint(next)?;Ok(self.progress())
    }
    /// Claim one existing job in a new generation under the Store lock.
    pub(crate) fn fence_dispatch(&mut self)->Result<()>{
        let generation=self.c.generation.checked_add(1).ok_or(Error::Capacity)?;
        self.replace_checkpoint(Checkpoint{generation,..self.c.clone()})
    }
    fn replace_checkpoint(&mut self,next:Checkpoint)->Result<()>{
        if self.failed{return Err(Error::Stale);}
        if read_checkpoint(&self.dir)?!=self.c{self.failed=true;return Err(Error::Stale);}
        if let Err(e)=save(&self.dir,&next,false){self.failed=true;return Err(e);}
        self.c=next;Ok(())
    }
    #[cfg(feature="download-http-lab")]
    fn persist_retry(&mut self)->Result<()>{
        let next=Checkpoint{retry:self.retry.snapshot(),..self.c.clone()};
        self.replace_checkpoint(next)
    }
    #[cfg(feature="download-http-lab")]
    pub(crate) fn begin_attempt(&mut self,r:&Range,now:u64,nonce:Hash)->Result<super::download_retry::Attempt>{
        self.preflight_upstream(r,now)?;
        let p=self.progress();let a=self.retry.begin(p,now,nonce).map_err(|_|Error::Stale)?;
        self.persist_retry()?;Ok(a)
    }
    #[cfg(feature="download-http-lab")]
    pub(crate) fn check_attempt(&self,a:super::download_retry::Attempt,now:u64)->Result<()>{
        self.retry.check(a,self.progress(),now).map_err(|_|Error::Stale)
    }
    #[cfg(feature="download-http-lab")]
    pub(crate) fn fail_attempt(&mut self,a:super::download_retry::Attempt,now:u64,f:super::download_retry::Failure)->Result<()>{
        let p=self.progress();self.retry.fail(a,p,now,f).map_err(|_|Error::Stale)?;self.persist_retry()
    }
    #[cfg(feature="download-http-lab")]
    pub(crate) fn cancel_attempt(&mut self,a:super::download_retry::Attempt,now:u64)->Result<()>{
        if self.failed{return Err(Error::Stale);}
        let generation=self.c.generation.checked_add(1).ok_or(Error::Capacity)?;
        let p=self.progress();self.retry.cancel(a,p,now).map_err(|_|Error::Stale)?;
        let next=Checkpoint{paused:true,generation,retry:self.retry.snapshot(),..self.c.clone()};
        self.replace_checkpoint(next)
    }
    #[cfg(feature="download-http-lab")]
    pub(crate) fn commit_attempt(&mut self,a:super::download_retry::Attempt,before:Progress,now:u64)->Result<()>{
        let after=self.progress();self.retry.committed(a,before,after,now).map_err(|_|Error::Stale)
    }
    #[cfg(feature="download-http-lab")]
    pub(crate) fn preflight_upstream(&self,r:&Range,now:u64)->Result<()>{
        self.validate_range(r)?;
        if !r.upstream_live(now)||self.quota.is_none(){return Err(Error::Denied);}
        self.check_quota()
    }
    pub fn checkpoint_generation(&self)->u64{self.c.generation}
    pub fn progress(&self)->Progress{Progress{received:self.c.received,total:self.c.total,checkpoint:self.c.prefix}}
    pub fn next(&self)->Result<Range>{
        if self.failed||self.c.received==self.c.total{return Err(Error::Incomplete);}
        if self.c.paused||matches!(self.retry.state(),super::download_retry::State::Stopped|super::download_retry::State::Cancelled{..}){return Err(Error::Denied);}
        let n=(self.c.total-self.c.received).min(self.budget.chunk_bytes);
        Ok(Range{job:self.spec.id.clone(),url:self.spec.url.clone(),owner:self.spec.owner,start:self.c.received,end:self.c.received+n-1,total:self.c.total,
            etag:self.c.etag.clone(),checkpoint:self.c.prefix,upstream_window:self.spec.upstream_window,generation:self.c.generation})
    }
    pub fn validate_range(&self,r:&Range)->Result<()>{if r.fingerprint()!=self.next()?.fingerprint(){return Err(Error::Stale);}Ok(())}
    /// Strict single-part 206 response with exact Content-Range and strong
    /// ETag. No append on 200, changed representation, truncation or replay.
    pub fn append(&mut self,r:Range,status:u16,content_range:&str,etag:&str,body:&[u8],transport_verified:bool,confirmed:bool)->Result<Progress>{
        if self.spec.upstream_window.is_some(){return Err(Error::Denied);}
        self.append_inner(r,status,content_range,etag,body,transport_verified,confirmed)
    }
    #[cfg(feature="download-http-lab")]
    pub(crate) fn append_upstream(&mut self,r:Range,content_range:&str,etag:&str,body:&[u8],now:u64)->Result<Progress>{
        self.preflight_upstream(&r,now)?;
        self.append_inner(r,206,content_range,etag,body,true,true)
    }
    fn append_inner(&mut self,r:Range,status:u16,content_range:&str,etag:&str,body:&[u8],transport_verified:bool,confirmed:bool)->Result<Progress>{
        if !transport_verified||!confirmed{return Err(Error::Denied);}
        self.validate_range(&r)?;
        if status!=206||content_range!=format!("bytes {}-{}/{}",r.start,r.end,r.total)||!etag_valid(etag)
            ||r.etag.as_deref().is_some_and(|e|e!=etag)||body.len() as u64!=r.bytes(){return Err(Error::Integrity);}
        self.check_quota()?;
        if fs2::available_space(&self.dir)?<r.bytes(){return Err(Error::Capacity);}
        let result=(||{
            let path=self.dir.join("part");if super::existing(&path)?.len()!=self.c.received{return Err(Error::Integrity);}
            let mut f=OpenOptions::new().append(true).open(path)?;f.write_all(body)?;f.sync_all()?;
            let mut h=self.hasher.clone();h.update(body);let prefix=h.clone().finalize().into();
            let next=Checkpoint{received:r.end+1,prefix,etag:Some(etag.into()),retry:None,..self.c.clone()};
            save(&self.dir,&next,false)?;self.c=next;self.hasher=h;Ok(self.progress())
        })();
        if result.is_err(){self.failed=true;}result
    }
    /// Validate the complete hash and declared metadata, then reuse the
    /// existing CAS importer. Needs room for a second staging copy; leave
    /// the completed partial until explicit discard, even after success.
    pub fn install(&self,limits:Limits,confirmed:bool,progress:impl FnMut(u64)->bool)->Result<Imported>{
        if self.spec.upstream_window.is_some(){return Err(Error::Denied);}
        self.install_inner(limits,confirmed,progress)
    }
    /// Host must hold the live authorization fence through publication.
    /// Callback checks freshness throughout copying; if authority is lost
    /// after final callback, publication may already be visible as inert CAS.
    pub fn install_upstream(&self,limits:Limits,now:u64,confirmed:bool,mut current:impl FnMut()->Option<u64>,
        mut progress:impl FnMut(u64)->bool)->Result<Imported>{
        let(i,e)=self.spec.upstream_window.ok_or(Error::Denied)?;
        if !confirmed||self.quota.is_none()||now<i||now>=e{return Err(Error::Denied);}
        let mut last=now;
        self.install_inner(limits,true,|n|{
            let Some(t)=current()else{return false;};
            if t<last||t>=e{return false;}last=t;progress(n)
        })
    }
    /// Exact inert publication preview. A completed byte count is not
    /// proof of integrity or a grant to activate the model.
    pub fn preview_install(&self,limits:Limits,now:u64,nonce:Hash,authorized:bool)->Result<InstallReview>{
        if !authorized||now==0||nonce==[0;32]{return Err(Error::Denied);}
        if self.spec.upstream_window.is_some_and(|(i,e)|now<i||now>=e)||self.quota.is_none(){return Err(Error::Denied);}
        let manifest=self.install_manifest(limits)?;
        let raw=serde_json::to_vec(&manifest).map_err(|_|Error::Integrity)?;
        let manifest_id=hex(hash(&raw));
        let expires=now.checked_add(60_000).ok_or(Error::Capacity)?;
        let expires=self.spec.upstream_window.map_or(expires,|(_,e)|expires.min(e));
        let checkpoint=hash(&serde_json::to_vec(&self.c).map_err(|_|Error::Integrity)?);
        let mut h=Sha256::new();h.update(b"f17-download-install-review-v1");h.update(self.spec.owner);
        field(&mut h,self.spec.id.as_bytes());h.update(self.spec.entry_digest);h.update(checkpoint);
        field(&mut h,manifest_id.as_bytes());h.update(limits.max_import_bytes.to_le_bytes());
        h.update(limits.max_committed_blob_bytes.to_le_bytes());h.update(limits.metadata_bytes.to_le_bytes());
        h.update(now.to_le_bytes());h.update(expires.to_le_bytes());h.update(nonce);
        let window=self.spec.upstream_window;
        if let Some((i,e))=window{h.update([1]);h.update(i.to_le_bytes());h.update(e.to_le_bytes());}else{h.update([0]);}
        Ok(InstallReview{owner:self.spec.owner,job:self.spec.id.clone(),entry:self.spec.entry_digest,
            checkpoint,manifest_id,manifest,limits,window,issued:now,expires,fingerprint:h.finalize().into()})
    }
    /// Consumes the exact review and persists a new generation before
    /// copying. CAS publication is inert; the partial remains recoverable.
    /// Host must hold the live authorization fence through publication.
    pub fn apply_install(&mut self,review:InstallReview,confirmed:Hash,now:u64,authorized:bool,
        mut current:impl FnMut()->Option<u64>,mut progress:impl FnMut(u64)->bool)->Result<Imported>{
        if !authorized||confirmed!=review.fingerprint||now<review.issued||now>=review.expires
            ||review.owner!=self.spec.owner||review.job!=self.spec.id||review.entry!=self.spec.entry_digest
            ||review.window!=self.spec.upstream_window||self.quota.is_none(){return Err(Error::Denied);}
        if hash(&serde_json::to_vec(&self.c).map_err(|_|Error::Integrity)?)!=review.checkpoint
            ||self.install_manifest(review.limits)?!=review.manifest{return Err(Error::Stale);}
        let t=current().ok_or(Error::Denied)?;
        if t<now||t>=review.expires||!progress(0){return Err(Error::Cancelled);}
        self.fence_dispatch()?;
        let mut last=t;
        let imported=self.install_inner(review.limits,true,|n|{
            let Some(t)=current()else{return false;};
            if t<last||t>=review.expires{return false;}
            last=t;progress(n)
        })?;
        if imported.manifest_sha256!=review.manifest_id||imported.manifest!=review.manifest{return Err(Error::Integrity);}
        Ok(imported)
    }
    /// Derive the deterministic manifest without writing CAS. The importer
    /// must still rehash staged bytes and match the exact expected digest.
    fn install_manifest(&self,limits:Limits)->Result<super::Manifest>{
        if self.failed||self.c.received!=self.c.total{return Err(Error::Incomplete);}
        if read_checkpoint(&self.dir)?!=self.c{return Err(Error::Stale);}
        if self.c.total>limits.max_import_bytes||limits.max_committed_blob_bytes==0||limits.metadata_bytes<25{return Err(Error::Capacity);}
        if hex(self.c.prefix)!=self.spec.entry.blob_sha256{return Err(Error::Integrity);}
        let path=self.dir.join("part");
        if super::existing(&path)?.len()!=self.c.total{return Err(Error::Integrity);}
        let e=&self.spec.entry;
        let m=ai_gguf_format::read_metadata(BufReader::new(File::open(&path)?),limits.metadata_bytes)?;
        if m.architecture.as_deref()!=Some(e.architecture.as_str())||e.context.is_some_and(|n|m.context_length!=Some(n))
            ||e.file_type.is_some_and(|n|m.file_type!=Some(n))||m.license.as_deref().is_some_and(|s|s!=e.license){return Err(Error::Integrity);}
        self.check_quota()?;
        if fs2::available_space(&self.dir)?<self.c.total{return Err(Error::Capacity);}
        let source=format!("{}/{}/{}@{}",e.key.model,e.key.version,e.key.variant,e.source_revision);
        Ok(super::Manifest{schema:super::SCHEMA,blob_sha256:e.blob_sha256.clone(),bytes:self.c.total,
            metadata:m,source:Some(source),matched_expected_checksum:true})
    }
    fn install_inner(&self,limits:Limits,confirmed:bool,mut progress:impl FnMut(u64)->bool)->Result<Imported>{
        if !confirmed{return Err(Error::Denied);}
        let manifest=self.install_manifest(limits)?;
        let path=self.dir.join("part");
        let imported=self.store.import(&path,manifest.source.as_deref(),Some(&manifest.blob_sha256),limits,&mut progress)?;
        if imported.manifest!=manifest{return Err(Error::Integrity);}Ok(imported)
    }
    /// Explicit restart review for a changed representation. Never reset
    /// merely because the remote returned 200, 416 or a new ETag.
    pub fn preview_restart(&self,now:u64,nonce:Hash,authorized:bool)->Result<RestartReview>{
        if !authorized||self.failed||nonce==[0;32]||now==0
            ||(self.c.received==0&&!matches!(self.retry.state(),super::download_retry::State::Stopped|super::download_retry::State::Cancelled{..})){return Err(Error::Denied);}
        if matches!(self.retry.state(),super::download_retry::State::InFlight{..}){return Err(Error::Denied);}
        if self.spec.upstream_window.is_some_and(|(i,e)|now<i||now>=e){return Err(Error::Denied);}
        let current=read_checkpoint(&self.dir)?;
        if current!=self.c||super::existing(&self.dir.join("part"))?.len()!=self.c.received{return Err(Error::Stale);}
        let expires=now.checked_add(300_000).ok_or(Error::Capacity)?;
        let mut h=Sha256::new();h.update(b"f17-download-restart-v1");h.update(self.spec.owner);field(&mut h,self.spec.id.as_bytes());
        h.update(hash(&serde_json::to_vec(&current).map_err(|_|Error::Integrity)?));h.update(nonce);
        h.update(now.to_le_bytes());h.update(expires.to_le_bytes());h.update(self.c.generation.to_le_bytes());
        Ok(RestartReview{owner:self.spec.owner,job:self.spec.id.clone(),checkpoint:current,issued:now,expires,generation:self.c.generation,fingerprint:h.finalize().into()})
    }
    /// Publish zero checkpoint before truncating the partial. If interrupted
    /// after the checkpoint write, reopen verifies empty prefix and trims
    /// only the uncommitted tail. Any error fences this session until reopen.
    pub fn restart(&mut self,review:RestartReview,confirmed:Hash,now:u64,authorized:bool)->Result<Progress>{
        if !authorized||self.failed||confirmed!=review.fingerprint||review.owner!=self.spec.owner
            ||review.job!=self.spec.id||review.generation!=self.c.generation||review.checkpoint!=self.c||now<review.issued||now>=review.expires
            ||self.spec.upstream_window.is_some_and(|(i,e)|now<i||now>=e)
            ||matches!(self.retry.state(),super::download_retry::State::InFlight{..}){return Err(Error::Denied);}
        self.check_quota()?;
        if read_checkpoint(&self.dir)?!=self.c||super::existing(&self.dir.join("part"))?.len()!=self.c.received{return Err(Error::Stale);}
        let generation=self.c.generation.checked_add(1).ok_or(Error::Capacity)?;
        let result=(||{
            let next=Checkpoint{received:0,prefix:hash(b""),etag:None,generation,retry:None,..self.c.clone()};
            save(&self.dir,&next,false)?;
            let f=OpenOptions::new().write(true).open(self.dir.join("part"))?;
            f.set_len(0)?;f.sync_all()?;
            self.c=next;self.hasher=Sha256::new();self.retry.reset(now);Ok(self.progress())
        })();
        if result.is_err(){self.failed=true;}result
    }
    /// Only this job's private partial/checkpoint; never a CAS blob, tag or
    /// manifest. No recursive deletion, unknown files abort.
    pub fn discard(self,expected:Progress,confirmed:bool)->Result<()>{
        if !confirmed{return Err(Error::Denied);}
        if self.failed||matches!(self.retry.state(),super::download_retry::State::InFlight{..})||expected!=self.progress()||read_checkpoint(&self.dir)?!=self.c{return Err(Error::Stale);}
        let path=self.dir.join("part");
        if super::existing(&path)?.len()!=self.c.received{return Err(Error::Integrity);}
        for item in fs::read_dir(&self.dir)?{let item=item?;if !matches!(item.file_name().to_str(),Some("part"|"checkpoint")){return Err(Error::Integrity);}}
        fs::remove_file(path)?;fs::remove_file(self.dir.join("checkpoint"))?;fs::remove_dir(&self.dir)?;
        #[cfg(unix)]{File::open(self.store.root.join("downloads"))?.sync_all()?;}
        Ok(())
    }
}

/// Private, single-use preview, no URL or credential exposed.
pub struct InstallReview{
    owner:Hash,job:String,entry:Hash,checkpoint:Hash,manifest_id:String,manifest:super::Manifest,
    limits:Limits,window:Option<(u64,u64)>,issued:u64,expires:u64,fingerprint:Hash,
}
impl InstallReview{
    pub fn fingerprint(&self)->Hash{self.fingerprint}
    pub fn manifest_id(&self)->&str{&self.manifest_id}
    pub fn manifest(&self)->&super::Manifest{&self.manifest}
    pub fn expires_ms(&self)->u64{self.expires}
}
pub struct RestartReview{owner:Hash,job:String,checkpoint:Checkpoint,issued:u64,expires:u64,generation:u64,fingerprint:Hash}
impl RestartReview{pub fn fingerprint(&self)->Hash{self.fingerprint}pub fn discarded_bytes(&self)->u64{self.checkpoint.received}}

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum PartialState{Empty,Incomplete,CompleteUnverified,CrashTail,MissingEmptyPart}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct JobSummary{
    pub id:String,pub generation:u64,pub progress:Progress,pub on_disk_bytes:u64,pub state:PartialState,
    pub paused:bool,pub retry_state:super::download_retry::State,
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct JobInventory{
    pub jobs:Vec<JobSummary>,pub reserved_bytes:u64,pub on_disk_bytes:u64,pub fingerprint:Hash,
}
impl Store{
    /// Review only the exact existing partial; no Spec, network, install
    /// or catalog permission is inferred from its checkpoint.
    pub fn preview_partial_recovery(&self,owner:Hash,id:&str,max:usize,now:u64,nonce:Hash,
        authorized:bool,cancelled:impl FnMut()->bool)->Result<RecoveryReview>{
        if !authorized||now==0||nonce==[0;32]{return Err(Error::Denied);}
        let inventory=self.pending_downloads(owner,max,true,cancelled)?;
        let job=inventory.jobs.iter().find(|j|j.id==id).ok_or(Error::Invalid)?;
        if !matches!(job.state,PartialState::CrashTail|PartialState::MissingEmptyPart){return Err(Error::Denied);}
        let expires=now.checked_add(60_000).ok_or(Error::Capacity)?;
        let mut h=Sha256::new();h.update(b"f17-download-recovery-v1");h.update(owner);
        h.update(inventory.fingerprint);field(&mut h,id.as_bytes());h.update(now.to_le_bytes());h.update(expires.to_le_bytes());h.update(nonce);
        Ok(RecoveryReview{owner,max,inventory:inventory.fingerprint,job:job.clone(),issued:now,expires,fingerprint:h.finalize().into()})
    }
    /// Owner-bound, read-only discovery of partials for Settings. Never
    /// return URL, ETag, credentials or filesystem path. A full checkpoint
    /// is not proof of final content verification or installation.
    pub fn pending_downloads(&self,owner:Hash,max:usize,authorized:bool,
        mut cancelled:impl FnMut()->bool)->Result<JobInventory>{
        if !authorized||owner==[0;32]{return Err(Error::Denied);}
        if !(1..=MAX_JOBS).contains(&max){return Err(Error::Capacity);}
        let root=self.root.join("downloads");let mut jobs=Vec::new();
        let mut reserved=0u64;let mut on_disk=0u64;
        match fs::symlink_metadata(&root){
            Ok(_)=>{
                super::private_dir(&root)?;
                for item in fs::read_dir(&root)?{
                    if cancelled(){return Err(Error::Cancelled);}
                    if jobs.len()>=max{return Err(Error::Capacity);}
                    let item=item?;let dir=item.path();super::private_dir(&dir)?;
                    let c=read_checkpoint(&dir)?;
                    if c.owner!=owner{return Err(Error::Denied);}
                    for file in fs::read_dir(&dir)?{
                        if cancelled(){return Err(Error::Cancelled);}
                        let file=file?;
                        if !matches!(file.file_name().to_str(),Some("part"|"checkpoint")){return Err(Error::Integrity);}
                        super::existing(&file.path())?;
                    }
                    let actual=super::regular(&dir.join("part"))?.map(|m|m.len());
                    let n=actual.unwrap_or(0);
                    if n<c.received||n>c.total{return Err(Error::Integrity);}
                    let state=if actual.is_none(){PartialState::MissingEmptyPart}
                        else if n>c.received{PartialState::CrashTail}
                        else if c.received==c.total{PartialState::CompleteUnverified}
                        else if c.received==0{PartialState::Empty}
                        else{PartialState::Incomplete};
                    reserved=reserved.checked_add(c.total).ok_or(Error::Capacity)?;
                    on_disk=on_disk.checked_add(n).ok_or(Error::Capacity)?;
                    // Include private checkpoint digest in inventory fingerprint,
                    // but do not expose checkpoint JSON/ETag in summaries.
                    let digest=hash(&serde_json::to_vec(&c).map_err(|_|Error::Integrity)?);
                    jobs.push((JobSummary{id:c.id,generation:c.generation,progress:Progress{received:c.received,total:c.total,checkpoint:c.prefix},
                        on_disk_bytes:n,state,paused:c.paused,retry_state:if c.received==c.total{super::download_retry::State::Complete}else{
                            super::download_retry::Gate::restore(Progress{received:c.received,total:c.total,checkpoint:c.prefix},c.retry.as_ref()).map_err(|_|Error::Integrity)?.state()}},digest));
                }
            },
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
            Err(e)=>return Err(e.into()),
        }
        if cancelled(){return Err(Error::Cancelled);}
        jobs.sort_by(|a,b|a.0.id.cmp(&b.0.id));
        let mut h=Sha256::new();h.update(b"f17-download-inventory-v1");h.update(owner);
        h.update(reserved.to_le_bytes());h.update(on_disk.to_le_bytes());
        for(j,d)in &jobs{field(&mut h,j.id.as_bytes());h.update(d);h.update(j.on_disk_bytes.to_le_bytes());
            h.update([match j.state{PartialState::Empty=>0,PartialState::Incomplete=>1,PartialState::CompleteUnverified=>2,PartialState::CrashTail=>3,PartialState::MissingEmptyPart=>4}]);}
        Ok(JobInventory{jobs:jobs.into_iter().map(|(j,_)|j).collect(),reserved_bytes:reserved,on_disk_bytes:on_disk,fingerprint:h.finalize().into()})
    }
}

/// Opaque review of one crashed partial, independent of expired upstream
/// URLs. The trusted host must hold its local authority fence through apply.
pub struct RecoveryReview{
    owner:Hash,max:usize,inventory:Hash,job:JobSummary,issued:u64,expires:u64,fingerprint:Hash,
}
impl RecoveryReview{
    pub fn fingerprint(&self)->Hash{self.fingerprint}
    pub fn job(&self)->&JobSummary{&self.job}
    pub fn discarded_tail_bytes(&self)->u64{self.job.on_disk_bytes-self.job.progress.received}
    pub fn expires_ms(&self)->u64{self.expires}
    pub fn apply(self,store:&mut Store,confirmed:Hash,now:u64,authorized:bool,
        mut cancelled:impl FnMut()->bool)->Result<Progress>{
        if !authorized||confirmed!=self.fingerprint||now<self.issued||now>=self.expires{return Err(Error::Denied);}
        let i=store.pending_downloads(self.owner,self.max,true,&mut cancelled)?;
        if i.fingerprint!=self.inventory||!i.jobs.contains(&self.job){return Err(Error::Stale);}
        let dir=store.root.join("downloads").join(&self.job.id);
        let c=read_checkpoint(&dir)?;
        let p=Progress{received:c.received,total:c.total,checkpoint:c.prefix};
        if p!=self.job.progress||c.generation!=self.job.generation||c.owner!=self.owner{return Err(Error::Stale);}
        let generation=c.generation.checked_add(1).ok_or(Error::Capacity)?;
        let path=dir.join("part");
        let mut file=match self.job.state{
            PartialState::CrashTail=>{
                let mut f=OpenOptions::new().read(true).write(true).open(&path)?;
                if f.metadata()?.len()!=self.job.on_disk_bytes{return Err(Error::Stale);}
                let mut h=Sha256::new();let mut left=c.received;let mut buffer=[0;65536];
                while left>0{
                    if cancelled(){return Err(Error::Cancelled);}
                    let n=left.min(buffer.len() as u64) as usize;
                    f.read_exact(&mut buffer[..n])?;h.update(&buffer[..n]);left-=n as u64;
                }
                let actual:Hash=h.finalize().into();
                if actual!=c.prefix{return Err(Error::Integrity);}
                Some(f)
            },
            PartialState::MissingEmptyPart if c.received==0&&super::regular(&path)?.is_none()=>None,
            _=>return Err(Error::Stale),
        };
        if cancelled(){return Err(Error::Cancelled);}
        if read_checkpoint(&dir)?!=c{return Err(Error::Stale);}
        // Publish the fence first. On interruption the same partial remains
        // reviewable, but no earlier range or recovery review can be reused.
        let retry=super::download_retry::Gate::restore(p,c.retry.as_ref()).map_err(|_|Error::Integrity)?;
        let next=Checkpoint{generation,retry:retry.snapshot(),..c};
        save(&dir,&next,false)?;
        if let Some(f)=file.take(){f.set_len(p.received)?;f.sync_all()?;}else{
            let mut opts=OpenOptions::new();opts.write(true).create_new(true);
            #[cfg(unix)]{use std::os::unix::fs::OpenOptionsExt;opts.mode(0o600);}
            opts.open(&path)?.sync_all()?;
        }
        #[cfg(unix)]{File::open(&dir)?.sync_all()?;}
        Ok(p)
    }
}

/// Internal read-only storage accounting, validates checkpoint and actual
/// length. A crash tail counts toward physical usage, not progress.
pub(super) fn accounting(dir:&Path)->Result<(u64,u64)>{
    let c=read_checkpoint(dir)?;
    let len=super::regular(&dir.join("part"))?.map_or(0,|m|m.len());
    if len<c.received||len>c.total{return Err(Error::Integrity);}Ok((c.total,len))
}
