//! Durable, single-host admission barrier for distributed attempts.
//! The private instance root must be owned and controlled by the trusted host.
//! Every cooperating reservation authority must use this barrier before
//! acquiring resources; it does not authenticate peers or reserve OS memory.
use crate::{
    rpc_admission::{self, ActiveSnapshot, NodeAllocation, ReservationReceipt, ReviewedPlan},
    rpc_journal::{self, Journal},
    rpc_supervisor::{End, NodeState, Phase, Policy, RunId},
};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

#[cfg(feature = "f24-experiments")]
pub mod f24;

pub const MAX_RUNS: usize = 256;
const MAX_MARKER_BYTES: usize = 64 * 1024;
const MARKER: &str = "reservation-intent.json";
const RELEASE: &str = "reservation-release.json";
const SCHEDULE: &str = "schedule-binding.json";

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

/// Non-authoritative record of requested reservations, written before any
/// external effects. It contains no grants or proof of actual allocation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReservationIntent {
    pub version: u16,
    pub id: RunId,
    pub review: crate::distributed::Digest,
    pub allocations: Vec<NodeAllocation>,
}

impl ReservationIntent {
    fn valid(&self, id: RunId) -> bool {
        let mut nodes = std::collections::BTreeSet::new();
        let mut pools = std::collections::BTreeSet::new();
        self.version == 1
            && self.id == id
            && self.review != [0; 32]
            && (2..=crate::rpc_supervisor::MAX_NODES).contains(&self.allocations.len())
            && self.allocations.iter().all(|a| {
                a.node != 0
                    && a.peer_epoch != 0
                    && a.peer_evidence != [0; 32]
                    && nodes.insert(a.node)
                    && !a.pools.is_empty()
                    && a.pools.len() <= crate::rpc_supervisor::MAX_DEVICES
                    && a.pools
                        .iter()
                        .all(|(pool, bytes)| *pool != 0 && *bytes != 0 && pools.insert(*pool))
            })
            && pools.len() <= crate::rpc_supervisor::MAX_DEVICES
    }
}

fn write_intent(path: &Path, intent: &ReservationIntent) -> Result<(), Error> {
    if !intent.valid(intent.id) {
        return Err(Error::Invalid);
    }
    let bytes = serde_json::to_vec(intent).map_err(|_| Error::Invalid)?;
    if bytes.len() > MAX_MARKER_BYTES {
        return Err(Error::Limit);
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path.join(MARKER))?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    File::open(path)?.sync_all()?;
    Ok(())
}

/// Inspect the exact reservation request after an interrupted prepare.
/// A missing or corrupt marker never means that resources were released.
pub fn inspect_intent(path: &Path, id: RunId) -> Result<ReservationIntent, Error> {
    private_dir(path)?;
    let marker = path.join(MARKER);
    let meta = fs::symlink_metadata(&marker)?;
    if !meta.is_file() || meta.permissions().mode() & 0o077 != 0 {
        return Err(Error::Invalid);
    }
    let mut bytes = Vec::new();
    File::open(marker)?
        .take(MAX_MARKER_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_MARKER_BYTES {
        return Err(Error::Limit);
    }
    let intent: ReservationIntent = serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)?;
    if !intent.valid(id) {
        return Err(Error::Invalid);
    }
    Ok(intent)
}

/// Positive proof from the external authority that the exact reservation
/// intent has no remaining resources, grant or in-flight acquisition.
/// These values are not authenticated by this store. Never accept them from
/// CLI, IPC or an unverified remote node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleasedAllocation {
    pub allocation: NodeAllocation,
    pub reservation_absence: crate::distributed::Digest,
    pub grant_absence: crate::distributed::Digest,
    pub acquisition_fenced: crate::distributed::Digest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReservationRelease {
    pub version: u16,
    pub id: RunId,
    pub review: crate::distributed::Digest,
    pub released: Vec<ReleasedAllocation>,
}

