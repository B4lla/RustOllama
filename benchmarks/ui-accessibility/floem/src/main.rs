#![windows_subsystem = "windows"]
#[path = "../../chat.rs"]
mod chat;

use chat::{Direction, FixtureChat, Row};
use floem::{
    Application, IntoView,
    action::set_window_title,
    keyboard::{Key, NamedKey},
    kurbo::Point,
    reactive::{RwSignal, SignalUpdate, SignalWith, create_rw_signal},
    views::{Decorators, button, dyn_stack, h_stack, label, scroll, v_stack},
    window::WindowConfig,
};
use std::{cell::RefCell, io, rc::Rc};

struct PageView {
    rows: Vec<Row>,
    caption: String,
    previous: bool,
    next: bool,
}

impl PageView {
    fn new(chat: &FixtureChat) -> Self {
        Self {
            rows: chat.rows().to_vec(),
            caption: chat.caption(),
            previous: chat.can_turn(Direction::Previous),
            next: chat.can_turn(Direction::Next),
        }
    }
}

fn turn(
    chat: &RefCell<FixtureChat>,
    page: RwSignal<PageView>,
    error: RwSignal<String>,
    direction: Direction,
) {
    let mut chat = chat.borrow_mut();
    match chat.turn(direction) {
        Ok(false) => (),
        Ok(true) => {
            set_window_title(format!("F00a Floem | {}", chat.caption()));
            page.set(PageView::new(&chat));
            error.set(String::new());
        }
        Err(failure) => error.set(failure.to_string()),
    }
}

fn chat_view(chat: FixtureChat) -> impl IntoView {
    let page = create_rw_signal(PageView::new(&chat));
    let error = create_rw_signal(String::new());
    let chat = Rc::new(RefCell::new(chat));
    let previous = {
        let chat = chat.clone();
        move || turn(&chat, page, error, Direction::Previous)
    };
    let next = move || turn(&chat, page, error, Direction::Next);
    v_stack((
        h_stack((
            button("Previous")
                .action(previous.clone())
                .disabled(move || !page.with(|page| page.previous)),
            label(move || page.with(|page| page.caption.clone())),
            button("Next")
                .action(next.clone())
                .disabled(move || !page.with(|page| page.next)),
        ))
        .style(|s| s.gap(8)),
        label(move || error.with(Clone::clone)).style(move |s| {
            if error.with(String::is_empty) {
                s.hide()
            } else {
                s
            }
        }),
        scroll(dyn_stack(
            move || page.with(|page| page.rows.clone()),
            |row| row.id,
            |row| label(move || row.text.clone()).style(|s| s.padding_vert(8)),
        ))
        .scroll_to(move || page.with(|_| Some(Point::ZERO)))
        .style(|s| s.flex_grow(1_f32).min_height(0)),
    ))
    .keyboard_navigable()
    .request_focus(|| ())
    .on_key_down(
        Key::Named(NamedKey::PageUp),
        |modifiers| modifiers.is_empty(),
        move |_| previous(),
    )
    .on_key_down(
        Key::Named(NamedKey::PageDown),
        |modifiers| modifiers.is_empty(),
        move |_| next(),
    )
    .style(|s| s.size_full().padding(12).gap(8))
}

fn main() -> io::Result<()> {
    match chat::from_args()? {
        Some(chat) => {
            let window = WindowConfig::default()
                .title(format!("F00a Floem | {}", chat.caption()))
                .size((780., 520.));
            Application::new()
                .window(move |_| chat_view(chat), Some(window))
                .run();
        }
        None => {
            let window = WindowConfig::default()
                .title("F00a Floem")
                .size((480., 240.));
            Application::new()
                .window(|_| "F00a semantic heading", Some(window))
                .run();
        }
    }
    Ok(())
}
