//! Explicit privileged Linux lab helper. No IPC, sudo, setuid installation,
//! or privilege escalation. The operator must supply an isolated root-owned
//! subtree and a dedicated unprivileged runtime UID/GID. Root is trusted;
//! production privilege separation and remote attestation are NOT supplied.
use super::*;
use std::{
    os::unix::process::CommandExt,
    process::{Child, Command, Stdio},
};

pub mod telemetry;
pub mod endpoint;
pub mod quality;
pub mod model;
pub(crate) mod ram;

const PLAN: &str = "f24-launch-plan.json";
const ISSUED: &str = "f24-launch-issued.json";
const ENTERED: &str = "f24-launch-entered.json";
const STOPPED: &str = "f24-launch-stopped.json";
const LOCK: &str = "f24-launch.lock";
const MAX_EXEC: u64 = 512 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Executable {
    pub path: PathBuf,
    pub sha256: [u8; 32],
}
/// All paths and arguments must be resolved by the trusted operator/host,
/// never taken from peer IPC or model output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Review {
    pub helper: Executable,
    pub setpriv: Executable,
    pub runtime: Executable,
    pub cwd: PathBuf,
    pub args: Vec<String>,
    pub uid: u32,
    pub gid: u32,
    pub review: [u8; 32],
}
impl Review {
    fn shape(&self) -> bool {
        self.uid != 0 && self.gid != 0 && self.review != [0; 32]
            && self.args.len() <= 128
            && self.args.iter().all(|a| a.len() <= 4096 && !a.contains('\0'))
            && self.args.iter().map(|a| a.len()).sum::<usize>() <= 32 * 1024
            && [&self.helper, &self.setpriv, &self.runtime].into_iter()
                .all(|e| e.path.is_absolute() && e.sha256 != [0; 32])
            && self.helper.path != self.runtime.path
            && self.helper.path != self.setpriv.path
            && self.runtime.path != self.setpriv.path
            && self.cwd.is_absolute()
    }
    pub fn check(&self) -> Result<(), Error> {
        if !self.shape() || euid()? != 0 { return Err(Error::Invalid); }
        trusted_tree(&self.cwd, true)?;
        for executable in [&self.helper, &self.setpriv, &self.runtime] {
            check_executable(executable)?;
        }
        Ok(())
    }
}

