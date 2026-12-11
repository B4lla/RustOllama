//! F20/F22 independent physical cache for opaque, reviewed runtime artifacts.
//! Not a GGUF store, SDK loader, RPC protocol or production CAS integration.
//! One cooperating owner of a trusted private root; no hostile FS writers.
use crate::accelerator::{self, Backend, CompileCacheKey, Device, Digest, Format, Task};
use fs2::FileExt;
use sha2::{Digest as Hash, Sha256};
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    marker::PhantomData,
    path::{Path, PathBuf},
};
use tempfile::Builder;

const ROOT_MAGIC: &[u8; 8] = b"RAICACH1";
const ENTRY_MAGIC: &[u8; 8] = b"RAIART01";
const HEADER_BYTES: u64 = 120;
const ROOT_BYTES: u64 = 49;
const MAX_ENTRIES: usize = 4096;
const MAX_ROOT_BYTES: u64 = 1 << 40;
const MAX_STAGES: usize = 64;
const LOCK: &str = "cache.lock";
const MARKER: &str = "scope";
const STAGE_PREFIX: &str = ".stage-";

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Invalid,
    Limit,
    Quota,
    Busy,
    UnsafePath,
    Scope,
    Integrity,
    Conflict,
    Stale,
    Cancelled,
    RecoveryRequired,
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "runtime artifact cache: {self:?}")
    }
}
impl std::error::Error for Error {}
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Namespace {
    RpcTensor,
    OpenVinoCompiled,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Space {
    pub namespace: Namespace,
    pub scope: Digest,
    pub node: u64,
}
impl Space {
    fn encode(self) -> Result<[u8; ROOT_BYTES as usize]> {
        if self.scope == [0; 32] || self.node == 0 {
            return Err(Error::Scope);
        }
        let mut b = [0; ROOT_BYTES as usize];
        b[..8].copy_from_slice(ROOT_MAGIC);
        b[8] = match self.namespace {
            Namespace::RpcTensor => 1,
            Namespace::OpenVinoCompiled => 2,
        };
        b[9..17].copy_from_slice(&self.node.to_be_bytes());
        b[17..].copy_from_slice(&self.scope);
        Ok(b)
    }
}
/// Immutable tensor cache artifact, NOT activation/KV/session data. Every
/// digest is supplied by the reviewing host for the exact upstream build,
/// physical device, tensor identity/layout, driver and placement/config.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RpcKey {
    pub model: Digest,
    pub runtime: Digest,
    pub protocol: Digest,
    pub backend_build: Digest,
    pub device: Digest,
    pub driver: Digest,
    pub tensor: Digest,
    pub layout: Digest,
    pub configuration: Digest,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OvKey {
    pub target: CompileCacheKey,
    /// Source/conversion provenance and precision (not inferred from filename).
    pub source: Digest,
    pub conversion: Digest,
    pub precision: Digest,
}
/// Native static IR is not GenAI/GGUF. A distinct type and wire tag avoid
/// collisions with previous cache keys and retain their byte encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeOvKey {
    pub model: Digest,
    pub helper: Digest,
    pub build: Digest,
    pub exact_device: Digest,
    pub device_review: Digest,
    pub driver_review: Digest,
    pub configuration: Digest,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Rpc(RpcKey),
    OpenVino(OvKey),
    NativeOpenVino(NativeOvKey),
}
fn add(h: &mut Sha256, d: Digest) -> Result<()> {
    if d == [0; 32] {
        return Err(Error::Invalid);
    }
    h.update(d);
    Ok(())
}
/// Versioned, fixed-width encoding; never use Debug, JSON order or Rust enum
/// layout as stable identity. Digests bind bytes, not publisher authenticity.
pub fn identity(space: Space, key: Key) -> Result<Digest> {
    let mut h = Sha256::new();
    h.update(b"rust-ai-artifact-key-v1\0");
    h.update(space.encode()?);
    match (space.namespace, key) {
        (Namespace::RpcTensor, Key::Rpc(k)) => {
            h.update([1]);
            for d in [
                k.model,
                k.runtime,
                k.protocol,
                k.backend_build,
                k.device,
                k.driver,
                k.tensor,
                k.layout,
                k.configuration,
            ] {
                add(&mut h, d)?;
            }
        }
        (Namespace::OpenVinoCompiled, Key::OpenVino(k)) => {
            let t = k.target.target;
            if t.node != space.node || !accelerator::cache_matches(k.target, k.target) {
                return Err(Error::Invalid);
            }
            h.update([2]);
            h.update([
                match t.backend {
                    Backend::OpenVinoGenAi => 1,
                    Backend::OpenVinoGguf => 2,
                    _ => return Err(Error::Invalid),
                },
                match t.device {
                    Device::Cpu => 1,
                    Device::IntelArc => 2,
                    Device::IntelNpu => 3,
                },
                match t.format {
                    Format::Gguf => 1,
                    Format::OpenVinoIr => 2,
                },
                match t.task {
                    Task::Generation => 1,
                    Task::Embedding => 2,
                    Task::Reranking => 3,
                    Task::Classification => 4,
                    Task::ToolSelection => 5,
                    Task::Subagent => 6,
                },
            ]);
            for d in [
                t.device_id,
                t.model,
                t.runtime,
                t.driver,
                t.configuration,
                k.target.compiler,
                k.target.options,
                k.source,
                k.conversion,
                k.precision,
            ] {
                add(&mut h, d)?;
            }
        }
        (Namespace::OpenVinoCompiled, Key::NativeOpenVino(k)) => {
            h.update([3]);
            for digest in [
                k.model,
                k.helper,
                k.build,
                k.exact_device,
                k.device_review,
                k.driver_review,
                k.configuration,
            ] {
                add(&mut h, digest)?;
            }
        }
        _ => return Err(Error::Scope),
    }
    Ok(h.finalize().into())
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub max_entry_bytes: u64,
    pub max_total_bytes: u64,
    pub max_entries: usize,
}
impl Limits {
    fn validate(self) -> Result<()> {
        if self.max_entry_bytes == 0
            || self.max_entry_bytes > self.max_total_bytes
            || self.max_total_bytes > MAX_ROOT_BYTES
            || self.max_entries == 0
            || self.max_entries > MAX_ENTRIES
        {
            return Err(Error::Limit);
        }
        Ok(())
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Expected {
    pub bytes: u64,
    pub sha256: Digest,
    pub provenance: Digest,
}
impl Expected {
    fn validate(self, limits: Limits) -> Result<()> {
        if self.bytes == 0 || self.bytes > limits.max_entry_bytes {
            return Err(Error::Limit);
        }
        if self.sha256 == [0; 32] || self.provenance == [0; 32] {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    pub key: Digest,
    pub expected: Expected,
    pub created_at: u64,
}
impl Entry {
    fn header(self) -> [u8; HEADER_BYTES as usize] {
        let mut b = [0; HEADER_BYTES as usize];
        b[..8].copy_from_slice(ENTRY_MAGIC);
        b[8..40].copy_from_slice(&self.key);
        b[40..72].copy_from_slice(&self.expected.sha256);
        b[72..104].copy_from_slice(&self.expected.provenance);
        b[104..112].copy_from_slice(&self.created_at.to_be_bytes());
        b[112..120].copy_from_slice(&self.expected.bytes.to_be_bytes());
        b
    }
    fn decode(b: [u8; HEADER_BYTES as usize]) -> Result<Self> {
        if &b[..8] != ENTRY_MAGIC {
            return Err(Error::Integrity);
        }
        let mut key = [0; 32];
        key.copy_from_slice(&b[8..40]);
        let mut sha256 = [0; 32];
        sha256.copy_from_slice(&b[40..72]);
        let mut provenance = [0; 32];
        provenance.copy_from_slice(&b[72..104]);
        let mut at = [0; 8];
        at.copy_from_slice(&b[104..112]);
        let mut bytes = [0; 8];
        bytes.copy_from_slice(&b[112..120]);
        let created_at = u64::from_be_bytes(at);
        let bytes = u64::from_be_bytes(bytes);
        if key == [0; 32]
            || sha256 == [0; 32]
            || provenance == [0; 32]
            || created_at == 0
            || bytes == 0
        {
            return Err(Error::Integrity);
        }
        Ok(Self {
            key,
            expected: Expected {
                bytes,
                sha256,
                provenance,
            },
            created_at,
        })
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Staging {
    pub name: String,
    pub bytes: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StageReview {
    pub stage: Staging,
    pub sha256: Digest,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inventory {
    /// Headers structurally checked only; payload integrity checked on use.
    pub entries: Vec<Entry>,
    pub stages: Vec<Staging>,
    /// Logical file lengths (header + payload + staging), not disk allocation.
    pub artifact_bytes: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Insert {
    Published(Entry),
    Existing(Entry),
}

fn hex(id: Digest) -> String {
    let mut s = String::with_capacity(64);
    use std::fmt::Write as _;
    for b in id {
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}
fn unhex(s: &str) -> Result<Digest> {
    if s.len() != 64
        || !s
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    {
        return Err(Error::UnsafePath);
    }
    let mut out = [0; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).map_err(|_| Error::Integrity)?;
    }
    Ok(out)
}
fn stage_name(s: &str) -> bool {
    s.strip_prefix(STAGE_PREFIX).is_some_and(|tail| {
        !tail.is_empty()
            && tail.len() <= 64
            && tail
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    })
}
fn no_link(m: &Metadata) -> Result<()> {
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
fn regular(p: &Path) -> Result<Option<Metadata>> {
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
fn existing(p: &Path) -> Result<Metadata> {
    regular(p)?.ok_or(Error::Integrity)
}
fn sync_dir(p: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(p)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = p;
    Ok(())
}
fn copy_hash(
    input: &mut impl Read,
    output: &mut impl Write,
    bytes: u64,
    mut progress: impl FnMut(u64) -> bool,
) -> Result<Digest> {
    let mut h = Sha256::new();
    let mut total = 0u64;
    let mut buf = [0u8; 64 * 1024];
    if !progress(0) {
        return Err(Error::Cancelled);
    }
    while total < bytes {
        let size = (bytes - total).min(buf.len() as u64) as usize;
        let n = input.read(&mut buf[..size])?;
        if n == 0 {
            return Err(Error::Integrity);
        }
        h.update(&buf[..n]);
        output.write_all(&buf[..n])?;
        total += n as u64;
        if !progress(total) {
            return Err(Error::Cancelled);
        }
    }
    if input.read(&mut buf[..1])? != 0 {
        return Err(Error::Integrity);
    }
    Ok(h.finalize().into())
}
fn read_entry(p: &Path, id: Digest) -> Result<(File, Entry)> {
    let m = existing(p)?;
    if m.len() < HEADER_BYTES || m.len() > MAX_ROOT_BYTES {
        return Err(Error::Integrity);
    }
    let mut f = File::open(p)?;
    let mut header = [0; HEADER_BYTES as usize];
    f.read_exact(&mut header)?;
    let e = Entry::decode(header)?;
    if e.key != id || e.expected.bytes.checked_add(HEADER_BYTES) != Some(m.len()) {
        return Err(Error::Integrity);
    }
    Ok((f, e))
}
fn verify(p: &Path, id: Digest, expected: Expected) -> Result<(File, Entry)> {
    let (mut f, e) = read_entry(p, id)?;
    if e.expected != expected {
        return Err(Error::Conflict);
    }
    if copy_hash(&mut f, &mut io::sink(), expected.bytes, |_| true)? != expected.sha256 {
        return Err(Error::Integrity);
    }
    f.seek(SeekFrom::Start(HEADER_BYTES))?;
    Ok((f, e))
}

/// Borrowed reader keeps the exclusive cooperating root lock and prevents
/// mutating operations on this Cache while alive. Not an external-process
/// lease, and not a sandbox against other OS users or non-cooperating writers.
pub struct Verified<'a> {
    file: io::Take<File>,
    entry: Entry,
    _owner: PhantomData<&'a mut Cache>,
}
impl Verified<'_> {
    pub fn entry(&self) -> Entry {
        self.entry
    }
}
impl Read for Verified<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.file.read(buf)
    }
}

pub struct Cache {
    _lock: File,
    root: PathBuf,
    space: Space,
    limits: Limits,
}
impl Cache {
    pub fn space(&self) -> Space {
        self.space
    }

    /// New root only. Caller must verify trusted parent and Windows ACLs.
    /// Partial initialization on I/O failure is not automatically repaired.
    pub fn initialize(root: &Path, space: Space, limits: Limits) -> Result<Self> {
        let marker = space.encode()?;
        limits.validate()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new().mode(0o700).create(root)?;
        }
        #[cfg(not(unix))]
        fs::create_dir(root)?;
        private_dir(root)?;
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(root.join(LOCK))?
            .sync_all()?;
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(root.join(MARKER))?;
        f.write_all(&marker)?;
        f.sync_all()?;
        drop(f);
        sync_dir(root)?;
        Self::open(root, space, limits)
    }
    pub fn open(root: &Path, space: Space, limits: Limits) -> Result<Self> {
        let marker = space.encode()?;
        limits.validate()?;
        private_dir(root)?;
        let root = root.canonicalize()?;
        if existing(&root.join(LOCK))?.len() != 0 {
            return Err(Error::Integrity);
        }
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .open(root.join(LOCK))?;
        match FileExt::try_lock_exclusive(&lock) {
            Ok(()) => {}
            Err(e) if e.raw_os_error() == fs2::lock_contended_error().raw_os_error() => {
                return Err(Error::Busy);
            }
            Err(e) => return Err(e.into()),
        }
        if existing(&root.join(MARKER))?.len() != ROOT_BYTES {
            return Err(Error::Scope);
        }
        let mut actual = [0; ROOT_BYTES as usize];
        File::open(root.join(MARKER))?.read_exact(&mut actual)?;
        if actual != marker {
            return Err(Error::Scope);
        }
        Ok(Self {
            _lock: lock,
            root,
            space,
            limits,
        })
    }
    pub fn inventory(&self) -> Result<Inventory> {
        let mut r = Inventory {
            entries: Vec::new(),
            stages: Vec::new(),
            artifact_bytes: 0,
        };
        for item in fs::read_dir(&self.root)? {
            let item = item?;
            let name = item.file_name();
            let name = name.to_str().ok_or(Error::UnsafePath)?;
            let len = existing(&item.path())?.len();
            if name == LOCK || name == MARKER {
                if (name == LOCK && len != 0) || (name == MARKER && len != ROOT_BYTES) {
                    return Err(Error::Integrity);
                }
                continue;
            }
            r.artifact_bytes = r.artifact_bytes.checked_add(len).ok_or(Error::Limit)?;
            if stage_name(name) {
                if r.stages.len() >= MAX_STAGES {
                    return Err(Error::Limit);
                }
                r.stages.push(Staging {
                    name: name.to_owned(),
                    bytes: len,
                });
            } else {
                if r.entries.len() >= MAX_ENTRIES {
                    return Err(Error::Limit);
                }
                let id = unhex(name)?;
                r.entries.push(read_entry(&item.path(), id)?.1);
            }
        }
        r.entries.sort_by_key(|e| e.key);
        r.stages.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(r)
    }
    /// Check exact externally reviewed payload hash/length/provenance and TTL.
    /// Missing is distinct from expired, corrupted or conflicting data.
    pub fn lookup(
        &mut self,
        key: Key,
        expected: Expected,
        now: u64,
        max_age: u64,
    ) -> Result<Option<Verified<'_>>> {
        expected.validate(self.limits)?;
        if now == 0 || max_age == 0 {
            return Err(Error::Invalid);
        }
        let id = identity(self.space, key)?;
        let path = self.root.join(hex(id));
        if regular(&path)?.is_none() {
            return Ok(None);
        }
        let (f, entry) = verify(&path, id, expected)?;
        if now
            .checked_sub(entry.created_at)
            .is_none_or(|age| age > max_age)
        {
            return Err(Error::Stale);
        }
        Ok(Some(Verified {
            file: f.take(expected.bytes),
            entry,
            _owner: PhantomData,
        }))
    }
    /// Explicit import of a reviewed artifact. No downloading, extraction,
    /// execution, automatic eviction or cache warming. File length quota
    /// includes header/staging, but is not physical disk-space reservation.
    pub fn insert(
        &mut self,
        key: Key,
        expected: Expected,
        created_at: u64,
        mut input: impl Read,
        progress: impl FnMut(u64) -> bool,
    ) -> Result<Insert> {
        expected.validate(self.limits)?;
        if created_at == 0 {
            return Err(Error::Invalid);
        }
        let id = identity(self.space, key)?;
        let path = self.root.join(hex(id));
        let inventory = self.inventory()?;
        if !inventory.stages.is_empty() {
            return Err(Error::RecoveryRequired);
        }
        if regular(&path)?.is_some() {
            let (_, e) = verify(&path, id, expected)?;
            if created_at < e.created_at {
                return Err(Error::Stale);
            }
            return Ok(Insert::Existing(e));
        }
        let required = inventory
            .artifact_bytes
            .checked_add(HEADER_BYTES)
            .and_then(|n| n.checked_add(expected.bytes))
            .ok_or(Error::Limit)?;
        if required > self.limits.max_total_bytes
            || inventory.entries.len() >= self.limits.max_entries
        {
            return Err(Error::Quota);
        }
        let entry = Entry {
            key: id,
            expected,
            created_at,
        };
        let mut stage = Builder::new()
            .prefix(STAGE_PREFIX)
            .tempfile_in(&self.root)?;
        stage.as_file_mut().write_all(&entry.header())?;
        if copy_hash(&mut input, stage.as_file_mut(), expected.bytes, progress)? != expected.sha256
        {
            return Err(Error::Integrity);
        }
        stage.as_file().sync_all()?;
        // Never overwrite, even if a non-cooperating writer races publication.
        let _file = stage
            .persist_noclobber(&path)
            .map_err(|e| Error::Io(e.error))?;
        sync_dir(&self.root)?;
        Ok(Insert::Published(entry))
    }
    /// Preview only; no automatic deletion even if expired or over quota.
    pub fn expired(&self, now: u64, max_age: u64) -> Result<Vec<Entry>> {
        if now == 0 || max_age == 0 {
            return Err(Error::Invalid);
        }
        let mut expired = Vec::new();
        for entry in self.inventory()?.entries {
            let age = now.checked_sub(entry.created_at).ok_or(Error::Stale)?;
            if age > max_age {
                expired.push(entry);
            }
        }
        Ok(expired)
    }
    /// Explicit removal of a reviewed exact entry; verify bytes again, then
    /// remove. Does not allow deleting damaged entries by filename alone.
    pub fn remove(&mut self, key: Key, review: Entry) -> Result<()> {
        let id = identity(self.space, key)?;
        if review.key != id || review.expected.bytes > MAX_ROOT_BYTES {
            return Err(Error::Conflict);
        }
        let path = self.root.join(hex(id));
        let (f, actual) = verify(&path, id, review.expected)?;
        if actual != review {
            return Err(Error::Conflict);
        }
        drop(f);
        fs::remove_file(path)?;
        sync_dir(&self.root)
    }
    /// A crash may leave staging files. Review exact bytes before discard;
    /// never silently delete unknown files or promote partial artifacts.
    pub fn review_stage(&self, name: &str) -> Result<StageReview> {
        if !stage_name(name) {
            return Err(Error::UnsafePath);
        }
        let p = self.root.join(name);
        let bytes = existing(&p)?.len();
        if bytes > MAX_ROOT_BYTES {
            return Err(Error::Limit);
        }
        let sha256 = copy_hash(&mut File::open(p)?, &mut io::sink(), bytes, |_| true)?;
        Ok(StageReview {
            stage: Staging {
                name: name.to_owned(),
                bytes,
            },
            sha256,
        })
    }
    pub fn discard_stage(&mut self, review: &StageReview) -> Result<()> {
        if self.review_stage(&review.stage.name)? != *review {
            return Err(Error::Conflict);
        }
        fs::remove_file(self.root.join(&review.stage.name))?;
        sync_dir(&self.root)
    }
}
