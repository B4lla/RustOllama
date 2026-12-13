//! Opt-in Linux bootstrap for a reviewed local runtime. The trusted helper
//! joins the dedicated cgroup before executing any runtime code, then execs
//! util-linux setpriv to drop UID/GID, groups, capabilities and new privileges.
//! No remote command parsing, arbitrary PID migration or shell invocation.
//! Root-controlled cgroup delegation, executable installation, mount/namespace
//! review and device/egress policy remain the local administrator's duties.
use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::{fs::MetadataExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command as StdCommand, Stdio},
    time::Duration,
};
use tokio::{io::AsyncReadExt, process::{Child, Command}, time::timeout};

const ROOT: &str = "/sys/fs/cgroup";
const SETPRIV: &str = "/usr/bin/setpriv";
const MARKER: &[u8; 8] = b"ROCGJOIN";
const MAX_ARGS: usize = 64;
const MAX_ARG_BYTES: usize = 4096;
const MAX_PROC: usize = 64 * 1024;
const JOIN_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug)]
pub enum Error { Binding, Unverified, Io(io::Error), Timeout }
impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self { Self::Io(error) }
}

fn bounded(path: &Path) -> Result<String, Error> {
    let mut value = String::new();
    File::open(path)?.take((MAX_PROC + 1) as u64).read_to_string(&mut value)?;
    if value.len() > MAX_PROC { return Err(Error::Unverified); }
    Ok(value)
}

fn root_identity() -> Result<(), Error> {
    let status = bounded(Path::new("/proc/self/status"))?;
    for key in ["Uid:", "Gid:"] {
        let line = status.lines().find(|line| line.starts_with(key)).ok_or(Error::Unverified)?;
        let ids = line.strip_prefix(key).ok_or(Error::Unverified)?
            .split_whitespace().map(str::parse::<u32>).collect::<Result<Vec<_>, _>>()
            .map_err(|_| Error::Unverified)?;
        if ids.as_slice() != [0, 0, 0, 0] { return Err(Error::Unverified); }
    }
    Ok(())
}

fn trusted_path(path: &Path, directory: bool) -> Result<(), Error> {
    if !path.is_absolute() || fs::canonicalize(path)? != path { return Err(Error::Binding); }
    for (i, ancestor) in path.ancestors().enumerate() {
        let m = fs::symlink_metadata(ancestor)?;
        if m.uid() != 0 || m.mode() & 0o022 != 0
            || if i == 0 && !directory { !m.is_file() || m.mode() & 0o111 == 0 } else { !m.is_dir() }
        { return Err(Error::Unverified); }
    }
    Ok(())
}

fn group_path(path: &Path) -> Result<&str, Error> {
    trusted_path(path, true)?;
    let relative = path.strip_prefix(ROOT).map_err(|_| Error::Binding)?;
    if relative.as_os_str().is_empty() || relative.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
        return Err(Error::Binding);
    }
    let raw = path.to_str().ok_or(Error::Binding)?;
    if raw.len() > 1024 || !raw.bytes().all(|b| b.is_ascii_alphanumeric() || b"/_.-".contains(&b)) {
        return Err(Error::Binding);
    }
    let procs = fs::symlink_metadata(path.join("cgroup.procs"))?;
    if !procs.is_file() || procs.uid() != 0 || procs.mode() & 0o022 != 0 { return Err(Error::Unverified); }
    Ok(raw)
}

fn valid_args(args: &[OsString]) -> bool {
    args.len() <= MAX_ARGS && args.iter().all(|arg| {
        let bytes = arg.as_encoded_bytes();
        bytes.len() <= MAX_ARG_BYTES && !bytes.contains(&0)
    })
}

/// Reviewed executable and arguments are local administrator inputs, not
/// worker/coordinator-supplied commands. No inherited env or stdio.
pub struct LaunchSpec {
    helper: PathBuf,
    runtime: PathBuf,
    cwd: PathBuf,
    uid: u32,
    gid: u32,
    args: Vec<OsString>,
}

impl LaunchSpec {
    pub fn reviewed(helper: PathBuf, runtime: PathBuf, cwd: PathBuf,
        uid: u32, gid: u32, args: Vec<OsString>) -> Result<Self, Error> {
        root_identity()?;
        if uid == 0 || gid == 0 || !valid_args(&args) { return Err(Error::Binding); }
        trusted_path(&helper, false)?;
        trusted_path(&runtime, false)?;
        trusted_path(&cwd, true)?;
        trusted_path(Path::new(SETPRIV), false)?;
        Ok(Self { helper, runtime, cwd, uid, gid, args })
    }