impl ReservationRelease {
    fn valid(&self, intent: &ReservationIntent) -> bool {
        if self.version != 1
            || self.id != intent.id
            || self.review != intent.review
            || self.released.len() != intent.allocations.len()
        {
            return false;
        }
        let mut nodes = std::collections::BTreeSet::new();
        self.released.iter().all(|receipt| {
            nodes.insert(receipt.allocation.node)
                && intent.allocations.contains(&receipt.allocation)
                && receipt.reservation_absence != [0; 32]
                && receipt.grant_absence != [0; 32]
                && receipt.acquisition_fenced != [0; 32]
        })
    }
}

/// A journal must never be replaced by a release record. If one exists,
/// including a corrupted or inaccessible one, only journal recovery applies.
fn no_journal(path: &Path) -> Result<(), Error> {
    match fs::symlink_metadata(path.join("rpc-journal.json")) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
        Ok(_) => Err(Error::Unresolved),
    }
}

pub fn inspect_release(path: &Path, id: RunId) -> Result<Option<ReservationRelease>, Error> {
    private_dir(path)?;
    let release = path.join(RELEASE);
    let meta = match fs::symlink_metadata(&release) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
        Ok(meta) => meta,
    };
    if !meta.is_file() || meta.permissions().mode() & 0o077 != 0 {
        return Err(Error::Invalid);
    }
    no_journal(path)?;
    let intent = inspect_intent(path, id)?;
    let mut bytes = Vec::new();
    File::open(release)?
        .take(MAX_MARKER_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_MARKER_BYTES {
        return Err(Error::Limit);
    }
    let record: ReservationRelease = serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)?;
    if !record.valid(&intent) {
        return Err(Error::Invalid);
    }
    Ok(Some(record))
}

/// Durable identity of a scheduled occurrence. The scope hash covers all
/// owner/workspace/project/conversation fields. Revisions and attempts are
/// evidence, not part of occurrence uniqueness.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleBinding {
    pub version: u16,
    pub id: RunId,
    pub review: crate::distributed::Digest,
    pub scope: crate::distributed::Digest,
    pub job: String,
    pub due_ms: u64,
    pub attempt: u32,
    pub worker: String,
    pub revision: crate::distributed::Digest,
    pub policy: crate::distributed::Digest,
    pub model: crate::distributed::Digest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ScheduledOutcome {
    Success,
    Failed,
    Cancelled,
}

fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

impl ScheduleBinding {
    fn valid(&self, id: RunId) -> bool {
        self.version == 1
            && self.id == id
            && self.scope != [0; 32]
            && self.review != [0; 32]
            && self.revision != [0; 32]
            && self.policy != [0; 32]
            && self.model != [0; 32]
            && self.attempt > 0
            && identifier(&self.job)
            && identifier(&self.worker)
    }
}

/// Read-only metadata; never an authorization or permission to replay.
pub fn inspect_schedule(path: &Path, id: RunId) -> Result<Option<ScheduleBinding>, Error> {
    private_dir(path)?;
    let file = path.join(SCHEDULE);
    let meta = match fs::symlink_metadata(&file) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
        Ok(meta) => meta,
    };
    if !meta.is_file() || meta.permissions().mode() & 0o077 != 0 {
        return Err(Error::Invalid);
    }
    let mut bytes = Vec::new();
    File::open(file)?
        .take(MAX_MARKER_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_MARKER_BYTES {
        return Err(Error::Limit);
    }
    let binding: ScheduleBinding = serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)?;
    if !binding.valid(id) || inspect_intent(path, id)?.review != binding.review {
        return Err(Error::Invalid);
    }
    Ok(Some(binding))
}

