#![allow(clippy::unwrap_used)]
use ai_runtime::{
    accelerator::{Backend, CompileCacheKey, Device, Format, Key as TargetKey, Task},
    artifact_cache::*,
};
use sha2::{Digest as _, Sha256};
use std::{
    fs,
    io::{Read, Seek, SeekFrom, Write},
};
fn scope(namespace: Namespace) -> Space {
    Space {
        namespace,
        scope: [1; 32],
        node: 1,
    }
}
fn limits() -> Limits {
    Limits {
        max_entry_bytes: 1024,
        max_total_bytes: 4096,
        max_entries: 8,
    }
}
fn rpc() -> RpcKey {
    RpcKey {
        model: [2; 32],
        runtime: [3; 32],
        protocol: [4; 32],
        backend_build: [5; 32],
        device: [6; 32],
        driver: [7; 32],
        tensor: [8; 32],
        layout: [9; 32],
        configuration: [10; 32],
    }
}
fn ov() -> OvKey {
    OvKey {
        target: CompileCacheKey {
            target: TargetKey {
                node: 1,
                device_id: [6; 32],
                device: Device::IntelNpu,
                backend: Backend::OpenVinoGenAi,
                format: Format::OpenVinoIr,
                model: [2; 32],
                runtime: [3; 32],
                driver: [7; 32],
                configuration: [10; 32],
                task: Task::Embedding,
            },
            compiler: [11; 32],
            options: [12; 32],
        },
        source: [13; 32],
        conversion: [14; 32],
        precision: [15; 32],
    }
}
fn expected(data: &[u8]) -> Expected {
    Expected {
        bytes: data.len() as u64,
        sha256: Sha256::digest(data).into(),
        provenance: [16; 32],
    }
}
fn root() -> (tempfile::TempDir, std::path::PathBuf) {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("cache");
    (d, p)
}
fn cache(p: &std::path::Path) -> Cache {
    Cache::initialize(p, scope(Namespace::RpcTensor), limits()).unwrap()
}
fn name(id: [u8; 32]) -> String {
    use std::fmt::Write as _;
    let mut result = String::with_capacity(64);
    for b in id {
        assert!(write!(&mut result, "{b:02x}").is_ok());
    }
    result
}
#[test]
fn canonical_identity_separates_scope_and_driver() {
    let s = scope(Namespace::RpcTensor);
    let k = rpc();
    let a = identity(s, Key::Rpc(k)).unwrap();
    assert_eq!(a, identity(s, Key::Rpc(k)).unwrap());
    let mut changed = k;
    changed.driver = [99; 32];
    assert_ne!(a, identity(s, Key::Rpc(changed)).unwrap());
    let mut other = s;
    other.node = 2;
    assert_ne!(a, identity(other, Key::Rpc(k)).unwrap());
    other = s;
    other.scope = [99; 32];
    assert_ne!(a, identity(other, Key::Rpc(k)).unwrap());
    assert!(matches!(
        identity(s, Key::OpenVino(ov())),
        Err(Error::Scope)
    ));
}
#[test]
fn openvino_compiler_device_and_conversion_invalidation() {
    let s = scope(Namespace::OpenVinoCompiled);
    let k = ov();
    let a = identity(s, Key::OpenVino(k)).unwrap();
    let mut b = k;
    b.target.compiler = [99; 32];
    assert_ne!(a, identity(s, Key::OpenVino(b)).unwrap());
    b = k;
    b.conversion = [99; 32];
    assert_ne!(a, identity(s, Key::OpenVino(b)).unwrap());
    b = k;
    b.target.target.node = 2;
    assert!(identity(s, Key::OpenVino(b)).is_err());
    b = k;
    b.target.target.device = Device::IntelArc;
    assert_ne!(a, identity(s, Key::OpenVino(b)).unwrap());
}
#[test]
fn persist_reopen_verified_stream_and_idempotent_insert() {
    let (_d, p) = root();
    let mut c = cache(&p);
    let k = Key::Rpc(rpc());
    let e = expected(b"tensor");
    assert!(c.lookup(k, e, 10, 5).unwrap().is_none());
    let Insert::Published(entry) = c.insert(k, e, 10, &b"tensor"[..], |_| true).unwrap() else {
        panic!("publish")
    };
    drop(c);
    let mut c = Cache::open(&p, scope(Namespace::RpcTensor), limits()).unwrap();
    let mut reader = c.lookup(k, e, 11, 5).unwrap().unwrap();
    let mut b = Vec::new();
    reader.read_to_end(&mut b).unwrap();
    assert_eq!(b, b"tensor");
    assert_eq!(reader.entry(), entry);
    drop(reader);
    assert_eq!(
        c.insert(k, e, 12, &b"unused"[..], |_| true).unwrap(),
        Insert::Existing(entry)
    );
    assert_eq!(c.inventory().unwrap().artifact_bytes, 126);
}
#[test]
fn root_namespace_and_single_owner() {
    let (_d, p) = root();
    let c = cache(&p);
    assert!(matches!(
        Cache::open(&p, scope(Namespace::RpcTensor), limits()),
        Err(Error::Busy)
    ));
    drop(c);
    assert!(matches!(
        Cache::open(&p, scope(Namespace::OpenVinoCompiled), limits()),
        Err(Error::Scope)
    ));
    assert!(Cache::initialize(&p, scope(Namespace::RpcTensor), limits()).is_err());
}
#[test]
fn hash_size_and_cancel_leave_no_visible_entry() {
    let (_d, p) = root();
    let mut c = cache(&p);
    let k = Key::Rpc(rpc());
    let e = expected(b"abc");
    for data in [&b"ab"[..], &b"abcd"[..], &b"abd"[..]] {
        assert!(matches!(
            c.insert(k, e, 10, data, |_| true),
            Err(Error::Integrity)
        ));
    }
    assert!(matches!(
        c.insert(k, e, 10, &b"abc"[..], |n| n == 0),
        Err(Error::Cancelled)
    ));
    let i = c.inventory().unwrap();
    assert!(i.entries.is_empty() && i.stages.is_empty());
}
#[test]
fn content_or_provenance_conflict_not_overwritten() {
    let (_d, p) = root();
    let mut c = cache(&p);
    let k = Key::Rpc(rpc());
    let e = expected(b"abc");
    c.insert(k, e, 10, &b"abc"[..], |_| true).unwrap();
    let mut bad = e;
    bad.provenance = [99; 32];
    assert!(matches!(c.lookup(k, bad, 11, 5), Err(Error::Conflict)));
    assert!(matches!(
        c.insert(k, expected(b"xyz"), 12, &b"xyz"[..], |_| true),
        Err(Error::Conflict)
    ));
    assert_eq!(c.lookup(k, e, 12, 5).unwrap().unwrap().entry().expected, e);
}
#[test]
fn quota_accounts_header_and_does_not_evict() {
    let (_d, p) = root();
    let mut c = Cache::initialize(
        &p,
        scope(Namespace::RpcTensor),
        Limits {
            max_entry_bytes: 16,
            max_total_bytes: 125,
            max_entries: 1,
        },
    )
    .unwrap();
    c.insert(Key::Rpc(rpc()), expected(b"abc"), 10, &b"abc"[..], |_| true)
        .unwrap();
    let mut k = rpc();
    k.tensor = [99; 32];
    assert!(matches!(
        c.insert(Key::Rpc(k), expected(b"xyz"), 11, &b"xyz"[..], |_| true),
        Err(Error::Quota)
    ));
    assert_eq!(c.inventory().unwrap().entries.len(), 1);
}
#[test]
fn corrupt_payload_not_reused_or_removed_by_stale_review() {
    let (_d, p) = root();
    let mut c = cache(&p);
    let k = Key::Rpc(rpc());
    let e = expected(b"abc");
    let Insert::Published(entry) = c.insert(k, e, 10, &b"abc"[..], |_| true).unwrap() else {
        panic!("publish")
    };
    let mut f = fs::OpenOptions::new()
        .write(true)
        .open(p.join(name(entry.key)))
        .unwrap();
    f.seek(SeekFrom::End(-1)).unwrap();
    f.write_all(b"z").unwrap();
    drop(f);
    assert!(matches!(c.lookup(k, e, 11, 5), Err(Error::Integrity)));
    assert!(matches!(c.remove(k, entry), Err(Error::Integrity)));
}
#[test]
fn expiry_is_preview_only_and_exact_review_required() {
    let (_d, p) = root();
    let mut c = cache(&p);
    let k = Key::Rpc(rpc());
    let e = expected(b"abc");
    let Insert::Published(entry) = c.insert(k, e, 10, &b"abc"[..], |_| true).unwrap() else {
        panic!("publish")
    };
    assert!(c.expired(15, 5).unwrap().is_empty());
    assert_eq!(c.expired(16, 5).unwrap(), vec![entry]);
    assert!(matches!(c.lookup(k, e, 16, 5), Err(Error::Stale)));
    assert!(matches!(c.lookup(k, e, 9, 5), Err(Error::Stale)));
    let mut stale = entry;
    stale.created_at = 9;
    assert!(matches!(c.remove(k, stale), Err(Error::Conflict)));
    c.remove(k, entry).unwrap();
    assert!(c.lookup(k, e, 16, 5).unwrap().is_none());
}
#[test]
fn stage_recovery_fingerprint_and_no_automatic_promotion() {
    let (_d, p) = root();
    let mut c = cache(&p);
    fs::write(p.join(".stage-crash"), b"partial").unwrap();
    let k = Key::Rpc(rpc());
    let e = expected(b"abc");
    assert!(matches!(
        c.insert(k, e, 10, &b"abc"[..], |_| true),
        Err(Error::RecoveryRequired)
    ));
    let review = c.review_stage(".stage-crash").unwrap();
    fs::write(p.join(".stage-crash"), b"changed").unwrap();
    assert!(matches!(c.discard_stage(&review), Err(Error::Conflict)));
    let review = c.review_stage(".stage-crash").unwrap();
    c.discard_stage(&review).unwrap();
    assert!(c.inventory().unwrap().stages.is_empty());
    assert!(c.lookup(k, e, 10, 5).unwrap().is_none());
}
#[test]
fn unknown_root_entry_and_traversal_fail_closed() {
    let (_d, p) = root();
    let mut c = cache(&p);
    fs::write(p.join("unknown"), b"x").unwrap();
    assert!(matches!(c.inventory(), Err(Error::UnsafePath)));
    assert!(c.review_stage("../.stage-escape").is_err());
    assert!(
        c.insert(Key::Rpc(rpc()), expected(b"x"), 10, &b"x"[..], |_| true)
            .is_err()
    );
}
#[test]
fn openvino_root_roundtrip() {
    let (_d, p) = root();
    let s = scope(Namespace::OpenVinoCompiled);
    let mut c = Cache::initialize(&p, s, limits()).unwrap();
    let k = Key::OpenVino(ov());
    let e = expected(b"opaque compiled blob");
    c.insert(k, e, 10, &b"opaque compiled blob"[..], |_| true)
        .unwrap();
    drop(c);
    let mut c = Cache::open(&p, s, limits()).unwrap();
    assert!(c.lookup(k, e, 11, 5).unwrap().is_some());
}
#[test]
#[cfg(unix)]
fn symlink_entry_rejected() {
    let (d, p) = root();
    let mut c = cache(&p);
    let k = Key::Rpc(rpc());
    let id = identity(scope(Namespace::RpcTensor), k).unwrap();
    let target = d.path().join("outside");
    fs::write(&target, b"abc").unwrap();
    std::os::unix::fs::symlink(&target, p.join(name(id))).unwrap();
    assert!(matches!(
        c.lookup(k, expected(b"abc"), 10, 5),
        Err(Error::UnsafePath)
    ));
}

