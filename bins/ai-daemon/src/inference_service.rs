//! Foreground F23 owner for a bounded set of coordinator relays. Local F01 caller owns
//! configuration, launch authority and OS credentials; no public IPC or
//! auto-discovery. No detached tasks, no shared mutex around transport.
use crate::{
    inference_remote_stop::{self, CombinedStops, RemoteStops},
    inference_transport::{self, DaemonTransport, StopAdapter, StopProgress, ServiceStatus, AbsenceProgress},
};
use ai_node_agent::{
    control::Session,
    credential_pairing::{self, Registry, Pending},
    inference_stop::sockets::{self, PairPlan},
    transport_monitor::{Clock, LinuxCollector},
};
use ai_ipc::credential_result::{control::Proof, Hash, Server};
use ai_runtime_llamacpp::{
    rpc_mtls::{self, Tunnel, Admission, Request, TrustReview},
    rpc_inventory::Observation,
    rpc_route_policy::{Candidate, Policy},
    rpc_relay::{Report, End, RateLimits, Side},
    rpc_supervisor::{Participant, RunId, Intent},
};
use std::{future::{Future, poll_fn}, pin::Pin, task::Poll, time::Duration};
use tokio::{net::TcpStream, sync::{mpsc, oneshot}, time::{self, MissedTickBehavior}};

#[derive(Debug)]
pub enum Error {
    Config, Cancelled, Clock, Capacity,
    Transport(inference_transport::Error),
    Remote(inference_remote_stop::Error),
    Pairing(credential_pairing::Error),
    Control(ai_node_agent::control::Error),
    Sockets(sockets::Error),
    Tunnel(rpc_mtls::Error),
}

/// Only a trusted local control producer may send these messages.
/// Heartbeat must already carry an independently authenticated linear
/// proof; raw peer metrics or network-provided commands are not accepted.
pub enum Control {
    PrepareHeartbeat { node: Hash, session: Session, reply: oneshot::Sender<Result<Pending, Error>> },
    Heartbeat { pending: Pending, proof: Proof },
    ExecutionPulse { participant: Participant, plan: sockets::Plan, timeout_ms: u64, reply: oneshot::Sender<Result<Hash, Error>> },
    Suspend { node: Hash, session: Session },
    Cancel(RunId),
    AddJournal { journal: ai_runtime_llamacpp::rpc_journal::Journal, reply: oneshot::Sender<Result<(), Error>> },
    PrepareAdmission { input: Box<AdmissionInput>, deadline: sockets::Deadline, reply: oneshot::Sender<Result<Admission, Error>> },
    AdmitRelay { input: RelayInput, pulse: PulsePlan, deadline: sockets::Deadline, reply: oneshot::Sender<Result<(), Error>> },
    StopRemote { participant: Participant, plan: PairPlan, deadline: sockets::Deadline, reply: oneshot::Sender<Result<(), Error>> },
    CollectAbsence { participant: Participant, plan: PairPlan, deadline: sockets::Deadline, reply: oneshot::Sender<Result<AbsenceProgress, Error>> },
    Shutdown,
}
impl Control {
    pub fn prepare_admission(input: AdmissionInput, timeout_ms: u64,
        reply: oneshot::Sender<Result<Admission, Error>>) -> Result<Self, Error> {
        if timeout_ms == 0 || timeout_ms > 1000 { return Err(Error::Config); }
        Ok(Self::PrepareAdmission { input: Box::new(input),
            deadline: sockets::Deadline::new(timeout_ms).map_err(Error::Sockets)?, reply })
    }

    /// Queue time is charged to the admission budget. This accepts only
    /// an already authorized managed tunnel, never a remote Start command.
    pub fn admit_relay(input: RelayInput, pulse: PulsePlan, timeout_ms: u64,
        reply: oneshot::Sender<Result<(), Error>>) -> Result<Self, Error> {
        if timeout_ms == 0 || timeout_ms > 1000 || input.participant != pulse.participant {
            return Err(Error::Config);
        }
        Ok(Self::AdmitRelay { input, pulse, deadline: sockets::Deadline::new(timeout_ms).map_err(Error::Sockets)?, reply })
    }
}
pub fn control_lane() -> (mpsc::Sender<Control>, mpsc::Receiver<Control>) {
    mpsc::channel(16)
}

const MAX_BATCH_RELAYS: usize = 8;

