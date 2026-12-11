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
    let bytes = read_bounded(&git.join("HEAD"), MAX_HEAD)?;
    let text = std::str::from_utf8(&bytes).map_err(|_| Error::Unsupported)?;
    let line = text.strip_suffix("\n").unwrap_or(text);
    let line = line.strip_suffix("\r").unwrap_or(line);
    if line.contains(['\n', '\r', '\0']) {
        return Err(Error::Unsupported);
    }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FolderOrigin {
    Folder,
    ExistingGit,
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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BindingReview {
    pub binding: FolderBinding,
    pub git: Option<GitRoot>,
    pub registry_sha256: String,
    pub approval: String,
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
        let directory = private_dir(directory)?;
        let lock_path = directory.join("folder-bindings.lock");
        let lock = match OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&lock_path)
        {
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
        let git = match origin {
            FolderOrigin::Folder => None,
            FolderOrigin::ExistingGit => Some(inspect_git_root(&root)?),
        };
        let binding = FolderBinding {
            workspace_id: workspace.to_owned(),
            project_id: project.to_owned(),
            root_sha256: root_hash(&root),
            root,
            control,
            origin,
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
        let fresh = self.review(
            &b.workspace_id,
            &b.project_id,
            &b.root,
            &b.control,
            b.origin,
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
        if b.origin == FolderOrigin::ExistingGit {
            inspect_git_root(&b.root)?;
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

    pub fn revision(&self) -> Result<String> {
        self.registry_sha256()
    }
}
