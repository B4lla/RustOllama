//! Local operator adapter for bounded public upstream model metadata.
//! The existing HTTPS adapter remains the only network implementation.
//! No credentials, persisted grants, downloads, or runtime activation.
use serde_json::Value;
use std::error::Error;
type Result<T>=std::result::Result<T,Box<dyn Error>>;
pub const HELP:&str="\
Public model metadata (feature download-http-lab; interactive terminal):\n\
model-store-probe hf-search OWNER WORKSPACE PROJECT|- CONVERSATION QUERY\n\
model-store-probe hf-revision OWNER WORKSPACE PROJECT|- CONVERSATION REPO COMMIT_SHA\n\
model-store-probe ollama-manifest OWNER WORKSPACE PROJECT|- CONVERSATION NAMESPACE MODEL TAG\n\
No authenticated daemon binding, private repos, automatic download or compatibility claim.";
pub fn run(args:&[String])->Result<Option<Value>>{
    let Some(command)=args.first().map(String::as_str)else{return Ok(None);};
    if !matches!(command,"hf-search"|"hf-revision"|"ollama-manifest"){return Ok(None);}
    if !matches!((command,args.len()),("hf-search",6)|("hf-revision",7)|("ollama-manifest",8)){
        return Err(HELP.into());
    }
    #[cfg(feature="download-http-lab")]
    {
        let rt=tokio::runtime::Builder::new_current_thread().enable_all().build()?;
        Ok(Some(rt.block_on(remote::query(command,&args[1..]))?))
    }
    #[cfg(not(feature="download-http-lab"))]
    {Err("upstream metadata requires explicit download-http-lab feature".into())}
}
#[cfg(feature="download-http-lab")]
pub(super) mod remote{
    use super::*;
    use super::super::browse::{hex,now};
    use ai_model_store::{upstream::{self,Plan,Query},upstream_http};
    use ai_tool_broker::{Scope,Request,Policy,Rule,Decision,Approval,web_policy::{RemotePolicy,Limits}};
    use serde_json::json;
    use sha2::{Digest,Sha256};
    use std::{io::{self,IsTerminal,Read,BufRead,Write},net::IpAddr};
    fn err(e:upstream_http::Error)->Box<dyn Error>{
        io::Error::other(format!("upstream metadata rejected: {e:?}")).into()
    }
    pub(crate) fn confirm(req:&Request,description:&str,deadline:u64)->Result<(Policy,Approval,u64)>{
        if !io::stdin().is_terminal()||!io::stderr().is_terminal(){return Err("interactive terminal approval required".into());}
        eprintln!("{description}\nExact request SHA-256: {}\nType the request SHA-256 to approve, or anything else to cancel.",hex(req.fingerprint));
        io::stderr().flush()?;
        let mut line=String::new();
        io::stdin().lock().take(128).read_line(&mut line)?;
        if !line.ends_with('\n')||line.trim_end_matches(['\r','\n'])!=hex(req.fingerprint){return Err("request not approved".into());}
        let at=now()?;let expires=at.checked_add(30_000).ok_or("clock overflow")?.min(deadline);
        if at>=expires{return Err("review expired".into());}
        let policy=Policy::new(vec![Rule{scope:req.scope.clone(),action:req.action,
            decision:Decision::Ask,fingerprint:Some(req.fingerprint)}]);
        let approval=policy.approve(req,at,expires).map_err(|_|"approval rejected")?;
        Ok((policy,approval,at))
    }
    pub(crate) async fn cancelled(){let _=tokio::signal::ctrl_c().await;}
    pub(super) async fn query(command:&str,args:&[String])->Result<Value>{
        if !io::stdin().is_terminal()||!io::stderr().is_terminal(){return Err("interactive terminal required".into());}
        let [owner,workspace,project,conversation,rest @ ..]=args else{return Err(HELP.into());};
        let scope=Scope::parse_operator_scope(owner,workspace,if project=="-"{None}else{Some(project.as_str())},conversation)?;
        // Metadata-only namespace, not a CAS owner or authenticated UID.
        let mut h=Sha256::new();h.update(b"f17-cli-upstream-owner-v1");h.update(owner.as_bytes());
        let identity:[u8;32]=h.finalize().into();
        let (query,domain)=match(command,rest){
            ("hf-search",[q])=>(Query::HfSearch(q.clone()),"huggingface.co"),
            ("hf-revision",[repo,revision])=>(Query::HfRevision{repo:repo.clone(),revision:revision.clone()},"huggingface.co"),
            ("ollama-manifest",[namespace,model,tag])=>(Query::OllamaManifest{namespace:namespace.clone(),model:model.clone(),tag:tag.clone()},"registry.ollama.ai"),
            _=>return Err(HELP.into()),
        };
        let deadline=now()?.checked_add(300_000).ok_or("clock overflow")?;
        let snapshot=fetch_snapshot(&scope,identity,query,domain,deadline).await?;
        Ok(json!({"source":domain,"scope":"operator_metadata_lab","network_used":true,
            "snapshot_sha256":hex(snapshot.fingerprint()),"source_sha256":hex(snapshot.source_digest()),
            "expires_ms":deadline,"online_observed":snapshot.online_observed(),"payload":snapshot.payload(),
            "publisher_verified":false,"download_authorized":false,"runtime_compatibility":"unknown"}))
    }
    /// The caller supplies the same explicit owner namespace used by its
    /// subsequent artifact review. Only public metadata, never credentials.
    pub(crate) async fn fetch_snapshot(scope:&Scope,identity:[u8;32],query:Query,domain:&str,deadline:u64)
        ->Result<upstream::Snapshot>{
        if !matches!((&query,domain),(Query::HfSearch(_)|Query::HfRevision{..},"huggingface.co")|
            (Query::OllamaManifest{..},"registry.ollama.ai")){return Err("unexpected metadata domain".into());}
        let at=now()?;if at>=deadline{return Err("query expired".into());}
        // Pure intent construction. Each network effect requires a separate
        // interactive approval below; no automatic grant or fallback.
        let plan=Plan::new(identity,query,at,deadline,None,true)
            .map_err(|_|"invalid upstream query")?;
        let mut remote=RemotePolicy::new(scope.clone(),vec![domain.into()],
            Limits{redirects:0,wire_bytes:upstream::CAP as u64,decoded_bytes:upstream::CAP as u64})
            .map_err(|_|"network policy rejected")?;
        remote.set_enabled(true);
        let dns=upstream_http::dns(&remote,scope,&plan,identity,now()?).map_err(err)?;
        let (policy,approval,t)=confirm(dns.request(),&format!("Resolve {domain} for {}",plan.url()),deadline)?;
        plan.live(identity,t).map_err(|_|"query expired")?;
        let auth=policy.authorize(dns.request(),Some(approval),t).map_err(|_|"DNS denied")?;
        let answers=upstream_http::resolve(dns,auth,t,cancelled()).await.map_err(err)?;
        let selected=answers.iter().find_map(|ip|match ip{IpAddr::V4(v)=>Some(*v),_=>None})
            .ok_or("no admissible IPv4 address")?;
        let req=upstream_http::request(&remote,scope,&plan,identity,now()?,&answers,selected).map_err(err)?;
        let (policy,approval,_)=confirm(&req,&format!("GET {} via {selected}:443",plan.url()),deadline)?;
        let snapshot=upstream_http::fetch(&remote,scope,plan,None,identity,&answers,selected,&policy,approval,
            ||now().ok(),cancelled()).await.map_err(err)?;
        Ok(snapshot)
    }
}