/// Reviewed per-worker pulse endpoint, supplied by the local F01 owner.
/// The notification producer must coordinate dialing on the remote host.
#[derive(Clone, Copy)]
pub struct PulsePlan {
    pub participant: Participant,
    pub plan: sockets::Plan,
}
#[derive(Clone, Copy)]
pub enum PairPurpose { Ready, Stop, Absence }
pub struct PairNotice {
    pub participant: Participant,
    pub plan: PairPlan,
    pub purpose: PairPurpose,
    deadline: sockets::Deadline,
}
impl PairNotice {
    pub fn remaining_ms(&self) -> Result<u64, Error> {
        self.deadline.remaining().map_err(Error::Sockets)
    }
}
pub fn pair_notice_lane() -> (mpsc::Sender<PairNotice>, mpsc::Receiver<PairNotice>) {
    mpsc::channel(MAX_BATCH_RELAYS)
}
pub struct PulseNotice {
    pub participant: Participant,
    pub plan: sockets::Plan,
    deadline: sockets::Deadline,
}
impl PulseNotice {
    /// Local monotonic budget, including time already spent in the queue.
    /// A remote host still needs its own bounded exchange; Instants are
    /// never serialized or interpreted across machines.
    pub fn remaining_ms(&self) -> Result<u64, Error> {
        self.deadline.remaining().map_err(Error::Sockets)
    }
}
pub fn pulse_notice_lane() -> (mpsc::Sender<PulseNotice>, mpsc::Receiver<PulseNotice>) {
    mpsc::channel(MAX_BATCH_RELAYS)
}
struct PulseSchedule {
    plans: Vec<PulsePlan>,
    notices: mpsc::Sender<PulseNotice>,
}
impl PulseSchedule {
    fn next<L: StopAdapter>(&self, service: &Service<L>, pumps: &[ActivePump])
        -> Result<Option<(PulsePlan, u64, u64)>, Error> {
        let mut next: Option<(PulsePlan, u64, u64)> = None;
        let now = service.now()?;
        for plan in &self.plans {
            if !pumps.iter().any(|p| p.participant == plan.participant) { continue; }
            let (due, until) = service.transport.execution_heartbeat_window(plan.participant)
                .map_err(Error::Transport)?;
            // Earliest due window first; once multiple are due, prefer
            // the earliest deadline. A later due time cannot hide a due peer.
            let priority = (due.max(now), until);
            if next.as_ref().is_none_or(|(_, old_due, old_until)|
                priority < ((*old_due).max(now), *old_until)) {
                next = Some((*plan, due, until));
            }
        }
        Ok(next)
    }
}

/// Local F01 admission input. Session, topology, observed route and trust
/// are reviewed independently; the service acquires the exact F19 lease.
/// It does not invent measurements, issue credentials or select devices.
pub struct AdmissionInput {
    pub node: Hash,
    pub session: Session,
    pub request: Request,
    pub routes: Vec<Candidate>,
    pub policy: Policy,
    pub selected: Candidate,
    pub rate: RateLimits,
    pub reviewed: Observation,
    pub latest: Observation,
    pub max_age_ms: u64,
    pub trust: TrustReview,
}

/// Locally reviewed inputs, never constructed from a remote command.
/// All listeners are prebound before the first Ready exchange.
pub struct RelayInput {
    pub node: Hash,
    pub participant: Participant,
    pub ready_plan: PairPlan,
    pub tunnel: Tunnel,
    pub local_socket: TcpStream,
}
/// An issued Admission must be returned as an authenticated Tunnel
/// before this owner-local deadline. The grant remains consumed on loss.
struct PendingRelay {
    participant: Participant,
    node: Hash,
    deadline: sockets::Deadline,
}
type Pump = Pin<Box<dyn Future<Output = Result<Report, rpc_mtls::Error>>>>;
struct ActivePump {
    participant: Participant,
    node: Hash,
    session: Session,
    channel: Hash,
    future: Pump,
}

/// Poll every retained pump without spawning tasks or taking a global
/// lock. The caller removes a completed pump before polling it again.
async fn next_report(pumps: &mut [ActivePump]) -> (usize, Result<Report, rpc_mtls::Error>) {
    poll_fn(|cx| {
        for (index, pump) in pumps.iter_mut().enumerate() {
            if let Poll::Ready(report) = pump.future.as_mut().poll(cx) {
                return Poll::Ready((index, report));
            }
        }
        Poll::Pending
    }).await
}

pub struct Service<L: StopAdapter> {
    transport: DaemonTransport,
    registry: Registry,
    remote: RemoteStops,
    local: L,
    collector: LinuxCollector,
    clock: Clock,
    period: Duration,
    max_age_ms: u64,
    pair_notices: Option<mpsc::Sender<PairNotice>>,
}
impl<L: StopAdapter> Service<L> {
    pub fn new(transport: DaemonTransport, registry: Registry, remote: RemoteStops,
        local: L, collector: LinuxCollector, clock: Clock, period_ms: u64, max_age_ms: u64,
    ) -> Result<Self, Error> {
        if !(100..=1000).contains(&period_ms) || max_age_ms == 0 || max_age_ms > 10_000
            || !remote.durable_for(&registry)
            || transport.status().map_err(Error::Transport)?.sealed
        { return Err(Error::Config); }
        Ok(Self { transport, registry, remote, local, collector, clock,
            period: Duration::from_millis(period_ms), max_age_ms, pair_notices: None })
    }
    /// Register a journal already durably created by the F20 owner.
    pub fn add_journal(&mut self, journal: ai_runtime_llamacpp::rpc_journal::Journal) -> Result<(), Error> {
        self.transport.add_journal(journal).map_err(Error::Transport)
    }

    /// Install a bounded local producer before entering the foreground loop.
    /// Notices are emitted only after both reviewed ports are bound.
    pub fn set_pair_notices(&mut self, notices: mpsc::Sender<PairNotice>) {
        self.pair_notices = Some(notices);
    }

    fn notify_pair(&self, participant: Participant, plan: PairPlan, purpose: PairPurpose,
        deadline: sockets::Deadline) -> Result<(), Error> {
        if let Some(notices) = &self.pair_notices {
            deadline.remaining().map_err(Error::Sockets)?;
            notices.try_send(PairNotice { participant, plan, purpose, deadline })
                .map_err(|_| Error::Capacity)?;
        }
        Ok(())
    }

    pub fn status(&self) -> Result<ServiceStatus, Error> {
        self.transport.status().map_err(Error::Transport)
    }
    pub fn drained(&self) -> Result<bool, Error> { self.transport.drained().map_err(Error::Transport) }
    pub fn pending_stops(&self) -> impl Iterator<Item = Intent> + '_ { self.remote.pending() }
    fn now(&self) -> Result<u64, Error> { self.clock.now().map_err(|_| Error::Clock) }

