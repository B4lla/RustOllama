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

#[test]
fn versioned_tags_legacy_and_rollback_survive_reopen() -> Test {
    use ai_model_store::catalog::Change;
    let d = setup()?;
    let file = model(d.path())?;
    let s = Store::open(d.path())?;
    let a = s.import(&file, None, None, limits(), |_| true)?;
    fs::write(&file, fixture("second"))?;
    let b = s.import(&file, None, None, limits(), |_| true)?;
    s.tag("model", &a.manifest_sha256)?;
    let head = s.reference_summary()?.head;
    let updated = s.change_reference(
        &head,
        Change::SetTag {
            tag: "model".into(),
            expected: Some(a.manifest_sha256.clone()),
            manifest: b.manifest_sha256.clone(),
        },
    )?;
    assert_eq!(s.resolve_tag("model")?, b.manifest_sha256);
    assert!(matches!(
        s.change_reference(
            &head,
            Change::Rollback {
                tag: "model".into(),
                expected: b.manifest_sha256.clone(),
                to_generation: 0
            }
        ),
        Err(Error::Stale)
    ));
    drop(s);
    let s = Store::open(d.path())?;
    let rolled = s.change_reference(
        &updated.head,
        Change::Rollback {
            tag: "model".into(),
            expected: b.manifest_sha256.clone(),
            to_generation: 0,
        },
    )?;
    assert_eq!(s.resolve_tag("model")?, a.manifest_sha256);
    let history = s.catalog_tag("model")?.ok_or("missing tag")?.history;
    assert_eq!(history.len(), 3);
    assert_eq!(history[2].rollback_to, Some(0));
    assert_eq!(s.reference_events(&rolled.head, 0, 1)?.len(), 1);
    assert!(s.cleanup_preview()?.unreferenced_manifests.is_empty());
    Ok(())
}
#[test]
fn versioned_new_tag_cannot_be_shadowed_by_legacy() -> Test {
    use ai_model_store::catalog::Change;
    let d = setup()?;
    let file = model(d.path())?;
    let s = Store::open(d.path())?;
    let a = s.import(&file, None, None, limits(), |_| true)?;
    s.change_reference(
        &s.reference_summary()?.head,
        Change::SetTag {
            tag: "new".into(),
            expected: None,
            manifest: a.manifest_sha256.clone(),
        },
    )?;
    assert!(matches!(
        s.tag("new", &a.manifest_sha256),
        Err(Error::Exists)
    ));
    assert_eq!(s.resolve_tag("new")?, a.manifest_sha256);
    Ok(())
}
#[test]
fn pin_and_hold_tombstones_and_exact_release() -> Test {
    use ai_model_store::catalog::{CatalogFilter, Change};
    let d = setup()?;
    let file = model(d.path())?;
    let s = Store::open(d.path())?;
    let a = s.import(&file, None, None, limits(), |_| true)?;
    let mut h = s.reference_summary()?.head;
    for change in [
        Change::Pin {
            key: "p".into(),
            manifest: a.manifest_sha256.clone(),
        },
        Change::Hold {
            key: "h".into(),
            manifest: a.manifest_sha256.clone(),
        },
    ] {
        h = s.change_reference(&h, change)?.head;
    }
    let p = s.catalog_page(
        &h,
        &CatalogFilter {
            pinned_only: true,
            ..CatalogFilter::default()
        },
        None,
        1,
    )?;
    assert!(
        p.rows[0].pinned
            && p.rows[0].held
            && !p.rows[0].hash_verified
            && !p.rows[0].runtime_validated
    );
    assert!(matches!(
        s.change_reference(
            &h,
            Change::Release {
                key: "h".into(),
                expected: "0".repeat(64)
            }
        ),
        Err(Error::Stale)
    ));
    h = s
        .change_reference(
            &h,
            Change::Release {
                key: "h".into(),
                expected: a.manifest_sha256.clone(),
            },
        )?
        .head;
    h = s
        .change_reference(
            &h,
            Change::Unpin {
                key: "p".into(),
                expected: a.manifest_sha256.clone(),
            },
        )?
        .head;
    assert!(matches!(
        s.change_reference(
            &h,
            Change::Hold {
                key: "h".into(),
                manifest: a.manifest_sha256.clone()
            }
        ),
        Err(Error::Exists)
    ));
    assert!(s.cleanup_preview()?.unreferenced_manifests.is_empty());
    Ok(())
}
#[test]
fn journal_gap_or_changed_parent_fails_closed() -> Test {
    use ai_model_store::catalog::Change;
    let d = setup()?;
    let file = model(d.path())?;
    let s = Store::open(d.path())?;
    let a = s.import(&file, None, None, limits(), |_| true)?;
    let h = s
        .change_reference(
            &s.reference_summary()?.head,
            Change::Pin {
                key: "p".into(),
                manifest: a.manifest_sha256.clone(),
            },
        )?
        .head;
    s.change_reference(
        &h,
        Change::Hold {
            key: "h".into(),
            manifest: a.manifest_sha256.clone(),
        },
    )?;
    let first = d.path().join("references/00000000000000000001.json");
    let bytes = fs::read(&first)?;
    let mut v: serde_json::Value = serde_json::from_slice(&bytes)?;
    v["change"]["Pin"]["key"] = "q".into();
    fs::write(&first, serde_json::to_vec(&v)?)?;
    assert!(matches!(s.reference_summary(), Err(Error::Integrity)));
    fs::remove_file(first)?;
    assert!(matches!(s.cleanup_preview(), Err(Error::Integrity)));
    Ok(())
}
#[test]
fn inventory_dedup_orphan_and_missing_blob_are_distinct() -> Test {
    use ai_model_store::catalog::{BlobObservation, CatalogFilter};
    let d = setup()?;
    let file = model(d.path())?;
    let s = Store::open(d.path())?;
    let a = s.import(&file, Some("one"), None, limits(), |_| true)?;
    let b = s.import(&file, Some("two"), None, limits(), |_| true)?;
    let orphan = "f".repeat(64);
    fs::write(d.path().join("blobs").join(&orphan), b"orphan")?;
    let i = s.inventory()?;
    assert_eq!(i.manifests, 2);
    assert_eq!(
        i.blobs
            .iter()
            .find(|b| b.sha256 == a.manifest.blob_sha256)
            .ok_or("blob")?
            .manifest_count,
        2
    );
    assert_eq!(i.orphan_blob_bytes, 6);
    let p = s.cleanup_preview()?;
    assert_eq!(p.orphan_blobs[0].sha256, orphan);
    assert_eq!(p.unreferenced_manifests.len(), 2);
    assert!(!p.deletion_authorized);
    assert!(d.path().join("blobs").join(orphan).exists());
    fs::remove_file(d.path().join("blobs").join(&a.manifest.blob_sha256))?;
    let h = s.reference_summary()?.head;
    let p = s.catalog_page(&h, &CatalogFilter::default(), None, 64)?;
    assert!(
        p.rows
            .iter()
            .all(|r| r.observation == BlobObservation::Missing)
    );
    assert!(matches!(s.cleanup_preview(), Err(Error::Integrity)));
    assert_eq!(s.inventory()?.missing_or_mismatched_manifests.len(), 2);
    assert_ne!(a.manifest_sha256, b.manifest_sha256);
    Ok(())
}
#[test]
fn legacy_baseline_bound_and_new_create_only_tags_use_journal() -> Test {
    use ai_model_store::catalog::Change;
    let d = setup()?;
    let file = model(d.path())?;
    let s = Store::open(d.path())?;
    let a = s.import(&file, None, None, limits(), |_| true)?;
    let empty = s.reference_summary()?.head;
    s.tag("old", &a.manifest_sha256)?;
    let baseline = s.reference_summary()?.head;
    assert_eq!(baseline.generation, 0);
    assert_ne!(baseline, empty);
    assert!(matches!(
        s.change_reference(
            &empty,
            Change::Pin {
                key: "p".into(),
                manifest: a.manifest_sha256.clone()
            }
        ),
        Err(Error::Stale)
    ));
    s.change_reference(
        &baseline,
        Change::Pin {
            key: "p".into(),
            manifest: a.manifest_sha256.clone(),
        },
    )?;
    s.tag("new", &a.manifest_sha256)?;
    assert!(!d.path().join("tags/tag-new").exists());
    assert_eq!(s.catalog_tag("new")?.ok_or("missing")?.generation, 2);
    fs::remove_file(d.path().join("tags/tag-old"))?;
    assert!(matches!(s.reference_summary(), Err(Error::Integrity)));
    Ok(())
}
#[test]
fn corrupt_target_never_advances_reference_head() -> Test {
    use ai_model_store::catalog::Change;
    let d = setup()?;
    let file = model(d.path())?;
    let s = Store::open(d.path())?;
    let a = s.import(&file, None, None, limits(), |_| true)?;
    let h = s.reference_summary()?.head;
    fs::write(
        d.path().join("blobs").join(&a.manifest.blob_sha256),
        b"corrupt",
    )?;
    assert!(matches!(
        s.change_reference(
            &h,
            Change::SetTag {
                tag: "bad".into(),
                expected: None,
                manifest: a.manifest_sha256
            }
        ),
        Err(Error::Integrity)
    ));
    assert_eq!(s.reference_summary()?.head, h);
    Ok(())
}
#[test]
fn catalogue_pages_filter_and_stale_reference_head() -> Test {
    use ai_model_store::catalog::{CatalogFilter, Change};
    let d = setup()?;
    let file = model(d.path())?;
    let s = Store::open(d.path())?;
    let a = s.import(&file, Some("one"), None, limits(), |_| true)?;
    s.import(&file, Some("two"), None, limits(), |_| true)?;
    let h = s.reference_summary()?.head;
    let p = s.catalog_page(&h, &CatalogFilter::default(), None, 1)?;
    let p2 = s.catalog_page(&h, &CatalogFilter::default(), p.next.as_deref(), 1)?;
    assert_ne!(p.rows[0].manifest_sha256, p2.rows[0].manifest_sha256);
    assert!(p2.next.is_none());
    let receipt = s.change_reference(
        &h,
        Change::SetTag {
            tag: "selected".into(),
            expected: None,
            manifest: a.manifest_sha256,
        },
    )?;
    assert!(matches!(
        s.catalog_page(&h, &CatalogFilter::default(), None, 1),
        Err(Error::Stale)
    ));
    let p = s.catalog_page(
        &receipt.head,
        &CatalogFilter {
            tagged_only: true,
            architecture: Some("llama".into()),
            pinned_only: false,
        },
        None,
        64,
    )?;
    assert_eq!(p.rows.len(), 1);
    Ok(())
}

fn sha(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(bytes))
}
fn ollama_fixture(root: &Path) -> Result<(Vec<u8>, String), Box<dyn std::error::Error>> {
    let weights = fixture("ollama-fixture");
    let hash = sha(&weights);
    let config = b"{}";
    let ch = sha(config);
    let template = b"fixture";
    let th = sha(template);
    fs::create_dir_all(root.join("manifests/registry.ollama.ai/library/test"))?;
    fs::create_dir_all(root.join("blobs"))?;
    for (h, b) in [
        (&hash, weights.as_slice()),
        (&ch, config.as_slice()),
        (&th, template.as_slice()),
    ] {
        fs::write(root.join("blobs").join(format!("sha256-{h}")), b)?;
    }
    let m = serde_json::json!({"schemaVersion":2,"mediaType":"application/vnd.docker.distribution.manifest.v2+json",
        "config":{"mediaType":"application/vnd.docker.container.image.v1+json","digest":format!("sha256:{ch}"),"size":config.len()},
        "layers":[{"mediaType":"application/vnd.ollama.image.model","digest":format!("sha256:{hash}"),"size":weights.len()},
            {"mediaType":"application/vnd.ollama.image.template","digest":format!("sha256:{th}"),"size":template.len()}]});
    let raw = serde_json::to_vec(&m)?;
    fs::write(
        root.join("manifests/registry.ollama.ai/library/test/latest"),
        &raw,
    )?;
    Ok((raw, hash))
}
const PARTS: [&str; 4] = ["registry.ollama.ai", "library", "test", "latest"];
#[test]
fn ollama_weights_only_review_import_and_dedup_without_source_changes() -> Test {
    use ai_model_store::ollama;
    let src = setup()?;
    let dst = setup()?;
    let (raw, hash) = ollama_fixture(src.path())?;
    let p = ollama::preview(src.path(), &PARTS)?;
    assert!(p.weights_are_gguf);
    assert_eq!(p.weights.sha256, hash);
    assert_eq!(p.auxiliary.len(), 1);
    let mut s = Store::open(dst.path())?;
    assert!(matches!(
        s.import_ollama_weights(src.path(), &PARTS, &p, false, limits(), |_| true),
        Err(Error::State)
    ));
    let a = s.import_ollama_weights(src.path(), &PARTS, &p, true, limits(), |_| true)?;
    assert!(a.manifest.matched_expected_checksum);
    assert_eq!(a.manifest.blob_sha256, hash);
    assert!(
        s.import_ollama_weights(src.path(), &PARTS, &p, true, limits(), |_| true)?
            .reused_blob
    );
    assert_eq!(
        fs::read(
            src.path()
                .join("manifests/registry.ollama.ai/library/test/latest")
        )?,
        raw
    );
    assert_eq!(
        sha(&fs::read(
            src.path().join("blobs").join(format!("sha256-{hash}"))
        )?),
        hash
    );
    assert_eq!(s.reference_summary()?.tags, 0);
    Ok(())
}
#[test]
fn ollama_rejects_traversal_multi_model_and_stale_review() -> Test {
    use ai_model_store::ollama;
    let src = setup()?;
    let dst = setup()?;
    let (raw, _) = ollama_fixture(src.path())?;
    assert!(matches!(
        ollama::preview(src.path(), &["..", "library", "test", "latest"]),
        Err(Error::UnsafePath)
    ));
    let p = ollama::preview(src.path(), &PARTS)?;
    let file = src
        .path()
        .join("manifests/registry.ollama.ai/library/test/latest");
    let mut v: serde_json::Value = serde_json::from_slice(&raw)?;
    let extra = v["layers"][0].clone();
    v["layers"].as_array_mut().ok_or("layers")?.push(extra);
    fs::write(&file, serde_json::to_vec(&v)?)?;
    assert!(matches!(
        ollama::preview(src.path(), &PARTS),
        Err(Error::Unsupported)
    ));
    fs::write(&file, [raw.as_slice(), b" "].concat())?;
    let mut s = Store::open(dst.path())?;
    assert!(matches!(
        s.import_ollama_weights(src.path(), &PARTS, &p, true, limits(), |_| true),
        Err(Error::Stale)
    ));
    assert!(s.list(1)?.is_empty());
    Ok(())
}
#[test]
fn ollama_hash_mismatch_does_not_publish() -> Test {
    use ai_model_store::ollama;
    let src = setup()?;
    let dst = setup()?;
    let (_, hash) = ollama_fixture(src.path())?;
    let p = ollama::preview(src.path(), &PARTS)?;
    let path = src.path().join("blobs").join(format!("sha256-{hash}"));
    let mut b = fs::read(&path)?;
    let last = b.len() - 1;
    b[last] ^= 1;
    fs::write(path, b)?;
    let mut s = Store::open(dst.path())?;
    assert!(matches!(
        s.import_ollama_weights(src.path(), &PARTS, &p, true, limits(), |_| true),
        Err(Error::Integrity)
    ));
    assert_eq!(s.committed_bytes()?, 0);
    Ok(())
}
fn transfer(bytes: &[u8]) -> ai_model_store::acquisition::Spec {
    use ai_model_store::acquisition::{Source, Spec};
    Spec {
        source: Source::HuggingFace,
        origin: "owner/repo:immutable-revision/file.gguf".into(),
        sha256: sha(bytes),
        bytes: bytes.len() as u64,
        etag: "\"fixture\"".into(),
    }
}
fn review() -> ai_model_store::acquisition::Review {
    ai_model_store::acquisition::Review {
        download_confirmed: true,
        license_reviewed: true,
        source_verified: true,
    }
}
fn staging() -> ai_model_store::acquisition::StagingLimits {
    ai_model_store::acquisition::StagingLimits {
        max_partial_bytes: 4096,
        max_total_staging_bytes: 8192,
        free_margin_bytes: 0,
    }
}
fn response(
    spec: &ai_model_store::acquisition::Spec,
    offset: u64,
) -> ai_model_store::acquisition::Response {
    use ai_model_store::acquisition::Response;
    Response {
        status: if offset == 0 { 200 } else { 206 },
        etag: Some(spec.etag.clone()),
        content_range: if offset == 0 {
            None
        } else {
            Some(format!("bytes {offset}-{}/{}", spec.bytes - 1, spec.bytes))
        },
        content_length: Some(spec.bytes - offset),
        identity_encoding: true,
        transport_verified: true,
    }
}
#[test]
fn download_short_body_resume_reopen_verify_and_explicit_discard() -> Test {
    use ai_model_store::acquisition::Progress;
    let d = setup()?;
    let b = fixture("download");
    let spec = transfer(&b);
    let mut s = Store::open(d.path())?;
    let q = s.download_request(&spec, review(), staging())?;
    assert_eq!(
        s.receive_download(
            &spec,
            review(),
            staging(),
            &q,
            &response(&spec, 0),
            &b[..40],
            |_| true
        )?,
        Progress::Incomplete { offset: 40 }
    );
    drop(s);
    let mut s = Store::open(d.path())?;
    let q = s.download_request(&spec, review(), staging())?;
    assert_eq!(q.range.as_deref(), Some("bytes=40-"));
    assert_eq!(q.if_range.as_deref(), Some(spec.etag.as_str()));
    assert_eq!(
        s.receive_download(
            &spec,
            review(),
            staging(),
            &q,
            &response(&spec, 40),
            &b[40..],
            |_| true
        )?,
        Progress::Complete { offset: spec.bytes }
    );
    assert!(s.download_request(&spec, review(), staging())?.verify_only);
    assert!(
        s.finalize_download(&spec, review(), staging(), limits(), |_| true)?
            .manifest
            .matched_expected_checksum
    );
    assert!(matches!(
        s.discard_partial(&spec, 40, true),
        Err(Error::Stale)
    ));
    assert!(matches!(
        s.discard_partial(&spec, spec.bytes, false),
        Err(Error::State)
    ));
    s.discard_partial(&spec, spec.bytes, true)?;
    assert_eq!(s.committed_bytes()?, spec.bytes);
    assert_eq!(s.inventory()?.staging_bytes, 0);
    Ok(())
}
#[test]
fn download_protocol_matrix_fails_closed() -> Test {
    use ai_model_store::acquisition::{Decision, decide, retry_delay};
    let spec = transfer(b"1234567890");
    let mut r = response(&spec, 4);
    assert_eq!(decide(&spec, 4, &r)?, Decision::Receive { bytes: 6 });
    r.content_range = Some("bytes 3-9/10".into());
    assert_eq!(decide(&spec, 4, &r)?, Decision::RestartRequired);
    r = response(&spec, 4);
    r.etag = Some("\"other\"".into());
    assert_eq!(decide(&spec, 4, &r)?, Decision::RestartRequired);
    r = response(&spec, 0);
    assert_eq!(decide(&spec, 4, &r)?, Decision::RestartRequired);
    r.status = 416;
    r.content_range = Some("bytes */10".into());
    assert_eq!(decide(&spec, 10, &r)?, Decision::VerifyComplete);
    r.status = 302;
    assert_eq!(decide(&spec, 4, &r)?, Decision::Reject);
    r.status = 503;
    r.transport_verified = false;
    assert_eq!(decide(&spec, 4, &r)?, Decision::Reject);
    r.transport_verified = true;
    assert_eq!(decide(&spec, 4, &r)?, Decision::RetryTransient);
    assert_eq!(retry_delay(Decision::RetryTransient, 2, 100, 20), Some(420));
    assert_eq!(retry_delay(Decision::RetryTransient, 3, 100, 20), None);
    assert_eq!(retry_delay(Decision::RestartRequired, 0, 100, 20), None);
    let mut weak = spec;
    weak.etag = "W/\"weak\"".into();
    assert!(weak.request(0).is_err());
    Ok(())
}
#[test]
fn download_quota_review_stale_request_and_oversize_body() -> Test {
    let d = setup()?;
    let b = fixture("download");
    let spec = transfer(&b);
    let mut s = Store::open(d.path())?;
    let mut denied = review();
    denied.license_reviewed = false;
    assert!(matches!(
        s.download_request(&spec, denied, staging()),
        Err(Error::State)
    ));
    let mut small = staging();
    small.max_total_staging_bytes = spec.bytes - 1;
    assert!(matches!(
        s.download_request(&spec, review(), small),
        Err(Error::Quota)
    ));
    let q = s.download_request(&spec, review(), staging())?;
    let extra = [b.as_slice(), b"x"].concat();
    assert!(matches!(
        s.receive_download(
            &spec,
            review(),
            staging(),
            &q,
            &response(&spec, 0),
            extra.as_slice(),
            |_| true
        ),
        Err(Error::Protocol)
    ));
    assert_eq!(s.download_request(&spec, review(), staging())?.offset, 0);
    s.receive_download(
        &spec,
        review(),
        staging(),
        &q,
        &response(&spec, 0),
        &b[..40],
        |_| true,
    )?;
    assert!(matches!(
        s.receive_download(
            &spec,
            review(),
            staging(),
            &q,
            &response(&spec, 0),
            b.as_slice(),
            |_| true
        ),
        Err(Error::Stale)
    ));
    assert_eq!(s.committed_bytes()?, 0);
    Ok(())
}
#[test]
fn download_cancel_and_bad_final_hash_never_publish() -> Test {
    use ai_model_store::acquisition::Progress;
    let d = setup()?;
    let b = fixture("download");
    let spec = transfer(&b);
    let mut s = Store::open(d.path())?;
    let q = s.download_request(&spec, review(), staging())?;
    assert_eq!(
        s.receive_download(
            &spec,
            review(),
            staging(),
            &q,
            &response(&spec, 0),
            &b[..40],
            |n| n == 0
        )?,
        Progress::Cancelled { offset: 40 }
    );
    let q = s.download_request(&spec, review(), staging())?;
    let mut tail = b[40..].to_vec();
    tail[0] ^= 1;
    s.receive_download(
        &spec,
        review(),
        staging(),
        &q,
        &response(&spec, 40),
        tail.as_slice(),
        |_| true,
    )?;
    assert!(matches!(
        s.finalize_download(&spec, review(), staging(), limits(), |_| true),
        Err(Error::Integrity)
    ));
    assert!(s.list(1)?.is_empty());
    assert_eq!(s.committed_bytes()?, 0);
    Ok(())
}

#[test]
fn download_cancel_at_final_chunk_still_checks_framing() -> Test {
    use ai_model_store::acquisition::Progress;
    let d = setup()?;
    let b = fixture("download");
    let spec = transfer(&b);
    let mut s = Store::open(d.path())?;
    let q = s.download_request(&spec, review(), staging())?;
    let extra = [b.as_slice(), b"x"].concat();
    assert!(matches!(
        s.receive_download(
            &spec,
            review(),
            staging(),
            &q,
            &response(&spec, 0),
            extra.as_slice(),
            |n| n == 0
        ),
        Err(Error::Protocol)
    ));
    assert_eq!(s.download_request(&spec, review(), staging())?.offset, 0);
    assert_eq!(
        s.receive_download(
            &spec,
            review(),
            staging(),
            &q,
            &response(&spec, 0),
            b.as_slice(),
            |n| n == 0
        )?,
        Progress::Cancelled { offset: spec.bytes }
    );
    assert!(s.download_request(&spec, review(), staging())?.verify_only);
    assert_eq!(s.committed_bytes()?, 0);
    Ok(())
}

