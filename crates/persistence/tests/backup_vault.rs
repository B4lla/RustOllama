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

async fn bundle_source()
-> TestResult<(tempfile::TempDir, Instance, ai_persistence::PreferenceScope)> {
    use ai_domain::{OwnerId, WorkspaceId};
    let dir = private_dir()?;
    let mut store = Instance::initialize(dir.path()).await?;
    store
        .bind_local_owner(42, &OwnerId::parse("backup-fixture")?)
        .await?;
    let workspace = WorkspaceId::parse("fixture-workspace")?;
    store.create_workspace(42, &workspace).await?;
    Ok((
        dir,
        store,
        ai_persistence::PreferenceScope::Workspace(workspace),
    ))
}
async fn bundle_artifact(
    store: &mut Instance,
    scope: &ai_persistence::PreferenceScope,
    id: &str,
    data: &[u8],
) -> TestResult<ai_persistence::VerifiedBlob> {
    use ai_persistence::{CasNamespace, CasObject, CasPhysicalLimits, VerifiedBlob};
    use sha2::{Digest, Sha256};
    let blob = VerifiedBlob {
        hash: Sha256::digest(data).into(),
        bytes: data.len() as u64,
    };
    let object = CasObject {
        namespace: CasNamespace::Artifact,
        id: id.into(),
    };
    let limits = CasPhysicalLimits {
        max_blob_bytes: 4096,
        max_committed_bytes: 8192,
        max_entries: 16,
    };
    store
        .import_cas_bytes(42, scope, &object, blob, 100, false, limits, data, |_| true)
        .await?;
    Ok(blob)
}

#[tokio::test]
async fn fixture_bundle_exports_exact_deduplicated_sqlite_and_artifacts_together() -> TestResult {
    use ai_persistence::{export_versioned_fixture_bundle, review_versioned_fixture_bundle};
    let (dir, mut store, scope) = bundle_source().await?;
    let a = bundle_artifact(&mut store, &scope, "first", b"first fixture").await?;
    let b = bundle_artifact(&mut store, &scope, "second", b"second fixture").await?;
    assert_eq!(
        bundle_artifact(&mut store, &scope, "alias", b"first fixture").await?,
        a
    );
    let output = private_dir()?;
    let destination = output.path().join("combined.sealed");
    let vault = FixtureVault::default();
    let _ = rotate_lab_backup_key(&vault, None)?;
    assert!(matches!(
        export_versioned_fixture_bundle(dir.path(), &destination, 42, &vault).await,
        Err(StoreError::Busy)
    ));
    store.close().await;

    let report = export_versioned_fixture_bundle(dir.path(), &destination, 42, &vault).await?;
    assert_eq!(report.blobs, 2);
    assert_eq!(report.blob_bytes, a.bytes + b.bytes);
    assert_eq!(
        review_versioned_fixture_bundle(&destination, &vault)?,
        report
    );
    let ciphertext = fs::read(&destination)?;
    let opened = open_versioned_lab_backup(&vault, &ciphertext)?;
    assert!(
        opened
            .blobs()
            .any(|(hash, bytes)| *hash == a.hash && bytes == b"first fixture")
    );
    assert!(
        opened
            .blobs()
            .any(|(hash, bytes)| *hash == b.hash && bytes == b"second fixture")
    );
    assert!(!opened.restore_authorized());
    let isolated = private_dir()?;
    assert!(matches!(
        restore_versioned_fixture_file(&destination, isolated.path(), report.sqlite, &vault).await,
        Err(StoreError::BackupEnvelope(BackupEnvelopeError::Payload))
    ));
    assert!(!isolated.path().join("state.sqlite3").exists());
    assert_eq!(fs::read_dir(output.path())?.count(), 2); // ciphertext + lease, no SQLite
    assert!(
        export_versioned_fixture_bundle(dir.path(), &destination, 42, &vault)
            .await
            .is_err()
    );
    assert_eq!(fs::read(&destination)?, ciphertext);
    Ok(())
}

