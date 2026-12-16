use ai_workspace::sync::{
    BlobReceipt, Encoding, Error, File, Hash, LineEndings, Manifest, Mirror, Node, Path,
    Publication, Revision, Scope, Stage,
    snapshot::{self, BlobSource, SnapshotError},
};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs};
fn ok<T, E: std::fmt::Debug>(r: Result<T, E>) -> T {
    match r {
        Ok(v) => v,
        Err(e) => panic!("unexpected failure: {e:?}"),
    }
}
fn hash(bytes: &[u8]) -> Hash {
    Sha256::digest(bytes).into()
}
fn scope() -> Scope {
    Scope {
        workspace: [1; 32],
        project: [2; 32],
        policy: [3; 32],
        epoch: [4; 32],
    }
}
fn file(root: &str, path: &str, bytes: &[u8]) -> File {
    File {
        path: Path {
            root: root.into(),
            relative: path.into(),
        },
        sha256: hash(bytes),
        bytes: bytes.len() as u64,
        executable: false,
        encoding: Encoding::Binary,
        line_endings: LineEndings::Unknown,
    }
}
struct Source {
    scope: Scope,
    blobs: BTreeMap<Hash, Vec<u8>>,
    reads: usize,
}
impl BlobSource for Source {
    fn read_blob(&mut self, scope: &Scope, hash: Hash, _bytes: u64) -> snapshot::Result<Vec<u8>> {
        if scope != &self.scope {
            return Err(Error::Scope.into());
        }
        self.reads += 1;
        self.blobs
            .get(&hash)
            .cloned()
            .ok_or_else(|| Error::Evidence.into())
    }
}
fn fixture(files: Vec<File>) -> (Mirror, Revision, Stage, Source) {
    let revision = ok(Revision::new(
        scope(),
        1,
        None,
        [5; 32],
        ok(Manifest::new(
            vec!["code".into(), "empty".into()],
            files,
            true,
        )),
    ));
    let mut mirror = ok(Mirror::new(
        scope(),
        Node {
            id: [6; 32],
            epoch: [7; 32],
        },
        0,
    ));
    let stage = ok(mirror.stage(0, revision.clone(), None, true, 100));
    let source = Source {
        scope: scope(),
        blobs: BTreeMap::from([(hash(b"abc"), b"abc".to_vec())]),
        reads: 0,
    };
    (mirror, revision, stage, source)
}
fn receipts(m: &mut Mirror, stage: &Stage) {
    for (i, (sha256, bytes)) in ok(m.missing(stage)).into_iter().enumerate() {
        let mut evidence = [8; 32];
        evidence[..8].copy_from_slice(&(i as u64).to_be_bytes());
        ok(m.observe_blob(
            1,
            BlobReceipt {
                stage: stage.clone(),
                sha256,
                bytes,
                evidence,
                scoped_verified: true,
            },
        ));
    }
}
fn dir() -> tempfile::TempDir {
    let d = ok(tempfile::tempdir());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ok(fs::set_permissions(
            d.path(),
            fs::Permissions::from_mode(0o700),
        ));
    }
    d
}
#[test]
fn materializes_multiple_roots_and_independent_overlay() {
    let parent = dir();
    let (mut m, rev, stage, mut source) = fixture(vec![
        file("code", "src/a", b"abc"),
        file("code", "b", b"abc"),
    ]);
    receipts(&mut m, &stage);
    let snap = ok(snapshot::prepare_stage(
        &mut m,
        2,
        &stage,
        parent.path(),
        &mut source,
    ));
    assert_eq!(snap.revision().hash(), rev.hash());
    assert_eq!(ok(fs::read(snap.path().join("code/src/a"))), b"abc");
    assert!(snap.path().join("empty").is_dir());
    ok(snap.verify());
    assert!(m.head().is_none()); // Copy is not publication.
    ok(m.publish(
        3,
        Publication {
            stage,
            manifest: rev.manifest().hash(),
            evidence: [9; 32],
            committed_and_pinned: true,
        },
    ));
    let overlay = ok(snapshot::prepare_overlay(
        &mut m,
        4,
        rev.hash(),
        parent.path(),
        &mut source,
    ));
    assert_ne!(overlay.path(), snap.path());
    ok(fs::write(overlay.path().join("code/src/a"), b"new"));
    assert!(matches!(overlay.verify(), Err(SnapshotError::Integrity)));
    ok(snap.verify());
    ok(overlay.close());
    ok(snap.close());
}
#[test]
fn missing_receipt_and_expiry_prevent_reads() {
    let parent = dir();
    let (mut m, _, stage, mut source) = fixture(vec![file("code", "a", b"abc")]);
    assert!(matches!(
        snapshot::prepare_stage(&mut m, 1, &stage, parent.path(), &mut source),
        Err(SnapshotError::Protocol(Error::Evidence))
    ));
    receipts(&mut m, &stage);
    assert!(matches!(
        snapshot::prepare_stage(&mut m, 100, &stage, parent.path(), &mut source),
        Err(SnapshotError::Protocol(Error::State))
    ));
    assert_eq!(source.reads, 0);
}
#[test]
fn corrupted_blob_is_not_materialized() {
    let parent = dir();
    let (mut m, _, stage, mut source) = fixture(vec![file("code", "a", b"abc")]);
    receipts(&mut m, &stage);
    source.blobs.insert(hash(b"abc"), b"xyz".to_vec());
    assert!(matches!(
        snapshot::prepare_stage(&mut m, 2, &stage, parent.path(), &mut source),
        Err(SnapshotError::Integrity)
    ));
    assert_eq!(ok(fs::read_dir(parent.path())).count(), 0);
}
#[test]
fn scope_and_metadata_mismatch_fail_closed() {
    let parent = dir();
    let mut f = file("code", "a", b"abc");
    f.encoding = Encoding::Utf8;
    f.line_endings = LineEndings::Crlf;
    let (mut m, _, stage, mut source) = fixture(vec![f]);
    receipts(&mut m, &stage);
    source.scope.project = [99; 32];
    assert!(matches!(
        snapshot::prepare_stage(&mut m, 2, &stage, parent.path(), &mut source),
        Err(SnapshotError::Protocol(Error::Scope))
    ));
    source.scope = scope();
    assert!(matches!(
        snapshot::prepare_stage(&mut m, 3, &stage, parent.path(), &mut source),
        Err(SnapshotError::Integrity)
    ));
}
#[test]
fn unexpected_and_missing_files_are_detected() {
    let parent = dir();
    let (mut m, _, stage, mut source) = fixture(vec![file("code", "a", b"abc")]);
    receipts(&mut m, &stage);
    let snap = ok(snapshot::prepare_stage(
        &mut m,
        2,
        &stage,
        parent.path(),
        &mut source,
    ));
    ok(fs::write(snap.path().join("code/extra"), b"x"));
    assert!(matches!(snap.verify(), Err(SnapshotError::Integrity)));
    ok(fs::remove_file(snap.path().join("code/extra")));
    ok(fs::remove_file(snap.path().join("code/a")));
    assert!(matches!(snap.verify(), Err(SnapshotError::Integrity)));
}
#[cfg(unix)]
#[test]
fn executable_mode_and_link_rejection() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let parent = dir();
    let mut f = file("code", "a", b"abc");
    f.executable = true;
    let (mut m, _, stage, mut source) = fixture(vec![f]);
    receipts(&mut m, &stage);
    let snap = ok(snapshot::prepare_stage(
        &mut m,
        2,
        &stage,
        parent.path(),
        &mut source,
    ));
    let path = snap.path().join("code/a");
    assert_eq!(ok(fs::metadata(&path)).permissions().mode() & 0o777, 0o700);
    ok(fs::remove_file(&path));
    let outside = parent.path().join("outside");
    ok(fs::write(&outside, b"abc"));
    ok(symlink(&outside, &path));
    assert!(matches!(
        snap.verify(),
        Err(SnapshotError::Storage(ai_workspace::Error::UnsafePath))
    ));
    assert_eq!(ok(fs::read(outside)), b"abc");
}

