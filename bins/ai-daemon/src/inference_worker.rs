//! F15 laboratory generation: one pinned, local llama.cpp bridge process per task.
//! The caller is the trusted host; no model-selected executable, endpoint,
//! argument, tool or context from the parent conversation enters the adapter.
use crate::{
    agent_catalog,
    delegation_worker::{Error as HostError, elapsed_ms, reap},
};
use ai_agent_core::delegation::{
    Completion, ResultRecord, State,
    orchestration::{
        Artifact, ArtifactKind, Backend, Coordinator, Digest, Dispatch, Location, Release, Report,
        recovery::CapturedIntent,
    },
};
use ai_domain::EvidenceId;
use serde::Serialize;
use sha2::{Digest as _, Sha256};
use std::{
    fs::{self, File},
    future::Future,
    io::{self, Read},
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, Command},
    time::sleep_until,
};

mod progress;
use progress::Publisher;
pub use progress::{CorrelatedProgress, Progress, ProgressReceiver};

pub const WORKER: &str = "lab-f15-llama-pipe-v2";
const CONTEXT: u64 = 512;
const MAX_PROMPT: usize = 4096;
const MAX_TEXT: usize = 8192;
const HEADER: usize = 16;
pub(crate) const MAX_MODEL: u64 = 512 * 1024 * 1024;
const MAX_EXECUTABLE: u64 = 64 * 1024 * 1024;
const MAX_RUN: Duration = Duration::from_secs(30);

#[derive(Debug)]
pub enum Error {
    Host(HostError),
    Invalid,
    PinnedFiles(io::Error),
    Identity,
    Protocol,
}

impl From<HostError> for Error {
    fn from(error: HostError) -> Self {
        Self::Host(error)
    }
}

impl From<ai_agent_core::delegation::orchestration::Error> for Error {
    fn from(error: ai_agent_core::delegation::orchestration::Error) -> Self {
        Self::Host(HostError::Coordinator(error))
    }
}

/// Verified operator-installed assets; the host must keep both paths and
/// runtime shared libraries in trusted, immutable directories until exit.
pub struct Files {
    executable: PathBuf,
    model: PathBuf,
    executable_digest: Digest,
    model_digest: Digest,
}

impl Files {
    /// Run off the UI/reactor thread before admission; this reads each file.
    pub fn verify(
        executable: &Path,
        expected_executable: Digest,
        model: &Path,
        expected_model: Digest,
    ) -> Result<Self, Error> {
        let hash = |path: &Path, max_size| -> Result<Digest, Error> {
            if !path.is_absolute() {
                return Err(Error::Invalid);
            }
            let meta = fs::symlink_metadata(path).map_err(Error::PinnedFiles)?;
            if !meta.is_file() || meta.len() == 0 || meta.len() > max_size {
                return Err(Error::Invalid);
            }
            let file = File::open(path).map_err(Error::PinnedFiles)?;
            let mut reader = file.take(max_size + 1);
            let mut hasher = Sha256::new();
            if io::copy(&mut reader, &mut hasher).map_err(Error::PinnedFiles)? != meta.len() {
                return Err(Error::Identity);
            }
            Ok(hasher.finalize().into())
        };
        if hash(executable, MAX_EXECUTABLE)? != expected_executable
            || hash(model, MAX_MODEL)? != expected_model
        {
            return Err(Error::Identity);
        }
        ai_gguf_format::read_header(File::open(model).map_err(Error::PinnedFiles)?)
            .map_err(|_| Error::Invalid)?;
        Ok(Self {
            executable: executable.to_owned(),
            model: model.to_owned(),
            executable_digest: expected_executable,
            model_digest: expected_model,
        })
    }
}

/// Exact policy for the lab profile, separate from runtime and weights hashes.
pub fn configuration() -> Digest {
    Sha256::digest(b"rustollama/f15/llama-pipe/v3/cpu/ctx512/threads1/greedy/no-tools").into()
}

/// Distinct pinned policy for one bounded model decision; no tools.
pub fn proposal_configuration() -> Digest {
    Sha256::digest(b"rustollama/f15/llama-pipe/v3/cpu/ctx512/threads1/proposal-ab-v1/no-tools")
        .into()
}

