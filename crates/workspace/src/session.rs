//! Local session adapter for F04/F04c. No independent persisted catalog:
//! project identity/authorization must eventually come from F01.
use super::{
    BufferSide, DiffInput, Structure, StructureDelta, StructureOp, StructureResult,
    StructureReview, TextDiff, TextVersion, compare_structures, diff_text,
};
use super::{
    EditResult, Error, Listing, MAX_FILE, Manifest, MergeInput, MergeOutcome, Patch, Result,
    RevisionPatchReview, TreeSearch, Workspace, as_text, digest, merge_preview, private_dir,
    segments,
};
use crate::watch::{WatchInbox, WatchSignal, WatchWake};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    fs, io,
    path::Path,
    time::{Duration, Instant},
};

const MAX_PROJECTS: usize = 4;
const MAX_BUFFERS: usize = 8;
const MAX_HISTORY: usize = 16;
const MAX_HISTORY_BYTES: usize = 2 * MAX_FILE;
const MAX_BUFFER_BYTES: usize = 8 * MAX_FILE;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectKind {
    Folder,
    /// Marker only, not a validated Git repository. No Git process is run.
    GitDirectoryMarker,
    GitFileMarker,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProjectView {
    pub id: String,
    pub root_sha256: String,
    pub kind: ProjectKind,
    pub open_buffers: usize,
    pub dirty_buffers: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BufferStatus {
    Clean,
    Dirty,
    ExternalChanged,
    Conflict,
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BufferView {
    pub path: String,
    pub base_sha256: String,
    pub text_sha256: String,
    pub text: String,
    pub dirty: bool,
    pub can_undo: bool,
    pub can_redo: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BufferObservation {
    pub status: BufferStatus,
    pub base_sha256: String,
    pub text_sha256: String,
    pub disk_sha256: Option<String>,
    /// Binds explicit resolution to project root, path, base, buffer and disk.
    pub observation_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolution {
    Reload,
    KeepLocal,
    Merge,
    Manual(String),
}

struct Buffer {
    base: String,
    text: String,
    undo: Vec<String>,
    redo: Vec<String>,
}

fn check_text(text: &str) -> Result<()> {
    if text.len() > MAX_FILE {
        return Err(Error::Limit);
    }
    as_text(text.as_bytes())?;
    Ok(())
}

impl Buffer {
    fn dirty(&self) -> bool {
        self.text != self.base
    }
    fn bytes(&self) -> usize {
        self.base.len()
            + self.text.len()
            + self
                .undo
                .iter()
                .chain(&self.redo)
                .map(String::len)
                .sum::<usize>()
    }
    fn view(&self, path: &str) -> BufferView {
        BufferView {
            path: path.to_owned(),
            base_sha256: digest(self.base.as_bytes()),
            text_sha256: digest(self.text.as_bytes()),
            text: self.text.clone(),
            dirty: self.dirty(),
            can_undo: !self.undo.is_empty(),
            can_redo: !self.redo.is_empty(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProjectPoll {
    pub sequence: u64,
    pub structure_sha256: String,
    pub changes: Option<StructureDelta>,
    pub buffers: BTreeMap<String, BufferObservation>,
}

pub struct ProjectSession {
    workspace: Workspace,
    kind: ProjectKind,
    buffers: BTreeMap<String, Buffer>,
    last_structure: Option<Structure>,
    poll_sequence: u64,
    schedule: Option<PollSchedule>,
}

fn marker(workspace: &Workspace) -> Result<ProjectKind> {
    let path = workspace.root.join(".git");
    let metadata = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(ProjectKind::Folder),
        Err(e) => return Err(e.into()),
    };
    super::plain(&metadata)?;
    if metadata.is_dir() {
        Ok(ProjectKind::GitDirectoryMarker)
    } else if metadata.is_file() {
        Ok(ProjectKind::GitFileMarker)
    } else {
        Err(Error::Unsupported)
    }
}

impl ProjectSession {
    fn new(workspace: Workspace) -> Result<Self> {
        let kind = marker(&workspace)?;
        Ok(Self {
            workspace,
            kind,
            buffers: BTreeMap::new(),
            last_structure: None,
            poll_sequence: 0,
            schedule: None,
        })
    }

    fn view(&self, id: &str) -> ProjectView {
        ProjectView {
            id: id.to_owned(),
            root_sha256: digest(self.workspace.root.as_os_str().as_encoded_bytes()),
            kind: self.kind,
            open_buffers: self.buffers.len(),
            dirty_buffers: self.buffers.values().filter(|b| b.dirty()).count(),
        }
    }
    fn bytes(&self) -> usize {
        self.buffers.values().map(Buffer::bytes).sum()
    }
    fn buffer(&self, path: &str) -> Result<&Buffer> {
        self.buffers.get(path).ok_or(Error::Unsupported)
    }

    fn disk(&self, path: &str) -> Result<Option<String>> {
        match self.workspace.bytes(path) {
            Ok(bytes) => Ok(Some(as_text(&bytes)?.to_owned())),
            Err(Error::Io(e)) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub fn list(&self, directory: Option<&str>) -> Result<Listing> {
        self.workspace.list(directory)
    }

    pub fn search(&self, needle: &str, limit: usize) -> Result<TreeSearch> {
        // Disk results only. Unsaved text is never represented as disk content.
        self.workspace.search_tree(needle, limit)
    }

    pub fn open_buffer(&mut self, path: &str) -> Result<BufferView> {
        segments(path)?;
        if let Some(b) = self.buffers.get(path) {
            return Ok(b.view(path));
        }
        if self.buffers.len() >= MAX_BUFFERS {
            return Err(Error::Limit);
        }
        if self
            .buffers
            .keys()
            .any(|p| p.to_lowercase() == path.to_lowercase())
        {
            return Err(Error::Conflict);
        }
        let text = self.disk(path)?.ok_or(Error::Conflict)?;
        if self.bytes() + text.len() * 2 > MAX_BUFFER_BYTES {
            return Err(Error::Limit);
        }
        let b = Buffer {
            base: text.clone(),
            text,
            undo: Vec::new(),
            redo: Vec::new(),
        };
        let view = b.view(path);
        self.buffers.insert(path.to_owned(), b);
        Ok(view)
    }

    pub fn buffer_view(&self, path: &str) -> Result<BufferView> {
        Ok(self.buffer(path)?.view(path))
    }

    pub fn highlight_buffer(&self, path: &str, expected: &str) -> Result<super::Highlight> {
        let buffer = self.buffer(path)?;
        super::highlight(super::language_for_path(path), &buffer.text, expected)
    }

    /// Optimistic buffer edit; nothing is written to the workspace.
    pub fn edit(&mut self, path: &str, expected: &str, text: String) -> Result<BufferView> {
        check_text(&text)?;
        let b = self.buffer(path)?;
        if digest(b.text.as_bytes()) != expected {
            return Err(Error::Conflict);
        }
        if b.text == text {
            return Ok(b.view(path));
        }
        let history_bytes = b.undo.iter().map(String::len).sum::<usize>() + b.text.len();
        let other = self.bytes() - b.bytes();
        if other + b.base.len() + text.len() + history_bytes > MAX_BUFFER_BYTES
            || history_bytes > MAX_HISTORY_BYTES
            || b.undo.len() >= MAX_HISTORY
        {
            return Err(Error::Limit);
        }
        let b = self.buffers.get_mut(path).ok_or(Error::Unsupported)?;
        b.undo.push(std::mem::replace(&mut b.text, text));
        b.redo.clear();
        Ok(b.view(path))
    }

    fn step(&mut self, path: &str, expected: &str, undo: bool) -> Result<BufferView> {
        let b = self.buffers.get_mut(path).ok_or(Error::Unsupported)?;
        if digest(b.text.as_bytes()) != expected {
            return Err(Error::Conflict);
        }
        let previous_len = if undo { b.undo.last() } else { b.redo.last() }
            .ok_or(Error::Unsupported)?
            .len();
        let history_bytes = b.undo.iter().chain(&b.redo).map(String::len).sum::<usize>();
        if history_bytes - previous_len + b.text.len() > MAX_HISTORY_BYTES {
            return Err(Error::Limit);
        }
        let previous = if undo { b.undo.pop() } else { b.redo.pop() }.ok_or(Error::Unsupported)?;
        let old = std::mem::replace(&mut b.text, previous);
        if undo {
            b.redo.push(old);
        } else {
            b.undo.push(old);
        }
        Ok(b.view(path))
    }

    pub fn undo(&mut self, path: &str, expected: &str) -> Result<BufferView> {
        self.step(path, expected, true)
    }
    pub fn redo(&mut self, path: &str, expected: &str) -> Result<BufferView> {
        self.step(path, expected, false)
    }

    fn observe_with(&self, path: &str, disk: Option<&str>) -> Result<BufferObservation> {
        let b = self.buffer(path)?;
        let status = match disk {
            None => BufferStatus::Missing,
            Some(d) if d == b.base && !b.dirty() => BufferStatus::Clean,
            Some(d) if d == b.base => BufferStatus::Dirty,
            Some(_) if !b.dirty() => BufferStatus::ExternalChanged,
            Some(_) => BufferStatus::Conflict,
        };
        let base_sha256 = digest(b.base.as_bytes());
        let text_sha256 = digest(b.text.as_bytes());
        let disk_sha256 = disk.map(|d| digest(d.as_bytes()));
        let observation_sha256 = digest(&serde_json::to_vec(&(
            "rust-ai-workspace-buffer-observation-v1",
            digest(self.workspace.root.as_os_str().as_encoded_bytes()),
            path,
            &base_sha256,
            &text_sha256,
            &disk_sha256,
        ))?);
        Ok(BufferObservation {
            status,
            base_sha256,
            text_sha256,
            disk_sha256,
            observation_sha256,
        })
    }

    pub fn observe(&self, path: &str) -> Result<BufferObservation> {
        self.observe_with(path, self.disk(path)?.as_deref())
    }

    pub fn preview_merge(&self, path: &str, observation: &str) -> Result<MergeOutcome> {
        let disk = self.disk(path)?.ok_or(Error::Conflict)?;
        let fresh = self.observe_with(path, Some(&disk))?;
        if fresh.observation_sha256 != observation {
            return Err(Error::Conflict);
        }
        let b = self.buffer(path)?;
        merge_preview(&MergeInput {
            base_sha256: fresh.base_sha256,
            base: b.base.clone(),
            local: b.text.clone(),
            incoming: disk,
        })
    }

    /// Resolve against exact observed disk and local text, without writing.
    /// Missing files cannot be recreated silently; use reviewed create instead.
    pub fn resolve(
        &mut self,
        path: &str,
        observation: &str,
        resolution: Resolution,
        confirmed: bool,
    ) -> Result<BufferView> {
        if !confirmed {
            return Err(Error::Conflict);
        }
        let disk = self.disk(path)?.ok_or(Error::Conflict)?;
        let fresh = self.observe_with(path, Some(&disk))?;
        if fresh.observation_sha256 != observation
            || !matches!(
                fresh.status,
                BufferStatus::ExternalChanged | BufferStatus::Conflict
            )
        {
            return Err(Error::Conflict);
        }
        let b = self.buffer(path)?;
        let text = match resolution {
            Resolution::Reload => disk.clone(),
            Resolution::KeepLocal => b.text.clone(),
            Resolution::Manual(text) => text,
            Resolution::Merge => match merge_preview(&MergeInput {
                base_sha256: fresh.base_sha256,
                base: b.base.clone(),
                local: b.text.clone(),
                incoming: disk.clone(),
            })? {
                MergeOutcome::Unchanged { .. } => b.text.clone(),
                MergeOutcome::Merged { text, .. } => text,
                MergeOutcome::Conflict { .. } => return Err(Error::Conflict),
            },
        };
        check_text(&text)?;
        if self.bytes() - b.bytes() + disk.len() + text.len() > MAX_BUFFER_BYTES {
            return Err(Error::Limit);
        }
        // Rebase invalidates old undo history; never replay pre-merge state.
        let b = self.buffers.get_mut(path).ok_or(Error::Unsupported)?;
        *b = Buffer {
            base: disk,
            text,
            undo: Vec::new(),
            redo: Vec::new(),
        };
        Ok(b.view(path))
    }

    /// Save only if buffer and disk still match the approved observation.
    /// Existing checkpoint protects the previous on-disk text.
    pub fn save(
        &mut self,
        path: &str,
        observation: &str,
        confirmed: bool,
    ) -> Result<Option<EditResult>> {
        if !confirmed {
            return Err(Error::Conflict);
        }
        let fresh = self.observe(path)?;
        if fresh.observation_sha256 != observation {
            return Err(Error::Conflict);
        }
        if fresh.status == BufferStatus::Clean {
            return Ok(None);
        }
        if fresh.status != BufferStatus::Dirty {
            return Err(Error::Conflict);
        }
        let b = self.buffer(path)?;
        if self.bytes() - b.base.len() + b.text.len() > MAX_BUFFER_BYTES {
            return Err(Error::Limit);
        }
        let result = self
            .workspace
            .replace(path, &fresh.base_sha256, b.text.as_bytes())?;
        let b = self.buffers.get_mut(path).ok_or(Error::Unsupported)?;
        b.base.clone_from(&b.text);
        Ok(Some(result))
    }

    /// One caller-driven poll; no thread, timer, mtime heuristics or implicit writes.
    /// First poll establishes baseline; errors leave the last successful baseline intact.
    pub fn poll_changes(&mut self) -> Result<ProjectPoll> {
        let sequence = self.poll_sequence.checked_add(1).ok_or(Error::Limit)?;
        let current = self.workspace.structure()?;
        let mut buffers = BTreeMap::new();
        for path in self.buffers.keys() {
            buffers.insert(path.clone(), self.observe(path)?);
        }
        if self.workspace.structure()? != current {
            return Err(Error::Conflict);
        }
        let changes = self
            .last_structure
            .as_ref()
            .map(|old| compare_structures(old, &current))
            .transpose()?;
        let structure_sha256 = current.structure_sha256.clone();
        self.last_structure = Some(current);
        self.poll_sequence = sequence;
        Ok(ProjectPoll {
            sequence,
            structure_sha256,
            changes,
            buffers,
        })
    }

    /// Compare any two buffer versions, retaining their exact hashes.
    pub fn diff_buffer(
        &self,
        path: &str,
        before: BufferSide,
        after: BufferSide,
    ) -> Result<TextDiff> {
        let buffer = self.buffer(path)?;
        let disk = if matches!(before, BufferSide::Disk) || matches!(after, BufferSide::Disk) {
            Some(self.disk(path)?.ok_or(Error::Conflict)?)
        } else {
            None
        };
        let version = |side| -> Result<TextVersion> {
            TextVersion::from_text(match side {
                BufferSide::Base => buffer.base.clone(),
                BufferSide::Local => buffer.text.clone(),
                BufferSide::Disk => disk.clone().ok_or(Error::Conflict)?,
            })
        };
        diff_text(&DiffInput {
            before: version(before)?,
            after: version(after)?,
        })
    }

    /// Checkpoint disk only; refuse unsaved buffers rather than silently omit edits.
    pub fn create_checkpoint(
        &self,
        expected: &str,
        confirmed: bool,
        store: &mut impl super::CheckpointStore,
    ) -> Result<super::CheckpointManifest> {
        if self.buffers.values().any(Buffer::dirty) {
            return Err(Error::Conflict);
        }
        self.workspace.create_checkpoint(expected, confirmed, store)
    }

    /// Review/capture V2 remains disk-only and rejects dirty buffers.
    pub fn review_metadata_checkpoint(&self) -> Result<super::MetadataCheckpointReview> {
        if self.buffers.values().any(Buffer::dirty) {
            return Err(Error::Conflict);
        }
        self.workspace.review_metadata_checkpoint()
    }

    pub fn review_tree_metadata_checkpoint(&self) -> Result<super::MetadataCheckpointReview> {
        if self.buffers.values().any(Buffer::dirty) {
            return Err(Error::Conflict);
        }
        self.workspace.review_tree_metadata_checkpoint()
    }

    pub fn review_unix_metadata_checkpoint(&self) -> Result<super::MetadataCheckpointReview> {
        if self.buffers.values().any(Buffer::dirty) {
            return Err(Error::Conflict);
        }
        self.workspace.review_unix_metadata_checkpoint()
    }

    pub fn create_metadata_checkpoint(
        &self,
        review: &super::MetadataCheckpointReview,
        confirmed: bool,
        store: &mut impl super::CheckpointStore,
    ) -> Result<super::CheckpointManifest> {
        if self.buffers.values().any(Buffer::dirty) {
            return Err(Error::Conflict);
        }
        self.workspace
            .create_metadata_checkpoint(review, confirmed, store)
    }

    /// This comparison is disk-only; dirty buffers remain untouched and
    /// must be displayed separately by the host.
    pub fn changes_since_checkpoint(
        &self,
        store: &mut impl super::CheckpointStore,
        checkpoint: &str,
    ) -> Result<StructureDelta> {
        self.workspace.changes_since_checkpoint(store, checkpoint)
    }

    /// Disk-only metadata comparison; never modifies or saves buffers.
    pub fn metadata_changes_since_checkpoint(
        &self,
        store: &mut impl super::CheckpointStore,
        checkpoint: &str,
    ) -> Result<super::CheckpointMetadataDelta> {
        self.workspace
            .metadata_changes_since_checkpoint(store, checkpoint)
    }

    pub fn structure(&self) -> Result<Structure> {
        self.workspace.structure()
    }

    pub(crate) fn lsp_root(&self) -> &Path {
        &self.workspace.root
    }

    pub(crate) fn lsp_file(&self, path: &str) -> Result<std::path::PathBuf> {
        self.buffer(path)?;
        self.workspace.resolve(path)
    }

    pub fn revision(&self) -> Result<Manifest> {
        self.workspace.revision()
    }

    pub fn review_closed_patch(
        &self,
        revision: &str,
        patch: &Patch,
    ) -> Result<RevisionPatchReview> {
        if self
            .buffers
            .keys()
            .any(|p| p.to_lowercase() == patch.path.to_lowercase())
        {
            return Err(Error::Conflict);
        }
        self.workspace.review_patch_at(revision, patch)
    }

    /// Agent changes cannot target any open buffer, clean or dirty.
    /// The caller must close the buffer first or use explicit buffer resolution.
    pub fn apply_closed_patch(
        &self,
        revision: &str,
        patch: &Patch,
        approval: &str,
        confirmed: bool,
    ) -> Result<EditResult> {
        if self
            .buffers
            .keys()
            .any(|p| p.to_lowercase() == patch.path.to_lowercase())
        {
            return Err(Error::Conflict);
        }
        self.workspace
            .apply_patch_at(revision, patch, approval, confirmed)
    }

    /// Structural mutations must not invalidate an open buffer, even if
    /// clean or currently missing on disk. Check both ancestors and
    /// descendants, with portable case folding and component boundaries.
    fn guard_structure(&self, review: &StructureReview) -> Result<()> {
        for buffer in self.buffers.keys() {
            let buffer = buffer.to_lowercase();
            for affected in &review.affected_paths {
                let affected = affected.to_lowercase();
                if logical_overlap(&buffer, &affected) {
                    return Err(Error::Conflict);
                }
            }
        }
        Ok(())
    }

    /// Review against disk and the current set of open buffers.
    /// A caller must explicitly close affected buffers (with the existing
    /// dirty-buffer confirmation) before requesting a fresh review.
    pub fn review_structure(&self, expected: &str, op: &StructureOp) -> Result<StructureReview> {
        let review = self.workspace.review_structure(expected, op)?;
        self.guard_structure(&review)?;
        Ok(review)
    }

    /// Re-evaluate the open-buffer guard at application time, not only
    /// when a review was rendered. Unrelated unsaved buffers are retained.
    /// The host must serialize session operations and publish a change hint.
    pub fn apply_structure(
        &mut self,
        expected: &str,
        op: &StructureOp,
        approval: &str,
        confirmed: bool,
    ) -> Result<StructureResult> {
        if !confirmed {
            return Err(Error::Conflict);
        }
        let review = self.review_structure(expected, op)?;
        if review.approval != approval {
            return Err(Error::Conflict);
        }
        self.workspace.apply_structure(expected, op, approval, true)
    }

    /// Both undo and redo are structural operations with the same guard.
    pub fn review_structure_undo(&self, checkpoint: &str) -> Result<StructureReview> {
        let review = self.workspace.review_structure_undo(checkpoint)?;
        self.guard_structure(&review)?;
        Ok(review)
    }

    pub fn apply_structure_undo(
        &mut self,
        checkpoint: &str,
        approval: &str,
        confirmed: bool,
    ) -> Result<StructureResult> {
        if !confirmed {
            return Err(Error::Conflict);
        }
        let review = self.review_structure_undo(checkpoint)?;
        if review.approval != approval {
            return Err(Error::Conflict);
        }
        self.workspace
            .apply_structure_undo(checkpoint, approval, true)
    }

    pub fn close_buffer(&mut self, path: &str, discard_dirty: bool) -> Result<()> {
        if self.buffer(path)?.dirty() && !discard_dirty {
            return Err(Error::Conflict);
        }
        self.buffers.remove(path);
        Ok(())
    }
}

/// Ephemeral local handles indexed by caller-supplied catalog-compatible ID.
/// No new SQLite catalog or automatic project discovery, no owner authority.
#[derive(Default)]
pub struct ProjectSessions {
    sessions: BTreeMap<String, ProjectSession>,
    last_schedule_time: Option<Instant>,
}

fn logical_overlap(a: &str, b: &str) -> bool {
    a == b
        || a.strip_prefix(b).is_some_and(|s| s.starts_with('/'))
        || b.strip_prefix(a).is_some_and(|s| s.starts_with('/'))
}

fn overlaps(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

impl ProjectSessions {
    pub fn open_folder(&mut self, id: &str, root: &Path, control: &Path) -> Result<ProjectView> {
        if id.is_empty()
            || id.len() > 128
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(Error::Unsupported);
        }
        if self.sessions.contains_key(id) {
            return Err(Error::Conflict);
        }
        if self.sessions.len() >= MAX_PROJECTS {
            return Err(Error::Limit);
        }
        let root = private_dir(root)?;
        let control = private_dir(control)?;
        for session in self.sessions.values() {
            for a in [&root, &control] {
                for b in [&session.workspace.root, &session.workspace.control] {
                    if overlaps(a, b) {
                        return Err(Error::Conflict);
                    }
                }
            }
        }
        let session = ProjectSession::new(Workspace::open(&root, &control)?)?;
        let view = session.view(id);
        self.sessions.insert(id.to_owned(), session);
        Ok(view)
    }

    pub fn list(&self) -> Vec<ProjectView> {
        self.sessions
            .iter()
            .map(|(id, session)| session.view(id))
            .collect()
    }

    pub fn project(&self, id: &str) -> Result<&ProjectSession> {
        self.sessions.get(id).ok_or(Error::Unsupported)
    }

    pub fn project_mut(&mut self, id: &str) -> Result<&mut ProjectSession> {
        self.sessions.get_mut(id).ok_or(Error::Unsupported)
    }

    pub fn close(&mut self, id: &str, discard_dirty: bool) -> Result<()> {
        let session = self.project(id)?;
        if !discard_dirty && session.buffers.values().any(Buffer::dirty) {
            return Err(Error::Conflict);
        }
        self.sessions.remove(id);
        Ok(())
    }
}

/// Opt-in host-driven observation. These are laboratory bounds, not
/// measured product defaults. No thread, timer, or OS watcher is started.
const MIN_DEBOUNCE: Duration = Duration::from_millis(100);
const MAX_DEBOUNCE: Duration = Duration::from_secs(5);
const MAX_RETRY: Duration = Duration::from_secs(30);

struct PollSchedule {
    debounce: Duration,
    due: Option<Instant>,
    failures: u32,
    inbox: Option<WatchInbox>,
}

impl PollSchedule {
    fn hint(&mut self, now: Instant, overflow: bool) -> Result<()> {
        if self.failures == 0 {
            let due = if overflow {
                now
            } else {
                now.checked_add(self.debounce).ok_or(Error::Limit)?
            };
            self.due = Some(self.due.map_or(due, |old| old.min(due)));
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct ScheduledPoll {
    pub project_id: String,
    pub result: Result<ProjectPoll>,
}

impl ProjectSessions {
    fn check_schedule_time(&self, now: Instant) -> Result<()> {
        if self.last_schedule_time.is_some_and(|last| now < last) {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    /// Enable hints for an existing session and request an initial baseline.
    /// Calling twice is rejected; disable explicitly before reconfiguring.
    pub fn enable_polling(&mut self, id: &str, now: Instant, debounce: Duration) -> Result<()> {
        self.check_schedule_time(now)?;
        if !(MIN_DEBOUNCE..=MAX_DEBOUNCE).contains(&debounce) {
            return Err(Error::Limit);
        }
        let project = self.project_mut(id)?;
        if project.schedule.is_some() {
            return Err(Error::Conflict);
        }
        project.schedule = Some(PollSchedule {
            debounce,
            due: Some(now),
            failures: 0,
            inbox: None,
        });
        self.last_schedule_time = Some(now);
        Ok(())
    }

    /// Register a callback bridge with the initial baseline scheduled.
    /// The host owns the actual OS watcher and its lifetime; no paths are
    /// accepted from callbacks. A new registration gets a new capability.
    pub fn enable_watch_hints(
        &mut self,
        id: &str,
        now: Instant,
        debounce: Duration,
        wake: &WatchWake,
    ) -> Result<WatchSignal> {
        self.enable_polling(id, now, debounce)?;
        let (inbox, signal) = wake.registration();
        let schedule = self
            .project_mut(id)?
            .schedule
            .as_mut()
            .ok_or(Error::Unsupported)?;
        schedule.inbox = Some(inbox);
        Ok(signal)
    }

    /// Drain all callback mailboxes before computing the next deadline.
    /// Only the owning host thread can change schedules or run observations.
    pub fn drain_watch_hints(&mut self, now: Instant) -> Result<usize> {
        self.check_schedule_time(now)?;
        // Validate arithmetic before consuming any pending hint.
        now.checked_add(MAX_DEBOUNCE).ok_or(Error::Limit)?;
        let mut count = 0;
        for project in self.sessions.values_mut() {
            let Some(schedule) = project.schedule.as_mut() else {
                continue;
            };
            let Some(overflow) = schedule.inbox.as_ref().and_then(WatchInbox::take) else {
                continue;
            };
            schedule.hint(now, overflow)?;
            count += 1;
        }
        self.last_schedule_time = Some(now);
        Ok(count)
    }

    pub fn disable_polling(&mut self, id: &str) -> Result<()> {
        self.project_mut(id)?.schedule = None;
        Ok(())
    }

    /// Hints never authorize writes or advance the baseline. Coalesce on
    /// the first deadline (a continuous event stream cannot postpone scans).
    /// Overflow/reconnect requests an immediate full eligible rescan, except
    /// during error backoff. Hints contain no untrusted filesystem paths.
    pub fn notify_change(&mut self, id: &str, now: Instant, overflow: bool) -> Result<()> {
        self.check_schedule_time(now)?;
        let schedule = self
            .project_mut(id)?
            .schedule
            .as_mut()
            .ok_or(Error::Unsupported)?;
        schedule.hint(now, overflow)?;
        self.last_schedule_time = Some(now);
        Ok(())
    }

    /// Host may sleep until this deadline or wake early on a watcher hint.
    /// None means idle; a successful scan does not schedule another scan.
    /// Call drain_watch_hints first to incorporate callback mailboxes.
    pub fn next_poll_deadline(&self) -> Option<Instant> {
        self.sessions
            .values()
            .filter_map(|p| p.schedule.as_ref()?.due)
            .min()
    }

    /// Synchronous, bounded number of scans, ordered oldest deadline first.
    /// The host owns the worker and must not run this on a UI thread.
    /// Failure stays per project and uses capped exponential backoff; the
    /// existing poll_changes contract retains the last successful baseline.
    pub fn poll_due(&mut self, now: Instant, budget: usize) -> Result<Vec<ScheduledPoll>> {
        self.check_schedule_time(now)?;
        if budget == 0 || budget > MAX_PROJECTS {
            return Err(Error::Limit);
        }
        // Verify representability before any scan can advance a baseline.
        now.checked_add(MAX_RETRY).ok_or(Error::Limit)?;
        self.drain_watch_hints(now)?;
        let mut due: Vec<_> = self
            .sessions
            .iter()
            .filter_map(|(id, p)| {
                let deadline = p.schedule.as_ref()?.due?;
                (deadline <= now).then(|| (deadline, id.clone()))
            })
            .collect();
        due.sort_unstable();
        self.last_schedule_time = Some(now);
        let mut reports = Vec::new();
        for (_, id) in due.into_iter().take(budget) {
            let project = self.project_mut(&id)?;
            let result = project.poll_changes();
            let schedule = project.schedule.as_mut().ok_or(Error::Unsupported)?;
            if result.is_ok() {
                schedule.failures = 0;
                schedule.due = None;
            } else {
                schedule.failures = schedule.failures.saturating_add(1);
                let factor = 1u32 << schedule.failures.saturating_sub(1).min(8);
                let retry = schedule.debounce.saturating_mul(factor).min(MAX_RETRY);
                schedule.due = Some(now.checked_add(retry).ok_or(Error::Limit)?);
            }
            reports.push(ScheduledPoll {
                project_id: id,
                result,
            });
        }
        Ok(reports)
    }
}
