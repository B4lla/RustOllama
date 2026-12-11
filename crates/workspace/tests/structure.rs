#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_workspace::{MAX_FILE, QuarantineState, StructureOp, StructureResult, TreeItem, Workspace};
use std::{fs, path::PathBuf};

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    control: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let p = fs::canonicalize(dir.path()).unwrap();
        let root = p.join("root");
        let control = p.join("control");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&control).unwrap();
        Self {
            _dir: dir,
            root,
            control,
        }
    }
    fn open(&self) -> Workspace {
        Workspace::open(&self.root, &self.control).unwrap()
    }
}
fn file(path: &str, text: &str) -> StructureOp {
    StructureOp::CreateFile {
        path: path.into(),
        text: text.into(),
    }
}
fn dir(path: &str) -> StructureOp {
    StructureOp::CreateDirectory { path: path.into() }
}
fn mv(from: &str, to: &str) -> StructureOp {
    StructureOp::Move {
        from: from.into(),
        to: to.into(),
    }
}
fn delete(path: &str) -> StructureOp {
    StructureOp::DeleteFile { path: path.into() }
}
fn rmdir(path: &str) -> StructureOp {
    StructureOp::DeleteDirectory { path: path.into() }
}
fn apply(w: &Workspace, op: &StructureOp) -> StructureResult {
    let before = w.structure().unwrap();
    let review = w.review_structure(&before.structure_sha256, op).unwrap();
    assert_eq!(before, w.structure().unwrap());
    let result = w
        .apply_structure(&before.structure_sha256, op, &review.approval, true)
        .unwrap();
    assert_eq!(result.after, review.after);
    assert_eq!(result.checkpoint, review.checkpoint);
    assert_eq!(w.structure().unwrap().structure_sha256, result.after);
    result
}

#[test]
fn create_directory_and_utf8_file_with_undo_redo() {
    let f = Fixture::new();
    let w = f.open();
    let d = apply(&w, &dir("src"));
    let created = apply(&w, &file("src/a.txt", "café\r\n"));
    assert_eq!(
        fs::read(f.root.join("src/a.txt")).unwrap(),
        "café\r\n".as_bytes()
    );
    assert!(w.undo_structure(&d.checkpoint, true).is_err());
    let undo = w.undo_structure(&created.checkpoint, true).unwrap();
    assert!(!f.root.join("src/a.txt").exists());
    w.undo_structure(&undo.checkpoint, true).unwrap();
    assert_eq!(
        fs::read(f.root.join("src/a.txt")).unwrap(),
        "café\r\n".as_bytes()
    );
}

#[test]
fn delete_file_restores_exact_text_after_reopen() {
    let f = Fixture::new();
    let w = f.open();
    fs::write(f.root.join("x"), "á\r\n").unwrap();
    let result = apply(&w, &delete("x"));
    assert!(!f.root.join("x").exists());
    drop(w);
    f.open().undo_structure(&result.checkpoint, true).unwrap();
    assert_eq!(fs::read(f.root.join("x")).unwrap(), "á\r\n".as_bytes());
}

#[test]
fn empty_directory_is_observed_and_restorable() {
    let f = Fixture::new();
    let w = f.open();
    let old = w.structure().unwrap();
    fs::create_dir(f.root.join("empty")).unwrap();
    assert_ne!(old, w.structure().unwrap());
    let result = apply(&w, &rmdir("empty"));
    assert_eq!(w.structure().unwrap(), old);
    w.undo_structure(&result.checkpoint, true).unwrap();
    assert!(f.root.join("empty").is_dir());
}

#[test]
fn move_nonempty_directory_and_binary_file_then_undo() {
    let f = Fixture::new();
    let w = f.open();
    fs::create_dir_all(f.root.join("src/nested/empty")).unwrap();
    fs::write(f.root.join("src/nested/a"), [0, 255]).unwrap();
    let before = w.structure().unwrap();
    let moved = apply(&w, &mv("src", "renamed"));
    assert!(f.root.join("renamed/nested/empty").is_dir());
    assert_eq!(fs::read(f.root.join("renamed/nested/a")).unwrap(), [0, 255]);
    w.undo_structure(&moved.checkpoint, true).unwrap();
    assert_eq!(w.structure().unwrap(), before);
    apply(&w, &mv("src/nested/a", "binary"));
    assert_eq!(fs::read(f.root.join("binary")).unwrap(), [0, 255]);
}

