//! Linux-only PTY session cleanup, not a sandbox or proof about a tree.
//! No process identifiers are accepted from the caller or child output.
use super::{CLOSE_POLL, Error, Exit, Result, ScopeCleanup};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fd::{AsFd, OwnedFd},
    io::Errno,
    process::{
        Pid, PidfdFlags, Signal, WaitId, WaitIdOptions, getpid, getsid, pidfd_open,
        pidfd_send_signal, waitid,
    },
};
use std::{fs, path::Path, thread, time::Instant};

const OBSERVE_EXIT: WaitIdOptions = WaitIdOptions::EXITED
    .union(WaitIdOptions::NOHANG)
    .union(WaitIdOptions::NOWAIT);
const MAX_ENTRIES: usize = 32_768;

pub(super) fn preflight() -> Result<()> {
    // Refuse to use /proc if its PID view does not match the caller.
    if fs::read_link("/proc/self")
        .ok()
        .and_then(|path| parse_pid(&path))
        != Some(getpid())
    {
        return Err(Error::ScopeUnavailable);
    }
    fs::read_dir("/proc").map_err(|_| Error::ScopeUnavailable)?;
    let own = pidfd_open(getpid(), PidfdFlags::empty()).map_err(|_| Error::ScopeUnavailable)?;
    // P_PIDFD is supported but an available pidfd of ourselves is not waitable.
    if !matches!(
        waitid(WaitId::PidFd(own.as_fd()), OBSERVE_EXIT),
        Err(Errno::CHILD)
    ) {
        return Err(Error::ScopeUnavailable);
    }
    Ok(())
}

pub(super) struct Anchor {
    leader: Pid,
    fd: OwnedFd,
}

impl Anchor {
    pub(super) fn bind(child: Option<u32>) -> Result<Self> {
        let leader = child
            .and_then(|pid| i32::try_from(pid).ok())
            .and_then(Pid::from_raw)
            .ok_or(Error::ScopeUnavailable)?;
        if leader == getpid() || getsid(Some(leader)) != Ok(leader) {
            return Err(Error::ScopeUnavailable);
        }
        let fd = pidfd_open(leader, PidfdFlags::empty()).map_err(|_| Error::ScopeUnavailable)?;
        let anchor = Self { leader, fd };
        let _ = anchor.observe_exit()?;
        Ok(anchor)
    }

    /// Keep a terminated leader waitable until cleanup is finished.
    /// No numerical process identifier can replace the live/zombie leader
    /// while this owned child has not been reaped.
    pub(super) fn observe_exit(&self) -> Result<Option<Exit>> {
        let status = waitid(WaitId::PidFd(self.fd.as_fd()), OBSERVE_EXIT).map_err(|_| Error::Io)?;
        status
            .map(|s| {
                if let Some(code) = s.exit_status().and_then(|code| u32::try_from(code).ok()) {
                    return Ok(Exit {
                        code,
                        signalled: false,
                        success: code == 0,
                    });
                }
                if s.killed() || s.dumped() {
                    // Match portable-pty's synthetic exit code for a signal.
                    return Ok(Exit {
                        code: 1,
                        signalled: true,
                        success: false,
                    });
                }
                Err(Error::Io)
            })
            .transpose()
    }

    pub(super) fn stop(&self) -> Result<()> {
        match pidfd_send_signal(&self.fd, Signal::KILL) {
            Ok(()) | Err(Errno::SRCH) => Ok(()),
            Err(_) => Err(Error::Io),
        }
    }

    pub(super) fn cleanup(&self, deadline: Instant) -> ScopeCleanup {
        let mut empty_samples = 0;
        loop {
            // Refuse to enumerate if the anchor was unexpectedly reaped.
            if Instant::now() >= deadline || !matches!(self.observe_exit(), Ok(Some(_))) {
                return ScopeCleanup::LinuxSessionUnconfirmed;
            }
            match self.sweep(deadline) {
                Ok(false) => empty_samples += 1,
                Ok(true) => empty_samples = 0,
                Err(_) => return ScopeCleanup::LinuxSessionUnconfirmed,
            }
            // Recheck the anchor after the last sample, before making a claim.
            if empty_samples == 2 {
                return if matches!(self.observe_exit(), Ok(Some(_))) {
                    ScopeCleanup::LinuxSessionObservedEmpty
                } else {
                    ScopeCleanup::LinuxSessionUnconfirmed
                };
            }
            thread::sleep(CLOSE_POLL.min(deadline.saturating_duration_since(Instant::now())));
        }
    }

    fn sweep(&self, deadline: Instant) -> Result<bool> {
        let mut live_seen = false;
        for (i, entry) in fs::read_dir("/proc").map_err(|_| Error::Io)?.enumerate() {
            if i >= MAX_ENTRIES || Instant::now() >= deadline {
                return Err(Error::Busy);
            }
            let entry = entry.map_err(|_| Error::Io)?;
            let name = entry.file_name();
            let Some(pid) = parse_pid(Path::new(&name)) else {
                continue;
            };
            if pid == self.leader || pid == getpid() || !self.belongs(pid)? {
                continue;
            }
            let fd = match pidfd_open(pid, PidfdFlags::empty()) {
                Ok(fd) => fd,
                Err(Errno::SRCH) => continue,
                Err(_) => return Err(Error::Io),
            };
            // Revalidate after opening the stable handle. If the original
            // process already exited and its number now names another one,
            // the fd never gains authority over the replacement.
            if dead(&fd)? || !self.belongs(pid)? {
                continue;
            }
            // Confirm the original child is still waitable *after* reading
            // candidate membership. Otherwise an external SIGCHLD reaper
            // could have freed the numeric SID during the inventory.
            if !matches!(self.observe_exit(), Ok(Some(_))) {
                return Err(Error::Io);
            }
            match pidfd_send_signal(&fd, Signal::KILL) {
                Ok(()) => live_seen = true,
                Err(Errno::SRCH) => (),
                Err(_) => return Err(Error::Io),
            }
        }
        Ok(live_seen)
    }

    fn belongs(&self, pid: Pid) -> Result<bool> {
        match getsid(Some(pid)) {
            Ok(session) => Ok(session == self.leader),
            Err(Errno::SRCH) => Ok(false),
            Err(_) => Err(Error::Io),
        }
    }
}

fn parse_pid(path: &Path) -> Option<Pid> {
    let n: i32 = path.to_str()?.parse().ok()?;
    if n <= 0 {
        return None;
    }
    Pid::from_raw(n)
}

fn dead(fd: &OwnedFd) -> Result<bool> {
    let mut fds = [PollFd::new(fd, PollFlags::IN)];
    let zero = Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    poll(&mut fds, Some(&zero)).map_err(|_| Error::Io)?;
    let flags = fds[0].revents();
    if flags.intersects(PollFlags::ERR | PollFlags::NVAL) {
        return Err(Error::Io);
    }
    Ok(flags.intersects(PollFlags::IN | PollFlags::HUP))
}
