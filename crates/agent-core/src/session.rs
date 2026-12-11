//! Host-driven integration of the reviewed harness. No network, tokenizer,
//! OS executor, or durable journal is implemented here.
use crate::resilience::{
    Artifact, CallBinding, Effect, FinalReview, Next, Receipt, ReviewPolicy, TransientClass,
};
use crate::tools::{MAX_WIRE_BYTES, ToolCall};
use crate::{Error, Failure, Harness, Proposal, Revision, Ticket, Turn, Usage};
use ai_domain::{EvidenceId, RunState};
use ai_tool_broker::{Approval, Decision, Policy};

const MAX_DELTAS: u32 = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputKind {
    Final,
    Tool,
}

struct Stream {
    turn: Turn,
    kind: Option<OutputKind>,
    next: u32,
    text: String,
}

#[derive(Debug)]
pub struct Dispatch {
    pub binding: CallBinding,
    pub call: ToolCall,
    pub profile: Option<crate::profiles::Profile>,
}

/// Only a trusted host adapter may construct these from observed effects.
/// Model bytes never supply a receipt or authorization.
pub enum ToolOutput {
    Read(Vec<u8>),
    Search(Vec<u8>),
    Replace {
        before: Vec<u8>,
        after: Vec<u8>,
    },
    Create {
        prior_absent: bool,
        after: Vec<u8>,
    },
    Command {
        profile_fingerprint: [u8; 32],
        exit_code: i32,
        report: Vec<u8>,
    },
    GitInspect {
        profile_fingerprint: [u8; 32],
        report: Vec<u8>,
    },
    GitMutation {
        profile_fingerprint: [u8; 32],
        report: Vec<u8>,
    },
    Test {
        profile: String,
        exit_code: i32,
        report: Vec<u8>,
    },
    TransientNoEffect(TransientClass),
    Ambiguous,
}

#[derive(Debug)]
pub enum Feedback {
    Read(Vec<u8>),
    Search(Vec<u8>),
    Replaced,
    Created,
    CommandCompleted(Vec<u8>),
    GitInspected(Vec<u8>),
    GitMutated(Vec<u8>),
    TestPassed(Vec<u8>),
    ReplanRead(TransientClass),
}

/// Reference and bytes travel together. The consumer must treat all content
/// as untrusted data and enforce its own tokenizer and context bounds.
#[derive(Debug)]
pub struct ToolFeedback {
    pub binding: CallBinding,
    pub evidence: EvidenceId,
    pub revision: Revision,
    pub output: Feedback,
}

pub struct ModelInput {
    pub turn: Turn,
    pub feedback: Option<ToolFeedback>,
}

/// Owns the sole streaming buffer and correlation ticket; no mutable bypass
/// to the harness. Pause is cooperative, only between turns, and does not
/// suspend the deadline. A process supervisor must enforce physical cancellation.
pub struct Session {
    harness: Harness,
    stream: Option<Stream>,
    ticket: Option<Ticket>,
    feedback: Option<ToolFeedback>,
    paused: bool,
}

impl Session {
    pub fn new(mut harness: Harness, review: ReviewPolicy, elapsed_ms: u64) -> Result<Self, Error> {
        harness.enable_review(review)?;
        harness.prepare(elapsed_ms)?;
        Ok(Self {
            harness,
            stream: None,
            ticket: None,
            feedback: None,
            paused: false,
        })
    }

    pub fn harness(&self) -> &Harness {
        &self.harness
    }
    pub fn is_paused(&self) -> bool {
        self.paused
    }
    pub(crate) fn feedback(&self) -> Option<&ToolFeedback> {
        self.feedback.as_ref()
    }
    pub(crate) fn final_candidate(&self) -> Option<&str> {
        let stream = self.stream.as_ref()?;
        (stream.kind == Some(OutputKind::Final)).then_some(stream.text.as_str())
    }

    fn clear(&mut self) {
        self.stream = None;
        self.ticket = None;
        self.feedback = None;
        self.paused = false;
    }

    pub fn tick(&mut self, elapsed_ms: u64) -> Result<(), Error> {
        let result = self.harness.tick(elapsed_ms);
        if self.harness.terminal() {
            self.clear();
        }
        result
    }

    pub(crate) fn fail(&mut self, failure: Failure) -> Error {
        let error = self.harness.stop(failure);
        self.clear();
        error
    }

