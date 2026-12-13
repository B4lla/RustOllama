//! F22 local write-ahead reservation journal for one cooperating pool owner.
//! Not a distributed lease, CAS, Windows ACL verifier or physical monitor.
//! An unresolved or corrupt journal blocks admission; never recreate it on error.
use crate::accelerator::Digest;
use crate::accelerator_routing::{self, Catalog, Plan};
use crate::accelerator_session::{self, Fence, Launch, PoolCoordinator, Terminal};
use crate::auxiliary_task::Prepared;
use fs2::FileExt;
use sha2::{Digest as Hash, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;

const MAGIC: &[u8; 8] = b"RAIPOL01";
const HEADER: usize = 48;
const BODY: usize = 129;
const RECORD: usize = BODY + 32;
const MAX_RECORDS: usize = 4096;

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Integrity,
    Scope,
    Busy,
    RecoveryRequired,
    Limit,
    Binding,
    Stale,
    Routing(accelerator_routing::Error),
    Session(accelerator_session::Error),
}
impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}
impl From<accelerator_session::Error> for Error {
    fn from(error: accelerator_session::Error) -> Self {
        Self::Session(error)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Admission {
    pub fence: Fence,
    pub key: Digest,
    pub workload: Digest,
    pub admitted_at: u64,
    pub deadline: u64,
    pub peak: u64,
}

impl Admission {
    fn from_launch(launch: Launch, workload: Digest, now: u64) -> Result<Self, Error> {
        Ok(Self {
            fence: launch.fence,
            key: launch.key.digest().map_err(|_| Error::Binding)?,
            workload,
            admitted_at: now,
            deadline: launch.deadline,
            peak: launch.peak,
        })
    }

    fn validate(self) -> Result<(), Error> {
        if self.fence.incarnation == 0
            || self.fence.job == 0
            || !matches!(self.fence.attempt, 1 | 2)
            || self.key == [0; 32]
            || self.workload == [0; 32]
            || self.admitted_at == 0
            || self.deadline <= self.admitted_at
            || self.peak == 0
        {
            return Err(Error::Integrity);
        }
        Ok(())
    }
}

/// A restart review does not prove that the prior task completed; it only
/// authenticates absence of all its resources. The host owns authentication.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecoveryReview {
    pub admission: Admission,
    /// Host-reviewed start of the recovery epoch, after reopening the journal.
    pub recovery_started_at: u64,
    pub observed_at: u64,
    pub process_tree: Digest,
    pub driver_release: Digest,
    pub pool_release: Digest,
}

#[derive(Debug, Clone, Copy)]
enum Event {
    Admit(Admission),
    Retire {
        admission: Admission,
        at: u64,
        evidence: Digest,
    },
    Failure {
        admission: Admission,
        at: u64,
        evidence: Digest,
    },
    Fallback(Admission),
    Authorize {
        admission: Admission,
        target: Digest,
    },
}

fn digest(bytes: &[u8]) -> Digest {
    Sha256::digest(bytes).into()
}

fn word(bytes: &[u8]) -> Result<u64, Error> {
    Ok(u64::from_be_bytes(
        bytes.try_into().map_err(|_| Error::Integrity)?,
    ))
}

fn id(bytes: &[u8]) -> Result<Digest, Error> {
    bytes.try_into().map_err(|_| Error::Integrity)
}

// Fixed-width encoding; checksum detects ordinary corruption, not malicious
// rewriting, truncation to an old valid prefix, or rollback of the filesystem.
fn encode(event: Event, previous: Digest) -> [u8; RECORD] {
    let (tag, a, at, evidence) = match event {
        Event::Admit(a) => (1, a, a.admitted_at, [0; 32]),
        Event::Retire {
            admission,
            at,
            evidence,
        } => (2, admission, at, evidence),
        Event::Failure {
            admission,
            at,
            evidence,
        } => (3, admission, at, evidence),
        Event::Fallback(a) => (4, a, a.admitted_at, [0; 32]),
        Event::Authorize { admission, target } => (5, admission, admission.admitted_at, target),
    };
    let mut bytes = [0; RECORD];
    bytes[0] = tag;
    bytes[1..9].copy_from_slice(&a.fence.incarnation.to_be_bytes());
    bytes[9..17].copy_from_slice(&a.fence.job.to_be_bytes());
    bytes[17..49].copy_from_slice(&a.key);
    bytes[49..81].copy_from_slice(&a.workload);
    // Retire carries the admitted identity plus the external review digest.
    // Deadline/peak remain bound by the immediately preceding admission.
    if matches!(tag, 1 | 4) {
        bytes[81..89].copy_from_slice(&a.deadline.to_be_bytes());
        bytes[89..97].copy_from_slice(&a.peak.to_be_bytes());
    } else {
        bytes[81..113].copy_from_slice(&evidence);
    }
    bytes[113..121].copy_from_slice(&a.admitted_at.to_be_bytes());
    bytes[121..129].copy_from_slice(&at.to_be_bytes());
    let mut hash = Sha256::new();
    hash.update(b"rustollama:pool-journal:v1\0");
    hash.update(previous);
    hash.update(&bytes[..BODY]);
    bytes[BODY..].copy_from_slice(&hash.finalize());
    bytes
}

#[derive(Default)]
struct Ledger {
    last: u64,
    retired_at: Option<u64>,
    active: Option<Admission>,
    approved: Option<Digest>,
    failed_at: Option<u64>,
    records: usize,
}

impl Ledger {
    fn apply(&mut self, event: Event) -> Result<(), Error> {
        match event {
            Event::Admit(a) => {
                a.validate()?;
                if self.active.is_some()
                    || a.fence.attempt != 1
                    || a.fence.incarnation <= self.last
                    || self.retired_at.is_some_and(|at| a.admitted_at < at)
                {
                    return Err(Error::Integrity);
                }
                self.last = a.fence.incarnation;
                self.active = Some(a);
                self.approved = None;
                self.failed_at = None;
            }
            Event::Authorize { admission, target } => {
                if self.active != Some(admission)
                    || admission.fence.attempt != 1
                    || self.approved.is_some()
                    || self.failed_at.is_some()
                    || target == [0; 32]
                    || target == admission.key
                {
                    return Err(Error::Integrity);
                }
                self.approved = Some(target);
            }
            Event::Failure {
                admission,
                at,
                evidence,
            } => {
                if self.active != Some(admission)
                    || admission.fence.attempt != 1
                    || self.approved.is_none()
                    || self.failed_at.is_some()
                    || at < admission.admitted_at
                    || evidence == [0; 32]
                {
                    return Err(Error::Integrity);
                }
                self.failed_at = Some(at);
            }
            Event::Fallback(a) => {
                a.validate()?;
                let previous = self.active.ok_or(Error::Integrity)?;
                let failed_at = self.failed_at.ok_or(Error::Integrity)?;
                if previous.fence.attempt != 1
                    || a.fence.attempt != 2
                    || a.fence.incarnation != previous.fence.incarnation
                    || a.fence.job != previous.fence.job
                    || a.workload != previous.workload
                    || self.approved != Some(a.key)
                    || a.admitted_at < failed_at
                {
                    return Err(Error::Integrity);
                }
                self.active = Some(a);
                self.approved = None;
                self.failed_at = None;
            }
            Event::Retire {
                admission,
                at,
                evidence,
            } => {
                if self.active != Some(admission)
                    || at < admission.admitted_at
                    || self.failed_at.is_some_and(|failed| at < failed)
                    || evidence == [0; 32]
                {
                    return Err(Error::Integrity);
                }
                self.active = None;
                self.approved = None;
                self.failed_at = None;
                self.retired_at = Some(at);
            }
        }
        self.records += 1;
        Ok(())
    }

