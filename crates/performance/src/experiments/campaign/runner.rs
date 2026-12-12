//! Deterministic F24 campaign work list with one in-flight step.
//! A trial-only opt-in is not product activation. Runtime adapters are external.
use super::integration::{Catalog, Mode, Settings};
use super::{Goal, Manifest, Temperature};
use crate::transport::Digest;
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Phase {
    WarmupBaseline,
    WarmupCandidate,
    Baseline(u16),
    Candidate(u16),
    Soak,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spec {
    pub campaign: Digest,
    pub manifest: Manifest,
    pub repeats: usize,
    pub work: Digest,
    pub catalog_revision: u64,
    pub settings_revision: u64,
    pub deadline: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Review {
    pub spec: Spec,
    pub approval: Digest,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Step {
    pub campaign: Digest,
    pub sequence: u32,
    pub phase: Phase,
    pub variant: Digest,
    pub work: Digest,
    pub temperature: Temperature,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Receipt {
    pub step: Step,
    pub trace: Digest,
    pub observed_at: u64,
    pub elapsed_micros: u64,
    pub completed: bool,
    pub quality_passed: bool,
    pub cleanup_confirmed: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Ready,
    Running,
    Complete,
    Failed,
    Cancelled,
    Unknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Drift,
    Disabled,
    Expired,
    Busy,
    WrongState,
    Duplicate,
    Unconfirmed,
}

/// Deterministic worklist derivation for read-only historical audits as well
/// as new campaigns. This does not validate a current execution permission.
pub(super) fn worklist(review: Review) -> Result<Vec<Step>, Error> {
    let spec = review.spec;
    if !spec.manifest.valid()
        || !super::present(spec.campaign)
        || !super::present(spec.work)
        || !super::present(review.approval)
        || spec.catalog_revision == 0
        || spec.settings_revision == 0
        || spec.deadline == 0
        || !(super::MIN_REPEATS..=super::MAX_REPEATS).contains(&spec.repeats)
    {
        return Err(Error::Invalid);
    }
    let mut steps = Vec::new();
    let mut push = |phase: Phase, variant: Digest| {
        let sequence = steps.len() as u32 + 1;
        steps.push(Step {
            campaign: spec.campaign,
            sequence,
            phase,
            variant,
            work: spec.work,
            temperature: spec.manifest.temperature,
        });
    };
    let candidate = spec.manifest.key.variant;
    let baseline = spec.manifest.baseline_variant;
    if spec.manifest.goal == Goal::Speed {
        push(Phase::WarmupBaseline, baseline);
    }
    push(Phase::WarmupCandidate, candidate);
    for n in 0..spec.repeats as u16 {
        // Alternating order minimizes directional temperature/load bias;
        // cold/warm resetting is an explicit host responsibility.
        if spec.manifest.goal == Goal::Speed && n % 2 == 0 {
            push(Phase::Baseline(n), baseline);
        }
        push(Phase::Candidate(n), candidate);
        if spec.manifest.goal == Goal::Speed && n % 2 != 0 {
            push(Phase::Baseline(n), baseline);
        }
    }
    push(Phase::Soak, candidate);
    Ok(steps)
}

pub struct Campaign {
    spec: Spec,
    approval: Digest,
    steps: Vec<Step>,
    next: usize,
    receipts: Vec<Receipt>,
    seen: BTreeSet<Digest>,
    state: State,
    started_at: Option<u64>,
    last_clock: u64,
}
impl Campaign {
    pub fn new(
        spec: Spec,
        review: Review,
        catalog: &Catalog,
        settings: &Settings,
        now: u64,
        max_age: u64,
    ) -> Result<Self, Error> {
        if !spec.manifest.valid()
            || !super::present(spec.campaign)
            || !super::present(spec.work)
            || !super::present(review.approval)
            || !(super::MIN_REPEATS..=super::MAX_REPEATS).contains(&spec.repeats)
        {
            return Err(Error::Invalid);
        }
        if review.spec != spec
            || spec.catalog_revision != catalog.revision()
            || spec.settings_revision != settings.revision()
        {
            return Err(Error::Drift);
        }
        if now >= spec.deadline {
            return Err(Error::Expired);
        }
        if settings.effective(spec.manifest.key, catalog, now, max_age) == Mode::Off {
            return Err(Error::Disabled);
        }
        let steps = worklist(review)?;
        Ok(Self {
            spec,
            approval: review.approval,
            steps,
            next: 0,
            receipts: Vec::new(),
            seen: BTreeSet::new(),
            state: State::Ready,
            started_at: None,
            last_clock: now,
        })
    }
    pub fn state(&self) -> State {
        self.state
    }
    pub fn spec(&self) -> Spec {
        self.spec
    }
    pub fn approval(&self) -> Digest {
        self.approval
    }
    pub fn review(&self) -> Review {
        Review {
            spec: self.spec,
            approval: self.approval,
        }
    }
    pub fn steps(&self) -> &[Step] {
        &self.steps
    }
    pub fn receipts(&self) -> &[Receipt] {
        &self.receipts
    }
    pub fn dispatch(
        &mut self,
        catalog: &Catalog,
        settings: &Settings,
        current: Manifest,
        now: u64,
        max_age: u64,
    ) -> Result<Step, Error> {
        if self.state != State::Ready {
            return Err(Error::WrongState);
        }
        if current != self.spec.manifest
            || catalog.revision() != self.spec.catalog_revision
            || settings.revision() != self.spec.settings_revision
        {
            return Err(Error::Drift);
        }
        if now < self.last_clock || now >= self.spec.deadline {
            return Err(Error::Expired);
        }
        if settings.effective(current.key, catalog, now, max_age) == Mode::Off {
            return Err(Error::Disabled);
        }
        let step = self
            .steps
            .get(self.next)
            .copied()
            .ok_or(Error::WrongState)?;
        self.state = State::Running;
        self.started_at = Some(now);
        self.last_clock = now;
        Ok(step)
    }
    /// Observe every host poll, including Pending. A backwards clock or
    /// expired campaign must fence the active execution before another poll.
    pub(super) fn observe_poll(&mut self, now: u64) -> Result<(), Error> {
        if self.state != State::Running {
            return Err(Error::WrongState);
        }
        if now < self.last_clock || now >= self.spec.deadline {
            return Err(Error::Expired);
        }
        self.last_clock = now;
        Ok(())
    }

    /// Failure with confirmed cleanup terminates the campaign; ambiguous
    /// cleanup or timeout cannot advance it or release a physical lease.
    pub fn finish(&mut self, r: Receipt, now: u64) -> Result<(), Error> {
        if self.state != State::Running {
            return Err(Error::WrongState);
        }
        if self.steps.get(self.next) != Some(&r.step) {
            return Err(Error::Drift);
        }
        let start = self.started_at.ok_or(Error::WrongState)?;
        if now < self.last_clock || r.observed_at < start || r.observed_at > now {
            return Err(Error::Expired);
        }
        if !super::present(r.trace) || r.elapsed_micros == 0 {
            return Err(Error::Invalid);
        }
        if self.seen.contains(&r.trace) {
            return Err(Error::Duplicate);
        }
        if !r.cleanup_confirmed {
            self.state = State::Unknown;
            return Err(Error::Unconfirmed);
        }
        self.seen.insert(r.trace);
        self.receipts.push(r);
        self.started_at = None;
        self.last_clock = now;
        if now >= self.spec.deadline
            || !r.completed
            || !r.quality_passed
            || (r.step.phase == Phase::Soak && r.elapsed_micros < super::MIN_SOAK_MICROS)
        {
            self.state = State::Failed;
            return Ok(());
        }
        self.next += 1;
        self.state = if self.next == self.steps.len() {
            State::Complete
        } else {
            State::Ready
        };
        Ok(())
    }
    pub fn cancel(&mut self) -> Result<(), Error> {
        self.state = match self.state {
            State::Ready => State::Cancelled,
            State::Running => State::Unknown,
            _ => return Err(Error::WrongState),
        };
        Ok(())
    }
    /// Only the trusted adapter may attest that a rejected start had no effect.
    /// No receipt or retry is manufactured.
    pub(super) fn confirm_no_effect(&mut self, step: Step) -> Result<(), Error> {
        if self.state != State::Unknown || self.steps.get(self.next) != Some(&step) {
            return Err(Error::WrongState);
        }
        self.state = State::Cancelled;
        self.started_at = None;
        Ok(())
    }
    pub fn reconcile(&mut self, step: Step, cleanup: Digest) -> Result<(), Error> {
        if self.state != State::Unknown {
            return Err(Error::WrongState);
        }
        if self.steps.get(self.next) != Some(&step) {
            return Err(Error::Drift);
        }
        if !super::present(cleanup) || self.seen.contains(&cleanup) {
            return Err(Error::Unconfirmed);
        }
        self.state = State::Cancelled;
        self.started_at = None;
        Ok(())
    }
}
