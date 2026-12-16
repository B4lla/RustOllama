//! Direct-child supervision for principal-local credential consumers.
//! This is an actual OS process lifecycle primitive, not a sandbox, a Git
//! adapter, a provider login, or a process-tree containment mechanism.
//! F01/F05/F13/F14 must supply verified executable/staging, OS containment,
//! egress and an authenticated principal. Never use worker-supplied paths,
//! commands or credentials as arguments. No shell, inherited environment,
//! stdin, stdout or stderr is provided by this module.
use super::{
    Grant, Hash, host,
    supervised::{Control, StopReason},
};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsStr,
    path::Path,
    process::{ExitStatus, Stdio},
    time::Duration,
};
use tokio::process::{Child, Command};
use tokio::{sync::watch, task::JoinHandle};

/// Opt-in, reviewed Linux cgroup v2 process-tree ownership.
#[cfg(target_os = "linux")]
pub mod linux_tree;
/// Opt-in Windows Job Object ownership, using the same safe wrapper as F13.
#[cfg(all(windows, feature = "windows-process-tree"))]
pub mod windows_tree;

// Platform facade: consumers use one physical task/report API, without
// falling back to an uncontained DirectChild on unsupported targets.
#[cfg(target_os = "linux")]
pub use linux_tree::{Review as TreeReview, TreeTask as ContainedTask};
#[cfg(all(windows, feature = "windows-process-tree"))]
pub use windows_tree::{Review as TreeReview, TreeTask as ContainedTask};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeObservation {
    Exited(ExitStatus),
    Stopped(StopReason),
    GateFailed,
    WaitFailed,
    TaskLost,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupCleanup {
    /// Observed empty, without a group kill being needed.
    Empty,
    /// Group termination requested; then observed empty.
    Terminated,
    /// Windows kill-on-last-close requested; emptiness was not observed.
    TerminationRequested,
    Unconfirmed,
}
/// Physical evidence only: neither empty nor terminated is provider-side
/// reconciliation, credential revocation or a broker Terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Report {
    pub observation: TreeObservation,
    pub child: Cleanup,
    pub group: GroupCleanup,
}

impl Report {
    /// Positive evidence of process-tree cleanup only. Never sufficient
    /// on its own for effects_resolved or permission/credential cleanup.
    pub fn tree_empty(&self) -> bool {
        matches!(self.child, Cleanup::Reaped(_))
            && matches!(self.group, GroupCleanup::Empty | GroupCleanup::Terminated)
    }
}

const MAX_ARGS: usize = 128;
const MAX_ARG_BYTES: usize = 8192;
const CLEANUP_LIMIT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpawnError {
    Configuration,
    Stopped,
    Uncertain,
}

/// Proof of direct child exit only. Never convert Reaped alone into
/// effects_resolved: descendants, egress, staged artifacts, credential
/// copies and provider-side effects remain outside this primitive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cleanup {
    Reaped(ExitStatus),
    Unconfirmed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Observation {
    Exited(ExitStatus),
    Stopped {
        reason: StopReason,
        cleanup: Cleanup,
    },
    WaitFailed {
        cleanup: Cleanup,
    },
    AlreadyObserved,
}

/// Retains the exact OS child handle even after an uncertain observation.
/// No PID-based kill, because a PID can be reused. Drop requests best-effort
/// termination via Tokio kill_on_drop; it does not prove exit or cleanup.
pub struct DirectChild {
    child: Child,
    control: Control,
    observed: bool,
    reaped: Option<ExitStatus>,
}

