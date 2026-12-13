//! Bounded, ephemeral terminal data plane for an authenticated local UI worker.
//! No transcript, replay cursor, model tool, clipboard or IPC command surface.
//! Native transport/renderer adapters must independently enforce their trust
//! boundaries and nonblocking contracts. This is not a ConPTY implementation.
use super::terminal_access::{Access, Binding, Observation};

pub const MAX_INPUT: usize = 4096;
pub const MAX_CHUNK: usize = 8192;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Correlation,
    Denied,
    Expired,
    Clock,
    Sequence,
    Limit,
    Io,
    Renderer,
    Uncertain,
    Closed,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadProgress {
    Data(usize),
    Pending,
    Eof,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteProgress {
    Accepted(usize),
    Pending,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportError {
    Failed,
    UnknownEffect,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewError {
    Failed,
}

/// All calls must be bounded and nonblocking. Native adapters may use
/// dedicated workers but must not retain an unbounded or replayable queue.
/// A close ACK is not proof of process-tree release. The transport must
/// independently enforce the input deadline even if its owner stalls.
pub trait Transport {
    fn read_live(&mut self, buffer: &mut [u8]) -> Result<ReadProgress, TransportError>;
    fn write_human(
        &mut self,
        bytes: &[u8],
        deadline_ms: u64,
    ) -> Result<WriteProgress, TransportError>;
    fn request_close(&mut self) -> Result<(), TransportError>;
    /// True only when the owned terminal routes and handles have closed.
    fn closed(&mut self) -> Result<bool, TransportError>;
}
/// Only a trusted local renderer may implement this trait. Output is
/// untrusted VT: renderer must disable OSC clipboard, hyperlinks with
/// automatic actions, queries that inject input, and other side effects.
/// No recording/export/history; clear the live view on revocation.
pub trait View {
    fn render_live(&mut self, bytes: &[u8]) -> Result<(), ViewError>;
    fn clear(&mut self) -> Result<(), ViewError>;
}
pub trait Clock {
    fn now_ms(&self) -> Result<u64, Error>;
}
/// A shared monotonic time domain for account evidence, broker, daemon and
/// terminal. Clone retains the original epoch; never restore these times
/// from disk or mix samples from distinct daemon incarnations.
#[derive(Clone)]
pub struct SessionClock {
    origin: std::time::Instant,
}
impl SessionClock {
    pub fn new() -> Self {
        Self {
            origin: std::time::Instant::now(),
        }
    }
}
impl Default for SessionClock {
    fn default() -> Self {
        Self::new()
    }
}
impl Clock for SessionClock {
    fn now_ms(&self) -> Result<u64, Error> {
        let elapsed = std::time::Instant::now()
            .checked_duration_since(self.origin)
            .ok_or(Error::Clock)?;
        u64::try_from(elapsed.as_millis()).map_err(|_| Error::Clock)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Sealed,
    HumanOnly,
    Closing,
    Closed,
    Uncertain,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    pub phase: Phase,
    pub can_accept_input: bool,
    pub eof: bool,
    pub view_cleared: bool,
    pub transport_closed: bool,
}
/// Borrowed gesture; no Debug/Clone or serialization. Sequence prevents
/// accidental replay, NOT authentication. Construct only after trusted UI
/// verifies the local user's action; never from model/tool/web content.
pub struct HumanGesture<'a> {
    pub binding: &'a Binding,
    pub sequence: u64,
    pub bytes: &'a [u8],
}
/// Owns the I/O endpoints and view; never returns raw output or the transport.
/// No background thread, hidden retry, buffering, or shell selection.
pub struct Surface<T: Transport, V: View, C: Clock> {
    binding: Binding,
    transport: T,
    view: V,
    clock: C,
    last_now: u64,
    phase: Phase,
    until: Option<u64>,
    last_sequence: u64,
    close_attempted: bool,
    view_cleared: bool,
    eof: bool,
    transport_closed: bool,
    fault: bool,
}
impl<T: Transport, V: View, C: Clock> Surface<T, V, C> {
    pub fn new(binding: Binding, mut transport: T, mut view: V, clock: C) -> Result<Self, Error> {
        let now = match clock.now_ms() {
            Ok(now) => now,
            Err(e) => {
                let _ = view.clear();
                let _ = transport.request_close();
                return Err(e);
            }
        };
        if !binding.valid(&binding.review, &binding.process)
            || binding.review.verified.check(now).is_err()
            || now >= binding.review.expires_at_ms
        {
            let _ = view.clear();
            let _ = transport.request_close();
            return Err(Error::Denied);
        }
        Ok(Self {
            binding,
            transport,
            view,
            clock,
            last_now: now,
            phase: Phase::Sealed,
            until: None,
            last_sequence: 0,
            close_attempted: false,
            view_cleared: false,
            eof: false,
            transport_closed: false,
            fault: false,
        })
    }
    pub fn status(&self) -> Status {
        Status {
            phase: self.phase,
            can_accept_input: self.phase == Phase::HumanOnly
                && self.until.is_some_and(|u| self.last_now < u),
            eof: self.eof,
            view_cleared: self.view_cleared,
            transport_closed: self.transport_closed,
        }
    }
    /// A closed surface still yields Bound/Closed, not independent Absent
    /// evidence. Custodian must prove tree and native terminal absence.
    pub fn observation(&self) -> Observation {
        let access = match (self.phase, self.until) {
            (Phase::Sealed, _) => Access::Sealed,
            (Phase::HumanOnly, Some(until_ms)) if self.last_now < until_ms => {
                Access::HumanOnly { until_ms }
            }
            (Phase::Closed, _) => Access::Closed,
            _ => return Observation::Unknown,
        };
        Observation::Bound {
            binding: self.binding.clone(),
            access,
        }
    }
    fn sample(&mut self) -> Result<u64, Error> {
        match self.clock.now_ms() {
            Ok(now) if now >= self.last_now => {
                self.last_now = now;
                Ok(now)
            }
            _ => {
                self.fault = true;
                let _ = self.begin_close();
                Err(Error::Clock)
            }
        }
    }
    fn active_time(&mut self) -> Result<u64, Error> {
        let now = self.sample()?;
        let limit = match self.phase {
            Phase::Sealed => self.binding.review.expires_at_ms,
            Phase::HumanOnly => self.until.ok_or(Error::Uncertain)?,
            _ => return Err(Error::Closed),
        };
        if now >= limit || self.binding.review.verified.check(now).is_err() {
            let _ = self.begin_close();
            return Err(Error::Expired);
        }
        Ok(now)
    }
    /// One grant only. Supervisor must already have persisted resume ACK;
    /// this local layer does not mint authorization or inspect the journal.
    pub fn grant(&mut self, binding: &Binding, until_ms: u64) -> Result<Observation, Error> {
        if binding != &self.binding {
            return Err(Error::Correlation);
        }
        if self.phase != Phase::Sealed {
            return Err(Error::Denied);
        }
        let now = self.active_time()?;
        let v = &self.binding.review.verified;
        if until_ms <= now || until_ms > v.valid_until_ms || until_ms > v.account.valid_until_ms {
            return Err(Error::Denied);
        }
        self.until = Some(until_ms);
        self.phase = Phase::HumanOnly;
        Ok(self.observation())
    }
    /// Exactly one bounded attempt; partial writes and Pending are reported
    /// to the trusted caller, never queued or automatically retried.
    pub fn submit(&mut self, event: HumanGesture<'_>) -> Result<WriteProgress, Error> {
        if event.binding != &self.binding {
            return Err(Error::Correlation);
        }
        if self.phase != Phase::HumanOnly {
            return Err(Error::Denied);
        }
        self.active_time()?;
        if event.bytes.is_empty() || event.bytes.len() > MAX_INPUT {
            return Err(Error::Limit);
        }
        if event.sequence == 0 || event.sequence <= self.last_sequence {
            return Err(Error::Sequence);
        }
        let deadline = self.until.ok_or(Error::Uncertain)?;
        self.last_sequence = event.sequence;
        let result = match self.transport.write_human(event.bytes, deadline) {
            Ok(WriteProgress::Accepted(n)) if n > 0 && n <= event.bytes.len() => {
                WriteProgress::Accepted(n)
            }
            Ok(WriteProgress::Pending) => WriteProgress::Pending,
            _ => return Err(self.fail(Error::Io)),
        };
        // Effect may already have occurred. Expiry/clock error afterwards
        // closes the surface; caller must never replay the gesture.
        self.active_time()?;
        Ok(result)
    }
    fn fail(&mut self, error: Error) -> Error {
        self.fault = true;
        let _ = self.begin_close();
        error
    }
    fn begin_close(&mut self) -> Result<(), Error> {
        self.until = None;
        if self.close_attempted {
            return if self.fault {
                Err(Error::Uncertain)
            } else {
                Ok(())
            };
        }
        self.close_attempted = true;
        self.phase = Phase::Closing;
        // Both effects attempted independently; a renderer failure must not
        // prevent transport close, and a close failure must not enable input.
        self.view_cleared = self.view.clear().is_ok();
        let requested = self.transport.request_close().is_ok();
        if !self.view_cleared || !requested {
            self.fault = true;
        }
        if self.fault {
            self.phase = Phase::Uncertain;
            Err(Error::Uncertain)
        } else {
            Ok(())
        }
    }
    pub fn revoke(&mut self, binding: &Binding) -> Result<(), Error> {
        if binding != &self.binding {
            return Err(Error::Correlation);
        }
        self.begin_close()
    }
    /// At most one bounded output read, with a temporary stack buffer.
    /// No output API, history, allocation or replay. Sealed may display
    /// live output locally but never accepts input. Closing drains/discards
    /// tail output so ConPTY teardown need not block on a full pipe.
    pub fn poll(&mut self) -> Result<Status, Error> {
        if self.phase == Phase::Closed {
            return Ok(self.status());
        }
        if matches!(self.phase, Phase::Sealed | Phase::HumanOnly) {
            self.active_time()?;
        }
        let mut bytes = [0u8; MAX_CHUNK];
        if !self.eof {
            match self.transport.read_live(&mut bytes) {
                Ok(ReadProgress::Data(n)) if n > 0 && n <= bytes.len() => {
                    let result = if matches!(self.phase, Phase::Sealed | Phase::HumanOnly) {
                        self.active_time().and_then(|_| {
                            self.view
                                .render_live(&bytes[..n])
                                .map_err(|_| Error::Renderer)
                        })
                    } else {
                        Ok(())
                    };
                    // Best effort clearing, not a cryptographic zeroization
                    // guarantee (OS, renderer and compiler copies excluded).
                    bytes.fill(0);
                    if let Err(e) = result {
                        return Err(self.fail(e));
                    }
                }
                Ok(ReadProgress::Pending) => {}
                Ok(ReadProgress::Eof) => {
                    self.eof = true;
                    let _ = self.begin_close();
                }
                _ => {
                    bytes.fill(0);
                    return Err(self.fail(Error::Io));
                }
            }
        }
        if self.close_attempted {
            self.transport_closed = match self.transport.closed() {
                Ok(closed) => closed,
                Err(_) => return Err(self.fail(Error::Io)),
            };
            if self.eof && self.transport_closed && self.view_cleared && !self.fault {
                self.phase = Phase::Closed;
            }
        }
        if self.fault {
            return Err(Error::Uncertain);
        }
        Ok(self.status())
    }
}
impl<T: Transport, V: View, C: Clock> Drop for Surface<T, V, C> {
    fn drop(&mut self) {
        let _ = self.begin_close();
    }
}

/// Bounded local terminal display, not a transcript or model interface.
pub mod screen;

#[cfg(all(target_os = "linux", feature = "claude-linux-pty-lab"))]
pub mod linux_pty;

/// Trusted UI-only typed keyboard and screen painting adapter.
pub mod local_panel;
