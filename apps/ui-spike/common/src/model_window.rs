//! Window-local layout, window budget and close review.
//! Model remains the single owner and dispatcher; no new state or effects.
use super::*;

impl Model {
    pub fn layout_prefs(&self) -> LayoutPrefs { self.layout }
    pub fn layout_tools_visible(&self) -> bool { self.layout_tools }
    pub fn layout_plan(&self) -> LayoutPlan {
        self.layout.plan(self.viewport_width, self.split_axis().filter(|_| self.split_display().is_some()))
    }
    pub fn layout_status(&self) -> String {
        format!("{} {} · {} {} · {} {}%", self.text(Text::Navigation), self.layout.nav_width,
            self.text(Text::Context), self.layout.context_width, self.text(Text::PrimaryPane), self.layout.primary_share)
    }
    pub fn layout_action(&self, command: LayoutCommand) -> Option<Action> {
        if command == LayoutCommand::ToggleTools { return Some(Action::Layout(command)); }
        if matches!(command, LayoutCommand::PrimarySmaller | LayoutCommand::PrimaryLarger)
            && self.split_axis().is_none() { return None; }
        (self.layout.adjusted(command) != self.layout).then_some(Action::Layout(command))
    }
    pub(super) fn apply_layout(&mut self, command: LayoutCommand) -> bool {
        if self.layout_action(command).is_none() { return false; }
        if command == LayoutCommand::ToggleTools { self.layout_tools = !self.layout_tools; }
        else { self.layout = self.layout.adjusted(command); }
        self.observe_settings_change(); self.observe_studio_change(); self.observe_context_change(); self.observe_visual_change(); self.observe_agents_change(); self.observe_library_change(); self.observe_audit_change(); self.observe_models_change(); self.observe_jobs_change(); self.observe_cluster_change(); self.observe_performance_change(); self.observe_security_change(); self.observe_providers_change(); self.observe_browser_change();
        true
    }
    /// Ignore transient zero/invalid geometry. Resize only presentation state,
    /// never read pages or change buffers. Window bounds are saved explicitly.
    pub fn observe_viewport(&mut self, width: f64, height: f64) -> bool {
        let Some((actual, size)) = WindowSize::observed(width, height) else { return false; };
        let changed = self.viewport_width != actual || self.window_size != Some(size);
        self.viewport_width = actual;
        self.window_size = Some(size);
        changed
    }
    pub fn window_size(&self) -> Option<WindowSize> { self.window_size }
    pub fn window_count(&self) -> usize { self.windows.count() }
    pub fn window_notice(&self) -> &'static str { self.window_notice.map_or("", |key| self.text(key)) }
    pub fn can_new_window(&self) -> bool { self.window_count() < MAX_WINDOWS }
    /// Create an isolated model only on explicit UI request. No dirty content
    /// or checkpoint writer follows the new window.
    pub fn fork_window(&self) -> io::Result<Self> {
        let lease = self.windows.acquire().ok_or_else(|| io::Error::other("window budget exhausted"))?;
        let mut child = Self::new(self.root.clone())?;
        child.windows = lease;
        child.preferences = self.preferences;
        child.layout = self.layout;
        child.chat_mode = self.chat_mode;
        child.enable_background_reads();
        Ok(child)
    }
    fn codex_close_state(&self)->Option<RuntimeCloseState>{
        #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
        {self.codex_runtime.close_state()}
        #[cfg(not(all(target_os="linux",feature="diagnostic-ipc")))]
        {None}
    }
    fn claude_close_state(&self)->Option<RuntimeCloseState>{
        #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
        {self.claude_runtime.close_state()}
        #[cfg(not(all(target_os="linux",feature="diagnostic-ipc")))]
        {None}
    }
    pub(super) fn close_snapshot(&self, scope: CloseScope) -> Option<CloseSnapshot> {
        let window = scope == CloseScope::Window;
        if !window && self.display.panel != Panel::Source { return None; }
        let tabs = self.tabs.revisions();
        let active = self.tabs.get(self.source).map(|t| t.id);
        let exists = |id| tabs.iter().any(|(token,_)| token.tab == id);
        match scope {
            CloseScope::Tab(id) | CloseScope::Others(id) | CloseScope::Discard(id) if !exists(id) => return None,
            CloseScope::Discard(id) if active != Some(id) || self.display.loading => return None,
            _ => {}
        }
        let matches = |token: &SourceToken| match scope {
            CloseScope::Tab(id) | CloseScope::Discard(id) => token.tab == id,
            CloseScope::Others(id) => token.tab != id,
            CloseScope::AllTabs | CloseScope::Window => true,
        };
        let targets = tabs.iter().filter(|(token,_)| matches(token)).map(|(token,_)| *token).collect::<Vec<_>>();
        let dirty = tabs.iter().filter(|(token,dirty)| *dirty && matches(token)).count();
        if !window && (targets.is_empty() || (matches!(scope, CloseScope::Discard(_)) && dirty == 0)) { return None; }
        Some(CloseSnapshot { panel:self.display.panel, active, tabs, targets, dirty,
            composer:window.then(|| (self.composer.revision(), self.history_title_revision(), self.any_composer_draft())),
            studio:window.then(|| (self.studio.revision, self.studio.any_dirty())),
            workspace:window.then(||self.workspace_view.dirty_state()),
            history_operations:if window{self.service_review.history_close_state()}else{None},
            auth_operation:if window{self.service_review.auth_close_state()}else{None},
            native_terminal_operation:if window{self.service_review.native_terminal_close_state()}else{None},
            codex_operation:if window{self.codex_close_state()}else{None},
            claude_operation:if window{self.claude_close_state()}else{None} })
    }
    pub fn close_request_action(&self, scope: CloseScope) -> Option<Action> {
        self.close_snapshot(scope)?;
        Some(Action::RequestClose(scope))
    }
    pub(super) fn begin_close(&mut self, scope: CloseScope) -> bool {
        let Some(snapshot) = self.close_snapshot(scope) else { return false; };
        if self.close_review.as_ref().is_some_and(|r| r.scope == scope && r.snapshot == snapshot) { return true; }
        let Some(id) = self.close_revision.checked_add(1) else { self.close_review = None; return false; };
        self.close_revision = id;
        self.close_review = Some(CloseReview { id, scope, snapshot });
        true
    }
    /// Native adapters call this for the app close control and (when supported)
    /// the OS close callback. Repeated close requests never imply confirmation.
    pub fn request_window_close(&mut self) -> bool {
        self.pointer_end();
        self.composition_cancel();
        if self.workspace_view.mutation_in_flight(){return false;}
        let Some(snapshot) = self.close_snapshot(CloseScope::Window) else { return false; };
        if snapshot.dirty == 0 && !snapshot.composer.is_some_and(|(_,_,dirty)| dirty)
            && !snapshot.studio.is_some_and(|(_,dirty)| dirty)
            && !snapshot.workspace.is_some_and(|(_,dirty)| dirty) && snapshot.history_operations.is_none() && snapshot.auth_operation.is_none()
            && snapshot.codex_operation.is_none() && snapshot.claude_operation.is_none() && snapshot.native_terminal_operation.is_none() {
            #[cfg(feature="manual-pty")]
            if !self.manual_pty.allow_window_close(){self.window_notice=Some(Text::PtyWindowPending);return false;}
            self.close_review = None;
            return true;
        }
        let _ = self.begin_close(CloseScope::Window);
        false
    }
    pub fn close_review_scope(&self) -> Option<CloseScope> { self.close_review.as_ref().map(|r| r.scope) }
    pub fn close_review_controls(&self) -> Vec<ControlSpec> {
        if self.close_review.is_none() { return Vec::new(); }
        vec![
            ("close-cancel",Text::CloseCancel,self.close_cancel_action(),false).into(),
            ("close-confirm",Text::CloseConfirm,self.close_confirm_action(),false).into(),
        ]
    }
    pub fn close_cancel_action(&self) -> Option<Action> {
        Some(Action::CancelClose(self.close_review.as_ref()?.id))
    }
    pub fn close_confirm_action(&self) -> Option<Action> {
        let review = self.close_review.as_ref()?;
        (self.close_snapshot(review.scope).as_ref() == Some(&review.snapshot)).then_some(Action::ConfirmClose(review.id))
    }
    pub fn close_review_summary(&self) -> String {
        let Some(r) = self.close_review.as_ref() else { return String::new(); };
        if self.close_confirm_action().is_none() { return self.text(Text::CloseReviewStale).into(); }
        let label = match r.scope {
            CloseScope::Tab(_) => Text::CloseTab,
            CloseScope::Others(_) => Text::CloseOthers,
            CloseScope::AllTabs => Text::CloseAllTabs,
            CloseScope::Discard(_) => Text::Discard,
            CloseScope::Window => Text::CloseWindow,
        };
        let mut summary = format!("{} · {}: {} · {}: {}", self.text(label),self.text(Text::CloseAffected),
            r.snapshot.targets.len(),self.text(Text::CloseDirty),r.snapshot.dirty);
        if r.snapshot.composer.is_some_and(|(_,_,dirty)| dirty) { summary.push_str(&format!(" · {}",self.text(Text::CloseChatDraft))); }
        if r.snapshot.studio.is_some_and(|(_,dirty)| dirty) { summary.push_str(&format!(" · {}",self.text(Text::CloseSkillDrafts))); }
        if r.snapshot.workspace.is_some_and(|(_,dirty)| dirty) { summary.push_str(&format!(" · {}: {}",self.text(Text::WorkspaceUnsaved),self.workspace_view.attention_count())); }
        if let Some((_,count,running))=r.snapshot.history_operations{
            summary.push_str(&format!(" · {}: {count}",self.text(Text::CloseHistoryPending)));
            if running{summary.push_str(&format!(" · {}",self.text(Text::CloseHistoryRunning)));}
        }
        if let Some((_,_,running))=r.snapshot.auth_operation{
            summary.push_str(&format!(" · {}",self.text(Text::CloseAuthPending)));
            if running{summary.push_str(&format!(" · {}",self.text(Text::CloseAuthRunning)));}
        }
        if let Some((_,_,running))=r.snapshot.native_terminal_operation{
            summary.push_str(&format!(" · {}",self.text(Text::CloseNativeTerminalPending)));
            if running{summary.push_str(&format!(" · {}",self.text(Text::CloseNativeTerminalRunning)));}
        }
        for (name,state) in [("Codex",r.snapshot.codex_operation.as_ref()),("Claude",r.snapshot.claude_operation.as_ref())]{
            if let Some(state)=state{
                summary.push_str(&format!(" · {name}: {}",self.text(Text::CloseRuntimePending)));
                if state.uncertain{summary.push_str(&format!(" · {}",self.text(Text::CloseRuntimeUncertain)));}
                if state.exchanging(){summary.push_str(&format!(" · {}",self.text(Text::CloseRuntimeRunning)));}
            }
        }
        if r.snapshot.dirty > 0 || r.snapshot.composer.is_some_and(|(_,_,dirty)| dirty)
            || r.snapshot.studio.is_some_and(|(_,dirty)| dirty)
            || r.snapshot.workspace.is_some_and(|(_,dirty)| dirty) || r.snapshot.history_operations.is_some() || r.snapshot.auth_operation.is_some()
            || r.snapshot.codex_operation.is_some() || r.snapshot.claude_operation.is_some() || r.snapshot.native_terminal_operation.is_some() {
            summary.push_str(&format!(" · {}",self.text(Text::CloseLoss)));
        }
        summary
    }
    pub fn close_review_tabs(&self) -> Vec<String> {
        let Some(r) = self.close_review.as_ref() else { return Vec::new(); };
        if self.close_confirm_action().is_none() { return Vec::new(); }
        let mut rows:Vec<_>=self.tabs().into_iter().filter(|tab| r.snapshot.targets.iter().any(|t| t.tab == tab.id))
            .map(|tab| format!("{}{}", tab.name, if tab.dirty { " *" } else { "" })).collect();
        if r.scope==CloseScope::Window{rows.extend(self.workspace_view.close_attention_rows(self.locale()));}
        rows
    }
    /// Consumes exactly one currently valid review. The native adapter owns
    /// the actual window effect; no contents are discarded in this method.
    pub fn confirm_window_close(&mut self, id: u64) -> bool {
        if self.workspace_view.mutation_in_flight() || self.close_review_scope() != Some(CloseScope::Window)
            || self.close_confirm_action() != Some(Action::ConfirmClose(id)) { return false; }
        if self.codex_close_state().as_ref().is_some_and(RuntimeCloseState::exchanging)
            ||self.claude_close_state().as_ref().is_some_and(RuntimeCloseState::exchanging){
            self.window_notice=Some(Text::CloseRuntimeRunning);return false;
        }
        if self.service_review.native_terminal_close_state().is_some_and(|(_,_,running)|running){
            self.window_notice=Some(Text::CloseNativeTerminalRunning);return false;
        }
        if self.service_review.auth_close_state().is_some_and(|(_,_,running)|running){
            self.window_notice=Some(Text::CloseAuthRunning);return false;
        }
        if self.service_review.history_close_state().is_some_and(|(_,_,running)|running){
            self.window_notice=Some(Text::CloseHistoryRunning);return false;
        }
        #[cfg(feature="manual-pty")]
        if !self.manual_pty.allow_window_close(){self.window_notice=Some(Text::PtyWindowPending);return false;}
        self.close_review = None;
        true
    }
    pub(super) fn confirm_tab_close(&mut self, id: u64) -> bool {
        if self.close_review_scope() == Some(CloseScope::Window)
            || self.close_confirm_action() != Some(Action::ConfirmClose(id)) { return false; }
        let Some(review) = self.close_review.take() else { return false; };
        if let CloseScope::Discard(id) = review.scope {
            let Some(token) = review.snapshot.targets.first() else { return false; };
            let Some(tab) = self.tabs.get_mut(self.source) else { return false; };
            if tab.id != id || tab.edit(token.revision, EditCommand::Discard) != Ok(true) { return false; }
            self.notice = None;
            self.update_display(Panel::Source,0,false);
            return true;
        }
        let Ok(next) = self.tabs.close_reviewed(&review.snapshot.targets,self.source) else { return false; };
        self.notice = None;
        if let Some(source) = next {
            self.source = source;
            let start = self.tabs.get(source).map_or(0, |t| t.start);
            self.update_display(Panel::Source,start,false);
        } else {
            self.source = Source::Large;
            self.update_display(Panel::Explorer,self.explorer_return_start(),false);
        }
        true
    }
    pub fn report_window_failure(&mut self) { self.window_notice = Some(Text::WindowFailed);self.notify(self.display.panel,notifications::Kind::WindowFailed); }
    pub fn clear_window_notice(&mut self) { self.window_notice = None; }
}
