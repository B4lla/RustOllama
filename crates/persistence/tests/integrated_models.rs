use ai_domain::OwnerId;
use ai_persistence::*;
use sha2::{Digest, Sha256};
use std::{error::Error, fs};
type TestResult = std::result::Result<(), Box<dyn Error>>;
const UID: u32 = 42;
fn blob(data: &[u8]) -> VerifiedBlob {
    VerifiedBlob {
        hash: Sha256::digest(data).into(),
        bytes: data.len() as u64,
    }
}
fn limits() -> CasPhysicalLimits {
    CasPhysicalLimits {
        max_blob_bytes: 65536,
        max_committed_bytes: 262144,
        max_entries: 32,
    }
}
fn name(h: [u8; 32]) -> String {
    h.iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .concat()
}
async fn fixture() -> std::result::Result<(tempfile::TempDir, Instance), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    let db = Instance::initialize(dir.path()).await?;
    db.bind_local_owner(UID, &OwnerId::parse("alice")?).await?;
    Ok((dir, db))
}
fn gguf() -> Vec<u8> {
    let mut b = b"GGUF".to_vec();
    b.extend_from_slice(&3u32.to_le_bytes());
    b.extend_from_slice(&1u64.to_le_bytes());
    b.extend_from_slice(&0u64.to_le_bytes());
    b.push(0);
    b
}
fn model(data: &[u8]) -> GgufImportDraft {
    GgufImportDraft {
        model_id: "model".into(),
        expected_revision: 0,
        weights_ref: "weights-1".into(),
        manifest_ref: "manifest-1".into(),
        weights: blob(data),
        metadata_budget: 1024,
    }
}
#[tokio::test]
async fn gguf_revision_and_verified_tags() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let invalid = b"this is not GGUF but is long enough";
    assert!(
        db.import_gguf_revision(UID, &model(invalid), 100, limits(), &invalid[..], |_| true)
            .await
            .is_err()
    );
    assert!(
        db.list_model_revisions(UID, "model", 0, 10)
            .await?
            .records
            .is_empty()
    );
    let data = gguf();
    let mut d = model(&data);
    let first = db
        .import_gguf_revision(UID, &d, 101, limits(), data.as_slice(), |_| true)
        .await?;
    assert_eq!(db.verify_gguf_revision(UID, "model", 1, 100).await?, first);
    d.expected_revision = 1;
    d.weights_ref = "weights-2".into();
    d.manifest_ref = "manifest-2".into();
    db.import_gguf_revision(UID, &d, 102, limits(), data.as_slice(), |_| true)
        .await?;
    assert_eq!(fs::read_dir(dir.path().join("cas-v1/blobs"))?.count(), 3);
    db.set_verified_gguf_tag(
        UID,
        "stable",
        0,
        Some(&ModelTagTarget {
            model_id: "model".into(),
            revision: 2,
        }),
        103,
        100,
    )
    .await?;
    db.set_verified_gguf_tag(
        UID,
        "stable",
        1,
        Some(&ModelTagTarget {
            model_id: "model".into(),
            revision: 1,
        }),
        104,
        100,
    )
    .await?;
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.resolve_verified_gguf_tag(UID, "stable", 100).await?,
        Some(first)
    );
    fs::write(
        dir.path().join("cas-v1/blobs").join(name(blob(&data).hash)),
        vec![0; data.len()],
    )?;
    assert!(
        db.resolve_verified_gguf_tag(UID, "stable", 100)
            .await
            .is_err()
    );
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn gguf_quota_failure_rolls_back_sql() -> TestResult {
    let (_dir, mut db) = fixture().await?;
    let data = gguf();
    let d = model(&data);
    let small = CasPhysicalLimits {
        max_blob_bytes: 65536,
        max_committed_bytes: data.len() as u64,
        max_entries: 32,
    };
    assert!(
        db.import_gguf_revision(UID, &d, 100, small, data.as_slice(), |_| true)
            .await
            .is_err()
    );
    assert!(
        db.list_model_revisions(UID, "model", 0, 10)
            .await?
            .records
            .is_empty()
    );
    assert!(
        db.list_cas_references(UID, &PreferenceScope::Global, CasNamespace::Model, None, 10)
            .await?
            .records
            .is_empty()
    );
    assert_eq!(
        db.audit_physical_cas(
            UID,
            CasAuditLimits {
                max_entries: 32,
                max_verify_bytes: 262144
            }
        )
        .await?
        .untracked,
        1
    );
    db.import_gguf_revision(UID, &d, 100, limits(), data.as_slice(), |_| true)
        .await?;
    assert!(
        db.audit_physical_cas(
            UID,
            CasAuditLimits {
                max_entries: 32,
                max_verify_bytes: 262144
            }
        )
        .await?
        .clean()
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn imported_weights_survive_unpin_and_tag_removal() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let data = gguf();
    let d = model(&data);
    let imported = db
        .import_gguf_revision(UID, &d, 100, limits(), data.as_slice(), |_| true)
        .await?;
    let weight = CasObject {
        namespace: CasNamespace::Model,
        id: d.weights_ref.clone(),
    };
    db.set_cas_pin(
        UID,
        &PreferenceScope::Global,
        &weight,
        d.weights.hash,
        true,
        false,
    )
    .await?;
    assert!(
        db.tombstone_cas_reference(UID, &PreferenceScope::Global, &weight, d.weights.hash, 101)
            .await
            .is_err()
    );
    let tag = ModelTagTarget {
        model_id: d.model_id.clone(),
        revision: 1,
    };
    db.set_verified_gguf_tag(UID, "stable", 0, Some(&tag), 102, 100)
        .await?;
    db.set_verified_gguf_tag(UID, "stable", 1, None, 103, 100)
        .await?;
    assert!(
        db.tombstone_cas_reference(UID, &PreferenceScope::Global, &weight, d.weights.hash, 104)
            .await
            .is_err()
    );
    db.close().await;
    Instance::check(dir.path()).await?;
    let db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.verify_gguf_revision(UID, "model", 1, 100).await?,
        imported
    );
    assert!(
        db.resolve_verified_gguf_tag(UID, "stable", 100)
            .await?
            .is_none()
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn legacy_manifest_requires_explicit_exact_binding() -> TestResult {
    let (_dir, mut db) = fixture().await?;
    let data = gguf();
    let d = model(&data);
    let weights = CasObject {
        namespace: CasNamespace::Model,
        id: d.weights_ref.clone(),
    };
    db.import_cas_bytes(
        UID,
        &PreferenceScope::Global,
        &weights,
        d.weights,
        100,
        false,
        limits(),
        data.as_slice(),
        |_| true,
    )
    .await?;
    let metadata = ai_gguf_format::read_metadata(data.as_slice(), 1024)?;
    let manifest = GgufManifest {
        schema: 1,
        model_id: d.model_id.clone(),
        revision: 1,
        weights_ref: d.weights_ref.clone(),
        weights_sha256: d.weights.hash,
        weights_bytes: d.weights.bytes,
        metadata,
    };
    let bytes = serde_json::to_vec(&manifest)?;
    let receipt = blob(&bytes);
    let object = CasObject {
        namespace: CasNamespace::Model,
        id: d.manifest_ref.clone(),
    };
    db.import_cas_bytes(
        UID,
        &PreferenceScope::Global,
        &object,
        receipt,
        101,
        false,
        limits(),
        bytes.as_slice(),
        |_| true,
    )
    .await?;
    db.append_model_revision(
        UID,
        "model",
        0,
        &ScheduleArtifact {
            id: d.manifest_ref,
            hash: receipt.hash,
        },
        102,
    )
    .await?;
    assert!(db.verify_gguf_revision(UID, "model", 1, 100).await.is_err());
    assert!(
        db.bind_legacy_gguf_weights(UID, "model", 1, [1; 32], 103, 100)
            .await
            .is_err()
    );
    assert!(
        db.bind_legacy_gguf_weights(UID, "model", 1, receipt.hash, 103, 1)
            .await
            .is_err()
    );
    let bound = db
        .bind_legacy_gguf_weights(UID, "model", 1, receipt.hash, 103, 100)
        .await?;
    assert_eq!(
        db.bind_legacy_gguf_weights(UID, "model", 1, receipt.hash, 104, 100)
            .await?,
        bound
    );
    assert_eq!(db.verify_gguf_revision(UID, "model", 1, 100).await?, bound);
    assert!(
        db.tombstone_cas_reference(UID, &PreferenceScope::Global, &weights, d.weights.hash, 105)
            .await
            .is_err()
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn installed_inventory_pages_exact_revisions_after_restart() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let data = gguf();
    let mut draft = model(&data);
    let first = db
        .import_gguf_revision(UID, &draft, 100, limits(), data.as_slice(), |_| true)
        .await?;
    draft.expected_revision = 1;
    draft.weights_ref = "weights-2".into();
    draft.manifest_ref = "manifest-2".into();
    db.import_gguf_revision(UID, &draft, 101, limits(), data.as_slice(), |_| true)
        .await?;
    db.append_model_revision(UID, "legacy", 0, &first.manifest_ref, 102)
        .await?;
    db.close().await;

    let db = Instance::open(dir.path()).await?;
    assert!(
        db.list_installed_model_references(UID + 1, None, 1)
            .await
            .is_err()
    );
    assert!(
        db.list_installed_model_references(UID, None, 0)
            .await
            .is_err()
    );
    let page = db.list_installed_model_references(UID, None, 1).await?;
    assert_eq!(page.records[0].key.id, "model");
    assert_eq!(page.records[0].manifest, first.manifest_ref);
    assert_eq!(page.records[0].weights.hash, first.manifest.weights_sha256);
    assert_eq!(page.records[0].weights_bytes, data.len() as u64);
    let next = db
        .list_installed_model_references(UID, page.next.as_ref(), 1)
        .await?;
    assert_eq!(next.records[0].key.revision, 2);
    assert!(next.next.is_none());
    fs::write(
        dir.path().join("cas-v1/blobs").join(name(blob(&data).hash)),
        vec![0; data.len()],
    )?;
    assert_eq!(
        db.list_installed_model_references(UID, None, 16)
            .await?
            .records
            .len(),
        2
    );
    assert!(db.verify_gguf_revision(UID, "model", 1, 100).await.is_err());
    db.close().await;
    Ok(())
}
