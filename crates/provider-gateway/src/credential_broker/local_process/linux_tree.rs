//! Reviewed Linux cgroup v2 launch and descendant cleanup. No privilege
//! escalation, automatic cgroup creation, PID-based kill or network policy.
//! A dedicated pre-provisioned domain with migration restricted by the
//! host is mandatory. The trusted helper joins itself and waits for a
//! private release before executing the reviewed program.
use super::{Cleanup, LocalTask, MAX_ARGS, MAX_ARG_BYTES, SpawnError, TaskError, wait_stop};
use crate::credential_broker::{Grant, Hash, host, supervised::{Control, StopReason}};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    os::unix::{fs::MetadataExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{ExitStatus, Stdio},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, Command},
    sync::watch,
    task::JoinHandle,
};

const ROOT: &str = "/sys/fs/cgroup";
const MAX_CONTROL: u64 = 256 * 1024;
const MAX_BINARY: u64 = 512 * 1024 * 1024;
const READY: &[u8; 8] = b"RACTREE1";
const RELEASE: &[u8; 8] = b"RACGO001";
const CLEANUP_LIMIT: Duration = Duration::from_secs(5);

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "credential tree scope")
}
fn same(path: &Path, file: &File, directory: bool) -> io::Result<()> {
    let a = fs::symlink_metadata(path)?;
    let b = file.metadata()?;
    if (directory && !a.is_dir()) || (!directory && !a.is_file())
        || a.dev() != b.dev() || a.ino() != b.ino()
    {
        return Err(invalid());
    }
    Ok(())
}
fn read(file: &mut File) -> io::Result<String> {
    file.seek(SeekFrom::Start(0))?;
    let mut text = String::new();
    (&mut *file).take(MAX_CONTROL + 1).read_to_string(&mut text)?;
    if text.len() as u64 > MAX_CONTROL { return Err(invalid()); }
    Ok(text)
}
fn population(text: &str) -> io::Result<bool> {
    let mut result = None;
    for line in text.lines() {
        let mut fields = line.split_ascii_whitespace();
        let name = fields.next().ok_or_else(invalid)?;
        let value = fields.next().ok_or_else(invalid)?;
        if fields.next().is_some() { return Err(invalid()); }
        if name == "populated" {
            if result.is_some() { return Err(invalid()); }
            result = Some(match value { "0" => false, "1" => true, _ => return Err(invalid()) });
        }
    }
    result.ok_or_else(invalid)
}
fn members(text: &str) -> io::Result<Vec<u32>> {
    text.lines().map(|line| {
        let pid = line.parse::<u32>().map_err(|_| invalid())?;
        if pid == 0 { return Err(invalid()); }
        Ok(pid)
    }).collect()
}
fn checked_group(path: &Path) -> io::Result<File> {
    let root = Path::new(ROOT);
    if path == root || !path.starts_with(root) || fs::canonicalize(path)? != path {
        return Err(invalid());
    }
    // Refuse a non-cgroup2 mount or a nested foreign filesystem.
    // The host must additionally exclude bind-mount aliases and control
    // the delegation; dev/inode checks alone cannot prove that policy.
    let mut mounts = String::new();
    File::open("/proc/self/mountinfo")?.take(MAX_CONTROL + 1).read_to_string(&mut mounts)?;
    if mounts.len() as u64 > MAX_CONTROL
        || !mounts.lines().any(|line| {
            let Some((before, after)) = line.split_once(" - ") else { return false; };
            before.split_ascii_whitespace().nth(4) == Some(ROOT)
                && after.split_ascii_whitespace().next() == Some("cgroup2")
        })
    {
        return Err(invalid());
    }
    let file = File::open(path)?;
    same(path, &file, true)?;
    if file.metadata()?.dev() != fs::metadata(root)?.dev() { return Err(invalid()); }
    let type_path = path.join("cgroup.type");
    let mut kind = File::open(&type_path)?;
    same(&type_path, &kind, false)?;
    if read(&mut kind)?.trim() != "domain" { return Err(invalid()); }
    Ok(file)
}
fn checked_file(path: &Path, write: bool) -> io::Result<File> {
    let file = OpenOptions::new().read(!write).write(write).open(path)?;
    same(path, &file, false)?;
    Ok(file)
}
fn checked_binary(path: &Path, expected: Hash, deadline: Instant) -> io::Result<()> {
    if expected == [0; 32] || !path.is_absolute() || fs::canonicalize(path)? != path {
        return Err(invalid());
    }
    let mut file = File::open(path)?;
    same(path, &file, false)?;
    let meta = file.metadata()?;
    if meta.len() == 0 || meta.len() > MAX_BINARY || meta.mode() & 0o111 == 0 {
        return Err(invalid());
    }
    let mut bytes = [0; 64 * 1024];
    let mut total = 0u64;
    let mut hash = Sha256::new();
    loop {
        if Instant::now() >= deadline { return Err(invalid()); }
        let count = file.read(&mut bytes)?;
        if count == 0 { break; }
        total += count as u64;
        if total > MAX_BINARY { return Err(invalid()); }
        hash.update(&bytes[..count]);
    }
    same(path, &file, false)?;
    let actual: Hash = hash.finalize().into();
    if total != meta.len() || file.metadata()?.len() != total || actual != expected {
        return Err(invalid());
    }
    Ok(())
}
fn hex(value: Hash) -> String {
    value.iter().map(|byte| format!("{byte:02x}")).collect::<Vec<_>>().join("")
}
fn digest(value: OsString) -> io::Result<Hash> {
    let value = value.to_str().ok_or_else(invalid)?;
    if value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid());
    }
    let mut hash = [0; 32];
    for (i, byte) in hash.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&value[2*i..2*i+2],16).map_err(|_| invalid())?;
    }
    if hash == [0;32] { return Err(invalid()); }
    Ok(hash)
}
fn number(value: OsString) -> io::Result<u64> {
    value.to_str().ok_or_else(invalid)?.parse().map_err(|_| invalid())
}
fn safe_args(args: &[OsString]) -> bool {
    args.len() <= MAX_ARGS && args.iter().all(|arg| {
        arg.as_encoded_bytes().len() <= MAX_ARG_BYTES && !arg.as_encoded_bytes().contains(&0)
    })
}

