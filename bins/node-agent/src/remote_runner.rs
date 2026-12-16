//! F19b: adapter joining the existing control registry, snapshot mirror,
//! supervisor and real agent Harness. Optional local snapshot preparation;
//! no model/network/process I/O.
//! Host receipts are authenticated externally, never accepted as wire data.
//! Read/search only, offline local inference, no provider or write fallback.
use crate::{control, supervisor};
use ai_agent_core::{
    self as agent,
    tools::{ToolCall, ToolKind, digest},
};
use ai_domain::{EvidenceId, RunId, RunState};
use ai_tool_broker::{Approval, Decision, Policy, Request, Scope};
use ai_workspace::sync;
pub use ai_workspace::sync::{Mirror, Release};
use std::{collections::BTreeSet, fs, io, path::{Path, PathBuf}};

pub type Hash = [u8; 32];
const MAX_LIVE: u64 = 60_000;
const MAX_JOB: u64 = 86_400_000;
const MAX_JOBS: usize = 4096;
fn valid(h: Hash) -> bool {
    h != [0; 32]
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Clock,
    Invalid,
    Denied,
    Busy,
    Stale,
    State,
    Limit,
    Evidence,
    SnapshotCleanup,
    Control(control::Error),
    Mirror(sync::Error),
    Supervisor(supervisor::Error),
    Harness(agent::Error),
}
impl From<control::Error> for Error {
    fn from(e: control::Error) -> Self {
        Self::Control(e)
    }
}
impl From<sync::Error> for Error {
    fn from(e: sync::Error) -> Self {
        Self::Mirror(e)
    }
}
impl From<supervisor::Error> for Error {
    fn from(e: supervisor::Error) -> Self {
        Self::Supervisor(e)
    }
}
impl From<agent::Error> for Error {
    fn from(e: agent::Error) -> Self {
        Self::Harness(e)
    }
}
/// Provisional explicit binding between the control session incarnation
/// and sync node identity. Fingerprint is not certificate verification.
pub fn sync_node(s: control::Session) -> sync::Node {
    let mut b = b"rustollama-node-epoch-v1\0".to_vec();
    b.extend_from_slice(&s.peer);
    b.extend_from_slice(&s.epoch.to_be_bytes());
    sync::Node {
        id: s.peer,
        epoch: digest(&b),
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Cpu,
    Cuda,
    Vulkan,
    Sycl,
    OpenVino,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Model {
    pub weights: Hash,
    pub runtime: Hash,
    pub configuration: Hash,
    pub backend: Backend,
    pub device: Option<Hash>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    pub steps: u32,
    pub calls: u32,
    pub tokens: u64,
    pub repeats: u32,
    pub context: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub session: control::Session,
    pub scope: Scope,
    pub sync_scope: sync::Scope,
    pub parent: RunId,
    pub run: RunId,
    pub job: String,
    pub snapshot: Hash,
    pub task: Hash,
    pub model: Model,
    pub policy_revision: Hash,
    /// External F21/F15 reservation and exact fence, not a local ledger.
    pub reservation: Hash,
    pub budget: Budget,
    pub tools: BTreeSet<ToolKind>,
    pub deadline_ms: u64,
}
/// Clean pre-dispatch copy for one exact job and reservation. Custody
/// transfers to the runner when admission creates an active record.
/// The host still owns physical isolation and authorization.
pub struct PreparedJob {
    job: Job,
    snapshot: Option<sync::snapshot::Snapshot>,
    attempted: bool,
}
impl PreparedJob {
    pub fn path(&self) -> Option<&Path> {
        self.snapshot.as_ref().map(|s| s.path())
    }

    /// Only closes a copy still owned by preparation, never an active job.
    pub fn close(mut self) -> Result<(), PreparedError> {
        let snapshot = self.snapshot.take().ok_or(Error::State)?;
        Ok(snapshot.close()?)
    }
}

/// One private copy, held by the existing Active record. If the owner
/// disappears before cleanup, retain its directory for host recovery
/// rather than deleting a potentially live process's workspace.
struct SnapshotCustody {
    path: PathBuf,
    snapshot: Option<sync::snapshot::Snapshot>,
    failed_evidence: Option<Hash>,
}
impl SnapshotCustody {
    fn new(snapshot: sync::snapshot::Snapshot) -> Self {
        Self {
            path: snapshot.path().to_path_buf(),
            snapshot: Some(snapshot),
            failed_evidence: None,
        }
    }

    fn close(&mut self, evidence: Hash) -> Result<(), Error> {
        if let Some(snapshot) = self.snapshot.take() {
            if snapshot.close().is_err() {
                self.failed_evidence = Some(evidence);
                return Err(Error::SnapshotCleanup);
            }
        } else if let Some(previous) = self.failed_evidence {
            // A failed close may have partially removed the tree. Never
            // retry deletion automatically. A fresh exact cleanup receipt
            // and actual absence are both necessary to reconcile it.
            if evidence == previous
                || !matches!(fs::symlink_metadata(&self.path), Err(e) if e.kind() == io::ErrorKind::NotFound)
            {
                return Err(Error::SnapshotCleanup);
            }
            self.failed_evidence = None;
        }
        Ok(())
    }
}
impl Drop for SnapshotCustody {
    fn drop(&mut self) {
        if let Some(snapshot) = self.snapshot.take() {
            let _retained = snapshot.retain_for_recovery();
        }
    }
}

#[derive(Debug)]
pub enum PreparedError {
    Runner(Error),
    Pipeline(sync::pipeline::PipelineError),
    Snapshot(sync::snapshot::SnapshotError),
}
impl From<Error> for PreparedError {
    fn from(e: Error) -> Self {
        Self::Runner(e)
    }
}
impl From<sync::pipeline::PipelineError> for PreparedError {
    fn from(e: sync::pipeline::PipelineError) -> Self {
        Self::Pipeline(e)
    }
}
impl From<sync::snapshot::SnapshotError> for PreparedError {
    fn from(e: sync::snapshot::SnapshotError) -> Self {
        Self::Snapshot(e)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Live {
    pub job: Job,
    pub evidence: Hash,
    pub observed_ms: u64,
    pub valid_until_ms: u64,
    pub authenticated: bool,
    pub scope_mapping_verified: bool,
    pub exact_model_available: bool,
    pub reservation_active: bool,
    pub read_only_isolation: bool,
    pub offline_no_secrets: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Start {
    pub job: Job,
    pub lease: sync::Lease,
    pub generation: u64,
    pub admitted_at_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ready {
    pub start: Start,
    pub process: Hash,
    pub effective_model: Model,
    pub evidence: Hash,
    pub process_and_isolation_verified: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelTurn {
    pub start: Start,
    pub turn: agent::Turn,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolIntent {
    pub start: Start,
    pub call: ToolCall,
    pub request: Request,
    pub id: u32,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolReceipt {
    pub intent: ToolIntent,
    pub evidence: EvidenceId,
    pub result_sha256: Hash,
    pub bytes: u64,
    pub read_only_verified: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Starting,
    Running,
    Stopping,
    Unknown,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub start: Start,
    pub phase: Phase,
    pub harness: RunState,
    pub confirmed_tokens: u64,
    pub usage_known: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cleanup {
    pub start: Start,
    pub process: Option<Hash>,
    pub evidence: Hash,
    pub pin_release: sync::Release,
    pub tree_absent: bool,
    pub reservation_released: bool,
    pub effects_resolved: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolArtifact {
    pub call_id: u32,
    pub request_sha256: Hash,
    pub result_sha256: Hash,
    pub bytes: u64,
    pub evidence: EvidenceId,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionReview {
    pub start: Start,
    pub process: Hash,
    pub result_sha256: Hash,
    pub confirmed_tokens: u64,
    pub evidence: Hash,
}
/// Local parent review only. Never serialize or send automatically.
/// Completion is harness protocol completion, not verified claims.
#[derive(Debug)]
pub struct ResultRecord {
    pub start: Start,
    pub final_state: RunState,
    pub text: Option<String>,
    pub result_sha256: Option<Hash>,
    pub confirmed_tokens: u64,
    pub usage_known: bool,
    pub tool_evidence: Vec<EvidenceId>,
    pub artifacts: Vec<ToolArtifact>,
    pub completion: Option<CompletionReview>,
    pub cleanup_evidence: Hash,
}
struct Active {
    start: Start,
    harness: agent::Harness,
    phase: Phase,
    live: Live,
    process: Option<Hash>,
    turn: Option<ModelTurn>,
    ticket: Option<(ToolIntent, agent::Ticket)>,
    tool_evidence: BTreeSet<String>,
    evidence: BTreeSet<Hash>,
    artifacts: Vec<ToolArtifact>,
    artifact_bytes: u64,
    completion: Option<CompletionReview>,
    custody: Option<SnapshotCustody>,
}
pub struct Runner {
    node: control::PeerId,
    supervisor: supervisor::Supervisor,
    active: Option<Active>,
    now: u64,
    next: u64,
    used_runs: BTreeSet<String>,
    used_fences: BTreeSet<Hash>,
}
fn terminal(s: RunState) -> bool {
    matches!(
        s,
        RunState::Completed | RunState::Failed | RunState::Cancelled | RunState::Interrupted
    )
}
impl Runner {
    pub fn new(node: control::PeerId) -> Result<Self, Error> {
        if !valid(node) {
            return Err(Error::Invalid);
        }
        Ok(Self {
            node,
            supervisor: supervisor::Supervisor::default(),
            active: None,
            now: 0,
            next: 0,
            used_runs: BTreeSet::new(),
            used_fences: BTreeSet::new(),
        })
    }
    fn check_live(j: &Job, l: &Live, now: u64) -> Result<(), Error> {
        if &l.job != j
            || !valid(l.evidence)
            || now < l.observed_ms
            || now >= l.valid_until_ms
            || l.valid_until_ms.saturating_sub(l.observed_ms) > MAX_LIVE
            || now >= j.deadline_ms
        {
            return Err(Error::Stale);
        }
        if !l.authenticated
            || !l.scope_mapping_verified
            || !l.exact_model_available
            || !l.reservation_active
            || !l.read_only_isolation
            || !l.offline_no_secrets
        {
            return Err(Error::Denied);
        }
        Ok(())
    }
    fn elapsed(a: &Active, now: u64) -> Result<u64, Error> {
        now.checked_sub(a.start.admitted_at_ms).ok_or(Error::Clock)
    }
    pub fn status(&self) -> Option<Status> {
        self.active.as_ref().map(|a| Status {
            start: a.start.clone(),
            phase: a.phase,
            harness: a.harness.state(),
            confirmed_tokens: a.harness.confirmed_tokens(),
            usage_known: a.harness.usage_known(),
        })
    }
    fn stop_active(&mut self, unknown: bool) -> Result<(), Error> {
        let Some(a) = self.active.as_mut() else {
            return Ok(());
        };
        a.completion = None;
        if a.phase == Phase::Unknown || a.phase == Phase::Stopping && !unknown {
            return Ok(());
        }
        if !terminal(a.harness.state()) {
            a.harness.cancel(Self::elapsed(a, self.now)?)?;
        }
        if unknown {
            self.supervisor.lost(a.start.generation)?;
            a.phase = Phase::Unknown;
        } else {
            self.supervisor.stop(a.start.generation)?;
            a.phase = Phase::Stopping;
        }
        Ok(())
    }
    /// The caller drives one monotonic clock for registry/mirror/runner.
    /// No heartbeat or lease renewal is manufactured here.
    pub fn advance(
        &mut self,
        now: u64,
        control: &mut control::Coordinator,
        mirror: &mut sync::Mirror,
    ) -> Result<(), Error> {
        if now < self.now {
            return Err(Error::Clock);
        }
        control.tick(now)?;
        mirror.advance(now)?;
        self.supervisor.tick(now)?;
        self.now = now;
        if let Some(a) = &self.active {
            if matches!(a.phase, Phase::Starting | Phase::Running) || a.completion.is_some() {
                if control.metrics(a.start.job.session).is_err() {
                    self.stop_active(true)?;
                    return Ok(());
                }
                if mirror.check_lease(&a.start.lease).is_err()
                    || now >= a.live.valid_until_ms
                    || now >= a.start.job.deadline_ms
                {
                    self.stop_active(false)?;
                    return Ok(());
                }
            }
        }
        Ok(())
    }
    /// Connect the durable workspace pipeline to pre-dispatch preparation.
    /// No pin is acquired, and no process is started. The trusted host
    /// owns scratch allocation and must coordinate all writers.
    pub fn prepare_job(
        &mut self,
        now: u64,
        control: &mut control::Coordinator,
        mirror: &mut sync::Mirror,
        store: &sync::blob_store::Store,
        journal: &sync::journal::Journal,
        job: Job,
        live: &Live,
        staging_root: &Path,
        confirmed: bool,
    ) -> Result<PreparedJob, PreparedError> {
        self.advance(now, control, mirror)?;
        if !confirmed || job.session.peer != self.node {
            return Err(Error::Denied.into());
        }
        if self.active.is_some() || self.supervisor.state() != supervisor::State::Idle {
            return Err(Error::Busy.into());
        }
        Self::check_live(&job, live, now)?;
        control.metrics(job.session).map_err(Error::from)?;
        let head = mirror.head().ok_or(Error::State)?;
        if head.scope() != &job.sync_scope || head.hash() != job.snapshot {
            return Err(Error::Stale.into());
        }
        let snapshot = sync::pipeline::prepare_job_overlay(
            mirror, store, journal, now, job.snapshot, staging_root, true,
        )?;
        Ok(PreparedJob {
            job,
            snapshot: Some(snapshot),
            attempted: false,
        })
    }

    /// Verify the physical copy before the existing admission path acquires
    /// the pin. Sample trusted monotonic time *after* potentially slow I/O.
    /// Transfer custody even if admission creates an uncertain active
    /// record. If no record was created, the prepared copy stays with
    /// the caller. Never replay an attempted handle.
    pub fn start_prepared(
        &mut self,
        clock: impl FnOnce() -> u64,
        control: &mut control::Coordinator,
        mirror: &mut sync::Mirror,
        prepared: &mut PreparedJob,
        live: Live,
        pin: sync::Pin,
        confirmed: bool,
    ) -> Result<Start, PreparedError> {
        if prepared.attempted {
            return Err(Error::Stale.into());
        }
        if self.active.is_some() {
            return Err(Error::Busy.into());
        }
        let snapshot = prepared.snapshot.as_ref().ok_or(Error::State)?;
        if !confirmed || !pin.verified_overlay_and_pin || live.job != prepared.job
            || pin.scope != prepared.job.sync_scope
            || pin.node != sync_node(prepared.job.session)
            || pin.job != prepared.job.job
            || pin.revision != snapshot.revision().hash()
        {
            return Err(Error::Denied.into());
        }
        snapshot.verify()?;
        prepared.attempted = true;
        let result = self.start(
            clock(), control, mirror, prepared.job.clone(), live, pin, true,
        );
        if let Some(active) = self.active.as_mut() {
            let snapshot = prepared.snapshot.take().ok_or(Error::State)?;
            active.custody = Some(SnapshotCustody::new(snapshot));
        }
        Ok(result?)
    }

    /// Exact host-local path for launch or recovery. Never serialize it
    /// to a peer. A path is not a launch authorization.
    pub fn active_snapshot_path(&self, start: &Start) -> Result<&Path, Error> {
        let active = self.active.as_ref().filter(|a| &a.start == start).ok_or(Error::Stale)?;
        active.custody.as_ref().map(|c| c.path.as_path()).ok_or(Error::State)
    }

    /// Before dispatch: exact authorized immutable snapshot, external
    /// reservation, local model, read-only tool subset. No second F21 ledger.
    pub fn start(
        &mut self,
        now: u64,
        control: &mut control::Coordinator,
        mirror: &mut sync::Mirror,
        job: Job,
        live: Live,
        pin: sync::Pin,
        confirmed: bool,
    ) -> Result<Start, Error> {
        self.advance(now, control, mirror)?;
        if !confirmed {
            return Err(Error::Denied);
        }
        if self.active.is_some() || self.supervisor.state() != supervisor::State::Idle {
            return Err(Error::Busy);
        }
        if self.used_runs.len() >= MAX_JOBS || self.used_fences.len() >= MAX_JOBS {
            return Err(Error::Limit);
        }
        if self.used_runs.contains(job.run.as_str()) || self.used_fences.contains(&job.reservation)
        {
            return Err(Error::Stale);
        }
        if job.session.peer != self.node
            || job.session.epoch == 0
            || job.parent == job.run
            || job.scope.project.is_none()
            || job.scope.conversation.is_none()
            || job.policy_revision != job.sync_scope.policy
            || job
                .tools
                .iter()
                .any(|k| !matches!(k, ToolKind::Read | ToolKind::Search))
            || ![
                job.snapshot,
                job.task,
                job.reservation,
                job.model.weights,
                job.model.runtime,
                job.model.configuration,
                job.policy_revision,
            ]
            .into_iter()
            .all(valid)
            || (job.model.backend == Backend::Cpu) != job.model.device.is_none()
            || job.model.device.is_some_and(|d| !valid(d))
            || job.budget.context == 0
            || job.deadline_ms <= now
            || job.deadline_ms - now > MAX_JOB
        {
            return Err(Error::Invalid);
        }
        Self::check_live(&job, &live, now)?;
        control.metrics(job.session)?;
        if pin.scope != job.sync_scope
            || pin.node != sync_node(job.session)
            || pin.job != job.job
            || pin.revision != job.snapshot
        {
            return Err(Error::Denied);
        }
        let ttl = job.deadline_ms - now;
        let h = agent::Harness::new(
            job.run.clone(),
            job.scope.clone(),
            job.snapshot,
            agent::Limits {
                model_steps: job.budget.steps,
                tool_calls: job.budget.calls,
                total_tokens: job.budget.tokens,
                deadline_ms: ttl,
                repeats: job.budget.repeats,
            },
            job.tools.clone(),
            BTreeSet::new(),
            false,
        )?;
        let generation = self.next.checked_add(1).ok_or(Error::Limit)?;
        let lease = mirror.pin(now, pin, ttl)?;
        let start = Start {
            job,
            lease,
            generation,
            admitted_at_ms: now,
        };
        self.next = generation;
        self.used_runs.insert(start.job.run.as_str().to_owned());
        self.used_fences.insert(start.job.reservation);
        let evidence = BTreeSet::from([live.evidence]);
        self.active = Some(Active {
            start: start.clone(),
            harness: h,
            phase: Phase::Starting,
            live,
            process: None,
            turn: None,
            ticket: None,
            tool_evidence: BTreeSet::new(),
            evidence,
            artifacts: Vec::new(),
            artifact_bytes: 0,
            completion: None,
            custody: None,
        });
        // All preconditions above ensure this transition is legal. If an
        // invariant ever fails retain the pin and require explicit cleanup.
        if let Err(e) = self.supervisor.start(supervisor::Lease {
            generation,
            expires_at: start.lease.deadline_ms,
        }) {
            if let Some(a) = self.active.as_mut() {
                a.phase = Phase::Unknown;
            }
            return Err(e.into());
        }
        Ok(start)
    }
    fn revalidate(
        &mut self,
        now: u64,
        c: &mut control::Coordinator,
        m: &mut sync::Mirror,
        start: &Start,
        live: &Live,
    ) -> Result<(), Error> {
        self.advance(now, c, m)?;
        let a = self.active.as_ref().ok_or(Error::State)?;
        if &a.start != start {
            return Err(Error::Stale);
        }
        if !matches!(a.phase, Phase::Starting | Phase::Running) {
            return Err(Error::State);
        }
        let checked = Self::check_live(&start.job, live, now).and_then(|_| {
            if live.observed_ms < a.live.observed_ms
                || live.observed_ms == a.live.observed_ms && live != &a.live
                || live.observed_ms > a.live.observed_ms && a.evidence.contains(&live.evidence)
            {
                Err(Error::Stale)
            } else {
                Ok(())
            }
        });
        if let Err(e) = checked {
            self.stop_active(false)?;
            return Err(e);
        }
        let a = self.active.as_mut().ok_or(Error::State)?;
        if live.observed_ms > a.live.observed_ms {
            if a.evidence.len() >= 8192 {
                self.stop_active(false)?;
                return Err(Error::Limit);
            }
            a.evidence.insert(live.evidence);
        }
        a.live = live.clone();
        Ok(())
    }
    /// Retain the exact independently observed physical handle even when
    /// readiness, lease checks or effective-model checks subsequently fail.
    /// This is trusted host input, not a launch or a readiness transition.
    pub fn observe_process(&mut self, start: &Start, process: Hash) -> Result<(), Error> {
        let a = self.active.as_mut().ok_or(Error::State)?;
        if a.start != *start || a.process.is_some_and(|known| known != process) {
            return Err(Error::Stale);
        }
        if !valid(process) { return Err(Error::Evidence); }
        a.process = Some(process);
        Ok(())
    }

    pub fn ready(
        &mut self,
        now: u64,
        c: &mut control::Coordinator,
        m: &mut sync::Mirror,
        r: Ready,
        l: &Live,
    ) -> Result<(), Error> {
        self.revalidate(now, c, m, &r.start, l)?;
        let a = self.active.as_mut().ok_or(Error::State)?;
        if a.phase != Phase::Starting {
            return Err(Error::State);
        }
        // A trusted observation of a concrete process survives a failed
        // admission (for example a different effective backend). Cleanup
        // must then identify that process, not merely the logical job.
        if !r.process_and_isolation_verified
            || !valid(r.process)
            || !valid(r.evidence)
            || a.process.is_some_and(|known| known != r.process)
            || !a.evidence.insert(r.evidence)
        {
            self.stop_active(true)?;
            return Err(Error::Evidence);
        }
        a.process = Some(r.process);
        if r.effective_model != r.start.job.model {
            self.stop_active(true)?;
            return Err(Error::Evidence);
        }
        if let Err(e) = self.supervisor.started(r.start.generation) {
            self.stop_active(true)?;
            return Err(e.into());
        }
        let elapsed = Self::elapsed(a, now)?;
        if let Err(e) = a.harness.prepare(elapsed) {
            self.stop_active(true)?;
            return Err(e.into());
        }
        a.phase = Phase::Running;
        Ok(())
    }
    fn running(&mut self) -> Result<&mut Active, Error> {
        let a = self.active.as_mut().ok_or(Error::State)?;
        if a.phase != Phase::Running {
            return Err(Error::State);
        }
        Ok(a)
    }
    pub fn begin_model(
        &mut self,
        now: u64,
        c: &mut control::Coordinator,
        m: &mut sync::Mirror,
        start: &Start,
        l: &Live,
        prompt: u64,
        max_output: u64,
    ) -> Result<ModelTurn, Error> {
        self.revalidate(now, c, m, start, l)?;
        if prompt
            .checked_add(max_output)
            .is_none_or(|n| n > start.job.budget.context)
        {
            return Err(Error::Limit);
        }
        let a = self.running()?;
        let elapsed = Self::elapsed(a, now)?;
        let t = ModelTurn {
            start: start.clone(),
            turn: a.harness.begin_model(elapsed, prompt, max_output)?,
        };
        a.turn = Some(t.clone());
        Ok(t)
    }
    pub fn submit_model(
        &mut self,
        now: u64,
        c: &mut control::Coordinator,
        m: &mut sync::Mirror,
        t: &ModelTurn,
        l: &Live,
        usage: Option<agent::Usage>,
        proposal: agent::Proposal<'_>,
    ) -> Result<(), Error> {
        self.revalidate(now, c, m, &t.start, l)?;
        let a = self.running()?;
        if a.turn.as_ref() != Some(t) {
            return Err(Error::Stale);
        }
        let elapsed = Self::elapsed(a, now)?;
        let result = a.harness.submit_model(elapsed, t.turn.id, usage, proposal);
        a.turn = None;
        Ok(result?)
    }
    pub fn pending(&self, start: &Start) -> Result<Option<(&ToolCall, &Request)>, Error> {
        let a = self.active.as_ref().ok_or(Error::State)?;
        if &a.start != start || a.phase != Phase::Running {
            return Err(Error::Stale);
        }
        Ok(a.harness.pending())
    }
    pub fn evaluate(
        &mut self,
        now: u64,
        c: &mut control::Coordinator,
        m: &mut sync::Mirror,
        start: &Start,
        l: &Live,
        policy: &Policy,
    ) -> Result<Decision, Error> {
        self.revalidate(now, c, m, start, l)?;
        let a = self.running()?;
        let elapsed = Self::elapsed(a, now)?;
        Ok(a.harness.evaluate(elapsed, policy)?)
    }
    pub fn authorize(
        &mut self,
        now: u64,
        c: &mut control::Coordinator,
        m: &mut sync::Mirror,
        start: &Start,
        l: &Live,
        policy: &Policy,
        approval: Option<Approval>,
        approval_clock: u64,
    ) -> Result<ToolIntent, Error> {
        self.revalidate(now, c, m, start, l)?;
        let a = self.running()?;
        if a.ticket.is_some() {
            return Err(Error::Busy);
        }
        let (call, request) = a.harness.pending().ok_or(Error::State)?;
        let call = call.clone();
        let request = request.clone();
        let elapsed = Self::elapsed(a, now)?;
        let ticket = a
            .harness
            .authorize(elapsed, approval_clock, policy, approval)?;
        let i = ToolIntent {
            start: start.clone(),
            call,
            request,
            id: ticket.id(),
        };
        a.ticket = Some((i.clone(), ticket));
        Ok(i)
    }
    /// Host must recheck actual per-tool authority, path containment and
    /// live revocation immediately before and throughout the read effect.
    pub fn observe(
        &mut self,
        now: u64,
        c: &mut control::Coordinator,
        m: &mut sync::Mirror,
        r: ToolReceipt,
        l: &Live,
    ) -> Result<(), Error> {
        self.revalidate(now, c, m, &r.intent.start, l)?;
        let a = self.running()?;
        if a.ticket.as_ref().is_none_or(|(i, _)| i != &r.intent) {
            return Err(Error::Stale);
        }
        if !r.read_only_verified
            || !valid(r.result_sha256)
            || r.bytes > 1024 * 1024
            || a.tool_evidence.contains(r.evidence.as_str())
            || a.artifact_bytes
                .checked_add(r.bytes)
                .is_none_or(|n| n > 8 * 1024 * 1024)
        {
            self.stop_active(true)?;
            return Err(Error::Evidence);
        }
        let (_, ticket) = a.ticket.take().ok_or(Error::State)?;
        let elapsed = Self::elapsed(a, now)?;
        a.harness.observe(
            elapsed,
            ticket,
            agent::Observation {
                outcome: agent::Outcome::Success,
                revision: r.intent.start.job.snapshot,
                evidence: Some(r.evidence.clone()),
            },
        )?;
        a.tool_evidence.insert(r.evidence.as_str().to_owned());
        a.artifact_bytes += r.bytes;
        a.artifacts.push(ToolArtifact {
            call_id: r.intent.id,
            request_sha256: r.intent.request.fingerprint,
            result_sha256: r.result_sha256,
            bytes: r.bytes,
            evidence: r.evidence,
        });
        Ok(())
    }
    pub fn cancel(
        &mut self,
        now: u64,
        c: &mut control::Coordinator,
        m: &mut sync::Mirror,
        start: &Start,
    ) -> Result<(), Error> {
        self.advance(now, c, m)?;
        if self.active.as_ref().is_none_or(|a| &a.start != start) {
            return Err(Error::Stale);
        }
        self.stop_active(false)
    }
    pub fn lost(&mut self, start: &Start) -> Result<(), Error> {
        if self.active.as_ref().is_none_or(|a| &a.start != start) {
            return Err(Error::Stale);
        }
        self.stop_active(true)
    }
    /// Review the completed protocol while the reservation is still
    /// active. Return metadata and a stop intent, not the result body.
    /// No assumption that cleanup can occur while retaining authority.
    pub fn prepare_completion(
        &mut self,
        now: u64,
        c: &mut control::Coordinator,
        m: &mut sync::Mirror,
        start: &Start,
        live: &Live,
        evidence: Hash,
    ) -> Result<CompletionReview, Error> {
        self.revalidate(now, c, m, start, live)?;
        let a = self.running()?;
        if a.harness.state() != RunState::Completed
            || !a.harness.usage_known()
            || a.harness.needs_reconciliation()
            || a.turn.is_some()
            || a.ticket.is_some()
        {
            return Err(Error::State);
        }
        if !valid(evidence) || a.evidence.contains(&evidence) {
            return Err(Error::Evidence);
        }
        let review = CompletionReview {
            start: start.clone(),
            process: a.process.ok_or(Error::State)?,
            result_sha256: digest(a.harness.final_text().ok_or(Error::State)?.as_bytes()),
            confirmed_tokens: a.harness.confirmed_tokens(),
            evidence,
        };
        self.stop_active(false)?;
        let a = self.active.as_mut().ok_or(Error::State)?;
        a.evidence.insert(evidence);
        a.completion = Some(review.clone());
        Ok(review)
    }
    /// Cleanup follows pre-release completion review. The live reservation
    /// need not still exist now. Lost/expired/revoked/cancelled work cannot
    /// publish a success, even after the protocol had completed.
    pub fn finish(
        &mut self,
        now: u64,
        c: &mut control::Coordinator,
        m: &mut sync::Mirror,
        cleanup: Cleanup,
    ) -> Result<ResultRecord, Error> {
        self.advance(now, c, m)?;
        let a = self.active.as_ref().ok_or(Error::State)?;
        if a.start != cleanup.start
            || cleanup.pin_release.lease != a.start.lease
            || cleanup.process != a.process
        {
            return Err(Error::Stale);
        }
        if !cleanup.tree_absent
            || !cleanup.reservation_released
            || !cleanup.effects_resolved
            || !cleanup.pin_release.resources_released
            || !valid(cleanup.evidence)
            || cleanup.evidence == cleanup.pin_release.evidence
            || a.evidence.contains(&cleanup.evidence)
            || a.evidence.contains(&cleanup.pin_release.evidence)
        {
            return Err(Error::Evidence);
        }
        if matches!(a.phase, Phase::Starting | Phase::Running) {
            if a.harness.state() == RunState::Completed || !terminal(a.harness.state()) {
                return Err(Error::State);
            }
            self.stop_active(false)?;
        }
        let a = self.active.as_ref().ok_or(Error::State)?;
        if !matches!(self.supervisor.state(),supervisor::State::Stopping(id)|supervisor::State::Uncertain(id) if id==a.start.generation)
        {
            return Err(Error::State);
        }
        // Validate the logical release before consuming physical custody.
        // On failed deletion retain the pin and suppress completion until
        // a fresh host cleanup observation proves absence.
        m.check_release(&cleanup.pin_release)?;
        let close = self.active.as_mut().ok_or(Error::State)?
            .custody.as_mut().map_or(Ok(()), |custody| custody.close(cleanup.evidence));
        if let Err(e) = close {
            self.stop_active(true)?;
            return Err(e);
        }
        let a = self.active.as_ref().ok_or(Error::State)?;
        let eligible = a.phase == Phase::Stopping && a.completion.is_some();
        let state = if eligible {
            RunState::Completed
        } else if a.phase == Phase::Unknown {
            RunState::Interrupted
        } else if a.harness.state() == RunState::Failed {
            RunState::Failed
        } else {
            RunState::Cancelled
        };
        m.release(now, cleanup.pin_release)?;
        self.supervisor.confirmed_absent(cleanup.start.generation)?;
        let a = self.active.take().ok_or(Error::State)?;
        let text = if eligible {
            a.harness.final_text().map(str::to_owned)
        } else {
            None
        };
        let result_sha256 = text.as_ref().map(|s| digest(s.as_bytes()));
        Ok(ResultRecord {
            start: a.start,
            final_state: state,
            text,
            result_sha256,
            confirmed_tokens: a.harness.confirmed_tokens(),
            usage_known: a.harness.usage_known(),
            tool_evidence: a
                .harness
                .records()
                .iter()
                .map(|r| r.evidence.clone())
                .collect(),
            artifacts: a.artifacts,
            completion: a.completion,
            cleanup_evidence: cleanup.evidence,
        })
    }
}

#[cfg(all(test, unix))]
mod custody_tests {
    use super::*;
    use ai_workspace::sync::{Manifest, Node, Publication, Revision, Scope as SyncScope};

    #[test]
    fn unresolved_custody_drop_retains_directory() {
        struct Empty;
        impl sync::snapshot::BlobSource for Empty {
            fn read_blob(&mut self, _: &SyncScope, _: Hash, _: u64) -> sync::snapshot::Result<Vec<u8>> {
                Err(sync::Error::Evidence.into())
            }
        }
        let parent = tempfile::tempdir().unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(parent.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let scope = SyncScope { workspace: [1;32], project: [2;32], policy: [3;32], epoch: [4;32] };
        let rev = Revision::new(scope.clone(), 1, None, [5;32], Manifest::new(vec!["src".into()], vec![], true).unwrap()).unwrap();
        let mut mirror = sync::Mirror::new(scope, Node { id: [6;32], epoch: [7;32] }, 0).unwrap();
        let stage = mirror.stage(0, rev.clone(), None, true, 10).unwrap();
        mirror.publish(1, Publication { stage, manifest: rev.manifest().hash(), evidence: [8;32], committed_and_pinned: true }).unwrap();
        let snapshot = sync::snapshot::prepare_overlay(&mut mirror, 2, rev.hash(), parent.path(), &mut Empty).unwrap();
        let custody = SnapshotCustody::new(snapshot);
        let path = custody.path.clone();
        drop(custody);
        assert!(path.is_dir());
        fs::remove_dir_all(path).unwrap();
    }
}
