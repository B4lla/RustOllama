//! Worker-local, one-shot reviewed stop acceptance. No arbitrary commands,
//! process lookup, auto retry, or assertion of physical absence.
use ai_ipc::credential_result::{inference_stop::{Evidence, Scope}, Client, Error as WireError, Hash, Route};
use ai_runtime_llamacpp::rpc_supervisor::{Absence, Intent, Participant};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use tokio::net::TcpStream;

#[cfg(all(target_os = "linux", feature = "credential-pairing"))]
pub mod mappings;
#[cfg(all(target_os = "linux", feature = "credential-receipt-journal"))]
pub mod absence_store;
#[cfg(all(target_os = "linux", feature = "credential-receipt-journal"))]
pub mod worker;
#[cfg(all(target_os = "linux", feature = "credential-receipt-journal"))]
pub mod linux_launch;
#[cfg(all(target_os = "linux", feature = "credential-receipt-journal"))]
pub mod readiness;
#[cfg(target_os = "linux")]
pub mod sockets;
#[cfg(all(target_os = "linux", feature = "credential-receipt-journal"))]
pub mod rpc_probe;
#[cfg(target_os = "linux")]
pub mod cleanup;

const MAX_EXPECTATIONS: usize = 384;
const MAX_TTL_MS: u64 = 10_000;

pub fn stop_intent(participant: Participant) -> Intent {
    Intent::Stop { fence: participant.fence, reservation: participant.reservation, data: participant.data }
}

