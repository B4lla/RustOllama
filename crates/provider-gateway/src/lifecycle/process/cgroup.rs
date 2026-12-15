//! Linux cgroup v2 descendant termination for an explicitly delegated group.
//! No privileged setup, shell, PID scanning, or automatic cgroup creation.
//! Post-spawn migration is not containment at exec; host owns verification
//! of the launcher, mount/delegation, pre-attach behavior and escape policy.
//! Kernel reference: https://www.kernel.org/doc/html/latest/admin-guide/cgroup-v2.html
use super::Error;
use crate::lifecycle::Digest;
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, ChildStdin, ChildStdout},
    time::{Instant, sleep_until, timeout_at},
};

const MAX_CONTROL_BYTES: u64 = 256 * 1024;

/// Independent principal review of the exact dedicated subtree. The
/// provider cannot supply this review. A cgroup is not a network/filesystem
/// sandbox, and this code does not establish delegation or restrict migration.
pub struct Review {
    pub fingerprint: Digest,
    pub dedicated: bool,
    pub mount_verified: bool,
    pub migration_restricted: bool,
    pub trusted_pre_attach_behavior: bool,
}
fn read(file: &mut File) -> Result<String, Error> {
    file.seek(SeekFrom::Start(0)).map_err(|_| Error::Io)?;
    let mut text = String::new();
    (&mut *file)
        .take(MAX_CONTROL_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|_| Error::Io)?;
    if text.len() as u64 > MAX_CONTROL_BYTES {
        return Err(Error::Limit);
    }
    Ok(text)
}
fn populated(text: &str) -> Result<bool, Error> {
    let mut result = None;
    for line in text.lines() {
        let mut fields = line.split_ascii_whitespace();
        let name = fields.next().ok_or(Error::Review)?;
        let value = fields.next().ok_or(Error::Review)?;
        if fields.next().is_some() {
            return Err(Error::Review);
        }
        if name == "populated" {
            if result.is_some() {
                return Err(Error::Review);
            }
            result = Some(match value {
                "0" => false,
                "1" => true,
                _ => return Err(Error::Review),
            });
        }
    }
    result.ok_or(Error::Review)
}
fn members(text: &str, pid: u32) -> Result<bool, Error> {
    if pid == 0 {
        return Err(Error::Review);
    }
    let mut found = false;
    for line in text.lines() {
        let value = line.parse::<u32>().map_err(|_| Error::Review)?;
        if value == 0 {
            return Err(Error::Review);
        }
        found |= value == pid;
    }
    Ok(found)
}
fn same_handle(path: &Path, file: &File, directory: bool) -> Result<(), Error> {
    let link = fs::symlink_metadata(path).map_err(|_| Error::Path)?;
    let handle = file.metadata().map_err(|_| Error::Io)?;
    if link.file_type().is_symlink()
        || link.is_dir() != directory
        || handle.is_dir() != directory
        || (!directory && (!link.is_file() || !handle.is_file()))
        || link.dev() != handle.dev()
        || link.ino() != handle.ino()
    {
        return Err(Error::Path);
    }
    Ok(())
}
fn control(path: &Path, name: &str, read: bool, write: bool) -> Result<File, Error> {
    let p = path.join(name);
    let file = OpenOptions::new()
        .read(read)
        .write(write)
        .open(&p)
        .map_err(|_| Error::Io)?;
    same_handle(&p, &file, false)?;
    Ok(file)
}

/// Own handles to the exact reviewed group. Once migration is attempted,
/// Drop requests cgroup.kill as a best-effort fallback; neither Drop nor
/// an empty group alone proves all external effects were resolved.
/// Reviewed, immutable launcher artifact. The principal verifies its
/// release, ACLs and inability to execute anything except the fixed
/// provider after membership. This is not a generic shell wrapper.
pub struct GateReview {
    pub fingerprint: Digest,
    pub executable: PathBuf,
    pub digest: Digest,
    pub release_verified: bool,
    pub immutable_paths_verified: bool,
}
struct Gate {
    executable: PathBuf,
    digest: Digest,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum GateState {
    Waiting,
    Attempted,
    Released,
}

pub struct Group {
    path: PathBuf,
    directory: File,
    events: File,
    procs: File,
    kill_file: File,
    fingerprint: Digest,
    armed: bool,
    gate: Option<Gate>,
    gate_state: GateState,
}
impl Group {
    pub fn open(path: &Path, review: Review) -> Result<Self, Error> {
        let root = Path::new("/sys/fs/cgroup");
        if !review.dedicated
            || !review.mount_verified
            || !review.migration_restricted
            || !review.trusted_pre_attach_behavior
            || review.fingerprint == [0; 32]
            || path == root
            || !path.starts_with(root)
            || fs::canonicalize(path).map_err(|_| Error::Path)? != path
        {
            return Err(Error::Review);
        }
        let directory = File::open(path).map_err(|_| Error::Io)?;
        same_handle(path, &directory, true)?;
        // cgroup.kill is available only on supported non-root domain
        // groups; do not silently fall back to killing arbitrary PIDs.
        let events = control(path, "cgroup.events", true, false)?;
        let procs = control(path, "cgroup.procs", true, true)?;
        let kill_file = control(path, "cgroup.kill", false, true)?;
        let mut group = Self {
            path: path.into(),
            directory,
            events,
            procs,
            kill_file,
            fingerprint: review.fingerprint,
            armed: false,
            gate: None,
            gate_state: GateState::Waiting,
        };
        group.require_empty()?;
        Ok(group)
    }
    pub fn fingerprint(&self) -> Digest {
        self.fingerprint
    }

