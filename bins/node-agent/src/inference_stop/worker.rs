//! Single-runtime worker owner. A trusted host supplies a synchronous
//! contained launch adapter; this module never spawns an uncontained child,
//! accepts arbitrary commands from the wire or replays an old launch.
use super::{
    absence_store::{self, Identity, PoolBytes, ReservationPolicy, ReservationStatus, Store},
    cleanup::{self, OwnedGroup, ProcessClosed},
    linux_launch::{self, LaunchSpec},
    readiness::{self, ListenerObservation, RuntimeIdentity},
    stop_intent, StopBook,
};
use ai_ipc::credential_result::{inference_stop::{Scope, Offer, OfferTarget, OfferPurpose}, Client, Error as WireError, Hash, Route};
use ai_runtime_llamacpp::{
    rpc_route_ledger::LocalGrantClosed,
    rpc_supervisor::{Absence, Intent, Participant},
};
use std::path::Path;
use tokio::{net::TcpStream, process::Child, sync::{oneshot, mpsc}, time::{self, MissedTickBehavior}};
use crate::transport_monitor::Clock;
use std::{net::SocketAddr, time::Duration};

#[derive(Debug)]
pub enum Error {
    Binding, Busy, Clock, Recovery, LaunchUncertain,
    Store(absence_store::Error), Cleanup(cleanup::Error), Stop(super::Error),
    Launch(linux_launch::Error), Child(std::io::Error), Readiness(readiness::Error),
    Probe(super::rpc_probe::Error),
    Tunnel(ai_runtime_llamacpp::rpc_mtls::Error),
    RelayStopped,
    Sockets(super::sockets::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase { LaunchUncertain, AwaitingReadiness, AwaitingCommit, Running, Stopping, ProcessClosed }

/// A trusted launch adapter may claim Started only when containment was
/// established BEFORE execution and no asynchronous launch remains pending.
/// Uncertain is mandatory for ambiguous results; cleanup then needs an
/// explicit external launch fence, even if a process appears to have exited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchOutcome { Started, NotStarted, Uncertain }

struct Active {
    participant: Participant,
    group: OwnedGroup,
    phase: Phase,
    launch_fenced: bool,
    closed: Option<ProcessClosed>,
    child: Option<Child>,
    runtime: Option<RuntimeIdentity>,
    published_channel: Option<(Hash, SocketAddr, Hash)>,
    pulse_sequence: u64,
}
impl Active {
    fn request_stop(&mut self, intent: Intent) -> Result<(), Error> {
        if stop_intent(self.participant) != intent { return Err(Error::Binding); }
        if self.phase == Phase::ProcessClosed { return Ok(()); }
        self.phase = Phase::Stopping;
        if !self.launch_fenced {
            // A bootstrap with unknown placement may still be outside the
            // cgroup. Kill/reap the owned handle before sealing the group.
            let child = self.child.as_mut().ok_or(Error::Recovery)?;
            if child.try_wait().map_err(Error::Child)?.is_none() {
                child.start_kill().map_err(Error::Child)?;
                return Err(Error::Recovery);
            }
            self.child = None;
            self.launch_fenced = true;
        }
        self.group.seal(true).map_err(Error::Cleanup)?;
        self.group.request_kill().map_err(Error::Cleanup)
    }
}

fn observe_pulse(active: &mut Active, participant: Participant, sequence: u64, now: u64)
    -> Result<Hash, Error> {
    if active.participant != participant || now >= participant.expires_at
        || !matches!(active.phase, Phase::AwaitingReadiness | Phase::Running)
        || active.pulse_sequence.checked_add(1) != Some(sequence)
    { return Err(Error::Binding); }
    active.group.verify().map_err(Error::Cleanup)?;
    let runtime = active.runtime.ok_or(Error::Binding)?;
    let child = active.child.as_mut().ok_or(Error::Recovery)?;
    if child.try_wait().map_err(Error::Child)?.is_some() { return Err(Error::RelayStopped); }
    let pid = child.id().ok_or(Error::Recovery)?;
    let proc = std::path::PathBuf::from(format!("/proc/{pid}"));
    readiness::verify_process(&proc, runtime, &active.group.identity()).map_err(Error::Readiness)?;
    if child.try_wait().map_err(Error::Child)?.is_some() { return Err(Error::RelayStopped); }
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(b"rustollama.f23.owned-child-pulse.v1");
    h.update(super::attempt(stop_intent(participant)).map_err(|e| Error::Stop(super::Error::Wire(e)))?);
    h.update(runtime.sha256);
    h.update(pid.to_be_bytes());
    h.update(sequence.to_be_bytes());
    h.update(now.to_be_bytes());
    // Advance before the wire response; loss is uncertain and cannot
    // be replayed. Restart is stop-only, never a new active sequence.
    active.pulse_sequence = sequence;
    Ok(h.finalize().into())
}

/// If the relay future is dropped, its owned tunnel drops with it and
/// this guard fences the process. A failed kill is not an absence proof.
struct RelayGuard<'a> {
    active: &'a mut Active,
}
impl Drop for RelayGuard<'_> {
    fn drop(&mut self) {
        let _ = self.active.request_stop(stop_intent(self.active.participant));
    }
}

/// Two connected, independently reviewed control sockets from the local
/// control service. Neither is chosen by a remote request. The bounded
/// queue delivers these only when the exact participant needs stopping.
pub struct StopExchange {
    pub participant: Participant,
    pub offer_socket: TcpStream,
    pub offer_route: Route,
    pub stop_socket: TcpStream,
    pub stop_route: Route,
    deadline: super::sockets::Deadline,
}

impl StopExchange {
    /// Dial the pre-reviewed pair from the worker's bound source IP.
    /// The deadline continues ticking while queued; dequeue cannot refresh it.
    pub async fn connect(participant: Participant, plan: super::sockets::PairPlan,
        timeout_ms: u64) -> Result<Self, Error> {
        let budget = super::sockets::Deadline::new(timeout_ms).map_err(Error::Sockets)?;
        let pair = plan.connect(budget.remaining().map_err(Error::Sockets)?).await.map_err(Error::Sockets)?;
        Ok(Self { participant, offer_socket: pair.offer.stream, offer_route: pair.offer.route,
            stop_socket: pair.operation.stream, stop_route: pair.operation.route,
            deadline: budget })
    }
}

