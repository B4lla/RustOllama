//! Terminal review, selection, and accepted page projection.
//! Model remains the single owner and dispatcher; no new state or effects.
use super::*;

impl Model {
    pub fn diff_mode(&self) -> DiffMode { self.diff_mode }
    pub fn terminal_recording(&self) -> TerminalRecording { self.terminal_recording }
    pub fn terminal_token(&self) -> Option<TerminalToken> {
        if self.display.panel != Panel::Terminal || self.display.loading || self.display.error.is_some() { return None; }
        self.terminal_index.as_ref()?;
        Some(TerminalToken { generation:self.terminal_generation, start:self.display.start, recording:self.terminal_recording })
    }
    pub(super) fn clear_terminal_state(&mut self) {
        self.terminal_view = None;
        self.clear_terminal_search();
        self.terminal_draft.clear();
        self.reset_terminal_selection();
    }
    pub(super) fn reset_terminal_selection(&mut self){
        if self.terminal_selection.is_some()||self.terminal_extend{
            self.terminal_selection_revision=self.terminal_selection_revision.saturating_add(1);
        }
        self.terminal_selection=None;
        self.terminal_extend=false;
    }
    pub fn terminal_range_mode(&self) -> bool { self.terminal_extend }
    pub(super) fn terminal_bounds(&self) -> Option<(usize,usize)> {
        let (a,b) = self.terminal_selection?;
        Some((a.min(b),a.max(b)))
    }
    pub(super) fn terminal_row_command(&self, index: usize) -> TerminalCommand {
        TerminalCommand::Row { index, selected:self.terminal_bounds().is_some_and(|(a,b)| a<=index && index<=b),
            matched:self.terminal_search.as_ref().is_some_and(|s| s.contains_line(index+1)) }
    }
    pub(super) fn terminal_row_action(&self,token:TerminalToken,index:usize)->Option<Action>{
        (self.terminal_selection_revision!=u64::MAX).then(||Action::Terminal {
            token,revision:self.terminal_selection_revision,command:self.terminal_row_command(index)
        })
    }
    pub(super) fn rebuild_terminal_view(&mut self) {
        let Some(token) = self.terminal_token() else { self.terminal_view=None; return; };
        // Query draft changes without changed match/selection flags need not
        // clone the page or invalidate toolkit row geometry.
        if self.terminal_view.as_ref().is_some_and(|view|view.start==self.display.start
            && view.rows.len()==self.display.rows.len()
            && view.rows.iter().zip(self.display.rows.iter()).all(|(old,raw)|
                old.index==raw.index && old.action==self.terminal_row_action(token,raw.index))){
            return;
        }
        let mut view = self.display.clone();
        let mut rows = Vec::with_capacity(view.rows.len());
        for row in view.rows.iter() {
            let mut row = row.clone();
            row.action = self.terminal_row_action(token,row.index);
            rows.push(row);
        }
        view.rows = std::sync::Arc::new(rows);
        self.terminal_view = Some(view);
    }
    pub fn terminal_status(&self) -> String {
        if self.terminal_token().is_none() { return String::new(); }
        let count = self.terminal_index.as_deref().map_or(0,TerminalIndex::count);
        let selected = self.terminal_bounds().map_or_else(||"0".to_owned(),|(a,b)|
            format!("{} ({}–{})",b-a+1,a+1,b+1));
        format!("{}: {count} · {}: {selected}", self.text(Text::Rows),self.text(Text::TerminalSelected))
    }
    pub fn terminal_draft(&self) -> &str { &self.terminal_draft }
    pub fn terminal_search_status(&self) -> String {
        if matches!(self.history_pending, Some(HistoryKey::Terminal(..))) { return self.text(Text::HistorySearching).into(); }
        if self.terminal_search_failed { return self.text(Text::ChatSearchFailed).into(); }
        self.terminal_search.as_ref().map_or_else(String::new,|s| s.status_for(self.locale()))
    }
    pub(super) fn clear_terminal_search(&mut self) {
        if matches!(self.history_pending, Some(HistoryKey::Terminal(..))) { self.cancel_history_search(); }
        self.terminal_search = None;
        self.terminal_search_failed = false;
    }
    pub fn terminal_focus_row(&self) -> Option<usize> {
        self.terminal_token()?;
        let line = self.terminal_search.as_ref()?.current()?.line.checked_sub(1)?;
        self.presentation_display().rows.iter().position(|r| r.index == line)
    }
    pub fn terminal_copy_token(&self, selection: bool) -> Option<TerminalCopyToken> {
        let page = self.terminal_token()?;
        let selection = if selection { Some(self.terminal_bounds()?) } else { None };
        if self.display.rows.is_empty() { return None; }
        Some(TerminalCopyToken { page,selection,
            selection_revision:selection.map(|_|self.terminal_selection_revision) })
    }
    pub fn terminal_copy(&self, token: TerminalCopyToken) -> Option<String> {
        if self.terminal_copy_token(token.selection.is_some()) != Some(token) { return None; }
        let index = self.terminal_index.as_ref()?;
        let (start,end) = token.selection.map_or((token.page.start,token.page.start+PAGE_SIZE),|(a,b)| (a,b+1));
        index.copy(start,end.min(index.count())).map(str::to_owned)
    }
    pub fn terminal_action(&self, command: TerminalCommand) -> Option<Action> {
        let token = self.terminal_token()?;
        let index = self.terminal_index.as_ref()?;
        if self.terminal_selection_revision==u64::MAX{return None;}
        let enabled = match command {
            TerminalCommand::First => token.start != 0,
            TerminalCommand::Last => token.start != index.last_start(),
            TerminalCommand::ClearSelection => self.terminal_selection.is_some(),
            TerminalCommand::ToggleRange => !self.display.rows.is_empty(),
            TerminalCommand::SelectPage => self.display.rows.first().zip(self.display.rows.last())
                .is_some_and(|(a,b)|self.terminal_selection!=Some((a.index,b.index))),
            TerminalCommand::ClearSearch => self.terminal_search.is_some() || self.terminal_search_failed ||
                matches!(self.history_pending, Some(HistoryKey::Terminal(..))) || !self.terminal_draft.is_empty(),
            TerminalCommand::Step { search,selected,forward:_ } => self.terminal_search.as_ref().is_some_and(|s|
                s.generation == search && s.selected == selected && s.matches.len()>1),
            TerminalCommand::Row { index,.. } => self.display.rows.iter().any(|r| r.index == index)
                && self.terminal_row_command(index) == command,
        };
        enabled.then_some(Action::Terminal { token,revision:self.terminal_selection_revision,command })
    }
    pub fn terminal_step(&self, forward: bool) -> Option<Action> {
        let s = self.terminal_search.as_ref()?;
        self.terminal_action(TerminalCommand::Step { search:s.generation,selected:s.selected,forward })
    }
    /// Explicit bounded literal search. Native mode uses the shared worker;
    /// the visible recording and selection remain usable while it runs.
    pub fn terminal_find(&mut self, token: TerminalToken, query: &str) -> Result<(), EditError> {
        if self.terminal_token() != Some(token) { return Err(EditError::Stale); }
        search::Search::validate_query(query)?;
        let generation = self.terminal_search_generation.checked_add(1).ok_or(EditError::Limit)?;
        let index = Arc::clone(self.terminal_index.as_ref().ok_or(EditError::Missing)?);
        self.clear_terminal_search();
        self.terminal_search_generation = generation;
        self.terminal_draft = query.to_owned();
        if self.background_reads {
            let key = HistoryKey::Terminal(token, generation);
            let work = HistoryWork::Terminal { token, revision: generation, index, query: query.to_owned() };
            if self.reads.enqueue(self.root.clone(), token.start, ReadStore::History(work)).is_err() {
                self.terminal_search_failed = true;
                self.rebuild_terminal_view();
                return Err(EditError::Limit);
            }
            self.history_pending = Some(key);
            self.rebuild_terminal_view();
        } else {
            self.accept_terminal_search(search::Search::new(index.plain(),query,generation)?);
        }
        Ok(())
    }
    pub(super) fn accept_terminal_search(&mut self, result: search::Search) {
        let target = result.current().map(|m| (m.line-1)/PAGE_SIZE*PAGE_SIZE);
        self.terminal_search = Some(result);
        if let Some(start) = target.filter(|&start| start != self.display.start) {
            self.update_display(Panel::Terminal,start,false);
        } else { self.rebuild_terminal_view(); }
    }
    pub fn terminal_key(&mut self, token: TerminalToken, key: Key<'_>) -> bool {
        if self.terminal_token() != Some(token) { return false; }
        match key {
            Key::Insert(value) | Key::Paste(value) => {
                if value.chars().any(char::is_control) || self.terminal_draft.len().saturating_add(value.len()) > MAX_QUERY_BYTES { return false; }
                self.terminal_draft.push_str(value);
                self.clear_terminal_search();
                self.rebuild_terminal_view();
            }
            Key::Backspace => {
                if self.terminal_draft.is_empty() { return false; }
                let start = unicode::previous(&self.terminal_draft,self.terminal_draft.len());
                self.terminal_draft.truncate(start);
                self.clear_terminal_search();
                self.rebuild_terminal_view();
            }
            Key::Enter => {
                let query = self.terminal_draft.clone();
                if query.is_empty() { self.clear_terminal_search(); self.rebuild_terminal_view(); }
                else { let _ = self.terminal_find(token,&query); }
            }
            Key::Escape => { self.terminal_draft.clear(); self.clear_terminal_search(); self.rebuild_terminal_view(); }
            _ => return false,
        }
        true
    }
    pub(super) fn apply_terminal(&mut self, token: TerminalToken, revision:u64, command: TerminalCommand) -> bool {
        if self.terminal_action(command) != Some(Action::Terminal { token,revision,command }) { return false; }
        if matches!(command,TerminalCommand::ClearSelection|TerminalCommand::ToggleRange|TerminalCommand::SelectPage|TerminalCommand::Row{..}){
            let Some(next)=self.terminal_selection_revision.checked_add(1)else{return false;};
            self.terminal_selection_revision=next;
        }
        let target = match command {
            TerminalCommand::First => Some(0),
            TerminalCommand::Last => self.terminal_index.as_deref().map(TerminalIndex::last_start),
            TerminalCommand::ClearSelection => { self.terminal_selection = None; None }
            TerminalCommand::ToggleRange => { self.terminal_extend = !self.terminal_extend; None }
            TerminalCommand::SelectPage => {
                self.terminal_selection=self.display.rows.first().zip(self.display.rows.last()).map(|(a,b)|(a.index,b.index));
                None
            }
            TerminalCommand::ClearSearch => { self.clear_terminal_search(); self.terminal_draft.clear(); None }
            TerminalCommand::Step { forward,.. } => self.terminal_search.as_mut().and_then(|s| s.step(forward))
                .map(|m| (m.line-1)/PAGE_SIZE*PAGE_SIZE),
            TerminalCommand::Row { index,.. } => {
                let anchor = if self.terminal_extend { self.terminal_selection.map_or(index,|(a,_)| a) } else { index };
                self.terminal_selection = Some((anchor,index)); None
            }
        };
        if let Some(start) = target.filter(|&start| start != self.display.start) {
            self.update_display(Panel::Terminal,start,false);
        } else { self.rebuild_terminal_view(); }
        true
    }
}
