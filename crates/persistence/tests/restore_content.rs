use ai_domain::{OwnerId, WorkspaceId};
use ai_persistence::{
    AttachmentDraft, AttachmentMedia, BlobMetadata, CasNamespace, CasObject, CasPhysicalLimits,
    Instance, PreferenceScope, ScheduleArtifact, StoreError,
};
use sha2::{Digest, Sha256};
use std::error::Error;

const UID: u32 = 42;
type TestResult<T = ()> = Result<T, Box<dyn Error>>;

async fn fixture(owner: &str) -> TestResult<(tempfile::TempDir, Instance, PreferenceScope)> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::{fs, os::unix::fs::PermissionsExt};
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    let mut db = Instance::initialize(dir.path()).await?;
    db.bind_local_owner(UID, &OwnerId::parse(owner)?).await?;
    let workspace = WorkspaceId::parse("test-workspace")?;
    db.create_workspace(UID, &workspace).await?;
    Ok((dir, db, PreferenceScope::Workspace(workspace)))
}

async fn reference(
    db: &mut Instance,
    scope: &PreferenceScope,
    id: &str,
    hash: u8,
) -> TestResult<CasObject> {
    let object = CasObject {
        namespace: CasNamespace::Artifact,
        id: id.into(),
    };
    db.record_cas_reference(
        UID,
        scope,
        &object,
        BlobMetadata {
            hash: [hash; 32],
            bytes: 42,
            committed_ms: 10,
        },
        11,
        false,
    )
    .await?;
    Ok(object)
}

#[tokio::test]
async fn blocks_resurrection_and_missing_tombstone_independently() -> TestResult {
    let (_a, mut current, scope) = fixture("same-owner").await?;
    let (_b, mut staged, target) = fixture("same-owner").await?;
    let missing = reference(&mut current, &scope, "missing", 1).await?;
    let old = reference(&mut current, &scope, "old", 2).await?;
    let staged_old = reference(&mut staged, &target, "old", 2).await?;
    current
        .tombstone_cas_reference(UID, &scope, &missing, [1; 32], 20)
        .await?;
    current
        .tombstone_cas_reference(UID, &scope, &old, [2; 32], 20)
        .await?;
    let report = current.audit_restore_content(&mut staged, UID).await?;
    assert_eq!((report.missing_suppressions, report.resurrected), (1, 1));
    assert!(!report.metadata_clear());
    assert!(!report.restore_authorized());

    staged
        .tombstone_cas_reference(UID, &target, &staged_old, [2; 32], 20)
        .await?;
    let staged_missing = reference(&mut staged, &target, "missing", 1).await?;
    staged
        .tombstone_cas_reference(UID, &target, &staged_missing, [1; 32], 20)
        .await?;
    let report = current.audit_restore_content(&mut staged, UID).await?;
    assert!(report.metadata_clear());
    assert!(!report.restore_authorized());
    staged.close().await;
    current.close().await;
    Ok(())
}

#[tokio::test]
async fn detects_revoked_attachment_with_unchanged_cas_reference() -> TestResult {
    let (_a, mut current, scope) = fixture("same-owner").await?;
    let (_b, mut staged, target) = fixture("same-owner").await?;
    let data = b"synthetic attachment";
    let hash: [u8; 32] = Sha256::digest(data).into();
    let draft = AttachmentDraft {
        id: "attachment".into(),
        content: ScheduleArtifact {
            id: "attachment-ref".into(),
            hash,
        },
        bytes: data.len() as u64,
        media: AttachmentMedia::Text,
    };
    let limits = CasPhysicalLimits {
        max_blob_bytes: 4096,
        max_committed_bytes: 8192,
        max_entries: 16,
    };
    current
        .import_attachment(UID, &scope, &draft, 20, limits, &data[..], |_| true)
        .await?;
    staged
        .import_attachment(UID, &target, &draft, 20, limits, &data[..], |_| true)
        .await?;
    let report = current.audit_restore_content(&mut staged, UID).await?;
    assert!(report.metadata_clear());
    current
        .revoke_attachment(UID, &scope, &draft.id, hash, 21)
        .await?;
    let report = current.audit_restore_content(&mut staged, UID).await?;
    assert_eq!(report.resurrected, 1);
    assert_eq!(report.changed, 0);
    assert!(!report.metadata_clear());
    staged.close().await;
    current.close().await;
    Ok(())
}

