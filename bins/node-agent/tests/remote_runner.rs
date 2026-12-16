#![cfg(feature = "remote-workspace-lab")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_workspace::sync as s;
const A: s::Hash = [1; 32];
const B: s::Hash = [2; 32];
const C: s::Hash = [3; 32];
const D: s::Hash = [4; 32];
fn scope() -> s::Scope {
    s::Scope {
        workspace: A,
        project: B,
        policy: C,
        epoch: D,
    }
}
fn node() -> s::Node {
    r::sync_node(control::Session {
        peer: [5; 32],
        epoch: 2,
    })
}
fn file(root: &str, path: &str, hash: u8, bytes: u64) -> s::File {
    s::File {
        path: s::Path {
            root: root.into(),
            relative: path.into(),
        },
        sha256: [hash; 32],
        bytes,
        executable: false,
        encoding: s::Encoding::Utf8,
        line_endings: s::LineEndings::Lf,
    }
}
fn manifest(files: Vec<s::File>) -> s::Manifest {
    s::Manifest::new(vec!["src".into()], files, true).unwrap()
}
fn rev(seq: u64, parent: Option<s::Hash>, files: Vec<s::File>) -> s::Revision {
    s::Revision::new(scope(), seq, parent, [7; 32], manifest(files)).unwrap()
}
fn first() -> s::Revision {
    rev(
        1,
        None,
        vec![file("src", "a.rs", 8, 5), file("src", "b.rs", 8, 5)],
    )
}
fn mirror() -> s::Mirror {
    s::Mirror::new(scope(), node(), 0).unwrap()
}
fn stage(m: &mut s::Mirror, now: u64, r: s::Revision, delta: Option<&s::Delta>) -> s::Stage {
    m.stage(now, r, delta, delta.is_none(), 100).unwrap()
}
fn publish(m: &mut s::Mirror, now: u64, stage: s::Stage, manifest: s::Hash) {
    for (i, (sha256, bytes)) in m.missing(&stage).unwrap().into_iter().enumerate() {
        let mut evidence = [10; 32];
        evidence[..8].copy_from_slice(&(i as u64).to_be_bytes());
        m.observe_blob(
            now,
            s::BlobReceipt {
                stage: stage.clone(),
                sha256,
                bytes,
                evidence,
                scoped_verified: true,
            },
        )
        .unwrap();
    }
    m.publish(
        now,
        s::Publication {
            stage,
            manifest,
            evidence: [11; 32],
            committed_and_pinned: true,
        },
    )
    .unwrap();
}
fn initial(m: &mut s::Mirror) -> s::Revision {
    let a = first();
    let st = stage(m, 1, a.clone(), None);
    publish(m, 2, st, a.manifest().hash());
    a
}
fn pin(job: &str, r: &s::Revision) -> s::Pin {
    s::Pin {
        scope: scope(),
        node: node(),
        job: job.into(),
        revision: r.hash(),
        evidence: [12; 32],
        verified_overlay_and_pin: true,
    }
}
fn release(l: s::Lease) -> s::Release {
    s::Release {
        lease: l,
        evidence: [13; 32],
        resources_released: true,
    }
}

