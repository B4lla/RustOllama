//! Windows process-tree custody lab. No default provider start path.
//! Job lifetime is not account isolation or a security sandbox.
//! The private Job is created before the child, then a suspended child is
//! assigned before resume. Crash between creation and assignment remains a
//! known orphan window; product requires an atomic JOB_LIST launch or a
//! verified external custodian. No handles/PIDs are accepted from IPC.
use super::ProcessRef;
#[cfg(test)]
use win32job::ExtendedLimitInfo;
use win32job::Job;
#[cfg(test)]
use winsafe as w;
use winsafe::{co, guard::CloseHandlePiGuard, prelude::*};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Create,
    Identity,
    Assign,
    Membership,
    Resume,
    Query,
    Stop,
    State,
    Limit,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Suspended,
    Assigned,
    Running,
    StopRequested,
    Uncertain,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direct {
    Alive,
    Exited,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Snapshot {
    pub phase: Phase,
    pub direct: Direct,
    /// None after job close: loss of observation, not an empty tree.
    pub member_count: Option<usize>,
}
/// Anonymous, non-exported native job, with kill-on-close and no breakaway.
/// No PID-based process attachment API, no assign_current_process.
pub struct JobCustody {
    job: Option<Job>,
    child: CloseHandlePiGuard,
    process: Option<ProcessRef>,
    phase: Phase,
    assigned: bool,
}
impl JobCustody {
    /// A private primitive, currently exercised only by fixture tests.
    /// No public arbitrary command, provider executable, shell, or argv path.
    #[cfg(test)]
    fn create_fixture(
        exe: &str,
        command_line: &str,
        cwd: &str,
        env: Vec<(&str, &str)>,
    ) -> Result<Self, Error> {
        let mut info = ExtendedLimitInfo::new();
        info.limit_kill_on_job_close();
        let job = Job::create_with_limit_info(&info).map_err(|_| Error::Create)?;
        let mut startup = w::STARTUPINFO::default();
        let child = w::CreateProcess(
            Some(exe),
            Some(command_line),
            None,
            None,
            false,
            co::CREATE::SUSPENDED | co::CREATE::NO_WINDOW,
            Some(env),
            Some(cwd),
            &mut startup,
        )
        .map_err(|_| Error::Create)?;
        Ok(Self {
            job: Some(job),
            child,
            process: None,
            phase: Phase::Suspended,
            assigned: false,
        })
    }
    pub fn phase(&self) -> Phase {
        self.phase
    }
    pub fn process(&self) -> Option<&ProcessRef> {
        self.process.as_ref()
    }
    fn read_identity(&self) -> Result<ProcessRef, Error> {
        let pid = self
            .child
            .hProcess
            .GetProcessId()
            .map_err(|_| Error::Identity)?;
        let (creation, _, _, _) = self
            .child
            .hProcess
            .GetProcessTimes()
            .map_err(|_| Error::Identity)?;
        let start_identity = u64::from(creation);
        if pid == 0 || pid != self.child.dwProcessId || start_identity == 0 {
            return Err(Error::Identity);
        }
        Ok(ProcessRef {
            pid,
            start_identity,
        })
    }
    fn direct(&self) -> Result<Direct, Error> {
        match self
            .child
            .hProcess
            .WaitForSingleObject(Some(0))
            .map_err(|_| Error::Query)?
        {
            co::WAIT::OBJECT_0 => Ok(Direct::Exited),
            co::WAIT::TIMEOUT => Ok(Direct::Alive),
            _ => Err(Error::Query),
        }
    }
    fn members(&self) -> Result<Vec<usize>, Error> {
        let job = self.job.as_ref().ok_or(Error::State)?;
        let ids = job.query_process_id_list().map_err(|_| Error::Query)?;
        if ids.len() > 4096 {
            return Err(Error::Limit);
        }
        Ok(ids)
    }
    /// Assign our own suspended child through its retained process handle.
    /// A failure never permits resume. No automatic retry of assignment.
    pub fn assign(&mut self) -> Result<ProcessRef, Error> {
        if self.phase != Phase::Suspended {
            return Err(Error::State);
        }
        self.phase = Phase::Uncertain;
        let process = self.read_identity()?;
        if self.direct()? != Direct::Alive {
            return Err(Error::Identity);
        }
        let job = self.job.as_ref().ok_or(Error::State)?;
        // Pointer value is borrowed only during the call; RAII guard retains
        // both process and primary thread handles. No raw handle is exported.
        job.assign_process(self.child.hProcess.ptr() as isize)
            .map_err(|_| Error::Assign)?;
        self.assigned = true;
        self.process = Some(process.clone());
        let members = self.members()?;
        if members.as_slice() != [process.pid as usize] || self.read_identity()? != process {
            return Err(Error::Membership);
        }
        self.phase = Phase::Assigned;
        Ok(process)
    }
    /// Internal resume primitive. Product caller must first persist process
    /// identity, revalidate consent, and prove native terminal/account gates.
    /// No production constructor or resume API is exposed in this lab.
    #[cfg(test)]
    fn resume_fixture(&mut self) -> Result<(), Error> {
        if self.phase != Phase::Assigned {
            return Err(Error::State);
        }
        self.phase = Phase::Uncertain;
        let process = self.process.as_ref().ok_or(Error::Identity)?;
        if self.read_identity()? != *process
            || self.direct()? != Direct::Alive
            || self.members()?.as_slice() != [process.pid as usize]
        {
            return Err(Error::Membership);
        }
        // Exactly one initial suspend count is expected. Any unexpected
        // result is ambiguous; never try ResumeThread a second time.
        let previous = self
            .child
            .hThread
            .ResumeThread()
            .map_err(|_| Error::Resume)?;
        if previous != 1 {
            return Err(Error::Resume);
        }
        self.phase = Phase::Running;
        Ok(())
    }
    pub fn snapshot(&self) -> Result<Snapshot, Error> {
        if let Some(expected) = &self.process {
            if &self.read_identity()? != expected {
                return Err(Error::Identity);
            }
        }
        Ok(Snapshot {
            phase: self.phase,
            direct: self.direct()?,
            member_count: if self.job.is_some() {
                Some(self.members()?.len())
            } else {
                None
            },
        })
    }
    /// One-way cancellation. Closing last Job handle requests termination of
    /// associated members; this dependency cannot query the Job afterwards.
    /// Never claim tree release from successful close or direct child exit.
    pub fn stop(&mut self) -> Result<(), Error> {
        if self.phase == Phase::StopRequested {
            return Ok(());
        }
        self.phase = Phase::StopRequested;
        if self.assigned {
            drop(self.job.take());
            Ok(())
        } else {
            // Child never resumed, but assignment could have failed. Use
            // only the original owned handle, not a reopened PID.
            drop(self.job.take());
            match self.direct() {
                Ok(Direct::Exited) => Ok(()),
                Ok(Direct::Alive) => self
                    .child
                    .hProcess
                    .TerminateProcess(1)
                    .map_err(|_| Error::Stop),
                Err(e) => Err(e),
            }
        }
    }
}
impl Drop for JobCustody {
    fn drop(&mut self) {
        // Best effort only, no release evidence. No retry through a bare PID.
        // On unassigned child, closing the process handle alone won't kill it.
        if !self.assigned && self.phase != Phase::StopRequested {
            let _ = self.child.hProcess.TerminateProcess(1);
        }
        drop(self.job.take());
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use std::{
        path::Path,
        time::{Duration, Instant},
    };
    fn child() -> JobCustody {
        let exe = std::env::current_exe().unwrap();
        let exe = exe.to_str().unwrap();
        let cwd = Path::new(exe).parent().unwrap().to_str().unwrap();
        let cmd = format!(
            "\"{exe}\" --exact claude::manual::windows_job::tests::fixture_child --ignored"
        );
        // Test harness only. No credentials, provider CLI or parent env copy.
        JobCustody::create_fixture(exe, &cmd, cwd, vec![("RUST_AI_FIXTURE", "1")]).unwrap()
    }
    fn wait_child(c: &JobCustody) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if c.snapshot().unwrap().direct == Direct::Exited {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("fixture child not observed exited");
    }
    #[test]
    #[ignore = "only spawned by native custody fixture"]
    fn fixture_child() {}
    #[test]
    fn native_job_assigns_before_resume_and_observes_exit() {
        let mut c = child();
        assert_eq!(c.resume_fixture(), Err(Error::State));
        assert_eq!(c.snapshot().unwrap().member_count, Some(0));
        let p = c.assign().unwrap();
        assert_eq!(c.process(), Some(&p));
        assert_eq!(c.snapshot().unwrap().member_count, Some(1));
        assert_eq!(c.assign(), Err(Error::State));
        c.resume_fixture().unwrap();
        assert_eq!(c.resume_fixture(), Err(Error::State));
        wait_child(&c);
        // Query is a sample, not release proof; eventual job count may lag.
    }
    #[test]
    fn stop_suspended_unassigned_child_never_resumes() {
        let mut c = child();
        c.stop().unwrap();
        wait_child(&c);
        assert_eq!(c.resume_fixture(), Err(Error::State));
        assert_eq!(c.snapshot().unwrap().member_count, None);
    }
    #[test]
    fn kill_on_close_requests_stop_of_assigned_child() {
        let mut c = child();
        c.assign().unwrap();
        c.stop().unwrap();
        wait_child(&c);
        assert_eq!(c.resume_fixture(), Err(Error::State));
        assert_eq!(c.snapshot().unwrap().member_count, None);
        c.stop().unwrap();
    }
}
