//! Native Floem candidate using the same read-only model and page size as GPUI.
use ai_ui_spike_common::{VisualMark,Action, Key as EditorKey, keyboard, CodeLine, Block, BlockKind, ChatMode, ChatMessage, ChatScope, ChatCommand, Route, ContextRef, ComposeCommand, SettingsSection, SettingsCommand, InlineKind, Markdown, DiffKind, DiffJump, DiffMode, DiffCell, TerminalRecording, TerminalCommand, TerminalSpan, EditCommand, FixtureQuery, Model, Panel, SplitAxis, SplitCommand, Locale, Theme, Text, SPACE_SMALL, SPACE, PADDING, CONTROL_RADIUS, model_from_args, Row, Display, RowGeometry, row_geometry, virtual_page_width, raw_lines, PageLanding, Landing, RAW_HEADER_HEIGHT, RAW_LINE_HEIGHT, RAW_PADDING, PointerSelection, SpanHit, display_spans, CodeSpan};
use floem::{
    IntoView, Clipboard,
    event::{Event, EventListener, EventPropagation},
    keyboard::{Key, NamedKey, Modifiers},
    prelude::Color,
    reactive::{RwSignal, Scope, SignalWith, SignalUpdate},
    ext_event::create_ext_action,
    views::{Decorators, button, dyn_stack, h_stack, label, rich_text, scroll, v_stack, virtual_stack, VirtualDirection, VirtualItemSize, VirtualVector},
    text::{Attrs, AttrsList, TextLayout, Style as FontStyle, Weight, Wrap},
};
use std::{cell::RefCell, rc::Rc, io, sync::Arc, ops::Range};
use floem::{ViewId, view::View};
use floem::kurbo::Point;
use floem::style::FlexWrap;
use ai_ui_spike_common::{LayoutCommand, LAYOUT_CONTROLS, has_page_controls, has_large_fixture_control, quick_navigation_shortcut, ControlSpec, ControlState, Palette, CONTROL_PADDING, CONTROL_BORDER, CONTROL_GAP, CloseScope};
use floem::window::WindowId;
use ai_ui_spike_common::{CopySpec,ChatToken,ChatCodeToken,ReviewCopy,CellAlign,InlineSpan,tab_navigation_shortcut,flat_page_width,ViewportLanding,ScrollIntent,FLAT_ROW_HEIGHT};

fn color(rgb: u32) -> Color {
    Color::rgb8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}
#[derive(Clone, Copy)]
struct ReadUi { model: RwSignal<Model>, window_id: WindowId, scope: Scope, editor_focus: RwSignal<Option<ViewId>>, workspace_focus: RwSignal<Option<ViewId>>, navigation_focus: RwSignal<Option<ViewId>>, ime_token: RwSignal<Option<ai_ui_spike_common::SourceToken>> }
impl ReadUi {
    fn dispatch(self, action: Action) {
        self.ime_stop();
        if action == Action::RequestClose(CloseScope::Window) {
            let mut allowed = false;
            self.model.update(|m| allowed = m.request_window_close());
            if allowed { floem::window::close_window(self.window_id); }
            return;
        }
        if let Action::ConfirmClose(id) = action {
            if self.model.with(Model::close_review_scope) == Some(CloseScope::Window) {
                let mut allowed = false;
                self.model.update(|m| allowed = m.confirm_window_close(id));
                if allowed { floem::window::close_window(self.window_id); }
                return;
            }
        }
        if action == Action::NewWindow {
            let child = self.model.with(Model::fork_window);
            match child {
                Ok(child) => {
                    self.model.update(|m| m.clear_window_notice());
                    floem::window::new_window(move |id| shell(child,id), None);
                }
                Err(_) => self.model.update(|m| m.report_window_failure()),
            }
            return;
        }
        let mut handled=false;
        self.model.update(|m| { handled=m.dispatch(action); });
        #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
        if handled&&matches!(action,Action::Select(Panel::Providers|Panel::Chat)|Action::Refresh|Action::CodexRuntime{..}|Action::CodexChatTarget{..}|Action::ServiceReview{command:ai_ui_spike_common::ServiceReviewCommand::HistoryChatPrevious|ai_ui_spike_common::ServiceReviewCommand::HistoryChatNext|ai_ui_spike_common::ServiceReviewCommand::HistoryChatSelect(_)|ai_ui_spike_common::ServiceReviewCommand::CredentialsOpenCodex,..}){self.pump_codex_runtime();}
        #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
        if handled&&matches!(action,Action::Select(Panel::Providers|Panel::Chat)|Action::Refresh|Action::ClaudeTarget{..}|Action::ClaudeChatTarget{..}|Action::ClaudeCatalogPage{..}|Action::ClaudeCatalogOpen{..}|Action::ClaudeStop{..}|Action::ServiceReview{command:ai_ui_spike_common::ServiceReviewCommand::HistoryChatPrevious|ai_ui_spike_common::ServiceReviewCommand::HistoryChatNext|ai_ui_spike_common::ServiceReviewCommand::HistoryChatSelect(_)|ai_ui_spike_common::ServiceReviewCommand::CredentialsOpenClaude,..}){self.pump_claude_runtime();}
        #[cfg(all(target_os="linux",any(feature="history-ipc",feature="diagnostic-ipc")))]
        if handled{self.arm_auth_poll();}
        if handled{self.arm_service_read_poll();}
        self.pump();
        self.pump_diagnostic();
        self.pump_git_capture();
        self.pump_workspace();
        if action==Action::OpenNavigation && self.model.with(Model::library_navigation_active){
            if let Some(id)=self.navigation_focus.with(|id|*id){id.request_focus();}
        }
        if matches!(action,Action::EditorInput{..}|Action::OpenReplace(_)) && self.model.with(|m|m.input_mode().is_some()){
            if let Some(id)=self.editor_focus.with(|id|*id){id.request_focus();}
        }
        if handled&&matches!(action,Action::WorkspaceView{command,..} if command.focuses_editor())&&self.model.with(Model::workspace_draft_token).is_some(){
            if let Some(id)=self.workspace_focus.with(|id|*id){id.request_focus();}
        }
    }
    fn pointer(self, select: Action, hit: SpanHit, displayed: &str, index: usize, mode: Option<PointerSelection>) -> bool {
        let Action::GoToLine { token, line } = select else { return false; };
        let Some(byte) = hit.offset(displayed, index) else { return false; };
        let mut handled = false;
        if mode.is_none() && !self.model.with(Model::pointer_active) { return false; }
        if mode.is_some() { self.ime_stop(); }
        self.model.update(|m| handled = match mode {
            Some(mode) => m.pointer_begin(token, line, byte, mode),
            None => m.pointer_move(token, line, byte),
        });
        if handled {
            self.pump();
            if mode.is_some() {
                if let Some(id) = self.editor_focus.with(|id| *id) { id.request_focus(); }
                self.ime_start();
            }
        }
        handled
    }
    fn ime_start(self) {
        let token = self.model.with(|m| (m.input_mode() == Some(ai_ui_spike_common::InputMode::Edit)).then(|| m.source_token()).flatten());
        self.ime_token.update(|v| *v = token);
        floem::action::set_ime_allowed(token.is_some());
    }
    fn ime_stop(self) {
        self.ime_token.update(|v| *v = None);
        if self.model.with(|m| m.composition().is_some()) {
            self.model.update(|m| { m.composition_cancel(); });
        }
        floem::action::set_ime_allowed(false);
    }
    fn ime_event(self, event: &Event) -> EventPropagation {
        let Some(token) = self.ime_token.with(|v| *v) else { return EventPropagation::Continue; };
        let mut handled = false;
        match event {
            Event::ImePreedit { text, cursor } => {
                self.model.update(|m| handled = m.composition_update(token, text, *cursor).is_ok());
            }
            Event::ImeCommit(text) => {
                self.model.update(|m| handled = m.composition_commit(token, text).is_ok());
                // Bind a subsequent composition to the new revision only
                // after this focused session's commit was accepted.
                if handled { self.ime_start(); }
            }
            _ => return EventPropagation::Continue,
        }
        if handled { self.pump(); EventPropagation::Stop } else { EventPropagation::Continue }
    }
    fn pointer_end(self) {
        if self.model.with(Model::pointer_active) { self.model.update(|m| { m.pointer_end(); }); }
    }
    fn pump_workspace(self) {
        if !self.model.with(Model::workspace_ready) { return; }
        let mut request = None;
        self.model.update(|m| request = m.take_workspace());
        let Some(request) = request else { return; };
        let revision = request.revision();
        let delivery_scope = self.scope.create_child();
        let notify = create_ext_action(delivery_scope, move |completion| {
            self.model.update(|m| { let _ = m.complete_workspace(completion); });
            delivery_scope.dispose();
        });
        if std::thread::Builder::new().name("workspace-view-read".into())
            .spawn(move || notify(request.run())).is_err() {
            delivery_scope.dispose();
            self.model.update(|m| { let _ = m.workspace_start_failed(revision); });
        }
    }
    fn pump_git_capture(self) {
        if !self.model.with(Model::git_capture_ready) { return; }
        let mut request = None;
        self.model.update(|m| request = m.take_git_capture());
        let Some(request) = request else { return; };
        let revision = request.revision();
        let delivery_scope = self.scope.create_child();
        let notify = create_ext_action(delivery_scope, move |completion| {
            self.model.update(|m| { let _ = m.complete_git_capture(completion); });
            delivery_scope.dispose();
        });
        if std::thread::Builder::new().name("git-capture-read".into())
            .spawn(move || notify(request.run())).is_err() {
            delivery_scope.dispose();
            self.model.update(|m| { let _ = m.git_capture_start_failed(revision); });
        }
    }
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    fn pump_claude_runtime(self){
        let mut request=None;
        self.model.update(|m|request=m.take_claude_runtime());
        let Some(request)=request else{return;};
        let generation=request.generation();
        let delivery_scope=self.scope.create_child();
        let notify=create_ext_action(delivery_scope,move|completion|{
            let accepted=self.model.try_update(|m|m.complete_claude_runtime(completion)).unwrap_or(false);
            delivery_scope.dispose();
            if accepted{self.arm_claude_runtime();}
        });
        if std::thread::Builder::new().name("claude-runtime-read".into())
            .spawn(move||notify(request.run_local())).is_err(){
            delivery_scope.dispose();
            self.model.update(|m|m.claude_runtime_view().start_failed(generation));
            self.arm_claude_runtime();
        }
    }
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    fn arm_claude_runtime(self){
        let Some(Some(wake))=self.model.try_update(Model::arm_claude_runtime)else{return;};
        let _=floem::action::exec_after(wake.delay(),move |_|{
            if self.model.try_update(|m|m.wake_claude_runtime(wake))==Some(true){
                self.pump_claude_runtime();
            }
        });
    }
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    fn pump_codex_runtime(self){
        let mut request=None;
        self.model.update(|m|request=m.take_codex_runtime());
        let Some(request)=request else{return;};
        let generation=request.generation();
        let delivery_scope=self.scope.create_child();
        let notify=create_ext_action(delivery_scope,move|completion|{
            let accepted=self.model.try_update(|m|m.complete_codex_runtime(completion)).unwrap_or(false);
            delivery_scope.dispose();
            if accepted{self.arm_codex_runtime();}
        });
        if std::thread::Builder::new().name("codex-runtime-read".into())
            .spawn(move||notify(request.run_local())).is_err(){
            delivery_scope.dispose();
            self.model.update(|m|m.codex_runtime_view().start_failed(generation));
            self.arm_codex_runtime();
        }
    }
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    fn arm_codex_runtime(self){
        let Some(Some(wake))=self.model.try_update(Model::arm_codex_runtime)else{return;};
        let _=floem::action::exec_after(wake.delay(),move |_|{
            if self.model.try_update(|m|m.wake_codex_runtime(wake))==Some(true){
                self.pump_codex_runtime();
            }
        });
    }
    #[cfg(all(target_os="linux",any(feature="history-ipc",feature="diagnostic-ipc")))]
    fn arm_auth_poll(self){
        let Some(Some(sequence))=self.model.try_update(Model::arm_auth_poll)else{return;};
        let _=floem::action::exec_after(std::time::Duration::from_millis(150),move |_|{
            if self.model.try_update(|m|m.wake_auth_poll(sequence)).is_some(){self.arm_auth_poll();}
        });
    }
    fn arm_service_read_poll(self){
        let Some(Some(ticket))=self.model.try_update(Model::arm_service_read_poll)else{return;};
        let _=floem::action::exec_after(std::time::Duration::from_millis(150),move |_|{
            if self.model.try_update(|m|m.wake_service_read_poll(ticket)).is_some(){self.arm_service_read_poll();}
        });
    }
    fn pump_diagnostic(self) {
        if !self.model.with(Model::diagnostic_ready) { return; }
        let mut request = None;
        self.model.update(|m| request = m.take_diagnostic());
        let Some(request) = request else { return; };
        let revision = request.revision();
        let delivery_scope = self.scope.create_child();
        let notify = create_ext_action(delivery_scope, move |completion| {
            self.model.update(|m| { let _ = m.complete_diagnostic(completion); });
            delivery_scope.dispose();
        });
        if std::thread::Builder::new().name("diagnostic-read".into())
            .spawn(move || notify(request.run())).is_err() {
            delivery_scope.dispose();
            self.model.update(|m| { let _ = m.diagnostic_start_failed(revision); });
        }
    }
    fn pump(self) {
        if !self.model.with(|m| m.read_ready()) { return; }
        let mut request = None;
        self.model.update(|m| request = m.take_read());
        let Some(request) = request else { return; };
        let generation = request.generation();
        let delivery_scope = self.scope.create_child();
        let notify = create_ext_action(delivery_scope, move |completion| {
            self.model.update(|m| { let _ = m.complete_read(completion); });
            self.pump();
            delivery_scope.dispose();
        });
        if std::thread::Builder::new().name("fixture-read".into())
            .spawn(move || notify(request.run())).is_err() {
            delivery_scope.dispose();
            self.model.update(|m| { let _ = m.read_start_failed(generation); });
        }
    }
}

