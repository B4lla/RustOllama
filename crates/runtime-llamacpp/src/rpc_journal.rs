//! F20: durable host boundary for the joint RPC lifecycle. No sockets, process
//! launch, model payloads, or authority are created here. A returned intent
//! must still be dispatched by the authenticated host to its exact fence.
use crate::{
    distributed::{Placement, RunReceipt},
    rpc_supervisor::{
        self, Absence, Checkpoint, Fence, Intent, Pulse, Quality, Ready, Renewal, Spec, Supervisor,
        View,
    },
};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

const VERSION: u16 = 1;
const MAX_RECORD_BYTES: usize = 256 * 1024;
const LOCK: &str = "rpc-journal.lock";
const STATE: &str = "rpc-journal.json";

#[derive(Debug)]
pub enum Error {
    UnsafeDirectory,
    UnsupportedPlatform,
    Busy,
    Exists,
    Missing,
    Corrupt,
    Version,
    Limit,
    Quarantined,
    Storage(io::Error),
    Supervisor(rpc_supervisor::Error),
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Storage(error)
    }
}

impl From<rpc_supervisor::Error> for Error {
    fn from(error: rpc_supervisor::Error) -> Self {
        Self::Supervisor(error)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    version: u16,
    digest: [u8; 32],
    // Digest covers these exact bytes, not a deserialized or canonicalized object.
    payload: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    revision: u64,
    checkpoint: Checkpoint,
}

/// Inputs from the trusted host, not from an unverified peer or model.
pub enum Event<'a> {
    Ready(Ready),
    Heartbeat(Pulse),
    Renew(Renewal),
    Placement(Placement),
    Finished {
        receipt: &'a RunReceipt,
        quality: Quality,
    },
    Cancel,
    LaunchFailed(Fence),
    Disconnected(Fence),
    Revoked(Fence),
    Absent(Absence),
}

#[derive(Debug, PartialEq, Eq)]
pub struct DispatchBatch {
    pub revision: u64,
    /// Available only after the new state has been written and synced.
    pub intents: Vec<Intent>,
}

/// A host adapter may have failed before or after handing off an effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DispatchUnconfirmed;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DispatchObservation {
    pub intent: Intent,
    /// Host acknowledgement alone is not Ready, Absent or a release receipt.
    pub disposition: Result<(), DispatchUnconfirmed>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct DriveReport {
    pub observations: Vec<DispatchObservation>,
    pub view: View,
}

struct Lease(File);

impl Drop for Lease {
    fn drop(&mut self) {
        // Release the open-file-description lock even if a concurrent fork
        // briefly inherited a CLOEXEC descriptor before that child execs.
        let _ = FileExt::unlock(&self.0);
    }
}

/// One run per private directory. The lock is held for this object's lifetime.
/// Do not delete the lock or reuse the directory for a different incarnation.
pub struct Journal {
    root: PathBuf,
    _lease: Lease,
    supervisor: Supervisor,
    revision: u64,
    quarantined: bool,
}

