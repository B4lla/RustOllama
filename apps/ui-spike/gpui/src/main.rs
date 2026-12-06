//! Native GPUI candidate, no product connection and no background services.
use ai_ui_spike_common::{Action, DiffKind, DiffJump, Display, EditCommand, FixtureQuery, Model, PANELS, Panel, SplitAxis, SplitCommand, Locale, Theme, Text, Palette, SPACE_SMALL, SPACE, PADDING, NAV_WIDTH, CONTEXT_WIDTH, CONTROL_RADIUS, model_from_args};
use gpui::{App, Application, Context, Window, WindowOptions, div, prelude::*, px, rgb};
use std::{cell::Cell, io, rc::Rc};

struct Shell { model: Model }

fn control(id: &'static str, label: &'static str, action: Action, enabled: bool,
    selected: bool, palette: Palette, cx: &mut Context<Shell>) -> impl IntoElement + use<> {
    let button = div().id(id).px(px(PADDING)).py(px(SPACE_SMALL)).rounded(px(CONTROL_RADIUS))
        .bg(rgb(if selected { palette.selected } else { palette.control }))
        .text_color(rgb(if enabled { palette.text } else { palette.disabled })).child(label);
    if enabled {
        button.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
            if this.model.dispatch(action) { cx.notify(); }
        }))
    } else { button }
}

