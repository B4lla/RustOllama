//! Explicit full observation of trusted source roots, independent of Git.
//! Not a watcher or atomic OS snapshot. The host must coordinate writers,
//! authorize the roots and policy, and publish through the revision journal.
use super::{
    Result, SnapshotError, check_bytes,
    overlay::{classify, covered},
};
use crate::sync::{self, Delta, Error, File, Hash, Manifest, Path as LogicalPath, Revision, Scope};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

const MAX_OBSERVED: usize = 16384;
const MAX_RULES: usize = 128;

pub struct Source {
    scope: Scope,
    roots: BTreeMap<String, PathBuf>,
    exclusions: Vec<LogicalPath>,
}

/// Physical paths are local only and never included in the exported revision.
impl Source {
    pub fn open(
        scope: Scope,
        roots: BTreeMap<String, PathBuf>,
        mut exclusions: Vec<LogicalPath>,
        authorized: bool,
    ) -> Result<Self> {
        if !authorized || !scope.valid() {
            return Err(Error::Scope.into());
        }
        if exclusions.len() > MAX_RULES {
            return Err(Error::Limit.into());
        }
        Manifest::new(roots.keys().cloned().collect(), vec![], true)?;
        let mut canonical = BTreeMap::<String, PathBuf>::new();
        for (name, path) in roots {
            let path = crate::private_dir(&path)?;
            if canonical
                .values()
                .any(|other| other.starts_with(&path) || path.starts_with(other))
            {
                return Err(Error::Conflict.into());
            }
            canonical.insert(name, path);
        }
        for rule in &exclusions {
            sync::check_path(rule)?;
            if !canonical.contains_key(&rule.root) {
                return Err(Error::Scope.into());
            }
        }
        exclusions.sort();
        exclusions.dedup();
        Ok(Self {
            scope,
            roots: canonical,
            exclusions,
        })
    }

    /// The host must supply an authentic previous head of the same policy.
    /// Two complete observations must agree; no partial deletion inference.
    /// If there are no changes, retain the previous head instead of making
    /// an unnecessary revision. No mtime-based equality or Git operation.
    pub fn capture(
        &self,
        base: Option<&Revision>,
        evidence: Hash,
        writers_coordinated: bool,
    ) -> Result<Capture> {
        if !writers_coordinated || !sync::valid(evidence) {
            return Err(Error::Evidence.into());
        }
        if let Some(base) = base {
            if base.scope() != &self.scope || !base.manifest().roots().iter().eq(self.roots.keys())
            {
                return Err(Error::Scope.into());
            }
            if base
                .manifest()
                .files()
                .any(|file| self.exclusions.iter().any(|rule| covered(rule, &file.path)))
            {
                // A policy change requires an explicit new epoch/initial capture.
                return Err(Error::Conflict.into());
            }
        }
        let (manifest, blobs, excluded) = self.scan(base, true)?;
        let (confirmed, _, confirmed_excluded) = self.scan(base, false)?;
        if manifest != confirmed || excluded != confirmed_excluded {
            return Err(Error::Conflict.into());
        }
        if let Some(base) = base {
            if &manifest == base.manifest() {
                return Ok(Capture {
                    revision: base.clone(),
                    delta: None,
                    blobs,
                    excluded,
                    unchanged: true,
                });
            }
        }
        let sequence = match base {
            Some(base) => base.sequence().checked_add(1).ok_or(Error::Overflow)?,
            None => 1,
        };
        let revision = Revision::new(
            self.scope.clone(),
            sequence,
            base.map(Revision::hash),
            evidence,
            manifest,
        )?;
        let delta = base
            .map(|base| Delta::between(base, &revision))
            .transpose()?;
        Ok(Capture {
            revision,
            delta,
            blobs,
            excluded,
            unchanged: false,
        })
    }

