//! Single-scope persistent head manifest. Does not restore live leases,
//! authenticate a peer, own CAS pins or replace the F01 authority journal.
use super::snapshot::{Snapshot, SnapshotError};
use super::{Error, File, Hash, Manifest, Mirror, Node, Revision, Scope, Stage, valid};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File as FsFile, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

const MAX_RECORD: usize = 16 * 1024 * 1024;
const MAGIC: &[u8; 8] = b"RUSTHD01";

#[derive(Debug)]
pub enum JournalError {
    Storage(crate::Error),
    Protocol(Error),
    Snapshot(SnapshotError),
    Json(serde_json::Error),
    Corrupt,
    Unsupported,
    /// The rename may have completed; reopen and compare the durable head.
    Uncertain(io::Error),
}
impl From<crate::Error> for JournalError {
    fn from(e: crate::Error) -> Self {
        Self::Storage(e)
    }
}
impl From<io::Error> for JournalError {
    fn from(e: io::Error) -> Self {
        Self::Storage(e.into())
    }
}
impl From<Error> for JournalError {
    fn from(e: Error) -> Self {
        Self::Protocol(e)
    }
}
impl From<SnapshotError> for JournalError {
    fn from(e: SnapshotError) -> Self {
        Self::Snapshot(e)
    }
}
impl From<serde_json::Error> for JournalError {
    fn from(e: serde_json::Error) -> Self {
        Self::Json(e)
    }
}
type Result<T> = std::result::Result<T, JournalError>;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u32,
    scope: Scope,
    node: Node,
    sequence: u64,
    parent: Option<Hash>,
    source_evidence: Hash,
    roots: Vec<String>,
    files: Vec<File>,
    revision: Hash,
    manifest: Hash,
    publication_evidence: Hash,
}
impl Record {
    fn new(revision: &Revision, node: &Node, evidence: Hash) -> Self {
        Self {
            version: 1,
            scope: revision.scope.clone(),
            node: node.clone(),
            sequence: revision.sequence,
            parent: revision.parent,
            source_evidence: revision.source_evidence,
            roots: revision.manifest.roots.clone(),
            files: revision.manifest.files.values().cloned().collect(),
            revision: revision.hash,
            manifest: revision.manifest.hash,
            publication_evidence: evidence,
        }
    }
    fn checked(self, scope: &Scope, node: &Node) -> Result<Observation> {
        if self.version != 1 || !valid(self.publication_evidence) {
            return Err(JournalError::Corrupt);
        }
        if &self.scope != scope || &self.node != node {
            return Err(Error::Scope.into());
        }
        let manifest = Manifest::new(self.roots, self.files, true)?;
        if manifest.hash() != self.manifest {
            return Err(JournalError::Corrupt);
        }
        let revision = Revision::new(
            self.scope,
            self.sequence,
            self.parent,
            self.source_evidence,
            manifest,
        )?;
        if revision.hash() != self.revision {
            return Err(JournalError::Corrupt);
        }
        Ok(Observation {
            revision,
            evidence: self.publication_evidence,
        })
    }
}
/// Durable observation, not an authorization or proof that pins survived.
pub struct Observation {
    revision: Revision,
    evidence: Hash,
}
impl Observation {
    pub fn revision(&self) -> &Revision {
        &self.revision
    }
    pub fn evidence(&self) -> Hash {
        self.evidence
    }
}
fn digest(bytes: &[u8]) -> Hash {
    Sha256::digest(bytes).into()
}

