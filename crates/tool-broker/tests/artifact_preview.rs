#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_domain::{ConversationId, OwnerId, WorkspaceId};
use ai_tool_broker::web_policy::{Limits, RemotePolicy, browser as b};
use ai_tool_broker::{Action, Decision, Policy, Rule, Scope};
use b::artifact as a;
use sha2::{Digest, Sha256};
const HTML: &[u8] = b"<html><script src='app.js'></script></html>";
const JS: &[u8] = b"document.title='preview';";
fn hash(x: &[u8]) -> [u8; 32] {
    Sha256::digest(x).into()
}
fn scope() -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: None,
        conversation: Some(ConversationId::parse("chat").unwrap()),
    }
}
fn file(path: &str, kind: a::Kind, bytes: &[u8]) -> a::File {
    a::File {
        path: path.into(),
        kind,
        digest: hash(bytes),
        bytes: bytes.len() as u64,
    }
}
fn manifest() -> a::Manifest {
    a::Manifest {
        entry: "index.html".into(),
        files: vec![
            file("app.js", a::Kind::JavaScript, JS),
            file("index.html", a::Kind::Html, HTML),
        ],
    }
}
fn review() -> a::Review {
    let manifest = manifest();
    a::Review {
        scope: scope(),
        profile: [3; 32],
        policy_revision: [4; 32],
        binding: a::Binding {
            artifact: "artifact".into(),
            revision: [5; 32],
            manifest: manifest.fingerprint().unwrap(),
            origin: [6; 32],
            idle_ms: 20,
        },
        manifest,
        evidence: [7; 32],
        expires_ms: 100,
    }
}
fn policy(i: &a::Intent) -> Policy {
    Policy::new(vec![Rule {
        scope: scope(),
        action: Action::Execute,
        decision: Decision::Ask,
        fingerprint: Some(i.request.fingerprint),
    }])
}
fn setup() -> (b::Pool, a::Gate, a::Start, Policy) {
    let mut pool = b::Pool::new(scope(), 0).unwrap();
    let mut g = a::Gate::new(0);
    let i = g.review(&mut pool, 1, review()).unwrap();
    let p = policy(&i);
    let approval = p.approve(&i.request, 1, 80).unwrap();
    let start = g.open(&mut pool, 1, i, &p, approval).unwrap();
    (pool, g, start, p)
}
fn live(s: &a::Start) -> a::Live {
    a::Live {
        start: s.clone(),
        isolation: a::Isolation {
            host: [8; 32],
            origin: s.intent.review.binding.origin,
            manifest: s.intent.review.binding.manifest,
            evidence: [9; 32],
            offline_all_channels: true,
            no_privileged_ipc: true,
            ephemeral_storage: true,
            no_os_or_profile_access: true,
            no_permissions_or_popups: true,
            resource_limits_enforced: true,
        },
        policy_revision: [4; 32],
        evidence: [10; 32],
        observed_ms: 2,
        valid_until_ms: 50,
        artifact_current: true,
    }
}
fn ready() -> (b::Pool, a::Gate, a::Start, Policy, a::Live) {
    let (mut pool, mut g, s, p) = setup();
    let l = live(&s);
    g.ready(&mut pool, 2, l.clone(), &p).unwrap();
    (pool, g, s, p, l)
}
#[test]
fn manifest_is_exact_and_rejects_case_alias_and_traversal() {
    let mut m = manifest();
    let h = m.fingerprint().unwrap();
    m.files[0].digest = [1; 32];
    assert_ne!(m.fingerprint().unwrap(), h);
    m.files[0].path = "../app.js".into();
    assert!(m.fingerprint().is_err());
    let mut m = manifest();
    m.files.insert(0, file("APP.js", a::Kind::JavaScript, JS));
    assert!(m.fingerprint().is_err());
}
#[test]
fn inert_text_never_evaluates_markup() {
    assert_eq!(
        a::inert_text(a::Kind::Code, HTML, hash(HTML)).unwrap(),
        std::str::from_utf8(HTML).unwrap()
    );
    assert!(a::inert_text(a::Kind::Html, HTML, hash(HTML)).is_err());
    assert!(a::inert_text(a::Kind::Markdown, HTML, [1; 32]).is_err());
}
#[test]
fn opening_requires_specific_ask_even_with_broad_allow() {
    let mut pool = b::Pool::new(scope(), 0).unwrap();
    let mut g = a::Gate::new(0);
    let i = g.review(&mut pool, 1, review()).unwrap();
    let p = policy(&i);
    let approval = p.approve(&i.request, 1, 80).unwrap();
    let allow = Policy::new(vec![Rule {
        scope: scope(),
        action: Action::Execute,
        decision: Decision::Allow,
        fingerprint: None,
    }]);
    assert_eq!(
        g.open(&mut pool, 1, i, &allow, approval),
        Err(b::Error::Denied)
    );
    assert!(pool.views().is_empty());
}
#[test]
fn modified_review_cannot_reuse_confirmation() {
    let mut pool = b::Pool::new(scope(), 0).unwrap();
    let mut g = a::Gate::new(0);
    let i = g.review(&mut pool, 1, review()).unwrap();
    let p = policy(&i);
    let approval = p.approve(&i.request, 1, 80).unwrap();
    let mut forged = i;
    forged.review.binding.origin = [20; 32];
    assert_eq!(
        g.open(&mut pool, 1, forged, &p, approval),
        Err(b::Error::Stale)
    );
}
#[test]
fn generic_pool_open_ready_and_navigation_do_not_bypass_gate() {
    let (mut pool, mut g, s, p) = setup();
    let l = live(&s);
    assert_eq!(
        pool.open(2, s.launch.review.clone(), true),
        Err(b::Error::Denied)
    );
    assert_eq!(
        pool.ready(
            2,
            b::Ready {
                launch: s.launch.clone(),
                host: [8; 32],
                evidence: [9; 32],
                isolation_verified: true
            }
        ),
        Err(b::Error::Denied)
    );
    g.ready(&mut pool, 2, l, &p).unwrap();
    let mut remote = RemotePolicy::new(
        scope(),
        vec!["example.com".into()],
        Limits {
            redirects: 0,
            wire_bytes: 100,
            decoded_bytes: 100,
        },
    )
    .unwrap();
    remote.set_enabled(true);
    assert_eq!(
        pool.navigate(
            3,
            s.launch.tab,
            b::Move::New,
            Some("https://example.com/"),
            &remote,
            None,
            [4; 32],
            true
        ),
        Err(b::Error::Denied)
    );
}
#[test]
fn unsafe_isolation_receipt_quarantines_host() {
    let (mut pool, mut g, s, p) = setup();
    let mut l = live(&s);
    l.isolation.no_privileged_ipc = false;
    assert_eq!(g.ready(&mut pool, 2, l, &p), Err(b::Error::Denied));
    assert_eq!(pool.views()[0].phase, b::Phase::Unknown);
}
#[test]
fn virtual_resource_matches_exact_bytes_and_no_external_target() {
    let (mut pool, mut g, _, p, l) = ready();
    let r = g.resource(&mut pool, 3, &l, &p, "app.js", JS).unwrap();
    assert_eq!(r.digest, hash(JS));
    assert_eq!(r.mime, "text/javascript; charset=utf-8");
    for path in [
        "https://example.com/app.js",
        "../app.js",
        "file:///app.js",
        "APP.js",
        "app.js?q=1",
        "%61pp.js",
    ] {
        assert_eq!(
            g.resource(&mut pool, 3, &l, &p, path, JS),
            Err(b::Error::Denied)
        );
    }
    assert_eq!(
        g.resource(&mut pool, 3, &l, &p, "app.js", b"modified"),
        Err(b::Error::Evidence)
    );
}
#[test]
fn policy_or_revision_revocation_blocks_effect() {
    let (mut pool, mut g, _, p, mut l) = ready();
    l.artifact_current = false;
    assert_eq!(
        g.resource(&mut pool, 3, &l, &p, "app.js", JS),
        Err(b::Error::Denied)
    );
    assert_eq!(pool.views()[0].phase, b::Phase::Unknown);
    let (mut pool, mut g, _, _, l) = ready();
    assert_eq!(
        g.resource(&mut pool, 3, &l, &Policy::default(), "app.js", JS),
        Err(b::Error::Denied)
    );
}
#[test]
fn idle_activity_cannot_be_forged_by_generated_script() {
    let (mut pool, mut g, s, p, l) = ready();
    assert_eq!(g.touch(&mut pool, 10, &l, &p, false), Err(b::Error::Denied));
    assert_eq!(g.expire(&mut pool, 22, &p).unwrap(), vec![s.launch.clone()]);
    assert_eq!(pool.views()[0].phase, b::Phase::Stopping);
}
#[test]
fn release_requires_exact_host_and_physical_cleanup() {
    let (mut pool, mut g, s, p, l) = ready();
    g.close(&mut pool, 3, &s).unwrap();
    assert_eq!(
        pool.exited(&s.launch, [11; 32], true),
        Err(b::Error::Denied)
    );
    let mut e = a::Exit {
        start: s.clone(),
        host: Some(l.isolation.host),
        evidence: [11; 32],
        process_tree_absent: true,
        profile_destroyed: false,
        no_requests_in_flight: true,
    };
    assert_eq!(g.exited(&mut pool, 4, e.clone()), Err(b::Error::Evidence));
    e.profile_destroyed = true;
    g.exited(&mut pool, 4, e).unwrap();
    assert!(pool.views().is_empty());
    assert_eq!(g.review(&mut pool, 5, review()), Err(b::Error::Denied));
    let _ = p;
}
#[test]
fn approval_expiration_and_pool_identity_are_binding() {
    let (mut pool, mut g, s, p) = setup();
    let mut other = b::Pool::new(scope(), 0).unwrap();
    assert_eq!(g.ready(&mut other, 2, live(&s), &p), Err(b::Error::Stale));
    assert_eq!(g.expire(&mut pool, 80, &p).unwrap(), vec![s.launch]);
}
#[test]
fn stale_live_receipt_cannot_extend_authority() {
    let (mut pool, mut g, _, p, mut l) = ready();
    l.valid_until_ms = 60;
    assert_eq!(g.revalidate(&mut pool, 3, &l, &p), Err(b::Error::Stale));
    assert_eq!(pool.views()[0].phase, b::Phase::Unknown);
}