/// Trusted local registry review, not IPC. The caller must enforce
/// immutable artifacts, exclusive use of the group, restricted migration
/// and no inherited credentials. Cgroup isolation is not a sandbox.
pub struct Review {
    pub group: PathBuf,
    pub gate: PathBuf,
    pub gate_digest: Hash,
    pub program: PathBuf,
    pub program_digest: Hash,
    pub cwd: PathBuf,
    pub args: Vec<OsString>,
    pub dedicated: bool,
    pub migration_restricted: bool,
    pub immutable_paths_verified: bool,
    pub non_secret_arguments_verified: bool,
}
impl Review {
    pub(crate) fn validate(&self) -> io::Result<()> {
        if !self.dedicated || !self.migration_restricted || !self.immutable_paths_verified
            || !self.non_secret_arguments_verified || self.gate == self.program
            || !self.cwd.is_absolute() || fs::canonicalize(&self.cwd)? != self.cwd
            || !self.cwd.is_dir() || self.gate.starts_with(&self.cwd)
            || self.program.starts_with(&self.cwd) || !safe_args(&self.args)
        {
            return Err(invalid());
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        checked_binary(&self.gate, self.gate_digest, deadline)?;
        checked_binary(&self.program, self.program_digest, deadline)
    }
}

/// The exact directory and control-file identities pinned by custody.
/// Only constructed from open descriptors. This is not authorization
/// to migrate processes or a proof of namespace/network isolation.
#[derive(Clone, PartialEq, Eq)]
pub struct GroupIdentity {
    path: PathBuf,
    directory: (u64,u64),
    events: (u64,u64),
    procs: (u64,u64),
    kill: (u64,u64),
}
impl GroupIdentity {
    fn from_handles(path:&Path,directory:&File,events:&File,procs:&File,kill:&File)
        ->io::Result<Self>{
        fn inode(file:&File)->io::Result<(u64,u64)>{
            let meta=file.metadata()?;
            Ok((meta.dev(),meta.ino()))
        }
        Ok(Self{path:path.to_owned(),directory:inode(directory)?,
            events:inode(events)?,procs:inode(procs)?,kill:inode(kill)?})
    }
    pub fn path(&self)->&Path { &self.path }

