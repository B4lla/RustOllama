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
/// Explicit profile, not a registered account ID inferred from inventory.
pub(crate) fn split_diagnostic_profile(mut args:Vec<OsString>)->io::Result<(Vec<OsString>,Option<String>)>{
    let positions:Vec<_>=args.iter().enumerate().filter_map(|(i,a)|(a=="--claude-diagnostic-profile").then_some(i)).collect();
    if positions.is_empty(){return Ok((args,None));}
    let invalid=||io::Error::new(io::ErrorKind::InvalidInput,"--claude-diagnostic-profile requires a final explicit profile ID after --product-credentials-dir DIR");
    let i=positions[0];if i==0||positions.len()!=1||i.checked_add(2)!=Some(args.len()){return Err(invalid());}
    let tail=args.split_off(i);
    let id=tail[1].to_str().ok_or_else(invalid)?;
    if ai_domain::JobId::parse(id).is_err(){return Err(invalid());}
    Ok((args,Some(id.to_owned())))
}
pub(crate) struct DiagnosticReview{profile:String,sample:Option<wire::ClaudeDiagnosticSnapshot>}
impl DiagnosticReview{
    pub(crate) fn profile(&self)->&str{&self.profile}
    pub(crate) fn current(&self)->bool{self.sample.as_ref().and_then(|s|s.current(&self.profile)).is_some()}
    pub(crate) fn remaining(&self)->Option<std::time::Duration>{self.sample.as_ref().map(|s|s.remaining())}
    pub(crate) fn expire(&mut self)->bool{
        if self.remaining().is_some_and(|d|d.is_zero()){self.sample=None;true}else{false}
    }
    pub(crate) fn lines(&self,l:Locale)->Vec<String>{
        let mut rows=vec![format!("{}: {}",tr(l,"Explicit Claude native profile","Perfil nativo Claude explícito"),self.profile)];
        if let Some(d)=self.sample.as_ref().and_then(|s|s.current(&self.profile)){
            let login=match d.login.as_str(){
                "signed_out"=>tr(l,"Reported signed out","Sesión cerrada según CLI"),
                "reported_claude_ai"=>tr(l,"Reported Claude.ai login","Login Claude.ai declarado por CLI"),
                "other_method"=>tr(l,"Other authentication method","Otro método de autenticación"),
                _=>tr(l,"Unknown","Desconocido"),
            };
            rows.push(format!("{}: {login}",tr(l,"Native diagnostic","Diagnóstico nativo")));
            rows.push(format!("{}: {}",tr(l,"Reported plan","Plan declarado"),d.plan));
            rows.push(format!("{}: {} · {}: {}",tr(l,"Identity field present","Campo identidad presente"),if d.identity_present{tr(l,"yes","sí")}else{tr(l,"no","no")},
                tr(l,"Expiry field present","Campo caducidad presente"),if d.expiry_present{tr(l,"yes","sí")}else{tr(l,"no","no")}));
        }else{rows.push(tr(l,"Diagnostic expired; no current login observation","Diagnóstico caducado; sin observación vigente de login").into());}
        rows.push(tr(l,"Redacted CLI claim only; not verified identity, entitlement, registered account or dispatch permission.",
            "Solo declaración redactada de CLI; no acredita identidad, suscripción, cuenta registrada ni permiso de ejecución.").into());
        rows
    }
}
pub(crate) fn run_diagnostic(dir:&Path,profile:String,cancel:&AtomicBool)->Result<DiagnosticReview,Failure>{
    catalog_capture::check(cancel)?;
    let rt=tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_|Failure::Io)?;
    let sample=rt.block_on(ai_ipc::linux::product_claude_diagnostic_request(dir,&profile,1)).map_err(|_|Failure::Io)?;
    catalog_capture::check(cancel)?;
    Ok(DiagnosticReview{profile,sample:Some(sample)})
}
/// Independent native catalogue, with bounded reverse navigation of live pages.
pub(crate) struct NativeProfiles{
    after:String,previous:Vec<String>,page:wire::ClaudeProfilePage,
}
impl NativeProfiles{
    pub(crate) fn count(&self)->usize{self.page.profiles().len()}
    pub(crate) fn diagnostic_profile(&self,index:usize)->Option<&str>{
        let row=self.page.profiles().get(index)?;
        row.private_paths_ready.then_some(row.profile_id.as_str())
    }
    pub(crate) fn refresh(&self)->(String,Vec<String>){(self.after.clone(),self.previous.clone())}
    pub(crate) fn next_page(&self)->Option<(String,Vec<String>)>{
        if self.previous.len()>=64{return None;}
        let after=self.page.next_after()?.to_owned();
        let mut previous=self.previous.clone();previous.push(self.after.clone());Some((after,previous))
    }
    pub(crate) fn previous_page(&self)->Option<(String,Vec<String>)>{
        let mut previous=self.previous.clone();let after=previous.pop()?;Some((after,previous))
    }
    pub(crate) fn lines(&self,selected:Option<usize>,l:Locale)->Vec<String>{
        let mut rows=vec![format!("{} · {} {}",tr(l,"Native Claude profiles (separate from registered accounts)","Perfiles nativos de Claude (separados de las cuentas registradas)"),
            tr(l,"Page","Página"),self.previous.len()+1)];
        for(i,row)in self.page.profiles().iter().enumerate(){
            let status=if !row.paths_available{tr(l,"Paths unavailable","Rutas no disponibles")}
                else if !row.private_paths_ready{tr(l,"Private paths not verified","Rutas privadas sin verificar")}
                else{tr(l,"Private path checks passed","Comprobación de rutas privadas superada")};
            let prefix=if selected==Some(i){"• "}else{""};
            rows.push(format!("{prefix}{} · {status}",row.profile_id));
        }
        if self.count()==0{rows.push(tr(l,"No profiles on this page","No hay perfiles en esta página").into());}
        if self.page.next_after().is_some()&&self.previous.len()>=64{rows.push(tr(l,"Page navigation limit reached; restart catalogue","Límite de navegación alcanzado; vuelve a consultar el catálogo").into());}
        rows.push(tr(l,"Live metadata only; not login, registered account, isolation or dispatch permission. Read returns to accounts.",
            "Solo metadatos en vivo; no acreditan login, cuenta registrada, aislamiento ni permiso de ejecución. Leer vuelve a cuentas.").into());
        rows
    }
}
pub(crate) fn read_claude_profiles(dir:&Path,after:String,previous:Vec<String>,cancel:&AtomicBool)->Result<NativeProfiles,Failure>{
    catalog_capture::check(cancel)?;
    if previous.len()>64{return Err(Failure::Invalid);}
    let rt=tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_|Failure::Io)?;
    let page=rt.block_on(ai_ipc::linux::product_claude_profiles_request(dir,&after,1)).map_err(|_|Failure::Io)?;
    catalog_capture::check(cancel)?;
    Ok(NativeProfiles{after,previous,page})
}
pub(crate) fn first()->Request{
    Request{version:wire::VERSION,sequence:1,operation:Operation::Accounts as i32,..Default::default()}
}
pub(crate) fn current()->Request{
    Request{operation:Operation::CurrentAccounts as i32,..first()}
}
pub(crate) fn exact(account:&str,epoch:u64)->Option<Request>{
    let request=Request{operation:Operation::Account as i32,after_id:account.into(),after_epoch:epoch,..first()};
    wire::validate_request(&request).ok()?;Some(request)
}
fn paged(op:i32)->bool{matches!(Operation::try_from(op),Ok(Operation::Accounts|Operation::CurrentAccounts))}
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
        if matches!(Operation::try_from(request.operation),Ok(Operation::ClaudeDiagnostic|Operation::ClaudeProfiles))||previous.len()>MAX_PREVIOUS||reply.state==State::Unavailable as i32{return None;}
        if previous.iter().any(|q|wire::validate_request(q).is_err()||!paged(q.operation)){return None;}
        if paged(request.operation)&&previous.iter().any(|q|q.operation!=request.operation){return None;}
        if request.operation==Operation::Status as i32&&!previous.is_empty(){return None;}
        if request.operation==Operation::Account as i32&&previous.iter().any(|q|q.operation!=previous[0].operation){return None;}
        Some(Self{request,reply,previous})
    }
    pub(crate) fn count(&self)->usize{self.reply.accounts.len()}
    /// Local profile ID match only, never proof of a registered epoch.
    pub(crate) fn diagnostic_profile(&self,index:usize)->Option<&str>{
        if self.reply.state!=State::Suspended as i32{return None;}
        let row=self.reply.accounts.get(index)?;
        (row.provider=="claude"&&row.billing=="subscription"&&row.revoked_ms.is_none()).then_some(row.id.as_str())
    }
    pub(crate) fn revocation_profile(&self,index:usize,reconcile:bool)->Option<&str>{
        if self.reply.state!=State::Suspended as i32{return None;}
        let row=self.reply.accounts.get(index)?;
        (row.provider=="claude"&&row.billing=="subscription"&&row.epoch==1&&row.revoked_ms.is_some()==reconcile).then_some(row.id.as_str())
    }
    pub(crate) fn contains_published(&self,account:&str,epoch:u64)->bool{
        self.request.operation!=Operation::Status as i32&&self.reply.accounts.iter().any(|r|
            r.id==account&&r.epoch==epoch&&r.provider=="codex"&&r.billing=="subscription"&&r.revoked_ms.is_none())
    }
    pub(crate) fn navigation_row(&self,index:usize)->Option<&wire::Account>{
        if self.request.operation==Operation::Status as i32||self.reply.state!=State::Ready as i32{return None;}
        self.reply.accounts.get(index).filter(|r|r.revoked_ms.is_none()&&r.billing=="subscription")
    }
    pub(crate) fn refresh(&self)->(Request,Vec<Request>){(self.request.clone(),self.previous.clone())}
    pub(crate) fn next_page(&self)->Option<(Request,Vec<Request>)>{
        if !paged(self.request.operation)||self.previous.len()>=MAX_PREVIOUS{return None;}
        let request=next_for(&self.request,&self.reply)?;
        let mut previous=self.previous.clone();previous.push(self.request.clone());
        Some((request,previous))
    }
    pub(crate) fn exact_selected(&self,index:usize)->Option<(Request,Vec<Request>)>{
        if !paged(self.request.operation)||self.previous.len()>=MAX_PREVIOUS{return None;}
        let row=self.reply.accounts.get(index)?;
        let request=exact(&row.id,row.epoch)?;
        let mut previous=self.previous.clone();previous.push(self.request.clone());
        Some((request,previous))
    }
    pub(crate) fn exact_publication(&self,account:&str,epoch:u64)->bool{
        self.request.operation==Operation::Account as i32&&self.request.after_id==account&&self.request.after_epoch==epoch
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
        if self.request.operation==Operation::Account as i32{
            rows.insert(1,format!("{}: {} / {}",tr(l,"Exact account lookup","Consulta exacta de cuenta"),self.request.after_id,self.request.after_epoch));
            if self.reply.accounts.is_empty(){rows.insert(2,tr(l,"No matching account record returned","No se ha devuelto un registro de cuenta coincidente").into());}
            return rows;
        }
        let mode=if self.request.operation==Operation::CurrentAccounts as i32{tr(l,"Latest epoch per account","Última época por cuenta")}else{tr(l,"Historical account records","Registros históricos de cuentas")};
        rows.insert(1,format!("{mode} · {}: {}",tr(l,"Page","Página"),self.previous.len()+1));
        if self.previous.len()==MAX_PREVIOUS&&self.reply.more{
            rows.push(tr(l,"Navigation limit reached; restart at the first page.","Límite de navegación alcanzado; vuelve a la primera página.").into());
        }
        rows
    }
}
#[cfg(test)]
pub(crate) fn next(page:&Reply)->Option<Request>{
    next_for(&Request{sequence:page.sequence,..first()},page)
}
fn next_for(origin:&Request,page:&Reply)->Option<Request>{
    if !paged(origin.operation)||!matches!(State::try_from(page.state),Ok(State::Suspended|State::Recovery|State::Ready))
        ||!page.more||page.accounts.len()!=wire::PAGE_LIMIT as usize{return None;}
    wire::validate_reply(origin,page).ok()?;
    let last=page.accounts.last()?;
    let request=Request{operation:origin.operation,after_id:last.id.clone(),
        after_epoch:if origin.operation==Operation::CurrentAccounts as i32{0}else{last.epoch},..first()};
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
    #[test]fn native_profiles_keep_separate_cursors_and_reject_unready_selection(){
        let q=Request{version:wire::VERSION,sequence:1,operation:Operation::ClaudeProfiles as i32,..Default::default()};
        let mut r=Reply{version:wire::VERSION,sequence:1,state:State::Suspended as i32,more:true,..Default::default()};
        for i in 1..=wire::PAGE_LIMIT{r.claude_profiles.push(wire::ClaudeProfile{
            profile_id:format!("p-{i}"),paths_available:true,private_paths_ready:i==2});}
        assert!(Snapshot::new(q.clone(),r.clone(),vec![]).is_none());
        let page=wire::ClaudeProfilePage::from_reply(&q,r).unwrap();
        let native=NativeProfiles{after:String::new(),previous:vec![],page};
        assert_eq!(native.count(),8);assert!(native.diagnostic_profile(0).is_none());
        assert_eq!(native.diagnostic_profile(1),Some("p-2"));assert!(native.previous_page().is_none());
        let(after,previous)=native.next_page().unwrap();assert_eq!(after,"p-8");assert_eq!(previous,vec![String::new()]);
        let q=Request{after_id:after.clone(),..q};
        let r=Reply{version:wire::VERSION,sequence:1,state:State::Suspended as i32,..Default::default()};
        let second=NativeProfiles{after,previous,page:wire::ClaudeProfilePage::from_reply(&q,r).unwrap()};
        assert_eq!(second.previous_page(),Some((String::new(),vec![])));assert!(second.next_page().is_none());
    }
    #[test]fn local_revocation_requires_exact_suspended_claude_epoch_and_state(){
        let mut r=Reply{version:wire::VERSION,sequence:1,state:State::Suspended as i32,accounts:vec![wire::Account{
            id:"a".into(),epoch:1,provider:"claude".into(),billing:"subscription".into(),bound_ms:1,revoked_ms:None}],..Default::default()};
        let p=Snapshot::new(first(),r.clone(),vec![]).unwrap();
        assert_eq!(p.revocation_profile(0,false),Some("a"));assert!(p.revocation_profile(0,true).is_none());
        r.accounts[0].revoked_ms=Some(2);let p=Snapshot::new(first(),r.clone(),vec![]).unwrap();
        assert_eq!(p.revocation_profile(0,true),Some("a"));assert!(p.revocation_profile(0,false).is_none());
        r.accounts[0].epoch=2;assert!(Snapshot::new(first(),r.clone(),vec![]).unwrap().revocation_profile(0,true).is_none());
        r.accounts[0].epoch=1;r.accounts[0].provider="codex".into();
        assert!(Snapshot::new(first(),r.clone(),vec![]).unwrap().revocation_profile(0,true).is_none());
        r.accounts[0].provider="claude".into();r.state=State::Ready as i32;
        assert!(Snapshot::new(first(),r,vec![]).unwrap().revocation_profile(0,true).is_none());
    }
    #[test]fn diagnostic_selection_requires_suspended_nonrevoked_claude_subscription(){
        let mut r=Reply{version:wire::VERSION,sequence:1,state:State::Suspended as i32,accounts:vec![wire::Account{
            id:"profile".into(),epoch:1,provider:"claude".into(),billing:"subscription".into(),bound_ms:1,revoked_ms:None}],..Default::default()};
        assert_eq!(Snapshot::new(first(),r.clone(),vec![]).unwrap().diagnostic_profile(0),Some("profile"));
        r.state=State::Ready as i32;assert!(Snapshot::new(first(),r.clone(),vec![]).unwrap().diagnostic_profile(0).is_none());
        r.state=State::Suspended as i32;r.accounts[0].revoked_ms=Some(2);
        assert!(Snapshot::new(first(),r.clone(),vec![]).unwrap().diagnostic_profile(0).is_none());
        r.accounts[0].revoked_ms=None;r.accounts[0].provider="codex".into();
        assert!(Snapshot::new(first(),r,vec![]).unwrap().diagnostic_profile(0).is_none());
    }
    #[test]fn diagnostic_is_not_inventory_and_expired_claim_is_not_rendered(){
        let q=Request{version:wire::VERSION,sequence:1,operation:Operation::ClaudeDiagnostic as i32,after_id:"profile".into(),..Default::default()};
        let r=Reply{version:wire::VERSION,sequence:1,state:State::Suspended as i32,claude_diagnostic:Some(wire::ClaudeDiagnostic{
            profile_id:"profile".into(),login:"reported_claude_ai".into(),plan:"max".into(),identity_present:true,expiry_present:false,remaining_ms:10_000}),..Default::default()};
        assert!(Snapshot::new(q.clone(),r.clone(),vec![]).is_none());
        let sample=wire::ClaudeDiagnosticSnapshot::from_reply(&q,r,std::time::Instant::now()).unwrap();
        let mut review=DiagnosticReview{profile:"profile".into(),sample:Some(sample)};
        assert!(review.lines(Locale::En).iter().any(|l|l.contains("Reported plan: max")));
        review.sample=None;assert!(review.lines(Locale::En).iter().any(|l|l.contains("expired")));
        assert!(!review.lines(Locale::En).iter().any(|l|l.contains("max")));
        assert!(split_diagnostic_profile(vec!["fixtures".into(),"--claude-diagnostic-profile".into(),"/bad".into()]).is_err());
    }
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
    #[test]fn current_inventory_and_exact_lookup_keep_distinct_cursors(){
        let mut page=Reply{version:wire::VERSION,sequence:1,state:State::Ready as i32,more:true,..Default::default()};
        for i in 1..=wire::PAGE_LIMIT{page.accounts.push(wire::Account{id:format!("a{i:02}"),epoch:u64::from(i),provider:"codex".into(),billing:"subscription".into(),bound_ms:1,revoked_ms:None});}
        let snapshot=Snapshot::new(current(),page.clone(),vec![]).unwrap();
        let (next,history)=snapshot.next_page().unwrap();
        assert_eq!(next.operation,Operation::CurrentAccounts as i32);assert_eq!(next.after_epoch,0);
        let (detail,back)=snapshot.exact_selected(2).unwrap();
        assert_eq!(detail.operation,Operation::Account as i32);assert_eq!(detail.after_id,"a03");assert_eq!(detail.after_epoch,3);
        let reply=Reply{accounts:vec![page.accounts[2].clone()],more:false,..page.clone()};
        let exact=Snapshot::new(detail.clone(),reply.clone(),back).unwrap();
        assert!(exact.next_page().is_none());assert_eq!(exact.previous_page().unwrap().0,current());
        assert_eq!(exact.refresh().0,detail);assert!(exact.exact_publication("a03",3));
        assert!(exact.contains_published("a03",3));assert!(!exact.contains_published("a03",2));
        assert!(Snapshot::new(next.clone(),Reply{accounts:vec![],more:false,..page.clone()},vec![first()]).is_none());
        assert_eq!(history,vec![current()]);
        page.accounts[1].id=page.accounts[0].id.clone();
        assert!(Snapshot::new(current(),page,vec![]).is_none());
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
