//! Read-only canonical F01 metadata, not physical CAS or scheduler authority.
use ai_domain::{JobId,RunId,SessionId};
use ai_persistence::{CasNamespace,Instance,PreferenceScope,StoreError,ProviderAccountKey,TokenObservation,BillingKind,UsageMetric,ConnectorAccountKey};
use serde_json::{json,Value};
use std::{ffi::OsString,path::Path};

const HELP:&str="lab-canonical-metadata <data> <global|workspace|project|session> <scope-id> cas <model|attachment|revision|artifact> <after|-> <limit>\nlab-canonical-metadata <data> <scope-kind> <scope-id> schedules <after-job|-> <limit>\nlab-canonical-metadata <data> <scope-kind> <scope-id> occurrences <job> <after-ms|-> <limit>\nlab-canonical-metadata <data> workspace <id> workspace-head\nlab-canonical-metadata <data> global global model-revisions <model> <after-revision> <limit>\nlab-canonical-metadata <data> <scope-kind> <scope-id> attachments <after|-> <limit>\nlab-canonical-metadata <data> session <id> context <revision|->\nlab-canonical-metadata <data> global global provider-accounts <after-id|-> <epoch|-> <limit>\nlab-canonical-metadata <data> global global provider-sessions <after|-> <limit> <observed-ms>\nlab-canonical-metadata <data> session <id> provider-usage <run> <after-sequence> <limit>\nlab-canonical-metadata <data> <scope-kind> <scope-id> extensions <after|-> <limit>\nlab-canonical-metadata <data> <scope-kind> <scope-id> connector-catalog <installation> <account> <epoch> <observed-ms>\nlab-canonical-metadata <data> session <id> questions <after|-> <limit>\nlab-canonical-metadata <data> session <id> question-answers <question> <after-version> <limit>\nlab-canonical-metadata <data> session <id> tool-intents <after|-> <limit>\nlab-canonical-metadata <data> session <id> tool-audit <call>\nlab-canonical-metadata <data> <scope-kind> <scope-id> tool-policies <after-revision> <limit>";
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

