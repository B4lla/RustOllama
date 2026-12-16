#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_domain::{
    ConversationId, EvidenceId, OwnerId, ProjectId, RunId, Support, Version, WorkspaceId,
};
use ai_provider_gateway::{lifecycle as l, *};
const EPOCH: l::Digest = [1; 32];
fn ev(s: &str) -> EvidenceId {
    EvidenceId::parse(s).unwrap()
}
fn run(s: &str) -> RunId {
    RunId::parse(s).unwrap()
}
fn limits() -> l::Limits {
    l::Limits {
        workers: 4,
        startup_ms: 10,
        run_ms: 20,
        idle_ms: 5,
        stop_ms: 5,
    }
}
fn pool() -> l::Pool {
    l::Pool::new(EPOCH, limits(), 0).unwrap()
}
fn inputs(
    account_id: &str,
    chat: &str,
    thread: &str,
    billing: Billing,
    profile: u8,
    identity: u8,
) -> (ThreadBinding, l::AccessReview, AccountSnapshot, Negotiated) {
    let owner = OwnerId::parse("owner").unwrap();
    let scope = Scope {
        owner: owner.clone(),
        workspace: WorkspaceId::parse("workspace").unwrap(),
        project: Some(ProjectId::parse("project").unwrap()),
        conversation: ConversationId::parse(chat).unwrap(),
    };
    let key = AccountKey {
        owner,
        provider: ProviderId::parse("codex").unwrap(),
        account: AccountId::parse(account_id).unwrap(),
    };
    let model = ModelId::parse("model").unwrap();
    let account = AccountSnapshot {
        key: key.clone(),
        scope: scope.clone(),
        state: AccountState::Active,
        billing,
        valid_until_ms: 1000,
    };
    let negotiated = Negotiated {
        account: key.clone(),
        model: model.clone(),
        revision: NegotiationId::parse("neg").unwrap(),
        contract: Version::V1,
        valid_until_ms: 1000,
        capabilities: Capabilities {
            agent: Support::Supported,
            cancellation: Support::Supported,
            compaction: Support::Supported,
            context: Support::Supported,
            ..Capabilities::default()
        },
        efforts: vec![],
    };
    let binding = Binding::admit(
        Selection {
            scope,
            account: key,
            model,
            mode: Mode::NativeAgent,
            effort: None,
        },
        &account,
        &negotiated,
        0,
    )
    .unwrap();
    let thread = ThreadBinding::new(
        ThreadId::parse(thread).unwrap(),
        binding.clone(),
        ThreadOrigin::New,
    )
    .unwrap();
    let review = l::AccessReview {
        binding,
        surface: l::Surface::CodexAppServer,
        release: [2; 32],
        profile_root: [profile; 32],
        native_identity: [identity; 32],
        policy_revision: [3; 32],
        evidence: ev("review"),
        reviewed_at_ms: 0,
        expires_at_ms: 100,
        distribution_authorized: true,
    };
    (thread, review, account, negotiated)
}
fn fixture() -> (ThreadBinding, l::AccessReview, AccountSnapshot, Negotiated) {
    inputs("a", "chat", "thread", Billing::Subscription, 4, 5)
}
fn obs(w: l::WorkerId, seq: u64, review: &l::AccessReview) -> l::Observation {
    l::Observation {
        worker: w,
        release: review.release,
        profile_root: review.profile_root,
        native_identity: review.native_identity,
        policy_revision: review.policy_revision,
        sequence: seq,
        evidence: ev(&format!("obs-{seq}")),
    }
}
fn start(
    p: &mut l::Pool,
    now: u64,
    id: &str,
    f: &(ThreadBinding, l::AccessReview, AccountSnapshot, Negotiated),
) -> l::Start {
    let l::Admission::Start(s) = p
        .admit(now, run(id), f.0.clone(), f.1.clone(), &f.2, &f.3, true)
        .unwrap()
    else {
        panic!("expected start")
    };
    s
}
fn ready(
    p: &mut l::Pool,
    now: u64,
    s: &l::Start,
    f: &(ThreadBinding, l::AccessReview, AccountSnapshot, Negotiated),
) -> l::Lease {
    p.ready(now, s, obs(s.worker, 1, &f.1), &f.2, &f.3).unwrap()
}
fn release(p: &mut l::Pool, now: u64, worker: l::WorkerId) {
    p.exit(
        now,
        l::Exit {
            worker,
            resources_released: true,
            evidence: ev("exit"),
        },
    )
    .unwrap();
}

