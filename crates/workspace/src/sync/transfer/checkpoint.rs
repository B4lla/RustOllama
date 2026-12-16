//! One bounded, private staging slot for a transfer prefix. No CAS and no
//! persistent mirror authority. Only the trusted host may open the directory
//! and explicitly reauthorize resume under a fresh, live stage.
use super::{Error, Hash, Mirror, Receiver, Stage};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

const MAGIC: &[u8; 8] = b"RUSTXFR1";
const HEADER: usize = 8 + 32 + 8 + 32;

#[derive(Debug)]
pub enum CheckpointError {
    Storage(crate::Error),
    Protocol(Error),
    Corrupt,
    Conflict,
}
impl From<crate::Error> for CheckpointError {
    fn from(value: crate::Error) -> Self {
        Self::Storage(value)
    }
}
impl From<io::Error> for CheckpointError {
    fn from(value: io::Error) -> Self {
        Self::Storage(value.into())
    }
}
impl From<Error> for CheckpointError {
    fn from(value: Error) -> Self {
        Self::Protocol(value)
    }
}
type Result<T> = std::result::Result<T, CheckpointError>;

fn key(stage: &Stage, hash: Hash, total: u64) -> Hash {
    let mut digest = Sha256::new();
    digest.update(b"rustollama-transfer-checkpoint-v1");
    for field in [
        stage.scope.workspace,
        stage.scope.project,
        stage.scope.policy,
        stage.scope.epoch,
        stage.node.id,
        stage.node.epoch,
        stage.revision,
        hash,
    ] {
        digest.update(field);
    }
    digest.update(total.to_be_bytes());
    // A restart creates a new stage/incarnation. These are deliberately
    // excluded from the storage key, never from live Mirror checks.
    digest.finalize().into()
}
fn digest(bytes: &[u8]) -> Hash {
    Sha256::digest(bytes).into()
}
fn require_private_file(path: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(path)?;
    crate::plain(&meta)?;
    if !meta.is_file() {
        return Err(crate::Error::UnsafePath.into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err(crate::Error::UnsafePath.into());
        }
    }
    Ok(())
}

struct Record {
    key: Hash,
    bytes: Vec<u8>,
}

/// A cooperating writer owns one slot in an existing trusted private
/// directory outside the shared source. The caller owns slot quotas,
/// retention and cleanup; no directory traversal or automatic deletion.
/// Not safe against a hostile concurrent local filesystem writer.
pub struct Store {
    root: PathBuf,
    _lock: File,
}
impl Store {
    pub fn open(root: &Path) -> Result<Self> {
        let root = crate::private_dir(root)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if fs::metadata(&root)?.permissions().mode() & 0o077 != 0 {
                return Err(crate::Error::UnsafePath.into());
            }
        }
        let path = root.join("transfer.lock");
        let mut options = OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let lock = match options.open(&path) {
            Ok(lock) => lock,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                require_private_file(&path)?;
                OpenOptions::new().read(true).write(true).open(&path)?
            }
            Err(e) => return Err(e.into()),
        };
        fs2::FileExt::try_lock_exclusive(&lock).map_err(|e| {
            if e.raw_os_error() == fs2::lock_contended_error().raw_os_error() {
                crate::Error::Busy
            } else {
                crate::Error::Io(e)
            }
        })?;
        Ok(Self { root, _lock: lock })
    }

    fn path(&self) -> PathBuf {
        self.root.join("transfer.checkpoint")
    }

    fn read(&self) -> Result<Option<Record>> {
        let path = self.path();
        match fs::symlink_metadata(&path) {
            Ok(_) => require_private_file(&path)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        }
        let raw = crate::read_bounded(&path, HEADER + crate::MAX_FILE)?;
        if raw.len() < HEADER || &raw[..8] != MAGIC {
            return Err(CheckpointError::Corrupt);
        }
        let key = raw[8..40]
            .try_into()
            .map_err(|_| CheckpointError::Corrupt)?;
        let len = u64::from_be_bytes(
            raw[40..48]
                .try_into()
                .map_err(|_| CheckpointError::Corrupt)?,
        );
        let expected: Hash = raw[48..80]
            .try_into()
            .map_err(|_| CheckpointError::Corrupt)?;
        let bytes = &raw[HEADER..];
        if len != bytes.len() as u64 || digest(bytes) != expected {
            return Err(CheckpointError::Corrupt);
        }
        Ok(Some(Record {
            key,
            bytes: bytes.to_vec(),
        }))
    }

    /// Save a live prefix, never regress or overwrite a different transfer.
    /// Data is synced before atomic replacement; sync of the containing
    /// directory is implemented by the workspace helper on Unix only.
    /// An error after replacement requires reopening and inspecting the slot.
    pub fn save(&mut self, mirror: &mut Mirror, now: u64, receiver: &Receiver) -> Result<()> {
        receiver.check(mirror, now, &receiver.stage)?;
        let binding = key(&receiver.stage, receiver.hash, receiver.total);
        let previous = self.read()?;
        if let Some(record) = &previous {
            if record.key != binding || !receiver.bytes.starts_with(&record.bytes) {
                return Err(CheckpointError::Conflict);
            }
            if record.bytes == receiver.bytes {
                return Ok(());
            }
        }
        let mut temp = tempfile::NamedTempFile::new_in(&self.root)?;
        temp.write_all(MAGIC)?;
        temp.write_all(&binding)?;
        temp.write_all(&(receiver.bytes.len() as u64).to_be_bytes())?;
        temp.write_all(&digest(&receiver.bytes))?;
        temp.write_all(&receiver.bytes)?;
        temp.as_file().sync_all()?;
        if previous.is_some() {
            temp.persist(self.path()).map_err(|e| e.error)?;
        } else {
            temp.persist_noclobber(self.path()).map_err(|e| e.error)?;
        }
        crate::sync_directory(&self.root)?;
        Ok(())
    }

    /// A new live Mirror must independently authorize the exact revision,
    /// blob and node epoch. The checkpoint is only bytes, never permission.
    /// No implicit adoption of a previous epoch or different revision.
    pub fn restore(
        &self,
        mirror: &mut Mirror,
        now: u64,
        stage: Stage,
        hash: Hash,
        resume_confirmed: bool,
    ) -> Result<Option<Receiver>> {
        if !resume_confirmed {
            return Err(Error::Scope.into());
        }
        let mut receiver = Receiver::begin(mirror, now, stage, hash)?;
        let Some(record) = self.read()? else {
            return Ok(None);
        };
        if record.key != key(&receiver.stage, hash, receiver.total) {
            return Err(CheckpointError::Conflict);
        }
        let len = record.bytes.len() as u64;
        if len > receiver.total || (len == receiver.total && digest(&record.bytes) != hash) {
            return Err(CheckpointError::Corrupt);
        }
        receiver.complete = len == receiver.total;
        receiver.bytes = record.bytes;
        Ok(Some(receiver))
    }

    /// Explicit local cleanup after CAS handoff, cancellation or revoked
    /// transfer. Match the exact slot binding even when stage is no longer
    /// live; the trusted host authorizes deletion independently.
    /// Corrupt records require separate administrative recovery.
    pub fn discard(&mut self, stage: &Stage, hash: Hash, total: u64) -> Result<bool> {
        let Some(record) = self.read()? else {
            return Ok(false);
        };
        if record.key != key(stage, hash, total) {
            return Err(CheckpointError::Conflict);
        }
        fs::remove_file(self.path())?;
        crate::sync_directory(&self.root)?;
        Ok(true)
    }
}
