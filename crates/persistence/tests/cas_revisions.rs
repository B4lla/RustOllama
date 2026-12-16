use ai_domain::{OwnerId, WorkspaceId};
use ai_persistence::{
    BlobMetadata, CasNamespace, CasObject, Instance, ModelTagTarget, PreferenceScope,
    ScheduleArtifact, StoreError,
};
use std::error::Error;
type TestResult = Result<(), Box<dyn Error>>;
const UID: u32 = 42;
const HASH: [u8; 32] = [7; 32];
fn object(namespace: CasNamespace, id: &str) -> CasObject {
    CasObject {
        namespace,
        id: id.into(),
    }
}
fn blob(hash: [u8; 32]) -> BlobMetadata {
    BlobMetadata {
        hash,
        bytes: 10,
        committed_ms: 100,
    }
}
fn manifest(id: &str) -> ScheduleArtifact {
    ScheduleArtifact {
        id: id.into(),
        hash: HASH,
    }
}
async fn fixture() -> Result<(tempfile::TempDir, Instance), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::{fs, os::unix::fs::PermissionsExt};
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    let mut db = Instance::initialize(dir.path()).await?;
    db.bind_local_owner(UID, &OwnerId::parse("alice")?).await?;
    db.create_workspace(UID, &WorkspaceId::parse("w")?).await?;
    db.create_workspace(UID, &WorkspaceId::parse("other")?)
        .await?;
    Ok((dir, db))
}

#[tokio::test]
async fn metadata_dedup_scope_atomicity_and_keyset() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let global = PreferenceScope::Global;
    let workspace = PreferenceScope::Workspace(WorkspaceId::parse("w")?);
    let a = object(CasNamespace::Artifact, "a");
    let b = object(CasNamespace::Artifact, "b");
    db.record_cas_reference(UID, &global, &a, blob(HASH), 110, false)
        .await?;
    db.record_cas_reference(UID, &global, &b, blob(HASH), 111, false)
        .await?;
    db.record_cas_reference(UID, &workspace, &a, blob(HASH), 112, false)
        .await?;
    assert!(matches!(
        db.list_cas_references(UID + 1, &global, CasNamespace::Artifact, None, 1)
            .await,
        Err(StoreError::InvalidScope)
    ));
    let first = db
        .list_cas_references(UID, &global, CasNamespace::Artifact, None, 1)
        .await?;
    assert_eq!(first.records[0].object, a);
    assert_eq!(first.next.as_deref(), Some("a"));
    let second = db
        .list_cas_references(
            UID,
            &global,
            CasNamespace::Artifact,
            first.next.as_deref(),
            1,
        )
        .await?;
    assert_eq!(second.records[0].object, b);
    assert_eq!(second.next, None);
    assert_eq!(
        db.list_cas_references(UID, &workspace, CasNamespace::Artifact, None, 10)
            .await?
            .records
            .len(),
        1
    );
    let mut incompatible = blob(HASH);
    incompatible.bytes = 11;
    assert!(
        db.record_cas_reference(
            UID,
            &global,
            &object(CasNamespace::Artifact, "c"),
            incompatible,
            120,
            false
        )
        .await
        .is_err()
    );
    // If the second statement fails, a previously unseen blob must not remain.
    assert!(
        db.record_cas_reference(UID, &global, &a, blob([8; 32]), 120, false)
            .await
            .is_err()
    );
    db.close().await;
    let report = Instance::backup_preflight(dir.path()).await?;
    assert_eq!(
        report
            .tables
            .iter()
            .find(|t| t.table == "cas_blob")
            .map(|t| t.rows),
        Some(1)
    );
    assert!(report.fixture_blocked);
    Ok(())
}

