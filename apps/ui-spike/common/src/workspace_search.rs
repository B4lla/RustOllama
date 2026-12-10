//! Explicit, bounded, disk-only search of an accepted F04 directory.
//! No filesystem watcher, arbitrary paths, persistent index, or write authority.
use ai_workspace::{Workspace, FileView, MAX_FILE};
use crate::{Key, Locale, Selection, InputMode, input::Input, search::Search, unicode, git_capture::escaped,
    workspace_view::Failure};
use std::{collections::VecDeque,sync::atomic::{AtomicBool,Ordering}};

const MAX_DIRECTORIES:usize=64;
const MAX_DEPTH:usize=12;
const MAX_ENTRIES:usize=8192;
// Charge MAX_FILE for every attempted read, including rejected binary/unsafe files.
// This deliberately conservative budget bounds total reads even if metadata changes.
const MAX_READ_BUDGET:usize=64*MAX_FILE;
const MAX_HITS:usize=1024;
const SNIPPET:usize=160;

#[derive(Clone,Debug)]
pub(crate) struct Hit{
    pub(crate) path:String,
    pub(crate) hash:String,
    pub(crate) line:usize,
    pub(crate) offset:usize,
    pub(crate) excerpt:String,
}
impl Hit{
    pub(crate) fn matches(&self,file:&FileView,query:&str)->bool{
        if file.offset!=0||file.total_bytes!=file.text.len()||file.sha256!=self.hash
            ||ai_workspace::digest(file.text.as_bytes())!=self.hash{return false;}
        let Some(end)=self.offset.checked_add(query.len())else{return false;};
        if file.text.get(self.offset..end)!=Some(query){return false;}
        file.text.as_bytes()[..self.offset].iter().filter(|&&b|b==b'\n').count()+1==self.line
    }
}
#[derive(Clone,Debug)]
pub(crate) struct Landing{pub(crate) hit:Hit,pub(crate) query:String}

pub(crate) struct Results{
    pub(crate) query:String,
    pub(crate) hits:Vec<Hit>,
    directories:usize,
    entries:usize,
    attempted:usize,
    files:usize,
    bytes:usize,
    skipped:usize,
    limited:bool,
}
fn tr(locale:Locale,en:&'static str,es:&'static str)->&'static str{match locale{Locale::En=>en,Locale::Es=>es}}
fn check(flag:&AtomicBool)->Result<(),Failure>{if flag.load(Ordering::Acquire){Err(Failure::Cancelled)}else{Ok(())}}
impl Results{
    pub(crate) fn summary(&self,locale:Locale)->Vec<String>{
        vec![
            format!("{}: {} · {} {}",tr(locale,"Disk-only literal search","Búsqueda literal solo en disco"),escaped(self.query.as_bytes(),256),
                self.hits.len(),tr(locale,"retained matches","coincidencias retenidas")),
            format!("{}: {} · {}: {} · {}: {} / {} · {}: {}",
                tr(locale,"Directories","Directorios"),self.directories,tr(locale,"Entries","Entradas"),self.entries,
                tr(locale,"Readable / attempted files","Archivos legibles / intentados"),self.files,self.attempted,
                tr(locale,"Text bytes","Bytes de texto"),self.bytes),
            format!("{}: {} · {}",tr(locale,"Excluded / unreadable / skipped entries","Entradas excluidas / ilegibles / omitidas"),
                self.skipped,if self.limited{tr(locale,"Partial: scan budget reached","Parcial: límite de búsqueda alcanzado")}
                    else{tr(locale,"Within bounded traversal; not a live snapshot","Dentro del recorrido acotado; no es una captura en vivo")}),
            tr(locale,"Open results reread the file and verify its hash and exact match. Retained drafts are not searched or overwritten; resume their tabs separately.",
                "Abrir un resultado relee el archivo y verifica su hash y coincidencia exacta. Los borradores retenidos no se buscan ni sobrescriben; continúa desde sus pestañas.").into(),
        ]
    }
}
pub(crate) fn scan(workspace:&Workspace,scope:Option<&str>,query:String,flag:&AtomicBool)->Result<Results,Failure>{
    Search::validate_query(&query).map_err(|_|Failure::Invalid)?;
    check(flag)?;
    let mut result=Results{query,hits:Vec::new(),directories:0,entries:0,attempted:0,files:0,bytes:0,skipped:0,limited:false};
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
            let mut offset=0usize;
            for (index,line) in file.text.split_inclusive('\n').enumerate(){
                check(flag)?;
                for (relative,matched) in line.match_indices(result.query.as_str()){
                    check(flag)?;
                    if result.hits.len()>=MAX_HITS{result.limited=true;break 'scan;}
                    let start=relative.saturating_sub(40);
                    let end=(relative+matched.len()).saturating_add(40).min(line.len()).min(start+SNIPPET);
                    let excerpt=escaped(&line.as_bytes()[start..end],SNIPPET);
                    result.hits.push(Hit{path:path.clone(),hash:file.sha256.clone(),line:index+1,offset:offset+relative,excerpt});
                }
                offset+=line.len();
            }
        }
        if result.entries>=MAX_ENTRIES&&!queue.is_empty(){result.limited=true;break;}
    }
    check(flag)?;
    Ok(result)
}

/// Reuse the bounded literal-query input while keeping the document caret separate.
pub(crate) struct QueryInput{input:Input,selection:Selection,rejected:bool}
impl Default for QueryInput{
    fn default()->Self{
        let mut input=Input::default();input.open(InputMode::Find);
        Self{input,selection:Selection::default(),rejected:false}
    }
}
impl QueryInput{
    pub(crate) fn valid(&self)->bool{Search::validate_query(&self.input.draft).is_ok()}
    pub(crate) fn query(&self)->String{self.input.draft.clone()}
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
        let hit=&r.hits[0];assert!(hit.matches(&w.read(&hit.path,0,MAX_FILE)?,"needle"));
        std::fs::write(root.join("src/a"),"other needle")?;
        assert!(!hit.matches(&w.read(&hit.path,0,MAX_FILE)?,"needle"));Ok(())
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
