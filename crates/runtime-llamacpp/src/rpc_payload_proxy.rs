//! Count coordinator-side RPC payload over one reviewed loopback SSH forward.
//! This is not an SSH implementation or a general network proxy.
use std::{
    io,
    net::{Ipv4Addr, SocketAddrV4},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::oneshot,
    task::JoinSet,
    time::timeout,
};

const MAX_OPEN: usize = 8;
const MAX_CONNECTIONS: usize = 32;
const MAX_PAYLOAD: u64 = 256 << 30;

/// Independent A/B knobs for the coordinator's loopback copy only.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelayProfile {
    #[default]
    Baseline,
    LowLatency,
    Bulk,
}

impl RelayProfile {
    pub fn label(self) -> &'static str {
        match self {
            Self::Baseline => "baseline",
            Self::LowLatency => "low_latency",
            Self::Bulk => "bulk",
        }
    }

    pub fn buffer_bytes(self) -> usize {
        match self {
            Self::Baseline | Self::LowLatency => 32 * 1024,
            Self::Bulk => 128 * 1024,
        }
    }

    pub fn tcp_nodelay(self) -> bool {
        self == Self::LowLatency
    }

    pub fn max_user_buffer_bytes(self) -> usize {
        MAX_OPEN * 2 * self.buffer_bytes()
    }

    fn tune(self, stream: &TcpStream) -> io::Result<()> {
        stream.set_nodelay(self.tcp_nodelay())?;
        if stream.nodelay()? != self.tcp_nodelay() {
            return Err(io::Error::other(
                "RPC socket did not apply the reviewed TCP_NODELAY setting",
            ));
        }
        Ok(())
    }
}

#[derive(Default)]
struct Direction {
    bytes: AtomicU64,
    chunks: AtomicU64,
    writes: AtomicU64,
}

#[derive(Default)]
pub struct Counters {
    reserved: AtomicU64,
    request: Direction,
    response: Direction,
    connections: AtomicU64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Snapshot {
    pub request_bytes: u64,
    pub response_bytes: u64,
    pub request_chunks: u64,
    pub response_chunks: u64,
    pub request_writes: u64,
    pub response_writes: u64,
    pub connections: u64,
}

impl Counters {
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            request_bytes: self.request.bytes.load(Ordering::Acquire),
            response_bytes: self.response.bytes.load(Ordering::Acquire),
            request_chunks: self.request.chunks.load(Ordering::Acquire),
            response_chunks: self.response.chunks.load(Ordering::Acquire),
            request_writes: self.request.writes.load(Ordering::Acquire),
            response_writes: self.response.writes.load(Ordering::Acquire),
            connections: self.connections.load(Ordering::Acquire),
        }
    }

    fn reserve(&self, bytes: u64) -> io::Result<()> {
        self.reserved
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                current
                    .checked_add(bytes)
                    .filter(|total| *total <= MAX_PAYLOAD)
            })
            .map_err(|_| io::Error::other("RPC payload budget exceeded"))?;
        Ok(())
    }
}

async fn pump(
    mut source: impl AsyncRead + Unpin,
    mut target: impl AsyncWrite + Unpin,
    totals: &Counters,
    direction: &Direction,
    profile: RelayProfile,
) -> io::Result<()> {
    let mut buffer = vec![0u8; profile.buffer_bytes()];
    loop {
        let n = source.read(&mut buffer).await?;
        if n == 0 {
            target.shutdown().await?;
            return Ok(());
        }
        totals.reserve(n as u64)?;
        let mut pending = &buffer[..n];
        let mut writes = 0;
        while !pending.is_empty() {
            let written = target.write(pending).await?;
            if written == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "RPC relay made no progress",
                ));
            }
            direction.bytes.fetch_add(written as u64, Ordering::AcqRel);
            writes += 1;
            pending = &pending[written..];
        }
        direction.writes.fetch_add(writes, Ordering::AcqRel);
        direction.chunks.fetch_add(1, Ordering::AcqRel);
    }
}

async fn pair(
    source: TcpStream,
    port: u16,
    totals: Arc<Counters>,
    profile: RelayProfile,
) -> io::Result<()> {
    let destination = timeout(
        Duration::from_secs(3),
        TcpStream::connect(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)),
    )
    .await
    .map_err(|_| io::Error::other("SSH forwarding connection timed out"))??;
    profile.tune(&source)?;
    profile.tune(&destination)?;
    totals.connections.fetch_add(1, Ordering::AcqRel);
    let (a_read, a_write) = source.into_split();
    let (b_read, b_write) = destination.into_split();
    tokio::try_join!(
        pump(a_read, b_write, &totals, &totals.request, profile),
        pump(b_read, a_write, &totals, &totals.response, profile),
    )?;
    Ok(())
}

