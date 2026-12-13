//! Host-owned local session admission and revocation for one reviewed NIC.
//! No durable authority, physical bandwidth reservation, or remote cleanup.
use crate::{
    distributed::Digest,
    rpc_relay::{Limits, RateLimits},
    rpc_route_policy::Candidate,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};
use tokio::sync::oneshot;

const MAX_SESSIONS: usize = 4096;
const MAX_REVOKED: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Closed,
    Revoked,
    Capacity,
    Duplicate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "rpc-journal", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "rpc-journal", serde(deny_unknown_fields))]
pub struct InterfaceBudget {
    pub interface: u64,
    pub max_sessions: usize,
    /// Local outbound and inbound payload bytes per second.
    pub outbound_bytes_per_sec: u64,
    pub inbound_bytes_per_sec: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Usage {
    pub sessions: usize,
    pub revoked_pending_drop: usize,
    pub outbound_bytes_per_sec: u64,
    pub inbound_bytes_per_sec: u64,
}

type RouteKey = (u64, Digest);

struct Entry {
    route: RouteKey,
    peer: Digest,
    rate: RateLimits,
    revoke: Option<oneshot::Sender<()>>,
}

#[derive(Default)]
struct State {
    closed: bool,
    active: BTreeMap<Digest, Entry>,
    revoked_routes: BTreeSet<RouteKey>,
    revoked_peers: BTreeSet<Digest>,
}

impl State {
    fn usage(&self) -> Usage {
        let mut usage = Usage::default();
        for entry in self.active.values() {
            usage.sessions += 1;
            usage.revoked_pending_drop += usize::from(entry.revoke.is_none());
            usage.outbound_bytes_per_sec += entry.rate.local_to_tunnel_bps;
            usage.inbound_bytes_per_sec += entry.rate.tunnel_to_local_bps;
        }
        usage
    }

    fn close(&mut self) {
        self.closed = true;
        for entry in self.active.values_mut() {
            revoke(entry);
        }
    }
}

fn revoke(entry: &mut Entry) -> bool {
    if let Some(sender) = entry.revoke.take() {
        let _ = sender.send(());
        true
    } else {
        false
    }
}

/// Keep exactly one registry per physical interface in the trusted host.
/// Not Clone: dropping the owner revokes every outstanding local session.
pub struct Registry {
    budget: InterfaceBudget,
    state: Arc<Mutex<State>>,
}

pub(crate) struct SessionLease {
    state: Arc<Mutex<State>>,
    grant: Digest,
}

impl Drop for SessionLease {
    fn drop(&mut self) {
        if let Ok(mut state) = self.state.lock() {
            state.active.remove(&self.grant);
        }
    }
}

impl Drop for Registry {
    fn drop(&mut self) {
        // Even a poisoned lock must signal the active receivers on owner drop.
        match self.state.lock() {
            Ok(mut state) => state.close(),
            Err(poisoned) => poisoned.into_inner().close(),
        }
    }
}

impl Registry {
    pub fn new(budget: InterfaceBudget) -> Result<Self, Error> {
        if budget.interface == 0
            || budget.max_sessions == 0
            || budget.max_sessions > MAX_SESSIONS
            || budget.outbound_bytes_per_sec == 0
            || budget.inbound_bytes_per_sec == 0
        {
            return Err(Error::Invalid);
        }
        Ok(Self {
            budget,
            state: Arc::new(Mutex::new(State::default())),
        })
    }

    #[cfg(feature = "rpc-journal")]
    pub(crate) fn is_active(&self, grant: Digest) -> Result<bool, Error> {
        Ok(self
            .state
            .lock()
            .map_err(|_| Error::Closed)?
            .active
            .contains_key(&grant))
    }

    pub fn usage(&self) -> Result<Usage, Error> {
        Ok(self.state.lock().map_err(|_| Error::Closed)?.usage())
    }

    pub fn close(&self) -> Result<(), Error> {
        self.state.lock().map_err(|_| Error::Closed)?.close();
        Ok(())
    }

