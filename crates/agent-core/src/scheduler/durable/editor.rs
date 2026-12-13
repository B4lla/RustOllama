//! Offline scheduler configuration consumer. No worker or provider effects.
//! Open is read-only and never recovers leases. All changes use exact
//! checkpoint CAS, after preview against the same immutable generation.
use super::{CheckpointStore, CommitMetadata, DurableError, Operation, decode, encode};
use crate::{
    Revision,
    scheduler::{
        Error, Job, Occurrence, Scheduler, State, presentation::UiAction, timeline::CalendarDraft,
    },
};
use ai_tool_broker::Scope;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Edit {
    Register {
        job: Job,
        calendar: Option<CalendarDraft>,
    },
    Replace {
        old: String,
        expected_revision: Revision,
        job: Job,
        calendar: Option<CalendarDraft>,
    },
    Control {
        job: String,
        revision: Revision,
        action: UiAction,
    },
    Advance {
        now_ms: u64,
    },
    Extend {
        job: String,
        revision: Revision,
        expected_through_ms: u64,
        through_ms: u64,
    },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct JobObservation {
    pub id: String,
    pub revision: Revision,
    pub target: crate::scheduler::Target,
    pub recurring: bool,
    pub paused: bool,
    pub pending: Vec<Occurrence>,
    pub terminal: Vec<(u64, State)>,
    pub coverage_until_ms: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Review {
    pub generation: u64,
    pub result_generation: u64,
    pub review_sha256: String,
    pub observed_ms: u64,
    pub jobs: Vec<JobObservation>,
    pub operation: String,
}
struct Prepared {
    review: Review,
    next: Scheduler,
    bytes: Vec<u8>,
    operation: Operation,
}
pub struct EditorSession<S> {
    store: S,
    scope: Scope,
    state: Scheduler,
    generation: u64,
    bytes: Vec<u8>,
    poisoned: bool,
}
fn reject(e: Error) -> DurableError {
    DurableError::Scheduler(e)
}
fn quiescent(s: &Scheduler) -> Result<(), DurableError> {
    // This consumer deliberately cannot modify controlled/coordinated jobs.
    // Product's live editor will require authenticated service ownership.
    if s.shared.is_some()
        || s.jobs
            .values()
            .any(|e| e.control.is_some() || e.records.values().any(|r| r.state.occupies_slot()))
    {
        return Err(reject(Error::State));
    }
    Ok(())
}
fn observe(s: &Scheduler, id: &str) -> Result<JobObservation, DurableError> {
    let e = s.jobs.get(id).ok_or(reject(Error::Missing))?;
    Ok(JobObservation {
        id: id.into(),
        revision: e.job.revision,
        target: e.job.target.clone(),
        recurring: e.job.recurring,
        paused: e.paused,
        pending: e
            .records
            .values()
            .filter(|r| r.state == State::Pending)
            .map(|r| r.occurrence)
            .collect(),
        terminal: e
            .records
            .values()
            .filter(|r| r.state != State::Pending)
            .map(|r| (r.occurrence.due_ms, r.state))
            .collect(),
        coverage_until_ms: e.plan.as_ref().map(|p| p.through_ms()),
    })
}
impl<S: CheckpointStore> EditorSession<S> {
    /// Caller confirms exclusive offline ownership separately. No recovery
    /// or mutation occurs during open; CAS detects concurrent checkpoint changes.
    pub async fn open(mut store: S, scope: Scope) -> Result<Self, DurableError> {
        let bytes = store
            .load()
            .await
            .map_err(DurableError::Store)?
            .ok_or(DurableError::Missing)?;
        let (state, generation) = decode(&scope, &bytes)?;
        quiescent(&state)?;
        Ok(Self {
            store,
            scope,
            state,
            generation,
            bytes,
            poisoned: false,
        })
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    /// A finite, irrevocably terminal one-shot only. Never infer eligibility
    /// from pause, age, or exhausted recurring horizon.
    pub fn terminal_message(&self, job: &str, revision: Revision) -> Result<Job, DurableError> {
        if self.poisoned {
            return Err(DurableError::Poisoned);
        }
        let e = self.state.jobs.get(job).ok_or(reject(Error::Missing))?;
        if e.job.revision != revision {
            return Err(reject(Error::Stale));
        }
        if e.job.recurring
            || e.plan.is_some()
            || e.records.len() != 1
            || !e.records.values().all(|r| {
                r.lease.is_none()
                    && matches!(r.state, State::Succeeded | State::Failed | State::Cancelled)
            })
        {
            return Err(reject(Error::State));
        }
        Ok(e.job.clone())
    }
    /// Requires the host's exclusive scheduler lock throughout the session.
    pub fn delete_terminal_message(
        &self,
        job: &str,
        revision: Revision,
        messages: &super::messages::MessageStore,
        expected: Option<&str>,
        status_only: bool,
    ) -> super::messages::Result<serde_json::Value> {
        let job = self.terminal_message(job, revision)?;
        messages.delete_terminal(&self.scope, &job, self.generation, expected, status_only)
    }
    fn message_job(edit: &Edit) -> Result<&Job, super::messages::MessageError> {
        match edit {
            Edit::Register { job, .. } | Edit::Replace { job, .. } => Ok(job),
            _ => Err(super::messages::MessageError::Invalid),
        }
    }
    pub fn preview_message(
        &self,
        edit: &Edit,
        text: &str,
    ) -> super::messages::Result<(Review, super::messages::MessageReceipt)> {
        let job = Self::message_job(edit)?;
        let r = self.preview(edit)?;
        Ok((r, super::messages::preview_message(&self.scope, job, text)?))
    }
    /// Material first, then checkpoint CAS. Failed/stale commits may leave
    /// an inert immutable record, never a dangling committed reference.
    pub async fn apply_message(
        &mut self,
        edit: &Edit,
        text: &str,
        messages: &super::messages::MessageStore,
        expected_generation: u64,
        expected_sha: &str,
        confirmed: bool,
    ) -> super::messages::Result<(Review, super::messages::MessageReceipt)> {
        use super::messages::MessageError;
        if !confirmed {
            return Err(MessageError::Denied);
        }
        let (r, _) = self.preview_message(edit, text)?;
        if r.generation != expected_generation || r.review_sha256 != expected_sha {
            return Err(MessageError::Conflict);
        }
        let receipt = messages.publish(&self.scope, Self::message_job(edit)?, text, true)?;
        let r = self
            .apply(edit, expected_generation, expected_sha, true)
            .await?;
        Ok((r, receipt))
    }
    fn prepare(&self, edit: &Edit) -> Result<Prepared, DurableError> {
        if self.poisoned {
            return Err(DurableError::Poisoned);
        }
        quiescent(&self.state)?;
        let mut next = self.state.clone();
        let s = &self.scope;
        let mut affected = Vec::new();
        let operation = match edit {
            Edit::Register { job, calendar } => {
                let id = job.id.clone();
                let op = if let Some(draft) = calendar {
                    next.register_calendar(s, job.clone(), draft.clone(), job.missed)
                        .map_err(reject)?;
                    Operation::RegisterCalendar
                } else {
                    // Recurrence needs a persisted calendar definition in
                    // this consumer, not a finite list with no horizon.
                    if job.recurring {
                        return Err(reject(Error::Invalid));
                    }
                    next.register(s, job.clone()).map_err(reject)?;
                    Operation::Register
                };
                let e = next.jobs.get(&id).ok_or(reject(Error::Missing))?;
                if e.job.occurrences.iter().any(|o| o.due_ms <= self.state.now) {
                    return Err(reject(Error::Invalid));
                }
                affected.push(id);
                op
            }
            Edit::Replace {
                old,
                expected_revision,
                job,
                calendar,
            } => {
                let op = if let Some(draft) = calendar {
                    next.replace_calendar(
                        s,
                        old,
                        *expected_revision,
                        job.clone(),
                        draft.clone(),
                        job.missed,
                    )
                    .map_err(reject)?;
                    Operation::ReplaceCalendar
                } else {
                    if job.recurring {
                        return Err(reject(Error::Invalid));
                    }
                    next.replace_pending(s, old, *expected_revision, job.clone())
                        .map_err(reject)?;
                    Operation::ReplacePending
                };
                affected.push(old.clone());
                affected.push(job.id.clone());
                op
            }
            Edit::Control {
                job,
                revision,
                action,
            } => {
                next.ui_review(s, job, *revision, action.clone())
                    .map_err(reject)?;
                let op = match action {
                    UiAction::Pause => {
                        next.pause(s, job, true).map_err(reject)?;
                        Operation::Pause
                    }
                    UiAction::Resume => {
                        next.pause(s, job, false).map_err(reject)?;
                        Operation::Pause
                    }
                    UiAction::RequestCancel { due_ms } => {
                        next.cancel(s, job, *due_ms).map_err(reject)?;
                        Operation::Cancel
                    }
                };
                affected.push(job.clone());
                op
            }
            Edit::Advance { now_ms } => {
                // Lab clock is explicit. Never infer physical effects or
                // permit rollback. A rejected review writes nothing.
                next.advance(*now_ms).map_err(reject)?;
                affected.extend(next.jobs.keys().cloned());
                Operation::Advance
            }
            Edit::Extend {
                job,
                revision,
                expected_through_ms,
                through_ms,
            } => {
                next.extend_horizon(s, job, *revision, *expected_through_ms, *through_ms)
                    .map_err(reject)?;
                affected.push(job.clone());
                Operation::ExtendHorizon
            }
        };
        quiescent(&next)?;
        let generation = self
            .generation
            .checked_add(1)
            .ok_or(DurableError::GenerationExhausted)?;
        let bytes = encode(&next, generation)?;
        let mut hash = Sha256::new();
        hash.update(b"rustollama-offline-scheduler-edit-v1");
        hash.update(Sha256::digest(&self.bytes));
        hash.update(Sha256::digest(&bytes));
        hash.update(Sha256::digest(
            serde_json::to_vec(edit).map_err(|_| DurableError::InvalidCheckpoint)?,
        ));
        let jobs = affected
            .iter()
            .map(|id| observe(&next, id))
            .collect::<Result<Vec<_>, _>>()?;
        let review = Review {
            generation: self.generation,
            result_generation: generation,
            review_sha256: format!("{:x}", hash.finalize()),
            observed_ms: next.now,
            jobs,
            operation: format!("{operation:?}"),
        };
        Ok(Prepared {
            review,
            next,
            bytes,
            operation,
        })
    }
    pub fn preview(&self, edit: &Edit) -> Result<Review, DurableError> {
        Ok(self.prepare(edit)?.review)
    }
    pub async fn apply(
        &mut self,
        edit: &Edit,
        expected_generation: u64,
        expected_sha: &str,
        confirmed: bool,
    ) -> Result<Review, DurableError> {
        if !confirmed {
            return Err(reject(Error::Denied));
        }
        let p = self.prepare(edit)?;
        if p.review.generation != expected_generation || p.review.review_sha256 != expected_sha {
            return Err(reject(Error::Stale));
        }
        // Poison before await, including cancellation without acknowledgement.
        self.poisoned = true;
        self.store
            .commit(
                Some(&self.bytes),
                &p.bytes,
                CommitMetadata {
                    operation: p.operation,
                    rejection: None,
                },
            )
            .await
            .map_err(DurableError::Store)?;
        self.generation = p.review.result_generation;
        self.state = p.next;
        self.bytes = p.bytes;
        self.poisoned = false;
        Ok(p.review)
    }
}
