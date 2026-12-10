#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_agent_core::{Harness, Limits, Usage, Error, Failure};
use ai_agent_core::driver::*;
use ai_agent_core::journal::{JournaledSession, JournalSink, JournalError, RetryPolicy};
use ai_agent_core::resilience::{ReviewPolicy, FinalReview, Claim, ClaimKind, Next};
use ai_agent_core::session::{OutputKind, ToolOutput};
use ai_agent_core::tools::{ToolKind, digest};
use ai_domain::{OwnerId, WorkspaceId, ProjectId, ConversationId, RunId, EvidenceId, RunState};
use ai_tool_broker::{Scope, Policy, Rule, Decision};
use std::io;

const R: [u8;32] = [1;32];
const READ: &str = r#"{"tool":"read","arguments":{"path":"src/a","start_line":1,"lines":2}}"#;
#[derive(Default)]
struct Sink(Vec<u8>);
impl JournalSink for Sink {
    fn append(&mut self, frame: &[u8]) -> io::Result<()> {
        self.0.extend_from_slice(frame); Ok(())
    }
}
fn pin(mode:Mode) -> ModelPin {
    ModelPin { runtime:[1;32],model:[2;32],tokenizer:[3;32],template:[4;32],mode }
}
fn driver(mode:Mode, opened:bool) -> Driver<Sink> {
    let scope=Scope { owner:OwnerId::parse("owner").unwrap(),workspace:WorkspaceId::parse("workspace").unwrap(),
        project:Some(ProjectId::parse("project").unwrap()),conversation:Some(ConversationId::parse("chat").unwrap()) };
    let h=Harness::new(RunId::parse("run").unwrap(),scope,R,
        Limits { model_steps:20,tool_calls:20,total_tokens:2000,deadline_ms:1000,repeats:8 },
        [ToolKind::Read].into_iter().collect(),Default::default(),false).unwrap();
    let j=JournaledSession::new(h,ReviewPolicy { retry_budget:2,cycle_repeats:2,required_profiles:Default::default() },
        Sink::default(),RetryPolicy { initial_ms:10,max_ms:20,max_consecutive:3 },0).unwrap();
    let tools=if opened { [ToolKind::Read].into_iter().collect() } else { Default::default() };
    Driver::new(j,pin(mode),tools).unwrap()
}
fn prompt(d:&Driver<Sink>) -> PreparedPrompt {
    PreparedPrompt { model:d.model_pin().clone(),revision:d.revision(),feedback:d.feedback().map(|f| f.evidence.clone()),
        text:"exact host prompt".into(),prompt_tokens:10,max_output:10 }
}
fn begin(d:&mut Driver<Sink>,now:u64) -> ModelBinding {
    let p=prompt(d);d.begin(now,p).unwrap().binding
}
fn usage() -> Option<Usage> { Some(Usage { prompt_tokens:10,output_tokens:4 }) }
fn review(text:&str,refs:Vec<EvidenceId>) -> FinalReview {
    FinalReview { text_sha256:digest(text.as_bytes()),revision:R,
        claims:vec![Claim { start:0,end:text.len(),kind:if refs.is_empty() { ClaimKind::Proposal } else { ClaimKind::Fact },evidence:refs }] }
}
fn ev(id:&str) -> EvidenceId { EvidenceId::parse(id).unwrap() }
fn native_tool(d:&mut Driver<Sink>,now:u64) {
    let b=begin(d,now);
    d.native_delta(now,&b,0,OutputKind::Tool,&READ[..20]).unwrap();
    d.native_delta(now,&b,1,OutputKind::Tool,&READ[20..]).unwrap();
    d.native_end(now,&b,EndReason::Tool,usage()).unwrap();
}
fn policy(d:&Driver<Sink>,decision:Decision) -> Policy {
    let req=d.pending_request().unwrap().1.clone();
    Policy::new(vec![Rule { scope:req.scope,action:req.action,decision,fingerprint:Some(req.fingerprint) }])
}
fn live(d:&Driver<Sink>) -> LiveTool {
    let (binding,_)=d.pending_request().unwrap();
    LiveTool { revision:binding.revision,binding,profile_fingerprint:None,isolation_ready:true }
}
fn chat_complete(d:&mut Driver<Sink>,b:&ModelBinding,text:&str) {
    let line=serde_json::json!({"type":"text","content":text}).to_string();
    d.chat_line(2,b,line.as_bytes()).unwrap();
    d.chat_line(2,b,br#"{"type":"finish","reason":"stop"}"#).unwrap();
    d.chat_line(2,b,br#"{"type":"usage","usage":{"prompt_tokens":10,"completion_tokens":4,"total_tokens":14}}"#).unwrap();
    d.chat_line(2,b,br#"{"type":"done"}"#).unwrap();
}

#[test]
fn chat_protocol_requires_process_exit_and_separate_final_review() {
    let mut d=driver(Mode::ChatOnly,false);
    let b=begin(&mut d,1);
    chat_complete(&mut d,&b,"proposal");
    assert_eq!(d.phase(),Phase::Generating);
    assert!(d.final_candidate().is_none());
    d.chat_exit(3,&b,true).unwrap();
    assert_eq!(d.phase(),Phase::ReviewFinal);
    assert_eq!(d.final_candidate().unwrap().1,"proposal");
    assert!(d.stop_target().is_none());
    d.review_final(4,&b,&review("proposal",vec![])).unwrap();
    assert_eq!(d.phase(),Phase::Terminal(RunState::Completed));
    assert_eq!(d.harness().confirmed_tokens(),14);
}
#[test]
fn chat_text_that_looks_like_tool_is_never_dispatched() {
    let mut d=driver(Mode::ChatOnly,false);let b=begin(&mut d,1);
    chat_complete(&mut d,&b,READ);d.chat_exit(3,&b,true).unwrap();
    assert!(d.pending_request().is_none());
    d.review_final(4,&b,&review(READ,vec![])).unwrap();
    assert!(d.harness().records().is_empty());
}
#[test]
fn chat_rejects_truncation_nonzero_exit_duplicate_usage_and_unknown_events() {
    for case in 0..5 {
        let mut d=driver(Mode::ChatOnly,false);let b=begin(&mut d,1);
        let result=match case {
            0=>d.chat_exit(2,&b,true),
            1=>{chat_complete(&mut d,&b,"x");d.chat_exit(3,&b,false)},
            2=>d.chat_line(2,&b,br#"{"type":"tool","content":"x"}"#),
            3=>{
                let u=br#"{"type":"usage","usage":{"prompt_tokens":10,"completion_tokens":4,"total_tokens":14}}"#;
                d.chat_line(2,&b,u).unwrap();d.chat_line(2,&b,u)
            }
            _=>d.chat_line(2,&b,br#"{"type":"usage","usage":{"prompt_tokens":10,"completion_tokens":4,"total_tokens":99}}"#),
        };
        assert!(result.is_err());
        assert_eq!(d.phase(),Phase::Terminal(RunState::Failed));
        assert!(d.final_candidate().is_none());
    }
}
#[test]
fn model_identity_revision_and_feedback_are_bound_before_budget_reservation() {
    let mut d=driver(Mode::Structured,true);
    let mut p=prompt(&d);p.model.model=[9;32];
    assert!(matches!(d.begin(1,p),Err(DriverError::StaleModel)));
    let mut p=prompt(&d);p.revision=[9;32];
    assert!(matches!(d.begin(1,p),Err(DriverError::StalePrompt)));
    let mut p=prompt(&d);p.feedback=Some(ev("invented"));
    assert!(matches!(d.begin(1,p),Err(DriverError::StalePrompt)));
    let b=begin(&mut d,1);assert_eq!(b.turn,1);
    assert_eq!(b.prompt_hash,digest(b"exact host prompt"));
}
#[test]
fn stale_model_events_do_not_consume_current_stream() {
    let mut d=driver(Mode::Structured,true);let b=begin(&mut d,1);
    let mut stale=b.clone();stale.prompt_hash=[9;32];
    assert!(matches!(d.native_delta(2,&stale,0,OutputKind::Tool,READ),Err(DriverError::StaleModel)));
    d.native_delta(2,&b,0,OutputKind::Final,"text").unwrap();
    assert!(matches!(d.native_end(2,&stale,EndReason::Final,usage()),Err(DriverError::StaleModel)));
    d.native_end(2,&b,EndReason::Final,usage()).unwrap();
    d.review_final(2,&b,&review("text",vec![])).unwrap();
}
#[test]
fn native_stream_length_or_usage_mismatch_fails_closed() {
    let mut d=driver(Mode::Structured,true);let b=begin(&mut d,1);
    d.native_delta(1,&b,0,OutputKind::Tool,READ).unwrap();
    assert!(matches!(d.native_end(2,&b,EndReason::Length,usage()),Err(DriverError::Journal(JournalError::Harness(Error::Terminal(Failure::InvalidText))))));
    assert!(d.pending_request().is_none());
    let mut d=driver(Mode::Structured,true);let b=begin(&mut d,1);
    d.native_delta(1,&b,0,OutputKind::Final,"text").unwrap();
    assert!(matches!(d.native_end(2,&b,EndReason::Final,Some(Usage { prompt_tokens:9,output_tokens:4 })),
        Err(DriverError::Journal(JournalError::Harness(Error::Terminal(Failure::UsageMismatch))))));
}
#[test]
fn gates_default_closed_and_live_revision_required() {
    let mut d=driver(Mode::Structured,false);native_tool(&mut d,1);
    let p=policy(&d,Decision::Allow);
    assert!(matches!(d.evaluate(2,&p),Err(DriverError::GateClosed)));
    let g=live(&d);
    assert!(matches!(d.dispatch(2,2,&p,None,g),Err(DriverError::GateClosed)));
    let mut d=driver(Mode::Structured,true);native_tool(&mut d,1);
    let p=policy(&d,Decision::Allow);let mut g=live(&d);g.revision=[9;32];
    assert!(matches!(d.dispatch(2,2,&p,None,g),Err(DriverError::StaleTool)));
    let mut g=live(&d);g.isolation_ready=false;
    assert!(matches!(d.dispatch(2,2,&p,None,g),Err(DriverError::GateClosed)));
    assert_eq!(d.phase(),Phase::ToolPolicy);
}
#[test]
fn end_to_end_native_approval_result_feedback_and_review() {
    let mut d=driver(Mode::Structured,true);native_tool(&mut d,1);
    let p=policy(&d,Decision::Ask);let req=d.pending_request().unwrap().1.clone();
    assert_eq!(d.evaluate(2,&p).unwrap(),Decision::Ask);
    assert_eq!(d.phase(),Phase::Approval);
    let approval=p.approve(&req,2,10).unwrap();
    let g=live(&d);let dispatched=d.dispatch(3,3,&p,Some(approval),g).unwrap();
    assert_eq!(d.stop_target(),Some(StopTarget::Tool(dispatched.binding.clone())));
    assert_eq!(d.complete_tool(4,dispatched.binding,R,ev("read"),ToolOutput::Read(b"actual bytes".to_vec())).unwrap(),Next::Continue);
    assert_eq!(d.feedback().unwrap().evidence,ev("read"));
    let mut p=prompt(&d);p.feedback=None;
    assert!(matches!(d.begin(5,p),Err(DriverError::StalePrompt)));
    let b=begin(&mut d,5);assert!(d.feedback().is_none());
    d.native_delta(6,&b,0,OutputKind::Final,"verified").unwrap();
    d.native_end(6,&b,EndReason::Final,usage()).unwrap();
    d.review_final(7,&b,&review("verified",vec![ev("read")])).unwrap();
    assert_eq!(d.harness().state(),RunState::Completed);
}
#[test]
fn cancel_during_model_or_tool_never_reopens() {
    let mut d=driver(Mode::Structured,true);let b=begin(&mut d,1);
    assert_eq!(d.stop_target(),Some(StopTarget::Model(b.clone())));
    d.cancel(2).unwrap();
    assert!(!d.harness().usage_known());
    assert!(d.native_delta(3,&b,0,OutputKind::Tool,READ).is_err());
    let mut d=driver(Mode::Structured,true);native_tool(&mut d,1);
    let p=policy(&d,Decision::Allow);let g=live(&d);
    let t=d.dispatch(2,2,&p,None,g).unwrap();d.interrupt(3).unwrap();
    assert_eq!(d.harness().unresolved_call(),Some(&t.binding));
    assert!(d.complete_tool(4,t.binding,R,ev("late"),ToolOutput::Read(vec![])).is_err());
}
#[test]
fn pause_and_deadline_keep_original_budget() {
    let mut d=driver(Mode::Structured,true);d.pause(1).unwrap();
    assert_eq!(d.phase(),Phase::Paused);
    let p=prompt(&d);assert!(d.begin(2,p).is_err());
    d.resume(3).unwrap();let b=begin(&mut d,4);
    assert!(d.pause(5).is_err());
    d.native_delta(5,&b,0,OutputKind::Final,"candidate").unwrap();
    d.native_end(5,&b,EndReason::Final,usage()).unwrap();
    assert!(d.tick(1000).is_err());
    assert_eq!(d.phase(),Phase::Terminal(RunState::Failed));
}