struct VirtualRows { rows: Arc<Vec<ai_ui_spike_common::Row>> }
impl VirtualVector<ai_ui_spike_common::Row> for VirtualRows {
    fn total_len(&self) -> usize { self.rows.len() }
    fn slice(&mut self, range: Range<usize>) -> impl Iterator<Item = ai_ui_spike_common::Row> {
        let start = range.start.min(self.rows.len());
        let end = range.end.min(self.rows.len()).max(start);
        self.rows[start..end].iter().cloned()
    }
}
// Short, flat fixture rows have an explicit fixed-height layout. This is
// a laboratory contract to validate at real DPI and font settings.
fn fixed_rows(model:&Model)->bool{flat_page_width(model.presentation_display()).is_some()}
fn fixed_width(model:&Model)->f64{f64::from(flat_page_width(model.presentation_display()).unwrap_or(200))}

// The page Arc is shared. Only the items requested by VirtualStack are
// cloned, with the same explicit geometry used by the row renderer.
#[derive(Clone, PartialEq, Eq, Hash)]
struct SizedRow { row: Row, geometry: RowGeometry, chat_token:Option<ChatToken>,chat_pick:Option<ControlSpec> }
struct SizedRows { rows: Arc<Vec<Row>>, panel: Panel, mode: ChatMode, chat_token:Option<ChatToken>,chat_picks:Vec<Option<ControlSpec>> }
impl VirtualVector<SizedRow> for SizedRows {
    fn total_len(&self) -> usize { self.rows.len() }
    fn slice(&mut self, range: Range<usize>) -> impl Iterator<Item = SizedRow> {
        let start = range.start.min(self.rows.len());
        let end = range.end.min(self.rows.len()).max(start);
        let panel = self.panel;
        let mode = self.mode;
        let chat_token=self.chat_token;
        let picks=&self.chat_picks;
        self.rows[start..end].iter().enumerate().filter_map(move |(i,row)| {
            row_geometry(row, panel, mode).map(|geometry| SizedRow { row: row.clone(), geometry,chat_token,
                chat_pick:picks.get(start+i).copied().flatten() })
        })
    }
}
fn pane(model: &Model, secondary: bool) -> Option<&Display> {
    if secondary { model.split_display() } else { Some(model.presentation_display()) }
}
fn sized_width(model: &Model, secondary: bool) -> Option<u32> {
    virtual_page_width(pane(model, secondary)?, model.chat_mode())
}
fn sized_rows(model: &Model, secondary: bool) -> SizedRows {
    let page = pane(model, secondary);
    let mode = model.chat_mode();
    let rows = page.filter(|p| virtual_page_width(p, mode).is_some())
        .map_or_else(|| Arc::new(Vec::new()), |p| Arc::clone(&p.rows));
    let chat_token=if secondary{None}else{model.transcript_token()};
    let chat_picks=if chat_token.is_some(){rows.iter().map(|r|model.chat_pick(r.index)).collect()}else{Vec::new()};
    SizedRows { rows, panel: page.map_or(Panel::Overview, |p| p.panel), mode,chat_token,chat_picks }
}
fn landing_target(model: RwSignal<Model>, secondary: bool) -> impl Fn() -> Option<Point> {
    let tracker=RefCell::new(ViewportLanding::default());
    move || {
        let intent=model.with(|m|tracker.borrow_mut().observe(pane(m,secondary),m.chat_mode(),
            if secondary{None}else{m.primary_focus_row()}));
        intent.map(|intent|Point::new(0.,match intent{
            ScrollIntent::Top=>0.,
            ScrollIntent::Bottom=>1_000_000_000.,
            ScrollIntent::Offset(y)=>f64::from(y),
        }))
    }
}

fn static_control_state(m:&Model,action:Action)->ControlState{
    let enabled=match action{
        Action::Previous=>m.page_navigation_available(false),
        Action::Next=>m.page_navigation_available(true),
        Action::OpenLargeSource=>m.can_open_large_source(),
        Action::SaveSession=>m.session_enabled(),
        Action::SetDiffMode(_)=>m.display().panel==Panel::Changes&&!m.display().loading&&m.display().error.is_none(),
        Action::Layout(command)=>m.layout_action(command).is_some(),
        _=>true,
    };
    let selected=match action{
        Action::Select(panel)=>m.display().panel==panel,
        Action::OpenNavigation=>m.library_navigation_active(),
        Action::SetTheme(theme)=>m.preferences().theme==theme,
        Action::SetLocale(locale)=>m.locale()==locale,
        Action::SetChatMode(mode)=>m.chat_mode()==mode,
        Action::SetDiffMode(mode)=>m.diff_mode()==mode,
        Action::SetTerminalRecording(recording)=>m.terminal_recording()==recording,
        Action::Layout(LayoutCommand::ToggleTools)=>m.layout_tools_visible(),
        _=>false,
    };
    ControlState::new(enabled,selected)
}

fn control_surface(s:floem::style::Style,p:Palette,state:ControlState)->floem::style::Style{
    let v=state.visual(p);
    s.background(color(v.background)).color(color(v.foreground))
        .border(f64::from(CONTROL_BORDER)).border_color(color(v.border))
        .border_radius(CONTROL_RADIUS as f64).padding(CONTROL_PADDING as f64)
        .focus_visible(move |s|s.border_color(color(v.focus_border)))
        .disabled(move |s|s.background(color(v.background)).color(color(v.foreground)).border_color(color(v.border)))
}

fn control(name:Text,action:Action,ui:ReadUi)->impl IntoView{
    let model=ui.model;
    button(label(move ||model.with(|m|static_control_state(m,action).caption(m.text(name)))))
        .keyboard_navigable().disabled(move ||model.with(|m|!static_control_state(m,action).enabled))
        .action(move ||ui.dispatch(action))
        .style(move |s|model.with(|m|control_surface(s,m.palette(),static_control_state(m,action))))
}

fn optional_control(spec:ControlSpec,ui:ReadUi)->impl IntoView{
    let model=ui.model;
    button(label(move ||model.with(|m|spec.caption(m.locale()))))
        .keyboard_navigable().disabled(move ||spec.action.is_none())
        .action(move ||{if let Some(action)=spec.action{ui.dispatch(action);}})
        .style(move |s|model.with(|m|control_surface(s,m.palette(),spec.state())))
}

fn review_copy_control(spec:CopySpec,ui:ReadUi)->impl IntoView{
    let model=ui.model;
    button(label(move ||model.with(|m|m.text(spec.label))))
        .keyboard_navigable().action(move ||{
            if let Some(text)=model.with(|m|m.review_copy(spec.token)){let _=Clipboard::set_contents(text);}
        }).style(move |s|model.with(|m|control_surface(s,m.palette(),ControlState::new(true,false))))
}
fn terminal_spans(spans: Vec<TerminalSpan>, action: Option<Action>, ui: ReadUi, fixed: bool) -> impl IntoView {
    let model = ui.model;
    let selected = matches!(action,Some(Action::Terminal { command:TerminalCommand::Row { selected:true,.. },.. }));
    let matched = matches!(action,Some(Action::Terminal { command:TerminalCommand::Row { matched:true,.. },.. }));
    h_stack((
        label(move || if selected { "▸" } else if matched { "•" } else { " " }).style(move |s| s.width(12.)
            .color(color(model.with(|m| m.palette().accent)))),
        dyn_stack(move || spans.iter().cloned().enumerate().collect::<Vec<_>>(), |(i,_)| *i,
            move |(_,span)| {
                let style = span.style;
                label(move || span.text.clone()).style(move |s| {
                    let (fg,bg) = style.colors(model.with(|m| m.palette()));
                    let s = s.color(color(fg)).background(color(bg));
                    if style.bold { s.font_bold() } else { s }
                })
            }).style(|s| s.flex_row()),
    )).on_event(EventListener::PointerDown,move |event| {
        let Event::PointerDown(e) = event else { return EventPropagation::Continue; };
        if !e.button.is_primary() { return EventPropagation::Continue; }
        if let Some(action) = action { ui.dispatch(action); EventPropagation::Stop }
        else { EventPropagation::Continue }
    }).style(move |s| {
        let p = model.with(|m| m.palette());
        let s = s.flex_row().background(color(p.surface));
        let h=f64::from(FLAT_ROW_HEIGHT);
        let s = if fixed { s.height(h).min_height(h).max_height(h) } else { s.padding(SPACE as f64) };
        if selected || matched { s.border(1.).border_color(color(p.accent)) } else { s }
    })
}

