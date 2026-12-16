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
            resume: Support::Supported,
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

use l::sessions as s;
fn segment(f: &(ThreadBinding, l::AccessReview, AccountSnapshot, Negotiated)) -> s::Segment {
    s::Segment {
        thread: f.0.clone(),
        workspace_revision: [9; 32],
        policy_revision: f.1.policy_revision,
        history: [10; 32],
        generation: 1,
    }
}
fn book(
    p: &mut l::Pool,
    f: &(ThreadBinding, l::AccessReview, AccountSnapshot, Negotiated),
) -> (s::Book, s::Segment) {
    let mut b = s::Book::new(EPOCH, 0).unwrap();
    let s = segment(f);
    b.register(p, 0, s.clone(), ev("register"), true).unwrap();
    (b, s)
}
fn target(
    f: &(ThreadBinding, l::AccessReview, AccountSnapshot, Negotiated),
    source: &s::Segment,
    generation: u64,
) -> s::Segment {
    let mut s = segment(f);
    s.generation = generation;
    s.history = [11; 32];
    s.thread = ThreadBinding::new(
        f.0.id().clone(),
        f.1.binding.clone(),
        ThreadOrigin::Handoff {
            previous: source.thread.id().clone(),
            review: ev("handoff"),
        },
    )
    .unwrap();
    s
}
fn handoff(source: &s::Segment, target: &s::Segment, kind: s::Kind) -> s::Handoff {
    s::Handoff {
        source: source.clone(),
        target: target.clone(),
        kind,
        selected: vec![],
        evidence: ev("handoff"),
        expires_ms: 30,
        confirmed: true,
        cloud_transfer_confirmed: false,
        cross_project_confirmed: false,
    }
}
fn fragment(s: &s::Segment) -> s::ContextRef {
    s::ContextRef {
        source: s.thread.id().clone(),
        history: s.history,
        digest: [12; 32],
        bytes: 20,
        evidence: ev("fragment"),
        redacted: true,
    }
}
#[test]
fn historical_tabs_do_not_launch_or_cancel_workers() {
    let f = fixture();
    let mut p = pool();
    let (mut b, s) = book(&mut p, &f);
    b.visible(&f.2.scope, true).unwrap();
    assert!(p.views().is_empty());
    let l::Admission::Start(st) = b
        .admit(&mut p, 1, &s, run("r"), f.1.clone(), &f.2, &f.3, None, true)
        .unwrap()
    else {
        panic!("start")
    };
    b.visible(&f.2.scope, false).unwrap();
    assert_eq!(p.views()[0].worker, st.worker);
}
#[test]
fn physical_profile_and_chat_are_exclusive_until_exit() {
    let f = fixture();
    let mut p = pool();
    let st = start(&mut p, 1, "r1", &f);
    let lease = ready(&mut p, 2, &st, &f);
    let g = inputs("a", "other", "other-thread", Billing::Subscription, 4, 5);
    assert_eq!(
        p.admit(2, run("r2"), g.0.clone(), g.1.clone(), &g.2, &g.3, true),
        Err(l::Error::State)
    );
    let h = inputs("b", "chat", "new-thread", Billing::Subscription, 7, 8);
    assert_eq!(
        p.admit(2, run("r2"), h.0, h.1, &h.2, &h.3, true),
        Err(l::Error::State)
    );
    p.finish(
        3,
        &lease,
        l::Outcome::Completed,
        Some(obs(st.worker, 2, &f.1)),
    )
    .unwrap();
    p.stop(4, st.worker).unwrap();
    release(&mut p, 5, st.worker);
    start(&mut p, 6, "r2", &g);
}
#[test]
fn uncertain_profile_prevents_other_chat_until_reconciliation() {
    let f = fixture();
    let mut p = pool();
    let st = start(&mut p, 1, "r1", &f);
    ready(&mut p, 2, &st, &f);
    p.disconnect(3, st.worker).unwrap();
    release(&mut p, 4, st.worker);
    let g = inputs("a", "other", "other-thread", Billing::Subscription, 4, 5);
    assert_eq!(
        p.admit(5, run("r2"), g.0.clone(), g.1.clone(), &g.2, &g.3, true),
        Err(l::Error::State)
    );
    p.reconcile(
        l::Reconcile {
            worker: st.worker,
            run: run("r1"),
            evidence: ev("reconciled"),
            effects_resolved: true,
        },
        true,
    )
    .unwrap();
    start(&mut p, 6, "r2", &g);
}
#[test]
fn switching_is_new_segment_and_requires_selected_cloud_context_review() {
    let f = fixture();
    let mut p = pool();
    let (mut b, src) = book(&mut p, &f);
    let g = inputs("b", "chat", "target", Billing::Subscription, 7, 8);
    let dst = target(&g, &src, 2);
    let mut h = handoff(&src, &dst, s::Kind::Switch);
    h.selected = vec![fragment(&src)];
    assert_eq!(b.handoff(&mut p, 1, h.clone()), Err(l::Error::Denied));
    h.cloud_transfer_confirmed = true;
    let transfer = b.handoff(&mut p, 1, h).unwrap().unwrap();
    assert!(b.view(&g.2.scope).unwrap().awaiting_context);
    assert_eq!(
        b.admit(
            &mut p,
            2,
            &dst,
            run("new"),
            g.1.clone(),
            &g.2,
            &g.3,
            None,
            true
        ),
        Err(l::Error::Stale)
    );
    let mut receipt = s::Imported {
        transfer,
        materialized_history: [99; 32],
        evidence: ev("imported"),
        exact_fragments_verified: true,
    };
    assert_eq!(
        b.imported(&mut p, 2, receipt.clone()),
        Err(l::Error::Evidence)
    );
    receipt.materialized_history = dst.history;
    b.imported(&mut p, 2, receipt).unwrap();
    assert!(!b.view(&g.2.scope).unwrap().awaiting_context);
    assert!(
        b.admit(
            &mut p,
            3,
            &src,
            run("old"),
            f.1.clone(),
            &f.2,
            &f.3,
            None,
            true
        )
        .is_err()
    );
    assert!(
        b.admit(
            &mut p,
            3,
            &dst,
            run("new"),
            g.1.clone(),
            &g.2,
            &g.3,
            None,
            true
        )
        .is_ok()
    );
}
#[test]
fn switch_requires_physical_quiescence() {
    let f = fixture();
    let mut p = pool();
    let (mut b, src) = book(&mut p, &f);
    let st = start(&mut p, 1, "r", &f);
    let lease = ready(&mut p, 2, &st, &f);
    let g = inputs("b", "chat", "target", Billing::Subscription, 7, 8);
    let dst = target(&g, &src, 2);
    assert_eq!(
        b.handoff(&mut p, 3, handoff(&src, &dst, s::Kind::Switch)),
        Err(l::Error::State)
    );
    p.finish(
        3,
        &lease,
        l::Outcome::Completed,
        Some(obs(st.worker, 2, &f.1)),
    )
    .unwrap();
    p.stop(4, st.worker).unwrap();
    release(&mut p, 5, st.worker);
    assert_eq!(
        b.handoff(&mut p, 6, handoff(&src, &dst, s::Kind::Switch)),
        Ok(None)
    );
}
#[test]
fn expired_transfer_needs_explicit_discard_and_new_checkpoint() {
    let f = fixture();
    let mut p = pool();
    let (mut b, src) = book(&mut p, &f);
    let g = inputs("b", "chat", "target", Billing::Subscription, 7, 8);
    let dst = target(&g, &src, 2);
    let mut h = handoff(&src, &dst, s::Kind::Switch);
    h.selected = vec![fragment(&src)];
    h.cloud_transfer_confirmed = true;
    let transfer = b.handoff(&mut p, 1, h).unwrap().unwrap();
    assert_eq!(
        b.imported(
            &mut p,
            30,
            s::Imported {
                transfer,
                materialized_history: dst.history,
                evidence: ev("imported"),
                exact_fragments_verified: true
            }
        ),
        Err(l::Error::Stale)
    );
    let updated = b
        .discard_transfer(&mut p, 31, &dst, [15; 32], ev("discard"), true)
        .unwrap();
    assert_eq!(updated.history, [15; 32]);
    assert!(!b.view(&g.2.scope).unwrap().awaiting_context);
}
#[test]
fn native_resume_binds_verified_profile_identity_history_and_ownership() {
    let f = fixture();
    let mut p = pool();
    let (mut b, s) = book(&mut p, &f);
    let l::Admission::Start(st) = b
        .admit(
            &mut p,
            1,
            &s,
            run("r1"),
            f.1.clone(),
            &f.2,
            &f.3,
            None,
            true,
        )
        .unwrap()
    else {
        panic!("start")
    };
    let lease = ready(&mut p, 2, &st, &f);
    let n = s::NativeRef {
        thread: s.thread.id().clone(),
        native: [20; 32],
        profile: f.1.profile_root,
        identity: f.1.native_identity,
        checkpoint: [21; 32],
        history: s.history,
        evidence: ev("native"),
    };
    b.bind_native(&mut p, 2, &s, &lease, n.clone()).unwrap();
    p.finish(
        3,
        &lease,
        l::Outcome::Completed,
        Some(obs(st.worker, 2, &f.1)),
    )
    .unwrap();
    assert_eq!(
        b.admit(
            &mut p,
            4,
            &s,
            run("r2"),
            f.1.clone(),
            &f.2,
            &f.3,
            None,
            true
        ),
        Err(l::Error::State)
    );
    let pending = b.pending_run(s.thread.id()).unwrap().clone();
    let mut n = n;
    n.history = [22; 32];
    n.checkpoint = [23; 32];
    n.evidence = ev("native-new");
    let s = b
        .checkpoint(
            &mut p,
            4,
            s::Checkpoint {
                pending,
                history: n.history,
                workspace_revision: [9; 32],
                native: Some(n.clone()),
                terminal_evidence: ev("obs-2"),
                evidence: ev("checkpoint"),
                history_verified: true,
            },
        )
        .unwrap();
    let mut r = s::ResumeReview {
        segment: s.clone(),
        native: n,
        evidence: ev("resume"),
        expires_ms: 20,
        official_ownership_verified: false,
        no_unresolved_effects: true,
        confirmed: true,
    };
    assert_eq!(
        b.admit(
            &mut p,
            4,
            &s,
            run("r2"),
            f.1.clone(),
            &f.2,
            &f.3,
            Some(r.clone()),
            true
        ),
        Err(l::Error::Denied)
    );
    r.official_ownership_verified = true;
    assert!(matches!(
        b.admit(
            &mut p,
            4,
            &s,
            run("r2"),
            f.1.clone(),
            &f.2,
            &f.3,
            Some(r),
            true
        ),
        Ok(l::Admission::Reuse(_))
    ));
}
#[test]
fn missing_native_mapping_never_silently_reopens_session() {
    let f = fixture();
    let mut p = pool();
    let (mut b, s) = book(&mut p, &f);
    let l::Admission::Start(st) = b
        .admit(
            &mut p,
            1,
            &s,
            run("r1"),
            f.1.clone(),
            &f.2,
            &f.3,
            None,
            true,
        )
        .unwrap()
    else {
        panic!("start")
    };
    let lease = ready(&mut p, 2, &st, &f);
    p.finish(
        3,
        &lease,
        l::Outcome::Completed,
        Some(obs(st.worker, 2, &f.1)),
    )
    .unwrap();
    assert_eq!(
        b.admit(
            &mut p,
            4,
            &s,
            run("r2"),
            f.1.clone(),
            &f.2,
            &f.3,
            None,
            true
        ),
        Err(l::Error::State)
    );
}

