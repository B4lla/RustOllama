//! Single in-memory workspace draft, separate from fixture tabs and source writes.
//! The baseline is the captured hash, not an authorization or live filesystem claim.
use crate::{Key, Locale, Selection, EditCommand, InputMode, Motion, Text, editor::{self, Buffer, Loaded},
    input::{self, Input, ReplacementReview}, search::Search,
    git_capture::escaped, unicode, workspace_view::Preview, code_view::{CodeLine,Language,Syntax}};
use ai_workspace::{digest, FileView};
use std::sync::atomic::AtomicBool;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum External { Unknown, Matches, Changed(String), Unavailable }
/// Complete staged edit including its single undo entry and preview.
pub(crate) struct PreparedBatch{buffer:Buffer,preview:Preview}
pub(crate) struct Draft {
    buffer:Buffer,
    selection:Selection,
    preferred_column:Option<usize>,
    input:Input,
    query_selection:Selection,
    search:Option<Search>,
    code:Option<Syntax>,
    collapsed:Vec<usize>,
    pub(crate) baseline_hash:String,
    pub(crate) preview:Preview,
    pub(crate) show_original:bool,
    pub(crate) discard_review:bool,
    pub(crate) external:External,
    rejected:bool,
}
fn tr(locale:Locale,en:&'static str,es:&'static str)->&'static str {
    match locale{Locale::En=>en,Locale::Es=>es}
}
fn preview(buffer:&Buffer)->Option<Preview>{
    let text=buffer.text();
    Preview::build(FileView{sha256:digest(text.as_bytes()),total_bytes:text.len(),offset:0,text:text.to_owned()},
        &AtomicBool::new(false)).ok()
}
impl Draft {
    pub(crate) fn eligible(original:&Preview)->bool{
        original.file.total_bytes<=editor::MAX_BUFFER_BYTES && editor::supported(&original.file.text)
    }
    pub(crate) fn new(original:&Preview)->Option<Self>{
        if digest(original.file.text.as_bytes())!=original.file.sha256{return None;}
        let Loaded::Text(text)=editor::classify(original.file.text.as_bytes().to_vec())else{return None;};
        let buffer=Buffer::new(text);
        let preview=preview(&buffer)?;
        Some(Self{buffer,selection:Selection::default(),preferred_column:None,input:Input::default(),query_selection:Selection::default(),search:None,code:None,collapsed:Vec::new(),baseline_hash:original.file.sha256.clone(),
            preview,show_original:false,discard_review:false,external:External::Unknown,rejected:false})
    }
    pub(crate) fn rebased(base:&Preview,text:&str)->Option<Self>{
        let mut next=Self::new(base)?;
        let len=next.buffer.text().len();
        if next.buffer.replace(0..len,text).is_err(){return None;}
        if !next.refresh(){return None;}
        Some(next)
    }
    pub(crate) fn dirty(&self)->bool{self.buffer.dirty()}
    pub(crate) fn prepare_batch(&self,before:&str,after:&str,text:&str)->Option<PreparedBatch>{
        if self.input_active()||self.discard_review||self.preview.file.sha256!=before
            ||digest(self.buffer.text().as_bytes())!=before||digest(text.as_bytes())!=after{return None;}
        let mut buffer=self.buffer.clone();
        let len=buffer.text().len();
        if buffer.replace(0..len,text)!=Ok(true){return None;}
        let preview=preview(&buffer)?;
        Some(PreparedBatch{buffer,preview})
    }
    pub(crate) fn install_batch(&mut self,prepared:PreparedBatch){
        self.buffer=prepared.buffer;self.preview=prepared.preview;
        self.selection=Selection::default();self.preferred_column=None;self.show_original=false;
        self.clear_search();self.refresh_code();
    }
    pub(crate) fn head(&self)->usize{self.selection.head}
    // The raw byte preview is always available. Only opt-in supported drafts
    // use lexical rendering; bare carriage returns and other controls
    // cannot enter a native code row.
    fn code_safe(text:&str)->bool{
        text.bytes().enumerate().all(|(i,b)|b!=b'\r'||text.as_bytes().get(i+1)==Some(&b'\n'))
            &&!text.chars().any(|c|c.is_control()&&!matches!(c,'\t'|'\r'|'\n'))
    }
    pub(crate) fn code_enabled(&self)->bool{self.code.is_some()}
    pub(crate) fn code_language(&self)->Option<Language>{self.code.as_ref().map(Syntax::language)}
    pub(crate) fn code_limited(&self)->bool{self.code.as_ref().is_some_and(Syntax::limited)}
    pub(crate) fn can_toggle_code(&self)->bool{
        self.code_enabled()||Self::code_safe(self.buffer.text())
    }
    pub(crate) fn toggle_code(&mut self,language:Language)->bool{
        if self.input_active()||!self.can_toggle_code(){return false;}
        self.collapsed.clear();
        self.code=if self.code.is_some(){None}else{Some(Syntax::build_for(self.buffer.text(),language))};
        true
    }
    fn refresh_code(&mut self){
        self.collapsed.clear();
        if let Some(language)=self.code_language(){
            self.code=Self::code_safe(self.buffer.text()).then(||Syntax::build_for(self.buffer.text(),language));
        }
    }
    pub(crate) fn code_count(&self)->usize{self.buffer.line_count()}
    pub(crate) fn code_caret(&self)->usize{self.buffer.line_number(self.head()).saturating_sub(1)}
    pub(crate) fn code_hidden(&self,index:usize)->bool{
        self.code.as_ref().is_some_and(|s|s.hiding(&self.collapsed,index+1))
    }
    pub(crate) fn code_adjacent_page(&self,start:usize,forward:bool,size:usize)->Option<usize>{
        self.code.as_ref()?.adjacent_page_with_size(&self.collapsed,start,self.code_count(),forward,size)
    }
    pub(crate) fn reveal_code_selection(&mut self){
        let Some(syntax)=&self.code else{return;};
        let range=self.selection.range();
        let first=self.buffer.line_number(range.start);
        let last=self.buffer.line_number(range.end);
        self.collapsed.retain(|&line|!syntax.fold(line).is_some_and(|f|first<=f.end&&last>f.start));
    }
    fn can_collapse(&self,start:usize,end:usize)->bool{
        let r=self.selection.range();
        !(self.buffer.line_number(r.start)<=end&&self.buffer.line_number(r.end)>start)
    }
    pub(crate) fn can_toggle_fold(&self,line:usize)->bool{
        self.code.as_ref().and_then(|s|s.fold(line)).is_some_and(|f|
            self.collapsed.contains(&line)||self.can_collapse(f.start,f.end))
    }
    pub(crate) fn toggle_fold(&mut self,line:usize)->bool{
        if !self.can_toggle_fold(line){return false;}
        if self.collapsed.contains(&line){self.collapsed.retain(|&v|v!=line);}
        else{self.collapsed.push(line);self.collapsed.sort_unstable();}
        true
    }
    fn planned_folds(&self,collapse:bool)->Option<Vec<usize>>{
        let syntax=self.code.as_ref()?;
        let next=if collapse{syntax.folds().iter().filter(|f|self.can_collapse(f.start,f.end))
            .map(|f|f.start).collect()}else{Vec::new()};
        (next!=self.collapsed).then_some(next)
    }
    pub(crate) fn can_set_folds(&self,collapse:bool)->bool{self.planned_folds(collapse).is_some()}
    pub(crate) fn set_folds(&mut self,collapse:bool)->bool{
        let Some(next)=self.planned_folds(collapse)else{return false;};
        self.collapsed=next;true
    }
    pub(crate) fn focus_code_line(&mut self,index:usize)->bool{
        if self.code_hidden(index){return false;}
        let Some(at)=self.buffer.line_start(index+1)else{return false;};
        self.focus_at(at)
    }
    pub(crate) fn code_line(&self,index:usize,show_selection:bool)->Option<CodeLine>{
        let syntax=self.code.as_ref()?;
        if self.code_hidden(index){return None;}
        let line=index+1;let (start,value)=self.buffer.visible_line(line)?;
        let mut matches=Vec::new();
        if let Some(search)=&self.search{
            let first=search.matches.partition_point(|m|m.line<line);
            matches.extend(search.matches[first..].iter().take_while(|m|m.line==line)
                .map(|m|start+m.start..start+m.end));
        }
        let selection=show_selection.then_some(self.selection);
        let mut code=syntax.line(line,start,value,selection,&matches,&self.collapsed);
        // A caret between CR and LF is never legal for grapheme movement,
        // but the physical line index remains authoritative for focus.
        code.active=show_selection&&self.code_caret()==index;
        Some(code)
    }
    pub(crate) fn selected_text(&self)->Option<String>{
        let (text,selection)=if self.input_active(){(self.input.draft.as_str(),self.query_selection)}else{(self.buffer.text(),self.selection)};
        let range=selection.range();
        if range.is_empty(){return None;}
        text.get(range).map(str::to_owned)
    }
    pub(crate) fn input_active(&self)->bool{self.input.mode!=InputMode::Edit}
    pub(crate) fn input_hint(&self)->Text{
        match self.input.mode{
            InputMode::Edit=>Text::WorkspaceInput,
            InputMode::Find=>Text::WorkspaceFindHint,
            InputMode::Line=>Text::WorkspaceLineHint,
            InputMode::Replace=>Text::ReplaceHint,
        }
    }
    pub(crate) fn can_open_input(&self,mode:InputMode)->bool{
        match mode{
            InputMode::Edit=>false,
            InputMode::Replace=>self.search.as_ref().and_then(Search::current).is_some(),
            _=>true,
        }
    }
    pub(crate) fn open_input(&mut self,mode:InputMode)->bool{
        if !self.can_open_input(mode){return false;}
        self.input.open(mode);self.query_selection=Selection::default();self.rejected=false;
        if mode==InputMode::Find{
            if let Some(search)=&self.search{
                if self.input.insert(&search.query).is_ok(){
                    self.query_selection=Selection{anchor:0,head:self.input.draft.len()};
                }
            }
        }
        true
    }
    pub(crate) fn cancel_input(&mut self){
        self.input.reset();self.query_selection=Selection::default();self.rejected=false;
    }
    fn select_found(&mut self){
        let Some(found)=self.search.as_ref().and_then(Search::current)else{return;};
        let Some(start)=self.buffer.line_start(found.line)else{return;};
        let text=self.buffer.text();
        let range=start+found.start..start+found.end;
        if text.get(range.clone()).is_none(){return;}
        // Literal search is byte-exact. Normal cut/delete must not select
        // half a grapheme; explicit replacement still uses the exact match.
        self.selection=if unicode::boundary(text,range.start)&&unicode::boundary(text,range.end){
            Selection{anchor:range.start,head:range.end}
        }else{Selection::collapsed(unicode::floor(text,range.start))};
        self.preferred_column=None;
    }
    pub(crate) fn search_has_results(&self)->bool{self.search.is_some()}
    pub(crate) fn can_step(&self)->bool{self.search.as_ref().is_some_and(|s|s.matches.len()>1)}
    pub(crate) fn search_step(&mut self,forward:bool)->bool{
        if self.input_active(){return false;}
        if self.search.as_mut().and_then(|s|s.step(forward)).is_none(){return false;}
        self.select_found();self.rejected=false;true
    }
    pub(crate) fn clear_search(&mut self){self.search=None;self.cancel_input();}
    pub(crate) fn matching_line(&self,line:usize)->bool{
        self.search.as_ref().is_some_and(|s|s.contains_line(line))
    }
    /// Select only complete graphemes from a previously verified search hit.
    /// If either boundary splits a cluster, land at a safe caret instead.
    pub(crate) fn focus_search_range(&mut self,start:usize,len:usize)->bool{
        if self.input_active(){return false;}
        let text=self.buffer.text();
        let Some(end)=start.checked_add(len)else{return false;};
        if len==0||text.get(start..end).is_none(){return false;}
        self.selection=if unicode::boundary(text,start)&&unicode::boundary(text,end){
            Selection{anchor:start,head:end}
        }else{Selection::collapsed(unicode::floor(text,start))};
        self.preferred_column=None;self.rejected=false;true
    }
    pub(crate) fn focus_at(&mut self,mut at:usize)->bool{
        if self.input_active(){return false;}
        let text=self.buffer.text();
        if at>text.len(){return false;}
        while at>0&&!text.is_char_boundary(at){at-=1;}
        self.selection=Selection::collapsed(unicode::floor(text,at));
        self.preferred_column=None;self.rejected=false;true
    }
    fn prepare_replace(&mut self)->bool{
        let Some(search)=self.search.as_ref()else{return false;};
        let value=&self.input.draft;
        let current=self.buffer.replacement(search,value,false).ok().map(|(s,n,_)|(n,s.len()));
        let all=self.buffer.replacement(search,value,true).ok().map(|(s,n,_)|(n,s.len()));
        if current.is_none()&&all.is_none(){self.rejected=true;return true;}
        self.rejected=self.input.review(ReplacementReview{search:search.generation,selected:search.selected,current,all}).is_err();
        true
    }
    pub(crate) fn reviewed_replace(&self,all:bool)->Option<(usize,usize)>{
        if self.input.mode!=InputMode::Replace||self.input.generation==u64::MAX{return None;}
        let review=self.input.replacement?;
        let search=self.search.as_ref()?;
        if review.search!=search.generation||review.selected!=search.selected{return None;}
        if all{review.all}else{review.current}
    }
    pub(crate) fn apply_replace(&mut self,all:bool)->bool{
        let Some(expected)=self.reviewed_replace(all)else{return false;};
        let Some(search)=self.search.as_ref()else{return false;};
        let Ok((next,count,caret))=self.buffer.replacement(search,&self.input.draft,all)else{return false;};
        if expected!=(count,next.len()){return false;}
        let len=self.buffer.text().len();
        if self.buffer.replace(0..len,&next)!=Ok(true){return false;}
        self.selection=Selection::collapsed(unicode::ceil(self.buffer.text(),caret));
        self.refresh()
    }
    pub(crate) fn submit_input(&mut self)->bool{
        match self.input.mode{
            InputMode::Edit=>false,
            InputMode::Find=>{
                match Search::new(self.buffer.text(),&self.input.draft,self.input.generation){
                    Ok(search)=>{self.search=Some(search);self.select_found();self.cancel_input();}
                    Err(_)=>self.rejected=true,
                }
                true
            }
            InputMode::Line=>{
                match self.input.draft.parse::<usize>().ok().and_then(|line|self.buffer.line_start(line)){
                    Some(at)=>{self.cancel_input();let _=self.focus_at(at);}
                    None=>self.rejected=true,
                }
                true
            }
            InputMode::Replace=>self.prepare_replace(),
        }
    }
    fn query_key(&mut self,key:Key<'_>)->bool{
        let text=self.input.draft.as_str();
        let old=self.query_selection;
        if !old.valid(text){return false;}
        let (range,value)=match key{
            Key::Escape=>{self.cancel_input();return true;}
            Key::Enter=>return self.submit_input(),
            Key::SelectAll=>{self.query_selection=Selection{anchor:0,head:text.len()};return self.query_selection!=old;}
            Key::Move(motion,extend)=>{
                self.query_selection=old.moved(text,motion,extend);return self.query_selection!=old;
            }
            Key::Insert(value)|Key::Paste(value)=>(old.range(),value),
            Key::Backspace|Key::Delete=>(old.deletion(text,key==Key::Backspace),""),
            Key::DeleteWordBackward|Key::DeleteWordForward=>(old.word_deletion(text,key==Key::DeleteWordBackward),""),
            Key::Cut if !old.range().is_empty()=>(old.range(),""),
            _=>return false,
        };
        let at=range.start.saturating_add(value.len());
        match self.input.replace_range(range,value){
            Ok(changed)=>{
                self.query_selection=Selection::collapsed(unicode::ceil(&self.input.draft,at));
                self.rejected=false;changed||old!=self.query_selection
            }
            Err(_)=>{self.rejected=true;true}
        }
    }
    pub(crate) fn input_caption(&self)->String{
        let (text,selection)=if self.input_active(){(self.input.draft.as_str(),self.query_selection)}else{(self.buffer.text(),self.selection)};
        let at=selection.head;
        // Byte escaping is deliberately inert; the actual buffer remains UTF-8.
        let left=at.saturating_sub(80);let right=at.saturating_add(80).min(text.len());
        format!("{}{} │ {}{} · {}: {} · {} bytes",
            if left>0{"… "}else{""},escaped(&text.as_bytes()[left..at],80),
            escaped(&text.as_bytes()[at..right],80),if right<text.len(){" …"}else{""},
            if self.input_active(){"#"}else{"L"},if self.input_active(){at}else{self.buffer.line_number(at)},selection.range().len())
    }
    fn refresh(&mut self)->bool{
        // All Buffer mutations already enforce the 64 KiB, UTF-8 and line limits.
        // Preview additionally caps its rows, without rejecting valid text.
        let Some(next)=preview(&self.buffer)else{self.rejected=true;return false;};
        self.preview=next;self.preferred_column=None;self.clear_search();self.refresh_code();true
    }
    pub(crate) fn can_history(&self,undo:bool)->bool{
        self.buffer.can(if undo{EditCommand::Undo}else{EditCommand::Redo})
    }
    pub(crate) fn history(&mut self,undo:bool)->bool{
        let command=if undo{EditCommand::Undo}else{EditCommand::Redo};
        if self.buffer.edit(command)!=Ok(true){return false;}
        self.selection=Selection::collapsed(0);
        self.refresh()
    }
    fn replace(&mut self,range:std::ops::Range<usize>,value:&str)->bool{
        let at=range.start.saturating_add(value.len());
        match self.buffer.replace(range,value){
            Ok(true)=>{
                let text=self.buffer.text();
                self.selection=Selection::collapsed(unicode::ceil(text,at));
                self.refresh()
            }
            Ok(false)=>false,
            Err(_)=>{self.rejected=true;true}
        }
    }
    pub(crate) fn key(&mut self,key:Key<'_>)->bool{
        match key{
            Key::Find=>return self.open_input(InputMode::Find),
            Key::Line=>return self.open_input(InputMode::Line),
            Key::Replace=>return self.open_input(InputMode::Replace),
            _=>{},
        }
        if self.input_active(){return self.query_key(key);}
        let text=self.buffer.text();
        if !self.selection.valid(text){return false;}
        let old=self.selection;
        if !matches!(key,Key::Move(Motion::Up|Motion::Down|Motion::PageUp|Motion::PageDown,_)){self.preferred_column=None;}
        match key{
            Key::Insert(value)|Key::Paste(value)=>return self.replace(old.range(),value),
            Key::Enter=>{
                let value=input::newline_indent(text,old.range().start);
                return self.replace(old.range(),&value);
            }
            Key::Indent|Key::Outdent=>{
                let (range,value,selection)=input::indent_change(text,old,key==Key::Outdent);
                match self.buffer.replace(range,&value){
                    Ok(true)=>{
                        let text=self.buffer.text();
                        self.selection=Selection{anchor:unicode::ceil(text,selection.anchor),head:unicode::ceil(text,selection.head)};
                        return self.refresh();
                    }
                    Ok(false)=>return false,
                    Err(_)=>{self.rejected=true;return true;}
                }
            }
            Key::Backspace|Key::Delete=>{let range=old.deletion(text,key==Key::Backspace);return self.replace(range,"");}
            Key::DeleteWordBackward|Key::DeleteWordForward=>{
                let range=old.word_deletion(text,key==Key::DeleteWordBackward);return self.replace(range,"");
            }
            Key::Cut if !old.range().is_empty()=>return self.replace(old.range(),""),
            Key::Undo=>return self.history(true),
            Key::Redo=>return self.history(false),
            Key::SelectAll=>self.selection=Selection{anchor:0,head:text.len()},
            Key::Escape=>self.selection=Selection::collapsed(old.head),
            Key::Move(motion @ (Motion::Up|Motion::Down|Motion::PageUp|Motion::PageDown),extend)=>
                self.selection=input::vertical_move(old,text,motion,extend,&mut self.preferred_column),
            Key::Move(motion,extend)=>self.selection=old.moved(text,motion,extend),
            _=>return false,
        }
        if self.selection!=old {self.rejected=false;true}else{false}
    }
    pub(crate) fn summary(&self,locale:Locale)->Vec<String>{
        let mut lines=vec![tr(locale,"Memory-only draft · edits do not write to disk",
            "Borrador en memoria · editar no escribe en disco").into(),
            format!("{} · {}: {}",if self.show_original{tr(locale,"Captured original","Original capturado")}
                else{tr(locale,"Draft","Borrador")},tr(locale,"State","Estado"),
                if self.dirty(){tr(locale,"Modified","Modificado")}else{tr(locale,"Unmodified","Sin cambios")}),
            format!("{}: {}",tr(locale,"Baseline SHA-256","SHA-256 de origen"),self.baseline_hash),
            format!("{}: {} · {} bytes",tr(locale,"Draft SHA-256","SHA-256 del borrador"),self.preview.file.sha256,self.preview.file.total_bytes)];
        lines.push(match &self.external{
            External::Unknown=>tr(locale,"External state not checked","Estado externo sin comprobar").into(),
            External::Matches=>tr(locale,"Last read matched baseline; not a current guarantee","Última lectura coincidió con el origen; no garantiza el estado actual").into(),
            External::Changed(hash)=>format!("{} · SHA-256 {hash}",tr(locale,"External content differs; draft retained","El contenido externo difiere; borrador conservado")),
            External::Unavailable=>tr(locale,"External check unavailable; draft retained","Comprobación externa no disponible; borrador conservado").into(),
        });
        if self.dirty(){
            let (range,replacement)=editor::changed_span(self.buffer.original(),self.buffer.text());
            lines.push(format!("{} {}..{} · -{} / +{} bytes",
                tr(locale,"Conservative changed byte span","Intervalo conservador de bytes modificados"),
                range.start,range.end,range.len(),replacement.len()));
            lines.push(format!("{}: {}",tr(locale,"Before","Antes"),escaped(self.buffer.original()[range].as_bytes(),160)));
            lines.push(format!("{}: {}",tr(locale,"After","Después"),escaped(replacement.as_bytes(),160)));
        }
        if let Some(search)=&self.search{lines.push(search.status_for(locale));}
        if self.input.mode==InputMode::Replace{
            let value=escaped(self.input.draft.as_bytes(),256);
            lines.push(format!("{}: {}",tr(locale,"Replacement","Reemplazo"),if value.is_empty(){tr(locale,"(empty: delete match)","(vacío: eliminar coincidencia)").into()}else{value}));
            for (all,label) in [(false,Text::ReplaceCurrent),(true,Text::ReplaceAll)]{
                if let Some((count,bytes))=self.reviewed_replace(all){
                    lines.push(format!("{}: {} · {} {} bytes",locale.text(label),count,tr(locale,"Result","Resultado"),bytes));
                }
            }
        }
        if self.rejected{lines.push(tr(locale,"Edit or input rejected by bounded editor","Edición o entrada rechazada por los límites del editor").into());}
        if self.discard_review{lines.push(tr(locale,"Confirm discarding this memory-only draft; discarding does not write to disk.",
            "Confirma descartar el borrador en memoria; el descarte no escribe en disco.").into());}
        lines
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use crate::{Motion,workspace_view::Failure};
    fn original(text:&str)->Result<Preview,Failure>{
        Preview::build(FileView{sha256:digest(text.as_bytes()),total_bytes:text.len(),offset:0,text:text.into()},&AtomicBool::new(false))
    }
    #[test]
    fn bounded_buffer_edit_undo_redo_and_baseline(){
        let Ok(p)=original("a\r\nb\r\n")else{panic!("preview");};
        let Some(mut d)=Draft::new(&p)else{panic!("draft");};
        assert!(d.key(Key::Insert("x")));
        assert!(d.key(Key::Enter));
        assert_eq!(d.buffer.text(),"x\r\na\r\nb\r\n");
        assert!(d.dirty());
        assert_eq!(d.baseline_hash,p.file.sha256);
        assert!(d.history(true));assert!(d.history(true));assert!(!d.dirty());
        assert!(d.history(false));assert!(d.dirty());
        assert!(d.summary(Locale::Es).join(" ").contains("Intervalo conservador"));
    }
    #[test]
    fn unicode_deletion_and_exact_selection(){
        let Ok(p)=original("e\u{301}👩‍💻z")else{panic!("preview");};
        let Some(mut d)=Draft::new(&p)else{panic!("draft");};
        assert!(d.key(Key::Delete));assert_eq!(d.buffer.text(),"👩‍💻z");
        assert!(d.key(Key::Move(Motion::Right,true)));
        assert_eq!(d.selected_text().as_deref(),Some("👩‍💻"));
        assert!(d.key(Key::Cut));assert_eq!(d.buffer.text(),"z");
    }
    #[test]
    fn invalid_or_oversized_edit_retains_previous_content(){
        let Ok(p)=original("abc")else{panic!("preview");};
        let Some(mut d)=Draft::new(&p)else{panic!("draft");};
        assert!(d.key(Key::Paste(&"a".repeat(editor::MAX_BUFFER_BYTES+1))));
        assert_eq!(d.buffer.text(),"abc");assert!(!d.dirty());assert!(d.rejected);
        assert!(d.key(Key::Paste("\0")));assert_eq!(d.buffer.text(),"abc");
    }
}


#[cfg(test)]
mod search_tests{
    use super::*;
    fn draft(text:&str)->Option<Draft>{
        let p=Preview::build(FileView{sha256:digest(text.as_bytes()),total_bytes:text.len(),offset:0,text:text.into()},&AtomicBool::new(false)).ok()?;
        Draft::new(&p)
    }
    fn find(d:&mut Draft,q:&str){
        assert!(d.key(Key::Find));assert!(d.key(Key::Insert(q)));assert!(d.key(Key::Enter));
    }
    #[test]
    fn exact_find_navigation_and_single_replacement_are_one_undo(){
        let Some(mut d)=draft("é x\r\né x\r\n")else{panic!("draft");};
        find(&mut d,"é");assert_eq!(d.selected_text().as_deref(),Some("é"));assert!(d.matching_line(2));
        assert!(d.search_step(true));assert_eq!(d.buffer.line_number(d.head()),2);
        assert!(d.key(Key::Replace));assert!(d.key(Key::Insert("日本")));assert!(d.key(Key::Enter));
        assert_eq!(d.reviewed_replace(false),Some((1,16)));
        assert!(d.apply_replace(false));assert_eq!(d.buffer.text(),"é x\r\n日本 x\r\n");
        assert!(!d.search_has_results());assert!(!d.input_active());
        assert!(d.history(true));assert_eq!(d.buffer.text(),"é x\r\né x\r\n");
    }
    #[test]
    fn replacement_all_beyond_navigation_cap_and_deletion(){
        let Some(mut d)=draft(&"a\n".repeat(crate::MAX_MATCHES+2))else{panic!("draft");};
        find(&mut d,"a");
        assert_eq!(d.search.as_ref().map(|s|s.matches.len()),Some(crate::MAX_MATCHES));
        assert!(d.matching_line(crate::MAX_MATCHES+2));
        assert!(d.key(Key::Replace));assert!(d.key(Key::Enter));
        assert_eq!(d.reviewed_replace(true),Some((crate::MAX_MATCHES+2,crate::MAX_MATCHES+2)));
        assert!(d.apply_replace(true));assert_eq!(d.buffer.text(),"\n".repeat(crate::MAX_MATCHES+2));
        assert!(d.history(true));assert_eq!(d.buffer.text(),"a\n".repeat(crate::MAX_MATCHES+2));
    }
    #[test]
    fn query_selection_and_edits_invalidate_review_without_touching_source(){
        let Some(mut d)=draft("alpha alpha")else{panic!("draft");};
        find(&mut d,"alpha");assert!(d.key(Key::Replace));assert!(d.key(Key::Insert("é")));
        assert!(d.key(Key::Enter));assert!(d.reviewed_replace(true).is_some());
        assert!(d.key(Key::SelectAll));assert_eq!(d.selected_text().as_deref(),Some("é"));
        assert!(d.key(Key::Paste("beta")));assert!(d.reviewed_replace(true).is_none());
        assert!(!d.apply_replace(true));assert_eq!(d.buffer.text(),"alpha alpha");
        assert!(d.key(Key::Escape));assert!(!d.input_active());
        assert!(d.key(Key::Find));assert_eq!(d.selected_text().as_deref(),Some("alpha"));
        assert!(d.key(Key::Insert("missing")));assert!(d.key(Key::Enter));
        assert!(!d.can_step());assert!(!d.can_open_input(InputMode::Replace));
    }
    #[test]
    fn invalid_line_and_oversized_replacement_fail_closed(){
        let Some(mut d)=draft(&"a\n".repeat(1024))else{panic!("draft");};
        assert!(d.key(Key::Line));assert!(d.key(Key::Insert("99999")));assert!(d.key(Key::Enter));
        assert!(d.input_active());assert!(d.rejected);assert!(d.key(Key::Escape));
        find(&mut d,"a");assert!(d.key(Key::Replace));
        assert!(d.key(Key::Insert(&"b".repeat(crate::MAX_QUERY_BYTES))));assert!(d.key(Key::Enter));
        assert!(d.reviewed_replace(false).is_some());assert!(d.reviewed_replace(true).is_none());
        assert!(!d.apply_replace(true));assert_eq!(d.buffer.text(),"a\n".repeat(1024));
    }
    #[test]
    fn search_offsets_are_invalidated_after_edit_and_undo(){
        let Some(mut d)=draft("needle needle")else{panic!("draft");};
        find(&mut d,"needle");assert!(d.search_has_results());
        assert!(d.key(Key::Insert("x")));assert!(!d.search_has_results());
        assert!(d.history(true));assert!(!d.search_has_results());
        assert_eq!(d.buffer.text(),"needle needle");
        find(&mut d,"needle");assert!(d.can_step());
        assert!(d.key(Key::Find));assert!(d.key(Key::Insert("\0")));
        assert!(d.rejected);assert!(d.input_active());
        assert!(d.key(Key::Escape));assert!(d.can_step());
    }
    #[test]
    fn unicode_focus_and_line_jump_are_safe(){
        let Some(mut d)=draft("xé👩‍💻\n  next\n")else{panic!("draft");};
        assert!(d.focus_at(2));assert_eq!(d.head(),1);
        assert!(d.focus_at(6));assert_eq!(d.head(),3);
        assert!(d.key(Key::Line));assert!(d.key(Key::Insert("2")));assert!(d.key(Key::Enter));
        assert_eq!(d.buffer.line_number(d.head()),2);assert!(!d.dirty());
        assert!(d.key(Key::Indent));assert!(d.buffer.text().contains("\n      next\n"));
        assert!(d.key(Key::Outdent));assert_eq!(d.buffer.text(),"xé👩‍💻\n  next\n");
        assert!(d.focus_at(d.buffer.text().find("next").unwrap_or(0)));
        assert!(d.key(Key::Enter));assert!(d.buffer.text().contains("\n  \n  next\n"));
    }
}
