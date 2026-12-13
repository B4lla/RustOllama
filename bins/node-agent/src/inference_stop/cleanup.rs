//! Linux cgroup-v2 cleanup evidence for a trusted, exclusively owned launch
//! boundary. No PID scanning, shell, migration or launch implementation.
//! The caller MUST establish containment before any process starts and seal
//! the launch path (including in-flight launch) before retirement. An empty
//! group without that contract is not evidence of process-tree absence.
use super::{attempt, stop_intent};
use ai_runtime_llamacpp::{
    rpc_route_ledger::LocalGrantClosed,
    rpc_supervisor::{Absence, Participant},
};
use ai_ipc::credential_result::{inference_stop::Evidence, Hash};
use sha2::{Digest, Sha256};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

const ROOT: &str = "/sys/fs/cgroup";
const MAX_EVENTS: usize = 4096;
const MAX_MOUNTINFO: usize = 256 * 1024;

#[derive(Debug)]
pub enum Error {
    Binding,
    Unverified,
    Populated,
    Io(io::Error),
}
impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self { Self::Io(error) }
}

fn bounded(path: &Path, max: usize) -> Result<String, Error> {
    let mut value = String::new();
    File::open(path)?.take((max + 1) as u64).read_to_string(&mut value)?;
    if value.len() > max { return Err(Error::Unverified); }
    Ok(value)
}

fn unified_mount(mountinfo: &str) -> bool {
    let mut found = 0;
    for line in mountinfo.lines() {
        let Some((left, right)) = line.split_once(" - ") else { return false; };
        let mut fields = left.split_whitespace();
        let Some(root) = fields.nth(3) else { return false; };
        let Some(target) = fields.next() else { return false; };
        if target == ROOT {
            if root != "/" || right.split_whitespace().next() != Some("cgroup2") {
                return false;
            }
            found += 1;
        }
    }
    found == 1
}

fn populated(events: &str) -> Result<bool, Error> {
    let mut result = None;
    for line in events.lines() {
        let mut fields = line.split_whitespace();
        let key = fields.next().ok_or(Error::Unverified)?;
        let value = fields.next().ok_or(Error::Unverified)?;
        if fields.next().is_some() { return Err(Error::Unverified); }
        if key == "populated" {
            if result.is_some() { return Err(Error::Unverified); }
            result = Some(match value {
                "0" => false, "1" => true, _ => return Err(Error::Unverified),
            });
        }
    }
    result.ok_or(Error::Unverified)
}

fn checked_group(path: &Path) -> Result<fs::Metadata, Error> {
    let root = Path::new(ROOT);
    let rel = path.strip_prefix(root).map_err(|_| Error::Binding)?;
    if rel.as_os_str().is_empty()
        || rel.components().any(|c| !matches!(c, std::path::Component::Normal(_)))
        || fs::canonicalize(path)? != path
        || !unified_mount(&bounded(Path::new("/proc/self/mountinfo"), MAX_MOUNTINFO)?)
    { return Err(Error::Unverified); }
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || metadata.dev() != fs::metadata(root)?.dev() {
        return Err(Error::Unverified);
    }
    Ok(metadata)
}

fn boot_id() -> Result<String, Error> {
    let value = bounded(Path::new("/proc/sys/kernel/random/boot_id"), 64)?;
    let value = value.trim();
    if value.len() != 36 || !value.bytes().enumerate().all(|(i, b)| {
        if [8, 13, 18, 23].contains(&i) { b == b'-' } else { b.is_ascii_hexdigit() }
    }) { return Err(Error::Unverified); }
    Ok(value.to_owned())
}

/// Durable metadata, not permission to access a cgroup or proof of absence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupIdentity {
    participant: Participant,
    path: PathBuf,
    dev: u64,
    ino: u64,
    boot: String,
}
impl GroupIdentity {
    pub fn participant(&self) -> Participant { self.participant }
    pub fn path(&self) -> &Path { &self.path }
    pub(super) fn valid(&self) -> bool {
        let root = Path::new(ROOT);
        self.ino != 0 && self.boot.len() == 36 && self.path.to_str().is_some()
            && self.path.strip_prefix(root).is_ok_and(|rel| {
                !rel.as_os_str().is_empty()
                    && rel.components().all(|c| matches!(c, std::path::Component::Normal(_)))
            })
    }
}

