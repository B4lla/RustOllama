#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_workspace::{digest, BufferStatus, MergeOutcome, Patch, ProjectKind, ProjectSessions,
    RangeEdit, Resolution, Workspace, MAX_FILE};
use std::{fs, path::PathBuf};

struct Fixture { _dir: tempfile::TempDir, root: PathBuf, control: PathBuf }
impl Fixture {
    fn new() -> Self {
        let d = tempfile::tempdir().unwrap();
        let p = fs::canonicalize(d.path()).unwrap();
        let root = p.join("root"); let control = p.join("control");
        fs::create_dir(&root).unwrap(); fs::create_dir(&control).unwrap();
        fs::write(root.join("a"), "abc\r\n").unwrap();
        Self { _dir: d, root, control }
    }
    fn sessions(&self) -> ProjectSessions {
        let mut s = ProjectSessions::default();
        s.open_folder("p", &self.root, &self.control).unwrap(); s
    }
}

#[test]
fn open_multiple_projects_without_cross_root_access() {
    let f = Fixture::new(); let g = Fixture::new(); let mut s = f.sessions();
    fs::create_dir(g.root.join(".git")).unwrap();
    let second = s.open_folder("second", &g.root, &g.control).unwrap();
    assert_eq!(second.kind, ProjectKind::GitDirectoryMarker);
    assert_eq!(s.list().len(), 2);
    let b = s.project_mut("p").unwrap().open_buffer("a").unwrap();
    s.project_mut("p").unwrap().edit("a", &b.text_sha256, "local".into()).unwrap();
    assert_eq!(s.project_mut("second").unwrap().open_buffer("a").unwrap().text, "abc\r\n");
    assert!(s.close("p", false).is_err());
    s.close("p", true).unwrap();
    assert_eq!(s.list().len(), 1);
    assert!(s.project("p").is_err());
}

#[test]
fn rejects_alias_overlapping_paths_and_invalid_id() {
    let f = Fixture::new(); let g = Fixture::new(); let mut s = f.sessions();
    assert!(s.open_folder("alias", &f.root, &g.control).is_err());
    assert!(s.open_folder("other", &g.root, &f.control).is_err());
    assert!(s.open_folder("../id", &g.root, &g.control).is_err());
    assert!(s.open_folder("p", &g.root, &g.control).is_err());
}

#[test]
fn buffer_edits_undo_redo_and_branching_are_memory_only() {
    let f = Fixture::new(); let mut s = f.sessions(); let p = s.project_mut("p").unwrap();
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
    let f = Fixture::new(); let mut s = f.sessions(); let p = s.project_mut("p").unwrap();
    let a = p.open_buffer("a").unwrap();
    let old = p.observe("a").unwrap();
    p.edit("a", &a.text_sha256, "café\r\n".into()).unwrap();
    let observation = p.observe("a").unwrap();
    assert_eq!(observation.status, BufferStatus::Dirty);
    assert!(p.save("a", &old.observation_sha256, true).is_err());
    assert!(p.save("a", &observation.observation_sha256, false).is_err());
    let result = p.save("a", &observation.observation_sha256, true).unwrap().unwrap();
    assert_eq!(fs::read(f.root.join("a")).unwrap(), "café\r\n".as_bytes());
    assert_eq!(p.observe("a").unwrap().status, BufferStatus::Clean);
    s.close("p", false).unwrap();
    let w = Workspace::open(&f.root, &f.control).unwrap();
    w.rollback(&result.checkpoint).unwrap();
    assert_eq!(fs::read(f.root.join("a")).unwrap(), b"abc\r\n");
}

#[test]
fn clean_external_change_requires_explicit_reload() {
    let f = Fixture::new(); let mut s = f.sessions(); let p = s.project_mut("p").unwrap();
    p.open_buffer("a").unwrap();
    fs::write(f.root.join("a"), "external").unwrap();
    let observed = p.observe("a").unwrap();
    assert_eq!(observed.status, BufferStatus::ExternalChanged);
    assert!(p.save("a", &observed.observation_sha256, true).is_err());
    assert!(p.resolve("a", &observed.observation_sha256, Resolution::Reload, false).is_err());
    let b = p.resolve("a", &observed.observation_sha256, Resolution::Reload, true).unwrap();
    assert_eq!(b.text, "external"); assert!(!b.dirty);
}

