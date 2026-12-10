//! F00a source inspection and isolated memory-only drafts using the F04 laboratory.
//! Only the F04 cooperative lock may be created in the explicitly supplied control dir.
//! Default read-only. Explicit F04 laboratory opt-in allows reviewed mutations, not product authority.
use crate::{Action, ControlSpec, Display, Locale, Panel, Row, Text, Key, git_capture::escaped};
use crate::workspace_draft::{Draft, External};
use crate::workspace_write::{self, Plan, Outcome, Status, Receipt, Rejection};
use ai_workspace::{Workspace, Error, Listing, FileView, MAX_FILE};
use std::{ffi::OsString, io, path::PathBuf, sync::{Arc, atomic::{AtomicBool, Ordering}}};

const PAGE: usize = 50;
const CHUNK: usize = 160;
const MAX_PREVIEW_ROWS: usize = 32_768;

pub(crate) fn split_startup_args(mut args: Vec<OsString>) -> io::Result<(Vec<OsString>, Option<(PathBuf, PathBuf, bool)>)> {
    let positions: Vec<_> = args.iter().enumerate()
        .filter_map(|(i,a)| (a=="--workspace-view").then_some(i)).collect();
    if positions.is_empty() {
        if args.iter().any(|a|a=="--workspace-write-lab"){return Err(io::Error::new(io::ErrorKind::InvalidInput,"write lab requires workspace view"));}
        return Ok((args,None));
    }
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput,
        "--workspace-view requires two absolute directories after fixture/session options");
    let write=args.last().is_some_and(|a|a=="--workspace-write-lab");
    if positions.len()!=1 || positions[0]==0 || positions[0].checked_add(if write{4}else{3})!=Some(args.len()) { return Err(invalid()); }
    let mut tail=args.split_off(positions[0]).into_iter().skip(1);
    let root=PathBuf::from(tail.next().ok_or_else(invalid)?);
    let control=PathBuf::from(tail.next().ok_or_else(invalid)?);
    if !root.is_absolute() || !control.is_absolute() || root==control { return Err(invalid()); }
    Ok((args,Some((root,control,write))))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WorkspaceCommand {
    Open, Close, Load, Cancel, Parent, Root, Previous, Next, First, Last, Entry(usize),
    BeginDraft, ShowOriginal, ShowDraft, UndoDraft, RedoDraft, Recheck, ReviewDiscard, CancelDiscard, ConfirmDiscard,
    ReviewSave, ReviewRollback, CancelWrite, ConfirmWrite,
}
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
pub(crate) enum Failure { Io, Unsafe, Excluded, Unsupported, Limit, Busy, Invalid, Cancelled, Worker }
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
pub(crate) struct Preview { pub(crate) file:FileView, spans:Vec<Span>, limited:bool }
fn check_cancel(flag:&AtomicBool)->Result<(),Failure>{
    if flag.load(Ordering::Acquire){Err(Failure::Cancelled)}else{Ok(())}
}
impl Preview {
    pub(crate) fn build(file:FileView, flag:&AtomicBool)->Result<Self,Failure>{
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
enum Payload { Directory(Listing), File(Preview), Mutation(Outcome) }
impl Payload {
    fn len(&self)->usize {match self{Self::Directory(d)=>d.entries.len(),Self::File(p)=>p.spans.len(),Self::Mutation(_)=>0}}
}
pub struct WorkspaceRequest {
    revision:u64, root:PathBuf, control:PathBuf, location:Location, cancel:Arc<AtomicBool>, mutation:Option<Plan>,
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
    pub fn run(mut self)->WorkspaceCompletion{
        let result=if let Some(plan)=self.mutation.take(){
            // Confirmed mutation is deliberately non-cancellable; no automatic retry.
            let outcome=match Workspace::open(&self.root,&self.control){
                Ok(workspace)=>workspace_write::execute(&workspace,plan),
                Err(_)=>Outcome::rejected_before_dispatch(),
            };
            Ok(Payload::Mutation(outcome))
        }else{self.read()};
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
    draft:Option<Draft>,
    write_enabled:bool,
    write_review:Option<Plan>,
    write_running:bool,
    write_status:Status,
    receipt:Option<Receipt>,
    failure:Option<Failure>,
    start:usize,
    view:Display,
}
impl Default for WorkspaceView{
    fn default()->Self{
        Self{config:None,active:false,revision:0,location:Location::Root,pending:None,running:None,
            payload:None,draft:None,write_enabled:false,write_review:None,write_running:false,write_status:Status::Idle,receipt:None,failure:None,start:0,view:Display::empty(Panel::Explorer,0)}
    }
}
impl Drop for WorkspaceView{
    fn drop(&mut self){if let Some((_,flag))=&self.running{flag.store(true,Ordering::Release);}}
}
impl WorkspaceView{
    pub(crate) fn configure(&mut self,root:PathBuf,control:PathBuf){self.config=Some((root,control));}
    pub(crate) fn enable_write_lab(&mut self){if self.config.is_some(){self.write_enabled=true;}}
    pub(crate) fn mutation_in_flight(&self)->bool{
        self.write_running||self.pending.as_ref().is_some_and(|r|r.mutation.is_some())
    }
    fn save_plan(&self)->Option<Plan>{
        let draft=self.draft.as_ref()?;
        let Location::File(path)=&self.location else{return None;};
        if !self.write_enabled||!draft.dirty()||draft.discard_review||self.write_status.uncertain()
            || matches!(draft.external,External::Changed(_)|External::Unavailable){return None;}
        Some(Plan::Save{path:path.clone(),before:draft.baseline_hash.clone(),after:draft.preview.file.sha256.clone(),text:draft.preview.file.text.clone()})
    }
    fn rollback_plan(&self)->Option<Plan>{
        let draft=self.draft.as_ref()?;let receipt=self.receipt.as_ref()?;
        let Location::File(path)=&self.location else{return None;};
        if !self.write_enabled||draft.dirty()||draft.discard_review||self.write_status.uncertain()
            ||matches!(draft.external,External::Changed(_)|External::Unavailable)
            ||receipt.path!=*path||receipt.after!=draft.baseline_hash{return None;}
        Some(Plan::Rollback(receipt.clone()))
    }
    pub(crate) fn active(&self)->bool{self.active}
    pub(crate) fn display(&self)->&Display{&self.view}
    fn advance(&mut self)->bool{
        let Some(next)=self.revision.checked_add(1)else{return false;};self.revision=next;true
    }
    fn busy(&self)->bool{self.pending.is_some()||self.running.is_some()}
    fn cancelling(&self)->bool{self.running.as_ref().is_some_and(|(_,f)|f.load(Ordering::Acquire))}
    fn current_preview(&self)->Option<&Preview>{
        if let Some(draft)=&self.draft {
            if !draft.show_original {return Some(&draft.preview);}
        }
        match &self.payload{Some(Payload::File(p))=>Some(p),_=>None}
    }
    fn total(&self)->usize{
        self.current_preview().map_or_else(||self.payload.as_ref().map_or(0,Payload::len),|p|p.spans.len())
    }
    pub(crate) fn dirty_state(&self)->(u64,bool){self.draft.as_ref().map_or((0,false),|d|(self.revision,d.dirty()||self.write_status.uncertain()))}
    pub(crate) fn draft_token(&self)->Option<u64>{
        (self.active&&!self.busy()&&self.write_review.is_none()&&self.revision<u64::MAX&&self.draft.as_ref().is_some_and(|d|!d.show_original&&!d.discard_review)).then_some(self.revision)
    }
    pub(crate) fn draft_input(&self)->String{
        if self.draft_token().is_none(){return String::new();}
        self.draft.as_ref().map_or_else(String::new,Draft::input_caption)
    }
    pub(crate) fn draft_selection(&self,revision:u64)->Option<String>{
        if self.draft_token()!=Some(revision){return None;}
        self.draft.as_ref()?.selected_text()
    }
    pub(crate) fn draft_key(&mut self,revision:u64,key:Key<'_>,locale:Locale)->bool{
        if self.draft_token()!=Some(revision){return false;}
        let Some(draft)=self.draft.as_mut()else{return false;};
        if !draft.key(key){return false;}
        let head=draft.head();
        let row=draft.preview.spans.partition_point(|span|span.end<=head).min(draft.preview.spans.len().saturating_sub(1));
        self.start=row/PAGE*PAGE;
        let _=self.advance();self.rebuild(locale);true
    }
    fn last(&self)->usize{self.total().saturating_sub(1)/PAGE*PAGE}
    fn can(&self,command:WorkspaceCommand)->bool{
        use WorkspaceCommand::*;
        if self.config.is_none()||self.revision==u64::MAX||self.mutation_in_flight(){return false;}
        if let Some(plan)=&self.write_review{
            return self.active&&!self.busy()&&match command{
                CancelWrite=>true,
                ConfirmWrite=>if plan.rollback(){self.rollback_plan().as_ref()==Some(plan)}else{self.save_plan().as_ref()==Some(plan)},
                _=>false,
            };
        }
        let drafting=self.draft.is_some();
        match command{
            Open=>!self.active,
            Close=>self.active,
            Load=>self.active&&!self.busy()&&!drafting,
            Cancel=>self.active&&self.busy()&&!self.cancelling(),
            Parent|Root=>self.active&&!self.busy()&&!drafting&&self.location!=Location::Root,
            Previous|First=>self.active&&!self.busy()&&self.start>0,
            Next|Last=>self.active&&!self.busy()&&self.start<self.last(),
            Entry(index)=>self.active&&!self.busy()&&!drafting&&index>=self.start&&index<self.start.saturating_add(PAGE)
                &&matches!(&self.payload,Some(Payload::Directory(d)) if index<d.entries.len()),
            BeginDraft=>self.active&&!self.busy()&&!drafting&&matches!(&self.payload,Some(Payload::File(p)) if Draft::eligible(p)),
            ShowOriginal=>self.active&&!self.busy()&&self.draft.as_ref().is_some_and(|d|!d.show_original&&!d.discard_review),
            ShowDraft=>self.active&&!self.busy()&&self.draft.as_ref().is_some_and(|d|d.show_original&&!d.discard_review),
            UndoDraft|RedoDraft=>self.draft_token().is_some()&&self.draft.as_ref().is_some_and(|d|d.can_history(command==UndoDraft)),
            Recheck=>self.active&&!self.busy()&&self.draft.as_ref().is_some_and(|d|!d.discard_review),
            ReviewDiscard=>self.active&&!self.busy()&&self.draft.as_ref().is_some_and(|d|!d.discard_review),
            CancelDiscard|ConfirmDiscard=>self.active&&!self.busy()&&self.draft.as_ref().is_some_and(|d|d.discard_review),
            ReviewSave=>self.active&&!self.busy()&&self.save_plan().is_some(),
            ReviewRollback=>self.active&&!self.busy()&&self.rollback_plan().is_some(),
            CancelWrite|ConfirmWrite=>false,
        }
    }
    fn action(&self,command:WorkspaceCommand)->Option<Action>{
        self.can(command).then_some(Action::WorkspaceView{revision:self.revision,command})
    }
    pub(crate) fn controls(&self)->Vec<ControlSpec>{
        use WorkspaceCommand::*;
        if self.config.is_none(){return Vec::new();}
        let spec=|id,label,command|ControlSpec{id,label,action:self.action(command),selected:false};
        if !self.active{return vec![spec("workspace-open",if self.draft.is_some(){Text::WorkspaceResume}else{Text::WorkspaceOpen},Open)];}
        let mut result=vec![spec("workspace-close",Text::WorkspaceClose,Close),
            spec("workspace-load",Text::WorkspaceLoad,Load),spec("workspace-cancel",Text::WorkspaceCancel,Cancel),
            spec("workspace-parent",Text::WorkspaceParent,Parent),spec("workspace-root",Text::WorkspaceRoot,Root)];
        if self.draft.is_some(){
            result.extend([
                spec("workspace-original",Text::WorkspaceOriginal,ShowOriginal),
                spec("workspace-draft",Text::WorkspaceDraft,ShowDraft),
                spec("workspace-undo",Text::Undo,UndoDraft),spec("workspace-redo",Text::Redo,RedoDraft),
                spec("workspace-recheck",Text::WorkspaceRecheck,Recheck),
                spec("workspace-review-discard",Text::WorkspaceReviewDiscard,ReviewDiscard),
                spec("workspace-cancel-discard",Text::CloseCancel,CancelDiscard),
                spec("workspace-confirm-discard",Text::WorkspaceConfirmDiscard,ConfirmDiscard),
            ]);
        }else if matches!(&self.payload,Some(Payload::File(_))){
            result.push(spec("workspace-begin-draft",Text::WorkspaceBeginDraft,BeginDraft));
        }
        if self.write_enabled&&self.draft.is_some(){
            result.extend([spec("workspace-review-save",Text::WorkspaceReviewSave,ReviewSave),
                spec("workspace-review-rollback",Text::WorkspaceReviewRollback,ReviewRollback),
                spec("workspace-cancel-write",Text::CloseCancel,CancelWrite),
                spec("workspace-confirm-write",Text::WorkspaceConfirmWrite,ConfirmWrite)]);
        }
        if self.payload.is_some(){
            result.extend([spec("workspace-first",Text::WorkspaceFirst,First),spec("workspace-prev",Text::Previous,Previous),
                spec("workspace-next",Text::Next,Next),spec("workspace-last",Text::WorkspaceLast,Last)]);
        }
        result
    }
    fn clear(&mut self){self.payload=None;self.start=0;}
    fn cancel(&mut self){
        if self.mutation_in_flight(){return;}
        self.write_review=None;
        self.pending=None;
        if let Some((_,flag))=&self.running{flag.store(true,Ordering::Release);}
        if let Some(draft)=self.draft.as_mut(){
            draft.external=External::Unknown;draft.discard_review=false;
        }else{self.clear();}
        self.failure=Some(Failure::Cancelled);
    }
    pub(crate) fn leave(&mut self){
        if self.mutation_in_flight(){return;}
        self.write_review=None;
        if self.active{
            if self.busy(){self.cancel();}
            if let Some(draft)=self.draft.as_mut(){draft.discard_review=false;}
            else{self.clear();self.location=Location::Root;}
            self.active=false;self.failure=None;
            self.view=Display::empty(Panel::Explorer,0);
        }
        let _=self.advance();
    }
    fn enqueue(&mut self,location:Location)->bool{
        let Some((root,control))=self.config.clone()else{return false;};
        self.clear();self.failure=None;self.location=location.clone();self.receipt=None;self.write_status=Status::Idle;
        self.pending=Some(WorkspaceRequest{revision:self.revision,root,control,location,cancel:Arc::new(AtomicBool::new(false)),mutation:None});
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
            Close=>{
                if self.busy(){self.cancel();}
                if let Some(draft)=self.draft.as_mut(){draft.discard_review=false;}
                else{self.clear();self.location=Location::Root;}
                self.active=false;self.failure=None;
            }
            Cancel=>self.cancel(),
            Load|Parent|Root|Entry(_)=>{
                let Some(location)=destination else{return false;};
                if !self.enqueue(location){return false;}
            }
            Previous=>self.start=self.start.saturating_sub(PAGE),
            Next=>self.start+=PAGE,
            First=>self.start=0,
            Last=>self.start=self.last(),
            BeginDraft=>{
                let Some(Payload::File(original))=&self.payload else{return false;};
                let Some(draft)=Draft::new(original) else{return false;};
                self.draft=Some(draft);self.start=0;
            }
            ShowOriginal|ShowDraft=>{
                let Some(draft)=self.draft.as_mut()else{return false;};
                draft.show_original=command==ShowOriginal;self.start=0;
            }
            UndoDraft|RedoDraft=>{
                let Some(draft)=self.draft.as_mut()else{return false;};
                if !draft.history(command==UndoDraft){return false;}
                self.start=0;
            }
            Recheck=>{
                let Some((root,control))=self.config.clone()else{return false;};
                let Some(draft)=self.draft.as_mut()else{return false;};
                draft.external=External::Unknown;self.failure=None;
                self.pending=Some(WorkspaceRequest{revision:self.revision,root,control,location:self.location.clone(),cancel:Arc::new(AtomicBool::new(false)),mutation:None});
            }
            ReviewDiscard|CancelDiscard=>{
                let Some(draft)=self.draft.as_mut()else{return false;};
                draft.discard_review=command==ReviewDiscard;
            }
            ConfirmDiscard=>{
                let must_reload=!matches!(self.write_status,Status::Idle|Status::Verified(_));
                self.draft=None;self.start=0;self.failure=None;self.receipt=None;self.write_status=Status::Idle;
                // Only a rejected or uncertain mutation invalidates the captured baseline.
                if must_reload{self.payload=None;}
            }
            ReviewSave=>self.write_review=self.save_plan(),
            ReviewRollback=>self.write_review=self.rollback_plan(),
            CancelWrite=>self.write_review=None,
            ConfirmWrite=>{
                let Some(plan)=self.write_review.take()else{return false;};
                let Some((root,control))=self.config.clone()else{return false;};
                self.failure=None;self.write_status=Status::Idle;
                self.pending=Some(WorkspaceRequest{revision:self.revision,root,control,location:self.location.clone(),
                    cancel:Arc::new(AtomicBool::new(false)),mutation:Some(plan)});
            }
        }
        self.rebuild(locale);true
    }
    pub(crate) fn ready(&self)->bool{self.pending.is_some()&&self.running.is_none()}
    pub(crate) fn take(&mut self)->Option<WorkspaceRequest>{
        if !self.ready(){return None;}
        let request=self.pending.take()?;
        self.write_running=request.mutation.is_some();
        self.running=Some((request.revision,Arc::clone(&request.cancel)));Some(request)
    }
    pub(crate) fn complete(&mut self,result:WorkspaceCompletion,locale:Locale)->bool{
        let Some((revision,flag))=&self.running else{return false;};
        if *revision!=result.revision{return false;}
        let cancelled=flag.load(Ordering::Acquire)||!self.active;
        self.running=None;self.failure=None;
        if self.write_running{
            self.write_running=false;
            let outcome=if self.location!=result.location {Outcome::Uncertain{checkpoint:None}}
                else{match result.result{Ok(Payload::Mutation(outcome))=>outcome,_=>Outcome::Uncertain{checkpoint:None}}};
            match outcome{
                Outcome::Verified{receipt,preview}=>{
                    if let Some(draft)=Draft::new(&preview){
                        self.payload=Some(Payload::File(preview));self.draft=Some(draft);self.start=0;
                        self.receipt=Some(receipt.clone());self.write_status=Status::Verified(receipt);
                    }else{
                        self.receipt=None;self.write_status=Status::Uncertain(Some(receipt.checkpoint));
                    }
                }
                Outcome::Rejected(reason)=>{
                    if reason==Rejection::Conflict{if let Some(draft)=self.draft.as_mut(){draft.external=External::Unavailable;}}
                    self.write_status=Status::Rejected(reason);
                }
                Outcome::Uncertain{checkpoint}=>{
                    self.receipt=None;self.write_status=Status::Uncertain(checkpoint);
                    if let Some(draft)=self.draft.as_mut(){draft.external=External::Unknown;}
                }
            }
            let _=self.advance();self.rebuild(locale);return true;
        }
        if let Some(draft)=self.draft.as_mut(){
            draft.external=if cancelled{External::Unknown}
                else if self.location!=result.location{External::Unavailable}
                else{match result.result{
                    Ok(Payload::File(observed))=>if observed.file.sha256==draft.baseline_hash {External::Matches} else {External::Changed(observed.file.sha256)},
                    _=>External::Unavailable,
                }};
            let _=self.advance();self.rebuild(locale);return true;
        }
        self.clear();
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
        let result=if self.write_running{Ok(Payload::Mutation(Outcome::rejected_before_dispatch()))}else{Err(Failure::Worker)};
        self.complete(WorkspaceCompletion{revision,location:self.location.clone(),result},locale)
    }
    pub(crate) fn rebuild(&mut self,locale:Locale){
        let mut view=Display::empty(Panel::Explorer,self.start);
        if self.active{
            view.loading=self.busy();
            if !view.loading{view.error=self.failure.map(|e|failure(locale,e).into());}
            let end=self.start.saturating_add(PAGE).min(self.total());
            let row=|index,text,action|Row{index,text,action,diff:None,diff_pair:None,terminal:None,chat:None,code:None,fold_action:None};
            let rows=if let Some(p)=self.current_preview(){
                (self.start..end).filter_map(|i|{
                    let span=p.spans.get(i)?;
                    let bytes=p.file.text.as_bytes().get(span.start..span.end)?;
                    Some(row(i,format!("{:06}{} · {}",span.line,if span.continuation{"+"}else{" "},escaped(bytes,CHUNK)),None))
                }).collect()
            }else{match &self.payload{
                Some(Payload::Directory(d))=>(self.start..end).filter_map(|i|{
                    let e=d.entries.get(i)?;
                    let mark=if e.directory{"[DIR]"}else{"[FILE]"};
                    let size=e.bytes.map_or_else(String::new,|n|format!(" · {n} bytes"));
                    Some(row(i,format!("{mark} {}{size}",escaped(e.name.as_bytes(),256)),self.action(WorkspaceCommand::Entry(i))))
                }).collect(),
                _=>Vec::new(),
            }};
            view.rows=Arc::new(rows);view.has_more=end<self.total();
        }
        self.view=view;
    }
    pub(crate) fn summary(&self,locale:Locale)->Vec<String>{
        if !self.active{return Vec::new();}
        let mut lines=vec![if self.write_enabled{tr(locale,"Trusted F04 write laboratory · explicit confirmation only","Laboratorio F04 de escritura · solo con confirmación explícita")}
            else{tr(locale,"Trusted workspace · no source writes","Workspace de confianza · sin escritura de código")}.into(),
            format!("{}: {}",tr(locale,"Location","Ubicación"),self.location.logical().map_or_else(||"/".into(),|p|escaped(p.as_bytes(),256)))];
        if self.mutation_in_flight(){
            lines.push(tr(locale,"Confirmed mutation in progress; wait for its outcome. Do not terminate the process.","Mutación confirmada en curso; espera el resultado. No termines el proceso.").into());return lines;
        }
        if self.busy(){
            lines.push(if self.cancelling(){tr(locale,"Cancelling; waiting for current I/O","Cancelando; esperando a la E/S actual")}
                else{tr(locale,"Reading location…","Leyendo ubicación…")}.into());
            return lines;
        }
        if let Some(draft)=&self.draft{
            lines.extend(draft.summary(locale));
            lines.extend(self.write_status.lines(locale));
            if let Some(plan)=&self.write_review{lines.extend(plan.lines(locale));}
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
                lines.push(tr(locale,"Escaped bytes, numbered lines; + marks continuation. No live freshness.",
                    "Bytes escapados, líneas numeradas; + indica continuación. Sin actualización en vivo.").into());
                if !Draft::eligible(p){lines.push(tr(locale,"Not eligible for the bounded editor buffer.","No apto para el buffer de edición acotado.").into());}
                if p.limited{lines.push(format!("{} {MAX_PREVIEW_ROWS}",tr(locale,"Partial preview: row limit","Vista parcial: límite de filas")));}
            }
            Some(Payload::Mutation(_))=>lines.push(failure(locale,Failure::Invalid).into()),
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


#[cfg(test)]
mod draft_tests{
    use super::*;
    fn action(v:&mut WorkspaceView,command:WorkspaceCommand)->bool{v.apply(v.revision,command,Locale::En)}
    fn finish(v:&mut WorkspaceView)->io::Result<()>{
        let request=v.take().ok_or_else(||io::Error::other("missing request"))?;
        assert!(v.complete(request.run(),Locale::En));Ok(())
    }
    fn open(t:&tempfile::TempDir)->io::Result<(WorkspaceView,PathBuf)>{
        let root=t.path().join("source");let control=t.path().join("control");
        std::fs::create_dir(&root)?;std::fs::create_dir(&control)?;
        let file=root.join("a.txt");std::fs::write(&file,"original")?;
        let mut v=WorkspaceView::default();v.configure(root,control);
        assert!(action(&mut v,WorkspaceCommand::Open));assert!(action(&mut v,WorkspaceCommand::Load));finish(&mut v)?;
        assert!(action(&mut v,WorkspaceCommand::Entry(0)));finish(&mut v)?;
        assert!(action(&mut v,WorkspaceCommand::BeginDraft));Ok((v,file))
    }
    #[test]
    fn draft_kept_on_leave_and_checked_against_external_hash()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,file)=open(&t)?;
        let revision=v.draft_token().ok_or_else(||io::Error::other("draft"))?;
        assert!(v.draft_key(revision,Key::Insert("local "),Locale::En));
        assert!(!v.draft_key(revision,Key::Insert("stale"),Locale::En));
        assert!(v.dirty_state().1);assert!(!action(&mut v,WorkspaceCommand::Parent));assert!(!action(&mut v,WorkspaceCommand::Load));
        v.leave();assert!(v.dirty_state().1);assert!(!v.active());
        assert!(action(&mut v,WorkspaceCommand::Open));
        assert!(action(&mut v,WorkspaceCommand::Recheck));finish(&mut v)?;
        assert!(matches!(v.draft.as_ref().map(|d|&d.external),Some(External::Matches)));
        std::fs::write(&file,"external")?;
        assert!(action(&mut v,WorkspaceCommand::Recheck));finish(&mut v)?;
        assert!(matches!(v.draft.as_ref().map(|d|&d.external),Some(External::Changed(_))));
        assert!(v.display().rows[0].text.contains("local original"));
        assert_eq!(std::fs::read_to_string(file)?,"external");Ok(())
    }
    #[test]
    fn original_toggle_review_discard_and_cancelled_recheck()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,file)=open(&t)?;
        let revision=v.draft_token().ok_or_else(||io::Error::other("draft"))?;
        assert!(v.draft_key(revision,Key::Insert("local "),Locale::En));
        assert!(action(&mut v,WorkspaceCommand::ShowOriginal));assert!(v.draft_token().is_none());
        assert!(!v.display().rows[0].text.contains("local"));
        assert!(action(&mut v,WorkspaceCommand::ShowDraft));
        assert!(action(&mut v,WorkspaceCommand::Recheck));
        let req=v.take().ok_or_else(||io::Error::other("request"))?;
        assert!(action(&mut v,WorkspaceCommand::Cancel));assert!(v.complete(req.run(),Locale::En));
        assert!(v.dirty_state().1);
        assert!(!action(&mut v,WorkspaceCommand::ConfirmDiscard));
        assert!(action(&mut v,WorkspaceCommand::ReviewDiscard));assert!(v.draft_token().is_none());
        let stale=v.revision;assert!(action(&mut v,WorkspaceCommand::CancelDiscard));
        assert!(!v.apply(stale,WorkspaceCommand::ConfirmDiscard,Locale::En));
        assert!(action(&mut v,WorkspaceCommand::ReviewDiscard));assert!(action(&mut v,WorkspaceCommand::ConfirmDiscard));
        assert!(v.draft.is_none());assert_eq!(std::fs::read_to_string(file)?,"original");Ok(())
    }
}


