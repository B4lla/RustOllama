//! Trusted desktop confirmation boundary for browser context. Same-user
//! cooperative executable review, not a signature, ACL or OS sandbox.
use crate::browser_session::HumanReview;
use ai_tool_broker::web_policy::browser::local_view::digest;
use std::{
    ffi::OsStr,
    fs::{File, symlink_metadata},
    io::{self, Read, Write},
    os::windows::fs::MetadataExt,
    path::{Component, Path, PathBuf, Prefix},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

fn failure(message: &str) -> io::Error {
    io::Error::other(message)
}
fn parse_sha(s: &str) -> io::Result<[u8; 32]> {
    if s.len() != 64
        || !s
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(failure("invalid reviewed digest"));
    }
    let mut result = [0; 32];
    for (i, b) in result.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16)
            .map_err(|_| failure("invalid reviewed digest"))?;
    }
    Ok(result)
}
fn hex(hash: [u8; 32]) -> String {
    use std::fmt::Write as _;
    let mut s = String::with_capacity(64);
    for b in hash {
        let _ = write!(s, "{b:02x}");
    }
    s
}
pub fn reviewed_exe(exe: &OsStr, hash: &OsStr) -> io::Result<PathBuf> {
    let expected = parse_sha(
        hash.to_str()
            .ok_or_else(|| failure("invalid owner verifier digest"))?,
    )?;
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

pub struct NativeConfirmation {
    exe: PathBuf,
    hash: String,
}
impl NativeConfirmation {
    pub fn new(exe: &OsStr, hash: &OsStr) -> io::Result<Self> {
        let path = reviewed_exe(exe, hash)?;
        Ok(Self {
            exe: path,
            hash: hash
                .to_str()
                .ok_or_else(|| failure("invalid helper hash"))?
                .to_owned(),
        })
    }
    pub fn confirm(&self, review: HumanReview<'_>) -> io::Result<bool> {
        if review.payload.is_empty()
            || review.payload.len() > 96 * 1024
            || digest(review.payload) != review.payload_sha256
        {
            return Err(failure("invalid context payload"));
        }
        let exe = reviewed_exe(self.exe.as_os_str(), OsStr::new(&self.hash))?;
        let fingerprint = hex(review.request.fingerprint);
        let payload = hex(review.payload_sha256);
        let snapshot = hex(review.ledger_snapshot);
        let mut command = Command::new(&exe);
        command
            .args(["--context-confirm", &fingerprint, &payload, &snapshot])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .env_clear();
        if let Some(parent) = exe.parent() {
            command.current_dir(parent);
        }
        for name in [
            "SystemRoot",
            "WINDIR",
            "DOTNET_ROOT",
            "DOTNET_ROOT_X64",
            "DOTNET_ROOT_ARM64",
            "TEMP",
            "TMP",
        ] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        let mut child = command.spawn()?;
        let (Some(mut input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(failure("confirmation pipes unavailable"));
        };
        let bytes = review.payload.to_vec();
        let writer = thread::spawn(move || input.write_all(&bytes));
        let reader = thread::spawn(move || {
            let mut out = Vec::new();
            output.take(129).read_to_end(&mut out)?;
            Ok::<_, io::Error>(out)
        });
        let until = Instant::now() + Duration::from_secs(45);
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if Instant::now() < until => thread::sleep(Duration::from_millis(10)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
        };
        while (!reader.is_finished() || !writer.is_finished()) && Instant::now() < until {
            thread::sleep(Duration::from_millis(10));
        }
        if Instant::now() >= until || !reader.is_finished() || !writer.is_finished() {
            return Err(failure(
                "confirmation deadline or pipe closure not confirmed",
            ));
        }
        writer
            .join()
            .map_err(|_| failure("confirmation writer failed"))??;
        let reply = reader
            .join()
            .map_err(|_| failure("confirmation reader failed"))??;
        Ok(status.is_some_and(|s| s.success())
            && reply == format!("APPROVED {fingerprint}\n").as_bytes())
    }
}
