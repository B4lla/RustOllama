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
    conversation: Option<String>,
}
impl Target {
    fn valid(&self) -> bool {
        self.dir.is_absolute()
            && ai_domain::SessionId::parse(&self.session).is_ok()
            && ai_domain::RunId::parse(&self.run).is_ok()
            && ai_domain::JobId::parse(&self.account).is_ok()
            && self.epoch > 0
            && self.conversation.as_ref().is_none_or(|v|ai_domain::ConversationId::parse(v).is_ok())
    }
    fn conflicts(&self,other:&Self)->bool{
        (self.session==other.session&&self.run==other.run)
            ||(self.dir==other.dir&&(self.conversation.is_none()||other.conversation.is_none()
                ||self.session==other.session||self.conversation==other.conversation))
    }
    fn same_scope(&self,r:&wire::Reply)->bool{
        r.code==wire::Code::Ok as i32&&r.session==self.session&&r.account==self.account
            &&r.account_epoch==self.epoch&&ai_domain::RunId::parse(&r.run).is_ok()
    }
    fn matches(&self, r: &wire::Reply) -> bool {
        self.same_scope(r)&&r.run==self.run
    }
    /// Only conversation-mapped targets follow the same account/session.
    /// No implicit account change, and no intent follows a new run.
    fn can_follow(&self,r:&wire::Reply)->bool{
        self.conversation.is_some()&&self.same_scope(r)
    }
}
pub(crate) fn split_args(mut args: Vec<OsString>) -> io::Result<(Vec<OsString>, Vec<Target>)> {
    let positions: Vec<_> = args.iter().enumerate()
        .filter_map(|(i,a)| (a=="--codex-runtimes" || a=="--codex-runtime" || a=="--codex-chat-runtimes").then_some(i)).collect();
    if positions.is_empty() { return Ok((args, Vec::new())); }
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput,
        "final --codex-runtime DIR SESSION RUN ACCOUNT EPOCH, --codex-runtimes with repeated tuples, or --codex-chat-runtimes DIR SESSION RUN ACCOUNT EPOCH CHAT [...]");
    let i = positions[0];
    if positions.len()!=1 || i==0 { return Err(invalid()); }
    let tail = args.split_off(i);
    let count = tail.len()-1;
    let mapped=tail[0]=="--codex-chat-runtimes";
    let width=if mapped{6}else{5};
    if count==0 || count%width!=0 || count/width>MAX_TARGETS || (tail[0]=="--codex-runtime" && count!=5) {
        return Err(invalid());
    }
    let mut targets: Vec<Target> = Vec::new();
    for row in tail[1..].chunks_exact(width) {
        let target = Target {
            dir: PathBuf::from(&row[0]),
            session: row[1].to_str().ok_or_else(invalid)?.into(),
            run: row[2].to_str().ok_or_else(invalid)?.into(),
            account: row[3].to_str().ok_or_else(invalid)?.into(),
            epoch: row[4].to_str().ok_or_else(invalid)?.parse().map_err(|_|invalid())?,
            conversation: if mapped{Some(row[5].to_str().ok_or_else(invalid)?.into())}else{None},
        };
        if !target.valid() || targets.iter().any(|t|t.conflicts(&target)) { return Err(invalid()); }
        targets.push(target);
    }
    Ok((args, targets))
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Command {
    PreviousTarget, NextTarget, PreviousResponse, NextResponse, LatestResponse,
    RefreshQuota, Interrupt, Compact, Withdraw, SendSaved, SendAttachments,
}
/// Canonical local-save receipt, not a composer token or raw prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SavedReceipt {
    pub(crate) dir: PathBuf,
    pub(crate) conversation: String,
    pub(crate) message: String,
    pub(crate) sequence: u64,
}
impl SavedReceipt {
    fn matches(&self,t:&Target)->bool{
        self.dir==t.dir && t.conversation.as_deref()==Some(self.conversation.as_str())
            && ai_domain::MessageId::parse(&self.message).is_ok() && self.sequence>0
    }
    fn matches_offer(&self,a:&wire::AttachmentOffer)->bool{
        a.message_id==self.message&&a.message_sequence==self.sequence
    }
}
#[derive(Clone)]
enum Payload {
    None,
    Saved(SavedReceipt),
    Attachments(wire::AttachmentOffer),
    PendingSaved { message:String, sequence:u64 },
    Maintenance(String),
}
#[derive(Clone)]
enum Work {
    Read,
    Intent { revision: u64, action: wire::Action, withdraw: bool, deadline: Instant, payload: Payload },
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
    let max=if matches!(wire::Phase::try_from(r.phase),Ok(wire::Phase::Retained|wire::Phase::AttachmentReview)){120_000}else{15_000};
    let ttl = r.expires_ms.checked_sub(r.observed_ms).filter(|t| *t>0 && *t<=max)
        .ok_or(ControlError::Invalid)?;
    let end = anchor.checked_add(Duration::from_millis(ttl.min(15_000))).ok_or(ControlError::Invalid)?;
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
        let intent = matches!(&self.work, Work::Intent{..});
        let result = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(rt) => rt.block_on(self.read()),
            Err(_) => Err(ControlError::Unavailable),
        };
        Completion { generation, result, intent }
    }
    async fn read(mut self) -> Result<Live, ControlError> {
        let anchor = Instant::now();
        // Intent work must address the exact run at button press. Only a
        // new observation can follow the same authenticated session.
        if matches!(&self.work,Work::Read)&&self.target.conversation.is_some(){
            let q=wire::Request{version:wire::VERSION,sequence:1,operation:wire::Operation::Discover as i32,
                session:self.target.session.clone(),..Default::default()};
            let discovered=linux::provider_runtime_request(&self.target.dir,q).await?;
            if !self.target.can_follow(&discovered){return Err(ControlError::Identity);}
            let _=deadline(anchor,&discovered)?;
            if discovered.run!=self.target.run{
                self.target.run=discovered.run;
                self.index=u32::MAX;
            }
        }
        let q = wire::Request {
            version: wire::VERSION, sequence: 1, operation: wire::Operation::Status as i32,
            session: self.target.session.clone(), run: self.target.run.clone(), ..Default::default()
        };
        let status = linux::provider_runtime_request(&self.target.dir, q).await?;
        if !self.target.matches(&status) { return Err(ControlError::Identity); }
        let end = deadline(anchor, &status)?;
        let snapshot = wire::Snapshot::from_status(&status)?;
        if let Work::Intent {revision, action, withdraw, deadline: original, payload} = self.work {
            if status.revision!=revision || !allowed(&status,action,withdraw) {
                return Err(ControlError::Invalid);
            }
            let end = end.min(original);
            let mut request = wire::Request {
                version: wire::VERSION, sequence: 2,
                operation: if withdraw {wire::Operation::Withdraw} else {wire::Operation::Propose} as i32,
                session: status.session.clone(), run: status.run.clone(), revision,
                action: action as i32, ..Default::default()
            };
            match &payload {
                Payload::Saved(receipt) if !withdraw&&action==wire::Action::SendSavedText&&receipt.matches(&self.target)=>{
                    request.message_id=receipt.message.clone();request.message_sequence=receipt.sequence;
                }
                Payload::Attachments(offer) if action==wire::Action::SendAttachments&&status.attachment_offer.as_ref()==Some(offer)=>{
                    request.attachment_batch=offer.batch.clone();
                }
                Payload::PendingSaved{message,sequence} if withdraw&&action==wire::Action::SendSavedText
                    &&status.pending_message_id==*message&&status.pending_message_sequence==*sequence=>{}
                Payload::Maintenance(run) if action==wire::Action::Compact&&status.maintenance_run==*run=>{}
                Payload::None if matches!(action,wire::Action::RefreshQuota|wire::Action::Interrupt)=>{}
                _=>return Err(ControlError::Invalid),
            }
            wire::validate_request(&request)?;
            let reply = tokio::time::timeout(remaining(end)?,
                linux::provider_runtime_request(&self.target.dir,request))
                .await.map_err(|_|ControlError::Timeout)??;
            if !self.target.matches(&reply) || reply.revision<=revision
                || matches!(&payload,Payload::Attachments(a) if reply.attachment_offer.as_ref()!=Some(a))
                || matches!(&payload,Payload::Maintenance(run) if reply.maintenance_run!=*run) {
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
    targets: Vec<Target>, active: usize, generation: u64, index: u32, follow_latest:bool,
    busy: bool, pending: Option<Work>, live: Option<Live>, failed: bool,
    uncertain_intent: bool, inflight_intent: bool, wake: Option<u64>,
    observed_pending:Vec<(usize,String,u64,i32)>,
    // Bound attempts to this UI lifetime; never auto-replay ambiguous sends.
    attempted: Vec<SavedReceipt>,
}
impl View {
    pub fn configured(&self) -> bool { !self.targets.is_empty() }
    pub(crate) fn close_state(&self)->Option<crate::RuntimeCloseState>{
        crate::RuntimeCloseState::new(&self.observed_pending,
            self.pending.as_ref().map(|_|(self.active,self.generation)),
            self.inflight_intent.then_some((self.active,self.generation)),self.uncertain_intent)
    }
    fn remember_pending(&mut self,status:&wire::Reply){
        if let Some(i)=self.observed_pending.iter().position(|(index,_,_,_)|*index==self.active){
            let (_,run,revision,_)=&self.observed_pending[i];
            if run!=&status.run{
                self.uncertain_intent=true;self.observed_pending.remove(i);
            }else if status.revision<*revision{return;}
            else if status.pending==0{self.observed_pending.remove(i);return;}
            else{self.observed_pending[i]=(self.active,status.run.clone(),status.revision,status.pending);return;}
        }
        if status.pending!=0{self.observed_pending.push((self.active,status.run.clone(),status.revision,status.pending));}
    }
    pub(crate) fn matches_chat(&self,dir:&std::path::Path,chat:&str)->bool{
        self.targets.get(self.active).is_some_and(|t|t.dir==dir&&t.conversation.as_deref()==Some(chat))
    }
    fn chat_target(&self,dir:&std::path::Path,chat:&str)->Option<usize>{
        if !self.ready(){return None;}
        let mut matches=self.targets.iter().enumerate().filter(|(_,t)|t.dir==dir&&t.conversation.as_deref()==Some(chat));
        let (index,_)=matches.next()?;
        if index==self.active||matches.next().is_some(){return None;}
        Some(index)
    }
    pub(crate) fn chat_target_control(&self,dir:&std::path::Path,chat:&str,chat_generation:u64)->Option<ControlSpec>{
        let index=self.chat_target(dir,chat)?;
        Some(ControlSpec{id:"codex-chat-target",label:Text::CodexOpenChatTarget,selected:false,
            action:Some(Action::CodexChatTarget{generation:self.generation,chat_generation,index})})
    }
    pub(crate) fn open_chat_target(&mut self,dir:&std::path::Path,chat:&str,generation:u64,index:usize)->bool{
        if generation!=self.generation||self.chat_target(dir,chat)!=Some(index){return false;}
        self.suspend();self.active=index;self.index=0;self.follow_latest=true;true
    }
    pub(crate) fn chat_command(command:Command)->bool{
        !matches!(command,Command::PreviousTarget|Command::NextTarget)
    }
    pub(crate) fn chat_controls(&self,receipt:Option<&SavedReceipt>)->Vec<ControlSpec>{
        self.controls(receipt).into_iter().filter(|c|!matches!(c.id,"codex-prev"|"codex-next")).collect()
    }
    pub(crate) fn configure(&mut self, targets: Vec<Target>) -> Result<(), ControlError> {
        self.suspend();
        self.uncertain_intent|=!self.observed_pending.is_empty();
        self.observed_pending.clear();
        self.targets.clear();self.active=0;self.index=0;
        if targets.is_empty() || targets.len()>MAX_TARGETS || targets.iter().any(|t|!t.valid())
            || targets.iter().enumerate().any(|(i,t)|targets[..i].iter().any(|a|
                a.conflicts(t))) {
            return Err(ControlError::Invalid);
        }
        self.targets=targets; self.active=0; self.index=0; self.follow_latest=true; Ok(())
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
    pub(crate) fn account_target(&self,dir:&std::path::Path,row:&ai_ipc::product_credentials::Account)->Option<usize>{
        if !self.ready()||row.provider!="codex"||row.billing!="subscription"||row.revoked_ms.is_some(){return None;}
        let mut matches=self.targets.iter().enumerate().filter(|(_,t)|t.dir==dir&&t.account==row.id&&t.epoch==row.epoch);
        let (index,_)=matches.next()?;
        if matches.next().is_some()||index==self.active{return None;}
        Some(index)
    }
    pub(crate) fn open_account(&mut self,dir:&std::path::Path,row:&ai_ipc::product_credentials::Account)->bool{
        let Some(index)=self.account_target(dir,row)else{return false;};
        self.suspend();self.active=index;self.index=0;self.follow_latest=true;true
    }
    fn adjacent(&self, next: bool) -> Option<usize> {
        if next {self.active.checked_add(1).filter(|i|*i<self.targets.len())}
        else {self.active.checked_sub(1)}
    }
    fn effect(&self, command: Command, receipt: Option<&SavedReceipt>) -> Option<Work> {
        let live=self.current()?;
        let (action,withdraw)=match command {
            Command::RefreshQuota=>(wire::Action::RefreshQuota,false),
            Command::Interrupt=>(wire::Action::Interrupt,false),
            Command::Compact=>(wire::Action::Compact,false),
            Command::Withdraw=>(wire::Action::try_from(live.status.pending).ok()?,true),
            Command::SendSaved=>(wire::Action::SendSavedText,false),
            Command::SendAttachments=>(wire::Action::SendAttachments,false),
            _=>return None,
        };
        if !allowed(&live.status,action,withdraw) {return None;}
        let eligible=||receipt.filter(|r|self.targets.get(self.active).is_some_and(|t|r.matches(t))
            &&self.attempted.len()<256&&!self.attempted.contains(r));
        let payload=match action{
            wire::Action::SendSavedText if !withdraw=>{
                if live.status.attachment_offer.is_some(){return None;}
                Payload::Saved(eligible()?.clone())
            }
            wire::Action::SendSavedText=>{
                if ai_domain::MessageId::parse(&live.status.pending_message_id).is_err()||live.status.pending_message_sequence==0{return None;}
                Payload::PendingSaved{message:live.status.pending_message_id.clone(),sequence:live.status.pending_message_sequence}
            }
            wire::Action::Compact=>{
                let run=&live.status.maintenance_run;
                if ai_domain::RunId::parse(run).is_err()||run==&live.status.run{return None;}
                Payload::Maintenance(run.clone())
            }
            wire::Action::SendAttachments=>{
                let offer=live.status.attachment_offer.as_ref()?;
                if !withdraw&&!eligible()?.matches_offer(offer){return None;}
                Payload::Attachments(offer.clone())
            }
            wire::Action::Unknown=>return None,
            _=>Payload::None,
        };
        Some(Work::Intent{revision:live.status.revision,action,withdraw,deadline:live.deadline,payload})
    }
    pub(crate) fn apply(&mut self,generation:u64,command:Command,receipt:Option<&SavedReceipt>)->bool {
        if generation!=self.generation || !self.ready() {return false;}
        match command {
            Command::PreviousTarget|Command::NextTarget=>{
                let Some(i)=self.adjacent(command==Command::NextTarget)else{return false;};
                self.suspend(); self.active=i; self.index=0; self.follow_latest=true;
            }
            Command::PreviousResponse|Command::NextResponse=>{
                let Some(live)=self.current()else{return false;};
                let index=if command==Command::NextResponse {
                    live.response_index.checked_add(1).filter(|i|*i<live.status.message_count)
                }else{live.response_index.checked_sub(1)};
                let Some(i)=index else{return false;};
                self.follow_latest=command==Command::NextResponse&&i+1==live.status.message_count;
                self.index=i; self.live=None;
            }
            Command::LatestResponse=>{
                if self.follow_latest||!self.current().is_some_and(|v|v.status.message_count>0){return false;}
                self.follow_latest=true;self.live=None;
            }
            _=>{
                let Some(work)=self.effect(command,receipt)else{return false;};
                if matches!(command,Command::SendSaved|Command::SendAttachments){
                    let Some(receipt)=receipt else{return false;};self.attempted.push(receipt.clone());
                }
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
        self.inflight_intent=matches!(&work,Work::Intent{..});
        Some(Request{generation:self.generation,target,index:if self.follow_latest{u32::MAX}else{self.index},work})
    }
    pub fn complete(&mut self,c:Completion)->bool{
        if !self.busy||c.generation!=self.generation{return false;}
        self.busy=false;self.inflight_intent=false;
        match c.result {
            Ok(v) if Instant::now()<v.deadline && self.targets.get(self.active).is_some_and(|t|
                t.matches(&v.status)||!c.intent&&t.can_follow(&v.status))=>{
                if let Some(t)=self.targets.get_mut(self.active){
                    if !c.intent&&t.can_follow(&v.status){
                        if t.run!=v.status.run{self.follow_latest=true;}
                        t.run=v.status.run.clone();
                    }
                }
                self.remember_pending(&v.status);
                self.index=v.response_index; self.live=Some(v); self.failed=false;
                // A later successful intent does not resolve an earlier ambiguous effect.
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
    pub(crate) fn controls(&self,receipt:Option<&SavedReceipt>)->Vec<ControlSpec>{
        if !self.configured(){return Vec::new();}
        let mut controls=Vec::new();
        for (id,label,command) in [
            ("codex-prev",Text::CodexPreviousTarget,Command::PreviousTarget),
            ("codex-next",Text::CodexNextTarget,Command::NextTarget),
            ("codex-response-prev",Text::CodexPreviousResponse,Command::PreviousResponse),
            ("codex-response-next",Text::CodexNextResponse,Command::NextResponse),
            ("codex-response-latest",Text::CodexLatestResponse,Command::LatestResponse),
            ("codex-quota",Text::CodexRefreshQuota,Command::RefreshQuota),
            ("codex-interrupt",Text::CodexInterrupt,Command::Interrupt),
            ("codex-compact",Text::CodexCompact,Command::Compact),
            ("codex-send-saved",Text::CodexSendSaved,Command::SendSaved),
            ("codex-send-attachments",Text::CodexSendAttachments,Command::SendAttachments),
            ("codex-withdraw",Text::CodexWithdraw,Command::Withdraw),
        ]{
            let enabled=self.ready()&&match command{
                Command::PreviousTarget=>self.adjacent(false).is_some(),
                Command::NextTarget=>self.adjacent(true).is_some(),
                Command::PreviousResponse=>self.current().is_some_and(|v|v.response_index>0),
                Command::NextResponse=>self.current().is_some_and(|v|v.response_index+1<v.status.message_count),
                Command::LatestResponse=>!self.follow_latest&&self.current().is_some_and(|v|v.status.message_count>0),
                _=>self.effect(command,receipt).is_some(),
            };
            controls.push(ControlSpec{id,label,selected:false,
                action:enabled.then_some(Action::CodexRuntime{generation:self.generation,command})});
        }
        controls
    }
    pub(crate) fn lines(&self,l:Locale,receipt:Option<&SavedReceipt>)->Vec<String>{
        let Some(t)=self.targets.get(self.active)else{return Vec::new();};
        let tr=|en:&str,es:&str|if l==Locale::Es{es.to_owned()}else{en.to_owned()};
        let mut rows=vec![format!("Codex · {} / {} · {} · {}",t.account,t.epoch,t.session,t.run),
            format!("{} {}/{}",tr("Configured target","Destino configurado"),self.active+1,self.targets.len())];
        if let Some(chat)=&t.conversation{
            rows.push(format!("{}: {chat}",tr("Configured conversation","Conversación configurada")));
            rows.push(tr("Follows current run in this session and account; actions remain exact","Sigue la ejecución vigente de esta sesión y cuenta; las acciones siguen siendo exactas"));
            if let Some(r)=receipt.filter(|r|r.matches(t)){
                rows.push(format!("{}: {} / #{}",tr("Saved user message","Mensaje de usuario guardado"),r.message,r.sequence));
                if self.attempted.contains(r){rows.push(tr("Already proposed in this UI lifetime; no repeat","Ya propuesto en esta sesión de interfaz; sin repetición"));}
                else{rows.push(tr("Separate provider review required","Requiere revisión independiente del proveedor"));}
            }else{rows.push(tr("No matching saved receipt","No hay recibo guardado coincidente"));}
        }else{rows.push(tr("Read/control target; sending requires an explicit conversation mapping","Destino de lectura/control; enviar requiere conversación explícita"));}
        if self.attempted.len()>=256{rows.push(tr("Proposal limit reached for this UI lifetime","Límite de propuestas de esta sesión de interfaz alcanzado"));}
        if self.uncertain_intent{rows.push(tr("Prior intent uncertain; no automatic replay","Intención anterior incierta; sin reintento automático"));}
        if self.busy{rows.push(tr("Reading runtime…","Consultando runtime…"));}
        let Some(v)=self.current()else{
            rows.push(if self.failed{tr("Connection unavailable","Conexión no disponible")}else{tr("No current snapshot","Sin datos vigentes")});
            return rows;
        };
        rows.push(format!("{}: {:?} · r{}",tr("State","Estado"),wire::Phase::try_from(v.status.phase).unwrap_or(wire::Phase::Unknown),v.status.revision));
        if v.status.phase==wire::Phase::Terminal as i32{
            let outcome=match wire::Outcome::try_from(v.status.outcome){
                Ok(wire::Outcome::Completed)=>tr("Completed","Completado"),
                Ok(wire::Outcome::Interrupted)=>tr("Interrupted","Interrumpido"),
                Ok(wire::Outcome::Failed)=>tr("Failed","Fallido"),
                Ok(wire::Outcome::Uncertain)=>tr("Uncertain","Incierto"),
                _=>tr("Unknown","Desconocido"),
            };
            rows.push(format!("{}: {outcome}",tr("Observed terminal outcome (not a saved history receipt)","Resultado terminal observado (no es recibo de historial)")));
        }
        if !v.status.maintenance_run.is_empty(){
            rows.push(format!("{}: {}",tr("Host-proposed maintenance run","Ejecución de mantenimiento propuesta por host"),v.status.maintenance_run));
        }
        if v.status.pending!=0{
            rows.push(format!("{}: {:?}",tr("Intent pending independent confirmation","Intención pendiente de confirmación independiente"),wire::Action::try_from(v.status.pending).unwrap_or(wire::Action::Unknown)));
            if v.status.pending==wire::Action::SendSavedText as i32{
                rows.push(format!("{}: {} / #{}",tr("Pending saved message","Mensaje guardado pendiente"),v.status.pending_message_id,v.status.pending_message_sequence));
            }
        }
        if let Some(a)=&v.status.attachment_offer{
            rows.push(format!("{}: {} · {} #{} · {} · {} B",tr("Host-reviewed attachment offer","Oferta de adjuntos revisada por host"),a.batch,a.message_id,a.message_sequence,a.attachment_count,a.outgoing_bytes));
            rows.push(tr("File contents and export approval remain with the host","Contenido y aprobación de exportación permanecen en el host"));
            if !receipt.is_some_and(|r|r.matches(t)&&r.matches_offer(a)){
                rows.push(tr("Select the exact saved message receipt before proposing this batch; no text fallback","Selecciona el recibo exacto del mensaje guardado antes de proponer el lote; sin alternativa de texto"));
            }
        }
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
            rows.push(if self.follow_latest{tr("Following latest observed response","Siguiendo la última respuesta observada")}else{tr("Browsing an earlier response; select latest to resume following","Consultando una respuesta anterior; selecciona última para volver al seguimiento")});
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
    fn pending_close_review_survives_refresh_and_target_navigation(){
        let mut v=View::default();
        let reply=|run:&str,revision,pending|wire::Reply{run:run.into(),revision,pending,..Default::default()};
        v.remember_pending(&reply("r",4,wire::Action::Compact as i32));
        let before=v.close_state().unwrap();v.suspend();assert_eq!(v.close_state(),Some(before.clone()));
        v.remember_pending(&reply("r",3,0));assert_eq!(v.close_state(),Some(before));
        v.active=1;v.remember_pending(&reply("other",1,0));assert!(v.close_state().is_some());
        v.active=0;v.remember_pending(&reply("r",5,0));assert!(v.close_state().is_none());
        v.remember_pending(&reply("r",6,wire::Action::Compact as i32));
        v.remember_pending(&reply("next",1,0));assert!(v.close_state().unwrap().uncertain);
        v.inflight_intent=true;assert!(v.close_state().unwrap().exchanging());v.suspend();
        assert!(!v.close_state().unwrap().exchanging());assert!(v.close_state().unwrap().uncertain);
    }
    #[test]
    fn same_history_host_accepts_distinct_mapped_sessions_but_not_ambiguous_routes(){
        let make=|s:&str,r:&str,chat:Option<&str>|Target{dir:PathBuf::from("/runtime"),session:s.into(),run:r.into(),account:"a".into(),epoch:1,conversation:chat.map(str::to_owned)};
        let a=make("s","r",Some("a"));let b=make("t","q",Some("b"));
        let mut v=View::default();assert!(v.configure(vec![a.clone(),b.clone()]).is_ok());
        let generation=v.generation;assert!(v.chat_target_control(std::path::Path::new("/runtime"),"b",1).is_some());
        assert!(!v.open_chat_target(std::path::Path::new("/other"),"b",generation,1));
        assert!(v.open_chat_target(std::path::Path::new("/runtime"),"b",generation,1));
        assert!(!v.open_chat_target(std::path::Path::new("/runtime"),"a",generation,0));
        assert!(v.configure(vec![a.clone(),make("t","q",Some("a"))]).is_err());
        assert!(v.configure(vec![a.clone(),make("s","q",Some("b"))]).is_err());
        assert!(v.configure(vec![a,make("t","q",None)]).is_err());
    }
    #[test]
    fn catalog_navigation_matches_exact_account_epoch_and_host(){
        let mut v=View::default();
        let target=|d:&str,a:&str,e|Target{dir:PathBuf::from(d),session:a.into(),run:"run".into(),account:a.into(),epoch:e,conversation:None};
        assert!(v.configure(vec![target("/one","a",1),target("/two","b",2)]).is_ok());
        let mut row=ai_ipc::product_credentials::Account{id:"b".into(),epoch:2,provider:"codex".into(),billing:"subscription".into(),bound_ms:1,revoked_ms:None};
        assert!(v.account_target(std::path::Path::new("/one"),&row).is_none());
        row.epoch=1;assert!(v.account_target(std::path::Path::new("/two"),&row).is_none());row.epoch=2;
        row.revoked_ms=Some(2);assert!(v.account_target(std::path::Path::new("/two"),&row).is_none());row.revoked_ms=None;
        assert!(v.open_account(std::path::Path::new("/two"),&row));assert_eq!(v.active,1);
        assert!(!v.open_account(std::path::Path::new("/two"),&row));
    }
    #[test]
    fn saved_receipt_and_host_offer_are_exact(){
        let dir=tempfile::tempdir().unwrap_or_else(|e|panic!("{e}"));
        let target=Target{dir:dir.path().to_owned(),session:"s".into(),run:"r".into(),account:"a".into(),epoch:1,conversation:Some("chat".into())};
        let receipt=SavedReceipt{dir:dir.path().to_owned(),conversation:"chat".into(),message:"m".into(),sequence:7};
        let offer=wire::AttachmentOffer{batch:"batch".into(),message_id:"m".into(),message_sequence:7,attachment_count:1,outgoing_bytes:10};
        assert!(receipt.matches(&target)&&receipt.matches_offer(&offer));
        let mut v=View::default();assert!(v.configure(vec![target]).is_ok());
        let deadline=Instant::now()+Duration::from_secs(5);
        v.live=Some(Live{status:wire::Reply{revision:4,allowed:vec![wire::Action::SendAttachments as i32],attachment_offer:Some(offer),..Default::default()},deadline,usage:vec![],response:None,response_index:0});
        let mut wrong=receipt.clone();wrong.sequence=8;
        assert!(v.effect(Command::SendAttachments,Some(&wrong)).is_none());
        wrong=receipt.clone();wrong.conversation="other".into();
        assert!(v.effect(Command::SendAttachments,Some(&wrong)).is_none());
        assert!(v.apply(v.generation,Command::SendAttachments,Some(&receipt)));
        assert!(v.effect(Command::SendAttachments,Some(&receipt)).is_none());
    }
    #[test]
    fn follow_only_read_completion_on_same_mapped_account(){
        let dir=tempfile::tempdir().unwrap_or_else(|e|panic!("{e}"));
        let target=Target{dir:dir.path().to_owned(),session:"s".into(),run:"old".into(),account:"a".into(),epoch:1,conversation:Some("chat".into())};
        let mut v=View::default();assert!(v.configure(vec![target.clone()]).is_ok());
        let reply=wire::Reply{code:wire::Code::Ok as i32,session:"s".into(),run:"next".into(),account:"a".into(),account_epoch:1,..Default::default()};
        let live=|status|Live{status,deadline:Instant::now()+Duration::from_secs(5),usage:vec![],response:None,response_index:0};
        let g=v.begin().expect("read").generation();
        assert!(v.complete(Completion{generation:g,result:Ok(live(reply.clone())),intent:true}));
        assert_eq!(v.targets[0].run,"old");assert!(v.uncertain_intent);
        let g=v.begin().expect("read").generation();
        assert!(v.complete(Completion{generation:g,result:Ok(live(reply.clone())),intent:false}));
        assert_eq!(v.targets[0].run,"next");
        let mut other=reply.clone();other.account_epoch=2;other.run="third".into();
        let g=v.begin().expect("read").generation();
        assert!(v.complete(Completion{generation:g,result:Ok(live(other)),intent:false}));
        assert_eq!(v.targets[0].run,"next");
        let mut unmapped=target;unmapped.conversation=None;
        assert!(!unmapped.can_follow(&reply));
        assert!(v.configure(vec![]).is_err());assert!(!v.configured());
    }
    #[test]
    fn latest_response_and_review_payloads_are_exact(){
        let mut v=View::default();
        let target=Target{dir:PathBuf::from("/runtime"),session:"s".into(),run:"r".into(),account:"a".into(),epoch:1,conversation:Some("chat".into())};
        assert!(v.configure(vec![target]).is_ok());
        let request=v.begin().unwrap();assert_eq!(request.index,u32::MAX);v.suspend();
        let live=|status,index|Live{status,deadline:Instant::now()+Duration::from_secs(10),usage:vec![],response:None,response_index:index};
        v.live=Some(live(wire::Reply{message_count:3,..Default::default()},2));
        assert!(v.apply(v.generation,Command::PreviousResponse,None));assert!(!v.follow_latest);assert_eq!(v.index,1);
        v.live=Some(live(wire::Reply{message_count:4,..Default::default()},1));
        assert!(v.apply(v.generation,Command::LatestResponse,None));assert!(v.follow_latest);
        v.live=Some(live(wire::Reply{run:"r".into(),maintenance_run:"maint".into(),allowed:vec![wire::Action::Compact as i32],..Default::default()},0));
        assert!(matches!(v.effect(Command::Compact,None),Some(Work::Intent{payload:Payload::Maintenance(run),..}) if run=="maint"));
        v.live.as_mut().unwrap().status.maintenance_run="r".into();assert!(v.effect(Command::Compact,None).is_none());
        v.live=Some(live(wire::Reply{pending:wire::Action::SendSavedText as i32,pending_message_id:"m".into(),pending_message_sequence:4,..Default::default()},0));
        assert!(matches!(v.effect(Command::Withdraw,None),Some(Work::Intent{payload:Payload::PendingSaved{message,sequence:4},..}) if message=="m"));
        v.live.as_mut().unwrap().status.pending_message_sequence=0;assert!(v.effect(Command::Withdraw,None).is_none());
        v.live=Some(live(wire::Reply{phase:wire::Phase::Terminal as i32,outcome:wire::Outcome::Uncertain as i32,..Default::default()},0));
        assert!(v.lines(Locale::En,None).iter().any(|r|r.contains("Uncertain")&&r.contains("not a saved history receipt")));
    }
    #[test]
    fn exact_target_and_stale_generation(){
        let dir=tempfile::tempdir().unwrap_or_else(|e|panic!("{e}"));
        let args=vec!["fixtures".into(),"--codex-runtimes".into(),dir.path().as_os_str().to_owned(),"s".into(),"r".into(),"a".into(),"1".into()];
        let (_,targets)=split_args(args).unwrap_or_else(|e|panic!("{e}"));
        let mut v=View::default();assert!(v.configure(targets).is_ok());
        let Some(q)=v.begin()else{panic!("request")};
        let g=q.generation();v.suspend();
        assert!(!v.complete(Completion{generation:g,result:Err(ControlError::Unavailable),intent:false}));
        assert!(!v.apply(g,Command::Interrupt,None));
        let t=&v.targets[0];
        let mut reply=wire::Reply{code:wire::Code::Ok as i32,session:"s".into(),run:"r".into(),account:"a".into(),account_epoch:1,..Default::default()};
        assert!(t.matches(&reply));reply.account_epoch=2;assert!(!t.matches(&reply));
    }
}
