use ai_workspace::sync::{
    Encoding, Error, File, Hash, LineEndings, Manifest, Mirror, Node, Path, Revision, Scope,
    transfer::{
        Receiver,
        checkpoint::{CheckpointError, Store},
    },
};
use sha2::{Digest, Sha256};
use std::{error::Error as StdError, fs};
type TestResult = Result<(), Box<dyn StdError>>;

fn hash(bytes: &[u8]) -> Hash {
    Sha256::digest(bytes).into()
}

fn fixture(epoch: Hash) -> (Mirror, Revision) {
    let scope = Scope {
        workspace: [1; 32],
        project: [2; 32],
        policy: [3; 32],
        epoch: [4; 32],
    };
    let file = File {
        path: Path {
            root: "root".into(),
            relative: "a".into(),
        },
        sha256: hash(b"abcd"),
        bytes: 4,
        executable: false,
        encoding: Encoding::Binary,
        line_endings: LineEndings::Unknown,
    };
    let manifest = Manifest::new(vec!["root".into()], vec![file], true);
    let Ok(manifest) = manifest else {
        panic!("fixture manifest");
    };
    let revision = Revision::new(scope.clone(), 1, None, [5; 32], manifest);
    let Ok(revision) = revision else {
        panic!("fixture revision");
    };
    let mirror = Mirror::new(scope, Node { id: [6; 32], epoch }, 0);
    let Ok(mirror) = mirror else {
        panic!("fixture mirror");
    };
    (mirror, revision)
}
fn ok<T, E: std::fmt::Debug>(r: Result<T, E>) -> T {
    match r {
        Ok(v) => v,
        Err(e) => panic!("unexpected failure: {e:?}"),
    }
}
fn directory() -> tempfile::TempDir {
    let dir = ok(tempfile::tempdir());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ok(fs::set_permissions(
            dir.path(),
            fs::Permissions::from_mode(0o700),
        ));
    }
    dir
}

