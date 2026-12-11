//! Linux lab adapter for one fixed, read-only snapshot operation. No model,
//! commands, file paths, network or credentials cross the worker protocol.
use crate::agent_catalog;
use ai_agent_core::delegation::{
    Completion, Model, ResultRecord, State,
    orchestration::{
        Artifact, ArtifactKind, Backend, Coordinator, Digest, Dispatch, Location, Release, Report,
    },
};
use ai_domain::{EvidenceId, RunId};
use ai_tool_broker::Scope;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::{
    future::Future,
    io::{self, Read},
    path::Path,
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, Command},
    time::{sleep_until, timeout},
};

const MAX_INPUT: usize = 256 * 1024;
const MAX_OUTPUT: u64 = 512;
const MAX_RUN: Duration = Duration::from_secs(10);
pub(crate) const REAP: Duration = Duration::from_secs(3);
pub const WORKER: &str = "lab-f15-inspect-text-v1";
pub const PROFILE_MODEL: &str = "lab-text-inspection-no-model";

pub fn profile_digest() -> Digest {
    Sha256::digest(b"rustollama/f15/lab/text-inspection/v1").into()
}

#[derive(Debug)]
pub enum Error {
    InvalidInput,
    WrongRoute,
    Clock,
    RuntimeUnavailable,
    Coordinator(ai_agent_core::delegation::orchestration::Error),
    Journal(agent_catalog::Error),
    Spawn(io::Error),
    UnconfirmedExit,
}