use ai_agent_core::{Proposal, Usage, tools::ToolKind};
use ai_domain::{ConversationId, EvidenceId, OwnerId, ProjectId, RunId, RunState, WorkspaceId};
use ai_node_agent::{control, remote_runner as r};
use ai_tool_broker::{Action, Decision, Policy, Rule, Scope};
use std::collections::BTreeSet;
fn control() -> (control::Coordinator, control::Session) {
    let mut c = control::Coordinator::new(control::Limits {
        peers: 3,
        pending: 2,
        routes_per_peer: 2,
        pairing_ttl: 20,
        heartbeat_ttl: 100,
        measurement_ttl: 20,
    })
    .unwrap();
    let p = c.begin_pairing([5; 32]).unwrap();
    c.confirm_pairing(p, [5; 32]).unwrap();
    let session = c.open_session([5; 32]).unwrap();
    c.heartbeat(
        session,
        control::Heartbeat {
            sequence: 1,
            metrics: None,
        },
    )
    .unwrap();
    assert_eq!(session.epoch, 2);
    (c, session)
}
fn job(session: control::Session, rev: &s::Revision) -> r::Job {
    r::Job {
        session,
        scope: Scope {
            owner: OwnerId::parse("owner").unwrap(),
            workspace: WorkspaceId::parse("ws").unwrap(),
            project: Some(ProjectId::parse("project").unwrap()),
            conversation: Some(ConversationId::parse("chat").unwrap()),
        },
        sync_scope: scope(),
        parent: RunId::parse("parent").unwrap(),
        run: RunId::parse("child").unwrap(),
        job: "job".into(),
        snapshot: rev.hash(),
        task: [20; 32],
        model: r::Model {
            weights: [21; 32],
            runtime: [22; 32],
            configuration: [23; 32],
            backend: r::Backend::Cpu,
            device: None,
        },
        policy_revision: C,
        reservation: [24; 32],
        budget: r::Budget {
            steps: 4,
            calls: 3,
            tokens: 100,
            repeats: 2,
            context: 40,
        },
        tools: BTreeSet::from([ToolKind::Read, ToolKind::Search]),
        deadline_ms: 80,
    }
}
fn live(j: &r::Job) -> r::Live {
    r::Live {
        job: j.clone(),
        evidence: [25; 32],
        observed_ms: 0,
        valid_until_ms: 60,
        authenticated: true,
        scope_mapping_verified: true,
        exact_model_available: true,
        reservation_active: true,
        read_only_isolation: true,
        offline_no_secrets: true,
    }
}
fn fixture() -> (
    r::Runner,
    control::Coordinator,
    s::Mirror,
    s::Revision,
    r::Job,
    r::Live,
) {
    let (c, session) = control();
    let mut m = mirror();
    let rev = initial(&mut m);
    let j = job(session, &rev);
    let l = live(&j);
    (r::Runner::new(session.peer).unwrap(), c, m, rev, j, l)
}
fn start(
    x: &mut r::Runner,
    c: &mut control::Coordinator,
    m: &mut s::Mirror,
    rev: &s::Revision,
    j: &r::Job,
    l: &r::Live,
) -> r::Start {
    x.start(3, c, m, j.clone(), l.clone(), pin(&j.job, rev), true)
        .unwrap()
}
fn ready(
    x: &mut r::Runner,
    c: &mut control::Coordinator,
    m: &mut s::Mirror,
    start: &r::Start,
    l: &r::Live,
) {
    x.ready(
        4,
        c,
        m,
        r::Ready {
            start: start.clone(),
            process: [26; 32],
            effective_model: start.job.model.clone(),
            evidence: [27; 32],
            process_and_isolation_verified: true,
        },
        l,
    )
    .unwrap();
}
fn cleanup(start: &r::Start) -> r::Cleanup {
    r::Cleanup {
        start: start.clone(),
        process: Some([26; 32]),
        evidence: [28; 32],
        pin_release: release(start.lease.clone()),
        tree_absent: true,
        reservation_released: true,
        effects_resolved: true,
    }
}
fn complete(
    x: &mut r::Runner,
    c: &mut control::Coordinator,
    m: &mut s::Mirror,
    start: &r::Start,
    l: &r::Live,
) {
    let t = x.begin_model(5, c, m, start, l, 10, 20).unwrap();
    x.submit_model(
        6,
        c,
        m,
        &t,
        l,
        Some(Usage {
            prompt_tokens: 10,
            output_tokens: 5,
        }),
        Proposal::Final("local result"),
    )
    .unwrap();
}
#[test]
fn actual_harness_finishes_only_after_release() {
    let (mut x, mut c, mut m, rev, j, l) = fixture();
    let s = start(&mut x, &mut c, &mut m, &rev, &j, &l);
    ready(&mut x, &mut c, &mut m, &s, &l);
    complete(&mut x, &mut c, &mut m, &s, &l);
    x.prepare_completion(6, &mut c, &mut m, &s, &l, [31; 32])
        .unwrap();
    let mut bad = cleanup(&s);
    bad.tree_absent = false;
    assert!(matches!(
        x.finish(7, &mut c, &mut m, bad),
        Err(r::Error::Evidence)
    ));
    assert_eq!(m.held(), vec![s.lease.clone()]);
    let record = x.finish(7, &mut c, &mut m, cleanup(&s)).unwrap();
    assert_eq!(record.final_state, RunState::Completed);
    assert_eq!(record.text.as_deref(), Some("local result"));
    assert_eq!(record.confirmed_tokens, 15);
    assert!(record.result_sha256.is_some());
    assert!(m.held().is_empty());
    assert!(x.status().is_none());
}
#[test]
fn unknown_model_or_unapproved_start_never_pins() {
    let (mut x, mut c, mut m, rev, j, mut l) = fixture();
    assert_eq!(
        x.start(
            3,
            &mut c,
            &mut m,
            j.clone(),
            l.clone(),
            pin("job", &rev),
            false
        ),
        Err(r::Error::Denied)
    );
    l.exact_model_available = false;
    assert_eq!(
        x.start(3, &mut c, &mut m, j, l, pin("job", &rev), true),
        Err(r::Error::Denied)
    );
    assert!(m.held().is_empty());
}
#[test]
fn read_only_rejects_write_and_wrong_epoch() {
    let (mut x, mut c, mut m, rev, mut j, _) = fixture();
    j.tools.insert(ToolKind::Replace);
    assert_eq!(
        x.start(
            3,
            &mut c,
            &mut m,
            j.clone(),
            live(&j),
            pin("job", &rev),
            true
        ),
        Err(r::Error::Invalid)
    );
    j.tools.remove(&ToolKind::Replace);
    j.session.epoch += 1;
    assert!(
        x.start(
            3,
            &mut c,
            &mut m,
            j.clone(),
            live(&j),
            pin("job", &rev),
            true
        )
        .is_err()
    );
    assert!(m.held().is_empty());
}
#[test]
fn effective_backend_mismatch_quarantines_start() {
    let (mut x, mut c, mut m, rev, j, l) = fixture();
    let s = start(&mut x, &mut c, &mut m, &rev, &j, &l);
    let mut model = j.model.clone();
    model.backend = r::Backend::Sycl;
    model.device = Some([30; 32]);
    assert_eq!(
        x.ready(
            4,
            &mut c,
            &mut m,
            r::Ready {
                start: s.clone(),
                process: [26; 32],
                effective_model: model,
                evidence: [27; 32],
                process_and_isolation_verified: true
            },
            &l
        ),
        Err(r::Error::Evidence)
    );
    assert_eq!(x.status().unwrap().phase, r::Phase::Unknown);
    let mut receipt = cleanup(&s);
    receipt.process = None;
    assert!(matches!(
        x.finish(5, &mut c, &mut m, receipt),
        Err(r::Error::Stale)
    ));
    assert_eq!(m.held().len(), 1);
    let mut wrong = cleanup(&s);
    wrong.process = Some([99; 32]);
    assert!(matches!(
        x.finish(5, &mut c, &mut m, wrong),
        Err(r::Error::Stale)
    ));
    let out = x.finish(5, &mut c, &mut m, cleanup(&s)).unwrap();
    assert_eq!(out.final_state, RunState::Interrupted);
    assert!(out.text.is_none());
}
#[test]
fn read_tool_runs_through_actual_harness_and_broker() {
    let (mut x, mut c, mut m, rev, j, l) = fixture();
    let s = start(&mut x, &mut c, &mut m, &rev, &j, &l);
    ready(&mut x, &mut c, &mut m, &s, &l);
    let t = x.begin_model(5, &mut c, &mut m, &s, &l, 10, 10).unwrap();
    x.submit_model(
        6,
        &mut c,
        &mut m,
        &t,
        &l,
        Some(Usage {
            prompt_tokens: 10,
            output_tokens: 5,
        }),
        Proposal::Tool(
            r#"{"tool":"read","arguments":{"path":"src/a.rs","start_line":1,"lines":1}}"#,
        ),
    )
    .unwrap();
    let p = Policy::new(vec![Rule {
        scope: j.scope.clone(),
        action: Action::Read,
        decision: Decision::Ask,
        fingerprint: None,
    }]);
    assert_eq!(x.evaluate(6, &mut c, &mut m, &s, &l, &p), Ok(Decision::Ask));
    let req = x.pending(&s).unwrap().unwrap().1.clone();
    let grant = p.approve(&req, 6, 9).unwrap();
    let i = x
        .authorize(6, &mut c, &mut m, &s, &l, &p, Some(grant), 6)
        .unwrap();
    let rec = r::ToolReceipt {
        intent: i,
        evidence: EvidenceId::parse("read-result").unwrap(),
        result_sha256: [30; 32],
        bytes: 5,
        read_only_verified: true,
    };
    x.observe(7, &mut c, &mut m, rec.clone(), &l).unwrap();
    assert_eq!(x.observe(7, &mut c, &mut m, rec, &l), Err(r::Error::Stale));
    let t = x.begin_model(8, &mut c, &mut m, &s, &l, 10, 10).unwrap();
    x.submit_model(
        9,
        &mut c,
        &mut m,
        &t,
        &l,
        Some(Usage {
            prompt_tokens: 10,
            output_tokens: 5,
        }),
        Proposal::Final("review"),
    )
    .unwrap();
    x.prepare_completion(9, &mut c, &mut m, &s, &l, [31; 32])
        .unwrap();
    let out = x.finish(10, &mut c, &mut m, cleanup(&s)).unwrap();
    assert_eq!(out.confirmed_tokens, 30);
    assert_eq!(out.tool_evidence.len(), 1);
    assert_eq!(out.artifacts[0].result_sha256, [30; 32]);
    assert_eq!(out.artifacts[0].bytes, 5);
}
#[test]
fn deadline_or_disconnect_suppresses_late_success() {
    let (mut x, mut c, mut m, rev, j, l) = fixture();
    let s = start(&mut x, &mut c, &mut m, &rev, &j, &l);
    ready(&mut x, &mut c, &mut m, &s, &l);
    complete(&mut x, &mut c, &mut m, &s, &l);
    c.disconnected(j.session).unwrap();
    x.advance(7, &mut c, &mut m).unwrap();
    assert_eq!(x.status().unwrap().phase, r::Phase::Unknown);
    let out = x.finish(8, &mut c, &mut m, cleanup(&s)).unwrap();
    assert_eq!(out.final_state, RunState::Interrupted);
    assert!(out.text.is_none());
}
#[test]
fn live_revocation_and_expiry_retain_pin_until_cleanup() {
    let (mut x, mut c, mut m, rev, j, mut l) = fixture();
    let s = start(&mut x, &mut c, &mut m, &rev, &j, &l);
    ready(&mut x, &mut c, &mut m, &s, &l);
    l.reservation_active = false;
    assert_eq!(
        x.begin_model(5, &mut c, &mut m, &s, &l, 10, 10),
        Err(r::Error::Denied)
    );
    assert_eq!(x.status().unwrap().phase, r::Phase::Stopping);
    assert_eq!(m.held().len(), 1);
    let out = x.finish(6, &mut c, &mut m, cleanup(&s)).unwrap();
    assert_eq!(out.final_state, RunState::Cancelled);
}
#[test]
fn same_observation_cannot_extend_deadline() {
    let (mut x, mut c, mut m, rev, j, mut l) = fixture();
    let s = start(&mut x, &mut c, &mut m, &rev, &j, &l);
    ready(&mut x, &mut c, &mut m, &s, &l);
    l.valid_until_ms = 70;
    assert_eq!(
        x.begin_model(5, &mut c, &mut m, &s, &l, 10, 10),
        Err(r::Error::Stale)
    );
    assert_eq!(x.status().unwrap().phase, r::Phase::Stopping);
}
#[test]
fn snapshot_pin_remains_exact_when_mirror_head_advances() {
    let (mut x, mut c, mut m, rev, j, l) = fixture();
    let s = start(&mut x, &mut c, &mut m, &rev, &j, &l);
    ready(&mut x, &mut c, &mut m, &s, &l);
    let b = super_revision(&rev);
    let delta = s::Delta::between(&rev, &b).unwrap();
    let st = stage(&mut m, 4, b.clone(), Some(&delta));
    publish(&mut m, 4, st, b.manifest().hash());
    complete(&mut x, &mut c, &mut m, &s, &l);
    x.prepare_completion(6, &mut c, &mut m, &s, &l, [31; 32])
        .unwrap();
    let out = x.finish(7, &mut c, &mut m, cleanup(&s)).unwrap();
    assert_eq!(out.start.job.snapshot, rev.hash());
    assert_ne!(out.start.job.snapshot, m.head().unwrap().hash());
}
fn super_revision(a: &s::Revision) -> s::Revision {
    rev(2, Some(a.hash()), vec![file("src", "a.rs", 8, 5)])
}
#[test]
fn context_and_token_budgets_are_enforced_by_harness() {
    let (mut x, mut c, mut m, rev, j, l) = fixture();
    let s = start(&mut x, &mut c, &mut m, &rev, &j, &l);
    ready(&mut x, &mut c, &mut m, &s, &l);
    assert_eq!(
        x.begin_model(5, &mut c, &mut m, &s, &l, 30, 20),
        Err(r::Error::Limit)
    );
    let t = x.begin_model(5, &mut c, &mut m, &s, &l, 10, 10).unwrap();
    assert!(
        x.submit_model(6, &mut c, &mut m, &t, &l, None, Proposal::Final("unknown"))
            .is_err()
    );
    let out = x.finish(7, &mut c, &mut m, cleanup(&s)).unwrap();
    assert_eq!(out.final_state, RunState::Failed);
    assert!(!out.usage_known);
    assert!(out.text.is_none());
}
#[test]
fn completed_run_and_reservation_cannot_be_replayed() {
    let (mut x, mut c, mut m, rev, j, l) = fixture();
    let s = start(&mut x, &mut c, &mut m, &rev, &j, &l);
    ready(&mut x, &mut c, &mut m, &s, &l);
    complete(&mut x, &mut c, &mut m, &s, &l);
    x.prepare_completion(6, &mut c, &mut m, &s, &l, [31; 32])
        .unwrap();
    x.finish(7, &mut c, &mut m, cleanup(&s)).unwrap();
    assert_eq!(
        x.start(8, &mut c, &mut m, j, l, pin("job", &rev), true),
        Err(r::Error::Stale)
    );
}

