//! Workspace checkpoint orchestration; storage and retention belong to F03.
//! Restore is a staged copy to a new path, never an in-place cutover.
use super::{
    Error, FileKind, MAX_FILE, Result, Structure, StructureEntry, Workspace, as_text, digest,
    plain, private_dir, read_bounded, segments, sync_directory, valid_hash,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const MAX_MANIFEST: usize = 8 * MAX_FILE;

/// A caller-authorized, exact-scope storage adapter. Implementations must
/// make objects durable before returning, pin them until manifest publication,
/// publish the manifest and references atomically, and enforce read limits.
/// Failed capture may leave unreferenced objects for backend reconciliation;
/// never automatically delete objects (they may be shared).
pub trait CheckpointStore {
    fn put_object(&mut self, sha256: &str, bytes: &[u8]) -> Result<()>;
    fn get_object(&mut self, sha256: &str, max_bytes: usize) -> Result<Vec<u8>>;
    fn publish_manifest(&mut self, sha256: &str, bytes: &[u8], objects: &[String]) -> Result<()>;
    fn get_manifest(&mut self, sha256: &str, max_bytes: usize) -> Result<Vec<u8>>;
}

/// Portable modification timestamp of an eligible regular file or directory.
/// Provisional scope: nonnegative Unix epoch; reject unsupported precision
/// or platform range rather than silently rounding or guessing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileModified {
    pub seconds: u64,
    pub nanos: u32,
}

impl FileModified {
    fn from_path(path: &Path, directory: bool) -> Result<Self> {
        let metadata = fs::symlink_metadata(path)?;
        plain(&metadata)?;
        if (directory && !metadata.is_dir()) || (!directory && !metadata.is_file()) {
            return Err(Error::Conflict);
        }
        let elapsed = metadata
            .modified()?
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Error::Unsupported)?;
        Ok(Self {
            seconds: elapsed.as_secs(),
            nanos: elapsed.subsec_nanos(),
        })
    }

    fn to_time(self) -> Result<SystemTime> {
        if self.nanos >= 1_000_000_000 {
            return Err(Error::InvalidCheckpoint);
        }
        UNIX_EPOCH
            .checked_add(Duration::new(self.seconds, self.nanos))
            .ok_or(Error::InvalidCheckpoint)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MetadataCheckpointReview {
    pub structure_sha256: String,
    pub modified: BTreeMap<String, FileModified>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub directory_modified: Option<BTreeMap<String, FileModified>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unix_modes: Option<BTreeMap<String, u32>>,
    pub approval: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckpointManifest {
    pub version: u32,
    pub source: Structure,
    pub objects: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified: Option<BTreeMap<String, FileModified>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directory_modified: Option<BTreeMap<String, FileModified>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unix_modes: Option<BTreeMap<String, u32>>,
}

impl CheckpointManifest {
    fn validate(&self) -> Result<()> {
        if !valid_hash(&self.source.root_sha256) {
            return Err(Error::InvalidCheckpoint);
        }
        let mut checked = self.source.clone();
        checked.refresh()?;
        if checked != self.source {
            return Err(Error::InvalidCheckpoint);
        }
        match (
            self.version,
            &self.modified,
            &self.directory_modified,
            &self.unix_modes,
        ) {
            (1, None, None, None)
            | (2, Some(_), None, None)
            | (3, Some(_), Some(_), None)
            | (4, Some(_), Some(_), Some(_)) => {}
            _ => return Err(Error::InvalidCheckpoint),
        }
        if let Some(modes) = &self.unix_modes {
            validate_modes(&self.source, modes)?;
        }
        if let Some(modified) = &self.modified {
            validate_modified_map(&self.source, modified, false)?;
        }
        if let Some(modified) = &self.directory_modified {
            validate_modified_map(&self.source, modified, true)?;
        }
        let objects = self.object_entries()?;
        if self.objects.iter().ne(objects.keys()) {
            return Err(Error::InvalidCheckpoint);
        }
        Ok(())
    }

    // Equal object IDs must have the same size and type descriptor.
    // Reject inconsistent deduplication before reading any object.
    fn object_entries(&self) -> Result<BTreeMap<String, &StructureEntry>> {
        let mut objects = BTreeMap::new();
        for entry in self.source.entries.values() {
            if let StructureEntry::File { sha256, .. } = entry {
                if let Some(old) = objects.insert(sha256.clone(), entry) {
                    if old != entry {
                        return Err(Error::InvalidCheckpoint);
                    }
                }
            }
        }
        Ok(objects)
    }

    pub fn id(&self) -> Result<String> {
        self.validate()?;
        let bytes = serde_json::to_vec(self)?;
        if bytes.len() > MAX_MANIFEST {
            return Err(Error::Limit);
        }
        Ok(digest(&bytes))
    }
}

fn validate_modified_map(
    state: &Structure,
    modified: &BTreeMap<String, FileModified>,
    directory: bool,
) -> Result<()> {
    let paths = state.entries.iter().filter_map(|(path, entry)| {
        (matches!(entry, StructureEntry::Directory { .. }) == directory).then_some(path)
    });
    if modified.keys().ne(paths) {
        return Err(Error::InvalidCheckpoint);
    }
    for value in modified.values() {
        value.to_time()?;
    }
    Ok(())
}

/// Only ordinary Unix mode bits, never setuid, setgid or sticky.
/// Files must remain owner-readable for audit; directories must remain
/// owner-rwx so staging can be traversed and cleaned after failure.
/// This is deliberately not a full permission/ACL backup.
fn validate_mode(mode: u32, directory: bool) -> Result<()> {
    let required = if directory { 0o700 } else { 0o400 };
    if mode & !0o777 != 0 || mode & required != required {
        return Err(Error::Unsupported);
    }
    Ok(())
}

fn validate_modes(state: &Structure, modes: &BTreeMap<String, u32>) -> Result<()> {
    if modes.keys().ne(state.entries.keys()) {
        return Err(Error::InvalidCheckpoint);
    }
    for (path, entry) in &state.entries {
        validate_mode(
            modes[path],
            matches!(entry, StructureEntry::Directory { .. }),
        )?;
    }
    Ok(())
}

fn unix_mode(path: &Path, directory: bool) -> Result<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta = fs::symlink_metadata(path)?;
        plain(&meta)?;
        if (directory && !meta.is_dir()) || (!directory && !meta.is_file()) {
            return Err(Error::Conflict);
        }
        // Keep special bits for validation rather than silently dropping them.
        let mode = meta.permissions().mode() & 0o7777;
        validate_mode(mode, directory)?;
        Ok(mode)
    }
    #[cfg(not(unix))]
    {
        let _ = (path, directory);
        Err(Error::Unsupported)
    }
}