    pub fn pause(&mut self, elapsed_ms: u64) -> Result<(), Error> {
        self.tick(elapsed_ms)?;
        if self.paused || self.harness.state() != RunState::Model || self.stream.is_some() {
            return Err(Error::State);
        }
        self.paused = true;
        Ok(())
    }

    pub fn resume(&mut self, elapsed_ms: u64) -> Result<(), Error> {
        self.tick(elapsed_ms)?;
        if !self.paused {
            return Err(Error::State);
        }
        self.paused = false;
        Ok(())
    }

    pub fn begin_model(
        &mut self,
        elapsed_ms: u64,
        prompt_tokens: u64,
        max_output: u64,
    ) -> Result<ModelInput, Error> {
        self.tick(elapsed_ms)?;
        if self.paused || self.stream.is_some() {
            return Err(Error::State);
        }
        let turn = match self
            .harness
            .begin_model(elapsed_ms, prompt_tokens, max_output)
        {
            Ok(turn) => turn,
            Err(error) => {
                if self.harness.terminal() {
                    self.clear();
                }
                return Err(error);
            }
        };
        self.stream = Some(Stream {
            turn,
            kind: None,
            next: 0,
            text: String::new(),
        });
        Ok(ModelInput {
            turn,
            feedback: self.feedback.take(),
        })
    }

    /// The provider adapter must decode UTF-8 first. Sequence starts at zero;
    /// mixed output channels, gaps, replays and oversized outputs fail closed.
    pub fn delta(
        &mut self,
        elapsed_ms: u64,
        turn_id: u32,
        sequence: u32,
        kind: OutputKind,
        chunk: &str,
    ) -> Result<(), Error> {
        self.tick(elapsed_ms)?;
        let stream = self.stream.as_ref().ok_or(Error::State)?;
        if stream.turn.id != turn_id {
            return Err(Error::Stale);
        }
        if sequence != stream.next
            || sequence >= MAX_DELTAS
            || chunk.is_empty()
            || chunk.contains('\0')
            || stream.kind.is_some_and(|k| k != kind)
            || chunk.len() > MAX_WIRE_BYTES - stream.text.len()
        {
            return Err(self.fail(Failure::InvalidText));
        }
        let stream = self.stream.as_mut().ok_or(Error::State)?;
        stream.kind = Some(kind);
        stream.next += 1;
        stream.text.push_str(chunk);
        Ok(())
    }

    /// End-of-stream is explicit. Only the trusted host supplies final review.
    /// No partial tool call can reach the policy broker.
    pub fn finish_model(
        &mut self,
        elapsed_ms: u64,
        turn_id: u32,
        usage: Option<Usage>,
        review: Option<&FinalReview>,
    ) -> Result<(), Error> {
        self.tick(elapsed_ms)?;
        if self.stream.as_ref().ok_or(Error::State)?.turn.id != turn_id {
            return Err(Error::Stale);
        }
        let stream = self.stream.take().ok_or(Error::State)?;
        let proposal = match (stream.kind, review) {
            (Some(OutputKind::Tool), None) => Proposal::Tool(&stream.text),
            (Some(OutputKind::Final), Some(review)) => Proposal::ReviewedFinal {
                text: &stream.text,
                review,
            },
            (Some(OutputKind::Final), None) => return Err(self.fail(Failure::VerificationRequired)),
            _ => return Err(self.fail(Failure::InvalidText)),
        };
        let result = self
            .harness
            .submit_model(elapsed_ms, turn_id, usage, proposal);
        if self.harness.terminal() {
            self.clear();
        }
        result
    }

    pub fn evaluate(&mut self, elapsed_ms: u64, policy: &Policy) -> Result<Decision, Error> {
        self.tick(elapsed_ms)?;
        self.harness.evaluate(elapsed_ms, policy)
    }

    /// Dispatch is returned once after re-evaluating the live policy.
    /// It is not an OS grant; effect execution must enforce F04/F05.
    pub fn authorize(
        &mut self,
        elapsed_ms: u64,
        now_ms: u64,
        policy: &Policy,
        approval: Option<Approval>,
    ) -> Result<Dispatch, Error> {
        self.tick(elapsed_ms)?;
        if self.ticket.is_some() {
            return Err(Error::State);
        }
        let call = self.harness.pending().ok_or(Error::State)?.0.clone();
        let binding = self.harness.call_binding().ok_or(Error::State)?;
        let profile = self.harness.pending_profile().cloned();
        let ticket = self
            .harness
            .authorize(elapsed_ms, now_ms, policy, approval)?;
        self.ticket = Some(ticket);
        Ok(Dispatch {
            binding,
            call,
            profile,
        })
    }

