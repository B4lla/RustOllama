//! Opt-in F03/F19 data-plane laboratory. A caller supplies a connected
//! TCP socket, independently provisioned CA/certificates and two local
//! approvals. No listener, discovery, CA issuance, gRPC or runtime activation.
//! Call on a dedicated worker: TLS and CAS file IO are blocking.
mod ledger;
#[cfg(feature = "cas-replication-cli")]
pub mod operator;
mod tls;
use ai_model_store::{
    Error as CasError,
    shared::{Limits, Receipt, ReplicaDestination, SharedCas},
};
pub use ledger::{
    DestinationObservation, DestinationReview, Grant, GrantLedger, GrantSpec, Role, TransferState,
    UncertainGrant, UncertainPage,
};
use sha2::{Digest, Sha256};
use std::{
    io::{self, Read, Write},
    net::TcpStream,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
pub use tls::TlsIdentity;

#[derive(Debug)]
pub enum Error {
    Denied,
    Stale,
    Limit,
    Integrity,
    Busy,
    Io(io::Error),
    Store(CasError),
    Tls,
    Cancelled,
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never print certificate/key errors, peer-supplied values or paths.
        f.write_str(match self {
            Self::Denied => "replication denied",
            Self::Stale => "replication stale",
            Self::Limit => "replication limit",
            Self::Integrity => "replication integrity",
            Self::Busy => "replication busy",
            Self::Io(_) => "replication I/O",
            Self::Store(_) => "replication store",
            Self::Tls => "replication TLS",
            Self::Cancelled => "replication cancelled",
        })
    }
}
impl std::error::Error for Error {}
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
impl From<CasError> for Error {
    fn from(e: CasError) -> Self {
        Self::Store(e)
    }
}
pub type Result<T> = std::result::Result<T, Error>;
pub(super) fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
pub(super) fn hash_id(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
pub(super) fn now_ms() -> Result<u64> {
    let d = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Stale)?;
    u64::try_from(d.as_millis()).map_err(|_| Error::Limit)
}
const CHUNK: usize = 64 * 1024;
const REQUEST: &[u8; 8] = b"RACASQ01";
const END: &[u8; 8] = b"RACASE01";
const ACK: &[u8; 8] = b"RACASA01";
fn send_frame(w: &mut impl Write, tag: &[u8; 8], id: &str) -> Result<()> {
    if !hash_id(id) {
        return Err(Error::Integrity);
    }
    w.write_all(tag)?;
    w.write_all(id.as_bytes())?;
    w.flush()?;
    Ok(())
}
fn read_frame(r: &mut impl Read, tag: &[u8; 8], id: &str) -> Result<()> {
    let mut buf = [0_u8; 72];
    r.read_exact(&mut buf)?;
    if &buf[..8] != tag || &buf[8..] != id.as_bytes() {
        return Err(Error::Integrity);
    }
    Ok(())
}
fn alive(deadline: Instant, progress: &mut impl FnMut(u64) -> bool, bytes: u64) -> Result<()> {
    if Instant::now() >= deadline {
        return Err(Error::Stale);
    }
    if !progress(bytes) {
        return Err(Error::Cancelled);
    }
    Ok(())
}
/// A read adapter exposes EOF only after exact length AND final authenticated
/// frame. CAS put hashes all plaintext and checks length before publication.
/// The extra read performed by copy_hash consumes the final frame.
struct Body<'a, S> {
    stream: &'a mut S,
    id: &'a str,
    left: u64,
    ended: bool,
}
impl<S: Read> Read for Body<'_, S> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() || self.ended {
            return Ok(0);
        }
        if self.left == 0 {
            read_frame(self.stream, END, self.id)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "replica end frame"))?;
            self.ended = true;
            return Ok(0);
        }
        let cap = out
            .len()
            .min(CHUNK)
            .min(self.left.min(CHUNK as u64) as usize);
        let n = self.stream.read(&mut out[..cap])?;
        if n == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "replica body"));
        }
        self.left -= n as u64;
        Ok(n)
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendReceipt {
    pub grant_id: String,
    pub bytes: u64,
    pub peer_acknowledged: bool,
}
/// Local preflight before opening a socket. Identical verified content may
/// skip network entirely; no reference is created based on a hash alone.
pub async fn destination_preflight(
    cas: &mut SharedCas,
    grant: &Grant,
) -> Result<ReplicaDestination> {
    grant.validate()?;
    if cas.replica_root_sha256() != grant.spec().destination_root_sha256 {
        return Err(Error::Denied);
    }
    let s = grant.spec();
    Ok(if grant.is_general() {
        cas.general_replica_destination(&s.scope, &s.key, &s.payload, s.created_ms)
            .await?
    } else {
        cas.replica_destination(&s.scope, &s.key, &s.payload, s.created_ms)
            .await?
    })
}
async fn source_reader<'a>(
    cas: &'a mut SharedCas,
    g: &Grant,
) -> Result<ai_model_store::shared::Verified<'a>> {
    g.validate()?;
    if cas.replica_root_sha256() != g.spec().source_root_sha256 {
        return Err(Error::Denied);
    }
    let s = g.spec();
    Ok(if g.is_general() {
        cas.general_replica_source(&s.scope, &s.key, &s.payload, s.created_ms)
            .await?
    } else {
        cas.replica_source(&s.scope, &s.key, &s.payload, s.created_ms)
            .await?
    })
}
fn deadline(grant: &Grant) -> Result<Instant> {
    let now = now_ms()?;
    grant.check_time(now)?;
    Instant::now()
        .checked_add(Duration::from_millis(grant.spec().expires_ms - now))
        .ok_or(Error::Limit)
}
/// Sender waits for the exact request on an mTLS-authenticated, pinned peer
/// connection. Mark the grant spent before any payload is disclosed.
/// Completion means an authenticated ACK, not proof of remote disk durability.
pub async fn serve_once(
    cas: &mut SharedCas,
    ledger: &GrantLedger,
    identity: &TlsIdentity,
    grant: &Grant,
    socket: TcpStream,
    mut progress: impl FnMut(u64) -> bool,
) -> Result<SendReceipt> {
    let end = deadline(grant)?;
    ledger.check(cas, identity, grant, Role::Source, now_ms()?)?;
    let s = grant.spec();
    let mut channel = identity.accept(socket, s, end)?;
    read_frame(&mut channel, REQUEST, grant.id())?;
    alive(end, &mut progress, 0)?;
    let mut reader = source_reader(cas, grant).await?;
    alive(end, &mut progress, 0)?;
    ledger.consume(grant, Role::Source, now_ms()?)?;
    let mut buf = [0_u8; CHUNK];
    let mut bytes = 0_u64;
    let mut hash = Sha256::new();
    loop {
        alive(end, &mut progress, bytes)?;
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        bytes = bytes.checked_add(n as u64).ok_or(Error::Limit)?;
        if bytes > s.payload.bytes {
            return Err(Error::Integrity);
        }
        hash.update(&buf[..n]);
        channel.write_all(&buf[..n])?;
    }
    if bytes != s.payload.bytes || format!("{:x}", hash.finalize()) != s.payload.sha256 {
        return Err(Error::Integrity);
    }
    send_frame(&mut channel, END, grant.id())?;
    read_frame(&mut channel, ACK, grant.id())?;
    ledger.complete(grant, Role::Source, now_ms()?)?;
    Ok(SendReceipt {
        grant_id: grant.id().into(),
        bytes,
        peer_acknowledged: true,
    })
}
/// Recipient consumes a local approval before sending the request. The
/// source has its own independent approval. No automatic replay/resume.
/// A successful CAS commit remains valid if writing the ACK subsequently
/// fails; spent state is intentionally uncertain, never replays automatically.
pub async fn receive_once(
    cas: &mut SharedCas,
    ledger: &GrantLedger,
    identity: &TlsIdentity,
    grant: &Grant,
    socket: TcpStream,
    limits: Limits,
    mut progress: impl FnMut(u64) -> bool,
) -> Result<Receipt> {
    let end = deadline(grant)?;
    ledger.check(cas, identity, grant, Role::Destination, now_ms()?)?;
    if destination_preflight(cas, grant).await? != ReplicaDestination::Missing {
        return Err(Error::Stale);
    }
    let s = grant.spec();
    if s.payload.bytes > limits.max_blob_bytes || s.payload.bytes > limits.max_library_bytes {
        return Err(Error::Limit);
    }
    alive(end, &mut progress, 0)?;
    let mut channel = identity.connect(socket, s, end)?;
    ledger.consume(grant, Role::Destination, now_ms()?)?;
    send_frame(&mut channel, REQUEST, grant.id())?;
    let mut body = Body {
        stream: &mut channel,
        id: grant.id(),
        left: s.payload.bytes,
        ended: false,
    };
    let receipt = cas
        .put(
            &s.scope,
            &s.key,
            &s.payload,
            s.created_ms,
            limits,
            &mut body,
            |n| alive(end, &mut progress, n).is_ok(),
        )
        .await?;
    if !body.ended || body.left != 0 {
        return Err(Error::Integrity);
    }
    // Persist local completion after CAS commit, before any ACK.
    ledger.complete(grant, Role::Destination, now_ms()?)?;
    send_frame(&mut channel, ACK, grant.id())?;
    Ok(receipt)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_body_requires_final_frame_and_rejects_truncation() -> Result<()> {
        let id = "a".repeat(64);
        let mut wire = b"abc".to_vec();
        send_frame(&mut wire, END, &id)?;
        let mut r = wire.as_slice();
        let mut b = Body {
            stream: &mut r,
            id: &id,
            left: 3,
            ended: false,
        };
        let mut out = Vec::new();
        b.read_to_end(&mut out)?;
        assert_eq!(out, b"abc");
        assert!(b.ended);
        let mut r = b"ab".as_slice();
        let mut b = Body {
            stream: &mut r,
            id: &id,
            left: 3,
            ended: false,
        };
        assert!(b.read_to_end(&mut Vec::new()).is_err());
        let mut r = b"abc".as_slice();
        let mut b = Body {
            stream: &mut r,
            id: &id,
            left: 3,
            ended: false,
        };
        assert!(b.read_to_end(&mut Vec::new()).is_err());
        Ok(())
    }
    #[test]
    fn final_frame_is_bound_to_grant() -> Result<()> {
        let mut wire = Vec::new();
        send_frame(&mut wire, END, &"b".repeat(64))?;
        let mut r = wire.as_slice();
        let id = "a".repeat(64);
        let mut b = Body {
            stream: &mut r,
            id: &id,
            left: 0,
            ended: false,
        };
        assert!(b.read_to_end(&mut Vec::new()).is_err());
        Ok(())
    }
}
