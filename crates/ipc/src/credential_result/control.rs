//! Separate mTLS identity-control protocol. Exact independently reviewed
//! peer, stable node, challenge, epoch and sequence; no grants, credentials,
//! pairing-by-discovery, unsolicited requests or arbitrary payloads.
use super::{Client, Server, Route, Error, Hash, checked_chain, deadline};
use rustls::ProtocolVersion;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpStream, time::{self, Instant}};
use tokio_rustls::{TlsAcceptor, TlsConnector};

const ALPN: &[u8] = b"rustollama-credential-control/1";
const MAGIC: &[u8; 8] = b"ROCCTL01";
const FRAME: usize = 41;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Purpose { Pair = 1, Open, Heartbeat }

/// The host supplies a fresh unpredictable challenge from its trusted
/// control orchestration, not a value accepted from an incoming socket.
/// The worker independently reviews the exact proposal before connecting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Proposal {
    pub coordinator_pin: Hash,
    pub worker_pin: Hash,
    pub node: Hash,
    pub challenge: Hash,
    pub epoch: u64,
    pub sequence: u64,
    pub purpose: Purpose,
}
impl Proposal {
    fn frame(self, side: u8) -> Result<[u8; FRAME], Error> {
        if [self.coordinator_pin, self.worker_pin, self.node, self.challenge]
            .contains(&[0; 32]) || self.coordinator_pin == self.worker_pin {
            return Err(Error::Scope);
        }
        let valid = match self.purpose {
            Purpose::Pair => self.epoch == 0 && self.sequence == 0,
            Purpose::Open => self.epoch != 0 && self.sequence == 0,
            Purpose::Heartbeat => self.epoch != 0 && self.sequence != 0,
        };
        if !valid { return Err(Error::Scope); }
        let mut h = Sha256::new();
        h.update(b"rustollama.credential.control.v1");
        h.update(self.coordinator_pin); h.update(self.worker_pin);
        h.update(self.node); h.update(self.challenge);
        h.update(self.epoch.to_be_bytes()); h.update(self.sequence.to_be_bytes());
        h.update([self.purpose as u8]);
        let mut frame = [0; FRAME];
        frame[..8].copy_from_slice(MAGIC);
        frame[8] = side;
        frame[9..].copy_from_slice(&h.finalize());
        Ok(frame)
    }
}

/// Linear, time-bounded observation obtained only after both certificate
/// and exact proposal checks. A successful socket is not job authorization.
pub struct Proof { proposal: Proposal, until: Instant }
impl Proof {
    pub fn consume(self, expected: Proposal) -> Result<(), Error> {
        if Instant::now() >= self.until { return Err(Error::Expired); }
        if self.proposal != expected { return Err(Error::Scope); }
        Ok(())
    }
}
fn check(version: Option<ProtocolVersion>, alpn: Option<&[u8]>,
    certs: Option<&[rustls::pki_types::CertificateDer<'static>]>, pin: Hash) -> Result<(), Error> {
    if version != Some(ProtocolVersion::TLSv1_3) || alpn != Some(ALPN) { return Err(Error::Protocol); }
    if checked_chain(certs.ok_or(Error::Certificate)?)? != pin { return Err(Error::Pin); }
    Ok(())
}
impl Server {
    /// Authenticate one reviewed proposal. No reuse of result-plane ALPN;
    /// no listener or automatic acceptance of unknown peers.
    pub async fn prove_control(&self, socket: TcpStream, route: Route, proposal: Proposal,
        timeout_ms: u64) -> Result<Proof, Error> {
        let expected = proposal.frame(1)?;
        let reply = proposal.frame(2)?;
        route.check(&socket)?;
        if self.pin != proposal.coordinator_pin { return Err(Error::Pin); }
        let until = deadline(timeout_ms)?;
        let mut config = (*self.config).clone();
        config.alpn_protocols = vec![ALPN.to_vec()];
        time::timeout_at(until, async {
            let mut stream = TlsAcceptor::from(Arc::new(config)).accept(socket)
                .await.map_err(|_| Error::Certificate)?;
            let conn = stream.get_ref().1;
            check(conn.protocol_version(), conn.alpn_protocol(), conn.peer_certificates(), proposal.worker_pin)?;
            let mut frame = [0; FRAME];
            stream.read_exact(&mut frame).await.map_err(|_| Error::Io)?;
            if frame != expected { return Err(Error::Scope); }
            stream.write_all(&reply).await.map_err(|_| Error::Io)?;
            stream.flush().await.map_err(|_| Error::Io)?;
            stream.shutdown().await.map_err(|_| Error::Io)?;
            // Require clean TLS EOF from the worker, no extra payload.
            let mut extra = [0; 1];
            if stream.read(&mut extra).await.map_err(|_| Error::Io)? != 0 { return Err(Error::Protocol); }
            Ok(Proof { proposal, until })
        }).await.map_err(|_| Error::Expired)?
    }
}
impl Client {
    /// Only affirm the expected proposal. This carries no command or
    /// authorization, and a successful exchange is not durable pairing.
    pub async fn confirm_control(&self, socket: TcpStream, route: Route, proposal: Proposal,
        timeout_ms: u64) -> Result<(), Error> {
        let request = proposal.frame(1)?;
        let expected = proposal.frame(2)?;
        route.check(&socket)?;
        if self.pin != proposal.worker_pin { return Err(Error::Pin); }
        let until = deadline(timeout_ms)?;
        let mut config = (*self.config).clone();
        config.alpn_protocols = vec![ALPN.to_vec()];
        time::timeout_at(until, async {
            let mut stream = TlsConnector::from(Arc::new(config)).connect(self.name.clone(), socket)
                .await.map_err(|_| Error::Certificate)?;
            let conn = stream.get_ref().1;
            check(conn.protocol_version(), conn.alpn_protocol(), conn.peer_certificates(), proposal.coordinator_pin)?;
            stream.write_all(&request).await.map_err(|_| Error::Io)?;
            stream.flush().await.map_err(|_| Error::Io)?;
            let mut frame = [0; FRAME];
            stream.read_exact(&mut frame).await.map_err(|_| Error::Io)?;
            if frame != expected { return Err(Error::Scope); }
            let mut extra = [0; 1];
            if stream.read(&mut extra).await.map_err(|_| Error::Io)? != 0 { return Err(Error::Protocol); }
            stream.shutdown().await.map_err(|_| Error::Io)
        }).await.map_err(|_| Error::Expired)?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pair() -> Proposal {
        Proposal { coordinator_pin: [1;32], worker_pin: [2;32], node: [3;32],
            challenge: [4;32], epoch: 0, sequence: 0, purpose: Purpose::Pair }
    }
    #[test]
    fn frame_separates_identity_challenge_purpose_and_direction() {
        let p = pair();
        assert_ne!(p.frame(1), p.frame(2));
        assert_ne!(p.frame(1), Proposal { node: [5;32], ..p }.frame(1));
        assert_ne!(p.frame(1), Proposal { challenge: [6;32], ..p }.frame(1));
        assert_ne!(p.frame(1), Proposal { purpose: Purpose::Open, epoch: 7, ..p }.frame(1));
        assert_eq!(Proposal { epoch: 7, ..p }.frame(1), Err(Error::Scope));
        assert_eq!(Proposal { purpose: Purpose::Heartbeat, epoch: 7, ..p }.frame(1), Err(Error::Scope));
    }
}
