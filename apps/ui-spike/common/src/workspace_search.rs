//! Explicit, bounded search of an accepted F04 directory with an optional retained-draft overlay.
//! No filesystem watcher, arbitrary paths, persistent index, or write authority.
use ai_workspace::{Workspace, FileView, MAX_FILE};
use crate::{Key, Locale, Selection, InputMode, input::Input, search::Search, unicode, git_capture::escaped,
    workspace_view::Failure};
use std::{borrow::Cow,collections::VecDeque,sync::atomic::{AtomicBool,Ordering}};
use unicode_segmentation::UnicodeSegmentation;

const MAX_DIRECTORIES:usize=64;
const MAX_DEPTH:usize=12;
const MAX_ENTRIES:usize=8192;
// Charge MAX_FILE for every attempted read, including rejected binary/unsafe files.
// This deliberately conservative budget bounds total reads even if metadata changes.
const MAX_READ_BUDGET:usize=64*MAX_FILE;
const MAX_HITS:usize=1024;
const SNIPPET:usize=160;

/// Literal matching policy; ASCII folding preserves original UTF-8 byte offsets.
#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) struct Query{
    text:String,
    pub(crate) ignore_ascii_case:bool,
    pub(crate) whole_word:bool,
    pub(crate) include_drafts:bool,
}
impl From<&str> for Query{
    fn from(text:&str)->Self{Self{text:text.to_owned(),ignore_ascii_case:false,whole_word:false,include_drafts:false}}
}
impl Query{
    fn normalized<'a>(&self,text:&'a str)->Cow<'a,str>{
        if self.ignore_ascii_case{Cow::Owned(text.to_ascii_lowercase())}else{Cow::Borrowed(text)}
    }
    fn boundaries(&self,line:&str)->Option<Vec<usize>>{
        self.whole_word.then(||line.split_word_bound_indices().map(|(i,_)|i)
            .chain(std::iter::once(line.len())).collect())
    }
    fn accepts(boundaries:Option<&[usize]>,start:usize,end:usize)->bool{
        boundaries.is_none_or(|b|b.binary_search(&start).is_ok()&&b.binary_search(&end).is_ok())
    }
    fn matches_at(&self,line:&str,start:usize)->bool{
        let Some(end)=start.checked_add(self.text.len())else{return false;};
        let Some(value)=line.get(start..end)else{return false;};
        let exact=if self.ignore_ascii_case{value.eq_ignore_ascii_case(&self.text)}else{value==self.text};
        exact&&Self::accepts(self.boundaries(line).as_deref(),start,end)
    }
    pub(crate) fn bytes(&self)->usize{self.text.len()}
    /// Recompute all nonoverlapping matches against one exact captured buffer,
    /// not merely the retained hit page. Never grow past the editor cap.
    fn replacement(&self,text:&str,value:&str)->Option<(String,usize,usize)>{
        if Search::validate_query(&self.text).is_err()||!crate::editor::supported(text)
            ||value.len()>crate::MAX_QUERY_BYTES||value.chars().any(char::is_control){return None;}
        let needle=self.normalized(&self.text);
        let mut next=String::new();let mut count=0usize;let mut changed=0usize;
        for line in text.split_inclusive('\n'){
            let normalized=self.normalized(line);
            let boundaries=self.boundaries(line);
            let mut last=0;
            for (at,m) in normalized.match_indices(needle.as_ref()){
                let end=at+m.len();
                if !Self::accepts(boundaries.as_deref(),at,end){continue;}
                let added=at-last+value.len();
                if added>crate::editor::MAX_BUFFER_BYTES.saturating_sub(next.len()){return None;}
                next.push_str(&line[last..at]);next.push_str(value);
                count+=1;if &line[at..end]!=value{changed+=1;}last=end;
            }
            if line.len()-last>crate::editor::MAX_BUFFER_BYTES.saturating_sub(next.len()){return None;}
            next.push_str(&line[last..]);
        }
        if changed==0||!crate::editor::supported(&next){return None;}
        Some((next,count,changed))
    }
    pub(crate) fn mode_label(&self,locale:Locale)->String{
        format!("{} · {}",if self.ignore_ascii_case{tr(locale,"Ignore ASCII case","Ignorar mayúsculas ASCII")}
            else{tr(locale,"Case sensitive","Distinguir mayúsculas")},
            if self.whole_word{tr(locale,"Whole word boundaries","Límites de palabra completa")}
            else{tr(locale,"Any substring","Cualquier subcadena")})
    }
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum Origin{Disk,Draft}

/// A bounded copy of an already retained in-memory document, not a permission grant.
pub(crate) struct DraftSnapshot{pub(crate) path:String,pub(crate) file:FileView}
pub(crate) struct ScanRequest{pub(crate) query:Query,pub(crate) drafts:Vec<DraftSnapshot>}

