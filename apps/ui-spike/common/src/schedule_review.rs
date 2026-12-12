//! Explicit offline project scheduler observation. The F01 review lease
//! spans the existing F16 read and scope recheck. Never starts a worker.
use crate::{Locale,catalog_capture::{self,Failure}};
use ai_agent_core::{scheduler::durable::sqlite::JobPage,scheduler_host::{ProjectSchedulePage,ProjectScheduleQuery,project_schedule_page}};
use ai_domain::ProjectId;
use ai_persistence::{OfflineProjectReview,StoreError};
use std::{ffi::OsString,io,path::PathBuf,sync::atomic::AtomicBool};
const LIMIT:u32=16;

#[derive(Clone)]
pub(crate) struct Config{data:PathBuf,scheduler:PathBuf,project:ProjectId}
impl Config{pub(crate) fn path(&self)->&PathBuf{&self.data}}
pub(crate) fn split_startup_args(mut args:Vec<OsString>)->io::Result<(Vec<OsString>,Option<Config>)>{
    let positions:Vec<_>=args.iter().enumerate().filter_map(|(i,a)|(a=="--project-scheduler").then_some(i)).collect();
    if positions.is_empty(){return Ok((args,None));}
    let i=positions[0];
    let invalid=||io::Error::new(io::ErrorKind::InvalidInput,"--project-scheduler requires absolute disjoint data/scheduler directories and a project ID");
    if positions.len()!=1||i==0||i.checked_add(4)!=Some(args.len()){return Err(invalid());}
    let tail=args.split_off(i);
    let [_,data,scheduler,project]=tail.as_slice()else{return Err(invalid());};
    let data=PathBuf::from(data);let scheduler=PathBuf::from(scheduler);
    if !data.is_absolute()||!scheduler.is_absolute()||data.starts_with(&scheduler)||scheduler.starts_with(&data){return Err(invalid());}
    let project=ProjectId::parse(project.to_str().ok_or_else(invalid)?).map_err(|_|invalid())?;
    Ok((args,Some(Config{data,scheduler,project})))
}
fn error(e:StoreError)->Failure{match e{
    StoreError::Busy=>Failure::Busy,StoreError::UnsafePath=>Failure::UnsafeFile,
    StoreError::MissingDatabase|StoreError::Io(_)|StoreError::Sql(_)=>Failure::Io,_=>Failure::Invalid
}}
fn checked_page(page:&JobPage,after:Option<&str>)->Result<(),Failure>{
    if page.records.len()>LIMIT as usize{return Err(Failure::Limit);}
    if page.records.iter().any(|r|!catalog_capture::valid_id(&r.job_id)||r.active>r.occurrences)
        ||page.records.windows(2).any(|p|p[0].job_id>=p[1].job_id)
        ||page.records.first().is_some_and(|r|after.is_some_and(|a|r.job_id.as_str()<=a)){
        return Err(Failure::Invalid);
    }
    if let Some(next)=&page.next{
        if page.records.len()!=LIMIT as usize||page.records.last().map(|r|&r.job_id)!=Some(next){return Err(Failure::Invalid);}
    }
    Ok(())
}
pub(crate) struct Snapshot{project:ProjectId,after:Option<String>,page:JobPage}
pub(crate) fn run(config:Config,after:Option<String>,cancel:&AtomicBool)->Result<Snapshot,Failure>{
    catalog_capture::check(cancel)?;
    if after.as_deref().is_some_and(|a|!catalog_capture::valid_id(a)){return Err(Failure::Invalid);}
    let data=ai_ipc::linux::checked_directory(&config.data).map_err(|_|Failure::UnsafeFile)?;
    let scheduler=ai_ipc::linux::checked_directory(&config.scheduler).map_err(|_|Failure::UnsafeFile)?;
    if data.starts_with(&scheduler)||scheduler.starts_with(&data){return Err(Failure::UnsafeFile);}
    let rt=tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_|Failure::Io)?;
    let page=rt.block_on(async{
        let review=OfflineProjectReview::open(&data,&config.project).await.map_err(error)?;
        let observed=if catalog_capture::check(cancel).is_ok(){
            project_schedule_page(&scheduler,review.scope(),ProjectScheduleQuery::Jobs{after:after.as_deref(),limit:LIMIT}).await.map_err(|_|Failure::Invalid)
        }else{Err(Failure::Cancelled)};
        // Drain the query, recheck scope, and release F01 before publishing.
        review.finish().await.map_err(error)?;
        let ProjectSchedulePage::Jobs(page)=observed? else{return Err(Failure::Invalid);};
        checked_page(&page,after.as_deref())?;
        Ok::<_,Failure>(page)
    })?;
    catalog_capture::check(cancel)?;
    Ok(Snapshot{project:config.project,after,page})
}
fn tr(l:Locale,en:&'static str,es:&'static str)->&'static str{match l{Locale::En=>en,Locale::Es=>es}}
impl Snapshot{
    pub(crate) fn next(&self)->Option<&str>{self.page.next.as_deref()}
    pub(crate) fn lines(&self,l:Locale)->Vec<String>{
        let mut rows=vec![format!("{}: {} · {}: {}",tr(l,"Project","Proyecto"),self.project.as_str(),
            tr(l,"After job","Después de trabajo"),self.after.as_deref().unwrap_or("—"))];
        for job in &self.page.records{
            rows.push(format!("{} · {} · {}: {} · {}: {} · {}: {}",job.job_id,
                if job.paused{tr(l,"Paused","Pausado")}else{tr(l,"Not paused","No pausado")},
                tr(l,"Occurrences","Ocurrencias"),job.occurrences,tr(l,"Active occurrences","Ocurrencias activas"),job.active,
                tr(l,"First generation","Primera generación"),job.first_generation));
        }
        if self.page.records.is_empty(){rows.push(tr(l,"No jobs on this page","No hay trabajos en esta página").into());}
        if self.next().is_some(){rows.push(tr(l,"Next page available; reads are independent snapshots.","Página siguiente disponible; las lecturas son capturas independientes.").into());}
        rows.push(tr(l,"Existing F01/F16 leases; offline metadata only. No enqueue, dispatch, prompt, result or permission.",
            "Leases existentes F01/F16; solo metadatos offline. Sin encolar, ejecutar, prompt, resultado ni permiso.").into());
        rows
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    use ai_agent_core::scheduler::durable::sqlite::JobSummary;
    fn record(i:usize)->JobSummary{JobSummary{job_id:format!("job-{i:02}"),revision:[0;32],paused:false,first_generation:1,occurrences:2,active:1}}
    #[test]fn bounded_page_cursor_and_counts(){
        let mut p=JobPage{records:(0..16).map(record).collect(),next:Some("job-15".into())};
        assert!(checked_page(&p,None).is_ok());
        assert!(checked_page(&p,Some("job-00")).is_err());
        p.next=Some("job-14".into());assert!(checked_page(&p,None).is_err());
        p.next=None;p.records[0].active=3;assert!(checked_page(&p,None).is_err());
    }
    #[test]fn passive_arguments_and_cancelled_read()->io::Result<()>{
        let dir=tempfile::tempdir()?;
        let args=vec!["fixtures".into(),"--project-scheduler".into(),dir.path().join("data").into_os_string(),dir.path().join("scheduler").into_os_string(),"p".into()];
        let (rest,Some(config))=split_startup_args(args.clone())?else{panic!("missing config");};
        assert_eq!(rest,vec![OsString::from("fixtures")]);
        assert!(matches!(run(config,None,&AtomicBool::new(true)),Err(Failure::Cancelled)));
        assert!(std::fs::read_dir(dir.path())?.next().is_none());
        let mut bad=args;bad[3]=dir.path().join("data/child").into_os_string();
        assert!(split_startup_args(bad).is_err());Ok(())
    }
}