    /// Opaque identity for the same host boot and exact pinned cgroup
    /// control descriptors. It is an identifier, not cleanup evidence.
    pub fn fingerprint(&self) -> io::Result<Hash> {
        let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id")?;
        let boot = boot.trim();
        if boot.len() != 36 || !boot.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
            return Err(invalid());
        }
        let path = self.path.to_str().ok_or_else(invalid)?;
        let mut h = Sha256::new();
        h.update(b"rustollama.credential.linux-group-identity.v1\0");
        h.update(boot.as_bytes());
        h.update((path.len() as u64).to_be_bytes());
        h.update(path.as_bytes());
        for (dev, inode) in [self.directory, self.events, self.procs, self.kill] {
            h.update(dev.to_be_bytes());
            h.update(inode.to_be_bytes());
        }
        Ok(h.finalize().into())
    }
}

/// Observation of the original dedicated cgroup. Retain all control
/// descriptors, including a writable kill handle, without writing to
/// it. No process is killed or moved during preflight/recovery checks.
pub struct EmptyGroupWitness {
    path: PathBuf,
    directory: File,
    events: File,
    procs: File,
    kill: File,
}
impl EmptyGroupWitness {
    pub fn pin(path: &Path) -> io::Result<Self> {
        let mut witness = Self {
            path: path.to_owned(),
            directory: checked_group(path)?,
            events: checked_file(&path.join("cgroup.events"), false)?,
            procs: checked_file(&path.join("cgroup.procs"), false)?,
            kill: checked_file(&path.join("cgroup.kill"), true)?,
        };
        witness.require_empty()?;
        Ok(witness)
    }
    pub fn identity(&self)->io::Result<GroupIdentity>{
        GroupIdentity::from_handles(&self.path,&self.directory,&self.events,&self.procs,&self.kill)
    }
    pub fn distinct(&self, other: &Self) -> io::Result<bool> {
        let a = self.directory.metadata()?;
        let b = other.directory.metadata()?;
        Ok((a.dev(),a.ino()) != (b.dev(),b.ino())
            && !self.path.starts_with(&other.path)
            && !other.path.starts_with(&self.path))
    }
    pub fn require_empty(&mut self) -> io::Result<()> {
        same(&self.path,&self.directory,true)?;
        same(&self.path.join("cgroup.events"),&self.events,false)?;
        same(&self.path.join("cgroup.procs"),&self.procs,false)?;
        same(&self.path.join("cgroup.kill"),&self.kill,false)?;
        if population(&read(&mut self.events)?)? || !members(&read(&mut self.procs)?)?.is_empty() {
            return Err(invalid());
        }
        // Check the hierarchy twice, under the retained exclusive
        // host review. Empty alone does not prevent a later migration.
        if population(&read(&mut self.events)?)? { return Err(invalid()); }
        same(&self.path,&self.directory,true)?;
        same(&self.path.join("cgroup.events"),&self.events,false)?;
        same(&self.path.join("cgroup.procs"),&self.procs,false)?;
        same(&self.path.join("cgroup.kill"),&self.kill,false)
    }
}

