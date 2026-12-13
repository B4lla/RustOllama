//! F24 Adapter over the durable F20 joint-layer lifecycle. The host supplies
//! authenticated observations and executes exact intents; this module never
//! creates a lease, starts a shell, or falls back to another strategy.
use super::{Binding, Error, HostAuthority, JointLayer, Observation, present};
use crate::{
    distributed::RunReceipt,
    rpc_journal::{DispatchUnconfirmed, Event},
    rpc_supervisor::{End, Intent, Phase, Quality, Spec, View},
};
use ai_performance::{
    experiments::campaign::{
        Goal, Kind, MAX_REPEATS, Manifest,
        adapter::{Adapter, Poll, StartError, Ticket},
        runner::{Phase as StepPhase, Step},
    },
    planning::ActiveAllocation,
    transport::Digest,
};
use std::{
    collections::BTreeSet,
    path::PathBuf,
    sync::{Arc, Mutex},
};

#[cfg(unix)]
pub mod store;

/// The plan is resolved from the already durable F24 intent and reservation.
/// Preparing must be read-only: no processes, grants or additional leases.
pub struct Prepared {
    pub root: PathBuf,
    pub binding: Binding,
    pub spec: Spec,
}

/// Owned completion receipt, or a host-authenticated non-completion event.
pub enum HostEvent {
    Lifecycle(Event<'static>),
    Completion {
        receipt: Box<RunReceipt>,
        quality: Quality,
    },
}

/// Host methods are synchronous, bounded and non-reentrant. The daemon owns
/// the actual global ledger, process dispatcher and authenticated event queue.
/// All observations and deadlines use the same host clock.
pub trait Host: HostAuthority {
    fn clock(&mut self) -> u64;
    fn prepare(
        &mut self,
        manifest: Manifest,
        step: Step,
        reservation: Digest,
    ) -> Result<Prepared, StartError>;
    /// Consume the borrowed reservation before any physical effect. A host
    /// with a durable admission store overrides this method.
    fn begin_reserved(
        &mut self,
        manifest: Manifest,
        step: Step,
        reservation: Digest,
        _allocation: &ActiveAllocation<'_>,
        deadline: u64,
        accept: impl FnOnce(Ticket) -> bool,
    ) -> Result<JointLayer, StartError>
    where
        Self: Sized,
    {
        let p = self.prepare(manifest, step, reservation)?;
        if !accept(p.binding.ticket) || p.binding.deadline > deadline {
            return Err(StartError::NoEffect);
        }
        let now = self.clock();
        JointLayer::begin(&p.root, manifest, p.binding, p.spec, now, self)
            .map_err(|_| StartError::Unknown)
    }
    fn dispatch(&mut self, binding: Binding, intent: Intent) -> Result<(), DispatchUnconfirmed>;
    fn next_event(&mut self, binding: Binding) -> Result<Option<HostEvent>, DispatchUnconfirmed>;
    fn observation(
        &mut self,
        binding: Binding,
        view: &View,
    ) -> Result<Option<Observation>, DispatchUnconfirmed>;
}

enum Active {
    Baseline(Ticket),
    Joint(Box<JointLayer>),
}
impl Active {
    fn ticket(&self) -> Ticket {
        match self {
            Self::Baseline(t) => *t,
            Self::Joint(r) => r.binding.ticket,
        }
    }
}

struct Core<H, B> {
    manifest: Manifest,
    host: H,
    baseline: B,
    active: Option<Active>,
    blocked: bool,
    executions: BTreeSet<Digest>,
    reservations: BTreeSet<Digest>,
}

/// A separate handle lets the host continue stop-only reconciliation after
/// the outer durable trial supervisor has fenced its own Adapter polling.
pub struct Recovery<H, B> {
    core: Arc<Mutex<Core<H, B>>>,
}
pub struct LayerAdapter<H, B> {
    core: Arc<Mutex<Core<H, B>>>,
}
impl<H: Host, B: Adapter> LayerAdapter<H, B> {
    pub fn new(manifest: Manifest, host: H, baseline: B) -> Result<(Self, Recovery<H, B>), Error> {
        if manifest.key.kind != Kind::Layer || manifest.custom_stage {
            return Err(Error::Drift);
        }
        let core = Arc::new(Mutex::new(Core {
            manifest,
            host,
            baseline,
            active: None,
            blocked: false,
            executions: BTreeSet::new(),
            reservations: BTreeSet::new(),
        }));
        Ok((
            Self {
                core: Arc::clone(&core),
            },
            Recovery { core },
        ))
    }
}

impl<H: Host, B: Adapter> Core<H, B> {
    fn start(
        &mut self,
        step: Step,
        reservation: Digest,
        allocation: Option<(&ActiveAllocation<'_>, u64)>,
    ) -> Result<Ticket, StartError> {
        if self.blocked || self.active.is_some() {
            return Err(StartError::Unknown);
        }
        if ![step.campaign, step.work, reservation]
            .into_iter()
            .all(present)
            || step.sequence == 0
            || step.sequence as usize > 2 * MAX_REPEATS + 3
            || self.reservations.len() >= 2 * MAX_REPEATS + 3
            || self.reservations.contains(&reservation)
            || step.temperature != self.manifest.temperature
        {
            return Err(StartError::NoEffect);
        }
        let baseline = matches!(
            step.phase,
            StepPhase::WarmupBaseline | StepPhase::Baseline(_)
        );
        let expected = if baseline {
            if self.manifest.goal != Goal::Speed {
                return Err(StartError::NoEffect);
            }
            self.manifest.baseline_variant
        } else {
            self.manifest.key.variant
        };
        if step.variant != expected {
            return Err(StartError::NoEffect);
        }

        // Baseline uses its independent stable adapter, never the joint path.
        let active = if baseline {
            let started = match allocation {
                Some((a, deadline)) => self.baseline.start_reserved(step, reservation, a, deadline),
                None => self.baseline.start(step, reservation),
            };
            match started {
                Ok(t) if self.ticket_valid(t, step, reservation) => Active::Baseline(t),
                Ok(_) | Err(StartError::Unknown) => {
                    self.blocked = true;
                    return Err(StartError::Unknown);
                }
                Err(StartError::NoEffect) => return Err(StartError::NoEffect),
            }
        } else if let Some((allocation, deadline)) = allocation {
            let executions = &self.executions;
            let accept = |t: Ticket| {
                t.step == step
                    && t.reservation == reservation
                    && present(t.execution)
                    && t.execution != reservation
                    && !executions.contains(&t.execution)
            };
            match self.host.begin_reserved(
                self.manifest,
                step,
                reservation,
                allocation,
                deadline,
                accept,
            ) {
                Ok(run) => Active::Joint(Box::new(run)),
                Err(e) => {
                    self.blocked = e == StartError::Unknown;
                    return Err(e);
                }
            }
        } else {
            let p = match self.host.prepare(self.manifest, step, reservation) {
                Ok(p) => p,
                Err(e) => {
                    self.blocked = e == StartError::Unknown;
                    return Err(e);
                }
            };
            if !self.ticket_valid(p.binding.ticket, step, reservation) {
                return Err(StartError::NoEffect);
            }
            let now = self.host.clock();
            match JointLayer::begin(
                &p.root,
                self.manifest,
                p.binding,
                p.spec,
                now,
                &mut self.host,
            ) {
                Ok(run) => Active::Joint(Box::new(run)),
                // A failed journal write can be ambiguous. No restart or
                // automatic re-use of the same journal directory is allowed.
                Err(_) => {
                    self.blocked = true;
                    return Err(StartError::Unknown);
                }
            }
        };
        let ticket = active.ticket();
        self.executions.insert(ticket.execution);
        self.reservations.insert(reservation);
        self.active = Some(active);
        Ok(ticket)
    }

    fn ticket_valid(&self, t: Ticket, step: Step, reservation: Digest) -> bool {
        t.step == step
            && t.reservation == reservation
            && present(t.execution)
            && t.execution != reservation
            && !self.executions.contains(&t.execution)
    }

    fn poll(&mut self, ticket: Ticket) -> Poll {
        if self.blocked || self.active.as_ref().map(Active::ticket) != Some(ticket) {
            return Poll::Unknown;
        }
        let result = match self.active.as_mut() {
            Some(Active::Baseline(t)) => self.baseline.poll(*t),
            Some(Active::Joint(run)) => Self::poll_joint(run, &mut self.host),
            None => Poll::Unknown,
        };
        match &result {
            Poll::Finished(raw)
                if raw.receipt.step == ticket.step
                    && raw.actual_variant == ticket.step.variant
                    && raw.receipt.cleanup_confirmed =>
            {
                self.active = None;
            }
            Poll::Finished(_) | Poll::Unknown => {
                self.blocked = true;
                return Poll::Unknown;
            }
            Poll::Pending => {}
        }
        result
    }

    fn poll_joint(run: &mut JointLayer, host: &mut H) -> Poll {
        let now = host.clock();
        let binding = run.binding;
        // Re-use F20's commit-before-dispatch drive, not another scheduler.
        if run.gate(now, host).is_err()
            || run
                .journal
                .drive(now, |intent| host.dispatch(binding, intent))
                .is_err()
        {
            return Poll::Unknown;
        }
        let Ok(view) = run.view() else {
            return Poll::Unknown;
        };
        if view.phase != Phase::Terminal {
            match host.next_event(binding) {
                Ok(Some(HostEvent::Lifecycle(event))) => {
                    if run.event(event, now).is_err() {
                        return Poll::Unknown;
                    }
                }
                Ok(Some(HostEvent::Completion { receipt, quality })) => {
                    if run.record_completion(*receipt, quality, now).is_err() {
                        return Poll::Unknown;
                    }
                }
                Ok(None) => {}
                Err(_) => return Poll::Unknown,
            }
        }
        let Ok(view) = run.view() else {
            return Poll::Unknown;
        };
        if view.phase != Phase::Terminal {
            return Poll::Pending;
        }
        if view.end != Some(End::Completed) || now >= binding.deadline {
            return Poll::Unknown;
        }
        match host.observation(binding, &view) {
            Ok(Some(o)) if o.observed_at <= now => match run.collect(o, host) {
                Ok(Some(raw)) => Poll::Finished(Box::new(raw)),
                Ok(None) => Poll::Pending,
                Err(_) => Poll::Unknown,
            },
            Ok(None) if now < binding.deadline => Poll::Pending,
            _ => Poll::Unknown,
        }
    }

    /// Drive cancellation even with a regressed host clock. Only positive
    /// absence events are accepted; never publish an experimental result.
    fn stop_joint(run: &mut JointLayer, host: &mut H) -> Result<bool, Error> {
        let view = run.view()?;
        if view.phase == Phase::Terminal {
            return Ok(true);
        }
        let now = host.clock().max(view.now);
        let binding = run.binding;
        if view.phase != Phase::Stopping {
            run.event(Event::Cancel, now)?;
        }
        run.journal.drive(now, |intent| {
            if !matches!(intent, Intent::Stop { .. }) {
                return Err(DispatchUnconfirmed);
            }
            host.dispatch(binding, intent)
        })?;
        match host.next_event(binding) {
            Ok(Some(HostEvent::Lifecycle(Event::Absent(absence)))) => {
                run.event(Event::Absent(absence), now)?;
            }
            Ok(_) => {}
            Err(_) => return Err(Error::Incomplete),
        }
        Ok(run.view()?.phase == Phase::Terminal)
    }
}

impl<H: Host, B: Adapter> Adapter for LayerAdapter<H, B> {
    fn start(&mut self, step: Step, reservation: Digest) -> Result<Ticket, StartError> {
        self.core
            .lock()
            .map_err(|_| StartError::Unknown)?
            .start(step, reservation, None)
    }
    fn start_reserved(
        &mut self,
        step: Step,
        reservation: Digest,
        allocation: &ActiveAllocation<'_>,
        deadline: u64,
    ) -> Result<Ticket, StartError> {
        self.core.lock().map_err(|_| StartError::Unknown)?.start(
            step,
            reservation,
            Some((allocation, deadline)),
        )
    }
    fn poll(&mut self, ticket: Ticket) -> Poll {
        match self.core.lock() {
            Ok(mut c) => c.poll(ticket),
            Err(_) => Poll::Unknown,
        }
    }
    fn request_stop(&mut self, ticket: Ticket) {
        let Ok(mut c) = self.core.lock() else { return };
        if c.active.as_ref().map(Active::ticket) != Some(ticket) {
            return;
        }
        c.blocked = true;
        let Core {
            active,
            host,
            baseline,
            ..
        } = &mut *c;
        match active.as_mut() {
            Some(Active::Joint(run)) => {
                let _ = Core::<H, B>::stop_joint(run, host);
            }
            Some(Active::Baseline(t)) => baseline.request_stop(*t),
            None => {}
        }
    }
}

impl<H: Host, B: Adapter> Recovery<H, B> {
    /// Returns true only for the durable F20 terminal state. This is NOT a
    /// F24 cleanup authorization or a global reservation release. The outer
    /// trial Authority must independently reconcile the actual effects.
    /// No resume: a fenced adapter remains fenced even after cleanup.
    pub fn drain(&self, ticket: Ticket) -> Result<bool, Error> {
        let mut c = self.core.lock().map_err(|_| Error::Incomplete)?;
        if !c.blocked || c.active.as_ref().map(Active::ticket) != Some(ticket) {
            return Err(Error::Drift);
        }
        let Core { active, host, .. } = &mut *c;
        match active.as_mut() {
            Some(Active::Joint(run)) => Core::<H, B>::stop_joint(run, host),
            _ => Err(Error::Incomplete),
        }
    }
}
