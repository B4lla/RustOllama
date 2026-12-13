//! Explicit, one-shot control socket acquisition. Endpoint plans are
//! trusted local configuration, not wire input. IP checks are only a
//! preliminary filter: operation-specific mTLS must authenticate each socket.
use ai_ipc::credential_result::Route;
use std::{io, net::{IpAddr, SocketAddr}, time::Duration};
use tokio::{net::{TcpListener, TcpSocket, TcpStream}, time::{self, Instant}};

const MAX_MS: u64 = 10_000;
const MAX_REJECTED: usize = 8;

#[derive(Debug)]
pub enum Error { Binding, Timeout, Rejected, Io(io::Error) }
impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self { Self::Io(error) }
}
fn valid_ip(ip: IpAddr) -> bool {
    !ip.is_unspecified() && !ip.is_multicast() && match ip {
        IpAddr::V4(v) => !v.is_broadcast() && !v.is_link_local(),
        IpAddr::V6(v) => !v.is_unicast_link_local() && v.to_ipv4_mapped().is_none(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plan {
    coordinator: SocketAddr,
    worker: IpAddr,
}
impl Plan {
    pub fn reviewed(coordinator: SocketAddr, worker: IpAddr) -> Result<Self, Error> {
        if coordinator.port() < 1024 || !valid_ip(coordinator.ip()) || !valid_ip(worker)
            || coordinator.is_ipv4() != worker.is_ipv4()
            || coordinator.ip().is_loopback() != worker.is_loopback()
            || matches!(coordinator, SocketAddr::V6(v) if v.scope_id() != 0 || v.flowinfo() != 0)
        { return Err(Error::Binding); }
        Ok(Self { coordinator, worker })
    }
    pub fn coordinator(&self) -> SocketAddr { self.coordinator }
    pub fn worker(&self) -> IpAddr { self.worker }

    fn check(&self, local: SocketAddr, peer: SocketAddr, coordinator: bool) -> Result<Route, Error> {
        let (server, client) = if coordinator { (local, peer) } else { (peer, local) };
        if server != self.coordinator || client.ip() != self.worker || client.port() == 0
            || server == client { return Err(Error::Binding); }
        Ok(Route { local, peer })
    }

    /// Source address is explicitly bound before connect. No DNS, fallback
    /// interfaces, automatic retry or choice of destination by remote input.
    pub async fn connect(self, timeout_ms: u64) -> Result<Connected, Error> {
        let until = until(timeout_ms)?;
        let socket = socket(self.worker)?;
        socket.bind(SocketAddr::new(self.worker, 0))?;
        let stream = time::timeout_at(until, socket.connect(self.coordinator))
            .await.map_err(|_| Error::Timeout)??;
        let route = self.check(stream.local_addr()?, stream.peer_addr()?, false)?;
        stream.set_nodelay(true)?;
        Ok(Connected { stream, route })
    }
}
/// Monotonic end-to-end budget shared by socket acquisition and the
/// authenticated exchanges. Never refresh the timeout between phases.
#[derive(Clone, Copy)]
pub struct Deadline(Instant);
impl Deadline {
    pub fn new(ms: u64) -> Result<Self, Error> { Ok(Self(until(ms)?)) }
    pub fn remaining(&self) -> Result<u64, Error> {
        let ms = u64::try_from(self.0.saturating_duration_since(Instant::now()).as_millis())
            .map_err(|_| Error::Timeout)?;
        if ms == 0 { Err(Error::Timeout) } else { Ok(ms) }
    }
}

fn until(ms: u64) -> Result<Instant, Error> {
    if ms == 0 || ms > MAX_MS { return Err(Error::Binding); }
    Ok(Instant::now() + Duration::from_millis(ms))
}
fn socket(ip: IpAddr) -> Result<TcpSocket, Error> {
    Ok(if ip.is_ipv4() { TcpSocket::new_v4()? } else { TcpSocket::new_v6()? })
}
pub struct Connected {
    pub stream: TcpStream,
    pub route: Route,
}

/// One reviewed operation, one listener, one accepted TCP stream. It
/// closes on return/drop. No wildcard, shared multi-tenant listener or
/// automatic operation selection. Backlog and wrong-IP attempts bounded.
pub struct Listener {
    plan: Plan,
    listener: TcpListener,
}
impl Listener {
    pub fn bind(plan: Plan) -> Result<Self, Error> {
        let socket = socket(plan.coordinator.ip())?;
        socket.bind(plan.coordinator)?;
        let listener = socket.listen(4)?;
        if listener.local_addr()? != plan.coordinator { return Err(Error::Binding); }
        Ok(Self { plan, listener })
    }

    pub async fn accept(self, timeout_ms: u64) -> Result<Connected, Error> {
        let until = until(timeout_ms)?;
        for _ in 0..MAX_REJECTED {
            let (stream, peer) = time::timeout_at(until, self.listener.accept())
                .await.map_err(|_| Error::Timeout)??;
            if let Ok(route) = self.plan.check(stream.local_addr()?, peer, true) {
                stream.set_nodelay(true)?;
                return Ok(Connected { stream, route });
            }
            // Drop unmatched connection without reading any bytes.
        }
        Err(Error::Rejected)
    }
}

/// A locally reviewed pair of distinct fixed ports for offer and operation.
/// Both listeners are bound before exposing the first socket. The worker
/// dials both explicitly; neither connection itself authorizes any action.
#[derive(Debug, Clone, Copy)]
pub struct PairPlan { offer: Plan, operation: Plan }
impl PairPlan {
    pub fn reviewed(offer: Plan, operation: Plan) -> Result<Self, Error> {
        if offer.coordinator.ip() != operation.coordinator.ip()
            || offer.worker != operation.worker || offer.coordinator == operation.coordinator
        { return Err(Error::Binding); }
        Ok(Self { offer, operation })
    }
    pub fn bind(self) -> Result<PairListener, Error> {
        let offer = Listener::bind(self.offer)?;
        let operation = Listener::bind(self.operation)?;
        Ok(PairListener { offer, operation })
    }
    pub async fn connect(self, timeout_ms: u64) -> Result<SocketPair, Error> {
        let until = until(timeout_ms)?;
        time::timeout_at(until, async {
            let (offer, operation) = tokio::try_join!(
                self.offer.connect(timeout_ms), self.operation.connect(timeout_ms)
            )?;
            Ok(SocketPair { offer, operation })
        }).await.map_err(|_| Error::Timeout)?
    }
}
pub struct SocketPair { pub offer: Connected, pub operation: Connected }
pub struct PairListener { offer: Listener, operation: Listener }
impl PairListener {
    pub async fn accept(self, timeout_ms: u64) -> Result<SocketPair, Error> {
        let until = until(timeout_ms)?;
        time::timeout_at(until, async {
            let (offer, operation) = tokio::try_join!(
                self.offer.accept(timeout_ms), self.operation.accept(timeout_ms)
            )?;
            Ok(SocketPair { offer, operation })
        }).await.map_err(|_| Error::Timeout)?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn expired_budget_cannot_be_refreshed() {
        let expired = Deadline(Instant::now());
        assert!(expired.remaining().is_err());
        assert!(Deadline::new(0).is_err());
        assert!(Deadline::new(10_001).is_err());
    }
    #[test]
    fn rejects_wildcard_mixed_loopback_and_reused_port() {
        let local = IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);
        let plan = Plan::reviewed(SocketAddr::new(local, 50051), local)
            .unwrap_or_else(|_| panic!("fixture"));
        assert!(PairPlan::reviewed(plan, plan).is_err());
        assert!(Plan::reviewed(SocketAddr::new(IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED), 50051), local).is_err());
        assert!(Plan::reviewed(SocketAddr::new(local, 50051), IpAddr::V4(std::net::Ipv4Addr::new(192,168,1,2))).is_err());
        assert!(plan.check(SocketAddr::new(local,50051), SocketAddr::new(local,50052),true).is_ok());
        assert!(plan.check(SocketAddr::new(local,50053), SocketAddr::new(local,50052),true).is_err());
    }
}
