#![allow(clippy::unwrap_used)]
use ai_agent_core::{delegation::*, tools::ToolKind};
use ai_domain::{ConversationId, EvidenceId, OwnerId, ProjectId, RunId, WorkspaceId};
use ai_tool_broker::Scope;
use std::collections::BTreeSet;

fn scope() -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: Some(ProjectId::parse("p").unwrap()),
        conversation: Some(ConversationId::parse("c").unwrap()),
    }
}
fn parent() -> RunId {
    RunId::parse("parent").unwrap()
}
fn model() -> Model {
    Model::Local {
        model: "local-test-fixture".into(),
    }
}
fn read() -> BTreeSet<ToolKind> {
    BTreeSet::from([ToolKind::Read])
}
fn coordinator(parallel: usize, tokens: u64) -> Delegation {
    Delegation::new(
        scope(),
        parent(),
        Limits {
            tasks: 4,
            parallel,
            tokens,
            deadline_ms: 100,
            result_bytes: 64,
        },
        read(),
        Access::ReadOnly,
        vec![Agent {
            id: "reader".into(),
            role: Role::Explorer,
            model: model(),
            tools: read(),
            access: Access::ReadOnly,
        }],
    )
    .unwrap()
}
fn task(id: &str, deps: &[&str]) -> Task {
    Task {
        id: id.into(),
        agent: "reader".into(),
        goal: "inspect".into(),
        acceptance: "provide evidence".into(),
        snapshot: [1; 32],
        dependencies: deps.iter().map(|s| (*s).into()).collect(),
        tools: read(),
        access: Access::ReadOnly,
        tokens: 10,
        deadline_ms: 80,
    }
}
fn placement(worker: &str) -> Placement {
    Placement {
        worker: worker.into(),
        model: model(),
        isolated_write: false,
    }
}
fn output() -> ResultRecord {
    ResultRecord {
        evidence: EvidenceId::parse("e1").unwrap(),
        snapshot: [1; 32],
        summary: "fixture".into(),
        patch: None,
        tokens: Some(8),
    }
}
fn submit(d: &mut Delegation, id: &str, deps: &[&str]) {
    d.submit(&scope(), &parent(), task(id, deps)).unwrap();
}
fn start(d: &mut Delegation, id: &str, worker: &str) {
    d.start(&scope(), &parent(), id, placement(worker)).unwrap();
}
fn state(d: &Delegation, id: &str) -> State {
    d.state(&scope(), &parent(), id).unwrap()
}

