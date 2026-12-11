#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_workspace::{
    BufferSide, BufferStatus, DiffInput, ProjectSessions, TextDiff, TextVersion, Workspace,
    compare_structures, diff_text,
};
use std::fs;

fn diff(a: &str, b: &str) -> TextDiff {
    diff_text(&DiffInput {
        before: TextVersion::from_text(a.into()).unwrap(),
        after: TextVersion::from_text(b.into()).unwrap(),
    })
    .unwrap()
}

// Apply exact hunks to the original line sequence without normalizing EOL.
fn reconstruct(base: &str, d: &TextDiff) -> String {
    let lines: Vec<_> = base.split_inclusive('\n').collect();
    let mut out = String::new();
    let mut pos = 0;
    for h in &d.hunks {
        out.push_str(&lines[pos..h.before_start].concat());
        assert_eq!(
            lines[h.before_start..h.before_start + h.before_lines].concat(),
            h.removed.concat()
        );
        out.push_str(&h.inserted.concat());
        pos = h.before_start + h.before_lines;
    }
    out.push_str(&lines[pos..].concat());
    out
}

#[test]
fn exact_multiple_hunks_crlf_unicode_and_missing_final_newline() {
    let a = "a\r\nkeep\r\ncafé\r\nend";
    let b = "A\r\nkeep\r\ncoffee\nend\n";
    let d = diff(a, b);
    assert!(d.granular);
    assert_eq!(d.hunks.len(), 2);
    assert_eq!(reconstruct(a, &d), b);
}

#[test]
fn insert_delete_empty_and_unchanged() {
    for (a, b) in [
        ("", "one\n"),
        ("one\n", ""),
        ("a\nb\n", "b\n"),
        ("a\n", "a\nnew"),
        ("a", "a"),
    ] {
        assert_eq!(reconstruct(a, &diff(a, b)), b);
    }
    assert!(diff("a", "a").hunks.is_empty());
}

#[test]
fn large_dp_falls_back_to_exact_coarse_hunk() {
    let a = "a\n".repeat(1500);
    let b = "b\n".repeat(1500);
    let d = diff(&a, &b);
    assert!(!d.granular);
    assert_eq!(d.hunks.len(), 1);
    assert_eq!(reconstruct(&a, &d), b);
}

#[test]
fn many_lines_do_not_allocate_one_string_per_line() {
    let a = "a\n".repeat(5000);
    let b = "b\n".repeat(5000);
    let d = diff(&a, &b);
    assert!(!d.granular);
    assert_eq!(d.hunks[0].before_lines, 5000);
    assert_eq!(d.hunks[0].removed.len(), 1);
    assert_eq!(reconstruct(&a, &d), b);
}

#[test]
fn bad_hash_and_nul_rejected() {
    let mut before = TextVersion::from_text("old".into()).unwrap();
    before.text = "other".into();
    let after = TextVersion::from_text("new".into()).unwrap();
    assert!(diff_text(&DiffInput { before, after }).is_err());
    assert!(TextVersion::from_text("\0".into()).is_err());
}

fn dirs() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let d = tempfile::tempdir().unwrap();
    let p = fs::canonicalize(d.path()).unwrap();
    let root = p.join("root");
    let control = p.join("control");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&control).unwrap();
    (d, root, control)
}

#[test]
fn compare_structure_detects_empty_directories_and_type_change() {
    let (_d, root, control) = dirs();
    fs::write(root.join("x"), "text").unwrap();
    let w = Workspace::open(&root, &control).unwrap();
    let old = w.structure().unwrap();
    fs::remove_file(root.join("x")).unwrap();
    fs::create_dir(root.join("x")).unwrap();
    fs::create_dir(root.join("empty")).unwrap();
    let new = w.structure().unwrap();
    let delta = compare_structures(&old, &new).unwrap();
    assert_eq!(delta.changes.len(), 2);
    assert_eq!(delta.changes[0].path, "empty");
    assert!(delta.changes[0].before.is_none());
    assert!(delta.changes[1].before.is_some());
    let mut forged = new.clone();
    forged.root_excluded += 1;
    assert!(compare_structures(&old, &forged).is_err());
}

#[test]
fn poll_changes_tracks_successful_baseline_and_buffer_conflicts() {
    let (_d, root, control) = dirs();
    fs::write(root.join("a"), "base").unwrap();
    let mut sessions = ProjectSessions::default();
    sessions.open_folder("p", &root, &control).unwrap();
    let p = sessions.project_mut("p").unwrap();
    let b = p.open_buffer("a").unwrap();
    p.edit("a", &b.text_sha256, "local".into()).unwrap();
    let first = p.poll_changes().unwrap();
    assert_eq!(first.sequence, 1);
    assert!(first.changes.is_none());
    assert_eq!(first.buffers["a"].status, BufferStatus::Dirty);
    fs::write(root.join("a"), "disk").unwrap();
    fs::create_dir(root.join("empty")).unwrap();
    let second = p.poll_changes().unwrap();
    assert_eq!(second.changes.unwrap().changes.len(), 2);
    assert_eq!(second.buffers["a"].status, BufferStatus::Conflict);
    fs::write(root.join("big"), vec![1; ai_workspace::MAX_FILE + 1]).unwrap();
    assert!(p.poll_changes().is_err());
    fs::remove_file(root.join("big")).unwrap();
    fs::remove_file(root.join("a")).unwrap();
    let third = p.poll_changes().unwrap();
    assert_eq!(third.sequence, 3);
    assert_eq!(third.changes.unwrap().changes.len(), 1);
    assert_eq!(third.buffers["a"].status, BufferStatus::Missing);
}

#[test]
fn buffer_diff_selects_base_local_or_disk_without_writing() {
    let (_d, root, control) = dirs();
    fs::write(root.join("a"), "base\n").unwrap();
    let mut sessions = ProjectSessions::default();
    sessions.open_folder("p", &root, &control).unwrap();
    let p = sessions.project_mut("p").unwrap();
    let b = p.open_buffer("a").unwrap();
    p.edit("a", &b.text_sha256, "local\n".into()).unwrap();
    fs::write(root.join("a"), "disk\n").unwrap();
    let d = p
        .diff_buffer("a", BufferSide::Local, BufferSide::Disk)
        .unwrap();
    assert_eq!(reconstruct("local\n", &d), "disk\n");
    let d = p
        .diff_buffer("a", BufferSide::Base, BufferSide::Local)
        .unwrap();
    assert_eq!(reconstruct("base\n", &d), "local\n");
    assert_eq!(fs::read(root.join("a")).unwrap(), b"disk\n");
}
