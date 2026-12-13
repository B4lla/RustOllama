//! Native consumer of redacted Codex onboarding intents, not a credential authority.
//! An accepted proposal never executes a step. Only the independent host can do so.
use crate::{Locale,catalog_capture::Failure};
use ai_domain::JobId;
use ai_ipc::{linux,provider_auth as wire};
use std::{ffi::OsString,io,path::PathBuf,sync::mpsc::{self,Receiver,TryRecvError}};
#[derive(Clone)]
pub(crate) struct Config{directory:PathBuf,attempt:String,account:String}
pub(crate) fn split_startup_args(mut args:Vec<OsString>)->io::Result<(Vec<OsString>,Option<Config>)>{
    let positions:Vec<_>=args.iter().enumerate().filter_map(|(i,a)|(a=="--provider-auth-ipc").then_some(i)).collect();
    if positions.is_empty(){return Ok((args,None));}
    let invalid=||io::Error::new(io::ErrorKind::InvalidInput,"--provider-auth-ipc requires absolute daemon directory, exact attempt and account IDs");
    let i=positions[0];if positions.len()!=1||i==0||i.checked_add(4)!=Some(args.len()){return Err(invalid());}
    let tail=args.split_off(i);let [_,dir,attempt,account]=tail.as_slice()else{return Err(invalid());};
    let directory=PathBuf::from(dir);
    let attempt=attempt.to_str().ok_or_else(invalid)?;let account=account.to_str().ok_or_else(invalid)?;
    if !directory.is_absolute()||JobId::parse(attempt).is_err()||JobId::parse(account).is_err(){return Err(invalid());}
    Ok((args,Some(Config{directory,attempt:attempt.into(),account:account.into()})))
}
fn correlate(c:&Config,q:&wire::Request,r:&wire::Reply,min_revision:u64)->Result<(),Failure>{
    wire::validate_reply(q.sequence,r).map_err(|_|Failure::Invalid)?;
    if r.code!=wire::Code::Ok as i32||r.attempt!=c.attempt||r.account!=c.account||r.revision<min_revision{return Err(Failure::Invalid);}
    let op=wire::validate_request(q).map_err(|_|Failure::Invalid)?;
    match op{
        wire::Operation::Status=>Ok(()),
        wire::Operation::Propose if q.revision.checked_add(1)==Some(r.revision)&&r.pending==q.step=>Ok(()),
        wire::Operation::Withdraw if q.revision.checked_add(1)==Some(r.revision)&&r.pending==0=>Ok(()),
        _=>Err(Failure::Invalid),
    }
}
enum Phase{Idle,Observed(wire::Reply),Review(wire::Request),Running(Receiver<Result<wire::Reply,Failure>>),Unknown}
pub(crate) struct View{phase:Phase,sequence:u64,min_revision:u64}
impl Default for View{fn default()->Self{Self{phase:Phase::Idle,sequence:0,min_revision:0}}}
impl View{
    pub(crate) fn can_status(&self)->bool{!matches!(self.phase,Phase::Review(_)|Phase::Running(_))&&self.sequence<u64::MAX}
    pub(crate) fn can_propose(&self,step:u8)->bool{
        matches!(&self.phase,Phase::Observed(r) if r.pending==0&&r.allowed.contains(&i32::from(step)))&&self.sequence<u64::MAX
    }
    pub(crate) fn can_withdraw(&self)->bool{
        matches!(&self.phase,Phase::Observed(r) if r.pending!=0)&&self.sequence<u64::MAX
    }
    pub(crate) fn reviewing(&self)->bool{matches!(self.phase,Phase::Review(_))}
    pub(crate) fn running(&self)->bool{matches!(self.phase,Phase::Running(_))}
    fn stage(&mut self,c:&Config,withdraw:bool,step:u8)->bool{
        let Phase::Observed(r)=&self.phase else{return false;};
        let step=if withdraw{if !self.can_withdraw(){return false;}r.pending}else{if !self.can_propose(step){return false;}i32::from(step)};
        let Some(sequence)=self.sequence.checked_add(1)else{return false;};
        let q=wire::Request{version:wire::VERSION,sequence,operation:if withdraw{wire::Operation::Withdraw}else{wire::Operation::Propose} as i32,
            attempt:c.attempt.clone(),revision:r.revision,step};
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
        let sequence=q.sequence;let c=c.clone();let min=self.min_revision;let(tx,rx)=mpsc::sync_channel(1);
        let spawn=std::thread::Builder::new().name("rust-ai-auth-intent".into()).spawn(move||{
            let result=(||{
                let rt=tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_|Failure::Io)?;
                let r=rt.block_on(linux::provider_auth_request(&c.directory,q.clone())).map_err(|_|Failure::Io)?;
                correlate(&c,&q,&r,min)?;Ok(r)
            })();let _=tx.send(result);
        });
        if spawn.is_err(){return false;}
        self.sequence=sequence;self.phase=Phase::Running(rx);true
    }
    pub(crate) fn status(&mut self,c:&Config)->bool{
        if !self.can_status(){return false;}
        self.launch(c,wire::Request{version:wire::VERSION,sequence:self.sequence+1,operation:wire::Operation::Status as i32,..Default::default()})
    }
    pub(crate) fn confirm(&mut self,c:&Config)->bool{
        let Phase::Review(q)=&self.phase else{return false;};self.launch(c,q.clone())
    }
    pub(crate) fn poll(&mut self)->bool{
        let Phase::Running(rx)=&self.phase else{return false;};
        let result=match rx.try_recv(){Ok(r)=>r,Err(TryRecvError::Empty)=>return false,Err(TryRecvError::Disconnected)=>Err(Failure::Io)};
        self.phase=match result{Ok(r)=>{self.min_revision=r.revision;Phase::Observed(r)},Err(_)=>Phase::Unknown};true
    }
    pub(crate) fn lines(&self,c:&Config,l:Locale)->Vec<String>{
        let tr=|en,es|if l==Locale::Es{es}else{en};
        let mut rows=vec![format!("Codex · {}: {} · {}: {}",tr("Attempt","Intento"),c.attempt,tr("Account ID","ID de cuenta"),c.account),
            tr("Intent only: independent host confirmation is mandatory; no credentials or browser URLs here.",
               "Solo intención: confirmación independiente del host obligatoria; sin credenciales ni URLs del navegador.").into()];
        match &self.phase{
            Phase::Idle=>{},
            Phase::Observed(r)=>{
                rows.push(format!("{}: {} · r{}",tr("Observed phase","Fase observada"),phase_label(r.phase,l),r.revision));
                if r.pending!=0{rows.push(format!("{}: {} · {}",tr("Pending intent","Intención pendiente"),step_label(r.pending,l),tr("Awaiting independent host decision; may expire","Pendiente de decisión independiente del host; puede caducar")));}
                if r.published_epoch!=0{rows.push(format!("{}: {}",tr("Observed published epoch","Epoch publicado observado"),r.published_epoch));}
                if !r.allowed.is_empty(){rows.push(format!("{}: {}",tr("Allowed proposals","Propuestas permitidas"),r.allowed.iter().map(|s|step_label(*s,l)).collect::<Vec<_>>().join(", ")));}
            }
            Phase::Review(q)=>rows.push(format!("{}: {} · r{} · {}",if q.operation==wire::Operation::Withdraw as i32{tr("Review withdrawal","Revisar retirada")}else{tr("Review proposal","Revisar propuesta")},step_label(q.step,l),q.revision,tr("Not execution approval","No es autorización de ejecución"))),
            Phase::Running(_)=>rows.push(tr("Intent exchange in progress; poll for receipt.","Intercambio de intención en curso; consulta el recibo.").into()),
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
    #[test]fn auth_intents_require_exact_pin_review_and_fresh_receipt()->io::Result<()>{
        let dir=tempfile::tempdir()?;
        let (_,Some(c))=split_startup_args(vec!["fixtures".into(),"--provider-auth-ipc".into(),dir.path().as_os_str().to_owned(),"attempt".into(),"account".into()])?else{panic!("config")};
        let mut v=View::default();assert!(!v.propose(&c,3));
        let r=wire::Reply{version:wire::VERSION,sequence:1,code:wire::Code::Ok as i32,attempt:c.attempt.clone(),account:c.account.clone(),
            revision:2,phase:wire::Phase::Empty as i32,allowed:vec![wire::Step::StartLogin as i32],..Default::default()};
        v.phase=Phase::Observed(r.clone());v.sequence=1;v.min_revision=2;
        assert!(!v.propose(&c,4));assert!(v.propose(&c,3));assert!(!v.can_status());
        let Phase::Review(q)=&v.phase else{panic!("review")};
        let mut ack=wire::Reply{sequence:2,revision:3,pending:3,allowed:vec![],..r.clone()};
        assert!(correlate(&c,q,&ack,2).is_ok());ack.account="other".into();assert!(correlate(&c,q,&ack,2).is_err());
        ack.account=c.account.clone();ack.revision=2;assert!(correlate(&c,q,&ack,2).is_err());
        assert!(v.cancel());assert!(!v.can_propose(3));assert!(v.can_status());Ok(())
    }
}
