#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_agent_core::resilience::{
    Claim, ClaimKind, FinalReview, MAX_ARTIFACT_BYTES, Next, ReviewPolicy, TransientClass,
};
use ai_agent_core::session::{Dispatch, Feedback, OutputKind, Session, ToolOutput};
use ai_agent_core::tools::{MAX_WIRE_BYTES, ToolKind, digest};
use ai_agent_core::{Error, Failure, Harness, Limits, Usage};
use ai_domain::{ConversationId, EvidenceId, OwnerId, ProjectId, RunId, RunState, WorkspaceId};
use ai_tool_broker::{Decision, Policy, Rule, Scope};

const R: [u8; 32] = [1; 32];
const READ: &str = r#"{"tool":"read","arguments":{"path":"src/a","start_line":1,"lines":2}}"#;
fn session() -> Session {
    let scope = Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("workspace").unwrap(),
        project: Some(ProjectId::parse("project").unwrap()),
        conversation: Some(ConversationId::parse("chat").unwrap()),
    };
    let h = Harness::new(
        RunId::parse("run").unwrap(),
        scope,
        R,
        Limits {
            model_steps: 20,
            tool_calls: 20,
            total_tokens: 1000,
            deadline_ms: 100,
            repeats: 8,
        },
        [ToolKind::Read, ToolKind::Search].into_iter().collect(),
        Default::default(),
        false,
    )
    .unwrap();
    Session::new(
        h,
        ReviewPolicy {
            retry_budget: 2,
            cycle_repeats: 2,
            required_profiles: Default::default(),
        },
        0,
    )
    .unwrap()
}
fn usage() -> Option<Usage> {
    Some(Usage {
        prompt_tokens: 10,
        output_tokens: 4,
    })
}
fn evidence() -> EvidenceId {
    EvidenceId::parse("e1").unwrap()
}
fn propose(s: &mut Session) {
    let turn = s.begin_model(1, 10, 10).unwrap().turn;
    s.delta(1, turn.id, 0, OutputKind::Tool, &READ[..20])
        .unwrap();
    assert!(s.harness().pending().is_none());
    s.delta(1, turn.id, 1, OutputKind::Tool, &READ[20..])
        .unwrap();
    s.finish_model(1, turn.id, usage(), None).unwrap();
}
fn policy(s: &Session, decision: Decision) -> Policy {
    let req = s.harness().pending().unwrap().1.clone();
    Policy::new(vec![Rule {
        scope: req.scope,
        action: req.action,
        decision,
        fingerprint: Some(req.fingerprint),
    }])
}
fn dispatch(s: &mut Session) -> Dispatch {
    propose(s);
    let p = policy(s, Decision::Allow);
    assert_eq!(s.evaluate(1, &p), Ok(Decision::Allow));
    s.authorize(1, 1, &p, None).unwrap()
}

