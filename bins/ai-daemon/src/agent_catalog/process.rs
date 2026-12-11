//! Attest a direct Linux child. Observations never send a signal, supply
//! execution authority, or say what happened to the result.
use rustix::{
    io::Errno,
    process::{Pid, test_kill_process},
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, Read},
    os::unix::fs::MetadataExt,
    process,
};

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Kernel {
    boot: String,
    namespace_device: u64,
    namespace_inode: u64,
    namespace_init_start: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Identity {
    pid: i32,
    start: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ProcessPair {
    kernel: Kernel,
    supervisor: Identity,
    worker: Identity,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Observation {
    SupervisorPresent,
    WorkerPresent,
    ExitedWithoutResult,
    OperatorAttestedExit,
    Unverified,
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "unverified Linux process identity",
    )
}

fn read(path: &str) -> io::Result<String> {
    let mut value = String::new();
    File::open(path)?.take(65_537).read_to_string(&mut value)?;
    if value.len() > 65_536 {
        return Err(invalid());
    }
    Ok(value)
}

fn boot_valid(boot: &str) -> bool {
    boot.len() == 36
        && boot.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

impl Kernel {
    fn current() -> io::Result<Self> {
        let status = read("/proc/self/status")?;
        let ns = status.lines().find_map(|line| line.strip_prefix("NSpid:"));
        let pid = process::id().to_string();
        // Reject ancestor-mounted procfs: proc IDs and syscall IDs must
        // refer to the same PID namespace.
        if ns.is_none_or(|value| value.split_ascii_whitespace().ne([pid.as_str()])) {
            return Err(invalid());
        }
        let namespace = fs::metadata("/proc/self/ns/pid")?;
        let boot = read("/proc/sys/kernel/random/boot_id")?.trim().to_owned();
        if !boot_valid(&boot) || namespace.ino() == 0 {
            return Err(invalid());
        }
        Ok(Self {
            boot,
            namespace_device: namespace.dev(),
            namespace_inode: namespace.ino(),
            namespace_init_start: stat(1)?.start,
        })
    }
}

struct Stat {
    start: u64,
    parent: i32,
    exited: bool,
}

fn fields(stat: &str, pid: i32) -> Option<Stat> {
    // Comms can contain spaces, newlines and parentheses. The last closing
    // parenthesis precedes the state and fixed numeric columns.
    let (leader, _) = stat.split_once(" (")?;
    if leader.parse::<i32>().ok()? != pid {
        return None;
    }
    let (_, tail) = stat.rsplit_once(") ")?;
    let mut cols = tail.split_ascii_whitespace();
    let state = cols.next()?;
    let parent = cols.next()?.parse().ok()?;
    let start = cols.nth(17)?.parse().ok()?;
    Some(Stat {
        start,
        parent,
        exited: matches!(state, "Z" | "X" | "x"),
    })
}

fn stat(pid: i32) -> io::Result<Stat> {
    fields(&read(&format!("/proc/{pid}/stat"))?, pid).ok_or_else(invalid)
}

#[derive(PartialEq, Eq)]
enum Presence {
    Present,
    Gone,
    Unknown,
}

impl Identity {
    fn presence(self) -> Presence {
        let Some(pid) = (self.pid > 0).then(|| Pid::from_raw(self.pid)).flatten() else {
            return Presence::Unknown;
        };
        // ESRCH proves absence, unlike ENOENT from procfs (which can hide
        // entries). No nonzero signal is sent.
        match test_kill_process(pid) {
            Err(Errno::SRCH) => Presence::Gone,
            Err(_) => Presence::Unknown,
            Ok(()) => match stat(self.pid) {
                Ok(s) if s.start == self.start && s.exited => Presence::Gone,
                Ok(s) if s.start == self.start => Presence::Present,
                _ => Presence::Unknown,
            },
        }
    }
}

impl ProcessPair {
    pub(super) fn capture(worker: u32) -> io::Result<Self> {
        let kernel = Kernel::current()?;
        let supervisor = i32::try_from(process::id()).map_err(|_| invalid())?;
        let worker = i32::try_from(worker).map_err(|_| invalid())?;
        if worker <= 0 || worker == supervisor {
            return Err(invalid());
        }
        let supervisor_stat = stat(supervisor)?;
        let worker_stat = stat(worker)?;
        if supervisor_stat.exited || worker_stat.exited || worker_stat.parent != supervisor {
            return Err(invalid());
        }
        Ok(Self {
            kernel,
            supervisor: Identity {
                pid: supervisor,
                start: supervisor_stat.start,
            },
            worker: Identity {
                pid: worker,
                start: worker_stat.start,
            },
        })
    }

    pub(super) fn valid(&self) -> bool {
        boot_valid(&self.kernel.boot)
            && self.kernel.namespace_inode != 0
            && self.supervisor.pid > 0
            && self.worker.pid > 0
            && self.supervisor.pid != self.worker.pid
            && self.supervisor.start <= self.worker.start
    }

    /// A different boot is evidence of a different kernel context, not
    /// proof of a restart on the host that originally ran this process.
    pub(super) fn different_boot(&self) -> Option<String> {
        let current = Kernel::current().ok()?;
        (self.kernel.boot != current.boot).then_some(current.boot)
    }

    pub(super) fn valid_replacement_boot(&self, boot: &str) -> bool {
        boot_valid(boot) && boot != self.kernel.boot
    }

    pub(super) fn observe(&self) -> Observation {
        if !self.valid() || Kernel::current().ok().as_ref() != Some(&self.kernel) {
            return Observation::Unverified;
        }
        // A live supervisor can still record/review its output. Do not
        // interfere just because its child already exited.
        match self.supervisor.presence() {
            Presence::Present => Observation::SupervisorPresent,
            Presence::Unknown => Observation::Unverified,
            Presence::Gone => match self.worker.presence() {
                Presence::Present => Observation::WorkerPresent,
                Presence::Unknown => Observation::Unverified,
                Presence::Gone => Observation::ExitedWithoutResult,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stat_parses_unusual_comms_without_shifting_fields() {
        let fake = "23 (a b)\n) (name) Z 17 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 9281 20";
        let parsed = fields(fake, 23).map(|s| (s.parent, s.start, s.exited));
        assert_eq!(parsed, Some((17, 9281, true)));
        assert!(fields(fake, 24).is_none());
        assert!(fields("23 (bad) S 1", 23).is_none());
    }
}
