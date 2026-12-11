//! Linux-only trusted gate. The parent attaches this exact owned child
//! to an exclusive cgroup. Only then may the child exec Codex in place.
//! No stdin handshake, fork, shell, credential reads or arbitrary argv.
//! A trusted installation and restricted migration are prerequisites;
//! this is not clone3(CLONE_INTO_CGROUP) or a general security sandbox.
#[cfg(target_os = "linux")]
mod linux {
    use std::{fs::{self, File}, io::{self, Read}, os::unix::{fs::MetadataExt, process::CommandExt},
        path::{Path, PathBuf}, process::Command, time::{Duration, Instant}};

    const MAX_CONTROL_BYTES: u64 = 256 * 1024;
    fn invalid() -> io::Error { io::Error::new(io::ErrorKind::InvalidInput, "invalid launch gate") }
    fn check_path(path: &Path, dev: u64, ino: u64) -> io::Result<()> {
        let root = Path::new("/sys/fs/cgroup");
        if path == root || !path.starts_with(root) || fs::canonicalize(path)? != path {
            return Err(invalid());
        }
        let meta = fs::symlink_metadata(path)?;
        if !meta.is_dir() || meta.dev() != dev || meta.ino() != ino { return Err(invalid()); }
        Ok(())
    }
    fn contains_pid(text: &str, pid: u32) -> io::Result<bool> {
        let mut found = false;
        for line in text.lines() {
            let id = line.parse::<u32>().map_err(|_| invalid())?;
            if id == 0 { return Err(invalid()); }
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
        file.take(MAX_CONTROL_BYTES + 1).read_to_string(&mut content)?;
        if content.len() as u64 > MAX_CONTROL_BYTES { return Err(invalid()); }
        contains_pid(&content, pid)
    }
    fn number(value: std::ffi::OsString) -> io::Result<u64> {
        value.to_str().ok_or_else(invalid)?.parse::<u64>().map_err(|_| invalid())
    }
    pub fn run() -> io::Result<()> {
        let mut args = std::env::args_os().skip(1);
        let path = PathBuf::from(args.next().ok_or_else(invalid)?);
        let dev = number(args.next().ok_or_else(invalid)?)?;
        let ino = number(args.next().ok_or_else(invalid)?)?;
        let target = PathBuf::from(args.next().ok_or_else(invalid)?);
        if args.next().is_some() || !target.is_absolute() || fs::canonicalize(&target)? != target
            || !fs::symlink_metadata(&target)?.is_file() || std::env::current_exe()? == target {
            return Err(invalid());
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if Instant::now() >= deadline {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "launch gate expired"));
            }
            check_path(&path, dev, ino)?;
            if member(&path, std::process::id())? {
                check_path(&path, dev, ino)?;
                // exec replaces this same PID; inherited stdin/stdout are
                // untouched. The parent retains its original child handle.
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
        fn root_or_non_cgroup_is_never_a_gate() {
            assert!(check_path(Path::new("/sys/fs/cgroup"), 0, 0).is_err());
            assert!(check_path(Path::new("/tmp"), 0, 0).is_err());
        }
    }
}

fn main() {
    #[cfg(target_os = "linux")]
    if linux::run().is_ok() { return; }
    // Never log executable/profile paths, environment or provider data.
    std::process::exit(125);
}
