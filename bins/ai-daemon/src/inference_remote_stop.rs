//! Explicit remote stop delivery over a separate mTLS ALPN. No discovery,
//! automatic connection, launch, remote absence proof or resource release.
use crate::inference_transport::{self, AbsenceProgress, DaemonTransport, Recovery, StopAdapter};
use ai_node_agent::transport_monitor::Clock;
use ai_ipc::credential_result::{inference_stop::{Scope, Offer, OfferTarget, OfferPurpose}, Client, Error as WireError, Hash, Route, Server};
use ai_node_agent::{control::Session, credential_pairing::{self, Registry, State}};
use ai_runtime_llamacpp::{
    rpc_journal::DispatchUnconfirmed,
    rpc_supervisor::{Absence, Intent, Participant},
};
use ai_node_agent::inference_stop::{stop_intent, mappings::{self, Mapping, Store}};
use std::{path::Path, collections::BTreeMap, time::Duration};
use tokio::time::Instant;
use tokio::net::TcpStream;

const MAX_STOPS: usize = 384;
const MAX_RECEIPT_CHALLENGES: usize = 4096;

#[derive(Debug)]
pub enum Error {
    Binding,
    Capacity,
    Lifecycle(inference_transport::Error),
    Storage(mappings::Error),
    Pairing(credential_pairing::Error),
    Wire(WireError),
    Sockets(ai_node_agent::inference_stop::sockets::Error),
}

fn attempt(intent: Intent) -> Result<Hash, Error> {
    ai_node_agent::inference_stop::attempt(intent).map_err(Error::Wire)
}

/// Sockets supplied by the reviewed local F01 control owner. The
/// coordinator does not discover or dial an address selected by the peer.
pub struct OperationSockets {
    pub offer: TcpStream,
    pub offer_route: Route,
    pub operation: TcpStream,
    pub operation_route: Route,
}

impl From<ai_node_agent::inference_stop::sockets::SocketPair> for OperationSockets {
    fn from(pair: ai_node_agent::inference_stop::sockets::SocketPair) -> Self {
        Self { offer: pair.offer.stream, offer_route: pair.offer.route,
            operation: pair.operation.stream, operation_route: pair.operation.route }
    }
}

struct Entry {
    intent: Intent,
    node: Hash,
    pin: Hash,
    pending: bool,
    acknowledged: bool,
}

/// Trusted host registers the exact stable node/participant mapping before
/// launch. The journal's synchronous dispatch queues only known Stop intents.
pub struct RemoteStops {
    entries: Vec<Entry>,
    max: usize,
    store: Option<Store>,
    receipt_challenges: std::collections::BTreeSet<Hash>,
    offered: BTreeMap<Hash, (Offer, Instant)>,
}

impl RemoteStops {
    pub fn new(max: usize) -> Result<Self, Error> {
        if max == 0 || max > MAX_STOPS { return Err(Error::Capacity); }
        Ok(Self { entries: Vec::new(), max, store: None, receipt_challenges: Default::default(), offered: Default::default() })
    }

    /// Explicit new durable mapping store; no fallback if recovery fails.
    pub fn provision(root: &Path, registry: &Registry, max: usize, confirmed: bool) -> Result<Self, Error> {
        let store = Store::provision(root, registry.installation(), registry.coordinator_pin(), max, confirmed)
            .map_err(Error::Storage)?;
        Ok(Self { entries: Vec::new(), max, store: Some(store), receipt_challenges: Default::default(), offered: Default::default() })
    }

    /// Restore routing tombstones only. All entries remain non-pending
    /// until the recovered F20 journal explicitly emits a Stop again.
    pub fn recover(root: &Path, registry: &Registry) -> Result<Self, Error> {
        let store = Store::recover(root, registry.installation(), registry.coordinator_pin())
            .map_err(Error::Storage)?;
        let mut entries = Vec::new();
        for mapping in store.entries().map_err(Error::Storage)? {
            let identity = registry.identity(mapping.node).map_err(Error::Pairing)?;
            if identity.pin != mapping.pin || identity.epoch < mapping.participant.fence.peer_epoch {
                return Err(Error::Binding);
            }
            entries.push(Entry { intent: stop_intent(mapping.participant), node: mapping.node,
                pin: mapping.pin, pending: false, acknowledged: false });
        }
        Ok(Self { entries, max: store.max(), store: Some(store), receipt_challenges: Default::default(), offered: Default::default() })
    }

