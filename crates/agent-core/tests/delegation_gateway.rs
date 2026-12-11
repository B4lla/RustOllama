#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_agent_core::{
    delegation::{self as d, orchestration as o},
    tools::ToolKind,
};
use ai_domain::{ConversationId, EvidenceId, OwnerId, ProjectId, RunId, WorkspaceId};
use ai_tool_broker::Scope;
use std::collections::BTreeSet;

const SNAP: [u8; 32] = [1; 32];
const EPOCH: [u8; 32] = [2; 32];
fn scope() -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: Some(ProjectId::parse("p").unwrap()),
        conversation: Some(ConversationId::parse("c").unwrap()),
    }
}
fn parent() -> RunId {
    RunId::parse("parent").unwrap()
}
fn ev(s: &str) -> EvidenceId {
    EvidenceId::parse(s).unwrap()
}
fn model() -> d::Model {
    d::Model::Local {
        model: "fixture".into(),
    }
}
fn tools() -> BTreeSet<ToolKind> {
    BTreeSet::from([ToolKind::Read])
}
fn coordinator() -> o::Coordinator {
    let dag = d::Delegation::new(
        scope(),
        parent(),
        d::Limits {
            tasks: 8,
            parallel: 3,
            tokens: 80,
            deadline_ms: 100,
            result_bytes: 256,
        },
        tools(),
        d::Access::ReadOnly,
        vec![d::Agent {
            id: "agent".into(),
            role: d::Role::Explorer,
            model: model(),
            tools: tools(),
            access: d::Access::ReadOnly,
        }],
    )
    .unwrap();
    o::Coordinator::new(dag, EPOCH).unwrap()
}
fn rules() -> o::Constraints {
    o::Constraints {
        choice: o::Choice::RemoteFirst,
        allow_local_secondary: true,
        allow_principal: false,
        policy_revision: [3; 32],
        quality_policy: [4; 32],
        context_tokens: 1024,
        max_observation_age_ms: 20,
    }
}
fn candidate(id: u64, node: u64, location: o::Location, time: u64) -> o::Candidate {
    o::Candidate {
        id,
        node,
        node_epoch: [5; 32],
        local_host: None,
        cpu_partition: None,
        worker: format!("worker-{id}"),
        location,
        backend: o::Backend::Cpu,
        model: model(),
        model_digest: [6; 32],
        runtime_digest: [7; 32],
        configuration: [8; 32],
        policy_revision: [3; 32],
        quality_policy: [4; 32],
        evidence: ev(&format!("candidate-{id}")),
        observed_ms: 0,
        context_tokens: 2048,
        quality_accepted: true,
        snapshot: SNAP,
        snapshot_available: true,
        tools: tools(),
        isolated_write: false,
        ready: true,
        resources_available: true,
        principal_protected: true,
        estimated_ms: o::Timing {
            queue: 0,
            sync: 0,
            load: 0,
            prefill: 0,
            generation: time,
            tools: 0,
            verification: 0,
            rework: 0,
        },
    }
}
fn reserve(id: &str, c: &o::Candidate, fence: u8) -> o::Reservation {
    o::Reservation {
        epoch: EPOCH,
        scope: scope(),
        parent: parent(),
        task: id.into(),
        snapshot: SNAP,
        candidate: c.id,
        candidate_evidence: c.evidence.clone(),
        node: c.node,
        node_epoch: c.node_epoch,
        cpu_partition: c.cpu_partition,
        worker: c.worker.clone(),
        backend: c.backend,
        quality_policy: c.quality_policy,
        model_digest: c.model_digest,
        runtime_digest: c.runtime_digest,
        configuration: c.configuration,
        policy_revision: c.policy_revision,
        fence: [fence; 32],
        deadline_ms: 80,
        evidence: ev(&format!("reservation-{fence}")),
    }
}
fn release(d: &o::Dispatch, suffix: &str) -> o::Release {
    o::Release {
        reservation: d.reservation.clone(),
        evidence: ev(&format!("release-{suffix}")),
        resources_released: true,
        effects_resolved: true,
    }
}
fn report(s: &str) -> o::Report {
    o::Report {
        resources: None,
        result: d::ResultRecord {
            evidence: ev(&format!("result-{s}")),
            snapshot: SNAP,
            summary: "untrusted fixture".into(),
            patch: None,
            tokens: Some(8),
        },
        artifacts: vec![o::Artifact {
            kind: o::ArtifactKind::Source,
            digest: [9; 32],
            bytes: 42,
            evidence: ev(&format!("artifact-{s}")),
        }],
    }
}
fn review(id: &str) -> o::Review {
    o::Review {
        task: id.into(),
        result_evidence: ev(&format!("result-{id}")),
        snapshot: SNAP,
        evidence: ev(&format!("review-{id}")),
        accepted: true,
    }
}

