#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_workspace::{StructureOp, StructureResult, Workspace, MAX_FILE};
use std::{fs, path::PathBuf};

struct Fixture { _dir: tempfile::TempDir, root: PathBuf, control: PathBuf }
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let p = fs::canonicalize(dir.path()).unwrap();
        let root = p.join("root"); let control = p.join("control");
        fs::create_dir(&root).unwrap(); fs::create_dir(&control).unwrap();
        Self { _dir: dir, root, control }
    }
    fn open(&self) -> Workspace { Workspace::open(&self.root, &self.control).unwrap() }
}
fn file(path: &str, text: &str) -> StructureOp {
    StructureOp::CreateFile { path: path.into(), text: text.into() }
}
fn dir(path: &str) -> StructureOp { StructureOp::CreateDirectory { path: path.into() } }
fn mv(from: &str, to: &str) -> StructureOp { StructureOp::Move { from: from.into(), to: to.into() } }
fn delete(path: &str) -> StructureOp { StructureOp::DeleteFile { path: path.into() } }
fn rmdir(path: &str) -> StructureOp { StructureOp::DeleteDirectory { path: path.into() } }
fn apply(w: &Workspace, op: &StructureOp) -> StructureResult {
    let before = w.structure().unwrap();
    let review = w.review_structure(&before.structure_sha256, op).unwrap();
    assert_eq!(before, w.structure().unwrap());
    let result = w.apply_structure(&before.structure_sha256, op, &review.approval, true).unwrap();
    assert_eq!(result.after, review.after);
    assert_eq!(result.checkpoint, review.checkpoint);
    assert_eq!(w.structure().unwrap().structure_sha256, result.after);
    result
}

#[test]
fn create_directory_and_utf8_file_with_undo_redo() {
    let f = Fixture::new(); let w = f.open();
    let d = apply(&w, &dir("src"));
    let created = apply(&w, &file("src/a.txt", "café\r\n"));
    assert_eq!(fs::read(f.root.join("src/a.txt")).unwrap(), "café\r\n".as_bytes());
    assert!(w.undo_structure(&d.checkpoint, true).is_err());
    let undo = w.undo_structure(&created.checkpoint, true).unwrap();
    assert!(!f.root.join("src/a.txt").exists());
    w.undo_structure(&undo.checkpoint, true).unwrap();
    assert_eq!(fs::read(f.root.join("src/a.txt")).unwrap(), "café\r\n".as_bytes());
}

#[test]
fn delete_file_restores_exact_text_after_reopen() {
    let f = Fixture::new(); let w = f.open();
    fs::write(f.root.join("x"), "á\r\n").unwrap();
    let result = apply(&w, &delete("x"));
    assert!(!f.root.join("x").exists());
    drop(w);
    f.open().undo_structure(&result.checkpoint, true).unwrap();
    assert_eq!(fs::read(f.root.join("x")).unwrap(), "á\r\n".as_bytes());
}

#[test]
fn empty_directory_is_observed_and_restorable() {
    let f = Fixture::new(); let w = f.open();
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
    let f = Fixture::new(); let w = f.open();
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
    let f = Fixture::new(); let w = f.open();
    fs::write(f.root.join("a"), "original").unwrap();
    let before = w.structure().unwrap().structure_sha256;
    for op in [file("a", "new"), file("A", "new"), file("missing/x", "new"),
        file("../x", "new"), file(".env", "new"), dir("CON"), mv("a", "a")] {
        assert!(w.review_structure(&before, &op).is_err());
    }
    assert_eq!(fs::read(f.root.join("a")).unwrap(), b"original");
    assert_eq!(fs::read_dir(&f.control).unwrap().count(), 1);
}

#[test]
fn refuses_nonempty_directory_deletion_and_move_into_self() {
    let f = Fixture::new(); let w = f.open();
    fs::create_dir_all(f.root.join("src/nested")).unwrap();
    let before = w.structure().unwrap().structure_sha256;
    assert!(w.review_structure(&before, &rmdir("src")).is_err());
    assert!(w.review_structure(&before, &mv("src", "src/nested/moved")).is_err());
}

