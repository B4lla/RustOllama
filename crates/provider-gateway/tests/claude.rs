#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_domain::{
    ConversationId, EvidenceId, Observation, OwnerId, RunId, Support, Version, WorkspaceId,
};
use ai_provider_gateway::{
    claude::{
        self, Challenge, Correlation, Decision, Event, EventKind, Outcome, Phase, PolicyRef, Query,
        ResumeRef, SessionRef, WorkerRef,
    },
    *,
};

struct Fixture {
    selection: Selection,
    profile: AccountSnapshot,
    negotiated: Negotiated,
}
impl Fixture {
    fn new() -> Self {
        let owner = OwnerId::parse("owner-a").unwrap();
        let scope = Scope {
            owner: owner.clone(),
            workspace: WorkspaceId::parse("workspace-a").unwrap(),
            project: None,
            conversation: ConversationId::parse("chat-a").unwrap(),
        };
        let key = AccountKey {
            owner,
            provider: ProviderId::parse("fixture-claude").unwrap(),
            account: AccountId::parse("account-a").unwrap(),
        };
        let model = ModelId::parse("model-a").unwrap();
        let selection = Selection {
            scope: scope.clone(),
            account: key.clone(),
            model: model.clone(),
            mode: Mode::NativeAgent,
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
                cancellation: Support::Supported,
                resume: Support::Supported,
                permissions: Support::Supported,
                token_usage: Support::Supported,
                ..Capabilities::default()
            },
            efforts: vec![],
        };
        Self {
            selection,
            profile,
            negotiated,
        }
    }
    fn thread(&self) -> ThreadBinding {
        let b =
            Binding::admit(self.selection.clone(), &self.profile, &self.negotiated, 10).unwrap();
        ThreadBinding::new(ThreadId::parse("thread-a").unwrap(), b, ThreadOrigin::New).unwrap()
    }
    fn query(&self, resume: Option<ResumeRef>) -> Result<Query, claude::Error> {
        Query::new(
            correlation(),
            self.thread(),
            resume,
            &self.profile,
            &self.negotiated,
            10,
        )
    }
    fn running(&self) -> Query {
        let mut q = self.query(None).unwrap();
        q.accept(event(1, EventKind::Init(session())), 10).unwrap();
        q
    }
    fn pending(&self) -> Query {
        let mut q = self.running();
        q.accept(event(2, EventKind::Permission(challenge())), 10)
            .unwrap();
        q
    }
}
fn correlation() -> Correlation {
    Correlation {
        worker: WorkerRef::parse("worker-a").unwrap(),
        run: RunId::parse("run-a").unwrap(),
    }
}
fn session() -> SessionRef {
    SessionRef::parse("session-a").unwrap()
}
fn policy() -> PolicyRef {
    PolicyRef::parse("policy-a").unwrap()
}
fn evidence() -> EvidenceId {
    EvidenceId::parse("evidence-a").unwrap()
}
fn event(sequence: u64, kind: EventKind) -> Event {
    Event {
        correlation: correlation(),
        sequence,
        session: session(),
        kind,
    }
}
fn challenge() -> Challenge {
    Challenge {
        correlation: correlation(),
        session: session(),
        sequence: 2,
        policy: policy(),
        input_sha256: [7; 32],
        preview: evidence(),
        expires_at_ms: 50,
    }
}
fn usage(billing: Billing) -> UsageReport {
    UsageReport {
        billing,
        tokens: TokenUsage {
            input: Observation::Unknown,
            output: Observation::Unknown,
            total: Observation::Unknown,
        },
        evidence: evidence(),
    }
}

