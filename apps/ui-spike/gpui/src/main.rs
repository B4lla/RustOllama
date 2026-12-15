//! Native GPUI candidate; optional manual diagnostics, no product session or resident service.
use ai_ui_spike_common::{VisualLine,VisualMark,Action, Key, keyboard, CodeLine, Block, BlockKind, ChatMode, ChatMessage, ChatScope, ChatCommand, Route, ContextRef, ComposeCommand, SettingsSection, SettingsCommand, InlineKind, Markdown, DiffKind, DiffJump, DiffMode, DiffCell, TerminalRecording, TerminalCommand, Display, EditCommand, FixtureQuery, Model, Panel, SplitAxis, SplitCommand, Locale, Theme, Text, Palette, SPACE_SMALL, SPACE, PADDING, CONTROL_RADIUS, model_from_args, PageLanding, Landing, PointerSelection, display_spans};
use gpui::{App, Application, Context, Window, WindowOptions, div, prelude::*, px, rgb, StyledText, HighlightStyle, FontStyle, FontWeight, FocusHandle, KeyDownEvent, MouseButton, ClipboardItem, ListState, ListAlignment, ListOffset, WeakEntity, ClickEvent, list, canvas, ElementInputHandler, EntityInputHandler, UTF16Selection, Bounds, Pixels, Point};
use std::{cell::Cell, io, rc::Rc, sync::Arc, ops::Range};
use ai_ui_spike_common::{SourceToken, InputMode, LayoutCommand, LAYOUT_CONTROLS, has_page_controls, has_large_fixture_control, quick_navigation_shortcut, ControlState, CONTROL_PADDING, CONTROL_BORDER, CONTROL_GAP};
use gpui::{relative, size, WindowBounds};
use ai_ui_spike_common::{CloseScope,CopySpec,ChatToken,ChatCodeToken,ControlSpec,CellAlign,InlineSpan,tab_navigation_shortcut};

struct PaneList {
    state: ListState,
    landing: PageLanding,
    diff_focus: Option<usize>,
    page: Option<(Panel, usize, Option<String>, Arc<Vec<ai_ui_spike_common::Row>>, ChatMode, Locale)>,
}
impl PaneList {
    fn new() -> Self { Self { state: ListState::new(0, ListAlignment::Top, px(120.)), landing: PageLanding::default(), diff_focus: None, page: None } }
    fn prepare(&mut self, page: &Display, mode: ChatMode, locale: Locale, focus: Option<usize>) {
        let same_location = self.page.as_ref().is_some_and(|(panel,start,name,_,_,_)|
            *panel == page.panel && *start == page.start && *name == page.source_name);
        let unchanged = self.page.as_ref().is_some_and(|(_,_,_,rows,old_mode,old_locale)|
            Arc::ptr_eq(rows, &page.rows) && *old_mode == mode && *old_locale == locale);
        if !same_location { self.state.reset(page.rows.len()); }
        else if !unchanged { self.state.splice(0..self.state.item_count(), page.rows.len()); }
        if let Some(landing) = self.landing.observe(Some(page)) {
            self.state.scroll_to(ListOffset { item_ix: if landing == Landing::Bottom { page.rows.len() } else { 0 }, offset_in_item: px(0.) });
        }
        if let Some(index) = focus.filter(|&i| i < page.rows.len()) {
            if !unchanged || self.diff_focus != focus {
                self.state.scroll_to(ListOffset { item_ix: index, offset_in_item: px(0.) });
            }
        }
        self.diff_focus = focus;
        self.page = Some((page.panel, page.start, page.source_name.clone(), Arc::clone(&page.rows), mode, locale));
    }
    fn clear(&mut self) { self.diff_focus = None; let _ = self.landing.observe(None); if self.page.take().is_some() { self.state.reset(0); } }
}

struct Shell { model: Model, editor_focus: FocusHandle, composer_focus: FocusHandle, history_title_focus:FocusHandle, primary: PaneList, secondary: PaneList, native_token: Option<SourceToken> }