#[test]
fn rejects_overwrite_case_alias_missing_parent_and_traversal() {
    let f = Fixture::new();
    let w = f.open();
    fs::write(f.root.join("a"), "original").unwrap();
    let before = w.structure().unwrap().structure_sha256;
    for op in [
        file("a", "new"),
        file("A", "new"),
        file("missing/x", "new"),
        file("../x", "new"),
        file(".env", "new"),
        dir("CON"),
        mv("a", "a"),
    ] {
        assert!(w.review_structure(&before, &op).is_err());
    }
    assert_eq!(fs::read(f.root.join("a")).unwrap(), b"original");
    assert_eq!(fs::read_dir(&f.control).unwrap().count(), 1);
}

#[test]
fn refuses_nonempty_directory_deletion_and_move_into_self() {
    let f = Fixture::new();
    let w = f.open();
    fs::create_dir_all(f.root.join("src/nested")).unwrap();
    let before = w.structure().unwrap().structure_sha256;
    assert!(w.review_structure(&before, &rmdir("src")).is_err());
    assert!(
        w.review_structure(&before, &mv("src", "src/nested/moved"))
            .is_err()
    );
}

#[test]
fn excluded_descendant_blocks_move_and_delete() {
    let f = Fixture::new();
    let w = f.open();
    fs::create_dir(f.root.join("src")).unwrap();
    fs::write(f.root.join("src/.env"), "hidden").unwrap();
    let before = w.structure().unwrap().structure_sha256;
    assert!(w.review_structure(&before, &mv("src", "other")).is_err());
    assert!(w.review_structure(&before, &rmdir("src")).is_err());
    // Unrelated excluded data does not block eligible file creation.
    apply(&w, &file("ok", "text"));
}

#[test]
fn stale_topology_wrong_approval_and_confirmation_block_writes() {
    let f = Fixture::new();
    let w = f.open();
    let before = w.structure().unwrap().structure_sha256;
    let op = file("new", "text");
    let review = w.review_structure(&before, &op).unwrap();
    assert!(
        w.apply_structure(&before, &op, &review.approval, false)
            .is_err()
    );
    assert!(
        w.apply_structure(&before, &file("new", "other"), &review.approval, true)
            .is_err()
    );
    fs::create_dir(f.root.join("external")).unwrap();
    assert!(
        w.apply_structure(&before, &op, &review.approval, true)
            .is_err()
    );
    assert!(!f.root.join("new").exists());
    assert_eq!(fs::read_dir(&f.control).unwrap().count(), 1);
}

#[test]
fn undo_rejects_unrelated_external_change_and_corrupt_record() {
    let f = Fixture::new();
    let w = f.open();
    let result = apply(&w, &file("x", "text"));
    fs::write(f.root.join("other"), "external").unwrap();
    assert!(w.undo_structure(&result.checkpoint, true).is_err());
    fs::remove_file(f.root.join("other")).unwrap();
    assert!(w.undo_structure(&result.checkpoint, false).is_err());
    fs::write(
        f.control
            .join(format!("structure-{}.json", result.checkpoint)),
        b"bad",
    )
    .unwrap();
    assert!(w.undo_structure(&result.checkpoint, true).is_err());
    assert_eq!(fs::read(f.root.join("x")).unwrap(), b"text");
}

#[test]
fn oversized_nul_and_mislabeled_binary_are_rejected() {
    let f = Fixture::new();
    let w = f.open();
    fs::write(f.root.join("binary"), [0, 1]).unwrap();
    let rev = w.structure().unwrap().structure_sha256;
    assert!(
        w.review_structure(
            &rev,
            &StructureOp::CreateBinary {
                path: "x".into(),
                bytes: b"text".to_vec()
            }
        )
        .is_err()
    );
    assert!(w.review_structure(&rev, &file("x", "\0")).is_err());
    assert!(
        w.review_structure(&rev, &file("x", &"x".repeat(MAX_FILE + 1)))
            .is_err()
    );
    fs::write(f.root.join("large"), vec![1; MAX_FILE + 1]).unwrap();
    assert!(w.structure().is_err());
}

#[test]
fn review_and_checkpoint_cannot_cross_roots() {
    let f = Fixture::new();
    let w = f.open();
    let g = Fixture::new();
    let v = g.open();
    let rev = w.structure().unwrap().structure_sha256;
    let op = file("x", "text");
    let review = w.review_structure(&rev, &op).unwrap();
    assert!(
        v.apply_structure(&rev, &op, &review.approval, true)
            .is_err()
    );
    let done = apply(&w, &op);
    fs::copy(
        f.control
            .join(format!("structure-{}.json", done.checkpoint)),
        g.control
            .join(format!("structure-{}.json", done.checkpoint)),
    )
    .unwrap();
    assert!(v.undo_structure(&done.checkpoint, true).is_err());
}

