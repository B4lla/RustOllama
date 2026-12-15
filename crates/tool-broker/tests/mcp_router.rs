#![allow(clippy::unwrap_used)]
use ai_domain::{OwnerId, WorkspaceId, ConversationId};
use ai_tool_broker::{Action, Decision, Scope, connectors::{AccountKey, Binding, ConnectorManager,
    Environment, Manifest, Transport, invocation::dispatcher::{Permissions, ScopedRule,
    mcp::{self, ReviewedCatalog, ReviewedToolSpec, SdkSession, Session, router::Router}}},
    toolset::{ToolRegistry, ToolExposureMode}};
use std::{cell::Cell, rc::Rc};

struct Fixture { session: Session, closed: Rc<Cell<usize>> }
impl SdkSession for Fixture {
    fn live(&self) -> Result<Session,mcp::Error> { Ok(self.session.clone()) }
    fn call_once(&mut self, _: mcp::Call<'_>) -> Result<mcp::Reply,mcp::Error> { Err(mcp::Error::Closed) }
    fn quarantine(&mut self, _: [u8;32]) { self.closed.set(self.closed.get()+1); }
}
fn scope() -> Scope {
    Scope { owner: OwnerId::parse("owner").unwrap(), workspace: WorkspaceId::parse("work").unwrap(),
        project: None, conversation: Some(ConversationId::parse("chat").unwrap()) }
}
fn manifest() -> Manifest {
    Manifest { connector: "stripe".into(), version: "v1".into(), manifest_sha256:[1;32], transport:Transport::RemoteHttp }
}
fn catalog(account: &str, incarnation: u8) -> (ReviewedCatalog, Fixture) {
    let session=Session { binding:Binding { key:AccountKey { connector:"stripe".into(), account:account.into() },
        manifest_sha256:[1;32], target_sha256:[2;32], environment:Environment::Test, policy_revision:1 },
        incarnation:[incarnation;32], protocol_revision:"2025-11-25".into() };
    let spec=ReviewedToolSpec {name:"fixture".into(),description:"Reviewed tool".into(),action:Action::Read,
        input_schema:r#"{"type":"object","properties":{},"additionalProperties":false}"#.into(),
        output_schema:None,consumer_fields:vec![]};
    (ReviewedCatalog::new(session.clone(),&manifest(),vec![spec]).unwrap(),
        Fixture{session,closed:Rc::new(Cell::new(0))})
}
#[test]
fn exact_account_routing_and_session_reuse_denied() {
    let mut router=Router::new(scope()).unwrap();
    let (a,sa)=catalog("a",1); let (b,sb)=catalog("b",2);
    let ba=a.session().binding.clone(); let bb=b.session().binding.clone();
    let ca=sa.closed.clone(); let cb=sb.closed.clone();
    router.register(a,Box::new(sa),10,100).unwrap();
    router.register(b,Box::new(sb),10,200).unwrap();
    assert!(router.is_live(&ba) && router.is_live(&bb));
    router.expire(100).unwrap();
    assert!(!router.is_live(&ba) && router.is_live(&bb));
    assert_eq!(ca.get(),1);
    let (a,sa)=catalog("a",1); let rejected=sa.closed.clone();
    assert!(router.register(a,Box::new(sa),101,200).is_err());
    assert_eq!(rejected.get(),1);
    router.revoke_connector("stripe");
    assert_eq!(cb.get(),1);
    assert!(!router.is_live(&bb));
}
#[test]
fn snapshot_requires_live_exact_catalog_and_permissions() {
    let scope=scope(); let mut router=Router::new(scope.clone()).unwrap();
    let mut manager=ConnectorManager::new(scope.clone(),[9;32]).unwrap();
    let mut registry=ToolRegistry::new(scope.clone()).unwrap();
    manager.install_reviewed(manifest()).unwrap();
    let (cat,sdk)=catalog("a",1);
    let binding=cat.session().binding.clone(); let d=cat.descriptors()[0].clone();
    manager.observe_connection(binding.clone(),vec![d.clone()],10,100).unwrap();
    router.register(cat,Box::new(sdk),10,100).unwrap();
    manager.select(&binding,&d.key,ToolExposureMode::OnDemand,11).unwrap();
    let mut p=Permissions::new(scope.clone());
    p.replace(0,vec![ScopedRule{scope,key:d.key.clone(),action:Action::Read,decision:Decision::Ask}]).unwrap();
    let revision=manager.marketplace_snapshot(11).unwrap().revision;
    manager.sync_registry(&mut registry,&p,revision,11).unwrap();
    assert!(router.snapshot(&mut manager,&mut registry,1,&[],4096,12).unwrap().tools().is_empty());
    assert_eq!(router.snapshot(&mut manager,&mut registry,1,&[d.key.clone()],4096,12).unwrap().tools().len(),1);
    assert!(router.snapshot(&mut manager,&mut registry,1,&[d.key.clone(),d.key.clone()],4096,12).is_err());
    router.disconnect(&binding.key);
    assert!(router.snapshot(&mut manager,&mut registry,2,&[d.key],4096,13).is_err());
}