/// Read-only, fully released historical result, including partial acquisition
/// failure. Busy, missing, inconsistent or nonterminal journals never count.
pub fn inspect_schedule_completion(
    path: &Path,
    id: RunId,
) -> Result<(ScheduleBinding, ScheduledOutcome), Error> {
    let binding = inspect_schedule(path, id)?.ok_or(Error::Invalid)?;
    if inspect_release(path, id)?.is_some() {
        return Ok((binding, ScheduledOutcome::Failed));
    }
    let (_, view) = rpc_journal::inspect(path).map_err(Error::Journal)?;
    if view.id != id
        || view.phase != Phase::Terminal
        || view
            .nodes
            .iter()
            .any(|node| node.state != NodeState::Absent || node.absence.is_none())
    {
        return Err(Error::Unresolved);
    }
    let outcome = match view.end {
        Some(End::Completed) => ScheduledOutcome::Success,
        Some(End::Cancelled) => ScheduledOutcome::Cancelled,
        Some(_) => ScheduledOutcome::Failed,
        None => return Err(Error::Invalid),
    };
    Ok((binding, outcome))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ScheduleHistoryEntry {
    pub binding: ScheduleBinding,
    pub outcome: Option<ScheduledOutcome>,
}

/// Offline inventory. No directories or lock files are created. The caller
/// must hold the host's exclusive instance lease, and must not run a writer
/// concurrently. Unknown or invalid state fails closed.
pub fn schedule_history(runs: &Path) -> Result<Vec<ScheduleHistoryEntry>, Error> {
    match fs::symlink_metadata(runs) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
        Ok(_) => private_dir(runs)?,
    }
    let mut result = Vec::new();
    let mut occurrences = std::collections::BTreeSet::new();
    for (index, entry) in fs::read_dir(runs)?.enumerate() {
        if index >= MAX_RUNS {
            return Err(Error::Limit);
        }
        let entry = entry?;
        let name = entry.file_name();
        let id = parse(name.to_str().ok_or(Error::Invalid)?)?;
        let path = entry.path();
        private_dir(&path)?;
        let Some(binding) = inspect_schedule(&path, id)? else {
            continue;
        };
        if !occurrences.insert((binding.scope, binding.job.clone(), binding.due_ms)) {
            return Err(Error::Invalid);
        }
        let outcome = match inspect_schedule_completion(&path, id) {
            Ok((_, outcome)) => Some(outcome),
            Err(Error::Unresolved | Error::Journal(rpc_journal::Error::Missing)) => None,
            Err(error) => return Err(error),
        };
        result.push(ScheduleHistoryEntry { binding, outcome });
    }
    result.sort_by_key(|entry| (entry.binding.id.incarnation, entry.binding.id.job));
    Ok(result)
}

