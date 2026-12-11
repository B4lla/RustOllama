//! F15a/F15b coordinator over the existing DAG. No I/O, network, model,
//! process, memory allocation authority or authentication. Never accept host
//! observations, reservation receipts or reviews directly from a model.
pub mod catalog;
pub mod gateway;
pub mod history;
pub mod recovery;
use super::{
    Access, Completion, Delegation, Error as DagError, Model, Placement, ResultRecord, State, Task,
};
use crate::{Revision, tools::ToolKind};
use ai_domain::{EvidenceId, RunId};
use ai_tool_broker::Scope;
use catalog::{ModelPin, NodePreference};
use std::collections::{BTreeMap, BTreeSet};

pub type Digest = [u8; 32];
const MAX_CANDIDATES: usize = 128;
const MAX_ARTIFACTS: usize = 32;
const MAX_ARTIFACT_BYTES: u64 = 8 * 1024 * 1024;
const MAX_AGGREGATE: usize = 128;
const MAX_AGE_MS: u64 = 3_600_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Dag(DagError),
    Invalid,
    Limit,
    Stale,
    Denied,
    NoRoute,
    Evidence,
    Busy,
    Overflow,
}
impl From<DagError> for Error {
    fn from(e: DagError) -> Self {
        Self::Dag(e)
    }
}
fn nonzero(d: Digest) -> bool {
    d != [0; 32]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Location {
    Remote,
    LocalSecondary,
    Principal,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Cpu,
    Cuda,
    Vulkan,
    Sycl,
    OpenVino,
}
/// A host-observed Linux CPU partition. A whole-node reservation (None)
/// conflicts with every partition. Distinct SMT siblings are not separate cores.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CpuPartition {
    pub logical: u16,
    pub package: u32,
    pub core: u32,
}
impl CpuPartition {
    pub fn valid(self) -> bool {
        self.logical < 1024
    }
    pub fn disjoint(self, other: Self) -> bool {
        self.logical != other.logical && (self.package, self.core) != (other.package, other.core)
    }
}
/// Candidate evidence must refer to the exact model/runtime/driver/config,
/// workload class, scope policy and node incarnation. No quality inference
/// from parameter count. No shared-memory budget is computed in this module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub id: u64,
    pub node: u64,
    pub node_epoch: Digest,
    /// Scoped local installation identity, only from trusted host observation.
    pub local_host: Option<Digest>,
    pub cpu_partition: Option<CpuPartition>,
    pub worker: String,
    pub location: Location,
    pub backend: Backend,
    pub model: Model,
    pub model_digest: Digest,
    pub runtime_digest: Digest,
    pub configuration: Digest,
    pub policy_revision: Digest,
    pub quality_policy: Digest,
    pub evidence: EvidenceId,
    pub observed_ms: u64,
    pub context_tokens: u64,
    pub quality_accepted: bool,
    pub snapshot: Revision,
    pub snapshot_available: bool,
    pub tools: BTreeSet<ToolKind>,
    pub isolated_write: bool,
    pub ready: bool,
    /// Host must obtain this from the unified F21 admission authority.
    /// This is a feasibility observation, not a reservation.
    pub resources_available: bool,
    pub principal_protected: bool,
    pub estimated_ms: Timing,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timing {
    pub queue: u64,
    pub sync: u64,
    pub load: u64,
    pub prefill: u64,
    pub generation: u64,
    pub tools: u64,
    pub verification: u64,
    pub rework: u64,
}
impl Timing {
    pub fn total(self) -> Option<u64> {
        [
            self.queue,
            self.sync,
            self.load,
            self.prefill,
            self.generation,
            self.tools,
            self.verification,
            self.rework,
        ]
        .into_iter()
        .try_fold(0_u64, |sum, n| sum.checked_add(n))
        .filter(|n| *n > 0)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    RemoteFirst,
    Manual(u64),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Constraints {
    pub choice: Choice,
    pub allow_local_secondary: bool,
    pub allow_principal: bool,
    pub policy_revision: Digest,
    pub quality_policy: Digest,
    pub context_tokens: u64,
    pub max_observation_age_ms: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exclusion {
    Invalid,
    ManualMismatch,
    Cloud,
    Model,
    Stale,
    Policy,
    Quality,
    Context,
    Snapshot,
    Permissions,
    NotReady,
    Resources,
    Principal,
    LocalFallback,
    Deadline,
    Busy,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rejected {
    pub candidate: u64,
    pub reason: Exclusion,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub task: String,
    pub snapshot: Revision,
    pub selected: Option<Candidate>,
    pub rejected: Vec<Rejected>,
    pub estimated_ms: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reservation {
    pub epoch: Digest,
    pub scope: Scope,
    pub parent: RunId,
    pub task: String,
    pub snapshot: Revision,
    pub candidate: u64,
    pub candidate_evidence: EvidenceId,
    pub node: u64,
    pub node_epoch: Digest,
    pub cpu_partition: Option<CpuPartition>,
    pub worker: String,
    pub backend: Backend,
    pub quality_policy: Digest,
    pub model_digest: Digest,
    pub runtime_digest: Digest,
    pub configuration: Digest,
    pub policy_revision: Digest,
    /// Unique fence allocated by the external admission authority.
    pub fence: Digest,
    pub deadline_ms: u64,
    pub evidence: EvidenceId,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dispatch {
    pub reservation: Reservation,
    pub candidate: Candidate,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub reservation: Reservation,
    pub evidence: EvidenceId,
    pub resources_released: bool,
    pub effects_resolved: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtifactKind {
    Source,
    Search,
    Test,
    Patch,
    Review,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Artifact {
    pub kind: ArtifactKind,
    pub digest: Digest,
    pub bytes: u64,
    pub evidence: EvidenceId,
}
/// Body text and artifacts remain untrusted data, even after review.
/// No file body, provider transcript or credentials are copied by default.
#[derive(Debug, Clone)]
pub struct Report {
    pub result: ResultRecord,
    pub artifacts: Vec<Artifact>,
    /// Trusted pinned local CPU accounting; never deserialized from provider input.
    pub resources: Option<history::ProcessUsage>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    pub task: String,
    pub result_evidence: EvidenceId,
    pub snapshot: Revision,
    pub evidence: EvidenceId,
    pub accepted: bool,
}
#[derive(Debug, Clone)]
struct Accepted {
    report: Report,
    dispatch: Dispatch,
    review: Option<Review>,
    release_evidence: EvidenceId,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reference {
    pub task: String,
    pub node: u64,
    pub model_digest: Digest,
    pub result_evidence: EvidenceId,
    pub review_evidence: EvidenceId,
    pub release_evidence: EvidenceId,
    pub artifacts: Vec<Artifact>,
    pub tokens: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Aggregate {
    pub snapshot: Revision,
    pub results: Vec<Reference>,
    pub confirmed_tokens: u64,
    /// Patches remain separate. Multiple patches never imply a safe merge.
    pub patches: Vec<(String, Digest)>,
}
/// Host-facing operational metadata, without task inputs, result bodies,
/// paths, credentials, or reservation tokens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskProgress {
    pub task: String,
    pub agent: String,
    pub role: super::Role,
    pub state: State,
    pub node: Option<u64>,
    pub slot_held: bool,
    pub token_budget: u64,
    /// Reported only after a validated result. Unknown is never zero.
    pub reported_tokens: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunProgress {
    pub catalog_revision: Option<u64>,
    pub tasks: Vec<TaskProgress>,
}

pub struct Coordinator {
    dag: Delegation,
    epoch: Digest,
    dispatches: BTreeMap<String, Dispatch>,
    reports: BTreeMap<String, Accepted>,
    used_fences: BTreeSet<Digest>,
    used_evidence: BTreeSet<String>,
    agent_routes: BTreeMap<String, NodePreference>,
    catalog_revision: Option<u64>,
    last_node: BTreeMap<String, u64>,
    intent_fingerprints: BTreeMap<String, Digest>,
}
impl Coordinator {
    pub fn new(dag: Delegation, epoch: Digest) -> Result<Self, Error> {
        // Cannot wrap a partially executed legacy DAG and lose its authority.
        if !nonzero(epoch) || !dag.entries.is_empty() || dag.stopped {
            return Err(Error::Invalid);
        }
        Ok(Self {
            dag,
            epoch,
            dispatches: BTreeMap::new(),
            reports: BTreeMap::new(),
            used_fences: BTreeSet::new(),
            used_evidence: BTreeSet::new(),
            agent_routes: BTreeMap::new(),
            catalog_revision: None,
            last_node: BTreeMap::new(),
            intent_fingerprints: BTreeMap::new(),
        })
    }
    pub fn advance(&mut self, now: u64) -> Result<(), Error> {
        self.dag.advance(now)?;
        // Fence expired reservations even when the caller uses advance
        // rather than expire. Keep physical slots until release receipt.
        let scope = self.dag.scope.clone();
        let parent = self.dag.parent.clone();
        for (id, d) in &self.dispatches {
            if now >= d.reservation.deadline_ms
                && self.dag.state(&scope, &parent, id)? == State::Running
            {
                self.dag.cancel(&scope, &parent, id)?;
            }
        }
        Ok(())
    }
    pub fn reserved_tokens(&self) -> u64 {
        self.dag.reserved_tokens()
    }
    pub fn state(&self, scope: &Scope, parent: &RunId, id: &str) -> Result<State, Error> {
        Ok(self.dag.state(scope, parent, id)?)
    }
    /// Bounded by the run task limit; scope checked before reading rows.
    pub fn progress(&self, scope: &Scope, parent: &RunId) -> Result<RunProgress, Error> {
        self.dag.check(scope, parent)?;
        let mut tasks = Vec::with_capacity(self.dag.entries.len());
        for (id, entry) in &self.dag.entries {
            let agent = self
                .dag
                .registry
                .get(&entry.task.agent)
                .ok_or(Error::Stale)?;
            tasks.push(TaskProgress {
                task: id.clone(),
                agent: entry.task.agent.clone(),
                role: agent.role,
                state: entry.state,
                node: self.last_node.get(id).copied(),
                slot_held: self.dispatches.contains_key(id),
                token_budget: entry.task.tokens,
                reported_tokens: self.reports.get(id).and_then(|r| r.report.result.tokens),
            });
        }
        Ok(RunProgress {
            catalog_revision: self.catalog_revision,
            tasks,
        })
    }
    /// Atomic fan-out admission in original dependency order. A failure
    /// rolls back newly inserted tasks and reservations; no effects occurred.
    pub fn submit_batch(
        &mut self,
        scope: &Scope,
        parent: &RunId,
        tasks: Vec<Task>,
    ) -> Result<(), Error> {
        self.dag.check(scope, parent)?;
        if tasks.is_empty() || tasks.len() > self.dag.limits.tasks {
            return Err(Error::Limit);
        }
        let previous = self.dag.reserved_tokens;
        let mut inserted = Vec::new();
        for task in tasks {
            let id = task.id.clone();
            if !nonzero(task.snapshot) {
                for key in inserted {
                    self.dag.entries.remove(&key);
                }
                self.dag.reserved_tokens = previous;
                return Err(Error::Invalid);
            }
            if let Err(e) = self.dag.submit(scope, parent, task) {
                for key in inserted {
                    self.dag.entries.remove(&key);
                }
                self.dag.reserved_tokens = previous;
                return Err(e.into());
            }
            inserted.push(id);
        }
        Ok(())
    }
    fn eligible(
        &self,
        task: &Task,
        model: &Model,
        c: &Candidate,
        rules: Constraints,
    ) -> Result<(u8, u64), Exclusion> {
        if c.id == 0
            || c.node == 0
            || !super::id_ok(&c.worker)
            || c.cpu_partition.is_some_and(|p| {
                !p.valid()
                    || c.backend != Backend::Cpu
                    || c.location != Location::LocalSecondary
                    || c.local_host.is_none_or(|host| !nonzero(host))
            })
            || ![
                c.node_epoch,
                c.model_digest,
                c.runtime_digest,
                c.configuration,
            ]
            .into_iter()
            .all(nonzero)
        {
            return Err(Exclusion::Invalid);
        }
        if matches!(rules.choice, Choice::Manual(id) if id != c.id) {
            return Err(Exclusion::ManualMismatch);
        }
        // A2: local delegation only in this lab; provider execution and
        // subscription quotas are never silently selected by the router.
        if !matches!(c.model, Model::Local { .. }) {
            return Err(Exclusion::Cloud);
        }
        if &c.model != model {
            return Err(Exclusion::Model);
        }
        if matches!(model, Model::Local { model } if model.starts_with(ModelPin::PREFIX)
            && ModelPin::parse(model).is_none_or(|pin| pin.blob_digest != c.model_digest))
        {
            return Err(Exclusion::Model);
        }
        if self
            .dag
            .now
            .checked_sub(c.observed_ms)
            .is_none_or(|age| age > rules.max_observation_age_ms)
        {
            return Err(Exclusion::Stale);
        }
        if c.policy_revision != rules.policy_revision {
            return Err(Exclusion::Policy);
        }
        if !c.quality_accepted || c.quality_policy != rules.quality_policy {
            return Err(Exclusion::Quality);
        }
        if c.context_tokens < rules.context_tokens {
            return Err(Exclusion::Context);
        }
        if !c.snapshot_available || c.snapshot != task.snapshot {
            return Err(Exclusion::Snapshot);
        }
        if !task.tools.is_subset(&c.tools)
            || (task.access == Access::IsolatedWrite && !c.isolated_write)
        {
            return Err(Exclusion::Permissions);
        }
        if !c.ready {
            return Err(Exclusion::NotReady);
        }
        if !c.resources_available {
            return Err(Exclusion::Resources);
        }
        let rank = match c.location {
            Location::Remote => 0,
            Location::LocalSecondary if rules.allow_local_secondary => 1,
            Location::LocalSecondary => return Err(Exclusion::LocalFallback),
            Location::Principal if rules.allow_principal && c.principal_protected => 2,
            Location::Principal => return Err(Exclusion::Principal),
        };
        // Whole-node remains exclusive by default. Only a trusted host
        // partition with the same installation and boot can share a node.
        if self.dispatches.values().any(|d| {
            let active = &d.candidate;
            active.worker == c.worker
                || (active.node == c.node
                    && !(active.local_host == c.local_host
                        && active.node_epoch == c.node_epoch
                        && matches!((active.cpu_partition, c.cpu_partition),
                            (Some(a), Some(b)) if a.disjoint(b))))
        }) {
            return Err(Exclusion::Busy);
        }
        let estimate = c.estimated_ms.total().ok_or(Exclusion::Invalid)?;
        if self
            .dag
            .now
            .checked_add(estimate)
            .is_none_or(|end| end >= task.deadline_ms)
        {
            return Err(Exclusion::Deadline);
        }
        Ok((rank, estimate))
    }
    /// Pure preview. Host provides verified eligible candidate inventory;
    /// do not pass arbitrary model-controlled endpoints. No allocation.
    pub fn plan(
        &self,
        scope: &Scope,
        parent: &RunId,
        id: &str,
        candidates: &[Candidate],
        rules: Constraints,
    ) -> Result<Plan, Error> {
        self.dag.check(scope, parent)?;
        if candidates.len() > MAX_CANDIDATES
            || rules.context_tokens == 0
            || !(1..=MAX_AGE_MS).contains(&rules.max_observation_age_ms)
            || !nonzero(rules.policy_revision)
            || !nonzero(rules.quality_policy)
        {
            return Err(Error::Invalid);
        }
        if matches!(rules.choice, Choice::Manual(0)) {
            return Err(Error::Invalid);
        }
        let entry = self.dag.entries.get(id).ok_or(DagError::Missing)?;
        if self.dag.stopped
            || entry.state != State::Queued
            || self.dag.now >= entry.task.deadline_ms
        {
            return Err(Error::Dag(DagError::State));
        }
        if entry.task.dependencies.iter().any(|dep| {
            self.dag
                .entries
                .get(dep)
                .is_none_or(|e| e.state != State::Accepted)
        }) {
            return Err(Error::Dag(DagError::Dependency));
        }
        let agent = self
            .dag
            .registry
            .get(&entry.task.agent)
            .ok_or(DagError::Missing)?;
        let mut seen = BTreeSet::new();
        let mut rejected = Vec::new();
        let mut best: Option<((u8, u64, u64), &Candidate)> = None;
        for c in candidates {
            if !seen.insert(c.id) {
                return Err(Error::Invalid);
            }
            let matches_pin = match self.agent_routes.get(&agent.id) {
                Some(NodePreference::Pinned(node)) => node.get() == c.node,
                Some(NodePreference::LocalCpu { host }) => {
                    c.location == Location::LocalSecondary
                        && c.backend == Backend::Cpu
                        && c.local_host.as_ref() == Some(host)
                }
                Some(NodePreference::Automatic) | None => true,
            };
            if !matches_pin {
                rejected.push(Rejected {
                    candidate: c.id,
                    reason: Exclusion::ManualMismatch,
                });
                continue;
            }
            match self.eligible(&entry.task, &agent.model, c, rules) {
                Ok((rank, estimate)) => {
                    let score = (rank, estimate, c.id);
                    if best.as_ref().is_none_or(|(old, _)| score < *old) {
                        best = Some((score, c));
                    }
                }
                Err(reason) => rejected.push(Rejected {
                    candidate: c.id,
                    reason,
                }),
            }
        }
        Ok(Plan {
            task: id.to_owned(),
            snapshot: entry.task.snapshot,
            selected: best.as_ref().map(|(_, c)| (*c).clone()),
            estimated_ms: best.map(|(score, _)| score.1),
            rejected,
        })
    }
    /// Recompute selection with current host observations. External F21
    /// authority must already hold the exact reservation; a boolean
    /// resources_available alone is never sufficient. No second RAM ledger.
    /// If this returns error, caller must explicitly reconcile/release its
    /// external reservation. No effects or automatic retries here.
    #[expect(
        clippy::too_many_arguments,
        reason = "Keep the live placement input, exact reservation and explicit confirmation visible at the admission boundary."
    )]
    pub fn start(
        &mut self,
        scope: &Scope,
        parent: &RunId,
        id: &str,
        candidates: &[Candidate],
        rules: Constraints,
        reservation: Reservation,
        confirmed: bool,
    ) -> Result<Dispatch, Error> {
        if !confirmed {
            return Err(Error::Denied);
        }
        let plan = self.plan(scope, parent, id, candidates, rules)?;
        let c = plan.selected.ok_or(Error::NoRoute)?;
        let estimate = plan.estimated_ms.ok_or(Error::Invalid)?;
        let task = self.dag.admitted_task(scope, parent, id)?;
        if reservation.epoch != self.epoch
            || &reservation.scope != scope
            || &reservation.parent != parent
            || reservation.task != id
            || reservation.snapshot != task.snapshot
            || reservation.candidate != c.id
            || reservation.candidate_evidence != c.evidence
            || reservation.node != c.node
            || reservation.node_epoch != c.node_epoch
            || reservation.cpu_partition != c.cpu_partition
            || reservation.worker != c.worker
            || reservation.backend != c.backend
            || reservation.quality_policy != rules.quality_policy
            || reservation.model_digest != c.model_digest
            || reservation.runtime_digest != c.runtime_digest
            || reservation.configuration != c.configuration
            || reservation.policy_revision != rules.policy_revision
            || !nonzero(reservation.fence)
            || self.used_fences.contains(&reservation.fence)
            || self.used_evidence.contains(reservation.evidence.as_str())
            || reservation.deadline_ms > task.deadline_ms
            || self
                .dag
                .now
                .checked_add(estimate)
                .is_none_or(|end| end >= reservation.deadline_ms)
        {
            return Err(Error::Stale);
        }
        self.dag.start(
            scope,
            parent,
            id,
            Placement {
                worker: c.worker.clone(),
                model: c.model.clone(),
                isolated_write: c.isolated_write,
            },
        )?;
        self.used_fences.insert(reservation.fence);
        self.used_evidence
            .insert(reservation.evidence.as_str().to_owned());
        let dispatch = Dispatch {
            reservation,
            candidate: c,
        };
        self.last_node
            .insert(id.to_owned(), dispatch.candidate.node);
        self.intent_fingerprints
            .insert(id.to_owned(), recovery::fingerprint(&dispatch));
        self.dispatches.insert(id.to_owned(), dispatch.clone());
        Ok(dispatch)
    }
    /// Revalidate the exact dispatch before any new host-controlled tool
    /// effect. This is not a grant. Policy drift requests cancellation and
    /// retains the physical slot until reconciliation.
    pub fn revalidate(
        &mut self,
        scope: &Scope,
        parent: &RunId,
        dispatch: &Dispatch,
        policy_revision: Digest,
        now: u64,
    ) -> Result<(), Error> {
        self.dag.check(scope, parent)?;
        self.advance(now)?;
        let id = &dispatch.reservation.task;
        if self.dispatches.get(id) != Some(dispatch)
            || self.dag.state(scope, parent, id)? != State::Running
        {
            return Err(Error::Stale);
        }
        if now >= dispatch.reservation.deadline_ms
            || policy_revision != dispatch.reservation.policy_revision
        {
            self.dag.cancel(scope, parent, id)?;
            return Err(Error::Denied);
        }
        Ok(())
    }
    pub fn active(&self, scope: &Scope, parent: &RunId) -> Result<Vec<Dispatch>, Error> {
        self.dag.check(scope, parent)?;
        Ok(self.dispatches.values().cloned().collect())
    }
    /// Expiring a reservation or losing a node retains the slot until a
    /// trusted physical release receipt. No new job on the same node.
    pub fn expire(
        &mut self,
        scope: &Scope,
        parent: &RunId,
        now: u64,
    ) -> Result<Vec<Dispatch>, Error> {
        self.dag.check(scope, parent)?;
        self.advance(now)?;
        let mut stop = Vec::new();
        for (id, d) in &self.dispatches {
            if matches!(
                self.dag.state(scope, parent, id)?,
                State::CancelRequested | State::Unknown
            ) {
                stop.push(d.clone());
            }
        }
        Ok(stop)
    }
    pub fn lost(
        &mut self,
        scope: &Scope,
        parent: &RunId,
        dispatch: &Dispatch,
    ) -> Result<(), Error> {
        self.dag.check(scope, parent)?;
        if self.dispatches.get(&dispatch.reservation.task) != Some(dispatch) {
            return Err(Error::Stale);
        }
        self.dag.lost(
            scope,
            parent,
            &dispatch.reservation.task,
            &dispatch.candidate.worker,
        )?;
        Ok(())
    }
    /// Cancel one task and block its dependants. Running/unknown work
    /// keeps the original dispatch for explicit stop reconciliation.
    pub fn cancel(
        &mut self,
        scope: &Scope,
        parent: &RunId,
        id: &str,
    ) -> Result<Option<Dispatch>, Error> {
        self.dag.cancel(scope, parent, id)?;
        Ok(self.dispatches.get(id).cloned())
    }
    pub fn cancel_all(&mut self, scope: &Scope, parent: &RunId) -> Result<Vec<Dispatch>, Error> {
        self.dag.cancel_all(scope, parent)?;
        self.active(scope, parent)
    }
    fn released(&self, receipt: &Release) -> Result<&Dispatch, Error> {
        let d = self
            .dispatches
            .get(&receipt.reservation.task)
            .ok_or(Error::Stale)?;
        if d.reservation != receipt.reservation
            || self.used_evidence.contains(receipt.evidence.as_str())
        {
            return Err(Error::Stale);
        }
        if !receipt.resources_released || !receipt.effects_resolved {
            return Err(Error::Evidence);
        }
        Ok(d)
    }
    /// Report only after actual terminal/release evidence; unknown/failed
    /// work cannot become accepted by a late model output.
    pub fn report(
        &mut self,
        scope: &Scope,
        parent: &RunId,
        release: Release,
        report: Report,
    ) -> Result<(), Error> {
        self.dag.check(scope, parent)?;
        let d = self.released(&release)?.clone();
        let id = &d.reservation.task;
        if self.dag.state(scope, parent, id)? != State::Running
            || self.dag.now >= d.reservation.deadline_ms
        {
            return Err(Error::Stale);
        }
        let task = self.dag.admitted_task(scope, parent, id)?;
        let mut seen = BTreeSet::new();
        let mut bytes = 0_u64;
        let mut patches = Vec::new();
        if report.artifacts.len() > MAX_ARTIFACTS
            || report.artifacts.is_empty()
            || report.resources.is_some_and(|usage| {
                !usage.valid()
                    || d.candidate.location != Location::LocalSecondary
                    || d.candidate.backend != Backend::Cpu
            })
            || report.result.snapshot != task.snapshot
            || !seen.insert(report.result.evidence.as_str().to_owned())
            || !seen.insert(release.evidence.as_str().to_owned())
        {
            return Err(Error::Evidence);
        }
        for a in &report.artifacts {
            bytes = bytes.checked_add(a.bytes).ok_or(Error::Overflow)?;
            if bytes > MAX_ARTIFACT_BYTES
                || a.bytes == 0
                || !nonzero(a.digest)
                || !seen.insert(a.evidence.as_str().to_owned())
            {
                return Err(Error::Evidence);
            }
            if a.kind == ArtifactKind::Patch {
                patches.push(a.digest);
            }
        }
        if seen.iter().any(|id| self.used_evidence.contains(id)) {
            return Err(Error::Evidence);
        }
        if match report.result.patch {
            Some(p) => task.access != Access::IsolatedWrite || patches.as_slice() != [p],
            None => !patches.is_empty(),
        } {
            return Err(Error::Evidence);
        }
        // Legacy result validates summary, tokens and snapshot. If it
        // rejects, physical release was already established; keep evidence
        // and remove the dispatch, but never mark the result successful.
        let result = self.dag.result(
            scope,
            parent,
            id,
            &d.candidate.worker,
            report.result.clone(),
        );
        self.used_evidence
            .insert(release.evidence.as_str().to_owned());
        self.dispatches.remove(id);
        result?;
        self.used_evidence.extend(seen);
        self.reports.insert(
            id.clone(),
            Accepted {
                report,
                dispatch: d,
                review: None,
                release_evidence: release.evidence,
            },
        );
        Ok(())
    }
    pub fn confirm_stop(
        &mut self,
        scope: &Scope,
        parent: &RunId,
        release: Release,
        completion: Completion,
    ) -> Result<(), Error> {
        self.dag.check(scope, parent)?;
        let d = self.released(&release)?.clone();
        self.dag.confirm_stop(
            scope,
            parent,
            &d.reservation.task,
            &d.candidate.worker,
            completion,
        )?;
        self.used_evidence
            .insert(release.evidence.as_str().to_owned());
        self.dispatches.remove(&d.reservation.task);
        Ok(())
    }
    pub fn pending(&self, scope: &Scope, parent: &RunId, id: &str) -> Result<&Report, Error> {
        self.dag.pending_result(scope, parent, id)?;
        Ok(&self.reports.get(id).ok_or(Error::Stale)?.report)
    }
    /// Trusted supervisor review, not model self-certification. Exact
    /// result/snapshot and unique review evidence; no automatic patch apply.
    pub fn review(
        &mut self,
        scope: &Scope,
        parent: &RunId,
        review: Review,
        confirmed: bool,
    ) -> Result<(), Error> {
        self.dag.check(scope, parent)?;
        if !confirmed || self.used_evidence.contains(review.evidence.as_str()) {
            return Err(Error::Denied);
        }
        let r = self.reports.get_mut(&review.task).ok_or(Error::Stale)?;
        if r.review.is_some()
            || r.report.result.evidence != review.result_evidence
            || r.report.result.snapshot != review.snapshot
        {
            return Err(Error::Stale);
        }
        self.dag.review(
            scope,
            parent,
            &review.task,
            &review.result_evidence,
            review.accepted,
        )?;
        self.used_evidence
            .insert(review.evidence.as_str().to_owned());
        r.review = Some(review);
        Ok(())
    }
    /// Fan-in returns only references, no automatic concatenation of
    /// worker text or patches. Every requested task must be accepted at
    /// the exact snapshot. Summaries remain separately inspectable data.
    pub fn aggregate(
        &self,
        scope: &Scope,
        parent: &RunId,
        ids: &[String],
        snapshot: Revision,
    ) -> Result<Aggregate, Error> {
        self.dag.check(scope, parent)?;
        if ids.is_empty() || ids.len() > MAX_AGGREGATE || !nonzero(snapshot) {
            return Err(Error::Limit);
        }
        let mut seen = BTreeSet::new();
        let mut results = Vec::new();
        let mut patches = Vec::new();
        let mut confirmed_tokens = 0_u64;
        for id in ids {
            if !seen.insert(id) {
                return Err(Error::Invalid);
            }
            let result = self.dag.accepted_result(scope, parent, id)?;
            let r = self.reports.get(id).ok_or(Error::Stale)?;
            let review = r
                .review
                .as_ref()
                .filter(|v| v.accepted)
                .ok_or(Error::Denied)?;
            if result.snapshot != snapshot {
                return Err(Error::Stale);
            }
            let tokens = result.tokens.ok_or(Error::Evidence)?;
            confirmed_tokens = confirmed_tokens
                .checked_add(tokens)
                .ok_or(Error::Overflow)?;
            if let Some(p) = result.patch {
                patches.push((id.clone(), p));
            }
            results.push(Reference {
                task: id.clone(),
                node: r.dispatch.candidate.node,
                model_digest: r.dispatch.candidate.model_digest,
                result_evidence: result.evidence.clone(),
                review_evidence: review.evidence.clone(),
                release_evidence: r.release_evidence.clone(),
                artifacts: r.report.artifacts.clone(),
                tokens,
            });
        }
        Ok(Aggregate {
            snapshot,
            results,
            confirmed_tokens,
            patches,
        })
    }
}