#[test]
fn checkpoint_requires_exact_idle_run_and_new_native_checkpoint() {
    let f = fixture();
    let mut p = pool();
    let (mut b, seg) = book(&mut p, &f);
    let l::Admission::Start(st) = b
        .admit(
            &mut p,
            1,
            &seg,
            run("r1"),
            f.1.clone(),
            &f.2,
            &f.3,
            None,
            true,
        )
        .unwrap()
    else {
        panic!("start")
    };
    let lease = ready(&mut p, 2, &st, &f);
    let n = s::NativeRef {
        thread: seg.thread.id().clone(),
        native: [20; 32],
        profile: f.1.profile_root,
        identity: f.1.native_identity,
        checkpoint: [21; 32],
        history: seg.history,
        evidence: ev("native"),
    };
    b.bind_native(&mut p, 2, &seg, &lease, n.clone()).unwrap();
    let pending = b.pending_run(seg.thread.id()).unwrap().clone();
    let mut next = n.clone();
    next.history = [22; 32];
    next.evidence = ev("native-new");
    let mut cp = s::Checkpoint {
        pending,
        history: next.history,
        workspace_revision: [9; 32],
        native: Some(next.clone()),
        terminal_evidence: ev("obs-2"),
        evidence: ev("checkpoint"),
        history_verified: true,
    };
    assert_eq!(b.checkpoint(&mut p, 2, cp.clone()), Err(l::Error::State));
    p.finish(
        3,
        &lease,
        l::Outcome::Completed,
        Some(obs(st.worker, 2, &f.1)),
    )
    .unwrap();
    assert_eq!(b.checkpoint(&mut p, 3, cp.clone()), Err(l::Error::Stale));
    next.checkpoint = [23; 32];
    cp.native = Some(next);
    let updated = b.checkpoint(&mut p, 3, cp.clone()).unwrap();
    assert_eq!(updated.history, [22; 32]);
    assert!(b.checkpoint(&mut p, 3, cp).is_err());
    assert!(!b.view(&f.2.scope).unwrap().awaiting_checkpoint);
}
#[test]
fn unresolved_run_prevents_handoff_and_recovery_until_cleanup() {
    let f = fixture();
    let mut p = pool();
    let (mut b, seg) = book(&mut p, &f);
    let l::Admission::Start(st) = b
        .admit(
            &mut p,
            1,
            &seg,
            run("r1"),
            f.1.clone(),
            &f.2,
            &f.3,
            None,
            true,
        )
        .unwrap()
    else {
        panic!("start")
    };
    ready(&mut p, 2, &st, &f);
    p.disconnect(3, st.worker).unwrap();
    let pending = b.pending_run(seg.thread.id()).unwrap().clone();
    let r = s::Recovery {
        pending,
        history: [24; 32],
        workspace_revision: [9; 32],
        evidence: ev("recovery"),
        confirmed: true,
        authoritative_history_verified: true,
    };
    release(&mut p, 4, st.worker);
    assert_eq!(b.recover(&mut p, 4, r.clone()), Err(l::Error::Denied));
    p.reconcile(
        l::Reconcile {
            worker: st.worker,
            run: run("r1"),
            evidence: ev("reconciled"),
            effects_resolved: true,
        },
        true,
    )
    .unwrap();
    let g = inputs("b", "chat", "target", Billing::Subscription, 7, 8);
    let dst = target(&g, &seg, 2);
    assert_eq!(
        b.handoff(&mut p, 5, handoff(&seg, &dst, s::Kind::Switch)),
        Err(l::Error::State)
    );
    let updated = b.recover(&mut p, 5, r).unwrap();
    assert_eq!(
        b.admit(
            &mut p,
            5,
            &updated,
            run("retry"),
            f.1.clone(),
            &f.2,
            &f.3,
            None,
            true
        ),
        Err(l::Error::State)
    );
    let dst = target(&g, &updated, 2);
    assert_eq!(
        b.handoff(&mut p, 6, handoff(&updated, &dst, s::Kind::Switch)),
        Ok(None)
    );
}
#[test]
fn fork_requires_explicit_cross_project_review() {
    let f = fixture();
    let mut p = pool();
    let (mut b, seg) = book(&mut p, &f);
    let mut g = inputs("b", "fork", "fork-thread", Billing::Subscription, 7, 8);
    let mut selection = g.1.binding.selection().clone();
    selection.scope.project = Some(ProjectId::parse("different").unwrap());
    g.2.scope = selection.scope.clone();
    g.1.binding = Binding::admit(selection, &g.2, &g.3, 0).unwrap();
    let dst = target(&g, &seg, 1);
    let mut r = handoff(&seg, &dst, s::Kind::Fork);
    assert_eq!(b.handoff(&mut p, 1, r.clone()), Err(l::Error::Denied));
    r.cross_project_confirmed = true;
    b.handoff(&mut p, 1, r).unwrap();
    assert!(b.view(&f.2.scope).is_some());
    assert!(b.view(&g.2.scope).is_some());
}

