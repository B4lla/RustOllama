//! Create-only journal for a backup-specific operating system key protector.
use crate::{
    BackupKeyVersion, BackupVaultError, LabBackupVault,
    storage::{lease, private_directory, regular_if_exists, source_stamp, sync_published_parent},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

const MAGIC: &[u8; 8] = b"RAIVLT\x01\0";
const RECORD_LEN: usize = 8 + 8 + 16 + 32;
pub(super) const MAX_WRAPPED: usize = 4096;
const MAX_GENERATIONS: usize = 64;
type Result<T> = std::result::Result<T, BackupVaultError>;

pub(super) trait NativeProtection {
    fn protect(&self, input: &[u8]) -> Result<Zeroizing<Vec<u8>>>;
    fn unprotect(&self, input: &[u8]) -> Result<Zeroizing<Vec<u8>>>;
}

pub(super) struct DiskBackupVault<P> {
    path: PathBuf,
    protector: P,
}

fn inaccessible(_: impl Sized) -> BackupVaultError {
    BackupVaultError::Unavailable
}

fn name(key: BackupKeyVersion) -> String {
    let hex = key.id().map(|b| format!("{b:02x}")).join("");
    format!("{:020}.{hex}.key", key.generation())
}

fn key_from_name(name: &str) -> Result<BackupKeyVersion> {
    let mut fields = name.split('.');
    let digits = fields.next().ok_or(BackupVaultError::InvalidState)?;
    let hex = fields.next().ok_or(BackupVaultError::InvalidState)?;
    if digits.len() != 20
        || !digits.bytes().all(|c| c.is_ascii_digit())
        || hex.len() != 32
        || !hex
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        || fields.next() != Some("key")
        || fields.next().is_some()
    {
        return Err(BackupVaultError::InvalidState);
    }
    let generation = digits.parse().map_err(|_| BackupVaultError::InvalidState)?;
    let mut id = [0; 16];
    for (i, byte) in id.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16)
            .map_err(|_| BackupVaultError::InvalidState)?;
    }
    BackupKeyVersion::from_parts(generation, id)
}

impl<P: NativeProtection> DiskBackupVault<P> {
    pub(super) fn open(path: &Path, protector: P) -> Result<Self> {
        private_directory(path).map_err(inaccessible)?;
        let path = fs::canonicalize(path).map_err(inaccessible)?;
        let vault = Self { path, protector };
        let _ = vault.active()?;
        Ok(vault)
    }

    fn inventory(&self) -> Result<BTreeMap<u64, BackupKeyVersion>> {
        let mut keys = BTreeMap::new();
        let mut ids = BTreeSet::new();
        for entry in fs::read_dir(&self.path).map_err(inaccessible)? {
            let entry = entry.map_err(inaccessible)?;
            if entry.file_name() == "instance.lock" {
                continue;
            }
            if keys.len() >= MAX_GENERATIONS {
                return Err(BackupVaultError::InvalidState);
            }
            let key = key_from_name(
                entry
                    .file_name()
                    .to_str()
                    .ok_or(BackupVaultError::InvalidState)?,
            )?;
            if !regular_if_exists(&entry.path()).map_err(inaccessible)?
                || !ids.insert(key.id())
                || keys.insert(key.generation(), key).is_some()
            {
                return Err(BackupVaultError::InvalidState);
            }
        }
        if keys.keys().copied().ne(1..=(keys.len() as u64)) {
            return Err(BackupVaultError::InvalidState);
        }
        Ok(keys)
    }

    fn read_key(&self, version: BackupKeyVersion) -> Result<Zeroizing<[u8; 32]>> {
        let path = self.path.join(name(version));
        let before = source_stamp(&fs::symlink_metadata(&path).map_err(inaccessible)?)
            .map_err(inaccessible)?;
        let mut file = File::open(&path).map_err(inaccessible)?;
        let opened = file.metadata().map_err(inaccessible)?;
        if source_stamp(&opened).map_err(inaccessible)? != before
            || opened.len() == 0
            || opened.len() > MAX_WRAPPED as u64
        {
            return Err(BackupVaultError::InvalidState);
        }
        let mut protected = vec![0; opened.len() as usize];
        file.read_exact(&mut protected).map_err(inaccessible)?;
        if file.read(&mut [0]).map_err(inaccessible)? != 0
            || source_stamp(&file.metadata().map_err(inaccessible)?).map_err(inaccessible)?
                != before
            || source_stamp(&fs::symlink_metadata(&path).map_err(inaccessible)?)
                .map_err(inaccessible)?
                != before
        {
            return Err(BackupVaultError::InvalidState);
        }
        let plain = self.protector.unprotect(&protected)?;
        if plain.len() != RECORD_LEN
            || !plain.starts_with(MAGIC)
            || plain[8..16] != version.generation().to_be_bytes()
            || plain[16..32] != version.id()
        {
            return Err(BackupVaultError::InvalidState);
        }
        let mut key = Zeroizing::new([0; 32]);
        key.copy_from_slice(&plain[32..]);
        Ok(key)
    }
}

impl<P: NativeProtection> LabBackupVault for DiskBackupVault<P> {
    fn active(&self) -> Result<Option<BackupKeyVersion>> {
        let _lease = lease(&self.path).map_err(inaccessible)?;
        let current = self.inventory()?.values().next_back().copied();
        if let Some(key) = current {
            self.read_key(key)?;
        }
        Ok(current)
    }

