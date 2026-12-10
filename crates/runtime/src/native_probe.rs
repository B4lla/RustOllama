//! Shared execution boundary for explicit native accelerator lab probes.
use sha2::{Digest, Sha256};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt};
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
            return Err(err("private directory or protected executable required"));
        }
    }
    path.canonicalize()
}

fn verify_binary(path: &Path, expected: &str) -> io::Result<()> {
    if expected.len() != 64
        || !expected
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    {
        return Err(err("invalid SHA-256"));
    }
    let file = File::open(path)?;
    let size = file.metadata()?.len();
    if size == 0 || size > MAX_BINARY {
        return Err(err("binary size limit"));
    }
    let mut source = file.take(size + 1);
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
    if bytes != size || format!("{:x}", hash.finalize()) != expected {
        return Err(err("binary checksum mismatch"));
    }
    Ok(())
}

pub struct Helper {
    executable: PathBuf,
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
        let executable = trusted(Path::new(executable), false)?;
        verify_binary(&executable, arg(sha)?)?;
        Ok(Self {
            executable,
            private_dir,
            deadline: Duration::from_secs(seconds),
        })
    }

    pub async fn capture(&self, args: &[&str], stdout_cap: usize) -> io::Result<Vec<u8>> {
        let mut command = Command::new(&self.executable);
        command
            .args(args)
            .current_dir(&self.private_dir)
            .env_clear()
            .stdin(Stdio::null())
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
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let result = async {
            let stdout = stdout.ok_or_else(|| err("stdout unavailable"))?;
            let stderr = stderr.ok_or_else(|| err("stderr unavailable"))?;
            tokio::select! {
                biased;
                signal = tokio::signal::ctrl_c() => { signal?; Err(err("cancelled")) }
                result = timeout(self.deadline, async {
                    let (data, _, status) = tokio::try_join!(
                        bounded(stdout, stdout_cap, true), bounded(stderr, MAX_STDERR, false), child.wait()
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
