//! Explicit operational review, never a service connection, admission or authority.
//! Reuses the existing CLI outputs and portable std local CPU parallelism hint.
use crate::{Locale, Panel, catalog_capture::{self, Failure}};
use std::{ffi::OsString, io, path::PathBuf, sync::atomic::AtomicBool};

const MAX_MODELS: usize = 128;
const MAX_MODEL_BYTES: usize = 16384;
const MAX_JOBS: usize = 16;
const PAGE: usize = 4;
#[derive(Clone)]
pub(crate) struct Capture { models: PathBuf, usage: PathBuf, policy: PathBuf, summary: PathBuf, jobs: PathBuf }
#[derive(Clone)]
pub(crate) enum Request { Models(PathBuf, PathBuf), Policy(PathBuf), Jobs(PathBuf, PathBuf), Resources }
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum JobState { Queued, Running, Passed, Failed, Cancelled, Unknown }
impl JobState {
    fn parse(s: &str) -> Result<Self, Failure> {
        match s { "queued" => Ok(Self::Queued), "running" => Ok(Self::Running), "passed" => Ok(Self::Passed),
            "failed" => Ok(Self::Failed), "cancelled" => Ok(Self::Cancelled), "unknown" => Ok(Self::Unknown), _ => Err(Failure::Invalid) }
    }
    fn name(self, locale: Locale) -> &'static str {
        match self { Self::Queued => tr(locale,"Queued","En cola"), Self::Running => tr(locale,"Running","En curso"),
            Self::Passed => tr(locale,"Passed","Superado"), Self::Failed => tr(locale,"Failed","Fallido"),
            Self::Cancelled => tr(locale,"Cancelled","Cancelado"), Self::Unknown => tr(locale,"Unknown","Desconocido") }
    }
}
const STATES: [JobState; 6] = [JobState::Queued, JobState::Running, JobState::Passed, JobState::Failed, JobState::Cancelled, JobState::Unknown];
struct Job { id: String, state: JobState, created: u64, updated: u64, started: Option<u64> }
struct Jobs { records: Vec<Job>, next: Option<String> }
enum Data {
    Models { manifests: Vec<String>, committed: u64 },
    Policy { autostart_requested: bool },
    Jobs { counts: [u64; 6], page: Jobs },
    Resources { parallelism: Option<usize> },
}
pub(crate) struct Snapshot { data: Data }

pub(crate) fn split_startup_args(mut args: Vec<OsString>) -> io::Result<(Vec<OsString>, Option<Capture>)> {
    let positions: Vec<_> = args.iter().enumerate().filter_map(|(i,a)| (a=="--operations-capture").then_some(i)).collect();
    if positions.is_empty() { return Ok((args,None)); }
    let i=positions[0];
    let invalid=|| io::Error::new(io::ErrorKind::InvalidInput,
        "--operations-capture requires model-list, model-usage, policy, job-summary and job-list files before diagnostics");
    if positions.len()!=1 || i==0 || i.checked_add(6)!=Some(args.len()) { return Err(invalid()); }
    let tail=args.split_off(i);
    let [_,models,usage,policy,summary,jobs]=tail.as_slice() else { return Err(invalid()); };
    let files=[models,usage,policy,summary,jobs];
    for (i,p) in files.iter().enumerate() {
        if p.is_empty() || p.to_string_lossy().starts_with("--") || files[..i].contains(p) { return Err(invalid()); }
    }
    Ok((args,Some(Capture { models:PathBuf::from(models), usage:PathBuf::from(usage), policy:PathBuf::from(policy),
        summary:PathBuf::from(summary), jobs:PathBuf::from(jobs) })))
}
pub(crate) fn supports(panel: Panel) -> bool { matches!(panel, Panel::Models|Panel::Providers|Panel::Jobs|Panel::Cluster) }
impl Capture {
    pub(crate) fn request(&self,panel:Panel)->Option<Request>{
        match panel {
            Panel::Models=>Some(Request::Models(self.models.clone(),self.usage.clone())),
            Panel::Providers=>Some(Request::Policy(self.policy.clone())),
            Panel::Jobs=>Some(Request::Jobs(self.summary.clone(),self.jobs.clone())),
            Panel::Cluster=>Some(Request::Resources),
            _=>None,
        }
    }
}