fn pinned_overlay(
    parent: &std::path::Path,
) -> (
    Mirror,
    Revision,
    ai_workspace::sync::Lease,
    snapshot::Snapshot,
    Source,
) {
    use ai_workspace::sync::Pin;
    let (mut m, rev, stage, mut source) =
        fixture(vec![file("code", "a", b"abc"), file("code", "b", b"abc")]);
    receipts(&mut m, &stage);
    ok(m.publish(
        3,
        Publication {
            stage: stage.clone(),
            manifest: rev.manifest().hash(),
            evidence: [9; 32],
            committed_and_pinned: true,
        },
    ));
    let overlay = ok(snapshot::prepare_overlay(
        &mut m,
        4,
        rev.hash(),
        parent,
        &mut source,
    ));
    let lease = ok(m.pin(
        5,
        Pin {
            scope: scope(),
            node: stage.node,
            job: "job".into(),
            revision: rev.hash(),
            evidence: [10; 32],
            verified_overlay_and_pin: true,
        },
        90,
    ));
    (m, rev, lease, overlay, source)
}
#[test]
fn overlay_capture_and_candidate_preserve_base_and_exclude_outputs() {
    use snapshot::overlay::{Rules, capture};
    let parent = dir();
    let (mut m, base, lease, overlay, mut source) = pinned_overlay(parent.path());
    ok(fs::write(overlay.path().join("code/a"), b"new"));
    ok(fs::remove_file(overlay.path().join("code/b")));
    ok(fs::write(overlay.path().join("code/c"), b"added"));
    ok(fs::write(overlay.path().join("code/.env"), b"secret"));
    ok(fs::create_dir(overlay.path().join("code/generated")));
    ok(fs::write(
        overlay.path().join("code/generated/out"),
        b"ignored",
    ));
    let rules = ok(Rules::new(
        &base,
        vec![Path {
            root: "code".into(),
            relative: "generated".into(),
        }],
    ));
    let bundle = ok(capture(&mut m, 6, &lease, &overlay, &rules, [11; 32], true));
    assert_eq!(bundle.delta().changes.len(), 3);
    assert_eq!(
        ok(bundle.changed_blob(&scope(), hash(b"new"))),
        Some(b"new".as_slice())
    );
    assert_eq!(ok(bundle.changed_blob(&scope(), hash(b"secret"))), None);
    assert_eq!(ok(bundle.changed_blob(&scope(), hash(b"abc"))), None);
    assert_eq!(bundle.revision().manifest().files().count(), 2);
    let candidate = ok(bundle.prepare_candidate(
        &base,
        &base,
        base.hash(),
        [12; 32],
        true,
        parent.path(),
        &mut source,
    ));
    assert_eq!(ok(fs::read(candidate.path().join("code/a"))), b"new");
    assert!(!candidate.path().join("code/b").exists());
    assert_eq!(ok(fs::read(candidate.path().join("code/c"))), b"added");
    ok(candidate.verify());
    assert_eq!(m.head().map(Revision::hash), Some(base.hash()));
}
#[test]
fn overlay_rule_cannot_hide_tracked_file_and_capture_requires_live_lease() {
    use snapshot::overlay::{Rules, capture};
    let parent = dir();
    let (mut m, base, lease, overlay, _) = pinned_overlay(parent.path());
    assert!(matches!(
        Rules::new(
            &base,
            vec![Path {
                root: "code".into(),
                relative: "A".into()
            }]
        ),
        Err(SnapshotError::Protocol(Error::Conflict))
    ));
    let rules = ok(Rules::new(&base, vec![]));
    assert!(matches!(
        capture(&mut m, 6, &lease, &overlay, &rules, [11; 32], false),
        Err(SnapshotError::Protocol(Error::Scope))
    ));
    assert!(matches!(
        capture(&mut m, 95, &lease, &overlay, &rules, [11; 32], true),
        Err(SnapshotError::Protocol(Error::Stale))
    ));
}
#[test]
fn overlay_candidate_requires_approval_and_exact_current_revision() {
    use snapshot::overlay::{Rules, capture};
    let parent = dir();
    let (mut m, base, lease, overlay, mut source) = pinned_overlay(parent.path());
    ok(fs::write(overlay.path().join("code/a"), b"remote"));
    let rules = ok(Rules::new(&base, vec![]));
    let bundle = ok(capture(&mut m, 6, &lease, &overlay, &rules, [11; 32], true));
    assert!(matches!(
        bundle.prepare_candidate(
            &base,
            &base,
            base.hash(),
            [12; 32],
            false,
            parent.path(),
            &mut source
        ),
        Err(SnapshotError::Protocol(Error::Scope))
    ));
    assert!(matches!(
        bundle.prepare_candidate(
            &base,
            &base,
            [99; 32],
            [12; 32],
            true,
            parent.path(),
            &mut source
        ),
        Err(SnapshotError::Protocol(Error::Stale))
    ));
    let current = ok(Revision::new(
        scope(),
        2,
        Some(base.hash()),
        [13; 32],
        ok(Manifest::new(
            base.manifest().roots().to_vec(),
            vec![file("code", "a", b"local"), file("code", "b", b"abc")],
            true,
        )),
    ));
    assert!(matches!(
        bundle.prepare_candidate(
            &base,
            &current,
            current.hash(),
            [12; 32],
            true,
            parent.path(),
            &mut source
        ),
        Err(SnapshotError::Protocol(Error::Conflict))
    ));
    assert!(matches!(
        bundle.changed_blob(
            &Scope {
                project: [99; 32],
                ..scope()
            },
            hash(b"remote")
        ),
        Err(SnapshotError::Protocol(Error::Scope))
    ));
}
#[test]
fn unchanged_overlay_preserves_original_metadata() {
    use snapshot::overlay::{Rules, capture};
    let parent = dir();
    let (mut m, base, lease, overlay, _) = pinned_overlay(parent.path());
    let rules = ok(Rules::new(&base, vec![]));
    let bundle = ok(capture(&mut m, 6, &lease, &overlay, &rules, [11; 32], true));
    assert!(bundle.delta().changes.is_empty());
    assert_eq!(bundle.revision().manifest(), base.manifest());
}
#[test]
fn root_names_must_be_portable() {
    assert!(matches!(
        Manifest::new(vec!["CON".into()], vec![], true),
        Err(Error::Path)
    ));
    assert!(matches!(
        Manifest::new(vec!["target".into()], vec![], true),
        Err(Error::Path)
    ));
}
#[cfg(unix)]
#[test]
fn overlay_capture_rejects_link_and_missing_root() {
    use snapshot::overlay::{Rules, capture};
    use std::os::unix::fs::symlink;
    let parent = dir();
    let (mut m, base, lease, overlay, _) = pinned_overlay(parent.path());
    let rules = ok(Rules::new(&base, vec![]));
    let outside = parent.path().join("outside");
    ok(fs::write(&outside, b"private"));
    ok(symlink(&outside, overlay.path().join("code/link")));
    assert!(matches!(
        capture(&mut m, 6, &lease, &overlay, &rules, [11; 32], true),
        Err(SnapshotError::Storage(ai_workspace::Error::UnsafePath))
    ));
    ok(fs::remove_file(overlay.path().join("code/link")));
    ok(fs::remove_dir(overlay.path().join("empty")));
    assert!(matches!(
        capture(&mut m, 7, &lease, &overlay, &rules, [11; 32], true),
        Err(SnapshotError::Protocol(Error::Conflict))
    ));
}

#[cfg(unix)]
#[test]
fn journal_publication_recovery_and_stale_precondition() {
    use ai_workspace::sync::journal::{Journal, JournalError};
    let parent = dir();
    let control = dir();
    let (mut m, rev, stage, mut source) = fixture(vec![file("code", "a", b"abc")]);
    receipts(&mut m, &stage);
    let snap = ok(snapshot::prepare_stage(
        &mut m,
        2,
        &stage,
        parent.path(),
        &mut source,
    ));
    let mut journal = ok(Journal::open(control.path(), scope(), stage.node.clone()));
    assert!(matches!(
        journal.commit(&mut m, 3, &stage, &snap, None, [9; 32], false),
        Err(JournalError::Protocol(Error::Evidence))
    ));
    assert!(matches!(
        journal.commit(&mut m, 4, &stage, &snap, Some([99; 32]), [9; 32], true),
        Err(JournalError::Protocol(Error::Stale))
    ));
    let observed = ok(journal.commit(&mut m, 5, &stage, &snap, None, [9; 32], true));
    assert_eq!(observed.revision(), &rev);
    assert!(m.head().is_none());
    ok(m.publish(
        6,
        Publication {
            stage: stage.clone(),
            manifest: rev.manifest().hash(),
            evidence: [9; 32],
            committed_and_pinned: true,
        },
    ));
    let next = ok(Revision::new(
        scope(),
        2,
        Some(rev.hash()),
        [11; 32],
        rev.manifest().clone(),
    ));
    let delta = ok(ai_workspace::sync::Delta::between(&rev, &next));
    let stage2 = ok(m.stage(7, next.clone(), Some(&delta), false, 100));
    receipts_at(&mut m, &stage2, 8);
    let snap2 = ok(snapshot::prepare_stage(
        &mut m,
        9,
        &stage2,
        parent.path(),
        &mut source,
    ));
    assert_eq!(
        ok(journal.commit(
            &mut m,
            10,
            &stage2,
            &snap2,
            Some(rev.hash()),
            [12; 32],
            true
        ))
        .revision(),
        &next
    );
    drop(journal);
    let journal = ok(Journal::open(control.path(), scope(), stage.node.clone()));
    let mut fresh = ok(Mirror::new(scope(), stage.node, 0));
    assert!(matches!(
        journal.recover_head(&mut fresh, 1, next.hash(), false, true),
        Err(JournalError::Protocol(Error::Evidence))
    ));
    assert!(matches!(
        journal.recover_head(&mut fresh, 2, rev.hash(), true, true),
        Err(JournalError::Protocol(Error::Stale))
    ));
    ok(journal.recover_head(&mut fresh, 3, next.hash(), true, true));
    assert_eq!(fresh.head(), Some(&next));
    assert!(fresh.held().is_empty());
}
#[cfg(unix)]
fn receipts_at(m: &mut Mirror, stage: &Stage, now: u64) {
    for (i, (sha256, bytes)) in ok(m.missing(stage)).into_iter().enumerate() {
        let mut evidence = [13; 32];
        evidence[..8].copy_from_slice(&(i as u64).to_be_bytes());
        ok(m.observe_blob(
            now,
            BlobReceipt {
                stage: stage.clone(),
                sha256,
                bytes,
                evidence,
                scoped_verified: true,
            },
        ));
    }
}
#[cfg(unix)]
#[test]
fn journal_rejects_corruption_wrong_scope_and_modified_snapshot() {
    use ai_workspace::sync::journal::{Journal, JournalError};
    let parent = dir();
    let control = dir();
    let (mut m, rev, stage, mut source) = fixture(vec![file("code", "a", b"abc")]);
    receipts(&mut m, &stage);
    let snap = ok(snapshot::prepare_stage(
        &mut m,
        2,
        &stage,
        parent.path(),
        &mut source,
    ));
    let mut journal = ok(Journal::open(control.path(), scope(), stage.node.clone()));
    ok(fs::write(snap.path().join("code/a"), b"bad"));
    assert!(matches!(
        journal.commit(&mut m, 3, &stage, &snap, None, [9; 32], true),
        Err(JournalError::Snapshot(SnapshotError::Integrity))
    ));
    ok(fs::write(snap.path().join("code/a"), b"abc"));
    assert_eq!(
        ok(journal.commit(&mut m, 4, &stage, &snap, None, [9; 32], true)).revision(),
        &rev
    );
    drop(journal);
    assert!(matches!(
        Journal::open(
            control.path(),
            Scope {
                project: [99; 32],
                ..scope()
            },
            stage.node.clone()
        ),
        Err(JournalError::Protocol(Error::Scope))
    ));
    let path = control.path().join("head.record");
    let mut raw = ok(fs::read(&path));
    raw[40] ^= 1;
    ok(fs::write(&path, raw));
    assert!(matches!(
        Journal::open(control.path(), scope(), stage.node),
        Err(JournalError::Corrupt)
    ));
}

