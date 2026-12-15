#![allow(clippy::unwrap_used)]
use ai_domain::{OwnerId, WorkspaceId, ConversationId, RunId, EvidenceId};
use ai_tool_broker::{Action, Decision, Scope, connectors::{AccountKey, Binding, Environment,
    Manifest, Transport, invocation::{Output, Outcome, Phase, dispatcher::{self as dp, mcp::{
    self, ReviewedCatalog, ReviewedToolSpec, SdkSession, Session, FieldRule, FieldKind, service::{Service, CompletedCall}}}}},
    toolset::ToolExposureMode};
use std::{cell::Cell, rc::Rc};

#[derive(Default)]
struct Journal { permissions: Option<dp::Permissions>, pending: Option<dp::Intent>, records: Vec<Output>, unavailable:Cell<bool> }
impl dp::Journal for Journal {
    fn load_permissions(&self, scope: &Scope) -> Result<dp::Permissions, dp::JournalError> {
        if self.unavailable.get(){return Err(dp::JournalError);}
        Ok(self.permissions.clone().unwrap_or_else(|| dp::Permissions::new(scope.clone())))
    }
    fn save_permissions(&mut self, expected: u64, next: &dp::Permissions) -> Result<(), dp::JournalError> {
        if self.permissions.as_ref().map_or(0, dp::Permissions::revision) != expected { return Err(dp::JournalError); }
        self.permissions = Some(next.clone()); Ok(())
    }
    fn is_clear(&self, _: &Scope) -> Result<bool, dp::JournalError> { Ok(self.pending.is_none()) }
    fn begin(&mut self, intent: &dp::Intent) -> Result<(), dp::JournalError> {
        if self.pending.is_some() { return Err(dp::JournalError); }
        self.pending = Some(intent.clone()); Ok(())
    }
    fn complete(&mut self, intent: &dp::Intent, output: &Output) -> Result<(), dp::JournalError> {
        if self.pending.as_ref() != Some(intent) { return Err(dp::JournalError); }
        self.pending = None; self.records.push(output.clone()); Ok(())
    }
}
struct Fixture { session: Session, calls: Rc<Cell<usize>>, closed: Rc<Cell<usize>> }
impl SdkSession for Fixture {
    fn live(&self) -> Result<Session,mcp::Error> { Ok(self.session.clone()) }
    fn call_once(&mut self, mut call: mcp::Call<'_>) -> Result<mcp::Reply,mcp::Error> {
        if !call.checkpoint() { return Err(mcp::Error::Closed); }
        self.calls.set(self.calls.get()+1);
        Ok(mcp::Reply { incarnation: self.session.incarnation, request_id: call.request_id,
            kind: mcp::ReplyKind::Result { is_error:false, output:br#"{"content":[],"structuredContent":{"count":5}}"#.to_vec() },
            evidence:EvidenceId::parse(&format!("result-{}", self.calls.get())).unwrap(), effects_resolved:true })
    }
    fn quarantine(&mut self, _: [u8;32]) { self.closed.set(self.closed.get()+1); }
}
fn scope() -> Scope {
    Scope { owner:OwnerId::parse("owner").unwrap(),workspace:WorkspaceId::parse("work").unwrap(),
        project:None,conversation:Some(ConversationId::parse("chat").unwrap()) }
}
fn manifest() -> Manifest {
    Manifest { connector:"stripe".into(),version:"v1".into(),manifest_sha256:[1;32],transport:Transport::RemoteHttp }
}
fn catalog(incarnation: u8) -> (ReviewedCatalog, Fixture) {
    let session=Session { binding:Binding{key:AccountKey{connector:"stripe".into(),account:"a".into()},
        manifest_sha256:[1;32],target_sha256:[2;32],environment:Environment::Test,policy_revision:1},
        incarnation:[incarnation;32],protocol_revision:"2025-11-25".into() };
    let spec=ReviewedToolSpec{name:"fixture".into(),description:"Reviewed".into(),action:Action::Read,
        input_schema:r#"{"type":"object","properties":{},"additionalProperties":false}"#.into(),
        output_schema:Some(r#"{"type":"object","properties":{"count":{"type":"integer"}},"required":["count"],"additionalProperties":false}"#.into()),
        consumer_fields:vec![FieldRule{name:"count".into(),kind:FieldKind::Integer{min:0,max:10}}]};
    (ReviewedCatalog::new(session.clone(),&manifest(),vec![spec]).unwrap(),
        Fixture{session,calls:Rc::new(Cell::new(0)),closed:Rc::new(Cell::new(0))})
}
type Key=ai_tool_broker::toolset::ToolKey;
fn setup() -> (Service<Journal>, Binding, Key, Rc<Cell<usize>>, Rc<Cell<usize>>) {
    let mut service=Service::new(scope(),[9;32],RunId::parse("run").unwrap(),Journal::default()).unwrap();
    let (catalog,sdk)=catalog(1);
    let binding=catalog.session().binding.clone(); let d=catalog.descriptors()[0].clone();
    let calls=sdk.calls.clone(); let closed=sdk.closed.clone();
    service.replace_permissions(0,vec![dp::ScopedRule{scope:scope(),key:d.key.clone(),action:Action::Read,
        decision:Decision::Ask}],1).unwrap();
    let rev=service.marketplace(2).unwrap().revision;
    service.install(rev,manifest(),2).unwrap();
    let rev=service.marketplace(3).unwrap().revision;
    service.connect(rev,catalog,Box::new(sdk),3,100).unwrap();
    let rev=service.marketplace(4).unwrap().revision;
    service.select(rev,&binding,&d.key,ToolExposureMode::AlwaysExposed,4).unwrap();
    service.begin_turn(1,&[],4096,5).unwrap();
    (service,binding,d.key,calls,closed)
}
fn execute(service:&mut Service<Journal>,binding:&Binding,key:&Key) -> CompletedCall {
    let review=service.prepare(binding,key,"{}",6,30).unwrap();
    let confirm=service.confirm(&review,true,7,30).unwrap();
    service.execute(confirm,&dp::Cancellation::default(),||8).unwrap()
}
#[test]
fn journaled_call_then_explicit_egress() {
    let (mut service,binding,key,calls,_)=setup();
    let completed=execute(&mut service,&binding,&key);
    assert_eq!(calls.get(),1);
    assert_eq!(completed.audit().outcome,Outcome::Completed);
    assert_eq!(service.journal().records.len(),1);
    let result=service.release(completed,"local-model",||9,|review| {
        assert_eq!(review.key,&key); assert_eq!(review.field_names,vec!["count"]); true
    }).unwrap().unwrap();
    assert_eq!(result.fields().get("count"),Some(&dp::Scalar::Integer(5)));
}
#[test]
fn reconnect_invalidates_pending_confirmation() {
    let (mut service,binding,key,calls,closed)=setup();
    let review=service.prepare(&binding,&key,"{}",6,30).unwrap();
    let confirmation=service.confirm(&review,true,7,30).unwrap();
    let (next,sdk)=catalog(2);
    let replacement_calls=sdk.calls.clone();
    let rev=service.marketplace(8).unwrap().revision;
    service.connect(rev,next,Box::new(sdk),8,100).unwrap();
    assert_eq!(service.phase(),Phase::Idle);
    assert_eq!(closed.get(),1);
    assert!(service.execute(confirmation,&dp::Cancellation::default(),||9).is_err());
    assert_eq!(calls.get(),0); assert_eq!(replacement_calls.get(),0);
    assert!(service.begin_turn(2,&[],4096,10).unwrap().tools().is_empty());
}
#[test]
fn revocation_and_destination_denial_suppress_delivery() {
    let (mut service,binding,key,calls,closed)=setup();
    let completed=execute(&mut service,&binding,&key);
    service.replace_permissions(1,vec![],9).unwrap();
    assert_eq!(closed.get(),1);
    assert!(service.release(completed,"local-model",||10,|_|panic!("stale result must not prompt")).is_err());
    assert_eq!(calls.get(),1);
    assert_eq!(service.records().len(),1);
    let (mut service,binding,key,_,_)=setup();
    let completed=execute(&mut service,&binding,&key);
    assert!(service.release(completed,"remote-model",||9,|_|false).is_err());
    assert_eq!(service.records().len(),1);
}
#[test]
fn empty_catalog_and_expired_session_do_not_leak_tools() {
    let (mut service,binding,key,_,closed)=setup();
    service.maintain(100).unwrap();
    assert_eq!(closed.get(),1);
    assert!(service.begin_turn(2,&[],4096,101).unwrap().tools().is_empty());
    assert!(service.prepare(&binding,&key,"{}",102,10).is_err());
}


#[test]
fn external_authority_loss_retires_mounted_route_and_pending_confirmation(){
    let (mut service,binding,key,calls,closed)=setup();
    let review=service.prepare(&binding,&key,"{}",6,30).unwrap();
    let confirmation=service.confirm(&review,true,7,30).unwrap();
    service.journal().unavailable.set(true);
    assert!(service.marketplace(8).is_err());
    assert_eq!(closed.get(),1);
    service.journal().unavailable.set(false);
    assert!(service.execute(confirmation,&dp::Cancellation::default(),||9).is_err());
    assert_eq!(calls.get(),0);
    assert!(service.begin_turn(2,&[],4096,10).unwrap().tools().is_empty());
}
#[test]
fn external_authority_loss_prevents_result_delivery(){
    let (mut service,binding,key,calls,closed)=setup();
    let completed=execute(&mut service,&binding,&key);
    service.journal().unavailable.set(true);
    assert!(service.release(completed,"local-model",||9,|_|panic!("stale result must not prompt")).is_err());
    assert_eq!(calls.get(),1);assert_eq!(closed.get(),1);
}
#[test]
fn persisted_review_digest_binds_output_policy_not_incarnation(){
    let (first,_)=catalog(1);
    let (second,_)=catalog(2);
    let digest=[7;32];
    assert_eq!(first.review_digest(digest),second.review_digest(digest));
    assert_ne!(first.review_digest(digest),first.review_digest([8;32]));
    let change=|schema:Option<String>,fields:Vec<FieldRule>| {
        let d=&first.descriptors()[0];
        ReviewedCatalog::new(first.session().clone(),&manifest(),vec![ReviewedToolSpec{
            name:d.key.name.clone(),description:d.description.clone(),action:d.action,
            input_schema:first.input_schema(&d.key).unwrap().to_owned(),output_schema:schema,
            consumer_fields:fields,
        }]).unwrap()
    };
    let schema=r#"{"type":"object","properties":{"count":{"type":"integer"}},"required":["count"],"additionalProperties":false}"#.to_owned();
    assert_ne!(first.review_digest(digest),change(Some(schema.clone()),vec![]).review_digest(digest));
    assert_ne!(first.review_digest(digest),change(Some(schema),vec![
        FieldRule{name:"count".into(),kind:FieldKind::Integer{min:0,max:20}}
    ]).review_digest(digest));
    assert_ne!(first.review_digest(digest),change(None,vec![]).review_digest(digest));
}
