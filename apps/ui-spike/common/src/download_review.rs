//! Offline exact-scope download observations. No queue control or network.
use crate::{Locale,catalog_capture::{self,Failure}};
use ai_domain::{ConversationId,ProjectId};
use ai_model_store::{Error,shared::{DownloadReview,DownloadStatusPage,Scope,JobState,TransferPhase}};
use ai_persistence::{OfflineProjectReview,StoreError};
use std::{ffi::OsString,io,path::PathBuf,sync::atomic::{AtomicBool,Ordering}};
const LIMIT:u32=16;
#[derive(Clone)]
enum Target{Project(ProjectId),Chat(ConversationId)}
#[derive(Clone)]
pub(crate) struct Config{data:PathBuf,cas:PathBuf,target:Target}
pub(crate) fn split_startup_args(mut args:Vec<OsString>)->io::Result<(Vec<OsString>,Option<Config>)>{
    let positions:Vec<_>=args.iter().enumerate().filter_map(|(i,a)|(a=="--download-review").then_some(i)).collect();
    if positions.is_empty(){return Ok((args,None));}
    let invalid=||io::Error::new(io::ErrorKind::InvalidInput,"--download-review requires absolute disjoint data/CAS dirs and project or chat ID");
    let i=positions[0];
    if positions.len()!=1||i==0||i.checked_add(5)!=Some(args.len()){return Err(invalid());}
    let tail=args.split_off(i);
    let [_,data,cas,kind,id]=tail.as_slice()else{return Err(invalid());};
    let data=PathBuf::from(data);let cas=PathBuf::from(cas);
    if !data.is_absolute()||!cas.is_absolute()||data.starts_with(&cas)||cas.starts_with(&data){return Err(invalid());}
    let id=id.to_str().ok_or_else(invalid)?;
    let target=match kind.to_str(){
        Some("project")=>Target::Project(ProjectId::parse(id).map_err(|_|invalid())?),
        Some("chat")=>Target::Chat(ConversationId::parse(id).map_err(|_|invalid())?),
        _=>return Err(invalid()),
    };
    Ok((args,Some(Config{data,cas,target})))
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) struct Query{after:Option<String>}
impl Query{pub(crate) fn first()->Self{Self{after:None}}}
fn hash_ok(s:&str)->bool{s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f'))}
fn store_error(e:StoreError)->Failure{match e{StoreError::Busy=>Failure::Busy,StoreError::UnsafePath=>Failure::UnsafeFile,StoreError::Io(_)|StoreError::Sql(_)|StoreError::MissingDatabase=>Failure::Io,_=>Failure::Invalid}}
fn cas_error(e:Error)->Failure{match e{Error::Busy=>Failure::Busy,Error::Cancelled=>Failure::Cancelled,Error::Limit=>Failure::Limit,Error::Stale=>Failure::Changed,Error::UnsafePath=>Failure::UnsafeFile,Error::Io(_)|Error::Database=>Failure::Io,_=>Failure::Invalid}}
fn check_page(page:&DownloadStatusPage,q:&Query)->Result<(),Failure>{
    if page.jobs.len()>LIMIT as usize||page.jobs.iter().any(|r|!hash_ok(&r.job.transfer_id)||!hash_ok(&r.job.scope_sha256)
        ||r.expected_bytes==0||r.partial_bytes>r.expected_bytes||(!r.partial_present&&r.partial_bytes!=0)
        ||(r.transfer_phase==TransferPhase::Published)!=r.manifest_id.is_some()
        ||r.manifest_id.as_deref().is_some_and(|id|!hash_ok(id)))
        ||page.jobs.windows(2).any(|p|p[0].job.transfer_id>=p[1].job.transfer_id||p[0].job.scope_sha256!=p[1].job.scope_sha256)
        ||page.jobs.first().is_some_and(|r|q.after.as_ref().is_some_and(|a|&r.job.transfer_id<=a)){return Err(Failure::Invalid);}
    if let Some(next)=&page.next{if page.jobs.len()!=LIMIT as usize||page.jobs.last().map(|r|&r.job.transfer_id)!=Some(next){return Err(Failure::Invalid);}}
    Ok(())
}
pub(crate) struct Snapshot{target:Target,page:DownloadStatusPage}
pub(crate) fn run(config:Config,query:Query,cancel:&AtomicBool)->Result<Snapshot,Failure>{
    catalog_capture::check(cancel)?;
    if query.after.as_deref().is_some_and(|a|!hash_ok(a)){return Err(Failure::Invalid);}
    let data=ai_ipc::linux::checked_directory(&config.data).map_err(|_|Failure::UnsafeFile)?;
    let cas=ai_ipc::linux::checked_directory(&config.cas).map_err(|_|Failure::UnsafeFile)?;
    if data.starts_with(&cas)||cas.starts_with(&data){return Err(Failure::UnsafeFile);}
    let rt=tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_|Failure::Io)?;
    let page=rt.block_on(async{
        let lease=match &config.target{
            Target::Project(p)=>OfflineProjectReview::open(&data,p).await,
            Target::Chat(c)=>OfflineProjectReview::open_conversation(&data,c).await,
        }.map_err(store_error)?;
        let observed=async{
            catalog_capture::check(cancel)?;
            let s=lease.scope();
            let scope=Scope{owner:s.owner.as_str().into(),workspace:s.workspace.as_str().into(),
                project:s.project.as_ref().map(|p|p.as_str().into()),conversation:s.conversation.as_ref().map(|c|c.as_str().into())};
            let mut review=DownloadReview::open(&cas).await.map_err(cas_error)?;
            let result=review.page(&scope,query.after.as_deref(),LIMIT,||cancel.load(Ordering::Acquire)).await.map_err(cas_error);
            review.close().await.map_err(cas_error)?;
            result
        }.await;
        lease.finish().await.map_err(store_error)?;
        observed
    })?;
    catalog_capture::check(cancel)?;check_page(&page,&query)?;
    Ok(Snapshot{target:config.target,page})
}
fn tr(l:Locale,en:&'static str,es:&'static str)->&'static str{match l{Locale::En=>en,Locale::Es=>es}}
fn state(l:Locale,s:JobState)->&'static str{match s{
    JobState::Queued=>tr(l,"Queued","En cola"),JobState::Running=>tr(l,"Running claim recorded","Claim en ejecución registrado"),
    JobState::Retry=>tr(l,"Retry pending","Reintento pendiente"),JobState::Paused=>tr(l,"Paused","Pausada"),
    JobState::Ready=>tr(l,"Ready for publication","Lista para publicar"),JobState::Blocked=>tr(l,"Blocked","Bloqueada"),
    JobState::Published=>tr(l,"Published","Publicada"),JobState::Cancelled=>tr(l,"Cancelled","Cancelada"),
}}
impl Snapshot{
    pub(crate) fn next(&self)->Option<Query>{self.page.next.clone().map(|after|Query{after:Some(after)})}
    pub(crate) fn lines(&self,l:Locale)->Vec<String>{
        let mut rows=vec![match &self.target{Target::Project(p)=>format!("{}: {}",tr(l,"Exact project","Proyecto exacto"),p.as_str()),
            Target::Chat(c)=>format!("{}: {}",tr(l,"Exact conversation","Conversación exacta"),c.as_str())}];
        for r in &self.page.jobs{
            let j=&r.job;
            rows.push(format!("{} · {} · {}: {} · {}: {}",j.transfer_id,state(l,j.state),tr(l,"Priority","Prioridad"),j.priority,tr(l,"Revision","Revisión"),j.revision));
            let phase=match r.transfer_phase{TransferPhase::Active=>tr(l,"Active","Activa"),TransferPhase::Published=>tr(l,"Published","Publicada"),TransferPhase::Abandoned=>tr(l,"Abandoned","Abandonada")};
            rows.push(format!("{}: {phase} · {}: {} · {}: {}",tr(l,"Transfer ledger","Registro de transferencia"),tr(l,"Retries","Reintentos"),j.retries,tr(l,"Logical budget bytes","Presupuesto lógico en bytes"),j.budget_bytes));
            if r.partial_present{
                let b=u128::from(r.partial_bytes)*10000/u128::from(r.expected_bytes);
                rows.push(format!("{}: {} / {} B ({}.{:02}%)",tr(l,"Observed partial (unverified)","Parcial observado (sin verificar)"),r.partial_bytes,r.expected_bytes,b/100,b%100));
            }else{rows.push(format!("{} · {}: {} B",tr(l,"No partial file observed","Sin archivo parcial observado"),tr(l,"Expected bytes","Bytes esperados"),r.expected_bytes));}
            if let Some(n)=j.next_ms{rows.push(format!("{}: {n} ms",tr(l,"Recorded next attempt","Próximo intento registrado")));}
            if let Some(id)=&r.manifest_id{rows.push(format!("{}: {id}",tr(l,"Recorded manifest","Manifiesto registrado")));}
            if (r.transfer_phase==TransferPhase::Published&&j.state!=JobState::Published)||(r.transfer_phase==TransferPhase::Abandoned&&j.state!=JobState::Cancelled){
                rows.push(tr(l,"Terminal transfer and job state differ; reconciliation required.","El estado terminal de transferencia y el trabajo difieren; requiere reconciliación.").into());
            }
        }
        if self.page.jobs.is_empty(){rows.push(tr(l,"No saved downloads on this page","No hay descargas guardadas en esta página").into());}
        rows.push(tr(l,"Saved queue only; no live speed, ETA, physical reservation, verified prefix, network or download control.",
            "Solo cola guardada; sin velocidad en vivo, ETA, reserva física, prefijo verificado, red ni control de descarga.").into());
        rows
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn scope_is_explicit_and_cancellation_does_not_open()->io::Result<()>{
        let dir=tempfile::tempdir()?;
        let (_,Some(config))=split_startup_args(vec!["fixtures".into(),"--download-review".into(),dir.path().join("data").into_os_string(),dir.path().join("cas").into_os_string(),"chat".into(),"c".into()])?else{panic!("missing config")};
        assert!(matches!(&config.target,Target::Chat(_)));
        assert!(matches!(run(config,Query::first(),&AtomicBool::new(true)),Err(Failure::Cancelled)));
        assert!(std::fs::read_dir(dir.path())?.next().is_none());Ok(())
    }
}
