//! Windows anonymous Job Object containment for reviewed, non-secret
//! local commands. The helper is deliberately inert before the parent
//! assigns its exact live process handle to the job. No breakaway,
//! inherited credentials, raw PID-based termination, or fallback.
//! This is not a filesystem/network sandbox. The host must independently
//! verify trusted binaries, immutable paths, SID/DACL and job compatibility.
pub use super::{GroupCleanup, Report, TreeObservation};
use super::{Cleanup, LocalTask, MAX_ARGS, MAX_ARG_BYTES, SpawnError, TaskError, wait_stop};
use crate::credential_broker::{Grant, Hash, host, supervised::{Control, StopReason}};
use sha2::{Digest, Sha256};
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::{self, Read, Write},
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, Command},
    sync::watch,
    task::JoinHandle,
};
use win32job::{ExtendedLimitInfo, Job};

const MAX_BINARY: u64 = 512 * 1024 * 1024;
const REPARSE_POINT: u32 = 0x400;
const READY: &[u8; 8] = b"RAWTREE1";
const RELEASE: &[u8; 8] = b"RAWGO001";
const ACK: &[u8; 8] = b"RAWEXEC1";

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "credential job scope")
}
fn verify_path(path: &Path, directory: bool) -> io::Result<()> {
    if !path.is_absolute() || fs::canonicalize(path)? != path { return Err(invalid()); }
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_attributes() & REPARSE_POINT != 0
        || (directory && !metadata.is_dir()) || (!directory && !metadata.is_file())
    {
        return Err(invalid());
    }
    Ok(())
}
fn checked_binary(path: &Path, expected: Hash, deadline: Instant) -> io::Result<()> {
    if expected == [0;32] || !path.extension().and_then(OsStr::to_str)
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        return Err(invalid());
    }
    verify_path(path, false)?;
    let mut file = File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_BINARY { return Err(invalid()); }
    let mut hash = Sha256::new();
    let mut bytes = [0;64*1024];
    let mut total = 0u64;
    loop {
        if Instant::now() >= deadline { return Err(invalid()); }
        let count = file.read(&mut bytes)?;
        if count == 0 { break; }
        total += count as u64;
        if total > MAX_BINARY { return Err(invalid()); }
        hash.update(&bytes[..count]);
    }
    verify_path(path, false)?;
    let actual: Hash = hash.finalize().into();
    if actual != expected || total != meta.len() || file.metadata()?.len() != total
        || fs::metadata(path)?.len() != total
    {
        return Err(invalid());
    }
    // Hash/path checks are not a handle-based exec or DACL proof. The
    // immutable installation review is mandatory for the launch boundary.
    Ok(())
}
fn hex(value: Hash) -> String {
    value.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join("")
}
fn digest(value: OsString) -> io::Result<Hash> {
    let value = value.to_str().ok_or_else(invalid)?;
    if value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) { return Err(invalid()); }
    let mut hash = [0;32];
    for (i, b) in hash.iter_mut().enumerate() {
        *b = u8::from_str_radix(&value[2*i..2*i+2],16).map_err(|_| invalid())?;
    }
    if hash == [0;32] { return Err(invalid()); }
    Ok(hash)
}
fn safe_args(args: &[OsString]) -> bool {
    args.len() <= MAX_ARGS && args.iter().all(|arg| {
        arg.as_encoded_bytes().len() <= MAX_ARG_BYTES && !arg.as_encoded_bytes().contains(&0)
    })
}
fn release_matches(frame: &[u8;40], handle: Hash) -> bool {
    &frame[..8] == RELEASE && frame[8..] == handle
}

/// Trusted host review only. The anonymous job and helper are exclusive.
/// Independent verification must establish that handles cannot be copied
/// or inherited, the helper is trusted before assignment, and the parent
/// job allows a nested job without breakaway. A bool is not an OS proof.
pub struct Review {
    pub gate: PathBuf,
    pub gate_digest: Hash,
    pub program: PathBuf,
    pub program_digest: Hash,
    pub cwd: PathBuf,
    pub args: Vec<OsString>,
    pub dedicated: bool,
    pub handle_isolation_verified: bool,
    pub parent_job_compatible: bool,
    pub immutable_paths_verified: bool,
    pub non_secret_arguments_verified: bool,
}
impl Review {
    fn validate(&self) -> io::Result<()> {
        if !self.dedicated || !self.handle_isolation_verified || !self.parent_job_compatible
            || !self.immutable_paths_verified || !self.non_secret_arguments_verified
            || self.gate == self.program || self.gate.starts_with(&self.cwd) || !safe_args(&self.args)
        {
            return Err(invalid());
        }
        verify_path(&self.cwd, true)?;
        let deadline = Instant::now() + Duration::from_secs(3);
        checked_binary(&self.gate, self.gate_digest, deadline)?;
        checked_binary(&self.program, self.program_digest, deadline)
    }
}