use ai_agent_core::delegation::orchestration::gateway as g;
fn session() -> g::Session {
    g::Session {
        provider: [21; 32],
        account: [22; 32],
        thread: [23; 32],
        native_session: [24; 32],
        scope: scope(),
        parent: parent(),
        snapshot: SNAP,
        policy_revision: rules().policy_revision,
        epoch: EPOCH,
        mode: g::Mode::Manual,
        surface: g::Surface::Jobs,
        expires_ms: 95,
    }
}
fn live(s: &g::Session) -> g::Live {
    g::Live {
        session: s.clone(),
        evidence: ev("live"),
        observed_ms: 0,
        valid_until_ms: 60,
        authenticated: true,
        official_surface_authorized: true,
        local_context_authorized: true,
        zero_additional_api_cost: true,
    }
}
fn gateway(s: g::Session) -> g::Gateway {
    g::Gateway::new(coordinator(), s, BTreeSet::new()).unwrap()
}
fn spec(id: &str, deps: &[&str]) -> g::TaskSpec {
    g::TaskSpec {
        id: id.into(),
        agent: "agent".into(),
        goal: "inspect".into(),
        acceptance: "source".into(),
        dependencies: deps.iter().map(|s| (*s).into()).collect(),
        tools: vec![g::Tool::Read],
        isolated_write: false,
        tokens: 10,
        deadline_ms: 90,
        test_profile: None,
    }
}
fn submission(id: &str, tasks: Vec<g::TaskSpec>) -> g::Submission {
    g::Submission {
        version: 1,
        request_id: id.into(),
        snapshot: SNAP,
        tasks,
    }
}
fn admission(x: &g::Gateway, s: &g::Session, p: &g::Submission, id: &str) -> g::Admission {
    g::Admission {
        session: s.clone(),
        instance: x.instance(),
        submission: p.fingerprint().unwrap(),
        evidence: ev(id),
        expires_ms: 50,
        user_confirmed: true,
        low_risk_reviewed: false,
    }
}
fn send(x: &mut g::Gateway, s: &g::Session, id: &str, tasks: Vec<g::TaskSpec>) -> Vec<g::Handle> {
    let p = submission(id, tasks);
    let a = admission(x, s, &p, id);
    x.submit(1, &live(s), p, a).unwrap()
}
fn launch(x: &mut g::Gateway, s: &g::Session, h: &g::Handle, n: u64) -> o::Dispatch {
    let c = candidate(n, n, o::Location::Remote, 5);
    x.start(
        2,
        &live(s),
        h,
        std::slice::from_ref(&c),
        rules(),
        reserve(&h.task, &c, n as u8 + 10),
        true,
    )
    .unwrap()
}
#[test]
fn exact_session_and_batch_idempotency() {
    let s = session();
    let mut x = gateway(s.clone());
    let p = submission("req", vec![spec("a", &[])]);
    let a = admission(&x, &s, &p, "admission");
    let h = x.submit(1, &live(&s), p.clone(), a.clone()).unwrap();
    assert_eq!(x.submit(2, &live(&s), p, a).unwrap(), h);
    let p = submission("req", vec![spec("b", &[])]);
    let a = admission(&x, &s, &p, "different");
    assert_eq!(x.submit(2, &live(&s), p, a), Err(g::Error::Conflict));
    let mut other = live(&s);
    other.session.account = [99; 32];
    assert_eq!(x.status(3, &other, &h[0]), Err(g::Error::Scope));
    assert_eq!(
        x.status(3, &live(&s), &h[0]).unwrap().state,
        d::State::Queued
    );
}
#[test]
fn off_and_auto_low_risk_and_unreviewed_tasks() {
    let mut s = session();
    s.mode = g::Mode::Off;
    let mut x = gateway(s.clone());
    assert_eq!(x.list_local_agents(&live(&s), 1, 10), Err(g::Error::Denied));
    s.mode = g::Mode::AutoLowRisk;
    let mut x = gateway(s.clone());
    let p = submission("req", vec![spec("a", &[])]);
    let mut a = admission(&x, &s, &p, "review");
    a.user_confirmed = false;
    assert_eq!(
        x.submit(1, &live(&s), p.clone(), a.clone()),
        Err(g::Error::Denied)
    );
    a.low_risk_reviewed = true;
    assert!(x.submit(1, &live(&s), p, a).is_ok());
    let mut t = spec("b", &[]);
    t.tools = vec![g::Tool::Replace];
    t.isolated_write = true;
    let p = submission("two", vec![t]);
    let mut a = admission(&x, &s, &p, "review2");
    a.user_confirmed = false;
    a.low_risk_reviewed = true;
    assert_eq!(x.submit(1, &live(&s), p, a), Err(g::Error::Denied));
}
#[test]
fn strict_wire_rejects_unknown_fields_tools_and_unreviewed_test_profile() {
    let p = submission("req", vec![spec("a", &[])]);
    let raw = serde_json::to_string(&p).unwrap();
    assert_eq!(g::Submission::parse(&raw).unwrap(), p);
    assert!(
        g::Submission::parse(&raw.replace("\"version\":1", "\"version\":1,\"shell\":\"cmd\""))
            .is_err()
    );
    assert!(g::Submission::parse(&raw.replace("\"read\"", "\"exec\"")).is_err());
    let s = session();
    let mut x = gateway(s.clone());
    let mut t = spec("test", &[]);
    t.tools = vec![g::Tool::Test];
    t.test_profile = Some("unknown".into());
    t.isolated_write = true;
    let p = submission("test", vec![t]);
    let a = admission(&x, &s, &p, "review");
    assert_eq!(x.submit(1, &live(&s), p, a), Err(g::Error::Denied));
}
#[test]
fn blocking_surface_only_accepts_one_inflight_task() {
    let mut s = session();
    s.surface = g::Surface::Blocking;
    let mut x = gateway(s.clone());
    let p = submission("req", vec![spec("a", &[]), spec("b", &[])]);
    let a = admission(&x, &s, &p, "review");
    assert_eq!(x.submit(1, &live(&s), p, a), Err(g::Error::Busy));
    send(&mut x, &s, "one", vec![spec("a", &[])]);
    let p = submission("two", vec![spec("b", &[])]);
    let a = admission(&x, &s, &p, "review2");
    assert_eq!(x.submit(1, &live(&s), p, a), Err(g::Error::Busy));
}
#[test]
fn bounded_wait_is_not_model_polling_or_task_cancel() {
    let s = session();
    let mut x = gateway(s.clone());
    let h = send(&mut x, &s, "one", vec![spec("a", &[])]);
    let g::Await::Register(w) = x.await_task(2, &live(&s), &h[0], 5, ev("wait")).unwrap() else {
        panic!("wait");
    };
    assert_eq!(x.wake(3, &w).unwrap(), None);
    assert_eq!(x.wake(7, &w).unwrap().unwrap().state, d::State::Queued);
    assert_eq!(x.wake(8, &w), Err(g::Error::Stale));
}
fn question(s: &g::Session, h: &g::Handle, d: Option<o::Dispatch>, id: &str) -> g::Question {
    g::Question {
        session: s.clone(),
        task: h.clone(),
        dispatch: d,
        intent: [50; 32],
        spec: [51; 32],
        checkpoint: [52; 32],
        evidence: ev(id),
        expires_ms: 30,
        safe_point_confirmed: true,
    }
}
fn answer(s: &g::Session, id: u64, instance: u64) -> g::Answer {
    g::Answer {
        session: s.clone(),
        instance,
        question: id,
        spec: [51; 32],
        answer_sha256: [53; 32],
        evidence: ev("answer"),
        user_confirmed: true,
        preconditions_confirmed: true,
    }
}
#[test]
fn questions_consolidate_and_independent_tasks_continue() {
    let s = session();
    let mut x = gateway(s.clone());
    let h = send(
        &mut x,
        &s,
        "one",
        vec![spec("a", &[]), spec("b", &[]), spec("c", &["a"])],
    );
    let q = x
        .ask(2, &live(&s), question(&s, &h[0], None, "qa"))
        .unwrap();
    let joined = x
        .ask(2, &live(&s), question(&s, &h[2], None, "qc"))
        .unwrap();
    assert_eq!(q.id, joined.id);
    assert_eq!(joined.tasks.len(), 2);
    assert_eq!(
        x.plan(2, &live(&s), &h[0], &[], rules()),
        Err(g::Error::Denied)
    );
    let b = launch(&mut x, &s, &h[1], 2);
    x.report(3, &live(&s), release(&b, "b"), report("b"))
        .unwrap();
    let out = x
        .answer(4, &live(&s), answer(&s, q.id, x.instance()))
        .unwrap();
    assert_eq!(out.len(), 2);
    assert!(x.status(4, &live(&s), &h[0]).unwrap().waiting_for_user);
    for r in out {
        let id = format!("resume-{}", r.task.task);
        x.confirm_resume(
            4,
            &live(&s),
            g::ResumeReceipt {
                resume: r,
                evidence: ev(&id),
                context_materialized: true,
            },
        )
        .unwrap();
    }
    assert!(!x.status(4, &live(&s), &h[0]).unwrap().waiting_for_user);
    assert!(x.plan(4, &live(&s), &h[2], &[], rules()).is_err());
}
#[test]
fn running_pause_keeps_reservation_and_blocks_effects() {
    let s = session();
    let mut x = gateway(s.clone());
    let h = send(&mut x, &s, "one", vec![spec("a", &[]), spec("b", &[])]);
    let d = launch(&mut x, &s, &h[0], 1);
    let mut q = question(&s, &h[0], Some(d.clone()), "question");
    q.safe_point_confirmed = false;
    assert_eq!(x.ask(3, &live(&s), q.clone()), Err(g::Error::State));
    q.safe_point_confirmed = true;
    let q = x.ask(3, &live(&s), q).unwrap();
    assert_eq!(x.revalidate(4, &live(&s), &d), Err(g::Error::Busy));
    let n = candidate(3, 1, o::Location::Remote, 5);
    assert_eq!(
        x.plan(4, &live(&s), &h[1], &[n], rules()).unwrap().rejected[0].reason,
        o::Exclusion::Busy
    );
    let resume = x
        .answer(5, &live(&s), answer(&s, q.id, x.instance()))
        .unwrap();
    assert_eq!(resume[0].dispatch, Some(d.clone()));
    assert_eq!(x.revalidate(5, &live(&s), &d), Err(g::Error::Busy));
    x.confirm_resume(
        5,
        &live(&s),
        g::ResumeReceipt {
            resume: resume[0].clone(),
            evidence: ev("resumed"),
            context_materialized: true,
        },
    )
    .unwrap();
    x.revalidate(5, &live(&s), &d).unwrap();
}
#[test]
fn timeout_only_cancels_blocked_tasks_and_preserves_physical_hold() {
    let s = session();
    let mut x = gateway(s.clone());
    let h = send(
        &mut x,
        &s,
        "one",
        vec![spec("a", &[]), spec("b", &[]), spec("c", &["a"])],
    );
    let d = launch(&mut x, &s, &h[0], 1);
    let mut q = question(&s, &h[0], Some(d.clone()), "question");
    q.expires_ms = 10;
    let q = x.ask(3, &live(&s), q).unwrap();
    assert_eq!(x.advance(10).unwrap(), vec![d.clone()]);
    assert_eq!(
        x.status(10, &live(&s), &h[1]).unwrap().state,
        d::State::Queued
    );
    assert_eq!(
        x.status(10, &live(&s), &h[2]).unwrap().state,
        d::State::Blocked
    );
    assert_eq!(
        x.answer(10, &live(&s), answer(&s, q.id, x.instance())),
        Err(g::Error::Stale)
    );
    x.confirm_stop(release(&d, "a"), d::Completion::Cancelled)
        .unwrap();
}
#[test]
fn export_requires_accepted_exact_artifact_and_explicit_redaction_review() {
    let s = session();
    let mut x = gateway(s.clone());
    let h = send(&mut x, &s, "one", vec![spec("a", &[])]);
    let d = launch(&mut x, &s, &h[0], 1);
    x.report(3, &live(&s), release(&d, "a"), report("a"))
        .unwrap();
    let mut r = g::ExportReview {
        session: s.clone(),
        task: h[0].clone(),
        result_evidence: ev("result-a"),
        artifact: [9; 32],
        offset: 0,
        bytes: 42,
        evidence: ev("export"),
        expires_ms: 50,
        explicitly_authorized: true,
        redaction_verified: true,
    };
    assert!(x.export_range(4, &live(&s), r.clone()).is_err());
    x.review_result(4, &live(&s), review("a"), true).unwrap();
    r.redaction_verified = false;
    assert_eq!(
        x.export_range(4, &live(&s), r.clone()),
        Err(g::Error::Denied)
    );
    r.redaction_verified = true;
    r.bytes = 43;
    assert_eq!(
        x.export_range(4, &live(&s), r.clone()),
        Err(g::Error::Denied)
    );
    r.bytes = 42;
    assert_eq!(x.export_range(4, &live(&s), r.clone()).unwrap().bytes, 42);
    assert_eq!(x.export_range(4, &live(&s), r), Err(g::Error::Conflict));
}
#[test]
fn authority_loss_closes_session_and_retains_cleanup() {
    let s = session();
    let mut x = gateway(s.clone());
    let h = send(&mut x, &s, "one", vec![spec("a", &[])]);
    let d = launch(&mut x, &s, &h[0], 1);
    let mut l = live(&s);
    l.official_surface_authorized = false;
    assert_eq!(x.revalidate(3, &l, &d), Err(g::Error::Denied));
    assert_eq!(x.advance(3).unwrap(), vec![d.clone()]);
    x.confirm_stop(release(&d, "a"), d::Completion::Cancelled)
        .unwrap();
    assert!(x.advance(4).unwrap().is_empty());
    assert_eq!(x.status(4, &live(&s), &h[0]), Err(g::Error::Denied));
}

