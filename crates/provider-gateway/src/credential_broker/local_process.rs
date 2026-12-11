//! Direct-child supervision for principal-local credential consumers.
//! This is an actual OS process lifecycle primitive, not a sandbox, a Git
//! adapter, a provider login, or a process-tree containment mechanism.
//! F01/F05/F13/F14 must supply verified executable/staging, OS containment,
//! egress and an authenticated principal. Never use worker-supplied paths,
//! commands or credentials as arguments. No shell, inherited environment,
//! stdin, stdout or stderr is provided by this module.
use super::supervised::{Control, StopReason};
use std::{ffi::OsStr, path::Path, process::{ExitStatus, Stdio}, time::Duration};
use tokio::process::{Child, Command};

const MAX_ARGS: usize = 128;
const MAX_ARG_BYTES: usize = 8192;
const CLEANUP_LIMIT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpawnError { Configuration, Stopped, Uncertain }

/// Proof of direct child exit only. Never convert Reaped alone into
/// effects_resolved: descendants, egress, staged artifacts, credential
/// copies and provider-side effects remain outside this primitive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cleanup { Reaped(ExitStatus), Unconfirmed }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Observation {
    Exited(ExitStatus),
    Stopped { reason: StopReason, cleanup: Cleanup },
    WaitFailed { cleanup: Cleanup },
    AlreadyObserved,
}

/// Retains the exact OS child handle even after an uncertain observation.
/// No PID-based kill, because a PID can be reused. Drop requests best-effort
/// termination via Tokio kill_on_drop; it does not prove exit or cleanup.
pub struct DirectChild {
    child: Child,
    observed: bool,
    reaped: Option<ExitStatus>,
}

