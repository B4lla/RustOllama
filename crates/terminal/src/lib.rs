//! F05 trusted, manual process laboratory. Structured runner and optional human PTY are separate.
//! No agent execution or sandbox.
#[cfg(feature = "pty-lab")]
pub mod pty;
pub mod replay;
use ai_tool_broker::{Action, Authorized, Request, Scope};
use sha2::{Digest, Sha256};
use std::{
    fmt,
    fs::{self, File},
    future::Future,
    io::{self, Read},
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{io::AsyncReadExt, process::Command};

// Laboratory caps, not product defaults or measured performance budgets.
pub const MAX_OUTPUT: usize = 1024 * 1024;
pub const MAX_TIMEOUT_MS: u64 = 120_000;
const MAX_EXECUTABLE: u64 = 256 * 1024 * 1024;
const MAX_ARG_BYTES: usize = 32 * 1024;

#[derive(Debug)]
pub enum ExecError {
    InvalidSpec,
    UntrustedPath,
    ChangedExecutable,
    Unauthorized,
    Io(io::Error),
}
impl fmt::Display for ExecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Never print paths, argv, or environment contents by default.
        f.write_str(match self {
            Self::InvalidSpec => "invalid process specification",
            Self::UntrustedPath => "unsupported executable or directory path",
            Self::ChangedExecutable => "executable hash mismatch",
            Self::Unauthorized => "authorization does not match request",
            Self::Io(_) => "process I/O failed",
        })
    }
}
impl std::error::Error for ExecError {}
impl From<io::Error> for ExecError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub timeout_ms: u64,
    pub output_bytes: usize,
}
impl Limits {
    fn validate(self) -> Result<(), ExecError> {
        if self.timeout_ms == 0
            || self.timeout_ms > MAX_TIMEOUT_MS
            || self.output_bytes == 0
            || self.output_bytes > MAX_OUTPUT
        {
            return Err(ExecError::InvalidSpec);
        }
        Ok(())
    }
}

/// Fields are private so checked argv/path/limits cannot change after approval.
/// Do not Debug-log this type; arguments may contain sensitive information.
pub struct PreparedCommand {
    executable: PathBuf,
    cwd: PathBuf,
    argv: Vec<String>,
    expected: [u8; 32],
    limits: Limits,
    request: Request,
}
fn canonical(path: &Path, file: bool) -> Result<PathBuf, ExecError> {
    if !path.is_absolute() {
        return Err(ExecError::UntrustedPath);
    }
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink()
        || (file && !metadata.is_file())
        || (!file && !metadata.is_dir())
    {
        return Err(ExecError::UntrustedPath);
    }
    let resolved = fs::canonicalize(path)?;
    if resolved.to_str().is_none() {
        return Err(ExecError::UntrustedPath);
    }
    Ok(resolved)
}
fn hash_executable(path: &Path) -> Result<[u8; 32], ExecError> {
    let mut file = File::open(path)?;
    if !file.metadata()?.is_file() || file.metadata()?.len() > MAX_EXECUTABLE {
        return Err(ExecError::UntrustedPath);
    }
    let mut buffer = [0u8; 64 * 1024];
    let mut hash = Sha256::new();
    let mut total = 0u64;
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > MAX_EXECUTABLE {
            return Err(ExecError::UntrustedPath);
        }
        hash.update(&buffer[..n]);
    }
    Ok(hash.finalize().into())
}
fn field(hash: &mut Sha256, bytes: &[u8]) {
    hash.update((bytes.len() as u64).to_le_bytes());
    hash.update(bytes);
}

