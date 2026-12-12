//! Single-host F22 test, independent of production dispatch and distributed RPC.
#[path = "arc_generation/identity.rs"]
mod identity;

use super::reviewed_probe::{Capped, TextSummary, collect, summarize};
use super::{Config, GenerationOptions, create_key, failure, generate, ready, stop};
use ai_runtime::native_probe::{Helper, read_reviewed_capture, reviewed_directory, reviewed_file};
use ai_runtime::{BackendRequest, MAX_PROMPT_BYTES, Profile, validate_prompt};
use ai_runtime_llamacpp::{
    arc_probe::{self, Backend, Capture},
    phase_timings::PhaseTimings,
    rpc_layer_trace::{Trace, UPSTREAM_COMMIT},
};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, TcpListener};
use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::{sync::oneshot, time::timeout};

pub const HELP: &str = "llama-probe arc-compare <private-manifest.json> --confirm-isolated-lab < prompt.txt\nSee docs/arc-gguf-lab.md. An observed device label is not physical Intel attestation.";
const MAX_MANIFEST: usize = 16 * 1024;
const MAX_MODEL: u64 = 128 << 30;
const MAX_METADATA: u64 = 128 << 20;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Artifact {
    path: PathBuf,
    sha256: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    source_commit: String,
    llama_server: Artifact,
    model: Artifact,
    arc_graph: Artifact,
    arc_helper: Artifact,
    pci_review: Artifact,
    device: String,
    runtime_id: String,
    private_dir: PathBuf,
    port: u16,
    context: u32,
    max_output: u32,
    threads: u32,
    startup_seconds: u64,
    generation_seconds: u64,
    repetitions: Option<u8>,
}

struct Reviewed {
    config: Config,
    device: String,
    blocks: u16,
    binding: identity::Binding,
    repetitions: u8,
}

fn allowed_device(name: &str) -> bool {
    name.strip_prefix("Vulkan").is_some_and(|id| {
        id.parse::<u8>()
            .is_ok_and(|n| n < 32 && n.to_string() == id)
    })
}

fn check_evidence(data: &[u8], device: &str, id: &str) -> io::Result<arc_probe::Device> {
    let capture = arc_probe::parse(data).map_err(|_| failure("invalid Arc graph evidence"))?;
    let Capture::Graph(graph) = capture else {
        return Err(failure("Arc graph evidence required"));
    };
    if graph.revision().as_str() != UPSTREAM_COMMIT
        || graph.variant() != Backend::Vulkan
        || graph.device().backend != Backend::Vulkan
        || graph.device().name != device
        || graph.device().runtime_id.as_deref() != Some(id)
    {
        return Err(failure(
            "Arc graph evidence does not match the reviewed Vulkan identity",
        ));
    }
    arc_probe::verify(&graph, 0.0).map_err(|_| failure("Arc graph numeric evidence rejected"))?;
    Ok(graph.device().clone())
}