impl DirectChild {
    /// Only for a trusted local registry, after executable identity and
    /// filesystem isolation have been established. Absolute paths are a
    /// syntactic guard, not a check of file identity or symlinks.
    /// Args must be generated from reviewed non-secret parameters.
    /// Deliberately excludes .bat/.cmd on Windows and provides no shell.
    pub fn spawn(
        program: &Path,
        cwd: &Path,
        args: &[&OsStr],
        control: Control,
    ) -> Result<Self, SpawnError> {
        if !program.is_absolute()
            || !cwd.is_absolute()
            || args.len() > MAX_ARGS
            || args.iter().any(|arg| {
                arg.as_encoded_bytes().len() > MAX_ARG_BYTES || arg.as_encoded_bytes().contains(&0)
            })
        {
            return Err(SpawnError::Configuration);
        }
        #[cfg(windows)]
        if !program
            .extension()
            .and_then(OsStr::to_str)
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        {
            return Err(SpawnError::Configuration);
        }
        if control.stop_requested() {
            return Err(SpawnError::Stopped);
        }
        let mut command = Command::new(program);
        command
            .current_dir(cwd)
            .args(args)
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        // No await or retry between the last check and OS spawn. A race
        // with cancellation is handled by observe/stop_and_reap below.
        if control.stop_requested() {
            return Err(SpawnError::Stopped);
        }
        let child = command.spawn().map_err(|_| SpawnError::Uncertain)?;
        Ok(Self {
            child,
            control,
            observed: false,
            reaped: None,
        })
    }

    /// The one-shot wait uses the broker's monotonic deadline and watch.
    /// A cancelled wait drops only the wait future, not the child handle.
    /// The caller must not abort the containing task as a substitute for
    /// stop_and_reap; if it does, the durable hold still needs recovery.
    pub async fn observe(&mut self) -> Observation {
        if self.observed {
            return Observation::AlreadyObserved;
        }
        self.observed = true;
        match self.control.observe(self.child.wait()).await {
            Ok(Ok(status)) => {
                self.reaped = Some(status);
                Observation::Exited(status)
            }
            Ok(Err(_)) => Observation::WaitFailed {
                cleanup: self.stop_and_reap().await,
            },
            Err(reason) => Observation::Stopped {
                reason,
                cleanup: self.stop_and_reap().await,
            },
        }
    }

    /// Explicit local cleanup, including after a task cancellation or
    /// failed observation. Bounded wait; no automatic retry or escalation
    /// to arbitrary PIDs. Keep this object on Unconfirmed if possible.
    /// Never claim that a child exiting means its descendants stopped.
    pub async fn stop_and_reap(&mut self) -> Cleanup {
        self.observed = true;
        if let Some(status) = self.reaped {
            return Cleanup::Reaped(status);
        }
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
            }
            _ => Cleanup::Unconfirmed,
        }
    }
}

/// A physical direct-child report, not a broker Terminal. Neither a
/// successful exit nor a reaped child establishes external effects,
/// descendant cleanup or credential deletion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskReport {
    Child(Observation),
    TaskLost,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskError {
    Scope,
    Consumed,
}

/// One trusted local task per dispatched operation. The task owns both
/// the child and its original Control; callers cannot replace the control
/// or lose the OS handle merely by cancelling a result wait. No replay,
/// detached automatic retry, remote serialization or raw process output.
/// The host must await collect before dropping the runtime.
pub struct LocalTask {
    grant: Grant,
    handle: Hash,
    stop: watch::Sender<bool>,
    join: Option<JoinHandle<TaskReport>>,
}

impl LocalTask {
    /// Bind the handle to the exact grant, including audience and epoch.
    /// No secret material or process PID is used as the handle.
    fn handle_for(grant: &Grant) -> Hash {
        let mut h = Sha256::new();
        h.update(b"rustollama.credential.direct-task.v1");
        h.update(grant.broker_epoch);
        h.update(grant.incarnation.to_be_bytes());
        h.update(grant.id.to_be_bytes());
        h.update(grant.nonce);
        h.update(grant.audience.id);
        h.update(grant.audience.epoch.to_be_bytes());
        h.update(grant.audience.certificate_spki);
        h.update(grant.expires_ms.to_be_bytes());
        h.finalize().into()
    }

