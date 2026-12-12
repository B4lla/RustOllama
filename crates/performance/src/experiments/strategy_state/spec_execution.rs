//! D200 reviewed speculative execution cycle. The actual draft and target
//! sampling implementations are upstream; no proposed suffix is emitted here.
use super::{Error, Session, present, speculative as core};
use crate::transport::Digest;
use std::collections::BTreeSet;

pub const MAX_OUTPUT: u64 = 8192;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Request {
    pub session: Session,
    pub reservation: Digest,
    pub step: u64,
    pub history: Digest,
    pub max_proposal: usize,
    pub remaining: u64,
    pub deadline: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    pub request: Request,
    pub proposal: core::Proposal,
    pub receipt: Digest,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    pub request: Request,
    pub verification: core::Verification,
    pub terminal: bool,
    pub target_receipt: Digest,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Resync {
    pub request: Request,
    pub target_receipt: Digest,
    pub history: Digest,
    pub receipt: Digest,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Ready,
    Drafting,
    Verifying,
    Resyncing,
    Complete,
    Stopped,
    Unknown,
}
/// The supervisor authenticates actual upstream output and the exact history
/// transition. These gates must not be backed by self-asserted remote flags.
pub trait Authority {
    fn draft(&mut self, d: &Draft) -> bool;
    fn target(&mut self, t: &Target) -> bool;
    fn resync(&mut self, r: &Resync) -> bool;
}
/// Produced only after all target-verified output was delivered following draft resync.
#[derive(Debug)]
pub struct Completed {
    config: core::Configuration,
    reservation: Digest,
    history: Digest,
    counters: core::Counters,
}
impl Completed {
    pub fn configuration(&self) -> core::Configuration {
        self.config
    }
    pub fn reservation(&self) -> Digest {
        self.reservation
    }
    pub fn history(&self) -> Digest {
        self.history
    }
    pub fn counters(&self) -> core::Counters {
        self.counters
    }
}
pub struct Cycle {
    config: core::Configuration,
    core: core::Coordinator,
    reservation: Digest,
    history: Digest,
    output_limit: u64,
    deadline: u64,
    next: u64,
    state: State,
    pending: Option<Request>,
    verified: Option<(core::Verified, Digest, bool)>,
    seen: BTreeSet<Digest>,
    last_clock: u64,
    delivered: u64,
}
impl Cycle {
    pub fn new(
        config: core::Configuration,
        history: Digest,
        reservation: Digest,
        output_limit: u64,
        now: u64,
        deadline: u64,
    ) -> Result<Self, Error> {
        if !present(reservation) || !(1..=MAX_OUTPUT).contains(&output_limit) || deadline <= now {
            return Err(Error::Invalid);
        }
        Ok(Self {
            config,
            core: core::Coordinator::new(config, history)?,
            reservation,
            history,
            output_limit,
            deadline,
            next: 1,
            state: State::Ready,
            pending: None,
            verified: None,
            seen: BTreeSet::new(),
            last_clock: now,
            delivered: 0,
        })
    }
    pub fn state(&self) -> State {
        self.state
    }
    /// Target-committed counters can precede successful draft resync.
    pub fn counters(&self) -> core::Counters {
        self.core.counters()
    }
    /// Tokens actually released by resynced(), not merely target-committed.
    pub fn delivered_tokens(&self) -> u64 {
        self.delivered
    }
    pub fn expire(&mut self, now: u64) -> bool {
        if matches!(
            self.state,
            State::Ready | State::Drafting | State::Verifying | State::Resyncing
        ) && (now < self.last_clock || now >= self.deadline)
        {
            let _ = self.core.stop();
            self.state = State::Unknown;
            self.verified = None;
            return true;
        }
        false
    }
    pub fn pending(&self) -> Option<Request> {
        self.pending
    }
    /// Consume the cycle: a partial, lost or unresynced cycle is never evidence
    /// of successful speculative decoding. Physical cleanup is still external.
    pub fn into_completed(self) -> Result<Completed, Error> {
        let counters = self.core.counters();
        if self.state != State::Complete
            || self.pending.is_some()
            || self.verified.is_some()
            || self.delivered == 0
            || self.delivered != counters.committed
            || counters.proposed == 0
            || counters.accepted > counters.proposed
            || counters.coordination_micros == 0
        {
            return Err(Error::Unconfirmed);
        }
        Ok(Completed {
            config: self.config,
            reservation: self.reservation,
            history: self.history,
            counters,
        })
    }
    pub fn begin(&mut self, now: u64) -> Result<Request, Error> {
        if self.state != State::Ready {
            return Err(Error::Busy);
        }
        if self.expire(now) {
            return Err(Error::WrongState);
        }
        let remaining = self
            .output_limit
            .checked_sub(self.core.counters().committed)
            .ok_or(Error::Overflow)?;
        if remaining == 0 {
            self.state = State::Complete;
            return Err(Error::WrongState);
        }
        // Reserve room for target correction/bonus; a target may omit bonus.
        let max_proposal = self
            .config
            .max_proposal
            .min(remaining.saturating_sub(1).max(1) as usize);
        let r = Request {
            session: self.config.session,
            reservation: self.reservation,
            step: self.next,
            history: self.history,
            max_proposal,
            remaining,
            deadline: self.deadline,
        };
        self.pending = Some(r);
        self.last_clock = now;
        self.state = State::Drafting;
        Ok(r)
    }
    pub fn drafted(
        &mut self,
        d: Draft,
        authority: &mut impl Authority,
        now: u64,
    ) -> Result<core::Proposal, Error> {
        if self.state != State::Drafting {
            return Err(Error::WrongState);
        }
        if self.pending != Some(d.request)
            || now < self.last_clock
            || now >= self.deadline
            || d.proposal.tokens.len() > d.request.max_proposal
            || !present(d.receipt)
            || !present(d.proposal.evidence)
            || self.seen.contains(&d.receipt)
            || d.receipt == d.proposal.evidence
            || self.seen.contains(&d.proposal.evidence)
            || !authority.draft(&d)
        {
            self.state = State::Unknown;
            return Err(Error::Unconfirmed);
        }
        let p = d.proposal;
        if let Err(e) = self.core.propose(p.clone()) {
            self.state = State::Unknown;
            return Err(e);
        }
        self.seen.insert(d.receipt);
        self.seen.insert(p.evidence);
        self.last_clock = now;
        self.state = State::Verifying;
        Ok(p)
    }
    /// Target result is retained internally until both target commit and
    /// upstream draft resync are acknowledged. No unverified user output.
    pub fn target(
        &mut self,
        t: Target,
        authority: &mut impl Authority,
        now: u64,
    ) -> Result<(), Error> {
        if self.state != State::Verifying {
            return Err(Error::WrongState);
        }
        let count = (t.verification.accepted_prefix as u64)
            .checked_add(u64::from(t.verification.target_token.is_some()))
            .ok_or(Error::Overflow)?;
        if self.pending != Some(t.request)
            || now < self.last_clock
            || now >= self.deadline
            || count == 0
            || count > t.request.remaining
            || !present(t.target_receipt)
            || !present(t.verification.receipt)
            || self.seen.contains(&t.target_receipt)
            || t.target_receipt == t.verification.receipt
            || self.seen.contains(&t.verification.receipt)
            || !authority.target(&t)
        {
            self.state = State::Unknown;
            return Err(Error::Unconfirmed);
        }
        let next_history = t.verification.next_history;
        let v = match self.core.verify(t.verification) {
            Ok(v) => v,
            Err(e) => {
                self.state = State::Unknown;
                return Err(e);
            }
        };
        self.seen.insert(t.target_receipt);
        self.seen.insert(v.receipt);
        self.last_clock = now;
        self.history = next_history;
        self.verified = Some((
            v,
            t.target_receipt,
            t.terminal || count == t.request.remaining,
        ));
        self.state = State::Resyncing;
        Ok(())
    }
    pub fn resynced(
        &mut self,
        r: Resync,
        authority: &mut impl Authority,
        now: u64,
    ) -> Result<core::Verified, Error> {
        if self.state != State::Resyncing {
            return Err(Error::WrongState);
        }
        let (_, receipt, _) = self.verified.as_ref().ok_or(Error::Unknown)?;
        if self.pending != Some(r.request)
            || r.target_receipt != *receipt
            || r.history != self.history
            || now < self.last_clock
            || now >= self.deadline
            || !present(r.receipt)
            || self.seen.contains(&r.receipt)
            || !authority.resync(&r)
        {
            self.state = State::Unknown;
            return Err(Error::Unconfirmed);
        }
        let next = self.next.checked_add(1).ok_or(Error::Overflow)?;
        let delivered = self
            .delivered
            .checked_add(self.verified.as_ref().ok_or(Error::Unknown)?.0.tokens.len() as u64)
            .ok_or(Error::Overflow)?;
        let (v, _, terminal) = self.verified.take().ok_or(Error::Unknown)?;
        self.seen.insert(r.receipt);
        self.pending = None;
        self.next = next;
        self.last_clock = now;
        self.delivered = delivered;
        self.state = if terminal {
            State::Complete
        } else {
            State::Ready
        };
        Ok(v)
    }
    pub fn stop(&mut self) -> Result<(), Error> {
        match self.state {
            State::Ready => {
                self.core.stop()?;
                self.state = State::Stopped;
            }
            State::Drafting | State::Verifying | State::Resyncing => {
                let _ = self.core.stop();
                self.state = State::Unknown;
                self.verified = None;
            }
            _ => return Err(Error::WrongState),
        }
        Ok(())
    }
}
