//! Exclusive, newly created cgroup-v2 lifecycle primitive. This is not a
//! sandbox, permission broker, or atomic spawn capability. The caller must
//! own a trusted exclusively delegated parent (no external migration or
//! provider write access). No adoption of an existing group or bare-PID kill.
use super::{
    ProcessRef, Review,
    journal::{self, CustodyJournal, GroupIdentity, GroupPlan, Lifecycle},
    os_identity::{self, ProcessState},
};
use rustix::fs::{self, AtFlags, Mode, OFlags};
use std::{
    fs::File,
    io::{Read, Write},
    os::{
        fd::{AsFd, BorrowedFd},
        unix::fs::MetadataExt,
    },
    path::{Component, Path},
};

const MAX_EVENTS: u64 = 4096;
const MAX_MEMBERS: u64 = 64 * 1024;
const CGROUP2_MAGIC: i64 = 0x63677270;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Path,
    Io,
    Identity,
    Busy,
    Correlation,
    Unknown,
    Limit,
    Journal(journal::Error),
}
impl From<journal::Error> for Error {
    fn from(e: journal::Error) -> Self {
        Self::Journal(e)
    }
}
pub type Identity = GroupIdentity;
fn boot_id() -> Result<String, Error> {
    let mut value = String::new();
    File::open("/proc/sys/kernel/random/boot_id")
        .map_err(|_| Error::Io)?
        .take(64)
        .read_to_string(&mut value)
        .map_err(|_| Error::Io)?;
    let boot = value.trim_end_matches('\n');
    if boot.len() != 36
        || !boot.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
            }
        })
    {
        return Err(Error::Identity);
    }
    Ok(boot.into())
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Population {
    Empty,
    Populated,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    NotRequested,
    Acknowledged,
    Uncertain,
}
fn fs_check(file: &File) -> Result<(), Error> {
    if fs::fstatfs(file).map_err(|_| Error::Io)?.f_type as i64 != CGROUP2_MAGIC {
        return Err(Error::Path);
    }
    Ok(())
}
fn identity(file: &File) -> Result<Identity, Error> {
    fs_check(file)?;
    let m = file.metadata().map_err(|_| Error::Io)?;
    if !m.is_dir() {
        return Err(Error::Path);
    }
    Ok(Identity {
        device: m.dev(),
        inode: m.ino(),
    })
}
fn flags() -> OFlags {
    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
}
fn child_dir(parent: &File, name: &str) -> Result<File, Error> {
    let file = File::from(fs::openat(parent, name, flags(), Mode::empty()).map_err(|_| Error::Io)?);
    fs_check(&file)?;
    Ok(file)
}
fn parent_dir(path: &Path) -> Result<File, Error> {
    let root = Path::new("/sys/fs/cgroup");
    let relative = path.strip_prefix(root).map_err(|_| Error::Path)?;
    if relative.as_os_str().is_empty() || path.as_os_str().len() > 4096 {
        return Err(Error::Path);
    }
    let mut dir = File::from(fs::open(root, flags(), Mode::empty()).map_err(|_| Error::Io)?);
    let device = identity(&dir)?.device;
    for part in relative.components() {
        let Component::Normal(name) = part else {
            return Err(Error::Path);
        };
        dir = child_dir(&dir, name.to_str().ok_or(Error::Path)?)?;
        if identity(&dir)?.device != device {
            return Err(Error::Path);
        }
    }
    if std::fs::canonicalize(path).map_err(|_| Error::Path)? != path {
        return Err(Error::Path);
    }
    Ok(dir)
}
fn open_control(group: &File, name: &str, access: OFlags) -> Result<File, Error> {
    let file = File::from(
        fs::openat(
            group,
            name,
            access | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| Error::Io)?,
    );
    fs_check(&file)?;
    let m = file.metadata().map_err(|_| Error::Io)?;
    if !m.is_file() || m.dev() != identity(group)?.device {
        return Err(Error::Path);
    }
    Ok(file)
}
fn read_control(group: &File, name: &str, limit: u64) -> Result<String, Error> {
    let mut text = String::new();
    open_control(group, name, OFlags::RDONLY)?
        .take(limit + 1)
        .read_to_string(&mut text)
        .map_err(|_| Error::Io)?;
    if text.len() as u64 > limit {
        return Err(Error::Limit);
    }
    Ok(text)
}
fn population(group: &File) -> Result<Population, Error> {
    let text = read_control(group, "cgroup.events", MAX_EVENTS)?;
    let mut result = None;
    for line in text.lines() {
        let mut words = line.split_ascii_whitespace();
        let name = words.next().ok_or(Error::Unknown)?;
        let value = words.next().ok_or(Error::Unknown)?;
        if words.next().is_some() || value.parse::<u64>().is_err() {
            return Err(Error::Unknown);
        }
        if name == "populated" {
            if result.is_some() {
                return Err(Error::Unknown);
            }
            result = Some(match value {
                "0" => Population::Empty,
                "1" => Population::Populated,
                _ => return Err(Error::Unknown),
            });
        }
    }
    result.ok_or(Error::Unknown)
}
fn direct_member(group: &File, pid: u32) -> Result<bool, Error> {
    let raw = read_control(group, "cgroup.procs", MAX_MEMBERS)?;
    let mut seen = false;
    for line in raw.lines() {
        let value = line.parse::<u32>().map_err(|_| Error::Unknown)?;
        if value == 0 {
            return Err(Error::Unknown);
        }
        if value == pid {
            seen = true;
        }
    }
    Ok(seen)
}
/// Pin the actual delegated parent descriptor before confirmation. This is
/// a negative filesystem/identity gate, NOT proof of exclusive delegation,
/// permissions or an atomic launcher. No group or process is created here.
pub(super) struct ParentPin {
    path: std::path::PathBuf,
    file: File,
    id: Identity,
    boot: String,
}
impl ParentPin {
    pub(super) fn open(path: &Path) -> Result<Self, Error> {
        let file = parent_dir(path)?;
        let id = identity(&file)?;
        let boot = boot_id()?;
        let pin = Self {
            path: path.to_owned(),
            file,
            id,
            boot,
        };
        pin.revalidate()?;
        Ok(pin)
    }
    pub(super) fn revalidate(&self) -> Result<(), Error> {
        if boot_id()? != self.boot
            || identity(&self.file)? != self.id
            || identity(&parent_dir(&self.path)?)? != self.id
        {
            return Err(Error::Identity);
        }
        // Threaded or invalid parents cannot host the required domain child.
        if read_control(&self.file, "cgroup.type", MAX_EVENTS)?.trim() != "domain" {
            return Err(Error::Path);
        }
        Ok(())
    }
    fn retained(&self) -> Result<File, Error> {
        self.revalidate()?;
        let file = self.file.try_clone().map_err(|_| Error::Io)?;
        if identity(&file)? != self.id {
            return Err(Error::Identity);
        }
        Ok(file)
    }
}
/// Custody of exactly one freshly allocated directory. The private parent
/// and retained group handle must stay with this owner until cleanup. Dropping
/// is intentionally not an automatic kill or evidence of release.
pub struct Custody {
    parent: File,
    group: File,
    name: String,
    id: Identity,
    review: Review,
    plan: GroupPlan,
    process: Option<ProcessRef>,
    retained: Option<super::os_identity::pidfd::Retained>,
    launch_attempted: bool,
    stop: Stop,
    removed: bool,
}
impl Custody {
    /// Called only after the supervisor has reserved the exact review and
    /// trusted host has established exclusive delegation. Generate a fresh
    /// child; mkdirat must succeed, never reuse or adopt an old name.
    pub fn create(
        delegated_parent: &Path,
        review: &Review,
        journal: &mut CustodyJournal<'_>,
    ) -> Result<Self, Error> {
        let pin = ParentPin::open(delegated_parent)?;
        Self::create_pinned(&pin, review, journal)
    }
    pub(super) fn create_pinned(
        pin: &ParentPin,
        review: &Review,
        journal: &mut CustodyJournal<'_>,
    ) -> Result<Self, Error> {
        if journal.review() != review {
            return Err(Error::Correlation);
        }
        let parent = pin.retained()?;
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce).map_err(|_| Error::Io)?;
        let suffix = nonce
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .join("");
        let name = format!("rust-ai-claude-{suffix}");
        let plan = GroupPlan {
            boot_id: pin.boot.clone(),
            parent: pin.id,
            name: name.clone(),
        };
        // The journal verifies exact review and in-process reservation ownership.
        // No physical group creation until durable intent succeeds.
        journal.plan(&plan)?;
        pin.revalidate()?;
        fs::mkdirat(&parent, name.as_str(), Mode::RUSR | Mode::WUSR | Mode::XUSR)
            .map_err(|_| Error::Io)?;
        // A failure after mkdir leaves the new group for trusted offline
        // inspection; no automatic deletion based on a stale name.
        let group = child_dir(&parent, &name)?;
        let id = identity(&group)?;
        if id.device != identity(&parent)?.device || population(&group)? != Population::Empty {
            return Err(Error::Unknown);
        }
        // Require domain group and working control-file access before spawn.
        if read_control(&group, "cgroup.type", MAX_EVENTS)?.trim() != "domain" {
            return Err(Error::Path);
        }
        let _kill = open_control(&group, "cgroup.kill", OFlags::WRONLY)?;
        pin.revalidate()?;
        journal.created(id)?;
        Ok(Self {
            parent,
            group,
            name,
            id,
            review: review.clone(),
            plan,
            process: None,
            retained: None,
            launch_attempted: false,
            stop: Stop::NotRequested,
            removed: false,
        })
    }
    fn check(&self, review: &Review) -> Result<(), Error> {
        if self.removed || &self.review != review {
            return Err(Error::Correlation);
        }
        if boot_id()? != self.plan.boot_id
            || identity(&self.parent)? != self.plan.parent
            || identity(&self.group)? != self.id
            || identity(&child_dir(&self.parent, &self.name)?)? != self.id
        {
            return Err(Error::Identity);
        }
        Ok(())
    }
    pub fn identity(&self) -> Identity {
        self.id
    }
    /// Borrowed directory descriptor for the trusted atomic native launcher.
    /// No API for migrating a running arbitrary PID into this group.
    pub fn launch_directory(&mut self, review: &Review) -> Result<BorrowedFd<'_>, Error> {
        self.check(review)?;
        if self.launch_attempted
            || self.process.is_some()
            || self.stop != Stop::NotRequested
            || population(&self.group)? != Population::Empty
        {
            return Err(Error::Busy);
        }
        // Consume before giving the native launcher the descriptor. A lost
        // launch acknowledgment must never create a second child.
        self.launch_attempted = true;
        Ok(self.group.as_fd())
    }
    /// Correlate a process already created inside the owned group. Membership
    /// and exact executable/start identity must agree before and after the
    /// sample. This does not itself prove atomic/suspended creation.
    pub fn bind_spawn(&mut self, review: &Review, process: &ProcessRef) -> Result<(), Error> {
        self.check(review)?;
        if !self.launch_attempted
            || self.process.is_some()
            || self.stop != Stop::NotRequested
            || process.pid == 0
            || process.pid == std::process::id()
        {
            return Err(Error::Busy);
        }
        if !direct_member(&self.group, process.pid)? {
            return Err(Error::Identity);
        }
        let observed =
            os_identity::sample_executable(process.pid, review.verified.target.executable())
                .map_err(|_| Error::Identity)?;
        if &observed.process != process
            || observed.state == ProcessState::ZombieOrDead
            || !direct_member(&self.group, process.pid)?
        {
            return Err(Error::Identity);
        }
        self.check(review)?;
        let retained =
            os_identity::pidfd::Retained::open(process, Some(review.verified.target.executable()))
                .map_err(|_| Error::Identity)?;
        if !direct_member(&self.group, process.pid)? {
            return Err(Error::Identity);
        }
        retained
            .require_alive(Some(review.verified.target.executable()))
            .map_err(|_| Error::Identity)?;
        self.process = Some(process.clone());
        self.retained = Some(retained);
        Ok(())
    }
    /// Recheck the exact retained group's live direct member before resume
    /// or input admission. A PID alone is not an owned child handle.
    pub fn verify_member(&self, review: &Review, process: &ProcessRef) -> Result<(), Error> {
        self.check(review)?;
        if self.process.as_ref() != Some(process)
            || self.stop != Stop::NotRequested
            || !direct_member(&self.group, process.pid)?
        {
            return Err(Error::Identity);
        }
        let retained = self.retained.as_ref().ok_or(Error::Identity)?;
        if retained.process() != process {
            return Err(Error::Identity);
        }
        retained
            .require_alive(Some(review.verified.target.executable()))
            .map_err(|_| Error::Identity)?;
        if !direct_member(&self.group, process.pid)? {
            return Err(Error::Identity);
        }
        retained
            .require_alive(Some(review.verified.target.executable()))
            .map_err(|_| Error::Identity)?;
        self.check(review)
    }
    pub fn launch_attempted(&self) -> bool {
        self.launch_attempted
    }
    pub fn population(&self, review: &Review) -> Result<Population, Error> {
        self.check(review)?;
        population(&self.group)
    }
    pub fn stop_state(&self) -> Stop {
        self.stop
    }
    /// Terminate descendants of the newly created and retained group only.
    /// Requires a consumed launch capability, even if its ACK was lost.
    /// A failed/partial write is uncertain,
    /// never retried automatically. Kernel ACK is not release.
    pub fn request_stop(&mut self, review: &Review) -> Result<(), Error> {
        self.check(review)?;
        if !self.launch_attempted {
            return Err(Error::Correlation);
        }
        // Exclusive delegation remains an external prerequisite. Never
        // signal a group containing this daemon as a direct member.
        if direct_member(&self.group, std::process::id())? {
            return Err(Error::Identity);
        }
        match self.stop {
            Stop::Acknowledged => return Ok(()),
            Stop::Uncertain => return Err(Error::Unknown),
            Stop::NotRequested => {}
        }
        self.stop = Stop::Uncertain;
        let mut kill = open_control(&self.group, "cgroup.kill", OFlags::WRONLY)?;
        if kill.write(b"1").map_err(|_| Error::Unknown)? != 1 {
            return Err(Error::Unknown);
        }
        self.stop = Stop::Acknowledged;
        Ok(())
    }
    /// Remove only the exact empty directory, no recursive cleanup. Empty
    /// population is not proof of terminal absence or escaped descendants.
    /// Keep ownership if a child group exists or removal fails.
    pub fn remove_empty(
        &mut self,
        review: &Review,
        journal: &mut CustodyJournal<'_>,
    ) -> Result<(), Error> {
        self.check(review)?;
        if journal.review() != review {
            return Err(Error::Correlation);
        }
        let history = journal.history()?;
        if history.group_plan.as_ref() != Some(&self.plan)
            || history.group_created != Some(self.id)
            || history.group_removed
        {
            return Err(Error::Correlation);
        }
        if population(&self.group)? != Population::Empty {
            return Err(Error::Busy);
        }
        match (&self.process, &self.retained) {
            (Some(p), Some(fd))
                if fd.process() == p
                    && fd.life().map_err(|_| Error::Unknown)?
                        == os_identity::pidfd::Life::Exited => {}
            (None, None) => {}
            _ => return Err(Error::Unknown),
        }
        self.check(review)?;
        fs::unlinkat(&self.parent, self.name.as_str(), AtFlags::REMOVEDIR)
            .map_err(|_| Error::Unknown)?;
        self.removed = true;
        // If this receipt fails, the group is physically removed but the
        // reservation must remain uncertain. Never repeat the unlink.
        journal.removed()?;
        Ok(())
    }
}