/// No mutable ancestor, symlink, setuid/setgid executable or non-root
/// ownership. The operator must also trust installed dynamic libraries and
/// runtime input/configuration. Reject rather than canonicalize away links.
fn trusted_tree(path: &Path, directory: bool) -> Result<(), Error> {
    if !path.is_absolute() || path.canonicalize()? != path { return Err(Error::Invalid); }
    for (index, p) in path.ancestors().enumerate() {
        let m = fs::symlink_metadata(p)?;
        if m.uid() != 0 || m.mode() & 0o022 != 0
            || if index == 0 && !directory {
                !m.is_file() || m.nlink() != 1 || m.mode() & 0o6000 != 0
            } else { !m.is_dir() }
        { return Err(Error::Invalid); }
    }
    Ok(())
}
fn check_executable(e: &Executable) -> Result<(), Error> {
    trusted_tree(&e.path, false)?;
    let mut file = File::open(&e.path)?;
    let meta = file.metadata()?;
    if meta.len() == 0 || meta.len() > MAX_EXEC || meta.mode() & 0o111 == 0 {
        return Err(Error::Invalid);
    }
    let mut h = Sha256::new();
    let mut count = 0u64;
    let mut buf = [0; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 { break; }
        count = count.checked_add(n as u64).ok_or(Error::Limit)?;
        if count > MAX_EXEC { return Err(Error::Limit); }
        h.update(&buf[..n]);
    }
    let digest: [u8; 32] = h.finalize().into();
    if count != meta.len() || digest != e.sha256 { return Err(Error::Invalid); }
    Ok(())
}
fn check_group_permissions(path: &Path) -> Result<(), Error> {
    trusted_tree(path, true)?;
    for ancestor in path.ancestors().take_while(|p| p.starts_with(MOUNT)) {
        let procs = fs::symlink_metadata(ancestor.join("cgroup.procs"))?;
        if !procs.is_file() || procs.uid() != 0 || procs.mode() & 0o022 != 0 {
            return Err(Error::Invalid);
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    version: u16,
    bound: Bound,
    review: Review,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ram_limit: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model: Option<model::Record>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    quality: Option<quality::Review>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Marker { version: u16, plan: [u8; 32] }
impl Marker {
    fn for_plan(plan: &Plan) -> Result<Self, Error> {
        Ok(Self { version: 1, plan: hash(plan)? })
    }
}
fn lock(dir: &Path, create: bool) -> Result<File, Error> {
    trusted_tree(dir, true)?;
    private_dir(dir)?;
    let path = dir.join(LOCK);
    let mut opts = OpenOptions::new();
    opts.read(true).write(true).mode(0o600);
    if create { opts.create_new(true); }
    let file = opts.open(&path)?;
    let m = file.metadata()?;
    let named = fs::symlink_metadata(&path)?;
    if !m.is_file() || m.uid() != 0 || m.mode() & 0o077 != 0 || m.nlink() != 1
        || m.dev() != named.dev() || m.ino() != named.ino()
    { return Err(Error::Invalid); }
    fs2::FileExt::try_lock_exclusive(&file).map_err(|e| {
        if e.raw_os_error() == fs2::lock_contended_error().raw_os_error() { Error::Busy }
        else { Error::Io(e) }
    })?;
    if create {
        file.sync_all()?;
        File::open(dir)?.sync_all()?;
    }
    Ok(file)
}

struct LaunchState {
    plan: Plan,
    issued: bool,
    entered: bool,
    stopped: bool,
}
fn load(dir: &Path, bound: &Bound) -> Result<LaunchState, Error> {
    let plan: Plan = read(dir, PLAN)?.ok_or(Error::Unresolved)?;
    if plan.version != 1 || plan.bound != *bound || !plan.review.shape() {
        return Err(Error::Invalid);
    }
    let expected = Marker::for_plan(&plan)?;
    let marker = |name| -> Result<bool, Error> {
        match read::<Marker>(dir, name)? {
            Some(m) if m == expected => Ok(true),
            None => Ok(false),
            Some(_) => Err(Error::Invalid),
        }
    };
    let issued = marker(ISSUED)?;
    let entered = marker(ENTERED)?;
    let stopped = marker(STOPPED)?;
    if entered && !issued { return Err(Error::Invalid); }
    ram::check_records(dir, &plan, issued || entered)?;
    if let Some(model) = &plan.model {
        if !model.matches(&plan.bound.custody.correlation, &plan.review) {
            return Err(Error::Invalid);
        }
    }
    quality::check_records(dir, &plan, entered)?;
    Ok(LaunchState { plan, issued, entered, stopped })
}
/// Validate launch records whenever the F20 store inspects this custody.
pub(super) fn check_records(dir: &Path, bound: Option<&Bound>, fence: Option<[u8; 32]>)
    -> Result<(), Error>
{
    let exists = |name| -> Result<bool, Error> {
        match fs::symlink_metadata(dir.join(name)) {
            Ok(m) if m.is_file() && m.uid() == 0 && m.nlink() == 1
                && m.mode() & 0o077 == 0 => Ok(true),
            Ok(_) => Err(Error::Invalid),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e.into()),
        }
    };
    if !exists(PLAN)? {
        for name in [ISSUED, ENTERED, STOPPED, LOCK, ram::APPLIED, quality::RECORD, quality::COMPLETION] {
            if exists(name)? { return Err(Error::Unresolved); }
        }
        return Ok(());
    }
    if !exists(LOCK)? { return Err(Error::Invalid); }
    let s = load(dir, bound.ok_or(Error::Invalid)?)?;
    if let Some(f) = fence {
        if !s.stopped || hash(&("f24-local-launch-fence-v1", Marker::for_plan(&s.plan)?))? != f {
            return Err(Error::Invalid);
        }
    }
    Ok(())
}

pub(super) fn check_admission(dir: &Path, bound: Option<&Bound>) -> Result<(), Error> {
    if let Some(b) = bound {
        if read::<Plan>(dir, PLAN)?.is_some() {
            let s = load(dir, b)?;
            if s.issued || s.entered || s.stopped { return Err(Error::Unresolved); }
            ram::check_records(dir, &s.plan, true)?;
        }
    }
    Ok(())
}

fn context_matches(args: &[String], context: u32) -> bool {
    let mut ctx = None;
    let mut parallel = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--ctx-size" => {
                if ctx.is_some() { return false; }
                ctx = it.next().and_then(|v| v.parse::<u32>().ok());
                if ctx.is_none() { return false; }
            }
            "--parallel" => {
                if parallel.is_some() { return false; }
                parallel = it.next().and_then(|v| v.parse::<u32>().ok());
                if parallel.is_none() { return false; }
            }
            "-c" | "-np" | "--chat-template" | "--chat-template-file" | "--jinja" |
            "--override-kv" => return false,
            a if a.starts_with("--ctx-size=") || a.starts_with("--parallel=")
                || a.starts_with("--chat-template") || a.starts_with("--override-kv=") => return false,
            _ => {}
        }
    }
    ctx == Some(context) && parallel == Some(1)
}

