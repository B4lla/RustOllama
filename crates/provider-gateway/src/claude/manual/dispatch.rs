//! Narrow host-side dispatcher for the official interactive Claude route.
//! Not IPC, UI authentication or a global provider router. No automatic
//! account rotation, model/scheduler invocation, API fallback or command I/O.
use super::authorization::{self, Authority, AuthorizedHost, Pin};
use super::capability_policy::Route;
use super::config_review;
use super::host::{Platform, PreparedHost};
use super::journal::Journal;
use super::native::Profiles;
use super::observed::ObservedHost;
use super::supervisor::{self, Host, Preview, Status, Supervisor};
use super::{AttemptId, EpochId, Phase, Verified};
use crate::{AccountKey, Scope};
use ai_domain::EvidenceId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    LocalHuman,
    Model,
    Scheduled,
    Remote,
}
#[derive(Clone, PartialEq, Eq)]
pub struct Request {
    pub route: Route,
    pub origin: Origin,
    pub account: AccountKey,
    pub scope: Scope,
    /// Separate authenticated request, not the confirmation of the preview.
    pub evidence: EvidenceId,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Policy,
    Scope,
    Busy,
    Correlation,
    Evidence,
    Limit,
    Account(authorization::Error),
    Supervisor(supervisor::Error),
}
impl From<supervisor::Error> for Error {
    fn from(e: supervisor::Error) -> Self {
        Self::Supervisor(e)
    }
}
impl From<authorization::Error> for Error {
    fn from(e: authorization::Error) -> Self {
        Self::Account(e)
    }
}
/// Trusted host only. Do not serialize the internal preview to model/remote
/// clients. A future daemon maps opaque tickets to authenticated UI actions.
#[derive(Clone, PartialEq, Eq)]
pub struct Ticket {
    request: Request,
    preview: Preview,
}
impl Ticket {
    pub fn account(&self) -> &AccountKey {
        &self.request.account
    }
    pub fn scope(&self) -> &Scope {
        &self.request.scope
    }
    pub fn expires_at_ms(&self) -> u64 {
        self.preview.review.expires_at_ms
    }
    pub fn attempt(&self) -> &AttemptId {
        &self.preview.review.attempt
    }
}
pub struct Dispatcher<H: Host> {
    supervisor: Supervisor<H>,
    pin: Pin,
    pending: Option<Ticket>,
    active: Option<Ticket>,
    consumed: Vec<EvidenceId>,
}
pub type NativeDispatcher<P, A> = Dispatcher<AuthorizedHost<ObservedHost<PreparedHost<P>>, A>>;
impl<P: Platform, A: Authority> NativeDispatcher<P, A> {
    /// Only exposed constructor composes strict durable terminal, native OS
    /// observations, filesystem/config preflight and an account pin. No
    /// concrete production Platform or Authority is supplied by this crate.
    #[allow(clippy::too_many_arguments)]
    pub fn native(
        platform: P,
        profiles: Profiles,
        observer: Box<dyn config_review::Observer>,
        authority: A,
        pin: Pin,
        epoch: EpochId,
        now: u64,
        journal: Journal,
    ) -> Result<Self, Error> {
        let prepared = PreparedHost::new(platform, profiles).with_config_observer(observer);
        let observed = ObservedHost::new(prepared);
        let host = AuthorizedHost::new(observed, authority, pin.clone(), now)?;
        let supervisor = Supervisor::durable_terminal(host, epoch, now, journal)?;
        Self::from_supervisor(supervisor, pin)
    }
}
impl<H: Host> Dispatcher<H> {
    fn from_supervisor(supervisor: Supervisor<H>, pin: Pin) -> Result<Self, Error> {
        let status = supervisor.status();
        if !status.durable || !status.terminal_required {
            return Err(Error::Policy);
        }
        Ok(Self {
            supervisor,
            pin,
            pending: None,
            active: None,
            consumed: Vec::new(),
        })
    }
    pub fn status(&self) -> Status {
        self.supervisor.status()
    }
    pub fn selected(&self) -> &AccountKey {
        &self.pin.verified().account.key
    }
    pub fn selected_scope(&self) -> &Scope {
        &self.pin.verified().account.scope
    }
    fn check_request(&self, request: &Request) -> Result<(), Error> {
        if request.route != Route::OfficialInteractiveCli || request.origin != Origin::LocalHuman {
            return Err(Error::Policy);
        }
        let v = self.pin.verified();
        if request.account != v.account.key || request.scope != v.account.scope {
            return Err(Error::Scope);
        }
        if !self.pin.separate(&request.evidence) {
            return Err(Error::Evidence);
        }
        Ok(())
    }
    // Bounded incarnation-local replay protection. The authenticated broker
    // must independently prevent reuse across process restarts.
    fn consume(&mut self, evidence: &EvidenceId) -> Result<(), Error> {
        if self.consumed.contains(evidence) {
            return Err(Error::Evidence);
        }
        if self.consumed.len() >= 1024 {
            return Err(Error::Limit);
        }
        self.consumed.push(evidence.clone());
        Ok(())
    }
    pub fn preview(
        &mut self,
        request: Request,
        attempt: AttemptId,
        expires: u64,
        now: u64,
    ) -> Result<Ticket, Error> {
        self.check_request(&request)?;
        if !self.can_reselect() {
            return Err(Error::Busy);
        }
        self.consume(&request.evidence)?;
        let v: Verified = self.pin.verified().clone();
        let preview = self.supervisor.preview(attempt, v, expires, now)?;
        if request.evidence == preview.isolation.evidence {
            self.supervisor.withdraw(&preview)?;
            return Err(Error::Evidence);
        }
        let ticket = Ticket { request, preview };
        self.pending = Some(ticket.clone());
        Ok(ticket)
    }
    pub fn withdraw(&mut self, ticket: &Ticket) -> Result<(), Error> {
        if self.pending.as_ref() != Some(ticket) {
            return Err(Error::Correlation);
        }
        self.supervisor.withdraw(&ticket.preview)?;
        self.pending = None;
        Ok(())
    }
    pub fn confirm(
        &mut self,
        ticket: &Ticket,
        confirmation: EvidenceId,
        now: u64,
    ) -> Result<(), Error> {
        if self.pending.as_ref() != Some(ticket) {
            return Err(Error::Correlation);
        }
        if confirmation == ticket.request.evidence || !self.pin.separate(&confirmation) {
            return Err(Error::Evidence);
        }
        self.consume(&confirmation)?;
        // Consume controller preview before the supervisor call. If anything
        // fails, never reuse the same confirmation/preview on this boundary.
        self.pending = None;
        let result = self.supervisor.launch(&ticket.preview, confirmation, now);
        if self.supervisor.owns_preview(&ticket.preview) {
            self.active = Some(ticket.clone());
        } else if result.is_err() {
            let _ = self.supervisor.withdraw(&ticket.preview);
        }
        result.map_err(Error::from)
    }
    pub fn resume_prepared(&mut self, ticket: &Ticket, now: u64) -> Result<(), Error> {
        if self.active.as_ref() != Some(ticket) {
            return Err(Error::Correlation);
        }
        self.supervisor.resume_prepared(&ticket.preview, now)?;
        Ok(())
    }
    /// Local event path is private to the trusted controller; no general
    /// terminal or mutable platform handle is exposed to the caller.
    fn local_terminal(
        &mut self,
        ticket: &Ticket,
        sequence: u64,
        action: super::live_surface::local_panel::LocalAction,
        now: u64,
    ) -> Result<super::live_surface::local_panel::LocalResult, Error> {
        if self.active.as_ref() != Some(ticket) {
            return Err(Error::Correlation);
        }
        self.supervisor
            .local_terminal(&ticket.preview, sequence, action, now)
            .map_err(Error::from)
    }
    /// Cleanup is deliberately independent of current authorization, so an
    /// expired or revoked login never prevents stopping an owned process.
    pub fn stop(&mut self, ticket: &Ticket, now: u64) -> Result<(), Error> {
        if self.active.as_ref() != Some(ticket) {
            return Err(Error::Correlation);
        }
        self.supervisor.stop(&ticket.preview, now)?;
        Ok(())
    }
    pub fn tick(&mut self, now: u64) -> Result<Status, Error> {
        let result = self.supervisor.tick(now);
        let status = self.supervisor.status();
        if status.phase == Phase::Idle && !status.recovery_required {
            self.active = None;
        }
        result.map_err(Error::from)
    }
    /// Privileged worker recovery, not an action exposed to user/model IPC.
    /// No account adoption or execution: the durable journal may refer to a
    /// different, expired or revoked account after a daemon restart.
    pub fn recover_saved(&mut self, now: u64) -> Result<(), Error> {
        if self.active.is_some() || self.pending.is_some() {
            return Err(Error::Busy);
        }
        self.supervisor.recover_saved(now)?;
        Ok(())
    }
    /// Re-selection requires a new pin/owner and the same global journal.
    /// Never change the current account in a live or uncertain worker.
    pub fn can_reselect(&self) -> bool {
        let s = self.supervisor.status();
        s.phase == Phase::Idle
            && !s.recovery_required
            && self.pending.is_none()
            && self.active.is_none()
    }
}

#[cfg(test)]
mod tests;

/// Trusted daemon-worker session control; no IPC transport or UI.
pub mod control;
