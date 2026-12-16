//! Local llama-probe consumer. Trusted pre-provisioned binaries/GGUF only.
//! No shell, inherited cloud credentials, tool calls, remote endpoints, or
//! automatic retry after any ambiguous process/output/commit result.
use super::fence_evidence::{self, Backend};
use super::sealed_result::{KeySpec, Vault};
use super::service_control::{self, Session, Signals, Stage, Stop};
use super::{
    File, Path, Read, Result, Root, Scope, digest, directory, error, message_store, output,
    private_file, sealed_message_store,
};
use crate::scheduler::control::{ClaimRequest, ClockSample, CostEvidence, Effect, LiveEvidence};
use crate::scheduler::durable::{
    CheckpointStore, DurableScheduler,
    dispatch::{Execution, Executor, Grant, JobBinding, Step, inspect_binding},
    local_setup,
    messages::ResolvedMessage,
    sqlite::SqliteCheckpointStore,
    worker_protocol::{WorkerEvent, WorkerJournal, WorkerRun},
};
use ai_tool_broker::{Decision, Policy, Request, Rule};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::Connection;
use std::sync::{Arc, atomic::AtomicBool};
use std::{
    io::Write,
    path::PathBuf,
    process::Stdio,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
};
use zeroize::Zeroizing;
const CONTROLLED_RUNTIME_MS: u64 = 900_000;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ControlledProfile {
    due_ms: u64,
    grant: String,
    worker_key: KeySpec,
}
fn exact_allow(r: &Request) -> Policy {
    Policy::new(vec![Rule {
        scope: r.scope.clone(),
        action: r.action,
        decision: Decision::Allow,
        fingerprint: Some(r.fingerprint),
    }])
}
fn live() -> LiveEvidence {
    LiveEvidence {
        account_valid: true,
        broker_valid: true,
        cost: CostEvidence::LocalNoExtra,
        effect: Effect::ModelOnly,
        interactive_waiting: false,
    }
}
struct LocalClock {
    session: String,
    start: std::time::Instant,
}
impl LocalClock {
    fn sample(&self) -> Result<ClockSample> {
        Ok(ClockSample {
            session: self.session.clone(),
            monotonic_ms: u64::try_from(self.start.elapsed().as_millis())?,
            wall_ms: now()?,
        })
    }
}
trait Progress {
    fn enabled(&self) -> bool;
    async fn beat(&mut self) -> Result<()>;
}
struct NoProgress;
impl Progress for NoProgress {
    fn enabled(&self) -> bool {
        false
    }
    async fn beat(&mut self) -> Result<()> {
        Ok(())
    }
}
struct ControlledProgress<'a, 'j, S> {
    q: &'a mut DurableScheduler<S>,
    run: &'a mut WorkerRun<'j>,
    scope: &'a Scope,
    clock: &'a LocalClock,
}
impl<S: CheckpointStore> Progress for ControlledProgress<'_, '_, S> {
    fn enabled(&self) -> bool {
        true
    }
    async fn beat(&mut self) -> Result<()> {
        let clock = self.clock.sample()?;
        let req = self
            .q
            .worker_local_liveness_request(self.scope, self.run, &clock, live())
            .map_err(error)?;
        self.q
            .worker_local_liveness(
                self.scope,
                self.run,
                &clock,
                live(),
                &exact_allow(&req),
                None,
            )
            .await
            .map_err(error)
    }
}
const MAX_OUTPUT: u64 = 1024 * 1024;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    job: String,
    binding_sha256: String,
    valid_until_ms: u64,
    model_ref: String,
    probe: PathBuf,
    probe_sha256: String,
    server: PathBuf,
    server_sha256: String,
    model: PathBuf,
    model_sha256: String,
    runtime_dir: PathBuf,
    backend: String,
    port: u16,
    context: u32,
    max_output: u32,
    threads: u32,
    gpu_layers: u32,
    startup_seconds: u64,
    generation_seconds: u64,
    max_runs: u32,
    #[serde(default)]
    control_dir: Option<PathBuf>,
    #[serde(default)]
    controlled: Option<ControlledProfile>,
    #[serde(default)]
    result_key: Option<KeySpec>,
    #[serde(default)]
    message_key: Option<KeySpec>,
    #[serde(default)]
    approval_key: Option<KeySpec>,
    #[cfg(target_os = "linux")]
    #[serde(default)]
    cgroup_parent: Option<PathBuf>,
    #[cfg(windows)]
    #[serde(default)]
    windows_job: bool,
    #[cfg(windows)]
    #[serde(default)]
    windows_notice: Option<super::windows_notice::NoticeConfig>,
    #[cfg(target_os = "linux")]
    #[serde(default)]
    linux_notice: Option<super::linux_notice::NoticeConfig>,
}
fn now() -> Result<u64> {
    Ok(u64::try_from(
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis(),
    )?)
}
fn hash(raw: &[u8]) -> String {
    format!("{:x}", Sha256::digest(raw))
}
fn read_config(p: &Path, expected: Option<&str>) -> Result<(Config, String)> {
    directory(
        p.parent()
            .filter(|x| !x.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )?;
    let m = private_file(p)?;
    if m.len() == 0 || m.len() > 16384 {
        return Err("config size".into());
    }
    let mut b = Vec::new();
    File::open(p)?.take(16385).read_to_end(&mut b)?;
    let sha = hash(&b);
    if b.len() as u64 != m.len() || expected.is_some_and(|expected| sha != expected) {
        return Err("config changed".into());
    }
    let c: Config = serde_json::from_slice(&b)?;
    for h in [
        &c.binding_sha256,
        &c.probe_sha256,
        &c.server_sha256,
        &c.model_sha256,
    ] {
        digest(h)?;
    }
    if c.model_ref.trim().is_empty()
        || c.model_ref.len() > 256
        || c.model_ref.chars().any(char::is_control)
        || !matches!(c.backend.as_str(), "cpu" | "cuda")
        || c.port < 1024
        || !(128..=131072).contains(&c.context)
        || c.max_output == 0
        || c.max_output >= c.context
        || c.max_output > 8192
        || !(1..=256).contains(&c.threads)
        || c.gpu_layers > 1024
        || (c.backend == "cpu" && c.gpu_layers != 0)
        || (c.backend == "cuda" && c.gpu_layers == 0)
        || !(1..=1800).contains(&c.startup_seconds)
        || !(1..=1800).contains(&c.generation_seconds)
        || !(1..=32).contains(&c.max_runs)
    {
        return Err("invalid runtime profile".into());
    }
    if let Some(key) = &c.message_key {
        if c.result_key.as_ref().is_none_or(|r| r.sha256 == key.sha256) {
            return Err("sealed prompts require a distinct sealed result key".into());
        }
    }
    if let Some(key) = &c.approval_key {
        digest(&key.sha256)?;
        if [&c.message_key, &c.result_key]
            .into_iter()
            .flatten()
            .any(|k| k.sha256 == key.sha256)
        {
            return Err("approval key must be separate".into());
        }
    }
    if let Some(profile) = &c.controlled {
        digest(&profile.worker_key.sha256)?;
        if profile.grant.is_empty()
            || profile.due_ms >= c.valid_until_ms
            || c.max_runs != 1
            || c.message_key.is_none()
            || c.result_key.is_none()
            || c.approval_key.is_none()
            || [&c.message_key, &c.result_key, &c.approval_key]
                .into_iter()
                .flatten()
                .any(|k| k.sha256 == profile.worker_key.sha256)
        {
            return Err(
                "controlled profile requires separate sealed keys, exact grant and one run".into(),
            );
        }
        #[cfg(target_os = "linux")]
        if c.cgroup_parent.is_none() {
            return Err("controlled execution requires delegated cgroup".into());
        }
        #[cfg(windows)]
        if !c.windows_job {
            return Err("controlled execution requires Job Object".into());
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        return Err("controlled local runtime unsupported".into());
        #[cfg(windows)]
        if c.windows_notice.is_some() {
            return Err("controlled notice delivery not integrated".into());
        }
        #[cfg(target_os = "linux")]
        if c.linux_notice.is_some() {
            return Err("controlled notice delivery not integrated".into());
        }
    }
    Ok((c, sha))
}
async fn inspect_profile<S: CheckpointStore>(
    store: S,
    scope: &Scope,
    c: &Config,
) -> Result<JobBinding> {
    if let Some(p) = &c.controlled {
        let b = local_setup::inspect(store, scope, &c.job, p.due_ms, &p.grant, c.valid_until_ms)
            .await
            .map_err(error)?;
        let cap = u64::from(c.context) + u64::from(c.max_output);
        if cap > b.max_tokens || b.max_runtime_ms > CONTROLLED_RUNTIME_MS {
            return Err("controlled local reservation/runtime exceeds limits".into());
        }
        Ok(b)
    } else {
        inspect_binding(store, scope, &c.job).await.map_err(error)
    }
}
fn validate_binding(c: &Config, b: &JobBinding, at: u64) -> Result<()> {
    let required = (c.startup_seconds + c.generation_seconds + 5) * 1000;
    if b.job != c.job
        || b.sha256 != c.binding_sha256
        || b.model != c.model_ref
        || c.valid_until_ms <= at
        || c.valid_until_ms > b.expires_ms
        || c.valid_until_ms - at > 86_400_000
        || u64::from(c.context) > b.max_tokens
        || required > b.max_runtime_ms
        || required > c.valid_until_ms - at
    {
        return Err("approved configuration mismatch".into());
    }
    Ok(())
}
pub(super) async fn review(root: &Root, scope: &Scope, path: &Path) -> Result<()> {
    let (c, sha) = read_config(path, None)?;
    let mut conn = root.connect(false, true).await?;
    let store = SqliteCheckpointStore::open(&mut conn)
        .await
        .map_err(error)?;
    let binding = inspect_profile(store, scope, &c).await?;
    validate_binding(&c, &binding, now()?)?;
    output(
        &serde_json::json!({"config_sha256":sha,"binding":binding,"model_sha256":c.model_sha256,
        "backend":c.backend,"max_runs":c.max_runs,"valid_until_ms":c.valid_until_ms,
        "runtime_files_verified":false,"sealed_results_requested":c.result_key.is_some(),"sealed_messages_requested":c.message_key.is_some(),"approval_key_requested":c.approval_key.is_some(),"controlled":c.controlled.is_some(),"authorization":"operator_review_only"}),
    )?;
    conn.close().await?;
    Ok(())
}
pub(super) async fn issue_approval(
    root: &Root,
    scope: &Scope,
    messages: &Path,
    results: &Path,
    path: &Path,
    sha: &str,
) -> Result<()> {
    let (c, _) = read_config(path, Some(sha))?;
    let key = c.approval_key.as_ref().ok_or("approval key required")?;
    let mut conn = root.connect(false, true).await?;
    let store = SqliteCheckpointStore::open(&mut conn)
        .await
        .map_err(error)?;
    let b = inspect_profile(store, scope, &c).await?;
    let at = now()?;
    validate_binding(&c, &b, at)?;
    conn.close().await?;
    super::local_approval::issue(
        root,
        scope,
        key,
        sha,
        &c.binding_sha256,
        messages,
        results,
        c.valid_until_ms,
        c.max_runs,
        at,
    )
}
fn verify_file(p: &Path, expected: &str) -> Result<PathBuf> {
    // Existing probe only trusts canonical pre-provisioned files; no symlink
    // or reparse traversal. These checks do not prove protection against a
    // hostile local writer changing a binary after review.
    let p = std::path::absolute(p)?;
    let parent = p.parent().ok_or("invalid path")?;
    let parent = directory(parent)?;
    let p = parent.join(p.file_name().ok_or("invalid filename")?);
    let meta = private_file(&p)?;
    if meta.len() == 0 {
        return Err("empty runtime input".into());
    }
    let mut f = File::open(&p)?;
    let mut h = Sha256::new();
    let mut b = [0_u8; 65536];
    let mut bytes = 0u64;
    loop {
        let n = f.read(&mut b)?;
        if n == 0 {
            break;
        }
        bytes = bytes.checked_add(n as u64).ok_or("size")?;
        if bytes > meta.len() {
            return Err("runtime input changed".into());
        }
        h.update(&b[..n]);
    }
    if bytes != meta.len() || format!("{:x}", h.finalize()) != expected {
        return Err("runtime input changed".into());
    }
    Ok(p)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, tag = "type", rename_all = "snake_case")]
enum Event {
    Text { content: String },
    Finish { reason: String },
    Usage { usage: Usage },
    Done,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Usage {
    prompt_tokens: Option<u64>,
    completion_tokens: Option<u64>,
    total_tokens: Option<u64>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ResultRecord {
    pub(super) lease: crate::scheduler::Lease,
    pub(super) revision: [u8; 32],
    pub(super) text: String,
    pub(super) prompt_tokens: u64,
    pub(super) completion_tokens: u64,
    pub(super) total_tokens: u64,
    pub(super) finish: String,
}
pub(super) fn result_id(
    binding: &str,
    lease: &crate::scheduler::Lease,
    revision: [u8; 32],
) -> Result<String> {
    Ok(hash(&serde_json::to_vec(&(
        "rustollama-local-result-v1",
        binding,
        lease,
        revision,
    ))?))
}
fn decode(
    raw: &[u8],
    message: &ResolvedMessage,
    budget: u64,
    max_output: u64,
) -> Result<ResultRecord> {
    if raw.len() as u64 > MAX_OUTPUT {
        return Err("output cap".into());
    }
    let mut text = String::new();
    let mut finish = None;
    let mut usage = None;
    let mut done = false;
    for line in raw.split(|b| *b == b'\n').filter(|l| !l.is_empty()) {
        if done {
            return Err("trailing events".into());
        }
        match serde_json::from_slice::<Event>(line)? {
            Event::Text { content } if finish.is_none() => text.push_str(&content),
            Event::Finish { reason }
                if finish.is_none() && matches!(reason.as_str(), "stop" | "length") =>
            {
                finish = Some(reason)
            }
            Event::Usage { usage: u } if usage.is_none() => usage = Some(u),
            Event::Done if finish.is_some() => done = true,
            _ => return Err("invalid event sequence".into()),
        }
    }
    let finish = finish.ok_or("missing finish")?;
    let u = usage.ok_or("missing usage")?;
    let (Some(p), Some(c), Some(t)) = (u.prompt_tokens, u.completion_tokens, u.total_tokens) else {
        return Err("missing usage".into());
    };
    if !done || p.checked_add(c) != Some(t) || t > budget || c > max_output {
        return Err("invalid usage or incomplete output".into());
    }
    Ok(ResultRecord {
        lease: message.lease.clone(),
        revision: message.revision,
        text,
        prompt_tokens: p,
        completion_tokens: c,
        total_tokens: t,
        finish,
    })
}
struct Local {
    c: Config,
    probe: PathBuf,
    server: PathBuf,
    model: PathBuf,
    dir: PathBuf,
    results: PathBuf,
    control: Option<Arc<Session>>,
    signal: Arc<AtomicBool>,
    step_at: u64,
    vault: Option<Vault>,
    scheduler_root: PathBuf,
    #[cfg(target_os = "linux")]
    fence: Option<super::linux_fence::Parent>,
}
impl Local {
    fn publish(&self, r: &ResultRecord) -> Result<()> {
        let id = result_id(&self.c.binding_sha256, &r.lease, r.revision)?;
        super::local_recovery::guard_result(&self.scheduler_root, &id)?;
        let vault = self.vault.as_ref().ok_or("legacy result vault required")?;
        if !vault.accepts_worker(&r.lease.worker) {
            return Err("result worker mode mismatch".into());
        }
        let raw = Zeroizing::new(serde_json::to_vec(r)?);
        if raw.len() as u64 > MAX_OUTPUT * 6 {
            return Err("result cap".into());
        }
        let mut count = 0;
        for f in std::fs::read_dir(&self.results)? {
            let f = f?;
            private_file(&f.path())?;
            if f.file_name() == "scheduler-editor.lock" || f.file_name() == "result-vault.v1" {
                continue;
            }
            count += 1;
            if count >= 512 {
                return Err("result capacity".into());
            }
        }
        let material = vault.encode(&id, &raw)?;
        let mut t = tempfile::NamedTempFile::new_in(&self.results)?;
        t.write_all(&material)?;
        t.as_file().sync_all()?;
        t.persist_noclobber(self.results.join(vault.filename(&id)))
            .map_err(|_| "result exists or publication failed")?;
        #[cfg(unix)]
        File::open(&self.results)?.sync_all()?;
        Ok(())
    }
    async fn run<P: Progress>(
        &self,
        m: &ResolvedMessage,
        budget: u64,
        runtime: u64,
        progress: &mut P,
    ) -> Result<(ResultRecord, Option<[u8; 32]>)> {
        // Rehash the two executable inputs before each attempt. The model
        // hash remains the preflight pin; no claim of hostile writer safety.
        if verify_file(&self.c.probe, &self.c.probe_sha256)? != self.probe
            || verify_file(&self.c.server, &self.c.server_sha256)? != self.server
        {
            return Err("runtime executable pin changed".into());
        }
        let c = &self.c;
        if !matches!(&m.target,crate::scheduler::Target::Local{model} if model==&c.model_ref) {
            return Err("model reference mismatch".into());
        }
        // The scheduler's wall observation preceded the durable Claim/Start.
        // Never start a child using time already spent in those transactions.
        let deadline = self
            .step_at
            .checked_add(runtime)
            .ok_or("runtime overflow")?
            .min(c.valid_until_ms);
        let current = now()?;
        if current < self.step_at || current >= deadline {
            return Err("runtime approval expired".into());
        }
        let runtime = deadline - current;
        if service_control::stop(self.control.as_deref(), &self.signal)? != Stop::None {
            return Err("stop requested before spawn".into());
        }
        let required = (c.startup_seconds + c.generation_seconds + 5)
            .checked_mul(1000)
            .ok_or("runtime limit")?;
        if required > runtime || u64::from(c.context) > budget {
            return Err("runtime profile exceeds grant".into());
        }
        let mut cmd = Command::new(&self.probe);
        cmd.arg("chat")
            .arg(&self.server)
            .arg(&self.model)
            .arg(&self.dir)
            .arg(&c.backend)
            .arg(c.port.to_string())
            .arg(c.context.to_string())
            .arg(c.max_output.to_string())
            .arg(c.threads.to_string())
            .arg(c.gpu_layers.to_string())
            .arg(c.startup_seconds.to_string())
            .arg(c.generation_seconds.to_string())
            .current_dir(&self.dir)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        for name in [
            "PATH",
            "SystemRoot",
            "WINDIR",
            "TEMP",
            "TMP",
            "TMPDIR",
            "LD_LIBRARY_PATH",
            "CUDA_VISIBLE_DEVICES",
        ] {
            if let Some(value) = std::env::var_os(name) {
                cmd.env(name, value);
            }
        }
        let attempt_id = result_id(&c.binding_sha256, &m.lease, m.revision)?;
        super::local_recovery::guard_result(&self.scheduler_root, &attempt_id)?;
        #[cfg(windows)]
        let mut windows_fence = if c.windows_job {
            let f = super::windows_fence::Fence::create()?;
            fence_evidence::prepare(&self.scheduler_root, &attempt_id, Backend::Windows)?;
            Some(f)
        } else {
            None
        };
        #[cfg(target_os = "linux")]
        let fence = match &self.fence {
            Some(parent) => {
                let f = parent.create(&attempt_id)?;
                fence_evidence::prepare(&self.scheduler_root, &attempt_id, f.evidence()?)?;
                // Paths/attempt identity only. The group is never adopted
                // automatically after a crash.
                output(
                    &serde_json::json!({"state":"fence_prepared","lease":m.lease,"cgroup":f.path()}),
                )?;
                Some(f)
            }
            None => None,
        };
        if let Some(s) = self.control.as_ref() {
            s.stage(Stage::Running, Some(&m.lease))?;
        }
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                #[cfg(target_os = "linux")]
                if let Some(f) = &fence {
                    f.remove_empty()?;
                }
                return Err(e.into());
            }
        };
        // Trusted pinned llama-probe reads stdin to EOF before spawning its
        // server. Attach while the pipe remains open, before any prompt byte.
        #[cfg(target_os = "linux")]
        if let Some(f) = &fence {
            let attached = child
                .id()
                .ok_or_else(|| "probe exited before attach".into())
                .and_then(|pid| f.attach(pid));
            if attached.is_err() {
                let _ = f.kill();
                let _ = child.start_kill();
                let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
                let _ = f.wait_empty().await;
                let _ = f.remove_empty();
                return Err("cgroup attach failed; execution quarantined".into());
            }
        }
        #[cfg(windows)]
        if let Some(f) = &windows_fence {
            if f.attach(&child).is_err() {
                drop(windows_fence.take());
                let _ = child.start_kill();
                let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
                return Err("Windows job attach failed; execution quarantined".into());
            }
        }
        let (Some(mut input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            #[cfg(windows)]
            drop(windows_fence.take());
            #[cfg(target_os = "linux")]
            if let Some(f) = &fence {
                let _ = f.kill();
            }
            let _ = child.start_kill();
            let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
            #[cfg(target_os = "linux")]
            if let Some(f) = &fence {
                let _ = f.wait_empty().await;
                let _ = f.remove_empty();
            }
            return Err("runtime pipes unavailable".into());
        };
        let mut out = output.take(MAX_OUTPUT + 1);
        let mut raw = Zeroizing::new(Vec::new());
        // Keep I/O pinned while heartbeat commits; never cancel a CAS future.
        let result = {
            let io = tokio::time::timeout(Duration::from_millis(runtime), async {
                let write = async {
                    input.write_all(m.text().as_bytes()).await?;
                    input.shutdown().await?;
                    drop(input);
                    Ok::<(), std::io::Error>(())
                };
                let read = async {
                    out.read_to_end(&mut raw).await?;
                    if raw.len() as u64 > MAX_OUTPUT {
                        return Err(std::io::Error::other("output cap"));
                    }
                    Ok(())
                };
                tokio::try_join!(write, read)?;
                child.wait().await
            });
            tokio::pin!(io);
            let timer = tokio::time::sleep(Duration::from_secs(4));
            tokio::pin!(timer);
            loop {
                tokio::select! {
                    biased;
                    _=service_control::cancel_requested(self.control.as_deref(),&self.signal)=>break None,
                    result=&mut io=>break Some(result),
                    _=&mut timer,if progress.enabled()=>{
                        if progress.beat().await.is_err(){break None;}
                        timer.as_mut().reset(tokio::time::Instant::now()+Duration::from_secs(4));
                    }
                }
            }
        };
        let status = match result {
            Some(Ok(Ok(s))) => s,
            _ => {
                #[cfg(windows)]
                drop(windows_fence.take());
                #[cfg(target_os = "linux")]
                if let Some(f) = &fence {
                    let _ = f.kill();
                }
                let _ = child.start_kill();
                let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
                #[cfg(target_os = "linux")]
                if let Some(f) = &fence {
                    let _ = f.wait_empty().await;
                    let _ = f.remove_empty();
                }
                return Err("runtime completion uncertain".into());
            }
        };
        #[allow(unused_mut)]
        let mut release_evidence = None;
        #[cfg(target_os = "linux")]
        if let Some(f) = &fence {
            if !f.empty()? {
                // A surviving descendant is an ambiguous outcome even if
                // the probe returned success. Kill only this created group.
                f.kill()?;
                f.wait_empty().await?;
                f.remove_empty()?;
                return Err("unexpected descendants after probe exit".into());
            }
            f.remove_empty()?;
            release_evidence = Some(fence_evidence::record_empty(
                &self.scheduler_root,
                &attempt_id,
            )?);
        }
        #[cfg(windows)]
        if let Some(f) = windows_fence.take() {
            if !f.empty()? {
                drop(f); // kill-on-close; no proof of completed termination
                return Err("unexpected Windows job descendants; execution quarantined".into());
            }
            drop(f);
            release_evidence = Some(fence_evidence::record_empty(
                &self.scheduler_root,
                &attempt_id,
            )?);
        }
        // Existing llama-probe success means its own stop/reap and key cleanup
        // succeeded. Not proof against arbitrary descendants or hostile binary.
        if !status.success() {
            return Err("runtime completion uncertain".into());
        }
        if now()? > deadline {
            return Err("runtime completed outside approval".into());
        }
        let r = decode(&raw, m, budget, u64::from(c.max_output))?;
        Ok((r, release_evidence))
    }
}
impl Executor for Local {
    fn preflight(
        &mut self,
        b: &JobBinding,
        runtime_ms: u64,
    ) -> crate::scheduler::durable::dispatch::Result<()> {
        use crate::scheduler::durable::dispatch::DispatchError;
        let at = now().map_err(|_| DispatchError::Unavailable)?;
        validate_binding(&self.c, b, at).map_err(|_| DispatchError::Denied)?;
        let required = (self.c.startup_seconds + self.c.generation_seconds + 5) * 1000;
        if runtime_ms < required
            || !matches!(
                service_control::stop(self.control.as_deref(), &self.signal),
                Ok(Stop::None)
            )
        {
            return Err(DispatchError::Denied);
        }
        #[cfg(target_os = "linux")]
        if let Some(path) = &self.c.cgroup_parent {
            super::linux_fence::Parent::prepare(path).map_err(|_| DispatchError::Unavailable)?;
        }
        #[cfg(windows)]
        if self.c.windows_job {
            super::windows_fence::Fence::create().map_err(|_| DispatchError::Unavailable)?;
        }
        Ok(())
    }
    async fn execute(
        &mut self,
        message: ResolvedMessage,
        max_tokens: u64,
        runtime_ms: u64,
    ) -> Execution {
        match self
            .run(&message, max_tokens, runtime_ms, &mut NoProgress)
            .await
            .and_then(|(r, _)| self.publish(&r))
        {
            Ok(()) => Execution::Completed,
            Err(_)
                if !matches!(
                    service_control::stop(self.control.as_deref(), &self.signal),
                    Ok(Stop::None | Stop::Drain)
                ) =>
            {
                Execution::CancelledUncertain
            }
            Err(_) => Execution::Uncertain,
        }
    }
}
pub(super) async fn serve(
    root: &Path,
    scope: Scope,
    messages: &Path,
    results: &Path,
    config: &Path,
    sha: &str,
) -> Result<()> {
    let signals = Signals::register()?;
    let (c, _) = read_config(config, Some(sha))?;
    if c.controlled.is_some() {
        return Err("use serve-controlled-local for controlled profile".into());
    }
    let t = now()?;
    if c.valid_until_ms <= t || c.valid_until_ms - t > 86_400_000 {
        return Err("approval must expire within 24h".into());
    }
    let root = Root::lock(root)?;
    // Read-only preflight BEFORE creating session or modifying checkpoint.
    // Revalidate after material verification and before Restore.
    {
        let mut conn = root.connect(false, true).await?;
        let store = SqliteCheckpointStore::open(&mut conn)
            .await
            .map_err(error)?;
        let binding = inspect_binding(store, &scope, &c.job)
            .await
            .map_err(error)?;
        validate_binding(&c, &binding, t)?;
        conn.close().await?;
    }
    let result_root = Root::lock(results)?;
    let dir = directory(&c.runtime_dir)?;
    let msg = directory(messages)?;
    let roots = [&root.path, &result_root.path, &dir, &msg];
    for (i, p) in roots.iter().enumerate() {
        for q in &roots[i + 1..] {
            if p.starts_with(q) || q.starts_with(p) {
                return Err("distinct roots required".into());
            }
        }
    }
    for spec in [&c.result_key, &c.message_key, &c.approval_key]
        .into_iter()
        .flatten()
    {
        let mut key_roots: Vec<&Path> = roots.iter().map(|p| p.as_path()).collect();
        let control_path = c.control_dir.as_ref().map(|p| directory(p)).transpose()?;
        if let Some(ctl) = &control_path {
            key_roots.push(ctl.as_path());
        }
        super::sealed_result::validate_key_location(spec, &key_roots)?;
    }
    #[cfg(target_os = "linux")]
    let fence = c
        .cgroup_parent
        .as_ref()
        .map(|p| super::linux_fence::Parent::prepare(p))
        .transpose()?;
    super::local_approval::authorize(
        &root,
        &scope,
        c.approval_key.as_ref(),
        sha,
        &c.binding_sha256,
        &msg,
        &result_root.path,
        c.valid_until_ms,
        c.max_runs,
        now()?,
        false,
    )?;
    let vault = Vault::open(&root, &result_root, &scope, c.result_key.as_ref())?;
    let control = if let Some(path) = &c.control_dir {
        let ctl = directory(path)?;
        if roots
            .iter()
            .any(|r| ctl.starts_with(r) || r.starts_with(&ctl))
        {
            return Err("control root overlaps data".into());
        }
        Some(Arc::new(Session::create(
            &root.path, &ctl, &scope, &c.job, sha, t,
        )?))
    } else {
        None
    };
    let result: Result<()> = async {
        let messages = match &c.message_key {
            Some(spec) => sealed_message_store(&root, &msg, &scope, spec, false)?,
            None => message_store(&root, &msg)?,
        };
        let probe = verify_file(&c.probe, &c.probe_sha256)?;
        let server = verify_file(&c.server, &c.server_sha256)?;
        let model = verify_file(&c.model, &c.model_sha256)?;
        let fenced = cfg!(windows) && {
            #[cfg(windows)]
            {
                c.windows_job
            }
            #[cfg(not(windows))]
            {
                false
            }
        } || cfg!(target_os = "linux") && {
            #[cfg(target_os = "linux")]
            {
                fence.is_some()
            }
            #[cfg(not(target_os = "linux"))]
            {
                false
            }
        };
        let grant = Grant {
            job: c.job.clone(),
            binding_sha256: c.binding_sha256.clone(),
            valid_until_ms: c.valid_until_ms,
            worker: vault.worker_for(fenced).into(),
        };
        let max_runs = c.max_runs;
        #[cfg(windows)]
        let mut notice = match &c.windows_notice {
            Some(config) => Some(super::windows_notice::WindowsSink::prepare(
                &config.powershell_sha256,
            )?),
            None => None,
        };
        #[cfg(target_os = "linux")]
        let mut notice = match &c.linux_notice {
            Some(config) => Some(super::linux_notice::LinuxSink::prepare(
                &config.notify_send_sha256,
            )?),
            None => None,
        };
        #[cfg(any(windows, target_os = "linux"))]
        if notice.is_some() {
            super::desktop_notice::ensure_initialized(&root, &scope).await?;
        }
        let mut worker = Local {
            c,
            probe,
            server,
            model,
            dir,
            results: result_root.path.clone(),
            control: control.clone(),
            signal: Arc::clone(&signals.flag),
            step_at: 0,
            vault: Some(vault),
            scheduler_root: root.path.clone(),
            #[cfg(target_os = "linux")]
            fence,
        };
        {
            let mut conn = root.connect(false, true).await?;
            let store = SqliteCheckpointStore::open(&mut conn)
                .await
                .map_err(error)?;
            let binding = inspect_binding(store, &scope, &grant.job)
                .await
                .map_err(error)?;
            validate_binding(&worker.c, &binding, now()?)?;
            conn.close().await?;
        }
        if service_control::stop(control.as_deref(), &signals.flag)? != Stop::None {
            return Ok(());
        }
        // Consume the exact approval once, after preflight and before Restore.
        // No rollback/reissue on uncertain checkpoint or process outcome.
        super::local_approval::authorize(
            &root,
            &scope,
            worker.c.approval_key.as_ref(),
            sha,
            &worker.c.binding_sha256,
            &msg,
            &result_root.path,
            worker.c.valid_until_ms,
            worker.c.max_runs,
            now()?,
            true,
        )?;
        let mut conn = root.connect(false, false).await?;
        let store = SqliteCheckpointStore::open(&mut conn)
            .await
            .map_err(error)?;
        let mut q = DurableScheduler::restore(store, scope.clone(), now()?)
            .await
            .map_err(error)?;
        let binding = q.dispatch_binding(&scope, &grant.job).map_err(error)?;
        validate_binding(&worker.c, &binding, now()?)?;
        #[cfg(any(windows, target_os = "linux"))]
        if let Some(sink) = notice.as_mut() {
            super::desktop_notice::drain(&root, &scope, sink, 8).await?;
        }
        let mut runs = 0u32;
        while runs < max_runs {
            let at = now()?;
            if at >= grant.valid_until_ms {
                break;
            }
            if service_control::stop(control.as_deref(), &signals.flag)? != Stop::None {
                break;
            }
            if let Some(s) = control.as_ref() {
                s.stage(Stage::Dispatching, None)?;
            }
            worker.step_at = at;
            // Do not drop a checkpoint commit future on shutdown. The child
            // consumer observes cancellation and reaps before returning Unknown.
            let step = q
                .dispatch_step(&scope, &grant, &messages, &mut worker, at)
                .await
                .map_err(error)?;
            match step {
                Step::Completed { lease } => {
                    runs += 1;
                    output(&serde_json::json!({"state":"completed","lease":lease}))?;
                    if let Some(s) = control.as_ref() {
                        s.stage(Stage::Waiting, None)?;
                    }
                    #[cfg(any(windows, target_os = "linux"))]
                    if let Some(sink) = notice.as_mut() {
                        super::desktop_notice::drain(&root, &scope, sink, 8).await?;
                    }
                }
                Step::NeedsReview { lease } => {
                    output(&serde_json::json!({"state":"uncertain","lease":lease}))?;
                    if let Some(s) = control.as_ref() {
                        s.stage(Stage::NeedsReview, Some(&lease))?;
                    }
                    #[cfg(any(windows, target_os = "linux"))]
                    if let Some(sink) = notice.as_mut() {
                        super::desktop_notice::drain(&root, &scope, sink, 8).await?;
                    }
                    return Err("execution needs review".into());
                }
                Step::Idle { next_ms } => {
                    #[cfg(any(windows, target_os = "linux"))]
                    if let Some(sink) = notice.as_mut() {
                        super::desktop_notice::drain(&root, &scope, sink, 8).await?;
                    }
                    let Some(next) = next_ms else {
                        break;
                    };
                    if let Some(s) = control.as_ref() {
                        s.stage(Stage::Waiting, None)?;
                    }
                    // Poll only mailbox/stop flag, not SQLite, while waiting for
                    // the scheduler's next wall event. Never spin on a ready job.
                    let wake = next.min(grant.valid_until_ms);
                    loop {
                        let left = wake.saturating_sub(now()?);
                        if left == 0
                            || service_control::stop(control.as_deref(), &signals.flag)?
                                != Stop::None
                        {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(left.min(1000))).await;
                    }
                }
            }
        }
        if let Some(s) = control.as_ref() {
            s.stage(Stage::Draining, None)?;
        }
        drop(q);
        conn.close().await?;
        Ok(())
    }
    .await;
    if let Some(s) = control.as_ref() {
        // Preserve an already published exact NeedsReview lease; a generic
        // error may be an unacknowledged DB transition, never a success.
        if result.is_ok() {
            s.stage(Stage::Stopped, None)?;
        } else {
            let _ = s.mark_failed();
        }
    }
    result
}

/// Explicit single-occurrence foreground consumer; one-launch approval
/// is bound to the exact configuration and journal root.
pub(super) async fn serve_controlled(
    root: &Path,
    scope: Scope,
    messages: &Path,
    journal: &Path,
    config: &Path,
    sha: &str,
) -> Result<()> {
    let signals = Signals::register()?;
    let root = Root::lock(root)?;
    let _completed = serve_controlled_one(
        &root, &scope, messages, journal, config, sha, &signals, None,
    )
    .await?;
    Ok(())
}
/// Returns false when stopped before Claim. No success inference from
/// absence of an error in the waiting phase.
async fn serve_controlled_one(
    root: &Root,
    scope: &Scope,
    messages: &Path,
    journal: &Path,
    config: &Path,
    sha: &str,
    signals: &Signals,
    series_control: Option<&Arc<Session>>,
) -> Result<bool> {
    let (c, _) = read_config(config, Some(sha))?;
    let profile = c.controlled.as_ref().ok_or("controlled profile required")?;
    let due = profile.due_ms;
    let grant = profile.grant.clone();
    let t = now()?;
    if c.valid_until_ms <= t || c.valid_until_ms - t > 86_400_000 {
        return Err("approval must expire within 24h".into());
    }
    let msg = directory(messages)?;
    let journal_path = directory(journal)?;
    let dir = directory(&c.runtime_dir)?;
    let ctl = c.control_dir.as_ref().map(|p| directory(p)).transpose()?;
    if series_control.is_some() && ctl.is_some() {
        return Err("series child control directory must be absent".into());
    }
    let message_registry = super::message_registry(root, &msg)?;
    let result_registry = std::env::var_os("RUSTOLLAMA_SCHEDULER_TOMBSTONES")
        .map(|p| directory(Path::new(&p)))
        .transpose()?;
    let mut roots = vec![
        root.path.as_path(),
        msg.as_path(),
        journal_path.as_path(),
        dir.as_path(),
    ];
    for p in [&ctl, &message_registry, &result_registry]
        .into_iter()
        .flatten()
    {
        roots.push(p.as_path());
    }
    for (i, p) in roots.iter().enumerate() {
        for q in &roots[i + 1..] {
            if p.starts_with(q) || q.starts_with(p) {
                return Err("distinct controlled roots required".into());
            }
        }
    }
    let message_spec = c
        .message_key
        .as_ref()
        .ok_or("sealed message key required")?;
    let host_spec = c.result_key.as_ref().ok_or("journal key required")?;
    let original_approval = c.approval_key.as_ref().ok_or("approval key required")?;
    let approval_spec = KeySpec {
        path: original_approval.path.clone(),
        sha256: original_approval.sha256.clone(),
    };
    for spec in [message_spec, host_spec, &approval_spec, &profile.worker_key] {
        super::sealed_result::validate_key_location(spec, &roots)?;
    }
    let host_key = super::sealed_result::key(host_spec, &roots)?;
    let worker_key = super::sealed_result::key(&profile.worker_key, &roots)?;
    let messages = sealed_message_store(root, &msg, scope, message_spec, false)?;
    let journal = WorkerJournal::open(&journal_path, scope, host_key, false).map_err(error)?;
    journal.check_fresh_worker_key(&worker_key).map_err(error)?;
    let binding = {
        let mut conn = root.connect(false, true).await?;
        let b = inspect_profile(
            SqliteCheckpointStore::open(&mut conn)
                .await
                .map_err(error)?,
            scope,
            &c,
        )
        .await?;
        validate_binding(&c, &b, now()?)?;
        conn.close().await?;
        b
    };
    let cap = u64::from(c.context) + u64::from(c.max_output);
    let probe = verify_file(&c.probe, &c.probe_sha256)?;
    let server = verify_file(&c.server, &c.server_sha256)?;
    let model = verify_file(&c.model, &c.model_sha256)?;
    #[cfg(target_os = "linux")]
    let fence = Some(super::linux_fence::Parent::prepare(
        c.cgroup_parent.as_ref().ok_or("cgroup required")?,
    )?);
    #[cfg(windows)]
    {
        super::windows_fence::Fence::create()?;
    }
    super::local_approval::authorize(
        root,
        scope,
        Some(&approval_spec),
        sha,
        &c.binding_sha256,
        &msg,
        &journal_path,
        c.valid_until_ms,
        1,
        now()?,
        false,
    )?;
    let control = if let Some(s) = series_control {
        Some(Arc::clone(s))
    } else if let Some(p) = &ctl {
        Some(Arc::new(Session::create(
            &root.path, p, scope, &c.job, sha, t,
        )?))
    } else {
        None
    };
    let result: Result<bool> = async {
        if let Some(s) = control.as_ref() {
            s.stage(Stage::Waiting, None)?;
        }
        while now()? < due {
            if service_control::stop(control.as_deref(), &signals.flag)? != Stop::None {
                return Ok(false);
            }
            let at = now()?;
            if at < t || at >= c.valid_until_ms {
                return Err("clock or approval expired".into());
            }
            tokio::time::sleep(Duration::from_millis(due.saturating_sub(at).min(1000))).await;
        }
        if service_control::stop(control.as_deref(), &signals.flag)? != Stop::None {
            return Ok(false);
        }
        if now()? < t {
            return Err("clock moved backwards".into());
        }
        if verify_file(&c.probe, &c.probe_sha256)? != probe
            || verify_file(&c.server, &c.server_sha256)? != server
            || verify_file(&c.model, &c.model_sha256)? != model
        {
            return Err("runtime pin changed".into());
        }
        let mut conn = root.connect(false, false).await?;
        let b = inspect_profile(
            SqliteCheckpointStore::open(&mut conn)
                .await
                .map_err(error)?,
            scope,
            &c,
        )
        .await?;
        let at = now()?;
        validate_binding(&c, &b, at)?;
        if b != binding {
            return Err("controlled binding changed".into());
        }
        super::local_approval::authorize(
            root,
            scope,
            Some(&approval_spec),
            sha,
            &c.binding_sha256,
            &msg,
            &journal_path,
            c.valid_until_ms,
            1,
            at,
            true,
        )?;
        let mut q = DurableScheduler::restore(
            SqliteCheckpointStore::open(&mut conn)
                .await
                .map_err(error)?,
            (*scope).clone(),
            at,
        )
        .await
        .map_err(error)?;
        if !q
            .ready(&scope)
            .map_err(error)?
            .iter()
            .any(|(id, d)| id == &c.job && *d == due)
        {
            return Err("exact occurrence not ready".into());
        }
        let mut random = [0_u8; 16];
        getrandom::fill(&mut random).map_err(|_| "session randomness unavailable")?;
        let clock = LocalClock {
            session: format!("{:x}", Sha256::digest(random)),
            start: std::time::Instant::now(),
        };
        let sample = clock.sample()?;
        let claim = ClaimRequest {
            job: c.job.clone(),
            due_ms: due,
            worker: "local-controlled".into(),
            grant,
            clock: sample.clone(),
            evidence: live(),
        };
        let req = q.broker_claim_request(scope, &claim).map_err(error)?;
        let f = q
            .broker_claim(scope, claim, None, &messages, &exact_allow(&req), None)
            .await
            .map_err(error)?;
        let attempt: Result<()> = async {
            let mut run = q
                .worker_begin_local(
                    scope,
                    &f,
                    &journal,
                    worker_key,
                    sample.wall_ms,
                    c.valid_until_ms,
                    cap,
                )
                .map_err(error)?;
            let sample = clock.sample()?;
            let req = q
                .broker_start_request(scope, &f, &sample, live())
                .map_err(error)?;
            let proof = run.local_proof(WorkerEvent::Ready).map_err(error)?;
            let message = q
                .worker_start(
                    scope,
                    &mut run,
                    proof,
                    &sample,
                    live(),
                    &messages,
                    &exact_allow(&req),
                    None,
                )
                .await
                .map_err(error)?;
            let local = Local {
                c,
                probe,
                server,
                model,
                dir,
                results: journal_path.clone(),
                control: control.clone(),
                signal: Arc::clone(&signals.flag),
                step_at: sample.wall_ms,
                vault: None,
                scheduler_root: root.path.clone(),
                #[cfg(target_os = "linux")]
                fence,
            };
            let (mut record, release) = {
                let mut progress = ControlledProgress {
                    q: &mut q,
                    run: &mut run,
                    scope: scope,
                    clock: &clock,
                };
                local
                    .run(&message, cap, binding.max_runtime_ms, &mut progress)
                    .await?
            };
            drop(message);
            let evidence = release.ok_or("controlled run lacks live release observation")?;
            let tokens = record.total_tokens;
            let payload = Zeroizing::new(serde_json::to_vec(&record)?);
            use zeroize::Zeroize;
            record.text.zeroize();
            let payload_sha256 = Sha256::digest(&payload).into();
            let proof = run
                .local_proof(WorkerEvent::Result {
                    tokens,
                    payload_sha256,
                })
                .map_err(error)?;
            let sample = clock.sample()?;
            q.worker_result(scope, &mut run, proof, &sample, payload)
                .await
                .map_err(error)?;
            let sample = clock.sample()?;
            let req = q
                .worker_completion_request(scope, &run, &sample, live(), evidence)
                .map_err(error)?;
            q.worker_complete(
                scope,
                &mut run,
                &sample,
                live(),
                evidence,
                &exact_allow(&req),
                None,
            )
            .await
            .map_err(error)?;
            output(
                &serde_json::json!({"state":"completed","fence":f,"result_in_worker_journal":true}),
            )
        }
        .await;
        if let Err(err) = attempt {
            if q.control_info(scope, &f.lease.job)
                .ok()
                .and_then(|i| i.active)
                == Some(f.clone())
            {
                let _ = q.broker_lost(scope, &f).await;
            }
            if let Some(s) = control.as_ref() {
                let _ = s.stage(Stage::NeedsReview, Some(&f.lease));
            }
            return Err(err);
        }
        drop(q);
        conn.close().await?;
        Ok(true)
    }
    .await;
    if series_control.is_none() {
        if let Some(s) = control.as_ref() {
            if result.is_ok() {
                s.stage(Stage::Stopped, None)?;
            } else {
                let _ = s.mark_failed();
            }
        }
    }
    result
}

const MAX_SERIES_CONFIGS: usize = 32;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SeriesItem {
    config: PathBuf,
    config_sha256: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SeriesManifest {
    version: u32,
    job: String,
    control_dir: PathBuf,
    items: Vec<SeriesItem>,
}
fn read_series(path: &Path, expected: Option<&str>) -> Result<(SeriesManifest, String)> {
    directory(
        path.parent()
            .filter(|x| !x.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )?;
    let m = private_file(path)?;
    if m.len() == 0 || m.len() > 65536 {
        return Err("series manifest size".into());
    }
    let mut raw = Vec::new();
    File::open(path)?.take(65537).read_to_end(&mut raw)?;
    let sha = hash(&raw);
    if raw.len() as u64 != m.len() || expected.is_some_and(|x| x != sha) {
        return Err("series manifest changed".into());
    }
    let manifest: SeriesManifest = serde_json::from_slice(&raw)?;
    if manifest.version != 1
        || manifest.job.is_empty()
        || manifest.items.is_empty()
        || manifest.items.len() > MAX_SERIES_CONFIGS
    {
        return Err("series manifest bounds".into());
    }
    Ok((manifest, sha))
}
/// Exact finite sequence of already authorized profiles. Each is still
/// checked by the single-occurrence consumer at its actual launch time.
fn validate_series_profiles(
    manifest: &SeriesManifest,
    configs: &[(Config, String)],
    at: u64,
) -> Result<()> {
    if configs.len() != manifest.items.len() {
        return Err("series profile count".into());
    }
    let mut keys = std::collections::BTreeSet::new();
    let mut hashes = std::collections::BTreeSet::new();
    let mut grants = std::collections::BTreeSet::new();
    let mut last = None;
    let mut common = None;
    for (c, sha) in configs {
        let p = c
            .controlled
            .as_ref()
            .ok_or("series requires controlled profiles")?;
        if c.job != manifest.job
            || c.control_dir.is_some()
            || p.due_ms < at
            || c.valid_until_ms <= p.due_ms
            || last.is_some_and(|due| p.due_ms <= due)
            || !keys.insert(p.worker_key.sha256.clone())
            || !hashes.insert(sha.clone())
            || !grants.insert(p.grant.clone())
        {
            return Err("series profile identity/order/keys".into());
        }
        let required = (c.startup_seconds + c.generation_seconds + 5)
            .checked_mul(1000)
            .ok_or("series runtime bound")?;
        if c.valid_until_ms.saturating_sub(p.due_ms) < required {
            return Err("series authorization window too short".into());
        }
        let shared = (
            &c.binding_sha256,
            &c.model_ref,
            &c.message_key.as_ref().ok_or("message key")?.sha256,
            &c.result_key.as_ref().ok_or("journal key")?.sha256,
            &c.approval_key.as_ref().ok_or("approval key")?.sha256,
        );
        if common.as_ref().is_some_and(|x| x != &shared) {
            return Err("series binding or authority changed".into());
        }
        common = Some(shared);
        last = Some(p.due_ms);
    }
    Ok(())
}
async fn series_preflight(
    root: &Root,
    scope: &Scope,
    messages: &Path,
    journal: &Path,
    manifest: &SeriesManifest,
    configs: &[(Config, String)],
    at: u64,
) -> Result<Vec<serde_json::Value>> {
    validate_series_profiles(manifest, configs, at)?;
    let msg = directory(messages)?;
    let journal_path = directory(journal)?;
    let ctl = directory(&manifest.control_dir)?;
    let mut roots = vec![
        root.path.as_path(),
        msg.as_path(),
        journal_path.as_path(),
        ctl.as_path(),
    ];
    let msg_registry = super::message_registry(root, &msg)?;
    let result_registry = std::env::var_os("RUSTOLLAMA_SCHEDULER_TOMBSTONES")
        .map(|p| directory(Path::new(&p)))
        .transpose()?;
    for p in [&msg_registry, &result_registry].into_iter().flatten() {
        roots.push(p.as_path());
    }
    for (i, p) in roots.iter().enumerate() {
        for q in &roots[i + 1..] {
            if p.starts_with(q) || q.starts_with(p) {
                return Err("series roots overlap".into());
            }
        }
    }
    if std::fs::read_dir(&ctl)?.next().is_some() {
        return Err("series control directory must be empty".into());
    }
    let first = configs.first().ok_or("empty series")?;
    let host_spec = first.0.result_key.as_ref().ok_or("journal key")?;
    let host_key = super::sealed_result::key(host_spec, &roots)?;
    let journal = WorkerJournal::open(&journal_path, scope, host_key, false).map_err(error)?;
    journal
        .capacity(configs.len().checked_mul(260).ok_or("series capacity")?)
        .map_err(error)?;
    let mut rows = Vec::new();
    let mut conn = root.connect(false, true).await?;
    for (c, sha) in configs {
        let p = c.controlled.as_ref().ok_or("controlled profile")?;
        let runtime = directory(&c.runtime_dir)?;
        if roots
            .iter()
            .any(|r| r.starts_with(&runtime) || runtime.starts_with(r))
        {
            return Err("runtime overlaps series roots".into());
        }
        let mut protected = roots.clone();
        protected.push(runtime.as_path());
        for spec in [
            c.message_key.as_ref().ok_or("message key")?,
            c.result_key.as_ref().ok_or("journal key")?,
            c.approval_key.as_ref().ok_or("approval key")?,
            &p.worker_key,
        ] {
            super::sealed_result::validate_key_location(spec, &protected)?;
        }
        let key = super::sealed_result::key(&p.worker_key, &protected)?;
        journal.check_fresh_worker_key(&key).map_err(error)?;
        let b = inspect_profile(
            SqliteCheckpointStore::open(&mut conn)
                .await
                .map_err(error)?,
            scope,
            c,
        )
        .await?;
        validate_binding(c, &b, at)?;
        super::local_approval::authorize(
            root,
            scope,
            c.approval_key.as_ref(),
            sha,
            &c.binding_sha256,
            &msg,
            &journal_path,
            c.valid_until_ms,
            1,
            at,
            false,
        )?;
        rows.push(serde_json::json!({"due_ms":p.due_ms,"config_sha256":sha,"grant":p.grant,"worker_key_sha256":p.worker_key.sha256}));
    }
    conn.close().await?;
    Ok(rows)
}
pub(super) async fn series_review(
    root: &Root,
    scope: &Scope,
    messages: &Path,
    journal: &Path,
    path: &Path,
) -> Result<()> {
    let (manifest, sha) = read_series(path, None)?;
    let configs = manifest
        .items
        .iter()
        .map(|x| read_config(&x.config, Some(&x.config_sha256)))
        .collect::<Result<Vec<_>>>()?;
    let rows =
        series_preflight(root, scope, messages, journal, &manifest, &configs, now()?).await?;
    output(
        &serde_json::json!({"manifest_sha256":sha,"job":manifest.job,"occurrences":rows,
        "approvals_checked":true,"approvals_consumed":false,"runtime_pins_verified":false,"execution_authorized_by_review":false}),
    )
}
pub(super) async fn serve_series(
    root: &Path,
    scope: Scope,
    messages: &Path,
    journal: &Path,
    path: &Path,
    sha: &str,
) -> Result<()> {
    let signals = Signals::register()?;
    let root = Root::lock(root)?;
    let (manifest, _) = read_series(path, Some(sha))?;
    let configs = manifest
        .items
        .iter()
        .map(|x| read_config(&x.config, Some(&x.config_sha256)))
        .collect::<Result<Vec<_>>>()?;
    series_preflight(
        &root,
        &scope,
        messages,
        journal,
        &manifest,
        &configs,
        now()?,
    )
    .await?;
    drop(configs);
    let control = Arc::new(Session::create(
        &root.path,
        &manifest.control_dir,
        &scope,
        &manifest.job,
        sha,
        now()?,
    )?);
    let result: Result<usize> = async {
        let mut completed = 0usize;
        for item in &manifest.items {
            if service_control::stop(Some(control.as_ref()), &signals.flag)? != Stop::None {
                break;
            }
            // The immutable manifest binds each config hash. No reread of
            // changed manifest and no automatic retries or new approvals.
            if !serve_controlled_one(
                &root,
                &scope,
                messages,
                journal,
                &item.config,
                &item.config_sha256,
                &signals,
                Some(&control),
            )
            .await?
            {
                break;
            }
            completed += 1;
            control.stage(Stage::Waiting, None)?;
        }
        Ok(completed)
    }
    .await;
    match result {
        Ok(completed) => {
            control.stage(Stage::Stopped, None)?;
            output(
                &serde_json::json!({"series_sha256":sha,"completed":completed,"planned":manifest.items.len(),
                "all_completed":completed==manifest.items.len(),"automatic_retry":false}),
            )
        }
        Err(err) => {
            let _ = control.mark_failed();
            Err(err)
        }
    }
}
