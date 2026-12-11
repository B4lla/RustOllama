#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_workspace::{
    ChangeKind, Error, FileKind, MAX_FILE, MergeInput, MergeOutcome, Patch, RangeEdit, Workspace,
    compare_manifests, digest, merge_preview,
};
use std::{fs, path::PathBuf};

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    control: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let parent = fs::canonicalize(dir.path()).unwrap();
        let root = parent.join("project");
        let control = parent.join("control");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&control).unwrap();
        fs::create_dir(root.join("src")).unwrap();
        fs::write(root.join("src/main.txt"), "uno\r\ncafé\r\ntres\r\n").unwrap();
        Self {
            _dir: dir,
            root,
            control,
        }
    }
    fn open(&self) -> Workspace {
        Workspace::open(&self.root, &self.control).unwrap()
    }
    fn file(&self) -> PathBuf {
        self.root.join("src/main.txt")
    }
}
fn edit(start: usize, end: usize, replacement: &str) -> RangeEdit {
    RangeEdit {
        start,
        end,
        replacement: replacement.into(),
    }
}
fn patch(f: &Fixture, edits: Vec<RangeEdit>) -> Patch {
    Patch {
        path: "src/main.txt".into(),
        expected_sha256: digest(&fs::read(f.file()).unwrap()),
        edits,
    }
}
#[test]
fn patch_multiple_hunks_preserves_crlf_and_rollback() {
    let f = Fixture::new();
    let w = f.open();
    let p = patch(&f, vec![edit(0, 3, "one"), edit(5, 10, "coffee")]);
    let review = w.review_patch(&p).unwrap();
    assert_eq!(review.hunks[1].removed, "café");
    assert_eq!(review.hunks[1].start_line, 2);
    assert_eq!(fs::read_dir(&f.control).unwrap().count(), 1);
    let applied = w.apply_patch(&p, &review.review_sha256, true).unwrap();
    assert_eq!(fs::read(f.file()).unwrap(), b"one\r\ncoffee\r\ntres\r\n");
    assert_eq!(review.after_sha256, applied.after);
    w.rollback(&applied.checkpoint).unwrap();
    assert_eq!(digest(&fs::read(f.file()).unwrap()), p.expected_sha256);
}
#[test]
fn patch_conflicts_and_confirmation_do_not_write() {
    let f = Fixture::new();
    let w = f.open();
    let p = patch(&f, vec![edit(0, 3, "agent")]);
    let review = w.review_patch(&p).unwrap();
    assert!(matches!(
        w.apply_patch(&p, &review.review_sha256, false),
        Err(Error::Conflict)
    ));
    let changed = patch(&f, vec![edit(0, 3, "other")]);
    assert!(
        w.apply_patch(&changed, &review.review_sha256, true)
            .is_err()
    );
    fs::write(f.file(), b"human").unwrap();
    assert!(w.apply_patch(&p, &review.review_sha256, true).is_err());
    assert_eq!(fs::read(f.file()).unwrap(), b"human");
    assert_eq!(fs::read_dir(&f.control).unwrap().count(), 1);
}
#[test]
fn patch_rejects_overlap_utf8_invalid_ranges_and_limits() {
    let f = Fixture::new();
    let w = f.open();
    for edits in [
        vec![edit(0, 3, "a"), edit(2, 4, "b")],
        vec![edit(9, 10, "x")],
        vec![edit(0, 0, "x"), edit(0, 0, "y")],
        vec![edit(4, 2, "x")],
        vec![edit(0, 1, "\0")],
        vec![edit(0, 0, &"x".repeat(MAX_FILE + 1))],
    ] {
        assert!(w.review_patch(&patch(&f, edits)).is_err());
    }
    assert!(w.review_patch(&patch(&f, vec![edit(0, 3, "uno")])).is_err());
}
#[test]
fn patch_review_is_bound_to_root() {
    let f = Fixture::new();
    let w = f.open();
    let p = patch(&f, vec![edit(0, 3, "agent")]);
    let review = w.review_patch(&p).unwrap();
    let other = Fixture::new();
    let w2 = other.open();
    assert!(w2.apply_patch(&p, &review.review_sha256, true).is_err());
}
fn merge(base: &str, local: &str, incoming: &str) -> MergeOutcome {
    merge_preview(&MergeInput {
        base_sha256: digest(base.as_bytes()),
        base: base.into(),
        local: local.into(),
        incoming: incoming.into(),
    })
    .unwrap()
}
#[test]
fn merge_disjoint_edits_and_unicode() {
    assert_eq!(
        merge("a\r\ncafé\r\nz", "A\r\ncafé\r\nz", "a\r\ncafé\r\nZ"),
        MergeOutcome::Merged {
            text: "A\r\ncafé\r\nZ".into(),
            sha256: digest("A\r\ncafé\r\nZ".as_bytes())
        }
    );
    assert!(matches!(
        merge("café", "cafè", "cafê"),
        MergeOutcome::Conflict { .. }
    ));
}
#[test]
fn merge_insertions_conflict_and_noop_is_explicit() {
    assert!(matches!(
        merge("ab", "axb", "ayb"),
        MergeOutcome::Conflict { .. }
    ));
    assert!(matches!(
        merge("abc", "Abc", "aXbc"),
        MergeOutcome::Conflict { .. }
    ));
    assert_eq!(
        merge("abc", "Abc", "Abc"),
        MergeOutcome::Unchanged {
            sha256: digest(b"Abc")
        }
    );
    assert_eq!(
        merge("abc", "abc", "abcd"),
        MergeOutcome::Merged {
            text: "abcd".into(),
            sha256: digest(b"abcd")
        }
    );
    let bad = MergeInput {
        base_sha256: digest(b"wrong"),
        base: "abc".into(),
        local: "abc".into(),
        incoming: "z".into(),
    };
    assert!(merge_preview(&bad).is_err());
}
#[test]
fn manifest_is_deterministic_and_metadata_only() {
    let f = Fixture::new();
    let w = f.open();
    fs::write(f.root.join(".env"), b"fixture secret").unwrap();
    fs::write(f.root.join("blob"), b"\0binary").unwrap();
    let first = w.manifest().unwrap();
    assert_eq!(first, w.manifest().unwrap());
    assert_eq!(first.files.len(), 2);
    assert_eq!(first.excluded, 1);
    assert_eq!(first.unobserved, 0);
    assert_eq!(first.files[0].kind, FileKind::Binary);
    let json = serde_json::to_string(&first).unwrap();
    assert!(!json.contains("fixture secret"));
    assert!(!json.contains("café"));
    assert!(first.validate().is_ok());
}
#[test]
fn manifest_diff_without_git_and_rename_hint() {
    let f = Fixture::new();
    let w = f.open();
    fs::write(f.root.join("old.txt"), b"same").unwrap();
    let base = w.manifest().unwrap();
    fs::rename(f.root.join("old.txt"), f.root.join("new.txt")).unwrap();
    fs::write(f.file(), b"edited").unwrap();
    let after = w.manifest().unwrap();
    let diff = compare_manifests(&base, &after).unwrap();
    assert_eq!(diff.changes.len(), 3);
    assert_eq!(diff.rename_hints.len(), 1);
    assert_eq!(diff.rename_hints[0].from, "old.txt");
    assert!(diff.changes.iter().any(|c| c.kind == ChangeKind::Modified));
    let mut changed = after.clone();
    changed.files[0].bytes += 1;
    assert!(compare_manifests(&base, &changed).is_err());
}
#[test]
fn incomplete_and_cross_root_manifests_do_not_infer_deletions() {
    let f = Fixture::new();
    let w = f.open();
    let before = w.manifest().unwrap();
    fs::write(f.file(), vec![b'x'; MAX_FILE + 1]).unwrap();
    let after = w.manifest().unwrap();
    assert_eq!(after.unobserved, 1);
    assert!(compare_manifests(&before, &after).is_err());
    let f2 = Fixture::new();
    assert!(compare_manifests(&before, &f2.open().manifest().unwrap()).is_err());
}
#[test]
fn ambiguous_rename_candidates_are_not_reported() {
    let f = Fixture::new();
    let w = f.open();
    fs::write(f.root.join("a"), b"same").unwrap();
    fs::write(f.root.join("b"), b"same").unwrap();
    let base = w.manifest().unwrap();
    fs::rename(f.root.join("a"), f.root.join("c")).unwrap();
    fs::rename(f.root.join("b"), f.root.join("d")).unwrap();
    assert!(
        compare_manifests(&base, &w.manifest().unwrap())
            .unwrap()
            .rename_hints
            .is_empty()
    );
}
#[test]
fn global_search_is_bounded_and_hash_bound() {
    let f = Fixture::new();
    let w = f.open();
    fs::write(f.root.join("a"), "café café").unwrap();
    fs::write(f.root.join("binary"), b"\0caf\xc3\xa9").unwrap();
    fs::write(f.root.join(".env"), "café").unwrap();
    let result = w.search_tree("café", 2).unwrap();
    assert_eq!(result.hits.len(), 2);
    assert!(result.truncated);
    assert_eq!(result.excluded, 1);
    assert_eq!(result.binary, 1);
    assert_eq!(result.hits[1].byte_offset, 6);
    assert_eq!(result.hits[1].sha256, digest("café café".as_bytes()));
    let all = w.search_tree("café", 3).unwrap();
    assert!(!all.truncated);
    assert_eq!(all.hits[2].line, 2);
    assert!(w.search_tree("", 1).is_err());
}
#[cfg(unix)]
#[test]
fn tree_does_not_follow_links_or_accept_case_collisions() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    let w = f.open();
    symlink(f.file(), f.root.join("alias")).unwrap();
    let m = w.manifest().unwrap();
    assert_eq!(m.unobserved, 1);
    assert!(!m.files.iter().any(|f| f.path == "alias"));
    fs::write(f.root.join("Case"), b"a").unwrap();
    fs::write(f.root.join("case"), b"b").unwrap();
    // A case-insensitive filesystem may have treated the second write as
    // replacement; only require rejection if both spellings really exist.
    let names = fs::read_dir(&f.root)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name() == "Case" || e.file_name() == "case")
        .count();
    if names == 2 {
        assert!(w.manifest().is_err());
    }
}

