//! Explicit Linux offline database observation. No writes or IPC.
use crate::{Locale,Panel,catalog_capture::{self,Failure}};
use ai_domain::{ConversationId,WorkspaceId,SessionId};
use ai_persistence::{OfflineRequest,OfflineSnapshot,PreferenceScope,ResolvedPreference,Setting,Theme,Language,StoreError};
use std::{ffi::OsString,io,path::{Path,PathBuf},sync::atomic::AtomicBool};
#[derive(Clone)]
pub(crate) struct Config{directory:PathBuf,workspace:WorkspaceId,chat:ConversationId,after:u64}
impl Config{
    pub(crate) fn path(&self)->&PathBuf{&self.directory}
    pub(crate) fn request(&self,p:Panel)->Option<OfflineRequest>{match p{
        Panel::Chat=>Some(OfflineRequest::Chat{chat:self.chat.clone(),after:self.after}),
        Panel::Library=>Some(OfflineRequest::Library{workspace:self.workspace.clone()}),
        Panel::Settings=>Some(OfflineRequest::Preferences{scope:PreferenceScope::Workspace(self.workspace.clone())}),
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
    Ok((args,Some(Config{directory,workspace,chat,after})))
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
pub(crate) fn next(snapshot:&OfflineSnapshot)->Option<OfflineRequest>{match snapshot{
    OfflineSnapshot::Chat{chat,next:Some(after),..}=>Some(OfflineRequest::Chat{chat:chat.clone(),after:*after}),
    OfflineSnapshot::Conversations{next:Some(after),..}=>Some(OfflineRequest::Conversations{after:Some(after.clone())}),
    OfflineSnapshot::Workspaces{next:Some(after),..}=>Some(OfflineRequest::Workspaces{after:Some(after.clone())}),
    OfflineSnapshot::Projects{workspace,next:Some(after),..}=>Some(OfflineRequest::Projects{workspace:workspace.clone(),after:Some(after.clone())}),
    OfflineSnapshot::Sessions{next:Some(after),..}=>Some(OfflineRequest::Sessions{after:Some(after.clone())}),
    _=>None,
}}
pub(crate) fn conversation_at(snapshot:&OfflineSnapshot,index:usize)->Option<&ConversationId>{
    match snapshot{
        OfflineSnapshot::Chat{conversations,..}=>conversations.get(index).map(|c|&c.id),
        OfflineSnapshot::Conversations{records,..}=>records.get(index).map(|c|&c.id),
        _=>None,
    }
}
pub(crate) fn workspace_at(snapshot:&OfflineSnapshot,index:usize)->Option<&ai_persistence::WorkspaceRecord>{
    match snapshot{
        OfflineSnapshot::Workspaces{records,..}=>records.get(index),
        OfflineSnapshot::Library{workspaces,..}=>workspaces.get(index),
        _=>None,
    }
}
pub(crate) fn selectable(snapshot:&OfflineSnapshot,index:usize)->bool{
    conversation_at(snapshot,index).is_some()||workspace_at(snapshot,index).is_some()
        ||matches!(snapshot,OfflineSnapshot::Projects{records,..} if records.get(index).is_some())
        ||matches!(snapshot,OfflineSnapshot::Sessions{records,..} if records.get(index).is_some())
}
pub(crate) fn selected_scope(snapshot:&OfflineSnapshot,index:usize)->Option<PreferenceScope>{
    if let Some(w)=workspace_at(snapshot,index){
        return (!w.retired).then(||PreferenceScope::Workspace(w.id.clone()));
    }
    if let OfflineSnapshot::Projects{records,..}=snapshot{
        let p=records.get(index)?;
        return (!p.retired).then(||PreferenceScope::Project(p.id.clone()));
    }
    if let OfflineSnapshot::Sessions{records,..}=snapshot{
        let session=records.get(index)?;
        return session.closed_ms.is_none().then(||PreferenceScope::Session(session.id.clone()));
    }
    None
}
pub(crate) fn appearance(snapshot:&OfflineSnapshot)->Option<(Option<crate::Theme>,Option<Locale>)>{
    let OfflineSnapshot::Preferences{theme,language,..}=snapshot else{return None;};
    let theme=match theme.as_ref().map(|r|&r.value){
        Some(Setting::Theme(Theme::Light))=>Some(crate::Theme::Light),
        Some(Setting::Theme(Theme::Dark))=>Some(crate::Theme::Dark),
        Some(Setting::Theme(Theme::System))|None=>None,
        _=>return None,
    };
    let locale=match language.as_ref().map(|r|&r.value){
        Some(Setting::Language(Language::English))=>Some(Locale::En),
        Some(Setting::Language(Language::Spanish))=>Some(Locale::Es),
        None=>None,
        _=>return None,
    };
    if theme.is_none()&&locale.is_none(){None}else{Some((theme,locale))}
}
pub(crate) fn lines(snapshot:&OfflineSnapshot,l:Locale,selected:Option<usize>)->Vec<String>{
    let mut rows=Vec::new();
    match snapshot{
        OfflineSnapshot::Chat{chat,after,conversations,messages,..}=>{
            rows.push(format!("{}: {}",tr(l,"Conversation list, first page","Lista de conversaciones, primera página"),conversations.len()));
            for (i,c) in conversations.iter().enumerate(){rows.push(format!("{}{} · {} ms",if selected==Some(i){"▸ "}else{""},c.id.as_str(),c.created_ms));}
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
        OfflineSnapshot::Conversations{after,records,..}=>{
            rows.push(format!("{}: {} · {}: {}",tr(l,"Owner conversation catalog","Catálogo de conversaciones del propietario"),records.len(),
                tr(l,"After ID","Después de ID"),after.as_ref().map_or("—",ConversationId::as_str)));
            for (i,c) in records.iter().enumerate(){rows.push(format!("{}{} · {} ms",if selected==Some(i){"▸ "}else{""},c.id.as_str(),c.created_ms));}
            if records.is_empty(){rows.push(tr(l,"No conversations on this page","No hay conversaciones en esta página").into());}
            rows.push(tr(l,"Select a conversation explicitly to read its history.","Selecciona una conversación explícitamente para consultar su historial.").into());
        }
        OfflineSnapshot::Library{workspace,workspaces,projects}=>{
            rows.push(format!("{}: {}",tr(l,"Workspaces, first page","Espacios de trabajo, primera página"),workspaces.len()));
            for (i,w) in workspaces.iter().enumerate(){rows.push(format!("{}{} · {}",if selected==Some(i){"▸ "}else{""},w.id.as_str(),if w.retired{tr(l,"Retired","Retirado")}else{tr(l,"Active","Activo")}));}
            rows.push(format!("{}: {} ({})",tr(l,"Projects in selected workspace","Proyectos del espacio seleccionado"),workspace.as_str(),projects.len()));
            for p in projects{rows.push(format!("{} · {}",p.id.as_str(),if p.retired{tr(l,"Retired","Retirado")}else{tr(l,"Active","Activo")}));}
            rows.push(tr(l,"Up to 16 per list; no creation, binding or retirement.","Hasta 16 por lista; sin creación, vinculación ni retiro.").into());
        }
        OfflineSnapshot::Workspaces{after,records,..}=>{
            rows.push(format!("{}: {} · {}: {}",tr(l,"Owner workspaces","Espacios del propietario"),records.len(),
                tr(l,"After ID","Después de ID"),after.as_ref().map_or("—",WorkspaceId::as_str)));
            for (i,w) in records.iter().enumerate(){rows.push(format!("{}{} · {}",if selected==Some(i){"▸ "}else{""},w.id.as_str(),if w.retired{tr(l,"Retired","Retirado")}else{tr(l,"Active","Activo")}));}
            if records.is_empty(){rows.push(tr(l,"No workspaces on this page","No hay espacios en esta página").into());}
        }
        OfflineSnapshot::Projects{workspace,after,records,..}=>{
            rows.push(format!("{}: {} · {}: {}",tr(l,"Projects in workspace","Proyectos del espacio"),workspace.as_str(),
                tr(l,"After ID","Después de ID"),after.as_ref().map_or("—",|p|p.as_str())));
            for (i,p) in records.iter().enumerate(){rows.push(format!("{}{} · {}",if selected==Some(i){"▸ "}else{""},p.id.as_str(),if p.retired{tr(l,"Retired","Retirado")}else{tr(l,"Active","Activo")}));}
            if records.is_empty(){rows.push(tr(l,"No projects on this page","No hay proyectos en esta página").into());}
        }
        OfflineSnapshot::Sessions{after,records,..}=>{
            rows.push(format!("{}: {} · {}: {}",tr(l,"Owner logical sessions","Sesiones lógicas del propietario"),records.len(),
                tr(l,"After ID","Después de ID"),after.as_ref().map_or("—",SessionId::as_str)));
            for (i,s) in records.iter().enumerate(){
                let status=s.closed_ms.map_or_else(||tr(l,"Logically open","Abierta lógicamente").into(),|t|format!("{} {t} ms",tr(l,"Closed at","Cerrada en")));
                rows.push(format!("{}{} · {}: {} · {}: {} ms · {status}",if selected==Some(i){"▸ "}else{""},s.id.as_str(),
                    tr(l,"Conversation","Conversación"),s.conversation.as_str(),tr(l,"Created","Creada"),s.created_ms));
            }
            if records.is_empty(){rows.push(tr(l,"No sessions on this page","No hay sesiones en esta página").into());}
            rows.push(tr(l,"Logical session references only; no provider account, login, quota, process or live connection inferred.",
                "Solo referencias de sesión lógica; no se infiere cuenta de proveedor, inicio de sesión, cuota, proceso ni conexión activa.").into());
        }
        OfflineSnapshot::Preferences{scope:s,theme,language}=>{
            rows.push(format!("{}: {}",tr(l,"Resolved scope","Ámbito resuelto"),scope(s)));
            rows.push(format!("{}: {}",tr(l,"Theme","Tema"),preference(theme,l)));
            rows.push(format!("{}: {}",tr(l,"Language","Idioma"),preference(language,l)));
            rows.push(tr(l,"Explicit apply changes this window only; unset and system theme are left unchanged. No database update.",
                "Aplicar explícitamente cambia solo esta ventana; valores sin establecer y tema del sistema se dejan intactos. Sin actualizar la base de datos.").into());
        }
    }
    if next(snapshot).is_some(){rows.push(tr(l,"Next page available; independent observation.","Página siguiente disponible; observación independiente.").into());}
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
    #[test]fn appearance_maps_only_supported_typed_values(){
        let snapshot=OfflineSnapshot::Preferences{scope:PreferenceScope::Global,
            theme:Some(ResolvedPreference{value:Setting::Theme(Theme::System),source:PreferenceScope::Global}),
            language:Some(ResolvedPreference{value:Setting::Language(Language::Spanish),source:PreferenceScope::Global})};
        assert_eq!(appearance(&snapshot),Some((None,Some(Locale::Es))));
        let snapshot=OfflineSnapshot::Preferences{scope:PreferenceScope::Global,theme:None,language:None};
        assert_eq!(appearance(&snapshot),None);
    }
    #[test]fn preview_is_bounded_and_escaped(){
        let (p,short)=preview("a\n\u{202e}\u{1b}");
        assert!(!short);assert!(!p.chars().any(char::is_control));assert!(p.contains("\\n"));assert!(p.contains("\\u{202e}"));
        let (p,short)=preview(&"é".repeat(200));assert!(short);assert!(p.len()<=256);assert!(p.ends_with('}'));
    }
}