fn can_enter(issued: bool, entered: bool, stopped: bool) -> bool { issued && !entered && !stopped }

/// Only an instance owner holding the F20 admission lease may construct this
/// object; keep it in that host for the lifetime of the attempt.
pub struct Launcher { root: Root, dir: PathBuf, bound: Bound, fresh: bool, child_pid: Option<u32> }
impl Launcher {
    /// Prepare a single immutable launch review after the exclusive cgroup
    /// is bound. Does not launch anything. No runtime can execute until the
    /// journal emits its durable Start intent and the host calls start.
    pub fn prepare(target: LaunchTarget, root: Root, review: Review) -> Result<Self, Error> {
        Self::prepare_inner(target, root, review, None, None, None)
    }

    /// Enforce the existing CPU host-RAM allocation as a conservative total
    /// cgroup charge ceiling. Never translate VRAM into RAM or reserve again.
    pub fn prepare_cpu(target: LaunchTarget, root: Root, review: Review,
        pending: &PendingRun<'_>, allocation: &ai_performance::planning::ActiveAllocation<'_>)
        -> Result<Self, Error> {
        if target.dir != pending.path || target.participant.fence.run != pending.plan.id() {
            return Err(Error::Invalid);
        }
        let limit = ram::approved_budget(&pending.plan, allocation)?;
        Self::prepare_inner(target, root, review, Some(limit), None, None)
    }

    /// New F24 local path: the expensive full GGUF hash is performed by
    /// the host before acquiring the scheduler mutex. The sealed pin is
    /// checked against the exact durable run and reviewed launch arguments.
    pub fn prepare_reviewed_cpu(target: LaunchTarget, root: Root, review: Review,
        pending: &PendingRun<'_>, allocation: &ai_performance::planning::ActiveAllocation<'_>,
        model: model::VerifiedModel, quality: quality::Review) -> Result<Self, Error> {
        if target.dir != pending.path || target.participant.fence.run != pending.plan.id() {
            return Err(Error::Invalid);
        }
        let limit = ram::approved_budget(&pending.plan, allocation)?;
        Self::prepare_inner(target, root, review, Some(limit), Some(model.into_record()), Some(quality))
    }

    fn prepare_inner(target: LaunchTarget, root: Root, review: Review, ram_limit: Option<u64>,
        model: Option<model::Record>, quality: Option<quality::Review>) -> Result<Self, Error> {
        review.check()?;
        trusted_tree(&target.dir, true)?;
        let s = state(&target.dir, target.participant.fence.run)?;
        let bound = s.bound.ok_or(Error::Unresolved)?;
        if bound.custody.participant != target.participant || s.fenced.is_some()
            || checked_group(&root, &bound)? != target.path
        { return Err(Error::Invalid); }
        check_group_permissions(&target.path)?;
        no_journal(&target.dir)?;
        let _lock = lock(&target.dir, true)?;
        if let Some(model) = &model {
            if !model.matches(&bound.custody.correlation, &review) { return Err(Error::Invalid); }
            model.check_file()?;
        }
        if let Some(q) = &quality {
            let c = &bound.custody.correlation;
            if model.is_none() || !q.matches(c.manifest, c.step, c.manifest.quality_corpus) {
                return Err(Error::Invalid);
            }
        }
        let plan = Plan { version: 1, bound: bound.clone(), review, ram_limit, model, quality };
        // Plan is durable before modifying the group's resource controls.
        write(&target.dir, PLAN, &plan)?;
        ram::apply(&target.dir, &target.path, &plan)?;
        Ok(Self { root, dir: target.dir, bound, fresh: true, child_pid: None })
    }
    /// Reopen solely for fencing; an old issued marker is never retried.
    fn reopen(root: Root, dir: PathBuf, bound: Bound) -> Result<Self, Error> {
        let _lock = lock(&dir, false)?;
        load(&dir, &bound)?;
        root.group(&bound.custody)?;
        Ok(Self { root, dir, bound, fresh: false, child_pid: None })
    }
    pub fn participant(&self) -> Participant { self.bound.custody.participant }

