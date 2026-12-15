//! F12b/F13 lease-bound native dispatch lab, not a vendor transport.
//! A trusted host must serialize revocation, schema encoding and I/O.
pub mod transport;

use super::sessions::{Book, NativeRef, PendingRun};
use super::{
    Digest, Error as LifecycleError, Lease, Observation, Outcome, Pool, State, Surface, Uncertain,
};
use crate::{AccountSnapshot, Negotiated, codex};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Lifecycle(LifecycleError),
    Protocol(codex::Error),
    State,
    Identity,
    Transport,
}
impl From<LifecycleError> for Error {
    fn from(e: LifecycleError) -> Self {
        Self::Lifecycle(e)
    }
}
impl From<codex::Error> for Error {
    fn from(e: codex::Error) -> Self {
        Self::Protocol(e)
    }
}

/// The host must independently verify this mapping; neither field is a credential.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeLink {
    pub protocol: codex::NativeThreadRef,
    pub mapping: NativeRef,
}

/// Acknowledged turn metadata retained for this one dispatch even after
/// the protocol session clears its active turn. No output or credential.
#[derive(Clone, PartialEq, Eq)]
pub struct TurnReceipt {
    turn: codex::NativeTurnRef,
    accepted_ms: u64,
    terminal: Option<(codex::Outcome, u64)>,
}
impl TurnReceipt {
    pub fn turn(&self) -> &codex::NativeTurnRef {
        &self.turn
    }
    pub fn accepted_ms(&self) -> u64 {
        self.accepted_ms
    }
    pub fn terminal(&self) -> Option<(codex::Outcome, u64)> {
        self.terminal
    }
    fn finish(
        &mut self,
        turn: &codex::NativeTurnRef,
        outcome: codex::Outcome,
        now: u64,
    ) -> Result<(), Error> {
        if &self.turn != turn
            || self.terminal.is_some()
            || now < self.accepted_ms
            || outcome == codex::Outcome::Unknown
        {
            return Err(Error::State);
        }
        self.terminal = Some((outcome, now));
        Ok(())
    }
}

/// Exclusive claim on one Book admission and Pool lease. No retries or fallback.
/// Abandonment requires explicit abort or supervisor expiry/reconciliation.
pub struct CodexDispatch {
    lease: Lease,
    pending: PendingRun,
    session: codex::Session,
    native_bound: bool,
    attempted: bool,
    terminal: Option<codex::Outcome>,
    receipt: Option<TurnReceipt>,
}
impl CodexDispatch {
    pub fn open(
        pool: &mut Pool,
        book: &Book,
        now: u64,
        lease: Lease,
        session: codex::Session,
        link: Option<&NativeLink>,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        policy: Digest,
    ) -> Result<Self, Error> {
        pool.revalidate(now, &lease, account, negotiated, policy)?;
        let w = pool.worker(lease.worker)?;
        if w.review.surface != Surface::CodexAppServer || session.thread() != &w.thread {
            return Err(Error::Identity);
        }
        let pending = book.pending_run(w.thread.id()).ok_or(Error::State)?.clone();
        if pending.worker != lease.worker
            || pending.run != lease.run
            || pending.segment.thread != w.thread
            || pending.segment.policy_revision != policy
        {
            return Err(Error::Identity);
        }
        if w.dispatch_claimed
            || w.maintenance.is_some()
            || session.pending().is_some()
            || !matches!(
                session.phase(),
                codex::Phase::Cold | codex::Phase::Ready | codex::Phase::ThreadReady
            )
        {
            return Err(Error::State);
        }
        let native_bound = match (
            book.native_ref(w.thread.id()),
            session.native_thread(),
            link,
        ) {
            (None, None, None)
                if matches!(session.phase(), codex::Phase::Cold | codex::Phase::Ready) =>
            {
                false
            }
            (Some(mapping), Some(protocol), Some(link))
                if mapping == &link.mapping && protocol == &link.protocol =>
            {
                true
            }
            _ => return Err(Error::Identity),
        };
        pool.worker_mut(lease.worker)?.dispatch_claimed = true;
        Ok(Self {
            lease,
            pending,
            session,
            native_bound,
            attempted: false,
            terminal: None,
            receipt: None,
        })
    }