pub fn attempt(intent: Intent) -> Result<Hash, WireError> {
    let Intent::Stop { fence, reservation, data } = intent else {
        return Err(WireError::Scope);
    };
    let numbers = [fence.run.incarnation, fence.run.job, fence.node, fence.peer_epoch, fence.generation];
    if numbers.contains(&0) || reservation == [0; 32] {
        return Err(WireError::Scope);
    }
    let mut hash = Sha256::new();
    hash.update(b"rustollama.f20.stop.intent.v1");
    for n in numbers { hash.update(n.to_be_bytes()); }
    hash.update(reservation);
    if let Some(data) = data {
        if data.link == 0 || [data.route_evidence, data.grant, data.isolation_review].contains(&[0; 32]) {
            return Err(WireError::Scope);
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


/// Build the typed receipt from the worker's exact owned participant and
/// independently verified observations; no evidence is synthesized here.
pub fn absence_from_evidence(intent: Intent, evidence: Evidence) -> Result<Absence, WireError> {
    attempt(intent)?;
    let Intent::Stop { fence, reservation, data } = intent else {
        return Err(WireError::Scope);
    };
    if evidence.process_absence == [0; 32] || evidence.reservation_release == [0; 32]
        || evidence.data_closed == Some([0; 32])
        || evidence.data_closed.is_some() != data.is_some()
    {
        return Err(WireError::Scope);
    }
    Ok(Absence { fence, reservation, data, process_absence: evidence.process_absence,
        data_closed: evidence.data_closed, reservation_release: evidence.reservation_release })
}

/// A worker host supplies positive evidence from its execution owner,
/// not from an ack or an unverified peer. No automatic retry.
pub async fn publish_absence(
    client: &Client, socket: TcpStream, route: Route, scope: Scope,
    participant: Participant, absence: Absence, timeout_ms: u64,
) -> Result<(), WireError> {
    let intent = stop_intent(participant);
    let evidence = Evidence { process_absence: absence.process_absence,
        data_closed: absence.data_closed, reservation_release: absence.reservation_release };
    if scope.epoch != participant.fence.peer_epoch || scope.attempt != attempt(intent)?
        || absence_from_evidence(intent, evidence)? != absence
    {
        return Err(WireError::Scope);
    }
    client.send_inference_absence(socket, route, scope, evidence, timeout_ms).await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Expected,
    Uncertain,
    Acknowledged,
    Expired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Binding,
    Clock,
    Expired,
    Capacity,
    Duplicate,
    Consumed,
    Wire(WireError),
}

struct Entry {
    scope: Scope,
    participant: Participant,
    expires_at: u64,
    state: State,
}

/// Owned by the worker's authenticated control epoch. The caller must fence
/// old epochs before replacing this in-memory book after a restart.
pub struct StopBook {
    node: Hash,
    coordinator_pin: Hash,
    worker_pin: Hash,
    epoch: u64,
    now: u64,
    max: usize,
    entries: BTreeMap<Hash, Entry>,
}

impl StopBook {
    pub fn new(node: Hash, coordinator_pin: Hash, worker_pin: Hash,
        epoch: u64, now: u64, max: usize) -> Result<Self, Error> {
        if [node, coordinator_pin, worker_pin].contains(&[0; 32])
            || coordinator_pin == worker_pin || epoch == 0
        {
            return Err(Error::Binding);
        }
        if max == 0 || max > MAX_EXPECTATIONS { return Err(Error::Capacity); }
        Ok(Self { node, coordinator_pin, worker_pin, epoch, now, max, entries: BTreeMap::new() })
    }

    fn advance(&mut self, now: u64) -> Result<(), Error> {
        if now < self.now { return Err(Error::Clock); }
        self.now = now;
        for entry in self.entries.values_mut() {
            if entry.state == State::Expected && now >= entry.expires_at {
                entry.state = State::Expired;
            }
        }
        Ok(())
    }

    /// The participant is taken from the worker's owned execution registry,
    /// not from the socket. Cleanup may outlive the execution's original TTL.
    pub fn expect(&mut self, scope: Scope, participant: Participant, expires_at: u64,
        now: u64) -> Result<(), Error> {
        self.advance(now)?;
        if scope.node != self.node || scope.coordinator_pin != self.coordinator_pin
            || scope.worker_pin != self.worker_pin || scope.epoch != self.epoch
            || participant.fence.peer_epoch != self.epoch || scope.challenge == [0; 32]
            || attempt(stop_intent(participant)).map_err(Error::Wire)? != scope.attempt
        {
            return Err(Error::Binding);
        }
        expires_at.checked_sub(now).filter(|n| *n > 0 && *n <= MAX_TTL_MS)
            .ok_or(Error::Expired)?;
        if self.entries.contains_key(&scope.challenge) { return Err(Error::Duplicate); }
        if self.entries.len() >= self.max { return Err(Error::Capacity); }
        self.entries.insert(scope.challenge, Entry { scope, participant, expires_at, state: State::Expected });
        Ok(())
    }

    fn consume(&mut self, challenge: Hash, now: u64) -> Result<(Scope, Participant, u64), Error> {
        self.advance(now)?;
        let entry = self.entries.get_mut(&challenge).ok_or(Error::Binding)?;
        match entry.state {
            State::Expected => {}
            State::Expired => return Err(Error::Expired),
            _ => return Err(Error::Consumed),
        }
        // Consume before any network await. A dropped future is uncertain.
        entry.state = State::Uncertain;
        Ok((entry.scope, entry.participant, entry.expires_at - now))
    }

    pub fn state(&self, challenge: Hash) -> Option<State> {
        self.entries.get(&challenge).map(|entry| entry.state)
    }

    /// Only the exact previously registered intent reaches the worker-owned
    /// stop callback, after mTLS and clean frame validation. The callback
    /// must signal its owned execution synchronously and never infer absence.
    pub async fn receive(&mut self, challenge: Hash, now: u64, client: &Client,
        socket: TcpStream, route: Route, stop: impl FnOnce(Intent) -> Result<(), WireError>,
    ) -> Result<(), Error> {
        let (scope, participant, remaining) = self.consume(challenge, now)?;
        client.receive_inference_stop(socket, route, scope, remaining, || {
            stop(stop_intent(participant))
        }).await.map_err(Error::Wire)?;
        let entry = self.entries.get_mut(&challenge).ok_or(Error::Binding)?;
        entry.state = State::Acknowledged;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ai_runtime_llamacpp::rpc_supervisor::{DataGrant, Fence, RunId};

    fn fixture() -> (StopBook, Scope, Participant) {
        let p = Participant {
            fence: Fence { run: RunId { incarnation: 1, job: 2 }, node: 3, peer_epoch: 4, generation: 5 },
            reservation: [1; 32], expires_at: 20,
            data: Some(DataGrant { link: 6, route_evidence: [2; 32], grant: [3; 32], isolation_review: [4; 32] }),
        };
        let scope = Scope { coordinator_pin: [6; 32], worker_pin: [7; 32], node: [8; 32],
            epoch: 4, attempt: attempt(stop_intent(p)).unwrap_or_else(|_| panic!("fixture")),
            challenge: [9; 32] };
        let book = StopBook::new(scope.node, scope.coordinator_pin, scope.worker_pin, scope.epoch, 10, 2)
            .unwrap_or_else(|_| panic!("fixture"));
        (book, scope, p)
    }

    #[test]
    fn exact_binding_and_one_shot_challenge() {
        let (mut book, scope, p) = fixture();
        assert_eq!(book.expect(scope, Participant { reservation: [10; 32], ..p }, 40, 30), Err(Error::Binding));
        assert_eq!(book.expect(scope, p, 40, 30), Ok(()));
        assert_eq!(book.expect(scope, p, 40, 30), Err(Error::Duplicate));
        assert_eq!(book.consume(scope.challenge, 31), Ok((scope, p, 9)));
        assert_eq!(book.state(scope.challenge), Some(State::Uncertain));
        assert_eq!(book.consume(scope.challenge, 32), Err(Error::Consumed));
    }

    #[test]
    fn expired_and_cross_epoch_expectations_are_denied() {
        let (mut book, scope, p) = fixture();
        assert_eq!(book.expect(Scope { epoch: 5, ..scope }, p, 30, 10), Err(Error::Binding));
        assert_eq!(book.expect(scope, p, 30, 10), Ok(()));
        assert_eq!(book.consume(scope.challenge, 30), Err(Error::Expired));
        assert_eq!(book.consume(scope.challenge, 29), Err(Error::Clock));
    }
}
