#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_workspace::{
    CheckpointStore, Error, FolderBindings, FolderOrigin, ManagedRestoreReview, ProjectSessions,
    RestoreRecoveryAuthority, RestoreRecoveryReview, RestoreRecoveryState, Result, Workspace,
    audit_checkpoint, audit_restored_checkpoint, compare_checkpoint_manifests,
    compare_checkpoint_metadata, compare_checkpoints, digest, inspect_checkpoint,
    restore_checkpoint, review_restore,
};
use std::{collections::BTreeMap, fs, path::PathBuf};

#[derive(Default)]
struct MemoryStore {
    objects: BTreeMap<String, Vec<u8>>,
    manifests: BTreeMap<String, Vec<u8>>,
    puts: usize,
    reads: usize,
    reject_publish: bool,
}
impl CheckpointStore for MemoryStore {
    fn put_object(&mut self, h: &str, b: &[u8]) -> Result<()> {
        assert_eq!(digest(b), h);
        self.puts += 1;
        self.objects.insert(h.into(), b.to_vec());
        Ok(())
    }
    fn get_object(&mut self, h: &str, max: usize) -> Result<Vec<u8>> {
        self.reads += 1;
        let b = self.objects.get(h).ok_or(Error::InvalidCheckpoint)?;
        if b.len() > max {
            return Err(Error::Limit);
        }
        Ok(b.clone())
    }
    fn publish_manifest(&mut self, h: &str, b: &[u8], objects: &[String]) -> Result<()> {
        if self.reject_publish {
            return Err(Error::Conflict);
        }
        assert_eq!(digest(b), h);
        assert!(objects.iter().all(|h| self.objects.contains_key(h)));
        self.manifests.insert(h.into(), b.to_vec());
        Ok(())
    }
    fn get_manifest(&mut self, h: &str, max: usize) -> Result<Vec<u8>> {
        let b = self.manifests.get(h).ok_or(Error::InvalidCheckpoint)?;
        if b.len() > max {
            return Err(Error::Limit);
        }
        Ok(b.clone())
    }
}
struct Fixture {
    _d: tempfile::TempDir,
    root: PathBuf,
    control: PathBuf,
    target: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let d = tempfile::tempdir().unwrap();
        let p = fs::canonicalize(d.path()).unwrap();
        let root = p.join("root");
        let control = p.join("control");
        let target = p.join("restored");
        fs::create_dir_all(root.join("src/empty")).unwrap();
        fs::create_dir(&control).unwrap();
        fs::write(root.join("src/a"), "café\r\n").unwrap();
        fs::write(root.join("copy"), "café\r\n").unwrap();
        fs::write(root.join("binary"), [0, 255, 1]).unwrap();
        fs::write(root.join(".env"), "excluded").unwrap();
        Self {
            _d: d,
            root,
            control,
            target,
        }
    }
    fn open(&self) -> Workspace {
        Workspace::open(&self.root, &self.control).unwrap()
    }
    fn capture(&self, s: &mut MemoryStore) -> String {
        let w = self.open();
        w.create_checkpoint(&w.structure().unwrap().structure_sha256, true, s)
            .unwrap()
            .id()
            .unwrap()
    }
}
#[test]
fn captures_deduplicated_payloads_and_restores_exact_eligible_tree() {
    let f = Fixture::new();
    let mut s = MemoryStore::default();
    let id = f.capture(&mut s);
    assert_eq!(s.puts, 2);
    assert_eq!(s.manifests.len(), 1);
    let r = review_restore(&mut s, &id, &f.target).unwrap();
    assert_eq!(r.excluded, 1);
    let done = restore_checkpoint(&mut s, &r, true).unwrap();
    assert_eq!(done.entries, 5);
    assert_eq!(
        fs::read(f.target.join("src/a")).unwrap(),
        "café\r\n".as_bytes()
    );
    assert_eq!(fs::read(f.target.join("binary")).unwrap(), [0, 255, 1]);
    assert!(f.target.join("src/empty").is_dir());
    assert!(!f.target.join(".env").exists());
    assert!(f.root.join(".env").exists());
    assert!(restore_checkpoint(&mut s, &r, true).is_err());
}
#[test]
fn stale_capture_and_missing_confirmation_publish_nothing() {
    let f = Fixture::new();
    let w = f.open();
    let mut s = MemoryStore::default();
    let rev = w.structure().unwrap().structure_sha256;
    assert!(w.create_checkpoint(&rev, false, &mut s).is_err());
    fs::write(f.root.join("copy"), "changed").unwrap();
    assert!(w.create_checkpoint(&rev, true, &mut s).is_err());
    assert!(s.objects.is_empty());
    assert!(s.manifests.is_empty());
}
#[test]
fn failed_publish_leaves_objects_but_no_manifest() {
    let f = Fixture::new();
    let w = f.open();
    let mut s = MemoryStore {
        reject_publish: true,
        ..Default::default()
    };
    assert!(
        w.create_checkpoint(&w.structure().unwrap().structure_sha256, true, &mut s)
            .is_err()
    );
    assert_eq!(s.objects.len(), 2);
    assert!(s.manifests.is_empty());
}
#[test]
fn corrupt_payload_never_publishes_restore() {
    let f = Fixture::new();
    let mut s = MemoryStore::default();
    let id = f.capture(&mut s);
    let r = review_restore(&mut s, &id, &f.target).unwrap();
    let h = digest(b"\0\xff\x01");
    s.objects.insert(h, vec![0, 255, 2]);
    assert!(restore_checkpoint(&mut s, &r, true).is_err());
    assert!(!f.target.exists());
}
#[test]
fn missing_payload_never_publishes_restore() {
    let f = Fixture::new();
    let mut s = MemoryStore::default();
    let id = f.capture(&mut s);
    let r = review_restore(&mut s, &id, &f.target).unwrap();
    s.objects.clear();
    assert!(restore_checkpoint(&mut s, &r, true).is_err());
    assert!(!f.target.exists());
}
#[test]
fn corrupt_manifest_and_tampered_approval_are_rejected() {
    let f = Fixture::new();
    let mut s = MemoryStore::default();
    let id = f.capture(&mut s);
    let r = review_restore(&mut s, &id, &f.target).unwrap();
    assert!(restore_checkpoint(&mut s, &r, false).is_err());
    let mut forged = r.clone();
    forged.destination = f.target.with_file_name("other");
    assert!(restore_checkpoint(&mut s, &forged, true).is_err());
    s.manifests.insert(id.clone(), b"{}".to_vec());
    assert!(review_restore(&mut s, &id, &f.target).is_err());
    assert!(!f.target.exists());
}
#[test]
fn existing_target_never_overwritten() {
    let f = Fixture::new();
    let mut s = MemoryStore::default();
    let id = f.capture(&mut s);
    let r = review_restore(&mut s, &id, &f.target).unwrap();
    fs::create_dir(&f.target).unwrap();
    fs::write(f.target.join("keep"), "keep").unwrap();
    assert!(restore_checkpoint(&mut s, &r, true).is_err());
    assert_eq!(fs::read(f.target.join("keep")).unwrap(), b"keep");
}
#[test]
fn dirty_buffers_block_disk_checkpoint() {
    let f = Fixture::new();
    let mut sessions = ProjectSessions::default();
    sessions.open_folder("p", &f.root, &f.control).unwrap();
    let p = sessions.project_mut("p").unwrap();
    let b = p.open_buffer("copy").unwrap();
    p.edit("copy", &b.text_sha256, "unsaved".into()).unwrap();
    let rev = p.structure().unwrap().structure_sha256;
    let mut s = MemoryStore::default();
    assert!(p.create_checkpoint(&rev, true, &mut s).is_err());
    assert!(s.objects.is_empty());
}
#[test]
fn same_checkpoint_id_for_same_observed_tree() {
    let f = Fixture::new();
    let mut s = MemoryStore::default();
    let a = f.capture(&mut s);
    let b = f.capture(&mut s);
    assert_eq!(a, b);
}

