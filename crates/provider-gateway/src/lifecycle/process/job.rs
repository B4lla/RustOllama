//! Windows anonymous Job Object, using the safe win32job 2.0.3 API.
//! The last handle is closed on stop/drop, with kill-on-close enabled.
//! No process enumeration outside this job, no arbitrary PID, no shell,
//! no breakaway flags. The optional gate waits for parent authorization
//! after assignment before spawning the provider; the helper starts outside.
//! win32job cannot query the job after the last handle is closed; an
//! independent host cleanup review is still mandatory after direct exit.
use super::Error;
use crate::lifecycle::Digest;
use std::{path::{Path, PathBuf}, sync::{Arc, atomic::{AtomicU8, Ordering}}};
use tokio::{process::{Child, ChildStdin, ChildStdout, Command},
    io::{AsyncReadExt, AsyncWriteExt}, time::{Instant, timeout_at}};
use win32job::{ExtendedLimitInfo, Job};

/// Principal-only verification of the exact launch intent. The caller
/// must verify the executable cannot create a child/effect before attach,
/// the surrounding job policy, OS handle ACLs and no handle duplication.
pub struct Review {
    pub fingerprint: Digest,
    pub dedicated: bool,
    pub trusted_pre_attach_behavior: bool,
    pub handle_isolation_verified: bool,
    pub parent_job_compatible: bool,
}
/// Reviewed helper artifact and immutable installation. The parent holds
/// the anonymous job and releases the helper only after exact membership.
pub struct GateReview {
    pub fingerprint: Digest,
    pub executable: PathBuf,
    pub digest: Digest,
    pub release_verified: bool,
    pub immutable_paths_verified: bool,
}
struct Gate { executable: PathBuf, digest: Digest }
#[derive(Clone, Copy, PartialEq, Eq)]
enum GateState { Waiting, Attempted, Released }
const RELEASE: &[u8; 8] = b"RACDX01!";
const ACK: &[u8; 8] = b"RACDXOK!";

