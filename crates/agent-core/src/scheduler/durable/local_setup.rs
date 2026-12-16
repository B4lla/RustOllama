//! Offline setup of a single exact local controlled occurrence. No grant
//! credential issuance, no Restore, no automatic dispatch.
use super::{
    CheckpointStore, CommitMetadata, DurableError, Operation, decode,
    dispatch::{JobBinding, job_binding},
    encode,
};
use crate::scheduler::{
    Error, State,
    control::{Budget, GrantRef},
};
use ai_tool_broker::Scope;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalSetup {
    pub job: String,
    pub revision: [u8; 32],
    pub due_ms: u64,
    pub grant: String,
    pub valid_from_ms: u64,
    pub valid_until_ms: u64,
}
#[derive(Debug, Clone, Serialize)]
pub struct SetupReview {
    pub generation: u64,
    pub next_generation: u64,
    pub review_sha256: String,
    pub binding: JobBinding,
    pub grant: GrantRef,
    pub budget: Budget,
}
fn bad() -> DurableError {
    DurableError::Scheduler(Error::Denied)
}
fn safe(q: &crate::scheduler::Scheduler) -> bool {
    q.shared.is_none()
        && !q.clock_blocked
        && !q
            .jobs
            .values()
            .any(|e| e.records.values().any(|r| r.state.occupies_slot()))
}
pub async fn setup<S: CheckpointStore>(
    mut store: S,
    scope: &Scope,
    s: &LocalSetup,
    expected: Option<(u64, &str)>,
) -> Result<SetupReview, DurableError> {
    let raw = store
        .load()
        .await
        .map_err(DurableError::Store)?
        .ok_or(DurableError::Missing)?;
    let (mut q, generation) = decode(scope, &raw)?;
    if !safe(&q) {
        return Err(bad());
    }
    let entry = q.jobs.get(&s.job).ok_or_else(bad)?;
    let job = entry.job.clone();
    if job.recurring
        || job.revision != s.revision
        || entry.records.len() != 1
        || entry.paused
        || s.due_ms <= q.now
        || entry
            .records
            .get(&s.due_ms)
            .is_none_or(|r| r.state != State::Pending || r.attempt != 0)
        || s.valid_from_ms > s.due_ms
        || s.valid_until_ms <= s.due_ms
    {
        return Err(bad());
    }
    let binding = job_binding(scope, &job).map_err(|_| bad())?;
    let budget = Budget {
        total_tokens: job.max_tokens,
        total_runtime_ms: job.max_runtime_ms,
    };
    let grant = GrantRef {
        id: s.grant.clone(),
        due_ms: s.due_ms,
        revision: job.revision,
        policy: job.policy,
        target: job.target,
        valid_from_ms: s.valid_from_ms,
        valid_until_ms: s.valid_until_ms,
    };
    q.enable_control(scope, &s.job, s.revision, budget)
        .map_err(DurableError::Scheduler)?;
    q.add_grant_ref(scope, &s.job, grant.clone())
        .map_err(DurableError::Scheduler)?;
    let next_generation = generation
        .checked_add(1)
        .ok_or(DurableError::GenerationExhausted)?;
    let next = encode(&q, next_generation)?;
    let material = serde_json::to_vec(s).map_err(|_| DurableError::InvalidCheckpoint)?;
    let mut h = Sha256::new();
    h.update(b"rustollama-local-controlled-setup-v1");
    h.update(Sha256::digest(&raw));
    h.update(Sha256::digest(&next));
    h.update(Sha256::digest(material));
    let review = SetupReview {
        generation,
        next_generation,
        review_sha256: format!("{:x}", h.finalize()),
        binding,
        grant,
        budget,
    };
    if let Some((g, sha)) = expected {
        if g != generation || sha != review.review_sha256 {
            return Err(DurableError::Scheduler(Error::Stale));
        }
        store
            .commit(
                Some(&raw),
                &next,
                CommitMetadata {
                    operation: Operation::EnableControl,
                    rejection: None,
                },
            )
            .await
            .map_err(DurableError::Store)?;
    }
    Ok(review)
}
pub async fn inspect<S: CheckpointStore>(
    mut store: S,
    scope: &Scope,
    id: &str,
    due: u64,
    grant: &str,
    expires: u64,
) -> Result<JobBinding, DurableError> {
    let raw = store
        .load()
        .await
        .map_err(DurableError::Store)?
        .ok_or(DurableError::Missing)?;
    let (q, _) = decode(scope, &raw)?;
    if !safe(&q) {
        return Err(bad());
    }
    let entry = q.jobs.get(id).ok_or_else(bad)?;
    if entry.paused
        || entry
            .records
            .get(&due)
            .is_none_or(|r| r.state != State::Pending || r.attempt != 0)
        || (!entry.job.recurring && entry.records.len() != 1)
    {
        return Err(bad());
    }
    let info = q.control_info(scope, id).map_err(DurableError::Scheduler)?;
    let control = entry.control.as_ref().ok_or_else(bad)?;
    if info.active.is_some()
        || !control.remaining(&entry.job)
        || !info.grants.iter().any(|(g, revoked)| {
            !*revoked
                && g.id == grant
                && g.due_ms == due
                && g.valid_from_ms <= due
                && g.valid_until_ms >= expires
        })
    {
        return Err(bad());
    }
    // A series may have many references, but launch exactly the selected
    // occurrence. An old revoked reference cannot match a new grant ID.
    if !entry.job.recurring
        && (info.epoch != 0
            || info.budget.total_tokens != entry.job.max_tokens
            || info.budget.total_runtime_ms != entry.job.max_runtime_ms)
    {
        return Err(bad());
    }
    job_binding(scope, &entry.job).map_err(|_| bad())
}

