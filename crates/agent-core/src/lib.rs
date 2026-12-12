//! F06 laboratory: deterministic control plane only. No model, filesystem,
//! process, network, or persistence adapter. All host inputs are trusted except
//! model proposals and text. Never expose this as an authorization boundary.
pub mod artifacts;
pub mod chat_transport;
pub mod delegation;
#[cfg(all(unix, feature = "agent-distributed-lab"))]
pub mod distributed_scheduler;
pub mod driver;
pub mod final_report;
#[cfg(feature = "agent-history-lab")]
pub mod history_projection;
pub mod journal;
#[cfg(feature = "agent-manual-tools-lab")]
pub mod manual_tools;
pub mod memory;
pub mod profiles;
pub mod prompt;
pub mod questions;
#[cfg(feature = "agent-resident-lab")]
pub mod resident;
pub mod resilience;
pub mod response_blocks;
pub mod scheduler;
#[cfg(feature = "scheduler-lab-operator")]
pub mod scheduler_host;
pub mod session;
pub mod skills;
mod tool_lifecycle;
pub mod tools;

use ai_domain::{EvidenceId, RunId, RunState};
use ai_tool_broker::{Approval, Decision, Policy, Request, Scope};
use std::collections::{BTreeMap, BTreeSet};
use tools::{ToolCall, ToolError, ToolKind, digest};

