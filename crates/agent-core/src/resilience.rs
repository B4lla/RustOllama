//! Opt-in F06a host-side receipts, bounded recovery and final evidence review.
//! This is an in-memory deterministic contract, not a verifier of OS effects,
//! an authenticated journal, a runtime, or a semantic fact checker.
use super::{Error, Failure, Harness, Observation, Outcome, Revision, Ticket};
use crate::tools::{ToolCall, ToolKind, digest};
use ai_domain::{EvidenceId, RunId, RunState};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_ARTIFACT_BYTES: usize = 1024 * 1024;
const MAX_CLAIMS: usize = 128;
const MAX_CLAIM_REFS: usize = 16;

#[derive(Debug, Clone)]
pub struct ReviewPolicy {
    /// Total additional transient failures allowed in the run; at most
    /// two per identical normalized call and revision.
    pub retry_budget: u32,
    /// Repetitions of a result cycle of length 1..=4 before stopping.
    pub cycle_repeats: usize,
    /// Every required profile must pass at the final revision.
    pub required_profiles: BTreeSet<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Artifact {
    sha256: [u8; 32],
    bytes: usize,
}
impl Artifact {
    /// Hash the actual supplied bytes. No result body is retained here.
    /// The caller still needs a trusted source and independent read permission.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_ARTIFACT_BYTES {
            return Err(Error::Configuration);
        }
        Ok(Self {
            sha256: digest(bytes),
            bytes: bytes.len(),
        })
    }
    pub fn sha256(&self) -> [u8; 32] {
        self.sha256
    }
    pub fn bytes(&self) -> usize {
        self.bytes
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransientClass {
    Busy,
    TemporarilyUnavailable,
    ReadTimeoutBeforeResult,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    Read(Artifact),
    Search(Artifact),
    /// Hash of actual pre-write bytes and actual post-write bytes.
    Replace {
        before: Artifact,
        after: Artifact,
    },
    Test {
        profile: String,
        exit_code: i32,
        report: Artifact,
    },
    Create {
        prior_absent: bool,
        after: Artifact,
    },
    Command {
        profile_fingerprint: [u8; 32],
        exit_code: i32,
        report: Artifact,
    },
    GitInspect {
        profile_fingerprint: [u8; 32],
        report: Artifact,
    },
    GitMutation {
        profile_fingerprint: [u8; 32],
        report: Artifact,
    },
    /// Trusted adapter has established no effect. Only read/search can
    /// continue; this is never accepted as a successful observation.
    TransientNoEffect(TransientClass),
    Ambiguous,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallBinding {
    pub run: RunId,
    pub call_id: u32,
    pub revision: Revision,
    pub request_fingerprint: [u8; 32],
    pub kind: ToolKind,
}
#[derive(Debug)]
pub struct Receipt {
    pub binding: CallBinding,
    pub observed_revision: Revision,
    pub evidence: EvidenceId,
    pub effect: Effect,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReceiptState {
    Success,
    Transient,
    RetryExhausted,
    FailedTest,
    FailedCommand,
    Ambiguous,
}
#[derive(Debug, Clone)]
pub struct ReceiptRecord {
    pub binding: CallBinding,
    pub observed_revision: Revision,
    pub evidence: EvidenceId,
    pub effect: Effect,
    pub state: ReceiptState,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    Continue,
    ReplanRead,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Disposition {
    ConfirmedNoEffect,
    ConfirmedEffect,
    StillUnknown,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reconciliation {
    pub binding: CallBinding,
    pub disposition: Disposition,
    pub evidence: EvidenceId,
    pub observed_revision: Revision,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaimKind {
    Fact,
    Inference,
    Proposal,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claim {
    /// Exact byte interval in the final UTF-8 response.
    pub start: usize,
    pub end: usize,
    pub kind: ClaimKind,
    pub evidence: Vec<EvidenceId>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinalReview {
    pub text_sha256: [u8; 32],
    pub revision: Revision,
    pub claims: Vec<Claim>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct Signature {
    revision: Revision,
    args: [u8; 32],
    result: [u8; 32],
}
pub(crate) struct ReviewState {
    policy: ReviewPolicy,
    records: Vec<ReceiptRecord>,
    used: BTreeSet<String>,
    retries: BTreeMap<(Revision, [u8; 32]), u32>,
    retry_count: u32,
    history: Vec<Signature>,
    tests: BTreeMap<String, Revision>,
    pub(crate) unresolved: Option<CallBinding>,
    resolutions: Vec<Reconciliation>,
    final_review: Option<FinalReview>,
}
impl ReviewState {
    fn new(policy: ReviewPolicy) -> Self {
        Self {
            policy,
            records: Vec::new(),
            used: BTreeSet::new(),
            retries: BTreeMap::new(),
            retry_count: 0,
            history: Vec::new(),
            tests: BTreeMap::new(),
            unresolved: None,
            resolutions: Vec::new(),
            final_review: None,
        }
    }
    fn record(&mut self, receipt: Receipt, state: ReceiptState) {
        self.used.insert(receipt.evidence.as_str().to_owned());
        self.records.push(ReceiptRecord {
            binding: receipt.binding,
            observed_revision: receipt.observed_revision,
            evidence: receipt.evidence,
            effect: receipt.effect,
            state,
        });
    }
    fn retry(&mut self, key: (Revision, [u8; 32])) -> bool {
        let count = self.retries.entry(key).or_default();
        if *count >= 2 || self.retry_count >= self.policy.retry_budget {
            return false;
        }
        *count += 1;
        self.retry_count += 1;
        true
    }
    fn cycle(&mut self, sig: Signature) -> bool {
        self.history.push(sig);
        // Keep only the longest possible suffix needed for detection.
        let cap = self.policy.cycle_repeats * 4;
        if self.history.len() > cap {
            self.history.remove(0);
        }
        let repeats = self.policy.cycle_repeats;
        for width in 1..=4 {
            let count = width * repeats;
            if self.history.len() < count {
                continue;
            }
            let tail = &self.history[self.history.len() - count..];
            let first = &tail[..width];
            if tail.chunks_exact(width).all(|part| part == first) {
                return true;
            }
        }
        false
    }
}

impl Harness {
    /// Must be set before prepare; existing legacy test drivers remain
    /// compatible. A verified run cannot use legacy observe/Final.
    pub fn enable_review(&mut self, policy: ReviewPolicy) -> Result<(), Error> {
        if self.state != RunState::Queued
            || self.review.is_some()
            || self.elapsed != 0
            || policy.retry_budget > 16
            || !(2..=4).contains(&policy.cycle_repeats)
            || policy
                .required_profiles
                .iter()
                .any(|p| !self.test_profiles.contains(p))
            || (!policy.required_profiles.is_empty() && !self.enabled.contains(&ToolKind::Test))
        {
            return Err(Error::Configuration);
        }
        self.review = Some(ReviewState::new(policy));
        Ok(())
    }
    pub fn receipts(&self) -> &[ReceiptRecord] {
        self.review.as_ref().map_or(&[], |r| r.records.as_slice())
    }
    pub fn final_review(&self) -> Option<&FinalReview> {
        self.review.as_ref()?.final_review.as_ref()
    }
    pub fn unresolved_call(&self) -> Option<&CallBinding> {
        self.review.as_ref()?.unresolved.as_ref()
    }
    pub fn reconciliations(&self) -> &[Reconciliation] {
        self.review
            .as_ref()
            .map_or(&[], |r| r.resolutions.as_slice())
    }
    /// Metadata for a trusted adapter, not authorization or executable args.
    pub fn call_binding(&self) -> Option<CallBinding> {
        let p = self.pending.as_ref()?;
        Some(CallBinding {
            run: self.run.clone(),
            call_id: p.id,
            revision: self.revision,
            request_fingerprint: p.request.fingerprint,
            kind: p.call.kind(),
        })
    }
    pub(crate) fn remember_unresolved(&mut self) {
        let binding = self.call_binding();
        if let Some(review) = self.review.as_mut() {
            review.unresolved = binding;
        }
    }
    fn stop_known_read_failure(&mut self) -> Error {
        let error = self.stop(Failure::ToolFailed);
        self.reconcile = false;
        if let Some(review) = self.review.as_mut() {
            review.unresolved = None;
        }
        error
    }
    /// Correlate a host receipt with the exact current authorized call.
    /// No receipt is accepted from a model proposal. The host must enforce
    /// actual artifact provenance, isolation, and revision integrity.
    pub fn observe_receipt(
        &mut self,
        elapsed_ms: u64,
        ticket: Ticket,
        receipt: Receipt,
    ) -> Result<Next, Error> {
        self.clock(elapsed_ms)?;
        if self.review.is_none() || self.state != RunState::RunningTool {
            return Err(Error::State);
        }
        let binding = self.call_binding().ok_or(Error::State)?;
        if ticket.run != binding.run
            || ticket.id != binding.call_id
            || ticket.revision != binding.revision
            || receipt.binding != binding
        {
            return Err(Error::Stale);
        }
        if self
            .review
            .as_ref()
            .ok_or(Error::State)?
            .used
            .contains(receipt.evidence.as_str())
        {
            return Err(self.stop(Failure::InvalidEvidence));
        }
        let call = &self.pending.as_ref().ok_or(Error::State)?.call;
        let args = call.fingerprint().map_err(|_| Error::State)?;
        let current = binding.revision;
        let observed = receipt.observed_revision;
        let evidence = receipt.evidence.clone();
        let kind = binding.kind;
        // Ambiguity never authorizes a retry, even for a nominal read.
        if receipt.effect == Effect::Ambiguous {
            self.review
                .as_mut()
                .ok_or(Error::State)?
                .record(receipt, ReceiptState::Ambiguous);
            return Err(self.stop(Failure::ToolFailed));
        }
        if matches!(receipt.effect, Effect::TransientNoEffect(_)) {
            if observed != current || !matches!(kind, ToolKind::Read | ToolKind::Search) {
                return Err(self.stop(Failure::InvalidEvidence));
            }
            let review = self.review.as_mut().ok_or(Error::State)?;
            let again = review.retry((current, args));
            review.record(
                receipt,
                if again {
                    ReceiptState::Transient
                } else {
                    ReceiptState::RetryExhausted
                },
            );
            if !again {
                return Err(self.stop_known_read_failure());
            }
            // No automatic re-dispatch; next model turn uses its remaining
            // budget and each fresh tool call must pass broker authorization.
            self.finish_tool(
                crate::tool_lifecycle::ToolStatus::Failed,
                Some(Failure::ToolFailed),
                None,
            );
            self.pending = None;
            self.transition(RunState::Model, None);
            return Ok(Next::ReplanRead);
        }
        let mut signature = None;
        let mut passed_profile = None;
        match (call, &receipt.effect) {
            (ToolCall::Read(_), Effect::Read(a)) | (ToolCall::Search(_), Effect::Search(a))
                if observed == current =>
            {
                signature = Some(Signature {
                    revision: current,
                    args,
                    result: a.sha256,
                });
            }
            (ToolCall::Replace(a), Effect::Replace { before, after }) => {
                if observed == current
                    || before.sha256 == after.sha256
                    || hex(before.sha256) != a.expected_sha256
                    || after.sha256 != digest(a.content.as_bytes())
                    || after.bytes != a.content.len()
                {
                    return Err(self.stop(Failure::InvalidEvidence));
                }
            }
            (
                ToolCall::Create(a),
                Effect::Create {
                    prior_absent,
                    after,
                },
            ) => {
                if !*prior_absent
                    || observed == current
                    || after.sha256 != digest(a.content.as_bytes())
                    || after.bytes != a.content.len()
                {
                    return Err(self.stop(Failure::InvalidEvidence));
                }
            }
            (
                ToolCall::Command(_),
                Effect::Command {
                    profile_fingerprint,
                    exit_code,
                    ..
                },
            ) => {
                if self.pending_profile().map(|p| p.fingerprint) != Some(*profile_fingerprint) {
                    return Err(self.stop(Failure::InvalidEvidence));
                }
                if *exit_code != 0 {
                    self.review
                        .as_mut()
                        .ok_or(Error::State)?
                        .record(receipt, ReceiptState::FailedCommand);
                    return Err(self.stop(Failure::ToolFailed));
                }
                // A successful command can change the workspace even if its
                // adapter reports the same revision. Invalidate previous tests.
            }
            (
                ToolCall::GitInspect(_),
                Effect::GitInspect {
                    profile_fingerprint,
                    report,
                },
            ) => {
                if observed != current
                    || self.pending_profile().map(|p| p.fingerprint) != Some(*profile_fingerprint)
                {
                    return Err(self.stop(Failure::InvalidEvidence));
                }
                signature = Some(Signature {
                    revision: current,
                    args,
                    result: report.sha256,
                });
            }
            (
                ToolCall::GitMutation(_),
                Effect::GitMutation {
                    profile_fingerprint,
                    ..
                },
            ) => {
                if observed == current
                    || self.pending_profile().map(|p| p.fingerprint) != Some(*profile_fingerprint)
                {
                    return Err(self.stop(Failure::InvalidEvidence));
                }
            }
            (
                ToolCall::Test(a),
                Effect::Test {
                    profile, exit_code, ..
                },
            ) if observed == current && profile == &a.profile => {
                if *exit_code != 0 {
                    self.review
                        .as_mut()
                        .ok_or(Error::State)?
                        .record(receipt, ReceiptState::FailedTest);
                    // Tests may mutate files/processes despite a nonzero exit.
                    return Err(self.stop(Failure::ToolFailed));
                }
                passed_profile = Some(profile.clone());
            }
            _ => return Err(self.stop(Failure::InvalidEvidence)),
        }
        self.observe_inner(
            elapsed_ms,
            ticket,
            Observation {
                outcome: Outcome::Success,
                revision: observed,
                evidence: Some(evidence),
            },
        )?;
        let review = self.review.as_mut().ok_or(Error::State)?;
        review.record(receipt, ReceiptState::Success);
        if kind.invalidates_tests() {
            review.tests.clear();
            review.history.clear();
        }
        if let Some(profile) = passed_profile {
            review.tests.insert(profile, observed);
        }
        if let Some(sig) = signature {
            if review.cycle(sig) {
                return Err(self.stop(Failure::Loop));
            }
        }
        Ok(Next::Continue)
    }
    /// Mark loss of host/runtime connection. Terminal, with no replay.
    pub fn interrupt(&mut self, elapsed_ms: u64) -> Result<(), Error> {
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
        self.finish_tool(crate::tool_lifecycle::ToolStatus::Cancelled, None, None);
        self.pending = None;
        self.questions.set_now(elapsed_ms);
        self.questions.abandon(crate::questions::Status::Cancelled);
        self.transition(RunState::Interrupted, None);
        Ok(())
    }
    /// Attach explicit host evidence to an uncertain terminal call. Neither
    /// changes run success nor reopens it. No proof of effect is inferred from
    /// a timeout, response absence, or model claim. Persistence is external.
    pub fn reconcile_terminal(
        &mut self,
        resolution: Reconciliation,
        confirmed: bool,
    ) -> Result<(), Error> {
        if !self.terminal() || !self.reconcile || !confirmed {
            return Err(Error::State);
        }
        let review = self.review.as_mut().ok_or(Error::State)?;
        if review.unresolved.as_ref() != Some(&resolution.binding) {
            return Err(Error::Stale);
        }
        if review.used.contains(resolution.evidence.as_str())
            || (resolution.disposition == Disposition::ConfirmedNoEffect
                && resolution.observed_revision != resolution.binding.revision)
        {
            return Err(Error::Configuration);
        }
        // Keep bounded audit metadata; do not allow unbounded polling records.
        if review.resolutions.len() >= 16 {
            return Err(Error::Configuration);
        }
        let resolved = resolution.disposition != Disposition::StillUnknown;
        review.used.insert(resolution.evidence.as_str().to_owned());
        review.resolutions.push(resolution);
        if resolved {
            review.unresolved = None;
            self.reconcile = false;
        }
        Ok(())
    }
    pub(crate) fn check_final_review(&self, text: &str, final_review: &FinalReview) -> bool {
        let Some(review) = self.review.as_ref() else {
            return false;
        };
        if final_review.revision != self.revision
            || final_review.text_sha256 != digest(text.as_bytes())
            || final_review.claims.is_empty()
            || final_review.claims.len() > MAX_CLAIMS
            || review
                .policy
                .required_profiles
                .iter()
                .any(|p| review.tests.get(p) != Some(&self.revision))
        {
            return false;
        }
        // A command may have external effects even when its workspace revision
        // is unchanged. Earlier receipts are not current final evidence.
        let first = review
            .records
            .iter()
            .rposition(|r| r.state == ReceiptState::Success && r.binding.kind.invalidates_tests())
            .unwrap_or(0);
        let mut end = 0;
        for claim in &final_review.claims {
            if claim.start != end
                || claim.start >= claim.end
                || text.get(claim.start..claim.end).is_none()
                || claim.evidence.len() > MAX_CLAIM_REFS
                || (claim.kind == ClaimKind::Fact && claim.evidence.is_empty())
            {
                return false;
            }
            let mut seen = BTreeSet::new();
            for id in &claim.evidence {
                if !seen.insert(id.as_str())
                    || !review.records[first..].iter().any(|r| {
                        r.evidence == *id
                            && r.state == ReceiptState::Success
                            && r.observed_revision == self.revision
                    })
                {
                    return false;
                }
            }
            end = claim.end;
        }
        end == text.len()
    }
    pub(crate) fn store_final_review(&mut self, review: FinalReview) {
        if let Some(state) = self.review.as_mut() {
            state.final_review = Some(review);
        }
    }
}
fn hex(bytes: [u8; 32]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(64);
    for b in bytes {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}