#[tokio::test]
async fn fixture_bundle_rejects_missing_or_corrupt_content_without_publishing() -> TestResult {
    use ai_persistence::export_versioned_fixture_bundle;
    let (dir, mut store, scope) = bundle_source().await?;
    let blob = bundle_artifact(&mut store, &scope, "artifact", b"good").await?;
    store.close().await;
    let output = private_dir()?;
    let destination = output.path().join("combined.sealed");
    let vault = FixtureVault::default();
    let _ = rotate_lab_backup_key(&vault, None)?;
    let hash: String = blob.hash.map(|x| format!("{x:02x}")).join("");
    let path = dir.path().join("cas-v1").join("blobs").join(hash);
    fs::write(&path, b"bad!")?;
    assert!(matches!(
        export_versioned_fixture_bundle(dir.path(), &destination, 42, &vault).await,
        Err(StoreError::CasContentMismatch)
    ));
    fs::remove_file(path)?;
    assert!(matches!(
        export_versioned_fixture_bundle(dir.path(), &destination, 42, &vault).await,
        Err(StoreError::CasBlobMissing)
    ));
    assert!(!destination.exists());
    assert_eq!(fs::read_dir(output.path())?.count(), 1);
    Ok(())
}

#[tokio::test]
async fn fixture_bundle_does_not_export_history_or_tombstones() -> TestResult {
    use ai_domain::ConversationId;
    use ai_persistence::{CasNamespace, CasObject, export_versioned_fixture_bundle};
    let output = private_dir()?;
    let destination = output.path().join("combined.sealed");
    let vault = FixtureVault::default();
    let _ = rotate_lab_backup_key(&vault, None)?;
    let (dir, mut store, scope) = bundle_source().await?;
    bundle_artifact(&mut store, &scope, "artifact", b"fixture").await?;
    store
        .create_conversation(42, &ConversationId::parse("not-in-fixture")?, 10)
        .await?;
    store.close().await;
    assert!(matches!(
        export_versioned_fixture_bundle(dir.path(), &destination, 42, &vault).await,
        Err(StoreError::HistorySnapshotBlocked)
    ));
    let (dead, mut store, scope) = bundle_source().await?;
    let blob = bundle_artifact(&mut store, &scope, "tombstoned", b"disabled fixture").await?;
    store
        .tombstone_cas_reference(
            42,
            &scope,
            &CasObject {
                namespace: CasNamespace::Artifact,
                id: "tombstoned".into(),
            },
            blob.hash,
            101,
        )
        .await?;
    store.close().await;
    assert!(matches!(
        export_versioned_fixture_bundle(dead.path(), &destination, 42, &vault).await,
        Err(StoreError::HistorySnapshotBlocked)
    ));
    assert!(!destination.exists());
    assert_eq!(fs::read_dir(output.path())?.count(), 1);
    Ok(())
}

