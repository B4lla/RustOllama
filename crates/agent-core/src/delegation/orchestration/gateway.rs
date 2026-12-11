//! F15c/d: provider-facing, transport-neutral delegation gateway over one
//! existing Coordinator. Only local child models. No MCP transport, SDK,
//! auth, cloud export, process suspension or physical resource allocation.
//! All Live/Review/Question receipts are supplied by the authenticated host.
use super::{
    Aggregate, ArtifactKind, Candidate, Constraints, Coordinator, Dispatch, Error as CoordError,
    Plan, Release, Report, Reservation, Review as ResultReview,
};
use crate::{
    Revision,
    delegation::{self as d, Access, Completion, Model, Role, State, Task},
    tools::{ToolKind, digest},
};
use ai_domain::{EvidenceId, RunId};
use ai_tool_broker::Scope;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::atomic::{AtomicU64, Ordering},
};
static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(1);

type Hash = [u8; 32];
const MAX_WIRE: usize = 32 * 1024;
const MAX_BATCH: usize = 16;
const MAX_CALLS: usize = 128;
const MAX_WAIT: u64 = 60_000;
const MAX_QUESTIONS: usize = 32;
const MAX_RANGE: u64 = 64 * 1024;
fn valid(h: Hash) -> bool {
    h != [0; 32]
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Coordinator(CoordError),
    Invalid,
    Limit,
    Denied,
    Scope,
    Stale,
    Busy,
    State,
    Conflict,
    Expired,
}
impl From<CoordError> for Error {
    fn from(e: CoordError) -> Self {
        Self::Coordinator(e)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Off,
    Suggest,
    Manual,
    AutoLowRisk,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    Blocking,
    Jobs,
}
/// Trusted registry identity, not provider credentials or a claimed native
/// subagent. Exact scope and parent are inherited from the coordinator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub provider: Hash,
    pub account: Hash,
    pub thread: Hash,
    pub native_session: Hash,
    pub scope: Scope,
    pub parent: RunId,
    pub snapshot: Revision,
    pub policy_revision: Hash,
    pub epoch: Hash,
    pub mode: Mode,
    pub surface: Surface,
    pub expires_ms: u64,
}
#[derive(Debug, Clone)]
pub struct Live {
    pub session: Session,
    pub evidence: EvidenceId,
    pub observed_ms: u64,
    pub valid_until_ms: u64,
    pub authenticated: bool,
    pub official_surface_authorized: bool,
    pub local_context_authorized: bool,
    pub zero_additional_api_cost: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Tool {
    Read,
    Search,
    Replace,
    Test,
}
impl Tool {
    fn kind(self) -> ToolKind {
        match self {
            Self::Read => ToolKind::Read,
            Self::Search => ToolKind::Search,
            Self::Replace => ToolKind::Replace,
            Self::Test => ToolKind::Test,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TaskSpec {
    pub id: String,
    pub agent: String,
    pub goal: String,
    pub acceptance: String,
    pub dependencies: Vec<String>,
    pub tools: Vec<Tool>,
    pub isolated_write: bool,
    pub tokens: u64,
    pub deadline_ms: u64,
    /// Host-approved test profile ID, never a shell or arguments.
    pub test_profile: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Submission {
    pub version: u32,
    pub request_id: String,
    pub snapshot: Revision,
    pub tasks: Vec<TaskSpec>,
}
impl Submission {
    pub fn parse(raw: &str) -> Result<Self, Error> {
        if raw.is_empty() || raw.len() > MAX_WIRE {
            return Err(Error::Limit);
        }
        let s: Self = serde_json::from_str(raw).map_err(|_| Error::Invalid)?;
        s.validate()?;
        Ok(s)
    }
    fn validate(&self) -> Result<(), Error> {
        if self.version != 1
            || !d::id_ok(&self.request_id)
            || !valid(self.snapshot)
            || self.tasks.is_empty()
            || self.tasks.len() > MAX_BATCH
        {
            return Err(Error::Invalid);
        }
        for t in &self.tasks {
            if !d::id_ok(&t.id)
                || !d::id_ok(&t.agent)
                || !d::text_ok(&t.goal, 8192)
                || !d::text_ok(&t.acceptance, 8192)
                || t.dependencies.len() > 128
                || t.dependencies.iter().any(|d| !super::super::id_ok(d))
                || t.tools.len() > 4
                || t.tools.iter().collect::<BTreeSet<_>>().len() != t.tools.len()
                || t.tokens == 0
                || t.deadline_ms == 0
                || t.tools.contains(&Tool::Test) != t.test_profile.is_some()
                || t.test_profile.as_ref().is_some_and(|s| !d::id_ok(s))
            {
                return Err(Error::Invalid);
            }
        }
        let bytes = serde_json::to_vec(self).map_err(|_| Error::Invalid)?;
        if bytes.len() > MAX_WIRE {
            return Err(Error::Limit);
        }
        Ok(())
    }
    pub fn fingerprint(&self) -> Result<Hash, Error> {
        self.validate()?;
        Ok(digest(
            &serde_json::to_vec(self).map_err(|_| Error::Invalid)?,
        ))
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentView {
    pub id: String,
    pub role: Role,
    pub model: String,
    pub isolated_write: bool,
    pub tools: Vec<ToolKind>,
}
#[derive(Debug, Clone)]
pub struct Admission {
    pub session: Session,
    pub instance: u64,
    pub submission: Hash,
    pub evidence: EvidenceId,
    pub expires_ms: u64,
    pub user_confirmed: bool,
    /// Host, not model, classifies the exact task as low-risk and checks
    /// source selection, requirements, redaction and allowed local tools.
    pub low_risk_reviewed: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Handle {
    pub epoch: Hash,
    pub instance: u64,
    pub request: String,
    pub task: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub handle: Handle,
    pub state: State,
    pub waiting_for_user: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wait {
    pub handle: Handle,
    pub deadline_ms: u64,
    pub evidence: EvidenceId,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Await {
    Ready(Status),
    Register(Wait),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub session: Session,
    pub task: Handle,
    pub dispatch: Option<Dispatch>,
    pub intent: Hash,
    pub spec: Hash,
    pub checkpoint: Hash,
    pub evidence: EvidenceId,
    pub expires_ms: u64,
    /// Running workers must attest a verified safe point and supported
    /// in-place pause. They retain their physical lease and token budgets.
    pub safe_point_confirmed: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionView {
    pub id: u64,
    pub intent: Hash,
    pub spec: Hash,
    pub tasks: Vec<Handle>,
    pub expires_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub session: Session,
    pub instance: u64,
    pub question: u64,
    pub spec: Hash,
    pub answer_sha256: Hash,
    pub evidence: EvidenceId,
    pub user_confirmed: bool,
    pub preconditions_confirmed: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resume {
    pub task: Handle,
    pub question: u64,
    pub checkpoint: Hash,
    pub answer_sha256: Hash,
    pub dispatch: Option<Dispatch>,
    pub expires_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumeReceipt {
    pub resume: Resume,
    pub evidence: EvidenceId,
    pub context_materialized: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportReview {
    pub session: Session,
    pub task: Handle,
    pub result_evidence: EvidenceId,
    pub artifact: Hash,
    pub offset: u64,
    pub bytes: u64,
    pub evidence: EvidenceId,
    pub expires_ms: u64,
    pub explicitly_authorized: bool,
    pub redaction_verified: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactRange {
    pub session: Session,
    pub task: Handle,
    pub result_evidence: EvidenceId,
    pub artifact: Hash,
    pub artifact_evidence: EvidenceId,
    pub offset: u64,
    pub bytes: u64,
    pub evidence: EvidenceId,
    pub expires_ms: u64,
}
struct Submitted {
    hash: Hash,
    handles: Vec<Handle>,
}
struct PendingQuestion {
    view: QuestionView,
    requests: Vec<Question>,
}
pub struct Gateway {
    coordinator: Coordinator,
    session: Session,
    instance: u64,
    closed: bool,
    requests: BTreeMap<String, Submitted>,
    handles: BTreeMap<String, Handle>,
    profiles: BTreeSet<String>,
    task_profiles: BTreeMap<String, String>,
    evidence: BTreeSet<String>,
    questions: BTreeMap<u64, PendingQuestion>,
    answered_intents: BTreeSet<Hash>,
    next_question: u64,
    waits: BTreeMap<String, Wait>,
    resume_pending: BTreeMap<String, Resume>,
}
impl Gateway {
    pub fn new(
        coordinator: Coordinator,
        session: Session,
        profiles: BTreeSet<String>,
    ) -> Result<Self, Error> {
        let dag = &coordinator.dag;
        if !dag.entries.is_empty()
            || session.scope != dag.scope
            || session.parent != dag.parent
            || session.epoch != coordinator.epoch
            || session.expires_ms == 0
            || session.expires_ms > dag.limits.deadline_ms
            || ![
                session.provider,
                session.account,
                session.thread,
                session.native_session,
                session.snapshot,
                session.policy_revision,
                session.epoch,
            ]
            .into_iter()
            .all(valid)
            || profiles.len() > 64
            || profiles.iter().any(|p| !d::id_ok(p))
        {
            return Err(Error::Invalid);
        }
        let instance = NEXT_INSTANCE
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| Error::Limit)?;
        Ok(Self {
            coordinator,
            session,
            instance,
            closed: false,
            requests: BTreeMap::new(),
            handles: BTreeMap::new(),
            profiles,
            task_profiles: BTreeMap::new(),
            evidence: BTreeSet::new(),
            questions: BTreeMap::new(),
            answered_intents: BTreeSet::new(),
            next_question: 0,
            waits: BTreeMap::new(),
            resume_pending: BTreeMap::new(),
        })
    }
    pub fn instance(&self) -> u64 {
        self.instance
    }
    /// Host-only pre-launch checkpoint. Persist it before invoking a worker.
    pub fn checkpoint_dispatch(
        &mut self,
        now: u64,
        live: &Live,
        dispatch: &Dispatch,
    ) -> Result<super::recovery::CapturedIntent, Error> {
        self.live(live, now)?;
        if self.waiting(&dispatch.reservation.task) {
            return Err(Error::Busy);
        }
        Ok(self.coordinator.checkpoint_dispatch(
            &self.session.scope,
            &self.session.parent,
            dispatch,
        )?)
    }
    /// Host-only terminal receipt. Does not close the run or create a grant
    /// for the dependent task; that launch must pass the normal gates.
    pub fn capture_terminal_task(
        &mut self,
        now: u64,
        live: &Live,
        handle: &Handle,
    ) -> Result<super::history::CapturedTask, Error> {
        self.live(live, now)?;
        self.handle(handle)?;
        if self.waiting(&handle.task) {
            return Err(Error::Busy);
        }
        Ok(self.coordinator.capture_terminal_task(
            &self.session.scope,
            &self.session.parent,
            &handle.task,
        )?)
    }

    /// Host-only archive; no provider wire request can invoke it.
    pub fn seal_history(
        &mut self,
        now: u64,
        live: &Live,
    ) -> Result<super::history::CapturedRun, Error> {
        self.live(live, now)?;
        if !self.questions.is_empty() || !self.resume_pending.is_empty() {
            return Err(Error::Busy);
        }
        Ok(self
            .coordinator
            .seal_history(&self.session.scope, &self.session.parent)?)
    }

    /// Host-only terminal metadata after revocation/close. This is not a
    /// live provider session, never returns output, and cannot seal a run
    /// while a process release or result review remains outstanding.
    pub fn seal_after_close(&mut self) -> Result<super::history::CapturedRun, Error> {
        if !self.closed {
            return Err(Error::Denied);
        }
        Ok(self
            .coordinator
            .seal_history(&self.session.scope, &self.session.parent)?)
    }

    fn scope(&self) -> &Scope {
        &self.session.scope
    }
    fn check(&self, live: &Live, now: u64) -> Result<(), Error> {
        if self.closed || self.session.mode == Mode::Off {
            return Err(Error::Denied);
        }
        if live.session != self.session {
            return Err(Error::Scope);
        }
        if now >= self.session.expires_ms
            || now < live.observed_ms
            || now >= live.valid_until_ms
            || live.valid_until_ms.saturating_sub(live.observed_ms) > MAX_WAIT
        {
            return Err(Error::Expired);
        }
        if !live.authenticated
            || !live.official_surface_authorized
            || !live.local_context_authorized
            || !live.zero_additional_api_cost
        {
            return Err(Error::Denied);
        }
        Ok(())
    }
    fn fresh(&self, e: &EvidenceId) -> Result<(), Error> {
        if self.evidence.contains(e.as_str()) {
            return Err(Error::Conflict);
        }
        if self.evidence.len() >= 4096 {
            return Err(Error::Limit);
        }
        Ok(())
    }
    fn remember(&mut self, e: EvidenceId) {
        self.evidence.insert(e.as_str().to_owned());
    }
    fn handle(&self, h: &Handle) -> Result<(), Error> {
        if self.handles.get(&h.task) != Some(h) {
            return Err(Error::Scope);
        }
        Ok(())
    }
    fn waiting(&self, id: &str) -> bool {
        self.resume_pending.contains_key(id)
            || self
                .questions
                .values()
                .any(|q| q.requests.iter().any(|r| r.task.task == id))
    }
    pub fn advance(&mut self, now: u64) -> Result<Vec<Dispatch>, Error> {
        self.coordinator.advance(now)?;
        if now >= self.session.expires_ms && !self.closed {
            self.close()?;
        }
        let expired: Vec<_> = self
            .questions
            .iter()
            .filter(|(_, q)| now >= q.view.expires_ms)
            .map(|(i, _)| *i)
            .collect();
        for id in expired {
            if let Some(q) = self.questions.remove(&id) {
                self.answered_intents.insert(q.view.intent);
                for r in q.requests {
                    self.coordinator.cancel(
                        &self.session.scope,
                        &self.session.parent,
                        &r.task.task,
                    )?;
                }
            }
        }
        let expired_resumes: Vec<_> = self
            .resume_pending
            .iter()
            .filter(|(_, r)| now >= r.expires_ms)
            .map(|(id, _)| id.clone())
            .collect();
        for id in expired_resumes {
            self.resume_pending.remove(&id);
            self.coordinator
                .cancel(&self.session.scope, &self.session.parent, &id)?;
        }
        Ok(self
            .coordinator
            .expire(&self.session.scope, &self.session.parent, now)?)
    }
    fn live(&mut self, live: &Live, now: u64) -> Result<(), Error> {
        self.advance(now)?;
        let checked = self.check(live, now);
        if checked.is_err()
            && live.session == self.session
            && !self.closed
            && self.session.mode != Mode::Off
        {
            self.close()?;
        }
        checked
    }
    pub fn list_local_agents(
        &mut self,
        live: &Live,
        now: u64,
        limit: usize,
    ) -> Result<Vec<AgentView>, Error> {
        self.live(live, now)?;
        if !(1..=64).contains(&limit) {
            return Err(Error::Limit);
        }
        Ok(self
            .coordinator
            .dag
            .registry
            .values()
            .filter_map(|a| {
                let Model::Local { model } = &a.model else {
                    return None;
                };
                Some(AgentView {
                    id: a.id.clone(),
                    role: a.role,
                    model: model.clone(),
                    isolated_write: a.access == Access::IsolatedWrite,
                    tools: a.tools.iter().copied().collect(),
                })
            })
            .take(limit)
            .collect())
    }
    pub fn submit(
        &mut self,
        now: u64,
        live: &Live,
        s: Submission,
        a: Admission,
    ) -> Result<Vec<Handle>, Error> {
        self.live(live, now)?;
        let hash = s.fingerprint()?;
        if a.session != self.session
            || a.instance != self.instance
            || s.snapshot != self.session.snapshot
            || a.submission != hash
            || now >= a.expires_ms
            || a.expires_ms > live.valid_until_ms
        {
            return Err(Error::Stale);
        }
        if let Some(old) = self.requests.get(&s.request_id) {
            return if old.hash == hash {
                Ok(old.handles.clone())
            } else {
                Err(Error::Conflict)
            };
        }
        self.fresh(&a.evidence)?;
        if self.requests.len() >= MAX_CALLS {
            return Err(Error::Limit);
        }
        if self.session.surface == Surface::Blocking
            && (s.tasks.len() != 1
                || self.handles.values().any(|h| {
                    self.coordinator
                        .state(self.scope(), &self.session.parent, &h.task)
                        .is_ok_and(|s| !terminal(s) || s == State::Unknown)
                }))
        {
            return Err(Error::Busy);
        }
        let mut tasks = Vec::new();
        let mut profiles = Vec::new();
        for t in &s.tasks {
            let agent = self
                .coordinator
                .dag
                .registry
                .get(&t.agent)
                .ok_or(Error::Denied)?;
            if !matches!(&agent.model, Model::Local { .. })
                || t.deadline_ms > self.session.expires_ms
            {
                return Err(Error::Denied);
            }
            if let Some(profile) = &t.test_profile {
                if agent.role != Role::TestRunner
                    || !self.profiles.contains(profile)
                    || !t.isolated_write
                {
                    return Err(Error::Denied);
                }
                profiles.push((t.id.clone(), profile.clone()));
            }
            tasks.push(Task {
                id: t.id.clone(),
                agent: t.agent.clone(),
                goal: t.goal.clone(),
                acceptance: t.acceptance.clone(),
                snapshot: s.snapshot,
                dependencies: t.dependencies.clone(),
                tools: t.tools.iter().map(|t| t.kind()).collect(),
                access: if t.isolated_write {
                    Access::IsolatedWrite
                } else {
                    Access::ReadOnly
                },
                tokens: t.tokens,
                deadline_ms: t.deadline_ms,
            });
        }
        let auto = self.session.mode == Mode::AutoLowRisk
            && a.low_risk_reviewed
            && tasks.iter().all(|t| {
                t.access == Access::ReadOnly
                    && t.tools
                        .iter()
                        .all(|k| matches!(k, ToolKind::Read | ToolKind::Search))
            });
        if !a.user_confirmed && !auto {
            return Err(Error::Denied);
        }
        let handles: Vec<_> = tasks
            .iter()
            .map(|t| Handle {
                epoch: self.session.epoch,
                instance: self.instance,
                request: s.request_id.clone(),
                task: t.id.clone(),
            })
            .collect();
        self.coordinator
            .submit_batch(&self.session.scope, &self.session.parent, tasks)?;
        for h in &handles {
            self.handles.insert(h.task.clone(), h.clone());
        }
        self.task_profiles.extend(profiles);
        self.requests.insert(
            s.request_id,
            Submitted {
                hash,
                handles: handles.clone(),
            },
        );
        self.remember(a.evidence);
        Ok(handles)
    }
    pub fn status(&mut self, now: u64, live: &Live, h: &Handle) -> Result<Status, Error> {
        self.live(live, now)?;
        self.handle(h)?;
        self.status_inner(h)
    }
    fn status_inner(&self, h: &Handle) -> Result<Status, Error> {
        Ok(Status {
            handle: h.clone(),
            state: self
                .coordinator
                .state(self.scope(), &self.session.parent, &h.task)?,
            waiting_for_user: self.waiting(&h.task),
        })
    }
    pub fn await_task(
        &mut self,
        now: u64,
        live: &Live,
        h: &Handle,
        timeout: u64,
        evidence: EvidenceId,
    ) -> Result<Await, Error> {
        let status = self.status(now, live, h)?;
        if terminal(status.state)
            || status.state == State::AwaitingReview
            || status.waiting_for_user
        {
            return Ok(Await::Ready(status));
        }
        if !(1..=MAX_WAIT).contains(&timeout) {
            return Err(Error::Limit);
        }
        if self.waits.contains_key(&h.task) {
            return Err(Error::Busy);
        }
        self.fresh(&evidence)?;
        let deadline_ms = now
            .checked_add(timeout)
            .ok_or(Error::Limit)?
            .min(self.session.expires_ms);
        let w = Wait {
            handle: h.clone(),
            deadline_ms,
            evidence: evidence.clone(),
        };
        self.waits.insert(h.task.clone(), w.clone());
        self.remember(evidence);
        Ok(Await::Register(w))
    }
    /// Event-loop callback, not a model polling tool. A timeout ends the
    /// waiter, not the underlying task or reservation.
    pub fn wake(&mut self, now: u64, w: &Wait) -> Result<Option<Status>, Error> {
        self.advance(now)?;
        if self.waits.get(&w.handle.task) != Some(w) {
            return Err(Error::Stale);
        }
        let s = self.status_inner(&w.handle)?;
        if now >= w.deadline_ms
            || terminal(s.state)
            || s.state == State::AwaitingReview
            || s.waiting_for_user
        {
            self.waits.remove(&w.handle.task);
            Ok(Some(s))
        } else {
            Ok(None)
        }
    }
    pub fn plan(
        &mut self,
        now: u64,
        live: &Live,
        h: &Handle,
        candidates: &[Candidate],
        rules: Constraints,
    ) -> Result<Plan, Error> {
        self.live(live, now)?;
        self.handle(h)?;
        if self.waiting(&h.task) || rules.policy_revision != self.session.policy_revision {
            return Err(Error::Denied);
        }
        Ok(self.coordinator.plan(
            self.scope(),
            &self.session.parent,
            &h.task,
            candidates,
            rules,
        )?)
    }
    #[expect(
        clippy::too_many_arguments,
        reason = "Keep the live placement input, exact reservation and explicit confirmation visible at the admission boundary."
    )]
    pub fn start(
        &mut self,
        now: u64,
        live: &Live,
        h: &Handle,
        candidates: &[Candidate],
        rules: Constraints,
        r: Reservation,
        confirmed: bool,
    ) -> Result<Dispatch, Error> {
        self.plan(now, live, h, candidates, rules)?;
        Ok(self.coordinator.start(
            &self.session.scope,
            &self.session.parent,
            &h.task,
            candidates,
            rules,
            r,
            confirmed,
        )?)
    }
    pub fn test_profile(&self, h: &Handle) -> Result<Option<&str>, Error> {
        self.handle(h)?;
        Ok(self.task_profiles.get(&h.task).map(String::as_str))
    }
    pub fn revalidate(&mut self, now: u64, live: &Live, dispatch: &Dispatch) -> Result<(), Error> {
        self.live(live, now)?;
        if self.waiting(&dispatch.reservation.task) {
            return Err(Error::Busy);
        }
        Ok(self.coordinator.revalidate(
            &self.session.scope,
            &self.session.parent,
            dispatch,
            self.session.policy_revision,
            now,
        )?)
    }
    pub fn report(
        &mut self,
        now: u64,
        live: &Live,
        release: Release,
        report: Report,
    ) -> Result<(), Error> {
        self.live(live, now)?;
        if self.waiting(&release.reservation.task) {
            return Err(Error::Busy);
        }
        Ok(self
            .coordinator
            .report(&self.session.scope, &self.session.parent, release, report)?)
    }
    pub fn review_result(
        &mut self,
        now: u64,
        live: &Live,
        review: ResultReview,
        confirmed: bool,
    ) -> Result<(), Error> {
        self.live(live, now)?;
        Ok(self
            .coordinator
            .review(&self.session.scope, &self.session.parent, review, confirmed)?)
    }
    pub fn aggregate_local(&self, handles: &[Handle]) -> Result<Aggregate, Error> {
        for h in handles {
            self.handle(h)?;
        }
        let ids: Vec<_> = handles.iter().map(|h| h.task.clone()).collect();
        Ok(self.coordinator.aggregate(
            self.scope(),
            &self.session.parent,
            &ids,
            self.session.snapshot,
        )?)
    }
    /// Only accepted artifact references may be exported, one exact range
    /// after explicit scoped approval. Never return worker text or bytes.
    pub fn export_range(
        &mut self,
        now: u64,
        live: &Live,
        r: ExportReview,
    ) -> Result<ArtifactRange, Error> {
        self.live(live, now)?;
        self.handle(&r.task)?;
        if r.session != self.session
            || !r.explicitly_authorized
            || !r.redaction_verified
            || now >= r.expires_ms
            || r.expires_ms > live.valid_until_ms
        {
            return Err(Error::Denied);
        }
        self.fresh(&r.evidence)?;
        let a = self.aggregate_local(std::slice::from_ref(&r.task))?;
        let reference = a.results.first().ok_or(Error::State)?;
        if reference.result_evidence != r.result_evidence {
            return Err(Error::Stale);
        }
        let mut matches = reference
            .artifacts
            .iter()
            .filter(|a| a.digest == r.artifact);
        let artifact = matches.next().ok_or(Error::Denied)?;
        if matches.next().is_some() {
            return Err(Error::Conflict);
        }
        // Patches and test/source contents require the same review; patch
        // export is deliberately disabled in this initial gateway.
        if artifact.kind == ArtifactKind::Patch
            || !(1..=MAX_RANGE).contains(&r.bytes)
            || r.offset
                .checked_add(r.bytes)
                .is_none_or(|end| end > artifact.bytes)
        {
            return Err(Error::Denied);
        }
        self.remember(r.evidence.clone());
        Ok(ArtifactRange {
            session: r.session,
            task: r.task,
            result_evidence: r.result_evidence,
            artifact: r.artifact,
            artifact_evidence: artifact.evidence.clone(),
            offset: r.offset,
            bytes: r.bytes,
            evidence: r.evidence,
            expires_ms: r.expires_ms,
        })
    }
    /// Consolidate exact same intent/spec for this session and revision.
    /// Queued jobs remain queued; running jobs must have a safe point and
    /// keep the lease. Independent jobs continue. No transparent suspend.
    pub fn ask(&mut self, now: u64, live: &Live, q: Question) -> Result<QuestionView, Error> {
        self.live(live, now)?;
        self.handle(&q.task)?;
        if q.session != self.session
            || ![q.intent, q.spec, q.checkpoint].into_iter().all(valid)
            || now >= q.expires_ms
            || q.expires_ms > self.session.expires_ms
            || self.answered_intents.contains(&q.intent)
            || self.waiting(&q.task.task)
        {
            return Err(Error::Denied);
        }
        self.fresh(&q.evidence)?;
        let state = self
            .coordinator
            .state(self.scope(), &self.session.parent, &q.task.task)?;
        match state {
            State::Queued if q.dispatch.is_none() => {}
            State::Running
                if q.safe_point_confirmed
                    && q.dispatch.as_ref().is_some_and(|d| {
                        d.reservation.task == q.task.task
                            && self.coordinator.dispatches.get(&q.task.task) == Some(d)
                    }) => {}
            _ => return Err(Error::State),
        }
        let task = self
            .coordinator
            .dag
            .admitted_task(self.scope(), &self.session.parent, &q.task.task)
            .map_err(CoordError::from)?;
        if q.expires_ms > task.deadline_ms
            || q.dispatch
                .as_ref()
                .is_some_and(|d| q.expires_ms > d.reservation.deadline_ms)
        {
            return Err(Error::Expired);
        }
        if let Some(id) = self
            .questions
            .iter()
            .find_map(|(id, p)| (p.view.intent == q.intent).then_some(*id))
        {
            let p = self.questions.get_mut(&id).ok_or(Error::State)?;
            if p.view.spec != q.spec || p.requests.len() >= MAX_BATCH {
                return Err(Error::Conflict);
            }
            p.view.expires_ms = p.view.expires_ms.min(q.expires_ms);
            p.view.tasks.push(q.task.clone());
            let e = q.evidence.clone();
            p.requests.push(q);
            let view = p.view.clone();
            self.remember(e);
            return Ok(view);
        }
        if self.next_question >= MAX_QUESTIONS as u64 {
            return Err(Error::Limit);
        }
        self.next_question += 1;
        let view = QuestionView {
            id: self.next_question,
            intent: q.intent,
            spec: q.spec,
            tasks: vec![q.task.clone()],
            expires_ms: q.expires_ms,
        };
        self.remember(q.evidence.clone());
        self.questions.insert(
            view.id,
            PendingQuestion {
                view: view.clone(),
                requests: vec![q],
            },
        );
        Ok(view)
    }
    pub fn answer(&mut self, now: u64, live: &Live, a: Answer) -> Result<Vec<Resume>, Error> {
        self.live(live, now)?;
        if a.session != self.session
            || a.instance != self.instance
            || !a.user_confirmed
            || !a.preconditions_confirmed
            || !valid(a.answer_sha256)
        {
            return Err(Error::Denied);
        }
        self.fresh(&a.evidence)?;
        let q = self.questions.get(&a.question).ok_or(Error::Stale)?;
        if q.view.spec != a.spec || now >= q.view.expires_ms {
            return Err(Error::Stale);
        }
        for r in &q.requests {
            let s = self
                .coordinator
                .state(self.scope(), &self.session.parent, &r.task.task)?;
            if !matches!(
                (s, &r.dispatch),
                (State::Queued, None) | (State::Running, Some(_))
            ) || r
                .dispatch
                .as_ref()
                .is_some_and(|d| self.coordinator.dispatches.get(&r.task.task) != Some(d))
            {
                return Err(Error::Stale);
            }
        }
        let q = self.questions.remove(&a.question).ok_or(Error::State)?;
        self.answered_intents.insert(q.view.intent);
        self.remember(a.evidence);
        let expires_ms = q.view.expires_ms;
        let resumes: Vec<_> = q
            .requests
            .into_iter()
            .map(|r| Resume {
                task: r.task,
                question: a.question,
                checkpoint: r.checkpoint,
                answer_sha256: a.answer_sha256,
                dispatch: r.dispatch,
                expires_ms,
            })
            .collect();
        for r in &resumes {
            self.resume_pending.insert(r.task.task.clone(), r.clone());
        }
        Ok(resumes)
    }
    /// A valid answer is not yet a resumed task. Require a second exact
    /// host receipt that the context/checkpoint includes this answer.
    pub fn confirm_resume(&mut self, now: u64, live: &Live, r: ResumeReceipt) -> Result<(), Error> {
        self.live(live, now)?;
        self.handle(&r.resume.task)?;
        let id = &r.resume.task.task;
        if self.resume_pending.get(id) != Some(&r.resume) {
            return Err(Error::Stale);
        }
        if !r.context_materialized {
            return Err(Error::Denied);
        }
        self.fresh(&r.evidence)?;
        let state = self
            .coordinator
            .state(self.scope(), &self.session.parent, id)?;
        if now >= r.resume.expires_ms
            || !matches!(
                (state, &r.resume.dispatch),
                (State::Queued, None) | (State::Running, Some(_))
            )
            || r.resume
                .dispatch
                .as_ref()
                .is_some_and(|d| self.coordinator.dispatches.get(id) != Some(d))
        {
            return Err(Error::Stale);
        }
        self.resume_pending.remove(id);
        self.remember(r.evidence);
        Ok(())
    }
    pub fn cancel(
        &mut self,
        now: u64,
        live: &Live,
        h: &Handle,
        confirmed: bool,
    ) -> Result<Option<Dispatch>, Error> {
        self.live(live, now)?;
        self.handle(h)?;
        if !confirmed {
            return Err(Error::Denied);
        }
        self.remove_waiting(h);
        Ok(self
            .coordinator
            .cancel(&self.session.scope, &self.session.parent, &h.task)?)
    }
    fn remove_waiting(&mut self, h: &Handle) {
        self.resume_pending.remove(&h.task);
        // A cancelled or lost member must not poison independent members.
        let empty: Vec<_> = self
            .questions
            .iter_mut()
            .filter_map(|(id, q)| {
                q.requests.retain(|r| &r.task != h);
                q.view.tasks.retain(|t| t != h);
                q.requests.is_empty().then_some(*id)
            })
            .collect();
        for id in empty {
            if let Some(q) = self.questions.remove(&id) {
                self.answered_intents.insert(q.view.intent);
            }
        }
    }
    /// Host-side notification after authenticated worker loss. Holds the
    /// existing reservation; no late result or automatic retry.
    pub fn lost(&mut self, now: u64, dispatch: &Dispatch) -> Result<(), Error> {
        self.advance(now)?;
        let h = self
            .handles
            .get(&dispatch.reservation.task)
            .ok_or(Error::Stale)?
            .clone();
        self.coordinator
            .lost(&self.session.scope, &self.session.parent, dispatch)?;
        self.remove_waiting(&h);
        Ok(())
    }
    /// Host-side cleanup remains available after session revocation.
    pub fn confirm_stop(&mut self, release: Release, completion: Completion) -> Result<(), Error> {
        Ok(self.coordinator.confirm_stop(
            &self.session.scope,
            &self.session.parent,
            release,
            completion,
        )?)
    }
    /// Host-only: abandon a result after the exact direct child has been
    /// reaped (e.g. expired authorization or operator cancellation). Never
    /// accepts a wire command or releases a different task's reservation.
    pub fn abandon_reaped(&mut self, release: Release) -> Result<(), Error> {
        self.coordinator.released(&release)?;
        let h = self
            .handles
            .get(&release.reservation.task)
            .ok_or(Error::Stale)?
            .clone();
        self.coordinator
            .cancel(&self.session.scope, &self.session.parent, &h.task)?;
        self.remove_waiting(&h);
        self.confirm_stop(release, Completion::Cancelled)
    }

    /// Settle and capture just the exact task whose worker the
    /// trusted host reaped. This works even after a grant has expired or
    /// the gateway closed; it cannot read, accept, export or retry output.
    pub fn settle_reaped_without_result(
        &mut self,
        release: Release,
        completion: Completion,
    ) -> Result<super::history::CapturedTask, Error> {
        let task = self
            .coordinator
            .released(&release)?
            .reservation
            .task
            .clone();
        match completion {
            Completion::Cancelled => self.abandon_reaped(release)?,
            Completion::Failed => self.confirm_stop(release, completion)?,
        }
        Ok(self.coordinator.capture_terminal_task(
            &self.session.scope,
            &self.session.parent,
            &task,
        )?)
    }

    pub fn close(&mut self) -> Result<Vec<Dispatch>, Error> {
        self.closed = true;
        self.questions.clear();
        self.waits.clear();
        self.resume_pending.clear();
        Ok(self
            .coordinator
            .cancel_all(&self.session.scope, &self.session.parent)?)
    }
}
fn terminal(s: State) -> bool {
    matches!(
        s,
        State::Accepted
            | State::Rejected
            | State::Failed
            | State::Blocked
            | State::Cancelled
            | State::Unknown
    )
}
