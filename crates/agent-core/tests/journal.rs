#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_agent_core::{Harness, Limits, Usage, Error, Failure};
use ai_agent_core::journal::*;
use ai_agent_core::resilience::{ReviewPolicy, Next, TransientClass, Reconciliation, Disposition};
use ai_agent_core::session::{OutputKind, ToolOutput, Dispatch};
use ai_agent_core::tools::ToolKind;
use ai_domain::{OwnerId, WorkspaceId, ProjectId, ConversationId, RunId, EvidenceId, RunState};
use ai_tool_broker::{Scope, Policy, Rule, Decision};
use std::{cell::RefCell, io, rc::Rc};

const R: [u8;32] = [1;32];
const READ: &str = r#"{"tool":"read","arguments":{"path":"src/a","start_line":1,"lines":2}}"#;
#[derive(Clone, Default)]
struct Sink(Rc<RefCell<(Vec<u8>, bool)>>);
impl JournalSink for Sink {
    fn append(&mut self, bytes: &[u8]) -> io::Result<()> {
        let mut data=self.0.borrow_mut();
        if data.1 { return Err(io::Error::other("fixture storage failure")); }
        data.0.extend_from_slice(bytes);
        Ok(())
    }
}
fn identity() -> Identity {
    Identity { run:"run".into(), owner:"owner".into(), workspace:"workspace".into(),
        project:Some("project".into()), conversation:Some("chat".into()) }
}
fn harness() -> Harness {
    let scope=Scope { owner:OwnerId::parse("owner").unwrap(),workspace:WorkspaceId::parse("workspace").unwrap(),
        project:Some(ProjectId::parse("project").unwrap()),conversation:Some(ConversationId::parse("chat").unwrap()) };
    Harness::new(RunId::parse("run").unwrap(),scope,R,
        Limits { model_steps:30,tool_calls:30,total_tokens:2000,deadline_ms:1000,repeats:16 },
        [ToolKind::Read].into_iter().collect(),Default::default(),false).unwrap()
}
fn journal<S:JournalSink>(sink:S, threshold:u32) -> JournaledSession<S> {
    JournaledSession::new(harness(),ReviewPolicy { retry_budget:8,cycle_repeats:2,required_profiles:Default::default() },
        sink,RetryPolicy { initial_ms:10,max_ms:20,max_consecutive:threshold },0).unwrap()
}
fn prepare<S:JournalSink>(j:&mut JournaledSession<S>,now:u64) -> Policy {
    let t=j.begin_model(now,10,10).unwrap().turn;
    j.delta(now,t.id,0,OutputKind::Tool,READ).unwrap();
    j.finish_model(now,t.id,Some(Usage { prompt_tokens:10,output_tokens:4 }),None).unwrap();
    let req=j.harness().pending().unwrap().1.clone();
    Policy::new(vec![Rule { scope:req.scope,action:req.action,decision:Decision::Allow,fingerprint:Some(req.fingerprint) }])
}
fn dispatch<S:JournalSink>(j:&mut JournaledSession<S>,now:u64) -> Dispatch {
    let p=prepare(j,now);
    j.authorize(now,now,&p,None).unwrap()
}
fn ev(id:&str) -> EvidenceId { EvidenceId::parse(id).unwrap() }
fn inspect(s:&Sink) -> Recovery { recover(s.0.borrow().0.as_slice(),&identity()).unwrap() }

