use ai_domain::{ConversationId, OwnerId};
use ai_persistence::{
    BackupEnvelopeError, BackupLabKey, Instance, MAX_LAB_BACKUP_BLOBS, MAX_LAB_BACKUP_BYTES,
    StoreError, open_lab_backup, review_fixture_snapshot, review_sealed_fixture_file,
    seal_lab_backup, seal_reviewed_fixture_file,
};
use std::{error::Error, fs};

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

fn private_dir() -> std::io::Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    Ok(dir)
}

async fn fixture() -> TestResult<tempfile::TempDir> {
    let dir = private_dir()?;
    let output = private_dir()?;
    let instance = Instance::initialize(dir.path()).await?;
    instance
        .export_fixture_snapshot(&output.path().join("fixture.sqlite3"))
        .await?;
    instance.close().await;
    Ok(output)
}

#[tokio::test]
async fn authenticated_round_trip_includes_exact_sqlite_and_distinct_blobs() -> TestResult {
    let dir = fixture().await?;
    let sqlite = fs::read(dir.path().join("fixture.sqlite3"))?;
    let key = BackupLabKey::generate_ephemeral()?;
    let blobs: &[&[u8]] = &[b"nonempty synthetic content", b""];
    let first = seal_lab_backup(&key, &sqlite, blobs)?;
    let second = seal_lab_backup(&key, &sqlite, blobs)?;
    assert_ne!(first, second);
    assert!(
        !first
            .windows(16)
            .any(|window| window == b"SQLite format 3\0")
    );
    let opened = open_lab_backup(&key, &first)?;
    assert_eq!(
        opened.schema(),
        ai_persistence::CURRENT_SCHEMA_VERSION as u32
    );
    assert_eq!(opened.sqlite_bytes(), sqlite);
    let restored: Vec<_> = opened.blobs().map(|(_, bytes)| bytes).collect();
    assert_eq!(restored.len(), blobs.len());
    assert!(blobs.iter().all(|data| restored.contains(data)));
    assert!(!opened.restore_authorized());
    Ok(())
}

#[tokio::test]
async fn wrong_key_tampering_truncation_and_appending_all_fail() -> TestResult {
    let dir = fixture().await?;
    let sqlite = fs::read(dir.path().join("fixture.sqlite3"))?;
    let key = BackupLabKey::generate_ephemeral()?;
    let other = BackupLabKey::generate_ephemeral()?;
    let frame = seal_lab_backup(&key, &sqlite, &[])?;
    assert!(matches!(
        open_lab_backup(&other, &frame),
        Err(BackupEnvelopeError::Authentication)
    ));
    for index in [8, 40, 52, frame.len() - 1] {
        let mut modified = frame.clone();
        modified[index] ^= 1;
        assert!(matches!(
            open_lab_backup(&key, &modified),
            Err(BackupEnvelopeError::Authentication)
        ));
    }
    let mut unknown = frame.clone();
    unknown[5] ^= 1;
    assert!(matches!(
        open_lab_backup(&key, &unknown),
        Err(BackupEnvelopeError::Format)
    ));
    assert!(matches!(
        open_lab_backup(&key, &frame[..frame.len() - 1]),
        Err(BackupEnvelopeError::Authentication)
    ));
    let mut extra = frame;
    extra.push(0);
    assert!(matches!(
        open_lab_backup(&key, &extra),
        Err(BackupEnvelopeError::Authentication)
    ));
    Ok(())
}

#[tokio::test]
async fn rejects_duplicate_invalid_and_over_limit_inputs() -> TestResult {
    let dir = fixture().await?;
    let sqlite = fs::read(dir.path().join("fixture.sqlite3"))?;
    let key = BackupLabKey::generate_ephemeral()?;
    assert!(matches!(
        seal_lab_backup(&key, &sqlite, &[b"same", b"same"]),
        Err(BackupEnvelopeError::Payload)
    ));
    assert!(matches!(
        seal_lab_backup(&key, b"not SQLite", &[]),
        Err(BackupEnvelopeError::Payload)
    ));
    let too_many = vec![b"".as_ref(); MAX_LAB_BACKUP_BLOBS + 1];
    assert!(matches!(
        seal_lab_backup(&key, &sqlite, &too_many),
        Err(BackupEnvelopeError::Limit)
    ));
    let too_big = vec![0; MAX_LAB_BACKUP_BYTES + 129];
    assert!(matches!(
        seal_lab_backup(&key, &sqlite, &[&too_big]),
        Err(BackupEnvelopeError::Limit)
    ));
    assert!(matches!(
        open_lab_backup(&key, &too_big),
        Err(BackupEnvelopeError::Limit)
    ));
    Ok(())
}

#[tokio::test]
async fn file_publication_is_create_only_and_authentication_does_not_extract() -> TestResult {
    let source_dir = fixture().await?;
    let dest_dir = private_dir()?;
    let source = source_dir.path().join("fixture.sqlite3");
    let destination = dest_dir.path().join("fixture.sealed");
    let key = BackupLabKey::generate_ephemeral()?;
    let receipt = review_fixture_snapshot(&source).await?;
    let mut wrong = receipt;
    wrong.sha256[0] ^= 1;
    assert!(matches!(
        seal_reviewed_fixture_file(&source, &destination, wrong, &key).await,
        Err(StoreError::SnapshotReceiptMismatch)
    ));
    assert!(!destination.exists());
    seal_reviewed_fixture_file(&source, &destination, receipt, &key).await?;
    assert_eq!(review_sealed_fixture_file(&destination, &key)?, receipt);
    let original = fs::read(&destination)?;
    assert!(
        seal_reviewed_fixture_file(&source, &destination, receipt, &key)
            .await
            .is_err()
    );
    assert_eq!(fs::read(&destination)?, original);
    assert_eq!(review_fixture_snapshot(&source).await?, receipt);
    let other = BackupLabKey::generate_ephemeral()?;
    assert!(matches!(
        review_sealed_fixture_file(&destination, &other),
        Err(StoreError::BackupEnvelope(
            BackupEnvelopeError::Authentication
        ))
    ));
    assert_eq!(fs::read_dir(dest_dir.path())?.count(), 2); // ciphertext + lease only
    Ok(())
}

#[tokio::test]
async fn encryption_does_not_bypass_the_history_guard() -> TestResult {
    // A standalone main file with logical history must fail the same guard,
    // even when caller-supplied receipt metadata correctly describes its bytes.
    use ai_persistence::FixtureSnapshotReceipt;
    use sha2::{Digest, Sha256};
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    db.bind_local_owner(42, &OwnerId::parse("fixture-owner")?)
        .await?;
    db.create_conversation(42, &ConversationId::parse("private-history")?, 100)
        .await?;
    db.close().await;
    let source = dir.path().join("state.sqlite3");
    let bytes = fs::read(&source)?;
    let receipt = FixtureSnapshotReceipt {
        bytes: bytes.len() as u64,
        schema: ai_persistence::CURRENT_SCHEMA_VERSION,
        sha256: Sha256::digest(&bytes).into(),
    };
    let output = private_dir()?;
    let target = output.path().join("blocked.sealed");
    let key = BackupLabKey::generate_ephemeral()?;
    assert!(matches!(
        seal_reviewed_fixture_file(&source, &target, receipt, &key).await,
        Err(StoreError::HistorySnapshotBlocked)
    ));
    assert!(!target.exists());
    Ok(())
}
