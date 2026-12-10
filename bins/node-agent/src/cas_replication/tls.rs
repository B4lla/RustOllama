//! Standard rustls mutual certificate validation plus exact SPKI pin.
//! No custom verifier, system CA fallback, raw TLS bypass or resumption.
//! Host owns certificate issuance, key custody and paired-node lifecycle.
use super::{Error, Result, ledger::GrantSpec, sha};
use rustls::{
    ClientConfig, ClientConnection, RootCertStore, ServerConfig, ServerConnection, StreamOwned,
    pki_types::{CertificateDer, PrivateKeyDer, ServerName},
    server::{ParsedCertificate, WebPkiClientVerifier},
};
use std::{
    io::{self, Read, Write},
    net::TcpStream,
    sync::Arc,
    time::{Duration, Instant},
};
const ALPN: &[u8] = b"rust-ai-cas/1";
const IDLE: Duration = Duration::from_secs(15);
fn spki(c: &CertificateDer<'_>) -> Result<String> {
    let parsed = ParsedCertificate::try_from(c).map_err(|_| Error::Tls)?;
    Ok(sha(parsed.subject_public_key_info().as_ref()))
}
pub struct TlsIdentity {
    pin: String,
    client: Arc<ClientConfig>,
    server: Arc<ServerConfig>,
}
impl TlsIdentity {
    /// Private key is supplied by the approved host, not read from a
    /// path/argument or persisted by this module. Trust exactly one CA.
    /// Both endpoint certificates must be issued for their intended roles.
    pub fn new(
        ca: CertificateDer<'static>,
        certs: Vec<CertificateDer<'static>>,
        key: PrivateKeyDer<'static>,
    ) -> Result<Self> {
        if ca.as_ref().len() > 64 * 1024
            || certs.is_empty()
            || certs.len() > 8
            || certs.iter().any(|c| c.as_ref().len() > 64 * 1024)
        {
            return Err(Error::Limit);
        }
        let pin = spki(certs.first().ok_or(Error::Tls)?)?;
        let mut roots = RootCertStore::empty();
        roots.add(ca).map_err(|_| Error::Tls)?;
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let verifier = WebPkiClientVerifier::builder_with_provider(
            Arc::new(roots.clone()),
            Arc::clone(&provider),
        )
        .build()
        .map_err(|_| Error::Tls)?;
        let mut server = ServerConfig::builder_with_provider(Arc::clone(&provider))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|_| Error::Tls)?
            .with_client_cert_verifier(verifier)
            .with_single_cert(certs.clone(), key.clone_key())
            .map_err(|_| Error::Tls)?;
        server.alpn_protocols = vec![ALPN.to_vec()];
        server.send_tls13_tickets = 0;
        server.max_early_data_size = 0;
        let mut client = ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|_| Error::Tls)?
            .with_root_certificates(roots)
            .with_client_auth_cert(certs, key)
            .map_err(|_| Error::Tls)?;
        client.alpn_protocols = vec![ALPN.to_vec()];
        client.resumption = rustls::client::Resumption::disabled();
        client.enable_early_data = false;
        Ok(Self {
            pin,
            client: Arc::new(client),
            server: Arc::new(server),
        })
    }
    pub fn spki_sha256(&self) -> &str {
        &self.pin
    }
    pub(super) fn accept(
        &self,
        socket: TcpStream,
        s: &GrantSpec,
        end: Instant,
    ) -> Result<StreamOwned<ServerConnection, DeadlineSocket>> {
        if self.pin != s.source_spki
            || socket.local_addr()?.ip() != s.source_ip
            || socket.local_addr()?.port() != s.source_port
            || socket.peer_addr()?.ip() != s.destination_ip
        {
            return Err(Error::Denied);
        }
        let mut io = DeadlineSocket::new(socket, end)?;
        let mut c = ServerConnection::new(Arc::clone(&self.server)).map_err(|_| Error::Tls)?;
        while c.is_handshaking() {
            if c.complete_io(&mut io)? == (0, 0) {
                return Err(Error::Tls);
            }
        }
        verify(
            c.peer_certificates(),
            c.alpn_protocol(),
            &s.destination_spki,
        )?;
        Ok(StreamOwned::new(c, io))
    }
    pub(super) fn connect(
        &self,
        socket: TcpStream,
        s: &GrantSpec,
        end: Instant,
    ) -> Result<StreamOwned<ClientConnection, DeadlineSocket>> {
        if self.pin != s.destination_spki
            || socket.local_addr()?.ip() != s.destination_ip
            || socket.peer_addr()?.ip() != s.source_ip
            || socket.peer_addr()?.port() != s.source_port
        {
            return Err(Error::Denied);
        }
        let mut io = DeadlineSocket::new(socket, end)?;
        // Standard server certificate validation checks the explicit IP SAN
        // as well as CA; no DNS resolution or alternate endpoint.
        let name = ServerName::IpAddress(s.source_ip.into());
        let mut c =
            ClientConnection::new(Arc::clone(&self.client), name).map_err(|_| Error::Tls)?;
        while c.is_handshaking() {
            if c.complete_io(&mut io)? == (0, 0) {
                return Err(Error::Tls);
            }
        }
        verify(c.peer_certificates(), c.alpn_protocol(), &s.source_spki)?;
        Ok(StreamOwned::new(c, io))
    }
}
fn verify(certs: Option<&[CertificateDer<'static>]>, alpn: Option<&[u8]>, pin: &str) -> Result<()> {
    if alpn != Some(ALPN) {
        return Err(Error::Denied);
    }
    let leaf = certs.and_then(|c| c.first()).ok_or(Error::Tls)?;
    if spki(leaf)? != pin {
        return Err(Error::Denied);
    }
    Ok(())
}
pub(super) struct DeadlineSocket {
    socket: TcpStream,
    end: Instant,
}
impl DeadlineSocket {
    fn new(socket: TcpStream, end: Instant) -> Result<Self> {
        socket.set_nonblocking(false)?;
        Ok(Self { socket, end })
    }
    fn timeout(&self) -> io::Result<Duration> {
        let left = self.end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "replica deadline"));
        }
        Ok(left.min(IDLE))
    }
}
impl Read for DeadlineSocket {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.socket.set_read_timeout(Some(self.timeout()?))?;
        self.socket.read(out)
    }
}
impl Write for DeadlineSocket {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.socket.set_write_timeout(Some(self.timeout()?))?;
        self.socket.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.socket.set_write_timeout(Some(self.timeout()?))?;
        self.socket.flush()
    }
}