/// Periodic liveness checks have a separate, capacity-one local lane
/// and a short absolute deadline. They cannot queue behind Stop.
pub struct PulseExchange {
    participant: Participant,
    socket: TcpStream,
    route: Route,
    deadline: super::sockets::Deadline,
}
impl PulseExchange {
    pub async fn connect(participant: Participant, plan: super::sockets::Plan,
        timeout_ms: u64) -> Result<Self, Error> {
        if timeout_ms == 0 || timeout_ms > 1000 { return Err(Error::Binding); }
        let deadline = super::sockets::Deadline::new(timeout_ms).map_err(Error::Sockets)?;
        let socket = plan.connect(deadline.remaining().map_err(Error::Sockets)?).await.map_err(Error::Sockets)?;
        Ok(Self { participant, socket: socket.stream, route: socket.route, deadline })
    }
}
pub fn pulse_lane() -> (mpsc::Sender<PulseExchange>, mpsc::Receiver<PulseExchange>) {
    mpsc::channel(1)
}

/// The producer can queue at most one paired stop exchange. No task is spawned.
pub fn stop_lane() -> (mpsc::Sender<StopExchange>, mpsc::Receiver<StopExchange>) {
    mpsc::channel(1)
}

async fn stop_during_relay(
    store: &mut Store, identity: Identity, participant: Participant, client: &Client,
    mut incoming: mpsc::Receiver<StopExchange>, signal: oneshot::Sender<()>,
) -> Result<(), Error> {
    let exchange = incoming.recv().await.ok_or(Error::RelayStopped)?;
    if exchange.participant != participant { return Err(Error::Binding); }
    let timeout_ms = exchange.deadline.remaining().map_err(Error::Sockets)?;
    let started = time::Instant::now();
    let target = OfferTarget { coordinator_pin: identity.coordinator, worker_pin: identity.worker,
        node: identity.node, epoch: participant.fence.peer_epoch,
        attempt: super::attempt(stop_intent(participant)).map_err(|e| Error::Stop(super::Error::Wire(e)))?,
        purpose: OfferPurpose::Stop };
    let mut failure = None;
    let offered = client.receive_inference_offer(exchange.offer_socket, exchange.offer_route,
        target, timeout_ms, |offer| {
            store.remember_stop_challenge(offer.scope(), participant)
                .map_err(|error| { failure = Some(error); WireError::Scope })
        }).await;
    if let Some(error) = failure { return Err(Error::Store(error)); }
    let offer = offered.map_err(|e| Error::Stop(super::Error::Wire(e)))?;
    let until = started + Duration::from_millis(offer.ttl_ms.min(timeout_ms));
    let remaining = u64::try_from(until.saturating_duration_since(time::Instant::now()).as_millis())
        .map_err(|_| Error::Clock)?;
    if remaining == 0 { return Err(Error::Binding); }
    // Durable challenge has already been burned. No expectation can be
    // recovered or reused. Signal only after exact Stop authentication.
    // The ACK means the owning relay accepted a stop signal, not absence.
    client.receive_inference_stop(exchange.stop_socket, exchange.stop_route, offer.scope(), remaining,
        || signal.send(()).map_err(|_| WireError::Scope))
        .await.map_err(|e| Error::Stop(super::Error::Wire(e)))
}

/// One owned runtime at a time; durable policy may allow more, but this
/// owner intentionally does not advertise parallel launch support.
pub struct Worker {
    store: Store,
    stops: StopBook,
    active: Option<Active>,
    epoch: u64,
    now: u64,
    recovering: bool,
    sealed: bool,
    identity: Identity,
    offered: Option<(Offer, time::Instant)>,
}
impl Worker {
    fn build(store: Store, identity: Identity, epoch: u64, now: u64, recovering: bool)
        -> Result<Self, Error> {
        let stops = StopBook::new(identity.node, identity.coordinator, identity.worker, epoch, now, 384)
            .map_err(Error::Stop)?;
        Ok(Self { store, stops, active: None, epoch, now, recovering, sealed: false, identity, offered: None })
    }

    pub fn provision(root: &Path, identity: Identity, policy: ReservationPolicy,
        epoch: u64, now: u64, confirmed: bool) -> Result<Self, Error> {
        if epoch == 0 { return Err(Error::Binding); }
        let store = Store::provision_managed(root, identity, policy, confirmed).map_err(Error::Store)?;
        Self::build(store, identity, epoch, now, false)
    }

    pub fn recover(root: &Path, identity: Identity, policy: &ReservationPolicy,
        epoch: u64, now: u64) -> Result<Self, Error> {
        let store = Store::recover_managed(root, identity, policy).map_err(Error::Store)?;
        Self::build(store, identity, epoch, now, true)
    }

    fn advance(&mut self, now: u64) -> Result<(), Error> {
        if now < self.now { return Err(Error::Clock); }
        self.now = now;
        Ok(())
    }

    pub fn phase(&self) -> Option<Phase> { self.active.as_ref().map(|a| a.phase) }

    pub fn status(&self) -> Result<ReservationStatus, Error> {
        self.store.reservation_status().map_err(Error::Store)
    }

    pub fn unresolved(&self) -> Result<Vec<Participant>, Error> {
        self.store.unresolved().map_err(Error::Store)
    }

    /// The caller reviews the dedicated empty cgroup and the actual host
    /// memory pool. The launch callback is invoked once, only after limit
    /// readback AND durable reservation/group binding. The callback must
    /// synchronously establish contained execution, not move a running
    /// arbitrary PID into the group after launch.
    #[allow(clippy::too_many_arguments)]
    pub fn launch_reviewed(
        &mut self, participant: Participant, allocation: Vec<PoolBytes>, host_memory_pool: u64,
        group_path: &Path, containment_reviewed: bool, now: u64,
        launch: impl FnOnce(Participant, &Path) -> LaunchOutcome,
    ) -> Result<LaunchOutcome, Error> {
        self.prepare_launch(participant, allocation, host_memory_pool, group_path, containment_reviewed, now)?;
        let result = launch(participant, group_path);
        self.finish_launch(result)
    }

