//! Explicit offline controls for the existing download inventory.
use ai_model_store::{Store,download::{self,JobSummary},download_dispatch::{self,Readiness},
    versioned_tags::Identity,volume_quota::{Policy,Demand}};
use serde_json::{Value,json};
use std::{error::Error,io,path::Path};
use super::browse::{hash,hex,now};
type Result<T>=std::result::Result<T,Box<dyn Error>>;
pub const HELP:&str="\
Offline download controls (existing private CAS, no network):\n\
model-store-probe downloads ROOT OWNER_HASH LIBRARY_HASH MAX_JOBS MAX_ITEMS\n\
model-store-probe preview-pause ROOT OWNER_HASH LIBRARY_HASH MAX_JOBS MAX_ITEMS JOB NONCE_SHA\n\
model-store-probe apply-pause ROOT OWNER_HASH LIBRARY_HASH MAX_JOBS MAX_ITEMS JOB NONCE_SHA ISSUED_MS REVIEW_HASH\n\
model-store-probe preview-recovery ROOT OWNER_HASH LIBRARY_HASH MAX_JOBS MAX_ITEMS JOB NONCE_SHA\n\
model-store-probe apply-recovery ROOT OWNER_HASH LIBRARY_HASH MAX_JOBS MAX_ITEMS JOB NONCE_SHA ISSUED_MS REVIEW_HASH\n\
model-store-probe quota ROOT OWNER_HASH LIBRARY_HASH MAX_JOBS MAX_ITEMS MAX_STORE_BYTES MIN_FREE_BYTES ADD_RESERVATION STAGING_COPY\n\
Reviews expire after 60s; nonce must be a nonzero SHA-256 supplied by the operator.\n\
Pause does not interrupt an active writer. Resume needs fresh upstream authorization and quota; no automatic deletion.";

