//! Explicit remote stop delivery over a separate mTLS ALPN. No discovery,
//! automatic connection, launch, remote absence proof or resource release.
use crate::inference_transport::StopAdapter;
use ai_ipc::credential_result::{inference_stop::Scope, Client, Error as WireError, Hash, Route, Server};
use ai_node_agent::credential_pairing::{self, Registry, State};
use ai_runtime_llamacpp::{
    rpc_journal::DispatchUnconfirmed,
    rpc_supervisor::{Intent, Participant},
};
use sha2::{Digest, Sha256};
use tokio::net::TcpStream;

const MAX_STOPS: usize = 384;

#[derive(Debug)]
pub enum Error {
    Binding,
    Capacity,
    Pairing(credential_pairing::Error),
    Wire(WireError),
}

fn stop_intent(participant: Participant) -> Intent {
    Intent::Stop { fence: participant.fence, reservation: participant.reservation, data: participant.data }
}

fn attempt(intent: Intent) -> Result<Hash, Error> {
    let Intent::Stop { fence, reservation, data } = intent else {
        return Err(Error::Binding);
    };
    let numbers = [fence.run.incarnation, fence.run.job, fence.node, fence.peer_epoch, fence.generation];
    if numbers.contains(&0) || reservation == [0; 32] {
        return Err(Error::Binding);
    }
    let mut hash = Sha256::new();
    hash.update(b"rustollama.f20.stop.intent.v1");
    for n in numbers { hash.update(n.to_be_bytes()); }
    hash.update(reservation);
    if let Some(data) = data {
        if data.link == 0 || [data.route_evidence, data.grant, data.isolation_review].contains(&[0; 32]) {
            return Err(Error::Binding);
        }
        hash.update([1]);
        hash.update(data.link.to_be_bytes());
        hash.update(data.route_evidence);
        hash.update(data.grant);
        hash.update(data.isolation_review);
    } else {
        hash.update([0]);
    }
    Ok(hash.finalize().into())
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
}

impl RemoteStops {
    pub fn new(max: usize) -> Result<Self, Error> {
        if max == 0 || max > MAX_STOPS { return Err(Error::Capacity); }
        Ok(Self { entries: Vec::new(), max })
    }

    pub fn register(&mut self, registry: &Registry, node: Hash, participant: Participant) -> Result<(), Error> {
        let identity = registry.identity(node).map_err(Error::Pairing)?;
        let intent = stop_intent(participant);
        attempt(intent)?;
        if identity.state != State::Active || identity.epoch != participant.fence.peer_epoch {
            return Err(Error::Binding);
        }
        if self.entries.iter().any(|e| {
            matches!(e.intent, Intent::Stop { fence, data, .. }
                if fence == participant.fence || (data.is_some() && data == participant.data))
        }) {
            return Err(Error::Binding);
        }
        if self.entries.len() >= self.max { return Err(Error::Capacity); }
        self.entries.push(Entry { intent, node, pin: identity.pin, pending: false, acknowledged: false });
        Ok(())
    }

    pub fn pending(&self) -> impl Iterator<Item = Intent> + '_ {
        self.entries.iter().filter(|e| e.pending && !e.acknowledged).map(|e| e.intent)
    }

    /// An independent control channel supplies this fresh reviewed challenge
    /// to the worker before a socket is accepted. No arbitrary peer input.
    pub fn scope(&self, registry: &Registry, intent: Intent, challenge: Hash) -> Result<Scope, Error> {
        let entry = self.entries.iter().find(|e| e.intent == intent && e.pending && !e.acknowledged)
            .ok_or(Error::Binding)?;
        let identity = registry.identity(entry.node).map_err(Error::Pairing)?;
        let Intent::Stop { fence, .. } = intent else { return Err(Error::Binding); };
        // Cleanup is intentionally allowed after heartbeat expiry or suspension,
        // but never on a different epoch or a fully revoked identity.
        if identity.pin != entry.pin || identity.epoch != fence.peer_epoch
            || !matches!(identity.state, State::Active | State::Suspended | State::Revoking)
            || challenge == [0; 32]
        {
            return Err(Error::Binding);
        }
        Ok(Scope {
            coordinator_pin: registry.coordinator_pin(), worker_pin: entry.pin,
            node: entry.node, epoch: fence.peer_epoch, attempt: attempt(intent)?, challenge,
        })
    }

    /// Explicit attempt; failure keeps the stop pending, with no auto retry.
    /// Hold the shared registry stable throughout the bounded send.
    pub async fn send(
        &mut self, registry: &Registry, intent: Intent, challenge: Hash,
        server: &Server, socket: TcpStream, route: Route, timeout_ms: u64,
    ) -> Result<(), Error> {
        let scope = self.scope(registry, intent, challenge)?;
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
