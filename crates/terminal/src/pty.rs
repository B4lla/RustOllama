//! Opt-in native PTY experiment for explicitly trusted HUMAN sessions.
//! All session control and destruction are blocking: host owns a dedicated
//! worker, not UI or async runtime thread. The read-only view can be polled
//! independently. Never expose input methods to model/tool dispatch.
use super::{MAX_ARG_BYTES, canonical, field, hash_executable};
use crate::replay::{MAX_REPLAY_BYTES, ReplayBounds, ReplayBuffer, ReplayError, ReplayPage};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use sha2::{Digest, Sha256};
use std::{
    fmt,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[cfg(feature = "vt-lab")]
pub mod display;
#[cfg(all(target_os = "linux", feature = "linux-session-lab"))]
mod linux_session;
pub mod worker;

const MAX_INPUT: usize = 16 * 1024;
const MAX_CLOSE_BUDGET: Duration = Duration::from_secs(15);
const CLOSE_POLL: Duration = Duration::from_millis(10);
const FINAL_OUTPUT_GRACE: Duration = Duration::from_millis(120);
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeStage {
    Open,
    Reader,
    Writer,
    Launch,
    Resize,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Changed,
    Denied,
    Native(NativeStage),
    Io,
    ScopeUnavailable,
    Busy,
    Closed,
    Replay(ReplayError),
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Invalid => "invalid PTY specification",
            Self::Changed => "PTY review changed",
            Self::Denied => "explicit PTY confirmation required",
            Self::Native(NativeStage::Open) => "native PTY could not open",
            Self::Native(NativeStage::Reader) => "native PTY reader unavailable",
            Self::Native(NativeStage::Writer) => "native PTY writer unavailable",
            Self::Native(NativeStage::Launch) => "native PTY child launch failed",
            Self::Native(NativeStage::Resize) => "native PTY resize failed",
            Self::Io => "PTY I/O failed",
            Self::ScopeUnavailable => "reviewed PTY cleanup mode unavailable",
            Self::Busy => "PTY view unavailable",
            Self::Closed => "PTY session closed",
            Self::Replay(_) => "PTY replay rejected",
        })
    }
}
impl std::error::Error for Error {}
impl From<ReplayError> for Error {
    fn from(e: ReplayError) -> Self {
        Self::Replay(e)
    }
}
type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub rows: u16,
    pub cols: u16,
}
impl Size {
    fn native(self) -> Result<PtySize> {
        if !(1..=512).contains(&self.rows) || !(1..=512).contains(&self.cols) {
            return Err(Error::Invalid);
        }
        Ok(PtySize {
            rows: self.rows,
            cols: self.cols,
            pixel_width: 0,
            pixel_height: 0,
        })
    }
}

