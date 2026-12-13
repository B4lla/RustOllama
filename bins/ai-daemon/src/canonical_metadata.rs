//! Read-only canonical F01 metadata, not physical CAS or scheduler authority.
use ai_domain::JobId;
use ai_persistence::{CasNamespace,Instance,PreferenceScope,StoreError};
use serde_json::{json,Value};
use std::{ffi::OsString,path::Path};

const HELP:&str="lab-canonical-metadata <data> <global|workspace|project|session> <scope-id> cas <model|attachment|revision|artifact> <after|-> <limit>\nlab-canonical-metadata <data> <scope-kind> <scope-id> schedules <after-job|-> <limit>\nlab-canonical-metadata <data> <scope-kind> <scope-id> occurrences <job> <after-ms|-> <limit>\nlab-canonical-metadata <data> workspace <id> workspace-head\nlab-canonical-metadata <data> global global model-revisions <model> <after-revision> <limit>";
fn arg(raw:&OsString)->Result<&str,StoreError>{raw.to_str().ok_or(StoreError::InvalidScope)}
fn limit(raw:&OsString)->Result<u32,StoreError>{
    let n=crate::parse_number::<u32>(raw)?;
    if !(1..=64).contains(&n){return Err(StoreError::InvalidScope);}Ok(n)
}
fn namespace(raw:&OsString)->Result<CasNamespace,StoreError>{
    match arg(raw)?{"model"=>Ok(CasNamespace::Model),"attachment"=>Ok(CasNamespace::Attachment),
        "revision"=>Ok(CasNamespace::Revision),"artifact"=>Ok(CasNamespace::Artifact),_=>Err(StoreError::InvalidScope)}
}
fn optional(raw:&OsString)->Result<Option<&str>,StoreError>{let s=arg(raw)?;Ok((s!="-").then_some(s))}
fn hex(hash:[u8;32])->String{hash.iter().map(|b|format!("{b:02x}")).collect::<Vec<_>>().join("")}

async fn inspect(db:&Instance,uid:u32,scope:&PreferenceScope,query:&[OsString])->Result<Value,StoreError>{
    match query{
        [cmd,ns,after,size] if cmd=="cas"=>{
            let page=db.list_cas_references(uid,scope,namespace(ns)?,optional(after)?,limit(size)?).await?;
            let records:Vec<_>=page.records.into_iter().map(|r|json!({
                "id":r.object.id,"hash":r.hash.map(hex),"bytes":r.bytes,"created_ms":r.created_ms,
                "deleted_ms":r.deleted_ms,"pinned":r.pinned,"unreleased_leases":r.unreleased_leases
            })).collect();
            Ok(json!({"kind":"cas","namespace":arg(ns)?,"records":records,"next":page.next}))
        }
        [cmd,after,size] if cmd=="schedules"=>{
            let after=optional(after)?.map(JobId::parse).transpose().map_err(|_|StoreError::InvalidScope)?;
            let page=db.list_scheduled_jobs(uid,scope,after.as_ref(),limit(size)?).await?;
            let records:Vec<_>=page.records.into_iter().map(|r|json!({
                "id":r.id.as_str(),"paused":r.paused,"deleted_ms":r.deleted_ms,"revision":r.revision,"created_ms":r.created_ms
            })).collect();
            Ok(json!({"kind":"schedules","records":records,"next":page.next.as_ref().map(JobId::as_str)}))
        }
        [cmd,job,after,size] if cmd=="occurrences"=>{
            let job=JobId::parse(arg(job)?).map_err(|_|StoreError::InvalidScope)?;
            let after=optional(after)?.map(str::parse::<u64>).transpose().map_err(|_|StoreError::InvalidScope)?;
            let page=db.list_schedule_occurrences(uid,scope,&job,after,limit(size)?).await?;
            let records:Vec<_>=page.records.into_iter().map(|r|json!({
                "due_ms":r.due_ms,"revision":r.revision,"latest_start_ms":r.latest_start_ms,"expires_ms":r.expires_ms,
                "state":format!("{:?}",r.state),"attempts":r.attempts
            })).collect();
            Ok(json!({"kind":"occurrences","job":job.as_str(),"records":records,"next":page.next}))
        }
        [cmd] if cmd=="workspace-head"=>{
            let PreferenceScope::Workspace(w)=scope else{return Err(StoreError::InvalidScope);};
            let head=db.workspace_revision_head(uid,w).await?.map(|h|json!({"id":h.id,"epoch":h.epoch,"sequence":h.sequence}));
            Ok(json!({"kind":"workspace-head","workspace":w.as_str(),"head":head}))
        }
        [cmd,model,after,size] if cmd=="model-revisions" && matches!(scope,PreferenceScope::Global)=>{
            let page=db.list_model_revisions(uid,arg(model)?,crate::parse_number::<u64>(after)?,limit(size)?).await?;
            let records:Vec<_>=page.records.into_iter().map(|r|json!({
                "model_id":r.model_id,"revision":r.revision,"created_ms":r.created_ms,
                "manifest_ref":r.manifest.id,"manifest_hash":hex(r.manifest.hash)
            })).collect();
            Ok(json!({"kind":"model-revisions","records":records,"next":page.next}))
        }
        _=>Err(StoreError::InvalidScope),
    }
}
pub(super) async fn run(args:&[OsString])->Result<bool,Box<dyn std::error::Error>>{
    if !args.first().is_some_and(|c|c=="lab-canonical-metadata"){return Ok(false);}
    if args.len()==2&&args[1]=="--help"{println!("{HELP}");return Ok(true);}
    let [_,dir,kind,id,query @ ..]=args else{return Err(HELP.into());};
    let scope=crate::preferences::scope(kind,id)?;
    let dir=ai_ipc::linux::checked_directory(Path::new(dir))?;
    let uid=ai_ipc::linux::local_uid()?;
    let db=Instance::open(&dir).await?;
    let result=inspect(&db,uid,&scope,query).await;
    db.close().await;
    println!("{}",serde_json::to_string(&json!({
        "version":1,"source":"canonical-f01-metadata","physical_verified":false,
        "dispatch_authorized":false,"result":result?
    }))?);
    Ok(true)
}