use ai_provider_gateway::codex as c;
use l::dispatch::{CodexDispatch, NativeLink};
fn dispatch_fixture() -> (
    l::Pool,
    s::Book,
    l::Lease,
    (ThreadBinding, l::AccessReview, AccountSnapshot, Negotiated),
) {
    let f = fixture();
    let mut p = pool();
    let (mut b, seg) = book(&mut p, &f);
    let l::Admission::Start(st) = b
        .admit(
            &mut p,
            1,
            &seg,
            run("dispatch-run"),
            f.1.clone(),
            &f.2,
            &f.3,
            None,
            true,
        )
        .unwrap()
    else {
        panic!("start");
    };
    let lease = ready(&mut p, 2, &st, &f);
    (p, b, lease, f)
}
fn connection() -> c::ConnectionId {
    c::ConnectionId::parse("connection").unwrap()
}
fn native_thread() -> c::NativeThreadRef {
    c::NativeThreadRef::parse("native-thread").unwrap()
}
fn native_turn() -> c::NativeTurnRef {
    c::NativeTurnRef::parse("native-turn").unwrap()
}
fn open_dispatch(
    p: &mut l::Pool,
    b: &s::Book,
    lease: &l::Lease,
    f: &(ThreadBinding, l::AccessReview, AccountSnapshot, Negotiated),
) -> CodexDispatch {
    CodexDispatch::open(
        p,
        b,
        2,
        lease.clone(),
        c::Session::new(connection(), f.0.clone(), None).unwrap(),
        None,
        &f.2,
        &f.3,
        f.1.policy_revision,
    )
    .unwrap()
}
fn send(
    d: &mut CodexDispatch,
    p: &mut l::Pool,
    f: &(ThreadBinding, l::AccessReview, AccountSnapshot, Negotiated),
    op: c::Operation,
) -> c::Ticket {
    d.send(p, 3, op, &f.2, &f.3, f.1.policy_revision, |_| Ok(()))
        .unwrap()
}
fn reply(d: &mut CodexDispatch, p: &mut l::Pool, t: &c::Ticket, r: c::Reply) {
    d.reply(p, 3, &connection(), c::Incoming::Success(t.id()), r)
        .unwrap();
}
fn initialized_dispatch(
    d: &mut CodexDispatch,
    p: &mut l::Pool,
    f: &(ThreadBinding, l::AccessReview, AccountSnapshot, Negotiated),
) {
    let t = send(d, p, f, c::Operation::Initialize);
    reply(d, p, &t, c::Reply::Initialized);
    d.initialized(p, 3, &f.2, &f.3, f.1.policy_revision, |_| Ok(()))
        .unwrap();
    let t = send(d, p, f, c::Operation::StartThread);
    reply(d, p, &t, c::Reply::Thread(native_thread()));
}
fn native_link(f: &(ThreadBinding, l::AccessReview, AccountSnapshot, Negotiated)) -> NativeLink {
    NativeLink {
        protocol: native_thread(),
        mapping: s::NativeRef {
            thread: f.0.id().clone(),
            native: [21; 32],
            profile: f.1.profile_root,
            identity: f.1.native_identity,
            checkpoint: [22; 32],
            history: segment(f).history,
            evidence: ev("dispatch-native"),
        },
    }
}
fn start_dispatch_turn(
    d: &mut CodexDispatch,
    p: &mut l::Pool,
    b: &mut s::Book,
    f: &(ThreadBinding, l::AccessReview, AccountSnapshot, Negotiated),
) {
    initialized_dispatch(d, p, f);
    d.bind_native(p, b, 3, native_link(f), &f.2, &f.3, f.1.policy_revision)
        .unwrap();
    let t = send(d, p, f, c::Operation::StartTurn);
    reply(d, p, &t, c::Reply::Turn(native_turn()));
}
#[test]
fn dispatch_requires_book_admission_and_exclusive_claim() {
    let f = fixture();
    let mut p = pool();
    let (b, _) = book(&mut p, &f);
    let st = start(&mut p, 1, "other", &f);
    let lease = ready(&mut p, 2, &st, &f);
    let session = c::Session::new(connection(), f.0.clone(), None).unwrap();
    assert!(
        CodexDispatch::open(
            &mut p,
            &b,
            2,
            lease,
            session,
            None,
            &f.2,
            &f.3,
            f.1.policy_revision
        )
        .is_err()
    );
    let (mut p, b, lease, f) = dispatch_fixture();
    let _d = open_dispatch(&mut p, &b, &lease, &f);
    let session = c::Session::new(connection(), f.0.clone(), None).unwrap();
    assert!(
        CodexDispatch::open(
            &mut p,
            &b,
            2,
            lease.clone(),
            session,
            None,
            &f.2,
            &f.3,
            f.1.policy_revision
        )
        .is_err()
    );
    assert_eq!(
        p.finish(
            2,
            &lease,
            l::Outcome::Completed,
            Some(obs(lease.worker, 2, &f.1))
        ),
        Err(l::Error::State)
    );
}
#[test]
fn dispatch_requires_native_mapping_and_one_turn() {
    let (mut p, mut b, lease, f) = dispatch_fixture();
    let mut d = open_dispatch(&mut p, &b, &lease, &f);
    initialized_dispatch(&mut d, &mut p, &f);
    assert!(
        d.send(
            &mut p,
            3,
            c::Operation::StartTurn,
            &f.2,
            &f.3,
            f.1.policy_revision,
            |_| panic!("unbound send")
        )
        .is_err()
    );
    let mut bad = native_link(&f);
    bad.mapping.profile = [99; 32];
    assert!(
        d.bind_native(&mut p, &mut b, 3, bad, &f.2, &f.3, f.1.policy_revision)
            .is_err()
    );
    d.bind_native(
        &mut p,
        &mut b,
        3,
        native_link(&f),
        &f.2,
        &f.3,
        f.1.policy_revision,
    )
    .unwrap();
    let t = send(&mut d, &mut p, &f, c::Operation::StartTurn);
    reply(&mut d, &mut p, &t, c::Reply::Turn(native_turn()));
    d.finish_turn(
        &mut p,
        4,
        &connection(),
        &native_thread(),
        &native_turn(),
        c::Outcome::Completed,
    )
    .unwrap();
    assert!(
        d.send(
            &mut p,
            4,
            c::Operation::StartTurn,
            &f.2,
            &f.3,
            f.1.policy_revision,
            |_| panic!("second turn")
        )
        .is_err()
    );
    assert!(d.finish(&mut p, 5, obs(lease.worker, 2, &f.1)).is_ok());
    assert!(b.view(&f.2.scope).unwrap().awaiting_checkpoint);
}
#[test]
fn dispatch_failed_write_and_revocation_block_replay() {
    let (mut p, b, lease, f) = dispatch_fixture();
    let mut d = open_dispatch(&mut p, &b, &lease, &f);
    assert!(
        d.send(
            &mut p,
            3,
            c::Operation::Initialize,
            &f.2,
            &f.3,
            f.1.policy_revision,
            |_| Err(())
        )
        .is_err()
    );
    assert_eq!(p.views()[0].phase, l::Phase::Quarantined);
    assert!(
        d.send(
            &mut p,
            3,
            c::Operation::Initialize,
            &f.2,
            &f.3,
            f.1.policy_revision,
            |_| panic!("replay")
        )
        .is_err()
    );
    let (mut p, b, lease, mut f) = dispatch_fixture();
    let mut d = open_dispatch(&mut p, &b, &lease, &f);
    f.2.state = AccountState::Revoked;
    assert!(
        d.send(
            &mut p,
            3,
            c::Operation::Initialize,
            &f.2,
            &f.3,
            f.1.policy_revision,
            |_| panic!("revoked")
        )
        .is_err()
    );
    assert_eq!(p.views()[0].phase, l::Phase::Quarantined);
}
#[test]
fn dispatch_wrong_reply_and_unknown_terminal_quarantine() {
    let (mut p, b, lease, f) = dispatch_fixture();
    let mut d = open_dispatch(&mut p, &b, &lease, &f);
    let t = send(&mut d, &mut p, &f, c::Operation::Initialize);
    assert!(
        d.reply(
            &mut p,
            3,
            &connection(),
            c::Incoming::Success(t.id() + 1),
            c::Reply::Initialized
        )
        .is_err()
    );
    assert_eq!(p.views()[0].phase, l::Phase::Quarantined);
    let (mut p, mut b, lease, f) = dispatch_fixture();
    let mut d = open_dispatch(&mut p, &b, &lease, &f);
    start_dispatch_turn(&mut d, &mut p, &mut b, &f);
    assert!(
        d.finish_turn(
            &mut p,
            4,
            &connection(),
            &native_thread(),
            &native_turn(),
            c::Outcome::Unknown
        )
        .is_err()
    );
    assert_eq!(p.views()[0].phase, l::Phase::Quarantined);
}
#[test]
fn dispatch_interrupt_ack_may_follow_terminal_but_never_replace_it() {
    let (mut p, mut b, lease, f) = dispatch_fixture();
    let mut d = open_dispatch(&mut p, &b, &lease, &f);
    start_dispatch_turn(&mut d, &mut p, &mut b, &f);
    let t = send(&mut d, &mut p, &f, c::Operation::Interrupt);
    d.finish_turn(
        &mut p,
        3,
        &connection(),
        &native_thread(),
        &native_turn(),
        c::Outcome::Interrupted,
    )
    .unwrap();
    assert_eq!(p.views()[0].phase, l::Phase::Running);
    reply(&mut d, &mut p, &t, c::Reply::InterruptAck);
    assert!(d.finish(&mut p, 4, obs(lease.worker, 2, &f.1)).is_ok());
    let (mut p, mut b, lease, f) = dispatch_fixture();
    let mut d = open_dispatch(&mut p, &b, &lease, &f);
    start_dispatch_turn(&mut d, &mut p, &mut b, &f);
    let t = send(&mut d, &mut p, &f, c::Operation::Interrupt);
    reply(&mut d, &mut p, &t, c::Reply::InterruptAck);
    assert!(d.finish(&mut p, 4, obs(lease.worker, 2, &f.1)).is_err());
    assert_eq!(p.views()[0].phase, l::Phase::Quarantined);
}
#[test]
fn dispatch_claude_sdk_remains_denied_by_approved_budget() {
    let mut p = pool();
    let mut f = inputs("claude", "chat", "thread", Billing::Api, 4, 5);
    f.1.surface = l::Surface::ClaudeSdk;
    let (mut b, seg) = book(&mut p, &f);
    assert_eq!(
        b.admit(
            &mut p,
            1,
            &seg,
            run("claude-run"),
            f.1.clone(),
            &f.2,
            &f.3,
            None,
            true
        ),
        Err(l::Error::Budget)
    );
    assert!(p.views().is_empty());
}