#[test]
fn completion_review_precedes_resource_release_and_binds_process() {
    let (mut x, mut c, mut m, rev, j, l) = fixture();
    let s = start(&mut x, &mut c, &mut m, &rev, &j, &l);
    ready(&mut x, &mut c, &mut m, &s, &l);
    complete(&mut x, &mut c, &mut m, &s, &l);
    assert!(matches!(
        x.finish(6, &mut c, &mut m, cleanup(&s)),
        Err(r::Error::State)
    ));
    let review = x
        .prepare_completion(6, &mut c, &mut m, &s, &l, [31; 32])
        .unwrap();
    let mut wrong = cleanup(&s);
    wrong.process = Some([99; 32]);
    assert!(matches!(
        x.finish(7, &mut c, &mut m, wrong),
        Err(r::Error::Stale)
    ));
    let out = x.finish(7, &mut c, &mut m, cleanup(&s)).unwrap();
    assert_eq!(out.completion, Some(review));
    assert_eq!(out.final_state, RunState::Completed);
}
#[test]
fn prepared_completion_invalidated_by_lost_peer_or_expired_live_receipt() {
    for lost in [true, false] {
        let (mut x, mut c, mut m, rev, j, l) = fixture();
        let s = start(&mut x, &mut c, &mut m, &rev, &j, &l);
        ready(&mut x, &mut c, &mut m, &s, &l);
        complete(&mut x, &mut c, &mut m, &s, &l);
        x.prepare_completion(6, &mut c, &mut m, &s, &l, [31; 32])
            .unwrap();
        let now = if lost {
            c.disconnected(j.session).unwrap();
            7
        } else {
            60
        };
        let out = x.finish(now, &mut c, &mut m, cleanup(&s)).unwrap();
        assert_ne!(out.final_state, RunState::Completed);
        assert!(out.completion.is_none());
        assert!(out.text.is_none());
    }
}
#[test]
fn cancel_after_completion_review_cannot_publish_success() {
    let (mut x, mut c, mut m, rev, j, l) = fixture();
    let s = start(&mut x, &mut c, &mut m, &rev, &j, &l);
    ready(&mut x, &mut c, &mut m, &s, &l);
    complete(&mut x, &mut c, &mut m, &s, &l);
    x.prepare_completion(6, &mut c, &mut m, &s, &l, [31; 32])
        .unwrap();
    x.cancel(7, &mut c, &mut m, &s).unwrap();
    let out = x.finish(8, &mut c, &mut m, cleanup(&s)).unwrap();
    assert_eq!(out.final_state, RunState::Cancelled);
    assert!(out.text.is_none());
}

