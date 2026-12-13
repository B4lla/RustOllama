//! Claude-specific IPC payloads for a trusted local daemon. Not a listener,
//! authentication implementation or replacement for ai-ipc framing.
//! The caller owns authenticated peer identity, bounded framing, clock,
//! approval evidence and independent worker polling. Never route model,
//! scheduled or remote-node messages to this adapter.
use super::super::super::supervisor::Preview;
use super::super::super::{AttemptId, EpochId, Verified};
use super::super::Host;
use super::{Control, Error as ControlError, Principal, SessionKey, Snapshot, Stage};
use crate::{AccountKey, Scope};
use ai_domain::EvidenceId;
use serde::{Deserialize, Serialize};

pub const VERSION: u16 = 1;
pub const MAX_FRAME: usize = 4096;
const MAX_RECEIPTS: usize = 256;
const MAX_REVIEW_MS: u64 = 120_000;
const APPROVAL_WAIT_MS: u64 = 15_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Frame,
    Version,
    Sequence,
    Session,
    Denied,
    Expired,
    Clock,
    Closed,
    Limit,
    Busy,
    Uncertain,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    version: u16,
    sequence: u64,
    action: Command,
}
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Command {
    Status {},
    Open {},
    Confirm { session: WireKey },
    Resume { session: WireKey },
    Stop { session: WireKey },
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct WireKey {
    epoch: String,
    serial: u64,
}
impl WireKey {
    fn parse(self) -> Result<SessionKey, Error> {
        if self.serial == 0 {
            return Err(Error::Session);
        }
        Ok(SessionKey {
            epoch: EpochId::parse(&self.epoch).map_err(|_| Error::Session)?,
            serial: self.serial,
        })
    }
}
impl From<&SessionKey> for WireKey {
    fn from(k: &SessionKey) -> Self {
        Self {
            epoch: k.epoch().as_str().into(),
            serial: k.serial(),
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum WireStage {
    Idle,
    Review,
    Preparing,
    Suspended,
    Interactive,
    Stopping,
    Uncertain,
    RecoveryRequired,
}
impl From<Stage> for WireStage {
    fn from(s: Stage) -> Self {
        match s {
            Stage::Idle => Self::Idle,
            Stage::Review => Self::Review,
            Stage::Preparing => Self::Preparing,
            Stage::Suspended => Self::Suspended,
            Stage::Interactive => Self::Interactive,
            Stage::Stopping => Self::Stopping,
            Stage::Uncertain => Self::Uncertain,
            Stage::RecoveryRequired => Self::RecoveryRequired,
        }
    }
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WireSnapshot {
    session: Option<WireKey>,
    stage: WireStage,
    sampled_at_ms: u64,
    preview_expires_at_ms: Option<u64>,
    human_input_observed: bool,
    can_confirm: bool,
    can_resume: bool,
    can_stop: bool,
    disconnected: bool,
}
impl From<Snapshot> for WireSnapshot {
    fn from(s: Snapshot) -> Self {
        Self {
            session: s.session.as_ref().map(WireKey::from),
            stage: s.stage.into(),
            sampled_at_ms: s.sampled_at_ms,
            preview_expires_at_ms: s.preview_expires_at_ms,
            human_input_observed: s.human_input_observed,
            can_confirm: s.can_confirm,
            can_resume: s.can_resume,
            can_stop: s.can_stop,
            disconnected: s.disconnected,
        }
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Response {
    version: u16,
    sequence: u64,
    snapshot: WireSnapshot,
}
#[derive(Clone, PartialEq, Eq)]
pub enum Action {
    Open,
    Confirm(SessionKey),
    Resume(SessionKey),
}
/// Private broker-only view of the exact reviewed target. Never serialized
/// in wire replies, diagnostics or model-visible output. An authenticated
/// native approval UI must display the actual target and scope, and explain
/// the action; a session key alone is insufficient consent.
#[derive(Clone, PartialEq, Eq)]
pub enum ReviewedTarget {
    Proposed(Verified),
    Session(Preview),
}
impl ReviewedTarget {
    pub fn verified(&self) -> &Verified {
        match self {
            Self::Proposed(v) => v,
            Self::Session(p) => &p.review.verified,
        }
    }
}
/// Trusted server-side correlation, never deserialized from a client.
#[derive(Clone, PartialEq, Eq)]
pub struct Intent {
    pub principal: Principal,
    pub account: AccountKey,
    pub scope: Scope,
    pub worker_epoch: EpochId,
    pub sequence: u64,
    pub action: Action,
    pub reviewed: ReviewedTarget,
}
#[derive(Clone)]
pub struct OpenGrant {
    pub attempt: AttemptId,
    pub review_expires_at_ms: u64,
}
#[derive(Clone)]
pub struct Grant {
    pub intent: Intent,
    pub evidence: EvidenceId,
    pub valid_until_ms: u64,
    pub open: Option<OpenGrant>,
}
/// The local transport and authorization broker must implement this using
/// actual authenticated peer/gesture evidence, not accept fields from JSON.
/// No automatic approval based on possession of a session key.
pub trait Authority {
    fn now_ms(&self) -> Result<u64, Error>;
    fn authenticate_local_human(&mut self, principal: &Principal) -> Result<(), Error>;
    fn authorize(&mut self, intent: &Intent) -> Result<Grant, Error>;
    /// Poll the same exact approval without blocking the ownership loop.
    /// Implementations returning None must retain only that pending intent,
    /// never perform a provider effect, and cancel it on connection_closed.
    /// Legacy immediate authorities must also keep authorize bounded.
    fn poll_authorize(&mut self, intent: &Intent) -> Result<Option<Grant>, Error> {
        self.authorize(intent).map(Some)
    }
    /// Notification after the physical connection closes. Must revoke only
    /// this connection and never prevent independent native cleanup.
    fn connection_closed(&mut self, _principal: &Principal) -> Result<(), Error> {
        Ok(())
    }
    /// In-process UI event boundary only. Implementations must verify the
    /// exact event/session against native human input, not a caller's flag
    /// or possession of a session ID. Never log the key. Default deny.
    fn authenticate_terminal_event(
        &mut self,
        _principal: &Principal,
        _session: &SessionKey,
        _sequence: u64,
        _action: &super::super::super::live_surface::local_panel::LocalAction,
    ) -> Result<(), Error> {
        Err(Error::Denied)
    }
}
/// Per-connection decoder. Not serializable, never reused for reconnect.
/// Caller must invoke disconnect on EOF, failed response delivery or lost
/// ownership, then continue independently polling the Control.
struct PendingApproval {
    intent: Intent,
    deadline: u64,
}
pub struct Connection {
    principal: Principal,
    last_sequence: u64,
    last_now: u64,
    closed: bool,
    close_failed: bool,
    receipts: Vec<EvidenceId>,
    bound_epoch: Option<EpochId>,
    pending: Option<PendingApproval>,
}
impl Connection {
    pub fn new(principal: Principal, now: u64) -> Self {
        Self {
            principal,
            last_sequence: 0,
            last_now: now,
            closed: false,
            close_failed: false,
            receipts: Vec::new(),
            bound_epoch: None,
            pending: None,
        }
    }
    fn map(e: ControlError) -> Error {
        match e {
            ControlError::Principal | ControlError::Scope => Error::Denied,
            ControlError::Session => Error::Session,
            ControlError::Sequence => Error::Sequence,
            ControlError::Busy => Error::Busy,
            ControlError::Expired => Error::Expired,
            ControlError::Clock => Error::Clock,
            ControlError::Limit => Error::Limit,
            ControlError::Dispatch(_) => Error::Uncertain,
        }
    }
    fn sample<H: Host, A: Authority>(
        &mut self,
        control: &mut Control<H>,
        authority: &A,
    ) -> Result<u64, Error> {
        match authority.now_ms() {
            Ok(n) if n >= self.last_now && n >= control.last_now => {
                self.last_now = n;
                Ok(n)
            }
            _ => {
                let _ = self.disconnect(control);
                Err(Error::Clock)
            }
        }
    }
    fn authenticate<H: Host, A: Authority>(
        &mut self,
        control: &mut Control<H>,
        authority: &mut A,
    ) -> Result<u64, Error> {
        if authority.authenticate_local_human(&self.principal).is_err() {
            let _ = self.disconnect(control);
            return Err(Error::Denied);
        }
        self.sample(control, authority)
    }
    fn reviewed<H: Host>(
        &self,
        control: &Control<H>,
        action: &Action,
        now: u64,
    ) -> Result<ReviewedTarget, Error> {
        if control.fault {
            return Err(Error::Busy);
        }
        match action {
            Action::Open => {
                if !control.dispatcher.can_reselect() || control.session.is_some() {
                    return Err(Error::Busy);
                }
                control.principal(&self.principal).map_err(Self::map)?;
                let verified = control.dispatcher.pin.verified();
                verified.check(now).map_err(|_| Error::Expired)?;
                Ok(ReviewedTarget::Proposed(verified.clone()))
            }
            Action::Confirm(key) | Action::Resume(key) => {
                control.key(&self.principal, key).map_err(Self::map)?;
                let state = control.snapshot(&self.principal).map_err(Self::map)?;
                let allowed = match action {
                    Action::Confirm(_) => state.can_confirm,
                    Action::Resume(_) => state.can_resume,
                    _ => false,
                };
                if !allowed {
                    return Err(Error::Busy);
                }
                let session = control.session.as_ref().ok_or(Error::Session)?;
                let preview = &session.ticket.preview;
                if now >= preview.review.expires_at_ms {
                    return Err(Error::Expired);
                }
                preview
                    .review
                    .verified
                    .check(now)
                    .map_err(|_| Error::Expired)?;
                Ok(ReviewedTarget::Session(preview.clone()))
            }
        }
    }
    fn begin_approval<H: Host>(
        &mut self,
        control: &Control<H>,
        sequence: u64,
        action: Action,
    ) -> Result<(), Error> {
        if self.pending.is_some() {
            return Err(Error::Busy);
        }
        if self.receipts.len() >= MAX_RECEIPTS {
            return Err(Error::Limit);
        }
        let reviewed = self.reviewed(control, &action, self.last_now)?;
        let verified = reviewed.verified();
        let mut deadline = self
            .last_now
            .checked_add(APPROVAL_WAIT_MS)
            .ok_or(Error::Clock)?
            .min(verified.valid_until_ms)
            .min(verified.account.valid_until_ms);
        if let ReviewedTarget::Session(p) = &reviewed {
            deadline = deadline.min(p.review.expires_at_ms);
        }
        if self.last_now >= deadline {
            return Err(Error::Expired);
        }
        let intent = Intent {
            principal: self.principal.clone(),
            account: control.dispatcher.selected().clone(),
            scope: control.dispatcher.selected_scope().clone(),
            worker_epoch: control.epoch.clone(),
            sequence,
            action,
            reviewed,
        };
        self.pending = Some(PendingApproval { intent, deadline });
        Ok(())
    }
    fn reply<H: Host>(
        &self,
        control: &Control<H>,
        sequence: u64,
        status_poll_failed: bool,
    ) -> Result<Vec<u8>, Error> {
        let mut snapshot = control.snapshot(&self.principal).map_err(Self::map)?;
        if status_poll_failed {
            snapshot.human_input_observed = false;
            snapshot.can_confirm = false;
            snapshot.can_resume = false;
        }
        let bytes = serde_json::to_vec(&Response {
            version: VERSION,
            sequence,
            snapshot: snapshot.into(),
        })
        .map_err(|_| Error::Uncertain)?;
        if bytes.len() > MAX_FRAME {
            return Err(Error::Limit);
        }
        Ok(bytes)
    }
    fn awaiting_approval(&self) -> bool {
        self.pending.is_some()
    }
    /// Poll once. Consume the pending intent before any provider effect.
    /// No response or effect while a genuine native approval is pending.
    fn poll_pending<H: Host, A: Authority>(
        &mut self,
        control: &mut Control<H>,
        authority: &mut A,
    ) -> Result<Option<Vec<u8>>, Error> {
        if self.closed {
            return Err(Error::Closed);
        }
        let now = self.authenticate(control, authority)?;
        let pending = self.pending.as_ref().ok_or(Error::Sequence)?;
        if now >= pending.deadline {
            return Err(Error::Expired);
        }
        let intent = pending.intent.clone();
        let deadline = pending.deadline;
        if self.bound_epoch.as_ref() != Some(&control.epoch)
            || intent.worker_epoch != control.epoch
            || self.reviewed(control, &intent.action, now)? != intent.reviewed
        {
            return Err(Error::Denied);
        }
        let grant = authority.poll_authorize(&intent)?;
        let now = self.authenticate(control, authority)?;
        if now >= deadline {
            return Err(Error::Expired);
        }
        if self.reviewed(control, &intent.action, now)? != intent.reviewed {
            return Err(Error::Denied);
        }
        let Some(grant) = grant else {
            return Ok(None);
        };
        // No second grant or native effect is possible even on lost ACK.
        self.pending.take();
        if grant.intent != intent
            || grant.evidence == self.principal.connection
            || self.receipts.contains(&grant.evidence)
            || !control.dispatcher.pin.separate(&grant.evidence)
        {
            return Err(Error::Denied);
        }
        if now >= grant.valid_until_ms {
            return Err(Error::Expired);
        }
        match (&intent.action, &grant.open) {
            (Action::Open, Some(open))
                if open.review_expires_at_ms > now
                    && open.review_expires_at_ms <= grant.valid_until_ms
                    && open.review_expires_at_ms <= intent.reviewed.verified().valid_until_ms
                    && open.review_expires_at_ms - now <= MAX_REVIEW_MS => {}
            (Action::Confirm(_) | Action::Resume(_), None) => {}
            _ => return Err(Error::Denied),
        }
        self.receipts.push(grant.evidence.clone());
        match intent.action {
            Action::Open => {
                let open = grant.open.ok_or(Error::Denied)?;
                control
                    .open(
                        self.principal.clone(),
                        grant.intent.scope,
                        open.attempt,
                        grant.evidence,
                        open.review_expires_at_ms,
                        now,
                    )
                    .map_err(Self::map)?;
            }
            Action::Confirm(key) => {
                control
                    .confirm(&self.principal, &key, intent.sequence, grant.evidence, now)
                    .map_err(Self::map)?;
            }
            Action::Resume(key) => {
                control
                    .resume_prepared(&self.principal, &key, intent.sequence, now)
                    .map_err(Self::map)?;
            }
        }
        self.sample(control, authority)?;
        Ok(Some(self.reply(control, intent.sequence, false)?))
    }
    /// Accept one already bounded frame, consume its sequence once, and
    /// either return metadata or retain exactly one pending approval.
    fn begin<H: Host, A: Authority>(
        &mut self,
        control: &mut Control<H>,
        authority: &mut A,
        raw: &[u8],
    ) -> Result<Option<Vec<u8>>, Error> {
        if self.closed {
            return Err(Error::Closed);
        }
        if self.pending.is_some() {
            return Err(Error::Busy);
        }
        if self
            .bound_epoch
            .as_ref()
            .is_some_and(|epoch| epoch != &control.epoch)
        {
            self.closed = true;
            self.close_failed = true;
            return Err(Error::Session);
        }
        if raw.is_empty() || raw.len() > MAX_FRAME {
            return Err(Error::Frame);
        }
        let msg: Envelope = serde_json::from_slice(raw).map_err(|_| Error::Frame)?;
        if msg.version != VERSION {
            return Err(Error::Version);
        }
        let expected = self.last_sequence.checked_add(1).ok_or(Error::Limit)?;
        if msg.sequence != expected {
            return Err(Error::Sequence);
        }
        self.last_sequence = expected;
        let now = self.authenticate(control, authority)?;
        control.principal(&self.principal).map_err(Self::map)?;
        self.bound_epoch = Some(control.epoch.clone());
        match msg.action {
            Command::Status {} => {
                let failed = control.poll(now).is_err();
                self.sample(control, authority)?;
                return self.reply(control, msg.sequence, failed).map(Some);
            }
            Command::Stop { session } => {
                let key = session.parse()?;
                control
                    .stop_or_withdraw(&self.principal, &key, msg.sequence, now)
                    .map_err(Self::map)?;
                self.sample(control, authority)?;
                return self.reply(control, msg.sequence, false).map(Some);
            }
            Command::Open {} => self.begin_approval(control, msg.sequence, Action::Open)?,
            Command::Confirm { session } => {
                self.begin_approval(control, msg.sequence, Action::Confirm(session.parse()?))?
            }
            Command::Resume { session } => {
                self.begin_approval(control, msg.sequence, Action::Resume(session.parse()?))?
            }
        }
        self.poll_pending(control, authority)
    }
    /// Immediate-only compatibility API. Deferred authorities require the
    /// framed Worker; never block or retry a pending request here.
    pub fn handle<H: Host, A: Authority>(
        &mut self,
        control: &mut Control<H>,
        authority: &mut A,
        raw: &[u8],
    ) -> Result<Vec<u8>, Error> {
        match self.begin(control, authority, raw) {
            Ok(Some(reply)) => Ok(reply),
            Ok(None) => {
                let _ = authority.connection_closed(&self.principal);
                let _ = self.disconnect(control);
                Err(Error::Busy)
            }
            Err(e) => {
                // A failed pending poll may have left an active native dialog.
                // The immediate-only adapter has no owner to cancel it later.
                if self.pending.is_some() {
                    let _ = authority.connection_closed(&self.principal);
                    let _ = self.disconnect(control);
                }
                Err(e)
            }
        }
    }
    /// Called by the owner on EOF/write failure. Use the last trusted sample
    /// for cleanup only if the clock is broken. No automatic effect retry.
    pub fn disconnect<H: Host>(&mut self, control: &mut Control<H>) -> Result<(), Error> {
        if self.closed {
            return if self.close_failed {
                Err(Error::Uncertain)
            } else {
                Ok(())
            };
        }
        self.closed = true;
        self.pending.take();
        match &self.bound_epoch {
            None => return Ok(()),
            Some(epoch) if epoch != &control.epoch => {
                self.close_failed = true;
                return Err(Error::Session);
            }
            Some(_) => {}
        }
        let result = control
            .disconnected(&self.principal, self.last_now.max(control.last_now))
            .map_err(Self::map);
        self.close_failed = result.is_err();
        result
    }
}

/// Nonblocking framed connection owner; OS listener and authority remain external.
pub mod worker;

/// Typed metadata-only client for a trusted local human UI.
pub mod client;