/// No implicit shell selection, environment inheritance request or lookup
/// via PATH. Not Debug: argv and paths may be sensitive.
pub struct ManualPtySpec {
    executable: PathBuf,
    cwd: PathBuf,
    argv: Vec<String>,
    executable_sha256: [u8; 32],
    size: Size,
    capacity: usize,
    review: [u8; 32],
    linux_session_cleanup: bool,
}
impl ManualPtySpec {
    pub fn new(
        executable: &Path,
        cwd: &Path,
        argv: Vec<String>,
        expected: [u8; 32],
        size: Size,
        capacity: usize,
    ) -> Result<Self> {
        size.native()?;
        if capacity == 0
            || capacity > MAX_REPLAY_BYTES
            || argv.len() > 128
            || argv
                .iter()
                .any(|a| a.contains('\0') || a.len() > MAX_ARG_BYTES)
            || argv.iter().map(String::len).sum::<usize>() > MAX_ARG_BYTES
        {
            return Err(Error::Invalid);
        }
        let executable = canonical(executable, true).map_err(|_| Error::Invalid)?;
        let cwd = canonical(cwd, false).map_err(|_| Error::Invalid)?;
        #[cfg(windows)]
        if !executable
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
        {
            return Err(Error::Invalid);
        }
        if hash_executable(&executable).map_err(|_| Error::Io)? != expected {
            return Err(Error::Changed);
        }
        let mut h = Sha256::new();
        field(&mut h, b"rust-ai-human-pty-v2;env-clear;term-dumb");
        field(
            &mut h,
            executable.to_str().ok_or(Error::Invalid)?.as_bytes(),
        );
        field(&mut h, cwd.to_str().ok_or(Error::Invalid)?.as_bytes());
        field(&mut h, &expected);
        field(&mut h, &size.rows.to_le_bytes());
        field(&mut h, &size.cols.to_le_bytes());
        field(&mut h, &(capacity as u64).to_le_bytes());
        field(&mut h, &(argv.len() as u64).to_le_bytes());
        for arg in &argv {
            field(&mut h, arg.as_bytes());
        }
        Ok(Self {
            executable,
            cwd,
            argv,
            executable_sha256: expected,
            size,
            capacity,
            review: h.finalize().into(),
            linux_session_cleanup: false,
        })
    }
    pub fn review_sha256(&self) -> [u8; 32] {
        self.review
    }
    /// Bind the explicitly selected Linux cleanup scope into the review.
    /// Must be called before showing or confirming the review digest.
    #[cfg(all(target_os = "linux", feature = "linux-session-lab"))]
    pub fn with_linux_session_cleanup(mut self) -> Self {
        if !self.linux_session_cleanup {
            let mut h = Sha256::new();
            field(&mut h, b"rust-ai-pty-linux-session-cleanup-v1");
            field(&mut h, &self.review);
            self.review = h.finalize().into();
            self.linux_session_cleanup = true;
        }
        self
    }

