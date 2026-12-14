#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_domain::{ConversationId, OwnerId, WorkspaceId};
use ai_tool_broker::web_policy::{Limits, RemotePolicy, browser as b, fetch as f};
use ai_tool_broker::{Action, Decision, Policy, Rule, Scope};
use std::net::Ipv4Addr;
const P: [u8; 32] = [1; 32];
const URL: &str = "https://example.com/a";
const IP: Ipv4Addr = Ipv4Addr::new(93, 184, 216, 34);
fn scope() -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: None,
        conversation: Some(ConversationId::parse("chat").unwrap()),
    }
}
fn remote() -> RemotePolicy {
    let mut p = RemotePolicy::new(
        scope(),
        vec!["example.com".into(), "example.org".into()],
        Limits {
            redirects: 2,
            wire_bytes: 100,
            decoded_bytes: 200,
        },
    )
    .unwrap();
    p.set_enabled(true);
    p
}
fn fetch(p: &RemotePolicy) -> f::Fetch {
    f::Fetch::new(p, scope(), URL.into(), P, 0, 100).unwrap()
}
fn authorize(x: &mut f::Fetch, p: &RemotePolicy, now: u64) -> f::Intent {
    let i = x.preview(p, P, now).unwrap();
    let policy = Policy::new(vec![Rule {
        scope: scope(),
        action: Action::Network,
        decision: Decision::Ask,
        fingerprint: Some(i.request.fingerprint),
    }]);
    let a = policy.approve(&i.request, now, now + 5).unwrap();
    x.authorize(p, P, &policy, &i, Some(a), now).unwrap()
}
fn get(x: &mut f::Fetch, p: &RemotePolicy, now: u64, evidence: u8) -> f::Intent {
    let dns = authorize(x, p, now);
    x.resolved(
        p,
        P,
        now,
        f::DnsReceipt {
            intent: dns,
            evidence: [evidence; 32],
            answers: vec![IP.into()],
            selected: IP,
            trusted_resolution: true,
        },
    )
    .unwrap();
    authorize(x, p, now)
}
fn response(i: &f::Intent, kind: f::ResponseKind, status: u16, evidence: u8) -> f::ResponseStart {
    f::ResponseStart {
        intent: i.clone(),
        evidence: [evidence; 32],
        peer: i.peer.unwrap(),
        status,
        kind,
        transport_verified: true,
    }
}
#[test]
fn separate_dns_and_get_authorizations_and_instance_binding() {
    let p = remote();
    let mut x = fetch(&p);
    let mut y = fetch(&p);
    let i = x.preview(&p, P, 1).unwrap();
    let j = y.preview(&p, P, 1).unwrap();
    assert_ne!(i.request.fingerprint, j.request.fingerprint);
    assert_eq!(
        x.authorize(&p, P, &Policy::default(), &i, None, 1),
        Err(f::Error::Denied)
    );
    let g = get(&mut x, &p, 2, 2);
    assert_eq!(g.effect, f::Effect::Get);
    assert_ne!(g.request.fingerprint, i.request.fingerprint);
    assert_eq!(x.preview(&p, P, 3), Err(f::Error::State));
}
#[test]
fn redirect_reauthorizes_dns_and_get_and_keeps_budget() {
    let p = remote();
    let mut x = fetch(&p);
    let i = get(&mut x, &p, 1, 2);
    x.response(
        &p,
        P,
        2,
        response(
            &i,
            f::ResponseKind::Redirect("https://example.org/b".into()),
            302,
            3,
        ),
    )
    .unwrap();
    x.chunk(&p, P, 3, &i, 20, b"ignored").unwrap();
    assert!(matches!(
        x.finish(&p, P, 4, &i, [4; 32], true).unwrap(),
        f::Progress::Redirect
    ));
    assert_eq!(x.phase(), f::Phase::NeedDns);
    assert_eq!(x.usage(), (20, 7));
    let j = get(&mut x, &p, 5, 5);
    assert_eq!(j.hop, 1);
    assert_ne!(j.request.fingerprint, i.request.fingerprint);
    x.response(&p, P, 6, response(&j, f::ResponseKind::PlainUtf8, 200, 6))
        .unwrap();
    x.chunk(&p, P, 7, &j, 10, "café\n".as_bytes()).unwrap();
    let f::Progress::Document(doc) = x.finish(&p, P, 8, &j, [7; 32], true).unwrap() else {
        panic!("document");
    };
    assert_eq!(doc.final_url(), "https://example.org/b");
    assert_eq!(doc.text(), "café\n");
    let (text, cite) = doc.cite(0, 5).unwrap();
    assert_eq!(text, "café");
    assert_eq!(cite.content_sha256, doc.sha256());
    assert!(doc.cite(0, 4).is_err());
    assert_eq!(x.usage(), (30, 13));
}
#[test]
fn private_dns_and_peer_mismatch_are_denied() {
    let p = remote();
    let mut x = fetch(&p);
    let i = authorize(&mut x, &p, 1);
    assert!(
        x.resolved(
            &p,
            P,
            2,
            f::DnsReceipt {
                intent: i,
                evidence: [2; 32],
                answers: vec![IP.into(), "127.0.0.1".parse().unwrap()],
                selected: IP,
                trusted_resolution: true
            }
        )
        .is_err()
    );
    assert_eq!(x.phase(), f::Phase::Failed);
    let mut x = fetch(&p);
    let i = get(&mut x, &p, 1, 2);
    let mut r = response(&i, f::ResponseKind::PlainUtf8, 200, 3);
    r.peer = "127.0.0.1:443".parse().unwrap();
    assert_eq!(x.response(&p, P, 2, r), Err(f::Error::Transport));
    assert_eq!(x.phase(), f::Phase::Unknown);
}
#[test]
fn redirects_to_local_or_repeated_url_are_denied() {
    let p = remote();
    for url in [URL, "http://127.0.0.1:8080/", "https://evil.org/"] {
        let mut x = fetch(&p);
        let i = get(&mut x, &p, 1, 2);
        assert_eq!(
            x.response(
                &p,
                P,
                2,
                response(&i, f::ResponseKind::Redirect(url.into()), 302, 3)
            ),
            Err(f::Error::Denied)
        );
    }
}
#[test]
fn cap_and_revocation_fail_closed() {
    let mut p = remote();
    let mut x = fetch(&p);
    let i = get(&mut x, &p, 1, 2);
    x.response(&p, P, 2, response(&i, f::ResponseKind::PlainUtf8, 200, 3))
        .unwrap();
    assert!(x.chunk(&p, P, 3, &i, 101, b"hi").is_err());
    assert_eq!(x.phase(), f::Phase::Unknown);
    let mut x = fetch(&p);
    let i = get(&mut x, &p, 1, 2);
    p.set_enabled(false);
    assert_eq!(
        x.response(&p, P, 2, response(&i, f::ResponseKind::PlainUtf8, 200, 3)),
        Err(f::Error::Stale)
    );
    assert_eq!(x.phase(), f::Phase::Unknown);
}
#[test]
fn incomplete_or_invalid_content_never_yields_document() {
    let p = remote();
    for (bytes, complete) in [
        (b"ok".as_slice(), false),
        (b"\xff".as_slice(), true),
        (b"a\0".as_slice(), true),
    ] {
        let mut x = fetch(&p);
        let i = get(&mut x, &p, 1, 2);
        x.response(&p, P, 2, response(&i, f::ResponseKind::PlainUtf8, 200, 3))
            .unwrap();
        x.chunk(&p, P, 3, &i, 2, bytes).unwrap();
        assert!(x.finish(&p, P, 4, &i, [4; 32], complete).is_err());
    }
}
#[test]
fn expiry_and_cancel_do_not_retry_active_fetch() {
    let p = remote();
    let mut x = fetch(&p);
    authorize(&mut x, &p, 1);
    assert_eq!(x.check_live(&p, P, 100), Err(f::Error::Stale));
    assert_eq!(x.phase(), f::Phase::Unknown);
    assert!(x.preview(&p, P, 101).is_err());
    let mut x = fetch(&p);
    x.cancel();
    assert_eq!(x.phase(), f::Phase::Failed);
}
fn open(mode: b::Mode, profile: u8) -> b::Open {
    b::Open {
        scope: scope(),
        profile: [profile; 32],
        audience: b::Audience::Human,
        mode,
        policy_revision: P,
        evidence: [8; 32],
        expires_ms: 100,
    }
}
fn ready(pool: &mut b::Pool, mode: b::Mode, profile: u8) -> b::Launch {
    let l = pool.open(1, open(mode, profile), true).unwrap();
    pool.ready(
        2,
        b::Ready {
            launch: l.clone(),
            host: [profile + 1; 32],
            evidence: [9; 32],
            isolation_verified: true,
        },
    )
    .unwrap();
    l
}
fn load(
    pool: &mut b::Pool,
    p: &RemotePolicy,
    l: &b::Launch,
    now: u64,
    navigation: (b::Move, Option<&str>),
    preview: Option<&b::Preview>,
    evidence: u8,
) {
    let n = pool
        .navigate(now, l.tab, navigation.0, navigation.1, p, preview, P, true)
        .unwrap();
    pool.loaded(
        now,
        b::Loaded {
            final_url: n.url.clone(),
            navigation: n,
            evidence: [evidence; 32],
            target_and_egress_verified: true,
        },
        p,
        preview,
        P,
    )
    .unwrap();
}
#[test]
fn no_host_until_explicit_open_and_release_confirmed() {
    let mut pool = b::Pool::new(scope(), 0).unwrap();
    assert!(pool.views().is_empty());
    assert_eq!(
        pool.open(1, open(b::Mode::Remote, 20), false),
        Err(b::Error::Denied)
    );
    let l = ready(&mut pool, b::Mode::Remote, 20);
    pool.close(l.tab).unwrap();
    assert_eq!(pool.exited(&l, [10; 32], false), Err(b::Error::Evidence));
    assert_eq!(pool.views().len(), 1);
    pool.exited(&l, [10; 32], true).unwrap();
    assert!(pool.views().is_empty());
    assert_eq!(
        pool.open(3, open(b::Mode::Remote, 20), true),
        Err(b::Error::Denied)
    );
}
#[test]
fn navigation_history_back_forward_refresh_and_truncate() {
    let p = remote();
    let mut pool = b::Pool::new(scope(), 0).unwrap();
    let l = ready(&mut pool, b::Mode::Remote, 20);
    load(&mut pool, &p, &l, 3, (b::Move::New, Some(URL)), None, 10);
    load(
        &mut pool,
        &p,
        &l,
        4,
        (b::Move::New, Some("https://example.org/b")),
        None,
        11,
    );
    load(&mut pool, &p, &l, 5, (b::Move::Back, None), None, 12);
    assert!(pool.views()[0].forward);
    assert_eq!(pool.views()[0].current.as_deref(), Some(URL));
    load(&mut pool, &p, &l, 6, (b::Move::Forward, None), None, 13);
    load(&mut pool, &p, &l, 7, (b::Move::Refresh, None), None, 14);
    load(&mut pool, &p, &l, 8, (b::Move::Back, None), None, 15);
    load(
        &mut pool,
        &p,
        &l,
        9,
        (b::Move::New, Some("https://example.com/c")),
        None,
        16,
    );
    assert!(!pool.views()[0].forward);
}
#[test]
fn history_never_bypasses_live_network_policy() {
    let mut p = remote();
    let mut pool = b::Pool::new(scope(), 0).unwrap();
    let l = ready(&mut pool, b::Mode::Remote, 20);
    load(&mut pool, &p, &l, 3, (b::Move::New, Some(URL)), None, 10);
    p.set_enabled(false);
    assert_eq!(
        pool.navigate(4, l.tab, b::Move::Refresh, None, &p, None, P, true),
        Err(b::Error::Denied)
    );
}
fn preview() -> b::Preview {
    b::Preview {
        scope: scope(),
        process: [30; 32],
        port: 3000,
        revision: [31; 32],
        evidence: [32; 32],
        expires_ms: 50,
        isolated_loopback: true,
    }
}
#[test]
fn local_preview_requires_exact_process_and_loopback_origin() {
    let p = remote();
    let pr = preview();
    let mut pool = b::Pool::new(scope(), 0).unwrap();
    let l = ready(&mut pool, b::Mode::Local(pr.clone()), 20);
    for url in [
        "http://localhost:3000/",
        "http://127.0.0.1:3001/",
        "http://192.168.1.1:3000/",
        "file:///tmp/x",
        "http://127.0.0.1:3000/../x",
    ] {
        assert_eq!(
            pool.navigate(3, l.tab, b::Move::New, Some(url), &p, Some(&pr), P, true),
            Err(b::Error::Denied)
        );
    }
    let mut wrong = pr.clone();
    wrong.process = [99; 32];
    assert_eq!(
        pool.navigate(
            3,
            l.tab,
            b::Move::New,
            Some("http://127.0.0.1:3000/"),
            &p,
            Some(&wrong),
            P,
            true
        ),
        Err(b::Error::Denied)
    );
    load(
        &mut pool,
        &p,
        &l,
        3,
        (b::Move::New, Some("http://127.0.0.1:3000/index")),
        Some(&pr),
        10,
    );
    pool.advance(50).unwrap();
    assert_eq!(pool.views()[0].phase, b::Phase::Unknown);
}
#[test]
fn loaded_redirect_or_policy_drift_quarantines_host() {
    let p = remote();
    let mut pool = b::Pool::new(scope(), 0).unwrap();
    let l = ready(&mut pool, b::Mode::Remote, 20);
    let n = pool
        .navigate(3, l.tab, b::Move::New, Some(URL), &p, None, P, true)
        .unwrap();
    assert_eq!(
        pool.loaded(
            4,
            b::Loaded {
                navigation: n,
                final_url: "https://example.org/".into(),
                evidence: [10; 32],
                target_and_egress_verified: true
            },
            &p,
            None,
            P
        ),
        Err(b::Error::Evidence)
    );
    assert_eq!(pool.views()[0].phase, b::Phase::Unknown);
    assert!(pool.exited(&l, [11; 32], true).is_ok());
}
#[test]
fn isolated_host_receipt_and_distinct_profile_required() {
    let mut pool = b::Pool::new(scope(), 0).unwrap();
    let l = pool.open(1, open(b::Mode::Remote, 20), true).unwrap();
    let mut o = open(b::Mode::Remote, 20);
    o.audience = b::Audience::Agent;
    assert_eq!(pool.open(1, o, true), Err(b::Error::Denied));
    assert_eq!(
        pool.ready(
            2,
            b::Ready {
                launch: l.clone(),
                host: [21; 32],
                evidence: [9; 32],
                isolation_verified: false
            }
        ),
        Err(b::Error::Evidence)
    );
    assert_eq!(pool.views()[0].phase, b::Phase::Unknown);
}