/// Opt-in local CPU affinity. Unpartitioned v3 and proposal modes stay distinct.
pub fn partition_configuration() -> Digest {
    Sha256::digest(b"rustollama/f15/llama-pipe/v3/cpu/affinity-v1/ctx512/threads1/greedy/no-tools")
        .into()
}

pub fn worker_label(
    partition: Option<ai_agent_core::delegation::orchestration::CpuPartition>,
) -> String {
    partition.map_or_else(
        || WORKER.to_owned(),
        |cpu| format!("{WORKER}-cpu-{}", cpu.logical),
    )
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Generation {
    pub text: String,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    // Observational metadata is not part of the reviewed/exported artifact.
    #[serde(skip)]
    pub resources: Option<ai_agent_core::delegation::orchestration::history::ProcessUsage>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    AwaitingReview(Generation),
    Cancelled,
    TimedOut,
    Failed,
}

#[must_use]
pub struct Running {
    progress: Publisher,
    child: Child,
    dispatch: Dispatch,
    prompt: String,
    budget: u64,
    parent_start: Instant,
    deadline: Instant,
}

fn prepare(
    files: &Files,
    dispatch: &Dispatch,
    parent_start: Instant,
    prompt: &str,
) -> Result<Instant, Error> {
    let c = &dispatch.candidate;
    let r = &dispatch.reservation;
    let allowed_config = if c.cpu_partition.is_some() {
        c.configuration == partition_configuration()
    } else {
        c.configuration == configuration() || c.configuration == proposal_configuration()
    };
    if c.worker != worker_label(c.cpu_partition)
        || c.location != Location::LocalSecondary
        || c.backend != Backend::Cpu
        || c.runtime_digest != files.executable_digest
        || c.model_digest != files.model_digest
        || !allowed_config
        || c.isolated_write
        || !c.tools.is_empty()
    {
        return Err(Error::Identity);
    }
    if prompt.trim().is_empty()
        || prompt.len() > MAX_PROMPT
        || prompt.as_bytes().contains(&0)
        || Digest::from(Sha256::digest(prompt.as_bytes())) != r.snapshot
    {
        return Err(Error::Invalid);
    }
    tokio::runtime::Handle::try_current().map_err(|_| HostError::RuntimeUnavailable)?;
    Ok(parent_start
        .checked_add(Duration::from_millis(r.deadline_ms))
        .ok_or(HostError::Clock)?
        .min(Instant::now() + MAX_RUN))
}

pub fn start(
    coordinator: &mut Coordinator,
    catalog: &Path,
    files: &Files,
    dispatch: &Dispatch,
    parent_start: Instant,
    prompt: String,
) -> Result<Running, Error> {
    let deadline = prepare(files, dispatch, parent_start, &prompt)?;
    let r = &dispatch.reservation;
    coordinator.advance(elapsed_ms(parent_start)?)?;
    let intent = coordinator.checkpoint_dispatch(&r.scope, &r.parent, dispatch)?;
    let budget = intent.intent().token_budget();
    if budget < 2 || Instant::now() >= deadline {
        return Err(Error::Invalid);
    }
    agent_catalog::record_dispatch_intent(catalog, &r.scope, &intent)
        .map_err(HostError::Journal)?;
    coordinator.advance(elapsed_ms(parent_start)?)?;
    coordinator.checkpoint_dispatch(&r.scope, &r.parent, dispatch)?;
    let running = spawn(files, dispatch, parent_start, prompt, deadline, budget)?;
    running.record_launch(catalog, &intent)?;
    Ok(running)
}

fn spawn(
    files: &Files,
    dispatch: &Dispatch,
    parent_start: Instant,
    prompt: String,
    deadline: Instant,
    budget: u64,
) -> Result<Running, Error> {
    if Instant::now() >= deadline {
        return Err(HostError::Clock.into());
    }
    let mut command = Command::new(&files.executable);
    command
        .env_clear()
        .current_dir("/")
        .arg(&files.model)
        .arg(budget.min(CONTEXT).to_string())
        .arg(std::process::id().to_string());
    if dispatch.candidate.configuration == proposal_configuration() {
        command.arg("--proposal-v1");
    } else if let Some(partition) = dispatch.reservation.cpu_partition {
        command.arg(format!("--cpu={}", partition.logical));
    }
    let child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(HostError::Spawn)?;
    Ok(Running {
        progress: Publisher::new(),
        child,
        dispatch: dispatch.clone(),
        prompt,
        budget,
        parent_start,
        deadline,
    })
}

impl Running {
    fn record_launch(&self, catalog: &Path, intent: &CapturedIntent) -> Result<(), Error> {
        let pid = self.child.id().ok_or(Error::Identity)?;
        agent_catalog::record_local_launch(catalog, &self.dispatch.reservation.scope, intent, pid)
            .map_err(HostError::Journal)?;
        Ok(())
    }

    /// Only the trusted host holding this actual local worker can observe it.
    pub fn subscribe_progress(&self) -> ProgressReceiver {
        self.progress.subscribe()
    }

    pub async fn finish(
        mut self,
        coordinator: &mut Coordinator,
        cancel: impl Future<Output = ()>,
    ) -> Result<Outcome, Error> {
        let running = self.is_running(coordinator)?;
        tokio::pin!(cancel);
        let (mut outcome, reaped, _) = self.observe(running, &mut cancel).await;
        if reaped && matches!(outcome, Outcome::AwaitingReview(_)) {
            outcome = tokio::select! {
                biased;
                _ = &mut cancel => Outcome::Cancelled,
                result = std::future::ready(outcome) => result,
            };
        }
        self.settle(coordinator, outcome, reaped, Instant::now())
    }

    fn is_running(&self, coordinator: &Coordinator) -> Result<bool, Error> {
        let r = &self.dispatch.reservation;
        if !coordinator
            .active(&r.scope, &r.parent)?
            .contains(&self.dispatch)
        {
            return Err(Error::Identity);
        }
        Ok(coordinator.state(&r.scope, &r.parent, &r.task)? == State::Running)
    }

    async fn observe(
        &mut self,
        running: bool,
        cancel: impl Future<Output = ()>,
    ) -> (Outcome, bool, Instant) {
        let outcome = if running {
            tokio::select! {
                biased;
                _ = cancel => Outcome::Cancelled,
                _ = sleep_until(self.deadline.into()) => Outcome::TimedOut,
                value = generate(&mut self.child, self.prompt.as_bytes(), self.budget, &self.progress) =>
                    match value {
                        Ok(generation) if self.dispatch.candidate.configuration != proposal_configuration()
                            || (generation.completion_tokens == 1 && matches!(generation.text.as_str(), "a" | "b")) =>
                            Outcome::AwaitingReview(generation),
                        _ => Outcome::Failed,
                    },
            }
        } else {
            Outcome::Cancelled
        };
        let reaped = reap(&mut self.child).await;
        (outcome, reaped, Instant::now())
    }

    fn settle(
        &self,
        coordinator: &mut Coordinator,
        mut outcome: Outcome,
        reaped: bool,
        observed: Instant,
    ) -> Result<Outcome, Error> {
        let r = &self.dispatch.reservation;
        if !reaped {
            coordinator.lost(&r.scope, &r.parent, &self.dispatch)?;
            return Err(HostError::UnconfirmedExit.into());
        }
        let now = u64::try_from(observed.duration_since(self.parent_start).as_millis())
            .map_err(|_| HostError::Clock)?;
        coordinator.advance(now)?;
        if matches!(outcome, Outcome::AwaitingReview(_))
            && (observed >= self.deadline
                || coordinator.state(&r.scope, &r.parent, &r.task)? != State::Running)
        {
            outcome = Outcome::TimedOut;
        }
        let release = release(&self.dispatch)?;
        match &outcome {
            Outcome::AwaitingReview(g) => {
                let (report, _) = report(&self.dispatch, g)?;
                coordinator.report(&r.scope, &r.parent, release, report)?;
            }
            Outcome::Cancelled | Outcome::TimedOut => {
                coordinator.cancel(&r.scope, &r.parent, &r.task)?;
                coordinator.confirm_stop(&r.scope, &r.parent, release, Completion::Cancelled)?;
            }
            Outcome::Failed => {
                coordinator.confirm_stop(&r.scope, &r.parent, release, Completion::Failed)?;
            }
        }
        self.progress.publish(match &outcome {
            Outcome::AwaitingReview(g) => review_progress(g),
            Outcome::Cancelled => Progress::Cancelled,
            Outcome::TimedOut => Progress::TimedOut,
            Outcome::Failed => Progress::Failed,
        });
        Ok(outcome)
    }
}

/// Drive two already admitted local partitions concurrently. Lifecycle
/// outcomes are delivered to the single coordinator only after exact reap.
pub async fn finish_pair(
    mut a: Running,
    mut b: Running,
    coordinator: &mut Coordinator,
    cancel: impl Future<Output = ()>,
) -> Result<[Outcome; 2], Error> {
    let a_live = a.is_running(coordinator)?;
    let b_live = b.is_running(coordinator)?;
    let left = a.dispatch.reservation.cpu_partition;
    let right = b.dispatch.reservation.cpu_partition;
    if !matches!((left, right), (Some(left), Some(right)) if left.disjoint(right)) {
        return Err(Error::Identity);
    }
    let (tx, mut left_stop) = tokio::sync::watch::channel(false);
    let mut right_stop = tx.subscribe();
    let (mut outcomes, interrupted) = {
        let work = async {
            tokio::join!(
                a.observe(a_live, async {
                    let _ = left_stop.wait_for(|stop| *stop).await;
                }),
                b.observe(b_live, async {
                    let _ = right_stop.wait_for(|stop| *stop).await;
                }),
            )
        };
        tokio::pin!(work, cancel);
        tokio::select! {
            biased;
            _ = &mut cancel => {
                tx.send_replace(true);
                (work.await, true)
            }
            done = &mut work => (done, false),
        }
    };
    if interrupted {
        for outcome in [&mut outcomes.0.0, &mut outcomes.1.0] {
            if matches!(outcome, Outcome::AwaitingReview(_)) {
                *outcome = Outcome::Cancelled;
            }
        }
    }
    let ((a_out, a_reaped, a_at), (b_out, b_reaped, b_at)) = outcomes;
    let (first, second) = if a_at <= b_at {
        let first = a.settle(coordinator, a_out, a_reaped, a_at);
        let second = b.settle(coordinator, b_out, b_reaped, b_at);
        (first, second)
    } else {
        let second = b.settle(coordinator, b_out, b_reaped, b_at);
        let first = a.settle(coordinator, a_out, a_reaped, a_at);
        (first, second)
    };
    Ok([first?, second?])
}

/// Operator-owned remote endpoint engine. The caller must fence its local
/// slot durably. A returned outcome always implies confirmed direct-child
/// reap; an error must not be used to claim remote release.
pub async fn endpoint_once(
    files: &Files,
    prompt: &str,
    budget: u64,
    cancel: impl Future<Output = ()>,
) -> Result<Outcome, Error> {
    if prompt.trim().is_empty()
        || prompt.len() > MAX_PROMPT
        || prompt.contains('\0')
        || !(2..=CONTEXT).contains(&budget)
    {
        return Err(Error::Invalid);
    }
    let mut child = Command::new(&files.executable)
        .env_clear()
        .current_dir("/")
        .arg(&files.model)
        .arg(budget.to_string())
        .arg(std::process::id().to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(HostError::Spawn)?;
    let progress = Publisher::new();
    let deadline = Instant::now() + MAX_RUN;
    tokio::pin!(cancel);
    let mut outcome = tokio::select! {
        biased;
        _ = &mut cancel => Outcome::Cancelled,
        _ = sleep_until(deadline.into()) => Outcome::TimedOut,
        value = generate(&mut child, prompt.as_bytes(), budget, &progress) =>
            value.map_or(Outcome::Failed, Outcome::AwaitingReview),
    };
    if !reap(&mut child).await {
        return Err(HostError::UnconfirmedExit.into());
    }
    if matches!(outcome, Outcome::AwaitingReview(_)) {
        outcome = tokio::select! {
            biased;
            _ = &mut cancel => Outcome::Cancelled,
            _ = sleep_until(deadline.into()) => Outcome::TimedOut,
            value = std::future::ready(outcome) => value,
        };
    }
    Ok(outcome)
}

fn evidence(dispatch: &Dispatch, kind: &str) -> Result<EvidenceId, Error> {
    use std::fmt::Write as _;
    let mut id = format!("f15-llama-{kind}-");
    for byte in Sha256::digest(dispatch.reservation.fence) {
        let _ = write!(id, "{byte:02x}");
    }
    EvidenceId::parse(&id).map_err(|_| Error::Identity)
}

fn release(dispatch: &Dispatch) -> Result<Release, Error> {
    Ok(Release {
        reservation: dispatch.reservation.clone(),
        evidence: evidence(dispatch, "exit")?,
        resources_released: true,
        effects_resolved: true,
    })
}

fn report(dispatch: &Dispatch, g: &Generation) -> Result<(Report, Vec<u8>), Error> {
    let artifact = serde_json::to_vec(g).map_err(|_| Error::Protocol)?;
    Ok((
        Report {
            resources: g.resources,
            result: ResultRecord {
                evidence: evidence(dispatch, "result")?,
                snapshot: dispatch.reservation.snapshot,
                summary: "Local GGUF output pending review".into(),
                patch: None,
                tokens: Some(g.prompt_tokens + g.completion_tokens),
            },
            artifacts: vec![Artifact {
                kind: ArtifactKind::Review,
                digest: Sha256::digest(&artifact).into(),
                bytes: artifact.len() as u64,
                evidence: evidence(dispatch, "artifact")?,
            }],
        },
        artifact,
    ))
}

pub mod gateway;

fn review_progress(g: &Generation) -> Progress {
    Progress::AwaitingReview {
        prompt_tokens: g.prompt_tokens,
        completion_tokens: g.completion_tokens,
    }
}

fn frame_word(frame: &[u8], offset: usize) -> Result<u64, Error> {
    let bytes = frame
        .get(offset..offset + 4)
        .ok_or(Error::Protocol)?
        .try_into()
        .map_err(|_| Error::Protocol)?;
    Ok(u32::from_le_bytes(bytes).into())
}

#[derive(Default)]
struct Sequence {
    phase: u64,
    prompt: u64,
    sampled: u64,
}

impl Sequence {
    fn progress(&mut self, frame: &[u8; HEADER], budget: u64) -> Result<Progress, Error> {
        let phase = frame_word(frame, 4)?;
        let prompt = frame_word(frame, 8)?;
        let sampled = frame_word(frame, 12)?;
        if frame.get(..4) != Some(b"F15P") || prompt + sampled > budget.min(CONTEXT) || sampled > 64
        {
            return Err(Error::Protocol);
        }
        let value = match (self.phase, phase) {
            (0, 1) if prompt == 0 && sampled == 0 => Progress::LoadingModel,
            (1, 2) if prompt > 0 && prompt < budget.min(CONTEXT) && sampled == 0 => {
                Progress::EvaluatingPrompt {
                    prompt_tokens: prompt,
                }
            }
            (2 | 3, 3) if prompt == self.prompt && sampled == self.sampled + 1 => {
                Progress::Generating {
                    prompt_tokens: prompt,
                    sampled_tokens: sampled,
                }
            }
            _ => return Err(Error::Protocol),
        };
        (self.phase, self.prompt, self.sampled) = (phase, prompt, sampled);
        Ok(value)
    }

    fn accepts(&self, generation: &Generation) -> bool {
        self.phase == 3
            && self.prompt == generation.prompt_tokens
            && self.sampled == generation.completion_tokens
    }
}

// Direct child with no listener or descendants. Fixed-size progress headers
// contain counters only. A complete matching final frame, EOF and successful
// exit are all required before the result is considered for local review.
async fn generate(
    child: &mut Child,
    prompt: &[u8],
    budget: u64,
    progress: &Publisher,
) -> Result<Generation, Error> {
    let mut stdin = child.stdin.take().ok_or(Error::Protocol)?;
    let mut stdout = child.stdout.take().ok_or(Error::Protocol)?;
    stdin.write_all(prompt).await.map_err(|_| Error::Protocol)?;
    drop(stdin);
    let generation = read_generation(&mut stdout, budget, progress).await?;
    if !child.wait().await.map_err(|_| Error::Protocol)?.success() {
        return Err(Error::Protocol);
    }
    Ok(generation)
}

async fn read_generation(
    stdout: &mut (impl tokio::io::AsyncRead + Unpin),
    budget: u64,
    progress: &Publisher,
) -> Result<Generation, Error> {
    let mut frames = Sequence::default();
    let mut header = [0; HEADER];
    loop {
        stdout
            .read_exact(&mut header)
            .await
            .map_err(|_| Error::Protocol)?;
        if header.get(..4) == Some(b"F15G") {
            break;
        }
        progress.publish(frames.progress(&header, budget)?);
        // Keep cancellation/deadline responsive even if a small model has
        // already put all progress frames in the pipe.
        tokio::task::yield_now().await;
    }
    let size = usize::try_from(frame_word(&header, 12)?).map_err(|_| Error::Protocol)?;
    if size == 0 || size > MAX_TEXT {
        return Err(Error::Protocol);
    }
    let mut bytes = header.to_vec();
    bytes.resize(HEADER + size, 0);
    stdout
        .read_exact(&mut bytes[HEADER..])
        .await
        .map_err(|_| Error::Protocol)?;
    let mut generation = validate_completion(&bytes, budget)?;
    if !frames.accepts(&generation) {
        return Err(Error::Protocol);
    }
    let mut resource_frame = [0; 32];
    stdout
        .read_exact(&mut resource_frame)
        .await
        .map_err(|_| Error::Protocol)?;
    generation.resources = read_resources(&resource_frame)?;
    if stdout.read(&mut [0]).await.map_err(|_| Error::Protocol)? != 0 {
        return Err(Error::Protocol);
    }
    Ok(generation)
}

fn read_resources(
    frame: &[u8; 32],
) -> Result<Option<ai_agent_core::delegation::orchestration::history::ProcessUsage>, Error> {
    use ai_agent_core::delegation::orchestration::history::ProcessUsage;
    if &frame[..4] != b"F15U" {
        return Err(Error::Protocol);
    }
    let read = |offset| -> Result<u64, Error> {
        let bytes = frame.get(offset..offset + 8).ok_or(Error::Protocol)?;
        Ok(u64::from_le_bytes(
            bytes.try_into().map_err(|_| Error::Protocol)?,
        ))
    };
    let usage = ProcessUsage {
        user_cpu_us: read(8)?,
        system_cpu_us: read(16)?,
        peak_rss_bytes: read(24)?,
    };
    match frame_word(frame, 4)? {
        0 if frame[8..].iter().all(|byte| *byte == 0) => Ok(None),
        1 if usage.valid() => Ok(Some(usage)),
        _ => Err(Error::Protocol),
    }
}

fn validate_completion(raw: &[u8], budget: u64) -> Result<Generation, Error> {
    if raw.get(..4) != Some(b"F15G") {
        return Err(Error::Protocol);
    }
    let prompt_tokens = frame_word(raw, 4)?;
    let completion_tokens = frame_word(raw, 8)?;
    let size = frame_word(raw, 12)? as usize;
    let text = std::str::from_utf8(raw.get(HEADER..).ok_or(Error::Protocol)?)
        .map_err(|_| Error::Protocol)?;
    if prompt_tokens == 0
        || !(1..=64).contains(&completion_tokens)
        || prompt_tokens + completion_tokens > budget.min(CONTEXT)
        || text.len() != size
        || text.len() > MAX_TEXT
        || text.trim().is_empty()
        || text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(Error::Protocol);
    }
    Ok(Generation {
        text: text.into(),
        prompt_tokens,
        completion_tokens,
        resources: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn progress_frames_are_bounded_ordered_and_match_the_final_result() -> Result<(), Error> {
        fn frame(kind: &[u8; 4], a: u32, b: u32, c: u32) -> Vec<u8> {
            [
                kind.as_slice(),
                &a.to_le_bytes(),
                &b.to_le_bytes(),
                &c.to_le_bytes(),
            ]
            .concat()
        }
        let usage = [
            b"F15U".as_slice(),
            &1_u32.to_le_bytes(),
            &4_u64.to_le_bytes(),
            &5_u64.to_le_bytes(),
            &8192_u64.to_le_bytes(),
        ]
        .concat();
        let frames = [
            frame(b"F15P", 1, 0, 0),
            frame(b"F15P", 2, 4, 0),
            frame(b"F15P", 3, 4, 1),
            frame(b"F15P", 3, 4, 2),
            frame(b"F15G", 4, 2, 2),
            b"ok".to_vec(),
            usage.clone(),
        ];
        let publisher = Publisher::new();
        let receiver = publisher.subscribe();
        assert_eq!(receiver.current(), Progress::Started);
        let generation = read_generation(&mut frames.concat().as_slice(), 6, &publisher).await?;
        assert_eq!(generation.text, "ok");
        let usage_reported = generation.resources.ok_or(Error::Protocol)?;
        assert_eq!(usage_reported.user_cpu_us, 4);
        assert_eq!(usage_reported.system_cpu_us, 5);
        assert_eq!(usage_reported.peak_rss_bytes, 8192);
        // Resource metadata must not change the result artifact or parent export.
        assert!(
            !serde_json::to_string(&generation)
                .map_err(|_| Error::Protocol)?
                .contains("resources")
        );
        assert_eq!(
            receiver.current(),
            Progress::Generating {
                prompt_tokens: 4,
                sampled_tokens: 2
            }
        );
        drop(publisher);
        assert_eq!(receiver.current(), Progress::UnconfirmedExit);

        let valid = frames.concat();
        let mut unknown = [0; 32];
        unknown[..4].copy_from_slice(b"F15U");
        let header_and_text = frames[..6].concat();
        assert_eq!(
            read_generation(
                &mut [header_and_text.clone(), unknown.to_vec()]
                    .concat()
                    .as_slice(),
                6,
                &Publisher::new()
            )
            .await?
            .resources,
            None
        );
        let mut invalid_state = usage.clone();
        invalid_state[4] = 0; // unavailable may not carry numbers
        let mut invalid_sum = usage.clone();
        invalid_sum[8..16].copy_from_slice(&u64::MAX.to_le_bytes());
        let mut invalid_rss = usage.clone();
        invalid_rss[24] = 1; // Linux resident peak has KiB precision
        let cases = [
            frames[4..].concat(),    // old bridge without progress
            header_and_text.clone(), // v2 lacks the explicit resource record
            [header_and_text.clone(), invalid_state].concat(),
            [header_and_text.clone(), invalid_sum].concat(),
            [header_and_text.clone(), invalid_rss].concat(),
            [valid.clone(), usage].concat(), // a second resource record
            [
                frames[..2].concat(),
                frame(b"F15P", 3, 4, 2),
                frames[3..].concat(),
            ]
            .concat(), // skip
            [frames[..3].concat(), frames[2..].concat()].concat(), // replay
            [
                frames[..3].concat(),
                frame(b"F15P", 3, 5, 2),
                frames[4..].concat(),
            ]
            .concat(), // changed prompt
            [
                frames[..4].concat(),
                frame(b"F15G", 4, 1, 2),
                b"ok".to_vec(),
            ]
            .concat(), // mismatch
            [frames[..4].concat(), frame(b"F15G", 4, 2, 8193)].concat(), // oversized
            valid[..valid.len() - 1].to_vec(), // truncated
            [valid.clone(), vec![0]].concat(), // trailing bytes
        ];
        for invalid in cases {
            assert!(
                read_generation(&mut invalid.as_slice(), 6, &Publisher::new())
                    .await
                    .is_err()
            );
        }
        assert!(
            read_generation(&mut valid.as_slice(), 5, &Publisher::new())
                .await
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn only_a_complete_bounded_reply_can_be_reviewed() -> Result<(), Error> {
        let sample = b"F15G\x02\0\0\0\x03\0\0\0\x06\0\0\0sample";
        assert_eq!(validate_completion(sample, 5)?.completion_tokens, 3);
        assert!(validate_completion(sample, 4).is_err());
        assert!(validate_completion(&sample[..sample.len() - 1], 5).is_err());
        let mut wrong = sample.to_vec();
        wrong[0] = b'X';
        assert!(validate_completion(&wrong, 5).is_err());
        wrong[0] = b'F';
        wrong[HEADER] = 0x1b;
        assert!(validate_completion(&wrong, 5).is_err());
        Ok(())
    }
}
