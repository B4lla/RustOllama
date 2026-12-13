//! F17: inert per-activation deployment and explicit supervisor admission.
//! A capsule is NOT a sandbox. No process spawn, chmod +x, shell, archive,
//! dependency resolution, environment inheritance, tool grant or OS claim.
use crate::{
    Action, Approval, Decision, Policy, Request, Scope,
    installation_journal::Head,
    marketplace_catalog::{self, Channel, Entry},
    signed_package::{InstalledArtifact, Platform, TrustBook},
};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};
pub type Hash = [u8; 32];
const TTL: u64 = 60_000;
const MAX_MEMORY: u64 = 2 * 1024 * 1024 * 1024;
const MAX_OUTPUT: u64 = 16 * 1024 * 1024;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Denied,
    Invalid,
    Stale,
    Expired,
    Capacity,
    Io,
    Cancelled,
    Busy,
    Unknown,
}
type Result<T> = std::result::Result<T, Error>;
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
fn scope_hash(h: &mut Sha256, s: &Scope) {
    for x in [
        s.owner.as_str(),
        s.workspace.as_str(),
        s.project.as_ref().map_or("", |x| x.as_str()),
        s.conversation.as_ref().map_or("", |x| x.as_str()),
    ] {
        field(h, x.as_bytes());
    }
}
fn checked(path: &Path, dir: bool) -> Result<PathBuf> {
    if !path.is_absolute() || path.to_str().is_none() {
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
            return Err(Error::Denied);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if m.file_attributes() & 0x400 != 0 {
                return Err(Error::Denied);
            }
        }
        #[cfg(unix)]
        {
            if i == 0 && !dir {
                use std::os::unix::fs::MetadataExt;
                if m.nlink() != 1 {
                    return Err(Error::Denied);
                }
            }
        }
    }
    let p = fs::canonicalize(path).map_err(|_| Error::Io)?;
    if p.parent().is_none() {
        return Err(Error::Invalid);
    }
    #[cfg(unix)]
    {
        if dir {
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
    }
    Ok(p)
}
fn active(head: &Head, entry: &Entry) -> Result<(u64, u64, u64, Hash)> {
    let digest = marketplace_catalog::entry_digest(entry).map_err(|_| Error::Invalid)?;
    let v = head.active.as_ref().ok_or(Error::Stale)?;
    if head.retired
        || head.installation != entry.key.id
        || head.revision == 0
        || head.activation == 0
        || v.revision == 0
        || v.revision > head.revision
        || v.installed.key != entry.key
        || v.installed.digest != digest
        || v.installed.manifest != entry.manifest_sha256
        || entry.channel != Channel::LocalStdio
    {
        return Err(Error::Stale);
    }
    Ok((head.revision, head.activation, v.revision, digest))
}
fn authorize(request: &Request, policy: &Policy, approval: Approval, now: u64) -> Result<()> {
    if policy.decide(request) != Decision::Ask
        || !policy
            .authorize(request, Some(approval), now)
            .map_err(|_| Error::Denied)?
            .matches(request, now)
    {
        return Err(Error::Denied);
    }
    Ok(())
}
#[derive(Clone, PartialEq, Eq)]
struct Identity {
    scope: Scope,
    revision: u64,
    activation: u64,
    active: u64,
    entry: Hash,
    artifact: Hash,
    evidence: Hash,
    permissions: Hash,
    platform: Platform,
    bytes: u64,
}
impl Identity {
    fn new(
        scope: &Scope,
        head: &Head,
        entry: &Entry,
        a: &InstalledArtifact,
        permissions: Hash,
    ) -> Result<Self> {
        let (revision, activation, active, entry_digest) = active(head, entry)?;
        let m = a.manifest();
        if scope.conversation.is_none()
            || permissions == [0; 32]
            || permissions != m.permissions
            || entry.artifact_sha256 != Some(m.artifact_sha256)
        {
            return Err(Error::Denied);
        }
        Ok(Self {
            scope: scope.clone(),
            revision,
            activation,
            active,
            entry: entry_digest,
            artifact: m.artifact_sha256,
            evidence: a.evidence(),
            permissions,
            platform: m.platform,
            bytes: m.bytes,
        })
    }
    fn feed(&self, h: &mut Sha256) {
        scope_hash(h, &self.scope);
        h.update(self.revision.to_le_bytes());
        h.update(self.activation.to_le_bytes());
        h.update(self.active.to_le_bytes());
        h.update(self.entry);
        h.update(self.artifact);
        h.update(self.evidence);
        h.update(self.permissions);
        h.update([match self.platform {
            Platform::WindowsX86_64 => 1,
            Platform::LinuxX86_64 => 2,
            Platform::WindowsAarch64 => 3,
            Platform::LinuxAarch64 => 4,
        }]);
        h.update(self.bytes.to_le_bytes());
    }
    fn check(
        &self,
        scope: &Scope,
        head: &Head,
        entry: &Entry,
        a: &InstalledArtifact,
        trust: &TrustBook,
        now: u64,
    ) -> Result<()> {
        if &Self::new(scope, head, entry, a, self.permissions)? != self {
            return Err(Error::Stale);
        }
        a.verify(trust, scope, entry, now, || false)
            .map_err(|_| Error::Stale)
    }
}
pub struct Deployment {
    identity: Identity,
    root: PathBuf,
    nonce: Hash,
    issued: u64,
    expires: u64,
    request: Request,
}
pub struct Capsule {
    identity: Identity,
    root: PathBuf,
    id: Hash,
}
impl Deployment {
    /// No filesystem mutation. Requires signed artifact and authoritative
    /// active revision/permissions; neither metadata installation nor
    /// publisher signature implies launch permission.
    pub fn prepare(
        scope: &Scope,
        head: &Head,
        entry: &Entry,
        a: &InstalledArtifact,
        trust: &TrustBook,
        permissions: Hash,
        root: &Path,
        nonce: Hash,
        now: u64,
        host_authorized: bool,
    ) -> Result<Self> {
        if !host_authorized || nonce == [0; 32] || now == 0 {
            return Err(Error::Denied);
        }
        let identity = Identity::new(scope, head, entry, a, permissions)?;
        identity.check(scope, head, entry, a, trust, now)?;
        let root = checked(root, true)?;
        let expires = now.checked_add(TTL).ok_or(Error::Capacity)?;
        let mut h = Sha256::new();
        h.update(b"f17-extension-deploy-v1");
        identity.feed(&mut h);
        h.update(nonce);
        field(&mut h, root.to_str().ok_or(Error::Invalid)?.as_bytes());
        h.update(now.to_le_bytes());
        h.update(expires.to_le_bytes());
        Ok(Self {
            identity,
            root,
            nonce,
            issued: now,
            expires,
            request: Request {
                scope: scope.clone(),
                action: Action::Install,
                fingerprint: h.finalize().into(),
            },
        })
    }
    pub fn request(&self) -> &Request {
        &self.request
    }
    /// Create-only capsule directory, copy and hash exact signed bytes.
    /// No executable bit on Unix; Windows bytes may still be executable
    /// by an outside host, hence the private ACL is a required host fence.
    /// Failures can leave inert orphan directories; no recursive cleanup.
    pub fn materialize(
        self,
        scope: &Scope,
        head: &Head,
        entry: &Entry,
        a: &InstalledArtifact,
        trust: &TrustBook,
        policy: &Policy,
        approval: Approval,
        now: u64,
        mut current: impl FnMut() -> Option<u64>,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<Capsule> {
        if now < self.issued || now >= self.expires {
            return Err(Error::Expired);
        }
        authorize(&self.request, policy, approval, now)?;
        self.identity.check(scope, head, entry, a, trust, now)?;
        if checked(&self.root, true)? != self.root {
            return Err(Error::Stale);
        }
        let source = a.private_source().map_err(|_| Error::Stale)?;
        if source.starts_with(&self.root) {
            return Err(Error::Denied);
        }
        let mut h = Sha256::new();
        h.update(b"f17-extension-capsule-v1");
        self.identity.feed(&mut h);
        h.update(self.nonce);
        let id = h.finalize().into();
        let dir = self.root.join(hex(id));
        if cancelled() {
            return Err(Error::Cancelled);
        }
        let mut last = now;
        let mut live = || {
            let t = current().ok_or(Error::Denied)?;
            if t < last || t >= self.expires {
                return Err(Error::Expired);
            }
            last = t;
            Ok(t)
        };
        live()?;
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&dir).map_err(|_| Error::Io)?;
        if checked(&dir, true)? != dir {
            return Err(Error::Stale);
        }
        let mut input = File::open(source).map_err(|_| Error::Io)?;
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut output = opts.open(dir.join("payload")).map_err(|_| Error::Io)?;
        let mut digest = Sha256::new();
        let mut size = 0u64;
        let mut buf = [0; 65536];
        loop {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            live()?;
            let n = input.read(&mut buf).map_err(|_| Error::Io)?;
            if n == 0 {
                break;
            }
            size = size.checked_add(n as u64).ok_or(Error::Capacity)?;
            if size > self.identity.bytes {
                return Err(Error::Capacity);
            }
            digest.update(&buf[..n]);
            output.write_all(&buf[..n]).map_err(|_| Error::Io)?;
        }
        let actual: Hash = digest.finalize().into();
        if size != self.identity.bytes || actual != self.identity.artifact {
            return Err(Error::Stale);
        }
        output.sync_all().map_err(|_| Error::Io)?;
        drop(output);
        #[cfg(unix)]
        {
            File::open(&dir)
                .and_then(|f| f.sync_all())
                .map_err(|_| Error::Io)?;
            File::open(&self.root)
                .and_then(|f| f.sync_all())
                .map_err(|_| Error::Io)?;
        }
        let t = live()?;
        self.identity.check(scope, head, entry, a, trust, t)?;
        Ok(Capsule {
            identity: self.identity,
            root: self.root,
            id,
        })
    }
}
impl Capsule {
    pub fn id(&self) -> Hash {
        self.id
    }
    fn payload(&self) -> Result<PathBuf> {
        let dir = checked(&self.root.join(hex(self.id)), true)?;
        if dir != self.root.join(hex(self.id)) {
            return Err(Error::Stale);
        }
        let mut items = fs::read_dir(&dir).map_err(|_| Error::Io)?;
        let item = items.next().ok_or(Error::Stale)?.map_err(|_| Error::Io)?;
        if item.file_name().to_str() != Some("payload") || items.next().is_some() {
            return Err(Error::Stale);
        }
        checked(&dir.join("payload"), false)
    }
    fn verify(&self, mut cancelled: impl FnMut() -> bool) -> Result<()> {
        let mut input = File::open(self.payload()?).map_err(|_| Error::Io)?;
        let mut digest = Sha256::new();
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
            if size > self.identity.bytes {
                return Err(Error::Stale);
            }
            digest.update(&buf[..n]);
        }
        let actual: Hash = digest.finalize().into();
        if size != self.identity.bytes || actual != self.identity.artifact {
            return Err(Error::Stale);
        }
        Ok(())
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sandbox {
    WindowsAppContainer,
    WindowsVm,
    LinuxUnprivilegedLxc,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub memory_bytes: u64,
    pub cpu_millis: u32,
    pub output_bytes: u64,
    pub lifetime_ms: u64,
    pub scratch_bytes: u64,
}
impl Limits {
    fn valid(self) -> bool {
        (1..=MAX_MEMORY).contains(&self.memory_bytes)
            && (1..=1000).contains(&self.cpu_millis)
            && (1..=MAX_OUTPUT).contains(&self.output_bytes)
            && (1..=300_000).contains(&self.lifetime_ms)
            && (1..=256 * 1024 * 1024).contains(&self.scratch_bytes)
    }
}
/// Host attestation, NOT OS proof. Must come from a trusted supervisor
/// that actually verified all isolation controls on this host/instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Isolation {
    pub backend: Sandbox,
    pub host: Hash,
    pub policy: Hash,
    pub evidence: Hash,
    pub expires_ms: u64,
    pub dedicated_identity: bool,
    pub no_network: bool,
    pub no_host_mounts: bool,
    pub read_only_payload: bool,
    pub private_scratch: bool,
    pub no_inherited_secrets: bool,
    pub kill_tree: bool,
    pub enforced_limits: Limits,
}
impl Isolation {
    fn valid(self, platform: Platform, limits: Limits, now: u64) -> bool {
        let matches = match platform {
            Platform::WindowsX86_64 | Platform::WindowsAarch64 => matches!(
                self.backend,
                Sandbox::WindowsAppContainer | Sandbox::WindowsVm
            ),
            Platform::LinuxX86_64 | Platform::LinuxAarch64 => {
                self.backend == Sandbox::LinuxUnprivilegedLxc
            }
        };
        matches
            && [self.host, self.policy, self.evidence]
                .iter()
                .all(|h| *h != [0; 32])
            && now < self.expires_ms
            && self.dedicated_identity
            && self.no_network
            && self.no_host_mounts
            && self.read_only_payload
            && self.private_scratch
            && self.no_inherited_secrets
            && self.kill_tree
            && limits.valid()
            && self.enforced_limits == limits
    }
    fn feed(self, h: &mut Sha256) {
        h.update([match self.backend {
            Sandbox::WindowsAppContainer => 1,
            Sandbox::WindowsVm => 2,
            Sandbox::LinuxUnprivilegedLxc => 3,
        }]);
        h.update(self.host);
        h.update(self.policy);
        h.update(self.evidence);
        h.update(self.expires_ms.to_le_bytes());
        let l = self.enforced_limits;
        h.update(l.memory_bytes.to_le_bytes());
        h.update(l.cpu_millis.to_le_bytes());
        h.update(l.output_bytes.to_le_bytes());
        h.update(l.lifetime_ms.to_le_bytes());
        h.update(l.scratch_bytes.to_le_bytes());
    }
}
pub struct Launch {
    identity: Identity,
    capsule: Hash,
    isolation: Isolation,
    issued: u64,
    expires: u64,
    request: Request,
}
/// The only runtime handoff here is a scoped, private command-less intent.
/// Trusted host maps capsule to a read-only mount inside verified sandbox.
/// No arbitrary argv/env/working directory supplied by extension or model.
pub struct Permit {
    identity: Identity,
    capsule: Hash,
    isolation: Isolation,
    expires: u64,
    id: Hash,
}
impl Launch {
    pub fn preview(
        c: &Capsule,
        scope: &Scope,
        head: &Head,
        entry: &Entry,
        a: &InstalledArtifact,
        trust: &TrustBook,
        isolation: Isolation,
        limits: Limits,
        nonce: Hash,
        now: u64,
        host_authorized: bool,
    ) -> Result<Self> {
        if !host_authorized
            || nonce == [0; 32]
            || now == 0
            || !isolation.valid(c.identity.platform, limits, now)
        {
            return Err(Error::Denied);
        }
        c.identity.check(scope, head, entry, a, trust, now)?;
        c.verify(|| false)?;
        let expires = now
            .checked_add(TTL)
            .ok_or(Error::Capacity)?
            .min(isolation.expires_ms);
        let mut h = Sha256::new();
        h.update(b"f17-extension-launch-v1");
        c.identity.feed(&mut h);
        h.update(c.id);
        isolation.feed(&mut h);
        h.update(nonce);
        h.update(now.to_le_bytes());
        h.update(expires.to_le_bytes());
        Ok(Self {
            identity: c.identity.clone(),
            capsule: c.id,
            isolation,
            issued: now,
            expires,
            request: Request {
                scope: scope.clone(),
                action: Action::Execute,
                fingerprint: h.finalize().into(),
            },
        })
    }
    pub fn request(&self) -> &Request {
        &self.request
    }
    pub fn authorize(
        self,
        c: &Capsule,
        scope: &Scope,
        head: &Head,
        entry: &Entry,
        a: &InstalledArtifact,
        trust: &TrustBook,
        live: Isolation,
        policy: &Policy,
        approval: Approval,
        now: u64,
    ) -> Result<Permit> {
        if now < self.issued || now >= self.expires {
            return Err(Error::Expired);
        }
        if self.identity != c.identity
            || self.capsule != c.id
            || self.isolation != live
            || !live.valid(c.identity.platform, self.isolation.enforced_limits, now)
        {
            return Err(Error::Stale);
        }
        self.identity.check(scope, head, entry, a, trust, now)?;
        c.verify(|| false)?;
        authorize(&self.request, policy, approval, now)?;
        Ok(Permit {
            identity: self.identity,
            capsule: self.capsule,
            isolation: live,
            expires: self.expires,
            id: self.request.fingerprint,
        })
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Idle,
    Starting,
    Running,
    Stopping,
    Uncertain,
}
pub struct Fence {
    state: State,
    id: Option<Hash>,
    process: Option<Hash>,
    observed: u64,
    expires: u64,
    used: std::collections::BTreeSet<Hash>,
}
impl Default for Fence {
    fn default() -> Self {
        Self {
            state: State::Idle,
            id: None,
            process: None,
            observed: 0,
            expires: 0,
            used: Default::default(),
        }
    }
}
pub struct Dispatch {
    id: Hash,
    capsule: Hash,
    host: Hash,
    limits: Limits,
    expires: u64,
}
impl Dispatch {
    pub fn id(&self) -> Hash {
        self.id
    }
    pub fn capsule(&self) -> Hash {
        self.capsule
    }
    pub fn host(&self) -> Hash {
        self.host
    }
    pub fn limits(&self) -> Limits {
        self.limits
    }
    pub fn expires_ms(&self) -> u64 {
        self.expires
    }
}
impl Fence {
    pub fn state(&self) -> State {
        self.state
    }
    fn observe(&mut self, now: u64) -> Result<()> {
        if now < self.observed {
            return Err(Error::Stale);
        }
        self.observed = now;
        Ok(())
    }
    /// One in-flight process per fence. Host must serialize with journal,
    /// trust and permission invalidation and hold filesystem handles.
    pub fn begin(
        &mut self,
        p: Permit,
        c: &Capsule,
        scope: &Scope,
        head: &Head,
        entry: &Entry,
        a: &InstalledArtifact,
        trust: &TrustBook,
        live: Isolation,
        now: u64,
        host_fenced: bool,
    ) -> Result<Dispatch> {
        self.observe(now)?;
        if !host_fenced || self.state != State::Idle {
            return Err(Error::Busy);
        }
        if now >= p.expires
            || p.identity != c.identity
            || p.capsule != c.id
            || p.isolation != live
            || !live.valid(p.identity.platform, live.enforced_limits, now)
        {
            return Err(Error::Stale);
        }
        if self.used.len() >= 1024 {
            return Err(Error::Capacity);
        }
        if self.used.contains(&p.id) {
            return Err(Error::Stale);
        }
        p.identity.check(scope, head, entry, a, trust, now)?;
        c.verify(|| false)?;
        let expires = now
            .checked_add(live.enforced_limits.lifetime_ms)
            .ok_or(Error::Capacity)?
            .min(live.expires_ms);
        self.used.insert(p.id);
        self.id = Some(p.id);
        self.expires = expires;
        self.state = State::Starting;
        Ok(Dispatch {
            id: p.id,
            capsule: p.capsule,
            host: live.host,
            limits: live.enforced_limits,
            expires,
        })
    }
    /// Exact host receipt; no process IDs from untrusted tool output.
    pub fn started(&mut self, id: Hash, process: Hash, now: u64, verified: bool) -> Result<()> {
        self.observe(now)?;
        if self.state != State::Starting || self.id != Some(id) {
            return Err(Error::Stale);
        }
        if !verified || process == [0; 32] || now >= self.expires {
            self.state = State::Uncertain;
            return Err(Error::Unknown);
        }
        self.process = Some(process);
        self.state = State::Running;
        Ok(())
    }
    pub fn usable(&mut self, id: Hash, process: Hash, now: u64, authority_live: bool) -> bool {
        if self.observe(now).is_err() {
            return false;
        }
        if self.state == State::Running && (!authority_live || now >= self.expires) {
            self.state = State::Stopping;
        }
        self.state == State::Running && self.id == Some(id) && self.process == Some(process)
    }
    /// Immediately withdraw admission on revoke/expiry; host must kill
    /// and verify entire process tree, not simply drop a handle.
    pub fn stop(&mut self, id: Hash, now: u64) -> Result<()> {
        self.observe(now)?;
        if self.id != Some(id)
            || !matches!(
                self.state,
                State::Starting | State::Running | State::Stopping
            )
        {
            return Err(Error::Stale);
        }
        self.state = State::Stopping;
        Ok(())
    }
    pub fn settled(&mut self, id: Hash, now: u64, tree_absent: bool) -> Result<()> {
        self.observe(now)?;
        if self.id != Some(id)
            || !matches!(
                self.state,
                State::Starting | State::Stopping | State::Uncertain
            )
        {
            return Err(Error::Stale);
        }
        if !tree_absent {
            self.state = State::Uncertain;
            return Err(Error::Unknown);
        }
        self.state = State::Idle;
        self.id = None;
        self.process = None;
        Ok(())
    }
}
