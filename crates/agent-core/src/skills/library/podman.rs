//! Opt-in Linux rootless Podman backend. Requires a dedicated, audited host
//! account, trusted local images and engine configuration. Containers share the
//! host kernel; this is not a VM or proof against kernel vulnerabilities.
//! No fallback to host execution, image pulls, mounts or remote engines.
use super::{
    Library, Result, Selection, package_io,
    script_journal::{Completed, Journal, JournalError, Outcome, Report, Stop},
    scripts::{Limits, OwnedExecution, Plan},
    store::Version,
};
use crate::skills::{Activation, Error, studio::ResourceKind};
use ai_domain::RunId;
use ai_tool_broker::{Approval, Policy, Scope};
use sha2::{Digest, Sha256};
use std::{
    io::Read,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
    sync::watch,
    time::timeout,
};

const CONTROL_LIMIT: usize = 256 * 1024;
const ENGINE_LIMIT: u64 = 256 * 1024 * 1024;
const CONTROL_TIMEOUT: Duration = Duration::from_secs(8);
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(3);
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Python,
    Shell,
}
impl Language {
    fn profile(self) -> &'static str {
        match self {
            Self::Python => "podman-python-v1",
            Self::Shell => "podman-sh-v1",
        }
    }
    fn suffix(self) -> &'static str {
        match self {
            Self::Python => ".py",
            Self::Shell => ".sh",
        }
    }
    fn entrypoint(self) -> &'static str {
        match self {
            Self::Python => "/usr/bin/python3",
            Self::Shell => "/bin/sh",
        }
    }
    fn prefix(self) -> &'static [&'static str] {
        match self {
            Self::Python => &["-I", "-S", "-B", "-"],
            Self::Shell => &["-s", "--"],
        }
    }
}
fn hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut result = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        result.push(char::from(HEX[usize::from(byte >> 4)]));
        result.push(char::from(HEX[usize::from(byte & 15)]));
    }
    result
}
fn id_ok(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}
fn field(h: &mut Sha256, bytes: &[u8]) {
    h.update((bytes.len() as u64).to_le_bytes());
    h.update(bytes);
}
fn engine_hash(path: &Path) -> Result<[u8; 32]> {
    if !path.is_absolute() {
        return Err(Error::Invalid);
    }
    let parent = path.parent().ok_or(Error::Invalid)?;
    package_io::ancestors(parent).map_err(|_| Error::Unavailable)?;
    let meta = std::fs::symlink_metadata(path).map_err(|_| Error::Unavailable)?;
    if !meta.is_file() || meta.file_type().is_symlink() || meta.len() > ENGINE_LIMIT {
        return Err(Error::Unavailable);
    }
    let mut file = std::fs::File::open(path)
        .map_err(|_| Error::Unavailable)?
        .take(ENGINE_LIMIT + 1);
    let mut hash = Sha256::new();
    let mut bytes = [0; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = file.read(&mut bytes).map_err(|_| Error::Unavailable)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > ENGINE_LIMIT {
            return Err(Error::Limit);
        }
        hash.update(&bytes[..n]);
    }
    if total != meta.len() {
        return Err(Error::Stale);
    }
    Ok(hash.finalize().into())
}
fn private_dir(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if !path.is_absolute() || path.to_str().is_none() {
        return Err(Error::Invalid);
    }
    package_io::ancestors(path).map_err(|_| Error::Unavailable)?;
    if std::fs::metadata(path)
        .map_err(|_| Error::Unavailable)?
        .permissions()
        .mode()
        & 0o077
        != 0
    {
        return Err(Error::Unavailable);
    }
    Ok(())
}
/// Configuration epoch must cover engine dependencies, storage, OCI runtime,
/// seccomp, hooks, default mounts and the trusted image provenance. Host must
/// exclude hostile writers to these inputs; a digest alone is not attestation.
pub struct Config {
    pub executable: PathBuf,
    pub executable_sha256: [u8; 32],
    pub home: PathBuf,
    pub runtime_dir: PathBuf,
    pub image_id: String,
    pub language: Language,
    pub configuration_epoch: [u8; 32],
}
pub struct Sandbox {
    config: Config,
    binding: [u8; 32],
}
impl Sandbox {
    pub fn new(config: Config) -> Result<Self> {
        if config.configuration_epoch == [0; 32] || !id_ok(&config.image_id) {
            return Err(Error::Invalid);
        }
        private_dir(&config.home)?;
        private_dir(&config.runtime_dir)?;
        if engine_hash(&config.executable)? != config.executable_sha256 {
            return Err(Error::Stale);
        }
        let mut h = Sha256::new();
        field(&mut h, b"rust-ai-rootless-podman-v1;network-none;no-mounts;readonly;no-new-privs;cap-none;128m;1cpu;32pids");
        field(
            &mut h,
            config.executable.to_str().ok_or(Error::Invalid)?.as_bytes(),
        );
        field(&mut h, &config.executable_sha256);
        field(
            &mut h,
            config.home.to_str().ok_or(Error::Invalid)?.as_bytes(),
        );
        field(
            &mut h,
            config
                .runtime_dir
                .to_str()
                .ok_or(Error::Invalid)?
                .as_bytes(),
        );
        field(&mut h, config.image_id.as_bytes());
        field(&mut h, config.language.profile().as_bytes());
        field(&mut h, &config.configuration_epoch);
        Ok(Self {
            config,
            binding: h.finalize().into(),
        })
    }
    pub fn binding(&self) -> [u8; 32] {
        self.binding
    }
    fn command(&self, args: &[String]) -> Command {
        let mut cmd = Command::new(&self.config.executable);
        cmd.arg("--remote=false")
            .args(args)
            .env_clear()
            .env("HOME", &self.config.home)
            .env("XDG_RUNTIME_DIR", &self.config.runtime_dir)
            .env("PATH", "/usr/bin:/bin")
            .current_dir(&self.config.home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        cmd
    }
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &self,
        library: &Library,
        scope: &Scope,
        selection: &Selection,
        path: &str,
        args: Vec<String>,
        run: RunId,
        attempt: u64,
        limits: Limits,
    ) -> Result<Plan> {
        if !path.starts_with("scripts/") || !path.ends_with(self.config.language.suffix()) {
            return Err(Error::Unavailable);
        }
        let entry = library.selected(scope, selection, Activation::Manual)?;
        if !entry
            .review
            .resources
            .iter()
            .any(|r| r.path == path && r.kind == ResourceKind::Script)
        {
            return Err(Error::Unavailable);
        }
        // Arguments are literal but appear in the Podman process argv; do not
        // supply credentials or secrets. No expansion or host shell.
        Plan::prepare(
            library,
            scope,
            selection,
            path,
            self.config.language.profile(),
            self.binding,
            args,
            run,
            attempt,
            limits,
        )
    }
    fn create_args(&self, name: &str, job: &OwnedExecution) -> Vec<String> {
        let seconds = job.limits.timeout_ms.div_ceil(1000).max(1);
        let mut args: Vec<String> = [
            "create",
            "--pull=never",
            "--network=none",
            "--read-only",
            "--read-only-tmpfs=false",
            "--cap-drop=ALL",
            "--security-opt=no-new-privileges",
            "--user=65534:65534",
            "--pid=private",
            "--ipc=private",
            "--uts=private",
            "--cgroupns=private",
            "--memory=128m",
            "--memory-swap=128m",
            "--cpus=1",
            "--pids-limit=32",
            "--ulimit=nofile=64:64",
            "--ulimit=core=0:0",
            "--image-volume=ignore",
            "--http-proxy=false",
            "--env-host=false",
            "--no-healthcheck",
            "--systemd=false",
            "--restart=no",
            "--log-driver=none",
            "--interactive",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        args.extend([
            format!("--timeout={seconds}"),
            format!("--name={name}"),
            format!("--label=rust-ai.skill-attempt={name}"),
            format!("--entrypoint={}", self.config.language.entrypoint()),
            self.config.image_id.clone(),
        ]);
        args.extend(
            self.config
                .language
                .prefix()
                .iter()
                .map(|s| (*s).to_owned()),
        );
        args.extend(job.args.iter().cloned());
        args
    }
    async fn control(&self, args: &[String], duration: Duration) -> Result<Captured> {
        let (_tx, rx) = watch::channel(None);
        timeout(duration, pump(self.command(args), &[], CONTROL_LIMIT, rx))
            .await
            .map_err(|_| Error::Unavailable)?
    }
    async fn ready(&self) -> Result<()> {
        if engine_hash(&self.config.executable)? != self.config.executable_sha256 {
            return Err(Error::Stale);
        }
        private_dir(&self.config.home)?;
        private_dir(&self.config.runtime_dir)?;
        let result = self
            .control(&strings(&["info", "--format", "json"]), CONTROL_TIMEOUT)
            .await?;
        if result.outcome != Outcome::Exited(0) || !result.reaped {
            return Err(Error::Unavailable);
        }
        let value: serde_json::Value =
            serde_json::from_slice(&result.stdout).map_err(|_| Error::Integrity)?;
        if !valid_host(&value) {
            return Err(Error::Unavailable);
        }
        Ok(())
    }
    async fn cleanup(&self, id: &str) -> bool {
        if !id_ok(id)
            || engine_hash(&self.config.executable).ok() != Some(self.config.executable_sha256)
        {
            return false;
        }
        let result = self
            .control(
                &strings(&["rm", "--force", "--time=0", "--volumes", id]),
                CLEANUP_TIMEOUT,
            )
            .await;
        if !matches!(result, Ok(r) if r.reaped && r.outcome == Outcome::Exited(0)) {
            return false;
        }
        matches!(self.control(&strings(&["container", "exists", id]), CLEANUP_TIMEOUT).await,
            Ok(r) if r.reaped && r.outcome == Outcome::Exited(1))
    }
    async fn execute(
        &self,
        scope: Scope,
        job: OwnedExecution,
        stop: watch::Receiver<Option<Stop>>,
    ) -> Result<Report> {
        if job.executor_binding != self.binding
            || job.interpreter_profile != self.config.language.profile()
            || !job.path.ends_with(self.config.language.suffix())
        {
            return Err(Error::Unavailable);
        }
        self.ready().await?;
        if stop.borrow().is_some() {
            return Ok(empty(stopped(&stop), true));
        }
        let name = attempt_name(&scope, &job.run, job.attempt, &self.binding);
        // create has no execution side effects, but interruption can leave an
        // orphan container. Do not remove by name on an uncertain create.
        let created = pump(
            self.command(&self.create_args(&name, &job)),
            &[],
            CONTROL_LIMIT,
            stop.clone(),
        )
        .await?;
        if created.outcome != Outcome::Exited(0) || !created.reaped {
            return Err(Error::Unavailable);
        }
        let id = std::str::from_utf8(&created.stdout)
            .map_err(|_| Error::Integrity)?
            .trim();
        if !id_ok(id) {
            return Err(Error::Integrity);
        }
        let id = id.to_owned();
        // Inspect before delivering script bytes. In particular refuse any
        // mounts introduced by the engine's default configuration.
        let inspected = self
            .control(&strings(&["container", "inspect", &id]), CONTROL_TIMEOUT)
            .await;
        let safe = match inspected {
            Ok(r) if r.reaped && r.outcome == Outcome::Exited(0) => {
                serde_json::from_slice::<serde_json::Value>(&r.stdout)
                    .ok()
                    .is_some_and(|v| valid_container(&v, &id, &self.config.image_id, &name))
            }
            _ => false,
        };
        if !safe || stop.borrow().is_some() {
            let reaped = self.cleanup(&id).await;
            return Ok(empty(
                if safe {
                    stopped(&stop)
                } else {
                    Outcome::Failed
                },
                reaped,
            ));
        }
        let execution = pump(
            self.command(&strings(&["start", "--attach", "--interactive", &id])),
            &job.script,
            job.limits.output_bytes,
            stop.clone(),
        )
        .await;
        let reaped = self.cleanup(&id).await;
        match execution {
            Ok(r) => Ok(Report {
                outcome: r.outcome,
                process_tree_reaped: r.reaped && reaped,
                stdout: r.stdout,
                stderr: r.stderr,
            }),
            Err(_) => Ok(empty(Outcome::Failed, false)),
        }
    }
    /// Real external executor, still behind explicit approval, live policy and
    /// the durable one-shot Journal claim. Never falls back to native shell.
    #[allow(clippy::too_many_arguments)]
    pub async fn run(
        &self,
        journal: &Journal<'_>,
        plan: Plan,
        expected: Version,
        member: impl Fn(&Scope) -> bool,
        policy: &Policy,
        approval: Approval,
        now: impl Fn() -> u64,
        live: impl Fn() -> bool,
    ) -> std::result::Result<Completed, JournalError> {
        let scope = plan.request().scope.clone();
        journal
            .execute(
                plan,
                expected,
                member,
                self.binding,
                policy,
                approval,
                now,
                live,
                |job, stop| self.execute(scope, job, stop),
            )
            .await
    }
}
fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|s| (*s).to_owned()).collect()
}
fn valid_host(value: &serde_json::Value) -> bool {
    let host = &value["host"];
    host["os"].as_str() == Some("linux")
        && host["cgroupVersion"].as_str() == Some("v2")
        && host["serviceIsRemote"].as_bool() == Some(false)
        && host["security"]["rootless"].as_bool() == Some(true)
        && host["security"]["seccompEnabled"].as_bool() == Some(true)
}
fn valid_container(value: &serde_json::Value, id: &str, image: &str, name: &str) -> bool {
    let Some(rows) = value.as_array() else {
        return false;
    };
    if rows.len() != 1 {
        return false;
    }
    let row = &rows[0];
    let config = &row["Config"];
    let host = &row["HostConfig"];
    row["Id"].as_str() == Some(id)
        && row["Image"]
            .as_str()
            .is_some_and(|i| i == image || i.strip_prefix("sha256:") == Some(image))
        && row["Mounts"].as_array().is_some_and(Vec::is_empty)
        && config["Labels"]["rust-ai.skill-attempt"].as_str() == Some(name)
        && config["User"].as_str() == Some("65534:65534")
        && host["Privileged"].as_bool() == Some(false)
        && host["ReadonlyRootfs"].as_bool() == Some(true)
        && host["NetworkMode"].as_str() == Some("none")
        && host["Memory"].as_u64() == Some(134217728)
        && host["PidsLimit"].as_u64() == Some(32)
        && row["State"]["Running"].as_bool() == Some(false)
}
/// Stable lookup for manual reconciliation after crash. Never use as an
/// authority token or delete a name without inspecting its label and ID.
pub fn attempt_name(scope: &Scope, run: &RunId, attempt: u64, binding: &[u8; 32]) -> String {
    let mut h = Sha256::new();
    field(&mut h, b"rust-ai-podman-attempt-v1");
    field(&mut h, scope.owner.as_str().as_bytes());
    field(&mut h, scope.workspace.as_str().as_bytes());
    field(
        &mut h,
        scope
            .project
            .as_ref()
            .map(|p| p.as_str())
            .unwrap_or("")
            .as_bytes(),
    );
    field(
        &mut h,
        scope
            .conversation
            .as_ref()
            .map(|c| c.as_str())
            .unwrap_or("")
            .as_bytes(),
    );
    field(&mut h, run.as_str().as_bytes());
    field(&mut h, &attempt.to_le_bytes());
    field(&mut h, binding);
    format!("rust-ai-skill-{}", hex(&h.finalize()))
}
fn stopped(stop: &watch::Receiver<Option<Stop>>) -> Outcome {
    match *stop.borrow() {
        Some(Stop::Timeout) => Outcome::TimedOut,
        _ => Outcome::Cancelled,
    }
}
fn empty(outcome: Outcome, reaped: bool) -> Report {
    Report {
        outcome,
        process_tree_reaped: reaped,
        stdout: Vec::new(),
        stderr: Vec::new(),
    }
}
struct Captured {
    outcome: Outcome,
    reaped: bool,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}
