//! Source tabs, split, keyboard, native text and search.
//! Model remains the single owner and dispatcher; no new state or effects.
use super::*;

impl Model {
    pub fn split_axis(&self) -> Option<SplitAxis> {
        if self.workspace_active()&&self.workspace_view.pinned_display().is_some(){return Some(SplitAxis::SideBySide);}
        if self.display.panel != Panel::Source { return None; }
        self.split.as_ref().map(|s| s.axis)
    }
    pub fn split_display(&self) -> Option<&Display> {
        if self.workspace_active(){return self.workspace_view.pinned_display();}
        self.split_page.as_ref()
    }
    pub fn split_axis_action(&self, axis: SplitAxis) -> Option<Action> {
        if self.display.panel != Panel::Source || self.display.error.is_some() || self.display.loading { return None; }
        self.tabs.get(self.source)?;
        (self.split_axis() != Some(axis)).then_some(Action::SetSplit(axis))
    }
    pub fn split_action(&self, command: SplitCommand) -> Option<Action> {
        if self.workspace_active(){
            let command=match command{
                SplitCommand::Previous=>crate::WorkspaceCommand::PinPrevious,
                SplitCommand::Next=>crate::WorkspaceCommand::PinNext,
                SplitCommand::Close=>crate::WorkspaceCommand::UnpinDraft,
                _=>return None,
            };
            return self.workspace_view.pin_action(command);
        }
        if self.display.panel != Panel::Source || self.display.loading { return None; }
        let split = self.split.as_ref()?;
        let page = self.split_page.as_ref()?;
        let enabled = match command {
            SplitCommand::Previous => page.can_previous(),
            SplitCommand::Next => page.can_next(),
            SplitCommand::Close => true,
            SplitCommand::PinActive => self.tabs.get(self.source).is_some_and(|t|
                self.display.error.is_none() && (t.id != split.tab || self.display.start != split.start)),
            SplitCommand::Swap => !page.loading && page.error.is_none() && self.tabs.get(self.source).is_some()
                && self.display.error.is_none()
                && (self.tabs.get(self.source).is_some_and(|t| t.id != split.tab) || self.display.start != split.start),
        };
        enabled.then_some(Action::Split { generation: split.generation, command })
    }
    pub(super) fn next_split_generation(&mut self) -> Option<u64> {
        self.split_generation = self.split_generation.checked_add(1)?;
        Some(self.split_generation)
    }
    pub(super) fn set_split(&mut self, axis: SplitAxis) -> bool {
        if self.split_axis_action(axis).is_none() { return false; }
        let Some(tab) = self.tabs.get(self.source) else { return false; };
        let (id, revision) = (tab.id, tab.revision);
        let Some(generation) = self.next_split_generation() else { return false; };
        if let Some(split) = self.split.as_mut() {
            split.axis = axis;
            split.generation = generation;
        } else {
            self.split = Some(Split { axis, tab: id, start: self.display.start,
                generation, observed_revision: revision });
        }
        self.rebuild_split();
        true
    }
    pub(super) fn apply_split(&mut self, generation: u64, command: SplitCommand) -> bool {
        if self.split_action(command) != Some(Action::Split { generation, command }) { return false; }
        let Some(next) = self.next_split_generation() else { return false; };
        if command == SplitCommand::Close {
            if self.background_reads { self.reads.cancel(); }
            self.split = None;
            self.split_page = None;
            return true;
        }
        let Some(split) = self.split.as_mut() else { return false; };
        split.generation = next;
        match command {
            SplitCommand::Previous => split.start = split.start.saturating_sub(PAGE_SIZE),
            SplitCommand::Next => split.start += PAGE_SIZE,
            SplitCommand::PinActive => {
                let Some(tab) = self.tabs.get(self.source) else { return false; };
                split.tab = tab.id;
                split.start = self.display.start;
                split.observed_revision = tab.revision;
            }
            SplitCommand::Swap => {
                let Some(source) = self.tabs.source_for(split.tab) else { return false; };
                let Some(active) = self.tabs.get(self.source) else { return false; };
                let target_start = split.start;
                split.tab = active.id;
                split.start = self.display.start;
                split.observed_revision = active.revision;
                self.source = source;
                self.update_display(Panel::Source, target_start, false);
                return true;
            }
            SplitCommand::Close => return false,
        }
        self.rebuild_split();
        true
    }
    pub(super) fn rebuild_split(&mut self) {
        let previous = self.split_page.take();
        let Some(split) = self.split.as_ref() else { return; };
        let Some(source) = self.tabs.source_for(split.tab) else {
            // A clean tab was closed. Never retain a dangling reference.
            self.split = None;
            return;
        };
        if self.display.panel != Panel::Source || self.display.loading { return; }
        let Some(tab) = self.tabs.get(source) else { return; };
        let revision = tab.revision;
        let token = tab.token();
        let paged = matches!(&tab.content, Content::Paged);
        let unchanged = revision == split.observed_revision;
        let mut start = split.start;
        if revision != split.observed_revision {
            if let Some(count) = tab.lines() {
                start = start.min(count.saturating_sub(1) / PAGE_SIZE * PAGE_SIZE);
            } else { start = 0; }
        }
        // Invalidate queued UI events when any primary update rebuilds the preview.
        let Some(generation) = self.next_split_generation() else { self.split = None; return; };
        if let Some(split) = self.split.as_mut() {
            split.start = start;
            split.observed_revision = revision;
            split.generation = generation;
        }
        if self.background_reads {
            self.reads.cancel();
            if paged {
                // A primary in-memory edit need not reread an unrelated pinned
                // page. Explicit refresh/primary disk navigation clears this cache.
                if let Some(page) = previous.filter(|p| unchanged && !p.loading
                    && p.error.is_none() && p.start == start
                    && p.source_name.as_deref() == Some(source.name().as_str())) {
                    self.split_page = Some(page);
                    return;
                }
                let work = SourceWork::Page { source, token, split: Some(generation) };
                self.split_page = Some(self.enqueue_source(work, start, Self::loading_source(source, start)));
                return;
            }
        }
        self.split_page = Some(match self.source_page(source, start, false) {
            Ok(page) => page,
            Err(error) => {
                let mut page = Display::empty(Panel::Source, start);
                page.source_name = Some(source.name());
                page.error = Some(format!("{}", error.kind()));
                page
            }
        });
    }
    pub fn tabs(&self) -> Vec<TabView> { self.tabs.views(self.source) }
    pub fn tab_navigation_action(&self, forward:bool, reorder:bool) -> Option<Action> {
        if self.display.panel!=Panel::Source || self.display.loading { return None; }
        let id=self.tabs.get(self.source)?.id;
        let neighbor=self.tabs.adjacent(id,forward)?;
        Some(if reorder { Action::MoveTab{id,neighbor,forward} }
             else { Action::StepTab{from:id,to:neighbor,forward} })
    }
    pub fn tab_controls(&self) -> Vec<ControlSpec> {
        if self.display.panel!=Panel::Source || self.tabs.get(self.source).is_none() {return Vec::new();}
        let active=self.tabs.get(self.source).map(|t|t.id);
        vec![
            ("tab-prev",Text::TabPrevious,self.tab_navigation_action(false,false),false).into(),
            ("tab-next",Text::TabNext,self.tab_navigation_action(true,false),false).into(),
            ("tab-left",Text::TabMoveLeft,self.tab_navigation_action(false,true),false).into(),
            ("tab-right",Text::TabMoveRight,self.tab_navigation_action(true,true),false).into(),
            ("close-others",Text::CloseOthers,active.and_then(|id|self.close_request_action(CloseScope::Others(id))),false).into(),
            ("close-all-tabs",Text::CloseAllTabs,self.close_request_action(CloseScope::AllTabs),false).into(),
            ("reveal-source",Text::RevealSource,self.reveal_source_action(),false).into(),
        ]
    }
    pub fn editor_notice(&self) -> String { self.notice.map_or_else(String::new, |notice| notice.render(Locale::En)) }
    pub fn source_token(&self) -> Option<SourceToken> {
        if self.display.panel != Panel::Source || self.display.error.is_some() || self.display.loading { return None; }
        let tab = self.tabs.get(self.source)?;
        matches!(&tab.content, Content::Text(_)).then(|| tab.token())
    }
    pub fn input_mode(&self) -> Option<InputMode> {
        self.source_token()?;
        Some(self.tabs.get(self.source)?.input.mode)
    }
    pub fn input_status(&self) -> String {
        if self.source_token().is_none() { return String::new(); }
        let Some(tab) = self.tabs.get(self.source) else { return String::new(); };
        match tab.input.mode {
            InputMode::Find => format!("{}: {}│", self.text(Text::Find), tab.input.draft),
            InputMode::Line => format!("{}: {}│", self.text(Text::Line), tab.input.draft),
            InputMode::Replace => {
                let query=tab.search.as_ref().map_or("",|s|s.query.as_str());
                let mut status=format!("{} {:?} → {:?}│\n{}",self.text(Text::ReplaceInput),query,tab.input.draft,self.text(Text::ReplaceHint));
                for (all,label) in [(false,Text::ReplaceCurrent),(true,Text::ReplaceAll)]{
                    if let Some((count,bytes))=tab.reviewed_replacement(all){
                        status.push_str(&format!("\n{}: {count} · {bytes} {}",self.text(label),self.text(Text::Bytes)));
                    }
                }
                status
            }
            InputMode::Edit => tab.cursor_status().map_or_else(String::new, |(head, size, line)| {
                let mut status = format!("{} {head} · {} {size}\n{line}", self.text(Text::CursorByte), self.text(Text::SelectedBytes));
                if let Some(c) = self.composition().filter(|c| !c.text.is_empty()) {
                    status.push_str("\nIME: ");
                    status.push_str(&c.text);
                }
                status
            }),
        }
    }
    pub fn selected_text(&self, token: SourceToken) -> Option<String> {
        if self.source_token() != Some(token) || self.input_mode() != Some(InputMode::Edit) { return None; }
        self.tabs.get(self.source)?.selection_text().map(str::to_owned)
    }
    /// Only the currently visible primary editor may accept a pointer hit.
    /// No text mutation, revision change or draft cancellation occurs.
    pub fn pointer_select(&mut self, token: SourceToken, line: usize, byte: usize,
        mode: PointerSelection) -> bool {
        self.pointer_end();
        self.composition_cancel();
        if !self.pointer_hit_visible(token, line) {
            return false;
        }
        let Some(tab) = self.tabs.get_mut(self.source) else { return false; };
        if !tab.pointer_select(token, line, byte, mode) { return false; }
        self.notice = None;
        self.update_display(Panel::Source, self.display.start, false);
        true
    }
    pub(super) fn pointer_hit_visible(&self, token: SourceToken, line: usize) -> bool {
        self.source_token() == Some(token) && self.input_mode() == Some(InputMode::Edit)
            && self.display.rows.iter().any(|row| row.action == Some(Action::GoToLine { token, line }))
    }
    pub fn pointer_active(&self) -> bool {
        self.pointer_drag.is_some_and(|drag| self.source_token() == Some(drag.token)
            && self.input_mode() == Some(InputMode::Edit))
    }
    pub fn pointer_begin(&mut self, token: SourceToken, line: usize, byte: usize, mode: PointerSelection) -> bool {
        if !self.pointer_select(token, line, byte, mode) { return false; }
        let Some(tab) = self.tabs.get(self.source) else { return false; };
        self.pointer_drag = Some(pointer::PointerDrag { token, initial: tab.selection, mode });
        true
    }
    pub fn pointer_move(&mut self, token: SourceToken, line: usize, byte: usize) -> bool {
        let Some(drag) = self.pointer_drag else { return false; };
        if drag.token != token || !self.pointer_hit_visible(token, line) { return false; }
        let Some(tab) = self.tabs.get_mut(self.source) else { return false; };
        if !tab.pointer_drag(drag, line, byte) { return false; }
        self.update_display(Panel::Source, self.display.start, false);
        true
    }
    pub fn pointer_end(&mut self) -> bool { self.pointer_drag.take().is_some() }
    pub fn composition(&self) -> Option<&Composition> {
        self.composition.as_ref().filter(|c| self.source_token() == Some(c.token)
            && self.input_mode() == Some(InputMode::Edit))
    }
    pub fn composition_cancel(&mut self) -> bool { self.composition.take().is_some() }
    pub fn native_text(&self, token: SourceToken) -> Option<NativeText> {
        if self.source_token() != Some(token) || self.input_mode() != Some(InputMode::Edit) { return None; }
        let tab = self.tabs.get(self.source)?;
        let Content::Text(buffer) = &tab.content else { return None; };
        NativeText::new(buffer.text(), tab.selection, self.composition())
    }
    pub fn native_mark(&mut self, token: SourceToken, range: Option<std::ops::Range<usize>>,
        value: &str, selected: Option<std::ops::Range<usize>>) -> Result<(), EditError> {
        let projected = self.native_text(token).ok_or(EditError::Stale)?;
        if !projected.accepts_mark(range.as_ref()) { return Err(EditError::InvalidRange); }
        let cursor = match selected {
            Some(r) => {
                let bytes = byte_range(value, r).ok_or(EditError::InvalidRange)?;
                Some((bytes.start, bytes.end))
            }
            None => None,
        };
        self.composition_update(token, value, cursor)
    }
    pub fn native_replace(&mut self, token: SourceToken, range: Option<std::ops::Range<usize>>,
        value: &str) -> Result<bool, EditError> {
        let projected = self.native_text(token).ok_or(EditError::Stale)?;
        if projected.marked.is_some() {
            if !projected.accepts_mark(range.as_ref()) { return Err(EditError::InvalidRange); }
            return self.composition_commit(token, value);
        }
        let bytes = byte_range(&projected.text, range.unwrap_or(projected.selected))
            .ok_or(EditError::InvalidRange)?;
        // Native mutation may not split graphemes, including CRLF. Explicit
        // byte-range fixture APIs retain their separate exact-byte contract.
        if !unicode::boundary(&projected.text, bytes.start) || !unicode::boundary(&projected.text, bytes.end) {
            return Err(EditError::InvalidRange);
        }
        self.pointer_end();
        let tab = self.tabs.get_mut(self.source).ok_or(EditError::Missing)?;
        let (changed, line) = tab.native_replace(token, bytes, value)?;
        self.notice = None;
        self.update_display(Panel::Source, (line-1)/PAGE_SIZE*PAGE_SIZE, false);
        Ok(changed)
    }
    pub fn composition_update(&mut self, token: SourceToken, text: &str,
        cursor: Option<(usize, usize)>) -> Result<(), EditError> {
        if self.source_token() != Some(token) || self.input_mode() != Some(InputMode::Edit) {
            return Err(EditError::Stale);
        }
        let tab = self.tabs.get(self.source).ok_or(EditError::Missing)?;
        let selection = tab.selection;
        let mut next = self.composition().cloned().unwrap_or(Composition {
            token, original: selection, text: String::new(), cursor: None,
        });
        if next.token != token || next.original != selection { return Err(EditError::Stale); }
        next.update(text, cursor)?;
        self.pointer_end();
        self.composition = Some(next);
        Ok(())
    }
    pub fn composition_commit(&mut self, token: SourceToken, text: &str) -> Result<bool, EditError> {
        let Some(composition) = self.composition.take() else { return Err(EditError::Stale); };
        if composition.token != token || self.source_token() != Some(token)
            || self.input_mode() != Some(InputMode::Edit)
            || self.tabs.get(self.source).map(|t| t.selection) != Some(composition.original) {
            return Err(EditError::Stale);
        }
        // An empty commit is cancellation, not deletion of selected text.
        if text.is_empty() { return Ok(false); }
        if text.len() > MAX_PREEDIT_BYTES || text.chars().any(char::is_control) { return Err(EditError::InvalidQuery); }
        self.apply_keyboard(token, Key::Insert(text))
    }
    pub fn keyboard_input(&mut self, token: SourceToken, key: Key<'_>) -> bool {
        if self.source_token() != Some(token) { return false; }
        self.pointer_end();
        self.composition_cancel();
        match self.apply_keyboard(token, key) {
            Ok(handled) => { self.notice = None; handled }
            Err(error) => { self.notice = Some(Notice::EditRejected(error)); true }
        }
    }
    pub(super) fn apply_keyboard(&mut self, token: SourceToken, key: Key<'_>) -> Result<bool, EditError> {
        let tab = self.tabs.get_mut(self.source).ok_or(EditError::Missing)?;
        match key {
            Key::Find => { tab.input.open(InputMode::Find); return Ok(true); }
            Key::Line => { tab.input.open(InputMode::Line); return Ok(true); }
            Key::Replace => { tab.begin_replace()?;return Ok(true); }
            _ => {}
        }
        if tab.input.mode != InputMode::Edit {
            match key {
                Key::Insert(value) | Key::Paste(value) => tab.input.insert(value)?,
                Key::Backspace => tab.input.backspace(),
                Key::Escape => tab.input.reset(),
                Key::Enter => {
                    let mode = tab.input.mode;
                    let draft = tab.input.draft.clone();
                    match mode {
                        InputMode::Find => self.find_text(token, &draft)?,
                        InputMode::Line => self.goto_line(token, draft.parse::<usize>().map_err(|_| EditError::InvalidRange)?)?,
                        InputMode::Replace => {tab.prepare_replacement()?;return Ok(true);}
                        InputMode::Edit => return Ok(false),
                    }
                    if let Some(tab) = self.tabs.get_mut(self.source) { tab.input.reset(); }
                }
                _ => return Ok(false),
            }
            return Ok(true);
        }
        if matches!(key, Key::Copy | Key::PasteRequest) { return Ok(false); }
        let line = tab.keyboard_edit(token, key)?;
        self.update_display(Panel::Source, (line - 1) / PAGE_SIZE * PAGE_SIZE, false);
        Ok(true)
    }
    pub fn find_action(&self, query: FixtureQuery) -> Option<Action> {
        Some(Action::Find { token: self.source_token()?, query })
    }
    pub fn match_action(&self, forward: bool) -> Option<Action> {
        let token = self.source_token()?;
        let search = self.tabs.get(self.source)?.search.as_ref()?;
        (search.matches.len() > 1).then_some(Action::MatchStep { token, generation: search.generation, selected: search.selected, forward })
    }
    pub fn clear_find_action(&self) -> Option<Action> {
        let token = self.source_token()?;
        let generation = self.tabs.get(self.source)?.search.as_ref()?.generation;
        Some(Action::ClearFind { token, generation })
    }
    pub fn edge_line_action(&self, last: bool) -> Option<Action> {
        let token = self.source_token()?;
        let count = self.tabs.get(self.source)?.lines()?;
        (count > 0).then_some(Action::GoToLine { token, line: if last { count } else { 1 } })
    }
    pub fn search_status(&self) -> String { self.search_status_for(Locale::En) }
    pub fn search_status_for(&self, locale: Locale) -> String {
        if self.source_token().is_none() { return String::new(); }
        let Some(tab) = self.tabs.get(self.source) else { return String::new(); };
        let query = tab.search.as_ref().map_or_else(String::new, |s| s.status_for(locale));
        let selected = tab.selected_line.map_or_else(String::new, |line| format!("{} {line}", locale.text(Text::SelectedLine)));
        if query.is_empty() { selected } else if selected.is_empty() { query } else { format!("{query} · {selected}") }
    }
    /// Arbitrary literal text is supported by the model. The lab adapters
    /// also expose keyboard entry through the focused laboratory editor.
    pub fn find_text(&mut self, token: SourceToken, query: &str) -> Result<(), EditError> {
        self.pointer_end();
        self.composition_cancel();
        if self.source_token() != Some(token) { return Err(EditError::Stale); }
        let tab = self.tabs.get_mut(self.source).ok_or(EditError::Missing)?;
        let line = tab.find(token, query)?;
        let start = line.map_or(tab.start, |line| (line - 1) / PAGE_SIZE * PAGE_SIZE);
        self.notice = None;
        self.update_display(Panel::Source, start, false);
        Ok(())
    }
    pub fn goto_line(&mut self, token: SourceToken, line: usize) -> Result<(), EditError> {
        self.pointer_end();
        self.composition_cancel();
        if self.source_token() != Some(token) { return Err(EditError::Stale); }
        self.tabs.get_mut(self.source).ok_or(EditError::Missing)?.goto(token, line)?;
        self.notice = None;
        self.update_display(Panel::Source, (line - 1) / PAGE_SIZE * PAGE_SIZE, false);
        Ok(())
    }
    pub fn fold_batch_action(&self,collapse:bool)->Option<Action>{
        let token=self.source_token()?;
        let tab=self.tabs.get(self.source)?;
        tab.planned_folds(collapse)?;
        Some(Action::SetAllFolds{token,generation:tab.fold_generation,collapse})
    }
    pub fn editor_input_action(&self,find:bool)->Option<Action>{
        let token=self.source_token()?;
        let wanted=if find{InputMode::Find}else{InputMode::Line};
        (self.input_mode()!=Some(wanted)).then_some(Action::EditorInput{token,find})
    }
    pub fn editor_controls(&self)->Vec<ControlSpec>{
        if self.display.panel!=Panel::Source || self.tabs.get(self.source).is_none(){return Vec::new();}
        let mode=self.input_mode();
        let mut raw:Vec<RawPanelControl>=vec![
            ("comment",Text::Comment,self.editor_action(EditCommand::Comment),false),
            ("undo",Text::Undo,self.editor_action(EditCommand::Undo),false),
            ("redo",Text::Redo,self.editor_action(EditCommand::Redo),false),
            ("discard",Text::Discard,self.editor_action(EditCommand::Discard),false),
            ("fold-all",Text::FoldAll,self.fold_batch_action(true),false),
            ("unfold-all",Text::UnfoldAll,self.fold_batch_action(false),false),
            ("find-input",Text::Find,self.editor_input_action(true),mode==Some(InputMode::Find)),
            ("line-input",Text::GoToLine,self.editor_input_action(false),mode==Some(InputMode::Line)),
        ];
        if self.conflict_token().is_some(){
            raw.extend([
                ("conflict-review",Text::ConflictReview,self.conflict_review_action(),self.conflict_cancel_action().is_some()),
                ("conflict-keep",Text::ConflictKeep,self.conflict_resolve_action(ConflictChoice::KeepLocal),false),
                ("conflict-use",Text::ConflictUse,self.conflict_resolve_action(ConflictChoice::UseObserved),false),
                ("conflict-merge",Text::ConflictMerge,self.conflict_resolve_action(ConflictChoice::MergeDisjoint),false),
                ("conflict-cancel",Text::CloseCancel,self.conflict_cancel_action(),false),
            ]);
        }
        raw.into_iter().map(ControlSpec::from).collect()
    }

