//! Shared execution boundary for explicit native accelerator lab probes.
use sha2::{Digest, Sha256};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, Command};
use tokio::time::timeout;

const MAX_BINARY: u64 = 1024 * 1024 * 1024;
const MAX_STDERR: usize = 1024 * 1024;

pub fn err(message: &'static str) -> io::Error {
    io::Error::other(message)
}

pub fn arg(value: &OsStr) -> io::Result<&str> {
    value.to_str().ok_or_else(|| err("invalid text argument"))
}

fn trusted(path: &Path, dir: bool) -> io::Result<PathBuf> {
    if !path.is_absolute() {
        return Err(err("absolute reviewed path required"));
    }
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink()
        || if dir {
            !metadata.is_dir()
        } else {
            !metadata.is_file()
        }
    {
        return Err(err("invalid path"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return Err(err("reparse path rejected"));
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let forbidden = if dir { 0o077 } else { 0o022 };
        if metadata.permissions().mode() & forbidden != 0 {
            return Err(err("private directory or protected file required"));
        }
    }
    path.canonicalize()
}

pub fn reviewed_directory(raw: &OsStr) -> io::Result<PathBuf> {
    trusted(Path::new(raw), true)
}

/// Verify reviewed local bytes. The operator must keep the file and its parents
/// immutable until the native helper has exited; this is not a filesystem sandbox.
pub fn reviewed_file(
    raw: &OsStr,
    expected: &OsStr,
    size_range: std::ops::RangeInclusive<u64>,
) -> io::Result<(PathBuf, [u8; 32])> {
    let expected = arg(expected)?;
    if expected.len() != 64
        || !expected
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    {
        return Err(err("invalid SHA-256"));
    }
    let path = trusted(Path::new(raw), false)?;
    let file = File::open(&path)?;
    let meta = file.metadata()?;
    let size = meta.len();
    if !meta.is_file() || !size_range.contains(&size) {
        return Err(err("reviewed file size limit"));
    }
    let mut source = file.take(size.saturating_add(1));
    let mut hash = Sha256::new();
    let mut buf = [0; 64 * 1024];
    let mut bytes = 0;
    loop {
        let n = source.read(&mut buf)?;
        if n == 0 {
            break;
        }
        bytes += n as u64;
        hash.update(&buf[..n]);
    }
    let digest = hash.finalize();
    if bytes != size || format!("{digest:x}") != expected {
        return Err(err("reviewed file checksum mismatch"));
    }
    Ok((path, digest.into()))
}

pub fn read_reviewed_capture(raw: &OsStr, limit: usize) -> io::Result<Vec<u8>> {
    let path = trusted(Path::new(raw), false)?;
    let file = File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > limit as u64 {
        return Err(err("capture file size limit"));
    }
    let mut data = Vec::new();
    file.take((limit as u64).saturating_add(1))
        .read_to_end(&mut data)?;
    if data.len() > limit {
        return Err(err("capture file size limit"));
    }
    Ok(data)
}

pub struct Helper {
    executable: PathBuf,
    digest: [u8; 32],
    private_dir: PathBuf,
    deadline: Duration,
}

impl Helper {
    pub fn reviewed(
        executable: &OsStr,
        sha: &OsStr,
        private_dir: &OsStr,
        seconds: &OsStr,
    ) -> io::Result<Self> {
        let seconds = arg(seconds)?
            .parse::<u64>()
            .map_err(|_| err("invalid timeout"))?;
        if !(1..=600).contains(&seconds) {
            return Err(err("timeout outside lab range"));
        }
        let private_dir = trusted(Path::new(private_dir), true)?;
        let (executable, digest) = reviewed_file(executable, sha, 1..=MAX_BINARY)?;
        Ok(Self {
            executable,
            digest,
            private_dir,
            deadline: Duration::from_secs(seconds),
        })
    }

    pub fn executable(&self) -> &Path {
        &self.executable
    }

    pub fn deadline(&self) -> Duration {
        self.deadline
    }

    pub fn digest(&self) -> [u8; 32] {
        self.digest
    }

    pub async fn capture(&self, args: &[&str], stdout_cap: usize) -> io::Result<Vec<u8>> {
        self.capture_with_input(args, stdout_cap, None).await
    }

    /// The caller bounds and verifies these bytes before sending them. Input,
    /// output, stderr and process exit share one deadline and cancellation.
    pub async fn capture_with_input(
        &self,
        args: &[&str],
        stdout_cap: usize,
        input: Option<&[u8]>,
    ) -> io::Result<Vec<u8>> {
        let mut command = Command::new(&self.executable);
        command
            .args(args)
            .current_dir(&self.private_dir)
            .env_clear()
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        // Keep only the operator-reviewed native loader environment, not selectors,
        // driver overrides, proxies, or application credentials.
        for key in [
            "PATH",
            "SystemRoot",
            "WINDIR",
            "TEMP",
            "TMP",
            "TMPDIR",
            "LD_LIBRARY_PATH",
        ] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        let mut child = command
            .spawn()
            .map_err(|_| err("native probe could not start"))?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let result = async {
            let stdout = stdout.ok_or_else(|| err("stdout unavailable"))?;
            let stderr = stderr.ok_or_else(|| err("stderr unavailable"))?;
            tokio::select! {
                biased;
                signal = tokio::signal::ctrl_c() => { signal?; Err(err("cancelled")) }
                result = timeout(self.deadline, async {
                    let (data, _, status, ()) = tokio::try_join!(
                        bounded(stdout, stdout_cap, true), bounded(stderr, MAX_STDERR, false), child.wait(),
                        async {
                            if let Some(bytes) = input {
                                let mut stdin = stdin.ok_or_else(|| err("stdin unavailable"))?;
                                stdin.write_all(bytes).await?;
                                stdin.shutdown().await?;
                            }
                            Ok(())
                        }
                    )?;
                    if !status.success() {
                        return Err(err("native probe failed"));
                    }
                    Ok(data)
                }) => result.map_err(|_| err("deadline exceeded"))?,
            }
        }.await;
        reap_direct_child(&mut child).await?;
        result
    }
}

async fn bounded(
    mut source: impl AsyncRead + Unpin,
    limit: usize,
    keep: bool,
) -> io::Result<Vec<u8>> {
    let mut output = Vec::new();
    let mut total = 0usize;
    let mut buf = [0; 8192];
    loop {
        let count = source.read(&mut buf).await?;
        if count == 0 {
            break;
        }
        total = total
            .checked_add(count)
            .filter(|n| *n <= limit)
            .ok_or_else(|| err("output limit"))?;
        if keep {
            output.extend_from_slice(&buf[..count]);
        }
    }
    Ok(output)
}

async fn reap_direct_child(child: &mut Child) -> io::Result<()> {
    if child.try_wait()?.is_none() {
        child.start_kill()?;
    }
    timeout(Duration::from_secs(5), child.wait())
        .await
        .map_err(|_| err("direct child cleanup uncertain"))??;
    Ok(())
}

// The caller must parse and verify the protocol before publishing. Waiting for
// the direct child does not prove a driver allocation or process tree was released.
pub fn publish(data: &[u8]) -> io::Result<()> {
    io::stdout().lock().write_all(data)
}
