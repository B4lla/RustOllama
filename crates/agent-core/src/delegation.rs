//! F15 laboratory, single supervisor, no I/O. Host must authenticate callers,
//! enforce F05 and isolate worktrees. IDs and evidence are correlation only.
pub mod orchestration;
use crate::{Revision, tools::ToolKind};
use ai_domain::{EvidenceId, RunId};
use ai_tool_broker::Scope;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Scope,
    Denied,
    Limit,
    Duplicate,
    Missing,
    State,
    Stale,
    Clock,
    Dependency,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Explorer,
    Researcher,
    TestRunner,
    Reviewer,
    ImplementationWorker,
    Custom,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    ReadOnly,
    IsolatedWrite,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Model {
    Local { model: String },
    Provider { model: String, account: String },
}
impl Model {
    fn valid(&self) -> bool {
        match self {
            Self::Local { model } => text_ok(model, 256),
            Self::Provider { model, account } => text_ok(model, 256) && id_ok(account),
        }
    }
}
#[derive(Debug, Clone)]
pub struct Agent {
    pub id: String,
    pub role: Role,
    pub model: Model,
    pub tools: BTreeSet<ToolKind>,
    pub access: Access,
}
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub tasks: usize,
    pub parallel: usize,
    pub tokens: u64,
    pub deadline_ms: u64,
    pub result_bytes: usize,
}
#[derive(Debug, Clone)]
pub struct Task {
    pub id: String,
    pub agent: String,
    pub goal: String,
    pub acceptance: String,
    pub snapshot: Revision,
    pub dependencies: Vec<String>,
    pub tools: BTreeSet<ToolKind>,
    pub access: Access,
    pub tokens: u64,
    pub deadline_ms: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Queued,
    Running,
    AwaitingReview,
    Accepted,
    Rejected,
    Failed,
    Blocked,
    CancelRequested,
    Cancelled,
    Unknown,
}
#[derive(Debug, Clone)]
pub struct ResultRecord {
    pub evidence: EvidenceId,
    pub snapshot: Revision,
    pub summary: String,
    pub patch: Option<Revision>,
    pub tokens: Option<u64>,
}
#[derive(Debug, Clone)]
struct Entry {
    task: Task,
    state: State,
    worker: Option<String>,
    result: Option<ResultRecord>,
}
/// A placement is supplied by the trusted host, not selected by a model.
/// `isolated_write` is a host assertion, not proof of actual isolation.
pub struct Placement {
    pub worker: String,
    pub model: Model,
    pub isolated_write: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Completion {
    Failed,
    Cancelled,
}

pub(crate) fn id_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}
pub(crate) fn text_ok(s: &str, max: usize) -> bool {
    !s.trim().is_empty() && s.len() <= max && !s.contains('\0')
}
fn allows(access: Access, tools: &BTreeSet<ToolKind>) -> bool {
    access == Access::IsolatedWrite
        || tools
            .iter()
            .all(|t| matches!(t, ToolKind::Read | ToolKind::Search))
}
fn live(state: State) -> bool {
    matches!(
        state,
        State::Running | State::CancelRequested | State::Unknown
    )
}
fn bad_dependency(state: State) -> bool {
    matches!(
        state,
        State::Rejected
            | State::Failed
            | State::Blocked
            | State::CancelRequested
            | State::Cancelled
            | State::Unknown
    )
}

