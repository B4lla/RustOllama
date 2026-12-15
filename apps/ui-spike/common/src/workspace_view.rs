//! F00a source inspection and isolated memory-only drafts using the F04 laboratory.
//! Only the F04 cooperative lock may be created in the explicitly supplied control dir.
//! Default read-only. Explicit F04 laboratory opt-in allows reviewed mutations, not product authority.
use crate::{Action, ControlSpec, Display, Locale, Panel, Row, Text, Key, InputMode, git_capture::escaped};
use crate::workspace_draft::{Draft, External, PreparedBatch};
use crate::workspace_search::{self, QueryInput, Results as GlobalResults, Landing, Origin, DraftSnapshot, ScanRequest, Batch, ReplaceCapture, Replacement};
use crate::workspace_write::{self, Plan, Outcome, Status, Receipt, Rejection};
use crate::{ConflictChoice, workspace_conflict::{self, Extra, Choice, Review}};
use ai_workspace::{Workspace, Error, Listing, FileView, MAX_FILE};
use std::{ffi::OsString, io, path::PathBuf, sync::{Arc, atomic::{AtomicBool, Ordering}}};

const PAGE: usize = 50;
// Same count bound as the existing fixture editor; each draft retains its own bounded history.
const MAX_OPEN_DRAFTS: usize = crate::MAX_TABS;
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
    ShowObserved, ShowRecovery, ShowProposed, ReviewConflict(ConflictChoice), ReviewRecovery, ConfirmResolution, CancelResolution,
    ReviewForgetRecovery, ConfirmForgetRecovery, CancelForgetRecovery,
    BrowseFiles, OpenDrafts, ActivateDraft(usize),
    PinDraft(usize), PinPrevious, PinNext, UnpinDraft,
    FindDraft, GotoDraft, ReplaceDraft, SubmitInput, CancelInput, SearchNext, SearchPrevious, ClearSearch, ReplaceOne, ReplaceAll, FocusSpan(usize),
    BeginGlobalSearch, SubmitGlobalSearch, CancelGlobalSearch, ToggleGlobalAsciiCase, ToggleGlobalWholeWord, ToggleGlobalDrafts, OpenSearchHit(usize), BackToSearch,
    BeginBatch, ToggleBatchFile(usize), PrepareBatch, EditBatch, ConfirmBatch, CancelBatch,
    ToggleCodeView, ToggleCodeFold(usize), SetCodeFolds(bool),
}
impl WorkspaceCommand{
    pub(crate) fn needs_fresh_scope(self)->bool{
        matches!(self,Self::Load|Self::Parent|Self::Root|Self::Entry(_)|Self::BrowseFiles|Self::Recheck|Self::SubmitGlobalSearch|Self::OpenSearchHit(_)|Self::ReviewSave|Self::ReviewRollback|Self::ConfirmWrite)
    }
    pub fn focuses_editor(self)->bool{
        matches!(self,Self::FindDraft|Self::GotoDraft|Self::ReplaceDraft|Self::SubmitInput|Self::CancelInput|Self::SearchNext|Self::SearchPrevious|Self::ReplaceOne|Self::ReplaceAll|Self::FocusSpan(_)|Self::BeginGlobalSearch|Self::ToggleGlobalAsciiCase|Self::ToggleGlobalWholeWord|Self::ToggleGlobalDrafts|Self::BeginBatch|Self::EditBatch|Self::ToggleCodeView|Self::ToggleCodeFold(_)|Self::SetCodeFolds(_))
    }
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
enum Payload { Directory(Listing), File(Preview), Mutation(Outcome), GlobalSearch(GlobalResults) }
impl Payload {
    fn len(&self)->usize {match self{Self::Directory(d)=>d.entries.len(),Self::File(p)=>p.spans.len(),Self::Mutation(_)=>0,Self::GlobalSearch(results)=>results.hits.len()}}
}
pub struct WorkspaceRequest {
    #[cfg(all(target_os="linux",feature="offline-db"))]
    scope:Option<Option<crate::db_review::OperationScope>>,
    revision:u64, root:PathBuf, control:PathBuf, location:Location, cancel:Arc<AtomicBool>, mutation:Option<Plan>, scan:Option<ScanRequest>,
}
pub struct WorkspaceCompletion { revision:u64, location:Location, result:Result<Payload,Failure> }
impl WorkspaceRequest {
    pub fn revision(&self)->u64{self.revision}
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn bind_scope(&mut self,scope:Option<crate::db_review::OperationScope>){self.scope=Some(scope);}
    fn read(&self)->Result<Payload,Failure>{
        check_cancel(&self.cancel)?;
        // Existing F04 API checks portable paths, links, excluded directories,
        // limits and a cooperative lock. It is not safe for a hostile live tree.
        let workspace=Workspace::open(&self.root,&self.control)?;
        check_cancel(&self.cancel)?;
        if let Some(scan)=&self.scan{
            if matches!(self.location,Location::File(_)){return Err(Failure::Invalid);}
            return workspace_search::scan_with_drafts(&workspace,self.location.logical(),scan,&self.cancel).map(Payload::GlobalSearch);
        }
        let result=match &self.location{
            Location::Root=>Payload::Directory(workspace.list(None)?),
            Location::Directory(path)=>Payload::Directory(workspace.list(Some(path))?),
            Location::File(path)=>Payload::File(Preview::build(workspace.read(path,0,MAX_FILE)?,&self.cancel)?),
        };
        check_cancel(&self.cancel)?;
        Ok(result)
    }
    pub fn run(mut self)->WorkspaceCompletion{
        #[cfg(all(target_os="linux",feature="offline-db"))]
        if let Some(scope)=&self.scope{
            if !scope.as_ref().is_some_and(|s|s.verify(&self.root,Some(&self.control),self.mutation.is_some(),&self.cancel).is_ok()){
                let result=if self.mutation.is_some(){Ok(Payload::Mutation(Outcome::rejected_before_dispatch()))}else{Err(Failure::Invalid)};
                return WorkspaceCompletion{revision:self.revision,location:self.location,result};
            }
        }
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
/// Native tabs are projections, not document handles or permission grants.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct WorkspaceTabView {
    pub slot:usize, pub name:String, pub active:bool, pub pinned:bool, pub attention:bool,
    pub select:Option<Action>, pub pin:Option<Action>,
}
struct PinnedDraft { path:String, start:usize }
// Parked values have no pending requests, review or mutation authority.
struct ParkedDraft {
    path:String,
    base:Preview,
    draft:Draft,
    observed:Option<Preview>,
    recovery:Option<Preview>,
    status:Status,
    receipt:Option<Receipt>,
    extra:Option<Extra>,
    start:usize,
}
impl ParkedDraft {
    fn needs_attention(&self)->bool{self.draft.dirty()||self.recovery.is_some()||self.status.uncertain()}
}
enum HitStatus{ Verified{line:usize,offset:usize,row:Option<usize>}, Changed }
pub(crate) struct WorkspaceView {
    config:Option<(PathBuf,PathBuf)>,
    mapped_scope:Option<String>,
    active:bool,
    revision:u64,
    location:Location,
    pending:Option<WorkspaceRequest>,
    running:Option<(u64,Arc<AtomicBool>)>,
    payload:Option<Payload>,
    global_input:Option<QueryInput>,
    batch:Option<Batch>,
    batch_applied:Option<(usize,usize)>,
    search_running:bool,
    pending_hit:Option<Landing>,
    hit_status:Option<HitStatus>,
    back_results:Option<(Location,GlobalResults,usize)>,
    draft:Option<Draft>,
    parked:Vec<ParkedDraft>,
    pinned:Option<PinnedDraft>,
    pinned_view:Option<Display>,
    draft_list:bool,
    browse_location:Location,
    observed:Option<Preview>,
    recovery:Option<Preview>,
    extra:Option<Extra>,
    resolution:Option<Review>,
    forget_recovery:bool,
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
        Self{config:None,mapped_scope:None,active:false,revision:0,location:Location::Root,pending:None,running:None,
            payload:None,global_input:None,batch:None,batch_applied:None,search_running:false,pending_hit:None,hit_status:None,back_results:None,draft:None,parked:Vec::new(),pinned:None,pinned_view:None,draft_list:false,browse_location:Location::Root,observed:None,recovery:None,extra:None,resolution:None,forget_recovery:false,write_enabled:false,write_review:None,write_running:false,write_status:Status::Idle,receipt:None,failure:None,start:0,view:Display::empty(Panel::Explorer,0)}
    }
}
impl Drop for WorkspaceView{
    fn drop(&mut self){if let Some((_,flag))=&self.running{flag.store(true,Ordering::Release);}}
}
impl WorkspaceView{
    pub(crate) fn configure(&mut self,root:PathBuf,control:PathBuf){self.config=Some((root,control));}
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn mapped_scope(&self)->Option<&str>{self.mapped_scope.as_deref()}
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn can_unmap_files(&self)->bool{
        self.mapped_scope.is_some()&&self.revision<u64::MAX&&self.can_change_worktree()
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn unmap_files(&mut self)->bool{
        if !self.can_unmap_files(){return false;}
        let revision=self.revision+1;let mut next=Self::default();next.revision=revision;*self=next;true
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn can_switch_files(&self,binding:&crate::db_review::FileBinding)->bool{
        if self.busy()||self.mutation_in_flight()||self.revision>=u64::MAX-1{return false;}
        if self.write_enabled==binding.write_lab&&self.mapped_scope.as_deref()==Some(binding.label().as_str())&&
            self.config.as_ref().is_some_and(|(root,control)|root==&binding.root&&control==&binding.control){return true;}
        // No silent loss of drafts, recovery or a receipt from another root.
        self.open_count()==0&&self.attention_count()==0&&self.recovery.is_none()&&!self.write_status.uncertain()
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn activate_files(&mut self,binding:crate::db_review::FileBinding,locale:Locale)->bool{
        if !self.can_switch_files(&binding){return false;}
        let label=binding.label();
        if self.write_enabled==binding.write_lab&&self.mapped_scope.as_deref()==Some(label.as_str())&&self.config.as_ref().is_some_and(|(root,control)|root==&binding.root&&control==&binding.control){
            if self.active{return true;}
            return self.apply(self.revision,WorkspaceCommand::Open,locale);
        }
        let revision=self.revision+1;
        // Move the entire fresh view, not fields out of a type with Drop.
        let mut next=Self::default();
        next.config=Some((binding.root,binding.control));next.mapped_scope=Some(label);
        next.write_enabled=binding.write_lab;
        next.revision=revision;next.active=true;
        *self=next;
        if !self.enqueue(Location::Root){return false;}
        self.rebuild(locale);true
    }
    pub(crate) fn enable_write_lab(&mut self){if self.config.is_some(){self.write_enabled=true;}}
    pub(crate) fn can_change_worktree(&self)->bool{
        !self.busy()&&!self.mutation_in_flight()&&self.open_count()==0&&self.recovery.is_none()&&!self.write_status.uncertain()
    }
    pub(crate) fn mutation_in_flight(&self)->bool{
        self.write_running||self.pending.as_ref().is_some_and(|r|r.mutation.is_some())
    }
    fn save_plan(&self)->Option<Plan>{
        let draft=self.draft.as_ref()?;
        let Location::File(path)=&self.location else{return None;};
        if !self.write_enabled||self.extra.is_some()||self.resolution.is_some()||draft.input_active()||!draft.dirty()||draft.discard_review||self.write_status.uncertain()
            || matches!(draft.external,External::Changed(_)|External::Unavailable){return None;}
        Some(Plan::Save{path:path.clone(),before:draft.baseline_hash.clone(),after:draft.preview.file.sha256.clone(),text:draft.preview.file.text.clone()})
    }
    fn rollback_plan(&self)->Option<Plan>{
        let draft=self.draft.as_ref()?;let receipt=self.receipt.as_ref()?;
        let Location::File(path)=&self.location else{return None;};
        if !self.write_enabled||self.extra.is_some()||self.resolution.is_some()||draft.input_active()||draft.dirty()||draft.discard_review||self.write_status.uncertain()
            ||matches!(draft.external,External::Changed(_)|External::Unavailable)
            ||receipt.path!=*path||receipt.after!=draft.baseline_hash{return None;}
        Some(Plan::Rollback(receipt.clone()))
    }
    pub(crate) fn active(&self)->bool{self.active}
    pub(crate) fn display(&self)->&Display{&self.view}
    fn advance(&mut self)->bool{
        let Some(next)=self.revision.checked_add(1)else{return false;};self.revision=next;true
    }
    pub(crate) fn busy(&self)->bool{self.pending.is_some()||self.running.is_some()}
    fn cancelling(&self)->bool{self.running.as_ref().is_some_and(|(_,f)|f.load(Ordering::Acquire))}
    fn base_preview(&self)->Option<&Preview>{match &self.payload{Some(Payload::File(p))=>Some(p),_=>None}}
    fn current_preview(&self)->Option<&Preview>{
        if self.draft_list{return None;}
        if let Some(extra)=self.extra{
            return match extra{Extra::Observed=>self.observed.as_ref(),Extra::Recovery=>self.recovery.as_ref(),Extra::Proposed=>self.resolution.as_ref().map(|r|&r.proposed)};
        }
        if let Some(draft)=&self.draft {
            if !draft.show_original {return Some(&draft.preview);}
        }
        match &self.payload{Some(Payload::File(p))=>Some(p),_=>None}
    }
    fn code_draft(&self)->Option<&Draft>{
        if self.extra.is_some()||self.draft_list{return None;}
        self.draft.as_ref().filter(|d|d.code_enabled()&&!d.show_original)
    }
    fn code_language(&self)->Option<crate::code_view::Language>{
        match &self.location{
            Location::File(path)=>crate::code_view::Language::from_path(path),
            _=>None,
        }
    }
    fn code_path(&self)->bool{self.code_language().is_some()}
    fn total(&self)->usize{
        if let Some(draft)=self.code_draft(){return draft.code_count();}
        if self.batch.is_some(){
            return self.search_results().map_or(0,|r|r.captures.len());
        }
        if self.draft_list{return self.parked.len();}
        self.current_preview().map_or_else(||self.payload.as_ref().map_or(0,Payload::len),|p|p.spans.len())
    }
    fn open_count(&self)->usize{self.parked.len()+usize::from(self.draft.is_some())}
    pub(crate) fn attention_count(&self)->usize{
        self.parked.iter().filter(|d|d.needs_attention()).count()+usize::from(self.draft.as_ref().is_some_and(|d|d.dirty()||self.write_status.uncertain()||self.recovery.is_some()))
    }
    pub(crate) fn close_attention_rows(&self,locale:Locale)->Vec<String>{
        let prefix=tr(locale,"Workspace draft","Borrador de workspace");
        let mut rows=self.parked.iter().filter(|d|d.needs_attention()).map(|d|format!("{prefix}: {}",escaped(d.path.as_bytes(),256))).collect::<Vec<_>>();
        if self.draft.as_ref().is_some_and(|d|d.dirty()||self.write_status.uncertain()||self.recovery.is_some()){
            if let Location::File(path)=&self.location{rows.push(format!("{prefix}: {}",escaped(path.as_bytes(),256)));}
        }
        rows
    }
    pub(crate) fn dirty_state(&self)->(u64,bool){
        if self.open_count()==0{(0,false)}else{(self.revision,self.attention_count()>0)}
    }
    fn parked_index(&self,path:&str)->Option<usize>{self.parked.iter().position(|d|d.path==path)}
    fn search_hit_available(&self,hit:&workspace_search::Hit)->bool{
        match hit.origin{
            Origin::Disk=>self.parked_index(&hit.path).is_none(),
            Origin::Draft=>self.parked_index(&hit.path).and_then(|i|self.parked.get(i))
                .is_some_and(|d|d.draft.preview.file.sha256==hit.hash),
        }
    }
    fn search_results(&self)->Option<&GlobalResults>{
        match &self.payload{Some(Payload::GlobalSearch(results))=>Some(results),_=>None}
    }
    fn batch_available(&self,capture:&ReplaceCapture)->bool{
        match capture.origin{
            Origin::Disk=>self.parked_index(&capture.path).is_none()&&self.open_count()<MAX_OPEN_DRAFTS,
            Origin::Draft=>self.parked_index(&capture.path).and_then(|i|self.parked.get(i)).is_some_and(|d|
                d.draft.preview.file.sha256==capture.file.sha256&&!d.status.uncertain()
                &&!d.draft.input_active()&&!d.draft.discard_review
                &&!matches!(d.draft.external,External::Changed(_)|External::Unavailable)),
        }
    }
    fn batch_capacity(&self,slots:&[usize])->bool{
        let Some(results)=self.search_results()else{return false;};
        let mut new=0;
        for (i,&slot) in slots.iter().enumerate(){
            let Some(capture)=results.captures.get(slot)else{return false;};
            if slots[..i].contains(&slot)||!self.batch_available(capture){return false;}
            if capture.origin==Origin::Disk{new+=1;}
        }
        !slots.is_empty()&&self.open_count()+new<=MAX_OPEN_DRAFTS
    }
    fn batch_review(&self)->Option<Vec<Replacement>>{
        let batch=self.batch.as_ref()?;let results=self.search_results()?;
        if batch.input.rejected()||!self.batch_capacity(&batch.selected){return None;}
        let value=batch.input.query();
        batch.selected.iter().map(|&slot|results.captures.get(slot)?.review(slot,&results.query,&value)).collect()
    }
    /// Stage every edit and new draft first. No existing draft is mutated until
    /// every captured hash, replacement, capacity and editor limit is accepted.
    fn commit_batch(&mut self)->Option<(usize,usize)>{
        let batch=self.batch.as_ref()?;let review=batch.review.as_ref()?;
        if !self.batch_capacity(&batch.selected)||review.len()!=batch.selected.len(){return None;}
        let results=self.search_results()?;
        let mut staged:Vec<Option<PreparedBatch>>=(0..self.parked.len()).map(|_|None).collect();
        let mut new=Vec::new();let mut count=0usize;
        let value=batch.input.query();
        for (&slot,plan) in batch.selected.iter().zip(review){
            if slot!=plan.slot{return None;}
            let capture=results.captures.get(slot)?;
            let expected=capture.review(slot,&results.query,&value)?;
            if expected.before!=plan.before||expected.after!=plan.after||expected.text!=plan.text
                ||expected.changed!=plan.changed||expected.matches!=plan.matches{return None;}
            match capture.origin{
                Origin::Draft=>{
                    let index=self.parked_index(&capture.path)?;
                    let doc=self.parked.get(index)?;
                    *staged.get_mut(index)?=Some(doc.draft.prepare_batch(&plan.before,&plan.after,&plan.text)?);
                }
                Origin::Disk=>{
                    let file=&capture.file;
                    let base=Preview::build(FileView{offset:0,total_bytes:file.total_bytes,text:file.text.clone(),
                        sha256:file.sha256.clone()},&AtomicBool::new(false)).ok()?;
                    let mut draft=Draft::new(&base)?;
                    let prepared=draft.prepare_batch(&plan.before,&plan.after,&plan.text)?;
                    draft.install_batch(prepared);
                    new.push(ParkedDraft{path:capture.path.clone(),base,draft,observed:None,recovery:None,
                        status:Status::Idle,receipt:None,extra:None,start:0});
                }
            }
            count+=plan.changed;
        }
        let files=review.len();
        // These are infallible moves; every fallible check is above.
        for (doc,prepared) in self.parked.iter_mut().zip(staged){
            if let Some(prepared)=prepared{
                doc.draft.install_batch(prepared);doc.extra=None;doc.start=0;
                if let Some(pin)=self.pinned.as_mut().filter(|pin|pin.path==doc.path){pin.start=0;}
            }
        }
        self.parked.extend(new);
        Some((files,count))
    }
    fn capture_search_drafts(&self)->Vec<DraftSnapshot>{
        self.parked.iter().map(|d|{
            let file=&d.draft.preview.file;
            DraftSnapshot{path:d.path.clone(),file:FileView{offset:file.offset,total_bytes:file.total_bytes,
                text:file.text.clone(),sha256:file.sha256.clone()}}
        }).collect()
    }
    fn pinned_document(&self)->Option<(&PinnedDraft,&ParkedDraft)>{
        let pin=self.pinned.as_ref()?;
        Some((pin,self.parked.get(self.parked_index(&pin.path)?)?))
    }
    pub(crate) fn pinned_display(&self)->Option<&Display>{if self.active{self.pinned_view.as_ref()}else{None}}
    pub(crate) fn pinned_caption(&self,locale:Locale)->String{
        let Some((_,d))=self.pinned_document()else{return String::new();};
        format!("{} · {} · SHA-256 {}",tr(locale,"Pinned draft (read-only)","Borrador fijado (solo lectura)"),escaped(d.path.as_bytes(),256),d.draft.preview.file.sha256)
    }
    pub(crate) fn pin_action(&self,command:WorkspaceCommand)->Option<Action>{self.action(command)}
    pub(crate) fn tabs(&self)->Vec<WorkspaceTabView>{
        if !self.active{return Vec::new();}
        let mut tabs=self.parked.iter().enumerate().map(|(i,d)|WorkspaceTabView{
            slot:i,name:escaped(d.path.as_bytes(),120),active:false,pinned:self.pinned.as_ref().is_some_and(|p|p.path==d.path),
            attention:d.needs_attention(),select:self.action(WorkspaceCommand::ActivateDraft(i)),pin:self.action(WorkspaceCommand::PinDraft(i)),
        }).collect::<Vec<_>>();
        if let (Location::File(path),Some(d))=(&self.location,&self.draft){
            tabs.push(WorkspaceTabView{slot:MAX_OPEN_DRAFTS,name:escaped(path.as_bytes(),120),active:true,pinned:false,
                attention:d.dirty()||self.recovery.is_some()||self.write_status.uncertain(),select:None,pin:None});
        }
        tabs.sort_by(|a,b|a.name.cmp(&b.name));tabs
    }
    fn rebuild_pin(&mut self){
        self.pinned_view=if self.active{
            self.pinned_document().map(|(pin,d)|{
                let mut page=Display::empty(Panel::Explorer,pin.start);
                let p=&d.draft.preview;
                let end=pin.start.saturating_add(PAGE).min(p.spans.len());
                let rows=(pin.start..end).filter_map(|i|{
                    let span=p.spans.get(i)?;
                    let bytes=p.file.text.as_bytes().get(span.start..span.end)?;
                    Some(Row{index:i,text:format!("{:06}{} · {}",span.line,if span.continuation{"+"}else{" "},escaped(bytes,CHUNK)),
                        action:None,diff:None,diff_pair:None,terminal:None,chat:None,code:None,fold_action:None})
                }).collect();
                page.rows=Arc::new(rows);page.has_more=end<p.spans.len();page
            })
        }else{None};
    }
    fn can_park(&self)->bool{
        if self.draft.is_none(){return true;}
        matches!(&self.location,Location::File(path) if self.parked_index(path).is_none())
            &&self.base_preview().is_some()&&self.parked.len()<MAX_OPEN_DRAFTS
            &&!self.busy()&&self.write_review.is_none()&&self.resolution.is_none()&&!self.forget_recovery
            &&self.draft.as_ref().is_some_and(|d|!d.discard_review&&!d.input_active())
    }
    fn park(&mut self)->bool{
        if !self.can_park(){return false;}
        if self.draft.is_none(){return true;}
        let Location::File(path)=&self.location else{return false;};
        let path=path.clone();
        let Some(Payload::File(base))=self.payload.take()else{return false;};
        let Some(draft)=self.draft.take()else{return false;};
        self.parked.push(ParkedDraft{path,base,draft,observed:self.observed.take(),recovery:self.recovery.take(),
            status:std::mem::take(&mut self.write_status),receipt:self.receipt.take(),extra:self.extra.take(),start:self.start});
        self.start=0;self.failure=None;true
    }
    fn activate_parked(&mut self,index:usize)->bool{
        if self.busy()||self.draft.is_some()||index>=self.parked.len(){return false;}
        let parked=self.parked.remove(index);
        self.back_results=None;self.hit_status=None;self.pending_hit=None;
        // Never show a stale second view of a document that becomes editable.
        if self.pinned.as_ref().is_some_and(|p|p.path==parked.path){self.pinned=None;self.pinned_view=None;}
        self.location=Location::File(parked.path);self.payload=Some(Payload::File(parked.base));self.draft=Some(parked.draft);
        self.observed=parked.observed;self.recovery=parked.recovery;self.extra=parked.extra;
        self.write_status=parked.status;self.receipt=parked.receipt;self.start=parked.start;self.failure=None;self.draft_list=false;
        true
    }
    fn browse_target(&self)->Location{
        match &self.location{Location::File(_)=>self.location.parent().unwrap_or(Location::Root),_=>self.browse_location.clone()}
    }
    // A file-origin query edits only its own input until explicit submission.
    fn search_scope(&self)->Location{
        self.location.parent().filter(|_|matches!(self.location,Location::File(_)))
            .unwrap_or_else(||self.location.clone())
    }
    fn clear_observation(&mut self){
        self.observed=None;self.resolution=None;
        if matches!(self.extra,Some(Extra::Observed|Extra::Proposed)){self.extra=None;self.start=0;}
    }
    fn close_resolution(&mut self){
        self.resolution=None;
        if self.extra==Some(Extra::Proposed){self.extra=None;self.start=0;}
    }
    fn proposed(&self,choice:Choice)->Option<Review>{
        let draft=self.draft.as_ref()?;let base=self.base_preview()?;
        if draft.discard_review||self.write_status.uncertain()||base.file.sha256!=draft.baseline_hash{return None;}
        let target=match choice{
            Choice::External(_)=>{
                let observed=self.observed.as_ref()?;
                if !matches!(&draft.external,External::Changed(hash) if *hash==observed.file.sha256){return None;}
                observed
            }
            Choice::Restore=>base,
        };
        Review::build(choice,base,&draft.preview,target,self.recovery.as_ref())
    }
    fn resolution_current(&self)->bool{
        let Some(review)=self.resolution.as_ref()else{return false;};
        let Some(base)=self.base_preview()else{return false;};
        let Some(draft)=self.draft.as_ref()else{return false;};
        let target=match review.choice{Choice::External(_)=>self.observed.as_ref(),Choice::Restore=>Some(base)};
        !self.write_status.uncertain()&&target.is_some_and(|p|review.matches(base,&draft.preview,p))
    }
    fn accept_resolution(&mut self)->bool{
        if !self.resolution_current(){return false;}
        let Some(review)=self.resolution.as_ref()else{return false;};
        let Some(draft)=self.draft.as_ref()else{return false;};
        let Some(base)=self.base_preview()else{return false;};
        let external=matches!(review.choice,Choice::External(_));
        let target=if external{let Some(observed)=self.observed.as_ref()else{return false;};observed}else{base};
        let Some(mut next)=Draft::rebased(target,&review.proposed.file.text)else{return false;};
        let Ok(recovery)=workspace_conflict::snapshot(&draft.preview.file.text)else{return false;};
        if external{
            let Some(observed)=self.observed.take()else{return false;};
            self.payload=Some(Payload::File(observed));
            self.receipt=None;self.write_status=Status::Idle;
            next.external=External::Matches;
        }else{
            // Restoring an old local copy cannot erase a known conflict.
            next.external=match &draft.external{External::Unknown=>External::Unknown,External::Matches=>External::Matches,
                External::Changed(hash)=>External::Changed(hash.clone()),External::Unavailable=>External::Unavailable};
        }
        self.draft=Some(next);self.recovery=Some(recovery);self.resolution=None;self.extra=None;self.start=0;true
    }
    pub(crate) fn draft_enter_reads_disk(&self)->bool{self.global_input.is_some()}
    pub(crate) fn draft_token(&self)->Option<u64>{
        if self.active&&!self.busy()&&(self.global_input.is_some()||self.batch.as_ref().is_some_and(|b|b.review.is_none()))&&self.revision<u64::MAX{return Some(self.revision);}
        (self.active&&!self.busy()&&self.write_review.is_none()&&self.resolution.is_none()&&!self.forget_recovery&&self.extra.is_none()&&self.revision<u64::MAX&&self.draft.as_ref().is_some_and(|d|!d.show_original&&!d.discard_review)).then_some(self.revision)
    }
    pub(crate) fn draft_hint(&self)->Text{
        if self.batch.is_some(){Text::WorkspaceBatchHint}else if self.global_input.is_some(){Text::WorkspaceGlobalHint}else{self.draft.as_ref().map_or(Text::WorkspaceInput,Draft::input_hint)}
    }
    fn caret_span(&self)->Option<usize>{
        if let Some(draft)=self.code_draft(){return Some(draft.code_caret());}
        let draft=self.draft.as_ref()?;
        let spans=&draft.preview.spans;
        let last=spans.last()?;
        if draft.preview.limited&&draft.head()>=last.end{return None;}
        Some(spans.partition_point(|span|span.end<=draft.head()).min(spans.len()-1))
    }
    fn reveal_caret(&mut self){
        if let Some(draft)=self.draft.as_mut(){draft.reveal_code_selection();}
        self.start=self.caret_span().map_or_else(||self.last(),|i|i/PAGE*PAGE);
    }
    fn adjacent_page(&self,forward:bool)->Option<usize>{
        if let Some(draft)=self.code_draft(){return draft.code_adjacent_page(self.start,forward,PAGE);}
        if forward{(self.start<self.last()).then(||self.start+PAGE)}
        else{self.start.checked_sub(PAGE)}
    }
    pub(crate) fn focus_row(&self)->Option<usize>{
        if !self.active||self.busy()||self.global_input.is_some()||self.batch.is_some(){return None;}
        let row=if self.draft.is_none(){
            match self.hit_status.as_ref(){Some(HitStatus::Verified{row:Some(row),..})=>*row,_=>return None}
        }else{
            if self.draft_token().is_none(){return None;}
            self.caret_span()?
        };
        if self.code_draft().is_some(){return self.view.rows.iter().position(|r|r.index==row);}
        (row>=self.start&&row<self.start.saturating_add(PAGE)).then(||row-self.start)
    }
    pub(crate) fn draft_input(&self)->String{
        if self.draft_token().is_none(){return String::new();}
        if let Some(batch)=&self.batch{return batch.input.caption();}
        if let Some(input)=&self.global_input{return input.caption();}
        self.draft.as_ref().map_or_else(String::new,Draft::input_caption)
    }
    pub(crate) fn draft_selection(&self,revision:u64)->Option<String>{
        if self.draft_token()!=Some(revision){return None;}
        if let Some(batch)=&self.batch{return batch.input.selected();}
        if let Some(input)=&self.global_input{return input.selected();}
        self.draft.as_ref()?.selected_text()
    }
    pub(crate) fn draft_key(&mut self,revision:u64,key:Key<'_>,locale:Locale)->bool{
        if self.draft_token()!=Some(revision){return false;}
        if self.batch.is_some(){
            match key{
                Key::Enter=>return self.apply(revision,WorkspaceCommand::PrepareBatch,locale),
                Key::Escape=>return self.apply(revision,WorkspaceCommand::CancelBatch,locale),
                _=>{},
            }
            let Some(batch)=self.batch.as_mut()else{return false;};
            if !batch.input.key(key){return false;}
            batch.rejected=false;let _=self.advance();self.rebuild(locale);return true;
        }
        if self.global_input.is_some(){
            match key{
                Key::Enter=>return self.apply(revision,WorkspaceCommand::SubmitGlobalSearch,locale),
                Key::Escape=>return self.apply(revision,WorkspaceCommand::CancelGlobalSearch,locale),
                _=>{},
            }
            if !self.global_input.as_mut().is_some_and(|input|input.key(key)){return false;}
            let _=self.advance();self.rebuild(locale);return true;
        }
        let Some(draft)=self.draft.as_mut()else{return false;};
        if !draft.key(key){return false;}
        if !draft.input_active(){self.reveal_caret();}
        let _=self.advance();self.rebuild(locale);true
    }
    fn last(&self)->usize{self.total().saturating_sub(1)/PAGE*PAGE}
    fn can(&self,command:WorkspaceCommand)->bool{
        use WorkspaceCommand::*;
        if self.config.is_none()||self.revision==u64::MAX||self.mutation_in_flight(){return false;}
        if let Some(batch)=&self.batch{
            if !self.active||self.busy(){return false;}
            return match command{
                CancelBatch=>true,
                EditBatch=>batch.review.is_some(),
                ConfirmBatch=>batch.review.is_some()&&self.batch_capacity(&batch.selected),
                PrepareBatch=>batch.review.is_none()&&!batch.input.rejected()&&self.batch_capacity(&batch.selected),
                ToggleBatchFile(slot)=>batch.review.is_none()&&self.search_results().is_some_and(|r|
                    r.captures.get(slot).is_some_and(|c|batch.selected.contains(&slot)||self.batch_available(c))),
                _=>false,
            };
        }
        if let Some(input)=&self.global_input{
            return self.active&&!self.busy()&&match command{
                SubmitGlobalSearch=>input.valid()&&self.can_park(),CancelGlobalSearch|ToggleGlobalAsciiCase|ToggleGlobalWholeWord|ToggleGlobalDrafts=>true,_=>false,
            };
        }
        if let Some(plan)=&self.write_review{
            return self.active&&!self.busy()&&match command{
                CancelWrite=>true,
                ConfirmWrite=>if plan.rollback(){self.rollback_plan().as_ref()==Some(plan)}else{self.save_plan().as_ref()==Some(plan)},
                _=>false,
            };
        }
        if self.forget_recovery{
            return self.active&&!self.busy()&&match command{
                ConfirmForgetRecovery|CancelForgetRecovery=>self.recovery.is_some(),
                Previous|First=>self.start>0,Next|Last=>self.start<self.last(),
                _=>false,
            };
        }
        if self.resolution.is_some(){
            return self.active&&!self.busy()&&match command{
                CancelResolution=>true,ConfirmResolution=>self.resolution_current(),
                ShowProposed=>self.extra!=Some(Extra::Proposed),
                ShowObserved=>self.observed.is_some()&&self.extra!=Some(Extra::Observed),
                ShowRecovery=>self.recovery.is_some()&&self.extra!=Some(Extra::Recovery),
                ShowOriginal|ShowDraft=>true,
                Previous|First=>self.start>0,Next|Last=>self.start<self.last(),
                _=>false,
            };
        }
        // A pending query/replacement review cannot be parked, written, or reused in another document.
        if let Some(draft)=self.draft.as_ref().filter(|d|d.input_active()){
            if self.draft_token().is_none(){return false;}
            return match command{
                SubmitInput|CancelInput=>true,
                ReplaceOne=>draft.reviewed_replace(false).is_some(),
                ReplaceAll=>draft.reviewed_replace(true).is_some(),
                _=>false,
            };
        }
        // Tab selection and pin navigation are separate from fixture actions.
        // Reviews above block all switching; a discard review also freezes tabs.
        if matches!(command,ActivateDraft(_)|PinDraft(_)|PinPrevious|PinNext|UnpinDraft){
            if !self.active||self.busy()||self.draft.as_ref().is_some_and(|d|d.discard_review){return false;}
            return match command{
                ActivateDraft(index)=>index<self.parked.len()&&self.can_park(),
                PinDraft(index)=>self.parked.get(index).is_some_and(|d|!self.pinned.as_ref().is_some_and(|p|p.path==d.path)),
                PinPrevious=>self.pinned_document().is_some_and(|(pin,_)|pin.start>0),
                PinNext=>self.pinned_document().is_some_and(|(pin,d)|pin.start.saturating_add(PAGE)<d.draft.preview.spans.len()),
                UnpinDraft=>self.pinned.is_some(),_=>false,
            };
        }
        if self.draft_list{
            return match command{
                Open=>!self.active,Close=>self.active,
                BrowseFiles=>self.active&&!self.busy(),
                ActivateDraft(index)=>self.active&&!self.busy()&&index<self.parked.len(),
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
            Previous=>self.active&&!self.busy()&&self.adjacent_page(false).is_some(),
            Next=>self.active&&!self.busy()&&self.adjacent_page(true).is_some(),
            First=>self.active&&!self.busy()&&self.start>0,
            Last=>self.active&&!self.busy()&&self.start<self.last(),
            Entry(index)=>self.active&&!self.busy()&&!drafting&&index>=self.start&&index<self.start.saturating_add(PAGE)
                &&matches!(&self.payload,Some(Payload::Directory(d)) if index<d.entries.len()),
            BeginDraft=>self.active&&!self.busy()&&!drafting&&self.open_count()<MAX_OPEN_DRAFTS
                &&matches!(&self.location,Location::File(path) if self.parked_index(path).is_none())
                &&matches!(&self.payload,Some(Payload::File(p)) if Draft::eligible(p)),
            ShowOriginal=>self.active&&!self.busy()&&self.draft.as_ref().is_some_and(|d|(!d.show_original||self.extra.is_some())&&!d.discard_review),
            ShowDraft=>self.active&&!self.busy()&&self.draft.as_ref().is_some_and(|d|(d.show_original||self.extra.is_some())&&!d.discard_review),
            UndoDraft|RedoDraft=>self.draft_token().is_some()&&self.draft.as_ref().is_some_and(|d|d.can_history(command==UndoDraft)),
            Recheck=>self.active&&!self.busy()&&self.draft.as_ref().is_some_and(|d|!d.discard_review),
            ReviewDiscard=>self.active&&!self.busy()&&self.draft.as_ref().is_some_and(|d|!d.discard_review),
            CancelDiscard|ConfirmDiscard=>self.active&&!self.busy()&&self.draft.as_ref().is_some_and(|d|d.discard_review),
            ReviewSave=>self.active&&!self.busy()&&self.save_plan().is_some(),
            ReviewRollback=>self.active&&!self.busy()&&self.rollback_plan().is_some(),
            CancelWrite|ConfirmWrite=>false,
            ShowObserved=>self.active&&!self.busy()&&self.observed.is_some()&&self.extra!=Some(Extra::Observed)&&self.draft.as_ref().is_some_and(|d|!d.discard_review),
            ShowRecovery=>self.active&&!self.busy()&&self.recovery.is_some()&&self.extra!=Some(Extra::Recovery)&&self.draft.as_ref().is_some_and(|d|!d.discard_review),
            ReviewConflict(choice)=>self.active&&!self.busy()&&self.proposed(Choice::External(choice)).is_some(),
            ReviewRecovery=>self.active&&!self.busy()&&self.recovery.is_some()&&self.proposed(Choice::Restore).is_some(),
            ShowProposed|ConfirmResolution|CancelResolution=>false,
            ReviewForgetRecovery=>self.active&&!self.busy()&&self.recovery.is_some()&&self.draft.as_ref().is_some_and(|d|!d.discard_review),
            ConfirmForgetRecovery|CancelForgetRecovery=>false,
            BrowseFiles=>self.active&&!self.busy()&&drafting&&self.can_park(),
            OpenDrafts=>self.active&&!self.busy()&&self.open_count()>0&&self.can_park(),
            ActivateDraft(_)|PinDraft(_)|PinPrevious|PinNext|UnpinDraft=>false,
            FindDraft|GotoDraft|ReplaceDraft=>self.draft_token().is_some()&&self.draft.as_ref().is_some_and(|d|d.can_open_input(match command{
                FindDraft=>InputMode::Find,GotoDraft=>InputMode::Line,_=>InputMode::Replace})),
            SearchNext|SearchPrevious=>self.draft_token().is_some()&&self.draft.as_ref().is_some_and(Draft::can_step),
            ClearSearch=>self.draft_token().is_some()&&self.draft.as_ref().is_some_and(Draft::search_has_results),
            FocusSpan(index)=>self.draft_token().is_some()&&index>=self.start&&index<self.start.saturating_add(PAGE)
                &&if let Some(d)=self.code_draft(){index<d.code_count()&&!d.code_hidden(index)}
                else{self.draft.as_ref().is_some_and(|d|index<d.preview.spans.len())},
            ToggleCodeView=>self.code_path()&&self.draft_token().is_some()
                &&self.draft.as_ref().is_some_and(Draft::can_toggle_code),
            ToggleCodeFold(line)=>self.draft_token().is_some()&&line>self.start&&line<=self.start.saturating_add(PAGE)
                &&self.code_draft().is_some_and(|d|line<=d.code_count()&&!d.code_hidden(line-1)&&d.can_toggle_fold(line)),
            SetCodeFolds(collapse)=>self.draft_token().is_some()&&self.code_draft().is_some_and(|d|d.can_set_folds(collapse)),
            SubmitInput|CancelInput|ReplaceOne|ReplaceAll=>false,
            BeginBatch=>self.active&&!self.busy()&&!drafting&&self.search_results().is_some_and(|r|
                r.captures.iter().any(|c|self.batch_available(c))),
            ToggleBatchFile(_)|PrepareBatch|EditBatch|ConfirmBatch|CancelBatch=>false,
            BeginGlobalSearch=>self.active&&!self.busy()&&if matches!(self.location,Location::File(_)){
                self.base_preview().is_some()&&self.can_park()
            }else{!drafting},
            OpenSearchHit(index)=>self.active&&!self.busy()&&!drafting&&index>=self.start&&index<self.start.saturating_add(PAGE)
                &&matches!(&self.payload,Some(Payload::GlobalSearch(results)) if results.hits.get(index).is_some_and(|hit|self.search_hit_available(hit))),
            BackToSearch=>self.active&&!self.busy()&&self.back_results.is_some()&&self.can_park(),
            SubmitGlobalSearch|CancelGlobalSearch|ToggleGlobalAsciiCase|ToggleGlobalWholeWord|ToggleGlobalDrafts=>false,
        }
    }
    fn action(&self,command:WorkspaceCommand)->Option<Action>{
        self.can(command).then_some(Action::WorkspaceView{revision:self.revision,command})
    }
    pub(crate) fn controls(&self)->Vec<ControlSpec>{
        use WorkspaceCommand::*;
        if self.config.is_none(){return Vec::new();}
        let spec=|id,label,command|ControlSpec{id,label,action:self.action(command),selected:false};
        if !self.active{return vec![spec("workspace-open",if self.open_count()>0{Text::WorkspaceResume}else{Text::WorkspaceOpen},Open)];}
        if self.draft_list{return vec![spec("workspace-close",Text::WorkspaceClose,Close),spec("workspace-browse",Text::WorkspaceBrowse,BrowseFiles)];}
        if let Some(batch)=&self.batch{
            return if batch.review.is_some(){
                vec![spec("workspace-batch-confirm",Text::WorkspaceBatchConfirm,ConfirmBatch),
                    spec("workspace-batch-edit",Text::WorkspaceBatchEdit,EditBatch),
                    spec("workspace-batch-cancel",Text::CloseCancel,CancelBatch)]
            }else{
                vec![spec("workspace-batch-prepare",Text::WorkspaceBatchPrepare,PrepareBatch),
                    spec("workspace-batch-cancel",Text::CloseCancel,CancelBatch)]
            };
        }
        if let Some(input)=&self.global_input{
            let mut ascii=spec("workspace-global-ascii",Text::WorkspaceGlobalAsciiCase,ToggleGlobalAsciiCase);
            ascii.selected=input.ignore_ascii_case();
            let mut word=spec("workspace-global-word",Text::WorkspaceGlobalWholeWord,ToggleGlobalWholeWord);
            word.selected=input.whole_word();
            let mut drafts=spec("workspace-global-drafts",Text::WorkspaceGlobalDrafts,ToggleGlobalDrafts);
            drafts.selected=input.include_drafts();
            return vec![ascii,word,drafts,spec("workspace-global-submit",Text::WorkspaceGlobalRun,SubmitGlobalSearch),
                spec("workspace-global-cancel-input",Text::CloseCancel,CancelGlobalSearch)];
        }
        if let Some(draft)=self.draft.as_ref().filter(|d|d.input_active()){
            let mut input=vec![spec("workspace-submit-input",Text::WorkspaceSubmitInput,SubmitInput),spec("workspace-cancel-input",Text::CloseCancel,CancelInput)];
            if draft.input_hint()==Text::ReplaceHint{
                input.extend([spec("workspace-replace-one",Text::ReplaceCurrent,ReplaceOne),spec("workspace-replace-all",Text::ReplaceAll,ReplaceAll)]);
            }
            return input;
        }
        let mut result=vec![spec("workspace-close",Text::WorkspaceClose,Close),
            spec("workspace-load",Text::WorkspaceLoad,Load),spec("workspace-cancel",Text::WorkspaceCancel,Cancel),
            spec("workspace-parent",Text::WorkspaceParent,Parent),spec("workspace-root",Text::WorkspaceRoot,Root)];
        if self.open_count()>0{result.push(spec("workspace-open-drafts",Text::WorkspaceOpenDrafts,OpenDrafts));}
        if self.back_results.is_some(){result.push(spec("workspace-back-results",Text::WorkspaceBackResults,BackToSearch));}
        let search_label=if matches!(self.location,Location::File(_)){Text::WorkspaceGlobalFromFile}
            else if matches!(&self.payload,Some(Payload::GlobalSearch(_))){Text::WorkspaceGlobalEdit}
            else{Text::WorkspaceGlobalFind};
        result.push(spec("workspace-global-find",search_label,BeginGlobalSearch));
        if self.search_results().is_some(){
            result.push(spec("workspace-batch-open",Text::WorkspaceBatchOpen,BeginBatch));
        }
        if self.draft.is_some(){
            result.push(spec("workspace-browse",Text::WorkspaceBrowse,BrowseFiles));
            if self.code_path(){
                let mut code=spec("workspace-code-view",Text::WorkspaceCodeView,ToggleCodeView);
                code.selected=self.code_draft().is_some();
                result.push(code);
                if self.code_draft().is_some(){
                    result.extend([spec("workspace-code-fold-all",Text::FoldAll,SetCodeFolds(true)),
                        spec("workspace-code-unfold-all",Text::UnfoldAll,SetCodeFolds(false))]);
                }
            }
            result.extend([
                spec("workspace-original",Text::WorkspaceOriginal,ShowOriginal),
                spec("workspace-draft",Text::WorkspaceDraft,ShowDraft),
                spec("workspace-undo",Text::Undo,UndoDraft),spec("workspace-redo",Text::Redo,RedoDraft),
                spec("workspace-find",Text::Find,FindDraft),spec("workspace-goto",Text::GoToLine,GotoDraft),
                spec("workspace-replace",Text::ReplaceInput,ReplaceDraft),spec("workspace-search-prev",Text::PreviousMatch,SearchPrevious),
                spec("workspace-search-next",Text::NextMatch,SearchNext),spec("workspace-clear-search",Text::ClearFind,ClearSearch),
                spec("workspace-recheck",Text::WorkspaceRecheck,Recheck),
                spec("workspace-review-discard",Text::WorkspaceReviewDiscard,ReviewDiscard),
                spec("workspace-cancel-discard",Text::CloseCancel,CancelDiscard),
                spec("workspace-confirm-discard",Text::WorkspaceConfirmDiscard,ConfirmDiscard),
            ]);
        }else if matches!(&self.payload,Some(Payload::File(_))){
            result.push(spec("workspace-begin-draft",Text::WorkspaceBeginDraft,BeginDraft));
        }
        if self.observed.is_some(){
            result.extend([spec("workspace-observed",Text::ConflictObserved,ShowObserved),
                spec("workspace-keep-local",Text::ConflictKeep,ReviewConflict(ConflictChoice::KeepLocal)),
                spec("workspace-use-observed",Text::ConflictUse,ReviewConflict(ConflictChoice::UseObserved)),
                spec("workspace-merge",Text::ConflictMerge,ReviewConflict(ConflictChoice::MergeDisjoint))]);
        }
        if self.recovery.is_some(){
            result.extend([spec("workspace-recovery",Text::WorkspaceRecoveryView,ShowRecovery),
                spec("workspace-restore-recovery",Text::WorkspaceRecoveryReview,ReviewRecovery),
                spec("workspace-forget-recovery",Text::WorkspaceForgetRecovery,ReviewForgetRecovery)]);
            if self.forget_recovery{result.extend([spec("workspace-cancel-forget",Text::CloseCancel,CancelForgetRecovery),
                spec("workspace-confirm-forget",Text::WorkspaceConfirmForget,ConfirmForgetRecovery)]);}
        }
        if self.resolution.is_some(){
            result.extend([spec("workspace-proposed",Text::WorkspaceProposed,ShowProposed),
                spec("workspace-cancel-resolution",Text::CloseCancel,CancelResolution),
                spec("workspace-confirm-resolution",Text::WorkspaceConfirmResolution,ConfirmResolution)]);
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
    fn clear(&mut self){self.payload=None;self.start=0;self.hit_status=None;self.pending_hit=None;self.batch=None;self.batch_applied=None;}
    fn cancel(&mut self){
        if self.mutation_in_flight(){return;}
        self.write_review=None;
        self.forget_recovery=false;
        self.clear_observation();
        self.pending=None;self.global_input=None;self.pending_hit=None;
        if let Some((_,flag))=&self.running{flag.store(true,Ordering::Release);}
        if let Some(draft)=self.draft.as_mut(){
            draft.external=External::Unknown;draft.discard_review=false;draft.cancel_input();
        }else{self.clear();}
        self.failure=Some(Failure::Cancelled);
    }
    pub(crate) fn leave(&mut self){
        if self.mutation_in_flight(){return;}
        self.write_review=None;
        self.forget_recovery=false;
        self.close_resolution();self.global_input=None;self.back_results=None;self.batch=None;self.batch_applied=None;
        if self.active{
            if self.busy(){self.cancel();}
            if let Some(draft)=self.draft.as_mut(){draft.discard_review=false;draft.cancel_input();}
            else{self.clear();self.location=Location::Root;}
            self.active=false;self.failure=None;
            self.view=Display::empty(Panel::Explorer,0);
            self.pinned_view=None;
        }
        let _=self.advance();
    }
    fn enqueue(&mut self,location:Location)->bool{
        if let Location::File(path)=&location{
            if let Some(index)=self.parked_index(path){return self.activate_parked(index);}
        }
        let Some((root,control))=self.config.clone()else{return false;};
        self.back_results=None;self.draft_list=false;
        if !matches!(location,Location::File(_)){self.browse_location=location.clone();}
        self.clear();self.failure=None;self.location=location.clone();self.receipt=None;self.write_status=Status::Idle;
        self.clear_observation();self.recovery=None;self.extra=None;
        self.pending=Some(WorkspaceRequest{#[cfg(all(target_os="linux",feature="offline-db"))] scope:None,revision:self.revision,root,control,location,cancel:Arc::new(AtomicBool::new(false)),mutation:None,scan:None});
        true
    }
    pub(crate) fn apply(&mut self,revision:u64,command:WorkspaceCommand,locale:Locale)->bool{
        use WorkspaceCommand::*;
        if self.revision!=revision||!self.can(command){return false;}
        // Resolve only the accepted listing's row, never a path from a callback.
        let destination=match command{
            Load=>Some(self.location.clone()),Parent=>self.location.parent(),Root=>Some(Location::Root),
            BrowseFiles=>Some(if self.draft_list{self.browse_location.clone()}else{self.browse_target()}),
            Entry(index)=>match &self.payload{
                Some(Payload::Directory(d))=>d.entries.get(index).and_then(|e|self.location.child(&e.name,e.directory)),
                _=>None,
            },
            _=>None,
        };
        if !self.advance(){return false;}
        match command{
            Open=>{
                self.active=true;self.failure=None;
                if self.draft.is_none()&&!self.parked.is_empty(){self.draft_list=true;self.start=0;self.payload=None;}
            }
            Close=>{
                if self.busy(){self.cancel();}
                if let Some(draft)=self.draft.as_mut(){draft.discard_review=false;draft.cancel_input();}
                else{self.clear();self.location=Location::Root;}
                self.active=false;self.failure=None;self.back_results=None;
            }
            Cancel=>self.cancel(),
            BeginBatch=>{
                self.batch=Some(Batch::new(self.start));self.start=0;self.batch_applied=None;
            }
            ToggleBatchFile(slot)=>{
                let Some(batch)=self.batch.as_mut()else{return false;};batch.toggle(slot);
            }
            PrepareBatch=>{
                let review=self.batch_review();
                let Some(batch)=self.batch.as_mut()else{return false;};
                batch.rejected=review.is_none();batch.review=review;
            }
            EditBatch=>{
                let Some(batch)=self.batch.as_mut()else{return false;};
                batch.review=None;batch.rejected=false;
            }
            CancelBatch=>{
                let Some(batch)=self.batch.take()else{return false;};self.start=batch.return_start;
            }
            ConfirmBatch=>{
                if let Some(applied)=self.commit_batch(){
                    self.clear();self.batch_applied=Some(applied);self.back_results=None;
                    self.draft_list=true;self.browse_location=self.location.clone();self.start=0;
                }else if let Some(batch)=self.batch.as_mut(){
                    batch.review=None;batch.rejected=true;
                }
            }
            BeginGlobalSearch=>{
                self.global_input=Some(if self.draft.is_some(){
                    let selection=if self.draft_token().is_some(){self.draft.as_ref().and_then(Draft::selected_text)}else{None};
                    QueryInput::from_editor_selection(selection.as_deref())
                }else{match &self.payload{
                    Some(Payload::GlobalSearch(results))=>QueryInput::from_query(&results.query),
                    _=>QueryInput::default(),
                }});
            }
            ToggleGlobalAsciiCase=>{
                let Some(input)=self.global_input.as_mut()else{return false;};input.toggle_ascii_case();
            }
            ToggleGlobalWholeWord=>{
                let Some(input)=self.global_input.as_mut()else{return false;};input.toggle_whole_word();
            }
            ToggleGlobalDrafts=>{
                let Some(input)=self.global_input.as_mut()else{return false;};input.toggle_drafts();
            }
            CancelGlobalSearch=>self.global_input=None,
            SubmitGlobalSearch=>{
                let Some(input)=self.global_input.take()else{return false;};
                let query=input.request();
                let Some((root,control))=self.config.clone()else{return false;};
                let scope=self.search_scope();
                // Only confirmation parks the active draft. Its current buffer
                // is included in the capture if the visible overlay option is on.
                if !self.park(){return false;}
                let drafts=if query.include_drafts{self.capture_search_drafts()}else{Vec::new()};
                self.clear();self.failure=None;self.back_results=None;
                self.location=scope.clone();self.browse_location=scope.clone();
                self.pending=Some(WorkspaceRequest{#[cfg(all(target_os="linux",feature="offline-db"))] scope:None,revision:self.revision,root,control,location:scope,
                    cancel:Arc::new(AtomicBool::new(false)),mutation:None,scan:Some(ScanRequest{query,drafts})});
            }
            OpenSearchHit(index)=>{
                let Some(Payload::GlobalSearch(results))=&self.payload else{return false;};
                let Some(hit)=results.hits.get(index)else{return false;};
                let landing=Landing{hit:hit.clone(),query:results.query.clone()};
                let scope=self.location.clone();let start=self.start;
                let draft_index=if landing.hit.origin==Origin::Draft{
                    let Some(i)=self.parked_index(&landing.hit.path)else{return false;};
                    let Some(d)=self.parked.get(i)else{return false;};
                    if !landing.hit.matches(&d.draft.preview.file,&landing.query){return false;}
                    Some(i)
                }else{None};
                let Some(Payload::GlobalSearch(results))=self.payload.take()else{return false;};
                if let Some(i)=draft_index{
                    if !self.activate_parked(i){return false;}
                    // Display the captured buffer, not its baseline or recovery copy.
                    self.extra=None;
                    let Some(draft)=self.draft.as_mut()else{return false;};
                    draft.show_original=false;
                    let _=draft.focus_search_range(landing.hit.offset,landing.query.bytes());
                    self.reveal_caret();
                }else{
                    if !self.enqueue(Location::File(landing.hit.path.clone())){return false;}
                    self.pending_hit=Some(landing);
                }
                self.back_results=Some((scope,results,start));
            }
            BackToSearch=>{
                if !self.park(){return false;}
                let Some((scope,results,start))=self.back_results.take()else{return false;};
                self.clear();self.failure=None;self.location=scope.clone();self.browse_location=scope;
                self.draft_list=false;self.start=start;self.payload=Some(Payload::GlobalSearch(results));
            }
            OpenDrafts=>{
                if !self.park(){return false;}
                self.back_results=None;self.draft_list=true;self.clear();self.failure=None;self.location=Location::Root;
            }
            ActivateDraft(index)=>{
                // Appending the active document preserves the target's index.
                if !self.park()||!self.activate_parked(index){return false;}
            }
            PinDraft(index)=>{
                let Some(d)=self.parked.get(index)else{return false;};
                self.pinned=Some(PinnedDraft{path:d.path.clone(),start:0});
            }
            PinPrevious|PinNext=>{
                let Some(pin)=self.pinned.as_mut()else{return false;};
                pin.start=if command==PinPrevious{pin.start.saturating_sub(PAGE)}else{pin.start.saturating_add(PAGE)};
            }
            UnpinDraft=>self.pinned=None,
            FindDraft|GotoDraft|ReplaceDraft=>{
                let Some(draft)=self.draft.as_mut()else{return false;};
                if !draft.open_input(match command{FindDraft=>InputMode::Find,GotoDraft=>InputMode::Line,_=>InputMode::Replace}){return false;}
            }
            SubmitInput|CancelInput|SearchNext|SearchPrevious|ClearSearch|ReplaceOne|ReplaceAll=>{
                let Some(draft)=self.draft.as_mut()else{return false;};
                match command{
                    SubmitInput=>{if !draft.submit_input(){return false;}}
                    CancelInput=>draft.cancel_input(),
                    SearchNext|SearchPrevious=>{if !draft.search_step(command==SearchNext){return false;}}
                    ClearSearch=>draft.clear_search(),
                    ReplaceOne|ReplaceAll=>{if !draft.apply_replace(command==ReplaceAll){return false;}}
                    _=>return false,
                }
                if !draft.input_active(){self.reveal_caret();}
            }
            FocusSpan(index)=>{
                let code=self.code_draft().is_some();
                let Some(draft)=self.draft.as_mut()else{return false;};
                if code{
                    if !draft.focus_code_line(index){return false;}
                }else{
                    let Some(span)=draft.preview.spans.get(index)else{return false;};
                    if !draft.focus_at(span.start){return false;}
                }
                self.reveal_caret();
            }
            ToggleCodeView=>{
                let Some(language)=self.code_language()else{return false;};
                let Some(draft)=self.draft.as_mut()else{return false;};
                if !draft.toggle_code(language){return false;}self.reveal_caret();
            }
            ToggleCodeFold(line)=>{
                let Some(draft)=self.draft.as_mut()else{return false;};
                if !draft.toggle_fold(line){return false;}
            }
            SetCodeFolds(collapse)=>{
                let Some(draft)=self.draft.as_mut()else{return false;};
                if !draft.set_folds(collapse){return false;}
                // Collapsing all can hide the browsed page even when the
                // caret is protected elsewhere. Land at the caret's page.
                self.reveal_caret();
            }
            BrowseFiles=>{
                let Some(location)=destination else{return false;};
                if !self.park()||!self.enqueue(location){return false;}
            }
            Load|Parent|Root|Entry(_)=>{
                let Some(location)=destination else{return false;};
                if !self.enqueue(location){return false;}
            }
            Previous=>{let Some(page)=self.adjacent_page(false)else{return false;};self.start=page;}
            Next=>{let Some(page)=self.adjacent_page(true)else{return false;};self.start=page;}
            First=>self.start=0,
            Last=>self.start=self.last(),
            BeginDraft=>{
                let Some(Payload::File(original))=&self.payload else{return false;};
                let Some(mut draft)=Draft::new(original) else{return false;};
                if let Some(HitStatus::Verified{offset,..})=self.hit_status.take(){let _=draft.focus_at(offset);}
                self.hit_status=None;self.draft=Some(draft);self.reveal_caret();
            }
            ShowOriginal|ShowDraft=>{
                let Some(draft)=self.draft.as_mut()else{return false;};
                draft.show_original=command==ShowOriginal;self.extra=None;self.start=0;
            }
            UndoDraft|RedoDraft=>{
                let Some(draft)=self.draft.as_mut()else{return false;};
                if !draft.history(command==UndoDraft){return false;}
                self.start=0;
            }
            Recheck=>{
                self.clear_observation();
                let Some((root,control))=self.config.clone()else{return false;};
                let Some(draft)=self.draft.as_mut()else{return false;};
                draft.external=External::Unknown;self.failure=None;
                self.pending=Some(WorkspaceRequest{#[cfg(all(target_os="linux",feature="offline-db"))] scope:None,revision:self.revision,root,control,location:self.location.clone(),cancel:Arc::new(AtomicBool::new(false)),mutation:None,scan:None});
            }
            ReviewDiscard|CancelDiscard=>{
                let Some(draft)=self.draft.as_mut()else{return false;};
                draft.discard_review=command==ReviewDiscard;
            }
            ConfirmDiscard=>{
                let must_reload=!matches!(self.write_status,Status::Idle|Status::Verified(_))
                    ||self.draft.as_ref().is_some_and(|d|matches!(d.external,External::Changed(_)|External::Unavailable));
                self.draft=None;self.start=0;self.failure=None;self.receipt=None;self.write_status=Status::Idle;
                self.clear_observation();self.recovery=None;self.extra=None;
                // Only a rejected or uncertain mutation invalidates the captured baseline.
                if must_reload{self.payload=None;}
            }
            ShowObserved|ShowRecovery|ShowProposed=>{
                self.extra=Some(match command{ShowObserved=>Extra::Observed,ShowRecovery=>Extra::Recovery,_=>Extra::Proposed});self.start=0;
            }
            ReviewConflict(choice)=>{self.resolution=self.proposed(Choice::External(choice));self.extra=Some(Extra::Proposed);self.start=0;}
            ReviewRecovery=>{self.resolution=self.proposed(Choice::Restore);self.extra=Some(Extra::Proposed);self.start=0;}
            CancelResolution=>self.close_resolution(),
            ConfirmResolution=>{if !self.accept_resolution(){return false;}}
            ReviewForgetRecovery=>{self.forget_recovery=true;self.extra=Some(Extra::Recovery);self.start=0;}
            CancelForgetRecovery=>{self.forget_recovery=false;self.extra=None;self.start=0;}
            ConfirmForgetRecovery=>{self.forget_recovery=false;self.recovery=None;self.extra=None;self.start=0;}
            ReviewSave=>self.write_review=self.save_plan(),
            ReviewRollback=>self.write_review=self.rollback_plan(),
            CancelWrite=>self.write_review=None,
            ConfirmWrite=>{
                let Some(plan)=self.write_review.take()else{return false;};
                let Some((root,control))=self.config.clone()else{return false;};
                self.failure=None;self.write_status=Status::Idle;
                self.pending=Some(WorkspaceRequest{#[cfg(all(target_os="linux",feature="offline-db"))] scope:None,revision:self.revision,root,control,location:self.location.clone(),
                    cancel:Arc::new(AtomicBool::new(false)),mutation:Some(plan),scan:None});
            }
        }
        self.rebuild(locale);true
    }
    pub(crate) fn ready(&self)->bool{self.pending.is_some()&&self.running.is_none()}
    pub(crate) fn take(&mut self)->Option<WorkspaceRequest>{
        if !self.ready(){return None;}
        let request=self.pending.take()?;
        self.write_running=request.mutation.is_some();self.search_running=request.scan.is_some();
        self.running=Some((request.revision,Arc::clone(&request.cancel)));Some(request)
    }
    pub(crate) fn complete(&mut self,result:WorkspaceCompletion,locale:Locale)->bool{
        let Some((revision,flag))=&self.running else{return false;};
        if *revision!=result.revision{return false;}
        let cancelled=flag.load(Ordering::Acquire)||!self.active;
        self.running=None;self.failure=None;self.search_running=false;
        if self.write_running{
            self.write_running=false;
            let outcome=if self.location!=result.location {Outcome::Uncertain{checkpoint:None}}
                else{match result.result{Ok(Payload::Mutation(outcome))=>outcome,_=>Outcome::Uncertain{checkpoint:None}}};
            match outcome{
                Outcome::Verified{receipt,preview}=>{
                    if let Some(draft)=Draft::new(&preview){
                        self.payload=Some(Payload::File(preview));self.draft=Some(draft);self.start=0;
                        self.clear_observation();self.extra=None;
                        self.receipt=Some(receipt.clone());self.write_status=Status::Verified(receipt);
                    }else{
                        self.receipt=None;self.write_status=Status::Uncertain(Some(receipt.checkpoint));
                    }
                }
                Outcome::Rejected(reason)=>{
                    if reason==Rejection::Conflict{self.clear_observation();if let Some(draft)=self.draft.as_mut(){draft.external=External::Unavailable;}}
                    self.write_status=Status::Rejected(reason);
                }
                Outcome::Uncertain{checkpoint}=>{
                    self.receipt=None;self.write_status=Status::Uncertain(checkpoint);self.clear_observation();
                    if let Some(draft)=self.draft.as_mut(){draft.external=External::Unknown;}
                }
            }
            let _=self.advance();self.rebuild(locale);return true;
        }
        if self.draft.is_some(){
            self.clear_observation();
            let Some(draft)=self.draft.as_mut()else{return false;};
            draft.external=if cancelled{External::Unknown}
                else if self.location!=result.location{External::Unavailable}
                else{match result.result{
                    Ok(Payload::File(observed))=>if observed.file.sha256==draft.baseline_hash {External::Matches} else {
                        let hash=observed.file.sha256.clone();
                        if Draft::eligible(&observed)&&ai_workspace::digest(observed.file.text.as_bytes())==hash{self.observed=Some(observed);}
                        External::Changed(hash)
                    },
                    _=>External::Unavailable,
                }};
            let _=self.advance();self.rebuild(locale);return true;
        }
        let landing=self.pending_hit.take();
        self.clear();
        if cancelled{
            if self.active{self.failure=Some(Failure::Cancelled);}
        }else if self.location!=result.location{
            self.failure=Some(Failure::Invalid);
        }else{
            match result.result{
                Ok(payload)=>{
                    if let (Some(landing),Payload::File(preview))=(landing,&payload){
                        let path_matches=matches!(&self.location,Location::File(path) if path==&landing.hit.path);
                        if path_matches&&landing.hit.matches(&preview.file,&landing.query){
                            let row=preview.spans.iter().position(|span|span.start<=landing.hit.offset&&landing.hit.offset<span.end);
                            if let Some(row)=row{self.start=row/PAGE*PAGE;}
                            self.hit_status=Some(HitStatus::Verified{line:landing.hit.line,offset:landing.hit.offset,row});
                        }else{self.hit_status=Some(HitStatus::Changed);}
                    }
                    self.payload=Some(payload);
                }
                Err(error)=>self.failure=Some(error),
            }
        }
        let _=self.advance();self.rebuild(locale);true
    }
    pub(crate) fn completion_notice(&self,was_write:bool)->Option<crate::notifications::Kind>{
        use crate::notifications::Kind;
        if was_write{
            return match &self.write_status{
                Status::Verified(_)=>Some(Kind::WorkspaceWriteVerified),
                Status::Rejected(_)=>Some(Kind::WorkspaceWriteRejected),
                Status::Uncertain(_)=>Some(Kind::WorkspaceWriteUncertain),Status::Idle=>None,
            };
        }
        if !self.active{return None;}
        if self.failure.is_some_and(|f|f!=Failure::Cancelled){return Some(Kind::WorkspaceReadFailed);}
        if self.draft.as_ref().is_some_and(|d|matches!(d.external,External::Changed(_)|External::Unavailable)){
            return Some(Kind::WorkspaceExternalChanged);
        }
        if matches!(&self.hit_status,Some(HitStatus::Changed)){return Some(Kind::WorkspaceExternalChanged);}
        None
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
            let rows=if let (Some(batch),Some(results))=(&self.batch,self.search_results()){
                results.captures.iter().enumerate().map(|(i,c)|{
                    let selected=batch.selected.contains(&i);
                    let origin=match c.origin{Origin::Disk=>tr(locale,"disk capture","captura de disco"),Origin::Draft=>tr(locale,"retained draft","borrador retenido")};
                    let state=if self.batch_available(c){""}else{tr(locale," · unavailable"," · no disponible")};
                    let mut text=format!("{} {} · {origin}{state}",if selected{"[x]"}else{"[ ]"},escaped(c.path.as_bytes(),256));
                    if let Some(plan)=batch.review.as_ref().and_then(|plans|plans.iter().find(|p|p.slot==i)){
                        text.push_str(&format!(" · {} {} / {} · {} → {} bytes · SHA-256 {} → {}",
                            tr(locale,"changed","cambiadas"),plan.changed,plan.matches,c.file.total_bytes,plan.text.len(),plan.before,plan.after));
                        let at=c.file.text.bytes().zip(plan.text.bytes()).take_while(|(a,b)|a==b).count();
                        let lo=at.saturating_sub(40);
                        let old_end=at.saturating_add(100).min(c.file.text.len());
                        let new_end=at.saturating_add(100).min(plan.text.len());
                        text.push_str(&format!(" · - {} · + {}",escaped(&c.file.text.as_bytes()[lo..old_end],140),
                            escaped(&plan.text.as_bytes()[lo..new_end],140)));
                    }
                    row(i,text,self.action(WorkspaceCommand::ToggleBatchFile(i)))
                }).collect()
            }else if self.draft_list{
                self.parked.iter().enumerate().map(|(i,d)|{
                    let state=if d.status.uncertain(){tr(locale,"Uncertain write","Escritura incierta")}
                        else if matches!(d.draft.external,External::Changed(_)|External::Unavailable){tr(locale,"External change / unavailable","Cambio externo / no disponible")}
                        else if d.draft.dirty(){tr(locale,"Modified","Modificado")}
                        else{tr(locale,"Unmodified","Sin cambios")};
                    let recovery=if d.recovery.is_some(){tr(locale," · recovery copy"," · copia de recuperación")}else{""};
                    row(i,format!("{} · {state}{recovery}",escaped(d.path.as_bytes(),256)),self.action(WorkspaceCommand::ActivateDraft(i)))
                }).collect()
            }else if let Some(draft)=self.code_draft(){
                let editing=self.global_input.is_none()&&self.draft_token().is_some()&&!draft.input_active();
                (self.start..end).filter_map(|i|{
                    let code=draft.code_line(i,editing)?;
                    let mut out=row(i,code.spans.iter().filter(|s|!s.caret).map(|s|s.text.as_str()).collect::<String>(),
                        self.action(WorkspaceCommand::FocusSpan(i)));
                    out.fold_action=self.action(WorkspaceCommand::ToggleCodeFold(i+1));
                    out.code=Some(code);Some(out)
                }).collect()
            }else if let Some(p)=self.current_preview(){
                (self.start..end).filter_map(|i|{
                    let span=p.spans.get(i)?;
                    let bytes=p.file.text.as_bytes().get(span.start..span.end)?;
                    let editing=self.global_input.is_none()&&self.draft_token().is_some()&&self.draft.as_ref().is_some_and(|d|!d.input_active());
                    let landed=self.draft.is_none()&&matches!(self.hit_status.as_ref(),Some(HitStatus::Verified{row:Some(row),..}) if *row==i);
                    let mark=if landed||editing&&self.caret_span()==Some(i){">"}else if editing&&self.draft.as_ref().is_some_and(|d|d.matching_line(span.line)){"*"}else{" "};
                    Some(row(i,format!("{mark} {:06}{} · {}",span.line,if span.continuation{"+"}else{" "},escaped(bytes,CHUNK)),self.action(WorkspaceCommand::FocusSpan(i))))
                }).collect()
            }else{match &self.payload{
                Some(Payload::GlobalSearch(results))=>(self.start..end).filter_map(|i|{
                    let hit=results.hits.get(i)?;
                    let source=match hit.origin{
                        Origin::Draft if self.search_hit_available(hit)=>tr(locale," · retained draft"," · borrador retenido"),
                        Origin::Draft=>tr(locale," · stale draft (repeat search)"," · borrador obsoleto (repite búsqueda)"),
                        Origin::Disk if self.parked_index(&hit.path).is_some()=>tr(locale," · draft open (use tab)"," · borrador abierto (usa pestaña)"),
                        Origin::Disk=>tr(locale," · disk"," · disco"),
                    };
                    Some(row(i,format!("{}:{} · byte {} · {}{source}",escaped(hit.path.as_bytes(),256),hit.line,hit.offset,hit.excerpt),
                        self.action(WorkspaceCommand::OpenSearchHit(i))))
                }).collect(),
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
        self.rebuild_pin();
    }
    pub(crate) fn summary(&self,locale:Locale)->Vec<String>{
        if !self.active{return Vec::new();}
        let mut lines=vec![if self.write_enabled{tr(locale,"Trusted F04 write laboratory · explicit confirmation only","Laboratorio F04 de escritura · solo con confirmación explícita")}
            else{tr(locale,"Trusted workspace · no source writes","Workspace de confianza · sin escritura de código")}.into(),
            format!("{}: {}",tr(locale,"Location","Ubicación"),self.location.logical().map_or_else(||"/".into(),|p|escaped(p.as_bytes(),256)))];
        if let Some(scope)=&self.mapped_scope{
            lines.insert(1,format!("{}: {scope}",tr(locale,"Explicitly opened catalog mapping","Asociación de catálogo abierta explícitamente")));
        }
        if self.mutation_in_flight(){
            lines.push(tr(locale,"Confirmed mutation in progress; wait for its outcome. Do not terminate the process.","Mutación confirmada en curso; espera el resultado. No termines el proceso.").into());return lines;
        }
        if self.busy(){
            lines.push(if self.cancelling(){tr(locale,"Cancelling; waiting for current I/O","Cancelando; esperando a la E/S actual")}
                else if self.search_running||self.pending.as_ref().is_some_and(|r|r.scan.is_some()){
                    tr(locale,"Searching selected directory…","Buscando en el directorio seleccionado…")
                }else{tr(locale,"Reading location…","Leyendo ubicación…")}.into());
            return lines;
        }
        lines.push(format!("{}: {}/{} · {}: {}",tr(locale,"Open drafts","Borradores abiertos"),self.open_count(),MAX_OPEN_DRAFTS,
            tr(locale,"Need preservation","Requieren conservación"),self.attention_count()));
        if let Some(batch)=&self.batch{
            lines.push(tr(locale,"Select captured files explicitly. Replace all matches in selected captures only; not all workspace files. Empty replacement deletes matching text.",
                "Selecciona archivos capturados explícitamente. Reemplaza todas las coincidencias solo en las capturas elegidas, no en todo el workspace. El reemplazo vacío elimina el texto.").into());
            lines.push(format!("{}: {} · {}: {}",tr(locale,"Selected files","Archivos seleccionados"),batch.selected.len(),
                tr(locale,"Replacement","Reemplazo"),escaped(batch.input.query().as_bytes(),256)));
            if batch.review.is_some(){
                lines.push(tr(locale,"Review counts, hashes and first changed excerpts. Confirmation creates/edits memory drafts only; undo individually in each tab. Disk captures are earlier observations, not live files.",
                    "Revisa recuentos, hashes y primeros extractos cambiados. Confirmar solo crea/edita borradores en memoria; deshaz individualmente en cada pestaña. Las capturas de disco son observaciones previas, no archivos en vivo.").into());
            }
            if !batch.selected.is_empty()&&!self.batch_capacity(&batch.selected){
                lines.push(tr(locale,"Selected files exceed remaining draft slots or are no longer available.",
                    "Los archivos seleccionados exceden las pestañas libres o ya no están disponibles.").into());
            }
            if batch.rejected||batch.input.rejected(){
                lines.push(tr(locale,"Review rejected: stale capture, unchanged text, invalid input or editor limit. No drafts changed.",
                    "Revisión rechazada: captura obsoleta, texto sin cambios, entrada inválida o límite del editor. No se modificaron borradores.").into());
            }
            return lines;
        }
        if let Some(input)=&self.global_input{
            let scope=self.search_scope();
            lines.push(format!("{}: {} · {}",tr(locale,"Search scope","Ámbito de búsqueda"),
                scope.logical().map_or_else(||"/".into(),|p|escaped(p.as_bytes(),256)),
                tr(locale,"including descendants","incluidos descendientes")));
            if self.draft.is_some(){
                lines.push(tr(locale,"The editor stays unchanged until submission. Confirming parks its draft; Escape returns to the editor.",
                    "El editor no cambia hasta confirmar. Confirmar conserva su borrador en pestañas; Esc vuelve al editor.").into());
            }
            lines.push(if input.include_drafts(){
                tr(locale,"Use retained draft text instead of disk for matching listed paths; unlisted drafts are not scanned.",
                    "Usa el texto del borrador retenido en vez del disco para rutas listadas; los borradores no listados no se buscan.")
            }else{tr(locale,"Disk only; no draft contents are scanned.","Solo disco; no se busca contenido de borradores.")}.into());
            lines.push(input.request().mode_label(locale));
            lines.push(tr(locale,"Case folding affects ASCII A–Z only; word boundaries follow Unicode segmentation.",
                "La equivalencia de mayúsculas solo afecta ASCII A–Z; los límites de palabra siguen la segmentación Unicode.").into());
            if input.rejected(){lines.push(tr(locale,"Invalid or oversized query","Consulta inválida o demasiado larga").into());}
            return lines;
        }
        if self.draft_list{
            if let Some((files,changes))=self.batch_applied{
                lines.push(format!("{}: {files} · {}: {changes} · {}",tr(locale,"Drafts changed","Borradores modificados"),
                    tr(locale,"Replacements","Reemplazos"),tr(locale,"No disk writes","Sin escrituras en disco")));
            }
            lines.push(tr(locale,"Select an open file to resume its retained draft. No disk read or write is performed.","Selecciona un archivo abierto para continuar su borrador conservado. No se lee ni escribe en disco.").into());return lines;
        }
        if let Some(draft)=&self.draft{
            lines.extend(draft.summary(locale));
            if self.back_results.is_some(){lines.push(tr(locale,"Back to search preserves this draft; results remain earlier disk or buffer observations.","Volver a resultados conserva este borrador; los resultados siguen siendo observaciones anteriores de disco o buffer.").into());}
            if let Some(language)=self.code_draft().and_then(Draft::code_language){
                lines.push(format!("{} · {}",language.name(),tr(locale,
                    "Lexical code view · physical lines · selection and search highlights",
                    "Vista léxica · líneas físicas · selección y búsqueda resaltadas")));
                lines.push(if language.supports_folds(){
                    tr(locale,"Fold body only; edits reset fold ranges.","Solo pliega el cuerpo; editar reinicia los pliegues.")
                }else{tr(locale,"No structural folding for this language.","Sin plegado estructural para este lenguaje.")}.into());
                if self.code_draft().is_some_and(Draft::code_limited){
                    lines.push(tr(locale,"Lexical projection limited: plain physical rows; no structural folds.",
                        "Proyección léxica limitada: líneas físicas sin color ni pliegues estructurales.").into());
                }
                lines.push(tr(locale,"Gutter selects line start; no pixel-precise caret or language server. Escaped preview remains available.",
                    "El margen selecciona el inicio de línea; sin cursor por píxel ni servidor de lenguaje. La vista escapada sigue disponible.").into());
            }else if self.draft_token().is_some(){
                lines.push(tr(locale,"Select a visible row to move the caret to its grapheme-safe start; > caret, * matching line.","Selecciona una fila visible para mover el cursor a su inicio seguro Unicode; > cursor, * línea coincidente.").into());
            }
            if draft.preview.limited{lines.push(tr(locale,"Draft preview row limit reached; search and line input still address the whole bounded buffer.","Límite de filas de vista previa alcanzado; búsqueda e ir a línea siguen abarcando todo el buffer acotado.").into());}
            if let Some(extra)=self.extra{lines.push(format!("{}: {}",tr(locale,"Displayed version","Versión mostrada"),locale.text(match extra{
                Extra::Observed=>Text::ConflictObserved,Extra::Recovery=>Text::WorkspaceRecoveryView,Extra::Proposed=>Text::WorkspaceProposed})));}
            if let (Some(base),Some(observed))=(self.base_preview(),self.observed.as_ref()){
                lines.extend(workspace_conflict::comparison(locale,base,observed));
                if crate::editor::merge_disjoint(&base.file.text,&draft.preview.file.text,&observed.file.text).is_none(){
                    lines.push(tr(locale,"Automatic conservative merge unavailable; choose local or observed explicitly.","Combinación conservadora automática no disponible; elige local u observado explícitamente.").into());
                }
            }else if matches!(draft.external,External::Changed(_)){
                lines.push(tr(locale,"Observed text is outside editable limits; no resolution from this capture.","El texto observado excede los límites de edición; no se puede resolver desde esta captura.").into());
            }
            if self.recovery.is_some(){lines.push(tr(locale,"One previous local copy retained in memory; discarding the draft or closing the window loses it.","Una copia local anterior conservada en memoria; descartar el borrador o cerrar la ventana la elimina.").into());
                if draft.discard_review{lines.push(tr(locale,"Discarding also removes the previous local copy.","Descartar también elimina la copia local anterior.").into());}}
            if self.forget_recovery{lines.push(tr(locale,"Confirm removing only the previous volatile local copy. Current draft and disk are unchanged.","Confirma eliminar solo la copia local volátil anterior. El borrador actual y el disco no cambian.").into());}
            if let Some(review)=&self.resolution{lines.extend(review.lines(locale,self.recovery.is_some()));}
            lines.extend(self.write_status.lines(locale));
            if let Some(plan)=&self.write_review{lines.extend(plan.lines(locale));}
            return lines;
        }
        if let Some(error)=self.failure{lines.push(failure(locale,error).into());return lines;}
        match &self.payload{
            None=>lines.push(tr(locale,"Read the location explicitly; the control directory may contain a cooperative lock.",
                "Lee la ubicación explícitamente; el directorio de control puede contener un bloqueo cooperativo.").into()),
            Some(Payload::GlobalSearch(results))=>lines.extend(results.summary(locale)),
            Some(Payload::Directory(d))=>lines.push(format!("{}: {} · {}: {}",
                tr(locale,"Visible entries","Entradas visibles"),d.entries.len(),tr(locale,"Skipped by F04","Omitidas por F04"),d.skipped)),
            Some(Payload::File(p))=>{
                lines.push(format!("UTF-8 · {} bytes · SHA-256 {}",p.file.total_bytes,p.file.sha256));
                match self.hit_status.as_ref(){
                    Some(HitStatus::Verified{line,offset,row})=>{
                        lines.push(format!("{} · {} {line} · byte {offset}",tr(locale,"Search hit verified by reread","Coincidencia verificada al releer"),locale.text(Text::Line)));
                        if row.is_none(){lines.push(tr(locale,"Verified match outside preview row limit","Coincidencia verificada fuera del límite de filas").into());}
                    }
                    Some(HitStatus::Changed)=>lines.push(tr(locale,"Search hit stale: hash or offset changed. Showing fresh capture without match positioning.",
                        "Coincidencia obsoleta: cambió el hash o la posición. Se muestra la nueva captura sin posicionar la coincidencia.").into()),
                    None=>{},
                }
                lines.push(tr(locale,"Escaped bytes, numbered lines; + marks continuation. No live freshness.",
                    "Bytes escapados, líneas numeradas; + indica continuación. Sin actualización en vivo.").into());
                if !Draft::eligible(p){lines.push(tr(locale,"Not eligible for the bounded editor buffer.","No apto para el buffer de edición acotado.").into());}
                if self.open_count()>=MAX_OPEN_DRAFTS{lines.push(tr(locale,"Open draft limit reached; resume and explicitly discard one before opening another.","Límite de borradores abiertos alcanzado; recupera y descarta uno explícitamente antes de abrir otro.").into());}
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
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]
    fn mapped_root_switch_isolates_write_mode_and_invalidates_old_controls()->io::Result<()>{
        use ai_domain::WorkspaceId;
        let dir=tempfile::tempdir()?;
        let binding=|id:&str|->io::Result<crate::db_review::FileBinding>{
            Ok(crate::db_review::FileBinding{workspace:WorkspaceId::parse(id).map_err(|_|io::Error::new(io::ErrorKind::InvalidData,"test id"))?,project:None,root:dir.path().join(id),control:dir.path().join(format!("{id}-control")),write_lab:false})
        };
        let mut first=binding("one")?;first.write_lab=true;let second=binding("two")?;
        let mut v=WorkspaceView::default();
        let rev=v.revision;
        assert!(v.activate_files(first.clone(),Locale::En));
        assert!(v.ready());assert!(v.write_enabled);assert_eq!(v.mapped_scope.as_deref(),Some("one"));
        assert!(!v.can_switch_files(&second));
        assert!(!v.apply(rev,WorkspaceCommand::Close,Locale::En));
        v.leave();assert!(v.can_switch_files(&second));
        assert!(v.activate_files(second,Locale::En));
        assert!(v.ready());assert_eq!(v.mapped_scope.as_deref(),Some("two"));assert!(!v.write_enabled);
        Ok(())
    }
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
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]
    fn catalog_mapped_write_requires_opt_in_and_confirmed_receipt()->io::Result<()>{
        use ai_domain::WorkspaceId;
        let t=tempfile::tempdir()?;
        for enabled in [false,true]{
            let tag=if enabled{"write"}else{"read"};
            let root=t.path().join(tag);let control=t.path().join(format!("{tag}-ctl"));
            std::fs::create_dir(&root)?;std::fs::create_dir(&control)?;
            let path=root.join("a");std::fs::write(&path,"before")?;
            let binding=crate::db_review::FileBinding{
                workspace:WorkspaceId::parse(tag).map_err(|_|io::Error::other("test id"))?,
                project:None,root,control,write_lab:enabled,
            };
            let mut v=WorkspaceView::default();assert!(v.activate_files(binding,Locale::En));finish(&mut v)?;
            assert!(apply(&mut v,WorkspaceCommand::Entry(0)));finish(&mut v)?;
            assert!(apply(&mut v,WorkspaceCommand::BeginDraft));
            let token=v.draft_token().ok_or_else(||io::Error::other("draft"))?;
            assert!(v.draft_key(token,Key::SelectAll,Locale::En));
            let token=v.draft_token().ok_or_else(||io::Error::other("draft"))?;
            assert!(v.draft_key(token,Key::Insert("after"),Locale::En));
            assert!(!apply(&mut v,WorkspaceCommand::ConfirmWrite));
            assert_eq!(apply(&mut v,WorkspaceCommand::ReviewSave),enabled);
            assert_eq!(std::fs::read_to_string(&path)?,"before");
            if enabled{
                assert!(apply(&mut v,WorkspaceCommand::ConfirmWrite));finish(&mut v)?;
                assert_eq!(std::fs::read_to_string(&path)?,"after");assert!(v.receipt.is_some());
                assert!(apply(&mut v,WorkspaceCommand::ReviewRollback));
                assert!(apply(&mut v,WorkspaceCommand::ConfirmWrite));finish(&mut v)?;
            }else{
                assert!(!apply(&mut v,WorkspaceCommand::ConfirmWrite));assert!(v.dirty_state().1);
            }
            assert_eq!(std::fs::read_to_string(&path)?,"before");
        }
        Ok(())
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


#[cfg(test)]
mod resolution_tests{
    use super::*;
    fn apply(v:&mut WorkspaceView,c:WorkspaceCommand)->bool{v.apply(v.revision,c,Locale::En)}
    fn finish(v:&mut WorkspaceView)->io::Result<()>{
        let r=v.take().ok_or_else(||io::Error::other("missing request"))?;assert!(v.complete(r.run(),Locale::En));Ok(())
    }
    fn setup(t:&tempfile::TempDir)->io::Result<(WorkspaceView,PathBuf)>{
        let root=t.path().join("source");let control=t.path().join("control");
        std::fs::create_dir(&root)?;std::fs::create_dir(&control)?;
        let path=root.join("a");std::fs::write(&path,"one\nmiddle\nlast\n")?;
        let mut v=WorkspaceView::default();v.configure(root,control);v.enable_write_lab();
        assert!(apply(&mut v,WorkspaceCommand::Open));assert!(apply(&mut v,WorkspaceCommand::Load));finish(&mut v)?;
        assert!(apply(&mut v,WorkspaceCommand::Entry(0)));finish(&mut v)?;
        assert!(apply(&mut v,WorkspaceCommand::BeginDraft));
        let token=v.draft_token().ok_or_else(||io::Error::other("draft"))?;
        assert!(v.draft_key(token,Key::SelectAll,Locale::En));
        let token=v.draft_token().ok_or_else(||io::Error::other("draft"))?;
        assert!(v.draft_key(token,Key::Insert("ONE\nmiddle\nlast\n"),Locale::En));
        std::fs::write(&path,"one\nmiddle\nLAST\n")?;
        assert!(apply(&mut v,WorkspaceCommand::Recheck));finish(&mut v)?;
        Ok((v,path))
    }
    #[test]
    fn reviewed_merge_rebases_and_requires_new_disk_review()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,path)=setup(&t)?;
        assert!(!apply(&mut v,WorkspaceCommand::ReviewSave));
        assert!(apply(&mut v,WorkspaceCommand::ShowObserved));assert!(v.draft_token().is_none());
        assert!(apply(&mut v,WorkspaceCommand::ReviewConflict(ConflictChoice::MergeDisjoint)));
        let old=v.revision;assert!(apply(&mut v,WorkspaceCommand::CancelResolution));
        assert!(!v.apply(old,WorkspaceCommand::ConfirmResolution,Locale::En));
        assert!(apply(&mut v,WorkspaceCommand::ReviewConflict(ConflictChoice::MergeDisjoint)));
        assert!(v.current_preview().is_some_and(|p|p.file.text=="ONE\nmiddle\nLAST\n"));
        assert!(apply(&mut v,WorkspaceCommand::ConfirmResolution));
        assert_eq!(std::fs::read_to_string(&path)?,"one\nmiddle\nLAST\n");
        assert!(v.draft.as_ref().is_some_and(|d|d.baseline_hash==ai_workspace::digest(b"one\nmiddle\nLAST\n")));
        assert!(v.recovery.is_some());assert!(v.dirty_state().1);
        assert!(apply(&mut v,WorkspaceCommand::ReviewSave));assert!(apply(&mut v,WorkspaceCommand::ConfirmWrite));finish(&mut v)?;
        assert_eq!(std::fs::read_to_string(path)?,"ONE\nmiddle\nLAST\n");Ok(())
    }
    #[test]
    fn use_observed_preserves_previous_draft_and_restore_is_memory_only()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,path)=setup(&t)?;
        assert!(apply(&mut v,WorkspaceCommand::ReviewConflict(ConflictChoice::UseObserved)));
        assert!(apply(&mut v,WorkspaceCommand::ConfirmResolution));
        assert!(v.draft.as_ref().is_some_and(|d|!d.dirty()));assert!(v.dirty_state().1);
        assert!(apply(&mut v,WorkspaceCommand::ShowRecovery));assert!(v.current_preview().is_some_and(|p|p.file.text=="ONE\nmiddle\nlast\n"));
        assert!(apply(&mut v,WorkspaceCommand::ReviewRecovery));assert!(apply(&mut v,WorkspaceCommand::ConfirmResolution));
        assert!(v.draft.as_ref().is_some_and(|d|d.dirty()));
        assert_eq!(std::fs::read_to_string(path)?,"one\nmiddle\nLAST\n");Ok(())
    }
    #[test]
    fn overlapping_and_oversized_external_changes_refuse_merge_or_resolution()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,path)=setup(&t)?;
        std::fs::write(&path,"other\nmiddle\nlast\n")?;
        assert!(apply(&mut v,WorkspaceCommand::Recheck));finish(&mut v)?;
        assert!(!apply(&mut v,WorkspaceCommand::ReviewConflict(ConflictChoice::MergeDisjoint)));
        assert!(v.can(WorkspaceCommand::ReviewConflict(ConflictChoice::KeepLocal)));
        std::fs::write(&path,"a\n".repeat(crate::MAX_BUFFER_BYTES))?;
        assert!(apply(&mut v,WorkspaceCommand::Recheck));finish(&mut v)?;
        assert!(v.observed.is_none());assert!(!v.can(WorkspaceCommand::ReviewConflict(ConflictChoice::KeepLocal)));
        assert!(!v.can(WorkspaceCommand::ReviewSave));assert!(v.dirty_state().1);Ok(())
    }
    #[test]
    fn forgetting_recovery_is_reviewed_and_leaves_current_draft_unchanged()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,path)=setup(&t)?;
        assert!(apply(&mut v,WorkspaceCommand::ReviewConflict(ConflictChoice::UseObserved)));
        assert!(apply(&mut v,WorkspaceCommand::ConfirmResolution));
        assert!(v.dirty_state().1);
        assert!(apply(&mut v,WorkspaceCommand::ReviewForgetRecovery));
        let old=v.revision;assert!(apply(&mut v,WorkspaceCommand::CancelForgetRecovery));
        assert!(!v.apply(old,WorkspaceCommand::ConfirmForgetRecovery,Locale::En));
        assert!(v.recovery.is_some());
        assert!(apply(&mut v,WorkspaceCommand::ReviewForgetRecovery));
        assert!(apply(&mut v,WorkspaceCommand::ConfirmForgetRecovery));
        assert!(v.recovery.is_none());assert!(!v.dirty_state().1);
        assert!(v.draft.as_ref().is_some_and(|d|d.preview.file.text=="one\nmiddle\nLAST\n"));
        assert_eq!(std::fs::read_to_string(path)?,"one\nmiddle\nLAST\n");Ok(())
    }
    #[test]
    fn leaving_cancels_pending_resolution_without_losing_draft()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,path)=setup(&t)?;
        assert!(apply(&mut v,WorkspaceCommand::ReviewConflict(ConflictChoice::KeepLocal)));
        let old=v.revision;v.leave();assert!(v.resolution.is_none());assert!(apply(&mut v,WorkspaceCommand::Open));
        assert!(!v.apply(old,WorkspaceCommand::ConfirmResolution,Locale::En));
        assert!(v.draft.as_ref().is_some_and(|d|d.preview.file.text=="ONE\nmiddle\nlast\n"));
        assert_eq!(std::fs::read_to_string(path)?,"one\nmiddle\nLAST\n");Ok(())
    }
}


#[cfg(test)]
mod multi_draft_tests{
    use super::*;
    fn apply(v:&mut WorkspaceView,c:WorkspaceCommand)->bool{v.apply(v.revision,c,Locale::En)}
    fn finish(v:&mut WorkspaceView)->io::Result<()>{
        let r=v.take().ok_or_else(||io::Error::other("missing request"))?;assert!(v.complete(r.run(),Locale::En));Ok(())
    }
    fn setup(t:&tempfile::TempDir,n:usize)->io::Result<(WorkspaceView,PathBuf)>{
        let root=t.path().join("source");let control=t.path().join("control");
        std::fs::create_dir(&root)?;std::fs::create_dir(&control)?;
        for i in 0..n{std::fs::write(root.join(format!("{i:02}.txt")),format!("original {i}"))?;}
        let mut v=WorkspaceView::default();v.configure(root.clone(),control);v.enable_write_lab();
        assert!(apply(&mut v,WorkspaceCommand::Open));assert!(apply(&mut v,WorkspaceCommand::Load));finish(&mut v)?;
        Ok((v,root))
    }
    fn begin(v:&mut WorkspaceView,index:usize,text:&str)->io::Result<()>{
        assert!(apply(v,WorkspaceCommand::Entry(index)));finish(v)?;
        assert!(apply(v,WorkspaceCommand::BeginDraft));
        let token=v.draft_token().ok_or_else(||io::Error::other("draft"))?;
        assert!(v.draft_key(token,Key::Insert(text),Locale::En));Ok(())
    }
    #[test]
    fn separate_drafts_and_history_resume_without_io()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,root)=setup(&t,2)?;
        begin(&mut v,0,"A ")?;
        let old=v.draft_token().ok_or_else(||io::Error::other("draft"))?;
        assert!(apply(&mut v,WorkspaceCommand::BrowseFiles));finish(&mut v)?;
        begin(&mut v,1,"B ")?;
        assert!(!v.draft_key(old,Key::Insert("stale"),Locale::En));
        assert_eq!(v.open_count(),2);assert_eq!(v.attention_count(),2);
        assert!(apply(&mut v,WorkspaceCommand::OpenDrafts));assert!(!v.ready());assert_eq!(v.display().rows.len(),2);
        let rev=v.revision;
        assert!(apply(&mut v,WorkspaceCommand::ActivateDraft(0)));assert!(!v.ready());
        assert!(!v.apply(rev,WorkspaceCommand::ActivateDraft(1),Locale::En));
        assert!(v.current_preview().is_some_and(|p|p.file.text=="A original 0"));
        assert!(apply(&mut v,WorkspaceCommand::UndoDraft));
        assert!(v.current_preview().is_some_and(|p|p.file.text=="original 0"));
        assert_eq!(v.attention_count(),1);assert!(v.dirty_state().1);
        assert!(apply(&mut v,WorkspaceCommand::OpenDrafts));assert!(apply(&mut v,WorkspaceCommand::ActivateDraft(0)));
        assert!(v.current_preview().is_some_and(|p|p.file.text=="B original 1"));
        assert_eq!(std::fs::read_to_string(root.join("01.txt"))?,"original 1");Ok(())
    }
    #[test]
    fn selecting_same_path_from_directory_resumes_exact_draft()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,root)=setup(&t,2)?;
        begin(&mut v,0,"local ")?;
        assert!(apply(&mut v,WorkspaceCommand::BrowseFiles));finish(&mut v)?;
        std::fs::write(root.join("00.txt"),"external")?;
        assert!(apply(&mut v,WorkspaceCommand::Entry(0)));assert!(!v.ready());
        assert_eq!(v.open_count(),1);assert!(v.current_preview().is_some_and(|p|p.file.text=="local original 0"));
        assert!(apply(&mut v,WorkspaceCommand::Recheck));finish(&mut v)?;
        assert!(v.observed.is_some());assert!(!v.can(WorkspaceCommand::ReviewSave));Ok(())
    }
    #[test]
    fn conflict_receipts_and_uncertain_writes_stay_with_own_file()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,root)=setup(&t,2)?;
        begin(&mut v,0,"A ")?;
        assert!(apply(&mut v,WorkspaceCommand::ReviewSave));assert!(apply(&mut v,WorkspaceCommand::ConfirmWrite));finish(&mut v)?;
        assert!(v.receipt.is_some());assert!(apply(&mut v,WorkspaceCommand::BrowseFiles));finish(&mut v)?;
        begin(&mut v,1,"B ")?;
        assert!(v.receipt.is_none());assert!(!v.can(WorkspaceCommand::ReviewRollback));
        assert!(apply(&mut v,WorkspaceCommand::ReviewSave));assert!(apply(&mut v,WorkspaceCommand::ConfirmWrite));
        let req=v.take().ok_or_else(||io::Error::other("request"))?;
        assert!(v.complete(WorkspaceCompletion{revision:req.revision,location:req.location,
            result:Ok(Payload::Mutation(Outcome::Uncertain{checkpoint:None}))},Locale::En));
        assert!(apply(&mut v,WorkspaceCommand::OpenDrafts));assert!(apply(&mut v,WorkspaceCommand::ActivateDraft(0)));
        assert!(v.can(WorkspaceCommand::ReviewRollback));assert!(v.dirty_state().1);
        assert!(apply(&mut v,WorkspaceCommand::OpenDrafts));assert!(apply(&mut v,WorkspaceCommand::ActivateDraft(0)));
        assert!(v.write_status.uncertain());assert!(!v.can(WorkspaceCommand::ReviewSave));assert!(v.receipt.is_none());
        assert_eq!(std::fs::read_to_string(root.join("00.txt"))?,"A original 0");Ok(())
    }
    #[test]
    fn limit_and_explicit_discard_free_one_slot()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,_)=setup(&t,MAX_OPEN_DRAFTS+1)?;
        for i in 0..MAX_OPEN_DRAFTS{
            begin(&mut v,i,"edit ")?;
            assert!(apply(&mut v,WorkspaceCommand::BrowseFiles));finish(&mut v)?;
        }
        assert!(apply(&mut v,WorkspaceCommand::Entry(MAX_OPEN_DRAFTS)));finish(&mut v)?;
        assert_eq!(v.open_count(),MAX_OPEN_DRAFTS);
        assert!(!apply(&mut v,WorkspaceCommand::BeginDraft));
        assert!(apply(&mut v,WorkspaceCommand::OpenDrafts));assert!(apply(&mut v,WorkspaceCommand::ActivateDraft(0)));
        assert!(apply(&mut v,WorkspaceCommand::ReviewDiscard));assert!(apply(&mut v,WorkspaceCommand::ConfirmDiscard));
        assert_eq!(v.open_count(),MAX_OPEN_DRAFTS-1);
        assert!(apply(&mut v,WorkspaceCommand::Parent));finish(&mut v)?;
        begin(&mut v,MAX_OPEN_DRAFTS,"new ")?;
        assert_eq!(v.open_count(),MAX_OPEN_DRAFTS);Ok(())
    }
    #[test]
    fn direct_tabs_switch_without_io_and_stale_controls_fail()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,_)=setup(&t,2)?;
        begin(&mut v,0,"A ")?;assert!(apply(&mut v,WorkspaceCommand::BrowseFiles));finish(&mut v)?;
        begin(&mut v,1,"B ")?;
        let tabs=v.tabs();assert_eq!(tabs.len(),2);assert!(tabs[0].select.is_some());assert!(tabs[1].active);
        let old=v.revision;assert!(apply(&mut v,WorkspaceCommand::ActivateDraft(0)));
        assert!(!v.ready());assert!(v.current_preview().is_some_and(|p|p.file.text=="A original 0"));
        assert!(!v.apply(old,WorkspaceCommand::ActivateDraft(0),Locale::En));
        assert!(v.tabs()[0].active);assert!(apply(&mut v,WorkspaceCommand::ActivateDraft(0)));
        assert!(v.current_preview().is_some_and(|p|p.file.text=="B original 1"));Ok(())
    }
    #[test]
    fn pinned_document_is_read_only_and_paging_is_independent()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,root)=setup(&t,2)?;
        std::fs::write(root.join("00.txt"),"line\n".repeat(120))?;
        begin(&mut v,0,"A ")?;assert!(apply(&mut v,WorkspaceCommand::BrowseFiles));finish(&mut v)?;
        begin(&mut v,1,"B ")?;
        assert!(apply(&mut v,WorkspaceCommand::PinDraft(0)));
        let p=v.pinned_display().ok_or_else(||io::Error::other("pin"))?;
        assert_eq!(p.rows.len(),PAGE);assert!(p.rows.iter().all(|r|r.action.is_none()));
        assert!(p.rows[0].text.contains("A line"));assert!(p.has_more);
        assert!(apply(&mut v,WorkspaceCommand::PinNext));
        assert_eq!(v.pinned_display().map(|p|p.start),Some(PAGE));assert_eq!(v.start,0);
        let token=v.draft_token().ok_or_else(||io::Error::other("active"))?;
        assert!(v.draft_key(token,Key::Insert("only B "),Locale::En));
        assert_eq!(v.pinned_display().map(|p|p.start),Some(PAGE));
        assert!(apply(&mut v,WorkspaceCommand::PinPrevious));
        assert!(v.pinned_display().is_some_and(|p|p.rows[0].text.contains("A line")));
        assert!(apply(&mut v,WorkspaceCommand::ActivateDraft(0)));
        assert!(v.pinned_display().is_none());assert!(v.current_preview().is_some_and(|p|p.file.text.starts_with("A line")));
        Ok(())
    }
    #[test]
    fn pin_and_tabs_respect_review_and_lifecycle()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,_)=setup(&t,2)?;
        begin(&mut v,0,"A ")?;assert!(apply(&mut v,WorkspaceCommand::BrowseFiles));finish(&mut v)?;
        begin(&mut v,1,"B ")?;
        assert!(apply(&mut v,WorkspaceCommand::PinDraft(0)));
        assert!(apply(&mut v,WorkspaceCommand::ReviewSave));
        assert!(!apply(&mut v,WorkspaceCommand::ActivateDraft(0)));assert!(!apply(&mut v,WorkspaceCommand::UnpinDraft));
        assert!(v.tabs().iter().all(|t|t.select.is_none()&&t.pin.is_none()));
        assert!(apply(&mut v,WorkspaceCommand::CancelWrite));
        v.leave();assert!(v.pinned_display().is_none());assert!(v.tabs().is_empty());
        assert!(apply(&mut v,WorkspaceCommand::Open));assert!(v.pinned_display().is_some());
        assert!(apply(&mut v,WorkspaceCommand::UnpinDraft));assert!(v.pinned_display().is_none());
        assert_eq!(v.open_count(),2);Ok(())
    }
    #[test]
    fn browse_and_reopen_parked_files_never_accept_old_review()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,_)=setup(&t,2)?;
        begin(&mut v,0,"local ")?;
        assert!(apply(&mut v,WorkspaceCommand::ReviewSave));
        let revision=v.revision;assert!(!apply(&mut v,WorkspaceCommand::BrowseFiles));
        assert!(apply(&mut v,WorkspaceCommand::CancelWrite));
        assert!(apply(&mut v,WorkspaceCommand::BrowseFiles));finish(&mut v)?;
        v.leave();assert!(v.dirty_state().1);
        assert!(apply(&mut v,WorkspaceCommand::Open));assert!(v.draft_list);
        assert!(apply(&mut v,WorkspaceCommand::ActivateDraft(0)));
        assert!(!v.apply(revision,WorkspaceCommand::ConfirmWrite,Locale::En));assert!(!v.ready());
        assert!(v.current_preview().is_some_and(|p|p.file.text=="local original 0"));Ok(())
    }
}