use ai_domain::Observation;
use ai_provider_gateway::compaction as c;
fn session(f: &(ThreadBinding, l::AccessReview, AccountSnapshot, Negotiated)) -> c::Session {
    c::Session {
        thread: f.0.clone(),
        surface: f.1.surface,
        release: f.1.release,
        policy_revision: f.1.policy_revision,
        native_session: [8; 32],
    }
}
fn caps(s: &c::Session) -> c::Capabilities {
    c::Capabilities {
        session: s.clone(),
        evidence: ev("cap"),
        manual: Support::Supported,
        disable_auto: Support::Supported,
        native_threshold: Support::Supported,
        restore_default: Support::Supported,
        timing: c::ApplyTiming::Immediate,
    }
}
fn policy(mode: c::Mode) -> c::Policy {
    c::Policy {
        mode,
        reserve_output: 8192,
        reserve_tools: 2048,
        cooldown_ms: 2,
        min_reduction: 100,
        max_attempts: 4,
    }
}
fn native() -> c::Policy {
    policy(c::Mode::NativeDefault)
}
fn host_auto() -> c::Policy {
    policy(c::Mode::Automatic {
        threshold: c::Threshold::Percent(75),
        owner: c::Owner::HostBeforeTurn,
    })
}
fn reported(n: u64) -> Observation<u64> {
    Observation::Reported {
        value: n,
        evidence: ev("provider-metric"),
    }
}
fn ctx(s: &c::Session, seq: u64, rev: u8, at: u64, used: u64) -> c::Context {
    c::Context {
        session: s.clone(),
        revision: [rev; 32],
        sequence: seq,
        observed_ms: at,
        evidence: ev(&format!("ctx-{seq}")),
        maximum: reported(128_000),
        configured: reported(100_000),
        occupied: reported(used),
        native_auto_window: Observation::Unknown,
    }
}
fn live(s: &c::Session, lease: &l::Lease, applied: c::Applied) -> c::Live {
    c::Live {
        session: s.clone(),
        lease: lease.clone(),
        applied,
        evidence: ev("live"),
        context_revision: Some([10; 32]),
        observed_ms: 2,
        valid_until_ms: 20,
        official_surface_authorized: true,
        zero_additional_api_cost: true,
        idle: true,
        no_pending_effects: true,
    }
}
fn setup(
    p: c::Policy,
) -> (
    l::Pool,
    l::Lease,
    c::Session,
    c::Gate,
    AccountSnapshot,
    Negotiated,
    l::AccessReview,
) {
    let f = fixture();
    let s = session(&f);
    let mut pool = pool();
    let st = start(&mut pool, 1, "compact", &f);
    let lease = ready(&mut pool, 2, &st, &f);
    let mut gate = c::Gate::new(s.clone(), caps(&s), p, 2).unwrap();
    gate.observe(2, ctx(&s, 1, 10, 2, 80_000)).unwrap();
    (pool, lease, s, gate, f.2, f.3, f.1)
}
fn review(g: &c::Gate, now: u64, l: &c::Live, trigger: c::Trigger) -> c::Review {
    c::Review {
        plan: g.plan(now, l, trigger).unwrap(),
        evidence: ev("dispatch-review"),
        expires_ms: 15,
        confirmed: true,
    }
}
fn changed(l: &c::Live, revision: Option<u8>, now: u64) -> c::Live {
    let mut next = l.clone();
    next.context_revision = revision.map(|r| [r; 32]);
    next.observed_ms = now;
    next.evidence = ev(&format!("live-{now}"));
    next
}
fn completion(t: &c::Ticket, s: &c::Session, applied: c::Applied) -> c::Completion {
    c::Completion {
        ticket: t.clone(),
        sequence: 2,
        evidence: ev("terminal"),
        terminal: c::Terminal::Completed,
        after: Some(ctx(s, 2, 11, 5, 40_000)),
        applied,
        accounting: None,
        operation_idle: true,
        effects_resolved: true,
    }
}
#[test]
fn absolute_and_percent_use_effective_input_not_total_or_quota() {
    let f = fixture();
    let s = session(&f);
    let c = ctx(&s, 1, 10, 2, 80_000);
    assert_eq!(host_auto().input_limit(&c), Ok(Some(89_760)));
    assert_eq!(host_auto().threshold(&c), Ok(Some(67_320)));
    let p = policy(c::Mode::Automatic {
        threshold: c::Threshold::Absolute(400_000),
        owner: c::Owner::Native,
    });
    assert_eq!(p.threshold(&c), Err(c::Error::Limit));
    let mut unknown = c.clone();
    unknown.configured = Observation::Unknown;
    assert_eq!(p.threshold(&unknown), Ok(None));
}
#[test]
fn exact_policy_precedence_and_no_account_inheritance() {
    let f = fixture();
    let s = f.0.binding().selection();
    let mut rule = c::Rule {
        account: s.account.clone(),
        model: s.model.clone(),
        scope: s.scope.clone(),
        layer: c::Layer::AccountModel,
        policy: host_auto(),
    };
    let mut chat = rule.clone();
    chat.layer = c::Layer::Chat;
    chat.policy = policy(c::Mode::Manual);
    assert_eq!(
        c::resolve(native(), &[rule.clone(), chat.clone()], &f.0),
        Ok((chat.policy, Some(c::Layer::Chat)))
    );
    assert_eq!(
        c::resolve(native(), &[chat.clone(), chat], &f.0),
        Err(c::Error::Invalid)
    );
    rule.account.account = AccountId::parse("different").unwrap();
    assert_eq!(c::resolve(native(), &[rule], &f.0), Ok((native(), None)));
}
#[test]
fn native_owner_never_gets_host_auto_compact() {
    let (_pool, lease, s, g, _, _, _) = setup(native());
    let l = live(&s, &lease, c::Applied::NativeDefault);
    assert_eq!(
        g.plan(3, &l, c::Trigger::BeforeTurn).unwrap().reason,
        c::Reason::NativeOwns
    );
    assert_eq!(
        g.plan(3, &l, c::Trigger::Manual).unwrap().action,
        Some(c::Action::Compact)
    );
}
#[test]
fn host_owner_requires_verified_disable_and_reported_occupancy() {
    let (_pool, lease, s, mut g, _, _, _) = setup(host_auto());
    let l = live(&s, &lease, c::Applied::NativeDefault);
    assert_eq!(
        g.plan(3, &l, c::Trigger::BeforeTurn).unwrap().reason,
        c::Reason::SettingsRequired
    );
    assert_eq!(
        g.plan(3, &l, c::Trigger::Settings).unwrap().action,
        Some(c::Action::Configure(c::Settings::DisableAuto))
    );
    let l = live(&s, &lease, c::Applied::Disabled);
    let mut sample = ctx(&s, 2, 11, 3, 80_000);
    sample.occupied = Observation::Estimated {
        value: 80_000,
        method: ev("estimate"),
    };
    g.observe(3, sample).unwrap();
    assert_eq!(
        g.plan(3, &l, c::Trigger::BeforeTurn).unwrap().reason,
        c::Reason::Unknown
    );
    g.observe(4, ctx(&s, 3, 12, 4, 50_000)).unwrap();
    assert_eq!(
        g.plan(4, &changed(&l, Some(12), 4), c::Trigger::BeforeTurn)
            .unwrap()
            .reason,
        c::Reason::BelowThreshold
    );
    g.observe(5, ctx(&s, 4, 13, 5, 80_000)).unwrap();
    assert_eq!(
        g.plan(5, &changed(&l, Some(13), 5), c::Trigger::BeforeTurn)
            .unwrap()
            .action,
        Some(c::Action::Compact)
    );
}
#[test]
fn native_window_is_not_exact_trigger_and_deferred_config_is_not_dispatched() {
    let (pool, lease, s, _, _, _, _) = setup(native());
    let _ = pool;
    let p = policy(c::Mode::Automatic {
        threshold: c::Threshold::Absolute(70_000),
        owner: c::Owner::Native,
    });
    let mut cap = caps(&s);
    cap.timing = c::ApplyTiming::ResumeRequired;
    let mut g = c::Gate::new(s.clone(), cap, p, 2).unwrap();
    g.observe(2, ctx(&s, 1, 10, 2, 80_000)).unwrap();
    let l = live(&s, &lease, c::Applied::Window(70_000));
    let plan = g.plan(3, &l, c::Trigger::Settings).unwrap();
    assert_eq!(plan.action, None);
    assert_eq!(
        plan.reason,
        c::Reason::Deferred(c::ApplyTiming::ResumeRequired)
    );
}
#[test]
fn unsupported_capability_and_busy_state_fail_closed() {
    let (_pool, lease, s, _, _, _, _) = setup(native());
    let mut cap = caps(&s);
    cap.manual = Support::Unknown;
    let g = c::Gate::new(s.clone(), cap, native(), 2).unwrap();
    let mut l = live(&s, &lease, c::Applied::NativeDefault);
    assert_eq!(
        g.plan(3, &l, c::Trigger::Manual).unwrap().reason,
        c::Reason::Unsupported
    );
    l.no_pending_effects = false;
    assert_eq!(
        g.plan(3, &l, c::Trigger::Manual).unwrap().reason,
        c::Reason::Busy
    );
}
#[test]
fn ack_not_terminal_and_claim_prevents_generic_finish_or_second_gate() {
    let (mut pool, lease, s, mut g, a, n, access) = setup(native());
    let l = live(&s, &lease, c::Applied::NativeDefault);
    let reviewed = review(&g, 3, &l, c::Trigger::Manual);
    let t = g.dispatch(3, &mut pool, &l, &a, &n, reviewed).unwrap();
    assert_eq!(pool.maintenance_claimed(&lease), Ok(true));
    let mut other = c::Gate::new(s.clone(), caps(&s), native(), 3).unwrap();
    let r = review(&other, 3, &l, c::Trigger::Manual);
    assert_eq!(
        other.dispatch(3, &mut pool, &l, &a, &n, r),
        Err(c::Error::Pool(l::Error::State))
    );
    g.acknowledge(4, &mut pool, &l, &a, &n, &t, 1, ev("ack"))
        .unwrap();
    assert_eq!(g.phase(), c::Phase::Acknowledged);
    assert!(g.history().is_empty());
    assert_eq!(
        pool.finish(
            4,
            &lease,
            l::Outcome::Completed,
            Some(obs(lease.worker, 2, &access))
        ),
        Err(l::Error::State)
    );
    let e = g
        .complete(
            5,
            &mut pool,
            &changed(&l, Some(11), 5),
            &a,
            &n,
            completion(&t, &s, l.applied),
            obs(lease.worker, 2, &access),
        )
        .unwrap();
    assert_eq!(e.outcome, c::Outcome::Completed);
    assert_eq!((e.before, e.after), (Some(80_000), Some(40_000)));
    assert_eq!(g.phase(), c::Phase::Idle);
    assert_eq!(pool.views()[0].phase, l::Phase::Idle);
}
#[test]
fn configuration_mismatch_is_visible_not_silently_clamped() {
    let (mut pool, lease, s, mut g, a, n, access) = setup(policy(c::Mode::Automatic {
        threshold: c::Threshold::Absolute(70_000),
        owner: c::Owner::Native,
    }));
    let mut l = live(&s, &lease, c::Applied::NativeDefault);
    let reviewed = review(&g, 3, &l, c::Trigger::Settings);
    let t = g.dispatch(3, &mut pool, &l, &a, &n, reviewed).unwrap();
    l = changed(&l, Some(11), 5);
    l.applied = c::Applied::Window(70_000);
    let e = g
        .complete(
            5,
            &mut pool,
            &changed(&l, Some(11), 5),
            &a,
            &n,
            completion(&t, &s, l.applied),
            obs(lease.worker, 2, &access),
        )
        .unwrap();
    assert_eq!(e.outcome, c::Outcome::AppliedDifferent);
    assert_eq!(e.applied, c::Applied::Window(70_000));
    assert_eq!(
        g.plan(6, &l, c::Trigger::BeforeTurn).unwrap().reason,
        c::Reason::ReviewRequired
    );
}
#[test]
fn no_reduction_or_missing_after_count_requires_review() {
    for unknown in [false, true] {
        let (mut pool, lease, s, mut g, a, n, access) = setup(host_auto());
        let l = live(&s, &lease, c::Applied::Disabled);
        let reviewed = review(&g, 3, &l, c::Trigger::BeforeTurn);
        let t = g.dispatch(3, &mut pool, &l, &a, &n, reviewed).unwrap();
        let mut r = completion(&t, &s, l.applied);
        if unknown {
            r.after = None;
        } else {
            r.after.as_mut().unwrap().occupied = reported(80_000);
        }
        let e = g
            .complete(
                5,
                &mut pool,
                &changed(&l, if unknown { None } else { Some(11) }, 5),
                &a,
                &n,
                r,
                obs(lease.worker, 2, &access),
            )
            .unwrap();
        assert_eq!(
            e.outcome,
            if unknown {
                c::Outcome::CompletedUnmeasured
            } else {
                c::Outcome::NoReduction
            }
        );
        assert_eq!(
            g.plan(6, &l, c::Trigger::BeforeTurn).unwrap().reason,
            c::Reason::ReviewRequired
        );
    }
}
#[test]
fn foreign_session_and_rebuilt_gate_cannot_reuse_review() {
    let (mut pool, lease, s, mut g, a, n, _) = setup(native());
    let l = live(&s, &lease, c::Applied::NativeDefault);
    let r = review(&g, 3, &l, c::Trigger::Manual);
    let mut other = c::Gate::new(s.clone(), caps(&s), native(), 3).unwrap();
    assert_eq!(
        other.dispatch(3, &mut pool, &l, &a, &n, r.clone()),
        Err(c::Error::Stale)
    );
    let mut wrong = l.clone();
    wrong.session.native_session = [99; 32];
    assert_eq!(
        g.dispatch(3, &mut pool, &wrong, &a, &n, r),
        Err(c::Error::Scope)
    );
    assert_eq!(pool.maintenance_claimed(&lease), Ok(false));
}
#[test]
fn timeout_is_unknown_until_lifecycle_reconciliation_and_never_success() {
    let (mut pool, lease, s, mut g, a, n, access) = setup(native());
    let l = live(&s, &lease, c::Applied::NativeDefault);
    let reviewed = review(&g, 3, &l, c::Trigger::Manual);
    let t = g.dispatch(3, &mut pool, &l, &a, &n, reviewed).unwrap();
    g.advance(15, &mut pool).unwrap();
    assert_eq!(g.phase(), c::Phase::Unknown);
    assert_eq!(pool.views()[0].phase, l::Phase::Quarantined);
    assert_eq!(
        g.complete(
            15,
            &mut pool,
            &l,
            &a,
            &n,
            completion(&t, &s, l.applied),
            obs(lease.worker, 2, &access)
        ),
        Err(c::Error::Stale)
    );
    assert_eq!(
        g.reconcile(15, &pool, &t, ev("reconciled"), true, true),
        Err(c::Error::State)
    );
    pool.stop(15, lease.worker).unwrap();
    release(&mut pool, 16, lease.worker);
    pool.reconcile(
        l::Reconcile {
            worker: lease.worker,
            run: lease.run.clone(),
            evidence: ev("pool-rec"),
            effects_resolved: true,
        },
        true,
    )
    .unwrap();
    g.reconcile(16, &pool, &t, ev("reconciled"), true, true)
        .unwrap();
    assert_eq!(g.history()[0].outcome, c::Outcome::Reconciled);
    assert_eq!(g.phase(), c::Phase::Idle);
    assert!(g.context().is_none());
}
#[test]
fn revocation_and_invalid_terminal_receipts_quarantine() {
    let (mut pool, lease, s, mut g, a, n, access) = setup(native());
    let l = live(&s, &lease, c::Applied::NativeDefault);
    let reviewed = review(&g, 3, &l, c::Trigger::Manual);
    let t = g.dispatch(3, &mut pool, &l, &a, &n, reviewed).unwrap();
    let mut r = completion(&t, &s, l.applied);
    r.effects_resolved = false;
    assert_eq!(
        g.complete(5, &mut pool, &l, &a, &n, r, obs(lease.worker, 2, &access)),
        Err(c::Error::Evidence)
    );
    assert_eq!(g.phase(), c::Phase::Unknown);
    assert_eq!(pool.views()[0].phase, l::Phase::Quarantined);
    let (mut pool, lease, s, mut g, mut a, n, _) = setup(native());
    let l = live(&s, &lease, c::Applied::NativeDefault);
    let reviewed = review(&g, 3, &l, c::Trigger::Manual);
    let t = g.dispatch(3, &mut pool, &l, &a, &n, reviewed).unwrap();
    a.state = AccountState::Revoked;
    assert!(
        g.acknowledge(4, &mut pool, &l, &a, &n, &t, 1, ev("ack"))
            .is_err()
    );
    assert_eq!(g.phase(), c::Phase::Unknown);
}
#[test]
fn cooldown_attempt_and_explicit_reset_preserve_original_revision() {
    let (mut pool, lease, s, mut g, a, n, access) = setup(host_auto());
    let l = live(&s, &lease, c::Applied::Disabled);
    let reviewed = review(&g, 3, &l, c::Trigger::BeforeTurn);
    let t = g.dispatch(3, &mut pool, &l, &a, &n, reviewed).unwrap();
    let mut r = completion(&t, &s, l.applied);
    r.after.as_mut().unwrap().occupied = reported(80_000);
    g.complete(
        5,
        &mut pool,
        &changed(&l, Some(11), 5),
        &a,
        &n,
        r,
        obs(lease.worker, 2, &access),
    )
    .unwrap();
    assert_eq!(g.reset(5, false, ev("reset")), Err(c::Error::Denied));
    g.observe(6, ctx(&s, 3, 10, 6, 80_000)).unwrap();
    assert_eq!(g.reset(6, true, ev("reset")), Err(c::Error::Stale));
    g.observe(7, ctx(&s, 4, 12, 7, 80_000)).unwrap();
    g.reset(7, true, ev("reset")).unwrap();
    assert_eq!(
        g.plan(7, &changed(&l, Some(12), 7), c::Trigger::BeforeTurn)
            .unwrap()
            .reason,
        c::Reason::Ready
    );
}

