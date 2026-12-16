//! Offline F04 lab for an explicitly trusted, quiescent private directory.
//! Path checks are not a sandbox and do not close concurrent rename/symlink races.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fmt,
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
};

mod binding;
mod patch;
mod revision;
mod session;
mod structure;
pub mod sync;
mod tree;
mod watch;
pub use binding::{
    BindingReview, CloneAuthority, CloneRecoveryReview, CloneRequest, CloneReview, FolderBinding,
    FolderBindings, FolderOrigin, GitHead, GitRoot, ManagedRestoreReview, RemoteCloner,
    RestoreRecoveryAuthority, RestoreRecoveryReview, RestoreRecoveryState, WorktreeCreateRequest,
    WorktreeCreateReview, WorktreeCreator, WorktreeRecoveryAuthority, WorktreeRecoveryReview,
    WorktreeRecoveryState, inspect_git_root, inspect_git_worktree,
};
pub use watch::{WatchSignal, WatchWake};
mod checkpoint;
mod diff;
mod lsp;
mod lsp_transport;
mod syntax;
pub use checkpoint::{
    CheckpointAudit, CheckpointManifest, CheckpointMetadataDelta, CheckpointStore, FileModified,
    MetadataCheckpointReview, RestoreReceipt, RestoreReview, TimestampChange, UnixModeChange,
    audit_checkpoint, audit_restored_checkpoint, compare_checkpoint_manifests,
    compare_checkpoint_metadata, compare_checkpoints, inspect_checkpoint, restore_checkpoint,
    review_restore,
};
pub use diff::{BufferSide, DiffHunk, DiffInput, TextDiff, TextVersion, diff_text};
pub use lsp::{
    LspClient, LspPosition, LspReply, LspState, byte_to_position, position_to_byte, read_lsp_frame,
    write_lsp_frame,
};
pub use lsp_transport::{ChildLspTransport, EditorLsp, LspTransport};
pub use patch::{Hunk, MergeInput, MergeOutcome, Patch, PatchReview, RangeEdit, merge_preview};
pub use revision::RevisionPatchReview;
pub use session::{
    BufferObservation, BufferStatus, BufferView, ProjectKind, ProjectPoll, ProjectSession,
    ProjectSessions, ProjectView, Resolution, ScheduledPoll,
};
pub use structure::{
    QuarantineReview, QuarantineState, Structure, StructureChange, StructureDelta, StructureEntry,
    StructureOp, StructureResult, StructureReview, TreeItem, compare_structures,
};
pub use syntax::{Highlight, HighlightSpan, Language, TokenKind, highlight, language_for_path};
pub use tree::{
    Change, ChangeKind, FileKind, MAX_TREE_BYTES, Manifest, ManifestDiff, ManifestFile, RenameHint,
    TreeHit, TreeSearch, compare_manifests,
};

// Provisional laboratory bounds, not product defaults or measured budgets.
pub const MAX_FILE: usize = 1024 * 1024;
pub const MAX_ENTRIES: usize = 4096;
const MAX_PATH: usize = 1024;
const MAX_CHECKPOINT: usize = 8 * MAX_FILE;

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Json(serde_json::Error),
    UnsafePath,
    Excluded,
    Unsupported,
    Limit,
    Conflict,
    Busy,
    InvalidCheckpoint,
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "I/O: {e}"),
            Self::Json(_) => f.write_str("invalid JSON"),
            Self::UnsafePath => f.write_str("unsafe path"),
            Self::Excluded => f.write_str("excluded path"),
            Self::Unsupported => f.write_str("unsupported file or operation"),
            Self::Limit => f.write_str("laboratory limit exceeded"),
            Self::Conflict => f.write_str("content changed; no overwrite authorized"),
            Self::Busy => f.write_str("workspace probe already locked"),
            Self::InvalidCheckpoint => f.write_str("invalid checkpoint"),
        }
    }
}
impl std::error::Error for Error {}
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Self::Json(e)
    }
}
pub type Result<T> = std::result::Result<T, Error>;

