#![allow(clippy::unwrap_used,clippy::expect_used)]
use ai_context_engine::{self as c, selection as s};
use ai_domain::{ConversationId,EvidenceId,Observation,OwnerId,WorkspaceId};
use s::{dashboard::{IncludedCapture,Origin,OriginRecord,PageResult,PanelAccess,Provenance},
    panel::Cursor,panel_view::{List,PanelModel,PanelSource,SessionSource,PAGE_SIZE}};
use sha2::{Digest,Sha256};
use std::{cell::Cell,rc::Rc};
fn ev(id:&str)->EvidenceId{EvidenceId::parse(id).unwrap()}
fn scope()->c::Scope{c::Scope{owner:OwnerId::parse("owner").unwrap(),workspace:WorkspaceId::parse("ws").unwrap(),
    project:None,conversation:ConversationId::parse("chat").unwrap()}}
fn session(n:usize,revision:c::Hash)->s::Session{
    let mut specs=vec![("system".to_owned(),c::Category::System),("skill".to_owned(),c::Category::Skill)];
    for i in 0..n{specs.push((format!("file-{i:03}"),c::Category::File));}
    let items=specs.into_iter().map(|(id,category)|c::Item{
        content:Sha256::digest(id.as_bytes()).into(),bytes:id.len() as u64,id,category,
        origin:ev("origin"),pinned:false,critical:false,confidentiality:c::Confidentiality::LocalOnly,
        sources:vec![],tokens:Observation::Unknown,
    }).collect::<Vec<_>>();
    let hints=items.iter().map(|i|s::Hint{id:i.id.clone(),content:i.content,
        revision:(i.category==c::Category::File).then_some(revision),priority:s::Priority::Normal,
        last_used_turn:1,dependencies:vec![],terms:vec![],may_exclude:i.category==c::Category::File,
        evidence:ev("classify")}).collect();
    s::Session::new(c::Ledger::new(scope(),c::Binding{model:[1;32],tokenizer:[2;32],template_and_tools:[3;32]},
        c::Budget{window:1000,output_reserve:100,margin:20},items).unwrap(),revision,[5;32],1,hints).unwrap()
}
struct Access{deny:Rc<Cell<bool>>,revision:c::Hash}
impl PanelAccess for Access{
    fn authorize_snapshot(&mut self,actual:&c::Scope,_:c::Hash,_:u64)->Result<EvidenceId,c::Error>{
        if self.deny.get()||actual!=&scope(){return Err(c::Error::Protected);}
        Ok(ev("metadata"))
    }
    fn origin(&mut self,actual:&c::Scope,item:&c::Item)->Result<Option<OriginRecord>,c::Error>{
        if self.deny.get()||actual!=&scope(){return Err(c::Error::Protected);}
        let (detail,revision)=match item.category{
            c::Category::File=>(Origin::File{relative_label:format!("src/{}.rs",item.id),lines:Some((2,3))},Some(self.revision)),
            c::Category::Skill=>(Origin::Skill{name:"review".into(),version:Some("1.0".into())},None),
            c::Category::System=>(Origin::Instruction{label:"System rules".into()},None),
            _=>return Ok(None),
        };
        Ok(Some(OriginRecord{content:item.content,origin:item.origin.clone(),revision,detail}))
    }
}
fn source(n:usize)->(SessionSource<Access>,Rc<Cell<bool>>){
    let deny=Rc::new(Cell::new(false));
    (SessionSource::new(session(n,[4;32]),scope(),Access{deny:deny.clone(),revision:[4;32]},None),deny)
}
#[test]
fn actual_dashboard_pages_and_unknown_state_are_preserved(){
    let (mut source,_)=source(PAGE_SIZE+3);
    let mut model=PanelModel::default();
    assert!(model.header().is_none());assert!(!model.has_next(List::Files));
    model.refresh(&mut source).unwrap();
    let h=model.header().unwrap();
    assert_eq!(h.context.measured_input,None);
    assert_eq!(h.context.occupancy_basis_points,None);
    assert_eq!(h.context.session_window,1000);assert_eq!(h.context.effective_input,880);
    assert_eq!(h.context.reported_runtime_window,None);
    assert_eq!(model.range(List::Files),Some((1,PAGE_SIZE,PAGE_SIZE+3)));
    assert!(matches!(&model.page(List::Files).unwrap().entries[0].provenance,
        Provenance::File{relative_label,first_line:Some(2),last_line:Some(3),..} if relative_label=="src/file-000.rs"));
    assert_eq!(model.range(List::Instructions),Some((1,2,2)));
    assert!(model.page(List::Instructions).unwrap().entries.iter().any(|e|matches!(&e.provenance,
        Provenance::Skill{name,version:Some(v)} if name=="review"&&v=="1.0")));
    assert!(model.move_page(&mut source,List::Files,true).unwrap());
    assert_eq!(model.range(List::Files),Some((PAGE_SIZE+1,PAGE_SIZE+3,PAGE_SIZE+3)));
    assert!(!model.move_page(&mut source,List::Files,true).unwrap());
    assert!(model.move_page(&mut source,List::Files,false).unwrap());
    assert_eq!(model.range(List::Files),Some((1,PAGE_SIZE,PAGE_SIZE+3)));
    assert!(!model.has_previous(List::Files));
}
#[test]
fn revoked_grants_and_session_replacement_clear_all_metadata(){
    let (mut source,deny)=source(PAGE_SIZE+1);
    let mut model=PanelModel::default();model.refresh(&mut source).unwrap();
    deny.set(true);
    assert_eq!(model.move_page(&mut source,List::Files,true),Err(c::Error::Protected));
    assert!(model.header().is_none());assert!(model.page(List::Instructions).is_none());
    assert_eq!(model.error(),Some(c::Error::Protected));
    deny.set(false);model.refresh(&mut source).unwrap();
    source.replace_session(session(PAGE_SIZE+2,[4;32]),None);
    assert_eq!(model.move_page(&mut source,List::Files,true),Err(c::Error::Stale));
    assert!(model.header().is_none());
    model.refresh(&mut source).unwrap();
    model.invalidate();assert!(model.header().is_none());assert!(model.error().is_none());
}
struct InvalidCapture{inner:SessionSource<Access>}
impl PanelSource for InvalidCapture{
    fn capture(&mut self,limit:usize)->Result<IncludedCapture,c::Error>{
        let mut capture=self.inner.capture(limit)?;
        capture.files.page.snapshot=[0;32];Ok(capture)
    }
    fn page(&mut self,snapshot:c::Hash,revision:u64,list:List,cursor:Option<Cursor>,limit:usize)->Result<PageResult,c::Error>{
        self.inner.page(snapshot,revision,list,cursor,limit)
    }
}
#[test]
fn inconsistent_capture_never_displays_partial_lists(){
    let (inner,_)=source(1);let mut source=InvalidCapture{inner};
    let mut model=PanelModel::default();
    assert_eq!(model.refresh(&mut source),Err(c::Error::Stale));
    assert!(model.header().is_none());assert!(model.page(List::Files).is_none());
    assert!(model.page(List::Instructions).is_none());
}