    /// Check the exact durable logical workload and reviewed runtime context
    /// before the one-shot HTTP generation. No caller-supplied digest.
    pub(crate) fn verify_workload(&self, workload: &crate::inference_probe::ReviewedWorkload)
        -> Result<(), Error> {
        let s = load(&self.dir, &self.bound)?;
        let model = s.plan.model.as_ref().ok_or(Error::Unresolved)?;
        if workload.model() != model.digest()
            || workload.digest()? != self.bound.custody.correlation.step.work
            || !context_matches(&s.plan.review.args, workload.context()) {
            return Err(Error::Invalid);
        }
        model.check_file()
    }

    /// The caller is the trusted F20 dispatcher, not a wire API. Once issued
    /// is durable, even a failed spawn consumes this generation.
    pub fn start(&mut self, intent: crate::rpc_supervisor::Intent) -> Result<Child, Error> {
        use crate::rpc_supervisor::{Intent, Role};
        if !self.fresh || !matches!(intent, Intent::Start { participant, role: Role::Coordinator }
            if participant == self.participant()) { return Err(Error::Invalid); }
        let _lock = lock(&self.dir, false)?;
        let c = state(&self.dir, self.participant().fence.run)?;
        if c.fenced.is_some() || c.absent.is_some() { return Err(Error::Unresolved); }
        let s = load(&self.dir, &self.bound)?;
        if s.issued || s.entered || s.stopped { return Err(Error::Unresolved); }
        s.plan.review.check()?;
        let path = checked_group(&self.root, &self.bound)?;
        check_group_permissions(&path)?;
        ram::verify_live(&self.dir, &path, &s.plan)?;
        if let Some(model) = &s.plan.model { model.check_file()?; }
        if populated(&small_text(&path.join("cgroup.events"), 4096)?)? {
            return Err(Error::Unresolved);
        }
        write(&self.dir, ISSUED, &Marker::for_plan(&s.plan)?)?;
        self.fresh = false;
        // The child uses a nonblocking lock. Release before spawn; a Stop
        // racing this handoff is safe because the child rereads STOPPED.
        drop(_lock);
        // The helper obtains this same lock before joining; it cannot race
        // a committed STOPPED marker, even if the parent dies before spawn.
        let child = Command::new(&s.plan.review.helper.path)
            .arg(&self.root.path).arg(&self.dir)
            .env_clear().current_dir("/")
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
            .spawn()?;
        self.child_pid = Some(child.id());
        Ok(child)
    }

    /// Same-boot bounded stop during normal F20 lifecycle. A pending
    /// helper lock or populated group is not completion.
    pub fn stop(&mut self) -> Result<Option<LocalAbsence>, Error> {
        let p = self.participant();
        let path = self.root.group(&self.bound.custody)?;
        let fence = match self.fence(p, &path) {
            Ok(fence) => fence,
            Err(Error::Busy) => return Ok(None),
            Err(error) => return Err(error),
        };
        match stop_after_fence(&self.dir, &self.root, p, fence)? {
            Stop::Pending => Ok(None),
            Stop::Absent(digest) => Ok(Some(LocalAbsence { participant: p, digest })),
        }
    }

    /// Persist the exact stop fence while serializing with pre-exec entry.
    /// No active child PID is needed; late helpers see STOPPED and exit.
    fn fence(&mut self, p: Participant, path: &Path) -> Result<[u8; 32], Error> {
        if p != self.participant() || self.root.group(&self.bound.custody)? != path {
            return Err(Error::Invalid);
        }
        let _lock = lock(&self.dir, false)?;
        let s = load(&self.dir, &self.bound)?;
        let mark = Marker::for_plan(&s.plan)?;
        if !s.stopped {
            write(&self.dir, STOPPED, &mark)?;
        } else {
            // Recover an ambiguous prior rename before returning evidence.
            File::open(self.dir.join(STOPPED))?.sync_all()?;
            File::open(&self.dir)?.sync_all()?;
        }
        hash(&("f24-local-launch-fence-v1", mark))
    }
}
impl LaunchGate for Launcher {
    fn fence_and_verify_containment(&mut self, p: Participant, path: &Path) -> Option<[u8; 32]> {
        self.fence(p, path).ok()
    }
}