impl Reviewed {
    fn load(path: &OsStr) -> io::Result<Self> {
        let data = read_reviewed_capture(path, MAX_MANIFEST)?;
        let m: Manifest = serde_json::from_slice(&data)
            .map_err(|_| failure("invalid Arc generation manifest"))?;
        if m.source_commit != UPSTREAM_COMMIT
            || !allowed_device(&m.device)
            || !identity::canonical_pci_id(&m.runtime_id)
            || m.port < 1024
        {
            return Err(failure(
                "invalid pinned revision, Vulkan identity or loopback port",
            ));
        }
        let repetitions = m.repetitions.unwrap_or(1);
        if !(1..=5).contains(&repetitions) {
            return Err(failure(
                "Arc laboratory repetitions must be between 1 and 5",
            ));
        }
        let private_dir = reviewed_directory(m.private_dir.as_os_str())?;
        let (evidence, graph_hash) = reviewed_file(
            m.arc_graph.path.as_os_str(),
            OsStr::new(&m.arc_graph.sha256),
            1..=arc_probe::MAX_CAPTURE as u64,
        )?;
        let evidence = read_reviewed_capture(evidence.as_os_str(), arc_probe::MAX_CAPTURE)?;
        use sha2::{Digest, Sha256};
        if <[u8; 32]>::from(Sha256::digest(&evidence)) != graph_hash {
            return Err(failure("Arc graph evidence changed during read"));
        }
        let device = check_evidence(&evidence, &m.device, &m.runtime_id)?;

        let arc = Helper::reviewed(
            m.arc_helper.path.as_os_str(),
            OsStr::new(&m.arc_helper.sha256),
            private_dir.as_os_str(),
            OsStr::new("15"),
        )?;
        let server = Helper::reviewed(
            m.llama_server.path.as_os_str(),
            OsStr::new(&m.llama_server.sha256),
            private_dir.as_os_str(),
            OsStr::new("15"),
        )?;
        let executable = server.executable().to_owned();
        let binding = identity::Binding::reviewed(
            device,
            &m.pci_review.path,
            &m.pci_review.sha256,
            arc,
            server,
        )?;
        let (model, _) = reviewed_file(
            m.model.path.as_os_str(),
            OsStr::new(&m.model.sha256),
            1..=MAX_MODEL,
        )?;
        let blocks = ai_gguf_format::read_llama_block_count(File::open(&model)?, MAX_METADATA)?;
        let profile = Profile {
            backend: BackendRequest::Vulkan,
            context: m.context,
            max_output: m.max_output,
            threads: m.threads,
            gpu_layers: blocks
                .checked_add(1)
                .ok_or_else(|| failure("invalid model layer count"))?,
            startup_deadline: Duration::from_secs(m.startup_seconds),
            generation_deadline: Duration::from_secs(m.generation_seconds),
        }
        .validate()
        .map_err(io::Error::other)?;
        let blocks = u16::try_from(blocks).map_err(|_| failure("invalid model layer count"))?;
        Ok(Self {
            config: Config {
                executable,
                model,
                private_dir,
                port: m.port,
                profile,
            },
            device: m.device,
            blocks,
            binding,
            repetitions,
        })
    }
}

struct Sample {
    output: Vec<u8>,
    text: TextSummary,
    startup_ms: u128,
    generation_ms: u128,
    phases: PhaseTimings,
    first_visible_text_ms: u128,
}

