#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_domain::{ConversationId, OwnerId, WorkspaceId};
use ai_tool_broker::{Action, Scope, connectors as c, mcp_discovery as d, mcp_legacy as l};
fn fixture() -> (c::ConnectorManager, d::Target) {
    let s = Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: None,
        conversation: Some(ConversationId::parse("chat").unwrap()),
    };
    let manifest = c::Manifest {
        connector: "example".into(),
        version: "1".into(),
        manifest_sha256: [1; 32],
        transport: c::Transport::RemoteHttp,
    };
    let mut m = c::ConnectorManager::new(s.clone(), [2; 32]).unwrap();
    m.install_reviewed(manifest.clone()).unwrap();
    let binding = c::Binding {
        key: c::AccountKey {
            connector: "example".into(),
            account: "account".into(),
        },
        manifest_sha256: [1; 32],
        target_sha256: [3; 32],
        environment: c::Environment::Test,
        policy_revision: 1,
    };
    (
        m,
        d::Target {
            scope: s,
            binding,
            account_epoch: 1,
            endpoint: "https://example.com/mcp".into(),
            authorization: [4; 32],
            manifest,
        },
    )
}
fn init(version: &str) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":version,"capabilities":{"tools":{}},"serverInfo":{"name":"fixture","version":"1"}}})).unwrap()
}
fn tools(id: u64, name: &str, cursor: Option<&str>) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({"jsonrpc":"2.0","id":id,"result":{"tools":[{"name":name,"inputSchema":{"type":"object"}}],"nextCursor":cursor}})).unwrap()
}
fn ready(m: &mut c::ConnectorManager, t: &d::Target, header: Option<&str>) -> l::Session {
    let mut s = l::Session::start(
        m,
        t.clone(),
        l::Version::November2025,
        [5; 32],
        1,
        1000,
        true,
    )
    .unwrap();
    let p = s.next(t, 2).unwrap();
    assert_eq!(p.step(), l::Step::Initialize);
    s.accept(p, 200, header, &init("2025-11-25"), t, 3, true)
        .unwrap();
    let p = s.next(t, 4).unwrap();
    assert_eq!(p.step(), l::Step::Initialized);
    assert_eq!(p.id(), None);
    s.accept(p, 202, None, b"", t, 5, true).unwrap();
    s
}
#[test]
fn handshake_pagination_and_reviewed_publication() {
    let (mut m, t) = fixture();
    let mut s = ready(&mut m, &t, Some("session-fixture"));
    let p = s.next(&t, 6).unwrap();
    assert_eq!(p.id(), Some(2));
    assert!(
        !s.accept(p, 200, None, &tools(2, "a", Some("next")), &t, 7, true)
            .unwrap()
    );
    let p = s.next(&t, 8).unwrap();
    assert_eq!(p.id(), Some(3));
    assert!(
        s.accept(
            p,
            200,
            Some("session-fixture"),
            &tools(3, "b", None),
            &t,
            9,
            true
        )
        .unwrap()
    );
    let complete = s.finish(&t, 10).unwrap();
    assert!(complete.stateful());
    let snap = complete.snapshot();
    let cs = snap.candidates(&t, 11).unwrap();
    assert_eq!(cs.len(), 2);
    let reviewed = d::ReviewedTool {
        name: "a".into(),
        schema_hash: cs[0].schema_hash,
        action: Action::Read,
    };
    snap.publish(&mut m, &t, &[reviewed], snap.digest(), 12, true)
        .unwrap();
    assert!(m.exposed(&t.binding, false, 13).unwrap().is_empty());
}
#[test]
fn unsupported_negotiation_and_notification_body_fail_closed() {
    let (mut m, t) = fixture();
    let mut s = l::Session::start(
        &mut m,
        t.clone(),
        l::Version::June2025,
        [5; 32],
        1,
        1000,
        true,
    )
    .unwrap();
    let p = s.next(&t, 2).unwrap();
    assert_eq!(
        s.accept(p, 200, None, &init("2025-11-25"), &t, 3, true),
        Err(l::Error::Unsupported)
    );
    assert!(s.next(&t, 4).is_err());
    let mut s = l::Session::start(
        &mut m,
        t.clone(),
        l::Version::June2025,
        [6; 32],
        5,
        1000,
        true,
    )
    .unwrap();
    let p = s.next(&t, 6).unwrap();
    s.accept(p, 200, None, &init("2025-06-18"), &t, 7, true)
        .unwrap();
    let p = s.next(&t, 8).unwrap();
    assert!(s.accept(p, 202, None, b"x", &t, 9, true).is_err());
}
#[test]
fn changed_session_and_duplicate_tool_abort() {
    let (mut m, t) = fixture();
    let mut s = ready(&mut m, &t, Some("first"));
    let p = s.next(&t, 6).unwrap();
    assert_eq!(
        s.accept(p, 200, Some("second"), &tools(2, "a", None), &t, 7, true),
        Err(l::Error::Stale)
    );
    let (mut m, t) = fixture();
    let mut s = ready(&mut m, &t, None);
    let p = s.next(&t, 6).unwrap();
    s.accept(p, 200, None, &tools(2, "a", Some("next")), &t, 7, true)
        .unwrap();
    let p = s.next(&t, 8).unwrap();
    assert_eq!(
        s.accept(p, 200, None, &tools(3, "a", None), &t, 9, true),
        Err(l::Error::Duplicate)
    );
    assert!(s.finish(&t, 10).is_err());
}
#[test]
fn stale_binding_and_unverified_transport_cannot_advance() {
    let (mut m, t) = fixture();
    let mut s = ready(&mut m, &t, None);
    let p = s.next(&t, 6).unwrap();
    assert_eq!(
        s.accept(p, 200, None, &tools(2, "a", None), &t, 7, false),
        Err(l::Error::Denied)
    );
    let mut other = t.clone();
    other.account_epoch += 1;
    assert!(s.next(&other, 8).is_err());
    assert!(s.next(&t, 1000).is_err());
}
#[cfg(feature = "mcp-http-lab")]
#[test]
fn legacy_sse_event_id_does_not_enable_resume() {
    use ai_tool_broker::mcp_sse::Decoder;
    let raw = b"id: 17\nretry: 1000\ndata: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{}}\n\n";
    let mut d = Decoder::legacy(1, 1024).unwrap();
    assert!(d.feed(raw).unwrap().is_some());
    assert!(d.finish().is_ok());
    let mut d = Decoder::new(1, 1024).unwrap();
    assert!(d.feed(raw).is_err());
}

