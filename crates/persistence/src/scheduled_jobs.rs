//! Offline scheduler authoring over v16. A host-supplied UID is not an app
//! credential. No arming, dispatch, grant resolution, or physical CAS access.
use crate::{Instance, PreferenceScope, Result, StoreError};
use ai_domain::JobId;
use sqlx::{Sqlite, Transaction};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissedPolicy {
    Skip,
    RunOnce,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScheduleRule {
    Once,
    Recurring(String),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleArtifact {
    pub id: String,
    pub hash: [u8; 32],
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScheduleTarget {
    Local(String),
    Provider { model: String, account: String },
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleDraft {
    pub rule: ScheduleRule,
    pub timezone: String,
    pub missed: MissedPolicy,
    pub policy_hash: [u8; 32],
    pub prompt: ScheduleArtifact,
    pub snapshot: Option<ScheduleArtifact>,
    pub target: ScheduleTarget,
    pub time_budget_ms: u64,
    pub token_budget: u64,
    pub max_attempts: u32,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedOccurrence {
    pub due_ms: u64,
    pub latest_start_ms: u64,
    pub expires_ms: u64,
    pub idempotency_key: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduledJobSummary {
    pub id: JobId,
    pub paused: bool,
    pub deleted_ms: Option<u64>,
    pub revision: u64,
    pub created_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduledJobPage {
    pub records: Vec<ScheduledJobSummary>,
    pub next: Option<JobId>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScheduledState {
    Pending,
    Reserved,
    Running,
    CancelRequested,
    Unknown,
    Succeeded,
    Failed,
    Cancelled,
    Skipped,
    Expired,
}
impl ScheduledState {
    fn parse(raw: &str) -> Result<Self> {
        match raw {
            "pending" => Ok(Self::Pending),
            "reserved" => Ok(Self::Reserved),
            "running" => Ok(Self::Running),
            "cancel_requested" => Ok(Self::CancelRequested),
            "unknown" => Ok(Self::Unknown),
            "succeeded" => Ok(Self::Succeeded),
            "failed" => Ok(Self::Failed),
            "cancelled" => Ok(Self::Cancelled),
            "skipped" => Ok(Self::Skipped),
            "expired" => Ok(Self::Expired),
            _ => Err(StoreError::Integrity),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduledOccurrenceSummary {
    pub due_ms: u64,
    pub revision: u64,
    pub latest_start_ms: u64,
    pub expires_ms: u64,
    pub state: ScheduledState,
    pub attempts: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduledOccurrencePage {
    pub records: Vec<ScheduledOccurrenceSummary>,
    pub next: Option<u64>,
}

pub(super) fn int(n: u64) -> Result<i64> {
    i64::try_from(n).map_err(|_| StoreError::IntegerRange)
}
pub(super) fn uint(n: i64) -> Result<u64> {
    u64::try_from(n).map_err(|_| StoreError::Integrity)
}
fn id(s: &str) -> bool {
    JobId::parse(s).is_ok()
}
fn bounded(s: &str, max: usize) -> bool {
    !s.trim().is_empty() && s.len() <= max && !s.chars().any(char::is_control)
}
fn artifact(a: &ScheduleArtifact) -> bool {
    id(&a.id) && a.hash != [0; 32]
}
fn validate(d: &ScheduleDraft, occurrences: &[PlannedOccurrence], now: u64) -> Result<()> {
    let target_ok = match &d.target {
        ScheduleTarget::Local(model) => bounded(model, 256),
        ScheduleTarget::Provider { model, account } => bounded(model, 256) && id(account),
    };
    let rule_ok = match &d.rule {
        ScheduleRule::Once => occurrences.len() == 1,
        ScheduleRule::Recurring(rrule) => bounded(rrule, 4096),
    };
    if !target_ok
        || !rule_ok
        || !bounded(&d.timezone, 128)
        || d.policy_hash == [0; 32]
        || !artifact(&d.prompt)
        || d.snapshot.as_ref().is_some_and(|a| !artifact(a))
        || d.time_budget_ms == 0
        || d.token_budget == 0
        || !(1..=3).contains(&d.max_attempts)
        || !(1..=128).contains(&occurrences.len())
        || occurrences.windows(2).any(|w| w[0].due_ms >= w[1].due_ms)
    {
        return Err(StoreError::ScheduleTransition);
    }
    let mut keys = BTreeSet::new();
    for o in occurrences {
        if o.due_ms < now
            || o.latest_start_ms < o.due_ms
            || o.expires_ms <= o.latest_start_ms
            || !id(&o.idempotency_key)
            || !keys.insert(&o.idempotency_key)
        {
            return Err(StoreError::ScheduleTransition);
        }
        int(o.expires_ms)?;
    }
    int(now)?;
    int(d.time_budget_ms)?;
    int(d.token_budget)?;
    Ok(())
}
pub(super) async fn owner(
    tx: &mut Transaction<'_, Sqlite>,
    uid: u32,
    scope: &PreferenceScope,
) -> Result<String> {
    let (kind, scope_id) = scope.parts();
    sqlx::query_scalar("SELECT l.owner_id FROM local_owner l JOIN owner_preference_scope s USING(owner_id) WHERE l.singleton=1 AND l.linux_uid=? AND s.kind=? AND s.id=? AND s.live=1")
        .bind(i64::from(uid)).bind(kind).bind(scope_id).fetch_optional(&mut **tx).await?
        .ok_or(StoreError::InvalidScope)
}
pub(super) async fn job_state(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    scope: &PreferenceScope,
    job: &JobId,
) -> Result<(bool, Option<i64>, i64)> {
    let (kind, scope_id) = scope.parts();
    let row: Option<(i64, Option<i64>, i64)> = sqlx::query_as("SELECT j.paused,j.deleted_ms,coalesce((SELECT max(r.revision_no) FROM scheduled_job_revision r WHERE r.owner_id=j.owner_id AND r.job_id=j.job_id),0) FROM scheduled_job j WHERE j.owner_id=? AND j.job_id=? AND j.scope_kind=? AND j.scope_id=?")
        .bind(owner).bind(job.as_str()).bind(kind).bind(scope_id).fetch_optional(&mut **tx).await?;
    match row {
        Some((paused, deleted, revision)) if matches!(paused, 0 | 1) && revision > 0 => {
            Ok((paused == 1, deleted, revision))
        }
        Some(_) => Err(StoreError::Integrity),
        None => Err(StoreError::ScheduleTransition),
    }
}
async fn check_revision(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    scope: &PreferenceScope,
    job: &JobId,
    expected: u64,
    must_pause: bool,
) -> Result<i64> {
    let (paused, deleted, revision) = job_state(tx, owner, scope, job).await?;
    if deleted.is_some() || revision != int(expected)? || (must_pause && !paused) {
        return Err(StoreError::ScheduleTransition);
    }
    Ok(revision)
}
async fn require_terminal(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    job: &JobId,
) -> Result<()> {
    let open: i64 = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM scheduled_occurrence_status WHERE owner_id=? AND job_id=? AND state IN ('pending','reserved','running','cancel_requested','unknown'))")
        .bind(owner).bind(job.as_str()).fetch_one(&mut **tx).await?;
    if open != 0 {
        Err(StoreError::ScheduleTransition)
    } else {
        Ok(())
    }
}
async fn write_revision(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    scope: &PreferenceScope,
    job: &JobId,
    revision: i64,
    d: &ScheduleDraft,
    occurrences: &[PlannedOccurrence],
    now: u64,
) -> Result<()> {
    let (kind, scope_id) = scope.parts();
    let (rule, rrule) = match &d.rule {
        ScheduleRule::Once => ("once", None),
        ScheduleRule::Recurring(r) => ("recurring", Some(r.as_str())),
    };
    let (target, model, account) = match &d.target {
        ScheduleTarget::Local(m) => ("local", m.as_str(), None),
        ScheduleTarget::Provider { model, account } => {
            ("provider", model.as_str(), Some(account.as_str()))
        }
    };
    let missed = match d.missed {
        MissedPolicy::Skip => "skip",
        MissedPolicy::RunOnce => "run_once",
    };
    sqlx::query("INSERT INTO scheduled_job_revision(owner_id,job_id,revision_no,scope_kind,scope_id,created_ms,schedule_kind,tzid,rrule,missed,policy_hash,prompt_ref,prompt_hash,snapshot_ref,snapshot_hash,target_kind,model_ref,account_ref,time_budget_ms,token_budget,max_attempts) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)")
        .bind(owner).bind(job.as_str()).bind(revision).bind(kind).bind(scope_id).bind(int(now)?)
        .bind(rule).bind(&d.timezone).bind(rrule).bind(missed).bind(d.policy_hash.as_slice())
        .bind(&d.prompt.id).bind(d.prompt.hash.as_slice())
        .bind(d.snapshot.as_ref().map(|a| a.id.as_str())).bind(d.snapshot.as_ref().map(|a| a.hash.as_slice()))
        .bind(target).bind(model).bind(account).bind(int(d.time_budget_ms)?).bind(int(d.token_budget)?)
        .bind(i64::from(d.max_attempts)).execute(&mut **tx).await?;
    for o in occurrences {
        sqlx::query("INSERT INTO scheduled_occurrence(owner_id,job_id,due_ms,revision_no,idempotency_key,created_ms,latest_start_ms,expires_ms) VALUES(?,?,?,?,?,?,?,?)")
            .bind(owner).bind(job.as_str()).bind(int(o.due_ms)?).bind(revision).bind(&o.idempotency_key)
            .bind(int(now)?).bind(int(o.latest_start_ms)?).bind(int(o.expires_ms)?).execute(&mut **tx).await?;
    }
    Ok(())
}
impl Instance {
    /// Atomic paused draft, first revision and finite host-supplied UTC list.
    /// RRULE/TZID are stored as unverified metadata. No scheduler is armed.
    pub async fn create_schedule_draft(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        job: &JobId,
        draft: &ScheduleDraft,
        occurrences: &[PlannedOccurrence],
        now: u64,
    ) -> Result<()> {
        validate(draft, occurrences, now)?;
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let (kind, scope_id) = scope.parts();
        sqlx::query("INSERT INTO scheduled_job(owner_id,job_id,scope_kind,scope_id,created_ms) VALUES(?,?,?,?,?)")
            .bind(&owner).bind(job.as_str()).bind(kind).bind(scope_id).bind(int(now)?).execute(&mut *tx).await?;
        write_revision(&mut tx, &owner, scope, job, 1, draft, occurrences, now).await?;
        tx.commit().await?;
        Ok(())
    }
    /// Requires every prior occurrence terminal and the exact paused revision.
    /// Duplicate due dates or idempotency keys roll back the entire revision.
    pub async fn revise_schedule_draft(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        job: &JobId,
        expected: u64,
        draft: &ScheduleDraft,
        occurrences: &[PlannedOccurrence],
        now: u64,
    ) -> Result<u64> {
        validate(draft, occurrences, now)?;
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let revision = check_revision(&mut tx, &owner, scope, job, expected, true).await?;
        require_terminal(&mut tx, &owner, job).await?;
        let next = revision.checked_add(1).ok_or(StoreError::IntegerRange)?;
        write_revision(&mut tx, &owner, scope, job, next, draft, occurrences, now).await?;
        tx.commit().await?;
        uint(next)
    }
    /// Pause admission only; never stops or settles an already active attempt.
    pub async fn pause_schedule(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        job: &JobId,
        expected: u64,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        check_revision(&mut tx, &owner, scope, job, expected, false).await?;
        sqlx::query("UPDATE scheduled_job SET paused=1 WHERE owner_id=? AND job_id=? AND paused=0")
            .bind(&owner)
            .bind(job.as_str())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
    /// Cancels pending occurrences only, never an attempt that may have run.
    pub async fn cancel_schedule_occurrence(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        job: &JobId,
        expected: u64,
        due_ms: u64,
        now: u64,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let rev = check_revision(&mut tx, &owner, scope, job, expected, true).await?;
        let n = sqlx::query("UPDATE scheduled_occurrence SET close_reason='cancelled',closed_ms=? WHERE owner_id=? AND job_id=? AND revision_no=? AND due_ms=? AND closed_ms IS NULL AND EXISTS(SELECT 1 FROM scheduled_occurrence_status s WHERE s.owner_id=scheduled_occurrence.owner_id AND s.job_id=scheduled_occurrence.job_id AND s.due_ms=scheduled_occurrence.due_ms AND s.state='pending')")
            .bind(int(now)?).bind(&owner).bind(job.as_str()).bind(rev).bind(int(due_ms)?).execute(&mut *tx).await?.rows_affected();
        if n != 1 {
            return Err(StoreError::ScheduleTransition);
        }
        tx.commit().await?;
        Ok(())
    }
    /// Tombstone only when all occurrences are terminal. IDs never reused.
    pub async fn retire_schedule(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        job: &JobId,
        expected: u64,
        now: u64,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        check_revision(&mut tx, &owner, scope, job, expected, true).await?;
        require_terminal(&mut tx, &owner, job).await?;
        let n = sqlx::query("UPDATE scheduled_job SET deleted_ms=? WHERE owner_id=? AND job_id=?")
            .bind(int(now)?)
            .bind(&owner)
            .bind(job.as_str())
            .execute(&mut *tx)
            .await?
            .rows_affected();
        if n != 1 {
            return Err(StoreError::ScheduleTransition);
        }
        tx.commit().await?;
        Ok(())
    }
    /// Keyset pages of exact live scope, including tombstones; no payloads.
    pub async fn list_scheduled_jobs(
        &self,
        uid: u32,
        scope: &PreferenceScope,
        after: Option<&JobId>,
        limit: u32,
    ) -> Result<ScheduledJobPage> {
        if !(1..=64).contains(&limit) {
            return Err(StoreError::ScheduleTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let (kind, scope_id) = scope.parts();
        let rows: Vec<(String,i64,Option<i64>,i64,i64)> = sqlx::query_as("SELECT j.job_id,j.paused,j.deleted_ms,j.created_ms,coalesce((SELECT max(r.revision_no) FROM scheduled_job_revision r WHERE r.owner_id=j.owner_id AND r.job_id=j.job_id),0) FROM scheduled_job j WHERE j.owner_id=? AND j.scope_kind=? AND j.scope_id=? AND j.job_id>? ORDER BY j.job_id LIMIT ?")
            .bind(&owner).bind(kind).bind(scope_id).bind(after.map_or("", JobId::as_str)).bind(i64::from(limit)+1).fetch_all(&mut *tx).await?;
        let mut records = Vec::new();
        for (raw, paused, deleted, created, rev) in rows {
            if !matches!(paused, 0 | 1) || rev <= 0 {
                return Err(StoreError::Integrity);
            }
            records.push(ScheduledJobSummary {
                id: JobId::parse(&raw).map_err(|_| StoreError::Integrity)?,
                paused: paused == 1,
                deleted_ms: deleted.map(uint).transpose()?,
                created_ms: uint(created)?,
                revision: uint(rev)?,
            });
        }
        let next = if records.len() > limit as usize {
            let _ = records.pop();
            Some(records.last().ok_or(StoreError::Integrity)?.id.clone())
        } else {
            None
        };
        tx.commit().await?;
        Ok(ScheduledJobPage { records, next })
    }
    /// All revisions, durable state and count of attempts. No automatic expiry.
    pub async fn list_schedule_occurrences(
        &self,
        uid: u32,
        scope: &PreferenceScope,
        job: &JobId,
        after_due_ms: Option<u64>,
        limit: u32,
    ) -> Result<ScheduledOccurrencePage> {
        if !(1..=64).contains(&limit) {
            return Err(StoreError::ScheduleTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        job_state(&mut tx, &owner, scope, job).await?;
        let rows: Vec<(i64,i64,i64,i64,String,i64)> = sqlx::query_as("SELECT o.due_ms,o.revision_no,o.latest_start_ms,o.expires_ms,s.state,(SELECT count(*) FROM scheduled_attempt a WHERE a.owner_id=o.owner_id AND a.job_id=o.job_id AND a.due_ms=o.due_ms) FROM scheduled_occurrence o JOIN scheduled_occurrence_status s USING(owner_id,job_id,due_ms,revision_no) WHERE o.owner_id=? AND o.job_id=? AND o.due_ms>? ORDER BY o.due_ms LIMIT ?")
            .bind(&owner).bind(job.as_str()).bind(after_due_ms.map(int).transpose()?.unwrap_or(-1))
            .bind(i64::from(limit)+1).fetch_all(&mut *tx).await?;
        let mut records = Vec::new();
        for (due, rev, latest, expires, state, attempts) in rows {
            records.push(ScheduledOccurrenceSummary {
                due_ms: uint(due)?,
                revision: uint(rev)?,
                latest_start_ms: uint(latest)?,
                expires_ms: uint(expires)?,
                state: ScheduledState::parse(&state)?,
                attempts: uint(attempts)?,
            });
        }
        let next = if records.len() > limit as usize {
            let _ = records.pop();
            Some(records.last().ok_or(StoreError::Integrity)?.due_ms)
        } else {
            None
        };
        tx.commit().await?;
        Ok(ScheduledOccurrencePage { records, next })
    }
}
