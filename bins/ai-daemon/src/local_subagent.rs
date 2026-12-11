//! Human-operated, isolated Linux CPU route. Nothing in stdin selects
//! a binary, tools, a provider, a chat history source or a remote node.
use crate::{local_subagent_context::Approved, stop_signals::StopSignals};
use ai_agent_core::delegation::{
    Access, Limits, Model, Task,
    orchestration::{
        self as o,
        catalog::{ModelPin, RunConfig},
    },
};
use ai_daemon::{
    agent_catalog::{
        profiles::{existing_model_store, open_saved_run, saved_profile},
        record_history,
    },
    inference_worker::{self as worker, Files, Outcome},
};
use ai_domain::{EvidenceId, RunId};
use ai_persistence::Instance;
use ai_tool_broker::Scope;
use serde_json::json;
use sha2::{Digest as _, Sha256};
use std::{
    error::Error,
    ffi::OsString,
    fs::File,
    io::{self, BufRead, Read, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tokio::{sync::oneshot, time::timeout};

const TASK: &str = "local-task";
const NODE: u64 = 1;
const PROMPT_LIMIT: usize = 4096;
const INPUT_WAIT: Duration = Duration::from_secs(30);
const REVIEW_WAIT: Duration = Duration::from_secs(30);
const CPU_WINDOW: u64 = 30_000;
const OUTPUT_WAIT: Duration = Duration::from_secs(5);

type Failure = Box<dyn Error>;

pub(crate) struct LocalRun {
    revision: u64,
    agent: String,
    store: PathBuf,
    bridge: PathBuf,
    bridge_digest: o::Digest,
    tokens: u64,
    context: Option<Approved>,
}

impl LocalRun {
    pub(crate) fn parse(args: &[OsString]) -> Result<Self, Failure> {
        let [
            rev,
            agent,
            store,
            bridge,
            hash,
            tokens,
            confirm,
            context @ ..,
        ] = args
        else {
            return Err(invalid("run-local requires explicit isolated CPU confirmation").into());
        };
        let agent = agent
            .to_str()
            .filter(|s| ai_ipc::delegation::valid_task_id(s))
            .ok_or_else(|| invalid("invalid subagent identifier"))?;
        let tokens: u64 = crate::parse_number(tokens)?;
        let revision: u64 = crate::parse_number(rev)?;
        if confirm != "--confirm-isolated-cpu"
            || !(2..=512).contains(&tokens)
            || revision == 0
            || !Path::new(store).is_absolute()
            || !Path::new(bridge).is_absolute()
        {
            return Err(
                invalid("expected explicit confirmation, absolute paths and 2–512 tokens").into(),
            );
        }
        let hash = hash
            .to_str()
            .ok_or_else(|| invalid("invalid bridge digest"))?;
        let encoded = format!("{}{}:{hash}", ModelPin::PREFIX, "a".repeat(64));
        let bridge_digest = ModelPin::parse(&encoded)
            .ok_or_else(|| invalid("invalid bridge digest"))?
            .blob_digest;
        Ok(Self {
            revision,
            agent: agent.into(),
            store: store.into(),
            bridge: bridge.into(),
            bridge_digest,
            tokens,
            context: Approved::parse(context)?,
        })
    }

    /// The caller holds the instance lease and has authenticated the exact
    /// active chat. This lease serializes manual CLI execution on that
    /// instance; a durable intent also fences the lab node within the catalog.
    pub(crate) async fn execute(
        self,
        db: &Instance,
        uid: u32,
        catalog: &Path,
        scope: &Scope,
    ) -> Result<(), Failure> {
        let profile = saved_profile(catalog, scope, self.revision, &self.agent)?;
        let selected = match self.context {
            Some(selection) => Some(
                selection
                    .materialize(db, uid, scope, self.revision, &self.agent)
                    .await?,
            ),
            None => None,
        };
        let pin = ModelPin::parse(&profile.local_model)
            .ok_or_else(|| invalid("select an installed GGUF before running"))?;
        let store = existing_model_store(&self.store)?;
        let (manifest, blob) = store.locate(pin.manifest_sha256)?;
        if manifest.blob_sha256 != pin.blob_sha256 {
            return Err(invalid("selected GGUF manifest does not match the saved weights").into());
        }
        let files = Files::verify(&self.bridge, self.bridge_digest, &blob, pin.blob_digest)
            .map_err(debug)?;
        let mut stop = StopSignals::register()?;
        let stdin = input()?;
        let prompt = tokio::select! {
            biased;
            _ = stop.wait() => return Err(invalid("cancelled before launch").into()),
            line = timeout(INPUT_WAIT, stdin.prompt) => line???,
        };
        if prompt.trim().is_empty() || prompt.contains('\0') {
            return Err(invalid("prompt cannot be empty or contain NUL").into());
        }

        let prompt = match selected {
            Some(selection) => selection.prompt(&prompt)?,
            None => prompt,
        };

        // A current host check gates this opt-in route; it is not a shared
        // F21 reservation, cgroup measurement, or an OOM guarantee.
        check_memory(manifest.bytes)?;
        let epoch = random()?;
        let challenge = hex(&random()?);
        let parent = RunId::parse(&format!("local-{}", hex(&epoch)))?;
        let snapshot = Sha256::digest(prompt.as_bytes()).into();
        let launch = Launch {
            epoch,
            fence: random()?,
            node_epoch: boot_fingerprint()?,
            snapshot,
            weights: pin.blob_digest,
            runtime: self.bridge_digest,
        };
        let mut coord = open_saved_run(
            catalog,
            scope,
            self.revision,
            RunConfig {
                parent: parent.clone(),
                epoch,
                limits: Limits {
                    tasks: 1,
                    parallel: 1,
                    tokens: self.tokens,
                    deadline_ms: CPU_WINDOW + 2_000,
                    result_bytes: 256,
                },
                parent_tools: Default::default(),
                agent_ids: vec![self.agent.clone()],
            },
        )?;
        coord
            .submit_batch(
                scope,
                &parent,
                vec![Task {
                    id: TASK.into(),
                    agent: self.agent,
                    goal: "Complete one explicitly provided local prompt".into(),
                    acceptance: "Return only to the local operator for review".into(),
                    snapshot,
                    dependencies: vec![],
                    tools: Default::default(),
                    access: Access::ReadOnly,
                    tokens: self.tokens,
                    deadline_ms: CPU_WINDOW + 1_000,
                }],
            )
            .map_err(debug)?;
        if stop.stop_pending().await {
            return Err(invalid("cancelled before launch").into());
        }
        let started = Instant::now();
        let dispatch = launch.admit(&mut coord, scope, &parent, profile.local_model)?;
        let running = worker::start(&mut coord, catalog, &files, &dispatch, started, prompt)
            .map_err(debug)?;
        let outcome = running
            .finish(&mut coord, stop.wait())
            .await
            .map_err(debug)?;
        // Child exit has been confirmed. Prompt/text are never sent to the
        // journal; discard any unread input without scheduling another run.
        drop(store);
        let mut output_available = true;
        let mut approved = None;
        let status = match outcome {
            Outcome::AwaitingReview(generation) => {
                let pending = coord.pending(scope, &parent, TASK).map_err(debug)?;
                let proof = pending.result.evidence.clone();
                // JSON encoding keeps generation separate from commands, and
                // escapes terminal control characters in an untrusted reply.
                let visible = json!({"status":"awaiting_review", "generation":generation, "review":challenge});
                output_available = output_line(visible).await.is_ok();
                let review = if output_available && stdin.request_review.send(()).is_ok() {
                    let accept = format!("accept {challenge}");
                    let export = format!("export {challenge}");
                    tokio::select! {
                        biased;
                        _ = stop.wait() => ReviewChoice::Reject,
                        line = timeout(REVIEW_WAIT, stdin.review) => {
                            match line {
                                Ok(Ok(Ok(value))) if value == accept => ReviewChoice::Accept,
                                Ok(Ok(Ok(value))) if value == export => ReviewChoice::Export,
                                _ => ReviewChoice::Reject,
                            }
                        }
                    }
                } else {
                    ReviewChoice::Reject
                };
                let accepted = review != ReviewChoice::Reject;
                coord
                    .review(
                        scope,
                        &parent,
                        o::Review {
                            task: TASK.into(),
                            result_evidence: proof,
                            snapshot,
                            evidence: EvidenceId::parse("local-owner-result-review")?,
                            accepted,
                        },
                        true,
                    )
                    .map_err(debug)?;
                if review == ReviewChoice::Export {
                    let result = coord
                        .aggregate(scope, &parent, &[TASK.to_owned()], snapshot)
                        .map_err(debug)?;
                    approved = Some(export_result(&result, &generation)?);
                }
                if accepted { "accepted" } else { "rejected" }
            }
            Outcome::Cancelled => "cancelled",
            Outcome::TimedOut => "timed_out",
            Outcome::Failed => "failed",
        };
        let archive = coord.seal_history(scope, &parent).map_err(debug)?;
        let key = hex(&archive.history().key());
        record_history(catalog, scope, &archive)?;
        if !output_available {
            return Err(
                io::Error::other("result delivery failed; review rejected and archived").into(),
            );
        }
        let mut terminal = json!({"status":status,"run":key,"task":TASK});
        if let Some(record) = approved {
            terminal["approved_result"] = record;
        }
        output_line(terminal).await
    }
}

#[derive(PartialEq, Eq)]
enum ReviewChoice {
    Reject,
    Accept,
    Export,
}

/// Export the exact accepted review artifact, to this local caller only.
fn export_result(
    result: &o::Aggregate,
    generation: &worker::Generation,
) -> Result<serde_json::Value, Failure> {
    let [accepted] = result.results.as_slice() else {
        return Err(invalid("expected one reviewed result").into());
    };
    let [artifact] = accepted.artifacts.as_slice() else {
        return Err(invalid("expected one reviewed artifact").into());
    };
    let bytes = serde_json::to_vec(generation)?;
    let digest: o::Digest = Sha256::digest(&bytes).into();
    if artifact.kind != o::ArtifactKind::Review
        || artifact.digest != digest
        || artifact.bytes != bytes.len() as u64
        || !result.patches.is_empty()
    {
        return Err(invalid("reviewed result does not match the output").into());
    }
    Ok(json!({
        "version":1,"snapshot_sha256":hex(&result.snapshot),"artifact_sha256":hex(&digest),
        "result_evidence":accepted.result_evidence.as_str(),"generation":generation,
    }))
}

struct Launch {
    epoch: o::Digest,
    fence: o::Digest,
    node_epoch: o::Digest,
    snapshot: o::Digest,
    weights: o::Digest,
    runtime: o::Digest,
}

impl Launch {
    fn admit(
        self,
        coord: &mut o::Coordinator,
        scope: &Scope,
        parent: &RunId,
        model: String,
    ) -> Result<o::Dispatch, Failure> {
        let policy = Sha256::digest(b"f15/manual-isolated-linux-cpu/v1").into();
        let quality =
            Sha256::digest(b"f15/operator-selected-single-model/no-quality-claim/v1").into();
        let config = worker::configuration();
        let candidate = o::Candidate {
            id: NODE,
            node: NODE,
            node_epoch: self.node_epoch,
            worker: worker::WORKER.into(),
            location: o::Location::LocalSecondary,
            backend: o::Backend::Cpu,
            model: Model::Local { model },
            model_digest: self.weights,
            runtime_digest: self.runtime,
            configuration: config,
            policy_revision: policy,
            quality_policy: quality,
            evidence: EvidenceId::parse("local-owner-explicit-single-route")?,
            observed_ms: 0,
            context_tokens: 512,
            quality_accepted: true,
            snapshot: self.snapshot,
            snapshot_available: true,
            tools: Default::default(),
            isolated_write: false,
            ready: true,
            resources_available: true,
            principal_protected: false,
            // Exclusive manual route: the full hard worker budget is
            // reserved by policy, not inferred from a fabricated benchmark.
            estimated_ms: o::Timing {
                queue: 0,
                sync: 0,
                load: 0,
                prefill: 0,
                generation: CPU_WINDOW,
                tools: 0,
                verification: 0,
                rework: 0,
            },
        };
        let rules = o::Constraints {
            choice: o::Choice::Manual(NODE),
            allow_local_secondary: true,
            allow_principal: false,
            policy_revision: policy,
            quality_policy: quality,
            context_tokens: 512,
            max_observation_age_ms: 10,
        };
        let reservation = o::Reservation {
            epoch: self.epoch,
            scope: scope.clone(),
            parent: parent.clone(),
            task: TASK.into(),
            snapshot: self.snapshot,
            candidate: NODE,
            candidate_evidence: candidate.evidence.clone(),
            node: NODE,
            node_epoch: self.node_epoch,
            worker: worker::WORKER.into(),
            backend: o::Backend::Cpu,
            quality_policy: quality,
            model_digest: self.weights,
            runtime_digest: self.runtime,
            configuration: config,
            policy_revision: policy,
            fence: self.fence,
            deadline_ms: CPU_WINDOW + 100,
            evidence: EvidenceId::parse("single-instance-isolated-cpu-lease")?,
        };
        coord
            .start(scope, parent, TASK, &[candidate], rules, reservation, true)
            .map_err(debug)
            .map_err(Into::into)
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

fn debug(err: impl std::fmt::Debug) -> io::Error {
    io::Error::other(format!("{err:?}"))
}

fn random() -> io::Result<o::Digest> {
    let mut value = [0; 32];
    getrandom::fill(&mut value).map_err(debug)?;
    Ok(value)
}

fn hex(digest: &o::Digest) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut value = String::with_capacity(64);
    for byte in digest {
        value.push(char::from(DIGITS[usize::from(byte >> 4)]));
        value.push(char::from(DIGITS[usize::from(byte & 15)]));
    }
    value
}

fn boot_fingerprint() -> io::Result<o::Digest> {
    let mut id = String::new();
    File::open("/proc/sys/kernel/random/boot_id")?
        .take(64)
        .read_to_string(&mut id)?;
    let value = id.trim_end();
    if value.len() != 36 || !value.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
        return Err(invalid("missing Linux boot identity"));
    }
    Ok(Sha256::digest(value.as_bytes()).into())
}

fn check_memory(bytes: u64) -> io::Result<()> {
    let mut report = String::new();
    File::open("/proc/meminfo")?
        .take(16 * 1024)
        .read_to_string(&mut report)?;
    let available = report
        .lines()
        .find_map(|line| {
            let mut fields = line.strip_prefix("MemAvailable:")?.split_whitespace();
            let value: u64 = fields.next()?.parse().ok()?;
            (fields.next()? == "kB" && fields.next().is_none())
                .then(|| value.checked_mul(1024))
                .flatten()
        })
        .ok_or_else(|| invalid("missing Linux MemAvailable"))?;
    let minimum = bytes
        .checked_mul(4)
        .and_then(|b| b.checked_add(1024 * 1024 * 1024))
        .ok_or_else(|| invalid("local memory bound overflow"))?;
    if available < minimum {
        return Err(invalid(
            "insufficient available memory for the isolated CPU route",
        ));
    }
    Ok(())
}

struct Input {
    prompt: oneshot::Receiver<io::Result<String>>,
    request_review: std::sync::mpsc::Sender<()>,
    review: oneshot::Receiver<io::Result<String>>,
}

/// One detached input reader is scoped to the foreground CLI process.
/// It can block on stdin without keeping the runtime alive after timeout.
fn input() -> io::Result<Input> {
    let (prompt_tx, prompt) = oneshot::channel();
    let (request_review, ready) = std::sync::mpsc::channel();
    let (review_tx, review) = oneshot::channel();
    std::thread::Builder::new()
        .name("local-subagent-input".into())
        .spawn(move || {
            let mut source = io::stdin().lock();
            let result = bounded_line(&mut source, PROMPT_LIMIT);
            let valid = result.is_ok();
            if prompt_tx.send(result).is_ok() && valid && ready.recv().is_ok() {
                let _ = review_tx.send(bounded_line(&mut source, 80));
            }
        })?;
    Ok(Input {
        prompt,
        request_review,
        review,
    })
}

fn bounded_line(source: &mut impl BufRead, limit: usize) -> io::Result<String> {
    let mut bytes = Vec::new();
    source
        .take((limit + 2) as u64)
        .read_until(b'\n', &mut bytes)?;
    if bytes.pop() != Some(b'\n') {
        return Err(invalid("expected one bounded newline-terminated line"));
    }
    if bytes.last() == Some(&b'\r') {
        bytes.pop();
    }
    if bytes.len() > limit {
        return Err(invalid("input exceeds line limit"));
    }
    String::from_utf8(bytes).map_err(|_| invalid("input must be UTF-8"))
}

async fn output_line(value: serde_json::Value) -> Result<(), Failure> {
    let (done, receipt) = oneshot::channel();
    let mut bytes = serde_json::to_vec(&value)?;
    bytes.push(b'\n');
    std::thread::Builder::new()
        .name("local-subagent-output".into())
        .spawn(move || {
            let mut out = io::stdout().lock();
            let _ = done.send(out.write_all(&bytes).and_then(|()| out.flush()));
        })?;
    timeout(OUTPUT_WAIT, receipt).await???;
    Ok(())
}