fn diff_cell(cell: Option<DiffCell>, model: RwSignal<Model>) -> impl IntoView {
    let kind = cell.as_ref().map(|c| c.kind);
    let line = cell.as_ref().map_or_else(String::new, |c| c.line.to_string());
    let segments = cell.as_ref().map(|c| c.segments().into_iter()
        .filter(|(s,_)| !s.is_empty()).map(|(s,changed)| (s.to_owned(), changed)).collect::<Vec<_>>())
        .unwrap_or_default();
    h_stack((
        label(move || line.clone()).style(move |s| s.width(52.).flex_shrink(0.)
            .color(color(model.with(|m| m.palette().muted)))),
        dyn_stack(move || segments.iter().cloned().enumerate().collect::<Vec<_>>(),
            |(i,_)| *i, move |(_, (text,changed))| {
                label(move || text.clone()).style(move |s| if changed { s.font_bold() } else { s })
            }).style(|s| s.flex_row().flex_wrap(FlexWrap::Wrap).min_width(0.).flex_grow(1.)),
    )).style(move |s| {
        let p = model.with(|m| m.palette());
        let (bg,fg) = match kind {
            Some(DiffKind::Added) => (p.added_bg,p.added),
            Some(DiffKind::Removed) => (p.removed_bg,p.removed),
            _ => (p.surface,p.text),
        };
        s.flex_basis(0.).flex_grow(1.).min_width(0.).padding(SPACE_SMALL as f64)
            .background(color(bg)).color(color(fg)).border(1.).border_color(color(p.border))
    })
}

fn markdown_layout(spans:&[InlineSpan],kind:BlockKind,p:Palette,size:f32)->TextLayout{
    let fg=if kind==BlockKind::Quote{p.muted}else{p.text};
    let mut base=Attrs::new().color(color(fg)).font_size(size);
    if matches!(kind,BlockKind::Heading(_)|BlockKind::TableHeader){base=base.weight(Weight::BOLD);}
    let mut attrs=AttrsList::new(base);
    let mut text=String::new();
    for span in spans{
        let start=text.len();
        text.push_str(&span.text);
        let style=match span.kind{
            InlineKind::Plain=>base,
            InlineKind::Strong=>base.weight(Weight::BOLD),
            InlineKind::Emphasis=>base.style(FontStyle::Italic),
            InlineKind::Code if kind!=BlockKind::Code=>base.color(color(p.accent)),
            InlineKind::Code=>base,
        };
        if start!=text.len(){attrs.add_span(start..text.len(),style);}
    }
    let mut layout=TextLayout::new();
    layout.set_text(&text,attrs);
    layout
}
fn markdown_block(block:Block,ui:ReadUi,copy:Option<ChatCodeToken>)->impl IntoView{
    let model=ui.model;
    let kind=block.kind;
    if block.is_table_row(){
        let header=kind==BlockKind::TableHeader;
        let cells=block.table_cells().map(|(align,spans)|(align,spans.to_vec())).collect::<Vec<_>>();
        return dyn_stack(
            move ||cells.iter().cloned().enumerate().collect::<Vec<_>>(),
            |(i,_)|*i,
            move |(_, (align,spans))|{
                h_stack((rich_text(move ||markdown_layout(&spans,kind,model.with(Model::palette),14.))
                    .style(|s|s.min_width(0.).flex_shrink(1.)),))
                    .style(move |s|{
                        let p=model.with(Model::palette);
                        let s=s.width(0.).min_width(0.).flex_grow(1.).padding(SPACE_SMALL as f64)
                            .color(color(p.text)).border(1.).border_color(color(p.border));
                        match align{CellAlign::Left=>s.justify_start(),CellAlign::Center=>s.justify_center(),CellAlign::Right=>s.justify_end()}
                    })
            },
        ).style(move |s|{
            let p=model.with(Model::palette);
            s.flex_row().width_full().min_width(0.).background(color(if header{p.control}else{p.surface}))
        }).into_any();
    }
    let language=block.language.clone();
    let rich=rich_text(move ||markdown_layout(&block.spans,kind,model.with(Model::palette),block.font_size()))
        .style(|s|s.min_width(0.).width_full());
    v_stack((
        h_stack((
            label(move ||language.clone().unwrap_or_default()).style(move |s|s.color(color(model.with(|m|m.palette().muted)))),
            dyn_stack(move ||copy.into_iter().map(|token|CopySpec{
                id:"chat-copy-code",label:Text::ChatCopyCode,token:ReviewCopy::ChatCode(token)
            }).collect::<Vec<_>>(),|spec|*spec,move |spec|review_copy_control(spec,ui)),
        )).style(move |s|if kind==BlockKind::Code{s.flex_wrap(FlexWrap::Wrap).column_gap(CONTROL_GAP as f64)}else{s.hide()}),
        rich,
    )).style(move |s| {
        let p = model.with(|m| m.palette());
        let s = s.min_width(0.).width_full();
        match kind {
            BlockKind::Code => s.background(color(p.control)).padding(SPACE as f64).border_radius(CONTROL_RADIUS as f64),
            BlockKind::Blank => s.height(SPACE as f64),
            _ => s,
        }
    }).into_any()
}

fn chat_message(message: ChatMessage, index: usize, mode: ChatMode, ui:ReadUi,token:Option<ChatToken>,pick:Option<ControlSpec>) -> impl IntoView {
    let model=ui.model;
    let role = message.role;
    let expected = message.source.clone();
    let fallback = matches!(&message.markdown, Markdown::SourceOnly) && mode == ChatMode::Rendered;
    let blocks = match message.markdown {
        Markdown::Rendered(blocks) if mode == ChatMode::Rendered => Some(blocks),
        _ => None,
    };
    let raw = blocks.is_none();
    v_stack((
        h_stack((
            label(move || model.with(|m| format!("{}{} · {}", m.chat_match_marker(index), role.label(m.locale()), m.transcript_sequence(index,token).map_or_else(||(index+1).to_string(),|seq|format!("#{seq}")))))
                .style(move |s| s.font_bold().color(color(model.with(|m| m.palette().muted)))),
            button(label(move || model.with(|m| m.text(Text::ChatCopy)))).keyboard_navigable().action(move || {
                if let Some(text) = model.with(|m|token.and_then(|t|m.chat_copy_at(t,index,&expected))) {
                    let _ = Clipboard::set_contents(text);
                }
            }).style(move |s| {
                let p = model.with(|m| m.palette());
                s.background(color(p.control)).color(color(p.text)).padding(SPACE_SMALL as f64)
                    .border_radius(CONTROL_RADIUS as f64)
            }),
            dyn_stack(move ||pick.into_iter().collect::<Vec<_>>(),|spec|*spec,move |spec|optional_control(spec,ui)),
        )).style(|s| s.flex_row().column_gap(SPACE as f64)),
        label(move || model.with(|m| m.text(Text::ChatFallback)))
            .style(move |s| if fallback { s.color(color(model.with(|m| m.palette().muted))) } else { s.hide() }),
        label(move || message.source.clone()).style(move |s| if raw { s.min_width(0.).width_full() } else { s.hide() }),
        dyn_stack(
            move || blocks.as_ref().map_or_else(Vec::new, |b| b.iter().cloned().enumerate().collect::<Vec<_>>()),
            |(i, _)| *i,
            move |(ordinal,block)|{
                let copy=block.code_text().and_then(|_|token.map(|page|ChatCodeToken{page,index,block:ordinal}));
                markdown_block(block,ui,copy)
            },
        ).style(move |s| if raw { s.hide() } else { s.flex_col().width_full().row_gap(SPACE_SMALL as f64) }),
    )).style(|s| s.min_width(0.).width_full().row_gap(SPACE_SMALL as f64).padding(SPACE as f64))
}

// Use the very same shaped layout supplied to RichText for hit testing.
// Interactive spans are unwrapped, have no padding, and do not flex-shrink.
fn pointer_span(span: CodeSpan, hit: SpanHit, select: Option<Action>, ui: ReadUi, unwrapped: bool) -> impl IntoView {
    let model = ui.model;
    if select.is_none() || span.text.chars().any(char::is_control) || span.text.is_empty() {
        let style_span = span.clone();
        return label(move || span.text.clone()).style(move |s| {
            let (fg,bg) = style_span.colors(model.with(|m| m.palette()));
            let s = s.color(color(fg)).background(color(bg));
            if unwrapped { s.text_clip() } else { s }
        }).into_any();
    }
    let text = span.text.clone();
    let rendered = Rc::new(RefCell::new(None::<TextLayout>));
    let measured = Rc::clone(&rendered);
    let move_layout = Rc::clone(&rendered);
    let move_text = text.clone();
    let style_span = span.clone();
    rich_text(move || {
        let (fg,_) = span.colors(model.with(|m| m.palette()));
        let mut layout = TextLayout::new();
        layout.set_text(&span.text, AttrsList::new(Attrs::new().color(color(fg)).font_size(14.)));
        layout.set_wrap(Wrap::None);
        *measured.borrow_mut() = Some(layout.clone());
        layout
    }).style(move |s| {
        let (_,bg) = style_span.colors(model.with(|m| m.palette()));
        s.padding(0.).flex_shrink(0.).text_clip().background(color(bg))
    }).on_event(EventListener::PointerDown, move |event| {
        let Event::PointerDown(event) = event else { return EventPropagation::Continue; };
        if !event.button.is_primary() || event.modifiers.intersects(Modifiers::CONTROL | Modifiers::META | Modifiers::ALT | Modifiers::ALTGR) {
            return EventPropagation::Continue;
        }
        let Some(action) = select else { return EventPropagation::Continue; };
        let index = rendered.borrow().as_ref().map(|layout| layout.hit_point(event.pos).index);
        let Some(index) = index else { return EventPropagation::Continue; };
        if ui.pointer(action, hit, &text, index, Some(PointerSelection::from_click(event.modifiers.contains(Modifiers::SHIFT), usize::from(event.count)))) {
            EventPropagation::Stop
        } else { EventPropagation::Continue }
    }).on_event(EventListener::PointerMove, move |event| {
        let Event::PointerMove(event) = event else { return EventPropagation::Continue; };
        if !ui.model.with(Model::pointer_active) { return EventPropagation::Continue; }
        let Some(action) = select else { return EventPropagation::Continue; };
        let index = move_layout.borrow().as_ref().map(|layout| layout.hit_point(event.pos).index);
        let Some(index) = index else { return EventPropagation::Continue; };
        if ui.pointer(action, hit, &move_text, index, None) { EventPropagation::Stop }
        else { EventPropagation::Continue }
    }).on_event(EventListener::PointerUp, move |_| {
        ui.pointer_end();
        EventPropagation::Continue
    }).into_any()
}

fn code_line(code: CodeLine, fold: Option<Action>, select: Option<Action>, ui: ReadUi, unwrapped: bool) -> impl IntoView {
    let model = ui.model;
    let number = format!("{:05}", code.number);
    let toggle = match (code.fold_end, code.collapsed) {
        (Some(_), true) => "▸", (Some(_), false) => "▾", _ => " ",
    };
    let active = code.active;
    let collapsed = code.collapsed;
    let count = code.folded_count();
    let limited = code.lexical_limited;
    let spans = display_spans(&code.spans);
    h_stack((
        button(number).action(move || {
            if let Some(action) = select { ui.dispatch(action); }
        }).disabled(move || select.is_none()).style(move |s| {
            let p = model.with(|m| m.palette());
            s.width(65.).color(color(if active { p.accent } else { p.muted })).background(color(p.surface))
        }),
        button(toggle).action(move || {
            if let Some(action) = fold { ui.dispatch(action); }
        }).disabled(move || fold.is_none()).style(move |s| {
            let p = model.with(|m| m.palette());
            s.width(20.).color(color(p.muted)).background(color(p.surface))
        }),
        dyn_stack(
            move || spans.iter().cloned().enumerate().collect::<Vec<_>>(),
            |(i, _)| *i,
            move |(_, (span, hit))| pointer_span(span, hit, select, ui, unwrapped),
        ).style(|s| s.flex_row().min_width(0.)),
        label(move || model.with(|m| format!("… {count} {}", m.text(Text::FoldedLines))))
            .style(move |s| if collapsed { s.color(color(model.with(|m| m.palette().muted))) } else { s.hide() }),
        label(move || model.with(|m| m.text(Text::LexicalLimited)))
            .style(move |s| if limited { s.color(color(model.with(|m| m.palette().muted))) } else { s.hide() }),
    )).style(|s| s.column_gap(SPACE_SMALL as f64).padding(SPACE_SMALL as f64))
}

