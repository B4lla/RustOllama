//! Opt-in local retention for a trusted private, quiescent directory.
//! Raw bytes can contain secrets. Never enable automatically or put this
//! directory in a workspace, backup/export, or model-visible path.
//! Not production CAS: no encryption, ACL enforcement on Windows, concurrent
//! writer safety, authenticated manifests or automatic cleanup.
use crate::Harness;
use crate::journal::{Identity, Recovery};
use crate::resilience::{Artifact, Effect, MAX_ARTIFACT_BYTES, ReceiptState};
use crate::session::ToolOutput;
use crate::tools::digest;
use ai_domain::EvidenceId;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

pub const MAX_RETAINED_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_RETAINED_FILES: usize = 2048;
const SCOPE_FILE: &str = "scope.json";

#[derive(Debug)]
pub enum ArtifactError {
    Io(io::Error),
    UnsafePath,
    Scope,
    Capacity,
    Integrity,
    MissingReceipt,
    Duplicate,
}
impl From<io::Error> for ArtifactError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
type Result<T> = std::result::Result<T, ArtifactError>;

pub(crate) fn identity(h: &Harness) -> Identity {
    Identity {
        run: h.run.as_str().to_owned(),
        owner: h.scope.owner.as_str().to_owned(),
        workspace: h.scope.workspace.as_str().to_owned(),
        project: h.scope.project.as_ref().map(|id| id.as_str().to_owned()),
        conversation: h
            .scope
            .conversation
            .as_ref()
            .map(|id| id.as_str().to_owned()),
    }
}
fn valid_identity(i: &Identity) -> bool {
    let valid = |s: &str| {
        !s.is_empty()
            && s.len() <= 128
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    };
    valid(&i.run)
        && valid(&i.owner)
        && valid(&i.workspace)
        && i.project.as_deref().is_none_or(valid)
        && i.conversation.as_deref().is_none_or(valid)
}
fn hex(bytes: [u8; 32]) -> String {
    use std::fmt::Write as _;
    let mut result = String::with_capacity(64);
    for b in bytes {
        let _ = write!(&mut result, "{b:02x}");
    }
    result
}
fn checked_dir(path: &Path) -> Result<PathBuf> {
    if !path.is_absolute()
        || path.components().any(|c| {
            matches!(
                c,
                std::path::Component::ParentDir | std::path::Component::CurDir
            )
        })
    {
        return Err(ArtifactError::UnsafePath);
    }
    for p in path.ancestors().filter(|p| !p.as_os_str().is_empty()) {
        let m = fs::symlink_metadata(p)?;
        if !m.is_dir() || m.file_type().is_symlink() {
            return Err(ArtifactError::UnsafePath);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if m.file_attributes() & 0x400 != 0 {
                return Err(ArtifactError::UnsafePath);
            }
        }
    }
    let dir = fs::canonicalize(path)?;
    if dir.parent().is_none() {
        return Err(ArtifactError::UnsafePath);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if dir.metadata()?.permissions().mode() & 0o077 != 0 {
            return Err(ArtifactError::UnsafePath);
        }
    }
    Ok(dir)
}
fn plain_file(path: &Path) -> Result<u64> {
    let m = fs::symlink_metadata(path)?;
    if !m.is_file() || m.file_type().is_symlink() {
        return Err(ArtifactError::UnsafePath);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return Err(ArtifactError::UnsafePath);
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if m.nlink() != 1 || m.permissions().mode() & 0o077 != 0 {
            return Err(ArtifactError::UnsafePath);
        }
    }
    Ok(m.len())
}
fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = match opts.open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Err(ArtifactError::Duplicate),
        Err(e) => return Err(e.into()),
    };
    f.write_all(bytes)?;
    f.sync_all()?;
    Ok(())
}
fn read_checked(path: &Path, limit: usize) -> Result<Vec<u8>> {
    if plain_file(path)? > limit as u64 {
        return Err(ArtifactError::Capacity);
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(ArtifactError::Capacity);
    }
    Ok(bytes)
}
fn sync_dir(path: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

pub struct ArtifactStore {
    root: PathBuf,
    scope: Identity,
    used_bytes: usize,
    used_files: usize,
}
impl ArtifactStore {
    /// Explicit opt-in; directory must be empty, private and exclusively
    /// controlled by the trusted host for this run. No model-supplied path.
    /// On Windows caller must establish ACL and lease independently.
    pub fn create(root: &Path, scope: Identity) -> Result<Self> {
        if !valid_identity(&scope) {
            return Err(ArtifactError::Scope);
        }
        let root = checked_dir(root)?;
        if fs::read_dir(&root)?.next().is_some() {
            return Err(ArtifactError::Duplicate);
        }
        let encoded = serde_json::to_vec(&scope).map_err(|_| ArtifactError::Integrity)?;
        write_new(&root.join(SCOPE_FILE), &encoded)?;
        sync_dir(&root)?;
        Ok(Self {
            root,
            scope,
            used_bytes: 0,
            used_files: 0,
        })
    }

    /// Read/recover only for the expected scope. No repair, deletion, or
    /// reclamation; a malformed directory fails closed. Host owns the lease.
    pub fn open(root: &Path, expected: Identity) -> Result<Self> {
        if !valid_identity(&expected) {
            return Err(ArtifactError::Scope);
        }
        let root = checked_dir(root)?;
        let bytes = read_checked(&root.join(SCOPE_FILE), 4096)?;
        let scope: Identity =
            serde_json::from_slice(&bytes).map_err(|_| ArtifactError::Integrity)?;
        if scope != expected {
            return Err(ArtifactError::Scope);
        }
        let mut used_bytes = 0usize;
        let mut used_files = 0usize;
        for entry in fs::read_dir(&root)? {
            let entry = entry?;
            let name = entry.file_name();
            if name == SCOPE_FILE {
                continue;
            }
            let name = name.to_str().ok_or(ArtifactError::Integrity)?;
            let Some(stem) = name.strip_suffix(".blob") else {
                return Err(ArtifactError::Integrity);
            };
            if stem.len() != 66
                || !stem.as_bytes()[..64]
                    .iter()
                    .all(|b| b.is_ascii_digit() || matches!(*b, b'a'..=b'f'))
                || !matches!(&stem.as_bytes()[64..], b"-0" | b"-1")
            {
                return Err(ArtifactError::Integrity);
            }
            let len =
                usize::try_from(plain_file(&entry.path())?).map_err(|_| ArtifactError::Capacity)?;
            if len > MAX_ARTIFACT_BYTES {
                return Err(ArtifactError::Capacity);
            }
            used_files += 1;
            used_bytes = used_bytes.checked_add(len).ok_or(ArtifactError::Capacity)?;
            if used_files > MAX_RETAINED_FILES || used_bytes > MAX_RETAINED_BYTES {
                return Err(ArtifactError::Capacity);
            }
        }
        Ok(Self {
            root,
            scope,
            used_bytes,
            used_files,
        })
    }

    fn path(&self, evidence: &EvidenceId, index: usize) -> Result<PathBuf> {
        if index > 1 {
            return Err(ArtifactError::MissingReceipt);
        }
        Ok(self.root.join(format!(
            "{}-{index}.blob",
            hex(digest(evidence.as_str().as_bytes()))
        )))
    }
    fn check_scope(&self, expected: &Identity) -> Result<()> {
        if &self.scope != expected {
            return Err(ArtifactError::Scope);
        }
        Ok(())
    }

    pub(crate) fn retain(
        &mut self,
        expected: &Identity,
        evidence: &EvidenceId,
        output: &ToolOutput,
    ) -> Result<()> {
        self.check_scope(expected)?;
        let parts: Vec<&[u8]> = match output {
            ToolOutput::Read(b) | ToolOutput::Search(b) => vec![b],
            ToolOutput::Replace { before, after } => vec![before, after],
            ToolOutput::Create { after, .. } => vec![after],
            ToolOutput::Test { report, .. }
            | ToolOutput::Command { report, .. }
            | ToolOutput::GitInspect { report, .. }
            | ToolOutput::GitMutation { report, .. } => vec![report],
            _ => vec![],
        };
        let mut sum = 0usize;
        for part in &parts {
            if part.len() > MAX_ARTIFACT_BYTES {
                return Err(ArtifactError::Capacity);
            }
            sum = sum.checked_add(part.len()).ok_or(ArtifactError::Capacity)?;
        }
        if sum > MAX_RETAINED_BYTES - self.used_bytes
            || parts.len() > MAX_RETAINED_FILES - self.used_files
        {
            return Err(ArtifactError::Capacity);
        }
        for (i, part) in parts.iter().enumerate() {
            // Charge the slot before attempting I/O: an uncertain partial
            // write may occupy space; never reclaim on this execution path.
            let path = self.path(evidence, i)?;
            self.used_bytes += part.len();
            self.used_files += 1;
            write_new(&path, part)?;
        }
        if !parts.is_empty() {
            sync_dir(&self.root)?;
        }
        Ok(())
    }

    fn load(
        &self,
        evidence: &EvidenceId,
        index: usize,
        hash: [u8; 32],
        size: usize,
    ) -> Result<Vec<u8>> {
        if size > MAX_ARTIFACT_BYTES {
            return Err(ArtifactError::Integrity);
        }
        let bytes = read_checked(&self.path(evidence, index)?, size)?;
        if bytes.len() != size || digest(&bytes) != hash {
            return Err(ArtifactError::Integrity);
        }
        Ok(bytes)
    }

    pub(crate) fn load_live(
        &self,
        h: &Harness,
        evidence: &EvidenceId,
        index: usize,
    ) -> Result<Vec<u8>> {
        self.check_scope(&identity(h))?;
        let r = h
            .receipts()
            .iter()
            .find(|r| &r.evidence == evidence && r.state == ReceiptState::Success)
            .ok_or(ArtifactError::MissingReceipt)?;
        let a = match &r.effect {
            Effect::Read(a) | Effect::Search(a) if index == 0 => *a,
            Effect::Replace { before, after } => match index {
                0 => *before,
                1 => *after,
                _ => return Err(ArtifactError::MissingReceipt),
            },
            Effect::Create { after, .. } if index == 0 => *after,
            Effect::Test { report, .. }
            | Effect::Command { report, .. }
            | Effect::GitInspect { report, .. }
            | Effect::GitMutation { report, .. }
                if index == 0 =>
            {
                *report
            }
            _ => return Err(ArtifactError::MissingReceipt),
        };
        self.load_artifact(evidence, index, a)
    }
    fn load_artifact(&self, evidence: &EvidenceId, index: usize, a: Artifact) -> Result<Vec<u8>> {
        self.load(evidence, index, a.sha256(), a.bytes())
    }

    /// The caller must pass a recovery obtained from the verified journal and
    /// authorize reading this exact historical scope. A checksum is not auth.
    pub fn load_recovered(
        &self,
        recovery: &Recovery,
        evidence: &EvidenceId,
        index: usize,
    ) -> Result<Vec<u8>> {
        self.check_scope(&recovery.last.identity)?;
        let r = recovery
            .records
            .iter()
            .filter_map(|r| r.receipt.as_ref())
            .find(|r| r.evidence == evidence.as_str() && r.result == "success")
            .ok_or(ArtifactError::MissingReceipt)?;
        let hash = *r.hashes.get(index).ok_or(ArtifactError::MissingReceipt)?;
        let size = *r.bytes.get(index).ok_or(ArtifactError::Integrity)?;
        self.load(evidence, index, hash, size)
    }
}
