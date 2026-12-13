//! Durable local apply intent for crash inspection. It does not roll back
//! or retry automatically, and it is not the F01 durable job authority.
#[cfg(unix)]
pub use super::files::BatchOutcome;
use super::{ApplyError, Outcome, Receipt, apply_text_updates, hex, lock_roots, recovery};
use crate::sync::snapshot::{Snapshot, source::Source};
use crate::sync::{Change, Delta, Encoding, Error, Hash, Revision, Scope, valid};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

const MAX_RECORD: usize = 2 * 1024 * 1024;
const MAGIC: &[u8; 8] = b"RUSTAP01";
#[derive(Debug)]
pub enum IntentError {
    Storage(crate::Error),
    Apply(ApplyError),
    Protocol(Error),
    Corrupt,
    Unsupported,
}
impl From<crate::Error> for IntentError {
    fn from(e: crate::Error) -> Self {
        Self::Storage(e)
    }
}
impl From<io::Error> for IntentError {
    fn from(e: io::Error) -> Self {
        Self::Storage(e.into())
    }
}
impl From<ApplyError> for IntentError {
    fn from(e: ApplyError) -> Self {
        Self::Apply(e)
    }
}
impl From<Error> for IntentError {
    fn from(e: Error) -> Self {
        Self::Protocol(e)
    }
}
type Result<T> = std::result::Result<T, IntentError>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u32,
    scope: Scope,
    before: Hash,
    after: Hash,
    roots: BTreeMap<String, Hash>,
    #[serde(default)]
    backups: Option<BTreeMap<String, Hash>>,
}
fn digest(bytes: &[u8]) -> Hash {
    Sha256::digest(bytes).into()
}
impl Record {
    fn new(source: &Source, before: &Revision, after: &Revision) -> Result<Self> {
        if source.scope() != before.scope() {
            return Err(Error::Scope.into());
        }
        let delta = Delta::between(before, after)?;
        if delta.changes.is_empty() {
            return Err(Error::Invalid.into());
        }
        for change in &delta.changes {
            let path = match change {
                Change::Put { after, .. } => &after.path,
                Change::Remove { before } => &before.path,
            };
            if !source.allows(path) {
                return Err(Error::Scope.into());
            }
        }
        let mut roots = BTreeMap::new();
        for name in before.manifest().roots() {
            let root = source.root(name).ok_or(Error::Scope)?;
            if crate::private_dir(root)? != root {
                return Err(Error::Conflict.into());
            }
            let path = root.to_str().ok_or(Error::Path)?;
            roots.insert(name.clone(), digest(path.as_bytes()));
        }
        Ok(Self {
            version: 1,
            scope: source.scope().clone(),
            before: before.hash(),
            after: after.hash(),
            roots,
            backups: None,
        })
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Before,
    After,
    Mixed,
    Diverged,
}

fn private_file(path: &Path) -> Result<bool> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    crate::plain(&meta)?;
    if !meta.is_file() {
        return Err(IntentError::Corrupt);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err(IntentError::Corrupt);
        }
    }
    Ok(true)
}
/// Separate private control directory, outside source and F04 checkpoints.
/// Exclusive cooperative lease; never adopts or overwrites an open intent.
pub struct Journal {
    root: PathBuf,
    _lock: File,
}
impl Journal {
    pub fn open(root: &Path) -> Result<Self> {
        if !cfg!(unix) {
            return Err(IntentError::Unsupported);
        }
        let root = crate::private_dir(root)?;
        super::super::private_directory(&root).map_err(|e| IntentError::Apply(e.into()))?;
        let path = root.join("apply.lock");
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
                if !private_file(&path)? {
                    return Err(IntentError::Corrupt);
                }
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
        let journal = Self { root, _lock: lock };
        journal.read()?;
        Ok(journal)
    }
    fn path(&self) -> PathBuf {
        self.root.join("apply.intent")
    }
    fn read(&self) -> Result<Option<Record>> {
        let path = self.path();
        if !private_file(&path)? {
            return Ok(None);
        }
        let raw = crate::read_bounded(&path, MAX_RECORD)?;
        if raw.len() < 40 || &raw[..8] != MAGIC {
            return Err(IntentError::Corrupt);
        }
        let expected: Hash = raw[8..40].try_into().map_err(|_| IntentError::Corrupt)?;
        if digest(&raw[40..]) != expected {
            return Err(IntentError::Corrupt);
        }
        let record: Record =
            serde_json::from_slice(&raw[40..]).map_err(|_| IntentError::Corrupt)?;
        if record.version != 1
            || record.backups.as_ref().is_some_and(|index| {
                index.is_empty()
                    || index.len() > 2 * crate::sync::MAX_FILES
                    || index
                        .iter()
                        .any(|(id, hash)| !crate::valid_hash(id) || !valid(*hash))
            })
        {
            return Err(IntentError::Corrupt);
        }
        Ok(Some(record))
    }
    pub fn pending(&self) -> Result<bool> {
        Ok(self.read()?.is_some())
    }