    fn decode(&self, bytes: &[u8; RECORD], previous: Digest) -> Result<Event, Error> {
        let fence = Fence {
            incarnation: word(&bytes[1..9])?,
            job: word(&bytes[9..17])?,
            attempt: match bytes[0] {
                1 => 1,
                4 => 2,
                2 | 3 | 5 => self.active.ok_or(Error::Integrity)?.fence.attempt,
                _ => return Err(Error::Integrity),
            },
        };
        let key = id(&bytes[17..49])?;
        let workload = id(&bytes[49..81])?;
        let admitted_at = word(&bytes[113..121])?;
        let at = word(&bytes[121..129])?;
        let event = match bytes[0] {
            1 | 4 => {
                let admission = Admission {
                    fence,
                    key,
                    workload,
                    admitted_at,
                    deadline: word(&bytes[81..89])?,
                    peak: word(&bytes[89..97])?,
                };
                if bytes[0] == 1 {
                    Event::Admit(admission)
                } else {
                    Event::Fallback(admission)
                }
            }
            2 | 3 | 5 => {
                let a = self.active.ok_or(Error::Integrity)?;
                if a.fence != fence
                    || a.key != key
                    || a.workload != workload
                    || a.admitted_at != admitted_at
                {
                    return Err(Error::Integrity);
                }
                let evidence = id(&bytes[81..113])?;
                match bytes[0] {
                    2 => Event::Retire {
                        admission: a,
                        at,
                        evidence,
                    },
                    3 => Event::Failure {
                        admission: a,
                        at,
                        evidence,
                    },
                    5 => Event::Authorize {
                        admission: a,
                        target: evidence,
                    },
                    _ => return Err(Error::Integrity),
                }
            }
            _ => return Err(Error::Integrity),
        };
        if &encode(event, previous) != bytes {
            return Err(Error::Integrity);
        }
        Ok(event)
    }
}

fn protected_file(path: &Path) -> Result<(), Error> {
    let meta = path.symlink_metadata()?;
    if !meta.is_file() || meta.file_type().is_symlink() {
        return Err(Error::Integrity);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.mode() & 0o077 != 0 || meta.nlink() != 1 {
            return Err(Error::Integrity);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(Error::Integrity);
        }
    }
    Ok(())
}

pub struct Journal {
    file: File,
    node: u64,
    pool: Digest,
    ledger: Ledger,
    previous: Digest,
    poisoned: bool,
}

impl Journal {
    fn header(node: u64, pool: Digest) -> Result<[u8; HEADER], Error> {
        if node == 0 || pool == [0; 32] {
            return Err(Error::Scope);
        }
        let mut header = [0; HEADER];
        header[..8].copy_from_slice(MAGIC);
        header[8..16].copy_from_slice(&node.to_be_bytes());
        header[16..].copy_from_slice(&pool);
        Ok(header)
    }

