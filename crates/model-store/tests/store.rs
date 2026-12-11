use ai_model_store::{Error, Limits, Store};
use std::{fs, path::Path};

// Synthetic metadata + dummy byte. Never a real model or runtime evidence.
fn fixture(name: &str) -> Vec<u8> {
    fn text(out: &mut Vec<u8>, value: &str) {
        out.extend_from_slice(&(value.len() as u64).to_le_bytes());
        out.extend_from_slice(value.as_bytes());
    }
    let mut out = b"GGUF".to_vec();
    out.extend_from_slice(&3_u32.to_le_bytes());
    out.extend_from_slice(&1_u64.to_le_bytes());
    out.extend_from_slice(&5_u64.to_le_bytes());
    // context appears before architecture to exercise order independence.
    text(&mut out, "llama.context_length");
    out.extend_from_slice(&4_u32.to_le_bytes());
    out.extend_from_slice(&8192_u32.to_le_bytes());
    for (key, value) in [
        ("general.name", name),
        ("general.architecture", "llama"),
        ("general.license", "test-license"),
    ] {
        text(&mut out, key);
        out.extend_from_slice(&8_u32.to_le_bytes());
        text(&mut out, value);
    }
    text(&mut out, "tokenizer.ggml.tokens");
    out.extend_from_slice(&9_u32.to_le_bytes());
    out.extend_from_slice(&8_u32.to_le_bytes());
    out.extend_from_slice(&2_u64.to_le_bytes());
    text(&mut out, "a");
    text(&mut out, "b");
    out.push(0);
    out
}
fn limits() -> Limits {
    Limits {
        max_import_bytes: 4096,
        max_committed_blob_bytes: 8192,
        metadata_bytes: 4096,
    }
}
fn setup() -> Result<tempfile::TempDir, Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    Ok(dir)
}
fn model(dir: &Path) -> std::io::Result<std::path::PathBuf> {
    let p = dir.join("source.gguf");
    fs::write(&p, fixture("fixture"))?;
    Ok(p)
}
type Test = Result<(), Box<dyn std::error::Error>>;
#[test]
fn import_deduplicates_and_preserves_input() -> Test {
    let dir = setup()?;
    let file = model(dir.path())?;
    let before = fs::read(&file)?;
    let store = Store::open(dir.path())?;
    let a = store.import(&file, None, None, limits(), |_| true)?;
    let b = store.import(&file, None, None, limits(), |_| true)?;
    assert!(!a.reused_blob && b.reused_blob);
    assert_eq!(a.manifest_sha256, b.manifest_sha256);
    assert_eq!(store.committed_bytes()?, before.len() as u64);
    assert_eq!(store.verify(&a.manifest_sha256)?, a.manifest);
    assert_eq!(a.manifest.metadata.context_length, Some(8192));
    assert_eq!(a.manifest.metadata.name.as_deref(), Some("fixture"));
    assert_eq!(fs::read(file)?, before);
    Ok(())
}
#[test]
fn different_sources_keep_immutable_manifests() -> Test {
    let dir = setup()?;
    let file = model(dir.path())?;
    let s = Store::open(dir.path())?;
    let a = s.import(&file, Some("a"), None, limits(), |_| true)?;
    let b = s.import(
        &file,
        Some("b"),
        Some(&a.manifest.blob_sha256),
        limits(),
        |_| true,
    )?;
    assert_ne!(a.manifest_sha256, b.manifest_sha256);
    assert!(b.reused_blob && b.manifest.matched_expected_checksum);
    assert_eq!(s.list(2)?.len(), 2);
    assert!(matches!(s.list(1), Err(Error::Limit)));
    Ok(())
}
#[test]
fn bad_checksum_never_publishes() -> Test {
    let d = setup()?;
    let f = model(d.path())?;
    let s = Store::open(d.path())?;
    assert!(matches!(
        s.import(&f, None, Some(&"0".repeat(64)), limits(), |_| true),
        Err(Error::Integrity)
    ));
    assert_eq!(s.committed_bytes()?, 0);
    assert!(s.list(1)?.is_empty());
    assert_eq!(fs::read_dir(d.path().join("staging"))?.count(), 0);
    Ok(())
}
#[test]
fn cancelled_copy_cleans_staging() -> Test {
    let d = setup()?;
    let f = model(d.path())?;
    let s = Store::open(d.path())?;
    assert!(matches!(
        s.import(&f, None, None, limits(), |n| n == 0),
        Err(Error::Cancelled)
    ));
    assert_eq!(fs::read_dir(d.path().join("staging"))?.count(), 0);
    assert_eq!(s.committed_bytes()?, 0);
    Ok(())
}
#[test]
fn quota_and_import_limits() -> Test {
    let d = setup()?;
    let f = model(d.path())?;
    let s = Store::open(d.path())?;
    let size = fs::metadata(&f)?.len();
    let mut l = limits();
    l.max_import_bytes = size - 1;
    assert!(matches!(
        s.import(&f, None, None, l, |_| true),
        Err(Error::Limit)
    ));
    l.max_import_bytes = size;
    l.max_committed_blob_bytes = size - 1;
    assert!(matches!(
        s.import(&f, None, None, l, |_| true),
        Err(Error::Quota)
    ));
    l.max_committed_blob_bytes = size;
    s.import(&f, None, None, l, |_| true)?;
    assert!(s.import(&f, None, None, l, |_| true)?.reused_blob);
    fs::write(&f, fixture("changed"))?;
    l.max_import_bytes = 4096;
    assert!(matches!(
        s.import(&f, None, None, l, |_| true),
        Err(Error::Quota)
    ));
    Ok(())
}
#[test]
fn rejects_corrupt_duplicate_blob() -> Test {
    let d = setup()?;
    let f = model(d.path())?;
    let s = Store::open(d.path())?;
    let a = s.import(&f, None, None, limits(), |_| true)?;
    let mut bytes = fs::read(&f)?;
    bytes[0] = b'X';
    fs::write(d.path().join("blobs").join(&a.manifest.blob_sha256), bytes)?;
    assert!(matches!(
        s.verify(&a.manifest_sha256),
        Err(Error::Integrity)
    ));
    assert!(matches!(
        s.import(&f, None, None, limits(), |_| true),
        Err(Error::Integrity)
    ));
    Ok(())
}
#[test]
fn manifest_hash_and_tags_are_checked() -> Test {
    let d = setup()?;
    let f = model(d.path())?;
    let s = Store::open(d.path())?;
    let a = s.import(&f, None, None, limits(), |_| true)?;
    s.tag("test-model", &a.manifest_sha256)?;
    assert_eq!(s.resolve_tag("test-model")?, a.manifest_sha256);
    assert!(matches!(
        s.tag("test-model", &a.manifest_sha256),
        Err(Error::Exists)
    ));
    assert!(matches!(
        s.tag("../escape", &a.manifest_sha256),
        Err(Error::InvalidTag)
    ));
    assert!(matches!(s.inspect("../escape"), Err(Error::InvalidId)));
    fs::write(d.path().join("manifests").join(&a.manifest_sha256), b"{}")?;
    assert!(matches!(
        s.inspect(&a.manifest_sha256),
        Err(Error::Integrity)
    ));
    assert!(s.resolve_tag("test-model").is_err());
    Ok(())
}
#[test]
fn malformed_and_over_budget_metadata_rejected() -> Test {
    let d = setup()?;
    let f = model(d.path())?;
    let s = Store::open(d.path())?;
    let mut l = limits();
    l.metadata_bytes = 25;
    assert!(s.import(&f, None, None, l, |_| true).is_err());
    fs::write(&f, b"GGUF")?;
    assert!(s.import(&f, None, None, limits(), |_| true).is_err());
    assert!(s.list(1)?.is_empty());
    Ok(())
}
#[test]
fn exclusive_store_lock_and_reopen() -> Test {
    let d = setup()?;
    let s = Store::open(d.path())?;
    assert!(matches!(Store::open(d.path()), Err(Error::Busy)));
    drop(s);
    Store::open(d.path())?;
    Ok(())
}
#[cfg(unix)]
#[test]
fn rejects_symlink_source_and_blob_directory() -> Test {
    use std::os::unix::fs::symlink;
    let d = setup()?;
    let f = model(d.path())?;
    let link = d.path().join("link.gguf");
    symlink(&f, &link)?;
    let s = Store::open(d.path())?;
    assert!(matches!(
        s.import(&link, None, None, limits(), |_| true),
        Err(Error::UnsafePath)
    ));
    drop(s);
    fs::remove_dir(d.path().join("blobs"))?;
    symlink(d.path(), d.path().join("blobs"))?;
    assert!(matches!(Store::open(d.path()), Err(Error::UnsafePath)));
    Ok(())
}

#[test]
fn existing_open_is_non_initializing_and_blob_verification_is_bounded() -> Test {
    let dir = setup()?;
    assert!(Store::open_existing(dir.path()).is_err());
    assert_eq!(fs::read_dir(dir.path())?.count(), 0);
    let file = model(dir.path())?;
    let store = Store::open(dir.path())?;
    let imported = store.import(&file, None, None, limits(), |_| true)?;
    assert!(matches!(Store::open_existing(dir.path()), Err(Error::Busy)));
    drop(store);
    let store = Store::open_existing(dir.path())?;
    let id = &imported.manifest_sha256;
    let bytes = imported.manifest.bytes;
    assert!(matches!(
        store.verify_bounded(id, bytes - 1),
        Err(Error::Limit)
    ));
    assert_eq!(store.verify_bounded(id, bytes)?, imported.manifest);
    Ok(())
}
