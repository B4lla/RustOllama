//! Owns one unbuffered, nonblocking local byte stream and its wire session.
//! The caller must supply a kernel-authenticated peer, trusted human authority
//! and periodic scheduling even after disconnect. Same-UID is not human consent.
//! No listener, provider launch, background thread, remote route or replay.
use super::super::super::Host;
use super::super::{Control, Principal};
use super::{Authority, Connection, Error as WireError, MAX_FRAME};
use ai_domain::EvidenceId;
use std::io::{self, Read, Write};

const MAX_CONNECTIONS: usize = 256;
const FRAME_TIMEOUT_MS: u64 = 5_000;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Busy,
    Closed,
    Denied,
    Limit,
    Clock,
    Frame,
    Transport,
    Timeout,
    Uncertain,
    Wire(WireError),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    Idle,
    Pending,
    ReplyDelivered,
    Disconnected,
}
struct Peer<S> {
    stream: S,
    connection: Connection,
    header: [u8; 4],
    header_len: usize,
    body: [u8; MAX_FRAME],
    body_len: usize,
    expected: usize,
    output: Vec<u8>,
    sent: usize,
    deadline: Option<u64>,
}
impl<S: Read + Write> Peer<S> {
    fn new(stream: S, connection: Connection) -> Self {
        Self {
            stream,
            connection,
            header: [0; 4],
            header_len: 0,
            body: [0; MAX_FRAME],
            body_len: 0,
            expected: 0,
            output: Vec::new(),
            sent: 0,
            deadline: None,
        }
    }
    fn pending(e: &io::Error) -> bool {
        matches!(
            e.kind(),
            io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
        )
    }
    fn start_deadline(&mut self, now: u64) -> Result<(), Error> {
        if self.deadline.is_none() {
            self.deadline = Some(now.checked_add(FRAME_TIMEOUT_MS).ok_or(Error::Clock)?);
        }
        Ok(())
    }
    fn step<H: Host, A: Authority>(
        &mut self,
        control: &mut Control<H>,
        authority: &mut A,
        now: u64,
    ) -> Result<Progress, Error> {
        if self.deadline.is_some_and(|end| now >= end) {
            return Err(Error::Timeout);
        }
        if !self.output.is_empty() {
            match self.stream.write(&self.output[self.sent..]) {
                Ok(0) => return Err(Error::Transport),
                Ok(n) if n <= self.output.len() - self.sent => self.sent += n,
                Ok(_) => return Err(Error::Transport),
                Err(e) if Self::pending(&e) => return Ok(Progress::Pending),
                Err(_) => return Err(Error::Transport),
            }
            if self.sent == self.output.len() {
                self.output.clear();
                self.sent = 0;
                self.deadline = None;
                return Ok(Progress::ReplyDelivered);
            }
            return Ok(Progress::Pending);
        }
        if self.connection.awaiting_approval() {
            // The peer must stay connected and must not pipeline. Probe
            // one byte before polling a consent decision; EOF cancels it.
            let mut probe = [0u8; 1];
            match self.stream.read(&mut probe) {
                Ok(0) => return Ok(Progress::Disconnected),
                Ok(_) => return Err(Error::Frame),
                Err(e) if Self::pending(&e) => {}
                Err(_) => return Err(Error::Transport),
            }
            if let Some(reply) = self
                .connection
                .poll_pending(control, authority)
                .map_err(Error::Wire)?
            {
                self.output
                    .extend_from_slice(&(reply.len() as u32).to_be_bytes());
                self.output.extend_from_slice(&reply);
                self.deadline = Some(
                    self.connection
                        .last_now
                        .checked_add(FRAME_TIMEOUT_MS)
                        .ok_or(Error::Clock)?,
                );
            }
            return Ok(Progress::Pending);
        }
        if self.header_len < 4 {
            match self.stream.read(&mut self.header[self.header_len..]) {
                Ok(0) if self.header_len == 0 => return Ok(Progress::Disconnected),
                Ok(0) => return Err(Error::Frame),
                Ok(n) if n <= 4 - self.header_len => self.header_len += n,
                Ok(_) => return Err(Error::Transport),
                Err(e) if Self::pending(&e) => return Ok(Progress::Pending),
                Err(_) => return Err(Error::Transport),
            }
            self.start_deadline(now)?;
            if self.header_len == 4 {
                self.expected = u32::from_be_bytes(self.header) as usize;
                if self.expected == 0 || self.expected > MAX_FRAME {
                    return Err(Error::Frame);
                }
            }
            return Ok(Progress::Pending);
        }
        match self
            .stream
            .read(&mut self.body[self.body_len..self.expected])
        {
            Ok(0) => return Err(Error::Frame),
            Ok(n) if n <= self.expected - self.body_len => self.body_len += n,
            Ok(_) => return Err(Error::Transport),
            Err(e) if Self::pending(&e) => return Ok(Progress::Pending),
            Err(_) => return Err(Error::Transport),
        }
        if self.body_len == self.expected {
            let reply = self
                .connection
                .begin(control, authority, &self.body[..self.expected])
                .map_err(Error::Wire)?;
            self.body[..self.body_len].fill(0);
            self.header_len = 0;
            self.body_len = 0;
            self.expected = 0;
            // Receive, approval and reply have separate bounded deadlines.
            // One pending intent, never a repeated frame or provider effect.
            self.deadline = None;
            if let Some(reply) = reply {
                self.output
                    .extend_from_slice(&(reply.len() as u32).to_be_bytes());
                self.output.extend_from_slice(&reply);
                self.deadline = Some(
                    self.connection
                        .last_now
                        .checked_add(FRAME_TIMEOUT_MS)
                        .ok_or(Error::Clock)?,
                );
            }
        }
        Ok(Progress::Pending)
    }
}
/// Dedicated worker. The event loop must call tick regularly; streams must
/// not block, buffer writes or be swapped under a connected principal.
/// Authority and Host effects must also be bounded by the integrating daemon.
pub struct Worker<H: Host, A: Authority, S: Read + Write> {
    control: Control<H>,
    authority: A,
    peer: Option<Peer<S>>,
    seen: Vec<EvidenceId>,
    shutdown: bool,
}
impl<H: Host, A: Authority, S: Read + Write> Worker<H, A, S> {
    pub fn new(control: Control<H>, authority: A) -> Self {
        Self {
            control,
            authority,
            peer: None,
            seen: Vec::new(),
            shutdown: false,
        }
    }
    pub fn connected(&self) -> bool {
        self.peer.is_some()
    }
    pub fn owner_status(&self) -> super::super::OwnerStatus {
        self.control.owner_status()
    }
    pub fn owner_attempt(&self) -> Option<&crate::claude::manual::AttemptId> {
        self.control.owner_attempt()
    }
    /// Sample the same checked clock used by actual wire effects. Owner only.
    pub fn owner_now(&mut self) -> Result<u64, Error> {
        self.time()
    }
    /// Release is not inferred from a closed socket or from stop acceptance.
    pub fn quiescent(&self) -> bool {
        self.peer.is_none()
            && self.control.session.is_none()
            && self.control.dispatcher.can_reselect()
    }
    fn time(&mut self) -> Result<u64, Error> {
        match self.authority.now_ms() {
            Ok(n)
                if n >= self.control.last_now
                    && self
                        .peer
                        .as_ref()
                        .is_none_or(|p| n >= p.connection.last_now) =>
            {
                Ok(n)
            }
            _ => {
                self.control.fault = true;
                let _ = self.close();
                let _ = self.control.disconnect_internal(self.control.last_now);
                Err(Error::Clock)
            }
        }
    }
    /// Principal is minted by the trusted transport, never parsed from bytes.
    /// A connection identity may not be recycled within this worker epoch.
    pub fn attach(&mut self, stream: S, principal: Principal) -> Result<(), Error> {
        if self.shutdown || self.control.fault {
            return Err(Error::Closed);
        }
        if self.peer.is_some()
            || self.control.session.is_some()
            || !self.control.dispatcher.can_reselect()
        {
            return Err(Error::Busy);
        }
        if self.seen.len() >= MAX_CONNECTIONS {
            return Err(Error::Limit);
        }
        if self.seen.contains(&principal.connection) {
            return Err(Error::Denied);
        }
        self.control
            .principal(&principal)
            .map_err(|_| Error::Denied)?;
        self.authority
            .authenticate_local_human(&principal)
            .map_err(|_| Error::Denied)?;
        let now = self.time()?;
        self.seen.push(principal.connection.clone());
        let mut connection = Connection::new(principal, now);
        connection.bound_epoch = Some(self.control.epoch.clone());
        self.peer = Some(Peer::new(stream, connection));
        Ok(())
    }
    /// Drop the physical transport before cleanup; no resynchronization.
    pub fn close(&mut self) -> Result<(), Error> {
        let Some(peer) = self.peer.take() else {
            return Ok(());
        };
        let Peer {
            stream,
            mut connection,
            ..
        } = peer;
        drop(stream);
        let revoked = self
            .authority
            .connection_closed(&connection.principal)
            .map_err(Error::Wire);
        let cleanup = connection
            .disconnect(&mut self.control)
            .map_err(|_| Error::Uncertain);
        // Cleanup is mandatory even if broker revocation failed. Prioritize
        // unresolved native ownership over the connection error.
        cleanup.and(revoked)
    }
    /// Irreversible admission shutdown; keep ticking until quiescent or
    /// report unresolved recovery to the daemon. Never silently adopt.
    pub fn shutdown(&mut self) -> Result<(), Error> {
        self.shutdown = true;
        self.close()
    }
    /// Privileged daemon reconciliation only, never a socket operation.
    /// A recovered reservation grants no login, input or session adoption.
    pub fn recover(&mut self) -> Result<(), Error> {
        if self.peer.is_some() || self.control.session.is_some() {
            return Err(Error::Busy);
        }
        if self.control.fault {
            return Err(Error::Clock);
        }
        let now = self.time()?;
        self.control.recover(now).map_err(|_| Error::Uncertain)
    }
    /// Called only by the trusted local UI event loop. This is deliberately
    /// not a frame command; the peer cannot submit a key over the socket.
    /// No pending/partial frame may be overtaken by a local event.
    pub fn local_terminal(
        &mut self,
        key: &super::super::SessionKey,
        sequence: u64,
        action: crate::claude::manual::live_surface::local_panel::LocalAction,
    ) -> Result<crate::claude::manual::live_surface::local_panel::LocalResult, Error> {
        if self.shutdown || self.control.fault {
            return Err(Error::Closed);
        }
        if sequence == 0 || !action.valid() {
            return Err(Error::Denied);
        }
        let principal = {
            let peer = self.peer.as_ref().ok_or(Error::Denied)?;
            if peer.header_len != 0
                || peer.body_len != 0
                || !peer.output.is_empty()
                || peer.connection.awaiting_approval()
            {
                return Err(Error::Busy);
            }
            peer.connection.principal.clone()
        };
        self.control
            .key(&principal, key)
            .map_err(|_| Error::Denied)?;
        if !self
            .control
            .snapshot(&principal)
            .map_err(|_| Error::Denied)?
            .human_input_observed
        {
            return Err(Error::Busy);
        }
        if self.authority.authenticate_local_human(&principal).is_err() {
            self.close()?;
            return Err(Error::Denied);
        }
        self.time()?;
        if let Err(e) = self
            .authority
            .authenticate_terminal_event(&principal, key, sequence, &action)
        {
            // Authentication failures cannot be converted into a later retry
            // of the same input. Close first, then report the denial.
            self.close()?;
            return Err(Error::Wire(e));
        }
        let now = self.time()?;
        if self.authority.authenticate_local_human(&principal).is_err() {
            self.close()?;
            return Err(Error::Denied);
        }
        let now = self.time()?.max(now);
        let result = match self
            .control
            .local_terminal(&principal, key, sequence, action, now)
        {
            Ok(result) => result,
            Err(e) => {
                // A failed native effect may have reached the terminal.
                // Do not leave a route available for retry after uncertainty.
                let mapped = Connection::map(e);
                if matches!(mapped, WireError::Uncertain | WireError::Clock) {
                    self.close()?;
                }
                return Err(Error::Wire(mapped));
            }
        };
        if self.authority.authenticate_local_human(&principal).is_err() {
            self.close()?;
            return Err(Error::Uncertain);
        }
        self.time()?;
        Ok(result)
    }
    pub fn tick(&mut self) -> Result<Progress, Error> {
        self.time()?;
        // Revoke on authentication loss even when no requests arrive.
        let denied = self.peer.as_ref().is_some_and(|p| {
            self.authority
                .authenticate_local_human(&p.connection.principal)
                .is_err()
        });
        // Authentication may take time; sample again before expiry/poll.
        let now = self.time()?;
        if denied {
            let cleanup = self.close();
            let poll = self.control.poll(now);
            cleanup?;
            poll.map_err(|_| Error::Uncertain)?;
            return Err(Error::Denied);
        }
        // Physical observation and expiry progress independently of I/O.
        if self.control.poll(now).is_err() {
            self.close()?;
            return Err(Error::Uncertain);
        }
        // Poll may perform bounded physical I/O. Never use its old sample
        // to accept a frame or deliver a reply beyond the frame deadline.
        let now = self.time()?;
        let Some(peer) = self.peer.as_mut() else {
            return Ok(Progress::Idle);
        };
        let step = peer.step(&mut self.control, &mut self.authority, now);
        match step {
            Ok(Progress::Disconnected) => {
                self.close()?;
                Ok(Progress::Disconnected)
            }
            Ok(p) => Ok(p),
            Err(e) => {
                self.close()?;
                Err(e)
            }
        }
    }
}
impl<H: Host, A: Authority, S: Read + Write> Drop for Worker<H, A, S> {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

#[cfg(all(target_os = "linux", feature = "claude-linux-ipc-lab"))]
pub mod linux;

#[cfg(all(windows, feature = "claude-windows-ipc-lab"))]
pub mod windows;