    /// Explicit first installation only, inside an already trusted private
    /// directory. A missing file on restart is not authorization to initialize.
    pub fn initialize(path: &Path, node: u64, pool: Digest) -> Result<Self, Error> {
        let header = Self::header(node, pool)?;
        if !path.is_absolute() {
            return Err(Error::Scope);
        }
        let mut options = OpenOptions::new();
        options.read(true).append(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(path)?;
        FileExt::try_lock_exclusive(&file).map_err(|_| Error::Busy)?;
        file.write_all(&header)?;
        file.sync_all()?;
        #[cfg(unix)]
        File::open(path.parent().ok_or(Error::Scope)?)?.sync_all()?;
        Ok(Self {
            file,
            node,
            pool,
            ledger: Ledger::default(),
            previous: digest(&header),
            poisoned: false,
        })
    }

    pub fn open(path: &Path, node: u64, pool: Digest) -> Result<Self, Error> {
        let header = Self::header(node, pool)?;
        if !path.is_absolute() {
            return Err(Error::Scope);
        }
        protected_file(path)?;
        let mut file = OpenOptions::new().read(true).append(true).open(path)?;
        FileExt::try_lock_exclusive(&file).map_err(|_| Error::Busy)?;
        let size = file.metadata()?.len();
        let data = size.checked_sub(HEADER as u64).ok_or(Error::Integrity)?;
        if data % RECORD as u64 != 0 || data / RECORD as u64 > MAX_RECORDS as u64 {
            return Err(Error::Integrity);
        }
        let mut actual = [0; HEADER];
        file.read_exact(&mut actual)?;
        if actual != header {
            return Err(Error::Scope);
        }
        let mut previous = digest(&header);
        let mut ledger = Ledger::default();
        for _ in 0..data / RECORD as u64 {
            let mut record = [0; RECORD];
            file.read_exact(&mut record)?;
            let event = ledger.decode(&record, previous)?;
            ledger.apply(event)?;
            previous = id(&record[BODY..])?;
        }
        Ok(Self {
            file,
            node,
            pool,
            ledger,
            previous,
            poisoned: false,
        })
    }

    pub fn outstanding(&self) -> Option<Admission> {
        self.ledger.active
    }

    fn append(&mut self, event: Event) -> Result<(), Error> {
        if self.poisoned {
            return Err(Error::RecoveryRequired);
        }
        if self.ledger.records >= MAX_RECORDS {
            return Err(Error::Limit);
        }
        let record = encode(event, self.previous);
        // Any write or sync failure poisons the owner, even if a complete
        // record later becomes visible. No further dispatch in this process.
        self.poisoned = true;
        self.file.write_all(&record)?;
        self.file.sync_all()?;
        self.ledger.apply(event)?;
        self.previous = id(&record[BODY..])?;
        self.poisoned = false;
        Ok(())
    }

    /// Recover only from authenticated positive absence observed after the
    /// recorded admission; neither a restart nor a deadline proves absence.
    pub fn recover(
        &mut self,
        review: RecoveryReview,
        now: u64,
        max_age: u64,
    ) -> Result<Digest, Error> {
        if self.outstanding() != Some(review.admission) {
            return Err(Error::Binding);
        }
        if max_age == 0
            || review.recovery_started_at < review.admission.admitted_at
            || self
                .ledger
                .failed_at
                .is_some_and(|at| review.recovery_started_at < at)
            || review.observed_at < review.recovery_started_at
            || now
                .checked_sub(review.observed_at)
                .is_none_or(|age| age > max_age)
        {
            return Err(Error::Stale);
        }
        if [
            review.process_tree,
            review.driver_release,
            review.pool_release,
        ]
        .contains(&[0; 32])
        {
            return Err(Error::Binding);
        }
        let mut hash = Sha256::new();
        hash.update(b"rustollama:pool-restart-recovery:v1\0");
        hash.update(self.node.to_be_bytes());
        hash.update(self.pool);
        hash.update(self.previous);
        hash.update(review.recovery_started_at.to_be_bytes());
        hash.update(review.observed_at.to_be_bytes());
        for evidence in [
            review.process_tree,
            review.driver_release,
            review.pool_release,
        ] {
            hash.update(evidence);
        }
        let evidence = hash.finalize().into();
        self.append(Event::Retire {
            admission: review.admission,
            at: now,
            evidence,
        })?;
        Ok(evidence)
    }

    /// Only a journal with no outstanding admission can create a live owner.
    pub fn into_pool(self) -> Result<DurablePool, Error> {
        if self.outstanding().is_some() || self.poisoned {
            return Err(Error::RecoveryRequired);
        }
        let pool = PoolCoordinator::restore_retired(
            self.node,
            self.pool,
            self.ledger.last,
            self.ledger.retired_at,
        )?;
        Ok(DurablePool {
            journal: self,
            pool,
            poisoned: false,
        })
    }
}

/// Durable auxiliary-only owner. At most one explicitly approved fallback;
/// both attempts must be recorded before dispatch, and recovery never retries.
pub struct DurablePool {
    journal: Journal,
    pool: PoolCoordinator,
    poisoned: bool,
}

impl DurablePool {
    pub fn outstanding(&self) -> Option<Admission> {
        self.journal.outstanding()
    }