fn apply_unix_mode(file: &fs::File, mode: u32, directory: bool) -> Result<()> {
    validate_mode(mode, directory)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(mode))?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = file;
        Err(Error::Unsupported)
    }
}

fn verify_object(entry: &StructureEntry, bytes: &[u8]) -> Result<()> {
    let StructureEntry::File {
        sha256,
        bytes: size,
        file_kind,
    } = entry
    else {
        return Err(Error::InvalidCheckpoint);
    };
    if bytes.len() > MAX_FILE
        || bytes.len() as u64 != *size
        || digest(bytes) != *sha256
        || (as_text(bytes).is_ok() != (*file_kind == FileKind::Text))
    {
        return Err(Error::InvalidCheckpoint);
    }
    Ok(())
}

impl Workspace {
    /// Captures a reviewed, strictly observed eligible tree. The external
    /// adapter is responsible for scope, quota, encryption, pinning and GC.
    /// No source mutation, no capture of ignored contents or metadata.
    pub fn create_checkpoint(
        &self,
        expected: &str,
        confirmed: bool,
        store: &mut impl CheckpointStore,
    ) -> Result<CheckpointManifest> {
        self.capture_checkpoint(expected, None, confirmed, store)
    }

    fn observe_modified(
        &self,
        state: &Structure,
        directory: bool,
    ) -> Result<BTreeMap<String, FileModified>> {
        let mut modified = BTreeMap::new();
        for (path, entry) in &state.entries {
            if matches!(entry, StructureEntry::Directory { .. }) == directory {
                let value = FileModified::from_path(&self.resolve(path)?, directory)?;
                value.to_time()?;
                modified.insert(path.clone(), value);
            }
        }
        Ok(modified)
    }