/// Exact observed editable file, retained only for an explicit batch review.
pub(crate) struct ReplaceCapture{pub(crate) path:String,pub(crate) file:FileView,pub(crate) origin:Origin}
pub(crate) struct Replacement{
    pub(crate) slot:usize,pub(crate) before:String,pub(crate) after:String,
    pub(crate) text:String,pub(crate) matches:usize,pub(crate) changed:usize,
}
impl ReplaceCapture{
    pub(crate) fn review(&self,slot:usize,query:&Query,value:&str)->Option<Replacement>{
        if self.file.offset!=0||self.file.total_bytes!=self.file.text.len()
            ||ai_workspace::digest(self.file.text.as_bytes())!=self.file.sha256{return None;}
        let (text,matches,changed)=query.replacement(&self.file.text,value)?;
        Some(Replacement{slot,before:self.file.sha256.clone(),after:ai_workspace::digest(text.as_bytes()),text,matches,changed})
    }
}
/// Batch selection has no authority until a separate confirm action.
pub(crate) struct Batch{
    pub(crate) input:QueryInput,pub(crate) selected:Vec<usize>,
    pub(crate) review:Option<Vec<Replacement>>,pub(crate) rejected:bool,pub(crate) return_start:usize,
}
impl Batch{
    pub(crate) fn new(return_start:usize)->Self{
        Self{input:QueryInput::default(),selected:Vec::new(),review:None,rejected:false,return_start}
    }
    pub(crate) fn toggle(&mut self,slot:usize){
        if let Some(i)=self.selected.iter().position(|&s|s==slot){self.selected.remove(i);}
        else{self.selected.push(slot);self.selected.sort_unstable();}
        self.rejected=false;
    }
}

#[derive(Clone,Debug)]
pub(crate) struct Hit{
    pub(crate) path:String,
    pub(crate) hash:String,
    pub(crate) line:usize,
    pub(crate) offset:usize,
    pub(crate) excerpt:String,
    pub(crate) origin:Origin,
}
impl Hit{
    pub(crate) fn matches(&self,file:&FileView,query:&Query)->bool{
        if file.offset!=0||file.total_bytes!=file.text.len()||file.sha256!=self.hash
            ||ai_workspace::digest(file.text.as_bytes())!=self.hash{return false;}
        let Some(prefix)=file.text.get(..self.offset)else{return false;};
        let Some(suffix)=file.text.get(self.offset..)else{return false;};
        let start=prefix.rfind('\n').map_or(0,|i|i+1);
        let end=self.offset+suffix.find('\n').map_or(suffix.len(),|i|i+1);
        prefix.as_bytes().iter().filter(|&&b|b==b'\n').count()+1==self.line
            &&query.matches_at(&file.text[start..end],self.offset-start)
    }
}
#[derive(Clone,Debug)]
pub(crate) struct Landing{pub(crate) hit:Hit,pub(crate) query:Query}