    /// The caller is the trusted supervisor, not IPC. The caller must
    /// already hold the broker's durable launch intent and exclusive lease.
    /// Only verified local paths/non-secret args are accepted. This does
    /// not install process-tree containment or authorize egress.
    pub fn spawn(
        grant: &Grant,
        program: &Path,
        cwd: &Path,
        args: &[&OsStr],
        control: Control,
    ) -> Result<Self, SpawnError> {
        // Check before creating any OS process. Tokio process support must
        // be enabled in the host runtime (as in the daemon).
        let runtime =
            tokio::runtime::Handle::try_current().map_err(|_| SpawnError::Configuration)?;
        let handle = Self::handle_for(grant);
        if handle == [0; 32] {
            return Err(SpawnError::Configuration);
        }
        let mut child = DirectChild::spawn(program, cwd, args, control)?;
        let (stop, mut requested) = watch::channel(false);
        let join = runtime.spawn(async move {
            let result = tokio::select! {
                biased;
                _ = wait_stop(&mut requested) => None,
                observation = child.observe() => Some(observation),
            };
            let observation = match result {
                Some(observation) => observation,
                None => Observation::Stopped {
                    reason: StopReason::Requested,
                    cleanup: child.stop_and_reap().await,
                },
            };
            TaskReport::Child(observation)
        });
        Ok(Self {
            grant: *grant,
            handle,
            stop,
            join: Some(join),
        })
    }

    pub fn handle(&self) -> Hash {
        self.handle
    }

    /// Independent signal for maintenance, not reap evidence.
    pub fn stop_signal(&self) -> Result<host::StopSignal, host::Error> {
        host::StopSignal::new(self.grant, self.handle, self.stop.clone())
    }

    /// Nonblocking stop request. An accepted signal is not proof of
    /// termination. Idempotent for the same grant, rejects other grants.
    pub fn request_stop(&self, grant: &Grant) -> Result<(), TaskError> {
        if *grant != self.grant {
            return Err(TaskError::Scope);
        }
        self.stop.send_replace(true);
        Ok(())
    }

    /// Explicit shutdown of this exact physical task. Stop is latched
    /// before awaiting; if the wait is cancelled the caller retains the
    /// JoinHandle and can collect again. A previously completed exit can
    /// still be returned: this report never authorizes broker completion.
    pub async fn stop_and_collect(
        &mut self,
        grant: &Grant,
        handle: Hash,
    ) -> Result<TaskReport, TaskError> {
        if *grant != self.grant || handle != self.handle {
            return Err(TaskError::Scope);
        }
        if self.join.is_none() {
            return Err(TaskError::Consumed);
        }
        self.request_stop(grant)?;
        self.collect(grant, handle).await
    }

    /// Cancellation-safe collection: borrow the join handle across await
    /// and consume it only once ready. A panic or lost task stays uncertain.
    /// No mapping to effects_resolved or automatic broker reconciliation.
    pub async fn collect(&mut self, grant: &Grant, handle: Hash) -> Result<TaskReport, TaskError> {
        if *grant != self.grant || handle != self.handle {
            return Err(TaskError::Scope);
        }
        let join = self.join.as_mut().ok_or(TaskError::Consumed)?;
        let result = (&mut *join).await;
        self.join = None;
        Ok(result.unwrap_or(TaskReport::TaskLost))
    }
}
impl host::Stopper for LocalTask {
    fn request_stop(&mut self, grant: &Grant) -> Result<(), host::Error> {
        LocalTask::request_stop(self, grant).map_err(|_| host::Error::StopFailed)
    }
}
impl Drop for LocalTask {
    fn drop(&mut self) {
        // Do not abort the cleanup task; signal it. Runtime shutdown can
        // still prevent a reap, so the durable hold must remain.
        self.stop.send_replace(true);
    }
}