#[test]
fn effect_intent_exposes_exact_redirect_url_and_approval_expiry() {
    let p = remote();
    let mut x = fetch(&p);
    let i = x.preview(&p, P, 1).unwrap();
    assert_eq!(i.url, URL);
    let policy = Policy::new(vec![Rule {
        scope: scope(),
        action: Action::Network,
        decision: Decision::Ask,
        fingerprint: Some(i.request.fingerprint),
    }]);
    let a = policy.approve(&i.request, 1, 3).unwrap();
    let mut forged = i.clone();
    forged.url = "https://example.org/".into();
    assert_eq!(
        x.authorize(&p, P, &policy, &forged, Some(a), 1),
        Err(f::Error::Stale)
    );
    let a = policy.approve(&i.request, 1, 3).unwrap();
    x.authorize(&p, P, &policy, &i, Some(a), 1).unwrap();
    assert_eq!(x.revalidate(&p, P, &policy, 2), Ok(()));
    assert_eq!(x.revalidate(&p, P, &policy, 3), Err(f::Error::Stale));
    assert_eq!(x.phase(), f::Phase::Unknown);
}
#[test]
fn broker_revocation_invalidates_active_effect() {
    let p = remote();
    let mut x = fetch(&p);
    get(&mut x, &p, 1, 2);
    assert_eq!(
        x.revalidate(&p, P, &Policy::default(), 2),
        Err(f::Error::Denied)
    );
    assert_eq!(x.phase(), f::Phase::Unknown);
}
#[test]
fn browser_active_revocation_and_retired_host_identity() {
    let mut p = remote();
    let mut pool = b::Pool::new(scope(), 0).unwrap();
    let l = ready(&mut pool, b::Mode::Remote, 20);
    load(&mut pool, &p, &l, 3, (b::Move::New, Some(URL)), None, 10);
    p.set_enabled(false);
    assert_eq!(
        pool.revalidate(4, l.tab, &p, None, P),
        Err(b::Error::Denied)
    );
    assert_eq!(pool.views()[0].phase, b::Phase::Unknown);
    pool.exited(&l, [11; 32], true).unwrap();
    let next = pool.open(5, open(b::Mode::Remote, 22), true).unwrap();
    assert_eq!(
        pool.ready(
            6,
            b::Ready {
                launch: next,
                host: [21; 32],
                evidence: [12; 32],
                isolation_verified: true
            }
        ),
        Err(b::Error::Evidence)
    );
    assert_eq!(pool.views()[0].phase, b::Phase::Unknown);
}

