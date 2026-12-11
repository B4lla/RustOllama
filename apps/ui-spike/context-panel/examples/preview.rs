//! Explicit synthetic preview of the actual F07 engine projection.
use ai_context_engine::selection::panel_view::SessionSource;
use ai_context_panel_gpui::{ContextPanel,Language,Palette};
use gpui::{div,prelude::*,px,rgb,App,Application,Bounds,Context,Entity,Window,WindowBounds,WindowOptions,size};
#[path="../preview_source.rs"]
mod preview_source;
use preview_source::{FixtureAccess,source};
struct Preview{panel:Entity<ContextPanel<SessionSource<FixtureAccess>>>}
impl Render for Preview{
    fn render(&mut self,_:&mut Window,_:&mut Context<Self>)->impl IntoElement{
        div().size_full().flex().flex_col().bg(rgb(0x1b1d21))
            .child(div().p(px(8.)).bg(rgb(0x4c3824)).text_color(rgb(0xffffff))
                .child("PREVISUALIZACIÓN · datos de prueba · sin medición real"))
            .child(div().flex_1().min_h_0().child(self.panel.clone()))
    }
}
fn main(){
    Application::new().run(|cx:&mut App|{
        cx.on_window_closed(|cx|{if cx.windows().is_empty(){cx.quit();}}).detach();
        let bounds=WindowBounds::Windowed(Bounds::centered(None,size(px(720.),px(860.)),cx));
        let options=WindowOptions{window_bounds:Some(bounds),..Default::default()};
        match cx.open_window(options,|_,cx|{
            let panel=cx.new(|cx|{
                let mut p=ContextPanel::new(source(),Language::Spanish,Palette::DARK);
                p.refresh(cx);p
            });
            cx.new(|_|Preview{panel})
        }){
            Ok(_)=>cx.activate(true),Err(e)=>{eprintln!("Window creation failed: {e}");cx.quit();}
        }
    });
}
