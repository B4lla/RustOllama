//! Diff focus, shared review controls and clipboard contracts.
//! Model remains the single owner and dispatcher; no new state or effects.
use super::*;

impl Model {
    pub fn diff_copy_token(&self) -> Option<DiffCopyToken> {
        if self.display.panel != Panel::Changes || self.git_capture_active() || self.display.loading || self.display.error.is_some() { return None; }
        self.diff.as_ref()?.copy_page(self.display.start)?;
        Some(DiffCopyToken { generation: self.diff_generation, start: self.display.start })
    }
    pub fn diff_copy_page(&self, token: DiffCopyToken) -> Option<String> {
        if self.diff_copy_token() != Some(token) { return None; }
        self.diff.as_ref()?.copy_page(token.start).map(str::to_owned)
    }
    pub fn diff_file_index(&self) -> Option<usize> {
        self.diff_copy_token()?;
        let diff = self.diff.as_ref()?;
        self.diff_focus
            .filter(|&row| row >= self.display.start && row < self.display.start.saturating_add(PAGE_SIZE))
            .and_then(|row| diff.file_at(row))
            .or_else(|| diff.file_at(self.display.start))
    }
    pub fn diff_hunk(&self)->Option<usize>{
        let token=self.diff_copy_token()?;
        let row=self.diff_focus.filter(|&row|row>=token.start&&row<token.start.saturating_add(PAGE_SIZE)).unwrap_or(token.start);
        self.diff.as_ref()?.hunk_for(row,token.start)
    }
    pub fn diff_section_token(&self,hunk:bool)->Option<DiffSectionToken>{
        let page=self.diff_copy_token()?;
        let scope=if hunk{DiffCopyScope::Hunk(self.diff_hunk()?)}else{DiffCopyScope::File(self.diff_file_index()?)};
        Some(DiffSectionToken{page,scope})
    }
    pub fn diff_copy_section(&self,token:DiffSectionToken)->Option<String>{
        if self.diff_section_token(matches!(token.scope,DiffCopyScope::Hunk(_)))!=Some(token){return None;}
        let diff=self.diff.as_ref()?;
        match token.scope{
            DiffCopyScope::File(index)=>diff.copy_file(index),
            DiffCopyScope::Hunk(start)=>diff.copy_hunk(start),
        }.map(str::to_owned)
    }
    pub fn diff_hunk_status(&self)->String{
        let Some((ordinal,count))=self.diff_hunk().and_then(|h|self.diff.as_ref()?.hunk_ordinal(h))else{return String::new();};
        format!("{} {ordinal}/{count}",self.text(Text::DiffHunk))
    }
    pub fn diff_file_count(&self) -> usize {
        if self.diff_copy_token().is_none() { 0 } else { self.diff.as_ref().map_or(0, |d| d.files.len()) }
    }
    pub fn diff_file_action(&self, to: usize) -> Option<Action> {
        let from = self.diff_file_index()?;
        if from == to || to >= self.diff_file_count() { return None; }
        Some(Action::FocusDiffFile { generation: self.diff_generation, start: self.display.start, from, to })
    }
    pub fn diff_file_step(&self, forward: bool) -> Option<Action> {
        let from = self.diff_file_index()?;
        self.diff_file_action(if forward { from.checked_add(1)? } else { from.checked_sub(1)? })
    }
    pub fn diff_file_status(&self) -> String {
        let Some(index) = self.diff_file_index() else { return String::new(); };
        let Some(file) = self.diff.as_ref().and_then(|d| d.files.get(index)) else { return String::new(); };
        let description = match file.kind {
            DiffFileKind::Text => file.name().to_owned(),
            kind => {
                let label = match (self.locale(), kind) {
                    (Locale::Es, DiffFileKind::ModeOnly) => "Solo modo",
                    (Locale::Es, DiffFileKind::RenameOnly) => "Renombrado sin cambios",
                    (Locale::Es, DiffFileKind::CopyOnly) => "Copia sin cambios",
                    (_, DiffFileKind::ModeOnly) => "Mode only",
                    (_, DiffFileKind::RenameOnly) => "Rename without edits",
                    (_, DiffFileKind::CopyOnly) => "Copy without edits",
                    (Locale::Es, DiffFileKind::RenameText) => "Renombrado con cambios",
                    (Locale::Es, DiffFileKind::CopyText) => "Copia con cambios",
                    (Locale::Es, DiffFileKind::EmptyAdded) => "Archivo vacío creado",
                    (Locale::Es, DiffFileKind::EmptyDeleted) => "Archivo vacío eliminado",
                    (Locale::Es, DiffFileKind::Binary) => "Binario · contenido no disponible",
                    (_, DiffFileKind::RenameText) => "Rename with edits",
                    (_, DiffFileKind::CopyText) => "Copy with edits",
                    (_, DiffFileKind::EmptyAdded) => "Empty file added",
                    (_, DiffFileKind::EmptyDeleted) => "Empty file deleted",
                    (_, DiffFileKind::Binary) => "Binary · content unavailable",
                    (Locale::Es, DiffFileKind::BinaryPatch) => "Parche binario · contenido no verificado",
                    (_, DiffFileKind::BinaryPatch) => "Binary patch · unverified content",
                    (_, DiffFileKind::Text) => "",
                };
                if matches!(kind, DiffFileKind::ModeOnly | DiffFileKind::EmptyAdded | DiffFileKind::EmptyDeleted | DiffFileKind::Binary | DiffFileKind::BinaryPatch) { format!("{} · {label}", file.name()) }
                else { format!("{} → {} · {label}", file.old, file.new) }
            }
        };
        format!("{} {}/{} · {} · +{} / −{} · {} {}", self.text(Text::DiffFiles), index+1,
            self.diff_file_count(), description, file.summary.added, file.summary.removed,
            file.summary.hunks, self.text(Text::Hunks))
    }
    pub fn primary_focus_row(&self)->Option<usize>{
        match self.display.panel{
            Panel::Chat=>self.chat_focus_row(),
            Panel::Changes=>self.diff_focus_row(),
            Panel::Terminal=>self.terminal_focus_row(),
            Panel::Library=>self.library_focus_row(),
            Panel::Explorer if self.workspace_active()=>self.workspace_view.focus_row(),
            Panel::Source=>{
                self.source_token()?;
                // Explicit goto/find sets selected_line. Otherwise do not
                // force scroll merely because ordinary typing moves a caret.
                let line=self.tabs.get(self.source)?.selected_line?.checked_sub(1)?;
                self.display.rows.iter().position(|r|r.index==line)
            }
            _=>None,
        }
    }
    pub fn diff_focus_row(&self) -> Option<usize> {
        self.diff_copy_token()?;
        let anchor = self.diff_focus?;
        self.presentation_display().rows.iter().position(|r| r.index == anchor ||
            r.diff_pair.as_ref().is_some_and(|pair|
                pair.old.as_ref().is_some_and(|cell| cell.index == anchor) ||
                pair.new.as_ref().is_some_and(|cell| cell.index == anchor)))
    }
    pub fn diff_context_collapsed(&self) -> bool { self.diff_context_collapsed }
    pub fn diff_context_action(&self, collapsed: bool) -> Option<Action> {
        let token = self.diff_copy_token()?;
        (self.diff_context_collapsed != collapsed).then_some(Action::SetDiffContext {
            generation: token.generation, start: token.start, collapsed,
        })
    }
    pub fn diff_action(&self, command: DiffJump) -> Option<Action> {
        let token = self.diff_copy_token()?;
        let to = self.diff.as_ref()?.anchor(token.start, self.diff_focus, command)?;
        Some(Action::JumpDiff { generation: token.generation, start: token.start, from: self.diff_focus, to, command })
    }
    /// Same ordered, localized controls in both native candidates. Disabled
    /// controls are explicit and callbacks capture the presented action.
    pub fn chat_controls(&self)->Vec<ControlSpec>{
        if self.display.panel!=Panel::Chat{return Vec::new();}
        let raw:Vec<RawPanelControl>=vec![
            ("chat-rendered",Text::ChatRendered,(self.chat_mode!=ChatMode::Rendered).then_some(Action::SetChatMode(ChatMode::Rendered)),self.chat_mode==ChatMode::Rendered),
            ("chat-source",Text::ChatSource,(self.chat_mode!=ChatMode::Source).then_some(Action::SetChatMode(ChatMode::Source)),self.chat_mode==ChatMode::Source),
            ("chat-first",Text::ChatFirst,self.chat_edge_action(false),false),
            ("chat-last",Text::ChatLast,self.chat_edge_action(true),false),
            ("chat-all",Text::ChatAll,self.chat_review_action(ChatCommand::Scope(ChatScope::All)),self.chat_scope==ChatScope::All),
            ("chat-user",Text::ChatUser,self.chat_review_action(ChatCommand::Scope(ChatScope::User)),self.chat_scope==ChatScope::User),
            ("chat-assistant",Text::ChatAssistant,self.chat_review_action(ChatCommand::Scope(ChatScope::Assistant)),self.chat_scope==ChatScope::Assistant),
            ("chat-prev-match",Text::PreviousMatch,self.chat_review_step(false),false),
            ("chat-next-match",Text::NextMatch,self.chat_review_step(true),false),
            ("chat-clear",Text::ClearFind,self.chat_review_action(ChatCommand::Clear),false),
            ("chat-search-conversation",Text::HistoryIpcSearchConversation,self.chat_review_action(ChatCommand::SearchConversation),false),
            ("chat-select-page",Text::ChatSelectPage,self.chat_selection_action(ChatSelectionCommand::SelectPage),false),
            ("chat-clear-selection",Text::ChatClearSelection,self.chat_selection_action(ChatSelectionCommand::Clear),false),
            ("chat-reuse-edit",Text::ChatReuseEdit,self.chat_reuse_action(ChatReuseMode::EditUser),false),
            ("chat-reuse-quote",Text::ChatReuseQuote,self.chat_reuse_action(ChatReuseMode::QuoteSelection),false),
            ("chat-reuse-confirm",Text::ChatReuseConfirm,self.chat_reuse_confirm_action(),false),
            ("chat-reuse-cancel",Text::CloseCancel,self.chat_reuse_cancel_action(),false),
        ];
        raw.into_iter().map(ControlSpec::from).collect()
    }
    pub fn terminal_controls(&self)->Vec<ControlSpec>{
        if self.display.panel!=Panel::Terminal{return Vec::new();}
        let recording=self.terminal_recording;
        let raw:Vec<RawPanelControl>=vec![
            ("terminal-main",Text::TerminalMain,(recording!=TerminalRecording::Main).then_some(Action::SetTerminalRecording(TerminalRecording::Main)),recording==TerminalRecording::Main),
            ("terminal-build",Text::TerminalBuild,(recording!=TerminalRecording::Build).then_some(Action::SetTerminalRecording(TerminalRecording::Build)),recording==TerminalRecording::Build),
            ("terminal-test",Text::TerminalTest,(recording!=TerminalRecording::Test).then_some(Action::SetTerminalRecording(TerminalRecording::Test)),recording==TerminalRecording::Test),
            ("terminal-first",Text::TerminalFirst,self.terminal_action(TerminalCommand::First),false),
            ("terminal-last",Text::TerminalLast,self.terminal_action(TerminalCommand::Last),false),
            ("terminal-range",Text::TerminalRange,self.terminal_action(TerminalCommand::ToggleRange),self.terminal_extend),
            ("terminal-select-page",Text::TerminalSelectPage,self.terminal_action(TerminalCommand::SelectPage),false),
            ("terminal-clear-range",Text::TerminalClearSelection,self.terminal_action(TerminalCommand::ClearSelection),false),
            ("terminal-prev-match",Text::PreviousMatch,self.terminal_step(false),false),
            ("terminal-next-match",Text::NextMatch,self.terminal_step(true),false),
            ("terminal-clear-search",Text::ClearFind,self.terminal_action(TerminalCommand::ClearSearch),false),
            ("terminal-line-mode",Text::GoToLine,self.terminal_action(TerminalCommand::ToggleLineInput),self.terminal_line_mode()),
            ("terminal-line-go",Text::TerminalJump,self.terminal_line_action(),false),
        ];
        raw.into_iter().map(ControlSpec::from).collect()
    }
    pub fn diff_controls(&self)->Vec<ControlSpec>{
        if self.display.panel!=Panel::Changes || self.git_capture_active(){return Vec::new();}
        let ready=self.diff_copy_token().is_some();
        let raw:Vec<RawPanelControl>=vec![
            ("diff-unified",Text::DiffUnified,(ready&&self.diff_mode!=DiffMode::Unified).then_some(Action::SetDiffMode(DiffMode::Unified)),self.diff_mode==DiffMode::Unified),
            ("diff-paired",Text::DiffSideBySide,(ready&&self.diff_mode!=DiffMode::SideBySide).then_some(Action::SetDiffMode(DiffMode::SideBySide)),self.diff_mode==DiffMode::SideBySide),
            ("diff-collapse",Text::DiffCollapseContext,self.diff_context_action(true),self.diff_context_collapsed),
            ("diff-expand",Text::DiffExpandContext,self.diff_context_action(false),false),
            ("diff-prev-file",Text::DiffPreviousFile,self.diff_file_step(false),false),
            ("diff-next-file",Text::DiffNextFile,self.diff_file_step(true),false),
            ("prev-block",Text::PrevBlock,self.diff_action(DiffJump::PreviousBlock),false),
            ("next-block",Text::NextBlock,self.diff_action(DiffJump::NextBlock),false),
            ("prev-hunk",Text::PrevHunk,self.diff_action(DiffJump::PreviousHunk),false),
            ("next-hunk",Text::NextHunk,self.diff_action(DiffJump::NextHunk),false),
        ];
        raw.into_iter().map(ControlSpec::from).collect()
    }
    pub fn review_copy_controls(&self)->Vec<CopySpec>{
        match self.display.panel{
            Panel::Source=>{
                let Some(token)=self.source_token()else{return Vec::new();};
                let mut specs=vec![
                    CopySpec{id:"document-copy-current",label:Text::CopyDocument,token:ReviewCopy::Document(token,false)},
                    CopySpec{id:"document-copy-original",label:Text::CopyOriginal,token:ReviewCopy::Document(token,true)},
                ];
                if let Some(conflict)=self.conflict_token(){
                    if self.tabs.get(self.source).and_then(|t|t.observed_text(conflict)).is_some(){
                        specs.push(CopySpec{id:"document-copy-observed",label:Text::ConflictCopyObserved,token:ReviewCopy::ObservedDocument(conflict)});
                    }
                }
                if self.tabs.get(self.source).and_then(|t|t.recovery_text()).is_some(){
                    specs.push(CopySpec{id:"document-copy-recovery",label:Text::ConflictCopyRecovery,token:ReviewCopy::RecoveryDocument(token)});
                }
                specs
            },
            Panel::Chat=>{
                let mut specs=self.chat_selection_copy_token().map(|token|CopySpec{
                    id:"chat-copy-selected",label:Text::ChatCopySelection,token:ReviewCopy::Chat(token)
                }).into_iter().collect::<Vec<_>>();
                if let Some(token)=self.composer_token(){
                    if !self.composer.confirming()&&!self.composer.body_text().is_empty(){
                        specs.push(CopySpec{id:"chat-copy-draft",label:Text::ChatCopyDraft,token:ReviewCopy::Draft(token)});
                    }
                }
                specs
            },
            Panel::Changes=>{
                let mut specs=self.diff_copy_token().map(|token|CopySpec{
                    id:"diff-copy-page",label:Text::DiffCopyPage,token:ReviewCopy::Diff(token)
                }).into_iter().collect::<Vec<_>>();
                for (id,label,hunk) in [("diff-copy-file",Text::DiffCopyFile,false),("diff-copy-hunk",Text::DiffCopyHunk,true)]{
                    if let Some(token)=self.diff_section_token(hunk){
                        specs.push(CopySpec{id,label,token:ReviewCopy::DiffSection(token)});
                    }
                }
                specs
            },
            Panel::Terminal=>{
                let mut specs=[("terminal-copy-page",Text::TerminalCopyPage,false),
                    ("terminal-copy-selection",Text::TerminalCopySelection,true)].into_iter().filter_map(|(id,label,selection)|
                    self.terminal_copy_token(selection).map(|token|CopySpec{id,label,token:ReviewCopy::Terminal(token)})).collect::<Vec<_>>();
                for (id,label,kind) in [("terminal-copy-recording",Text::TerminalCopyRecording,TerminalExportKind::Recording),
                    ("terminal-copy-matching",Text::TerminalCopyMatching,TerminalExportKind::MatchingLines)]{
                    if let Some(token)=self.terminal_export_token(kind){
                        specs.push(CopySpec{id,label,token:ReviewCopy::TerminalExport(token)});
                    }
                }
                specs
            },
            _=>Vec::new(),
        }
    }
    pub fn review_copy(&self,token:ReviewCopy)->Option<String>{
        match token{
            ReviewCopy::Diff(token)=>self.diff_copy_page(token),
            ReviewCopy::DiffSection(token)=>self.diff_copy_section(token),
            ReviewCopy::Terminal(token)=>self.terminal_copy(token),
            ReviewCopy::Chat(token)=>self.chat_copy_selected(token),
            ReviewCopy::ChatCode(token)=>self.chat_copy_code(token),
            ReviewCopy::Document(token,original)=>self.document_copy(token,original),
            ReviewCopy::ObservedDocument(token)=>self.observed_document_copy(token),
            ReviewCopy::RecoveryDocument(token)=>self.recovery_document_copy(token),
            ReviewCopy::Draft(token)=>self.compose_copy(token),
            ReviewCopy::TerminalExport(token)=>self.terminal_export(token),
        }
    }
    pub fn diff_status(&self) -> String {
        if self.display.panel != Panel::Changes || self.git_capture_active() || self.display.error.is_some() { return String::new(); }
        self.diff.as_ref().map_or_else(String::new, |d| {
            let s = d.summary;
            format!("+{} / −{} · {} {} · {} {} · {} {}",
                s.added, s.removed, d.files.len(), self.text(Text::DiffFiles), s.hunks, self.text(Text::Hunks),
                s.blocks, self.text(Text::ChangeBlocks))
        })
    }
    pub(super) fn reload_diff(&mut self) -> io::Result<()> {
        self.diff = None;
        self.diff_generation = self.diff_generation.checked_add(1).ok_or_else(|| invalid("diff generation exhausted"))?;
        let file = regular_file(&self.root.join("changes.diff"), MAX_FILE_BYTES)?;
        let mut text = String::new();
        file.take(MAX_FILE_BYTES + 1).read_to_string(&mut text)?;
        self.diff = Some(Diff::parse(text)?);
        Ok(())
    }
}
