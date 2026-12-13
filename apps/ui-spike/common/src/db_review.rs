//! Explicit Linux offline database observation. No writes or IPC.
use crate::{Locale,Panel,catalog_capture::{self,Failure}};
use ai_domain::{ConversationId,WorkspaceId,SessionId};
use ai_persistence::{offline_authority as authority,offline_providers as providers,OfflineRequest,OfflineSnapshot,PreferenceScope,ResolvedPreference,Setting,Theme,Language,StoreError};
use std::{ffi::OsString,io,path::{Path,PathBuf},sync::atomic::AtomicBool};
#[derive(Clone)]
pub(crate) struct Config{directory:PathBuf,workspace:WorkspaceId,chat:ConversationId,after:u64}
impl Config{
    pub(crate) fn path(&self)->&PathBuf{&self.directory}
    pub(crate) fn chat(&self)->&ConversationId{&self.chat}
    pub(crate) fn workspace(&self)->&WorkspaceId{&self.workspace}
    pub(crate) fn select_chat(&mut self,chat:ConversationId){self.chat=chat;self.after=0;}
    pub(crate) fn request(&self,p:Panel)->Option<OfflineRequest>{match p{
        Panel::Chat=>Some(OfflineRequest::Chat{chat:self.chat.clone(),after:self.after}),
        Panel::Library=>Some(OfflineRequest::Library{workspace:self.workspace.clone()}),
        Panel::Settings=>Some(OfflineRequest::Preferences{scope:PreferenceScope::Workspace(self.workspace.clone())}),
        Panel::Providers=>Some(OfflineRequest::Providers{query:ai_persistence::offline_providers::Query::Accounts{unrevoked_only:false,after:None}}),
        _=>None
    }}
}
pub(crate) fn supports(p:Panel)->bool{matches!(p,Panel::Chat|Panel::Library|Panel::Settings|Panel::Cluster|Panel::Agents|Panel::Context|Panel::Providers)}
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
fn display_label(map:&std::collections::BTreeMap<String,String>,id:&str)->String{
    match map.get(id){
        Some(label)=>{let (label,short)=preview(label);format!("{label}{} ({id})",if short{"…"}else{""})},
        None=>id.to_owned(),
    }
}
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
    OfflineSnapshot::ProjectConversations{project,next:Some(after),..}=>Some(OfflineRequest::ProjectConversations{project:project.clone(),after:Some(after.clone())}),
    OfflineSnapshot::Workspaces{next:Some(after),..}=>Some(OfflineRequest::Workspaces{after:Some(after.clone())}),
    OfflineSnapshot::Projects{workspace,next:Some(after),..}=>Some(OfflineRequest::Projects{workspace:workspace.clone(),after:Some(after.clone())}),
    OfflineSnapshot::Sessions{next:Some(after),..}=>Some(OfflineRequest::Sessions{after:Some(after.clone())}),
    OfflineSnapshot::Authority{chat,view}=>Some(OfflineRequest::Authority{chat:chat.clone(),query:authority_next(view)?}),
    OfflineSnapshot::Providers{view}=>Some(OfflineRequest::Providers{query:provider_next(view)?}),
    OfflineSnapshot::Nodes{view:ai_persistence::offline_distributed::NodeView::Catalog{next:Some(after),..}}=>Some(OfflineRequest::Nodes{query:ai_persistence::offline_distributed::NodeQuery::Catalog{after:Some(after.clone())}}),
    OfflineSnapshot::Nodes{view:ai_persistence::offline_distributed::NodeView::Detail{node,next:Some(after),..}}=>Some(OfflineRequest::Nodes{query:ai_persistence::offline_distributed::NodeQuery::Detail{key:node.key.clone(),after:Some(after.clone())}}),
    OfflineSnapshot::Delegation{chat,view:ai_persistence::offline_distributed::DelegationView::Catalog{next:Some(after),..}}=>Some(OfflineRequest::Delegation{chat:chat.clone(),query:ai_persistence::offline_distributed::DelegationQuery::Catalog{after:Some(after.clone())}}),
    OfflineSnapshot::Delegation{chat,view:ai_persistence::offline_distributed::DelegationView::Tasks{session,run,page}}=>Some(OfflineRequest::Delegation{chat:chat.clone(),query:ai_persistence::offline_distributed::DelegationQuery::Tasks{session:session.clone(),run:run.clone(),after:page.next?}}),
    OfflineSnapshot::Extensions{scope,page}=>Some(OfflineRequest::Extensions{scope:scope.clone(),after:Some(page.next.clone()?)}),
    OfflineSnapshot::TestJobs{project,page}=>Some(OfflineRequest::TestJobs{project:project.clone(),after:Some(page.next.clone()?)}),
    OfflineSnapshot::ProjectRoots{project,next:Some(after),..}=>Some(OfflineRequest::ProjectRoots{project:project.clone(),after:Some(after.clone())}),
    OfflineSnapshot::SnapshotLeases{workspace,page,..}=>Some(OfflineRequest::SnapshotLeases{workspace:workspace.clone(),after:Some(page.next.clone()?)}),
    OfflineSnapshot::PatchBundles{workspace,page}=>Some(OfflineRequest::PatchBundles{workspace:workspace.clone(),after:Some(page.next.clone()?)}),
    OfflineSnapshot::SavedAttachments{scope,page}=>Some(OfflineRequest::SavedAttachments{scope:scope.clone(),after:Some(page.next.clone()?)}),
    OfflineSnapshot::InstalledModels{page}=>Some(OfflineRequest::InstalledModels{after:Some(page.next.clone()?)}),
    OfflineSnapshot::Context{view}=>{let r=view.revision.as_ref()?;Some(OfflineRequest::Context{session:view.session.clone(),revision:Some(r.revision),offset:r.next?})},
    OfflineSnapshot::ProjectMemory{project,consent:Some(c),next:Some(after),..} if c.enabled=>Some(OfflineRequest::ProjectMemory{project:project.clone(),consent:Some(c.revision),after:Some(after.clone())}),
    _=>None,
}}
fn provider_next(v:&providers::View)->Option<providers::Query>{
    use providers::{View,Query};
    match v{
        View::Accounts{unrevoked_only,next:Some(after),..}=>Some(Query::Accounts{unrevoked_only:*unrevoked_only,after:Some(after.clone())}),
        View::Sessions{account,next:Some(after),..}=>Some(Query::Sessions{account:account.key.clone(),after:Some(after.clone())}),
        View::Runs{account,session,next:Some(after),..}=>Some(Query::Runs{account:account.key.clone(),session:session.id.clone(),after:Some(after.clone())}),
        View::Usage{account,session,run,next:Some(after),..}=>Some(Query::Usage{account:account.key.clone(),session:session.id.clone(),run:run.id.clone(),after:*after}),
        _=>None,
    }
}
pub(crate) fn provider_detail(snapshot:&OfflineSnapshot,index:usize)->Option<OfflineRequest>{
    use providers::{View,Query};
    let OfflineSnapshot::Providers{view}=snapshot else{return None;};
    let query=match view{
        View::Accounts{rows,..}=>Query::Sessions{account:rows.get(index)?.key.clone(),after:None},
        View::Sessions{account,rows,..}=>Query::Runs{account:account.key.clone(),session:rows.get(index)?.id.clone(),after:None},
        View::Runs{account,session,rows,..}=>Query::Usage{account:account.key.clone(),session:session.id.clone(),run:rows.get(index)?.id.clone(),after:0},
        _=>return None,
    };
    Some(OfflineRequest::Providers{query})
}
pub(crate) fn provider_parent(snapshot:&OfflineSnapshot)->Option<OfflineRequest>{
    use providers::{View,Query};
    let OfflineSnapshot::Providers{view}=snapshot else{return None;};
    let query=match view{
        View::Sessions{..}=>Query::Accounts{unrevoked_only:false,after:None},
        View::Runs{account,..}=>Query::Sessions{account:account.key.clone(),after:None},
        View::Usage{account,session,..}=>Query::Runs{account:account.key.clone(),session:session.id.clone(),after:None},
        _=>return None,
    };Some(OfflineRequest::Providers{query})
}
pub(crate) fn authority_chat(snapshot:&OfflineSnapshot)->Option<&ConversationId>{match snapshot{
    OfflineSnapshot::Chat{chat,..}|OfflineSnapshot::Authority{chat,..}|OfflineSnapshot::Delegation{chat,..}=>Some(chat),_=>None,
}}
fn authority_next(v:&authority::View)->Option<authority::Query>{
    use authority::{View,Query};
    match v{
        View::Questions{pending_only,next:Some(after),..}=>Some(Query::Questions{pending_only:*pending_only,after:Some(after.clone())}),
        View::Calls{pending_only,next:Some(after),..}=>Some(Query::Calls{pending_only:*pending_only,after:Some(after.clone())}),
        View::Answers{question,next:Some(after),..}=>Some(Query::Answers{question:question.id.clone(),after:*after}),
        View::Events{call,next:Some(after),..}=>Some(Query::Events{call:call.id.clone(),after:*after}),
        _=>None,
    }
}
pub(crate) fn authority_detail(snapshot:&OfflineSnapshot,index:usize)->Option<OfflineRequest>{
    use authority::{View,Query};
    let OfflineSnapshot::Authority{chat,view}=snapshot else{return None;};
    let query=match view{
        View::Questions{rows,..}=>Query::Answers{question:rows.get(index)?.id.clone(),after:0},
        View::Calls{rows,..}=>Query::Events{call:rows.get(index)?.id.clone(),after:0},
        _=>return None,
    };
    Some(OfflineRequest::Authority{chat:chat.clone(),query})
}
pub(crate) fn conversation_at(snapshot:&OfflineSnapshot,index:usize)->Option<&ConversationId>{
    match snapshot{
        OfflineSnapshot::Chat{conversations,..}=>conversations.get(index).map(|c|&c.id),
        OfflineSnapshot::Conversations{records,..}|OfflineSnapshot::ProjectConversations{records,..}=>records.get(index).map(|c|&c.id),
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
pub(crate) fn project_at(snapshot:&OfflineSnapshot,index:usize)->Option<&ai_persistence::ProjectRecord>{
    match snapshot{OfflineSnapshot::Projects{records,..}=>records.get(index).filter(|r|!r.retired),_=>None}
}
pub(crate) fn project_chat_at(snapshot:&OfflineSnapshot,index:usize)->Option<&ConversationId>{
    match snapshot{OfflineSnapshot::ProjectConversations{records,..}=>records.get(index).map(|r|&r.id),_=>None}
}
pub(crate) fn distributed_detail(snapshot:&OfflineSnapshot,index:usize)->Option<OfflineRequest>{
    use ai_persistence::offline_distributed::{NodeView,NodeQuery,DelegationView,DelegationQuery};
    match snapshot{
        OfflineSnapshot::Nodes{view:NodeView::Catalog{rows,..}}=>Some(OfflineRequest::Nodes{query:NodeQuery::Detail{key:rows.get(index)?.key.clone(),after:None}}),
        OfflineSnapshot::Delegation{chat,view:DelegationView::Catalog{rows,..}}=>{let row=rows.get(index)?;Some(OfflineRequest::Delegation{chat:chat.clone(),query:DelegationQuery::Tasks{session:row.session.clone(),run:row.run.clone(),after:0}})},
        _=>None,
    }
}
pub(crate) fn selectable(snapshot:&OfflineSnapshot,index:usize)->bool{
    conversation_at(snapshot,index).is_some()||workspace_at(snapshot,index).is_some()
        ||matches!(snapshot,OfflineSnapshot::Projects{records,..} if records.get(index).is_some())
        ||matches!(snapshot,OfflineSnapshot::Sessions{records,..} if records.get(index).is_some())
        ||authority_detail(snapshot,index).is_some()||provider_detail(snapshot,index).is_some()||distributed_detail(snapshot,index).is_some()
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
        OfflineSnapshot::Chat{chat,after,conversations,titles,messages,..}=>{
            rows.push(format!("{}: {}",tr(l,"Conversation list, first page","Lista de conversaciones, primera página"),conversations.len()));
            for (i,c) in conversations.iter().enumerate(){rows.push(format!("{}{} · {} ms",if selected==Some(i){"▸ "}else{""},display_label(titles,c.id.as_str()),c.created_ms));}
            rows.push(format!("{}: {} · {}: {}",tr(l,"Selected conversation","Conversación seleccionada"),display_label(titles,chat.as_str()),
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
        OfflineSnapshot::Conversations{after,records,titles,..}=>{
            rows.push(format!("{}: {} · {}: {}",tr(l,"Owner conversation catalog","Catálogo de conversaciones del propietario"),records.len(),
                tr(l,"After ID","Después de ID"),after.as_ref().map_or("—",ConversationId::as_str)));
            for (i,c) in records.iter().enumerate(){rows.push(format!("{}{} · {} ms",if selected==Some(i){"▸ "}else{""},display_label(titles,c.id.as_str()),c.created_ms));}
            if records.is_empty(){rows.push(tr(l,"No conversations on this page","No hay conversaciones en esta página").into());}
            rows.push(tr(l,"Select a conversation explicitly to read its history.","Selecciona una conversación explícitamente para consultar su historial.").into());
        }
        OfflineSnapshot::ProjectConversations{project,workspace,records,titles,..}=>{
            rows.push(format!("{}: {} / {} · {}: {}",tr(l,"Project conversations","Conversaciones del proyecto"),workspace.as_str(),project.as_str(),tr(l,"Records","Registros"),records.len()));
            for(i,c)in records.iter().enumerate(){rows.push(format!("{}{} · {} ms",if selected==Some(i){"▸ "}else{""},display_label(titles,c.id.as_str()),c.created_ms));}
            if records.is_empty(){rows.push(tr(l,"No conversations in this page","Sin conversaciones en esta página").into());}
            rows.push(tr(l,"Select a conversation to open its saved history in Chat.","Selecciona una conversación para abrir su historial guardado en Chat.").into());
        }
        OfflineSnapshot::Library{workspace,workspaces,projects,names,models,attachments}=>{
            rows.push(format!("{}: {}",tr(l,"Workspaces, first page","Espacios de trabajo, primera página"),workspaces.len()));
            for (i,w) in workspaces.iter().enumerate(){rows.push(format!("{}{} · {}",if selected==Some(i){"▸ "}else{""},w.id.as_str(),if w.retired{tr(l,"Retired","Retirado")}else{tr(l,"Active","Activo")}));}
            rows.push(format!("{}: {} ({})",tr(l,"Projects in selected workspace","Proyectos del espacio seleccionado"),workspace.as_str(),projects.len()));
            for p in projects{rows.push(format!("{} · {}",display_label(names,p.id.as_str()),if p.retired{tr(l,"Retired","Retirado")}else{tr(l,"Active","Activo")}));}
            rows.push(format!("{}: {}",tr(l,"Saved model revisions (not verified on disk)","Revisiones de modelos guardadas (sin verificar en disco)"),models.records.len()));
            for m in &models.records{rows.push(format!("{} · r{} · {} B",m.key.id,m.key.revision,m.weights_bytes));}
            if models.next.is_some(){rows.push(tr(l,"More saved model revisions exist","Hay más revisiones de modelos guardadas").into());}
            rows.push(format!("{}: {}",tr(l,"Attachments in selected workspace","Adjuntos del espacio seleccionado"),attachments.records.len()));
            for a in &attachments.records{
                let state=if a.revoked_ms.is_some(){tr(l,"Revoked","Revocado")}else{tr(l,"Recorded","Registrado")};
                rows.push(format!("{} · {} · {} B · {state}",a.id,a.media.as_str(),a.bytes));
            }
            if attachments.next.is_some(){rows.push(tr(l,"More saved attachments exist","Hay más adjuntos guardados").into());}
            rows.push(tr(l,"Up to 16 per list; no creation, binding, payload access or runtime activation.","Hasta 16 por lista; sin creación, vinculación, acceso a contenido ni activación de modelos.").into());
        }
        OfflineSnapshot::Workspaces{after,records,..}=>{
            rows.push(format!("{}: {} · {}: {}",tr(l,"Owner workspaces","Espacios del propietario"),records.len(),
                tr(l,"After ID","Después de ID"),after.as_ref().map_or("—",WorkspaceId::as_str)));
            for (i,w) in records.iter().enumerate(){rows.push(format!("{}{} · {}",if selected==Some(i){"▸ "}else{""},w.id.as_str(),if w.retired{tr(l,"Retired","Retirado")}else{tr(l,"Active","Activo")}));}
            if records.is_empty(){rows.push(tr(l,"No workspaces on this page","No hay espacios en esta página").into());}
        }
        OfflineSnapshot::Projects{workspace,after,records,names,..}=>{
            rows.push(format!("{}: {} · {}: {}",tr(l,"Projects in workspace","Proyectos del espacio"),workspace.as_str(),
                tr(l,"After ID","Después de ID"),after.as_ref().map_or("—",|p|p.as_str())));
            for (i,p) in records.iter().enumerate(){rows.push(format!("{}{} · {}",if selected==Some(i){"▸ "}else{""},display_label(names,p.id.as_str()),if p.retired{tr(l,"Retired","Retirado")}else{tr(l,"Active","Activo")}));}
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
        OfflineSnapshot::Authority{chat,view}=>rows.extend(authority_lines(chat,view,l,selected)),
        OfflineSnapshot::Providers{view}=>rows.extend(provider_lines(view,l,selected)),
        OfflineSnapshot::Nodes{view}=>rows.extend(node_lines(view,l,selected)),
        OfflineSnapshot::Delegation{chat,view}=>rows.extend(delegation_lines(chat,view,l,selected)),
        OfflineSnapshot::ProjectRoots{project,records,..}=>{
            rows.push(format!("{}: {}",tr(l,"Recorded roots for project","Raíces registradas del proyecto"),project.as_str()));
            for (id,rev,retired,at) in records{
                rows.push(format!("{id} · r{rev} · {} · {at} ms",if *retired{tr(l,"Retired","Retirada")}else{tr(l,"Recorded active","Activa en registro")}));
            }
            if records.is_empty(){rows.push(tr(l,"No recorded roots","Sin raíces registradas").into());}
            rows.push(tr(l,"No physical path resolution or filesystem access.","Sin resolución de rutas físicas ni acceso a archivos.").into());
        }
        OfflineSnapshot::SnapshotLeases{workspace,page,observed_ms}=>{
            use ai_persistence::TransferStatus::*;
            rows.push(format!("{}: {} · {} ms",tr(l,"Recorded snapshot leases","Reservas registradas de snapshots"),workspace.as_str(),observed_ms));
            for r in &page.records{
                let lease=if r.released_ms.is_some(){tr(l,"Recorded released","Liberación registrada")}else if r.expires_ms<=*observed_ms{tr(l,"Expired, not released","Caducada, no liberada")}else{tr(l,"Unreleased","Sin liberar")};
                let transfer=match r.transfer{Some(Verified)=>tr(l,"Receipt verified in record","Recibo verificado en registro"),Some(Failed)=>tr(l,"Failed receipt","Recibo fallido"),Some(Unknown)=>tr(l,"Unknown receipt","Recibo incierto"),None=>tr(l,"No receipt","Sin recibo")};
                rows.push(format!("{} · {} · {} / {} · {} B · {lease}",r.id,r.revision,r.node.id,r.node.epoch,r.bytes));
                rows.push(format!("{transfer} · {}: {} ms · {}: {} ms",tr(l,"Acquired","Adquirida"),r.acquired_ms,tr(l,"Expires","Caduca"),r.expires_ms));
            }
            if page.records.is_empty(){rows.push(tr(l,"No recorded snapshots","Sin snapshots registrados").into());}
            rows.push(tr(l,"No live transfer, remote file access or release authority.","Sin transferencia viva, acceso remoto a archivos ni autorización de liberación.").into());
        }
        OfflineSnapshot::PatchBundles{workspace,page}=>{
            use ai_persistence::PatchState::*;
            rows.push(format!("{}: {}",tr(l,"Recorded patch bundles","Parches registrados"),workspace.as_str()));
            for r in &page.records{
                let state=match r.state{Unreviewed=>tr(l,"Unreviewed","Sin revisar"),Rejected=>tr(l,"Rejected","Rechazado"),Accepted=>tr(l,"Accepted in record","Aceptado en registro"),
                    ApplyPending=>tr(l,"Apply pending","Aplicación pendiente"),ApplyUnknown=>tr(l,"Apply unknown","Aplicación incierta"),Applied=>tr(l,"Applied in record","Aplicado en registro"),
                    Conflict=>tr(l,"Conflict","Conflicto"),Failed=>tr(l,"Failed","Fallido")};
                rows.push(format!("{} · {state} · {}: {} · {}: {}",r.id,tr(l,"Base revision","Revisión base"),r.base_revision,tr(l,"Result revision","Revisión resultante"),r.result_revision.as_deref().unwrap_or("—")));
            }
            if page.records.is_empty(){rows.push(tr(l,"No recorded patches","Sin parches registrados").into());}
            rows.push(tr(l,"Recorded review is not approval to apply or verified filesystem state.","La revisión registrada no autoriza aplicar ni verifica el estado del sistema de archivos.").into());
        }
        OfflineSnapshot::SavedAttachments{scope:s,page}=>{
            rows.push(format!("{}: {}",tr(l,"Saved attachment metadata","Metadatos de adjuntos guardados"),scope(s)));
            for a in &page.records{
                let state=if a.revoked_ms.is_some(){tr(l,"Revoked","Revocado")}else{tr(l,"Recorded","Registrado")};
                rows.push(format!("{} · {} · {} B · {state} · {} ms",a.id,a.media.as_str(),a.bytes,a.created_ms));
            }
            if page.records.is_empty(){rows.push(tr(l,"No saved attachments in exact scope","Sin adjuntos guardados en el ámbito exacto").into());}
            rows.push(tr(l,"No payload access, export, retrieval or injection.","Sin acceso a contenido, exportación, recuperación ni inyección.").into());
        }
        OfflineSnapshot::Context{view}=>rows.extend(context_lines(view,l)),
        OfflineSnapshot::InstalledModels{page}=>{
            rows.push(tr(l,"Saved model revisions (not verified on disk)","Revisiones de modelos guardadas (sin verificar en disco)").into());
            for m in &page.records{rows.push(format!("{} · r{} · {} B · {} ms",m.key.id,m.key.revision,m.weights_bytes,m.bound_ms));}
            if page.records.is_empty(){rows.push(tr(l,"No saved model bindings","Sin vinculaciones de modelos guardadas").into());}
            rows.push(tr(l,"No runtime activation or physical verification.","Sin activación de modelos ni verificación física.").into());
        }
        OfflineSnapshot::TestJobs{project,page}=>{
            use ai_persistence::TestJobState::*;
            rows.push(format!("{}: {} · {}: {}",tr(l,"Recorded test jobs","Trabajos de testing registrados"),project.as_str(),tr(l,"Records","Registros"),page.records.len()));
            for r in &page.records{
                let state=match r.state{Queued=>tr(l,"Queued","En cola"),Reserved=>tr(l,"Reserved","Reservado"),Running=>tr(l,"Recorded running","Ejecución registrada"),
                    CancelRequested=>tr(l,"Cancellation requested","Cancelación solicitada"),Unknown=>tr(l,"Unknown","Desconocido"),Completed=>tr(l,"Recorded completed","Finalización registrada"),
                    Failed=>tr(l,"Failed","Fallido"),Cancelled=>tr(l,"Cancelled","Cancelado")};
                rows.push(format!("{} · {state} · {}: {} v{} · {}: {}",r.id,tr(l,"Profile","Perfil"),r.profile_id,r.profile_revision,tr(l,"Workspace revision","Revisión del espacio"),r.revision_id));
                rows.push(format!("{}: {} ms · {}: {} ms · {}: {} · {}: {}",tr(l,"Created","Creación"),r.created_ms,tr(l,"Deadline","Límite"),r.deadline_ms,
                    tr(l,"Attempt recorded","Intento registrado"),if r.has_attempt{tr(l,"Yes","Sí")}else{tr(l,"No","No")},tr(l,"Result recorded","Resultado registrado"),if r.has_result{tr(l,"Yes","Sí")}else{tr(l,"No","No")}));
            }
            if page.records.is_empty(){rows.push(tr(l,"No test jobs on this page","Sin trabajos de testing en esta página").into());}
            rows.push(tr(l,"Stored state only; no live process, test success, execution, or cancellation authority.","Solo estado guardado; no implica proceso vivo, éxito, ejecución ni autoridad de cancelación.").into());
        }
        OfflineSnapshot::ProjectMemory{project,consent,observed_ms,records,..}=>{
            use ai_persistence::MemoryKind::*;
            rows.push(format!("{}: {} · {}: {} ms",tr(l,"Project memory metadata","Metadatos de memoria del proyecto"),project.as_str(),tr(l,"Observed at","Observado en"),observed_ms));
            if let Some(c)=consent{
                let state=if c.recorded_ms>*observed_ms{tr(l,"Future dated; not readable","Fecha futura; no consultable")}
                    else if c.enabled{tr(l,"Enabled in record","Habilitado en registro")}else{tr(l,"Disabled in record","Deshabilitado en registro")};
                rows.push(format!("{}: {} · {state} · {} ms",tr(l,"Consent revision","Revisión de consentimiento"),c.revision,c.recorded_ms));
            }else{rows.push(tr(l,"No recorded consent","Sin consentimiento registrado").into());}
            for r in records{
                let kind=match r.kind{Decision=>tr(l,"Decision","Decisión"),Reference=>tr(l,"Reference","Referencia"),Episodic=>tr(l,"Episodic","Episódica"),Semantic=>tr(l,"Semantic","Semántica")};
                rows.push(format!("{} · {kind} · {}: {} · {}: {} · {}: {} ms · {}: {}",r.id,tr(l,"Revision","Revisión"),r.revision,
                    tr(l,"Pinned","Fijada"),if r.pinned{tr(l,"Yes","Sí")}else{tr(l,"No","No")},tr(l,"Recorded","Registrada"),r.recorded_ms,
                    tr(l,"Expires","Caduca"),r.expires_ms.map_or_else(||tr(l,"None","Sin fecha").into(),|v|format!("{v} ms"))));
            }
            if records.is_empty(){rows.push(tr(l,"No eligible memory metadata on this page","Sin metadatos de memoria elegibles en esta página").into());}
            rows.push(tr(l,"Exact current recorded epoch only; no content, model injection, export, or consent mutation.","Solo época registrada actual exacta; sin contenido, inyección al modelo, exportación ni cambios de consentimiento.").into());
        }
        OfflineSnapshot::Extensions{scope:s,page}=>{
            use ai_persistence::ExtensionKind;
            rows.push(format!("{}: {} · {}: {}",tr(l,"Recorded extensions, exact scope","Extensiones registradas, ámbito exacto"),scope(s),tr(l,"Records","Registros"),page.records.len()));
            for r in &page.records{
                let kind=match r.kind{ExtensionKind::Skill=>"skill",ExtensionKind::Connector=>"connector",ExtensionKind::Mcp=>"MCP",ExtensionKind::Extension=>"extension"};
                let state=if let Some(at)=r.retired_ms{format!("{} {at} ms",tr(l,"Retired","Retirada"))}
                    else if let Some(rev)=r.active_revision{format!("{} {rev}",tr(l,"Recorded active revision","Revisión activa registrada"))}
                    else{tr(l,"No active revision recorded","Sin revisión activa registrada").into()};
                rows.push(format!("{} · {kind} · {}: {} · {}: {} · {state}",r.id,tr(l,"Latest revision","Última revisión"),r.revision,tr(l,"Activation version","Versión de activación"),r.activation_version));
            }
            if page.records.is_empty(){rows.push(tr(l,"No recorded extensions on this page","Sin extensiones registradas en esta página").into());}
            rows.push(tr(l,"Declarations only; not inherited, executable, installed on disk, authenticated, or granted.", "Solo declaraciones; no implican herencia, ejecución, instalación física, autenticación ni permisos.").into());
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
fn account_lines(a:&providers::Account,l:Locale,selected:bool)->Vec<String>{
    let mut rows=vec![format!("{}{} / {} · {} · {}",if selected{"▸ "}else{""},a.key.id,a.key.epoch,a.provider.as_str(),a.billing.as_str()),
        format!("{}: {} ms · {}",tr(l,"Recorded binding","Vinculación registrada"),a.bound_ms,
            a.revoked_ms.map_or_else(||tr(l,"No recorded revocation","Sin revocación registrada").into(),|t|format!("{}: {t} ms",tr(l,"Revoked","Revocada"))))];
    if let Some(c)=&a.latest{rows.push(format!("{}: {} · {} · {}: {} ms · {}: {}",
        tr(l,"Latest recorded capability revision","Última revisión de capacidades registrada"),c.revision,c.adapter,
        tr(l,"Observed","Observada"),c.observed_ms,tr(l,"Recorded expiry (epoch ms)","Caducidad registrada (ms epoch)"),c.expires_ms.map_or_else(||"—".into(),|n|n.to_string())));}
    else{rows.push(tr(l,"No capability revision recorded","Sin revisión de capacidades registrada").into());}
    rows
}
fn provider_recovery_label(state:ai_persistence::ProviderSessionState,l:Locale)->&'static str{
    use ai_persistence::ProviderSessionState::*;
    match state{
        Saved=>tr(l,"Saved binding","Vinculación guardada"),
        SessionClosed=>tr(l,"Session closed","Sesión cerrada"),
        AccountRevoked=>tr(l,"Account revoked","Cuenta revocada"),
        CapabilityExpired=>tr(l,"Capability expired","Capacidad caducada"),
        CapabilityChanged=>tr(l,"Capability changed","Capacidad modificada"),
        NotYetObserved=>tr(l,"Not yet observed","Aún no observada"),
        Unavailable=>tr(l,"Unavailable","No disponible"),
    }
}
fn provider_session_lines(s:&providers::Session,l:Locale,selected:bool)->Vec<String>{
    vec![format!("{}{} · {}: {}",if selected{"▸ "}else{""},s.id.as_str(),tr(l,"Conversation","Conversación"),s.chat.as_str()),
        format!("{}: {} ms · {}: {} · {}",tr(l,"Bound","Vinculada"),s.bound_ms,tr(l,"Capability revision","Revisión de capacidades"),s.capability_revision,
            s.closed_ms.map_or_else(||tr(l,"Logically open","Abierta lógicamente").into(),|t|format!("{}: {t} ms",tr(l,"Closed","Cerrada")))),
        format!("{}: {} · {}: {} ms",tr(l,"Saved recovery state (not authenticated)","Estado guardado de recuperación (no autenticado)"),
            provider_recovery_label(s.recovery_state,l),tr(l,"Local observation (epoch)","Observación local (epoch)"),s.observed_ms)]
}
fn provider_lines(v:&providers::View,l:Locale,selected:Option<usize>)->Vec<String>{
    use providers::View;
    let mut rows=Vec::new();
    match v{
        View::Accounts{unrevoked_only,rows:accounts,..}=>{
            rows.push(if *unrevoked_only{tr(l,"Account epochs without recorded revocation","Épocas de cuenta sin revocación registrada")}else{tr(l,"Saved provider account epochs","Épocas de cuenta de proveedor guardadas")}.into());
            for (i,a) in accounts.iter().enumerate(){rows.extend(account_lines(a,l,selected==Some(i)));}
            if accounts.is_empty(){rows.push(tr(l,"No matching account epochs","Sin épocas de cuenta coincidentes").into());}
            else if let Some(i)=selected.filter(|i|*i<accounts.len()){
                rows.push(format!("{}: {}/{} · {}",tr(l,"Selected account epoch","Época de cuenta seleccionada"),i+1,accounts.len(),
                    tr(l,"Inspect detail to read exact bound sessions; selection grants no native action.","Consulta el detalle para leer las sesiones vinculadas exactas; seleccionar no concede acciones nativas.")));
            }else{rows.push(tr(l,"Use Next to inspect an account; no account selected.","Usa Siguiente para consultar una cuenta; ninguna seleccionada.").into());}
        }
        View::Sessions{account,rows:sessions,..}=>{
            rows.extend(account_lines(account,l,false));
            for(i,s)in sessions.iter().enumerate(){rows.extend(provider_session_lines(s,l,selected==Some(i)));}
            if sessions.is_empty(){rows.push(tr(l,"No visible bound sessions","Sin sesiones vinculadas visibles").into());}
        }
        View::Runs{account,session,rows:runs,..}=>{
            rows.extend(account_lines(account,l,false));rows.extend(provider_session_lines(session,l,false));
            for(i,r)in runs.iter().enumerate(){rows.push(format!("{}{} · {}: {} ms · {}: {}",if selected==Some(i){"▸ "}else{""},r.id.as_str(),tr(l,"Turn binding recorded","Vinculación de turno registrada"),r.bound_ms,tr(l,"Usage receipts","Recibos de consumo"),r.receipts));}
            if runs.is_empty(){rows.push(tr(l,"No bound turns","Sin turnos vinculados").into());}
        }
        View::Usage{account,session,run,rows:usage,..}=>{
            rows.extend(account_lines(account,l,false));rows.extend(provider_session_lines(session,l,false));
            rows.push(format!("{}: {} · {}: {}",tr(l,"Run","Ejecución"),run.id.as_str(),tr(l,"Recorded receipts","Recibos registrados"),run.receipts));
            for r in usage{rows.push(format!("#{} · {} · {} · {} · {} ms",r.seq,r.metric.as_str(),r.value.map_or_else(||tr(l,"unknown","desconocido").into(),|n|n.to_string()),
                match r.observation{providers::Observation::Measured=>tr(l,"measured","medido"),providers::Observation::Estimated=>tr(l,"estimated","estimado"),providers::Observation::Unknown=>tr(l,"unknown","desconocido")},r.recorded_ms));}
            if usage.is_empty(){rows.push(tr(l,"No receipts on this page","Sin recibos en esta página").into());}
        }
    }
    rows.push(tr(l,"Historical metadata only. Unrevoked does not mean logged in. Usage receipts may overlap; no totals, quota, price, spend, account switching or current capability inferred.",
        "Solo metadatos históricos. Sin revocación no implica sesión iniciada. Los recibos pueden solaparse; sin totales, cuota, precio, gasto, cambio de cuenta ni capacidades actuales inferidas.").into());
    rows
}
fn yes(l:Locale,b:bool)->&'static str{if b{tr(l,"yes","sí")}else{tr(l,"no","no")}}
fn question_state(l:Locale,s:authority::QuestionState)->&'static str{
    use authority::QuestionState::*;
    match s{Pending=>tr(l,"Pending","Pendiente"),Answered=>tr(l,"Answered","Respondida"),Cancelled=>tr(l,"Cancelled","Cancelada"),Expired=>tr(l,"Expired","Caducada"),Resumed=>tr(l,"Resumed","Reanudada"),Failed=>tr(l,"Failed","Fallida")}
}
fn call_state(l:Locale,s:authority::CallState)->&'static str{
    use authority::CallState::*;
    match s{Pending=>tr(l,"Pending (no event)","Pendiente (sin evento)"),Denied=>tr(l,"Denied","Denegada"),DispatchIntent=>tr(l,"Dispatch intent recorded","Intención de despacho registrada"),Unknown=>tr(l,"Unknown outcome","Resultado desconocido"),Succeeded=>tr(l,"Success recorded","Éxito registrado"),Failed=>tr(l,"Failure recorded","Fallo registrado"),Cancelled=>tr(l,"Cancellation recorded","Cancelación registrada")}
}
fn question_lines(q:&authority::Question,l:Locale,selected:bool)->Vec<String>{
    vec![format!("{}{} · {}",if selected{"▸ "}else{""},q.id,question_state(l,q.state)),
        format!("{}: {} · {}: {} · {}: {}",tr(l,"Run","Ejecución"),q.run.as_str(),tr(l,"Session","Sesión"),q.session.as_str(),tr(l,"Blockers","Bloqueos"),q.blockers),
        format!("{}: {} · {}: {} · {}: {} ms",tr(l,"Answer versions","Versiones de respuesta"),q.answer_versions,tr(l,"Complete recorded","Completa registrada"),yes(l,q.complete),tr(l,"Updated","Actualizada"),q.updated_ms),
        format!("{}: {}",tr(l,"Recorded expiry (epoch ms)","Caducidad registrada (ms epoch)"),q.expires_ms.map_or_else(||"—".into(),|n|n.to_string()))]
}
fn call_lines(c:&authority::Call,l:Locale,selected:bool)->Vec<String>{
    let mut rows=vec![format!("{}{} · {} / {} · {}",if selected{"▸ "}else{""},c.id,c.tool,c.action.as_str(),call_state(l,c.state)),
        format!("{}: {} · {}: {} · {}: {}",tr(l,"Run","Ejecución"),c.run.as_str(),tr(l,"Session","Sesión"),c.session.as_str(),tr(l,"Events","Eventos"),c.events),
        format!("{}: {} ms",tr(l,"Recorded deadline","Plazo registrado"),c.deadline_ms)];
    rows.push(match &c.approval{
        Some(a)=>format!("{}: {} · {}: {} ms",tr(l,"Recorded approval decision","Decisión de aprobación registrada"),match a.decision{authority::ApprovalDecision::Approved=>tr(l,"approved","aprobada"),authority::ApprovalDecision::Denied=>tr(l,"denied","denegada")},tr(l,"Recorded expiry","Caducidad registrada"),a.expires_ms),
        None=>tr(l,"No recorded approval","Sin aprobación registrada").into(),
    });rows
}
fn authority_lines(chat:&ConversationId,v:&authority::View,l:Locale,selected:Option<usize>)->Vec<String>{
    use authority::View;
    let mut rows=vec![format!("{}: {}",tr(l,"Exact conversation","Conversación exacta"),chat.as_str())];
    match v{
        View::Questions{pending_only,rows:qs,..}=>{
            rows.push(if *pending_only{tr(l,"Questions recorded pending (not live)","Preguntas registradas pendientes (no en vivo)")}else{tr(l,"Saved question history","Historial de preguntas guardado")}.into());
            for (i,q) in qs.iter().enumerate(){rows.extend(question_lines(q,l,selected==Some(i)));}
            if qs.is_empty(){rows.push(tr(l,"No matching questions","Sin preguntas coincidentes").into());}
        }
        View::Calls{pending_only,rows:cs,..}=>{
            rows.push(if *pending_only{tr(l,"Calls recorded pending (not actionable)","Llamadas registradas pendientes (no accionables)")}else{tr(l,"Saved tool intent history","Historial de intenciones de herramientas")}.into());
            for (i,c) in cs.iter().enumerate(){rows.extend(call_lines(c,l,selected==Some(i)));}
            if cs.is_empty(){rows.push(tr(l,"No matching tool intents","Sin intenciones coincidentes").into());}
        }
        View::Answers{question,rows:answers,..}=>{
            rows.extend(question_lines(question,l,false));
            for a in answers{rows.push(format!("#{} · {} ms · {}: {}",a.version,a.answered_ms,tr(l,"Complete","Completa"),yes(l,a.complete)));}
            if answers.is_empty(){rows.push(tr(l,"No answer versions on this page","Sin versiones de respuesta en esta página").into());}
        }
        View::Events{call,rows:events,..}=>{
            rows.extend(call_lines(call,l,false));
            for e in events{rows.push(format!("#{} · {} · {} ms · {}: {} · {}: {}",e.sequence,call_state(l,e.state),e.recorded_ms,tr(l,"Approval ref recorded","Ref. de aprobación registrada"),yes(l,e.approval_recorded),tr(l,"Evidence ref recorded","Ref. de evidencia registrada"),yes(l,e.evidence_recorded)));}
            if events.is_empty(){rows.push(tr(l,"No events on this page","Sin eventos en esta página").into());}
        }
    }
    rows.push(tr(l,"Recorded metadata only. No question/answer contents, live expiry decision, policy evaluation, consent, tool call or resume.",
        "Solo metadatos registrados. Sin contenidos de pregunta/respuesta, decisión de caducidad en vivo, evaluación de política, consentimiento, llamada ni reanudación.").into());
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
        assert!(matches!(c.request(Panel::Providers),Some(OfflineRequest::Providers{query:ai_persistence::offline_providers::Query::Accounts{unrevoked_only:false,after:None}})));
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
    #[test]fn project_and_chat_titles_are_inert_in_offline_review()->Result<(),Box<dyn std::error::Error>>{
        let chat=ConversationId::parse("c")?;
        let w=WorkspaceId::parse("w")?;
        let c=OfflineSnapshot::Chat{chat:chat.clone(),after:0,conversations:vec![ai_persistence::ConversationSummary{
            id:chat,created_ms:1,title:Some("Title\u{202e}".into())
        }],titles:[("c".into(),"Title\u{202e}".into())].into_iter().collect(),messages:vec![],next:None};
        let lines=super::lines(&c,Locale::En,None);
        assert!(lines.iter().any(|line|line.contains("Title\\u{202e}")));
        assert!(lines.iter().all(|line|!line.contains('\u{202e}')));
        let library=OfflineSnapshot::Library{workspace:w.clone(),workspaces:vec![],projects:vec![ai_persistence::ProjectRecord{
            id:ai_domain::ProjectId::parse("p")?,workspace:w,retired:false,display_name:"Custom name".into()
        }],names:[("p".into(),"Custom name".into())].into_iter().collect(),models:ai_persistence::InstalledModelPage{records:vec![],next:None},attachments:ai_persistence::SavedAttachmentPage{records:vec![],next:None}};
        assert!(super::lines(&library,Locale::En,None).iter().any(|line|line.contains("Custom name (p)")));
        Ok(())
    }
    #[test]fn library_inventory_labels_do_not_claim_physical_access()->Result<(),Box<dyn std::error::Error>>{
        let artifact=ai_persistence::ScheduleArtifact{id:"reference".into(),hash:[7;32]};
        let snapshot=OfflineSnapshot::Library{workspace:WorkspaceId::parse("w")?,workspaces:vec![],projects:vec![],names:Default::default(),
            models:ai_persistence::InstalledModelPage{records:vec![ai_persistence::InstalledModelReference{
                key:ai_persistence::InstalledModelCursor{id:"model".into(),revision:2},manifest:artifact.clone(),weights:artifact.clone(),
                weights_bytes:1024,bound_ms:1}],next:None},
            attachments:ai_persistence::SavedAttachmentPage{records:vec![ai_persistence::SavedAttachmentReference{
                id:"document".into(),media:ai_persistence::AttachmentMedia::Pdf,bytes:12,created_ms:1,revoked_ms:Some(2),content:artifact
            }],next:None}};
        let en=lines(&snapshot,Locale::En,None);
        assert!(en.iter().any(|r|r.contains("model · r2 · 1024 B")));
        assert!(en.iter().any(|r|r.contains("not verified on disk")));
        assert!(en.iter().any(|r|r.contains("document · pdf · 12 B · Revoked")));
        assert!(lines(&snapshot,Locale::Es,None).iter().any(|r|r.contains("Revocado")));
        assert!(!en.iter().any(|r|r.contains("reference")));
        Ok(())
    }
    #[test]fn preview_is_bounded_and_escaped(){
        let (p,short)=preview("a\n\u{202e}\u{1b}");
        assert!(!short);assert!(!p.chars().any(char::is_control));assert!(p.contains("\\n"));assert!(p.contains("\\u{202e}"));
        let (p,short)=preview(&"é".repeat(200));assert!(short);assert!(p.len()<=256);assert!(p.ends_with('}'));
    }
}

#[cfg(test)]
mod provider_recovery_tests{
    use super::*;
    use ai_persistence::ProviderSessionState::*;
    #[test]
    fn recovery_labels_distinguish_all_states_without_claiming_login(){
        let states=[Saved,SessionClosed,AccountRevoked,CapabilityExpired,CapabilityChanged,NotYetObserved,Unavailable];
        for locale in [Locale::En,Locale::Es]{
            let labels:std::collections::BTreeSet<_>=states.iter().map(|s|provider_recovery_label(*s,locale)).collect();
            assert_eq!(labels.len(),states.len());
            assert!(labels.iter().all(|l|!l.contains("logged in")&&!l.contains("sesión iniciada")));
        }
    }
}

fn node_lines(view:&ai_persistence::offline_distributed::NodeView,l:Locale,selected:Option<usize>)->Vec<String>{
    use ai_persistence::offline_distributed::{NodeView,NodeRow};
    fn state(n:&NodeRow,at:u64,l:Locale)->&'static str{
        if n.revoked_ms.is_some(){tr(l,"Recorded revoked","Revocado en registro")}
        else if n.paired_ms>at{tr(l,"Future dated","Fecha futura")}
        else if n.expires_ms<=at{tr(l,"Expired","Caducado")}
        else{tr(l,"Unexpired declaration","Declaración vigente")}
    }
    let mut rows=vec![tr(l,"Recorded nodes; no live pairing or capacity guarantee","Nodos registrados; sin emparejamiento vivo ni garantía de capacidad").into()];
    match view{
        NodeView::Catalog{rows:nodes,observed_ms,..}=>{
            for (i,n) in nodes.iter().enumerate(){rows.push(format!("{}{} / {} · {} · {} ms",if selected==Some(i){"▸ "}else{""},n.key.id,n.key.epoch,state(n,*observed_ms,l),n.expires_ms));}
            if nodes.is_empty(){rows.push(tr(l,"No recorded nodes","Sin nodos registrados").into());}
        }
        NodeView::Detail{node,inventory,reservations,observed_ms,..}=>{
            rows.push(format!("{} / {} · {} · {} ms",node.key.id,node.key.epoch,state(node,*observed_ms,l),observed_ms));
            if let Some(i)=inventory{
                rows.push(format!("{} {} · {} ms",tr(l,"Recorded inventory revision","Revisión de inventario registrada"),i.revision,i.observed_ms));
                let bytes=|v:Option<u64>|v.map_or_else(||tr(l,"unknown","desconocido").into(),|n|format!("{n} B"));
                for m in &i.domains{rows.push(format!("{} · {:?} · {:?} · {}: {} · {}: {} · {}: {}",m.id,m.kind,m.observation,tr(l,"Installed","Instalada"),bytes(m.installed),tr(l,"Available","Disponible"),bytes(m.available),tr(l,"Reservable","Reservable"),bytes(m.reservable)));}
                for d in &i.devices{rows.push(format!("{} · {:?} · {}: {}",d.id,d.kind,tr(l,"Memory domain","Dominio de memoria"),d.domain.as_deref().unwrap_or("—")));}
            }else{rows.push(tr(l,"No eligible sealed inventory","Sin inventario sellado elegible").into());}
            rows.push(tr(l,"Recorded reservations across all epochs for this node","Reservas registradas de todas las épocas del nodo").into());
            for r in reservations{
                let status=if r.released_ms.is_some(){tr(l,"Recorded released","Liberación registrada")}else if r.expires_ms<=*observed_ms{tr(l,"Expired, not released","Caducada, no liberada")}else{tr(l,"Unreleased","Sin liberar")};
                rows.push(format!("{} · {:?} · epoch {} / rev {} · {} · {} B · {} · {} ms",r.id,r.kind,r.epoch,r.inventory,r.domain,r.bytes,status,r.expires_ms));
            }
        }
    }
    rows
}
fn delegation_lines(chat:&ConversationId,view:&ai_persistence::offline_distributed::DelegationView,l:Locale,selected:Option<usize>)->Vec<String>{
    use ai_persistence::offline_distributed::DelegationView;
    let mut rows=vec![format!("{}: {}",tr(l,"Recorded delegation for conversation","Delegación registrada de conversación"),chat.as_str())];
    match view{
        DelegationView::Catalog{rows:runs,..}=>{
            for(i,r)in runs.iter().enumerate(){rows.push(format!("{}{} · {}: {}",if selected==Some(i){"▸ "}else{""},r.run.as_str(),tr(l,"Session","Sesión"),r.session.as_str()));}
            if runs.is_empty(){rows.push(tr(l,"No delegation runs recorded","Sin ejecuciones de delegación registradas").into());}
        }
        DelegationView::Tasks{session,run,page}=>{
            rows.push(format!("{} / {}",session.as_str(),run.as_str()));
            for task in &page.records{
                rows.push(format!("#{} {} · {:?} · {}: {} · {}: {} ms · {}: {}",task.ordinal,task.id,task.state,tr(l,"Token budget","Presupuesto de tokens"),task.tokens,tr(l,"Deadline","Límite"),task.deadline_ms,tr(l,"Sealed","Sellada"),task.sealed));
                rows.push(format!("{}: {}",tr(l,"Dependencies","Dependencias"),task.dependencies.join(", ")));
            }
        }
    }
    rows.push(tr(l,"Stored state and budgets only, not live execution, usage, or dispatch authority.","Solo estado y presupuestos guardados; sin ejecución viva, consumo ni autorización de despacho.").into());rows
}

fn context_lines(view:&ai_persistence::offline_context::View,l:Locale)->Vec<String>{
    use ai_persistence::{TokenObservation,CompactionMode,CompactionReadiness,ContextChangeKind};
    let tokens=|v:TokenObservation|match v{
        TokenObservation::Unknown=>tr(l,"Unknown","Desconocido").to_owned(),
        TokenObservation::Estimated(n)=>format!("{n} ({})",tr(l,"estimated","estimados")),
        TokenObservation::Measured(n)=>format!("{n} ({})",tr(l,"recorded measured","medidos en registro")),
    };
    let mut rows=vec![format!("{}: {} · {} ms",tr(l,"Saved context for session","Contexto guardado de sesión"),view.session.as_str(),view.observed_ms)];
    if let Some(r)=&view.revision{
        let change=match r.change{Some(ContextChangeKind::Compact)=>tr(l,"Recorded compaction","Compactación registrada"),Some(ContextChangeKind::Undo)=>tr(l,"Recorded undo","Reversión registrada"),None=>tr(l,"Revision","Revisión")};
        rows.push(format!("r{} · {} · {change} · {}: {} · {} ms",r.revision,if r.latest{tr(l,"Latest saved","Última guardada")}else{tr(l,"Historical","Histórica")},
            tr(l,"Parent","Anterior"),r.parent.map_or_else(||"—".into(),|n|n.to_string()),r.sealed_ms));
        rows.push(format!("{}: {} / {} · {}: {}",tr(l,"Input tokens","Tokens de entrada"),tokens(r.total_tokens),r.available_tokens,tr(l,"Members","Elementos"),r.member_count));
        if let TokenObservation::Estimated(n)|TokenObservation::Measured(n)=r.total_tokens{
            // Widen before division; do not cap at 100%, as over-budget is meaningful.
            let tenth=u128::from(n)*1000/u128::from(r.available_tokens.max(1));
            rows.push(format!("{}: {}.{}% · {}",tr(l,"Recorded input occupancy","Ocupación de entrada registrada"),tenth/10,tenth%10,
                if matches!(r.total_tokens,TokenObservation::Estimated(_)){tr(l,"estimated","estimada")}else{tr(l,"recorded measured","medida en registro")}));
        }
        for (i,m) in r.members.iter().enumerate(){rows.push(format!("#{} {} · {}: {} · {}",r.offset+i+1,m.id,tr(l,"Tokens","Tokens"),tokens(m.tokens),
            if m.pinned{tr(l,"Pinned","Fijado")}else{tr(l,"Not pinned","Sin fijar")}));}
    }else{rows.push(tr(l,"No sealed context revision recorded","Sin revisión de contexto sellada registrada").into());}
    if let Some(p)=&view.policy{
        let mode=match p.mode{CompactionMode::Native=>tr(l,"Native","Nativa").into(),CompactionMode::Manual=>tr(l,"Manual","Manual").into(),
            CompactionMode::Absolute(n)=>format!("{n} tokens"),CompactionMode::Percent(n)=>format!("{n}%")};
        rows.push(format!("{} r{} · {mode} · {}",tr(l,"Current recorded compaction policy","Política de compactación registrada actual"),p.revision,
            if p.provider_bound{tr(l,"Provider-bound declaration","Declaración vinculada a proveedor")}else{tr(l,"Local declaration","Declaración local")}));
        rows.push(format!("{}: {} ms · {}: {}% · {}: {}",tr(l,"Cooldown","Espera entre intentos"),p.cooldown_ms,tr(l,"Minimum reduction","Reducción mínima"),p.min_reduction_percent,
            tr(l,"Maximum attempts","Máximo de intentos"),p.max_attempts));
    }else{rows.push(tr(l,"No compaction policy recorded","Sin política de compactación registrada").into());}
    if let Some(a)=&view.assessment{
        let status=match a.readiness{
            CompactionReadiness::Ready=>tr(l,"Policy conditions met (not authorized)","Condiciones de política satisfechas (sin autorización)"),
            CompactionReadiness::NoPolicy=>tr(l,"No policy","Sin política"),CompactionReadiness::Stale=>tr(l,"Stale binding","Vinculación obsoleta"),
            CompactionReadiness::NativeOnly=>tr(l,"Native only","Solo nativa"),CompactionReadiness::ExternalNotIntegrated=>tr(l,"External not integrated","Externa no integrada"),
            CompactionReadiness::UnknownCount=>tr(l,"Unknown count","Recuento desconocido"),CompactionReadiness::ManualOnly=>tr(l,"Manual only","Solo manual"),
            CompactionReadiness::BelowThreshold=>tr(l,"Below threshold","Por debajo del umbral"),CompactionReadiness::InvalidThreshold=>tr(l,"Invalid threshold","Umbral inválido"),
            CompactionReadiness::Pending=>tr(l,"Pending attempt","Intento pendiente"),CompactionReadiness::AlreadyAttempted=>tr(l,"Already attempted","Ya intentada"),
            CompactionReadiness::Cooldown=>tr(l,"Cooldown","Espera"),CompactionReadiness::Exhausted=>tr(l,"Attempts exhausted","Intentos agotados"),
            CompactionReadiness::Clock=>tr(l,"Clock inconsistent","Reloj incoherente"),CompactionReadiness::Busy=>tr(l,"Idleness not established","Reposo no acreditado"),
        };
        rows.push(format!("{}: {status} · {}: {}",tr(l,"Offline assessment","Evaluación offline"),tr(l,"Threshold","Umbral"),a.requested_threshold.map_or_else(||"—".into(),|v|v.to_string())));
    }
    rows.push(tr(l,"Metadata only; no live context, payload, tokenization, idleness or compaction authority.","Solo metadatos; sin contexto vivo, contenido, tokenización, reposo ni autorización para compactar.").into());
    rows
}
