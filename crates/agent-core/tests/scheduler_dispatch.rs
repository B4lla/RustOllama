#![cfg(feature="scheduler-lab-operator")]
#![allow(clippy::unwrap_used)]
use ai_agent_core::scheduler::*;
use ai_agent_core::scheduler::durable::{DurableScheduler,sqlite::SqliteCheckpointStore,
    dispatch::{Grant,Executor,Execution,Step,job_binding},messages::{MessageStore,ResolvedMessage,prompt_digest}};
use ai_domain::{OwnerId,WorkspaceId};
use ai_tool_broker::Scope;
use sqlx::{Connection,SqliteConnection};
fn scope()->Scope{Scope{owner:OwnerId::parse("owner").unwrap(),workspace:WorkspaceId::parse("ws").unwrap(),project:None,conversation:None}}
fn job()->Job{Job{id:"j".into(),revision:[1;32],policy:[2;32],prompt:prompt_digest("message").unwrap(),
    target:Target::Local{model:"fixture".into()},context:Context::Live,timezone:"UTC".into(),recurring:false,
    occurrences:vec![Occurrence{due_ms:10,latest_start_ms:20}],missed:Missed::Skip,expires_ms:100,max_tokens:100,
    max_runtime_ms:10,cost:None,max_attempts:1,retry_delay_ms:1,notify_local:true}}
struct Fixture{calls:usize,outcome:Execution}
impl Executor for Fixture{
    async fn execute(&mut self,m:ResolvedMessage,_:u64,_:u64)->Execution{
        self.calls+=1;assert_eq!(m.text(),"message");self.outcome
    }
}
#[tokio::test]
async fn exact_grant_only_dispatches_due_once(){
    let s=scope();let j=job();let d=tempfile::tempdir().unwrap();
    #[cfg(unix)]{use std::os::unix::fs::PermissionsExt;std::fs::set_permissions(d.path(),std::fs::Permissions::from_mode(0o700)).unwrap();}
    let m=MessageStore::open(d.path()).unwrap();m.publish(&s,&j,"message",true).unwrap();
    let mut conn=SqliteConnection::connect(":memory:").await.unwrap();
    let mut q=DurableScheduler::initialize(SqliteCheckpointStore::install(&mut conn).await.unwrap(),s.clone(),0,1).await.unwrap();
    q.register(&s,j.clone()).await.unwrap();
    let g=Grant{job:j.id.clone(),binding_sha256:job_binding(&s,&j).unwrap().sha256,valid_until_ms:90,worker:"w".into()};
    let mut f=Fixture{calls:0,outcome:Execution::Completed};
    let mut wrong=g.clone();wrong.binding_sha256="wrong".into();
    assert!(q.dispatch_step(&s,&wrong,&m,&mut f,10).await.is_err());
    assert!(matches!(q.dispatch_step(&s,&g,&m,&mut f,1).await.unwrap(),Step::Idle{..}));
    assert!(matches!(q.dispatch_step(&s,&g,&m,&mut f,10).await.unwrap(),Step::Completed{..}));
    assert_eq!(q.state(&s,"j",10).unwrap(),State::Succeeded);
    assert!(matches!(q.dispatch_step(&s,&g,&m,&mut f,11).await.unwrap(),Step::Idle{..}));
    assert_eq!(f.calls,1);
}
#[tokio::test]
async fn uncertain_dispatch_is_not_replayed_after_restore(){
    let s=scope();let j=job();let d=tempfile::tempdir().unwrap();
    #[cfg(unix)]{use std::os::unix::fs::PermissionsExt;std::fs::set_permissions(d.path(),std::fs::Permissions::from_mode(0o700)).unwrap();}
    let m=MessageStore::open(d.path()).unwrap();m.publish(&s,&j,"message",true).unwrap();
    let mut conn=SqliteConnection::connect(":memory:").await.unwrap();
    let mut q=DurableScheduler::initialize(SqliteCheckpointStore::install(&mut conn).await.unwrap(),s.clone(),0,1).await.unwrap();
    q.register(&s,j.clone()).await.unwrap();
    let g=Grant{job:j.id.clone(),binding_sha256:job_binding(&s,&j).unwrap().sha256,valid_until_ms:90,worker:"w".into()};
    let mut f=Fixture{calls:0,outcome:Execution::Uncertain};
    assert!(matches!(q.dispatch_step(&s,&g,&m,&mut f,10).await.unwrap(),Step::NeedsReview{..}));
    assert_eq!(q.state(&s,"j",10).unwrap(),State::Unknown);
    let mut q=DurableScheduler::restore(q.into_store(),s.clone(),11).await.unwrap();
    assert!(q.dispatch_step(&s,&g,&m,&mut f,11).await.is_err());assert_eq!(f.calls,1);
}
#[test]
fn no_provider_or_snapshot_dispatch(){
    let s=scope();let mut j=job();j.context=Context::Snapshot([4;32]);assert!(job_binding(&s,&j).is_err());
    j.context=Context::Live;j.target=Target::Provider{model:"m".into(),account:"a".into()};assert!(job_binding(&s,&j).is_err());
}