    /// Opt-in metadata review: no writes to the store or source.
    /// No timestamps of excluded entries, directories or root are captured.
    pub fn review_metadata_checkpoint(&self) -> Result<MetadataCheckpointReview> {
        self.review_modified(false, false)
    }

    /// V3 opt-in adds modification times of eligible directories.
    /// Root and excluded entries are not captured.
    pub fn review_tree_metadata_checkpoint(&self) -> Result<MetadataCheckpointReview> {
        self.review_modified(true, false)
    }

    /// V4 is explicit opt-in to ordinary Unix mode bits and timestamps.
    /// Unsupported platforms and special/restrictive modes fail closed.
    pub fn review_unix_metadata_checkpoint(&self) -> Result<MetadataCheckpointReview> {
        self.review_modified(true, true)
    }

    fn observe_modes(&self, state: &Structure) -> Result<BTreeMap<String, u32>> {
        if !cfg!(unix) {
            return Err(Error::Unsupported);
        }
        let mut modes = BTreeMap::new();
        for (path, entry) in &state.entries {
            modes.insert(
                path.clone(),
                unix_mode(
                    &self.resolve(path)?,
                    matches!(entry, StructureEntry::Directory { .. }),
                )?,
            );
        }
        Ok(modes)
    }

    fn review_modified(
        &self,
        directories: bool,
        permissions: bool,
    ) -> Result<MetadataCheckpointReview> {
        let state = self.structure()?;
        let modified = self.observe_modified(&state, false)?;
        let directory_modified = if directories {
            Some(self.observe_modified(&state, true)?)
        } else {
            None
        };
        let unix_modes = if permissions {
            Some(self.observe_modes(&state)?)
        } else {
            None
        };
        if self.structure()? != state
            || self.observe_modified(&state, false)? != modified
            || directories && Some(self.observe_modified(&state, true)?) != directory_modified
            || permissions && Some(self.observe_modes(&state)?) != unix_modes
        {
            return Err(Error::Conflict);
        }
        // Keep V2 approval bytes unchanged.
        let approval = if let Some(modes) = &unix_modes {
            digest(&serde_json::to_vec(&(
                "rust-ai-workspace-metadata-checkpoint-v4",
                &state.structure_sha256,
                &modified,
                &directory_modified,
                modes,
            ))?)
        } else if let Some(dirs) = &directory_modified {
            digest(&serde_json::to_vec(&(
                "rust-ai-workspace-metadata-checkpoint-v3",
                &state.structure_sha256,
                &modified,
                dirs,
            ))?)
        } else {
            digest(&serde_json::to_vec(&(
                "rust-ai-workspace-metadata-checkpoint-v2",
                &state.structure_sha256,
                &modified,
            ))?)
        };
        Ok(MetadataCheckpointReview {
            structure_sha256: state.structure_sha256,
            modified,
            directory_modified,
            unix_modes,
            approval,
        })
    }

    /// Capture V2/V3/V4 only after an exact review of selected metadata.
    /// Any ordinary drift invalidates the review before publication.
    pub fn create_metadata_checkpoint(
        &self,
        review: &MetadataCheckpointReview,
        confirmed: bool,
        store: &mut impl CheckpointStore,
    ) -> Result<CheckpointManifest> {
        if !confirmed
            || self.review_modified(
                review.directory_modified.is_some(),
                review.unix_modes.is_some(),
            )? != *review
        {
            return Err(Error::Conflict);
        }
        self.capture_checkpoint(&review.structure_sha256, Some(review), true, store)
    }