impl Journal {
    pub fn begin(root: &Path, spec: Spec, now: u64) -> Result<Self, Error> {
        let (root, lease) = lock(root, true)?;
        match fs::symlink_metadata(root.join(STATE)) {
            Ok(_) => return Err(Error::Exists),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        #[cfg(all(target_os = "linux", feature = "f24-experiments"))]
        crate::rpc_store::f24::linux_cgroup::require_admission(&root, &spec)
            .map_err(|_| Error::Quarantined)?;
        let supervisor = Supervisor::new(spec, now)?;
        write_record(&root, &supervisor, 1, true)?;
        Ok(Self {
            root,
            _lease: lease,
            supervisor,
            revision: 1,
            quarantined: false,
        })
    }

    /// Reopen solely for stop and reconciliation. Never reissue Start, even
    /// if the previous holder crashed after commit but before returning it.
    /// New monotonic origins can begin at the returned view's clock floor.
    pub fn recover(root: &Path, now: u64) -> Result<Self, Error> {
        let (root, lease) = lock(root, false)?;
        let saved = read_record(&root)?;
        let now = now.max(saved.checkpoint.saved_now());
        let supervisor = Supervisor::recover(saved.checkpoint, now)?;
        let revision = saved.revision.checked_add(1).ok_or(Error::Limit)?;
        write_record(&root, &supervisor, revision, false)?;
        Ok(Self {
            root,
            _lease: lease,
            supervisor,
            revision,
            quarantined: false,
        })
    }

    /// Diagnostic view. A quarantined handle cannot be used to dispatch or
    /// acknowledge anything; inspect only with a freshly reopened journal.
    pub fn view(&self) -> Result<View, Error> {
        self.ensure_live()?;
        Ok(self.supervisor.view())
    }

    pub fn poll(&mut self, now: u64) -> Result<DispatchBatch, Error> {
        self.ensure_live()?;
        let mut next = self.supervisor.clone();
        let intents = next.poll(now);
        // Even a repeatable Stop goes through this boundary; no Start can
        // escape on a failed or uncertain write.
        self.commit(next)?;
        Ok(DispatchBatch {
            revision: self.revision,
            intents: intents?,
        })
    }

    /// Drive one batch through a trusted host adapter. It must authenticate
    /// and enforce the exact fence/grant before effects; never pass a peer-
    /// supplied dispatcher. If a launch outcome is uncertain, do not send
    /// remaining Starts. Commit the abort and attempt cleanup for every node.
    /// Stop delivery may be repeated; acceptance does not release a resource.
    pub fn drive(
        &mut self,
        now: u64,
        mut dispatch: impl FnMut(Intent) -> Result<(), DispatchUnconfirmed>,
    ) -> Result<DriveReport, Error> {
        let batch = self.poll(now)?;
        let mut observations = Vec::new();
        for intent in batch.intents {
            let disposition = dispatch(intent);
            observations.push(DispatchObservation {
                intent,
                disposition,
            });
            if let (Intent::Start { participant, .. }, Err(_)) = (intent, disposition) {
                self.event(Event::LaunchFailed(participant.fence), now)?;
                let cleanup = self.poll(now)?;
                for intent in cleanup.intents {
                    let disposition = dispatch(intent);
                    observations.push(DispatchObservation {
                        intent,
                        disposition,
                    });
                }
                break;
            }
        }
        Ok(DriveReport {
            observations,
            view: self.view()?,
        })
    }

    pub fn event(&mut self, event: Event<'_>, now: u64) -> Result<(), Error> {
        self.ensure_live()?;
        let mut next = self.supervisor.clone();
        let result = match event {
            Event::Ready(value) => next.ready(value, now),
            Event::Heartbeat(value) => next.heartbeat(value, now),
            Event::Renew(value) => next.renew(value, now),
            Event::Placement(value) => next.observe_placement(value, now),
            Event::Finished { receipt, quality } => {
                #[cfg(all(target_os = "linux", feature = "f24-experiments"))]
                crate::rpc_store::f24::linux_cgroup::require_completion(
                    &self.root, self.supervisor.view().id, receipt, quality,
                ).map_err(|_| Error::Quarantined)?;
                next.completed(receipt, quality, now)
            },
            Event::Cancel => next.cancel(now),
            Event::LaunchFailed(value) => next.launch_failed(value, now),
            Event::Disconnected(value) => next.lost(value, now),
            Event::Revoked(value) => next.revoked(value, now),
            Event::Absent(value) => {
                #[cfg(all(target_os = "linux", feature = "f24-experiments"))]
                crate::rpc_store::f24::linux_cgroup::require_absence(
                    &self.root, self.supervisor.view().id, &value,
                ).map_err(|_| Error::Quarantined)?;
                next.absent(value, now)
            },
        };
        // Some rejected events move the supervisor to Stopping. Persist that
        // transition before reporting the original domain error to the host.
        self.commit(next)?;
        result.map_err(Error::Supervisor)
    }

    fn ensure_live(&self) -> Result<(), Error> {
        if self.quarantined {
            return Err(Error::Quarantined);
        }
        Ok(())
    }

    fn commit(&mut self, next: Supervisor) -> Result<(), Error> {
        let old = self.supervisor.view();
        let mut new = next.view();
        new.now = old.now;
        // A no-op tick need not hit the disk. Its time floor remains enforced
        // here; reboot is stop-only regardless of the last persisted tick.
        if old != new {
            let revision = self.revision.checked_add(1).ok_or(Error::Limit)?;
            if let Err(error) = write_record(&self.root, &next, revision, false) {
                self.quarantined = true;
                return Err(error);
            }
            self.revision = revision;
        }
        self.supervisor = next;
        Ok(())
    }
}

/// Read the closed coordinator journal without taking over or persisting a
/// transition. An active writer holds the lock, so inspection returns Busy.
pub fn inspect(root: &Path) -> Result<(u64, View), Error> {
    let (root, _lease) = lock(root, false)?;
    let saved = read_record(&root)?;
    Ok((saved.revision, saved.checkpoint.saved_view()))
}

fn open_lock(path: &Path) -> Result<File, Error> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => Ok(OpenOptions::new().read(true).write(true).open(path)?),
        Ok(_) => Err(Error::UnsafeDirectory),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Err(Error::Missing),
        Err(error) => Err(error.into()),
    }
}

