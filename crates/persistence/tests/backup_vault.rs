use ai_persistence::{
    BackupEnvelopeError, BackupKeyVersion, BackupLabKey, BackupVaultError, Instance,
    LabBackupVault, StoreError, open_versioned_lab_backup, restore_versioned_fixture_file,
    review_versioned_fixture_file, rotate_lab_backup_key, seal_lab_backup,
    seal_versioned_fixture_file, seal_versioned_lab_backup,
};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    error::Error,
    fs,
};
use zeroize::Zeroizing;

type TestResult<T = ()> = Result<T, Box<dyn Error>>;
type Version = BackupKeyVersion;
type VaultResult<T> = Result<T, BackupVaultError>;

#[derive(Default)]
struct FixtureVault {
    keyring: RefCell<Keyring>,
    // Simulates the result of a platform vault call, not native secure storage.
    before_commit: Cell<Option<BackupVaultError>>,
    lose_ack: Cell<bool>,
    requested: RefCell<Vec<Version>>,
}
#[derive(Default)]
struct Keyring {
    active: Option<Version>,
    secrets: BTreeMap<Version, Zeroizing<[u8; 32]>>,
}
impl LabBackupVault for FixtureVault {
    fn active(&self) -> VaultResult<Option<Version>> {
        Ok(self.keyring.borrow().active)
    }
    fn unlock(&self, version: Version) -> VaultResult<Zeroizing<[u8; 32]>> {
        self.requested.borrow_mut().push(version);
        self.keyring
            .borrow()
            .secrets
            .get(&version)
            .cloned()
            .ok_or(BackupVaultError::UnknownKey)
    }
    fn install(
        &self,
        expected: Option<Version>,
        next: Version,
        secret: Zeroizing<[u8; 32]>,
    ) -> VaultResult<()> {
        if let Some(reason) = self.before_commit.take() {
            return Err(reason);
        }
        let mut state = self.keyring.borrow_mut();
        if state.active != expected {
            return Err(BackupVaultError::StaleRotation);
        }
        if expected.map_or(0, Version::generation).checked_add(1) != Some(next.generation())
            || state.secrets.keys().any(|key| key.id() == next.id())
        {
            return Err(BackupVaultError::InvalidState);
        }
        state.secrets.insert(next, secret);
        state.active = Some(next);
        if self.lose_ack.replace(false) {
            return Err(BackupVaultError::CommitUnknown);
        }
        Ok(())
    }
}

fn private_dir() -> std::io::Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    Ok(dir)
}

async fn fixture() -> TestResult<(tempfile::TempDir, ai_persistence::FixtureSnapshotReceipt)> {
    let db_dir = private_dir()?;
    let fixtures = private_dir()?;
    let db = Instance::initialize(db_dir.path()).await?;
    let receipt = db
        .export_fixture_snapshot(&fixtures.path().join("fixture.sqlite3"))
        .await?;
    db.close().await;
    Ok((fixtures, receipt))
}

#[tokio::test]
async fn rotation_keeps_old_fixture_restorable_and_new_export_selects_latest() -> TestResult {
    let (fixtures, receipt) = fixture().await?;
    let source = fixtures.path().join("fixture.sqlite3");
    let archive_dir = private_dir()?;
    let restored = private_dir()?;
    let old = archive_dir.path().join("old.sealed");
    let new = archive_dir.path().join("new.sealed");
    let vault = FixtureVault::default();
    let first = rotate_lab_backup_key(&vault, None)?;
    seal_versioned_fixture_file(&source, &old, receipt, &vault).await?;
    let second = rotate_lab_backup_key(&vault, Some(first))?;
    assert_eq!(second.generation(), first.generation() + 1);
    assert_ne!(first.id(), second.id());
    seal_versioned_fixture_file(&source, &new, receipt, &vault).await?;
    assert_eq!(vault.requested.take(), vec![first, second]);

    // Rebuild an adapter from conserved vault state. Callers need no cached key.
    let vault = FixtureVault {
        keyring: RefCell::new(vault.keyring.into_inner()),
        ..FixtureVault::default()
    };
    assert_eq!(review_versioned_fixture_file(&new, &vault)?, receipt);
    restore_versioned_fixture_file(&old, restored.path(), receipt, &vault).await?;
    Instance::check(restored.path()).await?;
    assert_eq!(vault.requested.take(), vec![second, first]);
    Ok(())
}

