//! Explicit one-shot F00c probe, not the product daemon or a service API.
use ai_runtime::{
    BackendRequest, MAX_PROMPT_BYTES, Profile, ReportedUsage, StreamEvent, validate_prompt,
};
use ai_runtime_llamacpp::{gguf, phase_timings::PhaseTimings, sse::Decoder};
use reqwest::{Client, StatusCode};
use serde_json::json;
use std::{
    env,
    ffi::OsString,
    fmt::Write as _,
    fs::File,
    io::{self, Read, Write},
    net::{Ipv4Addr, TcpListener},
    path::{Path, PathBuf},
    process::{ExitCode, Stdio},
    time::{Duration, Instant},
};
use tokio::{
    process::{Child, Command},
    time::{sleep, timeout},
};

#[cfg(feature = "arc-lab")]
mod arc_generation;
#[cfg(any(feature = "arc-lab", feature = "rpc-lab-runner"))]
mod reviewed_probe;

#[cfg(feature = "rpc-lab-runner")]
mod distributed_probe;

const ALIAS: &str = "lab-local";
const HELP: &str = "llama-probe chat <trusted-llama-server> <trusted-gguf> <private-dir> <cpu|cuda> <port> <context> <max-output> <threads> <gpu-layers> <startup-seconds> <generation-seconds> < prompt.txt\n\nLaboratory only. Inspect the pinned runtime and model first. Backend requested is not proof of actual placement. No daemon or production API. JSONL events on stdout. Timings on stderr.\n";

fn failure(message: &'static str) -> io::Error {
    io::Error::other(message)
}

fn number<T: std::str::FromStr>(arg: &OsString) -> io::Result<T> {
    arg.to_str()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| failure("invalid numeric argument"))
}

struct Config {
    executable: PathBuf,
    model: PathBuf,
    private_dir: PathBuf,
    port: u16,
    profile: Profile,
}

