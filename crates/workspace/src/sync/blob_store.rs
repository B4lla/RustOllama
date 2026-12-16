//! Offline Unix workspace blob adapter for one trusted scope/node directory.
//! Model-store remains responsible for model imports. This bounded adapter
//! implements the existing workspace BlobSink/BlobSource boundary, without
//! claiming product CAS, remote authorization, eviction or a lease journal.
use super::snapshot::{BlobSource, SnapshotError};
use super::transfer::ingress::{BlobSink, Stored};
use super::{Error, Hash, Lease, Mirror, Node, Revision, Scope, Stage, valid};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

const MAX_OBJECTS: usize = 16384;
const MAX_QUOTA: u64 = 512 * 1024 * 1024;
const BINDING: &[u8] = b"rustollama-workspace-blobs-v1";

#[derive(Debug)]
pub enum StoreError {
    Storage(crate::Error),
    Protocol(Error),
    Corrupt,
    Quota,
    Unsupported,
}
impl From<crate::Error> for StoreError {
    fn from(e: crate::Error) -> Self {
        Self::Storage(e)
    }
}
impl From<io::Error> for StoreError {
    fn from(e: io::Error) -> Self {
        Self::Storage(e.into())
    }
}
impl From<Error> for StoreError {
    fn from(e: Error) -> Self {
        Self::Protocol(e)
    }
}
type Result<T> = std::result::Result<T, StoreError>;
fn digest(bytes: &[u8]) -> Hash {
    Sha256::digest(bytes).into()
}
pub(super) fn hex(hash: Hash) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(hash.len() * 2);
    for byte in hash {
        encoded.push(char::from(DIGITS[usize::from(byte >> 4)]));
        encoded.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    encoded
}
fn hash_name(name: &str) -> bool {
    name.len() == 64
        && name
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn regular(path: &Path) -> Result<Option<fs::Metadata>> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    crate::plain(&meta)?;
    if !meta.is_file() {
        return Err(StoreError::Corrupt);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err(StoreError::Corrupt);
        }
    }
    Ok(Some(meta))
}
fn binding(scope: &Scope, node: &Node) -> Vec<u8> {
    let mut bytes = BINDING.to_vec();
    for h in [
        scope.workspace,
        scope.project,
        scope.policy,
        scope.epoch,
        node.id,
        node.epoch,
    ] {
        bytes.extend_from_slice(&h);
    }
    bytes
}

