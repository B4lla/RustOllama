//! Read-only native process observations. Never signals a PID, spawns a
//! program, inspects command lines/environment, or proves tree release.
use super::ProcessRef;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error { Unsupported, Invalid, Missing, Denied, Io, Changed, Limit }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessState { RunningOrSleeping, ZombieOrDead, Other }

/// A sampled identity, not a retained kernel handle. The 64-bit fingerprint
/// binds boot/namespace/start ticks on Linux, creation FILETIME on Windows;
/// not an auth token or retained handle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sample {
    pub process: ProcessRef,
    pub state: ProcessState,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Comparison {
    Same(Sample), Different, NotObserved,
}

/// Obtain a bounded sample on supported OS. Missing is not proof of death.
pub fn sample(pid: u32) -> Result<Sample, Error> {
    #[cfg(target_os = "linux")]
    { linux::sample(pid, None) }
    #[cfg(all(windows, feature = "claude-windows-observation"))]
    { windows::sample(pid, None) }
    #[cfg(not(any(target_os = "linux", all(windows, feature = "claude-windows-observation"))))]
    { let _ = pid; Err(Error::Unsupported) }
}

/// Compare live executable with exact reviewed path (Linux dev/inode;
/// Windows canonical image path, NOT loaded-file identity).
/// No signature or executable hash assertion; never follows deleted paths.
pub fn sample_executable(pid: u32, executable: &Path) -> Result<Sample, Error> {
    #[cfg(target_os = "linux")]
    { linux::sample(pid, Some(executable)) }
    #[cfg(all(windows, feature = "claude-windows-observation"))]
    { windows::sample(pid, Some(executable)) }
    #[cfg(not(any(target_os = "linux", all(windows, feature = "claude-windows-observation"))))]
    { let _ = (pid, executable); Err(Error::Unsupported) }
}
pub fn compare(expected: &ProcessRef) -> Result<Comparison, Error> {
    if expected.pid == 0 || expected.start_identity == 0 { return Err(Error::Invalid); }
    match sample(expected.pid) {
        Ok(s) if &s.process == expected => Ok(Comparison::Same(s)),
        Ok(_) => Ok(Comparison::Different),
        Err(Error::Missing) => Ok(Comparison::NotObserved),
        Err(e) => Err(e),
    }
}

/// A cgroup identity describes a sampled directory, not ownership or a
/// guarantee that no process can join it after observation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroupSample {
    pub device: u64,
    pub inode: u64,
    pub populated: bool,
}
/// Accept only an existing canonical descendant of the standard cgroup v2
/// mount. No directory creation, migration, killing or recursive traversal.
pub fn group_sample(path: &Path) -> Result<GroupSample, Error> {
    #[cfg(target_os = "linux")]
    { linux::group_sample(path) }
    #[cfg(not(target_os = "linux"))]
    { let _ = path; Err(Error::Unsupported) }
}