#[test]
fn source_capture_initial_incremental_and_unchanged_without_git() {
    use snapshot::source::Source as LocalSource;
    let a = dir();
    let b = dir();
    ok(fs::write(a.path().join("a"), b"abc"));
    ok(fs::write(a.path().join("b"), b"abc"));
    ok(fs::write(a.path().join(".env"), b"secret"));
    let source = ok(LocalSource::open(
        scope(),
        BTreeMap::from([
            ("code".into(), a.path().to_path_buf()),
            ("empty".into(), b.path().to_path_buf()),
        ]),
        vec![],
        true,
    ));
    let first = ok(source.capture(None, [20; 32], true));
    assert_eq!(first.revision().sequence(), 1);
    assert_eq!(first.revision().manifest().files().count(), 2);
    assert_eq!(first.excluded_entries(), 1);
    assert_eq!(
        ok(first.new_blob(&scope(), hash(b"abc"))),
        Some(b"abc".as_slice())
    );
    assert_eq!(ok(first.new_blob(&scope(), hash(b"secret"))), None);
    let same = ok(source.capture(Some(first.revision()), [21; 32], true));
    assert!(same.unchanged());
    assert_eq!(same.revision(), first.revision());
    assert_eq!(ok(same.new_blob(&scope(), hash(b"abc"))), None);
    ok(fs::write(a.path().join("a"), b"new"));
    ok(fs::remove_file(a.path().join("b")));
    let next = ok(source.capture(Some(first.revision()), [22; 32], true));
    assert_eq!(next.revision().sequence(), 2);
    assert_eq!(next.delta().map(|d| d.changes.len()), Some(2));
    assert_eq!(
        ok(next.new_blob(&scope(), hash(b"new"))),
        Some(b"new".as_slice())
    );
    assert_eq!(ok(next.new_blob(&scope(), hash(b"abc"))), None);
}
#[test]
fn source_scope_and_policy_changes_are_not_implicit() {
    use snapshot::source::Source as LocalSource;
    let a = dir();
    ok(fs::write(a.path().join("a"), b"abc"));
    let roots = BTreeMap::from([("code".into(), a.path().to_path_buf())]);
    assert!(matches!(
        LocalSource::open(scope(), roots.clone(), vec![], false),
        Err(SnapshotError::Protocol(Error::Scope))
    ));
    let source = ok(LocalSource::open(scope(), roots.clone(), vec![], true));
    assert!(matches!(
        source.capture(None, [20; 32], false),
        Err(SnapshotError::Protocol(Error::Evidence))
    ));
    let base = ok(source.capture(None, [20; 32], true));
    let exclude = ok(LocalSource::open(
        scope(),
        roots.clone(),
        vec![Path {
            root: "code".into(),
            relative: "a".into(),
        }],
        true,
    ));
    assert!(matches!(
        exclude.capture(Some(base.revision()), [21; 32], true),
        Err(SnapshotError::Protocol(Error::Conflict))
    ));
    let different = ok(LocalSource::open(
        Scope {
            project: [99; 32],
            ..scope()
        },
        roots,
        vec![],
        true,
    ));
    assert!(matches!(
        different.capture(Some(base.revision()), [21; 32], true),
        Err(SnapshotError::Protocol(Error::Scope))
    ));
}
#[test]
fn source_rejects_overlapping_roots_and_oversized_files() {
    use snapshot::source::Source as LocalSource;
    let a = dir();
    let child = a.path().join("child");
    ok(fs::create_dir(&child));
    assert!(matches!(
        LocalSource::open(
            scope(),
            BTreeMap::from([
                ("code".into(), a.path().to_path_buf()),
                ("child".into(), child)
            ]),
            vec![],
            true
        ),
        Err(SnapshotError::Protocol(Error::Conflict))
    ));
    ok(fs::write(
        a.path().join("large"),
        vec![0; ai_workspace::MAX_FILE + 1],
    ));
    let source = ok(LocalSource::open(
        scope(),
        BTreeMap::from([("code".into(), a.path().to_path_buf())]),
        vec![],
        true,
    ));
    assert!(matches!(
        source.capture(None, [20; 32], true),
        Err(SnapshotError::Storage(ai_workspace::Error::Limit))
    ));
}
#[cfg(unix)]
#[test]
fn source_refuses_links_instead_of_inferring_deletion() {
    use snapshot::source::Source as LocalSource;
    use std::os::unix::fs::symlink;
    let a = dir();
    let b = dir();
    let file = a.path().join("a");
    let outside = b.path().join("outside");
    ok(fs::write(&file, b"abc"));
    ok(fs::write(&outside, b"secret"));
    let source = ok(LocalSource::open(
        scope(),
        BTreeMap::from([("code".into(), a.path().to_path_buf())]),
        vec![],
        true,
    ));
    let base = ok(source.capture(None, [20; 32], true));
    ok(fs::remove_file(&file));
    ok(symlink(&outside, &file));
    assert!(matches!(
        source.capture(Some(base.revision()), [21; 32], true),
        Err(SnapshotError::Storage(ai_workspace::Error::UnsafePath))
    ));
}

#[cfg(unix)]
#[test]
fn scoped_store_end_to_end_and_dedup_after_reopen() {
    use ai_workspace::sync::{
        blob_store::Store,
        journal::Journal,
        transfer::{Receiver, ingress},
    };
    let parent = dir();
    let storage = dir();
    let control = dir();
    let (mut m, rev, stage, _) =
        fixture(vec![file("code", "a", b"abc"), file("code", "b", b"abc")]);
    let mut store = ok(Store::open(
        storage.path(),
        scope(),
        stage.node.clone(),
        16,
        true,
    ));
    let mut sink = ok(store.ingress(&mut m, 1, &stage));
    assert_eq!(ok(ingress::reuse(&mut m, 1, &stage, &mut sink)), 0);
    let mut rx = ok(Receiver::begin(&mut m, 2, stage.clone(), hash(b"abc")));
    ok(rx.receive(&mut m, 3, &stage, 0, b"abc", hash(b"abc")));
    ok(ingress::accept(&mut m, 4, &stage, rx, &mut sink));
    drop(sink);
    assert_eq!(ok(store.usage()), (1, 3));
    let mut source = ok(store.stage_source(&mut m, 5, &stage));
    let snap = ok(snapshot::prepare_stage(
        &mut m,
        5,
        &stage,
        parent.path(),
        &mut source,
    ));
    let mut journal = ok(Journal::open(control.path(), scope(), stage.node.clone()));
    ok(journal.commit(&mut m, 6, &stage, &snap, None, [19; 32], true));
    ok(m.publish(
        7,
        Publication {
            stage: stage.clone(),
            manifest: rev.manifest().hash(),
            evidence: [19; 32],
            committed_and_pinned: true,
        },
    ));
    drop(source);
    drop(store);
    let mut store = ok(Store::open(
        storage.path(),
        scope(),
        stage.node.clone(),
        16,
        true,
    ));
    let next = ok(Revision::new(
        scope(),
        2,
        Some(rev.hash()),
        [20; 32],
        rev.manifest().clone(),
    ));
    let delta = ok(ai_workspace::sync::Delta::between(&rev, &next));
    let next_stage = ok(m.stage(8, next, Some(&delta), false, 100));
    let mut sink = ok(store.ingress(&mut m, 9, &next_stage));
    assert_eq!(ok(ingress::reuse(&mut m, 9, &next_stage, &mut sink)), 1);
    drop(sink);
    assert_eq!(ok(store.usage()), (1, 3));
}
#[cfg(unix)]
#[test]
fn scoped_store_rejects_wrong_scope_unknown_hash_and_corruption() {
    use ai_workspace::sync::{
        blob_store::{Store, StoreError},
        transfer::{Receiver, ingress},
    };
    let storage = dir();
    let (mut m, _, stage, _) = fixture(vec![file("code", "a", b"abc")]);
    let mut store = ok(Store::open(
        storage.path(),
        scope(),
        stage.node.clone(),
        16,
        true,
    ));
    let mut rx = ok(Receiver::begin(&mut m, 1, stage.clone(), hash(b"abc")));
    ok(rx.receive(&mut m, 2, &stage, 0, b"abc", hash(b"abc")));
    let mut sink = ok(store.ingress(&mut m, 3, &stage));
    ok(ingress::accept(&mut m, 3, &stage, rx, &mut sink));
    drop(sink);
    let mut source = ok(store.stage_source(&mut m, 4, &stage));
    assert!(matches!(
        source.read_blob(
            &Scope {
                project: [99; 32],
                ..scope()
            },
            hash(b"abc"),
            3
        ),
        Err(SnapshotError::Protocol(Error::Scope))
    ));
    assert!(matches!(
        source.read_blob(&scope(), hash(b"xyz"), 3),
        Err(SnapshotError::Protocol(Error::Scope))
    ));
    let path = storage
        .path()
        .join("blobs")
        .join(ai_workspace::digest(b"abc"));
    ok(fs::write(path, b"xyz"));
    assert!(matches!(
        source.read_blob(&scope(), hash(b"abc"), 3),
        Err(SnapshotError::Integrity)
    ));
    drop(source);
    drop(store);
    assert!(matches!(
        Store::open(
            storage.path(),
            Scope {
                project: [99; 32],
                ..scope()
            },
            stage.node,
            16,
            true
        ),
        Err(StoreError::Protocol(Error::Scope))
    ));
}
#[cfg(unix)]
#[test]
fn scoped_store_quota_failure_leaves_stage_uncertain() {
    use ai_workspace::sync::{
        blob_store::Store,
        transfer::{Receiver, ingress},
    };
    let storage = dir();
    let (mut m, _, stage, _) = fixture(vec![file("code", "a", b"abc")]);
    let mut store = ok(Store::open(
        storage.path(),
        scope(),
        stage.node.clone(),
        2,
        true,
    ));
    let mut rx = ok(Receiver::begin(&mut m, 1, stage.clone(), hash(b"abc")));
    ok(rx.receive(&mut m, 2, &stage, 0, b"abc", hash(b"abc")));
    let mut sink = ok(store.ingress(&mut m, 3, &stage));
    assert_eq!(
        ingress::accept(&mut m, 3, &stage, rx, &mut sink),
        Err(Error::Limit)
    );
    drop(sink);
    assert_eq!(ok(store.usage()), (0, 0));
    assert_eq!(m.uncertain_stage(), Some(&stage));
}