#[tokio::test]
async fn fixture_bundle_restores_sqlite_and_verified_cas_after_rotation() -> TestResult {
    use ai_persistence::{
        CasAuditLimits, CasNamespace, CasObject, export_versioned_fixture_bundle,
        restore_versioned_fixture_bundle, review_versioned_fixture_bundle,
    };
    let (source, mut store, scope) = bundle_source().await?;
    let first = bundle_artifact(&mut store, &scope, "first", b"first fixture").await?;
    bundle_artifact(&mut store, &scope, "alias", b"first fixture").await?;
    let second = bundle_artifact(&mut store, &scope, "second", b"second fixture").await?;
    store.close().await;
    let backups = private_dir()?;
    let backup = backups.path().join("combined.sealed");
    let vault = FixtureVault::default();
    let first_key = rotate_lab_backup_key(&vault, None)?;
    let receipt = export_versioned_fixture_bundle(source.path(), &backup, 42, &vault).await?;
    rotate_lab_backup_key(&vault, Some(first_key))?;
    assert_eq!(review_versioned_fixture_bundle(&backup, &vault)?, receipt);
    let encrypted = fs::read(&backup)?;
    let target = private_dir()?;
    restore_versioned_fixture_bundle(&backup, target.path(), receipt, 42, &vault).await?;
    assert_eq!(fs::read_dir(target.path())?.count(), 3); // SQLite, CAS and lease.

    for _ in 0..2 {
        let restored = Instance::open(target.path()).await?;
        for (id, blob, data) in [
            ("first", first, b"first fixture".as_slice()),
            ("alias", first, b"first fixture".as_slice()),
            ("second", second, b"second fixture".as_slice()),
        ] {
            let object = CasObject {
                namespace: CasNamespace::Artifact,
                id: id.into(),
            };
            assert_eq!(
                restored
                    .read_cas_bytes(42, &scope, &object, blob.hash, 64)
                    .await?,
                data
            );
        }
        let audit = restored
            .audit_physical_cas(
                42,
                CasAuditLimits {
                    max_entries: 16,
                    max_verify_bytes: 4096,
                },
            )
            .await?;
        assert!(audit.clean());
        assert_eq!(audit.verified, 2);
        restored.close().await;
    }
    assert!(
        restore_versioned_fixture_bundle(&backup, target.path(), receipt, 42, &vault)
            .await
            .is_err()
    );
    assert_eq!(fs::read(&backup)?, encrypted);
    Ok(())
}

#[tokio::test]
async fn fixture_bundle_restore_rejects_receipt_owner_or_bytes_inconsistent_with_sqlite()
-> TestResult {
    use ai_persistence::{
        export_versioned_fixture_bundle, restore_versioned_fixture_bundle,
        review_versioned_fixture_bundle,
    };
    let (source, mut store, scope) = bundle_source().await?;
    bundle_artifact(&mut store, &scope, "first", b"good").await?;
    store.close().await;
    let backups = private_dir()?;
    let backup = backups.path().join("combined.sealed");
    let vault = FixtureVault::default();
    rotate_lab_backup_key(&vault, None)?;
    let receipt = export_versioned_fixture_bundle(source.path(), &backup, 42, &vault).await?;
    let target = private_dir()?;
    let mut wrong_receipt = receipt;
    wrong_receipt.sqlite.sha256[0] ^= 1;
    assert!(matches!(
        restore_versioned_fixture_bundle(&backup, target.path(), wrong_receipt, 42, &vault).await,
        Err(StoreError::SnapshotReceiptMismatch)
    ));
    assert!(matches!(
        restore_versioned_fixture_bundle(&backup, target.path(), receipt, 43, &vault).await,
        Err(StoreError::HistorySnapshotBlocked)
    ));

    let ciphertext = fs::read(&backup)?;
    let opened = open_versioned_lab_backup(&vault, &ciphertext)?;
    // An authorized sealer can produce a valid envelope containing the same
    // total sizes but a different blob, or add objects not referenced by SQLite.
    for contents in [
        &[b"evil".as_slice()][..],
        &[b"good".as_slice(), b"extra".as_slice()][..],
    ] {
        let wrong = seal_versioned_lab_backup(&vault, opened.sqlite_bytes(), contents)?;
        fs::write(&backup, wrong)?;
        let wrong_receipt = review_versioned_fixture_bundle(&backup, &vault)?;
        assert!(matches!(
            restore_versioned_fixture_bundle(&backup, target.path(), wrong_receipt, 42, &vault)
                .await,
            Err(StoreError::CasContentMismatch)
        ));
        assert_eq!(fs::read_dir(target.path())?.count(), 1);
    }
    let mut corrupted = ciphertext;
    if let Some(last) = corrupted.last_mut() {
        *last ^= 1;
    }
    fs::write(&backup, corrupted)?;
    assert!(matches!(
        restore_versioned_fixture_bundle(&backup, target.path(), receipt, 42, &vault).await,
        Err(StoreError::BackupEnvelope(
            BackupEnvelopeError::Authentication
        ))
    ));
    assert_eq!(fs::read_dir(target.path())?.count(), 1);
    Ok(())
}

