#![windows_subsystem = "windows"]
#[path = "../../chat.rs"]
mod chat;

use chat::{Direction, FixtureChat, Row};
use gpui::{
    AccessibleAction, App, Bounds, ClipboardItem, Context, FocusHandle, Render, Role, ScrollHandle,
    TitlebarOptions, Window, WindowBounds, WindowOptions, div, prelude::*, px, rgba, size,
};
use std::io;

struct Probe {
    chat: FixtureChat,
    focus: FocusHandle,
    scroll: ScrollHandle,
    error: Option<String>,
}

impl Probe {
    fn turn(&mut self, direction: Direction, window: &mut Window, cx: &mut Context<Self>) {
        match self.chat.turn(direction) {
            Ok(false) => return,
            Ok(true) => {
                self.error = None;
                self.scroll.set_offset(Default::default());
                window.set_window_title(&format!("F00a GPUI | {}", self.chat.caption()));
            }
            Err(error) => self.error = Some(error.to_string()),
        }
        cx.notify();
    }

    fn button(
        &self,
        name: &'static str,
        enabled: bool,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + Clone + 'static,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        div()
            .id(name)
            .role(Role::Button)
            .aria_label(name)
            .border_1()
            .px_2()
            .py_1()
            .child(name)
            .when(!enabled, |button| button.opacity(0.5))
            .when(enabled, |button| {
                let view = cx.entity().downgrade();
                let click = action.clone();
                button
                    .cursor_pointer()
                    .on_click(cx.listener(move |view, _, window, cx| click(view, window, cx)))
                    .on_a11y_action(AccessibleAction::Click, move |_, window, cx| {
                        let _ = view.update(cx, |view, cx| action(view, window, cx));
                    })
            })
    }

    fn select(&mut self, id: usize, cx: &mut Context<Self>) {
        self.chat.select(id);
        cx.notify();
    }

    fn copy(&self, cx: &App) {
        if let Some(text) = self.chat.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
        }
    }

    fn row(&self, row: &Row, cx: &Context<Self>) -> impl IntoElement {
        let id = row.id;
        let view = cx.entity().downgrade();
        let selected = self.chat.selected_id() == Some(id);
        div()
            .id(id)
            .role(Role::ListBoxOption)
            .aria_label(row.text.clone())
            .aria_selected(selected)
            .when(selected, |row| row.bg(rgba(0x4d83df35)))
            .cursor_pointer()
            .py_2()
            .child(row.text.clone())
            .on_click(cx.listener(move |view, _, _, cx| view.select(id, cx)))
            .on_a11y_action(AccessibleAction::Click, move |_, _, cx| {
                let _ = view.update(cx, |view, cx| view.select(id, cx));
            })
    }
}

impl Render for Probe {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("chat")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|view, event: &gpui::KeyDownEvent, window, cx| {
                let modifiers = event.keystroke.modifiers;
                let key = event.keystroke.key.as_str();
                if key == "c"
                    && modifiers.control
                    && !(modifiers.alt || modifiers.shift || modifiers.platform || modifiers.function)
                {
                    view.copy(cx);
                    cx.stop_propagation();
                    return;
                }
                if modifiers.modified() {
                    return;
                }
                let direction = match key {
                    "pageup" => Direction::Previous,
                    "pagedown" => Direction::Next,
                    _ => return,
                };
                view.turn(direction, window, cx);
                cx.stop_propagation();
            }))
            .size_full()
            .flex()
            .flex_col()
            .p_3()
            .gap_2()
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(self.button(
                        "Previous",
                        self.chat.can_turn(Direction::Previous),
                        |view, window, cx| view.turn(Direction::Previous, window, cx),
                        cx,
                    ))
                    .child(self.chat.caption())
                    .child(self.button(
                        "Next",
                        self.chat.can_turn(Direction::Next),
                        |view, window, cx| view.turn(Direction::Next, window, cx),
                        cx,
                    ))
                    .child(self.button(
                        "Copy",
                        self.chat.selected_id().is_some(),
                        |view, _, cx| view.copy(cx),
                        cx,
                    )),
            )
            .when_some(self.error.clone(), |root, error| root.child(error))
            .child(
                div()
                    .id("chat-page")
                    .role(Role::ListBox)
                    .aria_label("Chat messages")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .children(self.chat.rows().iter().map(|row| self.row(row, cx))),
            )
    }
}

struct SemanticProbe;

impl Render for SemanticProbe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("f00a-probe")
            .role(Role::Heading)
            .aria_level(1)
            .aria_label("F00a semantic heading")
            .child("F00a semantic heading")
    }
}

fn main() -> io::Result<()> {
    let chat = chat::from_args()?;
    gpui_platform::application().run(move |app: &mut App| {
        let (width, height) = if chat.is_some() {
            (780., 520.)
        } else {
            (480., 240.)
        };
        let title = chat.as_ref().map_or_else(
            || "F00a GPUI".to_owned(),
            |chat| format!("F00a GPUI | {}", chat.caption()),
        );
        let bounds = Bounds::centered(None, size(px(width), px(height)), app);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(title.into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let opened = match chat {
            Some(chat) => app
                .open_window(options, |window, cx| {
                    cx.new(|cx| {
                        let focus = cx.focus_handle();
                        window.focus(&focus, cx);
                        Probe {
                            chat,
                            focus,
                            scroll: ScrollHandle::new(),
                            error: None,
                        }
                    })
                })
                .map(|_| ()),
            None => app
                .open_window(options, |_, cx| cx.new(|_| SemanticProbe))
                .map(|_| ()),
        };
        if let Err(error) = opened {
            eprintln!("{error}");
            app.quit();
        }
        app.activate(true);
    });
    Ok(())
}
