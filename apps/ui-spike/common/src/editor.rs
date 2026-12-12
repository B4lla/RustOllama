//! Memory-only, bounded text buffers for the native UI fixture. No save API.
use super::{Source, MAX_LINE_BYTES, search::{Search, SourceToken}};
use std::ops::Range;
use crate::input::{self, Selection, Key, Input};
use crate::code_view::Syntax;

pub const MAX_TABS: usize = 8;
pub const MAX_BUFFER_BYTES: usize = 64 * 1024;
const MAX_HISTORY: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EditCommand { Comment, Undo, Redo, Discard }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditError { Stale, InvalidRange, InvalidQuery, Limit, ReadOnly, Dirty, Missing }

#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum ConflictChoice { KeepLocal, UseObserved, MergeDisjoint }

#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub struct ConflictToken { pub source:SourceToken, pub generation:u64 }

pub(crate) enum ExternalObservation {
    Text(String), Paged, Unsupported, Missing, Unavailable,
}
impl ExternalObservation {
    fn from_read(observed:std::io::Result<Loaded>)->Self{
        match observed{
            Ok(Loaded::Text(text))=>Self::Text(text),
            Ok(Loaded::Paged)=>Self::Paged,
            Ok(Loaded::Unsupported)=>Self::Unsupported,
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Self::Missing,
            Err(_)=>Self::Unavailable,
        }
    }
}

