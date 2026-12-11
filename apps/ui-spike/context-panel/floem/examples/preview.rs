//! Explicit synthetic fixture. No measurement or production authorization.
use ai_context_panel_floem::{WorkbenchContext,Language,Palette};
use floem::{prelude::Color,views::{Decorators,label,v_stack}};
#[path="../../preview_source.rs"]
mod preview_source;
fn main(){
    let config=floem::window::WindowConfig::default().size((720.,860.));
    floem::Application::new().window(move |_|{
        let panel=WorkbenchContext::new(Language::Spanish,Palette::DARK);
        if let Err(error)=panel.attach(preview_source::source()) {
            eprintln!("Preview context unavailable: {error:?}");
        }
        v_stack((
            label(||"PREVISUALIZACIÓN · datos de prueba · sin medición real").style(|s|s.width_full().padding(8.)
                .background(Color::rgb8(76,56,36)).color(Color::rgb8(255,255,255))),
            panel.view(),
        )).style(|s|s.width_full().height_full().flex_col())
    },Some(config)).run();
}
