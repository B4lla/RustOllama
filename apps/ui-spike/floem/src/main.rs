//! Native Floem candidate using the same read-only model and page size as GPUI.
use ai_ui_spike_common::{Action, EditCommand, FixtureQuery, Model, Panel, SplitAxis, SplitCommand, model_from_args};
use floem::{
    IntoView,
    reactive::{RwSignal, SignalWith, SignalUpdate},
    views::{Decorators, button, dyn_stack, h_stack, label, scroll, v_stack},
};
use std::io;

fn control(name: &'static str, action: Action, model: RwSignal<Model>) -> impl IntoView {
    button(name).action(move || {
        model.update(|m| { let _ = m.dispatch(action); });
    }).disabled(move || model.with(|m| match action {
        Action::Previous => !m.display().can_previous(),
        Action::Next => !m.display().can_next(),
        Action::OpenLargeSource => !m.can_open_large_source(),
        _ => false,
    }))
}

fn shell(model: Model) -> impl IntoView {
    let model = RwSignal::new(model);
    let nav = v_stack((
        label(|| "Workbench"),
        control("Overview", Action::Select(Panel::Overview), model),
        control("Chat", Action::Select(Panel::Chat), model),
        control("Explorer", Action::Select(Panel::Explorer), model),
        control("Source", Action::Select(Panel::Source), model),
        control("Changes", Action::Select(Panel::Changes), model),
        control("Terminal", Action::Select(Panel::Terminal), model),
    )).style(|s| s.width(150.).padding(8.).row_gap(4.));
    let toolbar = h_stack((
        control("Previous", Action::Previous, model),
        control("Next", Action::Next, model),
        control("Refresh", Action::Refresh, model),
        control("Large fixture", Action::OpenLargeSource, model),
    )).style(|s| s.column_gap(8.));
    let tabs = dyn_stack(
        move || model.with(|m| if m.display().panel == Panel::Source { m.tabs() } else { Vec::new() }),
        |tab| tab.clone(),
        move |tab| {
            let id = tab.id;
            let name = format!("{}{}{}", if tab.active { "• " } else { "" }, tab.name, if tab.dirty { " *" } else { "" });
            h_stack((
                button(name).action(move || model.update(|m| { let _ = m.dispatch(Action::SelectTab(id)); })),
                button("×").action(move || model.update(|m| { let _ = m.dispatch(Action::CloseTab(id)); })),
            )).style(|s| s.column_gap(4.))
        },
    ).style(|s| s.flex_row());
    let edit_button = |name, command| button(name).action(move || {
        model.update(|m| {
            if let Some(action) = m.editor_action(command) { let _ = m.dispatch(action); }
        });
    }).disabled(move || model.with(|m| m.editor_action(command).is_none()));
    let edit_toolbar = h_stack((
        edit_button("Insert fixture comment", EditCommand::Comment),
        edit_button("Undo", EditCommand::Undo),
        edit_button("Redo", EditCommand::Redo),
        edit_button("Discard edits", EditCommand::Discard),
    )).style(|s| s.column_gap(4.));
    fn search_button(name: &'static str, action: fn(&Model) -> Option<Action>, model: RwSignal<Model>) -> impl IntoView {
        button(name).action(move || model.update(|m| {
            if let Some(action) = action(m) { let _ = m.dispatch(action); }
        })).disabled(move || model.with(|m| action(m).is_none()))
    }
    let find_toolbar = v_stack((
        h_stack((
            search_button("Find fixture", |m| m.find_action(FixtureQuery::Fixture), model),
            search_button("Find edit", |m| m.find_action(FixtureQuery::Comment), model),
            search_button("Find const", |m| m.find_action(FixtureQuery::Const), model),
            search_button("Clear find", Model::clear_find_action, model),
        )).style(|s| s.column_gap(4.)),
        h_stack((
            search_button("Previous match", |m| m.match_action(false), model),
            search_button("Next match", |m| m.match_action(true), model),
            search_button("First line", |m| m.edge_line_action(false), model),
            search_button("Last line", |m| m.edge_line_action(true), model),
        )).style(|s| s.column_gap(4.)),
        label(move || model.with(|m| m.search_status())),
    )).style(|s| s.row_gap(4.));
    let split_toolbar = h_stack((
        search_button("Side by side", |m| m.split_axis_action(SplitAxis::SideBySide), model),
        search_button("Stacked", |m| m.split_axis_action(SplitAxis::Stacked), model),
        search_button("Pin active", |m| m.split_action(SplitCommand::PinActive), model),
        search_button("Swap panes", |m| m.split_action(SplitCommand::Swap), model),
        search_button("Close split", |m| m.split_action(SplitCommand::Close), model),
    )).style(|s| s.column_gap(4.));
    let rows = dyn_stack(
        move || model.with(|m| m.display().rows.clone()),
        |row| row.clone(),
        move |row| {
            if let Some(action) = row.action {
                button(row.text).action(move || {
                    model.update(|m| { let _ = m.dispatch(action); });
                }).style(|s| s.padding(8.)).into_any()
            } else {
                label(move || row.text.clone()).style(|s| s.padding(8.)).into_any()
            }
        },
    ).style(|s| s.flex_col().width_full());
    let secondary_rows = dyn_stack(
        move || model.with(|m| m.split_display().map_or_else(Vec::new, |p| p.rows.clone())),
        |row| row.clone(),
        |row| label(move || row.text.clone()).style(|s| s.padding(8.)),
    ).style(|s| s.flex_col().width_full());
    let secondary = v_stack((
        label(move || model.with(|m| m.split_display().map_or_else(String::new, |p| p.heading()))),
        label(|| "Pinned preview · read-only"),
        h_stack((
            search_button("Previous", |m| m.split_action(SplitCommand::Previous), model),
            search_button("Next", |m| m.split_action(SplitCommand::Next), model),
        )).style(|s| s.column_gap(4.)),
        label(move || model.with(|m| m.split_display().map_or_else(String::new, |p| p.status()))),
        scroll(secondary_rows).style(|s| s.flex_grow(1.).min_height(0.).width_full()),
    )).style(move |s| {
        let s = s.flex_grow(1.).min_width(0.).min_height(0.).padding(8.);
        if model.with(|m| m.split_axis().is_none()) { s.hide() } else { s }
    });
    let primary = v_stack((
        label(move || model.with(|m| m.display().status())),
        scroll(rows).style(|s| s.flex_grow(1.).min_height(0.).width_full()),
    )).style(|s| s.flex_grow(1.).min_width(0.).min_height(0.));
    let panes = h_stack((primary, secondary)).style(move |s| {
        let s = s.flex_grow(1.).min_width(0.).min_height(0.).width_full().row_gap(8.).column_gap(8.);
        if model.with(|m| m.split_axis()) == Some(SplitAxis::Stacked) { s.flex_col() }
        else { s.flex_row() }
    });
    let content = v_stack((
        label(move || model.with(|m| m.display().heading())).style(|s| s.font_size(20.)),
        toolbar,
        tabs,
        edit_toolbar,
        find_toolbar,
        label(move || model.with(|m| m.editor_status())),
        label(move || model.with(|m| m.editor_notice().to_owned())),
        split_toolbar,
        panes,
    )).style(|s| s.flex_grow(1.).min_width(0.).min_height(0.).padding(12.).row_gap(8.));
    let details = v_stack((
        label(|| "Context / fixture"),
        label(move || model.with(|m| m.display().panel.description())),
        label(move || model.with(|m| format!("Rows retained: {}", m.display().rows.len()))),
        label(|| "Tokens / GPU / usage: not measured"),
        label(|| "No product actions enabled"),
    )).style(|s| s.width(205.).padding(12.).row_gap(8.));
    v_stack((
        label(|| "Rust AI · Floem candidate · synthetic fixtures").style(|s| s.padding(12.)),
        h_stack((nav, content, details)).style(|s| s.flex_grow(1.).min_height(0.).width_full()),
        label(move || if model.with(|m| m.display().panel) == Panel::Terminal {
            "Terminal playback only"
        } else { "Offline · memory-only laboratory" }).style(|s| s.padding(8.)),
    )).style(|s| s.width_full().height_full())
}

fn main() -> io::Result<()> {
    let model = model_from_args()?;
    floem::launch(move || shell(model));
    Ok(())
}
