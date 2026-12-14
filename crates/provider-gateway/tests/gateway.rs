#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_domain::{
    ConversationId, EvidenceId, Observation, OwnerId, ProjectId, RunId, Support, Version,
    WorkspaceId,
};
use ai_provider_gateway::*;

fn evidence() -> EvidenceId {
    EvidenceId::parse("synthetic-evidence").unwrap()
}
fn thread_id(value: &str) -> ThreadId {
    ThreadId::parse(value).unwrap()
}
fn fixture() -> (Selection, AccountSnapshot, Negotiated) {
    let owner = OwnerId::parse("owner-a").unwrap();
    let scope = Scope {
        owner: owner.clone(),
        workspace: WorkspaceId::parse("workspace-a").unwrap(),
        project: Some(ProjectId::parse("project-a").unwrap()),
        conversation: ConversationId::parse("chat-a").unwrap(),
    };
    let key = AccountKey {
        owner,
        provider: ProviderId::parse("fixture-provider").unwrap(),
        account: AccountId::parse("account-a").unwrap(),
    };
    let model = ModelId::parse("model-a").unwrap();
    let selection = Selection {
        scope: scope.clone(),
        account: key.clone(),
        model: model.clone(),
        mode: Mode::Inference,
        effort: None,
    };
    let profile = AccountSnapshot {
        key: key.clone(),
        scope,
        state: AccountState::Active,
        billing: Billing::Api,
        valid_until_ms: 100,
    };
    let negotiated = Negotiated {
        account: key,
        model,
        revision: NegotiationId::parse("revision-a").unwrap(),
        contract: Version::V1,
        valid_until_ms: 90,
        capabilities: Capabilities {
            chat: Support::Supported,
            agent: Support::Supported,
            token_usage: Support::Supported,
            cancellation: Support::Supported,
            rate_windows: Support::Supported,
            ..Capabilities::default()
        },
        efforts: vec![],
    };
    (selection, profile, negotiated)
}
fn run_id() -> RunId {
    RunId::parse("run-a").unwrap()
}
fn run(mode: Mode) -> Run {
    let (mut selection, profile, negotiated) = fixture();
    selection.mode = mode;
    let binding = Binding::admit(selection, &profile, &negotiated, 10).unwrap();
    let thread = ThreadBinding::new(thread_id("thread-a"), binding, ThreadOrigin::New).unwrap();
    Run::new(run_id(), thread, &profile, &negotiated, 10).unwrap()
}
fn event(run: &Run, sequence: u64, kind: EventKind) -> Event {
    Event {
        run: run_id(),
        thread: run.thread().id().clone(),
        scope: run.thread().binding().selection().scope.clone(),
        account: run.thread().binding().selection().account.clone(),
        model: run.thread().binding().selection().model.clone(),
        revision: run.thread().binding().revision().clone(),
        contract: Version::V1,
        sequence,
        kind,
    }
}
fn usage(billing: Billing) -> UsageReport {
    UsageReport {
        billing,
        evidence: evidence(),
        tokens: TokenUsage {
            input: Observation::Reported {
                value: 7,
                evidence: evidence(),
            },
            output: Observation::Unknown,
            total: Observation::Unknown,
        },
    }
}

