//! Host-driven agent coordinator, integrating the reviewed session and journal.
//! Transport and OS effects remain behind trusted adapters and explicit gates.
//! The existing llama-probe JSONL protocol is chat-only; native structured
//! tool events are a separate contract and cannot be inferred from text.
use crate::journal::{JournalError, JournalSink, JournaledSession};
use crate::resilience::{CallBinding, FinalReview, Next};
use crate::session::{Dispatch, OutputKind, ToolFeedback, ToolOutput};
use crate::tools::{MAX_WIRE_BYTES, ToolKind, digest};
use crate::{Failure, Harness, Revision, Turn, Usage};
use ai_domain::{EvidenceId, RunId, RunState};
use ai_tool_broker::{Approval, Decision, Policy, Request};
use serde::Deserialize;
use std::collections::BTreeSet;

pub(crate) const MAX_CHAT_LINE: usize = 6 * MAX_WIRE_BYTES + 1024;

#[derive(Debug)]
pub enum DriverError {
    Journal(JournalError),
    InvalidConfiguration,
    Prompt(crate::prompt::PromptError),
    Artifact(crate::artifacts::ArtifactError),
    StaleModel,
    StalePrompt,
    StaleTool,
    GateClosed,
    UnsupportedMode,
    State,
}
impl From<JournalError> for DriverError {
    fn from(value: JournalError) -> Self {
        Self::Journal(value)
    }
}
type Result<T> = std::result::Result<T, DriverError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    ChatOnly,
    Structured,
}

/// Exact immutable model/runtime/tokenizer/template identity for the run.
/// All four digests come from a trusted host; not model-provided claims.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelPin {
    pub runtime: [u8; 32],
    pub model: [u8; 32],
    pub tokenizer: [u8; 32],
    pub template: [u8; 32],
    pub mode: Mode,
}
impl ModelPin {
    fn valid(&self) -> bool {
        [self.runtime, self.model, self.tokenizer, self.template]
            .iter()
            .all(|v| *v != [0; 32])
    }
}

