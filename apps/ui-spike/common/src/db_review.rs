//! Explicit Linux offline database observation; separately opted-in lab writes. No IPC.
use crate::{Locale,Panel,catalog_capture::{self,Failure}};
use ai_domain::{ConversationId,WorkspaceId,ProjectId};
use ai_persistence::{OfflineRequest,OfflineSnapshot,PreferenceScope,ResolvedPreference,Setting,Theme,Language,StoreError};
use std::{ffi::OsString,io,path::{Path,PathBuf},sync::atomic::AtomicBool};
#[derive(Clone)]
pub(crate) struct Config{directory:PathBuf,workspace:WorkspaceId,chat:ConversationId,after:u64,project:Option<ProjectId>,write_lab:bool}
impl Config{
    pub(crate) fn path(&self)->&PathBuf{&self.directory}
    pub(crate) fn write_lab(&self)->bool{self.write_lab}
    pub(crate) fn chat(&self)->&ConversationId{&self.chat}
    pub(crate) fn workspace(&self)->&WorkspaceId{&self.workspace}
    pub(crate) fn project(&self)->Option<&ProjectId>{self.project.as_ref()}
    pub(crate) fn select_chat(&mut self,chat:ConversationId){self.chat=chat;self.after=0;}
    pub(crate) fn select_workspace(&mut self,workspace:WorkspaceId){self.workspace=workspace;self.project=None;}
    pub(crate) fn select_project(&mut self,project:ProjectId){self.project=Some(project);}
    pub(crate) fn clear_project(&mut self){self.project=None;}
    pub(crate) fn preference_scope(&self)->PreferenceScope{self.project.clone().map(PreferenceScope::Project).unwrap_or_else(||PreferenceScope::Workspace(self.workspace.clone()))}
    pub(crate) fn request(&self,p:Panel)->Option<OfflineRequest>{match p{
        Panel::Chat=>Some(OfflineRequest::Chat{chat:self.chat.clone(),after:self.after}),
        Panel::Library=>Some(OfflineRequest::Library{workspace:self.workspace.clone()}),
        Panel::Settings=>Some(OfflineRequest::Preferences{scope:self.preference_scope()}),
        _=>None
    }}
}
/// Operator-supplied mapping only. Catalog IDs and model text are never paths.
#[derive(Clone,PartialEq,Eq)]
pub(crate) struct FileBinding{
    pub workspace:WorkspaceId,pub project:Option<ProjectId>,
    pub root:PathBuf,pub control:PathBuf,pub write_lab:bool,
}
impl FileBinding{
    pub(crate) fn label(&self)->String{
        match &self.project{
            Some(p)=>format!("{}/{}",self.workspace.as_str(),p.as_str()),
            None=>self.workspace.as_str().to_owned(),
        }
    }
}
const MAX_FILE_BINDINGS:usize=16;
const MAX_BINDINGS_BYTES:usize=64*1024;
fn invalid_binding()->io::Error{io::Error::new(io::ErrorKind::InvalidInput,
    "project mappings require explicit scope, existing canonical non-overlapping root/control and read or write-lab mode")}
