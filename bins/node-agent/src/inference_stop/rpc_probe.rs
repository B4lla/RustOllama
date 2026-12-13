//! Narrow, read-only TCP compatibility probe for the upstream commit pinned
//! in docs/rpc-two-host-lab.md. No tensor, graph, allocation or arbitrary RPC.
//! Upstream: ggml/include/ggml-rpc.h, ggml/src/ggml-rpc/{ggml-rpc.cpp,transport.h}.
//! Wire profile is native 64-bit little endian with TCP-only negotiation.
use super::{attempt, readiness::ListenerObservation, stop_intent};
use ai_ipc::credential_result::Hash;
use ai_runtime_llamacpp::rpc_supervisor::Participant;
use sha2::{Digest, Sha256};
use std::{io, net::SocketAddrV4, time::Duration};
use tokio::{io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt}, net::TcpStream, time::timeout};

pub const UPSTREAM_COMMIT: &str = "1579b02545274244eb159d204218d8dfab37baf0";
pub const VERSION: [u8; 3] = [11, 0, 0];
const HELLO: u8 = 14;
const DEVICE_COUNT: u8 = 15;
const CAPS: usize = 24;
const MAX_DEVICES: u32 = 8;
const MAX_PROBE_MS: u64 = 2_000;
const MAX_RECEIPT_AGE_MS: u64 = 2_000;

#[derive(Debug)]
pub enum Error { Binding, Protocol, Timeout, Io(io::Error) }
impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self { Self::Io(error) }
}
pub fn protocol_revision() -> Hash {
    let mut h = Sha256::new();
    h.update(b"rustollama.f23.ggml-rpc-tcp-le64.v1");
    h.update(UPSTREAM_COMMIT.as_bytes());
    h.update(VERSION);
    h.finalize().into()
}

#[derive(Debug)]
pub(super) struct Reply {
    hello: [u8; 28],
    devices: u32,
}

async fn exchange<S: AsyncRead + AsyncWrite + Unpin, const N: usize>(
    stream: &mut S, command: u8, payload: &[u8],
) -> Result<[u8; N], Error> {
    stream.write_all(&[command]).await?;
    stream.write_all(&(payload.len() as u64).to_le_bytes()).await?;
    stream.write_all(payload).await?;
    stream.flush().await?;
    let size = stream.read_u64_le().await?;
    if size != N as u64 { return Err(Error::Protocol); }
    let mut response = [0; N];
    stream.read_exact(&mut response).await?;
    Ok(response)
}

async fn negotiate<S: AsyncRead + AsyncWrite + Unpin>(stream: &mut S, expected: u32)
    -> Result<Reply, Error> {
    let hello = exchange::<_, 28>(stream, HELLO, &[0; CAPS]).await?;
    // Exact pinned version, only the documented tensor-hash feature bit.
    // Zero client caps request TCP, not RDMA or another upgraded transport.
    if hello[..3] != VERSION || hello[3] & !1 != 0 { return Err(Error::Protocol); }
    let count = exchange::<_, 4>(stream, DEVICE_COUNT, &[]).await?;
    let devices = u32::from_le_bytes(count);
    if devices == 0 || devices > MAX_DEVICES || devices != expected { return Err(Error::Protocol); }
    Ok(Reply { hello, devices })
}

pub(super) async fn probe(endpoint: SocketAddrV4, remaining: u64, expected: u32) -> Result<Reply, Error> {
    if !cfg!(all(target_endian = "little", target_pointer_width = "64"))
        || !endpoint.ip().is_loopback() || endpoint.port() < 1024
        || remaining == 0 || expected == 0 || expected > MAX_DEVICES
    { return Err(Error::Binding); }
    timeout(Duration::from_millis(remaining.min(MAX_PROBE_MS)), async {
        let mut stream = TcpStream::connect(endpoint).await?;
        if stream.peer_addr()? != std::net::SocketAddr::V4(endpoint)
            || !stream.local_addr()?.ip().is_loopback()
        { return Err(Error::Binding); }
        let reply = negotiate(&mut stream, expected).await?;
        stream.shutdown().await?;
        // Upstream releases the single connection after EOF. Require
        // clean peer closure before the inference relay is allowed to start.
        let mut extra = [0; 1];
        if stream.read(&mut extra).await? != 0 { return Err(Error::Protocol); }
        Ok(reply)
    }).await.map_err(|_| Error::Timeout)?
}

/// Linear, locally observed compatibility receipt, not a launch authority.
#[derive(Debug)]
pub struct ProbeReceipt {
    participant: Participant,
    after: ListenerObservation,
    devices: u32,
    evidence: Hash,
}
impl ProbeReceipt {
    pub(super) fn new(participant: Participant, before: ListenerObservation,
        after: ListenerObservation, reply: Reply) -> Self {
        let mut h = Sha256::new();
        h.update(b"rustollama.f23.ggml-rpc-probe.v1");
        // Both observations already bind the exact participant and socket.
        h.update(before.evidence());
        h.update(after.evidence());
        h.update(protocol_revision());
        h.update(reply.hello);
        h.update(reply.devices.to_le_bytes());
        Self { participant, after, devices: reply.devices, evidence: h.finalize().into() }
    }
    pub fn endpoint(&self) -> SocketAddrV4 { self.after.endpoint() }
    pub fn devices(&self) -> u32 { self.devices }
    pub fn evidence(&self) -> Hash { self.evidence }
    pub(super) fn matches(&self, participant: Participant, current: &ListenerObservation, now: u64) -> bool {
        participant == self.participant && attempt(stop_intent(participant)).is_ok()
            && now < participant.expires_at && self.after.same_listener(current)
            && now.checked_sub(self.after.observed_at()).is_some_and(|age| age <= MAX_RECEIPT_AGE_MS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    async fn fixture(mut stream: tokio::io::DuplexStream, version: [u8;3], count: u32, oversized: bool) {
        let mut request = [0; 33];
        if stream.read_exact(&mut request).await.is_err() { return; }
        assert_eq!(request[0], HELLO);
        assert_eq!(&request[1..9], &24u64.to_le_bytes());
        assert_eq!(&request[9..], &[0;24]);
        let mut hello = [0;28];
        hello[..3].copy_from_slice(&version);
        let size = if oversized { u64::MAX } else { 28 };
        if stream.write_all(&size.to_le_bytes()).await.is_err() || oversized { return; }
        if stream.write_all(&hello).await.is_err() || version != VERSION { return; }
        let mut request = [0;9];
        if stream.read_exact(&mut request).await.is_err() { return; }
        assert_eq!(request[0], DEVICE_COUNT);
        assert_eq!(&request[1..], &[0;8]);
        if stream.write_all(&4u64.to_le_bytes()).await.is_ok() {
            let _ = stream.write_all(&count.to_le_bytes()).await;
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn pinned_profile_accepts_only_exact_version_and_count() {
        for (version, count, oversized, ok) in [
            (VERSION, 2, false, true), ([10,0,0], 2, false, false),
            (VERSION, 0, false, false), (VERSION, 3, false, false),
            (VERSION, 2, true, false),
        ] {
            let (mut client, server) = tokio::io::duplex(128);
            let task = tokio::spawn(fixture(server, version, count, oversized));
            assert_eq!(negotiate(&mut client, 2).await.is_ok(), ok);
            assert!(task.await.is_ok());
        }
    }
}