#[test]
fn excluded_descendant_blocks_move_and_delete() {
    let f = Fixture::new(); let w = f.open();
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
    let f = Fixture::new(); let w = f.open();
    let before = w.structure().unwrap().structure_sha256;
    let op = file("new", "text");
    let review = w.review_structure(&before, &op).unwrap();
    assert!(w.apply_structure(&before, &op, &review.approval, false).is_err());
    assert!(w.apply_structure(&before, &file("new", "other"), &review.approval, true).is_err());
    fs::create_dir(f.root.join("external")).unwrap();
    assert!(w.apply_structure(&before, &op, &review.approval, true).is_err());
    assert!(!f.root.join("new").exists());
    assert_eq!(fs::read_dir(&f.control).unwrap().count(), 1);
}

#[test]
fn undo_rejects_unrelated_external_change_and_corrupt_record() {
    let f = Fixture::new(); let w = f.open();
    let result = apply(&w, &file("x", "text"));
    fs::write(f.root.join("other"), "external").unwrap();
    assert!(w.undo_structure(&result.checkpoint, true).is_err());
    fs::remove_file(f.root.join("other")).unwrap();
    assert!(w.undo_structure(&result.checkpoint, false).is_err());
    fs::write(f.control.join(format!("structure-{}.json", result.checkpoint)), b"bad").unwrap();
    assert!(w.undo_structure(&result.checkpoint, true).is_err());
    assert_eq!(fs::read(f.root.join("x")).unwrap(), b"text");
}

#[test]
fn oversized_nul_and_mislabeled_binary_are_rejected() {
    let f = Fixture::new(); let w = f.open();
    fs::write(f.root.join("binary"), [0, 1]).unwrap();
    let rev = w.structure().unwrap().structure_sha256;
    assert!(w.review_structure(&rev, &StructureOp::CreateBinary { path: "x".into(), bytes: b"text".to_vec() }).is_err());
    assert!(w.review_structure(&rev, &file("x", "\0")).is_err());
    assert!(w.review_structure(&rev, &file("x", &"x".repeat(MAX_FILE + 1))).is_err());
    fs::write(f.root.join("large"), vec![1; MAX_FILE + 1]).unwrap();
    assert!(w.structure().is_err());
}

#[test]
fn review_and_checkpoint_cannot_cross_roots() {
    let f = Fixture::new(); let w = f.open();
    let g = Fixture::new(); let v = g.open();
    let rev = w.structure().unwrap().structure_sha256;
    let op = file("x", "text");
    let review = w.review_structure(&rev, &op).unwrap();
    assert!(v.apply_structure(&rev, &op, &review.approval, true).is_err());
    let done = apply(&w, &op);
    fs::copy(f.control.join(format!("structure-{}.json", done.checkpoint)),
        g.control.join(format!("structure-{}.json", done.checkpoint))).unwrap();
    assert!(v.undo_structure(&done.checkpoint, true).is_err());
}

#[cfg(unix)]
#[test]
fn link_blocks_structural_observation() {
    let f = Fixture::new(); let w = f.open();
    fs::write(f.root.join("real"), "text").unwrap();
    std::os::unix::fs::symlink(f.root.join("real"), f.root.join("alias")).unwrap();
    assert!(w.structure().is_err());
}

#[test]
fn binary_delete_restore_and_redo_exact_bytes() {
    let f = Fixture::new(); let w = f.open();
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
    let f = Fixture::new(); let w = f.open();
    let result = apply(&w, &StructureOp::CreateBinary { path: "x".into(), bytes: vec![0, 255] });
    assert_eq!(fs::read(f.root.join("x")).unwrap(), [0, 255]);
    w.undo_structure(&result.checkpoint, true).unwrap();
    assert!(!f.root.join("x").exists());
}