    fn bind(&self, source: &Source, before: &Revision, after: &Revision) -> Result<Record> {
        if source.roots_overlap(&self.root) {
            return Err(Error::Scope.into());
        }
        let mut expected = Record::new(source, before, after)?;
        let record = self.read()?.ok_or(Error::Stale)?;
        expected.backups = record.backups.clone();
        if record != expected {
            return Err(Error::Stale.into());
        }
        Ok(record)
    }

    /// Persist the exact approved intent before any source writes. Even a
    /// subsequent preflight error leaves the intent for explicit inspection.
    /// No source bytes or checkpoint bodies are stored in the intent.
    pub fn apply(
        &mut self,
        source: &Source,
        before: &Revision,
        candidate: &Snapshot,
        expected_before: Hash,
        expected_after: Hash,
        controls: &BTreeMap<String, PathBuf>,
        evidence: Hash,
        approved: bool,
        writers_stopped: bool,
    ) -> Result<Outcome> {
        if !approved || !writers_stopped || !valid(evidence) {
            return Err(Error::Scope.into());
        }
        if before.hash() != expected_before || candidate.revision().hash() != expected_after {
            return Err(Error::Stale.into());
        }
        if source.roots_overlap(&self.root) || super::overlap(candidate.path(), &self.root) {
            return Err(Error::Scope.into());
        }
        for control in controls.values() {
            if super::overlap(&crate::private_dir(control)?, &self.root) {
                return Err(Error::Scope.into());
            }
        }
        if self.pending()? {
            return Err(Error::State.into());
        }
        let record = Record::new(source, before, candidate.revision())?;
        // Preserve the text-only API contract before recording an intent.
        for change in Delta::between(before, candidate.revision())?.changes {
            let Change::Put {
                before: Some(old),
                after: new,
            } = change
            else {
                return Err(IntentError::Unsupported);
            };
            if old.encoding != Encoding::Utf8
                || new.encoding != Encoding::Utf8
                || old.executable != new.executable
                || old.sha256 == new.sha256
            {
                return Err(IntentError::Unsupported);
            }
        }
        self.persist(&record)?;
        Ok(apply_text_updates(
            source,
            before,
            candidate,
            expected_before,
            expected_after,
            controls,
            evidence,
            true,
            true,
        )?)
    }

    fn persist(&self, record: &Record) -> Result<()> {
        let payload = serde_json::to_vec(record).map_err(|_| IntentError::Corrupt)?;
        if payload.len() > MAX_RECORD - 40 {
            return Err(Error::Limit.into());
        }
        let mut temp = tempfile::NamedTempFile::new_in(&self.root)?;
        temp.write_all(MAGIC)?;
        temp.write_all(&digest(&payload))?;
        temp.write_all(&payload)?;
        temp.as_file().sync_all()?;
        temp.persist_noclobber(self.path()).map_err(|e| e.error)?;
        crate::sync_directory(&self.root)?;
        Ok(())
    }