    fn capture_checkpoint(
        &self,
        expected: &str,
        metadata: Option<&MetadataCheckpointReview>,
        confirmed: bool,
        store: &mut impl CheckpointStore,
    ) -> Result<CheckpointManifest> {
        if !confirmed || !valid_hash(expected) {
            return Err(Error::Conflict);
        }
        let state = self.structure()?;
        if state.structure_sha256 != expected {
            return Err(Error::Conflict);
        }
        let modified = metadata.map(|r| &r.modified);
        let directory_modified = metadata.and_then(|r| r.directory_modified.as_ref());
        let unix_modes = metadata.and_then(|r| r.unix_modes.as_ref());
        let check_metadata = || -> Result<()> {
            for (directory, expected_modified) in [(false, modified), (true, directory_modified)] {
                if let Some(expected_modified) = expected_modified {
                    if &self.observe_modified(&state, directory)? != expected_modified {
                        return Err(Error::Conflict);
                    }
                }
            }
            if let Some(expected_modes) = unix_modes {
                if &self.observe_modes(&state)? != expected_modes {
                    return Err(Error::Conflict);
                }
            }
            Ok(())
        };
        check_metadata()?;
        // Validate the complete manifest and serialized size before the first
        // CAS write, not after potentially publishing attempt references.
        let hashes: BTreeSet<_> = state
            .entries
            .values()
            .filter_map(|entry| match entry {
                StructureEntry::File { sha256, .. } => Some(sha256.clone()),
                _ => None,
            })
            .collect();
        let manifest = CheckpointManifest {
            version: if unix_modes.is_some() {
                4
            } else if directory_modified.is_some() {
                3
            } else if modified.is_some() {
                2
            } else {
                1
            },
            source: state.clone(),
            objects: hashes.into_iter().collect(),
            modified: modified.cloned(),
            directory_modified: directory_modified.cloned(),
            unix_modes: unix_modes.cloned(),
        };
        let id = manifest.id()?;
        let bytes = serde_json::to_vec(&manifest)?;
        let mut objects = BTreeSet::new();
        for (path, entry) in &state.entries {
            if let StructureEntry::File { sha256, .. } = entry {
                let bytes = self.bytes(path)?;
                verify_object(entry, &bytes)?;
                if objects.insert(sha256.clone()) {
                    store.put_object(sha256, &bytes)?;
                }
            }
        }
        if self.structure()? != state {
            return Err(Error::Conflict);
        }
        check_metadata()?;
        if metadata.is_some() && self.structure()? != state {
            return Err(Error::Conflict);
        }
        if objects.iter().ne(manifest.objects.iter()) {
            return Err(Error::InvalidCheckpoint);
        }
        store.publish_manifest(&id, &bytes, &manifest.objects)?;
        Ok(manifest)
    }
}

pub(crate) fn load(store: &mut impl CheckpointStore, id: &str) -> Result<CheckpointManifest> {
    if !valid_hash(id) {
        return Err(Error::InvalidCheckpoint);
    }
    let bytes = store.get_manifest(id, MAX_MANIFEST)?;
    if bytes.len() > MAX_MANIFEST || digest(&bytes) != id {
        return Err(Error::InvalidCheckpoint);
    }
    let manifest: CheckpointManifest = serde_json::from_slice(&bytes)?;
    if manifest.id()? != id {
        return Err(Error::InvalidCheckpoint);
    }
    Ok(manifest)
}

