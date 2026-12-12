//! F14 isolated host-side contract. Not an SDK wire format or authorization layer.
//! No process, credentials, payloads, native IDs or provider calls are retained.
use crate::{
    AccountSnapshot, Billing, Binding, Failure, Mode, Negotiated, ThreadBinding, UsageReport,
};
use ai_domain::{EvidenceId, Id, RunId, Support};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Worker {}
pub type WorkerRef = Id<Worker>;
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum NativeSession {}
pub type SessionRef = Id<NativeSession>;
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Policy {}
pub type PolicyRef = Id<Policy>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Identity,
    Unsupported,
    State,
    Correlation,
    Sequence,
    Limit,
    Expired,
    Permission,
    Usage,
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "claude lab rejected: {self:?}")
    }
}
impl std::error::Error for Error {}

/// The host must authenticate the worker and bind its provider, account and epoch.
/// These references are not SDK IDs or credentials.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Correlation {
    pub worker: WorkerRef,
    pub run: RunId,
}

/// A previously verified native session mapping, scoped to the exact F12 thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumeRef {
    pub thread: ThreadBinding,
    pub session: SessionRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Completed,
    Cancelled,
    Failed(Failure),
    Unknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Starting,
    Running,
    CancelRequested,
    Finished(Outcome),
}

/// Only host-reviewed evidence and fingerprints, never raw arguments or tokens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Challenge {
    pub correlation: Correlation,
    pub session: SessionRef,
    pub sequence: u64,
    pub policy: PolicyRef,
    pub input_sha256: [u8; 32],
    pub preview: EvidenceId,
    pub expires_at_ms: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Deny,
    AllowReviewed,
}

/// Typed observations after a future version-pinned SDK decoder. Unknown native
/// messages are not evidence of completion or authorization.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventKind {
    Init(SessionRef),
    Text(EvidenceId),
    Tool(EvidenceId),
    PublicSummary(EvidenceId),
    Unknown,
    Permission(Challenge),
    Usage(UsageReport),
    Result(Outcome),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub correlation: Correlation,
    pub sequence: u64,
    pub session: SessionRef,
    pub kind: EventKind,
}

const MAX_EVENTS: u64 = 65_536;

/// Single SDK query per instance. No implicit retry, provider switch or automatic
/// permission. Host owns process lifetime, decoder, authorization and durable IDs.
pub struct Query {
    correlation: Correlation,
    thread: ThreadBinding,
    session: Option<SessionRef>,
    phase: Phase,
    last_sequence: u64,
    pending: Option<Challenge>,
    last_usage: Option<UsageReport>,
}
impl Query {
    pub fn new(
        correlation: Correlation,
        thread: ThreadBinding,
        resume: Option<ResumeRef>,
        profile: &AccountSnapshot,
        negotiated: &Negotiated,
        now_ms: u64,
    ) -> Result<Self, Error> {
        let binding = thread.binding();
        binding
            .revalidate(profile, negotiated, now_ms)
            .map_err(|_| Error::Identity)?;
        // Conservative lab subset: API billing only. Not a claim that every API
        // account is authorized or that other surfaces are prohibited by Anthropic.
        if binding.selection().mode != Mode::NativeAgent || binding.billing() != Billing::Api {
            return Err(Error::Unsupported);
        }
        let session = match resume {
            Some(r) => {
                if binding.capabilities().resume != Support::Supported {
                    return Err(Error::Unsupported);
                }
                if r.thread != thread {
                    return Err(Error::Identity);
                }
                Some(r.session)
            }
            None => None,
        };
        Ok(Self {
            correlation,
            thread,
            session,
            phase: Phase::Starting,
            last_sequence: 0,
            pending: None,
            last_usage: None,
        })
    }
    pub fn binding(&self) -> &Binding {
        self.thread.binding()
    }
    pub fn phase(&self) -> Phase {
        self.phase
    }
    pub fn session(&self) -> Option<&SessionRef> {
        self.session.as_ref()
    }
    pub fn last_sequence(&self) -> u64 {
        self.last_sequence
    }
    pub fn last_usage(&self) -> Option<&UsageReport> {
        self.last_usage.as_ref()
    }
    pub fn pending(&self) -> Option<&Challenge> {
        self.pending.as_ref()
    }

