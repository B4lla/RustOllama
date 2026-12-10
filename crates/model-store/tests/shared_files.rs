#![cfg(feature = "shared-cas-lab")]
mod support;
use ai_model_store::{
    Error,
    shared::{Limits, Namespace, RefKey, Scope, SharedCas},
};
use std::{fs, path::Path};
type Test = Result<(), Box<dyn std::error::Error>>;
fn scope(owner: &str) -> Scope {
    Scope {
        owner: owner.into(),
        workspace: "w".into(),
        project: None,
        conversation: None,
    }
}
fn key(id: &str) -> RefKey {
    RefKey {
        namespace: Namespace::Attachment,
        id: id.into(),
    }
}
fn caps() -> Limits {
    Limits {
        max_blob_bytes: 1024,
        max_library_bytes: 8192,
        free_margin_bytes: 0,
    }
}
fn file(root: &Path, name: &str, bytes: &[u8]) -> std::io::Result<std::path::PathBuf> {
    let p = root.join(name);
    fs::write(&p, bytes)?;
    Ok(p)
}
#[tokio::test]
async fn file_roundtrip_dedup_quota_and_restart() -> Test {
    let root = support::private_cas_dir()?;
    let src = tempfile::tempdir()?;
    let out = support::private_cas_dir()?;
    let path = file(src.path(), "a", b"data")?;
    let s = scope("a");
    let mut cas = SharedCas::initialize(root.path()).await?;
    let a = cas.preview_file(&s, &key("a"), &path, 1024, |_| true)?;
    assert!(
        !cas.import_file(&s, &key("a"), &path, &a, 1, caps(), true, |_| true)
            .await?
            .reused_blob
    );
    let b = cas.preview_file(&s, &key("b"), &path, 1024, |_| true)?;
    assert!(
        cas.import_file(&s, &key("b"), &path, &b, 2, caps(), true, |_| true)
            .await?
            .reused_blob
    );
    let q = cas.quota_review(4, caps()).await?;
    assert_eq!(q.physical_bytes, 4);
    assert_eq!(q.projected_library_bytes, 8);
    assert_eq!(cas.maintenance_inventory().await?.live_refs, 2);
    cas.close().await?;
    let mut cas = SharedCas::open(root.path()).await?;
    let target = out.path().join("restore");
    cas.export_file(&s, &key("b"), &target, &b.payload, 1024, 0, true, |_| true)
        .await?;
    assert_eq!(fs::read(&target)?, b"data");
    assert_eq!(fs::read(&path)?, b"data");
    assert!(matches!(
        cas.export_file(&s, &key("b"), &target, &b.payload, 1024, 0, true, |_| true)
            .await,
        Err(Error::Exists)
    ));
    Ok(())
}
#[tokio::test]
async fn changed_bytes_wrong_scope_and_cancel_never_publish() -> Test {
    let root = support::private_cas_dir()?;
    let src = tempfile::tempdir()?;
    let out = support::private_cas_dir()?;
    let path = file(src.path(), "a", b"data")?;
    let s = scope("a");
    let mut cas = SharedCas::initialize(root.path()).await?;
    let a = cas.preview_file(&s, &key("a"), &path, 1024, |_| true)?;
    assert!(matches!(
        cas.import_file(&scope("b"), &key("a"), &path, &a, 1, caps(), true, |_| true)
            .await,
        Err(Error::Stale)
    ));
    fs::write(&path, b"evil")?;
    assert!(matches!(
        cas.import_file(&s, &key("a"), &path, &a, 1, caps(), true, |_| true)
            .await,
        Err(Error::Integrity)
    ));
    fs::write(&path, b"data")?;
    assert!(matches!(
        cas.import_file(&s, &key("a"), &path, &a, 1, caps(), true, |n| n == 0)
            .await,
        Err(Error::Cancelled)
    ));
    assert_eq!(cas.maintenance_inventory().await?.live_refs, 0);
    cas.import_file(&s, &key("a"), &path, &a, 1, caps(), true, |_| true)
        .await?;
    let target = out.path().join("cancelled");
    assert!(matches!(
        cas.export_file(&s, &key("a"), &target, &a.payload, 1024, 0, true, |n| n
            == 0)
            .await,
        Err(Error::Cancelled)
    ));
    assert!(!target.exists());
    assert!(matches!(
        cas.export_file(
            &scope("b"),
            &key("a"),
            &target,
            &a.payload,
            1024,
            0,
            true,
            |_| true
        )
        .await,
        Err(Error::Missing)
    ));
    Ok(())
}
#[tokio::test]
async fn limits_and_internal_paths_are_rejected() -> Test {
    let root = support::private_cas_dir()?;
    let src = tempfile::tempdir()?;
    let path = file(src.path(), "a", b"data")?;
    let s = scope("a");
    let mut cas = SharedCas::initialize(root.path()).await?;
    let a = cas.preview_file(&s, &key("a"), &path, 1024, |_| true)?;
    let small = Limits {
        max_blob_bytes: 3,
        ..caps()
    };
    assert!(!cas.quota_review(4, small).await?.within_limits);
    assert!(matches!(
        cas.import_file(&s, &key("a"), &path, &a, 1, small, true, |_| true)
            .await,
        Err(Error::Quota)
    ));
    assert!(matches!(
        cas.import_file(&s, &key("a"), &path, &a, 1, caps(), false, |_| true)
            .await,
        Err(Error::State)
    ));
    cas.import_file(&s, &key("a"), &path, &a, 1, caps(), true, |_| true)
        .await?;
    assert!(matches!(
        cas.preview_file(
            &s,
            &key("b"),
            &root.path().join("index.sqlite"),
            1024,
            |_| true
        ),
        Err(Error::UnsafePath)
    ));
    assert!(matches!(
        cas.export_file(
            &s,
            &key("a"),
            &root.path().join("bad"),
            &a.payload,
            1024,
            0,
            true,
            |_| true
        )
        .await,
        Err(Error::UnsafePath)
    ));
    assert!(matches!(
        cas.quota_review(u64::MAX, caps()).await,
        Err(Error::Limit)
    ));
    Ok(())
}
#[cfg(unix)]
#[tokio::test]
async fn links_are_rejected() -> Test {
    use std::os::unix::fs::symlink;
    let root = support::private_cas_dir()?;
    let src = tempfile::tempdir()?;
    let out = support::private_cas_dir()?;
    let path = file(src.path(), "a", b"data")?;
    let link = src.path().join("link");
    symlink(&path, &link)?;
    let s = scope("a");
    let mut cas = SharedCas::initialize(root.path()).await?;
    assert!(matches!(
        cas.preview_file(&s, &key("a"), &link, 1024, |_| true),
        Err(Error::UnsafePath)
    ));
    let a = cas.preview_file(&s, &key("a"), &path, 1024, |_| true)?;
    cas.import_file(&s, &key("a"), &path, &a, 1, caps(), true, |_| true)
        .await?;
    let target = out.path().join("link");
    symlink(&path, &target)?;
    assert!(matches!(
        cas.export_file(&s, &key("a"), &target, &a.payload, 1024, 0, true, |_| true)
            .await,
        Err(Error::UnsafePath)
    ));
    Ok(())
}