    pub fn prepare_heartbeat(&self, node: Hash, session: Session) -> Result<Pending, Error> {
        self.registry.prepare_heartbeat(node, session).map_err(Error::Pairing)
    }

    pub fn apply_heartbeat(&mut self, pending: Pending, proof: Proof) -> Result<(), Error> {
        let now = self.now()?;
        let (_, control) = self.transport.parts();
        self.registry.finish_heartbeat(control, pending, proof, now).map_err(Error::Pairing)
    }
    /// Persist suspension before fencing grants. Always attempt the
    /// fence even if local control fails; no inferred resource release.
    pub fn suspend(&mut self, node: Hash, session: Session) -> Result<(), Error> {
        let identity = self.registry.identity(node).map_err(Error::Pairing)?;
        if identity.pin != session.peer || identity.epoch != session.epoch { return Err(Error::Config); }
        self.registry.suspend(node, session.epoch).map_err(Error::Pairing)?;
        let disconnected = {
            let (_, control) = self.transport.parts();
            control.disconnected(session).map_err(Error::Control)
        };
        let now = self.now()?;
        let fenced = self.transport.fence_pairing(&self.registry, now).map_err(Error::Transport);
        disconnected?;
        fenced?;
        Ok(())
    }

    /// Persist the exact remote mapping before consuming the F19/F23
    /// admission. Use the owner's current monotonic time only for the
    /// evaluation; the timestamps of independent observations stay intact.
    pub fn prepare_admission(&mut self, mut input: AdmissionInput) -> Result<Admission, Error> {
        let now = self.now()?;
        let participant = input.request.participant;
        if input.request.binding.side != Side::Coordinator || participant.data.is_none()
            || self.transport.tracks_participant(participant) || input.routes.is_empty()
            || input.routes.len() > 128 || input.max_age_ms == 0
            || input.max_age_ms > self.max_age_ms
        { return Err(Error::Config); }
        self.transport.require_starting(participant, now).map_err(Error::Transport)?;
        let identity = self.registry.identity(input.node).map_err(Error::Pairing)?;
        if input.session.peer != identity.pin || input.session.epoch != participant.fence.peer_epoch
            || input.request.binding.peer != identity.pin
        { return Err(Error::Config); }
        self.remote.register(&self.registry, input.node, participant, now).map_err(Error::Remote)?;
        input.request.now_ms = now;
        input.policy.now = now;
        let result = self.transport.grant_and_admit_authenticated(&self.registry, input.node, input.session,
            input.request, &input.routes, input.policy, input.selected, input.rate,
            &input.reviewed, &input.latest, input.max_age_ms, input.trust, now)
            .map_err(Error::Transport);
        if result.is_err() { self.cancel(participant.fence.run)?; }
        result
    }

    pub fn register_remote(&mut self, node: Hash, participant: Participant) -> Result<(), Error> {
        let now = self.now()?;
        self.remote.register(&self.registry, node, participant, now).map_err(Error::Remote)
    }

    pub async fn monitor_step(&mut self) -> Result<StopProgress, Error> {
        let mut adapter = CombinedStops { local: &mut self.local, remote: &mut self.remote };
        self.transport.monitor_authenticated_step(&self.registry, &self.collector, &self.clock,
            self.max_age_ms, &mut adapter).await.map_err(Error::Transport)
    }
    pub fn cancel(&mut self, run: RunId) -> Result<StopProgress, Error> {
        let now = self.now()?;
        let mut adapter = CombinedStops { local: &mut self.local, remote: &mut self.remote };
        self.transport.cancel_run(run, now, &mut adapter).map_err(Error::Transport)
    }
    pub fn shutdown_step(&mut self) -> Result<StopProgress, Error> {
        let now = match self.now() {
            Ok(now) => now,
            Err(error) => {
                let (host, control) = self.transport.parts();
                let _ = host.request_shutdown(control);
                return Err(error);
            }
        };
        let mut adapter = CombinedStops { local: &mut self.local, remote: &mut self.remote };
        self.transport.shutdown_step(now, &mut adapter).map_err(Error::Transport)
    }
    /// A short, reviewed one-shot listener for execution heartbeat.
    /// The local producer coordinates when the worker dials this plan.
    pub async fn collect_execution_pulse(&mut self, participant: Participant, server: &Server,
        plan: sockets::Plan, timeout_ms: u64) -> Result<Hash, Error> {
        if timeout_ms == 0 || timeout_ms > 1000 { return Err(Error::Config); }
        let budget = sockets::Deadline::new(timeout_ms).map_err(Error::Sockets)?;
        let now = self.now()?;
        self.transport.next_execution_pulse(participant, now).map_err(Error::Transport)?;
        let socket = sockets::Listener::bind(plan).map_err(Error::Sockets)?
            .accept(budget.remaining().map_err(Error::Sockets)?).await.map_err(Error::Sockets)?;
        self.remote.receive_live_pulse(&self.registry, participant, server, socket.stream, socket.route,
            budget.remaining().map_err(Error::Sockets)?, &self.clock, &mut self.transport)
            .await.map_err(Error::Remote)
    }