#[test]
fn intent_is_written_before_dispatch_and_recovery_never_replays() {
    let s=Sink::default(); let mut j=journal(s.clone(),3);
    let d=dispatch(&mut j,1);
    let r=inspect(&s);
    assert_eq!(r.last.operation,Operation::DispatchIntent);
    assert_eq!(r.last.state,State::RunningTool);
    assert_eq!(r.effective_state,State::Interrupted);
    assert!(r.requires_reconciliation);
    assert_eq!(r.last.uncertain.unwrap().request,d.binding.request_fingerprint);
}
#[test]
fn failure_to_persist_dispatch_poisoned_without_returning_arguments() {
    let s=Sink::default(); let mut j=journal(s.clone(),3);
    let p=prepare(&mut j,1);
    s.0.borrow_mut().1=true;
    assert!(matches!(j.authorize(1,1,&p,None),Err(JournalError::Io(_))));
    assert!(j.poisoned());
    assert_eq!(j.harness().state(),RunState::Interrupted);
    assert!(matches!(j.begin_model(2,10,10),Err(JournalError::Poisoned)));
    assert_eq!(inspect(&s).last.state,State::ToolRequest);
}
#[test]
fn failed_receipt_commit_keeps_prior_intent_uncertain_on_disk() {
    let s=Sink::default(); let mut j=journal(s.clone(),3);
    let d=dispatch(&mut j,1);
    s.0.borrow_mut().1=true;
    assert!(matches!(j.complete_tool(2,d.binding,R,ev("e"),ToolOutput::Read(b"secret-result".to_vec())),Err(JournalError::Io(_))));
    assert!(j.poisoned()); assert!(inspect(&s).requires_reconciliation);
}
#[test]
fn receipt_metadata_excludes_raw_results_and_model_arguments() {
    let s=Sink::default(); let mut j=journal(s.clone(),3);
    let d=dispatch(&mut j,1);
    assert_eq!(j.complete_tool(2,d.binding,R,ev("e"),ToolOutput::Read(b"secret-result".to_vec())).unwrap(),Next::Continue);
    let r=inspect(&s);
    let receipt=r.last.receipt.unwrap();
    assert_eq!(receipt.bytes,vec![13]);
    assert_eq!(receipt.evidence,"e");
    assert!(!r.requires_reconciliation);
    let raw=String::from_utf8(s.0.borrow().0.clone()).unwrap();
    assert!(!raw.contains("secret-result")); assert!(!raw.contains("src/a"));
    j.begin_model(3,10,10).unwrap();
    let r=inspect(&s); assert!(!r.usage_known); assert!(r.last.model_in_flight);
}
#[test]
fn bounded_backoff_and_circuit_do_not_replay() {
    let s=Sink::default(); let mut j=journal(s.clone(),3);
    let transient=||ToolOutput::TransientNoEffect(TransientClass::Busy);
    let d=dispatch(&mut j,1);
    assert_eq!(j.complete_tool(2,d.binding,R,ev("e1"),transient()).unwrap(),Next::ReplanRead);
    assert_eq!(j.retry_at_ms(),Some(12));
    assert!(matches!(j.begin_model(11,10,10),Err(JournalError::Backoff { until_ms:12 })));
    let d=dispatch(&mut j,12);
    j.complete_tool(13,d.binding,R,ev("e2"),transient()).unwrap();
    assert_eq!(j.retry_at_ms(),Some(33));
    // The existing harness independently caps identical read retries at two.
    let d=dispatch(&mut j,33);
    assert!(matches!(j.complete_tool(34,d.binding,R,ev("e3"),transient()),Err(JournalError::Harness(Error::Terminal(Failure::ToolFailed)))));
    assert_eq!(inspect(&s).effective_state,State::Failed);
    assert!(!inspect(&s).requires_reconciliation);
}
#[test]
fn circuit_can_stop_before_retry_budget_and_deadline_still_applies() {
    let s=Sink::default(); let mut j=journal(s.clone(),1);
    let d=dispatch(&mut j,1);
    assert!(matches!(j.complete_tool(2,d.binding,R,ev("e"),ToolOutput::TransientNoEffect(TransientClass::Busy)),Err(JournalError::Harness(Error::Terminal(Failure::ToolFailed)))));
    assert!(!inspect(&s).requires_reconciliation);
    let s=Sink::default(); let mut j=journal(s.clone(),3);
    let d=dispatch(&mut j,990);
    j.complete_tool(995,d.binding,R,ev("e"),ToolOutput::TransientNoEffect(TransientClass::Busy)).unwrap();
    assert!(matches!(j.begin_model(1000,10,10),Err(JournalError::Harness(Error::Terminal(Failure::Deadline)))));
    assert_eq!(inspect(&s).effective_state,State::Failed);
}
#[test]
fn reconciliation_is_recorded_without_reopening() {
    let s=Sink::default(); let mut j=journal(s.clone(),3);
    let d=dispatch(&mut j,1); j.cancel(2).unwrap();
    assert!(inspect(&s).requires_reconciliation);
    j.reconcile_terminal(Reconciliation { binding:d.binding, disposition:Disposition::ConfirmedNoEffect,
        evidence:ev("checked"), observed_revision:R },true).unwrap();
    let r=inspect(&s);
    assert_eq!(r.effective_state,State::Cancelled);
    assert_eq!(r.last.resolution.unwrap().disposition,"no_effect");
    assert!(!r.requires_reconciliation);
}
#[test]
fn wrong_identity_corruption_and_truncated_tail_fail_closed() {
    let s=Sink::default(); let mut j=journal(s.clone(),3); dispatch(&mut j,1);
    let raw=s.0.borrow().0.clone();
    let mut wrong=identity(); wrong.owner="other".into();
    assert!(matches!(recover(raw.as_slice(),&wrong),Err(JournalError::Integrity)));
    assert!(matches!(recover(&raw[..raw.len()-1],&identity()),Err(JournalError::Integrity)));
    let mut corrupted=raw.clone(); corrupted[1]=b'!';
    assert!(matches!(recover(corrupted.as_slice(),&identity()),Err(JournalError::Integrity)));
    let first=raw.iter().position(|b| *b==b'\n').unwrap()+1;
    assert!(matches!(recover(&raw[first..],&identity()),Err(JournalError::Integrity)));
}
#[test]
fn real_file_sink_exclusive_creation_and_metadata_recovery() {
    let path=std::env::temp_dir().join(format!("rustollama-f06-journal-{}-{:?}.jsonl",std::process::id(),std::thread::current().id()).replace(['(',')'],""));
    let file=FileJournal::create(&path).unwrap();
    assert!(FileJournal::create(&path).is_err());
    let mut j=journal(file,3); dispatch(&mut j,1); j.interrupt(2).unwrap(); drop(j);
    let r=recover(std::fs::File::open(&path).unwrap(),&identity()).unwrap();
    assert_eq!(r.effective_state,State::Interrupted);
    assert!(r.requires_reconciliation);
    std::fs::remove_file(path).unwrap();
}
