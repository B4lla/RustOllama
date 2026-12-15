//! Native UI client for an existing Codex runtime owner. All I/O is on
//! the frontend worker; account selection is explicit and never authorizes
//! dispatch, login or account rotation.
use crate::{Action, ControlSpec, Locale, Text};
use ai_ipc::{control::ControlError, linux, provider_runtime as wire};
use std::{ffi::OsString, io, path::PathBuf, time::{Duration, Instant}};

const MAX_TARGETS: usize = 16;
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Target {
    dir: PathBuf,
    session: String,
    run: String,
    account: String,
    epoch: u64,
}
impl Target {
    fn valid(&self) -> bool {
        self.dir.is_absolute()
            && ai_domain::SessionId::parse(&self.session).is_ok()
            && ai_domain::RunId::parse(&self.run).is_ok()
            && ai_domain::JobId::parse(&self.account).is_ok()
            && self.epoch > 0
    }
    fn matches(&self, r: &wire::Reply) -> bool {
        r.code == wire::Code::Ok as i32 && r.session == self.session
            && r.run == self.run && r.account == self.account && r.account_epoch == self.epoch
    }
}
pub(crate) fn split_args(mut args: Vec<OsString>) -> io::Result<(Vec<OsString>, Vec<Target>)> {
    let positions: Vec<_> = args.iter().enumerate()
        .filter_map(|(i,a)| (a=="--codex-runtimes" || a=="--codex-runtime").then_some(i)).collect();
    if positions.is_empty() { return Ok((args, Vec::new())); }
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput,
        "final --codex-runtime DIR SESSION RUN ACCOUNT EPOCH or --codex-runtimes DIR SESSION RUN ACCOUNT EPOCH [...]");
    let i = positions[0];
    if positions.len()!=1 || i==0 { return Err(invalid()); }
    let tail = args.split_off(i);
    let count = tail.len()-1;
    if count==0 || count%5!=0 || count/5>MAX_TARGETS || (tail[0]=="--codex-runtime" && count!=5) {
        return Err(invalid());
    }
    let mut targets: Vec<Target> = Vec::new();
    for row in tail[1..].chunks_exact(5) {
        let target = Target {
            dir: PathBuf::from(&row[0]),
            session: row[1].to_str().ok_or_else(invalid)?.into(),
            run: row[2].to_str().ok_or_else(invalid)?.into(),
            account: row[3].to_str().ok_or_else(invalid)?.into(),
            epoch: row[4].to_str().ok_or_else(invalid)?.parse().map_err(|_|invalid())?,
        };
        if !target.valid() || targets.iter().any(|t|t.dir==target.dir ||
            (t.session==target.session && t.run==target.run)) { return Err(invalid()); }
        targets.push(target);
    }
    Ok((args, targets))
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Command {
    PreviousTarget, NextTarget, PreviousResponse, NextResponse,
    RefreshQuota, Interrupt, Compact, Withdraw,
}
#[derive(Clone, Copy)]
enum Work {
    Read,
    Intent { revision: u64, action: wire::Action, withdraw: bool, deadline: Instant },
}
struct Live {
    status: wire::Reply,
    deadline: Instant,
    usage: Vec<wire::UsagePage>,
    response: Option<wire::ResponseItem>,
    response_index: u32,
}
pub struct Request { generation: u64, target: Target, index: u32, work: Work }
pub struct Completion { generation: u64, result: Result<Live, ControlError>, intent: bool }
#[derive(Clone, Copy)]
pub struct Wake { generation: u64, delay: Duration }
impl Wake { pub fn delay(self) -> Duration { self.delay } }