    pub(crate) fn reserve(
        &self,
        candidate: Candidate,
        grant: Digest,
        limits: Limits,
        rate: RateLimits,
    ) -> Result<(SessionLease, oneshot::Receiver<()>), Error> {
        if candidate.interface != self.budget.interface
            || candidate.id == 0
            || candidate.review == [0; 32]
            || candidate.peer == [0; 32]
            || grant == [0; 32]
            || rate.validate(limits).is_err()
        {
            return Err(Error::Invalid);
        }
        let mut state = self.state.lock().map_err(|_| Error::Closed)?;
        if state.closed {
            return Err(Error::Closed);
        }
        let route = (candidate.id, candidate.review);
        if candidate.revoked
            || !candidate.link_up
            || state.revoked_routes.contains(&route)
            || state.revoked_peers.contains(&candidate.peer)
        {
            return Err(Error::Revoked);
        }
        if state.active.contains_key(&grant) {
            return Err(Error::Duplicate);
        }
        let usage = state.usage();
        if usage.sessions >= self.budget.max_sessions
            || rate.local_to_tunnel_bps
                > self.budget.outbound_bytes_per_sec - usage.outbound_bytes_per_sec
            || rate.tunnel_to_local_bps
                > self.budget.inbound_bytes_per_sec - usage.inbound_bytes_per_sec
        {
            return Err(Error::Capacity);
        }
        let (sender, receiver) = oneshot::channel();
        state.active.insert(
            grant,
            Entry {
                route,
                peer: candidate.peer,
                rate,
                revoke: Some(sender),
            },
        );
        Ok((
            SessionLease {
                state: self.state.clone(),
                grant,
            },
            receiver,
        ))
    }

    /// Reject new admissions for this exact route review and cancel existing
    /// sessions. A new review requires independent authorization upstream.
    pub fn revoke_route(&self, id: u64, review: Digest) -> Result<usize, Error> {
        if id == 0 || review == [0; 32] {
            return Err(Error::Invalid);
        }
        let key = (id, review);
        let mut state = self.state.lock().map_err(|_| Error::Closed)?;
        if state.revoked_routes.len() >= MAX_REVOKED && !state.revoked_routes.contains(&key) {
            state.close();
            return Err(Error::Closed);
        }
        state.revoked_routes.insert(key);
        let mut count = 0;
        for entry in state.active.values_mut().filter(|entry| entry.route == key) {
            count += usize::from(revoke(entry));
        }
        Ok(count)
    }

    /// Peer revocation is sticky for this registry lifetime.
    pub fn revoke_peer(&self, peer: Digest) -> Result<usize, Error> {
        if peer == [0; 32] {
            return Err(Error::Invalid);
        }
        let mut state = self.state.lock().map_err(|_| Error::Closed)?;
        if state.revoked_peers.len() >= MAX_REVOKED && !state.revoked_peers.contains(&peer) {
            state.close();
            return Err(Error::Closed);
        }
        state.revoked_peers.insert(peer);
        let mut count = 0;
        for entry in state.active.values_mut().filter(|entry| entry.peer == peer) {
            count += usize::from(revoke(entry));
        }
        Ok(count)
    }

