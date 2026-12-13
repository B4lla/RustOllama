//! Single-use, private, cooperating local service-control mailbox.
//! No product IPC/authentication, PID signalling, or arbitrary operations.
//! Status is last published observation, never evidence of live ownership.
use super::{File, Path, PathBuf, Read, Result, Scope, digest, directory, output, private_file};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Write},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

const MAX: u64 = 8192;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stop {
    None,
    Drain,
    Cancel,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Identity {
    version: u32,
    scheduler: PathBuf,
    control: PathBuf,
    owner: String,
    workspace: String,
    project: Option<String>,
    conversation: Option<String>,
    job: String,
    config_sha256: String,
    started_ms: u64,
}
impl Identity {
    fn matches(&self, root: &Path, control: &Path, scope: &Scope) -> bool {
        self.version == 1
            && self.scheduler == root
            && self.control == control
            && self.owner == scope.owner.as_str()
            && self.workspace == scope.workspace.as_str()
            && self.project.as_deref() == scope.project.as_ref().map(|p| p.as_str())
            && self.conversation.as_deref() == scope.conversation.as_ref().map(|c| c.as_str())
    }
    fn sha(&self) -> Result<String> {
        Ok(format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(
                "rustollama-service-control-v1",
                self
            ))?)
        ))
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Stage {
    Preparing,
    Waiting,
    Dispatching,
    Running,
    Draining,
    Stopped,
    NeedsReview,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Observation {
    session_sha256: String,
    stage: Stage,
    lease: Option<crate::scheduler::Lease>,
}
fn read(path: &Path) -> Result<Vec<u8>> {
    let m = private_file(path)?;
    if m.len() == 0 || m.len() > MAX {
        return Err("control record size".into());
    }
    let mut raw = Vec::new();
    File::open(path)?.take(MAX + 1).read_to_end(&mut raw)?;
    if raw.len() as u64 != m.len() || raw.len() as u64 > MAX {
        return Err("control record changed".into());
    }
    Ok(raw)
}
fn optional(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(Some(read(path)?)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
fn write(root: &Path, name: &str, bytes: &[u8], replace: bool) -> Result<()> {
    if bytes.is_empty() || bytes.len() as u64 > MAX {
        return Err("control record size".into());
    }
    let path = root.join(name);
    if replace {
        optional(&path)?;
    }
    let mut t = tempfile::NamedTempFile::new_in(root)?;
    t.write_all(bytes)?;
    t.as_file().sync_all()?;
    if replace {
        t.persist(path).map_err(|_| "status publication failed")?;
    } else {
        t.persist_noclobber(path)
            .map_err(|_| "control record already exists or publication failed")?;
    }
    #[cfg(unix)]
    File::open(root)?.sync_all()?;
    Ok(())
}
pub(super) struct Session {
    root: PathBuf,
    identity: Identity,
    sha: String,
}
impl Session {
    pub(super) fn create(
        root: &Path,
        control: &Path,
        scope: &Scope,
        job: &str,
        config: &str,
        now: u64,
    ) -> Result<Self> {
        let root = directory(root)?;
        let control = directory(control)?;
        if root.starts_with(&control) || control.starts_with(&root) {
            return Err("control root overlaps scheduler".into());
        }
        digest(config)?;
        if fs::read_dir(&control)?.next().is_some() {
            return Err("control directory must be empty and never reused".into());
        }
        let identity = Identity {
            version: 1,
            scheduler: root,
            control: control.clone(),
            owner: scope.owner.as_str().into(),
            workspace: scope.workspace.as_str().into(),
            project: scope.project.as_ref().map(|p| p.as_str().into()),
            conversation: scope.conversation.as_ref().map(|c| c.as_str().into()),
            job: job.into(),
            config_sha256: config.into(),
            started_ms: now,
        };
        let sha = identity.sha()?;
        write(
            &control,
            "session.json",
            &serde_json::to_vec(&identity)?,
            false,
        )?;
        let s = Self {
            root: control,
            identity,
            sha,
        };
        s.stage(Stage::Preparing, None)?;
        Ok(s)
    }
    fn open(root: &Path, control: &Path, scope: &Scope) -> Result<Self> {
        let root = directory(root)?;
        let control = directory(control)?;
        if root.starts_with(&control) || control.starts_with(&root) {
            return Err("control root overlaps scheduler".into());
        }
        let identity: Identity = serde_json::from_slice(&read(&control.join("session.json"))?)
            .map_err(|_| "invalid session")?;
        if !identity.matches(&root, &control, scope) {
            return Err("session scope/root mismatch".into());
        }
        digest(&identity.config_sha256)?;
        let sha = identity.sha()?;
        Ok(Self {
            root: control,
            identity,
            sha,
        })
    }
    fn check(&self) -> Result<()> {
        let current: Identity = serde_json::from_slice(&read(&self.root.join("session.json"))?)
            .map_err(|_| "invalid session")?;
        if current != self.identity {
            return Err("session replaced".into());
        }
        Ok(())
    }
    fn observation(&self) -> Result<Observation> {
        self.check()?;
        let o: Observation = serde_json::from_slice(&read(&self.root.join("status.json"))?)
            .map_err(|_| "invalid observation")?;
        if o.session_sha256 != self.sha {
            return Err("observation mismatch".into());
        }
        if o.lease.as_ref().is_some_and(|l| l.job != self.identity.job) {
            return Err("observation lease mismatch".into());
        }
        Ok(o)
    }
    pub(super) fn stage(
        &self,
        stage: Stage,
        lease: Option<&crate::scheduler::Lease>,
    ) -> Result<()> {
        self.check()?;
        if lease.is_some_and(|l| l.job != self.identity.job) {
            return Err("lease mismatch".into());
        }
        let o = Observation {
            session_sha256: self.sha.clone(),
            stage,
            lease: lease.cloned(),
        };
        write(&self.root, "status.json", &serde_json::to_vec(&o)?, true)
    }
    pub(super) fn mark_failed(&self) -> Result<()> {
        let o = self.observation()?;
        self.stage(Stage::NeedsReview, o.lease.as_ref())
    }
    pub(super) fn stop(&self) -> Result<Stop> {
        self.check()?;
        let expected = format!("{}\n", self.sha);
        let mut mode = Stop::None;
        for (name, m) in [
            ("drain.request", Stop::Drain),
            ("cancel.request", Stop::Cancel),
        ] {
            if let Some(raw) = optional(&self.root.join(name))? {
                if raw != expected.as_bytes() {
                    return Err("invalid control request".into());
                }
                mode = m;
            }
        }
        Ok(mode)
    }
    fn request(&self, expected: &str, mode: Stop) -> Result<()> {
        self.check()?;
        if expected != self.sha || mode == Stop::None {
            return Err("stale or invalid request".into());
        }
        let o = self.observation()?;
        if matches!(o.stage, Stage::Stopped | Stage::NeedsReview) {
            return Err("session already stopped or requires review".into());
        }
        let name = if mode == Stop::Drain {
            "drain.request"
        } else {
            "cancel.request"
        };
        let raw = format!("{}\n", self.sha);
        if let Some(old) = optional(&self.root.join(name))? {
            if old == raw.as_bytes() {
                return Ok(());
            }
            return Err("conflicting request".into());
        }
        write(&self.root, name, raw.as_bytes(), false)
    }
}
pub(super) fn status(root: &Path, control: &Path, scope: &Scope) -> Result<()> {
    let s = Session::open(root, control, scope)?;
    output(
        &serde_json::json!({"session_sha256":s.sha,"job":s.identity.job,"started_ms":s.identity.started_ms,
        "observation":s.observation()?,"request":format!("{:?}",s.stop()?),"liveness_verified":false}),
    )
}
pub(super) fn request(
    root: &Path,
    control: &Path,
    scope: &Scope,
    sha: &str,
    mode: &str,
) -> Result<()> {
    digest(sha)?;
    let mode = match mode {
        "drain" => Stop::Drain,
        "cancel" => Stop::Cancel,
        _ => return Err("invalid control mode".into()),
    };
    let s = Session::open(root, control, scope)?;
    s.request(sha, mode)?;
    output(
        &serde_json::json!({"session_sha256":s.sha,"request_published":true,"process_exit_verified":false}),
    )
}
pub(super) struct Signals {
    pub(super) flag: Arc<AtomicBool>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Signals {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Signals {
    pub(super) fn register() -> Result<Self> {
        let flag = Arc::new(AtomicBool::new(false));
        let f = Arc::clone(&flag);
        #[cfg(unix)]
        let task = {
            use tokio::signal::unix::{SignalKind, signal};
            let mut interrupt = signal(SignalKind::interrupt())?;
            let mut terminate = signal(SignalKind::terminate())?;
            tokio::spawn(async move {
                tokio::select! {_=interrupt.recv()=>{},_=terminate.recv()=>{}}
                f.store(true, Ordering::Release);
            })
        };
        #[cfg(windows)]
        let task = {
            let mut interrupt = tokio::signal::windows::ctrl_c()?;
            let mut terminate = tokio::signal::windows::ctrl_break()?;
            tokio::spawn(async move {
                tokio::select! {_=interrupt.recv()=>{},_=terminate.recv()=>{}}
                f.store(true, Ordering::Release);
            })
        };
        #[cfg(not(any(unix, windows)))]
        let task = tokio::spawn(async move {
            let _ = tokio::signal::ctrl_c().await;
            f.store(true, Ordering::Release);
        });
        Ok(Self { flag, task })
    }
}
pub(super) fn stop(session: Option<&Session>, signal: &AtomicBool) -> Result<Stop> {
    if signal.load(Ordering::Acquire) {
        return Ok(Stop::Cancel);
    }
    match session {
        Some(s) => s.stop(),
        None => Ok(Stop::None),
    }
}
/// A drain prevents the next claim but allows the current child to finish.
/// Cancellation or malformed control evidence stops the current child.
pub(super) async fn cancel_requested(session: Option<&Session>, signal: &AtomicBool) {
    loop {
        match stop(session, signal) {
            Ok(Stop::None | Stop::Drain) => {}
            _ => return,
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use ai_domain::{OwnerId, WorkspaceId};
    fn scope() -> Result<Scope> {
        Ok(Scope {
            owner: OwnerId::parse("owner").map_err(super::super::error)?,
            workspace: WorkspaceId::parse("ws").map_err(super::super::error)?,
            project: None,
            conversation: None,
        })
    }
    fn temp() -> Result<tempfile::TempDir> {
        let d = tempfile::tempdir()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(d.path(), fs::Permissions::from_mode(0o700))?;
        }
        Ok(d)
    }
    #[test]
    fn session_is_single_use_and_requests_are_bound() -> Result<()> {
        let r = temp()?;
        let c = temp()?;
        let scope = scope()?;
        let s = Session::create(r.path(), c.path(), &scope, "job", &"a".repeat(64), 1)?;
        assert!(Session::create(r.path(), c.path(), &scope, "job", &"a".repeat(64), 2).is_err());
        assert!(s.request(&"b".repeat(64), Stop::Cancel).is_err());
        s.request(&s.sha, Stop::Drain)?;
        s.request(&s.sha, Stop::Drain)?;
        assert_eq!(s.stop()?, Stop::Drain);
        s.request(&s.sha, Stop::Cancel)?;
        assert_eq!(s.stop()?, Stop::Cancel);
        s.stage(Stage::Stopped, None)?;
        assert!(s.request(&s.sha, Stop::Cancel).is_err());
        Ok(())
    }
    #[test]
    fn wrong_scope_and_malformed_request_fail_closed() -> Result<()> {
        let r = temp()?;
        let c = temp()?;
        let scope = scope()?;
        let s = Session::create(r.path(), c.path(), &scope, "job", &"a".repeat(64), 1)?;
        let mut wrong = scope.clone();
        wrong.workspace = WorkspaceId::parse("other").map_err(super::super::error)?;
        assert!(Session::open(r.path(), c.path(), &wrong).is_err());
        write(c.path(), "cancel.request", b"wrong", false)?;
        assert!(s.stop().is_err());
        Ok(())
    }
}