/// The owner retains this object until positive retirement or independent
/// crash reconciliation. Missing paths or a replaced inode never count.
pub struct OwnedGroup {
    participant: Participant,
    path: PathBuf,
    dev: u64,
    ino: u64,
    boot: String,
    sealed: bool,
    retired: bool,
}

#[derive(Debug)]
pub struct ProcessClosed {
    participant: Participant,
    evidence: Hash,
}

impl OwnedGroup {
    /// Explicit local review. The group must be dedicated to this exact
    /// participant; no other actor may migrate tasks into/out of it or
    /// replace its path. This function does not install those controls.
    pub fn attach_reviewed(
        participant: Participant, path: &Path, containment_reviewed: bool,
    ) -> Result<Self, Error> {
        if !containment_reviewed || attempt(stop_intent(participant)).is_err() {
            return Err(Error::Binding);
        }
        let metadata = checked_group(path)?;
        if populated(&bounded(&path.join("cgroup.events"), MAX_EVENTS)?)? {
            return Err(Error::Populated);
        }
        Ok(Self { participant, path: path.to_owned(), dev: metadata.dev(),
            ino: metadata.ino(), boot: boot_id()?, sealed: false, retired: false })
    }

    pub fn identity(&self) -> GroupIdentity {
        GroupIdentity { participant: self.participant, path: self.path.clone(),
            dev: self.dev, ino: self.ino, boot: self.boot.clone() }
    }

    /// Reopen only the exact persisted group on the same kernel boot.
    /// Missing/replaced groups remain unresolved, even if a reboot occurred.
    /// Caller independently fences all previous launch/migration authority.
    pub fn reopen_for_cleanup(identity: &GroupIdentity, prior_launch_fenced: bool) -> Result<Self, Error> {
        if !prior_launch_fenced || !identity.valid() || boot_id()? != identity.boot {
            return Err(Error::Unverified);
        }
        let metadata = checked_group(&identity.path)?;
        if (metadata.dev(), metadata.ino()) != (identity.dev, identity.ino) {
            return Err(Error::Unverified);
        }
        Ok(Self { participant: identity.participant, path: identity.path.clone(), dev: identity.dev,
            ino: identity.ino, boot: identity.boot.clone(), sealed: true, retired: false })
    }

    pub(super) fn verify(&self) -> Result<(), Error> {
        if self.retired || boot_id()? != self.boot { return Err(Error::Unverified); }
        let metadata = checked_group(&self.path)?;
        if (metadata.dev(), metadata.ino()) != (self.dev, self.ino) {
            return Err(Error::Unverified);
        }
        Ok(())
    }

    /// Set a reviewed host-memory limit before launch, on the exact empty
    /// dedicated group. Does not limit device VRAM or prove GPU isolation.
    pub fn limit_host_memory(&self, bytes: u64) -> Result<(), Error> {
        if self.sealed || bytes == 0 { return Err(Error::Binding); }
        self.verify()?;
        if populated(&bounded(&self.path.join("cgroup.events"), MAX_EVENTS)?)? {
            return Err(Error::Populated);
        }
        let path = self.path.join("memory.max");
        let mut file = OpenOptions::new().write(true).open(&path)?;
        file.write_all(bytes.to_string().as_bytes())?;
        drop(file);
        self.verify()?;
        if bounded(&path, MAX_EVENTS)?.trim().parse::<u64>().ok() != Some(bytes) {
            return Err(Error::Unverified);
        }
        Ok(())
    }

    /// Request termination for the sealed, exact reviewed subtree using
    /// the kernel cgroup.kill interface. Success is not process absence.
    pub fn request_kill(&self) -> Result<(), Error> {
        if !self.sealed { return Err(Error::Unverified); }
        self.verify()?;
        if !populated(&bounded(&self.path.join("cgroup.events"), MAX_EVENTS)?)? {
            return Ok(());
        }
        let mut file = OpenOptions::new().write(true).open(self.path.join("cgroup.kill"))?;
        file.write_all(b"1")?;
        self.verify()
    }

    /// Trusted launch owner confirms no pending launch or future migration.
    /// Irreversible within this handle; not a kernel launch fence by itself.
    pub fn seal(&mut self, no_pending_launch: bool) -> Result<(), Error> {
        if !no_pending_launch || self.retired { return Err(Error::Unverified); }
        self.sealed = true;
        Ok(())
    }