fn binding_path(arg:&OsString)->io::Result<PathBuf>{
    let p=PathBuf::from(arg);
    if !p.is_absolute()||p.components().any(|c|matches!(c,std::path::Component::ParentDir))||
        std::fs::canonicalize(&p)?!=p||!std::fs::symlink_metadata(&p)?.is_dir(){return Err(invalid_binding());}
    Ok(p)
}
fn overlap(a:&Path,b:&Path)->bool{a.starts_with(b)||b.starts_with(a)}
fn push_binding(bindings:&mut Vec<FileBinding>,group:&[OsString])->io::Result<()>{
    let [mode,w,p,source,ctl]=group else{return Err(invalid_binding());};
    let write_lab=match mode.to_str(){Some("--project-files")=>false,Some("--project-files-write-lab")=>true,_=>return Err(invalid_binding())};
    let workspace=WorkspaceId::parse(w.to_str().ok_or_else(invalid_binding)?).map_err(|_|invalid_binding())?;
    let project=if p=="-"{None}else{Some(ProjectId::parse(p.to_str().ok_or_else(invalid_binding)?).map_err(|_|invalid_binding())?)};
    let root=binding_path(source)?;let control=binding_path(ctl)?;
    if bindings.len()>=MAX_FILE_BINDINGS||overlap(&root,&control)||bindings.iter().any(|b|
        (b.workspace==workspace&&b.project==project)||
        [&b.root,&b.control].iter().any(|old|overlap(old,&root)||overlap(old,&control))){return Err(invalid_binding());}
    bindings.push(FileBinding{workspace,project,root,control,write_lab});Ok(())
}
// A configuration file is explicit operator input, not a catalog record,
// captured output, model instruction, database path or automatically loaded file.
fn read_binding_file(path:&Path,bindings:&mut Vec<FileBinding>,cancel:&AtomicBool)->io::Result<()>{
    use std::os::unix::fs::MetadataExt;
    if !path.is_absolute()||std::fs::canonicalize(path)?!=path{return Err(invalid_binding());}
    let meta=std::fs::symlink_metadata(path)?;
    if !meta.is_file()||meta.mode()&0o077!=0||meta.nlink()!=1{return Err(invalid_binding());}
    let raw=catalog_capture::read_bytes(path,MAX_BINDINGS_BYTES,cancel).map_err(|_|invalid_binding())?;
    parse_binding_text(path,&raw,bindings)
}
fn parse_binding_text(path:&Path,raw:&[u8],bindings:&mut Vec<FileBinding>)->io::Result<()>{
    if raw.len()>MAX_BINDINGS_BYTES||raw.is_empty()||!raw.ends_with(b"\n"){return Err(invalid_binding());}
    let text=std::str::from_utf8(raw).map_err(|_|invalid_binding())?;
    let mut lines=text.split_terminator('\n');
    if lines.next()!=Some("rust-ai-project-files-v1"){return Err(invalid_binding());}
    for line in lines{
        let fields:Vec<_>=line.split('\t').collect();
        let [mode,w,p,root,control]=fields.as_slice()else{return Err(invalid_binding());};
        let mode=match *mode{"read"=>"--project-files","write-lab"=>"--project-files-write-lab",_=>return Err(invalid_binding())};
        if fields.iter().any(|v|v.is_empty()||v.chars().any(char::is_control)){return Err(invalid_binding());}
        let group=[mode,*w,*p,*root,*control].map(OsString::from);
        push_binding(bindings,&group)?;
    }
    if bindings.iter().any(|b|path.starts_with(&b.root)||path.starts_with(&b.control)){return Err(invalid_binding());}
    Ok(())
}
pub(crate) fn split_file_bindings(mut args:Vec<OsString>)->io::Result<(Vec<OsString>,Vec<FileBinding>)>{
    let Some(i)=args.iter().position(|a|a=="--project-files"||a=="--project-files-write-lab"||a=="--project-files-config"||a=="--project-files-config-write-lab"||a=="--project-files-config-edit-lab")else{return Ok((args,Vec::new()));};
    if i==0{return Err(invalid_binding());}
    let tail=args.split_off(i);
    let mut bindings=Vec::new();
    if tail.first().is_some_and(|a|a=="--project-files-config"||a=="--project-files-config-write-lab"||a=="--project-files-config-edit-lab"){
        let [_,path]=tail.as_slice()else{return Err(invalid_binding());};
        read_binding_file(&PathBuf::from(path),&mut bindings,&AtomicBool::new(false))?;
    }else{
        if tail.len()%5!=0||tail.len()/5>MAX_FILE_BINDINGS{return Err(invalid_binding());}
        for group in tail.chunks_exact(5){push_binding(&mut bindings,group)?;}
    }
    Ok((args,bindings))
}
#[derive(Clone)]
pub(crate) struct MappingSource{pub path:PathBuf,pub instance:PathBuf,pub fixtures:PathBuf,pub session:Option<PathBuf>}
impl MappingSource{
    pub(crate) fn save_restrictions(&self,before:&[FileBinding],after:&[FileBinding])->Result<Vec<FileBinding>,Failure>{self.save_reviewed(before,after,false)}
    pub(crate) fn review_text(&self,text:&str,cancel:&AtomicBool)->Result<Vec<FileBinding>,Failure>{
        catalog_capture::check(cancel)?;let mut bindings=Vec::new();
        parse_binding_text(&self.path,text.as_bytes(),&mut bindings).map_err(|_|Failure::Invalid)?;
        validate_binding_isolation(&bindings,&self.instance,&self.fixtures,self.session.as_deref()).map_err(|_|Failure::UnsafeFile)?;
        catalog_capture::check(cancel)?;Ok(bindings)
    }
    pub(crate) fn save_reviewed(&self,before:&[FileBinding],after:&[FileBinding],allow_edit:bool)->Result<Vec<FileBinding>,Failure>{
        use std::{fs::{self,OpenOptions,File},io::Write,os::unix::fs::{MetadataExt,OpenOptionsExt}};
        let flag=AtomicBool::new(false);
        // Only remove an existing association or reduce its authority.
        if before==after||(!allow_edit&&after.iter().any(|b|!before.iter().any(|old|old.workspace==b.workspace&&old.project==b.project&&old.root==b.root&&old.control==b.control&&(!b.write_lab||old.write_lab)))){return Err(Failure::Invalid);}
        let parent=self.path.parent().ok_or(Failure::UnsafeFile)?;
        if self.path.starts_with(&self.instance)||self.path.starts_with(&self.fixtures)||self.session.as_ref().is_some_and(|p|self.path.starts_with(p)){return Err(Failure::UnsafeFile);}
        let safe=||->Result<(),Failure>{
            if fs::canonicalize(parent).map_err(|_|Failure::UnsafeFile)?!=parent||fs::canonicalize(&self.path).map_err(|_|Failure::UnsafeFile)?!=self.path{return Err(Failure::UnsafeFile);}
            let p=fs::symlink_metadata(parent).map_err(|_|Failure::Io)?;let m=fs::symlink_metadata(&self.path).map_err(|_|Failure::Io)?;
            if !p.is_dir()||p.mode()&0o077!=0||!m.is_file()||m.nlink()!=1||m.mode()&0o077!=0||m.uid()!=p.uid(){return Err(Failure::UnsafeFile);}
            Ok(())
        };
        safe()?;if self.read(&flag)?!=before{return Err(Failure::Changed);}
        let mut content=String::from("rust-ai-project-files-v1\n");
        for b in after{
            let fields=[if b.write_lab{"write-lab"}else{"read"},b.workspace.as_str(),b.project.as_ref().map_or("-",|p|p.as_str()),b.root.to_str().ok_or(Failure::Invalid)?,b.control.to_str().ok_or(Failure::Invalid)?];
            if fields.iter().any(|s|s.is_empty()||s.chars().any(char::is_control)){return Err(Failure::Invalid);}
            content.push_str(&fields.join("\t"));content.push('\n');
        }
        if self.review_text(&content,&flag)?!=after{return Err(Failure::Invalid);}
        let tmp=parent.join(generated_id(".rust-ai-mappings")?);
        let mut file=OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp).map_err(|_|Failure::Io)?;
        let result=(||{
            file.write_all(content.as_bytes()).map_err(|_|Failure::Io)?;file.sync_all().map_err(|_|Failure::Io)?;drop(file);
            safe()?;if self.read(&flag)?!=before||self.review_text(&content,&flag)?!=after{return Err(Failure::Changed);}
            // Atomic replacement in a private directory; not an atomic compare-and-swap against other writers.
            fs::rename(&tmp,&self.path).map_err(|_|Failure::Io)?;
            File::open(parent).and_then(|d|d.sync_all()).map_err(|_|Failure::Io)?;
            let observed=self.read(&flag)?;if observed!=after{return Err(Failure::Changed);}Ok(observed)
        })();
        if result.is_err(){let _=fs::remove_file(&tmp);}result
    }
    pub(crate) fn read(&self,cancel:&AtomicBool)->Result<Vec<FileBinding>,Failure>{
        catalog_capture::check(cancel)?;
        let mut bindings=Vec::new();
        read_binding_file(&self.path,&mut bindings,cancel).map_err(|_|Failure::Invalid)?;
        validate_binding_isolation(&bindings,&self.instance,&self.fixtures,self.session.as_deref()).map_err(|_|Failure::UnsafeFile)?;
        catalog_capture::check(cancel)?;Ok(bindings)
    }
}
pub(crate) fn validate_binding_isolation(bindings:&[FileBinding],instance:&Path,fixtures:&Path,session:Option<&Path>)->io::Result<()>{
    if bindings.is_empty(){return Ok(());}
    let instance=std::fs::canonicalize(instance)?;
    let fixtures=std::fs::canonicalize(fixtures)?;
    let session=session.map(std::fs::canonicalize).transpose()?;
    for b in bindings{
        for path in [&b.root,&b.control]{
            if overlap(path,&instance)||overlap(path,&fixtures)||session.as_ref().is_some_and(|s|overlap(path,s)){
                return Err(invalid_binding());
            }
        }
    }
    Ok(())
}
pub(crate) fn supports(p:Panel)->bool{matches!(p,Panel::Chat|Panel::Library|Panel::Settings)}
pub(crate) fn split_startup_args(mut args:Vec<OsString>)->io::Result<(Vec<OsString>,Option<Config>)>{
    let positions:Vec<_>=args.iter().enumerate().filter_map(|(i,a)|(a=="--offline-db"||a=="--offline-db-write-lab").then_some(i)).collect();
    if positions.is_empty(){return Ok((args,None));}
    let i=positions[0];
    let invalid=||io::Error::new(io::ErrorKind::InvalidInput,"--offline-db or --offline-db-write-lab requires absolute instance directory, workspace ID, chat ID and cursor");
    if positions.len()!=1||i==0||i.checked_add(5)!=Some(args.len()){return Err(invalid());}
    let tail=args.split_off(i);
    let [mode,dir,w,c,a]=tail.as_slice()else{return Err(invalid());};
    let write_lab=mode=="--offline-db-write-lab";
    let directory=PathBuf::from(dir);
    if !directory.is_absolute(){return Err(invalid());}
    let workspace=WorkspaceId::parse(w.to_str().ok_or_else(invalid)?).map_err(|_|invalid())?;
    let chat=ConversationId::parse(c.to_str().ok_or_else(invalid)?).map_err(|_|invalid())?;
    let after=a.to_str().filter(|s|!s.is_empty()&&s.len()<=19&&s.bytes().all(|b|b.is_ascii_digit()))
        .and_then(|s|s.parse::<i64>().ok()).and_then(|n|u64::try_from(n).ok()).ok_or_else(invalid)?;
    Ok((args,Some(Config{directory,workspace,chat,after,project:None,write_lab})))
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
/// Immutable, window-issued preflight for a single already reviewed local operation.
pub(crate) struct OperationScope{
    pub directory:PathBuf,pub binding:FileBinding,pub chat:Option<ConversationId>,pub source:Option<MappingSource>,
    pub observed:std::time::Instant,pub blocked:std::sync::Arc<AtomicBool>,pub revoked:std::sync::Arc<AtomicBool>,
}
impl OperationScope{
    pub(crate) fn verify(&self,root:&Path,control:Option<&Path>,write:bool,cancel:&AtomicBool)->Result<(),Failure>{
        use std::sync::atomic::Ordering;
        catalog_capture::check(cancel)?;
        if self.blocked.load(Ordering::Acquire)||self.revoked.load(Ordering::Acquire)||self.observed.elapsed()>=std::time::Duration::from_secs(120){return Err(Failure::Changed);}
        if root!=self.binding.root||control.is_some_and(|p|p!=self.binding.control)||(write&&!self.binding.write_lab){return Err(Failure::Invalid);}
        let result=verify_activation(&self.directory,self.binding.clone(),self.chat.clone(),self.source.clone(),cancel).map(|_|());
        if let Err(f)=result{
            if f!=Failure::Cancelled{self.blocked.store(true,Ordering::Release);}
            if matches!(f,Failure::Invalid|Failure::Changed|Failure::UnsafeFile){self.revoked.store(true,Ordering::Release);}
        }
        result?;
        if self.revoked.load(Ordering::Acquire)||self.blocked.load(Ordering::Acquire)||self.observed.elapsed()>=std::time::Duration::from_secs(120){return Err(Failure::Changed);}
        catalog_capture::check(cancel)
    }
}
pub(crate) fn verify_activation(dir:&Path,binding:FileBinding,chat:Option<ConversationId>,source:Option<MappingSource>,cancel:&AtomicBool)->Result<FileBinding,Failure>{
    let validate_paths=||->Result<(),Failure>{
        for path in [&binding.root,&binding.control]{binding_path(&path.as_os_str().to_owned()).map_err(|_|Failure::UnsafeFile)?;}
        if overlap(&binding.root,&binding.control){return Err(Failure::UnsafeFile);}
        if let Some(source)=&source{if !source.read(cancel)?.contains(&binding){return Err(Failure::Changed);}}
        Ok(())
    };
    validate_paths()?;
    let request=OfflineRequest::MappingScope{workspace:binding.workspace.clone(),project:binding.project.clone(),chat:chat.clone()};
    match run(dir,request,cancel)?{
        OfflineSnapshot::MappingScope{workspace,project,chat:observed} if workspace==binding.workspace&&project==binding.project&&observed==chat=>{},
        _=>return Err(Failure::Invalid),
    }
    validate_paths()?;catalog_capture::check(cancel)?;Ok(binding)
}
pub(crate) fn mutate(dir:&Path,operation:ai_persistence::OfflineMutation)->Result<(),Failure>{
    let rt=tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_|Failure::Io)?;
    rt.block_on(ai_persistence::mutate_existing(dir,operation)).map_err(error)
}
pub(crate) fn generated_id(prefix:&str)->Result<String,Failure>{
    let mut bytes=[0u8;16];getrandom::fill(&mut bytes).map_err(|_|Failure::Io)?;
    let suffix:String=bytes.iter().map(|b|format!("{b:02x}")).collect();
    Ok(format!("{prefix}-{suffix}"))
}
pub(crate) fn mutation_label(op:&ai_persistence::OfflineMutation,l:Locale)->String{
    use ai_persistence::OfflineMutation as M;
    match op{
        M::CreateChat{chat}=>format!("{}: {}",tr(l,"Create conversation","Crear conversación"),chat.as_str()),
        M::CreateWorkspace{workspace}=>format!("{}: {}",tr(l,"Create workspace","Crear espacio"),workspace.as_str()),
        M::CreateProject{workspace,project}=>format!("{}: {}/{}",tr(l,"Create project","Crear proyecto"),workspace.as_str(),project.as_str()),
        M::BindProject{chat,workspace,project}=>format!("{}: {} → {}/{}",tr(l,"Bind conversation to project","Vincular conversación al proyecto"),chat.as_str(),workspace.as_str(),project.as_str()),
        M::AppendUserMessage{chat,message,body}=>format!("{}: {} · {} · {} {}",
            tr(l,"Store user message locally; no provider request","Guardar mensaje de usuario localmente; sin petición a proveedor"),
            chat.as_str(),message.as_str(),body.len(),tr(l,"bytes","bytes")),
        M::DeleteChat{chat}=>format!("{}: {}",tr(l,"Logically delete conversation and its messages (not physical erasure)","Eliminar lógicamente conversación y mensajes (no borrado físico)"),chat.as_str()),
        M::RetireWorkspace{workspace}=>format!("{}: {}",tr(l,"Retire workspace","Retirar espacio"),workspace.as_str()),
        M::RetireProject{workspace,project}=>format!("{}: {}/{}",tr(l,"Retire project","Retirar proyecto"),workspace.as_str(),project.as_str()),
        M::SetPreference{scope:s,setting}=>format!("{}: {} · {}",tr(l,"Set override","Guardar preferencia específica"),scope(s),setting_label(*setting)),
        M::ClearPreference{scope:s,key}=>format!("{}: {} · {}",tr(l,"Clear override; inherit","Quitar preferencia específica; heredar"),scope(s),match key{ai_persistence::SettingKey::Theme=>"theme",ai_persistence::SettingKey::Language=>"language"}),
    }
}
fn tr(l:Locale,en:&'static str,es:&'static str)->&'static str{match l{Locale::En=>en,Locale::Es=>es}}
fn scope(s:&PreferenceScope)->String{match s{
    PreferenceScope::Global=>"global".into(),PreferenceScope::Workspace(i)=>format!("workspace/{}",i.as_str()),
    PreferenceScope::Project(i)=>format!("project/{}",i.as_str()),PreferenceScope::Session(i)=>format!("session/{}",i.as_str())
}}
fn setting_label(setting:Setting)->&'static str{
    match setting{Setting::Theme(Theme::System)=>"theme=system",Setting::Theme(Theme::Light)=>"theme=light",Setting::Theme(Theme::Dark)=>"theme=dark",Setting::Language(Language::English)=>"language=en",Setting::Language(Language::Spanish)=>"language=es"}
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
// Bounded reversible ASCII projection. Never split a scalar or escape token.
pub(crate) fn body_page(body:&str,start:usize)->Option<(Vec<String>,usize)>{
    if start>=body.len()||!body.is_char_boundary(start){return None;}
    let mut lines=Vec::new();let mut line=String::new();let mut end=start;
    for ch in body[start..].chars(){
        let token=ch.escape_default().to_string();
        if line.len()+token.len()>96{
            lines.push(std::mem::take(&mut line));
            if lines.len()==6{break;}
        }
        line.push_str(&token);end+=ch.len_utf8();
    }
    if !line.is_empty(){lines.push(line);}
    Some((lines,end))
}
pub(crate) fn body_previous(body:&str,start:usize)->Option<usize>{
    if start==0||start>=body.len()||!body.is_char_boundary(start){return None;}
    let mut at=0;
    while let Some((_,end))=body_page(body,at){
        if end==start{return Some(at);}
        if end<=at||end>start{return None;}
        at=end;
    }
    None
}
// Reuse existing bounded inert parser. Directional/format controls stay
// in escaped source rather than acquiring misleading rendered semantics.
pub(crate) fn message_markdown(message:&ai_persistence::HistoryMessage)->Option<Vec<crate::Block>>{
    if message.body.chars().any(|c|matches!(c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')){return None;}
    let role=match message.role{ai_persistence::MessageRole::User=>crate::ChatRole::User,ai_persistence::MessageRole::Assistant=>crate::ChatRole::Assistant};
    match crate::ChatMessage::new(role,&message.body).ok()?.markdown{
        crate::Markdown::Rendered(blocks)=>Some(blocks),
        crate::Markdown::SourceOnly=>None,
    }
}
pub(crate) fn reuse_message(message:&ai_persistence::HistoryMessage,quote:bool,nonempty:bool)->Option<String>{
    if message.body.trim().is_empty()||message.body.len()>crate::MAX_DRAFT_BYTES{return None;}
    if !quote{
        return (message.role==ai_persistence::MessageRole::User).then(||message.body.clone());
    }
    let mut out=if nonempty{"\n\n".to_owned()}else{String::new()};
    out.push_str(&format!("> [{} #{}]\n",message.role.as_str(),message.sequence));
    for line in message.body.replace("\r\n","\n").split('\n'){
        if out.len().checked_add(line.len())?.checked_add(3)?>crate::MAX_DRAFT_BYTES{return None;}
        out.push_str("> ");out.push_str(line);out.push('\n');
    }
    Some(out)
}
pub(crate) fn body_lines(message:&ai_persistence::HistoryMessage,start:usize,l:Locale)->Vec<String>{
    let Some((parts,end))=body_page(&message.body,start)else{return Vec::new();};
    let mut rows=vec![format!("#{} · {} · {}",message.sequence,message.id.as_str(),message.role.as_str()),
        format!("{}: {}–{} / {}",tr(l,"UTF-8 bytes","Bytes UTF-8"),start,end,message.body.len())];
    rows.extend(parts);
    rows.push(tr(l,"Full escaped text, paged; concatenate body lines without separators. No execution or reuse.",
        "Texto escapado íntegro, paginado; concatena las líneas del cuerpo sin separadores. Sin ejecución ni reutilización.").into());
    rows
}
pub(crate) fn lines(snapshot:&OfflineSnapshot,l:Locale)->Vec<String>{
    let mut rows=Vec::new();
    match snapshot{
        OfflineSnapshot::Chat{chat,after,conversations,messages,project}=>{
            rows.push(format!("{}: {}",tr(l,"Conversation list, first page","Lista de conversaciones, primera página"),conversations.len()));
            for c in conversations{rows.push(format!("{} · {} ms",c.id.as_str(),c.created_ms));}
            rows.push(format!("{}: {} · {}: {}",tr(l,"Selected conversation","Conversación seleccionada"),chat.as_str(),
                tr(l,"After sequence","Después de secuencia"),after));
            rows.push(match project{
                Some(p)=>format!("{}: {}/{}",tr(l,"Recorded project binding","Vínculo de proyecto registrado"),p.workspace.as_str(),p.project.as_str()),
                None=>tr(l,"No recorded project binding","Sin vínculo de proyecto registrado").into(),
            });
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
        OfflineSnapshot::MappingScope{workspace,project,chat}=>{
            rows.push(format!("{}: {} / {} / {}",tr(l,"Verified local scope","Ámbito local comprobado"),workspace.as_str(),project.as_ref().map(|p|p.as_str()).unwrap_or("—"),chat.as_ref().map(|c|c.as_str()).unwrap_or("—")));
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
    #[test]fn write_mode_requires_explicit_alternative_flag()->io::Result<()>{
        let dir=tempfile::tempdir()?;
        let mut args=vec!["fixtures".into(),"--offline-db".into(),dir.path().as_os_str().to_owned(),"w".into(),"c".into(),"0".into()];
        let (_,Some(c))=split_startup_args(args.clone())?else{panic!("missing configuration");};
        assert!(!c.write_lab());args[1]="--offline-db-write-lab".into();
        let (_,Some(c))=split_startup_args(args.clone())?else{panic!("missing configuration");};
        assert!(c.write_lab());args.push("--offline-db".into());assert!(split_startup_args(args).is_err());Ok(())
    }
    #[test]fn explicit_file_bindings_refuse_duplicate_scope_and_overlapping_paths()->io::Result<()>{
        let dir=tempfile::tempdir()?;let base=std::fs::canonicalize(dir.path())?;
        let root=base.join("source");let control=base.join("control");
        std::fs::create_dir(&root)?;std::fs::create_dir(&control)?;
        let mut args=vec!["fixtures".into(),"--project-files".into(),"w".into(),"p".into(),root.as_os_str().to_owned(),control.as_os_str().to_owned()];
        let (remaining,b)=split_file_bindings(args.clone())?;
        assert_eq!(remaining,vec![OsString::from("fixtures")]);assert_eq!(b.len(),1);assert_eq!(b[0].label(),"w/p");
        args.extend_from_within(1..);assert!(split_file_bindings(args).is_err());
        let nested=root.join("nested");std::fs::create_dir(&nested)?;
        assert!(split_file_bindings(vec!["fixtures".into(),"--project-files".into(),"w".into(),"-".into(),root.into_os_string(),nested.into_os_string()]).is_err());Ok(())
    }
    #[test]fn mapping_modes_and_private_configuration_do_not_leak_write_authority()->io::Result<()>{
        use std::os::unix::fs::PermissionsExt;
        let dir=tempfile::tempdir()?;let base=std::fs::canonicalize(dir.path())?;
        let root=base.join("read");let control=base.join("read-ctl");
        let writable=base.join("write");let write_ctl=base.join("write-ctl");
        for p in [&root,&control,&writable,&write_ctl]{std::fs::create_dir(p)?;}
        let manifest=base.join("mappings.tsv");
        let text=format!("rust-ai-project-files-v1\nread\tw\t-\t{}\t{}\nwrite-lab\tw\tp\t{}\t{}\n",root.display(),control.display(),writable.display(),write_ctl.display());
        std::fs::write(&manifest,&text)?;std::fs::set_permissions(&manifest,std::fs::Permissions::from_mode(0o600))?;
        let args=vec!["fixtures".into(),"--project-files-config".into(),manifest.as_os_str().to_owned()];
        let (_,b)=split_file_bindings(args.clone())?;
        assert_eq!(b.len(),2);assert!(!b[0].write_lab);assert!(b[1].write_lab);
        let fixture=base.join("fixture");let instance=base.join("db");
        std::fs::create_dir(&fixture)?;std::fs::create_dir(&instance)?;
        assert!(validate_binding_isolation(&b,&instance,&fixture,None).is_ok());
        assert!(validate_binding_isolation(&b,&root,&fixture,None).is_err());
        assert!(validate_binding_isolation(&b,&instance,&fixture,Some(&write_ctl)).is_err());
        std::fs::set_permissions(&manifest,std::fs::Permissions::from_mode(0o644))?;
        assert!(split_file_bindings(args.clone()).is_err());
        std::fs::set_permissions(&manifest,std::fs::Permissions::from_mode(0o600))?;
        std::fs::write(&manifest,text.replace("write-lab","write"))?;
        assert!(split_file_bindings(args).is_err());
        let (_,b)=split_file_bindings(vec!["fixtures".into(),"--project-files-write-lab".into(),"w".into(),"p".into(),writable.into_os_string(),write_ctl.into_os_string()])?;
        assert!(b[0].write_lab);Ok(())
    }
    #[test]fn mapping_save_restricts_authority_and_checks_observed_manifest()->io::Result<()>{
        use std::os::unix::fs::PermissionsExt;
        let dir=tempfile::tempdir()?;let base=std::fs::canonicalize(dir.path())?;
        std::fs::set_permissions(&base,std::fs::Permissions::from_mode(0o700))?;
        let instance=base.join("db");let fixtures=base.join("fixtures");let root=base.join("root");let control=base.join("control");
        for p in [&instance,&fixtures,&root,&control]{std::fs::create_dir(p)?;}
        let path=base.join("mappings.tsv");std::fs::write(&path,format!("rust-ai-project-files-v1\nwrite-lab\tw\t-\t{}\t{}\n",root.display(),control.display()))?;
        std::fs::set_permissions(&path,std::fs::Permissions::from_mode(0o600))?;
        let source=MappingSource{path,instance,fixtures,session:None};let flag=AtomicBool::new(false);
        let old=source.read(&flag).map_err(|_|io::Error::other("read"))?;let mut reduced=old.clone();reduced[0].write_lab=false;
        assert!(source.save_restrictions(&old,&reduced).is_ok_and(|v|v==reduced));
        assert!(source.save_restrictions(&reduced,&old).is_err());assert!(source.save_restrictions(&old,&[]).is_err());
        assert!(source.save_restrictions(&reduced,&[]).is_ok_and(|v|v.is_empty()));Ok(())
    }
    #[test]fn full_mapping_edit_requires_explicit_mode_and_valid_paths()->io::Result<()>{
        use std::os::unix::fs::PermissionsExt;
        let dir=tempfile::tempdir()?;let base=std::fs::canonicalize(dir.path())?;std::fs::set_permissions(&base,std::fs::Permissions::from_mode(0o700))?;
        let instance=base.join("db");let fixtures=base.join("fixtures");let root=base.join("root");let control=base.join("control");
        for p in [&instance,&fixtures,&root,&control]{std::fs::create_dir(p)?;}
        let path=base.join("map.tsv");std::fs::write(&path,"rust-ai-project-files-v1\n")?;std::fs::set_permissions(&path,std::fs::Permissions::from_mode(0o600))?;
        let source=MappingSource{path,instance,fixtures,session:None};let flag=AtomicBool::new(false);
        let text=format!("rust-ai-project-files-v1\nwrite-lab\tw\tp\t{}\t{}\n",root.display(),control.display());
        let after=source.review_text(&text,&flag).map_err(|_|io::Error::other("review"))?;
        assert!(source.save_restrictions(&[],&after).is_err());assert!(source.save_reviewed(&[],&after,true).is_ok_and(|b|b==after));
        assert!(source.review_text(&format!("{text}{}",text.lines().nth(1).unwrap_or_default()),&flag).is_err());Ok(())
    }
    #[test]fn reload_mapping_source_can_remove_all_but_refuses_protected_paths()->io::Result<()>{
        use std::os::unix::fs::PermissionsExt;
        let temp=tempfile::tempdir()?;let base=std::fs::canonicalize(temp.path())?;
        let instance=base.join("db");let fixtures=base.join("fixtures");let control=base.join("control");
        for p in [&instance,&fixtures,&control]{std::fs::create_dir(p)?;}
        let path=base.join("mappings.tsv");std::fs::write(&path,"rust-ai-project-files-v1\n")?;
        std::fs::set_permissions(&path,std::fs::Permissions::from_mode(0o600))?;
        let source=MappingSource{path:path.clone(),instance:instance.clone(),fixtures,session:None};
        let cancel=AtomicBool::new(false);assert!(source.read(&cancel).is_ok_and(|b|b.is_empty()));
        std::fs::write(&path,format!("rust-ai-project-files-v1\nread\tw\t-\t{}\t{}\n",instance.display(),control.display()))?;
        assert!(source.read(&cancel).is_err());Ok(())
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
    #[test]fn complete_body_pages_preserve_every_scalar_and_reverse(){
        let body="á\\\n\u{202e}😀x".repeat(300);
        let mut start=0;let mut previous=None;let mut actual=String::new();
        while start<body.len(){
            let (rows,end)=body_page(&body,start).expect("valid page");
            assert!(rows.len()<=6);assert!(rows.iter().all(|r|r.len()<=96&&r.is_ascii()));
            assert_eq!(body_previous(&body,start),previous);
            actual.push_str(&rows.concat());assert!(end>start&&body.is_char_boundary(end));
            previous=Some(start);start=end;
        }
        assert_eq!(actual,body.chars().flat_map(char::escape_default).collect::<String>());
        assert!(body_page(&body,1).is_none());
        assert!(body_page(&body,body.len()).is_none());
    }
    #[test]fn persisted_message_render_and_reuse_are_bounded(){
        let id=ai_domain::MessageId::parse("m").expect("test id");
        let mut m=ai_persistence::HistoryMessage{sequence:1,id,role:ai_persistence::MessageRole::User,body:"# Title\n**bold**".into(),created_ms:0};
        assert!(message_markdown(&m).is_some_and(|b|b[0].kind==crate::BlockKind::Heading(1)));
        assert_eq!(reuse_message(&m,false,false),Some(m.body.clone()));
        assert!(reuse_message(&m,true,true).is_some_and(|s|s.starts_with("\n\n> [user #1]")));
        m.role=ai_persistence::MessageRole::Assistant;assert!(reuse_message(&m,false,false).is_none());
        m.body="\u{202e}unsafe".into();assert!(message_markdown(&m).is_none());
        m.body="x".repeat(crate::MAX_DRAFT_BYTES+1);assert!(message_markdown(&m).is_none());assert!(reuse_message(&m,true,false).is_none());
    }
    #[test]fn preview_is_bounded_and_escaped(){
        let (p,short)=preview("a\n\u{202e}\u{1b}");
        assert!(!short);assert!(!p.chars().any(char::is_control));assert!(p.contains("\\n"));assert!(p.contains("\\u{202e}"));
        let (p,short)=preview(&"é".repeat(200));assert!(short);assert!(p.len()<=256);assert!(p.ends_with('}'));
    }
}
