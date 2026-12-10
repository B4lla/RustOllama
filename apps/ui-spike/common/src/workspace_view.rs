//! F00a read-only source inspection using the F04 trusted-directory laboratory.
//! Only the F04 cooperative lock may be created in the explicitly supplied control dir.
//! No product permission, sandbox, editing, search index, or auto-discovery.
use crate::{Action, ControlSpec, Display, Locale, Panel, Row, Text, git_capture::escaped};
use ai_workspace::{Workspace, Error, Listing, FileView, MAX_FILE};
use std::{ffi::OsString, io, path::PathBuf, sync::{Arc, atomic::{AtomicBool, Ordering}}};

const PAGE: usize = 50;
const CHUNK: usize = 160;
const MAX_PREVIEW_ROWS: usize = 32_768;

pub(crate) fn split_startup_args(mut args: Vec<OsString>) -> io::Result<(Vec<OsString>, Option<(PathBuf, PathBuf)>)> {
    let positions: Vec<_> = args.iter().enumerate()
        .filter_map(|(i,a)| (a=="--workspace-view").then_some(i)).collect();
    if positions.is_empty() { return Ok((args,None)); }
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput,
        "--workspace-view requires two absolute directories after fixture/session options");
    if positions.len()!=1 || positions[0]==0 || positions[0].checked_add(3)!=Some(args.len()) { return Err(invalid()); }
    let mut tail=args.split_off(positions[0]).into_iter().skip(1);
    let root=PathBuf::from(tail.next().ok_or_else(invalid)?);
    let control=PathBuf::from(tail.next().ok_or_else(invalid)?);
    if !root.is_absolute() || !control.is_absolute() || root==control { return Err(invalid()); }
    Ok((args,Some((root,control))))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WorkspaceCommand { Open, Close, Load, Cancel, Parent, Root, Previous, Next, First, Last, Entry(usize) }