#[test]
fn rebuilt_gateway_rejects_old_admission_and_handle() {
    let s = session();
    let mut a = gateway(s.clone());
    let mut b = gateway(s.clone());
    let p = submission("req", vec![spec("a", &[])]);
    let old = admission(&a, &s, &p, "admission");
    let h = a.submit(1, &live(&s), p.clone(), old.clone()).unwrap();
    assert_eq!(b.submit(1, &live(&s), p.clone(), old), Err(g::Error::Stale));
    let new = admission(&b, &s, &p, "admission");
    let fresh = b.submit(1, &live(&s), p, new).unwrap();
    assert_ne!(h[0], fresh[0]);
    assert_eq!(b.status(2, &live(&s), &h[0]), Err(g::Error::Scope));
}
#[test]
fn resume_requires_exact_context_receipt_and_expires_without_it() {
    let s = session();
    let mut x = gateway(s.clone());
    let h = send(&mut x, &s, "one", vec![spec("a", &[]), spec("b", &[])]);
    let q = x
        .ask(2, &live(&s), question(&s, &h[0], None, "question"))
        .unwrap();
    let mut r = x
        .answer(3, &live(&s), answer(&s, q.id, x.instance()))
        .unwrap()[0]
        .clone();
    assert_eq!(
        x.plan(3, &live(&s), &h[0], &[], rules()),
        Err(g::Error::Denied)
    );
    let original = r.clone();
    r.answer_sha256 = [99; 32];
    assert_eq!(
        x.confirm_resume(
            3,
            &live(&s),
            g::ResumeReceipt {
                resume: r,
                evidence: ev("wrong"),
                context_materialized: true
            }
        ),
        Err(g::Error::Stale)
    );
    assert_eq!(
        x.confirm_resume(
            3,
            &live(&s),
            g::ResumeReceipt {
                resume: original,
                evidence: ev("no"),
                context_materialized: false
            }
        ),
        Err(g::Error::Denied)
    );
    x.advance(30).unwrap();
    assert_eq!(
        x.status(30, &live(&s), &h[0]).unwrap().state,
        d::State::Cancelled
    );
    assert_eq!(
        x.status(30, &live(&s), &h[1]).unwrap().state,
        d::State::Queued
    );
}
#[test]
fn blocking_surface_holds_unknown_until_cleanup() {
    let mut s = session();
    s.surface = g::Surface::Blocking;
    let mut x = gateway(s.clone());
    let h = send(&mut x, &s, "one", vec![spec("a", &[])]);
    let d = launch(&mut x, &s, &h[0], 1);
    x.lost(3, &d).unwrap();
    let p = submission("two", vec![spec("b", &[])]);
    let a = admission(&x, &s, &p, "review2");
    assert_eq!(
        x.submit(3, &live(&s), p.clone(), a.clone()),
        Err(g::Error::Busy)
    );
    x.confirm_stop(release(&d, "a"), d::Completion::Failed)
        .unwrap();
    assert!(x.submit(4, &live(&s), p, a).is_ok());
}