pub type Revision = [u8; 32];

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub model_steps: u32,
    pub tool_calls: u32,
    pub total_tokens: u64,
    pub deadline_ms: u64,
    pub repeats: u32,
}
impl Limits {
    fn valid(self) -> bool {
        (1..=1024).contains(&self.model_steps)
            && (1..=1024).contains(&self.tool_calls)
            && (1..=1_000_000_000).contains(&self.total_tokens)
            && (1..=86_400_000).contains(&self.deadline_ms)
            && (1..=32).contains(&self.repeats)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    Deadline,
    ModelBudget,
    ToolBudget,
    TokenBudget,
    UsageUnknown,
    UsageMismatch,
    InvalidTool(ToolError),
    Loop,
    Denied,
    ToolFailed,
    InvalidEvidence,
    StaleRevision,
    VerificationRequired,
    InvalidText,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Configuration,
    State,
    Stale,
    Clock,
    Terminal(Failure),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Event {
    pub sequence: u64,
    pub elapsed_ms: u64,
    pub state: RunState,
    pub failure: Option<Failure>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Turn {
    pub id: u32,
    pub prompt_tokens: u64,
    pub max_output: u64,
}
#[derive(Debug, Clone, Copy)]
pub struct Usage {
    pub prompt_tokens: u64,
    pub output_tokens: u64,
}
pub enum Proposal<'a> {
    Tool(&'a str),
    Final(&'a str),
    ReviewedFinal {
        text: &'a str,
        review: &'a resilience::FinalReview,
    },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Success,
    Failed,
    Ambiguous,
}
/// Host supplies these from a trusted verifier, never from the model's JSON.
#[derive(Debug)]
pub struct Observation {
    pub outcome: Outcome,
    pub revision: Revision,
    pub evidence: Option<EvidenceId>,
}
#[derive(Debug, Clone)]
pub struct Record {
    pub call_id: u32,
    pub kind: ToolKind,
    pub revision: Revision,
    pub evidence: EvidenceId,
}
struct Pending {
    id: u32,
    call: ToolCall,
    request: Request,
}
/// Non-cloneable correlation ticket for laboratory observations, NOT an OS grant.
pub struct Ticket {
    run: RunId,
    id: u32,
    revision: Revision,
}
impl Ticket {
    pub fn id(&self) -> u32 {
        self.id
    }
}

pub struct Harness {
    run: RunId,
    scope: Scope,
    limits: Limits,
    enabled: BTreeSet<ToolKind>,
    test_profiles: BTreeSet<String>,
    state: RunState,
    elapsed: u64,
    steps: u32,
    calls: u32,
    tokens: u64,
    usage_known: bool,
    turn: Option<Turn>,
    pending: Option<Pending>,
    revision: Revision,
    repetitions: BTreeMap<(Revision, [u8; 32]), u32>,
    events: Vec<Event>,
    records: Vec<Record>,
    tool_lifecycle: Vec<tool_lifecycle::ToolView>,
    needs_tests: bool,
    tested_revision: Option<Revision>,
    reconcile: bool,
    final_text: Option<String>,
    review: Option<resilience::ReviewState>,
    profiles: Option<profiles::ProfileCatalog>,
    questions: questions::Gate,
    delivery_in_progress: bool,
}
impl Harness {
    pub fn new(
        run: RunId,
        scope: Scope,
        revision: Revision,
        limits: Limits,
        enabled: BTreeSet<ToolKind>,
        test_profiles: BTreeSet<String>,
        require_tests: bool,
    ) -> Result<Self, Error> {
        if !limits.valid()
            || test_profiles.len() > 128
            || test_profiles.iter().any(|p| {
                p.is_empty()
                    || p.len() > 128
                    || !p
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            })
        {
            return Err(Error::Configuration);
        }
        Ok(Self {
            run,
            scope,
            limits,
            enabled,
            test_profiles,
            state: RunState::Queued,
            elapsed: 0,
            steps: 0,
            calls: 0,
            tokens: 0,
            usage_known: true,
            turn: None,
            pending: None,
            revision,
            repetitions: BTreeMap::new(),
            events: vec![Event {
                sequence: 1,
                elapsed_ms: 0,
                state: RunState::Queued,
                failure: None,
            }],
            records: Vec::new(),
            tool_lifecycle: Vec::new(),
            needs_tests: require_tests,
            tested_revision: None,
            reconcile: false,
            final_text: None,
            review: None,
            profiles: None,
            questions: questions::Gate::default(),
            delivery_in_progress: false,
        })
    }
    pub fn state(&self) -> RunState {
        self.state
    }
    /// Install once before prepare. Entries must be built from trusted,
    /// canonical host configuration, never supplied by a model.
    pub fn install_profiles(&mut self, catalog: profiles::ProfileCatalog) -> Result<(), Error> {
        if self.state != RunState::Queued
            || self.profiles.is_some()
            || catalog
                .iter()
                .any(|entry| !self.enabled.contains(&entry.kind))
        {
            return Err(Error::Configuration);
        }
        self.profiles = Some(catalog);
        Ok(())
    }
    pub fn pending_profile(&self) -> Option<&profiles::Profile> {
        let call = &self.pending.as_ref()?.call;
        self.profiles
            .as_ref()?
            .resolve(call.kind(), call.external_profile()?)
    }
    pub fn events(&self) -> &[Event] {
        &self.events
    }
    pub fn records(&self) -> &[Record] {
        &self.records
    }
    pub fn confirmed_tokens(&self) -> u64 {
        self.tokens
    }
    pub fn usage_known(&self) -> bool {
        self.usage_known
    }
    pub fn needs_reconciliation(&self) -> bool {
        self.reconcile
    }
    pub fn delivery_in_progress(&self) -> bool {
        self.delivery_in_progress
    }
    pub fn final_text(&self) -> Option<&str> {
        self.final_text.as_deref()
    }
    pub fn pending(&self) -> Option<(&ToolCall, &Request)> {
        self.pending.as_ref().map(|p| (&p.call, &p.request))
    }
    fn terminal(&self) -> bool {
        matches!(
            self.state,
            RunState::Completed | RunState::Failed | RunState::Cancelled | RunState::Interrupted
        )
    }
    fn transition(&mut self, state: RunState, failure: Option<Failure>) {
        self.state = state;
        self.project_tool_transition(state);
        self.events.push(Event {
            sequence: self.events.len() as u64 + 1,
            elapsed_ms: self.elapsed,
            state,
            failure,
        });
    }
    fn stop(&mut self, failure: Failure) -> Error {
        if self.state == RunState::RunningTool {
            self.reconcile = true;
            self.remember_unresolved();
        }
        if self.delivery_in_progress {
            self.reconcile = true;
            self.delivery_in_progress = false;
        }
        if self.turn.take().is_some() {
            self.usage_known = false;
        }
        self.finish_tool(tool_lifecycle::ToolStatus::Failed, Some(failure), None);
        self.pending = None;
        self.questions.abandon(questions::Status::Failed);
        self.transition(RunState::Failed, Some(failure));
        Error::Terminal(failure)
    }
    fn clock(&mut self, elapsed_ms: u64) -> Result<(), Error> {
        if self.terminal() {
            return Err(Error::State);
        }
        if elapsed_ms < self.elapsed {
            return Err(Error::Clock);
        }
        self.elapsed = elapsed_ms;
        if self.questions.expire(elapsed_ms) {
            return Err(self.stop(Failure::Deadline));
        }
        if elapsed_ms >= self.limits.deadline_ms {
            return Err(self.stop(Failure::Deadline));
        }
        Ok(())
    }
    pub fn tick(&mut self, elapsed_ms: u64) -> Result<(), Error> {
        self.clock(elapsed_ms)
    }
    pub fn prepare(&mut self, elapsed_ms: u64) -> Result<(), Error> {
        self.clock(elapsed_ms)?;
        if self.state != RunState::Queued {
            return Err(Error::State);
        }
        self.transition(RunState::Preparing, None);
        self.transition(RunState::Model, None);
        Ok(())
    }
    /// Trusted tokenizer/adapter must enforce these exact budgets before inference.
    pub fn begin_model(
        &mut self,
        elapsed_ms: u64,
        prompt_tokens: u64,
        max_output: u64,
    ) -> Result<Turn, Error> {
        self.clock(elapsed_ms)?;
        if self.state != RunState::Model
            || self.turn.is_some()
            || self.questions.blocked()
            || self.delivery_in_progress
        {
            return Err(Error::State);
        }
        if self.steps >= self.limits.model_steps {
            return Err(self.stop(Failure::ModelBudget));
        }
        if prompt_tokens == 0
            || max_output == 0
            || prompt_tokens
                .checked_add(max_output)
                .is_none_or(|n| n > self.limits.total_tokens - self.tokens)
        {
            return Err(self.stop(Failure::TokenBudget));
        }
        self.steps += 1;
        let turn = Turn {
            id: self.steps,
            prompt_tokens,
            max_output,
        };
        self.turn = Some(turn);
        Ok(turn)
    }
    pub fn submit_model(
        &mut self,
        elapsed_ms: u64,
        turn_id: u32,
        usage: Option<Usage>,
        proposal: Proposal<'_>,
    ) -> Result<(), Error> {
        self.clock(elapsed_ms)?;
        if self.state != RunState::Model {
            return Err(Error::State);
        }
        let turn = self.turn.ok_or(Error::State)?;
        if turn.id != turn_id {
            return Err(Error::Stale);
        }
        let Some(usage) = usage else {
            return Err(self.stop(Failure::UsageUnknown));
        };
        if usage.prompt_tokens != turn.prompt_tokens || usage.output_tokens > turn.max_output {
            return Err(self.stop(Failure::UsageMismatch));
        }
        self.turn = None;
        self.tokens += usage.prompt_tokens + usage.output_tokens;
        match proposal {
            Proposal::Final(text) => {
                if self.review.is_some() {
                    return Err(self.stop(Failure::VerificationRequired));
                }
                self.finish_final(text)
            }
            Proposal::ReviewedFinal { text, review } => {
                if text.len() > tools::MAX_WIRE_BYTES || !self.check_final_review(text, review) {
                    return Err(self.stop(Failure::VerificationRequired));
                }
                self.finish_final(text)?;
                self.store_final_review(review.clone());
                Ok(())
            }
            Proposal::Tool(raw) => {
                if self.calls >= self.limits.tool_calls {
                    return Err(self.stop(Failure::ToolBudget));
                }
                let call = match ToolCall::parse(raw) {
                    Ok(c) => c,
                    Err(e) => return Err(self.stop(Failure::InvalidTool(e))),
                };
                if !self.enabled.contains(&call.kind())
                    || matches!(&call, ToolCall::Test(a) if !self.test_profiles.contains(&a.profile))
                {
                    return Err(self.stop(Failure::InvalidTool(ToolError::Disabled)));
                }
                if call.kind().requires_review() && self.review.is_none() {
                    return Err(self.stop(Failure::InvalidTool(ToolError::Disabled)));
                }
                let profile_fingerprint = if let Some(name) = call.external_profile() {
                    let Some(profile) = self
                        .profiles
                        .as_ref()
                        .and_then(|c| c.resolve(call.kind(), name))
                    else {
                        return Err(self.stop(Failure::InvalidTool(ToolError::Disabled)));
                    };
                    Some(profile.fingerprint)
                } else {
                    None
                };
                let hash = match call.fingerprint() {
                    Ok(h) => h,
                    Err(e) => return Err(self.stop(Failure::InvalidTool(e))),
                };
                let key = (self.revision, hash);
                let count = self.repetitions.get(&key).copied().unwrap_or(0);
                if count >= self.limits.repeats {
                    return Err(self.stop(Failure::Loop));
                }
                self.repetitions.insert(key, count + 1);
                self.calls += 1;
                // Bind approval to run, call index, revision and canonical arguments.
                let mut bytes = Vec::new();
                bytes.extend_from_slice(b"agent-lab-v1\0");
                bytes.extend_from_slice(self.run.as_str().as_bytes());
                bytes.push(0);
                bytes.extend_from_slice(&self.calls.to_be_bytes());
                bytes.extend_from_slice(&self.revision);
                bytes.extend_from_slice(&hash);
                // The profile definition is immutable for this run. The trusted
                // executor must revalidate its effective config before effects.
                if let Some(profile) = profile_fingerprint {
                    bytes.extend_from_slice(b"profile-v1");
                    bytes.extend_from_slice(&profile);
                }
                let request = Request {
                    scope: self.scope.clone(),
                    action: call.action(),
                    fingerprint: digest(&bytes),
                };
                self.pending = Some(Pending {
                    id: self.calls,
                    call,
                    request,
                });
                self.transition(RunState::ToolRequest, None);
                Ok(())
            }
        }
    }
    fn finish_final(&mut self, text: &str) -> Result<(), Error> {
        if text.trim().is_empty() || text.len() > tools::MAX_WIRE_BYTES || text.contains('\0') {
            return Err(self.stop(Failure::InvalidText));
        }
        if self.needs_tests && self.tested_revision != Some(self.revision) {
            return Err(self.stop(Failure::VerificationRequired));
        }
        // Completion is protocol completion, not semantic proof of claims.
        self.final_text = Some(text.to_owned());
        self.transition(RunState::Completed, None);
        Ok(())
    }
    /// Policy evaluation does not execute a tool or create an approval.
    pub fn evaluate(&mut self, elapsed_ms: u64, policy: &Policy) -> Result<Decision, Error> {
        self.clock(elapsed_ms)?;
        if self.state != RunState::ToolRequest {
            return Err(Error::State);
        }
        let decision = policy.decide(&self.pending.as_ref().ok_or(Error::State)?.request);
        match decision {
            Decision::Deny => Err(self.stop(Failure::Denied)),
            Decision::Ask => {
                self.transition(RunState::Approval, None);
                Ok(decision)
            }
            Decision::Allow => Ok(decision),
        }
    }
    /// Only a trusted local test driver may call this. No executor is connected.
    /// now_ms is the broker's trusted approval clock, not the monotonic run clock.
    pub fn authorize(
        &mut self,
        elapsed_ms: u64,
        now_ms: u64,
        policy: &Policy,
        approval: Option<Approval>,
    ) -> Result<Ticket, Error> {
        self.clock(elapsed_ms)?;
        if !matches!(self.state, RunState::ToolRequest | RunState::Approval) {
            return Err(Error::State);
        }
        let p = self.pending.as_ref().ok_or(Error::State)?;
        let authorized = match policy.authorize(&p.request, approval, now_ms) {
            Ok(a) => a,
            Err(_) => return Err(self.stop(Failure::Denied)),
        };
        if !authorized.matches(&p.request, now_ms) {
            return Err(self.stop(Failure::Denied));
        }
        let ticket = Ticket {
            run: self.run.clone(),
            id: p.id,
            revision: self.revision,
        };
        self.transition(RunState::RunningTool, None);
        Ok(ticket)
    }
    pub fn observe(
        &mut self,
        elapsed_ms: u64,
        ticket: Ticket,
        result: Observation,
    ) -> Result<(), Error> {
        if self.review.is_some() {
            return Err(Error::State);
        }
        self.observe_inner(elapsed_ms, ticket, result)
    }
    fn observe_inner(
        &mut self,
        elapsed_ms: u64,
        ticket: Ticket,
        result: Observation,
    ) -> Result<(), Error> {
        self.clock(elapsed_ms)?;
        if self.state != RunState::RunningTool {
            return Err(Error::State);
        }
        let p = self.pending.as_ref().ok_or(Error::State)?;
        if ticket.run != self.run || ticket.id != p.id || ticket.revision != self.revision {
            return Err(Error::Stale);
        }
        let kind = p.call.kind();
        if result.outcome != Outcome::Success {
            return Err(self.stop(Failure::ToolFailed));
        }
        let Some(evidence) = result.evidence else {
            return Err(self.stop(Failure::InvalidEvidence));
        };
        if !kind.invalidates_tests() && result.revision != self.revision {
            return Err(self.stop(Failure::StaleRevision));
        }
        if kind.invalidates_tests() {
            self.needs_tests = true;
            self.tested_revision = None;
            self.revision = result.revision;
        }
        if kind == ToolKind::Test {
            self.tested_revision = Some(self.revision);
        }
        self.finish_tool(
            tool_lifecycle::ToolStatus::ObservedSuccess,
            None,
            Some(evidence.clone()),
        );
        self.records.push(Record {
            call_id: ticket.id,
            kind,
            revision: self.revision,
            evidence,
        });
        self.pending = None;
        self.transition(RunState::Model, None);
        Ok(())
    }
    pub fn cancel(&mut self, elapsed_ms: u64) -> Result<(), Error> {
        if self.terminal() {
            return Err(Error::State);
        }
        if elapsed_ms < self.elapsed {
            return Err(Error::Clock);
        }
        self.elapsed = elapsed_ms;
        if self.state == RunState::RunningTool {
            self.reconcile = true;
            self.remember_unresolved();
        }
        if self.delivery_in_progress {
            self.reconcile = true;
            self.delivery_in_progress = false;
        }
        if self.turn.take().is_some() {
            self.usage_known = false;
        }
        self.finish_tool(tool_lifecycle::ToolStatus::Cancelled, None, None);
        self.pending = None;
        self.questions.set_now(elapsed_ms);
        self.questions.abandon(questions::Status::Cancelled);
        self.transition(RunState::Cancelled, None);
        Ok(())
    }
}
