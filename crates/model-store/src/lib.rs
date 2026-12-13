//! Standalone, offline CAS laboratory. Private trusted directory, one cooperating
//! writer, no runtime consumers, no downloads or destructive garbage collection.
pub mod acquisition;
pub mod catalog;
pub mod compatibility;
pub mod inventory;
pub mod marketplace;
pub mod ollama;
pub mod remote;
#[cfg(feature = "shared-cas-lab")]
pub mod shared;
pub mod upstream;

use ai_gguf_format::Metadata;
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fmt,
    fs::{self, File, OpenOptions},
    io::{self, BufReader, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

const RECORD_MAX: u64 = 64 * 1024;
const SCHEMA: u32 = 1;

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Json(serde_json::Error),
    UnsafePath,
    Busy,
    InvalidId,
    InvalidTag,
    Limit,
    Quota,
    Cancelled,
    Integrity,
    Exists,
    Schema,
    Stale,
    Missing,
    State,
    Unsupported,
    Protocol,
    Database,
    Scope,
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "I/O: {e}"),
            Self::Json(e) => write!(f, "record JSON: {e}"),
            other => write!(f, "model store: {other:?}"),
        }
    }
}
impl std::error::Error for Error {}
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Self::Json(e)
    }
}
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema: u32,
    pub blob_sha256: String,
    pub bytes: u64,
    pub metadata: Metadata,
    /// User-supplied label, not a verified publisher identity or URL.
    pub source: Option<String>,
    /// A checksum supplied by the caller is not proof of authenticity.
    pub matched_expected_checksum: bool,
}
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub max_import_bytes: u64,
    pub max_committed_blob_bytes: u64,
    pub metadata_bytes: u64,
}
#[derive(Debug, Serialize)]
pub struct Imported {
    pub manifest_sha256: String,
    pub manifest: Manifest,
    pub reused_blob: bool,
}
fn id_valid(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn require_id(s: &str) -> Result<()> {
    if id_valid(s) {
        Ok(())
    } else {
        Err(Error::InvalidId)
    }
}
fn tag_valid(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}
fn no_link(m: &fs::Metadata) -> Result<()> {
    if m.file_type().is_symlink() {
        return Err(Error::UnsafePath);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return Err(Error::UnsafePath);
        }
    }
    Ok(())
}
fn private_dir(p: &Path) -> Result<()> {
    let m = fs::symlink_metadata(p)?;
    no_link(&m)?;
    if !m.is_dir() {
        return Err(Error::UnsafePath);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if m.permissions().mode() & 0o077 != 0 {
            return Err(Error::UnsafePath);
        }
    }
    Ok(())
}
fn ensure_dir(p: &Path) -> Result<()> {
    #[cfg(unix)]
    let created = {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(p)
    };
    #[cfg(not(unix))]
    let created = fs::create_dir(p);
    match created {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    private_dir(p)
}
fn regular(p: &Path) -> Result<Option<fs::Metadata>> {
    let m = match fs::symlink_metadata(p) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    no_link(&m)?;
    if !m.is_file() {
        return Err(Error::UnsafePath);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if m.nlink() != 1 {
            return Err(Error::UnsafePath);
        }
    }
    Ok(Some(m))
}
fn existing(p: &Path) -> Result<fs::Metadata> {
    regular(p)?.ok_or_else(|| Error::Io(io::Error::from(io::ErrorKind::NotFound)))
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn copy_hash(
    mut input: impl Read,
    mut output: impl Write,
    max: u64,
    mut progress: impl FnMut(u64) -> bool,
) -> Result<(u64, String)> {
    let mut hash = Sha256::new();
    let mut total = 0_u64;
    let mut buffer = [0_u8; 64 * 1024];
    if !progress(0) {
        return Err(Error::Cancelled);
    }
    loop {
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        total = total.checked_add(n as u64).ok_or(Error::Limit)?;
        if total > max {
            return Err(Error::Limit);
        }
        hash.update(&buffer[..n]);
        output.write_all(&buffer[..n])?;
        if !progress(total) {
            return Err(Error::Cancelled);
        }
    }
    Ok((total, format!("{:x}", hash.finalize())))
}
fn verify_file(path: &Path, size: u64, hash: &str) -> Result<()> {
    verify_file_with_progress(path, size, hash, |_| true)
}
fn verify_file_with_progress(
    path: &Path,
    size: u64,
    hash: &str,
    progress: impl FnMut(u64) -> bool,
) -> Result<()> {
    if existing(path)?.len() != size {
        return Err(Error::Integrity);
    }
    let (actual_size, actual_hash) = copy_hash(File::open(path)?, io::sink(), size, progress)?;
    if actual_size != size || actual_hash != hash {
        return Err(Error::Integrity);
    }
    Ok(())
}
fn read_record(p: &Path) -> Result<Vec<u8>> {
    if existing(p)?.len() > RECORD_MAX {
        return Err(Error::Limit);
    }
    let mut data = Vec::new();
    File::open(p)?.take(RECORD_MAX + 1).read_to_end(&mut data)?;
    if data.len() as u64 > RECORD_MAX {
        return Err(Error::Limit);
    }
    Ok(data)
}
fn publish(temp: NamedTempFile, path: &Path) -> Result<()> {
    temp.as_file().sync_all()?;
    let _file = temp
        .persist_noclobber(path)
        .map_err(|e| Error::Io(e.error))?;
    // Unix directory metadata flush. Windows power-loss semantics not validated.
    #[cfg(unix)]
    if let Some(parent) = path.parent() {
        File::open(parent)?.sync_all()?;
    }
    Ok(())
}

pub struct Store {
    lock: File,
    root: PathBuf,
}
impl Drop for Store {
    fn drop(&mut self) {
        // A concurrent fork can briefly retain the open file description.
        // Release the lock explicitly so it does not outlive the store.
        let _ = FileExt::unlock(&self.lock);
    }
}
impl Store {
    /// Opens/initializes an explicitly provided existing private directory.
    /// Not an ACL or sandbox; no concurrent untrusted filesystem writers allowed.
    pub fn open(root: &Path) -> Result<Self> {
        Self::open_inner(root, true)
    }

    /// Requires a previously initialized store; never creates a lock or directories.
    pub fn open_existing(root: &Path) -> Result<Self> {
        Self::open_inner(root, false)
    }

    fn open_inner(root: &Path, initialize: bool) -> Result<Self> {
        private_dir(root)?;
        let root = root.canonicalize()?;
        let lock_path = root.join("model-store.lock");
        let _ = regular(&lock_path)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(initialize)
            .truncate(false)
            .open(lock_path)?;
        match FileExt::try_lock_exclusive(&lock) {
            Ok(()) => {}
            Err(e) if e.raw_os_error() == fs2::lock_contended_error().raw_os_error() => {
                return Err(Error::Busy);
            }
            Err(e) => return Err(e.into()),
        }
        for name in ["blobs", "manifests", "tags", "staging"] {
            if initialize {
                ensure_dir(&root.join(name))?;
            } else {
                private_dir(&root.join(name))?;
            }
        }
        // Never create a catalogue during the existing-only runtime path.
        // Old stores can still verify immutable manifests; catalogue lookup
        // requires the references directory and fails if it is absent.
        let references = root.join("references");
        if initialize {
            ensure_dir(&references)?;
        } else {
            match fs::symlink_metadata(&references) {
                Ok(_) => private_dir(&references)?,
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok(Self { lock, root })
    }
    fn blob(&self, id: &str) -> Result<PathBuf> {
        require_id(id)?;
        Ok(self.root.join("blobs").join(id))
    }
    fn manifest_path(&self, id: &str) -> Result<PathBuf> {
        require_id(id)?;
        Ok(self.root.join("manifests").join(id))
    }
    fn tag_path(&self, tag: &str) -> Result<PathBuf> {
        if !tag_valid(tag) {
            return Err(Error::InvalidTag);
        }
        Ok(self.root.join("tags").join(format!("tag-{tag}")))
    }
    pub fn committed_bytes(&self) -> Result<u64> {
        let mut total = 0_u64;
        for item in fs::read_dir(self.root.join("blobs"))? {
            let item = item?;
            let name = item.file_name();
            require_id(name.to_str().ok_or(Error::InvalidId)?)?;
            total = total
                .checked_add(existing(&item.path())?.len())
                .ok_or(Error::Limit)?;
        }
        Ok(total)
    }
    /// Copies source into staging; checks the staged bytes, not a second read of source.
    /// Callback returns false to cancel. No blob becomes active in a runtime.
    pub fn import(
        &self,
        source_path: &Path,
        source: Option<&str>,
        expected: Option<&str>,
        limits: Limits,
        progress: impl FnMut(u64) -> bool,
    ) -> Result<Imported> {
        self.import_checked(source_path, source, expected, None, limits, progress)
    }

    fn import_checked(
        &self,
        source_path: &Path,
        source: Option<&str>,
        expected: Option<&str>,
        expected_size: Option<u64>,
        limits: Limits,
        progress: impl FnMut(u64) -> bool,
    ) -> Result<Imported> {
        if limits.max_import_bytes == 0
            || limits.max_committed_blob_bytes == 0
            || limits.metadata_bytes < 25
        {
            return Err(Error::Limit);
        }
        if let Some(v) = expected {
            require_id(v)?;
        }
        if source.is_some_and(|s| s.len() > 4096 || s.chars().any(char::is_control)) {
            return Err(Error::Limit);
        }
        let source_size = existing(source_path)?.len();
        if expected_size.is_some_and(|n| n != source_size) {
            return Err(Error::Integrity);
        }
        if source_size > limits.max_import_bytes {
            return Err(Error::Limit);
        }
        let mut input = File::open(source_path)?;
        ai_gguf_format::read_header(&mut input)?;
        input.seek(SeekFrom::Start(0))?;
        let mut staged = NamedTempFile::new_in(self.root.join("staging"))?;
        let (bytes, hash) = copy_hash(
            input,
            staged.as_file_mut(),
            limits.max_import_bytes,
            progress,
        )?;
        if bytes != source_size || expected.is_some_and(|v| v != hash.as_str()) {
            return Err(Error::Integrity);
        }
        staged.as_file_mut().seek(SeekFrom::Start(0))?;
        let metadata = ai_gguf_format::read_metadata(
            BufReader::new(staged.as_file_mut()),
            limits.metadata_bytes,
        )?;
        let manifest = Manifest {
            schema: SCHEMA,
            blob_sha256: hash.clone(),
            bytes,
            metadata,
            source: source.map(str::to_owned),
            matched_expected_checksum: expected.is_some(),
        };
        let record = serde_json::to_vec(&manifest)?;
        if record.len() as u64 > RECORD_MAX {
            return Err(Error::Limit);
        }
        let manifest_sha256 = digest(&record);
        let manifest_path = self.manifest_path(&manifest_sha256)?;
        let blob = self.blob(&hash)?;
        let reused_blob = regular(&blob)?.is_some();
        let committed = self.committed_bytes()?;
        let required = if reused_blob {
            committed
        } else {
            committed.checked_add(bytes).ok_or(Error::Limit)?
        };
        if required > limits.max_committed_blob_bytes {
            return Err(Error::Quota);
        }
        // Never trust a preexisting blob merely because its filename matches.
        if reused_blob {
            verify_file(&blob, bytes, &hash)?;
        }
        if regular(&manifest_path)?.is_some() && read_record(&manifest_path)? != record {
            return Err(Error::Integrity);
        }
        if !reused_blob {
            publish(staged, &blob)?;
        }
        if regular(&manifest_path)?.is_none() {
            let mut temp = NamedTempFile::new_in(self.root.join("staging"))?;
            temp.write_all(&record)?;
            publish(temp, &manifest_path)?;
        }
        Ok(Imported {
            manifest_sha256,
            manifest,
            reused_blob,
        })
    }
    /// Reads an immutable manifest; does not establish that its blob is present or intact.
    pub fn inspect(&self, id: &str) -> Result<Manifest> {
        let bytes = read_record(&self.manifest_path(id)?)?;
        if digest(&bytes) != id {
            return Err(Error::Integrity);
        }
        let m: Manifest = serde_json::from_slice(&bytes)?;
        if m.schema != SCHEMA {
            return Err(Error::Schema);
        }
        require_id(&m.blob_sha256)?;
        Ok(m)
    }
    /// Rehashes the complete blob; never claims a runtime can load its tensors.
    pub fn verify(&self, id: &str) -> Result<Manifest> {
        self.verify_bounded(id, u64::MAX)
    }

    /// Bound work before opening the blob. No parser or runtime is launched.
    pub fn verify_bounded(&self, id: &str, max_bytes: u64) -> Result<Manifest> {
        self.verify_bounded_with_progress(id, max_bytes, |_| true)
    }

    /// Same complete blob verification, with cooperative cancellation after
    /// each bounded read. No successful receipt until size and hash agree.
    pub fn verify_bounded_with_progress(
        &self,
        id: &str,
        max_bytes: u64,
        mut progress: impl FnMut(u64) -> bool,
    ) -> Result<Manifest> {
        if !progress(0) {
            return Err(Error::Cancelled);
        }
        let m = self.inspect(id)?;
        if m.bytes == 0 || m.bytes > max_bytes {
            return Err(Error::Limit);
        }
        verify_file_with_progress(
            &self.blob(&m.blob_sha256)?,
            m.bytes,
            &m.blob_sha256,
            progress,
        )?;
        Ok(m)
    }
    /// Return the recorded blob's local path under this store's lease.
    /// This does not read or authenticate the weights. A runner must check
    /// size, hash and compatibility before use, and keep the lease during use.
    pub fn locate(&self, id: &str) -> Result<(Manifest, PathBuf)> {
        let manifest = self.inspect(id)?;
        let blob = self.blob(&manifest.blob_sha256)?;
        if existing(&blob)?.len() != manifest.bytes {
            return Err(Error::Integrity);
        }
        Ok((manifest, blob))
    }

    /// Create-only tag. Updating/deleting references waits for lease/GC design.
    pub fn tag(&self, tag: &str, id: &str) -> Result<()> {
        let path = self.tag_path(tag)?;
        if regular(&path)?.is_some() || self.catalog_tag(tag)?.is_some() {
            return Err(Error::Exists);
        }
        let summary = self.reference_summary()?;
        // Freeze the legacy baseline after the first event. A later tag
        // creation is a journal event, not an edit to the baseline.
        if summary.head.generation != 0 {
            self.change_reference(
                &summary.head,
                catalog::Change::SetTag {
                    tag: tag.into(),
                    expected: None,
                    manifest: id.into(),
                },
            )?;
            return Ok(());
        }
        if summary.tags >= catalog::MAX_INVENTORY {
            return Err(Error::Limit);
        }
        self.verify(id)?;
        let mut temp = NamedTempFile::new_in(self.root.join("staging"))?;
        temp.write_all(id.as_bytes())?;
        publish(temp, &path)
    }
    pub fn resolve_tag(&self, tag: &str) -> Result<String> {
        self.catalog_tag(tag)?
            .and_then(|v| v.current)
            .ok_or(Error::Missing)
    }
    /// Enumerate at most `max` manifests, rejecting rather than returning an incomplete list.
    pub fn list(&self, max: usize) -> Result<Vec<String>> {
        let mut ids = Vec::new();
        for item in fs::read_dir(self.root.join("manifests"))? {
            let item = item?;
            if ids.len() >= max {
                return Err(Error::Limit);
            }
            let name = item
                .file_name()
                .into_string()
                .map_err(|_| Error::InvalidId)?;
            self.inspect(&name)?;
            ids.push(name);
        }
        ids.sort_unstable();
        Ok(ids)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[cfg(unix)]
    fn dropping_store_unlocks_even_if_a_fork_inherits_the_descriptor() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir()?;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
        let store = Store::open(dir.path())?;
        let inherited_descriptor = store.lock.try_clone()?;
        drop(store);
        let reopened = Store::open_existing(dir.path())?;
        drop(reopened);
        drop(inherited_descriptor);
        Ok(())
    }

    #[test]
    fn sha256_known_vector() -> Result<()> {
        let (size, hash) = copy_hash(&b"abc"[..], io::sink(), 3, |_| true)?;
        assert_eq!(size, 3);
        assert_eq!(
            hash,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        Ok(())
    }
}