#[path = "delegation_gateway/catalog_integration.rs"]
mod catalog_integration;

#[test]
fn gateway_final_history_can_only_be_sealed_by_the_live_host_after_review() {
    let session = session();
    let mut gateway = gateway(session.clone());
    let handles = send(&mut gateway, &session, "req", vec![spec("history", &[])]);
    let dispatch = launch(&mut gateway, &session, &handles[0], 1);
    let authority = live(&session);
    assert!(gateway.seal_history(2, &authority).is_err());
    gateway
        .report(
            3,
            &authority,
            release(&dispatch, "history"),
            report("history"),
        )
        .unwrap();
    assert!(gateway.seal_history(3, &authority).is_err());
    gateway
        .review_result(4, &authority, review("history"), true)
        .unwrap();
    let mut foreign = authority.clone();
    foreign.session.account = [91; 32];
    assert!(gateway.seal_history(4, &foreign).is_err());
    let done = gateway.seal_history(4, &authority).unwrap();
    assert_eq!(
        done.history().tasks()[0].outcome,
        o::history::Outcome::Accepted
    );
}

#[test]
fn closing_the_gateway_archives_only_after_an_exact_physical_release() {
    let s = session();
    let mut x = gateway(s.clone());
    let live = live(&s);
    let p = submission("cancel-run", vec![spec("child", &[])]);
    let a = admission(&x, &s, &p, "approve-cancel");
    let h = x.submit(1, &live, p, a).unwrap().remove(0);
    let d = launch(&mut x, &s, &h, 1);
    assert_eq!(x.seal_after_close().err(), Some(g::Error::Denied));
    let mut wrong = release(&d, "wrong-reap");
    wrong.reservation.fence = [99; 32];
    assert!(x.abandon_reaped(wrong).is_err());
    assert_eq!(x.status(4, &live, &h).unwrap().state, d::State::Running);
    assert_eq!(x.close().unwrap().len(), 1);
    assert!(x.seal_after_close().is_err());
    x.abandon_reaped(release(&d, "right-reap")).unwrap();
    let end = x.seal_after_close().unwrap();
    assert_eq!(
        end.history().tasks()[0].outcome,
        o::history::Outcome::Cancelled
    );
    assert_eq!(end.history().tasks()[0].result_evidence, None);
    assert!(x.abandon_reaped(release(&d, "replayed-reap")).is_err());
}

