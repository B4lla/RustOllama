//! Physical, private materialization of an exact revision from authorized
//! scoped blobs. No CAS implementation, persistent publication or sandbox.
//! The caller owns authorization, OS isolation, pinning and retention.
pub mod apply;
pub mod overlay;
pub mod source;
use super::{Encoding, Error, Hash, Lease, LineEndings, Mirror, Revision, Scope, Stage};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

#[derive(Debug)]
pub enum SnapshotError {
    Storage(crate::Error),
    Protocol(Error),
    Integrity,
    Unsupported,
}
impl From<crate::Error> for SnapshotError {
    fn from(e: crate::Error) -> Self {
        Self::Storage(e)
    }
}
impl From<io::Error> for SnapshotError {
    fn from(e: io::Error) -> Self {
        Self::Storage(e.into())
    }
}
impl From<Error> for SnapshotError {
    fn from(e: Error) -> Self {
        Self::Protocol(e)
    }
}
pub type Result<T> = std::result::Result<T, SnapshotError>;

/// Must return bytes from a verified, authorized CAS scope. Knowing a
/// digest alone never authorizes reading another project. The caller
/// must enforce the requested length before allocation or I/O.
pub trait BlobSource {
    fn read_blob(&mut self, scope: &Scope, hash: Hash, bytes: u64) -> Result<Vec<u8>>;
}

fn check_bytes(file: &super::File, bytes: &[u8]) -> Result<()> {
    let digest: Hash = Sha256::digest(bytes).into();
    if bytes.len() as u64 != file.bytes || digest != file.sha256 {
        return Err(SnapshotError::Integrity);
    }
    if file.encoding == Encoding::Utf8 {
        if std::str::from_utf8(bytes).is_err() || bytes.contains(&0) {
            return Err(SnapshotError::Integrity);
        }
        let mut lf = false;
        let mut crlf = false;
        let mut lone_cr = false;
        for (i, b) in bytes.iter().enumerate() {
            if *b == b'\n' {
                if i > 0 && bytes[i - 1] == b'\r' {
                    crlf = true;
                } else {
                    lf = true;
                }
            } else if *b == b'\r' && bytes.get(i + 1) != Some(&b'\n') {
                lone_cr = true;
            }
        }
        let observed = match (lf, crlf, lone_cr) {
            (false, false, false) => LineEndings::None,
            (true, false, false) => LineEndings::Lf,
            (false, true, false) => LineEndings::Crlf,
            (_, _, true) => LineEndings::Unknown,
            _ => LineEndings::Mixed,
        };
        if file.line_endings != LineEndings::Unknown && file.line_endings != observed {
            return Err(SnapshotError::Integrity);
        }
    }
    Ok(())
}

