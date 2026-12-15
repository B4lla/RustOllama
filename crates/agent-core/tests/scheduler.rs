#![allow(clippy::unwrap_used)]
use ai_agent_core::scheduler::*;
use ai_domain::{OwnerId, WorkspaceId, ProjectId};
use ai_tool_broker::Scope;
fn scope() -> Scope { Scope { owner: OwnerId::parse("owner").unwrap(), workspace: WorkspaceId::parse("ws").unwrap(), project: Some(ProjectId::parse("p").unwrap()), conversation: None } }
fn job(id: &str) -> Job {
    Job { id: id.into(), revision: [1;32], policy: [2;32], prompt: [3;32], target: Target::Local { model: "local".into() }, context: Context::Snapshot([4;32]), timezone: "Europe/Madrid".into(), recurring: false, occurrences: vec![Occurrence { due_ms: 10, latest_start_ms: 20 }], missed: Missed::Skip, expires_ms: 100, max_tokens: 1000, max_runtime_ms: 10, cost: None, max_attempts: 2, retry_delay_ms: 2, notify_local: true }
}
fn auth(s: &Scope, j: &Job) -> Authorization { Authorization { scope: s.clone(), job: j.id.clone(), revision: j.revision, policy: j.policy, target: j.target.clone(), preapproved: true, valid_until_ms: 100 } }
fn setup() -> (Scope, Scheduler, Job) { let s=scope(); let mut q=Scheduler::new(s.clone(),0,1).unwrap(); let j=job("a"); q.register(&s,j.clone()).unwrap(); (s,q,j) }
#[test]
fn one_shot_not_before_due_and_never_replay() {
    let (s,mut q,j)=setup(); let a=auth(&s,&j);
    assert_eq!(q.next_wakeup(&s),Ok(Some(10))); assert!(q.ready(&s).unwrap().is_empty());
    assert_eq!(q.claim(&s,"a",10,"w",50,&a),Err(Error::State)); q.advance(10).unwrap();
    assert_eq!(q.ready(&s).unwrap(),vec![("a".into(),10)]);
    let l=q.claim(&s,"a",10,"w",50,&a).unwrap(); q.start(&s,&l,&a).unwrap();
    assert_eq!(q.claim(&s,"a",10,"w2",50,&a),Err(Error::Limit));
    q.reconcile(&s,&l,Outcome::Success,true).unwrap(); q.recover(&s).unwrap();
    assert_eq!(q.state(&s,"a",10),Ok(State::Succeeded)); assert_eq!(q.next_wakeup(&s),Ok(None));
    assert_eq!(q.claim(&s,"a",10,"w",50,&a),Err(Error::State));
    assert_eq!(q.register(&s,j),Err(Error::Duplicate));
}
#[test]
fn missed_skip_and_run_once_coalesce() {
    let s=scope(); let mut q=Scheduler::new(s.clone(),0,2).unwrap();
    let mut a=job("a"); a.recurring=true; a.occurrences.push(Occurrence{due_ms:30,latest_start_ms:35});
    let mut b=a.clone(); b.id="b".into(); b.missed=Missed::RunOnce;
    q.register(&s,a).unwrap(); q.register(&s,b.clone()).unwrap(); q.advance(40).unwrap();
    assert_eq!(q.state(&s,"a",10),Ok(State::Skipped)); assert_eq!(q.state(&s,"a",30),Ok(State::Skipped));
    assert_eq!(q.state(&s,"b",10),Ok(State::Skipped)); assert_eq!(q.ready(&s).unwrap(),vec![("b".into(),30)]);
    let l=q.claim(&s,"b",30,"w",30,&auth(&s,&b)).unwrap(); q.start(&s,&l,&auth(&s,&b)).unwrap();
    q.advance(100).unwrap(); assert_eq!(q.state(&s,"b",30),Ok(State::Unknown));
}
#[test]
fn exact_authorization_and_account_expiry_rechecked() {
    let (s,mut q,j)=setup(); let mut a=auth(&s,&j); q.advance(10).unwrap();
    a.preapproved=false; assert_eq!(q.claim(&s,"a",10,"w",20,&a),Err(Error::Denied));
    a.preapproved=true; a.policy=[9;32]; assert_eq!(q.claim(&s,"a",10,"w",20,&a),Err(Error::Denied));
    a.policy=j.policy; a.valid_until_ms=12; let l=q.claim(&s,"a",10,"w",20,&a).unwrap();
    q.advance(12).unwrap(); assert_eq!(q.start(&s,&l,&a),Err(Error::Denied));
    a.valid_until_ms=40; a.target=Target::Local{model:"different".into()}; assert_eq!(q.start(&s,&l,&a),Err(Error::Denied));
    a.target=j.target; q.start(&s,&l,&a).unwrap();
    assert_eq!(q.state(&s,"a",10),Ok(State::Running));
}
#[test]
fn bounded_pre_dispatch_retry_and_fencing() {
    let (s,mut q,j)=setup(); let a=auth(&s,&j); q.advance(10).unwrap();
    let l1=q.claim(&s,"a",10,"w",50,&a).unwrap(); q.reject_before_dispatch(&s,&l1).unwrap();
    assert_eq!(q.next_wakeup(&s),Ok(Some(12))); assert!(q.ready(&s).unwrap().is_empty()); q.advance(12).unwrap();
    let l2=q.claim(&s,"a",10,"w",50,&a).unwrap(); assert_eq!(l2.attempt,2);
    assert_eq!(q.start(&s,&l1,&a),Err(Error::Stale)); q.reject_before_dispatch(&s,&l2).unwrap();
    assert_eq!(q.state(&s,"a",10),Ok(State::Failed)); assert!(q.ready(&s).unwrap().is_empty());
}
#[test]
fn dispatch_failure_never_retried() {
    let (s,mut q,j)=setup(); let a=auth(&s,&j); q.advance(10).unwrap();
    let l=q.claim(&s,"a",10,"w",50,&a).unwrap(); q.start(&s,&l,&a).unwrap();
    assert_eq!(q.reject_before_dispatch(&s,&l),Err(Error::State));
    q.reconcile(&s,&l,Outcome::Failure,true).unwrap(); assert_eq!(q.state(&s,"a",10),Ok(State::Failed));
    assert!(q.ready(&s).unwrap().is_empty());
}
#[test]
fn cancellation_waits_for_release_and_timeout_is_not_completion() {
    let (s,mut q,j)=setup(); let a=auth(&s,&j); q.advance(10).unwrap();
    let l=q.claim(&s,"a",10,"w",50,&a).unwrap(); q.start(&s,&l,&a).unwrap();
    q.advance(20).unwrap(); assert_eq!(q.state(&s,"a",10),Ok(State::CancelRequested));
    assert_eq!(q.reconcile(&s,&l,Outcome::Cancelled,false),Err(Error::Denied));
    q.advance(60).unwrap(); assert_eq!(q.state(&s,"a",10),Ok(State::Unknown));
    q.reconcile(&s,&l,Outcome::Cancelled,true).unwrap(); assert_eq!(q.state(&s,"a",10),Ok(State::Cancelled));
}
#[test]
fn recovery_holds_capacity_until_reconciled() {
    let (s,mut q,j)=setup(); let b=job("b"); q.register(&s,b.clone()).unwrap(); q.advance(10).unwrap();
    let l=q.claim(&s,"a",10,"w",50,&auth(&s,&j)).unwrap(); q.recover(&s).unwrap();
    assert_eq!(q.state(&s,"a",10),Ok(State::Unknown)); assert_eq!(q.start(&s,&l,&auth(&s,&j)),Err(Error::State));
    assert_eq!(q.claim(&s,"b",10,"w2",50,&auth(&s,&b)),Err(Error::Limit));
    q.reconcile(&s,&l,Outcome::Failure,true).unwrap(); assert!(q.claim(&s,"b",10,"w2",50,&auth(&s,&b)).is_ok());
}
#[test]
fn pause_resume_and_scope_isolation() {
    let (s,mut q,j)=setup(); let a=auth(&s,&j); let mut other=s.clone(); other.project=Some(ProjectId::parse("other").unwrap());
    assert_eq!(q.pause(&other,"a",true),Err(Error::Scope)); assert_eq!(q.state(&other,"a",10),Err(Error::Scope));
    q.pause(&s,"a",true).unwrap(); q.advance(10).unwrap(); assert!(q.ready(&s).unwrap().is_empty());
    assert_eq!(q.claim(&s,"a",10,"w",50,&a),Err(Error::State)); q.pause(&s,"a",false).unwrap();
    assert_eq!(q.ready(&s).unwrap(),vec![("a".into(),10)]); q.cancel(&s,"a",10).unwrap();
    assert_eq!(q.state(&s,"a",10),Ok(State::Cancelled));
}
#[test]
fn invalid_schedule_and_provider_cost_rejected() {
    let s=scope(); let mut q=Scheduler::new(s.clone(),0,1).unwrap(); let mut j=job("a");
    j.occurrences.push(j.occurrences[0]); assert_eq!(q.register(&s,j.clone()),Err(Error::Invalid));
    j.recurring=true; assert_eq!(q.register(&s,j.clone()),Err(Error::Invalid)); j.occurrences.pop();
    j.target=Target::Provider{model:"model".into(),account:"account".into()}; assert_eq!(q.register(&s,j.clone()),Err(Error::Invalid));
    j.cost=Some(MoneyLimit{currency:"EUR".into(),micros:100}); q.register(&s,j).unwrap();
}
#[test]
fn rollback_blocks_dispatch_until_fresh_clock() {
    let (s,mut q,j)=setup(); let a=auth(&s,&j); q.advance(10).unwrap(); assert_eq!(q.advance(9),Err(Error::Clock));
    assert_eq!(q.ready(&s),Err(Error::Clock)); assert_eq!(q.claim(&s,"a",10,"w",50,&a),Err(Error::Clock));
    q.advance(10).unwrap(); assert!(q.claim(&s,"a",10,"w",50,&a).is_ok());
}
#[test]
fn renewal_never_revives_expired_lease_or_extends_runtime() {
    let (s,mut q,j)=setup(); let a=auth(&s,&j); q.advance(10).unwrap();
    let l=q.claim(&s,"a",10,"w",5,&a).unwrap(); q.start(&s,&l,&a).unwrap(); q.advance(14).unwrap();
    q.renew(&s,&l,50,&a).unwrap(); q.advance(20).unwrap(); assert_eq!(q.state(&s,"a",10),Ok(State::CancelRequested));
    assert_eq!(q.renew(&s,&l,50,&a),Err(Error::State)); q.advance(64).unwrap();
    assert_eq!(q.renew(&s,&l,50,&a),Err(Error::State)); assert_eq!(q.state(&s,"a",10),Ok(State::Unknown));
}
#[test]
fn same_worker_and_same_job_are_not_concurrent() {
    let s=scope(); let mut q=Scheduler::new(s.clone(),0,3).unwrap(); let mut j=job("a");
    j.recurring=true; j.occurrences.push(Occurrence{due_ms:11,latest_start_ms:20}); let b=job("b");
    q.register(&s,j.clone()).unwrap(); q.register(&s,b.clone()).unwrap(); q.advance(11).unwrap();
    q.claim(&s,"a",10,"w",50,&auth(&s,&j)).unwrap();
    assert_eq!(q.claim(&s,"a",11,"w2",50,&auth(&s,&j)),Err(Error::State));
    assert_eq!(q.claim(&s,"b",10,"w",50,&auth(&s,&b)),Err(Error::Limit));
    assert!(q.claim(&s,"b",10,"w2",50,&auth(&s,&b)).is_ok());
}
#[test]
fn expired_pending_and_late_dispatch_are_denied() {
    let (s,mut q,j)=setup(); let a=auth(&s,&j); q.advance(19).unwrap();
    let l=q.claim(&s,"a",10,"w",90,&a).unwrap(); q.advance(21).unwrap();
    assert_eq!(q.start(&s,&l,&a),Err(Error::Denied)); q.advance(100).unwrap();
    assert_eq!(q.state(&s,"a",10),Ok(State::CancelRequested));
    let (s,mut q,_)=setup(); q.advance(100).unwrap(); assert_eq!(q.state(&s,"a",10),Ok(State::Expired));
}

