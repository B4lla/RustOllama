//! Workspace checkpoint orchestration; storage and retention belong to F03.
//! Restore is a staged copy to a new path, never an in-place cutover.
use super::{
    Error, FileKind, MAX_FILE, Result, Structure, StructureEntry, Workspace, as_text, digest,
    private_dir, segments, sync_directory, valid_hash,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckpointManifest {
    pub version: u32,
    pub source: Structure,
    pub objects: Vec<String>,
}

impl CheckpointManifest {
    fn validate(&self) -> Result<()> {
        if self.version != 1 || !valid_hash(&self.source.root_sha256) {
            return Err(Error::InvalidCheckpoint);
        }
        let mut checked = self.source.clone();
        checked.refresh()?;
        if checked != self.source {
            return Err(Error::InvalidCheckpoint);
        }
        let objects: BTreeSet<_> = self
            .source
            .entries
            .values()
            .filter_map(|e| match e {
                StructureEntry::File { sha256, .. } => Some(sha256.clone()),
                StructureEntry::Directory { .. } => None,
            })
            .collect();
        if self.objects.iter().ne(objects.iter()) {
            return Err(Error::InvalidCheckpoint);
        }
        Ok(())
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
        if !confirmed || !valid_hash(expected) {
            return Err(Error::Conflict);
        }
        let state = self.structure()?;
        if state.structure_sha256 != expected {
            return Err(Error::Conflict);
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
        let manifest = CheckpointManifest {
            version: 1,
            source: state,
            objects: objects.into_iter().collect(),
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
    pub approval: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RestoreReceipt {
    pub checkpoint: String,
    pub destination: PathBuf,
    pub entries: usize,
    pub bytes: u64,
    pub excluded: usize,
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
        approval,
    })
}

/// Reconstruct in a temporary directory on the destination volume. Every
/// payload is verified before it is written; publish only after all writes
/// succeed. No overwriting existing files, no source modification.
/// Trusted, quiescent parent only: portable rename is not atomic no-clobber
/// against an external writer racing the final check. No metadata restoration.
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
    })
}
