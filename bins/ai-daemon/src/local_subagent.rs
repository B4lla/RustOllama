//! Human-operated, isolated Linux CPU route. Nothing in stdin selects
//! a binary, tools, a provider, a chat history source or a remote node.
use crate::{local_subagent_context::Approved, stop_signals::StopSignals};
use ai_agent_core::delegation::{
    Access, Limits, Model, State, Task,
    orchestration::{
        self as o,
        catalog::{AgentProfile, ModelPin, RunConfig},
    },
};
use ai_daemon::{
    agent_catalog::{
        nodes::{LOCAL_CPU_SLOT as NODE, cpu_route, local_host_key},
        permissions::require_context_read,
        profiles::{existing_model_store, open_saved_run, saved_profile},
        record_history, record_terminal_task,
    },
    inference_worker::{self as worker, Files, Outcome},
};
use ai_domain::{EvidenceId, RunId};
use ai_model_store::Store;
use ai_persistence::Instance;
use ai_tool_broker::Scope;
use serde_json::json;
use sha2::{Digest as _, Sha256};
use std::{
    error::Error,
    ffi::{OsStr, OsString},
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
const PARENT: &[&str] = &["local-task", "local-parent"];
const DELEGATION: &[&str] = &["local-proposal", "local-delegated"];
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
    parallel: bool,
    second: Option<(String, u64)>,
    delegate: bool,
    control: bool,
}