    pub fn open_replace_action(&self)->Option<Action>{
        let token=self.source_token()?;
        let tab=self.tabs.get(self.source)?;
        (tab.input.mode!=InputMode::Replace && tab.search.as_ref()?.current().is_some()).then_some(Action::OpenReplace(token))
    }
    pub fn replacement_action(&self,all:bool)->Option<Action>{
        let token=self.source_token()?;
        let tab=self.tabs.get(self.source)?;
        tab.reviewed_replacement(all)?;
        let search=tab.search.as_ref()?;
        Some(Action::ApplyReplacement{token,generation:tab.input.generation,search:search.generation,selected:search.selected,all})
    }
    pub(super) fn apply_replacement_action(&mut self,action:Action,all:bool)->bool{
        if self.replacement_action(all)!=Some(action){return false;}
        let Some(token)=self.source_token()else{return false;};
        let Some(tab)=self.tabs.get_mut(self.source)else{return false;};
        match tab.apply_replacement(token,all){
            Ok(line)=>{self.notice=None;self.update_display(Panel::Source,(line-1)/PAGE_SIZE*PAGE_SIZE,false);true}
            Err(error)=>{self.notice=Some(Notice::EditRejected(error));true}
        }
    }
    pub fn conflict_token(&self)->Option<ConflictToken>{
        self.source_token()?;
        self.tabs.get(self.source)?.conflict_token()
    }
    pub fn conflict_review_action(&self)->Option<Action>{
        let token=self.conflict_token()?;
        let tab=self.tabs.get(self.source)?;
        (!tab.conflict_reviewed() && token.generation<u64::MAX-1).then_some(Action::ReviewConflict(token))
    }
    pub fn conflict_cancel_action(&self)->Option<Action>{
        let token=self.conflict_token()?;
        self.tabs.get(self.source)?.conflict_reviewed().then_some(Action::CancelConflict(token))
    }
    pub fn conflict_resolve_action(&self,choice:ConflictChoice)->Option<Action>{
        let token=self.conflict_token()?;
        let tab=self.tabs.get(self.source)?;
        if !tab.conflict_reviewed(){return None;}
        tab.conflict_result(choice)?;
        Some(Action::ResolveConflict{token,choice})
    }
    pub fn observed_document_copy(&self,token:ConflictToken)->Option<String>{
        if self.conflict_token()!=Some(token){return None;}
        self.tabs.get(self.source)?.observed_text(token).map(str::to_owned)
    }
    pub fn recovery_document_copy(&self,token:SourceToken)->Option<String>{
        if self.source_token()!=Some(token){return None;}
        self.tabs.get(self.source)?.recovery_text().map(str::to_owned)
    }
    pub fn document_copy(&self,token:SourceToken,original:bool)->Option<String>{
        if self.source_token()!=Some(token){return None;}
        self.tabs.get(self.source)?.document_text(original).map(str::to_owned)
    }
    pub fn editor_search_controls(&self)->Vec<ControlSpec>{
        if self.source_token().is_none(){return Vec::new();}
        let raw:Vec<RawPanelControl>=vec![
            ("find-fixture",Text::FindFixture,self.find_action(FixtureQuery::Fixture),false),
            ("find-comment",Text::FindEdit,self.find_action(FixtureQuery::Comment),false),
            ("find-const",Text::FindConst,self.find_action(FixtureQuery::Const),false),
            ("previous-match",Text::PreviousMatch,self.match_action(false),false),
            ("next-match",Text::NextMatch,self.match_action(true),false),
            ("clear-find",Text::ClearFind,self.clear_find_action(),false),
            ("replace-input",Text::ReplaceInput,self.open_replace_action(),self.input_mode()==Some(InputMode::Replace)),
            ("replace-current",Text::ReplaceCurrent,self.replacement_action(false),false),
            ("replace-all",Text::ReplaceAll,self.replacement_action(true),false),
            ("first-line",Text::FirstLine,self.edge_line_action(false),false),
            ("last-line",Text::LastLine,self.edge_line_action(true),false),
        ];
        raw.into_iter().map(ControlSpec::from).collect()
    }
    pub fn editor_split_controls(&self)->Vec<ControlSpec>{
        if self.display.panel!=Panel::Source||self.tabs.get(self.source).is_none(){return Vec::new();}
        let raw:Vec<RawPanelControl>=vec![
            ("split-side",Text::SideBySide,self.split_axis_action(SplitAxis::SideBySide),self.split_axis()==Some(SplitAxis::SideBySide)),
            ("split-stack",Text::Stacked,self.split_axis_action(SplitAxis::Stacked),self.split_axis()==Some(SplitAxis::Stacked)),
            ("split-pin",Text::PinActive,self.split_action(SplitCommand::PinActive),false),
            ("split-swap",Text::SwapPanes,self.split_action(SplitCommand::Swap),false),
            ("split-close",Text::CloseSplit,self.split_action(SplitCommand::Close),false),
        ];
        raw.into_iter().map(ControlSpec::from).collect()
    }
    pub fn editor_action(&self, command: EditCommand) -> Option<Action> {
        if self.display.panel != Panel::Source || self.display.loading { return None; }
        let tab = self.tabs.get(self.source)?;
        tab.can(command).then_some(Action::Edit { tab: tab.id, revision: tab.revision, command })
    }
    pub fn editor_status(&self) -> String { self.editor_status_for(Locale::En) }
    pub fn editor_status_for(&self, locale: Locale) -> String {
        if self.display.panel != Panel::Source { return String::new(); }
        match self.tabs.get(self.source) {
            Some(tab) => {
                let mode = match &tab.content {
                    Content::Text(_) => if tab.dirty() { Text::Modified } else { Text::Unmodified },
                    Content::Paged => Text::LargeReadOnly,
                    Content::Unsupported => Text::Unsupported,
                };
                let mut status=locale.text(mode).to_owned();
                if tab.external_change{
                    use editor::ExternalObservation;
                    let kind=match tab.observation.as_ref(){
                        Some(ExternalObservation::Text(text))=>{
                            format!("{}: {} {}",locale.text(Text::ConflictObserved),text.len(),locale.text(Text::Bytes))
                        }
                        Some(ExternalObservation::Paged)=>locale.text(Text::LargeReadOnly).into(),
                        Some(ExternalObservation::Unsupported)=>locale.text(Text::Unsupported).into(),
                        Some(ExternalObservation::Missing)=>locale.text(Text::ConflictMissing).into(),
                        _=>locale.text(Text::Unavailable).into(),
                    };
                    status.push_str(&format!(" · {} · {kind}",locale.text(Text::External)));
                    if tab.conflict_reviewed(){
                        status.push_str(&format!("\n{}",locale.text(Text::ConflictHint)));
                        for (choice,label) in [(ConflictChoice::KeepLocal,Text::ConflictKeep),(ConflictChoice::UseObserved,Text::ConflictUse),(ConflictChoice::MergeDisjoint,Text::ConflictMerge)]{
                            if let Some(text)=tab.conflict_result(choice){
                                status.push_str(&format!("\n{}: {} {}",locale.text(label),text.len(),locale.text(Text::Bytes)));
                            }
                        }
                    }
                }
                if tab.recovery_text().is_some(){status.push_str(&format!("\n{}",locale.text(Text::ConflictRecoveryNotice)));}
                status
            }
            None => locale.text(Text::NotLoaded).into(),
        }
    }
    pub(super) fn read_source(&self) -> io::Result<Loaded> {
        read_source_fixture(&self.root, self.source)
    }
    pub(super) fn prepare_source(&mut self, refresh: bool) -> io::Result<()> {
        if self.tabs.get(self.source).is_some() {
            if refresh {
                let observed = self.read_source();
                if let Some(tab) = self.tabs.get_mut(self.source) { tab.refresh(observed)?; }
            }
            return Ok(());
        }
        let loaded = self.read_source()?;
        self.tabs.open(self.source, loaded).map_err(|_| io::Error::other("tab limit"))
    }
    /// Exact tab/revision and UTF-8 byte range; native typing adapter still pending.
    pub fn replace_editor_text(&mut self, tab: u64, revision: u64,
        range: std::ops::Range<usize>, text: &str) -> Result<bool, EditError> {
        self.pointer_end();
        self.composition_cancel();
        if self.display.panel != Panel::Source || self.display.loading { return Err(EditError::Stale); }
        let active = self.tabs.get_mut(self.source).ok_or(EditError::Missing)?;
        if active.id != tab { return Err(EditError::Stale); }
        let changed = active.replace(revision, range, text)?;
        if changed { self.update_display(Panel::Source, 0, false); }
        Ok(changed)
    }
}