#[test]
fn native_openvino_key_has_its_own_layout_and_binds_all_reviewed_fields() {
    let space = scope(Namespace::OpenVinoCompiled);
    let native = NativeOvKey {
        model: [2; 32],
        helper: [3; 32],
        build: [4; 32],
        exact_device: [5; 32],
        device_review: [6; 32],
        driver_review: [7; 32],
        configuration: [8; 32],
    };
    let expected = identity(space, Key::NativeOpenVino(native)).unwrap();
    assert_ne!(expected, identity(space, Key::OpenVino(ov())).unwrap());
    for candidate in [
        NativeOvKey {
            model: [42; 32],
            ..native
        },
        NativeOvKey {
            helper: [42; 32],
            ..native
        },
        NativeOvKey {
            build: [42; 32],
            ..native
        },
        NativeOvKey {
            exact_device: [42; 32],
            ..native
        },
        NativeOvKey {
            device_review: [42; 32],
            ..native
        },
        NativeOvKey {
            driver_review: [42; 32],
            ..native
        },
        NativeOvKey {
            configuration: [42; 32],
            ..native
        },
    ] {
        assert_ne!(
            identity(space, Key::NativeOpenVino(candidate)).unwrap(),
            expected
        );
    }
    assert!(matches!(
        identity(scope(Namespace::RpcTensor), Key::NativeOpenVino(native)),
        Err(Error::Scope)
    ));
}
