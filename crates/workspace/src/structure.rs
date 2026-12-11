//! Reviewed structural operations on a trusted, quiescent fixture.
//! No product permission, hostile-writer isolation or transaction guarantee.
use super::{
    Error, FileKind, MAX_CHECKPOINT, MAX_ENTRIES, MAX_FILE, MAX_TREE_BYTES, Result, Workspace,
    as_text, digest, plain, read_bounded, segments, sync_directory, valid_hash,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

const MAX_DEPTH: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum StructureEntry {
    Directory {
        excluded: usize,
    },
    File {
        sha256: String,
        bytes: u64,
        file_kind: FileKind,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Structure {
    pub root_sha256: String,
    pub root_excluded: usize,
    pub entries: BTreeMap<String, StructureEntry>,
    pub structure_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum StructureOp {
    CreateFile {
        path: String,
        text: String,
    },
    CreateBinary {
        path: String,
        bytes: Vec<u8>,
    },
    CreateDirectory {
        path: String,
    },
    Move {
        from: String,
        to: String,
    },
    DeleteFile {
        path: String,
    },
    DeleteDirectory {
        path: String,
    },
    DeleteTree {
        path: String,
    },
    RestoreTree {
        path: String,
        entries: BTreeMap<String, TreeItem>,
    },
}

/// Exact content of one eligible tree member; no filesystem metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TreeItem {
    Directory,
    File { bytes: Vec<u8> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StructureReview {
    pub before: String,
    pub after: String,
    pub approval: String,
    pub checkpoint: String,
    pub affected_paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StructureResult {
    pub before: String,
    pub after: String,
    pub checkpoint: String,
}

/// Recovery never mutates the live project. It only clears a proven
/// quarantine, leaving the original inverse checkpoint available.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum QuarantineState {
    BeforeRename,
    AfterRename,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct QuarantineReview {
    pub checkpoint: String,
    pub path: String,
    pub state: QuarantineState,
    pub structure_sha256: String,
    pub remaining_paths: Vec<String>,
    pub approval: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u32,
    root_sha256: String,
    before: String,
    after: String,
    inverse: StructureOp,
}

struct Plan {
    review: StructureReview,
    record: Vec<u8>,
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(p, _)| p)
}

fn within(path: &str, ancestor: &str) -> bool {
    path == ancestor
        || path
            .strip_prefix(ancestor)
            .is_some_and(|s| s.starts_with('/'))
}

fn validate_path(path: &str) -> Result<()> {
    if segments(path)?.len() > MAX_DEPTH {
        return Err(Error::Limit);
    }
    Ok(())
}

impl Structure {
    pub(crate) fn refresh(&mut self) -> Result<()> {
        let mut count = self.root_excluded;
        let mut total = 0_u64;
        let mut folded = BTreeSet::new();
        for (path, entry) in &self.entries {
            validate_path(path)?;
            if !folded.insert(path.to_lowercase()) {
                return Err(Error::Conflict);
            }
            count = count.checked_add(1).ok_or(Error::Limit)?;
            let p = parent(path);
            if !p.is_empty()
                && !matches!(self.entries.get(p), Some(StructureEntry::Directory { .. }))
            {
                return Err(Error::Conflict);
            }
            match entry {
                StructureEntry::Directory { excluded } => {
                    count = count.checked_add(*excluded).ok_or(Error::Limit)?
                }
                StructureEntry::File { bytes, sha256, .. } => {
                    if *bytes > MAX_FILE as u64 || !valid_hash(sha256) {
                        return Err(Error::Conflict);
                    }
                    total = total.checked_add(*bytes).ok_or(Error::Limit)?;
                }
            }
        }
        if count > MAX_ENTRIES || total > MAX_TREE_BYTES {
            return Err(Error::Limit);
        }
        self.structure_sha256 = digest(&serde_json::to_vec(&(
            "rust-ai-workspace-structure-v1",
            &self.root_sha256,
            self.root_excluded,
            &self.entries,
        ))?);
        Ok(())
    }

    fn destination(&self, path: &str) -> Result<()> {
        validate_path(path)?;
        if self
            .entries
            .keys()
            .any(|p| p.to_lowercase() == path.to_lowercase())
        {
            return Err(Error::Conflict);
        }
        let p = parent(path);
        if !p.is_empty() && !matches!(self.entries.get(p), Some(StructureEntry::Directory { .. })) {
            return Err(Error::Conflict);
        }
        Ok(())
    }
}

fn validate_tree(path: &str, entries: &BTreeMap<String, TreeItem>) -> Result<()> {
    validate_path(path)?;
    if entries.len() > MAX_ENTRIES || !matches!(entries.get(path), Some(TreeItem::Directory)) {
        return Err(Error::InvalidCheckpoint);
    }
    let mut total = 0usize;
    let mut folded = BTreeSet::new();
    for (member, item) in entries {
        validate_path(member)?;
        if !within(member, path)
            || !folded.insert(member.to_lowercase())
            || (member != path && !matches!(entries.get(parent(member)), Some(TreeItem::Directory)))
        {
            return Err(Error::InvalidCheckpoint);
        }
        if let TreeItem::File { bytes } = item {
            total = total.checked_add(bytes.len()).ok_or(Error::Limit)?;
            if bytes.len() > MAX_FILE || total > MAX_CHECKPOINT / 4 {
                return Err(Error::Limit);
            }
        }
    }
    // A restore must also be deletable under the inverse record budget.
    // Reserve room for the record's hashes, root and envelope.
    if serde_json::to_vec(&StructureOp::RestoreTree {
        path: path.into(),
        entries: entries.clone(),
    })?
    .len()
        > MAX_CHECKPOINT - 1024
    {
        return Err(Error::Limit);
    }
    Ok(())
}

fn tree_path(root: &Path, path: &str, member: &str) -> Result<PathBuf> {
    if member == path {
        return Ok(root.to_owned());
    }
    let relative = member
        .strip_prefix(path)
        .and_then(|s| s.strip_prefix('/'))
        .ok_or(Error::UnsafePath)?;
    validate_path(relative)?;
    Ok(root.join(relative))
}

fn verify_tree(root: &Path, path: &str, entries: &BTreeMap<String, TreeItem>) -> Result<()> {
    let mut counts = BTreeMap::<&str, usize>::new();
    for member in entries.keys().filter(|m| m.as_str() != path) {
        *counts.entry(parent(member)).or_default() += 1;
    }
    // Parent first: refuse links and unexpected child counts before descending.
    for (member, item) in entries {
        let target = tree_path(root, path, member)?;
        let metadata = fs::symlink_metadata(&target)?;
        plain(&metadata)?;
        match item {
            TreeItem::Directory if metadata.is_dir() => {
                let expected = counts.get(member.as_str()).copied().unwrap_or(0);
                let mut seen = 0usize;
                for entry in fs::read_dir(&target)? {
                    entry?;
                    seen += 1;
                    if seen > expected {
                        return Err(Error::Conflict);
                    }
                }
                if seen != expected {
                    return Err(Error::Conflict);
                }
            }
            TreeItem::File { bytes } if metadata.is_file() => {
                if read_bounded(&target, MAX_FILE)? != *bytes {
                    return Err(Error::Conflict);
                }
            }
            _ => return Err(Error::Conflict),
        }
    }
    Ok(())
}

/// Verify a remaining subset of the original tree after interrupted
/// leaf-first removal. Walk actual child names, not guessed paths.
fn quarantine_members(
    quarantine: &Path,
    path: &str,
    entries: &BTreeMap<String, TreeItem>,
) -> Result<Vec<String>> {
    let metadata = fs::symlink_metadata(quarantine)?;
    plain(&metadata)?;
    if !metadata.is_dir() {
        return Err(Error::Conflict);
    }
    let mut pending = Vec::new();
    for child in fs::read_dir(quarantine)? {
        let child = child?;
        if child.file_name() != "tree" || !pending.is_empty() {
            return Err(Error::Conflict);
        }
        pending.push(path.to_owned());
    }
    let root = quarantine.join("tree");
    let mut remaining = Vec::new();
    while let Some(member) = pending.pop() {
        if remaining.len() >= entries.len() {
            return Err(Error::Conflict);
        }
        let target = tree_path(&root, path, &member)?;
        let metadata = fs::symlink_metadata(&target)?;
        plain(&metadata)?;
        match entries.get(&member) {
            Some(TreeItem::Directory) if metadata.is_dir() => {
                for child in fs::read_dir(&target)? {
                    let child = child?;
                    let name = child
                        .file_name()
                        .into_string()
                        .map_err(|_| Error::UnsafePath)?;
                    let logical = format!("{member}/{name}");
                    validate_path(&logical)?;
                    if !entries.contains_key(&logical) {
                        return Err(Error::Conflict);
                    }
                    if pending.len() + remaining.len() >= entries.len() {
                        return Err(Error::Limit);
                    }
                    pending.push(logical);
                }
            }
            Some(TreeItem::File { bytes }) if metadata.is_file() => {
                if read_bounded(&target, MAX_FILE)? != *bytes {
                    return Err(Error::Conflict);
                }
            }
            _ => return Err(Error::Conflict),
        }
        remaining.push(member);
    }
    remaining.sort_unstable();
    Ok(remaining)
}

impl Workspace {
    /// Includes empty directories, excluded counts per directory and all
    /// eligible file hashes. Excluded contents and permissions are not hashed.
    pub fn structure(&self) -> Result<Structure> {
        let manifest = self.revision()?;
        let mut files: BTreeMap<_, _> =
            manifest.files.iter().map(|f| (f.path.clone(), f)).collect();
        let mut state = Structure {
            root_sha256: manifest.root_sha256.clone(),
            root_excluded: 0,
            entries: BTreeMap::new(),
            structure_sha256: String::new(),
        };
        let mut pending = vec![String::new()];
        let mut seen = 0_usize;
        let mut excluded = 0_usize;
        while let Some(dir) = pending.pop() {
            let listing = self.list(if dir.is_empty() { None } else { Some(&dir) })?;
            seen = seen
                .checked_add(listing.entries.len())
                .and_then(|n| n.checked_add(listing.skipped))
                .ok_or(Error::Limit)?;
            if seen > MAX_ENTRIES {
                return Err(Error::Limit);
            }
            excluded += listing.skipped;
            if dir.is_empty() {
                state.root_excluded = listing.skipped;
            } else {
                state.entries.insert(
                    dir.clone(),
                    StructureEntry::Directory {
                        excluded: listing.skipped,
                    },
                );
            }
            for item in listing.entries {
                let path = if dir.is_empty() {
                    item.name
                } else {
                    format!("{dir}/{}", item.name)
                };
                validate_path(&path)?;
                if item.directory {
                    pending.push(path);
                } else {
                    let file = files.remove(&path).ok_or(Error::Conflict)?;
                    if item.bytes != Some(file.bytes) {
                        return Err(Error::Conflict);
                    }
                    state.entries.insert(
                        path,
                        StructureEntry::File {
                            sha256: file.sha256.clone(),
                            bytes: file.bytes,
                            file_kind: file.kind,
                        },
                    );
                }
            }
        }
        if !files.is_empty() || excluded != manifest.excluded {
            return Err(Error::Conflict);
        }
        self.require_revision(&manifest.manifest_sha256)?;
        state.refresh()?;
        Ok(state)
    }

    fn require_structure(&self, expected: &str) -> Result<Structure> {
        if !valid_hash(expected) {
            return Err(Error::Conflict);
        }
        let state = self.structure()?;
        if state.structure_sha256 != expected {
            return Err(Error::Conflict);
        }
        Ok(state)
    }

    fn plan_structure(&self, expected: &str, op: &StructureOp) -> Result<Plan> {
        let mut state = self.require_structure(expected)?;
        let mut affected_paths = Vec::new();
        let inverse = match op {
            StructureOp::DeleteTree { path } => {
                validate_path(path)?;
                if !matches!(
                    state.entries.get(path),
                    Some(StructureEntry::Directory { .. })
                ) {
                    return Err(Error::Unsupported);
                }
                let mut entries = BTreeMap::new();
                let mut total = 0usize;
                for (member, entry) in state.entries.iter().filter(|(p, _)| within(p, path)) {
                    let item = match entry {
                        StructureEntry::Directory { excluded: 0 } => TreeItem::Directory,
                        StructureEntry::Directory { .. } => return Err(Error::Excluded),
                        StructureEntry::File {
                            sha256,
                            bytes,
                            file_kind,
                        } => {
                            total = total.checked_add(*bytes as usize).ok_or(Error::Limit)?;
                            if total > MAX_CHECKPOINT / 4 {
                                return Err(Error::Limit);
                            }
                            let content = self.bytes(member)?;
                            if content.len() as u64 != *bytes
                                || digest(&content) != *sha256
                                || (as_text(&content).is_ok() != (*file_kind == FileKind::Text))
                            {
                                return Err(Error::Conflict);
                            }
                            TreeItem::File { bytes: content }
                        }
                    };
                    entries.insert(member.clone(), item);
                    affected_paths.push(member.clone());
                }
                validate_tree(path, &entries)?;
                for member in entries.keys() {
                    state.entries.remove(member);
                }
                StructureOp::RestoreTree {
                    path: path.clone(),
                    entries,
                }
            }
            StructureOp::RestoreTree { path, entries } => {
                state.destination(path)?;
                validate_tree(path, entries)?;
                for (member, item) in entries {
                    state.destination(member)?;
                    let entry = match item {
                        TreeItem::Directory => StructureEntry::Directory { excluded: 0 },
                        TreeItem::File { bytes } => StructureEntry::File {
                            sha256: digest(bytes),
                            bytes: bytes.len() as u64,
                            file_kind: if as_text(bytes).is_ok() {
                                FileKind::Text
                            } else {
                                FileKind::Binary
                            },
                        },
                    };
                    state.entries.insert(member.clone(), entry);
                    affected_paths.push(member.clone());
                }
                StructureOp::DeleteTree { path: path.clone() }
            }
            StructureOp::CreateFile { path, text } => {
                state.destination(path)?;
                if text.len() > MAX_FILE {
                    return Err(Error::Limit);
                }
                as_text(text.as_bytes())?;
                state.entries.insert(
                    path.clone(),
                    StructureEntry::File {
                        sha256: digest(text.as_bytes()),
                        bytes: text.len() as u64,
                        file_kind: FileKind::Text,
                    },
                );
                affected_paths.push(path.clone());
                StructureOp::DeleteFile { path: path.clone() }
            }
            StructureOp::CreateBinary { path, bytes } => {
                state.destination(path)?;
                if bytes.len() > MAX_FILE {
                    return Err(Error::Limit);
                }
                if as_text(bytes).is_ok() {
                    return Err(Error::Unsupported);
                }
                state.entries.insert(
                    path.clone(),
                    StructureEntry::File {
                        sha256: digest(bytes),
                        bytes: bytes.len() as u64,
                        file_kind: FileKind::Binary,
                    },
                );
                affected_paths.push(path.clone());
                StructureOp::DeleteFile { path: path.clone() }
            }
            StructureOp::CreateDirectory { path } => {
                state.destination(path)?;
                state
                    .entries
                    .insert(path.clone(), StructureEntry::Directory { excluded: 0 });
                affected_paths.push(path.clone());
                StructureOp::DeleteDirectory { path: path.clone() }
            }
            StructureOp::DeleteFile { path } => {
                validate_path(path)?;
                let Some(StructureEntry::File {
                    sha256, file_kind, ..
                }) = state.entries.get(path)
                else {
                    return Err(Error::Unsupported);
                };
                let bytes = self.bytes(path)?;
                if digest(&bytes) != *sha256 {
                    return Err(Error::Conflict);
                }
                let inverse = match file_kind {
                    FileKind::Text => StructureOp::CreateFile {
                        path: path.clone(),
                        text: as_text(&bytes)?.to_owned(),
                    },
                    FileKind::Binary => {
                        if as_text(&bytes).is_ok() {
                            return Err(Error::Conflict);
                        }
                        StructureOp::CreateBinary {
                            path: path.clone(),
                            bytes,
                        }
                    }
                };
                state.entries.remove(path);
                affected_paths.push(path.clone());
                inverse
            }
            StructureOp::DeleteDirectory { path } => {
                validate_path(path)?;
                if !matches!(
                    state.entries.get(path),
                    Some(StructureEntry::Directory { excluded: 0 })
                ) || state.entries.keys().any(|p| p != path && within(p, path))
                {
                    return Err(Error::Unsupported);
                }
                state.entries.remove(path);
                affected_paths.push(path.clone());
                StructureOp::CreateDirectory { path: path.clone() }
            }
            StructureOp::Move { from, to } => {
                validate_path(from)?;
                state.destination(to)?;
                if within(to, from) || !state.entries.contains_key(from) {
                    return Err(Error::Conflict);
                }
                let moved: Vec<_> = state
                    .entries
                    .iter()
                    .filter(|(p, _)| within(p, from))
                    .map(|(p, entry)| (p.clone(), entry.clone()))
                    .collect();
                for (p, entry) in &moved {
                    if matches!(entry, StructureEntry::Directory { excluded } if *excluded != 0) {
                        return Err(Error::Excluded);
                    }
                    state.entries.remove(p);
                }
                for (p, entry) in moved {
                    let suffix = p.strip_prefix(from.as_str()).ok_or(Error::Conflict)?;
                    let target = format!("{to}{suffix}");
                    if state.entries.contains_key(&target) {
                        return Err(Error::Conflict);
                    }
                    affected_paths.push(p);
                    affected_paths.push(target.clone());
                    state.entries.insert(target, entry);
                }
                StructureOp::Move {
                    from: to.clone(),
                    to: from.clone(),
                }
            }
        };
        state.refresh()?;
        self.require_structure(expected)?;
        let record = Record {
            version: 1,
            root_sha256: state.root_sha256,
            before: expected.to_owned(),
            after: state.structure_sha256,
            inverse,
        };
        let bytes = serde_json::to_vec(&record)?;
        if bytes.len() > MAX_CHECKPOINT {
            return Err(Error::Limit);
        }
        let checkpoint = digest(&bytes);
        let approval = digest(&serde_json::to_vec(&(
            "rust-ai-workspace-structure-review-v1",
            op,
            &record.before,
            &record.after,
            &checkpoint,
        ))?);
        affected_paths.sort();
        affected_paths.dedup();
        Ok(Plan {
            review: StructureReview {
                before: record.before,
                after: record.after,
                approval,
                checkpoint,
                affected_paths,
            },
            record: bytes,
        })
    }

    pub fn review_structure(&self, expected: &str, op: &StructureOp) -> Result<StructureReview> {
        Ok(self.plan_structure(expected, op)?.review)
    }

    fn new_path(&self, logical: &str) -> Result<PathBuf> {
        validate_path(logical)?;
        let directory = parent(logical);
        let parent_path = if directory.is_empty() {
            self.root.clone()
        } else {
            self.resolve(directory)?
        };
        let name = logical.rsplit('/').next().ok_or(Error::UnsafePath)?;
        let path = parent_path.join(name);
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(path),
            Err(e) => Err(e.into()),
            Ok(_) => Err(Error::Conflict),
        }
    }

    fn publish_record(&self, plan: &Plan) -> Result<()> {
        let path = self
            .control
            .join(format!("structure-{}.json", plan.review.checkpoint));
        let mut stage = tempfile::NamedTempFile::new_in(&self.control)?;
        stage.write_all(&plan.record)?;
        stage.as_file().sync_all()?;
        match stage.persist_noclobber(&path) {
            Ok(_) => {}
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => {
                if read_bounded(&path, MAX_CHECKPOINT)? != plan.record {
                    return Err(Error::InvalidCheckpoint);
                }
            }
            Err(e) => return Err(e.error.into()),
        }
        sync_directory(&self.control)
    }

    fn create_bytes(&self, path: &str, bytes: &[u8]) -> Result<()> {
        let destination = self.new_path(path)?;
        let p = destination.parent().ok_or(Error::UnsafePath)?;
        let mut stage = tempfile::NamedTempFile::new_in(p)?;
        stage.write_all(bytes)?;
        stage.as_file().sync_all()?;
        stage.persist_noclobber(&destination).map_err(|e| e.error)?;
        sync_directory(p)
    }

    /// Move the entire reviewed directory outside the live tree before
    /// deleting its known members. No cross-volume copy fallback. Keep a
    /// deterministic recovery directory if any post-rename operation fails.
    fn delete_tree(
        &self,
        path: &str,
        entries: &BTreeMap<String, TreeItem>,
        checkpoint: &str,
    ) -> Result<()> {
        let source = self.resolve(path)?;
        let quarantine = self.control.join(format!("structure-trash-{checkpoint}"));
        fs::create_dir(&quarantine)?;
        let tree = quarantine.join("tree");
        if let Err(e) = fs::rename(&source, &tree) {
            fs::remove_dir(&quarantine)?;
            return Err(e.into());
        }
        sync_directory(source.parent().ok_or(Error::UnsafePath)?)?;
        sync_directory(&quarantine)?;
        sync_directory(&self.control)?;
        // Verify all members and child counts before any physical removal.
        // On error the quarantined content is left for explicit recovery.
        verify_tree(&tree, path, entries)?;
        for (member, item) in entries.iter().rev() {
            let target = tree_path(&tree, path, member)?;
            match item {
                TreeItem::Directory => fs::remove_dir(&target)?,
                TreeItem::File { bytes } => {
                    if read_bounded(&target, MAX_FILE)? != *bytes {
                        return Err(Error::Conflict);
                    }
                    fs::remove_file(&target)?;
                }
            }
            sync_directory(target.parent().ok_or(Error::UnsafePath)?)?;
        }
        fs::remove_dir(&quarantine)?;
        sync_directory(&self.control)
    }

    fn restore_tree(&self, path: &str, entries: &BTreeMap<String, TreeItem>) -> Result<()> {
        validate_tree(path, entries)?;
        let destination = self.new_path(path)?;
        let parent = destination.parent().ok_or(Error::UnsafePath)?;
        let stage = tempfile::Builder::new()
            .prefix(".workspace-tree-")
            .tempdir_in(parent)?;
        for (member, item) in entries {
            if member == path {
                continue;
            }
            let target = tree_path(stage.path(), path, member)?;
            match item {
                TreeItem::Directory => fs::create_dir(&target)?,
                TreeItem::File { bytes } => {
                    let mut file = fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&target)?;
                    file.write_all(bytes)?;
                    file.sync_all()?;
                }
            }
        }
        verify_tree(stage.path(), path, entries)?;
        for (member, item) in entries.iter().rev() {
            if matches!(item, TreeItem::Directory) {
                sync_directory(&tree_path(stage.path(), path, member)?)?;
            }
        }
        if self.new_path(path)? != destination {
            return Err(Error::Conflict);
        }
        fs::rename(stage.path(), &destination)?;
        sync_directory(parent)
    }

    fn execute_structure(&self, op: &StructureOp, plan: &Plan) -> Result<()> {
        match op {
            StructureOp::DeleteTree { path } => {
                let record: Record = serde_json::from_slice(&plan.record)?;
                let StructureOp::RestoreTree {
                    path: original,
                    entries,
                } = record.inverse
                else {
                    return Err(Error::InvalidCheckpoint);
                };
                if original != *path {
                    return Err(Error::InvalidCheckpoint);
                }
                validate_tree(path, &entries)?;
                self.delete_tree(path, &entries, &plan.review.checkpoint)?;
            }
            StructureOp::RestoreTree { path, entries } => self.restore_tree(path, entries)?,
            StructureOp::CreateFile { path, text } => self.create_bytes(path, text.as_bytes())?,
            StructureOp::CreateBinary { path, bytes } => self.create_bytes(path, bytes)?,
            StructureOp::CreateDirectory { path } => {
                let destination = self.new_path(path)?;
                fs::create_dir(&destination)?;
                sync_directory(destination.parent().ok_or(Error::UnsafePath)?)?;
            }
            StructureOp::DeleteFile { path } => {
                let source = self.resolve(path)?;
                let meta = fs::symlink_metadata(&source)?;
                plain(&meta)?;
                if !meta.is_file() {
                    return Err(Error::Unsupported);
                }
                fs::remove_file(&source)?;
                sync_directory(source.parent().ok_or(Error::UnsafePath)?)?;
            }
            StructureOp::DeleteDirectory { path } => {
                let source = self.resolve(path)?;
                // This variant remains empty-only; DeleteTree is explicit.
                fs::remove_dir(&source)?;
                sync_directory(source.parent().ok_or(Error::UnsafePath)?)?;
            }
            StructureOp::Move { from, to } => {
                let source = self.resolve(from)?;
                let destination = self.new_path(to)?;
                // Quiescent fixture only. std rename is not a portable no-clobber
                // primitive against a writer racing the destination check.
                fs::rename(&source, &destination)?;
                sync_directory(source.parent().ok_or(Error::UnsafePath)?)?;
                sync_directory(destination.parent().ok_or(Error::UnsafePath)?)?;
            }
        }
        Ok(())
    }

    fn commit_structure(&self, op: &StructureOp, plan: &Plan) -> Result<StructureResult> {
        self.require_structure(&plan.review.before)?;
        self.publish_record(plan)?;
        self.require_structure(&plan.review.before)?;
        self.execute_structure(op, plan)?;
        // An error here may mean the operation already took effect. Do not retry
        // automatically: compare the current digest against both review states.
        self.require_structure(&plan.review.after)?;
        Ok(StructureResult {
            before: plan.review.before.clone(),
            after: plan.review.after.clone(),
            checkpoint: plan.review.checkpoint.clone(),
        })
    }

    pub fn apply_structure(
        &self,
        expected: &str,
        op: &StructureOp,
        approval: &str,
        confirmed: bool,
    ) -> Result<StructureResult> {
        if !confirmed || !valid_hash(approval) {
            return Err(Error::Conflict);
        }
        let plan = self.plan_structure(expected, op)?;
        if plan.review.approval != approval {
            return Err(Error::Conflict);
        }
        self.commit_structure(op, &plan)
    }

    /// Bounded discovery of candidate IDs, not proof that they are safe.
    pub fn quarantine_candidates(&self) -> Result<Vec<String>> {
        let mut candidates = Vec::new();
        for (index, entry) in fs::read_dir(&self.control)?.enumerate() {
            if index >= MAX_ENTRIES {
                return Err(Error::Limit);
            }
            let entry = entry?;
            let name = entry.file_name();
            if let Some(id) = name
                .to_str()
                .and_then(|s| s.strip_prefix("structure-trash-"))
            {
                if !valid_hash(id) {
                    return Err(Error::InvalidCheckpoint);
                }
                candidates.push(id.to_owned());
            }
        }
        candidates.sort_unstable();
        Ok(candidates)
    }

    fn plan_quarantine(&self, checkpoint: &str) -> Result<(QuarantineReview, Record)> {
        if !valid_hash(checkpoint) {
            return Err(Error::InvalidCheckpoint);
        }
        let bytes = read_bounded(
            &self.control.join(format!("structure-{checkpoint}.json")),
            MAX_CHECKPOINT,
        )?;
        if digest(&bytes) != checkpoint {
            return Err(Error::InvalidCheckpoint);
        }
        let record: Record = serde_json::from_slice(&bytes)?;
        let current = self.structure()?;
        if record.version != 1
            || !valid_hash(&record.before)
            || !valid_hash(&record.after)
            || record.before == record.after
            || record.root_sha256 != current.root_sha256
        {
            return Err(Error::InvalidCheckpoint);
        }
        let StructureOp::RestoreTree { path, entries } = &record.inverse else {
            return Err(Error::InvalidCheckpoint);
        };
        validate_tree(path, entries)?;
        let quarantine = self.control.join(format!("structure-trash-{checkpoint}"));
        let remaining_paths = quarantine_members(&quarantine, path, entries)?;
        let state = if current.structure_sha256 == record.before && remaining_paths.is_empty() {
            // Before rename: the entire live tree must match the original
            // deletion plan, including its inverse payload.
            let op = StructureOp::DeleteTree { path: path.clone() };
            let plan = self.plan_structure(&record.before, &op)?;
            if plan.review.checkpoint != checkpoint || plan.review.after != record.after {
                return Err(Error::InvalidCheckpoint);
            }
            QuarantineState::BeforeRename
        } else if current.structure_sha256 == record.after {
            // After rename: prove the durable inverse reconstructs the
            // original state before authorizing cleanup of any remnants.
            let plan = self.plan_structure(&record.after, &record.inverse)?;
            if plan.review.after != record.before {
                return Err(Error::InvalidCheckpoint);
            }
            QuarantineState::AfterRename
        } else {
            return Err(Error::Conflict);
        };
        if self.structure()? != current
            || quarantine_members(&quarantine, path, entries)? != remaining_paths
        {
            return Err(Error::Conflict);
        }
        let approval = digest(&serde_json::to_vec(&(
            "rust-ai-workspace-quarantine-review-v1",
            checkpoint,
            path,
            state,
            &current.structure_sha256,
            &remaining_paths,
        ))?);
        Ok((
            QuarantineReview {
                checkpoint: checkpoint.to_owned(),
                path: path.clone(),
                state,
                structure_sha256: current.structure_sha256,
                remaining_paths,
                approval,
            },
            record,
        ))
    }

    pub fn review_quarantine(&self, checkpoint: &str) -> Result<QuarantineReview> {
        Ok(self.plan_quarantine(checkpoint)?.0)
    }

    /// Clear only verified remnants after an explicit fresh review.
    /// No implicit retry of delete, restore, or removal of the checkpoint.
    pub fn apply_quarantine(
        &self,
        checkpoint: &str,
        approval: &str,
        confirmed: bool,
    ) -> Result<QuarantineReview> {
        if !confirmed || !valid_hash(approval) {
            return Err(Error::Conflict);
        }
        let (review, record) = self.plan_quarantine(checkpoint)?;
        if review.approval != approval {
            return Err(Error::Conflict);
        }
        let StructureOp::RestoreTree { path, entries } = record.inverse else {
            return Err(Error::InvalidCheckpoint);
        };
        let quarantine = self.control.join(format!("structure-trash-{checkpoint}"));
        let tree = quarantine.join("tree");
        // Preserve the last known durable inverse before cleanup.
        sync_directory(&self.control)?;
        self.require_structure(&review.structure_sha256)?;
        if quarantine_members(&quarantine, &path, &entries)? != review.remaining_paths {
            return Err(Error::Conflict);
        }
        for member in review.remaining_paths.iter().rev() {
            let target = tree_path(&tree, &path, member)?;
            let metadata = fs::symlink_metadata(&target)?;
            plain(&metadata)?;
            match entries.get(member) {
                Some(TreeItem::Directory) if metadata.is_dir() => fs::remove_dir(&target)?,
                Some(TreeItem::File { bytes }) if metadata.is_file() => {
                    if read_bounded(&target, MAX_FILE)? != *bytes {
                        return Err(Error::Conflict);
                    }
                    fs::remove_file(&target)?;
                }
                _ => return Err(Error::Conflict),
            }
            sync_directory(target.parent().ok_or(Error::UnsafePath)?)?;
        }
        fs::remove_dir(&quarantine)?;
        sync_directory(&self.control)?;
        self.require_structure(&review.structure_sha256)?;
        Ok(review)
    }

    fn plan_structure_undo(&self, checkpoint: &str) -> Result<(StructureOp, Plan)> {
        if !valid_hash(checkpoint) {
            return Err(Error::InvalidCheckpoint);
        }
        let bytes = read_bounded(
            &self.control.join(format!("structure-{checkpoint}.json")),
            MAX_CHECKPOINT,
        )?;
        if digest(&bytes) != checkpoint {
            return Err(Error::InvalidCheckpoint);
        }
        let record: Record = serde_json::from_slice(&bytes)?;
        if record.version != 1
            || !valid_hash(&record.before)
            || !valid_hash(&record.after)
            || record.before == record.after
            || record.root_sha256 != self.structure()?.root_sha256
        {
            return Err(Error::InvalidCheckpoint);
        }
        let plan = self.plan_structure(&record.after, &record.inverse)?;
        if plan.review.after != record.before {
            return Err(Error::InvalidCheckpoint);
        }
        Ok((record.inverse, plan))
    }

    /// Preview the inverse, including every affected source/destination path.
    /// Does not expose checkpoint contents or mutate disk.
    pub fn review_structure_undo(&self, checkpoint: &str) -> Result<StructureReview> {
        Ok(self.plan_structure_undo(checkpoint)?.1.review)
    }

    /// Explicit approval of the inverse, bound to its fresh structural plan.
    pub fn apply_structure_undo(
        &self,
        checkpoint: &str,
        approval: &str,
        confirmed: bool,
    ) -> Result<StructureResult> {
        if !confirmed || !valid_hash(approval) {
            return Err(Error::Conflict);
        }
        let (op, plan) = self.plan_structure_undo(checkpoint)?;
        if plan.review.approval != approval {
            return Err(Error::Conflict);
        }
        self.commit_structure(&op, &plan)
    }

    /// Legacy fixture undo: exact post-state and explicit confirmation.
    /// The inverse itself publishes a checkpoint, allowing explicit redo.
    pub fn undo_structure(&self, checkpoint: &str, confirmed: bool) -> Result<StructureResult> {
        if !confirmed {
            return Err(Error::InvalidCheckpoint);
        }
        let (op, plan) = self.plan_structure_undo(checkpoint)?;
        self.commit_structure(&op, &plan)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StructureChange {
    pub path: String,
    pub before: Option<StructureEntry>,
    pub after: Option<StructureEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StructureDelta {
    pub before: String,
    pub after: String,
    pub root_excluded_before: usize,
    pub root_excluded_after: usize,
    pub changes: Vec<StructureChange>,
}

/// Includes empty folders and type changes. No rename inference or author
/// attribution. Excluded contents, permissions and ABA remain unobserved.
pub fn compare_structures(before: &Structure, after: &Structure) -> Result<StructureDelta> {
    if before.root_sha256 != after.root_sha256 || !valid_hash(&before.root_sha256) {
        return Err(Error::Conflict);
    }
    for state in [before, after] {
        let mut checked = state.clone();
        checked.refresh()?;
        if checked.structure_sha256 != state.structure_sha256 {
            return Err(Error::Conflict);
        }
    }
    let paths: BTreeSet<_> = before.entries.keys().chain(after.entries.keys()).collect();
    let changes = paths
        .into_iter()
        .filter_map(|path| {
            let a = before.entries.get(path);
            let b = after.entries.get(path);
            (a != b).then(|| StructureChange {
                path: path.clone(),
                before: a.cloned(),
                after: b.cloned(),
            })
        })
        .collect();
    Ok(StructureDelta {
        before: before.structure_sha256.clone(),
        after: after.structure_sha256.clone(),
        root_excluded_before: before.root_excluded,
        root_excluded_after: after.root_excluded,
        changes,
    })
}