#[test]
fn cancelled_dependency_does_not_run_and_discarded_output_is_not_archived() {
    let s = session();
    let mut x = gateway(s.clone());
    let live = live(&s);
    let h = send(&mut x, &s, "chain", vec![spec("a", &[]), spec("b", &["a"])]);
    let first = launch(&mut x, &s, &h[0], 1);
    assert!(x.capture_terminal_task(3, &live, &h[0]).is_err());
    x.report(4, &live, release(&first, "chain"), report("a"))
        .unwrap();
    assert!(x.capture_terminal_task(5, &live, &h[0]).is_err());
    x.cancel(6, &live, &h[0], true).unwrap();
    let captured = x.capture_terminal_task(7, &live, &h[0]).unwrap();
    let row = &captured.record().tasks()[0];
    assert_eq!(row.outcome, o::history::Outcome::Cancelled);
    assert!(row.reported_tokens.is_none());
    assert!(row.result_evidence.is_none());
    assert_eq!(x.status(8, &live, &h[1]).unwrap().state, d::State::Blocked);
    assert!(x.capture_terminal_task(9, &live, &h[1]).is_err());
    let archive = x.seal_history(10, &live).unwrap();
    assert_eq!(&archive.history().tasks()[0], row);
    assert_eq!(
        archive.history().tasks()[1].outcome,
        o::history::Outcome::Blocked
    );
}