    /// Positive cgroup.events observation AND successful rmdir of the exact
    /// empty group. Populated, inaccessible or missing group retains doubt.
    /// No destructive recursive removal or killing arbitrary PID.
    pub fn retire(&mut self) -> Result<ProcessClosed, Error> {
        if !self.sealed || self.retired { return Err(Error::Unverified); }
        self.verify()?;
        let meta = checked_group(&self.path)?;
        if (meta.dev(), meta.ino()) != (self.dev, self.ino) { return Err(Error::Unverified); }
        if populated(&bounded(&self.path.join("cgroup.events"), MAX_EVENTS)?)? {
            return Err(Error::Populated);
        }
        let after = checked_group(&self.path)?;
        if (after.dev(), after.ino()) != (self.dev, self.ino) { return Err(Error::Unverified); }
        fs::remove_dir(&self.path)?;
        self.retired = true;
        let mut hash = Sha256::new();
        hash.update(b"rustollama.f23.cgroup-v2-empty-removed.v1");
        hash.update(attempt(stop_intent(self.participant)).map_err(|_| Error::Binding)?);
        hash.update(self.dev.to_be_bytes());
        hash.update(self.ino.to_be_bytes());
        hash.update(self.boot.as_bytes());
        Ok(ProcessClosed { participant: self.participant, evidence: hash.finalize().into() })
    }
}

/// Join positive observations for the same participant. The reservation
/// release digest MUST originate from the real reservation owner; this
/// module has no physical or scheduler reservation authority. The local
/// grant token covers only the worker's own registry, never its peer.
pub fn compose_absence(
    participant: Participant,
    process: &ProcessClosed,
    grant: Option<&LocalGrantClosed>,
    reservation_release: Hash,
) -> Result<Absence, Error> {
    if process.participant != participant || reservation_release == [0; 32]
        || grant.is_some() != participant.data.is_some()
        || grant.is_some_and(|g| g.participant() != participant)
    { return Err(Error::Binding); }
    super::absence_from_evidence(stop_intent(participant), Evidence {
        process_absence: process.evidence,
        data_closed: grant.map(LocalGrantClosed::evidence),
        reservation_release,
    }).map_err(|_| Error::Binding)
}

#[cfg(test)]
pub(super) fn fixture_process_closed(participant: Participant) -> ProcessClosed {
    ProcessClosed { participant, evidence: [9; 32] }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_exact_positive_empty_observation_is_accepted() {
        assert!(matches!(populated("populated 0\nfrozen 0\n"), Ok(false)));
        assert!(matches!(populated("populated 1\n"), Ok(true)));
        for bad in ["", "frozen 0\n", "populated 0\npopulated 0\n", "populated 2\n", "populated 0 1\n"] {
            assert!(populated(bad).is_err());
        }
    }
    #[test]
    fn composed_receipt_requires_same_process_and_positive_reservation() {
        use ai_runtime_llamacpp::rpc_supervisor::{Fence, RunId, DataGrant};
        let p = Participant {
            fence: Fence { run: RunId { incarnation: 1, job: 1 }, node: 1, peer_epoch: 2, generation: 3 },
            reservation: [1; 32], expires_at: 100, data: None,
        };
        let observed = ProcessClosed { participant: p, evidence: [2; 32] };
        let valid = compose_absence(p, &observed, None, [3; 32]).unwrap_or_else(|_| panic!("fixture"));
        assert_eq!(valid.process_absence, [2; 32]);
        assert_eq!(valid.reservation_release, [3; 32]);
        assert!(compose_absence(p, &observed, None, [0; 32]).is_err());
        assert!(compose_absence(Participant { reservation: [4; 32], ..p }, &observed, None, [3; 32]).is_err());
        let remote = Participant { data: Some(DataGrant { link: 1, route_evidence: [4; 32],
            grant: [5; 32], isolation_review: [6; 32] }), ..p };
        let remote_process = ProcessClosed { participant: remote, evidence: [2; 32] };
        assert!(compose_absence(remote, &remote_process, None, [3; 32]).is_err());
    }

    #[test]
    fn mount_requires_full_unique_unified_root() {
        let valid = "1 0 0:25 / /sys/fs/cgroup rw - cgroup2 cgroup rw";
        assert!(unified_mount(valid));
        assert!(!unified_mount(&format!("{valid}\n{valid}")));
        assert!(!unified_mount("1 0 0:25 /partial /sys/fs/cgroup rw - cgroup2 cgroup rw"));
        assert!(!unified_mount("1 0 0:25 / /sys/fs/cgroup rw - tmpfs tmpfs rw"));
    }
}
