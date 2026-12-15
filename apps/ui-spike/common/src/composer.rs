//! Memory-only chat preparation. No provider, filesystem, attachment read,
//! IPC, task, or generation authority is available in this module.
use crate::{Key, Locale, Selection, Text, unicode};
use std::ops::Range;
use crate::studio::{StudioItem, Exposure, RequestedToolset};
use crate::context_plan::{ContextPlan, ContextCommand, CompactPolicy};

pub const MAX_DRAFT_BYTES: usize = 4096;
const MAX_DRAFT_LINES: usize = 32;
const MAX_HISTORY: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Route { #[default] Unselected, Local, Codex, Claude }
impl Route {
    pub fn label(self) -> Text {
        match self { Self::Unselected => Text::ComposeNoRoute, Self::Local => Text::ComposeLocal,
            Self::Codex => Text::ComposeCodex, Self::Claude => Text::ComposeClaude }
    }
}
/// Fixed fixture references, not attachments or paths accepted from content.
/// They never read or transmit bytes or assert model compatibility.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContextRef { Source, Changes, Terminal }
impl ContextRef {
    pub const ALL: [Self;3] = [Self::Source,Self::Changes,Self::Terminal];
    pub fn label(self) -> Text {
        match self { Self::Source => Text::ComposeSource, Self::Changes => Text::ComposeChanges,
            Self::Terminal => Text::ComposeTerminal }
    }
    pub(crate) fn bit(self) -> u8 { match self { Self::Source=>1,Self::Changes=>2,Self::Terminal=>4 } }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ComposerToken { pub chat_generation: u64, pub revision: u64 }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ComposeCommand {
    Route(Route), ToggleContext(ContextRef), Prepare, BackToDraft, RequestClear, ConfirmClear, CancelClear,
    Undo, Redo, Exposure(StudioItem,Exposure),
}
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Draft { text: String, selection: Selection }
#[derive(Default)]
pub(crate) struct Composer {
    draft: Draft,
    undo: Vec<Draft>,
    redo: Vec<Draft>,
    route: Route,
    context: u8,
    context_plan: ContextPlan,
    toolset: RequestedToolset,
    revision: u64,
    prepared: bool,
    confirm_clear: bool,
    preferred_column: Option<usize>,
}
impl Composer {
    pub(crate) fn from_body(body:&str)->Self {
        Self {draft:Draft {text:body.into(),selection:Selection::collapsed(body.len())},..Self::default()}
    }
    pub(crate) fn body_text(&self)->&str { &self.draft.text }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn reset_chat_scope(&mut self){
        let revision=self.revision.saturating_add(1);*self=Self::default();self.revision=revision;
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn clear_saved(&mut self,revision:u64)->bool{
        if self.revision!=revision||self.draft.text.is_empty()||!self.advance(){return false;}
        self.draft=Draft::default();self.undo.clear();self.redo.clear();self.invalidate();true
    }
    pub fn exposure(&self,item:StudioItem)->Exposure { self.toolset.mode(item) }
    pub fn toolset_status(&self,locale:Locale)->String { self.toolset.status(locale) }
    pub fn context_policy(&self)->CompactPolicy {self.context_plan.policy}
    pub fn context_pinned(&self,item:ContextRef)->bool {self.context_plan.pins & item.bit()!=0}
    pub fn context_preview(&self)->Option<u8> {self.context_plan.preview}
    pub fn context_count(&self)->u32 {self.context.count_ones()}
    pub fn context_eligible(&self)->u8 {self.context_plan.eligible(self.context)}
    pub fn context_can(&self,command:ContextCommand)->bool {
        self.revision!=u64::MAX && !self.confirm_clear && self.context_plan.allowed(self.context,self.route!=Route::Unselected,command)
    }
    pub fn context_apply(&mut self,command:ContextCommand)->bool {
        if !self.context_can(command) || !self.advance() {return false;}
        if !self.context_plan.apply(&mut self.context,self.route!=Route::Unselected,command) {return false;}
        self.prepared=false;true
    }
    pub fn dismiss_context_preview(&mut self) {
        if self.context_plan.preview.take().is_some() {let _=self.advance();}
    }
    pub fn revision(&self) -> u64 { self.revision }
    pub fn route(&self) -> Route { self.route }
    pub fn has_context(&self, item: ContextRef) -> bool { self.context & item.bit()!=0 }
    pub fn has_draft(&self) -> bool { !self.draft.text.is_empty() || self.context!=0 || self.route!=Route::Unselected || self.toolset.any() || self.context_plan.has_options() }
    pub fn prepared(&self) -> bool { self.prepared }
    pub fn confirming(&self) -> bool { self.confirm_clear }
    fn advance(&mut self) -> bool {
        let Some(next)=self.revision.checked_add(1) else { return false; };
        self.revision=next;
        true
    }
    fn invalidate(&mut self) { self.preferred_column=None; self.prepared=false; self.confirm_clear=false; self.context_plan.invalidate(self.context); }
    pub fn dismiss_transient(&mut self) {
        if self.prepared || self.confirm_clear {
            // Exhaustion fails closed for future commands, even after dismissal.
            let _=self.advance();
            self.invalidate();
        }
    }
    pub fn enabled(&self, command: ComposeCommand) -> bool {
        if self.revision==u64::MAX { return false; }
        if self.confirm_clear { return matches!(command,ComposeCommand::ConfirmClear|ComposeCommand::CancelClear); }
        match command {
            ComposeCommand::Route(route) => route!=self.route,
            ComposeCommand::ToggleContext(item) => self.context_plan.pins & item.bit()==0,
            ComposeCommand::Exposure(item,mode) => self.exposure(item)!=mode,
            ComposeCommand::Prepare => !self.prepared && self.route!=Route::Unselected && !self.draft.text.trim().is_empty(),
            ComposeCommand::BackToDraft => self.prepared,
            ComposeCommand::RequestClear => self.has_draft(),
            ComposeCommand::ConfirmClear | ComposeCommand::CancelClear => false,
            ComposeCommand::Undo => !self.undo.is_empty(),
            ComposeCommand::Redo => !self.redo.is_empty(),
        }
    }
    fn push(history: &mut Vec<Draft>, draft: Draft) {
        if history.len()==MAX_HISTORY { history.remove(0); }
        history.push(draft);
    }
    fn restore(&mut self, undo: bool) {
        let (from,to)=if undo { (&mut self.undo,&mut self.redo) } else { (&mut self.redo,&mut self.undo) };
        if let Some(previous)=from.pop() {
            Self::push(to,std::mem::replace(&mut self.draft,previous));
        }
    }
    pub fn apply(&mut self, command: ComposeCommand) -> bool {
        if !self.enabled(command) || !self.advance() { return false; }
        match command {
            ComposeCommand::Prepare => { self.prepared=true; }
            ComposeCommand::BackToDraft => self.prepared=false,
            ComposeCommand::RequestClear => { self.prepared=false; self.confirm_clear=true; }
            ComposeCommand::CancelClear => self.confirm_clear=false,
            ComposeCommand::ConfirmClear => {
                self.draft=Draft::default(); self.undo.clear(); self.redo.clear();
                self.route=Route::Unselected; self.context=0; self.context_plan=ContextPlan::default(); self.toolset=RequestedToolset::default(); self.invalidate();
            }
            ComposeCommand::Route(route) => { self.route=route; self.context_plan.policy=CompactPolicy::NativeDefault; self.invalidate(); }
            ComposeCommand::ToggleContext(item) => { self.context^=item.bit(); self.invalidate(); }
            ComposeCommand::Exposure(item,mode) => { self.toolset.set(item,mode); self.invalidate(); }
            ComposeCommand::Undo => { self.restore(true); self.invalidate(); }
            ComposeCommand::Redo => { self.restore(false); self.invalidate(); }
        }
        true
    }
    fn candidate(&self, range: Range<usize>, value: &str) -> Option<(String,usize)> {
        // The size guard precedes allocation, including on clipboard paste.
        if range.start>range.end || self.draft.text.get(range.clone()).is_none()
            || value.len()>MAX_DRAFT_BYTES
            || self.draft.text.len()-range.len()+value.len()>MAX_DRAFT_BYTES { return None; }
        // Normalize platform CRLF only, reject lone CR and other controls.
        let value=value.replace("\r\n","\n");
        if value.chars().any(|c| c.is_control() && !matches!(c,'\n'|'\t')) { return None; }
        let mut next=self.draft.text.clone();
        let at=range.start+value.len();
        next.replace_range(range,&value);
        if next.split('\n').count()>MAX_DRAFT_LINES || next==self.draft.text { return None; }
        let at=unicode::ceil(&next,at);
        Some((next,at))
    }
    fn replace(&mut self,range:Range<usize>,value:&str)->bool{
        let Some((next,at))=self.candidate(range,value)else{return false;};
        if !self.advance(){return false;}
        Self::push(&mut self.undo,std::mem::replace(&mut self.draft,Draft { text:next,selection:Selection::collapsed(at) }));
        self.redo.clear();
        self.invalidate();
        true
    }
    pub(crate) fn reuse_candidate(&self,value:&str,replace:bool)->Option<(String,usize)>{
        if self.confirm_clear || self.revision==u64::MAX{return None;}
        let end=self.draft.text.len();
        let range=if replace{0..end}else{end..end};
        self.candidate(range,value)
    }
    pub(crate) fn reuse(&mut self,value:&str,replace:bool)->bool{
        if self.reuse_candidate(value,replace).is_none(){return false;}
        let end=self.draft.text.len();
        self.replace(if replace{0..end}else{end..end},value)
    }
    pub fn selected_text(&self) -> Option<&str> {
        if self.confirm_clear { return None; }
        let range=self.draft.selection.range();
        if range.is_empty() { return None; }
        self.draft.text.get(range)
    }
    pub fn key(&mut self, key: Key<'_>) -> bool {
        if self.confirm_clear {
            return key==Key::Escape && self.apply(ComposeCommand::CancelClear);
        }
        let sel=self.draft.selection;
        match key {
            Key::Insert(value)|Key::Paste(value) => self.replace(sel.range(),value),
            Key::Enter => self.replace(sel.range(),"\n"),
            Key::Backspace|Key::Delete => self.replace(sel.deletion(&self.draft.text,key==Key::Backspace),""),
            Key::DeleteWordBackward|Key::DeleteWordForward =>
                self.replace(sel.word_deletion(&self.draft.text,key==Key::DeleteWordBackward),""),
            Key::Cut if self.selected_text().is_some() => self.replace(sel.range(),""),
            Key::Undo => self.apply(ComposeCommand::Undo),
            Key::Redo => self.apply(ComposeCommand::Redo),
            Key::Escape => self.apply(ComposeCommand::BackToDraft),
            Key::Move(motion,extend) => {
                let mut preferred=self.preferred_column;
                let next=if matches!(motion,crate::Motion::Up|crate::Motion::Down|crate::Motion::PageUp|crate::Motion::PageDown){
                    crate::input::vertical_move(sel,&self.draft.text,motion,extend,&mut preferred)
                }else{preferred=None;sel.moved(&self.draft.text,motion,extend)};
                if next==sel || !self.advance() { return false; }
                self.preferred_column=preferred;
                self.draft.selection=next;
                true
            }
            Key::SelectAll => {
                let next=Selection { anchor:0,head:self.draft.text.len() };
                if next==sel || !self.advance() { return false; }
                self.preferred_column=None;
                self.draft.selection=next;
                true
            }
            _ => false,
        }
    }
    /// Compact excerpt of the actual draft around its caret; never used as
    /// clipboard payload. Limits presentation without hiding the byte count.
    pub fn excerpt(&self) -> String {
        let text=&self.draft.text;
        let caret=self.draft.selection.head;
        let mut start=caret;
        let mut end=caret;
        for _ in 0..96 {
            if start>0 { start=unicode::previous(text,start); }
            if end<text.len() { end=unicode::next(text,end); }
        }
        // Keep a compact fixed-line preview; newlines and tabs are explicit.
        let show=|s:&str| s.replace('\n',"↵ ").replace('\t',"⇥ ");
        format!("{}{}│{}{}",if start>0 {"…"} else {""},show(&text[start..caret]),
            show(&text[caret..end]),if end<text.len() {"…"} else {""})
    }
    pub fn status(&self, locale: Locale) -> String {
        let state=if self.confirm_clear { Text::ComposeClearQuestion } else if self.prepared { Text::ComposePrepared } else { Text::ComposeOffline };
        format!("{} · {}/{} {} · {}: {}",locale.text(state),self.draft.text.len(),MAX_DRAFT_BYTES,
            locale.text(Text::Bytes),locale.text(Text::SelectedBytes),self.draft.selection.range().len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Motion;
    #[test]
    fn unicode_multiline_selection_undo_redo_and_copy() {
        let mut c=Composer::default();
        assert!(c.key(Key::Paste("a👩‍💻\r\nb")));
        assert_eq!(c.draft.text,"a👩‍💻\nb");
        assert!(c.key(Key::Move(Motion::DocumentStart,false)));
        assert!(c.key(Key::Move(Motion::Right,false)));
        assert!(c.key(Key::Move(Motion::Right,true)));
        assert_eq!(c.selected_text(),Some("👩‍💻"));
        assert!(c.key(Key::Cut));
        assert_eq!(c.draft.text,"a\nb");
        assert!(c.key(Key::Undo));
        assert_eq!(c.selected_text(),Some("👩‍💻"));
        assert!(c.key(Key::Redo));
        assert_eq!(c.draft.text,"a\nb");
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]
    fn reset_chat_scope_clears_undo_and_route_without_reusing_revision(){
        let mut c=Composer::default();assert!(c.key(Key::Insert("old scope")));
        assert!(c.apply(ComposeCommand::Route(Route::Local)));
        let old=c.revision();c.reset_chat_scope();
        assert!(c.revision()>old);assert!(!c.has_draft());assert!(!c.enabled(ComposeCommand::Undo));assert_eq!(c.route(),Route::Unselected);
    }
    #[test]
    fn reuse_preserves_route_and_history_and_is_one_undo(){
        let mut c=Composer::default();
        assert!(c.key(Key::Insert("old draft")));
        assert!(c.apply(ComposeCommand::Route(Route::Local)));
        assert!(c.apply(ComposeCommand::ToggleContext(ContextRef::Changes)));
        assert!(c.apply(ComposeCommand::Prepare));
        assert_eq!(c.reuse_candidate("edited\r\nbody",true).map(|p|p.0).as_deref(),Some("edited\nbody"));
        assert!(c.reuse("edited\r\nbody",true));
        assert!(!c.prepared());
        assert_eq!(c.route(),Route::Local);
        assert!(c.has_context(ContextRef::Changes));
        assert!(c.apply(ComposeCommand::Undo));
        assert_eq!(c.body_text(),"old draft");
        assert!(c.apply(ComposeCommand::Redo));
        assert_eq!(c.body_text(),"edited\nbody");
        let revision=c.revision();
        assert!(!c.reuse(&"x".repeat(MAX_DRAFT_BYTES),false));
        assert_eq!(revision,c.revision());
        assert_eq!(c.body_text(),"edited\nbody");
    }

    #[test]
    fn vertical_movement_keeps_preferred_column_after_short_line(){
        let mut c=Composer::default();
        assert!(c.key(Key::Insert("abcdef\nx\nabcdef")));
        assert!(c.key(Key::Move(Motion::DocumentStart,false)));
        for _ in 0..5{assert!(c.key(Key::Move(Motion::Right,false)));}
        assert!(c.key(Key::Move(Motion::Down,false)));
        assert!(c.key(Key::Move(Motion::Down,false)));
        assert_eq!(c.draft.selection.head,14);
        assert!(c.key(Key::Move(Motion::Left,false)));
        assert!(c.key(Key::Move(Motion::Up,false)));
        assert!(c.key(Key::Move(Motion::Up,false)));
        assert_eq!(c.draft.selection.head,4);
    }

    #[test]
    fn preparation_requires_explicit_route_and_nonblank_draft() {
        let mut c=Composer::default();
        assert!(!c.apply(ComposeCommand::Prepare));
        assert!(c.apply(ComposeCommand::Route(Route::Local)));
        assert!(c.key(Key::Insert(" ")));
        assert!(!c.apply(ComposeCommand::Prepare));
        assert!(c.key(Key::Insert("hello")));
        assert!(c.apply(ComposeCommand::Prepare));
        assert!(c.prepared());
        assert!(!c.apply(ComposeCommand::Prepare));
        assert!(c.apply(ComposeCommand::ToggleContext(ContextRef::Source)));
        assert!(!c.prepared());
        assert!(c.has_context(ContextRef::Source));
        assert!(c.apply(ComposeCommand::Prepare));
        assert!(c.key(Key::Enter));
        assert!(!c.prepared());
    }
    #[test]
    fn bounds_reject_without_mutating_revision_or_history() {
        let mut c=Composer::default();
        assert!(c.key(Key::Insert("hello")));
        let revision=c.revision();
        assert!(!c.key(Key::Paste(&"a".repeat(MAX_DRAFT_BYTES))));
        assert!(!c.key(Key::Paste(&"\n".repeat(MAX_DRAFT_LINES))));
        assert!(!c.key(Key::Paste("a\0b")));
        assert_eq!(c.revision(),revision);
        assert_eq!(c.draft.text,"hello");
        assert_eq!(c.undo.len(),1);
        for _ in 0..MAX_HISTORY+3 { assert!(c.key(Key::Insert("x"))); }
        assert_eq!(c.undo.len(),MAX_HISTORY);
        assert!(c.key(Key::Undo));
        assert!(c.key(Key::Insert("y")));
        assert!(!c.key(Key::Redo));
    }
    #[test]
    fn clear_requires_confirmation_and_discards_history() {
        let mut c=Composer::default();
        assert!(c.key(Key::Insert("private draft")));
        assert!(c.apply(ComposeCommand::Route(Route::Claude)));
        assert!(c.apply(ComposeCommand::ToggleContext(ContextRef::Changes)));
        assert!(!c.apply(ComposeCommand::ConfirmClear));
        assert!(c.apply(ComposeCommand::RequestClear));
        assert!(c.confirming());
        assert!(!c.key(Key::Insert("no")));
        assert!(c.key(Key::Escape));
        assert!(c.has_draft());
        assert!(c.apply(ComposeCommand::RequestClear));
        assert!(c.apply(ComposeCommand::ConfirmClear));
        assert!(!c.has_draft());
        assert!(!c.enabled(ComposeCommand::Undo));
        assert_eq!(c.route(),Route::Unselected);
    }
    #[test]
    fn excerpt_is_bounded_and_never_used_for_copy() {
        let mut c=Composer::default();
        let text="a".repeat(2000);
        assert!(c.key(Key::Insert(&text)));
        assert!(c.excerpt().starts_with('…'));
        assert!(c.excerpt().chars().count()<200);
        assert!(c.key(Key::SelectAll));
        assert_eq!(c.selected_text(),Some(text.as_str()));
        c.revision=u64::MAX;
        assert!(!c.key(Key::Backspace));
        assert!(!c.apply(ComposeCommand::RequestClear));
    }
}