impl Shell {
    fn dispatch_control(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match action {
            Action::RequestClose(CloseScope::Window) => {
                if self.model.request_window_close() { window.remove_window(); }
                cx.notify();
                true
            }
            Action::ConfirmClose(id) if self.model.close_review_scope()==Some(CloseScope::Window) => {
                let allowed = self.model.confirm_window_close(id);
                if allowed { window.remove_window(); cx.notify(); }
                allowed
            }
            _ => self.dispatch(action,cx),
        }
    }
    fn dispatch(&mut self, action: Action, cx: &mut Context<Self>) -> bool {
        self.native_token = None;
        if action == Action::NewWindow {
            self.model.composition_cancel();
            self.model.pointer_end();
            match self.model.fork_window() {
                Ok(child) => {
                    let opened = cx.open_window(window_options(&child, cx), move |window, cx|
                        cx.new(|cx| make_shell(child, window, cx)));
                    if opened.is_err() { self.model.report_window_failure(); }
                    else { self.model.clear_window_notice(); }
                }
                Err(_) => self.model.report_window_failure(),
            }
            cx.notify();
            return true;
        }
        let changed = self.model.dispatch(action);
        #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
        if changed&&matches!(action,Action::Select(Panel::Providers|Panel::Chat)|Action::Refresh|Action::CodexRuntime{..}|Action::CodexChatTarget{..}|Action::ServiceReview{command:ai_ui_spike_common::ServiceReviewCommand::HistoryChatPrevious|ai_ui_spike_common::ServiceReviewCommand::HistoryChatNext|ai_ui_spike_common::ServiceReviewCommand::HistoryChatSelect(_)|ai_ui_spike_common::ServiceReviewCommand::CredentialsOpenCodex,..}){self.pump_codex_runtime(cx);}
        #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
        if changed&&matches!(action,Action::Select(Panel::Providers|Panel::Chat)|Action::Refresh|Action::ClaudeTarget{..}|Action::ClaudeChatTarget{..}|Action::ClaudeCatalogPage{..}|Action::ClaudeCatalogOpen{..}|Action::ClaudeStop{..}|Action::ServiceReview{command:ai_ui_spike_common::ServiceReviewCommand::HistoryChatPrevious|ai_ui_spike_common::ServiceReviewCommand::HistoryChatNext|ai_ui_spike_common::ServiceReviewCommand::HistoryChatSelect(_)|ai_ui_spike_common::ServiceReviewCommand::CredentialsOpenClaude,..}){self.pump_claude_runtime(cx);}
        #[cfg(all(target_os="linux",any(feature="history-ipc",feature="diagnostic-ipc")))]
        if changed{self.arm_auth_poll(cx);}
        if changed{self.arm_service_read_poll(cx);}
        if changed { self.pump_read(cx); self.pump_diagnostic(cx); self.pump_git_capture(cx); self.pump_workspace(cx); cx.notify(); }
        changed
    }
    fn pump_workspace(&mut self, cx: &mut Context<Self>) {
        let Some(request) = self.model.take_workspace() else { return; };
        let work = cx.background_executor().spawn(async move { request.run() });
        cx.spawn(async move |entity, cx| {
            let completion = work.await;
            let _ = entity.update(cx, |this, cx| {
                if this.model.complete_workspace(completion) { cx.notify(); }
            });
        }).detach();
    }
    fn pump_git_capture(&mut self, cx: &mut Context<Self>) {
        let Some(request) = self.model.take_git_capture() else { return; };
        let work = cx.background_executor().spawn(async move { request.run() });
        cx.spawn(async move |entity, cx| {
            let completion = work.await;
            let _ = entity.update(cx, |this, cx| {
                if this.model.complete_git_capture(completion) { cx.notify(); }
            });
        }).detach();
    }
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    fn pump_claude_runtime(&mut self,cx:&mut Context<Self>){
        let Some(request)=self.model.take_claude_runtime()else{return;};
        let work=cx.background_executor().spawn(async move{request.run_local()});
        cx.spawn(async move|entity,cx|{
            let completion=work.await;
            let _=entity.update(cx,|this,cx|{
                if this.model.complete_claude_runtime(completion){cx.notify();this.arm_claude_runtime(cx);}
            });
        }).detach();
    }
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    fn arm_claude_runtime(&mut self,cx:&mut Context<Self>){
        let Some(wake)=self.model.arm_claude_runtime()else{return;};
        let timer=cx.background_executor().timer(wake.delay());
        cx.spawn(async move|entity,cx|{
            timer.await;
            let _=entity.update(cx,|this,cx|{
                if this.model.wake_claude_runtime(wake){this.pump_claude_runtime(cx);cx.notify();}
            });
        }).detach();
    }
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    fn pump_codex_runtime(&mut self,cx:&mut Context<Self>){
        let Some(request)=self.model.take_codex_runtime()else{return;};
        let work=cx.background_executor().spawn(async move{request.run_local()});
        cx.spawn(async move|entity,cx|{
            let completion=work.await;
            let _=entity.update(cx,|this,cx|{
                if this.model.complete_codex_runtime(completion){cx.notify();this.arm_codex_runtime(cx);}
            });
        }).detach();
    }
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    fn arm_codex_runtime(&mut self,cx:&mut Context<Self>){
        let Some(wake)=self.model.arm_codex_runtime()else{return;};
        let timer=cx.background_executor().timer(wake.delay());
        cx.spawn(async move|entity,cx|{
            timer.await;
            let _=entity.update(cx,|this,cx|{
                if this.model.wake_codex_runtime(wake){this.pump_codex_runtime(cx);cx.notify();}
            });
        }).detach();
    }
    #[cfg(all(target_os="linux",any(feature="history-ipc",feature="diagnostic-ipc")))]
    fn arm_auth_poll(&mut self,cx:&mut Context<Self>){
        let Some(sequence)=self.model.arm_auth_poll()else{return;};
        let timer=cx.background_executor().timer(std::time::Duration::from_millis(150));
        cx.spawn(async move|entity,cx|{
            timer.await;
            let _=entity.update(cx,|this,cx|{
                if this.model.wake_auth_poll(sequence){cx.notify();}
                this.arm_auth_poll(cx);
            });
        }).detach();
    }
    fn arm_service_read_poll(&mut self,cx:&mut Context<Self>){
        let Some(ticket)=self.model.arm_service_read_poll()else{return;};
        let timer=cx.background_executor().timer(std::time::Duration::from_millis(150));
        cx.spawn(async move|entity,cx|{
            timer.await;
            let _=entity.update(cx,|this,cx|{
                if this.model.wake_service_read_poll(ticket){cx.notify();}
                this.arm_service_read_poll(cx);
            });
        }).detach();
    }
    fn pump_diagnostic(&mut self, cx: &mut Context<Self>) {
        let Some(request) = self.model.take_diagnostic() else { return; };
        let work = cx.background_executor().spawn(async move { request.run() });
        cx.spawn(async move |entity, cx| {
            let completion = work.await;
            let _ = entity.update(cx, |this, cx| {
                if this.model.complete_diagnostic(completion) { cx.notify(); }
            });
        }).detach();
    }
    fn pump_read(&mut self, cx: &mut Context<Self>) {
        let Some(request) = self.model.take_read() else { return; };
        let work = cx.background_executor().spawn(async move { request.run() });
        cx.spawn(async move |entity, cx| {
            let completion = work.await;
            let _ = entity.update(cx, |this, cx| {
                let changed = this.model.complete_read(completion);
                this.pump_read(cx);
                if changed { cx.notify(); }
            });
        }).detach();
    }
    fn history_title_key(&mut self,event:&KeyDownEvent,window:&mut Window,cx:&mut Context<Self>){
        if !self.history_title_focus.is_focused(window)||!window.is_window_active(){return;}
        let Some(token)=self.model.history_title_token()else{return;};
        let k=&event.keystroke;let m=k.modifiers;
        let Some(key)=keyboard(&k.key,k.key_char.as_deref(),m.shift,m.control||m.platform,m.alt)else{return;};
        let handled=match key{
            Key::Copy|Key::Cut=>if let Some(text)=self.model.history_title_selected_text(token){
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                if key==Key::Cut{self.model.history_title_key(token,Key::Cut)}else{true}
            }else{false},
            Key::PasteRequest=>cx.read_from_clipboard().and_then(|item|item.text()).is_some_and(|text|self.model.history_title_key(token,Key::Paste(&text))),
            _=>self.model.history_title_key(token,key),
        };
        if handled{cx.stop_propagation();cx.notify();}
    }
    fn composer_key(&mut self,event: &KeyDownEvent,window: &mut Window,cx: &mut Context<Self>) {
        if !self.composer_focus.is_focused(window) || !window.is_window_active() { return; }
        let Some(token)=self.model.composer_token() else { return; };
        let k=&event.keystroke;
        let m=k.modifiers;
        let Some(key)=keyboard(&k.key,k.key_char.as_deref(),m.shift,m.control||m.platform,m.alt) else { return; };
        let handled=match key {
            Key::Copy|Key::Cut => {
                if let Some(text)=self.model.compose_selected_text(token) {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    if key==Key::Cut { self.model.compose_key(token,Key::Cut) } else { true }
                } else { false }
            }
            Key::PasteRequest => cx.read_from_clipboard().and_then(|item|item.text())
                .is_some_and(|text|self.model.compose_key(token,Key::Paste(&text))),
            _ => self.model.compose_key(token,key),
        };
        if handled { cx.stop_propagation(); cx.notify(); }
    }
    #[cfg(feature="manual-pty")]
    fn manual_pty_key(&mut self,event:&KeyDownEvent,window:&mut Window,cx:&mut Context<Self>){
        if !self.editor_focus.is_focused(window)||!window.is_window_active(){return;}
        let k=&event.keystroke;let m=k.modifiers;
        let Some(key)=keyboard(&k.key,k.key_char.as_deref(),m.shift,m.control||m.platform,m.alt)else{return;};
        if self.model.manual_pty_key(key){cx.stop_propagation();cx.notify();}
    }
    fn editor_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let k = &event.keystroke;
        let m = k.modifiers;
        let Some(key) = keyboard(&k.key, k.key_char.as_deref(), m.shift, m.control || m.platform, m.alt) else { return; };
        if let Some(token)=self.model.workspace_draft_token(){
            let handled=match key{
                Key::Copy|Key::Cut=>{
                    if let Some(text)=self.model.workspace_draft_selection(token){
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        if key==Key::Cut{self.model.workspace_draft_key(token,Key::Cut)}else{true}
                    }else{false}
                }
                Key::PasteRequest=>cx.read_from_clipboard().and_then(|item|item.text()).is_some_and(|text|self.model.workspace_draft_key(token,Key::Paste(&text))),
                _=>self.model.workspace_draft_key(token,key),
            };
            if handled{self.pump_workspace(cx);cx.stop_propagation();cx.notify();}
            return;
        }
        if let Some(token)=self.model.explorer_token(){
            let handled=match key{
                Key::PasteRequest=>cx.read_from_clipboard().and_then(|item|item.text()).is_some_and(|text|self.model.explorer_key(token,Key::Paste(&text))),
                _=>self.model.explorer_key(token,key),
            };
            if handled{self.pump_read(cx);cx.stop_propagation();cx.notify();}
            return;
        }
        if let Some(token)=self.model.audit_token(){
            let handled=match key{
                Key::PasteRequest=>cx.read_from_clipboard().and_then(|item|item.text()).is_some_and(|text|self.model.audit_key(token,Key::Paste(&text))),
                _=>self.model.audit_key(token,key),
            };
            if handled{cx.stop_propagation();cx.notify();}
            return;
        }
        if let Some(token)=self.model.library_token() {
            if key==Key::Escape{
                if let Some(action)=self.model.library_escape_action(token){
                    if self.dispatch(action,cx){cx.stop_propagation();}
                    return;
                }
            }
            if key==Key::Enter {
                if let Some(action)=self.model.library_enter_action(token){if self.dispatch(action,cx){cx.stop_propagation();}}
                return;
            }
            let handled=match key {
                Key::PasteRequest=>cx.read_from_clipboard().and_then(|item|item.text()).is_some_and(|text|self.model.library_key(token,Key::Paste(&text))),
                _=>self.model.library_key(token,key),
            };
            if handled {cx.stop_propagation();cx.notify();}
            return;
        }
        if let Some(token)=self.model.studio_token() {
            let handled=match key {
                Key::Copy|Key::Cut=> {
                    if let Some(text)=self.model.studio_selected_text(token) {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        if key==Key::Cut {self.model.studio_key(token,Key::Cut)} else {true}
                    } else {false}
                }
                Key::PasteRequest=>cx.read_from_clipboard().and_then(|item|item.text())
                    .is_some_and(|text|self.model.studio_key(token,Key::Paste(&text))),
                _=>self.model.studio_key(token,key),
            };
            if handled {cx.stop_propagation();cx.notify();}
            return;
        }
        if let Some(token) = self.model.transcript_token() {
            let handled = match key {
                Key::PasteRequest => cx.read_from_clipboard().and_then(|item| item.text())
                    .is_some_and(|text| self.model.chat_key(token,Key::Paste(&text))),
                _ => self.model.chat_key(token,key),
            };
            if handled { self.pump_read(cx); cx.stop_propagation(); cx.notify(); }
            return;
        }
        if let Some(token) = self.model.terminal_token() {
            let handled = match key {
                Key::PasteRequest => cx.read_from_clipboard().and_then(|item| item.text())
                    .is_some_and(|text| self.model.terminal_key(token,Key::Paste(&text))),
                _ => self.model.terminal_key(token,key),
            };
            if handled { self.pump_read(cx); cx.stop_propagation(); cx.notify(); }
            return;
        }
        let Some(token) = self.model.source_token() else { return; };
        // In Edit mode the platform input handler owns printable text.
        // Draft fields keep the previous bounded keyboard path.
        if self.model.input_mode() == Some(InputMode::Edit) && matches!(key, Key::Insert(_)) { return; }
        let handled = match key {
            Key::Copy | Key::Cut => {
                if let Some(text) = self.model.selected_text(token) {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    if key == Key::Cut { self.model.keyboard_input(token, Key::Cut) } else { true }
                } else { false }
            }
            Key::PasteRequest => cx.read_from_clipboard().and_then(|item| item.text())
                .is_some_and(|text| self.model.keyboard_input(token, Key::Paste(&text))),
            _ => self.model.keyboard_input(token, key),
        };
        if handled { self.native_token = None; self.pump_read(cx); cx.stop_propagation(); cx.notify(); }
    }
}

impl Shell {
    fn focused_input(&self, window: &Window) -> Option<SourceToken> {
        let token = self.native_token?;
        (self.editor_focus.is_focused(window) && window.is_window_active()
            && self.model.source_token() == Some(token)
            && self.model.input_mode() == Some(InputMode::Edit)).then_some(token)
    }
    fn cancel_native_input(&mut self, cx: &mut Context<Self>) {
        self.native_token = None;
        self.model.pointer_end();
        if self.model.composition_cancel() { cx.notify(); }
    }
}

