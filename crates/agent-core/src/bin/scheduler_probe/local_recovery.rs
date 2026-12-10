//! Review/export existing local result files. No raw text to stdout.
//! All local operations share scheduler/result locks with serve-local.
use super::{Root,Result,Path,Scope,File,Read,directory,private_file,error,output};
use super::local_dispatch::{ResultRecord,result_id};
use super::sealed_result::{Vault,KeySpec,MAX_SEALED,local_worker,fenced_worker};
use zeroize::Zeroizing;
use super::fence_evidence::{self,Observation};
use crate::scheduler::{State,durable::{recovery::{RecoverySession,Action,Attempt},sqlite::SqliteCheckpointStore}};
use serde::Serialize;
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
fn read_result(root:&Root,a:&Attempt,vault:&Vault)->Result<Option<Material>>{
    if !vault.accepts_worker(&a.lease.worker){return Err("attempt result mode mismatch".into());}
    let id=result_id(&a.binding_sha256,&a.lease,a.revision)?;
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
    let m=read_result(&results,&a,&vault)?;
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
    let m=read_result(&results,&a,&vault)?.ok_or("missing result")?;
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
    let m=read_result(&results,&a,&vault)?;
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
#[cfg(test)]
mod tests{
    use super::*;
    use crate::scheduler::Lease;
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