#[test]
fn explicit_close_consumes_stateful_session_and_stateless_needs_no_delete() {
    use ai_tool_broker::{Decision, Policy, Rule};
    let (mut m, t) = fixture();
    let mut s = ready(&mut m, &t, Some("secret-session"));
    let p = s.next(&t, 6).unwrap();
    s.accept(p, 200, None, &tools(2, "a", None), &t, 7, true)
        .unwrap();
    let done = s.finish(&t, 8).unwrap();
    let plan = done.prepare_close(&t, 9, true).unwrap().unwrap();
    let req = plan.request().clone();
    let policy = Policy::new(vec![Rule {
        scope: t.scope.clone(),
        action: Action::Network,
        decision: Decision::Ask,
        fingerprint: Some(req.fingerprint),
    }]);
    let a = policy.approve(&req, 9, 100).unwrap();
    let attempt = plan.authorize(&t, &policy, a, 10).unwrap();
    assert_eq!(attempt.endpoint(), t.endpoint);
    assert_eq!(attempt.version(), l::Version::November2025);
    assert_eq!(attempt.binding().account_epoch, t.account_epoch);
    assert!(attempt.check(&attempt.binding(), 60009).is_err());
    let mut s = ready(&mut m, &t, None);
    let p = s.next(&t, 6).unwrap();
    s.accept(p, 200, None, &tools(2, "a", None), &t, 7, true)
        .unwrap();
    assert!(
        s.finish(&t, 8)
            .unwrap()
            .prepare_close(&t, 9, true)
            .unwrap()
            .is_none()
    );
}
#[test]
fn close_rejects_changed_target_and_unapproved_policy() {
    use ai_tool_broker::{Decision, Policy, Rule};
    let (mut m, t) = fixture();
    let mut s = ready(&mut m, &t, Some("session"));
    let p = s.next(&t, 6).unwrap();
    s.accept(p, 200, None, &tools(2, "a", None), &t, 7, true)
        .unwrap();
    let plan = s
        .finish(&t, 8)
        .unwrap()
        .prepare_close(&t, 9, true)
        .unwrap()
        .unwrap();
    let req = plan.request().clone();
    let policy = Policy::new(vec![Rule {
        scope: t.scope.clone(),
        action: Action::Network,
        decision: Decision::Ask,
        fingerprint: Some(req.fingerprint),
    }]);
    let a = policy.approve(&req, 9, 100).unwrap();
    let mut other = t.clone();
    other.account_epoch += 1;
    assert!(plan.authorize(&other, &policy, a, 10).is_err());
}