#[test]
fn metadata_inspection_and_audit_distinguish_logical_and_unique_bytes() {
    let f = Fixture::new();
    let mut s = MemoryStore::default();
    let id = f.capture(&mut s);
    let manifest = inspect_checkpoint(&mut s, &id).unwrap();
    assert_eq!(manifest.id().unwrap(), id);
    assert_eq!(s.reads, 0);
    let audit = audit_checkpoint(&mut s, &id).unwrap();
    assert_eq!(audit.files, 3);
    assert_eq!(audit.directories, 2);
    assert_eq!(audit.unique_objects, 2);
    assert_eq!(audit.excluded, 1);
    let text_bytes = "café\r\n".len() as u64;
    assert_eq!(audit.logical_bytes, 2 * text_bytes + 3);
    assert_eq!(audit.unique_bytes, text_bytes + 3);
    assert_eq!(s.reads, 2);
    assert!(!f.target.exists());
}

#[test]
fn audit_rejects_missing_corrupt_or_wrong_size_payload() {
    let f = Fixture::new();
    let mut s = MemoryStore::default();
    let id = f.capture(&mut s);
    let hash = digest(b"\0\xff\x01");
    for bytes in [vec![0, 255, 2], vec![0, 255], vec![0, 255, 1, 0]] {
        s.objects.insert(hash.clone(), bytes);
        assert!(inspect_checkpoint(&mut s, &id).is_ok());
        assert!(audit_checkpoint(&mut s, &id).is_err());
    }
    s.objects.remove(&hash);
    assert!(audit_checkpoint(&mut s, &id).is_err());
    assert!(!f.target.exists());
}

#[test]
fn malformed_duplicate_object_descriptor_rejected_before_payload_reads() {
    let f = Fixture::new();
    let mut s = MemoryStore::default();
    let id = f.capture(&mut s);
    let mut m = inspect_checkpoint(&mut s, &id).unwrap();
    if let ai_workspace::StructureEntry::File { bytes, .. } =
        m.source.entries.get_mut("copy").unwrap()
    {
        *bytes += 1;
    } else {
        panic!("missing file");
    }
    // Recompute the public structure digest so this tests descriptor
    // consistency rather than merely the old structure hash.
    m.source.structure_sha256 = digest(
        &serde_json::to_vec(&(
            "rust-ai-workspace-structure-v1",
            &m.source.root_sha256,
            m.source.root_excluded,
            &m.source.entries,
        ))
        .unwrap(),
    );
    assert!(m.id().is_err());
    let bytes = serde_json::to_vec(&m).unwrap();
    let forged = digest(&bytes);
    s.manifests.insert(forged.clone(), bytes);
    assert!(audit_checkpoint(&mut s, &forged).is_err());
    assert_eq!(s.reads, 0);
}

#[test]
fn checkpoint_comparison_reports_topology_and_text_or_binary_changes() {
    let f = Fixture::new();
    let mut s = MemoryStore::default();
    let a = f.capture(&mut s);
    fs::remove_dir(f.root.join("src/empty")).unwrap();
    fs::write(f.root.join("binary"), [0, 4]).unwrap();
    fs::write(f.root.join("new"), "new").unwrap();
    let b = f.capture(&mut s);
    let delta = compare_checkpoints(&mut s, &a, &b).unwrap();
    assert_eq!(
        delta
            .changes
            .iter()
            .map(|c| c.path.as_str())
            .collect::<Vec<_>>(),
        vec!["binary", "new", "src/empty"]
    );
    assert_eq!(
        f.open().changes_since_checkpoint(&mut s, &a).unwrap(),
        delta
    );
    assert_eq!(s.reads, 0);
}

#[test]
fn compare_checkpoint_rejects_other_workspace_identity() {
    let a = Fixture::new();
    let b = Fixture::new();
    let mut s = MemoryStore::default();
    let first = a.capture(&mut s);
    let second = b.capture(&mut s);
    assert!(compare_checkpoints(&mut s, &first, &second).is_err());
    assert!(b.open().changes_since_checkpoint(&mut s, &first).is_err());
    assert_eq!(s.reads, 0);
}