    pub fn begin(
        &mut self,
        catalog: &Catalog<'_>,
        plan: Plan,
        prepared: &Prepared,
        now: u64,
    ) -> Result<Launch, Error> {
        if self.poisoned || self.journal.poisoned {
            return Err(Error::RecoveryRequired);
        }
        if self.outstanding().is_some() {
            return Err(Error::Busy);
        }
        if now == 0 {
            return Err(Error::Binding);
        }
        let approved = plan
            .fallback
            .map(|key| key.digest())
            .transpose()
            .map_err(|_| Error::Binding)?;
        // Reserve space for every possible event, including final retirement.
        let required = if approved.is_some() { 5 } else { 2 };
        if self.journal.ledger.records > MAX_RECORDS - required {
            return Err(Error::Limit);
        }
        let incarnation = self
            .journal
            .ledger
            .last
            .checked_add(1)
            .ok_or(Error::Limit)?;
        let launch = catalog
            .begin_auxiliary(&mut self.pool, incarnation, plan, prepared, now)
            .map_err(Error::Routing)?;
        self.poisoned = true;
        let admission = Admission::from_launch(launch, prepared.workload(), now)?;
        self.journal.append(Event::Admit(admission))?;
        if let Some(target) = approved {
            self.journal
                .append(Event::Authorize { admission, target })?;
        }
        self.poisoned = false;
        Ok(launch)
    }

    /// The local owner may pass this borrow to the existing dispatch and
    /// publication APIs. It must not bypass the durable begin/retire path.
    /// No borrow is available after a journal failure or without admission.
    fn active_pool(&mut self, launch: Launch) -> Result<&mut PoolCoordinator, Error> {
        if self.poisoned || self.journal.poisoned {
            return Err(Error::RecoveryRequired);
        }
        let admission = self.outstanding().ok_or(Error::Binding)?;
        if launch.pool != self.journal.pool
            || Admission::from_launch(launch, admission.workload, admission.admitted_at)?
                != admission
        {
            return Err(Error::Binding);
        }
        Ok(&mut self.pool)
    }

    /// Record the independently reviewed failure before returning a state
    /// that permits fallback. A crash before/during append blocks or recovers
    /// the primary; neither path replays it or dispatches the alternate.
    pub fn review_failure(
        &mut self,
        review: accelerator_session::FailureReview,
        now: u64,
    ) -> Result<Digest, Error> {
        let admission = self.outstanding().ok_or(Error::Binding)?;
        let evidence = self
            .active_pool(review.absence.launch)?
            .review_failure(review, now)?;
        if self.pool.state() == Some(accelerator_session::State::AwaitingFallback) {
            self.poisoned = true;
            self.journal.append(Event::Failure {
                admission,
                at: now,
                evidence,
            })?;
            self.poisoned = false;
        }
        Ok(evidence)
    }