fn observation(value:TokenObservation)->Value{
    match value{
        TokenObservation::Unknown=>json!({"kind":"unknown","tokens":null}),
        TokenObservation::Estimated(n)=>json!({"kind":"estimated","tokens":n}),
        TokenObservation::Measured(n)=>json!({"kind":"measured","tokens":n}),
    }
}
fn billing(value:BillingKind)->&'static str{match value{BillingKind::Subscription=>"subscription",BillingKind::Local=>"local",BillingKind::Api=>"api"}}
fn metric(value:UsageMetric)->&'static str{match value{UsageMetric::Input=>"input_tokens",UsageMetric::Output=>"output_tokens",UsageMetric::Cached=>"cached_tokens",UsageMetric::Context=>"context_tokens",UsageMetric::Billed=>"billed_tokens"}}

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
        [cmd,after,size] if cmd=="attachments"=>{
            let page=db.list_attachments(uid,scope,optional(after)?,limit(size)?).await?;
            let records:Vec<_>=page.records.into_iter().map(|r|json!({
                "id":r.id,"media":r.media.as_str(),"bytes":r.bytes,"created_ms":r.created_ms,"revoked_ms":r.revoked_ms
            })).collect();
            Ok(json!({"kind":"attachments","records":records,"next":page.next}))
        }
        [cmd,rev] if cmd=="context"=>{
            let PreferenceScope::Session(session)=scope else{return Err(StoreError::InvalidScope);};
            let revision=optional(rev)?.map(str::parse::<u64>).transpose().map_err(|_|StoreError::InvalidScope)?;
            let record=db.read_context_revision(uid,session,revision).await?.map(|r|json!({
                "revision":r.revision,"parent":r.parent,"available_tokens":r.available_tokens,
                "total":observation(r.total_tokens),"created_ms":r.created_ms,"sealed_ms":r.sealed_ms,
                "change":r.change.map(|c|format!("{c:?}")),
                "members":r.members.into_iter().map(|m|json!({"id":m.id,"pinned":m.pinned,"observation":observation(m.tokens)})).collect::<Vec<_>>()
            }));
            Ok(json!({"kind":"context","record":record}))
        }
        [cmd,after,epoch,size] if cmd=="provider-accounts" && matches!(scope,PreferenceScope::Global)=>{
            let cursor=match (optional(after)?,optional(epoch)?){
                (None,None)=>None,
                (Some(id),Some(epoch))=>Some(ProviderAccountKey{id:id.into(),epoch:epoch.parse().map_err(|_|StoreError::InvalidScope)?}),
                _=>return Err(StoreError::InvalidScope)
            };
            let page=db.list_provider_accounts(uid,cursor.as_ref(),limit(size)?).await?;
            let records:Vec<_>=page.records.into_iter().map(|r|json!({
                "id":r.key.id,"epoch":r.key.epoch,"provider":r.provider.as_str(),"billing":billing(r.billing),
                "bound_ms":r.bound_ms,"revoked_ms":r.revoked_ms
            })).collect();
            let next=page.next.map(|k|json!({"id":k.id,"epoch":k.epoch}));
            Ok(json!({"kind":"provider-accounts","records":records,"next":next}))
        }
        [cmd,after,size,now] if cmd=="provider-sessions" && matches!(scope,PreferenceScope::Global)=>{
            let cursor=optional(after)?.map(SessionId::parse).transpose().map_err(|_|StoreError::InvalidScope)?;
            let now=crate::parse_number::<u64>(now)?;
            let page=db.list_saved_provider_sessions(uid,cursor.as_ref(),limit(size)?,now).await?;
            let records:Vec<_>=page.records.into_iter().map(|r|json!({
                "session":r.session.as_str(),"provider":r.provider.as_str(),"state":r.state.as_str(),
                "account_id":r.binding.account.id,"epoch":r.binding.account.epoch,
                "capability_revision":r.binding.capability_revision,"created_ms":r.binding.created_ms
            })).collect();
            Ok(json!({"kind":"provider-sessions","records":records,"next":page.next.as_ref().map(SessionId::as_str),"observed_ms":now,"reconnect_authorized":false}))
        }
        [cmd,run,after,size] if cmd=="provider-usage"=>{
            let PreferenceScope::Session(session)=scope else{return Err(StoreError::InvalidScope);};
            let run=RunId::parse(arg(run)?).map_err(|_|StoreError::InvalidScope)?;
            let page=db.list_provider_usage(uid,session,&run,crate::parse_number::<u64>(after)?,limit(size)?).await?;
            let records:Vec<_>=page.records.into_iter().map(|r|json!({
                "sequence":r.sequence,"metric":metric(r.metric),"observation":observation(r.observation),"recorded_ms":r.recorded_ms
            })).collect();
            Ok(json!({"kind":"provider-usage","records":records,"next":page.next}))
        }
        [cmd,after,size] if cmd=="extensions"=>{
            let page=db.list_extensions(uid,scope,optional(after)?,limit(size)?).await?;
            let records:Vec<_>=page.records.into_iter().map(|r|json!({
                "id":r.id,"extension_kind":format!("{:?}",r.kind),"revision":r.revision,
                "activation_version":r.activation_version,"active_revision":r.active_revision,"retired_ms":r.retired_ms
            })).collect();
            Ok(json!({"kind":"extensions","records":records,"next":page.next,"execution_authorized":false}))
        }
        [cmd,installation,account,epoch,now] if cmd=="connector-catalog"=>{
            let key=ConnectorAccountKey{installation:arg(installation)?.into(),account:arg(account)?.into(),epoch:crate::parse_number(epoch)?};
            let now=crate::parse_number::<u64>(now)?;
            let record=db.read_connector_catalog(uid,scope,&key,now).await?.map(|r|json!({
                "revision":r.key.revision,"installation_revision":r.installation_revision,"hash":hex(r.hash),"expires_ms":r.expires_ms,
                "tools":r.tools.into_iter().map(|t|json!({"id":t.id,"schema_hash":hex(t.schema_hash),"action":format!("{:?}",t.action)})).collect::<Vec<_>>()
            }));
            Ok(json!({"kind":"connector-catalog","record":record,"observed_ms":now,"execution_authorized":false}))
        }
        [cmd,after,size] if cmd=="questions"=>{
            let PreferenceScope::Session(session)=scope else{return Err(StoreError::InvalidScope);};
            let page=db.list_questions(uid,session,optional(after)?,limit(size)?).await?;
            let records:Vec<_>=page.records.into_iter().map(|r|json!({
                "id":r.id,"run":r.run.as_str(),"state":format!("{:?}",r.state),"created_ms":r.created_ms,
                "updated_ms":r.updated_ms,"expires_ms":r.expires_ms,"answer_version":r.answer_version,"blockers":r.blockers
            })).collect();
            Ok(json!({"kind":"questions","records":records,"next":page.next,"resume_authorized":false}))
        }
        [cmd,question,after,size] if cmd=="question-answers"=>{
            let PreferenceScope::Session(session)=scope else{return Err(StoreError::InvalidScope);};
            let page=db.list_question_answers(uid,session,arg(question)?,crate::parse_number::<u64>(after)?,limit(size)?).await?;
            let records:Vec<_>=page.records.into_iter().map(|r|json!({
                "version":r.version,"answered_ms":r.answered_ms,"complete":r.complete
            })).collect();
            Ok(json!({"kind":"question-answers","records":records,"next":page.next,"resume_authorized":false}))
        }
        [cmd,after,size] if cmd=="tool-intents"=>{
            let PreferenceScope::Session(session)=scope else{return Err(StoreError::InvalidScope);};
            let page=db.list_tool_intents(uid,session,optional(after)?,limit(size)?).await?;
            let records:Vec<_>=page.records.into_iter().map(|r|json!({
                "call_id":r.call_id,"run":r.run.as_str(),"action":format!("{:?}",r.action),"state":format!("{:?}",r.state),
                "created_ms":r.created_ms,"deadline_ms":r.deadline_ms,"decision":r.decision.map(|d|format!("{d:?}")),
                "decision_expires_ms":r.decision_expires_ms
            })).collect();
            Ok(json!({"kind":"tool-intents","records":records,"next":page.next,"execution_authorized":false}))
        }
        [cmd,call] if cmd=="tool-audit"=>{
            let PreferenceScope::Session(session)=scope else{return Err(StoreError::InvalidScope);};
            let records:Vec<_>=db.list_tool_audit(uid,session,arg(call)?).await?.into_iter().map(|r|json!({
                "sequence":r.sequence,"state":format!("{:?}",r.state),"recorded_ms":r.recorded_ms,
                "has_approval":r.has_approval,"has_evidence":r.has_evidence
            })).collect();
            Ok(json!({"kind":"tool-audit","records":records,"execution_authorized":false}))
        }
        [cmd,after,size] if cmd=="tool-policies"=>{
            let page=db.list_tool_policy_revisions(uid,scope,crate::parse_number::<u64>(after)?,limit(size)?).await?;
            let records:Vec<_>=page.records.into_iter().map(|r|json!({
                "revision":r.revision,"policy_hash":hex(r.policy_hash),"created_ms":r.created_ms,"sealed_ms":r.sealed_ms
            })).collect();
            Ok(json!({"kind":"tool-policies","records":records,"next":page.next,"execution_authorized":false}))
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