#[test]
fn html_media_and_exact_source_citations() {
    let p = remote();
    let mut x = f::Fetch::new_for(&p, scope(), URL.into(), P, 0, 100, f::Media::Html).unwrap();
    let i = get(&mut x, &p, 1, 2);
    x.response(&p, P, 2, response(&i, f::ResponseKind::HtmlUtf8, 200, 3))
        .unwrap();
    let body = b"<p>A &amp; B</p><script>hidden</script><!-- secret --><p>End</p>";
    x.chunk(&p, P, 3, &i, body.len() as u64, body).unwrap();
    let f::Progress::Document(doc) = x.finish(&p, P, 4, &i, [4; 32], true).unwrap() else {
        panic!("document");
    };
    assert_eq!(doc.media(), f::Media::Html);
    assert_eq!(doc.text().as_bytes(), body);
    let runs = doc.html_source_runs().unwrap();
    assert_eq!(
        runs.runs.iter().map(|r| r.text).collect::<Vec<_>>(),
        ["A &amp; B", "End"]
    );
    for run in runs.runs {
        assert_eq!(
            &body[run.citation.start..run.citation.end],
            run.text.as_bytes()
        );
        assert_eq!(run.citation.content_sha256, doc.sha256());
        assert_eq!(run.citation.final_url, URL);
    }
    let mut plain = fetch(&p);
    let i = get(&mut plain, &p, 1, 2);
    assert_eq!(
        plain.response(&p, P, 2, response(&i, f::ResponseKind::HtmlUtf8, 200, 3)),
        Err(f::Error::Content)
    );
}

#[test]
fn html_source_extraction_declines_ambiguous_markup_without_losing_source() {
    let p = remote();
    for body in [
        "<p>text</p><svg><text>x</text></svg>",
        "<p>text</p><script><!-- x </script>",
        "<p title=\"unfinished>text",
        "<p>text</p><!-- unclosed",
    ] {
        let mut x = f::Fetch::new_for(&p, scope(), URL.into(), P, 0, 100, f::Media::Html).unwrap();
        let i = get(&mut x, &p, 1, 2);
        x.response(&p, P, 2, response(&i, f::ResponseKind::HtmlUtf8, 200, 3))
            .unwrap();
        x.chunk(&p, P, 3, &i, body.len() as u64, body.as_bytes())
            .unwrap();
        let f::Progress::Document(doc) = x.finish(&p, P, 4, &i, [4; 32], true).unwrap() else {
            panic!("document");
        };
        assert_eq!(doc.text(), body);
        assert!(doc.html_source_runs().is_err());
    }
}
