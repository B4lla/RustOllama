//! Opt-in F19a/F20 data tunnel. Real mutual TLS, separate from control.
//! Host supplies a reviewed connected socket, dedicated private CA, credentials,
//! authorized job/grant, route and revocation. No discovery, listener, CA issuance,
//! firewall changes, durable authorization or claim of upstream RPC safety.
use crate::{
    distributed::Digest,
    rpc_inventory::{self, Observation, Query},
    rpc_relay::{
        self, Binding, Budget, BudgetLease, Limits, Permit, RateLimits, Report, ReviewedChannel, Side,
    },
    rpc_route_policy::{self, Candidate, Policy},
    rpc_sessions::{self, Registry, SessionLease},
    rpc_supervisor::{Fence, Participant},
};
use rustls::{
    ClientConfig, ProtocolVersion, RootCertStore, ServerConfig,
    client::Resumption,
    crypto::ring,
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName},
    server::{NoServerSessionStorage, ParsedCertificate, WebPkiClientVerifier},
};
use sha2::{Digest as Hash, Sha256};
use std::{collections::BTreeSet, net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpSocket, TcpStream},
    sync::oneshot,
    time::{self, Instant},
};
use tokio_rustls::{TlsAcceptor, TlsConnector, TlsStream};

const ALPN: &[u8] = b"rust-ai-rpc-data/1";
const EXPORTER: &[u8] = b"EXPORTER-rust-ai-rpc-data-channel-v1";
const MAGIC: &[u8; 8] = b"RAITLS01";
const FRAME: usize = 41;
const MAX_CERT: usize = 64 * 1024;
const MAX_CHAIN: usize = 8;
const MAX_HANDSHAKE_MS: u64 = 30_000;
const MAX_ADMISSIONS: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Config,
    Certificate,
    Pin,
    Scope,
    Endpoint,
    Used,
    Limit,
    Expired,
    Revoked,
    Handshake,
    Protocol,
    Binding,
    Io,
    Relay(rpc_relay::Error),
    Session(rpc_sessions::Error),
    Inventory(rpc_inventory::Error),
    Trust,
}
impl From<rpc_relay::Error> for Error {
    fn from(e: rpc_relay::Error) -> Self {
        Self::Relay(e)
    }
}
fn valid(d: Digest) -> bool {
    d != [0; 32]
}
fn hash(bytes: impl AsRef<[u8]>) -> Digest {
    Sha256::digest(bytes.as_ref()).into()
}
/// Identity pin is DER SubjectPublicKeyInfo, not a certificate filename,
/// self-reported device ID, public key bits alone or leaf certificate hash.
pub fn spki(cert: &CertificateDer<'_>) -> Result<Digest, Error> {
    if cert.is_empty() || cert.len() > MAX_CERT {
        return Err(Error::Certificate);
    }
    let parsed = ParsedCertificate::try_from(cert).map_err(|_| Error::Certificate)?;
    Ok(hash(parsed.subject_public_key_info().as_ref()))
}
fn checked_chain(chain: &[CertificateDer<'static>]) -> Result<Digest, Error> {
    if chain.is_empty()
        || chain.len() > MAX_CHAIN
        || chain.iter().any(|c| c.is_empty() || c.len() > MAX_CERT)
    {
        return Err(Error::Certificate);
    }
    spki(&chain[0])
}
fn roots(certs: Vec<CertificateDer<'static>>) -> Result<RootCertStore, Error> {
    if certs.is_empty()
        || certs.len() > MAX_CHAIN
        || certs.iter().any(|c| c.is_empty() || c.len() > MAX_CERT)
    {
        return Err(Error::Certificate);
    }
    let mut store = RootCertStore::empty();
    for c in certs {
        store.add(c).map_err(|_| Error::Certificate)?;
    }
    Ok(store)
}
/// Fingerprint the exact dedicated CA certificate set, independent of order.
/// The external authority must approve these DER roots; a digest is not a CA.
pub fn ca_set_digest(certs: &[CertificateDer<'static>]) -> Result<Digest, Error> {
    if certs.is_empty()
        || certs.len() > MAX_CHAIN
        || certs.iter().any(|c| c.is_empty() || c.len() > MAX_CERT)
    {
        return Err(Error::Certificate);
    }
    let mut pins: Vec<Digest> = certs.iter().map(|cert| hash(cert.as_ref())).collect();
    pins.sort_unstable();
    if pins.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(Error::Certificate);
    }
    let mut h = Sha256::new();
    h.update(b"rust-ai-rpc-ca-set-v1\0");
    for pin in pins {
        h.update(pin);
    }
    Ok(h.finalize().into())
}

/// Host-reviewed data-plane trust grant. Its evidence is supplied by the
/// authenticated authority, never inferred from a presented certificate.
/// Times are on the same monotonic clock as the participant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "rpc-journal", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "rpc-journal", serde(deny_unknown_fields))]
pub struct TrustReview {
    pub evidence: Digest,
    pub generation: u64,
    pub ca_set: Digest,
    pub local_pin: Digest,
    pub peer_pin: Digest,
    pub side: Side,
    pub peer_epoch: u64,
    pub expires_at: u64,
}

impl TrustReview {
    /// Domain-separated exact review locator; not a digest of key bytes.
    pub fn key_locator(self) -> Digest {
        let mut h = Sha256::new();
        h.update(b"rustollama.rpc.tls.key.v1\0");
        for digest in [self.evidence, self.ca_set, self.local_pin, self.peer_pin] {
            h.update(digest);
        }
        for number in [self.generation, self.peer_epoch, self.expires_at] {
            h.update(number.to_be_bytes());
        }
        h.update([if self.side == Side::Coordinator { 1 } else { 2 }]);
        h.finalize().into()
    }

    pub fn validate_request(self, request: &Request) -> Result<(), Error> {
        if self.generation == 0
            || self.peer_epoch != request.binding.fence.peer_epoch
            || self.local_pin != request.local_pin
            || self.peer_pin != request.binding.peer
            || self.side != request.binding.side
            || ![self.evidence, self.ca_set, self.local_pin, self.peer_pin]
                .into_iter().all(valid)
            || self.expires_at <= request.now_ms
        {
            return Err(Error::Trust);
        }
        Ok(())
    }
}

/// Separate data-plane credential configuration. No arbitrary TLS configs,
/// unsafe custom verifiers, ambient OS roots, key logging or early data.
/// Private keys are handed in by the host's vault; never persisted here.
pub struct Client {
    config: Arc<ClientConfig>,
    pin: Digest,
    name: ServerName<'static>,
    ca_set: Digest,
}
pub struct Server {
    config: Arc<ServerConfig>,
    pin: Digest,
    ca_set: Digest,
}
// The opt-in laboratory profile deliberately pins the existing classical
// TLS 1.3 provider. It does not claim resistance to quantum adversaries.
#[allow(deprecated)]
fn laboratory_provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(ring::default_provider())
}

