//! Human-operated, isolated Linux CPU route. Nothing in stdin selects
//! a binary, tools, a provider, a chat history source or a remote node.
use crate::{local_subagent_context::Approved, stop_signals::StopSignals};
use ai_agent_core::delegation::{
    Access, Limits, Model, State, Task,
    orchestration::{
        self as o,
        catalog::{ModelPin, RunConfig},
    },
};
use ai_daemon::{
    agent_catalog::{
        nodes::{LOCAL_CPU_SLOT as NODE, cpu_route},
        permissions::require_context_read,
        profiles::{existing_model_store, open_saved_run, saved_profile},
        record_history, record_terminal_task,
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
use tokio::{
    sync::{mpsc, oneshot},
    time::timeout,
};

const SINGLE: &[&str] = &["local-task"];
const CHAIN: &[&str] = &["local-task", "local-followup"];
// Budget for one worker + output + review + bounded bookkeeping.
const STAGE_WINDOW: u64 = 70_000;
const PROMPT_LIMIT: usize = 4096;
const INPUT_WAIT: Duration = Duration::from_secs(30);
const REVIEW_WAIT: Duration = Duration::from_secs(30);
const CPU_WINDOW: u64 = 30_000;
const OUTPUT_WAIT: Duration = Duration::from_secs(5);
const CONTROL_LINE_BYTES: usize = 96;
const CONTROL_LINES: usize = 16;

type Failure = Box<dyn Error>;

pub(crate) struct LocalRun {
    revision: u64,
    agent: String,
    store: PathBuf,
    bridge: PathBuf,
    bridge_digest: o::Digest,
    tokens: u64,
    context: Option<Approved>,
    chain: bool,
    control: bool,
}

impl LocalRun {
    pub(crate) fn parse(args: &[OsString], chain: bool) -> Result<Self, Failure> {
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
        let (control, context) = match context {
            [flag, rest @ ..] if flag == "--control-stdin" => (true, rest),
            _ => (false, context),
        };
        Ok(Self {
            revision,
            agent: agent.into(),
            store: store.into(),
            bridge: bridge.into(),
            bridge_digest,
            tokens,
            context: Approved::parse(context)?,
            chain,
            control,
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
        let local_host = cpu_route(&profile, scope)?;
        let selected = match self.context {
            Some(selection) => {
                require_context_read(&profile)?;
                Some(
                    selection
                        .materialize(db, uid, scope, self.revision, &self.agent)
                        .await?,
                )
            }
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
        let ids = if self.chain { CHAIN } else { SINGLE };
        let (input, mut reviews) = input(ids.len(), self.control)?;
        let prompts = tokio::select! {
            biased;
            _ = stop.wait() => return Err(invalid("cancelled before launch").into()),
            line = timeout(INPUT_WAIT, input) => line???,
        };
        let mut steps = Vec::with_capacity(ids.len());
        let mut tasks = Vec::with_capacity(ids.len());
        for ((index, id), prompt) in ids.iter().enumerate().zip(prompts) {
            if prompt.trim().is_empty() || prompt.contains('\0') {
                return Err(invalid("prompt cannot be empty or contain NUL").into());
            }
            let prompt = match &selected {
                Some(selection) => selection.prompt(&prompt)?,
                None => prompt,
            };
            let snapshot = Sha256::digest(prompt.as_bytes()).into();
            let dependencies = index
                .checked_sub(1)
                .map(|i| ids[i].into())
                .into_iter()
                .collect();
            tasks.push(Task {
                id: (*id).into(),
                agent: self.agent.clone(),
                goal: "Complete one explicitly provided local prompt".into(),
                acceptance: "Return only to the local operator for review".into(),
                snapshot,
                dependencies,
                tools: Default::default(),
                access: Access::ReadOnly,
                tokens: self.tokens,
                deadline_ms: STAGE_WINDOW * (index as u64 + 1),
            });
            steps.push(Step {
                id,
                prompt,
                snapshot,
                fence: random()?,
                challenge: hex(&random()?),
                cancel_key: self.control.then(random).transpose()?.map(|key| hex(&key)),
            });
        }
        let epoch = random()?;
        let parent = RunId::parse(&format!("local-{}", hex(&epoch)))?;
        let node_epoch = boot_fingerprint()?;
        // A host check gates this opt-in route. It is not a shared F21
        // reservation, cgroup measurement, or an OOM guarantee.
        check_memory(manifest.bytes)?;
        let mut coord = open_saved_run(
            catalog,
            scope,
            self.revision,
            RunConfig {
                parent: parent.clone(),
                epoch,
                limits: Limits {
                    tasks: ids.len(),
                    parallel: 1,
                    tokens: self.tokens * ids.len() as u64,
                    deadline_ms: STAGE_WINDOW * ids.len() as u64,
                    result_bytes: 256,
                },
                parent_tools: Default::default(),
                agent_ids: vec![self.agent],
            },
        )?;
        coord.submit_batch(scope, &parent, tasks).map_err(debug)?;
        if stop.stop_pending().await {
            return Err(invalid("cancelled before launch").into());
        }
        let started = Instant::now();
        let mut run = ActiveRun {
            scope,
            parent: &parent,
            started,
            coord,
        };
        let mut results = Vec::with_capacity(ids.len());
        let mut output_available = true;
        for (index, step) in steps.into_iter().enumerate() {
            let now = run.advance()?;
            match run.coord.state(scope, &parent, step.id).map_err(debug)? {
                State::Blocked => {
                    results.push(json!({"task":step.id,"status":"blocked"}));
                    break;
                }
                State::Cancelled => {
                    results.push(json!({"task":step.id,"status":"timed_out"}));
                    continue;
                }
                State::Queued => {}
                _ => return Err(invalid("unexpected local task state before dispatch").into()),
            }
            if now + CPU_WINDOW + 100 > STAGE_WINDOW * (index as u64 + 1) {
                run.coord.cancel(scope, &parent, step.id).map_err(debug)?;
                results.push(json!({"task":step.id,"status":"timed_out"}));
                continue;
            }
            if index != 0 && (stop.stop_pending().await || check_memory(manifest.bytes).is_err()) {
                run.coord.cancel(scope, &parent, step.id).map_err(debug)?;
                results.push(json!({"task":step.id,"status":"cancelled"}));
                break;
            }
            let launch = Launch {
                epoch,
                fence: step.fence,
                node_epoch,
                local_host,
                snapshot: step.snapshot,
                weights: pin.blob_digest,
                runtime: self.bridge_digest,
            };
            let dispatch = launch.admit(
                &mut run.coord,
                scope,
                &parent,
                step.id,
                profile.local_model.clone(),
                now,
            )?;
            let run_key = if self.control {
                let intent = run
                    .coord
                    .checkpoint_dispatch(scope, &parent, &dispatch)
                    .map_err(debug)?;
                Some(hex(&intent.intent().run_key()))
            } else {
                None
            };
            let running = worker::start(
                &mut run.coord,
                catalog,
                &files,
                &dispatch,
                started,
                step.prompt,
            )
            .map_err(debug)?;
            let input_available = match (&run_key, &step.cancel_key) {
                (Some(key), Some(cancel)) => {
                    // Start has recorded the exact worker identity but no
                    // prompt is sent until finish drives the worker pipe.
                    output_line(json!({"status":"running","version":1,"run":key,
                        "task":step.id,"cancel":cancel}))
                    .await
                    .is_ok()
                }
                _ => true,
            };
            output_available &= input_available;
            let cancellation = async {
                if !input_available {
                    return;
                }
                tokio::select! {
                    biased;
                    _ = stop.wait() => {},
                    _ = reviews.cancel_exact(step.id, step.cancel_key.as_deref()) => {},
                }
            };
            let outcome = running
                .finish(&mut run.coord, cancellation)
                .await
                .map_err(debug)?;
            let (mut value, visible) = run
                .settle(
                    step.id,
                    step.snapshot,
                    &step.challenge,
                    outcome,
                    &mut reviews,
                    &mut stop,
                )
                .await?;
            output_available &= visible;
            if self.chain || self.control {
                // Capture physical release + terminal state before a later
                // dispatch is even considered. A journal error fails closed.
                let receipt = run
                    .coord
                    .capture_terminal_task(scope, &parent, step.id)
                    .map_err(debug)?;
                record_terminal_task(catalog, scope, &receipt)?;
            }
            value["task"] = json!(step.id);
            results.push(value);
        }

        // All workers are reaped. May now release the read lease on weights.
        drop(store);
        let archive = run.coord.seal_history(scope, &parent).map_err(debug)?;
        let key = hex(&archive.history().key());
        record_history(catalog, scope, &archive)?;
        if !output_available {
            return Err(
                io::Error::other("local output unavailable; terminal history persisted").into(),
            );
        }
        let terminal = if self.chain {
            let accepted = results.iter().all(|result| result["status"] == "accepted");
            json!({"status":if accepted {"accepted"} else {"incomplete"},"run":key,"tasks":results})
        } else {
            let [mut result] =
                <[_; 1]>::try_from(results).map_err(|_| invalid("expected one terminal task"))?;
            result["run"] = json!(key);
            result
        };
        output_line(terminal).await
    }
}

struct Step {
    id: &'static str,
    prompt: String,
    snapshot: o::Digest,
    fence: o::Digest,
    challenge: String,
    cancel_key: Option<String>,
}

struct ActiveRun<'a> {
    scope: &'a Scope,
    parent: &'a RunId,
    started: Instant,
    coord: o::Coordinator,
}

impl ActiveRun<'_> {
    fn advance(&mut self) -> Result<u64, Failure> {
        let now = u64::try_from(self.started.elapsed().as_millis())?;
        self.coord.advance(now).map_err(debug)?;
        Ok(now)
    }

    async fn settle(
        &mut self,
        task: &str,
        snapshot: o::Digest,
        challenge: &str,
        outcome: Outcome,
        reviews: &mut Reviews,
        stop: &mut StopSignals,
    ) -> Result<(serde_json::Value, bool), Failure> {
        let generation = match outcome {
            Outcome::AwaitingReview(generation) => generation,
            Outcome::Cancelled => return Ok((json!({"status":"cancelled"}), true)),
            Outcome::TimedOut => return Ok((json!({"status":"timed_out"}), true)),
            Outcome::Failed => return Ok((json!({"status":"failed"}), true)),
        };
        let proof = self
            .coord
            .pending(self.scope, self.parent, task)
            .map_err(debug)?
            .result
            .evidence
            .clone();
        let visible = json!({"status":"awaiting_review", "task":task, "generation":generation, "review":challenge});
        let output = output_line(visible).await.is_ok();
        let review = if output {
            reviews.get(challenge, stop).await
        } else {
            ReviewChoice::Reject
        };
        self.advance()?;
        if self
            .coord
            .state(self.scope, self.parent, task)
            .map_err(debug)?
            != State::AwaitingReview
        {
            return Ok((json!({"status":"timed_out"}), output));
        }
        let accepted = review != ReviewChoice::Reject;
        self.coord
            .review(
                self.scope,
                self.parent,
                o::Review {
                    task: task.into(),
                    result_evidence: proof,
                    snapshot,
                    evidence: EvidenceId::parse(&format!("local-owner-review-{task}"))?,
                    accepted,
                },
                true,
            )
            .map_err(debug)?;
        let mut terminal = json!({"status":if accepted { "accepted" } else { "rejected" }});
        if review == ReviewChoice::Export {
            let result = self
                .coord
                .aggregate(self.scope, self.parent, &[task.to_owned()], snapshot)
                .map_err(debug)?;
            terminal["approved_result"] = export_result(&result, &generation)?;
        }
        Ok((terminal, output))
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
    local_host: Option<o::Digest>,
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
        task: &str,
        model: String,
        now: u64,
    ) -> Result<o::Dispatch, Failure> {
        let policy = Sha256::digest(b"f15/manual-isolated-linux-cpu/v1").into();
        let quality =
            Sha256::digest(b"f15/operator-selected-single-model/no-quality-claim/v1").into();
        let config = worker::configuration();
        let candidate = o::Candidate {
            id: NODE,
            node: NODE,
            node_epoch: self.node_epoch,
            local_host: self.local_host,
            worker: worker::WORKER.into(),
            location: o::Location::LocalSecondary,
            backend: o::Backend::Cpu,
            model: Model::Local { model },
            model_digest: self.weights,
            runtime_digest: self.runtime,
            configuration: config,
            policy_revision: policy,
            quality_policy: quality,
            evidence: EvidenceId::parse(&format!("local-route-{task}"))?,
            observed_ms: now,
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
            task: task.into(),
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
            deadline_ms: now + CPU_WINDOW + 100,
            evidence: EvidenceId::parse(&format!("local-cpu-lease-{task}"))?,
        };
        coord
            .start(scope, parent, task, &[candidate], rules, reservation, true)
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

type Prompts = oneshot::Receiver<io::Result<Vec<String>>>;

struct Reviews {
    request: Option<std::sync::mpsc::Sender<()>>,
    reply: mpsc::Receiver<io::Result<String>>,
}

impl Reviews {
    /// Called only by the supervisor of this exact child. A stale/foreign
    /// command or a disconnected caller cannot stop any process.
    async fn cancel_exact(&mut self, task: &str, key: Option<&str>) {
        if let Some(key) = key {
            let expected = format!("cancel {task} {key}");
            while let Some(Ok(line)) = self.reply.recv().await {
                if line == expected {
                    return;
                }
            }
        }
        // EOF/invalid input leave the worker and its normal deadline alone.
        std::future::pending::<()>().await;
    }

    async fn get(&mut self, challenge: &str, stop: &mut StopSignals) -> ReviewChoice {
        let interactive = self.request.is_some();
        if self
            .request
            .as_ref()
            .is_some_and(|request| request.send(()).is_err())
        {
            return ReviewChoice::Reject;
        }
        tokio::select! {
            biased;
            _ = stop.wait() => ReviewChoice::Reject,
            choice = timeout(REVIEW_WAIT, self.read_review(challenge, interactive)) =>
                choice.unwrap_or(ReviewChoice::Reject),
        }
    }

    async fn read_review(&mut self, challenge: &str, interactive: bool) -> ReviewChoice {
        let accept = format!("accept {challenge}");
        let export = format!("export {challenge}");
        let reject = format!("reject {challenge}");
        while let Some(Ok(line)) = self.reply.recv().await {
            if line == accept {
                return ReviewChoice::Accept;
            }
            if line == export {
                return ReviewChoice::Export;
            }
            if interactive || line == reject {
                return ReviewChoice::Reject;
            }
            // The private control stream may have a late cancel frame for
            // this (already reaped) child. It must not be a review decision.
        }
        ReviewChoice::Reject
    }
}

/// One detached input reader is scoped to the foreground CLI process.
/// It can block on stdin without keeping the runtime alive after timeout.
fn input(count: usize, control: bool) -> io::Result<(Prompts, Reviews)> {
    let (prompt_tx, prompt) = oneshot::channel();
    let (request, ready) = std::sync::mpsc::channel();
    let (tx, reply) = mpsc::channel(1);
    std::thread::Builder::new()
        .name("local-subagent-input".into())
        .spawn(move || {
            let mut source = io::stdin().lock();
            let result = (0..count)
                .map(|_| bounded_line(&mut source, PROMPT_LIMIT))
                .collect::<io::Result<Vec<_>>>();
            let valid = result.is_ok();
            if prompt_tx.send(result).is_ok() && valid {
                for _ in 0..if control { CONTROL_LINES } else { count } {
                    if !control && ready.recv().is_err() {
                        break;
                    }
                    let line = bounded_line(&mut source, CONTROL_LINE_BYTES);
                    let failed = line.is_err();
                    if tx.blocking_send(line).is_err() || failed {
                        break;
                    }
                }
            }
        })?;
    Ok((
        prompt,
        Reviews {
            request: (!control).then_some(request),
            reply,
        },
    ))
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
