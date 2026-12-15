//! Explicit foreground public metadata consumer for the offline daemon.
//! Instance and sidecar leases remain held for the complete operation.
//! Only the authenticated local terminal can approve exact Network and
//! inert catalog Write requests; saved settings can further restrict them.
//! Never installs, downloads a model, persists trust or contacts a
//! discovered/custom MCP endpoint. No grants are persisted or exposed to IPC.
use ai_daemon::{catalog_sync::{self,Host,QueryContext},catalog_cache,operational_policy};
use ai_model_store::upstream::{self,Query};
use ai_persistence::{Instance,LocalMarketplaceCache,marketplace_cache::{Kind,payload_digest},remote_tool_preferences::SessionScope};
use ai_tool_broker::{Scope,Action,Request,Approval,Policy,Rule,Decision,
    registry_sync::{self,Versions},web_policy::{RemotePolicy,Limits}};
use std::{ffi::OsString,io::{self,BufRead,IsTerminal,Read,Write},path::Path,
    sync::{Arc,atomic::{AtomicBool,Ordering}},time::{SystemTime,UNIX_EPOCH}};
type Result<T>=std::result::Result<T,Box<dyn std::error::Error>>;
fn denied()->io::Error{io::Error::other("marketplace query denied, expired or unavailable")}
fn now()->Option<u64>{
    u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_millis()).ok().filter(|n|*n>0)
}
fn hex(h:[u8;32])->String{h.iter().map(|b|format!("{b:02x}")).collect::<Vec<_>>().join("")}
fn arg(v:&OsString)->io::Result<&str>{v.to_str().ok_or_else(denied)}
struct TerminalHost<'a>{
    _lease:&'a Instance,uid:u32,scope:Scope,revision:u64,
    cancelled:Arc<AtomicBool>,last:u64,deadline:u64,wall:tokio::time::Instant,allow_write:bool,
}
impl Host for TerminalHost<'_>{
    fn current(&mut self,scope:&Scope,revision:u64)->Option<u64>{
        if scope!=&self.scope||revision!=self.revision||self.cancelled.load(Ordering::Acquire)
            ||ai_ipc::linux::local_uid().ok()!=Some(self.uid)||tokio::time::Instant::now()>=self.wall{
            self.cancelled.store(true,Ordering::Release);return None;
        }
        let Some(t)=now().filter(|t|*t>=self.last&&*t<self.deadline)else{
            self.cancelled.store(true,Ordering::Release);return None;
        };
        self.last=t;Some(t)
    }
    async fn approve(&mut self,req:&Request,description:&str,deadline:u64)->std::result::Result<Approval,catalog_sync::Error>{
        use catalog_sync::Error;
        if !(req.action==Action::Network||(self.allow_write&&req.action==Action::Write))||!io::stdin().is_terminal()||!io::stderr().is_terminal()
            ||req.scope!=self.scope{return Err(Error::Denied);}
        self.current(&req.scope,self.revision).ok_or(Error::Clock)?;
        // Escape terminal control characters; no untrusted provider body
        // is ever used as an approval prompt.
        eprintln!("{:?}\nExact request SHA-256: {}\nType the SHA-256 to approve, or anything else to cancel.",description,hex(req.fingerprint));
        io::stderr().flush().map_err(|_|Error::Denied)?;
        let t=self.current(&req.scope,self.revision).ok_or(Error::Clock)?;
        let remaining=deadline.min(self.deadline).checked_sub(t).filter(|n|*n>0).ok_or(Error::Clock)?;
        let wall=self.wall.min(tokio::time::Instant::now()+std::time::Duration::from_millis(remaining));
        // A terminal read is blocking even on an otherwise async runtime.
        // One ordinary thread waits for one bounded line; on timeout/stop,
        // drop its receiver and end this foreground command. No Tokio
        // blocking-pool task can keep runtime shutdown waiting for stdin.
        let(tx,rx)=tokio::sync::oneshot::channel();
        let reader=std::thread::Builder::new().name("marketplace-consent".into()).spawn(move||{
            let mut line=String::new();
            let result=io::stdin().lock().take(128).read_line(&mut line).map(|_|line);
            let _=tx.send(result);
        }).map_err(|_|Error::Denied)?;
        drop(reader);
        let flag=self.cancelled.clone();
        let line=tokio::select!{
            biased;
            _=tokio::time::sleep_until(wall)=>{self.cancelled.store(true,Ordering::Release);return Err(Error::Clock);},
            _=async{while !flag.load(Ordering::Acquire){tokio::time::sleep(std::time::Duration::from_millis(50)).await;}}=>return Err(Error::Denied),
            result=rx=>result.map_err(|_|Error::Denied)?.map_err(|_|Error::Denied)?,
        };
        if !line.ends_with('\n')||line.trim_end_matches(['\r','\n'])!=hex(req.fingerprint){
            self.cancelled.store(true,Ordering::Release);return Err(Error::Denied);
        }
        let t=self.current(&req.scope,self.revision).ok_or(Error::Clock)?;
        let expires=t.checked_add(30_000).ok_or(Error::Clock)?.min(deadline).min(self.deadline);
        Policy::new(vec![Rule{scope:req.scope.clone(),action:req.action,decision:Decision::Ask,
            fingerprint:Some(req.fingerprint)}]).approve(req,t,expires).map_err(|_|Error::Denied)
    }
}
struct ModelEdit{artifact:String,publisher:String,license:String,architecture:String,quantization:String,provenance:[u8;32]}
struct RegistryEdit{key:registry_sync::Key,publisher:String,license:String,evidence:[u8;32]}
enum Selection{Model(Query,&'static str,Option<ModelEdit>),Registry(Versions,String,Option<RegistryEdit>),
    Custom(ai_tool_broker::marketplace_catalog::custom::Draft)}
fn parse_hash(v:&OsString)->io::Result<[u8;32]>{
    let s=arg(v)?;
    if s.len()!=64||!s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)){return Err(denied());}
    let mut hash=[0;32];
    for(i,pair)in s.as_bytes().chunks_exact(2).enumerate(){
        hash[i]=u8::from_str_radix(std::str::from_utf8(pair).map_err(|_|denied())?,16).map_err(|_|denied())?;
    }
    if hash==[0;32]{return Err(denied());}Ok(hash)
}
fn model_edit(artifact:&OsString,publisher:&OsString,license:&OsString,architecture:&OsString,quantization:&OsString,provenance:&OsString)->io::Result<ModelEdit>{
    Ok(ModelEdit{artifact:arg(artifact)?.into(),publisher:arg(publisher)?.into(),license:arg(license)?.into(),
        architecture:arg(architecture)?.into(),quantization:arg(quantization)?.into(),provenance:parse_hash(provenance)?})
}
fn fresh_nonce()->io::Result<[u8;32]>{
    let mut n=[0;32];std::fs::File::open("/dev/urandom")?.read_exact(&mut n)?;
    if n==[0;32]{return Err(denied());}Ok(n)
}
/// Bind exact cache generation/hash, owner, settings and session to the
/// approval. No extension of TTL or trust from this inert metadata write.
async fn cache_review(cache:&mut LocalMarketplaceCache<'_>,kind:Kind,session:&SessionScope,revision:u64,
    replace_expired:bool,now:u64)->Result<(u64,[u8;32])>{
    let prior=cache.load(kind).await.map_err(|_|denied())?;
    if prior.as_ref().is_some_and(|p|p.fetched_ms>=now)||prior.as_ref().is_some_and(|p|p.expired(now))!=replace_expired{
        return Err(io::Error::other("catalog freshness changed; use --replace-expired only to replace an expired snapshot").into());
    }
    let generation=prior.as_ref().map_or(0,|p|p.generation);
    let mut bytes=b"f17-operator-cache-review-v2".to_vec();
    bytes.push(u8::from(replace_expired));
    bytes.push(match kind{Kind::Models=>1,Kind::Connectors=>2,Kind::ModelMarks=>3});
    bytes.extend_from_slice(&cache.owner());bytes.extend_from_slice(&generation.to_le_bytes());
    bytes.extend_from_slice(&revision.to_le_bytes());bytes.extend_from_slice(&prior.as_ref().map_or([0;32],|p|p.hash));
    bytes.extend_from_slice(&(session.session.as_str().len() as u64).to_le_bytes());
    bytes.extend_from_slice(session.session.as_str().as_bytes());bytes.extend_from_slice(&fresh_nonce()?);
    Ok((generation,payload_digest(&bytes)))
}
async fn approve_cache(host:&mut TerminalHost<'_>,effective:&operational_policy::Effective,scope:&Scope,
    fingerprint:[u8;32],description:&str,deadline:u64)->Result<(u64,u64)>{
    let req=Request{scope:scope.clone(),action:Action::Write,fingerprint};
    if effective.policy.decide(&req)!=Decision::Ask{return Err(denied().into());}
    let a=host.approve(&req,description,deadline).await.map_err(|_|denied())?;
    let expires=a.expires_ms().min(deadline);
    let t=host.current(scope,effective.revision).filter(|n|*n<expires).ok_or_else(denied)?;
    if !effective.policy.authorize(&req,Some(a),t).map_err(|_|denied())?.matches(&req,t){return Err(denied().into());}
    Ok((t,expires))
}
pub(super) async fn run(args:&[OsString])->Result<bool>{
    let Some(command)=args.first().and_then(|v|v.to_str())else{return Ok(false);};
    if !matches!(command,"lab-hf-search"|"lab-hf-revision"|"lab-ollama-manifest"|"lab-registry-search"|
        "lab-hf-review"|"lab-ollama-review"|"lab-registry-review"|"lab-custom-mcp-save"){return Ok(false);}
    if !io::stdin().is_terminal()||!io::stderr().is_terminal(){return Err(denied().into());}
    let [_,dir,owner,cache_dir,workspace,project,conversation,session,rest @ ..]=args else{return Err(denied().into());};
    let owner=arg(owner)?;let project=arg(project)?;
    let scope=Scope::parse_operator_scope(owner,arg(workspace)?,if project=="-"{None}else{Some(project)},arg(conversation)?)
        .map_err(|_|denied())?;
    let binding=SessionScope{
        session:ai_domain::SessionId::parse(arg(session)?).map_err(|_|denied())?,
        conversation:scope.conversation.clone().ok_or_else(denied)?,
        workspace:scope.workspace.clone(),project:scope.project.clone(),
    };
    let replace_expired=rest.last().is_some_and(|v|v=="--replace-expired");
    if replace_expired&&!matches!(command,"lab-hf-review"|"lab-ollama-review"|"lab-registry-review"){
        return Err(denied().into());
    }
    let rest=if replace_expired{&rest[..rest.len()-1]}else{rest};
    let selection=match(command,rest){
        ("lab-hf-search",[q])=>Selection::Model(Query::HfSearch(arg(q)?.into()),"huggingface.co",None),
        ("lab-hf-revision",[repo,rev])=>Selection::Model(Query::HfRevision{repo:arg(repo)?.into(),revision:arg(rev)?.into()},"huggingface.co",None),
        ("lab-ollama-manifest",[namespace,model,tag])=>Selection::Model(Query::OllamaManifest{
            namespace:arg(namespace)?.into(),model:arg(model)?.into(),tag:arg(tag)?.into()},"registry.ollama.ai",None),
        ("lab-registry-search",[versions,q])=>Selection::Registry(match arg(versions)?{
            "latest"=>Versions::Latest,"all"=>Versions::All,_=>return Err(denied().into()),
        },arg(q)?.into(),None),
        ("lab-hf-review",[repo,rev,artifact,publisher,license,architecture,quantization,provenance])=>
            Selection::Model(Query::HfRevision{repo:arg(repo)?.into(),revision:arg(rev)?.into()},"huggingface.co",
                Some(model_edit(artifact,publisher,license,architecture,quantization,provenance)?)),
        ("lab-ollama-review",[namespace,model,tag,artifact,publisher,license,architecture,quantization,provenance])=>
            Selection::Model(Query::OllamaManifest{namespace:arg(namespace)?.into(),model:arg(model)?.into(),tag:arg(tag)?.into()},
                "registry.ollama.ai",Some(model_edit(artifact,publisher,license,architecture,quantization,provenance)?)),
        ("lab-registry-review",[q,name,version,publisher,license,evidence])=>
            Selection::Registry(Versions::All,arg(q)?.into(),Some(RegistryEdit{
                key:registry_sync::Key{name:arg(name)?.into(),version:arg(version)?.into()},
                publisher:arg(publisher)?.into(),license:arg(license)?.into(),evidence:parse_hash(evidence)?})),
        ("lab-custom-mcp-save",[id,version,endpoint])=>
            Selection::Custom(ai_tool_broker::marketplace_catalog::custom::Draft{
                id:arg(id)?.into(),version:arg(version)?.into(),endpoint:arg(endpoint)?.into()}),
        _=>return Err(denied().into()),
    };
    let domain=match &selection{Selection::Model(_,domain,_)=>*domain,Selection::Registry(..)=>registry_sync::DOMAIN,
        Selection::Custom(_)=>""};
    let allow_write=matches!(&selection,Selection::Model(_,_,Some(_))|Selection::Registry(_,_,Some(_))|Selection::Custom(_));
    let uid=ai_ipc::linux::local_uid()?;
    let dir=ai_ipc::linux::checked_directory(Path::new(dir))?;
    let cache_dir=ai_ipc::linux::checked_directory(Path::new(cache_dir))?;
    let db=Instance::open(&dir).await?;
    let result:Result<()>=async{
        db.verify_marketplace_session(uid,owner,&binding).await.map_err(|_|denied())?;
        let mut cache=db.marketplace_sidecar(uid,owner,&cache_dir,false).await.map_err(|_|denied())?;
        let mut rules=Vec::new();
        if !matches!(&selection,Selection::Custom(_)){
            rules.push(Rule{scope:scope.clone(),action:Action::Network,decision:Decision::Ask,fingerprint:None});
        }
        if allow_write{rules.push(Rule{scope:scope.clone(),action:Action::Write,decision:Decision::Ask,fingerprint:None});}
        let base=Policy::new(rules);
        let effective=operational_policy::resolve(&db,uid,&scope,base,true).await.map_err(|_|denied())?;
        if allow_write&&!effective.restrictions.filesystem_writes{return Err(denied().into());}
        let start=now().ok_or_else(denied)?;let deadline=start.checked_add(300_000).ok_or_else(denied)?;
        let cancelled=Arc::new(AtomicBool::new(false));
        let flag=cancelled.clone();
        let mut signals=crate::stop_signals::StopSignals::register()?;
        let signal=tokio::spawn(async move{signals.wait().await;flag.store(true,Ordering::Release);});
        let mut host=TerminalHost{_lease:&db,uid,scope:scope.clone(),revision:effective.revision,
            cancelled:cancelled.clone(),last:start,deadline,wall:tokio::time::Instant::now()+std::time::Duration::from_secs(300),allow_write};
        let work:Result<()>=async{
            if let Selection::Custom(draft)=&selection{
                let t=host.current(&scope,effective.revision).ok_or_else(denied)?;
                let(generation,nonce)=cache_review(&mut cache,Kind::Connectors,&binding,effective.revision,false,t).await?;
                let expires=t.checked_add(24*60*60*1000).ok_or_else(denied)?;
                let pending=catalog_cache::connectors::preview_custom(&mut cache,&scope,generation,draft,nonce,t,expires,true)
                    .await.map_err(|_|denied())?;
                let description=format!("Save manual MCP configuration {:?}@{:?}, endpoint {:?}, manifest {}; no connection or installation; cache generation {generation}",
                    pending.entry().key.id,pending.entry().key.version,pending.entry().endpoint,hex(pending.entry().manifest_sha256));
                let deadline=deadline.min(pending.expires_ms());
                if effective.policy.decide(pending.request())!=Decision::Ask{return Err(denied().into());}
                let approval=host.approve(pending.request(),&description,deadline).await.map_err(|_|denied())?;
                let approval_end=approval.expires_ms().min(deadline);
                db.verify_marketplace_session(uid,owner,&binding).await.map_err(|_|denied())?;
                let t=host.current(&scope,effective.revision).filter(|n|*n<approval_end).ok_or_else(denied)?;
                let next=catalog_cache::connectors::apply_custom(&mut cache,&scope,pending,&effective.policy,approval,t,true)
                    .await.map_err(|_|io::Error::other("custom catalog write rejected or uncertain; inspect catalog before retrying"))?;
                db.verify_marketplace_session(uid,owner,&binding).await.map_err(|_|io::Error::other("catalog may be saved; inspect before retrying"))?;
                host.current(&scope,effective.revision).filter(|n|*n<approval_end)
                    .ok_or_else(||io::Error::other("catalog may be saved; inspect before retrying"))?;
                println!("cache_generation={} saved=true trust_restored=false network_used=false installation_performed=false",next);
                return Ok(());
            }
            let mut remote=RemotePolicy::new(scope.clone(),vec![domain.into()],Limits{
                redirects:0,wire_bytes:upstream::CAP as u64,decoded_bytes:upstream::CAP as u64,
            }).map_err(|_|denied())?;
            remote.set_enabled(true);
            let ctx=QueryContext::new(&cache,&scope,&effective,remote,deadline,&mut host).map_err(|_|denied())?;
            let cancel=||{let f=cancelled.clone();async move{
                while !f.load(Ordering::Acquire){tokio::time::sleep(std::time::Duration::from_millis(50)).await;}
            }};
            match selection{
                Selection::Model(query,_,edit)=>{
                    let s=catalog_sync::model_query(ctx,query,None,&mut host,cancel).await.map_err(|_|denied())?;
                    db.verify_marketplace_session(uid,owner,&binding).await.map_err(|_|denied())?;
                    host.current(&scope,effective.revision).ok_or_else(denied)?;
                    if let Some(edit)=edit{
                        let(generation,nonce)=cache_review(&mut cache,Kind::Models,&binding,effective.revision,replace_expired,host.current(&scope,effective.revision).ok_or_else(denied)?).await?;
                        let proposed=upstream::Review{snapshot:s.fingerprint(),artifact:edit.artifact,publisher:edit.publisher,
                            license:edit.license,architecture:edit.architecture,quantization:edit.quantization,
                            provenance:edit.provenance,standalone_verified:true};
                        let t=host.current(&scope,effective.revision).ok_or_else(denied)?;
                        let fingerprint=s.attestation_fingerprint(cache.owner(),&proposed,nonce,t).map_err(|_|denied())?;
                        let artifact=match s.payload(){
                            upstream::Payload::Hf{artifacts,..}|upstream::Payload::Ollama{artifacts,standalone_candidate:true,..}=>
                                artifacts.iter().find(|a|a.name==proposed.artifact).ok_or_else(denied)?,
                            _=>return Err(denied().into()),
                        };
                        let description=format!("Attest independent provenance/license and standalone GGUF; save inert catalog card at generation {generation}; replace entire expired catalog={replace_expired} (if true, all other old cards omitted; installed models and marks unchanged): {:?}, {:?}, {:?}, {:?}, {:?}, bytes {}, SHA-256 {}, provenance {}",
                            proposed.artifact,proposed.publisher,proposed.license,proposed.architecture,proposed.quantization,
                            artifact.bytes,artifact.digest,hex(proposed.provenance));
                        let(_,approval_end)=approve_cache(&mut host,&effective,&scope,fingerprint,&description,deadline).await?;
                        db.verify_marketplace_session(uid,owner,&binding).await.map_err(|_|denied())?;
                        let t=host.current(&scope,effective.revision).filter(|n|*n<approval_end).ok_or_else(denied)?;
                        let candidate=s.review(cache.owner(),proposed,t,true).map_err(|_|denied())?;
                        let next=if replace_expired{
                            catalog_cache::models::replace_expired_reviewed(&mut cache,generation,&[candidate],t,true).await
                        }else{
                            catalog_cache::models::merge_reviewed(&mut cache,generation,&[candidate],t,true).await
                        }.map_err(|_|io::Error::other("catalog write rejected or uncertain; inspect saved catalog before retrying"))?;
                        db.verify_marketplace_session(uid,owner,&binding).await.map_err(|_|io::Error::other("catalog may be saved; inspect before retrying"))?;
                        host.current(&scope,effective.revision).filter(|n|*n<approval_end)
                            .ok_or_else(||io::Error::other("catalog may be saved; inspect before retrying"))?;
                        println!("cache_generation={} saved=true trust_restored=false",next);
                    }else{
                        println!("snapshot={} source={} online={} payload={:?}",
                            hex(s.fingerprint()),hex(s.source_digest()),s.online_observed(),s.payload());
                    }
                },
                Selection::Registry(versions,query,edit)=>{
                    let mut epoch=[0;32];std::fs::File::open("/dev/urandom")?.read_exact(&mut epoch)?;
                    if epoch==[0;32]{return Err(denied().into());}
                    let s=catalog_sync::registry_query(ctx,epoch,&query,versions,&mut host,cancel).await.map_err(|_|denied())?;
                    db.verify_marketplace_session(uid,owner,&binding).await.map_err(|_|denied())?;
                    host.current(&scope,effective.revision).ok_or_else(denied)?;
                    if let Some(edit)=edit{
                        let(generation,nonce)=cache_review(&mut cache,Kind::Connectors,&binding,effective.revision,replace_expired,host.current(&scope,effective.revision).ok_or_else(denied)?).await?;
                        let record=s.records(&scope).map_err(|_|denied())?.find(|r|r.key==edit.key).ok_or_else(denied)?;
                        let endpoint=record.remote.as_deref().ok_or_else(denied)?;
                        let t=host.current(&scope,effective.revision).ok_or_else(denied)?;
                        let candidate=s.remote_candidate(&scope,&edit.key,endpoint,&edit.publisher,&edit.license,t).map_err(|_|denied())?;
                        let mut review=registry_sync::RemoteReview{discovery:record.digest,endpoint,publisher:&edit.publisher,
                            license:&edit.license,manifest:candidate.manifest_sha256,evidence:edit.evidence,confirmed:false};
                        let fingerprint=s.remote_review_fingerprint(&scope,&edit.key,&review,nonce,t).map_err(|_|denied())?;
                        let description=format!("Attest independent publisher/endpoint/license review; save selected inert connector card at generation {generation}; replace entire expired catalog={replace_expired} (if true, all other old cards omitted; installed connectors unchanged): {:?}@{:?}, endpoint {:?}, publisher {:?}, license {:?}, manifest {}, evidence {}",
                            edit.key.name,edit.key.version,endpoint,edit.publisher,edit.license,hex(review.manifest),hex(review.evidence));
                        let(_,approval_end)=approve_cache(&mut host,&effective,&scope,fingerprint,&description,deadline.min(s.expires())).await?;
                        db.verify_marketplace_session(uid,owner,&binding).await.map_err(|_|denied())?;
                        let t=host.current(&scope,effective.revision).filter(|n|*n<approval_end).ok_or_else(denied)?;
                        review.confirmed=true;
                        let reviewed=s.review_remote(&scope,&edit.key,review,t).map_err(|_|denied())?;
                        let next=if replace_expired{
                            catalog_cache::connectors::replace_expired_registry(&mut cache,&scope,generation,&s,vec![reviewed],t,true).await
                        }else{
                            catalog_cache::connectors::merge_registry_selected(&mut cache,&scope,generation,&s,vec![reviewed],t,true).await
                        }.map_err(|_|io::Error::other("catalog write rejected or uncertain; inspect saved catalog before retrying"))?;
                        db.verify_marketplace_session(uid,owner,&binding).await.map_err(|_|io::Error::other("catalog may be saved; inspect before retrying"))?;
                        host.current(&scope,effective.revision).filter(|n|*n<approval_end)
                            .ok_or_else(||io::Error::other("catalog may be saved; inspect before retrying"))?;
                        println!("cache_generation={} saved=true trust_restored=false",next);
                    }else{
                        println!("snapshot={} expires_ms={}",hex(s.digest()),s.expires());
                        for r in s.records(&scope).map_err(|_|denied())?{
                            println!("name={:?} version={:?} status={:?} latest={} remote_candidate={} packages={} digest={}",
                                r.key.name,r.key.version,r.status,r.latest,r.remote.is_some(),r.packages,hex(r.digest));
                        }
                    }
                },
                Selection::Custom(_)=>return Err(denied().into()),
            }
            println!("publisher_verified=false download_authorized=false installation_performed=false");
            Ok(())
        }.await;
        signal.abort();
        cache.close().await.map_err(|_|denied())?;
        work
    }.await;
    db.close().await;result?;Ok(true)
}