pub(crate) struct Results{
    pub(crate) query:Query,
    pub(crate) hits:Vec<Hit>,
    pub(crate) captures:Vec<ReplaceCapture>,
    capture_omitted:usize,
    directories:usize,
    entries:usize,
    attempted:usize,
    files:usize,
    bytes:usize,
    skipped:usize,
    limited:bool,
    draft_captures:usize,
    draft_files:usize,
    draft_bytes:usize,
}
fn tr(locale:Locale,en:&'static str,es:&'static str)->&'static str{match locale{Locale::En=>en,Locale::Es=>es}}
fn check(flag:&AtomicBool)->Result<(),Failure>{if flag.load(Ordering::Acquire){Err(Failure::Cancelled)}else{Ok(())}}
impl Results{
    fn capture(&mut self,path:&str,file:&FileView,origin:Origin){
        if self.captures.len()>=crate::MAX_TABS||!crate::editor::supported(&file.text)
            ||file.offset!=0||file.total_bytes!=file.text.len(){
            self.capture_omitted+=1;return;
        }
        self.captures.push(ReplaceCapture{path:path.to_owned(),origin,file:FileView{
            offset:0,total_bytes:file.total_bytes,text:file.text.clone(),sha256:file.sha256.clone()}});
    }
    pub(crate) fn summary(&self,locale:Locale)->Vec<String>{
        vec![
            format!("{}: {} · {} {}",if self.query.include_drafts{
                tr(locale,"Literal search with retained drafts","Búsqueda literal con borradores retenidos")
            }else{tr(locale,"Disk-only literal search","Búsqueda literal solo en disco")},escaped(self.query.text.as_bytes(),256),
                self.hits.len(),tr(locale,"retained matches","coincidencias retenidas")),
            self.query.mode_label(locale),
            format!("{}: {} · {}: {}",tr(locale,"Captured editable replacement candidates","Candidatos de reemplazo editables capturados"),
                self.captures.len(),tr(locale,"Other matched files not captured","Otros archivos con coincidencias no capturados"),self.capture_omitted),
            format!("{}: {} · {}: {} · {}: {} / {} · {}: {}",
                tr(locale,"Directories","Directorios"),self.directories,tr(locale,"Entries","Entradas"),self.entries,
                tr(locale,"Readable / attempted files","Archivos legibles / intentados"),self.files,self.attempted,
                tr(locale,"Text bytes","Bytes de texto"),self.bytes),
            format!("{}: {} · {}",tr(locale,"Excluded / unreadable / skipped entries","Entradas excluidas / ilegibles / omitidas"),
                self.skipped,if self.limited{tr(locale,"Partial: scan budget reached","Parcial: límite de búsqueda alcanzado")}
                    else{tr(locale,"Within bounded traversal; not a live snapshot","Dentro del recorrido acotado; no es una captura en vivo")}),
            if self.query.include_drafts{
                format!("{}: {} / {} · {}: {} · {}: {}",
                    tr(locale,"Drafts visited / captured in scope","Borradores visitados / capturados en ámbito"),self.draft_files,self.draft_captures,
                    tr(locale,"Draft text bytes","Bytes de borradores"),self.draft_bytes,
                    tr(locale,"Unvisited draft captures","Capturas de borrador no visitadas"),self.draft_captures.saturating_sub(self.draft_files))
            }else{
                tr(locale,"Retained drafts are not searched; resume their tabs separately.",
                    "Los borradores retenidos no se buscan; continúa desde sus pestañas.").into()
            },
            tr(locale,"Disk hits reread the file; draft hits verify the retained buffer. Neither authorizes writes. Changed draft hits require a fresh search.",
                "Las coincidencias de disco releen el archivo; las de borrador verifican el buffer retenido. Ninguna autoriza escrituras. Los borradores cambiados requieren repetir la búsqueda.").into(),
        ]
    }
}
fn in_scope(path:&str,scope:Option<&str>)->bool{
    scope.is_none_or(|parent|path.strip_prefix(parent).is_some_and(|rest|rest.starts_with('/')))
}

/// Keep the same matching and output budget for disk and draft observations.
fn collect_hits(result:&mut Results,path:&str,file:&FileView,origin:Origin,needle:&str,flag:&AtomicBool)->Result<bool,Failure>{
    let mut offset=0usize;
    for (index,line) in file.text.split_inclusive('\n').enumerate(){
        check(flag)?;
        let normalized=result.query.normalized(line);
        let mut candidates=normalized.match_indices(needle).peekable();
        if candidates.peek().is_none(){offset+=line.len();continue;}
        let boundaries=result.query.boundaries(line);
        check(flag)?;
        for (relative,matched) in candidates{
            check(flag)?;
            if !Query::accepts(boundaries.as_deref(),relative,relative+matched.len()){continue;}
            if result.hits.len()>=MAX_HITS{result.limited=true;return Ok(false);}
            let start=relative.saturating_sub(40);
            let end=(relative+matched.len()).saturating_add(40).min(line.len()).min(start+SNIPPET);
            let excerpt=escaped(&line.as_bytes()[start..end],SNIPPET);
            result.hits.push(Hit{path:path.to_owned(),hash:file.sha256.clone(),line:index+1,offset:offset+relative,excerpt,origin});
        }
        offset+=line.len();
    }
    Ok(true)
}