#[test]
fn revision_search_and_truncation_are_bound() {
    let f = Fixture::new();
    let w = f.open();
    fs::write(f.root.join("a"), "uno uno").unwrap();
    let rev = w.revision().unwrap();
    let result = w.search_tree_at(&rev.manifest_sha256, "uno", 1).unwrap();
    assert!(result.truncated);
    assert_eq!(result.manifest_sha256, rev.manifest_sha256);
    fs::write(f.root.join("a"), "new").unwrap();
    assert!(matches!(
        w.search_tree_at(&rev.manifest_sha256, "uno", 1),
        Err(Error::Conflict)
    ));
}

#[test]
fn revision_review_apply_and_undo() {
    let f = Fixture::new();
    let w = f.open();
    let rev = w.revision().unwrap();
    let p = patch(&f, vec![edit(0, 3, "one")]);
    let review = w.review_patch_at(&rev.manifest_sha256, &p).unwrap();
    let applied = w
        .apply_patch_at(&rev.manifest_sha256, &p, &review.approval_sha256, true)
        .unwrap();
    assert_eq!(review.patch.after_sha256, applied.after);
    assert!(w.require_revision(&rev.manifest_sha256).is_err());
    assert!(
        w.apply_patch_at(&rev.manifest_sha256, &p, &review.approval_sha256, true)
            .is_err()
    );
    w.rollback(&applied.checkpoint).unwrap();
    assert_eq!(w.revision().unwrap(), rev);
}

