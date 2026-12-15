//! Physical cleanup of an explicitly registered, principal-local ephemeral
//! credential directory. Linux only. Cleanup does not read or log secrets;
//! persistent OS vault entries, GCM caches and arbitrary paths are untouched.
//! A trusted host must provision a private tmpfs, exclusive writer/reader
//! policy, credentials confined to this inventory, and disable swap/dumps
//! as required. Unlink plus absence is NOT cryptographic erasure.
use super::{RefWitness, ReadVerifier, graph::{CleanupAttestor, CleanupEvidence, GraphAttestor}, directory,
    still_directory, absent, same};
use crate::credential_broker::{Access, Grant, Hash, GitAction, Operation,
    host::{Error, RegisteredGitRecovery, RegisteredRecoveryPlan,
        contained_git::{ContainedGit, Identity}}};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs::{self, File, Metadata},
    io::Read,
    os::unix::{ffi::OsStrExt, fs::{MetadataExt, OpenOptionsExt}},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

pub mod https;
pub mod restart;

const MAX_FILES: usize = 8;
const MAX_FILE_BYTES: u64 = 64 * 1024;
const MAX_MOUNTINFO: u64 = 2 * 1024 * 1024;
const BUDGET: Duration = Duration::from_millis(250);

/// Closed inventory; never accept an arbitrary path, script or executable.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Artifact {
    Credential,
    GitConfig,
    AskpassInput,
    SessionMarker,
}
impl Artifact {
    fn name(self) -> &'static str {
        match self {
            Self::Credential => "credential",
            Self::GitConfig => "git-config",
            Self::AskpassInput => "askpass-input",
            Self::SessionMarker => "session-marker",
        }
    }
}

