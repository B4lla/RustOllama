//! Explicit synthetic preview of the actual F07 engine projection.
//! No tokenizer, provider, disk access, runtime or production grants.
#![allow(clippy::unwrap_used,clippy::expect_used)]
use ai_context_engine::{self as c,selection as s};
use ai_context_panel_gpui::{ContextPanel,Language,Palette};
use ai_domain::{ConversationId,EvidenceId,Observation,OwnerId,WorkspaceId};
use gpui::{div,prelude::*,px,rgb,App,Application,Bounds,Context,Entity,Window,WindowBounds,WindowOptions,size};
use s::{dashboard::{Origin,OriginRecord,PanelAccess},panel_view::SessionSource};
use sha2::{Digest,Sha256};

fn ev(id:&str)->EvidenceId{EvidenceId::parse(id).unwrap()}
fn scope()->c::Scope{c::Scope{owner:OwnerId::parse("preview").unwrap(),workspace:WorkspaceId::parse("preview").unwrap(),
    project:None,conversation:ConversationId::parse("preview").unwrap()}}
struct FixtureAccess{snapshot:c::Hash,instance:u64}
impl PanelAccess for FixtureAccess{
    fn authorize_snapshot(&mut self,actual:&c::Scope,snapshot:c::Hash,instance:u64)->Result<EvidenceId,c::Error>{
        if actual!=&scope()||snapshot!=self.snapshot||instance!=self.instance{return Err(c::Error::Protected);}
        Ok(ev("preview-metadata"))
    }
    fn origin(&mut self,actual:&c::Scope,item:&c::Item)->Result<Option<OriginRecord>,c::Error>{
        if actual!=&scope(){return Err(c::Error::Protected);}
        let (detail,revision)=match item.category{
            c::Category::File=>(Origin::File{relative_label:format!("preview/{}.rs",item.id),lines:Some((1,2))},Some([4;32])),
            c::Category::System=>(Origin::Instruction{label:"Preview system rules".into()},None),
            c::Category::ProjectInstructions=>(Origin::Instruction{label:"Preview AGENTS.md".into()},None),
            c::Category::Skill=>(Origin::Skill{name:"preview-review".into(),version:None},None),
            _=>return Ok(None),
        };
        Ok(Some(OriginRecord{content:item.content,origin:item.origin.clone(),revision,detail}))
    }
}
fn source()->SessionSource<FixtureAccess>{
    let mut specs=vec![("system".to_owned(),c::Category::System),("agents".to_owned(),c::Category::ProjectInstructions),
        ("skill".to_owned(),c::Category::Skill)];
    for i in 1..=35{specs.push((format!("file-{i:02}"),c::Category::File));}
    let items=specs.into_iter().map(|(id,category)|c::Item{content:Sha256::digest(id.as_bytes()).into(),
        bytes:id.len() as u64,id,category,origin:ev("preview-origin"),pinned:false,critical:false,
        confidentiality:c::Confidentiality::LocalOnly,sources:vec![],tokens:Observation::Unknown}).collect::<Vec<_>>();
    let hints=items.iter().map(|i|s::Hint{id:i.id.clone(),content:i.content,
        revision:(i.category==c::Category::File).then_some([4;32]),priority:s::Priority::Normal,last_used_turn:1,
        dependencies:vec![],terms:vec![],may_exclude:i.category==c::Category::File,evidence:ev("preview-hint")}).collect();
    let session=s::Session::new(c::Ledger::new(scope(),c::Binding{model:[1;32],tokenizer:[2;32],template_and_tools:[3;32]},
        c::Budget{window:4096,output_reserve:512,margin:128},items).unwrap(),[4;32],[5;32],1,hints).unwrap();
    let access=FixtureAccess{snapshot:session.current().fingerprint(),instance:session.instance()};
    SessionSource::new(session,scope(),access,None)
}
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