impl EntityInputHandler for Shell {
    fn text_for_range(&mut self, range: Range<usize>, adjusted: &mut Option<Range<usize>>,
        window: &mut Window, _: &mut Context<Self>) -> Option<String> {
        let p = self.model.native_text(self.focused_input(window)?)?;
        let text = p.text_for_range(range.clone())?.to_owned();
        *adjusted = Some(range);
        Some(text)
    }
    fn selected_text_range(&mut self, _: bool, window: &mut Window,
        _: &mut Context<Self>) -> Option<UTF16Selection> {
        let p = self.model.native_text(self.focused_input(window)?)?;
        Some(UTF16Selection { range: p.selected, reversed: p.reversed })
    }
    fn marked_text_range(&self, window: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.model.native_text(self.focused_input(window)?)?.marked
    }
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        // The shared preedit is transient. Do not silently write it on unmark.
        if self.model.composition_cancel() { cx.notify(); }
    }
    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str,
        window: &mut Window, cx: &mut Context<Self>) {
        let Some(token) = self.focused_input(window) else { return; };
        if self.model.native_replace(token, range, text).is_ok() {
            self.native_token = self.model.source_token().filter(|t| t.tab == token.tab);
            self.pump_read(cx);
            cx.notify();
        }
    }
    fn replace_and_mark_text_in_range(&mut self, range: Option<Range<usize>>, text: &str,
        selected: Option<Range<usize>>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(token) = self.focused_input(window) else { return; };
        if self.model.native_mark(token, range, text, selected).is_ok() { cx.notify(); }
    }
    fn bounds_for_range(&mut self, range: Range<usize>, element_bounds: Bounds<Pixels>,
        window: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let p = self.model.native_text(self.focused_input(window)?)?;
        p.text_for_range(range)?;
        // Temporary candidate anchor: dedicated status editor region, not
        // a measured range/caret within the virtualized source page.
        Some(element_bounds)
    }
    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window,
        _: &mut Context<Self>) -> Option<usize> {
        // No document-wide hit geometry is cached; reject instead of guessing.
        None
    }
}

fn control(id: &'static str, label: &'static str, action: Action, enabled: bool,
    selected: bool, palette: Palette, cx: &mut Context<Shell>) -> impl IntoElement + use<> {
    optional_control(id,label,enabled.then_some(action),selected,palette,cx)
}

fn optional_control(id:&'static str,label:&'static str,action:Option<Action>,
    selected:bool,palette:Palette,cx:&mut Context<Shell>)->impl IntoElement + use<> {
    let state=ControlState::new(action.is_some(),selected);
    let visual=state.visual(palette);
    let button=div().id(id).p(px(CONTROL_PADDING)).rounded(px(CONTROL_RADIUS))
        .border_1().border_color(rgb(visual.border))
        .bg(rgb(visual.background)).text_color(rgb(visual.foreground)).child(state.caption(label));
    // GPUI's border_1 is the one-logical-pixel border shared with Floem.
    debug_assert_eq!(CONTROL_BORDER,1.);
    if let Some(action)=action{
        button.tab_index(0).in_focus(move |s|s.border_color(rgb(visual.focus_border)))
            .cursor_pointer().on_click(cx.listener(move |this,_,window,cx|{
                if this.dispatch_control(action,window,cx)&&(action==Action::OpenNavigation||matches!(action,Action::EditorInput{..}|Action::OpenReplace(_))||matches!(action,Action::WorkspaceView{command,..} if command.focuses_editor())){window.focus(&this.editor_focus);}
            })).on_key_down(cx.listener(move |this,event:&KeyDownEvent,window,cx|{
                if matches!(event.keystroke.key.as_str(),"enter"|"space"){
                    if this.dispatch_control(action,window,cx)&&(action==Action::OpenNavigation||matches!(action,Action::EditorInput{..}|Action::OpenReplace(_))||matches!(action,Action::WorkspaceView{command,..} if command.focuses_editor())){window.focus(&this.editor_focus);}
                    cx.stop_propagation();
                }
            }))
    }else{button}
}

fn review_copy_control(spec:CopySpec,locale:Locale,palette:Palette,cx:&mut Context<Shell>)->impl IntoElement + use<>{
    let token=spec.token;
    div().id(spec.id).tab_index(0).p(px(CONTROL_PADDING)).rounded(px(CONTROL_RADIUS))
        .border_1().border_color(rgb(palette.border)).in_focus(move |s|s.border_color(rgb(palette.accent)))
        .bg(rgb(palette.control)).text_color(rgb(palette.text)).cursor_pointer().child(locale.text(spec.label))
        .on_click(cx.listener(move |this,_,_,cx|{
            if let Some(text)=this.model.review_copy(token){cx.write_to_clipboard(ClipboardItem::new_string(text));}
        })).on_key_down(cx.listener(move |this,event:&KeyDownEvent,_,cx|{
            if matches!(event.keystroke.key.as_str(),"enter"|"space"){
                if let Some(text)=this.model.review_copy(token){cx.write_to_clipboard(ClipboardItem::new_string(text));}
                cx.stop_propagation();
            }
        }))
}
fn markdown_text(spans:&[InlineSpan],kind:BlockKind,palette:Palette)->StyledText{
    let mut text=String::new();
    let mut highlights=Vec::new();
    for span in spans{
        let start=text.len();
        text.push_str(&span.text);
        let style=match span.kind{
            InlineKind::Plain=>continue,
            InlineKind::Strong=>HighlightStyle{font_weight:Some(FontWeight::BOLD),..Default::default()},
            InlineKind::Emphasis=>HighlightStyle{font_style:Some(FontStyle::Italic),..Default::default()},
            InlineKind::Code if kind!=BlockKind::Code=>HighlightStyle{color:Some(rgb(palette.accent).into()),..Default::default()},
            InlineKind::Code=>continue,
        };
        if start!=text.len(){highlights.push((start..text.len(),style));}
    }
    StyledText::new(text).with_highlights(highlights)
}
fn markdown_block(block:&Block,palette:Palette,copy:Option<(ChatCodeToken,WeakEntity<Shell>,Locale)>)->impl IntoElement + use<> {
    if block.is_table_row(){
        let header=block.kind==BlockKind::TableHeader;
        return div().flex().min_w_0().bg(rgb(if header{palette.control}else{palette.surface}))
            .children(block.table_cells().map(|(align,spans)|{
                let mut node=div().flex_1().min_w_0().p(px(SPACE_SMALL))
                    .border_1().border_color(rgb(palette.border));
                node=match align{CellAlign::Left=>node.text_left(),CellAlign::Center=>node.text_center(),CellAlign::Right=>node.text_right()};
                if header{node=node.font_weight(FontWeight::BOLD);}
                node.child(markdown_text(spans,block.kind,palette))
            })).into_any_element();
    }
    let mut node = div().min_w_0().flex().flex_col().text_size(px(block.font_size()));
    if matches!(block.kind, BlockKind::Heading(_)) { node = node.font_weight(FontWeight::BOLD); }
    if block.kind == BlockKind::Quote { node = node.text_color(rgb(palette.muted)); }
    if block.kind == BlockKind::Code {
        node = node.bg(rgb(palette.control)).p(px(SPACE)).rounded(px(CONTROL_RADIUS));
        let mut header=div().flex().flex_wrap().items_center().gap(px(SPACE_SMALL));
        if let Some(language)=&block.language{header=header.child(div().text_color(rgb(palette.muted)).child(language.clone()));}
        if let Some((token,entity,locale))=copy{
            let key_entity=entity.clone();
            header=header.child(div().id(("chat-code-copy",token.index*256+token.block)).tab_index(0)
                .p(px(CONTROL_PADDING)).rounded(px(CONTROL_RADIUS)).border_1().border_color(rgb(palette.border))
                .in_focus(move |s|s.border_color(rgb(palette.accent))).cursor_pointer()
                .child(locale.text(Text::ChatCopyCode))
                .on_click(move |_,_,cx|{
                    let _=entity.update(cx,|this,cx|{
                        if let Some(text)=this.model.chat_copy_code(token){cx.write_to_clipboard(ClipboardItem::new_string(text));}
                    });
                }).on_key_down(move |event:&KeyDownEvent,_,cx|{
                    if matches!(event.keystroke.key.as_str(),"enter"|"space"){
                        let _=key_entity.update(cx,|this,cx|{
                            if let Some(text)=this.model.chat_copy_code(token){cx.write_to_clipboard(ClipboardItem::new_string(text));}
                        });
                        cx.stop_propagation();
                    }
                }));
        }
        node=node.child(header);
    }
    if block.kind == BlockKind::Blank { return node.h(px(SPACE)).into_any_element(); }
    node.child(markdown_text(&block.spans,block.kind,palette)).into_any_element()
}