#[cfg(test)]
fn scan(workspace:&Workspace,scope:Option<&str>,query:Query,flag:&AtomicBool)->Result<Results,Failure>{
    scan_with_drafts(workspace,scope,&ScanRequest{query,drafts:Vec::new()},flag)
}
pub(crate) fn scan_with_drafts(workspace:&Workspace,scope:Option<&str>,request:&ScanRequest,flag:&AtomicBool)->Result<Results,Failure>{
    let query=request.query.clone();
    Search::validate_query(&query.text).map_err(|_|Failure::Invalid)?;
    check(flag)?;
    // Validate the bounded handoff before any traversal. Paths are identities from
    // retained drafts; only a subsequently accepted F04 file listing may select them.
    if request.drafts.len()>crate::MAX_TABS||(!query.include_drafts&&!request.drafts.is_empty()){
        return Err(Failure::Invalid);
    }
    for (index,draft) in request.drafts.iter().enumerate(){
        check(flag)?;
        let file=&draft.file;
        if draft.path.is_empty()||request.drafts[..index].iter().any(|d|d.path==draft.path)
            ||file.offset!=0||file.total_bytes!=file.text.len()||file.total_bytes>crate::editor::MAX_BUFFER_BYTES
            ||ai_workspace::digest(file.text.as_bytes())!=file.sha256{return Err(Failure::Invalid);}
    }
    let needle=query.normalized(&query.text).into_owned();
    let draft_captures=request.drafts.iter().filter(|d|in_scope(&d.path,scope)).count();
    let mut result=Results{query,hits:Vec::new(),captures:Vec::new(),capture_omitted:0,directories:0,entries:0,attempted:0,files:0,bytes:0,skipped:0,limited:false,
        draft_captures,draft_files:0,draft_bytes:0};
    let mut queue=VecDeque::from([(scope.map(str::to_owned),0usize)]);
    'scan:while let Some((directory,depth))=queue.pop_front(){
        check(flag)?;
        if result.directories>=MAX_DIRECTORIES{result.limited=true;break;}
        result.directories+=1;
        let listing=match workspace.list(directory.as_deref()){
            Ok(listing)=>listing,
            Err(error)=>{
                // Failure of the explicitly chosen scope is not a zero-result search.
                if result.directories==1{return Err(error.into());}
                result.skipped+=1;
                if matches!(error,ai_workspace::Error::Limit){result.limited=true;}
                continue;
            }
        };
        check(flag)?;
        result.skipped+=listing.skipped;
        if listing.skipped>MAX_ENTRIES.saturating_sub(result.entries){
            result.entries=MAX_ENTRIES;result.limited=true;break;
        }
        result.entries+=listing.skipped;
        for entry in listing.entries{
            check(flag)?;
            if result.entries>=MAX_ENTRIES{result.limited=true;break 'scan;}
            result.entries+=1;
            let path=directory.as_ref().map_or_else(||entry.name.clone(),|parent|format!("{parent}/{}",entry.name));
            if entry.directory{
                if depth>=MAX_DEPTH||result.directories+queue.len()>=MAX_DIRECTORIES{
                    result.skipped+=1;result.limited=true;
                }else{queue.push_back((Some(path),depth+1));}
                continue;
            }
            // Prefer a captured draft to the disk contents of the same accepted
            // logical path, even when the file's disk size has since changed.
            if let Some(draft)=request.drafts.iter().find(|d|d.path==path){
                result.draft_files+=1;
                result.draft_bytes+=draft.file.total_bytes;
                let before=result.hits.len();
                let more=collect_hits(&mut result,&path,&draft.file,Origin::Draft,&needle,flag)?;
                if result.hits.len()>before{result.capture(&path,&draft.file,Origin::Draft);}
                if !more{break 'scan;}
                continue;
            }
            if entry.bytes.map_or(true,|bytes|bytes>MAX_FILE as u64){result.skipped+=1;continue;}
            if result.attempted>=MAX_READ_BUDGET/MAX_FILE{
                result.limited=true;break 'scan;
            }
            result.attempted+=1;
            let file=match workspace.read(&path,0,MAX_FILE){
                Ok(file)=>file,Err(_)=>{result.skipped+=1;continue;}
            };
            check(flag)?;
            result.files+=1;result.bytes+=file.total_bytes;
            let before=result.hits.len();
            let more=collect_hits(&mut result,&path,&file,Origin::Disk,&needle,flag)?;
            if result.hits.len()>before{result.capture(&path,&file,Origin::Disk);}
            if !more{break 'scan;}
        }
        if result.entries>=MAX_ENTRIES&&!queue.is_empty(){result.limited=true;break;}
    }
    check(flag)?;
    Ok(result)
}

/// Reuse the bounded literal-query input while keeping the document caret separate.
pub(crate) struct QueryInput{input:Input,selection:Selection,rejected:bool,ignore_ascii_case:bool,whole_word:bool,include_drafts:bool}
impl Default for QueryInput{
    fn default()->Self{
        let mut input=Input::default();input.open(InputMode::Find);
        Self{input,selection:Selection::default(),rejected:false,ignore_ascii_case:false,whole_word:false,include_drafts:false}
    }
}
impl QueryInput{
    pub(crate) fn valid(&self)->bool{Search::validate_query(&self.input.draft).is_ok()}
    pub(crate) fn query(&self)->String{self.input.draft.clone()}
    /// Seed only a valid single-line selection; never truncate or silently
    /// transform text. Select the seed so typing can replace it.
    pub(crate) fn from_editor_selection(selected:Option<&str>)->Self{
        let mut input=Self::default();input.include_drafts=true;
        if let Some(text)=selected.filter(|s|Search::validate_query(s).is_ok()){
            input.input.draft=text.to_owned();
            input.selection=Selection{anchor:0,head:text.len()};
        }
        input
    }
    pub(crate) fn from_query(query:&Query)->Self{
        let mut input=Self::default();
        input.input.draft=query.text.clone();
        input.selection=Selection::collapsed(query.text.len());
        input.ignore_ascii_case=query.ignore_ascii_case;
        input.whole_word=query.whole_word;
        input.include_drafts=query.include_drafts;
        input
    }
    pub(crate) fn request(&self)->Query{Query{text:self.query(),ignore_ascii_case:self.ignore_ascii_case,whole_word:self.whole_word,include_drafts:self.include_drafts}}
    pub(crate) fn ignore_ascii_case(&self)->bool{self.ignore_ascii_case}
    pub(crate) fn whole_word(&self)->bool{self.whole_word}
    pub(crate) fn toggle_ascii_case(&mut self){self.ignore_ascii_case=!self.ignore_ascii_case;}
    pub(crate) fn toggle_whole_word(&mut self){self.whole_word=!self.whole_word;}
    pub(crate) fn include_drafts(&self)->bool{self.include_drafts}
    pub(crate) fn toggle_drafts(&mut self){self.include_drafts=!self.include_drafts;}
    pub(crate) fn selected(&self)->Option<String>{
        let range=self.selection.range();
        if range.is_empty(){return None;}
        self.input.draft.get(range).map(str::to_owned)
    }
    pub(crate) fn caption(&self)->String{
        let text=self.input.draft.as_bytes();let at=self.selection.head;
        format!("{} │ {}",escaped(&text[..at],256),escaped(&text[at..],256))
    }
    pub(crate) fn rejected(&self)->bool{self.rejected}
    pub(crate) fn key(&mut self,key:Key<'_>)->bool{
        let text=self.input.draft.as_str();let old=self.selection;
        if !old.valid(text){return false;}
        let (range,value)=match key{
            Key::SelectAll=>{self.selection=Selection{anchor:0,head:text.len()};return self.selection!=old;}
            Key::Move(motion,extend)=>{self.selection=old.moved(text,motion,extend);return self.selection!=old;}
            Key::Insert(value)|Key::Paste(value)=>(old.range(),value),
            Key::Backspace|Key::Delete=>(old.deletion(text,key==Key::Backspace),""),
            Key::DeleteWordBackward|Key::DeleteWordForward=>(old.word_deletion(text,key==Key::DeleteWordBackward),""),
            Key::Cut if !old.range().is_empty()=>(old.range(),""),
            _=>return false,
        };
        let at=range.start+value.len();
        match self.input.replace_range(range,value){
            Ok(changed)=>{
                self.selection=Selection::collapsed(unicode::ceil(&self.input.draft,at));
                let rejected=std::mem::take(&mut self.rejected);
                changed||self.selection!=old||rejected
            }
            Err(_)=>{self.rejected=true;true}
        }
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    fn setup()->std::io::Result<(tempfile::TempDir,std::path::PathBuf,std::path::PathBuf)>{
        let t=tempfile::tempdir()?;let root=t.path().join("source");let control=t.path().join("control");
        std::fs::create_dir(&root)?;std::fs::create_dir(&control)?;Ok((t,root,control))
    }
    #[test]
    fn scoped_results_have_exact_unicode_offsets_and_ignore_excluded_paths()->Result<(),Box<dyn std::error::Error>>{
        let (_t,root,control)=setup()?;
        for dir in ["src","src/deep","src/target","other"]{std::fs::create_dir(root.join(dir))?;}
        std::fs::write(root.join("src/a"),"é needle\r\nneedle")?;
        std::fs::write(root.join("src/deep/b"),"needle")?;
        std::fs::write(root.join("src/target/no"),"needle")?;
        std::fs::write(root.join("other/no"),"needle")?;
        std::fs::write(root.join("src/binary"),b"needle\0")?;
        let w=Workspace::open(&root,&control)?;
        let r=scan(&w,Some("src"),"needle".into(),&AtomicBool::new(false)).map_err(|e|format!("{e:?}"))?;
        assert_eq!(r.hits.len(),3);assert_eq!(r.hits[0].offset,3);assert_eq!(r.hits[1].line,2);
        assert_eq!(r.files,2);assert!(r.skipped>=2);
        let hit=&r.hits[0];assert!(hit.matches(&w.read(&hit.path,0,MAX_FILE)?,&Query::from("needle")));
        std::fs::write(root.join("src/a"),"other needle")?;
        assert!(!hit.matches(&w.read(&hit.path,0,MAX_FILE)?,&Query::from("needle")));Ok(())
    }
    #[test]
    fn bounded_hits_and_cancel_do_not_return_unlimited_or_partial_cancelled_data()->Result<(),Box<dyn std::error::Error>>{
        let (_t,root,control)=setup()?;std::fs::write(root.join("a"),"x ".repeat(MAX_HITS+1))?;
        let w=Workspace::open(&root,&control)?;
        let r=scan(&w,None,"x".into(),&AtomicBool::new(false)).map_err(|e|format!("{e:?}"))?;
        assert_eq!(r.hits.len(),MAX_HITS);assert!(r.limited);
        assert!(matches!(scan(&w,None,"x".into(),&AtomicBool::new(true)),Err(Failure::Cancelled)));
        assert!(matches!(scan(&w,None,"\n".into(),&AtomicBool::new(false)),Err(Failure::Invalid)));Ok(())
    }
    #[test]
    fn depth_and_failed_scope_are_explicit()->Result<(),Box<dyn std::error::Error>>{
        let (_t,root,control)=setup()?;
        let mut dir=root.clone();
        for _ in 0..MAX_DEPTH+2{dir.push("d");std::fs::create_dir(&dir)?;}
        std::fs::write(dir.join("a"),"needle")?;
        let w=Workspace::open(&root,&control)?;
        let r=scan(&w,None,"needle".into(),&AtomicBool::new(false)).map_err(|e|format!("{e:?}"))?;
        assert!(r.limited);assert!(r.hits.is_empty());
        assert!(scan(&w,Some("missing"),"needle".into(),&AtomicBool::new(false)).is_err());Ok(())
    }
    #[test]
    fn read_attempt_budget_limits_scan_even_for_small_files()->Result<(),Box<dyn std::error::Error>>{
        let (_t,root,control)=setup()?;
        for i in 0..65{std::fs::write(root.join(format!("{i:02}")),"needle")?;}
        let w=Workspace::open(&root,&control)?;
        let r=scan(&w,None,"needle".into(),&AtomicBool::new(false)).map_err(|e|format!("{e:?}"))?;
        assert_eq!(r.attempted,MAX_READ_BUDGET/MAX_FILE);assert_eq!(r.hits.len(),64);assert!(r.limited);Ok(())
    }
    #[test]
    fn query_input_bounds_and_unicode_selection(){
        let mut q=QueryInput::default();
        assert!(!q.valid());assert!(q.key(Key::Paste("é needle")));
        assert!(q.key(Key::SelectAll));assert_eq!(q.selected().as_deref(),Some("é needle"));
        assert!(q.key(Key::Paste("\n")));assert!(q.rejected());assert_eq!(q.query(),"é needle");
        assert!(q.key(Key::Insert("new")));assert!(q.valid());assert_eq!(q.query(),"new");
    }
}

#[cfg(test)]
mod matching_tests{
    use super::*;
    #[test]
    fn ascii_case_preserves_utf8_offsets_and_does_not_fold_non_ascii()->Result<(),Box<dyn std::error::Error>>{
        let t=tempfile::tempdir()?;let root=t.path().join("root");let control=t.path().join("control");
        std::fs::create_dir(&root)?;std::fs::create_dir(&control)?;
        std::fs::write(root.join("a"),"é NEEDLE needle\r\nÉ needle")?;
        let w=Workspace::open(&root,&control)?;
        let q=Query{text:"needle".into(),ignore_ascii_case:true,whole_word:false,include_drafts:false};
        let r=scan(&w,None,q.clone(),&AtomicBool::new(false)).map_err(|e|format!("{e:?}"))?;
        assert_eq!(r.hits.iter().map(|h|(h.line,h.offset)).collect::<Vec<_>>(),vec![(1,3),(1,10),(2,21)]);
        let file=w.read("a",0,MAX_FILE)?;
        assert!(r.hits.iter().all(|h|h.matches(&file,&q)));
        assert!(!r.hits[0].matches(&file,&Query::from("needle")));
        let accented=Query{text:"é".into(),ignore_ascii_case:true,whole_word:false,include_drafts:false};
        let r=scan(&w,None,accented,&AtomicBool::new(false)).map_err(|e|format!("{e:?}"))?;
        assert_eq!(r.hits.len(),1);Ok(())
    }
    #[test]
    fn word_boundaries_reject_embedded_and_combining_matches(){
        let q=Query{text:"needle".into(),ignore_ascii_case:true,whole_word:true,include_drafts:false};
        for (line,at,expected) in [("NEEDLE!",0,true),("xneedle",1,false),("needle_x",0,false),
            ("needle\u{301}",0,false),("é needle",3,true),("needle\r\n",0,true),("x needle y",2,true)]{
            assert_eq!(q.matches_at(line,at),expected,"{line:?}");
        }
        assert!(!q.matches_at("é needle",1));
        assert!(!q.matches_at("needle",usize::MAX));
    }
    #[test]
    fn whole_word_scan_and_reread_use_same_policy()->Result<(),Box<dyn std::error::Error>>{
        let t=tempfile::tempdir()?;let root=t.path().join("root");let control=t.path().join("control");
        std::fs::create_dir(&root)?;std::fs::create_dir(&control)?;
        std::fs::write(root.join("a"),"needle needle_x NEEDLE\nneedle\u{301} needle.")?;
        let w=Workspace::open(&root,&control)?;
        let q=Query{text:"needle".into(),ignore_ascii_case:true,whole_word:true,include_drafts:false};
        let r=scan(&w,None,q.clone(),&AtomicBool::new(false)).map_err(|e|format!("{e:?}"))?;
        assert_eq!(r.hits.len(),3);
        let file=w.read("a",0,MAX_FILE)?;
        assert!(r.hits.iter().all(|h|h.matches(&file,&q)));
        let forged=Hit{path:"a".into(),hash:file.sha256.clone(),line:1,offset:7,excerpt:String::new(),origin:Origin::Disk};
        assert!(!forged.matches(&file,&q));Ok(())
    }
    #[test]
    fn query_reopen_preserves_modes_text_and_independent_selection(){
        let mut input=QueryInput::default();
        assert!(input.key(Key::Paste("é needle")));
        input.toggle_ascii_case();input.toggle_whole_word();
        let q=input.request();let mut reopened=QueryInput::from_query(&q);
        assert_eq!(reopened.request(),q);assert!(reopened.selected().is_none());
        assert!(reopened.key(Key::SelectAll));assert!(reopened.key(Key::Paste("other")));
        reopened.toggle_whole_word();
        assert_eq!(input.request(),q);assert!(!reopened.whole_word());
        assert!(reopened.ignore_ascii_case());
    }
}

#[cfg(test)]
mod overlay_tests{
    use super::*;
    fn snapshot(path:&str,text:&str)->DraftSnapshot{
        DraftSnapshot{path:path.into(),file:FileView{offset:0,total_bytes:text.len(),text:text.into(),
            sha256:ai_workspace::digest(text.as_bytes())}}
    }
    fn setup()->Result<(tempfile::TempDir,Workspace),Box<dyn std::error::Error>>{
        let t=tempfile::tempdir()?;let root=t.path().join("root");let control=t.path().join("control");
        std::fs::create_dir(&root)?;std::fs::create_dir(&control)?;
        std::fs::create_dir(root.join("src"))?;std::fs::create_dir(root.join("src2"))?;
        std::fs::write(root.join("src/a"),"needle disk")?;
        std::fs::write(root.join("src/b"),"needle untouched")?;
        std::fs::write(root.join("src2/c"),"needle outside")?;
        let w=Workspace::open(&root,&control)?;Ok((t,w))
    }
    fn request(drafts:Vec<DraftSnapshot>)->ScanRequest{
        let mut query=Query::from("needle");query.include_drafts=true;
        ScanRequest{query,drafts}
    }
    #[test]
    fn overlay_replaces_disk_and_keeps_scope_component_boundary()->Result<(),Box<dyn std::error::Error>>{
        let (_t,w)=setup()?;
        let req=request(vec![snapshot("src/a","é needle unsaved"),snapshot("src2/c","needle outside draft")]);
        let result=scan_with_drafts(&w,Some("src"),&req,&AtomicBool::new(false)).map_err(|e|format!("{e:?}"))?;
        assert_eq!(result.hits.len(),2);assert_eq!(result.draft_files,1);assert_eq!(result.draft_captures,1);
        assert_eq!(result.attempted,1);assert_eq!(result.files,1);
        assert_eq!(result.hits[0].origin,Origin::Draft);assert_eq!(result.hits[0].offset,3);
        assert!(result.hits[0].matches(&req.drafts[0].file,&req.query));
        assert_eq!(result.hits[1].origin,Origin::Disk);
        assert!(!result.hits[0].matches(&w.read("src/a",0,MAX_FILE)?,&req.query));Ok(())
    }
    #[test]
    fn removed_match_never_falls_back_to_disk_and_unlisted_capture_is_reported()->Result<(),Box<dyn std::error::Error>>{
        let (_t,w)=setup()?;
        let req=request(vec![snapshot("src/a","removed"),snapshot("src/missing","needle phantom")]);
        let result=scan_with_drafts(&w,Some("src"),&req,&AtomicBool::new(false)).map_err(|e|format!("{e:?}"))?;
        assert_eq!(result.hits.len(),1);assert_eq!(result.hits[0].path,"src/b");
        assert_eq!(result.draft_captures,2);assert_eq!(result.draft_files,1);Ok(())
    }
    #[test]
    fn overlay_validates_handoff_and_rejects_duplicate_or_bad_hash()->Result<(),Box<dyn std::error::Error>>{
        let (_t,w)=setup()?;
        let flag=AtomicBool::new(false);
        let req=request(vec![snapshot("src/a","needle"),snapshot("src/a","other")]);
        assert!(matches!(scan_with_drafts(&w,None,&req,&flag),Err(Failure::Invalid)));
        let mut req=request(vec![snapshot("src/a","needle")]);
        req.drafts[0].file.sha256="invalid".into();
        assert!(matches!(scan_with_drafts(&w,None,&req,&flag),Err(Failure::Invalid)));
        let mut req=request(vec![snapshot("src/a","needle")]);req.query.include_drafts=false;
        assert!(matches!(scan_with_drafts(&w,None,&req,&flag),Err(Failure::Invalid)));Ok(())
    }
    #[test]
    fn overlay_shares_hit_budget_and_cancellation()->Result<(),Box<dyn std::error::Error>>{
        let (_t,w)=setup()?;
        let req=request(vec![snapshot("src/a",&"needle ".repeat(MAX_HITS+1))]);
        let result=scan_with_drafts(&w,Some("src"),&req,&AtomicBool::new(false)).map_err(|e|format!("{e:?}"))?;
        assert_eq!(result.hits.len(),MAX_HITS);assert!(result.limited);
        assert!(result.hits.iter().all(|h|h.origin==Origin::Draft));
        assert!(matches!(scan_with_drafts(&w,None,&req,&AtomicBool::new(true)),Err(Failure::Cancelled)));Ok(())
    }
    #[test]
    fn repeated_query_keeps_overlay_option(){
        let mut input=QueryInput::default();assert!(!input.include_drafts());
        assert!(input.key(Key::Paste("needle")));input.toggle_drafts();
        let mut next=QueryInput::from_query(&input.request());
        assert!(next.include_drafts());next.toggle_drafts();
        assert!(!next.include_drafts());assert!(input.include_drafts());
    }
}

#[cfg(test)]
mod editor_seed_tests{
    use super::*;
    #[test]
    fn editor_seed_accepts_exact_unicode_and_replaces_selection(){
        let mut input=QueryInput::from_editor_selection(Some("é needle"));
        assert!(input.include_drafts());assert!(input.valid());
        assert_eq!(input.selected().as_deref(),Some("é needle"));
        assert!(input.key(Key::Insert("x")));assert_eq!(input.query(),"x");
    }
    #[test]
    fn editor_seed_never_truncates_or_imports_multiline_selection(){
        let long="x".repeat(crate::MAX_QUERY_BYTES+1);
        for value in [None,Some(""),Some("a\nb"),Some("a\tb"),Some(long.as_str())]{
            let input=QueryInput::from_editor_selection(value);
            assert!(input.include_drafts());assert!(!input.valid());assert_eq!(input.query(),"");
            assert!(input.selected().is_none());
        }
    }
}

#[cfg(test)]
mod replacement_tests{
    use super::*;
    #[test]
    fn replacement_obeys_case_word_and_original_crlf(){
        let mut q=Query::from("needle");q.ignore_ascii_case=true;q.whole_word=true;
        assert_eq!(q.replacement("é NEEDLE needle_x\r\nneedle!","X"),
            Some(("é X needle_x\r\nX!".into(),2,2)));
        assert_eq!(q.replacement("NEEDLE needle","needle"),Some(("needle needle".into(),2,1)));
        assert_eq!(q.replacement("needle needle",""),Some((" ".into(),2,2)));
        assert!(q.replacement("needle_x","x").is_none());
    }
    #[test]
    fn replacement_rejects_noop_control_and_overflow(){
        let q=Query::from("x");
        assert!(q.replacement("x","x").is_none());
        assert!(q.replacement("x","\n").is_none());
        assert!(q.replacement("x",&"a".repeat(crate::MAX_QUERY_BYTES+1)).is_none());
        let text="x\n".repeat(crate::MAX_BUFFER_BYTES/2);
        assert!(q.replacement(&text,"xx").is_none());
        assert!(q.replacement(&"x".repeat(crate::MAX_LINE_BYTES),"xx").is_none());
    }
    #[test]
    fn capture_budget_and_full_file_replacement_independent_of_hit_cap()->Result<(),Box<dyn std::error::Error>>{
        let t=tempfile::tempdir()?;let root=t.path().join("root");let control=t.path().join("control");
        std::fs::create_dir(&root)?;std::fs::create_dir(&control)?;
        std::fs::write(root.join("a"),"x\n".repeat(MAX_HITS+1))?;
        let w=Workspace::open(&root,&control)?;
        let results=scan(&w,None,Query::from("x"),&AtomicBool::new(false)).map_err(|e|format!("{e:?}"))?;
        assert!(results.limited);assert_eq!(results.hits.len(),MAX_HITS);assert_eq!(results.captures.len(),1);
        let plan=results.captures[0].review(0,&results.query,"y").ok_or("missing plan")?;
        assert_eq!(plan.changed,MAX_HITS+1);assert_eq!(plan.text,"y\n".repeat(MAX_HITS+1));Ok(())
    }
    #[test]
    fn replacement_candidates_bound_retained_text_and_report_omissions()->Result<(),Box<dyn std::error::Error>>{
        let t=tempfile::tempdir()?;let root=t.path().join("root");let control=t.path().join("control");
        std::fs::create_dir(&root)?;std::fs::create_dir(&control)?;
        for i in 0..crate::MAX_TABS+2{std::fs::write(root.join(format!("{i:02}")),"needle")?;}
        let w=Workspace::open(&root,&control)?;
        let results=scan(&w,None,Query::from("needle"),&AtomicBool::new(false)).map_err(|e|format!("{e:?}"))?;
        assert_eq!(results.captures.len(),crate::MAX_TABS);assert_eq!(results.capture_omitted,2);Ok(())
    }
}
