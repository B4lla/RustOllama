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

/// Portable modification timestamp of an eligible regular file.
/// Provisional scope: nonnegative Unix epoch; reject unsupported precision
/// or platform range rather than silently rounding or guessing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileModified {
    pub seconds: u64,
    pub nanos: u32,
}

impl FileModified {
    fn from_path(path: &Path) -> Result<Self> {
        let metadata = fs::symlink_metadata(path)?;
        plain(&metadata)?;
        if !metadata.is_file() {
            return Err(Error::Conflict);
        }
        let elapsed = metadata.modified()?.duration_since(UNIX_EPOCH)
            .map_err(|_| Error::Unsupported)?;
        Ok(Self { seconds: elapsed.as_secs(), nanos: elapsed.subsec_nanos() })
    }

    fn to_time(self) -> Result<SystemTime> {
        if self.nanos >= 1_000_000_000 {
            return Err(Error::InvalidCheckpoint);
        }
        UNIX_EPOCH.checked_add(Duration::new(self.seconds, self.nanos))
            .ok_or(Error::InvalidCheckpoint)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MetadataCheckpointReview {
    pub structure_sha256: String,
    pub modified: BTreeMap<String, FileModified>,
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
        match (self.version, &self.modified) {
            (1, None) => {}
            (2, Some(modified)) => {
                let paths = self.source.entries.iter().filter_map(|(path, entry)| {
                    matches!(entry, StructureEntry::File { .. }).then_some(path)
                });
                if modified.keys().ne(paths) {
                    return Err(Error::InvalidCheckpoint);
                }
                for value in modified.values() {
                    value.to_time()?;
                }
            }
            _ => return Err(Error::InvalidCheckpoint),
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

    fn observe_file_modified(&self, state: &Structure) -> Result<BTreeMap<String, FileModified>> {
        let mut modified = BTreeMap::new();
        for (path, entry) in &state.entries {
            if matches!(entry, StructureEntry::File { .. }) {
                let value = FileModified::from_path(&self.resolve(path)?)?;
                value.to_time()?;
                modified.insert(path.clone(), value);
            }
        }
        Ok(modified)
    }

    /// Opt-in metadata review: no writes to the store or source.
    /// No timestamps of excluded entries, directories or root are captured.
    pub fn review_metadata_checkpoint(&self) -> Result<MetadataCheckpointReview> {
        let state = self.structure()?;
        let modified = self.observe_file_modified(&state)?;
        if self.structure()? != state || self.observe_file_modified(&state)? != modified {
            return Err(Error::Conflict);
        }
        let approval = digest(&serde_json::to_vec(&(
            "rust-ai-workspace-metadata-checkpoint-v2",
            &state.structure_sha256,
            &modified,
        ))?);
        Ok(MetadataCheckpointReview { structure_sha256: state.structure_sha256, modified, approval })
    }

    /// Capture V2 only after an exact review including per-file timestamps.
    /// Any ordinary drift invalidates the review before publication.
    pub fn create_metadata_checkpoint(
        &self,
        review: &MetadataCheckpointReview,
        confirmed: bool,
        store: &mut impl CheckpointStore,
    ) -> Result<CheckpointManifest> {
        if !confirmed || self.review_metadata_checkpoint()? != *review {
            return Err(Error::Conflict);
        }
        self.capture_checkpoint(&review.structure_sha256, Some(&review.modified), true, store)
    }

    fn capture_checkpoint(
        &self,
        expected: &str,
        modified: Option<&BTreeMap<String, FileModified>>,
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
        if let Some(expected_modified) = modified {
            if &self.observe_file_modified(&state)? != expected_modified {
                return Err(Error::Conflict);
            }
        }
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
        if let Some(expected_modified) = modified {
            if &self.observe_file_modified(&state)? != expected_modified || self.structure()? != state {
                return Err(Error::Conflict);
            }
        }
        let manifest = CheckpointManifest {
            version: if modified.is_some() { 2 } else { 1 },
            source: state,
            objects: objects.into_iter().collect(),
            modified: modified.cloned(),
        };
        let id = manifest.id()?;
        let bytes = serde_json::to_vec(&manifest)?;
        store.publish_manifest(&id, &bytes, &manifest.objects)?;
        Ok(manifest)
    }
}

fn load(store: &mut impl CheckpointStore, id: &str) -> Result<CheckpointManifest> {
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
    })
}

/// Read each unique payload once, with its exact size limit and hash/type
/// check. No restore, retention mutation, or automatic object deletion.
/// This is an observation of the authorized backend, not a durability proof.
pub fn audit_checkpoint(
    store: &mut impl CheckpointStore,
    id: &str,
) -> Result<CheckpointAudit> {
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

/// Exact audit of a materialized eligible tree. Unlike workspace scanning,
/// excluded extras are not silently ignored: any unlisted entry fails.
/// Compare actual directory children, not paths supplied by the backend
/// without parent checks. All expected parents precede their descendants.
fn verify_materialized(root: &Path, manifest: &CheckpointManifest) -> Result<()> {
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
        match entry {
            StructureEntry::Directory { .. } => verify_directory(&path, logical)?,
            StructureEntry::File { .. } => {
                let content = read_bounded(&path, MAX_FILE)?;
                verify_object(entry, &content)?;
                if let Some(modified) = &manifest.modified {
                    let expected = modified.get(logical).ok_or(Error::InvalidCheckpoint)?;
                    if FileModified::from_path(&path)? != *expected {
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
/// V2 also verifies regular-file modification times; other metadata and
/// excluded entries are not reconstructed.
pub fn audit_restored_checkpoint(
    store: &mut impl CheckpointStore,
    id: &str,
    path: &Path,
) -> Result<CheckpointAudit> {
    let manifest = load(store, id)?;
    verify_materialized(path, &manifest)?;
    audit_summary(id, &manifest)
}

fn destination(path: &Path) -> Result<PathBuf> {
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RestoreReview {
    pub checkpoint: String,
    pub destination: PathBuf,
    pub entries: usize,
    pub excluded: usize,
    pub modified_files: usize,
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
    let destination = destination(path)?;
    let count = excluded(&manifest.source)?;
    let approval = digest(&serde_json::to_vec(&(
        "rust-ai-workspace-restore-v1",
        checkpoint,
        &destination,
        count,
    ))?);
    Ok(RestoreReview {
        checkpoint: checkpoint.to_owned(),
        destination,
        entries: manifest.source.entries.len(),
        excluded: count,
        modified_files: manifest.modified.as_ref().map_or(0, BTreeMap::len),
        approval,
    })
}

/// Reconstruct in a temporary directory on the destination volume. Every
/// payload is verified before it is written; publish only after all writes
/// succeed. No overwriting existing files, no source modification.
/// Trusted, quiescent parent only: portable rename is not atomic no-clobber
/// against an external writer racing the final check. V2 restores regular-file
/// modification times only; no permission, ownership or ACL changes.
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
    let mut total = 0_u64;
    // BTreeMap order places a parent before its descendants.
    for (logical, entry) in &manifest.source.entries {
        let path = stage.path().join(logical);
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
                file.sync_all()?;
                total = total.checked_add(*bytes).ok_or(Error::Limit)?;
            }
        }
    }
    // Sync children before parents. No original data is removed on failure.
    for (logical, entry) in manifest.source.entries.iter().rev() {
        if matches!(entry, StructureEntry::Directory { .. }) {
            sync_directory(&stage.path().join(logical))?;
        }
    }
    sync_directory(stage.path())?;
    // Verify actual staging topology and bytes before publication, not
    // merely the bytes returned by the backend before each write.
    verify_materialized(stage.path(), &manifest)?;
    destination(&review.destination)?;
    fs::rename(stage.path(), &review.destination)?;
    // The old staging name no longer exists; TempDir cleanup is harmless.
    // If syncing parent fails, destination may already be published.
    sync_directory(parent)?;
    Ok(RestoreReceipt {
        checkpoint: review.checkpoint.clone(),
        destination: review.destination.clone(),
        entries: review.entries,
        bytes: total,
        excluded: review.excluded,
        modified_files: review.modified_files,
    })
}
