//! Explicit, bounded local connector artifact staging. Never extract archives,
//! run installers, execute scripts, resolve dependencies, download or delete
//! existing artifacts. Trusted host must enforce private ACL and sandbox.
use crate::{
    Action, Approval, Decision, Policy, Request, Scope,
    marketplace_catalog::{Channel, Entry, entry_digest},
};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};
pub type Hash = [u8; 32];
const MAX_BYTES: u64 = 256 * 1024 * 1024;
const MAX_TTL: u64 = 300_000;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Denied,
    Stale,
    Capacity,
    Io,
    Cancelled,
    Expired,
}
fn hex(h: Hash) -> String {
    h.iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join("")
}
fn field(h: &mut Sha256, b: &[u8]) {
    h.update((b.len() as u64).to_le_bytes());
    h.update(b);
}
fn checked(path: &Path, dir: bool) -> Result<PathBuf, Error> {
    if !path.is_absolute() {
        return Err(Error::Invalid);
    }
    for (i, p) in path
        .ancestors()
        .filter(|p| !p.as_os_str().is_empty())
        .enumerate()
    {
        let m = fs::symlink_metadata(p).map_err(|_| Error::Io)?;
        if m.file_type().is_symlink()
            || if i == 0 && !dir {
                !m.is_file()
            } else {
                !m.is_dir()
            }
        {
            return Err(Error::Invalid);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if m.file_attributes() & 0x400 != 0 {
                return Err(Error::Invalid);
            }
        }
    }
    let p = fs::canonicalize(path).map_err(|_| Error::Io)?;
    if p.parent().is_none() || p.to_str().is_none() {
        return Err(Error::Invalid);
    }
    Ok(p)
}
fn verify_private_root(path: &Path) -> Result<PathBuf, Error> {
    let p = checked(path, true)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if fs::metadata(&p)
            .map_err(|_| Error::Io)?
            .permissions()
            .mode()
            & 0o077
            != 0
        {
            return Err(Error::Denied);
        }
    }
    Ok(p)
}
fn stream(
    input: &mut File,
    mut output: Option<&mut File>,
    max: u64,
    mut cancelled: impl FnMut() -> bool,
) -> Result<(Hash, u64), Error> {
    let mut h = Sha256::new();
    let mut size = 0u64;
    let mut buf = [0; 65536];
    loop {
        if cancelled() {
            return Err(Error::Cancelled);
        }
        let n = input.read(&mut buf).map_err(|_| Error::Io)?;
        if n == 0 {
            break;
        }
        size = size.checked_add(n as u64).ok_or(Error::Capacity)?;
        if size > max {
            return Err(Error::Capacity);
        }
        h.update(&buf[..n]);
        if let Some(out) = output.as_deref_mut() {
            out.write_all(&buf[..n]).map_err(|_| Error::Io)?;
        }
    }
    if size == 0 {
        return Err(Error::Invalid);
    }
    Ok((h.finalize().into(), size))
}
/// Exact host-verified signature evidence, not a signature verifier.
/// Evidence must cover this exact manifest and artifact, not package name.
pub struct Provenance {
    pub entry: Hash,
    pub artifact: Hash,
    pub signature_evidence: Hash,
    pub publisher_verified: bool,
}
pub struct Plan {
    scope: Scope,
    entry: Hash,
    manifest: Hash,
    artifact: Hash,
    evidence: Hash,
    source: PathBuf,
    root: PathBuf,
    nonce: Hash,
    max: u64,
    request: Request,
}
pub struct Review {
    approval: Approval,
    expires: u64,
}
pub struct Receipt {
    scope: Scope,
    entry: Hash,
    manifest: Hash,
    artifact: Hash,
    evidence: Hash,
    bytes: u64,
    root: PathBuf,
}
impl Receipt {
    pub fn artifact(&self) -> Hash {
        self.artifact
    }
    pub fn bytes(&self) -> u64 {
        self.bytes
    }
    pub fn manifest(&self) -> Hash {
        self.manifest
    }
    pub fn evidence(&self) -> Hash {
        self.evidence
    }
    #[cfg(feature = "signed-package-lab")]
    pub(crate) fn private_source(&self) -> Result<PathBuf, Error> {
        if verify_private_root(&self.root)? != self.root {
            return Err(Error::Stale);
        }
        checked(&self.root.join(hex(self.artifact)), false)
    }
    /// Rehash exact staged file before metadata installation or later use.
    /// This does not authorize execution and cannot substitute sandbox.
    pub fn verify(
        &self,
        scope: &Scope,
        entry: &Entry,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<(), Error> {
        if scope != &self.scope
            || entry_digest(entry).map_err(|_| Error::Invalid)? != self.entry
            || entry.manifest_sha256 != self.manifest
            || entry.artifact_sha256 != Some(self.artifact)
        {
            return Err(Error::Stale);
        }
        if verify_private_root(&self.root)? != self.root {
            return Err(Error::Stale);
        }
        let p = checked(&self.root.join(hex(self.artifact)), false)?;
        let mut f = File::open(p).map_err(|_| Error::Io)?;
        let (h, n) = stream(&mut f, None, self.bytes, &mut cancelled)?;
        if h != self.artifact || n != self.bytes {
            return Err(Error::Stale);
        }
        Ok(())
    }
}
/// Remove only the unique staging filename created by this invocation.
/// A crash may leave staging; no automatic deletion of unknown files.
struct Staging(PathBuf);
impl Drop for Staging {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
impl Plan {
    /// No source bytes read during preparation; host selects file and
    /// supplies verified provenance. Reject paths outside trusted selection.
    pub fn prepare(
        scope: &Scope,
        entry: &Entry,
        provenance: Provenance,
        source: &Path,
        root: &Path,
        nonce: Hash,
        max: u64,
        host_authorized: bool,
    ) -> Result<Self, Error> {
        if !host_authorized || !provenance.publisher_verified || scope.conversation.is_none() {
            return Err(Error::Denied);
        }
        let digest = entry_digest(entry).map_err(|_| Error::Invalid)?;
        if entry.channel != Channel::LocalStdio
            || digest != provenance.entry
            || entry.artifact_sha256 != Some(provenance.artifact)
            || [provenance.artifact, provenance.signature_evidence, nonce].contains(&[0; 32])
            || !(1..=MAX_BYTES).contains(&max)
        {
            return Err(Error::Invalid);
        }
        // Paths checked for shape only here; filesystem access follows approval.
        if !source.is_absolute()
            || !root.is_absolute()
            || source.to_str().is_none()
            || root.to_str().is_none()
        {
            return Err(Error::Invalid);
        }
        let mut h = Sha256::new();
        h.update(b"f17-artifact-stage-v1");
        h.update(digest);
        h.update(entry.manifest_sha256);
        h.update(provenance.artifact);
        h.update(provenance.signature_evidence);
        h.update(nonce);
        h.update(max.to_le_bytes());
        field(&mut h, source.to_str().ok_or(Error::Invalid)?.as_bytes());
        field(&mut h, root.to_str().ok_or(Error::Invalid)?.as_bytes());
        let request = Request {
            scope: scope.clone(),
            action: Action::Install,
            fingerprint: h.finalize().into(),
        };
        Ok(Self {
            scope: scope.clone(),
            entry: digest,
            manifest: entry.manifest_sha256,
            artifact: provenance.artifact,
            evidence: provenance.signature_evidence,
            source: source.into(),
            root: root.into(),
            nonce,
            max,
            request,
        })
    }
    pub fn request(&self) -> &Request {
        &self.request
    }
    pub fn approve(
        &self,
        policy: &Policy,
        now: u64,
        expires: u64,
        confirmed: bool,
    ) -> Result<Review, Error> {
        if !confirmed || policy.decide(&self.request) != Decision::Ask {
            return Err(Error::Denied);
        }
        if expires
            .checked_sub(now)
            .is_none_or(|n| n == 0 || n > MAX_TTL)
        {
            return Err(Error::Expired);
        }
        Ok(Review {
            approval: policy
                .approve(&self.request, now, expires)
                .map_err(|_| Error::Denied)?,
            expires,
        })
    }
    /// Stream to a create_new staging file, sync, then hard-link the verified
    /// bytes under the digest name (no overwrite). Existing object must
    /// independently verify. No cross-filesystem fallback to unsafe copy.
    pub fn execute(
        self,
        review: Review,
        policy: &Policy,
        now: u64,
        mut still_current: impl FnMut() -> bool,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<Receipt, Error> {
        if now >= review.expires {
            return Err(Error::Expired);
        }
        if !still_current() || policy.decide(&self.request) != Decision::Ask {
            return Err(Error::Denied);
        }
        let auth = policy
            .authorize(&self.request, Some(review.approval), now)
            .map_err(|_| Error::Denied)?;
        if !auth.matches(&self.request, now) {
            return Err(Error::Denied);
        }
        let root = verify_private_root(&self.root)?;
        let source = checked(&self.source, false)?;
        if source.starts_with(&root) {
            return Err(Error::Invalid);
        }
        let mut input = File::open(&source).map_err(|_| Error::Io)?;
        let size = input.metadata().map_err(|_| Error::Io)?.len();
        if size == 0 || size > self.max {
            return Err(Error::Capacity);
        }
        let temp = root.join(format!(".stage-{}", hex(self.nonce)));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut output = options.open(&temp).map_err(|_| Error::Io)?;
        let guard = Staging(temp.clone());
        let (actual, bytes) = stream(&mut input, Some(&mut output), self.max, &mut cancelled)?;
        if actual != self.artifact || bytes != size || checked(&self.source, false)? != source {
            return Err(Error::Stale);
        }
        output.sync_all().map_err(|_| Error::Io)?;
        drop(output);
        if cancelled() {
            return Err(Error::Cancelled);
        }
        if !still_current() || verify_private_root(&self.root)? != root {
            return Err(Error::Stale);
        }
        let final_path = root.join(hex(self.artifact));
        match fs::hard_link(&temp, &final_path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let p = checked(&final_path, false)?;
                let mut f = File::open(p).map_err(|_| Error::Io)?;
                let (h, n) = stream(&mut f, None, self.max, &mut cancelled)?;
                if h != self.artifact || n != bytes {
                    return Err(Error::Stale);
                }
            }
            Err(_) => return Err(Error::Io),
        }
        drop(guard);
        // Durable directory sync where supported; no delete of a published
        // object on failure, because it may already be shared by another ref.
        #[cfg(unix)]
        {
            File::open(&root)
                .and_then(|d| d.sync_all())
                .map_err(|_| Error::Io)?;
        }
        if !still_current() {
            return Err(Error::Stale);
        }
        Ok(Receipt {
            scope: self.scope,
            entry: self.entry,
            manifest: self.manifest,
            artifact: self.artifact,
            evidence: self.evidence,
            bytes,
            root,
        })
    }
}