impl Client {
    pub fn from_review(
        review: TrustReview, roots: Vec<Vec<u8>>, chain: Vec<Vec<u8>>,
        pkcs8: &[u8], server_name: String,
    ) -> Result<Self, Error> {
        if review.side != Side::Coordinator || pkcs8.is_empty() || pkcs8.len() > 2560 {
            return Err(Error::Trust);
        }
        let client = Self::new(
            roots.into_iter().map(CertificateDer::from).collect(),
            chain.into_iter().map(CertificateDer::from).collect(),
            PrivatePkcs8KeyDer::from(pkcs8.to_vec()).into(),
            ServerName::try_from(server_name).map_err(|_| Error::Config)?,
        )?;
        if client.pin != review.local_pin || client.ca_set != review.ca_set {
            return Err(Error::Trust);
        }
        Ok(client)
    }

    pub fn new(
        ca: Vec<CertificateDer<'static>>,
        chain: Vec<CertificateDer<'static>>,
        key: PrivateKeyDer<'static>,
        name: ServerName<'static>,
    ) -> Result<Self, Error> {
        let pin = checked_chain(&chain)?;
        let ca_set = ca_set_digest(&ca)?;
        let provider = laboratory_provider();
        let mut config = ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|_| Error::Config)?
            .with_root_certificates(roots(ca)?)
            .with_client_auth_cert(chain, key)
            .map_err(|_| Error::Config)?;
        config.alpn_protocols = vec![ALPN.to_vec()];
        config.resumption = Resumption::disabled();
        config.enable_early_data = false;
        Ok(Self {
            config: Arc::new(config),
            pin,
            name,
            ca_set,
        })
    }
}
impl Server {
    pub fn from_review(
        review: TrustReview, roots: Vec<Vec<u8>>, chain: Vec<Vec<u8>>, pkcs8: &[u8],
    ) -> Result<Self, Error> {
        if review.side != Side::Worker || pkcs8.is_empty() || pkcs8.len() > 2560 {
            return Err(Error::Trust);
        }
        let server = Self::new(
            roots.into_iter().map(CertificateDer::from).collect(),
            chain.into_iter().map(CertificateDer::from).collect(),
            PrivatePkcs8KeyDer::from(pkcs8.to_vec()).into(),
        )?;
        if server.pin != review.local_pin || server.ca_set != review.ca_set {
            return Err(Error::Trust);
        }
        Ok(server)
    }

    pub fn new(
        ca: Vec<CertificateDer<'static>>,
        chain: Vec<CertificateDer<'static>>,
        key: PrivateKeyDer<'static>,
    ) -> Result<Self, Error> {
        let pin = checked_chain(&chain)?;
        let ca_set = ca_set_digest(&ca)?;
        let provider = laboratory_provider();
        let verifier =
            WebPkiClientVerifier::builder_with_provider(Arc::new(roots(ca)?), provider.clone())
                .build()
                .map_err(|_| Error::Config)?;
        let mut config = ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|_| Error::Config)?
            .with_client_cert_verifier(verifier)
            .with_single_cert(chain, key)
            .map_err(|_| Error::Config)?;
        config.alpn_protocols = vec![ALPN.to_vec()];
        config.send_tls13_tickets = 0;
        config.max_tls13_tickets = 0;
        config.session_storage = Arc::new(NoServerSessionStorage {});
        config.max_early_data_size = 0;
        config.send_half_rtt_data = false;
        Ok(Self {
            config: Arc::new(config),
            pin,
            ca_set,
        })
    }
}
/// Exact socket addresses already selected and authorized by host. Does not
/// prove the NIC, route isolation or local process ownership. No dial/listen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Route {
    pub local: SocketAddr,
    pub peer: SocketAddr,
}
impl Route {
    fn validate(self) -> Result<(), Error> {
        if self.local.port() == 0
            || self.peer.port() == 0
            || self.local == self.peer
            || self.local.ip().is_unspecified()
            || self.peer.ip().is_unspecified()
            || self.local.ip().is_multicast()
            || self.peer.ip().is_multicast()
            || self.local.is_ipv4() != self.peer.is_ipv4()
        {
            return Err(Error::Endpoint);
        }
        Ok(())
    }
    fn check(self, socket: &TcpStream) -> Result<(), Error> {
        if socket.local_addr().ok() != Some(self.local)
            || socket.peer_addr().ok() != Some(self.peer)
        {
            return Err(Error::Endpoint);
        }
        Ok(())
    }
}
fn check_scope(p: Participant, b: Binding, local_pin: Digest) -> Result<(), Error> {
    let f = b.fence;
    if f.run.incarnation == 0
        || f.run.job == 0
        || f.node == 0
        || f.peer_epoch == 0
        || f.generation == 0
        || p.fence != f
        || p.reservation != b.reservation
        || p.data != Some(b.data)
        || b.data.link == 0
        || ![
            b.reservation,
            b.data.grant,
            b.data.route_evidence,
            b.data.isolation_review,
            b.peer,
            local_pin,
        ]
        .into_iter()
        .all(valid)
        || b.peer == local_pin
    {
        return Err(Error::Scope);
    }
    if !b.local.ip().is_loopback() || b.local.port() < 1024 {
        return Err(Error::Endpoint);
    }
    Ok(())
}
/// Both endpoints independently derive the same fixed-width digest from
/// the reviewed *worker* fence and grant and ordered coordinator/worker pins.
/// No endpoint supplies a hostname, destination port, lease or grant to use.
fn scope_digest(b: Binding, local_pin: Digest) -> Digest {
    let mut h = Sha256::new();
    h.update(b"rust-ai-rpc-data-scope-v1\0");
    let f = b.fence;
    for x in [
        f.run.incarnation,
        f.run.job,
        f.node,
        f.peer_epoch,
        f.generation,
        b.data.link,
    ] {
        h.update(x.to_be_bytes());
    }
    for d in [
        b.reservation,
        b.data.grant,
        b.data.route_evidence,
        b.data.isolation_review,
    ] {
        h.update(d);
    }
    let (coordinator, worker) = if b.side == Side::Coordinator {
        (local_pin, b.peer)
    } else {
        (b.peer, local_pin)
    };
    h.update(coordinator);
    h.update(worker);
    h.finalize().into()
}
/// In-memory anti-replay ledger for one cooperating host lifetime. Both the
/// worker fence and grant are consumed even on failed/abandoned handshake.
/// Do not construct a fresh issuer to bypass it; durable replay prevention
/// across restart/re-pair is still a host requirement. No automatic eviction.
pub struct Issuer {
    fences: BTreeSet<(u64, u64, u64, u64, u64)>,
    grants: BTreeSet<Digest>,
    max: usize,
}
fn fence_id(f: Fence) -> (u64, u64, u64, u64, u64) {
    (
        f.run.incarnation,
        f.run.job,
        f.node,
        f.peer_epoch,
        f.generation,
    )
}
pub struct Request {
    pub participant: Participant,
    pub binding: Binding,
    pub local_pin: Digest,
    pub route: Route,
    pub limits: Limits,
    pub now_ms: u64,
    pub handshake_ms: u64,
    pub isolation_evidence: Digest,
}
pub struct Admission {
    request: Request,
    scope: Digest,
    issued: Instant,
    deadline: Instant,
    handshake_deadline: Instant,
    revoke: oneshot::Receiver<()>,
    budget: Option<BudgetLease>,
    rate: Option<RateLimits>,
    session: Option<SessionLease>,
    trust: Option<TrustReview>,
}
impl Issuer {
    pub fn new(max: usize) -> Result<Self, Error> {
        if max == 0 || max > MAX_ADMISSIONS {
            return Err(Error::Limit);
        }
        Ok(Self {
            fences: BTreeSet::new(),
            grants: BTreeSet::new(),
            max,
        })
    }
    pub fn issue(
        &mut self,
        request: Request,
        revoke: oneshot::Receiver<()>,
    ) -> Result<Admission, Error> {
        check_scope(request.participant, request.binding, request.local_pin)?;
        request.route.validate()?;
        request.limits.validate()?;
        if !valid(request.isolation_evidence)
            || request.handshake_ms == 0
            || request.handshake_ms > MAX_HANDSHAKE_MS
        {
            return Err(Error::Limit);
        }
        let lease = request
            .participant
            .expires_at
            .checked_sub(request.now_ms)
            .filter(|n| *n > 0)
            .ok_or(Error::Expired)?;
        let f = fence_id(request.binding.fence);
        let g = request.binding.data.grant;
        if self.fences.contains(&f) || self.grants.contains(&g) {
            return Err(Error::Used);
        }
        if self.fences.len() >= self.max {
            return Err(Error::Limit);
        }
        let issued = Instant::now();
        let deadline = issued + Duration::from_millis(lease.min(request.limits.duration_ms));
        let handshake_deadline = deadline.min(issued + Duration::from_millis(request.handshake_ms));
        let scope = scope_digest(request.binding, request.local_pin);
        self.fences.insert(f);
        self.grants.insert(g);
        Ok(Admission {
            request,
            scope,
            issued,
            deadline,
            handshake_deadline,
            revoke,
            budget: None,
            rate: None,
            session: None,
            trust: None,
        })
    }

