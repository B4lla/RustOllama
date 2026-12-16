//! Offline review of an exact local dispatch attempt. No process inspection,
//! automatic release, retry, result authentication or product authorization.
//! The operator independently establishes that the previous process tree
//! is gone. Checkpoint compare-and-swap is not an OS fence.
use super::{
    CheckpointStore, CommitMetadata, DurableError, Operation, decode, dispatch::job_binding, encode,
};
use crate::{
    Revision,
    scheduler::{Error, Lease, Outcome, Scheduler, State},
};
use ai_tool_broker::Scope;
use serde::Serialize;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Attempt {
    pub generation: u64,
    pub lease: Lease,
    pub revision: Revision,
    pub binding_sha256: String,
    pub max_tokens: u64,
    pub state: State,
    /// False for reconstructed terminal attempts: the current checkpoint
    /// does not retain the old worker. Caller must verify attempt history.
    pub retained_lease: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Action {
    Quarantine,
    AcceptResult,
    Fail,
    Cancel,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Review {
    pub attempt: Attempt,
    pub action: Action,
    pub result_sha256: Option<String>,
    pub review_sha256: String,
    pub next_generation: u64,
}
pub struct RecoverySession<S> {
    store: S,
    scope: Scope,
    state: Scheduler,
    generation: u64,
    bytes: Vec<u8>,
    poisoned: bool,
}
fn bad(e: Error) -> DurableError {
    DurableError::Scheduler(e)
}
fn sha_ok(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
impl<S: CheckpointStore> RecoverySession<S> {
    pub async fn open(mut store: S, scope: Scope) -> Result<Self, DurableError> {
        let bytes = store
            .load()
            .await
            .map_err(DurableError::Store)?
            .ok_or(DurableError::Missing)?;
        let (state, generation) = decode(&scope, &bytes)?;
        if state.shared.is_some() || state.jobs.values().any(|e| e.control.is_some()) {
            return Err(bad(Error::Denied));
        }
        Ok(Self {
            store,
            scope,
            state,
            generation,
            bytes,
            poisoned: false,
        })
    }
    pub fn attempt(&self, job: &str, due: u64) -> Result<Attempt, DurableError> {
        if self.poisoned {
            return Err(DurableError::Poisoned);
        }
        let e = self.state.jobs.get(job).ok_or(bad(Error::Missing))?;
        let r = e.records.get(&due).ok_or(bad(Error::Missing))?;
        let binding = job_binding(&self.scope, &e.job).map_err(|_| bad(Error::Denied))?;
        if r.attempt == 0 || r.state == State::Pending {
            return Err(bad(Error::State));
        }
        let (lease, retained_lease) = match &r.lease {
            Some(l)
                if matches!(
                    l.worker.as_str(),
                    "local-probe"
                        | "local-probe-sealed"
                        | "local-probe-fenced"
                        | "local-probe-fenced-sealed"
                ) =>
            {
                (l.clone(), true)
            }
            Some(_) => return Err(bad(Error::Denied)),
            None if matches!(r.state, State::Succeeded | State::Failed | State::Cancelled) => (
                Lease {
                    job: job.into(),
                    due_ms: due,
                    attempt: r.attempt,
                    worker: "local-probe".into(),
                },
                false,
            ),
            None => return Err(bad(Error::State)),
        };
        Ok(Attempt {
            generation: self.generation,
            lease,
            revision: e.job.revision,
            binding_sha256: binding.sha256,
            max_tokens: e.job.max_tokens,
            state: r.state,
            retained_lease,
        })
    }
    fn prepare(
        &self,
        job: &str,
        due: u64,
        action: Action,
        result_sha256: Option<&str>,
    ) -> Result<(Review, Scheduler, Vec<u8>, Operation), DurableError> {
        let a = self.attempt(job, due)?;
        if !a.retained_lease {
            return Err(bad(Error::State));
        }
        // Never free one lease while another possibly live local execution
        // exists. This recovery consumer is deliberately serial-only.
        if self
            .state
            .jobs
            .values()
            .flat_map(|e| e.records.values())
            .filter(|r| r.state.occupies_slot())
            .count()
            != 1
        {
            return Err(bad(Error::State));
        }
        if result_sha256.is_some_and(|s| !sha_ok(s)) {
            return Err(bad(Error::Invalid));
        }
        let mut next = self.state.clone();
        let operation = match action {
            Action::Quarantine => {
                if !matches!(
                    a.state,
                    State::Claimed | State::Running | State::CancelRequested
                ) {
                    return Err(bad(Error::State));
                }
                let e = next.jobs.get_mut(job).ok_or(bad(Error::Missing))?;
                let r = Scheduler::record_mut(e, &a.lease).map_err(bad)?;
                r.state = State::Unknown;
                Operation::Restore
            }
            Action::AcceptResult | Action::Fail | Action::Cancel => {
                if a.state != State::Unknown {
                    return Err(bad(Error::State));
                }
                // The caller must attest the result file was fully checked.
                // Absence permits failure/cancel, never success. A retained
                // result requires review rather than silently discarding it.
                let outcome = match (action, result_sha256) {
                    (Action::AcceptResult, Some(_)) => Outcome::Success,
                    (Action::Fail, None) => Outcome::Failure,
                    (Action::Cancel, None) => Outcome::Cancelled,
                    _ => return Err(bad(Error::Denied)),
                };
                next.reconcile(&self.scope, &a.lease, outcome, true)
                    .map_err(bad)?;
                Operation::Reconcile
            }
        };
        let next_generation = self
            .generation
            .checked_add(1)
            .ok_or(DurableError::GenerationExhausted)?;
        let bytes = encode(&next, next_generation)?;
        let evidence =
            serde_json::to_vec(&("rustollama-local-recovery-v1", &a, action, result_sha256))
                .map_err(|_| DurableError::InvalidCheckpoint)?;
        let mut h = Sha256::new();
        h.update(Sha256::digest(&self.bytes));
        h.update(Sha256::digest(&bytes));
        h.update(Sha256::digest(evidence));
        let review = Review {
            attempt: a,
            action,
            result_sha256: result_sha256.map(str::to_owned),
            review_sha256: format!("{:x}", h.finalize()),
            next_generation,
        };
        Ok((review, next, bytes, operation))
    }
    pub fn preview(
        &self,
        job: &str,
        due: u64,
        action: Action,
        result_sha256: Option<&str>,
    ) -> Result<Review, DurableError> {
        Ok(self.prepare(job, due, action, result_sha256)?.0)
    }
    /// Confirmed exclusive offline review. For resolution the caller has
    /// independently verified worker exit and the requested outcome. No
    /// proof is implied by the boolean, the result hash, or the file lock.
    pub async fn apply(
        &mut self,
        job: &str,
        due: u64,
        action: Action,
        result_sha256: Option<&str>,
        expected: &str,
        confirmed_exclusive: bool,
    ) -> Result<Review, DurableError> {
        if !confirmed_exclusive {
            return Err(bad(Error::Denied));
        }
        let (r, next, bytes, op) = self.prepare(job, due, action, result_sha256)?;
        if r.review_sha256 != expected {
            return Err(bad(Error::Stale));
        }
        self.poisoned = true;
        self.store
            .commit(
                Some(&self.bytes),
                &bytes,
                CommitMetadata {
                    operation: op,
                    rejection: None,
                },
            )
            .await
            .map_err(DurableError::Store)?;
        self.generation = r.next_generation;
        self.state = next;
        self.bytes = bytes;
        self.poisoned = false;
        Ok(r)
    }
}