#[test]
fn restored_audit_detects_unexpected_excluded_files_and_empty_folder_loss() {
    let f = Fixture::new();
    let mut s = MemoryStore::default();
    let id = f.capture(&mut s);
    let r = review_restore(&mut s, &id, &f.target).unwrap();
    restore_checkpoint(&mut s, &r, true).unwrap();
    let reads = s.reads;
    assert_eq!(
        audit_restored_checkpoint(&mut s, &id, &f.target)
            .unwrap()
            .files,
        3
    );
    fs::write(f.target.join(".env"), "new secret").unwrap();
    assert!(audit_restored_checkpoint(&mut s, &id, &f.target).is_err());
    assert_eq!(fs::read(f.target.join(".env")).unwrap(), b"new secret");
    fs::remove_file(f.target.join(".env")).unwrap();
    fs::remove_dir(f.target.join("src/empty")).unwrap();
    assert!(audit_restored_checkpoint(&mut s, &id, &f.target).is_err());
    assert_eq!(s.reads, reads);
}

#[test]
fn restored_audit_detects_same_size_content_drift_without_mutation() {
    let f = Fixture::new();
    let mut s = MemoryStore::default();
    let id = f.capture(&mut s);
    let r = review_restore(&mut s, &id, &f.target).unwrap();
    restore_checkpoint(&mut s, &r, true).unwrap();
    fs::write(f.target.join("binary"), [0, 255, 2]).unwrap();
    assert!(audit_restored_checkpoint(&mut s, &id, &f.target).is_err());
    assert_eq!(fs::read(f.target.join("binary")).unwrap(), [0, 255, 2]);
}

#[cfg(unix)]
#[test]
fn restored_audit_refuses_symlink_even_with_identical_payload() {
    let f = Fixture::new();
    let mut s = MemoryStore::default();
    let id = f.capture(&mut s);
    let r = review_restore(&mut s, &id, &f.target).unwrap();
    restore_checkpoint(&mut s, &r, true).unwrap();
    fs::remove_file(f.target.join("copy")).unwrap();
    std::os::unix::fs::symlink(f.root.join("copy"), f.target.join("copy")).unwrap();
    assert!(audit_restored_checkpoint(&mut s, &id, &f.target).is_err());
}

#[test]
fn session_checkpoint_comparison_preserves_dirty_buffer() {
    let f = Fixture::new();
    let mut s = MemoryStore::default();
    let id = f.capture(&mut s);
    let mut sessions = ProjectSessions::default();
    sessions.open_folder("p", &f.root, &f.control).unwrap();
    let p = sessions.project_mut("p").unwrap();
    let b = p.open_buffer("copy").unwrap();
    p.edit("copy", &b.text_sha256, "unsaved".into()).unwrap();
    assert!(
        p.changes_since_checkpoint(&mut s, &id)
            .unwrap()
            .changes
            .is_empty()
    );
    assert_eq!(p.buffer_view("copy").unwrap().text, "unsaved");
    assert_eq!(
        fs::read(f.root.join("copy")).unwrap(),
        "café\r\n".as_bytes()
    );
}

// Whole-second fixtures avoid assuming nanosecond precision on all filesystems.
fn set_mtime(path: &std::path::Path, seconds: u64) {
    let file = fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds))
        .unwrap();
}

#[test]
fn metadata_checkpoint_roundtrip_preserves_distinct_file_times_for_same_object() {
    let f = Fixture::new();
    set_mtime(&f.root.join("copy"), 1_700_000_000);
    set_mtime(&f.root.join("src/a"), 1_700_000_002);
    set_mtime(&f.root.join("binary"), 1_700_000_004);
    let w = f.open();
    let review = w.review_metadata_checkpoint().unwrap();
    assert_eq!(review.modified.len(), 3);
    assert_ne!(review.modified["copy"], review.modified["src/a"]);
    let mut store = MemoryStore::default();
    let m = w
        .create_metadata_checkpoint(&review, true, &mut store)
        .unwrap();
    assert_eq!(m.version, 2);
    assert_eq!(m.modified.as_ref(), Some(&review.modified));
    assert_eq!(store.puts, 2);
    let id = m.id().unwrap();
    let r = review_restore(&mut store, &id, &f.target).unwrap();
    assert_eq!(r.modified_files, 3);
    let done = restore_checkpoint(&mut store, &r, true).unwrap();
    assert_eq!(done.modified_files, 3);
    assert_eq!(
        audit_restored_checkpoint(&mut store, &id, &f.target)
            .unwrap()
            .modified_files,
        3
    );
    for path in ["copy", "src/a", "binary"] {
        assert_eq!(
            fs::metadata(f.root.join(path)).unwrap().modified().unwrap(),
            fs::metadata(f.target.join(path))
                .unwrap()
                .modified()
                .unwrap()
        );
    }
}

#[test]
fn old_checkpoint_format_keeps_original_serialized_shape_and_digest() {
    let f = Fixture::new();
    let mut s = MemoryStore::default();
    let id = f.capture(&mut s);
    let raw = &s.manifests[&id];
    let json: serde_json::Value = serde_json::from_slice(raw).unwrap();
    assert_eq!(json["version"], 1);
    assert!(json.get("modified").is_none());
    let m = inspect_checkpoint(&mut s, &id).unwrap();
    assert_eq!(m.id().unwrap(), id);
    assert!(m.modified.is_none());
    let r = review_restore(&mut s, &id, &f.target).unwrap();
    assert_eq!(r.modified_files, 0);
    restore_checkpoint(&mut s, &r, true).unwrap();
}

#[test]
fn metadata_only_drift_invalidates_capture_before_object_writes() {
    let f = Fixture::new();
    set_mtime(&f.root.join("copy"), 1_700_000_000);
    let w = f.open();
    let r = w.review_metadata_checkpoint().unwrap();
    set_mtime(&f.root.join("copy"), 1_700_000_002);
    assert_eq!(w.structure().unwrap().structure_sha256, r.structure_sha256);
    let mut s = MemoryStore::default();
    assert!(w.create_metadata_checkpoint(&r, true, &mut s).is_err());
    assert_eq!(s.puts, 0);
    assert!(s.manifests.is_empty());
}

