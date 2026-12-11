#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_agent_core::resilience::*;
use ai_agent_core::tools::{ToolKind, digest};
use ai_agent_core::{
    Error, Failure, Harness, Limits, Observation, Outcome, Proposal, Ticket, Usage,
};
use ai_domain::{ConversationId, EvidenceId, OwnerId, ProjectId, RunId, RunState, WorkspaceId};
use ai_tool_broker::{Decision, Policy, Rule, Scope};

const R1: [u8; 32] = [1; 32];
const R2: [u8; 32] = [2; 32];
const READ: &str = r#"{"tool":"read","arguments":{"path":"src/a","start_line":1,"lines":2}}"#;
const SEARCH: &str = r#"{"tool":"search","arguments":{"path":"src/a","needle":"x"}}"#;
const UNIT: &str = r#"{"tool":"test","arguments":{"profile":"unit"}}"#;
const LINT: &str = r#"{"tool":"test","arguments":{"profile":"lint"}}"#;
fn scope() -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("workspace").unwrap(),
        project: Some(ProjectId::parse("project").unwrap()),
        conversation: Some(ConversationId::parse("chat").unwrap()),
    }
}
fn harness(id: &str, profiles: &[&str], retries: u32) -> Harness {
    let mut h = Harness::new(
        RunId::parse(id).unwrap(),
        scope(),
        R1,
        Limits {
            model_steps: 40,
            tool_calls: 32,
            total_tokens: 4000,
            deadline_ms: 1000,
            repeats: 16,
        },
        [
            ToolKind::Read,
            ToolKind::Search,
            ToolKind::Replace,
            ToolKind::Test,
        ]
        .into_iter()
        .collect(),
        ["unit".into(), "lint".into()].into_iter().collect(),
        false,
    )
    .unwrap();
    h.enable_review(ReviewPolicy {
        retry_budget: retries,
        cycle_repeats: 2,
        required_profiles: profiles.iter().map(|x| (*x).to_owned()).collect(),
    })
    .unwrap();
    h.prepare(1).unwrap();
    h
}
fn submit(h: &mut Harness, p: Proposal<'_>) -> Result<(), Error> {
    let t = h.begin_model(2, 10, 10)?;
    h.submit_model(
        2,
        t.id,
        Some(Usage {
            prompt_tokens: 10,
            output_tokens: 2,
        }),
        p,
    )
}
fn launch(h: &mut Harness, raw: &str) -> (Ticket, CallBinding) {
    submit(h, Proposal::Tool(raw)).unwrap();
    let r = h.pending().unwrap().1.clone();
    let p = Policy::new(vec![Rule {
        scope: r.scope,
        action: r.action,
        decision: Decision::Allow,
        fingerprint: Some(r.fingerprint),
    }]);
    let binding = h.call_binding().unwrap();
    let t = h.authorize(2, 1, &p, None).unwrap();
    (t, binding)
}
fn ev(id: &str) -> EvidenceId {
    EvidenceId::parse(id).unwrap()
}
fn artifact(data: &[u8]) -> Artifact {
    Artifact::from_bytes(data).unwrap()
}
fn observe(
    h: &mut Harness,
    raw: &str,
    effect: Effect,
    revision: [u8; 32],
    id: &str,
) -> Result<Next, Error> {
    let (ticket, binding) = launch(h, raw);
    h.observe_receipt(
        2,
        ticket,
        Receipt {
            binding,
            observed_revision: revision,
            evidence: ev(id),
            effect,
        },
    )
}
fn read(h: &mut Harness, data: &[u8], id: &str) -> Result<Next, Error> {
    observe(h, READ, Effect::Read(artifact(data)), R1, id)
}
fn write_call() -> String {
    let old = digest(b"old")
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join("");
    format!(
        r#"{{"tool":"replace","arguments":{{"path":"src/a","expected_sha256":"{old}","content":"new"}}}}"#
    )
}
fn final_review(text: &str, revision: [u8; 32], kind: ClaimKind, refs: &[&str]) -> FinalReview {
    FinalReview {
        text_sha256: digest(text.as_bytes()),
        revision,
        claims: vec![Claim {
            start: 0,
            end: text.len(),
            kind,
            evidence: refs.iter().map(|x| ev(x)).collect(),
        }],
    }
}