    pub fn phase(&self) -> codex::Phase {
        self.session.phase()
    }
    pub(crate) fn native_bound(&self) -> bool {
        self.native_bound
    }
    pub(crate) fn receipt(&self) -> Option<&TurnReceipt> {
        self.receipt.as_ref()
    }
    pub fn pending(&self) -> Option<&codex::Ticket> {
        self.session.pending()
    }
    pub fn terminal(&self) -> Option<codex::Outcome> {
        self.terminal
    }
    fn active(&self, pool: &mut Pool, now: u64) -> Result<(), Error> {
        pool.advance(now)?;
        let w = pool.worker(self.lease.worker)?;
        if !matches!(&w.state, State::Running(current) if current == &self.lease)
            || !w.dispatch_claimed
            || w.maintenance.is_some()
            || w.thread != self.pending.segment.thread
        {
            return Err(Error::State);
        }
        Ok(())
    }
    fn check(
        &self,
        pool: &mut Pool,
        now: u64,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        policy: Digest,
    ) -> Result<(), Error> {
        self.active(pool, now)?;
        pool.revalidate(now, &self.lease, account, negotiated, policy)?;
        Ok(())
    }
    fn quarantine(&mut self, pool: &mut Pool) {
        self.session.disconnect();
        if let Ok(w) = pool.worker_mut(self.lease.worker) {
            if matches!(&w.state, State::Running(current) if current == &self.lease)
                && w.dispatch_claimed
            {
                Pool::quarantine(w, Uncertain::Ambiguous);
            }
        }
    }