impl RunStore {
    pub fn reopen_local_launcher(&self, key: &RecoveryKey, root: Root) -> Result<Launcher, Error> {
        let c = self.f24_correlation(key.reservation)?.ok_or(Error::Invalid)?;
        if !key.matches(&c) { return Err(Error::Invalid); }
        let dir = self.runs.join(component(c.id)?);
        let b = state(&dir, c.id)?.bound.ok_or(Error::Unresolved)?;
        Launcher::reopen(root, dir, b)
    }
}

/// Entry point of the dedicated, non-setuid helper. It only consumes the
/// previously committed plan. Root ownership and exact hashes are rechecked
/// in the helper. No command, identity, or runtime args are accepted on CLI.
pub fn helper_main(root_path: &Path, dir: &Path) -> Result<(), Error> {
    let root = Root::open(root_path)?;
    if euid()? != 0 || root.uid != 0 { return Err(Error::Invalid); }
    let _lock = lock(dir, false)?;
    let id = parse(dir.file_name().and_then(|n| n.to_str()).ok_or(Error::Invalid)?)?;
    let custody = state(dir, id)?;
    let b = custody.bound.ok_or(Error::Unresolved)?;
    if custody.fenced.is_some() || custody.absent.is_some() { return Err(Error::Unresolved); }
    let s = load(dir, &b)?;
    if !can_enter(s.issued, s.entered, s.stopped) { return Err(Error::Unresolved); }
    s.plan.review.check()?;
    if std::env::current_exe()?.canonicalize()? != s.plan.review.helper.path {
        return Err(Error::Invalid);
    }
    let path = checked_group(&root, &b)?;
    check_group_permissions(&path)?;
    ram::verify_live(dir, &path, &s.plan)?;
    if let Some(model) = &s.plan.model { model.check_file()?; }
    write(dir, ENTERED, &Marker::for_plan(&s.plan)?)?;
    // Move this trusted helper itself BEFORE executing any runtime code.
    // 0 is the calling process, not an arbitrary PID chosen by a client.
    OpenOptions::new().write(true).open(path.join("cgroup.procs"))?.write_all(b"0")?;
    let relative = path.strip_prefix(MOUNT).map_err(|_| Error::Invalid)?;
    let expected = format!("0::/{}", relative.to_str().ok_or(Error::Invalid)?);
    let membership = small_text(Path::new("/proc/self/cgroup"), 16 * 1024)?;
    if !membership.lines().any(|l| l == expected)
        || !populated(&small_text(&path.join("cgroup.events"), 4096)?)?
    { return Err(Error::Invalid); }
    let r = &s.plan.review;
    // The lock is CLOEXEC. At this point any successful exec is already
    // inside the group. setpriv is an independently pinned trusted binary;
    // failure is a failed launch, never proof of absence.
    let err = Command::new(&r.setpriv.path)
        .arg(format!("--reuid={}", r.uid))
        .arg(format!("--regid={}", r.gid))
        .args(["--clear-groups", "--inh-caps=-all", "--ambient-caps=-all",
            "--bounding-set=-all", "--no-new-privs", "--"])
        .arg(&r.runtime.path).args(&r.args)
        .env_clear().current_dir(&r.cwd).exec();
    Err(Error::Io(err))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn workload_context_rejects_ambiguous_or_overridden_launch_flags() {
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let mut a = args(&["--ctx-size","2048","--parallel","1"]);
        assert!(context_matches(&a,2048));
        assert!(!context_matches(&a,4096));
        a.extend(args(&["--ctx-size","4096"]));
        assert!(!context_matches(&a,2048));
        assert!(!context_matches(&args(&["--ctx-size","2048","--parallel","2"]),2048));
        assert!(!context_matches(&args(&["--ctx-size","2048","--parallel","1","--chat-template","x"]),2048));
    }
    #[test]
    fn one_shot_launch_gate_rejects_late_or_replayed_entry() {
        for issued in [false, true] {
            for entered in [false, true] {
                for stopped in [false, true] {
                    assert_eq!(issued && !entered && !stopped,
                        can_enter(issued, entered, stopped));
                }
            }
        }
        // The production helper uses the same predicate. No root or cgroup
        // effects are exercised by the metadata-only tests.
        assert!(!Review {
            helper: Executable { path: "/helper".into(), sha256: [1; 32] },
            setpriv: Executable { path: "/setpriv".into(), sha256: [2; 32] },
            runtime: Executable { path: "/runtime".into(), sha256: [3; 32] },
            cwd: "/".into(), args: vec![], uid: 0, gid: 1, review: [4; 32],
        }.shape());
    }
}