async fn sample(
    config: &Config,
    selection: &str,
    expected_device: &str,
    blocks: u16,
    prompt: &str,
    client: &Client,
) -> io::Result<Sample> {
    let trace = Trace::for_single_device(expected_device, blocks)?;
    let probe = TcpListener::bind((Ipv4Addr::LOCALHOST, config.port))?;
    let (key_file, key) = create_key(&config.private_dir)?;
    let base = format!("http://127.0.0.1:{}", config.port);
    let start = Instant::now();
    drop(probe);

    let mut child = config
        .command(key_file.path())
        .env_remove("CUDA_VISIBLE_DEVICES")
        .env("LC_ALL", "C")
        .args([
            "--device",
            selection,
            "--fit",
            "off",
            "--no-context-shift",
            "--no-agent",
            "--no-ui-mcp-proxy",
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
        .stderr(Stdio::piped())
        .spawn()?;
    let Some(stderr) = child.stderr.take() else {
        stop(&mut child).await?;
        return Err(failure("missing runtime trace pipe"));
    };
    let (send, receive) = oneshot::channel();
    let mut trace_task = tokio::spawn(collect(stderr, trace, send));
    let mut task_ended = false;
    let mut output = Capped(Vec::new());
    let result: io::Result<(u128, u128, PhaseTimings, u128)> = tokio::select! {
        biased;
        signal = tokio::signal::ctrl_c() => signal.and(Err(failure("Arc laboratory probe cancelled"))),
        trace = &mut trace_task => {
            task_ended = true;
            trace.map_err(|_| failure("runtime trace task failed")).and_then(|status| status.and(Err(failure("runtime trace ended before generation completed"))))
        },
        result = async {
            timeout(config.profile.startup_deadline, async {
                let (_, placed) = tokio::try_join!(
                    ready(&mut child, client, &base, &key),
                    async { receive.await.map_err(|_| failure("complete reviewed placement not observed")) }
                )?;
                if placed.local_layers != blocks || placed.remote_layers != 0
                    || placed.output_device != expected_device || child.try_wait()?.is_some()
                {
                    return Err(failure("reviewed placement not usable"));
                }
                Ok(())
            }).await.map_err(|_| failure("Arc placement or startup deadline exceeded"))??;
            let load_ms = start.elapsed().as_millis();
            let generating = Instant::now();
            let (phases, visible) = timeout(config.profile.generation_deadline, generate(client, &base, &key, config, prompt,
                GenerationOptions { load_ms, deterministic: true, require_phase_timings: true, visible_idle_timeout: None, report_buffered_rpc_progress: false }, &mut output
            )).await.map_err(|_| failure("Arc generation deadline exceeded"))??
                .ok_or_else(|| failure("missing native Arc phase timings"))?;
            Ok((load_ms,generating.elapsed().as_millis(),phases,visible))
        } => result,
    };
    let closed = stop(&mut child).await;
    let key_removed = key_file.close();
    let trace_closed = if task_ended {
        Ok(())
    } else {
        match timeout(Duration::from_secs(3), &mut trace_task).await {
            Ok(joined) => joined.map_err(|_| failure("runtime trace task failed"))?,
            Err(_) => {
                trace_task.abort();
                Err(failure("runtime trace did not close"))
            }
        }
    };
    closed?;
    key_removed?;
    let (startup_ms, generation_ms, phases, first_visible_text_ms) = result?;
    trace_closed?;
    let text = summarize(&output.0)?;
    if text.is_empty() {
        return Err(failure(
            "Arc laboratory comparison requires visible generated text",
        ));
    }
    Ok(Sample {
        text,
        output: output.0,
        startup_ms,
        generation_ms,
        phases,
        first_visible_text_ms,
    })
}

#[derive(Clone, Copy, Serialize)]
struct Metrics {
    startup_ms: u128,
    request_ms: u128,
    first_visible_text_ms: u128,
    prefill_ms: f64,
    decode_ms: f64,
    prefill_tokens_per_second: f64,
    decode_tokens_per_second: Option<f64>,
}

impl From<&Sample> for Metrics {
    fn from(sample: &Sample) -> Self {
        Self {
            startup_ms: sample.startup_ms,
            request_ms: sample.generation_ms,
            first_visible_text_ms: sample.first_visible_text_ms,
            prefill_ms: sample.phases.prefill_ms,
            decode_ms: sample.phases.decode_ms,
            prefill_tokens_per_second: sample.phases.prefill_tokens_per_second(),
            decode_tokens_per_second: sample.phases.decode_tokens_per_second(),
        }
    }
}

#[derive(Serialize)]
struct Pair {
    order: &'static str,
    cpu: Metrics,
    vulkan: Metrics,
}

fn median(values: impl IntoIterator<Item = f64>) -> Option<f64> {
    let mut values: Vec<_> = values.into_iter().collect();
    if values.is_empty() {
        return None;
    }
    values.sort_by(f64::total_cmp);
    let mid = values.len() / 2;
    Some(if values.len() % 2 == 0 {
        (values[mid - 1] + values[mid]) / 2.0
    } else {
        values[mid]
    })
}

fn medians(samples: impl Iterator<Item = Metrics> + Clone) -> serde_json::Value {
    json!({
        "startup_ms": median(samples.clone().map(|m| m.startup_ms as f64)),
        "request_ms": median(samples.clone().map(|m| m.request_ms as f64)),
        "first_visible_text_ms": median(samples.clone().map(|m| m.first_visible_text_ms as f64)),
        "prefill_ms": median(samples.clone().map(|m| m.prefill_ms)),
        "decode_ms": median(samples.clone().map(|m| m.decode_ms)),
        "prefill_tokens_per_second": median(samples.clone().map(|m| m.prefill_tokens_per_second)),
        "decode_tokens_per_second": median(samples.filter_map(|m| m.decode_tokens_per_second)),
    })
}

async fn compare(review: Reviewed, prompt: &str) -> io::Result<()> {
    let client = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(2))
        .build()
        .map_err(|_| failure("HTTP client init failed"))?;
    let config = review.config;
    let cpu_config = Config {
        executable: config.executable.clone(),
        model: config.model.clone(),
        private_dir: config.private_dir.clone(),
        port: config.port,
        profile: Profile {
            backend: BackendRequest::Cpu,
            gpu_layers: 0,
            ..config.profile
        },
    };

    let mut standard: Option<([u8; 32], PhaseTimings)> = None;
    let mut trials = Vec::new();
    let mut output = Vec::new();
    for trial in 0..review.repetitions {
        let cpu = || sample(&cpu_config, "none", "CPU", review.blocks, prompt, &client);
        let gpu = || {
            sample(
                &config,
                &review.device,
                &review.device,
                review.blocks,
                prompt,
                &client,
            )
        };
        // Renew the live device/alias proof before each invocation, including
        // the reference. Each sample starts a fresh process with no KV reuse.
        review.binding.check_live().await?;
        let (cpu, gpu, order) = if trial % 2 == 0 {
            let a = cpu().await?;
            review.binding.check_live().await?;
            (a, gpu().await?, "cpu_then_vulkan")
        } else {
            let b = gpu().await?;
            review.binding.check_live().await?;
            (cpu().await?, b, "vulkan_then_cpu")
        };
        let same_text = cpu.text.hash == gpu.text.hash
            && standard.is_none_or(|(hash, _)| hash == cpu.text.hash);
        if !same_text {
            eprintln!(
                "{}",
                json!({"measurement":"arc_benchmark_rejected","trial":trial+1,"same_text":false})
            );
            return Err(failure(
                "Vulkan generation differs from CPU reference or earlier trials",
            ));
        }
        if !cpu.phases.same_work(gpu.phases)
            || standard.is_some_and(|(_, p)| !p.same_work(cpu.phases))
        {
            return Err(failure("CPU and Vulkan benchmark token counts differ"));
        }
        standard = Some((cpu.text.hash, cpu.phases));
        trials.push(Pair {
            order,
            cpu: (&cpu).into(),
            vulkan: (&gpu).into(),
        });
        output = gpu.output;
    }
    let (_, work) = standard.ok_or_else(|| failure("no complete benchmark pair"))?;
    eprintln!(
        "{}",
        json!({
            "measurement": "pinned_llama_cpp_reported_phases_fresh_process",
            "device": review.device,
            "repeating_layers": review.blocks,
            "output_device": review.device,
            "same_text": true,
            "prompt_tokens": work.prompt_tokens,
            "generated_tokens": work.generated_tokens,
            "decode_steps": work.generated_tokens - 1,
            "cpu_median": medians(trials.iter().map(|trial| trial.cpu)),
            "vulkan_median": medians(trials.iter().map(|trial| trial.vulkan)),
            "trials": trials,
        })
    );
    // Never use the CPU baseline as a substitute for missing Vulkan output.
    io::stdout().lock().write_all(&output)
}

pub async fn entry(args: &[OsString]) -> Option<io::Result<()>> {
    if args.first().is_none_or(|a| a != "arc-compare") {
        return None;
    }
    Some(
        async {
            let [_, manifest, confirm] = args else {
                return Err(failure("invalid Arc compare arguments"));
            };
            if confirm != "--confirm-isolated-lab" {
                return Err(failure("isolated Arc laboratory approval required"));
            }
            let review = Reviewed::load(manifest)?;
            let mut prompt = String::new();
            io::stdin()
                .lock()
                .take((MAX_PROMPT_BYTES + 1) as u64)
                .read_to_string(&mut prompt)?;
            validate_prompt(&prompt).map_err(io::Error::other)?;
            compare(review, &prompt).await
        }
        .await,
    )
}