#[cfg(unix)]
#[test]
fn link_blocks_structural_observation() {
    let f = Fixture::new();
    let w = f.open();
    fs::write(f.root.join("real"), "text").unwrap();
    std::os::unix::fs::symlink(f.root.join("real"), f.root.join("alias")).unwrap();
    assert!(w.structure().is_err());
}

#[test]
fn binary_delete_restore_and_redo_exact_bytes() {
    let f = Fixture::new();
    let w = f.open();
    let bytes = vec![0, 255, 13, 10, 128];
    fs::write(f.root.join("binary"), &bytes).unwrap();
    let deleted = apply(&w, &delete("binary"));
    assert!(!f.root.join("binary").exists());
    let restored = w.undo_structure(&deleted.checkpoint, true).unwrap();
    assert_eq!(fs::read(f.root.join("binary")).unwrap(), bytes);
    w.undo_structure(&restored.checkpoint, true).unwrap();
    assert!(!f.root.join("binary").exists());
}

#[test]
fn binary_creation_uses_same_review_and_checkpoint() {
    let f = Fixture::new();
    let w = f.open();
    let result = apply(
        &w,
        &StructureOp::CreateBinary {
            path: "x".into(),
            bytes: vec![0, 255],
        },
    );
    assert_eq!(fs::read(f.root.join("x")).unwrap(), [0, 255]);
    w.undo_structure(&result.checkpoint, true).unwrap();
    assert!(!f.root.join("x").exists());
}

fn delete_tree(path: &str) -> StructureOp {
    StructureOp::DeleteTree { path: path.into() }
}

#[test]
fn tree_delete_undo_redo_after_reopen_preserves_binary_text_and_empty_dirs() {
    let f = Fixture::new();
    let w = f.open();
    fs::create_dir_all(f.root.join("src/nested/empty")).unwrap();
    fs::write(f.root.join("src/nested/a"), [0, 255, 13, 10]).unwrap();
    fs::write(f.root.join("src/text"), "café\r\n").unwrap();
    fs::write(f.root.join("unrelated"), "keep").unwrap();
    let before = w.structure().unwrap();
    let op = delete_tree("src");
    let review = w.review_structure(&before.structure_sha256, &op).unwrap();
    assert_eq!(review.affected_paths.len(), 5);
    let deleted = apply(&w, &op);
    assert!(!f.root.join("src").exists());
    assert!(
        !f.control
            .join(format!("structure-trash-{}", deleted.checkpoint))
            .exists()
    );
    drop(w);
    let w = f.open();
    let restored = w.undo_structure(&deleted.checkpoint, true).unwrap();
    assert_eq!(w.structure().unwrap(), before);
    assert_eq!(
        fs::read(f.root.join("src/nested/a")).unwrap(),
        [0, 255, 13, 10]
    );
    assert!(f.root.join("src/nested/empty").is_dir());
    w.undo_structure(&restored.checkpoint, true).unwrap();
    assert!(!f.root.join("src").exists());
    assert_eq!(fs::read(f.root.join("unrelated")).unwrap(), b"keep");
}

#[test]
fn recursive_delete_refuses_nested_exclusions_and_root() {
    let f = Fixture::new();
    let w = f.open();
    fs::create_dir_all(f.root.join("src/nested")).unwrap();
    fs::write(f.root.join("src/nested/.env"), "private").unwrap();
    let rev = w.structure().unwrap().structure_sha256;
    assert!(w.review_structure(&rev, &delete_tree("src")).is_err());
    assert!(w.review_structure(&rev, &delete_tree("")).is_err());
    assert!(f.root.join("src/nested/.env").is_file());
    assert_eq!(fs::read_dir(&f.control).unwrap().count(), 1);
}

#[test]
fn tree_delete_stale_review_and_quarantine_collision_leave_source_intact() {
    let f = Fixture::new();
    let w = f.open();
    fs::create_dir(f.root.join("src")).unwrap();
    fs::write(f.root.join("src/a"), "one").unwrap();
    let op = delete_tree("src");
    let before = w.structure().unwrap().structure_sha256;
    let review = w.review_structure(&before, &op).unwrap();
    assert!(
        w.apply_structure(&before, &op, &review.approval, false)
            .is_err()
    );
    fs::write(f.root.join("src/a"), "two").unwrap();
    assert!(
        w.apply_structure(&before, &op, &review.approval, true)
            .is_err()
    );
    fs::write(f.root.join("src/a"), "one").unwrap();
    fs::create_dir(
        f.control
            .join(format!("structure-trash-{}", review.checkpoint)),
    )
    .unwrap();
    assert!(
        w.apply_structure(&before, &op, &review.approval, true)
            .is_err()
    );
    assert_eq!(fs::read(f.root.join("src/a")).unwrap(), b"one");
}