#[test]
fn change_batches_keep_events_during_capture_and_require_publication() {
    use ai_workspace::sync::changes::{Coordinator, Event};
    use snapshot::source::Source as LocalSource;
    let a = dir();
    ok(fs::write(a.path().join("a"), b"abc"));
    let source = ok(LocalSource::open(
        scope(),
        BTreeMap::from([("code".into(), a.path().to_path_buf())]),
        vec![],
        true,
    ));
    let mut c = ok(Coordinator::new(
        scope(),
        vec!["code".into()],
        None,
        0,
        10,
        30,
        20,
    ));
    assert_eq!(c.due_at(), Some(10));
    assert!(ok(c.take_due(9)).is_none());
    let Some(ticket) = ok(c.take_due(10)) else {
        panic!("missing ticket")
    };
    assert!(ticket.full_rescan());
    let first = ok(c.capture(&ticket, &source, None, [20; 32], true));
    ok(c.event(
        11,
        1,
        Event::Changed(Path {
            root: "code".into(),
            relative: "a".into(),
        }),
    ));
    ok(c.event(
        12,
        2,
        Event::Changed(Path {
            root: "code".into(),
            relative: "a".into(),
        }),
    ));
    assert!(c.due_at().is_none());
    assert_eq!(
        c.acknowledge(13, &ticket, &first, first.revision().hash(), false),
        Err(Error::Evidence)
    );
    ok(c.acknowledge(14, &ticket, &first, first.revision().hash(), true));
    assert_eq!(c.due_at(), Some(22));
    ok(fs::write(a.path().join("a"), b"next"));
    let Some(next) = ok(c.take_due(22)) else {
        panic!("missing second ticket")
    };
    assert!(!next.full_rescan());
    assert_eq!(next.paths().len(), 1);
    let capture = ok(c.capture(&next, &source, Some(first.revision()), [21; 32], true));
    assert_eq!(capture.delta().map(|d| d.changes.len()), Some(1));
    ok(c.acknowledge(23, &next, &capture, capture.revision().hash(), true));
    assert_eq!(c.head(), Some(capture.revision().hash()));
    assert!(c.due_at().is_none());
}
#[test]
fn change_gap_overflow_and_retry_require_full_observation() {
    use ai_workspace::sync::changes::{Coordinator, Event};
    let mut c = ok(Coordinator::new(
        scope(),
        vec!["code".into()],
        None,
        0,
        10,
        30,
        20,
    ));
    let Some(first) = ok(c.take_due(10)) else {
        panic!("missing ticket")
    };
    assert_eq!(c.retry(11, &first, false), Err(Error::Evidence));
    ok(c.retry(12, &first, true));
    assert_eq!(c.due_at(), Some(32));
    ok(c.event(13, 3, Event::Overflow));
    assert_eq!(c.event(14, 3, Event::Reconnected), Err(Error::Stale));
    assert!(ok(c.take_due(31)).is_none());
    let Some(next) = ok(c.take_due(32)) else {
        panic!("missing retry")
    };
    assert!(next.full_rescan());
    assert_eq!(c.retry(33, &first, true), Err(Error::Stale));
    ok(c.watcher_restarted(34));
    ok(c.event(35, 1, Event::Reconnected));
    ok(c.retry(36, &next, true));
    assert_eq!(c.due_at(), Some(56));
}
#[test]
fn change_debounce_is_bounded_under_continuous_events() {
    use ai_workspace::sync::changes::{Coordinator, Event};
    let mut c = ok(Coordinator::new(
        scope(),
        vec!["code".into()],
        None,
        0,
        10,
        30,
        20,
    ));
    for n in 1..=4 {
        ok(c.event(
            n * 7,
            n,
            Event::Changed(Path {
                root: "code".into(),
                relative: "a".into(),
            }),
        ));
    }
    assert_eq!(c.due_at(), Some(30));
    assert!(ok(c.take_due(29)).is_none());
    assert!(ok(c.take_due(30)).is_some());
}

