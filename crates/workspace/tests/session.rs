#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_workspace::{
    BufferStatus, MAX_FILE, MergeOutcome, Patch, ProjectKind, ProjectSessions, RangeEdit,
    Resolution, StructureOp, Workspace, digest,
};
use std::{fs, path::PathBuf};

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    control: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let d = tempfile::tempdir().unwrap();
        let p = fs::canonicalize(d.path()).unwrap();
        let root = p.join("root");
        let control = p.join("control");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&control).unwrap();
        fs::write(root.join("a"), "abc\r\n").unwrap();
        Self {
            _dir: d,
            root,
            control,
        }
    }
    fn sessions(&self) -> ProjectSessions {
        let mut s = ProjectSessions::default();
        s.open_folder("p", &self.root, &self.control).unwrap();
        s
    }
}

#[test]
fn open_multiple_projects_without_cross_root_access() {
    let f = Fixture::new();
    let g = Fixture::new();
    let mut s = f.sessions();
    fs::create_dir(g.root.join(".git")).unwrap();
    let second = s.open_folder("second", &g.root, &g.control).unwrap();
    assert_eq!(second.kind, ProjectKind::GitDirectoryMarker);
    assert_eq!(s.list().len(), 2);
    let b = s.project_mut("p").unwrap().open_buffer("a").unwrap();
    s.project_mut("p")
        .unwrap()
        .edit("a", &b.text_sha256, "local".into())
        .unwrap();
    assert_eq!(
        s.project_mut("second")
            .unwrap()
            .open_buffer("a")
            .unwrap()
            .text,
        "abc\r\n"
    );
    assert!(s.close("p", false).is_err());
    s.close("p", true).unwrap();
    assert_eq!(s.list().len(), 1);
    assert!(s.project("p").is_err());
}

#[test]
fn rejects_alias_overlapping_paths_and_invalid_id() {
    let f = Fixture::new();
    let g = Fixture::new();
    let mut s = f.sessions();
    assert!(s.open_folder("alias", &f.root, &g.control).is_err());
    assert!(s.open_folder("other", &g.root, &f.control).is_err());
    assert!(s.open_folder("../id", &g.root, &g.control).is_err());
    assert!(s.open_folder("p", &g.root, &g.control).is_err());
}

#[test]
fn buffer_edits_undo_redo_and_branching_are_memory_only() {
    let f = Fixture::new();
    let mut s = f.sessions();
    let p = s.project_mut("p").unwrap();
    let a = p.open_buffer("a").unwrap();
    let b = p.edit("a", &a.text_sha256, "one".into()).unwrap();
    assert!(p.edit("a", &a.text_sha256, "stale".into()).is_err());
    let c = p.undo("a", &b.text_sha256).unwrap();
    assert_eq!(c.text, a.text);
    assert!(c.can_redo);
    let d = p.redo("a", &c.text_sha256).unwrap();
    assert_eq!(d.text, b.text);
    let e = p.undo("a", &d.text_sha256).unwrap();
    let changed = p.edit("a", &e.text_sha256, "two".into()).unwrap();
    assert!(!changed.can_redo);
    assert_eq!(fs::read(f.root.join("a")).unwrap(), b"abc\r\n");
    assert!(p.close_buffer("a", false).is_err());
}

#[test]
fn save_requires_exact_observation_and_creates_checkpoint() {
    let f = Fixture::new();
    let mut s = f.sessions();
    let p = s.project_mut("p").unwrap();
    let a = p.open_buffer("a").unwrap();
    let old = p.observe("a").unwrap();
    p.edit("a", &a.text_sha256, "café\r\n".into()).unwrap();
    let observation = p.observe("a").unwrap();
    assert_eq!(observation.status, BufferStatus::Dirty);
    assert!(p.save("a", &old.observation_sha256, true).is_err());
    assert!(p.save("a", &observation.observation_sha256, false).is_err());
    let result = p
        .save("a", &observation.observation_sha256, true)
        .unwrap()
        .unwrap();
    assert_eq!(fs::read(f.root.join("a")).unwrap(), "café\r\n".as_bytes());
    assert_eq!(p.observe("a").unwrap().status, BufferStatus::Clean);
    s.close("p", false).unwrap();
    let w = Workspace::open(&f.root, &f.control).unwrap();
    w.rollback(&result.checkpoint).unwrap();
    assert_eq!(fs::read(f.root.join("a")).unwrap(), b"abc\r\n");
}