    /// Compare the retained kernel group and pre-exec gate with the
    /// principal's independently opened local boundary.
    pub fn matches_local_boundary(
        &self, path: &Path, device: u64, inode: u64,
        gate: &Path, digest: Digest,
    ) -> Result<(), Error> {
        self.check_handles()?;
        self.verify_gate()?;
        let meta = self.directory.metadata().map_err(|_| Error::Io)?;
        if self.path != path || meta.dev() != device || meta.ino() != inode
            || self.gate.as_ref().is_none_or(|g| g.executable != gate || g.digest != digest)
        {
            return Err(Error::Review);
        }
        Ok(())
    }

    /// Opt in to the reviewed Linux pre-provider-exec gate. Only this
    /// launcher runs before attachment; it never forks or reads RPC input.
    pub fn with_gate(mut self, review: GateReview) -> Result<Self, Error> {
        if review.fingerprint != self.fingerprint
            || review.digest == [0; 32]
            || !review.release_verified
            || !review.immutable_paths_verified
            || self.armed
            || self.gate.is_some()
        {
            return Err(Error::Review);
        }
        let executable = super::canonical(&review.executable, true)?;
        if executable != review.executable || super::hash_file(&executable)? != review.digest {
            return Err(Error::ChangedExecutable);
        }
        self.gate = Some(Gate {
            executable,
            digest: review.digest,
        });
        Ok(self)
    }
    pub(super) fn has_gate(&self) -> bool {
        self.gate.is_some()
    }
    pub(super) fn verify_gate(&self) -> Result<(), Error> {
        if let Some(gate) = &self.gate {
            if super::canonical(&gate.executable, true)? != gate.executable
                || super::hash_file(&gate.executable)? != gate.digest
            {
                return Err(Error::ChangedExecutable);
            }
        }
        Ok(())
    }
    /// Fixed argv only; caller applies the original cleared environment,
    /// cwd and stdio configuration. No RPC bytes are consumed by the gate.
    pub(super) fn command(
        &self,
        executable: &Path,
        expected: Digest,
        profile: &Path,
        cwd: &Path,
    ) -> Result<tokio::process::Command, Error> {
        let Some(gate) = &self.gate else {
            let mut command = tokio::process::Command::new(executable);
            command.arg("app-server");
            return Ok(command);
        };
        if &gate.executable == executable
            || gate.executable.starts_with(profile)
            || gate.executable.starts_with(cwd)
        {
            return Err(Error::Path);
        }
        self.check_handles()?;
        let meta = self.directory.metadata().map_err(|_| Error::Io)?;
        let mut command = tokio::process::Command::new(&gate.executable);
        if expected == [0; 32] {
            return Err(Error::Review);
        }
        let digest: String = expected
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .join("");
        command
            .arg(&self.path)
            .arg(meta.dev().to_string())
            .arg(meta.ino().to_string())
            .arg(executable)
            .arg(digest)
            .arg(
                self.fingerprint
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<Vec<_>>()
                    .join(""),
            );
        Ok(command)
    }
    /// Membership alone never releases the provider. The principal must
    /// pass the same fresh authorization boundary as Windows before RPC.
    pub(super) async fn release_gate(
        &mut self,
        child: &mut Child,
        input: &mut ChildStdin,
        output: &mut ChildStdout,
        wall: Instant,
    ) -> Result<(), Error> {
        if self.gate.is_none() {
            return Ok(());
        }
        if self.gate_state != GateState::Waiting || Instant::now() >= wall {
            return Err(Error::State);
        }
        self.check_member(child)?;
        self.gate_state = GateState::Attempted;
        let mut frame = [0; 40];
        frame[..8].copy_from_slice(b"RACDX01!");
        frame[8..].copy_from_slice(&self.fingerprint);
        let mut reply = [0; 8];
        let result = timeout_at(wall, async {
            input.write_all(&frame).await?;
            input.flush().await?;
            output.read_exact(&mut reply).await?;
            Ok::<(), std::io::Error>(())
        })
        .await;
        let result = match result {
            Ok(Ok(())) if &reply == b"RACDXOK!" && Instant::now() < wall => {
                self.check_member(child)
            }
            Ok(Ok(())) => Err(Error::Review),
            Ok(Err(_)) => Err(Error::Io),
            Err(_) => Err(Error::Timeout),
        };
        if let Err(e) = result {
            let _ = self.kill();
            let _ = child.start_kill();
            return Err(e);
        }
        self.gate_state = GateState::Released;
        Ok(())
    }
    fn check_handles(&self) -> Result<(), Error> {
        same_handle(&self.path, &self.directory, true)?;
        same_handle(&self.path.join("cgroup.events"), &self.events, false)?;
        same_handle(&self.path.join("cgroup.procs"), &self.procs, false)?;
        same_handle(&self.path.join("cgroup.kill"), &self.kill_file, false)
    }
    pub(super) fn require_empty(&mut self) -> Result<(), Error> {
        self.check_handles()?;
        if populated(&read(&mut self.events)?)? || !read(&mut self.procs)?.trim().is_empty() {
            return Err(Error::Review);
        }
        Ok(())
    }
    pub(super) fn attach(&mut self, child: &mut Child) -> Result<(), Error> {
        if self.armed {
            return Err(Error::State);
        }
        self.require_empty()?;
        if child.try_wait().map_err(|_| Error::Io)?.is_some() {
            return Err(Error::Disconnected);
        }
        let pid = child.id().filter(|n| *n != 0).ok_or(Error::Disconnected)?;
        // Only a directly owned, unreaped child; never accept an arbitrary
        // PID supplied over IPC. Host must prevent other group membership.
        self.armed = true;
        self.procs.seek(SeekFrom::Start(0)).map_err(|_| Error::Io)?;
        self.procs
            .write_all(pid.to_string().as_bytes())
            .map_err(|_| Error::Io)?;
        self.check_member(child)
    }
    pub(super) fn check_member(&mut self, child: &mut Child) -> Result<(), Error> {
        if !self.armed {
            return Err(Error::State);
        }
        self.check_handles()?;
        if child.try_wait().map_err(|_| Error::Io)?.is_some() {
            return Err(Error::Disconnected);
        }
        let pid = child.id().ok_or(Error::Disconnected)?;
        if !members(&read(&mut self.procs)?, pid)? || !populated(&read(&mut self.events)?)? {
            return Err(Error::Review);
        }
        Ok(())
    }
    pub(super) fn kill(&mut self) -> Result<(), Error> {
        if !self.armed {
            return Err(Error::State);
        }
        self.check_handles()?;
        self.kill_file
            .seek(SeekFrom::Start(0))
            .map_err(|_| Error::Io)?;
        self.kill_file.write_all(b"1").map_err(|_| Error::Io)
    }
    pub(super) async fn wait_empty(&mut self, wall: Instant) -> Result<(), Error> {
        if !self.armed {
            return Err(Error::State);
        }
        loop {
            if Instant::now() >= wall {
                return Err(Error::Timeout);
            }
            self.check_handles()?;
            if !populated(&read(&mut self.events)?)? && read(&mut self.procs)?.trim().is_empty() {
                // Keep armed: Drop is still best effort and the dedicated
                // subtree may not be reassigned until the owner is dropped.
                return Ok(());
            }
            sleep_until(wall.min(Instant::now() + Duration::from_millis(20))).await;
        }
    }
}
impl Drop for Group {
    fn drop(&mut self) {
        if self.armed {
            let _ = self.kill();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hierarchical_population_requires_exact_kernel_field() {
        assert_eq!(populated("populated 1\nfrozen 0\n"), Ok(true));
        assert_eq!(populated("populated 0\n"), Ok(false));
        for s in [
            "",
            "frozen 0\n",
            "populated 2\n",
            "populated 0\npopulated 1\n",
            "populated 0 extra\n",
        ] {
            assert!(populated(s).is_err());
        }
    }
    #[test]
    fn membership_does_not_match_pid_prefix_or_invalid_pid() {
        assert_eq!(members("1234\n22\n", 123), Ok(false));
        assert_eq!(members("1234\n22\n", 22), Ok(true));
        assert!(members("0\n", 22).is_err());
        assert!(members("invalid\n", 22).is_err());
    }
    #[test]
    fn root_and_unreviewed_groups_are_rejected_without_writing() {
        let review = Review {
            fingerprint: [1; 32],
            dedicated: true,
            mount_verified: true,
            migration_restricted: true,
            trusted_pre_attach_behavior: true,
        };
        assert!(Group::open(Path::new("/sys/fs/cgroup"), review).is_err());
        let review = Review {
            fingerprint: [1; 32],
            dedicated: false,
            mount_verified: true,
            migration_restricted: true,
            trusted_pre_attach_behavior: true,
        };
        assert!(Group::open(Path::new("/sys/fs/cgroup/test"), review).is_err());
    }
}
