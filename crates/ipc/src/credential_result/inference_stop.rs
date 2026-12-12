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

#[cfg(test)]
mod tests {
    use super::*;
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