/// Ephemeral local front of the independently authenticated SSH forward.
/// Caller keeps this task supervised and drops the stop sender during cleanup.
pub async fn serve(
    listener: TcpListener,
    forward_port: u16,
    totals: Arc<Counters>,
    profile: RelayProfile,
    mut stop: oneshot::Receiver<()>,
) -> io::Result<()> {
    let addr = listener.local_addr()?;
    if addr.ip() != std::net::IpAddr::V4(Ipv4Addr::LOCALHOST)
        || forward_port < 1024
        || addr.port() == forward_port
    {
        return Err(io::Error::other(
            "RPC payload proxy requires isolated loopback endpoints",
        ));
    }
    let mut accepted = 0usize;
    let mut active = JoinSet::new();
    loop {
        tokio::select! {
            biased;
            _ = &mut stop => {
                active.shutdown().await;
                return Ok(());
            }
            done = active.join_next(), if !active.is_empty() => {
                if let Some(result) = done {
                    result.map_err(|_| io::Error::other("RPC payload task interrupted"))??;
                }
            }
            stream = listener.accept() => {
                let (stream, peer) = stream?;
                if !peer.ip().is_loopback() || active.len() >= MAX_OPEN || accepted >= MAX_CONNECTIONS {
                    return Err(io::Error::other("RPC connection limit exceeded"));
                }
                accepted += 1;
                active.spawn(pair(stream, forward_port, Arc::clone(&totals), profile));
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn variants_change_only_the_documented_knob_and_fit_a_two_mib_budget() {
        let baseline = RelayProfile::Baseline;
        let low_latency = RelayProfile::LowLatency;
        let bulk = RelayProfile::Bulk;
        assert_eq!(baseline.buffer_bytes(), low_latency.buffer_bytes());
        assert_eq!(baseline.tcp_nodelay(), bulk.tcp_nodelay());
        assert!(low_latency.tcp_nodelay());
        assert_eq!(bulk.max_user_buffer_bytes(), 2 * 1024 * 1024);
    }

    #[tokio::test]
    async fn two_connections_and_half_close_are_counted_once() {
        let origin = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let other_port = origin.local_addr().unwrap().port();
        let front = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let front_addr = front.local_addr().unwrap();
        let totals = Arc::new(Counters::default());
        let (stop, receiver) = oneshot::channel();
        let proxy = tokio::spawn(serve(
            front,
            other_port,
            Arc::clone(&totals),
            RelayProfile::LowLatency,
            receiver,
        ));
        let backend = tokio::spawn(async move {
            for _ in 0..2 {
                let (mut socket, _) = origin.accept().await.unwrap();
                let mut request = Vec::new();
                socket.read_to_end(&mut request).await.unwrap();
                assert_eq!(request.as_slice(), b"request");
                socket.write_all(b"response").await.unwrap();
                socket.shutdown().await.unwrap();
            }
        });
        tokio::time::timeout(Duration::from_secs(5), async {
            for _ in 0..2 {
                let mut client = TcpStream::connect(front_addr).await.unwrap();
                client.write_all(b"request").await.unwrap();
                client.shutdown().await.unwrap();
                let mut response = Vec::new();
                client.read_to_end(&mut response).await.unwrap();
                assert_eq!(response.as_slice(), b"response");
            }
            backend.await.unwrap();
        })
        .await
        .unwrap();
        drop(stop);
        assert!(proxy.await.unwrap().is_ok());
        let counts = totals.snapshot();
        assert_eq!(
            (
                counts.request_bytes,
                counts.response_bytes,
                counts.connections
            ),
            (14, 16, 2)
        );
        assert!(counts.request_chunks >= 2 && counts.response_chunks >= 2);
        assert!(counts.request_writes >= counts.request_chunks);
        assert!(counts.response_writes >= counts.response_chunks);
    }

    #[tokio::test]
    async fn bulk_pair_preserves_fragmented_bidirectional_streams_over_its_buffer_size() {
        let origin = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let other_port = origin.local_addr().unwrap().port();
        let front = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let front_addr = front.local_addr().unwrap();
        let totals = Arc::new(Counters::default());
        let (stop, receiver) = oneshot::channel();
        let proxy = tokio::spawn(serve(
            front,
            other_port,
            Arc::clone(&totals),
            RelayProfile::Bulk,
            receiver,
        ));
        let expected = 384 * 1024 + 19;
        timeout(Duration::from_secs(5), async {
            let client = TcpStream::connect(front_addr).await.unwrap();
            let (origin, _) = origin.accept().await.unwrap();
            let transfer = |socket: TcpStream, byte: u8, peer: u8| async move {
                let (mut read, mut write) = socket.into_split();
                let send = async {
                    let block = vec![byte; 4093];
                    let mut remaining = expected;
                    while remaining > 0 {
                        let amount = remaining.min(block.len());
                        write.write_all(&block[..amount]).await.unwrap();
                        remaining -= amount;
                    }
                    write.shutdown().await.unwrap();
                };
                let recv = async {
                    let mut data = Vec::new();
                    read.read_to_end(&mut data).await.unwrap();
                    assert_eq!(data.len(), expected);
                    assert!(data.iter().all(|&b| b == peer));
                };
                tokio::join!(send, recv);
            };
            tokio::join!(transfer(client, 0x51, 0x92), transfer(origin, 0x92, 0x51));
        })
        .await
        .unwrap();
        drop(stop);
        assert!(proxy.await.unwrap().is_ok());
        let counts = totals.snapshot();
        assert_eq!(
            (counts.request_bytes, counts.response_bytes),
            (expected as u64, expected as u64)
        );
        assert_eq!(counts.connections, 1);
    }

    #[tokio::test]
    async fn a_payload_over_quota_is_not_forwarded() {
        let (mut a, input) = tokio::io::duplex(16);
        let (sink, mut b) = tokio::io::duplex(16);
        let counters = Counters::default();
        counters.reserved.store(MAX_PAYLOAD - 1, Ordering::Release);
        a.write_all(b"no").await.unwrap();
        a.shutdown().await.unwrap();
        assert!(
            pump(
                input,
                sink,
                &counters,
                &counters.request,
                RelayProfile::Bulk
            )
            .await
            .is_err()
        );
        assert_eq!(b.read(&mut [0u8; 1]).await.unwrap(), 0);
        assert_eq!(counters.snapshot().request_bytes, 0);
    }
}