#[test]
fn closing_without_resident_permission_drains_without_losing_pending_jobs(){
    let(s,mut q,j)=setup();let b=job("b");q.register(&s,b.clone()).unwrap();
    q.advance(10).unwrap();
    let lease=q.claim(&s,"a",10,"w",50,&auth(&s,&j)).unwrap();
    q.start(&s,&lease,&auth(&s,&j)).unwrap();
    let view=q.set_dispatch_mode(&s,DispatchMode::Draining,true).unwrap();
    assert_eq!(view.cancellation_requested,vec![lease.clone()]);
    assert_eq!(view.pending,1);assert_eq!(view.occupied,1);
    assert!(q.ready(&s).unwrap().is_empty());
    assert_eq!(q.renew(&s,&lease,50,&auth(&s,&j)),Err(Error::Denied));
    assert_eq!(q.claim(&s,"b",10,"w2",50,&auth(&s,&b)),Err(Error::Denied));
    q.set_dispatch_mode(&s,DispatchMode::Attached,true).unwrap();
    assert_eq!(q.state(&s,"a",10),Ok(State::CancelRequested));
    q.reconcile(&s,&lease,Outcome::Cancelled,true).unwrap();
    assert_eq!(q.ready(&s).unwrap(),vec![("b".into(),10)]);
}
#[test]
fn detached_keeps_existing_work_and_clock_failure_can_still_drain(){
    let(s,mut q,j)=setup();q.advance(10).unwrap();
    assert_eq!(q.set_dispatch_mode(&s,DispatchMode::Detached,false),Err(Error::Denied));
    q.set_dispatch_mode(&s,DispatchMode::Detached,true).unwrap();
    let lease=q.claim(&s,"a",10,"w",50,&auth(&s,&j)).unwrap();
    assert_eq!(q.advance(9),Err(Error::Clock));
    assert_eq!(q.set_dispatch_mode(&s,DispatchMode::Attached,true),Err(Error::Clock));
    assert_eq!(q.set_dispatch_mode(&s,DispatchMode::Draining,true).unwrap().cancellation_requested,vec![lease]);
}

#[test]
fn drained_queue_wakes_for_expiry_not_new_claim_and_resumes_only_eligible_jobs(){
    let(s,mut q,j)=setup();
    q.set_dispatch_mode(&s,DispatchMode::Draining,true).unwrap();
    assert_eq!(q.next_wakeup(&s),Ok(Some(21)));
    q.advance(21).unwrap();
    assert_eq!(q.state(&s,"a",10),Ok(State::Skipped));
    q.set_dispatch_mode(&s,DispatchMode::Attached,true).unwrap();
    assert!(q.ready(&s).unwrap().is_empty());
    assert_eq!(q.claim(&s,"a",10,"w",50,&auth(&s,&j)),Err(Error::State));
}