#[test]
fn streamed_tool_requires_completion_and_authorization_then_feedback_is_exact() {
    let mut s = session();
    let d = dispatch(&mut s);
    let p = policy(&s, Decision::Allow);
    assert!(s.authorize(1, 1, &p, None).is_err());
    let bytes = b"untrusted content".to_vec();
    assert_eq!(
        s.complete_tool(
            2,
            d.binding.clone(),
            R,
            evidence(),
            ToolOutput::Read(bytes.clone())
        ),
        Ok(Next::Continue)
    );
    let input = s.begin_model(3, 10, 10).unwrap();
    let f = input.feedback.unwrap();
    assert_eq!(f.binding, d.binding);
    assert_eq!(f.evidence, evidence());
    assert!(matches!(f.output,Feedback::Read(v) if v==bytes));
    let text = "resultado";
    s.delta(3, input.turn.id, 0, OutputKind::Final, text)
        .unwrap();
    let review = FinalReview {
        text_sha256: digest(text.as_bytes()),
        revision: R,
        claims: vec![Claim {
            start: 0,
            end: text.len(),
            kind: ClaimKind::Fact,
            evidence: vec![evidence()],
        }],
    };
    s.finish_model(3, input.turn.id, usage(), Some(&review))
        .unwrap();
    assert_eq!(s.harness().state(), RunState::Completed);
}
#[test]
fn stale_turn_does_not_consume_current_stream() {
    let mut s = session();
    let t = s.begin_model(1, 10, 10).unwrap().turn;
    assert_eq!(
        s.delta(1, t.id + 1, 0, OutputKind::Tool, READ),
        Err(Error::Stale)
    );
    assert_eq!(
        s.finish_model(1, t.id + 1, usage(), None),
        Err(Error::Stale)
    );
    s.delta(1, t.id, 0, OutputKind::Tool, READ).unwrap();
    s.finish_model(1, t.id, usage(), None).unwrap();
}
#[test]
fn invalid_streams_fail_closed() {
    for case in 0..5 {
        let mut s = session();
        let t = s.begin_model(1, 10, 10).unwrap().turn;
        s.delta(1, t.id, 0, OutputKind::Tool, "{").unwrap();
        let big = "x".repeat(MAX_WIRE_BYTES);
        let (seq, kind, chunk) = match case {
            0 => (0, OutputKind::Tool, "x"),
            1 => (2, OutputKind::Tool, "x"),
            2 => (1, OutputKind::Final, "x"),
            3 => (1, OutputKind::Tool, big.as_str()),
            _ => (1, OutputKind::Tool, ""),
        };
        assert_eq!(
            s.delta(1, t.id, seq, kind, chunk),
            Err(Error::Terminal(Failure::InvalidText))
        );
        assert!(s.harness().pending().is_none());
        assert!(!s.harness().usage_known());
    }
}
#[test]
fn plain_text_is_not_a_tool_and_unreviewed_final_fails() {
    let mut s = session();
    let t = s.begin_model(1, 10, 10).unwrap().turn;
    s.delta(1, t.id, 0, OutputKind::Final, READ).unwrap();
    assert_eq!(
        s.finish_model(1, t.id, usage(), None),
        Err(Error::Terminal(Failure::VerificationRequired))
    );
    assert!(s.harness().pending().is_none());
}
#[test]
fn approval_and_live_denial_prevent_dispatch() {
    let mut s = session();
    propose(&mut s);
    let ask = policy(&s, Decision::Ask);
    assert_eq!(s.evaluate(1, &ask), Ok(Decision::Ask));
    assert_eq!(s.harness().state(), RunState::Approval);
    let deny = policy(&s, Decision::Deny);
    assert!(matches!(
        s.authorize(1, 1, &deny, None),
        Err(Error::Terminal(Failure::Denied))
    ));
}
#[test]
fn stale_receipt_does_not_consume_ticket_and_oversize_is_uncertain() {
    let mut s = session();
    let d = dispatch(&mut s);
    let mut wrong = d.binding.clone();
    wrong.request_fingerprint = [0; 32];
    assert_eq!(
        s.complete_tool(2, wrong, R, evidence(), ToolOutput::Read(vec![])),
        Err(Error::Stale)
    );
    assert_eq!(
        s.complete_tool(
            2,
            d.binding.clone(),
            R,
            evidence(),
            ToolOutput::Read(vec![0; MAX_ARTIFACT_BYTES + 1])
        ),
        Err(Error::Terminal(Failure::InvalidEvidence))
    );
    assert_eq!(s.harness().unresolved_call(), Some(&d.binding));
}
#[test]
fn confirmed_transient_yields_feedback_without_replaying() {
    let mut s = session();
    let d = dispatch(&mut s);
    assert_eq!(
        s.complete_tool(
            2,
            d.binding,
            R,
            evidence(),
            ToolOutput::TransientNoEffect(TransientClass::Busy)
        ),
        Ok(Next::ReplanRead)
    );
    assert!(s.harness().pending().is_none());
    let f = s.begin_model(3, 10, 10).unwrap().feedback.unwrap();
    assert!(matches!(
        f.output,
        Feedback::ReplanRead(TransientClass::Busy)
    ));
}
#[test]
fn pause_only_between_turns_preserves_feedback_and_deadline() {
    let mut s = session();
    let d = dispatch(&mut s);
    assert!(s.pause(1).is_err());
    s.complete_tool(2, d.binding, R, evidence(), ToolOutput::Read(vec![1]))
        .unwrap();
    s.pause(3).unwrap();
    assert!(s.is_paused());
    assert!(s.begin_model(4, 10, 10).is_err());
    s.resume(5).unwrap();
    assert!(s.begin_model(6, 10, 10).unwrap().feedback.is_some());
    assert!(s.pause(7).is_err());
    s.interrupt(8).unwrap();
    assert!(!s.harness().usage_known());
    let mut s = session();
    s.pause(1).unwrap();
    assert_eq!(s.tick(100), Err(Error::Terminal(Failure::Deadline)));
    assert!(!s.is_paused());
}
#[test]
fn cancellation_retains_inflight_binding_without_replay() {
    let mut s = session();
    let d = dispatch(&mut s);
    s.cancel(2).unwrap();
    assert_eq!(s.harness().unresolved_call(), Some(&d.binding));
    assert_eq!(
        s.complete_tool(3, d.binding, R, evidence(), ToolOutput::Read(vec![])),
        Err(Error::State)
    );
}
