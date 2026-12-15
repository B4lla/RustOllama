//! Explicit opt-in local journal for one confirmed append per explicit chat grant.
//! Optional authenticated encryption with an externally provisioned key; legacy plaintext is explicit.
//! Same-UID hostile code and restored database generation fencing are out of scope.
use super::{Config,DraftEntry,Frozen,Request,Operation,history};
use fs2::FileExt;
use chacha20poly1305::{XChaCha20Poly1305,XNonce,aead::{Aead,KeyInit,Payload}};
use zeroize::Zeroizing;
use serde::{Deserialize,Serialize};
use sha2::{Digest,Sha256};
use std::{fs::{self,File,OpenOptions},io::{self,Read,Write},os::unix::fs::{MetadataExt,OpenOptionsExt},path::{Path,PathBuf}};
const RECORD:&str="history-pending-v1.json";
const STAGING:&str="history-pending-v1.tmp";
const LOCK:&str="history-pending-v1.lock";
const LIMIT:u64=64*1024;
const SET_LIMIT:u64=LIMIT*history::MAX_CHAT_GRANTS as u64+4096;
const DRAFT_RECORD:&str="history-drafts-v1.json";
const DRAFT_STAGING:&str="history-drafts-v1.tmp";
const DRAFT_LIMIT:u64=512*1024;
const MODE:&str="history-encryption-v1";
const MODE_STAGING:&str="history-encryption-v1.tmp";
const MAGIC:&[u8;8]=b"RAIHENC1";
const OVERHEAD:u64=8+24+16;
const MODE_VALUE:&[u8]=b"rust-ai encrypted history journal v1";
fn invalid()->io::Error{io::Error::other("history outbox unavailable or inconsistent; inspect private journal offline")}
fn private_dir(path:&Path)->io::Result<PathBuf>{
    let rt=tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    rt.block_on(async{ai_ipc::linux::checked_directory(path)}).map_err(|_|invalid())
}
fn check_file(path:&Path,uid:u32)->io::Result<fs::Metadata>{
    let m=fs::symlink_metadata(path)?;
    if !m.is_file()||m.uid()!=uid||m.mode()&0o7777!=0o600||m.nlink()!=1{return Err(invalid());}Ok(m)
}
fn same(a:&fs::Metadata,b:&fs::Metadata)->bool{a.dev()==b.dev()&&a.ino()==b.ino()&&a.uid()==b.uid()&&a.mode()==b.mode()&&a.nlink()==b.nlink()}
fn exists(path:&Path)->io::Result<bool>{
    match fs::symlink_metadata(path){Ok(_)=>Ok(true),Err(e) if e.kind()==io::ErrorKind::NotFound=>Ok(false),Err(e)=>Err(e)}
}
fn read_private(path:&Path,uid:u32,limit:u64)->io::Result<Option<Zeroizing<Vec<u8>>>>{
    let before=match check_file(path,uid){Ok(m)=>m,Err(e) if e.kind()==io::ErrorKind::NotFound=>return Ok(None),Err(e)=>return Err(e)};
    if before.len()>limit{return Err(invalid());}
    let f=File::open(path)?;
    if !same(&before,&f.metadata()?){return Err(invalid());}
    let mut bytes=Zeroizing::new(Vec::new());
    f.take(limit+1).read_to_end(&mut bytes)?;
    if bytes.len() as u64!=before.len()||bytes.len() as u64>limit{return Err(invalid());}
    Ok(Some(bytes))
}
fn external_key(path:&Path,root:&Path,daemon:&Path,uid:u32)->io::Result<Zeroizing<[u8;32]>>{
    if !path.is_absolute(){return Err(invalid());}
    let parent=private_dir(path.parent().ok_or_else(invalid)?)?;
    let path=parent.join(path.file_name().ok_or_else(invalid)?);
    if path.starts_with(root)||path.starts_with(daemon){return Err(invalid());}
    let bytes=read_private(&path,uid,32)?.ok_or_else(invalid)?;
    if bytes.len()!=32{return Err(invalid());}
    let mut key=Zeroizing::new([0u8;32]);key.copy_from_slice(&bytes);
    Ok(key)
}
#[derive(Clone,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
struct Record{version:u32,daemon:String,dev:u64,ino:u64,chat:String,id:String,body:String}
#[derive(Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope{record:Record,sha256:String}
fn digest(record:&impl Serialize)->io::Result<String>{
    let bytes=Zeroizing::new(serde_json::to_vec(record).map_err(|_|invalid())?);
    Ok(Sha256::digest(&*bytes).iter().map(|b|format!("{b:02x}")).collect())
}
// The same record pathname and lock intentionally make old clients fail closed
// when a v2 set is present. A valid legacy single record is still readable.
#[derive(Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordSet{version:u32,records:Vec<Record>}
#[derive(Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct SetEnvelope{set:RecordSet,sha256:String}
#[derive(Deserialize)]
#[serde(untagged)]
enum Stored{Legacy(Envelope),Multiple(SetEnvelope)}
#[derive(Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct DraftRecord{version:u32,daemon:String,dev:u64,ino:u64,entries:Vec<DraftEntry>}
#[derive(Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct DraftEnvelope{record:DraftRecord,sha256:String}
fn draft_digest(record:&DraftRecord)->io::Result<String>{
    let bytes=Zeroizing::new(serde_json::to_vec(record).map_err(|_|invalid())?);
    Ok(Sha256::digest(&*bytes).iter().map(|b|format!("{b:02x}")).collect())
}
pub(super) struct Journal{root:PathBuf,daemon:PathBuf,root_identity:(u64,u64),daemon_identity:(u64,u64),uid:u32,key:Option<Zeroizing<[u8;32]>>,_lock:File}
impl Journal{
    pub(super) fn open(root:&Path,daemon:&Path)->io::Result<Self>{Self::open_inner(root,daemon,None)}
    pub(super) fn open_encrypted(root:&Path,daemon:&Path,key:&Path)->io::Result<Self>{Self::open_inner(root,daemon,Some(key))}
    pub(super) fn encrypted(&self)->bool{self.key.is_some()}
    fn open_inner(root:&Path,daemon:&Path,key_path:Option<&Path>)->io::Result<Self>{
        let root=private_dir(root)?;let daemon=private_dir(daemon)?;
        if root.starts_with(&daemon)||daemon.starts_with(&root){return Err(invalid());}
        let rm=fs::metadata(&root)?;let dm=fs::metadata(&daemon)?;let uid=rm.uid();
        let key=key_path.map(|path|external_key(path,&root,&daemon,uid)).transpose()?;
        let lock=root.join(LOCK);
        let file=match OpenOptions::new().read(true).write(true).create_new(true).mode(0o600).open(&lock){
            Ok(f)=>f,
            Err(e) if e.kind()==io::ErrorKind::AlreadyExists=>{
                let before=check_file(&lock,uid)?;let f=OpenOptions::new().read(true).write(true).open(&lock)?;
                if !same(&before,&f.metadata()?){return Err(invalid());}f
            }
            Err(e)=>return Err(e),
        };
        if !same(&check_file(&lock,uid)?,&file.metadata()?){return Err(invalid());}
        FileExt::try_lock_exclusive(&file).map_err(|_|invalid())?;
        let journal=Self{root,daemon,root_identity:(rm.dev(),rm.ino()),daemon_identity:(dm.dev(),dm.ino()),uid,key,_lock:file};
        journal.check_roots()?;
        // Never silently remove or overwrite crash staging. No request was
        // admitted until the complete record was renamed and directory synced.
        journal.check_staging()?;
        journal.check_draft_staging()?;
        journal.check_encryption_mode()?;
        Ok(journal)
    }
    // Domain separation binds each payload to its purpose and exact directory
    // identities. This is not a trusted external database restore generation.
    fn aad(&self,kind:&str)->io::Result<Vec<u8>>{
        serde_json::to_vec(&("rust-ai-history-v1",kind,self.root.to_str().ok_or_else(invalid)?,
            self.root_identity,self.daemon.to_str().ok_or_else(invalid)?,self.daemon_identity,self.uid)).map_err(|_|invalid())
    }
    fn seal(&self,kind:&str,bytes:&[u8])->io::Result<Zeroizing<Vec<u8>>>{
        let Some(key)=&self.key else{return Ok(Zeroizing::new(bytes.to_vec()));};
        let cipher=XChaCha20Poly1305::new_from_slice(&key[..]).map_err(|_|invalid())?;
        let mut nonce=[0u8;24];getrandom::fill(&mut nonce).map_err(|_|invalid())?;
        let aad=self.aad(kind)?;
        let ciphertext=cipher.encrypt(XNonce::from_slice(&nonce),Payload{msg:bytes,aad:&aad}).map_err(|_|invalid())?;
        let mut sealed=Zeroizing::new(Vec::with_capacity(MAGIC.len()+nonce.len()+ciphertext.len()));
        sealed.extend_from_slice(MAGIC);sealed.extend_from_slice(&nonce);sealed.extend_from_slice(&ciphertext);Ok(sealed)
    }
    fn unseal(&self,kind:&str,bytes:Zeroizing<Vec<u8>>)->io::Result<Zeroizing<Vec<u8>>>{
        let Some(key)=&self.key else{
            if bytes.starts_with(MAGIC){return Err(invalid());}
            return Ok(bytes);
        };
        if bytes.len()<OVERHEAD as usize||!bytes.starts_with(MAGIC){return Err(invalid());}
        let cipher=XChaCha20Poly1305::new_from_slice(&key[..]).map_err(|_|invalid())?;
        let aad=self.aad(kind)?;
        let plain=cipher.decrypt(XNonce::from_slice(&bytes[8..32]),Payload{msg:&bytes[32..],aad:&aad}).map_err(|_|invalid())?;
        Ok(Zeroizing::new(plain))
    }
    fn check_encryption_mode(&self)->io::Result<()>{
        if exists(&self.root.join(MODE_STAGING))?{return Err(invalid());}
        let marker=self.root.join(MODE);
        if exists(&marker)?{
            if !self.encrypted(){return Err(invalid());}
            let bytes=read_private(&marker,self.uid,256)?.ok_or_else(invalid)?;
            if self.unseal("mode",bytes)?.as_slice()!=MODE_VALUE{return Err(invalid());}
            return Ok(());
        }
        if !self.encrypted(){return Ok(());}
        // Never interpret or migrate existing plaintext automatically.
        if exists(&self.root.join(RECORD))?||exists(&self.root.join(DRAFT_RECORD))?{return Err(invalid());}
        let bytes=self.seal("mode",MODE_VALUE)?;
        let temp=self.root.join(MODE_STAGING);
        let mut file=OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temp)?;
        file.write_all(&bytes)?;file.sync_all()?;drop(file);
        fs::rename(&temp,&marker)?;self.sync_root()
    }
    fn verify_mode(&self)->io::Result<()>{
        if exists(&self.root.join(MODE_STAGING))?{return Err(invalid());}
        let marker=self.root.join(MODE);
        if self.encrypted(){
            let bytes=read_private(&marker,self.uid,256)?.ok_or_else(invalid)?;
            if self.unseal("mode",bytes)?.as_slice()!=MODE_VALUE{return Err(invalid());}
        }else if exists(&marker)?{return Err(invalid());}
        Ok(())
    }
    fn read_payload(&self,name:&str,limit:u64)->io::Result<Option<Zeroizing<Vec<u8>>>>{
        self.verify_mode()?;
        let disk_limit=if self.encrypted(){limit+OVERHEAD}else{limit};
        let Some(bytes)=read_private(&self.root.join(name),self.uid,disk_limit)?else{return Ok(None);};
        let plain=self.unseal(name,bytes)?;
        if plain.len() as u64>limit{return Err(invalid());}
        Ok(Some(plain))
    }
    fn check_roots(&self)->io::Result<()>{
        for (path,identity) in [(&self.root,self.root_identity),(&self.daemon,self.daemon_identity)]{
            let m=fs::symlink_metadata(path)?;
            if !m.is_dir()||m.uid()!=self.uid||m.mode()&0o077!=0||(m.dev(),m.ino())!=identity{return Err(invalid());}
        }
        if !same(&check_file(&self.root.join(LOCK),self.uid)?,&self._lock.metadata()?){return Err(invalid());}
        Ok(())
    }
    fn check_staging(&self)->io::Result<()>{
        match fs::symlink_metadata(self.root.join(STAGING)){
            Err(e) if e.kind()==io::ErrorKind::NotFound=>Ok(()),
            _=>Err(invalid()),
        }
    }
    fn sync_root(&self)->io::Result<()>{File::open(&self.root)?.sync_all()}
    fn record(&self,r:&Request)->io::Result<Record>{
        if history::validate_request(r).ok()!=Some(Operation::AppendUser)||r.body.len()>crate::MAX_DRAFT_BYTES{return Err(invalid());}
        Ok(Record{version:1,daemon:self.daemon.to_str().ok_or_else(invalid)?.into(),dev:self.daemon_identity.0,ino:self.daemon_identity.1,
            chat:r.chat.clone(),id:r.message_id.clone(),body:r.body.clone()})
    }
    fn load_records(&self)->io::Result<Vec<Record>>{
        self.check_roots()?;self.check_staging()?;
        let Some(bytes)=self.read_payload(RECORD,SET_LIMIT)?else{return Ok(Vec::new());};
        let stored:Stored=serde_json::from_slice(&bytes).map_err(|_|invalid())?;
        let records=match stored{
            Stored::Legacy(e)=>{
                if bytes.len() as u64>LIMIT||e.sha256!=digest(&e.record)?{return Err(invalid());}
                vec![e.record]
            }
            Stored::Multiple(e)=>{
                if e.set.version!=2||e.sha256!=digest(&e.set)?{return Err(invalid());}
                e.set.records
            }
        };
        if records.is_empty()||records.len()>history::MAX_CHAT_GRANTS{return Err(invalid());}
        for (i,record) in records.iter().enumerate(){
            if records[..i].iter().any(|old|old.chat==record.chat){return Err(invalid());}
            let r=Request{version:history::VERSION,operation:Operation::AppendUser as i32,chat:record.chat.clone(),
                message_id:record.id.clone(),body:record.body.clone(),..Default::default()};
            if self.record(&r)?!=*record||serde_json::to_vec(record).map_err(|_|invalid())?.len() as u64>LIMIT{return Err(invalid());}
        }
        Ok(records)
    }
    pub(super) fn pending_chats(&self)->io::Result<Vec<String>>{
        Ok(self.load_records()?.into_iter().map(|record|record.chat).collect())
    }
    pub(super) fn recover(&self,config:&Config)->io::Result<Option<Frozen>>{
        let Some(record)=self.load_records()?.into_iter().find(|r|r.chat==config.chat().as_str()) else{return Ok(None);};
        let r=config.append_request(&record.id,&record.body).map_err(|_|invalid())?;
        if self.record(&r)?!=record{return Err(invalid());}
        // No composer generation survives a restart; the frozen request does.
        Ok(Some(Frozen{token:None,request:r}))
    }
    fn check_draft_staging(&self)->io::Result<()>{
        match fs::symlink_metadata(self.root.join(DRAFT_STAGING)){
            Err(e) if e.kind()==io::ErrorKind::NotFound=>Ok(()),
            _=>Err(invalid()),
        }
    }
    pub(super) fn load_drafts(&self)->io::Result<Option<Vec<DraftEntry>>>{
        self.check_roots()?;self.check_draft_staging()?;
        let Some(bytes)=self.read_payload(DRAFT_RECORD,DRAFT_LIMIT)?else{return Ok(None);};
        let envelope:DraftEnvelope=serde_json::from_slice(&bytes).map_err(|_|invalid())?;
        let r=envelope.record;
        if envelope.sha256!=draft_digest(&r)?||r.version!=1||r.daemon!=self.daemon.to_str().ok_or_else(invalid)?
            ||(r.dev,r.ino)!=self.daemon_identity||r.entries.is_empty()||r.entries.len()>history::MAX_CHAT_GRANTS
            ||r.entries.iter().any(|e|!e.valid())
            ||r.entries.iter().enumerate().any(|(i,e)|r.entries[..i].iter().any(|old|old.chat==e.chat)){
            return Err(invalid());
        }
        Ok(Some(r.entries))
    }
    pub(super) fn save_drafts(&self,entries:&[DraftEntry])->io::Result<()>{
        self.load_drafts()?;
        if !self.load_records()?.is_empty(){return Err(invalid());}
        let record=DraftRecord{version:1,daemon:self.daemon.to_str().ok_or_else(invalid)?.into(),
            dev:self.daemon_identity.0,ino:self.daemon_identity.1,entries:entries.to_vec()};
        let plain=Zeroizing::new(serde_json::to_vec(&DraftEnvelope{sha256:draft_digest(&record)?,record}).map_err(|_|invalid())?);
        if plain.len() as u64>DRAFT_LIMIT{return Err(invalid());}
        let bytes=self.seal(DRAFT_RECORD,&plain)?;
        let temp=self.root.join(DRAFT_STAGING);
        let mut file=OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temp)?;
        file.write_all(&bytes)?;file.sync_all()?;drop(file);
        // Same exclusive cooperating-client lease as the append journal.
        fs::rename(&temp,self.root.join(DRAFT_RECORD))?;self.sync_root()
    }
    pub(super) fn clear_drafts(&self)->io::Result<()>{
        if self.load_drafts()?.is_some(){fs::remove_file(self.root.join(DRAFT_RECORD))?;}
        self.sync_root()
    }
    fn write_records(&self,records:Vec<Record>)->io::Result<()>{
        if records.is_empty(){return Err(invalid());}
        let set=RecordSet{version:2,records};
        let plain=Zeroizing::new(serde_json::to_vec(&SetEnvelope{sha256:digest(&set)?,set}).map_err(|_|invalid())?);
        if plain.len() as u64>SET_LIMIT{return Err(invalid());}
        let bytes=self.seal(RECORD,&plain)?;
        let temp=self.root.join(STAGING);let target=self.root.join(RECORD);
        let mut file=OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temp)?;
        file.write_all(&bytes)?;file.sync_all()?;drop(file);
        // All cooperating clients hold the exclusive lock. Atomic replacement
        // preserves all other confirmed requests, including on partial failure.
        fs::rename(&temp,&target)?;self.sync_root()
    }
    pub(super) fn persist(&self,r:&Request)->io::Result<()>{
        let record=self.record(r)?;
        let mut records=self.load_records()?;
        if let Some(existing)=records.iter().find(|old|old.chat==record.chat){
            if existing!=&record{return Err(invalid());}
            return self.sync_root();
        }
        if records.len()>=history::MAX_CHAT_GRANTS||serde_json::to_vec(&record).map_err(|_|invalid())?.len() as u64>LIMIT{return Err(invalid());}
        // Invalidate any earlier text snapshot before admitting an append.
        self.clear_drafts()?;
        records.push(record);records.sort_by(|a,b|a.chat.cmp(&b.chat));
        self.write_records(records)
    }
    pub(super) fn acknowledge(&self,r:&Request)->io::Result<()>{
        let expected=self.record(r)?;
        let mut records=self.load_records()?;
        if let Some(index)=records.iter().position(|old|old.chat==expected.chat){
            if records[index]!=expected{return Err(invalid());}
            records.remove(index);
            if records.is_empty(){fs::remove_file(self.root.join(RECORD))?;}
            else{return self.write_records(records);}
        }
        self.sync_root()
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    use std::{os::unix::fs::PermissionsExt,sync::Arc};
    fn private()->io::Result<tempfile::TempDir>{let d=tempfile::tempdir()?;fs::set_permissions(d.path(),fs::Permissions::from_mode(0o700))?;Ok(d)}
    fn test_key(dir:&Path,name:&str,value:u8)->io::Result<PathBuf>{
        let path=dir.join(name);let mut f=OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path)?;
        f.write_all(&[value;32])?;f.sync_all()?;Ok(path)
    }
    #[test]fn encrypted_journal_authenticates_mode_records_drafts_and_scope()->io::Result<()>{
        let root=private()?;let daemon=private()?;let keys=private()?;let other_root=private()?;
        let key=test_key(keys.path(),"key",1)?;let wrong=test_key(keys.path(),"wrong",2)?;
        let c=Config{directory:daemon.path().into(),chat:ai_domain::ConversationId::parse("chat").map_err(|_|invalid())?,chats:vec![],journal:None};
        let r=c.append_request("stable","sensitive test content").map_err(|_|invalid())?;
        let entries=vec![DraftEntry{chat:"chat".into(),body:"sensitive draft".into(),title:"One".into(),acknowledged:false}];
        let saved;
        {
            let j=Journal::open_encrypted(root.path(),daemon.path(),&key)?;
            assert!(j.encrypted());j.save_drafts(&entries)?;assert_eq!(j.load_drafts()?,Some(entries.clone()));
            let draft=fs::read(root.path().join(DRAFT_RECORD))?;
            assert!(draft.starts_with(MAGIC));assert!(!draft.windows(15).any(|x|x==b"sensitive draft"));
            assert!(j.unseal(RECORD,Zeroizing::new(draft)).is_err());
            j.persist(&r)?;assert!(j.load_drafts()?.is_none());
            saved=fs::read(root.path().join(RECORD))?;
            assert!(saved.starts_with(MAGIC));assert!(!saved.windows(22).any(|x|x==b"sensitive test content"));
            assert_eq!(j.recover(&c)?.ok_or_else(invalid)?.request,r);
        }
        assert!(Journal::open(root.path(),daemon.path()).is_err());
        assert!(Journal::open_encrypted(root.path(),daemon.path(),&wrong).is_err());
        let j=Journal::open_encrypted(root.path(),daemon.path(),&key)?;
        let marker=fs::read(root.path().join(MODE))?;
        fs::remove_file(root.path().join(MODE))?;
        assert!(j.load_records().is_err());assert!(j.acknowledge(&r).is_err());
        let mut f=OpenOptions::new().write(true).create_new(true).mode(0o600).open(root.path().join(MODE))?;
        f.write_all(&marker)?;f.sync_all()?;drop(f);
        let other=Journal::open_encrypted(other_root.path(),daemon.path(),&key)?;
        assert!(other.unseal(RECORD,Zeroizing::new(saved.clone())).is_err());
        let mut damaged=saved.clone();let last=damaged.last_mut().ok_or_else(invalid)?;*last^=1;
        fs::write(root.path().join(RECORD),damaged)?;assert!(j.load_records().is_err());assert!(j.acknowledge(&r).is_err());
        fs::write(root.path().join(RECORD),saved)?;j.acknowledge(&r)?;assert!(j.pending_chats()?.is_empty());
        drop(j);assert!(Journal::open(root.path(),daemon.path()).is_err());Ok(())
    }
    #[test]fn encryption_refuses_legacy_data_and_keys_inside_journal()->io::Result<()>{
        let root=private()?;let daemon=private()?;let keys=private()?;
        let key=test_key(keys.path(),"key",1)?;let inside=test_key(root.path(),"key",1)?;
        assert!(Journal::open_encrypted(root.path(),daemon.path(),&inside).is_err());
        let c=Config{directory:daemon.path().into(),chat:ai_domain::ConversationId::parse("chat").map_err(|_|invalid())?,chats:vec![],journal:None};
        let r=c.append_request("stable","legacy").map_err(|_|invalid())?;
        {let j=Journal::open(root.path(),daemon.path())?;j.persist(&r)?;}
        assert!(Journal::open_encrypted(root.path(),daemon.path(),&key).is_err());
        let j=Journal::open(root.path(),daemon.path())?;assert_eq!(j.recover(&c)?.ok_or_else(invalid)?.request,r);Ok(())
    }
    #[test]fn journal_reopens_exact_request_and_blocks_wrong_chat_or_concurrent_client()->io::Result<()>{
        let root=private()?;let daemon=private()?;
        let mut c=Config{directory:daemon.path().into(),chat:ai_domain::ConversationId::parse("chat").map_err(|_|invalid())?,chats:vec![],journal:None};
        let r=c.append_request("stable","message").map_err(|_|invalid())?;
        {
            let j=Journal::open(root.path(),daemon.path())?;
            assert!(Journal::open(root.path(),daemon.path()).is_err());
            j.persist(&r)?;j.persist(&r)?;
            let other=c.append_request("other","different").map_err(|_|invalid())?;assert!(j.persist(&other).is_err());
        }
        c.journal=Some(Arc::new(Journal::open(root.path(),daemon.path())?));
        let j=c.journal.as_ref().ok_or_else(invalid)?;
        let f=j.recover(&c)?.ok_or_else(invalid)?;assert_eq!(f.request,r);assert!(f.token.is_none());
        let other=Config{directory:c.directory.clone(),chat:ai_domain::ConversationId::parse("other").map_err(|_|invalid())?,chats:vec![],journal:None};
        assert!(j.recover(&other)?.is_none());j.acknowledge(&r)?;assert!(j.recover(&c)?.is_none());Ok(())
    }
    #[test]fn multi_chat_journal_recovers_legacy_and_multiple_exact_grants()->io::Result<()>{
        let root=private()?;let daemon=private()?;
        let args=|grants:&str|vec!["fixtures".into(),"--history-ipc".into(),
            daemon.path().as_os_str().to_owned(),grants.into(),"--durable-outbox".into(),root.path().as_os_str().to_owned()];
        let (first,second)={
            let (_,Some(mut c))=super::super::split_startup_args(args("a,b"))?else{panic!("config")};
            let first=c.append_request("stable-a","first").map_err(|_|invalid())?;
            // Write a legacy v1 envelope to exercise real backward recovery.
            let j=c.journal.as_ref().ok_or_else(invalid)?;
            let record=j.record(&first)?;
            let bytes=serde_json::to_vec(&Envelope{sha256:digest(&record)?,record}).map_err(|_|invalid())?;
            let mut f=OpenOptions::new().write(true).create_new(true).mode(0o600).open(root.path().join(RECORD))?;
            f.write_all(&bytes)?;f.sync_all()?;drop(f);
            assert!(super::super::Outbox::recover(&c)?.uncertain());
            assert!(c.switch(true));
            let second=c.append_request("stable-b","second").map_err(|_|invalid())?;
            let j=c.journal.as_ref().ok_or_else(invalid)?;
            j.persist(&second)?;j.persist(&second)?;
            assert_eq!(j.pending_chats()?,vec!["a".to_owned(),"b".to_owned()]);
            let bad=c.append_request("other","different").map_err(|_|invalid())?;
            assert!(j.persist(&bad).is_err());assert!(j.acknowledge(&bad).is_err());
            (first,second)
        };
        assert!(super::super::split_startup_args(args("a,c")).is_err());
        let (_,Some(mut c))=super::super::split_startup_args(args("c,b,a"))?else{panic!("config")};
        assert_eq!(c.chat().as_str(),"b");
        assert!(super::super::Outbox::recover(&c)?.uncertain());
        let j=c.journal.as_ref().ok_or_else(invalid)?;
        assert_eq!(j.recover(&c)?.ok_or_else(invalid)?.request,second);
        j.acknowledge(&second)?;
        assert_eq!(j.pending_chats()?,vec!["a".to_owned()]);
        assert!(c.switch(true));assert_eq!(c.chat().as_str(),"a");
        let j=c.journal.as_ref().ok_or_else(invalid)?;
        assert_eq!(j.recover(&c)?.ok_or_else(invalid)?.request,first);
        j.acknowledge(&first)?;assert!(j.pending_chats()?.is_empty());Ok(())
    }
    #[test]fn draft_checkpoint_is_scoped_and_invalidated_before_append()->io::Result<()>{
        let root=private()?;let daemon=private()?;
        let args=|grants:&str|vec!["fixtures".into(),"--history-ipc".into(),
            daemon.path().as_os_str().to_owned(),grants.into(),"--durable-outbox".into(),root.path().as_os_str().to_owned()];
        let entries=vec![DraftEntry{chat:"a".into(),body:"first".into(),title:"One".into(),acknowledged:true},
            DraftEntry{chat:"b".into(),body:"second".into(),title:"Two".into(),acknowledged:false}];
        {
            let (_,Some(c))=super::super::split_startup_args(args("a,b"))?else{panic!("config")};
            c.write_drafts(Some(&entries))?;
            assert_eq!(c.load_drafts()?,Some(entries.clone()));
            assert_eq!(check_file(&root.path().join(DRAFT_RECORD),fs::metadata(root.path())?.uid())?.mode()&0o777,0o600);
        }
        {
            let (_,Some(c))=super::super::split_startup_args(args("a,c"))?else{panic!("config")};
            assert!(c.load_drafts().is_err());assert!(c.write_drafts(None).is_err());
        }
        let (_,Some(c))=super::super::split_startup_args(args("b,a"))?else{panic!("config")};
        assert_eq!(c.load_drafts()?,Some(entries.clone()));
        let r=c.append_request("stable","second").map_err(|_|invalid())?;
        let j=c.journal.as_ref().ok_or_else(invalid)?;
        j.persist(&r)?;
        assert!(c.load_drafts()?.is_none());assert!(c.write_drafts(Some(&entries)).is_err());
        j.acknowledge(&r)?;c.write_drafts(Some(&entries))?;c.write_drafts(None)?;
        assert!(c.load_drafts()?.is_none());Ok(())
    }
    #[test]fn draft_checkpoint_rejects_corruption_and_incomplete_staging()->io::Result<()>{
        let root=private()?;let daemon=private()?;
        let j=Journal::open(root.path(),daemon.path())?;
        fs::write(root.path().join(DRAFT_STAGING),b"partial")?;
        assert!(j.load_drafts().is_err());assert!(j.clear_drafts().is_err());
        fs::remove_file(root.path().join(DRAFT_STAGING))?;
        let mut file=OpenOptions::new().write(true).create_new(true).mode(0o600).open(root.path().join(DRAFT_RECORD))?;
        file.write_all(b"{}")?;assert!(j.load_drafts().is_err());assert!(j.clear_drafts().is_err());Ok(())
    }
    #[test]fn journal_rejects_staging_and_corrupt_record()->io::Result<()>{
        let root=private()?;let daemon=private()?;
        fs::write(root.path().join(STAGING),b"partial")?;assert!(Journal::open(root.path(),daemon.path()).is_err());
        fs::remove_file(root.path().join(STAGING))?;
        let j=Journal::open(root.path(),daemon.path())?;
        let path=root.path().join(RECORD);let mut f=OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
        f.write_all(b"{}")?;assert!(j.load_records().is_err());Ok(())
    }
}
