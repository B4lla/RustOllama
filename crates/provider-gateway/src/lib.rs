//! F12 laboratory: identity-pinned routing and normalized event metadata.
//! No adapter is launched, no credentials are accepted, and no effect is authorized.
//! Inputs must come from an authenticated host, not from model/provider payloads.
pub mod credential_broker;
pub mod credential_vault;
use ai_domain::{
    ConversationId, EvidenceId, Id, Observation, OwnerId, ProjectId, RunId, Support, Version,
    WorkspaceId,
};

macro_rules! id_kind {
    ($kind:ident, $alias:ident) => {
        #[derive(Debug, Clone, PartialEq, Eq, Hash)]
        pub enum $kind {}
        pub type $alias = Id<$kind>;
    };
}
id_kind!(Provider, ProviderId);
id_kind!(Account, AccountId);
id_kind!(Model, ModelId);
id_kind!(Thread, ThreadId);
id_kind!(Negotiation, NegotiationId);
id_kind!(Effort, EffortId);
id_kind!(Bucket, BucketId);
id_kind!(Unit, UnitId);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    pub owner: OwnerId,
    pub workspace: WorkspaceId,
    pub project: Option<ProjectId>,
    pub conversation: ConversationId,
}

/// These are internal references, not native model IDs, login tokens or usernames.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountKey {
    pub owner: OwnerId,
    pub provider: ProviderId,
    pub account: AccountId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Billing {
    Api,
    Subscription,
    Local,
    Unknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountState {
    Unknown,
    Active,
    Expired,
    Revoked,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Inference,
    NativeAgent,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Harness {
    Host,
    Provider,
}

/// Scope is exact; this is a host observation, not an authentication grant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountSnapshot {
    pub key: AccountKey,
    pub scope: Scope,
    pub state: AccountState,
    pub billing: Billing,
    pub valid_until_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capabilities {
    pub chat: Support,
    pub agent: Support,
    pub image: Support,
    pub reasoning_levels: Support,
    pub tool_toggles: Support,
    pub native_subagents: Support,
    pub context: Support,
    pub compaction: Support,
    pub resume: Support,
    pub fork: Support,
    pub token_usage: Support,
    pub rate_windows: Support,
    pub reset_time: Support,
    pub cost: Support,
    pub permissions: Support,
    pub cancellation: Support,
}
impl Default for Capabilities {
    fn default() -> Self {
        Self {
            chat: Support::Unknown,
            agent: Support::Unknown,
            image: Support::Unknown,
            reasoning_levels: Support::Unknown,
            tool_toggles: Support::Unknown,
            native_subagents: Support::Unknown,
            context: Support::Unknown,
            compaction: Support::Unknown,
            resume: Support::Unknown,
            fork: Support::Unknown,
            token_usage: Support::Unknown,
            rate_windows: Support::Unknown,
            reset_time: Support::Unknown,
            cost: Support::Unknown,
            permissions: Support::Unknown,
            cancellation: Support::Unknown,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Negotiated {
    pub account: AccountKey,
    pub model: ModelId,
    pub revision: NegotiationId,
    pub contract: Version,
    pub valid_until_ms: u64,
    pub capabilities: Capabilities,
    /// Opaque provider-specific choices; no universal numeric reasoning scale.
    pub efforts: Vec<EffortId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    pub scope: Scope,
    pub account: AccountKey,
    pub model: ModelId,
    pub mode: Mode,
    pub effort: Option<EffortId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Scope,
    Account,
    AccountUnavailable,
    Negotiation,
    Expired,
    Unsupported,
    Effort,
    Thread,
    Correlation,
    Sequence,
    State,
    EventLimit,
    Usage,
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "provider gateway contract rejected: {self:?}")
    }
}
impl std::error::Error for Error {}

const MAX_EFFORTS: usize = 32;
const MAX_EVENTS: u64 = 65_536;

/// Private fields prevent changing the selected account/model in a live run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    selection: Selection,
    revision: NegotiationId,
    contract: Version,
    billing: Billing,
    capabilities: Capabilities,
    valid_until_ms: u64,
    account_expiry_ms: u64,
    negotiation_expiry_ms: u64,
    efforts: Vec<EffortId>,
}
impl Binding {
    pub fn admit(
        selection: Selection,
        profile: &AccountSnapshot,
        negotiated: &Negotiated,
        now_ms: u64,
    ) -> Result<Self, Error> {
        if selection.scope != profile.scope || selection.scope.owner != selection.account.owner {
            return Err(Error::Scope);
        }
        if selection.account != profile.key || selection.account != negotiated.account {
            return Err(Error::Account);
        }
        if profile.state != AccountState::Active {
            return Err(Error::AccountUnavailable);
        }
        if now_ms >= profile.valid_until_ms || now_ms >= negotiated.valid_until_ms {
            return Err(Error::Expired);
        }
        if selection.model != negotiated.model || negotiated.contract != Version::V1 {
            return Err(Error::Negotiation);
        }
        let c = &negotiated.capabilities;
        let mode_supported = match selection.mode {
            Mode::Inference => c.chat,
            Mode::NativeAgent => c.agent,
        };
        if mode_supported != Support::Supported {
            return Err(Error::Unsupported);
        }
        if negotiated.efforts.len() > MAX_EFFORTS
            || negotiated
                .efforts
                .iter()
                .enumerate()
                .any(|(i, e)| negotiated.efforts[..i].contains(e))
        {
            return Err(Error::Effort);
        }
        if c.reasoning_levels != Support::Supported && !negotiated.efforts.is_empty() {
            return Err(Error::Effort);
        }
        if let Some(effort) = &selection.effort {
            if c.reasoning_levels != Support::Supported || !negotiated.efforts.contains(effort) {
                return Err(Error::Effort);
            }
        }
        Ok(Self {
            selection,
            revision: negotiated.revision.clone(),
            contract: negotiated.contract,
            billing: profile.billing,
            capabilities: c.clone(),
            valid_until_ms: profile.valid_until_ms.min(negotiated.valid_until_ms),
            account_expiry_ms: profile.valid_until_ms,
            negotiation_expiry_ms: negotiated.valid_until_ms,
            efforts: negotiated.efforts.clone(),
        })
    }
    pub fn selection(&self) -> &Selection {
        &self.selection
    }
    pub fn revision(&self) -> &NegotiationId {
        &self.revision
    }
    pub fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }
    pub fn billing(&self) -> Billing {
        self.billing
    }
    pub fn efforts(&self) -> &[EffortId] {
        &self.efforts
    }
    pub fn harness(&self) -> Harness {
        match self.selection.mode {
            Mode::Inference => Harness::Host,
            Mode::NativeAgent => Harness::Provider,
        }
    }
    /// Recheck current snapshots before a new effect; never silently reroute.
    pub fn revalidate(
        &self,
        profile: &AccountSnapshot,
        negotiated: &Negotiated,
        now_ms: u64,
    ) -> Result<(), Error> {
        if now_ms >= self.valid_until_ms {
            return Err(Error::Expired);
        }
        let current = Self::admit(self.selection.clone(), profile, negotiated, now_ms)?;
        if current != *self {
            return Err(Error::Negotiation);
        }
        Ok(())
    }
}

/// No payload is copied by a handoff. Evidence only references a host review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreadOrigin {
    New,
    Handoff {
        previous: ThreadId,
        review: EvidenceId,
    },
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadBinding {
    id: ThreadId,
    binding: Binding,
    origin: ThreadOrigin,
}
impl ThreadBinding {
    pub fn new(id: ThreadId, binding: Binding, origin: ThreadOrigin) -> Result<Self, Error> {
        if matches!(&origin, ThreadOrigin::Handoff { previous, .. } if previous == &id) {
            return Err(Error::Thread);
        }
        Ok(Self {
            id,
            binding,
            origin,
        })
    }
    pub fn id(&self) -> &ThreadId {
        &self.id
    }
    pub fn binding(&self) -> &Binding {
        &self.binding
    }
    pub fn origin(&self) -> &ThreadOrigin {
        &self.origin
    }
    /// Lab accepts only the exact existing binding for reuse. No native resume call.
    pub fn check_reuse(&self, candidate: &Binding) -> Result<(), Error> {
        if &self.binding != candidate {
            return Err(Error::Thread);
        }
        Ok(())
    }
}

/// Reported/estimated/measured values retain provenance via the domain contract.
/// No implicit totals, conversion to money, or subscription quota inference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenUsage {
    pub input: Observation<u64>,
    pub output: Observation<u64>,
    pub total: Observation<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageReport {
    pub billing: Billing,
    pub tokens: TokenUsage,
    pub evidence: EvidenceId,
}

/// Account-level rate bucket, separate from run token usage and API costs.
/// Units are provider-specific internal references; do not infer tokens or money.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RateWindow {
    pub account: AccountKey,
    pub scope: Scope,
    pub billing: Billing,
    pub revision: NegotiationId,
    pub bucket: BucketId,
    pub unit: UnitId,
    pub limit: Observation<u64>,
    pub remaining: Observation<u64>,
    pub reset_unix_ms: Observation<u64>,
    pub evidence: EvidenceId,
}
impl Binding {
    /// Attribution only, not a budget or permission check. No aggregation of buckets.
    pub fn check_rate_window(&self, window: &RateWindow) -> Result<(), Error> {
        if window.account != self.selection.account || window.scope != self.selection.scope {
            return Err(Error::Correlation);
        }
        if window.billing != self.billing || window.revision != self.revision {
            return Err(Error::Usage);
        }
        if self.capabilities.rate_windows != Support::Supported {
            return Err(Error::Unsupported);
        }
        if self.capabilities.reset_time != Support::Supported
            && !matches!(
                &window.reset_unix_ms,
                Observation::Unknown | Observation::NotApplicable
            )
        {
            return Err(Error::Unsupported);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    Unauthorized,
    RateLimited,
    Transport,
    Provider,
    Unknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Running,
    CancelRequested,
    Completed,
    Cancelled,
    Failed(Failure),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventKind {
    Text(EvidenceId),
    Tool(EvidenceId),
    Diff(EvidenceId),
    Approval(EvidenceId),
    PublicSummary(EvidenceId),
    NativeMetadata(EvidenceId),
    Usage(UsageReport),
    Completed,
    Cancelled,
    Failed(Failure),
}

/// Only redacted evidence references; raw provider events and private reasoning are absent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub run: RunId,
    pub thread: ThreadId,
    pub scope: Scope,
    pub account: AccountKey,
    pub model: ModelId,
    pub revision: NegotiationId,
    pub contract: Version,
    pub sequence: u64,
    pub kind: EventKind,
}

/// Pure lifecycle and correlation guard. The host owns global uniqueness,
/// persistence, cancellation effects and concurrent revocation.
pub struct Run {
    id: RunId,
    thread: ThreadBinding,
    state: State,
    last_sequence: u64,
    last_usage: Option<UsageReport>,
}
impl Run {
    pub fn new(
        id: RunId,
        thread: ThreadBinding,
        profile: &AccountSnapshot,
        negotiated: &Negotiated,
        now_ms: u64,
    ) -> Result<Self, Error> {
        thread.binding.revalidate(profile, negotiated, now_ms)?;
        Ok(Self {
            id,
            thread,
            state: State::Running,
            last_sequence: 0,
            last_usage: None,
        })
    }
    pub fn thread(&self) -> &ThreadBinding {
        &self.thread
    }
    pub fn state(&self) -> State {
        self.state
    }
    pub fn last_sequence(&self) -> u64 {
        self.last_sequence
    }
    pub fn last_usage(&self) -> Option<&UsageReport> {
        self.last_usage.as_ref()
    }
    pub fn request_cancel(&mut self) -> Result<(), Error> {
        if self.state != State::Running {
            return Err(Error::State);
        }
        if self.thread.binding.capabilities.cancellation != Support::Supported {
            return Err(Error::Unsupported);
        }
        self.state = State::CancelRequested;
        Ok(())
    }
    pub fn accept(&mut self, event: Event) -> Result<(), Error> {
        let b = &self.thread.binding;
        if event.run != self.id
            || event.thread != self.thread.id
            || event.scope != b.selection.scope
            || event.account != b.selection.account
            || event.model != b.selection.model
            || event.revision != b.revision
            || event.contract != b.contract
        {
            return Err(Error::Correlation);
        }
        if !matches!(self.state, State::Running | State::CancelRequested) {
            return Err(Error::State);
        }
        if event.sequence != self.last_sequence + 1 {
            return Err(Error::Sequence);
        }
        if event.sequence > MAX_EVENTS {
            return Err(Error::EventLimit);
        }
        match event.kind {
            EventKind::Tool(_) | EventKind::Diff(_) | EventKind::Approval(_)
                if b.harness() != Harness::Provider =>
            {
                return Err(Error::Unsupported);
            }
            EventKind::Usage(report) => {
                if report.billing != b.billing {
                    return Err(Error::Usage);
                }
                if b.capabilities.token_usage != Support::Supported {
                    return Err(Error::Unsupported);
                }
                // Latest independent observation, not necessarily cumulative or final.
                self.last_usage = Some(report);
            }
            EventKind::Completed => self.state = State::Completed,
            EventKind::Cancelled => self.state = State::Cancelled,
            EventKind::Failed(error) => self.state = State::Failed(error),
            _ => {}
        }
        self.last_sequence = event.sequence;
        Ok(())
    }
}

/// Isolated F13 protocol metadata and lifecycle lab.
pub mod codex;

/// Isolated F14 SDK host-side contract lab.
pub mod claude;

pub mod compaction;
pub mod framing;
pub mod lifecycle;
pub mod telemetry;