struct Group {
    job: Option<Job>,
    assigned: bool,
}
impl Group {
    fn new() -> io::Result<Self> {
        let mut limits = ExtendedLimitInfo::new();
        limits.limit_kill_on_job_close();
        let job = Job::create_with_limit_info(&limits).map_err(|_| invalid())?;
        let group = Self { job: Some(job), assigned: false };
        if !group.empty()? { return Err(invalid()); }
        Ok(group)
    }
    fn empty(&self) -> io::Result<bool> {
        self.job.as_ref().ok_or_else(invalid)?.query_process_id_list()
            .map(|ids| ids.is_empty()).map_err(|_| invalid())
    }
    fn attach(&mut self, child: &mut Child) -> io::Result<()> {
        if self.assigned || !self.empty()? || child.try_wait()?.is_some() {
            return Err(invalid());
        }
        // The raw value is borrowed from the exact Tokio child. It is
        // never accepted from the worker or reopened using a PID.
        let handle = child.raw_handle().filter(|h| !h.is_null()).ok_or_else(invalid)?;
        self.job.as_ref().ok_or_else(invalid)?.assign_process(handle as isize)
            .map_err(|_| invalid())?;
        self.assigned = true;
        self.exact_member(child)
    }
    fn exact_member(&self, child: &mut Child) -> io::Result<()> {
        if !self.assigned || child.try_wait()?.is_some() { return Err(invalid()); }
        let pid = child.id().filter(|n| *n != 0).ok_or_else(invalid)? as usize;
        let ids = self.job.as_ref().ok_or_else(invalid)?.query_process_id_list()
            .map_err(|_| invalid())?;
        if ids.as_slice() != [pid] { return Err(invalid()); }
        Ok(())
    }
    fn close(&mut self) {
        // Never leak/duplicate the handle. Closing the last handle
        // requests termination; this library cannot query it afterwards.
        drop(self.job.take());
    }
}

async fn release(child: &mut Child, group: &mut Group, handle: Hash) -> io::Result<()> {
    let mut output = child.stdout.take().ok_or_else(invalid)?;
    let mut input = child.stdin.take().ok_or_else(invalid)?;
    let mut ready = [0;8];
    output.read_exact(&mut ready).await?;
    if &ready != READY { return Err(invalid()); }
    group.attach(child)?;
    group.exact_member(child)?;
    let mut frame = [0;40];
    frame[..8].copy_from_slice(RELEASE);
    frame[8..].copy_from_slice(&handle);
    input.write_all(&frame).await?;
    input.shutdown().await?;
    let mut ack = [0;8];
    output.read_exact(&mut ack).await?;
    if &ack != ACK { return Err(invalid()); }
    // The target may already have started/exited by now. Its inherited
    // job is the containment boundary, not a second PID equality check.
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
    // Only a positively observed empty job while its handle is live
    // certifies emptiness. A stop with descendants closes the job first,
    // and may require independent reconciliation even after child reap.
    let confirmed_empty = group.assigned && group.empty().unwrap_or(false)
        && matches!(observation, TreeObservation::Exited(_));
    let group_cleanup = if confirmed_empty {
        GroupCleanup::Empty
    } else if group.assigned {
        GroupCleanup::TerminationRequested
    } else {
        GroupCleanup::Unconfirmed
    };
    group.close();
    let reaped = match observation {
        TreeObservation::Exited(status) => Cleanup::Reaped(status),
        _ => {
            // Covers a helper that never joined the job.
            let _ = child.start_kill();
            match tokio::time::timeout(super::CLEANUP_LIMIT, child.wait()).await {
                Ok(Ok(status)) => Cleanup::Reaped(status),
                _ => Cleanup::Unconfirmed,
            }
        }
    };
    Report { observation, child: reaped, group: group_cleanup }
}

