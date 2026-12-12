//! Linux cgroup v2 custody for the local F24 coordinator. This is NOT a
//! launcher or sandbox: a trusted external launch gate must enforce placement
//! before exec, prevent migration/escape and fence every in-flight start.
//! Never infer absence from a missing PID, expired lease or missing cgroup.
use super::*;
use crate::rpc_supervisor::Participant;
use std::os::unix::fs::MetadataExt;

const INTENT: &str = "f24-cgroup-intent.json";
const BOUND: &str = "f24-cgroup-bound.json";
const FENCED: &str = "f24-cgroup-fenced.json";
const ABSENT: &str = "f24-cgroup-absent.json";
const MOUNT: &str = "/sys/fs/cgroup";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Identity { dev: u64, ino: u64 }

fn identity(path: &Path) -> Result<Identity, Error> {
    let m = fs::symlink_metadata(path)?;
    if !m.is_dir() || m.mode() & 0o022 != 0 { return Err(Error::Invalid); }
    Ok(Identity { dev: m.dev(), ino: m.ino() })
}

fn small_text(path: &Path, max: usize) -> Result<String, Error> {
    let mut value = String::new();
    File::open(path)?.take(max as u64 + 1).read_to_string(&mut value)?;
    if value.len() > max { return Err(Error::Limit); }
    Ok(value)
}

fn boot() -> Result<String, Error> {
    let value = small_text(Path::new("/proc/sys/kernel/random/boot_id"), 128)?;
    let value = value.trim();
    if value.len() != 36 || !value.bytes().enumerate().all(|(i, b)| {
        if matches!(i, 8 | 13 | 18 | 23) { b == b'-' }
        else { b.is_ascii_digit() || matches!(b, b'a'..=b'f') }
    }) { return Err(Error::Invalid); }
    Ok(value.to_owned())
}

fn euid() -> Result<u32, Error> {
    let status = small_text(Path::new("/proc/self/status"), 64 * 1024)?;
    status.lines().find_map(|line| line.strip_prefix("Uid:"))
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|value| value.parse().ok()).ok_or(Error::Invalid)
}

fn verify_mount(root: &Path, text: &str) -> Result<(), Error> {
    let mut mount = false;
    for line in text.lines() {
        let (left, right) = line.split_once(" - ").ok_or(Error::Invalid)?;
        let point = left.split_whitespace().nth(4).ok_or(Error::Invalid)?;
        let kind = right.split_whitespace().next().ok_or(Error::Invalid)?;
        if point == MOUNT {
            if mount || kind != "cgroup2" { return Err(Error::Invalid); }
            mount = true;
        } else if Path::new(point).starts_with(MOUNT)
            && (root.starts_with(point) || Path::new(point).starts_with(root))
        {
            // No nested mount or bind-mounted substitute for cgroup files.
            return Err(Error::Invalid);
        }
    }
    if !mount { return Err(Error::Invalid); }
    Ok(())
}