    pub fn register(
        &mut self, registry: &Registry, node: Hash, participant: Participant, now: u64,
    ) -> Result<(), Error> {
        let identity = registry.identity(node).map_err(Error::Pairing)?;
        let intent = stop_intent(participant);
        attempt(intent)?;
        if identity.state != State::Active || identity.epoch != participant.fence.peer_epoch {
            return Err(Error::Binding);
        }
        registry.verified_deadline(node, Session { peer: identity.pin, epoch: identity.epoch }, now)
            .map_err(Error::Pairing)?;
        if now >= participant.expires_at || self.entries.iter().any(|e| {
            matches!(e.intent, Intent::Stop { fence, data, .. }
                if fence == participant.fence
                    || data.zip(participant.data).is_some_and(|(a, b)| a.grant == b.grant))
        }) {
            return Err(Error::Binding);
        }
        if self.entries.len() >= self.max { return Err(Error::Capacity); }
        if let Some(store) = &mut self.store {
            if !store.matches(registry.installation(), registry.coordinator_pin()) {
                return Err(Error::Binding);
            }
            store.append(Mapping { node, pin: identity.pin, participant }).map_err(Error::Storage)?;
        }
        self.entries.push(Entry { intent, node, pin: identity.pin, pending: false, acknowledged: false });
        Ok(())
    }

    fn challenge_used(&self, challenge: Hash) -> Result<bool, Error> {
        if self.receipt_challenges.contains(&challenge) { return Ok(true); }
        match &self.store {
            Some(store) => store.challenge_used(challenge).map_err(Error::Storage),
            None => Ok(false),
        }
    }

    fn consume_challenge(&mut self, challenge: Hash) -> Result<(), Error> {
        if challenge == [0;32] || self.challenge_used(challenge)? { return Err(Error::Binding); }
        if self.receipt_challenges.len() >= MAX_RECEIPT_CHALLENGES { return Err(Error::Capacity); }
        if let Some(store) = &mut self.store {
            store.remember_challenge(challenge).map_err(Error::Storage)?;
        }
        self.receipt_challenges.insert(challenge);
        Ok(())
    }

    fn challenge_available(&self, challenge: Hash, intent: Intent, purpose: OfferPurpose) -> Result<bool, Error> {
        if let Some((offer, until)) = self.offered.get(&challenge) {
            return Ok(Instant::now() < *until && offer.target.purpose == purpose
                && offer.target.attempt == attempt(intent)?);
        }
        Ok(!self.challenge_used(challenge)?)
    }

    fn consume_operation(&mut self, scope: Scope, purpose: OfferPurpose, timeout_ms: u64) -> Result<u64, Error> {
        if timeout_ms == 0 || timeout_ms > 10_000 { return Err(Error::Binding); }
        if let Some((offer, until)) = self.offered.remove(&scope.challenge) {
            if offer.scope() != scope || offer.target.purpose != purpose { return Err(Error::Binding); }
            let remaining = u64::try_from(until.saturating_duration_since(Instant::now()).as_millis())
                .map_err(|_| Error::Binding)?;
            if remaining == 0 { return Err(Error::Binding); }
            return Ok(timeout_ms.min(remaining));
        }
        self.consume_challenge(scope.challenge)?;
        Ok(timeout_ms)
    }

    /// Generate and reserve a fresh challenge before delivering it to a
    /// worker. Only successful authenticated offer ACK creates an in-memory
    /// operation permit. Crash, timeout, lost ACK and cancellation burn it.
    #[allow(clippy::too_many_arguments)]
    pub async fn offer_challenge(
        &mut self, registry: &Registry, participant: Participant, purpose: OfferPurpose,
        server: &Server, socket: TcpStream, route: Route, ttl_ms: u64,
        clock: &Clock, transport: &mut DaemonTransport,
    ) -> Result<Scope, Error> {
        if self.store.is_none() || ttl_ms == 0 || ttl_ms > 10_000 { return Err(Error::Binding); }
        let started = Instant::now();
        self.offered.retain(|_, (_, until)| *until > started);
        if self.offered.len() >= MAX_STOPS { return Err(Error::Capacity); }
        let now = clock.now().map_err(|e| Error::Lifecycle(inference_transport::Error::Monitor(e)))?;
        let challenge = mappings::fresh_challenge().map_err(Error::Storage)?;
        let intent = stop_intent(participant);
        let scope = match purpose {
            OfferPurpose::Ready => {
                transport.require_starting(participant, now).map_err(Error::Lifecycle)?;
                self.ready_scope(registry, participant, challenge, now)?
            }
            OfferPurpose::Stop => {
                transport.require_stopping(participant, now).map_err(Error::Lifecycle)?;
                self.scope(registry, intent, challenge)?
            }
            OfferPurpose::Absence => {
                transport.require_stopping(participant, now).map_err(Error::Lifecycle)?;
                self.absence_scope(registry, intent, challenge)?
            }
        };
        let ttl_ms = if purpose == OfferPurpose::Ready {
            let session = Session { peer: scope.worker_pin, epoch: scope.epoch };
            let deadline = registry.verified_deadline(scope.node, session, now).map_err(Error::Pairing)?
                .min(participant.expires_at);
            ttl_ms.min(deadline.checked_sub(now).filter(|n| *n > 0).ok_or(Error::Binding)?)
        } else { ttl_ms };
        let offer = Offer { target: OfferTarget { coordinator_pin: scope.coordinator_pin,
            worker_pin: scope.worker_pin, node: scope.node, epoch: scope.epoch,
            attempt: scope.attempt, purpose }, challenge, ttl_ms };
        self.consume_challenge(challenge)?;
        let until = started + Duration::from_millis(ttl_ms);
        server.send_inference_offer(socket, route, offer, ttl_ms).await.map_err(Error::Wire)?;
        if Instant::now() >= until { return Err(Error::Binding); }
        self.offered.insert(challenge, (offer, until));
        Ok(scope)
    }

