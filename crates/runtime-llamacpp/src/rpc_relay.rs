//! F20 binary data pump over an independently authenticated and encrypted
//! stream supplied by a trusted host. NOT TLS, authentication, firewall,
//! general proxy or proof upstream RPC is safe. No listener or remote dial.
use crate::{
    distributed::Digest,
    rpc_supervisor::{DataGrant, Fence, Participant},
};
use std::{io, net::SocketAddr, sync::Mutex, time::Duration};
use tokio::{
    io::{self as aio, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpStream,
    sync::oneshot,
    time::{self, Instant},
};
const MAX_BUFFER: usize = 64 * 1024;
const MAX_BYTES: u64 = 1 << 40;
const MAX_DURATION_MS: u64 = 24 * 60 * 60 * 1000;
const MAX_IDLE_MS: u64 = 10 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Binding,
    Invalid,
    Expired,
    Endpoint,
    Budget,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "rpc-journal", derive(serde::Serialize, serde::Deserialize))]
pub enum Side {
    Coordinator,
    Worker,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub local_to_tunnel: u64,
    pub tunnel_to_local: u64,
    pub buffer_bytes: usize,
    pub idle_ms: u64,
    pub duration_ms: u64,
}
impl Limits {
    pub(crate) fn validate(self) -> Result<(), Error> {
        if self.local_to_tunnel == 0
            || self.local_to_tunnel > MAX_BYTES
            || self.tunnel_to_local == 0
            || self.tunnel_to_local > MAX_BYTES
            || self.buffer_bytes == 0
            || self.buffer_bytes > MAX_BUFFER
            || self.idle_ms == 0
            || self.idle_ms > MAX_IDLE_MS
            || self.duration_ms == 0
            || self.duration_ms > MAX_DURATION_MS
            || self.idle_ms > self.duration_ms
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}
/// Explicit per-stream payload pacing in bytes/second, separately for
/// each direction. Does not measure or shape encrypted wire traffic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateLimits {
    pub local_to_tunnel_bps: u64,
    pub tunnel_to_local_bps: u64,
}

impl RateLimits {
    pub(crate) fn validate(self, limits: Limits) -> Result<(), Error> {
        limits.validate()?;
        for rate in [self.local_to_tunnel_bps, self.tunnel_to_local_bps] {
            if rate == 0
                || pace_delay(limits.buffer_bytes, rate) >= Duration::from_millis(limits.idle_ms)
            {
                return Err(Error::Invalid);
            }
        }
        Ok(())
    }
}

fn pace_delay(bytes: usize, rate: u64) -> Duration {
    // At most MAX_BUFFER bytes and nonzero rate, validated before use.
    let nanos = (bytes as u64 * 1_000_000_000).div_ceil(rate);
    Duration::from_nanos(nanos)
}

/// Explicit shared local relay allocation budget. Counts requested buffer
/// bytes in both directions and concurrent admitted streams, not TLS/kernel
/// memory, network bandwidth, or remote physical reservations.
#[derive(Clone)]
pub struct Budget {
    state: std::sync::Arc<Mutex<BudgetState>>,
    max_streams: usize,
    max_bytes: usize,
}

#[derive(Default)]
struct BudgetState {
    streams: usize,
    bytes: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BudgetUsage {
    pub streams: usize,
    pub bytes: usize,
}

pub(crate) struct BudgetLease {
    state: std::sync::Arc<Mutex<BudgetState>>,
    bytes: usize,
}

impl Budget {
    pub fn new(max_streams: usize, max_bytes: usize) -> Result<Self, Error> {
        if max_streams == 0 || max_bytes == 0 {
            return Err(Error::Invalid);
        }
        Ok(Self {
            state: std::sync::Arc::new(Mutex::new(BudgetState::default())),
            max_streams,
            max_bytes,
        })
    }

    pub fn usage(&self) -> Result<BudgetUsage, Error> {
        let state = self.state.lock().map_err(|_| Error::Budget)?;
        Ok(BudgetUsage {
            streams: state.streams,
            bytes: state.bytes,
        })
    }