/// Metadata-only inspection. A successful result does not verify payloads.
pub fn inspect_checkpoint(
    store: &mut impl CheckpointStore,
    id: &str,
) -> Result<CheckpointManifest> {
    load(store, id)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CheckpointAudit {
    pub checkpoint: String,
    pub entries: usize,
    pub files: usize,
    pub directories: usize,
    pub unique_objects: usize,
    pub logical_bytes: u64,
    pub unique_bytes: u64,
    pub excluded: usize,
    pub modified_files: usize,
    pub modified_directories: usize,
    pub unix_mode_entries: usize,
}

fn audit_summary(id: &str, manifest: &CheckpointManifest) -> Result<CheckpointAudit> {
    let objects = manifest.object_entries()?;
    let mut files = 0usize;
    let mut logical_bytes = 0u64;
    let mut unique_bytes = 0u64;
    for entry in manifest.source.entries.values() {
        if let StructureEntry::File { bytes, .. } = entry {
            files += 1;
            logical_bytes = logical_bytes.checked_add(*bytes).ok_or(Error::Limit)?;
        }
    }
    for entry in objects.values() {
        if let StructureEntry::File { bytes, .. } = entry {
            unique_bytes = unique_bytes.checked_add(*bytes).ok_or(Error::Limit)?;
        }
    }
    Ok(CheckpointAudit {
        checkpoint: id.to_owned(),
        entries: manifest.source.entries.len(),
        files,
        directories: manifest.source.entries.len() - files,
        unique_objects: objects.len(),
        logical_bytes,
        unique_bytes,
        excluded: excluded(&manifest.source)?,
        modified_files: manifest.modified.as_ref().map_or(0, BTreeMap::len),
        modified_directories: manifest
            .directory_modified
            .as_ref()
            .map_or(0, BTreeMap::len),
        unix_mode_entries: manifest.unix_modes.as_ref().map_or(0, BTreeMap::len),
    })
}

/// Read each unique payload once, with its exact size limit and hash/type
/// check. No restore, retention mutation, or automatic object deletion.
/// This is an observation of the authorized backend, not a durability proof.
pub fn audit_checkpoint(store: &mut impl CheckpointStore, id: &str) -> Result<CheckpointAudit> {
    let manifest = load(store, id)?;
    for (hash, entry) in manifest.object_entries()? {
        let StructureEntry::File { bytes, .. } = entry else {
            return Err(Error::InvalidCheckpoint);
        };
        let content = store.get_object(&hash, *bytes as usize)?;
        verify_object(entry, &content)?;
    }
    Ok(audit_summary(id, &manifest)?)
}

/// Compare two manifests of the same original workspace. Only metadata
/// is inspected; use audit_checkpoint separately for payload integrity.
pub fn compare_checkpoints(
    store: &mut impl CheckpointStore,
    before: &str,
    after: &str,
) -> Result<super::StructureDelta> {
    let before = load(store, before)?;
    let after = load(store, after)?;
    super::compare_structures(&before.source, &after.source)
}

impl Workspace {
    /// Compare a stored checkpoint to the current eligible on-disk tree.
    /// Source root identity must match. No payload reads or writes.
    pub fn changes_since_checkpoint(
        &self,
        store: &mut impl CheckpointStore,
        checkpoint: &str,
    ) -> Result<super::StructureDelta> {
        let manifest = load(store, checkpoint)?;
        super::compare_structures(&manifest.source, &self.structure()?)
    }
}

/// Metadata comparison is independent of content hashes. Missing coverage
/// is explicit (None), not an empty list that could imply identical times.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TimestampChange {
    pub path: String,
    pub before: Option<FileModified>,
    pub after: Option<FileModified>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnixModeChange {
    pub path: String,
    pub before: Option<u32>,
    pub after: Option<u32>,
}

fn mode_changes(
    before: Option<&BTreeMap<String, u32>>,
    after: Option<&BTreeMap<String, u32>>,
) -> Option<Vec<UnixModeChange>> {
    let (before, after) = (before?, after?);
    let paths: BTreeSet<_> = before.keys().chain(after.keys()).collect();
    Some(
        paths
            .into_iter()
            .filter_map(|path| {
                let a = before.get(path).copied();
                let b = after.get(path).copied();
                (a != b).then(|| UnixModeChange {
                    path: path.clone(),
                    before: a,
                    after: b,
                })
            })
            .collect(),
    )
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CheckpointMetadataDelta {
    pub structure: super::StructureDelta,
    pub files: Option<Vec<TimestampChange>>,
    pub directories: Option<Vec<TimestampChange>>,
    pub unix_modes: Option<Vec<UnixModeChange>>,
}

fn timestamp_changes(
    before: Option<&BTreeMap<String, FileModified>>,
    after: Option<&BTreeMap<String, FileModified>>,
) -> Option<Vec<TimestampChange>> {
    let (before, after) = (before?, after?);
    let paths: BTreeSet<_> = before.keys().chain(after.keys()).collect();
    Some(
        paths
            .into_iter()
            .filter_map(|path| {
                let a = before.get(path).copied();
                let b = after.get(path).copied();
                (a != b).then(|| TimestampChange {
                    path: path.clone(),
                    before: a,
                    after: b,
                })
            })
            .collect(),
    )
}

/// Compare already-validated manifests (also useful with separately opened
/// CAS handles). Same original root required. No payload reads.
pub fn compare_checkpoint_manifests(
    before: &CheckpointManifest,
    after: &CheckpointManifest,
) -> Result<CheckpointMetadataDelta> {
    before.id()?;
    after.id()?;
    Ok(CheckpointMetadataDelta {
        structure: super::compare_structures(&before.source, &after.source)?,
        files: timestamp_changes(before.modified.as_ref(), after.modified.as_ref()),
        directories: timestamp_changes(
            before.directory_modified.as_ref(),
            after.directory_modified.as_ref(),
        ),
        unix_modes: mode_changes(before.unix_modes.as_ref(), after.unix_modes.as_ref()),
    })
}

pub fn compare_checkpoint_metadata(
    store: &mut impl CheckpointStore,
    before: &str,
    after: &str,
) -> Result<CheckpointMetadataDelta> {
    let before = load(store, before)?;
    let after = load(store, after)?;
    compare_checkpoint_manifests(&before, &after)
}

impl Workspace {
    /// Compare only metadata captured by the selected checkpoint, without
    /// reading payloads or changing the workspace. V1 observes content only.
    pub fn metadata_changes_since_checkpoint(
        &self,
        store: &mut impl CheckpointStore,
        id: &str,
    ) -> Result<CheckpointMetadataDelta> {
        let before = load(store, id)?;
        let state = self.structure()?;
        let structure = super::compare_structures(&before.source, &state)?;
        let files = if before.modified.is_some() {
            Some(self.observe_modified(&state, false)?)
        } else {
            None
        };
        let directories = if before.directory_modified.is_some() {
            Some(self.observe_modified(&state, true)?)
        } else {
            None
        };
        let modes = if before.unix_modes.is_some() {
            Some(self.observe_modes(&state)?)
        } else {
            None
        };
        if self.structure()? != state
            || files.is_some() && Some(self.observe_modified(&state, false)?) != files
            || directories.is_some() && Some(self.observe_modified(&state, true)?) != directories
            || modes.is_some() && Some(self.observe_modes(&state)?) != modes
        {
            return Err(Error::Conflict);
        }
        Ok(CheckpointMetadataDelta {
            structure,
            files: timestamp_changes(before.modified.as_ref(), files.as_ref()),
            directories: timestamp_changes(
                before.directory_modified.as_ref(),
                directories.as_ref(),
            ),
            unix_modes: mode_changes(before.unix_modes.as_ref(), modes.as_ref()),
        })
    }
}

/// Exact audit of a materialized eligible tree. Unlike workspace scanning,
/// excluded extras are not silently ignored: any unlisted entry fails.
/// Compare actual directory children, not paths supplied by the backend
/// without parent checks. All expected parents precede their descendants.
pub(crate) fn verify_materialized(root: &Path, manifest: &CheckpointManifest) -> Result<()> {
    let root = private_dir(root)?;
    let mut children = BTreeMap::<&str, BTreeSet<&str>>::new();
    for logical in manifest.source.entries.keys() {
        let (parent, name) = logical.rsplit_once('/').unwrap_or(("", logical));
        children.entry(parent).or_default().insert(name);
    }
    let verify_directory = |directory: &Path, logical: &str| -> Result<()> {
        let meta = fs::symlink_metadata(directory)?;
        plain(&meta)?;
        if !meta.is_dir() {
            return Err(Error::Conflict);
        }
        let expected = children.get(logical);
        let mut count = 0usize;
        for child in fs::read_dir(directory)? {
            let name = child?.file_name();
            let name = name.to_str().ok_or(Error::UnsafePath)?;
            if !expected.is_some_and(|names| names.contains(name)) {
                return Err(Error::Conflict);
            }
            count += 1;
        }
        if count != expected.map_or(0, BTreeSet::len) {
            return Err(Error::Conflict);
        }
        Ok(())
    };
    verify_directory(&root, "")?;
    for (logical, entry) in &manifest.source.entries {
        let path = root.join(logical);
        if let Some(modes) = &manifest.unix_modes {
            let expected = modes.get(logical).ok_or(Error::InvalidCheckpoint)?;
            if unix_mode(&path, matches!(entry, StructureEntry::Directory { .. }))? != *expected {
                return Err(Error::Conflict);
            }
        }
        match entry {
            StructureEntry::Directory { .. } => {
                verify_directory(&path, logical)?;
                if let Some(modified) = &manifest.directory_modified {
                    let expected = modified.get(logical).ok_or(Error::InvalidCheckpoint)?;
                    if FileModified::from_path(&path, true)? != *expected {
                        return Err(Error::Conflict);
                    }
                }
            }
            StructureEntry::File { .. } => {
                let content = read_bounded(&path, MAX_FILE)?;
                verify_object(entry, &content)?;
                if let Some(modified) = &manifest.modified {
                    let expected = modified.get(logical).ok_or(Error::InvalidCheckpoint)?;
                    if FileModified::from_path(&path, false)? != *expected {
                        return Err(Error::Conflict);
                    }
                }
            }
        }
    }
    Ok(())
}

/// Verify an already restored tree against its original checkpoint
/// manifest. No object reads and no modification of the destination.
/// V2 verifies regular-file modification times; V3 also verifies eligible
/// directories. Root, other metadata and excluded entries are not reconstructed.
pub fn audit_restored_checkpoint(
    store: &mut impl CheckpointStore,
    id: &str,
    path: &Path,
) -> Result<CheckpointAudit> {
    let manifest = load(store, id)?;
    verify_materialized(path, &manifest)?;
    audit_summary(id, &manifest)
}

pub(crate) fn destination(path: &Path) -> Result<PathBuf> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or(Error::UnsafePath)?;
    if segments(name)?.len() != 1 {
        return Err(Error::UnsafePath);
    }
    let parent = private_dir(path.parent().ok_or(Error::UnsafePath)?)?;
    let result = parent.join(name);
    if result != path {
        return Err(Error::UnsafePath);
    }
    match fs::symlink_metadata(&result) {
        Ok(_) => Err(Error::Conflict),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(result),
        Err(e) => Err(e.into()),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoreReview {
    pub checkpoint: String,
    pub destination: PathBuf,
    pub entries: usize,
    pub excluded: usize,
    pub modified_files: usize,
    pub modified_directories: usize,
    pub unix_mode_entries: usize,
    pub approval: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RestoreReceipt {
    pub checkpoint: String,
    pub destination: PathBuf,
    pub entries: usize,
    pub bytes: u64,
    pub excluded: usize,
    pub modified_files: usize,
    pub modified_directories: usize,
    pub unix_mode_entries: usize,
}

fn excluded(source: &Structure) -> Result<usize> {
    let mut total = source.root_excluded;
    for entry in source.entries.values() {
        if let StructureEntry::Directory { excluded } = entry {
            total = total.checked_add(*excluded).ok_or(Error::Limit)?;
        }
    }
    Ok(total)
}

/// Review only; verifies the manifest, not all payloads. The caller must
/// explicitly select a private destination outside every live workspace.
pub fn review_restore(
    store: &mut impl CheckpointStore,
    checkpoint: &str,
    path: &Path,
) -> Result<RestoreReview> {
    let manifest = load(store, checkpoint)?;
    if manifest.unix_modes.is_some() && !cfg!(unix) {
        return Err(Error::Unsupported);
    }
    let destination = destination(path)?;
    restore_review_for(&manifest, checkpoint, &destination)
}

pub(crate) fn restore_review_for(
    manifest: &CheckpointManifest,
    checkpoint: &str,
    destination: &Path,
) -> Result<RestoreReview> {
    if manifest.id()? != checkpoint || manifest.unix_modes.is_some() && !cfg!(unix) {
        return Err(Error::Unsupported);
    }
    let count = excluded(&manifest.source)?;
    let approval = digest(&serde_json::to_vec(&(
        "rust-ai-workspace-restore-v1",
        checkpoint,
        &destination,
        count,
    ))?);
    Ok(RestoreReview {
        checkpoint: checkpoint.to_owned(),
        destination: destination.to_owned(),
        entries: manifest.source.entries.len(),
        excluded: count,
        modified_files: manifest.modified.as_ref().map_or(0, BTreeMap::len),
        modified_directories: manifest
            .directory_modified
            .as_ref()
            .map_or(0, BTreeMap::len),
        unix_mode_entries: manifest.unix_modes.as_ref().map_or(0, BTreeMap::len),
        approval,
    })
}

/// Apply directory mtime only after materializing all children. On Windows,
/// use the documented directory handle flag and write-attributes access;
/// no ACL or ownership changes. Directory fsync remains unsupported there.
fn set_directory_modified(path: &Path, timestamp: FileModified) -> Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    plain(&metadata)?;
    if !metadata.is_dir() {
        return Err(Error::Conflict);
    }
    #[cfg(unix)]
    let file = fs::File::open(path)?;
    #[cfg(windows)]
    let file = {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x02000000;
        fs::OpenOptions::new()
            .access_mode(FILE_WRITE_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)?
    };
    #[cfg(any(unix, windows))]
    {
        file.set_modified(timestamp.to_time()?)?;
        #[cfg(unix)]
        file.sync_all()?;
        Ok(())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = timestamp;
        Err(Error::Unsupported)
    }
}

/// Reconstruct in a temporary directory on the destination volume. Every
/// payload is verified before it is written; publish only after all writes
/// succeed. No overwriting existing files, no source modification.
/// Trusted, quiescent parent only: portable rename is not atomic no-clobber
/// against an external writer racing the final check. V2 restores regular-file
/// modification times; V3 additionally restores eligible directory times.
/// V4 restores reviewed ordinary Unix modes only. No owner or ACL changes.
pub fn restore_checkpoint(
    store: &mut impl CheckpointStore,
    review: &RestoreReview,
    confirmed: bool,
) -> Result<RestoreReceipt> {
    if !confirmed || review_restore(store, &review.checkpoint, &review.destination)? != *review {
        return Err(Error::Conflict);
    }
    let manifest = load(store, &review.checkpoint)?;
    let parent = review.destination.parent().ok_or(Error::UnsafePath)?;
    let stage = tempfile::Builder::new()
        .prefix(".workspace-restore-")
        .tempdir_in(parent)?;
    let total = materialize_checkpoint(store, &manifest, stage.path())?;
    destination(&review.destination)?;
    fs::rename(stage.path(), &review.destination)?;
    // The old staging name no longer exists; TempDir cleanup is harmless.
    // If syncing parent fails, destination may already be published.
    sync_directory(parent)?;
    Ok(restore_receipt(review, total))
}

pub(crate) fn restore_receipt(review: &RestoreReview, total: u64) -> RestoreReceipt {
    RestoreReceipt {
        checkpoint: review.checkpoint.clone(),
        destination: review.destination.clone(),
        entries: review.entries,
        bytes: total,
        excluded: review.excluded,
        modified_files: review.modified_files,
        modified_directories: review.modified_directories,
        unix_mode_entries: review.unix_mode_entries,
    }
}

/// Caller owns the private, empty staging directory. Never publish here.
pub(crate) fn materialize_checkpoint(
    store: &mut impl CheckpointStore,
    manifest: &CheckpointManifest,
    stage: &Path,
) -> Result<u64> {
    manifest.id()?;
    if private_dir(stage)? != stage || fs::read_dir(stage)?.next().is_some() {
        return Err(Error::Conflict);
    }
    let mut total = 0_u64;
    // BTreeMap order places a parent before its descendants.
    for (logical, entry) in &manifest.source.entries {
        let path = stage.join(logical);
        match entry {
            StructureEntry::Directory { .. } => fs::create_dir(&path)?,
            StructureEntry::File { sha256, bytes, .. } => {
                let content = store.get_object(sha256, *bytes as usize)?;
                verify_object(entry, &content)?;
                let mut file = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&path)?;
                file.write_all(&content)?;
                if let Some(modified) = &manifest.modified {
                    let timestamp = modified.get(logical).ok_or(Error::InvalidCheckpoint)?;
                    file.set_modified(timestamp.to_time()?)?;
                }
                if let Some(modes) = &manifest.unix_modes {
                    apply_unix_mode(
                        &file,
                        *modes.get(logical).ok_or(Error::InvalidCheckpoint)?,
                        false,
                    )?;
                }
                file.sync_all()?;
                total = total.checked_add(*bytes).ok_or(Error::Limit)?;
            }
        }
    }
    // Sync children before parents. No original data is removed on failure.
    for (logical, entry) in manifest.source.entries.iter().rev() {
        if matches!(entry, StructureEntry::Directory { .. }) {
            let path = stage.join(logical);
            if let Some(modified) = &manifest.directory_modified {
                let timestamp = modified.get(logical).ok_or(Error::InvalidCheckpoint)?;
                set_directory_modified(&path, *timestamp)?;
            }
            if let Some(modes) = &manifest.unix_modes {
                let file = fs::File::open(&path)?;
                apply_unix_mode(
                    &file,
                    *modes.get(logical).ok_or(Error::InvalidCheckpoint)?,
                    true,
                )?;
                file.sync_all()?;
            }
            sync_directory(&path)?;
        }
    }
    sync_directory(stage)?;
    // Verify actual staging topology and bytes before publication.
    verify_materialized(stage, manifest)?;
    Ok(total)
}
