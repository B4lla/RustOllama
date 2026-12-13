//! Offline F15 status projection, using existing daemon read API and F01 lease.
//! No process launch, live progress, task result content or execution authority.
use crate::{Locale,catalog_capture::{self,Failure}};
use ai_daemon::agent_catalog::{Error as HostError,status::StatusQuery};
use ai_domain::{ConversationId,RunId};
use ai_persistence::{OfflineProjectReview,StoreError};
use serde::Deserialize;
use std::{ffi::OsString,io,path::PathBuf,sync::atomic::AtomicBool};
const INDEX:usize=32;
const TASK_PAGE:usize=8;
const MAX_TASKS:usize=128;
const MAX_JSON:usize=512*1024;
#[derive(Clone)]
pub(crate) struct Config{data:PathBuf,catalog:PathBuf,chat:ConversationId}
pub(crate) fn split_startup_args(mut args:Vec<OsString>)->io::Result<(Vec<OsString>,Option<Config>)>{
    let positions:Vec<_>=args.iter().enumerate().filter_map(|(i,a)|(a=="--agent-status").then_some(i)).collect();
    if positions.is_empty(){return Ok((args,None));}
    let invalid=||io::Error::new(io::ErrorKind::InvalidInput,"--agent-status requires absolute disjoint data/catalog directories and chat ID");
    let i=positions[0];
    if positions.len()!=1||i==0||i.checked_add(4)!=Some(args.len()){return Err(invalid());}
    let tail=args.split_off(i);
    let [_,data,catalog,chat]=tail.as_slice()else{return Err(invalid());};
    let data=PathBuf::from(data);let catalog=PathBuf::from(catalog);
    if !data.is_absolute()||!catalog.is_absolute()||data.starts_with(&catalog)||catalog.starts_with(&data){return Err(invalid());}
    let chat=ConversationId::parse(chat.to_str().ok_or_else(invalid)?).map_err(|_|invalid())?;
    Ok((args,Some(Config{data,catalog,chat})))
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub(crate) enum Query{Index(Option<String>),Run(String)}
fn key_ok(k:&str)->bool{k.len()==64&&k.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f'))&&k.bytes().any(|b|b!=b'0')}
fn args(q:&Query)->Result<Vec<OsString>,Failure>{match q{
    Query::Index(None)=>Ok(vec![]),
    Query::Index(Some(key)) if key_ok(key)=>Ok(vec!["--after".into(),key.into()]),
    Query::Run(key) if key_ok(key)=>Ok(vec!["--run".into(),key.into()]),
    _=>Err(Failure::Invalid),
}}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Summary{run_key:String,run:String,fully_archived:bool,recorded_tasks:usize,terminal_tasks:usize}
impl Summary{fn valid(&self)->bool{key_ok(&self.run_key)&&RunId::parse(&self.run).is_ok()&&self.recorded_tasks<=MAX_TASKS&&self.terminal_tasks<=self.recorded_tasks&&(!self.fully_archived||self.recorded_tasks==self.terminal_tasks)}}
#[derive(Deserialize)]
#[serde(rename_all="snake_case")]
enum Outcome{Accepted,Rejected,Failed,Blocked,Cancelled}
#[derive(Deserialize)]
#[serde(rename_all="snake_case")]
enum Process{SupervisorPresent,WorkerPresent,ExitedWithoutResult,OperatorAttestedExit,Unverified}
#[derive(Clone,Copy,Deserialize,PartialEq,Eq)]
#[serde(rename_all="snake_case")]
enum Source{DispatchIntent,TaskReceipt,Archive}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Usage{user_cpu_us:u64,system_cpu_us:u64,peak_rss_bytes:u64}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Task{task:String,agent:String,node:Option<u64>,token_budget:u64,reported_tokens:Option<u64>,resources:Option<Usage>,outcome:Option<Outcome>,process:Option<Process>,source:Source}
impl Task{
    fn valid(&self,archived:bool)->bool{
        ai_ipc::delegation::valid_task_id(&self.task)&&ai_ipc::delegation::valid_task_id(&self.agent)
        &&(archived==(self.source==Source::Archive))
        &&(if self.source==Source::DispatchIntent{self.outcome.is_none()&&self.reported_tokens.is_none()&&self.resources.is_none()}else{self.outcome.is_some()&&self.process.is_none()})
        &&self.resources.as_ref().is_none_or(|r|r.user_cpu_us.checked_add(r.system_cpu_us).is_some()&&r.peak_rss_bytes>0&&r.peak_rss_bytes%1024==0)
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Detail{run_key:String,run:String,fully_archived:bool,recorded_tasks:usize,terminal_tasks:usize,tasks:Vec<Task>}
#[derive(Deserialize)]
#[serde(tag="view",rename_all="snake_case",deny_unknown_fields)]
enum Wire{Index{version:u16,runs:Vec<Summary>,next_after:Option<String>},Run{version:u16,run:Option<Detail>}}
pub(crate) struct Snapshot{chat:ConversationId,wire:Wire}
fn parse(chat:ConversationId,q:&Query,raw:&str)->Result<Snapshot,Failure>{
    if raw.len()>MAX_JSON{return Err(Failure::Limit);}
    let wire:Wire=serde_json::from_str(raw).map_err(|_|Failure::Invalid)?;
    match (q,&wire){
        (Query::Index(after),Wire::Index{version:1,runs,next_after})=>{
            if runs.len()>INDEX||runs.iter().any(|r|!r.valid())||runs.windows(2).any(|p|p[0].run_key>=p[1].run_key)
                ||runs.first().is_some_and(|r|after.as_ref().is_some_and(|a|&r.run_key<=a)){return Err(Failure::Invalid);}
            if let Some(next)=next_after{if runs.len()!=INDEX||runs.last().map(|r|&r.run_key)!=Some(next){return Err(Failure::Invalid);}}
        }
        (Query::Run(key),Wire::Run{version:1,run:Some(r)})=>{
            let summary=Summary{run_key:r.run_key.clone(),run:r.run.clone(),fully_archived:r.fully_archived,recorded_tasks:r.recorded_tasks,terminal_tasks:r.terminal_tasks};
            let unique:std::collections::BTreeSet<_>=r.tasks.iter().map(|t|t.task.as_str()).collect();
            if &r.run_key!=key||!summary.valid()||r.tasks.len()!=r.recorded_tasks||unique.len()!=r.tasks.len()
                ||r.tasks.iter().any(|t|!t.valid(r.fully_archived))||r.tasks.iter().filter(|t|t.outcome.is_some()).count()!=r.terminal_tasks{return Err(Failure::Invalid);}
        }
        (Query::Run(_),Wire::Run{version:1,run:None})=>return Err(Failure::Changed),
        _=>return Err(Failure::Invalid),
    }
    Ok(Snapshot{chat,wire})
}
fn store_error(e:StoreError)->Failure{match e{StoreError::Busy=>Failure::Busy,StoreError::UnsafePath=>Failure::UnsafeFile,StoreError::Io(_)|StoreError::Sql(_)|StoreError::MissingDatabase=>Failure::Io,_=>Failure::Invalid}}
fn host_error(e:HostError)->Failure{match e{HostError::Busy=>Failure::Busy,HostError::UnsafePath=>Failure::UnsafeFile,HostError::Limit=>Failure::Limit,HostError::Io(_)=>Failure::Io,_=>Failure::Invalid}}
pub(crate) fn run(config:Config,query:Query,cancel:&AtomicBool)->Result<Snapshot,Failure>{
    catalog_capture::check(cancel)?;
    let args=args(&query)?;
    let data=ai_ipc::linux::checked_directory(&config.data).map_err(|_|Failure::UnsafeFile)?;
    let catalog=ai_ipc::linux::checked_directory(&config.catalog).map_err(|_|Failure::UnsafeFile)?;
    if data.starts_with(&catalog)||catalog.starts_with(&data){return Err(Failure::UnsafeFile);}
    let rt=tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_|Failure::Io)?;
    let raw=rt.block_on(async{
        let lease=OfflineProjectReview::open_conversation(&data,&config.chat).await.map_err(store_error)?;
        let observed=(||{
            catalog_capture::check(cancel)?;
            StatusQuery::parse(&args).map_err(host_error)?.read(&catalog,lease.scope()).map_err(host_error)
        })();
        lease.finish().await.map_err(store_error)?;
        observed
    })?;
    catalog_capture::check(cancel)?;
    parse(config.chat,&query,&raw)
}
fn tr(l:Locale,en:&'static str,es:&'static str)->&'static str{match l{Locale::En=>en,Locale::Es=>es}}
fn optional(l:Locale,n:Option<u64>)->String{n.map_or_else(||tr(l,"unknown","desconocido").into(),|n|n.to_string())}
impl Snapshot{
    pub(crate) fn count(&self)->usize{match &self.wire{Wire::Index{runs,..}=>runs.len(),_=>0}}
    pub(crate) fn key(&self,i:usize)->Option<&str>{match &self.wire{Wire::Index{runs,..}=>runs.get(i).map(|r|r.run_key.as_str()),_=>None}}
    pub(crate) fn next(&self)->Option<Query>{match &self.wire{Wire::Index{next_after:Some(k),..}=>Some(Query::Index(Some(k.clone()))),_=>None}}
    fn task_count(&self)->usize{match &self.wire{Wire::Run{run:Some(r),..}=>r.tasks.len(),_=>0}}
    pub(crate) fn previous_task(&self,start:usize)->Option<usize>{start.checked_sub(TASK_PAGE).filter(|n|*n<self.task_count())}
    pub(crate) fn next_task(&self,start:usize)->Option<usize>{start.checked_add(TASK_PAGE).filter(|n|*n<self.task_count())}
    pub(crate) fn lines(&self,l:Locale,selected:Option<usize>,start:usize)->Vec<String>{
        let mut rows=vec![format!("{}: {}",tr(l,"Conversation","Conversación"),self.chat.as_str())];
        match &self.wire{
            Wire::Index{runs,..}=>{
                for (i,r) in runs.iter().enumerate(){rows.push(format!("{}{} · {} · {} {}/{}",if selected==Some(i){"▸ "}else{""},r.run,
                    if r.fully_archived{tr(l,"Archived","Archivada")}else{tr(l,"Not fully archived","No archivada por completo")},
                    tr(l,"Terminal tasks","Tareas terminales"),r.terminal_tasks,r.recorded_tasks));}
                if runs.is_empty(){rows.push(tr(l,"No saved runs on this page","No hay ejecuciones guardadas en esta página").into());}
            }
            Wire::Run{run:Some(r),..}=>{
                rows.push(format!("{}: {} · {} {}/{}",tr(l,"Run","Ejecución"),r.run,tr(l,"Terminal tasks","Tareas terminales"),r.terminal_tasks,r.recorded_tasks));
                for t in r.tasks.iter().skip(start).take(TASK_PAGE){
                    let status=match &t.outcome{
                        Some(Outcome::Accepted)=>tr(l,"Accepted","Aceptada"),Some(Outcome::Rejected)=>tr(l,"Rejected","Rechazada"),
                        Some(Outcome::Failed)=>tr(l,"Failed","Fallida"),Some(Outcome::Blocked)=>tr(l,"Blocked","Bloqueada"),
                        Some(Outcome::Cancelled)=>tr(l,"Cancelled","Cancelada"),None=>tr(l,"No terminal receipt","Sin recibo terminal")};
                    let source=match t.source{Source::DispatchIntent=>tr(l,"Dispatch intent","Intención de despacho"),Source::TaskReceipt=>tr(l,"Task receipt","Recibo de tarea"),Source::Archive=>tr(l,"Archive","Archivo")};
                    rows.push(format!("{} / {} · {status} · {source} · {}: {}",t.task,t.agent,tr(l,"Node","Nodo"),optional(l,t.node)));
                    rows.push(format!("{}: {} · {}: {}",tr(l,"Token budget","Presupuesto de tokens"),t.token_budget,tr(l,"Reported tokens","Tokens informados"),optional(l,t.reported_tokens)));
                    if let Some(u)=&t.resources{rows.push(format!("CPU: {} + {} µs · RSS: {} B",u.user_cpu_us,u.system_cpu_us,u.peak_rss_bytes));}
                    if let Some(p)=&t.process{rows.push(match p{
                        Process::SupervisorPresent=>tr(l,"Supervisor observed","Supervisor observado"),Process::WorkerPresent=>tr(l,"Worker observed","Worker observado"),
                        Process::ExitedWithoutResult=>tr(l,"Exit without result","Salida sin resultado"),Process::OperatorAttestedExit=>tr(l,"Operator attested exit","Salida atestiguada por operador"),
                        Process::Unverified=>tr(l,"Process unverified","Proceso sin verificar")}.into());}
                }
            }
            _=>{}
        }
        rows.push(tr(l,"Saved metadata and point-in-time process observation only. No live progress, result body, approval or dispatch.",
            "Solo metadatos guardados y observación puntual del proceso. Sin progreso en vivo, cuerpo de resultado, aprobación ni despacho.").into());
        rows
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn cancelled_and_scope_arguments()->io::Result<()>{
        let dir=tempfile::tempdir()?;
        let (_,Some(c))=split_startup_args(vec!["fixtures".into(),"--agent-status".into(),dir.path().join("data").into_os_string(),dir.path().join("catalog").into_os_string(),"chat".into()])?else{panic!("missing config")};
        assert!(matches!(run(c,Query::Index(None),&AtomicBool::new(true)),Err(Failure::Cancelled)));
        assert!(args(&Query::Run("0".repeat(64))).is_err());Ok(())
    }
    #[test]fn task_projection_rejects_mismatched_terminal_and_scope_key()->io::Result<()>{
        let chat=ConversationId::parse("chat").map_err(|_|io::Error::other("chat"))?;
        let key="a".repeat(64);
        let mut raw=serde_json::json!({"view":"run","version":1,"run":{
            "run_key":key,"run":"r","fully_archived":false,"recorded_tasks":1,"terminal_tasks":0,
            "tasks":[{"task":"t","agent":"a","node":null,"token_budget":10,"reported_tokens":null,
                "outcome":null,"process":"unverified","source":"dispatch_intent"}]}});
        let query=Query::Run("a".repeat(64));
        let snap=parse(chat.clone(),&query,&raw.to_string()).map_err(|_|io::Error::other("detail"))?;
        assert!(snap.lines(Locale::En,None,0).join(" ").contains("No terminal receipt"));
        assert!(parse(chat.clone(),&Query::Run("b".repeat(64)),&raw.to_string()).is_err());
        raw["run"]["tasks"][0]["outcome"]=serde_json::json!("accepted");
        assert!(parse(chat,&query,&raw.to_string()).is_err());Ok(())
    }
    #[test]fn strict_index_and_no_terminal_inference()->io::Result<()>{
        let chat=ConversationId::parse("chat").map_err(|_|io::Error::other("chat"))?;
        let raw=serde_json::json!({"view":"index","version":1,"runs":[{"run_key":"a".repeat(64),"run":"r","fully_archived":false,"recorded_tasks":1,"terminal_tasks":0}],"next_after":null}).to_string();
        let snapshot=parse(chat.clone(),&Query::Index(None),&raw).map_err(|_|io::Error::other("index"))?;
        assert_eq!(snapshot.count(),1);assert!(snapshot.next().is_none());
        assert!(parse(chat.clone(),&Query::Index(Some("b".repeat(64))),&raw).is_err());
        assert!(parse(chat,&Query::Run("a".repeat(64)),&raw).is_err());Ok(())
    }
}
