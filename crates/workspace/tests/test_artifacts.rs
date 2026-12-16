use ai_workspace::sync::{
    Error, Hash, Lease, Node, Scope,
    remote_tests::{
        Artifact, Report, Start, Termination,
        artifacts::{Kind, MAX_CHUNK, Receiver},
    },
};
use sha2::{Digest, Sha256};
fn hash(bytes: &[u8]) -> Hash {
    Sha256::digest(bytes).into()
}
fn start() -> Start {
    Start {
        lease: Lease {
            scope: Scope {
                workspace: [1; 32],
                project: [2; 32],
                policy: [3; 32],
                epoch: [4; 32],
            },
            node: Node {
                id: [5; 32],
                epoch: [6; 32],
            },
            incarnation: 1,
            job: "job".into(),
            revision: [7; 32],
            sequence: 1,
            fence: 1,
            deadline_ms: 100,
            logical_bytes: 3,
        },
        profile: [8; 32],
        environment: [9; 32],
        environment_evidence: [10; 32],
    }
}
fn report(start: &Start, logs: Option<&[u8]>) -> Report {
    Report {
        start: start.clone(),
        evidence: [11; 32],
        termination: Termination::Exit(0),
        duration_ms: 1,
        counts: None,
        logs: logs.map(|bytes| Artifact {
            sha256: hash(bytes),
            bytes: bytes.len() as u64,
        }),
        junit: None,
        coverage: None,
    }
}
#[test]
fn exact_replay_resume_and_scoped_read() -> Result<(), Error> {
    let s = start();
    let mut receiver = Receiver::new(&s, true)?;
    receiver.begin(&s, Kind::Logs, true)?;
    assert_eq!(
        receiver.append(&s, Kind::Logs, 0, b"ab", hash(b"ab"), true)?,
        2
    );
    assert_eq!(
        receiver.append(&s, Kind::Logs, 0, b"ab", hash(b"ab"), true)?,
        2
    );
    assert_eq!(
        receiver.append(&s, Kind::Logs, 1, b"xx", hash(b"xx"), true),
        Err(Error::Conflict)
    );
    assert_eq!(
        receiver.append(&s, Kind::Logs, 3, b"d", hash(b"d"), true),
        Err(Error::Stale)
    );
    assert_eq!(
        receiver.append(&s, Kind::Logs, 2, b"cd", hash(b"bad"), true),
        Err(Error::Evidence)
    );
    assert_eq!(receiver.offset(&s, Kind::Logs, true)?, 2);
    assert_eq!(
        receiver.append(&s, Kind::Logs, 2, b"cd", hash(b"cd"), true)?,
        4
    );
    let package = receiver.seal(&report(&s, Some(b"abcd")), true)?;
    assert_eq!(package.read(&s, Kind::Logs, 1, 2, true)?, b"bc");
    let mut wrong = s.clone();
    wrong.lease.fence += 1;
    assert_eq!(
        package.read(&wrong, Kind::Logs, 0, 1, true),
        Err(Error::Scope)
    );
    assert_eq!(package.read(&s, Kind::Logs, 0, 1, false), Err(Error::Scope));
    Ok(())
}
#[test]
fn rejects_missing_extra_and_wrong_digest() -> Result<(), Error> {
    let s = start();
    let receiver = Receiver::new(&s, true)?;
    assert!(matches!(
        receiver.seal(&report(&s, Some(b"")), true),
        Err(Error::Evidence)
    ));
    let mut receiver = Receiver::new(&s, true)?;
    receiver.begin(&s, Kind::Logs, true)?;
    assert!(matches!(
        receiver.seal(&report(&s, None), true),
        Err(Error::Evidence)
    ));
    let mut receiver = Receiver::new(&s, true)?;
    receiver.begin(&s, Kind::Logs, true)?;
    receiver.append(&s, Kind::Logs, 0, b"ab", hash(b"ab"), true)?;
    assert!(matches!(
        receiver.seal(&report(&s, Some(b"xx")), true),
        Err(Error::Evidence)
    ));
    Ok(())
}
#[test]
fn aggregate_output_limit_across_streams() -> Result<(), Error> {
    let s = start();
    let mut receiver = Receiver::new(&s, true)?;
    let bytes = vec![42; MAX_CHUNK];
    let digest = hash(&bytes);
    for kind in [Kind::Logs, Kind::Junit] {
        receiver.begin(&s, kind, true)?;
        for n in 0..64 {
            receiver.append(&s, kind, (n * MAX_CHUNK) as u64, &bytes, digest, true)?;
        }
    }
    receiver.begin(&s, Kind::Coverage, true)?;
    assert_eq!(
        receiver.append(&s, Kind::Coverage, 0, b"x", hash(b"x"), true),
        Err(Error::Limit)
    );
    assert_eq!(receiver.offset(&s, Kind::Coverage, true)?, 0);
    Ok(())
}