// One contiguous replacement per side, derived using character-safe
// common prefix/suffix. Conservative, not a general three-way merge.
pub(crate) fn changed_span<'a>(base:&str,other:&'a str)->(Range<usize>,&'a str){
    let prefix=base.chars().zip(other.chars()).take_while(|(a,b)|a==b)
        .map(|(c,_)|c.len_utf8()).sum::<usize>();
    let suffix=base[prefix..].chars().rev().zip(other[prefix..].chars().rev())
        .take_while(|(a,b)|a==b).map(|(c,_)|c.len_utf8()).sum::<usize>();
    (prefix..base.len()-suffix,&other[prefix..other.len()-suffix])
}
pub(crate) fn merge_disjoint(base:&str,local:&str,external:&str)->Option<String>{
    if local==external{return Some(local.to_owned());}
    if local==base{return Some(external.to_owned());}
    if external==base{return Some(local.to_owned());}
    let (a,x)=changed_span(base,local);
    let (b,y)=changed_span(base,external);
    // Strict separation: touching ranges (including insertions at the same
    // boundary) are ambiguous and require explicit manual resolution.
    let (first,left,second,right)=if a.end<b.start{(a,x,b,y)}
        else if b.end<a.start{(b,y,a,x)}else{return None;};
    let size=base.len().checked_sub(first.len()+second.len())?
        .checked_add(left.len())?.checked_add(right.len())?;
    if size>MAX_BUFFER_BYTES{return None;}
    let mut out=String::with_capacity(size);
    out.push_str(&base[..first.start]);out.push_str(left);
    out.push_str(&base[first.end..second.start]);out.push_str(right);
    out.push_str(&base[second.end..]);
    supported(&out).then_some(out)
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TabView {
    pub id: u64,
    pub name: String,
    pub active: bool,
    pub dirty: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Loaded { Text(String), Paged, Unsupported }
pub(crate) fn classify(bytes: Vec<u8>) -> Loaded {
    if bytes.len() > MAX_BUFFER_BYTES { return Loaded::Paged; }
    match String::from_utf8(bytes) {
        Ok(text) if supported(&text) => Loaded::Text(text),
        _ => Loaded::Unsupported,
    }
}
pub(crate) fn supported(text: &str) -> bool {
    text.len() <= MAX_BUFFER_BYTES
        && text.split_inclusive('\n').all(|line| line.len() <= MAX_LINE_BYTES)
        && !text.chars().any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
}

/// A bounded line-start index of the current text only. History retains
/// strings, not extra indices. Every successful mutation rebuilds this once.
#[derive(Clone)]
struct LineMap { starts: Vec<u32> }
impl LineMap {
    fn build(text:&str)->Self{
        // Supported editable buffers are at most 64 KiB; the offsets fit u32.
        // Count first to avoid geometric over-allocation on all-newline text.
        let mut starts=Vec::with_capacity(text.bytes().filter(|&b|b==b'\n').count()+1);
        starts.push(0);
        starts.extend(text.bytes().enumerate().filter_map(|(i,b)|(b==b'\n').then_some((i+1) as u32)));
        Self{starts}
    }
    fn count(&self)->usize{self.starts.len()}
    fn start(&self,line:usize)->Option<usize>{
        self.starts.get(line.checked_sub(1)?).map(|&v|v as usize)
    }
    fn number(&self,head:usize)->usize{
        self.starts.partition_point(|&offset|offset as usize<=head)
    }
    fn visible<'a>(&self,text:&'a str,line:usize)->Option<(usize,&'a str)>{
        let start=self.start(line)?;
        let end=match self.start(line.checked_add(1)?){
            Some(next)=>next.checked_sub(1)?,
            None=>text.len(),
        };
        let raw=text.get(start..end)?;
        Some((start,raw.strip_suffix('\r').unwrap_or(raw)))
    }
}
#[derive(Clone)]
pub(crate) struct Buffer {
    original: String,
    text: String,
    undo: Vec<String>,
    redo: Vec<String>,
    lines:LineMap,
}
impl Buffer {
    pub(crate) fn new(text: String) -> Self {
        let lines=LineMap::build(&text);
        Self { original: text.clone(), text, undo: Vec::new(), redo: Vec::new(),lines }
    }
    pub fn text(&self) -> &str { &self.text }
    pub fn line_count(&self)->usize{self.lines.count()}
    pub fn line_start(&self,line:usize)->Option<usize>{self.lines.start(line)}
    pub fn line_number(&self,head:usize)->usize{self.lines.number(head)}
    pub fn visible_line(&self,line:usize)->Option<(usize,&str)>{self.lines.visible(&self.text,line)}
    fn reindex(&mut self){self.lines=LineMap::build(&self.text);}
    pub(crate) fn dirty(&self) -> bool { self.text != self.original }
    pub(crate) fn original(&self) -> &str { &self.original }
    fn push(stack: &mut Vec<String>, text: String) {
        if stack.len() == MAX_HISTORY { stack.remove(0); }
        stack.push(text);
    }
    pub(crate) fn replace(&mut self, range: Range<usize>, text: &str) -> Result<bool, EditError> {
        if range.start > range.end || range.end > self.text.len()
            || !self.text.is_char_boundary(range.start) || !self.text.is_char_boundary(range.end) {
            return Err(EditError::InvalidRange);
        }
        let retained = self.text.len() - (range.end - range.start);
        if text.len() > MAX_BUFFER_BYTES - retained { return Err(EditError::Limit); }
        if &self.text[range.clone()] == text { return Ok(false); }
        let mut next = self.text.clone();
        next.replace_range(range, text);
        if !supported(&next) { return Err(EditError::Limit); }
        Self::push(&mut self.undo, std::mem::replace(&mut self.text, next));
        self.redo.clear();
        self.reindex();
        Ok(true)
    }
    /// Literal non-overlapping replacement. Build a complete bounded next
    /// value before mutating history; preserve every untouched byte.
    pub(crate) fn replacement(&self, search:&Search, value:&str, all:bool)->Result<(String,usize,usize),EditError>{
        if value==search.query || value.len()>crate::MAX_QUERY_BYTES || value.chars().any(char::is_control){
            return Err(EditError::InvalidQuery);
        }
        let mut next=String::new();
        let mut last=0;
        let mut count=0usize;
        let mut caret=0usize;
        let mut append=|start:usize,end:usize|->Result<(),EditError>{
            if start<last || self.text.get(start..end)!=Some(search.query.as_str()){return Err(EditError::Stale);}
            let added=start-last+value.len();
            if added>MAX_BUFFER_BYTES.saturating_sub(next.len()){return Err(EditError::Limit);}
            next.push_str(&self.text[last..start]);next.push_str(value);
            if count==0{caret=next.len();}
            count+=1;last=end;Ok(())
        };
        if all{
            for (start,matched) in self.text.match_indices(search.query.as_str()){append(start,start+matched.len())?;}
        }else{
            let found=search.current().ok_or(EditError::Missing)?;
            let start=self.line_start(found.line).ok_or(EditError::Stale)?;
            append(start+found.start,start+found.end)?;
        }
        drop(append);
        if count==0 || (all && count!=search.total){return Err(EditError::Stale);}
        if self.text.len()-last>MAX_BUFFER_BYTES.saturating_sub(next.len()){return Err(EditError::Limit);}
        next.push_str(&self.text[last..]);
        if !supported(&next){return Err(EditError::Limit);}
        Ok((next,count,caret))
    }
    fn comment(&self) -> &'static str {
        if self.text.is_empty() || self.text.ends_with('\n') { "// UI spike edit\n" }
        else { "\n// UI spike edit\n" }
    }
    pub(crate) fn can(&self, command: EditCommand) -> bool {
        match command {
            EditCommand::Comment => self.text.len() + self.comment().len() <= MAX_BUFFER_BYTES,
            EditCommand::Undo => !self.undo.is_empty(),
            EditCommand::Redo => !self.redo.is_empty(),
            EditCommand::Discard => self.dirty(),
        }
    }
    pub(crate) fn edit(&mut self, command: EditCommand) -> Result<bool, EditError> {
        match command {
            EditCommand::Comment => {
                let end = self.text.len();
                let comment = self.comment();
                self.replace(end..end, comment)
            }
            EditCommand::Undo => {
                let Some(previous) = self.undo.pop() else { return Ok(false); };
                Self::push(&mut self.redo, std::mem::replace(&mut self.text, previous));
                self.reindex();
                Ok(true)
            }
            EditCommand::Redo => {
                let Some(next) = self.redo.pop() else { return Ok(false); };
                Self::push(&mut self.undo, std::mem::replace(&mut self.text, next));
                self.reindex();
                Ok(true)
            }
            EditCommand::Discard => {
                if !self.dirty() { return Ok(false); }
                self.text.clone_from(&self.original);
                self.undo.clear();
                self.redo.clear();
                self.reindex();
                Ok(true)
            }
        }
    }
}
pub(crate) enum Content { Text(Buffer), Paged, Unsupported }
impl From<Loaded> for Content {
    fn from(value: Loaded) -> Self {
        match value {
            Loaded::Text(text) => Self::Text(Buffer::new(text)),
            Loaded::Paged => Self::Paged,
            Loaded::Unsupported => Self::Unsupported,
        }
    }
}
pub(crate) struct Tab {
    pub id: u64,
    pub source: Source,
    pub content: Content,
    pub revision: u64,
    pub start: usize,
    pub external_change: bool,
    pub observation:Option<ExternalObservation>,
    conflict_generation:u64,
    conflict_review:bool,
    recovery:Option<String>,
    pub search: Option<Search>,
    pub selected_line: Option<usize>,
    search_generation: u64,
    pub selection: Selection,
    preferred_column: Option<usize>,
    pub input: Input,
    pub syntax: Syntax,
    pub collapsed: Vec<usize>,
    pub fold_generation:u64,
}
impl Tab {
    pub fn token(&self) -> SourceToken { SourceToken { tab: self.id, revision: self.revision } }
    pub fn lines(&self) -> Option<usize> {
        match &self.content { Content::Text(b) => Some(b.line_count()), _ => None }
    }
    pub fn find(&mut self, token: SourceToken, query: &str) -> Result<Option<usize>, EditError> {
        if self.token() != token { return Err(EditError::Stale); }
        let Content::Text(buffer) = &self.content else { return Err(EditError::ReadOnly); };
        let generation = self.search_generation.checked_add(1).ok_or(EditError::Limit)?;
        let search = Search::new(buffer.text(), query, generation)?;
        self.preferred_column = None;
        self.selected_line = search.current().map(|m| m.line);
        if let Some(found) = search.current() {
            if let Some(start) = buffer.line_start(found.line) {
                self.selection = Selection { anchor: start+found.start, head: start+found.end };
            }
        }
        self.search_generation = generation;
        self.search = Some(search);
        if let Some(line) = self.selected_line { self.reveal(line); }
        Ok(self.selected_line)
    }

