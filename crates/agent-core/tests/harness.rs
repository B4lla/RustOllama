#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_agent_core::tools::{ToolCall, ToolError, ToolKind};
use ai_agent_core::{
    Error, Failure, Harness, Limits, Observation, Outcome, Proposal, Ticket, Usage,
};
use ai_domain::{ConversationId, EvidenceId, OwnerId, ProjectId, RunId, RunState, WorkspaceId};
use ai_tool_broker::{Action, Decision, Policy, Rule, Scope};

const READ: &str =
    r#"{"tool":"read","arguments":{"path":"src/main.rs","start_line":1,"lines":10}}"#;
const TEST: &str = r#"{"tool":"test","arguments":{"profile":"unit"}}"#;
const R1: [u8; 32] = [1; 32];
const R2: [u8; 32] = [2; 32];
fn scope() -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("workspace").unwrap(),
        project: Some(ProjectId::parse("project").unwrap()),
        conversation: Some(ConversationId::parse("chat").unwrap()),
    }
}
fn limits() -> Limits {
    Limits {
        model_steps: 12,
        tool_calls: 8,
        total_tokens: 300,
        deadline_ms: 100,
        repeats: 2,
    }
}
fn harness(id: &str, limits: Limits, require_tests: bool) -> Harness {
    Harness::new(
        RunId::parse(id).unwrap(),
        scope(),
        R1,
        limits,
        [
            ToolKind::Read,
            ToolKind::Search,
            ToolKind::Replace,
            ToolKind::Test,
        ]
        .into_iter()
        .collect(),
        [String::from("unit")].into_iter().collect(),
        require_tests,
    )
    .unwrap()
}
fn policy(action: Action, decision: Decision) -> Policy {
    Policy::new(vec![Rule {
        scope: scope(),
        action,
        decision,
        fingerprint: None,
    }])
}
fn submit(h: &mut Harness, p: Proposal<'_>) -> Result<(), Error> {
    let t = h.begin_model(1, 10, 10)?;
    h.submit_model(
        1,
        t.id,
        Some(Usage {
            prompt_tokens: 10,
            output_tokens: 5,
        }),
        p,
    )
}
fn observe(h: &mut Harness, ticket: Ticket, revision: [u8; 32]) -> Result<(), Error> {
    h.observe(
        1,
        ticket,
        Observation {
            outcome: Outcome::Success,
            revision,
            evidence: Some(EvidenceId::parse("fixture-evidence").unwrap()),
        },
    )
}
fn tool(h: &mut Harness, json: &str, action: Action, revision: [u8; 32]) -> Result<(), Error> {
    submit(h, Proposal::Tool(json))?;
    let p = policy(action, Decision::Allow);
    assert_eq!(h.evaluate(1, &p)?, Decision::Allow);
    let t = h.authorize(1, 10, &p, None)?;
    observe(h, t, revision)
}
fn replace() -> String {
    format!(
        r#"{{"tool":"replace","arguments":{{"path":"src/main.rs","expected_sha256":"{}","content":"fn main() {{}}"}}}}"#,
        "a".repeat(64)
    )
}

