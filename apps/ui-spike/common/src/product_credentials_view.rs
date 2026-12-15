//! Read-only client for the retained product credentials daemon. No direct
//! database open, approval, activation or credential material.
use crate::{Locale,catalog_capture::{self,Failure}};
use ai_ipc::product_credentials::{self as wire,Request,Reply,Operation,State};
use std::{ffi::OsString,io,path::{Path,PathBuf},sync::atomic::AtomicBool};
pub(crate) fn split_args(mut args:Vec<OsString>)->io::Result<(Vec<OsString>,Option<PathBuf>)>{
    let positions:Vec<_>=args.iter().enumerate().filter_map(|(i,a)|(a=="--product-credentials-dir").then_some(i)).collect();
    if positions.is_empty(){return Ok((args,None));}
    let invalid=||io::Error::new(io::ErrorKind::InvalidInput,"--product-credentials-dir requires a final absolute instance directory");
    let i=positions[0];
    if positions.len()!=1||i==0||i.checked_add(2)!=Some(args.len()){return Err(invalid());}
    let tail=args.split_off(i);let path=PathBuf::from(&tail[1]);
    if !path.is_absolute(){return Err(invalid());}Ok((args,Some(path)))
}
pub(crate) fn first()->Request{
    Request{version:wire::VERSION,sequence:1,operation:Operation::CurrentAccounts as i32,..Default::default()}
}
pub(crate) fn next(page:&Reply)->Option<Request>{
    if page.version!=wire::VERSION||page.sequence==0
        ||!matches!(State::try_from(page.state),Ok(State::Suspended|State::Recovery|State::Ready))
        ||!page.more||page.accounts.len()!=wire::PAGE_LIMIT as usize{return None;}
    // Recheck the page structure before deriving a cursor, even when
    // called outside the transport's validated reply path.
    let origin=Request{sequence:page.sequence,..first()};
    wire::validate_reply(&origin,page).ok()?;
    let last=page.accounts.last()?;
    let request=Request{after_id:last.id.clone(),after_epoch:0,..first()};
    wire::validate_request(&request).ok()?;Some(request)
}
pub(crate) fn run(dir:&Path,request:Request,cancel:&AtomicBool)->Result<Reply,Failure>{
    catalog_capture::check(cancel)?;
    let rt=tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_|Failure::Io)?;
    let reply=rt.block_on(ai_ipc::linux::product_credentials_request(dir,request)).map_err(|_|Failure::Io)?;
    catalog_capture::check(cancel)?;
    if reply.state==State::Unavailable as i32{return Err(Failure::Invalid);}
    Ok(reply)
}
/// Native catalogue pages are independent of canonical account epochs.
pub(crate) fn read_claude_profiles(dir:&Path,after:&str,sequence:u64,cancel:&AtomicBool)
    ->Result<wire::ClaudeProfilePage,Failure>{
    catalog_capture::check(cancel)?;
    let rt=tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_|Failure::Io)?;
    let page=rt.block_on(ai_ipc::linux::product_claude_profiles_request(dir,after,sequence))
        .map_err(|_|Failure::Io)?;
    catalog_capture::check(cancel)?;
    Ok(page)
}
pub(crate) fn claude_profile_lines(page:&wire::ClaudeProfilePage,selected:Option<usize>,l:Locale)->Vec<String>{
    let mut rows=vec![tr(l,"Native Claude profiles (separate from registered accounts)",
        "Perfiles nativos de Claude (separados de las cuentas registradas)").into()];
    for (i,p) in page.profiles().iter().enumerate(){
        let status=if !p.paths_available{tr(l,"Paths unavailable","Rutas no disponibles")}
            else if !p.private_paths_ready{tr(l,"Private paths not verified","Rutas privadas sin verificar")}
            else{tr(l,"Private path checks passed","Comprobación de rutas privadas superada")};
        let prefix=if selected==Some(i){"• "}else{""};
        rows.push(format!("{prefix}{} · {status}",p.profile_id));
    }
    if page.profiles().is_empty(){rows.push(tr(l,"No profiles on this page","No hay perfiles en esta página").into());}
    if page.next_after().is_some(){rows.push(tr(l,"More native profiles available; Next loads a live page.",
        "Hay más perfiles nativos; Siguiente consulta otra página.").into());}
    rows.push(tr(l,"A profile is not a login, registered account, isolation or launch permission. Read returns to registered accounts.",
        "Un perfil no acredita login, cuenta registrada, aislamiento ni permiso de lanzamiento. Leer vuelve a las cuentas registradas.").into());
    rows
}
/// Reuse the existing local read worker and its cancellation contract.
pub(crate) fn read_claude_diagnostic(dir:&Path,profile:&str,sequence:u64,cancel:&AtomicBool)
    ->Result<wire::ClaudeDiagnosticSnapshot,Failure>{
    catalog_capture::check(cancel)?;
    let rt=tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_|Failure::Io)?;
    let sample=rt.block_on(ai_ipc::linux::product_claude_diagnostic_request(dir,profile,sequence))
        .map_err(|_|Failure::Io)?;
    catalog_capture::check(cancel)?;
    if sample.current(profile).is_none(){return Err(Failure::Invalid);}
    Ok(sample)
}
pub(crate) fn claude_diagnostic_lines(sample:&wire::ClaudeDiagnosticSnapshot,profile:&str,l:Locale)->Vec<String>{
    let Some(report)=sample.current(profile)else{
        return vec![tr(l,"Native Claude diagnostic expired; read a newly published sample.",
            "Diagnóstico nativo de Claude caducado; consulta una nueva muestra publicada.").into()];
    };
    let login=match report.login.as_str(){
        "signed_out"=>tr(l,"Reported signed out","Sesión cerrada según CLI"),
        "reported_claude_ai"=>tr(l,"Reported Claude.ai session","Sesión Claude.ai según CLI"),
        "other_method"=>tr(l,"Other authentication method","Otro método de autenticación"),
        _=>tr(l,"Unknown","Desconocido"),
    };
    vec![
        format!("{}: {}",tr(l,"Native profile diagnostic (temporary sample)","Diagnóstico de perfil nativo (muestra temporal)"),report.profile_id),
        format!("{}: {login}",tr(l,"Reported login","Inicio de sesión informado")),
        format!("{}: {}",tr(l,"Reported plan","Plan informado"),report.plan),
        tr(l,"Native CLI claim only; not verified identity, registered account authorization, usage or dispatch permission.",
            "Solo declaración de la CLI nativa; no verifica identidad, autorización de la cuenta registrada, consumo ni permiso de ejecución.").into(),
    ]
}
fn tr(l:Locale,en:&'static str,es:&'static str)->&'static str{match l{Locale::En=>en,Locale::Es=>es}}
pub(crate) fn lines(page:&Reply,selected:Option<usize>,l:Locale)->Vec<String>{
    let state=match State::try_from(page.state).ok(){
        Some(State::Suspended)=>tr(l,"Suspended","Suspendido"),
        Some(State::Recovery)=>tr(l,"Recovery required","Requiere recuperación"),
        Some(State::Ready)=>tr(l,"Enabled; native login unverified","Habilitado; login nativo sin verificar"),
        _=>tr(l,"Unavailable","No disponible"),
    };
    let mut rows=vec![format!("{}: {state}",tr(l,"Credential service","Servicio de credenciales")),
        format!("{}: {}",tr(l,"Current account IDs on this page","IDs de cuentas vigentes en esta página"),page.accounts.len())];
    for a in &page.accounts{
        let status=if a.revoked_ms.is_some(){tr(l,"Revoked","Revocada")}else{tr(l,"Registered; native login unverified","Registrada; login nativo sin verificar")};
        rows.push(format!("{} / {} · {} · {} · {status}",a.id,a.epoch,a.provider,a.billing));
    }
    if let Some(a)=selected.and_then(|i|page.accounts.get(i)){
        rows.push(format!("{}: {} / {} · {}",tr(l,"Selected account (inspection only)","Cuenta seleccionada (solo inspección)"),a.id,a.epoch,a.provider));
        rows.push(format!("{}: {}",tr(l,"Registered at Unix ms","Registrada en Unix ms"),a.bound_ms));
        if let Some(at)=a.revoked_ms{rows.push(format!("{}: {at}",tr(l,"Revoked at Unix ms","Revocada en Unix ms")));}
    }
    if page.more{rows.push(tr(l,"More account records available; Next loads the next page.","Hay más registros; Siguiente carga la próxima página.").into());}
    rows.push(tr(l,"Read restarts at the first page. Pages are independent live reads, not a frozen snapshot.",
        "Leer vuelve a la primera página. Las páginas son lecturas vivas independientes, no una captura fija.").into());
    rows.push(tr(l,"Metadata only. No account activation, provider login, usage or dispatch permission.",
        "Solo metadatos. Sin activación, login de proveedor, uso ni permiso de ejecución.").into());
    rows
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn next_page_uses_last_id_without_historical_epochs(){
        let mut page=Reply{version:wire::VERSION,sequence:1,state:State::Suspended as i32,more:true,..Default::default()};
        for i in 1..=wire::PAGE_LIMIT{page.accounts.push(wire::Account{id:format!("account-{i}"),epoch:u64::from(i),provider:"codex".into(),billing:"subscription".into(),bound_ms:1,revoked_ms:None});}
        let Some(q)=next(&page)else{panic!("missing next page");};
        assert_eq!(q.after_id,format!("account-{}",wire::PAGE_LIMIT));assert_eq!(q.after_epoch,0);
        let old=page.accounts[1].clone();page.accounts[1].id=page.accounts[0].id.clone();assert!(next(&page).is_none());page.accounts[1]=old;
        page.accounts.swap(0,1);assert!(next(&page).is_none());
        page.accounts.swap(0,1);
        page.accounts[0].billing="unknown".into();assert!(next(&page).is_none());
        page.accounts[0].billing="subscription".into();
        page.state=State::Unavailable as i32;assert!(next(&page).is_none());
        page.state=State::Recovery as i32;assert!(next(&page).is_some());
        page.version=wire::VERSION+1;assert!(next(&page).is_none());
        page.version=wire::VERSION;page.sequence=0;assert!(next(&page).is_none());
        page.sequence=1;page.more=false;assert!(next(&page).is_none());
    }
}