fn append(target: &mut Vec<u8>, other: usize, data: &[u8], limit: usize) -> bool {
    let remaining = limit.saturating_sub(target.len().saturating_add(other));
    target.extend_from_slice(&data[..data.len().min(remaining)]);
    data.len() <= remaining
}
/// Bound combined output and stream input concurrently. On cancellation kill
/// the CLI, then the caller separately removes and verifies the container.
async fn pump(
    mut cmd: Command,
    input: &[u8],
    limit: usize,
    mut stop: watch::Receiver<Option<Stop>>,
) -> Result<Captured> {
    if stop.borrow().is_some() {
        return Ok(Captured {
            outcome: stopped(&stop),
            reaped: true,
            stdout: Vec::new(),
            stderr: Vec::new(),
        });
    }
    let mut child = cmd.spawn().map_err(|_| Error::Unavailable)?;
    let mut stdin = child.stdin.take().ok_or(Error::Integrity)?;
    let mut stdout = child.stdout.take().ok_or(Error::Integrity)?;
    let mut stderr = child.stderr.take().ok_or(Error::Integrity)?;
    let writing = async move {
        stdin.write_all(input).await?;
        stdin.shutdown().await
    };
    tokio::pin!(writing);
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let (mut ob, mut eb) = ([0; 8192], [0; 8192]);
    let (mut oe, mut ee, mut written) = (false, false, false);
    let mut status: Option<std::process::ExitStatus> = None;
    let outcome = loop {
        if oe && ee && status.is_some() && written {
            break match status.as_ref().and_then(std::process::ExitStatus::code) {
                Some(code) => Outcome::Exited(code),
                None => Outcome::Failed,
            };
        }
        tokio::select! {
            biased;
            _ = stop.changed() => break stopped(&stop),
            result = &mut writing, if !written => {
                written = true;
                if result.is_err() { break Outcome::Failed; }
            },
            result = child.wait(), if status.is_none() => match result { Ok(s) => status = Some(s), Err(_) => break Outcome::Failed },
            result = stdout.read(&mut ob), if !oe => match result {
                Ok(0) => oe = true,
                Ok(n) => if !append(&mut out, err.len(), &ob[..n], limit) { break Outcome::OutputLimit; },
                Err(_) => break Outcome::Failed,
            },
            result = stderr.read(&mut eb), if !ee => match result {
                Ok(0) => ee = true,
                Ok(n) => if !append(&mut err, out.len(), &eb[..n], limit) { break Outcome::OutputLimit; },
                Err(_) => break Outcome::Failed,
            },
        }
    };
    drop(stdout);
    drop(stderr);
    if status.is_none() {
        let _ = child.start_kill();
        if let Ok(Ok(s)) = timeout(Duration::from_secs(1), child.wait()).await {
            status = Some(s);
        }
    }
    Ok(Captured {
        outcome,
        reaped: status.is_some(),
        stdout: out,
        stderr: err,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn host_admission_requires_local_rootless_seccomp_cgroups() {
        let good = serde_json::json!({"host":{"os":"linux","cgroupVersion":"v2","serviceIsRemote":false,"security":{"rootless":true,"seccompEnabled":true}}});
        assert!(valid_host(&good));
        for key in ["rootless", "seccompEnabled"] {
            let mut bad = good.clone();
            bad["host"]["security"][key] = false.into();
            assert!(!valid_host(&bad));
        }
        let mut bad = good.clone();
        bad["host"]["serviceIsRemote"] = true.into();
        assert!(!valid_host(&bad));
        let mut bad = good;
        bad["host"]["cgroupVersion"] = "v1".into();
        assert!(!valid_host(&bad));
    }
    #[test]
    fn inspect_requires_no_mounts_and_exact_identity_limits() {
        let good = serde_json::json!([{"Id":"id","Image":"image","Mounts":[],"Config":{"User":"65534:65534","Labels":{"rust-ai.skill-attempt":"name"}},"HostConfig":{"Privileged":false,"ReadonlyRootfs":true,"NetworkMode":"none","Memory":134217728,"PidsLimit":32},"State":{"Running":false}}]);
        assert!(valid_container(&good, "id", "image", "name"));
        assert!(!valid_container(&good, "id", "image", "other"));
        let mut bad = good.clone();
        bad[0]["Mounts"] = serde_json::json!([{"Source":"/host"}]);
        assert!(!valid_container(&bad, "id", "image", "name"));
        let mut bad = good.clone();
        bad[0]["HostConfig"]["NetworkMode"] = "host".into();
        assert!(!valid_container(&bad, "id", "image", "name"));
        let mut bad = good;
        bad[0]["HostConfig"]["PidsLimit"] = 0.into();
        assert!(!valid_container(&bad, "id", "image", "name"));
    }
    #[test]
    fn output_cap_is_combined_and_id_is_strict() {
        let mut bytes = Vec::new();
        assert!(!append(&mut bytes, 2, b"abcd", 4));
        assert_eq!(bytes, b"ab");
        assert!(id_ok(&"a".repeat(64)));
        assert!(!id_ok("latest"));
        assert!(!id_ok(&"A".repeat(64)));
    }
}
