#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_workspace::sync::{self as s, remote_tests as t};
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
    s::Node {
        id: [5; 32],
        epoch: [6; 32],
    }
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
#[test]
fn manifests_are_canonical_and_include_metadata() {
    let a = file("src", "a.rs", 8, 5);
    let b = file("src", "b.rs", 9, 2);
    assert_eq!(
        manifest(vec![a.clone(), b.clone()]),
        manifest(vec![b.clone(), a.clone()])
    );
    let mut changed = a.clone();
    changed.executable = true;
    assert_ne!(
        manifest(vec![a, b.clone()]).hash(),
        manifest(vec![changed, b]).hash()
    );
}
#[test]
fn incomplete_and_ambiguous_manifests_are_rejected() {
    assert_eq!(
        s::Manifest::new(vec!["src".into()], vec![], false),
        Err(s::Error::Evidence)
    );
    for paths in [
        vec!["../x"],
        vec![".env"],
        vec!["src/NUL.txt"],
        vec!["private.pem"],
        vec!["id_rsa"],
        vec!["a/x", "A/y"],
        vec!["a", "a/x"],
        vec!["x", "X"],
        vec!["é.rs"],
    ] {
        assert!(
            s::Manifest::new(
                vec!["src".into()],
                paths.into_iter().map(|p| file("src", p, 8, 1)).collect(),
                true
            )
            .is_err()
        );
    }
    assert!(s::Manifest::new(vec!["src".into(), "SRC".into()], vec![], true).is_err());
    assert!(
        s::Manifest::new(
            vec!["src".into()],
            vec![file("src", "a", 8, 1), file("src", "b", 8, 2)],
            true
        )
        .is_err()
    );
}
#[test]
fn delta_has_exact_tombstones_and_preconditions() {
    let a = first();
    let b = rev(
        2,
        Some(a.hash()),
        vec![file("src", "a.rs", 9, 6), file("src", "c.rs", 8, 5)],
    );
    let d = s::Delta::between(&a, &b).unwrap();
    assert_eq!(d.changes.len(), 3);
    assert!(matches!(d.changes[0], s::Change::Remove { .. }));
    d.check(&a, &b).unwrap();
    let mut wrong = d.clone();
    wrong.changes.pop();
    assert_eq!(wrong.check(&a, &b), Err(s::Error::Conflict));
}
#[test]
fn scoped_blob_receipts_and_publication_are_required() {
    let mut m = mirror();
    let a = first();
    let st = stage(&mut m, 1, a.clone(), None);
    assert_eq!(m.missing(&st).unwrap(), vec![([8; 32], 5)]);
    let p = s::Publication {
        stage: st.clone(),
        manifest: a.manifest().hash(),
        evidence: [11; 32],
        committed_and_pinned: true,
    };
    assert_eq!(m.publish(2, p.clone()), Err(s::Error::Evidence));
    assert!(m.head().is_none());
    let mut b = s::BlobReceipt {
        stage: st.clone(),
        sha256: [8; 32],
        bytes: 5,
        evidence: [10; 32],
        scoped_verified: false,
    };
    assert_eq!(m.observe_blob(2, b.clone()), Err(s::Error::Evidence));
    b.scoped_verified = true;
    let mut wrong = b.clone();
    wrong.stage.node.epoch = [9; 32];
    assert_eq!(m.observe_blob(2, wrong), Err(s::Error::Stale));
    m.observe_blob(2, b.clone()).unwrap();
    assert_eq!(m.observe_blob(2, b), Err(s::Error::Evidence));
    m.publish(2, p).unwrap();
    assert_eq!(m.head().unwrap().hash(), a.hash());
}
#[test]
fn gaps_require_explicit_full_rescan_and_old_head_remains_visible() {
    let mut m = mirror();
    let a = initial(&mut m);
    let b = rev(4, Some([99; 32]), vec![file("src", "new.rs", 9, 4)]);
    assert_eq!(
        m.stage(3, b.clone(), None, false, 100),
        Err(s::Error::Stale)
    );
    let st = stage(&mut m, 3, b.clone(), None);
    assert_eq!(m.head().unwrap().hash(), a.hash());
    publish(&mut m, 4, st, b.manifest().hash());
    assert_eq!(m.head().unwrap().hash(), b.hash());
    assert_eq!(m.stage(5, a, None, true, 100), Err(s::Error::Stale));
}
#[test]
fn expired_or_aborted_stage_never_changes_head() {
    let mut m = mirror();
    let a = initial(&mut m);
    let b = rev(2, Some(a.hash()), vec![]);
    let d = s::Delta::between(&a, &b).unwrap();
    let st = m.stage(3, b.clone(), Some(&d), false, 2).unwrap();
    m.advance(5).unwrap();
    assert_eq!(
        m.publish(
            5,
            s::Publication {
                stage: st.clone(),
                manifest: b.manifest().hash(),
                evidence: [11; 32],
                committed_and_pinned: true
            }
        ),
        Err(s::Error::State)
    );
    assert!(m.head().is_none());
    assert_eq!(m.uncertain_stage(), Some(&st));
    assert_eq!(
        m.stage(5, b.clone(), Some(&d), false, 100),
        Err(s::Error::State)
    );
    m.reconcile(
        5,
        s::Reconciliation {
            stage: st,
            evidence: [14; 32],
            resolution: s::Resolution::NotPublished,
            observed_head: Some(a.hash()),
            cleanup_confirmed: true,
        },
        true,
    )
    .unwrap();
    let st = stage(&mut m, 6, b, Some(&d));
    m.abort(&st).unwrap();
    assert!(m.head().is_none());
    m.reconcile(
        7,
        s::Reconciliation {
            stage: st,
            evidence: [15; 32],
            resolution: s::Resolution::NotPublished,
            observed_head: Some(a.hash()),
            cleanup_confirmed: true,
        },
        true,
    )
    .unwrap();
    assert_eq!(m.head().unwrap().hash(), a.hash());
}
#[test]
fn revision_lease_survives_head_change_and_expiry_until_release() {
    let mut m = mirror();
    let a = initial(&mut m);
    let l = m.pin(3, pin("job", &a), 10).unwrap();
    let b = rev(2, Some(a.hash()), vec![]);
    let d = s::Delta::between(&a, &b).unwrap();
    let st = stage(&mut m, 4, b.clone(), Some(&d));
    publish(&mut m, 5, st, b.manifest().hash());
    m.check_lease(&l).unwrap();
    assert_eq!(l.revision, a.hash());
    assert!(m.pin(6, pin("old", &a), 10).is_err());
    m.advance(13).unwrap();
    assert_eq!(m.stop_required(), vec![l.clone()]);
    assert_eq!(m.held(), vec![l.clone()]);
    let mut r = release(l.clone());
    r.resources_released = false;
    assert_eq!(m.release(14, r), Err(s::Error::Evidence));
    m.release(14, release(l)).unwrap();
    assert!(m.held().is_empty());
    assert_eq!(m.pin(15, pin("job", &b), 10), Err(s::Error::Stale));
}
#[test]
fn revoke_hides_head_and_preserves_outstanding_pins() {
    let mut m = mirror();
    let a = initial(&mut m);
    let l = m.pin(3, pin("job", &a), 10).unwrap();
    m.revoke();
    assert!(m.head().is_none());
    assert_eq!(m.check_lease(&l), Err(s::Error::Revoked));
    assert_eq!(m.stop_required(), vec![l.clone()]);
    assert_eq!(m.pin(4, pin("new", &a), 10), Err(s::Error::Revoked));
    m.release(4, release(l)).unwrap();
    assert!(m.held().is_empty());
}
fn profile() -> t::Profile {
    t::Profile {
        id: "cargo-test".into(),
        os: t::Os::Linux,
        arch: t::Arch::X86_64,
        executable: [20; 32],
        toolchain: [21; 32],
        lockfile: [22; 32],
        args: vec!["test".into(), "--locked".into()],
        cwd_root: "src".into(),
        cwd_relative: None,
        env_allowlist: vec!["CI".into()],
        timeout_ms: 30,
        ram_bytes: 1024,
        cpu_millis: 1000,
        disk_bytes: 4096,
        max_processes: 8,
    }
}
fn environment(p: &t::Profile) -> t::Environment {
    t::Environment {
        os: p.os,
        arch: p.arch,
        executable: p.executable,
        toolchain: p.toolchain,
        lockfile: p.lockfile,
        configuration: [23; 32],
        evidence: [24; 32],
        isolation_verified: true,
        offline_verified: true,
        resources_reserved: true,
    }
}
fn job(m: &mut s::Mirror, r: &s::Revision) -> t::Job {
    let p = profile();
    t::Job::start(
        m,
        3,
        &p,
        p.fingerprint().unwrap(),
        true,
        &environment(&p),
        pin("test", &r),
    )
    .unwrap()
}
fn report(j: &t::Job) -> t::Report {
    t::Report {
        start: j.dispatch().clone(),
        evidence: [25; 32],
        termination: t::Termination::Exit(0),
        duration_ms: 2,
        counts: Some(t::Counts {
            passed: 2,
            failed: 0,
            skipped: 0,
        }),
        logs: None,
        junit: None,
        coverage: None,
    }
}
#[test]
fn remote_test_profile_rejects_wrong_os_and_unapproved_changes() {
    let mut m = mirror();
    let a = initial(&mut m);
    let mut p = profile();
    let approved = p.fingerprint().unwrap();
    let mut e = environment(&p);
    e.os = t::Os::Windows;
    assert!(matches!(
        t::Job::start(&mut m, 3, &p, approved, true, &e, pin("test", &a)),
        Err(s::Error::Evidence)
    ));
    p.args.push("--release".into());
    assert!(matches!(
        t::Job::start(
            &mut m,
            3,
            &p,
            approved,
            true,
            &environment(&p),
            pin("test", &a)
        ),
        Err(s::Error::Evidence)
    ));
    p.env_allowlist = vec!["API_KEY".into()];
    assert!(p.fingerprint().is_err());
    assert!(m.held().is_empty());
}
#[test]
fn success_on_previous_revision_is_stale_not_current() {
    let mut m = mirror();
    let a = initial(&mut m);
    let mut j = job(&mut m, &a);
    let b = rev(2, Some(a.hash()), vec![file("src", "new.rs", 9, 3)]);
    let d = s::Delta::between(&a, &b).unwrap();
    let st = stage(&mut m, 4, b.clone(), Some(&d));
    publish(&mut m, 5, st, b.manifest().hash());
    let r = report(&j);
    let cleanup = release(j.dispatch().lease.clone());
    j.finish(&mut m, 6, r, cleanup).unwrap();
    let v = j.view(&m, Some(&b)).unwrap();
    assert_eq!(v.outcome, t::Outcome::Success);
    assert!(v.stale);
    assert!(!v.certifies_current);
    assert_eq!(v.tested, a.hash());
    assert_eq!(v.current, Some(b.hash()));
}
#[test]
fn result_staleness_is_recomputed_after_completion() {
    let mut m = mirror();
    let a = initial(&mut m);
    let mut j = job(&mut m, &a);
    let r = report(&j);
    let cleanup = release(j.dispatch().lease.clone());
    j.finish(&mut m, 5, r, cleanup).unwrap();
    assert!(j.view(&m, Some(&a)).unwrap().certifies_current);
    let b = rev(2, Some(a.hash()), vec![]);
    let d = s::Delta::between(&a, &b).unwrap();
    let st = stage(&mut m, 6, b.clone(), Some(&d));
    publish(&mut m, 7, st, b.manifest().hash());
    assert!(j.view(&m, Some(&b)).unwrap().stale);
    // A conflicting authority observation cannot certify the old revision.
    let conflicting = j.view(&m, Some(&a)).unwrap();
    assert_eq!(conflicting.mirror_head, Some(b.hash()));
    assert_eq!(conflicting.current, Some(a.hash()));
    assert!(!conflicting.certifies_current);
}
#[test]
fn exit_zero_without_executed_tests_is_inconclusive() {
    for counts in [
        None,
        Some(t::Counts {
            passed: 0,
            failed: 0,
            skipped: 5,
        }),
    ] {
        let mut m = mirror();
        let a = initial(&mut m);
        let mut j = job(&mut m, &a);
        let mut r = report(&j);
        r.counts = counts;
        let cleanup = release(j.dispatch().lease.clone());
        j.finish(&mut m, 5, r, cleanup).unwrap();
        assert_eq!(
            j.view(&m, Some(&a)).unwrap().outcome,
            t::Outcome::Inconclusive
        );
    }
}
#[test]
fn cancel_or_lost_and_late_success_never_certify() {
    for lost in [false, true] {
        let mut m = mirror();
        let a = initial(&mut m);
        let mut j = job(&mut m, &a);
        if lost {
            j.lost().unwrap();
        } else {
            j.cancel().unwrap();
        }
        let r = report(&j);
        let mut cleanup = release(j.dispatch().lease.clone());
        cleanup.resources_released = false;
        assert_eq!(
            j.finish(&mut m, 5, r.clone(), cleanup),
            Err(s::Error::Evidence)
        );
        assert_eq!(m.held().len(), 1);
        let cleanup = release(j.dispatch().lease.clone());
        j.finish(&mut m, 5, r, cleanup).unwrap();
        assert_eq!(
            j.view(&m, Some(&a)).unwrap().outcome,
            t::Outcome::Inconclusive
        );
    }
}
#[test]
fn mismatched_report_and_oversized_output_do_not_release() {
    let mut m = mirror();
    let a = initial(&mut m);
    let mut j = job(&mut m, &a);
    let mut r = report(&j);
    r.start.environment = [99; 32];
    let cleanup = release(j.dispatch().lease.clone());
    assert_eq!(
        j.finish(&mut m, 5, r, cleanup.clone()),
        Err(s::Error::Evidence)
    );
    let mut r = report(&j);
    r.logs = Some(t::Artifact {
        sha256: [30; 32],
        bytes: 9 * 1024 * 1024,
    });
    assert_eq!(j.finish(&mut m, 5, r, cleanup), Err(s::Error::Limit));
    assert_eq!(m.held().len(), 1);
}

