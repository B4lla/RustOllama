//! F07b/F13a/F14a: native maintenance policy and event correlation only.
//! No vendor RPC method names, slash commands, file edits, auth, tokenization
//! or transport. Capability and context receipts must be independently
//! verified by the host for the exact official release and native session.
//! The dispatcher owns one durable chat lease and serializes ALL effects.
use super::{
    AccountKey, AccountSnapshot, Billing, Mode as ProviderMode, ModelId, Negotiated, Scope,
    ThreadBinding,
};
use crate::lifecycle::{self as l, Lease, Pool, Surface};
use ai_domain::{EvidenceId, Observation, Support};
use std::{
    collections::BTreeSet,
    sync::atomic::{AtomicU64, Ordering},
};

pub type Hash = [u8; 32];
const MAX_TOKENS: u64 = 1_000_000_000;
const MAX_TTL: u64 = 60_000;
const MAX_EVENTS: usize = 256;
const MAX_RULES: usize = 128;
static NEXT: AtomicU64 = AtomicU64::new(1);
fn valid(h: Hash) -> bool {
    h != [0; 32]
}
fn reported(v: &Observation<u64>) -> Option<u64> {
    if let Observation::Reported { value, .. } = v {
        Some(*value)
    } else {
        None
    }
}
fn bounded(v: &Observation<u64>) -> bool {
    match v {
        Observation::Measured { value, .. }
        | Observation::Reported { value, .. }
        | Observation::Estimated { value, .. } => *value <= MAX_TOKENS,
        _ => true,
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Denied,
    Scope,
    Stale,
    Busy,
    State,
    Limit,
    Clock,
    Evidence,
    Pool(l::Error),
}
impl From<l::Error> for Error {
    fn from(e: l::Error) -> Self {
        Self::Pool(e)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Threshold {
    Absolute(u64),
    Percent(u8),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    Native,
    HostBeforeTurn,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    NativeDefault,
    Manual,
    Automatic { threshold: Threshold, owner: Owner },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    pub mode: Mode,
    pub reserve_output: u64,
    pub reserve_tools: u64,
    pub cooldown_ms: u64,
    pub min_reduction: u64,
    pub max_attempts: u8,
}
impl Policy {
    fn validate(self) -> Result<(), Error> {
        if self.reserve_output == 0
            || self
                .reserve_output
                .checked_add(self.reserve_tools)
                .is_none_or(|n| n >= MAX_TOKENS)
            || !(1..=86_400_000).contains(&self.cooldown_ms)
            || !(1..=MAX_TOKENS).contains(&self.min_reduction)
            || !(1..=16).contains(&self.max_attempts)
        {
            return Err(Error::Invalid);
        }
        match self.mode {
            Mode::Automatic {
                threshold: Threshold::Absolute(n),
                ..
            } if !(1..=MAX_TOKENS).contains(&n) => Err(Error::Invalid),
            Mode::Automatic {
                threshold: Threshold::Percent(n),
                ..
            } if !(1..=100).contains(&n) => Err(Error::Invalid),
            _ => Ok(()),
        }
    }
    pub fn input_limit(self, context: &Context) -> Result<Option<u64>, Error> {
        self.input_limit_for_windows(&context.maximum, &context.configured)
    }
    /// Model maximum and independently observed configured window, not
    /// cumulative billing or a model catalogue estimate.
    pub fn input_limit_for_windows(
        self,
        maximum: &Observation<u64>,
        configured: &Observation<u64>,
    ) -> Result<Option<u64>, Error> {
        self.validate()?;
        let (Some(max), Some(configured)) = (reported(maximum), reported(configured)) else {
            return Ok(None);
        };
        if max == 0 || max > MAX_TOKENS || configured == 0 || configured > max {
            return Err(Error::Invalid);
        }
        let limit = configured
            .checked_sub(self.reserve_output)
            .and_then(|n| n.checked_sub(self.reserve_tools))
            .filter(|n| *n > 0)
            .ok_or(Error::Limit)?;
        Ok(Some(limit))
    }
    pub fn threshold(self, context: &Context) -> Result<Option<u64>, Error> {
        self.threshold_for_windows(&context.maximum, &context.configured)
    }
    /// The same budget/percentage semantics used by Gate and configuration.
    pub fn threshold_for_windows(
        self,
        maximum: &Observation<u64>,
        configured: &Observation<u64>,
    ) -> Result<Option<u64>, Error> {
        let Some(limit) = self.input_limit_for_windows(maximum, configured)? else {
            return Ok(None);
        };
        let n = match self.mode {
            Mode::Automatic {
                threshold: Threshold::Absolute(n),
                ..
            } => n,
            Mode::Automatic {
                threshold: Threshold::Percent(p),
                ..
            } => limit * u64::from(p) / 100,
            _ => return Ok(None),
        };
        if n == 0 || n > limit {
            return Err(Error::Limit);
        }
        Ok(Some(n))
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layer {
    AccountModel,
    Workspace,
    Project,
    Chat,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub account: AccountKey,
    pub model: ModelId,
    pub scope: Scope,
    pub layer: Layer,
    pub policy: Policy,
}
/// Exact account and model in every override, higher scope wins. Duplicate
/// matching layers are rejected rather than relying on insertion order.
pub fn resolve(
    default: Policy,
    rules: &[Rule],
    thread: &ThreadBinding,
) -> Result<(Policy, Option<Layer>), Error> {
    default.validate()?;
    if rules.len() > MAX_RULES {
        return Err(Error::Limit);
    }
    let s = thread.binding().selection();
    let mut slots = [None; 4];
    for r in rules {
        r.policy.validate()?;
        if r.scope.owner != r.account.owner
            || r.layer == Layer::Project && r.scope.project.is_none()
        {
            return Err(Error::Scope);
        }
        if r.account != s.account || r.model != s.model || r.scope.owner != s.scope.owner {
            continue;
        }
        let index = match r.layer {
            Layer::AccountModel => 0,
            Layer::Workspace if r.scope.workspace == s.scope.workspace => 1,
            Layer::Project
                if r.scope.workspace == s.scope.workspace && r.scope.project == s.scope.project =>
            {
                2
            }
            Layer::Chat if r.scope == s.scope => 3,
            _ => continue,
        };
        if slots[index].replace((r.policy, r.layer)).is_some() {
            return Err(Error::Invalid);
        }
    }
    Ok(slots
        .into_iter()
        .rev()
        .flatten()
        .next()
        .map_or((default, None), |(p, l)| (p, Some(l))))
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub thread: ThreadBinding,
    pub surface: Surface,
    pub release: Hash,
    pub policy_revision: Hash,
    pub native_session: Hash,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplyTiming {
    Immediate,
    NextTurn,
    ResumeRequired,
    Unknown,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capabilities {
    pub session: Session,
    pub evidence: EvidenceId,
    pub manual: Support,
    pub disable_auto: Support,
    pub native_threshold: Support,
    pub restore_default: Support,
    pub timing: ApplyTiming,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Applied {
    Unknown,
    NativeDefault,
    Disabled,
    Trigger(u64),
    Window(u64),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Settings {
    NativeDefault,
    DisableAuto,
    Trigger(u64),
}
fn matches_settings(s: Settings, a: Applied) -> bool {
    match (s, a) {
        (Settings::NativeDefault, Applied::NativeDefault)
        | (Settings::DisableAuto, Applied::Disabled) => true,
        (Settings::Trigger(x), Applied::Trigger(y)) => x == y,
        _ => false,
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Context {
    pub session: Session,
    pub revision: Hash,
    pub sequence: u64,
    pub observed_ms: u64,
    pub evidence: EvidenceId,
    /// Maximum and actual configured window; neither is cumulative usage.
    pub maximum: Observation<u64>,
    pub configured: Observation<u64>,
    pub occupied: Observation<u64>,
    pub native_auto_window: Observation<u64>,
}
impl Context {
    fn validate(&self, s: &Session, now: u64) -> Result<(), Error> {
        if &self.session != s
            || !valid(self.revision)
            || self.sequence == 0
            || self.observed_ms > now
            || ![
                &self.maximum,
                &self.configured,
                &self.occupied,
                &self.native_auto_window,
            ]
            .into_iter()
            .all(bounded)
        {
            return Err(Error::Invalid);
        }
        if let (Some(max), Some(configured)) = (reported(&self.maximum), reported(&self.configured))
        {
            if max == 0 || configured == 0 || configured > max {
                return Err(Error::Invalid);
            }
        }
        if let (Some(used), Some(max)) = (reported(&self.occupied), reported(&self.maximum)) {
            if used > max {
                return Err(Error::Invalid);
            }
        }
        Ok(())
    }
}
/// These observations are separate display fields, not trigger inputs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Accounting {
    pub input_billed: Observation<u64>,
    pub output_billed: Observation<u64>,
    pub cached: Observation<u64>,
    pub reasoning: Observation<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Live {
    pub session: Session,
    pub lease: Lease,
    pub applied: Applied,
    pub evidence: EvidenceId,
    /// Independently observed native context identity; unknown is not a match.
    pub context_revision: Option<Hash>,
    pub observed_ms: u64,
    pub valid_until_ms: u64,
    pub official_surface_authorized: bool,
    pub zero_additional_api_cost: bool,
    pub idle: bool,
    pub no_pending_effects: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Ready,
    NativeOwns,
    ManualOnly,
    Unsupported,
    Unknown,
    Busy,
    BelowThreshold,
    Cooldown,
    Exhausted,
    AlreadyAttempted,
    ReviewRequired,
    SettingsRequired,
    AlreadyConfigured,
    Deferred(ApplyTiming),
    InvalidThreshold,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Configure(Settings),
    Compact,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    Manual,
    BeforeTurn,
    Settings,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub instance: u64,
    pub session: Session,
    pub lease: Lease,
    pub context: Option<Context>,
    pub live_evidence: EvidenceId,
    pub live_observed_ms: u64,
    pub live_valid_until_ms: u64,
    pub policy: Policy,
    pub applied: Applied,
    pub action: Option<Action>,
    pub reason: Reason,
    pub requested_threshold: Option<u64>,
    pub effective_input: Option<u64>,
    pub trigger: Trigger,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    pub plan: Plan,
    pub evidence: EvidenceId,
    pub expires_ms: u64,
    pub confirmed: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ticket {
    pub instance: u64,
    pub id: u64,
    pub plan: Plan,
    pub dispatched_ms: u64,
    pub deadline_ms: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Dispatched,
    Acknowledged,
    Unknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Completed,
    CompletedUnmeasured,
    NoReduction,
    Configured,
    AppliedDifferent,
    FailedClean,
    Unknown,
    Reconciled,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Terminal {
    Completed,
    FailedClean,
    Ambiguous,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion {
    pub ticket: Ticket,
    pub sequence: u64,
    pub evidence: EvidenceId,
    pub terminal: Terminal,
    pub after: Option<Context>,
    pub applied: Applied,
    pub accounting: Option<Accounting>,
    pub operation_idle: bool,
    pub effects_resolved: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub ticket: Ticket,
    pub outcome: Outcome,
    pub before: Option<u64>,
    pub after: Option<u64>,
    pub applied: Applied,
    pub accounting: Option<Accounting>,
    pub evidence: EvidenceId,
    pub at_ms: u64,
}
struct Active {
    ticket: Ticket,
    sequence: u64,
    last_live: Live,
    phase: Phase,
}
pub struct Gate {
    session: Session,
    cap: Capabilities,
    policy: Policy,
    instance: u64,
    now: u64,
    next: u64,
    context: Option<Context>,
    last_context: Option<(u64, u64)>,
    attempts: u8,
    last_attempt: Option<u64>,
    attempted: Vec<(Option<Hash>, Action)>,
    active: Option<Active>,
    blocked: bool,
    evidence: BTreeSet<String>,
    events: Vec<Event>,
}
impl Gate {
    pub fn new(
        session: Session,
        cap: Capabilities,
        policy: Policy,
        now: u64,
    ) -> Result<Self, Error> {
        policy.validate()?;
        if cap.session != session
            || ![
                session.release,
                session.policy_revision,
                session.native_session,
            ]
            .into_iter()
            .all(valid)
            || session.thread.binding().selection().mode != ProviderMode::NativeAgent
        {
            return Err(Error::Scope);
        }
        // Never widen negotiated support or A2. A Claude SDK shape is not
        // evidence of an allowed subscription adapter.
        if session.thread.binding().billing() != Billing::Subscription
            || session.surface == Surface::LocalInference
        {
            return Err(Error::Denied);
        }
        if [
            cap.manual,
            cap.disable_auto,
            cap.native_threshold,
            cap.restore_default,
        ]
        .contains(&Support::Supported)
            && session.thread.binding().capabilities().compaction != Support::Supported
        {
            return Err(Error::Denied);
        }
        let instance = NEXT
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| Error::Limit)?;
        let evidence = BTreeSet::from([cap.evidence.as_str().to_owned()]);
        Ok(Self {
            session,
            cap,
            policy,
            instance,
            now,
            next: 0,
            context: None,
            last_context: None,
            attempts: 0,
            last_attempt: None,
            attempted: Vec::new(),
            active: None,
            blocked: false,
            evidence,
            events: Vec::new(),
        })
    }
    pub fn phase(&self) -> Phase {
        self.active.as_ref().map_or(Phase::Idle, |a| a.phase)
    }
    pub fn history(&self) -> &[Event] {
        &self.events
    }
    pub fn context(&self) -> Option<&Context> {
        self.context.as_ref()
    }
    fn clock(&mut self, now: u64) -> Result<(), Error> {
        if now < self.now {
            return Err(Error::Clock);
        }
        self.now = now;
        Ok(())
    }
    fn fresh(&self, e: &EvidenceId) -> Result<(), Error> {
        if self.evidence.contains(e.as_str()) {
            return Err(Error::Evidence);
        }
        if self.evidence.len() >= 4096 {
            return Err(Error::Limit);
        }
        Ok(())
    }
    fn remember(&mut self, e: &EvidenceId) {
        self.evidence.insert(e.as_str().to_owned());
    }
    fn live(&self, l: &Live, now: u64) -> Result<(), Error> {
        if l.session != self.session {
            return Err(Error::Scope);
        }
        if now < l.observed_ms
            || now >= l.valid_until_ms
            || now >= l.lease.deadline_ms
            || l.valid_until_ms.saturating_sub(l.observed_ms) > MAX_TTL
        {
            return Err(Error::Stale);
        }
        if !l.official_surface_authorized || !l.zero_additional_api_cost {
            return Err(Error::Denied);
        }
        if l.context_revision.is_some_and(|r| !valid(r))
            || matches!(l.applied,Applied::Trigger(n)|Applied::Window(n) if n==0||n>MAX_TOKENS)
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
    fn check_context(&self, c: &Context, now: u64) -> Result<(), Error> {
        c.validate(&self.session, now)?;
        self.fresh(&c.evidence)?;
        if self
            .last_context
            .is_some_and(|(seq, at)| c.sequence <= seq || c.observed_ms < at)
        {
            return Err(Error::Stale);
        }
        Ok(())
    }
    fn store_context(&mut self, c: Context) {
        self.remember(&c.evidence);
        self.last_context = Some((c.sequence, c.observed_ms));
        self.context = Some(c);
    }
    /// Update display telemetry when no maintenance is active. Raw usage
    /// counters are deliberately not accepted as occupied context.
    pub fn observe(&mut self, now: u64, c: Context) -> Result<(), Error> {
        self.clock(now)?;
        if self.active.is_some() {
            return Err(Error::Busy);
        }
        self.check_context(&c, now)?;
        self.store_context(c);
        Ok(())
    }
    pub fn plan(&self, now: u64, live: &Live, trigger: Trigger) -> Result<Plan, Error> {
        if now < self.now {
            return Err(Error::Clock);
        }
        self.live(live, now)?;
        let fresh_context = self.context.as_ref().filter(|c| {
            now.saturating_sub(c.observed_ms) < MAX_TTL && live.context_revision == Some(c.revision)
        });
        let mut p = Plan {
            instance: self.instance,
            session: self.session.clone(),
            lease: live.lease.clone(),
            context: fresh_context.cloned(),
            live_evidence: live.evidence.clone(),
            live_observed_ms: live.observed_ms,
            live_valid_until_ms: live.valid_until_ms,
            policy: self.policy,
            applied: live.applied,
            action: None,
            reason: Reason::Unknown,
            requested_threshold: None,
            effective_input: None,
            trigger,
        };
        if self.active.is_some() || !live.idle || !live.no_pending_effects {
            p.reason = Reason::Busy;
            return Ok(p);
        }
        if self.blocked {
            p.reason = Reason::ReviewRequired;
            return Ok(p);
        }
        if self.attempts >= self.policy.max_attempts || self.events.len() >= MAX_EVENTS {
            p.reason = Reason::Exhausted;
            return Ok(p);
        }
        if let Some(c) = fresh_context {
            match self.policy.input_limit(c) {
                Ok(limit) => p.effective_input = limit,
                Err(Error::Limit | Error::Invalid) => {
                    p.reason = Reason::InvalidThreshold;
                    return Ok(p);
                }
                Err(e) => return Err(e),
            }
            match self.policy.threshold(c) {
                Ok(n) => p.requested_threshold = n,
                Err(Error::Limit | Error::Invalid) => {
                    p.reason = Reason::InvalidThreshold;
                    return Ok(p);
                }
                Err(e) => return Err(e),
            }
        }
        let target = match self.policy.mode {
            Mode::NativeDefault => Settings::NativeDefault,
            Mode::Manual
            | Mode::Automatic {
                owner: Owner::HostBeforeTurn,
                ..
            } => Settings::DisableAuto,
            Mode::Automatic {
                owner: Owner::Native,
                ..
            } => match p.requested_threshold {
                Some(n) => Settings::Trigger(n),
                None => return Ok(p),
            },
        };
        if matches!(self.policy.mode, Mode::Automatic { .. }) && p.requested_threshold.is_none() {
            return Ok(p);
        }
        if !matches_settings(target, live.applied) {
            // A compact button or an automatic before-turn check must
            // never implicitly write provider configuration.
            if trigger != Trigger::Settings {
                p.reason = Reason::SettingsRequired;
                return Ok(p);
            }
            let supported = match target {
                Settings::NativeDefault => self.cap.restore_default,
                Settings::DisableAuto => self.cap.disable_auto,
                Settings::Trigger(_) => self.cap.native_threshold,
            };
            if supported != Support::Supported {
                p.reason = Reason::Unsupported;
                return Ok(p);
            }
            if self.cap.timing != ApplyTiming::Immediate {
                p.reason = Reason::Deferred(self.cap.timing);
                return Ok(p);
            }
            p.action = Some(Action::Configure(target));
        } else {
            if trigger == Trigger::Settings {
                p.reason = Reason::AlreadyConfigured;
                return Ok(p);
            }
            if trigger == Trigger::BeforeTurn {
                match self.policy.mode {
                    Mode::NativeDefault
                    | Mode::Automatic {
                        owner: Owner::Native,
                        ..
                    } => {
                        p.reason = Reason::NativeOwns;
                        return Ok(p);
                    }
                    Mode::Manual => {
                        p.reason = Reason::ManualOnly;
                        return Ok(p);
                    }
                    Mode::Automatic {
                        owner: Owner::HostBeforeTurn,
                        ..
                    } => {
                        let Some(used) = fresh_context.and_then(|c| reported(&c.occupied)) else {
                            return Ok(p);
                        };
                        if used < p.requested_threshold.ok_or(Error::State)? {
                            p.reason = Reason::BelowThreshold;
                            return Ok(p);
                        }
                    }
                }
            }
            if self.cap.manual != Support::Supported {
                p.reason = Reason::Unsupported;
                return Ok(p);
            }
            p.action = Some(Action::Compact);
        }
        if self
            .last_attempt
            .is_some_and(|at| now.saturating_sub(at) < self.policy.cooldown_ms)
        {
            p.action = None;
            p.reason = Reason::Cooldown;
            return Ok(p);
        }
        let key = (
            p.context.as_ref().map(|c| c.revision),
            p.action.ok_or(Error::State)?,
        );
        if self.attempted.contains(&key) {
            p.action = None;
            p.reason = Reason::AlreadyAttempted;
            return Ok(p);
        }
        p.reason = Reason::Ready;
        Ok(p)
    }
    /// Explicit confirmed settings or manual compaction; host auto is
    /// allowed only for a separately approved policy and measured trigger
    /// (the caller owns policy authorization, not a model request).
    pub fn dispatch(
        &mut self,
        now: u64,
        pool: &mut Pool,
        live: &Live,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        r: Review,
    ) -> Result<Ticket, Error> {
        self.clock(now)?;
        if !r.confirmed || now >= r.expires_ms || r.expires_ms > live.valid_until_ms {
            return Err(Error::Denied);
        }
        let p = self.plan(now, live, r.plan.trigger)?;
        if p != r.plan || p.reason != Reason::Ready {
            return Err(Error::Stale);
        }
        self.fresh(&r.evidence)?;
        if self.next >= MAX_EVENTS as u64 {
            return Err(Error::Limit);
        }
        let deadline_ms = live
            .lease
            .deadline_ms
            .min(r.expires_ms)
            .min(live.valid_until_ms);
        pool.claim_maintenance(
            now,
            &live.lease,
            &self.session,
            self.instance,
            account,
            negotiated,
        )?;
        self.next += 1;
        self.attempts += 1;
        self.last_attempt = Some(now);
        self.attempted.push((
            p.context.as_ref().map(|c| c.revision),
            p.action.ok_or(Error::State)?,
        ));
        self.remember(&r.evidence);
        let ticket = Ticket {
            instance: self.instance,
            id: self.next,
            plan: p,
            dispatched_ms: now,
            deadline_ms,
        };
        self.active = Some(Active {
            ticket: ticket.clone(),
            sequence: 0,
            last_live: live.clone(),
            phase: Phase::Dispatched,
        });
        Ok(ticket)
    }
    fn mark_unknown(&mut self, now: u64, pool: &mut Pool) -> Result<(), Error> {
        let a = self.active.as_mut().ok_or(Error::State)?;
        a.phase = Phase::Unknown;
        self.blocked = true;
        self.context = None;
        // A missing physical worker is already an unresolved external
        // condition. Retain the local hold even if pool cannot find it.
        pool.quarantine_maintenance(now, &a.ticket.plan.lease, self.instance)?;
        Ok(())
    }
    pub fn advance(&mut self, now: u64, pool: &mut Pool) -> Result<(), Error> {
        self.clock(now)?;
        pool.advance(now)?;
        if let Some(a) = &self.active {
            if a.phase != Phase::Unknown
                && (now >= a.ticket.deadline_ms
                    || pool.maintenance_claimed(&a.ticket.plan.lease) != Ok(true))
            {
                self.mark_unknown(now, pool)?;
            }
        }
        Ok(())
    }
    pub fn interrupt(&mut self, now: u64, pool: &mut Pool, ticket: &Ticket) -> Result<(), Error> {
        self.advance(now, pool)?;
        if self.active.as_ref().is_none_or(|a| &a.ticket != ticket) {
            return Err(Error::Stale);
        }
        self.mark_unknown(now, pool)
    }
    fn check_active(
        &mut self,
        now: u64,
        pool: &mut Pool,
        live: &Live,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        t: &Ticket,
        sequence: u64,
        evidence: &EvidenceId,
    ) -> Result<(), Error> {
        self.advance(now, pool)?;
        let a = self.active.as_ref().ok_or(Error::State)?;
        if &a.ticket != t || a.phase == Phase::Unknown || sequence <= a.sequence {
            return Err(Error::Stale);
        }
        self.fresh(evidence)?;
        let check = self.live(live, now).and_then(|_| {
            if live.lease != t.plan.lease
                || live.observed_ms < a.last_live.observed_ms
                || live.observed_ms == a.last_live.observed_ms && live != &a.last_live
                || live.observed_ms > a.last_live.observed_ms
                    && live.evidence == a.last_live.evidence
                || !live.no_pending_effects
            {
                Err(Error::Stale)
            } else {
                Ok(())
            }
        });
        if let Err(e) = check {
            self.mark_unknown(now, pool)?;
            return Err(e);
        }
        if let Err(e) = pool.check_maintenance(
            now,
            &live.lease,
            &self.session,
            self.instance,
            account,
            negotiated,
        ) {
            self.mark_unknown(now, pool)?;
            return Err(e.into());
        }
        Ok(())
    }
    /// Initial success/ack is NOT compaction completion.
    pub fn acknowledge(
        &mut self,
        now: u64,
        pool: &mut Pool,
        live: &Live,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        t: &Ticket,
        sequence: u64,
        evidence: EvidenceId,
    ) -> Result<(), Error> {
        self.check_active(now, pool, live, account, negotiated, t, sequence, &evidence)?;
        self.remember(&evidence);
        let a = self.active.as_mut().ok_or(Error::State)?;
        a.phase = Phase::Acknowledged;
        a.sequence = sequence;
        a.last_live = live.clone();
        Ok(())
    }
    /// Only a correlated terminal receipt and clean idle lifecycle return
    /// allow new turns. No success is inferred from ack or token reduction.
    pub fn complete(
        &mut self,
        now: u64,
        pool: &mut Pool,
        live: &Live,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        r: Completion,
        worker: l::Observation,
    ) -> Result<Event, Error> {
        self.check_active(
            now,
            pool,
            live,
            account,
            negotiated,
            &r.ticket,
            r.sequence,
            &r.evidence,
        )?;
        if r.terminal == Terminal::Ambiguous
            || !r.operation_idle
            || !r.effects_resolved
            || !live.idle
            || r.applied != live.applied
            || worker.evidence == r.evidence
        {
            self.mark_unknown(now, pool)?;
            return Err(Error::Evidence);
        }
        if let Some(c) = &r.after {
            if self.check_context(c, now).is_err()
                || c.evidence == r.evidence
                || c.evidence == worker.evidence
                || c.observed_ms < r.ticket.dispatched_ms
                || live.context_revision != Some(c.revision)
                || r.terminal == Terminal::Completed
                    && r.ticket
                        .plan
                        .context
                        .as_ref()
                        .is_some_and(|b| b.revision == c.revision)
                    && r.ticket.plan.action == Some(Action::Compact)
            {
                self.mark_unknown(now, pool)?;
                return Err(Error::Evidence);
            }
        }
        let before = r
            .ticket
            .plan
            .context
            .as_ref()
            .and_then(|c| reported(&c.occupied));
        let after = r.after.as_ref().and_then(|c| reported(&c.occupied));
        let outcome = if r.terminal == Terminal::FailedClean {
            Outcome::FailedClean
        } else {
            match r.ticket.plan.action.ok_or(Error::State)? {
                Action::Configure(s) => {
                    if matches_settings(s, r.applied) {
                        Outcome::Configured
                    } else {
                        Outcome::AppliedDifferent
                    }
                }
                Action::Compact => match (before, after) {
                    (Some(b), Some(a))
                        if b.checked_sub(a)
                            .is_some_and(|n| n >= self.policy.min_reduction) =>
                    {
                        Outcome::Completed
                    }
                    (Some(_), Some(_)) => Outcome::NoReduction,
                    _ => Outcome::CompletedUnmeasured,
                },
            }
        };
        let pool_outcome = if r.terminal == Terminal::Completed {
            l::Outcome::Completed
        } else {
            l::Outcome::FailedClean
        };
        if let Err(e) = pool.finish_maintenance(
            now,
            &r.ticket.plan.lease,
            self.instance,
            pool_outcome,
            worker,
        ) {
            self.mark_unknown(now, pool)?;
            return Err(e.into());
        }
        self.remember(&r.evidence);
        self.active = None;
        self.context = None;
        if let Some(c) = r.after {
            self.store_context(c);
        }
        if matches!(
            outcome,
            Outcome::FailedClean
                | Outcome::AppliedDifferent
                | Outcome::NoReduction
                | Outcome::CompletedUnmeasured
        ) {
            self.blocked = true;
        }
        let event = Event {
            ticket: r.ticket,
            outcome,
            before,
            after,
            applied: r.applied,
            accounting: r.accounting,
            evidence: r.evidence,
            at_ms: now,
        };
        self.events.push(event.clone());
        Ok(event)
    }
    /// A loss never becomes a successful compaction. Host must first
    /// reconcile the retired lifecycle run and independently observe the
    /// official session. No retry or native undo is authorized here.
    pub fn reconcile(
        &mut self,
        now: u64,
        pool: &Pool,
        ticket: &Ticket,
        evidence: EvidenceId,
        confirmed: bool,
        official_state_verified: bool,
    ) -> Result<(), Error> {
        self.clock(now)?;
        let a = self.active.as_ref().ok_or(Error::State)?;
        if &a.ticket != ticket
            || a.phase != Phase::Unknown
            || !confirmed
            || !official_state_verified
        {
            return Err(Error::Denied);
        }
        if !pool.retired().any(|r| {
            r.worker == ticket.plan.lease.worker
                && r.run == ticket.plan.lease.run
                && r.thread == self.session.thread
                && r.reconciliation.is_some()
        }) {
            return Err(Error::State);
        }
        self.fresh(&evidence)?;
        let event = Event {
            ticket: ticket.clone(),
            outcome: Outcome::Reconciled,
            before: ticket
                .plan
                .context
                .as_ref()
                .and_then(|c| reported(&c.occupied)),
            after: None,
            applied: Applied::Unknown,
            accounting: None,
            evidence: evidence.clone(),
            at_ms: now,
        };
        self.remember(&evidence);
        self.active = None;
        self.events.push(event);
        self.blocked = true;
        self.context = None;
        Ok(())
    }
    /// Explicit reset after a genuinely different context revision. Keep
    /// attempted revisions and lifetime history to prevent silent replay.
    pub fn reset(&mut self, now: u64, confirmed: bool, evidence: EvidenceId) -> Result<(), Error> {
        self.clock(now)?;
        if self.active.is_some() || !confirmed {
            return Err(Error::Denied);
        }
        let c = self.context.as_ref().ok_or(Error::State)?;
        if now.saturating_sub(c.observed_ms) >= MAX_TTL
            || self.attempted.iter().any(|(r, _)| *r == Some(c.revision))
        {
            return Err(Error::Stale);
        }
        self.fresh(&evidence)?;
        self.remember(&evidence);
        self.blocked = false;
        self.attempts = 0;
        Ok(())
    }
}
