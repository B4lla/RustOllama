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
    Request{version:wire::VERSION,sequence:1,operation:Operation::Accounts as i32,..Default::default()}
}
pub(crate) fn status()->Request{
    Request{operation:Operation::Status as i32,..first()}
}
// A page remembers only validated request cursors, not stale account data.
// Navigation always performs a fresh read of the exact cursor.
const MAX_PREVIOUS:usize=64;
pub(crate) struct Snapshot{request:Request,reply:Reply,previous:Vec<Request>}
impl Snapshot{
    pub(crate) fn new(request:Request,reply:Reply,previous:Vec<Request>)->Option<Self>{
        wire::validate_reply(&request,&reply).ok()?;
        if previous.len()>MAX_PREVIOUS||reply.state==State::Unavailable as i32{return None;}
        if previous.iter().any(|q|!matches!(wire::validate_request(q),Ok(Operation::Accounts))){return None;}
        if request.operation==Operation::Status as i32&&!previous.is_empty(){return None;}
        Some(Self{request,reply,previous})
    }
    pub(crate) fn count(&self)->usize{self.reply.accounts.len()}
    pub(crate) fn contains_published(&self,account:&str,epoch:u64)->bool{
        self.request.operation==Operation::Accounts as i32&&self.reply.accounts.iter().any(|r|
            r.id==account&&r.epoch==epoch&&r.provider=="codex"&&r.billing=="subscription"&&r.revoked_ms.is_none())
    }
    pub(crate) fn navigation_row(&self,index:usize)->Option<&wire::Account>{
        if self.request.operation!=Operation::Accounts as i32||self.reply.state!=State::Ready as i32{return None;}
        self.reply.accounts.get(index).filter(|r|r.revoked_ms.is_none()&&r.billing=="subscription")
    }
    pub(crate) fn refresh(&self)->(Request,Vec<Request>){(self.request.clone(),self.previous.clone())}
    pub(crate) fn next_page(&self)->Option<(Request,Vec<Request>)>{
        if self.request.operation!=Operation::Accounts as i32||self.previous.len()>=MAX_PREVIOUS{return None;}
        let request=next(&self.reply)?;
        let mut previous=self.previous.clone();previous.push(self.request.clone());
        Some((request,previous))
    }
    pub(crate) fn previous_page(&self)->Option<(Request,Vec<Request>)>{
        let mut previous=self.previous.clone();let request=previous.pop()?;Some((request,previous))
    }
    pub(crate) fn lines(&self,selected:Option<usize>,l:Locale)->Vec<String>{
        if self.request.operation==Operation::Status as i32{
            let state=match State::try_from(self.reply.state).ok(){Some(State::Ready)=>tr(l,"Ready (metadata only)","Disponible (solo metadatos)"),Some(State::Suspended)=>tr(l,"Suspended","Suspendido"),_=>tr(l,"Recovery required","Requiere recuperación")};
            return vec![format!("{}: {state}",tr(l,"Credential service","Servicio de credenciales")),
                tr(l,"Status only. Account inventory has not been queried.","Solo estado. No se ha consultado el inventario de cuentas.").into(),
                tr(l,"No account activation, provider login or dispatch permission.","Sin activación, login de proveedor ni permiso de ejecución.").into()];
        }
        let mut rows=lines(&self.reply,selected,l);
        rows.insert(1,format!("{}: {}",tr(l,"Page","Página"),self.previous.len()+1));
        if self.previous.len()==MAX_PREVIOUS&&self.reply.more{
            rows.push(tr(l,"Navigation limit reached; restart at the first page.","Límite de navegación alcanzado; vuelve a la primera página.").into());
        }
        rows
    }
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
    let request=Request{after_id:last.id.clone(),after_epoch:last.epoch,..first()};
    wire::validate_request(&request).ok()?;Some(request)
}
pub(crate) fn run(dir:&Path,request:Request,previous:Vec<Request>,cancel:&AtomicBool)->Result<Snapshot,Failure>{
    catalog_capture::check(cancel)?;
    let rt=tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_|Failure::Io)?;
    let reply=rt.block_on(ai_ipc::linux::product_credentials_request(dir,request.clone())).map_err(|_|Failure::Io)?;
    catalog_capture::check(cancel)?;
    if reply.state==State::Unavailable as i32{return Err(Failure::Invalid);}
    Snapshot::new(request,reply,previous).ok_or(Failure::Invalid)
}
fn tr(l:Locale,en:&'static str,es:&'static str)->&'static str{match l{Locale::En=>en,Locale::Es=>es}}
pub(crate) fn lines(page:&Reply,selected:Option<usize>,l:Locale)->Vec<String>{
    let state=match State::try_from(page.state).ok(){
        Some(State::Ready)=>tr(l,"Ready (metadata only)","Disponible (solo metadatos)"),
        Some(State::Suspended)=>tr(l,"Suspended","Suspendido"),
        Some(State::Recovery)=>tr(l,"Recovery required","Requiere recuperación"),
        _=>tr(l,"Unavailable","No disponible"),
    };
    let mut rows=vec![format!("{}: {state}",tr(l,"Credential service","Servicio de credenciales")),
        format!("{}: {}",tr(l,"Accounts on this page","Cuentas en esta página"),page.accounts.len())];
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
    #[test]fn status_is_distinct_from_empty_inventory_and_cursors_are_fresh(){
        let reply=Reply{version:wire::VERSION,sequence:1,state:State::Recovery as i32,..Default::default()};
        let s=Snapshot::new(status(),reply.clone(),vec![]).unwrap();
        assert_eq!(s.count(),0);assert!(s.next_page().is_none());assert!(s.previous_page().is_none());
        assert!(s.lines(None,Locale::En).iter().any(|r|r.contains("has not been queried")));
        assert!(Snapshot::new(status(),reply.clone(),vec![first()]).is_none());
        let mut page=reply.clone();page.more=true;
        for i in 1..=wire::PAGE_LIMIT{page.accounts.push(wire::Account{id:"codex".into(),epoch:u64::from(i),provider:"codex".into(),billing:"subscription".into(),bound_ms:1,revoked_ms:None});}
        let first_page=Snapshot::new(first(),page.clone(),vec![]).unwrap();
        let (q,trail)=first_page.next_page().unwrap();
        assert!(Snapshot::new(q.clone(),page,trail.clone()).is_none());
        let second_page=Snapshot::new(q.clone(),reply,trail).unwrap();
        let (refresh,history)=second_page.refresh();assert_eq!(refresh,q);assert_eq!(history.len(),1);
        let (back,history)=second_page.previous_page().unwrap();assert_eq!(back,first());assert!(history.is_empty());
    }
    #[test]fn publication_match_does_not_infer_login_or_match_old_epoch(){
        let mut r=Reply{version:wire::VERSION,sequence:1,state:State::Suspended as i32,accounts:vec![
            wire::Account{id:"account".into(),epoch:2,provider:"codex".into(),billing:"subscription".into(),bound_ms:1,revoked_ms:None}],..Default::default()};
        let snapshot=Snapshot::new(first(),r.clone(),vec![]).unwrap();
        assert!(snapshot.contains_published("account",2));assert!(!snapshot.contains_published("account",1));
        assert!(snapshot.navigation_row(0).is_none());
        r.accounts[0].revoked_ms=Some(2);assert!(!Snapshot::new(first(),r,vec![]).unwrap().contains_published("account",2));
    }
    #[test]fn navigation_requires_ready_nonrevoked_subscription(){
        let mut reply=Reply{version:wire::VERSION,sequence:1,state:State::Ready as i32,
            accounts:vec![wire::Account{id:"a".into(),epoch:1,provider:"codex".into(),billing:"subscription".into(),bound_ms:1,revoked_ms:None}],..Default::default()};
        assert!(Snapshot::new(first(),reply.clone(),vec![]).unwrap().navigation_row(0).is_some());
        reply.state=State::Suspended as i32;
        assert!(Snapshot::new(first(),reply.clone(),vec![]).unwrap().navigation_row(0).is_none());
        reply.state=State::Recovery as i32;
        assert!(Snapshot::new(first(),reply.clone(),vec![]).unwrap().navigation_row(0).is_none());
        reply.state=State::Ready as i32;reply.accounts[0].revoked_ms=Some(2);
        assert!(Snapshot::new(first(),reply.clone(),vec![]).unwrap().navigation_row(0).is_none());
        reply.accounts[0].revoked_ms=None;reply.accounts[0].billing="api".into();
        assert!(Snapshot::new(first(),reply,vec![]).unwrap().navigation_row(0).is_none());
    }
    #[test]fn next_page_uses_last_exact_epoch(){
        let mut page=Reply{version:wire::VERSION,sequence:1,state:State::Suspended as i32,more:true,..Default::default()};
        for i in 1..=wire::PAGE_LIMIT{page.accounts.push(wire::Account{id:"codex".into(),epoch:u64::from(i),provider:"codex".into(),billing:"subscription".into(),bound_ms:1,revoked_ms:None});}
        let Some(q)=next(&page)else{panic!("missing next page");};
        assert_eq!(q.after_id,"codex");assert_eq!(q.after_epoch,u64::from(wire::PAGE_LIMIT));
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