#[test]
fn revision_blocks_drift_in_unrelated_file_and_does_not_checkpoint() {
    let f = Fixture::new();
    let w = f.open();
    fs::write(f.root.join("other.txt"), "base").unwrap();
    let rev = w.revision().unwrap();
    let p = patch(&f, vec![edit(0, 3, "one")]);
    let review = w.review_patch_at(&rev.manifest_sha256, &p).unwrap();
    fs::write(f.root.join("other.txt"), "external").unwrap();
    assert!(
        w.apply_patch_at(&rev.manifest_sha256, &p, &review.approval_sha256, true)
            .is_err()
    );
    assert_eq!(digest(&fs::read(f.file()).unwrap()), p.expected_sha256);
    assert_eq!(fs::read_dir(&f.control).unwrap().count(), 1);
    let next = w.revision().unwrap();
    assert!(
        w.apply_patch_at(&next.manifest_sha256, &p, &review.approval_sha256, true)
            .is_err()
    );
}

#[test]
fn revision_rejects_wrong_approval_and_missing_confirmation() {
    let f = Fixture::new();
    let w = f.open();
    let rev = w.revision().unwrap();
    let p = patch(&f, vec![edit(0, 3, "one")]);
    let review = w.review_patch_at(&rev.manifest_sha256, &p).unwrap();
    assert!(
        w.apply_patch_at(&rev.manifest_sha256, &p, &review.approval_sha256, false)
            .is_err()
    );
    assert!(
        w.apply_patch_at(&rev.manifest_sha256, &p, &review.patch.review_sha256, true)
            .is_err()
    );
    let other_patch = patch(&f, vec![edit(0, 3, "two")]);
    assert!(
        w.apply_patch_at(
            &rev.manifest_sha256,
            &other_patch,
            &review.approval_sha256,
            true
        )
        .is_err()
    );
    assert!(w.require_revision("bad").is_err());
    assert_eq!(fs::read_dir(&f.control).unwrap().count(), 1);
}