/// Same one-shot, exact grant/handle API as Linux TreeTask.
pub struct TreeTask {
    grant: Grant,
    handle: Hash,
    stop: watch::Sender<bool>,
    join: Option<JoinHandle<Report>>,
}
impl TreeTask {
    pub fn spawn(grant: &Grant, review: Review, mut control: Control) -> Result<Self, SpawnError> {
        let runtime = tokio::runtime::Handle::try_current().map_err(|_| SpawnError::Configuration)?;
        if control.stop_requested() { return Err(SpawnError::Stopped); }
        review.validate().map_err(|_| SpawnError::Configuration)?;
        let mut group = Group::new().map_err(|_| SpawnError::Configuration)?;
        let mut hash = Sha256::new();
        hash.update(b"rustollama.credential.windows-tree.v1");
        hash.update(LocalTask::handle_for(grant));
        hash.update(review.gate_digest);
        hash.update(review.program_digest);
        let handle: Hash = hash.finalize().into();
        if handle == [0;32] { return Err(SpawnError::Configuration); }
        let mut command = Command::new(&review.gate);
        command.arg(&review.program).arg(hex(review.program_digest)).arg(hex(handle))
            .args(&review.args).current_dir(&review.cwd).env_clear()
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
        if control.stop_requested() { return Err(SpawnError::Stopped); }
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

/// Private helper: no target launch before exact parent release. The
/// trusted parent owns the job and verifies membership before that frame.
#[doc(hidden)]
pub fn gate_main() -> io::Result<i32> {
    let mut args = std::env::args_os().skip(1);
    let program = PathBuf::from(args.next().ok_or_else(invalid)?);
    let expected = digest(args.next().ok_or_else(invalid)?)?;
    let handle = digest(args.next().ok_or_else(invalid)?)?;
    let args: Vec<_> = args.take(MAX_ARGS + 1).collect();
    if !safe_args(&args) || fs::canonicalize(std::env::current_exe()?)? == program {
        return Err(invalid());
    }
    checked_binary(&program, expected, Instant::now() + Duration::from_secs(3))?;
    {
        let mut out = io::stdout().lock();
        out.write_all(READY)?;
        out.flush()?;
    }
    let mut frame = [0;40];
    io::stdin().read_exact(&mut frame)?;
    if !release_matches(&frame, handle) { return Err(invalid()); }
    checked_binary(&program, expected, Instant::now() + Duration::from_secs(3))?;
    {
        let mut out = io::stdout().lock();
        out.write_all(ACK)?;
        out.flush()?;
    }
    // The trusted helper stays in the anonymous job and waits on its one
    // exact child. The target inherits the job, not the private stdio.
    let status = std::process::Command::new(&program).args(&args).env_clear()
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status()?;
    Ok(status.code().unwrap_or(125))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_release_and_bounded_args() {
        let mut frame = [0;40];
        frame[..8].copy_from_slice(RELEASE);
        frame[8..].copy_from_slice(&[9;32]);
        assert!(release_matches(&frame, [9;32]));
        assert!(!release_matches(&frame, [8;32]));
        assert_eq!(digest(OsString::from(hex([3;32]))).ok(), Some([3;32]));
        assert!(digest(OsString::from("0".repeat(64))).is_err());
        assert!(!safe_args(&vec![OsString::from("x");MAX_ARGS+1]));
        assert!(!safe_args(&[OsString::from("x".repeat(MAX_ARG_BYTES+1))]));
    }
    #[test]
    fn empty_job_before_assignment_is_not_cleanup_evidence() {
        let mut group = match Group::new() { Ok(group) => group, Err(_) => panic!("job unavailable") };
        assert_eq!(group.empty().ok(), Some(true));
        assert!(!group.assigned);
        group.close();
        assert!(group.empty().is_err());
        let report = Report { observation: TreeObservation::TaskLost,
            child: Cleanup::Unconfirmed, group: GroupCleanup::TerminationRequested };
        assert!(!report.tree_empty());
    }
    #[test]
    fn rejects_unreviewed_or_non_executable_launch() {
        let review = Review { gate: PathBuf::from("gate.exe"), gate_digest: [1;32],
            program: PathBuf::from("target.exe"), program_digest: [2;32], cwd: PathBuf::from("."),
            args: vec![], dedicated: true, handle_isolation_verified: false,
            parent_job_compatible: true, immutable_paths_verified: true,
            non_secret_arguments_verified: true };
        assert!(review.validate().is_err());
        assert!(checked_binary(Path::new("program.cmd"), [1;32], Instant::now()).is_err());
    }
}