#[tokio::test]
async fn rejects_owner_drift_and_distinguishes_changed_or_extra_identity() -> TestResult {
    let (_a, mut current, scope) = fixture("same-owner").await?;
    let (_b, mut staged, target) = fixture("same-owner").await?;
    let (_c, mut foreign, _) = fixture("other-owner").await?;
    reference(&mut current, &scope, "different-bytes", 3).await?;
    reference(&mut current, &scope, "current-only", 3).await?;
    reference(&mut staged, &target, "different-bytes", 4).await?;
    reference(&mut staged, &target, "candidate-only", 4).await?;
    let report = current.audit_restore_content(&mut staged, UID).await?;
    assert_eq!(
        (
            report.changed,
            report.candidate_only,
            report.authority_only_live
        ),
        (1, 1, 1)
    );
    assert!(!report.metadata_clear());
    assert!(matches!(
        current.audit_restore_content(&mut staged, UID + 1).await,
        Err(StoreError::RestoreAuditUnavailable)
    ));
    assert!(matches!(
        current.audit_restore_content(&mut foreign, UID).await,
        Err(StoreError::RestoreAuditUnavailable)
    ));
    foreign.close().await;
    staged.close().await;
    current.close().await;
    Ok(())
}

#[tokio::test]
async fn retired_scope_is_not_treated_as_live_and_audit_is_read_only() -> TestResult {
    let (a, mut current, scope) = fixture("same-owner").await?;
    let (_b, mut staged, target) = fixture("same-owner").await?;
    reference(&mut current, &scope, "scoped-artifact", 5).await?;
    reference(&mut staged, &target, "scoped-artifact", 5).await?;
    current
        .retire_workspace(UID, &WorkspaceId::parse("test-workspace")?)
        .await?;
    let first = current.audit_restore_content(&mut staged, UID).await?;
    assert_eq!(first.resurrected, 1);
    current.close().await;
    let mut current = Instance::open(a.path()).await?;
    assert_eq!(
        current.audit_restore_content(&mut staged, UID).await?,
        first
    );
    staged.close().await;
    current.close().await;
    Ok(())
}

#[tokio::test]
async fn rejects_an_inventory_larger_than_the_complete_audit_bound() -> TestResult {
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
    let (dir, current, _) = fixture("same-owner").await?;
    let (_staged, mut staged, _) = fixture("same-owner").await?;
    current.close().await;
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(dir.path().join("state.sqlite3"))
                .foreign_keys(true),
        )
        .await?;
    sqlx::query("INSERT INTO cas_blob VALUES (zeroblob(32), 0, 10)")
        .execute(&pool)
        .await?;
    sqlx::query(
        "WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n<?)
        INSERT INTO cas_ref(owner_id,scope_kind,scope_id,namespace,object_id,blob_hash,created_ms)
        SELECT 'same-owner',1,'test-workspace','artifact','item-'||n,zeroblob(32),11 FROM seq",
    )
    .bind((ai_persistence::MAX_RESTORE_AUDIT_ROWS + 1) as i64)
    .execute(&pool)
    .await?;
    pool.close().await;
    let mut current = Instance::open(dir.path()).await?;
    assert!(matches!(
        current.audit_restore_content(&mut staged, UID).await,
        Err(StoreError::RestoreAuditUnavailable)
    ));
    staged.close().await;
    current.close().await;
    Ok(())
}
