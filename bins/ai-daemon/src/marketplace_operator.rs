//! Explicit foreground public metadata consumer for the offline daemon.
//! Instance and sidecar leases remain held for the complete operation.
//! Only the authenticated local terminal can grant the exact Network
//! requests; saved safety settings may deny or further restrict them.
//! Never installs, downloads a model, mutates catalog trust or contacts a
//! discovered MCP endpoint. No grants are persisted or exposed to IPC.
use ai_daemon::{catalog_sync::{self,Host,QueryContext},operational_policy};
use ai_model_store::upstream::{self,Query};
use ai_persistence::{Instance,remote_tool_preferences::SessionScope};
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
    cancelled:Arc<AtomicBool>,last:u64,deadline:u64,wall:tokio::time::Instant,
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
        if req.action!=Action::Network||!io::stdin().is_terminal()||!io::stderr().is_terminal()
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
        Policy::new(vec![Rule{scope:req.scope.clone(),action:Action::Network,decision:Decision::Ask,
            fingerprint:Some(req.fingerprint)}]).approve(req,t,expires).map_err(|_|Error::Denied)
    }
}
enum Selection{Model(Query,&'static str),Registry(Versions,String)}
pub(super) async fn run(args:&[OsString])->Result<bool>{
    let Some(command)=args.first().and_then(|v|v.to_str())else{return Ok(false);};
    if !matches!(command,"lab-hf-search"|"lab-hf-revision"|"lab-ollama-manifest"|"lab-registry-search"){return Ok(false);}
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
    let selection=match(command,rest){
        ("lab-hf-search",[q])=>Selection::Model(Query::HfSearch(arg(q)?.into()),"huggingface.co"),
        ("lab-hf-revision",[repo,rev])=>Selection::Model(Query::HfRevision{repo:arg(repo)?.into(),revision:arg(rev)?.into()},"huggingface.co"),
        ("lab-ollama-manifest",[namespace,model,tag])=>Selection::Model(Query::OllamaManifest{
            namespace:arg(namespace)?.into(),model:arg(model)?.into(),tag:arg(tag)?.into()},"registry.ollama.ai"),
        ("lab-registry-search",[versions,q])=>Selection::Registry(match arg(versions)?{
            "latest"=>Versions::Latest,"all"=>Versions::All,_=>return Err(denied().into()),
        },arg(q)?.into()),
        _=>return Err(denied().into()),
    };
    let domain=match &selection{Selection::Model(_,domain)=>*domain,Selection::Registry(..)=>registry_sync::DOMAIN};
    let uid=ai_ipc::linux::local_uid()?;
    let dir=ai_ipc::linux::checked_directory(Path::new(dir))?;
    let cache_dir=ai_ipc::linux::checked_directory(Path::new(cache_dir))?;
    let db=Instance::open(&dir).await?;
    let result:Result<()>=async{
        db.verify_marketplace_session(uid,owner,&binding).await.map_err(|_|denied())?;
        let cache=db.marketplace_sidecar(uid,owner,&cache_dir,false).await.map_err(|_|denied())?;
        let base=Policy::new(vec![Rule{scope:scope.clone(),action:Action::Network,
            decision:Decision::Ask,fingerprint:None}]);
        let effective=operational_policy::resolve(&db,uid,&scope,base,true).await.map_err(|_|denied())?;
        let start=now().ok_or_else(denied)?;let deadline=start.checked_add(300_000).ok_or_else(denied)?;
        let cancelled=Arc::new(AtomicBool::new(false));
        let flag=cancelled.clone();
        let mut signals=crate::stop_signals::StopSignals::register()?;
        let signal=tokio::spawn(async move{signals.wait().await;flag.store(true,Ordering::Release);});
        let mut host=TerminalHost{_lease:&db,uid,scope:scope.clone(),revision:effective.revision,
            cancelled:cancelled.clone(),last:start,deadline,wall:tokio::time::Instant::now()+std::time::Duration::from_secs(300)};
        let work:Result<()>=async{
            let mut remote=RemotePolicy::new(scope.clone(),vec![domain.into()],Limits{
                redirects:0,wire_bytes:upstream::CAP as u64,decoded_bytes:upstream::CAP as u64,
            }).map_err(|_|denied())?;
            remote.set_enabled(true);
            let ctx=QueryContext::new(&cache,&scope,&effective,remote,deadline,&mut host).map_err(|_|denied())?;
            let cancel=||{let f=cancelled.clone();async move{
                while !f.load(Ordering::Acquire){tokio::time::sleep(std::time::Duration::from_millis(50)).await;}
            }};
            match selection{
                Selection::Model(query,_)=>{
                    let s=catalog_sync::model_query(ctx,query,None,&mut host,cancel).await.map_err(|_|denied())?;
                    db.verify_marketplace_session(uid,owner,&binding).await.map_err(|_|denied())?;
                    host.current(&scope,effective.revision).ok_or_else(denied)?;
                    println!("snapshot={} source={} online={} payload={:?}",
                        hex(s.fingerprint()),hex(s.source_digest()),s.online_observed(),s.payload());
                },
                Selection::Registry(versions,query)=>{
                    let mut epoch=[0;32];std::fs::File::open("/dev/urandom")?.read_exact(&mut epoch)?;
                    if epoch==[0;32]{return Err(denied().into());}
                    let s=catalog_sync::registry_query(ctx,epoch,&query,versions,&mut host,cancel).await.map_err(|_|denied())?;
                    db.verify_marketplace_session(uid,owner,&binding).await.map_err(|_|denied())?;
                    host.current(&scope,effective.revision).ok_or_else(denied)?;
                    println!("snapshot={} expires_ms={}",hex(s.digest()),s.expires());
                    for r in s.records(&scope).map_err(|_|denied())?{
                        println!("name={:?} version={:?} status={:?} latest={} remote_candidate={} packages={} digest={}",
                            r.key.name,r.key.version,r.status,r.latest,r.remote.is_some(),r.packages,hex(r.digest));
                    }
                },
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
