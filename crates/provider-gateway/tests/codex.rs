#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_domain::{ConversationId, OwnerId, Support, Version, WorkspaceId};
use ai_provider_gateway::{
    codex::{self, *},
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
            provider: ProviderId::parse("fixture-codex").unwrap(),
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
                rate_windows: Support::Supported,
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
    fn session(&self, resume: Option<NativeThreadRef>) -> Result<Session, codex::Error> {
        let b =
            Binding::admit(self.selection.clone(), &self.profile, &self.negotiated, 10).unwrap();
        let t =
            ThreadBinding::new(ThreadId::parse("thread-a").unwrap(), b, ThreadOrigin::New).unwrap();
        Session::new(connection(), t, resume)
    }
    fn begin(&self, s: &mut Session, op: Operation) -> Result<Ticket, codex::Error> {
        s.begin(op, &self.profile, &self.negotiated, 10)
    }
    fn ready(&self, resume: Option<NativeThreadRef>) -> Session {
        let mut s = self.session(resume).unwrap();
        let ticket = self.begin(&mut s, Operation::Initialize).unwrap();
        s.reply(&ticket, Reply::Initialized).unwrap();
        s.initialized_sent(&connection()).unwrap();
        s
    }
    fn thread(&self) -> Session {
        let mut s = self.ready(None);
        let t = self.begin(&mut s, Operation::StartThread).unwrap();
        s.reply(&t, Reply::Thread(native_thread())).unwrap();
        s
    }
    fn running(&self) -> Session {
        let mut s = self.thread();
        let t = self.begin(&mut s, Operation::StartTurn).unwrap();
        s.reply(&t, Reply::Turn(turn())).unwrap();
        s
    }
}
fn connection() -> ConnectionId {
    ConnectionId::parse("connection-a").unwrap()
}
fn native_thread() -> NativeThreadRef {
    NativeThreadRef::parse("native-thread-a").unwrap()
}
fn turn() -> NativeTurnRef {
    NativeTurnRef::parse("native-turn-a").unwrap()
}

