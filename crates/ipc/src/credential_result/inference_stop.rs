//! One-shot, stop-only control plane. Both peers independently review the
//! exact attempt. An acknowledgement is only acceptance of a stop signal.
use super::{checked_chain, deadline, Client, Error, Hash, Route, Server};
use rustls::ProtocolVersion;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time,
};
use tokio_rustls::{TlsAcceptor, TlsConnector};

const ALPN: &[u8] = b"rustollama-inference-stop/1";
const MAGIC: &[u8; 8] = b"ROSTOP01";
const FRAME: usize = 41;
const ABSENCE_ALPN: &[u8] = b"rustollama-inference-absence/1";
const EVIDENCE_SIZE: usize = 96;
const READY_ALPN: &[u8] = b"rustollama-inference-ready/1";
const READY_SIZE: usize = 128;
const READY_COMMIT_ALPN: &[u8] = b"rustollama-inference-ready-commit/1";

/// Host-reviewed readiness; authenticated origin is not protocol correctness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadyEvidence {
    pub runtime_revision: Hash,
    pub protocol_revision: Hash,
    pub process_evidence: Hash,
    pub data_ready_evidence: Option<Hash>,
}
impl ReadyEvidence {
    fn encode(self) -> Result<[u8; READY_SIZE], Error> {
        if [self.runtime_revision, self.protocol_revision, self.process_evidence].contains(&[0;32])
            || self.data_ready_evidence == Some([0;32])
        { return Err(Error::Scope); }
        let mut bytes = [0; READY_SIZE];
        bytes[..32].copy_from_slice(&self.runtime_revision);
        bytes[32..64].copy_from_slice(&self.protocol_revision);
        bytes[64..96].copy_from_slice(&self.process_evidence);
        bytes[96..].copy_from_slice(&self.data_ready_evidence.unwrap_or([0;32]));
        Ok(bytes)
    }
    fn decode(bytes: [u8; READY_SIZE]) -> Result<Self, Error> {
        let mut fields = [[0u8;32];4];
        for (field, part) in fields.iter_mut().zip(bytes.chunks_exact(32)) { field.copy_from_slice(part); }
        let result = Self { runtime_revision: fields[0], protocol_revision: fields[1],
            process_evidence: fields[2], data_ready_evidence: (fields[3] != [0;32]).then_some(fields[3]) };
        result.encode()?;
        Ok(result)
    }
}

/// Positive observations supplied by the worker's trusted host. TLS
/// authenticates the source, not the physical truth of these observations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Evidence {
    pub process_absence: Hash,
    pub data_closed: Option<Hash>,
    pub reservation_release: Hash,
}

impl Evidence {
    fn encode(self) -> Result<[u8; EVIDENCE_SIZE], Error> {
        if self.process_absence == [0; 32] || self.reservation_release == [0; 32]
            || self.data_closed == Some([0; 32])
        {
            return Err(Error::Scope);
        }
        let mut bytes = [0; EVIDENCE_SIZE];
        bytes[..32].copy_from_slice(&self.process_absence);
        bytes[32..64].copy_from_slice(&self.data_closed.unwrap_or([0; 32]));
        bytes[64..].copy_from_slice(&self.reservation_release);
        Ok(bytes)
    }

