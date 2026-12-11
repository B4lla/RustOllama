//! Worker-local one-shot acceptance fence for typed credential results.
//! Independent authenticated control must register the expected binding.
//! No worker grant redemption, credential bytes, automatic retry or
//! clearing of tombstones. Restart requires host reconciliation.
use ai_ipc::credential_result::{Binding, Client, Error as WireError, Hash, ResultMetadata, Route};
use std::collections::BTreeMap;
use tokio::net::TcpStream;
#[cfg(all(target_os = "linux", feature = "credential-receipt-journal"))]
pub mod durable;

const MAX_RECEIPTS: usize = 4096;
const MAX_TTL_MS: u64 = 60_000;
const MAX_NETWORK_MS: u64 = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error { Scope, Clock, Expired, Duplicate, Capacity, Unknown, Consumed, Wire(WireError) }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Expected,
    /// Attempt started, failed, or its future was dropped. Do not retry.
    Uncertain,
    Received(ResultMetadata),
    Cancelled,
}
struct Entry { binding: Binding, expires_ms: u64, state: State }

/// One book per authenticated worker session. It does not persist across
/// restart; the host must fence the prior epoch durably before replacement.
pub struct ReceiptBook {
    worker_pin: Hash,
    coordinator_pin: Hash,
    epoch: u64,
    now_ms: u64,
    max: usize,
    entries: BTreeMap<Hash, Entry>,
}
impl ReceiptBook {
    pub fn new(worker_pin: Hash, coordinator_pin: Hash, epoch: u64,
        max: usize, now_ms: u64) -> Result<Self, Error> {
        if worker_pin == [0; 32] || coordinator_pin == [0; 32]
            || worker_pin == coordinator_pin || epoch == 0 { return Err(Error::Scope); }
        if max == 0 || max > MAX_RECEIPTS { return Err(Error::Capacity); }
        Ok(Self { worker_pin, coordinator_pin, epoch, now_ms, max, entries: BTreeMap::new() })
    }

    fn advance(&mut self, now: u64) -> Result<(), Error> {
        if now < self.now_ms { return Err(Error::Clock); }
        self.now_ms = now;
        for entry in self.entries.values_mut() {
            if entry.state == State::Expected && now >= entry.expires_ms {
                entry.state = State::Cancelled;
            }
        }
        Ok(())
    }

    /// Trusted control only. Registration is not a request from a result
    /// socket. The epoch and both pins must already be authenticated.
    pub fn expect(&mut self, epoch: u64, binding: Binding, expires_ms: u64,
        now_ms: u64) -> Result<(), Error> {
        self.advance(now_ms)?;
        if epoch != self.epoch || binding.worker_pin != self.worker_pin
            || binding.coordinator_pin != self.coordinator_pin
            || binding.correlation == [0; 32] { return Err(Error::Scope); }
        let ttl = expires_ms.checked_sub(now_ms).filter(|n| *n > 0 && *n <= MAX_TTL_MS)
            .ok_or(Error::Expired)?;
        if self.entries.contains_key(&binding.correlation) { return Err(Error::Duplicate); }
        if self.entries.len() >= self.max { return Err(Error::Capacity); }
        self.entries.insert(binding.correlation, Entry {
            binding, expires_ms: now_ms + ttl, state: State::Expected,
        });
        Ok(())
    }

    fn consume(&mut self, epoch: u64, correlation: Hash, now_ms: u64)
        -> Result<(Binding, u64), Error> {
        self.advance(now_ms)?;
        if epoch != self.epoch { return Err(Error::Scope); }
        let entry = self.entries.get_mut(&correlation).ok_or(Error::Unknown)?;
        if entry.state != State::Expected { return Err(Error::Consumed); }
        let remaining = entry.expires_ms.checked_sub(now_ms).filter(|n| *n > 0)
            .ok_or(Error::Expired)?;
        // Fence the attempt before any socket/handshake effect. Dropping
        // the receiving future after this point leaves Uncertain.
        entry.state = State::Uncertain;
        Ok((entry.binding, remaining.min(MAX_NETWORK_MS)))
    }

    /// Receive the one finite projection using the already-reviewed socket.
    /// No caller-supplied result. Failure, timeout and cancellation retain
    /// the tombstone; only successful authenticated framing changes state.
    pub async fn receive(&mut self, epoch: u64, correlation: Hash,
        now_ms: u64, client: &Client, socket: TcpStream, route: Route)
        -> Result<ResultMetadata, Error> {
        let (binding, timeout_ms) = self.consume(epoch, correlation, now_ms)?;
        let result = client.receive(socket, route, binding, timeout_ms)
            .await.map_err(Error::Wire)?;
        let entry = self.entries.get_mut(&correlation).ok_or(Error::Unknown)?;
        if entry.state != State::Uncertain || result.action != binding.action {
            return Err(Error::Scope);
        }
        entry.state = State::Received(result);
        Ok(result)
    }

    /// Revoke all pending expectations for the exact current session.
    /// Completed and uncertain receipts remain historical metadata.
    pub fn suspend(&mut self, epoch: u64, now_ms: u64) -> Result<(), Error> {
        self.advance(now_ms)?;
        if epoch != self.epoch { return Err(Error::Scope); }
        for entry in self.entries.values_mut() {
            if entry.state == State::Expected { entry.state = State::Cancelled; }
        }
        // Never allow new expectations for a suspended book.
        self.max = 0;
        Ok(())
    }

    pub fn state(&self, correlation: Hash) -> Option<State> {
        self.entries.get(&correlation).map(|entry| entry.state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ai_ipc::credential_result::Action;
    fn binding(correlation: u8) -> Binding {
        Binding { worker_pin: [1; 32], coordinator_pin: [2; 32],
            correlation: [correlation; 32], action: Action::GitFetch }
    }
    #[test]
    fn exact_session_and_single_attempt() {
        let Ok(mut book) = ReceiptBook::new([1; 32], [2; 32], 7, 2, 1) else {
            panic!("fixture book");
        };
        let expected = binding(3);
        assert_eq!(book.expect(8, expected, 100, 2), Err(Error::Scope));
        assert_eq!(book.expect(7, expected, 100, 2), Ok(()));
        assert_eq!(book.expect(7, expected, 100, 2), Err(Error::Duplicate));
        assert_eq!(book.consume(7, expected.correlation, 3), Ok((expected, 97)));
        assert_eq!(book.state(expected.correlation), Some(State::Uncertain));
        assert_eq!(book.consume(7, expected.correlation, 4), Err(Error::Consumed));
        assert_eq!(book.expect(7, expected, 200, 4), Err(Error::Duplicate));
    }
    #[test]
    fn expiry_clock_capacity_and_suspend_do_not_clear_tombstones() {
        let Ok(mut book) = ReceiptBook::new([1; 32], [2; 32], 7, 2, 1) else {
            panic!("fixture book");
        };
        assert_eq!(book.expect(7, binding(3), 10, 2), Ok(()));
        assert_eq!(book.consume(7, [3; 32], 10), Err(Error::Consumed));
        assert_eq!(book.state([3; 32]), Some(State::Cancelled));
        assert_eq!(book.expect(7, binding(4), 20, 9), Err(Error::Clock));
        assert_eq!(book.expect(7, binding(4), 20, 11), Ok(()));
        assert_eq!(book.expect(7, binding(5), 20, 11), Err(Error::Capacity));
        assert_eq!(book.suspend(7, 12), Ok(()));
        assert_eq!(book.state([4; 32]), Some(State::Cancelled));
        assert_eq!(book.expect(7, binding(6), 20, 12), Err(Error::Capacity));
    }
}