#[test]
fn envelope_classifies_metadata_without_payload() {
    assert_eq!(
        classify_line(br#"{"id":1,"result":{"secret":"CANARY"}}"#),
        Ok(Incoming::Success(1))
    );
    assert_eq!(
        classify_line(br#"{"jsonrpc":"2.0","id":2,"error":{"message":"CANARY"}}"#),
        Ok(Incoming::ErrorReply(2))
    );
    assert_eq!(
        classify_line(br#"{"method":"item/agentMessage/delta","params":{"delta":"CANARY"}}"#),
        Ok(Incoming::Notification(Method::TextDelta))
    );
    assert_eq!(
        classify_line(br#"{"method":"turn/completed","params":null}"#),
        Ok(Incoming::Notification(Method::TurnCompleted))
    );
    assert_eq!(
        classify_line(br#"{"method":"CANARY","id":"CANARY","params":{}}"#),
        Ok(Incoming::ServerRequest(Method::Unknown))
    );
    assert_eq!(
        classify_line(br#"{"method":"CANARY","futureField":123}"#),
        Ok(Incoming::Notification(Method::Unknown))
    );
}
#[test]
fn rejects_ambiguous_envelopes() {
    for input in [
        r#"{"id":1,"id":2,"result":{}}"#,
        r#"{"id":1,"result":null,"error":null}"#,
        r#"{"id":1,"method":"x","result":{}}"#,
        r#"{"method":"x","method":"y"}"#,
        r#"{"id":null,"result":{}}"#,
        r#"{"id":0,"result":{}}"#,
        r#"{"id":"1","result":{}}"#,
        r#"{"id":1.5,"result":{}}"#,
        r#"{"jsonrpc":"1.0","id":1,"result":{}}"#,
        r#"{"id":1,"result":{},"params":null}"#,
        r#"{"method":null}"#,
    ] {
        assert_eq!(
            classify_line(input.as_bytes()),
            Err(codex::Error::Envelope),
            "{input}"
        );
    }
}
#[test]
fn framing_is_single_bounded_json_line() {
    assert_eq!(
        classify_line(b"{\"id\":1,\"result\":null}\r\n"),
        Ok(Incoming::Success(1))
    );
    assert_eq!(classify_line(b"{}\n{}"), Err(codex::Error::Frame));
    assert_eq!(classify_line(b"[]"), Err(codex::Error::Frame));
    assert_eq!(classify_line(&vec![b' '; 262145]), Err(codex::Error::Frame));
    assert_eq!(
        classify_line(b"{\"method\":\"\xff\"}"),
        Err(codex::Error::Envelope)
    );
}
#[test]
fn handshake_requires_success_and_initialized() {
    let f = Fixture::new();
    let mut s = f.session(None).unwrap();
    assert_eq!(f.begin(&mut s, Operation::Models), Err(codex::Error::State));
    assert_eq!(s.initialized_sent(&connection()), Err(codex::Error::State));
    let ticket = f.begin(&mut s, Operation::Initialize).unwrap();
    assert_eq!(ticket.operation().method(), "initialize");
    assert_eq!(
        f.begin(&mut s, Operation::Initialize),
        Err(codex::Error::Busy)
    );
    s.reply(&ticket, Reply::Initialized).unwrap();
    assert_eq!(f.begin(&mut s, Operation::Models), Err(codex::Error::State));
    s.initialized_sent(&connection()).unwrap();
    assert_eq!(s.phase(), Phase::Ready);
    assert!(f.begin(&mut s, Operation::Models).is_ok());
}
#[test]
fn responses_are_correlated_and_replays_rejected() {
    let f = Fixture::new();
    let mut s = f.ready(None);
    let t = f.begin(&mut s, Operation::Account).unwrap();
    assert_eq!(s.reply(&t, Reply::Initialized), Err(codex::Error::Reply));
    assert_eq!(s.pending(), Some(&t));
    s.reply(&t, Reply::Read).unwrap();
    let next = f.begin(&mut s, Operation::Models).unwrap();
    assert!(next.id() > t.id());
    assert_eq!(s.reply(&t, Reply::Read), Err(codex::Error::Correlation));
    assert_eq!(s.pending(), Some(&next));
}
#[test]
fn stale_connection_with_same_numeric_id_rejected() {
    let f = Fixture::new();
    let mut old = f.session(None).unwrap();
    let stale = f.begin(&mut old, Operation::Initialize).unwrap();
    let b = Binding::admit(f.selection.clone(), &f.profile, &f.negotiated, 10).unwrap();
    let thread =
        ThreadBinding::new(ThreadId::parse("thread-a").unwrap(), b, ThreadOrigin::New).unwrap();
    let mut fresh =
        Session::new(ConnectionId::parse("connection-b").unwrap(), thread, None).unwrap();
    let current = f.begin(&mut fresh, Operation::Initialize).unwrap();
    assert_eq!(stale.id(), current.id());
    assert_eq!(
        fresh.reply(&stale, Reply::Initialized),
        Err(codex::Error::Correlation)
    );
}
#[test]
fn inference_binding_is_rejected() {
    let mut f = Fixture::new();
    f.selection.mode = Mode::Inference;
    assert!(matches!(f.session(None), Err(codex::Error::Identity)));
}
#[test]
fn revoked_or_changed_account_cannot_start_new_work() {
    let mut f = Fixture::new();
    let mut s = f.thread();
    f.profile.state = AccountState::Revoked;
    assert_eq!(
        f.begin(&mut s, Operation::StartTurn),
        Err(codex::Error::Identity)
    );
    f.profile.state = AccountState::Active;
    f.profile.key.account = AccountId::parse("account-b").unwrap();
    assert_eq!(
        f.begin(&mut s, Operation::StartTurn),
        Err(codex::Error::Identity)
    );
}
#[test]
fn resume_must_match_expected_reference() {
    let f = Fixture::new();
    let mut s = f.ready(Some(native_thread()));
    assert_eq!(
        f.begin(&mut s, Operation::StartThread),
        Err(codex::Error::State)
    );
    let t = f.begin(&mut s, Operation::ResumeThread).unwrap();
    assert_eq!(
        s.reply(&t, Reply::Thread(NativeThreadRef::parse("other").unwrap())),
        Err(codex::Error::Correlation)
    );
    s.reply(&t, Reply::Thread(native_thread())).unwrap();
    assert_eq!(s.phase(), Phase::ThreadReady);
}
#[test]
fn unknown_capabilities_are_not_enabled() {
    let mut f = Fixture::new();
    f.negotiated.capabilities.resume = Support::Unknown;
    f.negotiated.capabilities.rate_windows = Support::Unknown;
    assert!(matches!(
        f.session(Some(native_thread())),
        Err(codex::Error::Unsupported)
    ));
    let mut s = f.ready(None);
    assert_eq!(
        f.begin(&mut s, Operation::RateLimits),
        Err(codex::Error::Unsupported)
    );
}
#[test]
fn interrupt_ack_is_not_completion_even_after_revocation() {
    let mut f = Fixture::new();
    let mut s = f.running();
    f.profile.state = AccountState::Revoked;
    let t = f.begin(&mut s, Operation::Interrupt).unwrap();
    s.reply(&t, Reply::InterruptAck).unwrap();
    assert_eq!(s.phase(), Phase::Running);
    assert!(s.interrupt_requested());
    assert_eq!(s.last_outcome(), None);
    s.finish_turn(
        &connection(),
        &native_thread(),
        &turn(),
        Outcome::Interrupted,
    )
    .unwrap();
    assert_eq!(s.last_outcome(), Some(Outcome::Interrupted));
}
#[test]
fn completion_before_interrupt_reply_preserves_actual_outcome() {
    let f = Fixture::new();
    let mut s = f.running();
    let t = f.begin(&mut s, Operation::Interrupt).unwrap();
    s.finish_turn(&connection(), &native_thread(), &turn(), Outcome::Completed)
        .unwrap();
    assert_eq!(
        f.begin(&mut s, Operation::StartTurn),
        Err(codex::Error::Busy)
    );
    s.reply(&t, Reply::InterruptAck).unwrap();
    assert_eq!(s.phase(), Phase::ThreadReady);
    assert_eq!(s.last_outcome(), Some(Outcome::Completed));
}
#[test]
fn turn_correlation_and_reuse_are_checked() {
    let f = Fixture::new();
    let mut s = f.running();
    assert_eq!(
        s.finish_turn(
            &connection(),
            &native_thread(),
            &NativeTurnRef::parse("wrong").unwrap(),
            Outcome::Completed
        ),
        Err(codex::Error::Correlation)
    );
    s.finish_turn(&connection(), &native_thread(), &turn(), Outcome::Failed)
        .unwrap();
    assert_eq!(s.last_outcome(), Some(Outcome::Failed));
    let t = f.begin(&mut s, Operation::StartTurn).unwrap();
    assert_eq!(
        s.reply(&t, Reply::Turn(turn())),
        Err(codex::Error::Correlation)
    );
}
#[test]
fn disconnect_or_unknown_completion_is_not_success() {
    let f = Fixture::new();
    let mut s = f.running();
    s.finish_turn(&connection(), &native_thread(), &turn(), Outcome::Unknown)
        .unwrap();
    assert_eq!(s.phase(), Phase::Disconnected);
    assert_eq!(s.last_outcome(), Some(Outcome::Unknown));
    let mut s = f.thread();
    let ticket = f.begin(&mut s, Operation::StartTurn).unwrap();
    s.disconnect();
    assert_eq!(s.last_outcome(), Some(Outcome::Unknown));
    assert_eq!(
        s.reply(&ticket, Reply::Turn(turn())),
        Err(codex::Error::Correlation)
    );
    assert_eq!(
        f.begin(&mut s, Operation::StartTurn),
        Err(codex::Error::State)
    );
}
#[test]
fn typed_errors_preserved_without_fallback() {
    let f = Fixture::new();
    let mut s = f.ready(None);
    let t = f.begin(&mut s, Operation::Account).unwrap();
    s.reply(&t, Reply::Error(Failure::Unauthorized)).unwrap();
    assert_eq!(s.last_failure(), Some(Failure::Unauthorized));
    let t = f.begin(&mut s, Operation::RateLimits).unwrap();
    s.reply(&t, Reply::Error(Failure::RateLimited)).unwrap();
    assert_eq!(s.last_failure(), Some(Failure::RateLimited));
    assert_eq!(s.phase(), Phase::Ready);
    assert_eq!(s.pending(), None);
}
#[test]
fn envelope_bridge_checks_kind_and_connection_before_transition() {
    let f = Fixture::new();
    let mut s = f.session(None).unwrap();
    let t = f.begin(&mut s, Operation::Initialize).unwrap();
    assert_eq!(
        s.reply_from_envelope(
            &connection(),
            Incoming::Success(t.id() + 1),
            Reply::Initialized
        ),
        Err(codex::Error::Correlation)
    );
    assert_eq!(
        s.reply_from_envelope(
            &connection(),
            Incoming::ErrorReply(t.id()),
            Reply::Initialized
        ),
        Err(codex::Error::Reply)
    );
    assert_eq!(
        s.reply_from_envelope(
            &connection(),
            Incoming::ServerRequest(Method::Unknown),
            Reply::Initialized
        ),
        Err(codex::Error::Reply)
    );
    let envelope = classify_line(br#"{"id":1,"result":{}}"#).unwrap();
    s.reply_from_envelope(&connection(), envelope, Reply::Initialized)
        .unwrap();
    assert_eq!(s.phase(), Phase::AwaitInitialized);
}
#[test]
fn shared_synthetic_fixture_contains_only_expected_metadata() {
    let lines = include_str!("fixtures/codex-envelopes.jsonl");
    let expected = [
        Incoming::Success(1),
        Incoming::ErrorReply(2),
        Incoming::Notification(Method::TextDelta),
        Incoming::Notification(Method::TurnCompleted),
        Incoming::ServerRequest(Method::Unknown),
        Incoming::Notification(Method::Unknown),
    ];
    let actual: Vec<_> = lines
        .lines()
        .map(|line| classify_line(line.as_bytes()).unwrap())
        .collect();
    assert_eq!(actual.as_slice(), expected.as_slice());
    assert!(!format!("{actual:?}").contains("secret-canary"));
}