struct Group {
    path: PathBuf,
    directory: File,
    events: File,
    procs: File,
    kill: File,
    armed: bool,
}
impl Group {
    fn open(path: &Path) -> io::Result<Self> {
        let directory = checked_group(path)?;
        let mut group = Self {
            path: path.to_owned(), directory,
            events: checked_file(&path.join("cgroup.events"), false)?,
            procs: checked_file(&path.join("cgroup.procs"), false)?,
            kill: checked_file(&path.join("cgroup.kill"), true)?,
            armed: false,
        };
        if !group.empty()? { return Err(invalid()); }
        Ok(group)
    }
    fn check(&self) -> io::Result<()> {
        same(&self.path, &self.directory, true)?;
        same(&self.path.join("cgroup.events"), &self.events, false)?;
        same(&self.path.join("cgroup.procs"), &self.procs, false)?;
        same(&self.path.join("cgroup.kill"), &self.kill, false)
    }
    fn empty(&mut self) -> io::Result<bool> {
        self.check()?;
        Ok(!population(&read(&mut self.events)?)? && members(&read(&mut self.procs)?)?.is_empty())
    }
    fn exact_member(&mut self, pid: u32) -> io::Result<bool> {
        self.check()?;
        Ok(population(&read(&mut self.events)?)? && members(&read(&mut self.procs)?)? == [pid])
    }
    fn terminate(&mut self) -> io::Result<()> {
        if !self.armed { return Err(invalid()); }
        self.check()?;
        self.kill.seek(SeekFrom::Start(0))?;
        self.kill.write_all(b"1")
    }
    async fn wait_empty(&mut self, wall: tokio::time::Instant) -> io::Result<()> {
        loop {
            if tokio::time::Instant::now() >= wall { return Err(invalid()); }
            if self.empty()? { return Ok(()); }
            tokio::time::sleep_until(wall.min(tokio::time::Instant::now() + Duration::from_millis(20))).await;
        }
    }
}
impl Drop for Group {
    fn drop(&mut self) {
        if self.armed { let _ = self.terminate(); }
    }
}

pub use super::{TreeObservation, GroupCleanup, Report};

async fn release(child: &mut Child, group: &mut Group, handle: Hash) -> io::Result<()> {
    let mut output = child.stdout.take().ok_or_else(invalid)?;
    let mut input = child.stdin.take().ok_or_else(invalid)?;
    let mut ready = [0;8];
    output.read_exact(&mut ready).await?;
    if &ready != READY || child.try_wait()?.is_some()
        || !group.exact_member(child.id().ok_or_else(invalid)?)?
    {
        return Err(invalid());
    }
    let mut frame = [0;40];
    frame[..8].copy_from_slice(RELEASE);
    frame[8..].copy_from_slice(&handle);
    input.write_all(&frame).await?;
    input.shutdown().await?;
    Ok(())
}

async fn drive(child: &mut Child, group: &mut Group, handle: Hash,
    control: &mut Control, stop: &mut watch::Receiver<bool>) -> TreeObservation
{
    let launched = tokio::select! {
        biased;
        _ = wait_stop(stop) => return TreeObservation::Stopped(StopReason::Requested),
        value = control.observe(release(child, group, handle)) => value,
    };
    match launched {
        Ok(Ok(())) => {}
        Ok(Err(_)) => return TreeObservation::GateFailed,
        Err(reason) => return TreeObservation::Stopped(reason),
    }
    tokio::select! {
        biased;
        _ = wait_stop(stop) => TreeObservation::Stopped(StopReason::Requested),
        value = control.observe(child.wait()) => match value {
            Ok(Ok(status)) => TreeObservation::Exited(status),
            Ok(Err(_)) => TreeObservation::WaitFailed,
            Err(reason) => TreeObservation::Stopped(reason),
        },
    }
}