    fn prepare_launch(
        &mut self, participant: Participant, allocation: Vec<PoolBytes>, host_memory_pool: u64,
        group_path: &Path, containment_reviewed: bool, now: u64,
    ) -> Result<(), Error> {
        self.advance(now)?;
        if self.sealed || self.recovering { return Err(Error::Recovery); }
        if self.active.is_some() { return Err(Error::Busy); }
        if participant.fence.peer_epoch != self.epoch || participant.expires_at <= now {
            return Err(Error::Binding);
        }
        let host_bytes = allocation.iter().find(|p| p.pool == host_memory_pool)
            .map(|p| p.bytes).filter(|n| *n != 0).ok_or(Error::Binding)?;
        let group = OwnedGroup::attach_reviewed(participant, group_path, containment_reviewed)
            .map_err(Error::Cleanup)?;
        group.limit_host_memory(host_bytes).map_err(Error::Cleanup)?;
        self.store.reserve_group(participant, allocation, &group, now).map_err(Error::Store)?;
        // Install uncertain ownership BEFORE invoking the host callback.
        // If it panics or reports uncertainty, the reservation is retained.
        self.active = Some(Active { participant, group, phase: Phase::LaunchUncertain,
            launch_fenced: false, closed: None, child: None, runtime: None, published_channel: None, pulse_sequence: 0 });
        Ok(())
    }

    fn finish_launch(&mut self, result: LaunchOutcome) -> Result<LaunchOutcome, Error> {
        let active = self.active.as_mut().ok_or(Error::Recovery)?;
        match result {
            LaunchOutcome::Started => {
                active.phase = Phase::Running;
                active.launch_fenced = true;
            }
            LaunchOutcome::NotStarted => {
                active.phase = Phase::Stopping;
                active.launch_fenced = true;
            }
            LaunchOutcome::Uncertain => return Err(Error::LaunchUncertain),
        }
        Ok(result)
    }

    /// Concrete local Linux launch. Reserve and bind the group before
    /// spawn. Keep the child handle before any await. The marker proves
    /// bootstrap placement only, not runtime exec or protocol readiness.
    /// Dropping this future leaves owned state requiring stop/reap.
    #[allow(clippy::too_many_arguments)]
    pub async fn launch_contained(
        &mut self, participant: Participant, allocation: Vec<PoolBytes>, host_memory_pool: u64,
        group_path: &Path, containment_reviewed: bool, now: u64, spec: &LaunchSpec,
    ) -> Result<LaunchOutcome, Error> {
        self.prepare_launch(participant, allocation, host_memory_pool, group_path, containment_reviewed, now)?;
        let runtime = spec.runtime_identity().map_err(Error::Launch)?;
        let child = spec.spawn(group_path).map_err(Error::Launch)?;
        let active = self.active.as_mut().ok_or(Error::Recovery)?;
        active.child = Some(child);
        active.runtime = Some(runtime);
        let child = active.child.as_mut().ok_or(Error::Recovery)?;
        if let Err(error) = linux_launch::joined(child).await {
            let _ = child.start_kill();
            active.phase = Phase::Stopping;
            return Err(Error::Launch(error));
        }
        // No subsequent runtime code can start outside this group under
        // the reviewed root-owned containment contract.
        active.launch_fenced = true;
        active.phase = Phase::AwaitingReadiness;
        Ok(LaunchOutcome::Started)
    }

    /// Positive kernel observation of the exact owned runtime executable,
    /// unprivileged process, cgroup and IPv4 loopback listener. No network
    /// probe or protocol/version claim is inferred from a listening socket.
    pub fn observe_rpc_listener(&mut self, participant: Participant, endpoint: std::net::SocketAddrV4,
        now: u64) -> Result<ListenerObservation, Error> {
        self.tick(now)?;
        let active = self.active.as_mut().ok_or(Error::Binding)?;
        if active.participant != participant || !matches!(active.phase, Phase::AwaitingReadiness | Phase::Running)
            || now >= participant.expires_at
        { return Err(Error::Binding); }
        let child = active.child.as_mut().ok_or(Error::Binding)?;
        let runtime = active.runtime.ok_or(Error::Binding)?;
        let observation = readiness::observe(participant, child, runtime, &active.group.identity(), endpoint, now)
            .map_err(Error::Readiness)?;
        Ok(observation)
    }

    /// Probe the pinned RPC 11.0.0 profile using only HELLO and DEVICE_COUNT.
    /// Must precede the one-shot inference relay: the upstream server serves
    /// one connection at a time. No generic RPC command interface.
    pub async fn probe_rpc(&mut self, participant: Participant, endpoint: std::net::SocketAddrV4,
        now: u64, expected_devices: u32,
    ) -> Result<super::rpc_probe::ProbeReceipt, Error> {
        let start = tokio::time::Instant::now();
        let before = self.observe_rpc_listener(participant, endpoint, now)?;
        let remaining = participant.expires_at.checked_sub(now).ok_or(Error::Binding)?;
        let reply = super::rpc_probe::probe(endpoint, remaining, expected_devices).await
            .map_err(Error::Probe)?;
        let elapsed = u64::try_from(start.elapsed().as_millis()).map_err(|_| Error::Clock)?;
        let after_now = now.checked_add(elapsed).ok_or(Error::Clock)?;
        let after = self.observe_rpc_listener(participant, endpoint, after_now)?;
        if !before.same_listener(&after) { return Err(Error::Binding); }
        Ok(super::rpc_probe::ProbeReceipt::new(participant, before, after, reply))
    }

    /// A trusted local protocol adapter must independently verify the
    /// exact RPC revision and readiness of the data plane. It must not
    /// use a TLS handshake or listener observation as the protocol proof.
    /// Reobserve ownership rather than trusting a previously cached token.
    pub fn confirm_rpc_ready(&mut self, participant: Participant, endpoint: std::net::SocketAddrV4,
        now: u64, runtime_revision: Hash, protocol_revision: Hash,
        protocol_evidence: Hash, data_ready_evidence: Option<Hash>,
    ) -> Result<ai_runtime_llamacpp::rpc_supervisor::Ready, Error> {
        if [runtime_revision, protocol_revision, protocol_evidence].contains(&[0; 32])
            || data_ready_evidence == Some([0; 32])
            || data_ready_evidence.is_some() != participant.data.is_some()
        { return Err(Error::Binding); }
        let observed = self.observe_rpc_listener(participant, endpoint, now)?;
        let ready = observed.reviewed_ready(runtime_revision, protocol_revision, protocol_evidence, data_ready_evidence)
            .map_err(Error::Readiness)?;
        let active = self.active.as_mut().ok_or(Error::Binding)?;
        active.phase = Phase::Running;
        Ok(ready)
    }