fn raw_chat_row(message: ChatMessage, index: usize, ui: ReadUi, token:Option<ChatToken>,pick:Option<ControlSpec>) -> impl IntoView {
    let model = ui.model;
    let role = message.role;
    let expected = message.source.clone();
    let lines: Vec<String> = raw_lines(&message.source).map(str::to_owned).collect();
    v_stack((
        h_stack((
            label(move || model.with(|m| format!("{}{} · {}", m.chat_match_marker(index), role.label(m.locale()), m.transcript_sequence(index,token).map_or_else(||(index+1).to_string(),|seq|format!("#{seq}")))))
                .style(move |s| s.font_bold().color(color(model.with(|m| m.palette().muted)))),
            button(label(move || model.with(|m| m.text(Text::ChatCopy)))).keyboard_navigable().action(move || {
                if let Some(text) = model.with(|m|token.and_then(|t|m.chat_copy_at(t,index,&expected))) {
                    let _ = Clipboard::set_contents(text);
                }
            }).style(move |s| {
                let p = model.with(|m| m.palette());
                s.background(color(p.control)).color(color(p.text)).padding(SPACE_SMALL as f64)
                    .border_radius(CONTROL_RADIUS as f64)
            }),
            dyn_stack(move ||pick.into_iter().collect::<Vec<_>>(),|spec|*spec,move |spec|optional_control(spec,ui)),
        )).style(|s| s.height(RAW_HEADER_HEIGHT as f64).min_height(RAW_HEADER_HEIGHT as f64)
            .max_height(RAW_HEADER_HEIGHT as f64).items_center().column_gap(SPACE as f64)),
        dyn_stack(
            move || lines.iter().cloned().enumerate().collect::<Vec<_>>(),
            |(i, _)| *i,
            move |(_, line)| label(move || line.clone()).style(|s| {
                s.height(RAW_LINE_HEIGHT as f64).min_height(RAW_LINE_HEIGHT as f64)
                    .max_height(RAW_LINE_HEIGHT as f64).text_clip()
            }),
        ).style(|s| s.flex_col().width_full().row_gap(0.)),
    )).style(|s| s.flex_col().width_full().padding(RAW_PADDING as f64).row_gap(0.))
}

fn sized_stack(ui: ReadUi, secondary: bool) -> impl IntoView {
    let model = ui.model;
    virtual_stack(
        VirtualDirection::Vertical,
        VirtualItemSize::Fn(Box::new(|item: &SizedRow| f64::from(item.geometry.height))),
        move || model.with(|m| sized_rows(m, secondary)),
        |item| item.clone(),
        move |item| {
            let row = item.row;
            let height = f64::from(item.geometry.height);
            let body = if let Some(code) = row.code {
                code_line(code, if secondary { None } else { row.fold_action },
                    if secondary { None } else { row.action }, ui, true).into_any()
            } else if let Some(message) = row.chat {
                raw_chat_row(message, row.index, ui,item.chat_token,item.chat_pick).into_any()
            } else {
                label(move || row.text.clone()).style(|s| s.padding(SPACE_SMALL as f64).text_clip()).into_any()
            };
            v_stack((body,)).style(move |s| s.height(height).min_height(height).max_height(height)
                .width_full().row_gap(0.))
        },
    ).style(move |s| {
        if let Some(width) = model.with(|m| sized_width(m, secondary)) {
            s.flex_col().width_full().min_width(f64::from(width)).font_size(14.).row_gap(0.)
        } else { s.hide() }
    })
}

fn editor_event(event: &Event, ui: ReadUi, composer: bool) -> EventPropagation {
    editor_event_inner(event,ui,composer,false)
}
fn editor_event_inner(event:&Event,ui:ReadUi,composer:bool,history_title:bool)->EventPropagation{
    let model = ui.model;
    let Event::KeyDown(event) = event else { return EventPropagation::Continue; };
    let (name, text) = match &event.key.logical_key {
        Key::Character(s) => (s.as_str(), Some(s.as_str())),
        Key::Named(NamedKey::ArrowLeft) => ("left", None),
        Key::Named(NamedKey::ArrowRight) => ("right", None),
        Key::Named(NamedKey::ArrowUp) => ("up", None),
        Key::Named(NamedKey::ArrowDown) => ("down", None),
        Key::Named(NamedKey::Home) => ("home", None),
        Key::Named(NamedKey::End) => ("end", None),
        Key::Named(NamedKey::PageUp) => ("pageup", None),
        Key::Named(NamedKey::PageDown) => ("pagedown", None),
        Key::Named(NamedKey::Backspace) => ("backspace", None),
        Key::Named(NamedKey::Delete) => ("delete", None),
        Key::Named(NamedKey::Enter) => ("enter", None),
        Key::Named(NamedKey::Escape) => ("escape", None),
        _ => return EventPropagation::Continue,
    };
    let modifiers = event.modifiers;
    let Some(key) = keyboard(name, text, modifiers.contains(Modifiers::SHIFT),
        modifiers.intersects(Modifiers::CONTROL | Modifiers::META),
        modifiers.intersects(Modifiers::ALT | Modifiers::ALTGR)) else { return EventPropagation::Continue; };
    if history_title{
        let Some(token)=model.with(Model::history_title_token)else{return EventPropagation::Continue;};
        let mut handled=false;
        match key{
            EditorKey::Copy|EditorKey::Cut=>if let Some(text)=model.with(|m|m.history_title_selected_text(token)){
                if Clipboard::set_contents(text).is_ok(){
                    if key==EditorKey::Cut{model.update(|m|handled=m.history_title_key(token,EditorKey::Cut));}else{handled=true;}
                }
            },
            EditorKey::PasteRequest=>if let Ok(text)=Clipboard::get_contents(){model.update(|m|handled=m.history_title_key(token,EditorKey::Paste(&text)));},
            _=>model.update(|m|handled=m.history_title_key(token,key)),
        }
        return if handled{EventPropagation::Stop}else{EventPropagation::Continue};
    }
    if composer {
        let Some(token)=model.with(Model::composer_token) else { return EventPropagation::Continue; };
        let mut handled=false;
        match key {
            EditorKey::Copy|EditorKey::Cut => {
                if let Some(text)=model.with(|m|m.compose_selected_text(token)) {
                    if Clipboard::set_contents(text).is_ok() {
                        if key==EditorKey::Cut { model.update(|m|handled=m.compose_key(token,EditorKey::Cut)); }
                        else { handled=true; }
                    }
                }
            }
            EditorKey::PasteRequest => {
                if let Ok(text)=Clipboard::get_contents() { model.update(|m|handled=m.compose_key(token,EditorKey::Paste(&text))); }
            }
            _ => model.update(|m|handled=m.compose_key(token,key)),
        }
        return if handled { EventPropagation::Stop } else { EventPropagation::Continue };
    }
    if let Some(token)=model.with(Model::audit_token){
        let mut handled=false;
        match key{
            EditorKey::PasteRequest=>if let Ok(text)=Clipboard::get_contents(){model.update(|m|handled=m.audit_key(token,EditorKey::Paste(&text)));},
            _=>model.update(|m|handled=m.audit_key(token,key)),
        }
        return if handled{EventPropagation::Stop}else{EventPropagation::Continue};
    }
    if let Some(token)=model.with(Model::library_token) {
        if key==EditorKey::Escape{
            if let Some(action)=model.with(|m|m.library_escape_action(token)){
                ui.dispatch(action);return EventPropagation::Stop;
            }
        }
        if key==EditorKey::Enter {
            if let Some(action)=model.with(|m|m.library_enter_action(token)){ui.dispatch(action);return EventPropagation::Stop;}
            return EventPropagation::Continue;
        }
        let mut handled=false;
        match key {
            EditorKey::PasteRequest=>if let Ok(text)=Clipboard::get_contents(){model.update(|m|handled=m.library_key(token,EditorKey::Paste(&text)));},
            _=>model.update(|m|handled=m.library_key(token,key)),
        }
        return if handled {EventPropagation::Stop}else{EventPropagation::Continue};
    }
    if let Some(token)=model.with(Model::workspace_draft_token){
        let mut handled=false;
        match key{
            EditorKey::Copy|EditorKey::Cut=>{
                if let Some(text)=model.with(|m|m.workspace_draft_selection(token)){
                    if Clipboard::set_contents(text).is_ok(){
                        if key==EditorKey::Cut{model.update(|m|handled=m.workspace_draft_key(token,EditorKey::Cut));}else{handled=true;}
                    }
                }
            }
            EditorKey::PasteRequest=>if let Ok(text)=Clipboard::get_contents(){model.update(|m|handled=m.workspace_draft_key(token,EditorKey::Paste(&text)));},
            _=>model.update(|m|handled=m.workspace_draft_key(token,key)),
        }
        if handled{ui.pump_workspace();return EventPropagation::Stop;}
        return EventPropagation::Continue;
    }
    if let Some(token)=model.with(Model::explorer_token){
        let mut handled=false;
        match key{
            EditorKey::PasteRequest=>if let Ok(text)=Clipboard::get_contents(){model.update(|m|handled=m.explorer_key(token,EditorKey::Paste(&text)));},
            _=>model.update(|m|handled=m.explorer_key(token,key)),
        }
        if handled{ui.pump();return EventPropagation::Stop;}
        return EventPropagation::Continue;
    }
    if let Some(token)=model.with(Model::studio_token) {
        let mut handled=false;
        match key {
            EditorKey::Copy|EditorKey::Cut=>{
                if let Some(text)=model.with(|m|m.studio_selected_text(token)) {
                    if Clipboard::set_contents(text).is_ok() {
                        if key==EditorKey::Cut {model.update(|m|handled=m.studio_key(token,EditorKey::Cut));}
                        else {handled=true;}
                    }
                }
            }
            EditorKey::PasteRequest=>{
                if let Ok(text)=Clipboard::get_contents() {model.update(|m|handled=m.studio_key(token,EditorKey::Paste(&text)));}
            }
            _=>model.update(|m|handled=m.studio_key(token,key)),
        }
        return if handled {EventPropagation::Stop}else{EventPropagation::Continue};
    }
    if let Some(token) = model.with(|m| m.transcript_token()) {
        let mut handled = false;
        match key {
            EditorKey::PasteRequest => {
                if let Ok(text) = Clipboard::get_contents() {
                    model.update(|m| handled = m.chat_key(token,EditorKey::Paste(&text)));
                }
            }
            _ => model.update(|m| handled = m.chat_key(token,key)),
        }
        if handled { ui.pump(); return EventPropagation::Stop; }
        return EventPropagation::Continue;
    }
    if let Some(token) = model.with(|m| m.terminal_token()) {
        let mut handled = false;
        match key {
            EditorKey::PasteRequest => {
                if let Ok(text) = Clipboard::get_contents() {
                    model.update(|m| handled = m.terminal_key(token,EditorKey::Paste(&text)));
                }
            }
            _ => model.update(|m| handled = m.terminal_key(token,key)),
        }
        if handled { ui.pump(); return EventPropagation::Stop; }
        return EventPropagation::Continue;
    }
    let Some(token) = model.with(|m| m.source_token()) else { return EventPropagation::Continue; };
    let handled = match key {
        EditorKey::Copy | EditorKey::Cut => {
            if let Some(text) = model.with(|m| m.selected_text(token)) {
                if Clipboard::set_contents(text).is_err() { false }
                else if key == EditorKey::Cut {
                    let mut handled = false;
                    model.update(|m| handled = m.keyboard_input(token, EditorKey::Cut));
                    handled
                } else { true }
            } else { false }
        }
        EditorKey::PasteRequest => {
            let mut handled = false;
            if let Ok(text) = Clipboard::get_contents() {
                model.update(|m| handled = m.keyboard_input(token, EditorKey::Paste(&text)));
            }
            handled
        }
        _ => {
            let mut handled = false;
            model.update(|m| handled = m.keyboard_input(token, key));
            handled
        }
    };
    if handled { ui.pump(); ui.ime_start(); EventPropagation::Stop } else { EventPropagation::Continue }
}