impl Config {
    fn parse(args: &[OsString]) -> io::Result<Self> {
        let [
            command,
            executable,
            model,
            dir,
            backend,
            port,
            context,
            output,
            threads,
            layers,
            startup,
            generation,
        ] = args
        else {
            return Err(failure("invalid arguments; use --help"));
        };
        if command != "chat" {
            return Err(failure("invalid command"));
        }
        let backend = match backend.to_str() {
            Some("cpu") => BackendRequest::Cpu,
            Some("cuda") => BackendRequest::Cuda,
            _ => return Err(failure("unsupported laboratory backend")),
        };
        let profile = Profile {
            backend,
            context: number(context)?,
            max_output: number(output)?,
            threads: number(threads)?,
            gpu_layers: number(layers)?,
            startup_deadline: Duration::from_secs(number(startup)?),
            generation_deadline: Duration::from_secs(number(generation)?),
        }
        .validate()
        .map_err(io::Error::other)?;
        let port = number(port)?;
        if port < 1024 {
            return Err(failure("choose a non-privileged loopback port"));
        }
        let executable = Path::new(executable).canonicalize()?;
        let model = Path::new(model).canonicalize()?;
        let private_dir = Path::new(dir).canonicalize()?;
        if !executable.is_file() || !model.is_file() || !private_dir.is_dir() {
            return Err(failure("runtime/model/private directory not found"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if private_dir.metadata()?.permissions().mode() & 0o077 != 0 {
                return Err(failure(
                    "private directory must not grant group or other permissions",
                ));
            }
        }
        // Windows ACL and trusted parent-directory checks are manual F00c requirements.
        gguf::read_header(File::open(&model)?)?;
        Ok(Self {
            executable,
            model,
            private_dir,
            port,
            profile,
        })
    }

    fn command(&self, key_file: &Path) -> Command {
        let mut command = Command::new(&self.executable);
        command
            .arg("--model")
            .arg(&self.model)
            .args(["--host", "127.0.0.1", "--port"])
            .arg(self.port.to_string())
            .args([
                "--alias",
                ALIAS,
                "--parallel",
                "1",
                "--no-webui",
                "--api-key-file",
            ])
            .arg(key_file)
            .arg("--ctx-size")
            .arg(self.profile.context.to_string())
            .arg("--threads")
            .arg(self.profile.threads.to_string())
            .arg("--n-gpu-layers")
            .arg(self.profile.gpu_layers.to_string())
            .current_dir(&self.private_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        // Do not allow inherited llama option overrides or cloud tokens in this probe.
        // Preserve only variables necessary for native loader and local OS operation.
        command.env_clear();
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
            if let Some(value) = env::var_os(name) {
                command.env(name, value);
            }
        }
        command
    }
}

fn create_key(dir: &Path) -> io::Result<(tempfile::NamedTempFile, String)> {
    let mut random = [0_u8; 32];
    getrandom::fill(&mut random).map_err(|_| failure("OS random source unavailable"))?;
    let mut token = String::with_capacity(64);
    for byte in random {
        write!(&mut token, "{byte:02x}").map_err(|_| failure("cannot format key"))?;
    }
    let mut file = tempfile::Builder::new()
        .prefix("llama-probe-key-")
        .tempfile_in(dir)?;
    writeln!(file, "{token}")?;
    file.flush()?;
    Ok((file, token))
}

async fn ready(child: &mut Child, client: &Client, base: &str, key: &str) -> io::Result<()> {
    loop {
        if child.try_wait()?.is_some() {
            return Err(failure(
                "runtime exited before readiness; inspect upstream separately",
            ));
        }
        let response = client
            .get(format!("{base}/health"))
            .timeout(Duration::from_secs(2))
            .send()
            .await;
        match response {
            Ok(response) if response.status() == StatusCode::OK => {
                // Health and model listings may be public in some versions. Challenge
                // the generation route with a harmless synthetic request, never the prompt.
                let denied = client.post(format!("{base}/v1/chat/completions"))
                    .timeout(Duration::from_secs(2))
                    .json(&json!({"model":ALIAS,"messages":[{"role":"user","content":"auth probe"}],"max_tokens":1,"stream":false}))
                    .send().await.map_err(|_| failure("auth probe failed"))?;
                if !matches!(
                    denied.status(),
                    StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
                ) {
                    return Err(failure(
                        "runtime does not enforce expected generation authentication",
                    ));
                }
                let allowed = client
                    .get(format!("{base}/v1/models"))
                    .timeout(Duration::from_secs(2))
                    .bearer_auth(key)
                    .send()
                    .await
                    .map_err(|_| failure("model discovery failed"))?;
                if allowed.status() != StatusCode::OK || child.try_wait()?.is_some() {
                    return Err(failure("authenticated model endpoint not ready"));
                }
                return Ok(());
            }
            Ok(response) if response.status() == StatusCode::SERVICE_UNAVAILABLE => {}
            Ok(_) => return Err(failure("unexpected runtime health status")),
            Err(error) if error.is_connect() || error.is_timeout() => {}
            Err(_) => return Err(failure("health transport failed")),
        }
        sleep(Duration::from_millis(200)).await;
    }
}

struct GenerationOptions {
    load_ms: u128,
    deterministic: bool,
    visible_idle_timeout: Option<Duration>,
    report_buffered_rpc_progress: bool,
    require_phase_timings: bool,
}

struct TextProgress {
    timeout: Option<Duration>,
    deadline: Option<tokio::time::Instant>,
}

impl TextProgress {
    fn new(timeout: Option<Duration>) -> Self {
        Self {
            timeout,
            deadline: None,
        }
    }

    fn observe(&mut self, event: &StreamEvent, now: impl FnOnce() -> tokio::time::Instant) -> bool {
        if !matches!(event, StreamEvent::Text { content } if !content.is_empty()) {
            return false;
        }
        if let Some(timeout) = self.timeout {
            self.deadline = Some(now() + timeout);
        }
        true
    }
}

async fn generate(
    client: &Client,
    base: &str,
    key: &str,
    config: &Config,
    prompt: &str,
    options: GenerationOptions,
    output: &mut impl Write,
) -> io::Result<Option<(PhaseTimings, u128)>> {
    let started = Instant::now();
    let mut request = json!({"model": ALIAS, "messages": [{"role":"user","content":prompt}],
        "stream":true,"stream_options":{"include_usage":true},"max_tokens":config.profile.max_output});
    if options.deterministic {
        request["temperature"] = json!(0);
        request["seed"] = json!(0);
    }
    if options.require_phase_timings {
        request["cache_prompt"] = json!(false);
        request["timings_per_token"] = json!(false);
    }
    let mut response = client
        .post(format!("{base}/v1/chat/completions"))
        .bearer_auth(key)
        .json(&request)
        .send()
        .await
        .map_err(|_| failure("chat transport failed"))?;
    if !response.status().is_success() {
        return Err(failure("runtime rejected chat request"));
    }
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok());
    if !content_type.is_some_and(|v| {
        v.split(';')
            .next()
            .is_some_and(|m| m.trim().eq_ignore_ascii_case("text/event-stream"))
    }) {
        return Err(failure("runtime did not return SSE"));
    }
    let mut decoder = if options.require_phase_timings {
        Decoder::with_pinned_timings()
    } else {
        Decoder::default()
    };
    let mut first_text_ms = None;
    let mut usage: Option<ReportedUsage> = None;
    let mut progress = TextProgress::new(options.visible_idle_timeout);
    loop {
        let part = if let Some(deadline) = progress.deadline {
            // Poll the deadline first, so transport chatter cannot defer it.
            tokio::select! {
                biased;
                _ = tokio::time::sleep_until(deadline) => {
                    return Err(failure("distributed generation stopped making text progress"));
                }
                next = response.chunk() => next,
            }
        } else {
            response.chunk().await
        };
        let Some(chunk) = part.map_err(|_| failure("stream transport interrupted"))? else {
            break;
        };
        decoder.push(&chunk, |event| {
            if progress.observe(&event, tokio::time::Instant::now) && first_text_ms.is_none() {
                first_text_ms = Some(started.elapsed().as_millis());
                if options.report_buffered_rpc_progress {
                    // Metadata only: stdout remains uncommitted until the
                    // stream and transport both pass their cleanup gates.
                    eprintln!("rpc_first_text_buffered_v1");
                }
            }
            if let StreamEvent::Usage { usage: reported } = &event {
                usage = Some(*reported);
            }
            // JSONL escapes terminal control characters; no untrusted raw ANSI output.
            serde_json::to_writer(&mut *output, &event).map_err(io::Error::other)?;
            writeln!(output)?;
            output.flush()
        })?;
    }
    let phases = if options.require_phase_timings {
        let sample = decoder.finish_measured()?;
        if sample.generated_tokens > u64::from(config.profile.max_output)
            || sample.prompt_tokens + sample.generated_tokens > u64::from(config.profile.context)
        {
            return Err(failure(
                "native phase measurements exceed the reviewed benchmark budget",
            ));
        }
        let visible = first_text_ms
            .ok_or_else(|| failure("measured generation requires visible generated text"))?;
        Some((sample, visible))
    } else {
        decoder.finish()?;
        None
    };
    if let Some((sample, visible)) = phases {
        eprintln!(
            "{}",
            json!({
                "measurement": "pinned_llama_cpp_reported_phases",
                "backend_requested": config.profile.backend,
                "prefill_ms": sample.prefill_ms,
                "decode_ms": sample.decode_ms,
                "prompt_tokens": sample.prompt_tokens,
                "generated_tokens": sample.generated_tokens,
                "first_visible_text_ms": visible,
            })
        );
    }
    eprintln!(
        "{}",
        json!({"backend_requested": config.profile.backend,"backend_effective":null,
        "load_and_auth_ms":options.load_ms,"first_text_ms":first_text_ms,"generation_ms":started.elapsed().as_millis(),
        "usage_reported":usage,"status":"stream_complete"})
    );
    Ok(phases)
}

async fn stop(child: &mut Child) -> io::Result<()> {
    if child.try_wait()?.is_none() {
        child.start_kill()?;
    }
    timeout(Duration::from_secs(5), child.wait())
        .await
        .map_err(|_| failure("runtime cleanup timeout"))??;
    Ok(())
}

async fn run(config: Config, prompt: String) -> io::Result<()> {
    let client = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(2))
        .build()
        .map_err(|_| failure("HTTP client init failed"))?;
    // Fail on occupied port; a bind race remains until child takes ownership (lab gate).
    let probe = TcpListener::bind((Ipv4Addr::LOCALHOST, config.port))?;
    let (key_file, key) = create_key(&config.private_dir)?;
    let base = format!("http://127.0.0.1:{}", config.port);
    let start = Instant::now();
    drop(probe);
    let mut child = config.command(key_file.path()).spawn()?;
    let result = tokio::select! {
        biased;
        signal = tokio::signal::ctrl_c() => match signal {
            Ok(()) => Err(io::Error::new(io::ErrorKind::Interrupted, "probe cancelled")),
            Err(_) => Err(failure("cannot listen for cancellation")),
        },
        result = async {
            timeout(config.profile.startup_deadline, ready(&mut child, &client, &base, &key)).await
                .map_err(|_| failure("runtime startup deadline exceeded"))??;
            let load_ms = start.elapsed().as_millis();
            timeout(config.profile.generation_deadline, generate(&client, &base, &key, &config, &prompt,
                GenerationOptions { load_ms, deterministic: false, require_phase_timings: false, visible_idle_timeout: None, report_buffered_rpc_progress: false }, &mut io::stdout())).await
                .map_err(|_| failure("generation deadline exceeded"))?
        } => result,
    };
    // Explicit kill + reap on every path after successful spawn. Kill-on-drop is fallback.
    let stopped = stop(&mut child).await;
    let removed = key_file.close();
    stopped?;
    removed?;
    result.map(|_| ())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let args: Vec<OsString> = env::args_os().skip(1).collect();
    #[cfg(feature = "arc-lab")]
    if let Some(result) = arc_generation::entry(&args).await {
        return match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("llama-probe Arc: {error}");
                ExitCode::FAILURE
            }
        };
    }
    #[cfg(feature = "rpc-lab-runner")]
    if let Some(result) = distributed_probe::entry(&args).await {
        return match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("llama-probe distributed: {error}");
                ExitCode::FAILURE
            }
        };
    }
    if args.is_empty() || (args.len() == 1 && args[0] == "--help") {
        print!("{HELP}");
        #[cfg(feature = "rpc-lab-runner")]
        println!("{}", distributed_probe::HELP);
        #[cfg(feature = "arc-lab")]
        println!("{}", arc_generation::HELP);
        return ExitCode::SUCCESS;
    }
    let result = async {
        let config = Config::parse(&args)?;
        let mut prompt = String::new();
        io::stdin()
            .lock()
            .take((MAX_PROMPT_BYTES + 1) as u64)
            .read_to_string(&mut prompt)?;
        validate_prompt(&prompt).map_err(io::Error::other)?;
        run(config, prompt).await
    }
    .await;
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("llama-probe: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod text_progress_tests {
    use super::*;

    #[test]
    fn only_nonempty_text_arms_or_renews_a_reviewed_idle_deadline() {
        let now = tokio::time::Instant::now();
        let limit = Duration::from_secs(2);
        let mut clock = TextProgress::new(Some(limit));
        assert_eq!(clock.deadline, None);
        assert!(!clock.observe(&StreamEvent::Done, || now));
        assert!(!clock.observe(
            &StreamEvent::Text {
                content: String::new()
            },
            || now
        ));
        assert_eq!(clock.deadline, None);
        let text = StreamEvent::Text {
            content: "x".to_owned(),
        };
        assert!(clock.observe(&text, || now));
        let next = now + Duration::from_secs(1);
        assert!(!clock.observe(
            &StreamEvent::Finish {
                reason: "stop".to_owned()
            },
            || next
        ));
        assert!(!clock.observe(
            &StreamEvent::Usage {
                usage: ReportedUsage {
                    prompt_tokens: Some(1),
                    completion_tokens: Some(1),
                    total_tokens: Some(2)
                },
            },
            || next
        ));
        assert_eq!(clock.deadline, Some(now + limit));
        assert!(clock.observe(&text, || next));
        assert_eq!(clock.deadline, Some(next + limit));
        let mut disabled = TextProgress::new(None);
        assert!(disabled.observe(&text, || now));
        assert_eq!(disabled.deadline, None);
    }
}