impl DirectChild {
    /// Only for a trusted local registry, after executable identity and
    /// filesystem isolation have been established. Absolute paths are a
    /// syntactic guard, not a check of file identity or symlinks.
    /// Args must be generated from reviewed non-secret parameters.
    /// Deliberately excludes .bat/.cmd on Windows and provides no shell.
    pub fn spawn(program: &Path, cwd: &Path, args: &[&OsStr], control: &Control)
        -> Result<Self, SpawnError> {
        if !program.is_absolute() || !cwd.is_absolute() || args.len() > MAX_ARGS
            || args.iter().any(|arg| arg.as_encoded_bytes().len() > MAX_ARG_BYTES
                || arg.as_encoded_bytes().contains(&0)) {
            return Err(SpawnError::Configuration);
        }
        #[cfg(windows)]
        if !program.extension().and_then(OsStr::to_str)
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe")) {
            return Err(SpawnError::Configuration);
        }
        if control.stop_requested() { return Err(SpawnError::Stopped); }
        let mut command = Command::new(program);
        command.current_dir(cwd).args(args).env_clear()
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
            .kill_on_drop(true);
        // No await or retry between the last check and OS spawn. A race
        // with cancellation is handled by observe/stop_and_reap below.
        if control.stop_requested() { return Err(SpawnError::Stopped); }
        let child = command.spawn().map_err(|_| SpawnError::Uncertain)?;
        Ok(Self { child, observed: false, reaped: None })
    }

    /// The one-shot wait uses the broker's monotonic deadline and watch.
    /// A cancelled wait drops only the wait future, not the child handle.
    /// The caller must not abort the containing task as a substitute for
    /// stop_and_reap; if it does, the durable hold still needs recovery.
    pub async fn observe(&mut self, control: &mut Control) -> Observation {
        if self.observed { return Observation::AlreadyObserved; }
        self.observed = true;
        match control.observe(self.child.wait()).await {
            Ok(Ok(status)) => {
                self.reaped = Some(status);
                Observation::Exited(status)
            },
            Ok(Err(_)) => Observation::WaitFailed { cleanup: self.stop_and_reap().await },
            Err(reason) => Observation::Stopped { reason, cleanup: self.stop_and_reap().await },
        }
    }

    /// Explicit local cleanup, including after a task cancellation or
    /// failed observation. Bounded wait; no automatic retry or escalation
    /// to arbitrary PIDs. Keep this object on Unconfirmed if possible.
    /// Never claim that a child exiting means its descendants stopped.
    pub async fn stop_and_reap(&mut self) -> Cleanup {
        self.observed = true;
        if let Some(status) = self.reaped { return Cleanup::Reaped(status); }
        if let Ok(Some(status)) = self.child.try_wait() {
            self.reaped = Some(status);
            return Cleanup::Reaped(status);
        }
        // A failed kill can mean the child raced to exit. Only a
        // subsequent observed exit can certify this direct child reaped.
        let _ = self.child.start_kill();
        match tokio::time::timeout(CLEANUP_LIMIT, self.child.wait()).await {
            Ok(Ok(status)) => {
                self.reaped = Some(status);
                Cleanup::Reaped(status)
            },
            _ => Cleanup::Unconfirmed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::credential_broker::supervised::StopSource;

    // Run the test executable itself, not a shell or external dependency.
    // These fixtures are excluded from normal test execution.
    #[test]
    #[ignore]
    fn child_wait_fixture() { std::thread::sleep(Duration::from_secs(30)); }

    #[test]
    #[ignore]
    fn child_exit_fixture() {}

    fn fixture(name: &str, control: &Control) -> DirectChild {
        let Ok(program) = std::env::current_exe() else { panic!("test executable unavailable"); };
        let Ok(cwd) = std::env::current_dir() else { panic!("test cwd unavailable"); };
        let full = format!("credential_broker::local_process::tests::{name}");
        let args = [OsStr::new("--ignored"), OsStr::new("--exact"), OsStr::new(&full)];
        let Ok(child) = DirectChild::spawn(&program, &cwd, &args, control)
            else { panic!("fixture spawn failed"); };
        child
    }

    #[tokio::test]
    async fn actual_child_exit_is_observed_once() {
        let (_source, mut control) = StopSource::pair(0, 60_000);
        let mut child = fixture("child_exit_fixture", &control);
        let result = child.observe(&mut control).await;
        assert!(matches!(result, Observation::Exited(status) if status.success()));
        assert_eq!(child.observe(&mut control).await, Observation::AlreadyObserved);
        assert!(matches!(child.stop_and_reap().await, Cleanup::Reaped(_)));
    }

    #[tokio::test]
    async fn actual_child_is_killed_and_reaped_on_revocation() {
        let (source, mut control) = StopSource::pair(0, 60_000);
        let mut child = fixture("child_wait_fixture", &control);
        source.request();
        let result = child.observe(&mut control).await;
        assert!(matches!(result, Observation::Stopped { reason: StopReason::Requested,
            cleanup: Cleanup::Reaped(status) } if !status.success()));
    }

    #[tokio::test]
    async fn actual_child_is_killed_and_reaped_on_deadline() {
        let (_source, mut control) = StopSource::pair(0, 2_000);
        let mut child = fixture("child_wait_fixture", &control);
        let result = child.observe(&mut control).await;
        assert!(matches!(result, Observation::Stopped { reason: StopReason::Deadline,
            cleanup: Cleanup::Reaped(status) } if !status.success()));
    }

    #[tokio::test]
    async fn cancelled_wait_preserves_handle_for_explicit_cleanup() {
        let (_source, mut control) = StopSource::pair(0, 60_000);
        let mut child = fixture("child_wait_fixture", &control);
        // Poll the observation, then cancel its future while child runs.
        assert!(tokio::time::timeout(Duration::from_millis(50),
            child.observe(&mut control)).await.is_err());
        assert_eq!(child.observe(&mut control).await, Observation::AlreadyObserved);
        assert!(matches!(child.stop_and_reap().await, Cleanup::Reaped(status) if !status.success()));
    }

    #[tokio::test]
    async fn explicit_cleanup_before_observation_is_not_success() {
        let (_source, mut control) = StopSource::pair(0, 60_000);
        let mut child = fixture("child_wait_fixture", &control);
        assert!(matches!(child.stop_and_reap().await, Cleanup::Reaped(status) if !status.success()));
        assert_eq!(child.observe(&mut control).await, Observation::AlreadyObserved);
    }

    #[tokio::test]
    async fn refuses_relative_or_already_stopped_spawn() {
        let (source, control) = StopSource::pair(0, 60_000);
        let Ok(cwd) = std::env::current_dir() else { panic!("test cwd unavailable"); };
        let Ok(program) = std::env::current_exe() else { panic!("test executable unavailable"); };
        assert!(matches!(DirectChild::spawn(Path::new("relative.exe"), &cwd, &[], &control),
            Err(SpawnError::Configuration)));
        source.request();
        assert!(matches!(DirectChild::spawn(&program, &cwd, &[], &control), Err(SpawnError::Stopped)));
    }
}
