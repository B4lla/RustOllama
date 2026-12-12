//! Dedicated one-shot credential result transport, not RPC inference data.
//! No grants, credentials, raw provider output, listener or automatic retry.
use rustls::{ClientConfig, ServerConfig, RootCertStore, ProtocolVersion,
    client::Resumption, crypto::ring, server::{NoServerSessionStorage,
    ParsedCertificate, WebPkiClientVerifier},
    pki_types::{CertificateDer, PrivateKeyDer, ServerName}};
use sha2::{Digest, Sha256};
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpStream, time::{self, Instant}};
use tokio_rustls::{TlsAcceptor, TlsConnector};

pub mod control;
pub mod inference_stop;

pub type Hash = [u8; 32];
const ALPN: &[u8] = b"rustollama-credential-result/1";
const MAGIC: &[u8; 8] = b"ROCRSL01";
const HEADER: usize = 40;
const MAX_MS: u64 = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error { Configuration, Certificate, Pin, Route, Protocol, Expired, Io, Scope }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Action { GitClone = 1, GitFetch, GitPullRequestRead, GitPush, NativeProvider, ConnectorRead }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Status { Completed = 1, Failed, Cancelled }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResultMetadata { pub action: Action, pub status: Status }
impl ResultMetadata {
    /// Exact canonical broker projection only; no generic JSON parser.
    pub fn from_broker(payload: &[u8]) -> Result<Self, Error> {
        for (action, name) in [(Action::GitClone, "git_clone"), (Action::GitFetch, "git_fetch"),
            (Action::GitPullRequestRead, "git_pull_request_read"), (Action::GitPush, "git_push"),
            (Action::NativeProvider, "native_provider"), (Action::ConnectorRead, "connector_read")] {
            for (status, state) in [(Status::Completed, "completed"), (Status::Failed, "failed"),
                (Status::Cancelled, "cancelled")] {
                if payload == format!(r#"{{"version":1,"action":"{name}","status":"{state}"}}"#).as_bytes() {
                    return Ok(Self { action, status });
                }
            }
        }
        Err(Error::Protocol)
    }
    fn decode(b: [u8; 3]) -> Result<Self, Error> {
        if b[0] != 1 { return Err(Error::Protocol); }
        let action = match b[1] {
            1 => Action::GitClone, 2 => Action::GitFetch, 3 => Action::GitPullRequestRead,
            4 => Action::GitPush, 5 => Action::NativeProvider, 6 => Action::ConnectorRead,
            _ => return Err(Error::Protocol),
        };
        let status = match b[2] {
            1 => Status::Completed, 2 => Status::Failed, 3 => Status::Cancelled,
            _ => return Err(Error::Protocol),
        };
        Ok(Self { action, status })
    }
}

