//! Explicit offline database observation. No logical writes or IPC.
use crate::{Locale,Panel,catalog_capture::{self,Failure}};
use ai_domain::{ConversationId,WorkspaceId};
use ai_persistence::{OfflineRequest,OfflineSnapshot,PreferenceScope,ResolvedPreference,Setting,Theme,Language,StoreError};
use std::{ffi::OsString,io,path::{Path,PathBuf},sync::atomic::AtomicBool};
#[derive(Clone)]
pub(crate) struct Config{directory:PathBuf,workspace:WorkspaceId,chat:ConversationId,after:u64}
impl Config{
    pub(crate) fn path(&self)->&PathBuf{&self.directory}
    pub(crate) fn request(&self,p:Panel)->Option<OfflineRequest>{match p{
        #[cfg(target_os="linux")]
        Panel::Chat=>Some(OfflineRequest::Chat{chat:self.chat.clone(),after:self.after}),
        #[cfg(target_os="linux")]
        Panel::Library=>Some(OfflineRequest::Library{workspace:self.workspace.clone()}),
        Panel::Providers=>Some(OfflineRequest::Providers),
        #[cfg(target_os="linux")]
        Panel::Settings=>Some(OfflineRequest::Preferences{scope:PreferenceScope::Workspace(self.workspace.clone())}),
        _=>None
    }}
}
pub(crate) fn supports(p:Panel)->bool{
    #[cfg(target_os="linux")]
    {matches!(p,Panel::Chat|Panel::Library|Panel::Settings|Panel::Providers)}
    #[cfg(windows)]
    {p==Panel::Providers}
}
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
pub(crate) fn lines(snapshot:&OfflineSnapshot,l:Locale)->Vec<String>{
    let mut rows=Vec::new();
    match snapshot{
        OfflineSnapshot::Chat{chat,after,conversations,messages}=>{
            rows.push(format!("{}: {}",tr(l,"Conversation list, first page","Lista de conversaciones, primera página"),conversations.len()));
            for c in conversations{
                let title=c.title.as_deref().map(preview);
                if let Some((title,short))=title {
                    rows.push(format!("{title}{} · {} · {} ms",if short{"…"}else{""},c.id.as_str(),c.created_ms));
                } else {
                    rows.push(format!("{} · {} ms",c.id.as_str(),c.created_ms));
                }
            }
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
        OfflineSnapshot::Library{workspace,workspaces,projects,models,attachments}=>{
            rows.push(format!("{}: {}",tr(l,"Workspaces, first page","Espacios de trabajo, primera página"),workspaces.len()));
            for w in workspaces{rows.push(format!("{} · {}",w.id.as_str(),if w.retired{tr(l,"Retired","Retirado")}else{tr(l,"Active","Activo")}));}
            rows.push(format!("{}: {} ({})",tr(l,"Projects in selected workspace","Proyectos del espacio seleccionado"),workspace.as_str(),projects.len()));
            for p in projects{
                let state=if p.retired{tr(l,"Retired","Retirado")}else{tr(l,"Active","Activo")};
                if p.display_name==p.id.as_str(){
                    rows.push(format!("{} · {state}",p.id.as_str()));
                } else {
                    let (name,short)=preview(&p.display_name);
                    rows.push(format!("{name}{} · {} · {state}",if short{"…"}else{""},p.id.as_str()));
                }
            }
            rows.push(format!("{}: {}",tr(l,"Saved model revisions (not verified on disk)","Revisiones de modelos guardadas (sin verificar en disco)"),models.records.len()));
            for m in &models.records{
                rows.push(format!("{} · r{} · {} B",m.key.id,m.key.revision,m.weights_bytes));
            }
            if models.next.is_some(){rows.push(tr(l,"More saved model revisions exist","Hay más revisiones de modelos guardadas").into());}
            rows.push(format!("{}: {}",tr(l,"Attachments in selected workspace","Adjuntos del espacio seleccionado"),attachments.records.len()));
            for a in &attachments.records{
                let state=if a.revoked_ms.is_some(){tr(l,"Revoked","Revocado")}else{tr(l,"Recorded","Registrado")};
                rows.push(format!("{} · {} · {} B · {state}",a.id,a.media.as_str(),a.bytes));
            }
            if attachments.next.is_some(){rows.push(tr(l,"More saved attachments exist","Hay más adjuntos guardados").into());}
            rows.push(tr(l,"Up to 16 per list; no creation, binding, payload access or runtime activation.","Hasta 16 por lista; sin creación, vinculación, acceso a contenido ni activación de modelos.").into());
        }
        OfflineSnapshot::Providers{accounts,sessions,more_sessions,observed_ms}=>{
            rows.push(format!("{}: {}",tr(l,"Saved provider accounts","Cuentas de proveedor guardadas"),accounts.records.len()));
            for a in &accounts.records{
                let state=if a.revoked_ms.is_some(){tr(l,"Revoked","Revocada")}else{tr(l,"Registered, not authenticated","Registrada, sin autenticar")};
                let billing=match a.billing{
                    ai_persistence::BillingKind::Subscription=>tr(l,"Subscription","Suscripción"),
                    ai_persistence::BillingKind::Local=>tr(l,"Local","Local"),
                    ai_persistence::BillingKind::Api=>tr(l,"API","API"),
                };
                rows.push(format!("{} · {} · epoch {} · {billing} · {state}",a.key.id,a.provider.as_str(),a.key.epoch));
            }
            if accounts.next.is_some(){rows.push(tr(l,"More saved accounts exist","Hay más cuentas guardadas").into());}
            rows.push(format!("{}: {}",tr(l,"Saved sessions","Sesiones guardadas"),sessions.len()));
            for s in sessions{
                use ai_persistence::ProviderSessionState::*;
                let status=match s.state{
                    Saved=>tr(l,"Saved","Guardada"),SessionClosed=>tr(l,"Closed","Cerrada"),
                    AccountRevoked=>tr(l,"Account revoked","Cuenta revocada"),
                    CapabilityExpired=>tr(l,"Capability expired","Capacidad caducada"),
                    CapabilityChanged=>tr(l,"Capability changed","Capacidad modificada"),
                    NotYetObserved=>tr(l,"Not yet observed","Aún sin observar"),
                    Unavailable=>tr(l,"Unavailable","No disponible"),
                };
                rows.push(format!("{} · {} · {} · epoch {} · r{} · {status}",s.session.as_str(),s.provider.as_str(),s.account.id,s.account.epoch,s.capability_revision));
            }
            if *more_sessions{rows.push(tr(l,"More saved sessions exist","Hay más sesiones guardadas").into());}
            rows.push(format!("{}: {observed_ms} ms",tr(l,"Local observation time","Hora local de observación")));
            rows.push(tr(l,"First page only; no credential reads, live login, usage refresh, reconnect or provider turn.",
                "Solo primera página; sin lectura de credenciales, inicio de sesión, actualización de uso, reconexión ni turnos de proveedor.").into());
        }
        #[cfg(windows)]
        OfflineSnapshot::WindowsProviders{accounts,selections,observed_ms}=>{
            rows.push(tr(l,"Windows · saved Claude accounts (not authenticated)","Windows · cuentas Claude guardadas (sin autenticar)").into());
            for a in &accounts.records{
                let state=if a.revoked_ms.is_some(){tr(l,"Revoked","Revocada")}else{tr(l,"Registered","Registrada")};
                rows.push(format!("{} · {} · epoch {} · {state}",a.key.id,a.provider.as_str(),a.key.epoch));
            }
            if accounts.next.is_some(){rows.push(tr(l,"More account records exist","Existen más registros de cuentas").into());}
            rows.push(format!("{}: {}",tr(l,"Saved account selections by session","Selecciones de cuenta guardadas por sesión"),selections.records.len()));
            for s in &selections.records{rows.push(selection_line(s,l));}
            if selections.next.is_some(){rows.push(tr(l,"More selections exist","Existen más selecciones").into());}
            rows.push(format!("{}: {observed_ms} ms",tr(l,"Local observation time","Hora local de observación")));
            rows.push(tr(l,"Selection is metadata. Broker state, native login, usage and runtime are not verified.","La selección es un metadato. Estado del broker, login nativo, consumo y ejecución sin verificar.").into());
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
#[cfg(all(test,target_os="linux"))]
mod tests{
    use super::*;
    #[test]fn explicit_passive_config_and_cursor()->io::Result<()>{
        let dir=tempfile::tempdir()?;
        let args=vec!["fixtures".into(),"--offline-db".into(),dir.path().as_os_str().to_owned(),"w".into(),"c".into(),"7".into()];
        let (_,Some(c))=split_startup_args(args.clone())?else{panic!("missing configuration");};
        assert!(matches!(c.request(Panel::Chat),Some(OfflineRequest::Chat{after:7,..})));
        assert!(matches!(c.request(Panel::Providers),Some(OfflineRequest::Providers)));
        let mut bad=args;bad[5]="9223372036854775808".into();assert!(split_startup_args(bad).is_err());
        assert!(!dir.path().join("instance.lock").exists());Ok(())
    }
    #[test]fn project_and_chat_titles_are_inert_in_offline_review()->Result<(),Box<dyn std::error::Error>>{
        let chat=ConversationId::parse("c")?;
        let w=WorkspaceId::parse("w")?;
        let c=OfflineSnapshot::Chat{chat:chat.clone(),after:0,conversations:vec![ai_persistence::ConversationSummary{
            id:chat,created_ms:1,title:Some("Title\u{202e}".into())
        }],messages:vec![]};
        let lines=lines(&c,Locale::En);
        assert!(lines.iter().any(|line|line.contains("Title\\u{202e}")));
        assert!(lines.iter().all(|line|!line.contains('\u{202e}')));
        let library=OfflineSnapshot::Library{workspace:w.clone(),workspaces:vec![],projects:vec![ai_persistence::ProjectRecord{
            id:ai_domain::ProjectId::parse("p")?,workspace:w,retired:false,display_name:"Custom name".into()
        }],models:ai_persistence::InstalledModelPage{records:vec![],next:None},attachments:ai_persistence::SavedAttachmentPage{records:vec![],next:None}};
        assert!(super::lines(&library,Locale::En).iter().any(|line|line.contains("Custom name · p")));
        Ok(())
    }
    #[test]fn library_inventory_labels_do_not_claim_physical_access()->Result<(),Box<dyn std::error::Error>>{
        let artifact=ai_persistence::ScheduleArtifact{id:"reference".into(),hash:[7;32]};
        let snapshot=OfflineSnapshot::Library{workspace:WorkspaceId::parse("w")?,workspaces:vec![],projects:vec![],
            models:ai_persistence::InstalledModelPage{records:vec![ai_persistence::InstalledModelReference{
                key:ai_persistence::InstalledModelCursor{id:"model".into(),revision:2},manifest:artifact.clone(),weights:artifact.clone(),
                weights_bytes:1024,bound_ms:1}],next:None},
            attachments:ai_persistence::SavedAttachmentPage{records:vec![ai_persistence::SavedAttachmentReference{
                id:"document".into(),media:ai_persistence::AttachmentMedia::Pdf,bytes:12,created_ms:1,revoked_ms:Some(2),content:artifact
            }],next:None}};
        let en=lines(&snapshot,Locale::En);
        assert!(en.iter().any(|r|r.contains("model · r2 · 1024 B")));
        assert!(en.iter().any(|r|r.contains("not verified on disk")));
        assert!(en.iter().any(|r|r.contains("document · pdf · 12 B · Revoked")));
        assert!(lines(&snapshot,Locale::Es).iter().any(|r|r.contains("Revocado")));
        assert!(!en.iter().any(|r|r.contains("reference")));
        Ok(())
    }
    #[test]fn preview_is_bounded_and_escaped(){
        let (p,short)=preview("a\n\u{202e}\u{1b}");
        assert!(!short);assert!(!p.chars().any(char::is_control));assert!(p.contains("\\n"));assert!(p.contains("\\u{202e}"));
        let (p,short)=preview(&"é".repeat(200));assert!(short);assert!(p.len()<=256);assert!(p.ends_with('}'));
    }
}