#[test]
fn only_native_api_subset_admitted() {
    let mut f = Fixture::new();
    f.profile.billing = Billing::Subscription;
    assert!(matches!(f.query(None), Err(claude::Error::Unsupported)));
    f.profile.billing = Billing::Api;
    f.selection.mode = Mode::Inference;
    assert!(matches!(f.query(None), Err(claude::Error::Unsupported)));
}
#[test]
fn expired_binding_cannot_start() {
    let f = Fixture::new();
    assert!(matches!(
        Query::new(
            correlation(),
            f.thread(),
            None,
            &f.profile,
            &f.negotiated,
            90
        ),
        Err(claude::Error::Identity)
    ));
}
#[test]
fn resume_exact_thread_and_native_session() {
    let f = Fixture::new();
    let mut q = f
        .query(Some(ResumeRef {
            thread: f.thread(),
            session: session(),
        }))
        .unwrap();
    let mut wrong = event(1, EventKind::Init(session()));
    wrong.session = SessionRef::parse("other").unwrap();
    assert_eq!(q.accept(wrong, 10), Err(claude::Error::Correlation));
    q.accept(event(1, EventKind::Init(session())), 10).unwrap();
    let other = ThreadBinding::new(
        ThreadId::parse("other-thread").unwrap(),
        f.thread().binding().clone(),
        ThreadOrigin::New,
    )
    .unwrap();
    assert!(matches!(
        f.query(Some(ResumeRef {
            thread: other,
            session: session()
        })),
        Err(claude::Error::Identity)
    ));
}
#[test]
fn unknown_resume_capability_fails_closed() {
    let mut f = Fixture::new();
    f.negotiated.capabilities.resume = Support::Unknown;
    assert!(matches!(
        f.query(Some(ResumeRef {
            thread: f.thread(),
            session: session()
        })),
        Err(claude::Error::Unsupported)
    ));
}
#[test]
fn init_before_events_and_no_duplicate_init() {
    let f = Fixture::new();
    let mut q = f.query(None).unwrap();
    assert_eq!(
        q.accept(event(1, EventKind::Text(evidence())), 10),
        Err(claude::Error::State)
    );
    q.accept(event(1, EventKind::Init(session())), 10).unwrap();
    assert_eq!(
        q.accept(event(2, EventKind::Init(session())), 10),
        Err(claude::Error::State)
    );
    assert_eq!(q.last_sequence(), 1);
}
#[test]
fn cross_worker_run_session_and_replay_rejected() {
    let f = Fixture::new();
    let mut q = f.running();
    let mut e = event(2, EventKind::Unknown);
    e.correlation.worker = WorkerRef::parse("other-worker").unwrap();
    assert_eq!(q.accept(e, 10), Err(claude::Error::Correlation));
    let mut e = event(2, EventKind::Unknown);
    e.correlation.run = RunId::parse("other-run").unwrap();
    assert_eq!(q.accept(e, 10), Err(claude::Error::Correlation));
    let mut e = event(2, EventKind::Unknown);
    e.session = SessionRef::parse("other-session").unwrap();
    assert_eq!(q.accept(e, 10), Err(claude::Error::Correlation));
    assert_eq!(
        q.accept(event(3, EventKind::Unknown), 10),
        Err(claude::Error::Sequence)
    );
    q.accept(event(2, EventKind::Unknown), 10).unwrap();
    assert_eq!(
        q.accept(event(2, EventKind::Unknown), 10),
        Err(claude::Error::Sequence)
    );
    assert_eq!(q.phase(), Phase::Running);
}
#[test]
fn permission_is_exact_and_single_use() {
    let f = Fixture::new();
    let mut q = f.pending();
    let mut altered = challenge();
    altered.input_sha256[0] = 8;
    assert_eq!(
        q.decide(
            &altered,
            Decision::AllowReviewed,
            &policy(),
            &f.profile,
            &f.negotiated,
            11
        ),
        Err(claude::Error::Correlation)
    );
    q.decide(
        &challenge(),
        Decision::AllowReviewed,
        &policy(),
        &f.profile,
        &f.negotiated,
        11,
    )
    .unwrap();
    assert_eq!(
        q.decide(
            &challenge(),
            Decision::AllowReviewed,
            &policy(),
            &f.profile,
            &f.negotiated,
            11
        ),
        Err(claude::Error::Correlation)
    );
}
#[test]
fn stale_policy_expiry_and_revocation_prevent_allow_but_not_deny() {
    let mut f = Fixture::new();
    let mut q = f.pending();
    assert_eq!(
        q.decide(
            &challenge(),
            Decision::AllowReviewed,
            &PolicyRef::parse("new-policy").unwrap(),
            &f.profile,
            &f.negotiated,
            11
        ),
        Err(claude::Error::Permission)
    );
    assert_eq!(
        q.decide(
            &challenge(),
            Decision::AllowReviewed,
            &policy(),
            &f.profile,
            &f.negotiated,
            50
        ),
        Err(claude::Error::Expired)
    );
    f.profile.state = AccountState::Revoked;
    assert_eq!(
        q.decide(
            &challenge(),
            Decision::AllowReviewed,
            &policy(),
            &f.profile,
            &f.negotiated,
            11
        ),
        Err(claude::Error::Identity)
    );
    q.decide(
        &challenge(),
        Decision::Deny,
        &policy(),
        &f.profile,
        &f.negotiated,
        101,
    )
    .unwrap();
}
#[test]
fn overlapping_permission_and_result_while_pending_rejected() {
    let f = Fixture::new();
    let mut q = f.pending();
    let mut c = challenge();
    c.sequence = 3;
    assert_eq!(
        q.accept(event(3, EventKind::Permission(c)), 10),
        Err(claude::Error::State)
    );
    assert_eq!(
        q.accept(event(3, EventKind::Result(Outcome::Completed)), 10),
        Err(claude::Error::State)
    );
    assert_eq!(q.pending(), Some(&challenge()));
}
#[test]
fn unknown_permission_and_expired_challenges_rejected() {
    let mut f = Fixture::new();
    f.negotiated.capabilities.permissions = Support::Unknown;
    let mut q = f.running();
    assert_eq!(
        q.accept(event(2, EventKind::Permission(challenge())), 10),
        Err(claude::Error::Unsupported)
    );
    let f = Fixture::new();
    let mut q = f.running();
    assert_eq!(
        q.accept(event(2, EventKind::Permission(challenge())), 50),
        Err(claude::Error::Expired)
    );
}
#[test]
fn cancel_does_not_confirm_completion_and_invalidates_callback() {
    let mut f = Fixture::new();
    let mut q = f.pending();
    f.profile.state = AccountState::Expired;
    q.request_cancel(&f.profile).unwrap();
    assert_eq!(q.phase(), Phase::CancelRequested);
    assert!(q.pending().is_none());
    assert_eq!(
        q.decide(
            &challenge(),
            Decision::AllowReviewed,
            &policy(),
            &f.profile,
            &f.negotiated,
            11
        ),
        Err(claude::Error::State)
    );
    q.accept(event(3, EventKind::Result(Outcome::Completed)), 11)
        .unwrap();
    assert_eq!(q.phase(), Phase::Finished(Outcome::Completed));
    q.disconnect();
    assert_eq!(q.phase(), Phase::Finished(Outcome::Completed));
}
#[test]
fn disconnect_without_result_is_unknown() {
    let f = Fixture::new();
    let mut q = f.running();
    q.request_cancel(&f.profile).unwrap();
    q.disconnect();
    assert_eq!(q.phase(), Phase::Finished(Outcome::Unknown));
    assert_eq!(
        q.accept(event(2, EventKind::Result(Outcome::Cancelled)), 11),
        Err(claude::Error::State)
    );
    let mut q = f.query(None).unwrap();
    q.disconnect();
    assert_eq!(q.phase(), Phase::Finished(Outcome::Unknown));
}
#[test]
fn usage_attributed_not_inferred() {
    let f = Fixture::new();
    let mut q = f.running();
    assert_eq!(
        q.accept(event(2, EventKind::Usage(usage(Billing::Subscription))), 10),
        Err(claude::Error::Usage)
    );
    q.accept(event(2, EventKind::Usage(usage(Billing::Api))), 10)
        .unwrap();
    assert_eq!(q.last_usage(), Some(&usage(Billing::Api)));
    q.accept(
        event(3, EventKind::Result(Outcome::Failed(Failure::RateLimited))),
        10,
    )
    .unwrap();
    assert_eq!(
        q.phase(),
        Phase::Finished(Outcome::Failed(Failure::RateLimited))
    );
}
#[test]
fn event_cap_is_enforced() {
    let f = Fixture::new();
    let mut q = f.running();
    for i in 2..=65_536 {
        q.accept(event(i, EventKind::Unknown), 10).unwrap();
    }
    assert_eq!(
        q.accept(event(65_537, EventKind::Unknown), 10),
        Err(claude::Error::Limit)
    );
    q.disconnect();
    assert_eq!(q.phase(), Phase::Finished(Outcome::Unknown));
}
