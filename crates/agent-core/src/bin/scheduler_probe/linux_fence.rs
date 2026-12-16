//! Explicit cgroup v2 delegation lab. The pinned probe must wait for EOF on
//! stdin before launching its runtime. No root privileges, mount creation,
//! systemd calls, PID-file signals, automatic adoption or unsafe Rust.
//! Cooperative trusted host only: same-UID migration/escape and hostile
//! binary substitution are outside the guarantees of this adapter.
use super::{File, Path, PathBuf, Read, Result, digest};
use std::{fs, io::Write, os::unix::fs::MetadataExt, time::Duration};
use tokio::time::{Instant, sleep};

const MOUNT: &str = "/sys/fs/cgroup";
const MAX: u64 = 64 * 1024;
const REAP: Duration = Duration::from_secs(5);

fn read_small(p: &Path, max: u64) -> Result<String> {
    let mut s = String::new();
    File::open(p)?.take(max + 1).read_to_string(&mut s)?;
    if s.len() as u64 > max {
        return Err("cgroup observation exceeds bound".into());
    }
    Ok(s)
}
fn mount_is_v2(info: &str) -> bool {
    let mut count = 0;
    for line in info.lines() {
        let Some((pre, post)) = line.split_once(" - ") else {
            return false;
        };
        let fields: Vec<_> = pre.split_whitespace().collect();
        if fields.len() < 6 {
            return false;
        }
        if fields[4] == MOUNT {
            if fields[3] != "/" || post.split_whitespace().next() != Some("cgroup2") {
                return false;
            }
            count += 1;
        } else if fields[4].starts_with("/sys/fs/cgroup/") {
            // Do not operate through a nested mount under the hierarchy.
            return false;
        }
    }
    count == 1
}
fn populated(raw: &str) -> Result<bool> {
    let mut value = None;
    for line in raw.lines() {
        let mut f = line.split_whitespace();
        if f.next() == Some("populated") {
            if value.is_some() {
                return Err("duplicate populated field".into());
            }
            value = Some(match f.next() {
                Some("0") => false,
                Some("1") => true,
                _ => return Err("invalid populated field".into()),
            });
            if f.next().is_some() {
                return Err("invalid populated field".into());
            }
        }
    }
    value.ok_or_else(|| "missing populated field".into())
}
fn only_pid(raw: &str, pid: u32) -> bool {
    let mut lines = raw.split_whitespace();
    pid != 0
        && lines.next().and_then(|v| v.parse::<u32>().ok()) == Some(pid)
        && lines.next().is_none()
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Identity {
    dev: u64,
    ino: u64,
}
fn identity(path: &Path, dir: bool) -> Result<Identity> {
    let m = fs::symlink_metadata(path)?;
    if m.file_type().is_symlink() || if dir { !m.is_dir() } else { !m.is_file() } {
        return Err("unsafe cgroup entry".into());
    }
    Ok(Identity {
        dev: m.dev(),
        ino: m.ino(),
    })
}
fn checked_dir(p: &Path, dev: u64) -> Result<Identity> {
    if p.canonicalize()?.as_path() != p {
        return Err("noncanonical cgroup path".into());
    }
    let id = identity(p, true)?;
    if id.dev != dev {
        return Err("cgroup device changed".into());
    }
    Ok(id)
}
pub(super) struct Parent {
    path: PathBuf,
    id: Identity,
}
impl Parent {
    /// Operator provisions dedicated delegated parent beforehand. No chmod,
    /// controller changes or automatic enabling of delegation.
    pub(super) fn prepare(path: &Path) -> Result<Self> {
        if !path.is_absolute()
            || !path.starts_with(MOUNT)
            || path == Path::new(MOUNT)
            || path.file_name().and_then(|s| s.to_str()) != Some("rustollama-scheduler")
        {
            return Err("dedicated rustollama-scheduler cgroup required".into());
        }
        let info = read_small(Path::new("/proc/self/mountinfo"), 1024 * 1024)?;
        if !mount_is_v2(&info) {
            return Err("unsupported cgroup v2 mount".into());
        }
        let mount = identity(Path::new(MOUNT), true)?;
        let mut cur = path;
        while cur != Path::new(MOUNT) {
            checked_dir(cur, mount.dev)?;
            cur = cur.parent().ok_or("cgroup parent escaped")?;
        }
        let id = checked_dir(path, mount.dev)?;
        if read_small(&path.join("cgroup.type"), 128)?.trim() != "domain" {
            return Err("domain cgroup required".into());
        }
        Ok(Self {
            path: path.to_path_buf(),
            id,
        })
    }
    pub(super) fn create(&self, attempt: &str) -> Result<Fence> {
        digest(attempt)?;
        if checked_dir(&self.path, self.id.dev)? != self.id {
            return Err("delegation changed".into());
        }
        // Exact per-attempt name, never reopen/reuse an old group.
        let path = self.path.join(format!("attempt-{attempt}"));
        fs::create_dir(&path)?;
        let id = checked_dir(&path, self.id.dev)?;
        let f = Fence {
            path,
            id,
            parent: self.id,
        };
        // If any check fails after create, keep the directory for review.
        // Never clean up an unidentified group or kill a parent.
        if f.populated()?
            || !f.read("cgroup.procs", MAX)?.trim().is_empty()
            || f.read("cgroup.type", 128)?.trim() != "domain"
        {
            return Err("new group not empty/domain".into());
        }
        f.file("cgroup.kill")?; // kernel must expose subtree kill
        Ok(f)
    }
}
pub(super) struct Fence {
    path: PathBuf,
    id: Identity,
    parent: Identity,
}
impl Fence {
    pub(super) fn path(&self) -> &Path {
        &self.path
    }
    pub(super) fn evidence(&self) -> Result<super::fence_evidence::Backend> {
        self.check()?;
        Ok(super::fence_evidence::Backend::Linux {
            path: self.path.clone(),
            dev: self.id.dev,
            ino: self.id.ino,
            parent_dev: self.parent.dev,
            parent_ino: self.parent.ino,
            boot_id: boot_id()?,
        })
    }
    fn check(&self) -> Result<()> {
        let parent = self.path.parent().ok_or("missing cgroup parent")?;
        if checked_dir(parent, self.parent.dev)? != self.parent
            || checked_dir(&self.path, self.id.dev)? != self.id
        {
            return Err("cgroup identity changed".into());
        }
        Ok(())
    }
    fn file(&self, name: &str) -> Result<PathBuf> {
        self.check()?;
        let p = self.path.join(name);
        if identity(&p, false)?.dev != self.id.dev {
            return Err("cgroup control file device changed".into());
        }
        Ok(p)
    }
    fn read(&self, name: &str, max: u64) -> Result<String> {
        read_small(&self.file(name)?, max)
    }
    fn write(&self, name: &str, data: &[u8]) -> Result<()> {
        let p = self.file(name)?;
        let id = identity(&p, false)?;
        let mut f = fs::OpenOptions::new().write(true).open(&p)?;
        let m = f.metadata()?;
        if (m.dev(), m.ino()) != (id.dev, id.ino) {
            return Err("control file replaced".into());
        }
        self.check()?;
        f.write_all(data)?;
        Ok(())
    }
    fn populated(&self) -> Result<bool> {
        populated(&self.read("cgroup.events", 4096)?)
    }
    /// PID is obtained from the live direct Child handle, never from config,
    /// disk, another user or process enumeration. Caller holds stdin open.
    pub(super) fn attach(&self, pid: u32) -> Result<()> {
        if pid == 0 || self.populated()? || !self.read("cgroup.procs", MAX)?.trim().is_empty() {
            return Err("group not empty".into());
        }
        self.write("cgroup.procs", format!("{pid}\n").as_bytes())?;
        if !only_pid(&self.read("cgroup.procs", MAX)?, pid) || !self.populated()? {
            return Err("probe membership not established".into());
        }
        Ok(())
    }
    pub(super) fn kill(&self) -> Result<()> {
        self.write("cgroup.kill", b"1\n")
    }
    pub(super) async fn wait_empty(&self) -> Result<()> {
        let deadline = Instant::now() + REAP;
        loop {
            if !self.populated()? && self.read("cgroup.procs", MAX)?.trim().is_empty() {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err("cgroup still populated; review required".into());
            }
            sleep(Duration::from_millis(50)).await;
        }
    }
    pub(super) fn empty(&self) -> Result<bool> {
        Ok(!self.populated()? && self.read("cgroup.procs", MAX)?.trim().is_empty())
    }
    /// Do not remove a populated group or recursively delete children.
    /// A failed cleanup stays visible and blocks reuse of this attempt ID.
    pub(super) fn remove_empty(&self) -> Result<()> {
        if !self.empty()? {
            return Err("cgroup not empty".into());
        }
        self.check()?;
        fs::remove_dir(&self.path)?;
        Ok(())
    }
}
fn boot_id() -> Result<String> {
    let raw = read_small(Path::new("/proc/sys/kernel/random/boot_id"), 128)?;
    let id = raw.trim();
    if id.len() != 36 || !id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
        return Err("invalid boot identity".into());
    }
    Ok(id.into())
}
/// Read-only after restart. No killing or adopting a recorded path.
/// None is absence of reliable observation, never release evidence.
pub(super) fn observe_record(
    record: &super::fence_evidence::Backend,
    attempt: &str,
) -> Result<Option<bool>> {
    use super::fence_evidence::Backend;
    let Backend::Linux {
        path,
        dev,
        ino,
        parent_dev,
        parent_ino,
        boot_id: recorded,
    } = record
    else {
        return Err("wrong fence backend".into());
    };
    digest(attempt)?;
    if path.file_name().and_then(|s| s.to_str()) != Some(format!("attempt-{attempt}").as_str()) {
        return Err("fence path mismatch".into());
    }
    if boot_id()? != *recorded {
        return Ok(None);
    }
    let parent = Parent::prepare(path.parent().ok_or("invalid fence parent")?)?;
    if parent.id
        != (Identity {
            dev: *parent_dev,
            ino: *parent_ino,
        })
    {
        return Err("fence parent identity changed".into());
    }
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
        Ok(_) => {}
    }
    let id = checked_dir(path, *dev)?;
    if id
        != (Identity {
            dev: *dev,
            ino: *ino,
        })
    {
        return Err("fence identity changed".into());
    }
    let f = Fence {
        path: path.clone(),
        id,
        parent: parent.id,
    };
    Ok(Some(!f.empty()?))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_mount_and_membership() {
        let good = "1 0 0:27 / /sys/fs/cgroup rw - cgroup2 cgroup rw\n";
        assert!(mount_is_v2(good));
        assert!(!mount_is_v2(&good.replace("cgroup2", "cgroup")));
        assert!(!mount_is_v2(&format!(
            "{good}2 1 0:30 / /sys/fs/cgroup/child rw - tmpfs tmpfs rw\n"
        )));
        assert!(only_pid("17\n", 17));
        for raw in ["", "17\n19\n", "19\n", "17 17", "abc"] {
            assert!(!only_pid(raw, 17));
        }
        assert!(!only_pid("0", 0));
    }
    #[test]
    fn populated_requires_unambiguous_kernel_observation() {
        assert_eq!(populated("populated 0\nfrozen 0\n").ok(), Some(false));
        assert_eq!(populated("populated 1\n").ok(), Some(true));
        for raw in [
            "",
            "frozen 0",
            "populated 2",
            "populated 0 extra",
            "populated 0\npopulated 1",
        ] {
            assert!(populated(raw).is_err());
        }
    }
}
