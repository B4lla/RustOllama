//! Local human terminal panel adapter. Only trusted native application code
//! may call these functions. This is not a GUI widget, IPC endpoint, human
//! authentication mechanism or a route for models, web content or automation.
use super::screen::{Cell, Screen};
use super::{Clock, Error, HumanGesture, Phase, Status, Surface, Transport, View, WriteProgress};
use crate::claude::manual::terminal_access::{Binding, Observation};

/// One physical key event, not a string of pasted text or an arbitrary VT
/// payload. Control keys are explicit and cannot be synthesized from output.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Text(char),
    Enter,
    Backspace,
    Tab,
    Escape,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    Delete,
    PageUp,
    PageDown,
    Interrupt,
    EndOfInput,
}
/// Trusted in-process events only. Deliberately no serde or Debug: a key
/// may contain sensitive login input. The broker authenticates the native
/// event before any of these values may be passed to the supervisor.
pub enum LocalAction {
    Key(Key),
    Resize { rows: u16, cols: u16 },
}
impl LocalAction {
    pub fn valid(&self) -> bool {
        match self {
            Self::Key(Key::Text(c)) => !c.is_control(),
            Self::Key(_) => true,
            Self::Resize { rows, cols } => *rows > 0 && *rows <= 80 && *cols > 0 && *cols <= 240,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalResult {
    Key(WriteProgress),
    Resized,
}
impl Key {
    fn encode(self, buf: &mut [u8; 8]) -> Result<&[u8], Error> {
        let fixed: &[u8] = match self {
            Self::Text(c) => {
                if c.is_control() {
                    return Err(Error::Denied);
                }
                return Ok(c.encode_utf8(buf).as_bytes());
            }
            Self::Enter => b"\r",
            Self::Backspace => b"\x7f",
            Self::Tab => b"\t",
            Self::Escape => b"\x1b",
            Self::Up => b"\x1b[A",
            Self::Down => b"\x1b[B",
            Self::Right => b"\x1b[C",
            Self::Left => b"\x1b[D",
            Self::Home => b"\x1b[H",
            Self::End => b"\x1b[F",
            Self::Delete => b"\x1b[3~",
            Self::PageUp => b"\x1b[5~",
            Self::PageDown => b"\x1b[6~",
            Self::Interrupt => b"\x03",
            Self::EndOfInput => b"\x04",
        };
        buf[..fixed.len()].copy_from_slice(fixed);
        Ok(&buf[..fixed.len()])
    }
}
/// The renderer is called synchronously with a borrowed visible grid only.
/// It must not retain/capture/export cells or return raw terminal contents.
pub trait Painter {
    fn paint(
        &mut self,
        cells: &[Cell],
        rows: usize,
        cols: usize,
        cursor: (usize, usize),
    ) -> Result<(), Error>;
    fn clear(&mut self) -> Result<(), Error>;
    /// Existing painters remain compatible; a native widget may hide the
    /// cursor without inventing a sentinel coordinate or copying the grid.
    fn cursor_visible(&mut self, _visible: bool) -> Result<(), Error> {
        Ok(())
    }
}
/// Owns the sealed surface, screen and transport together. Neither the
/// backing PTY nor mutable screen is returned to the UI.
pub struct Panel<T: Transport, C: Clock> {
    surface: Surface<T, Screen, C>,
}
impl<T: Transport, C: Clock> Panel<T, C> {
    pub fn new(
        binding: Binding,
        transport: T,
        clock: C,
        rows: usize,
        cols: usize,
    ) -> Result<Self, Error> {
        let mut transport = transport;
        let screen = match Screen::new(rows, cols) {
            Ok(screen) => screen,
            Err(_) => {
                let _ = transport.request_close();
                return Err(Error::Limit);
            }
        };
        Ok(Self {
            surface: Surface::new(binding, transport, screen, clock)?,
        })
    }
    pub fn status(&self) -> Status {
        self.surface.status()
    }
    pub fn observation(&self) -> Observation {
        self.surface.observation()
    }
    /// Must be invoked only by the native supervisor after persisted resume
    /// acknowledgment, never as a direct UI button or inferred from status.
    pub fn grant(&mut self, binding: &Binding, until_ms: u64) -> Result<Observation, Error> {
        self.surface.grant(binding, until_ms)
    }
    /// The OS/UI input boundary supplies the exact binding and unique
    /// physical-event sequence; this adapter never generates a new sequence
    /// for a partial write or retries Pending. No paste or bulk input path.
    pub fn key(
        &mut self,
        binding: &Binding,
        sequence: u64,
        key: Key,
    ) -> Result<WriteProgress, Error> {
        let mut buf = [0u8; 8];
        let result = match key.encode(&mut buf) {
            Ok(bytes) => {
                let expected = bytes.len();
                match self.surface.submit(HumanGesture {
                    binding,
                    sequence,
                    bytes,
                }) {
                    // A partial UTF-8/control sequence could affect the next
                    // gesture. Never send its tail or admit further input.
                    Ok(WriteProgress::Accepted(n)) if n != expected => {
                        Err(self.surface.fail(Error::Uncertain))
                    }
                    other => other,
                }
            }
            Err(e) => Err(e),
        };
        buf.fill(0);
        result
    }
    /// Poll on the owning UI/native worker even when there is no user
    /// input. Painting a stale grant is forbidden: sample the clock again
    /// immediately before borrowing visible cells. Painter failure revokes
    /// the terminal; an independent native custodian still owns the process.
    pub fn tick(&mut self, painter: &mut impl Painter) -> Result<Status, Error> {
        let result = self.surface.poll();
        if let Err(e) = result {
            let _ = painter.clear();
            return Err(e);
        }
        if matches!(self.surface.phase, Phase::Sealed | Phase::HumanOnly) {
            if let Err(e) = self.surface.active_time() {
                let _ = painter.clear();
                return Err(e);
            }
            let (cells, rows, cols) = self.surface.view.visible();
            if painter
                .cursor_visible(self.surface.view.cursor_visible())
                .is_err()
                || painter
                    .paint(cells, rows, cols, self.surface.view.cursor())
                    .is_err()
            {
                let _ = painter.clear();
                return Err(self.surface.fail(Error::Renderer));
            }
        } else if painter.clear().is_err() {
            return Err(self.surface.fail(Error::Renderer));
        }
        Ok(self.surface.status())
    }
    /// Observe local closure even after a latched input/renderer failure.
    /// This does not reset the fault, grant input or establish native
    /// terminal/tree absence. A separate custodian still must prove release.
    pub(in crate::claude::manual) fn closed_for_release(
        &mut self,
        binding: &Binding,
        painter: &mut impl Painter,
    ) -> Result<bool, Error> {
        if binding != &self.surface.binding {
            return Err(Error::Correlation);
        }
        let _ = self.surface.revoke(binding);
        // Retry only independent observations and idempotent view clearing;
        // never retry a write, native close request or provider action.
        let _ = self.surface.poll();
        if !self.surface.view_cleared {
            self.surface.view_cleared = self.surface.view.clear().is_ok();
        }
        let visible_cleared = painter.clear().is_ok();
        let state = self.surface.status();
        Ok(state.eof && state.transport_closed && state.view_cleared && visible_cleared)
    }
    /// Close on disconnect, revocation or owner loss. Clear the actual
    /// painter independently of the in-memory screen and native close ACK.
    pub fn revoke(&mut self, binding: &Binding, painter: &mut impl Painter) -> Result<(), Error> {
        if binding != &self.surface.binding {
            return Err(Error::Correlation);
        }
        let revoked = self.surface.revoke(binding);
        let cleared = painter.clear();
        if cleared.is_err() {
            return Err(self.surface.fail(Error::Renderer));
        }
        revoked
    }
}
#[cfg(all(target_os = "linux", feature = "claude-linux-pty-lab"))]
impl<C: Clock, D: Clock> Panel<super::linux_pty::Master<C>, D> {
    /// Resize both the actual master and its visible grid. New grid is
    /// intentionally cleared (no history/replay/reflow of sensitive cells).
    /// Failure closes instead of exposing mismatched screen/PTY state.
    pub fn resize(
        &mut self,
        binding: &Binding,
        size: super::linux_pty::Size,
        painter: &mut impl Painter,
    ) -> Result<(), Error> {
        if binding != &self.surface.binding {
            return Err(Error::Correlation);
        }
        if let Err(e) = self.surface.active_time() {
            let _ = painter.clear();
            return Err(e);
        }
        let (rows, cols) = size.dimensions();
        let screen = Screen::new(rows, cols).map_err(|_| Error::Limit)?;
        if self.surface.transport.resize(size).is_err() {
            let _ = painter.clear();
            return Err(self.surface.fail(Error::Io));
        }
        self.surface.view = screen;
        if painter.clear().is_err() {
            return Err(self.surface.fail(Error::Renderer));
        }
        if let Err(e) = self.surface.active_time() {
            let _ = painter.clear();
            return Err(e);
        }
        Ok(())
    }
}
