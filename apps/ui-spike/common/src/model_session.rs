//! Explicit navigation-only checkpoint lifecycle.
//! Model remains the single owner and dispatcher; no new state or effects.
use super::*;

impl Model {
    pub fn session_enabled(&self) -> bool { self.session.is_some() }
    pub fn session_status(&self) -> &'static str { self.text(self.session_status) }
    pub(super) fn session_page(&self, source: Source, start: usize) -> usize {
        self.tabs.get(source).and_then(|tab| tab.lines())
            .map_or(0, |count| start.min(count.saturating_sub(1)/PAGE_SIZE*PAGE_SIZE))
    }
    pub(super) fn session_snapshot(&self) -> Session {
        let tabs = self.tabs().into_iter().filter_map(|view| {
            let source = self.tabs.source_for(view.id)?;
            let tab = self.tabs.get(source)?;
            Some(TabState { source, start: self.session_page(source, tab.start) })
        }).collect::<Vec<_>>();
        let active = self.tabs.get(self.source).map(|t| t.source);
        let split = self.split.as_ref().and_then(|s| {
            let source = self.tabs.source_for(s.tab)?;
            Some(SplitState { source, axis: s.axis, start: self.session_page(source, s.start) })
        });
        let panel = if self.display.panel == Panel::Source && active.is_none() { Panel::Explorer }
            else if matches!(self.display.panel,Panel::Settings|Panel::Studio|Panel::Context|Panel::Visual|Panel::Agents|Panel::Library|Panel::Audit|Panel::Models|Panel::Jobs|Panel::Cluster|Panel::Performance|Panel::Security|Panel::Providers|Panel::Browser) { Panel::Overview }
            else { self.display.panel };
        Session { preferences: self.preferences, layout: self.layout, window: self.window_size, chat_mode: self.chat_mode, panel,
            expanded: self.expanded.iter().enumerate().filter_map(|(i, &open)| open.then_some(i)).collect(),
            explorer_start: self.explorer_start, tabs, active, split }
    }
    pub(super) fn save_session(&mut self) -> bool {
        let Some(store) = self.session.as_ref() else { return false; };
        self.session_status = if self.studio.any_dirty() { Text::StudioCheckpointBlocked }
            else if self.composer.has_draft() { Text::ComposeSessionBlocked }
            else if self.workspace_view.dirty_state().1 || self.workspace_view.mutation_in_flight() { Text::WorkspaceSessionBlocked }
            else if self.service_review.database_write_in_flight()||self.git_capture.mutation_in_flight(){Text::SessionBusy}
            else if self.tabs().iter().any(|tab| tab.dirty) { Text::SessionDirty }
            else if self.display.loading || self.display.error.is_some()
                || self.split_page.as_ref().is_some_and(|p| p.loading || p.error.is_some()) { Text::SessionBusy }
            else {
                match store.save(&self.session_snapshot()) {
                    Ok(true) => Text::SessionSaved,
                    Ok(false) => Text::SessionFull,
                    Err(_) => Text::SessionFailed,
                }
            };
        self.notify(self.display.panel,notifications::Kind::Session(self.session_status));
        self.settings.clear_checkpoints();
        self.observe_settings_change(); self.observe_studio_change(); self.observe_context_change(); self.observe_visual_change(); self.observe_agents_change(); self.observe_library_change(); self.observe_audit_change(); self.observe_models_change(); self.observe_jobs_change(); self.observe_cluster_change(); self.observe_performance_change(); self.observe_security_change(); self.observe_providers_change(); self.observe_browser_change();
        true
    }
    /// Startup only: validate the bounded checkpoint before applying anything.
    /// Reopen existing clean fixture tabs using numeric identities, not paths.
    pub(super) fn attach_session(&mut self,dir:&Path)->io::Result<()>{
        self.attach_session_slot(dir,None)
    }
    pub(super) fn attach_session_slot(&mut self, dir: &Path,slot:Option<u8>) -> io::Result<()> {
        if self.session.is_some() || !self.tabs().is_empty() || self.display.panel != Panel::Overview {
            return Err(invalid("session can only attach to a fresh model"));
        }
        let store = SessionStore::new(dir, &self.root)?;
        let state=match slot{Some(slot)=>Some(store.load_slot(slot)?),None=>store.load()?};
        self.session = Some(store);
        self.session_status = Text::SessionReady;
        let Some(state) = state else { return Ok(()); };
        self.preferences = state.preferences;
        self.layout = state.layout;
        self.window_size = state.window;
        if let Some(size) = state.window { self.viewport_width = size.width; }
        self.chat_mode = state.chat_mode;
        for folder in state.expanded { self.expanded[folder] = true; }
        let tree_count = FOLDER_COUNT + self.expanded.iter().filter(|&&open| open).count()*FILES_PER_FOLDER;
        self.explorer_start = state.explorer_start.min((tree_count-1)/PAGE_SIZE*PAGE_SIZE);
        let mut partial = self.explorer_start!=state.explorer_start;
        for entry in state.tabs {
            if read_source_fixture(&self.root, entry.source).ok()
                .and_then(|loaded| self.tabs.open(entry.source, loaded).ok()).is_none() {
                partial = true;
                continue;
            }
            let start = self.session_page(entry.source, entry.start);
            if let Some(tab) = self.tabs.get_mut(entry.source) { tab.start = start; }
            partial |= start != entry.start;
        }
        let active = state.active.filter(|&src| self.tabs.get(src).is_some());
        if active != state.active { partial = true; }
        self.source = active.or_else(|| self.tabs().first().and_then(|t| self.tabs.source_for(t.id)))
            .unwrap_or(Source::Large);
        if let Some(split) = state.split {
            if let Some(tab) = self.tabs.get(split.source) {
                let start = self.session_page(split.source, split.start);
                partial |= start != split.start;
                self.split_generation = 1;
                self.split = Some(Split { axis: split.axis, tab: tab.id, start, generation: 1,
                    observed_revision: tab.revision });
            } else { partial = true; }
        }
        let panel = if state.panel == Panel::Source && self.tabs.get(self.source).is_none() {
            partial = true; Panel::Explorer
        } else { state.panel };
        let start = match panel {
            Panel::Explorer => self.explorer_start,
            Panel::Source => self.tabs.get(self.source).map_or(0, |t| t.start),
            _ => 0,
        };
        self.session_status = if partial { Text::SessionPartial } else { Text::SessionRestored };
        if partial{self.notify(panel,notifications::Kind::Session(Text::SessionPartial));}
        self.update_display(panel, start, false);
        Ok(())
    }
}