#[test]
fn lifecycle_and_ordered_metadata() {
    let mut h = harness("run", limits(), false);
    h.prepare(1).unwrap();
    tool(&mut h, READ, Action::Read, R1).unwrap();
    submit(&mut h, Proposal::Final("unverified model text")).unwrap();
    assert_eq!(h.state(), RunState::Completed);
    assert_eq!(h.confirmed_tokens(), 30);
    assert_eq!(h.records().len(), 1);
    assert_eq!(h.final_text(), Some("unverified model text"));
    assert_eq!(
        h.events().iter().map(|e| e.sequence).collect::<Vec<_>>(),
        (1..=h.events().len() as u64).collect::<Vec<_>>()
    );
    assert_eq!(h.begin_model(2, 1, 1), Err(Error::State));
}
#[test]
fn invalid_schema_paths_and_unknown_tools() {
    for input in [
        r#"{"tool":"shell","arguments":{}}"#,
        r#"{"tool":"read","arguments":{"path":"../a","start_line":1,"lines":1}}"#,
        r#"{"tool":"read","arguments":{"path":"C:\\a","start_line":1,"lines":1}}"#,
        r#"{"tool":"read","arguments":{"path":"a","start_line":0,"lines":1}}"#,
        r#"{"tool":"read","arguments":{"path":"NUL.txt","start_line":1,"lines":1}}"#,
        r#"{"tool":"read","arguments":{"path":"a","start_line":1,"lines":1,"admin":true}}"#,
        r#"{"tool":"read","arguments":{"path":"a","path":"b","start_line":1,"lines":1}}"#,
        r#"{"tool":"read","arguments":{"path":"a","start_line":1,"lines":1},"extra":true}"#,
    ] {
        assert!(ToolCall::parse(input).is_err(), "accepted {input}");
    }
    assert_eq!(ToolCall::parse(&"x".repeat(65537)), Err(ToolError::Size));
}
#[test]
fn canonical_hash_normalizes_order() {
    let a = ToolCall::parse(READ).unwrap();
    let b = ToolCall::parse(
        r#"{ "arguments": {"lines":10,"start_line":1,"path":"src/main.rs"},"tool":"read" }"#,
    )
    .unwrap();
    assert_eq!(a.fingerprint(), b.fingerprint());
}
#[test]
fn default_deny_and_disabled_profiles() {
    let mut h = harness("run", limits(), false);
    h.prepare(1).unwrap();
    submit(&mut h, Proposal::Tool(READ)).unwrap();
    assert_eq!(
        h.evaluate(1, &Policy::default()),
        Err(Error::Terminal(Failure::Denied))
    );
    let mut h = harness("other", limits(), false);
    h.prepare(1).unwrap();
    assert_eq!(
        submit(
            &mut h,
            Proposal::Tool(r#"{"tool":"test","arguments":{"profile":"arbitrary"}}"#)
        ),
        Err(Error::Terminal(Failure::InvalidTool(ToolError::Disabled)))
    );
}
#[test]
fn approval_bound_to_run_and_call() {
    let mut h = harness("run-a", limits(), false);
    h.prepare(1).unwrap();
    let mut other = harness("run-b", limits(), false);
    other.prepare(1).unwrap();
    let p = policy(Action::Read, Decision::Ask);
    submit(&mut h, Proposal::Tool(READ)).unwrap();
    submit(&mut other, Proposal::Tool(READ)).unwrap();
    assert_eq!(h.evaluate(1, &p), Ok(Decision::Ask));
    let approval = p.approve(h.pending().unwrap().1, 10, 20).unwrap();
    assert!(matches!(
        other.authorize(1, 11, &p, Some(approval)),
        Err(Error::Terminal(Failure::Denied))
    ));
    let approval = p.approve(h.pending().unwrap().1, 10, 20).unwrap();
    let ticket = h.authorize(1, 11, &p, Some(approval)).unwrap();
    observe(&mut h, ticket, R1).unwrap();
    submit(&mut h, Proposal::Tool(READ)).unwrap();
    assert!(matches!(
        h.authorize(1, 12, &p, None),
        Err(Error::Terminal(Failure::Denied))
    ));
}
#[test]
fn expired_or_revoked_approval_fails_closed() {
    for revoked in [false, true] {
        let mut h = harness("run", limits(), false);
        h.prepare(1).unwrap();
        submit(&mut h, Proposal::Tool(READ)).unwrap();
        let p = policy(Action::Read, Decision::Ask);
        h.evaluate(1, &p).unwrap();
        let approval = p.approve(h.pending().unwrap().1, 10, 20).unwrap();
        let deny = Policy::default();
        assert!(matches!(
            h.authorize(1, 20, if revoked { &deny } else { &p }, Some(approval)),
            Err(Error::Terminal(Failure::Denied))
        ));
    }
}
#[test]
fn repeat_limit_catches_nonconsecutive_calls() {
    let mut h = harness("run", limits(), false);
    h.prepare(1).unwrap();
    tool(&mut h, READ, Action::Read, R1).unwrap();
    tool(
        &mut h,
        r#"{"tool":"search","arguments":{"path":"src/main.rs","needle":"main"}}"#,
        Action::Read,
        R1,
    )
    .unwrap();
    tool(&mut h, READ, Action::Read, R1).unwrap();
    assert_eq!(
        submit(&mut h, Proposal::Tool(READ)),
        Err(Error::Terminal(Failure::Loop))
    );
}
#[test]
fn verified_revision_change_resets_repeat_key() {
    let mut h = harness(
        "run",
        Limits {
            repeats: 1,
            ..limits()
        },
        false,
    );
    h.prepare(1).unwrap();
    tool(&mut h, READ, Action::Read, R1).unwrap();
    tool(&mut h, &replace(), Action::Write, R2).unwrap();
    tool(&mut h, READ, Action::Read, R2).unwrap();
}
#[test]
fn old_tests_do_not_cover_new_revision() {
    let mut h = harness("run", limits(), true);
    h.prepare(1).unwrap();
    tool(&mut h, TEST, Action::Execute, R1).unwrap();
    tool(&mut h, &replace(), Action::Write, R2).unwrap();
    assert_eq!(
        submit(&mut h, Proposal::Final("tests passed")),
        Err(Error::Terminal(Failure::VerificationRequired))
    );
    assert!(h.final_text().is_none());
}
#[test]
fn current_test_evidence_allows_protocol_completion() {
    let mut h = harness("run", limits(), false);
    h.prepare(1).unwrap();
    tool(&mut h, &replace(), Action::Write, R2).unwrap();
    tool(&mut h, TEST, Action::Execute, R2).unwrap();
    submit(&mut h, Proposal::Final("done")).unwrap();
    assert_eq!(h.state(), RunState::Completed);
}
#[test]
fn missing_evidence_and_stale_observation_fail() {
    for (revision, evidence, expected) in [
        (R1, None, Failure::InvalidEvidence),
        (
            R2,
            Some(EvidenceId::parse("e").unwrap()),
            Failure::StaleRevision,
        ),
    ] {
        let mut h = harness("run", limits(), false);
        h.prepare(1).unwrap();
        submit(&mut h, Proposal::Tool(READ)).unwrap();
        let ticket = h
            .authorize(1, 10, &policy(Action::Read, Decision::Allow), None)
            .unwrap();
        assert_eq!(
            h.observe(
                1,
                ticket,
                Observation {
                    outcome: Outcome::Success,
                    revision,
                    evidence
                }
            ),
            Err(Error::Terminal(expected))
        );
        assert!(h.needs_reconciliation());
    }
}
#[test]
fn ambiguous_effect_is_not_replayed() {
    let mut h = harness("run", limits(), false);
    h.prepare(1).unwrap();
    submit(&mut h, Proposal::Tool(&replace())).unwrap();
    let t = h
        .authorize(1, 10, &policy(Action::Write, Decision::Allow), None)
        .unwrap();
    assert_eq!(
        h.observe(
            1,
            t,
            Observation {
                outcome: Outcome::Ambiguous,
                revision: R1,
                evidence: None
            }
        ),
        Err(Error::Terminal(Failure::ToolFailed))
    );
    assert!(h.needs_reconciliation());
    assert_eq!(h.begin_model(2, 1, 1), Err(Error::State));
}
#[test]
fn model_and_tool_budgets_are_separate() {
    let mut h = harness(
        "run",
        Limits {
            model_steps: 1,
            ..limits()
        },
        false,
    );
    h.prepare(1).unwrap();
    tool(&mut h, READ, Action::Read, R1).unwrap();
    assert_eq!(
        h.begin_model(1, 1, 1),
        Err(Error::Terminal(Failure::ModelBudget))
    );
    let mut h = harness(
        "run",
        Limits {
            tool_calls: 1,
            ..limits()
        },
        false,
    );
    h.prepare(1).unwrap();
    tool(&mut h, READ, Action::Read, R1).unwrap();
    assert_eq!(
        submit(&mut h, Proposal::Tool(READ)),
        Err(Error::Terminal(Failure::ToolBudget))
    );
}
#[test]
fn usage_unknown_and_mismatched_fail_closed() {
    for usage in [
        None,
        Some(Usage {
            prompt_tokens: 10,
            output_tokens: 11,
        }),
        Some(Usage {
            prompt_tokens: 9,
            output_tokens: 1,
        }),
    ] {
        let mut h = harness("run", limits(), false);
        h.prepare(1).unwrap();
        let turn = h.begin_model(1, 10, 10).unwrap();
        assert!(
            h.submit_model(1, turn.id, usage, Proposal::Final("answer"))
                .is_err()
        );
        assert!(!h.usage_known());
        assert_eq!(h.state(), RunState::Failed);
    }
    let mut h = harness(
        "run",
        Limits {
            total_tokens: 19,
            ..limits()
        },
        false,
    );
    h.prepare(1).unwrap();
    assert_eq!(
        h.begin_model(1, 10, 10),
        Err(Error::Terminal(Failure::TokenBudget))
    );
}
#[test]
fn timeout_and_cancel_mark_unresolved_effects() {
    let mut h = harness("run", limits(), false);
    h.prepare(1).unwrap();
    submit(&mut h, Proposal::Tool(READ)).unwrap();
    let _ticket = h
        .authorize(1, 10, &policy(Action::Read, Decision::Allow), None)
        .unwrap();
    assert_eq!(h.tick(100), Err(Error::Terminal(Failure::Deadline)));
    assert!(h.needs_reconciliation());
    let mut h = harness("other", limits(), false);
    h.prepare(1).unwrap();
    h.begin_model(1, 10, 10).unwrap();
    h.cancel(2).unwrap();
    assert_eq!(h.state(), RunState::Cancelled);
    assert!(!h.usage_known());
}
#[test]
fn rejects_stale_turn_and_cross_run_ticket() {
    let mut h = harness("run", limits(), false);
    h.prepare(1).unwrap();
    let t = h.begin_model(1, 10, 10).unwrap();
    assert_eq!(
        h.submit_model(1, t.id + 1, None, Proposal::Final("wrong")),
        Err(Error::Stale)
    );
    h.submit_model(
        1,
        t.id,
        Some(Usage {
            prompt_tokens: 10,
            output_tokens: 1,
        }),
        Proposal::Tool(READ),
    )
    .unwrap();
    let p = policy(Action::Read, Decision::Allow);
    let ticket = h.authorize(1, 10, &p, None).unwrap();
    let mut other = harness("other", limits(), false);
    other.prepare(1).unwrap();
    submit(&mut other, Proposal::Tool(READ)).unwrap();
    let own = other.authorize(1, 10, &p, None).unwrap();
    assert_eq!(observe(&mut other, ticket, R1), Err(Error::Stale));
    observe(&mut other, own, R1).unwrap();
}