async fn cleanup(child: &mut Child, group: &mut Group, observation: TreeObservation) -> Report {
    let wall = tokio::time::Instant::now() + CLEANUP_LIMIT;
    // Kill the direct gate first, including if it has not yet joined the
    // cgroup. Only then can empty group evidence be final for this task.
    let reaped = match observation {
        TreeObservation::Exited(status) => Cleanup::Reaped(status),
        _ => {
            let _ = child.start_kill();
            match tokio::time::timeout_at(wall, child.wait()).await {
                Ok(Ok(status)) => Cleanup::Reaped(status),
                _ => Cleanup::Unconfirmed,
            }
        }
    };
    let group_cleanup = match group.empty() {
        Ok(true) if matches!(reaped, Cleanup::Reaped(_)) => GroupCleanup::Empty,
        Ok(_) | Err(_) => {
            if group.terminate().is_ok() && group.wait_empty(wall).await.is_ok()
                && matches!(reaped, Cleanup::Reaped(_))
            {
                GroupCleanup::Terminated
            } else {
                GroupCleanup::Unconfirmed
            }
        }
    };
    if group_cleanup != GroupCleanup::Unconfirmed { group.armed = false; }
    Report { observation, child: reaped, group: group_cleanup }
}

/// One task per grant, with the cgroup handles retained in the task.
/// Collection is cancellation-safe; drop only requests termination.
pub struct TreeTask {
    grant: Grant,
    handle: Hash,
    stop: watch::Sender<bool>,
    join: Option<JoinHandle<Report>>,
}
impl TreeTask {
    pub fn spawn(grant: &Grant, review: Review, control: Control) -> Result<Self, SpawnError> {
        Self::spawn_pinned(grant,review,control,None)
    }

    /// The HTTPS read path supplies an identity derived from its
    /// retained original custody. Never adopt a replacement group or
    /// control file between redeem and physical process launch.
    pub(crate) fn spawn_pinned(grant:&Grant,review:Review,mut control:Control,
        expected:Option<&GroupIdentity>)->Result<Self,SpawnError>{

        let runtime = tokio::runtime::Handle::try_current().map_err(|_| SpawnError::Configuration)?;
        if control.stop_requested() { return Err(SpawnError::Stopped); }
        review.validate().map_err(|_| SpawnError::Configuration)?;
        let mut group = Group::open(&review.group).map_err(|_| SpawnError::Configuration)?;
        if let Some(expected)=expected {
            let actual=GroupIdentity::from_handles(&group.path,&group.directory,
                &group.events,&group.procs,&group.kill).map_err(|_|SpawnError::Configuration)?;
            if &actual!=expected {return Err(SpawnError::Configuration);}
        }
        let meta = group.directory.metadata().map_err(|_| SpawnError::Configuration)?;
        let mut hash = Sha256::new();
        hash.update(b"rustollama.credential.linux-tree.v1");
        hash.update(LocalTask::handle_for(grant));
        hash.update(review.gate_digest);
        hash.update(review.program_digest);
        hash.update(meta.dev().to_be_bytes());
        hash.update(meta.ino().to_be_bytes());
        let handle: Hash = hash.finalize().into();
        if handle == [0;32] { return Err(SpawnError::Configuration); }
        let mut command = Command::new(&review.gate);
        command.arg(&review.group).arg(meta.dev().to_string()).arg(meta.ino().to_string())
            .arg(&review.program).arg(hex(review.program_digest)).arg(hex(handle))
            .args(&review.args).current_dir(&review.cwd).env_clear()
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
        if control.stop_requested() { return Err(SpawnError::Stopped); }
        if !group.empty().map_err(|_|SpawnError::Configuration)?{
            return Err(SpawnError::Configuration);
        }
        // Arm before spawn: the helper can self-attach before spawn returns.
        // The reviewed group is dedicated and initially empty.
        group.armed = true;
        let mut child = command.spawn().map_err(|_| SpawnError::Uncertain)?;
        let (stop, mut requested) = watch::channel(false);
        let join = runtime.spawn(async move {
            let observation = drive(&mut child, &mut group, handle, &mut control, &mut requested).await;
            cleanup(&mut child, &mut group, observation).await
        });
        Ok(Self { grant: *grant, handle, stop, join: Some(join) })
    }