#[tokio::test]
async fn fixture_bundle_restore_does_not_reuse_interrupted_or_nonempty_targets() -> TestResult {
    use ai_persistence::{export_versioned_fixture_bundle, restore_versioned_fixture_bundle};
    let (source, mut store, scope) = bundle_source().await?;
    bundle_artifact(&mut store, &scope, "first", b"good").await?;
    store.close().await;
    let backups = private_dir()?;
    let backup = backups.path().join("combined.sealed");
    let vault = FixtureVault::default();
    rotate_lab_backup_key(&vault, None)?;
    let receipt = export_versioned_fixture_bundle(source.path(), &backup, 42, &vault).await?;
    let target = private_dir()?;
    let marker = target.path().join(".bundle-restore-interrupted");
    fs::create_dir(&marker)?;
    fs::write(marker.join("untouched"), b"keep")?;
    assert!(matches!(
        Instance::open_or_initialize(target.path()).await,
        Err(StoreError::HistorySnapshotBlocked)
    ));
    assert!(matches!(
        restore_versioned_fixture_bundle(&backup, target.path(), receipt, 42, &vault).await,
        Err(StoreError::HistorySnapshotBlocked)
    ));
    assert_eq!(fs::read(marker.join("untouched"))?, b"keep");

    // Simulate interruption after the exclusive CAS reservation.
    let cas_target = private_dir()?;
    let cas_root = cas_target.path().join("cas-v1");
    let mut builder = fs::DirBuilder::new();
    builder.recursive(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&cas_root)?;
    assert!(matches!(
        Instance::open_or_initialize(cas_target.path()).await,
        Err(StoreError::HistorySnapshotBlocked)
    ));
    assert!(matches!(
        restore_versioned_fixture_bundle(&backup, cas_target.path(), receipt, 42, &vault).await,
        Err(StoreError::UnsafePath)
    ));
    assert!(!cas_target.path().join("state.sqlite3").exists());
    Ok(())
}

#[tokio::test]
async fn fixture_bundle_rejects_modified_schema_even_with_matching_object_names() -> TestResult {
    use ai_persistence::{
        export_versioned_fixture_bundle, restore_versioned_fixture_bundle,
        review_versioned_fixture_bundle,
    };
    let (source, mut store, scope) = bundle_source().await?;
    bundle_artifact(&mut store, &scope, "first", b"fixture").await?;
    store.close().await;
    let backups = private_dir()?;
    let backup = backups.path().join("combined.sealed");
    let vault = FixtureVault::default();
    rotate_lab_backup_key(&vault, None)?;
    export_versioned_fixture_bundle(source.path(), &backup, 42, &vault).await?;
    let opened = open_versioned_lab_backup(&vault, &fs::read(&backup)?)?;
    let staged = private_dir()?;
    let sqlite = staged.path().join("fixture.sqlite");
    fs::write(&sqlite, opened.sqlite_bytes())?;
    let pool =
        sqlx::SqlitePool::connect_with(sqlx::sqlite::SqliteConnectOptions::new().filename(&sqlite))
            .await?;
    sqlx::raw_sql(
        "DROP TRIGGER run_session_no_delete;
         CREATE TRIGGER run_session_no_delete BEFORE DELETE ON run_session BEGIN SELECT 1; END;",
    )
    .execute(&pool)
    .await?;
    pool.close().await;

    fs::write(
        &backup,
        seal_versioned_lab_backup(&vault, &fs::read(&sqlite)?, &[b"fixture"])?,
    )?;
    let receipt = review_versioned_fixture_bundle(&backup, &vault)?;
    let target = private_dir()?;
    assert!(matches!(
        restore_versioned_fixture_bundle(&backup, target.path(), receipt, 42, &vault).await,
        Err(StoreError::BackupInventoryUnavailable)
    ));
    assert_eq!(fs::read_dir(target.path())?.count(), 1);
    Ok(())
}