    pub async fn stop_remote(&mut self, participant: Participant, server: &Server,
        plan: PairPlan, timeout_ms: u64) -> Result<(), Error> {
        let now = self.now()?;
        self.transport.require_stopping(participant, now).map_err(Error::Transport)?;
        let deadline = sockets::Deadline::new(timeout_ms).map_err(Error::Sockets)?;
        let listener = plan.bind().map_err(Error::Sockets)?;
        self.notify_pair(participant, plan, PairPurpose::Stop, deadline)?;
        self.remote.accept_live_stop(&self.registry, participant, server, listener,
            deadline.remaining().map_err(Error::Sockets)?, &self.clock, &mut self.transport).await.map_err(Error::Remote)
    }
    pub async fn collect_absence(&mut self, participant: Participant, server: &Server,
        plan: PairPlan, timeout_ms: u64) -> Result<AbsenceProgress, Error> {
        let now = self.now()?;
        self.transport.require_stopping(participant, now).map_err(Error::Transport)?;
        let deadline = sockets::Deadline::new(timeout_ms).map_err(Error::Sockets)?;
        let listener = plan.bind().map_err(Error::Sockets)?;
        self.notify_pair(participant, plan, PairPurpose::Absence, deadline)?;
        self.remote.accept_live_absence(&self.registry, participant, server, listener,
            deadline.remaining().map_err(Error::Sockets)?, &self.clock, &mut self.transport).await.map_err(Error::Remote)
    }

    /// Bounded batch of independent F20 runs, with distinct workers and grants.
    /// Prebind all listeners before the first Ready. Readiness is committed
    /// serially under one deadline; payload pumps then run concurrently.
    /// Runtime/peer failures cancel only their run; shared journal/monitor
    /// failure still seals the service. Returned reports are observations,
    /// not a success verdict; canceled runs remain visible in F20.
    /// This deliberately does not start the F20 coordinator or synthesize
    /// placement. Local sockets must have been supplied by its owner.
    pub async fn run_relays(&mut self, server: &Server, inputs: Vec<RelayInput>,
        ready_timeout_ms: u64, incoming: mpsc::Receiver<Control>,
    ) -> Result<Vec<Report>, Error> {
        self.run_relays_inner(server, inputs, ready_timeout_ms, incoming, None, None).await
    }

    /// Automatically schedule execution pulses from F20 last_pulse and TTL.
    /// The bounded notification lane only tells a trusted local producer
    /// that a listener is bound; that producer owns remote dial coordination.
    pub async fn run_relays_scheduled(&mut self, server: &Server, inputs: Vec<RelayInput>,
        ready_timeout_ms: u64, incoming: mpsc::Receiver<Control>, plans: Vec<PulsePlan>,
        notices: mpsc::Sender<PulseNotice>,
    ) -> Result<Vec<Report>, Error> {
        if plans.len() != inputs.len() || plans.iter().enumerate().any(|(i, plan)| {
            !inputs.iter().any(|input| input.participant == plan.participant)
                || plans[..i].iter().any(|old| old.participant == plan.participant
                    || old.plan.coordinator() == plan.plan.coordinator())
        }) { return Err(Error::Config); }
        self.run_relays_inner(server, inputs, ready_timeout_ms, incoming,
            Some(PulseSchedule { plans, notices }), None).await
    }

    /// Long-lived foreground loop, including idle periods. Reports are
    /// sent to a bounded local consumer after durable observation, rather
    /// than accumulated in memory. New relay commands use the same owner.
    /// F20 creation/launch and transport admission are separate operations.
    pub async fn serve_relays(&mut self, server: &Server, incoming: mpsc::Receiver<Control>,
        notices: mpsc::Sender<PulseNotice>, reports: mpsc::Sender<Report>,
    ) -> Result<(), Error> {
        self.run_relays_inner(server, Vec::new(), 1000, incoming,
            Some(PulseSchedule { plans: Vec::new(), notices }), Some(reports)).await.map(|_| ())
    }

    async fn prepare_dynamic_relay(&mut self, server: &Server, mut input: RelayInput,
        deadline: sockets::Deadline,
    ) -> Result<ActivePump, Error> {
        let now = self.now()?;
        let identity = self.registry.identity(input.node).map_err(Error::Pairing)?;
        let session = Session { peer: identity.pin, epoch: input.participant.fence.peer_epoch };
        self.registry.verified_deadline(input.node, session, now).map_err(Error::Pairing)?;
        if !self.transport.tracks_participant(input.participant) { return Err(Error::Config); }
        input.tunnel.reviewed_coordinator_channel(input.participant, session.peer).map_err(Error::Tunnel)?;
        self.transport.require_starting(input.participant, now).map_err(Error::Transport)?;
        let listener = input.ready_plan.bind().map_err(Error::Sockets)?;
        self.notify_pair(input.participant, input.ready_plan, PairPurpose::Ready, deadline)?;
        self.remote.accept_live_ready(&self.registry, input.participant, server, listener,
            deadline.remaining().map_err(Error::Sockets)?.min(1000), &self.clock,
            &mut self.transport, Some(&mut input.tunnel)).await.map_err(Error::Remote)?;
        self.registry.verified_deadline(input.node, session, self.now()?).map_err(Error::Pairing)?;
        let channel = input.tunnel.reviewed_coordinator_channel(input.participant, session.peer).map_err(Error::Tunnel)?;
        Ok(ActivePump { participant: input.participant, node: input.node, session, channel,
            future: Box::pin(input.tunnel.coordinator(input.local_socket)) })
    }