    pub fn begin_replace(&mut self)->Result<(),EditError>{
        if self.search.as_ref().and_then(Search::current).is_none(){return Err(EditError::Missing);}
        self.input.open(crate::InputMode::Replace);Ok(())
    }
    pub fn prepare_replacement(&mut self)->Result<(),EditError>{
        let Content::Text(buffer)=&self.content else{return Err(EditError::ReadOnly);};
        let search=self.search.as_ref().ok_or(EditError::Missing)?;
        let current=buffer.replacement(search,&self.input.draft,false).ok().map(|(s,n,_)|(n,s.len()));
        let all=buffer.replacement(search,&self.input.draft,true).ok().map(|(s,n,_)|(n,s.len()));
        if current.is_none()&&all.is_none(){return Err(EditError::Limit);}
        self.input.review(input::ReplacementReview{search:search.generation,selected:search.selected,current,all})
    }
    pub fn reviewed_replacement(&self,all:bool)->Option<(usize,usize)>{
        if self.input.mode!=crate::InputMode::Replace || self.input.generation==u64::MAX{return None;}
        let review=self.input.replacement?;
        let search=self.search.as_ref()?;
        if review.search!=search.generation || review.selected!=search.selected{return None;}
        if all{review.all}else{review.current}
    }
    pub fn apply_replacement(&mut self,token:SourceToken,all:bool)->Result<usize,EditError>{
        if self.token()!=token{return Err(EditError::Stale);}
        let expected=self.reviewed_replacement(all).ok_or(EditError::Stale)?;
        let Content::Text(buffer)=&self.content else{return Err(EditError::ReadOnly);};
        let search=self.search.as_ref().ok_or(EditError::Missing)?;
        let (next,count,caret)=buffer.replacement(search,&self.input.draft,all)?;
        if expected!=(count,next.len()){return Err(EditError::Stale);}
        let len=buffer.text().len();
        if !self.replace(token.revision,0..len,&next)?{return Err(EditError::Stale);}
        let Content::Text(buffer)=&self.content else{return Err(EditError::ReadOnly);};
        self.selection=Selection::collapsed(crate::unicode::ceil(buffer.text(),caret));
        let line=buffer.line_number(self.selection.head);
        self.selected_line=Some(line);
        Ok(line)
    }
    pub fn land_content_hit(&mut self,line:usize,byte:usize,query:&str)->Result<(),EditError>{
        let Content::Text(buffer)=&self.content else{return Err(EditError::ReadOnly);};
        let (offset,text)=buffer.visible_line(line).ok_or(EditError::Stale)?;
        let end=byte.checked_add(query.len()).ok_or(EditError::Limit)?;
        if text.get(byte..end)!=Some(query){return Err(EditError::Stale);}
        self.input.reset();
        self.search=None;
        self.preferred_column=None;
        self.selection=Selection{anchor:offset+byte,head:offset+end};
        self.selected_line=Some(line);
        self.reveal_selection();self.reveal(line);
        Ok(())
    }
    pub fn document_text(&self,original:bool)->Option<&str>{
        let Content::Text(buffer)=&self.content else{return None;};
        Some(if original{&buffer.original}else{buffer.text()})
    }
    pub fn goto(&mut self, token: SourceToken, line: usize) -> Result<(), EditError> {
        if self.token() != token { return Err(EditError::Stale); }
        let count = self.lines().ok_or(EditError::ReadOnly)?;
        if line == 0 || line > count { return Err(EditError::InvalidRange); }
        self.preferred_column = None;
        self.selected_line = Some(line);
        if let Content::Text(buffer) = &self.content {
            if let Some(start) = buffer.line_start(line) { self.selection = Selection::collapsed(start); }
        }
        self.reveal(line);
        Ok(())
    }
    fn clear_navigation(&mut self) {
        self.cancel_conflict_review();
        self.search = None;
        self.selected_line = None;
        self.selection = Selection::default();
        self.preferred_column = None;
        self.input.reset();
        self.collapsed.clear();
        // Content revision also changes, independently invalidating old actions.
        self.fold_generation=0;
    }
    fn rebuild_syntax(&mut self) {
        self.syntax = match &self.content { Content::Text(b) => Syntax::build(b.text()), _ => Syntax::default() };
    }
    fn bump_folds(&mut self){self.fold_generation=self.fold_generation.saturating_add(1);}
    pub fn reveal(&mut self, line: usize) {
        let before=self.collapsed.len();
        self.syntax.reveal(&mut self.collapsed,line);
        if self.collapsed.len()!=before{self.bump_folds();}
    }
    pub fn adjacent_visible_page(&self,start:usize,forward:bool)->Option<usize>{
        self.syntax.adjacent_page(&self.collapsed,start,self.lines()?,forward)
    }
    pub fn visible_page(&self,start:usize)->usize{
        let Some(count)=self.lines()else{return start;};
        let start=start.min(count.saturating_sub(1)/crate::PAGE_SIZE*crate::PAGE_SIZE);
        if self.syntax.page_has_visible(&self.collapsed,start,count){start}
        else{self.adjacent_visible_page(start,false).unwrap_or(0)}
    }
    pub fn planned_folds(&self,collapse:bool)->Option<Vec<usize>>{
        if self.fold_generation==u64::MAX{return None;}
        let Content::Text(buffer)=&self.content else{return None;};
        let mut next=Vec::new();
        if collapse{
            let range=self.selection.range();
            let first=buffer.line_number(range.start);
            let last=buffer.line_number(range.end);
            next=self.syntax.folds().iter().filter(|f|!(first<=f.end&&last>f.start))
                .map(|f|f.start).collect();
        }
        let mut current=self.collapsed.clone();
        current.sort_unstable();
        (next!=current).then_some(next)
    }
    pub fn set_all_folds(&mut self,collapse:bool)->bool{
        let Some(next)=self.planned_folds(collapse)else{return false;};
        self.collapsed=next;
        self.bump_folds();
        true
    }
    pub fn toggle_fold(&mut self, line: usize, expected: bool) -> bool {
        let Some(fold) = self.syntax.fold(line) else { return false; };
        if self.fold_generation==u64::MAX || self.collapsed.contains(&line) != expected { return false; }
        if expected { self.collapsed.retain(|&s| s != line); self.bump_folds(); return true; }
        // Do not conceal an active caret or selection. The row can be
        // collapsed after moving the selection outside the fold body.
        let Content::Text(buffer) = &self.content else { return false; };
        let r = self.selection.range();
        let a = buffer.line_number(r.start);
        let b = buffer.line_number(r.end);
        if a <= fold.end && b > fold.start { return false; }
        self.collapsed.push(line);
        self.bump_folds();
        true
    }
    pub fn pointer_select(&mut self, token: SourceToken, line: usize, byte: usize,
        mode: crate::PointerSelection) -> bool {
        if self.token() != token || self.input.mode != crate::InputMode::Edit { return false; }
        let Content::Text(buffer) = &self.content else { return false; };
        let Some(selection) = crate::pointer::selection_at(buffer.text(), self.selection, line, byte, mode) else { return false; };
        self.selection = selection;
        self.preferred_column = None;
        self.selected_line = Some(line);
        self.reveal_selection();
        self.reveal(line);
        true
    }
    pub fn pointer_drag(&mut self, drag: crate::pointer::PointerDrag, line: usize, byte: usize) -> bool {
        if self.token() != drag.token || self.input.mode != crate::InputMode::Edit { return false; }
        let Content::Text(buffer) = &self.content else { return false; };
        let Some(selection) = drag.target(buffer.text(), line, byte) else { return false; };
        if selection == self.selection { return false; }
        self.selection = selection;
        self.preferred_column = None;
        self.selected_line = Some(buffer.line_number(selection.head));
        self.reveal_selection();
        true
    }
    fn reveal_selection(&mut self) {
        let Content::Text(buffer) = &self.content else { return; };
        let range = self.selection.range();
        let first = buffer.line_number(range.start);
        let last = buffer.line_number(range.end);
        let syntax = &self.syntax;
        let before=self.collapsed.len();
        self.collapsed.retain(|&line| !syntax.fold(line).is_some_and(|fold| first <= fold.end && last > fold.start));
        if self.collapsed.len()!=before{self.bump_folds();}
    }
    pub fn selection_text(&self) -> Option<&str> {
        let Content::Text(buffer) = &self.content else { return None; };
        let r = self.selection.range();
        if r.is_empty() { return None; }
        buffer.text().get(r)
    }
    pub fn cursor_status(&self) -> Option<(usize, usize, String)> {
        let Content::Text(buffer) = &self.content else { return None; };
        let text = buffer.text();
        if !self.selection.valid(text) { return None; }
        Some((self.selection.head, self.selection.range().len(), input::cursor_line(text, self.selection)))
    }
    pub fn keyboard_edit(&mut self, token: SourceToken, key: Key<'_>) -> Result<usize, EditError> {
        if self.token() != token { return Err(EditError::Stale); }
        let Content::Text(buffer) = &self.content else { return Err(EditError::ReadOnly); };
        let text = buffer.text();
        if !self.selection.valid(text) { return Err(EditError::InvalidRange); }
        let range = self.selection.range();
        if !matches!(key, Key::Move(crate::Motion::Up | crate::Motion::Down | crate::Motion::PageUp | crate::Motion::PageDown, _)) {
            self.preferred_column = None;
        }
        match key {
            Key::Move(motion @ (crate::Motion::Up | crate::Motion::Down | crate::Motion::PageUp | crate::Motion::PageDown), extend) =>
                self.selection = input::vertical_move(self.selection, text, motion, extend, &mut self.preferred_column),
            Key::Move(motion, extend) => self.selection = self.selection.moved(text, motion, extend),
            Key::SelectAll => self.selection = Selection { anchor: 0, head: text.len() },
            Key::Escape => self.selection = Selection::collapsed(self.selection.head),
            Key::Insert(value) | Key::Paste(value) => {
                let at = range.start.checked_add(value.len()).ok_or(EditError::Limit)?;
                self.replace(token.revision, range, value)?;
                self.selection = Selection::collapsed(at);
            }
            Key::Enter => {
                let value = input::newline_indent(text, range.start);
                let at = range.start + value.len();
                self.replace(token.revision, range, &value)?;
                self.selection = Selection::collapsed(at);
            }
            Key::Indent | Key::Outdent => {
                let (range, value, selection) = input::indent_change(text, self.selection, key == Key::Outdent);
                self.replace(token.revision, range, &value)?;
                self.selection = selection;
            }
            Key::Backspace | Key::Delete | Key::Cut | Key::DeleteWordBackward | Key::DeleteWordForward => {
                let range = match key {
                    Key::Cut => range,
                    Key::DeleteWordBackward | Key::DeleteWordForward => self.selection.word_deletion(text, key == Key::DeleteWordBackward),
                    _ => self.selection.deletion(text, key == Key::Backspace),
                };
                let at = range.start;
                self.replace(token.revision, range, "")?;
                self.selection = Selection::collapsed(at);
            }
            Key::Undo | Key::Redo => {
                let command = input::history_command(key).ok_or(EditError::InvalidRange)?;
                self.edit(token.revision, command)?;
            }
            _ => return Err(EditError::InvalidQuery),
        }
        let Content::Text(buffer) = &self.content else { return Err(EditError::ReadOnly); };
        // Keyboard-generated collapsed carets must not land inside a newly
        // combined grapheme after insertion or deletion.
        if self.selection.range().is_empty() {
            self.selection = Selection::collapsed(crate::unicode::ceil(buffer.text(), self.selection.head));
        }
        let line = buffer.line_number(self.selection.head);
        self.selected_line = Some(line);
        self.reveal_selection();
        self.reveal(line);
        Ok(line)
    }
    pub fn native_replace(&mut self, token: SourceToken, range: Range<usize>, value: &str)
        -> Result<(bool, usize), EditError> {
        if self.token() != token || self.input.mode != crate::InputMode::Edit { return Err(EditError::Stale); }
        let at = range.start.checked_add(value.len()).ok_or(EditError::Limit)?;
        let changed = self.replace(token.revision, range, value)?;
        let Content::Text(buffer) = &self.content else { return Err(EditError::ReadOnly); };
        self.selection = Selection::collapsed(crate::unicode::ceil(buffer.text(), at));
        self.preferred_column = None;
        let line = buffer.line_number(self.selection.head);
        self.selected_line = Some(line);
        self.reveal(line);
        Ok((changed, line))
    }
    pub fn select_match(&mut self, found: crate::Match) {
        self.preferred_column = None;
        if let Content::Text(buffer) = &self.content {
            if let Some(start) = buffer.line_start(found.line) {
                self.selection = Selection { anchor: start+found.start, head: start+found.end };
            }
        }
        self.reveal(found.line);
    }
    pub fn dirty(&self) -> bool {
        matches!(&self.content, Content::Text(b) if b.dirty())
    }
    pub fn can(&self, command: EditCommand) -> bool {
        matches!(&self.content, Content::Text(b) if b.can(command))
    }
    fn change(&mut self, expected: u64,
        operation: impl FnOnce(&mut Buffer) -> Result<bool, EditError>) -> Result<bool, EditError> {
        if self.revision != expected { return Err(EditError::Stale); }
        let next = self.revision.checked_add(1).ok_or(EditError::Limit)?;
        let Content::Text(buffer) = &mut self.content else { return Err(EditError::ReadOnly); };
        if !operation(buffer)? { return Ok(false); }
        self.revision = next;
        self.clear_navigation();
        self.rebuild_syntax();
        self.start = 0;
        Ok(true)
    }
    pub fn edit(&mut self, expected: u64, command: EditCommand) -> Result<bool, EditError> {
        self.change(expected, |buffer| buffer.edit(command))
    }
    pub fn replace(&mut self, expected: u64, range: Range<usize>, text: &str) -> Result<bool, EditError> {
        self.change(expected, |buffer| buffer.replace(range, text))
    }
    pub fn conflict_token(&self)->Option<ConflictToken>{
        (self.external_change && self.observation.is_some() && self.conflict_generation<u64::MAX)
            .then_some(ConflictToken{source:self.token(),generation:self.conflict_generation})
    }
    pub fn conflict_reviewed(&self)->bool{self.conflict_review}
    pub fn cancel_conflict_review(&mut self){
        if self.conflict_review{
            self.conflict_review=false;
            self.conflict_generation=self.conflict_generation.saturating_add(1);
        }
    }
    pub fn begin_conflict_review(&mut self,token:ConflictToken)->bool{
        if self.conflict_token()!=Some(token)||self.conflict_review||self.conflict_generation>=u64::MAX-1{return false;}
        self.conflict_generation+=1;
        self.conflict_review=true;
        true
    }
    pub fn observed_text(&self,token:ConflictToken)->Option<&str>{
        if self.conflict_token()!=Some(token){return None;}
        match self.observation.as_ref()?{ExternalObservation::Text(text)=>Some(text),_=>None}
    }
    pub fn recovery_text(&self)->Option<&str>{self.recovery.as_deref()}
    pub fn conflict_result(&self,choice:ConflictChoice)->Option<String>{
        let Content::Text(buffer)=&self.content else{return None;};
        let ExternalObservation::Text(external)=self.observation.as_ref()? else{return None;};
        match choice{
            ConflictChoice::KeepLocal=>Some(buffer.text.clone()),
            ConflictChoice::UseObserved=>Some(external.clone()),
            ConflictChoice::MergeDisjoint=>merge_disjoint(&buffer.original,&buffer.text,external),
        }
    }
    pub fn resolve_conflict(&mut self,token:ConflictToken,choice:ConflictChoice)->Result<(),EditError>{
        if !self.conflict_review || self.conflict_token()!=Some(token){return Err(EditError::Stale);}
        let next_revision=self.revision.checked_add(1).ok_or(EditError::Limit)?;
        let next=self.conflict_result(choice).ok_or(EditError::InvalidRange)?;
        let Some(ExternalObservation::Text(external))=self.observation.take()else{return Err(EditError::Stale);};
        let Content::Text(buffer)=&mut self.content else{return Err(EditError::ReadOnly);};
        // Explicit rebase onto last observed text, never a disk write.
        // Old history refers to a different baseline and must not survive.
        // Keep one volatile local text copy if resolution replaces it.
        if buffer.text!=next{self.recovery=Some(buffer.text.clone());}
        *buffer=Buffer::new(external);
        buffer.text=next;
        buffer.reindex();
        self.revision=next_revision;
        self.external_change=false;
        self.clear_navigation();
        self.rebuild_syntax();
        self.start=0;
        Ok(())
    }
    pub fn refresh(&mut self, observed: std::io::Result<Loaded>) -> std::io::Result<()> {
        self.cancel_conflict_review();
        self.conflict_generation=self.conflict_generation.saturating_add(1);
        if let Content::Text(buffer) = &self.content {
            if matches!(&observed, Ok(Loaded::Text(text)) if text == &buffer.original) {
                self.external_change = false;
                self.observation=None;
                return Ok(());
            }
            if buffer.dirty() {
                self.external_change = true;
                self.observation=Some(ExternalObservation::from_read(observed));
                return Ok(());
            }
        }
        // A failed read must not leave a previously reviewed observation
        // available for resolution. The accepted buffer is untouched.
        self.observation=None;
        self.external_change=false;
        let loaded = observed?;
        if !matches!((&self.content, &loaded), (Content::Paged, Loaded::Paged) | (Content::Unsupported, Loaded::Unsupported)) {
            self.revision = self.revision.checked_add(1).ok_or_else(|| std::io::Error::other("revision exhausted"))?;
            self.content = loaded.into();
            self.clear_navigation();
            self.rebuild_syntax();
        }
        self.start = 0;
        self.external_change = false;
        Ok(())
    }
}
#[derive(Default)]
pub(crate) struct Tabs {
    entries: Vec<Tab>,
    next_id: u64,
}
impl Tabs {

