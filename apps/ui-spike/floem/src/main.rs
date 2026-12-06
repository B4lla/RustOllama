//! Native Floem candidate using the same read-only model and page size as GPUI.
use ai_ui_spike_common::{Action, DiffKind, DiffJump, EditCommand, FixtureQuery, Model, Panel, SplitAxis, SplitCommand, Locale, Theme, Text, SPACE_SMALL, SPACE, PADDING, NAV_WIDTH, CONTEXT_WIDTH, CONTROL_RADIUS, model_from_args};
use floem::{
    IntoView,
    prelude::Color,
    reactive::{RwSignal, SignalWith, SignalUpdate},
    views::{Decorators, button, dyn_stack, h_stack, label, scroll, v_stack},
};
use std::io;

fn color(rgb: u32) -> Color {
    Color::rgb8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}
fn control(name: Text, action: Action, model: RwSignal<Model>) -> impl IntoView {
    button(label(move || model.with(|m| m.text(name)))).action(move || {
        model.update(|m| { let _ = m.dispatch(action); });
    }).disabled(move || model.with(|m| match action {
        Action::Previous => !m.display().can_previous(),
        Action::Next => !m.display().can_next(),
        Action::OpenLargeSource => !m.can_open_large_source(),
        _ => false,
    })).style(move |s| {
        let (p, selected) = model.with(|m| (m.palette(), match action {
            Action::Select(panel) => m.display().panel == panel,
            Action::SetTheme(theme) => m.preferences().theme == theme,
            Action::SetLocale(locale) => m.locale() == locale,
            _ => false,
        }));
        s.background(color(if selected { p.selected } else { p.control })).color(color(p.text))
            .border_color(color(p.border)).border_radius(CONTROL_RADIUS as f64).padding(SPACE_SMALL as f64)
            .disabled(|s| s.color(color(p.disabled)))
    })
}

