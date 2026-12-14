#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_domain::{ConversationId, OwnerId, WorkspaceId};
use ai_tool_broker::web_policy::{Error, Limits, RemotePolicy};
use ai_tool_broker::{Action, Decision, Policy, Rule, Scope};
use std::net::{IpAddr, Ipv4Addr};

const URL: &str = "https://example.com/a?q=hello%20world";
const IP: Ipv4Addr = Ipv4Addr::new(93, 184, 216, 34);
const LIMITS: Limits = Limits {
    redirects: 2,
    wire_bytes: 100,
    decoded_bytes: 200,
};
fn scope(chat: &str) -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("workspace").unwrap(),
        project: None,
        conversation: Some(ConversationId::parse(chat).unwrap()),
    }
}
fn policy() -> RemotePolicy {
    RemotePolicy::new(
        scope("chat"),
        vec!["example.com".into(), "example.org".into()],
        LIMITS,
    )
    .unwrap()
}
fn enabled() -> RemotePolicy {
    let mut p = policy();
    p.set_enabled(true);
    p
}

#[test]
fn off_by_default_and_revocation() {
    let mut p = policy();
    assert_eq!(p.check_target(&scope("chat"), URL, 0), Err(Error::Disabled));
    p.set_enabled(true);
    assert_eq!(
        p.check_target(&scope("chat"), URL, 0).unwrap().domain(),
        "example.com"
    );
    p.set_enabled(false);
    assert_eq!(
        p.plan_hop(&scope("chat"), URL, 0, &[IP.into()], IP),
        Err(Error::Disabled)
    );
}
#[test]
fn exact_scope_and_domain() {
    let p = enabled();
    assert_eq!(p.check_target(&scope("other"), URL, 0), Err(Error::Scope));
    for url in [
        "https://sub.example.com/",
        "https://example.com.evil.org/",
        "https://example.net/",
    ] {
        assert_eq!(
            p.check_target(&scope("chat"), url, 0),
            Err(Error::DomainDenied)
        );
    }
}
#[test]
fn ambiguous_urls_are_denied() {
    let p = enabled();
    for url in [
        "http://example.com/",
        "file:///etc/passwd",
        "https://example.com@evil.org/",
        "https://example.com:443/",
        "https://example.com./",
        "https://EXAMPLE.com/",
        "https://example.com",
        "https://127.0.0.1/",
        "https://2130706433/",
        "https://0x7f.0.0.1/",
        "https://[::1]/",
        "https://example.com\\@evil.org/",
        "https://example.com/a#b",
        "https://example.com/%zz",
        "https://example.com/a\r\n",
        "https://example.com/%0d%0a",
        "https://example.com/%5C",
        "https://example.com/á",
        "//example.com/",
    ] {
        assert_eq!(
            p.check_target(&scope("chat"), url, 0),
            Err(Error::InvalidUrl),
            "{url:?}"
        );
    }
}
#[test]
fn reject_special_destinations_even_in_mixed_resolution() {
    let p = enabled();
    for addr in [
        "0.0.0.0",
        "10.1.2.3",
        "100.100.100.200",
        "127.0.0.1",
        "169.254.169.254",
        "172.16.0.1",
        "192.168.1.1",
        "192.0.0.1",
        "192.0.2.1",
        "192.88.99.1",
        "198.18.0.1",
        "198.51.100.1",
        "203.0.113.1",
        "224.0.0.1",
        "255.255.255.255",
        "168.63.129.16",
        "::1",
        "::ffff:127.0.0.1",
        "2001:4860:4860::8888",
    ] {
        let answers = [IP.into(), addr.parse::<IpAddr>().unwrap()];
        assert_eq!(
            p.plan_hop(&scope("chat"), URL, 0, &answers, IP),
            Err(Error::AddressDenied),
            "{addr}"
        );
    }
}
#[test]
fn selected_address_must_be_resolved_and_peer_pinned() {
    let p = enabled();
    let s = scope("chat");
    assert_eq!(p.plan_hop(&s, URL, 0, &[], IP), Err(Error::Resolution));
    assert_eq!(
        p.plan_hop(&s, URL, 0, &["8.8.8.8".parse().unwrap()], IP),
        Err(Error::Resolution)
    );
    assert_eq!(
        p.plan_hop(&s, URL, 0, &[IP.into(); 33], IP),
        Err(Error::Resolution)
    );
    let plan = p.plan_hop(&s, URL, 0, &[IP.into()], IP).unwrap();
    assert_eq!(plan.peer().to_string(), "93.184.216.34:443");
    assert_eq!(plan.check_peer(plan.peer()), Ok(()));
    assert_eq!(
        plan.check_peer("127.0.0.1:443".parse().unwrap()),
        Err(Error::PeerMismatch)
    );
    assert_eq!(
        plan.check_peer("93.184.216.34:80".parse().unwrap()),
        Err(Error::PeerMismatch)
    );
}
#[test]
fn every_redirect_requires_new_check() {
    let p = enabled();
    let s = scope("chat");
    assert!(
        p.plan_hop(&s, "https://example.org/", 2, &[IP.into()], IP)
            .is_ok()
    );
    assert_eq!(p.check_target(&s, URL, 3), Err(Error::RedirectLimit));
    assert_eq!(
        p.check_target(&s, "https://evil.org/", 1),
        Err(Error::DomainDenied)
    );
    assert_eq!(
        p.plan_hop(&s, URL, 1, &["169.254.169.254".parse().unwrap()], IP),
        Err(Error::AddressDenied)
    );
}
#[test]
fn network_request_requires_separate_broker_and_exact_fingerprint() {
    let p = enabled();
    let s = scope("chat");
    let first = p.plan_hop(&s, URL, 0, &[IP.into()], IP).unwrap();
    let dns = p.dns_request(&s, URL, 0).unwrap();
    let redirect = p.plan_hop(&s, URL, 1, &[IP.into()], IP).unwrap();
    let changed = p
        .plan_hop(&s, "https://example.com/b", 0, &[IP.into()], IP)
        .unwrap();
    let other_ip = Ipv4Addr::new(8, 8, 8, 8);
    let changed_peer = p
        .plan_hop(&s, URL, 0, &[other_ip.into()], other_ip)
        .unwrap();
    assert_eq!(first.request().action, Action::Network);
    assert_eq!(Policy::default().decide(first.request()), Decision::Deny);
    assert_eq!(Policy::default().decide(&dns), Decision::Deny);
    let broker = Policy::new(vec![Rule {
        scope: s,
        action: Action::Network,
        decision: Decision::Allow,
        fingerprint: Some(first.request().fingerprint),
    }]);
    assert_eq!(broker.decide(first.request()), Decision::Allow);
    assert_eq!(broker.decide(&dns), Decision::Deny);
    for plan in [redirect, changed, changed_peer] {
        assert_eq!(broker.decide(plan.request()), Decision::Deny);
    }
}
#[test]
fn separate_and_sticky_byte_budgets() {
    let p = enabled();
    let mut b = p.body_budget();
    assert_eq!(b.charge(50, 180), Ok(()));
    assert_eq!(b.charge(50, 20), Ok(()));
    assert_eq!(b.usage(), (100, 200));
    assert_eq!(b.charge(0, 1), Err(Error::BodyLimit));
    assert_eq!(b.charge(0, 0), Err(Error::BodyLimit));
    let mut b = p.body_budget();
    assert_eq!(b.charge(1, 0), Ok(()));
    assert_eq!(b.charge(u64::MAX, 0), Err(Error::BodyLimit));
    let mut b = p.body_budget();
    assert_eq!(b.charge(101, 0), Err(Error::BodyLimit));
}
#[test]
fn invalid_policy_and_url_caps() {
    for domain in [
        "*.example.com",
        "localhost",
        "127.0.0.1",
        "metadata.google.internal",
        "xn--example.com",
    ] {
        assert!(matches!(
            RemotePolicy::new(scope("chat"), vec![domain.into()], LIMITS),
            Err(Error::InvalidPolicy)
        ));
    }
    assert!(matches!(
        RemotePolicy::new(
            scope("chat"),
            vec![],
            Limits {
                redirects: 11,
                ..LIMITS
            }
        ),
        Err(Error::InvalidPolicy)
    ));
    assert!(matches!(
        RemotePolicy::new(
            scope("chat"),
            vec![],
            Limits {
                decoded_bytes: 0,
                ..LIMITS
            }
        ),
        Err(Error::InvalidPolicy)
    ));
    let p = enabled();
    assert_eq!(
        p.check_target(
            &scope("chat"),
            &format!("https://example.com/{}", "a".repeat(4096)),
            0
        ),
        Err(Error::InvalidUrl)
    );
}
#[test]
fn fingerprints_match_independent_byte_fixture() {
    let p = enabled();
    let s = scope("chat");
    let dns = p.dns_request(&s, URL, 0).unwrap();
    let hop = p.plan_hop(&s, URL, 0, &[IP.into()], IP).unwrap();
    let fixture = include_str!("fixtures/f11/fingerprints.txt");
    let mut lines = fixture.lines();
    fn hex(bytes: [u8; 32]) -> String {
        use std::fmt::Write;
        bytes.iter().fold(String::new(), |mut output, b| {
            write!(&mut output, "{b:02x}").unwrap();
            output
        })
    }
    assert_eq!(Some(hex(dns.fingerprint).as_str()), lines.next());
    assert_eq!(Some(hex(hop.request().fingerprint).as_str()), lines.next());
    assert_eq!(lines.next(), None);
}