/// Inspect only the exact epoch in the currently loaded snapshot. Selecting a
/// row does not grant login, reconnect, removal, or a provider turn.
pub(crate) fn selected_provider_lines(snapshot:&OfflineSnapshot,selected:Option<usize>,l:Locale)->Vec<String>{
    #[cfg(windows)]
    if let OfflineSnapshot::WindowsProviders{accounts,selections,..}=snapshot{
        let Some(a)=selected.and_then(|i|accounts.records.get(i))else{
            return if accounts.records.is_empty(){vec![]}else{vec![tr(l,"Use Next to inspect an account; no account selected.","Usa Siguiente para consultar una cuenta; ninguna seleccionada.").into()]};
        };
        let mut rows=vec![format!("{}: {} / {}",tr(l,"Inspected account (read only)","Cuenta consultada (solo lectura)"),a.key.id,a.key.epoch)];
        let matching:Vec<_>=selections.records.iter().filter(|s|s.account.as_ref()==Some(&a.key)).collect();
        rows.push(format!("{}: {}",tr(l,"Matching saved selections on this page","Selecciones guardadas coincidentes en esta página"),matching.len()));
        rows.extend(matching.into_iter().map(|s|selection_line(s,l)));
        if selections.next.is_some(){rows.push(tr(l,"Additional selections may exist.","Puede haber más selecciones.").into());}
        rows.push(tr(l,"Inspection does not select or activate an account.","La consulta no selecciona ni activa una cuenta.").into());
        return rows;
    }
    let OfflineSnapshot::Providers{accounts,sessions,more_sessions,..}=snapshot else{return Vec::new();};
    let Some(i)=selected else{
        return if accounts.records.is_empty(){vec![]}else{vec![tr(l,"Use Next to inspect an account; no account selected.","Usa Siguiente para consultar una cuenta; ninguna seleccionada.").into()]};
    };
    let Some(a)=accounts.records.get(i)else{return Vec::new();};
    let mut rows=vec![format!("{}: {} · {} · epoch {} ({}/{})",
        tr(l,"Selected account","Cuenta seleccionada"),a.key.id,a.provider.as_str(),a.key.epoch,i+1,accounts.records.len())];
    rows.push(if a.revoked_ms.is_some(){tr(l,"Historical revoked account; cannot reconnect.","Cuenta histórica revocada; no puede reconectarse.")}
        else{tr(l,"Saved account only; authentication has not been checked.","Solo cuenta guardada; autenticación no comprobada.")}.into());
    let matching:Vec<_>=sessions.iter().filter(|s|s.account==a.key&&s.provider==a.provider).collect();
    rows.push(format!("{}: {}",tr(l,"Matching sessions on this page","Sesiones coincidentes en esta página"),matching.len()));
    for s in matching{rows.push(format!("{} · r{} · {:?}",s.session.as_str(),s.capability_revision,s.state));}
    if *more_sessions{rows.push(tr(l,"Additional sessions may exist on other pages.","Puede haber más sesiones en otras páginas.").into());}
    rows.push(tr(l,"Inspection only; no native action dispatched.","Solo consulta; no se ha enviado ninguna acción nativa.").into());rows
}

pub(crate) fn provider_count(snapshot:&OfflineSnapshot)->usize{
    match snapshot{
        OfflineSnapshot::Providers{accounts,..}=>accounts.records.len(),
        #[cfg(windows)]
        OfflineSnapshot::WindowsProviders{accounts,..}=>accounts.records.len(),
        _=>0,
    }
}
#[cfg(windows)]
fn selection_line(s:&ai_persistence::ProviderSelection,l:Locale)->String{
    use ai_persistence::SelectionState::*;
    let status=match s.state{
        Cleared=>tr(l,"Cleared","Deseleccionada"),
        Selected=>tr(l,"Saved selection","Selección guardada"),
        AccountRevoked=>tr(l,"Account revoked","Cuenta revocada"),
        SessionUnavailable=>tr(l,"Session unavailable","Sesión no disponible"),
        ProviderBound=>tr(l,"Provider session bound","Sesión del proveedor vinculada"),
        NotYetObserved=>tr(l,"Not yet observed","Aún sin observar"),
    };
    let account=s.account.as_ref().map_or_else(||"—".into(),|a|format!("{} / {}",a.id,a.epoch));
    format!("{} · {} · r{} · {status}",s.session.as_str(),account,s.revision)
}
