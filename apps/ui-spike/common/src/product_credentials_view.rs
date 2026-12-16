//! Read-only client for the retained product credentials daemon. No direct
//! database open, approval, activation or credential material.
use crate::{Locale,catalog_capture::{self,Failure}};
use ai_ipc::product_credentials::{self as wire,Request,Reply,Operation,State};
use std::{ffi::OsString,io,path::{Path,PathBuf},sync::atomic::AtomicBool};
#[cfg(target_os="linux")]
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
/// Derive an exact lookup only from a structurally valid captured page.
pub(crate) fn exact(page:&Reply,selected:usize)->Option<Request>{
    if !matches!(State::try_from(page.state),Ok(State::Suspended|State::Recovery|State::Ready)){return None;}
    let origin=Request{sequence:page.sequence,..first()};
    wire::validate_reply(&origin,page).ok()?;
    let account=page.accounts.get(selected)?;
    let request=Request{operation:Operation::Account as i32,after_id:account.id.clone(),
        after_epoch:account.epoch,..first()};
    wire::validate_request(&request).ok()?;Some(request)
}
pub(crate) fn exact_lines(page:&Reply,id:&str,epoch:u64,l:Locale)->Vec<String>{
    let mut rows=vec![format!("{}: {id} / {epoch}",tr(l,"Refreshed exact account","Cuenta exacta actualizada"))];
    if page.accounts.is_empty(){
        rows.push(tr(l,"Account record no longer found. Refresh the inventory.",
            "Registro de cuenta no encontrado. Actualiza el inventario.").into());
    }else{
        rows.extend(lines(page,Some(0),l));
    }
    rows.push(tr(l,"This lookup does not activate the account. Refresh returns to the inventory.",
        "Esta consulta no activa la cuenta. Actualizar vuelve al inventario.").into());
    rows
}
#[cfg(target_os="linux")]
pub(crate) fn run(dir:&Path,request:Request,cancel:&AtomicBool)->Result<Reply,Failure>{
    catalog_capture::check(cancel)?;
    let rt=tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_|Failure::Io)?;
    let reply=rt.block_on(ai_ipc::linux::product_credentials_request(dir,request)).map_err(|_|Failure::Io)?;
    catalog_capture::check(cancel)?;
    if reply.state==State::Unavailable as i32{return Err(Failure::Invalid);}
    Ok(reply)
}
fn tr(l:Locale,en:&'static str,es:&'static str)->&'static str{match l{Locale::En=>en,Locale::Es=>es}}
pub(crate) fn lines(page:&Reply,selected:Option<usize>,l:Locale)->Vec<String>{
    let state=match State::try_from(page.state).ok(){
        Some(State::Suspended)=>tr(l,"Suspended","Suspendido"),
        Some(State::Ready)=>tr(l,"Broker ready; provider login unverified","Broker disponible; login de proveedor sin verificar"),
        Some(State::Recovery)=>tr(l,"Recovery required","Requiere recuperación"),
        _=>tr(l,"Unavailable","No disponible"),
    };
    let mut rows=vec![format!("{}: {state}",tr(l,"Credential service","Servicio de credenciales")),
        format!("{}: {}",tr(l,"Account IDs on this page","IDs de cuentas en esta página"),page.accounts.len())];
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
    #[test]fn exact_lookup_uses_selected_epoch_and_rejects_invalid_page(){
        let mut page=Reply{version:wire::VERSION,sequence:1,state:State::Suspended as i32,..Default::default()};
        for i in 1..=2{page.accounts.push(wire::Account{id:format!("codex-{i}"),epoch:i,provider:"codex".into(),billing:"subscription".into(),bound_ms:1,revoked_ms:None});}
        let q=exact(&page,1).expect("exact account");
        assert_eq!(q.operation,Operation::Account as i32);
        assert_eq!(q.after_id,"codex-2");assert_eq!(q.after_epoch,2);
        page.accounts[1].id="codex-1".into();
        assert!(exact(&page,1).is_none());
        page.accounts[1].id="codex-2".into();
        assert!(exact(&page,2).is_none());
        page.accounts.swap(0,1);assert!(exact(&page,0).is_none());
        page.accounts.clear();
        let rows=exact_lines(&page,"codex",2,Locale::En);
        assert!(rows.iter().any(|r|r.contains("no longer found")));
    }
    #[test]fn next_page_uses_last_current_id(){
        let mut page=Reply{version:wire::VERSION,sequence:1,state:State::Suspended as i32,more:true,..Default::default()};
        for i in 1..=wire::PAGE_LIMIT{page.accounts.push(wire::Account{id:format!("codex-{i:03}"),epoch:u64::from(i),provider:"codex".into(),billing:"subscription".into(),bound_ms:1,revoked_ms:None});}
        let Some(q)=next(&page)else{panic!("missing next page");};
        assert_eq!(q.after_id,format!("codex-{:03}",wire::PAGE_LIMIT));assert_eq!(q.after_epoch,0);
        let old=page.accounts[1].id.clone();
        page.accounts[1].id=page.accounts[0].id.clone();
        assert!(next(&page).is_none());
        page.accounts[1].id=old;
        page.accounts.swap(0,1);assert!(next(&page).is_none());
        page.accounts.swap(0,1);
        page.accounts[0].billing="unknown".into();assert!(next(&page).is_none());
        page.accounts[0].billing="subscription".into();
        page.state=State::Unavailable as i32;assert!(next(&page).is_none());
        page.state=State::Recovery as i32;assert!(next(&page).is_some());
        page.state=State::Ready as i32;assert!(next(&page).is_some());assert!(exact(&page,0).is_some());
        page.version=wire::VERSION+1;assert!(next(&page).is_none());
        page.version=wire::VERSION;page.sequence=0;assert!(next(&page).is_none());
        page.sequence=1;page.more=false;assert!(next(&page).is_none());
    }
}
