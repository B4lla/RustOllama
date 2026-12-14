use ai_persistence::{
    BackupManifest, CURRENT_SCHEMA_VERSION, CasInventory, CiphertextReceipt,
    MAX_BACKUP_MANIFEST_BYTES, ManifestError,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

type TestResult = Result<(), Box<dyn std::error::Error>>;
fn receipt(bytes: &[u8]) -> CiphertextReceipt {
    CiphertextReceipt {
        bytes: bytes.len() as u64,
        sha256: Sha256::digest(bytes).into(),
    }
}
fn fixture() -> Result<BackupManifest, ManifestError> {
    BackupManifest::new(
        CURRENT_SCHEMA_VERSION,
        receipt(b"synthetic snapshot"),
        CasInventory::Included(receipt(b"synthetic CAS")),
    )
}
#[test]
fn roundtrip_and_payload_sum() -> TestResult {
    let manifest = fixture()?;
    let encoded = manifest.to_lab_json()?;
    let decoded = BackupManifest::parse_lab_json(&encoded)?;
    assert_eq!(manifest, decoded);
    assert_eq!(decoded.to_lab_json()?, encoded);
    assert_eq!(decoded.sqlite_schema(), CURRENT_SCHEMA_VERSION);
    assert_eq!(decoded.described_payload_bytes(), 31);
    assert!(!decoded.backup_authorized());
    assert!(!decoded.restore_authorized());
    Ok(())
}
#[test]
fn empty_and_unknown_cas_are_distinct() -> TestResult {
    let db = receipt(b"fixture");
    assert_eq!(
        BackupManifest::new(CURRENT_SCHEMA_VERSION, db, CasInventory::Unknown),
        Err(ManifestError::UnknownCas)
    );
    let empty = BackupManifest::new(CURRENT_SCHEMA_VERSION, db, CasInventory::VerifiedEmpty)?;
    assert_eq!(empty.described_payload_bytes(), db.bytes);
    assert_eq!(
        BackupManifest::parse_lab_json(&empty.to_lab_json()?)?.cas(),
        CasInventory::VerifiedEmpty
    );
    assert!(!empty.restore_authorized());
    Ok(())
}
#[test]
fn invalid_sizes_and_schema() {
    let db = receipt(b"fixture");
    let zero = receipt(b"");
    let huge = CiphertextReceipt {
        bytes: u64::MAX,
        sha256: [0; 32],
    };
    assert_eq!(
        BackupManifest::new(CURRENT_SCHEMA_VERSION, zero, CasInventory::VerifiedEmpty),
        Err(ManifestError::EmptyPayload)
    );
    assert_eq!(
        BackupManifest::new(CURRENT_SCHEMA_VERSION, db, CasInventory::Included(zero)),
        Err(ManifestError::EmptyPayload)
    );
    assert_eq!(
        BackupManifest::new(CURRENT_SCHEMA_VERSION, huge, CasInventory::Included(db)),
        Err(ManifestError::SizeOverflow)
    );
    for schema in [
        -1,
        0,
        CURRENT_SCHEMA_VERSION - 1,
        CURRENT_SCHEMA_VERSION + 1,
    ] {
        assert_eq!(
            BackupManifest::new(schema, db, CasInventory::VerifiedEmpty),
            Err(ManifestError::UnsupportedSchema)
        );
    }
}
#[test]
fn payload_hash_detects_changed_bytes_and_length() -> TestResult {
    let manifest = fixture()?;
    let db = manifest.sqlite_snapshot();
    assert!(db.matches_bytes(b"synthetic snapshot"));
    assert!(!db.matches_bytes(b"Synthetic snapshot"));
    assert!(!db.matches_bytes(b"synthetic snapshot!"));
    assert!(!receipt(b"").matches_bytes(b""));
    Ok(())
}
#[test]
fn parser_rejects_unknown_fields_at_each_level() -> TestResult {
    let bytes = fixture()?.to_lab_json()?;
    let base: Value = serde_json::from_slice(&bytes)?;
    for key in ["vault", "wal", "logs", "filename", "secret", "entries"] {
        let mut value = base.clone();
        value[key] = json!("SECRET_CANARY");
        let error = BackupManifest::parse_lab_json(&serde_json::to_vec(&value)?)
            .err()
            .ok_or("accepted extra field")?;
        assert_eq!(error, ManifestError::InvalidEncoding);
        assert!(!error.to_string().contains("SECRET_CANARY"));
    }
    let mut value = base.clone();
    value["sqlite_snapshot"]["path"] = json!("/tmp/file");
    assert_eq!(
        BackupManifest::parse_lab_json(&serde_json::to_vec(&value)?),
        Err(ManifestError::InvalidEncoding)
    );
    let mut value = base;
    value["cas"]["included"]["key"] = json!("secret");
    assert_eq!(
        BackupManifest::parse_lab_json(&serde_json::to_vec(&value)?),
        Err(ManifestError::InvalidEncoding)
    );
    Ok(())
}
#[test]
fn parser_rejects_duplicates_missing_and_malformed() -> TestResult {
    let bytes = fixture()?.to_lab_json()?;
    let raw = std::str::from_utf8(&bytes)?;
    let duplicate = format!("{{\"version\":1,{}", &raw[1..]);
    assert_eq!(
        BackupManifest::parse_lab_json(duplicate.as_bytes()),
        Err(ManifestError::InvalidEncoding)
    );
    let mut value: Value = serde_json::from_slice(&bytes)?;
    value.as_object_mut().ok_or("not object")?.remove("cas");
    assert_eq!(
        BackupManifest::parse_lab_json(&serde_json::to_vec(&value)?),
        Err(ManifestError::InvalidEncoding)
    );
    let mut value: Value = serde_json::from_slice(&bytes)?;
    value["sqlite_snapshot"]["sha256"] = json!([1, 2]);
    assert_eq!(
        BackupManifest::parse_lab_json(&serde_json::to_vec(&value)?),
        Err(ManifestError::InvalidEncoding)
    );
    assert_eq!(
        BackupManifest::parse_lab_json(b"{} {}"),
        Err(ManifestError::InvalidEncoding)
    );
    let mut value: Value = serde_json::from_slice(&bytes)?;
    value["sqlite_snapshot"] = json!([7, vec![0; 32]]);
    assert_eq!(
        BackupManifest::parse_lab_json(&serde_json::to_vec(&value)?),
        Err(ManifestError::InvalidEncoding)
    );
    assert_eq!(
        BackupManifest::parse_lab_json(&vec![b' '; MAX_BACKUP_MANIFEST_BYTES + 1]),
        Err(ManifestError::TooLarge)
    );
    Ok(())
}
#[test]
fn parser_revalidates_semantics() -> TestResult {
    let base: Value = serde_json::from_slice(&fixture()?.to_lab_json()?)?;
    for (field, replacement, expected) in [
        ("version", json!(2), ManifestError::UnsupportedVersion),
        (
            "sqlite_schema",
            json!(CURRENT_SCHEMA_VERSION - 1),
            ManifestError::UnsupportedSchema,
        ),
        ("cas", json!("unknown"), ManifestError::UnknownCas),
    ] {
        let mut value = base.clone();
        value[field] = replacement;
        assert_eq!(
            BackupManifest::parse_lab_json(&serde_json::to_vec(&value)?),
            Err(expected)
        );
    }
    Ok(())
}
