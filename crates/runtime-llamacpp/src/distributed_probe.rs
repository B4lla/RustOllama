//! Explicit two-host laboratory path. The operator owns both hosts, worker,
//! SSH account and link; the application does not discover or enroll peers.
use super::reviewed_probe::{Capped, TextSummary, collect, summarize};
use super::{Config, GenerationOptions, create_key, failure, generate, ready, stop};
use ai_runtime::{BackendRequest, MAX_PROMPT_BYTES, Profile, validate_prompt};
use ai_runtime_llamacpp::phase_timings::PhaseTimings;
use ai_runtime_llamacpp::{
    gguf,
    rpc_layer_trace::{self, Observed, Trace, UPSTREAM_COMMIT},
    rpc_payload_proxy::{self, Counters, RelayProfile, Snapshot},
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    ffi::OsString,
    fs::{self, File},
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddrV4, TcpListener},
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    io::AsyncReadExt,
    net::{TcpListener as AsyncListener, TcpStream},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::oneshot,
    time::{sleep, timeout},
};

pub(crate) const HELP: &str = "llama-probe rpc-worker <private-manifest.json> --confirm-isolated-lab\nllama-probe rpc-chat|rpc-compare <private-manifest.json> --confirm-isolated-lab < prompt.txt\nSee docs/rpc-two-host-lab.md. Unix lab; never expose raw GGML RPC.";
const MAX_MANIFEST: u64 = 16 * 1024;
const MAX_BINARY: u64 = 2 << 30;
const MAX_MODEL: u64 = 128 << 30;
const LOCAL: Ipv4Addr = Ipv4Addr::LOCALHOST;
const READY_MARKER: &[u8] = b"rpc_worker_ready_v1\n";
const REAPED_MARKER: &[u8] = b"rpc_worker_direct_child_reaped_v1\n";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Artifact {
    path: PathBuf,
    sha256: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Worker {
    source_commit: String,
    rpc_server: Artifact,
    private_dir: PathBuf,
    worker_port: u16,
    device: String,
    threads: u16,
    startup_seconds: u16,
    lifetime_seconds: u16,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Chat {
    source_commit: String,
    llama_server: Artifact,
    model: Artifact,
    private_dir: PathBuf,
    ssh: Ssh,
    server_port: u16,
    local_device: String,
    repeating_layers: u16,
    local_layers: u16,
    context: u32,
    max_output: u32,
    threads: u16,
    startup_seconds: u16,
    generation_seconds: u16,
    #[serde(default)]
    generation_idle_seconds: Option<u16>,
    #[serde(default)]
    relay_profile: RelayProfile,
    #[serde(default)]
    measure_native_phases: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum SshLiveness {
    #[default]
    Standard,
    Quick,
}

impl SshLiveness {
    const MISSES: u8 = 2;

    fn interval(self) -> u8 {
        match self {
            Self::Standard => 3,
            Self::Quick => 1,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Quick => "quick",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ssh {
    client: Artifact,
    known_hosts: PathBuf,
    identity: PathBuf,
    host: Ipv4Addr,
    #[serde(default)]
    loopback_fixture: bool,
    #[serde(default)]
    source_ipv4: Option<Ipv4Addr>,
    user: String,
    ssh_port: u16,
    #[serde(default)]
    liveness: SshLiveness,
    forward_port: u16,
    worker_port: u16,
    #[serde(default)]
    managed_worker: Option<RemoteWorker>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RemoteWorker {
    launcher: String,
    manifest: String,
}

fn source(commit: &str) -> io::Result<()> {
    if commit != UPSTREAM_COMMIT {
        return Err(failure(
            "upstream revision does not match the reviewed laboratory profile",
        ));
    }
    Ok(())
}

#[cfg(unix)]
fn permissions(meta: &fs::Metadata, mask: u32) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & mask == 0
}

#[cfg(not(unix))]
fn permissions(_: &fs::Metadata, _: u32) -> bool {
    false
}

fn private_dir(path: &Path) -> io::Result<PathBuf> {
    let meta = fs::symlink_metadata(path)?;
    if !path.is_absolute() || !meta.is_dir() || !permissions(&meta, 0o077) {
        return Err(failure("an absolute private directory is required"));
    }
    path.canonicalize()
}

fn input_file(path: &Path, mode_mask: u32, bound: u64) -> io::Result<File> {
    let before = fs::symlink_metadata(path)?;
    if !path.is_absolute()
        || !before.is_file()
        || before.len() == 0
        || before.len() > bound
        || !permissions(&before, mode_mask)
    {
        return Err(failure("input is not a trusted bounded regular file"));
    }
    let file = File::open(path)?;
    let opened = file.metadata()?;
    if !opened.is_file() || opened.len() != before.len() || !permissions(&opened, mode_mask) {
        return Err(failure("input changed while opening"));
    }
    Ok(file)
}

fn read_manifest<T: serde::de::DeserializeOwned>(path: &Path) -> io::Result<T> {
    let mut bytes = Vec::new();
    input_file(path, 0o077, MAX_MANIFEST)?
        .take(MAX_MANIFEST + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_MANIFEST {
        return Err(failure("manifest exceeds byte limit"));
    }
    serde_json::from_slice(&bytes).map_err(|_| failure("invalid laboratory manifest"))
}

fn artifact(approved: &Artifact, maximum: u64) -> io::Result<PathBuf> {
    if approved.sha256.len() != 64
        || !approved
            .sha256
            .bytes()
            .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
    {
        return Err(failure("artifact digest must be SHA-256 lowercase hex"));
    }
    let mut file = input_file(&approved.path, 0o022, maximum)?;
    let length = file.metadata()?.len();
    let mut hash = Sha256::new();
    let mut input = (&mut file).take(maximum + 1);
    let mut buffer = [0; 64 * 1024];
    let mut total = 0u64;
    loop {
        let read = input.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
        total += read as u64;
    }
    if total != length
        || file.metadata()?.len() != length
        || format!("{:x}", hash.finalize()) != approved.sha256
    {
        return Err(failure("artifact differs from the reviewed digest"));
    }
    approved.path.canonicalize()
}

fn port(value: u16) -> io::Result<()> {
    if value < 1024 {
        return Err(failure("only non-privileged ports are allowed"));
    }
    Ok(())
}

fn seconds(value: u16, max: u16) -> io::Result<Duration> {
    if value == 0 || value > max {
        return Err(failure("invalid lifecycle duration"));
    }
    Ok(Duration::from_secs(u64::from(value)))
}

fn generation_idle_limit(reviewed: Option<u16>, total: Duration) -> io::Result<Option<Duration>> {
    reviewed
        .map(|value| {
            let idle = seconds(value, 120)?;
            if idle >= total {
                return Err(failure(
                    "text progress timeout must be shorter than the generation deadline",
                ));
            }
            Ok(idle)
        })
        .transpose()
}

fn free_local(port: u16) -> io::Result<()> {
    drop(
        TcpListener::bind(SocketAddrV4::new(LOCAL, port))
            .map_err(|_| failure("local laboratory port is unavailable"))?,
    );
    Ok(())
}

fn command(executable: &Path, directory: &Path) -> Command {
    let mut cmd = Command::new(executable);
    cmd.env_clear();
    cmd.env("LC_ALL", "C")
        .env("GGML_RPC_NO_RDMA", "1")
        .current_dir(directory)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    cmd
}

async fn local_ready_timeout(child: &mut Child, port: u16, max: Duration) -> io::Result<()> {
    timeout(max, async {
        loop {
            if child.try_wait()?.is_some() {
                return Err(failure("laboratory child exited before opening loopback"));
            }
            if TcpStream::connect(SocketAddrV4::new(LOCAL, port))
                .await
                .is_ok()
                && child.try_wait()?.is_none()
            {
                return Ok(());
            }
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .map_err(|_| failure("loopback startup timed out"))?
}

fn write_worker_marker(marker: &[u8]) -> io::Result<()> {
    let mut out = io::stdout().lock();
    out.write_all(marker)?;
    out.flush()
}

async fn control_closed(receiver: Option<oneshot::Receiver<()>>) {
    if let Some(receiver) = receiver {
        let _ = receiver.await;
    } else {
        std::future::pending::<()>().await;
    }
}

async fn worker(review: Worker, managed: bool) -> io::Result<()> {
    source(&review.source_commit)?;
    port(review.worker_port)?;
    if !rpc_layer_trace::device_label(&review.device) || !(1..=64).contains(&review.threads) {
        return Err(failure(
            "one exact device and a bounded thread count are required",
        ));
    }
    let start = seconds(review.startup_seconds, 120)?;
    let life = seconds(review.lifetime_seconds, 1200)?;
    let dir = private_dir(&review.private_dir)?;
    let binary = artifact(&review.rpc_server, MAX_BINARY)?;
    free_local(review.worker_port)?;
    let mut control = if managed {
        let (send, receive) = oneshot::channel();
        std::thread::Builder::new()
            .name("rpc-worker-control".into())
            .spawn(move || {
                // No commands on the stream. EOF or any byte asks for stop.
                let _ = io::stdin().read(&mut [0u8; 1]);
                let _ = send.send(());
            })?;
        Some(receive)
    } else {
        None
    };
    if control
        .as_mut()
        .is_some_and(|receiver| receiver.try_recv().is_ok())
    {
        return Err(failure("remote control closed before worker launch"));
    }
    let mut child = command(&binary, &dir)
        .args(["--host", "127.0.0.1", "--port"])
        .arg(review.worker_port.to_string())
        .arg("--device")
        .arg(&review.device)
        .arg("--threads")
        .arg(review.threads.to_string())
        .spawn()
        .map_err(|_| failure("RPC worker could not start"))?;
    let result = tokio::select! {
        biased;
        _ = control_closed(control) => Ok(()),
        signal = tokio::signal::ctrl_c() => signal,
        status = async {
            local_ready_timeout(&mut child, review.worker_port, start).await?;
            if managed { write_worker_marker(READY_MARKER)?; }
            else { println!("worker_loopback_ready=127.0.0.1:{}", review.worker_port); }
            tokio::select! {
                _ = sleep(life) => Ok(()),
                status = child.wait() => {
                    let _ = status?;
                    Err(failure("RPC worker exited before requested stop"))
                }
            }
        } => status,
    };
    stop(&mut child).await?;
    if managed {
        write_worker_marker(REAPED_MARKER)?;
    }
    result
}

fn ssh_path(path: &Path, private: bool) -> io::Result<String> {
    input_file(path, if private { 0o077 } else { 0o022 }, 1024 * 1024)?;
    let path = path.canonicalize()?;
    let path = path
        .to_str()
        .ok_or_else(|| failure("SSH paths must be simple ASCII paths"))?;
    if !path
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.'))
    {
        return Err(failure("SSH paths must be simple ASCII paths"));
    }
    Ok(path.to_owned())
}

fn ssh_arguments(ssh: &Ssh, known_hosts: &str, identity: &str) -> io::Result<Vec<String>> {
    for number in [ssh.forward_port, ssh.worker_port] {
        port(number)?;
    }
    let allowed_endpoint = if ssh.loopback_fixture {
        ssh.host == LOCAL
            && ssh.ssh_port >= 1024
            && ssh.ssh_port != ssh.forward_port
            && ssh.ssh_port != ssh.worker_port
            && ssh.forward_port != ssh.worker_port
            && ssh.managed_worker.is_some()
            && ssh.source_ipv4.is_none()
    } else {
        ssh.host.is_private()
            && ssh
                .source_ipv4
                .is_none_or(|source| source.is_private() && source != ssh.host)
    };
    if ssh.ssh_port == 0
        || !allowed_endpoint
        || ssh.user.is_empty()
        || ssh.user.len() > 32
        || !ssh
            .user
            .bytes()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        || !ssh
            .user
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
    {
        return Err(failure(
            "SSH requires a reviewed private IPv4 peer, or the explicit managed loopback fixture",
        ));
    }
    let mut args: Vec<String> = [
        "-F",
        "/dev/null",
        "-T",
        "-o",
        "BatchMode=yes",
        "-o",
        "PreferredAuthentications=publickey",
        "-o",
        "PasswordAuthentication=no",
        "-o",
        "KbdInteractiveAuthentication=no",
        "-o",
        "Compression=no",
        "-o",
        "StrictHostKeyChecking=yes",
        "-o",
        "GlobalKnownHostsFile=/dev/null",
        "-o",
        "UpdateHostKeys=no",
        "-o",
        "IdentitiesOnly=yes",
        "-o",
        "IdentityAgent=none",
        "-o",
        "ForwardAgent=no",
        "-o",
        "ProxyCommand=none",
        "-o",
        "PermitLocalCommand=no",
        "-o",
        "ControlMaster=no",
        "-o",
        "EscapeChar=none",
        "-o",
        "ExitOnForwardFailure=yes",
        "-o",
        "ConnectTimeout=5",
        "-o",
        "ConnectionAttempts=1",
    ]
    .iter()
    .map(|arg| (*arg).to_owned())
    .collect();
    args.extend([
        "-o".to_owned(),
        format!("ServerAliveInterval={}", ssh.liveness.interval()),
        "-o".to_owned(),
        format!("ServerAliveCountMax={}", SshLiveness::MISSES),
        "-o".to_owned(),
        format!("UserKnownHostsFile={known_hosts}"),
    ]);
    // An operator may select the source address of a reviewed direct IP
    // link. OpenSSH must bind that exact address or the run fails.
    if let Some(source) = ssh.source_ipv4 {
        args.extend(["-b".to_owned(), source.to_string()]);
    }
    if ssh.managed_worker.is_none() {
        args.push("-N".to_owned());
    }
    args.extend([
        "-i".to_owned(),
        identity.to_owned(),
        "-p".to_owned(),
        ssh.ssh_port.to_string(),
        "-L".to_owned(),
        format!(
            "127.0.0.1:{}:127.0.0.1:{}",
            ssh.forward_port, ssh.worker_port
        ),
        "--".to_owned(),
        format!("{}@{}", ssh.user, ssh.host),
    ]);
    if let Some(worker) = &ssh.managed_worker {
        // OpenSSH sends a command string. These two fixed data fields are
        // restricted to absolute unquoted path components before composition.
        for value in [&worker.launcher, &worker.manifest] {
            if !safe_remote_path(value) {
                return Err(failure("remote worker paths must be simple absolute paths"));
            }
        }
        args.push(format!(
            "exec {} rpc-worker-managed {} --confirm-isolated-lab",
            worker.launcher, worker.manifest
        ));
    }
    Ok(args)
}

fn safe_remote_path(value: &str) -> bool {
    value.len() <= 240
        && value.strip_prefix('/').is_some_and(|path| {
            path.split('/').all(|segment| {
                !segment.is_empty()
                    && segment != "."
                    && segment != ".."
                    && segment
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
            })
        })
}

async fn marker(stdout: &mut ChildStdout, expected: &[u8]) -> io::Result<()> {
    let mut bytes = vec![0; expected.len()];
    stdout
        .read_exact(&mut bytes)
        .await
        .map_err(|_| failure("worker control receipt missing"))?;
    if bytes.as_slice() != expected {
        return Err(failure("worker control receipt did not match"));
    }
    Ok(())
}

async fn finish_forward(
    child: &mut Child,
    control: Option<ChildStdin>,
    mut receipts: Option<ChildStdout>,
) -> io::Result<bool> {
    drop(control); // End the authenticated remote worker session.
    let Some(ref mut receipts) = receipts else {
        stop(child).await?;
        return Ok(false);
    };
    let result = timeout(Duration::from_secs(8), async {
        marker(receipts, REAPED_MARKER).await?;
        if !child.wait().await?.success() {
            return Err(failure("managed worker returned an error on shutdown"));
        }
        Ok(())
    })
    .await;
    match result {
        Ok(Ok(())) => Ok(true),
        Ok(Err(_)) | Err(_) => {
            stop(child).await?;
            Err(failure("remote worker cleanup remains unconfirmed"))
        }
    }
}

fn after_remote_cleanup<T>(
    work: io::Result<T>,
    cleanup: io::Result<bool>,
) -> io::Result<(T, bool)> {
    match (work, cleanup) {
        (Ok(work), Ok(reaped)) => Ok((work, reaped)),
        (Err(work), Err(cleanup)) => Err(io::Error::other(format!("{work}; {cleanup}"))),
        (Err(error), Ok(_)) | (Ok(_), Err(error)) => Err(error),
    }
}

fn private_model_command(config: &Config, key: &Path) -> Command {
    let mut cmd = config.command(key);
    cmd.env_remove("PATH")
        .env_remove("LD_LIBRARY_PATH")
        .env_remove("CUDA_VISIBLE_DEVICES")
        .env("LC_ALL", "C")
        .env("GGML_RPC_NO_RDMA", "1")
        .args(["--no-agent", "--no-ui-mcp-proxy"]);
    cmd
}

type NativeSample = (PhaseTimings, u128);

fn phase_json((phases, first_visible_ms): NativeSample) -> serde_json::Value {
    serde_json::json!({
        "first_visible_ms": first_visible_ms,
        "prefill_ms": phases.prefill_ms,
        "decode_ms": phases.decode_ms,
        "prefill_tokens_per_second": phases.prefill_tokens_per_second(),
        "decode_tokens_per_second": phases.decode_tokens_per_second(),
        "prompt_tokens": phases.prompt_tokens,
        "completion_tokens": phases.generated_tokens,
    })
}

struct RunObservation {
    placement: Observed,
    load_ms: u128,
    generation_ms: u128,
    load: Snapshot,
    complete: Snapshot,
    phases: Option<NativeSample>,
}

async fn baseline(
    config: &Config,
    review: &Chat,
    prompt: &str,
    client: &reqwest::Client,
) -> io::Result<(TextSummary, u128, Option<NativeSample>)> {
    let local = Config {
        executable: config.executable.clone(),
        model: config.model.clone(),
        private_dir: config.private_dir.clone(),
        port: config.port,
        profile: Profile {
            gpu_layers: if review.local_device == "CPU" {
                0
            } else {
                u32::from(review.repeating_layers) + 1
            },
            ..config.profile
        },
    };
    free_local(local.port)?;
    let (api_key, key) = create_key(&local.private_dir)?;
    let mut child = private_model_command(&local, api_key.path())
        .arg("--device")
        .arg(if review.local_device == "CPU" {
            "none"
        } else {
            &review.local_device
        })
        .spawn()
        .map_err(|_| failure("local baseline could not start"))?;
    let base = format!("http://127.0.0.1:{}", local.port);
    let load_start = Instant::now();
    let mut output = Capped(Vec::new());
    let run: io::Result<(u128, Option<NativeSample>)> = tokio::select! {
        signal = tokio::signal::ctrl_c() => signal.and(Err(failure("cancelled"))),
        result = async {
            timeout(local.profile.startup_deadline, ready(&mut child, client, &base, &key))
                .await.map_err(|_| failure("local baseline startup timed out"))??;
            let load_ms = load_start.elapsed().as_millis();
            let gen_start = Instant::now();
            let phases = timeout(local.profile.generation_deadline, generate(client, &base, &key, &local, prompt,
                GenerationOptions { load_ms, deterministic: true, require_phase_timings: review.measure_native_phases, visible_idle_timeout: None, report_buffered_rpc_progress: false }, &mut output)).await.map_err(|_| failure("local baseline generation timed out"))??;
            Ok((gen_start.elapsed().as_millis(), phases))
        } => result,
    };
    let closed = stop(&mut child).await;
    let removed = api_key.close();
    closed?;
    removed?;
    let (elapsed, phases) = run?;
    Ok((summarize(&output.0)?, elapsed, phases))
}

fn model_command(config: &Config, key: &Path, r: &Chat, proxy_port: u16) -> Command {
    let mut cmd = private_model_command(config, key);
    cmd.args([
        "--fit",
        "off",
        "--no-log-jsonl",
        "--log-colors",
        "off",
        "--no-log-prefix",
        "--no-log-timestamps",
        "--log-verbosity",
        "5",
        "--split-mode",
        "layer",
    ])
    .arg("--rpc")
    .arg(format!("127.0.0.1:{proxy_port}"));
    if r.local_device == "CPU" {
        cmd.args(["--device", "RPC0"]);
    } else {
        cmd.arg("--device")
            .arg(format!("{},RPC0", r.local_device))
            .arg("--tensor-split")
            .arg(format!(
                "{},{}",
                r.local_layers,
                r.repeating_layers + 1 - r.local_layers
            ));
    }
    cmd.stderr(Stdio::piped());
    cmd
}

async fn chat(review: Chat, prompt: String, compare: bool) -> io::Result<()> {
    source(&review.source_commit)?;
    let trace = Trace::new(
        &review.local_device,
        "RPC0",
        review.repeating_layers,
        review.local_layers,
    )?;
    let is_cuda = review
        .local_device
        .strip_prefix("CUDA")
        .is_some_and(|id| !id.is_empty() && id.bytes().all(|c| c.is_ascii_digit()));
    if (review.local_device != "CPU" && !is_cuda)
        || review.server_port == review.ssh.forward_port
        || !(1..=64).contains(&review.threads)
        || !(256..=32768).contains(&review.context)
        || !(1..=2048).contains(&review.max_output)
        || review.max_output >= review.context
    {
        return Err(failure(
            "invalid profile bounds or ambiguous loopback ports",
        ));
    }
    port(review.server_port)?;
    let start = seconds(review.startup_seconds, 300)?;
    let generation_limit = seconds(review.generation_seconds, 600)?;
    let idle_limit = generation_idle_limit(review.generation_idle_seconds, generation_limit)?;
    let directory = private_dir(&review.private_dir)?;
    let binary = artifact(&review.llama_server, MAX_BINARY)?;
    let model = artifact(&review.model, MAX_MODEL)?;
    gguf::read_header(File::open(&model)?)?;
    let ssh_bin = artifact(&review.ssh.client, MAX_BINARY)?;
    let known_hosts = ssh_path(&review.ssh.known_hosts, false)?;
    let identity = ssh_path(&review.ssh.identity, true)?;
    let args = ssh_arguments(&review.ssh, &known_hosts, &identity)?;
    let gpu_layers = if review.local_device == "CPU" {
        review.repeating_layers + 1 - review.local_layers
    } else {
        review.repeating_layers + 1
    };
    let config = Config {
        executable: binary,
        model,
        private_dir: directory,
        port: review.server_port,
        profile: Profile {
            backend: if review.local_device == "CPU" {
                BackendRequest::Cpu
            } else {
                BackendRequest::Cuda
            },
            context: review.context,
            max_output: review.max_output,
            threads: u32::from(review.threads),
            gpu_layers: u32::from(gpu_layers),
            startup_deadline: start,
            generation_deadline: generation_limit,
        },
    };
    free_local(review.server_port)?;
    free_local(review.ssh.forward_port)?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(2))
        .build()
        .map_err(|_| failure("client initialization failed"))?;
    let comparison = if compare {
        Some(baseline(&config, &review, &prompt, &client).await?)
    } else {
        None
    };
    free_local(review.server_port)?;
    free_local(review.ssh.forward_port)?;
    let (api_key, key) = create_key(&config.private_dir)?;
    let managed = review.ssh.managed_worker.is_some();
    let mut ssh = command(&ssh_bin, &config.private_dir);
    ssh.args(args);
    if managed {
        ssh.stdin(Stdio::piped()).stdout(Stdio::piped());
    }
    let mut forward = ssh
        .spawn()
        .map_err(|_| failure("reviewed SSH forwarding could not start"))?;
    let control = forward.stdin.take();
    let mut receipts = forward.stdout.take();
    if managed && (control.is_none() || receipts.is_none()) {
        stop(&mut forward).await?;
        return Err(failure("managed worker control pipes unavailable"));
    }
    let forwarded = tokio::select! {
        signal = tokio::signal::ctrl_c() => signal.and(Err(failure("cancelled"))),
        status = async {
            if let Some(pipe) = &mut receipts {
                timeout(start, marker(pipe, READY_MARKER)).await
                    .map_err(|_| failure("managed worker startup timed out"))??;
            }
            local_ready_timeout(&mut forward, review.ssh.forward_port, Duration::from_secs(10)).await
        } => status,
    };
    if let Err(error) = forwarded {
        if let Err(cleanup) = finish_forward(&mut forward, control, receipts).await {
            return Err(io::Error::other(format!("{error}; {cleanup}")));
        }
        return Err(error);
    }
    let listener = AsyncListener::bind(SocketAddrV4::new(LOCAL, 0)).await;
    let listener = match listener {
        Ok(listener) => listener,
        Err(_) => {
            finish_forward(&mut forward, control, receipts).await?;
            return Err(failure("local payload monitor could not bind"));
        }
    };
    let proxy_port = match listener.local_addr() {
        Ok(addr) => addr.port(),
        Err(_) => {
            finish_forward(&mut forward, control, receipts).await?;
            return Err(failure("local payload monitor address is unavailable"));
        }
    };
    let (stop_proxy, proxy_stop) = oneshot::channel();
    let totals = Arc::new(Counters::default());
    let mut proxy = tokio::spawn(rpc_payload_proxy::serve(
        listener,
        review.ssh.forward_port,
        Arc::clone(&totals),
        review.relay_profile,
        proxy_stop,
    ));
    let child = model_command(&config, api_key.path(), &review, proxy_port).spawn();
    let mut child = match child {
        Ok(child) => child,
        Err(_) => {
            drop(stop_proxy);
            proxy.abort();
            finish_forward(&mut forward, control, receipts).await?;
            return Err(failure("reviewed llama-server could not start"));
        }
    };
    let Some(stderr) = child.stderr.take() else {
        drop(stop_proxy);
        proxy.abort();
        let closed_model = stop(&mut child).await;
        let closed_forward = finish_forward(&mut forward, control, receipts).await;
        closed_model?;
        closed_forward?;
        return Err(failure("missing runtime trace pipe"));
    };
    let (send, receive) = oneshot::channel();
    let log_task = tokio::spawn(collect(stderr, trace, send));
    let base = format!("http://127.0.0.1:{}", review.server_port);
    let started = Instant::now();
    let mut output = Capped(Vec::new());
    let mut proxy_ended = false;
    let run: io::Result<RunObservation> = tokio::select! {
        biased;
        signal = tokio::signal::ctrl_c() => signal.and(Err(failure("cancelled"))),
        status = forward.wait() => Err(failure(if status.is_ok() {
            "authenticated forwarding ended before generation completed"
        } else {
            "authenticated forwarding process could not be monitored"
        })),
        _ = &mut proxy => {
            proxy_ended = true;
            Err(failure("RPC payload monitor stopped before generation completed"))
        },
        result = async {
            let view = timeout(start, async {
                ready(&mut child, &client, &base, &key).await?;
                receive.await.map_err(|_| failure("reviewed layer split was not observed"))
            }).await.map_err(|_| failure("authenticated startup or placement timed out"))??;
            if child.try_wait()?.is_some() { return Err(failure("model exited before generation")); }
            let after_load = totals.snapshot();
            let gen_start = Instant::now();
            let load_ms = started.elapsed().as_millis();
            let phases = timeout(generation_limit, generate(&client, &base, &key, &config, &prompt,
                GenerationOptions { load_ms, deterministic: true, require_phase_timings: review.measure_native_phases, visible_idle_timeout: idle_limit, report_buffered_rpc_progress: true },
                &mut output))
                .await.map_err(|_| failure("generation timed out"))??;
            Ok(RunObservation {
                placement: view, load_ms, generation_ms: gen_start.elapsed().as_millis(),
                load: after_load, complete: totals.snapshot(), phases,
            })
        } => result,
    };
    let model_alive = child.try_wait();
    let forward_alive = forward.try_wait();
    let proxy_live = !proxy_ended && !proxy.is_finished();
    drop(stop_proxy);
    let monitor = if proxy_ended {
        Ok(())
    } else {
        match timeout(Duration::from_secs(3), &mut proxy).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(failure("RPC payload monitor failed")),
            Err(_) => {
                proxy.abort();
                Err(failure("RPC payload monitor did not stop"))
            }
        }
    };
    let closed_model = stop(&mut child).await;
    let closed_forward = finish_forward(&mut forward, control, receipts).await;
    let removed = api_key.close();
    closed_model?;
    removed?;
    if run.is_err() && matches!(closed_forward, Ok(true)) {
        // Only finish_forward authenticates the exact remote reaping receipt.
        eprintln!("rpc_failed_attempt_remote_child_reaped_v1");
    }
    let (run, worker_reaped) = after_remote_cleanup(run, closed_forward)?;
    let mut log_task = log_task;
    let logged = match timeout(Duration::from_secs(3), &mut log_task).await {
        Ok(result) => result.map_err(|_| failure("runtime trace task failed"))?,
        Err(_) => {
            log_task.abort();
            return Err(failure("runtime trace did not close"));
        }
    };
    let RunObservation {
        placement: view,
        load_ms,
        generation_ms,
        load,
        complete,
        phases,
    } = run;
    monitor?;
    if !proxy_live || model_alive?.is_some() || forward_alive?.is_some() {
        return Err(failure("one of the local children exited before cleanup"));
    }
    logged?;
    let request = complete.request_bytes.saturating_sub(load.request_bytes);
    let response = complete.response_bytes.saturating_sub(load.response_bytes);
    if request == 0 || response == 0 {
        return Err(failure(
            "no bidirectional RPC payload was observed during generation",
        ));
    }
    let remote = summarize(&output.0)?;
    if let Some((local_text, _, Some((local, _)))) = comparison.as_ref() {
        if !phases.is_some_and(|(remote, _)| local.same_work(remote))
            || local_text.hash != remote.hash
        {
            return Err(failure(
                "distributed benchmark did not match the reviewed local output and token work",
            ));
        }
    }
    let bytes_per_token = remote.completion_tokens.filter(|n| *n > 0).map(|tokens| {
        serde_json::json!({"payload_bytes": request + response, "reported_completion_tokens": tokens})
    });
    eprintln!(
        "{}",
        serde_json::json!({
            "measurement": "coordinator_loopback_payload_not_wire_bytes",
            "relay_profile": review.relay_profile.label(),
            "relay_tcp_nodelay": review.relay_profile.tcp_nodelay(),
            "relay_buffer_bytes_per_direction": review.relay_profile.buffer_bytes(),
            "relay_max_user_buffer_bytes": review.relay_profile.max_user_buffer_bytes(),
            "ssh_source_binding_requested": review.ssh.source_ipv4.is_some(),
            "ssh_loopback_fixture_requested": review.ssh.loopback_fixture,
            "ssh_liveness_profile": review.ssh.liveness.label(),
            "generation_idle_seconds": review.generation_idle_seconds,
            "ssh_server_alive_interval_s": review.ssh.liveness.interval(),
            "ssh_server_alive_count_max": SshLiveness::MISSES,
            "connections_through_generation": complete.connections,
            "load_ms": load_ms,
            "generation_wall_ms": generation_ms,
            "generation_phases": phases.map(phase_json),
            "load_request_write_calls": load.request_writes,
            "load_response_write_calls": load.response_writes,
            "generation_request_write_calls": complete.request_writes.saturating_sub(load.request_writes),
            "generation_response_write_calls": complete.response_writes.saturating_sub(load.response_writes),
            "generation_request_read_chunks": complete.request_chunks.saturating_sub(load.request_chunks),
            "generation_response_read_chunks": complete.response_chunks.saturating_sub(load.response_chunks),
            "load_request_bytes": load.request_bytes,
            "load_response_bytes": load.response_bytes,
            "generation_request_bytes": request,
            "generation_response_bytes": response,
            "generation_bytes_per_token_ratio": bytes_per_token,
        })
    );
    if let Some((local, local_ms, local_phases)) = comparison {
        eprintln!(
            "{}",
            serde_json::json!({
                "comparison": "exact_text_not_numerical_parity",
                "same_text": local.hash == remote.hash,
                "local_generation_ms": local_ms, "distributed_generation_ms": generation_ms,
                "local_phases": local_phases.map(phase_json),
                "local_prompt_tokens": local.prompt_tokens, "distributed_prompt_tokens": remote.prompt_tokens,
                "local_completion_tokens": local.completion_tokens,
                "distributed_completion_tokens": remote.completion_tokens,
            })
        );
    }
    let mut out = io::stdout().lock();
    out.write_all(&output.0)?;
    out.flush()?;
    eprintln!(
        "distributed_lab_complete local_layers={} remote_layers={} output_device={} remote_cleanup={}",
        view.local_layers,
        view.remote_layers,
        view.output_device,
        if worker_reaped {
            "direct_child_reaped"
        } else {
            "operator"
        },
    );
    Ok(())
}

pub(crate) async fn entry(args: &[OsString]) -> Option<io::Result<()>> {
    let action = args.first()?.to_str()?;
    if !matches!(
        action,
        "rpc-worker" | "rpc-worker-managed" | "rpc-chat" | "rpc-compare"
    ) {
        return None;
    }
    Some(
        async {
            if !cfg!(unix) {
                return Err(failure("the isolated RPC runtime profile is Unix-only"));
            }
            let [_, manifest, consent] = args else {
                return Err(failure("see --help"));
            };
            if consent != "--confirm-isolated-lab" {
                return Err(failure(
                    "explicit isolated laboratory confirmation is required",
                ));
            }
            let manifest = Path::new(manifest);
            if matches!(action, "rpc-worker" | "rpc-worker-managed") {
                return worker(read_manifest(manifest)?, action == "rpc-worker-managed").await;
            }
            let review = read_manifest(manifest)?;
            let mut prompt = String::new();
            io::stdin()
                .lock()
                .take((MAX_PROMPT_BYTES + 1) as u64)
                .read_to_string(&mut prompt)?;
            validate_prompt(&prompt).map_err(io::Error::other)?;
            chat(review, prompt, action == "rpc-compare").await
        }
        .await,
    )
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use tokio::io::AsyncWriteExt;

    fn known_peer() -> Ssh {
        Ssh {
            client: Artifact {
                path: "/p/ssh".into(),
                sha256: "1".repeat(64),
            },
            known_hosts: "/p/hosts".into(),
            identity: "/p/key".into(),
            host: Ipv4Addr::new(192, 168, 0, 2),
            source_ipv4: None,
            loopback_fixture: false,
            user: "rpc_worker".to_owned(),
            ssh_port: 22,
            liveness: SshLiveness::Standard,
            forward_port: 15052,
            worker_port: 50052,
            managed_worker: None,
        }
    }

    #[test]
    fn exact_private_forward_and_host_pin_have_no_remote_command_or_agent() {
        let args = ssh_arguments(&known_peer(), "/p/hosts", "/p/key").unwrap();
        assert!(args.contains(&"-N".to_owned()));
        assert!(args.contains(&"StrictHostKeyChecking=yes".to_owned()));
        assert!(args.contains(&"IdentityAgent=none".to_owned()));
        assert!(args.contains(&"PreferredAuthentications=publickey".to_owned()));
        assert!(args.contains(&"PasswordAuthentication=no".to_owned()));
        assert!(args.contains(&"KbdInteractiveAuthentication=no".to_owned()));
        assert!(args.contains(&"Compression=no".to_owned()));
        assert!(args.contains(&"ExitOnForwardFailure=yes".to_owned()));
        assert!(args.contains(&"127.0.0.1:15052:127.0.0.1:50052".to_owned()));
        assert_eq!(
            args.last().map(String::as_str),
            Some("rpc_worker@192.168.0.2")
        );
    }

    #[test]
    fn managed_ssh_uses_one_fixed_command_and_rejects_shell_metacharacters() {
        let mut peer = known_peer();
        peer.managed_worker = Some(RemoteWorker {
            launcher: "/opt/rust-ai/llama-probe".to_owned(),
            manifest: "/srv/isolated/worker.json".to_owned(),
        });
        let args = ssh_arguments(&peer, "/p/hosts", "/p/key").unwrap();
        assert!(!args.contains(&"-N".to_owned()));
        assert_eq!(
            args.last().map(String::as_str),
            Some(
                "exec /opt/rust-ai/llama-probe rpc-worker-managed /srv/isolated/worker.json --confirm-isolated-lab"
            )
        );
        peer.managed_worker.as_mut().unwrap().launcher = "/opt/w;id".to_owned();
        assert!(ssh_arguments(&peer, "/p/hosts", "/p/key").is_err());
        assert!(!safe_remote_path("/opt/../launcher"));
    }

    #[test]
    fn idle_limit_is_opt_in_bounded_and_shorter_than_the_overall_deadline() {
        let total = Duration::from_secs(15);
        assert_eq!(generation_idle_limit(None, total).unwrap(), None);
        assert_eq!(
            generation_idle_limit(Some(2), total).unwrap(),
            Some(Duration::from_secs(2))
        );
        for value in [0, 15, 16, 121] {
            assert!(generation_idle_limit(Some(value), total).is_err());
        }
        assert!(generation_idle_limit(Some(121), Duration::from_secs(600)).is_err());
    }

    #[test]
    fn preserves_interruption_and_unknown_remote_cleanup_without_publishing() {
        let combined = after_remote_cleanup::<()>(
            Err(failure("authenticated forwarding ended")),
            Err(failure("remote worker cleanup remains unconfirmed")),
        )
        .unwrap_err();
        assert_eq!(
            combined.to_string(),
            "authenticated forwarding ended; remote worker cleanup remains unconfirmed"
        );
        assert_eq!(after_remote_cleanup(Ok(1), Ok(true)).unwrap(), (1, true));
        assert!(after_remote_cleanup(Ok(1), Err(failure("unconfirmed"))).is_err());
    }

    #[test]
    fn loopback_fixture_requires_explicit_scope_managed_worker_and_nonprivileged_port() {
        let mut peer = known_peer();
        peer.host = LOCAL;
        peer.ssh_port = 22222;
        assert!(ssh_arguments(&peer, "/p/hosts", "/p/key").is_err());
        peer.loopback_fixture = true;
        assert!(ssh_arguments(&peer, "/p/hosts", "/p/key").is_err());
        peer.managed_worker = Some(RemoteWorker {
            launcher: "/lab/llama-probe".to_owned(),
            manifest: "/lab/worker.json".to_owned(),
        });
        let args = ssh_arguments(&peer, "/p/hosts", "/p/key").unwrap();
        assert!(args.contains(&"rpc_worker@127.0.0.1".to_owned()));
        assert!(args.contains(&"StrictHostKeyChecking=yes".to_owned()));
        peer.ssh_port = 22;
        assert!(ssh_arguments(&peer, "/p/hosts", "/p/key").is_err());
        peer.ssh_port = 22222;
        peer.host = Ipv4Addr::new(192, 168, 0, 2);
        assert!(ssh_arguments(&peer, "/p/hosts", "/p/key").is_err());
        peer.host = LOCAL;
        peer.source_ipv4 = Some(Ipv4Addr::new(192, 168, 0, 1));
        assert!(ssh_arguments(&peer, "/p/hosts", "/p/key").is_err());
    }

    #[test]
    fn fast_keepalive_changes_only_the_encrypted_probe_interval() {
        let mut peer = known_peer();
        let base = ssh_arguments(&peer, "/p/hosts", "/p/key").unwrap();
        peer.liveness = SshLiveness::Quick;
        let quick = ssh_arguments(&peer, "/p/hosts", "/p/key").unwrap();
        let changed: Vec<_> = base.iter().zip(&quick).filter(|(a, b)| a != b).collect();
        assert_eq!(base.len(), quick.len());
        assert_eq!(changed.len(), 1);
        assert_eq!(changed[0].0, "ServerAliveInterval=3");
        assert_eq!(changed[0].1, "ServerAliveInterval=1");
        assert!(quick.contains(&"ServerAliveCountMax=2".to_owned()));
        assert!(quick.contains(&"StrictHostKeyChecking=yes".to_owned()));
        assert!(serde_json::from_str::<SshLiveness>("\"surprise\"").is_err());
    }

    #[test]
    fn direct_link_binding_is_explicit_and_never_uses_a_public_or_peer_address() {
        let mut peer = known_peer();
        let base = ssh_arguments(&peer, "/p/hosts", "/p/key").unwrap();
        assert!(!base.contains(&"-b".to_owned()));
        peer.source_ipv4 = Some(Ipv4Addr::new(192, 168, 0, 1));
        let tuned = ssh_arguments(&peer, "/p/hosts", "/p/key").unwrap();
        assert!(
            tuned
                .windows(2)
                .any(|p| p[0] == "-b" && p[1] == "192.168.0.1")
        );
        assert!(tuned.contains(&"StrictHostKeyChecking=yes".to_owned()));
        for refused in [
            Ipv4Addr::UNSPECIFIED,
            Ipv4Addr::LOCALHOST,
            Ipv4Addr::new(192, 168, 0, 2),
            Ipv4Addr::new(8, 8, 8, 8),
        ] {
            peer.source_ipv4 = Some(refused);
            assert!(ssh_arguments(&peer, "/p/hosts", "/p/key").is_err());
        }
    }

    #[test]
    fn refuses_public_peers_and_option_like_usernames() {
        let mut peer = known_peer();
        peer.host = Ipv4Addr::new(8, 8, 8, 8);
        assert!(ssh_arguments(&peer, "/p/hosts", "/p/key").is_err());
        peer.host = Ipv4Addr::new(192, 168, 0, 2);
        peer.user = "-oProxyCommand".to_owned();
        assert!(ssh_arguments(&peer, "/p/hosts", "/p/key").is_err());
        peer.user = "trusted".to_owned();
        peer.forward_port = 80;
        assert!(ssh_arguments(&peer, "/p/hosts", "/p/key").is_err());
    }

    #[test]
    fn artifact_digest_and_manifest_mode_are_enforced() {
        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("artifact");
        fs::write(&binary, b"reviewed native artifact fixture").unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o600)).unwrap();
        let seal = Artifact {
            path: binary.clone(),
            sha256: format!("{:x}", Sha256::digest(b"reviewed native artifact fixture")),
        };
        assert_eq!(artifact(&seal, MAX_BINARY).unwrap(), binary);
        fs::write(&binary, b"changed").unwrap();
        assert!(artifact(&seal, MAX_BINARY).is_err());
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read_manifest::<Chat>(&binary).is_err());
        assert!(source("master").is_err());
    }

    #[tokio::test]
    async fn collects_fractured_trace_then_drains_without_disclosing_runtime_logs() {
        let (mut output, input) = tokio::io::duplex(128);
        let (tx, rx) = oneshot::channel();
        let trace = Trace::new("CPU", "RPC0", 2, 1).unwrap();
        let capture = tokio::spawn(collect(input, trace, tx));
        output
            .write_all(b"load_tensors: layer 0 assigned ")
            .await
            .unwrap();
        output
            .write_all(b"to device CPU, is_swa = 0\n")
            .await
            .unwrap();
        output
            .write_all(b"load_tensors: layer 1 assigned to device RPC0, is_swa = 1\n")
            .await
            .unwrap();
        output
            .write_all(b"load_tensors: layer 2 assigned to device RPC0, is_swa = 0\n")
            .await
            .unwrap();
        let report = rx.await.unwrap();
        assert_eq!(report.remote_layers, 1);
        output
            .write_all(b"sensitive model log deliberately not copied\n")
            .await
            .unwrap();
        output.shutdown().await.unwrap();
        assert!(capture.await.unwrap().is_ok());
    }

    #[tokio::test]
    async fn incomplete_observation_never_opens_prompt_gate() {
        let (mut output, input) = tokio::io::duplex(128);
        let (tx, rx) = oneshot::channel();
        let trace = Trace::new("CPU", "RPC0", 2, 1).unwrap();
        let capture = tokio::spawn(collect(input, trace, tx));
        output
            .write_all(b"load_tensors: layer 0 assigned to device CPU, is_swa = 0\n")
            .await
            .unwrap();
        output.shutdown().await.unwrap();
        assert!(rx.await.is_err());
        assert!(capture.await.unwrap().is_err());
    }

    #[test]
    fn output_is_bounded_and_comparison_ignores_stream_chunking() {
        let mut cap = Capped(Vec::new());
        assert!(
            cap.write_all(&vec![0; crate::reviewed_probe::MAX_OUTPUT + 1])
                .is_err()
        );
        assert!(cap.0.is_empty());
        let a =
            summarize(b"{\"type\":\"text\",\"content\":\"ab\"}\n{\"type\":\"done\"}\n").unwrap();
        let b = summarize(b"{\"type\":\"text\",\"content\":\"a\"}\n{\"type\":\"text\",\"content\":\"b\"}\n{\"type\":\"done\"}\n").unwrap();
        assert_eq!(a, b);
    }
}