#[test]
fn clean_external_change_requires_explicit_reload() {
    let f = Fixture::new();
    let mut s = f.sessions();
    let p = s.project_mut("p").unwrap();
    p.open_buffer("a").unwrap();
    fs::write(f.root.join("a"), "external").unwrap();
    let observed = p.observe("a").unwrap();
    assert_eq!(observed.status, BufferStatus::ExternalChanged);
    assert!(p.save("a", &observed.observation_sha256, true).is_err());
    assert!(
        p.resolve("a", &observed.observation_sha256, Resolution::Reload, false)
            .is_err()
    );
    let b = p
        .resolve("a", &observed.observation_sha256, Resolution::Reload, true)
        .unwrap();
    assert_eq!(b.text, "external");
    assert!(!b.dirty);
}

#[test]
fn disjoint_merge_rebases_and_save_preserves_both_changes() {
    let f = Fixture::new();
    let mut s = f.sessions();
    let p = s.project_mut("p").unwrap();
    let a = p.open_buffer("a").unwrap();
    p.edit("a", &a.text_sha256, "Abc\r\n".into()).unwrap();
    fs::write(f.root.join("a"), "abC\r\n").unwrap();
    let observed = p.observe("a").unwrap();
    assert_eq!(observed.status, BufferStatus::Conflict);
    assert!(matches!(
        p.preview_merge("a", &observed.observation_sha256).unwrap(),
        MergeOutcome::Merged { .. }
    ));
    let merged = p
        .resolve("a", &observed.observation_sha256, Resolution::Merge, true)
        .unwrap();
    assert_eq!(merged.text, "AbC\r\n");
    assert!(merged.dirty);
    assert!(!merged.can_undo);
    let next = p.observe("a").unwrap();
    p.save("a", &next.observation_sha256, true).unwrap();
    assert_eq!(fs::read(f.root.join("a")).unwrap(), b"AbC\r\n");
}

#[test]
fn overlap_requires_manual_resolution_and_rejects_stale_preview() {
    let f = Fixture::new();
    let mut s = f.sessions();
    let p = s.project_mut("p").unwrap();
    let a = p.open_buffer("a").unwrap();
    p.edit("a", &a.text_sha256, "Xbc\r\n".into()).unwrap();
    fs::write(f.root.join("a"), "Ybc\r\n").unwrap();
    let observed = p.observe("a").unwrap();
    assert!(matches!(
        p.preview_merge("a", &observed.observation_sha256).unwrap(),
        MergeOutcome::Conflict { .. }
    ));
    assert!(
        p.resolve("a", &observed.observation_sha256, Resolution::Merge, true)
            .is_err()
    );
    fs::write(f.root.join("a"), "Zbc\r\n").unwrap();
    assert!(
        p.resolve(
            "a",
            &observed.observation_sha256,
            Resolution::Manual("XYbc".into()),
            true
        )
        .is_err()
    );
    let next = p.observe("a").unwrap();
    let resolved = p
        .resolve(
            "a",
            &next.observation_sha256,
            Resolution::Manual("XZbc".into()),
            true,
        )
        .unwrap();
    assert_eq!(resolved.text, "XZbc");
    assert_eq!(fs::read(f.root.join("a")).unwrap(), b"Zbc\r\n");
}

