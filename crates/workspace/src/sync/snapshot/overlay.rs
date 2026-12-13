//! Capture an explicitly stopped job's private overlay; no live-tree writes.
//! The trusted host binds the overlay to the job, stops all writers, and
//! checks the lease again before exporting any changed bytes.
use super::{
    BlobSource, Result, Snapshot, SnapshotError, check_bytes, materialize, private_directory,
};
use crate::sync::{
    self, Delta, Encoding, Error, File, Hash, Lease, LineEndings, Manifest, Mirror,
    Path as LogicalPath, Revision, Scope, patch,
};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, path::PathBuf};

const MAX_OBSERVED: usize = 16384;
const MAX_RULES: usize = 128;

/// Explicit subtree exclusions, bound to the exact base manifest. Rules
/// cannot hide a tracked file (which would incorrectly create a tombstone).
pub struct Rules {
    base: Hash,
    prefixes: Vec<LogicalPath>,
}
pub(super) fn covered(prefix: &LogicalPath, path: &LogicalPath) -> bool {
    if prefix.root != path.root {
        return false;
    }
    let p = prefix.relative.to_ascii_lowercase();
    let value = path.relative.to_ascii_lowercase();
    value == p
        || value
            .strip_prefix(&p)
            .is_some_and(|rest| rest.starts_with('/'))
}
impl Rules {
    pub fn new(base: &Revision, mut prefixes: Vec<LogicalPath>) -> Result<Self> {
        if prefixes.len() > MAX_RULES {
            return Err(Error::Limit.into());
        }
        for prefix in &prefixes {
            sync::check_path(prefix)?;
            if !base.manifest().roots().contains(&prefix.root) {
                return Err(Error::Scope.into());
            }
            if base.manifest().files().any(|f| covered(prefix, &f.path)) {
                return Err(Error::Conflict.into());
            }
        }
        prefixes.sort();
        prefixes.dedup();
        Ok(Self {
            base: base.hash(),
            prefixes,
        })
    }
    fn excludes(&self, path: &LogicalPath) -> bool {
        self.prefixes.iter().any(|prefix| covered(prefix, path))
    }
}

/// A returned patch is bound to the full live lease and exact base.
/// Contains only changed/new blob bytes, never unchanged source files.
/// Host must authenticate the return and retain the original lease binding.
pub struct Bundle {
    lease: Lease,
    revision: Revision,
    delta: Delta,
    blobs: BTreeMap<Hash, Vec<u8>>,
}
impl Bundle {
    pub fn lease(&self) -> &Lease {
        &self.lease
    }
    pub fn revision(&self) -> &Revision {
        &self.revision
    }
    pub fn delta(&self) -> &Delta {
        &self.delta
    }
    pub fn changed_blob(&self, scope: &Scope, hash: Hash) -> Result<Option<&[u8]>> {
        if scope != &self.lease.scope {
            return Err(Error::Scope.into());
        }
        Ok(self.blobs.get(&hash).map(Vec::as_slice))
    }

    /// Validate the exact base, lease and delta before planning a candidate
    /// on the coordinator. Current is an authenticated observation supplied
    /// by the host; a digest is not itself proof of authority.
    pub fn plan(&self, base: &Revision, current: &Revision) -> Result<patch::Plan> {
        if self.lease.revision != base.hash() || &self.lease.scope != base.scope() {
            return Err(Error::Scope.into());
        }
        Ok(patch::plan(base, current, &self.revision, &self.delta)?)
    }

    /// Prepare a separate candidate tree after approval. Does not publish,
    /// overwrite the workspace, acquire a lease or commit the new head.
    /// The caller must compare-and-swap the authoritative head again at
    /// publication time. A conflicted patch cannot produce a candidate.
    pub fn prepare_candidate(
        &self,
        base: &Revision,
        current: &Revision,
        expected_current: Hash,
        evidence: Hash,
        approved: bool,
        parent: &std::path::Path,
        source: &mut impl BlobSource,
    ) -> Result<Snapshot> {
        if !approved {
            return Err(Error::Scope.into());
        }
        if current.hash() != expected_current {
            return Err(Error::Stale.into());
        }
        let patch::Plan::Ready(manifest) = self.plan(base, current)? else {
            return Err(Error::Conflict.into());
        };
        let next = Revision::new(
            current.scope().clone(),
            current.sequence().checked_add(1).ok_or(Error::Overflow)?,
            Some(current.hash()),
            evidence,
            manifest,
        )?;
        let mut combined = Combined {
            bundle: self,
            fallback: source,
        };
        materialize(parent, &next, &mut combined)
    }
}
struct Combined<'a, S> {
    bundle: &'a Bundle,
    fallback: &'a mut S,
}
impl<S: BlobSource> BlobSource for Combined<'_, S> {
    fn read_blob(&mut self, scope: &Scope, hash: Hash, bytes: u64) -> Result<Vec<u8>> {
        if let Some(content) = self.bundle.changed_blob(scope, hash)? {
            if content.len() as u64 != bytes {
                return Err(SnapshotError::Integrity);
            }
            return Ok(content.to_vec());
        }
        self.fallback.read_blob(scope, hash, bytes)
    }
}

