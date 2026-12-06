#![windows_subsystem = "windows"]
#[path = "../../chat.rs"]
mod chat;

use chat::{Direction, FixtureChat, Row};
use floem::{
    Application, Clipboard, IntoView,
    action::set_window_title,
    keyboard::{Key, Modifiers, NamedKey},
    kurbo::Point,
    peniko::Color,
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

#[derive(Clone)]
struct ChatView {
    chat: Rc<RefCell<FixtureChat>>,
    page: RwSignal<PageView>,
    error: RwSignal<String>,
    selected: RwSignal<Option<usize>>,
}

impl ChatView {
    fn new(chat: FixtureChat) -> Self {
        Self {
            page: create_rw_signal(PageView::new(&chat)),
            chat: Rc::new(RefCell::new(chat)),
            error: create_rw_signal(String::new()),
            selected: create_rw_signal(None),
        }
    }

    fn turn(&self, direction: Direction) {
        let result = self.chat.borrow_mut().turn(direction);
        match result {
            Ok(false) => (),
            Ok(true) => {
                let page = PageView::new(&self.chat.borrow());
                set_window_title(format!("F00a Floem | {}", page.caption));
                self.selected.set(None);
                self.page.set(page);
                self.error.set(String::new());
            }
            Err(failure) => self.error.set(failure.to_string()),
        }
    }

    fn select(&self, id: usize) {
        let selected = {
            let mut chat = self.chat.borrow_mut();
            chat.select(id);
            chat.selected_id()
        };
        self.selected.set(selected);
    }

    fn copy(&self) {
        let text = self.chat.borrow().selected_text().map(str::to_owned);
        if let Some(text) = text {
            match Clipboard::set_contents(text) {
                Ok(()) => self.error.set(String::new()),
                Err(_) => self.error.set("Could not copy the selected message".into()),
            }
        }
    }
}

fn chat_view(chat: FixtureChat) -> impl IntoView {
    let view = ChatView::new(chat);
    let (page, error, selected) = (view.page, view.error, view.selected);
    let previous = {
        let view = view.clone();
        move || view.turn(Direction::Previous)
    };
    let next = {
        let view = view.clone();
        move || view.turn(Direction::Next)
    };
    let copy = {
        let view = view.clone();
        move || view.copy()
    };
    v_stack((
        h_stack((
            button("Previous")
                .action(previous.clone())
                .disabled(move || !page.with(|page| page.previous)),
            label(move || page.with(|page| page.caption.clone())),
            button("Next")
                .action(next.clone())
                .disabled(move || !page.with(|page| page.next)),
            button("Copy")
                .action(copy.clone())
                .disabled(move || selected.with(Option::is_none)),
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
            move |row| {
                let id = row.id;
                let view = view.clone();
                button(label(move || row.text.clone()))
                    .action(move || view.select(id))
                    .style(move |s| {
                        let s = s.padding_vert(8);
                        if selected.with(|selected| *selected == Some(id)) {
                            s.background(Color::rgba8(0x4d, 0x83, 0xdf, 0x35))
                        } else {
                            s
                        }
                    })
            },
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
    .on_key_down(
        Key::Character("c".into()),
        |modifiers| modifiers == Modifiers::CONTROL,
        move |_| copy(),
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
