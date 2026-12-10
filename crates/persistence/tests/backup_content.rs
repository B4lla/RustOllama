use ai_domain::{OwnerId, WorkspaceId};
use ai_persistence::{
    AttachmentDerivative, AttachmentDraft, AttachmentMedia, BlobMetadata, CasAuditLimits,
    CasNamespace, CasObject, CasPhysicalLimits, DerivativeKind, Instance, PreferenceScope,
    ScheduleArtifact, StoreError, VerifiedBlob,
};
use sha2::{Digest, Sha256};
use std::{
    error::Error,
    fs,
    path::{Path, PathBuf},
};

const UID: u32 = 42;
const LIMITS: CasAuditLimits = CasAuditLimits {
    max_entries: 16,
    max_verify_bytes: 4096,
};
const IMPORT: CasPhysicalLimits = CasPhysicalLimits {
    max_blob_bytes: 4096,
    max_committed_bytes: 8192,
    max_entries: 16,
};
type TestResult<T = ()> = Result<T, Box<dyn Error>>;

async fn fixture() -> TestResult<(tempfile::TempDir, Instance)> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    let store = Instance::initialize(dir.path()).await?;
    store
        .bind_local_owner(UID, &OwnerId::parse("test-owner")?)
        .await?;
    Ok((dir, store))
}

fn blob(data: &[u8]) -> VerifiedBlob {
    VerifiedBlob {
        hash: Sha256::digest(data).into(),
        bytes: data.len() as u64,
    }
}

fn object(id: &str) -> CasObject {
    CasObject {
        namespace: CasNamespace::Artifact,
        id: id.into(),
    }
}

fn physical_path(dir: &Path, blob: VerifiedBlob) -> PathBuf {
    let hex: String = blob
        .hash
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join("");
    dir.join("cas-v1").join("blobs").join(hex)
}

#[tokio::test]
async fn verifies_shared_content_once_and_rejects_busy_or_truncated_review() -> TestResult {
    let (dir, mut store) = fixture().await?;
    let data = b"shared";
    let content = blob(data);
    let global = PreferenceScope::Global;
    for id in ["first", "second"] {
        store
            .import_cas_bytes(
                UID,
                &global,
                &object(id),
                content,
                10,
                false,
                IMPORT,
                &data[..],
                |_| true,
            )
            .await?;
    }
    assert!(matches!(
        Instance::backup_content_preflight(dir.path(), UID, LIMITS).await,
        Err(StoreError::Busy)
    ));
    store.close().await;
    let report = Instance::backup_content_preflight(
        dir.path(),
        UID,
        CasAuditLimits {
            max_entries: 2,
            max_verify_bytes: content.bytes,
        },
    )
    .await?;
    assert_eq!(
        (
            report.candidate_refs,
            report.unique_blobs,
            report.verified_blobs,
            report.expected_bytes
        ),
        (2, 1, 1, content.bytes)
    );
    assert!(report.all_candidates_verified());
    assert!(!report.backup_authorized());
    assert!(report.sqlite.fixture_blocked);
    for limits in [
        CasAuditLimits {
            max_entries: 1,
            ..LIMITS
        },
        CasAuditLimits {
            max_verify_bytes: content.bytes - 1,
            ..LIMITS
        },
        CasAuditLimits {
            max_verify_bytes: 0,
            ..LIMITS
        },
    ] {
        assert!(matches!(
            Instance::backup_content_preflight(dir.path(), UID, limits).await,
            Err(StoreError::CasLimit)
        ));
    }
    assert!(matches!(
        Instance::backup_content_preflight(dir.path(), UID + 1, LIMITS).await,
        Err(StoreError::InvalidScope)
    ));
    Ok(())
}

#[tokio::test]
async fn reports_missing_and_same_length_corrupt_physical_blobs() -> TestResult {
    let (dir, mut store) = fixture().await?;
    let data = b"good";
    let corrupt = blob(data);
    store
        .import_cas_bytes(
            UID,
            &PreferenceScope::Global,
            &object("corrupt"),
            corrupt,
            10,
            false,
            IMPORT,
            &data[..],
            |_| true,
        )
        .await?;
    store
        .record_cas_reference(
            UID,
            &PreferenceScope::Global,
            &object("missing"),
            BlobMetadata {
                hash: [8; 32],
                bytes: 42,
                committed_ms: 10,
            },
            10,
            false,
        )
        .await?;
    store.close().await;
    fs::write(physical_path(dir.path(), corrupt), b"bad!")?;
    let report = Instance::backup_content_preflight(dir.path(), UID, LIMITS).await?;
    assert_eq!(
        (
            report.verified_blobs,
            report.missing_blobs,
            report.corrupt_blobs
        ),
        (0, 1, 1)
    );
    assert!(!report.all_candidates_verified());
    assert!(!report.backup_authorized());
    assert_eq!(fs::read(physical_path(dir.path(), corrupt))?, b"bad!");
    Ok(())
}

