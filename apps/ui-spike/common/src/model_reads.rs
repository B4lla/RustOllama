//! Latest-only reads, cancellation and source delivery.
//! Model remains the single owner and dispatcher; no new state or effects.
use super::*;

impl Model {
    /// Native adapters opt in before the first navigation; synchronous tests
    /// and existing consumers retain the same dispatch semantics by default.
    pub fn enable_background_reads(&mut self) { self.background_reads = true; }
    pub fn read_ready(&self) -> bool { self.reads.ready() }
    pub fn take_read(&mut self) -> Option<ReadRequest> { self.reads.take() }
    pub(super) fn cancel_history_search(&mut self) {
        if self.history_pending.take().is_some() { self.reads.cancel(); }
    }
    pub(super) fn complete_history(&mut self, key: HistoryKey, outcome: HistoryResult) -> bool {
        if self.history_pending != Some(key) { return false; }
        self.history_pending = None;
        match (key, outcome) {
            (HistoryKey::Chat(token, revision), HistoryResult::Chat(result))
                if self.chat_token() == Some(token) && self.chat_review_generation == revision => {
                self.accept_chat_review(result);
            }
            (HistoryKey::Terminal(token, revision), HistoryResult::Terminal(result))
                if self.terminal_token() == Some(token) && self.terminal_search_generation == revision => {
                match result {
                    Ok(search) => self.accept_terminal_search(search),
                    Err(_) => { self.terminal_search_failed = true; self.rebuild_terminal_view(); }
                }
            }
            // Clear pending state even if the request no longer fits.
            _ => {}
        }
        true
    }
    pub fn complete_read(&mut self, result:ReadCompletion)->bool{
        let before=self.failed_pages();
        let accepted=self.complete_read_inner(result);
        if accepted{self.observe_failed_pages(before);}
        accepted
    }
    fn complete_read_inner(&mut self, mut result: ReadCompletion) -> bool {
        if !self.reads.complete(&result) { return false; }
        if let Some((key, outcome)) = result.history.take() { return self.complete_history(key, outcome); }
        if let ReadStore::Source(work, index) = &result.store {
            return self.complete_source(*work, result.display, result.loaded, index.clone());
        }
        if !self.display.loading || self.display.panel != result.display.panel
            || self.display.start != result.display.start { return false; }
        let success = result.display.error.is_none();
        if success {
            match result.store {
                ReadStore::Chat(index) => self.chat = index,
                ReadStore::Changes(diff) => self.diff = diff,
                ReadStore::Terminal(_,index) => self.terminal_index = index,
                ReadStore::Explorer(_) => {},
                ReadStore::ExplorerSearch(plan) => {
                    if self.explorer_plan.as_ref().map(|p|p.revision)!=Some(plan.revision){return false;}
                    self.explorer_plan=Some(plan);
                },
                ReadStore::Source(..) | ReadStore::History(..) => return false,
            }
        }
        self.display = result.display;
        if self.display.panel == Panel::Terminal && self.display.error.is_some(){self.clear_terminal_state();}
        if self.display.panel == Panel::Chat && self.display.error.is_some() { self.chat_selection.reset();self.clear_chat_review(); }
        self.rebuild_diff_view();
        self.rebuild_terminal_view();
        true
    }
    /// Allows the native adapter to recover if spawning a worker fails.
    pub fn read_start_failed(&mut self,generation:u64)->bool{
        let accepted=self.read_start_failed_inner(generation);
        if accepted{self.notify(self.display.panel,notifications::Kind::WorkerFailed);}
        accepted
    }
    fn read_start_failed_inner(&mut self, generation: u64) -> bool {
        if !self.reads.finish(generation) { return false; }
        if let Some(key) = self.history_pending.take() {
            match key {
                HistoryKey::Chat(..) => self.chat_review_failed = true,
                HistoryKey::Terminal(..) => { self.terminal_search_failed = true; self.rebuild_terminal_view(); }
            }
            return true;
        }
        let page = if self.display.loading { &mut self.display }
            else if let Some(page) = self.split_page.as_mut().filter(|p| p.loading) { page }
            else { return false; };
        page.loading = false;
        page.error = Some(io::ErrorKind::Other.to_string());
        let panel=page.panel;
        if panel==Panel::Terminal{self.clear_terminal_state();}
        if panel==Panel::Chat{self.chat_selection.reset();self.clear_chat_review();}
        if panel==Panel::Source{self.explorer_landing=None;}
        true
    }
    pub(super) fn loading_source(source: Source, start: usize) -> Display {
        let mut page = Display::empty(Panel::Source, start);
        page.source_name = Some(source.name());
        page.loading = true;
        page
    }
    // Two indexes at most, shared with the single running worker by Arc.
    // Move the most recently accepted source to the back of the cache.
    pub(super) fn remember_source_index(&mut self, source: Source, index: std::sync::Arc<SourceIndex>) {
        self.source_indexes.retain(|(key, _)| *key != source);
        if self.source_indexes.len() == 2 { self.source_indexes.remove(0); }
        self.source_indexes.push((source, index));
    }
    pub(super) fn enqueue_source(&mut self, work: SourceWork, start: usize, mut page: Display) -> Display {
        let index = if matches!(work, SourceWork::Page { .. }) {
            self.source_indexes.iter().find(|(source, _)| *source == work.source())
                .map(|(_, index)| std::sync::Arc::clone(index))
        } else { None };
        if let Err(error) = self.reads.enqueue(self.root.clone(), start, ReadStore::Source(work, index)) {
            page.loading = false;
            page.error = Some(error.kind().to_string());
        }
        page
    }
    pub(super) fn update_source_background(&mut self, start: usize, refresh: bool) {
        self.reads.cancel();
        self.chat = None;
        self.diff = None;
        self.terminal_index = None;
        self.clear_terminal_state();
        if refresh { self.source_indexes.clear(); }
        let source = self.source;
        let tab = self.tabs.get(source);
        let work = if refresh || tab.is_none() {
            Some(SourceWork::Load { source, expected: tab.map(|t| t.token()) })
        } else if let Some(tab) = tab.filter(|t| matches!(&t.content, Content::Paged)) {
            Some(SourceWork::Page { source, token: tab.token(), split: None })
        } else { None };
        if let Some(work) = work {
            self.split_page = None;
            self.display = self.enqueue_source(work, start, Self::loading_source(source, start));
            return;
        }
        // Only in-memory/unsupported tabs can reach this branch.
        let start=self.consume_explorer_landing(start);
        self.display = self.source_page(source, start, true)
            .unwrap_or_else(|e| source_error(source, start, e));
        if let Some(tab) = self.tabs.get_mut(source) { tab.start = self.display.start; }
        self.rebuild_split();
    }
    pub(super) fn complete_source(&mut self, work: SourceWork, page: Display,
        loaded: Option<io::Result<Loaded>>, index: Option<std::sync::Arc<SourceIndex>>) -> bool {
        if self.display.panel != Panel::Source { return false; }
        match work {
            SourceWork::Page { source, token, split: Some(generation) } => {
                let Some(split) = self.split.as_ref() else { return false; };
                if self.display.loading || split.generation != generation || split.tab != token.tab
                    || split.start != page.start
                    || self.tabs.get(source).map(|t| t.token()) != Some(token)
                    || !self.split_page.as_ref().is_some_and(|p| p.loading) { return false; }
                if page.error.is_none() {
                    if let Some(index) = index { self.remember_source_index(source, index); }
                }
                self.split_page = Some(page);
                return true;
            }
            SourceWork::Page { source, token, split: None } => {
                if !self.display.loading || self.source != source || self.display.start != page.start
                    || self.tabs.get(source).map(|t| t.token()) != Some(token) { return false; }
                if let Some(tab) = self.tabs.get_mut(source) { tab.start = page.start; }
                self.explorer_landing=None;
                self.display = page;
            }
            SourceWork::Load { source, expected } => {
                if !self.display.loading || self.source != source
                    || self.tabs.get(source).map(|t| t.token()) != expected { return false; }
                let Some(observed) = loaded else { return false; };
                let ready = if let Some(tab) = self.tabs.get_mut(source) {
                    // Dirty buffers retain their edits even if the file disappears
                    // or is replaced with an unsupported/large file.
                    tab.refresh(observed)
                } else {
                    observed.and_then(|data| self.tabs.open(source, data)
                        .map_err(|_| io::Error::other("tab limit")))
                };
                let mut start = self.tabs.get(source).map_or(0, |t| t.start);
                if ready.is_ok(){start=self.consume_explorer_landing(start);}else{self.explorer_landing=None;}
                self.display = match ready {
                    Err(error) => source_error(source, start, error),
                    Ok(()) if self.tabs.get(source).is_some_and(|t| matches!(&t.content, Content::Paged)) => page,
                    Ok(()) => self.source_page(source, start, true)
                        .unwrap_or_else(|e| source_error(source, start, e)),
                };
                if let Some(tab) = self.tabs.get_mut(source) { tab.start = self.display.start; }
            }
        }
        if self.display.error.is_none()
            && self.tabs.get(work.source()).is_some_and(|t| matches!(&t.content, Content::Paged)) {
            if let Some(index) = index { self.remember_source_index(work.source(), index); }
        }
        self.rebuild_split();
        true
    }
    pub(super) fn queue_read(&mut self, panel: Panel, mut start: usize, refresh: bool) {
        let reset_chat = panel == Panel::Chat && (refresh || self.chat.is_none());
        let reset_diff = panel == Panel::Changes && (refresh || self.diff.is_none());
        let reset_terminal = panel == Panel::Terminal && (refresh || self.terminal_index.is_none());
        if (reset_chat && self.chat_generation == u64::MAX) || (reset_diff && self.diff_generation == u64::MAX)
            || (reset_terminal && self.terminal_generation == u64::MAX) {
            self.reads.cancel();
            self.chat = None;
            self.diff = None;
            self.terminal_index = None;
            self.display = Display::empty(panel, 0);
            self.display.error = Some(io::ErrorKind::Other.to_string());
            self.rebuild_split();
            return;
        }
        let store = match panel {
            Panel::Chat => {
                if refresh || self.chat.is_none() {
                    start = 0;
                    self.chat = None;
                    self.chat_generation += 1;
                }
                ReadStore::Chat(self.chat.take())
            }
            Panel::Changes => {
                if refresh || self.diff.is_none() {
                    start = 0;
                    self.diff = None;
                    self.diff_generation += 1;
                }
                ReadStore::Changes(self.diff.take())
            }
            Panel::Terminal => {
                if reset_terminal {
                    start = 0; self.terminal_index = None;
                    self.terminal_generation += 1;
                    self.clear_terminal_state();
                }
                ReadStore::Terminal(self.terminal_recording,self.terminal_index.take())
            }
            Panel::Explorer => self.explorer_plan.as_ref().map_or(ReadStore::Explorer(self.expanded),|plan|ReadStore::ExplorerSearch(Arc::clone(plan))),
            _ => return,
        };
        if panel != Panel::Chat { self.chat = None; }
        if panel != Panel::Changes { self.diff = None; }
        if panel != Panel::Terminal { self.terminal_index = None; }
        self.display = Display::empty(panel, start);
        match self.reads.enqueue(self.root.clone(), start, store) {
            Ok(()) => self.display.loading = true,
            Err(error) => {
                self.display.error = Some(error.kind().to_string());
                if panel==Panel::Terminal{self.clear_terminal_state();}
                if panel==Panel::Chat{self.chat_selection.reset();self.clear_chat_review();}
            }
        }
        self.rebuild_split();
    }
}