#[test]
fn old_context_and_changed_live_evidence_cannot_trigger_or_reuse_review() {
    let (mut pool, lease, s, mut g, a, n, _) = setup(host_auto());
    let l = live(&s, &lease, c::Applied::Disabled);
    let stale = changed(&l, Some(12), 3);
    assert_eq!(
        g.plan(3, &stale, c::Trigger::BeforeTurn).unwrap().reason,
        c::Reason::Unknown
    );
    let r = review(&g, 3, &l, c::Trigger::BeforeTurn);
    let fresh = changed(&l, Some(10), 3);
    assert_eq!(
        g.dispatch(3, &mut pool, &fresh, &a, &n, r),
        Err(c::Error::Stale)
    );
    assert_eq!(pool.maintenance_claimed(&lease), Ok(false));
}
#[test]
fn settings_are_never_an_implicit_compaction_or_auto_effect() {
    let (mut pool, lease, s, mut g, a, n, access) = setup(host_auto());
    let mut l = live(&s, &lease, c::Applied::NativeDefault);
    for trigger in [c::Trigger::Manual, c::Trigger::BeforeTurn] {
        let p = g.plan(3, &l, trigger).unwrap();
        assert_eq!(p.reason, c::Reason::SettingsRequired);
        assert_eq!(p.action, None);
    }
    let r = review(&g, 3, &l, c::Trigger::Settings);
    let t = g.dispatch(3, &mut pool, &l, &a, &n, r).unwrap();
    l = changed(&l, Some(11), 5);
    l.applied = c::Applied::Disabled;
    let e = g
        .complete(
            5,
            &mut pool,
            &l,
            &a,
            &n,
            completion(&t, &s, l.applied),
            obs(lease.worker, 2, &access),
        )
        .unwrap();
    assert_eq!(e.outcome, c::Outcome::Configured);
    assert_eq!(
        g.plan(5, &l, c::Trigger::Settings).unwrap().reason,
        c::Reason::AlreadyConfigured
    );
}
#[test]
fn completion_context_must_match_native_revision_and_not_predate_dispatch() {
    for wrong_time in [false, true] {
        let (mut pool, lease, s, mut g, a, n, access) = setup(native());
        let l = live(&s, &lease, c::Applied::NativeDefault);
        let reviewed = review(&g, 3, &l, c::Trigger::Manual);
        let t = g.dispatch(3, &mut pool, &l, &a, &n, reviewed).unwrap();
        let mut r = completion(&t, &s, l.applied);
        let after = changed(&l, Some(if wrong_time { 11 } else { 99 }), 5);
        if wrong_time {
            r.after.as_mut().unwrap().observed_ms = 2;
        }
        assert_eq!(
            g.complete(
                5,
                &mut pool,
                &after,
                &a,
                &n,
                r,
                obs(lease.worker, 2, &access)
            ),
            Err(c::Error::Evidence)
        );
        assert_eq!(g.phase(), c::Phase::Unknown);
    }
}