    /// Opt-in admission from a fresh host-reviewed route snapshot. The route
    /// evidence must bind the grant and the expected peer and exact socket IPs.
    /// Interface ownership and provenance remain the host's responsibility.
    /// Policy timestamps must share the participant clock (monotonic ms).
    pub fn issue_reviewed(
        &mut self,
        request: Request,
        revoke: oneshot::Receiver<()>,
        routes: &[Candidate],
        policy: Policy,
        selected: Candidate,
        budget: &Budget,
    ) -> Result<Admission, Error> {
        if policy.now != request.now_ms
            || selected.id != request.binding.data.link
            || selected.review != request.binding.data.route_evidence
            || selected.peer != request.binding.peer
            || selected.source != request.route.local.ip()
            || selected.destination != request.route.peer.ip()
        {
            return Err(Error::Scope);
        }
        request.limits.validate()?;
        rpc_route_policy::revalidate(routes, policy, selected).map_err(|_| Error::Scope)?;
        let remaining = selected
            .expires_at
            .checked_sub(request.now_ms)
            .filter(|n| *n > 0)
            .ok_or(Error::Expired)?;
        // Calculate the absolute route deadline before consuming the grant.
        let route_deadline = Instant::now()
            + Duration::from_millis(remaining.min(request.limits.duration_ms));
        let lease = budget.reserve(request.limits)?;
        let mut admission = self.issue(request, revoke)?;
        admission.deadline = admission.deadline.min(route_deadline);
        admission.handshake_deadline = admission.handshake_deadline.min(admission.deadline);
        admission.budget = Some(lease);
        Ok(admission)
    }

    /// Host-managed path: reserve directional payload rate and retain a
    /// revocable session until the local admission/tunnel is dropped.
    #[allow(clippy::too_many_arguments)]
    pub fn issue_managed(
        &mut self,
        request: Request,
        routes: &[Candidate],
        policy: Policy,
        selected: Candidate,
        budget: &Budget,
        registry: &Registry,
        rate: RateLimits,
    ) -> Result<Admission, Error> {
        let (lease, revoke) = registry
            .reserve(selected, request.binding.data.grant, request.limits, rate)
            .map_err(Error::Session)?;
        let mut admission = self.issue_reviewed(request, revoke, routes, policy, selected, budget)?;
        admission.rate = Some(rate);
        admission.session = Some(lease);
        Ok(admission)
    }

