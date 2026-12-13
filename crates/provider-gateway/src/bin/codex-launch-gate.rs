//! Reviewed native launch gate for Linux and Windows. The parent first
//! assigns the helper to its dedicated group and then authorizes release
//! over a private stdio handshake. No RPC, shell, credential reads or
//! arbitrary provider argv. Trusted installation and restricted migration
//! are prerequisites; this is not atomic kernel process creation.
#[cfg(target_os = "linux")]
mod linux {
    use std::{
        fs::{self, File},
        io::{self, Read, Write},
        os::unix::{fs::MetadataExt, process::CommandExt},
        path::{Path, PathBuf},
        process::Command,
        time::{Duration, Instant},
    };

    use sha2::{Digest as _, Sha256};
    const MAX_CONTROL_BYTES: u64 = 256 * 1024;
    const MAX_EXECUTABLE: u64 = 512 * 1024 * 1024;
    fn invalid() -> io::Error {
        io::Error::new(io::ErrorKind::InvalidInput, "invalid launch gate")
    }
    fn check_path(path: &Path, dev: u64, ino: u64) -> io::Result<()> {
        let root = Path::new("/sys/fs/cgroup");
        if path == root || !path.starts_with(root) || fs::canonicalize(path)? != path {
            return Err(invalid());
        }
        let meta = fs::symlink_metadata(path)?;
        if !meta.is_dir() || meta.dev() != dev || meta.ino() != ino {
            return Err(invalid());
        }
        Ok(())
    }
    fn contains_pid(text: &str, pid: u32) -> io::Result<bool> {
        let mut found = false;
        for line in text.lines() {
            let id = line.parse::<u32>().map_err(|_| invalid())?;
            if id == 0 {
                return Err(invalid());
            }
            found |= id == pid;
        }
        Ok(found)
    }
    fn member(path: &Path, pid: u32) -> io::Result<bool> {
        let control = path.join("cgroup.procs");
        let file = File::open(&control)?;
        let meta = file.metadata()?;
        let link = fs::symlink_metadata(&control)?;
        if !link.is_file() || meta.dev() != link.dev() || meta.ino() != link.ino() {
            return Err(invalid());
        }
        let mut content = String::new();
        file.take(MAX_CONTROL_BYTES + 1)
            .read_to_string(&mut content)?;
        if content.len() as u64 > MAX_CONTROL_BYTES {
            return Err(invalid());
        }
        contains_pid(&content, pid)
    }
    fn number(value: std::ffi::OsString) -> io::Result<u64> {
        value
            .to_str()
            .ok_or_else(invalid)?
            .parse::<u64>()
            .map_err(|_| invalid())
    }
    fn digest(value: std::ffi::OsString) -> io::Result<[u8; 32]> {
        let value = value.to_str().ok_or_else(invalid)?;
        if value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(invalid());
        }
        let mut result = [0; 32];
        for (i, byte) in result.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&value[2 * i..2 * i + 2], 16).map_err(|_| invalid())?;
        }
        if result == [0; 32] {
            return Err(invalid());
        }
        Ok(result)
    }
    fn verify_binary(target: &Path, expected: [u8; 32], deadline: Instant) -> io::Result<()> {
        let mut file = File::open(target)?;
        let meta = file.metadata()?;
        let link = fs::symlink_metadata(target)?;
        if !meta.is_file()
            || !link.is_file()
            || meta.dev() != link.dev()
            || meta.ino() != link.ino()
            || meta.len() > MAX_EXECUTABLE
        {
            return Err(invalid());
        }
        let mut total = 0u64;
        let mut hash = Sha256::new();
        let mut bytes = [0; 65536];
        loop {
            if Instant::now() >= deadline {
                return Err(invalid());
            }
            let n = file.read(&mut bytes)?;
            if n == 0 {
                break;
            }
            total += n as u64;
            if total > MAX_EXECUTABLE {
                return Err(invalid());
            }
            hash.update(&bytes[..n]);
        }
        let actual: [u8; 32] = hash.finalize().into();
        let current = fs::symlink_metadata(target)?;
        if actual != expected
            || total != meta.len()
            || !current.is_file()
            || current.dev() != meta.dev()
            || current.ino() != meta.ino()
            || current.len() != total
        {
            return Err(invalid());
        }
        Ok(())
    }
    pub fn run() -> io::Result<()> {
        let mut args = std::env::args_os().skip(1);
        let path = PathBuf::from(args.next().ok_or_else(invalid)?);
        let dev = number(args.next().ok_or_else(invalid)?)?;
        let ino = number(args.next().ok_or_else(invalid)?)?;
        let target = PathBuf::from(args.next().ok_or_else(invalid)?);
        let expected = digest(args.next().ok_or_else(invalid)?)?;
        let fingerprint = digest(args.next().ok_or_else(invalid)?)?;
        if args.next().is_some()
            || !target.is_absolute()
            || fs::canonicalize(&target)? != target
            || !fs::symlink_metadata(&target)?.is_file()
            || std::env::current_exe()? == target
        {
            return Err(invalid());
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "launch gate expired",
                ));
            }
            check_path(&path, dev, ino)?;
            if member(&path, std::process::id())? {
                // Parent owns the pipe and sends no RPC until ACK. EOF or
                // wrong release means no provider exec. A blocked read is
                // bounded by the parent's supervised deadline/kill.
                let mut frame = [0; 40];
                std::io::stdin().read_exact(&mut frame)?;
                if &frame[..8] != b"RACDX01!" || frame[8..] != fingerprint {
                    return Err(invalid());
                }
                let deadline = Instant::now() + Duration::from_secs(3);
                verify_binary(&target, expected, deadline)?;
                check_path(&path, dev, ino)?;
                if Instant::now() >= deadline || !member(&path, std::process::id())? {
                    return Err(invalid());
                }
                {
                    let mut out = std::io::stdout().lock();
                    out.write_all(b"RACDXOK!")?;
                    out.flush()?;
                }
                // exec replaces this same PID. Stdio is inherited after
                // the one private release frame, no provider RPC consumed.
                return Err(Command::new(&target).arg("app-server").exec());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn membership_is_exact_and_rejects_malformed_entries() {
            assert!(matches!(contains_pid("12\n123\n", 12), Ok(true)));
            assert!(matches!(contains_pid("123\n", 12), Ok(false)));
            assert!(contains_pid("0\n", 12).is_err());
            assert!(contains_pid("bad\n", 12).is_err());
        }
        #[test]
        fn binary_digest_is_exact_and_checked_before_exec() {
            assert!(digest("0".repeat(64).into()).is_err());
            assert!(digest("g".repeat(64).into()).is_err());
            assert!(digest("ab".repeat(32).into()).is_ok_and(|d| d == [0xab; 32]));
            let dir = match tempfile::tempdir() {
                Ok(d) => d,
                Err(e) => panic!("{e}"),
            };
            let path = dir.path().join("fixture");
            assert!(fs::write(&path, b"fixture").is_ok());
            let expected: [u8; 32] = Sha256::digest(b"fixture").into();
            let deadline = Instant::now() + Duration::from_secs(3);
            assert!(verify_binary(&path, expected, deadline).is_ok());
            assert!(fs::write(&path, b"changed").is_ok());
            assert!(verify_binary(&path, expected, deadline).is_err());
            assert!(verify_binary(&path, expected, Instant::now()).is_err());
        }
        #[test]
        fn root_or_non_cgroup_is_never_a_gate() {
            assert!(check_path(Path::new("/sys/fs/cgroup"), 0, 0).is_err());
            assert!(check_path(Path::new("/tmp"), 0, 0).is_err());
        }
    }
}