/// A single cooperating writer in an explicitly authorized private root.
/// All admitted bytes are retained until external administrative recovery.
/// No delete/GC API: retention is a conservative pin for this laboratory,
/// not a durable per-job reference count. Quota exhaustion fails closed.
pub struct Store {
    scope: Scope,
    node: Node,
    blobs: PathBuf,
    quota: u64,
    _lock: File,
}
impl Store {
    pub fn open(
        root: &Path,
        scope: Scope,
        node: Node,
        quota: u64,
        authorized: bool,
    ) -> Result<Self> {
        if !cfg!(unix) {
            return Err(StoreError::Unsupported);
        }
        if !authorized || !scope.valid() || !valid(node.id) || !valid(node.epoch) {
            return Err(Error::Scope.into());
        }
        if quota == 0 || quota > MAX_QUOTA {
            return Err(StoreError::Quota);
        }
        let root = crate::private_dir(root)?;
        super::snapshot::private_directory(&root).map_err(|_| StoreError::Corrupt)?;
        let lock_path = root.join("blobs.lock");
        let mut options = OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let lock = match options.open(&lock_path) {
            Ok(lock) => lock,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                regular(&lock_path)?.ok_or(StoreError::Corrupt)?;
                OpenOptions::new().read(true).write(true).open(&lock_path)?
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
        let marker = root.join("scope.binding");
        let expected = binding(&scope, &node);
        let blobs = root.join("blobs");
        if regular(&marker)?.is_some() {
            if crate::read_bounded(&marker, expected.len())? != expected {
                return Err(Error::Scope.into());
            }
            super::snapshot::private_directory(&blobs).map_err(|_| StoreError::Corrupt)?;
        } else {
            // Do not adopt unbound existing content or silently change scope.
            for entry in fs::read_dir(&root)? {
                if entry?.file_name() != "blobs.lock" {
                    return Err(StoreError::Corrupt);
                }
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                fs::DirBuilder::new().mode(0o700).create(&blobs)?;
            }
            #[cfg(not(unix))]
            fs::create_dir(&blobs)?;
            crate::sync_directory(&blobs)?;
            let mut temp = tempfile::NamedTempFile::new_in(&root)?;
            temp.write_all(&expected)?;
            temp.as_file().sync_all()?;
            temp.persist_noclobber(&marker).map_err(|e| e.error)?;
            crate::sync_directory(&root)?;
        }
        let store = Self {
            scope,
            node,
            blobs,
            quota,
            _lock: lock,
        };
        store.usage()?;
        Ok(store)
    }

    /// Check the exact scope and node incarnation before staging any I/O.
    pub(super) fn check_binding(&self, mirror: &Mirror) -> Result<()> {
        if self.scope != mirror.scope || self.node != mirror.node {
            return Err(Error::Scope.into());
        }
        Ok(())
    }

    /// Count all committed objects, including retained historical data.
    /// Unknown names, links and oversize objects stop the adapter.
    pub fn usage(&self) -> Result<(usize, u64)> {
        let (mut count, mut bytes) = (0usize, 0u64);
        for entry in fs::read_dir(&self.blobs)? {
            let entry = entry?;
            count += 1;
            if count > MAX_OBJECTS {
                return Err(StoreError::Quota);
            }
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| StoreError::Corrupt)?;
            if !hash_name(&name) {
                return Err(StoreError::Corrupt);
            }
            let meta = regular(&entry.path())?.ok_or(StoreError::Corrupt)?;
            if meta.len() > crate::MAX_FILE as u64 {
                return Err(StoreError::Corrupt);
            }
            bytes = bytes.checked_add(meta.len()).ok_or(StoreError::Quota)?;
            if bytes > self.quota {
                return Err(StoreError::Quota);
            }
        }
        Ok((count, bytes))
    }
    fn read(&self, hash: Hash, size: u64) -> Result<Option<Vec<u8>>> {
        if size > crate::MAX_FILE as u64 || !valid(hash) {
            return Err(Error::Limit.into());
        }
        let path = self.blobs.join(hex(hash));
        let Some(meta) = regular(&path)? else {
            return Ok(None);
        };
        if meta.len() != size {
            return Err(StoreError::Corrupt);
        }
        let bytes = crate::read_bounded(&path, crate::MAX_FILE)?;
        if bytes.len() as u64 != size || digest(&bytes) != hash {
            return Err(StoreError::Corrupt);
        }
        Ok(Some(bytes))
    }
    fn put(&mut self, hash: Hash, bytes: &[u8]) -> Result<()> {
        if bytes.len() > crate::MAX_FILE || digest(bytes) != hash {
            return Err(StoreError::Corrupt);
        }
        if self.read(hash, bytes.len() as u64)?.is_some() {
            return self.sync_blob(hash);
        }
        let (count, used) = self.usage()?;
        if count >= MAX_OBJECTS
            || used
                .checked_add(bytes.len() as u64)
                .ok_or(StoreError::Quota)?
                > self.quota
        {
            return Err(StoreError::Quota);
        }
        let mut temp = tempfile::NamedTempFile::new_in(&self.blobs)?;
        temp.write_all(bytes)?;
        temp.as_file().sync_all()?;
        temp.persist_noclobber(self.blobs.join(hex(hash)))
            .map_err(|e| e.error)?;
        self.sync_blob(hash)
    }
    fn sync_blob(&self, hash: Hash) -> Result<()> {
        File::open(self.blobs.join(hex(hash)))?.sync_all()?;
        crate::sync_directory(&self.blobs)?;
        Ok(())
    }