    /// Re-evaluate the exact approved alternate and fresh post-cleanup memory.
    /// No new launch leaves this owner until the second attempt is durable.
    pub fn fallback(
        &mut self,
        catalog: &Catalog<'_>,
        primary: Launch,
        prepared: &Prepared,
        now: u64,
    ) -> Result<Launch, Error> {
        let previous = self.outstanding().ok_or(Error::Binding)?;
        self.active_pool(primary)?;
        let approved = self.journal.ledger.approved.ok_or(Error::Binding)?;
        if previous.fence.attempt != 1
            || self.journal.ledger.failed_at.is_none()
            || self.pool.state() != Some(accelerator_session::State::AwaitingFallback)
            || previous.workload != prepared.workload()
        {
            return Err(Error::Binding);
        }
        let request = self.pool.request_for(primary.fence.incarnation)?;
        let key = request.fallback.ok_or(Error::Binding)?;
        if key.digest().map_err(|_| Error::Binding)? != approved || prepared.check_key(key).is_err()
        {
            return Err(Error::Binding);
        }
        let launch = catalog
            .fallback(&mut self.pool, primary.fence.incarnation, now)
            .map_err(Error::Routing)?;
        self.poisoned = true;
        let admission = Admission::from_launch(launch, prepared.workload(), now)?;
        self.journal.append(Event::Fallback(admission))?;
        self.poisoned = false;
        Ok(launch)
    }

    /// Explicit job cancellation, including the gap between attempts.
    pub fn cancel_job(
        &mut self,
        launch: Launch,
        now: u64,
    ) -> Result<accelerator_session::Action, Error> {
        Ok(self
            .active_pool(launch)?
            .cancel(launch.fence.incarnation, now)?)
    }

    pub fn tick(&mut self, launch: Launch, now: u64) -> Result<accelerator_session::Action, Error> {
        Ok(self.active_pool(launch)?.tick(now)?)
    }

    pub fn state(&self) -> Option<accelerator_session::State> {
        self.pool.state()
    }

    pub fn terminal(&self) -> Option<Terminal> {
        self.pool.terminal()
    }

    pub fn cancel(
        &mut self,
        launch: Launch,
        now: u64,
    ) -> Result<accelerator_session::Action, Error> {
        Ok(self
            .active_pool(launch)?
            .cancel_attempt(launch.fence, now)?)
    }

    pub fn lost(&mut self, launch: Launch, now: u64) -> Result<(), Error> {
        Ok(self.active_pool(launch)?.lost(launch.fence, now)?)
    }

    pub fn reconcile(
        &mut self,
        review: accelerator_session::AbsenceReview,
        now: u64,
    ) -> Result<Digest, Error> {
        Ok(self
            .active_pool(review.launch)?
            .reconcile_review(review, now)?)
    }

    /// Require a terminal session plus a host-authenticated audit reference.
    /// A failed sync blocks this owner; reopen and review the durable record.
    pub fn retire(
        &mut self,
        launch: Launch,
        evidence: Digest,
        now: u64,
    ) -> Result<Terminal, Error> {
        if evidence == [0; 32] {
            return Err(Error::Binding);
        }
        let admission = self.outstanding().ok_or(Error::Binding)?;
        let terminal = self
            .active_pool(launch)?
            .retire(launch.fence.incarnation, now)?;
        self.poisoned = true;
        self.journal.append(Event::Retire {
            admission,
            at: now,
            evidence,
        })?;
        self.poisoned = false;
        Ok(terminal)
    }
}

#[cfg(feature = "native-probe-lab")]
impl DurablePool {
    /// Only the durable owner's exact journaled launch can reach the helper.
    pub async fn dispatch(
        &mut self,
        invocation: &crate::openvino_auxiliary::Invocation<'_>,
        launch: Launch,
        now: u64,
        mode: crate::openvino_auxiliary::DispatchMode<'_>,
        control: crate::openvino_auxiliary::AttemptControl,
    ) -> Result<crate::openvino_auxiliary::DispatchCapture, DispatchError> {
        let pool = self.active_pool(launch).map_err(DispatchError::Journal)?;
        invocation
            .dispatch_controlled(pool, launch, now, mode, control)
            .await
            .map_err(DispatchError::Native)
    }

