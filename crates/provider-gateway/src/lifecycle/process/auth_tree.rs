//! Shared inference and authentication-child cleanup. A direct child is not a process
//! tree. Linux uses an explicitly reviewed delegated cgroup, when provided;
//! the legacy path still needs independent external cleanup evidence.
use super::Error;
use crate::lifecycle::Digest;
use tokio::{
    process::Child,
    time::{Instant, timeout_at},
};

#[derive(Default)]
pub(super) struct Tree {
    #[cfg(target_os = "linux")]
    group: Option<super::cgroup::Group>,
    #[cfg(windows)]
    job: Option<super::job::Group>,
}
impl Tree {
    #[cfg(target_os = "linux")]
    pub(super) fn with_group(group: super::cgroup::Group) -> Self {
        Self { group: Some(group) }
    }
    #[cfg(target_os = "linux")]
    pub(super) fn has_group(&self) -> bool {
        self.group.is_some()
    }
    #[cfg(windows)]
    pub(super) fn with_job(job: super::job::Group) -> Self {
        Self { job: Some(job) }
    }
    #[cfg(windows)]
    pub(super) fn has_job(&self) -> bool {
        self.job.is_some()
    }
    pub(super) fn prepare(&mut self, _fingerprint: Digest) -> Result<(), Error> {
        #[cfg(target_os = "linux")]
        if let Some(group) = &mut self.group {
            if group.fingerprint() != _fingerprint {
                return Err(Error::Review);
            }
            group.require_empty()?;
            group.verify_gate()?;
        }
        #[cfg(windows)]
        if let Some(job) = &mut self.job {
            if job.fingerprint() != _fingerprint {
                return Err(Error::Review);
            }
            job.require_empty()?;
            job.verify_gate()?;
        }
        Ok(())
    }
    pub(super) fn command(
        &self,
        executable: &std::path::Path,
        _expected: Digest,
        _profile: &std::path::Path,
        _cwd: &std::path::Path,
    ) -> Result<tokio::process::Command, Error> {
        #[cfg(target_os = "linux")]
        if let Some(group) = &self.group {
            return group.command(executable, _expected, _profile, _cwd);
        }
        #[cfg(windows)]
        if let Some(job) = &self.job {
            return job.command(executable, _expected, _profile, _cwd);
        }
        let mut command = tokio::process::Command::new(executable);
        command.arg("app-server");
        Ok(command)
    }
    #[cfg(target_os = "linux")]
    pub(super) fn has_pre_exec_gate(&self) -> bool {
        self.group.as_ref().is_some_and(|group| group.has_gate())
    }
    #[cfg(windows)]
    pub(super) fn has_pre_exec_gate(&self) -> bool {
        self.job.as_ref().is_some_and(|job| job.has_gate())
    }
    pub(super) async fn release_gate(
        &mut self,
        _child: &mut Child,
        _input: &mut tokio::process::ChildStdin,
        _output: &mut tokio::process::ChildStdout,
        _wall: Instant,
    ) -> Result<(), Error> {
        #[cfg(target_os = "linux")]
        if let Some(group) = &mut self.group {
            return group.release_gate(_child, _input, _output, _wall).await;
        }
        #[cfg(windows)]
        if let Some(job) = &mut self.job {
            return job.release_gate(_child, _input, _output, _wall).await;
        }
        Ok(())
    }
    pub(super) fn attach(&mut self, _child: &mut Child) -> Result<(), Error> {
        #[cfg(target_os = "linux")]
        if let Some(group) = &mut self.group {
            if let Err(e) = group.attach(_child) {
                let _ = _child.start_kill();
                return Err(e);
            }
        }
        #[cfg(windows)]
        if let Some(job) = &mut self.job {
            if let Err(e) = job.attach(_child) {
                let _ = _child.start_kill();
                return Err(e);
            }
        }
        Ok(())
    }
    pub(super) fn check(&mut self, child: &mut Child) -> Result<(), Error> {
        if !matches!(child.try_wait(), Ok(None)) {
            return Err(Error::Disconnected);
        }
        #[cfg(target_os = "linux")]
        if let Some(group) = &mut self.group {
            group.check_member(child)?;
        }
        #[cfg(windows)]
        if let Some(job) = &mut self.job {
            job.check_member(child)?;
        }
        Ok(())
    }
    pub(super) fn signal(&mut self, child: &mut Child) -> Result<(), Error> {
        // Always signal the direct child even if group termination failed.
        #[cfg(target_os = "linux")]
        let group = self.group.as_mut().map_or(Ok(()), |g| g.kill());
        #[cfg(windows)]
        if let Some(job) = &mut self.job {
            // Readback is possible only before the last handle closes.
            let _ = job.observe_empty();
            job.request_close();
        }
        let direct = if child.try_wait().map_err(|_| Error::Io)?.is_none() {
            if child.start_kill().is_err() && child.try_wait().map_err(|_| Error::Io)?.is_none() {
                Err(Error::Io)
            } else {
                Ok(())
            }
        } else {
            Ok(())
        };
        #[cfg(target_os = "linux")]
        group?;
        direct
    }
    pub(super) async fn stop(
        &mut self,
        child: &mut Child,
        wall: Instant,
    ) -> Result<Option<i32>, Error> {
        if Instant::now() >= wall {
            return Err(Error::Timeout);
        }
        self.signal(child)?;
        let status = timeout_at(wall, child.wait())
            .await
            .map_err(|_| Error::Timeout)?
            .map_err(|_| Error::Io)?;
        #[cfg(target_os = "linux")]
        if let Some(group) = &mut self.group {
            group.wait_empty(wall).await?;
        }
        if Instant::now() >= wall {
            return Err(Error::Timeout);
        }
        Ok(status.code())
    }
    #[cfg(windows)]
    pub(super) fn job_empty_observed(&self) -> bool {
        self.job.as_ref().is_some_and(|job| job.empty_observed())
    }
    /// Local cleanup barrier only. On Windows the last job handle has
    /// been closed; this is NOT proof that all descendants are gone.
    /// The caller must additionally obtain independent exit evidence.
    pub(super) fn verify_cleanup_barrier(&mut self) -> Result<(), Error> {
        #[cfg(target_os = "linux")]
        if let Some(group) = &mut self.group {
            group.require_empty()?;
        }
        #[cfg(windows)]
        if let Some(job) = &mut self.job {
            job.require_closed()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    #[tokio::test]
    async fn elapsed_deadline_does_not_report_exit() {
        // Spawn the current test executable with a filter that matches no
        // tests; no shell, external command or real Codex account needed.
        let exe = std::env::current_exe().unwrap();
        let mut child = tokio::process::Command::new(exe)
            .arg("--exact")
            .arg("nonexistent_test")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut tree = Tree::default();
        assert_eq!(
            tree.stop(&mut child, Instant::now()).await,
            Err(Error::Timeout)
        );
        let wall = Instant::now() + std::time::Duration::from_secs(5);
        assert!(tree.stop(&mut child, wall).await.is_ok());
    }
}