#[test]
fn legacy_paths_cannot_bypass_review() {
    let mut h = harness("a", &[], 2);
    let (ticket, _) = launch(&mut h, READ);
    assert_eq!(
        h.observe(
            2,
            ticket,
            Observation {
                outcome: Outcome::Success,
                revision: R1,
                evidence: Some(ev("fake"))
            }
        ),
        Err(Error::State)
    );
    assert_eq!(h.state(), RunState::RunningTool);
    let mut h = harness("b", &[], 2);
    assert_eq!(
        submit(&mut h, Proposal::Final("unreviewed")),
        Err(Error::Terminal(Failure::VerificationRequired))
    );
}
#[test]
fn exact_binding_and_unique_evidence_required() {
    let mut h = harness("a", &[], 2);
    let (ticket, mut binding) = launch(&mut h, READ);
    binding.request_fingerprint = [0; 32];
    assert_eq!(
        h.observe_receipt(
            2,
            ticket,
            Receipt {
                binding,
                observed_revision: R1,
                evidence: ev("e1"),
                effect: Effect::Read(artifact(b"a"))
            }
        ),
        Err(Error::Stale)
    );
    assert!(h.receipts().is_empty());
    assert_eq!(h.state(), RunState::RunningTool);
    let mut h = harness("b", &[], 2);
    read(&mut h, b"a", "e1").unwrap();
    assert_eq!(
        read(&mut h, b"b", "e1"),
        Err(Error::Terminal(Failure::InvalidEvidence))
    );
    assert!(h.needs_reconciliation());
    assert_eq!(h.receipts().len(), 1);
}
#[test]
fn transient_reads_replan_but_require_fresh_authorization_and_budget() {
    let mut h = harness("a", &[], 2);
    let effect = Effect::TransientNoEffect(TransientClass::Busy);
    assert_eq!(
        observe(&mut h, READ, effect.clone(), R1, "e1"),
        Ok(Next::ReplanRead)
    );
    assert!(h.pending().is_none());
    assert_eq!(h.state(), RunState::Model);
    assert_eq!(
        observe(&mut h, READ, effect.clone(), R1, "e2"),
        Ok(Next::ReplanRead)
    );
    assert_ne!(
        h.receipts()[0].binding.request_fingerprint,
        h.receipts()[1].binding.request_fingerprint
    );
    assert_eq!(
        observe(&mut h, READ, effect, R1, "e3"),
        Err(Error::Terminal(Failure::ToolFailed))
    );
    assert_eq!(h.receipts()[2].state, ReceiptState::RetryExhausted);
    assert!(!h.needs_reconciliation());
    assert!(h.records().is_empty());
}
#[test]
fn transient_write_and_ambiguous_read_never_retry() {
    let mut h = harness("a", &[], 2);
    assert_eq!(
        observe(
            &mut h,
            &write_call(),
            Effect::TransientNoEffect(TransientClass::Busy),
            R1,
            "e1"
        ),
        Err(Error::Terminal(Failure::InvalidEvidence))
    );
    assert!(h.unresolved_call().is_some());
    let mut h = harness("b", &[], 2);
    assert_eq!(
        observe(&mut h, READ, Effect::Ambiguous, R1, "e1"),
        Err(Error::Terminal(Failure::ToolFailed))
    );
    assert!(h.needs_reconciliation());
    assert_eq!(h.receipts()[0].state, ReceiptState::Ambiguous);
}
#[test]
fn result_cycles_and_real_progress_are_distinguished() {
    let mut h = harness("a", &[], 2);
    read(&mut h, b"first", "e1").unwrap();
    observe(&mut h, SEARCH, Effect::Search(artifact(b"x")), R1, "e2").unwrap();
    read(&mut h, b"first", "e3").unwrap();
    assert_eq!(
        observe(&mut h, SEARCH, Effect::Search(artifact(b"x")), R1, "e4"),
        Err(Error::Terminal(Failure::Loop))
    );
    assert!(!h.needs_reconciliation());
    assert_eq!(h.receipts().len(), 4);
    let mut h = harness("b", &[], 2);
    for (i, b) in [b"a", b"b", b"c"].iter().enumerate() {
        read(&mut h, *b, &format!("e{i}")).unwrap();
    }
    assert_eq!(h.state(), RunState::Model);
}
#[test]
fn mutation_receipt_checks_actual_bytes_and_revision() {
    for (after, revision) in [(b"wrong".as_slice(), R2), (b"new".as_slice(), R1)] {
        let mut h = harness("a", &[], 2);
        assert_eq!(
            observe(
                &mut h,
                &write_call(),
                Effect::Replace {
                    before: artifact(b"old"),
                    after: artifact(after)
                },
                revision,
                "e1"
            ),
            Err(Error::Terminal(Failure::InvalidEvidence))
        );
        assert!(h.needs_reconciliation());
    }
    let mut h = harness("b", &[], 2);
    observe(
        &mut h,
        &write_call(),
        Effect::Replace {
            before: artifact(b"old"),
            after: artifact(b"new"),
        },
        R2,
        "e1",
    )
    .unwrap();
    assert_eq!(h.records()[0].revision, R2);
}
#[test]
fn required_test_profiles_must_all_pass_on_final_revision() {
    let test = |profile: &str| Effect::Test {
        profile: profile.into(),
        exit_code: 0,
        report: artifact(b"fixture"),
    };
    let mut h = harness("a", &["unit", "lint"], 2);
    observe(&mut h, UNIT, test("unit"), R1, "old-unit").unwrap();
    observe(
        &mut h,
        &write_call(),
        Effect::Replace {
            before: artifact(b"old"),
            after: artifact(b"new"),
        },
        R2,
        "write",
    )
    .unwrap();
    observe(&mut h, LINT, test("lint"), R2, "lint").unwrap();
    let r = final_review("done", R2, ClaimKind::Fact, &["lint"]);
    assert_eq!(
        submit(
            &mut h,
            Proposal::ReviewedFinal {
                text: "done",
                review: &r
            }
        ),
        Err(Error::Terminal(Failure::VerificationRequired))
    );
    let mut h = harness("b", &["unit", "lint"], 2);
    observe(
        &mut h,
        &write_call(),
        Effect::Replace {
            before: artifact(b"old"),
            after: artifact(b"new"),
        },
        R2,
        "write",
    )
    .unwrap();
    observe(&mut h, UNIT, test("unit"), R2, "unit").unwrap();
    observe(&mut h, LINT, test("lint"), R2, "lint").unwrap();
    let r = final_review("done", R2, ClaimKind::Fact, &["unit", "lint"]);
    submit(
        &mut h,
        Proposal::ReviewedFinal {
            text: "done",
            review: &r,
        },
    )
    .unwrap();
    assert_eq!(h.state(), RunState::Completed);
    assert_eq!(h.final_review(), Some(&r));
}
#[test]
fn failed_tests_are_never_pass_receipts() {
    let mut h = harness("a", &["unit"], 2);
    assert_eq!(
        observe(
            &mut h,
            UNIT,
            Effect::Test {
                profile: "unit".into(),
                exit_code: 1,
                report: artifact(b"failed")
            },
            R1,
            "e1"
        ),
        Err(Error::Terminal(Failure::ToolFailed))
    );
    assert_eq!(h.receipts()[0].state, ReceiptState::FailedTest);
    assert!(h.records().is_empty());
    assert!(h.needs_reconciliation());
}
#[test]
fn final_review_requires_exact_text_full_ranges_and_current_evidence() {
    for case in 0..5 {
        let mut h = harness("a", &[], 2);
        read(&mut h, b"source", "read").unwrap();
        let mut r = final_review("café", R1, ClaimKind::Fact, &["read"]);
        match case {
            0 => r.text_sha256 = [0; 32],
            1 => r.claims[0].end = 4, // split UTF-8
            2 => r.claims[0].evidence.clear(),
            3 => r.claims[0].evidence = vec![ev("invented")],
            _ => r.revision = R2,
        }
        assert_eq!(
            submit(
                &mut h,
                Proposal::ReviewedFinal {
                    text: "café",
                    review: &r
                }
            ),
            Err(Error::Terminal(Failure::VerificationRequired))
        );
    }
    let mut h = harness("b", &[], 2);
    read(&mut h, b"source", "read").unwrap();
    let r = final_review("café", R1, ClaimKind::Fact, &["read"]);
    submit(
        &mut h,
        Proposal::ReviewedFinal {
            text: "café",
            review: &r,
        },
    )
    .unwrap();
    assert_eq!(h.final_text(), Some("café"));
}
#[test]
fn terminal_reconciliation_is_explicit_and_never_reopens() {
    let mut h = harness("a", &[], 2);
    let (_ticket, binding) = launch(&mut h, &write_call());
    h.interrupt(3).unwrap();
    assert_eq!(h.state(), RunState::Interrupted);
    assert_eq!(h.unresolved_call(), Some(&binding));
    let unknown = Reconciliation {
        binding: binding.clone(),
        disposition: Disposition::StillUnknown,
        evidence: ev("unknown"),
        observed_revision: R1,
    };
    h.reconcile_terminal(unknown, true).unwrap();
    assert!(h.needs_reconciliation());
    let positive = Reconciliation {
        binding,
        disposition: Disposition::ConfirmedEffect,
        evidence: ev("checked"),
        observed_revision: R2,
    };
    assert_eq!(
        h.reconcile_terminal(positive.clone(), false),
        Err(Error::State)
    );
    h.reconcile_terminal(positive.clone(), true).unwrap();
    assert!(!h.needs_reconciliation());
    assert!(h.unresolved_call().is_none());
    assert_eq!(h.state(), RunState::Interrupted);
    assert_eq!(h.reconciliations().len(), 2);
    assert!(h.reconcile_terminal(positive, true).is_err());
    assert_eq!(h.begin_model(4, 1, 1), Err(Error::State));
}
#[test]
fn deadline_cancel_and_unknown_usage_preserve_uncertainty() {
    let mut h = harness("a", &[], 2);
    let (_ticket, binding) = launch(&mut h, READ);
    assert_eq!(h.tick(1000), Err(Error::Terminal(Failure::Deadline)));
    assert_eq!(h.unresolved_call(), Some(&binding));
    let mut h = harness("b", &[], 2);
    let (_ticket, binding) = launch(&mut h, READ);
    h.cancel(3).unwrap();
    assert_eq!(h.unresolved_call(), Some(&binding));
    let mut h = harness("c", &[], 2);
    h.begin_model(2, 1, 1).unwrap();
    h.interrupt(3).unwrap();
    assert!(!h.usage_known());
    assert!(h.unresolved_call().is_none());
}
#[test]
fn artifact_limits_and_retry_total_across_distinct_calls() {
    assert!(Artifact::from_bytes(&vec![0; MAX_ARTIFACT_BYTES + 1]).is_err());
    let mut h = harness("a", &[], 1);
    observe(
        &mut h,
        READ,
        Effect::TransientNoEffect(TransientClass::Busy),
        R1,
        "a",
    )
    .unwrap();
    assert_eq!(
        observe(
            &mut h,
            SEARCH,
            Effect::TransientNoEffect(TransientClass::Busy),
            R1,
            "b"
        ),
        Err(Error::Terminal(Failure::ToolFailed))
    );
    assert!(!h.needs_reconciliation());
}