#[cfg(test)]
mod write_tests{
    use super::*;
    fn apply(v:&mut WorkspaceView,c:WorkspaceCommand)->bool{v.apply(v.revision,c,Locale::En)}
    fn finish(v:&mut WorkspaceView)->io::Result<()>{
        let r=v.take().ok_or_else(||io::Error::other("missing request"))?;assert!(v.complete(r.run(),Locale::En));Ok(())
    }
    fn setup(t:&tempfile::TempDir,enable:bool)->io::Result<(WorkspaceView,PathBuf)>{
        let root=t.path().join("source");let control=t.path().join("control");
        std::fs::create_dir(&root)?;std::fs::create_dir(&control)?;
        let path=root.join("a");std::fs::write(&path,"before")?;
        let mut v=WorkspaceView::default();v.configure(root,control);if enable{v.enable_write_lab();}
        assert!(apply(&mut v,WorkspaceCommand::Open));assert!(apply(&mut v,WorkspaceCommand::Load));finish(&mut v)?;
        assert!(apply(&mut v,WorkspaceCommand::Entry(0)));finish(&mut v)?;
        assert!(apply(&mut v,WorkspaceCommand::BeginDraft));
        let token=v.draft_token().ok_or_else(||io::Error::other("draft"))?;
        assert!(v.draft_key(token,Key::SelectAll,Locale::En));
        let token=v.draft_token().ok_or_else(||io::Error::other("draft"))?;
        assert!(v.draft_key(token,Key::Insert("after"),Locale::En));Ok((v,path))
    }
    #[test]
    fn default_read_only_and_review_is_not_mutation()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,path)=setup(&t,false)?;
        assert!(!apply(&mut v,WorkspaceCommand::ReviewSave));assert!(!apply(&mut v,WorkspaceCommand::ConfirmWrite));
        assert_eq!(std::fs::read_to_string(path)?,"before");Ok(())
    }
    #[test]
    fn review_confirmation_freezes_and_save_enables_guarded_rollback()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,path)=setup(&t,true)?;
        assert!(apply(&mut v,WorkspaceCommand::ReviewSave));assert!(!v.ready());assert!(v.draft_token().is_none());
        let stale=v.revision;assert!(apply(&mut v,WorkspaceCommand::CancelWrite));
        assert!(!v.apply(stale,WorkspaceCommand::ConfirmWrite,Locale::En));
        assert!(apply(&mut v,WorkspaceCommand::ReviewSave));assert!(apply(&mut v,WorkspaceCommand::ConfirmWrite));
        assert!(v.mutation_in_flight());assert!(!apply(&mut v,WorkspaceCommand::Cancel));v.leave();assert!(v.active());
        assert_eq!(std::fs::read_to_string(&path)?,"before");finish(&mut v)?;
        assert!(!v.dirty_state().1);assert_eq!(std::fs::read_to_string(&path)?,"after");assert!(v.receipt.is_some());
        assert!(apply(&mut v,WorkspaceCommand::ReviewRollback));assert!(apply(&mut v,WorkspaceCommand::ConfirmWrite));finish(&mut v)?;
        assert_eq!(std::fs::read_to_string(path)?,"before");assert!(!v.dirty_state().1);Ok(())
    }
    #[test]
    fn unknown_outcome_blocks_retry_and_preserves_draft()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,path)=setup(&t,true)?;
        assert!(apply(&mut v,WorkspaceCommand::ReviewSave));assert!(apply(&mut v,WorkspaceCommand::ConfirmWrite));
        let r=v.take().ok_or_else(||io::Error::other("request"))?;
        assert!(v.complete(WorkspaceCompletion{revision:r.revision,location:r.location,
            result:Ok(Payload::Mutation(Outcome::Uncertain{checkpoint:None}))},Locale::En));
        assert!(v.dirty_state().1);assert!(!apply(&mut v,WorkspaceCommand::ReviewSave));
        assert!(apply(&mut v,WorkspaceCommand::Recheck));finish(&mut v)?;
        assert!(!apply(&mut v,WorkspaceCommand::ReviewSave));assert_eq!(std::fs::read_to_string(path)?,"before");Ok(())
    }
}


#[cfg(test)]
mod write_startup_tests{
    use super::*;
    #[test]
    fn write_opt_in_is_explicit_and_only_after_workspace_paths()->io::Result<()>{
        let t=tempfile::tempdir()?;
        let root=t.path().join("source");
        let control=t.path().join("control");
        let args=vec![OsString::from("fixture"),OsString::from("--workspace-view"),
            root.as_os_str().to_owned(),control.as_os_str().to_owned()];
        let (_,config)=split_startup_args(args.clone())?;
        assert!(config.is_some_and(|(_,_,write)|!write));
        let mut enabled=args;enabled.push(OsString::from("--workspace-write-lab"));
        let (_,config)=split_startup_args(enabled.clone())?;
        assert!(config.is_some_and(|(_,_,write)|write));
        enabled.push(OsString::from("--workspace-write-lab"));
        assert!(split_startup_args(enabled).is_err());
        assert!(split_startup_args(vec![OsString::from("fixture"),OsString::from("--workspace-write-lab")]).is_err());
        Ok(())
    }
}