#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Location { #[default] Root, Directory(String), File(String) }
impl Location {
    fn logical(&self)->Option<&str> {
        match self { Self::Root=>None, Self::Directory(p)|Self::File(p)=>Some(p) }
    }
    fn parent(&self)->Option<Self> {
        let path=self.logical()?;
        Some(path.rsplit_once('/').map_or(Self::Root,|(parent,_)|Self::Directory(parent.to_owned())))
    }
    fn child(&self, name:&str, directory:bool)->Option<Self> {
        if matches!(self,Self::File(_)) { return None; }
        let path=self.logical().map_or_else(||name.to_owned(),|parent|format!("{parent}/{name}"));
        Some(if directory { Self::Directory(path) } else { Self::File(path) })
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Failure { Io, Unsafe, Excluded, Unsupported, Limit, Busy, Invalid, Cancelled, Worker }
impl From<Error> for Failure {
    fn from(error: Error)->Self {
        match error {
            Error::Io(_)=>Self::Io, Error::UnsafePath=>Self::Unsafe, Error::Excluded=>Self::Excluded,
            Error::Unsupported=>Self::Unsupported, Error::Limit=>Self::Limit, Error::Busy=>Self::Busy,
            Error::Json(_)|Error::Conflict|Error::InvalidCheckpoint=>Self::Invalid,
        }
    }
}
fn tr(locale:Locale,en:&'static str,es:&'static str)->&'static str { match locale{Locale::En=>en,Locale::Es=>es} }
fn failure(locale:Locale,error:Failure)->&'static str {
    match error{
        Failure::Io=>tr(locale,"Workspace I/O failed","Fallo de E/S del workspace"),
        Failure::Unsafe=>tr(locale,"Unsafe or unsupported location","Ubicación insegura o no compatible"),
        Failure::Excluded=>tr(locale,"Location excluded by F04","Ubicación excluida por F04"),
        Failure::Unsupported=>tr(locale,"Unsupported file or non-UTF-8 content","Archivo no compatible o contenido no UTF-8"),
        Failure::Limit=>tr(locale,"F04 laboratory limit exceeded","Límite del laboratorio F04 excedido"),
        Failure::Busy=>tr(locale,"Workspace control lock busy","Bloqueo de control del workspace ocupado"),
        Failure::Invalid=>tr(locale,"Invalid workspace observation","Observación del workspace inválida"),
        Failure::Cancelled=>tr(locale,"Cancelled; no content retained","Cancelado; no se conserva contenido"),
        Failure::Worker=>tr(locale,"Worker unavailable","Worker no disponible"),
    }
}

#[derive(Debug)]
struct Span { start:usize, end:usize, line:usize, continuation:bool }
struct Preview { file:FileView, spans:Vec<Span>, limited:bool }
fn check_cancel(flag:&AtomicBool)->Result<(),Failure>{
    if flag.load(Ordering::Acquire){Err(Failure::Cancelled)}else{Ok(())}
}
impl Preview {
    fn build(file:FileView, flag:&AtomicBool)->Result<Self,Failure>{
        if file.offset!=0 || file.total_bytes!=file.text.len() || file.total_bytes>MAX_FILE
            || file.sha256.len()!=64 || !file.sha256.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f')) {
            return Err(Failure::Invalid);
        }
        let bytes=file.text.as_bytes();
        let mut spans=Vec::new();
        let mut offset=0usize;
        let mut limited=false;
        'lines: for (i,line) in bytes.split_inclusive(|&b|b==b'\n').enumerate(){
            check_cancel(flag)?;
            for (j,chunk) in line.chunks(CHUNK).enumerate(){
                if spans.len()==MAX_PREVIEW_ROWS{limited=true;break 'lines;}
                spans.push(Span{start:offset,end:offset+chunk.len(),line:i+1,continuation:j>0});
                offset+=chunk.len();
            }
        }
        // Display exact captured bytes, including CR/LF; never imply that the
        // final physical newline creates another nonempty source row.
        Ok(Self{file,spans,limited})
    }
}
enum Payload { Directory(Listing), File(Preview) }
impl Payload {
    fn len(&self)->usize {match self{Self::Directory(d)=>d.entries.len(),Self::File(p)=>p.spans.len()}}
}
pub struct WorkspaceRequest {
    revision:u64, root:PathBuf, control:PathBuf, location:Location, cancel:Arc<AtomicBool>,
}
pub struct WorkspaceCompletion { revision:u64, location:Location, result:Result<Payload,Failure> }
impl WorkspaceRequest {
    pub fn revision(&self)->u64{self.revision}
    fn read(&self)->Result<Payload,Failure>{
        check_cancel(&self.cancel)?;
        // Existing F04 API checks portable paths, links, excluded directories,
        // limits and a cooperative lock. It is not safe for a hostile live tree.
        let workspace=Workspace::open(&self.root,&self.control)?;
        check_cancel(&self.cancel)?;
        let result=match &self.location{
            Location::Root=>Payload::Directory(workspace.list(None)?),
            Location::Directory(path)=>Payload::Directory(workspace.list(Some(path))?),
            Location::File(path)=>Payload::File(Preview::build(workspace.read(path,0,MAX_FILE)?,&self.cancel)?),
        };
        check_cancel(&self.cancel)?;
        Ok(result)
    }
    pub fn run(self)->WorkspaceCompletion{
        let result=self.read();
        WorkspaceCompletion{revision:self.revision,location:self.location,result}
    }
}
pub(crate) struct WorkspaceView {
    config:Option<(PathBuf,PathBuf)>,
    active:bool,
    revision:u64,
    location:Location,
    pending:Option<WorkspaceRequest>,
    running:Option<(u64,Arc<AtomicBool>)>,
    payload:Option<Payload>,
    failure:Option<Failure>,
    start:usize,
    view:Display,
}
impl Default for WorkspaceView{
    fn default()->Self{
        Self{config:None,active:false,revision:0,location:Location::Root,pending:None,running:None,
            payload:None,failure:None,start:0,view:Display::empty(Panel::Explorer,0)}
    }
}
impl Drop for WorkspaceView{
    fn drop(&mut self){if let Some((_,flag))=&self.running{flag.store(true,Ordering::Release);}}
}
impl WorkspaceView{
    pub(crate) fn configure(&mut self,root:PathBuf,control:PathBuf){self.config=Some((root,control));}
    pub(crate) fn active(&self)->bool{self.active}
    pub(crate) fn display(&self)->&Display{&self.view}
    fn advance(&mut self)->bool{
        let Some(next)=self.revision.checked_add(1)else{return false;};self.revision=next;true
    }
    fn busy(&self)->bool{self.pending.is_some()||self.running.is_some()}
    fn cancelling(&self)->bool{self.running.as_ref().is_some_and(|(_,f)|f.load(Ordering::Acquire))}
    fn total(&self)->usize{self.payload.as_ref().map_or(0,Payload::len)}
    fn last(&self)->usize{self.total().saturating_sub(1)/PAGE*PAGE}
    fn can(&self,command:WorkspaceCommand)->bool{
        use WorkspaceCommand::*;
        if self.config.is_none()||self.revision==u64::MAX{return false;}
        match command{
            Open=>!self.active,
            Close=>self.active,
            Load=>self.active&&!self.busy(),
            Cancel=>self.active&&self.busy()&&!self.cancelling(),
            Parent|Root=>self.active&&!self.busy()&&self.location!=Location::Root,
            Previous|First=>self.active&&!self.busy()&&self.start>0,
            Next|Last=>self.active&&!self.busy()&&self.start<self.last(),
            Entry(index)=>self.active&&!self.busy()&&index>=self.start&&index<self.start.saturating_add(PAGE)
                &&matches!(&self.payload,Some(Payload::Directory(d)) if index<d.entries.len()),
        }
    }
    fn action(&self,command:WorkspaceCommand)->Option<Action>{
        self.can(command).then_some(Action::WorkspaceView{revision:self.revision,command})
    }
    pub(crate) fn controls(&self)->Vec<ControlSpec>{
        use WorkspaceCommand::*;
        if self.config.is_none(){return Vec::new();}
        let spec=|id,label,command|ControlSpec{id,label,action:self.action(command),selected:false};
        if !self.active{return vec![spec("workspace-open",Text::WorkspaceOpen,Open)];}
        let mut result=vec![spec("workspace-close",Text::WorkspaceClose,Close),
            spec("workspace-load",Text::WorkspaceLoad,Load),spec("workspace-cancel",Text::WorkspaceCancel,Cancel),
            spec("workspace-parent",Text::WorkspaceParent,Parent),spec("workspace-root",Text::WorkspaceRoot,Root)];
        if self.payload.is_some(){
            result.extend([spec("workspace-first",Text::WorkspaceFirst,First),spec("workspace-prev",Text::Previous,Previous),
                spec("workspace-next",Text::Next,Next),spec("workspace-last",Text::WorkspaceLast,Last)]);
        }
        result
    }
    fn clear(&mut self){self.payload=None;self.start=0;}
    fn cancel(&mut self){
        self.pending=None;
        if let Some((_,flag))=&self.running{flag.store(true,Ordering::Release);}
        self.clear();self.failure=Some(Failure::Cancelled);
    }
    pub(crate) fn leave(&mut self){
        if self.active{
            self.cancel();self.active=false;self.location=Location::Root;self.failure=None;
            self.view=Display::empty(Panel::Explorer,0);
        }
        let _=self.advance();
    }
    fn enqueue(&mut self,location:Location)->bool{
        let Some((root,control))=self.config.clone()else{return false;};
        self.clear();self.failure=None;self.location=location.clone();
        self.pending=Some(WorkspaceRequest{revision:self.revision,root,control,location,cancel:Arc::new(AtomicBool::new(false))});
        true
    }
    pub(crate) fn apply(&mut self,revision:u64,command:WorkspaceCommand,locale:Locale)->bool{
        use WorkspaceCommand::*;
        if self.revision!=revision||!self.can(command){return false;}
        // Resolve only the accepted listing's row, never a path from a callback.
        let destination=match command{
            Load=>Some(self.location.clone()),Parent=>self.location.parent(),Root=>Some(Location::Root),
            Entry(index)=>match &self.payload{
                Some(Payload::Directory(d))=>d.entries.get(index).and_then(|e|self.location.child(&e.name,e.directory)),
                _=>None,
            },
            _=>None,
        };
        if !self.advance(){return false;}
        match command{
            Open=>{self.active=true;self.failure=None;}
            Close=>{self.cancel();self.active=false;self.location=Location::Root;self.failure=None;}
            Cancel=>self.cancel(),
            Load|Parent|Root|Entry(_)=>{
                let Some(location)=destination else{return false;};
                if !self.enqueue(location){return false;}
            }
            Previous=>self.start=self.start.saturating_sub(PAGE),
            Next=>self.start+=PAGE,
            First=>self.start=0,
            Last=>self.start=self.last(),
        }
        self.rebuild(locale);true
    }
    pub(crate) fn ready(&self)->bool{self.pending.is_some()&&self.running.is_none()}
    pub(crate) fn take(&mut self)->Option<WorkspaceRequest>{
        if !self.ready(){return None;}
        let request=self.pending.take()?;
        self.running=Some((request.revision,Arc::clone(&request.cancel)));Some(request)
    }
    pub(crate) fn complete(&mut self,result:WorkspaceCompletion,locale:Locale)->bool{
        let Some((revision,flag))=&self.running else{return false;};
        if *revision!=result.revision{return false;}
        let cancelled=flag.load(Ordering::Acquire)||!self.active;
        self.running=None;self.clear();self.failure=None;
        if cancelled{
            if self.active{self.failure=Some(Failure::Cancelled);}
        }else if self.location!=result.location{
            self.failure=Some(Failure::Invalid);
        }else{
            match result.result{Ok(payload)=>self.payload=Some(payload),Err(error)=>self.failure=Some(error)}
        }
        let _=self.advance();self.rebuild(locale);true
    }
    pub(crate) fn start_failed(&mut self,revision:u64,locale:Locale)->bool{
        self.complete(WorkspaceCompletion{revision,location:self.location.clone(),result:Err(Failure::Worker)},locale)
    }
    pub(crate) fn rebuild(&mut self,locale:Locale){
        let mut view=Display::empty(Panel::Explorer,self.start);
        if self.active{
            view.loading=self.busy();
            if !view.loading{view.error=self.failure.map(|e|failure(locale,e).into());}
            let end=self.start.saturating_add(PAGE).min(self.total());
            let row=|index,text,action|Row{index,text,action,diff:None,diff_pair:None,terminal:None,chat:None,code:None,fold_action:None};
            let rows=match &self.payload{
                Some(Payload::Directory(d))=>(self.start..end).filter_map(|i|{
                    let e=d.entries.get(i)?;
                    let mark=if e.directory{"[DIR]"}else{"[FILE]"};
                    let size=e.bytes.map_or_else(String::new,|n|format!(" · {n} bytes"));
                    Some(row(i,format!("{mark} {}{size}",escaped(e.name.as_bytes(),256)),self.action(WorkspaceCommand::Entry(i))))
                }).collect(),
                Some(Payload::File(p))=>(self.start..end).filter_map(|i|{
                    let span=p.spans.get(i)?;
                    let bytes=p.file.text.as_bytes().get(span.start..span.end)?;
                    Some(row(i,format!("{:06}{} · {}",span.line,if span.continuation{"+"}else{" "},escaped(bytes,CHUNK)),None))
                }).collect(),
                None=>Vec::new(),
            };
            view.rows=Arc::new(rows);view.has_more=end<self.total();
        }
        self.view=view;
    }
    pub(crate) fn summary(&self,locale:Locale)->Vec<String>{
        if !self.active{return Vec::new();}
        let mut lines=vec![tr(locale,"Trusted workspace · read-only source inspection","Workspace de confianza · inspección de código de solo lectura").into(),
            format!("{}: {}",tr(locale,"Location","Ubicación"),self.location.logical().map_or_else(||"/".into(),|p|escaped(p.as_bytes(),256)))];
        if self.busy(){
            lines.push(if self.cancelling(){tr(locale,"Cancelling; waiting for current I/O","Cancelando; esperando a la E/S actual")}
                else{tr(locale,"Reading location…","Leyendo ubicación…")}.into());
            return lines;
        }
        if let Some(error)=self.failure{lines.push(failure(locale,error).into());return lines;}
        match &self.payload{
            None=>lines.push(tr(locale,"Read the location explicitly; the control directory may contain a cooperative lock.",
                "Lee la ubicación explícitamente; el directorio de control puede contener un bloqueo cooperativo.").into()),
            Some(Payload::Directory(d))=>lines.push(format!("{}: {} · {}: {}",
                tr(locale,"Visible entries","Entradas visibles"),d.entries.len(),tr(locale,"Skipped by F04","Omitidas por F04"),d.skipped)),
            Some(Payload::File(p))=>{
                lines.push(format!("UTF-8 · {} bytes · SHA-256 {}",p.file.total_bytes,p.file.sha256));
                lines.push(tr(locale,"Escaped bytes, numbered lines; + marks continuation. No editing or live freshness.",
                    "Bytes escapados, líneas numeradas; + indica continuación. Sin edición ni actualización en vivo.").into());
                if p.limited{lines.push(format!("{} {MAX_PREVIEW_ROWS}",tr(locale,"Partial preview: row limit","Vista parcial: límite de filas")));}
            }
        }
        lines
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    fn configure(v:&mut WorkspaceView,root:PathBuf,control:PathBuf){v.configure(root,control);}
    fn apply(v:&mut WorkspaceView,command:WorkspaceCommand)->bool{v.apply(v.revision,command,Locale::En)}
    fn finish(v:&mut WorkspaceView)->io::Result<()>{
        let request=v.take().ok_or_else(||io::Error::other("missing workspace request"))?;
        assert!(v.complete(request.run(),Locale::En));Ok(())
    }
    #[test]
    fn passive_open_and_no_lock_until_explicit_read()->io::Result<()>{
        let t=tempfile::tempdir()?;let root=t.path().join("source");let control=t.path().join("control");
        std::fs::create_dir(&root)?;std::fs::create_dir(&control)?;
        let mut v=WorkspaceView::default();configure(&mut v,root,control.clone());
        assert!(!v.ready());assert!(apply(&mut v,WorkspaceCommand::Open));
        assert!(!v.ready());assert!(!control.join("workspace.lock").exists());
        assert!(apply(&mut v,WorkspaceCommand::Load));finish(&mut v)?;
        assert!(control.join("workspace.lock").exists());assert!(v.failure.is_none());Ok(())
    }
    #[test]
    fn directory_to_source_and_parent_without_mutation()->io::Result<()>{
        let t=tempfile::tempdir()?;let root=t.path().join("source");let control=t.path().join("control");
        std::fs::create_dir_all(root.join("src"))?;std::fs::create_dir(&control)?;
        let source=root.join("src/main.rs");let content=b"fn main() {}\r\n";
        std::fs::write(&source,content)?;std::fs::write(root.join(".env"),"not displayed")?;
        let mut v=WorkspaceView::default();configure(&mut v,root,control);
        assert!(apply(&mut v,WorkspaceCommand::Open));assert!(apply(&mut v,WorkspaceCommand::Load));finish(&mut v)?;
        assert_eq!(v.total(),1);assert!(v.summary(Locale::En).join(" ").contains("Skipped by F04: 1"));
        assert!(apply(&mut v,WorkspaceCommand::Entry(0)));finish(&mut v)?;
        assert!(apply(&mut v,WorkspaceCommand::Entry(0)));finish(&mut v)?;
        assert!(v.summary(Locale::En).join(" ").contains(&ai_workspace::digest(content)));
        assert!(v.display().rows[0].text.contains("fn main()"));
        assert!(v.display().rows[0].action.is_none());
        assert!(!apply(&mut v,WorkspaceCommand::Entry(0)));
        assert!(apply(&mut v,WorkspaceCommand::Parent));finish(&mut v)?;
        assert!(matches!(v.location,Location::Directory(_)));
        assert_eq!(std::fs::read(source)?,content);Ok(())
    }
    #[test]
    fn chunks_and_limit_are_explicit()->Result<(),Failure>{
        let text=format!("{}\n{}", "a".repeat(CHUNK*2),"\n".repeat(MAX_PREVIEW_ROWS));
        let file=FileView{sha256:ai_workspace::digest(text.as_bytes()),total_bytes:text.len(),offset:0,text};
        let p=Preview::build(file,&AtomicBool::new(false))?;
        assert_eq!(p.spans.len(),MAX_PREVIEW_ROWS);assert!(p.limited);
        assert!(!p.spans[0].continuation);assert!(p.spans[1].continuation);assert_eq!(p.spans[1].line,1);
        assert_eq!(p.spans[2].line,1);Ok(())
    }
    #[test]
    fn paging_never_accepts_entry_outside_current_page()->io::Result<()>{
        let t=tempfile::tempdir()?;let root=t.path().join("source");let control=t.path().join("control");
        std::fs::create_dir(&root)?;std::fs::create_dir(&control)?;
        for i in 0..103{std::fs::write(root.join(format!("{i:03}.txt")),"x")?;}
        let mut v=WorkspaceView::default();configure(&mut v,root,control);
        assert!(apply(&mut v,WorkspaceCommand::Open));assert!(apply(&mut v,WorkspaceCommand::Load));finish(&mut v)?;
        let old=v.revision;
        assert!(apply(&mut v,WorkspaceCommand::Last));assert_eq!(v.display().rows.len(),3);
        assert!(!v.apply(old,WorkspaceCommand::Entry(0),Locale::En));
        assert!(!apply(&mut v,WorkspaceCommand::Entry(0)));
        assert!(apply(&mut v,WorkspaceCommand::First));assert_eq!(v.display().rows.len(),PAGE);Ok(())
    }
    #[test]
    fn cancellation_and_reopen_reject_old_result()->io::Result<()>{
        let mut v=WorkspaceView::default();configure(&mut v,PathBuf::from("a"),PathBuf::from("b"));
        assert!(apply(&mut v,WorkspaceCommand::Open));assert!(apply(&mut v,WorkspaceCommand::Load));
        let request=v.take().ok_or_else(||io::Error::other("missing request"))?;
        v.leave();assert!(request.cancel.load(Ordering::Acquire));
        assert!(apply(&mut v,WorkspaceCommand::Open));assert!(!apply(&mut v,WorkspaceCommand::Load));
        assert!(v.complete(WorkspaceCompletion{revision:request.revision,location:Location::Root,
            result:Ok(Payload::Directory(Listing{entries:Vec::new(),skipped:0}))},Locale::En));
        assert!(v.payload.is_none());assert_eq!(v.failure,Some(Failure::Cancelled));
        assert!(apply(&mut v,WorkspaceCommand::Load));let r=v.take().ok_or_else(||io::Error::other("missing request"))?;
        assert!(!v.start_failed(r.revision()+1,Locale::En));assert!(v.start_failed(r.revision(),Locale::En));
        assert_eq!(v.failure,Some(Failure::Worker));Ok(())
    }
    #[test]
    fn invalid_startup_and_binary_are_rejected()->io::Result<()>{
        let args=vec![OsString::from("fixtures"),OsString::from("--workspace-view"),OsString::from("relative"),OsString::from("relative2")];
        assert!(split_startup_args(args).is_err());
        let t=tempfile::tempdir()?;let root=t.path().join("source");let control=t.path().join("control");
        std::fs::create_dir(&root)?;std::fs::create_dir(&control)?;std::fs::write(root.join("binary"),[0,255])?;
        let mut v=WorkspaceView::default();configure(&mut v,root,control);
        assert!(apply(&mut v,WorkspaceCommand::Open));assert!(apply(&mut v,WorkspaceCommand::Load));finish(&mut v)?;
        assert!(apply(&mut v,WorkspaceCommand::Entry(0)));finish(&mut v)?;
        assert_eq!(v.failure,Some(Failure::Unsupported));assert!(v.display().rows.is_empty());Ok(())
    }
}
