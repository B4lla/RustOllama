//! Bounded encrypted ordered byte-stream adapter for F16 worker sessions.
//! A host must establish the underlying connection and provision the key.
//! No listening socket, peer enrollment, or remote execution is enabled here.
use super::{
    messages::{MAX_MESSAGE_BYTES, ResolvedMessage},
    worker_protocol::{Result, WorkerError, WorkerEvent, WorkerProof, WorkerTicket},
};
use crate::scheduler::Lease;
use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit, Payload},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use zeroize::Zeroizing;

const MAX_PAYLOAD: usize = 1024 * 1024;
const MAX_PROOF: usize = 16 * 1024;
const MAX_PACKET: usize = MAX_PAYLOAD + MAX_PROOF + 128;
const MAX_SEQUENCE: u64 = 256;
const IO_LIMIT: Duration = Duration::from_secs(5);
#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
enum Direction {
    HostToWorker,
    WorkerToHost,
}
#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
enum Kind {
    Prompt,
    Event,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Host,
    Worker,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PromptHeader {
    lease: Lease,
    revision: [u8; 32],
    target: crate::scheduler::Target,
    job_sha256: [u8; 32],
}
/// No Debug or Serialize for plaintext material.
pub struct WorkerPrompt {
    header: PromptHeader,
    text: Zeroizing<String>,
}
impl WorkerPrompt {
    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn lease(&self) -> &Lease {
        &self.header.lease
    }
    pub fn revision(&self) -> [u8; 32] {
        self.header.revision
    }
    pub fn target(&self) -> &crate::scheduler::Target {
        &self.header.target
    }
    pub fn job_sha256(&self) -> [u8; 32] {
        self.header.job_sha256
    }
}
pub struct ReceivedEvent {
    pub proof: WorkerProof,
    pub payload: Zeroizing<Vec<u8>>,
}
pub struct WorkerChannel<T> {
    stream: T,
    role: Role,
    ticket: WorkerTicket,
    key: Zeroizing<[u8; 32]>,
    lease: Option<Lease>,
    job_sha256: Option<[u8; 32]>,
    events: u64,
    prompt: bool,
    terminal: bool,
    poisoned: bool,
}
fn encoded<T: Serialize>(v: &T) -> Result<Vec<u8>> {
    serde_json::to_vec(v).map_err(|_| WorkerError::Invalid)
}
fn pack(header: &[u8], payload: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    if header.is_empty() || header.len() > MAX_PROOF || payload.len() > MAX_PAYLOAD {
        return Err(WorkerError::Limit);
    }
    let n = u32::try_from(header.len()).map_err(|_| WorkerError::Limit)?;
    let mut raw = Zeroizing::new(Vec::with_capacity(4 + header.len() + payload.len()));
    raw.extend_from_slice(&n.to_be_bytes());
    raw.extend_from_slice(header);
    raw.extend_from_slice(payload);
    Ok(raw)
}
fn unpack(raw: &[u8]) -> Result<(&[u8], &[u8])> {
    if raw.len() < 5 {
        return Err(WorkerError::Invalid);
    }
    let n = u32::from_be_bytes(raw[..4].try_into().map_err(|_| WorkerError::Invalid)?) as usize;
    if n == 0 || n > MAX_PROOF || n > raw.len() - 4 || raw.len() - 4 - n > MAX_PAYLOAD {
        return Err(WorkerError::Limit);
    }
    Ok((&raw[4..4 + n], &raw[4 + n..]))
}
impl<T> WorkerChannel<T> {
    pub(super) fn host(
        stream: T,
        ticket: WorkerTicket,
        lease: Lease,
        job_sha256: [u8; 32],
        key: Zeroizing<[u8; 32]>,
    ) -> Self {
        Self {
            stream,
            role: Role::Host,
            ticket,
            key,
            lease: Some(lease),
            job_sha256: Some(job_sha256),
            events: 0,
            prompt: false,
            terminal: false,
            poisoned: false,
        }
    }
    /// The caller must provision a fresh key/ticket via an independently
    /// authenticated host connection. Never reconstruct to resume a session.
    pub fn worker(stream: T, ticket: WorkerTicket, key: Zeroizing<[u8; 32]>) -> Result<Self> {
        if ticket.challenge == [0; 32]
            || ticket.attempt == [0; 32]
            || ticket.worker.is_empty()
            || ticket.session.is_empty()
        {
            return Err(WorkerError::Invalid);
        }
        Ok(Self {
            stream,
            role: Role::Worker,
            ticket,
            key,
            lease: None,
            job_sha256: None,
            events: 0,
            prompt: false,
            terminal: false,
            poisoned: false,
        })
    }
    fn check(&self, role: Role, now: u64) -> Result<()> {
        if self.role != role || self.poisoned || self.terminal || now >= self.ticket.expires_ms {
            return Err(WorkerError::Denied);
        }
        Ok(())
    }
    fn aad(&self, direction: Direction, kind: Kind, seq: u64) -> Result<Vec<u8>> {
        encoded(&(
            "rustollama-worker-stream-v1",
            &self.ticket,
            direction,
            kind,
            seq,
        ))
    }
    fn cipher(&self) -> Result<XChaCha20Poly1305> {
        XChaCha20Poly1305::new_from_slice(&self.key[..]).map_err(|_| WorkerError::Invalid)
    }
    fn event_check(&self, proof: &WorkerProof, payload: &[u8], seq: u64) -> Result<bool> {
        proof.verify(&self.ticket, seq, &self.key)?;
        match proof.event() {
            WorkerEvent::Ready if seq == 1 && !self.prompt && payload.is_empty() => Ok(false),
            WorkerEvent::Heartbeat { .. } if seq > 1 && self.prompt && payload.is_empty() => {
                Ok(false)
            }
            WorkerEvent::Result { payload_sha256, .. }
                if seq > 1
                    && self.prompt
                    && !payload.is_empty()
                    && payload.len() <= MAX_PAYLOAD =>
            {
                let digest: [u8; 32] = Sha256::digest(payload).into();
                if digest != *payload_sha256 {
                    return Err(WorkerError::Conflict);
                }
                Ok(true)
            }
            _ => Err(WorkerError::Conflict),
        }
    }
    pub fn is_poisoned(&self) -> bool {
        self.poisoned
    }
}
impl<T: AsyncRead + AsyncWrite + Unpin> WorkerChannel<T> {
    async fn send(&mut self, direction: Direction, kind: Kind, seq: u64, raw: &[u8]) -> Result<()> {
        let mut nonce = [0_u8; 24];
        getrandom::fill(&mut nonce).map_err(|_| WorkerError::Io)?;
        let aad = self.aad(direction, kind, seq)?;
        let ct = self
            .cipher()?
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: raw,
                    aad: &aad,
                },
            )
            .map_err(|_| WorkerError::Denied)?;
        let len = 24usize.checked_add(ct.len()).ok_or(WorkerError::Limit)?;
        if len > MAX_PACKET {
            return Err(WorkerError::Limit);
        }
        let prefix = u32::try_from(len)
            .map_err(|_| WorkerError::Limit)?
            .to_be_bytes();
        // Poison before await, including cancellation or partial write.
        self.poisoned = true;
        tokio::time::timeout(IO_LIMIT, async {
            self.stream.write_all(&prefix).await?;
            self.stream.write_all(&nonce).await?;
            self.stream.write_all(&ct).await?;
            self.stream.flush().await
        })
        .await
        .map_err(|_| WorkerError::Uncertain)??;
        self.poisoned = false;
        Ok(())
    }
    async fn receive(
        &mut self,
        direction: Direction,
        kind: Kind,
        seq: u64,
    ) -> Result<Zeroizing<Vec<u8>>> {
        self.poisoned = true;
        let raw = tokio::time::timeout(IO_LIMIT, async {
            let mut prefix = [0_u8; 4];
            self.stream.read_exact(&mut prefix).await?;
            let len = u32::from_be_bytes(prefix) as usize;
            if !(41..=MAX_PACKET).contains(&len) {
                return Err(WorkerError::Limit);
            }
            let mut raw = vec![0_u8; len];
            self.stream.read_exact(&mut raw).await?;
            Ok::<_, WorkerError>(raw)
        })
        .await
        .map_err(|_| WorkerError::Uncertain)??;
        let aad = self.aad(direction, kind, seq)?;
        let plaintext = self
            .cipher()?
            .decrypt(
                XNonce::from_slice(&raw[..24]),
                Payload {
                    msg: &raw[24..],
                    aad: &aad,
                },
            )
            .map_err(|_| WorkerError::Denied)?;
        // Keep poisoned until higher layer has validated message semantics.
        Ok(Zeroizing::new(plaintext))
    }
    /// Host must first complete worker_start and receive ResolvedMessage.
    /// The non-cloneable message is consumed and the exact lease checked.
    pub async fn send_prompt(&mut self, message: ResolvedMessage, now: u64) -> Result<()> {
        self.check(Role::Host, now)?;
        if self.events != 1
            || self.prompt
            || self.lease.as_ref() != Some(&message.lease)
            || message.text().is_empty()
            || message.text().len() > MAX_MESSAGE_BYTES
        {
            return Err(WorkerError::Denied);
        }
        let header = PromptHeader {
            lease: message.lease.clone(),
            revision: message.revision,
            target: message.target.clone(),
            job_sha256: self.job_sha256.ok_or(WorkerError::Invalid)?,
        };
        let raw = pack(&encoded(&header)?, message.text().as_bytes())?;
        self.send(Direction::HostToWorker, Kind::Prompt, 1, &raw)
            .await?;
        self.prompt = true;
        Ok(())
    }
    pub async fn receive_prompt(&mut self, now: u64) -> Result<WorkerPrompt> {
        self.check(Role::Worker, now)?;
        if self.events != 1 || self.prompt {
            return Err(WorkerError::Denied);
        }
        let raw = self
            .receive(Direction::HostToWorker, Kind::Prompt, 1)
            .await?;
        let (h, p) = unpack(&raw)?;
        let header: PromptHeader = serde_json::from_slice(h).map_err(|_| WorkerError::Invalid)?;
        if header.lease.worker != self.ticket.worker
            || header.revision == [0; 32]
            || header.job_sha256 == [0; 32]
            || p.is_empty()
            || p.len() > MAX_MESSAGE_BYTES
        {
            return Err(WorkerError::Conflict);
        }
        let text = Zeroizing::new(
            std::str::from_utf8(p)
                .map_err(|_| WorkerError::Invalid)?
                .to_owned(),
        );
        self.prompt = true;
        self.poisoned = false;
        Ok(WorkerPrompt { header, text })
    }
    /// Worker sends Ready, then heartbeats or one terminal result. Proof and
    /// payload are enclosed in the encrypted, direction-bound frame.
    pub async fn send_event(
        &mut self,
        proof: WorkerProof,
        payload: Zeroizing<Vec<u8>>,
        now: u64,
    ) -> Result<()> {
        self.check(Role::Worker, now)?;
        let seq = self.events.checked_add(1).ok_or(WorkerError::Limit)?;
        if seq > MAX_SEQUENCE {
            return Err(WorkerError::Limit);
        }
        let terminal = self.event_check(&proof, &payload, seq)?;
        let raw = pack(&encoded(&proof)?, &payload)?;
        self.send(Direction::WorkerToHost, Kind::Event, seq, &raw)
            .await?;
        self.events = seq;
        self.terminal = terminal;
        Ok(())
    }
    pub async fn receive_event(&mut self, now: u64) -> Result<ReceivedEvent> {
        self.check(Role::Host, now)?;
        let seq = self.events.checked_add(1).ok_or(WorkerError::Limit)?;
        if seq > MAX_SEQUENCE {
            return Err(WorkerError::Limit);
        }
        let raw = self
            .receive(Direction::WorkerToHost, Kind::Event, seq)
            .await?;
        let (h, p) = unpack(&raw)?;
        let proof: WorkerProof = serde_json::from_slice(h).map_err(|_| WorkerError::Invalid)?;
        let terminal = self.event_check(&proof, p, seq)?;
        let payload = Zeroizing::new(p.to_vec());
        self.events = seq;
        self.terminal = terminal;
        self.poisoned = false;
        Ok(ReceivedEvent { proof, payload })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn ticket() -> WorkerTicket {
        WorkerTicket {
            attempt: [1; 32],
            challenge: [2; 32],
            worker: "w".into(),
            session: "s".into(),
            expires_ms: 100,
        }
    }
    fn lease() -> Lease {
        Lease {
            job: "j".into(),
            due_ms: 10,
            attempt: 1,
            worker: "w".into(),
        }
    }
    #[tokio::test]
    async fn ready_roundtrip_and_replay_rejected() -> Result<()> {
        let (a, b) = tokio::io::duplex(8192);
        let t = ticket();
        let mut host = WorkerChannel::host(a, t.clone(), lease(), [3; 32], Zeroizing::new([7; 32]));
        let mut worker = WorkerChannel::worker(b, t.clone(), Zeroizing::new([7; 32]))?;
        let ready = WorkerProof::sign(&t, 1, WorkerEvent::Ready, &[7; 32])?;
        worker
            .send_event(ready.clone(), Zeroizing::new(Vec::new()), 10)
            .await?;
        let got = host.receive_event(10).await?;
        assert_eq!(got.proof, ready);
        assert!(
            worker
                .send_event(ready, Zeroizing::new(Vec::new()), 11)
                .await
                .is_err()
        );
        Ok(())
    }
    #[tokio::test]
    async fn oversize_or_wrong_key_poison_receive() -> Result<()> {
        let (a, mut b) = tokio::io::duplex(8192);
        let mut host = WorkerChannel::host(a, ticket(), lease(), [3; 32], Zeroizing::new([7; 32]));
        b.write_all(&u32::MAX.to_be_bytes()).await?;
        assert!(host.receive_event(10).await.is_err());
        assert!(host.is_poisoned());
        let (a, b) = tokio::io::duplex(8192);
        let t = ticket();
        let mut host = WorkerChannel::host(a, t.clone(), lease(), [3; 32], Zeroizing::new([7; 32]));
        let mut worker = WorkerChannel::worker(b, t.clone(), Zeroizing::new([8; 32]))?;
        worker
            .send_event(
                WorkerProof::sign(&t, 1, WorkerEvent::Ready, &[8; 32])?,
                Zeroizing::new(Vec::new()),
                10,
            )
            .await?;
        assert!(host.receive_event(10).await.is_err());
        assert!(host.is_poisoned());
        Ok(())
    }
}