/// Prepared by the host after assembling the exact prompt and any previous
/// tool feedback. Token counts are supplied by the pinned tokenizer, not
/// inferred from bytes. The executor must verify the pin and effective prompt.
pub struct PreparedPrompt {
    pub model: ModelPin,
    pub revision: Revision,
    pub feedback: Option<EvidenceId>,
    pub text: String,
    pub prompt_tokens: u64,
    pub max_output: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelBinding {
    pub run: RunId,
    pub turn: u32,
    pub model: ModelPin,
    pub prompt_hash: [u8; 32],
}
/// Never Debug-log the prompt or feed it to a different runtime/account.
pub struct ModelRequest {
    pub binding: ModelBinding,
    pub turn: Turn,
    pub text: String,
    pub deadline_ms: u64,
}

/// Borrowed, unverified display text for the current model turn. Do not
/// persist as a completed response, interpret it as a tool, or render as
/// trusted HTML. Sequence counts accepted text chunks, starting at one.
/// The host must authorize the recipient independently.
pub struct StreamPreview<'a> {
    pub binding: &'a ModelBinding,
    pub next_sequence: u32,
    pub text: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    PrepareModel,
    Generating,
    ReviewFinal,
    ToolPolicy,
    Approval,
    RunningTool,
    Paused,
    Backoff { until_ms: u64 },
    Terminal(RunState),
    StorageFailed,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopTarget {
    Model(ModelBinding),
    Tool(CallBinding),
}

/// Live executor attestation supplied by trusted host, not a user or model.
/// This is NOT a sandbox implementation, permission token, or proof of effect.
pub struct LiveTool {
    pub binding: CallBinding,
    pub revision: Revision,
    pub profile_fingerprint: Option<[u8; 32]>,
    pub isolation_ready: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndReason {
    Final,
    Tool,
    Length,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum ChatEvent {
    Text { content: String },
    Finish { reason: String },
    Usage { usage: ChatUsage },
    Done,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChatUsage {
    prompt_tokens: Option<u64>,
    completion_tokens: Option<u64>,
    total_tokens: Option<u64>,
}
impl ChatUsage {
    fn confirmed(self) -> Option<Usage> {
        let prompt_tokens = self.prompt_tokens?;
        let output_tokens = self.completion_tokens?;
        let total = prompt_tokens.checked_add(output_tokens)?;
        if self.total_tokens.is_some_and(|t| t != total) {
            return None;
        }
        Some(Usage {
            prompt_tokens,
            output_tokens,
        })
    }
}
#[derive(Default)]
struct ChatProgress {
    finish: Option<EndReason>,
    usage: Option<Usage>,
    done: bool,
}
struct ActiveModel {
    binding: ModelBinding,
    turn: Turn,
    kind: Option<OutputKind>,
    next_sequence: u32,
    chat: ChatProgress,
    review_usage: Option<Usage>,
    exposed: Option<BTreeSet<ToolKind>>,
}

pub struct Driver<S: JournalSink> {
    journal: JournaledSession<S>,
    pin: ModelPin,
    /// Explicitly opened tool gates. Empty is default-deny. Live checks below
    /// are still mandatory; this cannot grant a capability or authorize I/O.
    tools: BTreeSet<ToolKind>,
    active: Option<ActiveModel>,
}
impl<S: JournalSink> Driver<S> {
    pub fn new(
        journal: JournaledSession<S>,
        pin: ModelPin,
        tools: BTreeSet<ToolKind>,
    ) -> Result<Self> {
        let h = journal.harness();
        if !pin.valid()
            || h.state() != RunState::Model
            || h.turn.is_some()
            || h.steps != 0
            || h.calls != 0
            || journal.poisoned()
            || tools.iter().any(|t| !h.enabled.contains(t))
            || (pin.mode == Mode::ChatOnly && !tools.is_empty())
        {
            return Err(DriverError::InvalidConfiguration);
        }
        Ok(Self {
            journal,
            pin,
            tools,
            active: None,
        })
    }

    pub fn harness(&self) -> &Harness {
        self.journal.harness()
    }
    pub fn feedback(&self) -> Option<&ToolFeedback> {
        if self.journal.poisoned() {
            return None;
        }
        self.journal.feedback()
    }
    /// Uncommitted text, only while generating. Structured tool arguments,
    /// cancelled/failed turns and final-review state are never exposed here.
    pub fn stream_preview(&self) -> Option<StreamPreview<'_>> {
        if self.phase() != Phase::Generating {
            return None;
        }
        let active = self.active.as_ref()?;
        if active.kind != Some(OutputKind::Final) {
            return None;
        }
        Some(StreamPreview {
            binding: &active.binding,
            next_sequence: active.next_sequence,
            text: self.journal.final_candidate()?,
        })
    }

    /// Only expose an accepted final response through this product-facing
    /// accessor after the final journal append has been acknowledged.
    pub fn completed_text(&self) -> Option<&str> {
        if self.phase() != Phase::Terminal(RunState::Completed) {
            return None;
        }
        self.harness().final_text()
    }
    /// Metadata-only result, exposed after durable final review.
    pub fn final_report(&self) -> Result<crate::final_report::Report> {
        self.journal.final_report().map_err(DriverError::Journal)
    }

    pub fn model_pin(&self) -> &ModelPin {
        &self.pin
    }
    pub fn revision(&self) -> Revision {
        self.harness().revision
    }
    pub fn remaining_tokens(&self) -> u64 {
        self.harness().limits.total_tokens - self.harness().tokens
    }

    /// Build a local prompt from the current revision, available profiles and
    /// exact pending feedback. The host tokenizer sees the final serialized
    /// document; it must apply the actual runtime's template/tokenization.
    /// No state or feedback is consumed when assembly/counting fails.
    pub fn begin_context(
        &mut self,
        now: u64,
        input: crate::prompt::ContextInput,
        tokenizer: &mut impl crate::prompt::Tokenizer,
    ) -> Result<crate::prompt::ContextRequest> {
        self.tick(now)?;
        if self.phase() != Phase::PrepareModel {
            return Err(DriverError::State);
        }
        let assembled = crate::prompt::assemble(
            self.harness(),
            &self.pin,
            &self.tools,
            self.feedback(),
            self.remaining_tokens(),
            input,
            tokenizer,
        )
        .map_err(DriverError::Prompt)?;
        let exposed = assembled.catalog.kinds();
        let request = self.begin(now, assembled.prompt)?;
        self.active.as_mut().ok_or(DriverError::State)?.exposed = Some(exposed);
        Ok(crate::prompt::ContextRequest {
            request,
            catalog: assembled.catalog,
            omitted: assembled.omitted,
            feedback_delivery: assembled.feedback_delivery,
        })
    }

    pub fn phase(&self) -> Phase {
        if self.journal.poisoned() {
            return Phase::StorageFailed;
        }
        let h = self.harness();
        match h.state() {
            RunState::Completed
            | RunState::Failed
            | RunState::Cancelled
            | RunState::Interrupted => Phase::Terminal(h.state()),
            RunState::ToolRequest => Phase::ToolPolicy,
            RunState::Approval => Phase::Approval,
            RunState::RunningTool => Phase::RunningTool,
            RunState::Model => {
                if self.journal.is_paused() {
                    return Phase::Paused;
                }
                if let Some(active) = &self.active {
                    if active.review_usage.is_some() {
                        Phase::ReviewFinal
                    } else {
                        Phase::Generating
                    }
                } else if let Some(until_ms) = self.journal.retry_at_ms().filter(|t| *t > h.elapsed)
                {
                    Phase::Backoff { until_ms }
                } else {
                    Phase::PrepareModel
                }
            }
            _ => Phase::StorageFailed,
        }
    }

    /// Caller should capture this before cancel/tick or any operation that may
    /// terminate the run, then signal its actual process supervisor as needed.
    /// No physical process termination is implied by logical state.
    pub fn stop_target(&self) -> Option<StopTarget> {
        if let Some(active) = &self.active {
            if active.review_usage.is_none() {
                return Some(StopTarget::Model(active.binding.clone()));
            }
        }
        if self.harness().state() == RunState::RunningTool {
            return self.harness().call_binding().map(StopTarget::Tool);
        }
        None
    }

    fn settle<T>(&mut self, result: std::result::Result<T, JournalError>) -> Result<T> {
        if self.journal.poisoned() || self.harness().terminal() {
            self.active = None;
        }
        result.map_err(Into::into)
    }
    pub fn tick(&mut self, now: u64) -> Result<()> {
        let r = self.journal.tick(now);
        self.settle(r)
    }
    fn abort<T>(&mut self, now: u64, failure: Failure) -> Result<T> {
        let r = self.journal.abort(now, failure);
        self.settle(r)?;
        Err(DriverError::State)
    }
    pub fn begin(&mut self, now: u64, prompt: PreparedPrompt) -> Result<ModelRequest> {
        self.tick(now)?;
        if self.phase() != Phase::PrepareModel {
            return Err(DriverError::State);
        }
        if prompt.model != self.pin {
            return Err(DriverError::StaleModel);
        }
        if prompt.revision != self.revision()
            || prompt.feedback.as_ref() != self.feedback().map(|f| &f.evidence)
        {
            return Err(DriverError::StalePrompt);
        }
        if prompt.text.trim().is_empty()
            || prompt.text.len() > MAX_WIRE_BYTES
            || prompt.text.contains('\0')
        {
            return Err(DriverError::InvalidConfiguration);
        }
        let r = self
            .journal
            .begin_model(now, prompt.prompt_tokens, prompt.max_output);
        let input = self.settle(r)?;
        let binding = ModelBinding {
            run: self.harness().run.clone(),
            turn: input.turn.id,
            model: self.pin.clone(),
            prompt_hash: digest(prompt.text.as_bytes()),
        };
        let request = ModelRequest {
            binding: binding.clone(),
            turn: input.turn,
            text: prompt.text,
            deadline_ms: self.harness().limits.deadline_ms,
        };
        self.active = Some(ActiveModel {
            binding,
            turn: input.turn,
            kind: None,
            next_sequence: 0,
            chat: ChatProgress::default(),
            review_usage: None,
            exposed: None,
        });
        Ok(request)
    }
    fn active(&self, binding: &ModelBinding) -> Result<&ActiveModel> {
        let a = self.active.as_ref().ok_or(DriverError::State)?;
        if &a.binding != binding {
            return Err(DriverError::StaleModel);
        }
        if a.review_usage.is_some() {
            return Err(DriverError::State);
        }
        Ok(a)
    }
    fn push(
        &mut self,
        now: u64,
        binding: &ModelBinding,
        sequence: u32,
        kind: OutputKind,
        chunk: &str,
    ) -> Result<()> {
        self.active(binding)?;
        if kind == OutputKind::Tool && self.pin.mode != Mode::Structured {
            return self.abort(now, Failure::InvalidText);
        }
        let r = self.journal.delta(now, binding.turn, sequence, kind, chunk);
        self.settle(r)?;
        let a = self.active.as_mut().ok_or(DriverError::State)?;
        a.kind = Some(kind);
        a.next_sequence = sequence + 1;
        Ok(())
    }

    /// Native structured adapters supply typed channels; text cannot be
    /// inspected for a magic marker or parsed as a tool call on its own.
    pub fn native_delta(
        &mut self,
        now: u64,
        binding: &ModelBinding,
        sequence: u32,
        kind: OutputKind,
        chunk: &str,
    ) -> Result<()> {
        self.tick(now)?;
        if self.pin.mode != Mode::Structured {
            return Err(DriverError::UnsupportedMode);
        }
        self.push(now, binding, sequence, kind, chunk)
    }
    pub fn native_end(
        &mut self,
        now: u64,
        binding: &ModelBinding,
        reason: EndReason,
        usage: Option<Usage>,
    ) -> Result<()> {
        self.tick(now)?;
        if self.pin.mode != Mode::Structured {
            return Err(DriverError::UnsupportedMode);
        }
        self.end(now, binding, reason, usage)
    }
    fn end(
        &mut self,
        now: u64,
        binding: &ModelBinding,
        reason: EndReason,
        usage: Option<Usage>,
    ) -> Result<()> {
        let a = self.active(binding)?;
        let kind = a.kind;
        let turn = a.turn;
        let Some(usage) = usage else {
            return self.abort(now, Failure::UsageUnknown);
        };
        if usage.prompt_tokens != turn.prompt_tokens || usage.output_tokens > turn.max_output {
            return self.abort(now, Failure::UsageMismatch);
        }
        match (kind, reason) {
            (Some(OutputKind::Tool), EndReason::Tool) => {
                let r = self
                    .journal
                    .finish_model(now, binding.turn, Some(usage), None);
                self.settle(r)?;
                let allowed = self
                    .active
                    .as_ref()
                    .and_then(|a| a.exposed.as_ref())
                    .is_none_or(|kinds| {
                        self.harness()
                            .pending()
                            .is_some_and(|(call, _)| kinds.contains(&call.kind()))
                    });
                if !allowed {
                    return self
                        .abort(now, Failure::InvalidTool(crate::tools::ToolError::Disabled));
                }
                self.active = None;
                Ok(())
            }
            (Some(OutputKind::Final), EndReason::Final) => {
                self.active.as_mut().ok_or(DriverError::State)?.review_usage = Some(usage);
                Ok(())
            }
            _ => self.abort(now, Failure::InvalidText),
        }
    }

    /// Decode exactly one JSONL line emitted by the existing llama-probe.
    /// The caller must bound line reads before allocation, drain stdout and
    /// call chat_exit only after EOF and a confirmed child exit.
    pub fn chat_line(&mut self, now: u64, binding: &ModelBinding, line: &[u8]) -> Result<()> {
        self.tick(now)?;
        if self.pin.mode != Mode::ChatOnly {
            return Err(DriverError::UnsupportedMode);
        }
        let a = self.active(binding)?;
        if a.chat.done || line.len() > MAX_CHAT_LINE {
            return self.abort(now, Failure::InvalidText);
        }
        let event: ChatEvent = match serde_json::from_slice(line) {
            Ok(event) => event,
            Err(_) => return self.abort(now, Failure::InvalidText),
        };
        match event {
            ChatEvent::Text { content } => {
                if a.chat.finish.is_some() {
                    return self.abort(now, Failure::InvalidText);
                }
                let sequence = a.next_sequence;
                self.push(now, binding, sequence, OutputKind::Final, &content)
            }
            ChatEvent::Finish { reason } => {
                if a.chat.finish.is_some() {
                    return self.abort(now, Failure::InvalidText);
                }
                let reason = match reason.as_str() {
                    "stop" => EndReason::Final,
                    "length" => EndReason::Length,
                    _ => return self.abort(now, Failure::InvalidText),
                };
                self.active.as_mut().ok_or(DriverError::State)?.chat.finish = Some(reason);
                Ok(())
            }
            ChatEvent::Usage { usage } => {
                if a.chat.usage.is_some() {
                    return self.abort(now, Failure::UsageMismatch);
                }
                let Some(usage) = usage.confirmed() else {
                    return self.abort(now, Failure::UsageUnknown);
                };
                self.active.as_mut().ok_or(DriverError::State)?.chat.usage = Some(usage);
                Ok(())
            }
            ChatEvent::Done => {
                if a.chat.finish.is_none() {
                    return self.abort(now, Failure::InvalidText);
                }
                self.active.as_mut().ok_or(DriverError::State)?.chat.done = true;
                Ok(())
            }
        }
    }
    pub fn chat_exit(&mut self, now: u64, binding: &ModelBinding, success: bool) -> Result<()> {
        self.chat_response_end(now, binding, success)
    }
    /// Resident transport calls this only after verified SSE EOF and a
    /// separate supervisor observation that the request is no longer active.
    /// Unlike chat_exit, it does not assert that a resident process exited.
    pub(crate) fn chat_response_end(
        &mut self,
        now: u64,
        binding: &ModelBinding,
        success: bool,
    ) -> Result<()> {
        self.tick(now)?;
        if self.pin.mode != Mode::ChatOnly {
            return Err(DriverError::UnsupportedMode);
        }
        let a = self.active(binding)?;
        if !success || !a.chat.done {
            return self.abort(now, Failure::InvalidText);
        }
        let reason = a.chat.finish.ok_or(DriverError::State)?;
        let usage = a.chat.usage;
        self.end(now, binding, reason, usage)
    }

    /// A separate trusted reviewer receives the actual final candidate.
    /// Neither text nor a provider-supplied review can establish facts.
    pub fn final_candidate(&self) -> Option<(&ModelBinding, &str)> {
        let a = self.active.as_ref()?;
        a.review_usage?;
        Some((&a.binding, self.journal.final_candidate()?))
    }
    pub fn review_final(
        &mut self,
        now: u64,
        binding: &ModelBinding,
        review: &FinalReview,
    ) -> Result<()> {
        self.tick(now)?;
        let a = self.active.as_ref().ok_or(DriverError::State)?;
        if &a.binding != binding {
            return Err(DriverError::StaleModel);
        }
        let usage = a.review_usage.ok_or(DriverError::State)?;
        let r = self
            .journal
            .finish_model(now, binding.turn, Some(usage), Some(review));
        self.settle(r)?;
        self.active = None;
        Ok(())
    }

    pub fn pending_request(&self) -> Option<(CallBinding, &Request)> {
        if !matches!(self.phase(), Phase::ToolPolicy | Phase::Approval) {
            return None;
        }
        Some((self.harness().call_binding()?, self.harness().pending()?.1))
    }
    pub fn evaluate(&mut self, now: u64, policy: &Policy) -> Result<Decision> {
        self.tick(now)?;
        let (binding, _) = self.pending_request().ok_or(DriverError::State)?;
        if !self.tools.contains(&binding.kind) {
            return Err(DriverError::GateClosed);
        }
        let r = self.journal.evaluate(now, policy);
        self.settle(r)
    }
    /// Revalidate the exact dispatch, workspace revision, configured gate and
    /// effective profile before asking the journal to release arguments.
    /// The host must enforce isolation and live policy again at the OS boundary.
    pub fn dispatch(
        &mut self,
        now: u64,
        wall_ms: u64,
        policy: &Policy,
        approval: Option<Approval>,
        live: LiveTool,
    ) -> Result<Dispatch> {
        self.tick(now)?;
        let (binding, _) = self.pending_request().ok_or(DriverError::State)?;
        if binding != live.binding
            || binding.revision != live.revision
            || live.revision != self.revision()
            || self.harness().pending_profile().map(|p| p.fingerprint) != live.profile_fingerprint
        {
            return Err(DriverError::StaleTool);
        }
        if !self.tools.contains(&binding.kind) || !live.isolation_ready {
            return Err(DriverError::GateClosed);
        }
        let r = self.journal.authorize(now, wall_ms, policy, approval);
        self.settle(r)
    }
    /// Separate operator-only laboratory path. Never advertise this as
    /// containment or call it from an autonomous tool executor. Only reads
    /// and externally captured Git inspections; always require exact Ask.
    #[cfg(feature = "agent-manual-tools-lab")]
    pub(crate) fn manual_read_dispatch(
        &mut self,
        now: u64,
        wall_ms: u64,
        policy: &Policy,
        approval: Approval,
        expected: &CallBinding,
    ) -> Result<Dispatch> {
        self.tick(now)?;
        let (binding, request) = self.pending_request().ok_or(DriverError::State)?;
        if &binding != expected || binding.revision != self.revision() {
            return Err(DriverError::StaleTool);
        }
        if self.phase() != Phase::Approval
            || policy.decide(request) != Decision::Ask
            || !self.tools.contains(&binding.kind)
            || !matches!(
                binding.kind,
                ToolKind::Read | ToolKind::Search | ToolKind::GitInspect
            )
        {
            return Err(DriverError::GateClosed);
        }
        let r = self.journal.authorize(now, wall_ms, policy, Some(approval));
        self.settle(r)
    }

    /// Explicit local retention only. Bytes are written before the accepted
    /// receipt, never inferred from model data. Storage failures stop the
    /// run; unreferenced bytes are not valid evidence.
    pub fn complete_tool_retained(
        &mut self,
        now: u64,
        binding: CallBinding,
        revision: Revision,
        evidence: EvidenceId,
        output: ToolOutput,
        store: &mut crate::artifacts::ArtifactStore,
    ) -> Result<Next> {
        self.tick(now)?;
        if self.harness().state() != RunState::RunningTool
            || self.harness().call_binding().as_ref() != Some(&binding)
        {
            return Err(DriverError::StaleTool);
        }
        let identity = crate::artifacts::identity(self.harness());
        if let Err(error) = store.retain(&identity, &evidence, &output) {
            // The effect may already have occurred. Keep the uncertain intent.
            self.interrupt(now)?;
            return Err(DriverError::Artifact(error));
        }
        self.complete_tool(now, binding, revision, evidence, output)
    }

    /// Access only accepted, receipt-bound artifacts; host must separately
    /// enforce read permission and data export policy. No automatic prompt use.
    pub fn retained_artifact(
        &self,
        store: &crate::artifacts::ArtifactStore,
        evidence: &EvidenceId,
        index: usize,
    ) -> Result<Vec<u8>> {
        // A receipt in memory is not durable if the sink failed after the
        // effect. Only separately verified recovery may expose its bytes.
        if self.journal.poisoned() {
            return Err(DriverError::State);
        }
        store
            .load_live(self.harness(), evidence, index)
            .map_err(DriverError::Artifact)
    }

    pub fn complete_tool(
        &mut self,
        now: u64,
        binding: CallBinding,
        revision: Revision,
        evidence: EvidenceId,
        output: ToolOutput,
    ) -> Result<Next> {
        let r = self
            .journal
            .complete_tool(now, binding, revision, evidence, output);
        self.settle(r)
    }
    pub fn pause(&mut self, now: u64) -> Result<()> {
        let r = self.journal.pause(now);
        self.settle(r)
    }
    pub fn resume(&mut self, now: u64) -> Result<()> {
        let r = self.journal.resume(now);
        self.settle(r)
    }
    pub fn cancel(&mut self, now: u64) -> Result<()> {
        let r = self.journal.cancel(now);
        self.settle(r)
    }
    pub fn interrupt(&mut self, now: u64) -> Result<()> {
        let r = self.journal.interrupt(now);
        self.settle(r)
    }
}
