//! Foreground F23 owner for one coordinator relay. Local F01 caller owns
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
    rpc_mtls::{self, Tunnel},
    rpc_relay::{Report, End},
    rpc_supervisor::{Participant, RunId, Intent},
};
use std::time::Duration;
use tokio::{net::TcpStream, sync::{mpsc, oneshot}, time::{self, MissedTickBehavior}};

#[derive(Debug)]
pub enum Error {
    Config, Cancelled, Clock,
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
    Suspend { node: Hash, session: Session },
    Cancel(RunId),
    Shutdown,
}
pub fn control_lane() -> (mpsc::Sender<Control>, mpsc::Receiver<Control>) {
    mpsc::channel(16)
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
            period: Duration::from_millis(period_ms), max_age_ms })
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
    pub async fn stop_remote(&mut self, participant: Participant, server: &Server,
        plan: PairPlan, timeout_ms: u64) -> Result<(), Error> {
        let now = self.now()?;
        self.transport.require_stopping(participant, now).map_err(Error::Transport)?;
        let listener = plan.bind().map_err(Error::Sockets)?;
        self.remote.accept_live_stop(&self.registry, participant, server, listener,
            timeout_ms, &self.clock, &mut self.transport).await.map_err(Error::Remote)
    }
    pub async fn collect_absence(&mut self, participant: Participant, server: &Server,
        plan: PairPlan, timeout_ms: u64) -> Result<AbsenceProgress, Error> {
        let now = self.now()?;
        self.transport.require_stopping(participant, now).map_err(Error::Transport)?;
        let listener = plan.bind().map_err(Error::Sockets)?;
        self.remote.accept_live_absence(&self.registry, participant, server, listener,
            timeout_ms, &self.clock, &mut self.transport).await.map_err(Error::Remote)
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
                            Some(Control::Suspend { node: suspended, session: lost }) => {
                                service.suspend(suspended, lost)?;
                                if suspended == node && lost == session { break Err(Error::Cancelled); }
                            }
                            Some(Control::Cancel(run)) => {
                                service.cancel(run)?;
                                if run == participant.fence.run { break Err(Error::Cancelled); }
                            }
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