/// Supplied independently by authenticated control on both endpoints.
/// Correlation is a non-bearer digest, never an authorization or grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Binding {
    pub coordinator_pin: Hash, pub worker_pin: Hash,
    pub correlation: Hash, pub action: Action,
}
impl Binding {
    fn header(self) -> Result<[u8; HEADER], Error> {
        if self.coordinator_pin == [0; 32] || self.worker_pin == [0; 32]
            || self.correlation == [0; 32] || self.coordinator_pin == self.worker_pin {
            return Err(Error::Scope);
        }
        let mut h = Sha256::new();
        h.update(b"rustollama.credential.result.scope.v1");
        h.update(self.coordinator_pin); h.update(self.worker_pin);
        h.update(self.correlation); h.update([self.action as u8]);
        let mut out = [0; HEADER];
        out[..8].copy_from_slice(MAGIC);
        out[8..].copy_from_slice(&h.finalize());
        Ok(out)
    }
}
#[derive(Clone, Copy)]
pub struct Route { pub local: SocketAddr, pub peer: SocketAddr }
impl Route {
    fn check(self, stream: &TcpStream) -> Result<(), Error> {
        if self.local == self.peer || self.local.port() == 0 || self.peer.port() == 0
            || self.local.ip().is_unspecified() || self.peer.ip().is_unspecified()
            || self.local.ip().is_multicast() || self.peer.ip().is_multicast()
            || stream.local_addr().ok() != Some(self.local)
            || stream.peer_addr().ok() != Some(self.peer) { return Err(Error::Route); }
        Ok(())
    }
}
fn checked_chain(chain: &[CertificateDer<'static>]) -> Result<Hash, Error> {
    if chain.is_empty() || chain.len() > 8 || chain.iter().any(|c| c.is_empty() || c.len() > 65536) {
        return Err(Error::Certificate);
    }
    let parsed = ParsedCertificate::try_from(&chain[0]).map_err(|_| Error::Certificate)?;
    Ok(Sha256::digest(parsed.subject_public_key_info().as_ref()).into())
}
fn roots(ca: Vec<CertificateDer<'static>>) -> Result<RootCertStore, Error> {
    if ca.is_empty() || ca.len() > 8 { return Err(Error::Certificate); }
    let mut store = RootCertStore::empty();
    for cert in ca {
        if cert.is_empty() || cert.len() > 65536 { return Err(Error::Certificate); }
        store.add(cert).map_err(|_| Error::Certificate)?;
    }
    Ok(store)
}
fn check_tls(version: Option<ProtocolVersion>, alpn: Option<&[u8]>,
    certs: Option<&[CertificateDer<'static>]>, expected: Hash) -> Result<(), Error> {
    if version != Some(ProtocolVersion::TLSv1_3) || alpn != Some(ALPN) { return Err(Error::Protocol); }
    if checked_chain(certs.ok_or(Error::Certificate)?)? != expected { return Err(Error::Pin); }
    Ok(())
}
fn deadline(ms: u64) -> Result<Instant, Error> {
    if ms == 0 || ms > MAX_MS { return Err(Error::Configuration); }
    Ok(Instant::now() + Duration::from_millis(ms))
}
pub struct Server { config: Arc<ServerConfig>, pin: Hash }
pub struct Client { config: Arc<ClientConfig>, pin: Hash, name: ServerName<'static> }
impl Server {
    pub fn new(ca: Vec<CertificateDer<'static>>, chain: Vec<CertificateDer<'static>>,
        key: PrivateKeyDer<'static>) -> Result<Self, Error> {
        let pin = checked_chain(&chain)?;
        let provider = Arc::new(ring::default_provider());
        let verifier = WebPkiClientVerifier::builder_with_provider(Arc::new(roots(ca)?), provider.clone())
            .build().map_err(|_| Error::Configuration)?;
        let mut config = ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13]).map_err(|_| Error::Configuration)?
            .with_client_cert_verifier(verifier).with_single_cert(chain, key)
            .map_err(|_| Error::Configuration)?;
        config.alpn_protocols = vec![ALPN.to_vec()];
        config.send_tls13_tickets = 0;
        config.session_storage = Arc::new(NoServerSessionStorage {});
        config.max_early_data_size = 0;
        config.send_half_rtt_data = false;
        Ok(Self { config: Arc::new(config), pin })
    }
    pub async fn accept(&self, socket: TcpStream, route: Route, binding: Binding,
        timeout_ms: u64) -> Result<Sender, Error> {
        let expected = binding.header()?;
        route.check(&socket)?;
        if self.pin != binding.coordinator_pin { return Err(Error::Pin); }
        let until = deadline(timeout_ms)?;
        time::timeout_at(until, async {
            let mut stream = TlsAcceptor::from(self.config.clone()).accept(socket)
                .await.map_err(|_| Error::Certificate)?;
            let conn = stream.get_ref().1;
            check_tls(conn.protocol_version(), conn.alpn_protocol(), conn.peer_certificates(), binding.worker_pin)?;
            let mut header = [0; HEADER];
            stream.read_exact(&mut header).await.map_err(|_| Error::Io)?;
            if header != expected { return Err(Error::Scope); }
            Ok(Sender { stream, binding, until })
        }).await.map_err(|_| Error::Expired)?
    }
}
impl Client {
    pub fn new(ca: Vec<CertificateDer<'static>>, chain: Vec<CertificateDer<'static>>,
        key: PrivateKeyDer<'static>, name: ServerName<'static>) -> Result<Self, Error> {
        let pin = checked_chain(&chain)?;
        let mut config = ClientConfig::builder_with_provider(Arc::new(ring::default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13]).map_err(|_| Error::Configuration)?
            .with_root_certificates(roots(ca)?).with_client_auth_cert(chain, key)
            .map_err(|_| Error::Configuration)?;
        config.alpn_protocols = vec![ALPN.to_vec()];
        config.resumption = Resumption::disabled();
        config.enable_early_data = false;
        Ok(Self { config: Arc::new(config), pin, name })
    }
    /// Consumes the single-use expected binding at the caller's control fence.
    pub async fn receive(&self, socket: TcpStream, route: Route, binding: Binding,
        timeout_ms: u64) -> Result<ResultMetadata, Error> {
        let expected = binding.header()?;
        route.check(&socket)?;
        if self.pin != binding.worker_pin { return Err(Error::Pin); }
        let until = deadline(timeout_ms)?;
        time::timeout_at(until, async {
            let mut stream = TlsConnector::from(self.config.clone()).connect(self.name.clone(), socket)
                .await.map_err(|_| Error::Certificate)?;
            let conn = stream.get_ref().1;
            check_tls(conn.protocol_version(), conn.alpn_protocol(), conn.peer_certificates(), binding.coordinator_pin)?;
            stream.write_all(&expected).await.map_err(|_| Error::Io)?;
            stream.flush().await.map_err(|_| Error::Io)?;
            let mut frame = [0; HEADER + 3];
            stream.read_exact(&mut frame).await.map_err(|_| Error::Io)?;
            if frame[..HEADER] != expected { return Err(Error::Scope); }
            let result = ResultMetadata::decode([frame[HEADER], frame[HEADER + 1], frame[HEADER + 2]])?;
            if result.action != binding.action { return Err(Error::Scope); }
            let mut extra = [0; 1];
            if stream.read(&mut extra).await.map_err(|_| Error::Io)? != 0 { return Err(Error::Protocol); }
            Ok(result)
        }).await.map_err(|_| Error::Expired)?
    }
}
/// Non-cloneable authenticated channel. Send consumes it, including on error.
/// Local write success is not proof of remote delivery or acceptance.
pub struct Sender {
    stream: tokio_rustls::server::TlsStream<TcpStream>, binding: Binding, until: Instant,
}
impl Sender {
    pub fn binding(&self) -> Binding { self.binding }
    pub async fn send(mut self, result: ResultMetadata, remaining_ms: u64) -> Result<(), Error> {
        if result.action != self.binding.action { return Err(Error::Scope); }
        let until = self.until.min(deadline(remaining_ms.min(MAX_MS))?);
        if Instant::now() >= until { return Err(Error::Expired); }
        let mut frame = [0; HEADER + 3];
        frame[..HEADER].copy_from_slice(&self.binding.header()?);
        frame[HEADER..].copy_from_slice(&[1, result.action as u8, result.status as u8]);
        time::timeout_at(until, async {
            self.stream.write_all(&frame).await.map_err(|_| Error::Io)?;
            self.stream.flush().await.map_err(|_| Error::Io)?;
            self.stream.shutdown().await.map_err(|_| Error::Io)
        }).await.map_err(|_| Error::Expired)?
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_finite_projection_only() {
        let result = ResultMetadata { action: Action::GitFetch, status: Status::Completed };
        assert_eq!(ResultMetadata::from_broker(br#"{"version":1,"action":"git_fetch","status":"completed"}"#), Ok(result));
        for invalid in [br#"{"version":1,"action":"git_fetch","status":"completed","token":"x"}"#.as_slice(),
            br#"{"version":2,"action":"git_fetch","status":"completed"}"#,
            br#"{"version":1,"action":"git_fetch","status":"unknown"}"#] {
            assert_eq!(ResultMetadata::from_broker(invalid), Err(Error::Protocol));
        }
        assert_eq!(ResultMetadata::decode([1, 2, 1]), Ok(result));
        assert_eq!(ResultMetadata::decode([1, 7, 1]), Err(Error::Protocol));
    }
    #[test]
    fn binding_covers_both_pins_correlation_and_action() {
        let b = Binding { coordinator_pin: [1; 32], worker_pin: [2; 32],
            correlation: [3; 32], action: Action::GitFetch };
        assert!(b.header().is_ok());
        assert_ne!(b.header(), Binding { action: Action::GitPush, ..b }.header());
        assert_ne!(b.header(), Binding { correlation: [4; 32], ..b }.header());
        assert_ne!(b.header(), Binding { worker_pin: [5; 32], ..b }.header());
        assert_eq!(Binding { worker_pin: b.coordinator_pin, ..b }.header(), Err(Error::Scope));
    }
}