fn rejected(e:download::Error)->Box<dyn Error>{
    // Do not surface filesystem paths or arbitrary I/O error text.
    let msg=match e{
        download::Error::Invalid=>"invalid download request",
        download::Error::Denied=>"download request denied",
        download::Error::Stale=>"download review stale",
        download::Error::Integrity=>"download integrity error",
        download::Error::Capacity=>"download capacity exceeded",
        download::Error::Incomplete=>"download incomplete",
        download::Error::Cancelled=>"download cancelled",
        download::Error::Io(_)|download::Error::Store(_)=>"download storage unavailable",
    };
    io::Error::other(msg).into()
}
fn row(j:&JobSummary,at:u64)->Value{
    let (state,next)=match download_dispatch::readiness(j,at){
        Readiness::Ready=>("ready",None),Readiness::WaitingUntil(t)=>("waiting",Some(t)),
        Readiness::Paused=>("paused",None),Readiness::ReviewRequired=>("review_required",None),
        Readiness::RecoverPartial=>("recovery_required",None),Readiness::VerifyComplete=>("verification_required",None),
    };
    json!({"id":j.id,"generation":j.generation,"received":j.progress.received,"total":j.progress.total,
        "on_disk_bytes":j.on_disk_bytes,"checkpoint":hex(j.progress.checkpoint),"paused":j.paused,
        "retry_state":j.retry_state,"partial_state":format!("{:?}",j.state),
        "readiness":state,"next_attempt_not_before_ms":next,"installed":null})
}
pub fn run(args:&[String])->Result<Option<Value>>{
    let Some(command)=args.first().map(String::as_str)else{return Ok(None);};
    if !matches!(command,"downloads"|"preview-pause"|"apply-pause"|"preview-recovery"|"apply-recovery"|"quota"){
        return Ok(None);
    }
    if !matches!((command,args.len()),("downloads",6)|("preview-pause"|"preview-recovery",8)|("apply-pause"|"apply-recovery"|"quota",10)){
        return Err(HELP.into());
    }
    let identity=Identity{owner:hash(&args[2])?,library:hash(&args[3])?};
    let jobs=args[4].parse::<usize>()?;let items=args[5].parse::<usize>()?;
    if identity.owner==[0;32]||identity.library==[0;32]||!(1..=64).contains(&jobs)||!(1..=32768).contains(&items){
        return Err("invalid inventory bounds".into());
    }
    let observed=now()?;
    let review_args=if matches!(command,"preview-pause"|"apply-pause"|"preview-recovery"|"apply-recovery"){
        hash(&args[6])?;
        let nonce=hash(&args[7])?;if nonce==[0;32]{return Err("invalid nonce".into());}
        let (issued,confirmed)=if command.starts_with("apply-"){
            let t=args[8].parse::<u64>()?;
            if t==0||t>observed||observed-t>=60_000{return Err("review expired".into());}
            (t,Some(hash(&args[9])?))
        }else{(observed,None)};
        Some((args[6].as_str(),nonce,issued,confirmed))
    }else{None};
    let quota=if command=="quota"{
        let policy=Policy{max_store_bytes:args[6].parse()?,min_free_bytes:args[7].parse()?,inventory_limit:items};
        if policy.max_store_bytes==0||policy.min_free_bytes==0{return Err("invalid quota".into());}
        Some((policy,Demand{additional_reservation:args[8].parse()?,staging_copy:args[9].parse()?}))
    }else{None};
    let mut store=Store::open(Path::new(&args[1]))?;
    // Verify private CAS structural identity before exposing any job.
    let _=store.installed_models(identity,items,true,||false)?;
    let inventory=store.pending_downloads(identity.owner,jobs,true,||false).map_err(rejected)?;
    let result=match command{
        "downloads"=>json!({"scope":"private_cas_lab","inventory":hex(inventory.fingerprint),
            "reserved_bytes":inventory.reserved_bytes,"on_disk_bytes":inventory.on_disk_bytes,
            "jobs":inventory.jobs.iter().map(|j|row(j,observed)).collect::<Vec<_>>()}),
        "quota"=>{
            let(p,d)=quota.ok_or("quota required")?;
            let a=store.assess_volume(p,d,||false)?;
            json!({"scope":"private_cas_lab","logical_current":a.logical_current,"outstanding_reserved":a.outstanding_reserved,
                "projected_peak":a.projected_peak,"required_free":a.required_free,"free_observed":a.free_observed,
                "within_store_limit":a.within_store_limit,"within_free_limit":a.within_free_limit,"admitted":a.admitted(),
                "shared_volume_reservation_verified":false})
        },
        "preview-pause"|"apply-pause"=>{
            let(id,nonce,issued,confirmed)=review_args.ok_or("review required")?;
            let p=store.preview_offline_pause(identity.owner,id,jobs,issued,nonce,true,||false).map_err(rejected)?;
            if let Some(h)=confirmed{
                let progress=p.apply(&mut store,h,now()?,true,||false).map_err(rejected)?;
                json!({"applied":true,"paused":true,"received":progress.received,"total":progress.total,"checkpoint":hex(progress.checkpoint)})
            }else{
                json!({"applied":false,"operation":"pause","issued_ms":issued,"expires_ms":p.expires_ms(),
                    "review_fingerprint":hex(p.fingerprint()),"job":row(p.job(),observed),"bytes_removed":0})
            }
        },
        "preview-recovery"|"apply-recovery"=>{
            let(id,nonce,issued,confirmed)=review_args.ok_or("review required")?;
            let p=store.preview_partial_recovery(identity.owner,id,jobs,issued,nonce,true,||false).map_err(rejected)?;
            if let Some(h)=confirmed{
                let progress=p.apply(&mut store,h,now()?,true,||false).map_err(rejected)?;
                json!({"applied":true,"operation":"recover_partial","received":progress.received,"total":progress.total,"checkpoint":hex(progress.checkpoint)})
            }else{
                json!({"applied":false,"operation":"recover_partial","issued_ms":issued,"expires_ms":issued.checked_add(60_000).ok_or("clock overflow")?,
                    "review_fingerprint":hex(p.fingerprint()),"job":row(p.job(),observed),"uncommitted_tail_bytes":p.discarded_tail_bytes()})
            }
        },
        _=>return Err(HELP.into()),
    };
    Ok(Some(result))
}