    pub fn publish(
        &mut self,
        launch: Launch,
        capture: crate::openvino_auxiliary::DispatchCapture,
        review: crate::auxiliary_dispatch::CompletionReview,
        now: u64,
    ) -> Result<crate::auxiliary_task::Output, DispatchError> {
        let pool = self.active_pool(launch).map_err(DispatchError::Journal)?;
        if capture.fence() != launch.fence {
            return Err(DispatchError::Journal(Error::Binding));
        }
        capture
            .publish(pool, review, now)
            .map_err(DispatchError::Completion)
    }
}

#[cfg(feature = "native-probe-lab")]
#[derive(Debug)]
pub enum DispatchError {
    Journal(Error),
    Native(crate::openvino_auxiliary::DispatchError),
    Completion(crate::auxiliary_dispatch::Error),
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::accelerator::{
        Backend, Device, Format, Key, Observation, SharedBudget, Support, Task,
    };
    use crate::accelerator_routing::{Candidate, PeakReview};
    use crate::accelerator_session::MemoryObservation;
    use crate::auxiliary_task::{ModelSpec, OutputSpec};

    const POOL: Digest = [11; 32];

    fn fixture(now: u64, allow_fallback: bool) -> (Prepared, [Candidate; 2], Plan) {
        let model = ModelSpec {
            model: [1; 32],
            source: [2; 32],
            conversion: [3; 32],
            precision: [4; 32],
            tokenizer: [5; 32],
            provenance: [6; 32],
            adapter_options: [7; 32],
            format: Format::OpenVinoIr,
            vocabulary: 100,
            max_tokens: 8,
            pad_token: 0,
            output: OutputSpec::Classification { classes: 2 },
        };
        let key = Key {
            node: 1,
            device_id: [8; 32],
            device: Device::IntelNpu,
            backend: Backend::OpenVinoGenAi,
            format: Format::OpenVinoIr,
            model: model.model,
            runtime: [9; 32],
            driver: [10; 32],
            configuration: model.configuration().unwrap(),
            task: Task::Classification,
        };
        let prepared = Prepared::new(model, key, &[&[1]]).unwrap();
        let workload = prepared.workload();
        let primary = Candidate {
            observation: Observation {
                key,
                detected: true,
                support: Support::Verified,
                observed_at: now,
                evidence: [12; 32],
            },
            peak: Some(PeakReview {
                key,
                workload,
                pool: POOL,
                bytes: 40,
                evidence: [13; 32],
                observed_at: now,
            }),
            memory: Some(MemoryObservation {
                node: 1,
                pool: POOL,
                evidence: [14; 32],
                observed_at: now,
                budget: SharedBudget {
                    budget_bytes: 100,
                    reserve_bytes: 20,
                    margin_bytes: 10,
                    active: false,
                },
            }),
        };
        let cpu = Key {
            device: Device::Cpu,
            device_id: [16; 32],
            ..key
        };
        let alternate = Candidate {
            observation: Observation {
                key: cpu,
                ..primary.observation
            },
            peak: primary.peak.map(|peak| PeakReview { key: cpu, ..peak }),
            memory: primary.memory,
        };
        let plan = Plan {
            job: 1,
            workload,
            policy: [15; 32],
            deadline: now + 100,
            attempt_timeout: 20,
            max_age: 10,
            primary: key,
            fallback: allow_fallback.then_some(cpu),
        };
        (prepared, [primary, alternate], plan)
    }

    fn begin(owner: &mut DurablePool, now: u64) -> Result<Launch, Error> {
        let (prepared, routes, plan) = fixture(now, false);
        owner.begin(&Catalog::new(&routes).unwrap(), plan, &prepared, now)
    }

    fn failure(launch: Launch, prepared: &Prepared, at: u64) -> accelerator_session::FailureReview {
        accelerator_session::FailureReview {
            absence: accelerator_session::AbsenceReview {
                launch,
                workload: prepared.workload(),
                observed_at: at,
                process_tree: [21; 32],
                driver_release: [22; 32],
                pool_release: [23; 32],
            },
            outcome: crate::accelerator::Outcome::RuntimeFailure,
            failure_evidence: [24; 32],
            elapsed_ns: 100,
            cache: crate::accelerator::CacheState::Cold,
        }
    }