#[cfg(unix)]
#[test]
fn pipeline_initial_incremental_noop_and_restart() {
    use ai_workspace::sync::{blob_store::Store, journal::Journal, pipeline};
    use snapshot::source::Source as LocalSource;
    let local = dir();
    let storage = dir();
    let control = dir();
    let staging = dir();
    ok(fs::write(local.path().join("a"), b"abc"));
    ok(fs::write(local.path().join("b"), b"abc"));
    let source = ok(LocalSource::open(
        scope(),
        BTreeMap::from([("code".into(), local.path().to_path_buf())]),
        vec![],
        true,
    ));
    let node = Node {
        id: [6; 32],
        epoch: [7; 32],
    };
    let mut m = ok(Mirror::new(scope(), node.clone(), 0));
    let mut store = ok(Store::open(storage.path(), scope(), node.clone(), 64, true));
    let mut journal = ok(Journal::open(control.path(), scope(), node.clone()));
    let first = ok(source.capture(None, [20; 32], true));
    let report = ok(pipeline::publish_capture(
        &mut m,
        &mut store,
        &mut journal,
        &first,
        staging.path(),
        1,
        100,
        [21; 32],
        true,
    ));
    assert_eq!((report.transferred_blobs, report.transferred_bytes), (1, 3));
    assert_eq!(m.head(), Some(first.revision()));
    // A different node incarnation may hold the exact same logical revision.
    // Its journal must not satisfy this mirror's no-op or recovery checks.
    let other_storage = dir();
    let other_control = dir();
    let other_node = Node { id: node.id, epoch: [8; 32] };
    let mut other_m = ok(Mirror::new(scope(), other_node.clone(), 0));
    let mut other_store = ok(Store::open(other_storage.path(), scope(), other_node.clone(), 64, true));
    let mut other_journal = ok(Journal::open(other_control.path(), scope(), other_node));
    ok(pipeline::publish_capture(
        &mut other_m, &mut other_store, &mut other_journal, &first,
        staging.path(), 1, 100, [26; 32], true,
    ));
    let unchanged = ok(source.capture(Some(first.revision()), [27; 32], true));
    assert!(matches!(
        pipeline::publish_capture(
            &mut m, &mut store, &mut other_journal, &unchanged,
            staging.path(), 1, 100, [28; 32], true,
        ),
        Err(pipeline::PipelineError::Journal(ai_workspace::sync::journal::JournalError::Protocol(Error::Scope)))
    ));
    let mut fresh = ok(Mirror::new(scope(), node.clone(), 0));
    assert!(matches!(
        pipeline::recover(&mut fresh, &store, &other_journal, 1, first.revision().hash(), true),
        Err(pipeline::PipelineError::Journal(ai_workspace::sync::journal::JournalError::Protocol(Error::Scope)))
    ));
    assert!(fresh.head().is_none());
    assert_eq!(m.head(), Some(first.revision()));
    assert!(m.uncertain_stage().is_none());
    ok(fs::write(local.path().join("a"), b"new"));
    let second = ok(source.capture(Some(first.revision()), [22; 32], true));
    let report = ok(pipeline::publish_capture(
        &mut m,
        &mut store,
        &mut journal,
        &second,
        staging.path(),
        2,
        100,
        [23; 32],
        true,
    ));
    assert_eq!(
        (
            report.reused_blobs,
            report.transferred_blobs,
            report.transferred_bytes
        ),
        (1, 1, 3)
    );
    let same = ok(source.capture(Some(second.revision()), [24; 32], true));
    assert!(
        ok(pipeline::publish_capture(
            &mut m,
            &mut store,
            &mut journal,
            &same,
            staging.path(),
            3,
            100,
            [25; 32],
            true
        ))
        .unchanged
    );
    drop(m);
    drop(store);
    drop(journal);
    let mut m = ok(Mirror::new(scope(), node.clone(), 0));
    let store = ok(Store::open(storage.path(), scope(), node.clone(), 64, true));
    let journal = ok(Journal::open(control.path(), scope(), node));
    assert_eq!(
        ok(pipeline::recover(
            &mut m,
            &store,
            &journal,
            1,
            second.revision().hash(),
            true
        )),
        second.revision().hash()
    );
    assert_eq!(m.head(), Some(second.revision()));
    assert!(m.held().is_empty());
}
#[cfg(unix)]
#[test]
fn pipeline_quota_error_reconciles_old_head() {
    use ai_workspace::sync::{Resolution, blob_store::Store, journal::Journal, pipeline};
    use snapshot::source::Source as LocalSource;
    let local = dir();
    let storage = dir();
    let control = dir();
    let staging = dir();
    ok(fs::write(local.path().join("a"), b"abc"));
    let source = ok(LocalSource::open(
        scope(),
        BTreeMap::from([("code".into(), local.path().to_path_buf())]),
        vec![],
        true,
    ));
    let node = Node {
        id: [6; 32],
        epoch: [7; 32],
    };
    let mut m = ok(Mirror::new(scope(), node.clone(), 0));
    let mut store = ok(Store::open(storage.path(), scope(), node.clone(), 3, true));
    let mut journal = ok(Journal::open(control.path(), scope(), node));
    let first = ok(source.capture(None, [20; 32], true));
    ok(pipeline::publish_capture(
        &mut m,
        &mut store,
        &mut journal,
        &first,
        staging.path(),
        1,
        100,
        [21; 32],
        true,
    ));
    ok(fs::write(local.path().join("a"), b"new"));
    let second = ok(source.capture(Some(first.revision()), [22; 32], true));
    assert!(matches!(
        pipeline::publish_capture(
            &mut m,
            &mut store,
            &mut journal,
            &second,
            staging.path(),
            2,
            100,
            [23; 32],
            true
        ),
        Err(pipeline::PipelineError::Protocol(Error::Limit))
    ));
    assert!(m.head().is_none());
    let Some(stage) = m.uncertain_stage().cloned() else {
        panic!("missing uncertain stage")
    };
    assert_eq!(
        ok(pipeline::reconcile(
            &mut m, &store, &journal, &stage, 3, [24; 32], true, true
        )),
        Resolution::NotPublished
    );
    assert_eq!(m.head(), Some(first.revision()));
}
#[cfg(unix)]
#[test]
fn pipeline_recovery_refuses_corrupt_retained_blob() {
    use ai_workspace::sync::{
        blob_store::{Store, StoreError},
        journal::Journal,
        pipeline,
    };
    use snapshot::source::Source as LocalSource;
    let local = dir();
    let storage = dir();
    let control = dir();
    let staging = dir();
    ok(fs::write(local.path().join("a"), b"abc"));
    let source = ok(LocalSource::open(
        scope(),
        BTreeMap::from([("code".into(), local.path().to_path_buf())]),
        vec![],
        true,
    ));
    let node = Node {
        id: [6; 32],
        epoch: [7; 32],
    };
    let mut m = ok(Mirror::new(scope(), node.clone(), 0));
    let mut store = ok(Store::open(storage.path(), scope(), node.clone(), 64, true));
    let mut journal = ok(Journal::open(control.path(), scope(), node.clone()));
    let first = ok(source.capture(None, [20; 32], true));
    ok(pipeline::publish_capture(
        &mut m,
        &mut store,
        &mut journal,
        &first,
        staging.path(),
        1,
        100,
        [21; 32],
        true,
    ));
    ok(fs::write(
        storage
            .path()
            .join("blobs")
            .join(ai_workspace::digest(b"abc")),
        b"bad",
    ));
    let mut fresh = ok(Mirror::new(scope(), node, 0));
    assert!(matches!(
        pipeline::recover(
            &mut fresh,
            &store,
            &journal,
            1,
            first.revision().hash(),
            true
        ),
        Err(pipeline::PipelineError::Store(StoreError::Corrupt))
    ));
    assert!(fresh.head().is_none());
}

#[cfg(unix)]
#[test]
fn pipeline_ticket_acknowledges_only_durable_publication() {
    use ai_workspace::sync::{
        blob_store::Store,
        changes::{Coordinator, Event},
        journal::Journal,
        pipeline,
    };
    use snapshot::source::Source as LocalSource;
    let local = dir();
    let storage = dir();
    let control = dir();
    let staging = dir();
    ok(fs::write(local.path().join("a"), b"abc"));
    let source = ok(LocalSource::open(
        scope(),
        BTreeMap::from([("code".into(), local.path().to_path_buf())]),
        vec![],
        true,
    ));
    let node = Node {
        id: [6; 32],
        epoch: [7; 32],
    };
    let mut m = ok(Mirror::new(scope(), node.clone(), 0));
    let mut store = ok(Store::open(storage.path(), scope(), node.clone(), 3, true));
    let mut journal = ok(Journal::open(control.path(), scope(), node));
    let mut c = ok(Coordinator::new(
        scope(),
        vec!["code".into()],
        None,
        0,
        10,
        30,
        20,
    ));
    let Some(ticket) = ok(c.take_due(10)) else {
        panic!("missing ticket")
    };
    let report = ok(pipeline::publish_ticket(
        &mut c,
        &ticket,
        &source,
        &mut m,
        &mut store,
        &mut journal,
        staging.path(),
        10,
        100,
        [20; 32],
        [21; 32],
        true,
        true,
    ));
    assert_eq!(c.head(), Some(report.revision));
    assert_eq!(
        ok(journal.read()).map(|o| o.revision().hash()),
        Some(report.revision)
    );
    ok(fs::write(local.path().join("a"), b"new"));
    ok(c.event(
        11,
        1,
        Event::Changed(Path {
            root: "code".into(),
            relative: "a".into(),
        }),
    ));
    let Some(ticket) = ok(c.take_due(21)) else {
        panic!("missing next ticket")
    };
    assert!(matches!(
        pipeline::publish_ticket(
            &mut c,
            &ticket,
            &source,
            &mut m,
            &mut store,
            &mut journal,
            staging.path(),
            21,
            100,
            [22; 32],
            [23; 32],
            true,
            true
        ),
        Err(pipeline::PipelineError::Protocol(Error::Limit))
    ));
    assert_eq!(c.head(), Some(report.revision));
    assert!(c.due_at().is_none());
    let Some(stage) = m.uncertain_stage().cloned() else {
        panic!("missing uncertain stage")
    };
    ok(pipeline::reconcile(
        &mut m, &store, &journal, &stage, 22, [24; 32], true, true,
    ));
    ok(c.retry(22, &ticket, true));
    assert_eq!(c.due_at(), Some(42));
}
#[cfg(unix)]
#[test]
fn pipeline_reviewed_bundle_publishes_disjoint_changes_without_touching_source() {
    use ai_workspace::sync::{Pin, blob_store::Store, journal::Journal, pipeline};
    use snapshot::{
        overlay::{Rules, capture},
        source::Source as LocalSource,
    };
    let local = dir();
    let storage = dir();
    let control = dir();
    let staging = dir();
    ok(fs::write(local.path().join("a"), b"base"));
    ok(fs::write(local.path().join("b"), b"base"));
    let source = ok(LocalSource::open(
        scope(),
        BTreeMap::from([("code".into(), local.path().to_path_buf())]),
        vec![],
        true,
    ));
    let node = Node {
        id: [6; 32],
        epoch: [7; 32],
    };
    let mut m = ok(Mirror::new(scope(), node.clone(), 0));
    let mut store = ok(Store::open(
        storage.path(),
        scope(),
        node.clone(),
        128,
        true,
    ));
    let mut journal = ok(Journal::open(control.path(), scope(), node.clone()));
    let first = ok(source.capture(None, [20; 32], true));
    let base = first.revision();
    ok(pipeline::publish_capture(
        &mut m,
        &mut store,
        &mut journal,
        &first,
        staging.path(),
        1,
        100,
        [21; 32],
        true,
    ));
    let overlay = ok(pipeline::prepare_job_overlay(
        &mut m, &store, &journal, 2, base.hash(), staging.path(), true,
    ));
    let lease = ok(m.pin(
        3,
        Pin {
            scope: scope(),
            node,
            job: "job".into(),
            revision: base.hash(),
            evidence: [22; 32],
            verified_overlay_and_pin: true,
        },
        90,
    ));
    ok(fs::write(overlay.path().join("code/b"), b"remote"));
    let rules = ok(Rules::new(base, vec![]));
    let bundle = ok(capture(&mut m, 4, &lease, &overlay, &rules, [23; 32], true));
    ok(fs::write(local.path().join("a"), b"local"));
    let current = ok(source.capture(Some(base), [24; 32], true));
    ok(pipeline::publish_capture(
        &mut m,
        &mut store,
        &mut journal,
        &current,
        staging.path(),
        5,
        100,
        [25; 32],
        true,
    ));
    let expected = current.revision().hash();
    assert!(matches!(
        pipeline::prepare_job_overlay(&mut m, &store, &journal, 5, base.hash(), staging.path(), true),
        Err(pipeline::PipelineError::Protocol(Error::Stale))
    ));
    assert!(matches!(
        pipeline::prepare_leased_snapshot(&mut m, &store, 5, &lease, current.revision(), staging.path(), true),
        Err(pipeline::PipelineError::Store(ai_workspace::sync::blob_store::StoreError::Protocol(Error::Scope)))
    ));
    let retained = ok(pipeline::prepare_leased_snapshot(
        &mut m, &store, 5, &lease, base, staging.path(), true,
    ));
    assert_eq!(ok(fs::read(retained.path().join("code/a"))), b"base");
    assert_eq!(ok(fs::read(retained.path().join("code/b"))), b"base");
    ok(retained.close());
    assert!(matches!(
        pipeline::publish_bundle(
            &mut m,
            &mut store,
            &mut journal,
            base,
            &bundle,
            &lease,
            expected,
            staging.path(),
            6,
            100,
            [26; 32],
            [27; 32],
            false
        ),
        Err(pipeline::PipelineError::Protocol(Error::Scope))
    ));
    assert!(matches!(
        pipeline::publish_bundle(
            &mut m,
            &mut store,
            &mut journal,
            base,
            &bundle,
            &lease,
            base.hash(),
            staging.path(),
            6,
            100,
            [26; 32],
            [27; 32],
            true
        ),
        Err(pipeline::PipelineError::Protocol(Error::Stale))
    ));
    let report = ok(pipeline::publish_bundle(
        &mut m,
        &mut store,
        &mut journal,
        base,
        &bundle,
        &lease,
        expected,
        staging.path(),
        7,
        100,
        [26; 32],
        [27; 32],
        true,
    ));
    assert_eq!(report.transferred_bytes, 6);
    let merged = ok(pipeline::prepare_job_overlay(
        &mut m, &store, &journal, 8, report.revision, staging.path(), true,
    ));
    ok(m.release(9, ai_workspace::sync::Release {
        lease: lease.clone(),
        evidence: [29; 32],
        resources_released: true,
    }));
    assert!(matches!(
        pipeline::prepare_leased_snapshot(&mut m, &store, 9, &lease, base, staging.path(), true),
        Err(pipeline::PipelineError::Store(ai_workspace::sync::blob_store::StoreError::Protocol(Error::Stale)))
    ));
    assert_eq!(ok(fs::read(merged.path().join("code/a"))), b"local");
    assert_eq!(ok(fs::read(merged.path().join("code/b"))), b"remote");
    assert_eq!(ok(fs::read(local.path().join("b"))), b"base");
    assert_eq!(
        ok(journal.read()).map(|o| o.revision().hash()),
        Some(report.revision)
    );
}

