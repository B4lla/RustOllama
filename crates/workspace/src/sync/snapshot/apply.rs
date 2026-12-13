//! Apply approved text-only replacement batches to trusted quiescent source
//! roots using F04's existing cooperative lock and durable per-file checkpoints.
//! No multi-file atomic transaction, no automatic rollback, no add/delete.
//! A failed replacement may have taken effect; stop and inspect before retry.
#[cfg(unix)]
mod files;
pub mod intent;
mod recovery;
use super::{Snapshot, SnapshotError, source::Source};
use crate::{
    Workspace,
    sync::{Change, Delta, Encoding, Error, Hash, Path as LogicalPath, Revision, Scope, valid},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

#[derive(Debug)]
pub enum ApplyError {
    Protocol(Error),
    Storage(crate::Error),
    Snapshot(SnapshotError),
    Unsupported,
}
impl From<Error> for ApplyError {
    fn from(e: Error) -> Self {
        Self::Protocol(e)
    }
}
impl From<crate::Error> for ApplyError {
    fn from(e: crate::Error) -> Self {
        Self::Storage(e)
    }
}
impl From<SnapshotError> for ApplyError {
    fn from(e: SnapshotError) -> Self {
        Self::Snapshot(e)
    }
}
type Result<T> = std::result::Result<T, ApplyError>;

/// Opaque evidence of an individual completed replacement. The underlying
/// checkpoint survives process exit; callers must retain its ID securely.
#[derive(Debug)]
pub struct Receipt {
    scope: Scope,
    path: LogicalPath,
    before: String,
    after: String,
    checkpoint: String,
}
impl Receipt {
    pub fn path(&self) -> &LogicalPath {
        &self.path
    }
    pub fn before(&self) -> &str {
        &self.before
    }
    pub fn after(&self) -> &str {
        &self.after
    }
    pub fn checkpoint(&self) -> &str {
        &self.checkpoint
    }
}
#[derive(Debug)]
pub enum Outcome {
    Applied {
        receipts: Vec<Receipt>,
    },
    /// The failing path has uncertain effects, even with no receipts.
    Partial {
        receipts: Vec<Receipt>,
        uncertain: LogicalPath,
        error: crate::Error,
    },
    /// All replace calls succeeded but complete source observation failed.
    Unverified {
        receipts: Vec<Receipt>,
        error: ApplyError,
    },
}
struct Edit {
    path: LogicalPath,
    before: String,
    bytes: Vec<u8>,
}

fn overlap(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}
fn lock_roots(
    source: &Source,
    revision: &Revision,
    roots: &BTreeSet<String>,
    controls: &BTreeMap<String, PathBuf>,
    candidate: Option<&Path>,
) -> Result<BTreeMap<String, Workspace>> {
    let source_paths = revision
        .manifest()
        .roots()
        .iter()
        .map(|name| source.root(name).ok_or(Error::Scope))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    if controls.keys().ne(roots.iter()) {
        return Err(Error::Scope.into());
    }
    let mut locked = BTreeMap::new();
    let mut canonical_controls: Vec<PathBuf> = Vec::new();
    for (name, control) in controls {
        let control = crate::private_dir(control)?;
        super::private_directory(&control)?;
        if source_paths.iter().any(|root| overlap(root, &control))
            || canonical_controls
                .iter()
                .any(|other| overlap(other, &control))
            || candidate.is_some_and(|path| overlap(path, &control))
        {
            return Err(Error::Scope.into());
        }
        let root = source.root(name).ok_or(Error::Scope)?;
        locked.insert(name.clone(), Workspace::open(root, &control)?);
        canonical_controls.push(control);
    }
    Ok(locked)
}

/// All inputs are local trusted observations. Require approval of the exact
/// candidate revision and preflight the complete current source before the
/// first edit. Unsupported additions, deletions, binary and mode changes
/// reject the entire batch with no writes. The host must coordinate *all*
/// writers, not merely hold the F04 cooperative lock.
pub fn apply_text_updates(
    source: &Source,
    current: &Revision,
    candidate: &Snapshot,
    expected_current: Hash,
    approved_target: Hash,
    controls: &BTreeMap<String, PathBuf>,
    evidence: Hash,
    approved: bool,
    writers_stopped: bool,
) -> Result<Outcome> {
    if !cfg!(unix) {
        return Err(ApplyError::Unsupported);
    }
    if !approved || !writers_stopped || !valid(evidence) || source.scope() != current.scope() {
        return Err(Error::Scope.into());
    }
    if current.hash() != expected_current || candidate.revision().hash() != approved_target {
        return Err(Error::Stale.into());
    }
    let target = candidate.revision();
    let delta = Delta::between(current, target)?;
    candidate.verify()?;
    for name in current.manifest().roots() {
        if overlap(source.root(name).ok_or(Error::Scope)?, candidate.path()) {
            return Err(Error::Scope.into());
        }
    }
    let mut edits = Vec::new();
    let mut roots = BTreeSet::new();
    for change in delta.changes {
        let Change::Put {
            before: Some(before),
            after,
        } = change
        else {
            return Err(ApplyError::Unsupported);
        };
        if before.encoding != Encoding::Utf8
            || after.encoding != Encoding::Utf8
            || before.executable != after.executable
            || before.sha256 == after.sha256
        {
            return Err(ApplyError::Unsupported);
        }
        let bytes = crate::read_bounded(
            &candidate
                .path()
                .join(&after.path.root)
                .join(&after.path.relative),
            crate::MAX_FILE,
        )?;
        super::check_bytes(&after, &bytes)?;
        roots.insert(after.path.root.clone());
        edits.push(Edit {
            path: after.path,
            before: hex(before.sha256),
            bytes,
        });
    }
    let locked = lock_roots(source, current, &roots, controls, Some(candidate.path()))?;
    if !source.capture(Some(current), evidence, true)?.unchanged() {
        return Err(Error::Conflict.into());
    }
    let mut receipts = Vec::new();
    for edit in edits {
        let workspace = locked.get(&edit.path.root).ok_or(Error::Scope)?;
        match workspace.replace(&edit.path.relative, &edit.before, &edit.bytes) {
            Ok(result) => receipts.push(Receipt {
                scope: source.scope().clone(),
                path: edit.path,
                before: result.before,
                after: result.after,
                checkpoint: result.checkpoint,
            }),
            Err(error) => {
                return Ok(Outcome::Partial {
                    receipts,
                    uncertain: edit.path,
                    error,
                });
            }
        }
    }
    match source.capture(Some(target), evidence, true) {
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
fn hex(hash: Hash) -> String {
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

/// Explicit per-file rollback via the original F04 checkpoint. The F04
/// replacement checks the exact post-edit hash; intervening edits conflict.
/// Does not automatically restore the batch or change any mirror head.
pub fn rollback_text_update(
    source: &Source,
    receipt: &Receipt,
    control: &Path,
    approved: bool,
    writers_stopped: bool,
) -> Result<Receipt> {
    if !cfg!(unix) {
        return Err(ApplyError::Unsupported);
    }
    if !approved || !writers_stopped || source.scope() != &receipt.scope {
        return Err(Error::Scope.into());
    }
    let root = source.root(&receipt.path.root).ok_or(Error::Scope)?;
    let control = crate::private_dir(control)?;
    super::private_directory(&control)?;
    if source.roots_overlap(&control) {
        return Err(Error::Scope.into());
    }
    let workspace = Workspace::open(root, &control)?;
    let observed = workspace.read(&receipt.path.relative, 0, 0)?;
    if observed.sha256 != receipt.after {
        return Err(Error::Conflict.into());
    }
    recovery::validate_checkpoint(
        &workspace,
        &receipt.checkpoint,
        &receipt.path.relative,
        &receipt.before,
        &receipt.after,
    )?;
    let result = workspace.rollback(&receipt.checkpoint)?;
    if result.before != receipt.after || result.after != receipt.before {
        return Err(Error::Evidence.into());
    }
    Ok(Receipt {
        scope: receipt.scope.clone(),
        path: receipt.path.clone(),
        before: result.before,
        after: result.after,
        checkpoint: result.checkpoint,
    })
}