#[test]
fn restore_prefix_after_reopen_and_new_mirror() {
    let dir = directory();
    let (mut mirror, revision) = fixture([7; 32]);
    let stage = ok(mirror.stage(0, revision.clone(), None, true, 100));
    let mut rx = ok(Receiver::begin(
        &mut mirror,
        1,
        stage.clone(),
        hash(b"abcd"),
    ));
    ok(rx.receive(&mut mirror, 2, &stage, 0, b"ab", hash(b"ab")));
    let mut store = ok(Store::open(dir.path()));
    ok(store.save(&mut mirror, 3, &rx));
    drop(store);
    drop(mirror);
    let (mut restarted, _) = fixture([7; 32]);
    let fresh = ok(restarted.stage(0, revision, None, true, 100));
    assert_ne!(fresh.incarnation, stage.incarnation);
    let mut store = ok(Store::open(dir.path()));
    let Some(mut rx) = ok(store.restore(&mut restarted, 1, fresh.clone(), hash(b"abcd"), true))
    else {
        panic!("prefix missing");
    };
    assert_eq!(ok(rx.resume(&mut restarted, 2, &fresh)).received, 2);
    ok(rx.receive(&mut restarted, 3, &fresh, 2, b"cd", hash(b"cd")));
    ok(store.save(&mut restarted, 4, &rx));
    drop(store);
    let mut store = ok(Store::open(dir.path()));
    let Some(rx) = ok(store.restore(&mut restarted, 5, fresh.clone(), hash(b"abcd"), true)) else {
        panic!("complete prefix missing");
    };
    assert_eq!(ok(rx.finish(&mut restarted, 6, &fresh)), b"abcd");
    assert_eq!(ok(restarted.missing(&fresh)).len(), 1);
    assert!(ok(store.discard(&fresh, hash(b"abcd"), 4)));
    assert!(!ok(store.discard(&fresh, hash(b"abcd"), 4)));
}
#[test]
fn rejects_scope_epoch_and_unconfirmed_resume() {
    let dir = directory();
    let (mut m, rev) = fixture([7; 32]);
    let stage = ok(m.stage(0, rev.clone(), None, true, 100));
    let rx = ok(Receiver::begin(&mut m, 1, stage.clone(), hash(b"abcd")));
    let mut store = ok(Store::open(dir.path()));
    ok(store.save(&mut m, 2, &rx));
    assert!(matches!(
        store.restore(&mut m, 3, stage.clone(), hash(b"abcd"), false),
        Err(CheckpointError::Protocol(Error::Scope))
    ));
    let (mut other, _) = fixture([8; 32]);
    let wrong = ok(other.stage(0, rev, None, true, 100));
    assert!(matches!(
        store.restore(&mut other, 1, wrong.clone(), hash(b"abcd"), true),
        Err(CheckpointError::Conflict)
    ));
    assert!(matches!(
        store.discard(&wrong, hash(b"abcd"), 4),
        Err(CheckpointError::Conflict)
    ));
}
#[test]
fn refuses_regression_and_revocation() {
    let dir = directory();
    let (mut m, rev) = fixture([7; 32]);
    let stage = ok(m.stage(0, rev, None, true, 100));
    let stale = ok(Receiver::begin(&mut m, 1, stage.clone(), hash(b"abcd")));
    let mut rx = ok(Receiver::begin(&mut m, 2, stage.clone(), hash(b"abcd")));
    ok(rx.receive(&mut m, 3, &stage, 0, b"ab", hash(b"ab")));
    let mut store = ok(Store::open(dir.path()));
    ok(store.save(&mut m, 4, &rx));
    assert!(matches!(
        store.save(&mut m, 5, &stale),
        Err(CheckpointError::Conflict)
    ));
    m.revoke();
    assert!(matches!(
        store.save(&mut m, 6, &rx),
        Err(CheckpointError::Protocol(Error::State))
    ));
    assert!(matches!(
        store.restore(&mut m, 7, stage.clone(), hash(b"abcd"), true),
        Err(CheckpointError::Protocol(Error::State))
    ));
    assert!(ok(store.discard(&stage, hash(b"abcd"), 4)));
}
#[test]
fn corrupt_record_is_not_adopted_or_overwritten() -> TestResult {
    let dir = directory();
    let (mut m, rev) = fixture([7; 32]);
    let stage = ok(m.stage(0, rev, None, true, 100));
    let mut rx = ok(Receiver::begin(&mut m, 1, stage.clone(), hash(b"abcd")));
    ok(rx.receive(&mut m, 2, &stage, 0, b"ab", hash(b"ab")));
    let mut store = ok(Store::open(dir.path()));
    ok(store.save(&mut m, 3, &rx));
    let path = dir.path().join("transfer.checkpoint");
    let mut bytes = fs::read(&path)?;
    bytes[80] ^= 1;
    fs::write(&path, &bytes)?;
    assert!(matches!(
        store.restore(&mut m, 4, stage.clone(), hash(b"abcd"), true),
        Err(CheckpointError::Corrupt)
    ));
    assert!(matches!(
        store.save(&mut m, 5, &rx),
        Err(CheckpointError::Corrupt)
    ));
    assert!(matches!(
        store.discard(&stage, hash(b"abcd"), 4),
        Err(CheckpointError::Corrupt)
    ));
    assert_eq!(fs::read(path)?, bytes);
    Ok(())
}
#[test]
fn exclusive_slot_and_missing_checkpoint() {
    let dir = directory();
    let store = ok(Store::open(dir.path()));
    assert!(matches!(
        Store::open(dir.path()),
        Err(CheckpointError::Storage(ai_workspace::Error::Busy))
    ));
    let (mut m, rev) = fixture([7; 32]);
    let stage = ok(m.stage(0, rev, None, true, 100));
    assert!(ok(store.restore(&mut m, 1, stage, hash(b"abcd"), true)).is_none());
    drop(store);
    let _next = ok(Store::open(dir.path()));
}
#[cfg(unix)]
#[test]
fn rejects_symlink_slot() -> TestResult {
    use std::os::unix::fs::symlink;
    let dir = directory();
    let store = ok(Store::open(dir.path()));
    let target = dir.path().join("unrelated");
    fs::write(&target, b"keep")?;
    symlink(&target, dir.path().join("transfer.checkpoint"))?;
    let (mut m, rev) = fixture([7; 32]);
    let stage = ok(m.stage(0, rev, None, true, 100));
    assert!(matches!(
        store.restore(&mut m, 1, stage, hash(b"abcd"), true),
        Err(CheckpointError::Storage(ai_workspace::Error::UnsafePath))
    ));
    assert_eq!(fs::read(target)?, b"keep");
    Ok(())
}