#[cfg(test)]
mod draft_search_view_tests{
    use super::*;
    fn apply(v:&mut WorkspaceView,c:WorkspaceCommand)->bool{v.apply(v.revision,c,Locale::En)}
    fn finish(v:&mut WorkspaceView)->io::Result<()>{
        let r=v.take().ok_or_else(||io::Error::other("missing request"))?;assert!(v.complete(r.run(),Locale::En));Ok(())
    }
    fn key(v:&mut WorkspaceView,k:Key<'_>)->bool{
        v.draft_token().is_some_and(|token|v.draft_key(token,k,Locale::En))
    }
    fn setup(t:&tempfile::TempDir)->io::Result<(WorkspaceView,PathBuf)>{
        let root=t.path().join("source");let control=t.path().join("control");
        std::fs::create_dir(&root)?;std::fs::create_dir(&control)?;
        std::fs::write(root.join("a"),format!("{}needle\n{}\n","line\n".repeat(60),"b".repeat(159)+"é"))?;
        std::fs::write(root.join("b"),"other")?;
        let mut v=WorkspaceView::default();v.configure(root.clone(),control);v.enable_write_lab();
        assert!(apply(&mut v,WorkspaceCommand::Open));assert!(apply(&mut v,WorkspaceCommand::Load));finish(&mut v)?;
        assert!(apply(&mut v,WorkspaceCommand::Entry(0)));finish(&mut v)?;
        assert!(apply(&mut v,WorkspaceCommand::BeginDraft));Ok((v,root))
    }
    #[test]
    fn find_and_line_jump_land_on_real_preview_pages()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,_)=setup(&t)?;
        assert!(apply(&mut v,WorkspaceCommand::FindDraft));assert!(key(&mut v,Key::Insert("needle")));
        assert!(apply(&mut v,WorkspaceCommand::SubmitInput));assert_eq!(v.start,PAGE);
        assert_eq!(v.focus_row(),Some(10));
        assert!(v.display().rows[10].text.contains("needle"));
        assert!(apply(&mut v,WorkspaceCommand::GotoDraft));assert!(key(&mut v,Key::Insert("1")));
        assert!(key(&mut v,Key::Enter));assert_eq!(v.start,0);
        let old=v.revision;assert!(apply(&mut v,WorkspaceCommand::Next));
        assert!(!v.apply(old,WorkspaceCommand::FocusSpan(0),Locale::En));
        assert!(!apply(&mut v,WorkspaceCommand::FocusSpan(0)));
        assert!(apply(&mut v,WorkspaceCommand::FocusSpan(62)));
        assert!(v.draft.as_ref().is_some_and(|d|d.selected_text().is_none()));
        assert!(!v.dirty_state().1);Ok(())
    }
    #[test]
    fn replacement_review_freezes_switching_and_old_callbacks_fail()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,root)=setup(&t)?;
        assert!(apply(&mut v,WorkspaceCommand::FindDraft));assert!(key(&mut v,Key::Insert("needle")));
        assert!(key(&mut v,Key::Enter));assert!(apply(&mut v,WorkspaceCommand::ReplaceDraft));
        assert!(key(&mut v,Key::Insert("new")));assert!(key(&mut v,Key::Enter));
        let old=v.revision;
        assert!(!apply(&mut v,WorkspaceCommand::BrowseFiles));assert!(!apply(&mut v,WorkspaceCommand::ReviewSave));
        assert!(key(&mut v,Key::Insert("!")));
        assert!(!v.apply(old,WorkspaceCommand::ReplaceOne,Locale::En));assert!(!apply(&mut v,WorkspaceCommand::ReplaceOne));
        assert!(key(&mut v,Key::Enter));assert!(apply(&mut v,WorkspaceCommand::ReplaceOne));
        assert!(v.current_preview().is_some_and(|p|p.file.text.contains("new!")));assert!(v.dirty_state().1);
        assert!(std::fs::read_to_string(root.join("a"))?.contains("needle"));
        assert!(apply(&mut v,WorkspaceCommand::UndoDraft));assert!(!v.dirty_state().1);Ok(())
    }
    #[test]
    fn per_document_search_and_review_lifecycle_are_isolated()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,_)=setup(&t)?;
        assert!(key(&mut v,Key::Find));assert!(key(&mut v,Key::Insert("needle")));assert!(key(&mut v,Key::Enter));
        assert!(apply(&mut v,WorkspaceCommand::BrowseFiles));finish(&mut v)?;
        assert!(apply(&mut v,WorkspaceCommand::Entry(1)));finish(&mut v)?;
        assert!(apply(&mut v,WorkspaceCommand::BeginDraft));assert!(!v.can(WorkspaceCommand::ReplaceDraft));
        assert!(apply(&mut v,WorkspaceCommand::ActivateDraft(0)));assert!(v.can(WorkspaceCommand::ReplaceDraft));
        assert!(apply(&mut v,WorkspaceCommand::ReplaceDraft));assert!(key(&mut v,Key::Insert("new")));assert!(key(&mut v,Key::Enter));
        let old=v.revision;v.leave();assert!(apply(&mut v,WorkspaceCommand::Open));
        assert!(!v.apply(old,WorkspaceCommand::ReplaceOne,Locale::En));assert!(!v.can(WorkspaceCommand::ReplaceOne));
        assert!(v.can(WorkspaceCommand::ReplaceDraft));Ok(())
    }
}


