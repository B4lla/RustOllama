//! Optional Windows adapter to the reviewed, headless TCP owner verifier.
//! Runs before the GET, on the exact connected tuple, and again before output.
#![cfg(windows)]

use crate::browser_local::{failure, sha};
use ai_tool_broker::web_policy::browser::local_view::digest;
use std::env;
use std::ffi::OsStr;
use std::fs::{File, symlink_metadata};
use std::io::{self, Read};
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf, Prefix};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

pub(crate) struct OwnerCheck {
    exe: PathBuf,
    pid: u32,
    start: u64,
}

fn positive<T: std::str::FromStr>(input: &OsStr) -> Option<T> {
    let value = input.to_str()?;
    if value.starts_with('0') || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

impl OwnerCheck {
    pub(crate) fn new(exe: &OsStr, hash: &OsStr, pid: &OsStr, ticks: &OsStr) -> io::Result<Self> {
        let pid = positive::<u32>(pid)
            .filter(|&p| p > 0 && p <= i32::MAX as u32)
            .ok_or_else(|| failure("invalid reviewed server process ID"))?;
        let start = positive::<u64>(ticks)
            .filter(|&s| s > 0 && s <= i64::MAX as u64)
            .ok_or_else(|| failure("invalid reviewed server start time"))?;
        let exe = reviewed_exe(exe, hash)?;
        Ok(Self {
            exe,
            pid,
            start,
        })
    }

    pub(crate) fn check(
        &self,
        phase: &str,
        port: u16,
        client: u16,
        end: Instant,
    ) -> io::Result<()> {
        let deadline = end.min(Instant::now() + Duration::from_secs(2));
        if Instant::now() >= deadline {
            return Err(failure("preview owner verification deadline expired"));
        }
        let mut command = Command::new(&self.exe);
        command
            .args([
                "--loopback-check",
                &self.pid.to_string(),
                &port.to_string(),
                &self.start.to_string(),
                phase,
                &client.to_string(),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .env_clear();
        if let Some(parent) = self.exe.parent() {
            command.current_dir(parent);
        }
        for name in [
            "SystemRoot",
            "WINDIR",
            "DOTNET_ROOT",
            "DOTNET_ROOT_X64",
            "DOTNET_ROOT_ARM64",
        ] {
            if let Some(value) = env::var_os(name) {
                command.env(name, value);
            }
        }
        let mut child = command
            .spawn()
            .map_err(|_| failure("owner verifier did not start"))?;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    let mut line = Vec::new();
                    if let Some(out) = child.stdout.take() {
                        out.take(64).read_to_end(&mut line)?;
                    }
                    if status.success()
                        && Instant::now() < deadline
                        && (line == b"OWNERSHIP VERIFIED\r\n" || line == b"OWNERSHIP VERIFIED\n")
                    {
                        return Ok(());
                    }
                    return Err(failure(
                        "reviewed localhost process or socket did not match",
                    ));
                }
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(failure("preview owner verifier did not finish in time"));
                }
            }
        }
    }
}

/// Shared local laboratory executable review; not a signature or OS sandbox.
pub(crate) fn reviewed_exe(exe: &OsStr, hash: &OsStr) -> io::Result<PathBuf> {
    let expected = sha(hash
        .to_str()
        .ok_or_else(|| failure("invalid owner verifier digest"))?)?;
    let exe = Path::new(exe);
    if !exe.is_absolute()
        || !matches!(exe.components().next(),
            Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
        || exe.components().any(|c| matches!(c, Component::ParentDir))
        || !exe
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("exe"))
    {
        return Err(failure(
            "owner verifier requires an ordinary absolute Windows executable",
        ));
    }
    for path in exe.ancestors() {
        if symlink_metadata(path)?.file_attributes() & 0x400 != 0 {
            return Err(failure("owner verifier rejects reparse points"));
        }
    }
    const MAX_EXE: u64 = 32 * 1024 * 1024;
    let metadata = symlink_metadata(exe)?;
    if !metadata.is_file() || metadata.len() > MAX_EXE {
        return Err(failure(
            "owner verifier must be a bounded regular executable",
        ));
    }
    let mut bytes = Vec::new();
    File::open(exe)?.take(MAX_EXE + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_EXE || digest(&bytes) != expected {
        return Err(failure("owner verifier digest differs from review"));
    }
    Ok(exe.to_owned())
}