    pub(crate) fn reserve(&self, limits: Limits) -> Result<BudgetLease, Error> {
        limits.validate()?;
        let bytes = limits.buffer_bytes.checked_mul(2).ok_or(Error::Budget)?;
        let mut state = self.state.lock().map_err(|_| Error::Budget)?;
        let total = state.bytes.checked_add(bytes).ok_or(Error::Budget)?;
        if state.streams >= self.max_streams || total > self.max_bytes {
            return Err(Error::Budget);
        }
        state.streams += 1;
        state.bytes = total;
        Ok(BudgetLease {
            state: self.state.clone(),
            bytes,
        })
    }
}

impl Drop for BudgetLease {
    fn drop(&mut self) {
        if let Ok(mut state) = self.state.lock() {
            state.streams -= 1;
            state.bytes -= self.bytes;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Binding {
    pub fence: Fence,
    pub reservation: Digest,
    pub data: DataGrant,
    /// Expected authenticated remote certificate identity from data ACL.
    pub peer: Digest,
    pub side: Side,
    pub local: SocketAddr,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReviewedChannel {
    pub fence: Fence,
    pub reservation: Digest,
    pub data: DataGrant,
    pub peer: Digest,
    /// External host-reviewed references, NOT cryptographic proof here.
    pub channel_evidence: Digest,
    pub isolation_evidence: Digest,
    pub side: Side,
}
fn valid(d: Digest) -> bool {
    d != [0; 32]
}
fn loopback(addr: SocketAddr) -> bool {
    addr.ip().is_loopback() && addr.port() >= 1024
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Direction {
    /// Includes one-byte over-limit probe, which is never forwarded.
    pub read: u64,
    /// Accepted by destination AsyncWrite; not necessarily delivered.
    pub written: u64,
    pub eof: bool,
    pub shutdown: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Complete,
    Revoked,
    Deadline,
    Idle,
    QuotaLocalToTunnel,
    QuotaTunnelToLocal,
    LocalConnect(io::ErrorKind),
    LocalRead(io::ErrorKind),
    LocalWrite(io::ErrorKind),
    TunnelRead(io::ErrorKind),
    TunnelWrite(io::ErrorKind),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Report {
    pub fence: Fence,
    pub link: u64,
    pub channel_evidence: Digest,
    pub side: Side,
    pub local_to_tunnel: Direction,
    pub tunnel_to_local: Direction,
    pub elapsed_ms: u64,
    pub end: End,
}
impl Report {
    /// Plaintext payload at relay boundaries, not wire bytes or cleanup.
    pub fn coordinator_payload(&self) -> Option<(u64, u64)> {
        (self.side == Side::Coordinator)
            .then_some((self.local_to_tunnel.written, self.tunnel_to_local.written))
    }
}
/// Single-use instance. Durable uniqueness/replay protection and live ACL,
/// TLS identity, grant revocation and exact stream binding belong to issuer.
/// No Clone, resume, renewal or migration. Sender drop fails closed.
/// All participant-clock inputs use host monotonic milliseconds.
pub struct Permit {
    binding: Binding,
    channel: ReviewedChannel,
    limits: Limits,
    deadline: Instant,
    issued: Instant,
    revocation: oneshot::Receiver<()>,
    _budget: Option<BudgetLease>,
    rate: Option<RateLimits>,
    #[cfg(feature = "rpc-mtls")]
    _session: Option<crate::rpc_sessions::SessionLease>,
}
impl Permit {
    /// Non-payload liveness gate for the owned tunnel. A delivered or
    /// closed revocation channel is terminal, even if observed before pump.
    #[cfg(feature = "rpc-mtls")]
    pub(crate) fn check_live(&mut self) -> Result<(), Error> {
        if Instant::now() >= self.deadline { return Err(Error::Expired); }
        match self.revocation.try_recv() {
            Err(oneshot::error::TryRecvError::Empty) => Ok(()),
            _ => Err(Error::Binding),
        }
    }

    pub fn review(
        participant: Participant,
        binding: Binding,
        channel: ReviewedChannel,
        limits: Limits,
        now_ms: u64,
        revocation: oneshot::Receiver<()>,
    ) -> Result<Self, Error> {
        limits.validate()?;
        let f = binding.fence;
        if f.run.incarnation == 0
            || f.run.job == 0
            || f.node == 0
            || f.peer_epoch == 0
            || f.generation == 0
            || participant.fence != f
            || participant.reservation != binding.reservation
            || participant.data != Some(binding.data)
            || channel.fence != f
            || channel.reservation != binding.reservation
            || channel.data != binding.data
            || channel.peer != binding.peer
            || channel.side != binding.side
            || binding.data.link == 0
            || ![
                binding.reservation,
                binding.data.grant,
                binding.data.route_evidence,
                binding.data.isolation_review,
                binding.peer,
                channel.channel_evidence,
                channel.isolation_evidence,
            ]
            .into_iter()
            .all(valid)
        {
            return Err(Error::Binding);
        }
        if !loopback(binding.local) {
            return Err(Error::Endpoint);
        }
        let remaining = participant
            .expires_at
            .checked_sub(now_ms)
            .filter(|n| *n > 0)
            .ok_or(Error::Expired)?;
        let issued = Instant::now();
        let deadline = issued + Duration::from_millis(remaining.min(limits.duration_ms));
        Ok(Self {
            binding,
            channel,
            limits,
            deadline,
            issued,
            revocation,
            _budget: None,
            rate: None,
            #[cfg(feature = "rpc-mtls")]
            _session: None,
        })
    }
    /// Budgeted admission for a host-reviewed non-TLS stream.
    pub fn review_budgeted(
        participant: Participant,
        binding: Binding,
        channel: ReviewedChannel,
        limits: Limits,
        now_ms: u64,
        revocation: oneshot::Receiver<()>,
        budget: &Budget,
    ) -> Result<Self, Error> {
        let lease = budget.reserve(limits)?;
        let mut permit = Self::review(participant, binding, channel, limits, now_ms, revocation)?;
        permit._budget = Some(lease);
        Ok(permit)
    }

    /// Apply a host-selected payload cap to this one-shot permit.
    /// No implicit profile or nominal link speed becomes a cap.
    pub fn with_rate_limits(mut self, rate: RateLimits) -> Result<Self, Error> {
        rate.validate(self.limits)?;
        self.rate = Some(rate);
        Ok(self)
    }

    #[cfg(feature = "rpc-mtls")]
    pub(crate) fn with_budget(mut self, lease: Option<BudgetLease>) -> Self {
        self._budget = lease;
        self
    }

    #[cfg(feature = "rpc-mtls")]
    pub(crate) fn with_session(mut self, lease: Option<crate::rpc_sessions::SessionLease>) -> Self {
        self._session = lease;
        self
    }

    #[cfg(feature = "rpc-mtls")]
    pub(crate) fn restrict_deadline(mut self, deadline: Instant) -> Self {
        self.deadline = self.deadline.min(deadline);
        self
    }
    fn report(&self, end: End, local_to_tunnel: Direction, tunnel_to_local: Direction) -> Report {
        Report {
            fence: self.binding.fence,
            link: self.binding.data.link,
            channel_evidence: self.channel.channel_evidence,
            side: self.binding.side,
            local_to_tunnel,
            tunnel_to_local,
            elapsed_ms: u64::try_from(self.issued.elapsed().as_millis()).unwrap_or(u64::MAX),
            end,
        }
    }
    /// Exact reviewed local RPC address only. The host must independently
    /// prove process ownership, isolate RPC and authenticate the tunnel.
    pub async fn worker<T: AsyncRead + AsyncWrite + Unpin>(
        mut self,
        tunnel: T,
    ) -> Result<Report, Error> {
        if self.binding.side != Side::Worker {
            return Err(Error::Binding);
        }
        let result = tokio::select! {
            biased;
            _=&mut self.revocation=>Err(End::Revoked),
            _=time::sleep_until(self.deadline)=>Err(End::Deadline),
            r=TcpStream::connect(self.binding.local)=>r.map_err(|e|End::LocalConnect(e.kind())),
        };
        match result {
            Ok(local) => {
                if local.peer_addr().ok() != Some(self.binding.local)
                    || !local.local_addr().is_ok_and(|a| a.ip().is_loopback())
                {
                    return Err(Error::Endpoint);
                }
                Ok(self.pump(local, tunnel).await)
            }
            Err(end) => Ok(self.report(end, Direction::default(), Direction::default())),
        }
    }
    /// Socket from external authorized loopback-only listener.
    /// This module never opens a listener or validates a TLS certificate.
    pub async fn coordinator<T: AsyncRead + AsyncWrite + Unpin>(
        self,
        local: TcpStream,
        tunnel: T,
    ) -> Result<Report, Error> {
        if self.binding.side != Side::Coordinator {
            return Err(Error::Binding);
        }
        if local.local_addr().ok() != Some(self.binding.local)
            || !local.peer_addr().is_ok_and(|a| a.ip().is_loopback())
        {
            return Err(Error::Endpoint);
        }
        Ok(self.pump(local, tunnel).await)
    }
    async fn pump<L: AsyncRead + AsyncWrite + Unpin, T: AsyncRead + AsyncWrite + Unpin>(
        mut self,
        local: L,
        tunnel: T,
    ) -> Report {
        let forward = Mutex::new(Direction::default());
        let reverse = Mutex::new(Direction::default());
        let activity = Mutex::new(Instant::now());
        let limits = self.limits;
        let idle = Duration::from_millis(limits.idle_ms);
        let forward_rate = self.rate.map(|rate| rate.local_to_tunnel_bps);
        let reverse_rate = self.rate.map(|rate| rate.tunnel_to_local_bps);
        let (lr, lw) = aio::split(local);
        let (tr, tw) = aio::split(tunnel);
        let end = tokio::select! {
            biased;
            _=&mut self.revocation=>End::Revoked,
            _=time::sleep_until(self.deadline)=>End::Deadline,
            _=idle_watch(&activity,idle)=>End::Idle,
            result=async{
                tokio::try_join!(
                    transfer(lr,tw,limits.local_to_tunnel,limits.buffer_bytes,&forward,&activity,(true,forward_rate)),
                    transfer(tr,lw,limits.tunnel_to_local,limits.buffer_bytes,&reverse,&activity,(false,reverse_rate)),
                ).map(|_|())
            }=>match result{Ok(())=>End::Complete,Err(e)=>e}
        };
        // Owned stream halves are dropped on return. No proof of close-notify,
        // peer/process death or reservation release.
        self.report(end, read_state(&forward), read_state(&reverse))
    }
}
fn read_state<T: Copy>(m: &Mutex<T>) -> T {
    *m.lock().unwrap_or_else(|e| e.into_inner())
}
fn set_state<T>(m: &Mutex<T>, value: T) {
    *m.lock().unwrap_or_else(|e| e.into_inner()) = value;
}
async fn idle_watch(activity: &Mutex<Instant>, idle: Duration) {
    loop {
        time::sleep_until(read_state(activity) + idle).await;
        if Instant::now() >= read_state(activity) + idle {
            return;
        }
    }
}
fn read_error(forward: bool, e: io::Error) -> End {
    if forward {
        End::LocalRead(e.kind())
    } else {
        End::TunnelRead(e.kind())
    }
}
fn write_error(forward: bool, e: io::Error) -> End {
    if forward {
        End::TunnelWrite(e.kind())
    } else {
        End::LocalWrite(e.kind())
    }
}
fn quota(forward: bool) -> End {
    if forward {
        End::QuotaLocalToTunnel
    } else {
        End::QuotaTunnelToLocal
    }
}
/// Bounded buffer, backpressure, no payload logging/interpretation/replay.
/// EOF half-closes destination; opposite direction continues. At exact
/// limit probe one extra byte (never forwarded), then reject if not EOF.
async fn transfer<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    mut reader: R,
    mut writer: W,
    limit: u64,
    buffer_bytes: usize,
    stats: &Mutex<Direction>,
    activity: &Mutex<Instant>,
    direction: (bool, Option<u64>),
) -> Result<(), End> {
    let (forward, rate) = direction;
    let mut buffer = vec![0u8; buffer_bytes];
    loop {
        let mut s = read_state(stats);
        let remaining = limit - s.read;
        let size = if remaining == 0 {
            1
        } else {
            remaining.min(buffer.len() as u64) as usize
        };
        let n = reader
            .read(&mut buffer[..size])
            .await
            .map_err(|e| read_error(forward, e))?;
        if n == 0 {
            s.eof = true;
            set_state(stats, s);
            writer
                .shutdown()
                .await
                .map_err(|e| write_error(forward, e))?;
            s.shutdown = true;
            set_state(stats, s);
            return Ok(());
        }
        s.read += n as u64;
        set_state(stats, s);
        if s.read > limit {
            return Err(quota(forward));
        }
        if let Some(rate) = rate {
            // No accumulated credit or catch-up burst after a blocked writer.
            // The outer select can cancel this wait on revoke/idle/deadline.
            time::sleep(pace_delay(n, rate)).await;
        }
        let mut offset = 0;
        while offset < n {
            let written = writer
                .write(&buffer[offset..n])
                .await
                .map_err(|e| write_error(forward, e))?;
            if written == 0 {
                return Err(write_error(
                    forward,
                    io::Error::from(io::ErrorKind::WriteZero),
                ));
            }
            offset += written;
            s.written += written as u64;
            set_state(stats, s);
            set_state(activity, Instant::now());
            // Give expiry/revocation a chance even with ready in-memory I/O.
            tokio::task::yield_now().await;
        }
        // TLS AsyncWrite may accept data into its own buffer. Flush each
        // bounded chunk before waiting for more input (request/response).
        writer.flush().await.map_err(|e| write_error(forward, e))?;
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::rpc_supervisor::RunId;
    use tokio::io::duplex;
    fn setup() -> (Participant, Binding, ReviewedChannel, Limits) {
        let fence = Fence {
            run: RunId {
                incarnation: 1,
                job: 2,
            },
            node: 3,
            peer_epoch: 4,
            generation: 5,
        };
        let data = DataGrant {
            link: 6,
            route_evidence: [1; 32],
            grant: [2; 32],
            isolation_review: [3; 32],
        };
        let p = Participant {
            fence,
            reservation: [4; 32],
            expires_at: 10_000,
            data: Some(data),
        };
        let b = Binding {
            fence,
            reservation: p.reservation,
            data,
            peer: [5; 32],
            side: Side::Coordinator,
            local: "127.0.0.1:23456".parse().unwrap(),
        };
        let c = ReviewedChannel {
            fence,
            reservation: p.reservation,
            data,
            peer: b.peer,
            channel_evidence: [6; 32],
            isolation_evidence: [7; 32],
            side: b.side,
        };
        let l = Limits {
            local_to_tunnel: 32,
            tunnel_to_local: 32,
            buffer_bytes: 4,
            idle_ms: 1000,
            duration_ms: 2000,
        };
        (p, b, c, l)
    }
    fn permit(limits: Limits) -> (Permit, oneshot::Sender<()>) {
        let (p, b, c, _) = setup();
        let (tx, rx) = oneshot::channel();
        (Permit::review(p, b, c, limits, 1, rx).unwrap(), tx)
    }
    #[test]
    fn exact_fence_and_peer_required() {
        let (p, b, c, l) = setup();
        let (_, rx) = oneshot::channel();
        let mut bad = c;
        bad.peer = [99; 32];
        assert!(matches!(
            Permit::review(p, b, bad, l, 1, rx),
            Err(Error::Binding)
        ));
        let (_, rx) = oneshot::channel();
        let mut bad = c;
        bad.fence.generation += 1;
        assert!(matches!(
            Permit::review(p, b, bad, l, 1, rx),
            Err(Error::Binding)
        ));
    }
    #[test]
    fn wrong_grant_or_scope_rejected() {
        let (p, b, c, l) = setup();
        let (_, rx) = oneshot::channel();
        let mut bad = c;
        bad.data.grant = [99; 32];
        assert!(matches!(
            Permit::review(p, b, bad, l, 1, rx),
            Err(Error::Binding)
        ));
        let (_, rx) = oneshot::channel();
        let mut bad = c;
        bad.side = Side::Worker;
        assert!(matches!(
            Permit::review(p, b, bad, l, 1, rx),
            Err(Error::Binding)
        ));
    }
    #[test]
    fn endpoint_loopback_and_nonprivileged_only() {
        let (p, b, c, l) = setup();
        for addr in [
            "0.0.0.0:23456",
            "192.168.1.2:23456",
            "127.0.0.1:80",
            "[::]:23456",
        ] {
            let (_, rx) = oneshot::channel();
            let mut bad = b;
            bad.local = addr.parse().unwrap();
            assert!(matches!(
                Permit::review(p, bad, c, l, 1, rx),
                Err(Error::Endpoint)
            ));
        }
    }
    #[test]
    fn expiry_and_limits() {
        let (p, b, c, l) = setup();
        let (_, rx) = oneshot::channel();
        assert!(matches!(
            Permit::review(p, b, c, l, p.expires_at, rx),
            Err(Error::Expired)
        ));
        let (_, rx) = oneshot::channel();
        let mut bad = l;
        bad.buffer_bytes = MAX_BUFFER + 1;
        assert!(matches!(
            Permit::review(p, b, c, bad, 1, rx),
            Err(Error::Invalid)
        ));
    }
    #[tokio::test(flavor = "current_thread")]
    async fn full_duplex_and_half_close() {
        let (_, _, _, l) = setup();
        let (p, _revocation) = permit(l);
        let (client, local) = duplex(8);
        let (tunnel, remote) = duplex(8);
        let exchange = async {
            let (mut cr, mut cw) = aio::split(client);
            let (mut rr, mut rw) = aio::split(remote);
            let (a, b, _, _) = tokio::join!(
                async {
                    let mut b = Vec::new();
                    cr.read_to_end(&mut b).await.unwrap();
                    b
                },
                async {
                    let mut b = Vec::new();
                    rr.read_to_end(&mut b).await.unwrap();
                    b
                },
                async {
                    cw.write_all(b"request payload").await.unwrap();
                    cw.shutdown().await.unwrap();
                },
                async {
                    rw.write_all(b"response payload").await.unwrap();
                    rw.shutdown().await.unwrap();
                }
            );
            assert_eq!(a, b"response payload");
            assert_eq!(b, b"request payload");
        };
        let (r, ()) = tokio::join!(p.pump(local, tunnel), exchange);
        assert_eq!(r.end, End::Complete);
        assert_eq!(r.coordinator_payload(), Some((15, 16)));
        assert!(
            r.local_to_tunnel.eof
                && r.local_to_tunnel.shutdown
                && r.tunnel_to_local.eof
                && r.tunnel_to_local.shutdown
        );
    }
    #[tokio::test(flavor = "current_thread")]
    async fn exact_quota_allows_eof() {
        let (_, _, _, mut l) = setup();
        l.local_to_tunnel = 4;
        let (p, _revocation) = permit(l);
        let (mut client, local) = duplex(16);
        let (tunnel, mut remote) = duplex(16);
        client.write_all(b"1234").await.unwrap();
        client.shutdown().await.unwrap();
        remote.shutdown().await.unwrap();
        let r = p.pump(local, tunnel).await;
        assert_eq!(r.end, End::Complete);
        assert_eq!(r.local_to_tunnel.written, 4);
    }
    #[tokio::test(flavor = "current_thread")]
    async fn excess_not_forwarded() {
        let (_, _, _, mut l) = setup();
        l.local_to_tunnel = 4;
        let (p, _revocation) = permit(l);
        let (mut client, local) = duplex(16);
        let (tunnel, mut remote) = duplex(16);
        client.write_all(b"12345").await.unwrap();
        let r = p.pump(local, tunnel).await;
        let mut data = Vec::new();
        remote.read_to_end(&mut data).await.unwrap();
        assert_eq!(r.end, End::QuotaLocalToTunnel);
        assert_eq!(r.local_to_tunnel.read, 5);
        assert_eq!(r.local_to_tunnel.written, 4);
        assert_eq!(data, b"1234");
    }
    #[tokio::test(flavor = "current_thread")]
    async fn reverse_quota_independent() {
        let (_, _, _, mut l) = setup();
        l.tunnel_to_local = 2;
        let (p, _revocation) = permit(l);
        let (mut client, local) = duplex(16);
        let (tunnel, mut remote) = duplex(16);
        remote.write_all(b"xyz").await.unwrap();
        let r = p.pump(local, tunnel).await;
        let mut data = Vec::new();
        client.read_to_end(&mut data).await.unwrap();
        assert_eq!(r.end, End::QuotaTunnelToLocal);
        assert_eq!(r.tunnel_to_local.read, 3);
        assert_eq!(data, b"xy");
    }
    #[tokio::test(flavor = "current_thread")]
    async fn revoke_before_any_transfer() {
        let (_, _, _, l) = setup();
        let (p, tx) = permit(l);
        let (mut client, local) = duplex(16);
        let (tunnel, _remote) = duplex(16);
        client.write_all(b"payload").await.unwrap();
        tx.send(()).unwrap();
        let r = p.pump(local, tunnel).await;
        assert_eq!(r.end, End::Revoked);
        assert_eq!(r.local_to_tunnel.read, 0);
    }
    #[tokio::test(flavor = "current_thread")]
    async fn issuer_drop_fails_closed() {
        let (_, _, _, l) = setup();
        let (p, tx) = permit(l);
        let (_client, local) = duplex(16);
        let (tunnel, _remote) = duplex(16);
        drop(tx);
        assert_eq!(p.pump(local, tunnel).await.end, End::Revoked);
    }
    #[tokio::test(flavor = "current_thread")]
    async fn backpressure_can_be_cancelled() {
        let (_, _, _, l) = setup();
        let (p, tx) = permit(l);
        let (mut client, local) = duplex(32);
        let (tunnel, _remote) = duplex(1);
        client.write_all(b"abcdefgh").await.unwrap();
        let cancel = async {
            tokio::task::yield_now().await;
            tx.send(()).unwrap();
        };
        let (r, ()) = tokio::join!(p.pump(local, tunnel), cancel);
        assert_eq!(r.end, End::Revoked);
        assert!(r.local_to_tunnel.written <= 1);
        assert!(r.local_to_tunnel.written <= r.local_to_tunnel.read);
    }
    #[tokio::test(flavor = "current_thread")]
    async fn idle_stops_both_directions() {
        let (_, _, _, mut l) = setup();
        l.idle_ms = 10;
        l.duration_ms = 500;
        let (p, _revocation) = permit(l);
        let (_client, local) = duplex(16);
        let (tunnel, _remote) = duplex(16);
        assert_eq!(p.pump(local, tunnel).await.end, End::Idle);
    }
    #[tokio::test(flavor = "current_thread")]
    async fn expired_before_pump() {
        let (_, _, _, mut l) = setup();
        l.idle_ms = 1;
        l.duration_ms = 1;
        let (p, _revocation) = permit(l);
        let (_client, local) = duplex(16);
        let (tunnel, _remote) = duplex(16);
        time::sleep(Duration::from_millis(5)).await;
        assert_eq!(p.pump(local, tunnel).await.end, End::Deadline);
    }
    #[tokio::test(flavor = "current_thread")]
    async fn coordinator_checks_actual_socket_endpoint() {
        let (p, mut b, c, l) = setup();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let actual = listener.local_addr().unwrap();
        b.local = SocketAddr::new(
            actual.ip(),
            if actual.port() == 23456 { 23457 } else { 23456 },
        );
        let (_tx, rx) = oneshot::channel();
        let permit = Permit::review(p, b, c, l, 1, rx).unwrap();
        let _client = TcpStream::connect(actual).await.unwrap();
        let (local, _) = listener.accept().await.unwrap();
        let (tunnel, _remote) = duplex(16);
        assert_eq!(
            permit.coordinator(local, tunnel).await,
            Err(Error::Endpoint)
        );
    }
    #[tokio::test(flavor = "current_thread")]
    async fn worker_loopback_connect_and_roundtrip() {
        let (p, mut b, mut c, l) = setup();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        b.local = listener.local_addr().unwrap();
        b.side = Side::Worker;
        c.side = Side::Worker;
        let (_tx, rx) = oneshot::channel();
        let permit = Permit::review(p, b, c, l, 1, rx).unwrap();
        let (tunnel, mut remote) = duplex(32);
        let server = async {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut input = Vec::new();
            socket.read_to_end(&mut input).await.unwrap();
            assert_eq!(input, b"rpc");
            socket.write_all(b"result").await.unwrap();
            socket.shutdown().await.unwrap();
        };
        let peer = async {
            remote.write_all(b"rpc").await.unwrap();
            remote.shutdown().await.unwrap();
            let mut result = Vec::new();
            remote.read_to_end(&mut result).await.unwrap();
            assert_eq!(result, b"result");
        };
        let (r, (), ()) = tokio::join!(permit.worker(tunnel), server, peer);
        let r = r.unwrap();
        assert_eq!(r.end, End::Complete);
        assert_eq!(r.tunnel_to_local.written, 3);
        assert_eq!(r.local_to_tunnel.written, 6);
        assert_eq!(r.coordinator_payload(), None);
    }

    #[test]
    fn shared_budget_releases_on_drop_and_rejects_overcommit() {
        let limits = Limits {
            local_to_tunnel: 100,
            tunnel_to_local: 100,
            buffer_bytes: 64,
            idle_ms: 100,
            duration_ms: 200,
        };
        let budget = Budget::new(2, 192).unwrap();
        let lease = budget.reserve(limits).unwrap();
        let clone = budget.clone();
        assert_eq!(
            clone.usage().unwrap(),
            BudgetUsage {
                streams: 1,
                bytes: 128,
            }
        );
        assert!(matches!(clone.reserve(limits), Err(Error::Budget)));
        drop(lease);
        assert_eq!(
            budget.usage().unwrap(),
            BudgetUsage {
                streams: 0,
                bytes: 0,
            }
        );
        assert!(clone.reserve(limits).is_ok());
    }

    #[test]
    fn shared_budget_enforces_stream_cap_independently() {
        let limits = Limits {
            local_to_tunnel: 100,
            tunnel_to_local: 100,
            buffer_bytes: 1,
            idle_ms: 100,
            duration_ms: 200,
        };
        let budget = Budget::new(1, 1024).unwrap();
        let lease = budget.reserve(limits).unwrap();
        assert!(matches!(budget.reserve(limits), Err(Error::Budget)));
        drop(lease);
        assert!(budget.reserve(limits).is_ok());
        assert!(Budget::new(0, 10).is_err());
    }

    #[test]
    fn rate_validation_rejects_zero_and_idle_conflicts() {
        let (_, _, _, limits) = setup();
        let zero = RateLimits {
            local_to_tunnel_bps: 0,
            tunnel_to_local_bps: 100,
        };
        assert_eq!(zero.validate(limits), Err(Error::Invalid));
        let slow = RateLimits {
            local_to_tunnel_bps: 1,
            tunnel_to_local_bps: 100,
        };
        assert_eq!(slow.validate(limits), Err(Error::Invalid));
        assert_eq!(pace_delay(3, 2), Duration::from_millis(1500));
        assert_eq!(pace_delay(1, 3), Duration::from_nanos(333_333_334));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn paced_payload_preserves_bytes_and_waits_in_each_direction() {
        let (_, _, _, mut limits) = setup();
        limits.idle_ms = 1000;
        limits.duration_ms = 3000;
        let (p, _revocation) = permit(limits);
        let p = p
            .with_rate_limits(RateLimits {
                local_to_tunnel_bps: 100,
                tunnel_to_local_bps: 50,
            })
            .unwrap();
        let (mut client, local) = duplex(16);
        let (tunnel, mut remote) = duplex(16);
        client.write_all(b"abcd").await.unwrap();
        client.shutdown().await.unwrap();
        remote.write_all(b"efgh").await.unwrap();
        remote.shutdown().await.unwrap();
        let start = Instant::now();
        let report = p.pump(local, tunnel).await;
        assert_eq!(report.end, End::Complete);
        assert!(start.elapsed() >= Duration::from_millis(80));
        let mut forward = Vec::new();
        let mut reverse = Vec::new();
        remote.read_to_end(&mut forward).await.unwrap();
        client.read_to_end(&mut reverse).await.unwrap();
        assert_eq!(forward, b"abcd");
        assert_eq!(reverse, b"efgh");
        assert_eq!(report.coordinator_payload(), Some((4, 4)));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn revoke_cancels_pacing_before_forwarding() {
        let (_, _, _, mut limits) = setup();
        limits.idle_ms = 2000;
        limits.duration_ms = 3000;
        let (p, tx) = permit(limits);
        let p = p
            .with_rate_limits(RateLimits {
                local_to_tunnel_bps: 4,
                tunnel_to_local_bps: 4,
            })
            .unwrap();
        let (mut client, local) = duplex(16);
        let (tunnel, _remote) = duplex(16);
        client.write_all(b"abcd").await.unwrap();
        let cancel = async {
            tokio::task::yield_now().await;
            tx.send(()).unwrap();
        };
        let (report, ()) = tokio::join!(p.pump(local, tunnel), cancel);
        assert_eq!(report.end, End::Revoked);
        assert_eq!(report.local_to_tunnel.written, 0);
    }
}