fn page_view(page: &Display, id: &'static str, palette: Palette, cx: &mut Context<Shell>) -> impl IntoElement + use<> {
    div().id(id).flex().flex_col().flex_1().min_w_0().min_h_0().overflow_y_scroll().gap(px(SPACE_SMALL))
        .children(page.rows.iter().map(|row| {
            let (bg, fg) = match row.diff.map(|d| d.kind) {
                Some(DiffKind::Added) => (palette.added_bg, palette.added),
                Some(DiffKind::Removed) => (palette.removed_bg, palette.removed),
                Some(DiffKind::Hunk | DiffKind::Header | DiffKind::Marker) => (palette.control, palette.muted),
                _ => (palette.surface, palette.text),
            };
            let item = div().id(("fixture-row", row.index)).p(px(SPACE)).border_b_1()
                .border_color(rgb(palette.border)).bg(rgb(bg)).text_color(rgb(fg));
            let item = if let Some(spans) = &row.terminal {
                item.child(div().flex().children(spans.iter().map(|span| {
                    div().text_color(rgb(span.color.foreground(palette))).child(span.text.clone())
                })))
            } else { item.child(row.text.clone()) };
            if let Some(action) = row.action {
                item.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                    if this.model.dispatch(action) { cx.notify(); }
                }))
            } else { item }
        }))
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let locale = self.model.locale();
        let palette = self.model.palette();
        let prefs = self.model.preferences();
        let page = self.model.display();
        let panel = page.panel;
        let nav = div().flex().flex_col().gap(px(SPACE_SMALL)).w(px(NAV_WIDTH)).p(px(SPACE))
            .child(locale.text(Text::Workbench))
            .children(PANELS.into_iter().map(|p| control(p.label(), locale.panel(p),
                Action::Select(p), true, panel == p, palette, cx)));
        let toolbar = div().flex().gap(px(SPACE)).items_center()
            .child(control("previous", locale.text(Text::Previous), Action::Previous, page.can_previous(), false, palette, cx))
            .child(control("next", locale.text(Text::Next), Action::Next, page.can_next(), false, palette, cx))
            .child(control("refresh", locale.text(Text::Refresh), Action::Refresh, true, false, palette, cx))
            .child(control("large-source", locale.text(Text::LargeFixture), Action::OpenLargeSource,
                self.model.can_open_large_source(), false, palette, cx));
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
                            if this.model.dispatch(Action::SelectTab(id)) { cx.notify(); }
                        })))
                    .child(div().id(("close-tab", id as usize)).p_1().cursor_pointer().child("×")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.model.dispatch(Action::CloseTab(id)) { cx.notify(); }
                        }))));
            }
        }
        let mut edits = div().flex().gap(px(SPACE_SMALL)).flex_wrap();
        for (id, label, command) in [
            ("comment", locale.text(Text::Comment), EditCommand::Comment),
            ("undo", locale.text(Text::Undo), EditCommand::Undo), ("redo", locale.text(Text::Redo), EditCommand::Redo),
            ("discard", locale.text(Text::Discard), EditCommand::Discard),
        ] {
            if let Some(action) = self.model.editor_action(command) {
                edits = edits.child(control(id, label, action, true, false, palette, cx));
            }
        }
        let mut search = div().flex().gap(px(SPACE_SMALL)).flex_wrap();
        for (id, label, action) in [
            ("find-fixture", locale.text(Text::FindFixture), self.model.find_action(FixtureQuery::Fixture)),
            ("find-comment", locale.text(Text::FindEdit), self.model.find_action(FixtureQuery::Comment)),
            ("find-const", locale.text(Text::FindConst), self.model.find_action(FixtureQuery::Const)),
            ("previous-match", locale.text(Text::PreviousMatch), self.model.match_action(false)),
            ("next-match", locale.text(Text::NextMatch), self.model.match_action(true)),
            ("clear-find", locale.text(Text::ClearFind), self.model.clear_find_action()),
            ("first-line", locale.text(Text::FirstLine), self.model.edge_line_action(false)),
            ("last-line", locale.text(Text::LastLine), self.model.edge_line_action(true)),
        ] {
            if let Some(action) = action {
                search = search.child(control(id, label, action, true, false, palette, cx));
            }
        }
        let mut split_toolbar = div().flex().gap(px(SPACE_SMALL)).flex_wrap();
        for (id, label, action) in [
            ("split-side", locale.text(Text::SideBySide), self.model.split_axis_action(SplitAxis::SideBySide)),
            ("split-stack", locale.text(Text::Stacked), self.model.split_axis_action(SplitAxis::Stacked)),
            ("split-pin", locale.text(Text::PinActive), self.model.split_action(SplitCommand::PinActive)),
            ("split-swap", locale.text(Text::SwapPanes), self.model.split_action(SplitCommand::Swap)),
            ("split-close", locale.text(Text::CloseSplit), self.model.split_action(SplitCommand::Close)),
        ] {
            if let Some(action) = action {
                split_toolbar = split_toolbar.child(control(id, label, action, true, false, palette, cx));
            }
        }
        let mut diff_toolbar = div().flex().gap(px(SPACE_SMALL)).flex_wrap();
        if panel == Panel::Changes {
            for (id, label, command) in [
                ("prev-block", Text::PrevBlock, DiffJump::PreviousBlock),
                ("next-block", Text::NextBlock, DiffJump::NextBlock),
                ("prev-hunk", Text::PrevHunk, DiffJump::PreviousHunk),
                ("next-hunk", Text::NextHunk, DiffJump::NextHunk),
            ] {
                if let Some(action) = self.model.diff_action(command) {
                    diff_toolbar = diff_toolbar.child(control(id, locale.text(label), action, true, false, palette, cx));
                }
            }
        }
        let mut panes = div().flex().flex_1().min_h_0().min_w_0().gap(px(SPACE));
        if self.model.split_axis() == Some(SplitAxis::Stacked) { panes = panes.flex_col(); }
        let primary = div().flex().flex_col().flex_1().min_h_0().min_w_0()
            .child(page.status_for(locale)).child(page_view(page, "primary-page", palette, cx));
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
            panes = panes.child(div().flex().flex_col().flex_1().min_h_0().min_w_0()
                .border_1().border_color(rgb(palette.border)).p(px(SPACE))
                .child(secondary.heading_for(locale)).child(locale.text(Text::PinnedPreview))
                .child(controls).child(secondary.status_for(locale))
                .child(page_view(secondary, "secondary-page", palette, cx)));
        }
        let settings = div().flex().gap(px(SPACE_SMALL)).flex_wrap()
            .child(control("light", locale.text(Text::Light), Action::SetTheme(Theme::Light), true, prefs.theme == Theme::Light, palette, cx))
            .child(control("dark", locale.text(Text::Dark), Action::SetTheme(Theme::Dark), true, prefs.theme == Theme::Dark, palette, cx))
            .child(control("en", locale.text(Text::English), Action::SetLocale(Locale::En), true, prefs.locale == Locale::En, palette, cx))
            .child(control("es", locale.text(Text::Spanish), Action::SetLocale(Locale::Es), true, prefs.locale == Locale::Es, palette, cx));
        let content = div().flex().flex_col().flex_1().min_w_0().min_h_0().gap(px(SPACE)).p(px(PADDING))
            .bg(rgb(palette.surface))
            .child(div().text_xl().child(page.heading_for(locale)))
            .child(toolbar)
            .child(tabs)
            .child(edits)
            .child(search)
            .child(self.model.search_status_for(locale))
            .child(self.model.editor_status_for(locale))
            .child(self.model.localized_notice())
            .child(split_toolbar)
            .child(diff_toolbar)
            .child(self.model.diff_status())
            .child(panes);
        let details = div().flex().flex_col().gap(px(SPACE)).w(px(CONTEXT_WIDTH)).p(px(PADDING))
            .child(locale.text(Text::Context))
            .child(locale.description(panel))
            .child(format!("{}: {}", locale.text(Text::Retained), page.rows.len()))
            .child(locale.text(Text::NotMeasured))
            .child(locale.text(Text::NoProduct));
        div().flex().flex_col().size_full().bg(rgb(palette.canvas)).text_color(rgb(palette.text))
            .child(div().p(px(PADDING)).border_b_1().border_color(rgb(palette.border))
                .child(locale.text(Text::GpuiTitle)).child(settings))
            .child(div().flex().flex_1().min_h_0().child(nav).child(content).child(details))
            .child(div().p(px(SPACE)).border_t_1().border_color(rgb(palette.border))
                .child(if panel == Panel::Terminal { locale.text(Text::TerminalOnly) } else { locale.text(Text::Offline) }))
    }
}

fn main() -> io::Result<()> {
    let model = model_from_args()?;
    let failed = Rc::new(Cell::new(false));
    let failure = Rc::clone(&failed);
    Application::new().run(move |cx: &mut App| {
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() { cx.quit(); }
        }).detach();
        match cx.open_window(WindowOptions::default(), move |_, cx| cx.new(|_| Shell { model })) {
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