#[test]
fn missing_disk_never_recreates_file_and_keeps_buffer() {
    let f = Fixture::new();
    let mut s = f.sessions();
    let p = s.project_mut("p").unwrap();
    let a = p.open_buffer("a").unwrap();
    p.edit("a", &a.text_sha256, "unsaved".into()).unwrap();
    fs::remove_file(f.root.join("a")).unwrap();
    let observed = p.observe("a").unwrap();
    assert_eq!(observed.status, BufferStatus::Missing);
    assert!(p.save("a", &observed.observation_sha256, true).is_err());
    assert!(
        p.resolve(
            "a",
            &observed.observation_sha256,
            Resolution::KeepLocal,
            true
        )
        .is_err()
    );
    assert_eq!(p.buffer_view("a").unwrap().text, "unsaved");
    assert!(!f.root.join("a").exists());
}

#[test]
fn patch_guard_blocks_open_buffers() {
    let f = Fixture::new();
    let mut s = f.sessions();
    let p = s.project_mut("p").unwrap();
    let revision = p.revision().unwrap().manifest_sha256;
    let patch = Patch {
        path: "a".into(),
        expected_sha256: digest(b"abc\r\n"),
        edits: vec![RangeEdit {
            start: 0,
            end: 1,
            replacement: "A".into(),
        }],
    };
    let review = p.review_closed_patch(&revision, &patch).unwrap();
    p.open_buffer("a").unwrap();
    assert!(p.review_closed_patch(&revision, &patch).is_err());
    assert!(
        p.apply_closed_patch(&revision, &patch, &review.approval_sha256, true)
            .is_err()
    );
    p.close_buffer("a", false).unwrap();
    p.apply_closed_patch(&revision, &patch, &review.approval_sha256, true)
        .unwrap();
    assert_eq!(fs::read(f.root.join("a")).unwrap(), b"Abc\r\n");
}

#[test]
fn bounded_text_and_history_reject_without_mutating() {
    let f = Fixture::new();
    let mut s = f.sessions();
    let p = s.project_mut("p").unwrap();
    let a = p.open_buffer("a").unwrap();
    assert!(p.edit("a", &a.text_sha256, "\0".into()).is_err());
    assert!(
        p.edit("a", &a.text_sha256, "x".repeat(MAX_FILE + 1))
            .is_err()
    );
    let mut hash = a.text_sha256;
    for i in 0..16 {
        hash = p.edit("a", &hash, format!("{i}")).unwrap().text_sha256;
    }
    assert!(p.edit("a", &hash, "overflow".into()).is_err());
    assert_eq!(p.buffer_view("a").unwrap().text, "15");
}

#[test]
fn search_exposes_disk_not_unsaved_buffer() {
    let f = Fixture::new();
    let mut s = f.sessions();
    let p = s.project_mut("p").unwrap();
    let a = p.open_buffer("a").unwrap();
    p.edit("a", &a.text_sha256, "unsaved".into()).unwrap();
    assert!(p.search("unsaved", 5).unwrap().hits.is_empty());
    assert_eq!(p.search("abc", 5).unwrap().hits.len(), 1);
}

#[test]
fn structural_review_rejects_clean_dirty_and_nested_buffers() {
    let f = Fixture::new();
    let mut s = f.sessions();
    fs::create_dir_all(f.root.join("src/nested")).unwrap();
    fs::write(f.root.join("src/nested/a"), "base").unwrap();
    let p = s.project_mut("p").unwrap();
    let b = p.open_buffer("src/nested/a").unwrap();
    let rev = p.structure().unwrap().structure_sha256;
    let ops = [
        StructureOp::DeleteFile {
            path: "src/nested/a".into(),
        },
        StructureOp::DeleteTree { path: "src".into() },
        StructureOp::Move {
            from: "src".into(),
            to: "other".into(),
        },
    ];
    for op in &ops {
        assert!(p.review_structure(&rev, op).is_err());
    }
    p.edit("src/nested/a", &b.text_sha256, "unsaved".into())
        .unwrap();
    for op in &ops {
        assert!(p.review_structure(&rev, op).is_err());
    }
    assert!(p.close_buffer("src/nested/a", false).is_err());
    assert_eq!(
        fs::read_to_string(f.root.join("src/nested/a")).unwrap(),
        "base"
    );
    assert_eq!(p.buffer_view("src/nested/a").unwrap().text, "unsaved");
}