    fn scan(
        &self,
        base: Option<&Revision>,
        retain: bool,
    ) -> Result<(Manifest, BTreeMap<Hash, Vec<u8>>, usize)> {
        let old: BTreeMap<_, _> = base
            .into_iter()
            .flat_map(|r| r.manifest().files())
            .map(|f| (f.path.clone(), f))
            .collect();
        let base_blobs = base.map(|r| r.manifest().blobs()).unwrap_or_default();
        let mut stack = Vec::new();
        for (name, path) in &self.roots {
            if crate::private_dir(path)? != *path {
                return Err(Error::Conflict.into());
            }
            stack.push((name.clone(), String::new(), path.clone()));
        }
        let mut files = Vec::new();
        let mut blobs = BTreeMap::new();
        let (mut entries, mut excluded, mut total) = (0usize, 0usize, 0u64);
        while let Some((root, prefix, dir)) = stack.pop() {
            for entry in fs::read_dir(dir)? {
                entries += 1;
                if entries > MAX_OBSERVED {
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
                match crate::segments(&logical.relative) {
                    Err(crate::Error::Excluded) => {
                        excluded += 1;
                        continue;
                    }
                    Err(e) => return Err(e.into()),
                    Ok(_) => {}
                }
                // Refuse ambiguous paths and known credential names before read.
                sync::check_path(&logical)?;
                if self.exclusions.iter().any(|rule| covered(rule, &logical)) {
                    excluded += 1;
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
                let after = fs::symlink_metadata(&path)?;
                crate::plain(&after)?;
                if meta.len() != after.len()
                    || bytes.len() as u64 != after.len()
                    || meta.modified()? != after.modified()?
                {
                    return Err(Error::Conflict.into());
                }
                total = total
                    .checked_add(bytes.len() as u64)
                    .ok_or(Error::Overflow)?;
                if total > sync::MAX_BYTES {
                    return Err(Error::Limit.into());
                }
                #[cfg(unix)]
                let executable = {
                    use std::os::unix::fs::PermissionsExt;
                    let mode = after.permissions().mode();
                    if mode & 0o7000 != 0 || meta.permissions().mode() != mode {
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
            Manifest::new(self.roots.keys().cloned().collect(), files, true)?,
            blobs,
            excluded,
        ))
    }
}
/// Bounded observation with unique new blob bodies, no secrets or absolute
/// local paths in the revision. The host still authenticates the destination.
pub struct Capture {
    revision: Revision,
    delta: Option<Delta>,
    blobs: BTreeMap<Hash, Vec<u8>>,
    excluded: usize,
    unchanged: bool,
}
impl Capture {
    pub fn revision(&self) -> &Revision {
        &self.revision
    }
    pub fn delta(&self) -> Option<&Delta> {
        self.delta.as_ref()
    }
    pub fn unchanged(&self) -> bool {
        self.unchanged
    }
    pub fn excluded_entries(&self) -> usize {
        self.excluded
    }
    pub fn new_blob(&self, scope: &Scope, hash: Hash) -> Result<Option<&[u8]>> {
        if scope != self.revision.scope() {
            return Err(Error::Scope.into());
        }
        Ok(self.blobs.get(&hash).map(Vec::as_slice))
    }
}

/// Read-only access for the host to map configured roots to local paths.
/// No path received from a remote peer may be passed as a root.
impl Source {
    pub(super) fn allows(&self, path: &LogicalPath) -> bool {
        self.roots.contains_key(&path.root)
            && sync::check_path(path).is_ok()
            && !self.exclusions.iter().any(|rule| covered(rule, path))
    }
    pub(super) fn roots_overlap(&self, path: &Path) -> bool {
        self.roots
            .values()
            .any(|root| root.starts_with(path) || path.starts_with(root))
    }
    pub fn scope(&self) -> &Scope {
        &self.scope
    }
    pub fn root(&self, id: &str) -> Option<&Path> {
        self.roots.get(id).map(PathBuf::as_path)
    }
}