    /// Stop the exact owned execution. The acknowledgement covers the
    /// request, not the subsequent process retirement or capacity return.
    pub fn request_stop(&mut self, intent: Intent) -> Result<(), Error> {
        self.active.as_mut().ok_or(Error::Binding)?.request_stop(intent)
    }

    /// Independent host fencing of a formerly uncertain launch. No future
    /// launch or migration may enter this group after this confirmation.
    pub fn confirm_launch_fenced(&mut self, participant: Participant, confirmed: bool)
        -> Result<(), Error> {
        let active = self.active.as_mut().ok_or(Error::Binding)?;
        if !confirmed || active.participant != participant || matches!(active.phase, Phase::AwaitingReadiness | Phase::Running) {
            return Err(Error::Binding);
        }
        if let Some(child) = &mut active.child {
            if child.try_wait().map_err(Error::Child)?.is_none() {
                return Err(Error::Recovery);
            }
            active.child = None;
        }
        active.launch_fenced = true;
        active.request_stop(stop_intent(participant))
    }

    pub fn tick(&mut self, now: u64) -> Result<(), Error> {
        self.advance(now)?;
        if let Some(active) = &mut self.active {
            let child_exited = match &mut active.child {
                Some(child) => child.try_wait().map_err(Error::Child)?.is_some(),
                None => false,
            };
            if child_exited || now >= active.participant.expires_at || self.sealed
                || matches!(active.phase, Phase::Stopping | Phase::LaunchUncertain | Phase::AwaitingCommit) {
                active.request_stop(stop_intent(active.participant))?;
            }
        }
        Ok(())
    }

    pub fn shutdown(&mut self) -> Result<(), Error> {
        self.sealed = true;
        if let Some(active) = &mut self.active {
            active.request_stop(stop_intent(active.participant))?;
        }
        Ok(())
    }

    /// Reopen only an unresolved exact durable cgroup for stop-only cleanup.
    /// No missing-path proof, new launch or automatic reboot reconciliation.
    pub fn recover_attempt(&mut self, participant: Participant, prior_launch_fenced: bool)
        -> Result<(), Error> {
        if !self.recovering || self.active.is_some() { return Err(Error::Recovery); }
        let identity = self.store.unresolved_group(participant).map_err(Error::Store)?
            .ok_or(Error::Recovery)?;
        let group = OwnedGroup::reopen_for_cleanup(identity, prior_launch_fenced).map_err(Error::Cleanup)?;
        self.active = Some(Active { participant, group, phase: Phase::Stopping, launch_fenced: true, closed: None, child: None, runtime: None, published_channel: None, pulse_sequence: 0 });
        Ok(())
    }

    pub fn enable_after_recovery(&mut self, prior_launch_fenced: bool) -> Result<(), Error> {
        if self.active.is_some() || self.sealed { return Err(Error::Recovery); }
        self.store.enable_managed_after_recovery(prior_launch_fenced).map_err(Error::Store)?;
        self.recovering = false;
        Ok(())
    }

    /// Poll an exact stopped group. A still populated or unverifiable group
    /// produces no token. Retain the successful observation in memory until
    /// the durable reservation receipt is committed.
    pub fn retire_process(&mut self, participant: Participant) -> Result<(), Error> {
        let active = self.active.as_mut().ok_or(Error::Binding)?;
        if active.participant != participant || !active.launch_fenced { return Err(Error::Binding); }
        if active.phase == Phase::ProcessClosed { return Ok(()); }
        if active.phase != Phase::Stopping { return Err(Error::Binding); }
        active.request_stop(stop_intent(participant))?;
        if let Some(child) = &mut active.child {
            if child.try_wait().map_err(Error::Child)?.is_none() { return Err(Error::Recovery); }
            active.child = None;
        }
        let closed = active.group.retire().map_err(Error::Cleanup)?;
        active.closed = Some(closed);
        active.phase = Phase::ProcessClosed;
        Ok(())
    }

    /// Release only after process retirement AND an exact local data-plane
    /// closure token when a grant exists. One durable write returns capacity
    /// and records the receipt; errors preserve ownership.
    pub fn release(&mut self, participant: Participant, grant: Option<&LocalGrantClosed>)
        -> Result<Absence, Error> {
        let active = self.active.as_ref().ok_or(Error::Binding)?;
        if active.participant != participant || active.phase != Phase::ProcessClosed {
            return Err(Error::Binding);
        }
        let process = active.closed.as_ref().ok_or(Error::Recovery)?;
        let absence = self.store.release_reserved(participant, process, grant).map_err(Error::Store)?;
        self.active = None;
        Ok(absence)
    }

