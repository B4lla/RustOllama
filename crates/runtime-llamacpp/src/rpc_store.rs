//! Durable, single-host admission barrier for distributed attempts.
//! The private instance root must be owned and controlled by the trusted host.
//! Every cooperating reservation authority must use this barrier before
//! acquiring resources; it does not authenticate peers or reserve OS memory.
use crate::{
    rpc_admission::{self, ActiveSnapshot, ReservationReceipt, ReviewedPlan},
    rpc_journal::{self, Journal},
    rpc_supervisor::{NodeState, Phase, Policy, RunId},
};
use fs2::FileExt;
use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

const MAX_RUNS: usize = 256;

#[derive(Debug)]
pub enum Error {
    Invalid,
    Busy,
    Unresolved,
    Limit,
    Io(io::Error),
    Journal(rpc_journal::Error),
    Admission(rpc_admission::Error),
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

fn private_dir(path: &Path) -> Result<(), Error> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() || meta.permissions().mode() & 0o077 != 0 {
        return Err(Error::Invalid);
    }
    Ok(())
}

fn component(id: RunId) -> Result<String, Error> {
    if id.incarnation == 0 || id.job == 0 {
        return Err(Error::Invalid);
    }
    Ok(format!("{}-{}", id.incarnation, id.job))
}

fn parse(name: &str) -> Result<RunId, Error> {
    let (a, b) = name.split_once('-').ok_or(Error::Invalid)?;
    let id = RunId {
        incarnation: a.parse().map_err(|_| Error::Invalid)?,
        job: b.parse().map_err(|_| Error::Invalid)?,
    };
    if component(id)? != name {
        return Err(Error::Invalid);
    }
    Ok(id)
}

fn scan(runs: &Path) -> Result<usize, Error> {
    let mut count = 0;
    for entry in fs::read_dir(runs)? {
        count += 1;
        if count > MAX_RUNS {
            return Err(Error::Limit);
        }
        let entry = entry?;
        let name = entry.file_name();
        let id = parse(name.to_str().ok_or(Error::Invalid)?)?;
        let path = entry.path();
        private_dir(&path)?;
        let (_, view) = rpc_journal::inspect(&path).map_err(Error::Journal)?;
        if view.id != id {
            return Err(Error::Invalid);
        }
        if view.phase != Phase::Terminal
            || view.nodes.iter().any(|node| node.state != NodeState::Absent)
        {
            return Err(Error::Unresolved);
        }
    }
    Ok(count)
}

/// Exclusive cooperative admission lock. Kept outside rpc-runs so the
/// existing offline inventory can still detect incomplete intent directories.
pub struct RunStore {
    runs: PathBuf,
    lock: File,
}

impl Drop for RunStore {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.lock);
    }
}

impl RunStore {
    pub fn open(root: &Path) -> Result<Self, Error> {
        private_dir(root)?;
        let root = root.canonicalize()?;
        let path = root.join("rpc-admission.lock");
        let lock = match OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                let meta = fs::symlink_metadata(&path)?;
                if !meta.is_file() || meta.permissions().mode() & 0o077 != 0 {
                    return Err(Error::Invalid);
                }
                OpenOptions::new().read(true).write(true).open(&path)?
            }
            Err(error) => return Err(error.into()),
        };
        match FileExt::try_lock_exclusive(&lock) {
            Ok(()) => {}
            Err(error) if error.raw_os_error() == fs2::lock_contended_error().raw_os_error() => {
                return Err(Error::Busy);
            }
            Err(error) => return Err(error.into()),
        }
        let runs = root.join("rpc-runs");
        match DirBuilder::new().mode(0o700).create(&runs) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
        private_dir(&runs)?;
        File::open(&root)?.sync_all()?;
        Ok(Self { runs, lock })
    }

    /// Persist the attempt marker *before* any external reservation. An
    /// abandoned or partial marker blocks admission even across restart.
    /// No implicit rollback: the authority must reconcile possible effects.
    pub fn prepare(&mut self, plan: &ReviewedPlan) -> Result<PendingRun<'_>, Error> {
        if plan.is_local() {
            return Err(Error::Invalid);
        }
        if scan(&self.runs)? >= MAX_RUNS {
            return Err(Error::Limit);
        }
        let id = plan.id();
        let path = self.runs.join(component(id)?);
        DirBuilder::new().mode(0o700).create(&path)?;
        File::open(&self.runs)?.sync_all()?;
        Ok(PendingRun {
            _store: self,
            path,
            id,
            review: plan.review(),
        })
    }

    /// Existing journals may only be recovered for stop/reconciliation.
    /// An incomplete marker without a journal cannot prove release.
    pub fn recover(&mut self, id: RunId, now: u64) -> Result<Journal, Error> {
        let path = self.runs.join(component(id)?);
        private_dir(&path)?;
        let (_, view) = rpc_journal::inspect(&path).map_err(Error::Journal)?;
        if view.id != id {
            return Err(Error::Invalid);
        }
        Journal::recover(&path, now).map_err(Error::Journal)
    }
}

#[must_use]
pub struct PendingRun<'a> {
    _store: &'a mut RunStore,
    path: PathBuf,
    id: RunId,
    review: crate::distributed::Digest,
}

impl PendingRun<'_> {
    /// Call only after the external reservation authority has obtained all
    /// receipts and re-read active sessions. On any failure the durable
    /// marker is intentionally retained; do not retry or remove it blindly.
    pub fn admit(
        self,
        plan: &ReviewedPlan,
        receipts: &[ReservationReceipt],
        active: ActiveSnapshot<'_>,
        policy: Policy,
        now: u64,
    ) -> Result<Journal, Error> {
        if plan.id() != self.id || plan.review() != self.review {
            return Err(Error::Invalid);
        }
        let spec = plan
            .admit(receipts, active, policy, now)
            .map_err(Error::Admission)?;
        Journal::begin(&self.path, spec, now).map_err(Error::Journal)
    }
}