    pub fn handle(&self) -> Hash { self.handle }
    pub fn stop_signal(&self) -> Result<host::StopSignal, host::Error> {
        host::StopSignal::new(self.grant, self.handle, self.stop.clone())
    }
    pub fn request_stop(&self, grant: &Grant) -> Result<(), TaskError> {
        if *grant != self.grant { return Err(TaskError::Scope); }
        self.stop.send_replace(true);
        Ok(())
    }
    pub async fn collect(&mut self, grant: &Grant, handle: Hash) -> Result<Report, TaskError> {
        if *grant != self.grant || handle != self.handle { return Err(TaskError::Scope); }
        let join = self.join.as_mut().ok_or(TaskError::Consumed)?;
        let report = (&mut *join).await;
        self.join = None;
        Ok(report.unwrap_or(Report { observation: TreeObservation::TaskLost,
            child: Cleanup::Unconfirmed, group: GroupCleanup::Unconfirmed }))
    }
    pub async fn stop_and_collect(&mut self, grant: &Grant, handle: Hash) -> Result<Report, TaskError> {
        if *grant != self.grant || handle != self.handle { return Err(TaskError::Scope); }
        if self.join.is_none() { return Err(TaskError::Consumed); }
        self.request_stop(grant)?;
        self.collect(grant, handle).await
    }
}
impl host::Stopper for TreeTask {
    fn request_stop(&mut self, grant: &Grant) -> Result<(), host::Error> {
        TreeTask::request_stop(self, grant).map_err(|_| host::Error::StopFailed)
    }
}
impl Drop for TreeTask {
    fn drop(&mut self) { self.stop.send_replace(true); }
}