#[test]
fn authoritative_head_not_worker_mirror_controls_freshness() {
    let mut m = mirror();
    let a = initial(&mut m);
    let mut j = job(&mut m, &a);
    let r = report(&j);
    let cleanup = release(j.dispatch().lease.clone());
    j.finish(&mut m, 5, r, cleanup).unwrap();
    let b = rev(2, Some(a.hash()), vec![]);
    let v = j.view(&m, Some(&b)).unwrap();
    assert_eq!(v.mirror_head, Some(a.hash()));
    assert!(v.stale);
    assert!(!v.certifies_current);
    let v = j.view(&m, None).unwrap();
    assert!(!v.authoritative_head_known);
    assert!(!v.certifies_current);
}
#[test]
fn interrupted_publication_requires_exact_reconciliation() {
    let mut m = mirror();
    let a = initial(&mut m);
    let b = rev(2, Some(a.hash()), vec![]);
    let d = s::Delta::between(&a, &b).unwrap();
    let st = stage(&mut m, 3, b.clone(), Some(&d));
    m.abort(&st).unwrap();
    assert!(m.head().is_none());
    assert!(m.pin(4, pin("test", &a), 10).is_err());
    let mut r = s::Reconciliation {
        stage: st,
        evidence: [14; 32],
        resolution: s::Resolution::Published,
        observed_head: Some(a.hash()),
        cleanup_confirmed: true,
    };
    assert_eq!(m.reconcile(4, r.clone(), true), Err(s::Error::Evidence));
    r.observed_head = Some(b.hash());
    assert_eq!(m.reconcile(4, r.clone(), false), Err(s::Error::Evidence));
    m.reconcile(4, r, true).unwrap();
    assert_eq!(m.head().unwrap().hash(), b.hash());
}
#[test]
fn rebuilt_mirror_rejects_old_stage_and_lease() {
    let mut m = mirror();
    let a = initial(&mut m);
    let old = m.pin(3, pin("test", &a), 10).unwrap();
    let mut next = mirror();
    let st = stage(&mut next, 1, a.clone(), None);
    publish(&mut next, 2, st, a.manifest().hash());
    let new = next.pin(3, pin("test", &a), 10).unwrap();
    assert_ne!(old.incarnation, new.incarnation);
    assert_eq!(next.release(4, release(old)), Err(s::Error::Stale));
    assert_eq!(next.held(), vec![new]);
}