    pub fn content_snapshots(&self)->crate::explorer::BufferSnapshot{
        self.entries.iter().filter_map(|tab|tab.document_text(false).map(|text|(tab.source,text.to_owned()))).collect()
    }
    pub fn cancel_replace_except(&mut self,keep:Option<Source>){
        for tab in &mut self.entries{
            if Some(tab.source)!=keep{
                if tab.input.mode==crate::InputMode::Replace{tab.input.reset();}
                tab.cancel_conflict_review();
            }
        }
    }
    pub fn get(&self, source: Source) -> Option<&Tab> { self.entries.iter().find(|t| t.source == source) }
    pub fn get_mut(&mut self, source: Source) -> Option<&mut Tab> { self.entries.iter_mut().find(|t| t.source == source) }
    pub fn source_for(&self, id: u64) -> Option<Source> { self.entries.iter().find(|t| t.id == id).map(|t| t.source) }
    pub fn views(&self, active: Source) -> Vec<TabView> {
        self.entries.iter().map(|t| TabView { id: t.id, name: t.source.name(), active: t.source == active, dirty: t.dirty() }).collect()
    }
    pub fn can_open(&self, source: Source) -> bool { self.get(source).is_some() || self.entries.len() < MAX_TABS }
    pub fn open(&mut self, source: Source, loaded: Loaded) -> Result<(), EditError> {
        if self.get(source).is_some() { return Ok(()); }
        if !self.can_open(source) { return Err(EditError::Limit); }
        self.next_id = self.next_id.checked_add(1).ok_or(EditError::Limit)?;
        let syntax = match &loaded { Loaded::Text(text) => Syntax::build(text), _ => Syntax::default() };
        self.entries.push(Tab { id: self.next_id, source, content: loaded.into(), revision: 0, start: 0, external_change: false, observation:None, conflict_generation:0, conflict_review:false, recovery:None, search: None, selected_line: None, search_generation: 0, selection: Selection::default(), preferred_column: None, input: Input::default(), syntax, collapsed: Vec::new(), fold_generation:0 });
        Ok(())
    }
    pub fn adjacent(&self, id: u64, forward: bool) -> Option<u64> {
        let i = self.entries.iter().position(|tab|tab.id==id)?;
        let j = if forward { i.checked_add(1)? } else { i.checked_sub(1)? };
        self.entries.get(j).map(|tab|tab.id)
    }
    /// Reordering does not recreate a tab or change its content revision.
    pub fn move_adjacent(&mut self, id:u64, neighbor:u64, forward:bool) -> bool {
        if self.adjacent(id,forward)!=Some(neighbor) { return false; }
        let Some(i)=self.entries.iter().position(|tab|tab.id==id) else {return false;};
        let Some(j)=self.entries.iter().position(|tab|tab.id==neighbor) else {return false;};
        self.entries.swap(i,j);
        true
    }
    /// Exact current identities and revisions; no buffer text is copied.
    pub fn revisions(&self) -> Vec<(SourceToken, bool)> {
        self.entries.iter().map(|tab| (tab.token(), tab.dirty())).collect()
    }
    /// Close an explicitly reviewed set atomically. Validate every member
    /// before removing any, preserving order and the nearest surviving tab.
    pub fn close_reviewed(&mut self, targets: &[SourceToken], active: Source) -> Result<Option<Source>, EditError> {
        if targets.is_empty() || targets.len() > self.entries.len() { return Err(EditError::Missing); }
        for (i, token) in targets.iter().enumerate() {
            if targets[..i].iter().any(|t| t.tab == token.tab) { return Err(EditError::Stale); }
            if !self.entries.iter().any(|t| t.token() == *token) { return Err(EditError::Stale); }
        }
        let removed = |tab: &Tab| targets.iter().any(|t| t.tab == tab.id);
        let at = self.entries.iter().position(|tab| tab.source == active).unwrap_or(0);
        let next = self.entries.iter().find(|t| t.source == active && !removed(t))
            .or_else(|| self.entries.iter().skip(at).find(|t| !removed(t)))
            .or_else(|| self.entries[..at].iter().rev().find(|t| !removed(t)))
            .map(|t| t.source);
        self.entries.retain(|t| !removed(t));
        Ok(next)
    }
    pub fn close(&mut self, id: u64) -> Result<Option<Source>, EditError> {
        let i = self.entries.iter().position(|t| t.id == id).ok_or(EditError::Missing)?;
        if self.entries[i].dirty() { return Err(EditError::Dirty); }
        self.entries.remove(i);
        Ok(self.entries.get(i).or_else(|| self.entries.last()).map(|t| t.source))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn line_map_matches_physical_lines_and_byte_positions(){
        for text in ["","a","a\n","\r\n","a\r\n日本語\n\n","e\u{301}\n👩‍💻\r"]{
            let b=Buffer::new(text.into());
            assert_eq!(b.line_count(),input::editor_line_count(text));
            for (i,line) in text.split('\n').enumerate(){
                assert_eq!(b.line_start(i+1),input::line_start(text,i+1));
                assert_eq!(b.visible_line(i+1).map(|(_,s)|s),Some(line.strip_suffix('\r').unwrap_or(line)));
            }
            assert!(b.visible_line(0).is_none());
            assert!(b.visible_line(b.line_count()+1).is_none());
            for at in (0..=text.len()).filter(|&at|text.is_char_boundary(at)){
                assert_eq!(b.line_number(at),input::page_line(text,at));
            }
        }
        let text="\n".repeat(MAX_BUFFER_BYTES);
        let b=Buffer::new(text);
        assert_eq!(b.line_count(),MAX_BUFFER_BYTES+1);
        assert_eq!(b.visible_line(MAX_BUFFER_BYTES+1),Some((MAX_BUFFER_BYTES,"")));
    }
    #[test]
    fn line_map_rebuilds_after_each_change_and_preserves_failed_edit(){
        let mut b=Buffer::new("one\r\ntwo\n".into());
        assert_eq!(b.visible_line(2),Some((5,"two")));
        assert_eq!(b.replace(0..5,"日\n\n"),Ok(true));
        assert_eq!(b.line_count(),4);
        assert_eq!(b.visible_line(3),Some((5,"two")));
        assert_eq!(b.replace(1..2,"x"),Err(EditError::InvalidRange));
        assert_eq!(b.visible_line(3),Some((5,"two")));
        assert_eq!(b.edit(EditCommand::Undo),Ok(true));
        assert_eq!(b.visible_line(2),Some((5,"two")));
        assert_eq!(b.edit(EditCommand::Redo),Ok(true));
        assert_eq!(b.visible_line(3),Some((5,"two")));
        assert_eq!(b.edit(EditCommand::Discard),Ok(true));
        assert_eq!(b.line_count(),3);
        assert_eq!(b.visible_line(3),Some((9,"")));
    }
    #[test]
    fn unicode_range_undo_redo_and_branch() {
        let mut b = Buffer::new("aé日".into());
        assert_eq!(b.replace(2..3, "x"), Err(EditError::InvalidRange));
        assert_eq!(b.replace(1..3, "x"), Ok(true));
        assert!(b.dirty());
        assert_eq!(b.edit(EditCommand::Undo), Ok(true));
        assert!(!b.dirty());
        assert_eq!(b.edit(EditCommand::Redo), Ok(true));
        assert_eq!(b.text(), "ax日");
        assert_eq!(b.edit(EditCommand::Undo), Ok(true));
        assert_eq!(b.replace(0..1, "b"), Ok(true));
        assert!(!b.can(EditCommand::Redo));
        assert_eq!(b.edit(EditCommand::Discard), Ok(true));
        assert_eq!(b.text(), "aé日");
    }
    #[test]
    fn bounded_history_and_content_classification() {
        assert_eq!(classify(vec![0]), Loaded::Unsupported);
        assert_eq!(classify(vec![255]), Loaded::Unsupported);
        assert_eq!(classify(vec![b'x'; MAX_BUFFER_BYTES+1]), Loaded::Paged);
        let mut b = Buffer::new(String::new());
        assert_eq!(b.replace(0..0, &"x".repeat(MAX_LINE_BYTES+1)), Err(EditError::Limit));
        for _ in 0..MAX_HISTORY+3 { assert_eq!(b.edit(EditCommand::Comment), Ok(true)); }
        assert_eq!(b.undo.len(), MAX_HISTORY);
    }
    #[test]
    fn reviewed_batch_rejects_stale_or_duplicate_members_atomically() -> Result<(), EditError> {
        let mut tabs = Tabs::default();
        let a = Source::File { folder:0,file:0 };
        let b = Source::File { folder:0,file:1 };
        let c = Source::File { folder:0,file:2 };
        for source in [a,b,c] { tabs.open(source,Loaded::Text("x\n".into()))?; }
        let initial = tabs.revisions();
        let tab = tabs.get_mut(b).ok_or(EditError::Missing)?;
        tab.edit(tab.revision,EditCommand::Comment)?;
        assert_eq!(tabs.close_reviewed(&[initial[0].0,initial[1].0],b),Err(EditError::Stale));
        assert_eq!(tabs.close_reviewed(&[initial[0].0,initial[0].0],b),Err(EditError::Stale));
        assert_eq!(tabs.revisions().len(),3);
        let now = tabs.revisions();
        assert_eq!(tabs.close_reviewed(&[now[0].0,now[1].0],b)?,Some(c));
        assert_eq!(tabs.revisions().len(),1);
        assert_eq!(tabs.close_reviewed(&[now[2].0],c)?,None);
        Ok(())
    }

    #[test]
    fn tabs_limit_stale_revision_dirty_close() -> Result<(), EditError> {
        let mut tabs = Tabs::default();
        for file in 0..MAX_TABS { tabs.open(Source::File { folder: 0, file }, Loaded::Text("x".into()))?; }
        assert_eq!(tabs.open(Source::Large, Loaded::Paged), Err(EditError::Limit));
        let source = Source::File { folder: 0, file: 0 };
        let tab = tabs.get_mut(source).ok_or(EditError::Missing)?;
        let id = tab.id;
        assert_eq!(tab.edit(0, EditCommand::Comment), Ok(true));
        assert_eq!(tab.edit(0, EditCommand::Undo), Err(EditError::Stale));
        assert_eq!(tabs.close(id), Err(EditError::Dirty));
        let tab = tabs.get_mut(source).ok_or(EditError::Missing)?;
        assert_eq!(tab.edit(1, EditCommand::Discard), Ok(true));
        tabs.close(id)?;
        tabs.open(source, Loaded::Text("x".into()))?;
        assert_ne!(tabs.get(source).ok_or(EditError::Missing)?.id, id);
        Ok(())
    }
    #[test]
    fn dirty_refresh_does_not_overwrite_buffer() -> std::io::Result<()> {
        let mut tabs = Tabs::default();
        tabs.open(Source::File { folder: 0, file: 0 }, Loaded::Text("old".into())).map_err(|_| std::io::Error::other("open"))?;
        let tab = tabs.get_mut(Source::File { folder: 0, file: 0 }).ok_or_else(|| std::io::Error::other("missing"))?;
        assert_eq!(tab.edit(0, EditCommand::Comment), Ok(true));
        tab.refresh(Ok(Loaded::Text("external".into())))?;
        assert!(tab.external_change && tab.dirty());
        tab.refresh(Err(std::io::Error::from(std::io::ErrorKind::NotFound)))?;
        assert!(tab.dirty());
        assert_eq!(tab.edit(1, EditCommand::Discard), Ok(true));
        tab.refresh(Ok(Loaded::Text("external".into())))?;
        assert!(!tab.external_change && !tab.dirty());
        assert!(matches!(&tab.content, Content::Text(b) if b.text()=="external"));
        Ok(())
    }
}

#[cfg(test)]
mod replacement_tests{
    use super::*;
    #[test]
    fn over_budget_all_replacement_does_not_change_buffer_or_history()->Result<(),EditError>{
        let text="a".repeat(4090);
        let b=Buffer::new(text.clone());
        let s=Search::new(b.text(),"a",1)?;
        assert!(b.replacement(&s,&"b".repeat(20),true).is_err());
        assert_eq!(b.text(),text);
        assert!(!b.dirty()&&b.undo.is_empty());
        assert!(b.replacement(&s,"a",false).is_err());
        Ok(())
    }
}

#[cfg(test)]
mod conflict_tests{
    use super::*;
    #[test]
    fn disjoint_merge_is_conservative_and_preserves_utf8_crlf(){
        assert_eq!(merge_disjoint("α\r\nmiddle\r\nω","β\r\nmiddle\r\nω","α\r\nmiddle\r\n終").as_deref(),Some("β\r\nmiddle\r\n終"));
        assert_eq!(merge_disjoint("abc","axc","ayc"),None);
        assert_eq!(merge_disjoint("abc","aXbc","aYbc"),None);
        assert_eq!(merge_disjoint("abc","axc","axc").as_deref(),Some("axc"));
        assert_eq!(merge_disjoint("abc","axc","abc").as_deref(),Some("axc"));
        assert_eq!(merge_disjoint("abc","abc","ayc").as_deref(),Some("ayc"));
    }
    #[test]
    fn conflict_observation_generation_and_explicit_rebase()->Result<(),EditError>{
        let source=Source::File{folder:0,file:0};
        let mut tabs=Tabs::default();
        tabs.open(source,Loaded::Text("a middle z".into()))?;
        let tab=tabs.get_mut(source).ok_or(EditError::Missing)?;
        tab.replace(0,0..1,"b")?;
        tab.refresh(Ok(Loaded::Text("a middle y".into()))).map_err(|_|EditError::Missing)?;
        let first=tab.conflict_token().ok_or(EditError::Missing)?;
        assert_eq!(tab.observed_text(first),Some("a middle y"));
        assert_eq!(tab.resolve_conflict(first,ConflictChoice::MergeDisjoint),Err(EditError::Stale));
        assert!(tab.begin_conflict_review(first));
        let reviewed=tab.conflict_token().ok_or(EditError::Missing)?;
        assert_ne!(first,reviewed);
        tab.resolve_conflict(reviewed,ConflictChoice::MergeDisjoint)?;
        assert_eq!(tab.document_text(false),Some("b middle y"));
        assert_eq!(tab.document_text(true),Some("a middle y"));
        assert_eq!(tab.recovery_text(),Some("b middle z"));
        assert!(tab.dirty()&&!tab.external_change);
        assert!(!tab.can(EditCommand::Undo));
        assert!(tab.observed_text(reviewed).is_none());
        Ok(())
    }
    #[test]
    fn missing_observation_preserves_local_and_revokes_resolution()->Result<(),EditError>{
        let source=Source::File{folder:0,file:0};
        let mut tabs=Tabs::default();
        tabs.open(source,Loaded::Text("a".into()))?;
        let tab=tabs.get_mut(source).ok_or(EditError::Missing)?;
        tab.replace(0,0..1,"b")?;
        tab.refresh(Ok(Loaded::Text("c".into()))).map_err(|_|EditError::Missing)?;
        assert!(tab.begin_conflict_review(tab.conflict_token().ok_or(EditError::Missing)?));
        let old=tab.conflict_token().ok_or(EditError::Missing)?;
        tab.refresh(Err(std::io::ErrorKind::NotFound.into())).map_err(|_|EditError::Missing)?;
        assert!(matches!(&tab.observation,Some(ExternalObservation::Missing)));
        assert!(tab.observed_text(old).is_none());
        assert_eq!(tab.resolve_conflict(old,ConflictChoice::UseObserved),Err(EditError::Stale));
        assert!(tab.conflict_result(ConflictChoice::KeepLocal).is_none());
        assert_eq!(tab.document_text(false),Some("b"));
        assert!(tab.dirty());
        Ok(())
    }
}