/// Read-only historical group observation. No adoption, signals, removal or
/// admission. A missing/replaced group or a different boot is unknown, not
/// proof of release. Caller supplies its independently trusted parent path.
pub fn observe_historical(
    delegated_parent: &Path,
    history: &Lifecycle,
) -> Result<Population, Error> {
    let plan = history.group_plan.as_ref().ok_or(Error::Correlation)?;
    let expected = history.group_created.ok_or(Error::Unknown)?;
    if history.group_removed || boot_id()? != plan.boot_id {
        return Err(Error::Unknown);
    }
    // The supplied history must come from the journal decoder. Recheck
    // the name independently before using it as an openat component.
    if !plan.name.strip_prefix("rust-ai-claude-").is_some_and(|s| {
        s.len() == 32
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }) {
        return Err(Error::Path);
    }
    let parent = parent_dir(delegated_parent)?;
    if identity(&parent)? != plan.parent {
        return Err(Error::Identity);
    }
    let group = child_dir(&parent, &plan.name)?;
    if identity(&group)? != expected {
        return Err(Error::Identity);
    }
    let value = population(&group)?;
    if identity(&group)? != expected || identity(&child_dir(&parent, &plan.name)?)? != expected {
        return Err(Error::Identity);
    }
    Ok(value)
}

#[cfg(test)]
mod parent_pin_tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    #[test]
    fn read_only_parent_pin_rejects_root_and_non_cgroup_directories() {
        let d = tempfile::tempdir().unwrap();
        assert!(ParentPin::open(d.path()).is_err());
        assert!(ParentPin::open(Path::new("/sys/fs/cgroup")).is_err());
        assert!(ParentPin::open(Path::new("/sys/fs/cgroup/../cgroup")).is_err());
        assert!(!d.path().join("cgroup.events").exists());
    }
}