pub(super) fn classify(bytes: &[u8]) -> (Encoding, LineEndings) {
    if bytes.contains(&0) || std::str::from_utf8(bytes).is_err() {
        return (Encoding::Binary, LineEndings::Unknown);
    }
    let (mut lf, mut crlf, mut lone_cr) = (false, false, false);
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'\n' {
            if i > 0 && bytes[i - 1] == b'\r' {
                crlf = true;
            } else {
                lf = true;
            }
        } else if b == b'\r' && bytes.get(i + 1) != Some(&b'\n') {
            lone_cr = true;
        }
    }
    (
        Encoding::Utf8,
        match (lf, crlf, lone_cr) {
            (_, _, true) => LineEndings::Unknown,
            (true, true, false) => LineEndings::Mixed,
            (true, false, false) => LineEndings::Lf,
            (false, true, false) => LineEndings::Crlf,
            (false, false, false) => LineEndings::None,
        },
    )
}

type Blobs = BTreeMap<Hash, Vec<u8>>;
fn scan(overlay: &Snapshot, rules: &Rules, retain: bool) -> Result<(Manifest, Blobs)> {
    let base = overlay.revision();
    private_directory(overlay.path())?;
    let old: BTreeMap<_, _> = base
        .manifest()
        .files()
        .map(|f| (f.path.clone(), f))
        .collect();
    let base_blobs = base.manifest().blobs();
    let mut stack: Vec<(String, String, PathBuf)> = Vec::new();
    let mut observed = 0usize;
    for entry in fs::read_dir(overlay.path())? {
        observed += 1;
        if observed > MAX_OBSERVED {
            return Err(Error::Limit.into());
        }
        let entry = entry?;
        let root = entry.file_name().into_string().map_err(|_| Error::Path)?;
        if !base.manifest().roots().contains(&root) {
            return Err(Error::Scope.into());
        }
        private_directory(&entry.path())?;
        stack.push((root, String::new(), entry.path()));
    }
    if stack.len() != base.manifest().roots().len() {
        return Err(Error::Conflict.into());
    }
    let mut files = Vec::new();
    let mut blobs = BTreeMap::new();
    let mut total = 0u64;
    while let Some((root, prefix, dir)) = stack.pop() {
        for entry in fs::read_dir(dir)? {
            observed += 1;
            if observed > MAX_OBSERVED {
                return Err(Error::Limit.into());
            }
            let entry = entry?;
            let name = entry.file_name().into_string().map_err(|_| Error::Path)?;
            let relative = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            let logical = LogicalPath {
                root: root.clone(),
                relative,
            };
            // Default excluded names are never opened. Other unsafe paths
            // fail closed; an unreadable tracked file never becomes a delete.
            match crate::segments(&logical.relative) {
                Err(crate::Error::Excluded) => continue,
                Err(e) => return Err(e.into()),
                Ok(_) => {}
            }
            sync::check_path(&logical)?;
            if rules.excludes(&logical) {
                continue;
            }
            let path = entry.path();
            let meta = fs::symlink_metadata(&path)?;
            crate::plain(&meta)?;
            if meta.is_dir() {
                stack.push((root.clone(), logical.relative, path));
                continue;
            }
            if files.len() >= sync::MAX_FILES {
                return Err(Error::Limit.into());
            }
            let bytes = crate::read_bounded(&path, crate::MAX_FILE)?;
            total = total
                .checked_add(bytes.len() as u64)
                .ok_or(Error::Overflow)?;
            if total > sync::MAX_BYTES {
                return Err(Error::Limit.into());
            }
            #[cfg(unix)]
            let executable = {
                use std::os::unix::fs::PermissionsExt;
                let mode = meta.permissions().mode() & 0o7777;
                if mode & 0o7000 != 0 {
                    return Err(SnapshotError::Unsupported);
                }
                mode & 0o100 != 0
            };
            #[cfg(not(unix))]
            let executable = false;
            let sha256: Hash = Sha256::digest(&bytes).into();
            let (encoding, line_endings) = classify(&bytes);
            let mut file = File {
                path: logical,
                sha256,
                bytes: bytes.len() as u64,
                executable,
                encoding,
                line_endings,
            };
            if let Some(previous) = old.get(&file.path) {
                if previous.sha256 == sha256 && previous.bytes == file.bytes {
                    check_bytes(previous, &bytes)?;
                    file.encoding = previous.encoding;
                    file.line_endings = previous.line_endings;
                }
            }
            if retain && !base_blobs.contains_key(&sha256) {
                blobs.entry(sha256).or_insert(bytes);
            }
            files.push(file);
        }
    }
    Ok((
        Manifest::new(base.manifest().roots().to_vec(), files, true)?,
        blobs,
    ))
}

/// Two complete observations after the host confirms all writers stopped.
/// Double observation detects ordinary changes, not malicious ABA races.
pub fn capture(
    mirror: &mut Mirror,
    now: u64,
    lease: &Lease,
    overlay: &Snapshot,
    rules: &Rules,
    evidence: Hash,
    writers_stopped: bool,
) -> Result<Bundle> {
    mirror.advance(now)?;
    mirror.check_lease(lease)?;
    let base = overlay.revision();
    if !writers_stopped
        || rules.base != base.hash()
        || lease.revision != base.hash()
        || &lease.scope != base.scope()
        || lease.sequence != base.sequence()
    {
        return Err(Error::Scope.into());
    }
    let (manifest, blobs) = scan(overlay, rules, true)?;
    let (confirmed, _) = scan(overlay, rules, false)?;
    if manifest != confirmed {
        return Err(Error::Conflict.into());
    }
    let revision = Revision::new(
        base.scope().clone(),
        base.sequence().checked_add(1).ok_or(Error::Overflow)?,
        Some(base.hash()),
        evidence,
        manifest,
    )?;
    let delta = Delta::between(base, &revision)?;
    Ok(Bundle {
        lease: lease.clone(),
        revision,
        delta,
        blobs,
    })
}