impl From<ai_agent_core::delegation::orchestration::Error> for Error {
    fn from(error: ai_agent_core::delegation::orchestration::Error) -> Self {
        Self::Coordinator(error)
    }
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Inspection {
    version: u8,
    pub bytes: usize,
    pub lines: usize,
    pub nonblank_lines: usize,
    sha256: Digest,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    AwaitingReview(Inspection),
    Cancelled,
    TimedOut,
    Failed,
}

/// Owns the directly spawned child. Discarding the handle requests a kill but
/// is not confirmation of exit: the durable attempt stays unresolved.
#[must_use]
pub struct Running {
    child: Child,
    input: Vec<u8>,
    dispatch: Dispatch,
    scope: Scope,
    parent: RunId,
    parent_start: Instant,
    deadline: Instant,
}

pub(crate) fn elapsed_ms(parent_start: Instant) -> Result<u64, Error> {
    let elapsed = Instant::now()
        .checked_duration_since(parent_start)
        .ok_or(Error::Clock)?;
    elapsed.as_millis().try_into().map_err(|_| Error::Clock)
}

fn valid(input: &[u8]) -> Option<&str> {
    if input.is_empty() || input.len() > MAX_INPUT || input.contains(&0) {
        return None;
    }
    std::str::from_utf8(input).ok()
}

/// `daemon_exe` and `parent_start` come from the trusted host (normally
/// current_exe and the parent run's monotonic clock), never from the task or
/// model. `snapshot` for this lab profile means SHA-256 of exact UTF-8 bytes,
/// not a product workspace manifest or permission to read a file.
pub fn start(
    coordinator: &mut Coordinator,
    catalog: &Path,
    daemon_exe: &Path,
    dispatch: &Dispatch,
    parent_start: Instant,
    input: Vec<u8>,
) -> Result<Running, Error> {
    let reservation = &dispatch.reservation;
    let route = &dispatch.candidate;
    if !daemon_exe.is_absolute()
        || route.worker != WORKER
        || route.runtime_digest != profile_digest()
        || !matches!(&route.model, Model::Local { model } if model == PROFILE_MODEL)
        || route.location != Location::LocalSecondary
        || route.backend != Backend::Cpu
        || route.isolated_write
        || !route.tools.is_empty()
    {
        return Err(Error::WrongRoute);
    }
    if valid(&input).is_none() || Digest::from(Sha256::digest(&input)) != reservation.snapshot {
        return Err(Error::InvalidInput);
    }
    tokio::runtime::Handle::try_current().map_err(|_| Error::RuntimeUnavailable)?;
    let scope = &reservation.scope;
    let parent = &reservation.parent;
    coordinator.advance(elapsed_ms(parent_start)?)?;
    let intent = coordinator.checkpoint_dispatch(scope, parent, dispatch)?;
    let limit = parent_start
        .checked_add(Duration::from_millis(reservation.deadline_ms))
        .ok_or(Error::Clock)?;
    let deadline = limit.min(Instant::now() + MAX_RUN);
    if Instant::now() >= deadline {
        return Err(Error::Clock);
    }
    agent_catalog::record_dispatch_intent(catalog, scope, &intent).map_err(Error::Journal)?;
    // The durable write may have consumed the budget. A late or uncertain
    // write must not become authority to start; recovery remains conservative.
    coordinator.advance(elapsed_ms(parent_start)?)?;
    coordinator.checkpoint_dispatch(scope, parent, dispatch)?;
    if Instant::now() >= deadline {
        return Err(Error::Clock);
    }
    let child = Command::new(daemon_exe)
        .arg(WORKER)
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(Error::Spawn)?;
    Ok(Running {
        child,
        input,
        dispatch: dispatch.clone(),
        scope: scope.clone(),
        parent: parent.clone(),
        parent_start,
        deadline,
    })
}

impl Running {
    /// Supervise until direct process reap. Cancellation wins a simultaneous
    /// result; expired work cannot enter review even if exit was successful.
    /// Dropping this future only requests kill and cannot settle the attempt.
    pub async fn finish(
        mut self,
        coordinator: &mut Coordinator,
        cancel: impl Future<Output = ()>,
    ) -> Result<Outcome, Error> {
        if !coordinator
            .active(&self.scope, &self.parent)?
            .contains(&self.dispatch)
        {
            return Err(Error::WrongRoute);
        }
        tokio::pin!(cancel);
        let mut outcome =
            if coordinator.state(&self.scope, &self.parent, &self.dispatch.reservation.task)?
                != State::Running
            {
                Outcome::Cancelled
            } else if Instant::now() >= self.deadline {
                Outcome::TimedOut
            } else {
                tokio::select! {
                    biased;
                    _ = &mut cancel => Outcome::Cancelled,
                    _ = sleep_until(self.deadline.into()) => Outcome::TimedOut,
                    result = exchange(&mut self.child, &self.input) => match result {
                        Ok(bytes) => verify_result(&bytes, &self.input)
                            .map_or(Outcome::Failed, Outcome::AwaitingReview),
                        Err(_) => Outcome::Failed,
                    },
                }
            };
        // This is the only worker, with no descendants by contract. No PID
        // files, guesses, or signals to a process not owned by this handle.
        if !reap(&mut self.child).await {
            coordinator.lost(&self.scope, &self.parent, &self.dispatch)?;
            return Err(Error::UnconfirmedExit);
        }
        coordinator.advance(elapsed_ms(self.parent_start)?)?;
        let task = &self.dispatch.reservation.task;
        if matches!(outcome, Outcome::AwaitingReview(_)) {
            outcome = tokio::select! {
                biased;
                _ = &mut cancel => Outcome::Cancelled,
                result = std::future::ready(outcome) => result,
            };
            if matches!(outcome, Outcome::AwaitingReview(_))
                && (Instant::now() >= self.deadline
                    || coordinator.state(&self.scope, &self.parent, task)? != State::Running)
            {
                outcome = Outcome::TimedOut;
            }
        }
        let evidence = |kind: &str| {
            let hash = Sha256::digest(self.dispatch.reservation.fence);
            let mut id = format!("f15-inspect-{kind}-");
            use std::fmt::Write as _;
            for byte in hash {
                let _ = write!(id, "{byte:02x}");
            }
            EvidenceId::parse(&id).map_err(|_| Error::WrongRoute)
        };
        let release = Release {
            reservation: self.dispatch.reservation.clone(),
            evidence: evidence("exit")?,
            resources_released: true,
            effects_resolved: true,
        };
        match &outcome {
            Outcome::AwaitingReview(report) => {
                let summary = format!(
                    "{} bytes; {} lines; {} nonblank",
                    report.bytes, report.lines, report.nonblank_lines
                );
                let artifact = serde_json::to_vec(report).map_err(|_| Error::InvalidInput)?;
                coordinator.report(
                    &self.scope,
                    &self.parent,
                    release,
                    Report {
                        resources: None,
                        result: ResultRecord {
                            evidence: evidence("result")?,
                            snapshot: self.dispatch.reservation.snapshot,
                            summary,
                            patch: None,
                            tokens: Some(0),
                        },
                        artifacts: vec![Artifact {
                            kind: ArtifactKind::Review,
                            digest: Sha256::digest(&artifact).into(),
                            bytes: artifact.len() as u64,
                            evidence: evidence("artifact")?,
                        }],
                    },
                )?;
            }
            Outcome::Cancelled | Outcome::TimedOut => {
                coordinator.cancel(&self.scope, &self.parent, task)?;
                coordinator.confirm_stop(
                    &self.scope,
                    &self.parent,
                    release,
                    Completion::Cancelled,
                )?;
            }
            Outcome::Failed => {
                coordinator.confirm_stop(&self.scope, &self.parent, release, Completion::Failed)?;
            }
        }
        Ok(outcome)
    }
}

async fn exchange(child: &mut Child, input: &[u8]) -> io::Result<Vec<u8>> {
    let mut pipe = child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("missing input pipe"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("missing output pipe"))?;
    // The fixed worker reads until EOF before emitting any output.
    pipe.write_all(input).await?;
    drop(pipe);
    let mut bytes = Vec::new();
    stdout.take(MAX_OUTPUT + 1).read_to_end(&mut bytes).await?;
    if bytes.len() as u64 > MAX_OUTPUT || !child.wait().await?.success() {
        return Err(io::Error::other("inspection did not complete successfully"));
    }
    Ok(bytes)
}

pub(crate) async fn reap(child: &mut Child) -> bool {
    drop(child.stdin.take());
    drop(child.stdout.take());
    if matches!(child.try_wait(), Ok(Some(_))) {
        return true;
    }
    // A race with voluntary exit is allowed; only wait can prove termination.
    let _ = child.start_kill();
    matches!(timeout(REAP, child.wait()).await, Ok(Ok(_)))
}

fn verify_result(bytes: &[u8], input: &[u8]) -> Option<Inspection> {
    let reported: Inspection = serde_json::from_slice(bytes).ok()?;
    // Compare the exact digest and all metrics to the same frozen bytes.
    (reported == inspect(input)?).then_some(reported)
}

fn inspect(bytes: &[u8]) -> Option<Inspection> {
    let text = valid(bytes)?;
    Some(Inspection {
        version: 1,
        bytes: bytes.len(),
        lines: text.lines().count(),
        nonblank_lines: text.lines().filter(|line| !line.trim().is_empty()).count(),
        sha256: Sha256::digest(bytes).into(),
    })
}

/// Internal daemon worker entry point: only bounded UTF-8 bytes on stdin.
/// No filesystem reads/writes or launches; one structured report on stdout.
pub fn worker(input: impl io::Read, output: impl io::Write) -> io::Result<()> {
    let mut bytes = Vec::new();
    input.take(MAX_INPUT as u64 + 1).read_to_end(&mut bytes)?;
    let report = inspect(&bytes).ok_or_else(|| io::Error::other("invalid inspection input"))?;
    serde_json::to_writer(output, &report)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn report_must_match_exact_frozen_bytes_and_metrics() -> Result<(), serde_json::Error> {
        let input = "uno\r\n\nárbol\n".as_bytes();
        let correct = serde_json::to_vec(&inspect(input))?;
        assert_eq!(verify_result(&correct, input).map(|p| p.lines), Some(3));
        assert!(verify_result(&correct, b"different").is_none());
        let Some(mut incorrect) = inspect(input) else {
            panic!("bad fixture")
        };
        incorrect.nonblank_lines = 3;
        assert!(verify_result(&serde_json::to_vec(&incorrect)?, input).is_none());
        assert!(verify_result(br#"{"version":1,"command":"no"}"#, input).is_none());
        Ok(())
    }
}
