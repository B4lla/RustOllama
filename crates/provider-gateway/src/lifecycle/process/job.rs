//! Windows anonymous Job Object, using the safe win32job 2.0.3 API.
//! The last handle is closed on stop/drop, with kill-on-close enabled.
//! No process enumeration outside this job, no arbitrary PID, no shell,
//! no breakaway flags. Assignment is post-spawn, not atomic at exec.
//! win32job cannot query the job after the last handle is closed; an
//! independent host cleanup review is still mandatory after direct exit.
use super::Error;
use crate::lifecycle::Digest;
use tokio::process::Child;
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
pub struct Group {
    job: Option<Job>,
    fingerprint: Digest,
    attached: bool,
    closed: bool,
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
        let group = Self { job: Some(job), fingerprint: review.fingerprint, attached: false, closed: false };
        group.require_empty()?;
        Ok(group)
    }
    pub fn fingerprint(&self) -> Digest { self.fingerprint }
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
        drop(self.job.take());
        self.closed = true;
    }
    pub(super) fn require_closed(&self) -> Result<(), Error> {
        if !self.attached || !self.closed || self.job.is_some() { return Err(Error::State); }
        Ok(())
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
        group.attach(&mut child).unwrap();
        group.check_member(&mut child).unwrap();
        group.request_close();
        assert!(group.require_closed().is_ok());
        assert!(group.check_member(&mut child).is_err());
        assert!(tokio::time::timeout(std::time::Duration::from_secs(5), child.wait()).await.unwrap().is_ok());
    }
    #[test]
    fn owned_child_fixture() {
        if std::env::var_os("RUST_AI_JOB_TEST_CHILD").is_some() {
            std::thread::sleep(std::time::Duration::from_secs(10));
        }
    }
}