async fn wait_stop(receiver: &mut watch::Receiver<bool>) {
    loop {
        if *receiver.borrow() {
            return;
        }
        if receiver.changed().await.is_err() {
            return;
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
    fn child_wait_fixture() {
        std::thread::sleep(Duration::from_secs(30));
    }

    #[test]
    #[ignore]
    fn child_exit_fixture() {}

    fn fixture(name: &str, control: Control) -> DirectChild {
        let Ok(program) = std::env::current_exe() else {
            panic!("test executable unavailable");
        };
        let Ok(cwd) = std::env::current_dir() else {
            panic!("test cwd unavailable");
        };
        let full = format!("credential_broker::local_process::tests::{name}");
        let args = [
            OsStr::new("--ignored"),
            OsStr::new("--exact"),
            OsStr::new(&full),
        ];
        let Ok(child) = DirectChild::spawn(&program, &cwd, &args, control) else {
            panic!("fixture spawn failed");
        };
        child
    }

    #[tokio::test]
    async fn actual_child_exit_is_observed_once() {
        let (_source, control) = StopSource::pair(0, 60_000);
        let mut child = fixture("child_exit_fixture", control);
        let result = child.observe().await;
        assert!(matches!(result, Observation::Exited(status) if status.success()));
        assert_eq!(child.observe().await, Observation::AlreadyObserved);
        assert!(matches!(child.stop_and_reap().await, Cleanup::Reaped(_)));
    }

    #[tokio::test]
    async fn actual_child_is_killed_and_reaped_on_revocation() {
        let (source, control) = StopSource::pair(0, 60_000);
        let mut child = fixture("child_wait_fixture", control);
        source.request();
        let result = child.observe().await;
        assert!(
            matches!(result, Observation::Stopped { reason: StopReason::Requested,
            cleanup: Cleanup::Reaped(status) } if !status.success())
        );
    }

    #[tokio::test]
    async fn actual_child_is_killed_and_reaped_on_deadline() {
        let (_source, control) = StopSource::pair(0, 2_000);
        let mut child = fixture("child_wait_fixture", control);
        let result = child.observe().await;
        assert!(
            matches!(result, Observation::Stopped { reason: StopReason::Deadline,
            cleanup: Cleanup::Reaped(status) } if !status.success())
        );
    }

    #[tokio::test]
    async fn cancelled_wait_preserves_handle_for_explicit_cleanup() {
        let (_source, control) = StopSource::pair(0, 60_000);
        let mut child = fixture("child_wait_fixture", control);
        // Poll the observation, then cancel its future while child runs.
        assert!(
            tokio::time::timeout(Duration::from_millis(50), child.observe())
                .await
                .is_err()
        );
        assert_eq!(child.observe().await, Observation::AlreadyObserved);
        assert!(
            matches!(child.stop_and_reap().await, Cleanup::Reaped(status) if !status.success())
        );
    }

    #[tokio::test]
    async fn explicit_cleanup_before_observation_is_not_success() {
        let (_source, control) = StopSource::pair(0, 60_000);
        let mut child = fixture("child_wait_fixture", control);
        assert!(
            matches!(child.stop_and_reap().await, Cleanup::Reaped(status) if !status.success())
        );
        assert_eq!(child.observe().await, Observation::AlreadyObserved);
    }

    #[tokio::test]
    async fn refuses_relative_or_already_stopped_spawn() {
        let (_source, control) = StopSource::pair(0, 60_000);
        let Ok(cwd) = std::env::current_dir() else {
            panic!("test cwd unavailable");
        };
        let Ok(program) = std::env::current_exe() else {
            panic!("test executable unavailable");
        };
        assert!(matches!(
            DirectChild::spawn(Path::new("relative.exe"), &cwd, &[], control),
            Err(SpawnError::Configuration)
        ));
        let (source, control) = StopSource::pair(0, 60_000);
        source.request();
        assert!(matches!(
            DirectChild::spawn(&program, &cwd, &[], control),
            Err(SpawnError::Stopped)
        ));
    }

    fn grant(id: u64) -> Grant {
        Grant {
            broker_epoch: [1; 32],
            incarnation: 1,
            id,
            nonce: [2; 32],
            audience: crate::credential_broker::Node {
                id: [3; 32],
                epoch: 1,
                certificate_spki: [4; 32],
            },
            expires_ms: 60_000,
        }
    }

    fn task(grant: &Grant, control: Control) -> LocalTask {
        let Ok(program) = std::env::current_exe() else {
            panic!("test executable unavailable");
        };
        let Ok(cwd) = std::env::current_dir() else {
            panic!("test cwd unavailable");
        };
        let args = [
            OsStr::new("--ignored"),
            OsStr::new("--exact"),
            OsStr::new("credential_broker::local_process::tests::child_wait_fixture"),
        ];
        let Ok(task) = LocalTask::spawn(grant, &program, &cwd, &args, control) else {
            panic!("task spawn failed");
        };
        task
    }

    #[tokio::test]
    async fn task_stops_without_a_collector_running() {
        let (source, control) = StopSource::pair(0, 60_000);
        let grant = grant(1);
        let mut task = task(&grant, control);
        source.request();
        let handle = task.handle();
        let result =
            tokio::time::timeout(Duration::from_secs(8), task.collect(&grant, handle)).await;
        assert!(matches!(
            result,
            Ok(Ok(TaskReport::Child(Observation::Stopped {
                reason: StopReason::Requested,
                cleanup: Cleanup::Reaped(_)
            })))
        ));
        assert_eq!(task.collect(&grant, handle).await, Err(TaskError::Consumed));
    }

    #[tokio::test]
    async fn host_stop_exact_grant_and_handle_required() {
        let (_source, control) = StopSource::pair(0, 60_000);
        let first = grant(1);
        let other = grant(2);
        let mut task = task(&first, control);
        let handle = task.handle();
        assert_ne!(handle, LocalTask::handle_for(&other));
        assert_eq!(task.request_stop(&other), Err(TaskError::Scope));
        assert_eq!(task.collect(&other, handle).await, Err(TaskError::Scope));
        assert_eq!(task.collect(&first, [0; 32]).await, Err(TaskError::Scope));
        assert!(host::Stopper::request_stop(&mut task, &first).is_ok());
        assert!(matches!(
            task.collect(&first, handle).await,
            Ok(TaskReport::Child(Observation::Stopped {
                cleanup: Cleanup::Reaped(_),
                ..
            }))
        ));
    }

    #[tokio::test]
    async fn cancelled_collection_keeps_task_and_cleanup_handle() {
        let (_source, control) = StopSource::pair(0, 60_000);
        let grant = grant(1);
        let mut task = task(&grant, control);
        let handle = task.handle();
        assert!(
            tokio::time::timeout(Duration::from_millis(50), task.collect(&grant, handle))
                .await
                .is_err()
        );
        assert!(task.request_stop(&grant).is_ok());
        assert!(matches!(
            task.collect(&grant, handle).await,
            Ok(TaskReport::Child(Observation::Stopped {
                cleanup: Cleanup::Reaped(_),
                ..
            }))
        ));
    }

    #[tokio::test]
    async fn stop_and_collect_is_exact_and_consumes_only_the_physical_report() {
        let (_source, control) = StopSource::pair(0, 60_000);
        let first = grant(1);
        let other = grant(2);
        let mut task = task(&first, control);
        let handle = task.handle();
        assert_eq!(
            task.stop_and_collect(&other, handle).await,
            Err(TaskError::Scope)
        );
        assert_eq!(
            task.stop_and_collect(&first, [0; 32]).await,
            Err(TaskError::Scope)
        );
        assert!(!*task.stop.borrow());
        assert!(matches!(
            task.stop_and_collect(&first, handle).await,
            Ok(TaskReport::Child(Observation::Stopped {
                cleanup: Cleanup::Reaped(_),
                ..
            }))
        ));
        assert_eq!(
            task.stop_and_collect(&first, handle).await,
            Err(TaskError::Consumed)
        );
    }

    #[tokio::test]
    async fn task_deadline_does_not_depend_on_collect() {
        let (_source, control) = StopSource::pair(0, 2_000);
        let grant = grant(1);
        let mut task = task(&grant, control);
        let handle = task.handle();
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(8), task.collect(&grant, handle)).await,
            Ok(Ok(TaskReport::Child(Observation::Stopped {
                reason: StopReason::Deadline,
                cleanup: Cleanup::Reaped(_)
            })))
        ));
    }
}