    async fn scheduled_pulse(&mut self, server: &Server, plan: PulsePlan, until: u64,
        notices: &mpsc::Sender<PulseNotice>) -> Result<Hash, Error> {
        let now = self.now()?;
        let timeout_ms = until.checked_sub(now).filter(|n| *n > 1).ok_or(Error::Cancelled)?.min(1000);
        let budget = sockets::Deadline::new(timeout_ms).map_err(Error::Sockets)?;
        self.transport.next_execution_pulse(plan.participant, now).map_err(Error::Transport)?;
        let listener = sockets::Listener::bind(plan.plan).map_err(Error::Sockets)?;
        notices.try_send(PulseNotice { participant: plan.participant, plan: plan.plan,
            deadline: budget }).map_err(|_| Error::Cancelled)?;
        let socket = listener.accept(budget.remaining().map_err(Error::Sockets)?)
            .await.map_err(Error::Sockets)?;
        self.remote.receive_live_pulse(&self.registry, plan.participant, server, socket.stream,
            socket.route, budget.remaining().map_err(Error::Sockets)?, &self.clock,
            &mut self.transport).await.map_err(Error::Remote)
    }

    async fn run_relays_inner(&mut self, server: &Server, inputs: Vec<RelayInput>,
        ready_timeout_ms: u64, mut incoming: mpsc::Receiver<Control>, mut schedule: Option<PulseSchedule>,
        report_sink: Option<mpsc::Sender<Report>>,
    ) -> Result<Vec<Report>, Error> {
        if (inputs.is_empty() && report_sink.is_none()) || inputs.len() > MAX_BATCH_RELAYS { return Err(Error::Config); }
        for (i, input) in inputs.iter().enumerate() {
            let p = input.participant;
            if p.data.is_none() || inputs[..i].iter().any(|old| {
                old.node == input.node || old.participant.fence == p.fence
                    || old.participant.data.zip(p.data).is_some_and(|(a,b)| a.grant == b.grant)
            }) { return Err(Error::Config); }
        }
        let mut guard = RunGuard { service: self, armed: true };
        let service = &mut *guard.service;
        let budget = sockets::Deadline::new(ready_timeout_ms).map_err(Error::Sockets)?;
        let mut prepared = Vec::with_capacity(inputs.len());
        // All sockets are bound and validated before the first Ready ACK.
        for mut input in inputs {
            let now = service.now()?;
            let identity = service.registry.identity(input.node).map_err(Error::Pairing)?;
            let session = Session { peer: identity.pin, epoch: input.participant.fence.peer_epoch };
            service.registry.verified_deadline(input.node, session, now).map_err(Error::Pairing)?;
            input.tunnel.reviewed_coordinator_channel(input.participant, identity.pin).map_err(Error::Tunnel)?;
            service.transport.require_starting(input.participant, now).map_err(Error::Transport)?;
            let listener = input.ready_plan.bind().map_err(Error::Sockets)?;
            prepared.push((input, session, listener));
        }
        let mut ready = Vec::with_capacity(prepared.len());
        for (mut input, session, listener) in prepared {
            service.remote.accept_live_ready(&service.registry, input.participant, server, listener,
                budget.remaining().map_err(Error::Sockets)?, &service.clock, &mut service.transport,
                Some(&mut input.tunnel)).await.map_err(Error::Remote)?;
            service.registry.verified_deadline(input.node, session, service.now()?).map_err(Error::Pairing)?;
            let channel = input.tunnel.reviewed_coordinator_channel(input.participant, session.peer).map_err(Error::Tunnel)?;
            ready.push((input, session, channel));
        }
        let mut reports = Vec::with_capacity(ready.len());
        {
            let mut pumps = Vec::with_capacity(ready.len());
            for (mut input, session, channel) in ready {
                service.registry.verified_deadline(input.node, session, service.now()?).map_err(Error::Pairing)?;
                if input.tunnel.reviewed_coordinator_channel(input.participant, session.peer).map_err(Error::Tunnel)? != channel {
                    return Err(Error::Config);
                }
                pumps.push(ActivePump { participant: input.participant, node: input.node, session, channel,
                    future: Box::pin(input.tunnel.coordinator(input.local_socket)) });
            }
            let mut ticks = time::interval(service.period);
            ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
            let mut pending = Vec::<PendingRelay>::new();
            while !pumps.is_empty() || report_sink.is_some() {
                let mut abandoned = Vec::new();
                for entry in &pending {
                    if (entry.deadline.remaining().is_err()
                        || !service.transport.participant_active(entry.participant).map_err(Error::Transport)?)
                        && !abandoned.contains(&entry.participant.fence.run)
                    { abandoned.push(entry.participant.fence.run); }
                }
                for id in abandoned {
                    service.cancel(id)?;
                    pending.retain(|p| p.participant.fence.run != id);
                    pumps.retain(|p| p.participant.fence.run != id);
                }
                // A monitor or prior receipt may already have moved a run
                // to Stopping. Retire only that run's pumps before asking
                // for another live heartbeat window.
                let mut inactive = Vec::new();
                for pump in &pumps {
                    if !service.transport.participant_active(pump.participant).map_err(Error::Transport)?
                        && !inactive.contains(&pump.participant.fence.run)
                    { inactive.push(pump.participant.fence.run); }
                }
                for id in inactive {
                    service.cancel(id)?;
                    pumps.retain(|p| p.participant.fence.run != id);
                }
                if pumps.is_empty() && report_sink.is_none() { break; }
                if let Some(schedule) = &mut schedule {
                    schedule.plans.retain(|plan| pumps.iter().any(|pump| pump.participant == plan.participant));
                }
                let mut cancel_after = None;
                let mut completed_during_pulse = None;
                let next_pulse = match &schedule {
                    Some(schedule) => schedule.next(service, &pumps)?,
                    None => None,
                };
                let now = service.now()?;
                let completed = tokio::select! {
                    _ = async {
                        match next_pulse {
                            Some((_, due, _)) => time::sleep(Duration::from_millis(due.saturating_sub(now))).await,
                            None => std::future::pending::<()>().await,
                        }
                    } => {
                        let (plan, _, until) = next_pulse.ok_or(Error::Config)?;
                        let notices = &schedule.as_ref().ok_or(Error::Config)?.notices;
                        let (result, finished) = {
                            let pulse = service.scheduled_pulse(server, plan, until, notices);
                            tokio::pin!(pulse);
                            tokio::select! {
                                biased;
                                result = &mut pulse => (result, None),
                                report = next_report(&mut pumps) => (Err(Error::Cancelled), Some(report)),
                            }
                        };
                        if result.is_err() { cancel_after = Some(plan.participant.fence.run); }
                        finished
                    }
                    message = incoming.recv() => {
                        match message {
                            Some(Control::PrepareHeartbeat { node, session, reply }) => {
                                let _ = reply.send(service.prepare_heartbeat(node, session));
                            }
                            Some(Control::Heartbeat { pending, proof }) => service.apply_heartbeat(pending, proof)?,
                            Some(Control::ExecutionPulse { participant, plan, timeout_ms, reply }) => {
                                if !pumps.iter().any(|p| p.participant == participant) {
                                    let _ = reply.send(Err(Error::Config));
                                } else {
                                    let (result, finished) = {
                                        let pulse = service.collect_execution_pulse(participant, server, plan, timeout_ms);
                                        tokio::pin!(pulse);
                                        tokio::select! {
                                            biased;
                                            result = &mut pulse => (result, None),
                                            report = next_report(&mut pumps) => (Err(Error::Cancelled), Some(report)),
                                        }
                                    };
                                    if result.is_err() { cancel_after = Some(participant.fence.run); }
                                    let _ = reply.send(result);
                                    // A completed Future must never be polled again. Preserve
                                    // its report even if a different run's pulse was interrupted.
                                    if let Some(report) = finished {
                                        // Leave removal to the common report path below.
                                        completed_during_pulse = Some(report);
                                    }
                                }
                            }
                            Some(Control::Suspend { node, session }) => {
                                service.suspend(node, session)?;
                                // A physical worker is admitted at most once in this batch.
                                if let Some(p) = pumps.iter().find(|p| p.node == node && p.session == session) {
                                    cancel_after = Some(p.participant.fence.run);
                                }
                            }
                            Some(Control::Cancel(id)) => { cancel_after = Some(id); }
                            Some(Control::AddJournal { journal, reply }) => {
                                let result = if report_sink.is_none() || reply.is_closed() {
                                    Err(Error::Config)
                                } else { service.add_journal(journal) };
                                let _ = reply.send(result);
                            }
                            Some(Control::PrepareAdmission { input, deadline, reply }) => {
                                let participant = input.request.participant;
                                let busy = pumps.iter().any(|old| old.node == input.node
                                    || old.participant.fence == participant.fence
                                    || old.participant.data.zip(participant.data).is_some_and(|(a,b)| a.grant == b.grant))
                                    || pending.iter().any(|old| old.node == input.node
                                        || old.participant.fence == participant.fence
                                        || old.participant.data.zip(participant.data).is_some_and(|(a,b)| a.grant == b.grant));
                                let status = service.status()?;
                                if report_sink.is_none() || busy || status.sealed {
                                    let _ = reply.send(Err(Error::Config));
                                } else if status.transport.tracked >= MAX_BATCH_RELAYS {
                                    let _ = reply.send(Err(Error::Capacity));
                                } else if deadline.remaining().is_err() || reply.is_closed() {
                                    let _ = reply.send(Err(Error::Cancelled));
                                } else {
                                    let node = input.node;
                                    let now = service.now()?;
                                    let delivery_ms = input.request.handshake_ms.saturating_add(1000)
                                        .min(10_000).min(participant.expires_at.saturating_sub(now));
                                    if delivery_ms == 0 {
                                        let _ = reply.send(Err(Error::Cancelled));
                                    } else {
                                        let delivery = sockets::Deadline::new(delivery_ms).map_err(Error::Sockets)?;
                                        let result = service.prepare_admission(*input);
                                        let issued = result.is_ok();
                                        if reply.send(result).is_err() && issued {
                                            cancel_after = Some(participant.fence.run);
                                        } else if issued {
                                            pending.push(PendingRelay { participant, node, deadline: delivery });
                                        }
                                    }
                                }
                            }
                            Some(Control::AdmitRelay { input, pulse, deadline, reply }) => {
                                let participant = input.participant;
                                let issued = pending.iter().position(|old| old.participant == participant && old.node == input.node);
                                // For a fresh dynamic admission, any invalid delivery consumes
                                // the already issued tunnel. Never leave it eligible for replay.
                                let conflict = pumps.iter().any(|old| {
                                    old.node == input.node || old.participant.fence == participant.fence
                                        || old.participant.data.zip(participant.data).is_some_and(|(a,b)| a.grant == b.grant)
                                }) || schedule.as_ref().is_some_and(|s| s.plans.iter().any(|old|
                                    old.plan.coordinator() == pulse.plan.coordinator()));
                                if report_sink.is_none() || schedule.is_none() || participant.data.is_none()
                                    || pulse.participant != participant || conflict
                                {
                                    if issued.is_some() { cancel_after = Some(participant.fence.run); }
                                    let _ = reply.send(Err(Error::Config));
                                } else if pumps.len() >= MAX_BATCH_RELAYS {
                                    if issued.is_some() { cancel_after = Some(participant.fence.run); }
                                    let _ = reply.send(Err(Error::Capacity));
                                } else if deadline.remaining().is_err() || reply.is_closed()
                                    || issued.is_some_and(|i| pending[i].deadline.remaining().is_err()) {
                                    if issued.is_some() { cancel_after = Some(participant.fence.run); }
                                    let _ = reply.send(Err(Error::Cancelled));
                                } else {
                                    let deadline = if let Some(i) = issued {
                                        let entry = pending.swap_remove(i);
                                        let remaining = deadline.remaining().map_err(Error::Sockets)?
                                            .min(entry.deadline.remaining().map_err(Error::Sockets)?);
                                        sockets::Deadline::new(remaining).map_err(Error::Sockets)?
                                    } else { deadline };
                                    let (result, finished) = {
                                        let ready = service.prepare_dynamic_relay(server, input, deadline);
                                        tokio::pin!(ready);
                                        tokio::select! {
                                            biased;
                                            result = &mut ready => (result, None),
                                            report = next_report(&mut pumps) => (Err(Error::Cancelled), Some(report)),
                                        }
                                    };
                                    match result {
                                        Ok(pump) => {
                                            if reply.send(Ok(())).is_err() {
                                                drop(pump);
                                                cancel_after = Some(participant.fence.run);
                                            } else {
                                                schedule.as_mut().ok_or(Error::Config)?.plans.push(pulse);
                                                pumps.push(pump);
                                            }
                                        }
                                        Err(error) => {
                                            cancel_after = Some(participant.fence.run);
                                            let _ = reply.send(Err(error));
                                        }
                                    }
                                    completed_during_pulse = finished;
                                }
                            }
                            Some(Control::StopRemote { participant, plan, deadline, reply }) => {
                                if report_sink.is_none() || reply.is_closed() {
                                    let _ = reply.send(Err(Error::Config));
                                } else {
                                    let (result, finished) = {
                                        let operation = async {
                                            service.stop_remote(participant, server, plan,
                                                deadline.remaining().map_err(Error::Sockets)?.min(1000)).await
                                        };
                                        tokio::pin!(operation);
                                        tokio::select! {
                                            biased;
                                            result = &mut operation => (result, None),
                                            report = next_report(&mut pumps) => (Err(Error::Cancelled), Some(report)),
                                        }
                                    };
                                    let _ = reply.send(result);
                                    completed_during_pulse = finished;
                                }
                            }
                            Some(Control::CollectAbsence { participant, plan, deadline, reply }) => {
                                if report_sink.is_none() || reply.is_closed() {
                                    let _ = reply.send(Err(Error::Config));
                                } else {
                                    let (result, finished) = {
                                        let operation = async {
                                            service.collect_absence(participant, server, plan,
                                                deadline.remaining().map_err(Error::Sockets)?.min(1000)).await
                                        };
                                        tokio::pin!(operation);
                                        tokio::select! {
                                            biased;
                                            result = &mut operation => (result, None),
                                            report = next_report(&mut pumps) => (Err(Error::Cancelled), Some(report)),
                                        }
                                    };
                                    let _ = reply.send(result);
                                    completed_during_pulse = finished;
                                }
                            }
                            Some(Control::Shutdown) | None => {
                                // Explicit shutdown of a foreground server seals all
                                // admissions and retains pending cleanup in the owner.
                                if report_sink.is_none() { return Err(Error::Cancelled); }
                                service.shutdown_step()?;
                                break;
                            }
                        }
                        completed_during_pulse
                    }
                    report = next_report(&mut pumps) => Some(report),
                    _ = ticks.tick() => {
                        let outcome = {
                            let monitor = service.monitor_step();
                            tokio::pin!(monitor);
                            tokio::select! {
                                report = next_report(&mut pumps) => Some(report),
                                result = &mut monitor => { result?; None }
                            }
                        };
                        if outcome.is_none() {
                            let now = service.now()?;
                            let mut expired = Vec::new();
                            for p in &pumps {
                                if service.registry.verified_deadline(p.node, p.session, now).is_err()
                                    && !expired.contains(&p.participant.fence.run)
                                { expired.push(p.participant.fence.run); }
                            }
                            for id in expired {
                                service.cancel(id)?;
                                pumps.retain(|p| p.participant.fence.run != id);
                            }
                        }
                        outcome
                    }
                };
                if let Some((index, result)) = completed {
                    let pump = pumps.swap_remove(index);
                    let participant = pump.participant;
                    let channel = pump.channel;
                    drop(pump);
                    let id = participant.fence.run;
                    match result {
                        Ok(report) => {
                            if report.fence != participant.fence || report.channel_evidence != channel {
                                return Err(Error::Config);
                            }
                            let now = service.now()?;
                            service.transport.observe_relay(&report, now).map_err(Error::Transport)?;
                            if let Some(sink) = &report_sink {
                                sink.try_send(report).map_err(|_| Error::Capacity)?;
                            } else {
                                reports.push(report);
                            }
                            if report.end != End::Complete {
                                service.cancel(id)?;
                                pumps.retain(|p| p.participant.fence.run != id);
                            }
                        }
                        Err(_) => {
                            service.cancel(id)?;
                            pumps.retain(|p| p.participant.fence.run != id);
                        }
                    }
                }
                if let Some(id) = cancel_after {
                    service.cancel(id)?;
                    pending.retain(|p| p.participant.fence.run != id);
                    pumps.retain(|p| p.participant.fence.run != id);
                }
            }
        }
        // Each pump's local session is closed; reservations remain held
        // until independently verified absence. Complete is not run success.
        guard.armed = false;
        Ok(reports)
    }