    /// Accept an offer for a locally owned attempt, not an arbitrary
    /// network-selected participant. Reserve the raw challenge before ACK.
    /// Only a completed exchange creates a volatile one-shot permit.
    pub async fn receive_offer(
        &mut self, participant: Participant, purpose: OfferPurpose, clock: &Clock,
        client: &Client, socket: TcpStream, route: Route, timeout_ms: u64,
    ) -> Result<Scope, Error> {
        let start = time::Instant::now();
        let now = clock.now().map_err(|_| Error::Clock)?;
        self.advance(now)?;
        if timeout_ms == 0 || timeout_ms > 10_000
            || self.offered.as_ref().is_some_and(|(offer, until)| *until > start
                && !(purpose == OfferPurpose::Stop && offer.target.purpose == OfferPurpose::Ready))
            || participant.fence.peer_epoch != self.epoch
        { return Err(Error::Binding); }
        self.offered = None;
        match purpose {
            OfferPurpose::Ready => {
                if self.sealed || self.recovering || now >= participant.expires_at
                    || self.active.as_ref().is_none_or(|a| a.participant != participant || a.phase != Phase::AwaitingReadiness)
                { return Err(Error::Binding); }
            }
            OfferPurpose::Stop => {
                if self.active.as_ref().is_none_or(|a| a.participant != participant) { return Err(Error::Binding); }
            }
            OfferPurpose::Absence => {
                if self.store.receipt(participant).map_err(Error::Store)?.is_none() { return Err(Error::Binding); }
            }
        }
        let target = OfferTarget { coordinator_pin: self.identity.coordinator, worker_pin: self.identity.worker,
            node: self.identity.node, epoch: self.epoch,
            attempt: super::attempt(stop_intent(participant)).map_err(|e| Error::Stop(super::Error::Wire(e)))?,
            purpose };
        let mut failure = None;
        let result = client.receive_inference_offer(socket, route, target, timeout_ms, |offer| {
            let saved = match purpose {
                OfferPurpose::Absence => self.store.remember_absence_offer(offer.scope(), participant),
                _ => self.store.remember_stop_challenge(offer.scope(), participant),
            };
            saved.map_err(|error| { failure = Some(error); WireError::Scope })
        }).await;
        if let Some(error) = failure { return Err(Error::Store(error)); }
        let offer = result.map_err(|e| Error::Stop(super::Error::Wire(e)))?;
        let until = start + Duration::from_millis(offer.ttl_ms.min(timeout_ms));
        if time::Instant::now() >= until { return Err(Error::Binding); }
        self.offered = Some((offer, until));
        Ok(offer.scope())
    }

    /// Consume an offered challenge once, with exact purpose/scope and
    /// monotonic remaining time. No fallback on mismatch or expired offer.
    fn consume_offer(&mut self, scope: Scope, purpose: OfferPurpose, timeout_ms: u64)
        -> Result<Option<u64>, Error> {
        if timeout_ms == 0 || timeout_ms > 10_000 { return Err(Error::Binding); }
        if self.offered.as_ref().is_none_or(|(offer, _)| offer.challenge != scope.challenge) {
            return Ok(None);
        }
        let (offer, until) = self.offered.take().ok_or(Error::Binding)?;
        if offer.scope() != scope || offer.target.purpose != purpose { return Err(Error::Binding); }
        let remaining = u64::try_from(until.saturating_duration_since(time::Instant::now()).as_millis())
            .map_err(|_| Error::Clock)?;
        if remaining == 0 { return Err(Error::Binding); }
        Ok(Some(remaining.min(timeout_ms)))
    }

    /// Expected scope comes from independent authenticated local control.
    pub fn expect_stop(&mut self, scope: Scope, participant: Participant, expires_at: u64, now: u64)
        -> Result<(), Error> {
        self.advance(now)?;
        if self.active.as_ref().is_none_or(|a| a.participant != participant)
            || scope.epoch != self.epoch
            || !expires_at.checked_sub(now).is_some_and(|ttl| ttl > 0 && ttl <= 10_000)
        { return Err(Error::Binding); }
        let ttl = expires_at - now;
        let expires_at = match self.consume_offer(scope, OfferPurpose::Stop, ttl)? {
            Some(remaining) => now.checked_add(remaining).ok_or(Error::Clock)?,
            None => {
                self.store.remember_stop_challenge(scope, participant).map_err(Error::Store)?;
                expires_at
            }
        };
        self.stops.expect(scope, participant, expires_at, now).map_err(Error::Stop)
    }

    pub async fn receive_stop(&mut self, challenge: Hash, now: u64, client: &Client,
        socket: TcpStream, route: Route,
    ) -> Result<(), Error> {
        self.advance(now)?;
        let active = self.active.as_mut().ok_or(Error::Binding)?;
        self.stops.receive(challenge, now, client, socket, route, |intent| {
            active.request_stop(intent).map_err(|_| WireError::Scope)
        }).await.map_err(Error::Stop)
    }

    /// One reviewed Ready publication. The challenge is consumed durably
    /// before I/O, and current listener ownership is rechecked. This
    /// requires the independent local protocol/data readiness observations.
    #[allow(clippy::too_many_arguments)]
    pub async fn publish_ready(
        &mut self, scope: Scope, participant: Participant, endpoint: std::net::SocketAddrV4,
        now: u64, runtime_revision: Hash, protocol_revision: Hash, protocol_evidence: Hash,
        data_ready_evidence: Option<Hash>, client: &Client, socket: TcpStream, route: Route, timeout_ms: u64,
    ) -> Result<(), Error> {
        let remaining = participant.expires_at.checked_sub(now).filter(|n| *n > 0).ok_or(Error::Binding)?;
        if timeout_ms == 0 || timeout_ms > 10_000 || scope.epoch != self.epoch {
            return Err(Error::Binding);
        }
        let ready = self.confirm_rpc_ready(participant, endpoint, now, runtime_revision,
            protocol_revision, protocol_evidence, data_ready_evidence)?;
        self.store.remember_stop_challenge(scope, participant).map_err(Error::Store)?;
        let evidence = ai_ipc::credential_result::inference_stop::ReadyEvidence {
            runtime_revision: ready.runtime_revision, protocol_revision: ready.protocol_revision,
            process_evidence: ready.process_evidence, data_ready_evidence: ready.data_ready_evidence,
        };
        client.send_inference_ready(socket, route, scope, evidence, timeout_ms.min(remaining))
            .await.map_err(|e| Error::Stop(super::Error::Wire(e)))
    }