fn check_time(deadline: Instant) -> Result<(), Error> {
    if Instant::now() >= deadline { Err(Error::Recovery) } else { Ok(()) }
}
fn private_dir(meta: &Metadata, uid: u32) -> bool {
    meta.is_dir() && meta.uid() == uid && meta.mode() & 0o7777 == 0o700
}
fn private_file(meta: &Metadata, uid: u32, device: u64) -> bool {
    meta.is_file() && meta.uid() == uid && meta.dev() == device
        && meta.nlink() == 1 && meta.mode() & 0o7777 == 0o600
        && meta.len() <= MAX_FILE_BYTES
}
/// Match the most specific mount, not a string-prefix alias. Restrict the
/// path to plain ASCII and fail closed on ambiguous stacked mounts. The
/// daemon must separately prohibit remounts/bind aliases and swap exposure.
fn mount_for(path: &Path, text: &str) -> Result<(u64, u64), Error> {
    let path_bytes = path.as_os_str().as_bytes();
    if !path.is_absolute() || !path_bytes.iter().all(|b|
        b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.'))
    {
        return Err(Error::Configuration);
    }
    let mut best: Option<(usize, u64, u64, bool, &str, &str)> = None;
    for line in text.lines() {
        let (before, after) = line.split_once(" - ").ok_or(Error::Recovery)?;
        let mut fields = before.split_ascii_whitespace();
        let id = fields.next().ok_or(Error::Recovery)?.parse::<u64>()
            .map_err(|_| Error::Recovery)?;
        let _parent = fields.next().ok_or(Error::Recovery)?;
        let device = fields.next().ok_or(Error::Recovery)?;
        let mount_root = fields.next().ok_or(Error::Recovery)?;
        let point = fields.next().ok_or(Error::Recovery)?;
        let point = Path::new(point);
        if !path.starts_with(point) { continue; }
        let (major, minor) = device.split_once(':').ok_or(Error::Recovery)?;
        let major = major.parse::<u64>().map_err(|_| Error::Recovery)?;
        let minor = minor.parse::<u64>().map_err(|_| Error::Recovery)?;
        // Linux dev_t encoding (glibc gnu_dev_makedev).
        let dev = ((major & 0xfff) << 8) | (minor & 0xff)
            | ((minor & !0xff) << 12) | ((major & !0xfff) << 32);
        let kind = after.split_ascii_whitespace().next().ok_or(Error::Recovery)?;
        let depth = point.components().count();
        if let Some((old, _, _, _, _, _)) = best {
            if old == depth { return Err(Error::Recovery); }
            if old > depth { continue; }
        }
        best = Some((depth, id, dev, kind == "tmpfs", device, mount_root));
    }
    match best {
        Some((_, id, dev, true, device, "/")) if id != 0 => {
            // A second view of this tmpfs, including a bind mount
            // outside the credential path, defeats local uniqueness.
            // This is scoped to the current mount namespace, not to
            // inaccessible namespaces or historical aliases.
            if text.lines().filter(|line| {
                line.split_ascii_whitespace().nth(2)==Some(device)
            }).count()!=1 {return Err(Error::Recovery);}
            Ok((id, dev))
        }
        _ => Err(Error::Recovery),
    }
}
fn tmpfs(path: &Path) -> Result<(u64, u64), Error> {
    let file = File::open("/proc/thread-self/mountinfo").map_err(|_| Error::Recovery)?;
    let mut text = String::new();
    file.take(MAX_MOUNTINFO + 1).read_to_string(&mut text).map_err(|_| Error::Recovery)?;
    if text.len() as u64 > MAX_MOUNTINFO { return Err(Error::Recovery); }
    mount_for(path, &text)
}
/// Local continuity evidence, not a sandbox or proof of egress policy.
/// Namespace descriptors pin identity across service replacement.
/// Use thread-self so a worker in a different namespace cannot pass
/// simply by observing the process leader's namespace.
struct NamespaceWitness {
    uid: u32,
    handles: Vec<(&'static str, File)>,
}
impl NamespaceWitness {
    const PATHS: [&'static str;4] = [
        "/proc/thread-self/ns/mnt", "/proc/thread-self/ns/user",
        "/proc/thread-self/ns/net", "/proc/thread-self/ns/pid",
    ];

    fn check_uid(uid:u32)->Result<(),Error>{
        let mut status=String::new();
        File::open("/proc/thread-self/status").map_err(|_|Error::Recovery)?
            .take(65537).read_to_string(&mut status).map_err(|_|Error::Recovery)?;
        if status.len()>65536{return Err(Error::Recovery);}
        let mut lines=status.lines().filter_map(|line|line.strip_prefix("Uid:"));
        let row=lines.next().ok_or(Error::Recovery)?;
        if lines.next().is_some() || !Self::uid_matches(row,uid){return Err(Error::Recovery);}
        Ok(())
    }

    fn uid_matches(row:&str,uid:u32)->bool{
        let mut count=0;
        for value in row.split_ascii_whitespace(){
            if value.parse::<u32>().ok()!=Some(uid){return false;}
            count+=1;
        }
        count==4
    }

    fn pin(uid:u32)->Result<Arc<Self>,Error>{
        Self::check_uid(uid)?;
        let mut handles=Vec::with_capacity(Self::PATHS.len());
        for path in Self::PATHS{
            // These fixed procfs magic links are intentionally followed;
            // arbitrary or request-provided namespace paths are not.
            let file=File::open(path).map_err(|_|Error::Recovery)?;
            handles.push((path,file));
        }
        let result=Arc::new(Self{uid,handles});
        result.check()?;
        Ok(result)
    }

    fn check(&self)->Result<(),Error>{
        Self::check_uid(self.uid)?;
        for (path,file) in &self.handles{
            let original=file.metadata().map_err(|_|Error::Recovery)?;
            let current=fs::metadata(path).map_err(|_|Error::Recovery)?;
            if original.dev()!=current.dev() || original.ino()!=current.ino(){
                return Err(Error::Recovery);
            }
        }
        Self::check_uid(self.uid)
    }
}

struct Pinned {
    // The fd pins the inode even if its pathname is unlinked; never read it.
    file: File,
}
fn list(root: &Path, deadline: Instant) -> Result<Vec<OsString>, Error> {
    let mut result = Vec::new();
    for entry in fs::read_dir(root).map_err(|_| Error::Recovery)? {
        check_time(deadline)?;
        if result.len() >= MAX_FILES { return Err(Error::Recovery); }
        result.push(entry.map_err(|_| Error::Recovery)?.file_name());
    }
    result.sort();
    Ok(result)
}

/// Local registry review. UID/lease and confinement claims originate from
/// the authenticated daemon, not from IPC. This type does not establish them.
pub struct Review {
    pub root: PathBuf,
    pub staging_root: PathBuf,
    pub uid: u32,
    pub access: Access,
    pub grant: Grant,
    pub staging: Hash,
    pub inventory: Vec<Artifact>,
    pub exclusive_directory_verified: bool,
    pub copies_confined_to_inventory: bool,
    pub no_persistent_helper_cache: bool,
}
/// Retain the actual directory and exact file identities from before spawn.
pub struct Lease {
    root: PathBuf,
    directory: File,
    mount: (u64, u64),
    namespace: Arc<NamespaceWitness>,
    staging_root: PathBuf,
    uid: u32,
    access: Access,
    grant: Grant,
    staging: Hash,
    files: BTreeMap<Artifact, Pinned>,
    state: State,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum State { Ready, Uncertain, Cleared }

impl Lease {
    fn check_review(review: &Review) -> Result<(), Error> {
        let Operation::Git(op) = &review.access.operation else {
            return Err(Error::Configuration);
        };
        if !matches!(op.action, GitAction::Clone | GitAction::Fetch)
            || review.staging == [0;32] || !review.exclusive_directory_verified
            || !review.copies_confined_to_inventory || !review.no_persistent_helper_cache
            || review.inventory.is_empty() || review.inventory.len() > MAX_FILES
            || !review.root.is_absolute() || !review.staging_root.is_absolute()
            || review.root.starts_with(&review.staging_root)
            || review.staging_root.starts_with(&review.root)
            || fs::canonicalize(&review.staging_root).map_err(|_| Error::Configuration)?
                != review.staging_root
        {
            return Err(Error::Configuration);
        }
        Ok(())
    }

    /// Prepare the two empty files in an already reviewed private tmpfs
    /// directory. Never create a directory, change mount/UID policy,
    /// overwrite a file, or adopt a partial inventory. Existing complete
    /// inventory still goes through the same pinned Lease::open path.
    /// No secret has been accessed at this point. A partial filesystem
    /// failure may leave empty files for explicit local inspection.
    pub(super) fn prepare_https(review: Review) -> Result<Self,Error>{
        Self::check_review(&review)?;
        if review.inventory.len()!=2
            || !review.inventory.contains(&Artifact::Credential)
            || !review.inventory.contains(&Artifact::SessionMarker)
        {return Err(Error::Configuration);}
        let namespace=NamespaceWitness::pin(review.uid)?;
        let deadline=Instant::now()+BUDGET;
        let dir=directory(&review.root)?;
        let meta=dir.metadata().map_err(|_|Error::Recovery)?;
        let mount=tmpfs(&review.root)?;
        let parent=review.root.parent().ok_or(Error::Configuration)?;
        if !private_dir(&meta,review.uid) || meta.dev()!=mount.1 || tmpfs(parent)?!=mount {
            return Err(Error::Recovery);
        }
        let existing=list(&review.root,deadline)?;
        if !existing.is_empty(){
            // Lease::open rejects missing or extra entries. No write to
            // an existing file, even if its name looks correct.
            let lease=Self::open(review)?;
            namespace.check()?;
            for pinned in lease.files.values(){
                if pinned.file.metadata().map_err(|_|Error::Recovery)?.len()!=0{
                    return Err(Error::Recovery);
                }
            }
            return Ok(lease);
        }
        let mut files=BTreeMap::new();
        for kind in [Artifact::Credential,Artifact::SessionMarker] {
            check_time(deadline)?;
            namespace.check()?;
            still_directory(&review.root,&dir)?;
            if tmpfs(&review.root)?!=mount{return Err(Error::Recovery);}
            let path=review.root.join(kind.name());
            let file=fs::OpenOptions::new().read(true).write(true)
                .create_new(true).mode(0o600).open(&path).map_err(|_|Error::Recovery)?;
            let fd=file.metadata().map_err(|_|Error::Recovery)?;
            let current=fs::symlink_metadata(&path).map_err(|_|Error::Recovery)?;
            if !same(&fd,&current) || !private_file(&fd,review.uid,mount.1)
                || fd.len()!=0
            {return Err(Error::Recovery);}
            files.insert(kind,Pinned{file});
        }
        // Keep the original creation descriptors; never reopen them
        // and assume they are the same inodes.
        let lease=Self{root:review.root,directory:dir,mount,namespace,
            staging_root:review.staging_root,uid:review.uid,access:review.access,
            grant:review.grant,staging:review.staging,files,state:State::Ready};
        lease.check_inventory(deadline)?;
        Ok(lease)
    }

    pub fn open(review: Review) -> Result<Self, Error> {
        Self::check_review(&review)?;
        let namespace=NamespaceWitness::pin(review.uid)?;
        let deadline = Instant::now() + BUDGET;
        let dir = directory(&review.root)?;
        let meta = dir.metadata().map_err(|_| Error::Recovery)?;
        let mount = tmpfs(&review.root)?;
        if !private_dir(&meta, review.uid) || mount.1 != meta.dev() {
            return Err(Error::Recovery);
        }
        // Never allow the mount root itself or a symlinked root.
        let parent = review.root.parent().ok_or(Error::Configuration)?;
        if tmpfs(parent)? != mount { return Err(Error::Configuration); }
        let mut files = BTreeMap::new();
        for kind in review.inventory {
            check_time(deadline)?;
            let path = review.root.join(kind.name());
            let prior = fs::symlink_metadata(&path).map_err(|_| Error::Recovery)?;
            if !private_file(&prior, review.uid, meta.dev()) { return Err(Error::Recovery); }
            let file = File::open(&path).map_err(|_| Error::Recovery)?;
            let pinned = file.metadata().map_err(|_| Error::Recovery)?;
            if !same(&prior,&pinned) || !private_file(&pinned,review.uid,meta.dev())
                || files.insert(kind, Pinned { file }).is_some()
            {
                return Err(Error::Recovery);
            }
        }
        let lease = Self { root: review.root, directory: dir, mount, namespace,
            staging_root: review.staging_root, uid: review.uid, access: review.access,
            grant: review.grant, staging: review.staging, files, state: State::Ready };
        lease.check_inventory(deadline)?;
        Ok(lease)
    }

    fn check_root(&self, deadline: Instant) -> Result<(), Error> {
        check_time(deadline)?;
        self.namespace.check()?;
        still_directory(&self.root, &self.directory)?;
        let meta = self.directory.metadata().map_err(|_| Error::Recovery)?;
        if !private_dir(&meta,self.uid) || tmpfs(&self.root)? != self.mount
            || meta.dev() != self.mount.1
        {
            return Err(Error::Recovery);
        }
        self.namespace.check()?;
        check_time(deadline)
    }

    fn check_file(&self, kind: Artifact, pinned: &Pinned) -> Result<(), Error> {
        let meta = fs::symlink_metadata(self.root.join(kind.name())).map_err(|_| Error::Recovery)?;
        let fd = pinned.file.metadata().map_err(|_| Error::Recovery)?;
        if !same(&meta,&fd) || !private_file(&meta,self.uid,self.mount.1)
            || !private_file(&fd,self.uid,self.mount.1)
        {
            return Err(Error::Recovery);
        }
        Ok(())
    }
    fn check_inventory(&self, deadline: Instant) -> Result<(), Error> {
        self.check_root(deadline)?;
        let mut expected = self.files.keys().map(|kind| OsString::from(kind.name())).collect::<Vec<_>>();
        expected.sort();
        if list(&self.root,deadline)? != expected { return Err(Error::Recovery); }
        for (&kind,pinned) in &self.files {
            check_time(deadline)?;
            self.check_file(kind,pinned)?;
        }
        Ok(())
    }
    fn preflight(&self, access: &Access, staging: Hash, root: &Path) -> Result<(), Error> {
        if self.state != State::Ready || *access != self.access
            || staging != self.staging || root != self.staging_root
        {
            return Err(Error::Configuration);
        }
        self.check_inventory(Instant::now() + BUDGET)
    }

    fn matches_identity(&self, identity: &Identity) -> bool {
        identity.grant == self.grant && identity.access == self.access
            && identity.staging == self.staging && identity.handle != [0;32]
    }
    fn matches(&self,witness: &RefWitness) -> bool {
        self.matches_identity(witness.identity())
    }
    fn verify_empty(&self, deadline: Instant) -> Result<(), Error> {
        self.check_root(deadline)?;
        if !list(&self.root,deadline)?.is_empty() { return Err(Error::Recovery); }
        for kind in [Artifact::Credential,Artifact::GitConfig,Artifact::AskpassInput,Artifact::SessionMarker] {
            if !absent(&self.root.join(kind.name()))? { return Err(Error::Recovery); }
        }
        self.check_root(deadline)
    }

    // A restart-custody guard may still pin the original inode. Truncate
    // only the registered credential after physical writers are stopped,
    // not arbitrary files; unlink alone could leave readable bytes in
    // a retained fd. This is not cryptographic erase.
    fn truncate_credential(&self,kind:Artifact,pinned:&Pinned)->Result<(),Error>{
        if kind!=Artifact::Credential{return Ok(());}
        self.check_file(kind,pinned)?;
        let output=fs::OpenOptions::new().write(true)
            .open(self.root.join(kind.name())).map_err(|_|Error::Recovery)?;
        let meta=output.metadata().map_err(|_|Error::Recovery)?;
        if !same(&meta,&pinned.file.metadata().map_err(|_|Error::Recovery)?)
            || !private_file(&meta,self.uid,self.mount.1)
        {return Err(Error::Recovery);}
        output.set_len(0).map_err(|_|Error::Recovery)?;
        if output.metadata().map_err(|_|Error::Recovery)?.len()!=0{return Err(Error::Recovery);}
        Ok(())
    }

    /// Synchronous, bounded exact unlink. Never recursively delete, never
    /// replace content or delete an unknown/replaced inode. Partial failure
    /// latches uncertainty: only an explicit recovery review may resolve it.
    fn clear(&mut self, witness: &RefWitness) -> Result<(), Error> {
        if !self.matches(witness) { return Err(Error::Recovery); }
        let deadline = Instant::now() + BUDGET;
        if self.state == State::Cleared { return self.verify_empty(deadline); }
        if self.state != State::Ready { return Err(Error::Recovery); }
        self.check_inventory(deadline)?;
        self.state = State::Uncertain;
        for (&kind,pinned) in &self.files {
            self.check_root(deadline)?;
            self.check_file(kind,pinned)?;
            self.truncate_credential(kind,pinned)?;
            fs::remove_file(self.root.join(kind.name())).map_err(|_| Error::Recovery)?;
            if !absent(&self.root.join(kind.name()))?
                || pinned.file.metadata().map_err(|_| Error::Recovery)?.nlink() != 0
            {
                return Err(Error::Recovery);
            }
        }
        // Close our own remaining fds; no secret bytes were ever read.
        self.files.clear();
        self.verify_empty(deadline)?;
        self.state = State::Cleared;
        Ok(())
    }
}

/// Snapshot only the known inventory. Absent is accepted exclusively
/// when the original pinned inode has zero links. An unexpected or
/// replaced file is never adopted or deleted. The lease is still required.
#[derive(Clone, PartialEq, Eq)]
struct Remaining(Vec<Artifact>);
impl Lease {
    fn remaining(&self, deadline: Instant) -> Result<Remaining, Error> {
        self.check_root(deadline)?;
        let mut expected = Vec::new();
        let mut kinds = Vec::new();
        for (&kind,pinned) in &self.files {
            check_time(deadline)?;
            if absent(&self.root.join(kind.name()))? {
                let meta=pinned.file.metadata().map_err(|_|Error::Recovery)?;
                if meta.nlink()!=0 || (kind==Artifact::Credential && meta.len()!=0) {
                    return Err(Error::Recovery);
                }
            } else {
                self.check_file(kind,pinned)?;
                expected.push(OsString::from(kind.name()));
                kinds.push(kind);
            }
        }
        expected.sort();
        if list(&self.root,deadline)? != expected { return Err(Error::Recovery); }
        Ok(Remaining(kinds))
    }

    /// Explicitly resume cleanup of the same original inventory. Never
    /// delete an unknown inode; compare the entire snapshot before any
    /// unlink. Failed partial recovery remains uncertain.
    fn recover_remaining(&mut self, identity: &Identity, snapshot: &Remaining)
        -> Result<(), Error>
    {
        if !self.matches_identity(identity) { return Err(Error::Recovery); }
        let deadline = Instant::now()+BUDGET;
        if self.remaining(deadline)? != *snapshot { return Err(Error::Recovery); }
        self.state = State::Uncertain;
        for &kind in &snapshot.0 {
            self.check_root(deadline)?;
            let pinned = self.files.get(&kind).ok_or(Error::Recovery)?;
            self.check_file(kind,pinned)?;
            self.truncate_credential(kind,pinned)?;
            fs::remove_file(self.root.join(kind.name())).map_err(|_| Error::Recovery)?;
            if !absent(&self.root.join(kind.name()))?
                || pinned.file.metadata().map_err(|_| Error::Recovery)?.nlink() != 0
            {
                return Err(Error::Recovery);
            }
        }
        if !self.remaining(deadline)?.0.is_empty() { return Err(Error::Recovery); }
        self.files.clear();
        self.verify_empty(deadline)?;
        self.state = State::Cleared;
        Ok(())
    }
}

/// Recovery is not a successful Git result: the boundary evidence is
/// scoped to the stopped grant/handle, not a possibly nonexistent ref.
pub struct RecoveryBoundaryEvidence {
    pub identity: Identity,
    pub all_writers_and_helpers_stopped: bool,
    pub no_external_credential_copies: bool,
    pub no_pending_external_effects: bool,
}
pub trait RecoveryBoundaryObserver {
    fn observe_stopped<'a>(&'a mut self, identity: &'a Identity)
        -> impl std::future::Future<Output=Result<RecoveryBoundaryEvidence,Error>> + 'a;
}
fn recovery_matches(proof: &RecoveryBoundaryEvidence, identity: &Identity) -> bool {
    proof.identity == *identity && proof.all_writers_and_helpers_stopped
        && proof.no_external_credential_copies && proof.no_pending_external_effects
}

/// Independent authenticated observation. In particular, closing a local
/// file does not establish that a GCM daemon, SSH agent, or remote request
/// no longer owns a copy or has pending effects.
pub struct BoundaryEvidence {
    pub witness: RefWitness,
    pub all_writers_and_helpers_stopped: bool,
    pub no_external_credential_copies: bool,
    pub no_pending_external_effects: bool,
}
pub trait BoundaryObserver {
    fn observe<'a>(&'a mut self, witness: &'a RefWitness)
        -> impl std::future::Future<Output=Result<BoundaryEvidence,Error>> + 'a;
}
fn boundary_matches(proof: &BoundaryEvidence,witness: &RefWitness) -> bool {
    proof.witness == *witness && proof.all_writers_and_helpers_stopped
        && proof.no_external_credential_copies && proof.no_pending_external_effects
}

/// Concrete physical cleanup producer for the graph attestor. No default
/// BoundaryObserver: the host must prove termination and confinement.
/// A cancelled/failed observation does not delete anything; after unlink
/// a second independent observation and empty inventory are required.
pub struct EphemeralCleanup<B> {
    lease: Lease,
    boundary: B,
    https: Option<https::Review>,
    // Sticky: taking the one-shot review on delivery must not enable
    // the generic non-vault route afterward.
    https_required: bool,
}
impl<B: BoundaryObserver> EphemeralCleanup<B> {
    pub fn new(lease: Lease,boundary: B) -> Self { Self { lease,boundary,https: None,https_required:false } }
}
impl<B: BoundaryObserver> CleanupAttestor for EphemeralCleanup<B> {
    fn allows_plain_launch(&self) -> bool { !self.https_required }

    fn preflight(&self,access: &Access,staging: Hash,root: &Path) -> Result<(), Error> {
        self.lease.preflight(access,staging,root)
    }
    async fn attest<'a>(&'a mut self,witness: &'a RefWitness) -> Result<CleanupEvidence,Error> {
        if !self.lease.matches(witness) { return Err(Error::Recovery); }
        self.lease.check_root(Instant::now()+BUDGET)?;
        let proof = tokio::time::timeout(Duration::from_secs(2),
            self.boundary.observe(witness)).await.map_err(|_|Error::Recovery)??;
        if !boundary_matches(&proof,witness) { return Err(Error::Recovery); }
        self.lease.clear(witness)?;
        let after = tokio::time::timeout(Duration::from_secs(2),
            self.boundary.observe(witness)).await.map_err(|_|Error::Recovery)??;
        if !boundary_matches(&after,witness) { return Err(Error::Recovery); }
        self.lease.verify_empty(Instant::now()+BUDGET)?;
        Ok(CleanupEvidence { witness: witness.clone(), credential_copies_cleared: true,
            no_pending_external_effects: true })
    }
}

impl<B: BoundaryObserver + RecoveryBoundaryObserver> EphemeralCleanup<B> {
    async fn recover_stopped(&mut self, identity: &Identity) -> Result<(), Error> {
        if !self.lease.matches_identity(identity) { return Err(Error::Recovery); }
        let before = self.lease.remaining(Instant::now()+BUDGET)?;
        let proof = tokio::time::timeout(Duration::from_secs(2),
            self.boundary.observe_stopped(identity)).await.map_err(|_| Error::Recovery)??;
        if !recovery_matches(&proof,identity) { return Err(Error::Recovery); }
        self.lease.recover_remaining(identity,&before)?;
        let after = tokio::time::timeout(Duration::from_secs(2),
            self.boundary.observe_stopped(identity)).await.map_err(|_| Error::Recovery)??;
        if !recovery_matches(&after,identity) { return Err(Error::Recovery); }
        self.lease.verify_empty(Instant::now()+BUDGET)
    }
}

/// The real contained read supervisor can reconcile even when clone/fetch
/// never produced a ref. Both physical task reports must prove emptiness.
/// No original command or offline probe is launched during recovery.
impl<B: BoundaryObserver + RecoveryBoundaryObserver> RegisteredGitRecovery
    for ContainedGit<ReadVerifier<GraphAttestor<EphemeralCleanup<B>>>>
{
    async fn recover_stopped<'a>(&'a mut self, plan: &'a RegisteredRecoveryPlan)
        -> Result<(), Error>
    {
        let identity = {
            let (identity, _) = self.recovery_report(plan).await?;
            identity.clone()
        };
        let graph = &mut self.verifier.attestor;
        graph.stop_probe(&identity.grant).await?;
        graph.cleanup_mut().recover_stopped(&identity).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    #[test]
    fn most_specific_mount_must_be_tmpfs() {
        let mount = "1 0 8:1 / / rw - ext4 /dev/sda rw\n2 1 0:42 / /run rw - tmpfs tmpfs rw\n3 2 8:2 / /run/other rw - ext4 /dev/sdb rw\n";
        assert_eq!(mount_for(Path::new("/run/credential-session"),mount).ok(),Some((2,42)));
        assert!(mount_for(Path::new("/run/other/session"),mount).is_err());
        assert!(mount_for(Path::new("/runtime/session"),mount).is_err());
        assert!(mount_for(Path::new("/run/bad name"),mount).is_err());
    }
    #[test]
    fn stacked_mounts_rejected() {
        let mount = "1 0 0:41 / /run rw - tmpfs tmpfs rw\n2 0 0:42 / /run rw - tmpfs tmpfs rw\n";
        assert!(mount_for(Path::new("/run/session"),mount).is_err());
    }
    #[test]
    fn rejects_mount_alias_outside_credential_directory(){
        let base="1 0 8:1 / / rw - ext4 /dev/sda rw\n2 1 0:42 / /run rw - tmpfs tmpfs rw\n";
        let alias=format!("{base}3 1 0:42 /session /elsewhere rw - tmpfs tmpfs rw\n");
        assert!(mount_for(Path::new("/run/session"),&alias).is_err());
        let subroot="1 0 8:1 / / rw - ext4 /dev/sda rw\n2 1 0:42 /subtree /run rw - tmpfs tmpfs rw\n";
        assert!(mount_for(Path::new("/run/session"),subroot).is_err());
    }
    #[test]
    fn all_four_uid_fields_must_match(){
        assert!(NamespaceWitness::uid_matches("1000\t1000\t1000\t1000",1000));
        assert!(!NamespaceWitness::uid_matches("1000 1000 0 1000",1000));
        assert!(!NamespaceWitness::uid_matches("1000 1000 1000",1000));
        assert!(!NamespaceWitness::uid_matches("1000 1000 1000 1000 1000",1000));
    }
    #[test]
    fn inventory_has_no_path_or_executable_surface() {
        for kind in [Artifact::Credential,Artifact::GitConfig,Artifact::AskpassInput,Artifact::SessionMarker] {
            let name = Path::new(kind.name());
            assert_eq!(name.file_name(),Some(OsStr::new(kind.name())));
            assert_eq!(name.components().count(),1);
            assert!(name.extension().is_none());
        }
    }
}
