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
#[test]
fn no_idle_workers_until_explicit_admission_and_zero_api_budget() {
    let mut p = pool();
    assert!(p.views().is_empty());
    assert_eq!(p.expire_idle(0), Ok(None));
    for billing in [Billing::Api, Billing::Unknown] {
        let f = inputs("a", "chat", "thread", billing, 4, 5);
        assert_eq!(
            p.admit(1, run("r"), f.0, f.1, &f.2, &f.3, true),
            Err(l::Error::Budget)
        );
    }
    let f = fixture();
    assert_eq!(
        p.admit(1, run("r"), f.0, f.1, &f.2, &f.3, false),
        Err(l::Error::Denied)
    );
    assert!(p.views().is_empty());
}
#[test]
fn distribution_review_and_surface_are_required() {
    let mut p = pool();
    let mut f = fixture();
    f.1.distribution_authorized = false;
    assert_eq!(
        p.admit(1, run("r"), f.0.clone(), f.1.clone(), &f.2, &f.3, true),
        Err(l::Error::Denied)
    );
    f.1.distribution_authorized = true;
    f.1.surface = l::Surface::ClaudeSdk;
    assert_eq!(
        p.admit(1, run("r"), f.0, f.1, &f.2, &f.3, true),
        Err(l::Error::Denied)
    );
}
#[test]
fn warm_reuse_exact_thread_and_idle_ttl() {
    let mut p = pool();
    let f = fixture();
    let s = start(&mut p, 1, "r1", &f);
    let lease = ready(&mut p, 2, &s, &f);
    p.finish(
        3,
        &lease,
        l::Outcome::Completed,
        Some(obs(s.worker, 2, &f.1)),
    )
    .unwrap();
    let l::Admission::Reuse(next) = p
        .admit(4, run("r2"), f.0.clone(), f.1.clone(), &f.2, &f.3, true)
        .unwrap()
    else {
        panic!("expected reuse")
    };
    assert_eq!(next.worker, s.worker);
    assert_eq!(p.views().len(), 1);
    assert_eq!(
        p.finish(
            4,
            &lease,
            l::Outcome::Completed,
            Some(obs(s.worker, 3, &f.1))
        ),
        Err(l::Error::Stale)
    );
    p.finish(
        5,
        &next,
        l::Outcome::Completed,
        Some(obs(s.worker, 3, &f.1)),
    )
    .unwrap();
    assert_eq!(p.expire_idle(9), Ok(None));
    assert_eq!(p.expire_idle(10).unwrap().unwrap().worker, s.worker);
    assert_eq!(p.views()[0].phase, l::Phase::Stopping);
    release(&mut p, 11, s.worker);
    assert!(p.views().is_empty());
    assert_eq!(p.retired().count(), 0);
}
#[test]
fn accounts_cannot_share_profile_or_native_identity() {
    let mut p = pool();
    let f = fixture();
    start(&mut p, 1, "r1", &f);
    for (profile, identity) in [(4, 6), (7, 5)] {
        let g = inputs(
            "b",
            "other",
            "other-thread",
            Billing::Subscription,
            profile,
            identity,
        );
        assert_eq!(
            p.admit(2, run("r2"), g.0, g.1, &g.2, &g.3, true),
            Err(l::Error::Isolation)
        );
    }
    let g = inputs("b", "other", "other-thread", Billing::Subscription, 7, 6);
    start(&mut p, 2, "r2", &g);
    assert_eq!(p.views().len(), 2);
}
#[test]
fn same_account_cannot_change_profile_and_active_thread_cannot_switch() {
    let mut p = pool();
    let f = fixture();
    start(&mut p, 1, "r1", &f);
    let g = inputs("a", "other", "other-thread", Billing::Subscription, 7, 5);
    assert_eq!(
        p.admit(2, run("r2"), g.0, g.1, &g.2, &g.3, true),
        Err(l::Error::Isolation)
    );
    let g = inputs("b", "chat", "thread", Billing::Subscription, 7, 6);
    assert_eq!(
        p.admit(2, run("r2"), g.0, g.1, &g.2, &g.3, true),
        Err(l::Error::Stale)
    );
    assert_eq!(
        p.admit(2, run("r2"), f.0, f.1, &f.2, &f.3, true),
        Err(l::Error::State)
    );
}
#[test]
fn ready_rechecks_identity_and_account_before_run() {
    let mut p = pool();
    let f = fixture();
    let s = start(&mut p, 1, "r1", &f);
    let mut wrong = obs(s.worker, 1, &f.1);
    wrong.native_identity = [8; 32];
    assert_eq!(p.ready(2, &s, wrong, &f.2, &f.3), Err(l::Error::Evidence));
    assert_eq!(
        p.views()[0].uncertainty,
        Some(l::Uncertain::IdentityMismatch)
    );
    let mut p = pool();
    let mut f = fixture();
    let s = start(&mut p, 1, "r1", &f);
    f.2.state = AccountState::Revoked;
    assert_eq!(
        p.ready(2, &s, obs(s.worker, 1, &f.1), &f.2, &f.3),
        Err(l::Error::Denied)
    );
    assert_eq!(p.views()[0].uncertainty, Some(l::Uncertain::Revoked));
}
#[test]
fn active_revalidation_revokes_on_policy_or_account_drift() {
    let mut p = pool();
    let f = fixture();
    let s = start(&mut p, 1, "r1", &f);
    let lease = ready(&mut p, 2, &s, &f);
    assert_eq!(
        p.revalidate(3, &lease, &f.2, &f.3, f.1.policy_revision),
        Ok(())
    );
    assert_eq!(
        p.revalidate(4, &lease, &f.2, &f.3, [8; 32]),
        Err(l::Error::Denied)
    );
    assert_eq!(p.views()[0].phase, l::Phase::Quarantined);
    assert!(p.views()[0].requires_reconciliation);
}
#[test]
fn cancellation_and_exit_require_separate_physical_evidence() {
    let mut p = pool();
    let f = fixture();
    let s = start(&mut p, 1, "r1", &f);
    let lease = ready(&mut p, 2, &s, &f);
    let stop = p.cancel(3, &lease).unwrap();
    assert_eq!(stop.worker, s.worker);
    assert_eq!(
        p.finish(
            4,
            &lease,
            l::Outcome::CancelledClean,
            Some(obs(s.worker, 2, &f.1))
        ),
        Err(l::Error::Stale)
    );
    assert_eq!(
        p.exit(
            4,
            l::Exit {
                worker: s.worker,
                resources_released: false,
                evidence: ev("exit")
            }
        ),
        Err(l::Error::Evidence)
    );
    release(&mut p, 5, s.worker);
    assert!(p.views().is_empty());
    assert_eq!(p.retired().count(), 1);
    assert_eq!(
        p.admit(6, run("r2"), f.0.clone(), f.1.clone(), &f.2, &f.3, true),
        Err(l::Error::State)
    );
    let rec = l::Reconcile {
        worker: s.worker,
        run: run("r1"),
        evidence: ev("reviewed"),
        effects_resolved: true,
    };
    assert_eq!(p.reconcile(rec.clone(), false), Err(l::Error::Denied));
    p.reconcile(rec, true).unwrap();
    let next = start(&mut p, 6, "r2", &f);
    assert_ne!(next.worker, s.worker);
    assert_eq!(
        p.admit(7, run("r1"), f.0, f.1, &f.2, &f.3, true),
        Err(l::Error::Stale)
    );
}
#[test]
fn timeout_and_disconnect_preserve_unknown_run() {
    let mut p = pool();
    let f = fixture();
    let s = start(&mut p, 1, "r1", &f);
    p.advance(s.deadline_ms).unwrap();
    assert_eq!(p.views()[0].uncertainty, Some(l::Uncertain::StartupExpired));
    assert!(p.ready(11, &s, obs(s.worker, 1, &f.1), &f.2, &f.3).is_err());
    let stop = p.stop(12, s.worker).unwrap();
    p.advance(stop.deadline_ms).unwrap();
    assert_eq!(p.views()[0].uncertainty, Some(l::Uncertain::StopExpired));
    release(&mut p, 18, s.worker);
    assert_eq!(p.retired().count(), 1);
    let mut p = pool();
    let s = start(&mut p, 1, "r1", &f);
    let _lease = ready(&mut p, 2, &s, &f);
    p.disconnect(3, s.worker).unwrap();
    assert_eq!(p.views()[0].uncertainty, Some(l::Uncertain::Disconnected));
}
#[test]
fn revoke_targets_exact_account_without_rerouting() {
    let mut p = pool();
    let f = fixture();
    let s = start(&mut p, 1, "r1", &f);
    let g = inputs("b", "other", "other-thread", Billing::Subscription, 7, 6);
    let t = start(&mut p, 2, "r2", &g);
    assert_eq!(p.revoke(3, &f.2.key).unwrap(), vec![s.worker]);
    assert_eq!(p.views()[0].phase, l::Phase::Quarantined);
    assert_eq!(p.views()[1].worker, t.worker);
    assert_eq!(p.views()[1].phase, l::Phase::Starting);
}
#[test]
fn stale_observation_and_foreign_epoch_never_complete() {
    let mut p = pool();
    let f = fixture();
    let s = start(&mut p, 1, "r1", &f);
    let lease = ready(&mut p, 2, &s, &f);
    assert_eq!(
        p.finish(
            3,
            &lease,
            l::Outcome::Completed,
            Some(obs(s.worker, 1, &f.1))
        ),
        Err(l::Error::Evidence)
    );
    let mut foreign = s.worker;
    foreign.epoch = [9; 32];
    assert_eq!(
        p.exit(
            4,
            l::Exit {
                worker: foreign,
                resources_released: true,
                evidence: ev("exit")
            }
        ),
        Err(l::Error::Stale)
    );
    assert_eq!(p.advance(2), Err(l::Error::Clock));
}
#[test]
fn expired_review_and_worker_limit_are_fail_closed() {
    let mut p = l::Pool::new(
        EPOCH,
        l::Limits {
            workers: 1,
            ..limits()
        },
        0,
    )
    .unwrap();
    let f = fixture();
    start(&mut p, 1, "r1", &f);
    let g = inputs("b", "other", "other-thread", Billing::Subscription, 7, 6);
    assert_eq!(
        p.admit(2, run("r2"), g.0.clone(), g.1.clone(), &g.2, &g.3, true),
        Err(l::Error::Limit)
    );
    assert_eq!(
        p.admit(100, run("r2"), g.0, g.1, &g.2, &g.3, true),
        Err(l::Error::Stale)
    );
}