    fn owns_fence(&self, intent: Intent) -> bool {
        let Intent::Stop { fence, .. } = intent else { return false; };
        self.entries.iter().any(|e| matches!(e.intent, Intent::Stop { fence: expected, .. } if expected == fence))
    }

    pub(crate) fn durable_for(&self, registry: &Registry) -> bool {
        self.store.as_ref().is_some_and(|s| s.matches(registry.installation(), registry.coordinator_pin()))
    }

    pub fn pending(&self) -> impl Iterator<Item = Intent> + '_ {
        self.entries.iter().filter(|e| e.pending && !e.acknowledged).map(|e| e.intent)
    }

    /// An independent control channel supplies this fresh reviewed challenge
    /// to the worker before a socket is accepted. No arbitrary peer input.
    pub fn scope(&self, registry: &Registry, intent: Intent, challenge: Hash) -> Result<Scope, Error> {
        if self.store.as_ref().is_some_and(|store| !store.matches(registry.installation(), registry.coordinator_pin())) {
            return Err(Error::Binding);
        }
        let entry = self.entries.iter().find(|e| e.intent == intent && e.pending && !e.acknowledged)
            .ok_or(Error::Binding)?;
        let identity = registry.identity(entry.node).map_err(Error::Pairing)?;
        let Intent::Stop { fence, .. } = intent else { return Err(Error::Binding); };
        // Cleanup is intentionally allowed after heartbeat expiry or suspension,
        // but never on a different epoch or a fully revoked identity.
        if identity.pin != entry.pin || identity.epoch != fence.peer_epoch
            || !matches!(identity.state, State::Active | State::Suspended | State::Revoking)
            || challenge == [0; 32] || !self.challenge_available(challenge, intent, OfferPurpose::Stop)?
        {
            return Err(Error::Binding);
        }
        Ok(Scope {
            coordinator_pin: registry.coordinator_pin(), worker_pin: entry.pin,
            node: entry.node, epoch: fence.peer_epoch, attempt: attempt(intent)?, challenge,
        })
    }

    /// Readiness is permitted only for an exact mapped, non-stopping
    /// participant on a currently verified active pairing epoch.
    pub fn ready_scope(&self, registry: &Registry, participant: Participant, challenge: Hash, now: u64)
        -> Result<Scope, Error> {
        if now >= participant.expires_at || challenge == [0;32]
            || !self.challenge_available(challenge, stop_intent(participant), OfferPurpose::Ready)?
            || self.store.as_ref().is_none_or(|s| !s.matches(registry.installation(), registry.coordinator_pin()))
        { return Err(Error::Binding); }
        let intent = stop_intent(participant);
        let entry = self.entries.iter().find(|e| e.intent == intent && !e.pending).ok_or(Error::Binding)?;
        let identity = registry.identity(entry.node).map_err(Error::Pairing)?;
        if identity.pin != entry.pin || identity.epoch != participant.fence.peer_epoch || identity.state != State::Active {
            return Err(Error::Binding);
        }
        registry.verified_deadline(entry.node, Session { peer: entry.pin, epoch: identity.epoch }, now)
            .map_err(Error::Pairing)?;
        Ok(Scope { coordinator_pin: registry.coordinator_pin(), worker_pin: entry.pin,
            node: entry.node, epoch: identity.epoch, attempt: attempt(intent)?, challenge })
    }

    /// The external control owner distributes an independently fresh scope.
    /// Both before and after network I/O the exact F20 participant must be
    /// Starting and the pairing heartbeat must still be verified.
    #[allow(clippy::too_many_arguments)]
    pub async fn receive_live_ready(
        &mut self, registry: &Registry, participant: Participant, challenge: Hash,
        server: &Server, socket: TcpStream, route: Route, timeout_ms: u64,
        clock: &Clock, transport: &mut DaemonTransport,
    ) -> Result<(), Error> {
        let now = clock.now().map_err(|e| Error::Lifecycle(inference_transport::Error::Monitor(e)))?;
        transport.require_starting(participant, now).map_err(Error::Lifecycle)?;
        let scope = self.ready_scope(registry, participant, challenge, now)?;
        let deadline = registry.verified_deadline(scope.node, Session { peer: scope.worker_pin, epoch: scope.epoch }, now)
            .map_err(Error::Pairing)?.min(participant.expires_at);
        let remaining = deadline.checked_sub(now).filter(|n| *n > 0).ok_or(Error::Binding)?;
        if timeout_ms == 0 || timeout_ms > 10_000 { return Err(Error::Binding); }
        if self.offered.contains_key(&challenge) { return Err(Error::Binding); }
        self.consume_challenge(challenge)?;
        let evidence = server.receive_inference_ready(socket, route, scope, timeout_ms.min(remaining))
            .await.map_err(Error::Wire)?;
        let now = clock.now().map_err(|e| Error::Lifecycle(inference_transport::Error::Monitor(e)))?;
        registry.verified_deadline(scope.node, Session { peer: scope.worker_pin, epoch: scope.epoch }, now)
            .map_err(Error::Pairing)?;
        let ready = ai_runtime_llamacpp::rpc_supervisor::Ready {
            fence: participant.fence, reservation: participant.reservation, data: participant.data,
            runtime_revision: evidence.runtime_revision, protocol_revision: evidence.protocol_revision,
            process_evidence: evidence.process_evidence, data_ready_evidence: evidence.data_ready_evidence,
        };
        transport.record_remote_ready(participant, ready, now).map_err(Error::Lifecycle)
    }

    /// Product readiness exchange: compare the worker's exporter evidence
    /// to our actual managed tunnel, persist the exact F20 Ready and send
    /// a positive confirmation only while pairing and journal are live.
    #[allow(clippy::too_many_arguments)]
    pub async fn commit_live_ready(
        &mut self, registry: &Registry, participant: Participant, challenge: Hash,
        server: &Server, socket: TcpStream, route: Route, timeout_ms: u64,
        clock: &Clock, transport: &mut DaemonTransport,
        mut tunnel: Option<&mut ai_runtime_llamacpp::rpc_mtls::Tunnel>,
    ) -> Result<(), Error> {
        let now = clock.now().map_err(|e| Error::Lifecycle(inference_transport::Error::Monitor(e)))?;
        transport.require_starting(participant, now).map_err(Error::Lifecycle)?;
        let scope = self.ready_scope(registry, participant, challenge, now)?;
        let session = Session { peer: scope.worker_pin, epoch: scope.epoch };
        let deadline = registry.verified_deadline(scope.node, session, now)
            .map_err(Error::Pairing)?.min(participant.expires_at);
        let remaining = deadline.checked_sub(now).filter(|n| *n > 0).ok_or(Error::Binding)?;
        if timeout_ms == 0 || timeout_ms > 10_000 { return Err(Error::Binding); }
        let channel = match (participant.data, tunnel.as_deref_mut()) {
            (Some(_), Some(t)) => Some(t.reviewed_coordinator_channel(participant, scope.worker_pin)
                .map_err(|_| Error::Binding)?),
            (None, None) => None,
            _ => return Err(Error::Binding),
        };
        let timeout_ms = self.consume_operation(scope, OfferPurpose::Ready, timeout_ms.min(remaining))?;
        let mut failure = None;
        let result = server.commit_inference_ready(socket, route, scope, timeout_ms, |evidence| {
            let commit = (|| -> Result<(), Error> {
                let now = clock.now().map_err(|e| Error::Lifecycle(inference_transport::Error::Monitor(e)))?;
                registry.verified_deadline(scope.node, session, now).map_err(Error::Pairing)?;
                if evidence.data_ready_evidence != channel { return Err(Error::Binding); }
                if let Some(t) = tunnel.as_deref_mut() {
                    if Some(t.reviewed_coordinator_channel(participant, scope.worker_pin).map_err(|_| Error::Binding)?) != channel {
                        return Err(Error::Binding);
                    }
                }
                let ready = ai_runtime_llamacpp::rpc_supervisor::Ready {
                    fence: participant.fence, reservation: participant.reservation, data: participant.data,
                    runtime_revision: evidence.runtime_revision, protocol_revision: evidence.protocol_revision,
                    process_evidence: evidence.process_evidence, data_ready_evidence: evidence.data_ready_evidence,
                };
                transport.record_remote_ready(participant, ready, now).map_err(Error::Lifecycle)?;
                let after = clock.now().map_err(|e| Error::Lifecycle(inference_transport::Error::Monitor(e)))?;
                registry.verified_deadline(scope.node, session, after).map_err(Error::Pairing)?;
                if !transport.remote_ready_committed(participant, ready.process_evidence, after).map_err(Error::Lifecycle)? {
                    return Err(Error::Binding);
                }
                if let Some(t) = tunnel.as_deref_mut() {
                    t.reviewed_coordinator_channel(participant, scope.worker_pin).map_err(|_| Error::Binding)?;
                }
                Ok(())
            })();
            match commit {
                Ok(()) => Ok(()),
                Err(error) => { failure = Some(error); Err(WireError::Scope) }
            }
        }).await;
        if let Some(error) = failure { return Err(error); }
        result.map_err(Error::Wire)
    }

    /// A receipt may arrive before the Stop acknowledgement or after it.
    /// Both require an exact pending journal intent; neither is a Start.
    pub fn absence_scope(&self, registry: &Registry, intent: Intent, challenge: Hash) -> Result<Scope, Error> {
        if self.store.as_ref().is_some_and(|store| !store.matches(registry.installation(), registry.coordinator_pin())) {
            return Err(Error::Binding);
        }
        let entry = self.entries.iter().find(|e| e.intent == intent && e.pending).ok_or(Error::Binding)?;
        let identity = registry.identity(entry.node).map_err(Error::Pairing)?;
        let Intent::Stop { fence, .. } = intent else { return Err(Error::Binding); };
        if identity.pin != entry.pin || identity.epoch != fence.peer_epoch
            || !matches!(identity.state, State::Active | State::Suspended | State::Revoking)
            || challenge == [0; 32] || !self.challenge_available(challenge, intent, OfferPurpose::Absence)?
        {
            return Err(Error::Binding);
        }
        Ok(Scope { coordinator_pin: registry.coordinator_pin(), worker_pin: entry.pin,
            node: entry.node, epoch: fence.peer_epoch, attempt: attempt(intent)?, challenge })
    }

    async fn receive_absence(
        &mut self, registry: &Registry, intent: Intent, challenge: Hash,
        server: &Server, socket: TcpStream, route: Route, timeout_ms: u64,
    ) -> Result<Absence, Error> {
        let scope = self.absence_scope(registry, intent, challenge)?;
        // Consume before await; never reuse an ambiguous network attempt.
        let timeout_ms = self.consume_operation(scope, OfferPurpose::Absence, timeout_ms)?;
        let evidence = server.receive_inference_absence(socket, route, scope, timeout_ms)
            .await.map_err(Error::Wire)?;
        ai_node_agent::inference_stop::absence_from_evidence(intent, evidence).map_err(Error::Wire)
    }

    /// The caller independently delivers the fresh challenge and holds the
    /// registry stable. Persist the authenticated receipt in F20 before
    /// attempting local reconciliation; an active relay may defer release.
    #[allow(clippy::too_many_arguments)]
    pub async fn receive_live_absence(
        &mut self, registry: &Registry, intent: Intent, challenge: Hash,
        server: &Server, socket: TcpStream, route: Route, timeout_ms: u64,
        clock: &Clock, transport: &mut DaemonTransport,
    ) -> Result<AbsenceProgress, Error> {
        let absence = self.receive_absence(registry, intent, challenge, server, socket, route, timeout_ms).await?;
        let now = clock.now().map_err(|error| Error::Lifecycle(inference_transport::Error::Monitor(error)))?;
        transport.record_absence(absence, now).map_err(Error::Lifecycle)
    }

    /// Same authenticated ingestion during stop-only crash recovery.
    #[allow(clippy::too_many_arguments)]
    pub async fn receive_recovered_absence(
        &mut self, registry: &Registry, intent: Intent, challenge: Hash,
        server: &Server, socket: TcpStream, route: Route, timeout_ms: u64,
        clock: &Clock, recovery: &mut Recovery,
    ) -> Result<(), Error> {
        let absence = self.receive_absence(registry, intent, challenge, server, socket, route, timeout_ms).await?;
        let now = clock.now().map_err(|error| Error::Lifecycle(inference_transport::Error::Monitor(error)))?;
        recovery.absent(absence, now).map_err(Error::Lifecycle)
    }

    /// Execution heartbeat uses its own authenticated challenge and the
    /// journal's next sequence. It is not a pairing heartbeat, nor does
    /// it extend the participant lease. No retries on uncertain response.
    pub async fn receive_live_pulse(&mut self, registry: &Registry, participant: Participant,
        server: &Server, socket: TcpStream, route: Route, timeout_ms: u64,
        clock: &Clock, transport: &mut DaemonTransport,
    ) -> Result<Hash, Error> {
        let now = clock.now().map_err(|e| Error::Lifecycle(inference_transport::Error::Monitor(e)))?;
        let sequence = transport.next_execution_pulse(participant, now).map_err(Error::Lifecycle)?;
        let challenge = mappings::fresh_challenge().map_err(Error::Storage)?;
        let scope = self.ready_scope(registry, participant, challenge, now)?;
        let session = Session { peer: scope.worker_pin, epoch: scope.epoch };
        let until = registry.verified_deadline(scope.node, session, now).map_err(Error::Pairing)?
            .min(participant.expires_at);
        let remaining = until.checked_sub(now).filter(|n| *n > 0).ok_or(Error::Binding)?;
        if timeout_ms == 0 || timeout_ms > 10_000 { return Err(Error::Binding); }
        // Per-pulse replay is fenced by a fresh TLS challenge plus the
        // persisted F20 sequence. Recovery is stop-only; do not exhaust the
        // append-only Stop/Ready/Absence challenge store on periodic pulses.
        let evidence = server.receive_execution_pulse(socket, route, scope, sequence,
            timeout_ms.min(remaining)).await.map_err(Error::Wire)?;
        let now = clock.now().map_err(|e| Error::Lifecycle(inference_transport::Error::Monitor(e)))?;
        registry.verified_deadline(scope.node, session, now).map_err(Error::Pairing)?;
        transport.record_execution_pulse(participant, sequence, now).map_err(Error::Lifecycle)?;
        Ok(evidence)
    }

    /// Accept a locally prebound pair, offer Ready and commit only against
    /// the exact managed tunnel. Listener, offer and operation consume
    /// the same monotonic budget. No incoming command selects an action.
    #[allow(clippy::too_many_arguments)]
    pub async fn accept_live_ready(
        &mut self, registry: &Registry, participant: Participant,
        server: &Server, listener: ai_node_agent::inference_stop::sockets::PairListener,
        ttl_ms: u64, clock: &Clock, transport: &mut DaemonTransport,
        tunnel: Option<&mut ai_runtime_llamacpp::rpc_mtls::Tunnel>,
    ) -> Result<(), Error> {
        use ai_node_agent::inference_stop::sockets::Deadline;
        let budget = Deadline::new(ttl_ms).map_err(Error::Sockets)?;
        let now = clock.now().map_err(|e| Error::Lifecycle(inference_transport::Error::Monitor(e)))?;
        transport.require_starting(participant, now).map_err(Error::Lifecycle)?;
        let sockets: OperationSockets = listener.accept(budget.remaining().map_err(Error::Sockets)?)
            .await.map_err(Error::Sockets)?.into();
        let scope = self.offer_challenge(registry, participant, OfferPurpose::Ready,
            server, sockets.offer, sockets.offer_route, budget.remaining().map_err(Error::Sockets)?,
            clock, transport).await?;
        let result = match budget.remaining() {
            Ok(remaining) => self.commit_live_ready(registry, participant, scope.challenge,
                server, sockets.operation, sockets.operation_route, remaining, clock, transport, tunnel).await,
            Err(error) => Err(Error::Sockets(error)),
        };
        self.offered.remove(&scope.challenge);
        result
    }

    /// Accept and dispatch a Stop pair only for an already stopping run.
    pub async fn accept_live_stop(
        &mut self, registry: &Registry, participant: Participant,
        server: &Server, listener: ai_node_agent::inference_stop::sockets::PairListener,
        ttl_ms: u64, clock: &Clock, transport: &mut DaemonTransport,
    ) -> Result<(), Error> {
        use ai_node_agent::inference_stop::sockets::Deadline;
        let budget = Deadline::new(ttl_ms).map_err(Error::Sockets)?;
        let now = clock.now().map_err(|e| Error::Lifecycle(inference_transport::Error::Monitor(e)))?;
        transport.require_stopping(participant, now).map_err(Error::Lifecycle)?;
        let sockets = listener.accept(budget.remaining().map_err(Error::Sockets)?)
            .await.map_err(Error::Sockets)?;
        self.deliver_live_stop(registry, participant, server, sockets.into(),
            budget.remaining().map_err(Error::Sockets)?, clock, transport).await
    }

    /// Accept an absence pair; release remains gated on durable F20
    /// receipt and local data-plane teardown, not the TCP connection.
    pub async fn accept_live_absence(
        &mut self, registry: &Registry, participant: Participant,
        server: &Server, listener: ai_node_agent::inference_stop::sockets::PairListener,
        ttl_ms: u64, clock: &Clock, transport: &mut DaemonTransport,
    ) -> Result<AbsenceProgress, Error> {
        use ai_node_agent::inference_stop::sockets::Deadline;
        let budget = Deadline::new(ttl_ms).map_err(Error::Sockets)?;
        let now = clock.now().map_err(|e| Error::Lifecycle(inference_transport::Error::Monitor(e)))?;
        transport.require_stopping(participant, now).map_err(Error::Lifecycle)?;
        let sockets = listener.accept(budget.remaining().map_err(Error::Sockets)?)
            .await.map_err(Error::Sockets)?;
        self.collect_live_absence(registry, participant, server, sockets.into(),
            budget.remaining().map_err(Error::Sockets)?, clock, transport).await
    }

    /// Deliver the offer and its exact Stop on separate reviewed sockets.
    /// No retry, and no inferred absence on ACK. The original offer TTL
    /// remains the upper bound for both exchanges.
    #[allow(clippy::too_many_arguments)]
    pub async fn deliver_live_stop(
        &mut self, registry: &Registry, participant: Participant,
        server: &Server, sockets: OperationSockets, ttl_ms: u64,
        clock: &Clock, transport: &mut DaemonTransport,
    ) -> Result<(), Error> {
        let scope = self.offer_challenge(registry, participant, OfferPurpose::Stop,
            server, sockets.offer, sockets.offer_route, ttl_ms, clock, transport).await?;
        let now = clock.now().map_err(|e| Error::Lifecycle(inference_transport::Error::Monitor(e)))?;
        if let Err(error) = transport.require_stopping(participant, now) {
            self.offered.remove(&scope.challenge);
            return Err(Error::Lifecycle(error));
        }
        let result = self.send(registry, stop_intent(participant), scope.challenge,
            server, sockets.operation, sockets.operation_route, ttl_ms).await;
        // A failed check/send must never leave an unused permit active.
        self.offered.remove(&scope.challenge);
        result
    }

    /// Collect the worker's immutable absence after independently
    /// observed local cleanup. The ACK of a previous Stop is optional;
    /// neither it nor the offer can release resources.
    #[allow(clippy::too_many_arguments)]
    pub async fn collect_live_absence(
        &mut self, registry: &Registry, participant: Participant,
        server: &Server, sockets: OperationSockets, ttl_ms: u64,
        clock: &Clock, transport: &mut DaemonTransport,
    ) -> Result<AbsenceProgress, Error> {
        let scope = self.offer_challenge(registry, participant, OfferPurpose::Absence,
            server, sockets.offer, sockets.offer_route, ttl_ms, clock, transport).await?;
        let now = clock.now().map_err(|e| Error::Lifecycle(inference_transport::Error::Monitor(e)))?;
        if let Err(error) = transport.require_stopping(participant, now) {
            self.offered.remove(&scope.challenge);
            return Err(Error::Lifecycle(error));
        }
        let result = self.receive_live_absence(registry, stop_intent(participant), scope.challenge,
            server, sockets.operation, sockets.operation_route, ttl_ms, clock, transport).await;
        self.offered.remove(&scope.challenge);
        result
    }

    /// Explicit attempt; failure keeps the stop pending, with no auto retry.
    /// Hold the shared registry stable throughout the bounded send.
    pub async fn send(
        &mut self, registry: &Registry, intent: Intent, challenge: Hash,
        server: &Server, socket: TcpStream, route: Route, timeout_ms: u64,
    ) -> Result<(), Error> {
        let scope = self.scope(registry, intent, challenge)?;
        let timeout_ms = self.consume_operation(scope, OfferPurpose::Stop, timeout_ms)?;
        server.send_inference_stop(socket, route, scope, timeout_ms).await.map_err(Error::Wire)?;
        let entry = self.entries.iter_mut().find(|e| e.intent == intent).ok_or(Error::Binding)?;
        entry.acknowledged = true;
        Ok(())
    }
}