#[test]
fn metadata_review_requires_confirmation_and_exact_approval() {
    let f = Fixture::new();
    let w = f.open();
    let r = w.review_metadata_checkpoint().unwrap();
    let mut s = MemoryStore::default();
    assert!(w.create_metadata_checkpoint(&r, false, &mut s).is_err());
    let mut forged = r.clone();
    forged.modified.remove("copy");
    assert!(w.create_metadata_checkpoint(&forged, true, &mut s).is_err());
    assert!(s.objects.is_empty());
}

#[test]
fn metadata_manifest_rejects_missing_extra_and_invalid_timestamp_fields() {
    let f = Fixture::new();
    let w = f.open();
    let r = w.review_metadata_checkpoint().unwrap();
    let mut s = MemoryStore::default();
    let m = w.create_metadata_checkpoint(&r, true, &mut s).unwrap();
    let mut bad = m.clone();
    bad.modified.as_mut().unwrap().remove("copy");
    assert!(bad.id().is_err());
    let mut bad = m.clone();
    let v = bad.modified.as_ref().unwrap()["copy"];
    bad.modified.as_mut().unwrap().insert("src/empty".into(), v);
    assert!(bad.id().is_err());
    let mut bad = m.clone();
    bad.modified
        .as_mut()
        .unwrap()
        .get_mut("copy")
        .unwrap()
        .nanos = 1_000_000_000;
    assert!(bad.id().is_err());
    let mut bad = m.clone();
    bad.version = 1;
    assert!(bad.id().is_err());
    let mut bad = m;
    bad.modified = None;
    assert!(bad.id().is_err());
}

#[test]
fn restored_audit_detects_metadata_only_drift() {
    let f = Fixture::new();
    set_mtime(&f.root.join("copy"), 1_700_000_000);
    let w = f.open();
    let r = w.review_metadata_checkpoint().unwrap();
    let mut s = MemoryStore::default();
    let id = w
        .create_metadata_checkpoint(&r, true, &mut s)
        .unwrap()
        .id()
        .unwrap();
    let restore = review_restore(&mut s, &id, &f.target).unwrap();
    restore_checkpoint(&mut s, &restore, true).unwrap();
    set_mtime(&f.target.join("copy"), 1_700_000_002);
    assert!(audit_restored_checkpoint(&mut s, &id, &f.target).is_err());
    assert_eq!(
        fs::read(f.target.join("copy")).unwrap(),
        "café\r\n".as_bytes()
    );
}

#[test]
fn metadata_checkpoint_session_rechecks_dirty_buffers_after_review() {
    let f = Fixture::new();
    let mut sessions = ProjectSessions::default();
    sessions.open_folder("p", &f.root, &f.control).unwrap();
    let p = sessions.project_mut("p").unwrap();
    let r = p.review_metadata_checkpoint().unwrap();
    let b = p.open_buffer("copy").unwrap();
    p.edit("copy", &b.text_sha256, "unsaved".into()).unwrap();
    let mut s = MemoryStore::default();
    assert!(p.review_metadata_checkpoint().is_err());
    assert!(p.create_metadata_checkpoint(&r, true, &mut s).is_err());
    assert!(s.objects.is_empty());
}

#[cfg(any(unix, windows))]
fn set_dir_mtime(path: &std::path::Path, seconds: u64) {
    #[cfg(unix)]
    let file = fs::File::open(path).unwrap();
    #[cfg(windows)]
    let file = {
        use std::os::windows::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .access_mode(0x100)
            .custom_flags(0x02000000)
            .open(path)
            .unwrap()
    };
    file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds))
        .unwrap();
}

#[cfg(any(unix, windows))]
#[test]
fn v3_roundtrip_restores_directory_times_after_children() {
    let f = Fixture::new();
    set_dir_mtime(&f.root.join("src/empty"), 1_700_000_000);
    set_dir_mtime(&f.root.join("src"), 1_700_000_002);
    let w = f.open();
    let r = w.review_tree_metadata_checkpoint().unwrap();
    assert_eq!(r.directory_modified.as_ref().unwrap().len(), 2);
    let mut s = MemoryStore::default();
    let m = w.create_metadata_checkpoint(&r, true, &mut s).unwrap();
    assert_eq!(m.version, 3);
    assert_eq!(s.puts, 2);
    let id = m.id().unwrap();
    let restore = review_restore(&mut s, &id, &f.target).unwrap();
    assert_eq!(restore.modified_files, 3);
    assert_eq!(restore.modified_directories, 2);
    assert_eq!(
        restore_checkpoint(&mut s, &restore, true)
            .unwrap()
            .modified_directories,
        2
    );
    for path in ["src", "src/empty"] {
        assert_eq!(
            fs::metadata(f.root.join(path)).unwrap().modified().unwrap(),
            fs::metadata(f.target.join(path))
                .unwrap()
                .modified()
                .unwrap()
        );
    }
    assert_eq!(
        audit_restored_checkpoint(&mut s, &id, &f.target)
            .unwrap()
            .modified_directories,
        2
    );
    set_dir_mtime(&f.target.join("src/empty"), 1_700_000_004);
    assert!(audit_restored_checkpoint(&mut s, &id, &f.target).is_err());
}

#[test]
fn v2_remains_file_only_and_serialization_omits_directory_field() {
    let f = Fixture::new();
    let w = f.open();
    let mut s = MemoryStore::default();
    let r = w.review_metadata_checkpoint().unwrap();
    assert!(r.directory_modified.is_none());
    let m = w.create_metadata_checkpoint(&r, true, &mut s).unwrap();
    assert_eq!(m.version, 2);
    let id = m.id().unwrap();
    let json: serde_json::Value = serde_json::from_slice(&s.manifests[&id]).unwrap();
    assert!(json.get("directory_modified").is_none());
    assert_eq!(inspect_checkpoint(&mut s, &id).unwrap().id().unwrap(), id);
    assert_eq!(
        review_restore(&mut s, &id, &f.target)
            .unwrap()
            .modified_directories,
        0
    );
}

