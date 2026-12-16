//! F13 offline lab. No native schemas, credentials, subprocess or authorization.
//! Decoded references must be supplied by a trusted future host; never infer
//! authorization from JSON, a response, or a provider notification.
pub mod anchor_store;
pub mod checkpoint;
mod envelope;
pub mod profile_journal;
pub mod wire_v2;
pub use envelope::{Incoming, Method, classify_line};

use crate::{AccountSnapshot, Binding, Failure, Mode, Negotiated, ThreadBinding};
use ai_domain::{Id, Support};
use std::collections::HashSet;

macro_rules! reference {
    ($kind:ident, $alias:ident) => {
        #[derive(Debug, Clone, PartialEq, Eq, Hash)]
        pub enum $kind {}
        pub type $alias = Id<$kind>;
    };
}
reference!(Connection, ConnectionId);
reference!(NativeThread, NativeThreadRef);
reference!(NativeTurn, NativeTurnRef);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Frame,
    Envelope,
    Identity,
    State,
    Busy,
    Correlation,
    Unsupported,
    Limit,
    Reply,
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "codex lab rejected: {self:?}")
    }
}
impl std::error::Error for Error {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Initialize,
    Models,
    Account,
    RateLimits,
    StartThread,
    ResumeThread,
    StartTurn,
    Interrupt,
    HistoryTurns,
    HistoryItems,
    CompactContext,
}
impl Operation {
    /// Documented method names only, not a versioned request serializer.
    pub const fn method(self) -> &'static str {
        match self {
            Self::Initialize => "initialize",
            Self::Models => "model/list",
            Self::Account => "account/read",
            Self::RateLimits => "account/rateLimits/read",
            Self::StartThread => "thread/start",
            Self::ResumeThread => "thread/resume",
            Self::StartTurn => "turn/start",
            Self::Interrupt => "turn/interrupt",
            Self::HistoryTurns => "thread/turns/list",
            Self::HistoryItems => "thread/items/list",
            Self::CompactContext => "thread/compact/start",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Cold,
    AwaitInitialized,
    Ready,
    ThreadReady,
    Running,
    Disconnected,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Completed,
    Interrupted,
    Failed,
    Unknown,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    Initialized,
    Read,
    Thread(NativeThreadRef),
    Turn(NativeTurnRef),
    InterruptAck,
    Error(Failure),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ticket {
    connection: ConnectionId,
    id: u64,
    operation: Operation,
}
impl Ticket {
    pub fn id(&self) -> u64 {
        self.id
    }
    pub fn operation(&self) -> Operation {
        self.operation
    }
    pub fn connection(&self) -> &ConnectionId {
        &self.connection
    }
}

const MAX_REQUESTS: u64 = 65_536;
const MAX_TURNS: usize = 4096;

/// One pinned thread and one in-flight request per connection. Deliberately
/// excludes pipelining and unsolicited start events until the schema is pinned.
/// The host must allocate a globally fresh connection reference on every restart.
/// All native references are host-mapped internal IDs, NOT wire identifiers.
pub struct Session {
    connection: ConnectionId,
    thread: ThreadBinding,
    native_thread: Option<NativeThreadRef>,
    native_turn: Option<NativeTurnRef>,
    seen_turns: HashSet<NativeTurnRef>,
    phase: Phase,
    next_id: u64,
    pending: Option<Ticket>,
    interrupt_requested: bool,
    last_outcome: Option<Outcome>,
    last_failure: Option<Failure>,
}
impl Session {
    pub fn new(
        connection: ConnectionId,
        thread: ThreadBinding,
        resume: Option<NativeThreadRef>,
    ) -> Result<Self, Error> {
        if thread.binding().selection().mode != Mode::NativeAgent {
            return Err(Error::Identity);
        }
        if resume.is_some() && thread.binding().capabilities().resume != Support::Supported {
            return Err(Error::Unsupported);
        }
        Ok(Self {
            connection,
            thread,
            native_thread: resume,
            native_turn: None,
            seen_turns: HashSet::new(),
            phase: Phase::Cold,
            next_id: 1,
            pending: None,
            interrupt_requested: false,
            last_outcome: None,
            last_failure: None,
        })
    }
    pub fn phase(&self) -> Phase {
        self.phase
    }
    pub fn thread(&self) -> &ThreadBinding {
        &self.thread
    }
    pub fn connection(&self) -> &ConnectionId {
        &self.connection
    }
    pub fn binding(&self) -> &Binding {
        self.thread.binding()
    }
    pub fn native_thread(&self) -> Option<&NativeThreadRef> {
        self.native_thread.as_ref()
    }
    pub fn native_turn(&self) -> Option<&NativeTurnRef> {
        self.native_turn.as_ref()
    }
    pub fn interrupt_requested(&self) -> bool {
        self.interrupt_requested
    }
    pub fn last_outcome(&self) -> Option<Outcome> {
        self.last_outcome
    }
    pub fn last_failure(&self) -> Option<Failure> {
        self.last_failure
    }
    pub fn pending(&self) -> Option<&Ticket> {
        self.pending.as_ref()
    }

    /// Admission checks metadata only. An authenticated host must enforce policy
    /// and verify the actual process/account before dispatching any request.
    pub fn begin(
        &mut self,
        operation: Operation,
        profile: &AccountSnapshot,
        negotiated: &Negotiated,
        now_ms: u64,
    ) -> Result<Ticket, Error> {
        if operation != Operation::Interrupt {
            self.binding()
                .revalidate(profile, negotiated, now_ms)
                .map_err(|_| Error::Identity)?;
        } else if profile.key != self.binding().selection().account
            || profile.scope != self.binding().selection().scope
        {
            // Stopping the same run remains possible after expiry/revocation.
            return Err(Error::Identity);
        }
        if self.pending.is_some() {
            return Err(Error::Busy);
        }
        let allowed = match operation {
            Operation::Initialize => self.phase == Phase::Cold,
            Operation::Models | Operation::Account | Operation::RateLimits => {
                matches!(self.phase, Phase::Ready | Phase::ThreadReady)
            }
            Operation::HistoryTurns | Operation::HistoryItems | Operation::CompactContext => {
                self.phase == Phase::ThreadReady && self.native_thread.is_some()
            }
            Operation::StartThread => self.phase == Phase::Ready && self.native_thread.is_none(),
            Operation::ResumeThread => self.phase == Phase::Ready && self.native_thread.is_some(),
            Operation::StartTurn => {
                self.phase == Phase::ThreadReady && self.native_thread.is_some()
            }
            Operation::Interrupt => self.phase == Phase::Running && !self.interrupt_requested,
        };
        if !allowed {
            return Err(Error::State);
        }
        let capabilities = self.binding().capabilities();
        if (operation == Operation::CompactContext && capabilities.compaction != Support::Supported)
            || (operation == Operation::RateLimits
                && capabilities.rate_windows != Support::Supported)
            || (operation == Operation::ResumeThread && capabilities.resume != Support::Supported)
            || (operation == Operation::Interrupt
                && capabilities.cancellation != Support::Supported)
        {
            return Err(Error::Unsupported);
        }
        if self.next_id > MAX_REQUESTS
            || (operation == Operation::StartTurn && self.seen_turns.len() >= MAX_TURNS)
        {
            return Err(Error::Limit);
        }
        let ticket = Ticket {
            connection: self.connection.clone(),
            id: self.next_id,
            operation,
        };
        self.next_id += 1;
        self.pending = Some(ticket.clone());
        if operation == Operation::Interrupt {
            self.interrupt_requested = true;
        }
        Ok(ticket)
    }

    /// Bridge envelope metadata to a host-decoded reply. The actual generated
    /// schema decoder must verify the payload and its identity before calling.
    pub fn reply_from_envelope(
        &mut self,
        connection: &ConnectionId,
        incoming: Incoming,
        reply: Reply,
    ) -> Result<(), Error> {
        if connection != &self.connection {
            return Err(Error::Correlation);
        }
        let id = match (incoming, &reply) {
            (Incoming::Success(id), value) if !matches!(value, Reply::Error(_)) => id,
            (Incoming::ErrorReply(id), Reply::Error(_)) => id,
            _ => return Err(Error::Reply),
        };
        let ticket = self.pending.clone().ok_or(Error::Correlation)?;
        if id != ticket.id {
            return Err(Error::Correlation);
        }
        self.reply(&ticket, reply)
    }

    /// Apply a host-decoded reply, not raw JSON. Mismatches do not consume the ticket.
    pub fn reply(&mut self, ticket: &Ticket, reply: Reply) -> Result<(), Error> {
        if self.pending.as_ref() != Some(ticket) {
            return Err(Error::Correlation);
        }
        let failure = match &reply {
            Reply::Error(error) => Some(*error),
            _ => None,
        };
        match (ticket.operation, reply) {
            (Operation::Initialize, Reply::Initialized) => self.phase = Phase::AwaitInitialized,
            (
                Operation::Models
                | Operation::Account
                | Operation::RateLimits
                | Operation::HistoryTurns
                | Operation::HistoryItems
                | Operation::CompactContext,
                Reply::Read,
            ) => {}
            (Operation::StartThread, Reply::Thread(id)) => {
                self.native_thread = Some(id);
                self.phase = Phase::ThreadReady;
            }
            (Operation::ResumeThread, Reply::Thread(id)) => {
                if self.native_thread.as_ref() != Some(&id) {
                    return Err(Error::Correlation);
                }
                self.phase = Phase::ThreadReady;
            }
            (Operation::StartTurn, Reply::Turn(id)) => {
                if !self.seen_turns.insert(id.clone()) {
                    return Err(Error::Correlation);
                }
                self.native_turn = Some(id);
                self.phase = Phase::Running;
                self.last_outcome = None;
            }
            (Operation::Interrupt, Reply::InterruptAck) => {} // Not a completion event.
            (Operation::Interrupt, Reply::Error(_)) => self.interrupt_requested = false,
            (_, Reply::Error(_)) => {} // Preserve phase; no automatic retry/fallback.
            _ => return Err(Error::Reply),
        }
        self.pending = None;
        self.last_failure = failure;
        Ok(())
    }

    /// Host confirms the initialized notification was written after initialize succeeded.
    pub fn initialized_sent(&mut self, connection: &ConnectionId) -> Result<(), Error> {
        if connection != &self.connection {
            return Err(Error::Correlation);
        }
        if self.phase != Phase::AwaitInitialized || self.pending.is_some() {
            return Err(Error::State);
        }
        self.phase = Phase::Ready;
        Ok(())
    }

    pub fn check_turn(
        &self,
        connection: &ConnectionId,
        thread: &NativeThreadRef,
        turn: &NativeTurnRef,
    ) -> Result<(), Error> {
        if connection != &self.connection
            || self.native_thread.as_ref() != Some(thread)
            || self.native_turn.as_ref() != Some(turn)
        {
            return Err(Error::Correlation);
        }
        if self.phase != Phase::Running {
            return Err(Error::State);
        }
        Ok(())
    }
    /// Terminal status is authoritative only after host schema validation.
    /// Unknown status quarantines the session; no silent success or new turn.
    pub fn finish_turn(
        &mut self,
        connection: &ConnectionId,
        thread: &NativeThreadRef,
        turn: &NativeTurnRef,
        outcome: Outcome,
    ) -> Result<(), Error> {
        self.check_turn(connection, thread, turn)?;
        self.native_turn = None;
        self.interrupt_requested = false;
        self.last_outcome = Some(outcome);
        if outcome == Outcome::Unknown {
            self.disconnect();
        } else {
            self.phase = Phase::ThreadReady;
        }
        Ok(())
    }
    /// A maintenance turn is not a user turn. Preserve the previous user
    /// outcome and reserve the native turn ID against later replay.
    pub(crate) fn record_compaction_turn(&mut self, turn: NativeTurnRef) -> Result<(), Error> {
        if self.phase != Phase::ThreadReady
            || self.pending.is_some()
            || self.native_turn.is_some()
            || self.seen_turns.len() >= MAX_TURNS
        {
            return Err(Error::State);
        }
        if !self.seen_turns.insert(turn) {
            return Err(Error::Correlation);
        }
        Ok(())
    }

    /// Re-enter verified resume on the same connection. Never reset RPC IDs
    /// or previously seen turn IDs. Only the supervised reuse path calls this.
    pub(crate) fn prepare_resume(&mut self) -> Result<(), Error> {
        if self.phase != Phase::ThreadReady
            || self.pending.is_some()
            || self.native_turn.is_some()
            || self.native_thread.is_none()
            || self.interrupt_requested
            || !matches!(
                self.last_outcome,
                Some(Outcome::Completed | Outcome::Interrupted | Outcome::Failed)
            )
            || self.binding().capabilities().resume != Support::Supported
        {
            return Err(Error::State);
        }
        self.phase = Phase::Ready;
        self.last_outcome = None;
        self.last_failure = None;
        Ok(())
    }
    pub fn disconnect(&mut self) {
        if self.phase == Phase::Running
            || self
                .pending
                .as_ref()
                .is_some_and(|p| p.operation == Operation::StartTurn)
        {
            self.last_outcome = Some(Outcome::Unknown);
        }
        self.phase = Phase::Disconnected;
        self.native_turn = None;
        self.pending = None;
        self.interrupt_requested = false;
    }
}