    /// The callback writes exactly once after revalidation. No reusable permit.
    /// Any failed write may have been partial; quarantine even if zero bytes written.
    pub fn send(
        &mut self,
        pool: &mut Pool,
        now: u64,
        operation: codex::Operation,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        policy: Digest,
        write: impl FnOnce(&codex::Ticket) -> Result<(), ()>,
    ) -> Result<codex::Ticket, Error> {
        self.check(pool, now, account, negotiated, policy)?;
        if self.terminal.is_some()
            || (operation == codex::Operation::StartTurn && (!self.native_bound || self.attempted))
        {
            return Err(Error::State);
        }
        let ticket = self.session.begin(operation, account, negotiated, now)?;
        if operation == codex::Operation::StartTurn {
            self.attempted = true;
        }
        if write(&ticket).is_err() {
            self.quarantine(pool);
            return Err(Error::Transport);
        }
        Ok(ticket)
    }
    pub fn initialized(
        &mut self,
        pool: &mut Pool,
        now: u64,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        policy: Digest,
        write: impl FnOnce(&codex::ConnectionId) -> Result<(), ()>,
    ) -> Result<(), Error> {
        self.check(pool, now, account, negotiated, policy)?;
        if self.session.phase() != codex::Phase::AwaitInitialized
            || self.session.pending().is_some()
        {
            return Err(Error::State);
        }
        let connection = self.session.connection().clone();
        if write(&connection).is_err() {
            self.quarantine(pool);
            return Err(Error::Transport);
        }
        if let Err(e) = self.session.initialized_sent(&connection) {
            self.quarantine(pool);
            return Err(e.into());
        }
        Ok(())
    }
    /// Host-decoded responses only. An error reply to turn/start is not
    /// authoritative proof that no tool effects occurred.
    pub fn reply(
        &mut self,
        pool: &mut Pool,
        now: u64,
        connection: &codex::ConnectionId,
        envelope: codex::Incoming,
        reply: codex::Reply,
    ) -> Result<(), Error> {
        self.active(pool, now)?;
        let rejected = matches!(self.session.pending(), Some(t) if t.operation() == codex::Operation::StartTurn)
            && matches!(&reply, codex::Reply::Error(_));
        let accepted = match &reply {
            codex::Reply::Turn(turn) => {
                if !self.native_bound
                    || !self.attempted
                    || self.receipt.is_some()
                    || self
                        .session
                        .pending()
                        .is_none_or(|t| t.operation() != codex::Operation::StartTurn)
                {
                    self.quarantine(pool);
                    return Err(Error::State);
                }
                Some(turn.clone())
            }
            _ => None,
        };
        if let Err(e) = self
            .session
            .reply_from_envelope(connection, envelope, reply)
        {
            self.quarantine(pool);
            return Err(e.into());
        }
        if let Some(turn) = accepted {
            self.receipt = Some(TurnReceipt {
                turn,
                accepted_ms: now,
                terminal: None,
            });
        }
        if rejected {
            self.quarantine(pool);
            return Err(Error::State);
        }
        Ok(())
    }
    pub fn bind_native(
        &mut self,
        pool: &mut Pool,
        book: &mut Book,
        now: u64,
        link: NativeLink,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        policy: Digest,
    ) -> Result<(), Error> {
        self.check(pool, now, account, negotiated, policy)?;
        if self.native_bound
            || self.attempted
            || self.session.phase() != codex::Phase::ThreadReady
            || self.session.pending().is_some()
            || self.session.native_thread() != Some(&link.protocol)
        {
            return Err(Error::Identity);
        }
        book.bind_native(pool, now, &self.pending.segment, &self.lease, link.mapping)?;
        self.native_bound = true;
        Ok(())
    }
    /// A terminal may precede interrupt ACK; an ACK never replaces terminal evidence.
    pub fn finish_turn(
        &mut self,
        pool: &mut Pool,
        now: u64,
        connection: &codex::ConnectionId,
        thread: &codex::NativeThreadRef,
        turn: &codex::NativeTurnRef,
        outcome: codex::Outcome,
    ) -> Result<(), Error> {
        self.active(pool, now)?;
        if !self.attempted || self.terminal.is_some() {
            self.quarantine(pool);
            return Err(Error::State);
        }
        if let Err(e) = self.session.finish_turn(connection, thread, turn, outcome) {
            self.quarantine(pool);
            return Err(e.into());
        }
        self.terminal = Some(outcome);
        if self
            .receipt
            .as_mut()
            .is_none_or(|r| r.finish(turn, outcome, now).is_err())
        {
            self.quarantine(pool);
            return Err(Error::State);
        }
        Ok(())
    }
    /// Requires terminal, no pending request and independent idle/identity evidence.
    /// Book still requires a checkpoint before another admission.
    pub fn finish(
        mut self,
        pool: &mut Pool,
        now: u64,
        observation: Observation,
    ) -> Result<codex::Session, Error> {
        self.active(pool, now)?;
        let outcome = match self.terminal {
            Some(codex::Outcome::Completed) => Outcome::Completed,
            Some(codex::Outcome::Interrupted) => Outcome::CancelledClean,
            Some(codex::Outcome::Failed) => Outcome::FailedClean,
            _ => {
                self.quarantine(pool);
                return Err(Error::State);
            }
        };
        if !self.native_bound
            || self.session.pending().is_some()
            || self.session.phase() != codex::Phase::ThreadReady
        {
            self.quarantine(pool);
            return Err(Error::State);
        }
        pool.worker_mut(self.lease.worker)?.dispatch_claimed = false;
        if let Err(e) = pool.finish(now, &self.lease, outcome, Some(observation)) {
            if let Ok(w) = pool.worker_mut(self.lease.worker) {
                if matches!(&w.state, State::Running(current) if current == &self.lease) {
                    Pool::quarantine(w, Uncertain::Ambiguous);
                }
            }
            return Err(e.into());
        }
        Ok(self.session)
    }
    pub fn abort(mut self, pool: &mut Pool, now: u64) -> Result<(), Error> {
        self.active(pool, now)?;
        self.quarantine(pool);
        Ok(())
    }
}

#[cfg(test)]
mod receipt_tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    #[test]
    fn one_turn_receipt_survives_terminal_and_rejects_replay() {
        let turn = codex::NativeTurnRef::parse("turn").unwrap();
        let other = codex::NativeTurnRef::parse("other").unwrap();
        let mut r = TurnReceipt {
            turn: turn.clone(),
            accepted_ms: 10,
            terminal: None,
        };
        assert!(r.finish(&other, codex::Outcome::Completed, 10).is_err());
        assert!(r.finish(&turn, codex::Outcome::Completed, 9).is_err());
        assert!(r.finish(&turn, codex::Outcome::Unknown, 10).is_err());
        assert!(r.finish(&turn, codex::Outcome::Completed, 10).is_ok());
        assert_eq!(r.turn(), &turn);
        assert_eq!(r.terminal(), Some((codex::Outcome::Completed, 10)));
        assert!(r.finish(&turn, codex::Outcome::Failed, 11).is_err());
    }
}