fn deadline(anchor: Instant, r: &wire::Reply) -> Result<Instant, ControlError> {
    let ttl = r.expires_ms.checked_sub(r.observed_ms).filter(|t| *t>0 && *t<=15_000)
        .ok_or(ControlError::Invalid)?;
    let end = anchor.checked_add(Duration::from_millis(ttl)).ok_or(ControlError::Invalid)?;
    if Instant::now()>=end { return Err(ControlError::Timeout); }
    Ok(end)
}
fn remaining(end: Instant) -> Result<Duration, ControlError> {
    end.checked_duration_since(Instant::now()).filter(|v| !v.is_zero()).ok_or(ControlError::Timeout)
}
fn allowed(r: &wire::Reply, action: wire::Action, withdraw: bool) -> bool {
    if withdraw { r.pending == action as i32 }
    else { r.pending==0 && r.allowed.contains(&(action as i32)) }
}
impl Request {
    pub fn generation(&self) -> u64 { self.generation }
    pub fn run_local(self) -> Completion {
        let generation = self.generation;
        let intent = matches!(self.work, Work::Intent{..});
        let result = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(rt) => rt.block_on(self.read()),
            Err(_) => Err(ControlError::Unavailable),
        };
        Completion { generation, result, intent }
    }
    async fn read(self) -> Result<Live, ControlError> {
        let anchor = Instant::now();
        let q = wire::Request {
            version: wire::VERSION, sequence: 1, operation: wire::Operation::Status as i32,
            session: self.target.session.clone(), run: self.target.run.clone(), ..Default::default()
        };
        let status = linux::provider_runtime_request(&self.target.dir, q).await?;
        if !self.target.matches(&status) { return Err(ControlError::Identity); }
        let end = deadline(anchor, &status)?;
        let snapshot = wire::Snapshot::from_status(&status)?;
        if let Work::Intent {revision, action, withdraw, deadline: original} = self.work {
            if status.revision!=revision || !allowed(&status,action,withdraw) {
                return Err(ControlError::Invalid);
            }
            let end = end.min(original);
            let request = wire::Request {
                version: wire::VERSION, sequence: 2,
                operation: if withdraw {wire::Operation::Withdraw} else {wire::Operation::Propose} as i32,
                session: status.session.clone(), run: status.run.clone(), revision,
                action: action as i32, ..Default::default()
            };
            let reply = tokio::time::timeout(remaining(end)?,
                linux::provider_runtime_request(&self.target.dir,request))
                .await.map_err(|_|ControlError::Timeout)??;
            if !self.target.matches(&reply) || reply.revision<=revision {
                return Err(ControlError::Identity);
            }
            let end = end.min(deadline(anchor,&reply)?);
            remaining(end)?;
            return Ok(Live{status:reply,deadline:end,usage:Vec::new(),response:None,response_index:0});
        }
        let mut seq = 1;
        let mut usage = Vec::new();
        if matches!(snapshot.phase,wire::Phase::Ready|wire::Phase::Running|wire::Phase::Terminal) {
            usage = tokio::time::timeout(remaining(end)?,
                linux::provider_runtime_usage(&self.target.dir,&snapshot,&mut seq))
                .await.map_err(|_|ControlError::Timeout)??;
        }
        let index = self.index.min(snapshot.message_count.saturating_sub(1));
        let response = if snapshot.message_count>0 {
            Some(tokio::time::timeout(remaining(end)?,
                linux::provider_runtime_response(&self.target.dir,snapshot,index,&mut seq))
                .await.map_err(|_|ControlError::Timeout)??)
        } else {None};
        remaining(end)?;
        Ok(Live{status,deadline:end,usage,response,response_index:index})
    }
}
#[derive(Default)]
pub struct View {
    targets: Vec<Target>, active: usize, generation: u64, index: u32,
    busy: bool, pending: Option<Work>, live: Option<Live>, failed: bool,
    uncertain_intent: bool, inflight_intent: bool, wake: Option<u64>,
}
impl View {
    pub fn configured(&self) -> bool { !self.targets.is_empty() }
    pub(crate) fn configure(&mut self, targets: Vec<Target>) -> Result<(), ControlError> {
        self.suspend();
        if targets.is_empty() || targets.len()>MAX_TARGETS || targets.iter().any(|t|!t.valid())
            || targets.iter().enumerate().any(|(i,t)|targets[..i].iter().any(|a|
                a.dir==t.dir || (a.session==t.session && a.run==t.run))) {
            return Err(ControlError::Invalid);
        }
        self.targets=targets; self.active=0; self.index=0; Ok(())
    }
    pub fn suspend(&mut self) {
        self.uncertain_intent|=self.inflight_intent;self.inflight_intent=false;
        self.generation=self.generation.saturating_add(1); self.live=None; self.pending=None;
        self.busy=false; self.failed=false; self.wake=None;
    }
    fn current(&self) -> Option<&Live> {
        self.live.as_ref().filter(|v| Instant::now()<v.deadline)
    }
    fn ready(&self) -> bool {
        self.configured() && !self.busy && self.pending.is_none() && self.generation<u64::MAX
    }
    fn adjacent(&self, next: bool) -> Option<usize> {
        if next {self.active.checked_add(1).filter(|i|*i<self.targets.len())}
        else {self.active.checked_sub(1)}
    }
    fn effect(&self, command: Command) -> Option<Work> {
        let live=self.current()?;
        let (action,withdraw)=match command {
            Command::RefreshQuota=>(wire::Action::RefreshQuota,false),
            Command::Interrupt=>(wire::Action::Interrupt,false),
            Command::Compact=>(wire::Action::Compact,false),
            Command::Withdraw=>(wire::Action::try_from(live.status.pending).ok()?,true),
            _=>return None,
        };
        if action==wire::Action::SendAttachments {return None;}
        if !allowed(&live.status,action,withdraw) {return None;}
        Some(Work::Intent{revision:live.status.revision,action,withdraw,deadline:live.deadline})
    }
    pub fn apply(&mut self,generation:u64,command:Command)->bool {
        if generation!=self.generation || !self.ready() {return false;}
        match command {
            Command::PreviousTarget|Command::NextTarget=>{
                let Some(i)=self.adjacent(command==Command::NextTarget)else{return false;};
                self.suspend(); self.active=i; self.index=0;
            }
            Command::PreviousResponse|Command::NextResponse=>{
                let Some(live)=self.current()else{return false;};
                let index=if command==Command::NextResponse {
                    live.response_index.checked_add(1).filter(|i|*i<live.status.message_count)
                }else{live.response_index.checked_sub(1)};
                let Some(i)=index else{return false;}; self.index=i; self.live=None;
            }
            _=>{
                let Some(work)=self.effect(command)else{return false;};
                self.pending=Some(work);
            }
        }
        self.wake=None; true
    }
    pub fn begin(&mut self)->Option<Request>{
        if self.busy{return None;}
        let target=self.targets.get(self.active)?.clone();
        self.generation=self.generation.checked_add(1)?;
        self.busy=true; self.failed=false; self.live=None; self.wake=None;
        let work=self.pending.take().unwrap_or(Work::Read);
        self.inflight_intent=matches!(work,Work::Intent{..});
        Some(Request{generation:self.generation,target,index:self.index,work})
    }
    pub fn complete(&mut self,c:Completion)->bool{
        if !self.busy||c.generation!=self.generation{return false;}
        self.busy=false;self.inflight_intent=false;
        match c.result {
            Ok(v) if Instant::now()<v.deadline && self.targets.get(self.active).is_some_and(|t|t.matches(&v.status))=>{
                self.index=v.response_index; self.live=Some(v); self.failed=false;
                // A later status is not proof of an earlier ambiguous effect.
                if c.intent{self.uncertain_intent=false;}
            }
            _=>{self.live=None;self.failed=true;self.uncertain_intent|=c.intent;}
        }
        true
    }
    pub fn start_failed(&mut self,generation:u64){
        if self.busy&&generation==self.generation{self.busy=false;self.failed=true;self.live=None;self.inflight_intent=false;}
    }
    pub fn arm(&mut self)->Option<Wake>{
        if !self.ready()||self.wake.is_some(){return None;}
        let delay=if self.failed{Duration::from_secs(10)}else{
            self.live.as_ref().map_or(Duration::from_secs(5),|v|
                v.deadline.saturating_duration_since(Instant::now()).min(Duration::from_secs(5)))
        };
        self.wake=Some(self.generation);Some(Wake{generation:self.generation,delay})
    }
    pub fn wake(&mut self,w:Wake)->bool{
        if self.wake!=Some(w.generation)||self.generation!=w.generation||!self.ready(){return false;}
        self.wake=None;self.live=None;true
    }
    pub fn controls(&self)->Vec<ControlSpec>{
        if !self.configured(){return Vec::new();}
        let mut controls=Vec::new();
        for (id,label,command) in [
            ("codex-prev",Text::CodexPreviousTarget,Command::PreviousTarget),
            ("codex-next",Text::CodexNextTarget,Command::NextTarget),
            ("codex-response-prev",Text::CodexPreviousResponse,Command::PreviousResponse),
            ("codex-response-next",Text::CodexNextResponse,Command::NextResponse),
            ("codex-quota",Text::CodexRefreshQuota,Command::RefreshQuota),
            ("codex-interrupt",Text::CodexInterrupt,Command::Interrupt),
            ("codex-compact",Text::CodexCompact,Command::Compact),
            ("codex-withdraw",Text::CodexWithdraw,Command::Withdraw),
        ]{
            let enabled=self.ready()&&match command{
                Command::PreviousTarget=>self.adjacent(false).is_some(),
                Command::NextTarget=>self.adjacent(true).is_some(),
                Command::PreviousResponse=>self.current().is_some_and(|v|v.response_index>0),
                Command::NextResponse=>self.current().is_some_and(|v|v.response_index+1<v.status.message_count),
                _=>self.effect(command).is_some(),
            };
            controls.push(ControlSpec{id,label,selected:false,
                action:enabled.then_some(Action::CodexRuntime{generation:self.generation,command})});
        }
        controls
    }
    pub fn lines(&self,l:Locale)->Vec<String>{
        let Some(t)=self.targets.get(self.active)else{return Vec::new();};
        let tr=|en:&str,es:&str|if l==Locale::Es{es.to_owned()}else{en.to_owned()};
        let mut rows=vec![format!("Codex · {} / {} · {} · {}",t.account,t.epoch,t.session,t.run),
            format!("{} {}/{}",tr("Configured target","Destino configurado"),self.active+1,self.targets.len())];
        if self.uncertain_intent{rows.push(tr("Prior intent uncertain; no automatic replay","Intención anterior incierta; sin reintento automático"));}
        if self.busy{rows.push(tr("Reading runtime…","Consultando runtime…"));}
        let Some(v)=self.current()else{
            rows.push(if self.failed{tr("Connection unavailable","Conexión no disponible")}else{tr("No current snapshot","Sin datos vigentes")});
            return rows;
        };
        rows.push(format!("{}: {:?} · r{}",tr("State","Estado"),wire::Phase::try_from(v.status.phase).unwrap_or(wire::Phase::Unknown),v.status.revision));
        if v.status.pending!=0{rows.push(tr("Intent pending independent confirmation","Intención pendiente de confirmación independiente"));}
        let count=|v:&wire::Count|match wire::CountState::try_from(v.state){
            Ok(wire::CountState::Reported)=>v.value.map_or_else(||tr("Unknown","Desconocido"),|n|n.to_string()),
            Ok(wire::CountState::NotApplicable)=>tr("Not applicable","No aplicable"),
            _=>tr("Unknown","Desconocido"),
        };
        if let Some(first)=v.usage.first(){
            rows.push(format!("{}: {}",tr("Model","Modelo"),first.model));
            if let Some(tokens)=&first.tokens{
                let labels=[("Thread input","Entrada hilo"),("Thread output","Salida hilo"),("Thread total","Total hilo"),
                    ("Last input","Última entrada"),("Last output","Última salida"),("Last total","Último total"),
                    ("Cached input","Entrada caché"),("Reasoning output","Salida razonamiento"),("Model context maximum","Máximo contexto modelo")];
                for ((en,es),value) in labels.into_iter().zip(&tokens.counts){rows.push(format!("{}: {}",tr(en,es),count(value)));}
            }else{rows.push(tr("Token usage unknown","Tokens desconocidos"));}
            rows.push(tr("Context occupancy unknown; maximum is not occupancy","Ocupación desconocida; máximo no equivale a ocupación"));
            for page in &v.usage{
                if let Some(w)=&page.window{
                    if let [used,duration,reset]=w.counts.as_slice(){
                        let used=if used.state==wire::CountState::Reported as i32{format!("{}%",count(used))}else{count(used)};
                        rows.push(format!("{}: {used} · {}: {} · {}: {}",w.bucket,tr("Window minutes","Ventana minutos"),count(duration),tr("Reset Unix ms","Reinicio Unix ms"),count(reset)));
                    }
                }
            }
        }else{rows.push(tr("Usage unavailable","Consumo no disponible"));}
        if let Some(r)=&v.response{
            rows.push(format!("{} {}/{} · {} · {}",tr("Reviewed response","Respuesta revisada"),v.response_index+1,v.status.message_count,r.id,
                if r.complete{tr("Complete","Completa")}else{tr("Preview","Vista previa")}));
            // Bounded presentation only; never splice items across snapshots.
            let shown:String=r.text.chars().take(8192).collect();
            let truncated=shown.len()<r.text.len();
            rows.push(shown.chars().map(|c|if c.is_control()&&!matches!(c,'\n'|'\t'){'�'}else{c}).collect());
            if truncated{rows.push(tr("Display truncated to 8192 characters","Vista limitada a 8192 caracteres"));}
        }
        if v.status.omitted_completed>0{rows.push(format!("{}: {}",tr("Omitted completed items","Elementos completados omitidos"),v.status.omitted_completed));}
        rows
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn exact_target_and_stale_generation(){
        let dir=tempfile::tempdir().unwrap_or_else(|e|panic!("{e}"));
        let args=vec!["fixtures".into(),"--codex-runtimes".into(),dir.path().as_os_str().to_owned(),"s".into(),"r".into(),"a".into(),"1".into()];
        let (_,targets)=split_args(args).unwrap_or_else(|e|panic!("{e}"));
        let mut v=View::default();assert!(v.configure(targets).is_ok());
        let Some(q)=v.begin()else{panic!("request")};
        let g=q.generation();v.suspend();
        assert!(!v.complete(Completion{generation:g,result:Err(ControlError::Unavailable),intent:false}));
        assert!(!v.apply(g,Command::Interrupt));
        let t=&v.targets[0];
        let mut reply=wire::Reply{code:wire::Code::Ok as i32,session:"s".into(),run:"r".into(),account:"a".into(),account_epoch:1,..Default::default()};
        assert!(t.matches(&reply));reply.account_epoch=2;assert!(!t.matches(&reply));
    }
}
