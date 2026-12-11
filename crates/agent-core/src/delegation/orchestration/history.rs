//! Terminal metadata for a trusted host's audit trail, not a recovery format.
use super::{Coordinator, Digest, Error, catalog::scope_digest};
use crate::delegation::{Role, State, id_ok};
use ai_domain::{EvidenceId, RunId};
use ai_tool_broker::Scope;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

const VERSION: u16 = 1;
const MAX_TASKS: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Accepted,
    Rejected,
    Failed,
    Blocked,
    Cancelled,
}

impl Outcome {
    fn from_state(state: State) -> Result<Self, Error> {
        match state {
            State::Accepted => Ok(Self::Accepted),
            State::Rejected => Ok(Self::Rejected),
            State::Failed => Ok(Self::Failed),
            State::Blocked => Ok(Self::Blocked),
            State::Cancelled => Ok(Self::Cancelled),
            _ => Err(Error::Busy),
        }
    }
}

/// Kernel accounting reported by the pinned Linux CPU bridge through
/// completion. This is process-local measurement, not device allocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProcessUsage {
    pub user_cpu_us: u64,
    pub system_cpu_us: u64,
    pub peak_rss_bytes: u64,
}

impl ProcessUsage {
    pub fn valid(self) -> bool {
        self.user_cpu_us.checked_add(self.system_cpu_us).is_some()
            && self.peak_rss_bytes > 0
            && self.peak_rss_bytes % 1024 == 0
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClosedTask {
    pub task: String,
    pub agent: String,
    pub role: Role,
    pub outcome: Outcome,
    pub node: Option<u64>,
    pub token_budget: u64,
    pub reported_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resources: Option<ProcessUsage>,
    pub result_evidence: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intent_fingerprint: Option<Digest>,
}

/// Observational DTO. Parsing a saved record cannot construct a live run or a
/// CapturedRun; disk contents do not grant any runtime authority.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunHistory {
    version: u16,
    scope: Digest,
    key: Digest,
    run: String,
    catalog_revision: Option<u64>,
    tasks: Vec<ClosedTask>,
}

impl RunHistory {
    pub fn key(&self) -> Digest {
        self.key
    }

    pub fn run(&self) -> &str {
        &self.run
    }

    pub fn tasks(&self) -> &[ClosedTask] {
        &self.tasks
    }

    pub fn validate_for(&self, scope: &Scope) -> Result<(), Error> {
        if self.scope != scope_digest(scope)? {
            return Err(crate::delegation::Error::Scope.into());
        }
        if self.version != VERSION
            || self.key == [0; 32]
            || !id_ok(&self.run)
            || self.tasks.is_empty()
            || self.tasks.len() > MAX_TASKS
            || self.tasks.windows(2).any(|w| w[0].task >= w[1].task)
        {
            return Err(Error::Invalid);
        }
        for task in &self.tasks {
            let reviewed = matches!(task.outcome, Outcome::Accepted | Outcome::Rejected);
            if !id_ok(&task.task)
                || !id_ok(&task.agent)
                || task.node == Some(0)
                || task
                    .intent_fingerprint
                    .is_some_and(|fingerprint| fingerprint == [0; 32] || task.node.is_none())
                || task.token_budget == 0
                || task
                    .reported_tokens
                    .is_some_and(|used| used > task.token_budget)
                || task
                    .resources
                    .is_some_and(|usage| !reviewed || !usage.valid())
                || reviewed != task.reported_tokens.is_some()
                || reviewed != task.result_evidence.is_some()
                || (reviewed && task.node.is_none())
                || task
                    .result_evidence
                    .as_ref()
                    .is_some_and(|id| EvidenceId::parse(id).is_err())
            {
                return Err(Error::Invalid);
            }
        }
        Ok(())
    }
}

/// Only a successfully sealed coordinator can construct this token. The
/// underlying DTO is metadata, never a worker handle or fence.
pub struct CapturedRun(RunHistory);

impl CapturedRun {
    pub fn history(&self) -> &RunHistory {
        &self.0
    }
}

/// A single terminal task, captured from a coordinator without freezing its
/// run. The same row must appear later in the complete run archive.
pub struct CapturedTask(CapturedRun);

impl CapturedTask {
    pub fn record(&self) -> &RunHistory {
        self.0.history()
    }
}

impl Coordinator {
    /// Freeze a nonempty terminal run with no held dispatch. A failed
    /// attempt to seal changes nothing; successful repeat calls are stable.
    pub fn seal_history(&mut self, scope: &Scope, parent: &RunId) -> Result<CapturedRun, Error> {
        let record = self.terminal_record(scope, parent, None)?;
        self.dag.stopped = true;
        Ok(record)
    }

    /// Checkpoint one settled dispatch so the same node may be used for
    /// another admitted task before the whole DAG closes. No release is
    /// asserted for an active, unreviewed, or unknown task.
    pub fn capture_terminal_task(
        &self,
        scope: &Scope,
        parent: &RunId,
        id: &str,
    ) -> Result<CapturedTask, Error> {
        self.dag.check(scope, parent)?;
        if !self.intent_fingerprints.contains_key(id) {
            return Err(Error::Stale);
        }
        Ok(CapturedTask(self.terminal_record(
            scope,
            parent,
            Some(id),
        )?))
    }

    fn terminal_record(
        &self,
        scope: &Scope,
        parent: &RunId,
        only: Option<&str>,
    ) -> Result<CapturedRun, Error> {
        let progress = self.progress(scope, parent)?;
        if only.map_or_else(
            || !self.dispatches.is_empty(),
            |id| self.dispatches.contains_key(id),
        ) {
            return Err(Error::Busy);
        }
        let scope_hash = scope_digest(scope)?;
        let mut tasks = Vec::new();
        for task in progress
            .tasks
            .into_iter()
            .filter(|task| only.is_none_or(|id| id == task.task))
        {
            let outcome = Outcome::from_state(task.state)?;
            // A cancellation can discard an already reaped but unreviewed
            // result. Do not retain its usage or evidence in a cancelled row.
            let reviewed = matches!(outcome, Outcome::Accepted | Outcome::Rejected);
            let result_evidence = if reviewed {
                self.reports
                    .get(&task.task)
                    .map(|report| report.report.result.evidence.as_str().to_owned())
            } else {
                None
            };
            let resources = if reviewed {
                self.reports
                    .get(&task.task)
                    .and_then(|report| report.report.resources)
            } else {
                None
            };
            tasks.push(ClosedTask {
                intent_fingerprint: self.intent_fingerprints.get(&task.task).copied(),
                task: task.task,
                agent: task.agent,
                role: task.role,
                outcome,
                node: task.node,
                token_budget: task.token_budget,
                reported_tokens: if reviewed { task.reported_tokens } else { None },
                resources,
                result_evidence,
            });
        }
        if tasks.is_empty() {
            return Err(Error::Busy);
        }
        let record = RunHistory {
            version: VERSION,
            scope: scope_hash,
            key: run_key(scope_hash, self.epoch, parent),
            run: parent.as_str().into(),
            catalog_revision: progress.catalog_revision,
            tasks,
        };
        record.validate_for(scope)?;
        Ok(CapturedRun(record))
    }
}

pub(super) fn run_key(scope: Digest, epoch: Digest, parent: &RunId) -> Digest {
    let mut sha = Sha256::new();
    sha.update(b"rustollama/f15/closed-run/v1");
    sha.update(scope);
    sha.update(epoch);
    sha.update(parent.as_str().as_bytes());
    sha.finalize().into()
}