#[test]
fn tree_restore_rejects_escape_missing_parent_and_case_alias() {
    let f = Fixture::new();
    let w = f.open();
    let rev = w.structure().unwrap().structure_sha256;
    for invalid in ["outside", "src/../escape", "src/missing/a", "src/A/x"] {
        let entries = [
            ("src".into(), TreeItem::Directory),
            ("src/a".into(), TreeItem::File { bytes: vec![1] }),
            (invalid.into(), TreeItem::File { bytes: vec![2] }),
        ]
        .into_iter()
        .collect();
        assert!(
            w.review_structure(
                &rev,
                &StructureOp::RestoreTree {
                    path: "src".into(),
                    entries
                }
            )
            .is_err()
        );
    }
    let entries = [
        ("src".into(), TreeItem::Directory),
        ("src/a".into(), TreeItem::Directory),
        ("src/A".into(), TreeItem::Directory),
    ]
    .into_iter()
    .collect();
    assert!(
        w.review_structure(
            &rev,
            &StructureOp::RestoreTree {
                path: "src".into(),
                entries
            }
        )
        .is_err()
    );
    assert!(!f.root.join("src").exists());
}

#[test]
fn recursive_delete_enforces_aggregate_budget_before_mutation() {
    let f = Fixture::new();
    let w = f.open();
    fs::create_dir(f.root.join("src")).unwrap();
    for name in ["a", "b", "c"] {
        fs::write(f.root.join("src").join(name), vec![255; MAX_FILE]).unwrap();
    }
    let rev = w.structure().unwrap().structure_sha256;
    assert!(w.review_structure(&rev, &delete_tree("src")).is_err());
    assert_eq!(fs::read_dir(f.root.join("src")).unwrap().count(), 3);
    assert_eq!(fs::read_dir(&f.control).unwrap().count(), 1);
}

#[test]
fn tree_undo_rejects_destination_created_after_delete() {
    let f = Fixture::new();
    let w = f.open();
    fs::create_dir(f.root.join("src")).unwrap();
    fs::write(f.root.join("src/a"), "original").unwrap();
    let deleted = apply(&w, &delete_tree("src"));
    fs::create_dir(f.root.join("src")).unwrap();
    fs::write(f.root.join("src/a"), "new").unwrap();
    assert!(w.undo_structure(&deleted.checkpoint, true).is_err());
    assert_eq!(fs::read(f.root.join("src/a")).unwrap(), b"new");
}

// Simulate a crash after inverse publication, before or after rename.
// No fault injection in the product filesystem path.
fn interrupted_tree(f: &Fixture, w: &Workspace, moved: bool) -> (String, PathBuf) {
    fs::create_dir_all(f.root.join("src/nested")).unwrap();
    fs::write(f.root.join("src/a"), "text").unwrap();
    fs::write(f.root.join("src/nested/b"), [0, 255]).unwrap();
    let op = delete_tree("src");
    let before = w.structure().unwrap().structure_sha256;
    let review = w.review_structure(&before, &op).unwrap();
    let quarantine = f
        .control
        .join(format!("structure-trash-{}", review.checkpoint));
    fs::create_dir(&quarantine).unwrap();
    // Existing quarantine prevents actual rename but the record is published.
    assert!(
        w.apply_structure(&before, &op, &review.approval, true)
            .is_err()
    );
    if moved {
        fs::rename(f.root.join("src"), quarantine.join("tree")).unwrap();
    }
    (review.checkpoint, quarantine)
}

#[test]
fn quarantine_before_rename_clears_marker_only_after_confirmation() {
    let f = Fixture::new();
    let w = f.open();
    let (id, q) = interrupted_tree(&f, &w, false);
    let before = w.structure().unwrap();
    assert_eq!(w.quarantine_candidates().unwrap(), vec![id.clone()]);
    let r = w.review_quarantine(&id).unwrap();
    assert_eq!(r.state, QuarantineState::BeforeRename);
    assert!(r.remaining_paths.is_empty());
    assert!(w.apply_quarantine(&id, &r.approval, false).is_err());
    assert!(w.apply_quarantine(&id, &"0".repeat(64), true).is_err());
    w.apply_quarantine(&id, &r.approval, true).unwrap();
    assert!(!q.exists());
    assert_eq!(w.structure().unwrap(), before);
    assert!(w.quarantine_candidates().unwrap().is_empty());
}