#[cfg(windows)]
mod windows {
    use sha2::{Digest as _, Sha256};
    use std::{
        fs::{self, File},
        io::{self, Read, Write},
        path::{Path, PathBuf},
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    const MAX_EXECUTABLE: u64 = 512 * 1024 * 1024;
    const RELEASE: &[u8; 8] = b"RACDX01!";
    const ACK: &[u8; 8] = b"RACDXOK!";
    fn invalid() -> io::Error {
        io::Error::new(io::ErrorKind::InvalidInput, "invalid launch gate")
    }
    fn digest(value: std::ffi::OsString) -> io::Result<[u8; 32]> {
        let value = value.to_str().ok_or_else(invalid)?;
        if value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(invalid());
        }
        let mut result = [0; 32];
        for (i, byte) in result.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&value[2 * i..2 * i + 2], 16).map_err(|_| invalid())?;
        }
        if result == [0; 32] {
            return Err(invalid());
        }
        Ok(result)
    }
    fn verify_binary(path: &Path, expected: [u8; 32], deadline: Instant) -> io::Result<()> {
        if !path.is_absolute()
            || fs::canonicalize(path)? != path
            || !path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
            || !fs::symlink_metadata(path)?.is_file()
            || std::env::current_exe()? == path
        {
            return Err(invalid());
        }
        let mut file = File::open(path)?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.len() > MAX_EXECUTABLE {
            return Err(invalid());
        }
        let mut hash = Sha256::new();
        let mut total = 0u64;
        let mut bytes = [0; 65536];
        loop {
            if Instant::now() >= deadline {
                return Err(invalid());
            }
            let n = file.read(&mut bytes)?;
            if n == 0 {
                break;
            }
            total += n as u64;
            if total > MAX_EXECUTABLE {
                return Err(invalid());
            }
            hash.update(&bytes[..n]);
        }
        let actual: [u8; 32] = hash.finalize().into();
        if actual != expected || total != meta.len() || fs::metadata(path)?.len() != total {
            return Err(invalid());
        }
        Ok(())
    }
    fn release_matches(frame: &[u8; 40], fingerprint: [u8; 32]) -> bool {
        &frame[..8] == RELEASE && frame[8..] == fingerprint
    }
    pub fn run() -> io::Result<i32> {
        let mut args = std::env::args_os().skip(1);
        let target = PathBuf::from(args.next().ok_or_else(invalid)?);
        let expected = digest(args.next().ok_or_else(invalid)?)?;
        let fingerprint = digest(args.next().ok_or_else(invalid)?)?;
        if args.next().is_some() {
            return Err(invalid());
        }
        // The parent writes only this frame, after assigning this process
        // to the job. No RPC bytes may arrive until the acknowledgment.
        let mut frame = [0; 40];
        std::io::stdin().read_exact(&mut frame)?;
        if !release_matches(&frame, fingerprint) {
            return Err(invalid());
        }
        verify_binary(&target, expected, Instant::now() + Duration::from_secs(3))?;
        {
            let mut out = std::io::stdout().lock();
            out.write_all(ACK)?;
            out.flush()?;
        }
        // Windows cannot exec in place. The helper stays alive and waits
        // on its one child, which inherits the job and original stdio.
        let status = Command::new(&target)
            .arg("app-server")
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::null())
            .status()?;
        Ok(status.code().unwrap_or(125))
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn release_is_exact_and_fingerprint_bound() {
            let mut frame = [0; 40];
            frame[..8].copy_from_slice(RELEASE);
            frame[8..].copy_from_slice(&[7; 32]);
            assert!(release_matches(&frame, [7; 32]));
            assert!(!release_matches(&frame, [8; 32]));
            frame[0] = 0;
            assert!(!release_matches(&frame, [7; 32]));
        }
    }
}

fn main() {
    #[cfg(target_os = "linux")]
    if linux::run().is_ok() {
        return;
    }
    #[cfg(windows)]
    if let Ok(code) = windows::run() {
        std::process::exit(code);
    }
    // Never log executable/profile paths, environment or provider data.
    std::process::exit(125);
}