fn chat_message(message: &ChatMessage, index: usize, mode: ChatMode, locale: Locale, palette: Palette, entity: WeakEntity<Shell>, marker: &'static str, token:Option<ChatToken>,pick:Option<ControlSpec>,sequence:Option<u64>) -> impl IntoElement + use<> {
    let expected = message.source.clone();
    let code_entity=entity.clone();
    let keyboard_entity=entity.clone();
    let select_entity=entity.clone();
    let keyboard_select_entity=entity.clone();
    let keyboard_expected=expected.clone();
    let copy = div().id(("chat-copy-original",index)).tab_index(0).p(px(CONTROL_PADDING))
        .border_1().border_color(rgb(palette.border)).rounded(px(CONTROL_RADIUS))
        .in_focus(move |s|s.border_color(rgb(palette.accent))).bg(rgb(palette.control)).cursor_pointer()
        .child(locale.text(Text::ChatCopy)).on_click(move |_, _, cx| {
            let _ = entity.update(cx, |this, cx| {
                if let Some(text)=token.and_then(|t|this.model.chat_copy_at(t,index,&expected)){
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            });
        }).on_key_down(move |event:&KeyDownEvent,_,cx|{
            if matches!(event.keystroke.key.as_str(),"enter"|"space"){
                let _=keyboard_entity.update(cx,|this,cx|{
                    if let Some(text)=token.and_then(|t|this.model.chat_copy_at(t,index,&keyboard_expected)){
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                    }
                });
                cx.stop_propagation();
            }
        });
    let mut header=div().flex().flex_wrap().items_center().gap(px(SPACE_SMALL))
        .child(div().text_color(rgb(palette.muted)).font_weight(FontWeight::BOLD)
            .child(format!("{marker}{} · {}",message.role.label(locale),sequence.map_or_else(||(index+1).to_string(),|seq|format!("#{seq}"))))).child(copy);
    if let Some(spec)=pick{
        let visual=spec.state().visual(palette);
        if let Some(action)=spec.action{
            header=header.child(div().id(("chat-pick",index)).tab_index(0).p(px(CONTROL_PADDING))
                .border_1().border_color(rgb(visual.border)).rounded(px(CONTROL_RADIUS))
                .in_focus(move |s|s.border_color(rgb(visual.focus_border))).bg(rgb(visual.background))
                .text_color(rgb(visual.foreground)).cursor_pointer().child(spec.caption(locale))
                .on_click(row_click(select_entity,action,false))
                .on_key_down(move |event:&KeyDownEvent,_,cx|{
                    if matches!(event.keystroke.key.as_str(),"enter"|"space"){
                        let _=keyboard_select_entity.update(cx,|this,cx|{this.dispatch(action,cx);});
                        cx.stop_propagation();
                    }
                }));
        }
    }
    let mut card=div().flex().flex_col().min_w_0().gap(px(SPACE_SMALL)).child(header);
    match (&message.markdown, mode) {
        (Markdown::Rendered(blocks),ChatMode::Rendered)=>card.children(blocks.iter().enumerate().map(|(ordinal,b)|{
            let copy=b.code_text().and_then(|_|token.map(|page|(ChatCodeToken{page,index,block:ordinal},code_entity.clone(),locale)));
            markdown_block(b,palette,copy)
        })),
        (Markdown::SourceOnly, ChatMode::Rendered) => {
            card = card.child(div().text_color(rgb(palette.muted)).child(locale.text(Text::ChatFallback)));
            card.child(message.source.clone())
        }
        (_, ChatMode::Source) => card.child(message.source.clone()),
    }
}

fn row_click(entity: WeakEntity<Shell>, action: Action, focus: bool) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    move |_, window, cx| {
        let _ = entity.update(cx, |this, cx| {
            if this.dispatch(action, cx) && focus { window.focus(&this.editor_focus); }
        });
    }
}
fn code_line(code: &CodeLine, fold: Option<Action>, select: Option<Action>, locale: Locale, palette: Palette,
    entity: &WeakEntity<Shell>) -> impl IntoElement + use<> {
    let mut number = div().id(("code-gutter", code.number)).w(px(65.))
        .text_color(rgb(if code.active { palette.accent } else { palette.muted }))
        .child(format!("{:05}", code.number));
    if let Some(action) = select {
        number = number.cursor_pointer().on_click(row_click(entity.clone(), action, true));
    }
    let mut toggle = div().id(("fold-toggle", code.number)).w(px(20.))
        .child(match (code.fold_end, code.collapsed) {
            (Some(_), true) => "▸", (Some(_), false) => "▾", _ => " ",
        });
    if let Some(action) = fold {
        toggle = toggle.cursor_pointer().on_click(row_click(entity.clone(), action, true));
    }
    let gutter = div().flex().child(number).child(toggle);
    let mut content = div().flex().min_w_0().children(display_spans(&code.spans).into_iter().enumerate().map(|(i, (s, hit))| {
        let (fg,bg) = s.colors(palette);
        let text = s.text.clone();
        let styled = StyledText::new(text.clone());
        let layout = styled.layout().clone();
        let node = div().id(("code-span", i)).text_color(rgb(fg)).bg(rgb(bg)).child(styled);
        if let Some(Action::GoToLine { token, line }) = select {
            let entity = entity.clone();
            let move_entity = entity.clone();
            let move_layout = layout.clone();
            let move_text = text.clone();
            node.on_mouse_down(MouseButton::Left, move |event, window, cx| {
                let m = event.modifiers;
                if m.control || m.platform || m.alt { return; }
                let index = match layout.index_for_position(event.position) { Ok(i) | Err(i) => i };
                let Some(byte) = hit.offset(&text, index) else { return; };
                let mode = PointerSelection::from_click(m.shift, event.click_count);
                let _ = entity.update(cx, |this, cx| {
                    if this.model.pointer_begin(token, line, byte, mode) {
                        this.native_token = None;
                        this.pump_read(cx);
                        window.focus(&this.editor_focus);
                        cx.notify();
                        cx.stop_propagation();
                    }
                });
            }).on_mouse_move(move |event, window, cx| {
                if event.pressed_button != Some(MouseButton::Left) || !window.is_window_active() {
                    let _ = move_entity.update(cx, |this, _| { this.model.pointer_end(); });
                    return;
                }
                let index = match move_layout.index_for_position(event.position) { Ok(i) | Err(i) => i };
                let Some(byte) = hit.offset(&move_text, index) else { return; };
                let _ = move_entity.update(cx, |this, cx| {
                    if this.model.pointer_move(token, line, byte) {
                        this.pump_read(cx);
                        cx.notify();
                        cx.stop_propagation();
                    }
                });
            })
        } else { node }
    }));
    if code.collapsed {
        content = content.child(div().text_color(rgb(palette.muted)).child(format!(" … {} {}", code.folded_count(), locale.text(Text::FoldedLines))));
    }
    let mut line = div().flex().items_center().gap(px(SPACE_SMALL)).child(gutter).child(content);
    if code.lexical_limited {
        line = line.child(div().text_color(rgb(palette.muted)).child(locale.text(Text::LexicalLimited)));
    }
    line
}

fn diff_cell(cell: Option<&DiffCell>, palette: Palette) -> impl IntoElement + use<> {
    let (bg, fg) = match cell.map(|c| c.kind) {
        Some(DiffKind::Added) => (palette.added_bg, palette.added),
        Some(DiffKind::Removed) => (palette.removed_bg, palette.removed),
        _ => (palette.surface, palette.text),
    };
    let mut node = div().flex().flex_1().min_w_0().gap(px(SPACE_SMALL)).p(px(SPACE_SMALL))
        .bg(rgb(bg)).text_color(rgb(fg)).border_1().border_color(rgb(palette.border));
    if let Some(c) = cell {
        node = node.child(div().flex_none().w(px(52.)).text_color(rgb(palette.muted)).child(c.line.to_string()))
            .child(div().min_w_0().flex().flex_wrap().children(c.segments().into_iter().filter(|(s,_)| !s.is_empty()).map(|(s, changed)| {
                let item = div().child(s.to_owned());
                if changed { item.font_weight(FontWeight::BOLD) } else { item }
            })));
    }
    node
}