#[cfg(test)]
mod global_search_view_tests{
    use super::*;
    fn apply(v:&mut WorkspaceView,c:WorkspaceCommand)->bool{v.apply(v.revision,c,Locale::En)}
    fn key(v:&mut WorkspaceView,k:Key<'_>)->bool{v.draft_token().is_some_and(|token|v.draft_key(token,k,Locale::En))}
    fn finish(v:&mut WorkspaceView)->io::Result<()>{
        let r=v.take().ok_or_else(||io::Error::other("missing request"))?;
        assert!(v.complete(r.run(),Locale::En));Ok(())
    }
    fn setup(t:&tempfile::TempDir)->io::Result<(WorkspaceView,PathBuf)>{
        let root=t.path().join("source");let control=t.path().join("control");
        std::fs::create_dir(&root)?;std::fs::create_dir(&control)?;
        std::fs::create_dir(root.join("src"))?;
        std::fs::write(root.join("src/a.txt"),format!("{}needle\n","line\n".repeat(60)))?;
        std::fs::write(root.join("src/b.txt"),"needle two")?;
        std::fs::write(root.join("outside.txt"),"needle outside")?;
        let mut v=WorkspaceView::default();v.configure(root.clone(),control);
        assert!(apply(&mut v,WorkspaceCommand::Open));assert!(apply(&mut v,WorkspaceCommand::Load));finish(&mut v)?;
        Ok((v,root))
    }
    fn search(v:&mut WorkspaceView,q:&str)->io::Result<()>{
        assert!(apply(v,WorkspaceCommand::BeginGlobalSearch));assert!(!v.ready());
        assert!(key(v,Key::Paste(q)));assert!(key(v,Key::Enter));assert!(v.ready());finish(v)
    }
    #[test]
    fn directory_search_lands_on_verified_offset_and_back_keeps_local_draft()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,root)=setup(&t)?;
        // Root is sorted with outside.txt before src.
        assert!(apply(&mut v,WorkspaceCommand::Entry(1)));finish(&mut v)?;
        search(&mut v,"needle")?;
        assert_eq!(v.display().rows.len(),2);assert!(v.display().rows[0].text.contains("\"src/a.txt\":61"));
        let old=v.revision;
        assert!(apply(&mut v,WorkspaceCommand::OpenSearchHit(0)));assert!(!v.apply(old,WorkspaceCommand::OpenSearchHit(1),Locale::En));
        finish(&mut v)?;
        assert_eq!(v.start,PAGE);assert_eq!(v.focus_row(),Some(10));
        assert!(matches!(v.hit_status,Some(HitStatus::Verified{line:61,offset:300,..})));
        assert!(apply(&mut v,WorkspaceCommand::BeginDraft));
        assert!(key(&mut v,Key::Insert("local ")));
        assert!(apply(&mut v,WorkspaceCommand::BackToSearch));assert!(!v.ready());
        assert!(v.dirty_state().1);assert!(v.display().rows[0].action.is_none());
        assert!(v.display().rows[0].text.contains("draft open"));
        assert!(!apply(&mut v,WorkspaceCommand::OpenSearchHit(0)));
        assert!(apply(&mut v,WorkspaceCommand::OpenSearchHit(1)));finish(&mut v)?;
        assert!(v.current_preview().is_some_and(|p|p.file.text=="needle two"));
        assert!(apply(&mut v,WorkspaceCommand::BackToSearch));
        assert!(apply(&mut v,WorkspaceCommand::ActivateDraft(0)));
        assert!(v.current_preview().is_some_and(|p|p.file.text.contains("local needle")));
        assert!(!std::fs::read_to_string(root.join("src/a.txt"))?.contains("local"));Ok(())
    }
    #[test]
    fn stale_hit_shows_new_file_without_old_position_and_preserves_return()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,root)=setup(&t)?;
        search(&mut v,"needle")?;
        let index=v.display().rows.iter().position(|row|row.text.contains("src/a.txt")).ok_or_else(||io::Error::other("hit"))?;
        std::fs::write(root.join("src/a.txt"),"changed needle")?;
        assert!(apply(&mut v,WorkspaceCommand::OpenSearchHit(index)));finish(&mut v)?;
        assert!(matches!(v.hit_status,Some(HitStatus::Changed)));assert_eq!(v.start,0);assert_eq!(v.focus_row(),None);
        assert!(v.current_preview().is_some_and(|p|p.file.text=="changed needle"));
        assert!(apply(&mut v,WorkspaceCommand::BackToSearch));assert!(!v.ready());assert_eq!(v.display().rows.len(),3);
        Ok(())
    }
    #[test]
    fn cancelled_global_search_cannot_publish_after_leave_and_query_isolated()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,_)=setup(&t)?;
        assert!(apply(&mut v,WorkspaceCommand::BeginGlobalSearch));
        let old=v.revision;assert!(key(&mut v,Key::Paste("needle")));
        assert!(!v.apply(old,WorkspaceCommand::SubmitGlobalSearch,Locale::En));
        assert!(!apply(&mut v,WorkspaceCommand::Entry(0)));
        assert!(key(&mut v,Key::Enter));let req=v.take().ok_or_else(||io::Error::other("scan"))?;
        v.leave();assert!(apply(&mut v,WorkspaceCommand::Open));
        assert!(!apply(&mut v,WorkspaceCommand::BeginGlobalSearch));
        assert!(v.complete(req.run(),Locale::En));
        assert!(!matches!(v.payload,Some(Payload::GlobalSearch(_))));assert!(v.display().rows.is_empty());
        assert!(apply(&mut v,WorkspaceCommand::BeginGlobalSearch));assert!(key(&mut v,Key::Paste("needle")));
        assert!(key(&mut v,Key::Escape));assert!(!v.ready());assert!(v.global_input.is_none());
        Ok(())
    }
    #[test]
    fn global_modes_are_revision_bound_and_repeat_query_is_explicit()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,root)=setup(&t)?;
        std::fs::write(root.join("outside.txt"),"NEEDLE needle_x")?;
        assert!(apply(&mut v,WorkspaceCommand::BeginGlobalSearch));
        assert!(key(&mut v,Key::Paste("needle")));
        let old=v.revision;
        assert!(apply(&mut v,WorkspaceCommand::ToggleGlobalAsciiCase));
        assert!(!v.apply(old,WorkspaceCommand::ToggleGlobalWholeWord,Locale::En));
        assert!(apply(&mut v,WorkspaceCommand::ToggleGlobalWholeWord));
        assert!(v.controls().iter().any(|c|c.id=="workspace-global-ascii"&&c.selected));
        assert!(v.controls().iter().any(|c|c.id=="workspace-global-word"&&c.selected));
        assert!(key(&mut v,Key::Enter));finish(&mut v)?;
        assert_eq!(v.display().rows.len(),3);
        assert!(v.display().rows[0].text.contains("NEEDLE"));
        assert!(apply(&mut v,WorkspaceCommand::OpenSearchHit(0)));finish(&mut v)?;
        assert!(matches!(v.hit_status,Some(HitStatus::Verified{line:1,offset:0,..})));
        assert!(apply(&mut v,WorkspaceCommand::BackToSearch));
        assert!(apply(&mut v,WorkspaceCommand::BeginGlobalSearch));
        assert!(!v.ready());
        assert!(v.global_input.as_ref().is_some_and(|i|i.query()=="needle"&&i.ignore_ascii_case()&&i.whole_word()));
        assert!(apply(&mut v,WorkspaceCommand::ToggleGlobalAsciiCase));
        assert!(key(&mut v,Key::Escape));
        assert!(!v.ready());assert_eq!(v.display().rows.len(),3);
        assert!(apply(&mut v,WorkspaceCommand::BeginGlobalSearch));
        assert!(v.global_input.as_ref().is_some_and(QueryInput::ignore_ascii_case));
        assert!(apply(&mut v,WorkspaceCommand::ToggleGlobalAsciiCase));
        assert!(key(&mut v,Key::Enter));finish(&mut v)?;
        assert_eq!(v.display().rows.len(),2);Ok(())
    }
    fn make_retained_draft(v:&mut WorkspaceView)->io::Result<()>{
        assert!(apply(v,WorkspaceCommand::Entry(1)));finish(v)?;
        assert!(apply(v,WorkspaceCommand::Entry(0)));finish(v)?;
        assert!(apply(v,WorkspaceCommand::BeginDraft));
        assert!(key(v,Key::SelectAll));assert!(key(v,Key::Paste("é DRAFT needle")));
        assert!(apply(v,WorkspaceCommand::BrowseFiles));finish(v)?;
        assert_eq!(v.parked.len(),1);Ok(())
    }
    fn overlay_search(v:&mut WorkspaceView,q:&str)->io::Result<()>{
        assert!(apply(v,WorkspaceCommand::BeginGlobalSearch));
        assert!(key(v,Key::SelectAll)||v.global_input.as_ref().is_some_and(|i|i.query().is_empty()));
        assert!(key(v,Key::Paste(q)));
        if !v.global_input.as_ref().is_some_and(QueryInput::include_drafts){
            assert!(apply(v,WorkspaceCommand::ToggleGlobalDrafts));
        }
        assert!(key(v,Key::Enter));finish(v)
    }
    #[test]
    fn overlay_hit_opens_exact_retained_buffer_without_worker_and_selects_match()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,root)=setup(&t)?;
        make_retained_draft(&mut v)?;overlay_search(&mut v,"DRAFT")?;
        assert_eq!(v.display().rows.len(),1);assert!(v.display().rows[0].text.contains("retained draft"));
        let old=v.revision;assert!(apply(&mut v,WorkspaceCommand::OpenSearchHit(0)));assert!(!v.ready());
        assert!(!v.apply(old,WorkspaceCommand::OpenSearchHit(0),Locale::En));
        assert!(v.current_preview().is_some_and(|p|p.file.text=="é DRAFT needle"));
        assert_eq!(v.draft.as_ref().and_then(Draft::selected_text).as_deref(),Some("DRAFT"));
        assert!(!std::fs::read_to_string(root.join("src/a.txt"))?.contains("DRAFT"));
        assert!(apply(&mut v,WorkspaceCommand::BackToSearch));assert_eq!(v.display().rows.len(),1);
        assert!(v.display().rows[0].action.is_some());Ok(())
    }
    #[test]
    fn edited_overlay_hit_is_stale_until_explicit_repeat()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,_)=setup(&t)?;
        make_retained_draft(&mut v)?;overlay_search(&mut v,"DRAFT")?;
        assert!(apply(&mut v,WorkspaceCommand::OpenSearchHit(0)));
        assert!(key(&mut v,Key::Insert("NEW")));
        assert!(apply(&mut v,WorkspaceCommand::BackToSearch));
        assert!(v.display().rows[0].text.contains("stale draft"));assert!(v.display().rows[0].action.is_none());
        assert!(!apply(&mut v,WorkspaceCommand::OpenSearchHit(0)));
        overlay_search(&mut v,"NEW")?;assert_eq!(v.display().rows.len(),1);
        assert!(apply(&mut v,WorkspaceCommand::OpenSearchHit(0)));
        assert_eq!(v.draft.as_ref().and_then(Draft::selected_text).as_deref(),Some("NEW"));Ok(())
    }
    #[test]
    fn overlay_toggle_cancel_preserves_previous_results_and_default_disk_policy()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,_)=setup(&t)?;
        make_retained_draft(&mut v)?;search(&mut v,"needle")?;
        assert_eq!(v.display().rows.len(),2);assert!(v.display().rows[0].action.is_none());
        assert!(apply(&mut v,WorkspaceCommand::BeginGlobalSearch));
        let old=v.revision;assert!(apply(&mut v,WorkspaceCommand::ToggleGlobalDrafts));
        assert!(!v.apply(old,WorkspaceCommand::ToggleGlobalDrafts,Locale::En));
        assert!(v.controls().iter().any(|c|c.id=="workspace-global-drafts"&&c.selected));
        assert!(key(&mut v,Key::Escape));assert!(!v.ready());assert!(v.display().rows[0].action.is_none());
        overlay_search(&mut v,"needle")?;
        assert_eq!(v.display().rows.len(),2);assert!(v.display().rows[0].action.is_some());
        assert!(v.display().rows[1].text.contains("disk"));Ok(())
    }
    #[test]
    fn overlay_activation_restores_draft_not_original_and_unpins_same_document()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,_)=setup(&t)?;
        make_retained_draft(&mut v)?;
        assert!(apply(&mut v,WorkspaceCommand::ActivateDraft(0)));
        assert!(apply(&mut v,WorkspaceCommand::ShowOriginal));
        assert!(apply(&mut v,WorkspaceCommand::BrowseFiles));finish(&mut v)?;
        assert!(apply(&mut v,WorkspaceCommand::PinDraft(0)));
        overlay_search(&mut v,"DRAFT")?;
        assert!(apply(&mut v,WorkspaceCommand::OpenSearchHit(0)));assert!(v.pinned.is_none());
        assert!(v.draft.as_ref().is_some_and(|d|!d.show_original));
        assert!(v.current_preview().is_some_and(|p|p.file.text=="é DRAFT needle"));
        assert!(apply(&mut v,WorkspaceCommand::BackToSearch));assert_eq!(v.parked.len(),1);Ok(())
    }
    #[test]
    fn cancelled_overlay_worker_cannot_restore_results_or_destroy_parked_buffer()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,_)=setup(&t)?;
        make_retained_draft(&mut v)?;
        assert!(apply(&mut v,WorkspaceCommand::BeginGlobalSearch));
        assert!(key(&mut v,Key::Paste("DRAFT")));assert!(apply(&mut v,WorkspaceCommand::ToggleGlobalDrafts));
        assert!(key(&mut v,Key::Enter));
        let req=v.take().ok_or_else(||io::Error::other("scan"))?;
        assert!(apply(&mut v,WorkspaceCommand::Cancel));assert!(v.complete(req.run(),Locale::En));
        assert!(v.display().rows.is_empty());assert_eq!(v.parked.len(),1);
        assert!(v.parked[0].draft.preview.file.text.contains("DRAFT"));
        assert!(v.dirty_state().1);Ok(())
    }
    #[test]
    fn direct_editor_search_seeds_selection_and_cancel_preserves_editor()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,_)=setup(&t)?;
        make_retained_draft(&mut v)?;assert!(apply(&mut v,WorkspaceCommand::ActivateDraft(0)));
        assert!(key(&mut v,Key::SelectAll));
        let hash=v.draft.as_ref().map(|d|d.preview.file.sha256.clone());
        let old=v.revision;
        assert!(apply(&mut v,WorkspaceCommand::BeginGlobalSearch));assert!(!v.ready());
        assert!(!v.apply(old,WorkspaceCommand::BeginGlobalSearch,Locale::En));
        assert_eq!(v.search_scope(),Location::Directory("src".into()));
        assert!(v.global_input.as_ref().is_some_and(|i|i.query()=="é DRAFT needle"&&i.include_drafts()));
        assert!(key(&mut v,Key::Insert("outside")));
        assert!(!apply(&mut v,WorkspaceCommand::BrowseFiles));
        assert!(key(&mut v,Key::Escape));assert!(!v.ready());
        assert_eq!(v.location,Location::File("src/a.txt".into()));
        assert_eq!(v.draft.as_ref().map(|d|d.preview.file.sha256.clone()),hash);
        assert_eq!(v.draft.as_ref().and_then(Draft::selected_text).as_deref(),Some("é DRAFT needle"));
        assert!(v.dirty_state().1);Ok(())
    }
    #[test]
    fn direct_editor_submission_parks_and_searches_containing_directory()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,root)=setup(&t)?;
        make_retained_draft(&mut v)?;assert!(apply(&mut v,WorkspaceCommand::ActivateDraft(0)));
        assert!(apply(&mut v,WorkspaceCommand::BeginGlobalSearch));
        assert!(key(&mut v,Key::Paste("needle")));assert!(key(&mut v,Key::Enter));
        assert!(v.draft.is_none());assert_eq!(v.parked.len(),1);assert!(v.ready());
        assert_eq!(v.location,Location::Directory("src".into()));
        finish(&mut v)?;assert_eq!(v.display().rows.len(),2);
        assert!(v.display().rows[0].text.contains("retained draft"));
        assert!(v.display().rows.iter().all(|r|!r.text.contains("outside.txt")));
        assert!(apply(&mut v,WorkspaceCommand::OpenSearchHit(0)));assert!(!v.ready());
        assert_eq!(v.draft.as_ref().and_then(Draft::selected_text).as_deref(),Some("needle"));
        assert!(!std::fs::read_to_string(root.join("src/a.txt"))?.contains("DRAFT"));Ok(())
    }
    #[test]
    fn direct_read_only_file_search_uses_parent_and_leaves_disk_mode_default()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,_)=setup(&t)?;
        assert!(apply(&mut v,WorkspaceCommand::Entry(0)));finish(&mut v)?;
        assert!(apply(&mut v,WorkspaceCommand::BeginGlobalSearch));
        assert_eq!(v.search_scope(),Location::Root);
        assert!(v.global_input.as_ref().is_some_and(|i|!i.include_drafts()));
        assert!(key(&mut v,Key::Escape));assert!(v.current_preview().is_some());
        assert!(apply(&mut v,WorkspaceCommand::BeginGlobalSearch));
        assert!(key(&mut v,Key::Paste("needle")));assert!(key(&mut v,Key::Enter));finish(&mut v)?;
        assert_eq!(v.location,Location::Root);assert_eq!(v.display().rows.len(),3);Ok(())
    }
    #[test]
    fn direct_editor_search_cannot_bypass_pending_discard_or_document_input()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,_)=setup(&t)?;
        make_retained_draft(&mut v)?;assert!(apply(&mut v,WorkspaceCommand::ActivateDraft(0)));
        assert!(apply(&mut v,WorkspaceCommand::ReviewDiscard));
        assert!(!apply(&mut v,WorkspaceCommand::BeginGlobalSearch));
        assert!(apply(&mut v,WorkspaceCommand::CancelDiscard));
        assert!(apply(&mut v,WorkspaceCommand::FindDraft));
        assert!(!apply(&mut v,WorkspaceCommand::BeginGlobalSearch));
        assert!(apply(&mut v,WorkspaceCommand::CancelInput));
        assert!(apply(&mut v,WorkspaceCommand::BeginGlobalSearch));
        assert!(key(&mut v,Key::Escape));assert!(v.dirty_state().1);Ok(())
    }
    #[test]
    fn batch_review_creates_multiple_drafts_with_individual_undo_and_no_writes()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,root)=setup(&t)?;
        search(&mut v,"needle")?;
        assert!(apply(&mut v,WorkspaceCommand::BeginBatch));
        assert!(!apply(&mut v,WorkspaceCommand::PrepareBatch));
        assert!(apply(&mut v,WorkspaceCommand::ToggleBatchFile(0)));
        assert!(apply(&mut v,WorkspaceCommand::ToggleBatchFile(2)));
        assert!(key(&mut v,Key::Paste("changed")));
        assert!(apply(&mut v,WorkspaceCommand::PrepareBatch));
        assert!(v.parked.is_empty());assert!(v.batch.as_ref().is_some_and(|b|b.review.is_some()));
        assert!(!apply(&mut v,WorkspaceCommand::OpenSearchHit(0)));
        let old=v.revision;assert!(apply(&mut v,WorkspaceCommand::ConfirmBatch));
        assert!(!v.apply(old,WorkspaceCommand::ConfirmBatch,Locale::En));assert!(!v.ready());
        assert_eq!(v.batch_applied,Some((2,2)));assert!(v.draft_list);
        assert!(v.parked.iter().all(|d|d.draft.dirty()&&d.draft.preview.file.text.contains("changed")));
        assert!(apply(&mut v,WorkspaceCommand::ActivateDraft(0)));
        assert!(apply(&mut v,WorkspaceCommand::UndoDraft));
        assert!(v.draft.as_ref().is_some_and(|d|!d.dirty()));
        assert!(v.parked[0].draft.dirty());
        assert_eq!(std::fs::read_to_string(root.join("outside.txt"))?,"needle outside");
        assert_eq!(std::fs::read_to_string(root.join("src/b.txt"))?,"needle two");Ok(())
    }
    #[test]
    fn batch_mixes_retained_draft_and_disk_and_preserves_prior_undo()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,_)=setup(&t)?;
        make_retained_draft(&mut v)?;overlay_search(&mut v,"needle")?;
        assert!(apply(&mut v,WorkspaceCommand::BeginBatch));
        assert!(apply(&mut v,WorkspaceCommand::ToggleBatchFile(0)));
        assert!(apply(&mut v,WorkspaceCommand::ToggleBatchFile(1)));
        assert!(key(&mut v,Key::Paste("new")));
        assert!(key(&mut v,Key::Enter));assert!(apply(&mut v,WorkspaceCommand::ConfirmBatch));
        assert_eq!(v.batch_applied,Some((2,2)));
        assert!(apply(&mut v,WorkspaceCommand::ActivateDraft(0)));
        assert!(v.current_preview().is_some_and(|p|p.file.text=="é DRAFT new"));
        assert!(apply(&mut v,WorkspaceCommand::UndoDraft));
        assert!(v.current_preview().is_some_and(|p|p.file.text=="é DRAFT needle"));
        assert!(apply(&mut v,WorkspaceCommand::UndoDraft));
        assert!(v.current_preview().is_some_and(|p|p.file.text.ends_with("needle\n")&&!p.file.text.contains("DRAFT")));Ok(())
    }
    #[test]
    fn batch_cancel_and_edit_review_keep_exact_result_page()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,root)=setup(&t)?;
        std::fs::write(root.join("outside.txt"),"needle\n".repeat(PAGE+1))?;
        search(&mut v,"needle")?;assert!(apply(&mut v,WorkspaceCommand::Next));
        assert_eq!(v.start,PAGE);
        assert!(apply(&mut v,WorkspaceCommand::BeginBatch));
        assert!(apply(&mut v,WorkspaceCommand::ToggleBatchFile(0)));
        assert!(apply(&mut v,WorkspaceCommand::PrepareBatch));
        assert!(v.batch.as_ref().is_some_and(|b|b.review.is_some()));
        let old=v.revision;assert!(apply(&mut v,WorkspaceCommand::EditBatch));
        assert!(!v.apply(old,WorkspaceCommand::ConfirmBatch,Locale::En));
        assert!(key(&mut v,Key::Escape));assert_eq!(v.start,PAGE);assert!(v.parked.is_empty());
        assert!(matches!(v.payload,Some(Payload::GlobalSearch(_))));Ok(())
    }
    #[test]
    fn batch_rejects_entire_review_when_one_file_would_exceed_limits()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,root)=setup(&t)?;
        std::fs::write(root.join("src/b.txt"),"x\n".repeat(crate::MAX_BUFFER_BYTES/2))?;
        std::fs::write(root.join("outside.txt"),"x")?;
        search(&mut v,"x")?;
        assert!(apply(&mut v,WorkspaceCommand::BeginBatch));
        assert!(apply(&mut v,WorkspaceCommand::ToggleBatchFile(0)));
        assert!(apply(&mut v,WorkspaceCommand::ToggleBatchFile(1)));
        assert!(key(&mut v,Key::Paste("xx")));
        assert!(apply(&mut v,WorkspaceCommand::PrepareBatch));
        assert!(v.batch.as_ref().is_some_and(|b|b.rejected&&b.review.is_none()));
        assert!(!apply(&mut v,WorkspaceCommand::ConfirmBatch));assert!(v.parked.is_empty());Ok(())
    }
    #[test]
    fn batch_disk_capture_is_not_a_live_claim_and_save_remains_separate()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,root)=setup(&t)?;
        search(&mut v,"needle")?;
        assert!(apply(&mut v,WorkspaceCommand::BeginBatch));assert!(apply(&mut v,WorkspaceCommand::ToggleBatchFile(0)));
        assert!(key(&mut v,Key::Paste("new")));assert!(key(&mut v,Key::Enter));
        std::fs::write(root.join("outside.txt"),"external")?;
        assert!(apply(&mut v,WorkspaceCommand::ConfirmBatch));
        assert_eq!(std::fs::read_to_string(root.join("outside.txt"))?,"external");
        assert!(apply(&mut v,WorkspaceCommand::ActivateDraft(0)));
        assert!(v.current_preview().is_some_and(|p|p.file.text=="new outside"));
        assert!(!apply(&mut v,WorkspaceCommand::ReviewSave));
        assert!(apply(&mut v,WorkspaceCommand::Recheck));finish(&mut v)?;
        assert!(v.draft.as_ref().is_some_and(|d|matches!(d.external,External::Changed(_))));Ok(())
    }
    fn rust_draft(v:&mut WorkspaceView,root:&std::path::Path,text:&str)->io::Result<()>{
        std::fs::write(root.join("z.rs"),text)?;
        assert!(apply(v,WorkspaceCommand::Load));finish(v)?;
        let index=v.display().rows.iter().position(|r|r.text.contains("z.rs")).ok_or_else(||io::Error::other("rust file"))?;
        assert!(apply(v,WorkspaceCommand::Entry(index)));finish(v)?;
        assert!(apply(v,WorkspaceCommand::BeginDraft));Ok(())
    }
    #[test]
    fn real_typescript_view_reports_limited_projection_and_recovers_on_edit()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,root)=setup(&t)?;
        let text="interface A {\n readonly value: string;\n}\n";
        std::fs::write(root.join("z.ts"),text)?;
        assert!(apply(&mut v,WorkspaceCommand::Load));finish(&mut v)?;
        let index=v.display().rows.iter().position(|r|r.text.contains("z.ts")).ok_or_else(||io::Error::other("TS file"))?;
        assert!(apply(&mut v,WorkspaceCommand::Entry(index)));finish(&mut v)?;
        assert!(apply(&mut v,WorkspaceCommand::BeginDraft));
        assert!(apply(&mut v,WorkspaceCommand::ToggleCodeView));
        assert!(v.summary(Locale::Es).join(" ").contains("TypeScript"));
        assert!(apply(&mut v,WorkspaceCommand::ToggleCodeFold(1)));
        assert!(key(&mut v,Key::SelectAll));assert!(key(&mut v,Key::Paste("const x = /abc/;")));
        assert!(v.summary(Locale::En).join(" ").contains("Lexical projection limited"));
        assert!(v.display().rows.iter().filter_map(|r|r.code.as_ref()).all(|c|c.lexical_limited));
        assert!(key(&mut v,Key::SelectAll));assert!(key(&mut v,Key::Paste(text)));
        assert!(!v.summary(Locale::En).join(" ").contains("Lexical projection limited"));
        assert!(v.display().rows[0].code.as_ref().is_some_and(|c|c.fold_end==Some(2)));
        assert_eq!(std::fs::read_to_string(root.join("z.ts"))?,text);Ok(())
    }
    #[test]
    fn real_json_view_keeps_language_on_edit_and_unfolds_for_navigation()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,root)=setup(&t)?;
        let text="{\n \"a\": [\n  true\n ]\n}\n";
        std::fs::write(root.join("z.json"),text)?;
        assert!(apply(&mut v,WorkspaceCommand::Load));finish(&mut v)?;
        let index=v.display().rows.iter().position(|r|r.text.contains("z.json")).ok_or_else(||io::Error::other("JSON file"))?;
        assert!(apply(&mut v,WorkspaceCommand::Entry(index)));finish(&mut v)?;
        assert!(apply(&mut v,WorkspaceCommand::BeginDraft));
        assert!(apply(&mut v,WorkspaceCommand::ToggleCodeView));
        assert!(v.summary(Locale::Es).join(" ").contains("JSON"));
        assert!(apply(&mut v,WorkspaceCommand::ToggleCodeFold(1)));
        assert!(apply(&mut v,WorkspaceCommand::GotoDraft));
        assert!(key(&mut v,Key::Paste("3")));assert!(key(&mut v,Key::Enter));
        assert!(v.display().rows.iter().any(|r|r.code.as_ref().is_some_and(|c|c.spans.iter().any(|s|s.kind==crate::CodeKind::Keyword&&s.text=="true"))));
        assert!(key(&mut v,Key::Move(crate::Motion::End, false)));assert!(key(&mut v,Key::Paste(" ")));
        assert_eq!(v.code_draft().and_then(Draft::code_language),Some(crate::code_view::Language::Json));
        assert_eq!(std::fs::read_to_string(root.join("z.json"))?,text);Ok(())
    }
    #[test]
    fn real_rust_code_view_preserves_text_and_localizes_toggle()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,root)=setup(&t)?;
        let text="fn main() {\r\n let 日本 = 42; // comment\r\n}\r\n";
        rust_draft(&mut v,&root,text)?;
        assert!(v.display().rows.iter().all(|r|r.code.is_none()));
        let hash=v.draft.as_ref().map(|d|d.preview.file.sha256.clone());
        assert!(apply(&mut v,WorkspaceCommand::ToggleCodeView));
        assert_eq!(v.display().rows.len(),4);
        let first=v.display().rows[0].code.as_ref().ok_or_else(||io::Error::other("code"))?;
        assert!(first.spans.iter().any(|s|s.kind==crate::CodeKind::Keyword&&s.text=="fn"));
        let second=v.display().rows[1].code.as_ref().ok_or_else(||io::Error::other("code"))?;
        assert!(second.spans.iter().any(|s|s.kind==crate::CodeKind::Number&&s.text=="42"));
        assert!(second.spans.iter().any(|s|s.kind==crate::CodeKind::Comment));
        assert!(apply(&mut v,WorkspaceCommand::ToggleCodeView));
        assert_eq!(v.draft.as_ref().map(|d|d.preview.file.sha256.clone()),hash);
        assert!(!v.dirty_state().1);assert_eq!(std::fs::read_to_string(root.join("z.rs"))?,text);Ok(())
    }
    #[test]
    fn real_rust_folding_skips_hidden_pages_and_rejects_stale_actions()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,root)=setup(&t)?;
        let text=format!("fn f() {{\n{}}}\nend\n"," let x = 1;\n".repeat(150));
        rust_draft(&mut v,&root,&text)?;assert!(apply(&mut v,WorkspaceCommand::ToggleCodeView));
        let old=v.revision;
        assert!(apply(&mut v,WorkspaceCommand::ToggleCodeFold(1)));
        assert!(!v.apply(old,WorkspaceCommand::ToggleCodeFold(1),Locale::En));
        assert_eq!(v.display().rows.len(),1);assert!(!apply(&mut v,WorkspaceCommand::FocusSpan(1)));
        assert!(apply(&mut v,WorkspaceCommand::Next));assert_eq!(v.start,150);
        assert!(apply(&mut v,WorkspaceCommand::Previous));assert_eq!(v.start,0);
        assert!(apply(&mut v,WorkspaceCommand::GotoDraft));
        assert!(key(&mut v,Key::Paste("75")));assert!(key(&mut v,Key::Enter));
        assert_eq!(v.start,PAGE);assert_eq!(v.focus_row(),Some(24));
        assert!(!v.code_draft().is_some_and(|d|d.code_hidden(74)));
        assert!(!v.can(WorkspaceCommand::SetCodeFolds(true)));Ok(())
    }
    #[test]
    fn real_rust_search_highlight_and_selection_reveal_survive_mode_changes()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,root)=setup(&t)?;
        rust_draft(&mut v,&root,"fn f() {\n let café = 42;\n}\n")?;
        assert!(apply(&mut v,WorkspaceCommand::ToggleCodeView));
        assert!(apply(&mut v,WorkspaceCommand::ToggleCodeFold(1)));
        assert!(apply(&mut v,WorkspaceCommand::FindDraft));assert!(key(&mut v,Key::Paste("café")));
        assert!(key(&mut v,Key::Enter));
        let code=v.display().rows[1].code.as_ref().ok_or_else(||io::Error::other("code"))?;
        assert!(code.spans.iter().any(|s|s.selected&&s.matched&&s.text=="café"));
        assert!(!apply(&mut v,WorkspaceCommand::ToggleCodeFold(1)));
        assert!(apply(&mut v,WorkspaceCommand::ShowOriginal));assert!(v.display().rows.iter().all(|r|r.code.is_none()));
        assert!(apply(&mut v,WorkspaceCommand::ShowDraft));assert!(v.display().rows.iter().any(|r|r.code.is_some()));
        assert!(key(&mut v,Key::Insert("value")));
        assert!(v.display().rows.iter().filter_map(|r|r.code.as_ref()).all(|c|!c.collapsed));Ok(())
    }
    #[test]
    fn real_rust_unsafe_control_falls_back_to_escaped_rows()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,root)=setup(&t)?;
        rust_draft(&mut v,&root,"let a = 1;\rlet b = 2;")?;
        assert!(!apply(&mut v,WorkspaceCommand::ToggleCodeView));
        assert!(v.display().rows.iter().all(|r|r.code.is_none()));
        assert!(key(&mut v,Key::SelectAll));assert!(key(&mut v,Key::Paste("let a = 1;\r\n")));
        assert!(apply(&mut v,WorkspaceCommand::ToggleCodeView));
        assert!(v.display().rows.iter().any(|r|r.code.is_some()));
        assert!(key(&mut v,Key::Paste("\r")));
        assert!(v.display().rows.iter().all(|r|r.code.is_none()));Ok(())
    }
    #[test]
    fn real_rust_mode_is_retained_per_draft_and_unsupported_stays_raw()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,root)=setup(&t)?;
        rust_draft(&mut v,&root,"fn f() {\n x();\n}\n")?;
        assert!(apply(&mut v,WorkspaceCommand::ToggleCodeView));
        assert!(apply(&mut v,WorkspaceCommand::ToggleCodeFold(1)));
        assert!(apply(&mut v,WorkspaceCommand::BrowseFiles));finish(&mut v)?;
        let outside=v.display().rows.iter().position(|r|r.text.contains("outside.txt")).ok_or_else(||io::Error::other("file"))?;
        assert!(apply(&mut v,WorkspaceCommand::Entry(outside)));finish(&mut v)?;
        assert!(apply(&mut v,WorkspaceCommand::BeginDraft));assert!(!apply(&mut v,WorkspaceCommand::ToggleCodeView));
        assert!(apply(&mut v,WorkspaceCommand::ActivateDraft(0)));
        assert!(v.display().rows[0].code.as_ref().is_some_and(|c|c.collapsed));
        assert!(apply(&mut v,WorkspaceCommand::SetCodeFolds(false)));
        assert_eq!(v.display().rows.len(),4);Ok(())
    }
    #[test]
    fn results_pagination_rejects_nonvisible_indices_and_uses_same_scope()->io::Result<()>{
        let t=tempfile::tempdir()?;let (mut v,root)=setup(&t)?;
        std::fs::write(root.join("outside.txt"),"needle\n".repeat(PAGE+1))?;
        search(&mut v,"needle")?;
        assert!(v.display().has_more);assert!(!apply(&mut v,WorkspaceCommand::OpenSearchHit(PAGE)));
        assert!(apply(&mut v,WorkspaceCommand::Next));
        assert!(!apply(&mut v,WorkspaceCommand::OpenSearchHit(0)));
        assert!(apply(&mut v,WorkspaceCommand::OpenSearchHit(PAGE)));finish(&mut v)?;
        assert!(matches!(v.hit_status,Some(HitStatus::Verified{line:51,..})));
        assert!(apply(&mut v,WorkspaceCommand::BackToSearch));assert_eq!(v.start,PAGE);assert_eq!(v.location,Location::Root);
        Ok(())
    }
}