#[test]
fn fan_in_requires_review_of_all_dependencies() {
    let mut d = coordinator(2, 40);
    submit(&mut d, "a", &[]);
    submit(&mut d, "b", &[]);
    submit(&mut d, "c", &["a", "b"]);
    start(&mut d, "a", "w1");
    start(&mut d, "b", "w2");
    d.result(&scope(), &parent(), "a", "w1", output()).unwrap();
    assert_eq!(
        d.start(&scope(), &parent(), "c", placement("w3")),
        Err(Error::Dependency)
    );
    assert!(d.accepted_result(&scope(), &parent(), "a").is_err());
    let e = d
        .pending_result(&scope(), &parent(), "a")
        .unwrap()
        .evidence
        .clone();
    d.review(&scope(), &parent(), "a", &e, true).unwrap();
    assert_eq!(
        d.start(&scope(), &parent(), "c", placement("w3")),
        Err(Error::Dependency)
    );
    d.result(&scope(), &parent(), "b", "w2", output()).unwrap();
    d.review(&scope(), &parent(), "b", &e, true).unwrap();
    start(&mut d, "c", "w1");
    assert_eq!(state(&d, "c"), State::Running);
}
#[test]
fn recursion_and_cross_scope_denied() {
    let mut d = coordinator(1, 40);
    assert_eq!(
        d.submit(&scope(), &RunId::parse("child").unwrap(), task("a", &[])),
        Err(Error::Scope)
    );
    let mut other = scope();
    other.project = Some(ProjectId::parse("other").unwrap());
    assert_eq!(
        d.submit(&other, &parent(), task("a", &[])),
        Err(Error::Scope)
    );
    assert_eq!(d.reserved_tokens(), 0);
}
#[test]
fn no_permission_escalation_or_cloud_fallback() {
    let mut d = coordinator(1, 40);
    let mut t = task("a", &[]);
    t.tools.insert(ToolKind::Replace);
    assert_eq!(d.submit(&scope(), &parent(), t), Err(Error::Denied));
    let mut t = task("a", &[]);
    t.access = Access::IsolatedWrite;
    assert_eq!(d.submit(&scope(), &parent(), t), Err(Error::Denied));
    submit(&mut d, "a", &[]);
    let mut p = placement("w1");
    p.model = Model::Provider {
        model: "cloud".into(),
        account: "account".into(),
    };
    assert_eq!(d.start(&scope(), &parent(), "a", p), Err(Error::Denied));
}
#[test]
fn graph_and_budget_admission_are_atomic() {
    let mut d = coordinator(1, 20);
    assert_eq!(
        d.submit(&scope(), &parent(), task("a", &["a"])),
        Err(Error::Dependency)
    );
    submit(&mut d, "a", &[]);
    assert_eq!(
        d.submit(&scope(), &parent(), task("a", &[])),
        Err(Error::Duplicate)
    );
    assert_eq!(
        d.submit(&scope(), &parent(), task("b", &["a", "a"])),
        Err(Error::Dependency)
    );
    submit(&mut d, "b", &["a"]);
    d.cancel(&scope(), &parent(), "a").unwrap();
    assert_eq!(
        d.submit(&scope(), &parent(), task("c", &[])),
        Err(Error::Limit)
    );
    assert_eq!(d.reserved_tokens(), 20);
    assert_eq!(state(&d, "b"), State::Blocked);
}
#[test]
fn worker_and_parallel_limits_include_unknown() {
    let mut d = coordinator(2, 40);
    submit(&mut d, "a", &[]);
    submit(&mut d, "b", &[]);
    submit(&mut d, "c", &[]);
    start(&mut d, "a", "w1");
    assert_eq!(
        d.start(&scope(), &parent(), "b", placement("w1")),
        Err(Error::Limit)
    );
    start(&mut d, "b", "w2");
    d.lost(&scope(), &parent(), "a", "w1").unwrap();
    assert_eq!(
        d.start(&scope(), &parent(), "c", placement("w3")),
        Err(Error::Limit)
    );
    d.confirm_stop(&scope(), &parent(), "a", "w1", Completion::Failed)
        .unwrap();
    start(&mut d, "c", "w1");
}
#[test]
fn stale_worker_duplicate_and_wrong_evidence() {
    let mut d = coordinator(1, 40);
    submit(&mut d, "a", &[]);
    start(&mut d, "a", "w1");
    assert_eq!(
        d.result(&scope(), &parent(), "a", "w2", output()),
        Err(Error::Stale)
    );
    d.result(&scope(), &parent(), "a", "w1", output()).unwrap();
    assert_eq!(
        d.result(&scope(), &parent(), "a", "w1", output()),
        Err(Error::State)
    );
    assert_eq!(
        d.review(
            &scope(),
            &parent(),
            "a",
            &EvidenceId::parse("wrong").unwrap(),
            true
        ),
        Err(Error::Stale)
    );
    assert_eq!(state(&d, "a"), State::AwaitingReview);
}
#[test]
fn unknown_or_overbudget_usage_and_unexpected_patch_fail_closed() {
    for (tokens, patch, snapshot) in [
        (None, None, [1; 32]),
        (Some(11), None, [1; 32]),
        (Some(1), Some([2; 32]), [1; 32]),
        (Some(1), None, [3; 32]),
    ] {
        let mut d = coordinator(1, 40);
        submit(&mut d, "a", &[]);
        submit(&mut d, "b", &["a"]);
        start(&mut d, "a", "w1");
        let mut r = output();
        r.tokens = tokens;
        r.patch = patch;
        r.snapshot = snapshot;
        assert_eq!(
            d.result(&scope(), &parent(), "a", "w1", r),
            Err(Error::Denied)
        );
        assert_eq!(state(&d, "a"), State::Failed);
        assert_eq!(state(&d, "b"), State::Blocked);
    }
}
#[test]
fn cancel_parent_and_confirm_release() {
    let mut d = coordinator(1, 40);
    submit(&mut d, "a", &[]);
    submit(&mut d, "b", &["a"]);
    start(&mut d, "a", "w1");
    d.cancel_all(&scope(), &parent()).unwrap();
    assert_eq!(state(&d, "a"), State::CancelRequested);
    assert_eq!(state(&d, "b"), State::Cancelled);
    assert_eq!(
        d.result(&scope(), &parent(), "a", "w1", output()),
        Err(Error::State)
    );
    d.confirm_stop(&scope(), &parent(), "a", "w1", Completion::Cancelled)
        .unwrap();
    assert_eq!(state(&d, "a"), State::Cancelled);
    assert_eq!(
        d.submit(&scope(), &parent(), task("c", &[])),
        Err(Error::State)
    );
}
#[test]
fn deadline_and_clock_rollback() {
    let mut d = coordinator(1, 40);
    submit(&mut d, "a", &[]);
    start(&mut d, "a", "w1");
    submit(&mut d, "b", &[]);
    d.advance(80).unwrap();
    assert_eq!(state(&d, "a"), State::CancelRequested);
    assert_eq!(state(&d, "b"), State::Cancelled);
    assert_eq!(d.advance(79), Err(Error::Clock));
    d.advance(100).unwrap();
    assert_eq!(
        d.submit(&scope(), &parent(), task("c", &[])),
        Err(Error::State)
    );
}
#[test]
fn rejection_propagates_transitively() {
    let mut d = coordinator(1, 40);
    submit(&mut d, "a", &[]);
    submit(&mut d, "b", &["a"]);
    submit(&mut d, "c", &["b"]);
    start(&mut d, "a", "w1");
    d.result(&scope(), &parent(), "a", "w1", output()).unwrap();
    d.review(&scope(), &parent(), "a", &output().evidence, false)
        .unwrap();
    assert_eq!(state(&d, "b"), State::Blocked);
    assert_eq!(state(&d, "c"), State::Blocked);
}
#[test]
fn isolated_write_requires_explicit_parent_agent_task_and_placement() {
    let tools = BTreeSet::from([ToolKind::Read, ToolKind::Replace]);
    let mut d = Delegation::new(
        scope(),
        parent(),
        Limits {
            tasks: 2,
            parallel: 1,
            tokens: 20,
            deadline_ms: 100,
            result_bytes: 64,
        },
        tools.clone(),
        Access::IsolatedWrite,
        vec![Agent {
            id: "reader".into(),
            role: Role::ImplementationWorker,
            model: model(),
            tools: tools.clone(),
            access: Access::IsolatedWrite,
        }],
    )
    .unwrap();
    let mut t = task("a", &[]);
    t.access = Access::IsolatedWrite;
    t.tools = tools;
    d.submit(&scope(), &parent(), t).unwrap();
    assert_eq!(
        d.start(&scope(), &parent(), "a", placement("w1")),
        Err(Error::Denied)
    );
    let mut p = placement("w1");
    p.isolated_write = true;
    d.start(&scope(), &parent(), "a", p).unwrap();
    let mut r = output();
    r.patch = Some([2; 32]);
    d.result(&scope(), &parent(), "a", "w1", r).unwrap();
    assert!(d.accepted_result(&scope(), &parent(), "a").is_err());
}
