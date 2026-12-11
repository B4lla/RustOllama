//! F06a opt-in host-local journal. Metadata only; a checksum is not a signature.
//! Trusted private path/owner lease and physical effect enforcement remain host duties.
//! No restart of a recorded run and no automatic replay of any effect.
use crate::resilience::{
    CallBinding, Disposition, Effect, FinalReview, Next, ReceiptState, Reconciliation, ReviewPolicy,
};
use crate::session::{Dispatch, ModelInput, OutputKind, Session, ToolOutput};
use crate::tools::digest;
use crate::{Error, Failure, Harness, Revision, Usage};
use ai_domain::{EvidenceId, RunState};
use ai_tool_broker::{Approval, Decision, Policy};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;

pub const MAX_JOURNAL_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_FRAME_BYTES: usize = 8192;
pub const MAX_FRAMES: u64 = 8192;

#[derive(Debug)]
pub enum JournalError {
    Harness(Error),
    Io(io::Error),
    Integrity,
    Capacity,
    Poisoned,
    Backoff { until_ms: u64 },
}
impl From<Error> for JournalError {
    fn from(value: Error) -> Self {
        Self::Harness(value)
    }
}
impl From<io::Error> for JournalError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}
type Result<T> = std::result::Result<T, JournalError>;

/// Caller must supply a fresh exclusively owned sink, acknowledge only after
/// durable write, and never retry an uncertain append. Not an authentication API.
pub trait JournalSink {
    fn append(&mut self, frame: &[u8]) -> io::Result<()>;
}

pub struct FileJournal(File);
impl FileJournal {
    /// Caller supplies a trusted, private path, outside any model-controlled
    /// workspace. Existing files are never opened for writing or replaced.
    /// sync_all covers file data; parent-directory durability is platform-specific.
    pub fn create(path: &Path) -> Result<Self> {
        Ok(Self(
            OpenOptions::new().write(true).create_new(true).open(path)?,
        ))
    }
}
impl JournalSink for FileJournal {
    fn append(&mut self, frame: &[u8]) -> io::Result<()> {
        self.0.write_all(frame)?;
        self.0.sync_all()
    }
}