    /// Bind an ingress adapter to the exact live stage and target allowlist.
    /// Call through ingress::reuse/accept, which recheck the Mirror.
    pub fn ingress<'a>(
        &'a mut self,
        mirror: &mut Mirror,
        now: u64,
        stage: &Stage,
    ) -> Result<Ingress<'a>> {
        mirror.advance(now)?;
        if self.scope != stage.scope || self.node != stage.node {
            return Err(Error::Scope.into());
        }
        mirror.missing(stage)?;
        let pending = mirror
            .pending
            .as_ref()
            .filter(|p| &p.stage == stage)
            .ok_or(Error::Stale)?;
        Ok(Ingress {
            store: self,
            stage: stage.clone(),
            allowed: pending.revision.manifest.blobs(),
        })
    }

    /// Trusted, short-lived read view for a live stage or current head.
    /// Reads are allowlisted by the exact revision, not just known hashes.
    pub fn stage_source<'a>(
        &'a self,
        mirror: &mut Mirror,
        now: u64,
        stage: &Stage,
    ) -> Result<Source<'a>> {
        mirror.advance(now)?;
        if self.scope != stage.scope || self.node != stage.node {
            return Err(Error::Scope.into());
        }
        if !mirror.missing(stage)?.is_empty() {
            return Err(Error::Evidence.into());
        }
        let pending = mirror
            .pending
            .as_ref()
            .filter(|p| &p.stage == stage)
            .ok_or(Error::Stale)?;
        self.source(&pending.revision)
    }
    pub fn head_source<'a>(
        &'a self,
        mirror: &mut Mirror,
        now: u64,
        revision: Hash,
    ) -> Result<Source<'a>> {
        mirror.advance(now)?;
        self.check_binding(mirror)?;
        let head = mirror.head().ok_or(Error::State)?;
        if head.hash() != revision {
            return Err(Error::Stale.into());
        }
        self.source(head)
    }
    /// Read allowlist for an exact live lease; retained historical blobs
    /// alone never authorize access. No lease renewal or replay is inferred.
    pub(super) fn lease_source<'a>(
        &'a self,
        mirror: &mut Mirror,
        now: u64,
        lease: &Lease,
        revision: &Revision,
    ) -> Result<Source<'a>> {
        mirror.advance(now)?;
        self.check_binding(mirror)?;
        mirror.check_revision_lease(lease, revision)?;
        self.source(revision)
    }

    /// Verify every retained object of an authenticated revision before head recovery.
    pub fn verify_revision(&self, revision: &Revision, node: &Node) -> Result<()> {
        if revision.scope() != &self.scope || node != &self.node {
            return Err(Error::Scope.into());
        }
        for (hash, size) in revision.manifest().blobs() {
            self.read(hash, size)?.ok_or(StoreError::Corrupt)?;
            self.sync_blob(hash)?;
        }
        Ok(())
    }
    fn source<'a>(&'a self, revision: &Revision) -> Result<Source<'a>> {
        if revision.scope() != &self.scope {
            return Err(Error::Scope.into());
        }
        Ok(Source {
            store: self,
            allowed: revision.manifest.blobs(),
        })
    }
}
fn protocol(e: StoreError) -> Error {
    match e {
        StoreError::Protocol(e) => e,
        StoreError::Quota => Error::Limit,
        _ => Error::Evidence,
    }
}
pub struct Ingress<'a> {
    store: &'a mut Store,
    stage: Stage,
    allowed: BTreeMap<Hash, u64>,
}
impl Ingress<'_> {
    fn check(&self, stage: &Stage, hash: Hash, bytes: u64) -> std::result::Result<(), Error> {
        if stage != &self.stage || self.allowed.get(&hash) != Some(&bytes) {
            return Err(Error::Scope);
        }
        Ok(())
    }
    fn receipt(&self, hash: Hash, bytes: u64) -> Stored {
        let mut h = Sha256::new();
        h.update(b"rustollama-workspace-retained-blob-v1");
        h.update(self.stage.revision);
        h.update(self.stage.node.id);
        h.update(self.stage.node.epoch);
        h.update(self.stage.incarnation.to_be_bytes());
        h.update(self.stage.id.to_be_bytes());
        h.update(hash);
        h.update(bytes.to_be_bytes());
        Stored {
            evidence: h.finalize().into(),
            durable_and_pinned: true,
        }
    }
}
impl BlobSink for Ingress<'_> {
    fn lookup_and_pin(
        &mut self,
        stage: &Stage,
        hash: Hash,
        bytes: u64,
    ) -> std::result::Result<Option<Stored>, Error> {
        self.check(stage, hash, bytes)?;
        if self.store.read(hash, bytes).map_err(protocol)?.is_none() {
            return Ok(None);
        }
        self.store.sync_blob(hash).map_err(protocol)?;
        Ok(Some(self.receipt(hash, bytes)))
    }
    fn store_and_pin(
        &mut self,
        stage: &Stage,
        hash: Hash,
        bytes: &[u8],
    ) -> std::result::Result<Stored, Error> {
        self.check(stage, hash, bytes.len() as u64)?;
        self.store.put(hash, bytes).map_err(protocol)?;
        Ok(self.receipt(hash, bytes.len() as u64))
    }
}
pub struct Source<'a> {
    store: &'a Store,
    allowed: BTreeMap<Hash, u64>,
}
impl BlobSource for Source<'_> {
    fn read_blob(
        &mut self,
        scope: &Scope,
        hash: Hash,
        bytes: u64,
    ) -> super::snapshot::Result<Vec<u8>> {
        if scope != &self.store.scope || self.allowed.get(&hash) != Some(&bytes) {
            return Err(Error::Scope.into());
        }
        self.store
            .read(hash, bytes)
            .map_err(|_| SnapshotError::Integrity)?
            .ok_or(SnapshotError::Integrity)
    }
}