#[test]
fn separate_gates_share_origin_and_review_identity() {
    let (mut pool, _g, s, _) = setup();
    let mut other = a::Gate::new(1);
    let mut r = review();
    r.profile = [30; 32];
    assert_eq!(other.review(&mut pool, 2, r.clone()), Err(b::Error::Denied));
    r.binding.origin = [31; 32];
    r.evidence = [32; 32];
    let i = other.review(&mut pool, 2, r).unwrap();
    assert_ne!(i.id, s.intent.id);
}
#[test]
fn old_live_receipt_cannot_be_resurrected_after_expiry() {
    let (mut pool, mut g, _, p, mut l) = ready();
    l.observed_ms = 10;
    l.valid_until_ms = 12;
    l.evidence = [20; 32];
    g.revalidate(&mut pool, 10, &l, &p).unwrap();
    l.observed_ms = 13;
    l.valid_until_ms = 30;
    l.evidence = [21; 32];
    assert_eq!(g.revalidate(&mut pool, 13, &l, &p), Err(b::Error::Stale));
    assert_eq!(pool.views()[0].phase, b::Phase::Unknown);
}
#[test]
fn repeated_resources_cannot_exceed_request_budget() {
    let (mut pool, mut g, _, p, l) = ready();
    for _ in 0..256 {
        g.resource(&mut pool, 3, &l, &p, "app.js", JS).unwrap();
    }
    assert_eq!(
        g.resource(&mut pool, 3, &l, &p, "app.js", JS),
        Err(b::Error::Limit)
    );
    assert_eq!(pool.views()[0].phase, b::Phase::Unknown);
}
#[test]
fn calculator_updates_are_atomic_and_revision_bound() {
    use a::controls::*;
    let spec = Spec {
        inputs: vec![Input {
            id: "n".into(),
            min: 0,
            max: 10,
            step: 1,
            initial: 2,
        }],
        steps: vec![Step {
            id: "result".into(),
            operation: Operation::Divide,
            left: Operand::Literal(10),
            right: Operand::Input("n".into()),
        }],
        output: "result".into(),
    };
    let mut c = Calculator::new(spec).unwrap();
    assert_eq!(c.view().output, 5);
    assert_eq!(c.update(0, &[("n".into(), 0)]), Err(b::Error::Limit));
    assert_eq!(c.view().revision, 0);
    assert_eq!(c.update(0, &[("n".into(), 3)]).unwrap().output, 3);
    assert_eq!(c.update(0, &[("n".into(), 4)]), Err(b::Error::Stale));
}
fn export_gate() -> a::export::Gate {
    a::export::Gate::new(
        1,
        a::export::Review {
            scope: scope(),
            artifact: "artifact".into(),
            revision: [1; 32],
            policy_revision: [2; 32],
            kind: a::Kind::JavaScript,
            source: hash(JS),
            bytes: JS.len() as u64,
            destination: [3; 32],
            evidence: [4; 32],
            expires_ms: 20,
        },
    )
    .unwrap()
}
fn export_policy(i: &a::export::Intent) -> Policy {
    Policy::new(vec![Rule {
        scope: scope(),
        action: Action::Write,
        decision: Decision::Ask,
        fingerprint: Some(i.request.fingerprint),
    }])
}
#[test]
fn export_requires_its_own_write_approval_and_never_overwrites() {
    let mut g = export_gate();
    let i = g.intent().clone();
    let p = export_policy(&i);
    let grant = p.approve(&i.request, 1, 10).unwrap();
    assert_eq!(
        g.authorize(2, &i, &p, grant, [2; 32], JS, false),
        Err(b::Error::Denied)
    );
    assert_eq!(g.state(), a::export::State::Rejected);
    let mut g = export_gate();
    let i = g.intent().clone();
    let p = export_policy(&i);
    let grant = p.approve(&i.request, 1, 10).unwrap();
    let d = g.authorize(2, &i, &p, grant, [2; 32], JS, true).unwrap();
    g.finish(3, &d, &p, [2; 32], [3; 32], hash(JS), [5; 32], true)
        .unwrap();
    assert_eq!(g.state(), a::export::State::Completed);
}
#[test]
fn uncertain_export_cannot_be_retried_or_publish_late_success() {
    let mut g = export_gate();
    let i = g.intent().clone();
    let p = export_policy(&i);
    let d = g
        .authorize(
            2,
            &i,
            &p,
            p.approve(&i.request, 1, 10).unwrap(),
            [2; 32],
            JS,
            true,
        )
        .unwrap();
    assert_eq!(
        g.finish(10, &d, &p, [2; 32], [3; 32], hash(JS), [5; 32], true),
        Err(b::Error::Denied)
    );
    assert_eq!(g.state(), a::export::State::Unknown);
    assert_eq!(
        g.finish(11, &d, &p, [2; 32], [3; 32], hash(JS), [6; 32], true),
        Err(b::Error::Stale)
    );
    g.reconcile(&d, [7; 32], true, true).unwrap();
    assert_eq!(g.state(), a::export::State::Reconciled);
}