#[derive(Debug, Clone, Copy)]
pub struct RetryPolicy {
    pub initial_ms: u64,
    pub max_ms: u64,
    /// Consecutive confirmed transient no-effect results before opening circuit.
    pub max_consecutive: u32,
}
impl RetryPolicy {
    fn valid(self) -> bool {
        (1..=60_000).contains(&self.initial_ms)
            && self.initial_ms <= self.max_ms
            && self.max_ms <= 600_000
            && (1..=16).contains(&self.max_consecutive)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub run: String,
    pub owner: String,
    pub workspace: String,
    pub project: Option<String>,
    pub conversation: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Model,
    ToolRequest,
    Approval,
    RunningTool,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
}
impl State {
    fn from_run(state: RunState) -> Result<Self> {
        Ok(match state {
            RunState::Model => Self::Model,
            RunState::ToolRequest => Self::ToolRequest,
            RunState::Approval => Self::Approval,
            RunState::RunningTool => Self::RunningTool,
            RunState::Completed => Self::Completed,
            RunState::Failed => Self::Failed,
            RunState::Cancelled => Self::Cancelled,
            RunState::Interrupted => Self::Interrupted,
            _ => return Err(JournalError::Integrity),
        })
    }
    fn terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Failed | Self::Cancelled | Self::Interrupted
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    Start,
    BeginModel,
    FinishModel,
    Policy,
    DispatchIntent,
    ToolResult,
    Pause,
    Resume,
    DeadlineOrFailure,
    Cancel,
    Interrupt,
    Reconcile,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub call_id: u32,
    pub revision: Revision,
    pub request: [u8; 32],
    pub kind: String,
}
fn binding(b: &CallBinding) -> Binding {
    Binding {
        call_id: b.call_id,
        revision: b.revision,
        request: b.request_fingerprint,
        kind: b.kind.name().to_owned(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReceiptMetadata {
    pub binding: Binding,
    pub evidence: String,
    pub revision: Revision,
    pub result: String,
    pub hashes: Vec<[u8; 32]>,
    pub bytes: Vec<usize>,
}
pub(crate) fn receipt_metadata(r: &crate::resilience::ReceiptRecord) -> ReceiptMetadata {
    let artifacts = match &r.effect {
        Effect::Read(a) | Effect::Search(a) => vec![*a],
        Effect::Replace { before, after } => vec![*before, *after],
        Effect::Create { after, .. } => vec![*after],
        Effect::Test { report, .. }
        | Effect::Command { report, .. }
        | Effect::GitInspect { report, .. }
        | Effect::GitMutation { report, .. } => vec![*report],
        _ => vec![],
    };
    ReceiptMetadata {
        binding: binding(&r.binding),
        evidence: r.evidence.as_str().to_owned(),
        revision: r.observed_revision,
        result: match r.state {
            ReceiptState::Success => "success",
            ReceiptState::Transient => "transient",
            ReceiptState::RetryExhausted => "retry_exhausted",
            ReceiptState::FailedTest => "failed_test",
            ReceiptState::FailedCommand => "failed_command",
            ReceiptState::Ambiguous => "ambiguous",
        }
        .to_owned(),
        hashes: artifacts.iter().map(|a| a.sha256()).collect(),
        bytes: artifacts.iter().map(|a| a.bytes()).collect(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolutionMetadata {
    pub binding: Binding,
    pub evidence: String,
    pub revision: Revision,
    pub disposition: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub version: u32,
    pub sequence: u64,
    pub identity: Identity,
    pub operation: Operation,
    pub elapsed_ms: u64,
    pub state: State,
    pub revision: Revision,
    pub steps: u32,
    pub calls: u32,
    pub confirmed_tokens: u64,
    pub usage_known: bool,
    pub model_in_flight: bool,
    pub paused: bool,
    pub retry_at_ms: Option<u64>,
    pub uncertain: Option<Binding>,
    pub receipt: Option<ReceiptMetadata>,
    pub resolution: Option<ResolutionMetadata>,
    pub final_hash: Option<[u8; 32]>,
    // Missing on legacy frames: omit during serialization to preserve their checksum.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_report_hash: Option<[u8; 32]>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Frame {
    previous: [u8; 32],
    record: Record,
    checksum: [u8; 32],
}
fn checksum(previous: [u8; 32], record: &Record) -> Result<[u8; 32]> {
    let encoded = serde_json::to_vec(record).map_err(|_| JournalError::Integrity)?;
    let mut bytes = Vec::with_capacity(32 + encoded.len());
    bytes.extend_from_slice(&previous);
    bytes.extend_from_slice(&encoded);
    Ok(digest(&bytes))
}

/// Owns the sole session. Every dispatch intent is acknowledged by the sink
/// before returning executable arguments; every result before returning success.
/// If any append fails, no additional dispatch/model input can escape this object.
pub struct JournaledSession<S: JournalSink> {
    session: Session,
    sink: S,
    identity: Identity,
    seq: u64,
    bytes: usize,
    previous: [u8; 32],
    poisoned: bool,
    retry: RetryPolicy,
    consecutive: u32,
    retry_at: Option<u64>,
    receipt_count: usize,
    resolution_count: usize,
}
impl<S: JournalSink> JournaledSession<S> {
    pub fn new(
        harness: Harness,
        review: ReviewPolicy,
        sink: S,
        retry: RetryPolicy,
        now: u64,
    ) -> Result<Self> {
        if !retry.valid() {
            return Err(Error::Configuration.into());
        }
        let identity = Identity {
            run: harness.run.as_str().to_owned(),
            owner: harness.scope.owner.as_str().to_owned(),
            workspace: harness.scope.workspace.as_str().to_owned(),
            project: harness
                .scope
                .project
                .as_ref()
                .map(|id| id.as_str().to_owned()),
            conversation: harness
                .scope
                .conversation
                .as_ref()
                .map(|id| id.as_str().to_owned()),
        };
        let session = Session::new(harness, review, now)?;
        let mut this = Self {
            session,
            sink,
            identity,
            seq: 0,
            bytes: 0,
            previous: [0; 32],
            poisoned: false,
            retry,
            consecutive: 0,
            retry_at: None,
            receipt_count: 0,
            resolution_count: 0,
        };
        this.persist(Operation::Start)?;
        Ok(this)
    }

    pub fn harness(&self) -> &Harness {
        self.session.harness()
    }
    pub fn retry_at_ms(&self) -> Option<u64> {
        self.retry_at
    }
    /// Return the exact metadata committed with the completed journal frame.
    /// A failed append must never publish a report.
    pub fn final_report(&self) -> Result<crate::final_report::Report> {
        self.ensure()?;
        crate::final_report::build(self.harness(), &self.identity)
    }

    pub fn poisoned(&self) -> bool {
        self.poisoned
    }
    pub(crate) fn is_paused(&self) -> bool {
        self.session.is_paused()
    }
    pub(crate) fn feedback(&self) -> Option<&crate::session::ToolFeedback> {
        if self.poisoned {
            return None;
        }
        self.session.feedback()
    }
    pub(crate) fn final_candidate(&self) -> Option<&str> {
        if self.poisoned {
            return None;
        }
        self.session.final_candidate()
    }
    pub(crate) fn abort(&mut self, now: u64, failure: Failure) -> Result<()> {
        self.tick(now)?;
        let error = self.session.fail(failure);
        self.persist(Operation::DeadlineOrFailure)?;
        Err(error.into())
    }

    fn ensure(&self) -> Result<()> {
        if self.poisoned {
            Err(JournalError::Poisoned)
        } else {
            Ok(())
        }
    }

    fn persist(&mut self, operation: Operation) -> Result<()> {
        self.ensure()?;
        let result = self.persist_inner(operation);
        if result.is_err() {
            self.poisoned = true;
            let now = self.session.harness().elapsed;
            // Do not assume an uncertain append or an effect can be replayed.
            if !self.session.harness().terminal() {
                let _ = self.session.interrupt(now);
            }
        }
        result
    }

    fn persist_inner(&mut self, operation: Operation) -> Result<()> {
        let h = self.session.harness();
        let state = State::from_run(h.state())?;
        let uncertain = if state == State::RunningTool {
            h.call_binding()
        } else {
            h.unresolved_call().cloned()
        }
        .as_ref()
        .map(binding);
        let receipt = if h.receipts().len() > self.receipt_count {
            if h.receipts().len() != self.receipt_count + 1 {
                return Err(JournalError::Integrity);
            }
            h.receipts().last().map(receipt_metadata)
        } else {
            None
        };
        let resolution = if h.reconciliations().len() > self.resolution_count {
            if h.reconciliations().len() != self.resolution_count + 1 {
                return Err(JournalError::Integrity);
            }
            h.reconciliations().last().map(|r| ResolutionMetadata {
                binding: binding(&r.binding),
                evidence: r.evidence.as_str().to_owned(),
                revision: r.observed_revision,
                disposition: match r.disposition {
                    Disposition::ConfirmedNoEffect => "no_effect",
                    Disposition::ConfirmedEffect => "effect",
                    Disposition::StillUnknown => "unknown",
                }
                .to_owned(),
            })
        } else {
            None
        };
        let record = Record {
            version: 1,
            sequence: self.seq + 1,
            identity: self.identity.clone(),
            operation,
            elapsed_ms: h.elapsed,
            state,
            revision: h.revision,
            steps: h.steps,
            calls: h.calls,
            confirmed_tokens: h.confirmed_tokens(),
            usage_known: h.usage_known(),
            model_in_flight: h.turn.is_some(),
            paused: self.session.is_paused(),
            retry_at_ms: if state.terminal() {
                None
            } else {
                self.retry_at
            },
            uncertain,
            receipt,
            resolution,
            final_hash: h.final_review().map(|r| r.text_sha256),
            final_report_hash: if state == State::Completed {
                Some(crate::final_report::build(h, &self.identity)?.fingerprint()?)
            } else {
                None
            },
        };
        let checksum = checksum(self.previous, &record)?;
        let mut frame = serde_json::to_vec(&Frame {
            previous: self.previous,
            record,
            checksum,
        })
        .map_err(|_| JournalError::Integrity)?;
        frame.push(b'\n');
        if self.seq >= MAX_FRAMES
            || frame.len() > MAX_FRAME_BYTES
            || frame.len() > MAX_JOURNAL_BYTES - self.bytes
        {
            return Err(JournalError::Capacity);
        }
        self.sink.append(&frame)?;
        self.previous = checksum;
        self.seq += 1;
        self.bytes += frame.len();
        self.receipt_count = h.receipts().len();
        self.resolution_count = h.reconciliations().len();
        Ok(())
    }

    fn record<T>(
        &mut self,
        operation: Operation,
        result: std::result::Result<T, Error>,
    ) -> Result<T> {
        // Stale inputs and wrong-state calls do not produce journal spam.
        if result.is_ok() || matches!(&result, Err(Error::Terminal(_))) {
            self.persist(operation)?;
        }
        result.map_err(Into::into)
    }

    pub fn tick(&mut self, now: u64) -> Result<()> {
        self.ensure()?;
        let result = self.session.tick(now);
        if matches!(&result, Err(Error::Terminal(_))) {
            self.persist(Operation::DeadlineOrFailure)?;
        }
        result.map_err(Into::into)
    }

    pub fn begin_model(&mut self, now: u64, prompt: u64, output: u64) -> Result<ModelInput> {
        self.tick(now)?;
        if let Some(until_ms) = self.retry_at {
            if now < until_ms {
                return Err(JournalError::Backoff { until_ms });
            }
        }
        let result = self.session.begin_model(now, prompt, output);
        if result.is_ok() {
            self.retry_at = None;
        }
        self.record(Operation::BeginModel, result)
    }

    pub fn delta(
        &mut self,
        now: u64,
        turn: u32,
        sequence: u32,
        kind: OutputKind,
        chunk: &str,
    ) -> Result<()> {
        self.ensure()?;
        let result = self.session.delta(now, turn, sequence, kind, chunk);
        // No payload or per-token writes. Persist a protocol failure only.
        if matches!(&result, Err(Error::Terminal(_))) {
            self.persist(Operation::DeadlineOrFailure)?;
        }
        result.map_err(Into::into)
    }

    pub fn finish_model(
        &mut self,
        now: u64,
        turn: u32,
        usage: Option<Usage>,
        review: Option<&FinalReview>,
    ) -> Result<()> {
        self.ensure()?;
        let result = self.session.finish_model(now, turn, usage, review);
        self.record(Operation::FinishModel, result)
    }
    pub fn evaluate(&mut self, now: u64, policy: &Policy) -> Result<Decision> {
        self.ensure()?;
        let before = self.session.harness().state();
        let result = self.session.evaluate(now, policy);
        // Allow does not transition; repeated evaluation must not grow the journal.
        if result.is_ok() && before == self.session.harness().state() {
            return result.map_err(Into::into);
        }
        self.record(Operation::Policy, result)
    }
    pub fn authorize(
        &mut self,
        now: u64,
        wall_ms: u64,
        policy: &Policy,
        approval: Option<Approval>,
    ) -> Result<Dispatch> {
        self.ensure()?;
        let result = self.session.authorize(now, wall_ms, policy, approval);
        self.record(Operation::DispatchIntent, result)
    }
    pub fn complete_tool(
        &mut self,
        now: u64,
        binding: CallBinding,
        revision: Revision,
        evidence: EvidenceId,
        output: ToolOutput,
    ) -> Result<Next> {
        self.ensure()?;
        let mut result = self
            .session
            .complete_tool(now, binding, revision, evidence, output);
        match &result {
            Ok(Next::ReplanRead) => {
                self.consecutive += 1;
                if self.consecutive >= self.retry.max_consecutive {
                    self.retry_at = None;
                    result = Err(self.session.fail(Failure::ToolFailed));
                } else {
                    let delay = self
                        .retry
                        .initial_ms
                        .saturating_mul(1_u64 << (self.consecutive - 1))
                        .min(self.retry.max_ms);
                    self.retry_at = Some(now.saturating_add(delay));
                }
            }
            Ok(Next::Continue) => {
                self.consecutive = 0;
                self.retry_at = None;
            }
            Err(_) => {}
        }
        self.record(Operation::ToolResult, result)
    }
    pub fn pause(&mut self, now: u64) -> Result<()> {
        self.ensure()?;
        let result = self.session.pause(now);
        self.record(Operation::Pause, result)
    }
    pub fn resume(&mut self, now: u64) -> Result<()> {
        self.ensure()?;
        let result = self.session.resume(now);
        self.record(Operation::Resume, result)
    }
    pub fn cancel(&mut self, now: u64) -> Result<()> {
        self.ensure()?;
        let result = self.session.cancel(now);
        self.record(Operation::Cancel, result)
    }
    pub fn interrupt(&mut self, now: u64) -> Result<()> {
        self.ensure()?;
        let result = self.session.interrupt(now);
        self.record(Operation::Interrupt, result)
    }
    pub fn reconcile_terminal(
        &mut self,
        resolution: Reconciliation,
        confirmed: bool,
    ) -> Result<()> {
        self.ensure()?;
        let result = self.session.reconcile_terminal(resolution, confirmed);
        self.record(Operation::Reconcile, result)
    }
}

#[derive(Debug)]
pub struct Recovery {
    pub records: Vec<Record>,
    pub last: Record,
    /// A nonterminal run found on disk is interrupted, never resumed.
    pub effective_state: State,
    pub requires_reconciliation: bool,
    pub usage_known: bool,
}

// A matching checksum is insufficient to establish a valid history. These
// checks describe the v1 writer's metadata grammar, not authentication.
fn valid_binding(b: &Binding, calls: u32) -> bool {
    b.call_id != 0
        && b.call_id == calls
        && matches!(
            b.kind.as_str(),
            "read"
                | "search"
                | "replace"
                | "create"
                | "test"
                | "command"
                | "git_inspect"
                | "git_mutation"
        )
}
fn valid_evidence(id: &str) -> bool {
    EvidenceId::parse(id).is_ok()
}

fn verify_record(r: &Record, last: Option<&Record>, evidence: &mut BTreeSet<String>) -> Result<()> {
    use Operation::*;
    if r.steps > 1024
        || r.calls > 1024
        || r.calls > r.steps
        || r.confirmed_tokens > 1_000_000_000
        || (r.model_in_flight && (r.state != State::Model || r.paused))
        || (r.paused && r.state != State::Model)
        || (r.retry_at_ms.is_some() && (r.state != State::Model || r.model_in_flight))
        || (r.final_hash.is_some() != (r.state == State::Completed))
        || (r.final_report_hash.is_some() && r.state != State::Completed)
        || (r.uncertain.is_some() && r.state != State::RunningTool && !r.state.terminal())
        || (r.state == State::RunningTool
            && r.uncertain
                .as_ref()
                .is_none_or(|b| b.revision != r.revision))
        || (r.state == State::Completed && r.uncertain.is_some())
        || r.uncertain
            .as_ref()
            .is_some_and(|b| !valid_binding(b, r.calls))
        || (r.receipt.is_some() && r.operation != ToolResult)
        || (r.resolution.is_some() != (r.operation == Reconcile))
        || (!r.usage_known && !r.state.terminal())
    {
        return Err(JournalError::Integrity);
    }
    let Some(p) = last else {
        if r.operation != Start
            || r.state != State::Model
            || r.steps != 0
            || r.calls != 0
            || r.confirmed_tokens != 0
            || !r.usage_known
            || r.model_in_flight
            || r.paused
            || r.uncertain.is_some()
            || r.retry_at_ms.is_some()
        {
            return Err(JournalError::Integrity);
        }
        return Ok(());
    };
    if r.operation == Start
        || r.elapsed_ms < p.elapsed_ms
        || r.steps < p.steps
        || r.calls < p.calls
        || r.confirmed_tokens < p.confirmed_tokens
        || (!p.usage_known && r.usage_known)
        || r.steps - p.steps > 1
        || r.calls - p.calls > 1
        || (r.steps != p.steps && r.operation != BeginModel)
        || (r.calls != p.calls && r.operation != FinishModel)
        || (r.confirmed_tokens != p.confirmed_tokens && r.operation != FinishModel)
        || (r.revision != p.revision && r.operation != ToolResult)
    {
        return Err(JournalError::Integrity);
    }

    // Public entrypoints can encounter the deadline before checking their
    // requested operation. Any nonterminal prior state can therefore fail;
    // a successful transition has a much narrower grammar.
    let transition = if p.state.terminal() {
        r.operation == Reconcile
            && p.state == r.state
            && p.uncertain.is_some()
            && p.final_hash == r.final_hash
            && p.final_report_hash == r.final_report_hash
            && r.elapsed_ms == p.elapsed_ms
    } else if r.state == State::Failed {
        !matches!(r.operation, Start | Reconcile | Cancel | Interrupt)
    } else {
        match r.operation {
            BeginModel => {
                p.state == State::Model
                    && !p.model_in_flight
                    && !p.paused
                    && r.state == State::Model
                    && r.model_in_flight
                    && r.steps == p.steps + 1
            }
            FinishModel => {
                p.state == State::Model
                    && p.model_in_flight
                    && !r.model_in_flight
                    && matches!(r.state, State::ToolRequest | State::Completed)
                    && r.confirmed_tokens > p.confirmed_tokens
                    && r.calls == p.calls + u32::from(r.state == State::ToolRequest)
            }
            Policy => {
                p.state == State::ToolRequest
                    && matches!(r.state, State::ToolRequest | State::Approval)
            }
            DispatchIntent => {
                matches!(p.state, State::ToolRequest | State::Approval)
                    && r.state == State::RunningTool
            }
            ToolResult => {
                p.state == State::RunningTool && r.state == State::Model && r.receipt.is_some()
            }
            Pause => {
                p.state == State::Model
                    && !p.model_in_flight
                    && !p.paused
                    && r.state == State::Model
                    && r.paused
            }
            Resume => p.state == State::Model && p.paused && r.state == State::Model && !r.paused,
            Cancel => r.state == State::Cancelled,
            Interrupt => r.state == State::Interrupted,
            _ => false,
        }
    };
    if !transition {
        return Err(JournalError::Integrity);
    }

    if let Some(receipt) = &r.receipt {
        if p.state != State::RunningTool
            || p.uncertain.as_ref() != Some(&receipt.binding)
            || !valid_binding(&receipt.binding, r.calls)
            || !valid_evidence(&receipt.evidence)
            || !evidence.insert(receipt.evidence.clone())
            || receipt.hashes.len() != receipt.bytes.len()
            || receipt
                .bytes
                .iter()
                .any(|n| *n > crate::resilience::MAX_ARTIFACT_BYTES)
        {
            return Err(JournalError::Integrity);
        }
        let count = match receipt.result.as_str() {
            "success" => {
                if !matches!(r.state, State::Model | State::Failed)
                    || r.uncertain.is_some()
                    || receipt.revision != r.revision
                {
                    return Err(JournalError::Integrity);
                }
                let mutation = matches!(
                    receipt.binding.kind.as_str(),
                    "replace" | "create" | "git_mutation"
                );
                if (mutation && receipt.revision == p.revision)
                    || (!mutation
                        && receipt.binding.kind != "command"
                        && receipt.revision != p.revision)
                {
                    return Err(JournalError::Integrity);
                }
                if receipt.binding.kind == "replace" {
                    2
                } else {
                    1
                }
            }
            "transient" | "retry_exhausted" => {
                if !matches!(receipt.binding.kind.as_str(), "read" | "search")
                    || receipt.revision != p.revision
                    || r.revision != p.revision
                    || r.uncertain.is_some()
                    || !matches!(r.state, State::Model | State::Failed)
                    || (receipt.result == "retry_exhausted" && r.state != State::Failed)
                {
                    return Err(JournalError::Integrity);
                }
                0
            }
            "ambiguous" | "failed_test" | "failed_command" => {
                if r.state != State::Failed
                    || r.uncertain.as_ref() != Some(&receipt.binding)
                    || r.revision != p.revision
                    || (receipt.result == "failed_test" && receipt.binding.kind != "test")
                    || (receipt.result == "failed_command" && receipt.binding.kind != "command")
                {
                    return Err(JournalError::Integrity);
                }
                usize::from(receipt.result != "ambiguous")
            }
            _ => return Err(JournalError::Integrity),
        };
        if receipt.hashes.len() != count {
            return Err(JournalError::Integrity);
        }
    } else if r.revision != p.revision {
        return Err(JournalError::Integrity);
    }

    if let Some(resolution) = &r.resolution {
        if p.uncertain.as_ref() != Some(&resolution.binding)
            || !valid_evidence(&resolution.evidence)
            || !evidence.insert(resolution.evidence.clone())
        {
            return Err(JournalError::Integrity);
        }
        match resolution.disposition.as_str() {
            "unknown" if r.uncertain == p.uncertain => {}
            "no_effect"
                if r.uncertain.is_none() && resolution.revision == resolution.binding.revision => {}
            "effect" if r.uncertain.is_none() => {}
            _ => return Err(JournalError::Integrity),
        }
    } else if r.state.terminal() && r.receipt.is_none() && r.uncertain != p.uncertain {
        return Err(JournalError::Integrity);
    }
    Ok(())
}

/// Inspect an existing file without writing it. Caller must ensure the writer
/// is stopped and the file belongs to the expected owner/run. Any malformed or
/// incomplete tail fails closed; no truncation, repair, or dispatch is attempted.
/// This verifies accidental corruption, not authenticity or rollback protection.
pub fn recover(reader: impl Read, expected: &Identity) -> Result<Recovery> {
    let mut bytes = Vec::new();
    reader
        .take(MAX_JOURNAL_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_JOURNAL_BYTES {
        return Err(JournalError::Capacity);
    }
    if bytes.is_empty() || bytes.last() != Some(&b'\n') {
        return Err(JournalError::Integrity);
    }
    let mut records: Vec<Record> = Vec::new();
    let mut previous = [0; 32];
    let mut evidence = BTreeSet::new();
    for line in bytes[..bytes.len() - 1].split(|b| *b == b'\n') {
        if line.len() >= MAX_FRAME_BYTES || records.len() as u64 >= MAX_FRAMES {
            return Err(JournalError::Capacity);
        }
        let frame: Frame = serde_json::from_slice(line).map_err(|_| JournalError::Integrity)?;
        let r = frame.record;
        if r.version != 1
            || r.sequence != records.len() as u64 + 1
            || &r.identity != expected
            || frame.previous != previous
            || checksum(previous, &r)? != frame.checksum
            || (r.state == State::RunningTool && r.uncertain.is_none())
            || (r.state == State::Completed && r.final_hash.is_none())
            || (r.state.terminal() && r.model_in_flight)
        {
            return Err(JournalError::Integrity);
        }
        verify_record(&r, records.last(), &mut evidence)?;
        previous = frame.checksum;
        records.push(r);
    }
    let last = records.last().cloned().ok_or(JournalError::Integrity)?;
    let effective_state = if last.state.terminal() {
        last.state
    } else {
        State::Interrupted
    };
    let requires_reconciliation = last.uncertain.is_some();
    let usage_known = last.usage_known && !last.model_in_flight;
    Ok(Recovery {
        records,
        last,
        effective_state,
        requires_reconciliation,
        usage_known,
    })
}