    fn check(&self, reviewed: [u8; 32], confirmed: bool) -> Result<()> {
        if !confirmed {
            return Err(Error::Denied);
        }
        if reviewed != self.review {
            return Err(Error::Changed);
        }
        if canonical(&self.executable, true).map_err(|_| Error::Invalid)? != self.executable
            || canonical(&self.cwd, false).map_err(|_| Error::Invalid)? != self.cwd
            || hash_executable(&self.executable).map_err(|_| Error::Io)? != self.executable_sha256
        {
            return Err(Error::Changed);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReaderState {
    Reading,
    Eof,
    /// Expected PTY hangup on a specifically recognized native error.
    PeerClosed,
    Failed,
}
struct Shared {
    replay: ReplayBuffer,
    state: ReaderState,
    #[cfg(windows)]
    startup_ready: bool,
}
#[derive(Clone)]
pub struct OutputView {
    inner: Arc<Mutex<Shared>>,
}
impl OutputView {
    pub fn bounds(&self) -> Result<(ReplayBounds, ReaderState)> {
        let s = self.inner.lock().map_err(|_| Error::Busy)?;
        Ok((s.replay.bounds(), s.state))
    }
    pub fn page(&self, cursor: u64, limit: usize) -> Result<ReplayPage> {
        Ok(self
            .inner
            .lock()
            .map_err(|_| Error::Busy)?
            .replay
            .page(cursor, limit)?)
    }
}
fn peer_hangup(error: &io::Error) -> bool {
    // Linux PTY master reads report EIO when the slave closes. Do not
    // generalize other Linux I/O failures or other platforms' raw codes.
    #[cfg(target_os = "linux")]
    const LINUX_EIO: i32 = 5;
    #[cfg(target_os = "linux")]
    if error.raw_os_error() == Some(LINUX_EIO) {
        return true;
    }
    error.kind() == io::ErrorKind::BrokenPipe
}

type PtyWriter = Arc<Mutex<Box<dyn Write + Send>>>;

/// portable-pty 0.9 requests ConPTY cursor inheritance. Handle just that
/// finite handshake, before ordinary output, with a fixed origin (1,1).
/// This is not a general VT parser or an output-to-command bridge.
#[cfg(any(windows, test))]
#[derive(Default)]
struct StartupCursor {
    scanned: u8,
    state: u8,
    only_six: bool,
    closed: bool,
}

#[cfg(any(windows, test))]
impl StartupCursor {
    fn observe(&mut self, data: &[u8]) -> bool {
        for &byte in data {
            if self.closed || self.scanned == 128 {
                self.closed = true;
                return false;
            }
            self.scanned += 1;
            match (self.state, byte) {
                (0, 0x1b) => self.state = 1,
                (1, b'[') => self.state = 2,
                (2, b'6') => {
                    self.only_six = true;
                    self.state = 3;
                }
                (2 | 3, 0x30..=0x3f) => {
                    self.only_six = false;
                    self.state = 3;
                }
                (3, b'n') if self.only_six => {
                    self.closed = true;
                    return true;
                }
                (2 | 3, 0x40..=0x7e) => {
                    self.only_six = false;
                    self.state = 0;
                }
                _ => {
                    self.closed = true;
                    return false;
                }
            }
        }
        false
    }
}

fn read_loop(
    mut reader: Box<dyn Read + Send>,
    inner: Arc<Mutex<Shared>>,
    #[cfg(windows)] input: std::sync::Weak<Mutex<Box<dyn Write + Send>>>,
) {
    #[cfg(windows)]
    let mut startup = StartupCursor::default();
    let mut buffer = [0_u8; 8192];
    let state = loop {
        match reader.read(&mut buffer) {
            Ok(0) => break ReaderState::Eof,
            Ok(n) => {
                #[cfg(windows)]
                let replied = startup.observe(&buffer[..n]);
                #[cfg(windows)]
                if replied {
                    let Some(writer) = input.upgrade() else {
                        break ReaderState::PeerClosed;
                    };
                    let Ok(mut writer) = writer.lock() else {
                        break ReaderState::Failed;
                    };
                    if writer
                        .write_all(b"\x1b[1;1R")
                        .and_then(|()| writer.flush())
                        .is_err()
                    {
                        break ReaderState::Failed;
                    }
                }
                let Ok(mut s) = inner.lock() else {
                    return;
                };
                #[cfg(windows)]
                if replied {
                    s.startup_ready = true;
                }
                if s.replay.append(&buffer[..n]).is_err() {
                    break ReaderState::Failed;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) if peer_hangup(&e) => break ReaderState::PeerClosed,
            Err(_) => break ReaderState::Failed,
        }
    };
    if let Ok(mut s) = inner.lock() {
        s.state = state;
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Exit {
    pub code: u32,
    pub signalled: bool,
    pub success: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    pub size: Size,
    pub stop_requested: bool,
    pub exit: Option<Exit>,
    pub reader: ReaderState,
    pub reader_joined: bool,
    pub io_released: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseOutcome {
    /// Direct child exited, writer/master dropped, and the reader joined.
    Confirmed,
    DirectChildUnconfirmed,
    ReaderUnconfirmed,
    NativeFailure,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeCleanup {
    NotRequested,
    /// Two bounded sweeps of the pinned Linux session found no live members
    /// after termination requests. It is not proof about a process tree.
    LinuxSessionObservedEmpty,
    LinuxSessionUnconfirmed,
}

/// Transport closure does not certify complete output or process-tree exit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CloseReport {
    pub outcome: CloseOutcome,
    pub status: Option<Status>,
    pub scope: ScopeCleanup,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CloseBudget(Duration);

impl CloseBudget {
    /// Validate before handing over a live session. An invalid budget
    /// does not consume, signal or drop that session.
    pub fn new(duration: Duration) -> Result<Self> {
        if duration.is_zero() || duration > MAX_CLOSE_BUDGET {
            return Err(Error::Invalid);
        }
        Ok(Self(duration))
    }
}

/// A receipt handle, not a way to send commands to a closing PTY. Native
/// cleanup may outlive a caller deadline; a missing receipt is not success.
pub struct ClosingSession {
    rx: mpsc::Receiver<CloseReport>,
    cached: Option<CloseReport>,
}

impl ClosingSession {
    pub fn poll(&mut self) -> Result<Option<CloseReport>> {
        self.wait(Duration::ZERO)
    }

    pub fn wait(&mut self, timeout: Duration) -> Result<Option<CloseReport>> {
        if timeout > MAX_CLOSE_BUDGET {
            return Err(Error::Invalid);
        }
        if self.cached.is_some() {
            return Ok(self.cached);
        }
        match self.rx.recv_timeout(timeout) {
            Ok(report) => {
                self.cached = Some(report);
                Ok(self.cached)
            }
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(None),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(Error::Io),
        }
    }
}

#[cfg(windows)]
fn native_launch_path(verified: &Path, file: bool) -> Result<PathBuf> {
    use std::path::{Component, Prefix};
    let text = verified.to_str().ok_or(Error::Invalid)?;
    let path = match verified.components().next() {
        Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)) => verified,
        Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::VerbatimDisk(_)) => {
            // Keep the canonical path for the review. Some Win32 APIs
            // reject the extended-length spelling for a working directory.
            Path::new(text.strip_prefix(r"\\?\").ok_or(Error::Invalid)?)
        }
        _ => return Err(Error::Invalid),
    };
    if path.as_os_str().to_string_lossy().encode_utf16().count() >= 260
        || canonical(path, file).map_err(|_| Error::Invalid)? != verified
    {
        return Err(Error::Invalid);
    }
    Ok(path.to_owned())
}

#[cfg(not(windows))]
fn native_launch_path(verified: &Path, _file: bool) -> Result<PathBuf> {
    Ok(verified.to_owned())
}

/// Sole owner of native handles and human input. Read-only OutputView has
/// no process/input authority. One reader thread per explicitly opened PTY.
/// Do not create sessions for hidden or blank tabs.
pub struct Session {
    child: Box<dyn Child + Send + Sync>,
    writer: Option<PtyWriter>,
    master: Option<Box<dyn MasterPty + Send>>,
    reader: Option<JoinHandle<()>>,
    view: OutputView,
    size: Size,
    stop_requested: bool,
    exit: Option<Exit>,
    #[cfg(all(target_os = "linux", feature = "linux-session-lab"))]
    anchor: Option<linux_session::Anchor>,
}
impl Session {
    pub fn open(spec: ManualPtySpec, reviewed: [u8; 32], confirmed: bool) -> Result<Self> {
        spec.check(reviewed, confirmed)?;
        if spec.linux_session_cleanup {
            #[cfg(all(target_os = "linux", feature = "linux-session-lab"))]
            linux_session::preflight()?;
            #[cfg(not(all(target_os = "linux", feature = "linux-session-lab")))]
            return Err(Error::ScopeUnavailable);
        }
        let executable = native_launch_path(&spec.executable, true)?;
        let cwd = native_launch_path(&spec.cwd, false)?;
        let pair = native_pty_system()
            .openpty(spec.size.native()?)
            .map_err(|_| Error::Native(NativeStage::Open))?;
        let reader = pair
            .master
            .try_clone_reader()
            .map_err(|_| Error::Native(NativeStage::Reader))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|_| Error::Native(NativeStage::Writer))?;
        let writer = Arc::new(Mutex::new(writer));
        #[cfg(windows)]
        let bootstrap_input = Arc::downgrade(&writer);
        let view = OutputView {
            inner: Arc::new(Mutex::new(Shared {
                replay: ReplayBuffer::new(spec.capacity)?,
                state: ReaderState::Reading,
                #[cfg(windows)]
                startup_ready: false,
            })),
        };
        let mut cmd = CommandBuilder::new(executable);
        cmd.args(&spec.argv);
        cmd.cwd(cwd);
        cmd.env_clear();
        // A fixed nonsecret entry also avoids an empty Unicode environment
        // block on portable-pty 0.9's Windows launcher. No inherited values.
        cmd.env("TERM", "dumb");
        // Start the reader before spawn. A thread creation failure cannot
        // leave a child behind. If spawn fails, handles drop; the reader may
        // still be blocked in a native call until the platform closes it.
        let inner = Arc::clone(&view.inner);
        let reader = thread::Builder::new()
            .name("rust-ai-pty-read".into())
            .spawn(move || {
                read_loop(
                    reader,
                    inner,
                    #[cfg(windows)]
                    bootstrap_input,
                );
            })
            .map_err(|_| Error::Io)?;
        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|_| Error::Native(NativeStage::Launch))?;
        drop(pair.slave);
        #[cfg(all(target_os = "linux", feature = "linux-session-lab"))]
        let (child, anchor) = if spec.linux_session_cleanup {
            match linux_session::Anchor::bind(child.process_id()) {
                Ok(anchor) => (child, Some(anchor)),
                Err(error) => {
                    let mut child = child;
                    let _ = child.kill();
                    let _ = child.try_wait();
                    return Err(error);
                }
            }
        } else {
            (child, None)
        };
        Ok(Self {
            child,
            writer: Some(writer),
            master: Some(pair.master),
            reader: Some(reader),
            view,
            size: spec.size,
            stop_requested: false,
            exit: None,
            #[cfg(all(target_os = "linux", feature = "linux-session-lab"))]
            anchor,
        })
    }
    pub fn output_view(&self) -> OutputView {
        self.view.clone()
    }
    fn update_exit(&mut self) -> Result<()> {
        if self.exit.is_none() {
            #[cfg(all(target_os = "linux", feature = "linux-session-lab"))]
            if let Some(anchor) = &self.anchor {
                self.exit = anchor.observe_exit()?;
                return Ok(());
            }
            if let Some(status) = self.child.try_wait().map_err(|_| Error::Io)? {
                self.exit = Some(Exit {
                    code: status.exit_code(),
                    signalled: status.signal().is_some(),
                    success: status.success(),
                });
            }
        }
        Ok(())
    }
    fn join_finished(&mut self) -> Result<()> {
        if self.reader.as_ref().is_some_and(|r| r.is_finished()) {
            let r = self.reader.take().ok_or(Error::Io)?;
            if r.join().is_err() {
                if let Ok(mut s) = self.view.inner.lock() {
                    s.state = ReaderState::Failed;
                }
                return Err(Error::Io);
            }
        }
        Ok(())
    }
    pub fn poll(&mut self) -> Result<Status> {
        self.update_exit()?;
        self.join_finished()?;
        Ok(Status {
            size: self.size,
            stop_requested: self.stop_requested,
            exit: self.exit,
            reader: self.view.bounds()?.1,
            reader_joined: self.reader.is_none(),
            io_released: self.writer.is_none() && self.master.is_none(),
        })
    }
    fn ready_for_controls(&self) -> Result<bool> {
        #[cfg(windows)]
        {
            let shared = self.view.inner.lock().map_err(|_| Error::Busy)?;
            Ok(shared.startup_ready)
        }
        #[cfg(not(windows))]
        {
            Ok(true)
        }
    }
    fn writable(&mut self) -> Result<()> {
        self.update_exit()?;
        if self.exit.is_some() || self.stop_requested || self.master.is_none() {
            return Err(Error::Closed);
        }
        // Human bytes must not occupy the native writer while ConPTY is
        // waiting for its initial cursor reply on that same stream.
        if !self.ready_for_controls()? {
            return Err(Error::Busy);
        }
        Ok(())
    }
    /// Blocking input from a human UI worker, not the structured tool path.
    /// Partial writes can occur on error; never retry the entire input blindly.
    pub fn write_input(&mut self, data: &[u8]) -> Result<()> {
        if data.is_empty() || data.len() > MAX_INPUT {
            return Err(Error::Invalid);
        }
        self.writable()?;
        let w = self.writer.as_ref().ok_or(Error::Closed)?;
        let mut w = w.lock().map_err(|_| Error::Io)?;
        w.write_all(data)
            .and_then(|()| w.flush())
            .map_err(|_| Error::Io)
    }
    /// Send ETX to the terminal, not a guarantee of OS signal delivery.
    pub fn interrupt_input(&mut self) -> Result<()> {
        self.write_input(&[3])
    }
    pub fn resize(&mut self, size: Size) -> Result<()> {
        let native = size.native()?;
        self.writable()?;
        self.master
            .as_ref()
            .ok_or(Error::Closed)?
            .resize(native)
            .map_err(|_| Error::Native(NativeStage::Resize))?;
        self.size = size;
        Ok(())
    }
    /// Request termination of the direct child; not a tree kill, wait or
    /// proof of exit. Host must continue polling and track unresolved exits.
    pub fn request_stop(&mut self) -> Result<()> {
        self.update_exit()?;
        if self.exit.is_some() || self.stop_requested {
            return Ok(());
        }
        #[cfg(all(target_os = "linux", feature = "linux-session-lab"))]
        if let Some(anchor) = &self.anchor {
            anchor.stop()?;
            self.stop_requested = true;
            return Ok(());
        }
        self.child.kill().map_err(|_| Error::Io)?;
        self.stop_requested = true;
        Ok(())
    }
    /// Hand off ownership to a dedicated closer. It requests direct-child
    /// termination if the child has not already exited. Session-scope
    /// cleanup is only attempted in the separately reviewed Linux mode.
    /// The caller can keep reading OutputView while waiting on the receipt.
    /// Start it on the session owner: a thread-creation failure can still
    /// cause native destruction there. An absent receipt is never a close.
    pub fn start_close(self, budget: CloseBudget) -> Result<ClosingSession> {
        let (tx, rx) = mpsc::channel();
        thread::Builder::new()
            .name("rust-ai-pty-close".into())
            .spawn(move || {
                // Sending occurs after the consumed Session has been dropped.
                let report = close_session(self, budget.0);
                let _ = tx.send(report);
            })
            .map_err(|_| Error::Io)?;
        Ok(ClosingSession { rx, cached: None })
    }

    /// Explicitly release native I/O only after observing direct child exit.
    /// May block on the backend, may discard pending output; never infer EOF.
    pub fn release_io(&mut self) -> Result<()> {
        self.update_exit()?;
        if self.exit.is_none() || self.scope_pending() {
            return Err(Error::Busy);
        }
        self.writer.take();
        self.master.take();
        self.join_finished()
    }

    fn scope_pending(&self) -> bool {
        #[cfg(all(target_os = "linux", feature = "linux-session-lab"))]
        {
            self.anchor.is_some()
        }
        #[cfg(not(all(target_os = "linux", feature = "linux-session-lab")))]
        {
            false
        }
    }

    fn finish_scope(&mut self, _deadline: Instant) -> (ScopeCleanup, Result<()>) {
        #[cfg(all(target_os = "linux", feature = "linux-session-lab"))]
        if let Some(anchor) = self.anchor.take() {
            let scope = anchor.cleanup(_deadline);
            // Undo the peek; after scanning, wait through the actual owner.
            // No session scanning or numerical signaling after this point.
            self.exit = None;
            let reaped = self
                .update_exit()
                .and_then(|()| self.exit.ok_or(Error::Io).map(|_| ()));
            return (scope, reaped);
        }
        (ScopeCleanup::NotRequested, Ok(()))
    }
}
fn close_session(mut session: Session, budget: Duration) -> CloseReport {
    let deadline = Instant::now() + budget;
    let incomplete_scope = if session.scope_pending() {
        ScopeCleanup::LinuxSessionUnconfirmed
    } else {
        ScopeCleanup::NotRequested
    };
    let report = |outcome, status| CloseReport {
        outcome,
        status,
        scope: incomplete_scope,
    };
    if session.request_stop().is_err() {
        return report(CloseOutcome::NativeFailure, session.poll().ok());
    }
    let final_output_until = loop {
        let Ok(status) = session.poll() else {
            return report(CloseOutcome::NativeFailure, None);
        };
        if status.exit.is_some() {
            break deadline.min(Instant::now() + FINAL_OUTPUT_GRACE);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return report(CloseOutcome::DirectChildUnconfirmed, Some(status));
        }
        thread::sleep(remaining.min(CLOSE_POLL));
    };
    let (scope, reaped) = session.finish_scope(deadline);
    let report = |outcome, status| CloseReport {
        outcome,
        status,
        scope,
    };
    if reaped.is_err() {
        return report(CloseOutcome::NativeFailure, None);
    }
    // Give the dedicated reader a bounded head start for trailing output.
    // ConPTY may not deliver EOF until the pseudo console itself closes.
    loop {
        let Ok((_, reader)) = session.view.bounds() else {
            return report(CloseOutcome::NativeFailure, None);
        };
        let remaining = final_output_until.saturating_duration_since(Instant::now());
        if reader != ReaderState::Reading || remaining.is_zero() {
            break;
        }
        thread::sleep(remaining.min(CLOSE_POLL));
    }
    if session.release_io().is_err() {
        return report(CloseOutcome::NativeFailure, session.poll().ok());
    }
    loop {
        let Ok(status) = session.poll() else {
            return report(CloseOutcome::NativeFailure, None);
        };
        if status.reader_joined && status.io_released && status.exit.is_some() {
            return report(CloseOutcome::Confirmed, Some(status));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return report(CloseOutcome::ReaderUnconfirmed, Some(status));
        }
        thread::sleep(remaining.min(CLOSE_POLL));
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // Best effort, not a verified stop/reap; explicit lifecycle above
        // is required. Native destruction and kill can block. No tree claim.
        let _ = self.request_stop();
        if self.scope_pending() {
            let deadline = Instant::now() + FINAL_OUTPUT_GRACE;
            while self.update_exit().is_ok() {
                if self.exit.is_some() {
                    let _ = self.finish_scope(deadline);
                    break;
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    break;
                }
                thread::sleep(remaining.min(CLOSE_POLL));
            }
        } else {
            let _ = self.update_exit();
        }
        self.writer.take();
        self.master.take();
        let _ = self.join_finished();
    }
}

#[cfg(test)]
mod close_tests {
    use super::*;

    #[test]
    fn pending_receipt_is_not_success_and_completed_report_remains_stable() {
        let (tx, rx) = mpsc::channel();
        let mut close = ClosingSession { rx, cached: None };
        assert_eq!(close.poll(), Ok(None));
        let report = CloseReport {
            outcome: CloseOutcome::DirectChildUnconfirmed,
            status: None,
            scope: ScopeCleanup::NotRequested,
        };
        assert!(tx.send(report).is_ok());
        drop(tx);
        assert_eq!(close.poll(), Ok(Some(report)));
        assert_eq!(close.poll(), Ok(Some(report)));
        assert_eq!(
            close.wait(MAX_CLOSE_BUDGET + Duration::from_secs(1)),
            Err(Error::Invalid)
        );
    }

    #[test]
    fn cursor_bootstrap_responds_once_and_only_before_ordinary_output() {
        let mut startup = StartupCursor::default();
        assert!(!startup.observe(b"\x1b[?25l\x1b["));
        assert!(!startup.observe(b"6"));
        assert!(startup.observe(b"n"));
        assert!(!startup.observe(b"\x1b[6n"));
        let mut after_text = StartupCursor::default();
        assert!(!after_text.observe(b"sample"));
        assert!(!after_text.observe(b"\x1b[6n"));
        let mut wrong_query = StartupCursor::default();
        assert!(!wrong_query.observe(b"\x1b[66n"));
        assert!(!wrong_query.observe(b"\x1b[?6n"));
    }

    #[test]
    fn close_budget_cannot_be_zero_or_unbounded() {
        assert_eq!(CloseBudget::new(Duration::ZERO), Err(Error::Invalid));
        assert_eq!(
            CloseBudget::new(MAX_CLOSE_BUDGET + Duration::from_secs(1)),
            Err(Error::Invalid)
        );
        assert!(CloseBudget::new(MAX_CLOSE_BUDGET).is_ok());
    }
}