fn scan(runs: &Path) -> Result<usize, Error> {
    let mut count = 0;
    for (index, entry) in fs::read_dir(runs)?.enumerate() {
        count = index + 1;
        if count > MAX_RUNS {
            return Err(Error::Limit);
        }
        let entry = entry?;
        let name = entry.file_name();
        let id = parse(name.to_str().ok_or(Error::Invalid)?)?;
        let path = entry.path();
        private_dir(&path)?;
        inspect_schedule(&path, id)?;
        #[cfg(feature = "f24-experiments")]
        f24::inspect(&path, id)?;
        #[cfg(all(feature = "f24-experiments", feature = "rpc-node-control"))]
        f24::leases::inspect_if_bound(&path, id)?;
        #[cfg(all(target_os = "linux", feature = "f24-experiments"))]
        f24::linux_cgroup::inspect_if_bound(&path, id)?;
        if let Some(release) = inspect_release(&path, id)? {
            #[cfg(all(target_os = "linux", feature = "f24-experiments"))]
            f24::linux_cgroup::require_partial_release(&path, id, &release)?;
            continue;
        }
        let (_, view) = rpc_journal::inspect(&path).map_err(Error::Journal)?;
        if view.id != id {
            return Err(Error::Invalid);
        }
        if view.phase != Phase::Terminal
            || view
                .nodes
                .iter()
                .any(|node| node.state != NodeState::Absent)
        {
            return Err(Error::Unresolved);
        }
        #[cfg(all(target_os = "linux", feature = "f24-experiments"))]
        f24::linux_cgroup::require_journal_release(&path, id, &view)?;
    }
    Ok(count)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecoveryTarget {
    Released,
    Journal,
    Pending(ReservationIntent),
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

    /// Re-read durable state under the exclusive admission lock. A host
    /// scheduler must treat every error as blocked, not as free capacity.
    /// This check alone does not reserve anything; use prepare before effects.
    pub fn check_admission(&self) -> Result<(), Error> {
        if scan(&self.runs)? >= MAX_RUNS {
            return Err(Error::Limit);
        }
        Ok(())
    }

    /// Called under the store lock, even after a scheduler restart. A
    /// terminal or released occurrence is still consumed; no automatic retry
    /// with a different RPC run ID, attempt or job revision is permitted.
    pub fn check_occurrence(
        &self,
        scope: crate::distributed::Digest,
        job: &str,
        due_ms: u64,
    ) -> Result<(), Error> {
        if scope == [0; 32] || !identifier(job) {
            return Err(Error::Invalid);
        }
        self.check_admission()?;
        for entry in fs::read_dir(&self.runs)? {
            let entry = entry?;
            let name = entry.file_name();
            let id = parse(name.to_str().ok_or(Error::Invalid)?)?;
            if inspect_schedule(&entry.path(), id)?.is_some_and(|binding| {
                binding.scope == scope && binding.job == job && binding.due_ms == due_ms
            }) {
                return Err(Error::Unresolved);
            }
        }
        Ok(())
    }

    pub fn prepare_scheduled(
        &mut self,
        plan: &ReviewedPlan,
        binding: &ScheduleBinding,
    ) -> Result<PendingRun<'_>, Error> {
        if !binding.valid(plan.id())
            || binding.review != plan.review()
            || binding.model != plan.workload().model
        {
            return Err(Error::Invalid);
        }
        self.check_occurrence(binding.scope, &binding.job, binding.due_ms)?;
        let pending = self.prepare(plan)?;
        let bytes = serde_json::to_vec(binding).map_err(|_| Error::Invalid)?;
        if bytes.len() > MAX_MARKER_BYTES {
            return Err(Error::Limit);
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(pending.path.join(SCHEDULE))?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        File::open(&pending.path)?.sync_all()?;
        Ok(pending)
    }

    pub fn schedule(&self, id: RunId) -> Result<Option<ScheduleBinding>, Error> {
        inspect_schedule(&self.runs.join(component(id)?), id)
    }

    /// Recover only a durable, fully released historical result. Neither an
    /// absent journal nor a timeout counts as completion. The partial
    /// acquisition release path has no successful inference outcome.
    pub fn schedule_completion(
        &self,
        id: RunId,
    ) -> Result<(ScheduleBinding, ScheduledOutcome), Error> {
        inspect_schedule_completion(&self.runs.join(component(id)?), id)
    }

    /// Persist the attempt marker *before* any external reservation. An
    /// abandoned or partial marker blocks admission even across restart.
    /// No implicit rollback: the authority must reconcile possible effects.
    pub fn prepare(&mut self, plan: &ReviewedPlan) -> Result<PendingRun<'_>, Error> {
        if plan.is_local() {
            return Err(Error::Invalid);
        }
        self.check_admission()?;
        let id = plan.id();
        let path = self.runs.join(component(id)?);
        DirBuilder::new().mode(0o700).create(&path)?;
        File::open(&self.runs)?.sync_all()?;
        write_intent(
            &path,
            &ReservationIntent {
                version: 1,
                id,
                review: plan.review(),
                allocations: plan.allocations().to_vec(),
            },
        )?;
        Ok(PendingRun {
            _store: self,
            path,
            plan: plan.clone(),
        })
    }

    /// Persist complete external absence evidence for an interrupted
    /// acquisition. The run ID remains consumed; no marker is deleted.
    /// Caller must fence all acquisition paths before attesting absence.
    pub fn reconcile_pending(&mut self, release: &ReservationRelease) -> Result<(), Error> {
        let path = self.runs.join(component(release.id)?);
        private_dir(&path)?;
        no_journal(&path)?;
        let intent = inspect_intent(&path, release.id)?;
        if !release.valid(&intent) {
            return Err(Error::Invalid);
        }
        #[cfg(all(target_os = "linux", feature = "f24-experiments"))]
        f24::linux_cgroup::require_partial_release(&path, release.id, release)?;
        if let Some(existing) = inspect_release(&path, release.id)? {
            return if existing == *release {
                Ok(())
            } else {
                Err(Error::Invalid)
            };
        }
        let bytes = serde_json::to_vec(release).map_err(|_| Error::Invalid)?;
        if bytes.len() > MAX_MARKER_BYTES {
            return Err(Error::Limit);
        }
        let mut temp = tempfile::NamedTempFile::new_in(&path)?;
        temp.write_all(&bytes)?;
        temp.as_file().sync_all()?;
        temp.persist_noclobber(path.join(RELEASE))
            .map_err(|error| error.error)?;
        File::open(&path)?.sync_all()?;
        Ok(())
    }

    /// Classify one interrupted attempt under the admission lock. A state
    /// file with a missing lock is corrupt, not a partial acquisition.
    pub fn recovery_target(&self, id: RunId) -> Result<RecoveryTarget, Error> {
        let path = self.runs.join(component(id)?);
        private_dir(&path)?;
        inspect_schedule(&path, id)?;
        #[cfg(feature = "f24-experiments")]
        f24::inspect(&path, id)?;
        #[cfg(all(feature = "f24-experiments", feature = "rpc-node-control"))]
        f24::leases::inspect_if_bound(&path, id)?;
        #[cfg(all(target_os = "linux", feature = "f24-experiments"))]
        f24::linux_cgroup::inspect_if_bound(&path, id)?;
        if let Some(release) = inspect_release(&path, id)? {
            #[cfg(all(target_os = "linux", feature = "f24-experiments"))]
            f24::linux_cgroup::require_partial_release(&path, id, &release)?;
            return Ok(RecoveryTarget::Released);
        }
        match rpc_journal::inspect(&path) {
            Ok((_, view)) if view.id == id => {
                if view.phase == Phase::Terminal
                    && view
                        .nodes
                        .iter()
                        .all(|node| node.state == NodeState::Absent && node.absence.is_some())
                {
                    #[cfg(all(target_os = "linux", feature = "f24-experiments"))]
                    f24::linux_cgroup::require_journal_release(&path, id, &view)?;
                    Ok(RecoveryTarget::Released)
                } else {
                    Ok(RecoveryTarget::Journal)
                }
            }
            Ok(_) => Err(Error::Invalid),
            Err(rpc_journal::Error::Missing) => {
                no_journal(&path)?;
                Ok(RecoveryTarget::Pending(inspect_intent(&path, id)?))
            }
            Err(error) => Err(Error::Journal(error)),
        }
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
    plan: ReviewedPlan,
}

impl PendingRun<'_> {
    pub fn reviewed_plan(&self) -> &ReviewedPlan {
        &self.plan
    }

    /// Call only after the external reservation authority has obtained all
    /// receipts and re-read active sessions. On any failure the durable
    /// marker is intentionally retained; do not retry or remove it blindly.
    pub fn admit(
        self,
        receipts: &[ReservationReceipt],
        active: ActiveSnapshot<'_>,
        policy: Policy,
        now: u64,
    ) -> Result<Journal, Error> {
        let spec = self
            .plan
            .admit(receipts, active, policy, now)
            .map_err(Error::Admission)?;
        Journal::begin(&self.path, spec, now).map_err(Error::Journal)
    }
}