use l::dispatch::transport::{Decoded, Error as TransportError, Transport};
fn transport_fixture(
    p: &mut l::Pool,
    b: &s::Book,
    lease: &l::Lease,
    f: &(ThreadBinding, l::AccessReview, AccountSnapshot, Negotiated),
) -> Transport {
    Transport::new(open_dispatch(p, b, lease, f), 4096).unwrap()
}
fn tx(
    t: &mut Transport,
    p: &mut l::Pool,
    f: &(ThreadBinding, l::AccessReview, AccountSnapshot, Negotiated),
    op: c::Operation,
    wire: &mut Vec<u8>,
) -> c::Ticket {
    t.send(p, 3, op, &f.2, &f.3, f.1.policy_revision, None, wire)
        .unwrap()
}
fn rx_reply(t: &mut Transport, p: &mut l::Pool, ticket: &c::Ticket, reply: c::Reply) {
    let frame = format!("{{\"id\":{},\"result\":{{}}}}\n", ticket.id());
    assert_eq!(
        t.receive(
            p,
            3,
            &connection(),
            frame.as_bytes(),
            |_, _| Ok(Decoded::Reply(reply.clone())),
            |_| panic!("unexpected text")
        ),
        Ok(1)
    );
}
fn tx_running(
    t: &mut Transport,
    p: &mut l::Pool,
    b: &mut s::Book,
    f: &(ThreadBinding, l::AccessReview, AccountSnapshot, Negotiated),
    wire: &mut Vec<u8>,
) {
    let ticket = tx(t, p, f, c::Operation::Initialize, wire);
    rx_reply(t, p, &ticket, c::Reply::Initialized);
    t.initialized(p, 3, &f.2, &f.3, f.1.policy_revision, wire)
        .unwrap();
    let ticket = tx(t, p, f, c::Operation::StartThread, wire);
    rx_reply(t, p, &ticket, c::Reply::Thread(native_thread()));
    t.bind_native(p, b, 3, native_link(f), &f.2, &f.3, f.1.policy_revision)
        .unwrap();
    let ticket = tx(t, p, f, c::Operation::StartTurn, wire);
    rx_reply(t, p, &ticket, c::Reply::Turn(native_turn()));
}
#[test]
fn transport_frames_partial_batches_and_correlates_outgoing_envelope() {
    let (mut p, b, lease, f) = dispatch_fixture();
    let mut t = transport_fixture(&mut p, &b, &lease, &f);
    let mut wire = vec![];
    let ticket = tx(&mut t, &mut p, &f, c::Operation::Initialize, &mut wire);
    let value: serde_json::Value = serde_json::from_slice(&wire).unwrap();
    assert_eq!(value["id"].as_u64(), Some(ticket.id()));
    assert_eq!(value["method"].as_str(), Some("initialize"));
    let frame = format!("{{\"id\":{},\"result\":{{}}}}\r\n", ticket.id());
    let bytes = frame.as_bytes();
    assert_eq!(
        t.receive(
            &mut p,
            3,
            &connection(),
            &bytes[..5],
            |_, _| panic!("partial"),
            |_| panic!("text")
        ),
        Ok(0)
    );
    assert_eq!(t.pending_bytes(), 5);
    assert_eq!(
        t.receive(
            &mut p,
            3,
            &connection(),
            &bytes[5..],
            |_, _| Ok(Decoded::Reply(c::Reply::Initialized)),
            |_| panic!("text")
        ),
        Ok(1)
    );
    t.initialized(&mut p, 3, &f.2, &f.3, f.1.policy_revision, &mut wire)
        .unwrap();
    let line = wire.split(|b| *b == b'\n').nth(1).unwrap();
    let notification: serde_json::Value = serde_json::from_slice(line).unwrap();
    assert_eq!(notification["method"].as_str(), Some("initialized"));
    assert!(notification.get("id").is_none());
}
#[test]
fn transport_text_and_terminal_in_same_batch_require_exact_turn() {
    let (mut p, mut b, lease, f) = dispatch_fixture();
    let mut t = transport_fixture(&mut p, &b, &lease, &f);
    tx_running(&mut t, &mut p, &mut b, &f, &mut vec![]);
    let mut seen = vec![];
    let input=b"{\"method\":\"item/agentMessage/delta\",\"params\":{}}\n{\"method\":\"turn/completed\",\"params\":{}}\n";
    assert_eq!(
        t.receive(
            &mut p,
            4,
            &connection(),
            input,
            |kind, _| match kind {
                c::Incoming::Notification(c::Method::TextDelta) => Ok(Decoded::Text {
                    thread: native_thread(),
                    turn: native_turn(),
                    evidence: ev("delta")
                }),
                _ => Ok(Decoded::Terminal {
                    thread: native_thread(),
                    turn: native_turn(),
                    outcome: c::Outcome::Completed
                }),
            },
            |id| {
                seen.push(id);
                Ok(())
            }
        ),
        Ok(2)
    );
    assert_eq!(seen, vec![ev("delta")]);
    assert_eq!(t.terminal(), Some(c::Outcome::Completed));
    assert!(t.finish(&mut p, 5, obs(lease.worker, 2, &f.1)).is_ok());
}
#[test]
fn transport_unknown_request_and_bad_correlation_poison_without_decode() {
    let (mut p, b, lease, f) = dispatch_fixture();
    let mut t = transport_fixture(&mut p, &b, &lease, &f);
    let ticket = tx(&mut t, &mut p, &f, c::Operation::Initialize, &mut vec![]);
    let stale = c::ConnectionId::parse("stale").unwrap();
    assert_eq!(
        t.receive(
            &mut p,
            3,
            &stale,
            b"bad",
            |_, _| panic!("decode"),
            |_| panic!("sink")
        ),
        Err(TransportError::Correlation)
    );
    assert!(!t.failed());
    assert_eq!(t.pending().unwrap().id(), ticket.id());
    let input = b"{\"id\":\"request\",\"method\":\"unknown/approval\"}\n";
    assert_eq!(
        t.receive(
            &mut p,
            3,
            &connection(),
            input,
            |_, _| panic!("unsupported decode"),
            |_| panic!("sink")
        ),
        Err(TransportError::Unsupported)
    );
    assert_eq!(p.views()[0].phase, l::Phase::Quarantined);
    assert!(t.failed());
    assert_eq!(
        t.receive(
            &mut p,
            3,
            &connection(),
            input,
            |_, _| panic!("replay"),
            |_| panic!("sink")
        ),
        Err(TransportError::Closed)
    );
}
#[test]
fn transport_truncation_and_eof_never_count_as_success() {
    let (mut p, b, lease, f) = dispatch_fixture();
    let mut t = transport_fixture(&mut p, &b, &lease, &f);
    assert_eq!(
        t.receive(
            &mut p,
            3,
            &connection(),
            b"{",
            |_, _| panic!("partial"),
            |_| panic!("sink")
        ),
        Ok(0)
    );
    assert_eq!(
        t.disconnected(&mut p, 3),
        Err(TransportError::Frame(
            ai_provider_gateway::framing::Error::Truncated
        ))
    );
    assert_eq!(p.views()[0].phase, l::Phase::Quarantined);
    let (mut p, b, lease, f) = dispatch_fixture();
    let mut t = transport_fixture(&mut p, &b, &lease, &f);
    assert_eq!(t.disconnected(&mut p, 3), Err(TransportError::Closed));
    assert_eq!(p.views()[0].phase, l::Phase::Quarantined);
}
#[test]
fn transport_oversize_never_writes_and_partial_writer_failure_quarantines() {
    let (mut p, b, lease, f) = dispatch_fixture();
    let mut t = Transport::new(open_dispatch(&mut p, &b, &lease, &f), 64).unwrap();
    let mut params = serde_json::Map::new();
    params.insert("large".into(), serde_json::Value::String("x".repeat(256)));
    let mut wire = vec![];
    assert!(
        t.send(
            &mut p,
            3,
            c::Operation::Initialize,
            &f.2,
            &f.3,
            f.1.policy_revision,
            Some(params),
            &mut wire
        )
        .is_err()
    );
    assert!(wire.is_empty());
    assert!(t.failed());
    assert_eq!(p.views()[0].phase, l::Phase::Quarantined);
    struct Partial(bool);
    impl std::io::Write for Partial {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            if self.0 {
                return Err(std::io::Error::other("closed"));
            }
            self.0 = true;
            Ok(b.len().min(1))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let (mut p, b, lease, f) = dispatch_fixture();
    let mut t = transport_fixture(&mut p, &b, &lease, &f);
    assert!(
        t.send(
            &mut p,
            3,
            c::Operation::Initialize,
            &f.2,
            &f.3,
            f.1.policy_revision,
            None,
            &mut Partial(false)
        )
        .is_err()
    );
    assert!(t.failed());
    assert_eq!(p.views()[0].phase, l::Phase::Quarantined);
}
#[test]
fn transport_rejects_text_for_another_turn_and_does_not_emit_evidence() {
    let (mut p, mut b, lease, f) = dispatch_fixture();
    let mut t = transport_fixture(&mut p, &b, &lease, &f);
    tx_running(&mut t, &mut p, &mut b, &f, &mut vec![]);
    let input = b"{\"method\":\"item/agentMessage/delta\"}\n";
    assert_eq!(
        t.receive(
            &mut p,
            4,
            &connection(),
            input,
            |_, _| Ok(Decoded::Text {
                thread: native_thread(),
                turn: c::NativeTurnRef::parse("wrong").unwrap(),
                evidence: ev("bad")
            }),
            |_| panic!("uncorrelated text")
        ),
        Err(TransportError::Correlation)
    );
    assert!(t.failed());
    assert_eq!(p.views()[0].phase, l::Phase::Quarantined);
}
