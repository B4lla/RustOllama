#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_domain::{ConversationId, OwnerId, WorkspaceId};
use ai_tool_broker::{Scope, marketplace_catalog as m, oauth_discovery as d};
fn scope() -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: None,
        conversation: Some(ConversationId::parse("chat").unwrap()),
    }
}
fn entry() -> m::Entry {
    m::Entry {
        key: m::Key {
            id: "example".into(),
            version: "1".into(),
        },
        publisher: "Example".into(),
        license: "Apache-2.0".into(),
        source: m::Origin::Imported,
        homepage: None,
        endpoint: Some("https://example.com/api/mcp".into()),
        channel: m::Channel::RemoteHttp,
        risk: m::Risk::Unknown,
        protocol: "mcp".into(),
        artifact_sha256: None,
        manifest_sha256: [1; 32],
        capabilities: vec![],
    }
}
fn resource() -> &'static [u8] {
    br#"{"resource":"https://example.com/api/mcp","authorization_servers":["https://auth.example.com/tenant","https://other.example.com"]}"#
}
fn issuer() -> &'static [u8] {
    br#"{"issuer":"https://auth.example.com/tenant","authorization_endpoint":"https://auth.example.com/authorize","token_endpoint":"https://auth.example.com/token","code_challenge_methods_supported":["S256"],"response_types_supported":["code"],"token_endpoint_auth_methods_supported":["none"]}"#
}
#[test]
fn explicit_two_stage_discovery_with_path_issuer() {
    let s = scope();
    let e = entry();
    let mut x = d::Session::start(s.clone(), &e, [2; 32], 1, 1000, true).unwrap();
    let f = x.next(&s, 2).unwrap();
    assert_eq!(
        f.url(),
        "https://example.com/.well-known/oauth-protected-resource/api/mcp"
    );
    x.accept(f, resource(), &s, 3, true).unwrap();
    assert_eq!(x.issuers(&s, 4).unwrap().len(), 2);
    assert!(x.next(&s, 4).is_err());
    assert!(x.choose(&s, "https://evil.example.com", 4, true).is_err());
    x.choose(&s, "https://auth.example.com/tenant", 4, true)
        .unwrap();
    let f = x.next(&s, 5).unwrap();
    assert_eq!(
        f.url(),
        "https://auth.example.com/.well-known/oauth-authorization-server/tenant"
    );
    x.accept(f, issuer(), &s, 6, true).unwrap();
    let m = x
        .finish(&s, &e, "client", vec!["tools:read".into()], 7, true)
        .unwrap();
    assert_eq!(m.issuer(), "https://auth.example.com/tenant");
    assert_eq!(m.resource(), "https://example.com/api/mcp");
}
#[test]
fn wrong_resource_and_issuer_fail_closed() {
    let s = scope();
    let e = entry();
    let mut x = d::Session::start(s.clone(), &e, [2; 32], 1, 1000, true).unwrap();
    let f = x.next(&s, 2).unwrap();
    assert!(x.accept(f,br#"{"resource":"https://other.example.com","authorization_servers":["https://auth.example.com"]}"#,&s,3,true).is_err());
    assert!(x.next(&s, 4).is_err());
    let mut x = d::Session::start(s.clone(), &e, [3; 32], 1, 1000, true).unwrap();
    let f = x.next(&s, 2).unwrap();
    x.accept(f, resource(), &s, 3, true).unwrap();
    x.choose(&s, "https://auth.example.com/tenant", 4, true)
        .unwrap();
    let f = x.next(&s, 5).unwrap();
    assert!(
        x.accept(f, br#"{"issuer":"https://other.example.com"}"#, &s, 6, true)
            .is_err()
    );
    assert!(x.finish(&s, &e, "client", vec![], 7, true).is_err());
}
#[test]
fn no_implicit_trust_or_cross_epoch_replay() {
    let s = scope();
    let e = entry();
    let mut x = d::Session::start(s.clone(), &e, [2; 32], 1, 1000, true).unwrap();
    let y = d::Session::start(s.clone(), &e, [3; 32], 1, 1000, true).unwrap();
    assert!(
        x.accept(y.next(&s, 2).unwrap(), resource(), &s, 3, true)
            .is_err()
    );
    let f = x.next(&s, 2).unwrap();
    assert!(x.accept(f, resource(), &s, 3, false).is_err());
    let f = x.next(&s, 2).unwrap();
    x.accept(f, resource(), &s, 3, true).unwrap();
    assert!(
        x.choose(&s, "https://auth.example.com/tenant", 4, false)
            .is_err()
    );
    assert!(x.issuers(&s, 1000).is_err());
}
#[cfg(feature = "mcp-http-lab")]
#[test]
fn network_fingerprint_is_bound_to_discovery_and_selected_peer() {
    use ai_tool_broker::{
        connector_http as h,
        web_policy::{Limits, RemotePolicy},
    };
    use std::net::{IpAddr, Ipv4Addr};
    let s = scope();
    let e = entry();
    let x = d::Session::start(s.clone(), &e, [2; 32], 1, 1000, true).unwrap();
    let f = x.next(&s, 2).unwrap();
    let mut p = RemotePolicy::new(
        s.clone(),
        vec!["example.com".into()],
        Limits {
            redirects: 0,
            wire_bytes: 65536,
            decoded_bytes: 65536,
        },
    )
    .unwrap();
    p.set_enabled(true);
    let ip = Ipv4Addr::new(8, 8, 8, 8);
    let other = Ipv4Addr::new(1, 1, 1, 1);
    let answers = [IpAddr::V4(ip), IpAddr::V4(other)];
    let a = h::metadata_get(&p, &f, &answers, ip).unwrap();
    let b = h::metadata_get(&p, &f, &answers, other).unwrap();
    assert_ne!(a.fingerprint, b.fingerprint);
    assert_ne!(a.fingerprint, f.request().fingerprint);
    assert_ne!(
        a.fingerprint,
        h::metadata_dns(&p, &f).unwrap().request().fingerprint
    );
    assert!(
        h::metadata_get(
            &p,
            &f,
            &[IpAddr::V4(Ipv4Addr::LOCALHOST)],
            Ipv4Addr::LOCALHOST
        )
        .is_err()
    );
}