fn private_file(path: &Path) -> Result<()> {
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
/// One private directory per scope/node, with cooperative exclusive access.
/// Caller enforces OS ownership, ACL, retention and journal location.
pub struct Journal {
    root: PathBuf,
    scope: Scope,
    node: Node,
    _lock: FsFile,
}
impl Journal {
    pub fn open(root: &Path, scope: Scope, node: Node) -> Result<Self> {
        if !scope.valid() || !valid(node.id) || !valid(node.epoch) {
            return Err(Error::Invalid.into());
        }
        let root = crate::private_dir(root)?;
        super::snapshot::private_directory(&root)?;
        let path = root.join("head.lock");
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
                private_file(&path)?;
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
        let journal = Self {
            root,
            scope,
            node,
            _lock: lock,
        };
        journal.read()?;
        Ok(journal)
    }
    /// Verify the authority binding before reading or publishing a head.
    pub(super) fn check_binding(&self, mirror: &Mirror) -> Result<()> {
        if self.scope != mirror.scope || self.node != mirror.node {
            return Err(Error::Scope.into());
        }
        Ok(())
    }

    fn path(&self) -> PathBuf {
        self.root.join("head.record")
    }

    pub fn read(&self) -> Result<Option<Observation>> {
        let path = self.path();
        match fs::symlink_metadata(&path) {
            Ok(_) => private_file(&path)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        }
        let raw = crate::read_bounded(&path, MAX_RECORD)?;
        if raw.len() < 40 || &raw[..8] != MAGIC {
            return Err(JournalError::Corrupt);
        }
        let expected: Hash = raw[8..40].try_into().map_err(|_| JournalError::Corrupt)?;
        if digest(&raw[40..]) != expected {
            return Err(JournalError::Corrupt);
        }
        let record: Record = serde_json::from_slice(&raw[40..])?;
        Ok(Some(record.checked(&self.scope, &self.node)?))
    }

    /// Compare-and-swap a checked pending revision and its verified copy.
    /// The trusted host must independently establish durable scoped CAS pins
    /// and supply a unique evidence digest. Does not mutate Mirror; the host
    /// must confirm publication there only after durable success.
    /// Windows parent-directory durability is not implemented: fail closed.
    pub fn commit(
        &mut self,
        mirror: &mut Mirror,
        now: u64,
        stage: &Stage,
        snapshot: &Snapshot,
        expected: Option<Hash>,
        evidence: Hash,
        pins_confirmed: bool,
    ) -> Result<Observation> {
        if !cfg!(unix) {
            return Err(JournalError::Unsupported);
        }
        mirror.advance(now)?;
        self.check_binding(mirror)?;
        if self.scope != stage.scope || self.node != stage.node {
            return Err(Error::Scope.into());
        }
        if !pins_confirmed || !valid(evidence) || !mirror.missing(stage)?.is_empty() {
            return Err(Error::Evidence.into());
        }
        let pending = mirror
            .pending
            .as_ref()
            .filter(|p| &p.stage == stage)
            .ok_or(Error::Stale)?;
        if pending.evidence.contains(&evidence) || snapshot.revision() != &pending.revision {
            return Err(Error::Evidence.into());
        }
        let current = self.read()?;
        let observed = current.as_ref().map(|o| o.revision.hash());
        if observed != expected || mirror.head().map(Revision::hash) != expected {
            return Err(Error::Stale.into());
        }
        if let Some(old) = &current {
            if pending.revision.sequence() <= old.revision.sequence() || evidence == old.evidence {
                return Err(Error::Stale.into());
            }
        }
        snapshot.verify()?;
        let record = Record::new(&pending.revision, &self.node, evidence);
        let payload = serde_json::to_vec(&record)?;
        if payload.len() > MAX_RECORD - 40 {
            return Err(Error::Limit.into());
        }
        let mut temporary = tempfile::NamedTempFile::new_in(&self.root)?;
        temporary.write_all(MAGIC)?;
        temporary.write_all(&digest(&payload))?;
        temporary.write_all(&payload)?;
        temporary.as_file().sync_all()?;
        // Never overwrite an unknown existing initial record.
        let published = if current.is_some() {
            temporary.persist(self.path())
        } else {
            temporary.persist_noclobber(self.path())
        };
        if let Err(e) = published {
            return Err(JournalError::Uncertain(e.error));
        }
        if let Err(e) = FsFile::open(&self.root).and_then(|f| f.sync_all()) {
            return Err(JournalError::Uncertain(e));
        }
        record.checked(&self.scope, &self.node)
    }

    /// Restore only the recorded head observation into an empty authority
    /// after host reauthorization and fresh verification of durable pins.
    /// No jobs, fences or stages are recovered; host must reconcile them
    /// externally before confirming. Old incarnation handles stay invalid.
    pub fn recover_head(
        &self,
        mirror: &mut Mirror,
        now: u64,
        expected: Hash,
        authority_reconciled: bool,
        pins_reverified: bool,
    ) -> Result<Observation> {
        mirror.advance(now)?;
        if !authority_reconciled || !pins_reverified {
            return Err(Error::Evidence.into());
        }
        if mirror.revoked
            || mirror.pending.is_some()
            || mirror.head.is_some()
            || !mirror.active.is_empty()
            || !mirror.jobs.is_empty()
            || mirror.next_stage != 0
            || mirror.next_fence != 0
        {
            return Err(Error::State.into());
        }
        self.check_binding(mirror)?;
        let observed = self.read()?.ok_or(Error::State)?;
        if observed.revision.hash() != expected {
            return Err(Error::Stale.into());
        }
        mirror.head = Some(observed.revision.clone());
        Ok(observed)
    }
}