    /// Cancel a particular active grant. Issuer owns the replay tombstone.
    pub fn revoke_grant(&self, grant: Digest) -> Result<bool, Error> {
        if grant == [0; 32] {
            return Err(Error::Invalid);
        }
        let mut state = self.state.lock().map_err(|_| Error::Closed)?;
        Ok(state.active.get_mut(&grant).is_some_and(revoke))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::rpc_route_policy::Profile;
    use std::net::Ipv4Addr;

    fn registry() -> Registry {
        Registry::new(InterfaceBudget {
            interface: 1,
            max_sessions: 3,
            outbound_bytes_per_sec: 100,
            inbound_bytes_per_sec: 120,
        })
        .unwrap()
    }

    fn route(id: u64, peer: Digest) -> Candidate {
        Candidate {
            id,
            interface: 1,
            peer,
            source: Ipv4Addr::new(192, 168, 1, 1).into(),
            destination: Ipv4Addr::new(192, 168, 1, 2).into(),
            profile: Profile::Lan,
            review: [2; 32],
            measurement: [3; 32],
            observed_at: 1,
            expires_at: 100,
            outbound_bps: 1000,
            inbound_bps: 1000,
            rtt_micros: 10,
            link_up: true,
            revoked: false,
        }
    }

    fn limits() -> Limits {
        Limits {
            local_to_tunnel: 100,
            tunnel_to_local: 100,
            buffer_bytes: 1,
            idle_ms: 1000,
            duration_ms: 2000,
        }
    }

    fn rate(outbound: u64, inbound: u64) -> RateLimits {
        RateLimits {
            local_to_tunnel_bps: outbound,
            tunnel_to_local_bps: inbound,
        }
    }

    #[test]
    fn aggregate_directional_caps_and_duplicate_grant() {
        let registry = registry();
        let a = route(1, [1; 32]);
        let (lease, _rx) = registry
            .reserve(a, [1; 32], limits(), rate(60, 70))
            .unwrap();
        assert!(matches!(
            registry.reserve(a, [1; 32], limits(), rate(40, 50)),
            Err(Error::Duplicate)
        ));
        assert!(matches!(
            registry.reserve(a, [2; 32], limits(), rate(41, 50)),
            Err(Error::Capacity)
        ));
        assert!(matches!(
            registry.reserve(a, [2; 32], limits(), rate(40, 51)),
            Err(Error::Capacity)
        ));
        let (other, _rx) = registry
            .reserve(a, [2; 32], limits(), rate(40, 50))
            .unwrap();
        assert_eq!(registry.usage().unwrap().outbound_bytes_per_sec, 100);
        drop(lease);
        drop(other);
        assert_eq!(registry.usage().unwrap(), Usage::default());
    }

    #[test]
    fn revoke_route_is_sticky_and_does_not_release_live_capacity() {
        let registry = registry();
        let a = route(1, [1; 32]);
        let (lease, mut rx) = registry
            .reserve(a, [1; 32], limits(), rate(100, 120))
            .unwrap();
        assert_eq!(registry.revoke_route(a.id, a.review), Ok(1));
        assert_eq!(rx.try_recv(), Ok(()));
        assert_eq!(registry.revoke_route(a.id, a.review), Ok(0));
        assert_eq!(registry.usage().unwrap().revoked_pending_drop, 1);
        assert!(matches!(
            registry.reserve(a, [2; 32], limits(), rate(10, 10)),
            Err(Error::Revoked)
        ));
        let other = route(2, [1; 32]);
        assert!(matches!(
            registry.reserve(other, [2; 32], limits(), rate(10, 10)),
            Err(Error::Capacity)
        ));
        drop(lease);
        assert!(
            registry
                .reserve(other, [2; 32], limits(), rate(10, 10))
                .is_ok()
        );
    }

    #[test]
    fn revoke_peer_and_grant_are_scoped() {
        let registry = registry();
        let a = route(1, [1; 32]);
        let b = route(2, [2; 32]);
        let (_a, mut rx_a) = registry
            .reserve(a, [1; 32], limits(), rate(40, 40))
            .unwrap();
        let (_b, mut rx_b) = registry
            .reserve(b, [2; 32], limits(), rate(40, 40))
            .unwrap();
        assert_eq!(registry.revoke_peer(a.peer), Ok(1));
        assert_eq!(rx_a.try_recv(), Ok(()));
        assert!(rx_b.try_recv().is_err());
        assert_eq!(registry.revoke_grant([2; 32]), Ok(true));
        assert_eq!(rx_b.try_recv(), Ok(()));
        assert!(matches!(
            registry.reserve(route(3, a.peer), [3; 32], limits(), rate(10, 10)),
            Err(Error::Revoked)
        ));
    }

    #[test]
    fn owner_drop_cancels_and_wrong_interface_is_rejected() {
        let registry = registry();
        let a = route(1, [1; 32]);
        let wrong = Candidate { interface: 2, ..a };
        assert!(matches!(
            registry.reserve(wrong, [1; 32], limits(), rate(40, 40)),
            Err(Error::Invalid)
        ));
        let (_lease, mut rx) = registry
            .reserve(a, [1; 32], limits(), rate(40, 40))
            .unwrap();
        drop(registry);
        assert_eq!(rx.try_recv(), Ok(()));
    }

    #[test]
    fn close_prevents_new_sessions_and_keeps_usage_until_drop() {
        let registry = registry();
        let a = route(1, [1; 32]);
        let (lease, mut rx) = registry
            .reserve(a, [1; 32], limits(), rate(40, 40))
            .unwrap();
        assert_eq!(registry.close(), Ok(()));
        assert_eq!(rx.try_recv(), Ok(()));
        assert_eq!(registry.usage().unwrap().sessions, 1);
        drop(lease);
        assert_eq!(registry.usage().unwrap(), Usage::default());
        assert!(matches!(
            registry.reserve(a, [2; 32], limits(), rate(40, 40)),
            Err(Error::Closed)
        ));
    }
}