    #[test]
    fn fallback_is_journaled_and_restart_only_recovers_exact_secondary() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pool");
        let mut owner = Journal::initialize(&path, 1, POOL)
            .unwrap()
            .into_pool()
            .unwrap();
        let (prepared, routes, plan) = fixture(11, true);
        let primary = owner
            .begin(&Catalog::new(&routes).unwrap(), plan, &prepared, 11)
            .unwrap();
        let primary_admission = owner.outstanding().unwrap();
        owner.lost(primary, 12).unwrap();
        let invalid = accelerator_session::FailureReview {
            failure_evidence: [0; 32],
            ..failure(primary, &prepared, 13)
        };
        assert!(owner.review_failure(invalid, 13).is_err());
        assert_eq!(
            owner.state(),
            Some(accelerator_session::State::Uncertain(primary))
        );
        owner
            .review_failure(failure(primary, &prepared, 13), 13)
            .unwrap();
        assert_eq!(
            owner.state(),
            Some(accelerator_session::State::AwaitingFallback)
        );
        assert!(
            owner
                .fallback(&Catalog::new(&routes).unwrap(), primary, &prepared, 13)
                .is_err()
        );
        let (_, updated, _) = fixture(14, true);
        let secondary = owner
            .fallback(&Catalog::new(&updated).unwrap(), primary, &prepared, 14)
            .unwrap();
        assert_eq!(secondary.fence.attempt, 2);
        assert_eq!(secondary.fence.incarnation, primary.fence.incarnation);
        assert!(owner.cancel(primary, 14).is_err());
        assert!(
            owner
                .fallback(&Catalog::new(&updated).unwrap(), primary, &prepared, 14)
                .is_err()
        );
        let admission = owner.outstanding().unwrap();
        assert_ne!(admission, primary_admission);
        drop(owner);

        let mut journal = Journal::open(&path, 1, POOL).unwrap();
        assert_eq!(journal.outstanding(), Some(admission));
        assert!(matches!(
            journal.recover(review(primary_admission), 22, 10),
            Err(Error::Binding)
        ));
        journal.recover(review(admission), 22, 10).unwrap();
        let mut owner = journal.into_pool().unwrap();
        assert_eq!(begin(&mut owner, 23).unwrap().fence.incarnation, 2);
    }

    #[test]
    fn restart_between_attempts_never_dispatches_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pool");
        let mut owner = Journal::initialize(&path, 1, POOL)
            .unwrap()
            .into_pool()
            .unwrap();
        let (prepared, routes, plan) = fixture(11, true);
        let primary = owner
            .begin(&Catalog::new(&routes).unwrap(), plan, &prepared, 11)
            .unwrap();
        owner
            .review_failure(failure(primary, &prepared, 13), 13)
            .unwrap();
        let admission = owner.outstanding().unwrap();
        drop(owner);
        let mut journal = Journal::open(&path, 1, POOL).unwrap();
        assert_eq!(journal.outstanding(), Some(admission));
        let early = RecoveryReview {
            recovery_started_at: 12,
            observed_at: 12,
            ..review(admission)
        };
        assert!(matches!(journal.recover(early, 14, 10), Err(Error::Stale)));
        journal.recover(review(admission), 22, 10).unwrap();
        let mut owner = journal.into_pool().unwrap();
        assert_eq!(begin(&mut owner, 23).unwrap().fence.incarnation, 2);
    }