    /// Readiness publication using a positive, recent pinned-profile probe.
    /// Runtime revision and data-plane evidence still come from independent
    /// reviewed build/transport authorities; device count is not placement.
    #[allow(clippy::too_many_arguments)]
    pub async fn publish_probed_ready(
        &mut self, scope: Scope, participant: Participant, receipt: super::rpc_probe::ProbeReceipt,
        now: u64,
        tunnel: Option<&mut ai_runtime_llamacpp::rpc_mtls::Tunnel>,
        client: &Client, socket: TcpStream, route: Route, timeout_ms: u64,
    ) -> Result<(), Error> {
        let current = self.observe_rpc_listener(participant, receipt.endpoint(), now)?;
        if !receipt.matches(participant, &current, now) { return Err(Error::Binding); }
        let runtime_revision = self.active.as_ref().and_then(|a| a.runtime)
            .ok_or(Error::Binding)?.revision;
        // Obtain data evidence from the actual managed tunnel, never a
        // caller-supplied digest in this pinned-profile path. Retain the
        // mutable borrow across publication; payload starts separately.
        let mut tunnel = tunnel;
        let local = std::net::SocketAddr::V4(receipt.endpoint());
        let data_ready_evidence = match (participant.data, tunnel.as_deref_mut()) {
            (Some(_), Some(t)) => Some(t.reviewed_worker_channel(participant, scope.coordinator_pin, local)
                .map_err(Error::Tunnel)?),
            (None, None) => None,
            _ => return Err(Error::Binding),
        };
        // The committed path is distinct from the legacy one-way Ready.
        // Consume before I/O, and install relay authority only after the
        // exact authenticated post-journal confirmation.
        let remaining = participant.expires_at.checked_sub(now).filter(|n| *n > 0).ok_or(Error::Binding)?;
        if timeout_ms == 0 || timeout_ms > 10_000 || scope.epoch != self.epoch
            || self.active.as_ref().is_some_and(|a| a.published_channel.is_some())
        { return Err(Error::Binding); }
        let timeout_ms = match self.consume_offer(scope, OfferPurpose::Ready, timeout_ms.min(remaining))? {
            Some(ttl) => ttl,
            None => {
                self.store.remember_stop_challenge(scope, participant).map_err(Error::Store)?;
                timeout_ms.min(remaining)
            }
        };
        let ready = self.confirm_rpc_ready(participant, receipt.endpoint(), now, runtime_revision,
            super::rpc_probe::protocol_revision(), receipt.evidence(), data_ready_evidence)?;
        let evidence = ai_ipc::credential_result::inference_stop::ReadyEvidence {
            runtime_revision: ready.runtime_revision, protocol_revision: ready.protocol_revision,
            process_evidence: ready.process_evidence, data_ready_evidence: ready.data_ready_evidence,
        };
        // A dropped publication future leaves AwaitingCommit, which the
        // next tick treats as uncertain and stops. It cannot grant relay.
        self.active.as_mut().ok_or(Error::Binding)?.phase = Phase::AwaitingCommit;
        let result = client.publish_committed_inference_ready(socket, route, scope, evidence, timeout_ms.min(remaining))
            .await.map_err(|e| Error::Stop(super::Error::Wire(e)));
        if result.is_err() {
            let _ = self.request_stop(stop_intent(participant));
            return result;
        }
        self.active.as_mut().ok_or(Error::Binding)?.phase = Phase::Running;
        // A send may already have reached the coordinator. Report loss as
        // uncertain and fence the local execution, not as remote rollback.
        if let Some(t) = tunnel {
            match t.reviewed_worker_channel(participant, scope.coordinator_pin, local) {
                Ok(evidence) if result.is_ok() => {
                    let active = self.active.as_mut().ok_or(Error::Binding)?;
                    if active.published_channel.is_some() {
                        return Err(Error::Binding);
                    }
                    active.published_channel = Some((scope.coordinator_pin, local, evidence));
                }
                Ok(_) => {}
                Err(error) => {
                    let _ = self.request_stop(stop_intent(participant));
                    return Err(Error::Tunnel(error));
                }
            }
        }
        result
    }

    /// Drive exactly the tunnel whose Ready received an authenticated
    /// post-commit confirmation. No caller-supplied boolean can authorize
    /// the pump; the private one-shot binding is installed only by the
    /// committed publication path.
    /// No new connections/retries. Caller must monitor route and pairing
    /// in parallel via its own owner and signal stop (or revoke the grant).
    /// The sender closing is also cancellation.
    pub async fn run_published_relay(
        &mut self, participant: Participant,
        tunnel: ai_runtime_llamacpp::rpc_mtls::Tunnel,
        clock: &Clock,
        stop: oneshot::Receiver<()>,
    ) -> Result<ai_runtime_llamacpp::rpc_relay::Report, Error> {
        self.run_relay_inner(participant, tunnel, clock, stop, None, None).await
    }

    /// Keep a bounded, independently supplied Stop control lane alive
    /// concurrently with the data pump. The local owner must supply the
    /// sockets (capacity one is sufficient) and revoke on pairing/route loss.
    /// No background task, mutex over Worker, or second runtime owner.
    pub async fn run_published_relay_with_stop(
        &mut self, participant: Participant, tunnel: ai_runtime_llamacpp::rpc_mtls::Tunnel,
        clock: &Clock, stop: oneshot::Receiver<()>, client: &Client,
        incoming: mpsc::Receiver<StopExchange>,
    ) -> Result<ai_runtime_llamacpp::rpc_relay::Report, Error> {
        self.run_relay_inner(participant, tunnel, clock, stop, Some((client, incoming)), None).await
    }

    /// One owner polls data, Stop and execution Pulse together. The
    /// caller still supplies reviewed sockets, never a remote command.
    pub async fn run_published_relay_with_control(
        &mut self, participant: Participant, tunnel: ai_runtime_llamacpp::rpc_mtls::Tunnel,
        clock: &Clock, stop: oneshot::Receiver<()>, client: &Client,
        stops: mpsc::Receiver<StopExchange>, pulses: mpsc::Receiver<PulseExchange>,
    ) -> Result<ai_runtime_llamacpp::rpc_relay::Report, Error> {
        self.run_relay_inner(participant, tunnel, clock, stop, Some((client, stops)), Some((client, pulses))).await
    }