    pub(super) fn runtime_identity(&self) -> Result<super::readiness::RuntimeIdentity, Error> {
        trusted_path(&self.runtime, false)?;
        let metadata = fs::metadata(&self.runtime)?;
        Ok(super::readiness::RuntimeIdentity {
            dev: metadata.dev(), ino: metadata.ino(), uid: self.uid, gid: self.gid,
        })
    }

    pub(super) fn spawn(&self, group: &Path) -> Result<Child, Error> {
        root_identity()?;
        group_path(group)?;
        trusted_path(&self.helper, false)?;
        trusted_path(&self.runtime, false)?;
        trusted_path(&self.cwd, true)?;
        let mut command = Command::new(&self.helper);
        command.arg("__contained-runtime-bootstrap").arg(group)
            .arg(&self.runtime).arg(&self.cwd).arg(self.uid.to_string()).arg(self.gid.to_string())
            .args(&self.args).env_clear().current_dir("/")
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null())
            .kill_on_drop(true);
        Ok(command.spawn()?)
    }
}

/// Read exactly one bounded join marker. The helper is now inside the
/// group; this is NOT proof that the runtime exec or readiness succeeded.
pub(super) async fn joined(child: &mut Child) -> Result<(), Error> {
    let mut stdout = child.stdout.take().ok_or(Error::Unverified)?;
    let mut marker = [0; MARKER.len()];
    timeout(JOIN_TIMEOUT, stdout.read_exact(&mut marker)).await.map_err(|_| Error::Timeout)??;
    if &marker != MARKER { return Err(Error::Unverified); }
    Ok(())
}

/// Internal local CLI entry, intentionally not exposed to remote requests.
/// Invoking it requires existing root authority and reviewed immutable paths.
pub fn bootstrap(args: &[OsString]) -> Result<(), Error> {
    root_identity()?;
    if args.len() < 5 || !valid_args(&args[5..]) { return Err(Error::Binding); }
    let group = Path::new(&args[0]);
    let raw = group_path(group)?;
    let runtime = Path::new(&args[1]);
    let cwd = Path::new(&args[2]);
    let uid = args[3].to_str().and_then(|s| s.parse::<u32>().ok()).filter(|n| *n != 0).ok_or(Error::Binding)?;
    let gid = args[4].to_str().and_then(|s| s.parse::<u32>().ok()).filter(|n| *n != 0).ok_or(Error::Binding)?;
    trusted_path(runtime, false)?;
    trusted_path(cwd, true)?;
    trusted_path(Path::new(SETPRIV), false)?;
    // The only process moved is this trusted bootstrap itself. The
    // untrusted runtime has not yet been executed.
    OpenOptions::new().write(true).open(group.join("cgroup.procs"))?.write_all(b"0")?;
    let expected = raw.strip_prefix(ROOT).ok_or(Error::Binding)?;
    let membership = bounded(Path::new("/proc/self/cgroup"))?;
    let mut groups = membership.lines().filter_map(|line| line.strip_prefix("0::"));
    if groups.next() != Some(expected) || groups.next().is_some() { return Err(Error::Unverified); }
    {
        let mut out = io::stdout().lock();
        out.write_all(MARKER)?;
        out.flush()?;
    }
    // setpriv applies the privilege restrictions BEFORE runtime exec.
    // No shell and no inherited environment. Output is intentionally
    // discarded; runtime readiness must be observed via its own protocol.
    let error = StdCommand::new(SETPRIV)
        .arg("--no-new-privs").arg(format!("--reuid={uid}")).arg(format!("--regid={gid}"))
        .args(["--clear-groups", "--inh-caps=-all", "--ambient-caps=-all", "--bounding-set=-all", "--"])
        .arg(runtime).args(&args[5..]).current_dir(cwd).env_clear()
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).exec();
    Err(Error::Io(error))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_non_shell_arguments() {
        assert!(valid_args(&[OsString::from("--port"), OsString::from("50052")]));
        assert!(!valid_args(&vec![OsString::from("x"); MAX_ARGS + 1]));
        assert!(!valid_args(&[OsString::from("x".repeat(MAX_ARG_BYTES + 1))]));
        assert!(!valid_args(&[OsString::from("a\0b")]));
    }
}
