//! Linux-only owned process observation. No signal or wait/reap operation.
//! The caller supplies an independently trusted expected identity. Opening
//! a pidfd is not authorization, containment or proof of terminal absence.
use super::{self as identity, Error, ProcessState};
use crate::claude::manual::ProcessRef;
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    process::{Pid, PidfdFlags, pidfd_open},
};
use std::{os::fd::OwnedFd, path::Path};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Life {
    Alive,
    Exited,
}
pub struct Retained {
    fd: OwnedFd,
    expected: ProcessRef,
}
impl Retained {
    pub fn open(expected: &ProcessRef, exe: Option<&Path>) -> Result<Self, Error> {
        fn verify(expected: &ProcessRef, exe: Option<&Path>) -> Result<(), Error> {
            let sample = match exe {
                Some(path) => identity::sample_executable(expected.pid, path)?,
                None => identity::sample(expected.pid)?,
            };
            if &sample.process != expected || sample.state == ProcessState::ZombieOrDead {
                return Err(Error::Changed);
            }
            Ok(())
        }
        let raw = i32::try_from(expected.pid).map_err(|_| Error::Invalid)?;
        if raw <= 0 || expected.start_identity == 0 {
            return Err(Error::Invalid);
        }
        verify(expected, exe)?;
        let pid = Pid::from_raw(raw).ok_or(Error::Invalid)?;
        // pidfd_open returns a close-on-exec descriptor for the kernel
        // process. No numeric-PID fallback on unsupported kernels.
        let fd = pidfd_open(pid, PidfdFlags::empty()).map_err(|_| Error::Io)?;
        let result = Self {
            fd,
            expected: expected.clone(),
        };
        result.require_alive(exe)?;
        Ok(result)
    }
    pub fn process(&self) -> &ProcessRef {
        &self.expected
    }
    pub fn life(&self) -> Result<Life, Error> {
        let mut fds = [PollFd::new(&self.fd, PollFlags::IN)];
        let timeout = Timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        let count = poll(&mut fds, Some(&timeout)).map_err(|_| Error::Io)?;
        let flags = fds[0].revents();
        if flags.intersects(PollFlags::ERR | PollFlags::NVAL) {
            return Err(Error::Io);
        }
        if count == 0 && flags.is_empty() {
            return Ok(Life::Alive);
        }
        if count == 1 && flags.intersects(PollFlags::IN | PollFlags::HUP) {
            return Ok(Life::Exited);
        }
        Err(Error::Io)
    }
    /// Sample the executable/start identity between two observations of
    /// the same retained process. No success if that process has exited.
    pub fn require_alive(&self, exe: Option<&Path>) -> Result<(), Error> {
        if self.life()? != Life::Alive {
            return Err(Error::Changed);
        }
        let live = match exe {
            Some(path) => identity::sample_executable(self.expected.pid, path)?,
            None => identity::sample(self.expected.pid)?,
        };
        if live.process != self.expected
            || live.state == ProcessState::ZombieOrDead
            || self.life()? != Life::Alive
        {
            return Err(Error::Changed);
        }
        Ok(())
    }
}
