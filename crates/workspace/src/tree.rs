//! Bounded observation of the eligible files in a quiescent local copy.
//! Manifests carry metadata, not content, authorization or an atomic snapshot.
use super::{
    Error, MAX_ENTRIES, MAX_FILE, Result, Workspace, as_text, digest, plain, read_bounded,
    segments, valid_hash,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
};

pub const MAX_TREE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_DEPTH: usize = 64;
const POLICY: &str = "workspace-lab-exclusions-v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileKind {
    Text,
    Binary,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestFile {
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
    pub kind: FileKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub version: u32,
    pub root_sha256: String,
    pub policy: String,
    pub files: Vec<ManifestFile>,
    pub excluded: usize,
    /// Unclassifiable names, links, special files or oversize files.
    /// A nonzero value blocks a comparison that would infer deletions.
    pub unobserved: usize,
    pub total_bytes: u64,
    pub manifest_sha256: String,
}

fn manifest_digest(m: &Manifest) -> Result<String> {
    Ok(digest(&serde_json::to_vec(&(
        "rust-ai-workspace-manifest-v1",
        m.version,
        &m.root_sha256,
        &m.policy,
        &m.files,
        m.excluded,
        m.unobserved,
        m.total_bytes,
    ))?))
}

impl Manifest {
    pub fn validate(&self) -> Result<()> {
        if self.version != 1
            || self.policy != POLICY
            || !valid_hash(&self.root_sha256)
            || self
                .files
                .len()
                .checked_add(self.excluded)
                .and_then(|n| n.checked_add(self.unobserved))
                .is_none_or(|n| n > MAX_ENTRIES)
        {
            return Err(Error::Conflict);
        }
        let mut previous: Option<&str> = None;
        let mut folded = BTreeSet::new();
        let mut total = 0_u64;
        for f in &self.files {
            if segments(&f.path)?.len() > MAX_DEPTH
                || !valid_hash(&f.sha256)
                || f.bytes > MAX_FILE as u64
                || previous.is_some_and(|p| p >= f.path.as_str())
                || !folded.insert(f.path.to_lowercase())
            {
                return Err(Error::Conflict);
            }
            previous = Some(&f.path);
            total = total.checked_add(f.bytes).ok_or(Error::Limit)?;
        }
        // A manifest describes only files, never a path both as a file
        // and as an ancestor of another file.
        for f in &self.files {
            for (index, _) in f.path.match_indices('/') {
                if folded.contains(&f.path[..index].to_lowercase()) {
                    return Err(Error::Conflict);
                }
            }
        }
        if total > MAX_TREE_BYTES
            || total != self.total_bytes
            || manifest_digest(self)? != self.manifest_sha256
        {
            return Err(Error::Conflict);
        }
        Ok(())
    }
}

impl Workspace {
    /// Walks the existing exclusions, with a global entry/byte/depth budget,
    /// never following symlinks or reading oversized files. Excluded names
    /// are not returned. Case collisions fail closed, not merged.
    pub fn manifest(&self) -> Result<Manifest> {
        let mut pending = vec![String::new()];
        let mut seen = 0_usize;
        let mut names = BTreeSet::new();
        let mut m = Manifest {
            version: 1,
            root_sha256: digest(self.root.as_os_str().as_encoded_bytes()),
            policy: POLICY.to_owned(),
            files: Vec::new(),
            excluded: 0,
            unobserved: 0,
            total_bytes: 0,
            manifest_sha256: String::new(),
        };
        while let Some(dir) = pending.pop() {
            let physical = if dir.is_empty() {
                self.root.clone()
            } else {
                self.resolve(&dir)?
            };
            for entry in fs::read_dir(physical)? {
                seen += 1;
                if seen > MAX_ENTRIES {
                    return Err(Error::Limit);
                }
                let entry = entry?;
                let name = entry.file_name();
                let Some(name) = name.to_str() else {
                    m.unobserved += 1;
                    continue;
                };
                let logical = if dir.is_empty() {
                    name.to_owned()
                } else {
                    format!("{dir}/{name}")
                };
                match segments(&logical) {
                    Ok(parts) if parts.len() <= MAX_DEPTH => {}
                    Ok(_) => return Err(Error::Limit),
                    Err(Error::Excluded) => {
                        m.excluded += 1;
                        continue;
                    }
                    Err(_) => {
                        m.unobserved += 1;
                        continue;
                    }
                }
                if !names.insert(logical.to_lowercase()) {
                    return Err(Error::Conflict);
                }
                let meta = fs::symlink_metadata(entry.path())?;
                if plain(&meta).is_err() {
                    m.unobserved += 1;
                    continue;
                }
                let path = self.resolve(&logical)?;
                if meta.is_dir() {
                    pending.push(logical);
                } else {
                    if meta.len() > MAX_FILE as u64 {
                        m.unobserved += 1;
                        continue;
                    }
                    if m.total_bytes.checked_add(meta.len()).ok_or(Error::Limit)? > MAX_TREE_BYTES {
                        return Err(Error::Limit);
                    }
                    let data = read_bounded(&path, MAX_FILE)?;
                    if data.len() as u64 != meta.len() {
                        return Err(Error::Conflict);
                    }
                    m.total_bytes = m
                        .total_bytes
                        .checked_add(data.len() as u64)
                        .ok_or(Error::Limit)?;
                    m.files.push(ManifestFile {
                        path: logical,
                        bytes: data.len() as u64,
                        sha256: digest(&data),
                        kind: if as_text(&data).is_ok() {
                            FileKind::Text
                        } else {
                            FileKind::Binary
                        },
                    });
                }
            }
        }
        m.files.sort_by(|a, b| a.path.cmp(&b.path));
        m.manifest_sha256 = manifest_digest(&m)?;
        m.validate()?;
        Ok(m)
    }

