//! Opt-in native PTY experiment for explicitly trusted HUMAN sessions.
//! All session control and destruction are blocking: host owns a dedicated
//! worker, not UI or async runtime thread. The read-only view can be polled
//! independently. Never expose input methods to model/tool dispatch.
use super::{canonical, hash_executable, field, MAX_ARG_BYTES};
use crate::replay::{ReplayBuffer, ReplayBounds, ReplayPage, ReplayError, MAX_REPLAY_BYTES};
use portable_pty::{native_pty_system, CommandBuilder, MasterPty, Child, PtySize};
use sha2::{Digest, Sha256};
use std::{fmt, io::{self, Read, Write}, path::{Path, PathBuf}, sync::{Arc, Mutex}, thread::{self, JoinHandle}};

const MAX_INPUT: usize = 16 * 1024;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error { Invalid, Changed, Denied, Native, Io, Busy, Closed, Replay(ReplayError) }
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Invalid => "invalid PTY specification", Self::Changed => "PTY review changed",
            Self::Denied => "explicit PTY confirmation required", Self::Native => "native PTY failed",
            Self::Io => "PTY I/O failed", Self::Busy => "PTY view unavailable",
            Self::Closed => "PTY session closed", Self::Replay(_) => "PTY replay rejected",
        })
    }
}
impl std::error::Error for Error {}
impl From<ReplayError> for Error { fn from(e: ReplayError) -> Self { Self::Replay(e) } }
type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size { pub rows: u16, pub cols: u16 }
impl Size {
    fn native(self) -> Result<PtySize> {
        if !(1..=512).contains(&self.rows) || !(1..=512).contains(&self.cols) { return Err(Error::Invalid); }
        Ok(PtySize { rows: self.rows, cols: self.cols, pixel_width: 0, pixel_height: 0 })
    }
}