const MAX_SERIES_ATTEMPTS: u64 = 128;
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OccurrenceGrant {
    pub due_ms: u64,
    pub grant: String,
    pub valid_from_ms: u64,
    pub valid_until_ms: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeriesSetup {
    pub job: String,
    pub revision: [u8; 32],
    pub max_total_attempts: u64,
    pub grants: Vec<OccurrenceGrant>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum ManageAction {
    Pause,
    Resume,
    Cancel {
        due_ms: u64,
    },
    Revoke {
        grant: String,
    },
    AddGrants {
        grants: Vec<OccurrenceGrant>,
    },
    Extend {
        expected_through_ms: u64,
        through_ms: u64,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manage {
    pub job: String,
    pub revision: [u8; 32],
    pub change: ManageAction,
}
#[derive(Debug, Clone, Serialize)]
pub struct ControlReview {
    pub generation: u64,
    pub next_generation: u64,
    pub review_sha256: String,
    pub binding: JobBinding,
    pub budget: Budget,
    pub charged_tokens: u64,
    pub charged_runtime_ms: u64,
    pub epoch: u64,
    pub grants: Vec<(GrantRef, bool)>,
    pub paused: bool,
    pub occurrences: Vec<(u64, State, u32)>,
}
fn refs(
    q: &crate::scheduler::Scheduler,
    scope: &Scope,
    job: &crate::scheduler::Job,
    items: &[OccurrenceGrant],
) -> Result<Vec<GrantRef>, DurableError> {
    if items.is_empty() || items.len() > MAX_SERIES_ATTEMPTS as usize {
        return Err(bad());
    }
    let e = q.jobs.get(&job.id).ok_or_else(bad)?;
    let mut ids = std::collections::BTreeSet::new();
    let mut dates = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for x in items {
        if !ids.insert(&x.grant)
            || !dates.insert(x.due_ms)
            || x.due_ms <= q.now
            || x.valid_from_ms > x.due_ms
            || x.valid_until_ms <= x.due_ms
            || x.valid_until_ms > job.expires_ms
            || e.records
                .get(&x.due_ms)
                .is_none_or(|r| r.state != State::Pending || r.attempt != 0)
        {
            return Err(bad());
        }
        if let Some(c) = &e.control {
            let info = q
                .control_info(scope, &job.id)
                .map_err(DurableError::Scheduler)?;
            if info
                .grants
                .iter()
                .any(|(g, revoked)| g.id == x.grant || (!*revoked && g.due_ms == x.due_ms))
            {
                return Err(bad());
            }
            if !c.remaining(job) {
                return Err(bad());
            }
        }
        out.push(GrantRef {
            id: x.grant.clone(),
            due_ms: x.due_ms,
            revision: job.revision,
            policy: job.policy,
            target: job.target.clone(),
            valid_from_ms: x.valid_from_ms,
            valid_until_ms: x.valid_until_ms,
        });
    }
    Ok(out)
}
fn future_grants_fit(
    q: &crate::scheduler::Scheduler,
    scope: &Scope,
    id: &str,
) -> Result<(), DurableError> {
    let e = q.jobs.get(id).ok_or_else(bad)?;
    let i = q.control_info(scope, id).map_err(DurableError::Scheduler)?;
    let count = i
        .grants
        .iter()
        .filter(|(g, revoked)| {
            !*revoked
                && g.valid_until_ms > q.now
                && e.records
                    .get(&g.due_ms)
                    .is_some_and(|r| r.state == State::Pending && r.attempt == 0)
        })
        .count() as u64;
    let tokens = count
        .checked_mul(e.job.max_tokens)
        .and_then(|n| n.checked_add(i.charged_tokens))
        .ok_or_else(bad)?;
    let runtime = count
        .checked_mul(e.job.max_runtime_ms)
        .and_then(|n| n.checked_add(i.charged_runtime_ms))
        .ok_or_else(bad)?;
    if tokens > i.budget.total_tokens || runtime > i.budget.total_runtime_ms {
        return Err(bad());
    }
    Ok(())
}
async fn publish_review<S: CheckpointStore, T: Serialize>(
    mut store: S,
    scope: &Scope,
    raw: &[u8],
    generation: u64,
    q: &crate::scheduler::Scheduler,
    id: &str,
    request: &T,
    operation: Operation,
    expected: Option<(u64, &str)>,
) -> Result<ControlReview, DurableError> {
    let entry = q.jobs.get(id).ok_or_else(bad)?;
    let binding = job_binding(scope, &entry.job).map_err(|_| bad())?;
    let info = q.control_info(scope, id).map_err(DurableError::Scheduler)?;
    let next_generation = generation
        .checked_add(1)
        .ok_or(DurableError::GenerationExhausted)?;
    let next = encode(q, next_generation)?;
    let material = serde_json::to_vec(request).map_err(|_| DurableError::InvalidCheckpoint)?;
    let mut h = Sha256::new();
    h.update(b"rustollama-local-controlled-management-v1");
    h.update(operation.detail().as_bytes());
    h.update(Sha256::digest(raw));
    h.update(Sha256::digest(&next));
    h.update(Sha256::digest(material));
    let review = ControlReview {
        generation,
        next_generation,
        review_sha256: format!("{:x}", h.finalize()),
        binding,
        budget: info.budget,
        charged_tokens: info.charged_tokens,
        charged_runtime_ms: info.charged_runtime_ms,
        epoch: info.epoch,
        grants: info.grants,
        paused: entry.paused,
        occurrences: entry
            .records
            .values()
            .map(|r| (r.occurrence.due_ms, r.state, r.attempt))
            .collect(),
    };
    if let Some((g, sha)) = expected {
        if g != generation || sha != review.review_sha256 {
            return Err(DurableError::Scheduler(Error::Stale));
        }
        store
            .commit(
                Some(raw),
                &next,
                CommitMetadata {
                    operation,
                    rejection: None,
                },
            )
            .await
            .map_err(DurableError::Store)?;
    }
    Ok(review)
}
/// Explicit finite recurring allocation. No replenishment or automatic
/// reference for unlisted or subsequently extended calendar occurrences.
pub async fn setup_series<S: CheckpointStore>(
    mut store: S,
    scope: &Scope,
    s: &SeriesSetup,
    expected: Option<(u64, &str)>,
) -> Result<ControlReview, DurableError> {
    let raw = store
        .load()
        .await
        .map_err(DurableError::Store)?
        .ok_or(DurableError::Missing)?;
    let (mut q, generation) = decode(scope, &raw)?;
    if !safe(&q)
        || !(1..=MAX_SERIES_ATTEMPTS).contains(&s.max_total_attempts)
        || s.grants.len() as u64 > s.max_total_attempts
    {
        return Err(bad());
    }
    let entry = q.jobs.get(&s.job).ok_or_else(bad)?;
    let job = entry.job.clone();
    if !job.recurring
        || job.revision != s.revision
        || entry.paused
        || entry.control.is_some()
        || entry.records.values().any(|r| r.attempt != 0)
    {
        return Err(bad());
    }
    job_binding(scope, &job).map_err(|_| bad())?;
    let grants = refs(&q, scope, &job, &s.grants)?;
    let budget = Budget {
        total_tokens: job
            .max_tokens
            .checked_mul(s.max_total_attempts)
            .ok_or_else(bad)?,
        total_runtime_ms: job
            .max_runtime_ms
            .checked_mul(s.max_total_attempts)
            .ok_or_else(bad)?,
    };
    q.enable_control(scope, &s.job, s.revision, budget)
        .map_err(DurableError::Scheduler)?;
    for g in grants {
        q.add_grant_ref(scope, &s.job, g)
            .map_err(DurableError::Scheduler)?;
    }
    future_grants_fit(&q, scope, &s.job)?;
    publish_review(
        store,
        scope,
        &raw,
        generation,
        &q,
        &s.job,
        s,
        Operation::EnableControl,
        expected,
    )
    .await
}
/// Offline management of an existing local controlled job. No Restore,
/// no resetting charges, no active/uncertain fence release, no grant issuance.
pub async fn manage<S: CheckpointStore>(
    mut store: S,
    scope: &Scope,
    s: &Manage,
    expected: Option<(u64, &str)>,
) -> Result<ControlReview, DurableError> {
    let raw = store
        .load()
        .await
        .map_err(DurableError::Store)?
        .ok_or(DurableError::Missing)?;
    let (mut q, generation) = decode(scope, &raw)?;
    if !safe(&q) {
        return Err(bad());
    }
    let entry = q.jobs.get(&s.job).ok_or_else(bad)?;
    let job = entry.job.clone();
    if entry.control.is_none() || job.revision != s.revision {
        return Err(bad());
    }
    job_binding(scope, &job).map_err(|_| bad())?;
    let operation = match &s.change {
        ManageAction::Pause => {
            q.pause(scope, &s.job, true)
                .map_err(DurableError::Scheduler)?;
            Operation::Pause
        }
        ManageAction::Resume => {
            q.pause(scope, &s.job, false)
                .map_err(DurableError::Scheduler)?;
            Operation::Pause
        }
        ManageAction::Cancel { due_ms } => {
            if entry
                .records
                .get(due_ms)
                .is_none_or(|r| r.state != State::Pending)
            {
                return Err(bad());
            }
            q.cancel(scope, &s.job, *due_ms)
                .map_err(DurableError::Scheduler)?;
            Operation::Cancel
        }
        ManageAction::Revoke { grant } => {
            q.revoke_grant_ref(scope, &s.job, grant)
                .map_err(DurableError::Scheduler)?;
            Operation::RevokeGrantRef
        }
        ManageAction::AddGrants { grants } => {
            let rows = refs(&q, scope, &job, grants)?;
            for g in rows {
                q.add_grant_ref(scope, &s.job, g)
                    .map_err(DurableError::Scheduler)?;
            }
            future_grants_fit(&q, scope, &s.job)?;
            Operation::AddGrantRef
        }
        ManageAction::Extend {
            expected_through_ms,
            through_ms,
        } => {
            // Existing journal intents authenticate the entire job. Until
            // historical bindings are persisted, extending after an attempt
            // would make its completed result and audit inaccessible.
            if entry.records.values().any(|r| r.attempt != 0) {
                return Err(bad());
            }
            #[cfg(feature = "scheduler-lab-calendar")]
            {
                q.extend_horizon(scope, &s.job, s.revision, *expected_through_ms, *through_ms)
                    .map_err(DurableError::Scheduler)?;
                Operation::ExtendHorizon
            }
            #[cfg(not(feature = "scheduler-lab-calendar"))]
            {
                let _ = (expected_through_ms, through_ms);
                return Err(bad());
            }
        }
    };
    if !safe(&q) {
        return Err(bad());
    }
    publish_review(
        store, scope, &raw, generation, &q, &s.job, s, operation, expected,
    )
    .await
}
