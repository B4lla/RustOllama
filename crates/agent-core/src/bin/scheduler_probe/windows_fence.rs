//! Anonymous per-attempt Job Object. No project-owned unsafe code, PID
//! lookup, named objects, breakaway flags, elevation or taskkill.
use super::Result;
use tokio::process::Child;
use win32job::{ExtendedLimitInfo, Job};

pub(super) struct Fence {
    job: Job,
}
impl Fence {
    pub(super) fn create() -> Result<Self> {
        let mut info = ExtendedLimitInfo::new();
        info.limit_kill_on_job_close();
        let job =
            Job::create_with_limit_info(&info).map_err(|_| "cannot create Windows Job Object")?;
        let f = Self { job };
        if !f.empty()? {
            return Err("new Windows job not empty".into());
        }
        Ok(f)
    }
    /// The pinned probe is blocked on stdin before starting the runtime.
    /// Use the live owned Child's process handle, not a reopened PID.
    pub(super) fn attach(&self, child: &Child) -> Result<()> {
        let pid = child.id().ok_or("probe exited before job assignment")? as usize;
        let handle = child
            .raw_handle()
            .ok_or("probe process handle unavailable")?;
        if handle.is_null() {
            return Err("invalid process handle".into());
        }
        self.job
            .assign_process(handle as isize)
            .map_err(|_| "job assignment rejected")?;
        let members = self
            .job
            .query_process_id_list()
            .map_err(|_| "job membership unavailable")?;
        if !only_member(&members, pid) {
            return Err("job membership mismatch".into());
        }
        Ok(())
    }
    pub(super) fn empty(&self) -> Result<bool> {
        Ok(self
            .job
            .query_process_id_list()
            .map_err(|_| "job membership unavailable")?
            .is_empty())
    }
    // Dropping the sole handle requests termination of remaining members.
    // It does not prove that termination has completed.
}
fn only_member(members: &[usize], pid: usize) -> bool {
    pid != 0 && members == [pid]
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn membership_is_exact() {
        assert!(only_member(&[42], 42));
        assert!(!only_member(&[], 42));
        assert!(!only_member(&[41], 42));
        assert!(!only_member(&[42, 43], 42));
        assert!(!only_member(&[0], 0));
    }
    // Explicit Windows integration smoke test; not run by default.
    #[test]
    #[ignore = "requires native Windows Job Objects"]
    fn empty_anonymous_job() -> Result<()> {
        let f = Fence::create()?;
        assert!(f.empty()?);
        Ok(())
    }
}