fn lock(root: &Path, create: bool) -> Result<(PathBuf, Lease), Error> {
    validate_private_root(root)?;
    let root = root.canonicalize()?;
    let path = root.join(LOCK);
    let handle = if create {
        match OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => open_lock(&path)?,
            Err(error) => return Err(error.into()),
        }
    } else {
        open_lock(&path)?
    };
    if !handle.metadata()?.is_file() {
        return Err(Error::UnsafeDirectory);
    }
    match FileExt::try_lock_exclusive(&handle) {
        Ok(()) => Ok((root, Lease(handle))),
        Err(error) if error.raw_os_error() == fs2::lock_contended_error().raw_os_error() => {
            Err(Error::Busy)
        }
        Err(error) => Err(Error::Storage(error)),
    }
}

#[cfg(unix)]
fn validate_private_root(root: &Path) -> Result<(), Error> {
    use std::os::unix::fs::PermissionsExt;
    let metadata = fs::symlink_metadata(root)?;
    if !metadata.is_dir() || metadata.permissions().mode() & 0o077 != 0 {
        return Err(Error::UnsafeDirectory);
    }
    Ok(())
}

#[cfg(not(unix))]
fn validate_private_root(_: &Path) -> Result<(), Error> {
    // No claim of authenticated ACLs or directory sync on other platforms.
    Err(Error::UnsupportedPlatform)
}

fn digest(payload: &str) -> [u8; 32] {
    Sha256::digest(payload.as_bytes()).into()
}

fn write_record(root: &Path, next: &Supervisor, revision: u64, initial: bool) -> Result<(), Error> {
    let dst = root.join(STATE);
    if !initial && !fs::symlink_metadata(&dst)?.is_file() {
        return Err(Error::UnsafeDirectory);
    }
    let payload = serde_json::to_string(&Saved {
        revision,
        checkpoint: next.checkpoint(),
    })
    .map_err(|_| Error::Corrupt)?;
    let record = serde_json::to_vec(&Envelope {
        version: VERSION,
        digest: digest(&payload),
        payload,
    })
    .map_err(|_| Error::Corrupt)?;
    if record.len() > MAX_RECORD_BYTES {
        return Err(Error::Limit);
    }
    let mut stage = NamedTempFile::new_in(root)?;
    stage.write_all(&record)?;
    stage.as_file().sync_all()?;
    if initial {
        stage.persist_noclobber(&dst).map_err(|error| error.error)?;
    } else {
        stage.persist(&dst).map_err(|error| error.error)?;
    }
    // A failure after rename is uncertain. No outbound intent may be released.
    File::open(root)?.sync_all()?;
    Ok(())
}

fn read_record(root: &Path) -> Result<Saved, Error> {
    let path = root.join(STATE);
    let metadata = match fs::symlink_metadata(&path) {
        Ok(value) => value,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Err(Error::Missing),
        Err(error) => return Err(error.into()),
    };
    if !metadata.is_file() {
        return Err(Error::UnsafeDirectory);
    }
    if metadata.len() > MAX_RECORD_BYTES as u64 {
        return Err(Error::Limit);
    }
    let mut bytes = Vec::new();
    File::open(&path)?
        .take((MAX_RECORD_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_RECORD_BYTES {
        return Err(Error::Limit);
    }
    let record: Envelope = serde_json::from_slice(&bytes).map_err(|_| Error::Corrupt)?;
    if record.version != VERSION {
        return Err(Error::Version);
    }
    if digest(&record.payload) != record.digest {
        return Err(Error::Corrupt);
    }
    let saved: Saved = serde_json::from_str(&record.payload).map_err(|_| Error::Corrupt)?;
    if saved.revision == 0 {
        return Err(Error::Corrupt);
    }
    Ok(saved)
}