impl StopAdapter for RemoteStops {
    fn dispatch_stop(&mut self, intent: Intent) -> Result<(), DispatchUnconfirmed> {
        let entry = self.entries.iter_mut().find(|e| e.intent == intent).ok_or(DispatchUnconfirmed)?;
        entry.pending = true;
        if entry.acknowledged { Ok(()) } else { Err(DispatchUnconfirmed) }
    }
}

/// Route stops through the existing daemon journal dispatcher. A malformed
/// remote stop never falls back to local execution, and Start is forbidden.
pub struct CombinedStops<'a, L> {
    pub local: &'a mut L,
    pub remote: &'a mut RemoteStops,
}

impl<L: StopAdapter> StopAdapter for CombinedStops<'_, L> {
    fn dispatch_stop(&mut self, intent: Intent) -> Result<(), DispatchUnconfirmed> {
        if !matches!(intent, Intent::Stop { .. }) {
            return Err(DispatchUnconfirmed);
        }
        if self.remote.owns_fence(intent) {
            self.remote.dispatch_stop(intent)
        } else {
            self.local.dispatch_stop(intent)
        }
    }
}

/// Worker-side entry through the one-shot expectation book; callers use
/// the locally registered challenge, not a scope decoded from the socket.
pub async fn receive_reviewed(
    book: &mut ai_node_agent::inference_stop::StopBook,
    challenge: Hash,
    now: u64,
    client: &Client,
    socket: TcpStream,
    route: Route,
    adapter: &mut impl StopAdapter,
) -> Result<(), ai_node_agent::inference_stop::Error> {
    book.receive(challenge, now, client, socket, route, |intent| {
        adapter.dispatch_stop(intent).map_err(|_| WireError::Scope)
    }).await
}

