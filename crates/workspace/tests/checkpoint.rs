#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_workspace::{
    CheckpointStore, Error, ProjectSessions, Result, Workspace, digest, restore_checkpoint,
    review_restore,
};
use std::{collections::BTreeMap, fs, path::PathBuf};

#[derive(Default)]
struct MemoryStore {
    objects: BTreeMap<String, Vec<u8>>,
    manifests: BTreeMap<String, Vec<u8>>,
    puts: usize,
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
