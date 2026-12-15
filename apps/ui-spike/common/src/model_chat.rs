//! Composer and chat review, selection, and copy.
//! Model remains the single owner and dispatcher; no new state or effects.
use super::*;

#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum ChatReuseMode{EditUser,QuoteSelection}

#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub struct ChatReuseToken{
    pub selection:ChatSelectionToken,
    pub composer:ComposerToken,
    pub generation:u64,
    pub mode:ChatReuseMode,
}

impl Model {
    // All candidate text comes from the current accepted visible rows.
    // No historic mutation, implicit sending or untrusted authority.
    fn reuse_value(&self,mode:ChatReuseMode)->Option<String>{
        self.chat_selection_copy_token()?;
        if self.composer.confirming(){return None;}
        let count=self.chat_selection.count();
        let page=self.transcript_token()?;
        let mut selected=self.presentation_display().rows.iter().filter(|r|self.chat_selection.contains(r.index));
        if mode==ChatReuseMode::EditUser{
            if count!=1{return None;}
            let row=selected.next()?;let msg=row.chat.as_ref()?;
            if msg.role!=ChatRole::User{return None;}
            let original=self.chat_copy_at(page,row.index,&msg.source)?;
            if original.trim().is_empty()||original.len()>MAX_DRAFT_BYTES{return None;}
            return Some(original);
        }
        let mut out=if self.composer.body_text().is_empty(){String::new()}else{"\n\n".into()};
        let mut seen=0;
        for row in selected{
            let msg=row.chat.as_ref()?;
            let original=self.chat_copy_at(page,row.index,&msg.source)?;
            if original.len()>MAX_DRAFT_BYTES{return None;}
            if seen>0{out.push('\n');}
            let role=match msg.role{ChatRole::User=>"user",ChatRole::Assistant=>"assistant"};
            let label=self.transcript_sequence(row.index,Some(page)).map_or_else(||row.index.to_string(),|seq|seq.to_string());
            out.push_str(&format!("> [{role} #{label}]\n"));
            let body=original.replace("\r\n","\n");
            for line in body.split('\n'){
                if out.len().checked_add(line.len())?.checked_add(3)?>MAX_DRAFT_BYTES{return None;}
                out.push_str("> ");out.push_str(line);out.push('\n');
            }
            seen+=1;
        }
        (seen==count && seen>0).then_some(out)
    }
    fn reuse_candidate(&self,mode:ChatReuseMode)->Option<(String,usize)>{
        let value=self.reuse_value(mode)?;
        self.composer.reuse_candidate(&value,mode==ChatReuseMode::EditUser)
    }
    fn reuse_token(&self,mode:ChatReuseMode)->Option<ChatReuseToken>{
        if self.chat_reuse_generation==u64::MAX{return None;}
        Some(ChatReuseToken{selection:self.chat_selection_copy_token()?,composer:self.composer_token()?,
            generation:self.chat_reuse_generation,mode})
    }
    fn accepted_reuse(&self)->Option<ChatReuseToken>{
        let token=self.chat_reuse_review?;
        (self.reuse_token(token.mode)==Some(token)).then_some(token)
    }
    pub fn chat_reuse_action(&self,mode:ChatReuseMode)->Option<Action>{
        if self.accepted_reuse().is_some()||self.chat_reuse_generation>=u64::MAX-1{return None;}
        self.reuse_candidate(mode)?;
        Some(Action::ReviewChatReuse(self.reuse_token(mode)?))
    }
    pub fn chat_reuse_confirm_action(&self)->Option<Action>{
        let token=self.accepted_reuse()?;
        self.reuse_candidate(token.mode)?;
        Some(Action::ConfirmChatReuse(token))
    }
    pub fn chat_reuse_cancel_action(&self)->Option<Action>{
        Some(Action::CancelChatReuse(self.accepted_reuse()?))
    }
    pub(super) fn begin_chat_reuse(&mut self,token:ChatReuseToken)->bool{
        if self.chat_reuse_action(token.mode)!=Some(Action::ReviewChatReuse(token)){return false;}
        self.chat_reuse_generation+=1;
        self.chat_reuse_review=self.reuse_token(token.mode);
        true
    }
    pub(super) fn cancel_chat_reuse(&mut self,token:ChatReuseToken)->bool{
        if self.chat_reuse_cancel_action()!=Some(Action::CancelChatReuse(token)){return false;}
        self.chat_reuse_review=None;
        true
    }
    pub(super) fn confirm_chat_reuse(&mut self,token:ChatReuseToken)->bool{
        if self.chat_reuse_confirm_action()!=Some(Action::ConfirmChatReuse(token)){return false;}
        let Some(value)=self.reuse_value(token.mode)else{return false;};
        self.chat_reuse_review=None;
        self.composer.reuse(&value,token.mode==ChatReuseMode::EditUser)
    }
    pub fn compose_copy(&self,token:ComposerToken)->Option<String>{
        if self.composer_token()!=Some(token)||self.composer.confirming()||self.composer.body_text().is_empty(){return None;}
        Some(self.composer.body_text().to_owned())
    }
    fn reuse_status(&self)->Option<String>{
        let token=self.accepted_reuse()?;
        let (candidate,_)=self.reuse_candidate(token.mode)?;
        let label=match token.mode{ChatReuseMode::EditUser=>Text::ChatReuseEdit,ChatReuseMode::QuoteSelection=>Text::ChatReuseQuote};
        Some(format!("{} · {} · {} {} → {} {}",
            self.text(label),self.text(Text::ChatReuseHint),
            self.composer.body_text().len(),self.text(Text::Bytes),candidate.len(),self.text(Text::Bytes)))
    }

