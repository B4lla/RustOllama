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
