#![cfg(windows)]

use ai_persistence::{
    BackupVaultError, Instance, LabBackupVault, WindowsDpapiBackupVault,
    restore_versioned_fixture_file, review_versioned_fixture_file, rotate_lab_backup_key,
    seal_versioned_fixture_file,
};
use std::{error::Error, fs, path::PathBuf};
use zeroize::Zeroizing;

#[tokio::test]
async fn dpapi_current_user_persists_rotated_keys_and_restores_older_fixture()
-> Result<(), Box<dyn Error>> {
    let system =
        PathBuf::from(std::env::var_os("SystemRoot").ok_or(BackupVaultError::Unavailable)?);
    let native_dir = tempfile::tempdir()?;
    let instance_dir = tempfile::tempdir()?;
    let source_dir = tempfile::tempdir()?;
    let sealed_dir = tempfile::tempdir()?;
    let restored_dir = tempfile::tempdir()?;
    let vault = WindowsDpapiBackupVault::open(native_dir.path(), &system)?;
    let first = rotate_lab_backup_key(&vault, None)?;
    let original = Instance::initialize(instance_dir.path()).await?;
    let source = source_dir.path().join("fixture.sqlite3");
    let archive = sealed_dir.path().join("fixture.sealed");
    let receipt = original.export_fixture_snapshot(&source).await?;
    original.close().await;
    seal_versioned_fixture_file(&source, &archive, receipt, &vault).await?;
    let second = rotate_lab_backup_key(&vault, Some(first))?;
    drop(vault);

    let reopened = WindowsDpapiBackupVault::open(native_dir.path(), &system)?;
    assert_eq!(reopened.active()?, Some(second));
    assert_ne!(*reopened.unlock(first)?, *reopened.unlock(second)?);
    assert_eq!(review_versioned_fixture_file(&archive, &reopened)?, receipt);
    restore_versioned_fixture_file(&archive, restored_dir.path(), receipt, &reopened).await?;
    Instance::check(restored_dir.path()).await?;

    for entry in fs::read_dir(native_dir.path())? {
        let file = entry?;
        if file.path().extension().is_some_and(|ext| ext == "key") {
            let wrapped = fs::read(file.path())?;
            assert!(!wrapped.windows(8).any(|w| w == b"RAIVLT\x01\0"));
        }
    }
    let invalid = ai_persistence::BackupKeyVersion::from_parts(3, [0x42; 16])?;
    assert!(matches!(
        reopened.install(Some(first), invalid, Zeroizing::new([3; 32])),
        Err(BackupVaultError::StaleRotation)
    ));
    Ok(())
}

#[tokio::test]
async fn dpapi_current_user_restores_combined_fixture_after_key_rotation()
-> Result<(), Box<dyn Error>> {
    use ai_domain::{OwnerId, WorkspaceId};
    use ai_persistence::{
        CasNamespace, CasObject, CasPhysicalLimits, PreferenceScope, VerifiedBlob,
        export_versioned_fixture_bundle, restore_versioned_fixture_bundle,
        review_versioned_fixture_bundle,
    };
    use sha2::{Digest, Sha256};

    let system =
        PathBuf::from(std::env::var_os("SystemRoot").ok_or(BackupVaultError::Unavailable)?);
    let native_dir = tempfile::tempdir()?;
    let instance_dir = tempfile::tempdir()?;
    let sealed_dir = tempfile::tempdir()?;
    let restored_dir = tempfile::tempdir()?;
    let uid = 42; // Explicit fixture identity, not Windows user authorization.
    let workspace = WorkspaceId::parse("fixture-workspace")?;
    let mut store = Instance::initialize(instance_dir.path()).await?;
    store
        .bind_local_owner(uid, &OwnerId::parse("backup-fixture")?)
        .await?;
    store.create_workspace(uid, &workspace).await?;
    let scope = PreferenceScope::Workspace(workspace);
    let object = CasObject {
        namespace: CasNamespace::Artifact,
        id: "dpapi-fixture".into(),
    };
    let bytes: &[u8] = b"synthetic combined Windows fixture";
    let blob = VerifiedBlob {
        hash: Sha256::digest(bytes).into(),
        bytes: bytes.len() as u64,
    };
    let limits = CasPhysicalLimits {
        max_blob_bytes: 4096,
        max_committed_bytes: 4096,
        max_entries: 16,
    };
    store
        .import_cas_bytes(
            uid,
            &scope,
            &object,
            blob,
            100,
            false,
            limits,
            bytes,
            |_| true,
        )
        .await?;
    store.close().await;

    let archive = sealed_dir.path().join("combined.sealed");
    let vault = WindowsDpapiBackupVault::open(native_dir.path(), &system)?;
    let first = rotate_lab_backup_key(&vault, None)?;
    let receipt =
        export_versioned_fixture_bundle(instance_dir.path(), &archive, uid, &vault).await?;
    let second = rotate_lab_backup_key(&vault, Some(first))?;
    drop(vault);

    let reopened = WindowsDpapiBackupVault::open(native_dir.path(), &system)?;
    assert_eq!(reopened.active()?, Some(second));
    assert_eq!(
        review_versioned_fixture_bundle(&archive, &reopened)?,
        receipt
    );
    restore_versioned_fixture_bundle(&archive, restored_dir.path(), receipt, uid, &reopened)
        .await?;
    let restored = Instance::open(restored_dir.path()).await?;
    assert_eq!(
        restored
            .read_cas_bytes(uid, &scope, &object, blob.hash, 64)
            .await?,
        bytes
    );
    restored.close().await;
    Ok(())
}
