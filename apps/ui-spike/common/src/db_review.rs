//! Explicit Linux offline database observation. No writes or IPC.
use crate::{Locale,Panel,catalog_capture::{self,Failure}};
use ai_domain::{ConversationId,WorkspaceId,ProjectId};
use ai_persistence::{OfflineRequest,OfflineSnapshot,PreferenceScope,ResolvedPreference,Setting,Theme,Language,StoreError};
use std::{ffi::OsString,io,path::{Path,PathBuf},sync::atomic::AtomicBool};
#[derive(Clone)]
pub(crate) struct Config{directory:PathBuf,workspace:WorkspaceId,chat:ConversationId,after:u64,project:Option<ProjectId>}
impl Config{
    pub(crate) fn path(&self)->&PathBuf{&self.directory}
    pub(crate) fn workspace(&self)->&WorkspaceId{&self.workspace}
    pub(crate) fn project(&self)->Option<&ProjectId>{self.project.as_ref()}
    pub(crate) fn select_chat(&mut self,chat:ConversationId){self.chat=chat;self.after=0;}
    pub(crate) fn select_workspace(&mut self,workspace:WorkspaceId){self.workspace=workspace;self.project=None;}
    pub(crate) fn select_project(&mut self,project:ProjectId){self.project=Some(project);}
    pub(crate) fn clear_project(&mut self){self.project=None;}
    pub(crate) fn request(&self,p:Panel)->Option<OfflineRequest>{match p{
        Panel::Chat=>Some(OfflineRequest::Chat{chat:self.chat.clone(),after:self.after}),
        Panel::Library=>Some(OfflineRequest::Library{workspace:self.workspace.clone()}),
        Panel::Settings=>Some(OfflineRequest::Preferences{scope:self.project.clone().map(PreferenceScope::Project).unwrap_or_else(||PreferenceScope::Workspace(self.workspace.clone()))}),
        _=>None
    }}
}
pub(crate) fn supports(p:Panel)->bool{matches!(p,Panel::Chat|Panel::Library|Panel::Settings)}
pub(crate) fn split_startup_args(mut args:Vec<OsString>)->io::Result<(Vec<OsString>,Option<Config>)>{
    let positions:Vec<_>=args.iter().enumerate().filter_map(|(i,a)|(a=="--offline-db").then_some(i)).collect();
    if positions.is_empty(){return Ok((args,None));}
    let i=positions[0];
    let invalid=||io::Error::new(io::ErrorKind::InvalidInput,"--offline-db requires absolute instance directory, workspace ID, chat ID and cursor");
    if positions.len()!=1||i==0||i.checked_add(5)!=Some(args.len()){return Err(invalid());}
    let tail=args.split_off(i);
    let [_,dir,w,c,a]=tail.as_slice()else{return Err(invalid());};
    let directory=PathBuf::from(dir);
    if !directory.is_absolute(){return Err(invalid());}
    let workspace=WorkspaceId::parse(w.to_str().ok_or_else(invalid)?).map_err(|_|invalid())?;
    let chat=ConversationId::parse(c.to_str().ok_or_else(invalid)?).map_err(|_|invalid())?;
    let after=a.to_str().filter(|s|!s.is_empty()&&s.len()<=19&&s.bytes().all(|b|b.is_ascii_digit()))
        .and_then(|s|s.parse::<i64>().ok()).and_then(|n|u64::try_from(n).ok()).ok_or_else(invalid)?;
    Ok((args,Some(Config{directory,workspace,chat,after,project:None})))
}
fn error(e:StoreError)->Failure{match e{
    StoreError::Busy=>Failure::Busy,StoreError::UnsafePath=>Failure::UnsafeFile,
    StoreError::MissingDatabase|StoreError::Io(_)|StoreError::Sql(_)=>Failure::Io,_=>Failure::Invalid
}}
pub(crate) fn run(dir:&Path,request:OfflineRequest,cancel:&AtomicBool)->Result<OfflineSnapshot,Failure>{
    catalog_capture::check(cancel)?;
    let rt=tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_|Failure::Io)?;
    // Drain in-flight SQL rather than release the lease prematurely.
    let result=rt.block_on(ai_persistence::review_existing(dir,request)).map_err(error)?;
    catalog_capture::check(cancel)?;Ok(result)
}
fn tr(l:Locale,en:&'static str,es:&'static str)->&'static str{match l{Locale::En=>en,Locale::Es=>es}}
fn scope(s:&PreferenceScope)->String{match s{
    PreferenceScope::Global=>"global".into(),PreferenceScope::Workspace(i)=>format!("workspace/{}",i.as_str()),
    PreferenceScope::Project(i)=>format!("project/{}",i.as_str()),PreferenceScope::Session(i)=>format!("session/{}",i.as_str())
}}
fn preference(v:&Option<ResolvedPreference>,l:Locale)->String{
    let Some(v)=v else{return tr(l,"Unset","Sin establecer").into();};
    let value=match &v.value{Setting::Theme(Theme::System)=>"system",Setting::Theme(Theme::Light)=>"light",
        Setting::Theme(Theme::Dark)=>"dark",Setting::Language(Language::English)=>"en",Setting::Language(Language::Spanish)=>"es"};
    format!("{value} · {}: {}",tr(l,"Source","Origen"),scope(&v.source))
}
fn preview(body:&str)->(String,bool){
    let mut out=String::new();
    for c in body.chars(){
        let escaped=c.escape_default().to_string();
        if out.len()+escaped.len()>256{return (out,true);}
        out.push_str(&escaped);
    }
    (out,false)
}
pub(crate) fn lines(snapshot:&OfflineSnapshot,l:Locale)->Vec<String>{
    let mut rows=Vec::new();
    match snapshot{
        OfflineSnapshot::Chat{chat,after,conversations,messages}=>{
            rows.push(format!("{}: {}",tr(l,"Conversation list, first page","Lista de conversaciones, primera página"),conversations.len()));
            for c in conversations{rows.push(format!("{} · {} ms",c.id.as_str(),c.created_ms));}
            rows.push(format!("{}: {} · {}: {}",tr(l,"Selected conversation","Conversación seleccionada"),chat.as_str(),
                tr(l,"After sequence","Después de secuencia"),after));
            for m in messages{
                let (body,short)=preview(&m.body);
                rows.push(format!("#{} · {} · {} · {} ms",m.sequence,m.id.as_str(),m.role.as_str(),m.created_ms));
                rows.push(format!("{body}{}",if short{tr(l," [preview truncated]"," [vista previa truncada]")}else{""}));
            }
            if messages.is_empty(){rows.push(tr(l,"No messages after requested cursor","Sin mensajes después del cursor solicitado").into());}
            if let Some(last)=messages.last(){rows.push(format!("{}: {}",tr(l,"Last observed sequence, not completeness","Última secuencia observada, sin afirmar completitud"),last.sequence));}
            rows.push(tr(l,"Up to 16 conversations and 4 messages; escaped preview only, no send or mutation.",
                "Hasta 16 conversaciones y 4 mensajes; vista previa escapada, sin envío ni modificación.").into());
        }
        OfflineSnapshot::Library{workspace,workspaces,projects}=>{
            rows.push(format!("{}: {}",tr(l,"Workspaces, first page","Espacios de trabajo, primera página"),workspaces.len()));
            for w in workspaces{rows.push(format!("{} · {}",w.id.as_str(),if w.retired{tr(l,"Retired","Retirado")}else{tr(l,"Active","Activo")}));}
            rows.push(format!("{}: {} ({})",tr(l,"Projects in selected workspace","Proyectos del espacio seleccionado"),workspace.as_str(),projects.len()));
            for p in projects{rows.push(format!("{} · {}",p.id.as_str(),if p.retired{tr(l,"Retired","Retirado")}else{tr(l,"Active","Activo")}));}
            rows.push(tr(l,"Up to 16 per list; no creation, binding or retirement.","Hasta 16 por lista; sin creación, vinculación ni retiro.").into());
        }
        OfflineSnapshot::ConversationCatalog{after,records}=>{
            rows.push(format!("{}: {} · {}: {}",tr(l,"Conversation catalog","Catálogo de conversaciones"),records.len(),
                tr(l,"After ID","Después de ID"),after.as_ref().map(|id|id.as_str()).unwrap_or("—")));
            for (i,c) in records.iter().enumerate(){rows.push(format!("{}. {} · {} ms",i+1,c.id.as_str(),c.created_ms));}
        }
        OfflineSnapshot::WorkspaceCatalog{after,records}=>{
            rows.push(format!("{}: {} · {}: {}",tr(l,"Workspace catalog","Catálogo de espacios"),records.len(),
                tr(l,"After ID","Después de ID"),after.as_ref().map(|id|id.as_str()).unwrap_or("—")));
            for (i,w) in records.iter().enumerate(){rows.push(format!("{}. {} · {}",i+1,w.id.as_str(),if w.retired{tr(l,"Retired","Retirado")}else{tr(l,"Active","Activo")}));}
        }
        OfflineSnapshot::ProjectCatalog{workspace,after,records}=>{
            rows.push(format!("{}: {} ({}) · {}: {}",tr(l,"Project catalog","Catálogo de proyectos"),workspace.as_str(),records.len(),
                tr(l,"After ID","Después de ID"),after.as_ref().map(|id|id.as_str()).unwrap_or("—")));
            for (i,p) in records.iter().enumerate(){rows.push(format!("{}. {} · {}",i+1,p.id.as_str(),if p.retired{tr(l,"Retired","Retirado")}else{tr(l,"Active","Activo")}));}
        }
        OfflineSnapshot::Preferences{scope:s,theme,language}=>{
            rows.push(format!("{}: {}",tr(l,"Resolved scope","Ámbito resuelto"),scope(s)));
            rows.push(format!("{}: {}",tr(l,"Theme","Tema"),preference(theme,l)));
            rows.push(format!("{}: {}",tr(l,"Language","Idioma"),preference(language,l)));
            rows.push(tr(l,"Observed preference only; no automatic application or database update.",
                "Solo preferencia observada; sin aplicación automática ni actualización de base de datos.").into());
        }
    }
    rows.push(tr(l,"Daemon must be stopped. Read-only SQL; SQLite may manage sidecars. No product IPC.",
        "Daemon detenido. SQL de solo lectura; SQLite puede gestionar auxiliares. Sin IPC de producto.").into());
    rows
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn explicit_passive_config_and_cursor()->io::Result<()>{
        let dir=tempfile::tempdir()?;
        let args=vec!["fixtures".into(),"--offline-db".into(),dir.path().as_os_str().to_owned(),"w".into(),"c".into(),"7".into()];
        let (_,Some(c))=split_startup_args(args.clone())?else{panic!("missing configuration");};
        assert!(matches!(c.request(Panel::Chat),Some(OfflineRequest::Chat{after:7,..})));
        assert!(c.request(Panel::Providers).is_none());
        let mut bad=args;bad[5]="9223372036854775808".into();assert!(split_startup_args(bad).is_err());
        assert!(!dir.path().join("instance.lock").exists());Ok(())
    }
    #[test]fn selected_scope_and_chat_cursor_are_independent()->io::Result<()>{
        let dir=tempfile::tempdir()?;
        let args=vec!["fixtures".into(),"--offline-db".into(),dir.path().as_os_str().to_owned(),"w".into(),"c".into(),"7".into()];
        let (_,Some(mut c))=split_startup_args(args)?else{panic!("missing configuration");};
        let invalid=||io::Error::new(io::ErrorKind::InvalidData,"test id");
        let p=ProjectId::parse("p").map_err(|_|invalid())?;
        c.select_project(p.clone());
        assert!(matches!(c.request(Panel::Settings),Some(OfflineRequest::Preferences{scope:PreferenceScope::Project(id)}) if id==p));
        let chat=ConversationId::parse("other").map_err(|_|invalid())?;
        c.select_chat(chat.clone());
        assert!(matches!(c.request(Panel::Chat),Some(OfflineRequest::Chat{chat:id,after:0}) if id==chat));
        let w=WorkspaceId::parse("new").map_err(|_|invalid())?;
        c.select_workspace(w.clone());
        assert!(matches!(c.request(Panel::Settings),Some(OfflineRequest::Preferences{scope:PreferenceScope::Workspace(id)}) if id==w));
        assert!(c.project().is_none());Ok(())
    }
    #[test]fn preview_is_bounded_and_escaped(){
        let (p,short)=preview("a\n\u{202e}\u{1b}");
        assert!(!short);assert!(!p.chars().any(char::is_control));assert!(p.contains("\\n"));assert!(p.contains("\\u{202e}"));
        let (p,short)=preview(&"é".repeat(200));assert!(short);assert!(p.len()<=256);assert!(p.ends_with('}'));
    }
}
