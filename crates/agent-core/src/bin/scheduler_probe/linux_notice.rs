//! Local Linux desktop consumer; fixed system helper and current UID bus.
//! No environment-supplied bus, remote connection, shell, or root execution.
use super::desktop_notice::message;
use super::{File, PathBuf, Read, Result, digest};
use crate::scheduler::durable::sqlite::{NoticeBatch, NoticeSink, SinkResult};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs,
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::Path,
    process::Stdio,
    time::Duration,
};
use tokio::process::Command;

const HELPER: &str = "/usr/bin/notify-send";
const TIMEOUT: Duration = Duration::from_secs(5);
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NoticeConfig {
    pub(super) notify_send_sha256: String,
}
fn parse_uid(status: &str) -> Result<u32> {
    let line = status
        .lines()
        .find(|line| line.starts_with("Uid:"))
        .ok_or("UID unavailable")?;
    let ids = line[4..]
        .split_whitespace()
        .map(str::parse::<u32>)
        .collect::<std::result::Result<Vec<_>, _>>()?;
    // Refuse root, setuid and mismatched filesystem credentials.
    if ids.len() != 4 || ids[0] == 0 || ids.iter().any(|id| *id != ids[0]) {
        return Err("unsupported desktop identity".into());
    }
    Ok(ids[0])
}
fn uid() -> Result<u32> {
    let mut status = String::new();
    File::open("/proc/self/status")?
        .take(65537)
        .read_to_string(&mut status)?;
    if status.len() > 65536 {
        return Err("process status too large".into());
    }
    parse_uid(&status)
}
fn helper(expected: &str) -> Result<PathBuf> {
    digest(expected)?;
    let p = Path::new(HELPER);
    let canonical = p.canonicalize()?;
    if canonical != p {
        return Err("noncanonical helper".into());
    }
    for a in canonical.ancestors() {
        let m = fs::symlink_metadata(a)?;
        if m.uid() != 0 || m.mode() & 0o022 != 0 || (a != canonical && !m.is_dir()) {
            return Err("untrusted helper path".into());
        }
    }
    let m = fs::symlink_metadata(&canonical)?;
    if !m.is_file()
        || m.nlink() != 1
        || m.mode() & 0o111 == 0
        || m.mode() & 0o6000 != 0
        || m.len() == 0
        || m.len() > 16 * 1024 * 1024
    {
        return Err("unsupported helper".into());
    }
    let mut f = File::open(&canonical)?;
    let mut h = Sha256::new();
    let mut b = [0_u8; 65536];
    let mut bytes = 0u64;
    loop {
        let n = f.read(&mut b)?;
        if n == 0 {
            break;
        }
        bytes += n as u64;
        if bytes > m.len() {
            return Err("helper changed".into());
        }
        h.update(&b[..n]);
    }
    if bytes != m.len() || format!("{:x}", h.finalize()) != expected {
        return Err("helper digest mismatch".into());
    }
    Ok(canonical)
}
fn bus(uid: u32) -> Result<PathBuf> {
    let dir = PathBuf::from(format!("/run/user/{uid}"));
    if dir.canonicalize()? != dir {
        return Err("noncanonical session root".into());
    }
    for p in dir.ancestors() {
        let m = fs::symlink_metadata(p)?;
        if !m.is_dir()
            || (p == dir && (m.uid() != uid || m.mode() & 0o077 != 0))
            || (p != dir && (m.uid() != 0 || m.mode() & 0o022 != 0))
        {
            return Err("unsafe session root".into());
        }
    }
    let path = dir.join("bus");
    let m = fs::symlink_metadata(&path)?;
    if !m.file_type().is_socket() || m.uid() != uid {
        return Err("unsupported desktop bus".into());
    }
    Ok(path)
}
pub(super) struct LinuxSink {
    uid: u32,
    helper: PathBuf,
    bus: PathBuf,
    sha: String,
}
impl LinuxSink {
    pub(super) fn prepare(expected: &str) -> Result<Self> {
        let uid = uid()?;
        Ok(Self {
            uid,
            helper: helper(expected)?,
            bus: bus(uid)?,
            sha: expected.into(),
        })
    }
}
impl NoticeSink for LinuxSink {
    async fn submit(&mut self, batch: &NoticeBatch) -> SinkResult {
        let Some(body) = message(batch) else {
            return SinkResult::NoEffect;
        };
        if uid().ok() != Some(self.uid)
            || helper(&self.sha).ok().as_ref() != Some(&self.helper)
            || bus(self.uid).ok().as_ref() != Some(&self.bus)
        {
            return SinkResult::NoEffect;
        }
        let mut cmd = Command::new(&self.helper);
        cmd.env_clear()
            .env(
                "DBUS_SESSION_BUS_ADDRESS",
                format!("unix:path={}", self.bus.display()),
            )
            .env("XDG_RUNTIME_DIR", format!("/run/user/{}", self.uid))
            .env("LANG", "C")
            .current_dir("/")
            .args([
                "--app-name=RustOllama",
                "--",
                "RustOllama scheduled tasks",
                &body,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(_) => return SinkResult::NoEffect,
        };
        match tokio::time::timeout(TIMEOUT, child.wait()).await {
            Ok(Ok(s)) if s.success() => SinkResult::Accepted,
            Ok(Ok(_)) => SinkResult::Unknown,
            _ => {
                let _ = child.start_kill();
                let _ = tokio::time::timeout(TIMEOUT, child.wait()).await;
                SinkResult::Unknown
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_root_and_mixed_uid() {
        assert_eq!(
            parse_uid("Name: test\nUid:\t1000\t1000\t1000\t1000\n").ok(),
            Some(1000)
        );
        for s in [
            "Uid: 0 0 0 0",
            "Uid: 1000 0 0 0",
            "Uid: 1000 1000 1000 1001",
            "Uid: 1000",
            "Name: test",
        ] {
            assert!(parse_uid(s).is_err());
        }
    }
}