impl PreparedCommand {
    pub fn new(
        scope: Scope,
        executable: &Path,
        cwd: &Path,
        argv: Vec<String>,
        expected: [u8; 32],
        limits: Limits,
    ) -> Result<Self, ExecError> {
        limits.validate()?;
        if argv.len() > 128
            || argv
                .iter()
                .any(|a| a.contains('\0') || a.len() > MAX_ARG_BYTES)
            || argv.iter().map(String::len).sum::<usize>() > MAX_ARG_BYTES
        {
            return Err(ExecError::InvalidSpec);
        }
        let executable = canonical(executable, true)?;
        let cwd = canonical(cwd, false)?;
        // Reject Windows scripts and require a native executable there. This is
        // not an allowlist of safe programs or a guarantee against shell use.
        #[cfg(windows)]
        if !executable
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
        {
            return Err(ExecError::UntrustedPath);
        }
        if hash_executable(&executable)? != expected {
            return Err(ExecError::ChangedExecutable);
        }
        let mut hash = Sha256::new();
        field(
            &mut hash,
            b"ai-terminal/manual/v1;env-clear;stdin-null;no-shell-wrapper",
        );
        field(
            &mut hash,
            executable
                .to_str()
                .ok_or(ExecError::UntrustedPath)?
                .as_bytes(),
        );
        field(
            &mut hash,
            cwd.to_str().ok_or(ExecError::UntrustedPath)?.as_bytes(),
        );
        field(&mut hash, &expected);
        field(&mut hash, &limits.timeout_ms.to_le_bytes());
        field(&mut hash, &(limits.output_bytes as u64).to_le_bytes());
        field(&mut hash, &(argv.len() as u64).to_le_bytes());
        for arg in &argv {
            field(&mut hash, arg.as_bytes());
        }
        let request = Request {
            scope,
            action: Action::Execute,
            fingerprint: hash.finalize().into(),
        };
        Ok(Self {
            executable,
            cwd,
            argv,
            expected,
            limits,
            request,
        })
    }
    pub fn request(&self) -> &Request {
        &self.request
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Exited,
    TimedOut,
    Cancelled,
    OutputLimit,
    IoFailure,
}
/// Captured output is potentially sensitive/untrusted; never auto-log it.
pub struct ExecResult {
    pub spawned: bool,
    pub outcome: Outcome,
    pub exit_code: Option<i32>,
    pub success: bool,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub elapsed_ms: u64,
    pub direct_child_reaped: bool,
}
fn capture(target: &mut Vec<u8>, other_len: usize, bytes: &[u8], cap: usize) -> bool {
    let remaining = cap.saturating_sub(target.len().saturating_add(other_len));
    target.extend_from_slice(&bytes[..bytes.len().min(remaining)]);
    bytes.len() <= remaining
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputStream {
    Stdout,
    Stderr,
}
/// Borrowed retained bytes, no Debug or automatic log. Sequence orders
/// observed pipe reads, not chronological ordering of writes in the child.
pub struct StreamChunk<'a> {
    pub sequence: u64,
    pub stream: OutputStream,
    pub offset: usize,
    pub bytes: &'a [u8],
}
fn deliver(
    target: &mut Vec<u8>,
    other_len: usize,
    bytes: &[u8],
    cap: usize,
    stream: OutputStream,
    sequence: &mut u64,
    observer: &mut impl FnMut(StreamChunk<'_>) -> bool,
) -> Option<Outcome> {
    let offset = target.len();
    let complete = capture(target, other_len, bytes, cap);
    let mut keep = true;
    if target.len() > offset {
        *sequence += 1; // <= MAX_OUTPUT nonempty chunks
        keep = observer(StreamChunk {
            sequence: *sequence,
            stream,
            offset,
            bytes: &target[offset..],
        });
    }
    if !complete {
        Some(Outcome::OutputLimit)
    } else if !keep {
        Some(Outcome::Cancelled)
    } else {
        None
    }
}

/// Only for operator-approved trusted binaries in a disposable private directory.
/// Hash verification is not atomic with spawn. CWD/env_clear are NOT a sandbox.
/// Direct child only: no guarantee about descendants, network, files or resources.
pub async fn execute_trusted<C: Future<Output = ()>>(
    spec: PreparedCommand,
    authorization: Authorized,
    cancel: C,
) -> Result<ExecResult, ExecError> {
    execute_trusted_streaming(spec, authorization, cancel, |_| true).await
}

/// Same manual authorization and bounded capture as execute_trusted.
/// Observer receives only retained bytes, must be fast/nonblocking, and
/// can stop the run by returning false. No durable spool or IPC backpressure.
pub async fn execute_trusted_streaming<C: Future<Output = ()>>(
    spec: PreparedCommand,
    authorization: Authorized,
    cancel: C,
    mut observer: impl FnMut(StreamChunk<'_>) -> bool,
) -> Result<ExecResult, ExecError> {
    tokio::pin!(cancel);
    if canonical(&spec.executable, true)? != spec.executable
        || canonical(&spec.cwd, false)? != spec.cwd
    {
        return Err(ExecError::UntrustedPath);
    }
    if hash_executable(&spec.executable)? != spec.expected {
        return Err(ExecError::ChangedExecutable);
    }
    if !authorization.matches(&spec.request, unix_ms()?) {
        return Err(ExecError::Unauthorized);
    }
    let started = Instant::now();
    // Prioritize an already-ready cancellation before the first spawn.
    // Synchronous path/hash preflight itself is not interruptible.
    tokio::select! {
        biased;
        _ = &mut cancel => return Ok(ExecResult { spawned: false, outcome: Outcome::Cancelled,
            exit_code: None, success: false, stdout: Vec::new(), stderr: Vec::new(),
            elapsed_ms: 0, direct_child_reaped: false }),
        _ = std::future::ready(()) => {}
    }
    let mut child = Command::new(&spec.executable)
        .args(&spec.argv)
        .current_dir(&spec.cwd)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut stdout = child.stdout.take().ok_or(ExecError::InvalidSpec)?;
    let mut stderr = child.stderr.take().ok_or(ExecError::InvalidSpec)?;
    let mut out = Vec::new();
    let mut err = Vec::new();
    let mut out_buf = [0u8; 8192];
    let mut err_buf = [0u8; 8192];
    let (mut out_eof, mut err_eof) = (false, false);
    let mut status = None;
    let deadline = tokio::time::sleep(Duration::from_millis(spec.limits.timeout_ms));
    tokio::pin!(deadline);
    let mut sequence = 0;
    enum Step {
        Wait(io::Result<std::process::ExitStatus>),
        Stdout(io::Result<usize>),
        Stderr(io::Result<usize>),
    }
    let outcome = loop {
        if status.is_some() && out_eof && err_eof {
            break Outcome::Exited;
        }
        // Prioritize cancellation and deadline, but do not always prefer
        // stdout over stderr when both are ready.
        let step = tokio::select! {
            biased;
            _ = &mut cancel => break Outcome::Cancelled,
            _ = &mut deadline => break Outcome::TimedOut,
            step = async {
                tokio::select! {
                    result = child.wait(), if status.is_none() => Step::Wait(result),
                    result = stdout.read(&mut out_buf), if !out_eof => Step::Stdout(result),
                    result = stderr.read(&mut err_buf), if !err_eof => Step::Stderr(result),
                }
            } => step,
        };
        match step {
            Step::Wait(Ok(value)) => status = Some(value),
            Step::Stdout(Ok(0)) => out_eof = true,
            Step::Stderr(Ok(0)) => err_eof = true,
            Step::Stdout(Ok(n)) => {
                if let Some(outcome) = deliver(
                    &mut out,
                    err.len(),
                    &out_buf[..n],
                    spec.limits.output_bytes,
                    OutputStream::Stdout,
                    &mut sequence,
                    &mut observer,
                ) {
                    break outcome;
                }
            }
            Step::Stderr(Ok(n)) => {
                if let Some(outcome) = deliver(
                    &mut err,
                    out.len(),
                    &err_buf[..n],
                    spec.limits.output_bytes,
                    OutputStream::Stderr,
                    &mut sequence,
                    &mut observer,
                ) {
                    break outcome;
                }
            }
            _ => break Outcome::IoFailure,
        }
    };
    drop(stdout);
    drop(stderr);
    if status.is_none() {
        // Bounded cleanup. kill_on_drop remains a last resort, not evidence of reaping.
        let _ = child.start_kill();
        if let Ok(Ok(value)) = tokio::time::timeout(Duration::from_secs(2), child.wait()).await {
            status = Some(value);
        }
    }
    Ok(ExecResult {
        spawned: true,
        outcome,
        exit_code: status.as_ref().and_then(std::process::ExitStatus::code),
        success: outcome == Outcome::Exited
            && status
                .as_ref()
                .is_some_and(std::process::ExitStatus::success),
        stdout: out,
        stderr: err,
        elapsed_ms: started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64,
        direct_child_reaped: status.is_some(),
    })
}

/// Wall-clock time for the manual lab; the production approval clock is pending.
pub fn unix_ms() -> Result<u64, ExecError> {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| ExecError::InvalidSpec)?;
    u64::try_from(duration.as_millis()).map_err(|_| ExecError::InvalidSpec)
}