/// Read-only lifecycle witness. Does not duplicate the job handle or
/// prevent kill-on-close. Only Group can publish observations.
#[derive(Clone)]
pub struct Witness { fingerprint: Digest, state: Arc<AtomicU8> }
impl Witness {
    pub fn fingerprint(&self) -> Digest { self.fingerprint }
    pub fn attached(&self) -> bool { self.state.load(Ordering::Acquire) == 1 }
    pub fn closed_empty(&self) -> bool { self.state.load(Ordering::Acquire) == 2 }
}
pub struct Group {
    job: Option<Job>,
    fingerprint: Digest,
    attached: bool,
    closed: bool,
    gate: Option<Gate>,
    gate_state: GateState,
    empty_observed: bool,
    state: Arc<AtomicU8>,
}
impl Group {
    pub fn new(review: Review) -> Result<Self, Error> {
        if review.fingerprint == [0;32] || !review.dedicated
            || !review.trusted_pre_attach_behavior || !review.handle_isolation_verified
            || !review.parent_job_compatible { return Err(Error::Review); }
        let mut limits = ExtendedLimitInfo::new();
        limits.limit_kill_on_job_close();
        // Fresh anonymous job, only kill-on-close requested. Never enable
        // either breakaway flag; raw job handles never leave this module.
        let job = Job::create_with_limit_info(&limits).map_err(|_| Error::Io)?;
        let group = Self { job: Some(job), fingerprint: review.fingerprint, attached: false, closed: false, gate: None, gate_state: GateState::Waiting, empty_observed: false, state: Arc::new(AtomicU8::new(0)) };
        group.require_empty()?;
        Ok(group)
    }
    pub fn fingerprint(&self) -> Digest { self.fingerprint }
    pub fn witness(&self) -> Result<Witness, Error> {
        self.require_empty()?;
        Ok(Witness { fingerprint: self.fingerprint, state: self.state.clone() })
    }
    pub fn with_gate(mut self, review: GateReview) -> Result<Self, Error> {
        if review.fingerprint != self.fingerprint || review.digest == [0;32]
            || !review.release_verified || !review.immutable_paths_verified
            || self.attached || self.closed || self.gate.is_some() {
            return Err(Error::Review);
        }
        let executable = super::canonical(&review.executable, true)?;
        if executable != review.executable
            || !executable.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("exe"))
            || super::hash_file(&executable)? != review.digest {
            return Err(Error::ChangedExecutable);
        }
        self.gate = Some(Gate { executable, digest: review.digest });
        Ok(self)
    }
    pub(super) fn has_gate(&self) -> bool { self.gate.is_some() }
    pub(super) fn verify_gate(&self) -> Result<(), Error> {
        if let Some(gate) = &self.gate {
            if super::canonical(&gate.executable, true)? != gate.executable
                || super::hash_file(&gate.executable)? != gate.digest {
                return Err(Error::ChangedExecutable);
            }
        }
        Ok(())
    }
    pub(super) fn command(&self, executable: &Path, expected: Digest, profile: &Path, cwd: &Path)
        -> Result<Command, Error> {
        let Some(gate) = &self.gate else {
            let mut command = Command::new(executable);
            command.arg("app-server");
            return Ok(command);
        };
        if &gate.executable == executable || gate.executable.starts_with(profile)
            || gate.executable.starts_with(cwd) || expected == [0;32] {
            return Err(Error::Review);
        }
        let hex = |digest: Digest| digest.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join("");
        let mut command = Command::new(&gate.executable);
        command.arg(executable).arg(hex(expected)).arg(hex(self.fingerprint));
        Ok(command)
    }
    /// Private stdio handshake. No RPC is sent until the helper has
    /// consumed exactly the release frame and acknowledged it. The
    /// helper is already a member of this exact anonymous job.
    pub(super) async fn release_gate(&mut self, child: &mut Child,
        input: &mut ChildStdin, output: &mut ChildStdout, wall: Instant) -> Result<(), Error> {
        if self.gate.is_none() { return Ok(()); }
        if self.gate_state != GateState::Waiting || Instant::now() >= wall {
            return Err(Error::State);
        }
        self.check_member(child)?;
        self.gate_state = GateState::Attempted;
        let mut frame = [0;40];
        frame[..8].copy_from_slice(RELEASE);
        frame[8..].copy_from_slice(&self.fingerprint);
        let mut reply = [0;8];
        let result = timeout_at(wall, async {
            input.write_all(&frame).await?;
            input.flush().await?;
            output.read_exact(&mut reply).await?;
            Ok::<(), std::io::Error>(())
        }).await;
        let result = match result {
            Ok(Ok(())) if &reply == ACK && Instant::now() < wall => self.check_member(child),
            Ok(Ok(())) => Err(Error::Review),
            Ok(Err(_)) => Err(Error::Io),
            Err(_) => Err(Error::Timeout),
        };
        if let Err(e) = result {
            self.request_close();
            let _ = child.start_kill();
            return Err(e);
        }
        self.gate_state = GateState::Released;
        Ok(())
    }
    /// A positive empty observation while the job is still owned is
    /// stronger than closing the handle. Never infer it after close.
    pub(super) fn observe_empty(&mut self) -> Result<bool, Error> {
        if !self.attached || self.closed { return Err(Error::State); }
        let empty = self.job.as_ref().ok_or(Error::State)?
            .query_process_id_list().map_err(|_| Error::Io)?.is_empty();
        self.empty_observed |= empty;
        Ok(empty)
    }
    pub(super) fn empty_observed(&self) -> bool { self.empty_observed }

    pub(super) fn require_empty(&self) -> Result<(), Error> {
        if self.attached || self.closed { return Err(Error::State); }
        let job = self.job.as_ref().ok_or(Error::State)?;
        if !job.query_process_id_list().map_err(|_| Error::Io)?.is_empty() {
            return Err(Error::Review);
        }
        Ok(())
    }
    pub(super) fn attach(&mut self, child: &mut Child) -> Result<(), Error> {
        self.require_empty()?;
        if child.try_wait().map_err(|_| Error::Io)?.is_some() { return Err(Error::Disconnected); }
        let handle = child.raw_handle().filter(|h| !h.is_null()).ok_or(Error::Disconnected)?;
        // Exact live Tokio child handle, never an opened PID or caller-supplied
        // raw value. This cast does not transfer ownership of the handle.
        let result = self.job.as_ref().ok_or(Error::State)?.assign_process(handle as isize);
        if result.is_err() { self.request_close(); return Err(Error::Io); }
        self.attached = true;
        if let Err(e) = self.check_member(child) { self.request_close(); return Err(e); }
        self.state.store(1, Ordering::Release);
        Ok(())
    }
    pub(super) fn check_member(&self, child: &mut Child) -> Result<(), Error> {
        if !self.attached || self.closed { return Err(Error::State); }
        if child.try_wait().map_err(|_| Error::Io)?.is_some() { return Err(Error::Disconnected); }
        let id = child.id().filter(|pid| *pid != 0).ok_or(Error::Disconnected)? as usize;
        let ids = self.job.as_ref().ok_or(Error::State)?.query_process_id_list().map_err(|_| Error::Io)?;
        if !ids.contains(&id) { return Err(Error::Review); }
        Ok(())
    }
    /// Request termination through kill-on-last-close. This is intentionally
    /// not an acknowledgement of termination or an empty job observation.
    pub(super) fn request_close(&mut self) {
        if self.closed { return; }
        // A successful pre-close query is necessary; closing a populated
        // job is a stop request, never proof that every member exited.
        let proven = self.attached && self.observe_empty().unwrap_or(false);
        drop(self.job.take());
        self.closed = true;
        self.state.store(if proven { 2 } else { 3 }, Ordering::Release);
    }
    pub(super) fn is_closed(&self) -> bool { self.closed }
    pub(super) fn require_closed_empty(&self) -> Result<(), Error> {
        self.require_closed()?;
        if self.state.load(Ordering::Acquire) != 2 { return Err(Error::Review); }
        Ok(())
    }
    pub(super) fn require_closed(&self) -> Result<(), Error> {
        if !self.attached || !self.closed || self.job.is_some() { return Err(Error::State); }
        Ok(())
    }
    /// Close stdin first in the caller, reap the directly owned helper,
    /// then wait for a positive empty-job observation before closing.
    /// No arbitrary PID termination and no post-close inference.
    pub(super) async fn drain_and_close(&mut self, child: &mut Child, wall: Instant)
        -> Result<Option<i32>, Error> {
        if self.closed || !self.attached { return Err(Error::State); }
        // Reserve a small part of the deadline for fallback cleanup.
        let graceful = wall.min(Instant::now() + std::time::Duration::from_secs(3));
        let status = match timeout_at(graceful, child.wait()).await {
            Ok(Ok(status)) => status,
            _ => {
                self.request_close();
                let _ = child.start_kill();
                let _ = timeout_at(wall, child.wait()).await;
                return Err(Error::Timeout);
            }
        };
        loop {
            if Instant::now() >= graceful {
                self.request_close();
                return Err(Error::Timeout);
            }
            if self.observe_empty()? {
                self.request_close();
                if self.state.load(Ordering::Acquire) != 2 { return Err(Error::Review); }
                return Ok(status.code());
            }
            tokio::time::sleep_until(graceful.min(Instant::now()+std::time::Duration::from_millis(20))).await;
        }
    }
}
impl Drop for Group {
    fn drop(&mut self) {
        if !self.closed { self.request_close(); }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    fn review() -> Review {
        Review { fingerprint: [1;32], dedicated: true, trusted_pre_attach_behavior: true,
            handle_isolation_verified: true, parent_job_compatible: true }
    }
    #[test]
    fn rejects_unreviewed_launch_and_closing_unused_job_is_not_exit() {
        let mut r = review(); r.handle_isolation_verified = false;
        assert!(Group::new(r).is_err());
        let mut group = Group::new(review()).unwrap();
        assert!(group.require_closed().is_err());
        group.request_close();
        assert!(group.require_closed().is_err());
        assert!(group.require_empty().is_err());
    }
    #[tokio::test]
    async fn owns_exact_child_handle_and_reaps_after_close() {
        let mut group = Group::new(review()).unwrap();
        let executable = std::env::current_exe().unwrap();
        // The helper test remains alive long enough for post-spawn attach.
        let mut child = tokio::process::Command::new(executable)
            .arg("--exact").arg("lifecycle::process::job::tests::owned_child_fixture")
            .env("RUST_AI_JOB_TEST_CHILD", "1")
            .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null()).kill_on_drop(true).spawn().unwrap();
        let witness = group.witness().unwrap();
        assert!(!witness.attached());
        assert!(!witness.closed_empty());
        group.attach(&mut child).unwrap();
        group.check_member(&mut child).unwrap();
        assert!(witness.attached());
        assert_eq!(group.observe_empty(), Ok(false));
        group.request_close();
        assert!(!witness.attached());
        assert!(!witness.closed_empty());
        assert!(group.require_closed_empty().is_err());
        assert!(!group.empty_observed());
        assert!(group.observe_empty().is_err());
        assert!(group.require_closed().is_ok());
        assert!(group.check_member(&mut child).is_err());
        assert!(tokio::time::timeout(std::time::Duration::from_secs(5), child.wait()).await.unwrap().is_ok());
    }
    #[tokio::test]
    async fn job_empty_observation_requires_live_handle_and_completed_child() {
        let mut group = Group::new(review()).unwrap();
        let witness = group.witness().unwrap();
        let executable = std::env::current_exe().unwrap();
        let mut child = Command::new(executable)
            .arg("--exact").arg("lifecycle::process::job::tests::owned_child_fixture")
            .env("RUST_AI_JOB_TEST_CHILD", "1")
            .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null()).kill_on_drop(true).spawn().unwrap();
        group.attach(&mut child).unwrap();
        assert_eq!(group.observe_empty(), Ok(false));
        child.kill().await.unwrap();
        let wall = Instant::now() + std::time::Duration::from_secs(5);
        loop {
            assert!(Instant::now() < wall);
            if group.observe_empty().unwrap() { break; }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        group.request_close();
        assert!(group.empty_observed());
        assert!(witness.closed_empty());
        assert!(group.require_closed_empty().is_ok());
        assert!(group.observe_empty().is_err());
    }
    #[test]
    fn owned_child_fixture() {
        if std::env::var_os("RUST_AI_JOB_TEST_CHILD").is_some() {
            std::thread::sleep(std::time::Duration::from_secs(10));
        }
    }
}