    /// Global literal search, exact byte offsets and file hash. Binary
    /// files are counted but not decoded. Re-read against the observation
    /// so a changed file never yields a stale cited match.
    pub fn search_tree(&self, needle: &str, limit: usize) -> Result<TreeSearch> {
        if needle.is_empty()
            || needle.len() > super::MAX_PATH
            || needle.contains(['\n', '\r', '\0'])
            || limit == 0
            || limit > MAX_ENTRIES
        {
            return Err(Error::Limit);
        }
        let m = self.manifest()?;
        let mut output = TreeSearch {
            manifest_sha256: m.manifest_sha256,
            hits: Vec::new(),
            truncated: false,
            excluded: m.excluded,
            unobserved: m.unobserved,
            binary: 0,
        };
        output.binary = m
            .files
            .iter()
            .filter(|f| f.kind == FileKind::Binary)
            .count();
        for f in m.files.iter().filter(|f| f.kind == FileKind::Text) {
            let bytes = self.bytes(&f.path)?;
            if digest(&bytes) != f.sha256 {
                return Err(Error::Conflict);
            }
            let mut offset = 0_usize;
            for (line, text) in as_text(&bytes)?.split_inclusive('\n').enumerate() {
                for (relative, _) in text.match_indices(needle) {
                    if output.hits.len() == limit {
                        output.truncated = true;
                        return Ok(output);
                    }
                    output.hits.push(TreeHit {
                        path: f.path.clone(),
                        sha256: f.sha256.clone(),
                        line: line + 1,
                        byte_offset: offset + relative,
                    });
                }
                offset += text.len();
            }
        }
        Ok(output)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TreeHit {
    pub path: String,
    pub sha256: String,
    pub line: usize,
    pub byte_offset: usize,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TreeSearch {
    pub manifest_sha256: String,
    pub hits: Vec<TreeHit>,
    pub truncated: bool,
    pub excluded: usize,
    pub unobserved: usize,
    pub binary: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Added,
    Removed,
    Modified,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Change {
    pub path: String,
    pub kind: ChangeKind,
    pub before: Option<ManifestFile>,
    pub after: Option<ManifestFile>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RenameHint {
    pub from: String,
    pub to: String,
    pub sha256: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ManifestDiff {
    pub base_sha256: String,
    pub target_sha256: String,
    pub changes: Vec<Change>,
    pub rename_hints: Vec<RenameHint>,
}

/// Compare metadata from the same local root/policy; no writes. Incomplete
/// observations fail closed rather than labeling unobserved paths deleted.
/// Rename hints are only unique added/removed exact-content pairs, not
/// proof of filesystem rename or authority to move a file.
pub fn compare_manifests(base: &Manifest, target: &Manifest) -> Result<ManifestDiff> {
    base.validate()?;
    target.validate()?;
    if base.root_sha256 != target.root_sha256
        || base.policy != target.policy
        || base.unobserved != 0
        || target.unobserved != 0
    {
        return Err(Error::Conflict);
    }
    let before: BTreeMap<&str, &ManifestFile> =
        base.files.iter().map(|f| (f.path.as_str(), f)).collect();
    let after: BTreeMap<&str, &ManifestFile> =
        target.files.iter().map(|f| (f.path.as_str(), f)).collect();
    let paths: BTreeSet<&str> = before.keys().chain(after.keys()).copied().collect();
    let mut changes = Vec::new();
    for path in paths {
        let a = before.get(path).copied();
        let b = after.get(path).copied();
        let kind = match (a, b) {
            (Some(x), Some(y)) if x == y => continue,
            (Some(_), Some(_)) => ChangeKind::Modified,
            (Some(_), None) => ChangeKind::Removed,
            (None, Some(_)) => ChangeKind::Added,
            (None, None) => return Err(Error::Conflict),
        };
        changes.push(Change {
            path: path.to_owned(),
            kind,
            before: a.cloned(),
            after: b.cloned(),
        });
    }
    let mut removed: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut added: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for change in &changes {
        match (&change.kind, &change.before, &change.after) {
            (ChangeKind::Removed, Some(f), None) => {
                removed.entry(&f.sha256).or_default().push(&f.path)
            }
            (ChangeKind::Added, None, Some(f)) => added.entry(&f.sha256).or_default().push(&f.path),
            _ => {}
        }
    }
    let mut rename_hints = Vec::new();
    for (hash, sources) in removed {
        if let Some(destinations) = added.get(hash) {
            if let ([source], [destination]) = (sources.as_slice(), destinations.as_slice()) {
                rename_hints.push(RenameHint {
                    from: (*source).to_owned(),
                    to: (*destination).to_owned(),
                    sha256: hash.to_owned(),
                });
            }
        }
    }
    Ok(ManifestDiff {
        base_sha256: base.manifest_sha256.clone(),
        target_sha256: target.manifest_sha256.clone(),
        changes,
        rename_hints,
    })
}
