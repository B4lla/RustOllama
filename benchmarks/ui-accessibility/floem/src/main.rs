#![windows_subsystem = "windows"]
use floem::{Application, window::WindowConfig};

fn main() {
    let window = WindowConfig::default()
        .title("F00a Floem")
        .size((480., 240.));
    Application::new()
        .window(|_| "F00a semantic heading", Some(window))
        .run();
}
