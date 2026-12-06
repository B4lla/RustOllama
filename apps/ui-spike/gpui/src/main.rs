//! Native GPUI candidate, no product connection and no background services.
use ai_ui_spike_common::{Action, Display, EditCommand, FixtureQuery, Model, PANELS, Panel, SplitAxis, SplitCommand, model_from_args};
use gpui::{App, Application, Context, Window, WindowOptions, div, prelude::*, px, rgb};
use std::{cell::Cell, io, rc::Rc};

struct Shell { model: Model }

fn control(id: &'static str, label: &'static str, action: Action, enabled: bool,
    selected: bool, cx: &mut Context<Shell>) -> impl IntoElement + use<> {
    let button = div().id(id).px_3().py_2().rounded_md()
        .bg(rgb(if selected { 0xddd8d1 } else { 0xf0eeeb }))
        .text_color(rgb(if enabled { 0x272727 } else { 0x929292 })).child(label);
    if enabled {
        button.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
            if this.model.dispatch(action) { cx.notify(); }
        }))
    } else { button }
}

fn page_view(page: &Display, id: &'static str, cx: &mut Context<Shell>) -> impl IntoElement + use<> {
    div().id(id).flex().flex_col().flex_1().min_w_0().min_h_0().overflow_y_scroll().gap_1()
        .children(page.rows.iter().map(|row| {
            let item = div().id(("fixture-row", row.index)).p_2().border_b_1()
                .border_color(rgb(0xece9e5)).child(row.text.clone());
            if let Some(action) = row.action {
                item.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                    if this.model.dispatch(action) { cx.notify(); }
                }))
            } else { item }
        }))
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = self.model.display();
        let panel = page.panel;
        let nav = div().flex().flex_col().gap_1().w(px(150.)).p_2()
            .child("Workbench")
            .children(PANELS.into_iter().map(|p| control(p.label(), p.label(),
                Action::Select(p), true, panel == p, cx)));
        let toolbar = div().flex().gap_2().items_center()
            .child(control("previous", "Previous", Action::Previous, page.can_previous(), false, cx))
            .child(control("next", "Next", Action::Next, page.can_next(), false, cx))
            .child(control("refresh", "Refresh", Action::Refresh, true, false, cx))
            .child(control("large-source", "Large fixture", Action::OpenLargeSource,
                self.model.can_open_large_source(), false, cx));
        let mut tabs = div().flex().gap_1().flex_wrap();
        if panel == Panel::Source {
            for tab in self.model.tabs() {
                let id = tab.id;
                let label = format!("{}{}", tab.name, if tab.dirty { " *" } else { "" });
                tabs = tabs.child(div().flex().gap_1().items_center()
                    .child(div().id(("tab", id as usize)).p_2()
                        .bg(rgb(if tab.active { 0xddd8d1 } else { 0xf0eeeb }))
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
        let mut edits = div().flex().gap_1().flex_wrap();
        for (id, label, command) in [
            ("comment", "Insert fixture comment", EditCommand::Comment),
            ("undo", "Undo", EditCommand::Undo), ("redo", "Redo", EditCommand::Redo),
            ("discard", "Discard edits", EditCommand::Discard),
        ] {
            if let Some(action) = self.model.editor_action(command) {
                edits = edits.child(control(id, label, action, true, false, cx));
            }
        }
        let mut search = div().flex().gap_1().flex_wrap();
        for (id, label, action) in [
            ("find-fixture", "Find fixture", self.model.find_action(FixtureQuery::Fixture)),
            ("find-comment", "Find edit", self.model.find_action(FixtureQuery::Comment)),
            ("find-const", "Find const", self.model.find_action(FixtureQuery::Const)),
            ("previous-match", "Previous match", self.model.match_action(false)),
            ("next-match", "Next match", self.model.match_action(true)),
            ("clear-find", "Clear find", self.model.clear_find_action()),
            ("first-line", "First line", self.model.edge_line_action(false)),
            ("last-line", "Last line", self.model.edge_line_action(true)),
        ] {
            if let Some(action) = action {
                search = search.child(control(id, label, action, true, false, cx));
            }
        }
        let mut split_toolbar = div().flex().gap_1().flex_wrap();
        for (id, label, action) in [
            ("split-side", "Side by side", self.model.split_axis_action(SplitAxis::SideBySide)),
            ("split-stack", "Stacked", self.model.split_axis_action(SplitAxis::Stacked)),
            ("split-pin", "Pin active", self.model.split_action(SplitCommand::PinActive)),
            ("split-swap", "Swap panes", self.model.split_action(SplitCommand::Swap)),
            ("split-close", "Close split", self.model.split_action(SplitCommand::Close)),
        ] {
            if let Some(action) = action {
                split_toolbar = split_toolbar.child(control(id, label, action, true, false, cx));
            }
        }
        let mut panes = div().flex().flex_1().min_h_0().min_w_0().gap_2();
        if self.model.split_axis() == Some(SplitAxis::Stacked) { panes = panes.flex_col(); }
        let primary = div().flex().flex_col().flex_1().min_h_0().min_w_0()
            .child(page.status()).child(page_view(page, "primary-page", cx));
        panes = panes.child(primary);
        if let Some(secondary) = self.model.split_display() {
            let mut controls = div().flex().gap_1();
            for (id, label, command) in [
                ("split-previous", "Previous", SplitCommand::Previous),
                ("split-next", "Next", SplitCommand::Next),
            ] {
                if let Some(action) = self.model.split_action(command) {
                    controls = controls.child(control(id, label, action, true, false, cx));
                }
            }
            panes = panes.child(div().flex().flex_col().flex_1().min_h_0().min_w_0()
                .border_1().border_color(rgb(0xe4e0db)).p_2()
                .child(secondary.heading()).child("Pinned preview · read-only")
                .child(controls).child(secondary.status())
                .child(page_view(secondary, "secondary-page", cx)));
        }
        let content = div().flex().flex_col().flex_1().min_w_0().min_h_0().gap_2().p_3()
            .bg(rgb(0xffffff))
            .child(div().text_xl().child(page.heading()))
            .child(toolbar)
            .child(tabs)
            .child(edits)
            .child(search)
            .child(self.model.search_status())
            .child(self.model.editor_status())
            .child(self.model.editor_notice().to_owned())
            .child(split_toolbar)
            .child(panes);
        let details = div().flex().flex_col().gap_2().w(px(205.)).p_3()
            .child("Context / fixture")
            .child(panel.description())
            .child(format!("Rows retained: {}", page.rows.len()))
            .child("Tokens / GPU / usage: not measured")
            .child("No product actions enabled");
        div().flex().flex_col().size_full().bg(rgb(0xf7f6f4)).text_color(rgb(0x272727))
            .child(div().p_3().border_b_1().border_color(rgb(0xe4e0db))
                .child("Rust AI · GPUI candidate · synthetic fixtures"))
            .child(div().flex().flex_1().min_h_0().child(nav).child(content).child(details))
            .child(div().p_2().border_t_1().border_color(rgb(0xe4e0db))
                .child(if panel == Panel::Terminal { "Terminal playback only" } else { "Offline · memory-only laboratory" }))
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