    /// Ingress is ordered by the host. A rejected event does not advance state;
    /// the supervisor must stop/reconcile on invalid or unsupported ordering.
    pub fn accept(&mut self, event: Event, now_ms: u64) -> Result<(), Error> {
        if event.correlation != self.correlation {
            return Err(Error::Correlation);
        }
        if matches!(self.phase, Phase::Finished(_)) {
            return Err(Error::State);
        }
        if event.sequence != self.last_sequence + 1 {
            return Err(Error::Sequence);
        }
        if event.sequence > MAX_EVENTS {
            return Err(Error::Limit);
        }
        if self.session.as_ref().is_some_and(|s| s != &event.session) {
            return Err(Error::Correlation);
        }
        match event.kind {
            EventKind::Init(session) => {
                if self.phase != Phase::Starting {
                    return Err(Error::State);
                }
                if session != event.session {
                    return Err(Error::Correlation);
                }
                self.session = Some(session);
                self.phase = Phase::Running;
            }
            EventKind::Permission(challenge) => {
                if self.phase != Phase::Running || self.pending.is_some() {
                    return Err(Error::State);
                }
                if self.binding().capabilities().permissions != Support::Supported {
                    return Err(Error::Unsupported);
                }
                if challenge.correlation != self.correlation
                    || challenge.sequence != event.sequence
                    || challenge.session != event.session
                {
                    return Err(Error::Correlation);
                }
                if now_ms >= challenge.expires_at_ms {
                    return Err(Error::Expired);
                }
                self.pending = Some(challenge);
            }
            EventKind::Usage(report) => {
                if self.phase == Phase::Starting {
                    return Err(Error::State);
                }
                if self.binding().capabilities().token_usage != Support::Supported {
                    return Err(Error::Unsupported);
                }
                if report.billing != self.binding().billing() {
                    return Err(Error::Usage);
                }
                self.last_usage = Some(report);
            }
            EventKind::Result(outcome) => {
                if self.phase == Phase::Starting || self.pending.is_some() {
                    return Err(Error::State);
                }
                self.phase = Phase::Finished(outcome);
            }
            EventKind::Text(_)
            | EventKind::Tool(_)
            | EventKind::PublicSummary(_)
            | EventKind::Unknown => {
                if self.phase == Phase::Starting {
                    return Err(Error::State);
                }
            }
        }
        self.last_sequence = event.sequence;
        Ok(())
    }

    /// Exact, single-use callback decision. A future host must authenticate the
    /// reviewer, verify the preview and digest, enforce broker policy and apply
    /// the callback atomically with revocation. This is not a permission grant.
    pub fn decide(
        &mut self,
        challenge: &Challenge,
        decision: Decision,
        current_policy: &PolicyRef,
        profile: &AccountSnapshot,
        negotiated: &Negotiated,
        now_ms: u64,
    ) -> Result<(), Error> {
        if self.phase != Phase::Running {
            return Err(Error::State);
        }
        if self.pending.as_ref() != Some(challenge) {
            return Err(Error::Correlation);
        }
        if decision == Decision::AllowReviewed {
            if now_ms >= challenge.expires_at_ms {
                return Err(Error::Expired);
            }
            if current_policy != &challenge.policy {
                return Err(Error::Permission);
            }
            self.binding()
                .revalidate(profile, negotiated, now_ms)
                .map_err(|_| Error::Identity)?;
        } else if profile.key != self.binding().selection().account
            || profile.scope != self.binding().selection().scope
        {
            return Err(Error::Identity);
        }
        self.pending = None;
        Ok(())
    }

    /// Cancellation is requested, not confirmed. Abandon any pending approval;
    /// the supervisor must deny/abort the callback and stop the actual query.
    pub fn request_cancel(&mut self, profile: &AccountSnapshot) -> Result<(), Error> {
        if profile.key != self.binding().selection().account
            || profile.scope != self.binding().selection().scope
        {
            return Err(Error::Identity);
        }
        if self.phase != Phase::Running {
            return Err(Error::State);
        }
        if self.binding().capabilities().cancellation != Support::Supported {
            return Err(Error::Unsupported);
        }
        self.pending = None;
        self.phase = Phase::CancelRequested;
        Ok(())
    }

    /// EOF/process loss is not a successful result, nor proof of cancellation.
    pub fn disconnect(&mut self) {
        if !matches!(self.phase, Phase::Finished(_)) {
            self.phase = Phase::Finished(Outcome::Unknown);
        }
        self.pending = None;
    }
}

pub mod manual;