#[tokio::test]
async fn pinned_and_unreleased_lease_block_tombstone_even_after_expiry() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let scope = PreferenceScope::Global;
    let a = object(CasNamespace::Artifact, "a");
    db.record_cas_reference(UID, &scope, &a, blob(HASH), 110, true)
        .await?;
    assert!(
        db.tombstone_cas_reference(UID, &scope, &a, HASH, 120)
            .await
            .is_err()
    );
    assert!(
        db.set_cas_pin(UID, &scope, &a, HASH, false, false)
            .await
            .is_err()
    );
    db.set_cas_pin(UID, &scope, &a, HASH, true, false).await?;
    db.acquire_cas_lease(UID, &scope, &a, HASH, "lease", 120, 130)
        .await?;
    assert!(
        db.tombstone_cas_reference(UID, &scope, &a, HASH, 140)
            .await
            .is_err()
    );
    assert!(
        db.release_cas_lease(UID, &scope, &a, HASH, "lease", 121, 140)
            .await
            .is_err()
    );
    assert!(
        db.release_cas_lease(UID, &scope, &a, [9; 32], "lease", 120, 140)
            .await
            .is_err()
    );
    db.release_cas_lease(UID, &scope, &a, HASH, "lease", 120, 140)
        .await?;
    assert!(
        db.tombstone_cas_reference(UID, &scope, &a, HASH, 139)
            .await
            .is_err()
    );
    db.tombstone_cas_reference(UID, &scope, &a, HASH, 140)
        .await?;
    assert!(
        db.record_cas_reference(UID, &scope, &a, blob(HASH), 150, false)
            .await
            .is_err()
    );
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    let page = db
        .list_cas_references(UID, &scope, CasNamespace::Artifact, None, 10)
        .await?;
    assert_eq!(page.records[0].deleted_ms, Some(140));
    assert_eq!(page.records[0].hash, None);
    assert_eq!(page.records[0].unreleased_leases, 0);
    assert_eq!(
        db.list_cas_leases(UID, &scope, &a, None, 10).await?.records[0].released_ms,
        Some(140)
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn model_revision_tag_history_and_manifest_retention() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let scope = PreferenceScope::Global;
    let a = object(CasNamespace::Model, "manifest");
    db.record_cas_reference(UID, &scope, &a, blob(HASH), 110, false)
        .await?;
    let m = manifest("manifest");
    assert_eq!(db.append_model_revision(UID, "m", 0, &m, 120).await?, 1);
    assert!(
        db.append_model_revision(UID, "m", 0, &m, 121)
            .await
            .is_err()
    );
    assert_eq!(db.append_model_revision(UID, "m", 1, &m, 122).await?, 2);
    let target = ModelTagTarget {
        model_id: "m".into(),
        revision: 2,
    };
    assert_eq!(
        db.append_model_tag(UID, "stable", 0, Some(&target), 123)
            .await?,
        1
    );
    assert!(
        db.append_model_tag(UID, "stable", 0, Some(&target), 124)
            .await
            .is_err()
    );
    assert_eq!(db.append_model_tag(UID, "stable", 1, None, 125).await?, 2);
    assert!(
        db.append_model_tag(UID, "stable", 2, None, 126)
            .await
            .is_err()
    );
    assert_eq!(
        db.append_model_tag(UID, "stable", 2, Some(&target), 127)
            .await?,
        3
    );
    assert!(
        db.tombstone_cas_reference(UID, &scope, &a, HASH, 130)
            .await
            .is_err()
    );
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    let first = db.list_model_revisions(UID, "m", 0, 1).await?;
    assert_eq!(first.next, Some(1));
    let history = db.list_model_tag_history(UID, "stable", 1, 10).await?;
    assert_eq!(history.records[0].target, None);
    assert_eq!(
        db.current_model_tag(UID, "stable")
            .await?
            .ok_or(StoreError::Integrity)?
            .target,
        Some(target)
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn workspace_revision_exact_head_epochs_and_scope_guard() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let w = WorkspaceId::parse("w")?;
    let other = WorkspaceId::parse("other")?;
    let scope = PreferenceScope::Workspace(w.clone());
    let a = object(CasNamespace::Revision, "manifest");
    db.record_cas_reference(UID, &scope, &a, blob(HASH), 110, false)
        .await?;
    let m = manifest("manifest");
    assert!(
        db.append_workspace_revision(UID, &other, None, "x", false, &m, 120)
            .await
            .is_err()
    );
    let first = db
        .append_workspace_revision(UID, &w, None, "r1", false, &m, 120)
        .await?;
    assert!(
        db.append_workspace_revision(UID, &w, None, "r2", false, &m, 121)
            .await
            .is_err()
    );
    let second = db
        .append_workspace_revision(UID, &w, Some(&first), "r2", false, &m, 122)
        .await?;
    assert!(
        db.append_workspace_revision(UID, &w, Some(&first), "r3", true, &m, 123)
            .await
            .is_err()
    );
    let reset = db
        .append_workspace_revision(UID, &w, Some(&second), "r3", true, &m, 124)
        .await?;
    assert_eq!((reset.epoch, reset.sequence), (2, 1));
    assert!(
        db.tombstone_cas_reference(UID, &scope, &a, HASH, 130)
            .await
            .is_err()
    );
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    assert_eq!(db.workspace_revision_head(UID, &w).await?, Some(reset));
    let page = db.list_workspace_revisions(UID, &w, 1, 1, 10).await?;
    assert_eq!(page.records[0].parent.as_deref(), Some("r1"));
    assert!(db.workspace_revision_head(UID + 1, &w).await.is_err());
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn v44_tombstone_retains_original_hash_in_retirement_receipt() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let scope = PreferenceScope::Global;
    let a = object(CasNamespace::Artifact, "retire");
    db.record_cas_reference(UID, &scope, &a, blob(HASH), 110, false)
        .await?;
    db.tombstone_cas_reference(UID, &scope, &a, HASH, 120)
        .await?;
    db.close().await;
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(dir.path().join("state.sqlite3")),
    )
    .await?;
    let (hash,created,retired):(Vec<u8>,i64,i64)=sqlx::query_as("SELECT blob_hash,created_ms,retired_ms FROM cas_retirement_receipt WHERE owner_id='alice' AND object_id='retire'").fetch_one(&pool).await?;
    assert_eq!(hash.as_slice(), HASH.as_slice());
    assert_eq!((created, retired), (110, 120));
    pool.close().await;
    Ok(())
}