#[test]
fn artifact_reports_cannot_bypass_verified_bytes() {
    use sha2::{Digest, Sha256};
    use t::artifacts::{Kind, Receiver};
    let mut m = mirror();
    let a = initial(&mut m);
    let mut j = job(&mut m, &a);
    let mut r = report(&j);
    let bytes = b"test logs";
    let digest: s::Hash = Sha256::digest(bytes).into();
    r.logs = Some(t::Artifact {
        sha256: digest,
        bytes: bytes.len() as u64,
    });
    let cleanup = release(j.dispatch().lease.clone());
    assert_eq!(
        j.finish(&mut m, 5, r.clone(), cleanup.clone()),
        Err(s::Error::Evidence)
    );
    assert_eq!(m.held().len(), 1);
    let mut rx = Receiver::new(j.dispatch(), true).unwrap();
    rx.begin(j.dispatch(), Kind::Logs, true).unwrap();
    rx.append(j.dispatch(), Kind::Logs, 0, bytes, digest, true)
        .unwrap();
    let package = rx.seal(&r, true).unwrap();
    let mut wrong = r.clone();
    wrong.logs = Some(t::Artifact {
        sha256: [99; 32],
        bytes: bytes.len() as u64,
    });
    assert_eq!(
        j.finish_verified(&mut m, 5, wrong, cleanup.clone(), &package),
        Err(s::Error::Evidence)
    );
    assert_eq!(m.held().len(), 1);
    j.finish_verified(&mut m, 5, r, cleanup, &package).unwrap();
    assert!(m.held().is_empty());
    assert!(j.view(&m, Some(&a)).unwrap().certifies_current);
}
#[cfg(unix)]
#[test]
fn durable_result_completion_requires_exact_sealed_report() {
    use sha2::{Digest, Sha256};
    use std::{fs, os::unix::fs::PermissionsExt};
    use t::artifacts::{
        Kind, Receiver,
        durable::{Store, StoreError},
    };
    let root = tempfile::tempdir().unwrap();
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let mut m = mirror();
    let a = initial(&mut m);
    let mut j = job(&mut m, &a);
    let mut r = report(&j);
    let bytes = b"test logs";
    let digest: s::Hash = Sha256::digest(bytes).into();
    r.logs = Some(t::Artifact {
        sha256: digest,
        bytes: bytes.len() as u64,
    });
    let cleanup = release(j.dispatch().lease.clone());
    let mut store = Store::open(root.path(), true).unwrap();
    assert!(matches!(
        j.finish_durable(&mut m, 5, r.clone(), cleanup.clone(), &store, true),
        Err(StoreError::Protocol(s::Error::Evidence))
    ));
    let mut rx = Receiver::new(j.dispatch(), true).unwrap();
    rx.begin(j.dispatch(), Kind::Logs, true).unwrap();
    rx.append(j.dispatch(), Kind::Logs, 0, bytes, digest, true)
        .unwrap();
    store.save(&rx, j.dispatch(), true).unwrap();
    assert!(matches!(
        j.finish_durable(&mut m, 5, r.clone(), cleanup.clone(), &store, true),
        Err(StoreError::Conflict)
    ));
    let package = rx.seal(&r, true).unwrap();
    store.seal(&package, &r, true).unwrap();
    drop(store);
    let store = Store::open(root.path(), true).unwrap();
    assert!(matches!(
        j.finish_durable(&mut m, 5, r.clone(), cleanup.clone(), &store, false),
        Err(StoreError::Protocol(s::Error::Scope))
    ));
    let mut wrong = r.clone();
    wrong.evidence = [98; 32];
    assert!(matches!(
        j.finish_durable(&mut m, 5, wrong, cleanup.clone(), &store, true),
        Err(StoreError::Conflict)
    ));
    assert_eq!(m.held().len(), 1);
    j.cancel().unwrap();
    j.finish_durable(&mut m, 5, r.clone(), cleanup, &store, true)
        .unwrap();
    assert!(m.held().is_empty());
    assert_eq!(
        j.view(&m, Some(&a)).unwrap().outcome,
        t::Outcome::Inconclusive
    );
    assert!(!j.view(&m, Some(&a)).unwrap().certifies_current);
    assert!(store.load(&r, true).unwrap().is_some());
}