fn digest(s:&str)->bool { s.len()==64 && s.bytes().all(|b| b.is_ascii_digit() || matches!(b,b'a'..=b'f')) }
fn model_list(raw:&[u8])->Result<Vec<String>,Failure>{
    if raw.len()>MAX_MODEL_BYTES{return Err(Failure::Limit);}
    let ids:Vec<String>=serde_json::from_slice(raw).map_err(|_|Failure::Invalid)?;
    if ids.len()>MAX_MODELS{return Err(Failure::Limit);}
    if ids.iter().any(|id|!digest(id)) || ids.windows(2).any(|p|p[0]>=p[1]){return Err(Failure::Invalid);}
    Ok(ids)
}
fn number(s:&str)->Result<u64,Failure>{
    if s.is_empty() || s.len()>20 || !s.bytes().all(|b|b.is_ascii_digit()){return Err(Failure::Invalid);}
    s.parse().map_err(|_|Failure::Invalid)
}
fn db_number(s:&str)->Result<u64,Failure>{number(s).and_then(|n|if n<=i64::MAX as u64{Ok(n)}else{Err(Failure::Invalid)})}
fn usage(raw:&[u8])->Result<u64,Failure>{
    // Exact one-key JSON, without Value's silent duplicate-key behavior.
    if raw.len()>256{return Err(Failure::Limit);}
    let s=std::str::from_utf8(raw).map_err(|_|Failure::Invalid)?.trim();
    let s=s.strip_prefix('{').and_then(|s|s.strip_suffix('}')).ok_or(Failure::Invalid)?.trim();
    let s=s.strip_prefix("\"committed_blob_bytes\"").ok_or(Failure::Invalid)?.trim_start();
    let s=s.strip_prefix(':').ok_or(Failure::Invalid)?.trim();
    if s.len()>1 && s.starts_with('0'){return Err(Failure::Invalid);}
    number(s)
}
fn policy(raw:&[u8])->Result<bool,Failure>{
    if raw.len()>2048{return Err(Failure::Limit);}
    if !raw.ends_with(b"\n"){return Err(Failure::Invalid);}
    let text=std::str::from_utf8(raw).map_err(|_|Failure::Invalid)?;
    let mut lines=text.lines();
    // Existing daemon policy command; reject altered or additional policy fields.
    for expected in [
        "name=Rust AI distribution=private license=Apache-2.0",
        "codex=subscription claude=subscription local_git_default=true",
        "api_budget_eur=0 billable_api=false paid_fallback=false auto_push=false",
        "connectors=ask external_write_confirmation=true history=until_manual_deletion",
        "backups_required=true target=local encryption_required=true exclude_secrets=true implementation=unavailable",
    ] { if lines.next()!=Some(expected){return Err(Failure::Invalid);} }
    let line=lines.next().ok_or(Failure::Invalid)?;
    let requested=line.strip_prefix("autostart_configurable=true autostart_requested=")
        .and_then(|s|s.strip_suffix(" autostart_activation=unavailable continue_tasks_required=true")).ok_or(Failure::Invalid)?;
    if lines.next().is_some(){return Err(Failure::Invalid);}
    match requested{"true"=>Ok(true),"false"=>Ok(false),_=>Err(Failure::Invalid)}
}
fn field<'a>(s:&'a str,prefix:&str)->Result<&'a str,Failure>{s.strip_prefix(prefix).filter(|s|!s.is_empty()).ok_or(Failure::Invalid)}
fn summary(raw:&[u8])->Result<[u64;6],Failure>{
    if raw.len()>256{return Err(Failure::Limit);}
    let s=std::str::from_utf8(raw).map_err(|_|Failure::Invalid)?;
    let s=s.strip_suffix("\r\n").or_else(||s.strip_suffix('\n')).ok_or(Failure::Invalid)?;
    let mut fields=s.split(' ');let mut counts=[0;6];
    for (i,key) in ["queued=","running=","passed=","failed=","cancelled=","unknown="].into_iter().enumerate(){
        counts[i]=db_number(field(fields.next().ok_or(Failure::Invalid)?,key)?)?;
    }
    if fields.next().is_some(){return Err(Failure::Invalid);}
    counts.iter().try_fold(0u64,|sum,n|sum.checked_add(*n).ok_or(Failure::Limit))?;
    Ok(counts)
}
fn jobs(raw:&[u8])->Result<Jobs,Failure>{
    if raw.len()>8192{return Err(Failure::Limit);}
    if !raw.ends_with(b"\n"){return Err(Failure::Invalid);}
    let text=std::str::from_utf8(raw).map_err(|_|Failure::Invalid)?;
    let mut lines=text.lines();let tail=lines.next_back().ok_or(Failure::Invalid)?;
    let mut records:Vec<Job>=Vec::new();
    for line in lines{
        if records.len()==MAX_JOBS{return Err(Failure::Limit);}
        let fields:Vec<_>=line.split(' ').collect();
        let [id,state,created,updated,started]=fields.as_slice() else{return Err(Failure::Invalid);};
        let id=field(id,"job=")?;
        if !catalog_capture::valid_id(id)||records.last().is_some_and(|r|r.id.as_str()>=id){return Err(Failure::Invalid);}
        let state=JobState::parse(field(state,"state=")?)?;
        let created=db_number(field(created,"created_ms=")?)?;
        let updated=db_number(field(updated,"updated_ms=")?)?;
        let started=match field(started,"started_ms=")?{"none"=>None,s=>Some(db_number(s)?)};
        if updated<created || started.is_some_and(|s|s<created||s>updated)
            || (started.is_none()!=matches!(state,JobState::Queued|JobState::Cancelled)){return Err(Failure::Invalid);}
        records.push(Job{id:id.into(),state,created,updated,started});
    }
    let next=if tail=="end_of_page=true"{None}else{
        let id=field(tail,"next_job=")?;
        if records.len()!=MAX_JOBS||records.last().is_none_or(|r|r.id!=id){return Err(Failure::Invalid);}
        Some(id.into())
    };
    Ok(Jobs{records,next})
}
impl Request {
    pub(crate) fn run(self,cancel:&AtomicBool)->Result<Snapshot,Failure>{
        catalog_capture::check(cancel)?;
        let data=match self{
            Self::Models(list,size)=>Data::Models{
                manifests:model_list(&catalog_capture::read_bytes(&list,MAX_MODEL_BYTES,cancel)?)?,
                committed:usage(&catalog_capture::read_bytes(&size,256,cancel)?)?,
            },
            Self::Policy(path)=>Data::Policy{autostart_requested:policy(&catalog_capture::read_bytes(&path,2048,cancel)?)?},
            Self::Jobs(counts,page)=>Data::Jobs{
                counts:summary(&catalog_capture::read_bytes(&counts,256,cancel)?)?,
                page:jobs(&catalog_capture::read_bytes(&page,8192,cancel)?)?,
            },
            Self::Resources=>Data::Resources{parallelism:std::thread::available_parallelism().ok().map(std::num::NonZeroUsize::get)},
        };
        catalog_capture::check(cancel)?;
        Ok(Snapshot{data})
    }
}
fn tr(locale:Locale,en:&'static str,es:&'static str)->&'static str{match locale{Locale::En=>en,Locale::Es=>es}}
pub(crate) fn header(panel:Panel,locale:Locale)->&'static str{
    if panel==Panel::Cluster{tr(locale,"Local resource observation · process scope","Observación local de recursos · ámbito del proceso")}
    else{tr(locale,"Offline operational capture · unverified origin","Captura operativa offline · origen no verificado")}
}
impl Snapshot{
    fn len(&self)->usize{match &self.data{Data::Models{manifests,..}=>manifests.len(),Data::Jobs{page,..}=>page.records.len(),_=>0}}
    pub(crate) fn next(&self,start:usize)->Option<usize>{start.checked_add(PAGE).filter(|&n|n<self.len())}
    pub(crate) fn previous(&self,start:usize)->Option<usize>{(start>=PAGE&&start<self.len()&&start%PAGE==0).then(||start-PAGE)}
    pub(crate) fn lines(&self,locale:Locale,start:usize)->Vec<String>{
        let mut lines=Vec::new();
        match &self.data{
            Data::Models{manifests,committed}=>{
                lines.push(header(Panel::Models,locale).into());
                lines.push(format!("{}: {}; {}: {committed}",tr(locale,"Captured manifests","Manifiestos capturados"),manifests.len(),
                    tr(locale,"Captured committed blob bytes","Bytes de blobs comprometidos capturados")));
                let end=start.saturating_add(PAGE).min(manifests.len());
                if let Some(rows)=manifests.get(start..end){
                    for (i,id) in rows.iter().enumerate(){lines.push(format!("{} {}: {id}",tr(locale,"Manifest","Manifiesto"),start+i+1));}
                }
                lines.push(tr(locale,"Separate captures; no size per model, checksum verification, model load, activation or runtime compatibility.",
                    "Capturas independientes; sin tamaño por modelo, verificación de hash, carga, activación ni compatibilidad de runtime.").into());
            }
            Data::Policy{autostart_requested}=>{
                lines.push(header(Panel::Providers,locale).into());
                lines.push(tr(locale,"Declared Codex and Claude mode: subscription; additional API budget: EUR 0.",
                    "Modo declarado de Codex y Claude: suscripción; presupuesto API adicional: 0 EUR.").into());
                lines.push(tr(locale,"Billable API, automatic paid fallback and automatic push: disabled in captured policy.",
                    "API facturable, fallback de pago y push automático: desactivados en la política capturada.").into());
                lines.push(tr(locale,"Connectors: ask; external writes require confirmation; history: until manual deletion.",
                    "Conectores: preguntar; escritura externa requiere confirmación; historial: hasta borrado manual.").into());
                lines.push(format!("{}: {}; {}",tr(locale,"Autostart requested","Autoarranque solicitado"),
                    if *autostart_requested{tr(locale,"yes","sí")}else{tr(locale,"no","no")},
                    tr(locale,"activation unavailable in capture","activación no disponible en captura")));
                lines.push(tr(locale,"Not account status, sign-in, model negotiation, quota, permissions or actual provider availability.",
                    "No es estado de cuenta, inicio de sesión, negociación de modelos, cuota, permisos ni disponibilidad real.").into());
            }
            Data::Jobs{counts,page}=>{
                lines.push(header(Panel::Jobs,locale).into());
                lines.push(STATES.into_iter().zip(counts).map(|(state,count)|format!("{}: {count}",state.name(locale))).collect::<Vec<_>>().join(" · "));
                lines.push(format!("{}: {}",tr(locale,"Captured maintenance records","Registros de mantenimiento capturados"),page.records.len()));
                let end=start.saturating_add(PAGE).min(page.records.len());
                if let Some(rows)=page.records.get(start..end){
                    for row in rows{
                        let started=row.started.map_or_else(||tr(locale,"none","ninguno").into(),|n|n.to_string());
                        lines.push(format!("{} · {} · {} {} · {} {} · {} {started}",row.id,row.state.name(locale),
                            tr(locale,"created ms","creado ms"),row.created,tr(locale,"updated ms","actualizado ms"),row.updated,tr(locale,"started ms","inicio ms")));
                    }
                }
                lines.push(match &page.next{
                    Some(id)=>format!("{}: {id}",tr(locale,"Captured next cursor (display only)","Cursor siguiente capturado (solo visualización)")),
                    None=>tr(locale,"End of captured page; not a current global inventory.","Fin de página capturada; no es inventario global actual.").into(),
                });
                lines.push(tr(locale,"Independent summary and list; maintenance only, no execution, pause, cancellation or scheduling.",
                    "Resumen y lista independientes; solo mantenimiento, sin ejecutar, pausar, cancelar ni programar.").into());
            }
            Data::Resources{parallelism}=>{
                lines.push(header(Panel::Cluster,locale).into());
                lines.push(format!("{}: {}",tr(locale,"Available thread parallelism hint","Estimación de paralelismo de hilos disponible"),
                    parallelism.map_or_else(||tr(locale,"unknown","desconocido").into(),|n|n.to_string())));
                lines.push(tr(locale,"Not physical core count, CPU utilization, RAM, GPU/NPU detection, remote health or placement admission.",
                    "No es número de núcleos físicos, uso CPU, RAM, detección GPU/NPU, salud remota ni admisión de ejecución.").into());
            }
        }
        lines
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    const POLICY:&str="name=Rust AI distribution=private license=Apache-2.0\ncodex=subscription claude=subscription local_git_default=true\napi_budget_eur=0 billable_api=false paid_fallback=false auto_push=false\nconnectors=ask external_write_confirmation=true history=until_manual_deletion\nbackups_required=true target=local encryption_required=true exclude_secrets=true implementation=unavailable\nautostart_configurable=true autostart_requested=true autostart_activation=unavailable continue_tasks_required=true\n";
    const SUMMARY:&str="queued=1 running=2 passed=3 failed=4 cancelled=5 unknown=6\n";
    #[test]
    fn model_list_requires_bounded_sorted_unique_digests(){
        let a="a".repeat(64);let b="b".repeat(64);
        assert_eq!(model_list(format!("[\"{a}\",\"{b}\"]").as_bytes()),Ok(vec![a.clone(),b.clone()]));
        assert_eq!(model_list(format!("[\"{b}\",\"{a}\"]").as_bytes()),Err(Failure::Invalid));
        assert_eq!(model_list(format!("[\"{a}\",\"{a}\"]").as_bytes()),Err(Failure::Invalid));
        assert_eq!(model_list(b"[\"../file\"]"),Err(Failure::Invalid));
        assert_eq!(model_list(b"[]"),Ok(Vec::new()));
    }
    #[test]
    fn usage_accepts_u64_and_rejects_duplicate_fields(){
        assert_eq!(usage(b"{ \"committed_blob_bytes\": 18446744073709551615 }\n"),Ok(u64::MAX));
        for raw in [b"{\"committed_blob_bytes\":0,\"committed_blob_bytes\":1}".as_slice(),b"{\"committed_blob_bytes\":01}",b"{\"committed_blob_bytes\":-1}",b"{\"committed_blob_bytes\":1.0}",b"{}"]{
            assert_eq!(usage(raw),Err(Failure::Invalid));
        }
    }
    #[test]
    fn policy_does_not_infer_login_or_relax_budget(){
        assert_eq!(policy(POLICY.as_bytes()),Ok(true));
        assert_eq!(policy(POLICY.replace("requested=true","requested=false").as_bytes()),Ok(false));
        assert_eq!(policy(POLICY.replace("api_budget_eur=0","api_budget_eur=10").as_bytes()),Err(Failure::Invalid));
        assert_eq!(policy(format!("{POLICY}account=active\n").as_bytes()),Err(Failure::Invalid));
    }
    #[test]
    fn summary_and_page_are_strict_and_separate(){
        assert_eq!(summary(SUMMARY.as_bytes()),Ok([1,2,3,4,5,6]));
        assert_eq!(summary(SUMMARY.replace("unknown=6","unknown=-6").as_bytes()),Err(Failure::Invalid));
        let raw=b"job=j state=running created_ms=0 updated_ms=4 started_ms=2\nend_of_page=true\n";
        let result=jobs(raw);
        assert!(matches!(result,Ok(page) if page.records.len()==1&&page.next.is_none()));
        assert!(matches!(jobs(b"end_of_page=true\n"),Ok(page) if page.records.is_empty()));
        for invalid in [
            "job=j state=running created_ms=0 updated_ms=4 started_ms=none\nend_of_page=true\n",
            "job=j state=queued created_ms=4 updated_ms=0 started_ms=none\nend_of_page=true\n",
            "job=j state=queued created_ms=0 updated_ms=0 started_ms=none\nnext_job=j\n",
            "job=j state=queued created_ms=0 updated_ms=0 started_ms=none\n",
        ]{assert!(matches!(jobs(invalid.as_bytes()),Err(Failure::Invalid)));}
    }
    #[test]
    fn full_page_cursor_must_match_last_record(){
        let raw=(0..16).map(|i|format!("job=j{i:02} state=queued created_ms=0 updated_ms=0 started_ms=none\n")).collect::<String>();
        assert!(matches!(jobs(format!("{raw}next_job=j15\n").as_bytes()),Ok(page) if page.next.as_deref()==Some("j15")));
        assert!(matches!(jobs(format!("{raw}next_job=j14\n").as_bytes()),Err(Failure::Invalid)));
    }
    #[test]
    fn model_pages_and_resource_unknown_are_explicit(){
        let snapshot=Snapshot{data:Data::Models{manifests:(0..5).map(|n|format!("{n:064x}")).collect(),committed:0}};
        assert_eq!(snapshot.next(0),Some(4));assert_eq!(snapshot.previous(4),Some(0));assert_eq!(snapshot.next(4),None);
        assert!(snapshot.lines(Locale::En,4).join(" ").contains("Manifest 5"));
        let unknown=Snapshot{data:Data::Resources{parallelism:None}};
        assert!(unknown.lines(Locale::Es,0).join(" ").contains("desconocido"));
    }
    #[test]
    fn config_is_passive_and_panel_scoped()->io::Result<()>{
        let args=|v:&[&str]|v.iter().map(OsString::from).collect();
        let (_,Some(c))=split_startup_args(args(&["fixtures","--operations-capture","m","u","p","s","j"]))? else{panic!("missing capture");};
        assert!(c.request(Panel::Chat).is_none());
        for panel in [Panel::Models,Panel::Providers,Panel::Jobs,Panel::Cluster]{assert!(c.request(panel).is_some());}
        assert!(split_startup_args(args(&["fixtures","--operations-capture","m","m","p","s","j"])).is_err());
        assert!(matches!(Request::Resources.run(&AtomicBool::new(true)),Err(Failure::Cancelled)));
        assert!(Request::Resources.run(&AtomicBool::new(false)).is_ok());
        Ok(())
    }
    #[test]
    fn file_pair_failure_never_retains_partial_inventory()->io::Result<()>{
        let dir=tempfile::tempdir()?;let list=dir.path().join("list");let size=dir.path().join("size");
        std::fs::write(&list,"[]")?;
        assert!(matches!(Request::Models(list.clone(),size.clone()).run(&AtomicBool::new(false)),Err(Failure::Io)));
        std::fs::write(&size,"{\"committed_blob_bytes\":0}")?;
        assert!(Request::Models(list,size).run(&AtomicBool::new(false)).is_ok());
        Ok(())
    }
}
