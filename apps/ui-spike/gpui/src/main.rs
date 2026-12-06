//! Native GPUI candidate, no product connection and no background services.
use ai_ui_spike_common::{Action, Model, PANELS, Panel, model_from_args};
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
        let content = div().flex().flex_col().flex_1().min_w_0().min_h_0().gap_2().p_3()
            .bg(rgb(0xffffff))
            .child(div().text_xl().child(page.heading()))
            .child(toolbar)
            .child(page.status())
            .child(div().id((panel.label(), page.start)).flex().flex_col().flex_1().min_h_0()
                .overflow_y_scroll().gap_1()
                .children(page.rows.iter().map(|row| {
                    let item = div().id(("fixture-row", row.index)).p_2().border_b_1()
                        .border_color(rgb(0xece9e5)).child(row.text.clone());
                    if let Some(action) = row.action {
                        item.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                            if this.model.dispatch(action) { cx.notify(); }
                        }))
                    } else { item }
                })));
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
                .child(if panel == Panel::Terminal { "Terminal playback only" } else { "Offline · read-only laboratory" }))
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