    /// General file operations on Unix with an existing parent directory.
    /// Preflight and persist every backup before the first source mutation.
    /// The intent stays pending across failures and after success.
    #[cfg(unix)]
    pub fn apply_files(
        &mut self,
        source: &Source,
        before: &Revision,
        candidate: &Snapshot,
        expected_before: Hash,
        expected_after: Hash,
        controls: &BTreeMap<String, PathBuf>,
        evidence: Hash,
        approved: bool,
        writers_stopped: bool,
    ) -> Result<BatchOutcome> {
        if !approved || !writers_stopped || !valid(evidence) {
            return Err(Error::Scope.into());
        }
        if before.hash() != expected_before || candidate.revision().hash() != expected_after {
            return Err(Error::Stale.into());
        }
        if self.pending()? {
            return Err(Error::State.into());
        }
        if source.roots_overlap(&self.root)
            || super::overlap(candidate.path(), &self.root)
            || source.roots_overlap(candidate.path())
        {
            return Err(Error::Scope.into());
        }
        for control in controls.values() {
            if super::overlap(&crate::private_dir(control)?, &self.root) {
                return Err(Error::Scope.into());
            }
        }
        let mut record = Record::new(source, before, candidate.revision())?;
        let batch = super::files::Batch::prepare(source, before, candidate, controls, evidence)?;
        record.backups = Some(batch.backup_index().clone());
        self.persist(&record)?;
        Ok(batch.apply(source, evidence))
    }

    /// Reverse a general file batch, including after process restart.
    /// Only exact before/after file states are accepted; all backups are
    /// validated before the first rollback mutation. No automatic retry.
    #[cfg(unix)]
    pub fn rollback_files(
        &mut self,
        source: &Source,
        before: &Revision,
        after: &Revision,
        controls: &BTreeMap<String, PathBuf>,
        evidence: Hash,
        approved: bool,
        writers_stopped: bool,
    ) -> Result<BatchOutcome> {
        if !approved || !writers_stopped || !valid(evidence) {
            return Err(Error::Scope.into());
        }
        let record = self.bind(source, before, after)?;
        let backups = record.backups.as_ref().ok_or(Error::Evidence)?;
        for control in controls.values() {
            if super::overlap(&crate::private_dir(control)?, &self.root) {
                return Err(Error::Scope.into());
            }
        }
        let state = self.inspect(source, before, after, evidence, true, true)?;
        if state == State::Diverged {
            return Err(Error::Conflict.into());
        }
        if state == State::Before {
            return Ok(super::files::BatchOutcome::Applied { completed: 0 });
        }
        let batch =
            super::files::Batch::recover(source, before, after, controls, evidence, backups)?;
        Ok(batch.rollback(source, evidence))
    }

    /// Reopen after interruption with authenticated before/after revisions.
    /// Full capture detects unrelated edits, missing or unexpected files.
    /// Never guesses a rollback or claims a partially applied batch is done.
    pub fn inspect(
        &self,
        source: &Source,
        before: &Revision,
        after: &Revision,
        evidence: Hash,
        authorized: bool,
        writers_stopped: bool,
    ) -> Result<State> {
        if !authorized || !writers_stopped || !valid(evidence) {
            return Err(Error::Scope.into());
        }
        self.bind(source, before, after)?;
        let observed = source
            .capture(Some(before), evidence, true)
            .map_err(|e| IntentError::Apply(e.into()))?;
        let actual = observed.revision().manifest();
        if actual == before.manifest() {
            return Ok(State::Before);
        }
        if actual == after.manifest() {
            return Ok(State::After);
        }
        let old: BTreeMap<_, _> = before.manifest().files().map(|f| (&f.path, f)).collect();
        let new: BTreeMap<_, _> = after.manifest().files().map(|f| (&f.path, f)).collect();
        let seen: BTreeMap<_, _> = actual.files().map(|f| (&f.path, f)).collect();
        let paths: BTreeSet<_> = old
            .keys()
            .chain(new.keys())
            .chain(seen.keys())
            .copied()
            .collect();
        for path in paths {
            let actual = seen.get(path).copied();
            if actual != old.get(path).copied() && actual != new.get(path).copied() {
                return Ok(State::Diverged);
            }
        }
        Ok(State::Mixed)
    }