/// Legacy trusted laboratory worker-side adapter. Prefer receive_reviewed.
/// Worker-side adapter. The expected participant and both identity pins are
/// supplied by the local trusted host, not decoded from the network.
/// The existing stop adapter performs the actual local cancellation signal.
pub async fn receive(
    client: &Client, socket: TcpStream, route: Route, expected: Scope,
    participant: Participant, timeout_ms: u64, adapter: &mut impl StopAdapter,
) -> Result<(), Error> {
    let intent = stop_intent(participant);
    if expected.epoch != participant.fence.peer_epoch || expected.attempt != attempt(intent)? {
        return Err(Error::Binding);
    }
    client.receive_inference_stop(socket, route, expected, timeout_ms, || {
        adapter.dispatch_stop(intent).map_err(|_| WireError::Scope)
    }).await.map_err(Error::Wire)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ai_runtime_llamacpp::rpc_supervisor::{DataGrant, Fence, Role, RunId};

    fn participant() -> Participant {
        Participant {
            fence: Fence { run: RunId { incarnation: 1, job: 2 }, node: 3, peer_epoch: 4, generation: 5 },
            reservation: [1; 32],
            expires_at: 100,
            data: Some(DataGrant { link: 6, route_evidence: [2; 32], grant: [3; 32], isolation_review: [4; 32] }),
        }
    }

    #[test]
    fn offered_permit_is_exact_single_use_and_expiring() {
        let p = participant();
        let intent = stop_intent(p);
        let mut remote = RemoteStops::new(1).unwrap_or_else(|_| panic!("fixture"));
        let target = OfferTarget { coordinator_pin: [1;32], worker_pin: [2;32], node: [3;32],
            epoch: p.fence.peer_epoch, attempt: attempt(intent).unwrap_or_else(|_| panic!("fixture")),
            purpose: OfferPurpose::Stop };
        let offer = Offer { target, challenge: [7;32], ttl_ms: 1000 };
        assert!(remote.consume_challenge(offer.challenge).is_ok());
        remote.offered.insert(offer.challenge, (offer, Instant::now() + Duration::from_secs(1)));
        assert_eq!(remote.challenge_available(offer.challenge, intent, OfferPurpose::Ready).ok(), Some(false));
        assert_eq!(remote.challenge_available(offer.challenge, intent, OfferPurpose::Stop).ok(), Some(true));
        assert!(remote.consume_operation(offer.scope(), OfferPurpose::Stop, 1000).is_ok());
        assert!(remote.consume_operation(offer.scope(), OfferPurpose::Stop, 1000).is_err());
        let expired = Offer { challenge: [8;32], ..offer };
        assert!(remote.consume_challenge(expired.challenge).is_ok());
        remote.offered.insert(expired.challenge, (expired, Instant::now()));
        assert!(remote.consume_operation(expired.scope(), OfferPurpose::Stop, 1000).is_err());
    }

    #[test]
    fn exact_attempt_includes_grant_and_reservation() {
        let p = participant();
        let digest = attempt(stop_intent(p)).ok();
        assert!(digest.is_some());
        assert_ne!(digest, attempt(stop_intent(Participant { reservation: [9; 32], ..p })).ok());
        assert_ne!(digest, attempt(stop_intent(Participant { data: None, ..p })).ok());
        assert_ne!(digest, attempt(stop_intent(Participant { fence: Fence { generation: 6, ..p.fence }, ..p })).ok());
        assert!(attempt(Intent::Start { participant: p, role: Role::Worker }).is_err());
    }

    #[test]
    fn remote_pending_is_not_ack_and_mismatch_never_falls_back() {
        struct NoLocal;
        impl StopAdapter for NoLocal {
            fn dispatch_stop(&mut self, _: Intent) -> Result<(), DispatchUnconfirmed> {
                panic!("unexpected local dispatch")
            }
        }
        let p = participant();
        let intent = stop_intent(p);
        let mut remote = RemoteStops::new(1).unwrap_or_else(|_| panic!("fixture"));
        remote.entries.push(Entry { intent, node: [5; 32], pin: [6; 32], pending: false, acknowledged: false });
        let mut local = NoLocal;
        let mut combined = CombinedStops { local: &mut local, remote: &mut remote };
        assert!(combined.dispatch_stop(Intent::Start { participant: p, role: Role::Worker }).is_err());
        assert!(combined.dispatch_stop(stop_intent(Participant { reservation: [9; 32], ..p })).is_err());
        assert!(combined.remote.pending().next().is_none());
        assert!(combined.dispatch_stop(intent).is_err());
        assert_eq!(combined.remote.pending().collect::<Vec<_>>(), vec![intent]);
        combined.remote.entries[0].acknowledged = true;
        assert!(combined.dispatch_stop(intent).is_ok());
        assert!(combined.remote.pending().next().is_none());
    }
}
