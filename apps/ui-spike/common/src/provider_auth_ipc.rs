//! Native consumer of redacted Codex onboarding intents, not a credential authority.
//! An accepted proposal never executes a step. Only the independent host can do so.
use crate::{Locale,catalog_capture::Failure};
use ai_domain::JobId;
use ai_ipc::{linux,provider_auth as wire};
use std::{ffi::OsString,io,path::PathBuf,sync::mpsc::{self,Receiver,TryRecvError}};
#[derive(Clone,PartialEq,Eq)]
struct Pin{attempt:String,account:String}
impl Pin{fn from_reply(r:&wire::Reply)->Self{Self{attempt:r.attempt.clone(),account:r.account.clone()}}}
#[derive(Clone)]
pub(crate) struct Config{directory:PathBuf,pin:Option<Pin>}
impl Config{pub(crate) fn directory(&self)->&std::path::Path{&self.directory}}
pub(crate) fn split_startup_args(mut args:Vec<OsString>)->io::Result<(Vec<OsString>,Option<Config>)>{
    let positions:Vec<_>=args.iter().enumerate().filter_map(|(i,a)|(a=="--provider-auth-ipc"||a=="--provider-auth-dir").then_some(i)).collect();
    if positions.is_empty(){return Ok((args,None));}
    let invalid=||io::Error::new(io::ErrorKind::InvalidInput,"use final --provider-auth-dir <absolute directory> or --provider-auth-ipc <absolute directory> <attempt> <account>");
    let i=positions[0];if positions.len()!=1||i==0{return Err(invalid());}
    let tail=args.split_off(i);
    let (dir,pin)=match tail.as_slice(){
        [flag,dir] if flag=="--provider-auth-dir"=>(dir,None),
        [flag,dir,attempt,account] if flag=="--provider-auth-ipc"=>{
            let attempt=attempt.to_str().ok_or_else(invalid)?;let account=account.to_str().ok_or_else(invalid)?;
            if JobId::parse(attempt).is_err()||JobId::parse(account).is_err(){return Err(invalid());}
            (dir,Some(Pin{attempt:attempt.into(),account:account.into()}))
        }
        _=>return Err(invalid()),
    };
    let directory=PathBuf::from(dir);if !directory.is_absolute(){return Err(invalid());}
    Ok((args,Some(Config{directory,pin})))
}
fn correlate(pin:Option<&Pin>,q:&wire::Request,r:&wire::Reply,min_revision:u64)->Result<(),Failure>{
    wire::validate_reply(q.sequence,r).map_err(|_|Failure::Invalid)?;
    let op=wire::validate_request(q).map_err(|_|Failure::Invalid)?;
    if r.code!=wire::Code::Ok as i32{return Err(Failure::Invalid);}
    if let Some(pin)=pin{
        if r.attempt!=pin.attempt||r.account!=pin.account||r.revision<min_revision{return Err(Failure::Invalid);}
        if op!=wire::Operation::Status&&q.attempt!=pin.attempt{return Err(Failure::Invalid);}
    }else if op!=wire::Operation::Status{return Err(Failure::Invalid);}
    match op{
        wire::Operation::Status=>Ok(()),
        wire::Operation::Propose if q.revision.checked_add(1)==Some(r.revision)&&r.pending==q.step=>Ok(()),
        wire::Operation::Withdraw if q.revision.checked_add(1)==Some(r.revision)&&r.pending==0=>Ok(()),
        _=>Err(Failure::Invalid),
    }
}
fn preflight(pin:&Pin,q:&wire::Request,r:&wire::Reply,min_revision:u64)->Result<(),Failure>{
    let status=wire::Request{version:wire::VERSION,sequence:q.sequence,operation:wire::Operation::Status as i32,..Default::default()};
    correlate(Some(pin),&status,r,min_revision)?;
    if q.attempt!=pin.attempt||r.revision!=q.revision{return Err(Failure::Invalid);}
    let permitted=match wire::validate_request(q).map_err(|_|Failure::Invalid)?{
        wire::Operation::Propose=>r.pending==0&&r.allowed.contains(&q.step),
        wire::Operation::Withdraw=>r.pending==q.step,
        _=>false,
    };
    if !permitted{return Err(Failure::Invalid);}Ok(())
}
enum Phase{Idle,Candidate(wire::Reply),Observed(wire::Reply),Review(wire::Request),Running(Receiver<Result<wire::Reply,Failure>>),Unknown}
pub(crate) struct View{phase:Phase,sequence:u64,min_revision:u64,pin:Option<Pin>,finished:Vec<Pin>,poll_armed:Option<u64>}
impl Default for View{fn default()->Self{Self{phase:Phase::Idle,sequence:0,min_revision:0,pin:None,finished:Vec::new(),poll_armed:None}}}
impl View{
    pub(crate) fn configure(&mut self,c:&Config){*self=Self::default();self.pin=c.pin.clone();}
    pub(crate) fn can_bind(&self)->bool{self.pin.is_none()&&matches!(&self.phase,Phase::Candidate(r) if !self.finished.contains(&Pin::from_reply(r)))}
    pub(crate) fn bind(&mut self)->bool{
        if !self.can_bind(){return false;}
        let Phase::Candidate(r)=&self.phase else{return false;};
        self.pin=Some(Pin::from_reply(r));self.min_revision=r.revision;
        // Never allow actions from the discovery response itself. Re-read exact pin.
        self.phase=Phase::Idle;true
    }
    /// Only discovery mode can explicitly release a terminal, unambiguous attempt.
    /// Keep a bounded set of retired attempt/account identities to reject replay.
    pub(crate) fn can_release(&self,c:&Config)->bool{
        c.pin.is_none()&&self.pin.is_some()&&self.finished.len()<64&&
            matches!(&self.phase,Phase::Observed(r) if r.pending==0&&
                matches!(wire::Phase::try_from(r.phase),Ok(wire::Phase::Published|wire::Phase::Aborted)))
    }
    pub(crate) fn release(&mut self,c:&Config)->bool{
        if !self.can_release(c){return false;}
        let Some(pin)=self.pin.take()else{return false;};
        self.finished.push(pin);self.min_revision=0;self.phase=Phase::Idle;
        // Sequence stays monotonic over all attempts in this window.
        true
    }
    pub(crate) fn can_status(&self)->bool{!matches!(self.phase,Phase::Review(_)|Phase::Running(_))&&self.sequence<u64::MAX}
    pub(crate) fn can_propose(&self,step:u8)->bool{
        matches!(&self.phase,Phase::Observed(r) if r.pending==0&&r.allowed.contains(&i32::from(step)))&&self.sequence.checked_add(2).is_some()
    }
    pub(crate) fn can_withdraw(&self)->bool{
        matches!(&self.phase,Phase::Observed(r) if r.pending!=0)&&self.sequence.checked_add(2).is_some()
    }
    pub(crate) fn reviewing(&self)->bool{matches!(self.phase,Phase::Review(_))}
    pub(crate) fn running(&self)->bool{matches!(self.phase,Phase::Running(_))}
    /// Only a published, pinned observation can be correlated with inventory.
    pub(crate) fn published_account(&self)->Option<(&str,u64)>{
        let Phase::Observed(r)=&self.phase else{return None;};
        let pin=self.pin.as_ref()?;
        (r.phase==wire::Phase::Published as i32&&r.pending==0&&r.published_epoch>0
            &&r.attempt==pin.attempt&&r.account==pin.account).then_some((r.account.as_str(),r.published_epoch))
    }
    /// Closing is distinct from cancelling or withdrawing a host intent.
    pub(crate) fn close_state(&self)->Option<(u8,bool)>{
        match &self.phase{
            Phase::Review(_)=>Some((1,false)),
            Phase::Running(_)=>Some((2,true)),
            Phase::Unknown=>Some((3,false)),
            Phase::Observed(r) if !matches!(wire::Phase::try_from(r.phase),Ok(wire::Phase::Published|wire::Phase::Aborted))=>Some((4,false)),
            Phase::Idle if self.pin.is_some()&&self.sequence>0=>Some((5,false)),
            _=>None,
        }
    }
    fn stage(&mut self,c:&Config,withdraw:bool,step:u8)->bool{
        let Phase::Observed(r)=&self.phase else{return false;};
        let Some(pin)=self.pin.as_ref()else{return false;};
        if r.attempt!=pin.attempt||r.account!=pin.account||c.pin.as_ref().is_some_and(|p|p!=pin){return false;}
        let step=if withdraw{if !self.can_withdraw(){return false;}r.pending}else{if !self.can_propose(step){return false;}i32::from(step)};
        let Some(sequence)=self.sequence.checked_add(1)else{return false;};
        let q=wire::Request{version:wire::VERSION,sequence,operation:if withdraw{wire::Operation::Withdraw}else{wire::Operation::Propose} as i32,
            attempt:pin.attempt.clone(),revision:r.revision,step};
        if wire::validate_request(&q).is_err(){return false;}
        self.phase=Phase::Review(q);true
    }
    pub(crate) fn propose(&mut self,c:&Config,step:u8)->bool{self.stage(c,false,step)}
    pub(crate) fn withdraw(&mut self,c:&Config)->bool{self.stage(c,true,0)}
    pub(crate) fn cancel(&mut self)->bool{
        if !self.reviewing(){return false;}self.phase=Phase::Idle;true
    }
    fn launch(&mut self,c:&Config,q:wire::Request)->bool{
        if self.sequence.checked_add(1)!=Some(q.sequence)||wire::validate_request(&q).is_err(){return false;}
        let intent=q.operation!=wire::Operation::Status as i32;
        // Reserve two distinct sequence numbers for a reviewed effect: fresh
        // readback first, then the unchanged intent with its next sequence.
        let sequence=if intent{let Some(s)=q.sequence.checked_add(1)else{return false;};s}else{q.sequence};
        let c=c.clone();let min=self.min_revision;let pin=self.pin.clone();let(tx,rx)=mpsc::sync_channel(1);
        let spawn=std::thread::Builder::new().name("rust-ai-auth-intent".into()).spawn(move||{
            let result=(||{
                let rt=tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_|Failure::Io)?;
                let mut q=q;
                if intent{
                    let status=wire::Request{version:wire::VERSION,sequence:q.sequence,operation:wire::Operation::Status as i32,..Default::default()};
                    let fresh=rt.block_on(linux::provider_auth_request(&c.directory,status)).map_err(|_|Failure::Io)?;
                    preflight(pin.as_ref().ok_or(Failure::Invalid)?,&q,&fresh,min)?;
                    q.sequence=sequence;
                }
                let r=rt.block_on(linux::provider_auth_request(&c.directory,q.clone())).map_err(|_|Failure::Io)?;
                correlate(pin.as_ref(),&q,&r,min)?;Ok(r)
            })();let _=tx.send(result);
        });
        if spawn.is_err(){return false;}
        self.sequence=sequence;self.poll_armed=None;self.phase=Phase::Running(rx);true
    }
    pub(crate) fn status(&mut self,c:&Config)->bool{
        if !self.can_status(){return false;}
        self.launch(c,wire::Request{version:wire::VERSION,sequence:self.sequence+1,operation:wire::Operation::Status as i32,..Default::default()})
    }
    pub(crate) fn confirm(&mut self,c:&Config)->bool{
        let Phase::Review(q)=&self.phase else{return false;};self.launch(c,q.clone())
    }
    /// A one-shot receipt collection wake; never sends another IPC request.
    pub(crate) fn arm_poll(&mut self)->Option<u64>{
        if !self.running()||self.poll_armed.is_some(){return None;}
        self.poll_armed=Some(self.sequence);Some(self.sequence)
    }
    pub(crate) fn wake_poll(&mut self,sequence:u64)->bool{
        if self.poll_armed!=Some(sequence)||self.sequence!=sequence||!self.running(){return false;}
        self.poll_armed=None;self.poll()
    }
    pub(crate) fn poll(&mut self)->bool{
        let Phase::Running(rx)=&self.phase else{return false;};
        let result=match rx.try_recv(){Ok(r)=>r,Err(TryRecvError::Empty)=>return false,Err(TryRecvError::Disconnected)=>Err(Failure::Io)};
        self.poll_armed=None;
        self.phase=match result{Ok(r) if self.pin.is_some()=>{self.min_revision=r.revision;Phase::Observed(r)},Ok(r)=>Phase::Candidate(r),Err(_)=>Phase::Unknown};true
    }
    pub(crate) fn lines(&self,c:&Config,l:Locale)->Vec<String>{
        let tr=|en,es|if l==Locale::Es{es}else{en};
        let identity=match self.pin.as_ref().or(c.pin.as_ref()){
            Some(pin)=>format!("Codex · {}: {} · {}: {}",tr("Pinned attempt","Intento fijado"),pin.attempt,tr("Account ID","ID de cuenta"),pin.account),
            None=>tr("Codex · discovery only; bind the reviewed identity before proposing","Codex · solo descubrimiento; fija la identidad revisada antes de proponer").into(),
        };
        let mut rows=vec![identity,
            tr("Intent only: independent host confirmation is mandatory; no credentials or browser URLs here.",
               "Solo intención: confirmación independiente del host obligatoria; sin credenciales ni URLs del navegador.").into()];
        match &self.phase{
            Phase::Idle=>{},
            Phase::Candidate(r)=>{
                rows.push(format!("{}: {} · {}: {}",tr("Discovered attempt","Intento descubierto"),r.attempt,tr("Account ID","ID de cuenta"),r.account));
                rows.push(if self.finished.contains(&Pin::from_reply(r)){tr("Previously released attempt; wait for another host attempt.","Intento ya liberado; consulta otro intento del host.")}
                    else{tr("Review and pin explicitly","Revisa y fija explícitamente")}.into());
            }
            Phase::Observed(r)=>{
                rows.push(format!("{}: {} · r{}",tr("Observed phase","Fase observada"),phase_label(r.phase,l),r.revision));
                if r.pending!=0{rows.push(format!("{}: {} · {}",tr("Pending intent","Intención pendiente"),step_label(r.pending,l),tr("Awaiting independent host decision; may expire","Pendiente de decisión independiente del host; puede caducar")));}
                if r.published_epoch!=0{rows.push(format!("{}: {}",tr("Observed published epoch","Epoch publicado observado"),r.published_epoch));}
                if self.can_release(c){rows.push(tr("Finished attempt may be released explicitly to discover another account; not logout.","Puedes liberar explícitamente el intento terminado para descubrir otra cuenta; no es cerrar sesión.").into());}
                if !r.allowed.is_empty(){rows.push(format!("{}: {}",tr("Allowed proposals","Propuestas permitidas"),r.allowed.iter().map(|s|step_label(*s,l)).collect::<Vec<_>>().join(", ")));}
            }
            Phase::Review(q)=>rows.push(format!("{}: {} · r{} · {}",if q.operation==wire::Operation::Withdraw as i32{tr("Review withdrawal","Revisar retirada")}else{tr("Review proposal","Revisar propuesta")},step_label(q.step,l),q.revision,tr("Not execution approval","No es autorización de ejecución"))),
            Phase::Running(_)=>rows.push(tr("Intent exchange in progress; collecting receipt (manual poll also available).","Intercambio de intención en curso; recogiendo recibo (también puedes consultarlo manualmente).").into()),
            Phase::Unknown=>rows.push(tr("Unavailable or uncertain; refresh status for the exact attempt. No automatic retry.","No disponible o incierto; consulta el estado del intento exacto. Sin reintento automático.").into()),
        }
        rows
    }
}
fn step_label(step:i32,l:Locale)->&'static str{
    use wire::Step::*;
    let (en,es)=match wire::Step::try_from(step).unwrap_or(Unknown){
        Initialize=>("Initialize","Inicializar"),CheckAccount=>("Check account","Comprobar cuenta"),
        StartLogin=>("Start login","Iniciar sesión"),OpenBrowser=>("Open browser","Abrir navegador"),
        Poll=>("Poll native login","Consultar login nativo"),Cancel=>("Cancel native login","Cancelar login nativo"),
        FinishNative=>("Finish native registration","Finalizar registro nativo"),PublishAccount=>("Publish account","Publicar cuenta"),
        Abort=>("Abort onboarding","Abortar registro"),Unknown=>("Unknown","Desconocido"),
    };if l==Locale::Es{es}else{en}
}
fn phase_label(phase:i32,l:Locale)->&'static str{
    use wire::Phase::*;
    let (en,es)=match wire::Phase::try_from(phase).unwrap_or(Unknown){
        Fresh=>("Fresh","Nuevo"),CheckingEmpty=>("Checking empty profile","Comprobando perfil vacío"),Empty=>("Empty","Vacío"),
        Starting=>("Starting","Iniciando"),BrowserReady=>("Browser ready","Navegador preparado"),AwaitingLogin=>("Awaiting login","Esperando login"),
        LoginSucceeded=>("Native login succeeded","Login nativo completado"),CheckingAccount=>("Checking account","Comprobando cuenta"),
        Verified=>("Verified","Verificado"),Cancelling=>("Cancelling","Cancelando"),Reconcile=>("Reconciliation required","Reconciliación necesaria"),
        Activated=>("Activated","Activado"),Published=>("Published","Publicado"),Aborted=>("Aborted","Abortado"),Unknown=>("Unknown","Desconocido"),
    };if l==Locale::Es{es}else{en}
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn reviewed_intent_requires_fresh_exact_permission_and_receipt_wake_is_single_use(){
        let pin=Pin{attempt:"attempt".into(),account:"account".into()};
        let mut q=wire::Request{version:wire::VERSION,sequence:2,operation:wire::Operation::Propose as i32,attempt:pin.attempt.clone(),revision:4,step:3};
        let mut r=wire::Reply{version:wire::VERSION,sequence:2,code:wire::Code::Ok as i32,attempt:pin.attempt.clone(),account:pin.account.clone(),
            revision:4,phase:wire::Phase::Empty as i32,allowed:vec![3],..Default::default()};
        assert!(preflight(&pin,&q,&r,4).is_ok());
        r.revision=5;assert!(preflight(&pin,&q,&r,4).is_err());r.revision=4;
        r.allowed.clear();assert!(preflight(&pin,&q,&r,4).is_err());r.pending=3;
        assert!(preflight(&pin,&q,&r,4).is_err());q.operation=wire::Operation::Withdraw as i32;
        assert!(preflight(&pin,&q,&r,4).is_ok());r.account="other".into();assert!(preflight(&pin,&q,&r,4).is_err());
        let mut v=View::default();let(tx,rx)=mpsc::sync_channel(1);v.sequence=7;v.phase=Phase::Running(rx);
        assert_eq!(v.arm_poll(),Some(7));assert!(v.arm_poll().is_none());
        assert!(!v.wake_poll(6));assert!(!v.wake_poll(7));assert_eq!(v.arm_poll(),Some(7));
        r.account="account".into();tx.send(Ok(r)).unwrap();
        assert!(v.wake_poll(7));assert!(!v.running());assert!(v.arm_poll().is_none());assert!(!v.wake_poll(7));
    }
    #[test]fn published_identity_and_close_state_are_distinct(){
        let mut v=View::default();
        let reply=wire::Reply{attempt:"attempt".into(),account:"account".into(),phase:wire::Phase::Published as i32,published_epoch:2,..Default::default()};
        v.phase=Phase::Candidate(reply.clone());assert!(v.published_account().is_none());
        assert!(v.bind());v.phase=Phase::Observed(reply.clone());
        assert_eq!(v.published_account(),Some(("account",2)));assert!(v.close_state().is_none());
        let mut different=reply.clone();different.account="other".into();v.phase=Phase::Observed(different);
        assert!(v.published_account().is_none());
        v.phase=Phase::Observed(wire::Reply{phase:wire::Phase::AwaitingLogin as i32,published_epoch:0,..reply});
        assert!(v.published_account().is_none());assert_eq!(v.close_state(),Some((4,false)));
        let (_tx,rx)=mpsc::sync_channel(1);v.phase=Phase::Running(rx);assert_eq!(v.close_state(),Some((2,true)));
        v.phase=Phase::Unknown;assert_eq!(v.close_state(),Some((3,false)));
    }
    #[test]fn auth_intents_require_exact_pin_review_and_fresh_receipt()->io::Result<()>{
        let dir=tempfile::tempdir()?;
        let (_,Some(c))=split_startup_args(vec!["fixtures".into(),"--provider-auth-ipc".into(),dir.path().as_os_str().to_owned(),"attempt".into(),"account".into()])?else{panic!("config")};
        let mut v=View::default();v.configure(&c);assert!(!v.propose(&c,3));
        let r=wire::Reply{version:wire::VERSION,sequence:1,code:wire::Code::Ok as i32,attempt:"attempt".into(),account:"account".into(),
            revision:2,phase:wire::Phase::Empty as i32,allowed:vec![wire::Step::StartLogin as i32],..Default::default()};
        v.phase=Phase::Observed(r.clone());v.sequence=1;v.min_revision=2;
        assert!(!v.propose(&c,4));assert!(v.propose(&c,3));assert!(!v.can_status());
        let Phase::Review(q)=&v.phase else{panic!("review")};
        let mut ack=wire::Reply{sequence:2,revision:3,pending:3,allowed:vec![],..r.clone()};
        assert!(correlate(c.pin.as_ref(),q,&ack,2).is_ok());ack.account="other".into();assert!(correlate(c.pin.as_ref(),q,&ack,2).is_err());
        ack.account="account".into();ack.revision=2;assert!(correlate(c.pin.as_ref(),q,&ack,2).is_err());
        assert!(v.cancel());assert!(!v.can_propose(3));assert!(v.can_status());
        let (_,Some(discovery))=split_startup_args(vec!["fixtures".into(),"--provider-auth-dir".into(),dir.path().as_os_str().to_owned()])?else{panic!("discovery")};
        v.configure(&discovery);v.phase=Phase::Candidate(r.clone());assert!(!v.can_propose(3));assert!(v.can_bind());assert!(v.bind());
        assert!(!v.can_propose(3));assert!(!v.can_bind());assert_eq!(v.min_revision,2);
        let status=wire::Request{version:wire::VERSION,sequence:1,operation:wire::Operation::Status as i32,..Default::default()};
        let mut other=r.clone();other.attempt="replacement".into();assert!(correlate(v.pin.as_ref(),&status,&other,2).is_err());
        v.phase=Phase::Observed(r.clone());assert!(!v.can_release(&discovery));
        let mut finished=r.clone();finished.phase=wire::Phase::Published as i32;finished.allowed.clear();finished.published_epoch=1;
        v.phase=Phase::Observed(finished.clone());v.sequence=10;
        assert!(!v.release(&c));assert!(v.release(&discovery));assert_eq!(v.sequence,10);assert!(v.pin.is_none());
        v.phase=Phase::Candidate(finished);assert!(!v.can_bind());
        other.account="second".into();v.phase=Phase::Candidate(other);assert!(v.can_bind());assert!(v.bind());assert!(!v.can_propose(3));Ok(())
    }
}
