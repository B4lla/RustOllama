//! F01-R14 internal backup metadata contract. No I/O, encryption, key access,
//! authorization or restore. Even a matching digest proves neither secrecy nor authenticity.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{error::Error, fmt};

pub const BACKUP_MANIFEST_VERSION: u16 = 1;
// Defensive limit for this fixed-shape laboratory JSON, not a product quota.
pub const MAX_BACKUP_MANIFEST_BYTES: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManifestError {
    InvalidEncoding,
    TooLarge,
    UnsupportedVersion,
    UnsupportedSchema,
    UnknownCas,
    EmptyPayload,
    SizeOverflow,
}
impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidEncoding => "invalid backup metadata encoding",
            Self::TooLarge => "backup metadata exceeds laboratory limit",
            Self::UnsupportedVersion => "unsupported backup metadata version",
            Self::UnsupportedSchema => "unsupported backup source schema",
            Self::UnknownCas => "CAS inventory unknown",
            Self::EmptyPayload => "empty backup payload descriptor",
            Self::SizeOverflow => "backup payload size overflow",
        })
    }
}
impl Error for ManifestError {}

/// Receipt for bytes claimed to be ciphertext by a future trusted producer.
/// The digest is over those bytes, not plaintext or a key. This type cannot
/// establish that the producer actually encrypted anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CiphertextReceipt {
    pub bytes: u64,
    pub sha256: [u8; 32],
}
impl CiphertextReceipt {
    pub fn matches_bytes(&self, candidate: &[u8]) -> bool {
        if self.bytes == 0 || u64::try_from(candidate.len()).ok() != Some(self.bytes) {
            return false;
        }
        let digest: [u8; 32] = Sha256::digest(candidate).into();
        digest == self.sha256
    }
}

/// A missing/unsupported inventory must never be treated as an empty CAS.
/// VerifiedEmpty is a claim requiring future evidence under the snapshot lease.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum CasInventory {
    Unknown,
    VerifiedEmpty,
    Included(CiphertextReceipt),
}

// Fixed logical inventory: one consistent SQLite snapshot, plus referenced CAS
// if any. No filenames, keys, vault, WAL/SHM/journal, lease, logs, caches,
// model binaries or arbitrary workspace files can be represented as entries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestFields {
    version: u16,
    sqlite_schema: i64,
    sqlite_snapshot: CiphertextReceipt,
    cas: CasInventory,
}

/// Structurally checked laboratory manifest. No public deserialization bypass;
/// parsing is bounded and always validates. Not a signed/on-disk backup format.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupManifest(ManifestFields);
impl BackupManifest {
    pub fn new(
        sqlite_schema: i64,
        sqlite_snapshot: CiphertextReceipt,
        cas: CasInventory,
    ) -> Result<Self, ManifestError> {
        Self::validate(ManifestFields {
            version: BACKUP_MANIFEST_VERSION,
            sqlite_schema,
            sqlite_snapshot,
            cas,
        })
    }
    fn validate(fields: ManifestFields) -> Result<Self, ManifestError> {
        if fields.version != BACKUP_MANIFEST_VERSION {
            return Err(ManifestError::UnsupportedVersion);
        }
        // Current source schema only: historical restore compatibility remains open.
        if fields.sqlite_schema != crate::storage::SCHEMA {
            return Err(ManifestError::UnsupportedSchema);
        }
        if fields.sqlite_snapshot.bytes == 0 {
            return Err(ManifestError::EmptyPayload);
        }
        match fields.cas {
            CasInventory::Unknown => return Err(ManifestError::UnknownCas),
            CasInventory::VerifiedEmpty => {}
            CasInventory::Included(receipt) => {
                if receipt.bytes == 0 {
                    return Err(ManifestError::EmptyPayload);
                }
                fields
                    .sqlite_snapshot
                    .bytes
                    .checked_add(receipt.bytes)
                    .ok_or(ManifestError::SizeOverflow)?;
            }
        }
        Ok(Self(fields))
    }
    pub fn parse_lab_json(input: &[u8]) -> Result<Self, ManifestError> {
        if input.len() > MAX_BACKUP_MANIFEST_BYTES {
            return Err(ManifestError::TooLarge);
        }
        // Redact serde error text: untrusted keys/values may contain secrets.
        // Serde structs also accept positional arrays. Require object shape first,
        // then decode the original bytes (not Value) so duplicates are rejected.
        let shape: serde_json::Value =
            serde_json::from_slice(input).map_err(|_| ManifestError::InvalidEncoding)?;
        if !shape.is_object()
            || !shape["sqlite_snapshot"].is_object()
            || !(shape["cas"].is_string() || shape["cas"]["included"].is_object())
        {
            return Err(ManifestError::InvalidEncoding);
        }
        let fields = serde_json::from_slice(input).map_err(|_| ManifestError::InvalidEncoding)?;
        Self::validate(fields)
    }
    pub fn to_lab_json(&self) -> Result<Vec<u8>, ManifestError> {
        let bytes = serde_json::to_vec(&self.0).map_err(|_| ManifestError::InvalidEncoding)?;
        if bytes.len() > MAX_BACKUP_MANIFEST_BYTES {
            return Err(ManifestError::TooLarge);
        }
        Ok(bytes)
    }
    pub fn sqlite_schema(&self) -> i64 {
        self.0.sqlite_schema
    }
    pub fn sqlite_snapshot(&self) -> CiphertextReceipt {
        self.0.sqlite_snapshot
    }
    pub fn cas(&self) -> CasInventory {
        self.0.cas
    }
    /// Sum of described payloads, excluding manifest, staging and other overhead.
    pub fn described_payload_bytes(&self) -> u64 {
        // Overflow and unknown inventory were rejected during construction.
        match self.0.cas {
            CasInventory::Included(receipt) => self.0.sqlite_snapshot.bytes + receipt.bytes,
            _ => self.0.sqlite_snapshot.bytes,
        }
    }
    /// There is deliberately no authorization transition in this laboratory.
    pub fn backup_authorized(&self) -> bool {
        false
    }
    pub fn restore_authorized(&self) -> bool {
        false
    }
}