    #[test]
    fn cancelled_attempt_cannot_fallback_after_positive_failure_review() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pool");
        let mut owner = Journal::initialize(&path, 1, POOL)
            .unwrap()
            .into_pool()
            .unwrap();
        let (prepared, routes, plan) = fixture(11, true);
        let launch = owner
            .begin(&Catalog::new(&routes).unwrap(), plan, &prepared, 11)
            .unwrap();
        owner.cancel(launch, 12).unwrap();
        owner.lost(launch, 12).unwrap();
        let evidence = owner
            .review_failure(failure(launch, &prepared, 13), 13)
            .unwrap();
        assert_eq!(owner.terminal(), Some(Terminal::Cancelled));
        let (_, updated, _) = fixture(14, true);
        assert!(
            owner
                .fallback(&Catalog::new(&updated).unwrap(), launch, &prepared, 14)
                .is_err()
        );
        assert_eq!(
            owner.retire(launch, evidence, 14).unwrap(),
            Terminal::Cancelled
        );
    }

    #[test]
    fn replay_rejects_unapproved_secondary_and_missing_failure() {
        let (_, routes, plan) = fixture(11, true);
        let primary = Admission {
            fence: Fence {
                incarnation: 1,
                job: 1,
                attempt: 1,
            },
            key: plan.primary.digest().unwrap(),
            workload: plan.workload,
            admitted_at: 11,
            deadline: 31,
            peak: 40,
        };
        let alternate = Admission {
            fence: Fence {
                attempt: 2,
                ..primary.fence
            },
            key: routes[1].observation.key.digest().unwrap(),
            admitted_at: 14,
            deadline: 34,
            ..primary
        };
        let mut ledger = Ledger::default();
        ledger.apply(Event::Admit(primary)).unwrap();
        assert!(ledger.apply(Event::Fallback(alternate)).is_err());
        ledger
            .apply(Event::Authorize {
                admission: primary,
                target: alternate.key,
            })
            .unwrap();
        assert!(ledger.apply(Event::Fallback(alternate)).is_err());
        ledger
            .apply(Event::Failure {
                admission: primary,
                at: 13,
                evidence: [24; 32],
            })
            .unwrap();
        assert!(
            ledger
                .apply(Event::Fallback(Admission {
                    key: [99; 32],
                    ..alternate
                }))
                .is_err()
        );
        ledger.apply(Event::Fallback(alternate)).unwrap();
        assert!(ledger.apply(Event::Fallback(alternate)).is_err());
    }

    fn review(admission: Admission) -> RecoveryReview {
        RecoveryReview {
            admission,
            recovery_started_at: 20,
            observed_at: 21,
            process_tree: [21; 32],
            driver_release: [22; 32],
            pool_release: [23; 32],
        }
    }

    #[test]
    fn exclusive_owner_and_scope() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pool");
        let journal = Journal::initialize(&path, 1, POOL).unwrap();
        assert!(matches!(Journal::open(&path, 1, POOL), Err(Error::Busy)));
        assert!(Journal::initialize(&path, 1, POOL).is_err());
        drop(journal);
        assert!(matches!(Journal::open(&path, 2, POOL), Err(Error::Scope)));
    }

    #[test]
    fn outstanding_intent_survives_restart_and_requires_review() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pool");
        let mut owner = Journal::initialize(&path, 1, POOL)
            .unwrap()
            .into_pool()
            .unwrap();
        let first = begin(&mut owner, 11).unwrap();
        let admission = owner.outstanding().unwrap();
        assert_eq!(admission.fence, first.fence);
        assert!(matches!(begin(&mut owner, 12), Err(Error::Busy)));
        drop(owner);

        let journal = Journal::open(&path, 1, POOL).unwrap();
        assert_eq!(journal.outstanding(), Some(admission));
        assert!(matches!(journal.into_pool(), Err(Error::RecoveryRequired)));
        let mut journal = Journal::open(&path, 1, POOL).unwrap();
        let proof = review(admission);
        assert!(matches!(
            journal.recover(
                RecoveryReview {
                    driver_release: [0; 32],
                    ..proof
                },
                22,
                10
            ),
            Err(Error::Binding)
        ));
        assert!(matches!(
            journal.recover(
                RecoveryReview {
                    observed_at: 19,
                    ..proof
                },
                22,
                10
            ),
            Err(Error::Stale)
        ));
        journal.recover(proof, 22, 10).unwrap();
        drop(journal);
        let mut owner = Journal::open(&path, 1, POOL).unwrap().into_pool().unwrap();
        assert!(begin(&mut owner, 22).is_err());
        let next = begin(&mut owner, 23).unwrap();
        assert_eq!(next.fence.incarnation, first.fence.incarnation + 1);
    }

    #[test]
    fn torn_or_corrupt_record_fails_closed() {
        for torn in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("pool");
            let mut owner = Journal::initialize(&path, 1, POOL)
                .unwrap()
                .into_pool()
                .unwrap();
            begin(&mut owner, 11).unwrap();
            drop(owner);
            let mut file = OpenOptions::new().append(true).open(&path).unwrap();
            if torn {
                file.write_all(&[1]).unwrap();
            } else {
                file.write_all(&[0; RECORD]).unwrap();
            }
            file.sync_all().unwrap();
            assert!(matches!(
                Journal::open(&path, 1, POOL),
                Err(Error::Integrity)
            ));
        }
    }

    #[test]
    fn live_retirement_requires_terminal_and_preserves_watermark() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pool");
        let mut owner = Journal::initialize(&path, 1, POOL)
            .unwrap()
            .into_pool()
            .unwrap();
        let launch = begin(&mut owner, 11).unwrap();
        assert!(owner.retire(launch, [1; 32], 12).is_err());
        owner.lost(launch, 12).unwrap();
        let admission = owner.outstanding().unwrap();
        let evidence = owner
            .reconcile(
                accelerator_session::AbsenceReview {
                    launch,
                    workload: admission.workload,
                    observed_at: 13,
                    process_tree: [21; 32],
                    driver_release: [22; 32],
                    pool_release: [23; 32],
                },
                13,
            )
            .unwrap();
        assert_eq!(
            owner.retire(launch, evidence, 14).unwrap(),
            Terminal::ReconciledUnknown
        );
        drop(owner);
        let mut owner = Journal::open(&path, 1, POOL).unwrap().into_pool().unwrap();
        assert!(owner.outstanding().is_none());
        assert_eq!(begin(&mut owner, 15).unwrap().fence.incarnation, 2);
    }
}
