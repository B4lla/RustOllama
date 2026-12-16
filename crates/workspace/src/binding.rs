//! Local folder binding for a caller-supplied catalog identity.
//! This store is not an owner catalog, authenticated grant or portable handle.
//! Only private, quiescent local fixtures are supported.
use super::{
    Error, ProjectSessions, ProjectView, Result, digest, plain, private_dir, read_bounded,
    sync_directory, valid_hash,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

const MAX_BINDINGS: usize = 64;
const MAX_REGISTRY: usize = 512 * 1024;
const MAX_HEAD: usize = 4096;
const MAX_POINTER: usize = 4096;
const MAX_INTENT: usize = 64 * 1024;
const INTENT_FILE: &str = "worktree-create-intent.json";
mod remote;
mod restore;
pub use remote::{CloneAuthority, CloneRecoveryReview, CloneRequest, CloneReview, RemoteCloner};
pub use restore::{
    ManagedRestoreReview, RestoreRecoveryAuthority, RestoreRecoveryReview, RestoreRecoveryState,
};

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
fn overlaps(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}
fn root_hash(p: &Path) -> String {
    digest(p.as_os_str().as_encoded_bytes())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum GitHead {
    Symbolic { reference: String },
    Detached { oid: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GitRoot {
    pub head: GitHead,
}

/// Standard local .git directory only. Never read remote URLs, config,
/// hooks, refs, linked gitdir or worktree indirection; never execute Git.
pub fn inspect_git_root(root: &Path) -> Result<GitRoot> {
    let root = private_dir(root)?;
    let git = root.join(".git");
    let metadata = fs::symlink_metadata(&git)?;
    plain(&metadata)?;
    if !metadata.is_dir() {
        return Err(Error::Unsupported);
    }
    read_git_head(&git)
}

fn single_line(bytes: &[u8]) -> Result<&str> {
    let text = std::str::from_utf8(bytes).map_err(|_| Error::Unsupported)?;
    let line = text.strip_suffix("\n").unwrap_or(text);
    let line = line.strip_suffix("\r").unwrap_or(line);
    if line.is_empty() || line.chars().any(char::is_control) {
        return Err(Error::Unsupported);
    }
    Ok(line)
}

fn read_git_head(git: &Path) -> Result<GitRoot> {
    let bytes = read_bounded(&git.join("HEAD"), MAX_HEAD)?;
    let line = single_line(&bytes)?;
    let head = if let Some(reference) = line.strip_prefix("ref: ") {
        if !reference.starts_with("refs/heads/")
            || reference.len() <= 11
            || reference.ends_with('/')
            || reference.contains("..")
            || reference.contains("@{")
            || reference.contains("//")
            || reference
                .split('/')
                .any(|p| p.starts_with('.') || p.ends_with('.') || p.ends_with(".lock"))
            || reference.chars().any(|c| {
                c.is_control()
                    || c.is_whitespace()
                    || matches!(c, '~' | '^' | ':' | '?' | '*' | '[' | '\\')
            })
        {
            return Err(Error::Unsupported);
        }
        GitHead::Symbolic {
            reference: reference.to_owned(),
        }
    } else {
        if !matches!(line.len(), 40 | 64)
            || !line
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(Error::Unsupported);
        }
        GitHead::Detached {
            oid: line.to_owned(),
        }
    };
    Ok(GitRoot { head })
}

/// Only compare absolute pointers with caller-approved canonical paths.
/// On Windows Git normally writes a drive path, whereas canonicalize
/// returns a verbatim drive path. Normalize just that spelling, not case,
/// aliases, UNC or arbitrary devices. Never resolve a pointer from disk.
fn absolute_pointer_matches(pointer: &str, expected: &Path) -> bool {
    use std::path::Component;
    let path = Path::new(pointer);
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return false;
    }
    if path == expected {
        return true;
    }
    #[cfg(windows)]
    {
        let Some(expected) = expected.to_str() else {
            return false;
        };
        let Some(expected) = expected.strip_prefix(r"\\?\") else {
            return false;
        };
        if expected.as_bytes().get(1) != Some(&b':') {
            return false;
        }
        let normalized = pointer.replace('/', "\\");
        normalized == expected
    }
    #[cfg(not(windows))]
    false
}

/// Generate the one relative path implied by already-approved locations.
/// Never canonicalize, open or traverse a path supplied by a Git marker.
/// A direct lexical comparison rejects detours through unapproved paths,
/// including a symlink followed by "..". Only an optional leading "./"
/// and the platform's separator spelling are accepted.
fn relative_pointer_matches(pointer: &str, base: &Path, expected: &Path) -> bool {
    use std::path::Component;
    let base: Vec<_> = base.components().collect();
    let expected: Vec<_> = expected.components().collect();
    let common = base
        .iter()
        .zip(&expected)
        .take_while(|(a, b)| a == b)
        .count();
    if common == 0
        || base[common..]
            .iter()
            .any(|c| !matches!(c, Component::Normal(_)))
        || expected[common..]
            .iter()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        return false;
    }
    let mut parts = vec![".."; base.len() - common];
    for component in &expected[common..] {
        let Component::Normal(name) = component else {
            return false;
        };
        let Some(name) = name.to_str() else {
            return false;
        };
        parts.push(name);
    }
    if parts.is_empty() {
        return false;
    }
    let relative = parts.join("/");
    #[cfg(windows)]
    let normalized = pointer.replace('\\', "/");
    #[cfg(windows)]
    let pointer = normalized.as_str();
    pointer == relative || pointer.strip_prefix("./") == Some(relative.as_str())
}

fn pointer_matches(pointer: &str, base: &Path, expected: &Path) -> bool {
    use std::path::Component;
    let path = Path::new(pointer);
    if path.is_absolute() {
        absolute_pointer_matches(pointer, expected)
    } else if path
        .components()
        .any(|c| matches!(c, Component::Prefix(_) | Component::RootDir))
    {
        false
    } else {
        relative_pointer_matches(pointer, base, expected)
    }
}

/// Common metadata is a larger protected region than one worktree's admin.
fn worktree_common(admin: &Path) -> Result<&Path> {
    let worktrees = admin.parent().ok_or(Error::UnsafePath)?;
    let common = worktrees.parent().ok_or(Error::UnsafePath)?;
    if worktrees.file_name().and_then(|s| s.to_str()) != Some("worktrees")
        || common.file_name().and_then(|s| s.to_str()) != Some(".git")
    {
        return Err(Error::UnsafePath);
    }
    Ok(common)
}

/// Inspect an existing linked worktree using an explicitly selected
/// administrative directory under a standard repository's .git/worktrees.
/// No arbitrary gitdir resolution, remote, config, hooks, refs or Git process.
pub fn inspect_git_worktree(root: &Path, admin: &Path) -> Result<GitRoot> {
    let root = private_dir(root)?;
    let admin = private_dir(admin)?;
    let common = worktree_common(&admin)?;
    if overlaps(&root, common) {
        return Err(Error::UnsafePath);
    }
    let marker = root.join(".git");
    let forward = read_bounded(&marker, MAX_POINTER)?;
    let target = single_line(&forward)?
        .strip_prefix("gitdir: ")
        .ok_or(Error::Unsupported)?;
    if !pointer_matches(target, &root, &admin) {
        return Err(Error::Conflict);
    }
    // Git's standard linked worktree layout has a reverse pointer and
    // commondir containing ../..; no other indirection is accepted.
    let backward = read_bounded(&admin.join("gitdir"), MAX_POINTER)?;
    if !pointer_matches(single_line(&backward)?, &admin, &marker) {
        return Err(Error::Conflict);
    }
    let common_pointer = read_bounded(&admin.join("commondir"), MAX_POINTER)?;
    if !relative_pointer_matches(single_line(&common_pointer)?, &admin, common) {
        return Err(Error::Unsupported);
    }
    let head = read_git_head(&admin)?;
    // Detect ordinary marker drift during inspection. This is not a
    // hostile-writer isolation primitive; all roots must remain quiescent.
    if read_bounded(&marker, MAX_POINTER)? != forward
        || read_bounded(&admin.join("gitdir"), MAX_POINTER)? != backward
        || read_bounded(&admin.join("commondir"), MAX_POINTER)? != common_pointer
        || read_git_head(&admin)? != head
    {
        return Err(Error::Conflict);
    }
    Ok(head)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FolderOrigin {
    Folder,
    ExistingGit,
    ExistingGitWorktree,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FolderBinding {
    pub workspace_id: String,
    pub project_id: String,
    pub root: PathBuf,
    pub control: PathBuf,
    pub root_sha256: String,
    pub origin: FolderOrigin,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_admin: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BindingReview {
    pub binding: FolderBinding,
    pub git: Option<GitRoot>,
    pub registry_sha256: String,
    pub approval: String,
}

/// Detached creation only; never switches the source's active branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorktreeCreateRequest {
    pub workspace_id: String,
    pub source_project_id: String,
    pub project_id: String,
    pub destination: PathBuf,
    pub control: PathBuf,
    pub commit_oid: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorktreeCreateReview {
    pub request: WorktreeCreateRequest,
    pub source_root: PathBuf,
    pub source_head: GitHead,
    pub expected_admin: PathBuf,
    pub registry_sha256: String,
    pub approval: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WorktreeRecoveryState {
    NoArtifacts,
    Partial,
    ReadyToAdopt,
    AlreadyRegistered,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorktreeRecoveryReview {
    pub creation: WorktreeCreateReview,
    pub state: WorktreeRecoveryState,
    pub registry_sha256: String,
    pub approval: String,
}

/// Recovery requires an independent host check under the repository lease.
/// A matching HEAD is not proof of a complete checkout or a dead child.
/// The host must verify termination/containment, authorization and, when
/// adopting, the commit object and checkout integrity. No restart here.
pub trait WorktreeRecoveryAuthority {
    fn verify_quiescent(&mut self, review: &WorktreeRecoveryReview) -> Result<()>;
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorktreeIntent {
    version: u32,
    review: WorktreeCreateReview,
}

fn creation_approval(review: &WorktreeCreateReview) -> Result<String> {
    Ok(digest(&serde_json::to_vec(&(
        "rust-ai-worktree-create-v1",
        &review.request,
        &review.source_root,
        &review.source_head,
        &review.expected_admin,
        &review.registry_sha256,
    ))?))
}

fn directory_present(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
        Ok(meta) => {
            plain(&meta)?;
            if !meta.is_dir() || private_dir(path)? != path {
                return Err(Error::UnsafePath);
            }
            Ok(true)
        }
    }
}

/// Trusted host boundary, not a permission grant or executable runner.
/// The implementation must own the repository lease, check F01/F05
/// authorization, Git binary/config/hooks/filters, resolve the exact OID
/// to a commit and enforce process-tree containment and cancellation.
/// No shell, network, branch switch, force, or automatic prune/retry.
/// Ok means the authorized child tree is reaped and creation succeeded.
/// Errors may leave artifacts; preserve them for explicit review.
pub trait WorktreeCreator {
    fn create_detached(&mut self, review: &WorktreeCreateReview) -> Result<()>;
}

fn absent(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
        Ok(_) => Err(Error::Conflict),
    }
}

fn commit_oid_valid(oid: &str) -> bool {
    matches!(oid.len(), 40 | 64)
        && oid
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
        && oid.bytes().any(|b| b != b'0')
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Registry {
    version: u32,
    bindings: BTreeMap<String, FolderBinding>,
}

fn validate_binding(key: &str, b: &FolderBinding) -> Result<()> {
    if !valid_id(&b.workspace_id)
        || !valid_id(&b.project_id)
        || key != b.project_id
        || !b.root.is_absolute()
        || !b.control.is_absolute()
        || !valid_hash(&b.root_sha256)
        || b.root_sha256 != root_hash(&b.root)
        || overlaps(&b.root, &b.control)
    {
        return Err(Error::InvalidCheckpoint);
    }
    match (b.origin, &b.worktree_admin) {
        (FolderOrigin::ExistingGitWorktree, Some(admin)) if admin.is_absolute() => {
            let common = worktree_common(admin)?;
            if overlaps(common, &b.root) || overlaps(common, &b.control) {
                return Err(Error::InvalidCheckpoint);
            }
        }
        (FolderOrigin::Folder | FolderOrigin::ExistingGit, None) => {}
        _ => return Err(Error::InvalidCheckpoint),
    }
    Ok(())
}

pub struct FolderBindings {
    directory: PathBuf,
    registry: Registry,
    _lock: File,
}

impl FolderBindings {
    /// Registry directory is private and separate from every bound root/control.
    /// The caller must enforce F01 owner/catalog authority; IDs are not credentials.
    pub fn open(directory: &Path) -> Result<Self> {
        Self::open_inner(directory,true)
    }

    /// Existing registry lease only. Never creates a missing lock file.
    pub fn open_existing(directory:&Path)->Result<Self>{
        Self::open_inner(directory,false)
    }

    fn open_inner(directory:&Path,create:bool)->Result<Self>{
        let directory = private_dir(directory)?;
        let lock_path = directory.join("folder-bindings.lock");
        let lock = match if create {
            OpenOptions::new().read(true).write(true).create_new(true).open(&lock_path)
        }else{
            // Use the existing-file branch below, including path checks.
            Err(io::Error::from(io::ErrorKind::AlreadyExists))
        } {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                let meta = fs::symlink_metadata(&lock_path)?;
                plain(&meta)?;
                if !meta.is_file() {
                    return Err(Error::UnsafePath);
                }
                OpenOptions::new().read(true).write(true).open(&lock_path)?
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
        let path = directory.join("folder-bindings.json");
        let registry = match read_bounded(&path, MAX_REGISTRY) {
            Ok(bytes) => serde_json::from_slice::<Registry>(&bytes)?,
            Err(Error::Io(e)) if e.kind() == io::ErrorKind::NotFound => Registry {
                version: 1,
                bindings: BTreeMap::new(),
            },
            Err(e) => return Err(e),
        };
        let store = Self {
            directory,
            registry,
            _lock: lock,
        };
        store.validate_registry()?;
        Ok(store)
    }

    fn validate_registry(&self) -> Result<()> {
        if self.registry.version != 1 || self.registry.bindings.len() > MAX_BINDINGS {
            return Err(Error::InvalidCheckpoint);
        }
        let mut paths: Vec<&Path> = vec![&self.directory];
        for (id, binding) in &self.registry.bindings {
            validate_binding(id, binding)?;
            for p in [&binding.root, &binding.control] {
                if paths.iter().any(|other| overlaps(p, other)) {
                    return Err(Error::Conflict);
                }
                paths.push(p);
            }
        }
        // Administrative metadata may live inside another project's root,
        // but never inside a writable control directory or the registry.
        for binding in self.registry.bindings.values() {
            if let Some(admin) = &binding.worktree_admin {
                let common = worktree_common(admin)?;
                if overlaps(common, &self.directory)
                    || self
                        .registry
                        .bindings
                        .values()
                        .any(|b| overlaps(common, &b.control) || b.root.starts_with(common))
                    || self.registry.bindings.values().any(|b| {
                        b.project_id != binding.project_id
                            && b.worktree_admin
                                .as_ref()
                                .is_some_and(|p| overlaps(admin, p))
                    })
                {
                    return Err(Error::Conflict);
                }
            }
        }
        Ok(())
    }

    fn registry_sha256(&self) -> Result<String> {
        Ok(digest(&serde_json::to_vec(&self.registry)?))
    }

    pub fn list(&self) -> Vec<FolderBinding> {
        self.registry.bindings.values().cloned().collect()
    }

    pub fn get(&self, project: &str) -> Result<&FolderBinding> {
        self.registry
            .bindings
            .get(project)
            .ok_or(Error::Unsupported)
    }

    /// Does not create project directories or mutate the source.
    pub fn review(
        &self,
        workspace: &str,
        project: &str,
        root: &Path,
        control: &Path,
        origin: FolderOrigin,
    ) -> Result<BindingReview> {
        self.review_inner(workspace, project, root, control, origin, None)
    }

    /// The caller explicitly selects the metadata directory; the .git
    /// marker is never used to discover or authorize its location.
    pub fn review_worktree(
        &self,
        workspace: &str,
        project: &str,
        root: &Path,
        control: &Path,
        admin: &Path,
    ) -> Result<BindingReview> {
        self.review_inner(
            workspace,
            project,
            root,
            control,
            FolderOrigin::ExistingGitWorktree,
            Some(admin),
        )
    }

    fn review_inner(
        &self,
        workspace: &str,
        project: &str,
        root: &Path,
        control: &Path,
        origin: FolderOrigin,
        admin: Option<&Path>,
    ) -> Result<BindingReview> {
        if !valid_id(workspace) || !valid_id(project) {
            return Err(Error::Unsupported);
        }
        if self.registry.bindings.contains_key(project) {
            return Err(Error::Conflict);
        }
        if self.registry.bindings.len() >= MAX_BINDINGS {
            return Err(Error::Limit);
        }
        let root = private_dir(root)?;
        let control = private_dir(control)?;
        self.protect_pending_restore(&root, &control)?;
        if overlaps(&root, &control)
            || overlaps(&root, &self.directory)
            || overlaps(&control, &self.directory)
        {
            return Err(Error::Conflict);
        }
        for b in self.registry.bindings.values() {
            for a in [&root, &control] {
                for p in [&b.root, &b.control] {
                    if overlaps(a, p) {
                        return Err(Error::Conflict);
                    }
                }
            }
        }
        let worktree_admin = admin.map(private_dir).transpose()?;
        for existing in self.registry.bindings.values() {
            if let Some(admin) = &existing.worktree_admin {
                let common = worktree_common(admin)?;
                if overlaps(common, &control) || root.starts_with(common) {
                    return Err(Error::Conflict);
                }
            }
        }
        let git = match (origin, &worktree_admin) {
            (FolderOrigin::Folder, None) => None,
            (FolderOrigin::ExistingGit, None) => Some(inspect_git_root(&root)?),
            (FolderOrigin::ExistingGitWorktree, Some(admin)) => {
                let common = worktree_common(admin)?;
                if overlaps(common, &control)
                    || overlaps(common, &self.directory)
                    || self.registry.bindings.values().any(|b| {
                        overlaps(common, &b.control)
                            || b.root.starts_with(common)
                            || b.worktree_admin
                                .as_ref()
                                .is_some_and(|p| overlaps(admin, p))
                    })
                {
                    return Err(Error::Conflict);
                }
                Some(inspect_git_worktree(&root, admin)?)
            }
            _ => return Err(Error::Unsupported),
        };
        let binding = FolderBinding {
            workspace_id: workspace.to_owned(),
            project_id: project.to_owned(),
            root_sha256: root_hash(&root),
            root,
            control,
            origin,
            worktree_admin,
        };
        let registry_sha256 = self.registry_sha256()?;
        let approval = digest(&serde_json::to_vec(&(
            "rust-ai-folder-binding-v1",
            &binding,
            &git,
            &registry_sha256,
        ))?);
        Ok(BindingReview {
            binding,
            git,
            registry_sha256,
            approval,
        })
    }

    /// Review a detached worktree creation without creating any files.
    /// Source must be an existing standard Git binding in the same workspace.
    /// Limit to a new sibling/independent destination and deterministic admin
    /// basename, so Git cannot silently choose another registration.
    pub fn review_worktree_creation(
        &self,
        request: &WorktreeCreateRequest,
    ) -> Result<WorktreeCreateReview> {
        // A single outstanding intent serializes creation in this local
        // registry. An interrupted attempt is not automatically replayed.
        absent(&self.directory.join(INTENT_FILE))?;
        absent(&self.directory.join(remote::CLONE_INTENT))?;
        absent(&self.directory.join(restore::RESTORE_INTENT))?;
        if !valid_id(&request.workspace_id)
            || !valid_id(&request.project_id)
            || !commit_oid_valid(&request.commit_oid)
            || !request.destination.is_absolute()
        {
            return Err(Error::Unsupported);
        }
        if self.registry.bindings.contains_key(&request.project_id) {
            return Err(Error::Conflict);
        }
        if self.registry.bindings.len() >= MAX_BINDINGS {
            return Err(Error::Limit);
        }
        let source = self.get(&request.source_project_id)?;
        if source.workspace_id != request.workspace_id || source.origin != FolderOrigin::ExistingGit
        {
            return Err(Error::Conflict);
        }
        if private_dir(&source.root)? != source.root {
            return Err(Error::UnsafePath);
        }
        let source_head = inspect_git_root(&source.root)?.head;
        let parent = private_dir(request.destination.parent().ok_or(Error::UnsafePath)?)?;
        let name = request
            .destination
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or(Error::UnsafePath)?;
        // Restrict Git's generated admin name to a portable, unambiguous
        // basename. No option-like names, punctuation, or device aliases.
        if !valid_id(name) || name.starts_with('-') {
            return Err(Error::UnsafePath);
        }
        super::segments(name)?;
        let destination = parent.join(name);
        let control = private_dir(&request.control)?;
        let common = private_dir(&source.root.join(".git"))?;
        let worktrees = common.join("worktrees");
        match fs::symlink_metadata(&worktrees) {
            Ok(meta) => {
                plain(&meta)?;
                if !meta.is_dir() {
                    return Err(Error::UnsafePath);
                }
                private_dir(&worktrees)?;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let expected_admin = worktrees.join(name);
        absent(&destination)?;
        absent(&expected_admin)?;
        if overlaps(&destination, &control)
            || overlaps(&destination, &self.directory)
            || overlaps(&control, &self.directory)
            || overlaps(&control, &common)
        {
            return Err(Error::Conflict);
        }
        for binding in self.registry.bindings.values() {
            for target in [&destination, &control] {
                if overlaps(target, &binding.root) || overlaps(target, &binding.control) {
                    return Err(Error::Conflict);
                }
                if let Some(admin) = &binding.worktree_admin {
                    if overlaps(target, worktree_common(admin)?) {
                        return Err(Error::Conflict);
                    }
                }
            }
        }
        let request = WorktreeCreateRequest {
            destination,
            control,
            ..request.clone()
        };
        let registry_sha256 = self.registry_sha256()?;
        let approval = digest(&serde_json::to_vec(&(
            "rust-ai-worktree-create-v1",
            &request,
            &source.root,
            &source_head,
            &expected_admin,
            &registry_sha256,
        ))?);
        Ok(WorktreeCreateReview {
            request,
            source_root: source.root.clone(),
            source_head,
            expected_admin,
            registry_sha256,
            approval,
        })
    }

    /// The caller supplies a trusted, authorized host. Review is not authority.
    /// On any uncertain effect, no automatic cleanup or retry is performed.
    /// Verify the actual worktree before publishing the local binding.
    pub fn create_worktree(
        &mut self,
        review: &WorktreeCreateReview,
        confirmed: bool,
        creator: &mut impl WorktreeCreator,
    ) -> Result<FolderBinding> {
        if !confirmed || self.review_worktree_creation(&review.request)? != *review {
            return Err(Error::Conflict);
        }
        self.publish_worktree_intent(review)?;
        creator.create_detached(review)?;
        let request = &review.request;
        if private_dir(&request.destination)? != request.destination
            || private_dir(&review.expected_admin)? != review.expected_admin
            || inspect_git_root(&review.source_root)?.head != review.source_head
        {
            return Err(Error::Conflict);
        }
        let binding_review = self.review_worktree(
            &request.workspace_id,
            &request.project_id,
            &request.destination,
            &request.control,
            &review.expected_admin,
        )?;
        let expected = GitHead::Detached {
            oid: request.commit_oid.clone(),
        };
        if binding_review.git.as_ref().map(|g| &g.head) != Some(&expected)
            || binding_review.registry_sha256 != review.registry_sha256
        {
            return Err(Error::Conflict);
        }
        let binding = self.register(&binding_review, true)?;
        self.clear_worktree_intent(review)?;
        Ok(binding)
    }

    fn publish_worktree_intent(&self, review: &WorktreeCreateReview) -> Result<()> {
        let bytes = serde_json::to_vec(&WorktreeIntent {
            version: 1,
            review: review.clone(),
        })?;
        if bytes.len() > MAX_INTENT {
            return Err(Error::Limit);
        }
        let mut stage = tempfile::NamedTempFile::new_in(&self.directory)?;
        stage.write_all(&bytes)?;
        stage.as_file().sync_all()?;
        stage
            .persist_noclobber(self.directory.join(INTENT_FILE))
            .map_err(|e| e.error)?;
        sync_directory(&self.directory)
    }

    fn read_worktree_intent(&self) -> Result<WorktreeCreateReview> {
        let bytes = read_bounded(&self.directory.join(INTENT_FILE), MAX_INTENT)?;
        let intent: WorktreeIntent = serde_json::from_slice(&bytes)?;
        if intent.version != 1
            || !valid_hash(&intent.review.registry_sha256)
            || !commit_oid_valid(&intent.review.request.commit_oid)
            || creation_approval(&intent.review)? != intent.review.approval
        {
            return Err(Error::InvalidCheckpoint);
        }
        Ok(intent.review)
    }

    fn clear_worktree_intent(&self, expected: &WorktreeCreateReview) -> Result<()> {
        if self.read_worktree_intent()? != *expected {
            return Err(Error::Conflict);
        }
        fs::remove_file(self.directory.join(INTENT_FILE))?;
        sync_directory(&self.directory)
    }

    /// Review the durable intention, never discover arbitrary Git paths.
    /// No state here establishes host quiescence or a successful checkout.
    pub fn review_worktree_recovery(&self) -> Result<WorktreeRecoveryReview> {
        let creation = self.read_worktree_intent()?;
        let r = &creation.request;
        let source = self.get(&r.source_project_id)?;
        if source.origin != FolderOrigin::ExistingGit
            || source.workspace_id != r.workspace_id
            || source.root != creation.source_root
            || private_dir(&source.root)? != source.root
            || inspect_git_root(&source.root)?.head != creation.source_head
        {
            return Err(Error::Conflict);
        }
        let parent = private_dir(r.destination.parent().ok_or(Error::UnsafePath)?)?;
        let name = r
            .destination
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or(Error::UnsafePath)?;
        if !valid_id(name) || name.starts_with('-') {
            return Err(Error::UnsafePath);
        }
        super::segments(name)?;
        let common = private_dir(&source.root.join(".git"))?;
        if parent.join(name) != r.destination
            || common.join("worktrees").join(name) != creation.expected_admin
            || private_dir(&r.control)? != r.control
        {
            return Err(Error::Conflict);
        }
        let worktrees = common.join("worktrees");
        // Even a missing final admin must not hide a symlink ancestor.
        directory_present(&worktrees)?;
        let has_root = directory_present(&r.destination)?;
        let has_admin = directory_present(&creation.expected_admin)?;
        let state = match (has_root, has_admin) {
            (false, false) if self.get(&r.project_id).is_err() => {
                WorktreeRecoveryState::NoArtifacts
            }
            (true, false) | (false, true) if self.get(&r.project_id).is_err() => {
                WorktreeRecoveryState::Partial
            }
            (true, true) => {
                let git = inspect_git_worktree(&r.destination, &creation.expected_admin)?;
                let expected = GitHead::Detached {
                    oid: r.commit_oid.clone(),
                };
                if git.head != expected {
                    return Err(Error::Conflict);
                }
                if let Ok(existing) = self.get(&r.project_id) {
                    if existing.workspace_id != r.workspace_id
                        || existing.root != r.destination
                        || existing.control != r.control
                        || existing.origin != FolderOrigin::ExistingGitWorktree
                        || existing.worktree_admin.as_ref() != Some(&creation.expected_admin)
                    {
                        return Err(Error::Conflict);
                    }
                    WorktreeRecoveryState::AlreadyRegistered
                } else {
                    self.review_worktree(
                        &r.workspace_id,
                        &r.project_id,
                        &r.destination,
                        &r.control,
                        &creation.expected_admin,
                    )?;
                    WorktreeRecoveryState::ReadyToAdopt
                }
            }
            _ => return Err(Error::Conflict),
        };
        let registry_sha256 = self.registry_sha256()?;
        let approval = digest(&serde_json::to_vec(&(
            "rust-ai-worktree-recovery-v1",
            &creation,
            state,
            &registry_sha256,
        ))?);
        Ok(WorktreeRecoveryReview {
            creation,
            state,
            registry_sha256,
            approval,
        })
    }

    /// Explicitly adopt a verified result, acknowledge an already-published
    /// binding, or abandon an intent with no artifacts. Partial results
    /// require manual repair. Never delete or modify Git/worktree contents.
    pub fn recover_worktree(
        &mut self,
        review: &WorktreeRecoveryReview,
        confirmed: bool,
        authority: &mut impl WorktreeRecoveryAuthority,
    ) -> Result<Option<FolderBinding>> {
        if !confirmed
            || self.review_worktree_recovery()? != *review
            || review.state == WorktreeRecoveryState::Partial
        {
            return Err(Error::Conflict);
        }
        authority.verify_quiescent(review)?;
        if self.review_worktree_recovery()? != *review {
            return Err(Error::Conflict);
        }
        let r = &review.creation.request;
        let binding = match review.state {
            WorktreeRecoveryState::NoArtifacts => None,
            WorktreeRecoveryState::AlreadyRegistered => Some(self.get(&r.project_id)?.clone()),
            WorktreeRecoveryState::ReadyToAdopt => {
                let fresh = self.review_worktree(
                    &r.workspace_id,
                    &r.project_id,
                    &r.destination,
                    &r.control,
                    &review.creation.expected_admin,
                )?;
                if fresh.git.as_ref().map(|g| &g.head)
                    != Some(&GitHead::Detached {
                        oid: r.commit_oid.clone(),
                    })
                {
                    return Err(Error::Conflict);
                }
                Some(self.register(&fresh, true)?)
            }
            WorktreeRecoveryState::Partial => return Err(Error::Conflict),
        };
        self.clear_worktree_intent(&review.creation)?;
        Ok(binding)
    }

    fn persist(&mut self, next: Registry) -> Result<()> {
        let bytes = serde_json::to_vec(&next)?;
        if bytes.len() > MAX_REGISTRY {
            return Err(Error::Limit);
        }
        let mut stage = tempfile::NamedTempFile::new_in(&self.directory)?;
        stage.write_all(&bytes)?;
        stage.as_file().sync_all()?;
        let path = self.directory.join("folder-bindings.json");
        match fs::symlink_metadata(&path) {
            Ok(meta) => {
                plain(&meta)?;
                if !meta.is_file() {
                    return Err(Error::UnsafePath);
                }
                let on_disk: Registry =
                    serde_json::from_slice(&read_bounded(&path, MAX_REGISTRY)?)?;
                if serde_json::to_vec(&on_disk)? != serde_json::to_vec(&self.registry)? {
                    return Err(Error::Conflict);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound && self.registry.bindings.is_empty() => {}
            Err(e) => return Err(e.into()),
        }
        stage.persist(&path).map_err(|e| e.error)?;
        // Once rename succeeds, memory follows the new state even if sync fails.
        self.registry = next;
        sync_directory(&self.directory)
    }

    pub fn register(&mut self, review: &BindingReview, confirmed: bool) -> Result<FolderBinding> {
        if !confirmed {
            return Err(Error::Conflict);
        }
        let b = &review.binding;
        let fresh = self.review_inner(
            &b.workspace_id,
            &b.project_id,
            &b.root,
            &b.control,
            b.origin,
            b.worktree_admin.as_deref(),
        )?;
        if fresh != *review {
            return Err(Error::Conflict);
        }
        let mut bindings = self.registry.bindings.clone();
        bindings.insert(b.project_id.clone(), b.clone());
        self.persist(Registry {
            version: 1,
            bindings,
        })?;
        Ok(b.clone())
    }

    /// Reopen only an explicitly selected live catalog identity; the caller
    /// must first check the authoritative owner/project state in F01.
    pub fn reopen(
        &self,
        workspace: &str,
        project: &str,
        sessions: &mut ProjectSessions,
    ) -> Result<ProjectView> {
        let b = self.get(project)?;
        if b.workspace_id != workspace {
            return Err(Error::Conflict);
        }
        if private_dir(&b.root)? != b.root || private_dir(&b.control)? != b.control {
            return Err(Error::UnsafePath);
        }
        match b.origin {
            FolderOrigin::Folder => {}
            FolderOrigin::ExistingGit => {
                inspect_git_root(&b.root)?;
            }
            FolderOrigin::ExistingGitWorktree => {
                let admin = b
                    .worktree_admin
                    .as_deref()
                    .ok_or(Error::InvalidCheckpoint)?;
                if private_dir(admin)? != admin {
                    return Err(Error::UnsafePath);
                }
                inspect_git_worktree(&b.root, admin)?;
            }
        }
        sessions.open_folder(project, &b.root, &b.control)
    }

    /// Remove only the local binding, never the source, Git data or catalog ID.
    /// Caller must close the project first and check lifecycle authority.
    pub fn detach(
        &mut self,
        project: &str,
        expected_registry: &str,
        sessions: &ProjectSessions,
        confirmed: bool,
    ) -> Result<()> {
        if !confirmed
            || self.registry_sha256()? != expected_registry
            || sessions.project(project).is_ok()
        {
            return Err(Error::Conflict);
        }
        self.get(project)?;
        let mut bindings = self.registry.bindings.clone();
        bindings.remove(project);
        self.persist(Registry {
            version: 1,
            bindings,
        })
    }

    /// Strict read-side check for product admission. Do not open an editor,
    /// create a workspace lock or recover outstanding operations here.
    pub fn revalidate_registered(&self,workspace:&str,project:&str)->Result<FolderBinding>{
        self.require_quiescent()?;
        self.validate_registry()?;
        let bytes=read_bounded(&self.directory.join("folder-bindings.json"),MAX_REGISTRY)?;
        let disk:Registry=serde_json::from_slice(&bytes)?;
        if serde_json::to_vec(&disk)?!=serde_json::to_vec(&self.registry)?{return Err(Error::Conflict);}
        let b=self.get(project)?;
        if b.workspace_id!=workspace||private_dir(&b.root)?!=b.root||private_dir(&b.control)?!=b.control{
            return Err(Error::UnsafePath);
        }
        match b.origin{
            FolderOrigin::Folder=>{},
            FolderOrigin::ExistingGit=>{inspect_git_root(&b.root)?;},
            FolderOrigin::ExistingGitWorktree=>{
                let admin=b.worktree_admin.as_deref().ok_or(Error::InvalidCheckpoint)?;
                if private_dir(admin)?!=admin{return Err(Error::UnsafePath);}
                inspect_git_worktree(&b.root,admin)?;
            }
        }
        Ok(b.clone())
    }
    /// Block all product attachment while a workspace mutation is unresolved.
    pub fn require_quiescent(&self)->Result<()>{
        for name in [INTENT_FILE,remote::CLONE_INTENT,restore::RESTORE_INTENT]{
            absent(&self.directory.join(name))?;
        }
        Ok(())
    }
    pub fn revision(&self) -> Result<String> {
        self.registry_sha256()
    }
}
