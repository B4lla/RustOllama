//! Immutable private local message material. Checkpoint stores only digest.
//! Optional authenticated encryption; legacy mode is explicit. Trusted local operator only.
//! Never expose material by a hash-only lookup, in diagnostics, or on stdout.
use super::{CheckpointStore,DurableError,DurableScheduler,ScopeWire};
use crate::{Revision,scheduler::{Authorization,Context,Error,Job,Lease,Target}};
use ai_tool_broker::Scope;
use serde::{Deserialize,Serialize};
use sha2::{Digest,Sha256};
use std::{fs::{self,File,OpenOptions},io::{self,Read,Write},path::{Component,Path,PathBuf}};
use tempfile::NamedTempFile;
use std::collections::BTreeMap;
use chacha20poly1305::{XChaCha20Poly1305,XNonce,aead::{Aead,KeyInit,Payload}};
use zeroize::Zeroizing;
const MARKER:&str="message-vault.v1";
const MAGIC:&[u8;8]=b"RSPRM001";
const OVERHEAD:u64=48;
#[derive(Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
struct VaultBinding{version:u32,root:PathBuf,scope:ScopeWire,key_sha256:String}
struct Sealed{binding:VaultBinding,key:Zeroizing<[u8;32]>}


pub const MAX_MESSAGE_BYTES:usize=64*1024;
const MAX_RECORD_BYTES:u64=512*1024;
const MAX_RECORDS:usize=512;
const LOCK:&str="messages.lock";
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum MessageError{Invalid,Denied,Missing,Conflict,Limit,Io,Busy,Scheduler(DurableError)}
impl From<io::Error> for MessageError{fn from(_:io::Error)->Self{Self::Io}}
impl From<DurableError> for MessageError{fn from(e:DurableError)->Self{Self::Scheduler(e)}}
pub type Result<T>=std::result::Result<T,MessageError>;
#[derive(Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
struct Binding{
    scope:ScopeWire,job:String,revision:Revision,prompt:Revision,policy:Revision,target:Target,context:Context,
}
#[derive(Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Record{version:u32,binding:Binding,text:String}
/// Safe to display: no prompt text. A digest is not a permission grant.
#[derive(Debug,Clone,PartialEq,Eq,Serialize)]
pub struct MessageReceipt{pub binding_sha256:String,pub bytes:usize,pub prompt_sha256:String,pub reused:bool}
/// No Debug/Serialize; caller must not log or persist the text elsewhere.
pub struct ResolvedMessage{pub lease:Lease,pub revision:Revision,pub target:Target,text:Zeroizing<String>}
impl ResolvedMessage{pub fn text(&self)->&str{&self.text}}
fn hex(b:&[u8])->String{b.iter().map(|n|format!("{n:02x}")).collect()}
pub fn prompt_digest(text:&str)->Result<Revision>{
    if text.trim().is_empty()||text.len()>MAX_MESSAGE_BYTES||text.contains('\0'){return Err(MessageError::Invalid);}
    Ok(Sha256::digest(text.as_bytes()).into())
}
fn binding(scope:&Scope,job:&Job)->Result<Binding>{
    if !super::id_ok(&job.id)||job.revision==[0;32]||job.prompt==[0;32]||job.policy==[0;32]{return Err(MessageError::Invalid);}
    Ok(Binding{scope:ScopeWire::from(scope),job:job.id.clone(),revision:job.revision,prompt:job.prompt,
        policy:job.policy,target:job.target.clone(),context:job.context})
}
fn encoded<T:Serialize>(v:&T)->Result<Vec<u8>>{serde_json::to_vec(v).map_err(|_|MessageError::Invalid)}
fn id(b:&Binding)->Result<String>{
    // One immutable record per exact scope + job + revision. Different
    // policy/target/text under the same revision cannot create another record.
    Ok(hex(&Sha256::digest(encoded(&("rustollama-message-key-v1",&b.scope,&b.job,b.revision))?)))
}
fn receipt(b:&Binding,text:&str,reused:bool)->Result<MessageReceipt>{
    let d=prompt_digest(text)?;
    if d!=b.prompt{return Err(MessageError::Conflict);}
    Ok(MessageReceipt{binding_sha256:hex(&Sha256::digest(encoded(&("rustollama-message-binding-v1",b))?)),
        bytes:text.len(),prompt_sha256:hex(&d),reused})
}
pub fn preview_message(scope:&Scope,job:&Job,text:&str)->Result<MessageReceipt>{receipt(&binding(scope,job)?,text,false)}
fn no_link(m:&fs::Metadata)->Result<()>{
    if m.file_type().is_symlink(){return Err(MessageError::Denied);}
    #[cfg(windows)]{use std::os::windows::fs::MetadataExt;if m.file_attributes()&0x400!=0{return Err(MessageError::Denied);}}
    Ok(())
}
fn directory(p:&Path)->Result<PathBuf>{
    let p=std::path::absolute(p)?;
    if p.components().any(|c|matches!(c,Component::ParentDir)){return Err(MessageError::Denied);}
    for a in p.ancestors(){if !a.has_root(){continue;}let m=fs::symlink_metadata(a)?;no_link(&m)?;if !m.is_dir(){return Err(MessageError::Denied);}}
    #[cfg(unix)]{use std::os::unix::fs::MetadataExt;if fs::symlink_metadata(&p)?.mode()&0o077!=0{return Err(MessageError::Denied);}}
    Ok(p.canonicalize()?)
}
fn checked_file(p:&Path)->Result<fs::Metadata>{
    let m=fs::symlink_metadata(p)?;no_link(&m)?;
    if !m.is_file(){return Err(MessageError::Denied);}
    #[cfg(unix)]{use std::os::unix::fs::MetadataExt;if m.nlink()!=1||m.mode()&0o077!=0{return Err(MessageError::Denied);}}
    Ok(m)
}
fn present(p:&Path)->Result<bool>{
    match fs::symlink_metadata(p){Ok(_)=>{checked_file(p)?;Ok(true)},Err(e) if e.kind()==io::ErrorKind::NotFound=>Ok(false),Err(e)=>Err(e.into())}
}
fn read_bytes(p:&Path,max:u64)->Result<Vec<u8>>{
    let m=checked_file(p)?;
    if m.len()==0||m.len()>max{return Err(MessageError::Limit);}
    let mut raw=Vec::new();File::open(p)?.take(max+1).read_to_end(&mut raw)?;
    if raw.len() as u64!=m.len()||raw.len() as u64>max{return Err(MessageError::Invalid);}
    Ok(raw)
}
fn write_new(root:&Path,path:&Path,raw:&[u8])->Result<()>{
    let mut tmp=NamedTempFile::new_in(root)?;
    tmp.write_all(raw)?;tmp.as_file().sync_all()?;
    tmp.persist_noclobber(path).map_err(|_|MessageError::Conflict)?;
    #[cfg(unix)] File::open(root)?.sync_all()?;
    Ok(())
}
#[derive(Debug,Clone,PartialEq,Eq,Serialize)]
pub struct RotationReview{pub review_sha256:String,pub records:usize,pub bytes:u64,pub old_key_sha256:String,pub new_key_sha256:String}
pub struct MessageStore{root:PathBuf,_lease:File,sealed:Option<Sealed>}
impl MessageStore{
    fn lock(root:&Path)->Result<Self>{
        let root=directory(root)?;
        let p=root.join(LOCK);present(&p)?;
        let mut opts=OpenOptions::new();opts.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]{use std::os::unix::fs::OpenOptionsExt;opts.mode(0o600);}
        let lease=opts.open(&p)?;checked_file(&p)?;
        fs2::FileExt::try_lock_exclusive(&lease).map_err(|_|MessageError::Busy)?;
        Ok(Self{root,_lease:lease,sealed:None})
    }
    /// Legacy only; never silently open a sealed root.
    pub fn open(root:&Path)->Result<Self>{
        let s=Self::lock(root)?;
        if present(&s.root.join(MARKER))?{return Err(MessageError::Denied);}
        s.inventory()?;Ok(s)
    }
    fn vault_binding(&self,scope:&Scope,key:&[u8;32])->VaultBinding{
        VaultBinding{version:1,root:self.root.clone(),scope:ScopeWire::from(scope),key_sha256:hex(&Sha256::digest(key))}
    }
    /// New, empty private root only. No overwrite or automatic conversion.
    pub fn initialize_sealed(root:&Path,scope:&Scope,key:Zeroizing<[u8;32]>,confirmed:bool)->Result<Self>{
        if !confirmed{return Err(MessageError::Denied);}
        let mut s=Self::lock(root)?;
        for e in fs::read_dir(&s.root)?{
            let e=e?;checked_file(&e.path())?;
            if e.file_name()!=LOCK{return Err(MessageError::Conflict);}
        }
        let binding=s.vault_binding(scope,&key);
        let raw=encoded(&binding)?;
        if raw.len()>16384{return Err(MessageError::Limit);}
        write_new(&s.root,&s.root.join(MARKER),&raw)?;
        s.sealed=Some(Sealed{binding,key});Ok(s)
    }
    pub fn open_sealed(root:&Path,scope:&Scope,key:Zeroizing<[u8;32]>)->Result<Self>{
        let mut s=Self::lock(root)?;
        let binding=s.vault_binding(scope,&key);
        let stored:VaultBinding=serde_json::from_slice(&read_bytes(&s.root.join(MARKER),16384)?)
            .map_err(|_|MessageError::Invalid)?;
        if stored!=binding{return Err(MessageError::Denied);}
        s.sealed=Some(Sealed{binding,key});s.inventory()?;Ok(s)
    }
    pub fn is_sealed(&self)->bool{self.sealed.is_some()}
    fn check_scope(&self,scope:&Scope)->Result<()>{
        if self.sealed.as_ref().is_some_and(|s|s.binding.scope!=ScopeWire::from(scope)){return Err(MessageError::Denied);}
        Ok(())
    }
    fn aad(b:&Binding)->Result<Vec<u8>>{
        encoded(&("rustollama-sealed-message-v1",b))
    }
    fn seal(&self,b:&Binding,raw:&[u8])->Result<Zeroizing<Vec<u8>>>{
        if raw.is_empty()||raw.len() as u64>MAX_RECORD_BYTES{return Err(MessageError::Limit);}
        let Some(s)=&self.sealed else{return Ok(Zeroizing::new(raw.to_vec()));};
        let cipher=XChaCha20Poly1305::new_from_slice(&s.key[..]).map_err(|_|MessageError::Invalid)?;
        let mut nonce=[0_u8;24];getrandom::fill(&mut nonce).map_err(|_|MessageError::Io)?;
        let ct=cipher.encrypt(XNonce::from_slice(&nonce),Payload{msg:raw,aad:&Self::aad(b)?}).map_err(|_|MessageError::Invalid)?;
        let mut out=Zeroizing::new(Vec::with_capacity(32+ct.len()));
        out.extend_from_slice(MAGIC);out.extend_from_slice(&nonce);out.extend_from_slice(&ct);Ok(out)
    }
    fn read(&self,p:&Path,b:&Binding)->Result<Record>{
        let raw=Zeroizing::new(read_bytes(p,MAX_RECORD_BYTES+OVERHEAD)?);
        let plain=if let Some(s)=&self.sealed{
            if raw.len()<49||&raw[..8]!=MAGIC{return Err(MessageError::Invalid);}
            let cipher=XChaCha20Poly1305::new_from_slice(&s.key[..]).map_err(|_|MessageError::Invalid)?;
            Zeroizing::new(cipher.decrypt(XNonce::from_slice(&raw[8..32]),Payload{msg:&raw[32..],aad:&Self::aad(b)?}).map_err(|_|MessageError::Conflict)?)
        }else{raw};
        if plain.len() as u64>MAX_RECORD_BYTES{return Err(MessageError::Limit);}
        let r:Record=serde_json::from_slice(&plain).map_err(|_|MessageError::Invalid)?;
        if r.version!=1||r.binding!=*b{return Err(MessageError::Conflict);}
        receipt(&r.binding,&r.text,false)?;Ok(r)
    }
    fn inventory(&self)->Result<usize>{
        let mut count=0;
        for e in fs::read_dir(&self.root)?{
            let e=e?;let n=e.file_name().into_string().map_err(|_|MessageError::Invalid)?;
            checked_file(&e.path())?;
            if n==LOCK||self.is_sealed()&&n==MARKER{continue;}
            let key=n.strip_suffix(if self.is_sealed(){".sealed"}else{".json"}).ok_or(MessageError::Invalid)?;
            if key.len()!=64||!key.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)){return Err(MessageError::Invalid);}
            count+=1;if count>MAX_RECORDS{return Err(MessageError::Limit);}
            if e.metadata()?.len()>MAX_RECORD_BYTES+if self.is_sealed(){OVERHEAD}else{0}{return Err(MessageError::Limit);}
        }
        Ok(count)
    }
    fn path(&self,b:&Binding)->Result<PathBuf>{Ok(self.root.join(format!("{}.{}",id(b)?,if self.is_sealed(){"sealed"}else{"json"})))}
    /// Publish message before admitting its checkpoint reference. Idempotent
    /// exact retry; never overwrite. An interrupted edit may leave an inert
    /// orphan; no automatic removal or execution from the message store.
    pub fn publish(&self,scope:&Scope,job:&Job,text:&str,confirmed:bool)->Result<MessageReceipt>{
        if !confirmed{return Err(MessageError::Denied);}
        self.check_scope(scope)?;
        let b=binding(scope,job)?;let mut result=receipt(&b,text,false)?;let path=self.path(&b)?;
        if present(&path)?{
            let old=self.read(&path,&b)?;
            if old.binding!=b||old.text!=text{return Err(MessageError::Conflict);}
            result.reused=true;return Ok(result);
        }
        if self.inventory()?>=MAX_RECORDS{return Err(MessageError::Limit);}
        let record=Record{version:1,binding:b,text:text.into()};
        let raw=Zeroizing::new(encoded(&record)?);
        let material=self.seal(&record.binding,&raw)?;
        write_new(&self.root,&path,&material)?;
        Ok(result)
    }
    fn resolve(&self,scope:&Scope,job:&Job)->Result<Zeroizing<String>>{
        self.check_scope(scope)?;
        let b=binding(scope,job)?;let path=self.path(&b)?;
        if !present(&path)?{return Err(MessageError::Missing);}
        let r=self.read(&path,&b)?;
        if r.binding!=b{return Err(MessageError::Conflict);}
        Ok(Zeroizing::new(r.text))
    }
    /// Verify a complete inventory using exact historical job revisions.
    /// No text or plaintext digest is returned to the caller.
    fn rotation_inventory(&self,scope:&Scope,jobs:&[Job])->Result<BTreeMap<String,(Binding,String,u64)>>{
        self.check_scope(scope)?;
        if !self.is_sealed()||jobs.len()>MAX_RECORDS{return Err(MessageError::Denied);}
        let mut inventory=BTreeMap::new();
        for job in jobs{
            let b=binding(scope,job)?;let name=id(&b)?;
            let p=self.path(&b)?;
            // Authenticate using the full v1 AAD, not just the filename.
            let r=self.read(&p,&b)?;
            let raw=read_bytes(&p,MAX_RECORD_BYTES+OVERHEAD)?;
            if r.binding!=b{return Err(MessageError::Conflict);}
            if inventory.insert(name,(b,hex(&Sha256::digest(&raw)),raw.len() as u64)).is_some(){
                return Err(MessageError::Conflict);
            }
        }
        // Reject unlisted files (including orphaned material), duplicates
        // and absent references; never silently omit historical records.
        if self.inventory()?!=inventory.len(){return Err(MessageError::Conflict);}
        Ok(inventory)
    }
    /// A4 retention inventory. Complete exact historical bindings are mandatory;
    /// absence of a known reference is not permission to remove any record.
    pub fn retention_review(&self,scope:&Scope,jobs:&[Job])->Result<serde_json::Value>{
        let sealed=self.sealed.as_ref().ok_or(MessageError::Denied)?;
        let inventory=self.rotation_inventory(scope,jobs)?;
        let records:Vec<_>=inventory.iter().map(|(id,(binding,hash,len))|
            serde_json::json!({"id":id,"job":binding.job,"revision":binding.revision,
                "ciphertext_sha256":hash,"bytes":len,"disposition":"protected_historical_reference"})).collect();
        let review=hex(&Sha256::digest(encoded(&("rustollama-message-retention-v1",&sealed.binding,&records))?));
        Ok(serde_json::json!({"review_sha256":review,"key_sha256":sealed.binding.key_sha256,
            "records":records,"bytes":inventory.values().map(|(_,_,n)|*n).sum::<u64>(),
            "inventory_complete":true,"deletion_authorized":false,"retention":"until_manual_deletion"}))
    }
    /// Read-only preview except for cooperative destination lock creation.
    /// Apply writes only to a separate empty root, publishes marker last.
    /// No cutover, overwrite or deletion of original records/keys.
    pub fn rotate_copy(&self,scope:&Scope,jobs:&[Job],destination:&Path,
        new_key:Zeroizing<[u8;32]>,expected:Option<&str>)->Result<RotationReview>{
        let old=self.sealed.as_ref().ok_or(MessageError::Denied)?;
        let destination=directory(destination)?;
        if destination.starts_with(&self.root)||self.root.starts_with(&destination){return Err(MessageError::Denied);}
        let mut target=Self::lock(&destination)?;
        for e in fs::read_dir(&target.root)?{
            let e=e?;checked_file(&e.path())?;
            if e.file_name()!=LOCK{return Err(MessageError::Conflict);}
        }
        let new_binding=target.vault_binding(scope,&new_key);
        if old.binding.key_sha256==new_binding.key_sha256{return Err(MessageError::Denied);}
        let inventory=self.rotation_inventory(scope,jobs)?;
        let evidence:Vec<_>=inventory.iter().map(|(id,(_,hash,len))|(id,hash,len)).collect();
        let review=RotationReview{
            review_sha256:hex(&Sha256::digest(encoded(&("rustollama-message-rotation-v1",&old.binding,&new_binding,&evidence))?)),
            records:inventory.len(),bytes:inventory.values().map(|(_,_,n)|*n).sum(),
            old_key_sha256:old.binding.key_sha256.clone(),new_key_sha256:new_binding.key_sha256.clone(),
        };
        let Some(expected)=expected else{return Ok(review);};
        if expected!=review.review_sha256{return Err(MessageError::Conflict);}
        target.sealed=Some(Sealed{binding:new_binding,key:new_key});
        for (name,(b,source_hash,_)) in &inventory{
            let p=self.path(b)?;
            let source=read_bytes(&p,MAX_RECORD_BYTES+OVERHEAD)?;
            if hex(&Sha256::digest(&source))!=*source_hash{return Err(MessageError::Conflict);}
            let record=self.read(&p,b)?;
            let raw=Zeroizing::new(encoded(&record)?);
            let material=target.seal(b,&raw)?;
            let output=target.root.join(format!("{name}.sealed"));
            write_new(&target.root,&output,&material)?;
            let check=target.read(&output,b)?;
            if check.binding!=record.binding||check.text!=record.text{return Err(MessageError::Conflict);}
        }
        if target.inventory()?!=inventory.len(){return Err(MessageError::Conflict);}
        let sealed=target.sealed.as_ref().ok_or(MessageError::Denied)?;
        let marker=encoded(&sealed.binding)?;
        if marker.len()>16384{return Err(MessageError::Limit);}
        write_new(&target.root,&target.root.join(MARKER),&marker)?;
        Ok(review)
    }
    pub fn verify(&self,scope:&Scope,job:&Job)->Result<MessageReceipt>{
        let text=self.resolve(scope,job)?;receipt(&binding(scope,job)?,&text,true)
    }
}
impl<S:CheckpointStore> DurableScheduler<S>{
    /// Trusted host entry point for simple (non-coordinated) model dispatch.
    /// Requires exact claimed lease and current host-supplied authorization.
    /// Preview start on a clone BEFORE reading the material; expose text
    /// only after the actual durable Start CAS succeeds. No external effect,
    /// permission issuance, worker fencing or provider invocation here.
    pub async fn start_with_message(&mut self,scope:&Scope,lease:&Lease,auth:&Authorization,
        messages:&MessageStore)->Result<ResolvedMessage>{
        self.healthy()?;
        let mut candidate=self.state.clone();
        candidate.start(scope,lease,auth).map_err(DurableError::Scheduler)?;
        let job=candidate.jobs.get(&lease.job).ok_or(MessageError::Scheduler(DurableError::Scheduler(Error::Missing)))?.job.clone();
        let text=messages.resolve(scope,&job)?;
        self.start(scope,lease,auth).await?;
        Ok(ResolvedMessage{lease:lease.clone(),revision:job.revision,target:job.target,text})
    }
}