/// Only an operator-reviewed, dedicated subtree of the real unified mount.
/// No mount setup, delegation, permission changes or arbitrary target paths.
pub struct Root { path: PathBuf, identity: Identity, boot: String, uid: u32 }
impl Root {
    pub fn open(path: &Path) -> Result<Self, Error> {
        if !path.is_absolute() || path == Path::new(MOUNT)
            || !path.starts_with(MOUNT)
            || path.components().any(|c| matches!(c, std::path::Component::ParentDir | std::path::Component::CurDir))
            || path.to_str().is_none_or(|s| s.bytes().any(|b| b.is_ascii_whitespace() || b == b'\\'))
            || path.canonicalize()? != path
        { return Err(Error::Invalid); }
        verify_mount(path, &small_text(Path::new("/proc/self/mountinfo"), 2 * 1024 * 1024)?)?;
        let uid = euid()?;
        let root = Self { path: path.to_owned(), identity: identity(path)?, boot: boot()?, uid };
        root.check()?;
        Ok(root)
    }
    fn check(&self) -> Result<(), Error> {
        if identity(&self.path)? != self.identity || boot()? != self.boot
            || euid()? != self.uid || fs::symlink_metadata(&self.path)?.uid() != self.uid
            || self.path.canonicalize()? != self.path
        { return Err(Error::Invalid); }
        verify_mount(&self.path, &small_text(Path::new("/proc/self/mountinfo"), 2 * 1024 * 1024)?)?;
        Ok(())
    }
    fn group(&self, intent: &Custody) -> Result<PathBuf, Error> {
        self.check()?;
        if intent.root != self.identity || intent.boot != self.boot || intent.uid != self.uid {
            return Err(Error::Invalid);
        }
        Ok(self.path.join(intent.name()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Custody {
    version: u16,
    correlation: Correlation,
    participant: Participant,
    root: Identity,
    boot: String,
    uid: u32,
}
impl Custody {
    fn name(&self) -> String {
        let f = self.participant.fence;
        format!("f24-{}-{}-{}-{}", f.run.incarnation, f.run.job, f.node, f.generation)
    }
    fn valid(&self, correlation: &Correlation, intent: &ReservationIntent) -> bool {
        let f = self.participant.fence;
        self.version == 1 && &self.correlation == correlation
            && f.run == correlation.id && f.generation > 0
            && self.participant.data.is_none() && self.participant.reservation != [0; 32]
            && self.participant.expires_at > 0 && self.participant.expires_at <= correlation.deadline
            && intent.allocations.iter().any(|a| a.node == f.node && a.peer_epoch == f.peer_epoch)
            && self.root.ino != 0 && self.boot.len() == 36
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Bound { custody: Custody, group: Identity }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Fenced { bound: Bound, launch_fence: [u8; 32] }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Absent { fenced: Fenced, populated: bool, removed: bool }

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope<T> { value: T, sha256: [u8; 32] }
fn hash<T: Serialize>(value: &T) -> Result<[u8; 32], Error> {
    Ok(Sha256::digest(serde_json::to_vec(value).map_err(|_| Error::Invalid)?).into())
}
fn read<T: Serialize + serde::de::DeserializeOwned>(dir: &Path, name: &str) -> Result<Option<T>, Error> {
    let path = dir.join(name);
    let meta = match fs::symlink_metadata(&path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    if !meta.is_file() || meta.mode() & 0o077 != 0 || meta.nlink() != 1
        || meta.len() > MAX_MARKER_BYTES as u64 { return Err(Error::Invalid); }
    let bytes = small_text(&path, MAX_MARKER_BYTES)?;
    let env: Envelope<T> = serde_json::from_str(&bytes).map_err(|_| Error::Invalid)?;
    if hash(&env.value)? != env.sha256 { return Err(Error::Invalid); }
    Ok(Some(env.value))
}
fn write<T: Serialize>(dir: &Path, name: &str, value: &T) -> Result<(), Error> {
    let bytes = serde_json::to_vec(&Envelope { value, sha256: hash(value)? })
        .map_err(|_| Error::Invalid)?;
    if bytes.len() > MAX_MARKER_BYTES { return Err(Error::Limit); }
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(&bytes)?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(dir.join(name)).map_err(|e| e.error)?;
    File::open(dir)?.sync_all()?;
    Ok(())
}

#[derive(Default)]
struct State { intent: Option<Custody>, bound: Option<Bound>, fenced: Option<Fenced>, absent: Option<Absent> }
fn state(dir: &Path, id: RunId) -> Result<State, Error> {
    let s = State { intent: read(dir, INTENT)?, bound: read(dir, BOUND)?,
        fenced: read(dir, FENCED)?, absent: read(dir, ABSENT)? };
    if let Some(i) = &s.intent {
        let c = inspect(dir, id)?.ok_or(Error::Invalid)?;
        if !i.valid(&c, &inspect_intent(dir, id)?) { return Err(Error::Invalid); }
    }
    if s.bound.as_ref().is_some_and(|b| s.intent.as_ref() != Some(&b.custody) || b.group.ino == 0
        || b.group.dev != b.custody.root.dev)
        || s.fenced.as_ref().is_some_and(|f| s.bound.as_ref() != Some(&f.bound) || f.launch_fence == [0; 32])
        || s.absent.as_ref().is_some_and(|a| s.fenced.as_ref() != Some(&a.fenced)
            || a.populated || !a.removed)
    { return Err(Error::Invalid); }
    Ok(s)
}
pub(super) fn inspect_if_bound(dir: &Path, id: RunId) -> Result<(), Error> {
    state(dir, id).map(|_| ())
}
pub(super) fn require_released(dir: &Path, id: RunId) -> Result<(), Error> {
    let s = state(dir, id)?;
    if s.intent.is_some() && s.absent.is_none() { return Err(Error::Unresolved); }
    Ok(())
}
pub(super) fn require_journal_release(dir: &Path, id: RunId, view: &crate::rpc_supervisor::View)
    -> Result<(), Error> {
    let s = state(dir, id)?;
    if let Some(i) = &s.intent {
        let a = s.absent.ok_or(Error::Unresolved)?;
        let proof = hash(&a)?;
        if !view.nodes.iter().any(|n| n.participant == i.participant
            && n.absence.is_some_and(|v| v.process_absence == proof)) {
            return Err(Error::Invalid);
        }
    }
    Ok(())
}

fn populated(text: &str) -> Result<bool, Error> {
    let mut result = None;
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let name = parts.next().ok_or(Error::Invalid)?;
        let value = parts.next().ok_or(Error::Invalid)?;
        if parts.next().is_some() { return Err(Error::Invalid); }
        if name == "populated" {
            if result.is_some() { return Err(Error::Invalid); }
            result = Some(match value { "0" => false, "1" => true, _ => return Err(Error::Invalid) });
        } else if value.parse::<u64>().is_err() { return Err(Error::Invalid); }
    }
    result.ok_or(Error::Invalid)
}

fn checked_group(root: &Root, b: &Bound) -> Result<PathBuf, Error> {
    let path = root.group(&b.custody)?;
    if identity(&path)? != b.group || fs::symlink_metadata(&path)?.uid() != root.uid
        || small_text(&path.join("cgroup.type"), 64)?.trim() != "domain"
    { return Err(Error::Invalid); }
    Ok(path)
}

/// No arbitrary PID migration API. Only the trusted host may consume this
/// read-only launch target through a pre-exec containment implementation.
#[derive(Debug)]
pub struct LaunchTarget { path: PathBuf, participant: Participant }
impl LaunchTarget {
    pub fn path(&self) -> &Path { &self.path }
    pub fn participant(&self) -> Participant { self.participant }
}

/// The daemon must prove this exact generation cannot launch again and that
/// every possible runtime descendant was confined to this group from exec.
/// A process exit code or successful SSH return is not sufficient.
pub trait LaunchGate {
    fn fence_and_verify_containment(&mut self, participant: Participant, path: &Path) -> Option<[u8; 32]>;
}

impl PendingRun<'_> {
    /// Record immutable intent before mkdir. A crash before binding the actual
    /// inode remains quarantined; never adopt a pre-existing directory.
    pub fn prepare_local_cgroup(&self, root: &Root, participant: Participant)
        -> Result<LaunchTarget, Error>
    {
        no_journal(&self.path)?;
        let id = self.plan.id();
        let c = inspect(&self.path, id)?.ok_or(Error::Invalid)?;
        let i = Custody { version: 1, correlation: c.clone(), participant,
            root: root.identity, boot: root.boot.clone(), uid: root.uid };
        if participant.fence.node != self.plan.expected().coordinator
            || !i.valid(&c, &inspect_intent(&self.path, id)?)
            || state(&self.path, id)?.intent.is_some()
        { return Err(Error::Invalid); }
        let path = root.group(&i)?;
        write(&self.path, INTENT, &i)?;
        DirBuilder::new().mode(0o700).create(&path)?;
        let b = Bound { custody: i, group: identity(&path)? };
        let path = checked_group(root, &b)?;
        if populated(&small_text(&path.join("cgroup.events"), 4096)?)?
            || !fs::symlink_metadata(path.join("cgroup.kill"))?.is_file()
        { return Err(Error::Invalid); }
        write(&self.path, BOUND, &b)?;
        Ok(LaunchTarget { path, participant })
    }
}

/// One bounded stop step. Pending is not a release receipt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop { Pending, Absent([u8; 32]) }

impl RunStore {
    /// Hold the existing run-store lock throughout. Requires exact durable
    /// binding and current boot, plus an authenticated external launch fence.
    /// No untrusted path, no process-name or PID matching, no retries/sleep.
    pub fn stop_local_cgroup(&self, key: &RecoveryKey, root: &Root,
        participant: Participant, gate: &mut impl LaunchGate) -> Result<Stop, Error>
    {
        let c = self.f24_correlation(key.reservation)?.ok_or(Error::Invalid)?;
        if !key.matches(&c) { return Err(Error::Invalid); }
        let dir = self.runs.join(component(c.id)?);
        let s = state(&dir, c.id)?;
        let b = s.bound.ok_or(Error::Unresolved)?;
        if b.custody.participant != participant { return Err(Error::Invalid); }
        let path = root.group(&b.custody)?;
        let fence = gate.fence_and_verify_containment(participant, &path)
            .filter(|d| *d != [0; 32]).ok_or(Error::Unresolved)?;
        let f = match s.fenced {
            Some(f) if f.launch_fence == fence => f,
            Some(_) => return Err(Error::Invalid),
            None => {
                let f = Fenced { bound: b.clone(), launch_fence: fence };
                write(&dir, FENCED, &f)?;
                f
            }
        };
        if let Some(a) = s.absent {
            return match fs::symlink_metadata(&path) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Stop::Absent(hash(&a)?)),
                _ => Err(Error::Invalid),
            };
        }
        // A missing group without a durable successful removal is ambiguous
        // (including a crash after rmdir). Keep quarantined.
        let path = checked_group(root, &b)?;
        if populated(&small_text(&path.join("cgroup.events"), 4096)?)? {
            OpenOptions::new().write(true).open(path.join("cgroup.kill"))?.write_all(b"1")?;
            return Ok(Stop::Pending);
        }
        // Kernel rmdir rejects a populated cgroup or one with descendants.
        // Removal fences late joins to this unique name; never recreate it.
        fs::remove_dir(&path)?;
        let a = Absent { fenced: f, populated: false, removed: true };
        write(&dir, ABSENT, &a)?;
        Ok(Stop::Absent(hash(&a)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn populated_requires_exact_positive_kernel_field() {
        assert!(matches!(populated("populated 0\nfrozen 0\n"), Ok(false)));
        assert!(matches!(populated("populated 1\nfrozen 0\n"), Ok(true)));
        for bad in ["", "frozen 0", "populated 2", "populated 0\npopulated 1", "populated 0 extra"] {
            assert!(populated(bad).is_err());
        }
    }
    #[test]
    fn only_real_unified_mount_without_nested_substitutes() {
        let root = Path::new("/sys/fs/cgroup/rust-ai");
        let line = "1 0 0:1 / /sys/fs/cgroup rw - cgroup2 cgroup rw";
        assert!(verify_mount(root, line).is_ok());
        assert!(verify_mount(root, &line.replace("cgroup2", "tmpfs")).is_err());
        let nested = format!("{line}\n2 1 0:2 / /sys/fs/cgroup/rust-ai/x rw - tmpfs tmpfs rw");
        assert!(verify_mount(root, &nested).is_err());
        assert!(verify_mount(root, "").is_err());
        assert!(Root::open(Path::new(MOUNT)).is_err());
    }
}