#[cfg(unix)]
#[test]
fn approved_text_batch_applies_and_rolls_back_without_touching_excluded_files() {
    use ai_workspace::sync::Pin;
    use snapshot::{
        apply::{self, Outcome},
        overlay::{Rules, capture},
        source::Source as LocalSource,
    };
    let local = dir();
    let staging = dir();
    let control = dir();
    ok(fs::write(local.path().join("a"), b"abc"));
    ok(fs::write(local.path().join("b"), b"abc"));
    ok(fs::write(local.path().join(".env"), b"private"));
    let source = ok(LocalSource::open(
        scope(),
        BTreeMap::from([("code".into(), local.path().to_path_buf())]),
        vec![],
        true,
    ));
    let first = ok(source.capture(None, [20; 32], true));
    let base = first.revision();
    let mut m = ok(Mirror::new(
        scope(),
        Node {
            id: [6; 32],
            epoch: [7; 32],
        },
        0,
    ));
    let stage = ok(m.stage(0, base.clone(), None, true, 100));
    receipts(&mut m, &stage);
    ok(m.publish(
        2,
        Publication {
            stage: stage.clone(),
            manifest: base.manifest().hash(),
            evidence: [21; 32],
            committed_and_pinned: true,
        },
    ));
    let mut blobs = Source {
        scope: scope(),
        blobs: BTreeMap::from([(hash(b"abc"), b"abc".to_vec())]),
        reads: 0,
    };
    let overlay = ok(snapshot::prepare_overlay(
        &mut m,
        3,
        base.hash(),
        staging.path(),
        &mut blobs,
    ));
    let lease = ok(m.pin(
        4,
        Pin {
            scope: scope(),
            node: stage.node,
            job: "job".into(),
            revision: base.hash(),
            evidence: [22; 32],
            verified_overlay_and_pin: true,
        },
        90,
    ));
    ok(fs::write(overlay.path().join("code/a"), b"new"));
    ok(fs::write(overlay.path().join("code/b"), b"next"));
    let rules = ok(Rules::new(base, vec![]));
    let bundle = ok(capture(&mut m, 5, &lease, &overlay, &rules, [23; 32], true));
    let candidate = ok(bundle.prepare_candidate(
        base,
        base,
        base.hash(),
        [24; 32],
        true,
        staging.path(),
        &mut blobs,
    ));
    let controls = BTreeMap::from([("code".into(), control.path().to_path_buf())]);
    let target = candidate.revision().hash();
    assert!(matches!(
        apply::apply_text_updates(
            &source,
            base,
            &candidate,
            base.hash(),
            target,
            &controls,
            [25; 32],
            false,
            true
        ),
        Err(apply::ApplyError::Protocol(Error::Scope))
    ));
    let Outcome::Applied { receipts } = ok(apply::apply_text_updates(
        &source,
        base,
        &candidate,
        base.hash(),
        target,
        &controls,
        [25; 32],
        true,
        true,
    )) else {
        panic!("expected complete application")
    };
    assert_eq!(receipts.len(), 2);
    assert_eq!(ok(fs::read(local.path().join("a"))), b"new");
    assert_eq!(ok(fs::read(local.path().join("b"))), b"next");
    assert_eq!(ok(fs::read(local.path().join(".env"))), b"private");
    ok(apply::rollback_text_update(
        &source,
        &receipts[1],
        control.path(),
        true,
        true,
    ));
    assert_eq!(ok(fs::read(local.path().join("b"))), b"abc");
    ok(fs::write(local.path().join("a"), b"intervening"));
    assert!(matches!(
        apply::rollback_text_update(&source, &receipts[0], control.path(), true, true),
        Err(apply::ApplyError::Protocol(Error::Conflict))
    ));
}
#[cfg(unix)]
#[test]
fn text_batch_preflight_refuses_stale_source_and_unsupported_additions() {
    use ai_workspace::sync::Pin;
    use snapshot::{
        apply,
        overlay::{Rules, capture},
        source::Source as LocalSource,
    };
    let local = dir();
    let staging = dir();
    let control = dir();
    ok(fs::write(local.path().join("a"), b"abc"));
    let source = ok(LocalSource::open(
        scope(),
        BTreeMap::from([("code".into(), local.path().to_path_buf())]),
        vec![],
        true,
    ));
    let first = ok(source.capture(None, [20; 32], true));
    let base = first.revision();
    let mut m = ok(Mirror::new(
        scope(),
        Node {
            id: [6; 32],
            epoch: [7; 32],
        },
        0,
    ));
    let stage = ok(m.stage(0, base.clone(), None, true, 100));
    receipts(&mut m, &stage);
    ok(m.publish(
        2,
        Publication {
            stage: stage.clone(),
            manifest: base.manifest().hash(),
            evidence: [21; 32],
            committed_and_pinned: true,
        },
    ));
    let mut blobs = Source {
        scope: scope(),
        blobs: BTreeMap::from([(hash(b"abc"), b"abc".to_vec())]),
        reads: 0,
    };
    let overlay = ok(snapshot::prepare_overlay(
        &mut m,
        3,
        base.hash(),
        staging.path(),
        &mut blobs,
    ));
    let lease = ok(m.pin(
        4,
        Pin {
            scope: scope(),
            node: stage.node,
            job: "job".into(),
            revision: base.hash(),
            evidence: [22; 32],
            verified_overlay_and_pin: true,
        },
        90,
    ));
    let rules = ok(Rules::new(base, vec![]));
    ok(fs::write(overlay.path().join("code/a"), b"new"));
    let bundle = ok(capture(&mut m, 5, &lease, &overlay, &rules, [23; 32], true));
    let candidate = ok(bundle.prepare_candidate(
        base,
        base,
        base.hash(),
        [24; 32],
        true,
        staging.path(),
        &mut blobs,
    ));
    let controls = BTreeMap::from([("code".into(), control.path().to_path_buf())]);
    ok(fs::write(local.path().join("a"), b"local"));
    assert!(matches!(
        apply::apply_text_updates(
            &source,
            base,
            &candidate,
            base.hash(),
            candidate.revision().hash(),
            &controls,
            [25; 32],
            true,
            true
        ),
        Err(apply::ApplyError::Protocol(Error::Conflict))
    ));
    assert_eq!(ok(fs::read(local.path().join("a"))), b"local");
    ok(fs::write(local.path().join("a"), b"abc"));
    ok(fs::write(overlay.path().join("code/added"), b"new"));
    let bundle = ok(capture(&mut m, 6, &lease, &overlay, &rules, [26; 32], true));
    let candidate = ok(bundle.prepare_candidate(
        base,
        base,
        base.hash(),
        [27; 32],
        true,
        staging.path(),
        &mut blobs,
    ));
    assert!(matches!(
        apply::apply_text_updates(
            &source,
            base,
            &candidate,
            base.hash(),
            candidate.revision().hash(),
            &controls,
            [28; 32],
            true,
            true
        ),
        Err(apply::ApplyError::Unsupported)
    ));
    assert_eq!(ok(fs::read(local.path().join("a"))), b"abc");
    assert!(!local.path().join("added").exists());
}

