//! Composer and chat review, selection, and copy.
//! Model remains the single owner and dispatcher; no new state or effects.
use super::*;

impl Model {
    pub fn chat_mode(&self) -> ChatMode { self.chat_mode }
    pub fn composer_token(&self) -> Option<ComposerToken> {
        self.chat_token()?;
        Some(ComposerToken { chat_generation:self.chat_generation,revision:self.composer.revision() })
    }
    pub fn compose_route(&self) -> Route { self.composer.route() }
    pub fn compose_has_context(&self, item: ContextRef) -> bool { self.composer.has_context(item) }
    pub fn compose_prepared(&self) -> bool { self.composer.prepared() }
    pub fn compose_confirming(&self) -> bool { self.composer.confirming() }
    pub fn compose_excerpt(&self) -> String { self.composer.excerpt() }
    pub fn compose_status(&self) -> String { self.composer.status(self.locale()) }
    pub fn compose_selected_text(&self, token: ComposerToken) -> Option<String> {
        if self.composer_token()!=Some(token) { return None; }
        self.composer.selected_text().map(str::to_owned)
    }
    pub fn compose_action(&self, command: ComposeCommand) -> Option<Action> {
        let token=self.composer_token()?;
        self.composer.enabled(command).then_some(Action::Compose { token,command })
    }
    pub fn compose_key(&mut self, token: ComposerToken, key: Key<'_>) -> bool {
        if self.composer_token()!=Some(token) { return false; }
        self.composer.key(key)
    }
    pub(super) fn apply_compose(&mut self, token: ComposerToken, command: ComposeCommand) -> bool {
        if self.compose_action(command)!=Some(Action::Compose { token,command }) { return false; }
        self.composer.apply(command)
    }
    pub fn chat_token(&self) -> Option<ChatToken> {
        if self.display.panel != Panel::Chat || self.display.loading || self.display.error.is_some() { return None; }
        self.chat.as_ref()?;
        Some(ChatToken { generation:self.chat_generation,start:self.display.start })
    }
    pub(super) fn invalidate_chat_search(&mut self) {
        if matches!(self.history_pending, Some(HistoryKey::Chat(..))) { self.cancel_history_search(); }
        self.chat_review = None;
        self.chat_review_failed = false;
    }
    pub(super) fn clear_chat_review(&mut self) {
        self.invalidate_chat_search();
        self.chat_scope = ChatScope::All;
        self.chat_draft.clear();
    }
    pub fn chat_scope(&self) -> ChatScope { self.chat_scope }
    pub fn chat_draft(&self) -> &str { &self.chat_draft }
    pub fn chat_review_status(&self) -> String {
        if matches!(self.history_pending, Some(HistoryKey::Chat(..))) { return self.text(Text::HistorySearching).into(); }
        if self.chat_review_failed { return self.text(Text::ChatSearchFailed).into(); }
        self.chat_review.as_ref().map_or_else(String::new,|r| r.status(self.locale()))
    }
    pub fn chat_match_marker(&self, index: usize) -> &'static str {
        if self.chat_token().is_none() { return ""; }
        self.chat_review.as_ref().map_or("",|r| {
            if r.current()==Some(index) { "▸ " }
            else if r.ids.binary_search(&index).is_ok() { "• " } else { "" }
        })
    }
    pub fn chat_focus_row(&self) -> Option<usize> {
        self.chat_token()?;
        let id = self.chat_review.as_ref()?.current()?;
        self.display.rows.iter().position(|row| row.index==id)
    }
    pub fn chat_review_action(&self, command: ChatCommand) -> Option<Action> {
        let token = self.chat_token()?;
        let enabled = match command {
            ChatCommand::Scope(scope) => scope != self.chat_scope,
            ChatCommand::Clear => self.chat_review.is_some() || self.chat_review_failed ||
                matches!(self.history_pending, Some(HistoryKey::Chat(..))) || !self.chat_draft.is_empty() || self.chat_scope != ChatScope::All,
            ChatCommand::Step { generation,selected,.. } => self.chat_review.as_ref().is_some_and(|r|
                r.generation==generation && r.selected==selected && r.ids.len()>1),
        };
        enabled.then_some(Action::ChatReview { token,command })
    }
    pub fn chat_review_step(&self, forward: bool) -> Option<Action> {
        let r = self.chat_review.as_ref()?;
        self.chat_review_action(ChatCommand::Step { generation:r.generation,selected:r.selected,forward })
    }
    pub(super) fn apply_chat_review(&mut self, token: ChatToken, command: ChatCommand) -> bool {
        if self.chat_review_action(command) != Some(Action::ChatReview { token,command }) { return false; }
        match command {
            ChatCommand::Scope(scope) => {
                self.chat_scope = scope;
                self.invalidate_chat_search();
            }
            ChatCommand::Clear => self.clear_chat_review(),
            ChatCommand::Step { forward,.. } => {
                if let Some(id) = self.chat_review.as_mut().and_then(|r| r.step(forward)) {
                    let start = id/PAGE_SIZE*PAGE_SIZE;
                    if start != self.display.start { self.update_display(Panel::Chat,start,false); }
                }
            }
        }
        true
    }
    pub fn chat_key(&mut self, token: ChatToken, key: Key<'_>) -> bool {
        if self.chat_token() != Some(token) { return false; }
        match key {
            Key::Insert(value) | Key::Paste(value) => {
                if value.chars().any(char::is_control) || self.chat_draft.len().saturating_add(value.len()) > MAX_QUERY_BYTES { return false; }
                self.chat_draft.push_str(value);
                self.invalidate_chat_search();
            }
            Key::Backspace => {
                if self.chat_draft.is_empty() { return false; }
                let start = unicode::previous(&self.chat_draft,self.chat_draft.len());
                self.chat_draft.truncate(start);
                self.invalidate_chat_search();
            }
            Key::Escape => self.clear_chat_review(),
            Key::Enter => {
                self.invalidate_chat_search();
                if self.chat_draft.is_empty() && self.chat_scope == ChatScope::All { return true; }
                let Some(generation) = self.chat_review_generation.checked_add(1) else {
                    self.chat_review_failed = true; return true;
                };
                self.chat_review_generation = generation;
                let Some(index) = self.chat.as_ref().cloned() else { return false; };
                if self.background_reads {
                    let key = HistoryKey::Chat(token, generation);
                    let work = HistoryWork::Chat { token, revision: generation, index,
                        query: self.chat_draft.clone(), scope: self.chat_scope };
                    if self.reads.enqueue(self.root.clone(), token.start, ReadStore::History(work)).is_ok() {
                        self.history_pending = Some(key);
                    } else { self.chat_review_failed = true; }
                } else {
                    let result = ChatReview::scan(&index,&self.chat_draft,self.chat_scope,generation);
                    self.accept_chat_review(result);
                }
            }
            _ => return false,
        }
        true
    }
    pub(super) fn accept_chat_review(&mut self, result: io::Result<ChatReview>) {
        match result {
            Ok(review) => {
                let target = review.current().map(|id| id/PAGE_SIZE*PAGE_SIZE);
                self.chat_review = Some(review);
                if let Some(start) = target.filter(|&s| s != self.display.start) {
                    self.update_display(Panel::Chat,start,false);
                }
            }
            Err(_) => self.chat_review_failed = true,
        }
    }
    /// Clipboard payload only for a currently visible, unchanged fixture row.
    /// No clipboard access or effects in the shared model.
    pub fn chat_selection_action(&self,command:ChatSelectionCommand)->Option<Action>{
        let token=self.chat_selection.token(self.chat_token()?)?;
        self.chat_selection.allows(command,&self.display.rows)
            .then_some(Action::ChatSelect{token,command})
    }
    pub fn chat_pick(&self,index:usize)->Option<ControlSpec>{
        let selected=self.chat_selection.contains(index);
        let action=self.chat_selection_action(ChatSelectionCommand::Toggle{index,selected})?;
        Some(ControlSpec{id:"chat-pick",label:if selected{Text::ChatDeselectMessage}else{Text::ChatSelectMessage},
            action:Some(action),selected})
    }
    pub fn chat_selection_status(&self)->String{
        if self.chat_token().is_none(){return String::new();}
        format!("{}: {}",self.text(Text::ChatSelected),self.chat_selection.count())
    }
    pub fn chat_selection_copy_token(&self)->Option<ChatSelectionToken>{
        if self.chat_selection.count()==0{return None;}
        self.chat_selection.token(self.chat_token()?)
    }
    pub fn chat_copy_selected(&self,token:ChatSelectionToken)->Option<String>{
        if self.chat_selection_copy_token()!=Some(token){return None;}
        self.chat_selection.jsonl(&self.display.rows)
    }
    pub fn chat_code_token(&self,index:usize,block:usize)->Option<ChatCodeToken>{
        if self.chat_mode!=ChatMode::Rendered{return None;}
        let page=self.chat_token()?;
        let message=self.display.rows.iter().find(|r|r.index==index)?.chat.as_ref()?;
        let Markdown::Rendered(blocks)=&message.markdown else{return None;};
        blocks.get(block)?.code_text()?;
        Some(ChatCodeToken{page,index,block})
    }
    /// Copy the literal displayed code body only. Markdown parsing normalizes
    /// CRLF to LF; the original message copy remains exact and independent.
    pub fn chat_copy_code(&self,token:ChatCodeToken)->Option<String>{
        if self.chat_code_token(token.index,token.block)!=Some(token){return None;}
        let message=self.display.rows.iter().find(|r|r.index==token.index)?.chat.as_ref()?;
        let Markdown::Rendered(blocks)=&message.markdown else{return None;};
        blocks.get(token.block)?.code_text().map(str::to_owned)
    }
    pub fn chat_copy_at(&self,token:ChatToken,index:usize,expected:&str)->Option<String>{
        if self.chat_token()!=Some(token){return None;}
        self.chat_copy(index,expected)
    }
    pub fn chat_copy(&self, index: usize, expected: &str) -> Option<String> {
        if self.display.panel != Panel::Chat || self.display.loading || self.display.error.is_some() {
            return None;
        }
        let message = self.display.rows.iter().find(|row| row.index == index)?.chat.as_ref()?;
        (message.source == expected).then(|| message.source.clone())
    }
    pub fn chat_status(&self) -> String {
        if self.display.panel != Panel::Chat || self.display.error.is_some() { return String::new(); }
        self.chat.as_ref().map_or_else(String::new, |c| format!("{}: {}", self.text(Text::ChatTotal), c.count()))
    }
    pub fn chat_edge_action(&self, last: bool) -> Option<Action> {
        if self.display.panel != Panel::Chat || self.display.error.is_some() { return None; }
        let target = if last { self.chat.as_ref()?.last_start() } else { 0 };
        if target == self.display.start { return None; }
        Some(Action::ChatEdge { generation: self.chat_generation, start: self.display.start, last })
    }
    pub(super) fn reload_chat(&mut self) -> io::Result<()> {
        self.chat = None;
        self.chat_generation = self.chat_generation.checked_add(1).ok_or_else(|| invalid("chat generation exhausted"))?;
        self.chat = Some(Arc::new(ChatIndex::build(regular_file(&self.root.join("messages.jsonl"), MAX_FILE_BYTES)?)?));
        Ok(())
    }
}