#[tokio::test]
async fn selector_is_authenticated_and_missing_generation_does_not_fall_back() -> TestResult {
    let (fixtures, _) = fixture().await?;
    let sqlite = fs::read(fixtures.path().join("fixture.sqlite3"))?;
    let vault = FixtureVault::default();
    let first = rotate_lab_backup_key(&vault, None)?;
    let input = seal_versioned_lab_backup(&vault, &sqlite, &[b"fixture"])?;
    vault.requested.take();
    let next = rotate_lab_backup_key(&vault, Some(first))?;
    // Deliberately alias the key in the mock to show that changing only the
    // selector still fails, even when the lookup supplies the same bytes.
    let same_secret = vault
        .keyring
        .borrow()
        .secrets
        .get(&first)
        .cloned()
        .ok_or(BackupVaultError::UnknownKey)?;
    vault.keyring.borrow_mut().secrets.insert(next, same_secret);
    let mut tampered = input.clone();
    tampered[8..16].copy_from_slice(&next.generation().to_be_bytes());
    tampered[16..32].copy_from_slice(&next.id());
    assert!(matches!(
        open_versioned_lab_backup(&vault, &tampered),
        Err(StoreError::BackupEnvelope(
            BackupEnvelopeError::Authentication
        ))
    ));
    assert_eq!(vault.requested.take(), vec![next]);
    vault.keyring.borrow_mut().secrets.remove(&first);
    assert!(matches!(
        open_versioned_lab_backup(&vault, &input),
        Err(StoreError::BackupVault(BackupVaultError::UnknownKey))
    ));
    assert_eq!(vault.requested.take(), vec![first]);
    Ok(())
}

#[test]
fn stale_and_unconfirmed_rotation_never_retry_or_erase_existing_keys() -> TestResult {
    let vault = FixtureVault::default();
    let first = rotate_lab_backup_key(&vault, None)?;
    assert!(matches!(
        rotate_lab_backup_key(&vault, None),
        Err(StoreError::BackupVault(BackupVaultError::StaleRotation))
    ));
    vault.before_commit.set(Some(BackupVaultError::Unavailable));
    assert!(matches!(
        rotate_lab_backup_key(&vault, Some(first)),
        Err(StoreError::BackupVault(BackupVaultError::Unavailable))
    ));
    assert_eq!(vault.active()?, Some(first));
    vault.lose_ack.set(true);
    assert!(matches!(
        rotate_lab_backup_key(&vault, Some(first)),
        Err(StoreError::BackupVault(BackupVaultError::CommitUnknown))
    ));
    let observed = vault.active()?.ok_or(BackupVaultError::NoActiveKey)?;
    assert_eq!(observed.generation(), 2);
    assert!(matches!(
        rotate_lab_backup_key(&vault, Some(first)),
        Err(StoreError::BackupVault(BackupVaultError::StaleRotation))
    ));
    assert!(vault.unlock(first).is_ok());
    assert!(vault.unlock(observed).is_ok());
    assert_eq!(vault.keyring.borrow().secrets.len(), 2);
    Ok(())
}

#[tokio::test]
async fn validates_frame_before_vault_access_and_keeps_v1_explicit() -> TestResult {
    let (fixtures, _) = fixture().await?;
    let sqlite = fs::read(fixtures.path().join("fixture.sqlite3"))?;
    let vault = FixtureVault::default();
    assert!(matches!(
        seal_versioned_lab_backup(&vault, &sqlite, &[]),
        Err(StoreError::BackupVault(BackupVaultError::NoActiveKey))
    ));
    let key = BackupLabKey::generate_ephemeral()?;
    let old = seal_lab_backup(&key, &sqlite, &[])?;
    assert!(matches!(
        open_versioned_lab_backup(&vault, &old),
        Err(StoreError::BackupEnvelope(BackupEnvelopeError::Format))
    ));
    assert_eq!(
        ai_persistence::open_lab_backup(&key, &old)?.sqlite_bytes(),
        sqlite
    );
    assert!(open_versioned_lab_backup(&vault, &[0; 31]).is_err());
    assert!(vault.requested.take().is_empty());
    let first = rotate_lab_backup_key(&vault, None)?;
    let mut new = seal_versioned_lab_backup(&vault, &sqlite, &[])?;
    assert_eq!(vault.requested.take(), vec![first]);
    new[8..16].fill(0);
    assert!(matches!(
        open_versioned_lab_backup(&vault, &new),
        Err(StoreError::BackupEnvelope(BackupEnvelopeError::Format))
    ));
    assert!(vault.requested.take().is_empty());
    Ok(())
}