#[test]
fn quarantine_partial_delete_after_reopen_and_undo() {
    let f = Fixture::new();
    let w = f.open();
    let (id, q) = interrupted_tree(&f, &w, true);
    fs::remove_file(q.join("tree/nested/b")).unwrap();
    drop(w);
    let w = f.open();
    let r = w.review_quarantine(&id).unwrap();
    assert_eq!(r.state, QuarantineState::AfterRename);
    assert_eq!(r.remaining_paths, vec!["src", "src/a", "src/nested"]);
    let after = w.structure().unwrap();
    w.apply_quarantine(&id, &r.approval, true).unwrap();
    assert!(!q.exists());
    assert_eq!(w.structure().unwrap(), after);
    assert!(f.control.join(format!("structure-{id}.json")).is_file());
    w.undo_structure(&id, true).unwrap();
    assert_eq!(fs::read(f.root.join("src/nested/b")).unwrap(), [0, 255]);
    assert_eq!(fs::read(f.root.join("src/a")).unwrap(), b"text");
}

#[test]
fn quarantine_stale_approval_requires_new_review() {
    let f = Fixture::new();
    let w = f.open();
    let (id, q) = interrupted_tree(&f, &w, true);
    let review = w.review_quarantine(&id).unwrap();
    fs::remove_file(q.join("tree/nested/b")).unwrap();
    assert!(w.apply_quarantine(&id, &review.approval, true).is_err());
    assert!(q.join("tree/a").exists());
    let fresh = w.review_quarantine(&id).unwrap();
    w.apply_quarantine(&id, &fresh.approval, true).unwrap();
    assert!(!q.exists());
}

#[test]
fn quarantine_unknown_or_changed_members_are_never_removed() {
    let f = Fixture::new();
    let w = f.open();
    let (id, q) = interrupted_tree(&f, &w, true);
    let r = w.review_quarantine(&id).unwrap();
    fs::write(q.join("tree/.env"), "unknown").unwrap();
    assert!(w.apply_quarantine(&id, &r.approval, true).is_err());
    assert!(w.review_quarantine(&id).is_err());
    assert_eq!(fs::read(q.join("tree/.env")).unwrap(), b"unknown");
    fs::remove_file(q.join("tree/.env")).unwrap();
    fs::write(q.join("tree/a"), "modified").unwrap();
    assert!(w.review_quarantine(&id).is_err());
    assert_eq!(fs::read(q.join("tree/a")).unwrap(), b"modified");
}

#[test]
fn quarantine_refuses_live_drift_and_corrupt_checkpoint() {
    let f = Fixture::new();
    let w = f.open();
    let (id, q) = interrupted_tree(&f, &w, true);
    let r = w.review_quarantine(&id).unwrap();
    fs::write(f.root.join("external"), "change").unwrap();
    assert!(w.apply_quarantine(&id, &r.approval, true).is_err());
    fs::remove_file(f.root.join("external")).unwrap();
    fs::write(f.control.join(format!("structure-{id}.json")), "corrupt").unwrap();
    assert!(w.review_quarantine(&id).is_err());
    assert!(q.join("tree/a").exists());
}

#[test]
fn quarantine_after_all_members_removed_clears_empty_marker() {
    let f = Fixture::new();
    let w = f.open();
    let (id, q) = interrupted_tree(&f, &w, true);
    fs::remove_dir_all(q.join("tree")).unwrap();
    let r = w.review_quarantine(&id).unwrap();
    assert_eq!(r.state, QuarantineState::AfterRename);
    assert!(r.remaining_paths.is_empty());
    w.apply_quarantine(&id, &r.approval, true).unwrap();
    assert!(!q.exists());
    w.undo_structure(&id, true).unwrap();
    assert!(f.root.join("src/nested/b").is_file());
}

#[cfg(unix)]
#[test]
fn quarantine_symlink_is_rejected_without_following() {
    let f = Fixture::new();
    let w = f.open();
    let (id, q) = interrupted_tree(&f, &w, true);
    let outside = f.control.join("outside");
    fs::write(&outside, "text").unwrap();
    fs::remove_file(q.join("tree/a")).unwrap();
    std::os::unix::fs::symlink(&outside, q.join("tree/a")).unwrap();
    assert!(w.review_quarantine(&id).is_err());
    assert_eq!(fs::read(outside).unwrap(), b"text");
}