    async fn run_relay_inner(
        &mut self, participant: Participant, mut tunnel: ai_runtime_llamacpp::rpc_mtls::Tunnel,
        clock: &Clock, mut stop: oneshot::Receiver<()>,
        control: Option<(&Client, mpsc::Receiver<StopExchange>)>,
        mut pulses: Option<(&Client, mpsc::Receiver<PulseExchange>)>,
    ) -> Result<ai_runtime_llamacpp::rpc_relay::Report, Error> {
        let now = clock.now().map_err(|_| Error::Clock)?;
        self.tick(now)?;
        if self.sealed { return Err(Error::Binding); }
        let active = self.active.as_mut().ok_or(Error::Binding)?;
        if active.participant != participant || active.phase != Phase::Running {
            return Err(Error::Binding);
        }
        let (pin, local, expected) = active.published_channel.take().ok_or(Error::Binding)?;
        // Consumed before await. No other tunnel or second pump is allowed.
        let guard = RelayGuard { active };
        if tunnel.reviewed_worker_channel(participant, pin, local).map_err(Error::Tunnel)? != expected {
            return Err(Error::Binding);
        }
        let mut interval = time::interval(Duration::from_millis(100));
        interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut floor = now;
        let (signal_tx, mut signal_rx) = oneshot::channel();
        let identity = self.identity;
        let store = &mut self.store;
        let has_control = control.is_some();
        let control_future = async move {
            match control {
                Some((client, incoming)) => stop_during_relay(store, identity, participant,
                    client, incoming, signal_tx).await,
                None => std::future::pending::<Result<(), Error>>().await,
            }
        };
        tokio::pin!(control_future);
        let mut finish_ack = false;
        let result = {
            let relay = tunnel.worker();
            tokio::pin!(relay);
            'pump: loop {
                tokio::select! {
                    biased;
                    _ = &mut stop => break Err(Error::RelayStopped),
                    signal = &mut signal_rx, if has_control => {
                        // Dropping the data future closes its sockets and
                        // releases its local session lease before ACK drain.
                        finish_ack = signal.is_ok();
                        break Err(Error::RelayStopped);
                    }
                    result = &mut control_future, if has_control => {
                        // A completed or failed control exchange ends the
                        // relay conservatively. Never restart this tunnel.
                        break result.and(Err(Error::RelayStopped));
                    }
                    _ = interval.tick() => {
                        let at = clock.now().map_err(|_| Error::Clock)?;
                        if at < floor { break Err(Error::Clock); }
                        floor = at;
                        let child = guard.active.child.as_mut().ok_or(Error::Recovery)?;
                        if at >= participant.expires_at || child.try_wait().map_err(Error::Child)?.is_some() {
                            break Err(Error::RelayStopped);
                        }
                    }
                    report = &mut relay => break report.map_err(Error::Tunnel),
                    message = async {
                        match &mut pulses {
                            Some((_, incoming)) => incoming.recv().await,
                            None => std::future::pending::<Option<PulseExchange>>().await,
                        }
                    } => {
                        let exchange = message.ok_or(Error::RelayStopped)?;
                        if exchange.participant != participant { break Err(Error::Binding); }
                        let (client, _) = pulses.as_ref().ok_or(Error::Binding)?;
                        let target = ai_ipc::credential_result::inference_stop::PulseTarget {
                            coordinator_pin: identity.coordinator, worker_pin: identity.worker, node: identity.node,
                            epoch: participant.fence.peer_epoch,
                            attempt: super::attempt(stop_intent(participant)).map_err(|e| Error::Stop(super::Error::Wire(e)))?,
                        };
                        let timeout = exchange.deadline.remaining().map_err(Error::Sockets)?;
                        let pulse = client.answer_execution_pulse(exchange.socket, exchange.route, target, timeout,
                            |sequence| {
                                let now = clock.now().map_err(|_| WireError::Expired)?;
                                observe_pulse(guard.active, participant, sequence, now).map_err(|_| WireError::Scope)
                            });
                        tokio::pin!(pulse);
                        tokio::select! {
                            biased;
                            _ = &mut stop => break 'pump Err(Error::RelayStopped),
                            signal = &mut signal_rx, if has_control => {
                                finish_ack = signal.is_ok();
                                break 'pump Err(Error::RelayStopped);
                            }
                            result = &mut control_future, if has_control => {
                                break 'pump result.and(Err(Error::RelayStopped));
                            }
                            report = &mut relay => break 'pump report.map_err(Error::Tunnel),
                            result = &mut pulse => result.map_err(|e| Error::Stop(super::Error::Wire(e)))?,
                        }
                    }
                }
            }
        };
        // Payload is closed before the process stop and any remaining ACK.
        // On cancellation the guard still requests stop. No release occurs.
        let stopped = guard.active.request_stop(stop_intent(participant));
        if finish_ack {
            // The control exchange is already bounded by the original offer
            // deadline. Preserve a lost ACK as uncertainty, never as rollback.
            let ack = control_future.await;
            stopped?;
            ack?;
        } else {
            stopped?;
        }
        self.now = floor;
        result
    }

    /// Connect the configured pair, receive the exact authenticated Ready
    /// offer, run the pinned probe, and obtain the durable Ready ACK.
    /// Acquisition and all phases share a monotonic timeout.
    #[allow(clippy::too_many_arguments)]
    pub async fn connect_probed_ready(
        &mut self, participant: Participant, plan: super::sockets::PairPlan,
        endpoint: std::net::SocketAddrV4, expected_devices: u32,
        tunnel: Option<&mut ai_runtime_llamacpp::rpc_mtls::Tunnel>,
        client: &Client, clock: &Clock, timeout_ms: u64,
    ) -> Result<(), Error> {
        let budget = super::sockets::Deadline::new(timeout_ms).map_err(Error::Sockets)?;
        let pair = plan.connect(budget.remaining().map_err(Error::Sockets)?).await.map_err(Error::Sockets)?;
        let scope = self.receive_offer(participant, OfferPurpose::Ready, clock, client,
            pair.offer.stream, pair.offer.route, budget.remaining().map_err(Error::Sockets)?).await?;
        let result = async {
            let now = clock.now().map_err(|_| Error::Clock)?;
            let receipt = time::timeout(Duration::from_millis(budget.remaining().map_err(Error::Sockets)?),
                self.probe_rpc(participant, endpoint, now, expected_devices))
                .await.map_err(|_| Error::RelayStopped)??;
            let now = clock.now().map_err(|_| Error::Clock)?;
            self.publish_probed_ready(scope, participant, receipt, now, tunnel,
                client, pair.operation.stream, pair.operation.route,
                budget.remaining().map_err(Error::Sockets)?).await
        }.await;
        if result.is_err() {
            self.offered = None;
            let _ = self.request_stop(stop_intent(participant));
        }
        result
    }

    /// Exact Stop exchange for an idle/awaiting/stopping worker. While a
    /// relay owns the worker, use StopExchange::connect and its stop lane.
    pub async fn connect_stop(
        &mut self, participant: Participant, plan: super::sockets::PairPlan,
        client: &Client, clock: &Clock, timeout_ms: u64,
    ) -> Result<(), Error> {
        let budget = super::sockets::Deadline::new(timeout_ms).map_err(Error::Sockets)?;
        let pair = plan.connect(budget.remaining().map_err(Error::Sockets)?).await.map_err(Error::Sockets)?;
        let scope = self.receive_offer(participant, OfferPurpose::Stop, clock, client,
            pair.offer.stream, pair.offer.route, budget.remaining().map_err(Error::Sockets)?).await?;
        let now = clock.now().map_err(|_| Error::Clock)?;
        let expires = now.checked_add(budget.remaining().map_err(Error::Sockets)?).ok_or(Error::Clock)?;
        self.expect_stop(scope, participant, expires, now)?;
        self.receive_stop(scope.challenge, now, client, pair.operation.stream, pair.operation.route).await
    }

    /// Re-present only an immutable local absence receipt on a new scope.
    /// Respond only from the actual owned live Child, with exact sequence
    /// and current process/cgroup identity. This is a liveness observation,
    /// not a device readiness, payload progress or resource release proof.
    pub async fn answer_execution_pulse(&mut self, participant: Participant, client: &Client,
        socket: TcpStream, route: Route, clock: &Clock, timeout_ms: u64,
    ) -> Result<(), Error> {
        let now = clock.now().map_err(|_| Error::Clock)?;
        self.tick(now)?;
        let identity = self.identity;
        let active = self.active.as_mut().ok_or(Error::Binding)?;
        if active.participant != participant || !matches!(active.phase, Phase::AwaitingReadiness | Phase::Running) {
            return Err(Error::Binding);
        }
        let target = ai_ipc::credential_result::inference_stop::PulseTarget {
            coordinator_pin: identity.coordinator, worker_pin: identity.worker, node: identity.node,
            epoch: participant.fence.peer_epoch,
            attempt: super::attempt(stop_intent(participant)).map_err(|e| Error::Stop(super::Error::Wire(e)))?,
        };
        let remaining = participant.expires_at.checked_sub(now).filter(|n| *n > 0).ok_or(Error::Binding)?;
        if timeout_ms == 0 || timeout_ms > 10_000 { return Err(Error::Binding); }
        let result = client.answer_execution_pulse(socket, route, target, timeout_ms.min(remaining), |sequence| {
            let now = clock.now().map_err(|_| WireError::Expired)?;
            observe_pulse(active, participant, sequence, now).map_err(|_| WireError::Scope)
        }).await.map_err(|e| Error::Stop(super::Error::Wire(e)));
        if result.is_err() { let _ = active.request_stop(stop_intent(participant)); }
        result
    }

    pub async fn connect_absence(
        &mut self, participant: Participant, plan: super::sockets::PairPlan,
        client: &Client, clock: &Clock, timeout_ms: u64,
    ) -> Result<(), Error> {
        let budget = super::sockets::Deadline::new(timeout_ms).map_err(Error::Sockets)?;
        let pair = plan.connect(budget.remaining().map_err(Error::Sockets)?).await.map_err(Error::Sockets)?;
        let scope = self.receive_offer(participant, OfferPurpose::Absence, clock, client,
            pair.offer.stream, pair.offer.route, budget.remaining().map_err(Error::Sockets)?).await?;
        self.publish_absence(scope, participant, client, pair.operation.stream, pair.operation.route,
            budget.remaining().map_err(Error::Sockets)?).await
    }

    pub async fn publish_absence(&mut self, scope: Scope, participant: Participant,
        client: &Client, socket: TcpStream, route: Route, timeout_ms: u64,
    ) -> Result<(), Error> {
        if let Some(timeout_ms) = self.consume_offer(scope, OfferPurpose::Absence, timeout_ms)? {
            let absence = self.store.receipt(participant).map_err(Error::Store)?.ok_or(Error::Recovery)?;
            return super::publish_absence(client, socket, route, scope, participant, absence, timeout_ms)
                .await.map_err(|e| Error::Stop(super::Error::Wire(e)));
        }
        self.store.publish(scope, participant, client, socket, route, timeout_ms).await.map_err(Error::Store)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ai_runtime_llamacpp::rpc_supervisor::{Fence, RunId};
    use std::{fs, os::unix::fs::PermissionsExt};

    #[tokio::test(flavor = "current_thread")]
    async fn owner_rejects_wrong_epoch_and_recovery_launch_before_callback() {
        let root = tempfile::tempdir().unwrap_or_else(|_| panic!("fixture"));
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700))
            .unwrap_or_else(|_| panic!("permissions"));
        let identity = Identity { installation: [1;32], node: [2;32], coordinator: [3;32], worker: [4;32] };
        let policy = ReservationPolicy { node: 1, max_active: 1,
            pools: vec![PoolBytes { pool: 1, bytes: 100 }], review: [5;32] };
        let p = Participant {
            fence: Fence { run: RunId { incarnation: 1, job: 1 }, node: 1, peer_epoch: 2, generation: 1 },
            reservation: [6;32], expires_at: 100, data: None,
        };
        let allocation = vec![PoolBytes { pool: 1, bytes: 50 }];
        let mut worker = Worker::provision(root.path(), identity, policy.clone(), 3, 10, true)
            .unwrap_or_else(|_| panic!("provision"));
        assert!(matches!(worker.launch_reviewed(p, allocation.clone(), 1, Path::new("/invalid"), true, 11,
            |_, _| panic!("must not launch")), Err(Error::Binding)));
        assert!(worker.phase().is_none());
        assert_eq!(worker.status().ok().map(|s| s.held), Some(0));
        drop(worker);
        let mut worker = Worker::recover(root.path(), identity, &policy, 2, 20)
            .unwrap_or_else(|_| panic!("recover"));
        assert!(matches!(worker.launch_reviewed(p, allocation, 1, Path::new("/invalid"), true, 21,
            |_, _| panic!("must not launch")), Err(Error::Recovery)));
        assert!(worker.enable_after_recovery(false).is_err());
        assert!(worker.enable_after_recovery(true).is_ok());
        assert!(worker.shutdown().is_ok());
        assert!(worker.tick(19).is_err());
    }
}
