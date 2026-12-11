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

pub const WORKER: &str = "lab-f15-llama-pipe-v1";
const CONTEXT: u64 = 512;
const MAX_PROMPT: usize = 4096;
const MAX_TEXT: usize = 8192;
const HEADER: usize = 16;
const MAX_MODEL: u64 = 512 * 1024 * 1024;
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
    Sha256::digest(b"rustollama/f15/llama-pipe/v1/cpu/ctx512/threads1/greedy/no-tools").into()
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Generation {
    pub text: String,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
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
    if c.worker != WORKER
        || c.location != Location::LocalSecondary
        || c.backend != Backend::Cpu
        || c.runtime_digest != files.executable_digest
        || c.model_digest != files.model_digest
        || c.configuration != configuration()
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
    let child = Command::new(&files.executable)
        .env_clear()
        .current_dir("/")
        .arg(&files.model)
        .arg(budget.min(CONTEXT).to_string())
        .arg(std::process::id().to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(HostError::Spawn)?;
    Ok(Running {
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

    pub async fn finish(
        mut self,
        coordinator: &mut Coordinator,
        cancel: impl Future<Output = ()>,
    ) -> Result<Outcome, Error> {
        let r = &self.dispatch.reservation;
        if !coordinator
            .active(&r.scope, &r.parent)?
            .contains(&self.dispatch)
        {
            return Err(Error::Identity);
        }
        tokio::pin!(cancel);
        let mut outcome = if coordinator.state(&r.scope, &r.parent, &r.task)? != State::Running {
            Outcome::Cancelled
        } else {
            tokio::select! {
                biased;
                _ = &mut cancel => Outcome::Cancelled,
                _ = sleep_until(self.deadline.into()) => Outcome::TimedOut,
                value = generate(&mut self.child, self.prompt.as_bytes(), self.budget) =>
                    value.map_or(Outcome::Failed, Outcome::AwaitingReview),
            }
        };
        // Never settle based on the response alone. Only reap the exact child.
        if !reap(&mut self.child).await {
            coordinator.lost(&r.scope, &r.parent, &self.dispatch)?;
            return Err(HostError::UnconfirmedExit.into());
        }
        coordinator.advance(elapsed_ms(self.parent_start)?)?;
        if matches!(outcome, Outcome::AwaitingReview(_)) {
            outcome = tokio::select! {
                biased;
                _ = &mut cancel => Outcome::Cancelled,
                _ = sleep_until(self.deadline.into()) => Outcome::TimedOut,
                result = std::future::ready(outcome) => result,
            };
            if matches!(outcome, Outcome::AwaitingReview(_))
                && coordinator.state(&r.scope, &r.parent, &r.task)? != State::Running
            {
                outcome = Outcome::TimedOut;
            }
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
        Ok(outcome)
    }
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

// Direct child with no listener and no descendants. The response is a fixed
// little-endian frame, not logs; stderr is never mixed into model output.
async fn generate(child: &mut Child, prompt: &[u8], budget: u64) -> Result<Generation, Error> {
    let mut stdin = child.stdin.take().ok_or(Error::Protocol)?;
    let stdout = child.stdout.take().ok_or(Error::Protocol)?;
    stdin.write_all(prompt).await.map_err(|_| Error::Protocol)?;
    drop(stdin);
    let mut bytes = Vec::new();
    stdout
        .take((HEADER + MAX_TEXT + 1) as u64)
        .read_to_end(&mut bytes)
        .await
        .map_err(|_| Error::Protocol)?;
    if bytes.len() > HEADER + MAX_TEXT
        || !child.wait().await.map_err(|_| Error::Protocol)?.success()
    {
        return Err(Error::Protocol);
    }
    validate_completion(&bytes, budget)
}

fn validate_completion(raw: &[u8], budget: u64) -> Result<Generation, Error> {
    let word = |offset| -> Result<u64, Error> {
        let bytes = raw
            .get(offset..offset + 4)
            .ok_or(Error::Protocol)?
            .try_into()
            .map_err(|_| Error::Protocol)?;
        Ok(u32::from_le_bytes(bytes).into())
    };
    if raw.get(..4) != Some(b"F15G") {
        return Err(Error::Protocol);
    }
    let prompt_tokens = word(4)?;
    let completion_tokens = word(8)?;
    let size = word(12)? as usize;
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
    })
}

#[cfg(test)]
mod tests {
    use super::*;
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
