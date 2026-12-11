#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_agent_core::profiles::{Profile, ProfileCatalog};
use ai_agent_core::resilience::{
    Claim, ClaimKind, FinalReview, Next, ReceiptState, ReviewPolicy, TransientClass,
};
use ai_agent_core::session::{Dispatch, Feedback, OutputKind, Session, ToolOutput};
use ai_agent_core::tools::{ToolCall, ToolError, ToolKind, digest};
use ai_agent_core::{Error, Failure, Harness, Limits, Proposal, Usage};
use ai_domain::{ConversationId, EvidenceId, OwnerId, ProjectId, RunId, RunState, WorkspaceId};
use ai_tool_broker::{Action, Decision, Policy, Rule, Scope};

const R1: [u8; 32] = [1; 32];
const R2: [u8; 32] = [2; 32];
const PIN: [u8; 32] = [9; 32];
const CREATE: &str = r#"{"tool":"create","arguments":{"path":"src/new.rs","content":"new"}}"#;
const COMMAND: &str = r#"{"tool":"command","arguments":{"profile":"format"}}"#;
const GIT_READ: &str = r#"{"tool":"git_inspect","arguments":{"profile":"status"}}"#;
const GIT_WRITE: &str = r#"{"tool":"git_mutation","arguments":{"profile":"stage_selected"}}"#;
const TEST: &str = r#"{"tool":"test","arguments":{"profile":"unit"}}"#;
fn scope() -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("workspace").unwrap(),
        project: Some(ProjectId::parse("project").unwrap()),
        conversation: Some(ConversationId::parse("chat").unwrap()),
    }
}
fn base() -> Harness {
    Harness::new(
        RunId::parse("run").unwrap(),
        scope(),
        R1,
        Limits {
            model_steps: 30,
            tool_calls: 30,
            total_tokens: 2000,
            deadline_ms: 1000,
            repeats: 8,
        },
        [
            ToolKind::Read,
            ToolKind::Search,
            ToolKind::Replace,
            ToolKind::Test,
            ToolKind::Create,
            ToolKind::Command,
            ToolKind::GitInspect,
            ToolKind::GitMutation,
        ]
        .into_iter()
        .collect(),
        ["unit".to_owned()].into_iter().collect(),
        false,
    )
    .unwrap()
}
fn profile(kind: ToolKind, name: &str, pin: [u8; 32]) -> Profile {
    Profile {
        kind,
        name: name.to_owned(),
        fingerprint: pin,
    }
}
fn catalog(pin: [u8; 32]) -> ProfileCatalog {
    ProfileCatalog::new(vec![
        profile(ToolKind::Command, "format", pin),
        profile(ToolKind::GitInspect, "status", PIN),
        profile(ToolKind::GitMutation, "stage_selected", PIN),
    ])
    .unwrap()
}
fn session(pin: [u8; 32]) -> Session {
    let mut h = base();
    h.install_profiles(catalog(pin)).unwrap();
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
fn ev(id: &str) -> EvidenceId {
    EvidenceId::parse(id).unwrap()
}
fn usage() -> Option<Usage> {
    Some(Usage {
        prompt_tokens: 10,
        output_tokens: 4,
    })
}
fn propose(s: &mut Session, raw: &str) -> Result<(), Error> {
    let t = s.begin_model(1, 10, 10)?.turn;
    s.delta(1, t.id, 0, OutputKind::Tool, raw)?;
    s.finish_model(1, t.id, usage(), None)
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
fn dispatch(s: &mut Session, raw: &str, action: Action) -> Dispatch {
    propose(s, raw).unwrap();
    assert_eq!(s.harness().pending().unwrap().1.action, action);
    let p = policy(s, Decision::Allow);
    s.authorize(1, 1, &p, None).unwrap()
}
fn test_pass(s: &mut Session, rev: [u8; 32], id: &str) {
    let d = dispatch(s, TEST, Action::Execute);
    s.complete_tool(
        1,
        d.binding,
        rev,
        ev(id),
        ToolOutput::Test {
            profile: "unit".into(),
            exit_code: 0,
            report: b"ok".to_vec(),
        },
    )
    .unwrap();
}
fn finish(s: &mut Session, rev: [u8; 32], id: &str) -> Result<(), Error> {
    let text = "verified";
    let t = s.begin_model(1, 10, 10)?.turn;
    s.delta(1, t.id, 0, OutputKind::Final, text)?;
    let review = FinalReview {
        text_sha256: digest(text.as_bytes()),
        revision: rev,
        claims: vec![Claim {
            start: 0,
            end: text.len(),
            kind: ClaimKind::Fact,
            evidence: vec![ev(id)],
        }],
    };
    s.finish_model(1, t.id, usage(), Some(&review))
}

#[test]
fn raw_arguments_and_invalid_create_paths_are_rejected() {
    for raw in [
        r#"{"tool":"command","arguments":{"profile":"format","argv":["--force"]}}"#,
        r#"{"tool":"git_mutation","arguments":{"profile":"stage_selected","refspec":"main"}}"#,
        r#"{"tool":"git_inspect","arguments":{"profile":"../outside"}}"#,
        r#"{"tool":"create","arguments":{"path":"../new","content":"x"}}"#,
        r#"{"tool":"create","arguments":{"path":"src/a","content":"x","overwrite":true}}"#,
        r#"{"tool":"command","arguments":{"profile":"format","profile":"other"}}"#,
    ] {
        assert!(ToolCall::parse(raw).is_err());
    }
    assert_eq!(ToolCall::parse(CREATE).unwrap().action(), Action::Write);
    assert_eq!(ToolCall::parse(GIT_READ).unwrap().action(), Action::Read);
    assert_eq!(
        ToolCall::parse(GIT_WRITE).unwrap().action(),
        Action::GitMutation
    );
}
#[test]
fn catalog_rejects_duplicate_wrong_kind_and_zero_pin() {
    assert!(
        ProfileCatalog::new(vec![
            profile(ToolKind::Command, "x", PIN),
            profile(ToolKind::Command, "x", PIN)
        ])
        .is_err()
    );
    assert!(ProfileCatalog::new(vec![profile(ToolKind::Read, "x", PIN)]).is_err());
    assert!(ProfileCatalog::new(vec![profile(ToolKind::Command, "x", [0; 32])]).is_err());
    let mut h = base();
    h.install_profiles(catalog(PIN)).unwrap();
    assert_eq!(h.install_profiles(catalog(PIN)), Err(Error::Configuration));
}
#[test]
fn extended_tools_disabled_without_review_or_registered_profile() {
    let mut h = base();
    h.install_profiles(catalog(PIN)).unwrap();
    h.prepare(0).unwrap();
    let t = h.begin_model(1, 10, 10).unwrap();
    assert_eq!(
        h.submit_model(1, t.id, usage(), Proposal::Tool(CREATE)),
        Err(Error::Terminal(Failure::InvalidTool(ToolError::Disabled)))
    );
    let mut s = session(PIN);
    assert_eq!(
        propose(
            &mut s,
            r#"{"tool":"command","arguments":{"profile":"status"}}"#
        ),
        Err(Error::Terminal(Failure::InvalidTool(ToolError::Disabled)))
    );
}
#[test]
fn profile_pin_participates_in_approval_fingerprint_and_dispatch() {
    let mut a = session(PIN);
    let mut b = session([8; 32]);
    propose(&mut a, COMMAND).unwrap();
    propose(&mut b, COMMAND).unwrap();
    let a_req = a.harness().pending().unwrap().1.clone();
    let b_req = b.harness().pending().unwrap().1.clone();
    assert_ne!(a_req.fingerprint, b_req.fingerprint);
    let p = policy(&a, Decision::Ask);
    let approval = p.approve(&a_req, 1, 10).unwrap();
    assert_eq!(a.evaluate(1, &p).unwrap(), Decision::Ask);
    let d = a.authorize(1, 1, &p, Some(approval)).unwrap();
    assert_eq!(d.profile.unwrap().fingerprint, PIN);
    assert!(matches!(
        b.authorize(1, 1, &p, None),
        Err(Error::Terminal(Failure::Denied))
    ));
}
#[test]
fn creation_requires_absence_exact_bytes_and_new_revision() {
    for (absent, bytes, rev) in [
        (false, b"new".as_slice(), R2),
        (true, b"wrong".as_slice(), R2),
        (true, b"new".as_slice(), R1),
    ] {
        let mut s = session(PIN);
        let d = dispatch(&mut s, CREATE, Action::Write);
        assert_eq!(
            s.complete_tool(
                1,
                d.binding,
                rev,
                ev("e"),
                ToolOutput::Create {
                    prior_absent: absent,
                    after: bytes.to_vec()
                }
            ),
            Err(Error::Terminal(Failure::InvalidEvidence))
        );
        assert!(s.harness().needs_reconciliation());
    }
    let mut s = session(PIN);
    let d = dispatch(&mut s, CREATE, Action::Write);
    assert_eq!(
        s.complete_tool(
            1,
            d.binding,
            R2,
            ev("e"),
            ToolOutput::Create {
                prior_absent: true,
                after: b"new".to_vec()
            }
        )
        .unwrap(),
        Next::Continue
    );
    assert_eq!(
        finish(&mut s, R2, "e"),
        Err(Error::Terminal(Failure::VerificationRequired))
    );
}
#[test]
fn creation_can_complete_after_fresh_tests_and_feedback() {
    let mut s = session(PIN);
    let d = dispatch(&mut s, CREATE, Action::Write);
    s.complete_tool(
        1,
        d.binding,
        R2,
        ev("created"),
        ToolOutput::Create {
            prior_absent: true,
            after: b"new".to_vec(),
        },
    )
    .unwrap();
    let i = s.begin_model(1, 10, 10).unwrap();
    assert!(matches!(i.feedback.unwrap().output, Feedback::Created));
    s.delta(1, i.turn.id, 0, OutputKind::Tool, TEST).unwrap();
    s.finish_model(1, i.turn.id, usage(), None).unwrap();
    let p = policy(&s, Decision::Allow);
    let d = s.authorize(1, 1, &p, None).unwrap();
    s.complete_tool(
        1,
        d.binding,
        R2,
        ev("test"),
        ToolOutput::Test {
            profile: "unit".into(),
            exit_code: 0,
            report: b"ok".to_vec(),
        },
    )
    .unwrap();
    finish(&mut s, R2, "created").unwrap();
    assert_eq!(s.harness().state(), RunState::Completed);
}
#[test]
fn successful_command_invalidates_prior_tests_even_without_revision_change() {
    let mut s = session(PIN);
    test_pass(&mut s, R1, "old");
    let d = dispatch(&mut s, COMMAND, Action::Execute);
    s.complete_tool(
        1,
        d.binding,
        R1,
        ev("cmd"),
        ToolOutput::Command {
            profile_fingerprint: PIN,
            exit_code: 0,
            report: vec![1],
        },
    )
    .unwrap();
    assert_eq!(
        finish(&mut s, R1, "cmd"),
        Err(Error::Terminal(Failure::VerificationRequired))
    );
    let mut s = session(PIN);
    let d = dispatch(&mut s, COMMAND, Action::Execute);
    s.complete_tool(
        1,
        d.binding,
        R2,
        ev("cmd"),
        ToolOutput::Command {
            profile_fingerprint: PIN,
            exit_code: 0,
            report: vec![1],
        },
    )
    .unwrap();
    test_pass(&mut s, R2, "fresh");
    finish(&mut s, R2, "cmd").unwrap();
}
#[test]
fn failed_command_is_uncertain_and_never_success_evidence() {
    let mut s = session(PIN);
    let d = dispatch(&mut s, COMMAND, Action::Execute);
    assert_eq!(
        s.complete_tool(
            1,
            d.binding,
            R1,
            ev("e"),
            ToolOutput::Command {
                profile_fingerprint: PIN,
                exit_code: 7,
                report: vec![1]
            }
        ),
        Err(Error::Terminal(Failure::ToolFailed))
    );
    assert_eq!(s.harness().receipts()[0].state, ReceiptState::FailedCommand);
    assert!(s.harness().records().is_empty());
    assert!(s.harness().needs_reconciliation());
}
#[test]
fn command_wrong_profile_pin_and_transient_cannot_retry() {
    let mut s = session(PIN);
    let d = dispatch(&mut s, COMMAND, Action::Execute);
    assert_eq!(
        s.complete_tool(
            1,
            d.binding,
            R1,
            ev("e"),
            ToolOutput::Command {
                profile_fingerprint: [8; 32],
                exit_code: 0,
                report: vec![]
            }
        ),
        Err(Error::Terminal(Failure::InvalidEvidence))
    );
    let mut s = session(PIN);
    let d = dispatch(&mut s, COMMAND, Action::Execute);
    assert_eq!(
        s.complete_tool(
            1,
            d.binding,
            R1,
            ev("e"),
            ToolOutput::TransientNoEffect(TransientClass::Busy)
        ),
        Err(Error::Terminal(Failure::InvalidEvidence))
    );
}
#[test]
fn git_inspection_is_read_only_and_returns_typed_feedback() {
    let mut s = session(PIN);
    let d = dispatch(&mut s, GIT_READ, Action::Read);
    s.complete_tool(
        1,
        d.binding,
        R1,
        ev("git"),
        ToolOutput::GitInspect {
            profile_fingerprint: PIN,
            report: b"status".to_vec(),
        },
    )
    .unwrap();
    let i = s.begin_model(1, 10, 10).unwrap();
    assert!(matches!(i.feedback.unwrap().output,Feedback::GitInspected(v) if v==b"status"));
    let mut s = session(PIN);
    let d = dispatch(&mut s, GIT_READ, Action::Read);
    assert_eq!(
        s.complete_tool(
            1,
            d.binding,
            R2,
            ev("git"),
            ToolOutput::GitInspect {
                profile_fingerprint: PIN,
                report: vec![]
            }
        ),
        Err(Error::Terminal(Failure::InvalidEvidence))
    );
}
#[test]
fn git_mutation_requires_distinct_permission_revision_and_fresh_tests() {
    let mut s = session(PIN);
    propose(&mut s, GIT_WRITE).unwrap();
    let p = Policy::new(vec![Rule {
        scope: scope(),
        action: Action::Write,
        decision: Decision::Allow,
        fingerprint: None,
    }]);
    assert!(matches!(
        s.authorize(1, 1, &p, None),
        Err(Error::Terminal(Failure::Denied))
    ));
    let mut s = session(PIN);
    let d = dispatch(&mut s, GIT_WRITE, Action::GitMutation);
    assert_eq!(
        s.complete_tool(
            1,
            d.binding,
            R1,
            ev("git"),
            ToolOutput::GitMutation {
                profile_fingerprint: PIN,
                report: vec![]
            }
        ),
        Err(Error::Terminal(Failure::InvalidEvidence))
    );
    let mut s = session(PIN);
    let d = dispatch(&mut s, GIT_WRITE, Action::GitMutation);
    s.complete_tool(
        1,
        d.binding,
        R2,
        ev("git"),
        ToolOutput::GitMutation {
            profile_fingerprint: PIN,
            report: vec![],
        },
    )
    .unwrap();
    test_pass(&mut s, R2, "fresh");
    finish(&mut s, R2, "git").unwrap();
}
#[test]
fn receipt_kind_cannot_be_substituted() {
    let mut s = session(PIN);
    let d = dispatch(&mut s, GIT_READ, Action::Read);
    assert_eq!(
        s.complete_tool(1, d.binding, R1, ev("git"), ToolOutput::Read(vec![1])),
        Err(Error::Terminal(Failure::InvalidEvidence))
    );
}
