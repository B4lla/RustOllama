//! Claude daemon-worker control plane, not an IPC endpoint. The caller must
//! authenticate OS-local human connections and mint action evidence. No model,
//! scheduler, remote transport, raw terminal bytes, tokens or CLI command API.
//! Session keys are correlation IDs, never bearer credentials.
use super::super::supervisor::{Status as SupervisorStatus, Stop};
use super::super::{AttemptId, EpochId, Phase};
use super::{Dispatcher, Error as DispatchError, Host, Origin, Request, Route, Ticket};
use crate::Scope;
use ai_domain::{EvidenceId, OwnerId};

#[derive(Clone, PartialEq, Eq)]
pub struct Principal {
    /// Verified by the daemon's authenticated local transport, not a string
    /// accepted from an untrusted request body.
    pub owner: OwnerId,
    pub connection: EvidenceId,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionKey {
    epoch: EpochId,
    serial: u64,
}
impl SessionKey {
    pub fn epoch(&self) -> &EpochId {
        &self.epoch
    }
    pub fn serial(&self) -> u64 {
        self.serial
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Idle,
    Review,
    Preparing,
    Suspended,
    Interactive,
    Stopping,
    Uncertain,
    RecoveryRequired,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Principal,
    Scope,
    Session,
    Sequence,
    Busy,
    Expired,
    Clock,
    Limit,
    Dispatch(DispatchError),
}
impl From<DispatchError> for Error {
    fn from(e: DispatchError) -> Self {
        Self::Dispatch(e)
    }
}
/// Redacted metadata only. Input flag is a sampled display state, never a
/// native input grant. No paths, Review, evidence, PID or terminal identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub session: Option<SessionKey>,
    pub stage: Stage,
    pub sampled_at_ms: u64,
    pub preview_expires_at_ms: Option<u64>,
    pub human_input_observed: bool,
    pub can_confirm: bool,
    pub can_resume: bool,
    pub can_stop: bool,
    pub disconnected: bool,
}
/// Internal host-only lifecycle projection, independent of any connected
/// principal. No session key, native path, terminal input or grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OwnerStatus {
    pub stage: Stage,
    pub sampled_at_ms: u64,
    pub has_controller_session: bool,
    pub recovery_required: bool,
    pub direct_child_exited: bool,
    pub can_reselect: bool,
}
struct Session {
    key: SessionKey,
    principal: Principal,
    ticket: Ticket,
    last_sequence: u64,
    last_local_sequence: u64,
    confirmed: bool,
    disconnected: bool,
    disconnect_failed: bool,
}
pub struct Control<H: Host> {
    dispatcher: Dispatcher<H>,
    epoch: EpochId,
    next_serial: u64,
    last_now: u64,
    session: Option<Session>,
    fault: bool,
}
impl<H: Host> Control<H> {
    /// The dispatcher already owns the strict native lifecycle. A fresh epoch
    /// is mandatory for each daemon worker; old keys cannot adopt a session.
    pub fn new(dispatcher: Dispatcher<H>, epoch: EpochId, now: u64) -> Result<Self, Error> {
        let s = dispatcher.status();
        if !s.durable
            || !s.terminal_required
            || dispatcher.active.is_some()
            || dispatcher.pending.is_some()
            || (!dispatcher.can_reselect() && !s.recovery_required)
        {
            return Err(Error::Busy);
        }
        Ok(Self {
            dispatcher,
            epoch,
            next_serial: 1,
            last_now: now,
            session: None,
            fault: false,
        })
    }
    fn principal(&self, p: &Principal) -> Result<(), Error> {
        if p.owner != self.dispatcher.selected().owner {
            return Err(Error::Principal);
        }
        Ok(())
    }
    fn clock(&mut self, now: u64) -> Result<(), Error> {
        if now < self.last_now {
            self.fault = true;
            // Do not suppress emergency cleanup on a broken clock. The
            // supervisor owns its own time and must revoke physical input.
            let _ = self.disconnect_internal(self.last_now);
            return Err(Error::Clock);
        }
        self.last_now = now;
        Ok(())
    }
    fn key(&self, p: &Principal, key: &SessionKey) -> Result<(), Error> {
        self.principal(p)?;
        let s = self.session.as_ref().ok_or(Error::Session)?;
        if &s.principal != p {
            return Err(Error::Principal);
        }
        if &s.key != key {
            return Err(Error::Session);
        }
        Ok(())
    }
    fn consume(&mut self, p: &Principal, key: &SessionKey, sequence: u64) -> Result<(), Error> {
        self.key(p, key)?;
        let s = self.session.as_mut().ok_or(Error::Session)?;
        if s.disconnected {
            return Err(Error::Principal);
        }
        if sequence == 0 || sequence <= s.last_sequence {
            return Err(Error::Sequence);
        }
        s.last_sequence = sequence;
        Ok(())
    }
    pub fn open(
        &mut self,
        p: Principal,
        scope: Scope,
        attempt: AttemptId,
        evidence: EvidenceId,
        expires_at_ms: u64,
        now: u64,
    ) -> Result<SessionKey, Error> {
        self.principal(&p)?;
        if &scope != self.dispatcher.selected_scope() {
            return Err(Error::Scope);
        }
        self.clock(now)?;
        if self.fault || self.session.is_some() || !self.dispatcher.can_reselect() {
            return Err(Error::Busy);
        }
        if now >= expires_at_ms {
            return Err(Error::Expired);
        }
        if evidence == p.connection {
            return Err(Error::Principal);
        }
        let next = self.next_serial.checked_add(1).ok_or(Error::Limit)?;
        let request = Request {
            route: Route::OfficialInteractiveCli,
            origin: Origin::LocalHuman,
            account: self.dispatcher.selected().clone(),
            scope,
            evidence,
        };
        let ticket = self
            .dispatcher
            .preview(request, attempt, expires_at_ms, now)?;
        let key = SessionKey {
            epoch: self.epoch.clone(),
            serial: self.next_serial,
        };
        self.next_serial = next;
        self.session = Some(Session {
            key: key.clone(),
            principal: p,
            ticket,
            last_sequence: 0,
            last_local_sequence: 0,
            confirmed: false,
            disconnected: false,
            disconnect_failed: false,
        });
        Ok(key)
    }
    pub fn confirm(
        &mut self,
        p: &Principal,
        key: &SessionKey,
        sequence: u64,
        evidence: EvidenceId,
        now: u64,
    ) -> Result<(), Error> {
        self.key(p, key)?;
        self.clock(now)?;
        if self.fault {
            return Err(Error::Busy);
        }
        self.consume(p, key, sequence)?;
        let s = self.session.as_ref().ok_or(Error::Session)?;
        if s.confirmed {
            return Err(Error::Busy);
        }
        if evidence == p.connection {
            return Err(Error::Principal);
        }
        if now >= s.ticket.expires_at_ms() {
            self.expire_preview()?;
            return Err(Error::Expired);
        }
        let ticket = s.ticket.clone();
        let result = self.dispatcher.confirm(&ticket, evidence, now);
        // If dispatcher rejected a duplicate/foreign evidence before effect,
        // keep the review; otherwise retain an active ticket until release.
        if self.dispatcher.active.as_ref() == Some(&ticket) {
            if let Some(s) = self.session.as_mut() {
                s.confirmed = true;
            }
        } else if self.dispatcher.pending.as_ref() != Some(&ticket) {
            // Recovery-only state is not an owned child. Do not retain a
            // fabricated active session that would block privileged recovery.
            self.session = None;
        }
        result.map_err(Error::from)
    }
    pub fn resume_prepared(
        &mut self,
        p: &Principal,
        key: &SessionKey,
        sequence: u64,
        now: u64,
    ) -> Result<(), Error> {
        self.key(p, key)?;
        self.clock(now)?;
        if self.fault {
            return Err(Error::Busy);
        }
        self.consume(p, key, sequence)?;
        let s = self.session.as_ref().ok_or(Error::Session)?;
        if !s.confirmed || !self.dispatcher.status().awaiting_resume {
            return Err(Error::Busy);
        }
        let ticket = s.ticket.clone();
        self.dispatcher.resume_prepared(&ticket, now)?;
        Ok(())
    }
    /// Separate sequence domain for trusted OS/UI gestures. Wire requests
    /// cannot reserve this sequence or provide input. Never retry a gesture.
    fn local_terminal(
        &mut self,
        p: &Principal,
        key: &SessionKey,
        sequence: u64,
        action: super::super::live_surface::local_panel::LocalAction,
        now: u64,
    ) -> Result<super::super::live_surface::local_panel::LocalResult, Error> {
        self.key(p, key)?;
        self.clock(now)?;
        if self.fault || !self.dispatcher.status().can_accept_human_input {
            return Err(Error::Busy);
        }
        if !action.valid() {
            return Err(Error::Principal);
        }
        let s = self.session.as_mut().ok_or(Error::Session)?;
        if !s.confirmed || s.disconnected {
            return Err(Error::Principal);
        }
        if sequence == 0 || sequence <= s.last_local_sequence {
            return Err(Error::Sequence);
        }
        s.last_local_sequence = sequence;
        let ticket = s.ticket.clone();
        self.dispatcher
            .local_terminal(&ticket, sequence, action, now)
            .map_err(Error::from)
    }
    pub fn stop_or_withdraw(
        &mut self,
        p: &Principal,
        key: &SessionKey,
        sequence: u64,
        now: u64,
    ) -> Result<(), Error> {
        self.key(p, key)?;
        self.clock(now)?;
        self.consume(p, key, sequence)?;
        let s = self.session.as_ref().ok_or(Error::Session)?;
        let ticket = s.ticket.clone();
        if s.confirmed {
            self.dispatcher.stop(&ticket, now)?;
        } else {
            self.dispatcher.withdraw(&ticket)?;
            self.session = None;
        }
        Ok(())
    }
    fn expire_preview(&mut self) -> Result<(), Error> {
        let s = self.session.as_ref().ok_or(Error::Session)?;
        if s.confirmed {
            return Err(Error::Busy);
        }
        let ticket = s.ticket.clone();
        self.dispatcher.withdraw(&ticket)?;
        self.session = None;
        Ok(())
    }
    fn disconnect_internal(&mut self, now: u64) -> Result<(), Error> {
        let Some(s) = self.session.as_mut() else {
            return Ok(());
        };
        if s.disconnected {
            return if s.disconnect_failed {
                Err(Error::Dispatch(DispatchError::Supervisor(
                    super::super::supervisor::Error::Uncertain,
                )))
            } else {
                Ok(())
            };
        }
        s.disconnected = true;
        let ticket = s.ticket.clone();
        let confirmed = s.confirmed;
        let result = if confirmed {
            self.dispatcher.stop(&ticket, now)
        } else {
            self.dispatcher.withdraw(&ticket)
        };
        if result.is_err() {
            if let Some(s) = self.session.as_mut() {
                s.disconnect_failed = true;
            }
        } else if !confirmed {
            self.session = None;
        }
        result.map_err(Error::from)
    }
    /// Trusted IPC owner calls once when the authenticated connection drops.
    /// No reconnect/adoption; the daemon continues polling cleanup privately.
    pub fn disconnected(&mut self, p: &Principal, now: u64) -> Result<(), Error> {
        self.principal(p)?;
        let Some(s) = self.session.as_ref() else {
            return Ok(());
        };
        if &s.principal != p {
            return Err(Error::Principal);
        }
        self.clock(now)?;
        self.disconnect_internal(now)
    }
    /// Dedicated worker polling independent of client connection. It must
    /// continue until process and terminal release are proved. No automatic
    /// restart, new account, resume or successful task completion.
    pub fn poll(&mut self, now: u64) -> Result<(), Error> {
        self.clock(now)?;
        if self
            .session
            .as_ref()
            .is_some_and(|s| !s.confirmed && now >= s.ticket.expires_at_ms())
        {
            self.expire_preview()?;
        }
        let result = self.dispatcher.tick(now);
        if self.session.as_ref().is_some_and(|s| s.confirmed) && self.dispatcher.can_reselect() {
            self.session = None;
        }
        result.map(|_| ()).map_err(Error::from)
    }
    /// Only privileged daemon owner calls recovery; no session key accepted.
    pub fn recover(&mut self, now: u64) -> Result<(), Error> {
        self.clock(now)?;
        if self.session.is_some() {
            return Err(Error::Busy);
        }
        self.dispatcher.recover_saved(now)?;
        Ok(())
    }
    /// The current connection can see its own session only. A different
    /// connection receives Busy, never another client's key or metadata.
    pub fn snapshot(&self, p: &Principal) -> Result<Snapshot, Error> {
        self.principal(p)?;
        if self.session.as_ref().is_some_and(|s| &s.principal != p) {
            return Err(Error::Busy);
        }
        let s = self.dispatcher.status();
        let stage = self.stage(s);
        let connected = self.session.as_ref().is_some_and(|s| !s.disconnected) && !self.fault;
        let review = stage == Stage::Review
            && connected
            && self
                .session
                .as_ref()
                .is_some_and(|session| self.last_now < session.ticket.expires_at_ms());
        let active = self.session.as_ref().is_some_and(|s| s.confirmed) && connected;
        let stoppable = active && self.dispatcher.active.is_some() && s.stop == Stop::NotRequested;
        Ok(Snapshot {
            session: self.session.as_ref().map(|s| s.key.clone()),
            stage,
            sampled_at_ms: self.last_now,
            preview_expires_at_ms: self
                .session
                .as_ref()
                .filter(|s| !s.confirmed)
                .map(|s| s.ticket.expires_at_ms()),
            human_input_observed: active && stage == Stage::Interactive && s.can_accept_human_input,
            can_confirm: review,
            can_resume: active && stage == Stage::Suspended && s.awaiting_resume,
            can_stop: review || stoppable,
            disconnected: self.session.as_ref().is_some_and(|s| s.disconnected),
        })
    }
    /// Correlation only for the currently interactive human attempt.
    pub(super) fn owner_attempt(&self) -> Option<&AttemptId> {
        let s = self.session.as_ref()?;
        if self.fault
            || s.disconnected
            || !s.confirmed
            || self.stage(self.dispatcher.status()) != Stage::Interactive
        {
            return None;
        }
        Some(s.ticket.attempt())
    }
    pub(super) fn owner_status(&self) -> OwnerStatus {
        let status = self.dispatcher.status();
        OwnerStatus {
            stage: self.stage(status),
            sampled_at_ms: self.last_now,
            has_controller_session: self.session.is_some(),
            recovery_required: status.recovery_required,
            direct_child_exited: status.direct_child_exited,
            can_reselect: !self.fault && self.session.is_none() && self.dispatcher.can_reselect(),
        }
    }
    fn stage(&self, s: SupervisorStatus) -> Stage {
        if s.recovery_required {
            return Stage::RecoveryRequired;
        }
        if self.fault || s.phase == Phase::Uncertain {
            return Stage::Uncertain;
        }
        if s.stop != Stop::NotRequested || s.phase == Phase::StopRequired {
            return Stage::Stopping;
        }
        match s.phase {
            Phase::Idle if self.session.as_ref().is_some_and(|s| !s.confirmed) => Stage::Review,
            Phase::Idle => Stage::Idle,
            Phase::Starting if s.awaiting_resume => Stage::Suspended,
            Phase::Starting => Stage::Preparing,
            Phase::Interactive => Stage::Interactive,
            Phase::StopRequired => Stage::Stopping,
            Phase::Uncertain => Stage::Uncertain,
        }
    }
}

/// Bounded local IPC payload adapter; the authenticated transport is external.
pub mod wire;