pub(super) fn private_directory(path: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(path)?;
    crate::plain(&meta)?;
    if !meta.is_dir() {
        return Err(SnapshotError::Integrity);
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

fn ensure_directory(path: &Path) -> Result<()> {
    #[cfg(unix)]
    let created = {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(path)
    };
    #[cfg(not(unix))]
    let created = fs::create_dir(path);
    match created {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    private_directory(path)
}

fn check_file(path: &Path, file: &super::File) -> Result<()> {
    let meta = fs::symlink_metadata(path)?;
    crate::plain(&meta)?;
    if !meta.is_file() || meta.len() != file.bytes {
        return Err(SnapshotError::Integrity);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode() & 0o7777;
        if mode != if file.executable { 0o700 } else { 0o600 } {
            return Err(SnapshotError::Integrity);
        }
    }
    #[cfg(not(unix))]
    if file.executable {
        return Err(SnapshotError::Unsupported);
    }
    check_bytes(file, &crate::read_bounded(path, crate::MAX_FILE)?)
}

/// A private copy owned by the host. Dropping cleans up the temporary
/// directory on a best-effort basis; close reports cleanup failures.
/// Never use the path as a sandbox or mutate a published live mirror.
pub struct Snapshot {
    directory: tempfile::TempDir,
    revision: Revision,
}

impl Snapshot {
    pub fn path(&self) -> &Path {
        self.directory.path()
    }
    pub fn revision(&self) -> &Revision {
        &self.revision
    }

    /// Check exact directory/file set, content, modes and link types.
    /// Only on a trusted quiescent tree; no race-free OS containment.
    pub fn verify(&self) -> Result<()> {
        private_directory(self.path())?;
        let mut dirs = BTreeSet::new();
        let mut files = BTreeMap::new();
        for root in self.revision.manifest().roots() {
            dirs.insert(self.path().join(root));
        }
        for file in self.revision.manifest().files() {
            let path = self.path().join(&file.path.root).join(&file.path.relative);
            for ancestor in path.ancestors().skip(1).take_while(|p| *p != self.path()) {
                dirs.insert(ancestor.to_path_buf());
            }
            files.insert(path, file);
        }
        let mut stack = vec![self.path().to_path_buf()];
        while let Some(dir) = stack.pop() {
            for entry in fs::read_dir(dir)? {
                let path = entry?.path();
                if dirs.remove(&path) {
                    private_directory(&path)?;
                    stack.push(path);
                } else if let Some(file) = files.remove(&path) {
                    check_file(&path, file)?;
                } else {
                    return Err(SnapshotError::Integrity);
                }
            }
        }
        if !dirs.is_empty() || !files.is_empty() {
            return Err(SnapshotError::Integrity);
        }
        Ok(())
    }

    /// Disarm automatic temporary-directory deletion for an unresolved
    /// host effect. Only an authorized recovery owner may remove this path.
    /// The pinned tempfile 3.19 API is used; no durable authority is created.
    pub fn retain_for_recovery(self) -> PathBuf {
        self.directory.into_path()
    }

    pub fn close(self) -> Result<()> {
        self.directory.close()?;
        Ok(())
    }
}

fn materialize(
    parent: &Path,
    revision: &Revision,
    source: &mut impl BlobSource,
) -> Result<Snapshot> {
    let parent = crate::private_dir(parent)?;
    private_directory(&parent)?;
    #[cfg(not(unix))]
    if revision.manifest().files().any(|f| f.executable) {
        return Err(SnapshotError::Unsupported);
    }
    let directory = tempfile::Builder::new()
        .prefix("revision-")
        .tempdir_in(parent)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700))?;
    }
    private_directory(directory.path())?;
    let mut dirs: BTreeSet<PathBuf> = BTreeSet::new();
    for root in revision.manifest().roots() {
        let path = directory.path().join(root);
        ensure_directory(&path)?;
        dirs.insert(path);
    }
    for file in revision.manifest().files() {
        let mut path = directory.path().join(&file.path.root);
        let parts = crate::segments(&file.path.relative)?;
        let (name, parents) = parts.split_last().ok_or(Error::Path)?;
        for part in parents {
            path.push(part);
            ensure_directory(&path)?;
            dirs.insert(path.clone());
        }
        path.push(name);
        let bytes = source.read_blob(revision.scope(), file.sha256, file.bytes)?;
        check_bytes(file, &bytes)?;
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut output = options.open(&path)?;
        output.write_all(&bytes)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            output.set_permissions(fs::Permissions::from_mode(if file.executable {
                0o700
            } else {
                0o600
            }))?;
        }
        output.sync_all()?;
    }
    // Children before parents; directory sync is Unix-only in the helper.
    let mut dirs: Vec<_> = dirs.into_iter().collect();
    dirs.sort_by_key(|path| std::cmp::Reverse(path.components().count()));
    for path in dirs {
        crate::sync_directory(&path)?;
    }
    crate::sync_directory(directory.path())?;
    let snapshot = Snapshot {
        directory,
        revision: revision.clone(),
    };
    snapshot.verify()?;
    Ok(snapshot)
}

/// Prepare an exact pending revision only after the Mirror has accepted
/// all scoped CAS receipts. This copy is not a Publication receipt.
pub fn prepare_stage(
    mirror: &mut Mirror,
    now: u64,
    stage: &Stage,
    parent: &Path,
    source: &mut impl BlobSource,
) -> Result<Snapshot> {
    mirror.advance(now)?;
    if !mirror.missing(stage)?.is_empty() {
        return Err(Error::Evidence.into());
    }
    let pending = mirror
        .pending
        .as_ref()
        .filter(|p| &p.stage == stage)
        .ok_or(Error::Stale)?;
    materialize(parent, &pending.revision, source)
}

/// Create a separate writable copy for a job on the current complete head.
/// The host must subsequently confirm the exact pin/lease and isolation,
/// recheck authorization and deadline, before running any code.
pub fn prepare_overlay(
    mirror: &mut Mirror,
    now: u64,
    revision: Hash,
    parent: &Path,
    source: &mut impl BlobSource,
) -> Result<Snapshot> {
    mirror.advance(now)?;
    let head = mirror.head().ok_or(Error::State)?;
    if head.hash() != revision {
        return Err(Error::Stale.into());
    }
    materialize(parent, head, source)
}

/// Materialize a clean copy of a live pinned revision, not a reconstruction
/// of previously modified job files. The caller must authorize the new copy,
/// coordinate cleanup and recheck time, isolation and physical authority.
pub(super) fn prepare_leased(
    mirror: &mut Mirror,
    now: u64,
    lease: &Lease,
    revision: &Revision,
    parent: &Path,
    source: &mut impl BlobSource,
) -> Result<Snapshot> {
    mirror.advance(now)?;
    mirror.check_revision_lease(lease, revision)?;
    materialize(parent, revision, source)
}
