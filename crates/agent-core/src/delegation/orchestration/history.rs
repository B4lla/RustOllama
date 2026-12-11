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

impl Coordinator {
    /// Freeze a nonempty terminal run with no held dispatch. A failed
    /// attempt to seal changes nothing; successful repeat calls are stable.
    pub fn seal_history(&mut self, scope: &Scope, parent: &RunId) -> Result<CapturedRun, Error> {
        let progress = self.progress(scope, parent)?;
        if !self.dispatches.is_empty() || progress.tasks.is_empty() {
            return Err(Error::Busy);
        }
        let scope_hash = scope_digest(scope)?;
        let mut tasks = Vec::with_capacity(progress.tasks.len());
        for task in progress.tasks {
            let outcome = Outcome::from_state(task.state)?;
            let result_evidence = self
                .reports
                .get(&task.task)
                .map(|report| report.report.result.evidence.as_str().to_owned());
            tasks.push(ClosedTask {
                intent_fingerprint: self.intent_fingerprints.get(&task.task).copied(),
                task: task.task,
                agent: task.agent,
                role: task.role,
                outcome,
                node: task.node,
                token_budget: task.token_budget,
                reported_tokens: task.reported_tokens,
                result_evidence,
            });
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
        self.dag.stopped = true;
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