    /// Recover checkpoints for the exact applied subset and roll it back
    /// after explicit approval. Preflight *all* applied paths and verify
    /// their checkpoints before the first write. Hold F04 locks throughout.
    /// No automatic retry or rollback of a divergent source. The intent
    /// remains pending until finish(Before) succeeds separately.
    pub fn rollback(
        &mut self,
        source: &Source,
        before: &Revision,
        after: &Revision,
        controls: &BTreeMap<String, PathBuf>,
        evidence: Hash,
        approved: bool,
        writers_stopped: bool,
    ) -> Result<Outcome> {
        if !approved || !writers_stopped || !valid(evidence) {
            return Err(Error::Scope.into());
        }
        if self.bind(source, before, after)?.backups.is_some() {
            return Err(Error::State.into());
        }
        let delta = Delta::between(before, after)?;
        let roots: BTreeSet<_> = delta
            .changes
            .iter()
            .filter_map(|change| match change {
                Change::Put { after, .. } => Some(after.path.root.clone()),
                Change::Remove { .. } => None,
            })
            .collect();
        for control in controls.values() {
            if super::overlap(&crate::private_dir(control)?, &self.root) {
                return Err(Error::Scope.into());
            }
        }
        let locked = lock_roots(source, before, &roots, controls, None)?;
        let state = self.inspect(source, before, after, evidence, true, true)?;
        if state == State::Diverged {
            return Err(Error::Conflict.into());
        }
        if state == State::Before {
            return Ok(Outcome::Applied { receipts: vec![] });
        }
        let observed = source
            .capture(Some(before), evidence, true)
            .map_err(|e| IntentError::Apply(e.into()))?;
        let actual: BTreeMap<_, _> = observed
            .revision()
            .manifest()
            .files()
            .map(|f| (&f.path, f))
            .collect();
        let mut recovered = Vec::<Receipt>::new();
        for change in delta.changes {
            let Change::Put {
                before: Some(old),
                after: new,
            } = change
            else {
                return Err(IntentError::Unsupported);
            };
            let file = actual.get(&new.path).copied().ok_or(Error::Conflict)?;
            if file == &old {
                continue;
            }
            if file != &new {
                return Err(Error::Conflict.into());
            }
            let workspace = locked.get(&new.path.root).ok_or(Error::Scope)?;
            recovered.push(recovery::recover(
                workspace,
                source.scope(),
                &new.path,
                &hex(old.sha256),
                &hex(new.sha256),
            )?);
        }
        let mut receipts = Vec::new();
        for receipt in recovered.into_iter().rev() {
            let workspace = locked.get(&receipt.path.root).ok_or(Error::Scope)?;
            match workspace.rollback(receipt.checkpoint()) {
                Ok(result) => receipts.push(Receipt {
                    scope: receipt.scope,
                    path: receipt.path,
                    before: result.before,
                    after: result.after,
                    checkpoint: result.checkpoint,
                }),
                Err(error) => {
                    return Ok(Outcome::Partial {
                        receipts,
                        uncertain: receipt.path,
                        error,
                    });
                }
            }
        }
        match source.capture(Some(before), evidence, true) {
            Ok(capture) if capture.unchanged() => Ok(Outcome::Applied { receipts }),
            Ok(_) => Ok(Outcome::Unverified {
                receipts,
                error: Error::Conflict.into(),
            }),
            Err(error) => Ok(Outcome::Unverified {
                receipts,
                error: error.into(),
            }),
        }
    }

    /// Clear only an explicitly acknowledged, fully observed terminal state.
    /// Mixed/diverged require administrative repair and fresh observation.
    /// A sync error after remove requires reopening; no writes are retried.
    pub fn finish(
        &mut self,
        source: &Source,
        before: &Revision,
        after: &Revision,
        expected: State,
        evidence: Hash,
        authorized: bool,
        writers_stopped: bool,
    ) -> Result<()> {
        if !matches!(expected, State::Before | State::After) {
            return Err(Error::State.into());
        }
        if self.inspect(source, before, after, evidence, authorized, writers_stopped)? != expected {
            return Err(Error::Conflict.into());
        }
        fs::remove_file(self.path())?;
        crate::sync_directory(&self.root)?;
        Ok(())
    }
}
