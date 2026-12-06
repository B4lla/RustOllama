#![windows_subsystem = "windows"]
#[path = "../../chat.rs"]
mod chat;

use chat::{Direction, FixtureChat};
use gpui::{
    AccessibleAction, App, Bounds, Context, FocusHandle, Render, Role, ScrollHandle,
    TitlebarOptions, Window, WindowBounds, WindowOptions, div, prelude::*, px, size,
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
        direction: Direction,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let enabled = self.chat.can_turn(direction);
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
                button
                    .cursor_pointer()
                    .on_click(
                        cx.listener(move |view, _, window, cx| view.turn(direction, window, cx)),
                    )
                    .on_a11y_action(AccessibleAction::Click, move |_, window, cx| {
                        let _ = view.update(cx, |view, cx| view.turn(direction, window, cx));
                    })
            })
    }
}

impl Render for Probe {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("chat")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|view, event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.modifiers.modified() {
                    return;
                }
                let direction = match event.keystroke.key.as_str() {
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
                    .child(self.button("Previous", Direction::Previous, cx))
                    .child(self.chat.caption())
                    .child(self.button("Next", Direction::Next, cx)),
            )
            .when_some(self.error.clone(), |root, error| root.child(error))
            .child(
                div()
                    .id("chat-page")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .children(
                        self.chat
                            .rows()
                            .iter()
                            .map(|row| div().id(row.id).py_2().child(row.text.clone())),
                    ),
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
