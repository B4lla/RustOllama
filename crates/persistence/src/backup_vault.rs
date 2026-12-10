//! Backup-only key routing. Native secure storage and durable CAS are
//! intentionally delegated to a trusted platform vault implementation.
use crate::{BackupEnvelopeError, BackupLabKey, OpenedLabBackup, StoreError, backup_envelope};
use ring::rand::{SecureRandom, SystemRandom};
use zeroize::Zeroizing;

/// Public selector authenticated by the v2 envelope. Not key material.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct BackupKeyVersion {
    generation: u64,
    id: [u8; 16],
}

impl BackupKeyVersion {
    pub fn from_parts(generation: u64, id: [u8; 16]) -> Result<Self, BackupVaultError> {
        if generation == 0 || id == [0; 16] {
            return Err(BackupVaultError::InvalidState);
        }
        Ok(Self { generation, id })
    }

    pub fn generation(self) -> u64 {
        self.generation
    }
    pub fn id(self) -> [u8; 16] {
        self.id
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BackupVaultError {
    Unavailable,
    NoActiveKey,
    StaleRotation,
    CommitUnknown,
    UnknownKey,
    InvalidState,
}

impl std::fmt::Display for BackupVaultError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unavailable => "backup key vault unavailable",
            Self::NoActiveKey => "no backup key enrolled",
            Self::StaleRotation => "backup key rotation no longer matches the active key",
            Self::CommitUnknown => {
                "backup key rotation not confirmed; inspect active key before retrying"
            }
            Self::UnknownKey => "backup key unavailable for this archive",
            Self::InvalidState => "invalid backup key state",
        })
    }
}
impl std::error::Error for BackupVaultError {}

/// Trusted platform adapter. Must keep root secrets out of SQLite, logs,
/// providers, and archives. Operations never authorize an export or restore.
pub trait LabBackupVault {
    fn active(&self) -> Result<Option<BackupKeyVersion>, BackupVaultError>;

    /// Exact lookup only. No fallback to active or another historical key.
    fn unlock(&self, version: BackupKeyVersion) -> Result<Zeroizing<[u8; 32]>, BackupVaultError>;

    /// Compare expected current selector and atomically install the new
    /// immutable key and selector, or change nothing. Preserve every prior
    /// version. The vault must recheck generation succession, selector
    /// uniqueness, and rejection of stale expected values at the commit point.
    /// A lost acknowledgment must return CommitUnknown; never silently retry.
    fn install(
        &self,
        expected: Option<BackupKeyVersion>,
        next: BackupKeyVersion,
        secret: Zeroizing<[u8; 32]>,
    ) -> Result<(), BackupVaultError>;
}

pub fn rotate_lab_backup_key(
    vault: &dyn LabBackupVault,
    expected: Option<BackupKeyVersion>,
) -> crate::Result<BackupKeyVersion> {
    let active = vault.active().map_err(StoreError::BackupVault)?;
    if active != expected {
        return Err(StoreError::BackupVault(BackupVaultError::StaleRotation));
    }
    let generation = expected
        .map_or(0, BackupKeyVersion::generation)
        .checked_add(1)
        .ok_or(StoreError::BackupVault(BackupVaultError::InvalidState))?;
    let random = SystemRandom::new();
    let mut id = [0; 16];
    let mut secret = Zeroizing::new([0; 32]);
    random
        .fill(&mut id)
        .and_then(|_| random.fill(&mut secret[..]))
        .map_err(|_| StoreError::BackupEnvelope(BackupEnvelopeError::RandomUnavailable))?;
    let next = BackupKeyVersion::from_parts(generation, id).map_err(StoreError::BackupVault)?;
    vault
        .install(expected, next, secret)
        .map_err(StoreError::BackupVault)?;
    Ok(next)
}

/// Use the active key selected when this export starts. Rotation racing an
/// in-flight operation does not invalidate the historical key or its archive.
pub fn seal_versioned_lab_backup(
    vault: &dyn LabBackupVault,
    sqlite: &[u8],
    blobs: &[&[u8]],
) -> crate::Result<Vec<u8>> {
    let version = vault
        .active()
        .map_err(StoreError::BackupVault)?
        .ok_or(StoreError::BackupVault(BackupVaultError::NoActiveKey))?;
    let key = BackupLabKey::from_secret(vault.unlock(version).map_err(StoreError::BackupVault)?);
    let mut prefix = [0; backup_envelope::VERSIONED_PREFIX_LEN];
    prefix[..8].copy_from_slice(backup_envelope::VERSIONED_MAGIC);
    prefix[8..16].copy_from_slice(&version.generation.to_be_bytes());
    prefix[16..].copy_from_slice(&version.id);
    backup_envelope::seal_with_prefix(&key, sqlite, blobs, &prefix)
        .map_err(StoreError::BackupEnvelope)
}

/// The clear selector is only a single lookup hint. Authentication binds it
/// to the ciphertext; malformed or unknown selectors never try other keys.
pub fn open_versioned_lab_backup(
    vault: &dyn LabBackupVault,
    input: &[u8],
) -> crate::Result<OpenedLabBackup> {
    use backup_envelope::{VERSIONED_MAGIC, VERSIONED_PREFIX_LEN};
    backup_envelope::check_shape(input, VERSIONED_MAGIC, VERSIONED_PREFIX_LEN)
        .map_err(StoreError::BackupEnvelope)?;
    let bad_format = || StoreError::BackupEnvelope(BackupEnvelopeError::Format);
    let generation = u64::from_be_bytes(input[8..16].try_into().map_err(|_| bad_format())?);
    let id = input[16..32].try_into().map_err(|_| bad_format())?;
    let selector = BackupKeyVersion::from_parts(generation, id).map_err(|_| bad_format())?;
    let key = BackupLabKey::from_secret(vault.unlock(selector).map_err(StoreError::BackupVault)?);
    backup_envelope::open_with_prefix(&key, input, VERSIONED_MAGIC, VERSIONED_PREFIX_LEN)
        .map_err(StoreError::BackupEnvelope)
}