fn page_view(page: &Display, id: &'static str, state: &mut PaneList, palette: Palette, mode: ChatMode, locale: Locale,
    entity: WeakEntity<Shell>, focus: Option<usize>, markers: Vec<&'static str>, visuals:Vec<VisualLine>, chat_token:Option<ChatToken>,chat_picks:Vec<Option<ControlSpec>>,sequences:Vec<Option<u64>>) -> impl IntoElement + use<> {
    state.prepare(page, mode, locale, focus);
    let rows = Arc::clone(&page.rows);
    let content = list(state.state.clone(), move |index, _, _| {
        let Some(row) = rows.get(index) else { return div().into_any_element(); };
        if let Some(pair) = &row.diff_pair {
            return div().id(("fixture-pair", row.index)).flex().min_w_0()
                .border_b_1().border_color(rgb(if focus==Some(index){palette.accent}else{palette.border}))
                .child(diff_cell(pair.old.as_ref(), palette)).child(diff_cell(pair.new.as_ref(), palette)).into_any_element();
        }
        let (bg, fg) = match row.diff.map(|d| d.kind) {
            Some(DiffKind::Added) => (palette.added_bg, palette.added),
            Some(DiffKind::Removed) => (palette.removed_bg, palette.removed),
            Some(DiffKind::Hunk | DiffKind::Header | DiffKind::Marker) => (palette.control, palette.muted),
            _ => (palette.surface, palette.text),
        };
        let marked = matches!(row.action, Some(Action::Terminal { command: TerminalCommand::Row { selected:true,.. },.. }));
        let matched = matches!(row.action, Some(Action::Terminal { command: TerminalCommand::Row { matched:true,.. },.. }));
        let item = div().id(("fixture-row", row.index)).p(px(SPACE)).border_b_1()
            .border_color(rgb(if focus == Some(index) || marked || matched { palette.accent } else { palette.border })).bg(rgb(bg)).text_color(rgb(fg));
        let item = if let Some(visual)=visuals.get(index) {
            let mut view=div().flex().flex_col().gap(px(SPACE_SMALL)).min_w_0();
            match visual.mark {
                VisualMark::Node=>{view=view.child(div().border_1().border_color(rgb(palette.accent)).bg(rgb(palette.control)).p(px(SPACE)).child(visual.label.clone()));}
                VisualMark::Arrow=>{view=view.child(div().text_color(rgb(palette.muted)).child(visual.label.clone()));}
                VisualMark::Metric=>{view=view.child(visual.label.clone()).child(div().text_xl().font_weight(FontWeight::BOLD).child(visual.value.clone()));}
                VisualMark::Bar(percent)=>{
                    view=view.child(div().flex().gap(px(SPACE)).child(visual.label.clone()).child(visual.value.clone()))
                        .child(div().h(px(10.)).w_full().bg(rgb(palette.control))
                            .child(div().h(px(10.)).w(relative(f32::from(percent)/100.)).bg(rgb(palette.accent))));
                }
                VisualMark::Table=>{view=view.child(div().flex().child(div().flex_1().child(visual.label.clone())).child(div().flex_1().child(visual.value.clone())));}
                VisualMark::Radio(selected)|VisualMark::Option(selected)=>{view=view.child(div().bg(rgb(if selected{palette.selected}else{palette.control})).p(px(SPACE_SMALL)).child(visual.text()));}
                VisualMark::Plain=>{view=view.child(visual.text());}
            }
            item.child(view)
        } else if let Some(code) = &row.code {
            item.child(code_line(code, row.fold_action, row.action, locale, palette, &entity))
        } else if let Some(message) = &row.chat {
            item.child(chat_message(message, row.index, mode, locale, palette, entity.clone(),
                markers.get(index).copied().unwrap_or(""),chat_token,chat_picks.get(index).copied().flatten(),sequences.get(index).copied().flatten()))
        } else if let Some(spans) = &row.terminal {
            let marker = if marked { "▸" } else if matched { "•" } else { " " };
            item.child(div().flex().child(div().w(px(12.)).text_color(rgb(palette.accent)).child(marker))
                .children(spans.iter().map(|span| {
                    let (fg,bg) = span.style.colors(palette);
                    let node = div().text_color(rgb(fg)).bg(rgb(bg)).child(span.text.clone());
                    if span.style.bold { node.font_weight(FontWeight::BOLD) } else { node }
                })))
        } else { item.child(row.text.clone()) };
        let item = if row.code.is_none() {
            if let Some(action) = row.action {
                let weak=entity.clone();
                item.tab_index(0).cursor_pointer().on_click(row_click(entity.clone(), action, matches!(action,Action::WorkspaceView{command,..} if command.focuses_editor())))
                    .on_key_down(move |event:&KeyDownEvent,window,cx| {
                        if matches!(action,Action::Visual{..}|Action::Agents{..}|Action::Library{..}|Action::Models{..}|Action::Jobs{..}|Action::Cluster{..}|Action::Performance{..}|Action::Security{..}|Action::Providers{..}|Action::Browser{..}|Action::Audit{..}|Action::WorkspaceView{..}) && matches!(event.keystroke.key.as_str(),"enter"|"space") {
                            let _=weak.update(cx,|this,cx|{
                                if this.dispatch(action,cx)&&matches!(action,Action::WorkspaceView{command,..} if command.focuses_editor()){window.focus(&this.editor_focus);}
                            });
                            cx.stop_propagation();
                        }
                    })
            }
            else { item }
        } else { item };
        item.into_any_element()
    }).flex_1().min_w_0().min_h_0().size_full();
    div().id(id).flex().flex_1().min_w_0().min_h_0().child(content)
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        self.model.observe_viewport(f64::from(viewport.width / px(1.)), f64::from(viewport.height / px(1.)));
        let plan = self.model.layout_plan();
        let locale = self.model.locale();
        let palette = self.model.palette();
        let prefs = self.model.preferences();
        let page = self.model.display();
        let panel = page.panel;
        let groups=div().flex().gap(px(SPACE_SMALL))
            .children(self.model.navigation_groups().into_iter().map(|(g,active)|
                control(g.id(),locale.text(g.label()),Action::Select(g.landing()),!active,active,palette,cx)));
        let groups=if plan.top_navigation{groups.flex_row().flex_wrap()}else{groups.flex_col()};
        let destinations=div().flex().gap(px(SPACE_SMALL))
            .children(self.model.navigation_panels().into_iter().map(|(p,active)|
                control(p.label(),locale.panel(p),Action::Select(p),!active,active,palette,cx)));
        let destinations=if plan.top_navigation{destinations.flex_row().flex_wrap()}else{destinations.flex_col()};
        let nav=div().flex().flex_col().gap(px(SPACE_SMALL)).p(px(SPACE))
            .child(control("nav-quick",locale.text(Text::NavQuick),Action::OpenNavigation,true,self.model.library_navigation_active(),palette,cx))
            .child(groups).child(div().h(px(1.)).bg(rgb(palette.border))).child(destinations);
        let nav=if plan.top_navigation{nav.w_full().flex_none()}else{nav.w(px(f32::from(plan.nav_width))).flex_none()};
        let mut toolbar = div().flex().gap(px(SPACE_SMALL)).items_center().flex_wrap()
            .child(control("refresh",locale.text(Text::Refresh),Action::Refresh,true,false,palette,cx));
        if has_page_controls(panel){
            toolbar=toolbar.child(control("previous",locale.text(Text::Previous),Action::Previous,self.model.page_navigation_available(false),false,palette,cx))
                .child(control("next",locale.text(Text::Next),Action::Next,self.model.page_navigation_available(true),false,palette,cx));
        }
        if has_large_fixture_control(panel){toolbar=toolbar.child(control("large-source",locale.text(Text::LargeFixture),Action::OpenLargeSource,self.model.can_open_large_source(),false,palette,cx));}
        let mut settings_toolbar=div().flex().flex_col().gap(px(SPACE_SMALL));
        if panel==Panel::Settings{
            for specs in [self.model.settings_sections(),self.model.settings_controls()]{
                let mut row=div().flex().flex_wrap().gap(px(SPACE_SMALL));
                for spec in specs{row=row.child(optional_control(spec.id,locale.text(spec.label),spec.action,spec.selected,palette,cx));}
                settings_toolbar=settings_toolbar.child(row);
            }
        }
        let mut audit_toolbar=div().flex().flex_col().gap(px(SPACE_SMALL));
        if panel==Panel::Audit{
            let mut controls=div().flex().flex_wrap().gap(px(SPACE_SMALL));
            if let Some(token)=self.model.audit_copy_token(){
                controls=controls.child(div().id("audit-copy").tab_index(0).cursor_pointer().p(px(SPACE_SMALL))
                    .border_1().border_color(rgb(palette.border)).child(locale.text(Text::AuditCopy))
                    .on_click(cx.listener(move |this,_,_,cx|{if let Some(text)=this.model.audit_export(token){cx.write_to_clipboard(ClipboardItem::new_string(text));}}))
                    .on_key_down(cx.listener(move |this,event:&KeyDownEvent,_,cx|{
                        if matches!(event.keystroke.key.as_str(),"enter"|"space"){
                            if let Some(text)=this.model.audit_export(token){cx.write_to_clipboard(ClipboardItem::new_string(text));cx.stop_propagation();}
                        }
                    })));
            }
            audit_toolbar=audit_toolbar.child(controls);
            if self.model.audit_token().is_some(){
                audit_toolbar=audit_toolbar.child(div().id("audit-query").track_focus(&self.editor_focus).tab_index(0)
                    .p(px(SPACE_SMALL)).border_1().border_color(rgb(palette.border)).bg(rgb(palette.control))
                    .child(locale.text(Text::AuditSearch)).child(format!("{}│",self.model.audit_query()))
                    .on_mouse_down(MouseButton::Left,cx.listener(|this,_,window,_|window.focus(&this.editor_focus)))
                    .on_key_down(cx.listener(Self::editor_key)));
            }
        }
        let mut library_toolbar=div().flex().flex_col().gap(px(SPACE_SMALL));
        if panel==Panel::Library {
            if self.model.library_token().is_some() {
                library_toolbar=library_toolbar.child(div().id("library-query").track_focus(&self.editor_focus).tab_index(0)
                    .p(px(SPACE_SMALL)).border_1().border_color(rgb(palette.border)).bg(rgb(palette.control))
                    .child(locale.text(if self.model.library_navigation_active(){Text::NavSearchHint}else{Text::LibrarySearch})).child(format!("{}│",self.model.library_query()))
                    .on_mouse_down(MouseButton::Left,cx.listener(|this,_,window,_|window.focus(&this.editor_focus)))
                    .on_key_down(cx.listener(Self::editor_key)));
            }
        }
        let panel_controls=div().flex().flex_wrap().gap(px(CONTROL_GAP))
            .children(self.model.active_panel_controls().into_iter().map(|spec|
                optional_control(spec.id,locale.text(spec.label),spec.action,spec.selected,palette,cx)));
        let mut studio_toolbar=div().flex().flex_col().gap(px(SPACE_SMALL));
        if panel==Panel::Studio {
            if let Some(token)=self.model.studio_token() {
                studio_toolbar=studio_toolbar.child(div().id("skill-body-editor").track_focus(&self.editor_focus).tab_index(0)
                    .p(px(SPACE_SMALL)).border_1().border_color(rgb(palette.border)).bg(rgb(palette.control))
                    .child(self.model.studio_excerpt()).child(locale.text(Text::ComposeHint))
                    .on_mouse_down(MouseButton::Left,cx.listener(|this,_,window,_|window.focus(&this.editor_focus)))
                    .on_key_down(cx.listener(Self::editor_key)));
                if self.model.studio_portable(token).is_some() {
                    studio_toolbar=studio_toolbar.child(div().id("studio-copy").tab_index(0).cursor_pointer().p(px(SPACE_SMALL))
                        .border_1().border_color(rgb(palette.border)).child(locale.text(Text::StudioCopy))
                        .on_click(cx.listener(move |this,_,_,cx| {
                            if let Some(text)=this.model.studio_portable(token) {cx.write_to_clipboard(ClipboardItem::new_string(text));}
                        })));
                }
            }
        }
        let mut explorer_toolbar=div().flex().flex_col().gap(px(SPACE_SMALL));
        if panel==Panel::Explorer && !self.model.workspace_active() {
            let mut controls=div().flex().flex_wrap().gap(px(SPACE_SMALL));
            for spec in self.model.explorer_controls(){
                controls=controls.child(optional_control(spec.id,locale.text(spec.label),spec.action,spec.selected,palette,cx));
            }
            explorer_toolbar=explorer_toolbar.child(div().id("explorer-query").track_focus(&self.editor_focus)
                .tab_index(0).p(px(SPACE_SMALL)).bg(rgb(palette.control))
                .child(locale.text(Text::ExplorerSearchHint)).child(format!("{}│",self.model.explorer_draft()))
                .on_mouse_down(MouseButton::Left,cx.listener(|this,_,window,_|window.focus(&this.editor_focus)))
                .on_key_down(cx.listener(Self::editor_key)))
                .child(controls).child(self.model.explorer_status());
        }
        let mut chat_toolbar = div().flex().gap(px(SPACE_SMALL)).flex_wrap();
        if panel == Panel::Chat {
            for spec in self.model.chat_controls(){
                chat_toolbar=chat_toolbar.child(optional_control(spec.id,locale.text(spec.label),spec.action,spec.selected,palette,cx));
            }
            for spec in self.model.review_copy_controls(){chat_toolbar=chat_toolbar.child(review_copy_control(spec,locale,palette,cx));}
            chat_toolbar = chat_toolbar.child(self.model.chat_status()).child(self.model.chat_review_status()).child(self.model.chat_selection_status());
            if self.model.transcript_token().is_some() {
                chat_toolbar = chat_toolbar.child(div().id("chat-search").track_focus(&self.editor_focus).tab_index(0)
                    .p(px(SPACE_SMALL)).border_1().border_color(rgb(palette.border)).bg(rgb(palette.control))
                    .child(self.model.chat_search_hint()).child(format!("{}│",self.model.chat_draft()))
                    .on_mouse_down(MouseButton::Left,cx.listener(|this,_,window,_| window.focus(&this.editor_focus)))
                    .on_key_down(cx.listener(Self::editor_key)));
            }
        }
        let mut composer=div().flex().flex_col().gap(px(SPACE_SMALL));
        if self.model.composer_token().is_some() {
            let mut routes=div().flex().flex_wrap().gap(px(SPACE_SMALL))
                .child(locale.text(Text::ComposeRoute));
            for (id,route) in [("compose-none",Route::Unselected),("compose-local",Route::Local),
                ("compose-codex",Route::Codex),("compose-claude",Route::Claude)] {
                let action=self.model.compose_action(ComposeCommand::Route(route));
                routes=routes.child(control(id,locale.text(route.label()),action.unwrap_or(Action::Select(Panel::Chat)),
                    action.is_some(),self.model.compose_route()==route,palette,cx));
            }
            let mut refs=div().flex().flex_wrap().gap(px(SPACE_SMALL)).child(locale.text(Text::ComposeContext));
            for (id,item) in [("compose-source",ContextRef::Source),("compose-changes",ContextRef::Changes),("compose-terminal",ContextRef::Terminal)] {
                let action=self.model.compose_action(ComposeCommand::ToggleContext(item));
                refs=refs.child(control(id,locale.text(item.label()),action.unwrap_or(Action::Select(Panel::Chat)),
                    action.is_some(),self.model.compose_has_context(item),palette,cx));
            }
            let mut commands=div().flex().flex_wrap().gap(px(SPACE_SMALL));
            for (id,label,command) in [("compose-undo",Text::Undo,ComposeCommand::Undo),("compose-redo",Text::Redo,ComposeCommand::Redo),
                ("compose-prepare",Text::ComposePrepare,ComposeCommand::Prepare),("compose-back",Text::ComposeBack,ComposeCommand::BackToDraft),
                ("compose-clear",Text::ComposeClear,ComposeCommand::RequestClear),("compose-confirm",Text::ComposeConfirm,ComposeCommand::ConfirmClear),
                ("compose-cancel",Text::ComposeCancel,ComposeCommand::CancelClear)] {
                if let Some(action)=self.model.compose_action(command) {
                    commands=commands.child(control(id,locale.text(label),action,true,false,palette,cx));
                }
            }
            composer=composer.border_1().border_color(rgb(palette.border)).rounded(px(CONTROL_RADIUS)).p(px(SPACE))
                .child(locale.text(Text::ComposeTitle))
                .child(div().id("chat-composer").track_focus(&self.composer_focus).tab_index(0)
                    .p(px(SPACE_SMALL)).bg(rgb(palette.control)).border_1().border_color(rgb(palette.border))
                    .child(div().child(self.model.compose_excerpt()))
                    .child(div().text_color(rgb(palette.muted)).child(locale.text(Text::ComposeHint)))
                    .on_mouse_down(MouseButton::Left,cx.listener(|this,_,window,_|window.focus(&this.composer_focus)))
                    .on_key_down(cx.listener(Self::composer_key)))
                .child(routes).child(refs).child(commands)
                .child(div().flex().flex_wrap().gap(px(SPACE_SMALL)).child(control("compose-toolset",locale.text(Text::StudioEditToolset),self.model.open_toolset_action().unwrap_or(Action::Select(Panel::Studio)),self.model.open_toolset_action().is_some(),false,palette,cx)).child(self.model.toolset_status()))
                .child(div().flex().flex_wrap().gap(px(SPACE_SMALL))
                    .child(control("compose-context-plan",locale.text(Text::ContextOpen),self.model.open_context_action().unwrap_or(Action::Select(Panel::Context)),self.model.open_context_action().is_some(),false,palette,cx))
                    .child(self.model.context_summary())
                    .child(control("compose-visual",locale.text(Text::VisualOpen),self.model.open_visual_action().unwrap_or(Action::Select(Panel::Visual)),self.model.open_visual_action().is_some(),false,palette,cx)))
                .child(self.model.compose_status());
        }
        self.native_token = self.model.source_token().filter(|_| self.model.input_mode() == Some(InputMode::Edit));
        let mut keyboard_editor = div().flex().flex_col().gap(px(SPACE_SMALL));
        if self.model.source_token().is_some() {
            let focus = self.editor_focus.clone();
            let entity = cx.entity();
            let native_enabled = self.native_token.is_some();
            let input_canvas = canvas(|_, _, _| (), move |bounds, (), window, cx| {
                if native_enabled && focus.is_focused(window) {
                    window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx);
                }
            }).w_full().h(px(1.));
            keyboard_editor = keyboard_editor.child(div().id("keyboard-editor")
                .track_focus(&self.editor_focus).tab_index(0).p(px(SPACE)).rounded(px(CONTROL_RADIUS))
                .border_1().border_color(rgb(palette.border))
                .bg(rgb(palette.control))
                .child(locale.text(Text::KeyboardEditor))
                .child(div().child(self.model.input_status()))
                .child(input_canvas)
                .child(div().text_color(rgb(palette.muted)).child(locale.text(Text::KeyboardHint)))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, _| {
                    window.focus(&this.editor_focus);
                }))
                .on_key_down(cx.listener(Self::editor_key)));
        }
        let mut tabs = div().flex().gap(px(SPACE_SMALL)).flex_wrap();
        if panel == Panel::Source {
            for tab in self.model.tabs() {
                let id = tab.id;
                let label = format!("{}{}", tab.name, if tab.dirty { " *" } else { "" });
                tabs = tabs.child(div().flex().gap(px(SPACE_SMALL)).items_center()
                    .child(div().id(("tab", id as usize)).p(px(SPACE))
                        .bg(rgb(if tab.active { palette.selected } else { palette.control }))
                        .cursor_pointer().child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let _ = this.dispatch(Action::SelectTab(id), cx);
                        })))
                    .child(div().id(("close-tab", id as usize)).p_1().cursor_pointer().child("×")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let _ = this.dispatch(Action::CloseTab(id), cx);
                        }))));
            }
        }
        let mut tab_controls = div().flex().flex_wrap().gap(px(SPACE_SMALL));
        for spec in self.model.tab_controls() {
            tab_controls = tab_controls.child(optional_control(spec.id,locale.text(spec.label),spec.action,spec.selected,palette,cx));
        }
        let mut edits=div().flex().flex_wrap().gap(px(SPACE_SMALL));
        for spec in self.model.editor_controls(){
            edits=edits.child(optional_control(spec.id,locale.text(spec.label),spec.action,spec.selected,palette,cx));
        }
        let mut search=div().flex().flex_wrap().gap(px(SPACE_SMALL));
        for spec in self.model.editor_search_controls(){
            search=search.child(optional_control(spec.id,locale.text(spec.label),spec.action,spec.selected,palette,cx));
        }
        if panel==Panel::Source {
            for spec in self.model.review_copy_controls(){search=search.child(review_copy_control(spec,locale,palette,cx));}
        }
        let mut split_toolbar=div().flex().flex_wrap().gap(px(SPACE_SMALL));
        for spec in self.model.editor_split_controls(){
            split_toolbar=split_toolbar.child(optional_control(spec.id,locale.text(spec.label),spec.action,spec.selected,palette,cx));
        }
        let manual_pty_visible={#[cfg(feature="manual-pty")] {self.model.manual_pty_visible()} #[cfg(not(feature="manual-pty"))] {false}};
        let mut terminal_toolbar = div().flex().flex_col().gap(px(SPACE_SMALL));
        #[cfg(feature="manual-pty")]
        if manual_pty_visible {
            terminal_toolbar=terminal_toolbar.children(self.model.manual_pty_lines().into_iter().map(|line|div().child(line)))
                .child(div().flex().flex_wrap().gap(px(SPACE_SMALL)).children(self.model.manual_pty_controls().into_iter().map(|spec|
                    optional_control(spec.id,locale.text(spec.label),spec.action,spec.selected,palette,cx))));
            if let Some(draft)=self.model.manual_pty_draft(){
                terminal_toolbar=terminal_toolbar.child(div().id("human-pty-line").track_focus(&self.editor_focus).tab_index(0)
                    .p(px(SPACE_SMALL)).border_1().border_color(rgb(palette.border)).bg(rgb(palette.control))
                    .child(locale.text(Text::PtyInput)).child(format!("{}│",draft))
                    .on_mouse_down(MouseButton::Left,cx.listener(|this,_,window,_|window.focus(&this.editor_focus)))
                    .on_key_down(cx.listener(Self::manual_pty_key)));
            }
        }
        if panel == Panel::Terminal && !manual_pty_visible {
            let mut controls = div().flex().flex_wrap().gap(px(SPACE_SMALL));
            for spec in self.model.terminal_controls(){
                controls=controls.child(optional_control(spec.id,locale.text(spec.label),spec.action,spec.selected,palette,cx));
            }
            for spec in self.model.review_copy_controls(){controls=controls.child(review_copy_control(spec,locale,palette,cx));}
            terminal_toolbar = terminal_toolbar.child(controls).child(self.model.terminal_status()).child(self.model.terminal_search_status());
            if self.model.terminal_token().is_some() {
                terminal_toolbar = terminal_toolbar.child(div().id("terminal-search").track_focus(&self.editor_focus).tab_index(0)
                    .p(px(SPACE_SMALL)).border_1().border_color(rgb(palette.border)).bg(rgb(palette.control))
                    .child(locale.text(self.model.terminal_input_hint())).child(format!("{}│",self.model.terminal_draft()))
                    .on_mouse_down(MouseButton::Left,cx.listener(|this,_,window,_| window.focus(&this.editor_focus)))
                    .on_key_down(cx.listener(Self::editor_key)));
            }
        }
        let mut diff_toolbar = div().flex().gap(px(SPACE_SMALL)).flex_wrap();
        if panel == Panel::Changes && !self.model.git_capture_active() {
            for spec in self.model.diff_controls(){
                diff_toolbar=diff_toolbar.child(optional_control(spec.id,locale.text(spec.label),spec.action,spec.selected,palette,cx));
            }
            for spec in self.model.review_copy_controls(){diff_toolbar=diff_toolbar.child(review_copy_control(spec,locale,palette,cx));}
        }
        let mut history_title=div().flex().flex_col().gap(px(SPACE_SMALL));
        if self.model.history_title_visible(){
            let editable=self.model.history_title_token().is_some();
            let mut field=div().id("history-title-input").p(px(SPACE_SMALL)).bg(rgb(palette.control))
                .border_1().border_color(rgb(palette.border)).child(self.model.history_title_excerpt());
            if editable{
                field=field.track_focus(&self.history_title_focus).tab_index(0)
                    .on_mouse_down(MouseButton::Left,cx.listener(|this,_,window,_|window.focus(&this.history_title_focus)))
                    .on_key_down(cx.listener(Self::history_title_key));
            }
            history_title=history_title.child(locale.text(Text::HistoryTitleInput)).child(field).child(self.model.history_title_status());
        }
        let mut history_tabs=div().flex().flex_wrap().gap(px(SPACE_SMALL));
        for (index,tab) in self.model.history_tabs().into_iter().enumerate(){
            let visual=ControlState::new(tab.select.is_some(),tab.active).visual(palette);
            let mut item=div().id(("history-tab",index)).p(px(CONTROL_PADDING)).rounded(px(CONTROL_RADIUS))
                .border_1().border_color(rgb(visual.border)).bg(rgb(visual.background)).text_color(rgb(visual.foreground)).child(tab.caption());
            if let Some(action)=tab.select{
                item=item.tab_index(0).cursor_pointer().in_focus(move |s|s.border_color(rgb(visual.focus_border)))
                    .on_click(cx.listener(move |this,_,_,cx|{let _=this.dispatch(action,cx);}))
                    .on_key_down(cx.listener(move |this,event:&KeyDownEvent,_,cx|{
                        if matches!(event.keystroke.key.as_str(),"enter"|"space"){let _=this.dispatch(action,cx);cx.stop_propagation();}
                    }));
            }
            history_tabs=history_tabs.child(item);
        }
        let mut workspace_tabs=div().flex().flex_wrap().gap(px(SPACE_SMALL));
        for (index,tab) in self.model.workspace_tabs().into_iter().enumerate(){
            let title=format!("{}{}{}",if tab.pinned{"[P] "}else{""},tab.name,if tab.attention{" *"}else{""});
            let visual=ControlState::new(tab.select.is_some(),tab.active).visual(palette);
            let mut item=div().id(("workspace-tab",index)).p(px(CONTROL_PADDING)).rounded(px(CONTROL_RADIUS))
                .border_1().border_color(rgb(visual.border)).bg(rgb(visual.background)).text_color(rgb(visual.foreground)).child(title);
            if let Some(action)=tab.select{
                item=item.tab_index(0).cursor_pointer().on_click(cx.listener(move |this,_,_,cx|{let _=this.dispatch(action,cx);}))
                    .on_key_down(cx.listener(move |this,event:&KeyDownEvent,_,cx|{
                        if matches!(event.keystroke.key.as_str(),"enter"|"space"){let _=this.dispatch(action,cx);cx.stop_propagation();}
                    }));
            }
            let mut group=div().flex().items_center().gap(px(SPACE_SMALL)).child(item);
            if let Some(action)=tab.pin{
                group=group.child(div().id(("workspace-tab-pin",index)).p(px(CONTROL_PADDING)).tab_index(0).cursor_pointer()
                    .child(locale.text(Text::WorkspacePinDraft)).on_click(cx.listener(move |this,_,_,cx|{let _=this.dispatch(action,cx);}))
                    .on_key_down(cx.listener(move |this,event:&KeyDownEvent,_,cx|{
                        if matches!(event.keystroke.key.as_str(),"enter"|"space"){let _=this.dispatch(action,cx);cx.stop_propagation();}
                    })));
            }
            workspace_tabs=workspace_tabs.child(group);
        }
        let mut panes = div().flex().flex_1().min_h_0().min_w_0().gap(px(SPACE));
        if plan.split_axis == Some(SplitAxis::Stacked) { panes = panes.flex_col(); }
        let primary = div().flex().flex_col().flex_1().min_h_0().min_w_0()
            .child(self.model.presentation_display().status_for(locale));
        let primary = if panel == Panel::Changes && !self.model.git_capture_active() && self.model.diff_mode() == DiffMode::SideBySide && !page.loading && page.error.is_none() {
            primary.child(div().flex().child(div().flex_1().child(locale.text(Text::DiffBefore)))
                .child(div().flex_1().child(locale.text(Text::DiffAfter))))
        } else { primary };
        let primary = primary.child(page_view(self.model.presentation_display(), "primary-page", &mut self.primary,
            palette, self.model.chat_mode(), locale, cx.entity().downgrade(), self.model.primary_focus_row(),
            self.model.presentation_display().rows.iter().map(|row| self.model.chat_match_marker(row.index)).collect(),self.model.visual_lines().to_vec(),self.model.transcript_token(),
            self.model.presentation_display().rows.iter().map(|r|if r.chat.is_some(){self.model.chat_pick(r.index)}else{None}).collect(),
            self.model.presentation_display().rows.iter().map(|r|self.model.transcript_sequence(r.index,self.model.transcript_token())).collect()));
        let primary = if plan.split_axis.is_some() { primary.flex_basis(relative(f32::from(plan.primary_share)/100.)) } else { primary };
        panes = panes.child(primary);
        if let Some(secondary) = self.model.split_display() {
            let mut controls = div().flex().gap(px(SPACE_SMALL));
            for (id, label, command) in [
                ("split-previous", locale.text(Text::Previous), SplitCommand::Previous),
                ("split-next", locale.text(Text::Next), SplitCommand::Next),
            ] {
                if let Some(action) = self.model.split_action(command) {
                    controls = controls.child(control(id, label, action, true, false, palette, cx));
                }
            }
            if self.model.workspace_active(){
                controls=controls.child(optional_control("workspace-unpin",locale.text(Text::WorkspaceUnpinDraft),self.model.split_action(SplitCommand::Close),false,palette,cx));
            }
            panes = panes.child(div().flex().flex_col().flex_1().flex_basis(relative(f32::from(100-plan.primary_share)/100.)).min_h_0().min_w_0()
                .border_1().border_color(rgb(palette.border)).p(px(SPACE))
                .child(secondary.heading_for(locale)).child(self.model.secondary_caption())
                .child(controls).child(secondary.status_for(locale))
                .child(page_view(secondary, "secondary-page", &mut self.secondary, palette, self.model.chat_mode(), locale, cx.entity().downgrade(), None, Vec::new(), Vec::new(),None,Vec::new(),Vec::new())));
        } else {
            self.secondary.clear();
        }
        let settings = div().flex().gap(px(SPACE_SMALL)).flex_wrap()
            .child(control("light", locale.text(Text::Light), Action::SetTheme(Theme::Light), true, prefs.theme == Theme::Light, palette, cx))
            .child(control("dark", locale.text(Text::Dark), Action::SetTheme(Theme::Dark), true, prefs.theme == Theme::Dark, palette, cx))
            .child(control("en", locale.text(Text::English), Action::SetLocale(Locale::En), true, prefs.locale == Locale::En, palette, cx))
            .child(control("es", locale.text(Text::Spanish), Action::SetLocale(Locale::Es), true, prefs.locale == Locale::Es, palette, cx))
            .child(control("save-session", locale.text(Text::SaveSession), Action::SaveSession, self.model.session_enabled(), false, palette, cx))
            .child(self.model.session_status())
            .child(control("layout-tools", locale.text(Text::LayoutTools), Action::Layout(LayoutCommand::ToggleTools),
                true, self.model.layout_tools_visible(), palette, cx))
            .child(control("new-window", locale.text(Text::NewWindow), Action::NewWindow, true, false, palette, cx))
            .child(control("close-window",locale.text(Text::CloseWindow),Action::RequestClose(CloseScope::Window),true,false,palette,cx))
            .child(self.model.window_notice());
        let mut notice_controls=div().flex().flex_wrap().gap(px(SPACE_SMALL));
        for spec in self.model.notification_controls(){
            notice_controls=notice_controls.child(optional_control(spec.id,locale.text(spec.label),spec.action,spec.selected,palette,cx));
        }
        let mut notification_view=div().flex().flex_col().gap(px(SPACE_SMALL))
            .child(div().flex().flex_wrap().gap(px(SPACE_SMALL)).child(self.model.notification_summary()).child(notice_controls));
        if self.model.notifications_visible(){
            let rows=self.model.notification_rows();
            notification_view=notification_view.child(locale.text(Text::NoticeLocalOnly));
            if rows.is_empty(){notification_view=notification_view.child(locale.text(Text::NoticeEmpty));}
            for row in rows{
                let spec=row.control;
                notification_view=notification_view.child(div().flex().flex_wrap().gap(px(SPACE_SMALL))
                    .child(div().text_color(rgb(if row.read{palette.muted}else{row.severity.foreground(palette)})).child(row.text))
                    .child(optional_control(spec.id,locale.text(spec.label),spec.action,spec.selected,palette,cx)));
            }
        }
        let mut close_review = div().flex().flex_col().gap(px(SPACE_SMALL));
        if self.model.close_review_scope().is_some() {
            let mut controls=div().flex().flex_wrap().gap(px(SPACE_SMALL));
            for spec in self.model.close_review_controls() {
                controls=controls.child(optional_control(spec.id,locale.text(spec.label),spec.action,spec.selected,palette,cx));
            }
            close_review = close_review.child(self.model.close_review_summary())
                .child(self.model.close_review_tabs().join(" · ")).child(controls);
        }
        let mut layout_tools = div().flex().flex_wrap().gap(px(SPACE_SMALL));
        if self.model.layout_tools_visible() {
            layout_tools = layout_tools.child(self.model.layout_status());
            for (id, label, command) in LAYOUT_CONTROLS {
                let enabled = self.model.layout_action(command).is_some();
                layout_tools = layout_tools.child(control(id, locale.text(label), Action::Layout(command), enabled, false, palette, cx));
            }
        }
        let content = div().flex().flex_col().flex_1().min_w_0().min_h_0().gap(px(SPACE)).p(px(PADDING))
            .bg(rgb(palette.surface))
            .child(div().text_xl().child(page.heading_for(locale)))
            .child(history_tabs)
            .child(history_title)
            .children(self.model.diagnostic_lines().into_iter().map(|line| div().child(line)))
            .child(div().flex().flex_wrap().gap(px(SPACE_SMALL)).children(self.model.diagnostic_controls().into_iter().map(|spec|
                optional_control(spec.id, locale.text(spec.label), spec.action, spec.selected, palette, cx))))
            .children((!self.model.git_capture_active() && !self.model.workspace_active() && !manual_pty_visible).then_some(toolbar))
            .child(div().flex().flex_wrap().gap(px(SPACE_SMALL)).children(self.model.workspace_controls().into_iter().map(|spec|
                optional_control(spec.id, locale.text(spec.label), spec.action, spec.selected, palette, cx))))
            .child(workspace_tabs)
            .children(self.model.workspace_summary().into_iter().map(|line| div().child(line)))
            .children(self.model.workspace_draft_token().is_some().then(||div().id("workspace-draft-input").track_focus(&self.editor_focus)
                .tab_index(0).p(px(SPACE_SMALL)).bg(rgb(palette.control))
                .child(locale.text(self.model.workspace_draft_hint())).child(self.model.workspace_draft_input())
                .on_mouse_down(MouseButton::Left,cx.listener(|this,_,window,_|window.focus(&this.editor_focus)))
                .on_key_down(cx.listener(Self::editor_key))))
            .child(div().flex().flex_wrap().gap(px(SPACE_SMALL)).children(self.model.git_capture_controls().into_iter().map(|spec|
                optional_control(spec.id, locale.text(spec.label), spec.action, spec.selected, palette, cx))))
            .children(self.model.git_capture_summary().into_iter().map(|line| div().child(line)))
            .child(explorer_toolbar)
            .child(chat_toolbar)
            .child(settings_toolbar)
            .children(self.model.has_active_panel_controls().then_some(panel_controls))
            .children((panel==Panel::Studio).then_some(studio_toolbar))
            .children((panel==Panel::Library).then_some(library_toolbar))
            .children((panel==Panel::Audit).then_some(audit_toolbar))
            .child(tabs)
            .child(tab_controls)
            .child(edits)
            .child(keyboard_editor)
            .child(search)
            .child(self.model.search_status_for(locale))
            .child(self.model.editor_status_for(locale))
            .child(self.model.localized_notice())
            .child(split_toolbar)
            .child(diff_toolbar)
            .child(terminal_toolbar)
            .child(self.model.diff_status())
            .child(self.model.diff_file_status())
            .child(self.model.diff_hunk_status())
            .children((!manual_pty_visible).then_some(panes))
            .child(composer);
        let details = div().flex().flex_col().gap(px(SPACE)).w(px(f32::from(plan.context_width))).flex_none().p(px(PADDING))
            .child(locale.text(Text::Context))
            .child(locale.description(panel))
            .child(format!("{}: {}", locale.text(Text::Retained), self.model.presentation_display().rows.len()))
            .child(locale.text(Text::NotMeasured))
            .child(locale.text(Text::NoProduct));
        let mut body = div().flex().flex_1().min_w_0().min_h_0().child(content);
        if plan.context_width != 0 { body = body.child(details); }
        let workspace = div().flex().flex_1().min_h_0().min_w_0().child(nav).child(body);
        let workspace = if plan.top_navigation { workspace.flex_col() } else { workspace.flex_row() };
        div().id("workbench-root").tab_group().flex().flex_col().size_full().bg(rgb(palette.canvas)).text_color(rgb(palette.text))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let k = &event.keystroke;
                if quick_navigation_shortcut(&k.key,k.modifiers.control||k.modifiers.platform,k.modifiers.shift,k.modifiers.alt) {
                    if this.dispatch(Action::OpenNavigation,cx){window.focus(&this.editor_focus);}
                    cx.stop_propagation();return;
                }
                if let Some((forward,reorder))=tab_navigation_shortcut(&k.key,k.modifiers.control||k.modifiers.platform,k.modifiers.shift,k.modifiers.alt){
                    if this.model.display().panel==Panel::Source{
                        if let Some(action)=this.model.tab_navigation_action(forward,reorder){this.dispatch(action,cx);}
                        cx.stop_propagation();return;
                    }
                }
                if k.key == "tab" && !k.modifiers.control && !k.modifiers.platform && !k.modifiers.alt {
                    if k.modifiers.shift { window.focus_prev(); } else { window.focus_next(); }
                    cx.stop_propagation();
                }
            }))
            .capture_any_mouse_down(cx.listener(|this, _, _, _| { this.model.pointer_end(); }))
            .capture_any_mouse_up(cx.listener(|this, _, _, _| { this.model.pointer_end(); }))
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, _| {
                if event.pressed_button != Some(MouseButton::Left) { this.model.pointer_end(); }
            }))
            .child(div().p(px(PADDING)).border_b_1().border_color(rgb(palette.border))
                .child(locale.text(Text::GpuiTitle)).child(settings).child(notification_view).child(layout_tools).child(close_review))
            .child(workspace)
            .child(div().p(px(SPACE)).border_t_1().border_color(rgb(palette.border))
                .child(if panel == Panel::Terminal { locale.text(Text::TerminalOnly) } else { locale.text(Text::Offline) }))
    }
}