    fn decode(bytes: [u8; EVIDENCE_SIZE]) -> Result<Self, Error> {
        let mut process_absence = [0; 32];
        let mut data = [0; 32];
        let mut reservation_release = [0; 32];
        process_absence.copy_from_slice(&bytes[..32]);
        data.copy_from_slice(&bytes[32..64]);
        reservation_release.copy_from_slice(&bytes[64..]);
        let evidence = Self {
            process_absence,
            data_closed: (data != [0; 32]).then_some(data),
            reservation_release,
        };
        evidence.encode()?;
        Ok(evidence)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scope {
    pub coordinator_pin: Hash,
    pub worker_pin: Hash,
    pub node: Hash,
    pub epoch: u64,
    pub attempt: Hash,
    pub challenge: Hash,
}

impl Scope {
    fn frame(self, direction: u8) -> Result<[u8; FRAME], Error> {
        if self.epoch == 0 || self.coordinator_pin == self.worker_pin
            || [self.coordinator_pin, self.worker_pin, self.node, self.attempt, self.challenge]
                .contains(&[0; 32])
        {
            return Err(Error::Scope);
        }
        let mut h = Sha256::new();
        h.update(b"rustollama.inference.stop.scope.v1");
        for field in [self.coordinator_pin, self.worker_pin, self.node, self.attempt, self.challenge] {
            h.update(field);
        }
        h.update(self.epoch.to_be_bytes());
        h.update([direction]);
        let mut frame = [0; FRAME];
        frame[..8].copy_from_slice(MAGIC);
        frame[8] = direction;
        frame[9..].copy_from_slice(&h.finalize());
        Ok(frame)
    }
}

fn check(
    version: Option<ProtocolVersion>,
    alpn: Option<&[u8]>,
    chain: Option<&[rustls::pki_types::CertificateDer<'static>]>,
    pin: Hash,
) -> Result<(), Error> {
    if version != Some(ProtocolVersion::TLSv1_3) || alpn != Some(ALPN) {
        return Err(Error::Protocol);
    }
    if checked_chain(chain.ok_or(Error::Certificate)?)? != pin {
        return Err(Error::Pin);
    }
    Ok(())
}

impl Server {
    /// Coordinator sends only a reviewed stop scope and expects its exact ack.
    /// No successful return implies process absence or resource release.
    pub async fn send_inference_stop(
        &self, socket: TcpStream, route: Route, scope: Scope, timeout_ms: u64,
    ) -> Result<(), Error> {
        let request = scope.frame(1)?;
        let ack = scope.frame(2)?;
        route.check(&socket)?;
        if self.pin != scope.coordinator_pin { return Err(Error::Pin); }
        let until = deadline(timeout_ms)?;
        let mut config = (*self.config).clone();
        config.alpn_protocols = vec![ALPN.to_vec()];
        time::timeout_at(until, async {
            let mut stream = TlsAcceptor::from(Arc::new(config)).accept(socket)
                .await.map_err(|_| Error::Certificate)?;
            let conn = stream.get_ref().1;
            check(conn.protocol_version(), conn.alpn_protocol(), conn.peer_certificates(), scope.worker_pin)?;
            stream.write_all(&request).await.map_err(|_| Error::Io)?;
            stream.flush().await.map_err(|_| Error::Io)?;
            stream.shutdown().await.map_err(|_| Error::Io)?;
            let mut received = [0; FRAME];
            stream.read_exact(&mut received).await.map_err(|_| Error::Io)?;
            if received != ack { return Err(Error::Scope); }
            let mut extra = [0; 1];
            if stream.read(&mut extra).await.map_err(|_| Error::Io)? != 0 {
                return Err(Error::Protocol);
            }
            Ok(())
        }).await.map_err(|_| Error::Expired)?
    }
}

impl Client {
    /// Worker supplies the expected scope independently. Only after exact
    /// TLS, frame and EOF validation may the bounded local stop callback run.
    pub async fn receive_inference_stop(
        &self, socket: TcpStream, route: Route, scope: Scope, timeout_ms: u64,
        stop: impl FnOnce() -> Result<(), Error>,
    ) -> Result<(), Error> {
        let request = scope.frame(1)?;
        let ack = scope.frame(2)?;
        route.check(&socket)?;
        if self.pin != scope.worker_pin { return Err(Error::Pin); }
        let until = deadline(timeout_ms)?;
        let mut config = (*self.config).clone();
        config.alpn_protocols = vec![ALPN.to_vec()];
        time::timeout_at(until, async {
            let mut stream = TlsConnector::from(Arc::new(config)).connect(self.name.clone(), socket)
                .await.map_err(|_| Error::Certificate)?;
            let conn = stream.get_ref().1;
            check(conn.protocol_version(), conn.alpn_protocol(), conn.peer_certificates(), scope.coordinator_pin)?;
            let mut received = [0; FRAME];
            stream.read_exact(&mut received).await.map_err(|_| Error::Io)?;
            if received != request { return Err(Error::Scope); }
            let mut extra = [0; 1];
            if stream.read(&mut extra).await.map_err(|_| Error::Io)? != 0 {
                return Err(Error::Protocol);
            }
            if time::Instant::now() >= until { return Err(Error::Expired); }
            stop()?;
            stream.write_all(&ack).await.map_err(|_| Error::Io)?;
            stream.flush().await.map_err(|_| Error::Io)?;
            stream.shutdown().await.map_err(|_| Error::Io)
        }).await.map_err(|_| Error::Expired)?
    }
}

impl Server {
    /// Receive authenticated positive evidence, not a Stop acknowledgement.
    /// No persistence or physical absence is implied by a successful exchange.
    pub async fn receive_inference_absence(
        &self, socket: TcpStream, route: Route, scope: Scope, timeout_ms: u64,
    ) -> Result<Evidence, Error> {
        let request = scope.frame(3)?;
        let reply = scope.frame(4)?;
        route.check(&socket)?;
        if self.pin != scope.coordinator_pin { return Err(Error::Pin); }
        let until = deadline(timeout_ms)?;
        let mut config = (*self.config).clone();
        config.alpn_protocols = vec![ABSENCE_ALPN.to_vec()];
        time::timeout_at(until, async {
            let mut stream = TlsAcceptor::from(Arc::new(config)).accept(socket)
                .await.map_err(|_| Error::Certificate)?;
            let conn = stream.get_ref().1;
            check_absence(conn.protocol_version(), conn.alpn_protocol(), conn.peer_certificates(), scope.worker_pin)?;
            stream.write_all(&request).await.map_err(|_| Error::Io)?;
            stream.flush().await.map_err(|_| Error::Io)?;
            stream.shutdown().await.map_err(|_| Error::Io)?;
            let mut received = [0; FRAME];
            stream.read_exact(&mut received).await.map_err(|_| Error::Io)?;
            if received != reply { return Err(Error::Scope); }
            let mut bytes = [0; EVIDENCE_SIZE];
            stream.read_exact(&mut bytes).await.map_err(|_| Error::Io)?;
            let mut extra = [0; 1];
            if stream.read(&mut extra).await.map_err(|_| Error::Io)? != 0 {
                return Err(Error::Protocol);
            }
            Evidence::decode(bytes)
        }).await.map_err(|_| Error::Expired)?
    }
}

fn check_absence(
    version: Option<ProtocolVersion>, alpn: Option<&[u8]>,
    chain: Option<&[rustls::pki_types::CertificateDer<'static>]>, pin: Hash,
) -> Result<(), Error> {
    if version != Some(ProtocolVersion::TLSv1_3) || alpn != Some(ABSENCE_ALPN) {
        return Err(Error::Protocol);
    }
    if checked_chain(chain.ok_or(Error::Certificate)?)? != pin { return Err(Error::Pin); }
    Ok(())
}

impl Client {
    /// The host must independently verify all three absence conditions.
    /// A successful send is not a durable coordinator receipt.
    pub async fn send_inference_absence(
        &self, socket: TcpStream, route: Route, scope: Scope,
        evidence: Evidence, timeout_ms: u64,
    ) -> Result<(), Error> {
        let request = scope.frame(3)?;
        let reply = scope.frame(4)?;
        let bytes = evidence.encode()?;
        route.check(&socket)?;
        if self.pin != scope.worker_pin { return Err(Error::Pin); }
        let until = deadline(timeout_ms)?;
        let mut config = (*self.config).clone();
        config.alpn_protocols = vec![ABSENCE_ALPN.to_vec()];
        time::timeout_at(until, async {
            let mut stream = TlsConnector::from(Arc::new(config)).connect(self.name.clone(), socket)
                .await.map_err(|_| Error::Certificate)?;
            let conn = stream.get_ref().1;
            check_absence(conn.protocol_version(), conn.alpn_protocol(), conn.peer_certificates(), scope.coordinator_pin)?;
            let mut received = [0; FRAME];
            stream.read_exact(&mut received).await.map_err(|_| Error::Io)?;
            if received != request { return Err(Error::Scope); }
            let mut extra = [0; 1];
            if stream.read(&mut extra).await.map_err(|_| Error::Io)? != 0 {
                return Err(Error::Protocol);
            }
            if time::Instant::now() >= until { return Err(Error::Expired); }
            stream.write_all(&reply).await.map_err(|_| Error::Io)?;
            stream.write_all(&bytes).await.map_err(|_| Error::Io)?;
            stream.flush().await.map_err(|_| Error::Io)?;
            stream.shutdown().await.map_err(|_| Error::Io)
        }).await.map_err(|_| Error::Expired)?
    }
}

impl Server {
    /// Receive authenticated reviewed readiness, not a launch or Stop acknowledgement.
    /// No persistence or runtime correctness is implied by a successful exchange.
    pub async fn receive_inference_ready(
        &self, socket: TcpStream, route: Route, scope: Scope, timeout_ms: u64,
    ) -> Result<ReadyEvidence, Error> {
        let request = scope.frame(5)?;
        let reply = scope.frame(6)?;
        route.check(&socket)?;
        if self.pin != scope.coordinator_pin { return Err(Error::Pin); }
        let until = deadline(timeout_ms)?;
        let mut config = (*self.config).clone();
        config.alpn_protocols = vec![READY_ALPN.to_vec()];
        time::timeout_at(until, async {
            let mut stream = TlsAcceptor::from(Arc::new(config)).accept(socket)
                .await.map_err(|_| Error::Certificate)?;
            let conn = stream.get_ref().1;
            check_ready(conn.protocol_version(), conn.alpn_protocol(), conn.peer_certificates(), scope.worker_pin)?;
            stream.write_all(&request).await.map_err(|_| Error::Io)?;
            stream.flush().await.map_err(|_| Error::Io)?;
            stream.shutdown().await.map_err(|_| Error::Io)?;
            let mut received = [0; FRAME];
            stream.read_exact(&mut received).await.map_err(|_| Error::Io)?;
            if received != reply { return Err(Error::Scope); }
            let mut bytes = [0; READY_SIZE];
            stream.read_exact(&mut bytes).await.map_err(|_| Error::Io)?;
            let mut extra = [0; 1];
            if stream.read(&mut extra).await.map_err(|_| Error::Io)? != 0 {
                return Err(Error::Protocol);
            }
            ReadyEvidence::decode(bytes)
        }).await.map_err(|_| Error::Expired)?
    }
}

fn check_ready(
    version: Option<ProtocolVersion>, alpn: Option<&[u8]>,
    chain: Option<&[rustls::pki_types::CertificateDer<'static>]>, pin: Hash,
) -> Result<(), Error> {
    if version != Some(ProtocolVersion::TLSv1_3) || alpn != Some(READY_ALPN) {
        return Err(Error::Protocol);
    }
    if checked_chain(chain.ok_or(Error::Certificate)?)? != pin { return Err(Error::Pin); }
    Ok(())
}

impl Client {
    /// The host must independently verify runtime, protocol and data readiness.
    /// A successful send is not a durable coordinator receipt.
    pub async fn send_inference_ready(
        &self, socket: TcpStream, route: Route, scope: Scope,
        evidence: ReadyEvidence, timeout_ms: u64,
    ) -> Result<(), Error> {
        let request = scope.frame(5)?;
        let reply = scope.frame(6)?;
        let bytes = evidence.encode()?;
        route.check(&socket)?;
        if self.pin != scope.worker_pin { return Err(Error::Pin); }
        let until = deadline(timeout_ms)?;
        let mut config = (*self.config).clone();
        config.alpn_protocols = vec![READY_ALPN.to_vec()];
        time::timeout_at(until, async {
            let mut stream = TlsConnector::from(Arc::new(config)).connect(self.name.clone(), socket)
                .await.map_err(|_| Error::Certificate)?;
            let conn = stream.get_ref().1;
            check_ready(conn.protocol_version(), conn.alpn_protocol(), conn.peer_certificates(), scope.coordinator_pin)?;
            let mut received = [0; FRAME];
            stream.read_exact(&mut received).await.map_err(|_| Error::Io)?;
            if received != request { return Err(Error::Scope); }
            let mut extra = [0; 1];
            if stream.read(&mut extra).await.map_err(|_| Error::Io)? != 0 {
                return Err(Error::Protocol);
            }
            if time::Instant::now() >= until { return Err(Error::Expired); }
            stream.write_all(&reply).await.map_err(|_| Error::Io)?;
            stream.write_all(&bytes).await.map_err(|_| Error::Io)?;
            stream.flush().await.map_err(|_| Error::Io)?;
            stream.shutdown().await.map_err(|_| Error::Io)
        }).await.map_err(|_| Error::Expired)?
    }
}

/// The confirmation commits to the complete Ready payload and the exact
/// attempt/challenge. Different data-channel evidence cannot reuse it.
fn committed_frame(scope: Scope, evidence: ReadyEvidence) -> Result<[u8; FRAME], Error> {
    let mut frame = scope.frame(9)?;
    let mut h = Sha256::new();
    h.update(b"rustollama.inference.ready.committed.v1");
    h.update(frame);
    h.update(evidence.encode()?);
    frame[9..].copy_from_slice(&h.finalize());
    Ok(frame)
}
fn check_ready_commit(
    version: Option<ProtocolVersion>, alpn: Option<&[u8]>,
    chain: Option<&[rustls::pki_types::CertificateDer<'static>]>, pin: Hash,
) -> Result<(), Error> {
    if version != Some(ProtocolVersion::TLSv1_3) || alpn != Some(READY_COMMIT_ALPN) {
        return Err(Error::Protocol);
    }
    if checked_chain(chain.ok_or(Error::Certificate)?)? != pin { return Err(Error::Pin); }
    Ok(())
}

impl Server {
    /// The synchronous trusted callback must persist and recheck Ready
    /// before returning success. A rejected or ambiguous commit emits no
    /// positive acknowledgement. A failed ACK does not undo a commit.
    pub async fn commit_inference_ready(
        &self, socket: TcpStream, route: Route, scope: Scope, timeout_ms: u64,
        commit: impl FnOnce(ReadyEvidence) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let request = scope.frame(7)?;
        let reply = scope.frame(8)?;
        route.check(&socket)?;
        if self.pin != scope.coordinator_pin { return Err(Error::Pin); }
        let until = deadline(timeout_ms)?;
        let mut config = (*self.config).clone();
        config.alpn_protocols = vec![READY_COMMIT_ALPN.to_vec()];
        time::timeout_at(until, async {
            let mut stream = TlsAcceptor::from(Arc::new(config)).accept(socket)
                .await.map_err(|_| Error::Certificate)?;
            let conn = stream.get_ref().1;
            check_ready_commit(conn.protocol_version(), conn.alpn_protocol(), conn.peer_certificates(), scope.worker_pin)?;
            stream.write_all(&request).await.map_err(|_| Error::Io)?;
            stream.flush().await.map_err(|_| Error::Io)?;
            let mut received = [0; FRAME];
            stream.read_exact(&mut received).await.map_err(|_| Error::Io)?;
            if received != reply { return Err(Error::Scope); }
            let mut bytes = [0; READY_SIZE];
            stream.read_exact(&mut bytes).await.map_err(|_| Error::Io)?;
            let mut extra = [0;1];
            if stream.read(&mut extra).await.map_err(|_| Error::Io)? != 0 { return Err(Error::Protocol); }
            let evidence = ReadyEvidence::decode(bytes)?;
            if time::Instant::now() >= until { return Err(Error::Expired); }
            commit(evidence)?;
            // Sync filesystem work is not preemptible by timeout.
            if time::Instant::now() >= until { return Err(Error::Expired); }
            stream.write_all(&committed_frame(scope, evidence)?).await.map_err(|_| Error::Io)?;
            stream.flush().await.map_err(|_| Error::Io)?;
            stream.shutdown().await.map_err(|_| Error::Io)
        }).await.map_err(|_| Error::Expired)?
    }
}
impl Client {
    /// Success requires the exact authenticated post-commit frame and EOF,
    /// not merely a successful local write. No automatic replay.
    pub async fn publish_committed_inference_ready(
        &self, socket: TcpStream, route: Route, scope: Scope,
        evidence: ReadyEvidence, timeout_ms: u64,
    ) -> Result<(), Error> {
        let request = scope.frame(7)?;
        let reply = scope.frame(8)?;
        let ack = committed_frame(scope, evidence)?;
        let bytes = evidence.encode()?;
        route.check(&socket)?;
        if self.pin != scope.worker_pin { return Err(Error::Pin); }
        let until = deadline(timeout_ms)?;
        let mut config = (*self.config).clone();
        config.alpn_protocols = vec![READY_COMMIT_ALPN.to_vec()];
        time::timeout_at(until, async {
            let mut stream = TlsConnector::from(Arc::new(config)).connect(self.name.clone(), socket)
                .await.map_err(|_| Error::Certificate)?;
            let conn = stream.get_ref().1;
            check_ready_commit(conn.protocol_version(), conn.alpn_protocol(), conn.peer_certificates(), scope.coordinator_pin)?;
            let mut received = [0; FRAME];
            stream.read_exact(&mut received).await.map_err(|_| Error::Io)?;
            if received != request { return Err(Error::Scope); }
            stream.write_all(&reply).await.map_err(|_| Error::Io)?;
            stream.write_all(&bytes).await.map_err(|_| Error::Io)?;
            stream.flush().await.map_err(|_| Error::Io)?;
            stream.shutdown().await.map_err(|_| Error::Io)?;
            stream.read_exact(&mut received).await.map_err(|_| Error::Io)?;
            if received != ack { return Err(Error::Scope); }
            let mut extra = [0;1];
            if stream.read(&mut extra).await.map_err(|_| Error::Io)? != 0 { return Err(Error::Protocol); }
            if time::Instant::now() >= until { return Err(Error::Expired); }
            Ok(())
        }).await.map_err(|_| Error::Expired)?
    }
}

/// Only these operations can be offered. No Start, executable, arguments,
/// reservation mutation or arbitrary RPC payload is carried.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum OfferPurpose { Stop = 1, Ready = 2, Absence = 3 }

const OFFER_ALPN: &[u8] = b"rustollama-inference-offer/1";
const OFFER_SIZE: usize = 41;

/// Independently known local identity and attempt, without the challenge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OfferTarget {
    pub coordinator_pin: Hash,
    pub worker_pin: Hash,
    pub node: Hash,
    pub epoch: u64,
    pub attempt: Hash,
    pub purpose: OfferPurpose,
}
impl OfferTarget {
    pub fn scope(self, challenge: Hash) -> Scope {
        Scope { coordinator_pin: self.coordinator_pin, worker_pin: self.worker_pin,
            node: self.node, epoch: self.epoch, attempt: self.attempt, challenge }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Offer {
    pub target: OfferTarget,
    pub challenge: Hash,
    pub ttl_ms: u64,
}
impl Offer {
    pub fn scope(self) -> Scope { self.target.scope(self.challenge) }
    fn payload(self) -> Result<[u8; OFFER_SIZE], Error> {
        self.scope().frame(10)?;
        if self.ttl_ms == 0 || self.ttl_ms > 10_000 { return Err(Error::Scope); }
        let mut bytes = [0; OFFER_SIZE];
        bytes[0] = self.target.purpose as u8;
        bytes[1..9].copy_from_slice(&self.ttl_ms.to_be_bytes());
        bytes[9..].copy_from_slice(&self.challenge);
        Ok(bytes)
    }
    fn decode(target: OfferTarget, bytes: [u8; OFFER_SIZE]) -> Result<Self, Error> {
        if bytes[0] != target.purpose as u8 { return Err(Error::Scope); }
        let mut ttl = [0;8]; ttl.copy_from_slice(&bytes[1..9]);
        let mut challenge = [0;32]; challenge.copy_from_slice(&bytes[9..]);
        let offer = Self { target, challenge, ttl_ms: u64::from_be_bytes(ttl) };
        offer.payload()?;
        Ok(offer)
    }
    fn frame(self, direction: u8) -> Result<[u8; FRAME], Error> {
        let mut frame = self.scope().frame(direction)?;
        let mut h = Sha256::new();
        h.update(b"rustollama.inference.offer.v1");
        h.update(frame);
        h.update(self.payload()?);
        frame[9..].copy_from_slice(&h.finalize());
        Ok(frame)
    }
}
fn check_offer(version: Option<ProtocolVersion>, alpn: Option<&[u8]>,
    chain: Option<&[rustls::pki_types::CertificateDer<'static>]>, pin: Hash) -> Result<(), Error> {
    if version != Some(ProtocolVersion::TLSv1_3) || alpn != Some(OFFER_ALPN) {
        return Err(Error::Protocol);
    }
    if checked_chain(chain.ok_or(Error::Certificate)?)? != pin { return Err(Error::Pin); }
    Ok(())
}
impl Server {
    /// Deliver only a locally authorized, pre-reserved challenge. The
    /// receipt acknowledges worker acceptance of the offer, not execution.
    pub async fn send_inference_offer(&self, socket: TcpStream, route: Route, offer: Offer,
        timeout_ms: u64) -> Result<(), Error> {
        let payload = offer.payload()?;
        let frame = offer.frame(10)?;
        let expected = offer.frame(11)?;
        route.check(&socket)?;
        if self.pin != offer.target.coordinator_pin { return Err(Error::Pin); }
        let until = deadline(timeout_ms.min(offer.ttl_ms))?;
        let mut config = (*self.config).clone();
        config.alpn_protocols = vec![OFFER_ALPN.to_vec()];
        time::timeout_at(until, async {
            let mut stream = TlsAcceptor::from(Arc::new(config)).accept(socket)
                .await.map_err(|_| Error::Certificate)?;
            let conn = stream.get_ref().1;
            check_offer(conn.protocol_version(), conn.alpn_protocol(), conn.peer_certificates(), offer.target.worker_pin)?;
            stream.write_all(&payload).await.map_err(|_| Error::Io)?;
            stream.write_all(&frame).await.map_err(|_| Error::Io)?;
            stream.flush().await.map_err(|_| Error::Io)?;
            stream.shutdown().await.map_err(|_| Error::Io)?;
            let mut ack = [0; FRAME];
            stream.read_exact(&mut ack).await.map_err(|_| Error::Io)?;
            if ack != expected { return Err(Error::Scope); }
            let mut extra = [0;1];
            if stream.read(&mut extra).await.map_err(|_| Error::Io)? != 0 { return Err(Error::Protocol); }
            Ok(())
        }).await.map_err(|_| Error::Expired)?
    }
}
impl Client {
    /// Worker chooses the expected attempt and purpose from its local
    /// owner, NOT from the wire. Persist the challenge in the callback
    /// before acknowledging; a failed/ambiguous ACK is not permission
    /// to replay. No unsolicited messages or commands.
    pub async fn receive_inference_offer(&self, socket: TcpStream, route: Route, target: OfferTarget,
        timeout_ms: u64, accept: impl FnOnce(Offer) -> Result<(), Error>) -> Result<Offer, Error> {
        route.check(&socket)?;
        if self.pin != target.worker_pin { return Err(Error::Pin); }
        let until = deadline(timeout_ms)?;
        let mut config = (*self.config).clone();
        config.alpn_protocols = vec![OFFER_ALPN.to_vec()];
        time::timeout_at(until, async {
            let mut stream = TlsConnector::from(Arc::new(config)).connect(self.name.clone(), socket)
                .await.map_err(|_| Error::Certificate)?;
            let conn = stream.get_ref().1;
            check_offer(conn.protocol_version(), conn.alpn_protocol(), conn.peer_certificates(), target.coordinator_pin)?;
            let mut payload = [0; OFFER_SIZE];
            stream.read_exact(&mut payload).await.map_err(|_| Error::Io)?;
            let offer = Offer::decode(target, payload)?;
            let mut frame = [0; FRAME];
            stream.read_exact(&mut frame).await.map_err(|_| Error::Io)?;
            if frame != offer.frame(10)? { return Err(Error::Scope); }
            let mut extra = [0;1];
            if stream.read(&mut extra).await.map_err(|_| Error::Io)? != 0 { return Err(Error::Protocol); }
            if time::Instant::now() >= until { return Err(Error::Expired); }
            accept(offer)?;
            if time::Instant::now() >= until { return Err(Error::Expired); }
            stream.write_all(&offer.frame(11)?).await.map_err(|_| Error::Io)?;
            stream.flush().await.map_err(|_| Error::Io)?;
            stream.shutdown().await.map_err(|_| Error::Io)?;
            Ok(offer)
        }).await.map_err(|_| Error::Expired)?
    }
}

/// Separate execution pulse, not a pairing heartbeat, lease renewal,
/// health metric or evidence of inference progress. A new random challenge
/// and exact next sequence are chosen by the trusted coordinator.
const PULSE_ALPN: &[u8] = b"rustollama-inference-pulse/1";
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PulseTarget {
    pub coordinator_pin: Hash,
    pub worker_pin: Hash,
    pub node: Hash,
    pub epoch: u64,
    pub attempt: Hash,
}
impl PulseTarget {
    fn scope(self, challenge: Hash) -> Scope {
        Scope { coordinator_pin: self.coordinator_pin, worker_pin: self.worker_pin,
            node: self.node, epoch: self.epoch, attempt: self.attempt, challenge }
    }
}
fn pulse_frame(scope: Scope, sequence: u64, direction: u8, evidence: Hash)
    -> Result<[u8; FRAME], Error> {
    if sequence == 0 || (direction == 13 && evidence == [0;32]) { return Err(Error::Scope); }
    let mut frame = scope.frame(direction)?;
    let mut h = Sha256::new();
    h.update(b"rustollama.inference.execution-pulse.v1");
    h.update(frame);
    h.update(sequence.to_be_bytes());
    h.update(evidence);
    frame[9..].copy_from_slice(&h.finalize());
    Ok(frame)
}
fn check_pulse(version: Option<ProtocolVersion>, alpn: Option<&[u8]>,
    chain: Option<&[rustls::pki_types::CertificateDer<'static>]>, pin: Hash) -> Result<(), Error> {
    if version != Some(ProtocolVersion::TLSv1_3) || alpn != Some(PULSE_ALPN) {
        return Err(Error::Protocol);
    }
    if checked_chain(chain.ok_or(Error::Certificate)?)? != pin { return Err(Error::Pin); }
    Ok(())
}
impl Server {
    /// Fresh TLS challenge plus exact sequence. No durable acknowledgement;
    /// loss of a response is uncertainty, not permission to replay.
    pub async fn receive_execution_pulse(&self, socket: TcpStream, route: Route, scope: Scope,
        sequence: u64, timeout_ms: u64) -> Result<Hash, Error> {
        let request = pulse_frame(scope, sequence, 12, [0;32])?;
        route.check(&socket)?;
        if self.pin != scope.coordinator_pin { return Err(Error::Pin); }
        let until = deadline(timeout_ms)?;
        let mut config = (*self.config).clone();
        config.alpn_protocols = vec![PULSE_ALPN.to_vec()];
        time::timeout_at(until, async {
            let mut stream = TlsAcceptor::from(Arc::new(config)).accept(socket)
                .await.map_err(|_| Error::Certificate)?;
            let conn = stream.get_ref().1;
            check_pulse(conn.protocol_version(), conn.alpn_protocol(), conn.peer_certificates(), scope.worker_pin)?;
            stream.write_all(&scope.challenge).await.map_err(|_| Error::Io)?;
            stream.write_all(&sequence.to_be_bytes()).await.map_err(|_| Error::Io)?;
            stream.write_all(&request).await.map_err(|_| Error::Io)?;
            stream.flush().await.map_err(|_| Error::Io)?;
            stream.shutdown().await.map_err(|_| Error::Io)?;
            let mut evidence = [0;32];
            stream.read_exact(&mut evidence).await.map_err(|_| Error::Io)?;
            let mut frame = [0;FRAME];
            stream.read_exact(&mut frame).await.map_err(|_| Error::Io)?;
            if frame != pulse_frame(scope, sequence, 13, evidence)? { return Err(Error::Scope); }
            let mut extra = [0;1];
            if stream.read(&mut extra).await.map_err(|_| Error::Io)? != 0 { return Err(Error::Protocol); }
            if time::Instant::now() >= until { return Err(Error::Expired); }
            Ok(evidence)
        }).await.map_err(|_| Error::Expired)?
    }
}
impl Client {
    /// Expected identity/attempt comes from the local owner. Callback must
    /// consume the sequence and positively observe the exact live child.
    pub async fn answer_execution_pulse(&self, socket: TcpStream, route: Route, target: PulseTarget,
        timeout_ms: u64, observe: impl FnOnce(u64) -> Result<Hash, Error>) -> Result<(), Error> {
        route.check(&socket)?;
        if self.pin != target.worker_pin { return Err(Error::Pin); }
        let until = deadline(timeout_ms)?;
        let mut config = (*self.config).clone();
        config.alpn_protocols = vec![PULSE_ALPN.to_vec()];
        time::timeout_at(until, async {
            let mut stream = TlsConnector::from(Arc::new(config)).connect(self.name.clone(), socket)
                .await.map_err(|_| Error::Certificate)?;
            let conn = stream.get_ref().1;
            check_pulse(conn.protocol_version(), conn.alpn_protocol(), conn.peer_certificates(), target.coordinator_pin)?;
            let mut challenge = [0;32];
            stream.read_exact(&mut challenge).await.map_err(|_| Error::Io)?;
            let mut bytes = [0;8];
            stream.read_exact(&mut bytes).await.map_err(|_| Error::Io)?;
            let sequence = u64::from_be_bytes(bytes);
            let scope = target.scope(challenge);
            let mut frame = [0;FRAME];
            stream.read_exact(&mut frame).await.map_err(|_| Error::Io)?;
            if frame != pulse_frame(scope, sequence, 12, [0;32])? { return Err(Error::Scope); }
            let mut extra = [0;1];
            if stream.read(&mut extra).await.map_err(|_| Error::Io)? != 0 { return Err(Error::Protocol); }
            if time::Instant::now() >= until { return Err(Error::Expired); }
            let evidence = observe(sequence)?;
            let response = pulse_frame(scope, sequence, 13, evidence)?;
            if time::Instant::now() >= until { return Err(Error::Expired); }
            stream.write_all(&evidence).await.map_err(|_| Error::Io)?;
            stream.write_all(&response).await.map_err(|_| Error::Io)?;
            stream.flush().await.map_err(|_| Error::Io)?;
            stream.shutdown().await.map_err(|_| Error::Io)
        }).await.map_err(|_| Error::Expired)?
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn execution_pulse_binds_sequence_and_evidence() {
        let s = Scope { coordinator_pin: [1;32], worker_pin: [2;32], node: [3;32],
            epoch: 1, attempt: [4;32], challenge: [5;32] };
        assert!(pulse_frame(s, 0, 12, [0;32]).is_err());
        assert!(pulse_frame(s, 1, 13, [0;32]).is_err());
        assert_ne!(pulse_frame(s, 1, 13, [6;32]), pulse_frame(s, 2, 13, [6;32]));
        assert_ne!(pulse_frame(s, 1, 13, [6;32]), pulse_frame(s, 1, 13, [7;32]));
        assert_ne!(pulse_frame(s, 1, 12, [0;32]), s.frame(1));
    }
    #[test]
    fn offer_is_bound_to_attempt_purpose_ttl_and_challenge() {
        let target = OfferTarget { coordinator_pin: [1;32], worker_pin: [2;32], node: [3;32],
            epoch: 1, attempt: [4;32], purpose: OfferPurpose::Stop };
        let offer = Offer { target, challenge: [5;32], ttl_ms: 1000 };
        let payload = offer.payload().unwrap_or_else(|_| panic!("fixture"));
        assert_eq!(Offer::decode(target, payload), Ok(offer));
        assert_ne!(offer.frame(10), offer.frame(11));
        assert_ne!(offer.frame(10), Offer { ttl_ms: 999, ..offer }.frame(10));
        assert_ne!(offer.frame(10), Offer { target: OfferTarget { attempt: [7;32], ..target }, ..offer }.frame(10));
        assert!(Offer::decode(OfferTarget { purpose: OfferPurpose::Ready, ..target }, payload).is_err());
        assert!(Offer { ttl_ms: 10_001, ..offer }.payload().is_err());
    }

    use super::*;
    #[test]
    fn readiness_encoding_rejects_empty_and_direction_is_separate() {
        let r = ReadyEvidence { runtime_revision: [1;32], protocol_revision: [2;32],
            process_evidence: [3;32], data_ready_evidence: Some([4;32]) };
        assert_eq!(r.encode().and_then(ReadyEvidence::decode), Ok(r));
        assert_eq!(ReadyEvidence::decode([0; READY_SIZE]), Err(Error::Scope));
        assert_eq!(ReadyEvidence { data_ready_evidence: Some([0;32]), ..r }.encode(), Err(Error::Scope));
        let s = Scope { coordinator_pin: [1;32], worker_pin: [2;32], node: [3;32],
            epoch: 1, attempt: [4;32], challenge: [5;32] };
        assert_ne!(s.frame(5), s.frame(3));
        assert_ne!(s.frame(6), s.frame(2));
        let ack = committed_frame(s, r);
        assert!(ack.is_ok());
        assert_ne!(ack, s.frame(9));
        assert_ne!(ack, committed_frame(s, ReadyEvidence { data_ready_evidence: Some([9;32]), ..r }));
        assert_ne!(ack, committed_frame(Scope { challenge: [8;32], ..s }, r));
    }

    #[test]
    fn absence_evidence_has_exact_finite_encoding() {
        let evidence = Evidence {
            process_absence: [1; 32], data_closed: Some([2; 32]), reservation_release: [3; 32],
        };
        let encoded = evidence.encode().unwrap_or_else(|_| panic!("fixture"));
        assert_eq!(Evidence::decode(encoded), Ok(evidence));
        assert_eq!(Evidence::decode([0; EVIDENCE_SIZE]), Err(Error::Scope));
        assert_eq!(Evidence { data_closed: Some([0; 32]), ..evidence }.encode(), Err(Error::Scope));
        let local = Evidence { data_closed: None, ..evidence };
        assert_eq!(local.encode().and_then(Evidence::decode), Ok(local));
    }

    #[test]
    fn exact_scope_and_direction() {
        let scope = Scope {
            coordinator_pin: [1; 32], worker_pin: [2; 32], node: [3; 32],
            epoch: 4, attempt: [5; 32], challenge: [6; 32],
        };
        assert_ne!(scope.frame(1), scope.frame(2));
        assert_ne!(scope.frame(1), Scope { epoch: 7, ..scope }.frame(1));
        assert_ne!(scope.frame(1), Scope { attempt: [8; 32], ..scope }.frame(1));
        assert_ne!(scope.frame(1), Scope { challenge: [9; 32], ..scope }.frame(1));
        assert_eq!(Scope { epoch: 0, ..scope }.frame(1), Err(Error::Scope));
    }
}
