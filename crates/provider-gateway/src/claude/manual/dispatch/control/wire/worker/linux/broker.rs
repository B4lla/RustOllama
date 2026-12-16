//! Process-pinned local human broker. A trusted launcher supplies the exact
//! UI identity; kernel SO_PEERCRED is a prerequisite, never human consent.
//! The native UI implementation must authenticate actual focus/user presence
//! and explicitly approve the reviewed target. No default approving backend.
use super::{Admission, Error as AdmissionError, PeerIdentity};
use crate::claude::manual::{
    AttemptId, ProcessRef,
    dispatch::control::{
        Principal, SessionKey,
        wire::{Action, Authority, Error, Grant, Intent, OpenGrant},
    },
    live_surface::{Clock, local_panel::LocalAction},
    os_identity::pidfd::Retained,
};
use ai_domain::{EvidenceId, OwnerId};
use std::{cell::RefCell, path::PathBuf, rc::Rc};

const APPROVAL_MS: u64 = 15_000;
const REVIEW_MS: u64 = 120_000;
const MAX_APPROVALS: usize = 256;

/// Trusted native UI boundary. The methods must be bounded and must not
/// open model/web routes, record keys, or approve from wire fields alone.
/// A real native UI and event-origin implementation are still required.
pub trait NativeUi {
    fn present(&mut self, intent: &Intent) -> Result<(), Error>;
    /// Return None while the displayed exact intent awaits a genuine human
    /// decision. Must be nonblocking; no nested modal loop or sleep.
    fn poll_approval(&mut self, intent: &Intent) -> Result<Option<()>, Error>;
    fn cancel_approval(&mut self, intent: &Intent) -> Result<(), Error>;
    fn verify_event(
        &mut self,
        session: &SessionKey,
        sequence: u64,
        action: &LocalAction,
    ) -> Result<(), Error>;
    fn present_is_live(&mut self) -> Result<(), Error>;
}
struct State<C: Clock, U: NativeUi> {
    clock: C,
    ui: U,
    owner: OwnerId,
    uid: u32,
    process: ProcessRef,
    executable: PathBuf,
    retained: Retained,
    principal: Option<Principal>,
    last_now: u64,
    revoked: bool,
    admitted: bool,
    last_approval: u64,
    approval_count: usize,
    last_event: Option<(SessionKey, u64)>,
    pending: Option<(Intent, u64)>,
}
/// The two halves share one state in the owning local event loop. No
/// threads, cross-process secret or serializable bearer ticket.
pub struct Admit<C: Clock, U: NativeUi>(Rc<RefCell<State<C, U>>>);
pub struct Broker<C: Clock, U: NativeUi>(Rc<RefCell<State<C, U>>>);
pub struct Revocation<C: Clock, U: NativeUi>(Rc<RefCell<State<C, U>>>);
fn nonce(prefix: &str) -> Result<String, Error> {
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|_| Error::Denied)?;
    let mut value = String::from(prefix);
    for b in random {
        use std::fmt::Write;
        write!(&mut value, "{b:02x}").map_err(|_| Error::Denied)?;
    }
    Ok(value)
}
impl<C: Clock, U: NativeUi> State<C, U> {
    fn sample(&mut self) -> Result<u64, Error> {
        let now = self.clock.now_ms().map_err(|_| Error::Clock)?;
        if now < self.last_now {
            self.revoked = true;
            return Err(Error::Clock);
        }
        self.last_now = now;
        Ok(now)
    }
    fn process_live(&self) -> Result<(), Error> {
        if self.revoked {
            return Err(Error::Denied);
        }
        self.retained
            .require_alive(Some(&self.executable))
            .map_err(|_| Error::Denied)
    }
    fn cancel(&mut self) -> Result<(), Error> {
        if let Some((intent, _)) = self.pending.take() {
            self.ui.cancel_approval(&intent)?;
        }
        Ok(())
    }
    fn authenticate(&mut self, p: &Principal) -> Result<u64, Error> {
        let result = (|| {
            if self.principal.as_ref() != Some(p) || p.owner != self.owner {
                return Err(Error::Denied);
            }
            self.process_live()?;
            self.sample()?;
            self.ui.present_is_live()?;
            self.process_live()?;
            self.sample()
        })();
        if result.is_err() {
            self.revoked = true;
        }
        result
    }
}
/// Construct from trusted launcher metadata, not client-supplied PID/path.
/// One connection per broker lifetime; reconnect requires a new owner after
/// independent session release. All callbacks execute on the owning loop.
pub fn bind<C: Clock, U: NativeUi>(
    clock: C,
    ui: U,
    owner: OwnerId,
    process: ProcessRef,
    executable: PathBuf,
) -> Result<(Admit<C, U>, Broker<C, U>, Revocation<C, U>), Error> {
    let uid = ai_ipc::linux::local_uid().map_err(|_| Error::Denied)?;
    let now = clock.now_ms().map_err(|_| Error::Clock)?;
    let retained = Retained::open(&process, Some(&executable)).map_err(|_| Error::Denied)?;
    let mut state = State {
        clock,
        ui,
        owner,
        uid,
        process,
        executable,
        retained,
        principal: None,
        last_now: now,
        revoked: false,
        admitted: false,
        last_approval: 0,
        approval_count: 0,
        last_event: None,
        pending: None,
    };
    state.process_live()?;
    state.ui.present_is_live()?;
    state.process_live()?;
    state.sample()?;
    let shared = Rc::new(RefCell::new(state));
    Ok((
        Admit(shared.clone()),
        Broker(shared.clone()),
        Revocation(shared),
    ))
}
impl<C: Clock, U: NativeUi> Admission for Admit<C, U> {
    fn principal(&mut self, peer: PeerIdentity) -> Result<Principal, AdmissionError> {
        let mut s = self
            .0
            .try_borrow_mut()
            .map_err(|_| AdmissionError::Denied)?;
        if s.revoked
            || s.admitted
            || peer.uid != s.uid
            || u32::try_from(peer.pid).ok() != Some(s.process.pid)
        {
            return Err(AdmissionError::Denied);
        }
        s.process_live().map_err(|_| AdmissionError::Denied)?;
        s.ui.present_is_live().map_err(|_| AdmissionError::Denied)?;
        s.process_live().map_err(|_| AdmissionError::Denied)?;
        s.sample().map_err(|_| AdmissionError::Denied)?;
        let connection =
            EvidenceId::parse(&nonce("claude-peer-").map_err(|_| AdmissionError::Denied)?)
                .map_err(|_| AdmissionError::Denied)?;
        let principal = Principal {
            owner: s.owner.clone(),
            connection,
        };
        s.admitted = true;
        s.principal = Some(principal.clone());
        Ok(principal)
    }
}
impl<C: Clock, U: NativeUi> Authority for Broker<C, U> {
    fn now_ms(&self) -> Result<u64, Error> {
        let mut s = self.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        s.sample()
    }
    fn authenticate_local_human(&mut self, p: &Principal) -> Result<(), Error> {
        self.0
            .try_borrow_mut()
            .map_err(|_| Error::Busy)?
            .authenticate(p)
            .map(|_| ())
    }
    fn connection_closed(&mut self, p: &Principal) -> Result<(), Error> {
        let mut s = self.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        // A prior explicit revocation already destroyed the principal.
        if s.revoked && s.principal.is_none() {
            return Ok(());
        }
        if s.principal.as_ref() != Some(p) {
            return Err(Error::Denied);
        }
        s.revoked = true;
        s.principal = None;
        s.last_event = None;
        s.cancel()
    }
    fn authorize(&mut self, intent: &Intent) -> Result<Grant, Error> {
        self.poll_authorize(intent)?.ok_or(Error::Busy)
    }
    fn poll_authorize(&mut self, intent: &Intent) -> Result<Option<Grant>, Error> {
        let mut s = self.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let before = s.authenticate(&intent.principal)?;
        if intent.account.owner != s.owner
            || intent.scope.owner != s.owner
            || intent.account != intent.reviewed.verified().account.key
            || intent.scope != intent.reviewed.verified().account.scope
            || intent.sequence == 0
        {
            return Err(Error::Denied);
        }
        match &intent.action {
            Action::Open => {}
            Action::Confirm(key) | Action::Resume(key) if key.epoch() == &intent.worker_epoch => {}
            _ => return Err(Error::Denied),
        }
        let deadline = if let Some((old, deadline)) = &s.pending {
            if old != intent {
                return Err(Error::Denied);
            }
            *deadline
        } else {
            if intent.sequence <= s.last_approval || s.approval_count >= MAX_APPROVALS {
                return Err(Error::Denied);
            }
            let deadline = before.checked_add(APPROVAL_MS).ok_or(Error::Clock)?;
            s.last_approval = intent.sequence;
            s.approval_count += 1;
            // Record the intent before showing it; close cancels even if
            // presentation fails after making a visible dialog.
            s.pending = Some((intent.clone(), deadline));
            s.ui.present(intent)?;
            deadline
        };
        if before >= deadline {
            s.cancel()?;
            return Err(Error::Expired);
        }
        let decision = s.ui.poll_approval(intent)?;
        let after = s.authenticate(&intent.principal)?;
        if after >= deadline {
            s.cancel()?;
            return Err(Error::Expired);
        }
        if decision.is_none() {
            return Ok(None);
        }
        s.pending.take();
        let verified = intent.reviewed.verified();
        let limit = verified.valid_until_ms.min(verified.account.valid_until_ms);
        // Initial consent and the resulting review are distinct from the
        // short wait for a click. A one-use Open grant may cover the bounded
        // review window; Confirm and Resume require separate fresh consent.
        let lease = if matches!(&intent.action, Action::Open) {
            REVIEW_MS
        } else {
            APPROVAL_MS
        };
        let valid_until_ms = after.checked_add(lease).ok_or(Error::Clock)?.min(limit);
        if after >= valid_until_ms {
            return Err(Error::Expired);
        }
        let evidence = EvidenceId::parse(&nonce("claude-human-")?).map_err(|_| Error::Denied)?;
        let open = if matches!(&intent.action, Action::Open) {
            Some(OpenGrant {
                attempt: AttemptId::parse(&nonce("claude-attempt-")?).map_err(|_| Error::Denied)?,
                review_expires_at_ms: valid_until_ms,
            })
        } else {
            None
        };
        Ok(Some(Grant {
            intent: intent.clone(),
            evidence,
            valid_until_ms,
            open,
        }))
    }
    fn authenticate_terminal_event(
        &mut self,
        p: &Principal,
        key: &SessionKey,
        sequence: u64,
        action: &LocalAction,
    ) -> Result<(), Error> {
        let mut s = self.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        s.authenticate(p)?;
        if sequence == 0
            || !action.valid()
            || s.last_event.as_ref().is_some_and(|(k, n)| {
                k.epoch() != key.epoch()
                    || k.serial() > key.serial()
                    || (k == key && sequence <= *n)
            })
        {
            return Err(Error::Sequence);
        }
        s.last_event = Some((key.clone(), sequence));
        s.ui.verify_event(key, sequence, action)?;
        s.authenticate(p)?;
        Ok(())
    }
}
impl<C: Clock, U: NativeUi> Revocation<C, U> {
    /// Explicit local UI focus/owner loss. Next worker authentication fails;
    /// the service must continue polling and stopping retained resources.
    pub fn revoke(&self) -> Result<(), Error> {
        let mut s = self.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        s.revoked = true;
        s.principal = None;
        s.last_event = None;
        s.cancel()
    }
}