    pub fn chat_mode(&self) -> ChatMode { self.chat_mode }
    pub fn composer_token(&self) -> Option<ComposerToken> {
        #[cfg(all(target_os="linux",feature="history-ipc"))]
        if self.display.panel==Panel::Chat&&self.service_review.history_selected_chat().is_some(){
            if self.display.error.is_some()||self.chat_generation==u64::MAX{return None;}
            return Some(ComposerToken{chat_generation:self.chat_generation,revision:self.composer.revision()});
        }
        self.chat_token()?;
        Some(ComposerToken { chat_generation:self.chat_generation,revision:self.composer.revision() })
    }
    pub fn compose_route(&self) -> Route { self.composer.route() }
    pub fn compose_has_context(&self, item: ContextRef) -> bool { self.composer.has_context(item) }
    pub fn compose_prepared(&self) -> bool { self.composer.prepared() }
    pub fn compose_confirming(&self) -> bool { self.composer.confirming() }
    pub fn compose_excerpt(&self) -> String { self.composer.excerpt() }
    pub fn compose_status(&self) -> String {
        let mut status=self.composer.status(self.locale());
        if let Some(review)=self.reuse_status(){status.push('\n');status.push_str(&review);}
        status
    }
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
    /// Rendering/copy authority, distinct from the fixture search index.
    pub fn transcript_sequence(&self,index:usize,token:Option<ChatToken>)->Option<u64>{
        #[cfg(all(target_os="linux",feature="history-ipc"))]
        if self.display.panel==Panel::Chat&&self.service_review.history_selected_chat().is_some(){
            return self.service_review.history_sequence(token?,index);
        }
        let _=(index,token);None
    }
    pub fn transcript_token(&self)->Option<ChatToken>{
        if self.display.panel!=Panel::Chat{return None;}
        #[cfg(all(target_os="linux",feature="history-ipc"))]
        if self.service_review.history_selected_chat().is_some(){return self.service_review.history_transcript_token();}
        self.chat_token()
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
    pub fn chat_search_hint(&self)->&'static str{
        #[cfg(all(target_os="linux",feature="history-ipc"))]
        if self.display.panel==Panel::Chat&&self.service_review.history_selected_chat().is_some(){
            return if self.locale()==Locale::Es{"Buscar en la página real actual · Intro"}else{"Search current live page · Enter"};
        }
        self.text(Text::ChatSearchHint)
    }
    pub fn chat_review_status(&self) -> String {
        if matches!(self.history_pending, Some(HistoryKey::Chat(..))) { return self.text(Text::HistorySearching).into(); }
        if self.chat_review_failed { return self.text(Text::ChatSearchFailed).into(); }
        self.chat_review.as_ref().map_or_else(String::new,|r| r.status(self.locale()))
    }
    pub fn chat_match_marker(&self, index: usize) -> &'static str {
        if self.transcript_token().is_none() { return ""; }
        self.chat_review.as_ref().map_or("",|r| {
            if r.current()==Some(index) { "▸ " }
            else if r.ids.binary_search(&index).is_ok() { "• " } else { "" }
        })
    }
    pub fn chat_focus_row(&self) -> Option<usize> {
        self.transcript_token()?;
        let id = self.chat_review.as_ref()?.current()?;
        self.presentation_display().rows.iter().position(|row| row.index==id)
    }
    pub fn chat_review_action(&self, command: ChatCommand) -> Option<Action> {
        let token = self.transcript_token()?;
        let enabled = match command {
            ChatCommand::Scope(scope) => scope != self.chat_scope,
            ChatCommand::SearchConversation=>{
                #[cfg(all(target_os="linux",feature="history-ipc"))]
                {self.service_review.can_search_conversation(token,&self.chat_draft,self.chat_scope)}
                #[cfg(not(all(target_os="linux",feature="history-ipc")))]
                {false}
            },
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
            ChatCommand::SearchConversation=>{
                #[cfg(all(target_os="linux",feature="history-ipc"))]
                {return self.service_review.start_conversation_search(token,&self.chat_draft,self.chat_scope);}
                #[cfg(not(all(target_os="linux",feature="history-ipc")))]
                {return false;}
            },
            ChatCommand::Step { forward,.. } => {
                if let Some(id) = self.chat_review.as_mut().and_then(|r| r.step(forward)) {
                    if self.chat_token().is_some(){
                        let start = id/PAGE_SIZE*PAGE_SIZE;
                        if start != self.display.start { self.update_display(Panel::Chat,start,false); }
                    }
                }
            }
        }
        true
    }
    pub fn chat_key(&mut self, token: ChatToken, key: Key<'_>) -> bool {
        if self.transcript_token() != Some(token) { return false; }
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
                #[cfg(all(target_os="linux",feature="history-ipc"))]
                if self.service_review.history_selected_chat().is_some(){
                    // A live page is already bounded to four verified messages.
                    // Search exact original bytes, not source-only previews.
                    let result=self.service_review.history_search(token,&self.chat_draft,self.chat_scope,generation);
                    match result{Ok(review)=>self.chat_review=Some(review),Err(_)=>self.chat_review_failed=true}
                    return true;
                }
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
        let token=self.chat_selection.token(self.transcript_token()?)?;
        self.chat_selection.allows(command,&self.presentation_display().rows)
            .then_some(Action::ChatSelect{token,command})
    }
    pub fn chat_pick(&self,index:usize)->Option<ControlSpec>{
        let selected=self.chat_selection.contains(index);
        let action=self.chat_selection_action(ChatSelectionCommand::Toggle{index,selected})?;
        Some(ControlSpec{id:"chat-pick",label:if selected{Text::ChatDeselectMessage}else{Text::ChatSelectMessage},
            action:Some(action),selected})
    }
    pub fn chat_selection_status(&self)->String{
        if self.transcript_token().is_none(){return String::new();}
        format!("{}: {}",self.text(Text::ChatSelected),self.chat_selection.count())
    }
    pub fn chat_selection_copy_token(&self)->Option<ChatSelectionToken>{
        if self.chat_selection.count()==0{return None;}
        self.chat_selection.token(self.transcript_token()?)
    }
    pub fn chat_copy_selected(&self,token:ChatSelectionToken)->Option<String>{
        if self.chat_selection_copy_token()!=Some(token){return None;}
        #[cfg(all(target_os="linux",feature="history-ipc"))]
        if self.service_review.history_selected_chat().is_some(){return self.service_review.history_export_selection(token.page,&self.chat_selection);}
        self.chat_selection.jsonl(&self.display.rows)
    }
    pub fn chat_code_token(&self,index:usize,block:usize)->Option<ChatCodeToken>{
        if self.chat_mode!=ChatMode::Rendered{return None;}
        let page=self.transcript_token()?;
        let message=self.presentation_display().rows.iter().find(|r|r.index==index)?.chat.as_ref()?;
        let Markdown::Rendered(blocks)=&message.markdown else{return None;};
        blocks.get(block)?.code_text()?;
        Some(ChatCodeToken{page,index,block})
    }
    /// Copy the literal displayed code body only. Markdown parsing normalizes
    /// CRLF to LF; the original message copy remains exact and independent.
    pub fn chat_copy_code(&self,token:ChatCodeToken)->Option<String>{
        if self.chat_code_token(token.index,token.block)!=Some(token){return None;}
        let message=self.presentation_display().rows.iter().find(|r|r.index==token.index)?.chat.as_ref()?;
        let Markdown::Rendered(blocks)=&message.markdown else{return None;};
        blocks.get(token.block)?.code_text().map(str::to_owned)
    }
    pub fn chat_copy_at(&self,token:ChatToken,index:usize,expected:&str)->Option<String>{
        if self.transcript_token()!=Some(token){return None;}
        #[cfg(all(target_os="linux",feature="history-ipc"))]
        if self.service_review.history_selected_chat().is_some(){return self.service_review.history_copy_original(token,index,expected);}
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
