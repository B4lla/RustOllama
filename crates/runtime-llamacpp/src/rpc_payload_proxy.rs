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

#[derive(Default)]
pub struct Counters {
    reserved: AtomicU64,
    request_bytes: AtomicU64,
    response_bytes: AtomicU64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Snapshot {
    pub request_bytes: u64,
    pub response_bytes: u64,
}

impl Counters {
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            request_bytes: self.request_bytes.load(Ordering::Acquire),
            response_bytes: self.response_bytes.load(Ordering::Acquire),
        }
    }

    fn reserve(&self, bytes: u64) -> io::Result<()> {
        self.reserved.fetch_update(Ordering::AcqRel, Ordering::Acquire, |current| {
            current.checked_add(bytes).filter(|total| *total <= MAX_PAYLOAD)
        }).map_err(|_| io::Error::other("RPC payload budget exceeded"))?;
        Ok(())
    }
}

async fn pump(
    mut source: impl AsyncRead + Unpin,
    mut target: impl AsyncWrite + Unpin,
    totals: &Counters,
    direction: &AtomicU64,
) -> io::Result<()> {
    let mut buffer = vec![0u8; 32 * 1024];
    loop {
        let n = source.read(&mut buffer).await?;
        if n == 0 {
            target.shutdown().await?;
            return Ok(());
        }
        totals.reserve(n as u64)?;
        let mut pending = &buffer[..n];
        while !pending.is_empty() {
            let written = target.write(pending).await?;
            if written == 0 {
                return Err(io::Error::new(io::ErrorKind::WriteZero, "RPC relay made no progress"));
            }
            direction.fetch_add(written as u64, Ordering::AcqRel);
            pending = &pending[written..];
        }
    }
}

async fn pair(source: TcpStream, port: u16, totals: Arc<Counters>) -> io::Result<()> {
    let destination = timeout(
        Duration::from_secs(3),
        TcpStream::connect(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)),
    ).await.map_err(|_| io::Error::other("SSH forwarding connection timed out"))??;
    let (a_read, a_write) = source.into_split();
    let (b_read, b_write) = destination.into_split();
    tokio::try_join!(
        pump(a_read, b_write, &totals, &totals.request_bytes),
        pump(b_read, a_write, &totals, &totals.response_bytes),
    )?;
    Ok(())
}

/// Ephemeral local front of the independently authenticated SSH forward.
/// Caller keeps this task supervised and drops the stop sender during cleanup.
pub async fn serve(
    listener: TcpListener,
    forward_port: u16,
    totals: Arc<Counters>,
    mut stop: oneshot::Receiver<()>,
) -> io::Result<()> {
    let addr = listener.local_addr()?;
    if addr.ip() != std::net::IpAddr::V4(Ipv4Addr::LOCALHOST)
        || forward_port < 1024 || addr.port() == forward_port
    {
        return Err(io::Error::other("RPC payload proxy requires isolated loopback endpoints"));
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
                active.spawn(pair(stream, forward_port, Arc::clone(&totals)));
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn two_connections_and_half_close_are_counted_once() {
        let origin = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let other_port = origin.local_addr().unwrap().port();
        let front = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let front_addr = front.local_addr().unwrap();
        let totals = Arc::new(Counters::default());
        let (stop, receiver) = oneshot::channel();
        let proxy = tokio::spawn(serve(front, other_port, Arc::clone(&totals), receiver));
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
        }).await.unwrap();
        drop(stop);
        assert!(proxy.await.unwrap().is_ok());
        assert_eq!(totals.snapshot(), Snapshot { request_bytes: 14, response_bytes: 16 });
    }

    #[tokio::test]
    async fn a_payload_over_quota_is_not_forwarded() {
        let (mut a, input) = tokio::io::duplex(16);
        let (sink, mut b) = tokio::io::duplex(16);
        let counters = Counters::default();
        counters.reserved.store(MAX_PAYLOAD - 1, Ordering::Release);
        a.write_all(b"no").await.unwrap();
        a.shutdown().await.unwrap();
        assert!(pump(input, sink, &counters, &counters.request_bytes).await.is_err());
        assert_eq!(b.read(&mut [0u8; 1]).await.unwrap(), 0);
        assert_eq!(counters.snapshot().request_bytes, 0);
    }
}