#[cfg(any(unix, windows))]
#[test]
fn directory_only_drift_invalidates_v3_review_without_object_writes() {
    let f = Fixture::new();
    set_dir_mtime(&f.root.join("src"), 1_700_000_000);
    let w = f.open();
    let review = w.review_tree_metadata_checkpoint().unwrap();
    set_dir_mtime(&f.root.join("src"), 1_700_000_002);
    assert_eq!(
        w.structure().unwrap().structure_sha256,
        review.structure_sha256
    );
    let mut s = MemoryStore::default();
    assert!(w.create_metadata_checkpoint(&review, true, &mut s).is_err());
    assert_eq!(s.puts, 0);
}

#[test]
fn v3_manifest_rejects_directory_fields_for_files_and_incomplete_maps() {
    let f = Fixture::new();
    let w = f.open();
    let mut s = MemoryStore::default();
    let r = w.review_tree_metadata_checkpoint().unwrap();
    let m = w.create_metadata_checkpoint(&r, true, &mut s).unwrap();
    let mut invalid = m.clone();
    invalid.directory_modified.as_mut().unwrap().remove("src");
    assert!(invalid.id().is_err());
    let mut invalid = m.clone();
    let time = invalid.directory_modified.as_ref().unwrap()["src"];
    invalid
        .directory_modified
        .as_mut()
        .unwrap()
        .insert("copy".into(), time);
    assert!(invalid.id().is_err());
    let mut invalid = m.clone();
    invalid
        .directory_modified
        .as_mut()
        .unwrap()
        .get_mut("src")
        .unwrap()
        .nanos = 1_000_000_000;
    assert!(invalid.id().is_err());
    let mut invalid = m.clone();
    invalid.version = 2;
    assert!(invalid.id().is_err());
    let mut invalid = m;
    invalid.directory_modified = None;
    assert!(invalid.id().is_err());
}

#[cfg(any(unix, windows))]
#[test]
fn metadata_comparison_distinguishes_content_from_file_and_directory_time_changes() {
    let f = Fixture::new();
    set_mtime(&f.root.join("copy"), 1_700_000_000);
    set_dir_mtime(&f.root.join("src"), 1_700_000_000);
    let w = f.open();
    let mut s = MemoryStore::default();
    let a = w
        .create_metadata_checkpoint(&w.review_tree_metadata_checkpoint().unwrap(), true, &mut s)
        .unwrap();
    set_mtime(&f.root.join("copy"), 1_700_000_002);
    set_dir_mtime(&f.root.join("src"), 1_700_000_004);
    let b = w
        .create_metadata_checkpoint(&w.review_tree_metadata_checkpoint().unwrap(), true, &mut s)
        .unwrap();
    let delta = compare_checkpoint_metadata(&mut s, &a.id().unwrap(), &b.id().unwrap()).unwrap();
    assert!(delta.structure.changes.is_empty());
    assert_eq!(delta.files.as_ref().unwrap()[0].path, "copy");
    assert_eq!(delta.directories.as_ref().unwrap()[0].path, "src");
    assert_eq!(compare_checkpoint_manifests(&a, &b).unwrap(), delta);
    assert_eq!(
        w.metadata_changes_since_checkpoint(&mut s, &a.id().unwrap())
            .unwrap(),
        delta
    );
    assert_eq!(s.reads, 0);
}

#[test]
fn comparison_reports_missing_coverage_instead_of_equal_metadata() {
    let f = Fixture::new();
    let w = f.open();
    let mut s = MemoryStore::default();
    let a = w
        .create_checkpoint(&w.structure().unwrap().structure_sha256, true, &mut s)
        .unwrap();
    let b = w
        .create_metadata_checkpoint(&w.review_metadata_checkpoint().unwrap(), true, &mut s)
        .unwrap();
    let c = w
        .create_metadata_checkpoint(&w.review_tree_metadata_checkpoint().unwrap(), true, &mut s)
        .unwrap();
    let ab = compare_checkpoint_manifests(&a, &b).unwrap();
    assert!(ab.files.is_none() && ab.directories.is_none());
    let bc = compare_checkpoint_manifests(&b, &c).unwrap();
    assert!(bc.files.unwrap().is_empty());
    assert!(bc.directories.is_none());
    let cc = compare_checkpoint_manifests(&c, &c).unwrap();
    assert!(cc.files.unwrap().is_empty());
    assert!(cc.directories.unwrap().is_empty());
}

#[test]
fn metadata_comparison_distinguishes_added_and_removed_paths() {
    let f = Fixture::new();
    let w = f.open();
    let mut s = MemoryStore::default();
    let a = w
        .create_metadata_checkpoint(&w.review_tree_metadata_checkpoint().unwrap(), true, &mut s)
        .unwrap();
    fs::remove_dir(f.root.join("src/empty")).unwrap();
    fs::write(f.root.join("new"), "new").unwrap();
    let delta = w
        .metadata_changes_since_checkpoint(&mut s, &a.id().unwrap())
        .unwrap();
    let files = delta.files.unwrap();
    let new = files.iter().find(|c| c.path == "new").unwrap();
    assert!(new.before.is_none() && new.after.is_some());
    let dirs = delta.directories.unwrap();
    let removed = dirs.iter().find(|c| c.path == "src/empty").unwrap();
    assert!(removed.before.is_some() && removed.after.is_none());
}

#[test]
fn tree_metadata_review_rejects_dirty_session_and_comparison_preserves_buffer() {
    let f = Fixture::new();
    let mut sessions = ProjectSessions::default();
    sessions.open_folder("p", &f.root, &f.control).unwrap();
    let p = sessions.project_mut("p").unwrap();
    let r = p.review_tree_metadata_checkpoint().unwrap();
    let mut s = MemoryStore::default();
    let id = p
        .create_metadata_checkpoint(&r, true, &mut s)
        .unwrap()
        .id()
        .unwrap();
    let b = p.open_buffer("copy").unwrap();
    p.edit("copy", &b.text_sha256, "unsaved".into()).unwrap();
    assert!(p.review_tree_metadata_checkpoint().is_err());
    assert!(p.create_metadata_checkpoint(&r, true, &mut s).is_err());
    let delta = p.metadata_changes_since_checkpoint(&mut s, &id).unwrap();
    assert!(delta.structure.changes.is_empty());
    assert!(delta.files.unwrap().is_empty());
    assert_eq!(p.buffer_view("copy").unwrap().text, "unsaved");
}

