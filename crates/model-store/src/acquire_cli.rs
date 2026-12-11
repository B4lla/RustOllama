//! Bounded operator download step, using the existing immutable upstream
//! review, quota, durable retry gate and explicit per-hop authorizations.
//! No daemon authentication, background queue, credentials or runtime load.
use serde_json::Value;
use std::error::Error;
type Result<T>=std::result::Result<T,Box<dyn Error>>;
pub const HELP:&str="\
model-store-probe acquire ROOT CONFIG_JSON (feature download-http-lab; interactive)\n\
CONFIG_JSON: owner_hash, library_hash, owner, workspace, project (null or ID), conversation, query (HfRevision or OllamaManifest),\n\
artifact, publisher, license, architecture, quantization, provenance_sha256, allowed_domains,\n\
max_store_bytes, min_free_bytes, max_jobs, inventory_limit, reserved_bytes, chunk_bytes, max_ranges, metadata_bytes, publish.\n\
Only public standalone GGUF; explicit provenance and operator approval required.\n\
One bounded foreground step; repeat with the same config and fresh metadata review to continue. No automatic restart or runtime activation.";
pub fn run(args:&[String])->Result<Option<Value>>{
    if args.first().map(String::as_str)!=Some("acquire"){return Ok(None);}
    if args.len()!=3{return Err(HELP.into());}
    #[cfg(feature="download-http-lab")]
    {
        let rt=tokio::runtime::Builder::new_current_thread().enable_all().build()?;
        Ok(Some(rt.block_on(remote::acquire(&args[1],&args[2]))?))
    }
    #[cfg(not(feature="download-http-lab"))]
    {Err("acquire requires explicit download-http-lab feature".into())}
}
#[cfg(feature="download-http-lab")]
mod remote{
    use super::*;
    use super::super::{browse::{hash,hex,now},upstream_cli::remote::{confirm,cancelled,fetch_snapshot}};
    use ai_model_store::{Store,Limits,marketplace::Catalog,upstream::{Query,Review,Payload},
        versioned_tags::Identity,volume_quota::Policy as Quota,
        download::{self,Session,Budget,PartialState,MAX_RANGE},download_retry::State,
        download_dispatch::{self,Readiness},redirect_download::{self as transport,Hop,Outcome}};
    use ai_tool_broker::{Scope,Policy,Approval,web_policy::{RemotePolicy,Limits as NetLimits}};
    use serde::Deserialize;
    use serde_json::json;
    use sha2::{Digest,Sha256};
    use std::{fs::File,io::{self,Read,BufRead,IsTerminal,Write},net::{IpAddr,Ipv4Addr},path::Path};
    type Hash=[u8;32];
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Config{
        owner_hash:String,library_hash:String,owner:String,workspace:String,project:Option<String>,conversation:String,
        query:Query,artifact:String,publisher:String,license:String,architecture:String,quantization:String,
        provenance_sha256:String,allowed_domains:Vec<String>,max_store_bytes:u64,min_free_bytes:u64,
        max_jobs:usize,inventory_limit:usize,reserved_bytes:u64,chunk_bytes:u64,max_ranges:usize,
        metadata_bytes:u64,publish:bool,
    }
    fn digest(bytes:&[u8])->Hash{Sha256::digest(bytes).into()}
    fn nonce(seed:Hash,at:u64,label:&[u8])->Hash{
        let mut h=Sha256::new();h.update(b"f17-cli-acquire-nonce-v1");h.update(seed);h.update(at.to_le_bytes());h.update(label);h.finalize().into()
    }
    fn rejected(_:download::Error)->Box<dyn Error>{io::Error::other("download state or storage request rejected; inspect downloads").into()}
    fn network(e:transport::Error)->Box<dyn Error>{io::Error::other(format!("download transport stopped: {e:?}")).into()}
    fn confirm_hash(d:Hash,description:&str,deadline:u64)->Result<u64>{
        if !io::stdin().is_terminal()||!io::stderr().is_terminal(){return Err("interactive terminal approval required".into());}
        eprintln!("{description}\nExact review SHA-256: {}\nType the SHA-256 to approve, or anything else to cancel.",hex(d));
        io::stderr().flush()?;
        let mut line=String::new();io::stdin().lock().take(128).read_line(&mut line)?;
        if !line.ends_with('\n')||line.trim_end_matches(['\r','\n'])!=hex(d){return Err("review not approved".into());}
        let at=now()?;if at>=deadline{return Err("review expired".into());}Ok(at)
    }
    fn read_config(path:&str)->Result<Config>{
        let mut bytes=Vec::new();File::open(path)?.take(16*1024+1).read_to_end(&mut bytes)?;
        if bytes.len()>16*1024{return Err("acquisition config exceeds limit".into());}
        serde_json::from_slice(&bytes).map_err(|_|"invalid acquisition config".into())
    }
    async fn prepare_hop(net:&RemotePolicy,scope:&Scope,s:&Session<'_>,hop:&Hop,owner:Hash,deadline:u64)
        ->Result<(Vec<IpAddr>,Ipv4Addr,Policy,Approval)>{
        let domain=hop.domain().map_err(network)?;
        let d=transport::dns(net,scope,s,hop,owner,now()?).map_err(network)?;
        // Signed redirect query strings never appear in prompts or logs.
        let (p,a,t)=confirm(d.request(),&format!("Resolve reviewed download host {domain} (hop {})",hop.count()),deadline)?;
        let auth=p.authorize(d.request(),Some(a),t).map_err(|_|"DNS denied")?;
        let answers=transport::resolve(d,auth,t,cancelled()).await.map_err(network)?;
        let selected=answers.iter().find_map(|ip|match ip{IpAddr::V4(v)=>Some(*v),_=>None})
            .ok_or("no admissible IPv4 address")?;
        let req=transport::request(net,scope,s,hop,owner,now()?,&answers,selected).map_err(network)?;
        let (policy,approval,_)=confirm(&req,&format!("GET exact approved range via {domain} ({selected}:443), hop {}, attempt {}",hop.count(),hop.attempt_number()),deadline)?;
        Ok((answers,selected,policy,approval))
    }
    fn state_json(s:&Session<'_>,job:&str)->Value{
        let p=s.progress();
        json!({"job":job,"received":p.received,"total":p.total,"checkpoint":hex(p.checkpoint),
            "generation":s.checkpoint_generation(),"paused":s.is_paused(),"retry_state":s.retry_state(),
            "published_manifest":null,"runtime_activated":false})
    }
    pub(super) async fn acquire(root:&str,path:&str)->Result<Value>{
        if !io::stdin().is_terminal()||!io::stderr().is_terminal(){return Err("interactive terminal required".into());}
        let cfg=read_config(path)?;
        let identity=Identity{owner:hash(&cfg.owner_hash)?,library:hash(&cfg.library_hash)?};
        let provenance=hash(&cfg.provenance_sha256)?;
        if identity.owner==[0;32]||identity.library==[0;32]||provenance==[0;32]
            ||!(1..=64).contains(&cfg.max_jobs)||!(1..=32768).contains(&cfg.inventory_limit)
            ||!(1..=64).contains(&cfg.max_ranges)||!(1..=MAX_RANGE).contains(&cfg.chunk_bytes)
            ||cfg.max_store_bytes==0||cfg.min_free_bytes==0||cfg.reserved_bytes==0
            ||!(25..=64*1024*1024).contains(&cfg.metadata_bytes)||cfg.allowed_domains.len()>16{
            return Err("invalid acquisition limits or identity".into());
        }
        let domain=match &cfg.query{Query::HfRevision{..}=>"huggingface.co",
            Query::OllamaManifest{..}=>"registry.ollama.ai",_=>return Err("select an immutable artifact query first".into())};
        if !cfg.allowed_domains.iter().any(|d|d==domain){return Err("origin must be explicitly allowlisted".into());}
        let scope=Scope::parse_operator_scope(&cfg.owner,&cfg.workspace,cfg.project.as_deref(),&cfg.conversation)?;
        let mut net=RemotePolicy::new(scope.clone(),cfg.allowed_domains.clone(),NetLimits{
            redirects:3,wire_bytes:MAX_RANGE,decoded_bytes:MAX_RANGE}).map_err(|_|"invalid download domain policy")?;
        net.set_enabled(true);
        let deadline=now()?.checked_add(300_000).ok_or("clock overflow")?;
        let snapshot=fetch_snapshot(&scope,identity.owner,cfg.query.clone(),domain,deadline).await?;
        let artifacts=match snapshot.payload(){
            Payload::Hf{artifacts,..}|Payload::Ollama{artifacts,standalone_candidate:true,..}=>artifacts,
            _=>return Err("not an eligible standalone artifact listing".into()),
        };
        let artifact=artifacts.iter().find(|a|a.name==cfg.artifact).ok_or("artifact missing from fresh metadata")?;
        // User explicitly attests independent provenance/license/standalone
        // review. A provider response or SHA alone is not publisher proof.
        let mut h=Sha256::new();h.update(b"f17-operator-artifact-attestation-v1");h.update(identity.owner);
        h.update(identity.library);h.update(snapshot.fingerprint());h.update(provenance);
        for s in [&cfg.artifact,&cfg.publisher,&cfg.license,&cfg.architecture,&cfg.quantization]{
            h.update((s.len() as u64).to_le_bytes());h.update(s.as_bytes());
        }
        let at=confirm_hash(h.finalize().into(),&format!("Attest independent provenance and standalone GGUF review: artifact {:?}, publisher {:?}, license {:?}, architecture {:?}, quantization {:?}, bytes {}, SHA-256 {}, provenance {}. No publisher signature inferred.",
            cfg.artifact,cfg.publisher,cfg.license,cfg.architecture,cfg.quantization,artifact.bytes,artifact.digest,hex(provenance)),deadline)?;
        let candidate=snapshot.review(identity.owner,Review{snapshot:snapshot.fingerprint(),artifact:cfg.artifact.clone(),
            publisher:cfg.publisher.clone(),license:cfg.license.clone(),architecture:cfg.architecture.clone(),
            quantization:cfg.quantization.clone(),provenance,standalone_verified:true},at,true).map_err(|_|"artifact review rejected")?;
        let mut catalog=Catalog::new(identity.owner,snapshot.fingerprint()).map_err(|_|"catalog unavailable")?;
        let rev=catalog.merge_upstream(identity.owner,0,std::slice::from_ref(&candidate),at,true).map_err(|_|"catalog review rejected")?;
        let download_review=candidate.preview_download(identity.owner,now()?,true).map_err(|_|"download review unavailable")?;
        let confirmation=download_review.fingerprint();
        let at=confirm_hash(confirmation,&format!("Acquire artifact {} ({} bytes), license {:?}, origin {}. Reserve up to {} bytes; store limit {}, minimum free {}.",
            download_review.entry().blob_sha256,download_review.entry().bytes,download_review.entry().license,
            download_review.origin(),cfg.reserved_bytes,cfg.max_store_bytes,cfg.min_free_bytes),deadline)?;
        let spec=catalog.upstream_download_spec(identity.owner,rev,download_review,confirmation,at,true)
            .map_err(|_|"download consent rejected")?;
        let job=spec.id().to_owned();
        let bytes=spec.bytes();
        let budget=Budget{reserved_bytes:cfg.reserved_bytes,jobs:cfg.max_jobs,chunk_bytes:cfg.chunk_bytes};
        let quota=Quota{max_store_bytes:cfg.max_store_bytes,min_free_bytes:cfg.min_free_bytes,inventory_limit:cfg.inventory_limit};
        let mut store=Store::open(Path::new(root))?;
        let _=store.installed_models(identity,cfg.inventory_limit,true,||false)?;
        let inventory=store.pending_downloads(identity.owner,cfg.max_jobs,true,||false).map_err(rejected)?;
        let existing=inventory.jobs.iter().find(|j|j.id==job);
        if existing.is_some_and(|j|matches!(j.state,PartialState::CrashTail|PartialState::MissingEmptyPart)){
            return Err("partial recovery must be reviewed separately".into());
        }
        let at=now()?;
        let mut session=if let Some(j)=existing{
            match download_dispatch::readiness(j,at){
                Readiness::Ready=>{
                    let review=store.preview_dispatch(identity.owner,&job,cfg.max_jobs,at,
                        nonce(inventory.fingerprint,at,b"dispatch"),true,||false).map_err(rejected)?;
                    let fp=review.fingerprint();
                    let t=confirm_hash(fp,&format!("Claim existing job {job}, generation {}, received {}",j.generation,j.progress.received),deadline.min(at.checked_add(60_000).ok_or("clock overflow")?))?;
                    review.claim(&mut store,spec,budget,quota,fp,t,true,||false).map_err(rejected)?
                },
                Readiness::Paused|Readiness::VerifyComplete=>{
                    Session::open_upstream(&mut store,spec,budget,quota,at,true,|_|true).map_err(rejected)?
                },
                Readiness::WaitingUntil(t)=>return Ok(json!({"job":job,"state":"waiting","next_attempt_not_before_ms":t,"runtime_activated":false})),
                _=>return Err("job requires explicit recovery or restart review; no automatic retry".into()),
            }
        }else{
            Session::open_upstream(&mut store,spec,budget,quota,at,true,|_|true).map_err(rejected)?
        };
        if session.is_paused(){
            let p=session.progress();let g=session.checkpoint_generation();
            let at=now()?;let mut h=Sha256::new();h.update(b"f17-cli-resume-v1");h.update(identity.owner);h.update(identity.library);
            h.update(job.as_bytes());h.update(g.to_le_bytes());h.update(p.checkpoint);h.update(p.received.to_le_bytes());
            h.update(p.total.to_le_bytes());h.update(at.to_le_bytes());h.update([match session.retry_state(){State::Cancelled{..}=>1,_=>0}]);
            let t=confirm_hash(h.finalize().into(),&format!("Resume job {job}, generation {g}, received {} of {}",p.received,p.total),
                deadline.min(at.checked_add(60_000).ok_or("clock overflow")?))?;
            if matches!(session.retry_state(),State::Cancelled{..}){
                session.resume_cancelled(p,g,t,true).map_err(rejected)?;
            }else{
                session.set_paused(p,g,false,true).map_err(rejected)?;
            }
        }
        for index in 0..cfg.max_ranges{
            let at=now()?;
            if at>=deadline||session.progress().received==bytes{break;}
            match session.retry_state(){
                State::Waiting{not_before_ms,..} if at<not_before_ms=>break,
                State::Stopped|State::Cancelled{..}|State::InFlight{..}=>break,
                _=>{},
            }
            let range=session.next().map_err(rejected)?;
            let mut hop=Hop::start(&mut session,range,identity.owner,at,
                nonce(digest(job.as_bytes()),at,&index.to_le_bytes())).map_err(network)?;
            loop{
                let prepared=prepare_hop(&net,&scope,&session,&hop,identity.owner,deadline).await;
                let (answers,selected,policy,approval)=match prepared{
                    Ok(x)=>x,
                    Err(e)=>{
                        // A denied/cancelled/failed pre-fetch path retains
                        // the partial and fences the outstanding attempt.
                        hop.cancel(&mut session,now()?).map_err(network)?;
                        return Err(e);
                    },
                };
                match transport::fetch(&net,&scope,&mut session,hop,identity.owner,&answers,selected,
                    &policy,approval,||now().ok(),cancelled()).await.map_err(network)?{
                    Outcome::Redirect(next)=>hop=next,
                    Outcome::Appended(p)=>{eprintln!("Committed {} / {} bytes",p.received,p.total);break;}
                }
            }
        }
        let mut result=state_json(&session,&job);
        if cfg.publish&&session.progress().received==bytes&&now()?<deadline{
            let at=now()?;
            let limits=Limits{max_import_bytes:bytes,max_committed_blob_bytes:cfg.max_store_bytes,metadata_bytes:cfg.metadata_bytes};
            let review=session.preview_install(limits,at,nonce(digest(job.as_bytes()),at,b"install"),true).map_err(rejected)?;
            let fp=review.fingerprint();
            let t=confirm_hash(fp,&format!("Publish inert CAS manifest {} for job {job}. Partial retained; no runtime activation.",review.manifest_id()),
                deadline.min(at.checked_add(60_000).ok_or("clock overflow")?))?;
            let imported=session.apply_install(review,fp,t,true,||now().ok(),|_|true).map_err(rejected)?;
            result=state_json(&session,&job);
            result["published_manifest"]=json!(imported.manifest_sha256);
            result["reused_blob"]=json!(imported.reused_blob);
        }
        Ok(result)
    }
}
