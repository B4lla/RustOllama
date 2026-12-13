//! Explicit local intent client, never a provider authentication authority.
use crate::{Locale,Text,catalog_capture::{self,Failure}};
use ai_ipc::provider_auth::{self as wire,Request,Reply,Operation,Phase,Code};
use std::{path::{Path,PathBuf},ffi::OsString,io,sync::atomic::AtomicBool};
pub(crate) fn split_args(mut args:Vec<OsString>)->io::Result<(Vec<OsString>,Option<PathBuf>)>{
    let positions:Vec<_>=args.iter().enumerate().filter_map(|(i,a)|(a=="--provider-auth-dir").then_some(i)).collect();
    if positions.is_empty(){return Ok((args,None));}
    let invalid=||io::Error::new(io::ErrorKind::InvalidInput,"--provider-auth-dir requires a final absolute instance directory");
    let i=positions[0];
    if positions.len()!=1||i==0||i.checked_add(2)!=Some(args.len()){return Err(invalid());}
    let tail=args.split_off(i);let path=PathBuf::from(&tail[1]);
    if !path.is_absolute(){return Err(invalid());}Ok((args,Some(path)))
}
pub(crate) fn status()->Request{Request{version:wire::VERSION,sequence:1,operation:Operation::Status as i32,..Default::default()}}
pub(crate) fn command(snapshot:&Reply,step:u8,withdraw:bool)->Option<Request>{
    wire::validate_reply(snapshot.sequence,snapshot).ok()?;
    if snapshot.code!=Code::Ok as i32{return None;}
    let step=i32::from(step);
    if if withdraw{snapshot.pending!=step||step==0}else{snapshot.pending!=0||!snapshot.allowed.contains(&step)}{return None;}
    Some(Request{version:wire::VERSION,sequence:1,operation:if withdraw{Operation::Withdraw}else{Operation::Propose} as i32,
        attempt:snapshot.attempt.clone(),revision:snapshot.revision,step})
}
pub(crate) fn run(dir:&Path,request:Request,cancel:&AtomicBool)->Result<Reply,Failure>{
    catalog_capture::check(cancel)?;
    let rt=tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_|Failure::Io)?;
    let reply=rt.block_on(ai_ipc::linux::provider_auth_request(dir,request)).map_err(|_|Failure::Io)?;
    catalog_capture::check(cancel)?;
    if reply.code!=Code::Ok as i32{return Err(Failure::Invalid);}Ok(reply)
}
pub(crate) const STEPS:[(&str,Text,u8);9]=[
    ("auth-initialize",Text::AuthInitialize,1),("auth-check",Text::AuthCheck,2),
    ("auth-start",Text::AuthStart,3),("auth-browser",Text::AuthBrowser,4),("auth-poll",Text::AuthProgress,5),
    ("auth-cancel",Text::AuthCancel,6),("auth-finish",Text::AuthFinish,7),("auth-publish",Text::AuthPublish,8),("auth-abort",Text::AuthAbort,9)];
fn tr(l:Locale,en:&'static str,es:&'static str)->&'static str{match l{Locale::En=>en,Locale::Es=>es}}
pub(crate) fn lines(r:&Reply,l:Locale)->Vec<String>{
    let phase=match Phase::try_from(r.phase).ok(){
        Some(Phase::Fresh)=>tr(l,"Waiting for initialization","Pendiente de inicialización"),
        Some(Phase::CheckingEmpty)=>tr(l,"Checking empty profile","Comprobando perfil vacío"),
        Some(Phase::Empty)=>tr(l,"Signed-out profile","Perfil sin sesión"),
        Some(Phase::Starting)=>tr(l,"Preparing login","Preparando inicio de sesión"),
        Some(Phase::BrowserReady)=>tr(l,"Browser confirmation required","Requiere confirmación para abrir navegador"),
        Some(Phase::AwaitingLogin)=>tr(l,"Waiting for human login","Esperando inicio de sesión humano"),
        Some(Phase::LoginSucceeded)=>tr(l,"Login event received; identity check required","Evento de login recibido; falta comprobar identidad"),
        Some(Phase::CheckingAccount)=>tr(l,"Checking identity","Comprobando identidad"),
        Some(Phase::Verified)=>tr(l,"Native receipt verified; registration pending","Recibo nativo verificado; registro pendiente"),
        Some(Phase::Cancelling)=>tr(l,"Cancellation pending","Cancelación pendiente"),
        Some(Phase::Reconcile)=>tr(l,"Outcome uncertain; reconcile with host","Resultado incierto; reconciliar con host"),
        Some(Phase::Activated)=>tr(l,"Native activation published; canonical account pending","Activación nativa publicada; cuenta canónica pendiente"),
        Some(Phase::Published)=>tr(l,"Canonical registration published","Registro canónico publicado"),
        Some(Phase::Aborted)=>tr(l,"Aborted; not proof of logout or release","Abortado; no prueba cierre de sesión ni liberación"),
        _=>tr(l,"Unknown","Desconocido"),
    };
    let mut rows=vec![format!("Codex · {} · {phase}",r.account),format!("{}: {}",tr(l,"Attempt revision","Revisión del intento"),r.revision)];
    if r.published_epoch>0{rows.push(format!("{}: {}",tr(l,"Registered epoch (not a live session grant)","Epoch registrado (no concede sesión activa)"),r.published_epoch));}
    if let Some((_,label,_))=STEPS.iter().find(|(_,_,s)|i32::from(*s)==r.pending){
        rows.push(format!("{}: {}",tr(l,"Awaiting independent host confirmation","Esperando confirmación independiente del host"),l.text(*label)));
    }
    rows.push(tr(l,"Requests are not approvals. Refresh status after an uncertain connection; never retry automatically.","Las solicitudes no son aprobaciones. Actualiza el estado si falla la conexión; no se reintenta automáticamente.").into());
    rows
}
#[cfg(test)]
mod tests{
    use super::*;
    use ai_ipc::provider_auth::Step;
    #[test]fn request_binds_exact_attempt_and_revision(){
        let mut r=Reply{version:wire::VERSION,sequence:1,code:Code::Ok as i32,attempt:"attempt".into(),
            account:"a".into(),revision:7,phase:Phase::BrowserReady as i32,allowed:vec![Step::OpenBrowser as i32],..Default::default()};
        let Some(q)=command(&r,4,false)else{panic!("missing request");};
        assert_eq!(q.attempt,"attempt");assert_eq!(q.revision,7);
        assert!(command(&r,3,false).is_none());
        r.allowed.clear();r.pending=4;r.revision=8;
        assert!(command(&r,4,false).is_none());assert!(command(&r,3,true).is_none());
        assert_eq!(command(&r,4,true).map(|q|q.revision),Some(8));
    }
}