#[tokio::test]
async fn does_not_read_revoked_attachments_retired_scopes_or_tombstoned_refs() -> TestResult {
    let (dir, mut store) = fixture().await?;
    let workspace = WorkspaceId::parse("work")?;
    let retired = WorkspaceId::parse("retired")?;
    store.create_workspace(UID, &workspace).await?;
    store.create_workspace(UID, &retired).await?;
    let scope = PreferenceScope::Workspace(workspace);
    let data = b"attachment";
    let content = blob(data);
    let draft = AttachmentDraft {
        id: "test-attachment".into(),
        content: ScheduleArtifact {
            id: "test-content".into(),
            hash: content.hash,
        },
        bytes: content.bytes,
        media: AttachmentMedia::Text,
    };
    store
        .import_attachment(UID, &scope, &draft, 10, IMPORT, &data[..], |_| true)
        .await?;
    let derivative_data = b"extracted text";
    let derivative = blob(derivative_data);
    let derived = AttachmentDerivative {
        id: "text".into(),
        content: ScheduleArtifact {
            id: "derived-content".into(),
            hash: derivative.hash,
        },
        kind: DerivativeKind::ExtractedText,
        extractor_hash: [9; 32],
    };
    store
        .import_attachment_derivative(
            UID,
            &scope,
            &draft.id,
            &derived,
            derivative.bytes,
            11,
            IMPORT,
            &derivative_data[..],
            |_| true,
        )
        .await?;
    store.close().await;
    let before = Instance::backup_content_preflight(dir.path(), UID, LIMITS).await?;
    assert_eq!(
        (
            before.candidate_refs,
            before.verified_blobs,
            before.excluded_refs
        ),
        (2, 2, 0)
    );
    let mut store = Instance::open(dir.path()).await?;
    store
        .revoke_attachment(UID, &scope, &draft.id, content.hash, 12)
        .await?;
    for (id, scope, hash) in [
        ("tombstone", PreferenceScope::Global, [3; 32]),
        (
            "retired-only",
            PreferenceScope::Workspace(retired.clone()),
            [4; 32],
        ),
    ] {
        store
            .record_cas_reference(
                UID,
                &scope,
                &object(id),
                BlobMetadata {
                    hash,
                    bytes: 100,
                    committed_ms: 10,
                },
                10,
                false,
            )
            .await?;
    }
    store
        .tombstone_cas_reference(
            UID,
            &PreferenceScope::Global,
            &object("tombstone"),
            [3; 32],
            11,
        )
        .await?;
    store.retire_workspace(UID, &retired).await?;
    store.close().await;
    fs::remove_file(physical_path(dir.path(), content))?;
    fs::remove_file(physical_path(dir.path(), derivative))?;
    let report = Instance::backup_content_preflight(dir.path(), UID, LIMITS).await?;
    assert_eq!(
        (
            report.candidate_refs,
            report.excluded_refs,
            report.expected_bytes
        ),
        (0, 4, 0)
    );
    assert_eq!(
        (
            report.verified_blobs,
            report.missing_blobs,
            report.corrupt_blobs
        ),
        (0, 0, 0)
    );
    assert!(report.all_candidates_verified());
    assert!(!report.backup_authorized());
    Ok(())
}

#[tokio::test]
async fn refuses_nonempty_staging_without_cleaning_it() -> TestResult {
    let (dir, mut store) = fixture().await?;
    let data = b"existing";
    store
        .import_cas_bytes(
            UID,
            &PreferenceScope::Global,
            &object("existing"),
            blob(data),
            10,
            false,
            IMPORT,
            &data[..],
            |_| true,
        )
        .await?;
    store.close().await;
    let file = dir.path().join("cas-v1/staging/pending");
    fs::write(&file, b"synthetic staging")?;
    assert!(matches!(
        Instance::backup_content_preflight(dir.path(), UID, LIMITS).await,
        Err(StoreError::BackupInventoryUnavailable)
    ));
    assert_eq!(fs::read(file)?, b"synthetic staging");
    Ok(())
}