#[test]
fn unknown_capability_fails_closed_and_distinct_from_unsupported() {
    let (selection, profile, mut n) = fixture();
    n.capabilities.chat = Support::Unknown;
    assert_eq!(
        Binding::admit(selection.clone(), &profile, &n, 10),
        Err(Error::Unsupported)
    );
    n.capabilities.chat = Support::Unsupported;
    assert_eq!(
        Binding::admit(selection, &profile, &n, 10),
        Err(Error::Unsupported)
    );
    assert_ne!(Support::Unknown, Support::Unsupported);
}
#[test]
fn mode_selects_exactly_one_harness() {
    assert_eq!(
        run(Mode::Inference).thread().binding().harness(),
        Harness::Host
    );
    assert_eq!(
        run(Mode::NativeAgent).thread().binding().harness(),
        Harness::Provider
    );
}
#[test]
fn account_and_owner_do_not_cross() {
    let (mut s, p, n) = fixture();
    s.account.account = AccountId::parse("account-b").unwrap();
    assert_eq!(Binding::admit(s.clone(), &p, &n, 10), Err(Error::Account));
    s.account.owner = OwnerId::parse("owner-b").unwrap();
    assert_eq!(Binding::admit(s, &p, &n, 10), Err(Error::Scope));
}
#[test]
fn scope_does_not_inherit_between_conversations_or_projects() {
    let (mut s, p, n) = fixture();
    s.scope.conversation = ConversationId::parse("chat-b").unwrap();
    assert_eq!(Binding::admit(s.clone(), &p, &n, 10), Err(Error::Scope));
    s.scope = p.scope.clone();
    s.scope.project = None;
    assert_eq!(Binding::admit(s, &p, &n, 10), Err(Error::Scope));
}
#[test]
fn revoked_expired_and_unknown_accounts_rejected() {
    let (s, mut p, n) = fixture();
    for state in [
        AccountState::Revoked,
        AccountState::Expired,
        AccountState::Unknown,
    ] {
        p.state = state;
        assert_eq!(
            Binding::admit(s.clone(), &p, &n, 10),
            Err(Error::AccountUnavailable)
        );
    }
    p.state = AccountState::Active;
    assert_eq!(Binding::admit(s.clone(), &p, &n, 90), Err(Error::Expired));
    p.valid_until_ms = 9;
    assert_eq!(Binding::admit(s, &p, &n, 10), Err(Error::Expired));
}
#[test]
fn model_and_contract_are_exact() {
    let (s, p, mut n) = fixture();
    n.model = ModelId::parse("model-b").unwrap();
    assert_eq!(
        Binding::admit(s.clone(), &p, &n, 10),
        Err(Error::Negotiation)
    );
    n.model = s.model.clone();
    n.contract = Version::new(1, 1).unwrap();
    assert_eq!(Binding::admit(s, &p, &n, 10), Err(Error::Negotiation));
}
#[test]
fn effort_requires_negotiated_provider_choice() {
    let (mut s, p, mut n) = fixture();
    let effort = EffortId::parse("provider-choice").unwrap();
    s.effort = Some(effort.clone());
    assert_eq!(Binding::admit(s.clone(), &p, &n, 10), Err(Error::Effort));
    n.capabilities.reasoning_levels = Support::Supported;
    n.efforts.push(effort.clone());
    assert!(Binding::admit(s.clone(), &p, &n, 10).is_ok());
    n.efforts.push(effort);
    assert_eq!(Binding::admit(s, &p, &n, 10), Err(Error::Effort));
}
#[test]
fn revalidation_rejects_revocation_and_revision_change() {
    let (s, mut p, mut n) = fixture();
    let b = Binding::admit(s, &p, &n, 10).unwrap();
    assert!(b.revalidate(&p, &n, 11).is_ok());
    p.state = AccountState::Revoked;
    assert_eq!(b.revalidate(&p, &n, 11), Err(Error::AccountUnavailable));
    p.state = AccountState::Active;
    n.revision = NegotiationId::parse("revision-b").unwrap();
    assert_eq!(b.revalidate(&p, &n, 11), Err(Error::Negotiation));
}
#[test]
fn account_switch_needs_new_thread_and_cannot_change_existing_run() {
    let r = run(Mode::Inference);
    let (mut s, mut p, mut n) = fixture();
    s.account.account = AccountId::parse("account-b").unwrap();
    p.key = s.account.clone();
    n.account = s.account.clone();
    let b = Binding::admit(s, &p, &n, 10).unwrap();
    assert_eq!(r.thread().check_reuse(&b), Err(Error::Thread));
    let origin = ThreadOrigin::Handoff {
        previous: r.thread().id().clone(),
        review: evidence(),
    };
    assert_eq!(
        ThreadBinding::new(r.thread().id().clone(), b.clone(), origin.clone()),
        Err(Error::Thread)
    );
    let new_thread = ThreadBinding::new(thread_id("thread-b"), b, origin).unwrap();
    assert_ne!(
        new_thread.binding().selection().account,
        r.thread().binding().selection().account
    );
}
#[test]
fn new_run_rechecks_current_account() {
    let (s, mut p, n) = fixture();
    let t = ThreadBinding::new(
        thread_id("thread-a"),
        Binding::admit(s, &p, &n, 10).unwrap(),
        ThreadOrigin::New,
    )
    .unwrap();
    p.state = AccountState::Revoked;
    assert!(matches!(
        Run::new(run_id(), t, &p, &n, 11),
        Err(Error::AccountUnavailable)
    ));
}
#[test]
fn stream_rejects_foreign_identity_and_reordering_without_mutation() {
    let mut r = run(Mode::Inference);
    let mut e = event(&r, 1, EventKind::Text(evidence()));
    e.account.account = AccountId::parse("account-b").unwrap();
    assert_eq!(r.accept(e), Err(Error::Correlation));
    let mut cross_scope = event(&r, 1, EventKind::Text(evidence()));
    cross_scope.scope.conversation = ConversationId::parse("chat-b").unwrap();
    assert_eq!(r.accept(cross_scope), Err(Error::Correlation));
    let mut cross_model = event(&r, 1, EventKind::Text(evidence()));
    cross_model.model = ModelId::parse("model-b").unwrap();
    assert_eq!(r.accept(cross_model), Err(Error::Correlation));
    let gap = event(&r, 2, EventKind::Text(evidence()));
    assert_eq!(r.accept(gap), Err(Error::Sequence));
    let first = event(&r, 1, EventKind::Text(evidence()));
    assert!(r.accept(first.clone()).is_ok());
    assert_eq!(r.accept(first), Err(Error::Sequence));
    assert_eq!(r.last_sequence(), 1);
}
#[test]
fn provider_tool_events_do_not_enter_host_inference_stream() {
    let mut r = run(Mode::Inference);
    let tool = event(&r, 1, EventKind::Tool(evidence()));
    assert_eq!(r.accept(tool), Err(Error::Unsupported));
    let mut native = run(Mode::NativeAgent);
    let tool = event(&native, 1, EventKind::Tool(evidence()));
    assert!(native.accept(tool).is_ok());
}
#[test]
fn usage_retains_unknown_and_does_not_aggregate_or_cross_billing() {
    let mut r = run(Mode::Inference);
    let bad = event(&r, 1, EventKind::Usage(usage(Billing::Subscription)));
    assert_eq!(r.accept(bad), Err(Error::Usage));
    assert!(r.last_usage().is_none());
    let first = event(&r, 1, EventKind::Usage(usage(Billing::Api)));
    assert!(r.accept(first).is_ok());
    let second = event(&r, 2, EventKind::Usage(usage(Billing::Api)));
    assert!(r.accept(second).is_ok());
    assert_eq!(r.last_usage(), Some(&usage(Billing::Api)));
    assert_eq!(r.last_usage().unwrap().tokens.total, Observation::Unknown);
}
#[test]
fn cancellation_is_not_confirmation_and_terminal_is_final() {
    let mut r = run(Mode::NativeAgent);
    assert!(r.request_cancel().is_ok());
    assert_eq!(r.state(), State::CancelRequested);
    assert_eq!(r.request_cancel(), Err(Error::State));
    let stopped = event(&r, 1, EventKind::Cancelled);
    assert!(r.accept(stopped).is_ok());
    assert_eq!(r.state(), State::Cancelled);
    let late = event(&r, 2, EventKind::Completed);
    assert_eq!(r.accept(late), Err(Error::State));
}
#[test]
fn unsupported_cancellation_and_completion_race() {
    let (s, p, mut n) = fixture();
    n.capabilities.cancellation = Support::Unknown;
    let t = ThreadBinding::new(
        thread_id("thread-a"),
        Binding::admit(s, &p, &n, 10).unwrap(),
        ThreadOrigin::New,
    )
    .unwrap();
    let mut r = Run::new(run_id(), t, &p, &n, 10).unwrap();
    assert_eq!(r.request_cancel(), Err(Error::Unsupported));
    let mut supported = run(Mode::Inference);
    supported.request_cancel().unwrap();
    let complete = event(&supported, 1, EventKind::Completed);
    supported.accept(complete).unwrap();
    assert_eq!(supported.state(), State::Completed);
}
#[test]
fn rate_window_is_attributed_to_exact_account_scope_and_billing() {
    let (s, p, n) = fixture();
    let b = Binding::admit(s, &p, &n, 10).unwrap();
    let mut w = RateWindow {
        account: p.key.clone(),
        scope: p.scope.clone(),
        billing: p.billing,
        revision: n.revision.clone(),
        bucket: BucketId::parse("bucket-a").unwrap(),
        unit: UnitId::parse("opaque-unit").unwrap(),
        limit: Observation::Unknown,
        remaining: Observation::Unknown,
        reset_unix_ms: Observation::Unknown,
        evidence: evidence(),
    };
    assert!(b.check_rate_window(&w).is_ok());
    w.billing = Billing::Subscription;
    assert_eq!(b.check_rate_window(&w), Err(Error::Usage));
    w.billing = p.billing;
    w.account.account = AccountId::parse("account-b").unwrap();
    assert_eq!(b.check_rate_window(&w), Err(Error::Correlation));
    w.account = p.key;
    w.reset_unix_ms = Observation::Reported {
        value: 123,
        evidence: evidence(),
    };
    assert_eq!(b.check_rate_window(&w), Err(Error::Unsupported));
}