#[cfg(feature = "shared-cas-lab")]
mod shared_cas_tests {
    use super::*;
    use ai_model_store::shared::{
        Limits as CasLimits, Namespace, Payload, RefKey, Scope, SharedCas,
    };
    use std::io::Read;
    fn scope(owner: &str) -> Scope {
        Scope {
            owner: owner.into(),
            workspace: "w".into(),
            project: None,
            conversation: None,
        }
    }
    fn key(namespace: Namespace, id: &str) -> RefKey {
        RefKey {
            namespace,
            id: id.into(),
        }
    }
    fn payload(b: &[u8]) -> Payload {
        Payload {
            sha256: sha(b),
            bytes: b.len() as u64,
        }
    }
    fn caps() -> CasLimits {
        CasLimits {
            max_blob_bytes: 65536,
            max_library_bytes: 1048576,
            free_margin_bytes: 0,
        }
    }
    #[tokio::test]
    async fn namespaces_and_exact_scope_share_bytes_not_references() -> Test {
        let d = setup()?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let s = scope("a");
        let other = scope("b");
        let b = b"fixture";
        let p = payload(b);
        let m = key(Namespace::Model, "m");
        let a = key(Namespace::Attachment, "a");
        assert!(
            !cas.put(&s, &m, &p, 1, caps(), b.as_slice(), |_| true)
                .await?
                .reused_blob
        );
        assert!(matches!(
            cas.read_verified(&other, &m).await,
            Err(Error::Missing)
        ));
        assert!(
            cas.put(&other, &a, &p, 2, caps(), b.as_slice(), |_| true)
                .await?
                .reused_blob
        );
        assert!(matches!(
            cas.put(
                &other,
                &key(Namespace::Artifact, "forged"),
                &p,
                3,
                caps(),
                b"invalid".as_slice(),
                |_| true
            )
            .await,
            Err(Error::Integrity)
        ));
        let i = cas.maintenance_inventory().await?;
        assert_eq!(i.physical_blobs, 1);
        assert_eq!(i.live_refs, 2);
        let mut bytes = Vec::new();
        cas.read_verified(&s, &m).await?.read_to_end(&mut bytes)?;
        assert_eq!(bytes, b);
        assert!(
            cas.list(&s, Namespace::Attachment, None, 32, false)
                .await?
                .records
                .is_empty()
        );
        cas.close().await?;
        let mut cas = SharedCas::open(d.path()).await?;
        assert_eq!(cas.reference(&other, &a).await?.payload, p);
        Ok(())
    }
    #[tokio::test]
    async fn lease_release_and_retirement_are_terminal() -> Test {
        let d = setup()?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let s = scope("a");
        let k = key(Namespace::Revision, "r");
        let p = payload(b"rev");
        cas.put(&s, &k, &p, 1, caps(), b"rev".as_slice(), |_| true)
            .await?;
        let lease = cas.acquire(&s, &k, "lease", 2).await?;
        assert!(matches!(
            cas.retire(&s, &k, &p, 3, true).await,
            Err(Error::Busy)
        ));
        assert!(matches!(
            cas.release(&s, &lease, 3, false).await,
            Err(Error::State)
        ));
        assert!(matches!(
            cas.release(&scope("other"), &lease, 3, true).await,
            Err(Error::Stale)
        ));
        cas.release(&s, &lease, 4, true).await?;
        assert!(matches!(
            cas.acquire(&s, &k, "lease", 5).await,
            Err(Error::Exists)
        ));
        assert!(matches!(
            cas.retire(&s, &k, &p, 3, true).await,
            Err(Error::Busy)
        ));
        cas.retire(&s, &k, &p, 5, true).await?;
        assert!(matches!(
            cas.read_verified(&s, &k).await,
            Err(Error::Missing)
        ));
        assert!(matches!(
            cas.put(&s, &k, &p, 6, caps(), b"rev".as_slice(), |_| true)
                .await,
            Err(Error::Stale)
        ));
        let i = cas.maintenance_inventory().await?;
        assert_eq!(i.physical_blobs, 1);
        assert_eq!(i.retired_refs, 1);
        assert_eq!(i.active_leases, 0);
        Ok(())
    }
    #[tokio::test]
    async fn quota_cancel_orphan_and_missing_registered_are_distinct() -> Test {
        let d = setup()?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let s = scope("a");
        let k = key(Namespace::Artifact, "a");
        let p = payload(b"payload");
        let mut l = caps();
        l.max_library_bytes = 1;
        assert!(matches!(
            cas.put(&s, &k, &p, 1, l, b"payload".as_slice(), |_| true)
                .await,
            Err(Error::Quota)
        ));
        assert!(matches!(
            cas.put(&s, &k, &p, 1, caps(), b"payload".as_slice(), |n| n == 0)
                .await,
            Err(Error::Cancelled)
        ));
        assert_eq!(cas.maintenance_inventory().await?.physical_blobs, 0);
        let dir = d.path().join("blobs").join(&p.sha256[..2]);
        fs::create_dir(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        }
        let path = dir.join(&p.sha256);
        fs::write(&path, b"payload")?;
        assert_eq!(
            cas.maintenance_inventory().await?.unregistered,
            vec![p.clone()]
        );
        assert!(
            cas.put(&s, &k, &p, 2, caps(), b"payload".as_slice(), |_| true)
                .await?
                .reused_blob
        );
        fs::remove_file(path)?;
        assert_eq!(
            cas.maintenance_inventory().await?.missing_or_wrong_size,
            vec![p.clone()]
        );
        assert!(matches!(
            cas.put(&s, &k, &p, 3, caps(), b"payload".as_slice(), |_| true)
                .await,
            Err(Error::Integrity)
        ));
        Ok(())
    }
    #[tokio::test]
    async fn copy_plan_keeps_source_and_rejects_stale_or_other_scope() -> Test {
        let a = setup()?;
        let b = setup()?;
        let mut src = SharedCas::initialize(a.path()).await?;
        let mut dst = SharedCas::initialize(b.path()).await?;
        let s = scope("a");
        let k = key(Namespace::Model, "m");
        let p = payload(b"weights");
        src.put(&s, &k, &p, 1, caps(), b"weights".as_slice(), |_| true)
            .await?;
        let plan = src.transfer_plan(&s, &k).await?;
        assert!(
            src.copy_to(&mut dst, &scope("other"), &plan, caps(), |_| true)
                .await
                .is_err()
        );
        let mut forged = plan.clone();
        forged.payload.bytes += 1;
        assert!(matches!(
            src.copy_to(&mut dst, &s, &forged, caps(), |_| true).await,
            Err(Error::Stale)
        ));
        src.copy_to(&mut dst, &s, &plan, caps(), |_| true).await?;
        assert!(
            src.copy_to(&mut dst, &s, &plan, caps(), |_| true)
                .await?
                .already_registered
        );
        assert_eq!(src.reference(&s, &k).await?.payload, p);
        assert_eq!(dst.reference(&s, &k).await?.payload, p);
        src.retire(&s, &k, &p, 2, true).await?;
        assert!(
            src.copy_to(&mut dst, &s, &plan, caps(), |_| true)
                .await
                .is_err()
        );
        Ok(())
    }
    #[tokio::test]
    async fn legacy_migration_preserves_exact_records_and_is_restartable() -> Test {
        use ai_model_store::catalog::Change;
        let old = setup()?;
        let new = setup()?;
        let file = model(old.path())?;
        let src = Store::open(old.path())?;
        let m = src.import(&file, None, None, limits(), |_| true)?;
        src.tag("legacy", &m.manifest_sha256)?;
        src.change_reference(
            &src.reference_summary()?.head,
            Change::Pin {
                key: "p".into(),
                manifest: m.manifest_sha256.clone(),
            },
        )?;
        let plan = src.shared_migration_plan()?;
        let semantic = src.semantic_migration_preview(&plan)?;
        assert_eq!(semantic.pins.get("p"), Some(&m.manifest_sha256));
        assert!(semantic.tags.contains_key("legacy"));
        assert_eq!(plan.items.len(), 4);
        assert!(plan.source_retained && !plan.cutover_authorized);
        let mut dst = SharedCas::initialize(new.path()).await?;
        let s = scope("legacy-owner");
        assert!(matches!(
            src.migrate_shared(&mut dst, &s, &plan, 10, caps(), false, |_, _| true)
                .await,
            Err(Error::State)
        ));
        assert!(matches!(
            src.migrate_shared(&mut dst, &s, &plan, 10, caps(), true, |i, _| i < 1)
                .await,
            Err(Error::Cancelled)
        ));
        dst.close().await?;
        let mut dst = SharedCas::open(new.path()).await?;
        let report = src
            .migrate_shared(&mut dst, &s, &plan, 10, caps(), true, |_, _| true)
            .await?;
        assert_eq!(report.copied, 3);
        assert_eq!(report.already_registered, 1);
        let mut archived = Vec::new();
        dst.read_verified(&s, &report.plan_artifact)
            .await?
            .read_to_end(&mut archived)?;
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&archived)?,
            serde_json::to_value(&plan)?
        );
        let mut bytes = Vec::new();
        dst.read_verified(
            &s,
            &key(
                Namespace::Artifact,
                &format!("manifest-{}", m.manifest_sha256),
            ),
        )
        .await?
        .read_to_end(&mut bytes)?;
        assert_eq!(sha(&bytes), m.manifest_sha256);
        assert_eq!(src.resolve_tag("legacy")?, m.manifest_sha256);
        assert_eq!(
            src.migrate_shared(&mut dst, &s, &plan, 10, caps(), true, |_, _| true)
                .await?
                .already_registered,
            4
        );
        Ok(())
    }

    #[tokio::test]
    async fn migration_semantics_archive_is_explicit_complete_and_restartable() -> Test {
        use ai_model_store::catalog::Change;
        let old = setup()?;
        let new = setup()?;
        let file = model(old.path())?;
        let src = Store::open(old.path())?;
        let m = src.import(&file, None, None, limits(), |_| true)?;
        src.tag("legacy", &m.manifest_sha256)?;
        src.change_reference(
            &src.reference_summary()?.head,
            Change::Pin {
                key: "p".into(),
                manifest: m.manifest_sha256.clone(),
            },
        )?;
        src.change_reference(
            &src.reference_summary()?.head,
            Change::Hold {
                key: "h".into(),
                manifest: m.manifest_sha256.clone(),
            },
        )?;
        let plan = src.shared_migration_plan()?;
        let s = scope("a");
        let mut dst = SharedCas::initialize(new.path()).await?;
        assert!(matches!(
            src.archive_shared_semantics(&mut dst, &s, &plan, 10, caps(), false, |_, _| true)
                .await,
            Err(Error::State)
        ));
        assert!(
            src.archive_shared_semantics(&mut dst, &s, &plan, 10, caps(), true, |_, _| true)
                .await
                .is_err()
        );
        src.migrate_shared(&mut dst, &s, &plan, 10, caps(), true, |_, _| true)
            .await?;
        assert!(matches!(
            src.verify_shared_migration(&mut dst, &s, &plan, 10, |_, _| true)
                .await,
            Err(Error::Missing)
        ));
        let report = src
            .archive_shared_semantics(&mut dst, &s, &plan, 10, caps(), true, |_, _| true)
            .await?;
        assert_eq!(report.checked_references, plan.items.len() + 2);
        assert!(report.source_retained && !report.cutover_authorized);
        let mut bytes = Vec::new();
        dst.read_verified(&s, &report.semantic_artifact)
            .await?
            .read_to_end(&mut bytes)?;
        let record: serde_json::Value = serde_json::from_slice(&bytes)?;
        assert_eq!(record[4]["pins"]["p"], m.manifest_sha256.as_str());
        assert_eq!(record[4]["holds"]["h"], m.manifest_sha256.as_str());
        assert_eq!(
            record[4]["tags"]["legacy"][0]["manifest"],
            m.manifest_sha256.as_str()
        );
        dst.close().await?;
        let mut dst = SharedCas::open(new.path()).await?;
        assert_eq!(
            src.verify_shared_migration(&mut dst, &s, &plan, 10, |_, _| true)
                .await?,
            report
        );
        assert_eq!(
            src.archive_shared_semantics(&mut dst, &s, &plan, 10, caps(), true, |_, _| true)
                .await?,
            report
        );
        assert_eq!(src.resolve_tag("legacy")?, m.manifest_sha256);
        Ok(())
    }
    #[tokio::test]
    async fn migration_verification_rejects_wrong_scope_time_drift_and_retirement() -> Test {
        let old = setup()?;
        let new = setup()?;
        let file = model(old.path())?;
        let src = Store::open(old.path())?;
        let m = src.import(&file, None, None, limits(), |_| true)?;
        let plan = src.shared_migration_plan()?;
        let s = scope("a");
        let mut dst = SharedCas::initialize(new.path()).await?;
        src.migrate_shared(&mut dst, &s, &plan, 10, caps(), true, |_, _| true)
            .await?;
        let report = src
            .archive_shared_semantics(&mut dst, &s, &plan, 10, caps(), true, |_, _| true)
            .await?;
        assert!(matches!(
            src.verify_shared_migration(&mut dst, &scope("b"), &plan, 10, |_, _| true)
                .await,
            Err(Error::Missing)
        ));
        assert!(matches!(
            src.verify_shared_migration(&mut dst, &s, &plan, 11, |_, _| true)
                .await,
            Err(Error::Stale)
        ));
        let mut altered = plan.clone();
        altered.omitted_staging_bytes += 1;
        assert!(matches!(
            src.verify_shared_migration(&mut dst, &s, &altered, 10, |_, _| true)
                .await,
            Err(Error::Stale)
        ));
        dst.retire(
            &s,
            &report.semantic_artifact,
            &report.semantic_payload,
            11,
            true,
        )
        .await?;
        assert!(matches!(
            src.verify_shared_migration(&mut dst, &s, &plan, 10, |_, _| true)
                .await,
            Err(Error::Stale)
        ));
        assert!(
            src.archive_shared_semantics(&mut dst, &s, &plan, 10, caps(), true, |_, _| true)
                .await
                .is_err()
        );
        src.tag("later", &m.manifest_sha256)?;
        assert!(matches!(
            src.verify_shared_migration(&mut dst, &s, &plan, 10, |_, _| true)
                .await,
            Err(Error::Stale)
        ));
        Ok(())
    }
    #[tokio::test]
    async fn migration_verification_checks_bytes_and_cancels_without_archive() -> Test {
        let old = setup()?;
        let new = setup()?;
        let file = model(old.path())?;
        let src = Store::open(old.path())?;
        src.import(&file, None, None, limits(), |_| true)?;
        let plan = src.shared_migration_plan()?;
        let s = scope("a");
        let mut dst = SharedCas::initialize(new.path()).await?;
        src.migrate_shared(&mut dst, &s, &plan, 10, caps(), true, |_, _| true)
            .await?;
        assert!(matches!(
            src.archive_shared_semantics(&mut dst, &s, &plan, 10, caps(), true, |_, n| n == 0)
                .await,
            Err(Error::Cancelled)
        ));
        assert!(matches!(
            src.verify_shared_migration(&mut dst, &s, &plan, 10, |_, _| true)
                .await,
            Err(Error::Missing)
        ));
        let report = src
            .archive_shared_semantics(&mut dst, &s, &plan, 10, caps(), true, |_, _| true)
            .await?;
        let hash = &report.semantic_payload.sha256;
        let path = new.path().join("blobs").join(&hash[..2]).join(hash);
        let mut bytes = fs::read(&path)?;
        bytes[0] ^= 1;
        fs::write(&path, bytes)?;
        assert!(matches!(
            src.verify_shared_migration(&mut dst, &s, &plan, 10, |_, _| true)
                .await,
            Err(Error::Integrity)
        ));
        Ok(())
    }

    #[tokio::test]
    async fn semantic_catalog_activation_preserves_history_and_protects_all_copy_members() -> Test {
        use ai_model_store::catalog::Change;
        let old = setup()?;
        let new = setup()?;
        let f = model(old.path())?;
        let src = Store::open(old.path())?;
        let a = src.import(&f, Some("a"), None, limits(), |_| true)?;
        let b = src.import(&f, Some("b"), None, limits(), |_| true)?;
        src.tag("main", &a.manifest_sha256)?;
        src.change_reference(
            &src.reference_summary()?.head,
            Change::SetTag {
                tag: "main".into(),
                expected: Some(a.manifest_sha256.clone()),
                manifest: b.manifest_sha256.clone(),
            },
        )?;
        src.change_reference(
            &src.reference_summary()?.head,
            Change::Pin {
                key: "p".into(),
                manifest: a.manifest_sha256.clone(),
            },
        )?;
        src.change_reference(
            &src.reference_summary()?.head,
            Change::Hold {
                key: "snapshot".into(),
                manifest: b.manifest_sha256.clone(),
            },
        )?;
        let plan = src.shared_migration_plan()?;
        let s = scope("a");
        let mut dst = SharedCas::initialize(new.path()).await?;
        assert!(
            src.preview_catalog_activation(&mut dst, &s, &plan, 10, 20, |_, _| true)
                .await
                .is_err()
        );
        src.migrate_shared(&mut dst, &s, &plan, 10, caps(), true, |_, _| true)
            .await?;
        src.archive_shared_semantics(&mut dst, &s, &plan, 10, caps(), true, |_, _| true)
            .await?;
        let p = src
            .preview_catalog_activation(&mut dst, &s, &plan, 10, 20, |_, _| true)
            .await?;
        assert!(matches!(
            src.activate_shared_catalog(&mut dst, &s, &plan, &p, false, |_, _| true)
                .await,
            Err(Error::State)
        ));
        let v = src
            .activate_shared_catalog(&mut dst, &s, &plan, &p, true, |_, _| true)
            .await?;
        assert_eq!(v.snapshot, src.reference_snapshot()?);
        assert_eq!(p.protected_references, plan.items.len() + 2);
        let resolved = dst.resolve_shared_tag(&s, &v.revision, "main").await?;
        assert_eq!(resolved.key.id, b.manifest_sha256);
        for i in &plan.items {
            assert!(matches!(
                dst.retire(&s, &i.key, &i.payload, 21, true).await,
                Err(Error::Busy)
            ));
        }
        assert!(dst.shared_catalog(&scope("wrong")).await.is_err());
        dst.close().await?;
        let mut dst = SharedCas::open(new.path()).await?;
        assert_eq!(dst.shared_catalog(&s).await?, v);
        let page = dst.shared_catalog_events(&s, &v.revision, 0, 2).await?;
        assert_eq!(page.events.len(), 2);
        assert_eq!(page.next, Some(2));
        let next = dst.shared_catalog_events(&s, &v.revision, 2, 2).await?;
        assert_eq!(next.events.len(), 1);
        assert!(next.next.is_none());
        Ok(())
    }
    #[tokio::test]
    async fn semantic_catalog_changes_cas_rollback_and_terminal_pin_identity() -> Test {
        use ai_model_store::catalog::Change;
        let old = setup()?;
        let new = setup()?;
        let f = model(old.path())?;
        let src = Store::open(old.path())?;
        let a = src.import(&f, Some("a"), None, limits(), |_| true)?;
        let b = src.import(&f, Some("b"), None, limits(), |_| true)?;
        src.tag("main", &a.manifest_sha256)?;
        src.change_reference(
            &src.reference_summary()?.head,
            Change::Pin {
                key: "released".into(),
                manifest: a.manifest_sha256.clone(),
            },
        )?;
        src.change_reference(
            &src.reference_summary()?.head,
            Change::Unpin {
                key: "released".into(),
                expected: a.manifest_sha256.clone(),
            },
        )?;
        let plan = src.shared_migration_plan()?;
        let s = scope("a");
        let mut dst = SharedCas::initialize(new.path()).await?;
        src.migrate_shared(&mut dst, &s, &plan, 10, caps(), true, |_, _| true)
            .await?;
        src.archive_shared_semantics(&mut dst, &s, &plan, 10, caps(), true, |_, _| true)
            .await?;
        let p = src
            .preview_catalog_activation(&mut dst, &s, &plan, 10, 20, |_, _| true)
            .await?;
        let v = src
            .activate_shared_catalog(&mut dst, &s, &plan, &p, true, |_, _| true)
            .await?;
        assert!(matches!(
            dst.change_shared_catalog(
                &s,
                &v.revision,
                Change::Pin {
                    key: "released".into(),
                    manifest: a.manifest_sha256.clone()
                },
                21,
                true
            )
            .await,
            Err(Error::Exists)
        ));
        let change = Change::SetTag {
            tag: "main".into(),
            expected: Some(a.manifest_sha256.clone()),
            manifest: b.manifest_sha256.clone(),
        };
        assert!(matches!(
            dst.change_shared_catalog(&s, &v.revision, change.clone(), 21, false)
                .await,
            Err(Error::State)
        ));
        let updated = dst
            .change_shared_catalog(&s, &v.revision, change, 21, true)
            .await?;
        assert!(matches!(
            dst.resolve_shared_tag(&s, &v.revision, "main").await,
            Err(Error::Stale)
        ));
        let rolled = dst
            .change_shared_catalog(
                &s,
                &updated.revision,
                Change::Rollback {
                    tag: "main".into(),
                    expected: b.manifest_sha256.clone(),
                    to_generation: 0,
                },
                22,
                true,
            )
            .await?;
        assert_eq!(
            dst.resolve_shared_tag(&s, &rolled.revision, "main")
                .await?
                .key
                .id,
            a.manifest_sha256
        );
        let pin = dst
            .change_shared_catalog(
                &s,
                &rolled.revision,
                Change::Pin {
                    key: "fresh".into(),
                    manifest: b.manifest_sha256.clone(),
                },
                23,
                true,
            )
            .await?;
        assert_eq!(pin.snapshot.pins.get("fresh"), Some(&b.manifest_sha256));
        let unpin = dst
            .change_shared_catalog(
                &s,
                &pin.revision,
                Change::Unpin {
                    key: "fresh".into(),
                    expected: b.manifest_sha256.clone(),
                },
                24,
                true,
            )
            .await?;
        assert!(!unpin.snapshot.pins.contains_key("fresh"));
        assert!(unpin.snapshot.retained.contains(&b.manifest_sha256));
        assert_eq!(
            src.activate_shared_catalog(&mut dst, &s, &plan, &p, true, |_, _| true)
                .await?,
            unpin
        );
        assert_eq!(src.resolve_tag("main")?, a.manifest_sha256);
        dst.close().await?;
        let mut dst = SharedCas::open(new.path()).await?;
        assert_eq!(dst.shared_catalog(&s).await?, unpin);
        Ok(())
    }
    #[tokio::test]
    async fn semantic_catalog_cutover_preview_detects_divergence_and_source_drift() -> Test {
        use ai_model_store::catalog::Change;
        let old = setup()?;
        let new = setup()?;
        let f = model(old.path())?;
        let src = Store::open(old.path())?;
        let m = src.import(&f, None, None, limits(), |_| true)?;
        src.tag("main", &m.manifest_sha256)?;
        let plan = src.shared_migration_plan()?;
        let s = scope("a");
        let mut dst = SharedCas::initialize(new.path()).await?;
        src.migrate_shared(&mut dst, &s, &plan, 10, caps(), true, |_, _| true)
            .await?;
        src.archive_shared_semantics(&mut dst, &s, &plan, 10, caps(), true, |_, _| true)
            .await?;
        let p = src
            .preview_catalog_activation(&mut dst, &s, &plan, 10, 20, |_, _| true)
            .await?;
        let v = src
            .activate_shared_catalog(&mut dst, &s, &plan, &p, true, |_, _| true)
            .await?;
        let cut = src
            .preview_catalog_cutover(&mut dst, &s, &plan, &v.revision, |_, _| true)
            .await?;
        assert!(cut.target_matches_source && cut.source_retained && !cut.cutover_authorized);
        let v = dst
            .change_shared_catalog(
                &s,
                &v.revision,
                Change::Hold {
                    key: "h".into(),
                    manifest: m.manifest_sha256.clone(),
                },
                21,
                true,
            )
            .await?;
        assert!(
            !src.preview_catalog_cutover(&mut dst, &s, &plan, &v.revision, |_, _| true)
                .await?
                .target_matches_source
        );
        assert!(matches!(
            src.preview_catalog_activation(&mut dst, &s, &plan, 10, 22, |_, _| true)
                .await,
            Err(Error::Exists)
        ));
        src.tag("later", &m.manifest_sha256)?;
        assert!(matches!(
            src.preview_catalog_cutover(&mut dst, &s, &plan, &v.revision, |_, _| true)
                .await,
            Err(Error::Stale)
        ));
        Ok(())
    }
    #[tokio::test]
    async fn semantic_catalog_scope_conflict_cancel_and_corruption_fail_closed() -> Test {
        use ai_model_store::catalog::Change;
        let old = setup()?;
        let new = setup()?;
        let f = model(old.path())?;
        let src = Store::open(old.path())?;
        let m = src.import(&f, None, None, limits(), |_| true)?;
        src.tag("main", &m.manifest_sha256)?;
        let plan = src.shared_migration_plan()?;
        let s = scope("a");
        let other = scope("b");
        let mut dst = SharedCas::initialize(new.path()).await?;
        src.migrate_shared(&mut dst, &s, &plan, 10, caps(), true, |_, _| true)
            .await?;
        src.archive_shared_semantics(&mut dst, &s, &plan, 10, caps(), true, |_, _| true)
            .await?;
        let p = src
            .preview_catalog_activation(&mut dst, &s, &plan, 10, 20, |_, _| true)
            .await?;
        assert!(
            src.activate_shared_catalog(&mut dst, &other, &plan, &p, true, |_, _| true)
                .await
                .is_err()
        );
        assert!(matches!(
            src.activate_shared_catalog(&mut dst, &s, &plan, &p, true, |_, _| false)
                .await,
            Err(Error::Cancelled)
        ));
        assert!(matches!(dst.shared_catalog(&s).await, Err(Error::Missing)));
        let v = src
            .activate_shared_catalog(&mut dst, &s, &plan, &p, true, |_, _| true)
            .await?;
        let mut invalid = v.revision.clone();
        invalid.scope_sha256 = sha(b"wrong");
        assert!(matches!(
            dst.change_shared_catalog(
                &s,
                &invalid,
                Change::Pin {
                    key: "p".into(),
                    manifest: m.manifest_sha256.clone()
                },
                21,
                true
            )
            .await,
            Err(Error::Stale)
        ));
        let hash = &m.manifest.blob_sha256;
        let path = new.path().join("blobs").join(&hash[..2]).join(hash);
        let mut bytes = fs::read(&path)?;
        bytes[0] ^= 1;
        fs::write(&path, bytes)?;
        assert!(matches!(
            dst.resolve_shared_tag(&s, &v.revision, "main").await,
            Err(Error::Integrity)
        ));
        assert!(matches!(
            dst.change_shared_catalog(
                &s,
                &v.revision,
                Change::Pin {
                    key: "p".into(),
                    manifest: m.manifest_sha256.clone()
                },
                21,
                true
            )
            .await,
            Err(Error::Integrity)
        ));
        assert_eq!(dst.shared_catalog(&s).await?, v);
        Ok(())
    }
    #[tokio::test]
    async fn semantic_catalog_rejects_nonmember_and_retains_archives_against_gc() -> Test {
        use ai_model_store::{catalog::Change, shared::GRACE_MS};
        let old = setup()?;
        let new = setup()?;
        let f = model(old.path())?;
        let src = Store::open(old.path())?;
        let m = src.import(&f, None, None, limits(), |_| true)?;
        let plan = src.shared_migration_plan()?;
        let s = scope("a");
        let mut dst = SharedCas::initialize(new.path()).await?;
        src.migrate_shared(&mut dst, &s, &plan, 10, caps(), true, |_, _| true)
            .await?;
        let report = src
            .archive_shared_semantics(&mut dst, &s, &plan, 10, caps(), true, |_, _| true)
            .await?;
        let p = src
            .preview_catalog_activation(&mut dst, &s, &plan, 10, 20, |_, _| true)
            .await?;
        let v = src
            .activate_shared_catalog(&mut dst, &s, &plan, &p, true, |_, _| true)
            .await?;
        assert!(matches!(
            dst.retire(
                &s,
                &report.semantic_artifact,
                &report.semantic_payload,
                21,
                true
            )
            .await,
            Err(Error::Busy)
        ));
        assert!(
            dst.change_shared_catalog(
                &s,
                &v.revision,
                Change::Pin {
                    key: "bad".into(),
                    manifest: sha(b"unknown")
                },
                21,
                true
            )
            .await
            .is_err()
        );
        let v = dst
            .change_shared_catalog(
                &s,
                &v.revision,
                Change::Pin {
                    key: "good".into(),
                    manifest: m.manifest_sha256,
                },
                22,
                true,
            )
            .await?;
        assert!(v.snapshot.pins.contains_key("good"));
        dst.cleanup_mark(23).await?;
        assert!(dst.cleanup_mark(23 + GRACE_MS).await?.eligible.is_empty());
        Ok(())
    }
    #[tokio::test]
    async fn semantic_catalog_v4_upgrade_never_infers_activation() -> Test {
        use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
        let d = setup()?;
        fs::create_dir(d.path().join("blobs"))?;
        fs::create_dir(d.path().join("staging"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for n in ["blobs", "staging"] {
                fs::set_permissions(d.path().join(n), fs::Permissions::from_mode(0o700))?;
            }
        }
        let mut conn = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(d.path().join("index.sqlite"))
                .create_if_missing(true)
                .foreign_keys(true),
        )
        .await?;
        for sql in [
            include_str!("../../persistence/labs/f03/shared_cas.sql"),
            include_str!("../../persistence/labs/f03/shared_cas_v2.sql"),
            include_str!("../../persistence/labs/f03/shared_cas_v3.sql"),
            include_str!("../../persistence/labs/f03/shared_cas_v4.sql"),
        ] {
            sqlx::raw_sql(sql).execute(&mut conn).await?;
        }
        conn.close().await?;
        assert!(matches!(
            SharedCas::open(d.path()).await,
            Err(Error::Schema)
        ));
        let mut cas = SharedCas::upgrade_v4(d.path()).await?;
        assert!(matches!(
            cas.shared_catalog(&scope("a")).await,
            Err(Error::Missing)
        ));
        cas.close().await?;
        SharedCas::open(d.path()).await?.close().await?;
        Ok(())
    }

    fn native_manifest(b: &[u8]) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let old = setup()?;
        let f = model(old.path())?;
        let src = Store::open(old.path())?;
        let mut m = src.import(&f, None, None, limits(), |_| true)?.manifest;
        m.blob_sha256 = sha(b);
        m.bytes = b.len() as u64;
        Ok(serde_json::to_vec(&m)?)
    }
    #[tokio::test]
    async fn catalog_admission_native_batch_and_membership_revision_survive_reopen() -> Test {
        use ai_model_store::catalog::Change;
        let d = setup()?;
        let s = scope("a");
        let mut cas = SharedCas::initialize(d.path()).await?;
        let empty = cas.create_shared_catalog(&s, 1, true).await?;
        assert!(empty.activation.native);
        assert_eq!(empty.model_count, 0);
        let a = cas
            .stage_catalog_model(
                &s,
                &empty.revision,
                &native_manifest(b"a")?,
                b"a".as_slice(),
                2,
                caps(),
                true,
                |_, _| true,
            )
            .await?;
        let b = cas
            .stage_catalog_model(
                &s,
                &empty.revision,
                &native_manifest(b"b")?,
                b"b".as_slice(),
                3,
                caps(),
                true,
                |_, _| true,
            )
            .await?;
        let plan = cas
            .preview_catalog_admission(
                &s,
                &empty.revision,
                &[b.manifest_id.clone(), a.manifest_id.clone()],
                4,
            )
            .await?;
        assert!(matches!(
            cas.admit_catalog_models(&s, &plan, false).await,
            Err(Error::State)
        ));
        let v = cas.admit_catalog_models(&s, &plan, true).await?;
        assert_eq!((v.model_count, v.protected_references), (2, 4));
        assert_eq!(v.revision.head, empty.revision.head);
        assert!(v.revision.membership_sha256.is_some());
        assert!(matches!(
            cas.admit_catalog_models(&s, &plan, true).await,
            Err(Error::Stale)
        ));
        let page = cas.shared_catalog_models(&s, &v.revision, None, 1).await?;
        assert_eq!(page.models.len(), 1);
        assert!(page.next.is_some());
        let second = cas
            .shared_catalog_models(&s, &v.revision, page.next.as_deref(), 1)
            .await?;
        assert_eq!(second.models.len(), 1);
        assert!(second.next.is_none());
        let v = cas
            .change_shared_catalog(
                &s,
                &v.revision,
                Change::SetTag {
                    tag: "main".into(),
                    expected: None,
                    manifest: a.manifest_id.clone(),
                },
                5,
                true,
            )
            .await?;
        assert_eq!(
            cas.resolve_shared_tag(&s, &v.revision, "main")
                .await?
                .key
                .id,
            a.manifest_id
        );
        assert!(matches!(
            cas.retire(
                &s,
                &key(Namespace::Model, &a.manifest_id),
                &a.weights,
                6,
                true
            )
            .await,
            Err(Error::Busy)
        ));
        cas.close().await?;
        let mut cas = SharedCas::open(d.path()).await?;
        assert_eq!(cas.create_shared_catalog(&s, 1, true).await?, v);
        assert!(matches!(
            cas.create_shared_catalog(&s, 2, true).await,
            Err(Error::Exists)
        ));
        Ok(())
    }
    #[tokio::test]
    async fn catalog_admission_cancelled_staging_retry_and_stale_plan() -> Test {
        let d = setup()?;
        let s = scope("a");
        let mut cas = SharedCas::initialize(d.path()).await?;
        let v = cas.create_shared_catalog(&s, 1, true).await?;
        let raw = native_manifest(b"data")?;
        assert!(matches!(
            cas.stage_catalog_model(
                &s,
                &v.revision,
                &raw,
                b"data".as_slice(),
                2,
                caps(),
                true,
                |i, _| i == 0
            )
            .await,
            Err(Error::Cancelled)
        ));
        assert_eq!(cas.shared_catalog(&s).await?.model_count, 0);
        let p = cas
            .stage_catalog_model(
                &s,
                &v.revision,
                &raw,
                b"data".as_slice(),
                3,
                caps(),
                true,
                |_, _| true,
            )
            .await?;
        assert_eq!((p.weights_created_ms, p.manifest_created_ms), (2, 3));
        let plan = cas
            .preview_catalog_admission(&s, &v.revision, &[p.manifest_id.clone()], 4)
            .await?;
        let mut forged = plan.clone();
        forged.plan_sha256 = sha(b"wrong");
        assert!(matches!(
            cas.admit_catalog_models(&s, &forged, true).await,
            Err(Error::Stale)
        ));
        assert!(
            cas.preview_catalog_admission(
                &scope("wrong"),
                &v.revision,
                &[p.manifest_id.clone()],
                4
            )
            .await
            .is_err()
        );
        let hash = &p.weights.sha256;
        let path = d.path().join("blobs").join(&hash[..2]).join(hash);
        fs::write(&path, b"bad!")?;
        assert!(matches!(
            cas.admit_catalog_models(&s, &plan, true).await,
            Err(Error::Integrity)
        ));
        assert_eq!(cas.shared_catalog(&s).await?.model_count, 0);
        Ok(())
    }
    #[tokio::test]
    async fn catalog_admission_between_events_preserves_replay_boundary() -> Test {
        use ai_model_store::catalog::Change;
        let d = setup()?;
        let s = scope("a");
        let mut cas = SharedCas::initialize(d.path()).await?;
        let v = cas.create_shared_catalog(&s, 1, true).await?;
        let a = cas
            .stage_catalog_model(
                &s,
                &v.revision,
                &native_manifest(b"a")?,
                b"a".as_slice(),
                2,
                caps(),
                true,
                |_, _| true,
            )
            .await?;
        let p = cas
            .preview_catalog_admission(&s, &v.revision, &[a.manifest_id.clone()], 3)
            .await?;
        let v = cas.admit_catalog_models(&s, &p, true).await?;
        let v = cas
            .change_shared_catalog(
                &s,
                &v.revision,
                Change::SetTag {
                    tag: "main".into(),
                    expected: None,
                    manifest: a.manifest_id.clone(),
                },
                4,
                true,
            )
            .await?;
        let b = cas
            .stage_catalog_model(
                &s,
                &v.revision,
                &native_manifest(b"b")?,
                b"b".as_slice(),
                5,
                caps(),
                true,
                |_, _| true,
            )
            .await?;
        let p = cas
            .preview_catalog_admission(&s, &v.revision, &[b.manifest_id.clone()], 6)
            .await?;
        let v = cas.admit_catalog_models(&s, &p, true).await?;
        let change = Change::SetTag {
            tag: "main".into(),
            expected: Some(a.manifest_id),
            manifest: b.manifest_id,
        };
        assert!(matches!(
            cas.change_shared_catalog(&s, &v.revision, change.clone(), 5, true)
                .await,
            Err(Error::Stale)
        ));
        let v = cas
            .change_shared_catalog(&s, &v.revision, change, 7, true)
            .await?;
        cas.close().await?;
        let mut cas = SharedCas::open(d.path()).await?;
        assert_eq!(cas.shared_catalog(&s).await?, v);
        Ok(())
    }
    #[tokio::test]
    async fn catalog_admission_merge_reports_collisions_and_never_overwrites_metadata() -> Test {
        use ai_model_store::{catalog::Change, shared::CollisionKind};
        let a = setup()?;
        let b = setup()?;
        let s = scope("a");
        let mut src = SharedCas::initialize(a.path()).await?;
        let mut dst = SharedCas::initialize(b.path()).await?;
        let av = src.create_shared_catalog(&s, 1, true).await?;
        let bv = dst.create_shared_catalog(&s, 1, true).await?;
        let x = src
            .stage_catalog_model(
                &s,
                &av.revision,
                &native_manifest(b"x")?,
                b"x".as_slice(),
                2,
                caps(),
                true,
                |_, _| true,
            )
            .await?;
        let y = dst
            .stage_catalog_model(
                &s,
                &bv.revision,
                &native_manifest(b"y")?,
                b"y".as_slice(),
                2,
                caps(),
                true,
                |_, _| true,
            )
            .await?;
        let p = src
            .preview_catalog_admission(&s, &av.revision, &[x.manifest_id.clone()], 3)
            .await?;
        let av = src.admit_catalog_models(&s, &p, true).await?;
        let p = dst
            .preview_catalog_admission(&s, &bv.revision, &[y.manifest_id.clone()], 3)
            .await?;
        let bv = dst.admit_catalog_models(&s, &p, true).await?;
        let av = src
            .change_shared_catalog(
                &s,
                &av.revision,
                Change::SetTag {
                    tag: "main".into(),
                    expected: None,
                    manifest: x.manifest_id.clone(),
                },
                4,
                true,
            )
            .await?;
        let bv = dst
            .change_shared_catalog(
                &s,
                &bv.revision,
                Change::SetTag {
                    tag: "main".into(),
                    expected: None,
                    manifest: y.manifest_id.clone(),
                },
                4,
                true,
            )
            .await?;
        let p = src
            .preview_catalog_merge(
                &mut dst,
                &s,
                &av.revision,
                &bv.revision,
                &[x.manifest_id.clone()],
                5,
            )
            .await?;
        assert_eq!(p.collisions.len(), 1);
        assert_eq!(p.collisions[0].kind, CollisionKind::Tag);
        assert!(matches!(
            src.merge_catalog_models(&mut dst, &s, &p, caps(), false, |_, _| true)
                .await,
            Err(Error::State)
        ));
        assert!(matches!(
            src.merge_catalog_models(&mut dst, &s, &p, caps(), true, |i, _| i == 0)
                .await,
            Err(Error::Cancelled)
        ));
        assert_eq!(dst.shared_catalog(&s).await?, bv);
        assert_eq!(
            src.preview_catalog_merge(
                &mut dst,
                &s,
                &av.revision,
                &bv.revision,
                &[x.manifest_id.clone()],
                5
            )
            .await?,
            p
        );
        let merged = src
            .merge_catalog_models(&mut dst, &s, &p, caps(), true, |_, _| true)
            .await?;
        assert_eq!(merged.model_count, 2);
        assert_eq!(merged.snapshot, bv.snapshot);
        assert_eq!(src.shared_catalog(&s).await?, av);
        let p = src
            .preview_catalog_merge(
                &mut dst,
                &s,
                &av.revision,
                &merged.revision,
                &[x.manifest_id.clone()],
                6,
            )
            .await?;
        assert_eq!(p.already_member, vec![x.manifest_id]);
        assert!(!p.metadata_imported && !p.cutover_authorized);
        assert_eq!(
            src.merge_catalog_models(&mut dst, &s, &p, caps(), true, |_, _| true)
                .await?,
            merged
        );
        Ok(())
    }
    #[tokio::test]
    async fn catalog_admission_adds_models_to_migrated_catalog() -> Test {
        let old = setup()?;
        let new = setup()?;
        let f = model(old.path())?;
        let src = Store::open(old.path())?;
        let _m = src.import(&f, None, None, limits(), |_| true)?;
        let plan = src.shared_migration_plan()?;
        let s = scope("a");
        let mut dst = SharedCas::initialize(new.path()).await?;
        src.migrate_shared(&mut dst, &s, &plan, 10, caps(), true, |_, _| true)
            .await?;
        src.archive_shared_semantics(&mut dst, &s, &plan, 10, caps(), true, |_, _| true)
            .await?;
        let p = src
            .preview_catalog_activation(&mut dst, &s, &plan, 10, 20, |_, _| true)
            .await?;
        let v = src
            .activate_shared_catalog(&mut dst, &s, &plan, &p, true, |_, _| true)
            .await?;
        let pair = dst
            .stage_catalog_model(
                &s,
                &v.revision,
                &native_manifest(b"new")?,
                b"new".as_slice(),
                21,
                caps(),
                true,
                |_, _| true,
            )
            .await?;
        let a = dst
            .preview_catalog_admission(&s, &v.revision, &[pair.manifest_id], 22)
            .await?;
        let v = dst.admit_catalog_models(&s, &a, true).await?;
        assert_eq!(v.model_count, 2);
        let cut = src
            .preview_catalog_cutover(&mut dst, &s, &plan, &v.revision, |_, _| true)
            .await?;
        assert!(!cut.target_matches_source && !cut.cutover_authorized);
        Ok(())
    }
    #[tokio::test]
    async fn catalog_admission_v5_upgrade_preserves_empty_state() -> Test {
        use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
        let d = setup()?;
        fs::create_dir(d.path().join("blobs"))?;
        fs::create_dir(d.path().join("staging"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for n in ["blobs", "staging"] {
                fs::set_permissions(d.path().join(n), fs::Permissions::from_mode(0o700))?;
            }
        }
        let mut conn = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(d.path().join("index.sqlite"))
                .create_if_missing(true)
                .foreign_keys(true),
        )
        .await?;
        for sql in [
            include_str!("../../persistence/labs/f03/shared_cas.sql"),
            include_str!("../../persistence/labs/f03/shared_cas_v2.sql"),
            include_str!("../../persistence/labs/f03/shared_cas_v3.sql"),
            include_str!("../../persistence/labs/f03/shared_cas_v4.sql"),
            include_str!("../../persistence/labs/f03/shared_cas_v5.sql"),
        ] {
            sqlx::raw_sql(sql).execute(&mut conn).await?;
        }
        conn.close().await?;
        assert!(matches!(
            SharedCas::open(d.path()).await,
            Err(Error::Schema)
        ));
        let mut cas = SharedCas::upgrade_v5(d.path()).await?;
        assert_eq!(
            cas.create_shared_catalog(&scope("a"), 1, true)
                .await?
                .model_count,
            0
        );
        Ok(())
    }

    async fn routed_catalog(
        cas: &mut SharedCas,
        s: &Scope,
        b: &[u8],
    ) -> Result<
        (
            ai_model_store::shared::SharedCatalogView,
            ai_model_store::shared::ModelPair,
        ),
        Box<dyn std::error::Error>,
    > {
        let v = cas.create_shared_catalog(s, 1, true).await?;
        let p = cas
            .stage_catalog_model(
                s,
                &v.revision,
                &native_manifest(b)?,
                b,
                2,
                caps(),
                true,
                |_, _| true,
            )
            .await?;
        let a = cas
            .preview_catalog_admission(s, &v.revision, &[p.manifest_id.clone()], 3)
            .await?;
        Ok((cas.admit_catalog_models(s, &a, true).await?, p))
    }
    #[tokio::test]
    async fn catalog_reconciliation_explicit_adopt_rename_and_archive() -> Test {
        use ai_model_store::{
            catalog::Change,
            shared::{MetadataAction, MetadataChoice, MetadataKind},
        };
        let a = setup()?;
        let b = setup()?;
        let s = scope("a");
        let mut src = SharedCas::initialize(a.path()).await?;
        let mut dst = SharedCas::initialize(b.path()).await?;
        let (av, x) = routed_catalog(&mut src, &s, b"x").await?;
        let (bv, y) = routed_catalog(&mut dst, &s, b"y").await?;
        let av = src
            .change_shared_catalog(
                &s,
                &av.revision,
                Change::SetTag {
                    tag: "main".into(),
                    expected: None,
                    manifest: x.manifest_id.clone(),
                },
                4,
                true,
            )
            .await?;
        let av = src
            .change_shared_catalog(
                &s,
                &av.revision,
                Change::Pin {
                    key: "p".into(),
                    manifest: x.manifest_id.clone(),
                },
                5,
                true,
            )
            .await?;
        let bv = dst
            .change_shared_catalog(
                &s,
                &bv.revision,
                Change::SetTag {
                    tag: "main".into(),
                    expected: None,
                    manifest: y.manifest_id.clone(),
                },
                4,
                true,
            )
            .await?;
        let bv = dst
            .change_shared_catalog(
                &s,
                &bv.revision,
                Change::Pin {
                    key: "p".into(),
                    manifest: y.manifest_id.clone(),
                },
                5,
                true,
            )
            .await?;
        let merge = src
            .preview_catalog_merge(
                &mut dst,
                &s,
                &av.revision,
                &bv.revision,
                &[x.manifest_id.clone()],
                6,
            )
            .await?;
        let bv = src
            .merge_catalog_models(&mut dst, &s, &merge, caps(), true, |_, _| true)
            .await?;
        let choices = [
            MetadataChoice {
                kind: MetadataKind::Tag,
                source_name: "main".into(),
                action: MetadataAction::AdoptSource,
            },
            MetadataChoice {
                kind: MetadataKind::Pin,
                source_name: "p".into(),
                action: MetadataAction::Rename("imported".into()),
            },
        ];
        let plan = src
            .preview_metadata_reconciliation(&mut dst, &s, &av.revision, &bv.revision, &choices, 7)
            .await?;
        assert!(matches!(
            src.reconcile_metadata(&mut dst, &s, &plan, false).await,
            Err(Error::State)
        ));
        let receipt = src.reconcile_metadata(&mut dst, &s, &plan, true).await?;
        assert_eq!(receipt.last_generation - receipt.first_generation, 1);
        assert_eq!(receipt.view.snapshot.pins.get("p"), Some(&y.manifest_id));
        assert_eq!(
            receipt.view.snapshot.pins.get("imported"),
            Some(&x.manifest_id)
        );
        assert_eq!(
            dst.resolve_shared_tag(&s, &receipt.view.revision, "main")
                .await?
                .key
                .id,
            x.manifest_id
        );
        assert!(!receipt.runtime_leases_transferred);
        assert_eq!(src.shared_catalog(&s).await?, av);
        dst.close().await?;
        let mut dst = SharedCas::open(b.path()).await?;
        assert_eq!(dst.metadata_receipt(&s, &plan.plan_sha256).await?, receipt);
        assert!(
            dst.metadata_receipt(&scope("wrong"), &plan.plan_sha256)
                .await
                .is_err()
        );
        Ok(())
    }
    #[tokio::test]
    async fn catalog_reconciliation_refuses_terminal_identity_and_stale_plan() -> Test {
        use ai_model_store::{
            catalog::Change,
            shared::{MetadataAction, MetadataChoice, MetadataKind},
        };
        let a = setup()?;
        let b = setup()?;
        let s = scope("a");
        let mut src = SharedCas::initialize(a.path()).await?;
        let mut dst = SharedCas::initialize(b.path()).await?;
        let (av, x) = routed_catalog(&mut src, &s, b"x").await?;
        let (bv, y) = routed_catalog(&mut dst, &s, b"y").await?;
        let av = src
            .change_shared_catalog(
                &s,
                &av.revision,
                Change::Pin {
                    key: "p".into(),
                    manifest: x.manifest_id.clone(),
                },
                4,
                true,
            )
            .await?;
        let bv = dst
            .change_shared_catalog(
                &s,
                &bv.revision,
                Change::Pin {
                    key: "p".into(),
                    manifest: y.manifest_id.clone(),
                },
                4,
                true,
            )
            .await?;
        let bv = dst
            .change_shared_catalog(
                &s,
                &bv.revision,
                Change::Unpin {
                    key: "p".into(),
                    expected: y.manifest_id,
                },
                5,
                true,
            )
            .await?;
        let adopt = [MetadataChoice {
            kind: MetadataKind::Pin,
            source_name: "p".into(),
            action: MetadataAction::AdoptSource,
        }];
        assert!(matches!(
            src.preview_metadata_reconciliation(
                &mut dst,
                &s,
                &av.revision,
                &bv.revision,
                &adopt,
                6
            )
            .await,
            Err(Error::Exists)
        ));
        let rename = [MetadataChoice {
            kind: MetadataKind::Pin,
            source_name: "p".into(),
            action: MetadataAction::Rename("new".into()),
        }];
        assert!(matches!(
            src.preview_metadata_reconciliation(
                &mut dst,
                &s,
                &av.revision,
                &bv.revision,
                &rename,
                6
            )
            .await,
            Err(Error::Missing)
        ));
        let merge = src
            .preview_catalog_merge(
                &mut dst,
                &s,
                &av.revision,
                &bv.revision,
                &[x.manifest_id],
                6,
            )
            .await?;
        let bv = src
            .merge_catalog_models(&mut dst, &s, &merge, caps(), true, |_, _| true)
            .await?;
        let plan = src
            .preview_metadata_reconciliation(&mut dst, &s, &av.revision, &bv.revision, &rename, 7)
            .await?;
        let mut forged = plan.clone();
        forged.source_lineage_sha256 = sha(b"wrong");
        assert!(matches!(
            src.reconcile_metadata(&mut dst, &s, &forged, true).await,
            Err(Error::Stale)
        ));
        assert_eq!(dst.shared_catalog(&s).await?, bv);
        Ok(())
    }
    #[tokio::test]
    async fn catalog_reconciliation_multi_choice_failure_is_atomic() -> Test {
        use ai_model_store::{
            catalog::Change,
            shared::{MetadataAction, MetadataChoice, MetadataKind},
        };
        let a = setup()?;
        let b = setup()?;
        let s = scope("a");
        let mut src = SharedCas::initialize(a.path()).await?;
        let mut dst = SharedCas::initialize(b.path()).await?;
        let (av, x) = routed_catalog(&mut src, &s, b"x").await?;
        let (bv, _) = routed_catalog(&mut dst, &s, b"y").await?;
        let av = src
            .change_shared_catalog(
                &s,
                &av.revision,
                Change::SetTag {
                    tag: "main".into(),
                    expected: None,
                    manifest: x.manifest_id.clone(),
                },
                4,
                true,
            )
            .await?;
        let av = src
            .change_shared_catalog(
                &s,
                &av.revision,
                Change::Hold {
                    key: "h".into(),
                    manifest: x.manifest_id.clone(),
                },
                5,
                true,
            )
            .await?;
        let merge = src
            .preview_catalog_merge(
                &mut dst,
                &s,
                &av.revision,
                &bv.revision,
                &[x.manifest_id],
                6,
            )
            .await?;
        let bv = src
            .merge_catalog_models(&mut dst, &s, &merge, caps(), true, |_, _| true)
            .await?;
        let choices = [
            MetadataChoice {
                kind: MetadataKind::Tag,
                source_name: "main".into(),
                action: MetadataAction::AdoptSource,
            },
            MetadataChoice {
                kind: MetadataKind::Hold,
                source_name: "h".into(),
                action: MetadataAction::Rename("bad/key".into()),
            },
        ];
        assert!(
            src.preview_metadata_reconciliation(
                &mut dst,
                &s,
                &av.revision,
                &bv.revision,
                &choices,
                7
            )
            .await
            .is_err()
        );
        assert_eq!(dst.shared_catalog(&s).await?, bv);
        Ok(())
    }
    #[tokio::test]
    async fn catalog_selection_switch_and_rollback_preserve_both_libraries() -> Test {
        use ai_model_store::shared::SelectionAction;
        let a = setup()?;
        let b = setup()?;
        let c = setup()?;
        let s = scope("a");
        let mut src = SharedCas::initialize(a.path()).await?;
        let mut dst = SharedCas::initialize(b.path()).await?;
        let mut ctl = SharedCas::initialize(c.path()).await?;
        let (av, _) = routed_catalog(&mut src, &s, b"x").await?;
        let (bv, _) = routed_catalog(&mut dst, &s, b"y").await?;
        let p = ctl
            .preview_library_selection(
                &s,
                None,
                SelectionAction::Initialize,
                None,
                &mut src,
                &av.revision,
                None,
                4,
                |_, _, _| true,
            )
            .await?;
        assert!(matches!(
            ctl.select_library(&s, &p, None, &mut src, false, |_, _, _| true)
                .await,
            Err(Error::State)
        ));
        let first = ctl
            .select_library(&s, &p, None, &mut src, true, |_, _, _| true)
            .await?;
        let p = ctl
            .preview_library_selection(
                &s,
                Some(&first),
                SelectionAction::Switch,
                Some(&mut src),
                &mut dst,
                &bv.revision,
                None,
                5,
                |_, _, _| true,
            )
            .await?;
        let second = ctl
            .select_library(&s, &p, Some(&mut src), &mut dst, true, |_, _, _| true)
            .await?;
        let p = ctl
            .preview_library_selection(
                &s,
                Some(&second),
                SelectionAction::Rollback,
                Some(&mut dst),
                &mut src,
                &av.revision,
                Some(1),
                6,
                |_, _, _| true,
            )
            .await?;
        let third = ctl
            .select_library(&s, &p, Some(&mut dst), &mut src, true, |_, _, _| true)
            .await?;
        assert_eq!(third.plan.target, first.plan.target);
        assert!(!third.plan.runtime_routing_authorized);
        assert_eq!(src.shared_catalog(&s).await?, av);
        assert_eq!(dst.shared_catalog(&s).await?, bv);
        ctl.close().await?;
        let mut ctl = SharedCas::open(c.path()).await?;
        assert_eq!(ctl.library_selection(&s).await?, Some(third));
        assert!(ctl.library_selection(&scope("wrong")).await?.is_none());
        Ok(())
    }
    #[tokio::test]
    async fn catalog_selection_requires_refresh_after_revision_drift() -> Test {
        use ai_model_store::{catalog::Change, shared::SelectionAction};
        let a = setup()?;
        let b = setup()?;
        let c = setup()?;
        let s = scope("a");
        let mut src = SharedCas::initialize(a.path()).await?;
        let mut dst = SharedCas::initialize(b.path()).await?;
        let mut ctl = SharedCas::initialize(c.path()).await?;
        let (av, x) = routed_catalog(&mut src, &s, b"x").await?;
        let (bv, _) = routed_catalog(&mut dst, &s, b"y").await?;
        let p = ctl
            .preview_library_selection(
                &s,
                None,
                SelectionAction::Initialize,
                None,
                &mut src,
                &av.revision,
                None,
                4,
                |_, _, _| true,
            )
            .await?;
        let first = ctl
            .select_library(&s, &p, None, &mut src, true, |_, _, _| true)
            .await?;
        let av = src
            .change_shared_catalog(
                &s,
                &av.revision,
                Change::SetTag {
                    tag: "main".into(),
                    expected: None,
                    manifest: x.manifest_id,
                },
                5,
                true,
            )
            .await?;
        assert!(matches!(
            ctl.preview_library_selection(
                &s,
                Some(&first),
                SelectionAction::Switch,
                Some(&mut src),
                &mut dst,
                &bv.revision,
                None,
                6,
                |_, _, _| true
            )
            .await,
            Err(Error::Stale)
        ));
        let p = ctl
            .preview_library_selection(
                &s,
                Some(&first),
                SelectionAction::Refresh,
                None,
                &mut src,
                &av.revision,
                None,
                6,
                |_, _, _| true,
            )
            .await?;
        let second = ctl
            .select_library(&s, &p, None, &mut src, true, |_, _, _| true)
            .await?;
        assert_eq!(second.plan.target.revision, av.revision);
        let p = ctl
            .preview_library_selection(
                &s,
                Some(&second),
                SelectionAction::Switch,
                Some(&mut src),
                &mut dst,
                &bv.revision,
                None,
                7,
                |_, _, _| true,
            )
            .await?;
        assert!(matches!(
            ctl.select_library(&s, &p, Some(&mut src), &mut dst, true, |_, _, _| false)
                .await,
            Err(Error::Cancelled)
        ));
        assert_eq!(ctl.library_selection(&s).await?, Some(second));
        Ok(())
    }
    #[tokio::test]
    async fn catalog_selection_corrupt_target_never_commits() -> Test {
        use ai_model_store::shared::SelectionAction;
        let a = setup()?;
        let c = setup()?;
        let s = scope("a");
        let mut src = SharedCas::initialize(a.path()).await?;
        let mut ctl = SharedCas::initialize(c.path()).await?;
        let (v, pair) = routed_catalog(&mut src, &s, b"x").await?;
        let p = ctl
            .preview_library_selection(
                &s,
                None,
                SelectionAction::Initialize,
                None,
                &mut src,
                &v.revision,
                None,
                4,
                |_, _, _| true,
            )
            .await?;
        let hash = &pair.weights.sha256;
        fs::write(a.path().join("blobs").join(&hash[..2]).join(hash), b"y")?;
        assert!(matches!(
            ctl.select_library(&s, &p, None, &mut src, true, |_, _, _| true)
                .await,
            Err(Error::Integrity)
        ));
        assert!(ctl.library_selection(&s).await?.is_none());
        Ok(())
    }
    #[tokio::test]
    async fn catalog_selection_v6_upgrade_starts_without_selection() -> Test {
        use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
        let d = setup()?;
        fs::create_dir(d.path().join("blobs"))?;
        fs::create_dir(d.path().join("staging"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for n in ["blobs", "staging"] {
                fs::set_permissions(d.path().join(n), fs::Permissions::from_mode(0o700))?;
            }
        }
        let mut conn = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(d.path().join("index.sqlite"))
                .create_if_missing(true)
                .foreign_keys(true),
        )
        .await?;
        for sql in [
            include_str!("../../persistence/labs/f03/shared_cas.sql"),
            include_str!("../../persistence/labs/f03/shared_cas_v2.sql"),
            include_str!("../../persistence/labs/f03/shared_cas_v3.sql"),
            include_str!("../../persistence/labs/f03/shared_cas_v4.sql"),
            include_str!("../../persistence/labs/f03/shared_cas_v5.sql"),
            include_str!("../../persistence/labs/f03/shared_cas_v6.sql"),
        ] {
            sqlx::raw_sql(sql).execute(&mut conn).await?;
        }
        conn.close().await?;
        assert!(matches!(
            SharedCas::open(d.path()).await,
            Err(Error::Schema)
        ));
        let mut cas = SharedCas::upgrade_v6(d.path()).await?;
        assert!(cas.library_selection(&scope("a")).await?.is_none());
        Ok(())
    }

    fn remote_fixture(
        bytes: &[u8],
    ) -> Result<
        (
            ai_model_store::remote::DownloadPlan,
            Vec<u8>,
            ai_model_store::acquisition::Review,
        ),
        Box<dyn std::error::Error>,
    > {
        use ai_model_store::{
            acquisition::Review,
            remote::{Query, download_plan},
        };
        let rev = "a".repeat(40);
        let q = Query::HuggingFaceRevision {
            repo: "owner/model".into(),
            revision: rev.clone(),
        };
        let raw = serde_json::to_vec(
            &serde_json::json!({"id":"owner/model","sha":rev,"private":false,"gated":false,
            "cardData":{"license":"mit"},"siblings":[{"rfilename":"model.gguf","size":bytes.len(),"lfs":{"sha256":sha(bytes),"size":bytes.len()}}]}),
        )?;
        let review = Review {
            download_confirmed: true,
            license_reviewed: true,
            source_verified: true,
        };
        Ok((
            download_plan(&q, &raw, "model.gguf", "\"strong\"", review, "mit", true)?,
            raw,
            review,
        ))
    }
    fn transfer_response(
        status: u16,
        len: u64,
        range: Option<String>,
    ) -> ai_model_store::acquisition::Response {
        ai_model_store::acquisition::Response {
            status,
            etag: Some("\"strong\"".into()),
            content_range: range,
            content_length: Some(len),
            identity_encoding: true,
            transport_verified: true,
        }
    }
    #[tokio::test]
    async fn remote_transfer_resume_publish_direct_and_admit() -> Test {
        use ai_model_store::{acquisition::Progress, shared::TransferPhase};
        let d = setup()?;
        let s = scope("a");
        let data = fixture("remote");
        let (p, raw, review) = remote_fixture(&data)?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let v = cas.create_shared_catalog(&s, 1, true).await?;
        let o = cas
            .prepare_remote_transfer(&s, &v.revision, &p, &raw, "mit", review, "first", 2, caps())
            .await?;
        assert_eq!(
            o,
            cas.prepare_remote_transfer(
                &s,
                &v.revision,
                &p,
                &raw,
                "mit",
                review,
                "first",
                2,
                caps()
            )
            .await?
        );
        let id = o.transfer.id;
        let req = cas
            .remote_transfer_request(&s, &id, &raw, review, caps())
            .await?;
        let n = data.len() / 2;
        assert_eq!(
            cas.receive_remote_transfer(
                &s,
                &id,
                &raw,
                review,
                caps(),
                &req,
                &transfer_response(200, data.len() as u64, None),
                &data[..n],
                |_| true
            )
            .await?,
            Progress::Incomplete { offset: n as u64 }
        );
        cas.close().await?;
        let mut cas = SharedCas::open(d.path()).await?;
        let req = cas
            .remote_transfer_request(&s, &id, &raw, review, caps())
            .await?;
        assert_eq!(req.offset, n as u64);
        let range = format!("bytes {}-{}/{}", n, data.len() - 1, data.len());
        assert_eq!(
            cas.receive_remote_transfer(
                &s,
                &id,
                &raw,
                review,
                caps(),
                &req,
                &transfer_response(206, (data.len() - n) as u64, Some(range)),
                &data[n..],
                |_| true
            )
            .await?,
            Progress::Complete {
                offset: data.len() as u64
            }
        );
        let pair = cas
            .publish_remote_transfer(
                &s,
                &id,
                &raw,
                review,
                &v.revision,
                3,
                4096,
                caps(),
                |_, _| true,
            )
            .await?;
        assert_eq!(pair.weights.sha256, p.spec.sha256);
        assert_eq!(
            cas.remote_transfer(&s, &id).await?.transfer.phase,
            TransferPhase::Published
        );
        assert_eq!(cas.shared_catalog(&s).await?.model_count, 0);
        let v = cas
            .admit_remote_transfer(&s, &id, &v.revision, 4, true)
            .await?;
        assert_eq!(v.model_count, 1);
        assert_eq!(
            cas.admit_remote_transfer(&s, &id, &v.revision, 4, true)
                .await?,
            v
        );
        cas.discard_remote_partial(&s, &id, data.len() as u64, true)
            .await?;
        assert!(!cas.remote_transfer(&s, &id).await?.partial_present);
        assert!(cas.remote_transfer(&scope("wrong"), &id).await.is_err());
        cas.close().await?;
        let mut cas = SharedCas::open(d.path()).await?;
        assert_eq!(cas.shared_catalog(&s).await?, v);
        Ok(())
    }
    #[tokio::test]
    async fn remote_transfer_corruption_and_overlong_body_fail_closed() -> Test {
        let d = setup()?;
        let s = scope("a");
        let data = fixture("remote");
        let (p, raw, review) = remote_fixture(&data)?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let v = cas.create_shared_catalog(&s, 1, true).await?;
        let id = cas
            .prepare_remote_transfer(&s, &v.revision, &p, &raw, "mit", review, "first", 2, caps())
            .await?
            .transfer
            .id;
        let req = cas
            .remote_transfer_request(&s, &id, &raw, review, caps())
            .await?;
        let resp = transfer_response(200, data.len() as u64, None);
        let mut long = data.clone();
        long.push(1);
        assert!(matches!(
            cas.receive_remote_transfer(
                &s,
                &id,
                &raw,
                review,
                caps(),
                &req,
                &resp,
                long.as_slice(),
                |_| true
            )
            .await,
            Err(Error::Protocol)
        ));
        assert_eq!(cas.remote_transfer(&s, &id).await?.partial_bytes, 0);
        let mut bad = data.clone();
        bad[0] ^= 1;
        cas.receive_remote_transfer(
            &s,
            &id,
            &raw,
            review,
            caps(),
            &req,
            &resp,
            bad.as_slice(),
            |_| true,
        )
        .await?;
        assert!(matches!(
            cas.publish_remote_transfer(
                &s,
                &id,
                &raw,
                review,
                &v.revision,
                3,
                4096,
                caps(),
                |_, _| true
            )
            .await,
            Err(Error::Integrity)
        ));
        assert_eq!(cas.shared_catalog(&s).await?, v);
        assert_eq!(cas.maintenance_inventory().await?.live_refs, 0);
        Ok(())
    }
    #[tokio::test]
    async fn remote_transfer_abandon_cleanup_and_new_attempt() -> Test {
        use ai_model_store::shared::TransferPhase;
        let d = setup()?;
        let s = scope("a");
        let data = fixture("remote");
        let (p, raw, review) = remote_fixture(&data)?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let v = cas.create_shared_catalog(&s, 1, true).await?;
        let id = cas
            .prepare_remote_transfer(&s, &v.revision, &p, &raw, "mit", review, "first", 2, caps())
            .await?
            .transfer
            .id;
        let req = cas
            .remote_transfer_request(&s, &id, &raw, review, caps())
            .await?;
        cas.receive_remote_transfer(
            &s,
            &id,
            &raw,
            review,
            caps(),
            &req,
            &transfer_response(200, data.len() as u64, None),
            &data[..3],
            |_| true,
        )
        .await?;
        assert!(cas.discard_remote_partial(&s, &id, 3, true).await.is_err());
        assert!(
            cas.abandon_remote_transfer(&s, &id, 2, 3, true)
                .await
                .is_err()
        );
        let o = cas.abandon_remote_transfer(&s, &id, 3, 3, true).await?;
        assert_eq!(o.transfer.phase, TransferPhase::Abandoned);
        assert!(
            cas.remote_transfer_request(&s, &id, &raw, review, caps())
                .await
                .is_err()
        );
        cas.discard_remote_partial(&s, &id, 3, true).await?;
        cas.discard_remote_partial(&s, &id, 0, true).await?;
        let new = cas
            .prepare_remote_transfer(
                &s,
                &v.revision,
                &p,
                &raw,
                "mit",
                review,
                "second",
                4,
                caps(),
            )
            .await?;
        assert_ne!(new.transfer.id, id);
        assert_eq!(cas.remote_transfers(&s, None, 1).await?.transfers.len(), 1);
        assert!(cas.remote_transfers(&s, None, 1).await?.next.is_some());
        Ok(())
    }
    #[tokio::test]
    async fn remote_transfer_stale_request_review_and_quota() -> Test {
        let d = setup()?;
        let s = scope("a");
        let data = fixture("remote");
        let (p, raw, review) = remote_fixture(&data)?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let v = cas.create_shared_catalog(&s, 1, true).await?;
        let tiny = CasLimits {
            max_blob_bytes: 65536,
            max_library_bytes: 100,
            free_margin_bytes: 0,
        };
        assert!(matches!(
            cas.prepare_remote_transfer(&s, &v.revision, &p, &raw, "mit", review, "first", 2, tiny)
                .await,
            Err(Error::Quota)
        ));
        let id = cas
            .prepare_remote_transfer(&s, &v.revision, &p, &raw, "mit", review, "first", 2, caps())
            .await?
            .transfer
            .id;
        let req = cas
            .remote_transfer_request(&s, &id, &raw, review, caps())
            .await?;
        let resp = transfer_response(200, data.len() as u64, None);
        cas.receive_remote_transfer(
            &s,
            &id,
            &raw,
            review,
            caps(),
            &req,
            &resp,
            &data[..3],
            |_| true,
        )
        .await?;
        assert!(matches!(
            cas.receive_remote_transfer(
                &s,
                &id,
                &raw,
                review,
                caps(),
                &req,
                &resp,
                data.as_slice(),
                |_| true
            )
            .await,
            Err(Error::Stale)
        ));
        let mut denied = review;
        denied.download_confirmed = false;
        assert!(
            cas.remote_transfer_request(&s, &id, &raw, denied, caps())
                .await
                .is_err()
        );
        assert!(
            cas.remote_transfer_request(&s, &id, b"wrong", review, caps())
                .await
                .is_err()
        );
        assert!(
            cas.remote_transfer_request(&s, &id, &raw, review, tiny)
                .await
                .is_err()
        );
        Ok(())
    }
    #[tokio::test]
    async fn remote_transfer_v7_upgrade_never_infers_jobs() -> Test {
        use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
        let d = setup()?;
        fs::create_dir(d.path().join("blobs"))?;
        fs::create_dir(d.path().join("staging"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for n in ["blobs", "staging"] {
                fs::set_permissions(d.path().join(n), fs::Permissions::from_mode(0o700))?;
            }
        }
        let mut conn = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(d.path().join("index.sqlite"))
                .create_if_missing(true)
                .foreign_keys(true),
        )
        .await?;
        for sql in [
            include_str!("../../persistence/labs/f03/shared_cas.sql"),
            include_str!("../../persistence/labs/f03/shared_cas_v2.sql"),
            include_str!("../../persistence/labs/f03/shared_cas_v3.sql"),
            include_str!("../../persistence/labs/f03/shared_cas_v4.sql"),
            include_str!("../../persistence/labs/f03/shared_cas_v5.sql"),
            include_str!("../../persistence/labs/f03/shared_cas_v6.sql"),
            include_str!("../../persistence/labs/f03/shared_cas_v7.sql"),
        ] {
            sqlx::raw_sql(sql).execute(&mut conn).await?;
        }
        conn.close().await?;
        assert!(matches!(
            SharedCas::open(d.path()).await,
            Err(Error::Schema)
        ));
        let mut cas = SharedCas::upgrade_v7(d.path()).await?;
        assert!(
            cas.remote_transfers(&scope("a"), None, 10)
                .await?
                .transfers
                .is_empty()
        );
        Ok(())
    }

    #[tokio::test]
    async fn download_queue_priority_budget_and_single_claim() -> Test {
        use ai_model_store::shared::JobState;
        let d = setup()?;
        let s = scope("a");
        let data = fixture("queue");
        let (p, raw, review) = remote_fixture(&data)?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let v = cas.create_shared_catalog(&s, 1, true).await?;
        let a = cas
            .prepare_remote_transfer(&s, &v.revision, &p, &raw, "mit", review, "a", 2, caps())
            .await?
            .transfer
            .id;
        let b = cas
            .prepare_remote_transfer(&s, &v.revision, &p, &raw, "mit", review, "b", 2, caps())
            .await?
            .transfer
            .id;
        let low = cas.enqueue_download(&s, &a, 10, 3, caps(), true).await?;
        let high = cas.enqueue_download(&s, &b, 99, 3, caps(), true).await?;
        assert_eq!(cas.next_download(&s, 3).await?, Some(high.clone()));
        let u = cas.download_queue_usage().await?;
        assert_eq!(u.jobs, 2);
        assert_eq!(
            u.reserved_future_bytes,
            low.budget_bytes + high.budget_bytes
        );
        let c = cas
            .claim_download(&s, &high, &raw, review, 4, caps())
            .await?;
        assert_eq!(c.job.state, JobState::Running);
        assert!(matches!(
            cas.claim_download(&s, &low, &raw, review, 4, caps()).await,
            Err(Error::Busy)
        ));
        assert!(cas.download_job(&scope("wrong"), &a).await.is_err());
        Ok(())
    }
    #[tokio::test]
    async fn download_queue_persistent_retry_exhaustion_and_resume() -> Test {
        use ai_model_store::shared::{JobControl, JobOutcome, JobState};
        let d = setup()?;
        let s = scope("a");
        let data = fixture("queue");
        let (p, raw, review) = remote_fixture(&data)?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let v = cas.create_shared_catalog(&s, 1, true).await?;
        let id = cas
            .prepare_remote_transfer(&s, &v.revision, &p, &raw, "mit", review, "a", 2, caps())
            .await?
            .transfer
            .id;
        let mut j = cas.enqueue_download(&s, &id, 10, 3, caps(), true).await?;
        let mut at = 4;
        for attempt in 0..4 {
            let c = cas.claim_download(&s, &j, &raw, review, at, caps()).await?;
            j = cas
                .finish_download(&s, &c, JobOutcome::Transient, at, 100)
                .await?;
            assert!(matches!(
                cas.finish_download(&s, &c, JobOutcome::Transient, at, 100)
                    .await,
                Err(Error::Stale)
            ));
            if attempt < 3 {
                assert_eq!(j.state, JobState::Retry);
                let due = j.next_ms.ok_or("next")?;
                assert_eq!(due, at + (1000_u64 << attempt) + 100);
                assert!(cas.next_download(&s, due - 1).await?.is_none());
                at = due;
                cas.close().await?;
                cas = SharedCas::open(d.path()).await?;
                assert_eq!(cas.download_job(&s, &id).await?, j);
            }
        }
        assert_eq!(j.state, JobState::Blocked);
        assert_eq!(j.retries, 3);
        let j = cas
            .control_download(&s, &j, JobControl::Resume, at + 1, true)
            .await?;
        assert_eq!(j.state, JobState::Queued);
        assert_eq!(j.retries, 0);
        Ok(())
    }
    #[tokio::test]
    async fn download_queue_crash_reconcile_pause_and_resume_partial() -> Test {
        use ai_model_store::shared::{JobControl, JobOutcome, JobState};
        let d = setup()?;
        let s = scope("a");
        let data = fixture("queue");
        let (p, raw, review) = remote_fixture(&data)?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let v = cas.create_shared_catalog(&s, 1, true).await?;
        let id = cas
            .prepare_remote_transfer(&s, &v.revision, &p, &raw, "mit", review, "a", 2, caps())
            .await?
            .transfer
            .id;
        let j = cas.enqueue_download(&s, &id, 10, 3, caps(), true).await?;
        let c = cas.claim_download(&s, &j, &raw, review, 4, caps()).await?;
        cas.receive_remote_transfer(
            &s,
            &id,
            &raw,
            review,
            caps(),
            &c.request,
            &transfer_response(200, data.len() as u64, None),
            &data[..3],
            |_| true,
        )
        .await?;
        cas.close().await?;
        let mut cas = SharedCas::open(d.path()).await?;
        let j = cas.reconcile_download(&s, &c.job, 5, true).await?;
        assert_eq!(j.state, JobState::Paused);
        let j = cas
            .control_download(&s, &j, JobControl::Resume, 6, true)
            .await?;
        let c = cas.claim_download(&s, &j, &raw, review, 7, caps()).await?;
        assert_eq!(c.request.offset, 3);
        let range = format!("bytes 3-{}/{}", data.len() - 1, data.len());
        let progress = cas
            .receive_remote_transfer(
                &s,
                &id,
                &raw,
                review,
                caps(),
                &c.request,
                &transfer_response(206, (data.len() - 3) as u64, Some(range)),
                &data[3..],
                |_| true,
            )
            .await?;
        let j = cas
            .finish_download(&s, &c, JobOutcome::Received(progress), 8, 0)
            .await?;
        assert_eq!(j.state, JobState::Ready);
        cas.publish_remote_transfer(
            &s,
            &id,
            &raw,
            review,
            &v.revision,
            9,
            4096,
            caps(),
            |_, _| true,
        )
        .await?;
        let j = cas.reconcile_download(&s, &j, 10, true).await?;
        assert_eq!(j.state, JobState::Published);
        assert_eq!(cas.download_queue_usage().await?.jobs, 0);
        Ok(())
    }
    #[tokio::test]
    async fn download_queue_cancel_retains_partial_and_releases_budget() -> Test {
        use ai_model_store::shared::{JobControl, JobState};
        let d = setup()?;
        let s = scope("a");
        let data = fixture("queue");
        let (p, raw, review) = remote_fixture(&data)?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let v = cas.create_shared_catalog(&s, 1, true).await?;
        let id = cas
            .prepare_remote_transfer(&s, &v.revision, &p, &raw, "mit", review, "a", 2, caps())
            .await?
            .transfer
            .id;
        let req = cas
            .remote_transfer_request(&s, &id, &raw, review, caps())
            .await?;
        cas.receive_remote_transfer(
            &s,
            &id,
            &raw,
            review,
            caps(),
            &req,
            &transfer_response(200, data.len() as u64, None),
            &data[..3],
            |_| true,
        )
        .await?;
        let j = cas.enqueue_download(&s, &id, 10, 3, caps(), true).await?;
        let u = cas.download_queue_usage().await?;
        assert_eq!(u.reserved_future_bytes, j.budget_bytes - 3);
        let j = cas
            .control_download(&s, &j, JobControl::Pause, 4, true)
            .await?;
        assert!(cas.cancel_download(&s, &j, 2, 5, true).await.is_err());
        let j = cas.cancel_download(&s, &j, 3, 5, true).await?;
        assert_eq!(j.state, JobState::Cancelled);
        assert_eq!(cas.download_queue_usage().await?.reserved_future_bytes, 0);
        assert_eq!(cas.remote_transfer(&s, &id).await?.partial_bytes, 3);
        assert!(
            cas.control_download(&s, &j, JobControl::Resume, 6, true)
                .await
                .is_err()
        );
        Ok(())
    }
    #[tokio::test]
    async fn download_queue_reservation_blocks_over_admission() -> Test {
        let d = setup()?;
        let s = scope("a");
        let data = fixture("queue");
        let (p, raw, review) = remote_fixture(&data)?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let v = cas.create_shared_catalog(&s, 1, true).await?;
        let a = cas
            .prepare_remote_transfer(&s, &v.revision, &p, &raw, "mit", review, "a", 2, caps())
            .await?
            .transfer
            .id;
        let b = cas
            .prepare_remote_transfer(&s, &v.revision, &p, &raw, "mit", review, "b", 2, caps())
            .await?
            .transfer
            .id;
        let j = cas.enqueue_download(&s, &a, 10, 3, caps(), true).await?;
        let tight = CasLimits {
            max_blob_bytes: 65536,
            max_library_bytes: j.budget_bytes,
            free_margin_bytes: 0,
        };
        assert!(matches!(
            cas.enqueue_download(&s, &b, 10, 3, tight, true).await,
            Err(Error::Quota)
        ));
        assert_eq!(cas.download_jobs(&s, None, 1).await?.jobs, vec![j]);
        Ok(())
    }
    #[tokio::test]
    async fn download_queue_v8_upgrade_does_not_enqueue() -> Test {
        use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
        let d = setup()?;
        fs::create_dir(d.path().join("blobs"))?;
        fs::create_dir(d.path().join("staging"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for n in ["blobs", "staging"] {
                fs::set_permissions(d.path().join(n), fs::Permissions::from_mode(0o700))?;
            }
        }
        let mut conn = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(d.path().join("index.sqlite"))
                .create_if_missing(true)
                .foreign_keys(true),
        )
        .await?;
        for sql in [
            include_str!("../../persistence/labs/f03/shared_cas.sql"),
            include_str!("../../persistence/labs/f03/shared_cas_v2.sql"),
            include_str!("../../persistence/labs/f03/shared_cas_v3.sql"),
            include_str!("../../persistence/labs/f03/shared_cas_v4.sql"),
            include_str!("../../persistence/labs/f03/shared_cas_v5.sql"),
            include_str!("../../persistence/labs/f03/shared_cas_v6.sql"),
            include_str!("../../persistence/labs/f03/shared_cas_v7.sql"),
            include_str!("../../persistence/labs/f03/shared_cas_v8.sql"),
        ] {
            sqlx::raw_sql(sql).execute(&mut conn).await?;
        }
        conn.close().await?;
        assert!(matches!(
            SharedCas::open(d.path()).await,
            Err(Error::Schema)
        ));
        let mut cas = SharedCas::upgrade_v8(d.path()).await?;
        assert_eq!(cas.download_queue_usage().await?.jobs, 0);
        Ok(())
    }

    #[tokio::test]
    async fn storage_coordination_protects_queue_budget_from_raw_put_and_reserve() -> Test {
        let d = setup()?;
        let s = scope("a");
        let data = fixture("coordination");
        let (p, raw, review) = remote_fixture(&data)?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let v = cas.create_shared_catalog(&s, 1, true).await?;
        let id = cas
            .prepare_remote_transfer(&s, &v.revision, &p, &raw, "mit", review, "first", 2, caps())
            .await?
            .transfer
            .id;
        let j = cas.enqueue_download(&s, &id, 10, 3, caps(), true).await?;
        let tight = CasLimits {
            max_blob_bytes: 65536,
            max_library_bytes: j.budget_bytes,
            free_margin_bytes: 0,
        };
        let k = key(Namespace::Attachment, "other");
        let p = payload(b"other");
        assert!(matches!(
            cas.put(&s, &k, &p, 4, tight, b"other".as_slice(), |_| true)
                .await,
            Err(Error::Quota)
        ));
        assert!(matches!(
            cas.reserve(&s, &k, "res", &p, 4, tight).await,
            Err(Error::Quota)
        ));
        let claim = cas.claim_download(&s, &j, &raw, review, 4, tight).await?;
        let response = transfer_response(200, data.len() as u64, None);
        let progress = cas
            .receive_remote_transfer(
                &s,
                &id,
                &raw,
                review,
                tight,
                &claim.request,
                &response,
                data.as_slice(),
                |_| true,
            )
            .await?;
        let j = cas
            .finish_download(
                &s,
                &claim,
                ai_model_store::shared::JobOutcome::Received(progress),
                5,
                0,
            )
            .await?;
        assert_eq!(j.state, ai_model_store::shared::JobState::Ready);
        let pair = cas
            .publish_remote_transfer(
                &s,
                &id,
                &raw,
                review,
                &v.revision,
                6,
                4096,
                tight,
                |_, _| true,
            )
            .await?;
        assert_eq!(pair.weights.sha256, sha(&data));
        Ok(())
    }
    #[tokio::test]
    async fn storage_coordination_enqueued_transfer_cannot_bypass_claim() -> Test {
        let d = setup()?;
        let s = scope("a");
        let data = fixture("coordination");
        let (p, raw, review) = remote_fixture(&data)?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let v = cas.create_shared_catalog(&s, 1, true).await?;
        let id = cas
            .prepare_remote_transfer(&s, &v.revision, &p, &raw, "mit", review, "first", 2, caps())
            .await?
            .transfer
            .id;
        let j = cas.enqueue_download(&s, &id, 10, 3, caps(), true).await?;
        let req = cas
            .remote_transfer_request(&s, &id, &raw, review, caps())
            .await?;
        assert!(matches!(
            cas.receive_remote_transfer(
                &s,
                &id,
                &raw,
                review,
                caps(),
                &req,
                &transfer_response(200, data.len() as u64, None),
                data.as_slice(),
                |_| true
            )
            .await,
            Err(Error::Busy)
        ));
        let _claim = cas.claim_download(&s, &j, &raw, review, 4, caps()).await?;
        assert!(matches!(
            cas.abandon_remote_transfer(&s, &id, 0, 5, true).await,
            Err(Error::Busy)
        ));
        Ok(())
    }
    #[tokio::test]
    async fn storage_coordination_recovers_publication_without_recopy() -> Test {
        let d = setup()?;
        let s = scope("a");
        let data = fixture("recover");
        let (p, raw, review) = remote_fixture(&data)?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let v = cas.create_shared_catalog(&s, 1, true).await?;
        let id = cas
            .prepare_remote_transfer(&s, &v.revision, &p, &raw, "mit", review, "first", 2, caps())
            .await?
            .transfer
            .id;
        let req = cas
            .remote_transfer_request(&s, &id, &raw, review, caps())
            .await?;
        cas.receive_remote_transfer(
            &s,
            &id,
            &raw,
            review,
            caps(),
            &req,
            &transfer_response(200, data.len() as u64, None),
            data.as_slice(),
            |_| true,
        )
        .await?;
        let empty = cas
            .preview_remote_publication(&s, &id, &raw, review, &v.revision, 3, 4096, |_, _| true)
            .await?;
        assert!(empty.weights.is_none() && empty.manifest.is_none());
        assert!(
            cas.reconcile_remote_publication(&s, &empty, &raw, review, 4096, true, |_, _| true)
                .await
                .is_err()
        );
        let meta = ai_gguf_format::read_metadata(data.as_slice(), 4096)?;
        let manifest = ai_model_store::Manifest {
            schema: 1,
            blob_sha256: sha(&data),
            bytes: data.len() as u64,
            metadata: meta,
            source: Some(format!("remote-plan:{}", p.plan_sha256)),
            matched_expected_checksum: true,
        };
        let m = serde_json::to_vec(&manifest)?;
        let pair = cas
            .stage_catalog_model(
                &s,
                &v.revision,
                &m,
                data.as_slice(),
                3,
                caps(),
                true,
                |_, _| true,
            )
            .await?;
        assert_eq!(pair.manifest_id, empty.manifest_id);
        cas.close().await?;
        let mut cas = SharedCas::open(d.path()).await?;
        let now = cas
            .preview_remote_publication(&s, &id, &raw, review, &v.revision, 4, 4096, |_, _| true)
            .await?;
        assert!(now.weights.is_some() && now.manifest.is_some());
        assert!(
            cas.reconcile_remote_publication(&s, &empty, &raw, review, 4096, true, |_, _| true)
                .await
                .is_err()
        );
        let o = cas
            .reconcile_remote_publication(&s, &now, &raw, review, 4096, true, |_, _| true)
            .await?;
        assert_eq!(o.transfer.manifest_id, Some(pair.manifest_id));
        assert_eq!(cas.shared_catalog(&s).await?, v);
        Ok(())
    }
    #[tokio::test]
    async fn storage_coordination_staging_review_exact_orphan_discard() -> Test {
        use ai_model_store::shared::StagingKind;
        let d = setup()?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let name = format!("remote-{}.partial", "a".repeat(64));
        let path = d.path().join("staging").join(&name);
        fs::write(&path, b"orphan")?;
        fs::write(d.path().join("staging").join("unknown"), b"temp")?;
        let review = cas.review_staging(100, |_, _| true).await?;
        assert_eq!(review.untracked_bytes, 10);
        assert!(!review.deletion_authorized);
        let p = review
            .entries
            .iter()
            .find(|e| e.name == name)
            .ok_or("entry")?;
        assert_eq!(p.kind, StagingKind::UntrackedPartial);
        assert!(
            cas.discard_untracked_partial(p, false, |_| true)
                .await
                .is_err()
        );
        fs::write(&path, b"change")?;
        assert!(
            cas.discard_untracked_partial(p, true, |_| true)
                .await
                .is_err()
        );
        fs::write(&path, b"orphan")?;
        cas.discard_untracked_partial(p, true, |_| true).await?;
        assert!(!path.exists());
        assert!(d.path().join("staging").join("unknown").exists());
        Ok(())
    }
    #[tokio::test]
    async fn storage_backup_roundtrip_preserves_scope_refs_and_catalog() -> Test {
        let d = setup()?;
        let b = setup()?;
        let target = setup()?;
        let s = scope("a");
        let mut cas = SharedCas::initialize(d.path()).await?;
        let (v, pair) = routed_catalog(&mut cas, &s, b"fixture").await?;
        let plan = cas.preview_backup(5, 16 * 1024 * 1024, |_, _| true).await?;
        assert!(plan.plaintext);
        assert!(!plan.routing_reactivated);
        assert!(
            cas.export_backup(b.path(), &plan, 16 * 1024 * 1024, 0, false, |_, _| true)
                .await
                .is_err()
        );
        let receipt = cas
            .export_backup(b.path(), &plan, 16 * 1024 * 1024, 0, true, |_, _| true)
            .await?;
        assert_eq!(
            SharedCas::verify_backup(b.path(), 16 * 1024 * 1024, |_, _| true).await?,
            receipt
        );
        let mut restored = SharedCas::restore_backup(
            b.path(),
            target.path(),
            &plan.plan_sha256,
            16 * 1024 * 1024,
            0,
            true,
            |_, _| true,
        )
        .await?;
        assert_eq!(restored.shared_catalog(&s).await?, v);
        let key = key(Namespace::Model, &pair.manifest_id);
        let mut bytes = Vec::new();
        restored
            .read_verified(&s, &key)
            .await?
            .read_to_end(&mut bytes)?;
        assert_eq!(bytes, b"fixture");
        assert!(restored.read_verified(&scope("wrong"), &key).await.is_err());
        assert_eq!(cas.shared_catalog(&s).await?, v);
        Ok(())
    }
    #[tokio::test]
    async fn storage_backup_blocks_busy_root_and_corrupted_bundle() -> Test {
        let d = setup()?;
        let b = setup()?;
        let target = setup()?;
        let s = scope("a");
        let mut cas = SharedCas::initialize(d.path()).await?;
        let (_v, pair) = routed_catalog(&mut cas, &s, b"fixture").await?;
        let k = key(Namespace::Model, &pair.manifest_id);
        let lease = cas.acquire(&s, &k, "busy", 5).await?;
        assert!(matches!(
            cas.preview_backup(6, 16 * 1024 * 1024, |_, _| true).await,
            Err(Error::Busy)
        ));
        cas.release(&s, &lease, 6, true).await?;
        let plan = cas.preview_backup(7, 16 * 1024 * 1024, |_, _| true).await?;
        cas.export_backup(b.path(), &plan, 16 * 1024 * 1024, 0, true, |_, _| true)
            .await?;
        let h = &pair.weights.sha256;
        fs::write(b.path().join("blobs").join(&h[..2]).join(h), b"corrupt")?;
        assert!(
            SharedCas::verify_backup(b.path(), 16 * 1024 * 1024, |_, _| true)
                .await
                .is_err()
        );
        assert!(
            SharedCas::restore_backup(
                b.path(),
                target.path(),
                &plan.plan_sha256,
                16 * 1024 * 1024,
                0,
                true,
                |_, _| true
            )
            .await
            .is_err()
        );
        assert!(!target.path().join("index.sqlite").exists());
        Ok(())
    }
    #[tokio::test]
    async fn storage_backup_cancelled_restore_never_publishes_index() -> Test {
        let d = setup()?;
        let b = setup()?;
        let target = setup()?;
        let s = scope("a");
        let mut cas = SharedCas::initialize(d.path()).await?;
        let _ = routed_catalog(&mut cas, &s, b"fixture").await?;
        let plan = cas.preview_backup(5, 16 * 1024 * 1024, |_, _| true).await?;
        cas.export_backup(b.path(), &plan, 16 * 1024 * 1024, 0, true, |_, _| true)
            .await?;
        // The first observation of blob 1 is verification. Cancel when its
        // subsequent copy starts, before the destination index is published.
        let mut visits = 0;
        let result = SharedCas::restore_backup(
            b.path(),
            target.path(),
            &plan.plan_sha256,
            16 * 1024 * 1024,
            0,
            true,
            |i, n| {
                if i == 1 && n == 0 {
                    visits += 1;
                }
                visits < 2
            },
        )
        .await;
        assert!(matches!(result, Err(Error::Cancelled)));
        assert!(!target.path().join("index.sqlite").exists());
        assert!(SharedCas::open(target.path()).await.is_err());
        Ok(())
    }
    #[tokio::test]
    async fn storage_backup_rejects_stale_plan_and_even_empty_staging() -> Test {
        let d = setup()?;
        let b = setup()?;
        let s = scope("a");
        let mut cas = SharedCas::initialize(d.path()).await?;
        let plan = cas.preview_backup(1, 16 * 1024 * 1024, |_, _| true).await?;
        cas.put(
            &s,
            &key(Namespace::Attachment, "new"),
            &payload(b"new"),
            2,
            caps(),
            b"new".as_slice(),
            |_| true,
        )
        .await?;
        assert!(matches!(
            cas.export_backup(b.path(), &plan, 16 * 1024 * 1024, 0, true, |_, _| true)
                .await,
            Err(Error::Stale)
        ));
        assert!(!b.path().join("manifest.json").exists());
        fs::write(d.path().join("staging").join("empty"), b"")?;
        assert!(matches!(
            cas.preview_backup(3, 16 * 1024 * 1024, |_, _| true).await,
            Err(Error::Busy)
        ));
        Ok(())
    }

    #[tokio::test]
    async fn storage_snapshot_protects_refs_until_explicit_release() -> Test {
        let d = setup()?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let s = scope("a");
        let a = key(Namespace::Attachment, "a");
        let b = key(Namespace::Revision, "b");
        let p = payload(b"same");
        cas.put(&s, &a, &p, 1, caps(), b"same".as_slice(), |_| true)
            .await?;
        cas.put(&s, &b, &p, 2, caps(), b"same".as_slice(), |_| true)
            .await?;
        let plan = cas
            .preview_snapshot(&s, "snapshot", &[b.clone(), a.clone()], 3, |_, _| true)
            .await?;
        assert!(
            cas.create_snapshot(&s, &plan, false, |_, _| true)
                .await
                .is_err()
        );
        let snap = cas.create_snapshot(&s, &plan, true, |_, _| true).await?;
        assert_eq!(
            cas.create_snapshot(&s, &plan, true, |_, _| true).await?,
            snap
        );
        assert!(matches!(
            cas.retire(&s, &a, &p, 4, true).await,
            Err(Error::Busy)
        ));
        assert!(
            cas.snapshot(&scope("wrong"), &plan.snapshot_id)
                .await
                .is_err()
        );
        cas.close().await?;
        let mut cas = SharedCas::open(d.path()).await?;
        assert_eq!(cas.snapshot(&s, &plan.snapshot_id).await?, snap);
        let released = cas.release_snapshot(&s, &snap, 5, true).await?;
        assert_eq!(released.released_ms, Some(5));
        assert!(cas.retire(&s, &a, &p, 4, true).await.is_err());
        cas.retire(&s, &a, &p, 6, true).await?;
        assert!(
            cas.create_snapshot(&s, &plan, true, |_, _| true)
                .await
                .is_err()
        );
        cas.close().await?;
        let mut cas = SharedCas::open(d.path()).await?;
        assert_eq!(cas.snapshot(&s, &plan.snapshot_id).await?, released);
        Ok(())
    }
    #[tokio::test]
    async fn storage_snapshot_rejects_stale_preview_and_corruption() -> Test {
        let d = setup()?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let s = scope("a");
        let a = key(Namespace::Attachment, "a");
        let p = payload(b"same");
        cas.put(&s, &a, &p, 1, caps(), b"same".as_slice(), |_| true)
            .await?;
        let plan = cas
            .preview_snapshot(&s, "snapshot", &[a.clone()], 2, |_, _| true)
            .await?;
        let path = d.path().join("blobs").join(&p.sha256[..2]).join(&p.sha256);
        fs::write(&path, b"evil")?;
        assert!(
            cas.create_snapshot(&s, &plan, true, |_, _| true)
                .await
                .is_err()
        );
        assert!(cas.snapshots(&s, None, 10).await?.snapshots.is_empty());
        Ok(())
    }
    #[tokio::test]
    async fn storage_incremental_backup_reuses_base_and_restores_current_snapshot() -> Test {
        let d = setup()?;
        let b = setup()?;
        let delta = setup()?;
        let target = setup()?;
        let s = scope("a");
        let mut cas = SharedCas::initialize(d.path()).await?;
        let a = key(Namespace::Attachment, "a");
        let z = key(Namespace::Attachment, "z");
        cas.put(
            &s,
            &a,
            &payload(b"one"),
            1,
            caps(),
            b"one".as_slice(),
            |_| true,
        )
        .await?;
        let base = cas.preview_backup(2, 32 * 1024 * 1024, |_, _| true).await?;
        cas.export_backup(b.path(), &base, 32 * 1024 * 1024, 0, true, |_, _| true)
            .await?;
        cas.put(
            &s,
            &z,
            &payload(b"two"),
            3,
            caps(),
            b"two".as_slice(),
            |_| true,
        )
        .await?;
        let snap = cas
            .preview_snapshot(&s, "kept", &[z.clone()], 4, |_, _| true)
            .await?;
        let snap = cas.create_snapshot(&s, &snap, true, |_, _| true).await?;
        let p = cas
            .preview_incremental_backup(b.path(), 5, 32 * 1024 * 1024, |_, _| true)
            .await?;
        assert_eq!(p.reused.len(), 1);
        assert_eq!(p.added.len(), 1);
        assert_eq!(p.stored_bytes, p.current.database.bytes + 3);
        let rec = cas
            .export_incremental_backup(
                b.path(),
                delta.path(),
                &p,
                32 * 1024 * 1024,
                0,
                true,
                |_, _| true,
            )
            .await?;
        assert_eq!(
            SharedCas::verify_incremental_backup(
                b.path(),
                delta.path(),
                32 * 1024 * 1024,
                |_, _| true
            )
            .await?,
            rec
        );
        let review = cas
            .preview_incremental_restore_against(
                b.path(),
                delta.path(),
                32 * 1024 * 1024,
                |_, _| true,
            )
            .await?;
        assert!(review.known_tombstones_preserved);
        let mut restored = cas
            .restore_incremental_against(
                b.path(),
                delta.path(),
                target.path(),
                &review,
                32 * 1024 * 1024,
                0,
                true,
                |_, _| true,
            )
            .await?;
        assert_eq!(restored.snapshot(&s, &snap.plan.snapshot_id).await?, snap);
        let mut bytes = Vec::new();
        restored
            .read_verified(&s, &z)
            .await?
            .read_to_end(&mut bytes)?;
        assert_eq!(bytes, b"two");
        assert!(matches!(
            restored.retire(&s, &z, &payload(b"two"), 6, true).await,
            Err(Error::Busy)
        ));
        Ok(())
    }
    #[tokio::test]
    async fn storage_incremental_restore_rejects_later_retirement() -> Test {
        let d = setup()?;
        let b = setup()?;
        let delta = setup()?;
        let target = setup()?;
        let s = scope("a");
        let mut cas = SharedCas::initialize(d.path()).await?;
        let a = key(Namespace::Attachment, "a");
        let p = payload(b"one");
        cas.put(&s, &a, &p, 1, caps(), b"one".as_slice(), |_| true)
            .await?;
        let base = cas.preview_backup(2, 32 * 1024 * 1024, |_, _| true).await?;
        cas.export_backup(b.path(), &base, 32 * 1024 * 1024, 0, true, |_, _| true)
            .await?;
        let plan = cas
            .preview_incremental_backup(b.path(), 3, 32 * 1024 * 1024, |_, _| true)
            .await?;
        cas.export_incremental_backup(
            b.path(),
            delta.path(),
            &plan,
            32 * 1024 * 1024,
            0,
            true,
            |_, _| true,
        )
        .await?;
        let before = cas
            .preview_incremental_restore_against(
                b.path(),
                delta.path(),
                32 * 1024 * 1024,
                |_, _| true,
            )
            .await?;
        cas.retire(&s, &a, &p, 4, true).await?;
        let after = cas
            .preview_incremental_restore_against(
                b.path(),
                delta.path(),
                32 * 1024 * 1024,
                |_, _| true,
            )
            .await?;
        assert!(!after.known_tombstones_preserved);
        assert_eq!(after.conflicts.len(), 1);
        assert!(
            !cas.preview_full_restore_against(b.path(), 32 * 1024 * 1024, |_, _| true)
                .await?
                .known_tombstones_preserved
        );
        assert!(
            cas.restore_incremental_against(
                b.path(),
                delta.path(),
                target.path(),
                &before,
                32 * 1024 * 1024,
                0,
                true,
                |_, _| true
            )
            .await
            .is_err()
        );
        assert!(!target.path().join("index.sqlite").exists());
        Ok(())
    }
    #[test]
    fn storage_retention_preserves_dependencies_and_manual_holds() -> Test {
        use ai_model_store::shared::{RetentionEntry, retention_preview};
        let root = "a".repeat(64);
        let day = 86_400_000;
        let mut entries: Vec<_> = (0..60_u64)
            .map(|d| RetentionEntry {
                backup_sha256: sha(&d.to_le_bytes()),
                source_root_sha256: root.clone(),
                recorded_ms: d * day,
                base_sha256: None,
                manually_protected: d == 1,
            })
            .collect();
        let base = entries[0].backup_sha256.clone();
        let manual = entries[1].backup_sha256.clone();
        entries[59].base_sha256 = Some(base.clone());
        let p = retention_preview(&entries, 60 * day)?;
        assert!(p.keep.contains(&base) && p.keep.contains(&manual));
        assert!(p.dependency_protected.contains(&base));
        assert!(!p.deletion_authorized);
        assert!(!p.candidates.is_empty());
        assert_eq!(p.keep.len() + p.candidates.len(), entries.len());
        entries.remove(0);
        assert!(retention_preview(&entries, 60 * day).is_err());
        Ok(())
    }
    #[tokio::test]
    async fn storage_snapshot_v9_upgrade_does_not_infer_membership() -> Test {
        use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
        let d = setup()?;
        fs::create_dir(d.path().join("blobs"))?;
        fs::create_dir(d.path().join("staging"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for n in ["blobs", "staging"] {
                fs::set_permissions(d.path().join(n), fs::Permissions::from_mode(0o700))?;
            }
        }
        let mut conn = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(d.path().join("index.sqlite"))
                .create_if_missing(true)
                .foreign_keys(true),
        )
        .await?;
        for sql in [
            include_str!("../../persistence/labs/f03/shared_cas.sql"),
            include_str!("../../persistence/labs/f03/shared_cas_v2.sql"),
            include_str!("../../persistence/labs/f03/shared_cas_v3.sql"),
            include_str!("../../persistence/labs/f03/shared_cas_v4.sql"),
            include_str!("../../persistence/labs/f03/shared_cas_v5.sql"),
            include_str!("../../persistence/labs/f03/shared_cas_v6.sql"),
            include_str!("../../persistence/labs/f03/shared_cas_v7.sql"),
            include_str!("../../persistence/labs/f03/shared_cas_v8.sql"),
            include_str!("../../persistence/labs/f03/shared_cas_v9.sql"),
        ] {
            sqlx::raw_sql(sql).execute(&mut conn).await?;
        }
        conn.close().await?;
        assert!(matches!(
            SharedCas::open(d.path()).await,
            Err(Error::Schema)
        ));
        let mut cas = SharedCas::upgrade_v9(d.path()).await?;
        assert!(
            cas.snapshots(&scope("a"), None, 10)
                .await?
                .snapshots
                .is_empty()
        );
        Ok(())
    }

    #[tokio::test]
    async fn storage_full_guard_rejects_later_retirement_and_allows_exact_restore() -> Test {
        let d = setup()?;
        let b = setup()?;
        let target = setup()?;
        let blocked = setup()?;
        let s = scope("a");
        let mut cas = SharedCas::initialize(d.path()).await?;
        let k = key(Namespace::Attachment, "a");
        let p = payload(b"fixture");
        cas.put(&s, &k, &p, 1, caps(), b"fixture".as_slice(), |_| true)
            .await?;
        let plan = cas.preview_backup(2, 32 * 1024 * 1024, |_, _| true).await?;
        cas.export_backup(b.path(), &plan, 32 * 1024 * 1024, 0, true, |_, _| true)
            .await?;
        let review = cas
            .preview_full_restore_against(b.path(), 32 * 1024 * 1024, |_, _| true)
            .await?;
        let mut restored = cas
            .restore_full_against(
                b.path(),
                target.path(),
                &review,
                32 * 1024 * 1024,
                0,
                true,
                |_, _| true,
            )
            .await?;
        let mut bytes = Vec::new();
        restored
            .read_verified(&s, &k)
            .await?
            .read_to_end(&mut bytes)?;
        assert_eq!(bytes, b"fixture");
        cas.retire(&s, &k, &p, 3, true).await?;
        assert!(
            cas.restore_full_against(
                b.path(),
                blocked.path(),
                &review,
                32 * 1024 * 1024,
                0,
                true,
                |_, _| true
            )
            .await
            .is_err()
        );
        assert!(!blocked.path().join("index.sqlite").exists());
        Ok(())
    }
    #[cfg(feature = "encrypted-backup-lab")]
    #[tokio::test]
    async fn storage_encrypted_roundtrip_and_private_key_selection() -> Test {
        use ai_model_store::shared::BackupKey;
        use zeroize::Zeroizing;
        let d = setup()?;
        let b = setup()?;
        let scratch = setup()?;
        let target = setup()?;
        let s = scope("a");
        let mut cas = SharedCas::initialize(d.path()).await?;
        let k = key(Namespace::Attachment, "a");
        let data = b"encrypted fixture";
        let p = payload(data);
        cas.put(&s, &k, &p, 1, caps(), data.as_slice(), |_| true)
            .await?;
        let plan = cas.preview_backup(2, 32 * 1024 * 1024, |_, _| true).await?;
        let key = BackupKey::from_key_material("key-1", Zeroizing::new([7; 32]))?;
        assert!(
            cas.export_encrypted_backup(
                b.path(),
                &plan,
                &key,
                32 * 1024 * 1024,
                0,
                false,
                |_, _| true
            )
            .await
            .is_err()
        );
        let report = cas
            .export_encrypted_backup(b.path(), &plan, &key, 32 * 1024 * 1024, 0, true, |_, _| {
                true
            })
            .await?;
        assert!(report.authenticated_frames && report.sqlite_semantics_checked);
        assert!(!b.path().join("index.sqlite").exists());
        assert!(!b.path().join("manifest.json").exists());
        let wrong = BackupKey::from_key_material("key-1", Zeroizing::new([8; 32]))?;
        assert!(
            SharedCas::verify_encrypted_backup(b.path(), &wrong, 32 * 1024 * 1024, |_, _| true)
                .is_err()
        );
        let observed =
            SharedCas::verify_encrypted_backup(b.path(), &key, 32 * 1024 * 1024, |_, _| true)?;
        assert_eq!(report.bundle_id, observed.bundle_id);
        assert!(!observed.sqlite_semantics_checked);
        assert!(
            cas.preview_encrypted_restore_against(
                b.path(),
                scratch.path(),
                &key,
                32 * 1024 * 1024,
                false,
                |_, _| true
            )
            .await
            .is_err()
        );
        let review = cas
            .preview_encrypted_restore_against(
                b.path(),
                scratch.path(),
                &key,
                32 * 1024 * 1024,
                true,
                |_, _| true,
            )
            .await?;
        assert!(review.authority.known_tombstones_preserved);
        let mut restored = cas
            .restore_encrypted_against(
                b.path(),
                target.path(),
                &key,
                &review,
                32 * 1024 * 1024,
                0,
                true,
                |_, _| true,
            )
            .await?;
        let mut bytes = Vec::new();
        restored
            .read_verified(&s, &k)
            .await?
            .read_to_end(&mut bytes)?;
        assert_eq!(bytes, data);
        assert!(!review.backup.routing_reactivated);
        Ok(())
    }
    #[cfg(feature = "encrypted-backup-lab")]
    #[tokio::test]
    async fn storage_encrypted_rejects_swapped_objects_and_stale_authority() -> Test {
        use ai_model_store::shared::BackupKey;
        use zeroize::Zeroizing;
        let d = setup()?;
        let b = setup()?;
        let scratch = setup()?;
        let target = setup()?;
        let s = scope("a");
        let mut cas = SharedCas::initialize(d.path()).await?;
        let k = key(Namespace::Attachment, "a");
        let p = payload(b"data");
        cas.put(&s, &k, &p, 1, caps(), b"data".as_slice(), |_| true)
            .await?;
        let key = BackupKey::from_key_material("key-1", Zeroizing::new([7; 32]))?;
        let plan = cas.preview_backup(2, 32 * 1024 * 1024, |_, _| true).await?;
        cas.export_encrypted_backup(b.path(), &plan, &key, 32 * 1024 * 1024, 0, true, |_, _| {
            true
        })
        .await?;
        let review = cas
            .preview_encrypted_restore_against(
                b.path(),
                scratch.path(),
                &key,
                32 * 1024 * 1024,
                true,
                |_, _| true,
            )
            .await?;
        cas.retire(&s, &k, &p, 3, true).await?;
        assert!(
            cas.restore_encrypted_against(
                b.path(),
                target.path(),
                &key,
                &review,
                32 * 1024 * 1024,
                0,
                true,
                |_, _| true
            )
            .await
            .is_err()
        );
        assert!(!target.path().join("index.sqlite").exists());
        let a = b.path().join("object-00000.enc");
        let z = b.path().join("object-00001.enc");
        let original = fs::read(&z)?;
        fs::copy(&a, &z)?;
        assert!(
            SharedCas::verify_encrypted_backup(b.path(), &key, 32 * 1024 * 1024, |_, _| true)
                .is_err()
        );
        fs::write(&z, &original)?;
        let mut tampered = original;
        tampered[35] ^= 1;
        fs::write(&z, tampered)?;
        assert!(
            SharedCas::verify_encrypted_backup(b.path(), &key, 32 * 1024 * 1024, |_, _| true)
                .is_err()
        );
        Ok(())
    }

    #[cfg(feature = "encrypted-backup-lab")]
    #[tokio::test]
    async fn storage_encrypted_delta_reuses_base_with_distinct_keys() -> Test {
        use ai_model_store::shared::BackupKey;
        use zeroize::Zeroizing;
        let d = setup()?;
        let base = setup()?;
        let delta = setup()?;
        let scratch = setup()?;
        let target = setup()?;
        let s = scope("a");
        let mut cas = SharedCas::initialize(d.path()).await?;
        let a = key(Namespace::Attachment, "a");
        let b = key(Namespace::Attachment, "b");
        cas.put(
            &s,
            &a,
            &payload(b"one"),
            1,
            caps(),
            b"one".as_slice(),
            |_| true,
        )
        .await?;
        let old = BackupKey::from_key_material("old", Zeroizing::new([7; 32]))?;
        let new = BackupKey::from_key_material("new", Zeroizing::new([8; 32]))?;
        let p = cas.preview_backup(2, 32 * 1024 * 1024, |_, _| true).await?;
        cas.export_encrypted_backup(base.path(), &p, &old, 32 * 1024 * 1024, 0, true, |_, _| {
            true
        })
        .await?;
        cas.put(
            &s,
            &b,
            &payload(b"two"),
            3,
            caps(),
            b"two".as_slice(),
            |_| true,
        )
        .await?;
        let p = cas
            .preview_encrypted_delta(base.path(), &old, &new, 4, 32 * 1024 * 1024, |_, _| true)
            .await?;
        assert_eq!(p.logical.added.len(), 1);
        assert_eq!(p.logical.reused.len(), 1);
        let rec = cas
            .export_encrypted_delta(
                base.path(),
                delta.path(),
                scratch.path(),
                &old,
                &new,
                &p,
                32 * 1024 * 1024,
                0,
                true,
                |_, _| true,
            )
            .await?;
        assert_eq!(rec.plan, p);
        assert!(!delta.path().join("index.sqlite").exists());
        assert!(
            SharedCas::verify_encrypted_delta(
                base.path(),
                delta.path(),
                &new,
                &new,
                32 * 1024 * 1024,
                |_, _| true
            )
            .is_err()
        );
        let review = cas
            .preview_encrypted_delta_restore(
                base.path(),
                delta.path(),
                scratch.path(),
                &old,
                &new,
                32 * 1024 * 1024,
                true,
                |_, _| true,
            )
            .await?;
        let mut restored = cas
            .restore_encrypted_delta(
                base.path(),
                delta.path(),
                target.path(),
                &old,
                &new,
                &review,
                32 * 1024 * 1024,
                0,
                true,
                |_, _| true,
            )
            .await?;
        let mut bytes = Vec::new();
        restored
            .read_verified(&s, &a)
            .await?
            .read_to_end(&mut bytes)?;
        assert_eq!(bytes, b"one");
        bytes.clear();
        restored
            .read_verified(&s, &b)
            .await?
            .read_to_end(&mut bytes)?;
        assert_eq!(bytes, b"two");
        Ok(())
    }
    #[cfg(feature = "encrypted-backup-lab")]
    #[tokio::test]
    async fn storage_encrypted_delta_refuses_wrong_base_and_stale_tombstone() -> Test {
        use ai_model_store::shared::BackupKey;
        use zeroize::Zeroizing;
        let d = setup()?;
        let base = setup()?;
        let other = setup()?;
        let delta = setup()?;
        let scratch = setup()?;
        let target = setup()?;
        let s = scope("a");
        let mut cas = SharedCas::initialize(d.path()).await?;
        let a = key(Namespace::Attachment, "a");
        let p = payload(b"one");
        cas.put(&s, &a, &p, 1, caps(), b"one".as_slice(), |_| true)
            .await?;
        let k = BackupKey::from_key_material("key", Zeroizing::new([7; 32]))?;
        let full = cas.preview_backup(2, 32 * 1024 * 1024, |_, _| true).await?;
        cas.export_encrypted_backup(base.path(), &full, &k, 32 * 1024 * 1024, 0, true, |_, _| {
            true
        })
        .await?;
        cas.export_encrypted_backup(
            other.path(),
            &full,
            &k,
            32 * 1024 * 1024,
            0,
            true,
            |_, _| true,
        )
        .await?;
        let p2 = cas
            .preview_encrypted_delta(base.path(), &k, &k, 3, 32 * 1024 * 1024, |_, _| true)
            .await?;
        cas.export_encrypted_delta(
            base.path(),
            delta.path(),
            scratch.path(),
            &k,
            &k,
            &p2,
            32 * 1024 * 1024,
            0,
            true,
            |_, _| true,
        )
        .await?;
        assert!(
            SharedCas::verify_encrypted_delta(
                other.path(),
                delta.path(),
                &k,
                &k,
                32 * 1024 * 1024,
                |_, _| true
            )
            .is_err()
        );
        let review = cas
            .preview_encrypted_delta_restore(
                base.path(),
                delta.path(),
                scratch.path(),
                &k,
                &k,
                32 * 1024 * 1024,
                true,
                |_, _| true,
            )
            .await?;
        cas.retire(&s, &a, &p, 4, true).await?;
        assert!(
            cas.restore_encrypted_delta(
                base.path(),
                delta.path(),
                target.path(),
                &k,
                &k,
                &review,
                32 * 1024 * 1024,
                0,
                true,
                |_, _| true
            )
            .await
            .is_err()
        );
        assert!(!target.path().join("index.sqlite").exists());
        Ok(())
    }
    #[cfg(feature = "encrypted-backup-lab")]
    #[tokio::test]
    async fn storage_backup_journal_recovers_claim_and_verifies_actual_bundle() -> Test {
        use ai_model_store::shared::{
            BackupFailure, BackupJournal, BackupKey, BackupRunState, BackupSchedule,
        };
        use zeroize::Zeroizing;
        let d = setup()?;
        let j = setup()?;
        let bundle = setup()?;
        let scratch = setup()?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let key = BackupKey::from_key_material("old", Zeroizing::new([7; 32]))?;
        let policy = BackupSchedule {
            enabled: true,
            minute_utc: 0,
        };
        let journal = BackupJournal::open(j.path())?;
        let empty = journal.view()?;
        let claimed = journal.claim(&cas, &empty, policy, &key, 10, true)?;
        assert!(
            journal
                .claim(&cas, &claimed, policy, &key, 11, true)
                .is_err()
        );
        drop(journal);
        let journal = BackupJournal::open(j.path())?;
        assert_eq!(journal.view()?, claimed);
        let failed = journal.fail(&claimed, 12, BackupFailure::Interrupted, true)?;
        let claimed = journal.claim(&cas, &failed, policy, &key, 13, true)?;
        assert!(
            journal
                .finish_full(
                    &mut cas,
                    &claimed,
                    bundle.path(),
                    scratch.path(),
                    &key,
                    32 * 1024 * 1024,
                    14,
                    true,
                    |_, _| true
                )
                .await
                .is_err()
        );
        let p = cas
            .preview_backup(14, 32 * 1024 * 1024, |_, _| true)
            .await?;
        cas.export_encrypted_backup(
            bundle.path(),
            &p,
            &key,
            32 * 1024 * 1024,
            0,
            true,
            |_, _| true,
        )
        .await?;
        let done = journal
            .finish_full(
                &mut cas,
                &claimed,
                bundle.path(),
                scratch.path(),
                &key,
                32 * 1024 * 1024,
                15,
                true,
                |_, _| true,
            )
            .await?;
        assert!(done.active.is_none());
        assert!(
            done.runs
                .iter()
                .any(|r| matches!(&r.state, BackupRunState::Verified { .. }))
        );
        assert!(journal.claim(&cas, &done, policy, &key, 16, true).is_err());
        assert_eq!(journal.required_key_ids()?, vec!["old".to_owned()]);
        Ok(())
    }
    #[cfg(feature = "encrypted-backup-lab")]
    #[tokio::test]
    async fn storage_backup_journal_fails_closed_on_corrupt_history() -> Test {
        use ai_model_store::shared::{BackupJournal, BackupKey, BackupSchedule};
        use zeroize::Zeroizing;
        let d = setup()?;
        let j = setup()?;
        let cas = SharedCas::initialize(d.path()).await?;
        let key = BackupKey::from_key_material("key", Zeroizing::new([7; 32]))?;
        let journal = BackupJournal::open(j.path())?;
        journal.claim(
            &cas,
            &journal.view()?,
            BackupSchedule {
                enabled: true,
                minute_utc: 0,
            },
            &key,
            1,
            true,
        )?;
        drop(journal);
        fs::write(j.path().join("run-00000001.json"), b"{}")?;
        assert!(BackupJournal::open(j.path()).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn replication_node_binding_is_explicit_stable_and_not_portable() -> Test {
        use ai_model_store::shared::NodeRegistry;
        let a = setup()?;
        let b = setup()?;
        let registry = setup()?;
        let src = SharedCas::initialize(a.path()).await?;
        let dst = SharedCas::initialize(b.path()).await?;
        let id = "a".repeat(64);
        assert!(NodeRegistry::initialize(registry.path(), &src, &id, 1, false).is_err());
        let n = NodeRegistry::initialize(registry.path(), &src, &id, 1, true)?;
        let expected = n.binding().clone();
        drop(n);
        assert!(NodeRegistry::open(registry.path(), &dst).is_err());
        let n = NodeRegistry::open(registry.path(), &src)?;
        assert_eq!(n.binding(), &expected);
        assert!(NodeRegistry::open(registry.path(), &src).is_err());
        Ok(())
    }
    #[tokio::test]
    async fn replication_copy_exact_scope_and_refuse_destination_tombstone() -> Test {
        use ai_model_store::shared::{NodeRegistry, ReplicationAction};
        let a = setup()?;
        let b = setup()?;
        let na = setup()?;
        let nb = setup()?;
        let s = scope("a");
        let mut src = SharedCas::initialize(a.path()).await?;
        let mut dst = SharedCas::initialize(b.path()).await?;
        let n = NodeRegistry::initialize(na.path(), &src, &"a".repeat(64), 1, true)?;
        let m = NodeRegistry::initialize(nb.path(), &dst, &"b".repeat(64), 1, true)?;
        let k = key(Namespace::Attachment, "a");
        let p = payload(b"data");
        src.put(&s, &k, &p, 2, caps(), b"data".as_slice(), |_| true)
            .await?;
        let review = src
            .preview_replication(&mut dst, &n, &m, &s, &[k.clone()], 3)
            .await?;
        assert_eq!(review.items[0].action, ReplicationAction::CopyMissing);
        assert!(!review.bytes_verified);
        assert!(
            src.replicate_missing(
                &mut dst,
                &n,
                &m,
                &scope("other"),
                &review,
                &k,
                caps(),
                true,
                |_| true
            )
            .await
            .is_err()
        );
        assert!(
            src.replicate_missing(&mut dst, &n, &m, &s, &review, &k, caps(), false, |_| true)
                .await
                .is_err()
        );
        let rec = src
            .replicate_missing(&mut dst, &n, &m, &s, &review, &k, caps(), true, |_| true)
            .await?;
        assert_eq!(rec.reference.created_ms, 2);
        assert_eq!(rec.reference.payload, p);
        assert!(
            src.replicate_missing(&mut dst, &n, &m, &s, &review, &k, caps(), true, |_| true)
                .await
                .is_err()
        );
        dst.retire(&s, &k, &p, 4, true).await?;
        let review = src
            .preview_replication(&mut dst, &n, &m, &s, &[k.clone()], 5)
            .await?;
        assert_eq!(
            review.items[0].action,
            ReplicationAction::DestinationRetired
        );
        assert!(
            src.replicate_missing(&mut dst, &n, &m, &s, &review, &k, caps(), true, |_| true)
                .await
                .is_err()
        );
        Ok(())
    }
    #[tokio::test]
    async fn replication_atomic_retirement_respects_snapshot_and_original_time() -> Test {
        use ai_model_store::shared::{NodeRegistry, ReplicationAction};
        let a = setup()?;
        let b = setup()?;
        let na = setup()?;
        let nb = setup()?;
        let s = scope("a");
        let mut src = SharedCas::initialize(a.path()).await?;
        let mut dst = SharedCas::initialize(b.path()).await?;
        let n = NodeRegistry::initialize(na.path(), &src, &"a".repeat(64), 1, true)?;
        let m = NodeRegistry::initialize(nb.path(), &dst, &"b".repeat(64), 1, true)?;
        let k = key(Namespace::Attachment, "a");
        let z = key(Namespace::Revision, "z");
        let p = payload(b"data");
        for key in [&k, &z] {
            src.put(&s, key, &p, 2, caps(), b"data".as_slice(), |_| true)
                .await?;
            dst.put(&s, key, &p, 2, caps(), b"data".as_slice(), |_| true)
                .await?;
        }
        let snap = dst
            .preview_snapshot(&s, "held", &[z.clone()], 3, |_, _| true)
            .await?;
        let snap = dst.create_snapshot(&s, &snap, true, |_, _| true).await?;
        src.retire(&s, &k, &p, 5, true).await?;
        src.retire(&s, &z, &p, 5, true).await?;
        let keys = [k.clone(), z.clone()];
        let blocked = src
            .preview_replication(&mut dst, &n, &m, &s, &keys, 6)
            .await?;
        assert!(
            blocked
                .items
                .iter()
                .any(|i| i.action == ReplicationAction::Protected)
        );
        assert!(
            src.reconcile_retirements(&mut dst, &n, &m, &s, &blocked, true)
                .await
                .is_err()
        );
        assert_eq!(dst.reference(&s, &k).await?.retired_ms, None);
        dst.release_snapshot(&s, &snap, 4, true).await?;
        let review = src
            .preview_replication(&mut dst, &n, &m, &s, &keys, 7)
            .await?;
        assert!(
            review
                .items
                .iter()
                .all(|i| i.action == ReplicationAction::RetireIdentical)
        );
        assert!(
            src.reconcile_retirements(&mut dst, &n, &m, &s, &blocked, true)
                .await
                .is_err()
        );
        let rec = src
            .reconcile_retirements(&mut dst, &n, &m, &s, &review, true)
            .await?;
        assert!(!rec.physical_deletion_performed);
        assert_eq!(rec.retired.len(), 2);
        assert_eq!(dst.reference(&s, &z).await?.retired_ms, Some(5));
        assert_eq!(dst.maintenance_inventory().await?.physical_blobs, 1);
        let review = src
            .preview_replication(&mut dst, &n, &m, &s, &keys, 8)
            .await?;
        assert!(
            review
                .items
                .iter()
                .all(|i| i.action == ReplicationAction::IdenticalRetired)
        );
        Ok(())
    }
    #[tokio::test]
    async fn replication_conflicts_missing_history_and_duplicate_node_ids() -> Test {
        use ai_model_store::shared::{NodeRegistry, ReplicationAction};
        let a = setup()?;
        let b = setup()?;
        let na = setup()?;
        let nb = setup()?;
        let s = scope("a");
        let mut src = SharedCas::initialize(a.path()).await?;
        let mut dst = SharedCas::initialize(b.path()).await?;
        let n = NodeRegistry::initialize(na.path(), &src, &"a".repeat(64), 1, true)?;
        let m = NodeRegistry::initialize(nb.path(), &dst, &"b".repeat(64), 1, true)?;
        let k = key(Namespace::Attachment, "a");
        let z = key(Namespace::Revision, "z");
        src.put(
            &s,
            &k,
            &payload(b"one"),
            2,
            caps(),
            b"one".as_slice(),
            |_| true,
        )
        .await?;
        dst.put(
            &s,
            &k,
            &payload(b"two"),
            2,
            caps(),
            b"two".as_slice(),
            |_| true,
        )
        .await?;
        src.put(
            &s,
            &z,
            &payload(b"one"),
            2,
            caps(),
            b"one".as_slice(),
            |_| true,
        )
        .await?;
        src.retire(&s, &z, &payload(b"one"), 3, true).await?;
        let p = src
            .preview_replication(&mut dst, &n, &m, &s, &[k.clone(), z.clone()], 4)
            .await?;
        assert!(
            p.items
                .iter()
                .any(|i| i.action == ReplicationAction::IdentityConflict)
        );
        assert!(
            p.items
                .iter()
                .any(|i| i.action == ReplicationAction::MissingTombstone)
        );
        assert!(
            src.reconcile_retirements(&mut dst, &n, &m, &s, &p, true)
                .await
                .is_err()
        );
        let nc = setup()?;
        let duplicate = NodeRegistry::initialize(nc.path(), &dst, &"a".repeat(64), 1, true)?;
        assert!(
            src.preview_replication(&mut dst, &n, &duplicate, &s, &[k], 4)
                .await
                .is_err()
        );
        Ok(())
    }
    #[cfg(feature = "encrypted-backup-lab")]
    #[tokio::test]
    async fn storage_multi_authority_full_blocks_peer_only_tombstone() -> Test {
        use ai_model_store::shared::BackupKey;
        use zeroize::Zeroizing;
        let a = setup()?;
        let b = setup()?;
        let bundle = setup()?;
        let scratch = setup()?;
        let dst = setup()?;
        let s = scope("a");
        let mut primary = SharedCas::initialize(a.path()).await?;
        let mut peer = SharedCas::initialize(b.path()).await?;
        let k = key(Namespace::Attachment, "a");
        let p = payload(b"data");
        primary
            .put(&s, &k, &p, 1, caps(), b"data".as_slice(), |_| true)
            .await?;
        peer.put(&s, &k, &p, 1, caps(), b"data".as_slice(), |_| true)
            .await?;
        let key = BackupKey::from_key_material("key", Zeroizing::new([7; 32]))?;
        let plan = primary
            .preview_backup(2, 32 * 1024 * 1024, |_, _| true)
            .await?;
        primary
            .export_encrypted_backup(
                bundle.path(),
                &plan,
                &key,
                32 * 1024 * 1024,
                0,
                true,
                |_, _| true,
            )
            .await?;
        let first = primary
            .preview_multi_authority_restore(
                &mut [&mut peer],
                bundle.path(),
                scratch.path(),
                &key,
                32 * 1024 * 1024,
                true,
                |_, _| true,
            )
            .await?;
        assert!(first.all_known_tombstones_preserved);
        peer.retire(&s, &k, &p, 3, true).await?;
        let blocked = primary
            .preview_multi_authority_restore(
                &mut [&mut peer],
                bundle.path(),
                scratch.path(),
                &key,
                32 * 1024 * 1024,
                true,
                |_, _| true,
            )
            .await?;
        assert!(blocked.primary.authority.known_tombstones_preserved);
        assert!(!blocked.all_known_tombstones_preserved);
        assert!(
            primary
                .restore_encrypted_multi_authority(
                    &mut [&mut peer],
                    bundle.path(),
                    scratch.path(),
                    dst.path(),
                    &key,
                    &first,
                    32 * 1024 * 1024,
                    0,
                    true,
                    |_, _| true
                )
                .await
                .is_err()
        );
        assert!(!dst.path().join("index.sqlite").exists());
        Ok(())
    }
    #[cfg(feature = "encrypted-backup-lab")]
    #[tokio::test]
    async fn storage_multi_authority_delta_exact_review_and_restore() -> Test {
        use ai_model_store::shared::BackupKey;
        use zeroize::Zeroizing;
        let a = setup()?;
        let b = setup()?;
        let base = setup()?;
        let delta = setup()?;
        let scratch = setup()?;
        let dst = setup()?;
        let s = scope("a");
        let mut primary = SharedCas::initialize(a.path()).await?;
        let mut peer = SharedCas::initialize(b.path()).await?;
        let k = key(Namespace::Attachment, "a");
        let p = payload(b"data");
        primary
            .put(&s, &k, &p, 1, caps(), b"data".as_slice(), |_| true)
            .await?;
        let key = BackupKey::from_key_material("key", Zeroizing::new([7; 32]))?;
        let plan = primary
            .preview_backup(2, 32 * 1024 * 1024, |_, _| true)
            .await?;
        primary
            .export_encrypted_backup(
                base.path(),
                &plan,
                &key,
                32 * 1024 * 1024,
                0,
                true,
                |_, _| true,
            )
            .await?;
        let plan = primary
            .preview_encrypted_delta(base.path(), &key, &key, 3, 32 * 1024 * 1024, |_, _| true)
            .await?;
        primary
            .export_encrypted_delta(
                base.path(),
                delta.path(),
                scratch.path(),
                &key,
                &key,
                &plan,
                32 * 1024 * 1024,
                0,
                true,
                |_, _| true,
            )
            .await?;
        let review = primary
            .preview_multi_delta_authority_restore(
                &mut [&mut peer],
                base.path(),
                delta.path(),
                scratch.path(),
                &key,
                &key,
                32 * 1024 * 1024,
                true,
                |_, _| true,
            )
            .await?;
        assert!(review.all_known_tombstones_preserved);
        let mut restored = primary
            .restore_encrypted_delta_multi_authority(
                &mut [&mut peer],
                base.path(),
                delta.path(),
                scratch.path(),
                dst.path(),
                &key,
                &key,
                &review,
                32 * 1024 * 1024,
                0,
                true,
                |_, _| true,
            )
            .await?;
        assert_eq!(restored.reference(&s, &k).await?.payload, p);
        Ok(())
    }

    #[cfg(feature = "encrypted-backup-lab")]
    struct FixtureBackupBroker;
    #[cfg(feature = "encrypted-backup-lab")]
    impl ai_model_store::shared::BackupKeyBroker for FixtureBackupBroker {
        fn load(
            &mut self,
            id: &str,
            _purpose: ai_model_store::shared::BackupKeyPurpose,
        ) -> ai_model_store::Result<ai_model_store::shared::BackupKey> {
            let v = match id {
                "old" => 7,
                "new" => 8,
                _ => return Err(Error::Missing),
            };
            ai_model_store::shared::BackupKey::from_key_material(
                id,
                zeroize::Zeroizing::new([v; 32]),
            )
        }
    }
    #[cfg(feature = "encrypted-backup-lab")]
    #[tokio::test]
    async fn storage_managed_policy_dispatch_rotate_and_review_retention() -> Test {
        use ai_model_store::shared::{
            BackupJournal, BackupManager, BackupPolicySettings, BackupSchedule, ManagedBackupMode,
        };
        let d = setup()?;
        let jr = setup()?;
        let mr = setup()?;
        let parent = setup()?;
        let scratch = setup()?;
        let s = scope("a");
        let mut cas = SharedCas::initialize(d.path()).await?;
        let journal = BackupJournal::open(jr.path())?;
        let manager = BackupManager::open(mr.path())?;
        let settings = BackupPolicySettings {
            schedule: BackupSchedule {
                enabled: true,
                minute_utc: 0,
            },
            active_key_id: "old".into(),
            max_plaintext_bytes: 32 * 1024 * 1024,
            free_margin_bytes: 0,
            plaintext_scratch_authorized: true,
        };
        let p = manager.configure(
            &cas,
            &journal,
            parent.path(),
            scratch.path(),
            None,
            settings.clone(),
            1,
            true,
        )?;
        let k = key(Namespace::Attachment, "a");
        cas.put(
            &s,
            &k,
            &payload(b"data"),
            2,
            caps(),
            b"data".as_slice(),
            |_| true,
        )
        .await?;
        let mut broker = FixtureBackupBroker;
        let first = manager
            .dispatch(
                &mut cas,
                &journal,
                parent.path(),
                scratch.path(),
                &p,
                &journal.view()?,
                ManagedBackupMode::Full,
                &mut broker,
                3,
                || 4,
                true,
                |_, _| true,
            )
            .await?;
        assert!(first.journal.active.is_none());
        assert!(
            parent
                .path()
                .join(&first.directory_name)
                .join("manifest.enc")
                .exists()
        );
        drop(manager);
        let manager = BackupManager::open(mr.path())?;
        assert_eq!(manager.policy()?, Some(p.clone()));
        let mut settings = settings;
        settings.active_key_id = "new".into();
        let q = manager.configure(
            &cas,
            &journal,
            parent.path(),
            scratch.path(),
            Some(&p),
            settings,
            5,
            true,
        )?;
        let day = 86_400_000;
        let second = manager
            .dispatch(
                &mut cas,
                &journal,
                parent.path(),
                scratch.path(),
                &q,
                &journal.view()?,
                ManagedBackupMode::Differential {
                    base_run_id: first.run_id.clone(),
                },
                &mut broker,
                day + 1,
                || day + 2,
                true,
                |_, _| true,
            )
            .await?;
        assert!(
            parent
                .path()
                .join(&second.directory_name)
                .join("delta.enc")
                .exists()
        );
        let review = manager.review_retention(
            &cas,
            &journal,
            parent.path(),
            scratch.path(),
            &q,
            &mut broker,
            &[],
            day + 3,
            |_, _| true,
        )?;
        assert_eq!(review.verified_bundles, 2);
        assert_eq!(
            review.required_key_ids,
            vec!["new".to_owned(), "old".to_owned()]
        );
        assert!(!review.deletion_authorized);
        assert!(review.plan.candidates.is_empty());
        fs::create_dir(parent.path().join("unknown"))?;
        assert!(
            manager
                .review_retention(
                    &cas,
                    &journal,
                    parent.path(),
                    scratch.path(),
                    &q,
                    &mut broker,
                    &[],
                    day + 3,
                    |_, _| true
                )
                .is_err()
        );
        Ok(())
    }
    #[cfg(feature = "encrypted-backup-lab")]
    #[tokio::test]
    async fn storage_managed_policy_recovers_completed_files_after_receipt_failure() -> Test {
        use ai_model_store::shared::{
            BackupJournal, BackupManager, BackupPolicySettings, BackupSchedule, ManagedBackupMode,
        };
        let d = setup()?;
        let jr = setup()?;
        let mr = setup()?;
        let parent = setup()?;
        let scratch = setup()?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let journal = BackupJournal::open(jr.path())?;
        let manager = BackupManager::open(mr.path())?;
        let mut broker = FixtureBackupBroker;
        let settings = BackupPolicySettings {
            schedule: BackupSchedule {
                enabled: true,
                minute_utc: 0,
            },
            active_key_id: "old".into(),
            max_plaintext_bytes: 32 * 1024 * 1024,
            free_margin_bytes: 0,
            plaintext_scratch_authorized: true,
        };
        let p = manager.configure(
            &cas,
            &journal,
            parent.path(),
            scratch.path(),
            None,
            settings.clone(),
            1,
            true,
        )?;
        // Clock regression after the ciphertext is published refuses the receipt.
        assert!(
            manager
                .dispatch(
                    &mut cas,
                    &journal,
                    parent.path(),
                    scratch.path(),
                    &p,
                    &journal.view()?,
                    ManagedBackupMode::Full,
                    &mut broker,
                    2,
                    || 1,
                    true,
                    |_, _| true
                )
                .await
                .is_err()
        );
        let pending = journal.view()?;
        let r = pending.active.as_ref().ok_or("claim")?;
        assert!(
            parent
                .path()
                .join(format!("backup-{}", r.run_id))
                .join("manifest.enc")
                .exists()
        );
        assert!(
            manager
                .configure(
                    &cas,
                    &journal,
                    parent.path(),
                    scratch.path(),
                    Some(&p),
                    settings,
                    3,
                    true
                )
                .is_err()
        );
        drop(manager);
        let manager = BackupManager::open(mr.path())?;
        let done = manager
            .recover_completed(
                &mut cas,
                &journal,
                parent.path(),
                scratch.path(),
                &p,
                &pending,
                &mut broker,
                3,
                true,
                |_, _| true,
            )
            .await?;
        assert!(done.journal.active.is_none());
        Ok(())
    }

    #[cfg(feature = "encrypted-backup-lab")]
    #[tokio::test]
    async fn storage_managed_rotation_archives_only_reviewed_candidates_and_keeps_keys() -> Test {
        use ai_model_store::shared::{
            BackupJournal, BackupManager, BackupPolicySettings, BackupRunState, BackupSchedule,
            ManagedBackupMode,
        };
        let d = setup()?;
        let jr = setup()?;
        let mr = setup()?;
        let parent = setup()?;
        let scratch = setup()?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let journal = BackupJournal::open(jr.path())?;
        let manager = BackupManager::open(mr.path())?;
        let mut broker = FixtureBackupBroker;
        let settings = BackupPolicySettings {
            schedule: BackupSchedule {
                enabled: true,
                minute_utc: 0,
            },
            active_key_id: "old".into(),
            max_plaintext_bytes: 32 * 1024 * 1024,
            free_margin_bytes: 0,
            plaintext_scratch_authorized: true,
        };
        let p = manager.configure(
            &cas,
            &journal,
            parent.path(),
            scratch.path(),
            None,
            settings,
            1,
            true,
        )?;
        let day = 86_400_000;
        for i in 0..10_u64 {
            manager
                .dispatch(
                    &mut cas,
                    &journal,
                    parent.path(),
                    scratch.path(),
                    &p,
                    &journal.view()?,
                    ManagedBackupMode::Full,
                    &mut broker,
                    i * day + 2,
                    || i * day + 3,
                    true,
                    |_, _| true,
                )
                .await?;
        }
        let review = manager.review_retention(
            &cas,
            &journal,
            parent.path(),
            scratch.path(),
            &p,
            &mut broker,
            &[],
            10 * day,
            |_, _| true,
        )?;
        let bundle = review.plan.candidates.first().ok_or("candidate")?.clone();
        assert!(
            manager
                .archive_backup(
                    &cas,
                    &journal,
                    parent.path(),
                    scratch.path(),
                    &p,
                    &review,
                    &bundle,
                    &mut broker,
                    &[],
                    false,
                    |_, _| true
                )
                .is_err()
        );
        let receipt = manager.archive_backup(
            &cas,
            &journal,
            parent.path(),
            scratch.path(),
            &p,
            &review,
            &bundle,
            &mut broker,
            &[],
            true,
            |_, _| true,
        )?;
        assert!(!receipt.physical_deletion_performed);
        assert!(
            parent
                .path()
                .join(format!("retired-{}", receipt.run_id))
                .exists()
        );
        let after = manager.review_retention(
            &cas,
            &journal,
            parent.path(),
            scratch.path(),
            &p,
            &mut broker,
            &[],
            10 * day,
            |_, _| true,
        )?;
        assert_eq!(after.verified_bundles, 9);
        assert!(after.archived_bundles.contains(&bundle));
        let dep = manager.review_key_dependency(&journal, &p, "old")?;
        assert!(dep.required_by_journal && !dep.destruction_authorized);
        assert!(dep.direct_runs.contains(&receipt.run_id));
        assert!(
            manager
                .archive_backup(
                    &cas,
                    &journal,
                    parent.path(),
                    scratch.path(),
                    &p,
                    &review,
                    &bundle,
                    &mut broker,
                    &[],
                    true,
                    |_, _| true
                )
                .is_err()
        );
        manager.reactivate_backup(
            &cas,
            &journal,
            parent.path(),
            scratch.path(),
            &p,
            &after,
            &bundle,
            &mut broker,
            &[],
            true,
            |_, _| true,
        )?;
        assert_eq!(
            manager
                .review_retention(
                    &cas,
                    &journal,
                    parent.path(),
                    scratch.path(),
                    &p,
                    &mut broker,
                    &[],
                    10 * day,
                    |_, _| true
                )?
                .verified_bundles,
            10
        );
        assert!(
            journal
                .view()?
                .runs
                .iter()
                .all(|r| matches!(&r.state, BackupRunState::Verified { .. }))
        );
        Ok(())
    }

    #[cfg(feature = "encrypted-backup-lab")]
    #[tokio::test]
    async fn storage_managed_purge_requires_archive_and_preserves_receipts() -> Test {
        use ai_model_store::shared::{
            BackupJournal, BackupManager, BackupPolicySettings, BackupSchedule, ManagedBackupMode,
        };
        let d = setup()?;
        let jr = setup()?;
        let mr = setup()?;
        let parent = setup()?;
        let scratch = setup()?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let journal = BackupJournal::open(jr.path())?;
        let manager = BackupManager::open(mr.path())?;
        let mut broker = FixtureBackupBroker;
        let settings = BackupPolicySettings {
            schedule: BackupSchedule {
                enabled: true,
                minute_utc: 0,
            },
            active_key_id: "old".into(),
            max_plaintext_bytes: 32 * 1024 * 1024,
            free_margin_bytes: 0,
            plaintext_scratch_authorized: true,
        };
        let p = manager.configure(
            &cas,
            &journal,
            parent.path(),
            scratch.path(),
            None,
            settings,
            1,
            true,
        )?;
        let day = 86_400_000;
        for i in 0..10_u64 {
            manager
                .dispatch(
                    &mut cas,
                    &journal,
                    parent.path(),
                    scratch.path(),
                    &p,
                    &journal.view()?,
                    ManagedBackupMode::Full,
                    &mut broker,
                    i * day + 2,
                    || i * day + 3,
                    true,
                    |_, _| true,
                )
                .await?;
        }
        let at = 10 * day;
        let review = manager.review_retention(
            &cas,
            &journal,
            parent.path(),
            scratch.path(),
            &p,
            &mut broker,
            &[],
            at,
            |_, _| true,
        )?;
        let bundle = review.plan.candidates.first().ok_or("candidate")?.clone();
        assert!(
            manager
                .preview_backup_purge(
                    &cas,
                    &journal,
                    parent.path(),
                    scratch.path(),
                    &p,
                    &review,
                    &bundle,
                    &mut broker,
                    &[],
                    |_, _| true
                )
                .is_err()
        );
        manager.archive_backup(
            &cas,
            &journal,
            parent.path(),
            scratch.path(),
            &p,
            &review,
            &bundle,
            &mut broker,
            &[],
            true,
            |_, _| true,
        )?;
        let holds = [bundle.clone()];
        let held = manager.review_retention(
            &cas,
            &journal,
            parent.path(),
            scratch.path(),
            &p,
            &mut broker,
            &holds,
            at,
            |_, _| true,
        )?;
        assert!(
            manager
                .preview_backup_purge(
                    &cas,
                    &journal,
                    parent.path(),
                    scratch.path(),
                    &p,
                    &held,
                    &bundle,
                    &mut broker,
                    &holds,
                    |_, _| true
                )
                .is_err()
        );
        let review = manager.review_retention(
            &cas,
            &journal,
            parent.path(),
            scratch.path(),
            &p,
            &mut broker,
            &[],
            at,
            |_, _| true,
        )?;
        let plan = manager.preview_backup_purge(
            &cas,
            &journal,
            parent.path(),
            scratch.path(),
            &p,
            &review,
            &bundle,
            &mut broker,
            &[],
            |_, _| true,
        )?;
        assert!(plan.total_bytes > 0);
        let before = journal.view()?;
        assert!(
            manager
                .purge_archived_backup(
                    &cas,
                    &journal,
                    parent.path(),
                    scratch.path(),
                    &p,
                    &review,
                    &plan,
                    &mut broker,
                    &[],
                    at,
                    false,
                    |_, _| true
                )
                .is_err()
        );
        // Stop immediately after the intent is written, before unlink.
        let intent = mr.path().join(format!("purge-{}.json", plan.run_id));
        let result = manager.purge_archived_backup(
            &cas,
            &journal,
            parent.path(),
            scratch.path(),
            &p,
            &review,
            &plan,
            &mut broker,
            &[],
            at,
            true,
            |_, _| !intent.exists(),
        );
        assert!(matches!(result, Err(Error::Cancelled)));
        assert_eq!(manager.pending_backup_purge()?, Some(plan.clone()));
        assert!(matches!(
            manager.review_retention(
                &cas,
                &journal,
                parent.path(),
                scratch.path(),
                &p,
                &mut broker,
                &[],
                at,
                |_, _| true
            ),
            Err(Error::Busy)
        ));
        // Simulate one completed unlink followed by an interrupted process.
        let archived = parent.path().join(format!("retired-{}", plan.run_id));
        let first = plan
            .files
            .iter()
            .find(|f| f.name.starts_with("object-"))
            .ok_or("object")?;
        fs::remove_file(archived.join(&first.name))?;
        fs::write(archived.join("unknown"), b"must preserve")?;
        drop(manager);
        let manager = BackupManager::open(mr.path())?;
        assert!(
            manager
                .resume_backup_purge(
                    &cas,
                    &journal,
                    parent.path(),
                    scratch.path(),
                    &p,
                    &plan,
                    at,
                    true,
                    |_, _| true
                )
                .is_err()
        );
        assert!(archived.join("unknown").exists());
        fs::remove_file(archived.join("unknown"))?;
        let receipt = manager.resume_backup_purge(
            &cas,
            &journal,
            parent.path(),
            scratch.path(),
            &p,
            &plan,
            at,
            true,
            |_, _| true,
        )?;
        assert!(!receipt.secure_erasure_claimed);
        assert_eq!(journal.view()?, before);
        assert!(
            !parent
                .path()
                .join(format!("retired-{}", plan.run_id))
                .exists()
        );
        drop(manager);
        let manager = BackupManager::open(mr.path())?;
        let after = manager.review_retention(
            &cas,
            &journal,
            parent.path(),
            scratch.path(),
            &p,
            &mut broker,
            &[],
            at,
            |_, _| true,
        )?;
        assert_eq!(after.purged_bundles, vec![bundle]);
        assert!(manager.pending_backup_purge()?.is_none());
        assert_eq!(
            manager.resume_backup_purge(
                &cas,
                &journal,
                parent.path(),
                scratch.path(),
                &p,
                &plan,
                at,
                true,
                |_, _| true
            )?,
            receipt
        );
        assert!(
            manager
                .review_key_dependency(&journal, &p, "old")?
                .required_by_journal
        );
        Ok(())
    }
    #[cfg(feature = "encrypted-backup-lab")]
    #[tokio::test]
    async fn storage_key_recovery_capsule_authenticates_and_restores_opaque_key() -> Test {
        use ai_model_store::shared::BackupKey;
        use zeroize::Zeroizing;
        let d = setup()?;
        let bundle = setup()?;
        let capsule = setup()?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let key = BackupKey::from_key_material("backup-key", Zeroizing::new([7; 32]))?;
        let wrap = BackupKey::from_key_material("offline-key", Zeroizing::new([8; 32]))?;
        let wrong = BackupKey::from_key_material("offline-key", Zeroizing::new([9; 32]))?;
        let plan = cas.preview_backup(1, 32 * 1024 * 1024, |_, _| true).await?;
        cas.export_encrypted_backup(
            bundle.path(),
            &plan,
            &key,
            32 * 1024 * 1024,
            0,
            true,
            |_, _| true,
        )
        .await?;
        assert!(
            key.export_recovery_capsule(capsule.path(), &wrap, false)
                .is_err()
        );
        assert!(
            key.export_recovery_capsule(capsule.path(), &key, true)
                .is_err()
        );
        let receipt = key.export_recovery_capsule(capsule.path(), &wrap, true)?;
        drop(key);
        let receipt: ai_model_store::shared::KeyRecoveryReceipt =
            serde_json::from_slice(&serde_json::to_vec(&receipt)?)?;
        assert!(!receipt.key_material_exposed);
        assert!(BackupKey::recover_capsule(capsule.path(), &wrong, &receipt, true).is_err());
        let recovered = BackupKey::recover_capsule(capsule.path(), &wrap, &receipt, true)?;
        assert_eq!(
            SharedCas::verify_encrypted_backup(
                bundle.path(),
                &recovered,
                32 * 1024 * 1024,
                |_, _| true
            )?
            .logical_plan_sha256,
            plan.plan_sha256
        );
        let path = capsule.path().join("recovery.enc");
        let mut raw = fs::read(&path)?;
        raw[35] ^= 1;
        fs::write(path, raw)?;
        assert!(BackupKey::recover_capsule(capsule.path(), &wrap, &receipt, true).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn lease_receipt_cannot_target_an_identical_lease_in_another_scope() -> Test {
        let d = setup()?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let a = scope("a");
        let b = scope("b");
        let k = key(Namespace::Attachment, "same");
        let p = payload(b"data");
        cas.put(&a, &k, &p, 1, caps(), b"data".as_slice(), |_| true)
            .await?;
        cas.put(&b, &k, &p, 1, caps(), b"data".as_slice(), |_| true)
            .await?;
        let la = cas.acquire(&a, &k, "same", 2).await?;
        let lb = cas.acquire(&b, &k, "same", 2).await?;
        assert!(matches!(
            cas.release(&b, &la, 3, true).await,
            Err(Error::Stale)
        ));
        assert!(matches!(
            cas.retire(&b, &k, &p, 3, true).await,
            Err(Error::Busy)
        ));
        assert!(matches!(
            cas.put(&a, &k, &p, 4, caps(), b"data".as_slice(), |_| true)
                .await,
            Err(Error::Stale)
        ));
        cas.release(&a, &la, 3, true).await?;
        cas.release(&b, &lb, 3, true).await?;
        assert_eq!(cas.maintenance_inventory().await?.active_leases, 0);
        Ok(())
    }
    #[tokio::test]
    async fn root_lock_and_wrong_schema_reject() -> Test {
        let d = setup()?;
        let cas = SharedCas::initialize(d.path()).await?;
        assert!(matches!(SharedCas::open(d.path()).await, Err(Error::Busy)));
        cas.close().await?;
        assert!(SharedCas::initialize(d.path()).await.is_err());
        let other = setup()?;
        let legacy = Store::open(other.path())?;
        drop(legacy);
        assert!(SharedCas::open(other.path()).await.is_err());
        Ok(())
    }
    #[tokio::test]
    async fn reservations_persist_account_for_other_writes_and_consume_atomically() -> Test {
        let d = setup()?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let s = scope("a");
        let k = key(Namespace::Artifact, "reserved");
        let p = payload(b"data");
        let mut l = caps();
        l.max_library_bytes = 7;
        let res = cas.reserve(&s, &k, "r", &p, 1, l).await?;
        assert!(matches!(
            cas.put(&s, &k, &p, 2, l, b"data".as_slice(), |_| true)
                .await,
            Err(Error::Busy)
        ));
        assert!(matches!(
            cas.put(
                &scope("b"),
                &key(Namespace::Attachment, "other"),
                &p,
                2,
                l,
                b"data".as_slice(),
                |_| true
            )
            .await,
            Err(Error::Quota)
        ));
        cas.close().await?;
        let mut cas = SharedCas::open(d.path()).await?;
        assert_eq!(cas.reservation_usage().await?.bytes, 4);
        assert!(matches!(
            cas.reserved_put(&s, &res, 2, l, b"nope".as_slice(), |_| true)
                .await,
            Err(Error::Integrity)
        ));
        assert_eq!(cas.reservation_usage().await?.active, 1);
        cas.reserved_put(&s, &res, 3, l, b"data".as_slice(), |_| true)
            .await?;
        assert_eq!(cas.reservation_usage().await?.active, 0);
        assert!(matches!(
            cas.cancel_reservation(&s, &res, 4, true).await,
            Err(Error::Stale)
        ));
        assert_eq!(cas.reference(&s, &k).await?.payload, p);
        Ok(())
    }
    #[tokio::test]
    async fn reservation_cancel_exact_scope_tombstone() -> Test {
        let d = setup()?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let a = scope("a");
        let b = scope("b");
        let k = key(Namespace::Revision, "r");
        let p = payload(b"data");
        let ra = cas.reserve(&a, &k, "id", &p, 1, caps()).await?;
        let rb = cas.reserve(&b, &k, "id", &p, 1, caps()).await?;
        assert!(matches!(
            cas.cancel_reservation(&b, &ra, 2, true).await,
            Err(Error::Stale)
        ));
        assert!(matches!(
            cas.cancel_reservation(&a, &ra, 2, false).await,
            Err(Error::State)
        ));
        cas.cancel_reservation(&a, &ra, 2, true).await?;
        assert!(matches!(
            cas.reserve(&a, &k, "id", &p, 3, caps()).await,
            Err(Error::Exists)
        ));
        cas.cancel_reservation(&b, &rb, 3, true).await?;
        assert_eq!(cas.reservation_usage().await?.bytes, 0);
        Ok(())
    }
    #[tokio::test]
    async fn grace_survives_reopen_and_new_references_reset_mark() -> Test {
        use ai_model_store::shared::{CandidateKind, GRACE_MS};
        let d = setup()?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let s = scope("a");
        let k = key(Namespace::Model, "a");
        let p = payload(b"weights");
        cas.put(&s, &k, &p, 1, caps(), b"weights".as_slice(), |_| true)
            .await?;
        let l = cas.acquire(&s, &k, "lease", 2).await?;
        assert_eq!(cas.cleanup_mark(3).await?.waiting, 0);
        cas.release(&s, &l, 4, true).await?;
        cas.retire(&s, &k, &p, 5, true).await?;
        let plan = cas.cleanup_mark(10).await?;
        assert_eq!(plan.next_wall_ms, Some(10 + GRACE_MS));
        assert!(plan.eligible.is_empty());
        cas.close().await?;
        let mut cas = SharedCas::open(d.path()).await?;
        let plan = cas.cleanup_mark(10 + GRACE_MS).await?;
        assert_eq!(plan.eligible[0].kind, CandidateKind::RetiredOnly);
        assert!(!plan.deletion_authorized);
        assert_eq!(plan.eligible_bytes, p.bytes);
        let b = key(Namespace::Attachment, "b");
        let n = 10 + GRACE_MS;
        cas.put(&s, &b, &p, n, caps(), b"weights".as_slice(), |_| true)
            .await?;
        cas.retire(&s, &b, &p, n + 1, true).await?;
        assert!(cas.cleanup_mark(n + 2).await?.eligible.is_empty());
        assert_eq!(cas.maintenance_inventory().await?.physical_blobs, 1);
        Ok(())
    }
    #[tokio::test]
    async fn rollback_clears_grace_and_corrupt_candidate_blocks_preview() -> Test {
        use ai_model_store::shared::GRACE_MS;
        let d = setup()?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let s = scope("a");
        let k = key(Namespace::Model, "a");
        let p = payload(b"data");
        cas.put(&s, &k, &p, 1, caps(), b"data".as_slice(), |_| true)
            .await?;
        cas.retire(&s, &k, &p, 2, true).await?;
        cas.cleanup_mark(10).await?;
        assert!(matches!(cas.cleanup_mark(9).await, Err(Error::Stale)));
        assert!(cas.cleanup_mark(10 + GRACE_MS).await?.eligible.is_empty());
        fs::write(
            d.path().join("blobs").join(&p.sha256[..2]).join(&p.sha256),
            b"bad!",
        )?;
        assert!(matches!(
            cas.cleanup_mark(10 + 2 * GRACE_MS).await,
            Err(Error::Integrity)
        ));
        Ok(())
    }
    #[tokio::test]
    async fn orphan_reservation_resets_grace_without_deletion() -> Test {
        use ai_model_store::shared::{CandidateKind, GRACE_MS};
        let d = setup()?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let p = payload(b"data");
        let dir = d.path().join("blobs").join(&p.sha256[..2]);
        fs::create_dir(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        }
        fs::write(dir.join(&p.sha256), b"data")?;
        cas.cleanup_mark(1).await?;
        assert_eq!(
            cas.cleanup_mark(1 + GRACE_MS).await?.eligible[0].kind,
            CandidateKind::Unregistered
        );
        let s = scope("a");
        let k = key(Namespace::Artifact, "x");
        let r = cas.reserve(&s, &k, "r", &p, 2 + GRACE_MS, caps()).await?;
        assert_eq!(cas.cleanup_mark(2 + GRACE_MS).await?.waiting, 0);
        cas.cancel_reservation(&s, &r, 3 + GRACE_MS, true).await?;
        assert!(cas.cleanup_mark(3 + GRACE_MS).await?.eligible.is_empty());
        assert!(dir.join(&p.sha256).exists());
        Ok(())
    }
    #[tokio::test]
    async fn future_retirement_and_cancelled_scan_do_not_advance_grace() -> Test {
        use ai_model_store::shared::GRACE_MS;
        let d = setup()?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let s = scope("a");
        let k = key(Namespace::Model, "a");
        let p = payload(b"data");
        cas.put(&s, &k, &p, 1, caps(), b"data".as_slice(), |_| true)
            .await?;
        cas.retire(&s, &k, &p, 100, true).await?;
        assert_eq!(cas.cleanup_mark(50).await?.waiting, 0);
        cas.cleanup_mark(100).await?;
        assert!(matches!(
            cas.cleanup_mark_cancellable(100 + GRACE_MS, |_, _| false)
                .await,
            Err(Error::Cancelled)
        ));
        assert!(cas.cleanup_mark(100 + GRACE_MS).await?.eligible.is_empty());
        assert_eq!(
            cas.cleanup_mark(100 + 2 * GRACE_MS).await?.eligible.len(),
            1
        );
        Ok(())
    }
    #[tokio::test]
    async fn explicit_upgrade_v1_preserves_ref_and_starts_empty_marks() -> Test {
        use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
        let d = setup()?;
        fs::create_dir(d.path().join("blobs"))?;
        fs::create_dir(d.path().join("staging"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for n in ["blobs", "staging"] {
                fs::set_permissions(d.path().join(n), fs::Permissions::from_mode(0o700))?;
            }
        }
        let opts = SqliteConnectOptions::new()
            .filename(d.path().join("index.sqlite"))
            .create_if_missing(true)
            .foreign_keys(true);
        let mut conn = SqliteConnection::connect_with(&opts).await?;
        sqlx::raw_sql(include_str!("../../persistence/labs/f03/shared_cas.sql"))
            .execute(&mut conn)
            .await?;
        let p = payload(b"data");
        let s = scope("a");
        let k = key(Namespace::Artifact, "a");
        sqlx::query("INSERT INTO cas_blob VALUES(?,?,1)")
            .bind(&p.sha256)
            .bind(4_i64)
            .execute(&mut conn)
            .await?;
        sqlx::query("INSERT INTO cas_ref VALUES(?,'artifact','a',?,1,NULL)")
            .bind(serde_json::to_string(&s)?)
            .bind(&p.sha256)
            .execute(&mut conn)
            .await?;
        conn.close().await?;
        assert!(matches!(
            SharedCas::open(d.path()).await,
            Err(Error::Schema)
        ));
        let mut cas = SharedCas::upgrade_v1(d.path()).await?;
        assert_eq!(cas.reference(&s, &k).await?.payload, p);
        assert_eq!(cas.reservation_usage().await?.active, 0);
        assert!(matches!(cas.cleanup_mark(100).await, Err(Error::Integrity)));
        assert_eq!(
            cas.maintenance_inventory()
                .await?
                .missing_or_wrong_size
                .len(),
            1
        );
        Ok(())
    }

    #[tokio::test]
    async fn missing_blob_repair_is_explicit_and_preserves_reference() -> Test {
        use ai_model_store::shared::Phase;
        let d = setup()?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let s = scope("a");
        let k = key(Namespace::Model, "a");
        let p = payload(b"data");
        cas.put(&s, &k, &p, 1, caps(), b"data".as_slice(), |_| true)
            .await?;
        fs::remove_file(d.path().join("blobs").join(&p.sha256[..2]).join(&p.sha256))?;
        assert!(
            cas.prepare_repair(&scope("wrong"), &k, "wrong", 2, 100, true)
                .await
                .is_err()
        );
        let op = cas.prepare_repair(&s, &k, "repair", 2, 100, true).await?;
        assert!(op.old.is_none());
        assert!(matches!(cas.read_verified(&s, &k).await, Err(Error::Busy)));
        assert!(matches!(
            cas.stage_repair(&op, 3, caps(), b"bad!".as_slice(), |_| true)
                .await,
            Err(Error::Integrity)
        ));
        cas.stage_repair(&op, 3, caps(), b"data".as_slice(), |_| true)
            .await?;
        cas.close().await?;
        let mut cas = SharedCas::open(d.path()).await?;
        assert_eq!(
            cas.recovery_page(None, 64, true).await?.operations,
            vec![op.clone()]
        );
        assert!(matches!(
            cas.finish_repair(&op, 4, false).await,
            Err(Error::State)
        ));
        assert_eq!(
            cas.finish_repair(&op, 4, true).await?.phase,
            Phase::Completed
        );
        let mut b = Vec::new();
        cas.read_verified(&s, &k).await?.read_to_end(&mut b)?;
        assert_eq!(b, b"data");
        assert_eq!(cas.reference(&s, &k).await?.created_ms, 1);
        assert!(
            cas.recovery_page(None, 64, true)
                .await?
                .operations
                .is_empty()
        );
        Ok(())
    }
    #[tokio::test]
    async fn corrupt_repair_resumes_after_quarantine_and_retains_original() -> Test {
        use ai_model_store::shared::Phase;
        let d = setup()?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let s = scope("a");
        let k = key(Namespace::Attachment, "a");
        let p = payload(b"data");
        cas.put(&s, &k, &p, 1, caps(), b"data".as_slice(), |_| true)
            .await?;
        let l = cas.acquire(&s, &k, "l", 2).await?;
        let path = d.path().join("blobs").join(&p.sha256[..2]).join(&p.sha256);
        fs::write(&path, b"bad!")?;
        assert!(matches!(
            cas.prepare_repair(&s, &k, "fix", 3, 100, true).await,
            Err(Error::Busy)
        ));
        cas.release(&s, &l, 4, true).await?;
        let op = cas.prepare_repair(&s, &k, "fix", 5, 100, true).await?;
        assert_eq!(op.old, Some(payload(b"bad!")));
        cas.stage_repair(&op, 5, caps(), b"data".as_slice(), |_| true)
            .await?;
        let old = d
            .path()
            .join("staging")
            .join(format!("recovery-{}.old", sha(b"fix")));
        fs::rename(&path, &old)?; // fixture: crash immediately after quarantine
        cas.close().await?;
        let mut cas = SharedCas::open(d.path()).await?;
        assert_eq!(
            cas.finish_repair(&op, 6, true).await?.phase,
            Phase::Completed
        );
        assert_eq!(fs::read(old)?, b"bad!");
        assert_eq!(fs::read(path)?, b"data");
        assert_eq!(cas.maintenance_inventory().await?.staging_bytes, 4);
        Ok(())
    }
    fn orphan(
        root: &Path,
        b: &[u8],
    ) -> Result<(Payload, std::path::PathBuf), Box<dyn std::error::Error>> {
        let p = payload(b);
        let dir = root.join("blobs").join(&p.sha256[..2]);
        fs::create_dir(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        }
        let path = dir.join(&p.sha256);
        fs::write(&path, b)?;
        Ok((p, path))
    }
    #[tokio::test]
    async fn orphan_quarantine_restore_resets_grace_and_blocks_admission() -> Test {
        use ai_model_store::shared::{GRACE_MS, Phase};
        let d = setup()?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let (p, path) = orphan(d.path(), b"orphan")?;
        cas.cleanup_mark(1).await?;
        let plan = cas.cleanup_mark(1 + GRACE_MS).await?;
        assert!(matches!(
            cas.prepare_orphan(&plan, &p.sha256, "sweep", false).await,
            Err(Error::State)
        ));
        let op = cas.prepare_orphan(&plan, &p.sha256, "sweep", true).await?;
        let s = scope("a");
        let k = key(Namespace::Artifact, "a");
        assert!(matches!(
            cas.put(
                &s,
                &k,
                &p,
                2 + GRACE_MS,
                caps(),
                b"orphan".as_slice(),
                |_| true
            )
            .await,
            Err(Error::Busy)
        ));
        assert!(matches!(
            cas.reserve(&s, &k, "r", &p, 2 + GRACE_MS, caps()).await,
            Err(Error::Busy)
        ));
        let o = cas.quarantine_orphan(&op, 2 + GRACE_MS, true).await?;
        assert_eq!(o.phase, Phase::Quarantined);
        assert!(!path.exists());
        assert_eq!(
            cas.restore_orphan(&o, 3 + GRACE_MS, true).await?.phase,
            Phase::Restored
        );
        assert_eq!(fs::read(path)?, b"orphan");
        assert!(cas.cleanup_mark(3 + GRACE_MS).await?.eligible.is_empty());
        Ok(())
    }
    #[tokio::test]
    async fn purge_intent_can_resume_after_unlink_without_claiming_secure_erase() -> Test {
        use ai_model_store::shared::{GRACE_MS, Phase};
        use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
        let d = setup()?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let (p, path) = orphan(d.path(), b"orphan")?;
        cas.cleanup_mark(1).await?;
        let plan = cas.cleanup_mark(1 + GRACE_MS).await?;
        let op = cas.prepare_orphan(&plan, &p.sha256, "purge", true).await?;
        let q = cas.quarantine_orphan(&op, 2 + GRACE_MS, true).await?;
        assert!(matches!(
            cas.purge_orphan(&q, 3 + GRACE_MS, false).await,
            Err(Error::State)
        ));
        cas.close().await?;
        let mut conn = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(d.path().join("index.sqlite"))
                .foreign_keys(true),
        )
        .await?;
        sqlx::query("UPDATE cas_recovery SET phase='purge_intent',updated_ms=? WHERE id='purge'")
            .bind((3 + GRACE_MS) as i64)
            .execute(&mut conn)
            .await?;
        conn.close().await?;
        fs::remove_file(
            d.path()
                .join("staging")
                .join(format!("recovery-{}.old", sha(b"purge"))),
        )?;
        let mut cas = SharedCas::open(d.path()).await?;
        let o = cas.recovery_operation("purge").await?;
        assert_eq!(o.phase, Phase::PurgeIntent);
        assert_eq!(
            cas.purge_orphan(&o, 4 + GRACE_MS, true).await?.phase,
            Phase::Completed
        );
        assert!(!path.exists());
        assert_eq!(cas.maintenance_inventory().await?.staging_bytes, 0);
        Ok(())
    }
    #[tokio::test]
    async fn retired_registered_blob_is_never_an_orphan_purge_candidate() -> Test {
        use ai_model_store::shared::GRACE_MS;
        let d = setup()?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let s = scope("a");
        let k = key(Namespace::Model, "a");
        let p = payload(b"data");
        cas.put(&s, &k, &p, 1, caps(), b"data".as_slice(), |_| true)
            .await?;
        cas.retire(&s, &k, &p, 2, true).await?;
        cas.cleanup_mark(3).await?;
        let plan = cas.cleanup_mark(3 + GRACE_MS).await?;
        assert_eq!(plan.eligible.len(), 1);
        assert!(matches!(
            cas.prepare_orphan(&plan, &p.sha256, "no", true).await,
            Err(Error::State)
        ));
        assert_eq!(cas.maintenance_inventory().await?.physical_blobs, 1);
        Ok(())
    }

    #[tokio::test]
    async fn registered_gc_purge_preserves_tombstones_and_fences_hash() -> Test {
        use ai_model_store::shared::{GRACE_MS, Phase};
        let d = setup()?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let a = scope("a");
        let b = scope("b");
        let k = key(Namespace::Model, "a");
        let p = payload(b"data");
        cas.put(&a, &k, &p, 1, caps(), b"data".as_slice(), |_| true)
            .await?;
        cas.put(&b, &k, &p, 2, caps(), b"data".as_slice(), |_| true)
            .await?;
        cas.retire(&a, &k, &p, 3, true).await?;
        assert!(cas.cleanup_mark(4).await?.eligible.is_empty());
        let l = cas.acquire(&b, &k, "lease", 5).await?;
        assert!(matches!(
            cas.retire(&b, &k, &p, 6, true).await,
            Err(Error::Busy)
        ));
        cas.release(&b, &l, 7, true).await?;
        cas.retire(&b, &k, &p, 8, true).await?;
        cas.cleanup_mark(9).await?;
        let now = 9 + GRACE_MS;
        let plan = cas.cleanup_mark(now).await?;
        assert!(matches!(
            cas.prepare_retired(&plan, &p.sha256, "gc", false).await,
            Err(Error::State)
        ));
        let o = cas.prepare_retired(&plan, &p.sha256, "gc", true).await?;
        assert!(matches!(
            cas.quarantine_orphan(&o, now, true).await,
            Err(Error::State)
        ));
        let new = key(Namespace::Attachment, "new");
        assert!(matches!(
            cas.put(&a, &new, &p, now, caps(), b"data".as_slice(), |_| true)
                .await,
            Err(Error::Busy)
        ));
        assert!(matches!(
            cas.reserve(&a, &new, "r", &p, now, caps()).await,
            Err(Error::Busy)
        ));
        let q = cas.quarantine_retired(&o, now + 1, true).await?;
        assert_eq!(
            cas.maintenance_inventory().await?.pending_retirements,
            vec![p.clone()]
        );
        assert!(matches!(
            cas.purge_retired(&q, now + 2, false).await,
            Err(Error::State)
        ));
        let done = cas.purge_retired(&q, now + 2, true).await?;
        assert_eq!(done.phase, Phase::Completed);
        cas.close().await?;
        let mut cas = SharedCas::open(d.path()).await?;
        let inv = cas.maintenance_inventory().await?;
        assert_eq!(inv.purged_blobs, vec![p.clone()]);
        assert_eq!(
            (
                inv.physical_blobs,
                inv.registered_blobs,
                inv.retired_refs,
                inv.staging_bytes
            ),
            (0, 1, 2, 0)
        );
        assert!(inv.missing_or_wrong_size.is_empty());
        assert_eq!(cas.reference(&a, &k).await?.retired_ms, Some(3));
        assert_eq!(cas.reference(&b, &k).await?.retired_ms, Some(8));
        assert!(cas.cleanup_mark(now + 3).await?.eligible.is_empty());
        assert!(matches!(
            cas.put(&a, &new, &p, now + 3, caps(), b"data".as_slice(), |_| true)
                .await,
            Err(Error::State)
        ));
        assert!(matches!(
            cas.reserve(&b, &new, "r", &p, now + 3, caps()).await,
            Err(Error::State)
        ));
        assert!(cas.read_verified(&a, &k).await.is_err());
        Ok(())
    }
    #[tokio::test]
    async fn registered_gc_restore_and_cancel_require_fresh_grace() -> Test {
        use ai_model_store::shared::{GRACE_MS, Phase};
        let d = setup()?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let s = scope("a");
        let k = key(Namespace::Artifact, "a");
        let p = payload(b"data");
        cas.put(&s, &k, &p, 1, caps(), b"data".as_slice(), |_| true)
            .await?;
        cas.retire(&s, &k, &p, 2, true).await?;
        cas.cleanup_mark(3).await?;
        let now = 3 + GRACE_MS;
        let plan = cas.cleanup_mark(now).await?;
        let o = cas
            .prepare_retired(&plan, &p.sha256, "cancel", true)
            .await?;
        assert_eq!(
            cas.cancel_recovery(&o, now + 1, true).await?.phase,
            Phase::Cancelled
        );
        assert!(cas.cleanup_mark(now + 1).await?.eligible.is_empty());
        let later = now + 1 + GRACE_MS;
        let plan = cas.cleanup_mark(later).await?;
        let o = cas
            .prepare_retired(&plan, &p.sha256, "restore", true)
            .await?;
        let q = cas.quarantine_retired(&o, later + 1, true).await?;
        assert_eq!(
            cas.restore_retired(&q, later + 2, true).await?.phase,
            Phase::Restored
        );
        assert!(cas.cleanup_mark(later + 2).await?.eligible.is_empty());
        assert_eq!(cas.reference(&s, &k).await?.retired_ms, Some(2));
        let next = key(Namespace::Revision, "next");
        assert!(
            cas.put(&s, &next, &p, later + 3, caps(), b"data".as_slice(), |_| {
                true
            })
            .await?
            .reused_blob
        );
        assert!(cas.cleanup_mark(later + 4).await?.eligible.is_empty());
        Ok(())
    }
    #[tokio::test]
    async fn registered_gc_reconciles_rename_and_unlink_boundaries() -> Test {
        use ai_model_store::shared::{GRACE_MS, Phase};
        use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
        let d = setup()?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let s = scope("a");
        let k = key(Namespace::Model, "a");
        let p = payload(b"data");
        cas.put(&s, &k, &p, 1, caps(), b"data".as_slice(), |_| true)
            .await?;
        cas.retire(&s, &k, &p, 2, true).await?;
        cas.cleanup_mark(3).await?;
        let now = 3 + GRACE_MS;
        let plan = cas.cleanup_mark(now).await?;
        let o = cas.prepare_retired(&plan, &p.sha256, "crash", true).await?;
        let path = d.path().join("blobs").join(&p.sha256[..2]).join(&p.sha256);
        let saved = d
            .path()
            .join("staging")
            .join(format!("recovery-{}.old", sha(b"crash")));
        fs::rename(&path, &saved)?;
        cas.close().await?;
        let mut cas = SharedCas::open(d.path()).await?;
        assert_eq!(
            cas.quarantine_retired(&o, now + 1, true).await?.phase,
            Phase::Quarantined
        );
        cas.close().await?;
        let mut conn = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(d.path().join("index.sqlite"))
                .foreign_keys(true),
        )
        .await?;
        sqlx::query("UPDATE cas_recovery SET phase='purge_intent',updated_ms=? WHERE id='crash'")
            .bind((now + 2) as i64)
            .execute(&mut conn)
            .await?;
        conn.close().await?;
        fs::remove_file(&saved)?;
        let mut cas = SharedCas::open(d.path()).await?;
        let pending = cas.recovery_operation("crash").await?;
        assert_eq!(
            cas.purge_retired(&pending, now + 3, true).await?.phase,
            Phase::Completed
        );
        fs::write(&path, b"data")?; // unexpected external reappearance must not silently revive
        assert_eq!(
            cas.maintenance_inventory().await?.missing_or_wrong_size,
            vec![p.clone()]
        );
        assert!(matches!(
            cas.cleanup_mark(now + 4).await,
            Err(Error::Integrity)
        ));
        Ok(())
    }
    #[tokio::test]
    async fn registered_gc_rejects_stale_preview_and_corrupted_quarantine() -> Test {
        use ai_model_store::shared::GRACE_MS;
        let d = setup()?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let s = scope("a");
        let k = key(Namespace::Model, "a");
        let p = payload(b"data");
        cas.put(&s, &k, &p, 1, caps(), b"data".as_slice(), |_| true)
            .await?;
        cas.retire(&s, &k, &p, 2, true).await?;
        cas.cleanup_mark(3).await?;
        let now = 3 + GRACE_MS;
        let plan = cas.cleanup_mark(now).await?;
        let new = key(Namespace::Artifact, "other");
        cas.put(&s, &new, &p, now, caps(), b"data".as_slice(), |_| true)
            .await?;
        assert!(matches!(
            cas.prepare_retired(&plan, &p.sha256, "gc", true).await,
            Err(Error::Stale)
        ));
        cas.retire(&s, &new, &p, now + 1, true).await?;
        cas.cleanup_mark(now + 1).await?;
        let now = now + 1 + GRACE_MS;
        let plan = cas.cleanup_mark(now).await?;
        let o = cas.prepare_retired(&plan, &p.sha256, "gc", true).await?;
        let q = cas.quarantine_retired(&o, now + 1, true).await?;
        let saved = d
            .path()
            .join("staging")
            .join(format!("recovery-{}.old", sha(b"gc")));
        fs::write(&saved, b"bad!")?;
        assert!(matches!(
            cas.purge_retired(&q, now + 2, true).await,
            Err(Error::Integrity)
        ));
        assert!(saved.exists());
        assert_eq!(cas.recovery_operation("gc").await?, q);
        Ok(())
    }
    #[tokio::test]
    async fn registered_gc_v3_upgrade_preserves_existing_recovery_journal() -> Test {
        use ai_model_store::shared::{GRACE_MS, Phase};
        use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
        let d = setup()?;
        fs::create_dir(d.path().join("blobs"))?;
        fs::create_dir(d.path().join("staging"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for n in ["blobs", "staging"] {
                fs::set_permissions(d.path().join(n), fs::Permissions::from_mode(0o700))?;
            }
        }
        let mut conn = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(d.path().join("index.sqlite"))
                .create_if_missing(true)
                .foreign_keys(true),
        )
        .await?;
        for sql in [
            include_str!("../../persistence/labs/f03/shared_cas.sql"),
            include_str!("../../persistence/labs/f03/shared_cas_v2.sql"),
            include_str!("../../persistence/labs/f03/shared_cas_v3.sql"),
        ] {
            sqlx::raw_sql(sql).execute(&mut conn).await?;
        }
        let (p, path) = orphan(d.path(), b"orphan")?;
        sqlx::query("INSERT INTO cas_recovery VALUES('old',?,6,'orphan',?,6,'prepared',1,1)")
            .bind(&p.sha256)
            .bind(&p.sha256)
            .execute(&mut conn)
            .await?;
        conn.close().await?;
        assert!(matches!(
            SharedCas::open(d.path()).await,
            Err(Error::Schema)
        ));
        let mut cas = SharedCas::upgrade_v3(d.path()).await?;
        let old = cas.recovery_operation("old").await?;
        assert_eq!(old.phase, Phase::Prepared);
        assert_eq!(old.payload, p);
        assert_eq!(
            cas.cancel_recovery(&old, 2, true).await?.phase,
            Phase::Cancelled
        );
        assert!(path.exists());
        cas.cleanup_mark(2).await?;
        assert_eq!(cas.cleanup_mark(2 + GRACE_MS).await?.eligible.len(), 1);
        Ok(())
    }

    #[tokio::test]
    async fn untouched_intent_cancel_keeps_bytes_and_rejects_reuse() -> Test {
        use ai_model_store::shared::{GRACE_MS, Phase};
        let d = setup()?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let (p, path) = orphan(d.path(), b"orphan")?;
        cas.cleanup_mark(1).await?;
        let plan = cas.cleanup_mark(1 + GRACE_MS).await?;
        let o = cas.prepare_orphan(&plan, &p.sha256, "same", true).await?;
        assert_eq!(
            cas.cancel_recovery(&o, 2 + GRACE_MS, true).await?.phase,
            Phase::Cancelled
        );
        assert_eq!(fs::read(path)?, b"orphan");
        cas.cleanup_mark(2 + GRACE_MS).await?;
        let plan = cas.cleanup_mark(2 + 2 * GRACE_MS).await?;
        assert!(matches!(
            cas.prepare_orphan(&plan, &p.sha256, "same", true).await,
            Err(Error::Exists)
        ));
        Ok(())
    }

    #[tokio::test]
    async fn repair_after_install_before_commit_never_restages_or_advances_clock_backwards() -> Test
    {
        use ai_model_store::shared::Phase;
        let d = setup()?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let s = scope("a");
        let k = key(Namespace::Model, "a");
        let p = payload(b"data");
        cas.put(&s, &k, &p, 1, caps(), b"data".as_slice(), |_| true)
            .await?;
        let path = d.path().join("blobs").join(&p.sha256[..2]).join(&p.sha256);
        fs::remove_file(&path)?;
        let o = cas
            .prepare_repair(&s, &k, "installed", 2, 100, true)
            .await?;
        cas.stage_repair(&o, 3, caps(), b"data".as_slice(), |_| true)
            .await?;
        fs::rename(
            d.path()
                .join("staging")
                .join(format!("recovery-{}.new", sha(b"installed"))),
            &path,
        )?;
        cas.close().await?;
        let mut cas = SharedCas::open(d.path()).await?;
        assert!(matches!(
            cas.stage_repair(&o, 4, caps(), b"data".as_slice(), |_| true)
                .await,
            Err(Error::State)
        ));
        assert_eq!(
            cas.finish_repair(&o, 5, true).await?.phase,
            Phase::Completed
        );
        assert!(matches!(cas.cleanup_mark(4).await, Err(Error::Stale)));
        Ok(())
    }
}

#[test]
fn legacy_existing_open_never_initializes_references_or_reuses_unchecked_tags() -> Test {
    let dir = setup()?;
    let file = model(dir.path())?;
    let store = Store::open(dir.path())?;
    let imported = store.import(&file, None, None, limits(), |_| true)?;
    store.tag("legacy", &imported.manifest_sha256)?;
    drop(store);
    fs::remove_dir(dir.path().join("references"))?;
    let store = Store::open_existing(dir.path())?;
    assert_eq!(
        store.verify_bounded(&imported.manifest_sha256, imported.manifest.bytes)?,
        imported.manifest
    );
    assert!(!dir.path().join("references").exists());
    assert!(store.resolve_tag("legacy").is_err());
    Ok(())
}