fn shell(model: Model) -> impl IntoView {
    let model = RwSignal::new(model);
    let nav = v_stack((
        label(move || model.with(|m| m.text(Text::Workbench))),
        control(Text::Overview, Action::Select(Panel::Overview), model),
        control(Text::Chat, Action::Select(Panel::Chat), model),
        control(Text::Explorer, Action::Select(Panel::Explorer), model),
        control(Text::Source, Action::Select(Panel::Source), model),
        control(Text::Changes, Action::Select(Panel::Changes), model),
        control(Text::Terminal, Action::Select(Panel::Terminal), model),
    )).style(|s| s.width(NAV_WIDTH as f64).padding(SPACE as f64).row_gap(SPACE_SMALL as f64));
    let toolbar = h_stack((
        control(Text::Previous, Action::Previous, model),
        control(Text::Next, Action::Next, model),
        control(Text::Refresh, Action::Refresh, model),
        control(Text::LargeFixture, Action::OpenLargeSource, model),
    )).style(|s| s.column_gap(SPACE as f64));
    let tabs = dyn_stack(
        move || model.with(|m| if m.display().panel == Panel::Source { m.tabs() } else { Vec::new() }),
        |tab| tab.clone(),
        move |tab| {
            let id = tab.id;
            let name = format!("{}{}{}", if tab.active { "• " } else { "" }, tab.name, if tab.dirty { " *" } else { "" });
            h_stack((
                button(name).action(move || model.update(|m| { let _ = m.dispatch(Action::SelectTab(id)); }))
                    .style(move |s| { let p = model.with(|m| m.palette()); s.background(color(if tab.active { p.selected } else { p.control })).color(color(p.text)).border_color(color(p.border)) }),
                button(label(move || model.with(|m| m.text(Text::CloseTab)))).action(move || model.update(|m| { let _ = m.dispatch(Action::CloseTab(id)); }))
                    .style(move |s| { let p = model.with(|m| m.palette()); s.background(color(p.control)).color(color(p.text)).border_color(color(p.border)) }),
            )).style(|s| s.column_gap(SPACE_SMALL as f64))
        },
    ).style(|s| s.flex_row());
    let edit_button = |name: Text, command| button(label(move || model.with(|m| m.text(name)))).action(move || {
        model.update(|m| {
            if let Some(action) = m.editor_action(command) { let _ = m.dispatch(action); }
        });
    }).disabled(move || model.with(|m| m.editor_action(command).is_none())).style(move |s| {
        let p = model.with(|m| m.palette());
        s.background(color(p.control)).color(color(p.text)).border_color(color(p.border))
            .border_radius(CONTROL_RADIUS as f64).padding(SPACE_SMALL as f64).disabled(|s| s.color(color(p.disabled)))
    });
    let edit_toolbar = h_stack((
        edit_button(Text::Comment, EditCommand::Comment),
        edit_button(Text::Undo, EditCommand::Undo),
        edit_button(Text::Redo, EditCommand::Redo),
        edit_button(Text::Discard, EditCommand::Discard),
    )).style(|s| s.column_gap(SPACE_SMALL as f64));
    fn search_button(name: Text, action: fn(&Model) -> Option<Action>, model: RwSignal<Model>) -> impl IntoView {
        button(label(move || model.with(|m| m.text(name)))).action(move || model.update(|m| {
            if let Some(action) = action(m) { let _ = m.dispatch(action); }
        })).disabled(move || model.with(|m| action(m).is_none())).style(move |s| {
            let p = model.with(|m| m.palette());
            s.background(color(p.control)).color(color(p.text)).border_color(color(p.border))
                .border_radius(CONTROL_RADIUS as f64).padding(SPACE_SMALL as f64).disabled(|s| s.color(color(p.disabled)))
        })
    }
    let find_toolbar = v_stack((
        h_stack((
            search_button(Text::FindFixture, |m| m.find_action(FixtureQuery::Fixture), model),
            search_button(Text::FindEdit, |m| m.find_action(FixtureQuery::Comment), model),
            search_button(Text::FindConst, |m| m.find_action(FixtureQuery::Const), model),
            search_button(Text::ClearFind, Model::clear_find_action, model),
        )).style(|s| s.column_gap(SPACE_SMALL as f64)),
        h_stack((
            search_button(Text::PreviousMatch, |m| m.match_action(false), model),
            search_button(Text::NextMatch, |m| m.match_action(true), model),
            search_button(Text::FirstLine, |m| m.edge_line_action(false), model),
            search_button(Text::LastLine, |m| m.edge_line_action(true), model),
        )).style(|s| s.column_gap(SPACE_SMALL as f64)),
        label(move || model.with(|m| m.search_status_for(m.locale()))),
    )).style(|s| s.row_gap(SPACE_SMALL as f64));
    let split_toolbar = h_stack((
        search_button(Text::SideBySide, |m| m.split_axis_action(SplitAxis::SideBySide), model),
        search_button(Text::Stacked, |m| m.split_axis_action(SplitAxis::Stacked), model),
        search_button(Text::PinActive, |m| m.split_action(SplitCommand::PinActive), model),
        search_button(Text::SwapPanes, |m| m.split_action(SplitCommand::Swap), model),
        search_button(Text::CloseSplit, |m| m.split_action(SplitCommand::Close), model),
    )).style(|s| s.column_gap(SPACE_SMALL as f64));
    let diff_toolbar = v_stack((
        h_stack((
            search_button(Text::PrevBlock, |m| m.diff_action(DiffJump::PreviousBlock), model),
            search_button(Text::NextBlock, |m| m.diff_action(DiffJump::NextBlock), model),
            search_button(Text::PrevHunk, |m| m.diff_action(DiffJump::PreviousHunk), model),
            search_button(Text::NextHunk, |m| m.diff_action(DiffJump::NextHunk), model),
        )).style(|s| s.column_gap(SPACE_SMALL as f64)),
        label(move || model.with(|m| m.diff_status())),
    )).style(move |s| if model.with(|m| m.display().panel == Panel::Changes) { s } else { s.hide() });
    let rows = dyn_stack(
        move || model.with(|m| m.display().rows.clone()),
        |row| row.clone(),
        move |row| {
            if let Some(action) = row.action {
                button(row.text).action(move || {
                    model.update(|m| { let _ = m.dispatch(action); });
                }).style(move |s| { let p = model.with(|m| m.palette()); s.padding(SPACE as f64).background(color(p.surface)).color(color(p.text)).border_color(color(p.border)) }).into_any()
            } else if let Some(spans) = row.terminal {
                dyn_stack(
                    move || spans.iter().cloned().enumerate().collect::<Vec<_>>(),
                    |(index, _)| *index,
                    move |(_, span)| {
                        let foreground = span.color;
                        label(move || span.text.clone()).style(move |s| {
                            let p = model.with(|m| m.palette());
                            s.color(color(foreground.foreground(p)))
                        })
                    },
                ).style(move |s| {
                    let p = model.with(|m| m.palette());
                    s.flex_row().padding(SPACE as f64).background(color(p.surface))
                }).into_any()
            } else {
                let kind = row.diff.map(|d| d.kind);
                label(move || row.text.clone()).style(move |s| {
                    let p = model.with(|m| m.palette());
                    let (bg, fg) = match kind {
                        Some(DiffKind::Added) => (p.added_bg, p.added),
                        Some(DiffKind::Removed) => (p.removed_bg, p.removed),
                        Some(DiffKind::Hunk | DiffKind::Header | DiffKind::Marker) => (p.control, p.muted),
                        _ => (p.surface, p.text),
                    };
                    s.padding(SPACE as f64).background(color(bg)).color(color(fg))
                }).into_any()
            }
        },
    ).style(|s| s.flex_col().width_full());
    let secondary_rows = dyn_stack(
        move || model.with(|m| m.split_display().map_or_else(Vec::new, |p| p.rows.clone())),
        |row| row.clone(),
        |row| label(move || row.text.clone()).style(|s| s.padding(SPACE as f64)),
    ).style(|s| s.flex_col().width_full());
    let secondary = v_stack((
        label(move || model.with(|m| m.split_display().map_or_else(String::new, |p| p.heading_for(m.locale())))),
        label(move || model.with(|m| m.text(Text::PinnedPreview))),
        h_stack((
            search_button(Text::Previous, |m| m.split_action(SplitCommand::Previous), model),
            search_button(Text::Next, |m| m.split_action(SplitCommand::Next), model),
        )).style(|s| s.column_gap(SPACE_SMALL as f64)),
        label(move || model.with(|m| m.split_display().map_or_else(String::new, |p| p.status_for(m.locale())))),
        scroll(secondary_rows).style(|s| s.flex_grow(1.).min_height(0.).width_full()),
    )).style(move |s| {
        let s = s.flex_grow(1.).min_width(0.).min_height(0.).padding(SPACE as f64);
        if model.with(|m| m.split_axis().is_none()) { s.hide() } else { s }
    });
    let primary = v_stack((
        label(move || model.with(|m| m.display().status_for(m.locale()))),
        scroll(rows).style(|s| s.flex_grow(1.).min_height(0.).width_full()),
    )).style(|s| s.flex_grow(1.).min_width(0.).min_height(0.));
    let panes = h_stack((primary, secondary)).style(move |s| {
        let s = s.flex_grow(1.).min_width(0.).min_height(0.).width_full().row_gap(SPACE as f64).column_gap(SPACE as f64);
        if model.with(|m| m.split_axis()) == Some(SplitAxis::Stacked) { s.flex_col() }
        else { s.flex_row() }
    });
    let content = v_stack((
        label(move || model.with(|m| m.display().heading_for(m.locale()))).style(|s| s.font_size(20.)),
        toolbar,
        tabs,
        edit_toolbar,
        find_toolbar,
        label(move || model.with(|m| m.editor_status_for(m.locale()))),
        label(move || model.with(|m| m.localized_notice())),
        split_toolbar,
        diff_toolbar,
        panes,
    )).style(move |s| {
        let p = model.with(|m| m.palette());
        s.flex_grow(1.).min_width(0.).min_height(0.).padding(PADDING as f64).row_gap(SPACE as f64).background(color(p.surface))
    });
    let details = v_stack((
        label(move || model.with(|m| m.text(Text::Context))),
        label(move || model.with(|m| m.locale().description(m.display().panel))),
        label(move || model.with(|m| format!("{}: {}", m.text(Text::Retained), m.display().rows.len()))),
        label(move || model.with(|m| m.text(Text::NotMeasured))),
        label(move || model.with(|m| m.text(Text::NoProduct))),
    )).style(|s| s.width(CONTEXT_WIDTH as f64).padding(PADDING as f64).row_gap(SPACE as f64));
    v_stack((
        h_stack((
            label(move || model.with(|m| m.text(Text::FloemTitle))),
            control(Text::Light, Action::SetTheme(Theme::Light), model),
            control(Text::Dark, Action::SetTheme(Theme::Dark), model),
            control(Text::English, Action::SetLocale(Locale::En), model),
            control(Text::Spanish, Action::SetLocale(Locale::Es), model),
        )).style(|s| s.padding(PADDING as f64).column_gap(SPACE_SMALL as f64)),
        h_stack((nav, content, details)).style(|s| s.flex_grow(1.).min_height(0.).width_full()),
        label(move || model.with(|m| m.text(if m.display().panel == Panel::Terminal {
            Text::TerminalOnly
        } else { Text::Offline }))).style(|s| s.padding(SPACE as f64)),
    )).style(move |s| {
        let p = model.with(|m| m.palette());
        s.width_full().height_full().background(color(p.canvas)).color(color(p.text))
    })
}

fn main() -> io::Result<()> {
    let model = model_from_args()?;
    floem::launch(move || shell(model));
    Ok(())
}
