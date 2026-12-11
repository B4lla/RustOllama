//! Offline setup of a single exact local controlled occurrence. No grant
//! credential issuance, no Restore, no automatic dispatch.
use super::{CheckpointStore,CommitMetadata,DurableError,Operation,decode,encode,
    dispatch::{JobBinding,job_binding}};
use crate::scheduler::{Error,State,control::{Budget,GrantRef}};
use ai_tool_broker::Scope;
use serde::{Serialize,Deserialize};
use sha2::{Sha256,Digest};
#[derive(Debug,Clone,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalSetup{pub job:String,pub revision:[u8;32],pub due_ms:u64,pub grant:String,
    pub valid_from_ms:u64,pub valid_until_ms:u64}
#[derive(Debug,Clone,Serialize)]
pub struct SetupReview{pub generation:u64,pub next_generation:u64,pub review_sha256:String,pub binding:JobBinding,
    pub grant:GrantRef,pub budget:Budget}
fn bad()->DurableError{DurableError::Scheduler(Error::Denied)}
fn safe(q:&crate::scheduler::Scheduler)->bool{
    q.shared.is_none()&&!q.clock_blocked&&!q.jobs.values().any(|e|e.records.values().any(|r|r.state.occupies_slot()))
}
pub async fn setup<S:CheckpointStore>(mut store:S,scope:&Scope,s:&LocalSetup,expected:Option<(u64,&str)>)->Result<SetupReview,DurableError>{
    let raw=store.load().await.map_err(DurableError::Store)?.ok_or(DurableError::Missing)?;
    let (mut q,generation)=decode(scope,&raw)?;
    if !safe(&q){return Err(bad());}
    let entry=q.jobs.get(&s.job).ok_or_else(bad)?;
    let job=entry.job.clone();
    if job.recurring||job.revision!=s.revision||entry.records.len()!=1||entry.paused||s.due_ms<=q.now||
        entry.records.get(&s.due_ms).is_none_or(|r|r.state!=State::Pending||r.attempt!=0)||
        s.valid_from_ms>s.due_ms||s.valid_until_ms<=s.due_ms{return Err(bad());}
    let binding=job_binding(scope,&job).map_err(|_|bad())?;
    let budget=Budget{total_tokens:job.max_tokens,total_runtime_ms:job.max_runtime_ms};
    let grant=GrantRef{id:s.grant.clone(),due_ms:s.due_ms,revision:job.revision,policy:job.policy,
        target:job.target,valid_from_ms:s.valid_from_ms,valid_until_ms:s.valid_until_ms};
    q.enable_control(scope,&s.job,s.revision,budget).map_err(DurableError::Scheduler)?;
    q.add_grant_ref(scope,&s.job,grant.clone()).map_err(DurableError::Scheduler)?;
    let next_generation=generation.checked_add(1).ok_or(DurableError::GenerationExhausted)?;
    let next=encode(&q,next_generation)?;
    let material=serde_json::to_vec(s).map_err(|_|DurableError::InvalidCheckpoint)?;
    let mut h=Sha256::new();h.update(b"rustollama-local-controlled-setup-v1");
    h.update(Sha256::digest(&raw));h.update(Sha256::digest(&next));h.update(Sha256::digest(material));
    let review=SetupReview{generation,next_generation,review_sha256:format!("{:x}",h.finalize()),binding,grant,budget};
    if let Some((g,sha))=expected{
        if g!=generation||sha!=review.review_sha256{return Err(DurableError::Scheduler(Error::Stale));}
        store.commit(Some(&raw),&next,CommitMetadata{operation:Operation::EnableControl,rejection:None}).await.map_err(DurableError::Store)?;
    }
    Ok(review)
}
pub async fn inspect<S:CheckpointStore>(mut store:S,scope:&Scope,id:&str,due:u64,grant:&str,expires:u64)->Result<JobBinding,DurableError>{
    let raw=store.load().await.map_err(DurableError::Store)?.ok_or(DurableError::Missing)?;
    let (q,_)=decode(scope,&raw)?;
    if !safe(&q){return Err(bad());}
    let entry=q.jobs.get(id).ok_or_else(bad)?;
    if entry.paused||entry.job.recurring||entry.records.len()!=1||
        entry.records.get(&due).is_none_or(|r|r.state!=State::Pending||r.attempt!=0){return Err(bad());}
    let info=q.control_info(scope,id).map_err(DurableError::Scheduler)?;
    if info.active.is_some()||info.epoch!=0||info.grants.len()!=1||
        info.budget.total_tokens!=entry.job.max_tokens||info.budget.total_runtime_ms!=entry.job.max_runtime_ms||
        !info.grants.iter().any(|(g,revoked)|!*revoked&&g.id==grant&&g.due_ms==due&&g.valid_from_ms<=due&&g.valid_until_ms>=expires){
        return Err(bad());
    }
    job_binding(scope,&entry.job).map_err(|_|bad())
}