    /// Managed path with two matching, recent host observations of the
    /// exact TCP tuple. The host still authenticates collector provenance.
    #[allow(clippy::too_many_arguments)]
    pub fn issue_observed(
        &mut self,
        request: Request,
        routes: &[Candidate],
        policy: Policy,
        selected: Candidate,
        budget: &Budget,
        registry: &Registry,
        rate: RateLimits,
        reviewed: &Observation,
        latest: &Observation,
        max_observation_age: u64,
    ) -> Result<Admission, Error> {
        reviewed
            .revalidate(
                latest,
                selected,
                Query {
                    local: request.route.local,
                    peer: request.route.peer,
                },
                request.now_ms,
                max_observation_age,
            )
            .map_err(Error::Inventory)?;
        self.issue_managed(request, routes, policy, selected, budget, registry, rate)
    }
}
enum Credential<'a> {
    Client(&'a Client),
    Server(&'a Server),
}
impl Credential<'_> {
    fn check(&self, r: &Request) -> Result<(), Error> {
        let (pin, side) = match self {
            Self::Client(c) => (c.pin, Side::Coordinator),
            Self::Server(s) => (s.pin, Side::Worker),
        };
        if pin != r.local_pin || side != r.binding.side {
            return Err(Error::Pin);
        }
        Ok(())
    }
}
fn peer_pin(certs: Option<&[CertificateDer<'static>]>, expected: Digest) -> Result<(), Error> {
    let actual = checked_chain(certs.ok_or(Error::Certificate)?)?;
    if actual != expected {
        return Err(Error::Pin);
    }
    Ok(())
}
fn check_tls(
    version: Option<ProtocolVersion>,
    alpn: Option<&[u8]>,
    certs: Option<&[CertificateDer<'static>]>,
    expected: Digest,
) -> Result<(), Error> {
    if version != Some(ProtocolVersion::TLSv1_3) || alpn != Some(ALPN) {
        return Err(Error::Protocol);
    }
    peer_pin(certs, expected)
}
fn frame(scope: Digest, side: Side) -> [u8; FRAME] {
    let mut out = [0; FRAME];
    out[..8].copy_from_slice(MAGIC);
    out[8] = if side == Side::Coordinator { 1 } else { 2 };
    out[9..].copy_from_slice(&scope);
    out
}
fn opposite(side: Side) -> Side {
    if side == Side::Coordinator {
        Side::Worker
    } else {
        Side::Coordinator
    }
}
async fn exchange<T: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut T,
    scope: Digest,
    side: Side,
) -> Result<(), Error> {
    let mut got = [0; FRAME];
    // Coordinator sends first; worker never acknowledges unknown scope.
    if side == Side::Coordinator {
        stream
            .write_all(&frame(scope, side))
            .await
            .map_err(|_| Error::Io)?;
        stream.flush().await.map_err(|_| Error::Io)?;
        stream.read_exact(&mut got).await.map_err(|_| Error::Io)?;
        if got != frame(scope, opposite(side)) {
            return Err(Error::Binding);
        }
    } else {
        stream.read_exact(&mut got).await.map_err(|_| Error::Io)?;
        if got != frame(scope, opposite(side)) {
            return Err(Error::Binding);
        }
        stream
            .write_all(&frame(scope, side))
            .await
            .map_err(|_| Error::Io)?;
        stream.flush().await.map_err(|_| Error::Io)?;
    }
    Ok(())
}
/// Hash a connection-specific exporter with a domain label. Do not retain,
/// transmit, or log raw exporter material. Not a signed durable receipt.
fn channel_digest(exported: [u8; 32], scope: Digest) -> Digest {
    let mut h = Sha256::new();
    h.update(b"rust-ai-rpc-data-evidence-v1\0");
    h.update(scope);
    h.update(exported);
    h.finalize().into()
}
async fn handshake<T: AsyncRead + AsyncWrite + Unpin>(
    credential: Credential<'_>,
    socket: T,
    expected: Digest,
    scope: Digest,
    side: Side,
) -> Result<(TlsStream<T>, Digest), Error> {
    let (mut stream, exported) = match credential {
        Credential::Client(c) => {
            let s = TlsConnector::from(c.config.clone())
                .connect(c.name.clone(), socket)
                .await
                .map_err(|_| Error::Handshake)?;
            let conn = s.get_ref().1;
            check_tls(
                conn.protocol_version(),
                conn.alpn_protocol(),
                conn.peer_certificates(),
                expected,
            )?;
            let e = conn
                .export_keying_material([0; 32], EXPORTER, Some(&scope))
                .map_err(|_| Error::Handshake)?;
            (TlsStream::Client(s), e)
        }
        Credential::Server(s) => {
            let s = TlsAcceptor::from(s.config.clone())
                .accept(socket)
                .await
                .map_err(|_| Error::Handshake)?;
            let conn = s.get_ref().1;
            check_tls(
                conn.protocol_version(),
                conn.alpn_protocol(),
                conn.peer_certificates(),
                expected,
            )?;
            let e = conn
                .export_keying_material([0; 32], EXPORTER, Some(&scope))
                .map_err(|_| Error::Handshake)?;
            (TlsStream::Server(s), e)
        }
    };
    exchange(&mut stream, scope, side).await?;
    Ok((stream, channel_digest(exported, scope)))
}
/// Stream ownership is private. Cannot replace it with an unauthenticated
/// socket after review. Only public consumers are the exact loopback relay.
pub struct Tunnel<T = TcpStream> {
    stream: TlsStream<T>,
    permit: Permit,
    evidence: Digest,
    participant: Participant,
    binding: Binding,
    managed: bool,
}
impl Admission {
    pub fn trust_review(&self) -> Option<TrustReview> {
        self.trust
    }

    /// Bind an explicit trust review before exposing a managed admission.
    /// The original clock/deadlines are never extended.
    pub fn with_trust_review(mut self, review: TrustReview) -> Result<Self, Error> {
        review.validate_request(&self.request)?;
        if self.session.is_none() || self.trust.is_some() {
            return Err(Error::Trust);
        }
        let remaining = review.expires_at - self.request.now_ms;
        let duration = remaining.min(self.request.limits.duration_ms);
        let deadline = self.issued + Duration::from_millis(duration);
        if Instant::now() >= deadline {
            return Err(Error::Expired);
        }
        self.deadline = self.deadline.min(deadline);
        self.handshake_deadline = self.handshake_deadline.min(self.deadline);
        self.trust = Some(review);
        Ok(self)
    }

    fn check_credential(&self, credential: &Credential<'_>) -> Result<(), Error> {
        credential.check(&self.request)?;
        if let Some(review) = self.trust {
            let ca_set = match credential {
                Credential::Client(c) => c.ca_set,
                Credential::Server(s) => s.ca_set,
            };
            if ca_set != review.ca_set {
                return Err(Error::Trust);
            }
        }
        Ok(())
    }

    /// Accept exactly one connection from an externally authorized listener.
    /// No public bind, loop or retry; foreign tuple consumes the admission.
    /// Host must independently establish listener ownership and isolation.
    pub async fn accept_bound(
        mut self,
        credential: &Server,
        listener: TcpListener,
    ) -> Result<Tunnel, Error> {
        if self.session.is_none()
            || self.trust.is_none()
            || self.request.binding.side != Side::Worker
            || listener.local_addr().ok() != Some(self.request.route.local)
        {
            return Err(Error::Scope);
        }
        self.check_credential(&Credential::Server(credential))?;
        let socket = tokio::select! {
            biased;
            _ = &mut self.revoke => return Err(Error::Revoked),
            _ = time::sleep_until(self.handshake_deadline) => return Err(Error::Expired),
            result = listener.accept() => result.map_err(|_| Error::Io)?.0,
        };
        drop(listener);
        self.accept(credential, socket).await
    }

    /// Apply explicit directional payload caps to this admission. A rejected
    /// configuration does not restore the already consumed one-shot grant.
    pub fn with_rate_limits(mut self, rate: RateLimits) -> Result<Self, Error> {
        rate.validate(self.request.limits)?;
        if self.session.is_some() && self.rate != Some(rate) {
            return Err(Error::Scope);
        }
        self.rate = Some(rate);
        Ok(self)
    }

    /// Opt-in coordinator dial, only after reviewed and budgeted admission.
    /// Bind the exact source address/port and verify the actual socket tuple.
    /// Host must still enforce NIC ownership, firewall and route isolation.
    pub async fn connect_bound(mut self, credential: &Client) -> Result<Tunnel, Error> {
        if self.budget.is_none() || self.request.binding.side != Side::Coordinator {
            return Err(Error::Scope);
        }
        self.check_credential(&Credential::Client(credential))?;
        let route = self.request.route;
        let socket = tokio::select! {
            biased;
            _ = &mut self.revoke => return Err(Error::Revoked),
            _ = time::sleep_until(self.handshake_deadline) => return Err(Error::Expired),
            result = async {
                let socket = if route.local.is_ipv4() {
                    TcpSocket::new_v4()
                } else {
                    TcpSocket::new_v6()
                }.map_err(|_| Error::Io)?;
                socket.bind(route.local).map_err(|_| Error::Io)?;
                socket.connect(route.peer).await.map_err(|_| Error::Io)
            } => result?,
        };
        self.connect(credential, socket).await
    }

    async fn authenticate<T: AsyncRead + AsyncWrite + Unpin>(
        mut self,
        credential: Credential<'_>,
        socket: T,
    ) -> Result<Tunnel<T>, Error> {
        self.check_credential(&credential)?;
        let r = &self.request;
        let side = r.binding.side;
        let (stream, evidence) = tokio::select! {
            biased;
            _=&mut self.revoke=>return Err(Error::Revoked),
            _=time::sleep_until(self.handshake_deadline)=>return Err(Error::Expired),
            result=handshake(credential,socket,r.binding.peer,self.scope,side)=>result?,
        };
        if Instant::now() >= self.deadline {
            return Err(Error::Expired);
        }
        // Handshake/queue time consumes the original lease/duration budget.
        // Transfer the same revocation receiver; no gap permitting payload.
        let elapsed =
            u64::try_from(self.issued.elapsed().as_millis()).map_err(|_| Error::Expired)?;
        let now = r.now_ms.checked_add(elapsed).ok_or(Error::Expired)?;
        let reviewed = ReviewedChannel {
            fence: r.binding.fence,
            reservation: r.binding.reservation,
            data: r.binding.data,
            peer: r.binding.peer,
            channel_evidence: evidence,
            isolation_evidence: r.isolation_evidence,
            side,
        };
        let managed = self.session.is_some() && self.trust.is_some();
        let permit = Permit::review(
            r.participant,
            r.binding,
            reviewed,
            r.limits,
            now,
            self.revoke,
        )?
        .restrict_deadline(self.deadline)
        .with_budget(self.budget)
        .with_session(self.session);
        let permit = match self.rate {
            Some(rate) => permit.with_rate_limits(rate)?,
            None => permit,
        };
        Ok(Tunnel {
            stream,
            permit,
            evidence,
            participant: r.participant,
            binding: r.binding,
            managed,
        })
    }
    /// Coordinator opens TLS only on the already connected reviewed route.
    pub async fn connect(self, credential: &Client, socket: TcpStream) -> Result<Tunnel, Error> {
        self.request.route.check(&socket)?;
        self.authenticate(Credential::Client(credential), socket)
            .await
    }
    /// Worker authenticates an accepted socket supplied by authorized host.
    pub async fn accept(self, credential: &Server, socket: TcpStream) -> Result<Tunnel, Error> {
        self.request.route.check(&socket)?;
        self.authenticate(Credential::Server(credential), socket)
            .await
    }
}
impl Tunnel {
    pub fn channel_evidence(&self) -> Digest {
        self.evidence
    }
    /// A positive authenticated channel observation, not proof of payload
    /// delivery or runtime correctness. Only a managed worker admission
    /// with the exact participant, coordinator and local endpoint qualifies.
    /// The caller retains the tunnel during readiness publication.
    pub fn reviewed_worker_channel(&mut self, participant: Participant, coordinator_pin: Digest,
        local: SocketAddr) -> Result<Digest, Error> {
        if !self.managed || self.participant != participant || self.binding.side != Side::Worker
            || self.binding.peer != coordinator_pin || self.binding.local != local
        { return Err(Error::Binding); }
        self.permit.check_live().map_err(Error::Relay)?;
        Ok(self.evidence)
    }

    /// Counterpart of reviewed_worker_channel for the exact managed
    /// coordinator tunnel. The TLS exporter digest must match both peers.
    pub fn reviewed_coordinator_channel(&mut self, participant: Participant, worker_pin: Digest)
        -> Result<Digest, Error> {
        if !self.managed || self.participant != participant || self.binding.side != Side::Coordinator
            || self.binding.peer != worker_pin
        { return Err(Error::Binding); }
        self.permit.check_live().map_err(Error::Relay)?;
        Ok(self.evidence)
    }

    pub async fn worker(self) -> Result<Report, Error> {
        Ok(self.permit.worker(self.stream).await?)
    }
    pub async fn coordinator(self, local: TcpStream) -> Result<Report, Error> {
        Ok(self.permit.coordinator(local, self.stream).await?)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::rpc_supervisor::{DataGrant, RunId};
    use rcgen::{
        BasicConstraints, Certificate, CertificateParams, ExtendedKeyUsagePurpose, IsCa, KeyPair,
        KeyUsagePurpose,
    };
    use tokio::io::duplex;
    fn ca() -> (Certificate, KeyPair) {
        let key = KeyPair::generate().unwrap();
        let mut p = CertificateParams::default();
        p.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        p.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        (p.self_signed(&key).unwrap(), key)
    }
    fn leaf(
        ca: &Certificate,
        ca_key: &KeyPair,
        name: &str,
        server: bool,
    ) -> (CertificateDer<'static>, PrivateKeyDer<'static>) {
        let key = KeyPair::generate().unwrap();
        let mut p = CertificateParams::new(vec![name.to_owned()]).unwrap();
        p.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        p.extended_key_usages = vec![if server {
            ExtendedKeyUsagePurpose::ServerAuth
        } else {
            ExtendedKeyUsagePurpose::ClientAuth
        }];
        let cert = p.signed_by(&key, ca, ca_key).unwrap();
        (
            cert.der().clone(),
            PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
        )
    }
    fn credentials() -> (Client, Server) {
        let (ca, ca_key) = ca();
        let (c, ck) = leaf(&ca, &ca_key, "coordinator.test", false);
        let (s, sk) = leaf(&ca, &ca_key, "worker.test", true);
        let roots = vec![ca.der().clone()];
        (
            Client::new(
                roots.clone(),
                vec![c],
                ck,
                ServerName::try_from("worker.test").unwrap(),
            )
            .unwrap(),
            Server::new(roots, vec![s], sk).unwrap(),
        )
    }
    fn requests(c: Digest, s: Digest) -> (Request, Request) {
        let f = Fence {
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
            fence: f,
            reservation: [4; 32],
            expires_at: 10_000,
            data: Some(data),
        };
        let local = "127.0.0.1:23456".parse().unwrap();
        let peer = "127.0.0.1:23457".parse().unwrap();
        let limits = Limits {
            local_to_tunnel: 1024,
            tunnel_to_local: 1024,
            buffer_bytes: 64,
            idle_ms: 1000,
            duration_ms: 3000,
        };
        let request = |side, own, pin, route| Request {
            participant: p,
            binding: Binding {
                fence: f,
                reservation: p.reservation,
                data,
                peer: pin,
                side,
                local,
            },
            local_pin: own,
            route,
            limits,
            now_ms: 1,
            handshake_ms: 2000,
            isolation_evidence: [7; 32],
        };
        (
            request(Side::Coordinator, c, s, Route { local, peer }),
            request(
                Side::Worker,
                s,
                c,
                Route {
                    local: peer,
                    peer: local,
                },
            ),
        )
    }
    fn issue(r: Request) -> (Admission, oneshot::Sender<()>) {
        let (tx, rx) = oneshot::channel();
        (Issuer::new(4).unwrap().issue(r, rx).unwrap(), tx)
    }
    #[test]
    fn scope_symmetric_but_bound_to_grant_and_fence() {
        let (a, b) = requests([8; 32], [9; 32]);
        let digest = scope_digest(a.binding, a.local_pin);
        assert_eq!(digest, scope_digest(b.binding, b.local_pin));
        let mut binding = b.binding;
        binding.data.grant = [99; 32];
        assert_ne!(digest, scope_digest(binding, b.local_pin));
        binding = b.binding;
        binding.fence.peer_epoch += 1;
        assert_ne!(digest, scope_digest(binding, b.local_pin));
    }
    #[test]
    fn issuer_consumes_grant_and_fence_independently() {
        let mut issuer = Issuer::new(4).unwrap();
        let (a, _) = requests([8; 32], [9; 32]);
        let (_, rx) = oneshot::channel();
        let _ = issuer.issue(a, rx).unwrap();
        let (mut b, _) = requests([8; 32], [9; 32]);
        b.binding.fence.generation += 1;
        b.participant.fence = b.binding.fence;
        let (_, rx) = oneshot::channel();
        assert!(matches!(issuer.issue(b, rx), Err(Error::Used)));
        let (mut b, _) = requests([8; 32], [9; 32]);
        b.binding.data.grant = [99; 32];
        b.participant.data = Some(b.binding.data);
        let (_, rx) = oneshot::channel();
        assert!(matches!(issuer.issue(b, rx), Err(Error::Used)));
    }
    #[test]
    fn rejects_scope_endpoint_expiry_and_limits() {
        let (mut a, _) = requests([8; 32], [9; 32]);
        a.binding.peer = a.local_pin;
        let (_, rx) = oneshot::channel();
        assert!(matches!(
            Issuer::new(4).unwrap().issue(a, rx),
            Err(Error::Scope)
        ));
        let (mut a, _) = requests([8; 32], [9; 32]);
        a.binding.local = "192.168.1.1:23456".parse().unwrap();
        let (_, rx) = oneshot::channel();
        assert!(matches!(
            Issuer::new(4).unwrap().issue(a, rx),
            Err(Error::Endpoint)
        ));
        let (mut a, _) = requests([8; 32], [9; 32]);
        a.now_ms = a.participant.expires_at;
        let (_, rx) = oneshot::channel();
        assert!(matches!(
            Issuer::new(4).unwrap().issue(a, rx),
            Err(Error::Expired)
        ));
        assert!(Issuer::new(MAX_ADMISSIONS + 1).is_err());
    }
    #[test]
    fn spki_pin_is_not_leaf_hash() {
        let (ca, k) = ca();
        let (c, _) = leaf(&ca, &k, "worker.test", true);
        assert_ne!(spki(&c).unwrap(), hash(c.as_ref()));
        assert!(spki(&CertificateDer::from(vec![1, 2, 3])).is_err());
    }
    #[tokio::test(flavor = "current_thread")]
    async fn real_mutual_tls_and_connection_specific_evidence() {
        let (c, s) = credentials();
        let mut evidence = Vec::new();
        for _ in 0..2 {
            let (a, b) = requests(c.pin, s.pin);
            let (a, _ta) = issue(a);
            let (b, _tb) = issue(b);
            let (x, y) = duplex(8192);
            let (a, b) = tokio::join!(
                a.authenticate(Credential::Client(&c), x),
                b.authenticate(Credential::Server(&s), y)
            );
            let (mut a, mut b) = (a.unwrap(), b.unwrap());
            assert_eq!(a.evidence, b.evidence);
            evidence.push(a.evidence);
            a.stream.write_all(b"rpc").await.unwrap();
            a.stream.flush().await.unwrap();
            let mut data = [0; 3];
            b.stream.read_exact(&mut data).await.unwrap();
            assert_eq!(&data, b"rpc");
        }
        assert_ne!(evidence[0], evidence[1]);
    }
    #[tokio::test(flavor = "current_thread")]
    async fn wrong_server_pin_denied_before_rpc() {
        let (c, s) = credentials();
        let (mut a, b) = requests(c.pin, s.pin);
        a.binding.peer = [99; 32];
        let (a, _ta) = issue(a);
        let (b, _tb) = issue(b);
        let (x, y) = duplex(8192);
        let (a, b) = tokio::join!(
            a.authenticate(Credential::Client(&c), x),
            b.authenticate(Credential::Server(&s), y)
        );
        assert!(matches!(a, Err(Error::Pin)));
        assert!(b.is_err());
    }
    #[tokio::test(flavor = "current_thread")]
    async fn wrong_client_pin_denied() {
        let (c, s) = credentials();
        let (a, mut b) = requests(c.pin, s.pin);
        b.binding.peer = [99; 32];
        let (a, _ta) = issue(a);
        let (b, _tb) = issue(b);
        let (x, y) = duplex(8192);
        let (a, b) = tokio::join!(
            a.authenticate(Credential::Client(&c), x),
            b.authenticate(Credential::Server(&s), y)
        );
        assert!(a.is_err());
        assert!(matches!(b, Err(Error::Pin)));
    }
    #[tokio::test(flavor = "current_thread")]
    async fn different_job_scope_rejected_inside_tls() {
        let (c, s) = credentials();
        let (a, mut b) = requests(c.pin, s.pin);
        b.binding.fence.run.job += 1;
        b.participant.fence = b.binding.fence;
        let (a, _ta) = issue(a);
        let (b, _tb) = issue(b);
        let (x, y) = duplex(8192);
        let (a, b) = tokio::join!(
            a.authenticate(Credential::Client(&c), x),
            b.authenticate(Credential::Server(&s), y)
        );
        assert!(a.is_err());
        assert!(matches!(b, Err(Error::Binding)));
    }
    #[tokio::test(flavor = "current_thread")]
    async fn untrusted_ca_or_missing_client_certificate_rejected() {
        let (c, _s) = credentials();
        let (_other, s_other) = credentials();
        let (a, b) = requests(c.pin, s_other.pin);
        let (a, _ta) = issue(a);
        let (b, _tb) = issue(b);
        let (x, y) = duplex(8192);
        let (a, b) = tokio::join!(
            a.authenticate(Credential::Client(&c), x),
            b.authenticate(Credential::Server(&s_other), y)
        );
        assert!(a.is_err() && b.is_err());
        // Fresh shared CA: standard client trusts the server but has no certificate.
        let (root, key) = ca();
        let (leaf, private) = leaf(&root, &key, "worker.test", true);
        let s = Server::new(vec![root.der().clone()], vec![leaf], private).unwrap();
        let mut config = ClientConfig::builder_with_provider(laboratory_provider())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_root_certificates(roots(vec![root.der().clone()]).unwrap())
            .with_no_client_auth();
        config.alpn_protocols = vec![ALPN.to_vec()];
        let (x, y) = duplex(8192);
        let accept = async {
            let r = TlsAcceptor::from(s.config.clone()).accept(y).await;
            assert!(r.is_err());
        };
        let connect = async {
            let r = TlsConnector::from(Arc::new(config))
                .connect(ServerName::try_from("worker.test").unwrap(), x)
                .await;
            if let Ok(mut stream) = r {
                let mut buf = [0; 1];
                assert!(stream.read_exact(&mut buf).await.is_err());
            }
        };
        tokio::join!(accept, connect);
    }
    #[tokio::test(flavor = "current_thread")]
    async fn revocation_and_handshake_timeout() {
        let (c, s) = credentials();
        let (a, _) = requests(c.pin, s.pin);
        let (a, tx) = issue(a);
        let (x, _y) = duplex(8192);
        tx.send(()).unwrap();
        assert!(matches!(
            a.authenticate(Credential::Client(&c), x).await,
            Err(Error::Revoked)
        ));
        let (mut a, _) = requests(c.pin, s.pin);
        a.handshake_ms = 5;
        let (a, _tx) = issue(a);
        let (x, _y) = duplex(8192);
        assert!(matches!(
            a.authenticate(Credential::Client(&c), x).await,
            Err(Error::Expired)
        ));
    }
    #[tokio::test(flavor = "current_thread")]
    async fn wrong_route_denied_before_handshake() {
        let (c, s) = credentials();
        let (mut a, _) = requests(c.pin, s.pin);
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let socket = TcpStream::connect(l.local_addr().unwrap()).await.unwrap();
        let actual = socket.local_addr().unwrap();
        a.route.local = SocketAddr::new(
            actual.ip(),
            if actual.port() == 23456 { 23457 } else { 23456 },
        );
        let (a, _tx) = issue(a);
        assert!(matches!(a.connect(&c, socket).await, Err(Error::Endpoint)));
    }
    #[tokio::test(flavor = "current_thread")]
    async fn tls_over_tcp_and_both_loopback_relays() {
        let (c, s) = credentials();
        let (mut a, mut b) = requests(c.pin, s.pin);
        let link = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client = TcpStream::connect(link.local_addr().unwrap())
            .await
            .unwrap();
        let (server, _) = link.accept().await.unwrap();
        a.route = Route {
            local: client.local_addr().unwrap(),
            peer: client.peer_addr().unwrap(),
        };
        b.route = Route {
            local: server.local_addr().unwrap(),
            peer: server.peer_addr().unwrap(),
        };
        let coordinator = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let worker = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        a.binding.local = coordinator.local_addr().unwrap();
        b.binding.local = worker.local_addr().unwrap();
        let (a, _ta) = issue(a);
        let (b, _tb) = issue(b);
        let (a, b) = tokio::join!(a.connect(&c, client), b.accept(&s, server));
        let (a, b) = (a.unwrap(), b.unwrap());
        assert_eq!(a.channel_evidence(), b.channel_evidence());
        let mut app = TcpStream::connect(coordinator.local_addr().unwrap())
            .await
            .unwrap();
        let (local, _) = coordinator.accept().await.unwrap();
        let app_task = async {
            app.write_all(b"request").await.unwrap();
            app.shutdown().await.unwrap();
            let mut out = Vec::new();
            app.read_to_end(&mut out).await.unwrap();
            assert_eq!(out, b"reply");
        };
        let worker_task = async {
            let (mut rpc, _) = worker.accept().await.unwrap();
            let mut req = Vec::new();
            rpc.read_to_end(&mut req).await.unwrap();
            assert_eq!(req, b"request");
            rpc.write_all(b"reply").await.unwrap();
            rpc.shutdown().await.unwrap();
        };
        let (left, right, (), ()) =
            tokio::join!(a.coordinator(local), b.worker(), app_task, worker_task);
        assert_eq!(left.unwrap().end, rpc_relay::End::Complete);
        assert_eq!(right.unwrap().end, rpc_relay::End::Complete);
    }

    fn reviewed_request() -> (Request, Candidate, Policy) {
        let (mut request, _) = requests([8; 32], [9; 32]);
        request.route.local = "192.168.10.1:23456".parse().unwrap();
        request.route.peer = "192.168.10.2:23457".parse().unwrap();
        let candidate = Candidate {
            id: request.binding.data.link,
            interface: 1,
            peer: request.binding.peer,
            source: request.route.local.ip(),
            destination: request.route.peer.ip(),
            profile: rpc_route_policy::Profile::Lan,
            review: request.binding.data.route_evidence,
            measurement: [5; 32],
            observed_at: 0,
            expires_at: 500,
            outbound_bps: 1000,
            inbound_bps: 900,
            rtt_micros: 10,
            link_up: true,
            revoked: false,
        };
        let policy = Policy {
            peer: candidate.peer,
            now: request.now_ms,
            max_age: 100,
            min_bps: 100,
            max_rtt_micros: 100,
        };
        (request, candidate, policy)
    }

    #[tokio::test]
    async fn reviewed_admission_binds_route_and_holds_budget() {
        let (request, candidate, policy) = reviewed_request();
        let budget = Budget::new(1, 128).unwrap();
        let mut issuer = Issuer::new(4).unwrap();
        let (_, rx) = oneshot::channel();
        let admission = issuer
            .issue_reviewed(request, rx, &[candidate], policy, candidate, &budget)
            .unwrap();
        assert_eq!(budget.usage().unwrap().bytes, 128);
        assert!(admission.deadline <= admission.issued + Duration::from_millis(499));
        assert!(admission.handshake_deadline <= admission.deadline);
        drop(admission);
        assert_eq!(budget.usage().unwrap().bytes, 0);
    }

    #[test]
    fn reviewed_admission_rejects_substitution_without_consuming_grant() {
        let (mut request, candidate, policy) = reviewed_request();
        let budget = Budget::new(1, 128).unwrap();
        let mut issuer = Issuer::new(4).unwrap();
        request.route.peer = "192.168.10.3:23457".parse().unwrap();
        let (_, rx) = oneshot::channel();
        assert!(matches!(
            issuer.issue_reviewed(request, rx, &[candidate], policy, candidate, &budget),
            Err(Error::Scope)
        ));
        assert_eq!(budget.usage().unwrap().streams, 0);
        let (request, _, _) = reviewed_request();
        let (_, rx) = oneshot::channel();
        let revoked = Candidate {
            revoked: true,
            ..candidate
        };
        assert!(matches!(
            issuer.issue_reviewed(request, rx, &[revoked], policy, candidate, &budget),
            Err(Error::Scope)
        ));
        let (request, _, _) = reviewed_request();
        let (_, rx) = oneshot::channel();
        assert!(
            issuer
                .issue_reviewed(request, rx, &[candidate], policy, candidate, &budget)
                .is_ok()
        );
    }

    #[test]
    fn budget_failure_does_not_consume_reviewed_grant() {
        let (request, candidate, policy) = reviewed_request();
        let budget = Budget::new(1, 127).unwrap();
        let mut issuer = Issuer::new(4).unwrap();
        let (_, rx) = oneshot::channel();
        assert!(matches!(
            issuer.issue_reviewed(request, rx, &[candidate], policy, candidate, &budget),
            Err(Error::Relay(rpc_relay::Error::Budget))
        ));
        let (request, _, _) = reviewed_request();
        let budget = Budget::new(1, 128).unwrap();
        let (_, rx) = oneshot::channel();
        assert!(
            issuer
                .issue_reviewed(request, rx, &[candidate], policy, candidate, &budget)
                .is_ok()
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn bound_dial_requires_reviewed_admission() {
        let (client, server) = credentials();
        let (request, _) = requests(client.pin, server.pin);
        let (admission, _tx) = issue(request);
        assert!(matches!(
            admission.connect_bound(&client).await,
            Err(Error::Scope)
        ));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn bound_dial_is_revoked_before_socket_creation() {
        let (client, server) = credentials();
        let (mut request, mut candidate, mut policy) = reviewed_request();
        request.local_pin = client.pin;
        request.binding.peer = server.pin;
        candidate.peer = server.pin;
        policy.peer = server.pin;
        let budget = Budget::new(1, 128).unwrap();
        let mut issuer = Issuer::new(4).unwrap();
        let (tx, rx) = oneshot::channel();
        let admission = issuer
            .issue_reviewed(request, rx, &[candidate], policy, candidate, &budget)
            .unwrap();
        tx.send(()).unwrap();
        assert!(matches!(
            admission.connect_bound(&client).await,
            Err(Error::Revoked)
        ));
        assert_eq!(budget.usage().unwrap().streams, 0);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn managed_admission_revokes_and_holds_rate_until_local_drop() {
        let (client, server) = credentials();
        let (mut request, mut candidate, mut policy) = reviewed_request();
        request.local_pin = client.pin;
        request.binding.peer = server.pin;
        candidate.peer = server.pin;
        policy.peer = server.pin;
        let registry = Registry::new(rpc_sessions::InterfaceBudget {
            interface: candidate.interface,
            max_sessions: 1,
            outbound_bytes_per_sec: 1000,
            inbound_bytes_per_sec: 1000,
        })
        .unwrap();
        let budget = Budget::new(1, 128).unwrap();
        let mut issuer = Issuer::new(4).unwrap();
        let rate = RateLimits {
            local_to_tunnel_bps: 1000,
            tunnel_to_local_bps: 1000,
        };
        let admission = issuer
            .issue_managed(request, &[candidate], policy, candidate, &budget, &registry, rate)
            .unwrap();
        assert_eq!(registry.usage().unwrap().sessions, 1);
        assert_eq!(registry.revoke_peer(candidate.peer), Ok(1));
        assert_eq!(registry.usage().unwrap().revoked_pending_drop, 1);
        assert!(matches!(
            admission.connect_bound(&client).await,
            Err(Error::Revoked)
        ));
        assert_eq!(registry.usage().unwrap().sessions, 0);
        assert_eq!(budget.usage().unwrap().streams, 0);
    }

    #[test]
    fn ca_set_review_is_order_independent_and_rejects_duplicate_roots() {
        let (a, _) = ca();
        let (b, _) = ca();
        let one = a.der().clone();
        let two = b.der().clone();
        assert_eq!(
            ca_set_digest(&[one.clone(), two.clone()]),
            ca_set_digest(&[two, one.clone()])
        );
        assert_eq!(ca_set_digest(&[one.clone(), one]), Err(Error::Certificate));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn scoped_credential_rejects_wrong_ca_before_network() {
        let (client, server) = credentials();
        let (mut request, mut candidate, mut policy) = reviewed_request();
        request.local_pin = client.pin;
        request.binding.peer = server.pin;
        candidate.peer = server.pin;
        policy.peer = server.pin;
        let review = TrustReview {
            evidence: [11; 32],
            generation: 1,
            ca_set: [12; 32],
            local_pin: client.pin,
            peer_pin: server.pin,
            side: Side::Coordinator,
            peer_epoch: request.binding.fence.peer_epoch,
            expires_at: 300,
        };
        let budget = Budget::new(1, 128).unwrap();
        let registry = Registry::new(rpc_sessions::InterfaceBudget {
            interface: candidate.interface,
            max_sessions: 1,
            outbound_bytes_per_sec: 1000,
            inbound_bytes_per_sec: 1000,
        }).unwrap();
        let mut issuer = Issuer::new(4).unwrap();
        let admission = issuer.issue_managed(
            request, &[candidate], policy, candidate, &budget, &registry,
            RateLimits { local_to_tunnel_bps: 1000, tunnel_to_local_bps: 1000 },
        ).unwrap().with_trust_review(review).unwrap();
        assert!(admission.deadline <= admission.issued + Duration::from_millis(299));
        assert!(matches!(admission.connect_bound(&client).await, Err(Error::Trust)));
        assert_eq!(registry.usage().unwrap().sessions, 0);
    }

    #[test]
    fn trust_review_is_bound_to_epoch_role_and_pin() {
        let (request, _, _) = reviewed_request();
        let mut review = TrustReview {
            evidence: [11; 32],
            generation: 1,
            ca_set: [12; 32],
            local_pin: request.local_pin,
            peer_pin: request.binding.peer,
            side: request.binding.side,
            peer_epoch: request.binding.fence.peer_epoch,
            expires_at: request.now_ms + 100,
        };
        assert_eq!(review.validate_request(&request), Ok(()));
        review.peer_epoch += 1;
        assert_eq!(review.validate_request(&request), Err(Error::Trust));
        review.peer_epoch -= 1;
        review.side = Side::Worker;
        assert_eq!(review.validate_request(&request), Err(Error::Trust));
        review.side = request.binding.side;
        review.expires_at = request.now_ms;
        assert_eq!(review.validate_request(&request), Err(Error::Trust));
    }
}