#[test]
fn clean_exit_does_not_forget_profile_or_thread_identity() {
    let mut p = pool();
    let f = fixture();
    let s = start(&mut p, 1, "r1", &f);
    let lease = ready(&mut p, 2, &s, &f);
    p.finish(
        3,
        &lease,
        l::Outcome::Completed,
        Some(obs(s.worker, 2, &f.1)),
    )
    .unwrap();
    p.stop(4, s.worker).unwrap();
    release(&mut p, 5, s.worker);
    let g = inputs("b", "other", "other-thread", Billing::Subscription, 4, 6);
    assert_eq!(
        p.admit(6, run("r2"), g.0, g.1, &g.2, &g.3, true),
        Err(l::Error::Isolation)
    );
    let g = inputs("b", "chat", "thread", Billing::Subscription, 7, 6);
    assert_eq!(
        p.admit(6, run("r2"), g.0, g.1, &g.2, &g.3, true),
        Err(l::Error::Stale)
    );
    start(&mut p, 6, "r2", &f);
}
#[test]
fn revocation_latches_even_without_live_workers() {
    let mut p = pool();
    let f = fixture();
    assert!(p.revoke(1, &f.2.key).unwrap().is_empty());
    assert_eq!(
        p.admit(2, run("r1"), f.0, f.1, &f.2, &f.3, true),
        Err(l::Error::Denied)
    );
    let g = inputs("b", "other", "other-thread", Billing::Subscription, 7, 6);
    start(&mut p, 3, "r2", &g);
}
#[test]
fn binding_expiry_caps_start_and_run_deadlines() {
    let mut p = pool();
    let mut f = fixture();
    f.2.valid_until_ms = 8;
    let b = Binding::admit(f.1.binding.selection().clone(), &f.2, &f.3, 0).unwrap();
    f.0 = ThreadBinding::new(f.0.id().clone(), b.clone(), ThreadOrigin::New).unwrap();
    f.1.binding = b;
    let s = start(&mut p, 1, "r1", &f);
    assert_eq!(s.deadline_ms, 8);
    let lease = ready(&mut p, 2, &s, &f);
    assert_eq!(lease.deadline_ms, 8);
    p.advance(8).unwrap();
    assert_eq!(p.views()[0].uncertainty, Some(l::Uncertain::RunExpired));
}