fn shell(mut model: Model, window_id: WindowId) -> impl IntoView {
    model.enable_background_reads();
    let model = RwSignal::new(model);
    let ui = ReadUi { model, window_id, scope: Scope::current(), editor_focus: RwSignal::new(None), workspace_focus: RwSignal::new(None), navigation_focus: RwSignal::new(None), ime_token: RwSignal::new(None) };
    ui.pump();
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    {ui.pump_codex_runtime();ui.pump_claude_runtime();}
    let groups=dyn_stack(
        move ||model.with(Model::navigation_groups),|entry|*entry,
        move |(group,active)|optional_control(ControlSpec{id:group.id(),label:group.label(),action:(!active).then_some(Action::Select(group.landing())),selected:active},ui),
    ).style(move |s|{let s=s.row_gap(SPACE_SMALL as f64).column_gap(SPACE_SMALL as f64);if model.with(Model::layout_plan).top_navigation{s.flex_row().flex_wrap(FlexWrap::Wrap)}else{s.flex_col()}});
    let destinations=dyn_stack(
        move ||model.with(Model::navigation_panels),|entry|*entry,
        move |(panel,active)|button(label(move ||model.with(|m|ControlState::new(!active,active).caption(m.locale().panel(panel)))))
            .keyboard_navigable().disabled(move ||active).action(move ||{if !active{ui.dispatch(Action::Select(panel));}})
            .style(move |s|model.with(|m|control_surface(s,m.palette(),ControlState::new(!active,active)))),
    ).style(move |s|{let s=s.row_gap(SPACE_SMALL as f64).column_gap(SPACE_SMALL as f64);if model.with(Model::layout_plan).top_navigation{s.flex_row().flex_wrap(FlexWrap::Wrap)}else{s.flex_col()}});
    let nav=v_stack((
        control(Text::NavQuick,Action::OpenNavigation,ui),
        groups,destinations,
    )).style(move |s|{
        let plan=model.with(Model::layout_plan);
        let s=s.padding(SPACE as f64).row_gap(SPACE_SMALL as f64).flex_shrink(0.).flex_col();
        if plan.top_navigation{s.width_full()}else{s.width(f64::from(plan.nav_width))}
    });
    let toolbar=h_stack((
        control(Text::Refresh,Action::Refresh,ui),
        h_stack((control(Text::Previous,Action::Previous,ui),control(Text::Next,Action::Next,ui)))
            .style(move |s|if model.with(|m|has_page_controls(m.display().panel)){s.column_gap(SPACE_SMALL as f64)}else{s.hide()}),
        control(Text::LargeFixture,Action::OpenLargeSource,ui)
            .style(move |s|if model.with(|m|has_large_fixture_control(m.display().panel)){s}else{s.hide()}),
    )).style(|s|s.flex_wrap(FlexWrap::Wrap).column_gap(SPACE_SMALL as f64).row_gap(SPACE_SMALL as f64));
    let explorer_toolbar=v_stack((
        v_stack((
            label(move ||model.with(|m|m.text(Text::ExplorerSearchHint))),
            label(move ||model.with(|m|format!("{}│",m.explorer_draft()))),
        )).keyboard_navigable().on_event(EventListener::KeyDown,move |event|editor_event(event,ui,false))
            .style(move |s|{let p=model.with(Model::palette);s.padding(SPACE_SMALL as f64).background(color(p.control)).border(1.).border_color(color(p.border))}),
        dyn_stack(move ||model.with(Model::explorer_controls),|spec|*spec,move |spec|optional_control(spec,ui))
            .style(|s|s.flex_row().flex_wrap(FlexWrap::Wrap).column_gap(SPACE_SMALL as f64)),
        label(move ||model.with(Model::explorer_status)),
    )).style(move |s|if model.with(|m|m.display().panel==Panel::Explorer && !m.workspace_active()){s.row_gap(SPACE_SMALL as f64)}else{s.hide()});
    let tabs = dyn_stack(
        move || model.with(|m| if m.display().panel == Panel::Source { m.tabs() } else { Vec::new() }),
        |tab| tab.clone(),
        move |tab| {
            let id = tab.id;
            let name = format!("{}{}{}", if tab.active { "• " } else { "" }, tab.name, if tab.dirty { " *" } else { "" });
            h_stack((
                button(name).action(move || ui.dispatch(Action::SelectTab(id)))
                    .style(move |s| { let p = model.with(|m| m.palette()); s.background(color(if tab.active { p.selected } else { p.control })).color(color(p.text)).border_color(color(p.border)) }),
                button(label(move || model.with(|m| m.text(Text::CloseTab)))).action(move || ui.dispatch(Action::CloseTab(id)))
                    .style(move |s| { let p = model.with(|m| m.palette()); s.background(color(p.control)).color(color(p.text)).border_color(color(p.border)) }),
            )).style(|s| s.column_gap(SPACE_SMALL as f64))
        },
    ).style(|s| s.flex_row().flex_wrap(FlexWrap::Wrap));
    let tab_batch=dyn_stack(move ||model.with(Model::tab_controls),|spec|*spec,move |spec|optional_control(spec,ui))
        .style(|s|s.flex_row().flex_wrap(FlexWrap::Wrap).column_gap(SPACE_SMALL as f64).row_gap(SPACE_SMALL as f64));
    let edit_toolbar=dyn_stack(move ||model.with(Model::editor_controls),|spec|*spec,move |spec|optional_control(spec,ui))
        .style(|s|s.flex_row().flex_wrap(FlexWrap::Wrap).column_gap(SPACE_SMALL as f64).row_gap(SPACE_SMALL as f64));
    fn search_button(name: Text, action: fn(&Model) -> Option<Action>, ui: ReadUi) -> impl IntoView {
        let model = ui.model;
        button(label(move || model.with(|m| m.text(name)))).action(move || {
            if let Some(action) = model.with(action) { ui.dispatch(action); }
        }).disabled(move || model.with(|m| action(m).is_none())).style(move |s| {
            let p = model.with(|m| m.palette());
            s.background(color(p.control)).color(color(p.text)).border_color(color(p.border))
                .border_radius(CONTROL_RADIUS as f64).padding(SPACE_SMALL as f64).disabled(|s| s.color(color(p.disabled)))
        })
    }
    let keyboard_editor = v_stack((
        label(move || model.with(|m| m.text(Text::KeyboardEditor))),
        label(move || model.with(|m| m.input_status())),
        label(move || model.with(|m| m.text(Text::KeyboardHint))),
    )).keyboard_navigable()
        .on_event(EventListener::KeyDown, move |event| editor_event(event, ui, false))
        .on_event(EventListener::FocusGained, move |_| { ui.ime_start(); EventPropagation::Continue })
        .on_event(EventListener::FocusLost, move |_| { ui.ime_stop(); EventPropagation::Continue })
        .on_event(EventListener::ImeDisabled, move |_| { ui.ime_stop(); EventPropagation::Continue })
        .on_event(EventListener::ImePreedit, move |event| ui.ime_event(event))
        .on_event(EventListener::ImeCommit, move |event| ui.ime_event(event))
        .style(move |s| {
            let p = model.with(|m| m.palette());
            if model.with(|m| m.source_token().is_some()) {
                s.padding(SPACE as f64).row_gap(SPACE_SMALL as f64).background(color(p.control))
                    .border_radius(CONTROL_RADIUS as f64).border(1.).border_color(color(p.border))
            } else { s.hide() }
        });
    ui.editor_focus.update(|id| *id = Some(keyboard_editor.id()));
    let find_toolbar=v_stack((
        dyn_stack(move ||model.with(Model::editor_search_controls),|spec|*spec,move |spec|optional_control(spec,ui))
            .style(|s|s.flex_row().flex_wrap(FlexWrap::Wrap).column_gap(SPACE_SMALL as f64).row_gap(SPACE_SMALL as f64)),
        dyn_stack(move ||model.with(|m|if m.display().panel==Panel::Source{m.review_copy_controls()}else{Vec::new()}),
            |spec|*spec,move |spec|review_copy_control(spec,ui))
            .style(|s|s.flex_row().flex_wrap(FlexWrap::Wrap).column_gap(CONTROL_GAP as f64)),
        label(move ||model.with(|m|m.search_status_for(m.locale()))),
    )).style(move |s|if model.with(|m|m.source_token().is_some()){s.row_gap(SPACE_SMALL as f64)}else{s.hide()});
    let split_toolbar=dyn_stack(move ||model.with(Model::editor_split_controls),|spec|*spec,move |spec|optional_control(spec,ui))
        .style(|s|s.flex_row().flex_wrap(FlexWrap::Wrap).column_gap(SPACE_SMALL as f64).row_gap(SPACE_SMALL as f64));
    let copy_terminal=dyn_stack(
        move ||model.with(|m|if m.display().panel==Panel::Terminal{m.review_copy_controls()}else{Vec::new()}),
        |spec|*spec,move |spec|review_copy_control(spec,ui),
    ).style(|s|s.flex_row().flex_wrap(FlexWrap::Wrap).column_gap(CONTROL_GAP as f64));
    let terminal_search = v_stack((
        label(move || model.with(|m| m.text(m.terminal_input_hint()))),
        label(move || model.with(|m| format!("{}│",m.terminal_draft()))),
    )).keyboard_navigable().on_event(EventListener::KeyDown,move |event| editor_event(event,ui,false))
        .style(move |s| {
            let p = model.with(|m| m.palette());
            if model.with(|m| m.terminal_token().is_some()) { s.padding(SPACE_SMALL as f64).background(color(p.control)).border(1.).border_color(color(p.border)) }
            else { s.hide() }
        });
    let terminal_toolbar=v_stack((
        dyn_stack(move ||model.with(Model::terminal_controls),|spec|*spec,move |spec|optional_control(spec,ui))
            .style(|s|s.flex_row().flex_wrap(FlexWrap::Wrap).column_gap(CONTROL_GAP as f64).row_gap(CONTROL_GAP as f64)),
        copy_terminal,terminal_search,
        label(move ||model.with(Model::terminal_status)),
        label(move ||model.with(Model::terminal_search_status)),
    )).style(move |s|if model.with(|m|m.display().panel==Panel::Terminal){s.row_gap(SPACE_SMALL as f64)}else{s.hide()});
    let copy_diff=dyn_stack(
        move ||model.with(|m|if m.display().panel==Panel::Changes{m.review_copy_controls()}else{Vec::new()}),
        |spec|*spec,move |spec|review_copy_control(spec,ui),
    );
    let diff_toolbar=v_stack((
        dyn_stack(move ||model.with(Model::diff_controls),|spec|*spec,move |spec|optional_control(spec,ui))
            .style(|s|s.flex_row().flex_wrap(FlexWrap::Wrap).column_gap(CONTROL_GAP as f64).row_gap(CONTROL_GAP as f64)),
        copy_diff,
        label(move ||model.with(Model::diff_file_status)),
        label(move ||model.with(Model::diff_hunk_status)),
        label(move ||model.with(Model::diff_status)),
    )).style(move |s|if model.with(|m|m.display().panel==Panel::Changes && !m.git_capture_active()){s.row_gap(SPACE_SMALL as f64)}else{s.hide()});
    let chat_search = v_stack((
        label(move || model.with(Model::chat_search_hint)),
        label(move || model.with(|m| format!("{}│",m.chat_draft()))),
    )).keyboard_navigable().on_event(EventListener::KeyDown,move |event| editor_event(event,ui,false))
        .style(move |s| {
            let p = model.with(|m| m.palette());
            if model.with(|m| m.transcript_token().is_some()) { s.padding(SPACE_SMALL as f64).background(color(p.control)).border(1.).border_color(color(p.border)) }
            else { s.hide() }
        });
    let chat_toolbar=v_stack((
        dyn_stack(move ||model.with(Model::chat_controls),|spec|*spec,move |spec|optional_control(spec,ui))
            .style(|s|s.flex_row().flex_wrap(FlexWrap::Wrap).column_gap(CONTROL_GAP as f64).row_gap(CONTROL_GAP as f64)),
        dyn_stack(move ||model.with(|m|if m.display().panel==Panel::Chat{m.review_copy_controls()}else{Vec::new()}),
            |spec|*spec,move |spec|review_copy_control(spec,ui)),
        label(move ||model.with(Model::chat_status)),
        label(move ||model.with(Model::chat_selection_status)),
        chat_search,label(move ||model.with(Model::chat_review_status)),
    )).style(move |s|if model.with(|m|m.display().panel==Panel::Chat){s.row_gap(SPACE_SMALL as f64)}else{s.hide()});
    let compose_controls=dyn_stack(
        move || model.with(|m| [ComposeCommand::Undo,ComposeCommand::Redo,ComposeCommand::Prepare,ComposeCommand::BackToDraft,
            ComposeCommand::RequestClear,ComposeCommand::ConfirmClear,ComposeCommand::CancelClear].into_iter()
            .filter_map(|command|m.compose_action(command).map(|action|(command,action))).collect::<Vec<_>>()),
        |entry| *entry,
        move |(command,action)| {
            let name=match command {
                ComposeCommand::Undo=>Text::Undo,ComposeCommand::Redo=>Text::Redo,ComposeCommand::Prepare=>Text::ComposePrepare,
                ComposeCommand::BackToDraft=>Text::ComposeBack,ComposeCommand::RequestClear=>Text::ComposeClear,
                ComposeCommand::ConfirmClear=>Text::ComposeConfirm,_=>Text::ComposeCancel,
            };
            control(name,action,ui)
        },
    ).style(|s|s.flex_row().flex_wrap(FlexWrap::Wrap).column_gap(SPACE_SMALL as f64));
    let compose_routes=dyn_stack(
        move || model.with(|m| [Route::Unselected,Route::Local,Route::Codex,Route::Claude].into_iter()
            .map(|route|(route,m.compose_route()==route,m.compose_action(ComposeCommand::Route(route)))).collect::<Vec<_>>()),
        |entry|*entry,
        move |(route,selected,action)| button(label(move ||model.with(|m|format!("{}{}",if selected {"✓ "} else {""},m.text(route.label())))))
            .keyboard_navigable().disabled(move ||action.is_none()).action(move || { if let Some(action)=action { ui.dispatch(action); } })
            .style(move |s| { let p=model.with(|m|m.palette()); s.background(color(if selected {p.selected} else {p.control})).color(color(p.text)) }),
    ).style(|s|s.flex_row().flex_wrap(FlexWrap::Wrap).column_gap(SPACE_SMALL as f64));
    let compose_refs=dyn_stack(
        move || model.with(|m|ContextRef::ALL.into_iter().map(|item|(item,m.compose_has_context(item),m.compose_action(ComposeCommand::ToggleContext(item)))).collect::<Vec<_>>()),
        |entry|*entry,
        move |(item,selected,action)| button(label(move ||model.with(|m|format!("{}{}",if selected {"✓ "} else {""},m.text(item.label())))))
            .keyboard_navigable().disabled(move ||action.is_none()).action(move || { if let Some(action)=action { ui.dispatch(action); } })
            .style(move |s| { let p=model.with(|m|m.palette()); s.background(color(if selected {p.selected} else {p.control})).color(color(p.text)) }),
    ).style(|s|s.flex_row().flex_wrap(FlexWrap::Wrap).column_gap(SPACE_SMALL as f64));
    let composer=v_stack((
        label(move ||model.with(|m|m.text(Text::ComposeTitle))),
        v_stack((
            label(move ||model.with(Model::compose_excerpt)).style(|s|s.width_full().min_width(0.).text_clip()),
            label(move ||model.with(|m|m.text(Text::ComposeHint))),
        )).keyboard_navigable().on_event(EventListener::KeyDown,move |event|editor_event(event,ui,true))
            .style(move |s|{let p=model.with(|m|m.palette());s.padding(SPACE_SMALL as f64).background(color(p.control)).border(1.).border_color(color(p.border))}),
        label(move ||model.with(|m|m.text(Text::ComposeRoute))),compose_routes,
        label(move ||model.with(|m|m.text(Text::ComposeContext))),compose_refs,
        compose_controls,h_stack((search_button(Text::StudioEditToolset,Model::open_toolset_action,ui),label(move ||model.with(Model::toolset_status))))
            .style(|s|s.flex_wrap(FlexWrap::Wrap).column_gap(SPACE_SMALL as f64)),
        h_stack((search_button(Text::ContextOpen,Model::open_context_action,ui),label(move ||model.with(Model::context_summary)),search_button(Text::VisualOpen,Model::open_visual_action,ui)))
            .style(|s|s.flex_wrap(FlexWrap::Wrap).column_gap(SPACE_SMALL as f64)),label(move ||model.with(Model::compose_status)),
    )).style(move |s| {
        if model.with(|m|m.composer_token().is_some()) {
            let p=model.with(|m|m.palette());s.flex_shrink(0.).min_width(0.).padding(SPACE as f64).row_gap(SPACE_SMALL as f64).border(1.).border_color(color(p.border))
        } else { s.hide() }
    });
    let settings_sections=dyn_stack(move ||model.with(Model::settings_sections),|spec|*spec,
        move |spec|optional_control(spec,ui)).style(|s|s.flex_row().flex_wrap(FlexWrap::Wrap).column_gap(SPACE_SMALL as f64));
    let settings_options=dyn_stack(move ||model.with(Model::settings_controls),|spec|*spec,
        move |spec|optional_control(spec,ui)).style(|s|s.flex_row().flex_wrap(FlexWrap::Wrap).column_gap(SPACE_SMALL as f64));
    let settings_toolbar=v_stack((settings_sections,settings_options)).style(move |s|
        if model.with(|m|m.display().panel==Panel::Settings) { s.row_gap(SPACE_SMALL as f64) } else { s.hide() });
    let skill_editor=v_stack((
        label(move ||model.with(Model::studio_excerpt)).style(|s|s.width_full().min_width(0.).text_clip()),
        label(move ||model.with(|m|m.text(Text::ComposeHint))),
    )).keyboard_navigable().on_event(EventListener::KeyDown,move |event|editor_event(event,ui,false))
        .style(move |s|if model.with(|m|m.studio_token().is_some()) {
            let p=model.with(|m|m.palette());s.padding(SPACE_SMALL as f64).background(color(p.control)).border(1.).border_color(color(p.border))
        }else{s.hide()});
    let skill_copy=button(label(move ||model.with(|m|m.text(Text::StudioCopy))))
        .keyboard_navigable().disabled(move ||model.with(|m|m.studio_token().and_then(|token|m.studio_portable(token)).is_none()))
        .action(move ||{if let Some(text)=model.with(|m|m.studio_token().and_then(|token|m.studio_portable(token))) {let _=Clipboard::set_contents(text);}})
        .style(move |s|if model.with(|m|m.studio_token().is_some()){s}else{s.hide()});
    let studio_toolbar=v_stack((skill_editor,skill_copy)).style(move |s|
        if model.with(|m|m.display().panel==Panel::Studio){s.row_gap(SPACE_SMALL as f64)}else{s.hide()});
    let audit_query=v_stack((label(move ||model.with(|m|m.text(Text::AuditSearch))),
        label(move ||model.with(|m|format!("{}│",m.audit_query())))))
        .keyboard_navigable().on_event(EventListener::KeyDown,move |event|editor_event(event,ui,false))
        .style(move |s|if model.with(|m|m.audit_token().is_some()){
            let p=model.with(|m|m.palette());s.padding(SPACE_SMALL as f64).background(color(p.control)).border(1.).border_color(color(p.border))
        }else{s.hide()});
    let audit_copy=button(label(move ||model.with(|m|m.text(Text::AuditCopy))))
        .keyboard_navigable().disabled(move ||model.with(|m|m.audit_copy_token().is_none()))
        .action(move ||{if let Some(text)=model.with(|m|m.audit_copy_token().and_then(|token|m.audit_export(token))){let _=Clipboard::set_contents(text);}});
    let audit_toolbar=v_stack((audit_query,audit_copy)).style(move |s|
        if model.with(|m|m.display().panel==Panel::Audit){s.row_gap(SPACE_SMALL as f64)}else{s.hide()});
    let library_query=v_stack((label(move ||model.with(|m|m.text(if m.library_navigation_active(){Text::NavSearchHint}else{Text::LibrarySearch}))),
        label(move ||model.with(|m|format!("{}│",m.library_query())))))
        .keyboard_navigable().on_event(EventListener::KeyDown,move |event|editor_event(event,ui,false))
        .style(move |s|if model.with(|m|m.library_token().is_some()){
            let p=model.with(|m|m.palette());s.padding(SPACE_SMALL as f64).background(color(p.control)).border(1.).border_color(color(p.border))
        }else{s.hide()});
    ui.navigation_focus.update(|id|*id=Some(library_query.id()));
    let library_toolbar=library_query;
    let panel_controls=dyn_stack(
        move ||model.with(Model::active_panel_controls),|spec|*spec,
        move |spec|optional_control(spec,ui),
    ).style(move |s|if model.with(Model::has_active_panel_controls){
        s.flex_row().flex_wrap(FlexWrap::Wrap).column_gap(CONTROL_GAP as f64).row_gap(CONTROL_GAP as f64)
    }else{s.hide()});
    let rows = dyn_stack(
        move || model.with(|m| if fixed_rows(m) || sized_width(m, false).is_some() { Vec::new() } else { m.presentation_display().rows.iter().cloned().map(|row| {let visual=m.visual_lines().get(row.index).cloned();{let pick=if row.chat.is_some(){m.chat_pick(row.index)}else{None};(row,m.chat_mode(),visual,m.transcript_token(),pick)}}).collect::<Vec<_>>() }),
        |entry| entry.clone(),
        move |(row, mode,visual,chat_token,chat_pick)| {
            if let Some(v)=visual {
                let view=match v.mark {
                    VisualMark::Node=>label(move ||v.label.clone()).style(move |s|{let p=model.with(|m|m.palette());s.padding(SPACE as f64).background(color(p.control)).border(1.).border_color(color(p.accent))}).into_any(),
                    VisualMark::Arrow=>label(move ||v.label.clone()).style(move |s|s.color(color(model.with(|m|m.palette().muted)))).into_any(),
                    VisualMark::Metric=>v_stack((label(move ||v.label.clone()),label(move ||v.value.clone()).style(|s|s.font_size(20.)))).into_any(),
                    VisualMark::Bar(percent)=>{
                        let title=v.label.clone();let value=v.value.clone();
                        v_stack((h_stack((label(move ||title.clone()),label(move ||value.clone()))).style(|s|s.column_gap(SPACE as f64)),
                            h_stack((label(||"").style(move |s|s.flex_basis(0.).flex_grow(f32::from(percent)).height(10.).background(color(model.with(|m|m.palette().accent)))),
                                label(||"").style(move |s|s.flex_basis(0.).flex_grow(f32::from(100-percent)).height(10.).background(color(model.with(|m|m.palette().control)))))).style(|s|s.width_full())
                        )).style(|s|s.width_full().row_gap(SPACE_SMALL as f64)).into_any()
                    }
                    VisualMark::Table=>h_stack((label(move ||v.label.clone()).style(|s|s.flex_basis(0.).flex_grow(1.)),label(move ||v.value.clone()).style(|s|s.flex_basis(0.).flex_grow(1.)))).style(|s|s.width_full()).into_any(),
                    VisualMark::Radio(selected)|VisualMark::Option(selected)=>{
                        let text=v.text();
                        if let Some(action)=row.action {
                            button(label(move ||text.clone())).keyboard_navigable().action(move ||ui.dispatch(action)).style(move |s|{let p=model.with(|m|m.palette());s.background(color(if selected{p.selected}else{p.control})).color(color(p.text))}).into_any()
                        }else{label(move ||text.clone()).into_any()}
                    }
                    VisualMark::Plain=>label(move ||v.text()).into_any(),
                };
                return v_stack((view,)).style(|s|s.padding(SPACE as f64).width_full()).into_any();
            }
            if let Some(pair) = row.diff_pair {
                let index=row.index;
                h_stack((diff_cell(pair.old, model), diff_cell(pair.new, model))).style(move |s|{
                    let p=model.with(Model::palette);
                    let focused=model.with(|m|m.diff_focus_row().and_then(|i|m.presentation_display().rows.get(i)).is_some_and(|r|r.index==index));
                    s.width_full().min_width(0.).border(1.).border_color(color(if focused{p.accent}else{p.border}))
                }).into_any()
            } else if let Some(code) = row.code {
                code_line(code, row.fold_action, row.action, ui, false).into_any()
            } else if let Some(action) = row.action.filter(|_| row.terminal.is_none()) {
                button(row.text).keyboard_navigable().action(move || {
                    ui.dispatch(action);
                }).style(move |s| { let p = model.with(|m| m.palette()); s.padding(SPACE as f64).background(color(p.surface)).color(color(p.text)).border_color(color(p.border)) }).into_any()
            } else if let Some(message) = row.chat {
                chat_message(message, row.index, mode, ui,chat_token,chat_pick).into_any()
            } else if let Some(spans) = row.terminal {
                terminal_spans(spans,row.action,ui,false).into_any()
            } else {
                let kind = row.diff.map(|d| d.kind);
                let index = row.index;
                label(move || row.text.clone()).style(move |s| {
                    let p = model.with(|m| m.palette());
                    let (bg, fg) = match kind {
                        Some(DiffKind::Added) => (p.added_bg, p.added),
                        Some(DiffKind::Removed) => (p.removed_bg, p.removed),
                        Some(DiffKind::Hunk | DiffKind::Header | DiffKind::Marker) => (p.control, p.muted),
                        _ => (p.surface, p.text),
                    };
                    let focused = model.with(|m| m.diff_focus_row().and_then(|i| m.presentation_display().rows.get(i)).is_some_and(|r| r.index == index));
                    let s = s.padding(SPACE as f64).background(color(bg)).color(color(fg));
                    if focused { s.border(1.).border_color(color(p.accent)) } else { s }
                }).into_any()
            }
        },
    ).style(|s| s.flex_col().width_full());
    let fixed = virtual_stack(
        VirtualDirection::Vertical,
        VirtualItemSize::Fixed(Box::new(|| f64::from(FLAT_ROW_HEIGHT))),
        move || model.with(|m| VirtualRows { rows: if fixed_rows(m) { Arc::clone(&m.presentation_display().rows) } else { Arc::new(Vec::new()) } }),
        |row| row.clone(),
        move |row| {
            let kind = row.diff.map(|d| d.kind);
            let index = row.index;
            let terminal = row.terminal;
            let text = row.text;
            let action = row.action;
            let spans = terminal.unwrap_or_default();
            if action.is_some() && spans.is_empty() {
                button(text).keyboard_navigable().action(move || { if let Some(action) = action { ui.dispatch(action); } })
                    .style(move |s| {
                        let p = model.with(|m| m.palette());
                        s.height(f64::from(FLAT_ROW_HEIGHT)).min_height(f64::from(FLAT_ROW_HEIGHT)).max_height(f64::from(FLAT_ROW_HEIGHT)).padding(SPACE_SMALL as f64)
                            .background(color(p.surface)).color(color(p.text))
                    }).into_any()
            } else if !spans.is_empty() {
                terminal_spans(spans,action,ui,true).into_any()
            } else {
                label(move || text.clone()).style(move |s| {
                    let p = model.with(|m| m.palette());
                    let (bg, fg) = match kind {
                        Some(DiffKind::Added) => (p.added_bg, p.added),
                        Some(DiffKind::Removed) => (p.removed_bg, p.removed),
                        Some(DiffKind::Header | DiffKind::Hunk | DiffKind::Marker) => (p.control, p.muted),
                        _ => (p.surface, p.text),
                    };
                    let focused = model.with(|m| m.diff_focus_row().and_then(|i| m.presentation_display().rows.get(i)).is_some_and(|r| r.index == index));
                    let s = s.height(f64::from(FLAT_ROW_HEIGHT)).min_height(f64::from(FLAT_ROW_HEIGHT)).max_height(f64::from(FLAT_ROW_HEIGHT)).padding(SPACE_SMALL as f64)
                        .background(color(bg)).color(color(fg));
                    if focused { s.border(1.).border_color(color(p.accent)) } else { s }
                }).into_any()
            }
        },
    ).style(move |s| {
        if model.with(fixed_rows) {
            s.flex_col().width_full().min_width(model.with(fixed_width)).font_size(14.)
        } else { s.hide() }
    });
    let secondary_rows = dyn_stack(
        move || model.with(|m| if sized_width(m, true).is_some() { Vec::new() } else { m.split_display().map_or_else(Vec::new, |p| p.rows.as_ref().clone()) }),
        |row| row.clone(),
        move |row| {
            if let Some(code) = row.code {
                code_line(code, None, None, ui, false).into_any()
            } else {
                label(move || row.text.clone()).style(|s| s.padding(SPACE as f64)).into_any()
            }
        },
    ).style(|s| s.flex_col().width_full());
    let secondary = v_stack((
        label(move || model.with(|m| m.split_display().map_or_else(String::new, |p| p.heading_for(m.locale())))),
        label(move || model.with(Model::secondary_caption)),
        h_stack((
            search_button(Text::Previous, |m| m.split_action(SplitCommand::Previous), ui),
            search_button(Text::Next, |m| m.split_action(SplitCommand::Next), ui),
            search_button(Text::WorkspaceUnpinDraft, |m| if m.workspace_active(){m.split_action(SplitCommand::Close)}else{None}, ui)
                .style(move |s|if model.with(Model::workspace_active){s}else{s.hide()}),
        )).style(|s| s.column_gap(SPACE_SMALL as f64)),
        label(move || model.with(|m| m.split_display().map_or_else(String::new, |p| p.status_for(m.locale())))),
        scroll(v_stack((sized_stack(ui, true), secondary_rows)).style(|s| s.width_full().row_gap(0.)))
            .scroll_to(landing_target(model, true)).scroll_style(|s| s.shrink_to_fit())
            .style(|s| s.flex_grow(1.).min_height(0.).width_full()),
    )).style(move |s| {
        let plan = model.with(Model::layout_plan);
        let s = s.flex_basis(0.).flex_grow(f32::from(100-plan.primary_share)).min_width(0.).min_height(0.).padding(SPACE as f64);
        if plan.split_axis.is_none() { s.hide() } else { s }
    });
    let diff_headings = h_stack((
        label(move || model.with(|m| m.text(Text::DiffBefore))).style(|s| s.flex_basis(0.).flex_grow(1.)),
        label(move || model.with(|m| m.text(Text::DiffAfter))).style(|s| s.flex_basis(0.).flex_grow(1.)),
    )).style(move |s| if model.with(|m| m.display().panel == Panel::Changes && !m.git_capture_active() && m.diff_mode() == DiffMode::SideBySide
        && !m.display().loading && m.display().error.is_none()) { s.width_full() } else { s.hide() });
    let primary = v_stack((
        label(move || model.with(|m| m.presentation_display().status_for(m.locale()))),
        diff_headings,
        scroll(v_stack((fixed, sized_stack(ui, false), rows)).style(|s| s.width_full().flex_col().row_gap(0.)))
            .scroll_to(landing_target(model, false)).scroll_style(|s| s.shrink_to_fit())
            .style(|s| s.flex_grow(1.).min_height(0.).width_full()),
    )).style(move |s| s.flex_basis(0.).flex_grow(f32::from(model.with(|m| m.layout_plan().primary_share))).min_width(0.).min_height(0.));
    let panes = h_stack((primary, secondary)).style(move |s| {
        let s = s.flex_grow(1.).min_width(0.).min_height(0.).width_full().row_gap(SPACE as f64).column_gap(SPACE as f64);
        if model.with(|m| m.layout_plan().split_axis) == Some(SplitAxis::Stacked) { s.flex_col() }
        else { s.flex_row() }
    });
    let diagnostic = dyn_stack(
        move || model.with(Model::diagnostic_lines),
        |line| line.clone(),
        |line| label(move || line.clone()),
    ).style(move |s| if model.with(Model::diagnostic_visible) {
        s.row_gap(SPACE_SMALL as f64)
    } else { s.hide() });
    let history_title=v_stack((
        label(move ||model.with(|m|m.text(Text::HistoryTitleInput))),
        label(move ||model.with(Model::history_title_excerpt)).style(|s|s.width_full().min_width(0.).text_clip()),
        label(move ||model.with(Model::history_title_status)),
    )).keyboard_navigable().on_event(EventListener::KeyDown,move |event|editor_event_inner(event,ui,false,true))
        .style(move |s|if model.with(Model::history_title_visible){
            let p=model.with(Model::palette);s.padding(SPACE_SMALL as f64).background(color(p.control)).border(1.).border_color(color(p.border))
        }else{s.hide()});
    let history_tabs=dyn_stack(move ||model.with(Model::history_tabs),|tab|tab.clone(),move |tab|{
        let action=tab.select;
        let active=tab.active;
        button(tab.caption()).keyboard_navigable().disabled(move ||action.is_none())
            .action(move ||if let Some(action)=action{ui.dispatch(action);})
            .style(move |s|model.with(|m|control_surface(s,m.palette(),ControlState::new(action.is_some(),active))))
    }).style(|s|s.flex_row().flex_wrap(FlexWrap::Wrap).column_gap(SPACE_SMALL as f64).row_gap(SPACE_SMALL as f64));
    let diagnostic_controls = dyn_stack(
        move || model.with(Model::diagnostic_controls), |spec| *spec,
        move |spec| optional_control(spec, ui),
    ).style(|s| s.flex_row().flex_wrap(FlexWrap::Wrap).column_gap(SPACE_SMALL as f64));
    let git_controls = dyn_stack(
        move || model.with(Model::git_capture_controls), |spec| *spec,
        move |spec| optional_control(spec, ui),
    ).style(|s| s.flex_row().flex_wrap(FlexWrap::Wrap).column_gap(SPACE_SMALL as f64).row_gap(SPACE_SMALL as f64));
    let git_summary = dyn_stack(
        move || model.with(Model::git_capture_summary), |line| line.clone(),
        |line| label(move || line.clone()),
    ).style(|s| s.row_gap(SPACE_SMALL as f64));
    let workspace_controls = dyn_stack(
        move || model.with(Model::workspace_controls), |spec| *spec,
        move |spec| optional_control(spec, ui),
    ).style(|s| s.flex_row().flex_wrap(FlexWrap::Wrap).column_gap(SPACE_SMALL as f64).row_gap(SPACE_SMALL as f64));
    let workspace_draft_input = v_stack((
        label(move ||model.with(|m|m.text(m.workspace_draft_hint()))),
        label(move ||model.with(Model::workspace_draft_input)),
    )).keyboard_navigable().on_event(EventListener::KeyDown,move |event|editor_event(event,ui,false))
        .style(move |s|if model.with(Model::workspace_draft_token).is_some(){
            let p=model.with(Model::palette);s.padding(SPACE_SMALL as f64).background(color(p.control)).border(1.).border_color(color(p.border))
        }else{s.hide()});
    ui.workspace_focus.update(|id|*id=Some(workspace_draft_input.id()));
    let workspace_tabs=dyn_stack(move ||model.with(Model::workspace_tabs),|tab|tab.clone(),move |tab|{
        let title=format!("{}{}{}",if tab.pinned{"[P] "}else{""},tab.name,if tab.attention{" *"}else{""});
        h_stack((
            button(title).keyboard_navigable().disabled(move ||tab.select.is_none()).action(move ||if let Some(action)=tab.select{ui.dispatch(action);})
                .style(move |s|model.with(|m|control_surface(s,m.palette(),ControlState::new(tab.select.is_some(),tab.active)))),
            button(label(move ||model.with(|m|m.text(Text::WorkspacePinDraft)))).keyboard_navigable()
                .disabled(move ||tab.pin.is_none()).action(move ||if let Some(action)=tab.pin{ui.dispatch(action);})
                .style(move |s|if tab.pin.is_some(){model.with(|m|control_surface(s,m.palette(),ControlState::new(true,false)))}else{s.hide()}),
        )).style(|s|s.column_gap(SPACE_SMALL as f64))
    }).style(|s|s.flex_row().flex_wrap(FlexWrap::Wrap).column_gap(SPACE_SMALL as f64).row_gap(SPACE_SMALL as f64));
    let workspace_summary = dyn_stack(
        move || model.with(Model::workspace_summary), |line| line.clone(),
        |line| label(move || line.clone()),
    ).style(|s| s.row_gap(SPACE_SMALL as f64));
    let content = v_stack((
        label(move || model.with(|m| m.display().heading_for(m.locale()))).style(|s| s.font_size(20.)),
        history_tabs,
        history_title,
        diagnostic,
        diagnostic_controls,
        git_controls,
        git_summary,
        workspace_controls,
        workspace_tabs,
        workspace_summary,
        workspace_draft_input,
        toolbar.style(move |s| if model.with(|m| m.git_capture_active() || m.workspace_active()) { s.hide() } else { s }),
        explorer_toolbar,
        chat_toolbar,
        settings_toolbar,
        panel_controls,
        studio_toolbar,
        library_toolbar,
        audit_toolbar,
        tabs,
        tab_batch,
        edit_toolbar,
        keyboard_editor,
        find_toolbar,
        label(move || model.with(|m| m.editor_status_for(m.locale()))),
        label(move || model.with(|m| m.localized_notice())),
        split_toolbar,
        diff_toolbar,
        terminal_toolbar,
        panes,
        composer,
    )).style(move |s| {
        let p = model.with(|m| m.palette());
        s.flex_grow(1.).min_width(0.).min_height(0.).padding(PADDING as f64).row_gap(SPACE as f64).background(color(p.surface))
    });
    let details = v_stack((
        label(move || model.with(|m| m.text(Text::Context))),
        label(move || model.with(|m| m.locale().description(m.display().panel))),
        label(move || model.with(|m| format!("{}: {}", m.text(Text::Retained), m.presentation_display().rows.len()))),
        label(move || model.with(|m| m.text(Text::NotMeasured))),
        label(move || model.with(|m| m.text(Text::NoProduct))),
    )).style(move |s| {
        let width = model.with(|m| m.layout_plan().context_width);
        let s = s.width(f64::from(width)).flex_shrink(0.).padding(PADDING as f64).row_gap(SPACE as f64);
        if width == 0 { s.hide() } else { s }
    });
    let layout_tools = dyn_stack(
        move || model.with(|m| if m.layout_tools_visible() { LAYOUT_CONTROLS.to_vec() } else { Vec::new() }),
        |(id, _, _)| *id,
        move |(_, name, command)| control(name, Action::Layout(command), ui),
    ).style(|s| s.flex_row().flex_wrap(FlexWrap::Wrap).column_gap(SPACE_SMALL as f64).row_gap(SPACE_SMALL as f64));
    let layout_summary = label(move || model.with(Model::layout_status)).style(move |s| {
        if model.with(Model::layout_tools_visible) { s } else { s.hide() }
    });
    let body = h_stack((content, details)).style(|s| s.flex_grow(1.).min_width(0.).min_height(0.));
    let workspace = h_stack((nav, body)).style(move |s| {
        let s = s.flex_grow(1.).min_height(0.).width_full();
        if model.with(|m| m.layout_plan().top_navigation) { s.flex_col() } else { s.flex_row() }
    });
    let last_viewport = Rc::new(std::cell::Cell::new(None::<(u64,u64)>));
    v_stack((
        h_stack((
            label(move || model.with(|m| m.text(Text::FloemTitle))),
            control(Text::Light, Action::SetTheme(Theme::Light), ui),
            control(Text::Dark, Action::SetTheme(Theme::Dark), ui),
            control(Text::English, Action::SetLocale(Locale::En), ui),
            control(Text::Spanish, Action::SetLocale(Locale::Es), ui),
            control(Text::SaveSession, Action::SaveSession, ui),
            label(move || model.with(|m| m.session_status())),
            control(Text::LayoutTools, Action::Layout(LayoutCommand::ToggleTools), ui),
            control(Text::NewWindow, Action::NewWindow, ui),
            control(Text::CloseWindow, Action::RequestClose(CloseScope::Window), ui),
            label(move || model.with(Model::window_notice)),
        )).style(|s| s.padding(PADDING as f64).flex_wrap(FlexWrap::Wrap).column_gap(SPACE_SMALL as f64).row_gap(SPACE_SMALL as f64)),
        v_stack((
            label(move ||model.with(Model::notification_summary)),
            dyn_stack(move ||model.with(Model::notification_controls),|spec|*spec,
                move |spec|optional_control(spec,ui))
                .style(|s|s.flex_row().flex_wrap(FlexWrap::Wrap).column_gap(SPACE_SMALL as f64)),
            v_stack((
                label(move ||model.with(|m|m.text(Text::NoticeLocalOnly))),
                label(move ||model.with(|m|if m.notification_rows().is_empty(){m.text(Text::NoticeEmpty)}else{""})),
                dyn_stack(move ||model.with(Model::notification_rows),|row|row.clone(),
                    move |row|{
                        let severity=row.severity;let read=row.read;let spec=row.control;let text=row.text;
                        h_stack((
                            label(move ||text.clone()).style(move |s|s.color(color(model.with(|m|
                                if read{m.palette().muted}else{severity.foreground(m.palette())})))),
                            optional_control(spec,ui),
                        )).style(|s|s.flex_wrap(FlexWrap::Wrap).column_gap(SPACE_SMALL as f64))
                    }),
            )).style(move |s|if model.with(Model::notifications_visible){s}else{s.hide()}),
        )).style(|s|s.padding(SPACE_SMALL as f64).row_gap(SPACE_SMALL as f64)),
        label(move ||model.with(|m|m.text(Text::CloseSystemWarning))).style(|s|s.padding(SPACE_SMALL as f64)),
        v_stack((
            label(move ||model.with(Model::close_review_summary)),
            label(move ||model.with(|m|m.close_review_tabs().join(" · "))),
            dyn_stack(
                move ||model.with(Model::close_review_controls),|spec|*spec,
                move |spec|optional_control(spec,ui),
            ).style(|s|s.flex_row().flex_wrap(FlexWrap::Wrap).column_gap(SPACE_SMALL as f64)),
        )).style(move |s|if model.with(|m|m.close_review_scope().is_some()){s.padding(SPACE_SMALL as f64)}else{s.hide()}),
        layout_summary,
        layout_tools,
        workspace,
        label(move || model.with(|m| m.text(if m.display().panel == Panel::Terminal {
            Text::TerminalOnly
        } else { Text::Offline }))).style(|s| s.padding(SPACE as f64)),
    )).on_resize(move |rect| {
        let width = rect.width(); let height = rect.height();
        // Do not update the reactive model for repeated layout notifications.
        if width.is_finite() && height.is_finite() && width >= 1. && height >= 1. {
            let rounded = (width.round() as u64, height.round() as u64);
            if last_viewport.replace(Some(rounded)) != Some(rounded) {
                model.update(|m| { m.observe_viewport(width, height); });
            }
        }
    }).on_event(EventListener::KeyDown,move |event|{
        let Event::KeyDown(event)=event else{return EventPropagation::Continue;};
        let name=match &event.key.logical_key{
            Key::Character(name)=>name.as_str(),
            Key::Named(NamedKey::PageUp)=>"pageup",
            Key::Named(NamedKey::PageDown)=>"pagedown",
            _=>return EventPropagation::Continue,
        };
        let m=event.modifiers;
        let primary=m.intersects(Modifiers::CONTROL|Modifiers::META);
        let shift=m.contains(Modifiers::SHIFT);
        let alt=m.intersects(Modifiers::ALT|Modifiers::ALTGR);
        if quick_navigation_shortcut(name,primary,shift,alt){
            ui.dispatch(Action::OpenNavigation);return EventPropagation::Stop;
        }
        if let Some((forward,reorder))=tab_navigation_shortcut(name,primary,shift,alt){
            if model.with(|m|m.display().panel==Panel::Source){
                if let Some(action)=model.with(|m|m.tab_navigation_action(forward,reorder)){ui.dispatch(action);}
                return EventPropagation::Stop;
            }
        }
        EventPropagation::Continue
    }).on_event(EventListener::PointerDown, move |_| { ui.pointer_end(); EventPropagation::Continue })
        .on_event(EventListener::PointerUp, move |_| { ui.pointer_end(); EventPropagation::Continue })
        .on_event(EventListener::PointerLeave, move |_| { ui.pointer_end(); EventPropagation::Continue })
        .on_event(EventListener::WindowLostFocus, move |_| { ui.pointer_end(); ui.ime_stop(); EventPropagation::Continue })
        .style(move |s| {
        let p = model.with(|m| m.palette());
        s.width_full().height_full().background(color(p.canvas)).color(color(p.text))
    })
}

fn main() -> io::Result<()> {
    let model = model_from_args()?;
    let config = model.window_size().map(|s| floem::window::WindowConfig::default().size((f64::from(s.width), f64::from(s.height))));
    floem::Application::new().window(move |id| shell(model,id), config).run();
    Ok(())
}