/// Physical slave identity sampled before ownership is transferred. No
/// descriptor is kept here: retaining a slave would prevent normal PTY EOF.
#[cfg(target_os="linux")]
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct TerminalIdentity{device:u64,inode:u64,rdev:u64}
#[cfg(target_os="linux")]
impl TerminalIdentity{
    pub(in crate::claude::manual) fn from_metadata(m:&std::fs::Metadata)->Result<Self,Error>{
        use std::os::unix::fs::{FileTypeExt,MetadataExt};
        if !m.file_type().is_char_device()||m.rdev()==0||m.rdev()>u64::from(u32::MAX){
            return Err(Error::Invalid);
        }
        Ok(Self{device:m.dev(),inode:m.ino(),rdev:m.rdev()})
    }
}
/// Verify a live process owns the dedicated session/foreground group and
/// that its controlling tty and all three stdio descriptors refer to the
/// exact previously allocated slave. This is observation, not a launch or
/// a proof that a process never executed before being stopped.
#[cfg(target_os="linux")]
pub fn verify_terminal(expected:&ProcessRef,executable:&Path,tty:TerminalIdentity,
    require_stopped:bool)->Result<(),Error>{
    linux::verify_terminal(expected,executable,tty,require_stopped)
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::{fs::{self, File, Metadata}, io::{self, Read}, os::unix::{ffi::OsStrExt, fs::MetadataExt}, path::PathBuf};
    const PROC_LIMIT: usize = 8192;
    const GROUP_LIMIT: usize = 4096;
    fn io_error(e: io::Error) -> Error {
        match e.kind() {
            io::ErrorKind::NotFound => Error::Missing,
            io::ErrorKind::PermissionDenied => Error::Denied,
            _ => Error::Io,
        }
    }
    fn read(path: &Path, max: usize) -> Result<Vec<u8>, Error> {
        let f = File::open(path).map_err(io_error)?;
        let mut bytes = Vec::new();
        f.take((max + 1) as u64).read_to_end(&mut bytes).map_err(io_error)?;
        if bytes.len() > max { return Err(Error::Limit); }
        Ok(bytes)
    }
    fn number(bytes: &[u8]) -> Result<u64, Error> {
        if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_digit) { return Err(Error::Invalid); }
        std::str::from_utf8(bytes).map_err(|_| Error::Invalid)?.parse().map_err(|_| Error::Invalid)
    }
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct Stat { pid: u32, state: ProcessState, start: u64,
        stopped:bool,pgrp:u32,session:u32,tty_nr:i32,tpgid:i32 }
    impl Stat{
        fn terminal_matches(&self,tty:TerminalIdentity,require_stopped:bool)->bool{
            self.state!=ProcessState::ZombieOrDead&&(!require_stopped||self.stopped)&&
                self.pgrp==self.pid&&self.session==self.pid&&
                u32::try_from(self.tpgid).ok()==Some(self.pid)&&
                self.tty_nr!=0&&u64::from(self.tty_nr as u32)==tty.rdev
        }
    }
    fn signed(bytes:&[u8])->Result<i32,Error>{
        let digits=bytes.strip_prefix(b"-").unwrap_or(bytes);
        if digits.is_empty()||!digits.iter().all(u8::is_ascii_digit){return Err(Error::Invalid);}
        std::str::from_utf8(bytes).map_err(|_|Error::Invalid)?.parse().map_err(|_|Error::Invalid)
    }
    fn stat(bytes: &[u8]) -> Result<Stat, Error> {
        // comm can contain spaces, non-UTF8, parentheses and newline.
        // Only parse the numeric prefix and tail after the final ')'.
        let open = bytes.iter().position(|b| *b == b'(').ok_or(Error::Invalid)?;
        let close = bytes.iter().rposition(|b| *b == b')').ok_or(Error::Invalid)?;
        if open < 2 || close <= open || bytes.get(open - 1) != Some(&b' ') ||
            bytes.get(close + 1) != Some(&b' ') { return Err(Error::Invalid); }
        let pid = u32::try_from(number(&bytes[..open-1])?).map_err(|_| Error::Invalid)?;
        let tail = bytes.get(close+2..).ok_or(Error::Invalid)?;
        let mut parts = tail.split(|b| b.is_ascii_whitespace()).filter(|p| !p.is_empty());
        let raw_state=parts.next().ok_or(Error::Invalid)?;
        let state = match raw_state {
            b"R" | b"S" | b"D" | b"I" => ProcessState::RunningOrSleeping,
            b"Z" | b"X" | b"x" => ProcessState::ZombieOrDead,
            [b'T' | b't' | b'P' | b'K' | b'W'] => ProcessState::Other,
            _ => return Err(Error::Invalid),
        };
        // proc stat fields 4–8: ppid, pgrp, session, tty_nr, tpgid.
        let _ppid=number(parts.next().ok_or(Error::Invalid)?)?;
        let pgrp=u32::try_from(number(parts.next().ok_or(Error::Invalid)?)?).map_err(|_|Error::Invalid)?;
        let session=u32::try_from(number(parts.next().ok_or(Error::Invalid)?)?).map_err(|_|Error::Invalid)?;
        let tty_nr=signed(parts.next().ok_or(Error::Invalid)?)?;
        let tpgid=signed(parts.next().ok_or(Error::Invalid)?)?;
        // Field 22 is starttime, after 13 intervening fields.
        let start = number(parts.nth(13).ok_or(Error::Invalid)?)?;
        if pid == 0 || start == 0 { return Err(Error::Invalid); }
        Ok(Stat { pid, state, start,stopped:matches!(raw_state,b"T"|b"t"),pgrp,session,tty_nr,tpgid })
    }
    fn boot() -> Result<Vec<u8>, Error> {
        let bytes = read(Path::new("/proc/sys/kernel/random/boot_id"), 64)?;
        let id = bytes.strip_suffix(b"\n").unwrap_or(&bytes);
        if id.len() != 36 || !id.iter().enumerate().all(|(i,b)| {
            if matches!(i,8|13|18|23) { *b == b'-' } else { b.is_ascii_hexdigit() }
        }) { return Err(Error::Invalid); }
        Ok(id.to_vec())
    }
    fn namespace(root: &Path) -> Result<Vec<u8>, Error> {
        let p = fs::read_link(root.join("ns/pid")).map_err(io_error)?;
        let bytes = p.as_os_str().as_bytes();
        let id = bytes.strip_prefix(b"pid:[").and_then(|b| b.strip_suffix(b"]")).ok_or(Error::Invalid)?;
        if number(id)? == 0 { return Err(Error::Invalid); }
        Ok(bytes.to_vec())
    }
    fn fingerprint(boot: &[u8], ns: &[u8], pid: u32, start: u64) -> Result<u64, Error> {
        let mut h = Sha256::new();
        h.update(b"rust-ai-claude-linux-process-v1\0");
        h.update(boot); h.update(b"\0"); h.update(ns);
        h.update(pid.to_le_bytes()); h.update(start.to_le_bytes());
        let digest = h.finalize();
        let key = u64::from_le_bytes(digest[..8].try_into().map_err(|_| Error::Invalid)?);
        if key == 0 { return Err(Error::Invalid); }
        Ok(key)
    }
    fn same_object(a: &Metadata, b: &Metadata) -> bool { a.dev() == b.dev() && a.ino() == b.ino() }
    fn check_executable(root: &Path, expected: &Path) -> Result<(), Error> {
        if !expected.is_absolute() || fs::canonicalize(expected).map_err(io_error)? != expected {
            return Err(Error::Invalid);
        }
        let link = root.join("exe");
        if fs::read_link(&link).map_err(io_error)? != expected { return Err(Error::Changed); }
        let expected_meta = fs::metadata(expected).map_err(io_error)?;
        let actual_meta = fs::metadata(link).map_err(io_error)?;
        if !expected_meta.is_file() || !same_object(&expected_meta, &actual_meta) {
            return Err(Error::Changed);
        }
        Ok(())
    }
    pub(super) fn sample(pid: u32, executable: Option<&Path>) -> Result<Sample, Error> {
        if pid == 0 { return Err(Error::Invalid); }
        let root = PathBuf::from("/proc").join(pid.to_string());
        let boot_before = boot()?;
        let first = stat(&read(&root.join("stat"), PROC_LIMIT)?)?;
        let ns = namespace(&root)?;
        if let Some(exe) = executable { check_executable(&root, exe)?; }
        let second = stat(&read(&root.join("stat"), PROC_LIMIT)?)?;
        let ns_after = namespace(&root)?;
        if let Some(exe) = executable { check_executable(&root, exe)?; }
        if first.pid != pid || second.pid != pid || first.start != second.start ||
            ns != ns_after || boot_before != boot()? { return Err(Error::Changed); }
        Ok(Sample { process: ProcessRef { pid, start_identity: fingerprint(&boot_before, &ns, pid, second.start)? },
            state: second.state })
    }
    pub(super) fn verify_terminal(expected:&ProcessRef,exe:&Path,tty:TerminalIdentity,
        require_stopped:bool)->Result<(),Error>{
        if expected.pid==0||expected.start_identity==0{return Err(Error::Invalid);}
        let root=PathBuf::from("/proc").join(expected.pid.to_string());
        let before=sample(expected.pid,Some(exe))?;
        if &before.process!=expected{return Err(Error::Changed);}
        for _ in 0..2{
            let process=stat(&read(&root.join("stat"),PROC_LIMIT)?)?;
            if process.pid!=expected.pid||!process.terminal_matches(tty,require_stopped){
                return Err(Error::Changed);
            }
            // proc fd symlinks refer to the actual opened files. Compare
            // device/inode as well as character device number, not names.
            for fd in ["0","1","2"]{
                let m=fs::metadata(root.join("fd").join(fd)).map_err(io_error)?;
                if TerminalIdentity::from_metadata(&m)?!=tty{return Err(Error::Changed);}
            }
        }
        let after=sample(expected.pid,Some(exe))?;
        if &after.process!=expected||after.state==ProcessState::ZombieOrDead{return Err(Error::Changed);}
        let final_stat=stat(&read(&root.join("stat"),PROC_LIMIT)?)?;
        if final_stat.pid!=expected.pid||!final_stat.terminal_matches(tty,require_stopped){
            return Err(Error::Changed);
        }
        // Correlate final stat with the same boot/namespace/start identity.
        if fingerprint(&boot()?,&namespace(&root)?,expected.pid,final_stat.start)?!=expected.start_identity{
            return Err(Error::Changed);
        }
        Ok(())
    }
    fn populated(bytes: &[u8]) -> Result<bool, Error> {
        let text = std::str::from_utf8(bytes).map_err(|_| Error::Invalid)?;
        let mut found = None;
        for line in text.lines() {
            let mut fields = line.split_ascii_whitespace();
            let key = fields.next().ok_or(Error::Invalid)?;
            let value = fields.next().ok_or(Error::Invalid)?;
            if fields.next().is_some() { return Err(Error::Invalid); }
            if key == "populated" {
                if found.is_some() { return Err(Error::Invalid); }
                found = Some(match value { "0" => false, "1" => true, _ => return Err(Error::Invalid) });
            } else { number(value.as_bytes())?; }
        }
        found.ok_or(Error::Invalid)
    }
    pub(super) fn group_sample(path: &Path) -> Result<GroupSample, Error> {
        let mount = Path::new("/sys/fs/cgroup");
        if path == mount || !path.starts_with(mount) ||
            fs::canonicalize(path).map_err(io_error)? != path { return Err(Error::Invalid); }
        // Mount must expose v2 controllers. A nested bind mount still needs
        // independent host mount/ownership review before any release proof.
        let _ = read(&mount.join("cgroup.controllers"), GROUP_LIMIT)?;
        let before = fs::metadata(path).map_err(io_error)?;
        if !before.is_dir() { return Err(Error::Invalid); }
        let populated = populated(&read(&path.join("cgroup.events"), GROUP_LIMIT)?)?;
        let after = fs::metadata(path).map_err(io_error)?;
        if !same_object(&before, &after) || fs::canonicalize(path).map_err(io_error)? != path {
            return Err(Error::Changed);
        }
        Ok(GroupSample { device: after.dev(), inode: after.ino(), populated })
    }
    #[cfg(test)]
    mod tests {
        #![allow(clippy::unwrap_used)]
        use super::*;
        fn fixture(comm: &[u8], state: u8, start: u64) -> Vec<u8> {
            let mut x = b"42 (".to_vec(); x.extend_from_slice(comm);
            x.extend_from_slice(format!(") {} {} {start} 0 0\n", state as char,
                vec!["0"; 18].join(" ")).as_bytes()); x
        }
        #[test]
        fn stat_handles_parentheses_and_invalid_utf8_comm() {
            let s = stat(&fixture(b"weird ) \xff\n name", b'S', 314)).unwrap();
            assert_eq!(s.pid, 42); assert_eq!(s.start, 314);
            assert_eq!(s.state, ProcessState::RunningOrSleeping);
        }
        #[test]
        fn terminal_requires_exact_session_group_device_and_stopped_state(){
            let tty=TerminalIdentity{device:1,inode:2,rdev:34817};
            let sample=|state:char,pgrp:u32,session:u32,device:i32,tpgid:i32|{
                let raw=format!("42 (claude) {state} 1 {pgrp} {session} {device} {tpgid} {} 314 0",
                    vec!["0";13].join(" "));
                stat(raw.as_bytes()).unwrap()
            };
            assert!(sample('T',42,42,34817,42).terminal_matches(tty,true));
            assert!(sample('t',42,42,34817,42).terminal_matches(tty,true));
            assert!(!sample('S',42,42,34817,42).terminal_matches(tty,true));
            assert!(sample('S',42,42,34817,42).terminal_matches(tty,false));
            assert!(!sample('Z',42,42,34817,42).terminal_matches(tty,false));
            assert!(!sample('T',41,42,34817,42).terminal_matches(tty,true));
            assert!(!sample('T',42,41,34817,42).terminal_matches(tty,true));
            assert!(!sample('T',42,42,34818,42).terminal_matches(tty,true));
            assert!(!sample('T',42,42,34817,-1).terminal_matches(tty,true));
        }
        #[test]
        fn stat_rejects_bad_pid_start_and_truncation() {
            assert!(stat(b"42 (short) S 0").is_err());
            assert!(stat(&fixture(b"x", b'S', 0)).is_err());
            assert!(stat(&fixture(b"x", b'?', 2)).is_err());
        }
        #[test]
        fn identity_changes_across_boot_namespace_or_start() {
            let a = fingerprint(b"boot-a", b"pid:[1]", 42, 3).unwrap();
            assert_ne!(a, fingerprint(b"boot-b", b"pid:[1]", 42, 3).unwrap());
            assert_ne!(a, fingerprint(b"boot-a", b"pid:[2]", 42, 3).unwrap());
            assert_ne!(a, fingerprint(b"boot-a", b"pid:[1]", 42, 4).unwrap());
        }
        #[test]
        fn group_event_is_strict_and_zombie_not_release() {
            assert_eq!(populated(b"populated 0\nfrozen 1\n"), Ok(false));
            assert_eq!(populated(b"populated 1\n"), Ok(true));
            assert!(populated(b"populated 0\npopulated 1\n").is_err());
            assert!(populated(b"populated 2\n").is_err());
            assert_eq!(stat(&fixture(b"x", b'Z', 2)).unwrap().state, ProcessState::ZombieOrDead);
        }
    }
}

#[cfg(all(windows, feature = "claude-windows-observation"))]
mod windows;

/// Retained kernel process identity, independent of numeric PID recycling.
#[cfg(all(target_os="linux",any(feature="claude-linux-ipc-lab",feature="claude-linux-cgroup-lab")))]
pub mod pidfd;

#[cfg(all(windows, feature = "claude-windows-observation"))]
pub use windows::Retained as WindowsRetained;