#[cfg(unix)]
fn ok<T, E: std::fmt::Debug>(r: Result<T, E>) -> T {
    match r {
        Ok(v) => v,
        Err(e) => panic!("unexpected error: {e:?}"),
    }
}
#[cfg(unix)]
fn private_dir() -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt;
    let dir = ok(tempfile::tempdir());
    ok(std::fs::set_permissions(
        dir.path(),
        std::fs::Permissions::from_mode(0o700),
    ));
    dir
}
#[cfg(unix)]
#[test]
fn durable_prefix_resume_seal_reopen_and_retire() {
    use ai_workspace::sync::remote_tests::artifacts::durable::{Store, StoreError};
    let root = private_dir();
    let s = start();
    let mut store = ok(Store::open(root.path(), true));
    let mut receiver = ok(Receiver::new(&s, true));
    ok(receiver.begin(&s, Kind::Logs, true));
    ok(receiver.append(&s, Kind::Logs, 0, b"ab", hash(b"ab"), true));
    ok(store.save(&receiver, &s, true));
    drop(store);
    let mut store = ok(Store::open(root.path(), true));
    assert!(matches!(
        store.restore(&s, true, false),
        Err(StoreError::Protocol(Error::Scope))
    ));
    let mut wrong = s.clone();
    wrong.lease.fence += 1;
    assert!(matches!(
        store.restore(&wrong, true, true),
        Err(StoreError::Conflict)
    ));
    let Some(mut receiver) = ok(store.restore(&s, true, true)) else {
        panic!("missing prefix")
    };
    assert_eq!(ok(receiver.offset(&s, Kind::Logs, true)), 2);
    ok(receiver.append(&s, Kind::Logs, 2, b"cd", hash(b"cd"), true));
    let r = report(&s, Some(b"abcd"));
    let package = ok(receiver.seal(&r, true));
    ok(store.seal(&package, &r, true));
    drop(store);
    let mut store = ok(Store::open(root.path(), true));
    assert!(matches!(
        store.restore(&s, true, true),
        Err(StoreError::Conflict)
    ));
    let Some(package) = ok(store.load(&r, true)) else {
        panic!("missing sealed package")
    };
    assert_eq!(ok(package.read(&s, Kind::Logs, 0, 4, true)), b"abcd");
    let mut changed = r.clone();
    changed.duration_ms += 1;
    assert!(matches!(
        store.load(&changed, true),
        Err(StoreError::Conflict)
    ));
    assert!(matches!(
        store.discard(&s, true, false),
        Err(StoreError::Protocol(Error::Scope))
    ));
    assert!(ok(store.discard(&s, true, true)));
    assert!(ok(store.load(&r, true)).is_none());
}
#[cfg(unix)]
#[test]
fn durable_slot_refuses_regression_and_other_dispatch() {
    use ai_workspace::sync::remote_tests::artifacts::durable::{Store, StoreError};
    let root = private_dir();
    let s = start();
    let mut store = ok(Store::open(root.path(), true));
    assert!(matches!(
        Store::open(root.path(), true),
        Err(StoreError::Storage(ai_workspace::Error::Busy))
    ));
    let mut rx = ok(Receiver::new(&s, true));
    ok(rx.begin(&s, Kind::Logs, true));
    ok(rx.append(&s, Kind::Logs, 0, b"abc", hash(b"abc"), true));
    ok(store.save(&rx, &s, true));
    let mut regressed = ok(Receiver::new(&s, true));
    ok(regressed.begin(&s, Kind::Logs, true));
    ok(regressed.append(&s, Kind::Logs, 0, b"a", hash(b"a"), true));
    assert!(matches!(
        store.save(&regressed, &s, true),
        Err(StoreError::Conflict)
    ));
    let mut other = s.clone();
    other.lease.incarnation += 1;
    let rx = ok(Receiver::new(&other, true));
    assert!(matches!(
        store.save(&rx, &other, true),
        Err(StoreError::Conflict)
    ));
    let Some(rx) = ok(store.restore(&s, true, true)) else {
        panic!("missing prefix")
    };
    assert_eq!(ok(rx.offset(&s, Kind::Logs, true)), 3);
}
#[cfg(unix)]
#[test]
fn durable_corruption_never_restores_bytes() {
    use ai_workspace::sync::remote_tests::artifacts::durable::{Store, StoreError};
    let root = private_dir();
    let s = start();
    let mut store = ok(Store::open(root.path(), true));
    let mut rx = ok(Receiver::new(&s, true));
    ok(rx.begin(&s, Kind::Logs, true));
    ok(rx.append(&s, Kind::Logs, 0, b"abc", hash(b"abc"), true));
    ok(store.save(&rx, &s, true));
    drop(store);
    let path = root.path().join("artifacts.record");
    let mut bytes = ok(std::fs::read(&path));
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    ok(std::fs::write(path, bytes));
    assert!(matches!(
        Store::open(root.path(), true),
        Err(StoreError::Corrupt)
    ));
}
