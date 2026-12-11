//! Review/export existing local result files. No raw text to stdout.
//! All local operations share scheduler/result locks with serve-local.
use super::{Root,Result,Path,Scope,File,Read,directory,private_file,error,output};
use super::local_dispatch::{ResultRecord,result_id};
use super::sealed_result::{Vault,KeySpec,MAX_SEALED,local_worker,fenced_worker};
use zeroize::Zeroizing;
use chacha20poly1305::{XChaCha20Poly1305,XNonce,aead::{Aead,KeyInit,Payload}};
use super::fence_evidence::{self,Observation};
use crate::scheduler::{State,durable::{recovery::{RecoverySession,Action,Attempt},sqlite::SqliteCheckpointStore}};
use serde::{Serialize,Deserialize};
use std::collections::{BTreeMap,BTreeSet};
use std::path::PathBuf;
use crate::scheduler::durable::editor::EditorSession;
use sha2::{Sha256,Digest};
use sqlx::Connection;
use std::{io::{self,Write},fs};

const MAX_RECORD:u64=6*1024*1024;
#[derive(Serialize)]
struct Receipt{sha256:String,bytes:usize,prompt_tokens:u64,completion_tokens:u64,total_tokens:u64,finish:String}
struct Material{raw:Zeroizing<Vec<u8>>,receipt:Receipt}
fn action(a:&str)->Result<Action>{
    match a{"quarantine"=>Ok(Action::Quarantine),"accept"=>Ok(Action::AcceptResult),"fail"=>Ok(Action::Fail),
        "cancel"=>Ok(Action::Cancel),_=>Err("invalid recovery action".into())}
}
fn lock_pair(root:&Path,results:&Path)->Result<(Root,Root)>{
    let r=directory(root)?;let o=directory(results)?;
    if r.starts_with(&o)||o.starts_with(&r){return Err("distinct roots required".into());}
    Ok((Root::lock(&r)?,Root::lock(&o)?))
}
fn validate(raw:Zeroizing<Vec<u8>>,a:&Attempt)->Result<Material>{
    if raw.is_empty()||raw.len() as u64>MAX_RECORD{return Err("result size".into());}
    let r:ResultRecord=serde_json::from_slice(&raw).map_err(|_|"invalid result format")?;
    if r.lease!=a.lease||r.revision!=a.revision||r.text.len()>1024*1024||
        r.prompt_tokens.checked_add(r.completion_tokens)!=Some(r.total_tokens)||r.total_tokens>a.max_tokens||
        !matches!(r.finish.as_str(),"stop"|"length"){return Err("result binding or usage rejected".into());}
    let receipt=Receipt{sha256:format!("{:x}",Sha256::digest(&raw)),bytes:r.text.len(),
        prompt_tokens:r.prompt_tokens,completion_tokens:r.completion_tokens,total_tokens:r.total_tokens,finish:r.finish};
    Ok(Material{raw,receipt})
}
fn read_result(scheduler:&Root,root:&Root,a:&Attempt,vault:&Vault)->Result<Option<Material>>{
    if !vault.accepts_worker(&a.lease.worker){return Err("attempt result mode mismatch".into());}
    let id=result_id(&a.binding_sha256,&a.lease,a.revision)?;
    guard_result(&scheduler.path,&id)?;
    let path=root.path.join(vault.filename(&id));
    match fs::symlink_metadata(&path){
        Ok(_)=>{},
        Err(e) if e.kind()==io::ErrorKind::NotFound=>return Ok(None),
        Err(e)=>return Err(e.into()),
    }
    let m=private_file(&path)?;
    if m.len()==0||m.len()>MAX_SEALED{return Err("result size".into());}
    let mut raw=Vec::new();File::open(&path)?.take(MAX_SEALED+1).read_to_end(&mut raw)?;
    if raw.len() as u64!=m.len(){return Err("result changed".into());}
    Ok(Some(validate(vault.decode(&id,raw)?,a)?))
}
async fn attempt_history(store:&mut SqliteCheckpointStore<'_>,scope:&Scope,a:&mut Attempt)->Result<()>{
    let records=store.attempts(scope,&a.lease.job,a.lease.due_ms).await.map_err(error)?;
    let mut matches=records.iter().filter(|r|r.attempt==a.lease.attempt&&!r.baseline);
    let worker=matches.next().and_then(|r|r.worker.as_deref()).ok_or("attempt worker history unavailable")?;
    if matches.next().is_some()||!local_worker(worker)||
        (a.retained_lease&&a.lease.worker!=worker){return Err("attempt worker history mismatch".into());}
    a.lease.worker=worker.into();Ok(())
}
pub(super) async fn status(root:&Path,scope:Scope,results:&Path,job:&str,due:u64,key:Option<&KeySpec>)->Result<()>{
    let (root,results)=lock_pair(root,results)?;
    let vault=Vault::open(&root,&results,&scope,key)?;
    let mut conn=root.connect(false,true).await?;
    let store=SqliteCheckpointStore::open(&mut conn).await.map_err(error)?;
    let q=RecoverySession::open(store,scope.clone()).await.map_err(error)?;
    let mut a=q.attempt(job,due).map_err(error)?;drop(q);
    let mut store=SqliteCheckpointStore::open(&mut conn).await.map_err(error)?;
    attempt_history(&mut store,&scope,&mut a).await?;
    let m=read_result(&root,&results,&a,&vault)?;
    let fence=observe_fence(&root,&a)?;
    output(&serde_json::json!({"fence":fence,"attempt":a,"result":m.as_ref().map(|m|&m.receipt),"authenticated_with_local_key":vault.sealed()&&m.is_some(),"product_identity_verified":false}))?;
    drop(store);conn.close().await?;Ok(())
}
pub(super) async fn export(root:&Path,scope:Scope,results:&Path,job:&str,due:u64,expected:&str,destination:&Path,key:Option<&KeySpec>)->Result<()>{
    let (root,results)=lock_pair(root,results)?;
    let vault=Vault::open(&root,&results,&scope,key)?;
    let parent=directory(destination.parent().filter(|p|!p.as_os_str().is_empty()).unwrap_or(Path::new(".")))?;
    for p in [&root.path,&results.path]{if parent.starts_with(p)||p.starts_with(&parent){return Err("export root overlaps".into());}}
    let path=parent.join(destination.file_name().ok_or("invalid destination")?);
    let mut conn=root.connect(false,true).await?;
    let store=SqliteCheckpointStore::open(&mut conn).await.map_err(error)?;
    let q=RecoverySession::open(store,scope.clone()).await.map_err(error)?;
    let mut a=q.attempt(job,due).map_err(error)?;drop(q);
    if a.state!=State::Succeeded{return Err("export requires reconciled success".into());}
    let mut store=SqliteCheckpointStore::open(&mut conn).await.map_err(error)?;
    attempt_history(&mut store,&scope,&mut a).await?;
    let m=read_result(&root,&results,&a,&vault)?.ok_or("missing result")?;
    if m.receipt.sha256!=expected{return Err("result changed".into());}
    let mut t=tempfile::NamedTempFile::new_in(&parent)?;t.write_all(&m.raw)?;t.as_file().sync_all()?;
    t.persist_noclobber(path).map_err(|_|"destination exists or publication failed")?;
    #[cfg(unix)] File::open(parent)?.sync_all()?;
    output(&m.receipt)?;drop(store);conn.close().await?;Ok(())
}
fn observe_fence(root:&Root,a:&Attempt)->Result<Observation>{
    let id=result_id(&a.binding_sha256,&a.lease,a.revision)?;
    fence_evidence::observe(&root.path,&id)
}
pub(super) async fn recover(root:&Path,scope:Scope,results:&Path,job:&str,due:u64,action_name:&str,expected:Option<&str>,key:Option<&KeySpec>)->Result<()>{
    let action=action(action_name)?;
    let (root,results)=lock_pair(root,results)?;
    let vault=Vault::open(&root,&results,&scope,key)?;
    let mut conn=root.connect(false,expected.is_none()).await?;
    let store=SqliteCheckpointStore::open(&mut conn).await.map_err(error)?;
    let q=RecoverySession::open(store,scope.clone()).await.map_err(error)?;
    let mut a=q.attempt(job,due).map_err(error)?;drop(q);
    let mut store=SqliteCheckpointStore::open(&mut conn).await.map_err(error)?;
    attempt_history(&mut store,&scope,&mut a).await?;
    let m=read_result(&root,&results,&a,&vault)?;
    let fence=observe_fence(&root,&a)?;
    if action!=Action::Quarantine&&fence==Observation::Live{return Err("known cgroup still populated; cannot release lease".into());}
    // Missing evidence is not proof of absence. Recovery still requires
    // independent operator confirmation, even with an empty observation.
    let result_sha=m.as_ref().map(|m|m.receipt.sha256.as_str());
    let mut q=RecoverySession::open(store,scope).await.map_err(error)?;
    if q.attempt(job,due).map_err(error)?!=a{return Err("checkpoint changed".into());}
    let review=match expected{
        None=>q.preview(job,due,action,result_sha).map_err(error)?,
        Some(expected)=>q.apply(job,due,action,result_sha,expected,true).await.map_err(error)?,
    };
    output(&serde_json::json!({"review":review,"applied":expected.is_some(),"result":m.as_ref().map(|m|&m.receipt),
        "authenticated_with_local_key":vault.sealed()&&m.is_some(),"fence":fence,"fenced_worker":fenced_worker(&a.lease.worker),"physical_release_verified_by_program":false}))?;
    drop(q);conn.close().await?;Ok(())
}
// A4: explicitly selected sealed terminal results, copy only. An archive
// receipt is not a deletion permit or proof of a physical worker exit.
const ARCHIVE_MARKER:&str="result-retention.v1.json";
const MAX_ARCHIVE_META:u64=128*1024;
const MAX_ARCHIVE_RECORDS:usize=64;
#[derive(Debug,Clone,PartialEq,Eq,PartialOrd,Ord,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection{job:String,due_ms:u64}
#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct ArchiveEntry{
    selection:Selection,id:String,attempt:u32,revision:[u8;32],
    ciphertext_sha256:String,payload_sha256:String,bytes:u64,
}
#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct ArchiveManifest{
    version:u32,scheduler:PathBuf,source:PathBuf,destination:PathBuf,
    owner:String,workspace:String,project:Option<String>,conversation:Option<String>,
    key_sha256:String,generation:u64,entries:Vec<ArchiveEntry>,
}
fn archive_hash(raw:&[u8])->String{format!("{:x}",Sha256::digest(raw))}
fn archive_read(path:&Path,max:u64)->Result<Vec<u8>>{
    let m=private_file(path)?;
    if m.len()==0||m.len()>max{return Err("archive record size".into());}
    let mut raw=Vec::new();File::open(path)?.take(max+1).read_to_end(&mut raw)?;
    if raw.len() as u64!=m.len()||raw.len() as u64>max{return Err("archive record changed".into());}
    Ok(raw)
}
fn archive_publish(path:&Path,raw:&[u8])->Result<()>{
    let parent=path.parent().ok_or("archive parent missing")?;
    let mut t=tempfile::NamedTempFile::new_in(parent)?;
    t.write_all(raw)?;t.as_file().sync_all()?;
    t.persist_noclobber(path).map_err(|_|"archive publication failed or exists")?;
    #[cfg(unix)] File::open(parent)?.sync_all()?;
    Ok(())
}
fn archive_selection(mut rows:Vec<Selection>)->Result<Vec<Selection>>{
    if rows.is_empty()||rows.len()>MAX_ARCHIVE_RECORDS{return Err("archive selection limit".into());}
    rows.sort();
    if rows.windows(2).any(|p|p[0]==p[1]){return Err("duplicate archive selection".into());}
    Ok(rows)
}
fn archive_context(root:&Root,source:&Root,target:&Root,scope:&Scope,key:&KeySpec,generation:u64,entries:Vec<ArchiveEntry>)->ArchiveManifest{
    ArchiveManifest{version:1,scheduler:root.path.clone(),source:source.path.clone(),destination:target.path.clone(),
        owner:scope.owner.as_str().into(),workspace:scope.workspace.as_str().into(),
        project:scope.project.as_ref().map(|p|p.as_str().into()),conversation:scope.conversation.as_ref().map(|p|p.as_str().into()),
        key_sha256:key.sha256.clone(),generation,entries}
}
async fn archive_attempts(root:&Root,scope:&Scope,rows:&[Selection])->Result<(u64,Vec<Attempt>)>{
    let mut conn=root.connect(false,true).await?;
    let store=SqliteCheckpointStore::open(&mut conn).await.map_err(error)?;
    let editor=EditorSession::open(store,scope.clone()).await.map_err(error)?;
    let generation=editor.generation();drop(editor);
    let store=SqliteCheckpointStore::open(&mut conn).await.map_err(error)?;
    let q=RecoverySession::open(store,scope.clone()).await.map_err(error)?;
    let mut attempts=Vec::new();
    for row in rows{
        let a=q.attempt(&row.job,row.due_ms).map_err(error)?;
        if a.state!=State::Succeeded||a.retained_lease||a.generation!=generation{
            return Err("archive requires reconciled terminal success".into());
        }
        attempts.push(a);
    }
    drop(q);
    let mut store=SqliteCheckpointStore::open(&mut conn).await.map_err(error)?;
    for a in &mut attempts{attempt_history(&mut store,scope,a).await?;}
    drop(store);conn.close().await?;
    Ok((generation,attempts))
}
fn archive_entry(scheduler:&Path,path:&Path,vault:&Vault,selection:&Selection,a:&Attempt)->Result<(ArchiveEntry,Vec<u8>)>{
    if !vault.sealed()||!vault.accepts_worker(&a.lease.worker){return Err("archive requires sealed attempt mode".into());}
    let id=result_id(&a.binding_sha256,&a.lease,a.revision)?;
    guard_result(scheduler,&id)?;
    let raw=archive_read(&path.join(vault.filename(&id)),MAX_SEALED)?;
    let m=validate(vault.decode(&id,raw.clone())?,a)?;
    let entry=ArchiveEntry{selection:selection.clone(),id,attempt:a.lease.attempt,revision:a.revision,
        ciphertext_sha256:archive_hash(&raw),payload_sha256:m.receipt.sha256,bytes:raw.len() as u64};
    Ok((entry,raw))
}
fn archive_files(root:&Path,entries:&[ArchiveEntry],marker:&[u8],complete:bool)->Result<()>{
    let mut expected=BTreeMap::new();
    for e in entries{
        super::digest(&e.id)?;super::digest(&e.ciphertext_sha256)?;
        if expected.insert(format!("{}.sealed",e.id),e).is_some(){return Err("duplicate archive result ID".into());}
    }
    let mut seen=BTreeSet::new();let mut published=false;
    for item in fs::read_dir(root)?{
        let item=item?;let p=item.path();private_file(&p)?;
        let name=item.file_name().into_string().map_err(|_|"invalid archive filename")?;
        if name=="scheduler-editor.lock"{continue;}
        if name==ARCHIVE_MARKER{
            if archive_read(&p,MAX_ARCHIVE_META)?!=marker{return Err("archive manifest conflict".into());}
            published=true;continue;
        }
        let e=expected.get(&name).ok_or("unexpected archive file")?;
        let raw=archive_read(&p,MAX_SEALED)?;
        if raw.len() as u64!=e.bytes||archive_hash(&raw)!=e.ciphertext_sha256{return Err("archive ciphertext conflict".into());}
        seen.insert(name);
    }
    if (complete||published)&&(seen.len()!=expected.len()||!published){
        return Err("incomplete published archive".into());
    }
    Ok(())
}
/// Preview and apply use current quiescent DB state, exact attempt history,
/// private roots and ciphertext hashes. Verify uses the pinned manifest and
/// current attempt history without reading the original result payloads.
pub(super) async fn archive(root:&Path,scope:Scope,source:&Path,destination:&Path,key:&KeySpec,
    selection:Option<&Path>,expected:Option<&str>)->Result<()>{
    if let Some(h)=expected{super::digest(h)?;}
    let r=directory(root)?;let s=directory(source)?;let d=directory(destination)?;
    let dirs=[r.as_path(),s.as_path(),d.as_path()];
    for (i,p) in dirs.iter().enumerate(){for q in &dirs[i+1..]{if p.starts_with(q)||q.starts_with(p){return Err("distinct archive roots required".into());}}}
    super::sealed_result::validate_key_location(key,&dirs)?;
    let root=Root::lock(&r)?;let source=Root::lock(&s)?;let target=Root::lock(&d)?;
    let vault=Vault::open(&root,&source,&scope,Some(key))?;
    let marker_path=target.path.join(ARCHIVE_MARKER);
    if selection.is_none(){
        let expected=expected.ok_or("archive verification requires manifest digest")?;
        let raw=archive_read(&marker_path,MAX_ARCHIVE_META)?;
        if archive_hash(&raw)!=expected{return Err("archive manifest digest mismatch".into());}
        let manifest:ArchiveManifest=serde_json::from_slice(&raw)?;
        let rows=archive_selection(manifest.entries.iter().map(|e|e.selection.clone()).collect())?;
        let (generation,attempts)=archive_attempts(&root,&scope,&rows).await?;
        if generation<manifest.generation{return Err("scheduler generation regressed".into());}
        let mut entries=Vec::new();
        for (row,a) in rows.iter().zip(&attempts){entries.push(archive_entry(&root.path,&target.path,&vault,row,a)?.0);}
        let check=archive_context(&root,&source,&target,&scope,key,manifest.generation,entries);
        if check!=manifest||serde_json::to_vec(&check)?!=raw{return Err("archive context or attempt changed".into());}
        archive_files(&target.path,&manifest.entries,&raw,true)?;
        return output(&serde_json::json!({"manifest_sha256":expected,"records":manifest.entries.len(),
            "verified":true,"original_payloads_read":false,"deletion_authorized":false,"product_identity_verified":false}));
    }
    let selection=selection.ok_or("selection required")?;
    directory(selection.parent().filter(|p|!p.as_os_str().is_empty()).unwrap_or(Path::new(".")))?;
    let rows=archive_selection(serde_json::from_slice(&archive_read(selection,MAX_ARCHIVE_META)?)?)?;
    let (generation,attempts)=archive_attempts(&root,&scope,&rows).await?;
    let mut entries=Vec::new();
    for (row,a) in rows.iter().zip(&attempts){entries.push(archive_entry(&root.path,&source.path,&vault,row,a)?.0);}
    let manifest=archive_context(&root,&source,&target,&scope,key,generation,entries);
    let raw=serde_json::to_vec(&manifest)?;
    if raw.len() as u64>MAX_ARCHIVE_META{return Err("archive manifest size".into());}
    let review=archive_hash(&raw);
    archive_files(&target.path,&manifest.entries,&raw,false)?;
    if let Some(expected)=expected{
        if expected!=review{return Err("archive review changed".into());}
        for ((row,a),entry) in rows.iter().zip(&attempts).zip(&manifest.entries){
            let (check,bytes)=archive_entry(&root.path,&source.path,&vault,row,a)?;
            if &check!=entry{return Err("source result changed".into());}
            let dst=target.path.join(vault.filename(&entry.id));
            match fs::symlink_metadata(&dst){
                Ok(_)=>{if archive_read(&dst,MAX_SEALED)?!=bytes{return Err("archive collision".into());}},
                Err(e) if e.kind()==io::ErrorKind::NotFound=>archive_publish(&dst,&bytes)?,
                Err(e)=>return Err(e.into()),
            }
            if archive_entry(&root.path,&target.path,&vault,row,a)?.0!=*entry{return Err("archive roundtrip failed".into());}
        }
        match fs::symlink_metadata(&marker_path){
            Ok(_)=>{if archive_read(&marker_path,MAX_ARCHIVE_META)?!=raw{return Err("archive manifest conflict".into());}},
            Err(e) if e.kind()==io::ErrorKind::NotFound=>archive_publish(&marker_path,&raw)?,
            Err(e)=>return Err(e.into()),
        }
        archive_files(&target.path,&manifest.entries,&raw,true)?;
    }
    output(&serde_json::json!({"manifest_sha256":review,"generation":generation,"records":manifest.entries.len(),
        "bytes":manifest.entries.iter().map(|e|e.bytes).sum::<u64>(),"copied":expected.is_some(),
        "source_preserved":true,"deletion_authorized":false,"retention":"until_manual_deletion"}))
}
// A4 manual deletion of a single, reconciled, sealed result. The tombstone
// resides in the scheduler root, not in the replaceable result vault. Any
// marker (even malformed) blocks ordinary result access; deletion/resume
// additionally authenticates the exact intent. Cooperating writers only.
const TOMBSTONE_PREFIX:&str="result-deleted-";
const MAX_TOMBSTONES:usize=4096;
const MAX_TOMBSTONE_BYTES:u64=16384;
#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct DeletePlan{
    version:u32,scheduler:PathBuf,source:PathBuf,
    owner:String,workspace:String,project:Option<String>,conversation:Option<String>,
    key_sha256:String,generation:u64,entry:ArchiveEntry,
}
#[derive(Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Tombstone{plan:DeletePlan,nonce:[u8;24],tag:[u8;16]}
fn tombstone_path(root:&Path,id:&str)->Result<PathBuf>{
    super::digest(id)?;Ok(root.join(format!("{TOMBSTONE_PREFIX}{id}.json")))
}
pub(super) fn guard_result(root:&Path,id:&str)->Result<()>{
    match fs::symlink_metadata(tombstone_path(root,id)?){
        Ok(_)=>Err("result blocked by manual-deletion tombstone".into()),
        Err(e) if e.kind()==io::ErrorKind::NotFound=>Ok(()),
        Err(e)=>Err(e.into()),
    }
}
fn tombstone_limit(root:&Path)->Result<()>{
    let mut count=0;
    for e in fs::read_dir(root)?{
        let e=e?;let name=e.file_name();
        if let Some(name)=name.to_str().filter(|n|n.starts_with(TOMBSTONE_PREFIX)){
            let id=name.strip_prefix(TOMBSTONE_PREFIX).and_then(|n|n.strip_suffix(".json")).ok_or("invalid tombstone filename")?;
            super::digest(id)?;private_file(&e.path())?;
            count+=1;if count>=MAX_TOMBSTONES{return Err("result tombstone capacity; no automatic removal".into());}
        }
    }
    Ok(())
}
fn delete_digest(plan:&DeletePlan)->Result<String>{
    Ok(archive_hash(&serde_json::to_vec(&("rustollama-result-delete-plan-v1",plan))?))
}
fn tombstone_aad(plan:&DeletePlan)->Result<Vec<u8>>{
    Ok(serde_json::to_vec(&("rustollama-result-tombstone-v1",plan))?)
}
impl Tombstone{
    fn create(plan:DeletePlan,key:&[u8;32])->Result<Self>{
        let cipher=XChaCha20Poly1305::new_from_slice(key).map_err(|_|"invalid tombstone key")?;
        let mut nonce=[0_u8;24];getrandom::fill(&mut nonce).map_err(|_|"OS randomness unavailable")?;
        let tag=cipher.encrypt(XNonce::from_slice(&nonce),Payload{msg:&[],aad:&tombstone_aad(&plan)?})
            .map_err(|_|"tombstone authentication failed")?;
        Ok(Self{plan,nonce,tag:tag.try_into().map_err(|_|"invalid tombstone tag")?})
    }
    fn verify(&self,key:&[u8;32])->Result<()>{
        let cipher=XChaCha20Poly1305::new_from_slice(key).map_err(|_|"invalid tombstone key")?;
        let plain=cipher.decrypt(XNonce::from_slice(&self.nonce),Payload{msg:&self.tag,aad:&tombstone_aad(&self.plan)?})
            .map_err(|_|"tombstone authentication failed")?;
        if !plain.is_empty(){return Err("invalid tombstone payload".into());}Ok(())
    }
}
fn delete_context(root:&Root,source:&Root,scope:&Scope,key:&KeySpec,generation:u64,entry:ArchiveEntry)->DeletePlan{
    DeletePlan{version:1,scheduler:root.path.clone(),source:source.path.clone(),
        owner:scope.owner.as_str().into(),workspace:scope.workspace.as_str().into(),
        project:scope.project.as_ref().map(|p|p.as_str().into()),conversation:scope.conversation.as_ref().map(|p|p.as_str().into()),
        key_sha256:key.sha256.clone(),generation,entry}
}
fn delete_material(source:&Path,vault:&Vault,row:&Selection,a:&Attempt)->Result<ArchiveEntry>{
    // Deliberate exception to guard_result: only the confirmed deletion
    // consumer may authenticate an already blocked file for exact removal.
    if !vault.sealed()||!vault.accepts_worker(&a.lease.worker){return Err("delete requires sealed attempt mode".into());}
    let id=result_id(&a.binding_sha256,&a.lease,a.revision)?;
    let raw=archive_read(&source.join(vault.filename(&id)),MAX_SEALED)?;
    let m=validate(vault.decode(&id,raw.clone())?,a)?;
    Ok(ArchiveEntry{selection:row.clone(),id,attempt:a.lease.attempt,revision:a.revision,
        ciphertext_sha256:archive_hash(&raw),payload_sha256:m.receipt.sha256,bytes:raw.len() as u64})
}
fn file_present(p:&Path)->Result<bool>{
    match fs::symlink_metadata(p){
        Ok(_)=>{private_file(p)?;Ok(true)},
        Err(e) if e.kind()==io::ErrorKind::NotFound=>Ok(false),
        Err(e)=>Err(e.into()),
    }
}
fn remove_reviewed(path:&Path,expected:&ArchiveEntry)->Result<()>{
    let raw=archive_read(path,MAX_SEALED)?;
    if raw.len() as u64!=expected.bytes||archive_hash(&raw)!=expected.ciphertext_sha256{
        return Err("result ciphertext changed; deletion blocked".into());
    }
    fs::remove_file(path)?;
    #[cfg(unix)] File::open(path.parent().ok_or("result parent missing")?)?.sync_all()?;
    if file_present(path)?{return Err("result still present".into());}Ok(())
}
/// preview: no mutation beyond cooperative locks. apply: exact reviewed
/// intent, then unlink one matching ciphertext. Existing intent is never
/// removed; a crash or reintroduced file remains blocked. No remote purge.
pub(super) async fn delete_result(root:&Path,scope:Scope,source:&Path,key:&KeySpec,job:&str,due:u64,
    expected:Option<&str>,status_only:bool)->Result<()>{
    if let Some(h)=expected{super::digest(h)?;}
    let (root,source)=lock_pair(root,source)?;
    let vault=Vault::open(&root,&source,&scope,Some(key))?;
    let material_key=super::sealed_result::key(key,&[root.path.as_path(),source.path.as_path()])?;
    let row=Selection{job:job.into(),due_ms:due};
    let (generation,attempts)=archive_attempts(&root,&scope,std::slice::from_ref(&row)).await?;
    let a=attempts.first().ok_or("missing delete attempt")?;
    if !vault.sealed()||!vault.accepts_worker(&a.lease.worker){return Err("delete requires sealed attempt mode".into());}
    let id=result_id(&a.binding_sha256,&a.lease,a.revision)?;
    let marker=tombstone_path(&root.path,&id)?;
    let payload=source.path.join(vault.filename(&id));
    let existing=file_present(&marker)?;
    let present=file_present(&payload)?;
    let plan=if existing{
        let t:Tombstone=serde_json::from_slice(&archive_read(&marker,MAX_TOMBSTONE_BYTES)?)?;
        t.verify(&material_key)?;
        let p=t.plan;
        if generation<p.generation||p.entry.id!=id||p.entry.selection!=row||p.entry.attempt!=a.lease.attempt||p.entry.revision!=a.revision||
            p!=delete_context(&root,&source,&scope,key,p.generation,p.entry.clone()){
            return Err("tombstone context mismatch".into());
        }
        // A resurrected exact ciphertext may be removed by explicit resume;
        // a different ciphertext remains blocked, even under the same ID.
        if present&&delete_material(&source.path,&vault,&row,a)?!=p.entry{
            return Err("blocked result differs from deletion intent".into());
        }
        p
    }else{
        if status_only{return output(&serde_json::json!({"id":id,"tombstoned":false,"payload_present":present}));}
        if !present{return Err("result missing without tombstone".into());}
        tombstone_limit(&root.path)?;
        delete_context(&root,&source,&scope,key,generation,delete_material(&source.path,&vault,&row,a)?)
    };
    let review=delete_digest(&plan)?;
    if let Some(expected)=expected{
        if expected!=review{return Err("delete review changed".into());}
        if !existing{
            let t=Tombstone::create(plan.clone(),&material_key)?;
            let raw=serde_json::to_vec(&t)?;
            if raw.len() as u64>MAX_TOMBSTONE_BYTES{return Err("tombstone size".into());}
            archive_publish(&marker,&raw)?;
        }
        // Always authenticate persisted intent before removal, including
        // after an interrupted invocation.
        let t:Tombstone=serde_json::from_slice(&archive_read(&marker,MAX_TOMBSTONE_BYTES)?)?;
        t.verify(&material_key)?;
        if t.plan!=plan{return Err("persisted deletion intent changed".into());}
        if file_present(&payload)?{
            if delete_material(&source.path,&vault,&row,a)?!=plan.entry{return Err("result changed after intent".into());}
            remove_reviewed(&payload,&plan.entry)?;
        }
    }
    let blocked=file_present(&marker)?;let remains=file_present(&payload)?;
    output(&serde_json::json!({"review_sha256":review,"id":id,"generation":plan.generation,
        "ciphertext_sha256":plan.entry.ciphertext_sha256,"bytes":plan.entry.bytes,
        "tombstoned":blocked,"payload_present":remains,"state":if blocked{if remains{"blocked_payload_present"}else{"locally_absent"}}else{"preview"},
        "applied":expected.is_some(),"historical_reference_preserved":true,"external_copies_removed":false,
        "secure_erase":false,"key_deleted":false}))
}
#[cfg(test)]
mod tests{
    use super::*;
    use crate::scheduler::Lease;
    fn delete_fixture()->DeletePlan{
        DeletePlan{version:1,scheduler:"scheduler".into(),source:"source".into(),owner:"o".into(),workspace:"w".into(),
            project:None,conversation:None,key_sha256:"b".repeat(64),generation:3,
            entry:ArchiveEntry{selection:Selection{job:"j".into(),due_ms:1},id:"a".repeat(64),attempt:1,
                revision:[1;32],ciphertext_sha256:archive_hash(b"sealed"),payload_sha256:"c".repeat(64),bytes:6}}
    }
    #[test]
    fn tombstone_authenticates_context_and_key()->Result<()>{
        let p=delete_fixture();let mut t=Tombstone::create(p.clone(),&[7;32])?;
        t.verify(&[7;32])?;assert!(t.verify(&[8;32]).is_err());
        t.plan.generation+=1;assert_ne!(delete_digest(&t.plan)?,delete_digest(&p)?);
        assert!(t.verify(&[7;32]).is_err());Ok(())
    }
    #[test]
    fn marker_blocks_access_even_if_malformed_or_payload_resurrected()->Result<()>{
        let d=tempfile::tempdir()?;let p=delete_fixture();
        let marker=tombstone_path(d.path(),&p.entry.id)?;
        guard_result(d.path(),&p.entry.id)?;
        archive_publish(&marker,b"invalid")?;
        assert!(guard_result(d.path(),&p.entry.id).is_err());
        let payload=d.path().join("payload");archive_publish(&payload,b"sealed")?;
        remove_reviewed(&payload,&p.entry)?;
        assert!(!payload.exists());assert!(marker.exists());
        archive_publish(&payload,b"sealed")?;
        assert!(guard_result(d.path(),&p.entry.id).is_err());Ok(())
    }
    #[test]
    fn deletion_refuses_changed_ciphertext()->Result<()>{
        let d=tempfile::tempdir()?;let p=delete_fixture();let path=d.path().join("payload");
        archive_publish(&path,b"altered")?;
        assert!(remove_reviewed(&path,&p.entry).is_err());assert!(path.exists());Ok(())
    }
    #[test]
    fn archive_selection_is_bounded_sorted_and_unique()->Result<()>{
        let a=Selection{job:"a".into(),due_ms:1};let b=Selection{job:"b".into(),due_ms:0};
        assert_eq!(archive_selection(vec![b.clone(),a.clone()])?,vec![a.clone(),b]);
        assert!(archive_selection(vec![a.clone(),a]).is_err());
        assert!(archive_selection(vec![]).is_err());Ok(())
    }
    #[test]
    fn archive_rejects_tampering_and_incomplete_publication()->Result<()>{
        let d=tempfile::tempdir()?;
        let e=ArchiveEntry{selection:Selection{job:"a".into(),due_ms:1},id:"a".repeat(64),attempt:1,
            revision:[1;32],ciphertext_sha256:archive_hash(b"sealed"),payload_sha256:"b".repeat(64),bytes:6};
        let p=d.path().join(format!("{}.sealed",e.id));
        let m=d.path().join(ARCHIVE_MARKER);
        archive_files(d.path(),std::slice::from_ref(&e),b"manifest",false)?;
        archive_publish(&m,b"manifest")?;
        assert!(archive_files(d.path(),std::slice::from_ref(&e),b"manifest",false).is_err());
        archive_publish(&p,b"sealed")?;
        archive_files(d.path(),std::slice::from_ref(&e),b"manifest",true)?;
        fs::write(&p,b"broken")?;
        assert!(archive_files(d.path(),&[e],b"manifest",true).is_err());Ok(())
    }
    #[test]
    fn result_requires_exact_attempt_revision_and_budget()->Result<()>{
        let a=Attempt{generation:3,lease:Lease{job:"j".into(),due_ms:10,attempt:1,worker:"local-probe".into()},
            revision:[1;32],binding_sha256:"a".repeat(64),max_tokens:5,state:State::Unknown,retained_lease:true};
        let r=ResultRecord{lease:a.lease.clone(),revision:a.revision,text:"abc".into(),prompt_tokens:2,completion_tokens:3,total_tokens:5,finish:"stop".into()};
        let raw=Zeroizing::new(serde_json::to_vec(&r)?);
        assert_eq!(validate(raw.clone(),&a)?.receipt.bytes,3);
        let mut wrong=a.clone();wrong.lease.attempt=2;assert!(validate(raw.clone(),&wrong).is_err());
        wrong=a.clone();wrong.revision=[2;32];assert!(validate(raw.clone(),&wrong).is_err());
        wrong=a;wrong.max_tokens=4;assert!(validate(raw,&wrong).is_err());Ok(())
    }
}