    pub fn complete_tool(
        &mut self,
        elapsed_ms: u64,
        binding: CallBinding,
        revision: Revision,
        evidence: EvidenceId,
        output: ToolOutput,
    ) -> Result<Next, Error> {
        self.tick(elapsed_ms)?;
        if self.harness.state() != RunState::RunningTool || self.ticket.is_none() {
            return Err(Error::State);
        }
        if self.harness.call_binding().as_ref() != Some(&binding) {
            return Err(Error::Stale);
        }
        let (effect, feedback) = match make_effect(output) {
            Ok(value) => value,
            Err(_) => return Err(self.fail(Failure::InvalidEvidence)),
        };
        let ticket = self.ticket.take().ok_or(Error::State)?;
        let receipt = Receipt {
            binding: binding.clone(),
            observed_revision: revision,
            evidence: evidence.clone(),
            effect,
        };
        let result = self.harness.observe_receipt(elapsed_ms, ticket, receipt);
        match result {
            Ok(next) => {
                let Some(output) = feedback else {
                    return Err(self.fail(Failure::InvalidEvidence));
                };
                self.feedback = Some(ToolFeedback {
                    binding,
                    evidence,
                    revision,
                    output,
                });
                Ok(next)
            }
            Err(error) => {
                // Unexpected correlation failures cannot strand a consumed ticket.
                if !self.harness.terminal() {
                    return Err(self.fail(Failure::InvalidEvidence));
                }
                self.clear();
                Err(error)
            }
        }
    }

    pub fn reconcile_terminal(
        &mut self,
        resolution: crate::resilience::Reconciliation,
        confirmed: bool,
    ) -> Result<(), Error> {
        self.harness.reconcile_terminal(resolution, confirmed)
    }

    pub fn cancel(&mut self, elapsed_ms: u64) -> Result<(), Error> {
        self.harness.cancel(elapsed_ms)?;
        self.clear();
        Ok(())
    }

    pub fn interrupt(&mut self, elapsed_ms: u64) -> Result<(), Error> {
        self.harness.interrupt(elapsed_ms)?;
        self.clear();
        Ok(())
    }
}

fn make_effect(output: ToolOutput) -> Result<(Effect, Option<Feedback>), Error> {
    Ok(match output {
        ToolOutput::Read(bytes) => (
            Effect::Read(Artifact::from_bytes(&bytes)?),
            Some(Feedback::Read(bytes)),
        ),
        ToolOutput::Search(bytes) => (
            Effect::Search(Artifact::from_bytes(&bytes)?),
            Some(Feedback::Search(bytes)),
        ),
        ToolOutput::Replace { before, after } => (
            Effect::Replace {
                before: Artifact::from_bytes(&before)?,
                after: Artifact::from_bytes(&after)?,
            },
            Some(Feedback::Replaced),
        ),
        ToolOutput::Create {
            prior_absent,
            after,
        } => (
            Effect::Create {
                prior_absent,
                after: Artifact::from_bytes(&after)?,
            },
            Some(Feedback::Created),
        ),
        ToolOutput::Command {
            profile_fingerprint,
            exit_code,
            report,
        } => (
            Effect::Command {
                profile_fingerprint,
                exit_code,
                report: Artifact::from_bytes(&report)?,
            },
            Some(Feedback::CommandCompleted(report)),
        ),
        ToolOutput::GitInspect {
            profile_fingerprint,
            report,
        } => (
            Effect::GitInspect {
                profile_fingerprint,
                report: Artifact::from_bytes(&report)?,
            },
            Some(Feedback::GitInspected(report)),
        ),
        ToolOutput::GitMutation {
            profile_fingerprint,
            report,
        } => (
            Effect::GitMutation {
                profile_fingerprint,
                report: Artifact::from_bytes(&report)?,
            },
            Some(Feedback::GitMutated(report)),
        ),
        ToolOutput::Test {
            profile,
            exit_code,
            report,
        } => {
            if profile.len() > 128 {
                return Err(Error::Configuration);
            }
            (
                Effect::Test {
                    profile,
                    exit_code,
                    report: Artifact::from_bytes(&report)?,
                },
                Some(Feedback::TestPassed(report)),
            )
        }
        ToolOutput::TransientNoEffect(class) => (
            Effect::TransientNoEffect(class),
            Some(Feedback::ReplanRead(class)),
        ),
        ToolOutput::Ambiguous => (Effect::Ambiguous, None),
    })
}
