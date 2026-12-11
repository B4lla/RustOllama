//! F19 laboratory: host-side state only. No TLS, discovery, sockets or authorization adapter.
//! All inputs are trusted host receipts after authentication/allowlisting, NOT wire messages.
use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};

pub type PeerId = [u8; 32]; // provisional fingerprint, not a certificate verifier
pub type RouteId = u64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Clock,
    Invalid,
    Limit,
    Stale,
    Unknown,
    Denied,
    Offline,
    Busy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub peers: usize,
    pub pending: usize,
    pub routes_per_peer: usize,
    pub pairing_ttl: u64,
    pub heartbeat_ttl: u64,
    pub measurement_ttl: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Session {
    pub peer: PeerId,
    pub epoch: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Metrics {
    pub cpu_basis_points: Option<u16>,
    pub ram_installed_bytes: Option<u64>,
    pub ram_available_bytes: Option<u64>,
    pub ram_reservable_bytes: Option<u64>,
    pub gpu_vram_bytes: Option<u64>,
    pub uptime_seconds: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Heartbeat {
    pub sequence: u64,
    pub metrics: Option<Metrics>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Health {
    Paired,
    AwaitingHeartbeat,
    Online,
    Offline,
    Revoked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Endpoint {
    pub interface: u64, // host-selected local interface reference
    pub source: IpAddr,
    pub destination: SocketAddr,
}

impl Endpoint {
    fn valid(self) -> bool {
        !self.source.is_unspecified()
            && !self.source.is_multicast()
            && !self.destination.ip().is_unspecified()
            && !self.destination.ip().is_multicast()
            && self.destination.port() != 0
            && self.interface != 0
            && self.source.is_ipv4() == self.destination.is_ipv4()
            && !self.source.is_loopback()
            && !self.destination.ip().is_loopback()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinkMetrics {
    pub rtt_micros: u64,
    pub jitter_micros: Option<u64>,
    pub loss_basis_points: Option<u16>,
    pub outbound_bps: u64,
    pub inbound_bps: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Objective {
    Control,
    Model,
    Activations,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoutePolicy {
    Manual(RouteId),
    Auto,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RouteChoice {
    pub id: RouteId,
    pub endpoint: Endpoint,
    pub measured_at: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DataLease {
    pub session: Session,
    pub route: RouteId,
    pub objective: Objective,
    pub generation: u64,
    pub expires_at: u64,
}

/// Exact request for one host-approved incremental RAM allocation.
/// Pool identifies the host-reviewed physical RAM pool, not a GPU.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryRequest {
    pub incarnation: u64,
    pub job: u64,
    pub review: [u8; 32],
    pub pool: u64,
    pub bytes: u64,
    pub expires_at: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryLease {
    pub session: Session,
    pub request: MemoryRequest,
    pub generation: u64,
}

struct Pairing {
    peer: PeerId,
    expires_at: u64,
}
struct Route {
    endpoint: Endpoint,
    registered_at: u64,
    measurement: Option<(u64, LinkMetrics)>,
}
struct Peer {
    revoked: bool,
    disconnected: bool,
    epoch: Option<u64>,
    opened_at: u64,
    last: Option<(u64, Heartbeat)>,
    routes: BTreeMap<RouteId, Route>,
    data: Option<DataLease>,
    // Expiration/revocation is not proof of transfer termination.
    uncertain: Option<DataLease>,
    memory: Option<MemoryLease>,
    uncertain_memory: Option<MemoryLease>,
}

pub struct Coordinator {
    limits: Limits,
    now: u64,
    generation: u64,
    pending: BTreeMap<u64, Pairing>,
    peers: BTreeMap<PeerId, Peer>,
}

impl Coordinator {
    pub fn new(limits: Limits) -> Result<Self, Error> {
        if limits.peers == 0
            || limits.pending == 0
            || limits.routes_per_peer == 0
            || limits.pairing_ttl == 0
            || limits.heartbeat_ttl == 0
            || limits.measurement_ttl == 0
        {
            return Err(Error::Invalid);
        }
        Ok(Self {
            limits,
            now: 0,
            generation: 0,
            pending: BTreeMap::new(),
            peers: BTreeMap::new(),
        })
    }

    fn next(&mut self) -> Result<u64, Error> {
        self.generation = self.generation.checked_add(1).ok_or(Error::Limit)?;
        Ok(self.generation)
    }

    fn fresh(now: u64, at: u64, ttl: u64) -> bool {
        now.saturating_sub(at) < ttl
    }

    fn health_at(peer: &Peer, now: u64, ttl: u64) -> Health {
        if peer.revoked {
            return Health::Revoked;
        }
        if peer.disconnected {
            return Health::Offline;
        }
        if peer.epoch.is_none() {
            return Health::Paired;
        }
        match peer.last {
            Some((at, _)) if Self::fresh(now, at, ttl) => Health::Online,
            None if Self::fresh(now, peer.opened_at, ttl) => Health::AwaitingHeartbeat,
            _ => Health::Offline,
        }
    }

    /// Advance coordinator monotonic time before processing host receipts.
    pub fn tick(&mut self, now: u64) -> Result<(), Error> {
        if now < self.now {
            return Err(Error::Clock);
        }
        self.now = now;
        self.pending.retain(|_, p| now < p.expires_at);
        for p in self.peers.values_mut() {
            let online = Self::health_at(p, now, self.limits.heartbeat_ttl) == Health::Online;
            if let Some(lease) = p.memory {
                if !online || now >= lease.request.expires_at {
                    p.memory = None;
                    p.uncertain_memory = Some(lease);
                }
            }
            if let Some(lease) = p.data {
                let measured = p
                    .routes
                    .get(&lease.route)
                    .and_then(|r| r.measurement)
                    .is_some_and(|(at, _)| Self::fresh(now, at, self.limits.measurement_ttl));
                if !online || !measured || now >= lease.expires_at {
                    p.data = None;
                    p.uncertain = Some(lease);
                }
            }
        }
        Ok(())
    }

    /// Challenge handle, not a pairing code. Code verification belongs to future host adapter.
    pub fn begin_pairing(&mut self, peer: PeerId) -> Result<u64, Error> {
        if peer == [0; 32]
            || self.peers.contains_key(&peer)
            || self.pending.values().any(|p| p.peer == peer)
        {
            return Err(Error::Denied);
        }
        if self.pending.len() >= self.limits.pending || self.peers.len() >= self.limits.peers {
            return Err(Error::Limit);
        }
        let expires_at = self
            .now
            .checked_add(self.limits.pairing_ttl)
            .ok_or(Error::Limit)?;
        let challenge = self.next()?;
        self.pending.insert(challenge, Pairing { peer, expires_at });
        Ok(challenge)
    }

    /// Trusted UI receipt: exact fingerprint, code verified and user confirmed externally.
    /// A mismatch consumes the challenge. No implicit pairing from discovery or IP.
    pub fn confirm_pairing(&mut self, challenge: u64, verified_peer: PeerId) -> Result<(), Error> {
        let pending = self.pending.remove(&challenge).ok_or(Error::Stale)?;
        if self.now >= pending.expires_at
            || pending.peer != verified_peer
            || self.peers.contains_key(&verified_peer)
        {
            return Err(Error::Denied);
        }
        if self.peers.len() >= self.limits.peers {
            return Err(Error::Limit);
        }
        self.peers.insert(
            verified_peer,
            Peer {
                revoked: false,
                disconnected: false,
                epoch: None,
                opened_at: 0,
                last: None,
                routes: BTreeMap::new(),
                data: None,
                uncertain: None,
                memory: None,
                uncertain_memory: None,
            },
        );
        Ok(())
    }

    /// Only call after authenticated, allowlisted host transport setup. New epochs fence old traffic.
    pub fn open_session(&mut self, peer: PeerId) -> Result<Session, Error> {
        let p = self.peers.get(&peer).ok_or(Error::Unknown)?;
        if p.revoked {
            return Err(Error::Denied);
        }
        let epoch = self.next()?;
        let p = self.peers.get_mut(&peer).ok_or(Error::Unknown)?;
        if let Some(lease) = p.data.take() {
            p.uncertain = Some(lease);
        }
        if let Some(lease) = p.memory.take() {
            p.uncertain_memory = Some(lease);
        }
        p.disconnected = false;
        p.epoch = Some(epoch);
        p.opened_at = self.now;
        p.last = None;
        p.routes.clear();
        Ok(Session { peer, epoch })
    }

    /// Restore a peer only from the host's authenticated durable registry.
    /// No heartbeat, route, or active session is restored.
    pub fn restore_credential_peer(&mut self, peer: PeerId) -> Result<(), Error> {
        if peer == [0; 32] {
            return Err(Error::Denied);
        }
        if let Some(p) = self.peers.get(&peer) {
            return if p.revoked {
                Err(Error::Denied)
            } else {
                Ok(())
            };
        }
        if self.peers.len() >= self.limits.peers {
            return Err(Error::Limit);
        }
        self.peers.insert(
            peer,
            Peer {
                revoked: false,
                disconnected: false,
                epoch: None,
                opened_at: 0,
                last: None,
                routes: BTreeMap::new(),
                data: None,
                uncertain: None,
                memory: None,
                uncertain_memory: None,
            },
        );
        Ok(())
    }

    pub fn credential_epoch_floor(&self) -> u64 {
        self.generation
    }

    /// The durable registry reserves the exact epoch before invoking this
    /// transition. Do not lose outstanding data uncertainty on reconnect.
    pub fn open_credential_epoch(&mut self, peer: PeerId, epoch: u64) -> Result<Session, Error> {
        if epoch <= self.generation {
            return Err(Error::Stale);
        }
        let p = self.peers.get_mut(&peer).ok_or(Error::Unknown)?;
        if p.revoked {
            return Err(Error::Denied);
        }
        if p.data.is_some() || p.uncertain.is_some() {
            return Err(Error::Busy);
        }
        self.generation = epoch;
        p.disconnected = false;
        p.epoch = Some(epoch);
        p.opened_at = self.now;
        p.last = None;
        p.routes.clear();
        Ok(Session { peer, epoch })
    }

    fn checked(&self, session: Session) -> Result<&Peer, Error> {
        let p = self.peers.get(&session.peer).ok_or(Error::Unknown)?;
        if p.revoked {
            return Err(Error::Denied);
        }
        if p.epoch != Some(session.epoch) {
            return Err(Error::Stale);
        }
        if Self::health_at(p, self.now, self.limits.heartbeat_ttl) == Health::Offline {
            return Err(Error::Offline);
        }
        Ok(p)
    }

    fn online(&self, session: Session) -> Result<&Peer, Error> {
        let p = self.checked(session)?;
        if p.last.is_none() {
            return Err(Error::Offline);
        }
        Ok(p)
    }

    pub fn heartbeat(&mut self, session: Session, beat: Heartbeat) -> Result<(), Error> {
        let p = self.checked(session)?;
        if beat.sequence == 0
            || p.last
                .is_some_and(|(_, prev)| beat.sequence <= prev.sequence)
        {
            return Err(Error::Stale);
        }
        if beat
            .metrics
            .and_then(|m| m.cpu_basis_points)
            .is_some_and(|cpu| cpu > 10_000)
        {
            return Err(Error::Invalid);
        }
        self.peers
            .get_mut(&session.peer)
            .ok_or(Error::Unknown)?
            .last = Some((self.now, beat));
        Ok(())
    }

    /// Trusted transport loss receipt: do not wait for heartbeat TTL or reuse the epoch.
    pub fn disconnected(&mut self, session: Session) -> Result<(), Error> {
        let p = self.peers.get_mut(&session.peer).ok_or(Error::Unknown)?;
        if p.revoked {
            return Err(Error::Denied);
        }
        if p.epoch != Some(session.epoch) {
            return Err(Error::Stale);
        }
        p.disconnected = true;
        p.last = None;
        p.routes.clear();
        if let Some(lease) = p.data.take() {
            p.uncertain = Some(lease);
        }
        if let Some(lease) = p.memory.take() {
            p.uncertain_memory = Some(lease);
        }
        Ok(())
    }

    /// Observe uncertainty without interpreting it as released resources.
    pub fn uncertain_transfer(&self, peer: PeerId) -> Option<DataLease> {
        self.peers.get(&peer).and_then(|p| p.uncertain)
    }

    pub fn health(&self, peer: PeerId) -> Option<Health> {
        self.peers
            .get(&peer)
            .map(|p| Self::health_at(p, self.now, self.limits.heartbeat_ttl))
    }

    /// Exact current heartbeat time, after session and freshness checks.
    pub fn session_observed_at(&self, session: Session) -> Result<u64, Error> {
        self.online(session)?
            .last
            .map(|(at, _)| at)
            .ok_or(Error::Offline)
    }

    pub fn now(&self) -> u64 {
        self.now
    }

    /// Missing metrics are N/D; do not retain stale readings as current.
    /// Exact current epoch, including a disconnected or expired peer.
    /// Used for explicit host revocation, never to authorize publication.
    pub fn credential_session_matches(&self, session: Session) -> Result<(), Error> {
        let peer = self.peers.get(&session.peer).ok_or(Error::Unknown)?;
        if peer.revoked {
            return Err(Error::Denied);
        }
        if peer.epoch != Some(session.epoch) {
            return Err(Error::Stale);
        }
        Ok(())
    }

    /// Requires an active exact epoch and a fresh authenticated heartbeat.
    pub fn credential_session_deadline(&self, session: Session) -> Result<u64, Error> {
        let peer = self.online(session)?;
        let (at, _) = peer.last.ok_or(Error::Offline)?;
        at.checked_add(self.limits.heartbeat_ttl)
            .ok_or(Error::Limit)
    }

    pub fn metrics(&self, session: Session) -> Result<Option<Metrics>, Error> {
        Ok(self.online(session)?.last.and_then(|(_, h)| h.metrics))
    }

    pub fn revoke(&mut self, peer: PeerId) -> Result<(), Error> {
        let p = self.peers.get_mut(&peer).ok_or(Error::Unknown)?;
        p.revoked = true;
        p.epoch = None;
        p.last = None;
        p.routes.clear();
        if let Some(lease) = p.data.take() {
            p.uncertain = Some(lease);
        }
        if let Some(lease) = p.memory.take() {
            p.uncertain_memory = Some(lease);
        }
        Ok(())
    }

    /// One cooperative RAM reservation per peer, using only fresh,
    /// host-approved reservable RAM. Raw installed/free memory is not a grant.
    /// No GPU/UMA allocation, physical allocator or restart persistence here.
    pub fn reserve_memory(
        &mut self,
        session: Session,
        request: MemoryRequest,
    ) -> Result<MemoryLease, Error> {
        if request.incarnation == 0
            || request.job == 0
            || request.review == [0; 32]
            || request.pool == 0
            || request.bytes == 0
            || request.expires_at <= self.now
        {
            return Err(Error::Invalid);
        }
        let p = self.online(session)?;
        if p.memory.is_some() || p.uncertain_memory.is_some() {
            return Err(Error::Busy);
        }
        let metrics = p.last.and_then(|(_, h)| h.metrics).ok_or(Error::Denied)?;
        let budget = metrics.ram_reservable_bytes.ok_or(Error::Denied)?;
        if request.bytes > budget
            || metrics.ram_available_bytes.is_some_and(|v| budget > v)
            || metrics.ram_installed_bytes.is_some_and(|v| budget > v)
        {
            return Err(Error::Denied);
        }
        let lease = MemoryLease {
            session,
            request,
            generation: self.next()?,
        };
        self.peers
            .get_mut(&session.peer)
            .ok_or(Error::Unknown)?
            .memory = Some(lease);
        Ok(lease)
    }

    pub fn validate_memory(&self, lease: MemoryLease) -> Result<(), Error> {
        let p = self.online(lease.session)?;
        if p.memory != Some(lease) || self.now >= lease.request.expires_at {
            return Err(Error::Denied);
        }
        Ok(())
    }

    pub fn uncertain_memory(&self, peer: PeerId) -> Option<MemoryLease> {
        self.peers.get(&peer).and_then(|p| p.uncertain_memory)
    }

    /// The trusted host must prove the exact allocation is absent and all
    /// acquisition paths are fenced. A nonzero digest is a correlation
    /// receipt, not proof by itself. Never call with unverified wire input.
    pub fn confirmed_memory_released(
        &mut self,
        lease: MemoryLease,
        release_evidence: [u8; 32],
    ) -> Result<(), Error> {
        if release_evidence == [0; 32] {
            return Err(Error::Denied);
        }
        let p = self
            .peers
            .get_mut(&lease.session.peer)
            .ok_or(Error::Unknown)?;
        if p.memory == Some(lease) {
            p.memory = None;
        } else if p.uncertain_memory == Some(lease) {
            p.uncertain_memory = None;
        } else {
            return Err(Error::Stale);
        }
        // A pre-release measurement cannot authorize another allocation.
        if let Some((_, heartbeat)) = p.last.as_mut() {
            if let Some(metrics) = heartbeat.metrics.as_mut() {
                metrics.ram_reservable_bytes = None;
            }
        }
        Ok(())
    }

    /// Atomically return both cooperative leases after trusted physical
    /// absence and transport closure. Validate both before changing either.
    pub fn confirmed_joint_release(
        &mut self,
        memory: MemoryLease,
        data: DataLease,
        release_evidence: [u8; 32],
    ) -> Result<(), Error> {
        if memory.session != data.session
            || data.objective != Objective::Activations
            || release_evidence == [0; 32]
        {
            return Err(Error::Denied);
        }
        let p = self
            .peers
            .get_mut(&memory.session.peer)
            .ok_or(Error::Unknown)?;
        if (p.memory != Some(memory) && p.uncertain_memory != Some(memory))
            || (p.data != Some(data) && p.uncertain != Some(data))
        {
            return Err(Error::Stale);
        }
        p.memory = None;
        p.uncertain_memory = None;
        p.data = None;
        p.uncertain = None;
        if let Some((_, heartbeat)) = p.last.as_mut() {
            if let Some(metrics) = heartbeat.metrics.as_mut() {
                metrics.ram_reservable_bytes = None;
            }
        }
        Ok(())
    }

    /// Host must validate real interface binding and allowlist before registration.
    pub fn add_route(&mut self, session: Session, endpoint: Endpoint) -> Result<RouteId, Error> {
        let p = self.online(session)?;
        if !endpoint.valid() || p.routes.values().any(|r| r.endpoint == endpoint) {
            return Err(Error::Invalid);
        }
        if p.routes.len() >= self.limits.routes_per_peer {
            return Err(Error::Limit);
        }
        let id = self.next()?;
        self.peers
            .get_mut(&session.peer)
            .ok_or(Error::Unknown)?
            .routes
            .insert(
                id,
                Route {
                    endpoint,
                    registered_at: self.now,
                    measurement: None,
                },
            );
        Ok(id)
    }

    /// Remove an invalidated route; never migrate an in-flight transfer.
    pub fn remove_route(&mut self, session: Session, route: RouteId) -> Result<(), Error> {
        self.online(session)?;
        let p = self.peers.get_mut(&session.peer).ok_or(Error::Unknown)?;
        p.routes.remove(&route).ok_or(Error::Unknown)?;
        if let Some(lease) = p.data.filter(|l| l.route == route) {
            p.data = None;
            p.uncertain = Some(lease);
        }
        Ok(())
    }

    /// Independent host measurement receipt, including both directions. No benchmark performed here.
    /// Active/uncertain transfer blocks benchmarking; interactive runtime gate is supplied by host.
    pub fn record_measurement(
        &mut self,
        session: Session,
        route: RouteId,
        observed_at: u64,
        metrics: LinkMetrics,
        generation_idle: bool,
    ) -> Result<(), Error> {
        let p = self.online(session)?;
        if !generation_idle || p.data.is_some() || p.uncertain.is_some() {
            return Err(Error::Busy);
        }
        let r = p.routes.get(&route).ok_or(Error::Unknown)?;
        if observed_at > self.now
            || !Self::fresh(self.now, observed_at, self.limits.measurement_ttl)
            || observed_at < r.registered_at
            || r.measurement.is_some_and(|(at, _)| observed_at <= at)
        {
            return Err(Error::Stale);
        }
        if metrics.outbound_bps == 0
            || metrics.inbound_bps == 0
            || metrics.loss_basis_points.is_some_and(|loss| loss > 10_000)
        {
            return Err(Error::Invalid);
        }
        self.peers
            .get_mut(&session.peer)
            .ok_or(Error::Unknown)?
            .routes
            .get_mut(&route)
            .ok_or(Error::Unknown)?
            .measurement = Some((observed_at, metrics));
        Ok(())
    }

    /// Selection only for next session/load. No automatic migration or striping.
    pub fn choose_route(
        &self,
        session: Session,
        objective: Objective,
        policy: RoutePolicy,
    ) -> Result<RouteChoice, Error> {
        let p = self.online(session)?;
        if p.data.is_some() || p.uncertain.is_some() {
            return Err(Error::Busy);
        }
        let candidates = p.routes.iter().filter_map(|(&id, r)| {
            if matches!(policy, RoutePolicy::Manual(requested) if requested != id) {
                return None;
            }
            let (at, m) = r.measurement?;
            if !Self::fresh(self.now, at, self.limits.measurement_ttl) {
                return None;
            }
            let slow = m.outbound_bps.min(m.inbound_bps);
            let rank = match objective {
                Objective::Control => (m.rtt_micros, u64::MAX - slow, id),
                Objective::Model | Objective::Activations => (u64::MAX - slow, m.rtt_micros, id),
            };
            Some((
                rank,
                RouteChoice {
                    id,
                    endpoint: r.endpoint,
                    measured_at: at,
                },
            ))
        });
        candidates
            .min_by_key(|(rank, _)| *rank)
            .map(|(_, r)| r)
            .ok_or(Error::Unknown)
    }

    /// Separate data-plane approval receipt, not a grant from control-plane authentication.
    pub fn grant_data(
        &mut self,
        session: Session,
        route: RouteId,
        objective: Objective,
        expires_at: u64,
    ) -> Result<DataLease, Error> {
        if objective == Objective::Control || expires_at <= self.now {
            return Err(Error::Invalid);
        }
        self.choose_route(session, objective, RoutePolicy::Manual(route))?;
        let lease = DataLease {
            session,
            route,
            objective,
            generation: self.next()?,
            expires_at,
        };
        self.peers
            .get_mut(&session.peer)
            .ok_or(Error::Unknown)?
            .data = Some(lease);
        Ok(lease)
    }

    pub fn validate_data(&self, lease: DataLease) -> Result<(), Error> {
        let p = self.online(lease.session)?;
        if p.data != Some(lease) || self.now >= lease.expires_at {
            return Err(Error::Denied);
        }
        Ok(())
    }

    /// Exact current route and measurement for an already active lease.
    pub fn leased_route(&self, lease: DataLease) -> Result<(Endpoint, u64, LinkMetrics), Error> {
        self.validate_data(lease)?;
        let peer = self.online(lease.session)?;
        let route = peer.routes.get(&lease.route).ok_or(Error::Unknown)?;
        let (at, metrics) = route.measurement.ok_or(Error::Stale)?;
        if !Self::fresh(self.now, at, self.limits.measurement_ttl) {
            return Err(Error::Stale);
        }
        Ok((route.endpoint, at, metrics))
    }

    pub fn clock(&self) -> u64 {
        self.now
    }

    /// Fence this exact data lease without asserting that its transfer stopped.
    pub fn mark_uncertain(&mut self, lease: DataLease) -> Result<(), Error> {
        let peer = self
            .peers
            .get_mut(&lease.session.peer)
            .ok_or(Error::Unknown)?;
        if peer.uncertain == Some(lease) {
            return Ok(());
        }
        if peer.data != Some(lease) || peer.uncertain.is_some() {
            return Err(Error::Stale);
        }
        peer.data = None;
        peer.uncertain = Some(lease);
        Ok(())
    }

    /// Host must confirm physical transfer stopped; timeout is not confirmation.
    /// Exact epoch/lease fencing is required in the eventual transport adapter.
    pub fn confirmed_stopped(&mut self, lease: DataLease) -> Result<(), Error> {
        let p = self
            .peers
            .get_mut(&lease.session.peer)
            .ok_or(Error::Unknown)?;
        if p.data == Some(lease) {
            p.data = None;
        } else if p.uncertain == Some(lease) {
            p.uncertain = None;
        } else {
            return Err(Error::Stale);
        }
        Ok(())
    }
}
