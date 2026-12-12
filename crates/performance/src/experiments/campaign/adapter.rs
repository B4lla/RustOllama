//! Runtime-neutral single-step adapter bridge for F24. The trusted daemon
//! supplies an implementation using its real runtime, supervisor and leases.
//! No custom RPC, shell, model download or fallback is implemented here.
use super::{
    Manifest,
    collector::Raw,
    integration::{Catalog, Settings},
    runner,
};
use crate::transport::Digest;
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ticket {
    pub step: runner::Step,
    pub execution: Digest,
    pub reservation: Digest,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Poll {
    Pending,
    Finished(Box<Raw>),
    Unknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartError {
    NoEffect,
    Unknown,
}
/// The adapter must enforce exactly one start for the reviewed step, verify the
/// real reservation, and correlate every poll/stop with the execution ticket.
/// NoEffect means no process or allocation was started, not simply a timeout.
pub trait Adapter {
    fn start(&mut self, step: runner::Step, reservation: Digest) -> Result<Ticket, StartError>;
    /// Durable callers pass the existing exact F21 accounting reservation.
    /// Legacy adapters may ignore it; physical adapters should require it.
    fn start_reserved(
        &mut self,
        step: runner::Step,
        reservation: Digest,
        _allocation: &crate::planning::ActiveAllocation<'_>,
        _deadline: u64,
    ) -> Result<Ticket, StartError> {
        self.start(step, reservation)
    }
    fn poll(&mut self, ticket: Ticket) -> Poll;
    fn request_stop(&mut self, ticket: Ticket);
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Busy,
    Unknown,
    Drift,
    Runner(runner::Error),
}

pub struct Driver<A: Adapter> {
    adapter: A,
    campaign: runner::Campaign,
    active: Option<Ticket>,
    raw: Vec<Raw>,
    uncertain: bool,
    executions: BTreeSet<Digest>,
    reservations: BTreeSet<Digest>,
    samples: usize,
}
impl<A: Adapter> Driver<A> {
    pub fn new(adapter: A, campaign: runner::Campaign) -> Result<Self, Error> {
        if campaign.state() != runner::State::Ready || !campaign.receipts().is_empty() {
            return Err(Error::Invalid);
        }
        // Only the durable trial supervisor consumes authenticated placement.
        // This legacy driver cannot bind a topology to its reservation.
        if matches!(
            campaign.spec().manifest.key.kind,
            super::Kind::HybridPlacement | super::Kind::Tensor
        ) {
            return Err(Error::Invalid);
        }
        Ok(Self {
            adapter,
            campaign,
            active: None,
            raw: Vec::new(),
            uncertain: false,
            executions: BTreeSet::new(),
            reservations: BTreeSet::new(),
            samples: 0,
        })
    }
    pub fn campaign(&self) -> &runner::Campaign {
        &self.campaign
    }
    pub fn raw(&self) -> &[Raw] {
        &self.raw
    }
    pub fn active(&self) -> Option<Ticket> {
        self.active
    }
    pub fn start(
        &mut self,
        catalog: &Catalog,
        settings: &Settings,
        current: Manifest,
        reservation: Digest,
        now: u64,
        max_age: u64,
    ) -> Result<Ticket, Error> {
        if self.uncertain {
            return Err(Error::Unknown);
        }
        if self.active.is_some() {
            return Err(Error::Busy);
        }
        if !super::present(reservation) || self.reservations.contains(&reservation) {
            return Err(Error::Invalid);
        }
        let step = self
            .campaign
            .dispatch(catalog, settings, current, now, max_age)
            .map_err(Error::Runner)?;
        match self.adapter.start(step, reservation) {
            Ok(t)
                if t.step == step
                    && t.reservation == reservation
                    && super::present(t.execution)
                    && !self.executions.contains(&t.execution) =>
            {
                self.reservations.insert(reservation);
                self.executions.insert(t.execution);
                self.active = Some(t);
                Ok(t)
            }
            Ok(_) | Err(StartError::Unknown) => {
                self.uncertain = true;
                self.campaign.cancel().map_err(Error::Runner)?;
                Err(Error::Unknown)
            }
            Err(StartError::NoEffect) => {
                // Even a confirmed no-effect error terminates this campaign;
                // no automatic retries of failed experimental steps.
                self.campaign.cancel().map_err(Error::Runner)?;
                self.campaign
                    .confirm_no_effect(step)
                    .map_err(Error::Runner)?;
                Err(Error::Invalid)
            }
        }
    }
    pub fn poll(&mut self, now: u64) -> Result<bool, Error> {
        if self.uncertain {
            return Err(Error::Unknown);
        }
        let t = self.active.ok_or(Error::Invalid)?;
        if let Err(e) = self.campaign.observe_poll(now) {
            self.stop()?;
            return Err(Error::Runner(e));
        }
        match self.adapter.poll(t) {
            Poll::Pending => Ok(false),
            Poll::Unknown => {
                self.stop()?;
                Err(Error::Unknown)
            }
            Poll::Finished(raw) => {
                let samples = self.samples.checked_add(raw.ttft_samples_micros.len());
                if raw.receipt.step != t.step
                    || raw.actual_variant != t.step.variant
                    || raw.ttft_samples_micros.len() > super::collector::MAX_TTFT_PER_RUN
                    || raw.peaks.len() > super::collector::MAX_DOMAINS
                    || samples.is_none_or(|n| n > super::collector::MAX_TTFT_TOTAL)
                {
                    self.stop()?;
                    return Err(Error::Drift);
                }
                if let Err(e) = self.campaign.finish(raw.receipt, now) {
                    self.adapter.request_stop(t);
                    self.uncertain = true;
                    if self.campaign.state() == runner::State::Running {
                        self.campaign.cancel().map_err(Error::Runner)?;
                    }
                    return Err(Error::Runner(e));
                }
                self.samples = samples.ok_or(Error::Invalid)?;
                self.raw.push(*raw);
                self.active = None;
                Ok(true)
            }
        }
    }
    pub fn stop(&mut self) -> Result<(), Error> {
        if self.uncertain {
            return Err(Error::Unknown);
        }
        if let Some(t) = self.active {
            self.adapter.request_stop(t);
            self.uncertain = true;
        }
        self.campaign.cancel().map_err(Error::Runner)
    }
    /// Reconcile through an independently authenticated physical cleanup
    /// receipt. For unknown starts there may be no execution ticket available.
    pub fn reconcile(&mut self, step: runner::Step, cleanup: Digest) -> Result<(), Error> {
        if !self.uncertain {
            return Err(Error::Invalid);
        }
        if self.active.is_some_and(|t| t.step != step) {
            return Err(Error::Drift);
        }
        self.campaign
            .reconcile(step, cleanup)
            .map_err(Error::Runner)?;
        self.active = None;
        self.uncertain = false;
        Ok(())
    }
}