    /// One exact managed tunnel, committed Ready, then pump concurrently
    /// with route/pairing/journal monitoring. A monitor failure, dropped
    /// control lane, cancellation or dropped future fences the service.
    /// No relay reconnection; positive absence remains a separate step.
    #[allow(clippy::too_many_arguments)]
    pub async fn run_relay(&mut self, node: Hash, participant: Participant,
        server: &Server, ready_plan: PairPlan, mut tunnel: Tunnel, local_socket: TcpStream,
        ready_timeout_ms: u64, mut incoming: mpsc::Receiver<Control>,
    ) -> Result<Report, Error> {
        let mut guard = RunGuard { service: self, armed: true };
        let service = &mut *guard.service;
        let now = service.now()?;
        let identity = service.registry.identity(node).map_err(Error::Pairing)?;
        let session = Session { peer: identity.pin, epoch: participant.fence.peer_epoch };
        service.registry.verified_deadline(node, session, now).map_err(Error::Pairing)?;
        tunnel.reviewed_coordinator_channel(participant, identity.pin).map_err(Error::Tunnel)?;
        service.transport.require_starting(participant, now).map_err(Error::Transport)?;
        let listener = ready_plan.bind().map_err(Error::Sockets)?;
        service.remote.accept_live_ready(&service.registry, participant, server, listener,
            ready_timeout_ms, &service.clock, &mut service.transport, Some(&mut tunnel))
            .await.map_err(Error::Remote)?;
        service.registry.verified_deadline(node, session, service.now()?).map_err(Error::Pairing)?;
        let channel = tunnel.reviewed_coordinator_channel(participant, identity.pin).map_err(Error::Tunnel)?;
        let result = {
            let relay = tunnel.coordinator(local_socket);
            tokio::pin!(relay);
            let mut ticks = time::interval(service.period);
            ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
            loop {
                // Capture may take several seconds: keep polling relay
                // while the monitor future is pending. No detached worker.
                tokio::select! {
                    message = incoming.recv() => {
                        match message {
                            Some(Control::PrepareHeartbeat { node, session, reply }) => {
                                // A closed reply channel is not a heartbeat.
                                let _ = reply.send(service.prepare_heartbeat(node, session));
                            }
                            Some(Control::Heartbeat { pending, proof }) => service.apply_heartbeat(pending, proof)?,
                            Some(Control::ExecutionPulse { participant: target, plan, timeout_ms, reply }) => {
                                if target != participant { return Err(Error::Config); }
                                let result = {
                                    let pulse = service.collect_execution_pulse(target, server, plan, timeout_ms);
                                    tokio::pin!(pulse);
                                    tokio::select! {
                                        biased;
                                        result = &mut pulse => result,
                                        _ = &mut relay => Err(Error::Cancelled),
                                    }
                                };
                                match result {
                                    Ok(evidence) => { let _ = reply.send(Ok(evidence)); }
                                    Err(error) => { let _ = reply.send(Err(error)); return Err(Error::Cancelled); }
                                }
                            }
                            Some(Control::Suspend { node: suspended, session: lost }) => {
                                service.suspend(suspended, lost)?;
                                if suspended == node && lost == session { break Err(Error::Cancelled); }
                            }
                            Some(Control::Cancel(run)) => {
                                service.cancel(run)?;
                                if run == participant.fence.run { break Err(Error::Cancelled); }
                            }
                            Some(Control::AddJournal { reply, .. }) => { let _ = reply.send(Err(Error::Config)); }
                            Some(Control::PrepareAdmission { reply, .. }) => { let _ = reply.send(Err(Error::Config)); }
                            Some(Control::AdmitRelay { reply, .. }) => { let _ = reply.send(Err(Error::Config)); }
                            Some(Control::StopRemote { reply, .. }) => { let _ = reply.send(Err(Error::Config)); }
                            Some(Control::CollectAbsence { reply, .. }) => { let _ = reply.send(Err(Error::Config)); }
                            Some(Control::Shutdown) | None => break Err(Error::Cancelled),
                        }
                    }
                    report = &mut relay => break report.map_err(Error::Tunnel),
                    _ = ticks.tick() => {
                        let outcome = {
                            let monitor = service.monitor_step();
                            tokio::pin!(monitor);
                            tokio::select! {
                                biased;
                                report = &mut relay => Some(report.map_err(Error::Tunnel)),
                                result = &mut monitor => { result?; None }
                            }
                        };
                        if let Some(report) = outcome { break report; }
                        service.registry.verified_deadline(node, session, service.now()?).map_err(Error::Pairing)?;
                    }
                }
            }
        };
        // At this point the actual tunnel and local socket have dropped.
        // Persist its observed result; Complete is not run completion.
        let report = result?;
        if report.fence != participant.fence || report.channel_evidence != channel {
            return Err(Error::Config);
        }
        let now = service.now()?;
        service.transport.observe_relay(&report, now).map_err(Error::Transport)?;
        if report.end != End::Complete {
            service.cancel(participant.fence.run)?;
        }
        guard.armed = false;
        Ok(report)
    }
}

struct RunGuard<'a, L: StopAdapter> { service: &'a mut Service<L>, armed: bool }
impl<L: StopAdapter> Drop for RunGuard<'_, L> {
    fn drop(&mut self) {
        if self.armed {
            // Synchronous cancellation and fencing; no fabricated receipt
            // and no blocking network in Drop. Retain owner for cleanup.
            let _ = self.service.shutdown_step();
        }
    }
}