/// No implicit shell selection, environment inheritance request or lookup
/// via PATH. Not Debug: argv and paths may be sensitive.
pub struct ManualPtySpec {
    executable: PathBuf, cwd: PathBuf, argv: Vec<String>,
    executable_sha256: [u8; 32], size: Size, capacity: usize, review: [u8; 32],
}
impl ManualPtySpec {
    pub fn new(executable: &Path, cwd: &Path, argv: Vec<String>, expected: [u8; 32],
        size: Size, capacity: usize) -> Result<Self> {
        size.native()?;
        if capacity == 0 || capacity > MAX_REPLAY_BYTES || argv.len() > 128
            || argv.iter().any(|a| a.contains('\0') || a.len() > MAX_ARG_BYTES)
            || argv.iter().map(String::len).sum::<usize>() > MAX_ARG_BYTES { return Err(Error::Invalid); }
        let executable = canonical(executable, true).map_err(|_| Error::Invalid)?;
        let cwd = canonical(cwd, false).map_err(|_| Error::Invalid)?;
        #[cfg(windows)]
        if !executable.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("exe")) {
            return Err(Error::Invalid);
        }
        if hash_executable(&executable).map_err(|_| Error::Io)? != expected { return Err(Error::Changed); }
        let mut h = Sha256::new();
        field(&mut h, b"rust-ai-human-pty-v1;env-clear;term-dumb");
        field(&mut h, executable.to_str().ok_or(Error::Invalid)?.as_bytes());
        field(&mut h, cwd.to_str().ok_or(Error::Invalid)?.as_bytes());
        field(&mut h, &expected);
        field(&mut h, &size.rows.to_le_bytes()); field(&mut h, &size.cols.to_le_bytes());
        field(&mut h, &(capacity as u64).to_le_bytes());
        field(&mut h, &(argv.len() as u64).to_le_bytes());
        for arg in &argv { field(&mut h, arg.as_bytes()); }
        Ok(Self { executable, cwd, argv, executable_sha256: expected, size, capacity, review: h.finalize().into() })
    }
    pub fn review_sha256(&self) -> [u8; 32] { self.review }
    fn check(&self, reviewed: [u8; 32], confirmed: bool) -> Result<()> {
        if !confirmed { return Err(Error::Denied); }
        if reviewed != self.review { return Err(Error::Changed); }
        if canonical(&self.executable, true).map_err(|_| Error::Invalid)? != self.executable
            || canonical(&self.cwd, false).map_err(|_| Error::Invalid)? != self.cwd
            || hash_executable(&self.executable).map_err(|_| Error::Io)? != self.executable_sha256 {
            return Err(Error::Changed);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReaderState { Reading, Eof, Failed }
struct Shared { replay: ReplayBuffer, state: ReaderState }
#[derive(Clone)]
pub struct OutputView { inner: Arc<Mutex<Shared>> }
impl OutputView {
    pub fn bounds(&self) -> Result<(ReplayBounds, ReaderState)> {
        let s = self.inner.lock().map_err(|_| Error::Busy)?;
        Ok((s.replay.bounds(), s.state))
    }
    pub fn page(&self, cursor: u64, limit: usize) -> Result<ReplayPage> {
        Ok(self.inner.lock().map_err(|_| Error::Busy)?.replay.page(cursor, limit)?)
    }
}
fn read_loop(mut reader: Box<dyn Read + Send>, inner: Arc<Mutex<Shared>>) {
    let mut buffer = [0_u8; 8192];
    let state = loop {
        match reader.read(&mut buffer) {
            Ok(0) => break ReaderState::Eof,
            Ok(n) => {
                let Ok(mut s) = inner.lock() else { return; };
                if s.replay.append(&buffer[..n]).is_err() { break ReaderState::Failed; }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            // Some platforms signal hangup via I/O error. Do not silently
            // reinterpret every read failure as a clean end of output.
            Err(_) => break ReaderState::Failed,
        }
    };
    if let Ok(mut s) = inner.lock() { s.state = state; }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Exit { pub code: u32, pub signalled: bool, pub success: bool }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    pub size: Size, pub stop_requested: bool, pub exit: Option<Exit>,
    pub reader: ReaderState, pub reader_joined: bool, pub io_released: bool,
}
/// Sole owner of native handles and human input. Read-only OutputView has
/// no process/input authority. One reader thread per explicitly opened PTY.
/// Do not create sessions for hidden or blank tabs.
pub struct Session {
    child: Box<dyn Child + Send + Sync>,
    writer: Option<Box<dyn Write + Send>>,
    master: Option<Box<dyn MasterPty + Send>>,
    reader: Option<JoinHandle<()>>,
    view: OutputView,
    size: Size, stop_requested: bool, exit: Option<Exit>,
}
impl Session {
    pub fn open(spec: ManualPtySpec, reviewed: [u8; 32], confirmed: bool) -> Result<Self> {
        spec.check(reviewed, confirmed)?;
        let pair = native_pty_system().openpty(spec.size.native()?).map_err(|_| Error::Native)?;
        let reader = pair.master.try_clone_reader().map_err(|_| Error::Native)?;
        let writer = pair.master.take_writer().map_err(|_| Error::Native)?;
        let view = OutputView { inner: Arc::new(Mutex::new(Shared {
            replay: ReplayBuffer::new(spec.capacity)?, state: ReaderState::Reading,
        })) };
        let mut cmd = CommandBuilder::new(&spec.executable);
        cmd.args(&spec.argv); cmd.cwd(&spec.cwd); cmd.env_clear();
        // No claim of full terminal emulation; environment semantics of
        // the platform backend require real validation.
        #[cfg(unix)]
        cmd.env("TERM", "dumb");
        // Start the reader before spawn. A thread creation failure cannot
        // leave a child behind. If spawn fails, handles drop; the reader may
        // still be blocked in a native call until the platform closes it.
        let inner = Arc::clone(&view.inner);
        let reader = thread::Builder::new().name("rust-ai-pty-read".into())
            .spawn(move || read_loop(reader, inner)).map_err(|_| Error::Io)?;
        let child = pair.slave.spawn_command(cmd).map_err(|_| Error::Native)?;
        drop(pair.slave);
        Ok(Self { child, writer: Some(writer), master: Some(pair.master),
            reader: Some(reader), view, size: spec.size, stop_requested: false, exit: None })
    }
    pub fn output_view(&self) -> OutputView { self.view.clone() }
    fn update_exit(&mut self) -> Result<()> {
        if self.exit.is_none() {
            if let Some(status) = self.child.try_wait().map_err(|_| Error::Io)? {
                self.exit = Some(Exit { code: status.exit_code(), signalled: status.signal().is_some(), success: status.success() });
            }
        }
        Ok(())
    }
    fn join_finished(&mut self) -> Result<()> {
        if self.reader.as_ref().is_some_and(|r| r.is_finished()) {
            let r = self.reader.take().ok_or(Error::Io)?;
            if r.join().is_err() {
                if let Ok(mut s) = self.view.inner.lock() { s.state = ReaderState::Failed; }
                return Err(Error::Io);
            }
        }
        Ok(())
    }
    pub fn poll(&mut self) -> Result<Status> {
        self.update_exit()?;
        self.join_finished()?;
        Ok(Status { size: self.size, stop_requested: self.stop_requested, exit: self.exit,
            reader: self.view.bounds()?.1, reader_joined: self.reader.is_none(),
            io_released: self.writer.is_none() && self.master.is_none() })
    }
    fn writable(&mut self) -> Result<()> {
        self.update_exit()?;
        if self.exit.is_some() || self.stop_requested || self.master.is_none() { return Err(Error::Closed); }
        Ok(())
    }
    /// Blocking input from a human UI worker, not the structured tool path.
    /// Partial writes can occur on error; never retry the entire input blindly.
    pub fn write_input(&mut self, data: &[u8]) -> Result<()> {
        if data.is_empty() || data.len() > MAX_INPUT { return Err(Error::Invalid); }
        self.writable()?;
        let w = self.writer.as_mut().ok_or(Error::Closed)?;
        w.write_all(data).and_then(|()| w.flush()).map_err(|_| Error::Io)
    }
    /// Send ETX to the terminal, not a guarantee of OS signal delivery.
    pub fn interrupt_input(&mut self) -> Result<()> { self.write_input(&[3]) }
    pub fn resize(&mut self, size: Size) -> Result<()> {
        let native = size.native()?;
        self.writable()?;
        self.master.as_ref().ok_or(Error::Closed)?.resize(native).map_err(|_| Error::Native)?;
        self.size = size;
        Ok(())
    }
    /// Request termination of the direct child; not a tree kill, wait or
    /// proof of exit. Host must continue polling and track unresolved exits.
    pub fn request_stop(&mut self) -> Result<()> {
        self.update_exit()?;
        if self.exit.is_some() || self.stop_requested { return Ok(()); }
        self.child.kill().map_err(|_| Error::Io)?;
        self.stop_requested = true;
        Ok(())
    }
    /// Explicitly release native I/O only after observing direct child exit.
    /// May block on the backend, may discard pending output; never infer EOF.
    pub fn release_io(&mut self) -> Result<()> {
        self.update_exit()?;
        if self.exit.is_none() { return Err(Error::Busy); }
        self.writer.take();
        self.master.take();
        self.join_finished()
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        // Best effort, not a verified stop/reap; explicit lifecycle above
        // is required. Native destruction and kill can block. No tree claim.
        if self.update_exit().is_ok() && self.exit.is_none() && !self.stop_requested {
            let _ = self.child.kill();
            let _ = self.update_exit();
        }
        self.writer.take();
        self.master.take();
        let _ = self.join_finished();
    }
}