#[cfg(unix)]
fn chmod(path: &std::path::Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}
#[cfg(unix)]
fn mode(path: &std::path::Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

#[cfg(unix)]
#[test]
fn v4_restores_exact_ordinary_modes_and_distinct_duplicate_metadata() {
    let f = Fixture::new();
    chmod(&f.root.join("copy"), 0o400);
    chmod(&f.root.join("src/a"), 0o755);
    chmod(&f.root.join("src"), 0o750);
    chmod(&f.root.join("src/empty"), 0o700);
    let w = f.open();
    let r = w.review_unix_metadata_checkpoint().unwrap();
    let mut s = MemoryStore::default();
    let m = w.create_metadata_checkpoint(&r, true, &mut s).unwrap();
    assert_eq!(m.version, 4);
    assert_eq!(s.puts, 2);
    let id = m.id().unwrap();
    let restore = review_restore(&mut s, &id, &f.target).unwrap();
    assert_eq!(restore.unix_mode_entries, 5);
    assert_eq!(
        restore_checkpoint(&mut s, &restore, true)
            .unwrap()
            .unix_mode_entries,
        5
    );
    for path in ["copy", "src/a", "src", "src/empty", "binary"] {
        assert_eq!(mode(&f.target.join(path)), mode(&f.root.join(path)));
    }
    assert_eq!(
        audit_restored_checkpoint(&mut s, &id, &f.target)
            .unwrap()
            .unix_mode_entries,
        5
    );
    chmod(&f.target.join("copy"), 0o600);
    assert!(audit_restored_checkpoint(&mut s, &id, &f.target).is_err());
    assert_eq!(mode(&f.target.join("copy")), 0o600);
}

#[cfg(unix)]
#[test]
fn v4_rejects_special_bits_and_modes_that_block_audit_or_cleanup() {
    let f = Fixture::new();
    let w = f.open();
    for invalid in [0o4644, 0o2644, 0o1644, 0o200] {
        chmod(&f.root.join("copy"), invalid);
        assert!(w.review_unix_metadata_checkpoint().is_err());
        chmod(&f.root.join("copy"), 0o600);
    }
    chmod(&f.root.join("src/empty"), 0o500);
    assert!(w.review_unix_metadata_checkpoint().is_err());
    chmod(&f.root.join("src/empty"), 0o700);
    assert!(w.review_unix_metadata_checkpoint().is_ok());
}

#[cfg(unix)]
#[test]
fn v4_mode_drift_blocks_capture_and_is_reported_separately() {
    let f = Fixture::new();
    chmod(&f.root.join("copy"), 0o600);
    let w = f.open();
    let r = w.review_unix_metadata_checkpoint().unwrap();
    let mut s = MemoryStore::default();
    let a = w.create_metadata_checkpoint(&r, true, &mut s).unwrap();
    chmod(&f.root.join("copy"), 0o700);
    let puts = s.puts;
    assert!(w.create_metadata_checkpoint(&r, true, &mut s).is_err());
    assert_eq!(s.puts, puts);
    let b = w
        .create_metadata_checkpoint(&w.review_unix_metadata_checkpoint().unwrap(), true, &mut s)
        .unwrap();
    let d = compare_checkpoint_manifests(&a, &b).unwrap();
    assert!(d.structure.changes.is_empty());
    assert_eq!(d.unix_modes.as_ref().unwrap().len(), 1);
    let change = &d.unix_modes.as_ref().unwrap()[0];
    assert_eq!(change.path, "copy");
    assert_eq!(change.before, Some(0o600));
    assert_eq!(change.after, Some(0o700));
    assert_eq!(
        w.metadata_changes_since_checkpoint(&mut s, &a.id().unwrap())
            .unwrap(),
        d
    );
}

#[cfg(unix)]
#[test]
fn v4_rejects_incomplete_or_forged_permission_map_and_v3_has_no_coverage() {
    let f = Fixture::new();
    let w = f.open();
    let mut s = MemoryStore::default();
    let old = w
        .create_metadata_checkpoint(&w.review_tree_metadata_checkpoint().unwrap(), true, &mut s)
        .unwrap();
    let m = w
        .create_metadata_checkpoint(&w.review_unix_metadata_checkpoint().unwrap(), true, &mut s)
        .unwrap();
    assert!(
        compare_checkpoint_manifests(&old, &m)
            .unwrap()
            .unix_modes
            .is_none()
    );
    let mut bad = m.clone();
    bad.unix_modes.as_mut().unwrap().remove("copy");
    assert!(bad.id().is_err());
    let mut bad = m.clone();
    bad.unix_modes
        .as_mut()
        .unwrap()
        .insert("copy".into(), 0o4755);
    assert!(bad.id().is_err());
    let mut bad = m.clone();
    bad.unix_modes
        .as_mut()
        .unwrap()
        .insert("unknown".into(), 0o600);
    assert!(bad.id().is_err());
    let mut bad = m;
    bad.version = 3;
    assert!(bad.id().is_err());
    let raw = &s.manifests[&old.id().unwrap()];
    assert!(
        serde_json::from_slice::<serde_json::Value>(raw)
            .unwrap()
            .get("unix_modes")
            .is_none()
    );
}

#[cfg(unix)]
#[test]
fn v4_session_rejects_dirty_buffer_and_does_not_change_permissions() {
    let f = Fixture::new();
    chmod(&f.root.join("copy"), 0o600);
    let mut sessions = ProjectSessions::default();
    sessions.open_folder("p", &f.root, &f.control).unwrap();
    let p = sessions.project_mut("p").unwrap();
    let review = p.review_unix_metadata_checkpoint().unwrap();
    let b = p.open_buffer("copy").unwrap();
    p.edit("copy", &b.text_sha256, "unsaved".into()).unwrap();
    let mut s = MemoryStore::default();
    assert!(p.review_unix_metadata_checkpoint().is_err());
    assert!(p.create_metadata_checkpoint(&review, true, &mut s).is_err());
    assert_eq!(s.puts, 0);
    assert_eq!(mode(&f.root.join("copy")), 0o600);
}

#[cfg(not(unix))]
#[test]
fn v4_review_is_not_silently_downgraded_on_non_unix_platforms() {
    let f = Fixture::new();
    let w = f.open();
    assert!(w.review_unix_metadata_checkpoint().is_err());
    assert!(w.review_tree_metadata_checkpoint().is_ok());
}

#[derive(Default)]
struct RestoreAuthority {
    calls: usize,
    deny: bool,
}
impl RestoreRecoveryAuthority for RestoreAuthority {
    fn verify_quiescent(&mut self, _: &RestoreRecoveryReview) -> Result<()> {
        self.calls += 1;
        if self.deny {
            Err(Error::Conflict)
        } else {
            Ok(())
        }
    }
}

fn restore_registry(f: &Fixture) -> PathBuf {
    let path = f.root.with_file_name("registry");
    fs::create_dir(&path).unwrap();
    path
}

// Inject a recorded crash boundary without claiming a physical power-loss test.
fn write_intent(registry: &std::path::Path, review: &ManagedRestoreReview, phase: &str) {
    fs::write(
        registry.join("checkpoint-restore-intent.json"),
        serde_json::to_vec(&serde_json::json!({
            "version": 1, "review": review, "phase": phase,
        }))
        .unwrap(),
    )
    .unwrap();
}

#[test]
fn managed_restore_success_and_protected_destinations() {
    let f = Fixture::new();
    let mut s = MemoryStore::default();
    let id = f.capture(&mut s);
    let registry = restore_registry(&f);
    let mut b = FolderBindings::open(&registry).unwrap();
    let binding = b
        .review("w", "p", &f.root, &f.control, FolderOrigin::Folder)
        .unwrap();
    b.register(&binding, true).unwrap();
    for target in [
        f.root.join("nested"),
        f.control.join("nested"),
        registry.join("nested"),
    ] {
        assert!(b.review_managed_restore(&mut s, &id, &target).is_err());
    }
    let r = b.review_managed_restore(&mut s, &id, &f.target).unwrap();
    assert!(!r.staging.exists());
    assert!(b.restore_managed(&mut s, &r, false).is_err());
    let receipt = b.restore_managed(&mut s, &r, true).unwrap();
    assert_eq!(receipt.entries, 5);
    assert!(!r.staging.exists());
    assert!(!registry.join("checkpoint-restore-intent.json").exists());
    assert!(audit_restored_checkpoint(&mut s, &id, &f.target).is_ok());
    assert_eq!(b.list().len(), 1);
}

#[test]
fn managed_restore_rejects_stale_review_and_existing_stage() {
    let f = Fixture::new();
    let mut s = MemoryStore::default();
    let id = f.capture(&mut s);
    let registry = restore_registry(&f);
    let mut b = FolderBindings::open(&registry).unwrap();
    let r = b.review_managed_restore(&mut s, &id, &f.target).unwrap();
    fs::create_dir(&r.staging).unwrap();
    assert!(b.restore_managed(&mut s, &r, true).is_err());
    fs::remove_dir(&r.staging).unwrap();
    let binding = b
        .review("w", "p", &f.root, &f.control, FolderOrigin::Folder)
        .unwrap();
    b.register(&binding, true).unwrap();
    assert!(b.restore_managed(&mut s, &r, true).is_err());
    assert!(!f.target.exists());
}

#[test]
fn managed_restore_failed_object_retains_partial_stage_and_intent() {
    let f = Fixture::new();
    let mut s = MemoryStore::default();
    let id = f.capture(&mut s);
    let registry = restore_registry(&f);
    let mut b = FolderBindings::open(&registry).unwrap();
    let r = b.review_managed_restore(&mut s, &id, &f.target).unwrap();
    s.objects.clear();
    assert!(b.restore_managed(&mut s, &r, true).is_err());
    drop(b);
    let mut b = FolderBindings::open(&registry).unwrap();
    let recovered = b.review_managed_restore_recovery(&mut s).unwrap();
    assert_eq!(recovered.state, RestoreRecoveryState::PartialStage);
    let mut authority = RestoreAuthority::default();
    assert!(
        b.recover_managed_restore(&mut s, &recovered, true, &mut authority)
            .is_err()
    );
    assert_eq!(authority.calls, 0);
    assert!(r.staging.is_dir());
    assert!(!f.target.exists());
    assert!(
        b.review("w", "partial", &r.staging, &f.control, FolderOrigin::Folder)
            .is_err()
    );
    assert!(b.review_managed_restore(&mut s, &id, &f.target).is_err());
}

#[test]
fn ready_stage_can_publish_without_object_reads_after_reopen() {
    let f = Fixture::new();
    let mut s = MemoryStore::default();
    let id = f.capture(&mut s);
    let registry = restore_registry(&f);
    let b = FolderBindings::open(&registry).unwrap();
    let r = b.review_managed_restore(&mut s, &id, &f.target).unwrap();
    // The staging name is internal and deliberately excluded from the
    // public restore destination policy. Build a verified fixture at a
    // permitted sibling and inject the recorded rename boundary.
    let temporary_path = f.target.with_file_name("stage-fixture");
    let temporary = review_restore(&mut s, &id, &temporary_path).unwrap();
    restore_checkpoint(&mut s, &temporary, true).unwrap();
    fs::rename(&temporary_path, &r.staging).unwrap();
    write_intent(&registry, &r, "ready");
    drop(b);
    let mut b = FolderBindings::open(&registry).unwrap();
    let recovery = b.review_managed_restore_recovery(&mut s).unwrap();
    assert_eq!(recovery.state, RestoreRecoveryState::ReadyToPublish);
    let reads = s.reads;
    s.objects.clear();
    let mut authority = RestoreAuthority {
        deny: true,
        ..Default::default()
    };
    assert!(
        b.recover_managed_restore(&mut s, &recovery, true, &mut authority)
            .is_err()
    );
    authority.deny = false;
    assert!(
        b.recover_managed_restore(&mut s, &recovery, false, &mut authority)
            .is_err()
    );
    let result = b
        .recover_managed_restore(&mut s, &recovery, true, &mut authority)
        .unwrap()
        .unwrap();
    assert_eq!(result.destination, f.target);
    assert_eq!(s.reads, reads);
    assert!(!r.staging.exists());
    assert!(!registry.join("checkpoint-restore-intent.json").exists());
}

#[test]
fn published_restore_is_acknowledged_without_rewriting() {
    let f = Fixture::new();
    let mut s = MemoryStore::default();
    let id = f.capture(&mut s);
    let registry = restore_registry(&f);
    let mut b = FolderBindings::open(&registry).unwrap();
    let r = b.review_managed_restore(&mut s, &id, &f.target).unwrap();
    restore_checkpoint(&mut s, &r.restore, true).unwrap();
    write_intent(&registry, &r, "ready");
    let recovery = b.review_managed_restore_recovery(&mut s).unwrap();
    assert_eq!(recovery.state, RestoreRecoveryState::Published);
    let reads = s.reads;
    b.recover_managed_restore(&mut s, &recovery, true, &mut RestoreAuthority::default())
        .unwrap()
        .unwrap();
    assert_eq!(s.reads, reads);
    assert!(f.target.is_dir());
    assert!(!registry.join("checkpoint-restore-intent.json").exists());
}

#[test]
fn prepared_without_artifacts_can_abandon_but_not_replay() {
    let f = Fixture::new();
    let mut s = MemoryStore::default();
    let id = f.capture(&mut s);
    let registry = restore_registry(&f);
    let mut b = FolderBindings::open(&registry).unwrap();
    let r = b.review_managed_restore(&mut s, &id, &f.target).unwrap();
    write_intent(&registry, &r, "prepared");
    let recovery = b.review_managed_restore_recovery(&mut s).unwrap();
    assert_eq!(recovery.state, RestoreRecoveryState::NoArtifacts);
    assert!(
        b.recover_managed_restore(&mut s, &recovery, true, &mut RestoreAuthority::default())
            .unwrap()
            .is_none()
    );
    assert!(!f.target.exists());
    assert!(b.review_managed_restore(&mut s, &id, &f.target).is_ok());
}

#[test]
fn ready_stage_drift_or_double_presence_blocks_recovery() {
    let f = Fixture::new();
    let mut s = MemoryStore::default();
    let id = f.capture(&mut s);
    let registry = restore_registry(&f);
    let mut b = FolderBindings::open(&registry).unwrap();
    let r = b.review_managed_restore(&mut s, &id, &f.target).unwrap();
    // The staging name is internal and deliberately excluded from the
    // public restore destination policy. Build a verified fixture at a
    // permitted sibling and inject the recorded rename boundary.
    let temporary_path = f.target.with_file_name("stage-fixture");
    let temporary = review_restore(&mut s, &id, &temporary_path).unwrap();
    restore_checkpoint(&mut s, &temporary, true).unwrap();
    fs::rename(&temporary_path, &r.staging).unwrap();
    write_intent(&registry, &r, "ready");
    let recovery = b.review_managed_restore_recovery(&mut s).unwrap();
    fs::create_dir(&f.target).unwrap();
    assert!(b.review_managed_restore_recovery(&mut s).is_err());
    fs::remove_dir(&f.target).unwrap();
    fs::write(r.staging.join("copy"), "tampered").unwrap();
    let mut authority = RestoreAuthority::default();
    assert!(
        b.recover_managed_restore(&mut s, &recovery, true, &mut authority)
            .is_err()
    );
    assert_eq!(authority.calls, 0);
    assert!(r.staging.exists());
    assert!(!f.target.exists());
}

#[test]
fn restore_recovery_rechecks_registry_revision_and_blocks_other_creations() {
    let f = Fixture::new();
    let mut s = MemoryStore::default();
    let id = f.capture(&mut s);
    let registry = restore_registry(&f);
    let mut b = FolderBindings::open(&registry).unwrap();
    let r = b.review_managed_restore(&mut s, &id, &f.target).unwrap();
    write_intent(&registry, &r, "prepared");
    let recovery = b.review_managed_restore_recovery(&mut s).unwrap();
    let req = ai_workspace::CloneRequest {
        workspace_id: "w".into(),
        project_id: "p".into(),
        remote: "https://github.com/example/repo.git".into(),
        destination: f.target.clone(),
        control: f.control.clone(),
        commit_oid: "a".repeat(40),
    };
    assert!(b.review_clone(&req).is_err());
    let binding = b
        .review("w", "p", &f.root, &f.control, FolderOrigin::Folder)
        .unwrap();
    b.register(&binding, true).unwrap();
    let mut authority = RestoreAuthority::default();
    assert!(
        b.recover_managed_restore(&mut s, &recovery, true, &mut authority)
            .is_err()
    );
    assert_eq!(authority.calls, 0);
    let fresh = b.review_managed_restore_recovery(&mut s).unwrap();
    b.recover_managed_restore(&mut s, &fresh, true, &mut authority)
        .unwrap();
}

#[test]
fn corrupt_restore_intent_is_preserved_and_blocks_new_restore() {
    let f = Fixture::new();
    let mut s = MemoryStore::default();
    let id = f.capture(&mut s);
    let registry = restore_registry(&f);
    let b = FolderBindings::open(&registry).unwrap();
    let path = registry.join("checkpoint-restore-intent.json");
    fs::write(&path, "broken").unwrap();
    assert!(b.review_managed_restore(&mut s, &id, &f.target).is_err());
    assert!(b.review_managed_restore_recovery(&mut s).is_err());
    assert_eq!(fs::read(path).unwrap(), b"broken");
}