#[test]
fn structural_apply_rechecks_buffers_opened_after_review() {
    let f = Fixture::new();
    let mut s = f.sessions();
    let p = s.project_mut("p").unwrap();
    let rev = p.structure().unwrap().structure_sha256;
    let op = StructureOp::DeleteFile { path: "a".into() };
    let review = p.review_structure(&rev, &op).unwrap();
    p.open_buffer("a").unwrap();
    assert!(
        p.apply_structure(&rev, &op, &review.approval, true)
            .is_err()
    );
    assert_eq!(fs::read(f.root.join("a")).unwrap(), b"abc\r\n");
    p.close_buffer("a", false).unwrap();
    assert!(
        p.apply_structure(&rev, &op, &review.approval, false)
            .is_err()
    );
    assert!(p.apply_structure(&rev, &op, &"0".repeat(64), true).is_err());
    let fresh = p.review_structure(&rev, &op).unwrap();
    p.apply_structure(&rev, &op, &fresh.approval, true).unwrap();
    assert!(!f.root.join("a").exists());
}

#[test]
fn unrelated_dirty_buffer_survives_structure_and_inverse() {
    let f = Fixture::new();
    let mut s = f.sessions();
    fs::create_dir_all(f.root.join("src")).unwrap();
    fs::create_dir_all(f.root.join("src2")).unwrap();
    fs::write(f.root.join("src/a"), "delete").unwrap();
    fs::write(f.root.join("src2/a"), "keep").unwrap();
    let p = s.project_mut("p").unwrap();
    let b = p.open_buffer("src2/a").unwrap();
    let edited = p.edit("src2/a", &b.text_sha256, "unsaved".into()).unwrap();
    let rev = p.structure().unwrap().structure_sha256;
    let op = StructureOp::DeleteTree { path: "src".into() };
    let review = p.review_structure(&rev, &op).unwrap();
    let done = p
        .apply_structure(&rev, &op, &review.approval, true)
        .unwrap();
    let undo = p.review_structure_undo(&done.checkpoint).unwrap();
    let restored = p
        .apply_structure_undo(&done.checkpoint, &undo.approval, true)
        .unwrap();
    assert_eq!(restored.after, rev);
    assert_eq!(p.buffer_view("src2/a").unwrap(), edited);
    assert_eq!(fs::read(f.root.join("src2/a")).unwrap(), b"keep");
    assert_eq!(fs::read(f.root.join("src/a")).unwrap(), b"delete");
}

#[test]
fn undo_and_redo_recheck_open_buffers_and_approval() {
    let f = Fixture::new();
    let mut s = f.sessions();
    let p = s.project_mut("p").unwrap();
    let op = StructureOp::CreateFile {
        path: "new".into(),
        text: "new".into(),
    };
    let rev = p.structure().unwrap().structure_sha256;
    let r = p.review_structure(&rev, &op).unwrap();
    let done = p.apply_structure(&rev, &op, &r.approval, true).unwrap();
    let undo = p.review_structure_undo(&done.checkpoint).unwrap();
    assert!(
        p.apply_structure_undo(&done.checkpoint, &r.approval, true)
            .is_err()
    );
    assert!(
        p.apply_structure_undo(&done.checkpoint, &undo.approval, false)
            .is_err()
    );
    p.open_buffer("new").unwrap();
    assert!(p.review_structure_undo(&done.checkpoint).is_err());
    assert!(
        p.apply_structure_undo(&done.checkpoint, &undo.approval, true)
            .is_err()
    );
    p.close_buffer("new", false).unwrap();
    let fresh = p.review_structure_undo(&done.checkpoint).unwrap();
    let undone = p
        .apply_structure_undo(&done.checkpoint, &fresh.approval, true)
        .unwrap();
    assert!(!f.root.join("new").exists());
    let redo = p.review_structure_undo(&undone.checkpoint).unwrap();
    p.apply_structure_undo(&undone.checkpoint, &redo.approval, true)
        .unwrap();
    assert_eq!(fs::read(f.root.join("new")).unwrap(), b"new");
}