pub fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn valid_hash(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Portable logical paths, using slash only. Fail closed on ambiguous Windows names.
fn segments(path: &str) -> Result<Vec<&str>> {
    if path.is_empty() || path.len() > MAX_PATH {
        return Err(Error::UnsafePath);
    }
    let mut result = Vec::new();
    for name in path.split('/') {
        if name.is_empty()
            || name == "."
            || name == ".."
            || name.ends_with(['.', ' '])
            || name.chars().any(|c| {
                c.is_control() || matches!(c, '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
            })
        {
            return Err(Error::UnsafePath);
        }
        let lower = name.to_ascii_lowercase();
        let stem = lower
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_end_matches(' ');
        if matches!(stem, "con" | "prn" | "aux" | "nul" | "conin$" | "conout$")
            || ((stem.starts_with("com") || stem.starts_with("lpt"))
                && matches!(
                    &stem[3..],
                    "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                ))
        {
            return Err(Error::UnsafePath);
        }
        if lower.starts_with('.')
            || matches!(
                lower.as_str(),
                "node_modules"
                    | "target"
                    | "build"
                    | "dist"
                    | "venv"
                    | "__pycache__"
                    | "credentials"
                    | "secrets"
            )
            || [".pem", ".key", ".pfx", ".p12", ".kdbx"]
                .iter()
                .any(|suffix| lower.ends_with(suffix))
        {
            return Err(Error::Excluded);
        }
        result.push(name);
    }
    Ok(result)
}
fn plain(meta: &Metadata) -> Result<()> {
    if meta.file_type().is_symlink() {
        return Err(Error::UnsafePath);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(Error::UnsafePath);
        }
    }
    if !meta.is_dir() && !meta.is_file() {
        return Err(Error::Unsupported);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.is_file() && meta.nlink() != 1 {
            return Err(Error::UnsafePath);
        }
    }
    Ok(())
}
fn private_dir(path: &Path) -> Result<PathBuf> {
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return Err(Error::UnsafePath);
    }
    // Check existing ancestors before canonicalization (including junctions on Windows).
    for ancestor in path.ancestors().filter(|p| !p.as_os_str().is_empty()) {
        let meta = fs::symlink_metadata(ancestor)?;
        plain(&meta)?;
        if !meta.is_dir() {
            return Err(Error::UnsafePath);
        }
    }
    let canonical = fs::canonicalize(path)?;
    if canonical.to_str().is_none() || canonical.parent().is_none() {
        return Err(Error::UnsafePath);
    }
    Ok(canonical)
}
fn read_bounded(path: &Path, max: usize) -> Result<Vec<u8>> {
    let meta = fs::symlink_metadata(path)?;
    plain(&meta)?;
    if !meta.is_file() {
        return Err(Error::Unsupported);
    }
    if meta.len() > max as u64 {
        return Err(Error::Limit);
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(max as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > max {
        return Err(Error::Limit);
    }
    Ok(bytes)
}
fn as_text(bytes: &[u8]) -> Result<&str> {
    if bytes.contains(&0) {
        return Err(Error::Unsupported);
    }
    std::str::from_utf8(bytes).map_err(|_| Error::Unsupported)
}

#[derive(Debug, Serialize)]
pub struct Entry {
    pub name: String,
    pub directory: bool,
    pub bytes: Option<u64>,
}
#[derive(Debug, Serialize)]
pub struct Listing {
    pub entries: Vec<Entry>,
    pub skipped: usize,
}
#[derive(Debug, Serialize)]
pub struct FileView {
    pub sha256: String,
    pub total_bytes: usize,
    pub offset: usize,
    pub text: String,
}
#[derive(Debug, Serialize)]
pub struct Match {
    pub line: usize,
    pub byte_offset: usize,
}
#[derive(Debug, Serialize)]
pub struct Search {
    pub sha256: String,
    pub matches: Vec<Match>,
    pub truncated: bool,
}
#[derive(Debug, Serialize)]
pub struct EditResult {
    pub before: String,
    pub after: String,
    pub checkpoint: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Checkpoint {
    version: u32,
    root: PathBuf,
    path: String,
    before: String,
    after: String,
    original: String,
}

pub struct Workspace {
    root: PathBuf,
    control: PathBuf,
    _lock: File,
}
impl Workspace {
    /// Both directories must already exist and be trusted/private. Control stays outside source.
    pub fn open(root: &Path, control: &Path) -> Result<Self> {
        let root = private_dir(root)?;
        let control = private_dir(control)?;
        if root.starts_with(&control) || control.starts_with(&root) {
            return Err(Error::UnsafePath);
        }
        // Exclusive create on first run; never truncate. Cooperative only, not OS authorization.
        let path = control.join("workspace.lock");
        let lock = match OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                let meta = fs::symlink_metadata(&path)?;
                plain(&meta)?;
                if !meta.is_file() {
                    return Err(Error::UnsafePath);
                }
                OpenOptions::new().read(true).write(true).open(&path)?
            }
            Err(e) => return Err(e.into()),
        };
        fs2::FileExt::try_lock_exclusive(&lock).map_err(|e| {
            if e.raw_os_error() == fs2::lock_contended_error().raw_os_error() {
                Error::Busy
            } else {
                Error::Io(e)
            }
        })?;
        Ok(Self {
            root,
            control,
            _lock: lock,
        })
    }
    fn resolve(&self, logical: &str) -> Result<PathBuf> {
        let mut path = self.root.clone();
        for name in segments(logical)? {
            path.push(name);
            plain(&fs::symlink_metadata(&path)?)?;
        }
        let canonical = fs::canonicalize(&path)?;
        if !canonical.starts_with(&self.root) {
            return Err(Error::UnsafePath);
        }
        // Require spelling to agree with the canonical path; no alternate aliases.
        if canonical != path {
            return Err(Error::UnsafePath);
        }
        Ok(path)
    }
    pub fn list(&self, directory: Option<&str>) -> Result<Listing> {
        let path = match directory {
            Some(p) => self.resolve(p)?,
            None => self.root.clone(),
        };
        let mut entries = Vec::new();
        let mut skipped = 0;
        for (i, entry) in fs::read_dir(path)?.enumerate() {
            if i >= MAX_ENTRIES {
                return Err(Error::Limit);
            }
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                skipped += 1;
                continue;
            };
            let logical = match directory {
                Some(parent) => format!("{parent}/{name}"),
                None => name.to_owned(),
            };
            if segments(&logical).is_err() {
                skipped += 1;
                continue;
            }
            let meta = fs::symlink_metadata(entry.path())?;
            if plain(&meta).is_err() {
                skipped += 1;
                continue;
            }
            entries.push(Entry {
                name: name.to_owned(),
                directory: meta.is_dir(),
                bytes: meta.is_file().then_some(meta.len()),
            });
        }
        entries.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        Ok(Listing { entries, skipped })
    }
    fn bytes(&self, logical: &str) -> Result<Vec<u8>> {
        read_bounded(&self.resolve(logical)?, MAX_FILE)
    }
    pub fn read(&self, logical: &str, offset: usize, length: usize) -> Result<FileView> {
        let bytes = self.bytes(logical)?;
        let text = as_text(&bytes)?;
        let end = offset
            .checked_add(length)
            .ok_or(Error::Limit)?
            .min(bytes.len());
        let view = text.get(offset..end).ok_or(Error::Unsupported)?;
        Ok(FileView {
            sha256: digest(&bytes),
            total_bytes: bytes.len(),
            offset,
            text: view.to_owned(),
        })
    }
    pub fn search(&self, logical: &str, needle: &str, limit: usize) -> Result<Search> {
        if needle.is_empty()
            || needle.len() > MAX_PATH
            || needle.contains(['\n', '\r'])
            || limit == 0
            || limit > MAX_ENTRIES
        {
            return Err(Error::Limit);
        }
        let bytes = self.bytes(logical)?;
        let text = as_text(&bytes)?;
        let mut matches = Vec::new();
        let mut offset = 0;
        for (index, line) in text.split_inclusive('\n').enumerate() {
            for (relative, _) in line.match_indices(needle) {
                if matches.len() == limit {
                    return Ok(Search {
                        sha256: digest(&bytes),
                        matches,
                        truncated: true,
                    });
                }
                matches.push(Match {
                    line: index + 1,
                    byte_offset: offset + relative,
                });
            }
            offset += line.len();
        }
        Ok(Search {
            sha256: digest(&bytes),
            matches,
            truncated: false,
        })
    }
    /// Existing UTF-8 file only. Complete replacement, not a unified patch.
    /// A checkpoint is published before mutation; errors can leave an unused checkpoint.
    pub fn replace(&self, logical: &str, expected: &str, replacement: &[u8]) -> Result<EditResult> {
        if !valid_hash(expected) {
            return Err(Error::Conflict);
        }
        if replacement.len() > MAX_FILE {
            return Err(Error::Limit);
        }
        as_text(replacement)?;
        let path = self.resolve(logical)?;
        let old = read_bounded(&path, MAX_FILE)?;
        let original = as_text(&old)?;
        if digest(&old) != expected {
            return Err(Error::Conflict);
        }
        let after = digest(replacement);
        if after == expected {
            return Err(Error::Unsupported);
        }
        let checkpoint = Checkpoint {
            version: 1,
            root: self.root.clone(),
            path: logical.to_owned(),
            before: expected.to_owned(),
            after: after.clone(),
            original: original.to_owned(),
        };
        let serialized = serde_json::to_vec(&checkpoint)?;
        if serialized.len() > MAX_CHECKPOINT {
            return Err(Error::Limit);
        }
        let id = digest(&serialized);
        let cp_path = self.control.join(format!("{id}.json"));
        let mut temporary = tempfile::NamedTempFile::new_in(&self.control)?;
        temporary.write_all(&serialized)?;
        temporary.as_file().sync_all()?;
        match temporary.persist_noclobber(&cp_path) {
            Ok(_) => {}
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => {
                if read_bounded(&cp_path, MAX_CHECKPOINT)? != serialized {
                    return Err(Error::InvalidCheckpoint);
                }
            }
            Err(e) => return Err(e.error.into()),
        }
        sync_directory(&self.control)?;
        self.replace_checked(logical, expected, replacement)?;
        Ok(EditResult {
            before: expected.to_owned(),
            after,
            checkpoint: id,
        })
    }
    fn replace_checked(&self, logical: &str, expected: &str, bytes: &[u8]) -> Result<()> {
        let path = self.resolve(logical)?;
        let parent = path.parent().ok_or(Error::UnsafePath)?;
        let permissions = fs::metadata(&path)?.permissions();
        let mut stage = tempfile::NamedTempFile::new_in(parent)?;
        stage.write_all(bytes)?;
        stage.as_file().set_permissions(permissions)?;
        stage.as_file().sync_all()?;
        if self.resolve(logical)? != path || digest(&read_bounded(&path, MAX_FILE)?) != expected {
            return Err(Error::Conflict);
        }
        // The check and rename are not an atomic compare-and-swap against external writers.
        stage.persist(&path).map_err(|e| e.error)?;
        // A sync failure after rename can mean the write was applied. Re-read before retry.
        sync_directory(parent)?;
        Ok(())
    }
    pub fn rollback(&self, id: &str) -> Result<EditResult> {
        if !valid_hash(id) {
            return Err(Error::InvalidCheckpoint);
        }
        let bytes = read_bounded(&self.control.join(format!("{id}.json")), MAX_CHECKPOINT)?;
        if digest(&bytes) != id {
            return Err(Error::InvalidCheckpoint);
        }
        let cp: Checkpoint = serde_json::from_slice(&bytes)?;
        if cp.version != 1
            || cp.root != self.root
            || !valid_hash(&cp.before)
            || !valid_hash(&cp.after)
            || cp.before == cp.after
            || cp.original.len() > MAX_FILE
            || digest(cp.original.as_bytes()) != cp.before
        {
            return Err(Error::InvalidCheckpoint);
        }
        // A reverse checkpoint permits redo; never silently revert unrelated edits.
        self.replace(&cp.path, &cp.after, cp.original.as_bytes())
    }
}
fn sync_directory(path: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path; // Directory durability is not established on Windows.
    Ok(())
}