#[cfg(unix)]
#[test]
fn prepared_job_uses_durable_workspace_and_fresh_admission() {
    use ai_workspace::sync::{blob_store::Store, journal::Journal, pipeline, snapshot::source::Source};
    use std::{collections::BTreeMap, fs, os::unix::fs::PermissionsExt};

    fn private() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        fs::set_permissions(d.path(), fs::Permissions::from_mode(0o700)).unwrap();
        d
    }
    let local = private();
    let storage = private();
    let records = private();
    let staging = private();
    fs::write(local.path().join("a.rs"), b"hello").unwrap();
    let source = Source::open(
        scope(), BTreeMap::from([("src".into(), local.path().to_path_buf())]), vec![], true,
    ).unwrap();
    let (mut c, session) = control();
    let mut m = mirror();
    let mut store = Store::open(storage.path(), scope(), node(), 1024, true).unwrap();
    let mut journal = Journal::open(records.path(), scope(), node()).unwrap();
    let capture = source.capture(None, [41; 32], true).unwrap();
    pipeline::publish_capture(
        &mut m, &mut store, &mut journal, &capture, staging.path(), 1, 100, [42; 32], true,
    ).unwrap();
    let rev = capture.revision();
    let j = job(session, rev);
    let l = live(&j);
    let mut x = r::Runner::new(session.peer).unwrap();

    let mut expired = x.prepare_job(2, &mut c, &mut m, &store, &journal, j.clone(), &l, staging.path(), true).unwrap();
    assert!(matches!(
        x.start_prepared(|| 60, &mut c, &mut m, &mut expired, l.clone(), pin(&j.job, rev), true),
        Err(r::PreparedError::Runner(r::Error::Stale))
    ));
    assert!(m.held().is_empty());
    assert!(matches!(
        x.start_prepared(|| 60, &mut c, &mut m, &mut expired, l.clone(), pin(&j.job, rev), true),
        Err(r::PreparedError::Runner(r::Error::Stale))
    ));
    expired.close().unwrap();

    let mut fresh = l.clone();
    fresh.observed_ms = 60;
    fresh.valid_until_ms = 79;
    fresh.evidence = [43; 32];
    let mut prepared = x.prepare_job(61, &mut c, &mut m, &store, &journal, j.clone(), &fresh, staging.path(), true).unwrap();
    assert_eq!(fs::read(prepared.path().unwrap().join("src/a.rs")).unwrap(), b"hello");
    assert!(m.held().is_empty());
    let mut wrong = pin(&j.job, rev);
    wrong.job = "other".into();
    assert!(matches!(
        x.start_prepared(|| 62, &mut c, &mut m, &mut prepared, fresh.clone(), wrong, true),
        Err(r::PreparedError::Runner(r::Error::Denied))
    ));
    let start = x.start_prepared(|| 62, &mut c, &mut m, &mut prepared, fresh.clone(), pin(&j.job, rev), true).unwrap();
    assert_eq!(start.lease.revision, rev.hash());
    assert_eq!(m.held(), vec![start.lease.clone()]);
    assert!(matches!(
        x.start_prepared(|| 63, &mut c, &mut m, &mut prepared, fresh, pin(&j.job, rev), true),
        Err(r::PreparedError::Runner(r::Error::Stale))
    ));
    assert!(prepared.path().is_none());
    assert!(matches!(prepared.close(), Err(r::PreparedError::Runner(r::Error::State))));
    let path = x.active_snapshot_path(&start).unwrap().to_path_buf();
    assert!(path.exists());
    x.cancel(63, &mut c, &mut m, &start).unwrap();
    let mut receipt = cleanup(&start);
    receipt.process = None;
    let mut invalid = receipt.clone();
    invalid.pin_release.evidence = [12; 32]; // original pin evidence
    assert!(matches!(x.finish(64, &mut c, &mut m, invalid), Err(r::Error::Mirror(s::Error::Evidence))));
    assert!(path.exists());
    assert_eq!(m.held(), vec![start.lease.clone()]);
    x.finish(64, &mut c, &mut m, receipt).unwrap();
    assert!(!path.exists());
    assert!(m.held().is_empty());
}