/// Private executable entrypoint. Does not read credentials or broker
/// journals. It moves only itself (write 0), never an external PID.
/// Parent pipe EOF, invalid release or changed group prevents exec.
#[doc(hidden)]
pub fn gate_main() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let path = PathBuf::from(args.next().ok_or_else(invalid)?);
    let dev = number(args.next().ok_or_else(invalid)?)?;
    let ino = number(args.next().ok_or_else(invalid)?)?;
    let program = PathBuf::from(args.next().ok_or_else(invalid)?);
    let expected = digest(args.next().ok_or_else(invalid)?)?;
    let handle = digest(args.next().ok_or_else(invalid)?)?;
    let args: Vec<_> = args.take(MAX_ARGS + 1).collect();
    if !safe_args(&args) || fs::canonicalize(std::env::current_exe()?)? == program {
        return Err(invalid());
    }
    let directory = checked_group(&path)?;
    let meta = directory.metadata()?;
    if meta.dev() != dev || meta.ino() != ino { return Err(invalid()); }
    let proc_path = path.join("cgroup.procs");
    let mut procs = checked_file(&proc_path, true)?;
    same(&path, &directory, true)?;
    procs.write_all(b"0")?;
    let mut observed = checked_file(&proc_path, false)?;
    let pid = std::process::id();
    if members(&read(&mut observed)?)? != [pid] { return Err(invalid()); }
    checked_binary(&program, expected, Instant::now() + Duration::from_secs(3))?;
    {
        let mut stdout = io::stdout().lock();
        stdout.write_all(READY)?;
        stdout.flush()?;
    }
    let mut frame = [0;40];
    io::stdin().read_exact(&mut frame)?;
    if !release_matches(&frame, handle) { return Err(invalid()); }
    same(&path, &directory, true)?;
    same(&proc_path, &observed, false)?;
    if members(&read(&mut observed)?)? != [pid] { return Err(invalid()); }
    checked_binary(&program, expected, Instant::now() + Duration::from_secs(3))?;
    // The same reviewed helper PID is replaced, and children inherit the
    // cgroup. No shell, credential arguments, inherited stdio or env.
    let mut command = std::process::Command::new(&program);
    command.args(&args).env_clear()
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    // Fixed non-secret environment for the reviewed Git binary only.
    // No implicit terminal password prompt, system/global config or lazy
    // fetch fallback. Repository-local config must still be reviewed.
    if program.file_name().and_then(|name| name.to_str()) == Some("git") {
        command.env("GIT_TERMINAL_PROMPT","0")
            .env("GIT_CONFIG_NOSYSTEM","1")
            .env("GIT_CONFIG_GLOBAL","/dev/null")
            .env("GIT_NO_LAZY_FETCH","1")
            .env("GIT_NO_REPLACE_OBJECTS","1");
    }
    Err(command.exec())
}
fn release_matches(frame: &[u8;40], handle: Hash) -> bool {
    &frame[..8] == RELEASE && frame[8..] == handle
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pinned_identity_distinguishes_replaced_control_file()->io::Result<()>{
        // Pure inode correlation regression, no cgroup operations.
        let dir=tempfile::tempdir()?;
        let root=File::open(dir.path())?;
        let events=tempfile::tempfile()?;
        let procs=tempfile::tempfile()?;
        let kill=tempfile::tempfile()?;
        let replacement=tempfile::tempfile()?;
        let a=GroupIdentity::from_handles(dir.path(),&root,&events,&procs,&kill)?;
        let b=GroupIdentity::from_handles(dir.path(),&root,&events,&procs,&replacement)?;
        assert!(a!=b);
        assert!(a==GroupIdentity::from_handles(dir.path(),&root,&events,&procs,&kill)?);
        Ok(())
    }
    #[test]
    fn exact_release_and_population() {
        let mut frame = [0;40];
        frame[..8].copy_from_slice(RELEASE);
        frame[8..].copy_from_slice(&[9;32]);
        assert!(release_matches(&frame, [9;32]));
        assert!(!release_matches(&frame, [8;32]));
        assert_eq!(population("populated 0\nfrozen 0\n").ok(), Some(false));
        assert_eq!(population("populated 1\nfrozen 0\n").ok(), Some(true));
        for value in ["", "populated 2\n", "populated 0\npopulated 1\n", "populated 0 x\n"] {
            assert!(population(value).is_err());
        }
        assert_eq!(members("12\n123\n").ok(), Some(vec![12,123]));
        assert!(members("0\n").is_err());
        assert!(members("12x\n").is_err());
    }
    #[test]
    fn rejects_root_and_unreviewed_paths_without_mutation() {
        assert!(Group::open(Path::new(ROOT)).is_err());
        assert!(Group::open(Path::new("/tmp")).is_err());
        let review = Review { group: PathBuf::from(ROOT), gate: PathBuf::from("/missing"),
            gate_digest: [1;32], program: PathBuf::from("/missing2"), program_digest: [2;32],
            cwd: PathBuf::from("/tmp"), args: vec![], dedicated: false,
            migration_restricted: false, immutable_paths_verified: false,
            non_secret_arguments_verified: false };
        assert!(review.validate().is_err());
    }
    #[test]
    fn bounded_nonsecret_argument_shape_and_exact_digest() {
        assert!(safe_args(&[OsString::from("fetch"), OsString::from("--no-tags")]));
        assert!(!safe_args(&[OsString::from("x".repeat(MAX_ARG_BYTES + 1))]));
        assert!(!safe_args(&vec![OsString::from("x"); MAX_ARGS + 1]));
        assert_eq!(digest(OsString::from(hex([3;32]))).ok(), Some([3;32]));
        assert!(digest(OsString::from("0".repeat(64))).is_err());
    }
}