#[cfg(unix)]
#[test]
fn recorded_apply_reopens_and_classifies_mixed_diverged_and_terminal_states() {
    use ai_workspace::sync::Pin;
    use snapshot::{
        apply::{
            Outcome,
            intent::{IntentError, Journal, State},
        },
        overlay::{Rules, capture},
        source::Source as LocalSource,
    };
    let local = dir();
    let staging = dir();
    let control = dir();
    let intents = dir();
    ok(fs::write(local.path().join("a"), b"abc"));
    ok(fs::write(local.path().join("b"), b"abc"));
    let source = ok(LocalSource::open(
        scope(),
        BTreeMap::from([("code".into(), local.path().to_path_buf())]),
        vec![],
        true,
    ));
    let first = ok(source.capture(None, [20; 32], true));
    let base = first.revision();
    let mut m = ok(Mirror::new(
        scope(),
        Node {
            id: [6; 32],
            epoch: [7; 32],
        },
        0,
    ));
    let stage = ok(m.stage(0, base.clone(), None, true, 100));
    receipts(&mut m, &stage);
    ok(m.publish(
        2,
        Publication {
            stage: stage.clone(),
            manifest: base.manifest().hash(),
            evidence: [21; 32],
            committed_and_pinned: true,
        },
    ));
    let mut blobs = Source {
        scope: scope(),
        blobs: BTreeMap::from([(hash(b"abc"), b"abc".to_vec())]),
        reads: 0,
    };
    let overlay = ok(snapshot::prepare_overlay(
        &mut m,
        3,
        base.hash(),
        staging.path(),
        &mut blobs,
    ));
    let lease = ok(m.pin(
        4,
        Pin {
            scope: scope(),
            node: stage.node,
            job: "job".into(),
            revision: base.hash(),
            evidence: [22; 32],
            verified_overlay_and_pin: true,
        },
        90,
    ));
    ok(fs::write(overlay.path().join("code/a"), b"new"));
    ok(fs::write(overlay.path().join("code/b"), b"next"));
    let rules = ok(Rules::new(base, vec![]));
    let bundle = ok(capture(&mut m, 5, &lease, &overlay, &rules, [23; 32], true));
    let candidate = ok(bundle.prepare_candidate(
        base,
        base,
        base.hash(),
        [24; 32],
        true,
        staging.path(),
        &mut blobs,
    ));
    let target = candidate.revision();
    let controls = BTreeMap::from([("code".into(), control.path().to_path_buf())]);
    let mut journal = ok(Journal::open(intents.path()));
    assert!(matches!(
        journal.apply(
            &source,
            base,
            &candidate,
            base.hash(),
            target.hash(),
            &controls,
            [25; 32],
            true,
            true
        ),
        Ok(Outcome::Applied { .. })
    ));
    assert!(ok(journal.pending()));
    drop(journal);
    let mut journal = ok(Journal::open(intents.path()));
    assert_eq!(
        ok(journal.inspect(&source, base, target, [26; 32], true, true)),
        State::After
    );
    assert!(matches!(
        journal.apply(
            &source,
            base,
            &candidate,
            base.hash(),
            target.hash(),
            &controls,
            [27; 32],
            true,
            true
        ),
        Err(IntentError::Protocol(Error::State))
    ));
    ok(fs::write(local.path().join("b"), b"abc"));
    assert_eq!(
        ok(journal.inspect(&source, base, target, [28; 32], true, true)),
        State::Mixed
    );
    assert!(matches!(
        journal.finish(&source, base, target, State::After, [29; 32], true, true),
        Err(IntentError::Protocol(Error::Conflict))
    ));
    ok(fs::write(local.path().join("b"), b"unrelated"));
    assert_eq!(
        ok(journal.inspect(&source, base, target, [30; 32], true, true)),
        State::Diverged
    );
    ok(fs::write(local.path().join("b"), b"abc"));
    assert_eq!(
        ok(journal.inspect(&source, base, target, [31; 32], true, true)),
        State::Mixed
    );
    let Outcome::Applied { receipts } =
        ok(journal.rollback(&source, base, target, &controls, [31; 32], true, true))
    else {
        panic!("expected rollback")
    };
    assert_eq!(receipts.len(), 1);
    assert_eq!(ok(fs::read(local.path().join("a"))), b"abc");
    assert_eq!(
        ok(journal.inspect(&source, base, target, [31; 32], true, true)),
        State::Before
    );
    ok(journal.finish(&source, base, target, State::Before, [32; 32], true, true));
    assert!(!ok(journal.pending()));
}

#[cfg(unix)]
#[test]
fn durable_rollback_preflights_every_checkpoint_before_mutation() {
    use ai_workspace::sync::Pin;
    use snapshot::{
        apply::{
            Outcome,
            intent::{Journal, State},
        },
        overlay::{Rules, capture},
        source::Source as LocalSource,
    };
    let local = dir();
    let staging = dir();
    let control = dir();
    let intents = dir();
    ok(fs::write(local.path().join("a"), b"abc"));
    ok(fs::write(local.path().join("b"), b"abc"));
    let source = ok(LocalSource::open(
        scope(),
        BTreeMap::from([("code".into(), local.path().to_path_buf())]),
        vec![],
        true,
    ));
    let first = ok(source.capture(None, [20; 32], true));
    let base = first.revision();
    let mut m = ok(Mirror::new(
        scope(),
        Node {
            id: [6; 32],
            epoch: [7; 32],
        },
        0,
    ));
    let stage = ok(m.stage(0, base.clone(), None, true, 100));
    receipts(&mut m, &stage);
    ok(m.publish(
        2,
        Publication {
            stage: stage.clone(),
            manifest: base.manifest().hash(),
            evidence: [21; 32],
            committed_and_pinned: true,
        },
    ));
    let mut blobs = Source {
        scope: scope(),
        blobs: BTreeMap::from([(hash(b"abc"), b"abc".to_vec())]),
        reads: 0,
    };
    let overlay = ok(snapshot::prepare_overlay(
        &mut m,
        3,
        base.hash(),
        staging.path(),
        &mut blobs,
    ));
    let lease = ok(m.pin(
        4,
        Pin {
            scope: scope(),
            node: stage.node,
            job: "job".into(),
            revision: base.hash(),
            evidence: [22; 32],
            verified_overlay_and_pin: true,
        },
        90,
    ));
    ok(fs::write(overlay.path().join("code/a"), b"new"));
    ok(fs::write(overlay.path().join("code/b"), b"next"));
    let rules = ok(Rules::new(base, vec![]));
    let bundle = ok(capture(&mut m, 5, &lease, &overlay, &rules, [23; 32], true));
    let candidate = ok(bundle.prepare_candidate(
        base,
        base,
        base.hash(),
        [24; 32],
        true,
        staging.path(),
        &mut blobs,
    ));
    let target = candidate.revision();
    let controls = BTreeMap::from([("code".into(), control.path().to_path_buf())]);
    let mut journal = ok(Journal::open(intents.path()));
    let Outcome::Applied { receipts } = ok(journal.apply(
        &source,
        base,
        &candidate,
        base.hash(),
        target.hash(),
        &controls,
        [25; 32],
        true,
        true,
    )) else {
        panic!("expected application")
    };
    ok(fs::remove_file(
        control
            .path()
            .join(format!("{}.json", receipts[1].checkpoint())),
    ));
    drop(journal);
    let mut journal = ok(Journal::open(intents.path()));
    assert!(
        journal
            .rollback(&source, base, target, &controls, [26; 32], true, true)
            .is_err()
    );
    assert_eq!(ok(fs::read(local.path().join("a"))), b"new");
    assert_eq!(ok(fs::read(local.path().join("b"))), b"next");
    assert_eq!(
        ok(journal.inspect(&source, base, target, [27; 32], true, true)),
        State::After
    );
    assert!(ok(journal.pending()));
}