pub struct Delegation {
    scope: Scope,
    parent: RunId,
    limits: Limits,
    tools: BTreeSet<ToolKind>,
    access: Access,
    registry: BTreeMap<String, Agent>,
    entries: BTreeMap<String, Entry>,
    reserved_tokens: u64,
    now: u64,
    stopped: bool,
}
impl Delegation {
    /// Registry and permissions are host-configured and immutable for this run.
    /// Time values are elapsed monotonic milliseconds relative to parent start.
    pub fn new(
        scope: Scope,
        parent: RunId,
        limits: Limits,
        tools: BTreeSet<ToolKind>,
        access: Access,
        agents: Vec<Agent>,
    ) -> Result<Self, Error> {
        if scope.project.is_none()
            || scope.conversation.is_none()
            || !allows(access, &tools)
            || !(1..=128).contains(&limits.tasks)
            || !(1..=limits.tasks).contains(&limits.parallel)
            || limits.tokens == 0
            || limits.deadline_ms == 0
            || !(1..=65536).contains(&limits.result_bytes)
            || agents.is_empty()
            || agents.len() > 128
        {
            return Err(Error::Invalid);
        }
        let mut registry = BTreeMap::new();
        for agent in agents {
            if !id_ok(&agent.id)
                || !agent.model.valid()
                || !agent.tools.is_subset(&tools)
                || !allows(agent.access, &agent.tools)
                || (agent.access == Access::IsolatedWrite && access != Access::IsolatedWrite)
            {
                return Err(Error::Denied);
            }
            if registry.insert(agent.id.clone(), agent).is_some() {
                return Err(Error::Duplicate);
            }
        }
        Ok(Self {
            scope,
            parent,
            limits,
            tools,
            access,
            registry,
            entries: BTreeMap::new(),
            reserved_tokens: 0,
            now: 0,
            stopped: false,
        })
    }
    fn check(&self, scope: &Scope, parent: &RunId) -> Result<(), Error> {
        if *scope != self.scope || *parent != self.parent {
            return Err(Error::Scope);
        }
        Ok(())
    }
    /// Only the parent may submit. Dependencies must already exist, making cycles impossible.
    /// Reservations are lifetime allocations, never refunded after failure/unknown usage.
    pub fn submit(&mut self, scope: &Scope, caller: &RunId, task: Task) -> Result<(), Error> {
        self.check(scope, caller)?;
        if self.stopped || self.now >= self.limits.deadline_ms {
            return Err(Error::State);
        }
        if !id_ok(&task.id)
            || !text_ok(&task.goal, 8192)
            || !text_ok(&task.acceptance, 8192)
            || task.tokens == 0
            || task.deadline_ms <= self.now
            || task.deadline_ms > self.limits.deadline_ms
        {
            return Err(Error::Invalid);
        }
        if self.entries.contains_key(&task.id) {
            return Err(Error::Duplicate);
        }
        let agent = self.registry.get(&task.agent).ok_or(Error::Missing)?;
        if !task.tools.is_subset(&self.tools)
            || !task.tools.is_subset(&agent.tools)
            || !allows(task.access, &task.tools)
            || (task.access == Access::IsolatedWrite
                && (agent.access != Access::IsolatedWrite || self.access != Access::IsolatedWrite))
        {
            return Err(Error::Denied);
        }
        let mut deps = BTreeSet::new();
        if task.dependencies.len() > self.limits.tasks {
            return Err(Error::Limit);
        }
        for dep in &task.dependencies {
            if !deps.insert(dep)
                || self
                    .entries
                    .get(dep)
                    .is_none_or(|e| bad_dependency(e.state))
            {
                return Err(Error::Dependency);
            }
        }
        let total = self
            .reserved_tokens
            .checked_add(task.tokens)
            .ok_or(Error::Limit)?;
        if self.entries.len() >= self.limits.tasks || total > self.limits.tokens {
            return Err(Error::Limit);
        }
        self.reserved_tokens = total;
        self.entries.insert(
            task.id.clone(),
            Entry {
                task,
                state: State::Queued,
                worker: None,
                result: None,
            },
        );
        Ok(())
    }
    pub fn state(&self, scope: &Scope, parent: &RunId, id: &str) -> Result<State, Error> {
        self.check(scope, parent)?;
        Ok(self.entries.get(id).ok_or(Error::Missing)?.state)
    }
    /// Host retrieves the immutable admitted task for dispatch, never a new model proposal.
    pub fn admitted_task(&self, scope: &Scope, parent: &RunId, id: &str) -> Result<&Task, Error> {
        self.check(scope, parent)?;
        Ok(&self.entries.get(id).ok_or(Error::Missing)?.task)
    }
    pub fn reserved_tokens(&self) -> u64 {
        self.reserved_tokens
    }
    /// Advance before dispatching or consuming events. Expiry never asserts a worker exited.
    pub fn advance(&mut self, now: u64) -> Result<(), Error> {
        if now < self.now {
            return Err(Error::Clock);
        }
        self.now = now;
        if now >= self.limits.deadline_ms {
            self.stopped = true;
        }
        for entry in self.entries.values_mut() {
            if self.stopped || now >= entry.task.deadline_ms {
                Self::stop_entry(entry);
            }
        }
        self.propagate();
        Ok(())
    }
    pub fn start(
        &mut self,
        scope: &Scope,
        parent: &RunId,
        id: &str,
        placement: Placement,
    ) -> Result<(), Error> {
        self.check(scope, parent)?;
        if self.stopped || !id_ok(&placement.worker) {
            return Err(Error::State);
        }
        let entry = self.entries.get(id).ok_or(Error::Missing)?;
        if entry.state != State::Queued {
            return Err(Error::State);
        }
        if entry.task.dependencies.iter().any(|d| {
            self.entries
                .get(d)
                .is_none_or(|e| e.state != State::Accepted)
        }) {
            return Err(Error::Dependency);
        }
        let agent = self.registry.get(&entry.task.agent).ok_or(Error::Missing)?;
        if agent.model != placement.model
            || (entry.task.access == Access::IsolatedWrite && !placement.isolated_write)
        {
            return Err(Error::Denied);
        }
        if self.entries.values().filter(|e| live(e.state)).count() >= self.limits.parallel
            || self
                .entries
                .values()
                .any(|e| live(e.state) && e.worker.as_deref() == Some(placement.worker.as_str()))
        {
            return Err(Error::Limit);
        }
        let entry = self.entries.get_mut(id).ok_or(Error::Missing)?;
        entry.worker = Some(placement.worker);
        entry.state = State::Running;
        Ok(())
    }
    fn worker_entry(
        &mut self,
        scope: &Scope,
        parent: &RunId,
        id: &str,
        worker: &str,
    ) -> Result<&mut Entry, Error> {
        self.check(scope, parent)?;
        let entry = self.entries.get_mut(id).ok_or(Error::Missing)?;
        if entry.worker.as_deref() != Some(worker) {
            return Err(Error::Stale);
        }
        Ok(entry)
    }
    /// Host must verify terminal event and release of the runner before calling.
    /// Unverified usage, wrong snapshot, overbudget or unexpected patch fail closed.
    pub fn result(
        &mut self,
        scope: &Scope,
        parent: &RunId,
        id: &str,
        worker: &str,
        result: ResultRecord,
    ) -> Result<(), Error> {
        let max = self.limits.result_bytes;
        let entry = self.worker_entry(scope, parent, id, worker)?;
        if entry.state != State::Running {
            return Err(Error::State);
        }
        if result.snapshot != entry.task.snapshot
            || !text_ok(&result.summary, max)
            || result.tokens.is_none_or(|n| n > entry.task.tokens)
            || (result.patch.is_some() && entry.task.access != Access::IsolatedWrite)
        {
            entry.state = State::Failed;
            self.propagate();
            return Err(Error::Denied);
        }
        entry.result = Some(result);
        entry.state = State::AwaitingReview;
        Ok(())
    }
    pub fn review(
        &mut self,
        scope: &Scope,
        parent: &RunId,
        id: &str,
        evidence: &EvidenceId,
        accepted: bool,
    ) -> Result<(), Error> {
        self.check(scope, parent)?;
        let entry = self.entries.get_mut(id).ok_or(Error::Missing)?;
        if entry.state != State::AwaitingReview {
            return Err(Error::State);
        }
        if entry
            .result
            .as_ref()
            .is_none_or(|r| r.evidence != *evidence)
        {
            return Err(Error::Stale);
        }
        entry.state = if accepted {
            State::Accepted
        } else {
            State::Rejected
        };
        self.propagate();
        Ok(())
    }
    /// Supervisor inspection before review. No automatic context injection.
    pub fn pending_result(
        &self,
        scope: &Scope,
        parent: &RunId,
        id: &str,
    ) -> Result<&ResultRecord, Error> {
        self.check(scope, parent)?;
        let e = self.entries.get(id).ok_or(Error::Missing)?;
        if e.state != State::AwaitingReview {
            return Err(Error::State);
        }
        e.result.as_ref().ok_or(Error::State)
    }
    pub fn accepted_result(
        &self,
        scope: &Scope,
        parent: &RunId,
        id: &str,
    ) -> Result<&ResultRecord, Error> {
        self.check(scope, parent)?;
        let e = self.entries.get(id).ok_or(Error::Missing)?;
        if e.state != State::Accepted {
            return Err(Error::State);
        }
        e.result.as_ref().ok_or(Error::State)
    }
    /// Review is not patch application. A result accepted here conveys no write grant.
    fn stop_entry(entry: &mut Entry) {
        entry.state = match entry.state {
            State::Queued | State::AwaitingReview => State::Cancelled,
            State::Running => State::CancelRequested,
            other => other,
        };
    }
    pub fn cancel_all(&mut self, scope: &Scope, parent: &RunId) -> Result<(), Error> {
        self.check(scope, parent)?;
        self.stopped = true;
        for e in self.entries.values_mut() {
            Self::stop_entry(e);
        }
        Ok(())
    }
    pub fn cancel(&mut self, scope: &Scope, parent: &RunId, id: &str) -> Result<(), Error> {
        self.check(scope, parent)?;
        let entry = self.entries.get_mut(id).ok_or(Error::Missing)?;
        Self::stop_entry(entry);
        self.propagate();
        Ok(())
    }
    /// A lost worker holds a slot until host reconciliation confirms termination.
    pub fn lost(
        &mut self,
        scope: &Scope,
        parent: &RunId,
        id: &str,
        worker: &str,
    ) -> Result<(), Error> {
        let e = self.worker_entry(scope, parent, id, worker)?;
        if !matches!(e.state, State::Running | State::CancelRequested) {
            return Err(Error::State);
        }
        e.state = State::Unknown;
        self.propagate();
        Ok(())
    }
    pub fn confirm_stop(
        &mut self,
        scope: &Scope,
        parent: &RunId,
        id: &str,
        worker: &str,
        completion: Completion,
    ) -> Result<(), Error> {
        let e = self.worker_entry(scope, parent, id, worker)?;
        if !live(e.state) || (completion == Completion::Cancelled && e.state == State::Running) {
            return Err(Error::State);
        }
        e.state = match completion {
            Completion::Failed => State::Failed,
            Completion::Cancelled => State::Cancelled,
        };
        self.propagate();
        Ok(())
    }
    fn propagate(&mut self) {
        loop {
            let blocked: Vec<_> =
                self.entries
                    .iter()
                    .filter(|(_, e)| {
                        e.state == State::Queued
                            && e.task.dependencies.iter().any(|d| {
                                self.entries.get(d).is_none_or(|p| bad_dependency(p.state))
                            })
                    })
                    .map(|(id, _)| id.clone())
                    .collect();
            if blocked.is_empty() {
                break;
            }
            for id in blocked {
                if let Some(e) = self.entries.get_mut(&id) {
                    e.state = State::Blocked;
                }
            }
        }
    }
}
