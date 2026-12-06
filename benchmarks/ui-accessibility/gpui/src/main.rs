#![windows_subsystem = "windows"]
use gpui::{
    App, Bounds, Context, Render, Role, TitlebarOptions, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};

struct Probe;

impl Render for Probe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("f00a-probe")
            .role(Role::Heading)
            .aria_level(1)
            .aria_label("F00a semantic heading")
            .child("F00a semantic heading")
    }
}

fn main() {
    gpui_platform::application().run(|app: &mut App| {
        let bounds = Bounds::centered(None, size(px(480.), px(240.)), app);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("F00a GPUI".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        if let Err(error) = app.open_window(options, |_, context| context.new(|_| Probe)) {
            eprintln!("{error}");
            app.quit();
        }
        app.activate(true);
    });
}