#[cfg(unix)]
#[test]
fn general_batch_add_delete_binary_and_recover_rollback() {
    use ai_workspace::sync::Pin;
    use snapshot::{
        apply::intent::{BatchOutcome, Journal, State},
        overlay::{Rules, capture},
        source::Source as LocalSource,
    };
    let local = dir();
    let staging = dir();
    let control = dir();
    let intents = dir();
    ok(fs::write(local.path().join("remove"), b"old"));
    ok(fs::write(local.path().join("binary"), [0, 1, 2]));
    ok(fs::write(local.path().join(".env"), b"secret"));
    let source = ok(LocalSource::open(
        scope(),
        BTreeMap::from([("code".into(), local.path().to_path_buf())]),
        vec![],
        true,
    ));
    let first = ok(source.capture(None, [20; 32], true));
    let base = first.revision();
    let mut m = ok(Mirror::new(
        scope(),
        Node {
            id: [6; 32],
            epoch: [7; 32],
        },
        0,
    ));
    let stage = ok(m.stage(0, base.clone(), None, true, 100));
    receipts(&mut m, &stage);
    ok(m.publish(
        2,
        Publication {
            stage: stage.clone(),
            manifest: base.manifest().hash(),
            evidence: [21; 32],
            committed_and_pinned: true,
        },
    ));
    let mut blobs = Source {
        scope: scope(),
        blobs: BTreeMap::from([
            (hash(b"old"), b"old".to_vec()),
            (hash(&[0, 1, 2]), vec![0, 1, 2]),
        ]),
        reads: 0,
    };
    let overlay = ok(snapshot::prepare_overlay(
        &mut m,
        3,
        base.hash(),
        staging.path(),
        &mut blobs,
    ));
    let lease = ok(m.pin(
        4,
        Pin {
            scope: scope(),
            node: stage.node,
            job: "job".into(),
            revision: base.hash(),
            evidence: [22; 32],
            verified_overlay_and_pin: true,
        },
        90,
    ));
    ok(fs::remove_file(overlay.path().join("code/remove")));
    ok(fs::write(overlay.path().join("code/binary"), [0, 3, 4]));
    ok(fs::write(overlay.path().join("code/created"), b"new"));
    let rules = ok(Rules::new(base, vec![]));
    let bundle = ok(capture(&mut m, 5, &lease, &overlay, &rules, [23; 32], true));
    let candidate = ok(bundle.prepare_candidate(
        base,
        base,
        base.hash(),
        [24; 32],
        true,
        staging.path(),
        &mut blobs,
    ));
    let target = candidate.revision();
    let controls = BTreeMap::from([("code".into(), control.path().to_path_buf())]);
    let mut journal = ok(Journal::open(intents.path()));
    assert!(matches!(
        journal.apply_files(
            &source,
            base,
            &candidate,
            base.hash(),
            target.hash(),
            &controls,
            [25; 32],
            true,
            true
        ),
        Ok(BatchOutcome::Applied { completed: 3 })
    ));
    assert!(!local.path().join("remove").exists());
    assert_eq!(ok(fs::read(local.path().join("created"))), b"new");
    assert_eq!(ok(fs::read(local.path().join("binary"))), [0, 3, 4]);
    drop(journal);
    let mut journal = ok(Journal::open(intents.path()));
    assert_eq!(
        ok(journal.inspect(&source, base, target, [26; 32], true, true)),
        State::After
    );
    assert!(matches!(
        journal.rollback_files(&source, base, target, &controls, [27; 32], true, true),
        Ok(BatchOutcome::Applied { completed: 3 })
    ));
    assert_eq!(ok(fs::read(local.path().join("remove"))), b"old");
    assert_eq!(ok(fs::read(local.path().join("binary"))), [0, 1, 2]);
    assert!(!local.path().join("created").exists());
    assert_eq!(ok(fs::read(local.path().join(".env"))), b"secret");
    ok(journal.finish(&source, base, target, State::Before, [28; 32], true, true));
}
#[cfg(unix)]
#[test]
fn general_batch_rejects_missing_parent_before_source_mutation() {
    use ai_workspace::sync::Pin;
    use snapshot::{
        apply::intent::Journal,
        overlay::{Rules, capture},
        source::Source as LocalSource,
    };
    let local = dir();
    let staging = dir();
    let control = dir();
    let intents = dir();
    ok(fs::write(local.path().join("a"), b"old"));
    let source = ok(LocalSource::open(
        scope(),
        BTreeMap::from([("code".into(), local.path().to_path_buf())]),
        vec![],
        true,
    ));
    let first = ok(source.capture(None, [20; 32], true));
    let base = first.revision();
    let mut m = ok(Mirror::new(
        scope(),
        Node {
            id: [6; 32],
            epoch: [7; 32],
        },
        0,
    ));
    let stage = ok(m.stage(0, base.clone(), None, true, 100));
    receipts(&mut m, &stage);
    ok(m.publish(
        2,
        Publication {
            stage: stage.clone(),
            manifest: base.manifest().hash(),
            evidence: [21; 32],
            committed_and_pinned: true,
        },
    ));
    let mut blobs = Source {
        scope: scope(),
        blobs: BTreeMap::from([(hash(b"old"), b"old".to_vec())]),
        reads: 0,
    };
    let overlay = ok(snapshot::prepare_overlay(
        &mut m,
        3,
        base.hash(),
        staging.path(),
        &mut blobs,
    ));
    let lease = ok(m.pin(
        4,
        Pin {
            scope: scope(),
            node: stage.node,
            job: "job".into(),
            revision: base.hash(),
            evidence: [22; 32],
            verified_overlay_and_pin: true,
        },
        90,
    ));
    ok(fs::write(overlay.path().join("code/a"), b"changed"));
    ok(fs::create_dir(overlay.path().join("code/new-dir")));
    ok(fs::write(overlay.path().join("code/new-dir/file"), b"new"));
    let rules = ok(Rules::new(base, vec![]));
    let bundle = ok(capture(&mut m, 5, &lease, &overlay, &rules, [23; 32], true));
    let candidate = ok(bundle.prepare_candidate(
        base,
        base,
        base.hash(),
        [24; 32],
        true,
        staging.path(),
        &mut blobs,
    ));
    let controls = BTreeMap::from([("code".into(), control.path().to_path_buf())]);
    let mut journal = ok(Journal::open(intents.path()));
    assert!(
        journal
            .apply_files(
                &source,
                base,
                &candidate,
                base.hash(),
                candidate.revision().hash(),
                &controls,
                [25; 32],
                true,
                true
            )
            .is_err()
    );
    assert_eq!(ok(fs::read(local.path().join("a"))), b"old");
    assert!(!local.path().join("new-dir").exists());
    assert!(!ok(journal.pending()));
}

#[cfg(unix)]
#[test]
fn general_batch_rejects_modified_backup_metadata_before_rollback() {
    use ai_workspace::sync::Pin;
    use snapshot::{
        apply::intent::{BatchOutcome, Journal},
        overlay::{Rules, capture},
        source::Source as LocalSource,
    };
    let local = dir();
    let staging = dir();
    let control = dir();
    let intents = dir();
    ok(fs::write(local.path().join("a"), b"old"));
    let source = ok(LocalSource::open(
        scope(),
        BTreeMap::from([("code".into(), local.path().to_path_buf())]),
        vec![],
        true,
    ));
    let first = ok(source.capture(None, [20; 32], true));
    let base = first.revision();
    let mut m = ok(Mirror::new(
        scope(),
        Node {
            id: [6; 32],
            epoch: [7; 32],
        },
        0,
    ));
    let stage = ok(m.stage(0, base.clone(), None, true, 100));
    receipts(&mut m, &stage);
    ok(m.publish(
        2,
        Publication {
            stage: stage.clone(),
            manifest: base.manifest().hash(),
            evidence: [21; 32],
            committed_and_pinned: true,
        },
    ));
    let mut blobs = Source {
        scope: scope(),
        blobs: BTreeMap::from([(hash(b"old"), b"old".to_vec())]),
        reads: 0,
    };
    let overlay = ok(snapshot::prepare_overlay(
        &mut m,
        3,
        base.hash(),
        staging.path(),
        &mut blobs,
    ));
    let lease = ok(m.pin(
        4,
        Pin {
            scope: scope(),
            node: stage.node,
            job: "job".into(),
            revision: base.hash(),
            evidence: [22; 32],
            verified_overlay_and_pin: true,
        },
        90,
    ));
    ok(fs::remove_file(overlay.path().join("code/a")));
    let rules = ok(Rules::new(base, vec![]));
    let bundle = ok(capture(&mut m, 5, &lease, &overlay, &rules, [23; 32], true));
    let candidate = ok(bundle.prepare_candidate(
        base,
        base,
        base.hash(),
        [24; 32],
        true,
        staging.path(),
        &mut blobs,
    ));
    let target = candidate.revision();
    let controls = BTreeMap::from([("code".into(), control.path().to_path_buf())]);
    let mut journal = ok(Journal::open(intents.path()));
    assert!(matches!(
        journal.apply_files(
            &source,
            base,
            &candidate,
            base.hash(),
            target.hash(),
            &controls,
            [25; 32],
            true,
            true
        ),
        Ok(BatchOutcome::Applied { completed: 1 })
    ));
    for entry in ok(fs::read_dir(control.path())) {
        let path = ok(entry).path();
        if path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("file-"))
        {
            let mut value: serde_json::Value = ok(serde_json::from_slice(&ok(fs::read(&path))));
            value["mode"] = serde_json::json!(0o666);
            ok(fs::write(path, ok(serde_json::to_vec(&value))));
        }
    }
    drop(journal);
    let mut journal = ok(Journal::open(intents.path()));
    assert!(
        journal
            .rollback_files(&source, base, target, &controls, [26; 32], true, true)
            .is_err()
    );
    assert!(!local.path().join("a").exists());
    assert!(ok(journal.pending()));
}