fn window_options(model: &Model, cx: &App) -> WindowOptions {
    let bounds = model.window_size().map(|s| WindowBounds::Windowed(
        Bounds::centered(None, size(px(f32::from(s.width)), px(f32::from(s.height))), cx)));
    WindowOptions { window_bounds: bounds, ..Default::default() }
}
fn make_shell(model: Model, window: &mut Window, cx: &mut Context<Shell>) -> Shell {
    let weak = cx.entity().downgrade();
    window.on_window_should_close(cx,move |_, app| {
        weak.update(app,|shell,cx| {
            let allowed = shell.model.request_window_close();
            cx.notify();
            allowed
        }).unwrap_or(false)
    });
    cx.observe_window_activation(window, |this: &mut Shell, window, cx| {
        if !window.is_window_active() { this.cancel_native_input(cx); }
    }).detach();
    let editor_focus = cx.focus_handle().tab_index(0).tab_stop(true);
    cx.on_blur(&editor_focus, window, |this: &mut Shell, _, cx| this.cancel_native_input(cx)).detach();
    let composer_focus = cx.focus_handle().tab_index(0).tab_stop(true);
    let history_title_focus=cx.focus_handle().tab_index(0).tab_stop(true);
    let mut shell = Shell { model, editor_focus, composer_focus, history_title_focus, primary: PaneList::new(), secondary: PaneList::new(), native_token: None };
    shell.pump_read(cx);
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    {shell.pump_codex_runtime(cx);shell.pump_claude_runtime(cx);}
    shell
}

fn main() -> io::Result<()> {
    let mut model = model_from_args()?;
    model.enable_background_reads();
    let failed = Rc::new(Cell::new(false));
    let failure = Rc::clone(&failed);
    Application::new().run(move |cx: &mut App| {
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() { cx.quit(); }
        }).detach();
        let options = window_options(&model, cx);
        match cx.open_window(options, move |window, cx| cx.new(|cx| make_shell(model, window, cx))) {
            Ok(_) => cx.activate(true),
            Err(error) => {
                eprintln!("GPUI window creation failed: {error}");
                failure.set(true);
                cx.quit();
            }
        }
    });
    if failed.get() { return Err(io::Error::other("GPUI window creation failed")); }
    Ok(())
}
