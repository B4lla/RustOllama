//! Linux-only PTY session cleanup, not a sandbox or proof about a tree.
//! No process identifiers are accepted from the caller or child output.
use super::{CLOSE_POLL, Error, Exit, Result, ScopeCleanup};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fd::{AsFd, OwnedFd},
    io::Errno,
    process::{
        Pid, PidfdFlags, Signal, WaitId, WaitIdOptions, getpid, pidfd_open, pidfd_send_signal,
        waitid,
    },
};
use std::{
    fs,
    io::{self, Read},
    path::Path,
    thread,
    time::Instant,
};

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
        if leader == getpid() || session_number(leader) != Ok(Some(leader.as_raw_pid())) {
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
        Ok(session_number(pid)? == Some(self.leader.as_raw_pid()))
    }
}

fn proc_disappeared(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::NotFound
        || error.raw_os_error() == Some(Errno::SRCH.raw_os_error())
}

fn session_number(pid: Pid) -> Result<Option<i32>> {
    let path = format!("/proc/{}/stat", pid.as_raw_pid());
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(e) if proc_disappeared(&e) => return Ok(None),
        Err(_) => return Err(Error::Io),
    };
    let mut bytes = Vec::new();
    match file.take(4097).read_to_end(&mut bytes) {
        Ok(n) if n <= 4096 => parse_session(&bytes).ok_or(Error::Io),
        Err(e) if proc_disappeared(&e) => Ok(None),
        _ => Err(Error::Io),
    }
}

/// Read field (6) from proc_pid_stat(5). The name can contain spaces,
/// arbitrary bytes and parentheses. No positive typed Pid is constructed
/// from the kernel's session field: SID zero has no userspace membership.
fn parse_session(stat: &[u8]) -> Option<Option<i32>> {
    let open = stat.iter().position(|b| *b == b'(')?;
    let close = stat.iter().rposition(|b| *b == b')')?;
    if close <= open || stat.get(close + 1) != Some(&b' ') {
        return None;
    }
    let field = stat
        .get(close + 2..)?
        .split(|b| b.is_ascii_whitespace())
        .filter(|f| !f.is_empty())
        .nth(3)?;
    let value = std::str::from_utf8(field).ok()?.parse::<i32>().ok()?;
    match value {
        0 => Some(None),
        1.. => Some(Some(value)),
        _ => None,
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

#[cfg(test)]
mod tests {
    use super::parse_session;

    #[test]
    fn sid_zero_is_no_membership_not_a_pid() {
        assert_eq!(parse_session(b"20 (kworker) I 2 0 0 0 -1 0"), Some(None));
    }

    #[test]
    fn session_field_follows_the_last_paren_of_a_byte_name() {
        assert_eq!(
            parse_session(b"207 (a) b\xff) S 31 200 198 0"),
            Some(Some(198))
        );
        assert_eq!(parse_session(b"207 (name) S 31 200"), None);
        assert_eq!(parse_session(b"207 (name) S 31 200 -2 0"), None);
    }
}