    fn unlock(&self, version: BackupKeyVersion) -> Result<Zeroizing<[u8; 32]>> {
        let _lease = lease(&self.path).map_err(inaccessible)?;
        if self.inventory()?.get(&version.generation()) != Some(&version) {
            return Err(BackupVaultError::UnknownKey);
        }
        self.read_key(version)
    }

    fn install(
        &self,
        expected: Option<BackupKeyVersion>,
        next: BackupKeyVersion,
        secret: Zeroizing<[u8; 32]>,
    ) -> Result<()> {
        let _lease = lease(&self.path).map_err(inaccessible)?;
        let keys = self.inventory()?;
        if expected != keys.values().next_back().copied() {
            return Err(BackupVaultError::StaleRotation);
        }
        if keys.len() >= MAX_GENERATIONS
            || next.generation() != keys.len() as u64 + 1
            || keys.values().any(|key| key.id() == next.id())
        {
            return Err(BackupVaultError::InvalidState);
        }
        if let Some(key) = expected {
            self.read_key(key)?;
        }
        let mut data = Zeroizing::new([0; RECORD_LEN]);
        data[..8].copy_from_slice(MAGIC);
        data[8..16].copy_from_slice(&next.generation().to_be_bytes());
        data[16..32].copy_from_slice(&next.id());
        data[32..].copy_from_slice(&secret[..]);
        let protected = self.protector.protect(&data[..])?;
        if protected.is_empty() || protected.len() > MAX_WRAPPED {
            return Err(BackupVaultError::InvalidState);
        }
        // Confirm that the adapter can recover this exact record before it
        // becomes active. Only wrapped material is ever staged on disk.
        if self.protector.unprotect(&protected)?[..] != data[..] {
            return Err(BackupVaultError::InvalidState);
        }
        let mut stage = tempfile::NamedTempFile::new_in(&self.path).map_err(inaccessible)?;
        stage.write_all(&protected).map_err(inaccessible)?;
        stage.as_file().sync_all().map_err(inaccessible)?;
        stage
            .persist_noclobber(self.path.join(name(next)))
            .map_err(|_| BackupVaultError::CommitUnknown)?;
        sync_published_parent(&self.path).map_err(|_| BackupVaultError::CommitUnknown)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{StoreError, rotate_lab_backup_key};

    // Test double for filesystem/rotation only. The Windows test exercises DPAPI.
    struct TestProtection;
    impl NativeProtection for TestProtection {
        fn protect(&self, input: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
            let mut out = Zeroizing::new(b"TEST".to_vec());
            out.extend(input.iter().map(|b| b ^ 0x5a));
            Ok(out)
        }
        fn unprotect(&self, input: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
            let bytes = input
                .strip_prefix(b"TEST")
                .ok_or(BackupVaultError::Unavailable)?;
            Ok(Zeroizing::new(bytes.iter().map(|b| b ^ 0x5a).collect()))
        }
    }
    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    fn private_vault_dir() -> std::io::Result<tempfile::TempDir> {
        let dir = tempfile::tempdir()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
        }
        Ok(dir)
    }

    #[tokio::test]
    async fn disk_vault_reopens_preserves_history_and_never_replaces_key_record() -> TestResult {
        let dir = private_vault_dir()?;
        let first = BackupKeyVersion::from_parts(1, [1; 16])?;
        let vault = DiskBackupVault::open(dir.path(), TestProtection)?;
        vault.install(None, first, Zeroizing::new([0xc3; 32]))?;
        let path = dir.path().join(name(first));
        let before = fs::read(&path)?;
        assert!(!before.windows(32).any(|w| w == [0xc3; 32]));
        let next = rotate_lab_backup_key(&vault, Some(first))?;
        assert_eq!(next.generation(), 2);
        let reopened = DiskBackupVault::open(dir.path(), TestProtection)?;
        assert_eq!(reopened.active()?, Some(next));
        assert_eq!(*reopened.unlock(first)?, [0xc3; 32]);
        assert!(matches!(
            rotate_lab_backup_key(&reopened, Some(first)),
            Err(StoreError::BackupVault(BackupVaultError::StaleRotation))
        ));
        assert_eq!(fs::read(path)?, before);
        Ok(())
    }

    #[tokio::test]
    async fn disk_vault_rejects_mismatched_selector_gaps_and_busy_directory() -> TestResult {
        let dir = private_vault_dir()?;
        let vault = DiskBackupVault::open(dir.path(), TestProtection)?;
        let first = rotate_lab_backup_key(&vault, None)?;
        let second = rotate_lab_backup_key(&vault, Some(first))?;
        let held = lease(dir.path())?;
        assert!(matches!(
            vault.unlock(second),
            Err(BackupVaultError::Unavailable)
        ));
        drop(held);

        let old_path = dir.path().join(name(first));
        let second_path = dir.path().join(name(second));
        fs::copy(&old_path, &second_path)?;
        assert!(matches!(
            vault.active(),
            Err(BackupVaultError::InvalidState)
        ));
        fs::remove_file(old_path)?;
        assert!(matches!(
            vault.active(),
            Err(BackupVaultError::InvalidState)
        ));
        Ok(())
    }
}