#[test]
fn missing_buffer_blocks_move_destination_and_case_alias() {
    let f = Fixture::new();
    let mut s = f.sessions();
    fs::create_dir_all(f.root.join("src")).unwrap();
    fs::create_dir_all(f.root.join("dest/nested")).unwrap();
    fs::write(f.root.join("src/a"), "source").unwrap();
    fs::write(f.root.join("dest/nested/a"), "local").unwrap();
    let p = s.project_mut("p").unwrap();
    p.open_buffer("dest/nested/a").unwrap();
    fs::remove_dir_all(f.root.join("dest")).unwrap();
    assert_eq!(
        p.observe("dest/nested/a").unwrap().status,
        BufferStatus::Missing
    );
    let rev = p.structure().unwrap().structure_sha256;
    for target in ["dest", "DEST"] {
        let op = StructureOp::Move {
            from: "src".into(),
            to: target.into(),
        };
        assert!(p.review_structure(&rev, &op).is_err());
    }
    assert_eq!(p.buffer_view("dest/nested/a").unwrap().text, "local");
}

#[test]
fn stale_inverse_rejected_after_unrelated_disk_change() {
    let f = Fixture::new();
    let mut s = f.sessions();
    let p = s.project_mut("p").unwrap();
    let op = StructureOp::DeleteFile { path: "a".into() };
    let rev = p.structure().unwrap().structure_sha256;
    let review = p.review_structure(&rev, &op).unwrap();
    let result = p
        .apply_structure(&rev, &op, &review.approval, true)
        .unwrap();
    let inverse = p.review_structure_undo(&result.checkpoint).unwrap();
    fs::write(f.root.join("external"), "drift").unwrap();
    assert!(
        p.apply_structure_undo(&result.checkpoint, &inverse.approval, true)
            .is_err()
    );
    assert!(!f.root.join("a").exists());
}

#[test]
fn session_structural_checkpoints_cannot_cross_projects() {
    let f = Fixture::new();
    let g = Fixture::new();
    let mut s = f.sessions();
    s.open_folder("other", &g.root, &g.control).unwrap();
    let p = s.project_mut("p").unwrap();
    let rev = p.structure().unwrap().structure_sha256;
    let op = StructureOp::DeleteFile { path: "a".into() };
    let r = p.review_structure(&rev, &op).unwrap();
    let result = p.apply_structure(&rev, &op, &r.approval, true).unwrap();
    let name = format!("structure-{}.json", result.checkpoint);
    fs::copy(f.control.join(&name), g.control.join(&name)).unwrap();
    let other = s.project_mut("other").unwrap();
    assert!(other.review_structure_undo(&result.checkpoint).is_err());
    assert_eq!(fs::read(g.root.join("a")).unwrap(), b"abc\r\n");
}

#[test]
fn successful_structure_is_visible_to_next_poll_without_resetting_baseline() {
    let f = Fixture::new();
    let mut s = f.sessions();
    let p = s.project_mut("p").unwrap();
    let before = p.poll_changes().unwrap();
    let op = StructureOp::CreateDirectory { path: "new".into() };
    let r = p.review_structure(&before.structure_sha256, &op).unwrap();
    p.apply_structure(&before.structure_sha256, &op, &r.approval, true)
        .unwrap();
    let after = p.poll_changes().unwrap();
    assert_eq!(after.sequence, before.sequence + 1);
    let changes = after.changes.unwrap();
    assert_eq!(changes.changes.len(), 1);
    assert_eq!(changes.changes[0].path, "new");
}