#[test]
fn disjoint_merge_rebases_and_save_preserves_both_changes() {
    let f = Fixture::new(); let mut s = f.sessions(); let p = s.project_mut("p").unwrap();
    let a = p.open_buffer("a").unwrap();
    p.edit("a", &a.text_sha256, "Abc\r\n".into()).unwrap();
    fs::write(f.root.join("a"), "abC\r\n").unwrap();
    let observed = p.observe("a").unwrap();
    assert_eq!(observed.status, BufferStatus::Conflict);
    assert!(matches!(p.preview_merge("a", &observed.observation_sha256).unwrap(), MergeOutcome::Merged { .. }));
    let merged = p.resolve("a", &observed.observation_sha256, Resolution::Merge, true).unwrap();
    assert_eq!(merged.text, "AbC\r\n"); assert!(merged.dirty); assert!(!merged.can_undo);
    let next = p.observe("a").unwrap();
    p.save("a", &next.observation_sha256, true).unwrap();
    assert_eq!(fs::read(f.root.join("a")).unwrap(), b"AbC\r\n");
}

#[test]
fn overlap_requires_manual_resolution_and_rejects_stale_preview() {
    let f = Fixture::new(); let mut s = f.sessions(); let p = s.project_mut("p").unwrap();
    let a = p.open_buffer("a").unwrap();
    p.edit("a", &a.text_sha256, "Xbc\r\n".into()).unwrap();
    fs::write(f.root.join("a"), "Ybc\r\n").unwrap();
    let observed = p.observe("a").unwrap();
    assert!(matches!(p.preview_merge("a", &observed.observation_sha256).unwrap(), MergeOutcome::Conflict { .. }));
    assert!(p.resolve("a", &observed.observation_sha256, Resolution::Merge, true).is_err());
    fs::write(f.root.join("a"), "Zbc\r\n").unwrap();
    assert!(p.resolve("a", &observed.observation_sha256, Resolution::Manual("XYbc".into()), true).is_err());
    let next = p.observe("a").unwrap();
    let resolved = p.resolve("a", &next.observation_sha256, Resolution::Manual("XZbc".into()), true).unwrap();
    assert_eq!(resolved.text, "XZbc");
    assert_eq!(fs::read(f.root.join("a")).unwrap(), b"Zbc\r\n");
}

#[test]
fn missing_disk_never_recreates_file_and_keeps_buffer() {
    let f = Fixture::new(); let mut s = f.sessions(); let p = s.project_mut("p").unwrap();
    let a = p.open_buffer("a").unwrap();
    p.edit("a", &a.text_sha256, "unsaved".into()).unwrap();
    fs::remove_file(f.root.join("a")).unwrap();
    let observed = p.observe("a").unwrap();
    assert_eq!(observed.status, BufferStatus::Missing);
    assert!(p.save("a", &observed.observation_sha256, true).is_err());
    assert!(p.resolve("a", &observed.observation_sha256, Resolution::KeepLocal, true).is_err());
    assert_eq!(p.buffer_view("a").unwrap().text, "unsaved");
    assert!(!f.root.join("a").exists());
}

#[test]
fn patch_guard_blocks_open_buffers() {
    let f = Fixture::new();
    let w = Workspace::open(&f.root, &f.control).unwrap();
    let revision = w.revision().unwrap().manifest_sha256;
    let patch = Patch { path: "a".into(), expected_sha256: digest(b"abc\r\n"),
        edits: vec![RangeEdit { start: 0, end: 1, replacement: "A".into() }] };
    let review = w.review_patch_at(&revision, &patch).unwrap();
    drop(w);
    let mut s = f.sessions(); let p = s.project_mut("p").unwrap();
    p.open_buffer("a").unwrap();
    assert!(p.apply_closed_patch(&revision, &patch, &review.approval_sha256, true).is_err());
    p.close_buffer("a", false).unwrap();
    p.apply_closed_patch(&revision, &patch, &review.approval_sha256, true).unwrap();
    assert_eq!(fs::read(f.root.join("a")).unwrap(), b"Abc\r\n");
}

#[test]
fn bounded_text_and_history_reject_without_mutating() {
    let f = Fixture::new(); let mut s = f.sessions(); let p = s.project_mut("p").unwrap();
    let a = p.open_buffer("a").unwrap();
    assert!(p.edit("a", &a.text_sha256, "\0".into()).is_err());
    assert!(p.edit("a", &a.text_sha256, "x".repeat(MAX_FILE + 1)).is_err());
    let mut hash = a.text_sha256;
    for i in 0..16 {
        hash = p.edit("a", &hash, format!("{i}")).unwrap().text_sha256;
    }
    assert!(p.edit("a", &hash, "overflow".into()).is_err());
    assert_eq!(p.buffer_view("a").unwrap().text, "15");
}

#[test]
fn search_exposes_disk_not_unsaved_buffer() {
    let f = Fixture::new(); let mut s = f.sessions(); let p = s.project_mut("p").unwrap();
    let a = p.open_buffer("a").unwrap();
    p.edit("a", &a.text_sha256, "unsaved".into()).unwrap();
    assert!(p.search("unsaved", 5).unwrap().hits.is_empty());
    assert_eq!(p.search("abc", 5).unwrap().hits.len(), 1);
}