#[test]
fn captures_only_an_exact_stop_while_the_run_has_unfinished_work() {
    let s = session();
    let mut x = gateway(s.clone());
    let authority = live(&s);
    let tasks = send(
        &mut x,
        &s,
        "stops",
        vec![spec("child", &[]), spec("independent", &[])],
    );
    let dispatch = launch(&mut x, &s, &tasks[0], 1);

    let admitted = x.checkpoint_dispatch(3, &authority, &dispatch).unwrap();
    let mut wrong = release(&dispatch, "wrong-reap");
    wrong.reservation.fence = [51; 32];
    assert!(
        x.settle_reaped_without_result(wrong, d::Completion::Failed)
            .is_err()
    );
    assert_eq!(
        x.status(4, &authority, &tasks[0]).unwrap().state,
        d::State::Running
    );
    let done = x
        .settle_reaped_without_result(release(&dispatch, "reaped"), d::Completion::Failed)
        .unwrap();
    assert_eq!(done.record().key(), admitted.intent().run_key());
    let [row] = done.record().tasks() else {
        panic!("expected only the reaped task")
    };
    assert_eq!(row.task, tasks[0].task);
    assert_eq!(row.outcome, o::history::Outcome::Failed);
    assert_eq!(row.reported_tokens, None);
    assert_eq!(row.result_evidence, None);
    assert_eq!(
        x.status(5, &authority, &tasks[1]).unwrap().state,
        d::State::Queued
    );
    assert!(
        x.seal_history(5, &authority).is_err(),
        "independent work is still queued"
    );
    assert!(
        x.settle_reaped_without_result(release(&dispatch, "again"), d::Completion::Failed)
            .is_err()
    );
}

#[test]
fn rejects_local_process_metrics_from_a_remote_dispatch_without_consuming_release() {
    let s = session();
    let mut x = gateway(s.clone());
    let live = live(&s);
    let tasks = send(&mut x, &s, "resource-boundary", vec![spec("child", &[])]);
    let dispatch = launch(&mut x, &s, &tasks[0], 1); // remote fixture
    let mut wrong = report("child");
    wrong.resources = Some(o::history::ProcessUsage {
        user_cpu_us: 4,
        system_cpu_us: 5,
        peak_rss_bytes: 4096,
    });
    assert!(
        x.report(3, &live, release(&dispatch, "done"), wrong)
            .is_err()
    );
    assert_eq!(
        x.status(3, &live, &tasks[0]).unwrap().state,
        d::State::Running
    );
    x.report(4, &live, release(&dispatch, "done"), report("child"))
        .unwrap();
    x.review_result(5, &live, review("child"), true).unwrap();
    assert_eq!(
        x.seal_history(5, &live).unwrap().history().tasks()[0].resources,
        None
    );
}