#[test]
fn revision_reports_external_add_remove_and_modify() {
    let f = Fixture::new();
    let w = f.open();
    fs::write(f.root.join("old.txt"), "old").unwrap();
    let base = w.revision().unwrap();
    fs::remove_file(f.root.join("old.txt")).unwrap();
    fs::write(f.root.join("new.txt"), "new").unwrap();
    fs::write(f.file(), "modified").unwrap();
    let diff = w.changes_since(&base).unwrap();
    assert_eq!(diff.changes.len(), 3);
    for kind in [ChangeKind::Added, ChangeKind::Removed, ChangeKind::Modified] {
        assert!(diff.changes.iter().any(|c| c.kind == kind));
    }
}

#[test]
fn strict_revision_rejects_unobserved_and_other_root() {
    let f = Fixture::new();
    let w = f.open();
    let base = w.revision().unwrap();
    let other = Fixture::new();
    let w2 = other.open();
    assert!(w2.require_revision(&base.manifest_sha256).is_err());
    assert!(w2.changes_since(&base).is_err());
    fs::write(f.root.join("large"), vec![b'x'; MAX_FILE + 1]).unwrap();
    assert!(w.revision().is_err());
    assert!(w.changes_since(&base).is_err());
    assert!(w.search_tree_at(&base.manifest_sha256, "uno", 5).is_err());
}

#[test]
fn strict_revision_documents_excluded_content_boundary() {
    let f = Fixture::new();
    let w = f.open();
    fs::write(f.root.join(".env"), "first").unwrap();
    let base = w.revision().unwrap();
    fs::write(f.root.join(".env"), "second").unwrap();
    assert_eq!(base, w.revision().unwrap());
    assert!(w.changes_since(&base).unwrap().changes.is_empty());
}
