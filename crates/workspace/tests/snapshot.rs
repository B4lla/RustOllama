use ai_workspace::sync::{
    BlobReceipt, Encoding, Error, File, Hash, LineEndings, Manifest, Mirror, Node,
    Path, Publication, Revision, Scope, Stage,
    snapshot::{self, BlobSource, SnapshotError},
};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs};
fn ok<T,E: std::fmt::Debug>(r: Result<T,E>) -> T {
    match r { Ok(v) => v, Err(e) => panic!("unexpected failure: {e:?}") }
}
fn hash(bytes: &[u8]) -> Hash { Sha256::digest(bytes).into() }
fn scope() -> Scope {
    Scope { workspace: [1;32], project: [2;32], policy: [3;32], epoch: [4;32] }
}
fn file(root: &str, path: &str, bytes: &[u8]) -> File {
    File { path: Path { root: root.into(), relative: path.into() },
        sha256: hash(bytes), bytes: bytes.len() as u64, executable: false,
        encoding: Encoding::Binary, line_endings: LineEndings::Unknown }
}
struct Source {
    scope: Scope,
    blobs: BTreeMap<Hash,Vec<u8>>,
    reads: usize,
}
impl BlobSource for Source {
    fn read_blob(&mut self, scope: &Scope, hash: Hash, _bytes: u64) -> snapshot::Result<Vec<u8>> {
        if scope != &self.scope { return Err(Error::Scope.into()); }
        self.reads += 1;
        self.blobs.get(&hash).cloned().ok_or_else(|| Error::Evidence.into())
    }
}
fn fixture(files: Vec<File>) -> (Mirror, Revision, Stage, Source) {
    let revision = ok(Revision::new(scope(), 1, None, [5;32],
        ok(Manifest::new(vec!["code".into(), "empty".into()], files, true))));
    let mut mirror = ok(Mirror::new(scope(), Node { id: [6;32], epoch: [7;32] }, 0));
    let stage = ok(mirror.stage(0, revision.clone(), None, true, 100));
    let source = Source { scope: scope(), blobs: BTreeMap::from([(hash(b"abc"), b"abc".to_vec())]), reads: 0 };
    (mirror, revision, stage, source)
}
fn receipts(m: &mut Mirror, stage: &Stage) {
    for (i,(sha256,bytes)) in ok(m.missing(stage)).into_iter().enumerate() {
        let mut evidence = [8;32];
        evidence[..8].copy_from_slice(&(i as u64).to_be_bytes());
        ok(m.observe_blob(1, BlobReceipt { stage: stage.clone(), sha256, bytes,
            evidence, scoped_verified: true }));
    }
}
fn dir() -> tempfile::TempDir {
    let d = ok(tempfile::tempdir());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ok(fs::set_permissions(d.path(), fs::Permissions::from_mode(0o700)));
    }
    d
}
#[test]
fn materializes_multiple_roots_and_independent_overlay() {
    let parent = dir();
    let (mut m, rev, stage, mut source) = fixture(vec![file("code","src/a",b"abc"), file("code","b",b"abc")]);
    receipts(&mut m,&stage);
    let snap = ok(snapshot::prepare_stage(&mut m,2,&stage,parent.path(),&mut source));
    assert_eq!(snap.revision().hash(), rev.hash());
    assert_eq!(ok(fs::read(snap.path().join("code/src/a"))), b"abc");
    assert!(snap.path().join("empty").is_dir());
    ok(snap.verify());
    assert!(m.head().is_none()); // Copy is not publication.
    ok(m.publish(3,Publication { stage, manifest: rev.manifest().hash(), evidence: [9;32], committed_and_pinned: true }));
    let overlay = ok(snapshot::prepare_overlay(&mut m,4,rev.hash(),parent.path(),&mut source));
    assert_ne!(overlay.path(),snap.path());
    ok(fs::write(overlay.path().join("code/src/a"), b"new"));
    assert!(matches!(overlay.verify(),Err(SnapshotError::Integrity)));
    ok(snap.verify());
    ok(overlay.close());
    ok(snap.close());
}
#[test]
fn missing_receipt_and_expiry_prevent_reads() {
    let parent = dir();
    let (mut m, _, stage, mut source) = fixture(vec![file("code","a",b"abc")]);
    assert!(matches!(snapshot::prepare_stage(&mut m,1,&stage,parent.path(),&mut source),
        Err(SnapshotError::Protocol(Error::Evidence))));
    receipts(&mut m,&stage);
    assert!(matches!(snapshot::prepare_stage(&mut m,100,&stage,parent.path(),&mut source),
        Err(SnapshotError::Protocol(Error::State))));
    assert_eq!(source.reads,0);
}
#[test]
fn corrupted_blob_is_not_materialized() {
    let parent = dir();
    let (mut m, _, stage, mut source) = fixture(vec![file("code","a",b"abc")]);
    receipts(&mut m,&stage);
    source.blobs.insert(hash(b"abc"),b"xyz".to_vec());
    assert!(matches!(snapshot::prepare_stage(&mut m,2,&stage,parent.path(),&mut source),
        Err(SnapshotError::Integrity)));
    assert_eq!(ok(fs::read_dir(parent.path())).count(),0);
}
#[test]
fn scope_and_metadata_mismatch_fail_closed() {
    let parent = dir();
    let mut f = file("code","a",b"abc");
    f.encoding = Encoding::Utf8;
    f.line_endings = LineEndings::Crlf;
    let (mut m, _, stage, mut source) = fixture(vec![f]);
    receipts(&mut m,&stage);
    source.scope.project = [99;32];
    assert!(matches!(snapshot::prepare_stage(&mut m,2,&stage,parent.path(),&mut source),
        Err(SnapshotError::Protocol(Error::Scope))));
    source.scope = scope();
    assert!(matches!(snapshot::prepare_stage(&mut m,3,&stage,parent.path(),&mut source),
        Err(SnapshotError::Integrity)));
}
#[test]
fn unexpected_and_missing_files_are_detected() {
    let parent = dir();
    let (mut m, _, stage, mut source) = fixture(vec![file("code","a",b"abc")]);
    receipts(&mut m,&stage);
    let snap = ok(snapshot::prepare_stage(&mut m,2,&stage,parent.path(),&mut source));
    ok(fs::write(snap.path().join("code/extra"),b"x"));
    assert!(matches!(snap.verify(),Err(SnapshotError::Integrity)));
    ok(fs::remove_file(snap.path().join("code/extra")));
    ok(fs::remove_file(snap.path().join("code/a")));
    assert!(matches!(snap.verify(),Err(SnapshotError::Integrity)));
}
#[cfg(unix)]
#[test]
fn executable_mode_and_link_rejection() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let parent = dir();
    let mut f = file("code","a",b"abc");
    f.executable = true;
    let (mut m, _, stage, mut source) = fixture(vec![f]);
    receipts(&mut m,&stage);
    let snap = ok(snapshot::prepare_stage(&mut m,2,&stage,parent.path(),&mut source));
    let path = snap.path().join("code/a");
    assert_eq!(ok(fs::metadata(&path)).permissions().mode() & 0o777,0o700);
    ok(fs::remove_file(&path));
    let outside = parent.path().join("outside");
    ok(fs::write(&outside,b"abc"));
    ok(symlink(&outside,&path));
    assert!(matches!(snap.verify(),Err(SnapshotError::Storage(ai_workspace::Error::UnsafePath))));
    assert_eq!(ok(fs::read(outside)),b"abc");
}
