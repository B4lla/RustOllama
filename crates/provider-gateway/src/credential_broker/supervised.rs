//! Split-phase local supervision. Launch callbacks must register the exact
//! grant with a trusted supervisor and return promptly; they MUST NOT wait
//! for network/process completion. The supervisor owns the actual execution,
//! process tree, deadlines, cancellation, private credential lifetime and
//! terminal observations. No default process/network implementation.
//! Neither ticket nor observations are worker-facing or serializable.
use super::{Grant, Hash, Outcome, git_adapter, connector_adapter, native_adapter};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchError { Uncertain, Unavailable }

/// A launch returns only a fresh local supervisor handle. A failed launch
/// is ambiguous; even Unavailable is not proof of no side effects.
pub trait GitSupervisor {
    fn launch(&mut self, grant: &Grant, prepared: &git_adapter::Prepared) -> Result<Hash, LaunchError>;
}
pub trait ConnectorSupervisor {
    /// Secret is borrowed for local launch only. The supervisor must never
    /// place it in arguments, environment, logs, SQLite or worker messages.
    fn launch(&mut self, grant: &Grant, prepared: &connector_adapter::Prepared, secret: &[u8]) -> Result<Hash, LaunchError>;
}
pub trait NativeSupervisor {
    fn surface(&self) -> native_adapter::Surface;
    fn launch(&mut self, grant: &Grant, prepared: &native_adapter::Prepared, reviewed_request: &[u8]) -> Result<Hash, LaunchError>;
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind { Git, Connector, Native }

/// Linear local ticket, not a bearer grant. No Clone, Debug or Serialize.
/// Dropping it does not cancel the effect or clear the durable hold.
pub struct Ticket {
    pub(super) grant: Grant,
    pub(super) handle: Hash,
    pub(super) kind: Kind,
    pub(super) deadline_ms: u64,
}
impl Ticket {
    pub fn deadline_ms(&self) -> u64 { self.deadline_ms }
    pub fn kind(&self) -> Kind { self.kind }
}

pub enum Terminal {
    Git { outcome: Outcome, effects_resolved: bool },
    Connector { outcome: Outcome, effects_resolved: bool, zero_additional_cost: bool },
    Native(native_adapter::Terminal),
}

/// Trusted local supervisor event; never accept from an IPC worker or model.
pub struct Observation {
    pub grant: Grant,
    pub handle: Hash,
    pub terminal: Terminal,
}

pub(super) enum Expected {
    Git,
    Connector,
    Native(native_adapter::Prepared),
}
impl Expected {
    pub(super) fn kind(&self) -> Kind {
        match self { Self::Git => Kind::Git, Self::Connector => Kind::Connector, Self::Native(_) => Kind::Native }
    }
}

pub(super) struct Flight {
    pub grant: Grant,
    pub handle: Hash,
    pub deadline_ms: u64,
    pub expected: Expected,
}
impl Flight {
    pub(super) fn ticket(&self) -> Ticket {
        Ticket { grant: self.grant, handle: self.handle, kind: self.expected.kind(), deadline_ms: self.deadline_ms }
    }
    pub(super) fn matches(&self, ticket: &Ticket, event: &Observation) -> bool {
        self.grant == ticket.grant && self.grant == event.grant
            && self.handle == ticket.handle && self.handle == event.handle
            && self.expected.kind() == ticket.kind && self.deadline_ms == ticket.deadline_ms
    }
}