#[tokio::test]
async fn cancelled_child_keeps_unknown_lease_and_no_replay(){
    let s=scope();let j=job();let d=tempfile::tempdir().unwrap();
    #[cfg(unix)]{use std::os::unix::fs::PermissionsExt;std::fs::set_permissions(d.path(),std::fs::Permissions::from_mode(0o700)).unwrap();}
    let m=MessageStore::open(d.path()).unwrap();m.publish(&s,&j,"message",true).unwrap();
    let mut conn=SqliteConnection::connect(":memory:").await.unwrap();
    let mut q=DurableScheduler::initialize(SqliteCheckpointStore::install(&mut conn).await.unwrap(),s.clone(),0,1).await.unwrap();
    q.register(&s,j.clone()).await.unwrap();
    let g=Grant{job:j.id.clone(),binding_sha256:job_binding(&s,&j).unwrap().sha256,valid_until_ms:90,worker:"w".into()};
    let mut f=Fixture{calls:0,outcome:Execution::CancelledUncertain};
    let step=q.dispatch_step(&s,&g,&m,&mut f,10).await.unwrap();
    let Step::NeedsReview{lease}=step else{panic!("expected uncertainty")};
    assert_eq!(q.state(&s,"j",10).unwrap(),State::Unknown);
    assert_eq!(q.uncertain_leases(&s).unwrap(),vec![lease]);
    assert!(q.dispatch_step(&s,&g,&m,&mut f,11).await.is_err());
    assert_eq!(f.calls,1);
}

#[tokio::test]
async fn read_only_binding_does_not_restore_or_advance_checkpoint(){
    use ai_agent_core::scheduler::durable::dispatch::inspect_binding;
    let s=scope();let j=job();
    let mut conn=SqliteConnection::connect(":memory:").await.unwrap();
    let mut q=DurableScheduler::initialize(SqliteCheckpointStore::install(&mut conn).await.unwrap(),s.clone(),0,1).await.unwrap();
    q.register(&s,j.clone()).await.unwrap();
    let before=q.generation().unwrap();drop(q);
    let b=inspect_binding(SqliteCheckpointStore::open(&mut conn).await.unwrap(),&s,"j").await.unwrap();
    assert_eq!(b.model,"fixture");assert_eq!(b.sha256,job_binding(&s,&j).unwrap().sha256);
    let mut other=s.clone();other.workspace=WorkspaceId::parse("other").unwrap();
    assert!(inspect_binding(SqliteCheckpointStore::open(&mut conn).await.unwrap(),&other,"j").await.is_err());
    let mut store=SqliteCheckpointStore::open(&mut conn).await.unwrap();
    assert_eq!(store.history(&s,0,64).await.unwrap().records.last().unwrap().generation,before);
}

struct RejectHost{calls:usize}
impl Executor for RejectHost{
    fn preflight(&mut self,_:&ai_agent_core::scheduler::durable::dispatch::JobBinding,_:u64)->ai_agent_core::scheduler::durable::dispatch::Result<()>{
        Err(ai_agent_core::scheduler::durable::dispatch::DispatchError::Denied)
    }
    async fn execute(&mut self,_:ResolvedMessage,_:u64,_:u64)->Execution{
        self.calls+=1;Execution::Uncertain
    }
}
#[tokio::test]
async fn host_preflight_rejects_before_claim(){
    let s=scope();let j=job();let d=tempfile::tempdir().unwrap();
    #[cfg(unix)]{use std::os::unix::fs::PermissionsExt;std::fs::set_permissions(d.path(),std::fs::Permissions::from_mode(0o700)).unwrap();}
    let m=MessageStore::open(d.path()).unwrap();m.publish(&s,&j,"message",true).unwrap();
    let mut conn=SqliteConnection::connect(":memory:").await.unwrap();
    let mut q=DurableScheduler::initialize(SqliteCheckpointStore::install(&mut conn).await.unwrap(),s.clone(),0,1).await.unwrap();
    q.register(&s,j.clone()).await.unwrap();
    let g=Grant{job:j.id.clone(),binding_sha256:job_binding(&s,&j).unwrap().sha256,valid_until_ms:90,worker:"w".into()};
    let mut f=RejectHost{calls:0};
    assert!(q.dispatch_step(&s,&g,&m,&mut f,10).await.is_err());
    assert_eq!(q.state(&s,"j",10).unwrap(),State::Pending);
    assert_eq!(f.calls,0);assert!(q.uncertain_leases(&s).unwrap().is_empty());
}