impl LocalRun {
    pub(crate) fn parse(args: &[OsString], mode: &OsStr) -> Result<Self, Failure> {
        let (rev, agent, store, bridge, hash, tokens, confirm, context, second) = match args {
            [
                rev,
                agent,
                parent,
                store,
                bridge,
                hash,
                tokens,
                parent_tokens,
                confirm,
                context @ ..,
            ] if mode == "run-local-parent"
                || mode == "run-local-delegate"
                || mode == "run-local-parallel" =>
            {
                let parent = parse_agent(parent)?.to_owned();
                let parent_tokens = crate::parse_number(parent_tokens)?;
                if !(2..=512).contains(&parent_tokens) || parent == parse_agent(agent)? {
                    return Err(invalid(
                        "expected distinct profiles and 2–512 tokens for the second task",
                    )
                    .into());
                }
                (
                    rev,
                    agent,
                    store,
                    bridge,
                    hash,
                    tokens,
                    confirm,
                    context,
                    Some((parent, parent_tokens)),
                )
            }
            [
                rev,
                agent,
                store,
                bridge,
                hash,
                tokens,
                confirm,
                context @ ..,
            ] if mode == "run-local" || mode == "run-local-chain" => (
                rev, agent, store, bridge, hash, tokens, confirm, context, None,
            ),
            _ => {
                return Err(
                    invalid("local execution requires explicit isolated CPU confirmation").into(),
                );
            }
        };
        let agent = parse_agent(agent)?;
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
        let delegate = mode == "run-local-delegate";
        let parallel = mode == "run-local-parallel";
        if parallel && (control || !context.is_empty()) {
            return Err(invalid(
                "parallel mode takes two explicit tasks without chat context or a control stream",
            )
            .into());
        }
        if delegate && !context.is_empty() {
            return Err(invalid(
                "delegation proposals accept only two explicit prompt lines; no chat context",
            )
            .into());
        }
        Ok(Self {
            revision,
            agent: agent.into(),
            store: store.into(),
            bridge: bridge.into(),
            bridge_digest,
            tokens,
            context: Approved::parse(context)?,
            chain: mode == "run-local-chain",
            parallel,
            second,
            delegate,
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
        let child_host = cpu_route(&profile, scope)?;
        if self.context.is_some() {
            require_context_read(&profile)?;
        }
        // Resolve both saved profiles and their own verified assets before
        // either worker starts. No model output can select the recipient.
        let main_profile = if let Some((id, _)) = &self.second {
            let main = saved_profile(catalog, scope, self.revision, id)?;
            let main_host = cpu_route(&main, scope)?;
            Some((main, main_host))
        } else {
            None
        };
        let store = existing_model_store(&self.store)?;
        let child_cpu = PreparedCpu::new(
            &profile,
            child_host,
            &store,
            &self.bridge,
            self.bridge_digest,
        )?;
        let parent_cpu = main_profile
            .as_ref()
            .map(|(main, host)| {
                PreparedCpu::new(main, *host, &store, &self.bridge, self.bridge_digest)
            })
            .transpose()?;
        let selected = match self.context {
            Some(selection) => Some(
                selection
                    .materialize(db, uid, scope, self.revision, &self.agent)
                    .await?,
            ),
            None => None,
        };
        let mut stop = StopSignals::register()?;
        let ids = if self.delegate {
            DELEGATION
        } else if self.second.is_some() {
            PARENT
        } else if self.chain {
            CHAIN
        } else {
            SINGLE
        };
        let (input, mut reviews) = input(ids.len(), self.control)?;
        let prompts = tokio::select! {
            biased;
            _ = stop.wait() => return Err(invalid("cancelled before launch").into()),
            line = timeout(INPUT_WAIT, input) => line???,
        };
        if self.parallel {
            let (second, second_tokens) = self
                .second
                .ok_or_else(|| invalid("missing second profile"))?;
            let second_cpu =
                parent_cpu.ok_or_else(|| invalid("missing second verified CPU route"))?;
            let batch = ParallelBatch {
                scope,
                catalog,
                revision: self.revision,
                agents: [self.agent, second],
                budgets: [self.tokens, second_tokens],
                bridge: self.bridge_digest,
                cpus: [child_cpu, second_cpu],
            };
            return batch.execute(prompts, &mut reviews, &mut stop).await;
        }
        let proposal = if self.delegate {
            let [goal, task] = prompts.as_slice() else {
                return Err(invalid("expected explicit goal and allowed subagent task").into());
            };
            let (target, _) = self
                .second
                .as_ref()
                .ok_or_else(|| invalid("missing subagent profile"))?;
            Some(Proposal::new(goal, target, task)?)
        } else {
            None
        };
        let mut steps = Vec::with_capacity(ids.len());
        let mut tasks = Vec::with_capacity(ids.len());
        for ((index, id), prompt) in ids.iter().enumerate().zip(prompts) {
            if prompt.trim().is_empty() || prompt.contains('\0') {
                return Err(invalid("prompt cannot be empty or contain NUL").into());
            }
            let is_parent = index == 1 && self.second.is_some();
            let prompt = if let Some(proposal) = proposal.as_ref().filter(|_| index == 0) {
                proposal.input.clone()
            } else {
                match &selected {
                    Some(selection) if !is_parent => selection.prompt(&prompt)?,
                    _ => prompt,
                }
            };
            let mut step = Step {
                id,
                prompt,
                snapshot: [0; 32],
                fence: random()?,
                challenge: hex(&random()?),
                cancel_key: self.control.then(random).transpose()?.map(|key| hex(&key)),
            };
            if !is_parent {
                let deps = index
                    .checked_sub(1)
                    .map(|i| ids[i].into())
                    .into_iter()
                    .collect();
                tasks.push(step.freeze(&self.agent, self.tokens, index, deps));
            }
            steps.push(step);
        }
        let epoch = random()?;
        let parent = RunId::parse(&format!("local-{}", hex(&epoch)))?;
        let node_epoch = boot_fingerprint()?;
        // A host check gates this opt-in route. It is not a shared F21
        // reservation, cgroup measurement, or an OOM guarantee.
        check_memory(child_cpu.bytes)?;
        let (parent_budget, agent_ids) = if let Some((id, tokens)) = &self.second {
            (*tokens, vec![self.agent.clone(), id.clone()])
        } else {
            (
                self.tokens * (ids.len() as u64 - 1),
                vec![self.agent.clone()],
            )
        };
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
                    tokens: self.tokens + parent_budget,
                    deadline_ms: STAGE_WINDOW * ids.len() as u64,
                    result_bytes: 256,
                },
                parent_tools: Default::default(),
                agent_ids,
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
        let mut handoff: Option<ApprovedNext> = None;
        for (index, mut step) in steps.into_iter().enumerate() {
            let cpu = if index == 1 {
                if let Some((main, budget)) = &self.second {
                    let Some(approved) = handoff.take() else {
                        let reason = if self.delegate {
                            "not_authorized"
                        } else {
                            "not_forwarded"
                        };
                        results
                            .push(json!({"task":step.id,"status":"not_started","reason":reason}));
                        break;
                    };
                    match approved {
                        ApprovedNext::Delegate(digest)
                            if self.delegate
                                && proposal.as_ref().is_some_and(|p| {
                                    p.digest == digest && p.target == *main && p.task == step.prompt
                                }) => {}
                        ApprovedNext::Return(approved) if !self.delegate => {
                            let Some(prompt) = approved.prompt(&step.prompt)? else {
                                results.push(json!({"task":step.id,"status":"not_started","reason":"parent_input_too_large"}));
                                break;
                            };
                            step.prompt = prompt;
                        }
                        _ => {
                            return Err(
                                invalid("approval did not match the fixed local task").into()
                            );
                        }
                    }
                    let main_task = step.freeze(main, *budget, index, vec![ids[0].into()]);
                    run.coord
                        .submit_batch(scope, &parent, vec![main_task])
                        .map_err(debug)?;
                    parent_cpu
                        .as_ref()
                        .ok_or_else(|| invalid("missing parent CPU preflight"))?
                } else {
                    &child_cpu
                }
            } else {
                &child_cpu
            };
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
            if index != 0 && (stop.stop_pending().await || check_memory(cpu.bytes).is_err()) {
                run.coord.cancel(scope, &parent, step.id).map_err(debug)?;
                results.push(json!({"task":step.id,"status":"cancelled"}));
                break;
            }
            let launch = Launch {
                epoch,
                fence: step.fence,
                node_epoch,
                local_host: cpu.host,
                snapshot: step.snapshot,
                weights: cpu.weights,
                runtime: self.bridge_digest,
                proposal: index == 0 && self.delegate,
                cpu_partition: None,
            };
            let dispatch = launch.admit(
                &mut run.coord,
                scope,
                &parent,
                step.id,
                cpu.model.clone(),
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
                &cpu.files,
                &dispatch,
                started,
                std::mem::take(&mut step.prompt),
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
            let (mut value, visible, approved) = run
                .settle(
                    &step,
                    outcome,
                    if index != 0 {
                        ReviewTarget::Ordinary
                    } else if let Some(proposal) = &proposal {
                        ReviewTarget::Proposal(proposal)
                    } else if self.second.is_some() {
                        ReviewTarget::Return
                    } else {
                        ReviewTarget::Ordinary
                    },
                    &mut reviews,
                    &mut stop,
                )
                .await?;
            output_available &= visible;
            if self.chain || self.control || self.second.is_some() {
                // Capture physical release + terminal state before a later
                // dispatch is even considered. A journal error fails closed.
                let receipt = run
                    .coord
                    .capture_terminal_task(scope, &parent, step.id)
                    .map_err(debug)?;
                record_terminal_task(catalog, scope, &receipt)?;
            }
            handoff = approved;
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
        let terminal = if self.chain || self.second.is_some() {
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

struct ParallelBatch<'a> {
    scope: &'a Scope,
    catalog: &'a Path,
    revision: u64,
    agents: [String; 2],
    budgets: [u64; 2],
    bridge: o::Digest,
    cpus: [PreparedCpu; 2],
}

impl ParallelBatch<'_> {
    async fn execute(
        self,
        prompts: Vec<String>,
        reviews: &mut Reviews,
        stop: &mut StopSignals,
    ) -> Result<(), Failure> {
        let [first, second] = <[String; 2]>::try_from(prompts)
            .map_err(|_| invalid("expected two explicit parallel prompts"))?;
        let slots = available_partitions()?;
        let host = local_host_key(self.scope)?;
        let node_epoch = boot_fingerprint()?;
        let bytes = self.cpus[0]
            .bytes
            .checked_add(self.cpus[1].bytes)
            .ok_or_else(|| invalid("parallel memory bound overflow"))?;
        check_memory(bytes)?;
        let epoch = random()?;
        let parent = RunId::parse(&format!("local-{}", hex(&epoch)))?;
        let mut steps = Vec::with_capacity(2);
        let mut tasks = Vec::with_capacity(2);
        for (index, prompt) in [first, second].into_iter().enumerate() {
            if prompt.trim().is_empty() || prompt.contains('\0') {
                return Err(invalid("prompt cannot be empty or contain NUL").into());
            }
            let mut step = Step {
                id: ["local-parallel-a", "local-parallel-b"][index],
                prompt,
                snapshot: [0; 32],
                fence: random()?,
                challenge: hex(&random()?),
                cancel_key: None,
            };
            let mut task = step.freeze(&self.agents[index], self.budgets[index], index, vec![]);
            task.deadline_ms = STAGE_WINDOW * 2;
            tasks.push(task);
            steps.push(step);
        }
        let mut coord = open_saved_run(
            self.catalog,
            self.scope,
            self.revision,
            RunConfig {
                parent: parent.clone(),
                epoch,
                limits: Limits {
                    tasks: 2,
                    parallel: 2,
                    tokens: self.budgets.iter().sum(),
                    deadline_ms: STAGE_WINDOW * 2,
                    result_bytes: 256,
                },
                parent_tools: Default::default(),
                agent_ids: self.agents.into(),
            },
        )?;
        coord
            .submit_batch(self.scope, &parent, tasks)
            .map_err(debug)?;
        if stop.stop_pending().await {
            return Err(invalid("cancelled before parallel launch").into());
        }
        let started = Instant::now();
        let launch = |index: usize| Launch {
            epoch,
            fence: steps[index].fence,
            node_epoch,
            local_host: Some(host),
            snapshot: steps[index].snapshot,
            weights: self.cpus[index].weights,
            runtime: self.bridge,
            proposal: false,
            cpu_partition: Some(slots[index]),
        };
        // Both reservations must succeed before either physical launch.
        let a = launch(0).admit(
            &mut coord,
            self.scope,
            &parent,
            steps[0].id,
            self.cpus[0].model.clone(),
            0,
        )?;
        let b = launch(1).admit(
            &mut coord,
            self.scope,
            &parent,
            steps[1].id,
            self.cpus[1].model.clone(),
            0,
        )?;
        let first = worker::start(
            &mut coord,
            self.catalog,
            &self.cpus[0].files,
            &a,
            started,
            std::mem::take(&mut steps[0].prompt),
        )
        .map_err(debug)?;
        let second = match worker::start(
            &mut coord,
            self.catalog,
            &self.cpus[1].files,
            &b,
            started,
            std::mem::take(&mut steps[1].prompt),
        ) {
            Ok(worker) => worker,
            Err(error) => {
                // Never leave an admitted peer running after incomplete launch.
                first
                    .finish(&mut coord, std::future::ready(()))
                    .await
                    .map_err(debug)?;
                let receipt = coord
                    .capture_terminal_task(self.scope, &parent, steps[0].id)
                    .map_err(debug)?;
                record_terminal_task(self.catalog, self.scope, &receipt)?;
                return Err(debug(error).into());
            }
        };
        let outcomes = worker::finish_pair(first, second, &mut coord, stop.wait())
            .await
            .map_err(debug)?;
        let mut run = ActiveRun {
            scope: self.scope,
            parent: &parent,
            started,
            coord,
        };
        let mut results = Vec::with_capacity(2);
        let mut delivered = true;
        for (index, outcome) in outcomes.into_iter().enumerate() {
            let step = &steps[index];
            let (mut value, visible, _) = run
                .settle(step, outcome, ReviewTarget::Ordinary, reviews, stop)
                .await?;
            delivered &= visible;
            let receipt = run
                .coord
                .capture_terminal_task(self.scope, &parent, step.id)
                .map_err(debug)?;
            record_terminal_task(self.catalog, self.scope, &receipt)?;
            value["task"] = json!(step.id);
            value["cpu"] = json!(slots[index].logical);
            results.push(value);
        }
        let archive = run.coord.seal_history(self.scope, &parent).map_err(debug)?;
        let key = hex(&archive.history().key());
        record_history(self.catalog, self.scope, &archive)?;
        if !delivered {
            return Err(
                io::Error::other("local output unavailable; terminal history persisted").into(),
            );
        }
        let accepted = results.iter().all(|result| result["status"] == "accepted");
        output_line(json!({"status":if accepted {"accepted"} else {"incomplete"},"run":key,"tasks":results})).await
    }
}

fn available_partitions() -> io::Result<[o::CpuPartition; 2]> {
    fn read(path: &str, max: u64) -> io::Result<String> {
        let mut content = String::new();
        File::open(path)?
            .take(max + 1)
            .read_to_string(&mut content)?;
        if content.len() as u64 > max {
            return Err(invalid("CPU inventory exceeds the supported bound"));
        }
        Ok(content)
    }
    let status = read("/proc/self/status", 16 * 1024)?;
    let allowed = status
        .lines()
        .find_map(|line| line.strip_prefix("Cpus_allowed_list:"))
        .ok_or_else(|| invalid("missing Linux CPU affinity"))?;
    let ranges: Vec<(u16, u16)> = allowed
        .trim()
        .split(',')
        .map(|range| {
            let (lo, hi) = range.split_once('-').unwrap_or((range, range));
            let bad = || invalid("invalid Linux CPU affinity range");
            let lo = lo.parse::<u16>().map_err(|_| bad())?;
            let hi = hi.parse::<u16>().map_err(|_| bad())?;
            if lo > hi {
                return Err(bad());
            }
            Ok((lo, hi))
        })
        .collect::<io::Result<_>>()?;
    let topology = read("/proc/cpuinfo", 2 * 1024 * 1024)?;
    let mut first: Option<o::CpuPartition> = None;
    for block in topology.split("\n\n") {
        let field = |key| {
            block
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find_map(|(name, value)| {
                    (name.trim() == key)
                        .then(|| value.trim().parse::<u32>().ok())
                        .flatten()
                })
        };
        let Some(logical) = field("processor").and_then(|cpu| u16::try_from(cpu).ok()) else {
            continue;
        };
        let (Some(package), Some(core)) = (field("physical id"), field("core id")) else {
            continue;
        };
        let slot = o::CpuPartition {
            logical,
            package,
            core,
        };
        if !slot.valid() || !ranges.iter().any(|(lo, hi)| (*lo..=*hi).contains(&logical)) {
            continue;
        }
        if let Some(first) = first {
            if first.disjoint(slot) {
                return Ok([first, slot]);
            }
        } else {
            first = Some(slot);
        }
    }
    Err(invalid(
        "parallel mode requires two allowed Linux CPUs on distinct reported cores",
    ))
}

struct Step {
    id: &'static str,
    prompt: String,
    snapshot: o::Digest,
    fence: o::Digest,
    challenge: String,
    cancel_key: Option<String>,
}

impl Step {
    fn freeze(
        &mut self,
        agent: &str,
        tokens: u64,
        index: usize,
        dependencies: Vec<String>,
    ) -> Task {
        self.snapshot = Sha256::digest(self.prompt.as_bytes()).into();
        Task {
            id: self.id.into(),
            agent: agent.into(),
            goal: "Complete one explicitly provided local prompt".into(),
            acceptance: "Return only to the local operator for review".into(),
            snapshot: self.snapshot,
            dependencies,
            tools: Default::default(),
            access: Access::ReadOnly,
            tokens,
            deadline_ms: STAGE_WINDOW * (index as u64 + 1),
        }
    }
}

struct PreparedCpu {
    weights: o::Digest,
    host: Option<o::Digest>,
    model: String,
    bytes: u64,
    files: Files,
}

impl PreparedCpu {
    fn new(
        profile: &AgentProfile,
        host: Option<o::Digest>,
        store: &Store,
        bridge: &Path,
        digest: o::Digest,
    ) -> Result<Self, Failure> {
        let pin = ModelPin::parse(&profile.local_model)
            .ok_or_else(|| invalid("select an installed GGUF before running"))?;
        let (manifest, blob) = store.locate(pin.manifest_sha256)?;
        if manifest.blob_sha256 != pin.blob_sha256 {
            return Err(invalid("selected GGUF manifest does not match the saved weights").into());
        }
        let files = Files::verify(bridge, digest, &blob, pin.blob_digest).map_err(debug)?;
        Ok(Self {
            weights: pin.blob_digest,
            host,
            model: profile.local_model.clone(),
            bytes: manifest.bytes,
            files,
        })
    }
}

/// Internal transfer from the exact accepted result. No caller-supplied
/// artifact, transcript, credentials or tools cross this boundary.
struct Handoff {
    digest: o::Digest,
    text: String,
}

impl Handoff {
    fn prompt(&self, instruction: &str) -> Result<Option<String>, Failure> {
        #[derive(serde::Serialize)]
        struct Received<'a> {
            version: u8,
            task: &'a str,
            reviewed_subagent_text: &'a str,
            artifact_sha256: String,
        }
        let prompt = serde_json::to_string(&Received {
            version: 1,
            task: instruction,
            reviewed_subagent_text: &self.text,
            artifact_sha256: hex(&self.digest),
        })?;
        Ok((prompt.len() <= PROMPT_LIMIT).then_some(prompt))
    }
}

fn parse_agent(value: &OsStr) -> Result<&str, Failure> {
    Ok(value
        .to_str()
        .filter(|s| ai_ipc::delegation::valid_task_id(s))
        .ok_or_else(|| invalid("invalid local profile identifier"))?)
}

#[derive(Clone, Copy)]
enum ReviewTarget<'a> {
    Ordinary,
    Return,
    Proposal(&'a Proposal),
}

enum ApprovedNext {
    Return(Handoff),
    Delegate(o::Digest),
}

/// Fixed operator-provided candidate and bounded principal input. The
/// principal chooses a route, not a command, address, tool or new payload.
struct Proposal {
    target: String,
    task: String,
    input: String,
    digest: o::Digest,
}

impl Proposal {
    fn new(goal: &str, target: &str, task: &str) -> Result<Self, Failure> {
        let input = serde_json::to_string(&json!({
            "version":1,"goal":goal,"allowed_subagent":target,"allowed_task":task,
            "decision":"a = delegate this exact task, b = do not delegate",
        }))?;
        if input.len() > PROMPT_LIMIT {
            return Err(invalid("principal proposal exceeds 4096 encoded bytes").into());
        }
        let digest = Sha256::digest(input.as_bytes()).into();
        Ok(Self {
            target: target.into(),
            task: task.into(),
            input,
            digest,
        })
    }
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
        step: &Step,
        outcome: Outcome,
        target: ReviewTarget<'_>,
        reviews: &mut Reviews,
        stop: &mut StopSignals,
    ) -> Result<(serde_json::Value, bool, Option<ApprovedNext>), Failure> {
        let task = step.id;
        let snapshot = step.snapshot;
        let challenge = &step.challenge;
        let generation = match outcome {
            Outcome::AwaitingReview(generation) => generation,
            Outcome::Cancelled => return Ok((json!({"status":"cancelled"}), true, None)),
            Outcome::TimedOut => return Ok((json!({"status":"timed_out"}), true, None)),
            Outcome::Failed => return Ok((json!({"status":"failed"}), true, None)),
        };
        let proof = self
            .coord
            .pending(self.scope, self.parent, task)
            .map_err(debug)?
            .result
            .evidence
            .clone();
        let no_delegation = matches!(target, ReviewTarget::Proposal(_)) && generation.text != "a";
        let mut visible = json!({"status":"awaiting_review", "task":task, "generation":generation, "review":challenge});
        match target {
            ReviewTarget::Return => visible["return_to_parent_allowed"] = json!(true),
            ReviewTarget::Proposal(proposal) => {
                visible = json!({"status":"awaiting_delegation","task":task,"review":challenge,
                    "proposal":{"version":1,"agent":proposal.target,"task":proposal.task,
                        "proposal_sha256":hex(&proposal.digest)}});
            }
            ReviewTarget::Ordinary => {}
        }
        let output = no_delegation || output_line(visible).await.is_ok();
        let review = if output && !no_delegation {
            reviews.get(challenge, stop, target).await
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
            return Ok((json!({"status":"timed_out"}), output, None));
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
        let mut terminal = json!({"status":if no_delegation { "no_delegation" } else if accepted { "accepted" } else { "rejected" }});
        let mut approved = None;
        if matches!(review, ReviewChoice::Export | ReviewChoice::Return) {
            let result = self
                .coord
                .aggregate(self.scope, self.parent, &[task.to_owned()], snapshot)
                .map_err(debug)?;
            let (receipt, digest) = export_result(&result, &generation)?;
            if review == ReviewChoice::Export {
                terminal["approved_result"] = receipt;
            } else {
                approved = Some(ApprovedNext::Return(Handoff {
                    digest,
                    text: generation.text,
                }));
            }
        }
        if let (ReviewChoice::Delegate, ReviewTarget::Proposal(proposal)) = (review, target) {
            if snapshot != proposal.digest {
                return Err(
                    invalid("proposal was not bound to the exact principal snapshot").into(),
                );
            }
            approved = Some(ApprovedNext::Delegate(proposal.digest));
        }
        Ok((terminal, output, approved))
    }
}

#[derive(PartialEq, Eq)]
enum ReviewChoice {
    Reject,
    Accept,
    Export,
    Return,
    Delegate,
}

/// Export the exact accepted review artifact, to this local caller only.
fn export_result(
    result: &o::Aggregate,
    generation: &worker::Generation,
) -> Result<(serde_json::Value, o::Digest), Failure> {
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
    Ok((
        json!({
            "version":1,"snapshot_sha256":hex(&result.snapshot),"artifact_sha256":hex(&digest),
            "result_evidence":accepted.result_evidence.as_str(),"generation":generation,
        }),
        digest,
    ))
}

struct Launch {
    epoch: o::Digest,
    fence: o::Digest,
    node_epoch: o::Digest,
    local_host: Option<o::Digest>,
    snapshot: o::Digest,
    weights: o::Digest,
    runtime: o::Digest,
    proposal: bool,
    cpu_partition: Option<o::CpuPartition>,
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
        let config = if self.cpu_partition.is_some() {
            worker::partition_configuration()
        } else if self.proposal {
            worker::proposal_configuration()
        } else {
            worker::configuration()
        };
        let candidate = o::Candidate {
            id: NODE,
            node: NODE,
            node_epoch: self.node_epoch,
            local_host: self.local_host,
            cpu_partition: self.cpu_partition,
            worker: worker::worker_label(self.cpu_partition),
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
            cpu_partition: self.cpu_partition,
            worker: worker::worker_label(self.cpu_partition),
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

pub(super) fn check_memory(bytes: u64) -> io::Result<()> {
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

    async fn get(
        &mut self,
        challenge: &str,
        stop: &mut StopSignals,
        target: ReviewTarget<'_>,
    ) -> ReviewChoice {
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
            choice = timeout(REVIEW_WAIT, self.read_review(challenge, interactive, target)) =>
                choice.unwrap_or(ReviewChoice::Reject),
        }
    }

    async fn read_review(
        &mut self,
        challenge: &str,
        interactive: bool,
        target: ReviewTarget<'_>,
    ) -> ReviewChoice {
        let accept = format!("accept {challenge}");
        let export = format!("export {challenge}");
        let reject = format!("reject {challenge}");
        let handoff = format!("return {challenge}");
        let delegate = format!("delegate {challenge}");
        while let Some(Ok(line)) = self.reply.recv().await {
            if matches!(target, ReviewTarget::Proposal(_)) {
                if line == delegate {
                    return ReviewChoice::Delegate;
                }
                if interactive || line == reject {
                    return ReviewChoice::Reject;
                }
                continue;
            }
            if line == accept {
                return ReviewChoice::Accept;
            }
            if line == export {
                return ReviewChoice::Export;
            }
            if matches!(target, ReviewTarget::Return) && line == handoff {
                return ReviewChoice::Return;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handoff_bounds_encoded_input_and_keeps_model_text_separate() -> Result<(), Failure> {
        let mut handoff = Handoff {
            digest: [3; 32],
            text: "\"text\"\nwith controls\t".into(),
        };
        let received = handoff
            .prompt("parent goal")?
            .ok_or_else(|| invalid("expected parent frame"))?;
        let framed: serde_json::Value = serde_json::from_str(&received)?;
        assert_eq!(framed["task"], "parent goal");
        assert_eq!(framed["reviewed_subagent_text"], handoff.text);
        handoff.text = "\"".repeat(PROMPT_LIMIT / 2);
        assert!(handoff.prompt("parent goal")?.is_none());
        Ok(())
    }
}
