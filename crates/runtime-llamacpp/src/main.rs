//! Explicit one-shot F00c probe, not the product daemon or a service API.
use ai_runtime::{BackendRequest, MAX_PROMPT_BYTES, Profile, validate_prompt};
use ai_runtime_llamacpp::{gguf, inference_probe::{Endpoint, Readiness}};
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
use tokio::{process::{Child, Command}, time::{sleep, timeout}};

const ALIAS: &str = "lab-local";
const HELP: &str = "llama-probe chat <trusted-llama-server> <trusted-gguf> <private-dir> <cpu|cuda> <port> <context> <max-output> <threads> <gpu-layers> <startup-seconds> <generation-seconds> < prompt.txt\n\nLaboratory only. Inspect the pinned runtime and model first. Backend requested is not proof of actual placement. No daemon or production API. JSONL events on stdout. Timings on stderr.\n";

fn failure(message: &'static str) -> io::Error {
    io::Error::other(message)
}

fn number<T: std::str::FromStr>(arg: &OsString) -> io::Result<T> {
    arg.to_str().and_then(|s| s.parse().ok()).ok_or_else(|| failure("invalid numeric argument"))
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
        let [command, executable, model, dir, backend, port, context, output, threads, layers, startup, generation] = args else {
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
        }.validate().map_err(io::Error::other)?;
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
                return Err(failure("private directory must not grant group or other permissions"));
            }
        }
        // Windows ACL and trusted parent-directory checks are manual F00c requirements.
        gguf::read_header(File::open(&model)?)?;
        Ok(Self { executable, model, private_dir, port, profile })
    }

    fn command(&self, key_file: &Path) -> Command {
        let mut command = Command::new(&self.executable);
        command
            .arg("--model").arg(&self.model)
            .args(["--host", "127.0.0.1", "--port"]).arg(self.port.to_string())
            .args(["--alias", ALIAS, "--parallel", "1", "--no-webui", "--api-key-file"]).arg(key_file)
            .arg("--ctx-size").arg(self.profile.context.to_string())
            .arg("--threads").arg(self.profile.threads.to_string())
            .arg("--n-gpu-layers").arg(self.profile.gpu_layers.to_string())
            .current_dir(&self.private_dir)
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
            .kill_on_drop(true);
        // Do not allow inherited llama option overrides or cloud tokens in this probe.
        // Preserve only variables necessary for native loader and local OS operation.
        command.env_clear();
        for name in ["PATH", "SystemRoot", "WINDIR", "TEMP", "TMP", "TMPDIR", "LD_LIBRARY_PATH", "CUDA_VISIBLE_DEVICES"] {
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
    let mut file = tempfile::Builder::new().prefix("llama-probe-key-").tempfile_in(dir)?;
    writeln!(file, "{token}")?;
    file.flush()?;
    Ok((file, token))
}

async fn ready(child: &mut Child, endpoint: &Endpoint) -> io::Result<()> {
    loop {
        if child.try_wait()?.is_some() {
            return Err(failure("runtime exited before readiness; inspect upstream separately"));
        }
        if endpoint.ready_once().await? == Readiness::Ready {
            if child.try_wait()?.is_some() { return Err(failure("runtime exited during readiness")); }
            return Ok(());
        }
        sleep(Duration::from_millis(200)).await;
    }
}

async fn generate(endpoint: &Endpoint, config: &Config, prompt: &str, load_ms: u128) -> io::Result<()> {
    let mut output = io::stdout();
    let result = endpoint.generate(prompt, config.profile.max_output, config.profile.generation_deadline, |event| {
        serde_json::to_writer(&mut output, &event).map_err(io::Error::other)?;
        writeln!(output)?;
        output.flush()
    }).await?;
    eprintln!("{}", json!({"backend_requested": config.profile.backend,"backend_effective":null,
        "load_and_auth_ms":load_ms,"first_text_ms":result.first_text_micros.map(|n| n / 1000),
        "generation_ms":result.elapsed_micros / 1000,"usage_reported":result.usage_reported,
        "status":"stream_complete"}));
    Ok(())
}

async fn stop(child: &mut Child) -> io::Result<()> {
    if child.try_wait()?.is_none() {
        child.start_kill()?;
    }
    timeout(Duration::from_secs(5), child.wait()).await
        .map_err(|_| failure("runtime cleanup timeout"))??;
    Ok(())
}

async fn run(config: Config, prompt: String) -> io::Result<()> {
    // Fail on occupied port; a bind race remains until child takes ownership (lab gate).
    let probe = TcpListener::bind((Ipv4Addr::LOCALHOST, config.port))?;
    let (key_file, key) = create_key(&config.private_dir)?;
    let endpoint = Endpoint::new(config.port, ALIAS, key)?;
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
            timeout(config.profile.startup_deadline, ready(&mut child, &endpoint)).await
                .map_err(|_| failure("runtime startup deadline exceeded"))??;
            let load_ms = start.elapsed().as_millis();
            generate(&endpoint, &config, &prompt, load_ms).await
        } => result,
    };
    // Explicit kill + reap on every path after successful spawn. Kill-on-drop is fallback.
    let stopped = stop(&mut child).await;
    let removed = key_file.close();
    stopped?;
    removed?;
    result
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let args: Vec<OsString> = env::args_os().skip(1).collect();
    if args.is_empty() || (args.len() == 1 && args[0] == "--help") {
        print!("{HELP}");
        return ExitCode::SUCCESS;
    }
    let result = async {
        let config = Config::parse(&args)?;
        let mut prompt = String::new();
        io::stdin().lock().take((MAX_PROMPT_BYTES + 1) as u64).read_to_string(&mut prompt)?;
        validate_prompt(&prompt).map_err(io::Error::other)?;
        run(config, prompt).await
    }.await;
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("llama-probe: {error}");
            ExitCode::FAILURE
        }
    }
}
