//! Explicit offline project scheduler observation. The F01 review lease
//! spans the existing F16 read and scope recheck. Never starts a worker.
use crate::{Locale,catalog_capture::{self,Failure}};
use ai_agent_core::{scheduler::durable::sqlite::{JobPage,HistoryPage,OccurrenceSummary,GenerationEvent},scheduler_host::{ProjectSchedulePage,ProjectScheduleQuery,project_schedule_page}};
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
#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) enum Query{
    Jobs(Option<String>),
    Occurrences{job:String,after:Option<u64>},
    History(u64),
}
impl Query{
    fn wire(&self)->ProjectScheduleQuery<'_>{match self{
        Self::Jobs(after)=>ProjectScheduleQuery::Jobs{after:after.as_deref(),limit:LIMIT},
        Self::Occurrences{job,after}=>ProjectScheduleQuery::Occurrences{job,after:*after,limit:LIMIT},
        Self::History(after)=>ProjectScheduleQuery::History{after:*after,limit:LIMIT},
    }}
    fn valid(&self)->bool{match self{
        Self::Jobs(after)=>after.as_deref().is_none_or(catalog_capture::valid_id),
        Self::Occurrences{job,after}=>catalog_capture::valid_id(job)&&after.is_none_or(|a|a<=i64::MAX as u64),
        Self::History(after)=>*after<=i64::MAX as u64,
    }}
}
fn checked_numeric<T>(page:&HistoryPage<T>,after:Option<u64>,key:impl Fn(&T)->u64)->Result<(),Failure>{
    if page.records.len()>LIMIT as usize{return Err(Failure::Limit);}
    if page.records.iter().any(|r|key(r)>i64::MAX as u64)
        ||page.records.first().is_some_and(|r|after.is_some_and(|a|key(r)<=a))
        ||page.records.windows(2).any(|p|key(&p[0])>=key(&p[1])){return Err(Failure::Invalid);}
    if let Some(next)=page.next{
        if page.records.len()!=LIMIT as usize||page.records.last().map(key)!=Some(next){return Err(Failure::Invalid);}
    }
    Ok(())
}
fn check_result(query:&Query,page:&ProjectSchedulePage)->Result<(),Failure>{match (query,page){
    (Query::Jobs(after),ProjectSchedulePage::Jobs(p))=>checked_page(p,after.as_deref()),
    (Query::Occurrences{after,..},ProjectSchedulePage::Occurrences(p))=>{
        checked_numeric(p,*after,|r|r.due_ms)?;
        if p.records.iter().any(|r|r.latest_start_ms<r.due_ms||r.latest_start_ms>i64::MAX as u64||r.attempt>16||r.state.is_empty()||r.state.len()>64){return Err(Failure::Invalid);}
        Ok(())
    }
    (Query::History(after),ProjectSchedulePage::History(p))=>{
        checked_numeric(p,Some(*after),|r|r.generation)?;
        if p.records.iter().any(|r|r.source.is_empty()||r.source.len()>128||r.operation.is_empty()||r.operation.len()>128){return Err(Failure::Invalid);}
        Ok(())
    }
    _=>Err(Failure::Invalid),
}}
pub(crate) struct Snapshot{project:ProjectId,query:Query,page:ProjectSchedulePage}
pub(crate) fn run(config:Config,query:Query,cancel:&AtomicBool)->Result<Snapshot,Failure>{
    catalog_capture::check(cancel)?;
    if !query.valid(){return Err(Failure::Invalid);}
    let data=ai_ipc::linux::checked_directory(&config.data).map_err(|_|Failure::UnsafeFile)?;
    let scheduler=ai_ipc::linux::checked_directory(&config.scheduler).map_err(|_|Failure::UnsafeFile)?;
    if data.starts_with(&scheduler)||scheduler.starts_with(&data){return Err(Failure::UnsafeFile);}
    let rt=tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_|Failure::Io)?;
    let page=rt.block_on(async{
        let review=OfflineProjectReview::open(&data,&config.project).await.map_err(error)?;
        let observed=if catalog_capture::check(cancel).is_ok(){
            project_schedule_page(&scheduler,review.scope(),query.wire()).await.map_err(|_|Failure::Invalid)
        }else{Err(Failure::Cancelled)};
        // Drain the query, recheck scope, and release F01 before publishing.
        review.finish().await.map_err(error)?;
        let page=observed?;
        check_result(&query,&page)?;
        Ok::<_,Failure>(page)
    })?;
    catalog_capture::check(cancel)?;
    Ok(Snapshot{project:config.project,query,page})
}
fn tr(l:Locale,en:&'static str,es:&'static str)->&'static str{match l{Locale::En=>en,Locale::Es=>es}}
fn safe_label(value:&str)->String{
    let mut out=String::new();
    for c in value.chars(){let escaped=c.escape_default().to_string();if out.len()+escaped.len()>128{out.push('…');break;}out.push_str(&escaped);}
    out
}
impl Snapshot{
    pub(crate) fn next(&self)->Option<Query>{match (&self.query,&self.page){
        (Query::Jobs(_),ProjectSchedulePage::Jobs(p))=>p.next.clone().map(|c|Query::Jobs(Some(c))),
        (Query::Occurrences{job,..},ProjectSchedulePage::Occurrences(p))=>p.next.map(|c|Query::Occurrences{job:job.clone(),after:Some(c)}),
        (Query::History(_),ProjectSchedulePage::History(p))=>p.next.map(Query::History),
        _=>None,
    }}
    pub(crate) fn job_count(&self)->usize{match &self.page{ProjectSchedulePage::Jobs(p)=>p.records.len(),_=>0}}
    pub(crate) fn job_at(&self,index:usize)->Option<&str>{match &self.page{ProjectSchedulePage::Jobs(p)=>p.records.get(index).map(|r|r.job_id.as_str()),_=>None}}
    pub(crate) fn lines(&self,l:Locale,selected:Option<usize>)->Vec<String>{
        let mut rows=vec![format!("{}: {}",tr(l,"Project","Proyecto"),self.project.as_str())];
        match (&self.query,&self.page){
            (Query::Jobs(after),ProjectSchedulePage::Jobs(p))=>{
                rows.push(format!("{}: {}",tr(l,"After job","Después de trabajo"),after.as_deref().unwrap_or("—")));
                for (i,job) in p.records.iter().enumerate(){
                    rows.push(format!("{}{} · {} · {}: {} · {}: {} · {}: {}",if selected==Some(i){"▸ "}else{""},job.job_id,
                        if job.paused{tr(l,"Paused","Pausado")}else{tr(l,"Not paused","No pausado")},
                        tr(l,"Occurrences","Ocurrencias"),job.occurrences,tr(l,"Active occurrences","Ocurrencias activas"),job.active,
                        tr(l,"First generation","Primera generación"),job.first_generation));
                }
                if p.records.is_empty(){rows.push(tr(l,"No jobs on this page","No hay trabajos en esta página").into());}
            }
            (Query::Occurrences{job,after},ProjectSchedulePage::Occurrences(p))=>{
                rows.push(format!("{}: {job} · {}: {}",tr(l,"Occurrences of job","Ocurrencias del trabajo"),tr(l,"After due (Unix ms)","Después del vencimiento (Unix ms)"),after.map_or("—".into(),|v|v.to_string())));
                for OccurrenceSummary{due_ms,latest_start_ms,state,attempt} in &p.records{
                    rows.push(format!("{}: {due_ms} · {}: {latest_start_ms} · {} · {}: {attempt}",tr(l,"Due (Unix ms)","Vencimiento (Unix ms)"),tr(l,"Latest start","Último inicio"),safe_label(state),tr(l,"Attempt","Intento")));
                }
                if p.records.is_empty(){rows.push(tr(l,"No occurrences on this page","No hay ocurrencias en esta página").into());}
            }
            (Query::History(after),ProjectSchedulePage::History(p))=>{
                rows.push(format!("{}: {after}",tr(l,"Project history after generation","Historial del proyecto después de generación")));
                for GenerationEvent{generation,source,operation,rejection,observed_ms,clock_blocked} in &p.records{
                    rows.push(format!("#{generation} · {observed_ms} ms · {} / {} · {} · {}",safe_label(source),safe_label(operation),
                        if rejection.is_some(){tr(l,"Rejected","Rechazado")}else{tr(l,"No rejection recorded","Sin rechazo registrado")},
                        if *clock_blocked{tr(l,"Clock blocked","Reloj bloqueado")}else{tr(l,"Clock not blocked","Reloj no bloqueado")}));
                }
                if p.records.is_empty(){rows.push(tr(l,"No history on this page","No hay historial en esta página").into());}
            }
            _=>return vec![tr(l,"Invalid schedule projection","Proyección de automatizaciones inválida").into()],
        }
        if self.next().is_some(){rows.push(tr(l,"Next page available; reads are independent snapshots.","Página siguiente disponible; las lecturas son capturas independientes.").into());}
        rows.push(tr(l,"Existing F01/F16 leases; offline metadata only. No enqueue, dispatch, prompt, result or permission.",
            "Leases existentes F01/F16; solo metadatos offline. Sin encolar, ejecutar, prompt, resultado ni permiso.").into());
        rows
    }
}
#[cfg(test)]
pub(crate) fn test_jobs()->io::Result<Snapshot>{
    use ai_agent_core::scheduler::durable::sqlite::JobSummary;
    let project=ProjectId::parse("p").map_err(|_|io::Error::other("invalid project"))?;
    let records=["job-a","job-b"].into_iter().map(|id|JobSummary{
        job_id:id.into(),revision:[0;32],paused:false,first_generation:1,occurrences:1,active:0,
    }).collect();
    Ok(Snapshot{project,query:Query::Jobs(None),page:ProjectSchedulePage::Jobs(JobPage{records,next:None})})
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
    #[test]fn typed_queries_and_numeric_cursors()->Result<(),Failure>{
        let page=HistoryPage{records:(1..=16).map(|g|GenerationEvent{generation:g,source:"host".into(),operation:"tick".into(),rejection:Some("private".into()),observed_ms:10,clock_blocked:false}).collect(),next:Some(16)};
        let query=Query::History(0);
        let page=ProjectSchedulePage::History(page);
        check_result(&query,&page)?;
        assert!(check_result(&Query::History(1),&page).is_err());
        assert!(check_result(&Query::Jobs(None),&page).is_err());
        let snapshot=Snapshot{project:ProjectId::parse("p").map_err(|_|Failure::Invalid)?,query,page};
        assert_eq!(snapshot.next(),Some(Query::History(16)));
        assert!(!snapshot.lines(Locale::En,None).join(" ").contains("private"));
        assert!(!(Query::Occurrences{job:"../bad".into(),after:None}).valid());
        assert!(!safe_label("a\n\u{202e}").contains('\n'));
        Ok(())
    }
    #[test]fn passive_arguments_and_cancelled_read()->io::Result<()>{
        let dir=tempfile::tempdir()?;
        let args=vec!["fixtures".into(),"--project-scheduler".into(),dir.path().join("data").into_os_string(),dir.path().join("scheduler").into_os_string(),"p".into()];
        let (rest,Some(config))=split_startup_args(args.clone())?else{panic!("missing config");};
        assert_eq!(rest,vec![OsString::from("fixtures")]);
        assert!(matches!(run(config,Query::Jobs(None),&AtomicBool::new(true)),Err(Failure::Cancelled)));
        assert!(std::fs::read_dir(dir.path())?.next().is_none());
        let mut bad=args;bad[3]=dir.path().join("data/child").into_os_string();
        assert!(split_startup_args(bad).is_err());Ok(())
    }
}
