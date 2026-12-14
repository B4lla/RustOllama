//! Offline schedule review over v16. No arming, provider call, timer,
//! grant, retry or worker launch. UTC is a host declaration.
use crate::cas_metadata::{decode_hash, valid_hash, valid_id};
use crate::revision_metadata::current_workspace_snapshot_on;
use crate::scheduled_jobs::{int, job_state, owner, uint};
use crate::{
    CasNamespace, CasObject, Instance, MAX_CAS_INLINE_BYTES, MissedPolicy, PreferenceScope, Result,
    ScheduleArtifact, ScheduleRule, ScheduleTarget, StoreError, WorkspaceSnapshot,
};
use ai_domain::JobId;
use sha2::{Digest, Sha256};
use sqlx::{Sqlite, Transaction};

const MAX_PROMPT: u64 = 65536;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScheduleWindow {
    Upcoming,
    DueWindow,
    MissedManual,
    SkipCandidate,
    Superseded,
    CatchUpReview,
    Expired,
    RetryWindowMissed,
    AttemptsExhausted,
    InFlight,
    Terminal,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleWindowEntry {
    pub due_ms: u64,
    pub latest_start_ms: u64,
    pub expires_ms: u64,
    pub attempts: u64,
    pub durable_state: String,
    pub window: ScheduleWindow,
}
/// Timing proposal only, even when a window is due. No authorization.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleTimingReview {
    pub revision: u64,
    pub observed_ms: u64,
    pub paused: bool,
    pub digest: [u8; 32],
    pub next_wakeup_ms: Option<u64>,
    pub active_attempts: u64,
    pub entries: Vec<ScheduleWindowEntry>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScheduleMissedClosure {
    pub skipped: u64,
    pub expired: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchedulePayloadProof {
    pub revision: u64,
    pub review_digest: [u8; 32],
    pub prompt_bytes: u64,
    pub snapshot_bytes: Option<u64>,
    pub workspace: Option<WorkspaceSnapshot>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct Occurrence {
    due: u64,
    latest: u64,
    expires: u64,
    created: u64,
    key: String,
    state: String,
    attempts: u64,
    last_attempt: Option<u64>,
    lease: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct Snapshot {
    owner: String,
    revision: u64,
    paused: bool,
    created: u64,
    rule: ScheduleRule,
    timezone: String,
    missed: MissedPolicy,
    policy: [u8; 32],
    prompt: ScheduleArtifact,
    snapshot: Option<ScheduleArtifact>,
    target: ScheduleTarget,
    time_budget: u64,
    token_budget: u64,
    max_attempts: u64,
    occurrences: Vec<Occurrence>,
}
fn artifact(id: String, hash: Vec<u8>) -> Result<ScheduleArtifact> {
    let hash = decode_hash(hash)?;
    if !valid_id(&id) || !valid_hash(&hash) {
        return Err(StoreError::Integrity);
    }
    Ok(ScheduleArtifact { id, hash })
}
type RevisionRow = (
    i64,
    String,
    String,
    Option<String>,
    String,
    Vec<u8>,
    String,
    Vec<u8>,
    Option<String>,
    Option<Vec<u8>>,
    String,
    String,
    Option<String>,
    i64,
    i64,
    i64,
);
async fn snapshot_on(
    tx: &mut Transaction<'_, Sqlite>,
    uid: u32,
    scope: &PreferenceScope,
    job: &JobId,
    expected: u64,
    now: u64,
) -> Result<Snapshot> {
    let owner = owner(tx, uid, scope).await?;
    let (paused, deleted, revision) = job_state(tx, &owner, scope, job).await?;
    if deleted.is_some() || revision != int(expected)? {
        return Err(StoreError::ScheduleTransition);
    }
    let at = int(now)?;
    // Reject time observations earlier than any durable mutation in this job.
    let reversed:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM scheduled_job_revision WHERE owner_id=?1 AND job_id=?2 AND created_ms>?3 UNION ALL SELECT 1 FROM scheduled_occurrence WHERE owner_id=?1 AND job_id=?2 AND (created_ms>?3 OR closed_ms>?3) UNION ALL SELECT 1 FROM scheduled_attempt WHERE owner_id=?1 AND job_id=?2 AND updated_ms>?3)")
        .bind(&owner).bind(job.as_str()).bind(at).fetch_one(&mut **tx).await?;
    if reversed != 0 {
        return Err(StoreError::ScheduleTransition);
    }
    let row:RevisionRow=sqlx::query_as("SELECT created_ms,schedule_kind,tzid,rrule,missed,policy_hash,prompt_ref,prompt_hash,snapshot_ref,snapshot_hash,target_kind,model_ref,account_ref,time_budget_ms,token_budget,max_attempts FROM scheduled_job_revision WHERE owner_id=? AND job_id=? AND revision_no=?")
        .bind(&owner).bind(job.as_str()).bind(revision).fetch_one(&mut **tx).await?;
    let (
        created,
        kind,
        timezone,
        rrule,
        missed,
        policy,
        pr,
        ph,
        sr,
        sh,
        target,
        model,
        account,
        time,
        tokens,
        max,
    ) = row;
    let rule = match (kind.as_str(), rrule) {
        ("once", None) => ScheduleRule::Once,
        ("recurring", Some(r)) => ScheduleRule::Recurring(r),
        _ => return Err(StoreError::Integrity),
    };
    let missed = match missed.as_str() {
        "skip" => MissedPolicy::Skip,
        "run_once" => MissedPolicy::RunOnce,
        _ => return Err(StoreError::Integrity),
    };
    let target = match (target.as_str(), account) {
        ("local", None) => ScheduleTarget::Local(model),
        ("provider", Some(account)) => ScheduleTarget::Provider { model, account },
        _ => return Err(StoreError::Integrity),
    };
    let snapshot = match (sr, sh) {
        (None, None) => None,
        (Some(id), Some(h)) => Some(artifact(id, h)?),
        _ => return Err(StoreError::Integrity),
    };
    let policy = decode_hash(policy)?;
    if !valid_hash(&policy) || !(1..=3).contains(&max) || time <= 0 || tokens <= 0 {
        return Err(StoreError::Integrity);
    }
    let rows:Vec<(i64,i64,i64,i64,String,String,i64,Option<i64>,Option<i64>)>=sqlx::query_as("SELECT o.due_ms,o.latest_start_ms,o.expires_ms,o.created_ms,o.idempotency_key,s.state,(SELECT count(*) FROM scheduled_attempt a WHERE a.owner_id=o.owner_id AND a.job_id=o.job_id AND a.due_ms=o.due_ms),(SELECT max(a.updated_ms) FROM scheduled_attempt a WHERE a.owner_id=o.owner_id AND a.job_id=o.job_id AND a.due_ms=o.due_ms),(SELECT a.lease_until_ms FROM scheduled_attempt a WHERE a.owner_id=o.owner_id AND a.job_id=o.job_id AND a.due_ms=o.due_ms AND a.released_ms IS NULL) FROM scheduled_occurrence o JOIN scheduled_occurrence_status s USING(owner_id,job_id,due_ms,revision_no) WHERE o.owner_id=? AND o.job_id=? AND o.revision_no=? ORDER BY o.due_ms LIMIT 129")
        .bind(&owner).bind(job.as_str()).bind(revision).fetch_all(&mut **tx).await?;
    if rows.is_empty() || rows.len() > 128 || (rule == ScheduleRule::Once && rows.len() != 1) {
        return Err(StoreError::Integrity);
    }
    let mut occurrences = Vec::with_capacity(rows.len());
    for (due, latest, expires, birth, key, state, attempts, last, lease) in rows {
        if !valid_id(&key)
            || birth < created
            || birth > at
            || due < birth
            || latest < due
            || expires <= latest
            || !(0..=max).contains(&attempts)
            || (attempts == 0) != last.is_none()
            || lease.is_some()
                != matches!(
                    state.as_str(),
                    "reserved" | "running" | "cancel_requested" | "unknown"
                )
        {
            return Err(StoreError::Integrity);
        }
        occurrences.push(Occurrence {
            due: uint(due)?,
            latest: uint(latest)?,
            expires: uint(expires)?,
            created: uint(birth)?,
            key,
            state,
            attempts: uint(attempts)?,
            last_attempt: last.map(uint).transpose()?,
            lease: lease.map(uint).transpose()?,
        });
    }
    Ok(Snapshot {
        owner,
        revision: uint(revision)?,
        paused,
        created: uint(created)?,
        rule,
        timezone,
        missed,
        policy,
        prompt: artifact(pr, ph)?,
        snapshot,
        target,
        time_budget: uint(time)?,
        token_budget: uint(tokens)?,
        max_attempts: uint(max)?,
        occurrences,
    })
}
fn field(h: &mut Sha256, s: &str) {
    h.update((s.len() as u64).to_be_bytes());
    h.update(s.as_bytes());
}
fn option_number(h: &mut Sha256, n: Option<u64>) {
    match n {
        Some(v) => {
            h.update([1]);
            h.update(v.to_be_bytes());
        }
        None => h.update([0]),
    }
}
fn artifact_hash(h: &mut Sha256, a: &ScheduleArtifact) {
    field(h, &a.id);
    h.update(a.hash);
}
fn digest(s: &Snapshot, scope: &PreferenceScope, job: &JobId, now: u64) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"rust-ai/scheduled-review/v1");
    let (kind, id) = scope.parts();
    h.update(kind.to_be_bytes());
    for x in [&s.owner[..], id, job.as_str(), &s.timezone[..]] {
        field(&mut h, x);
    }
    for n in [
        s.revision,
        s.created,
        now,
        s.time_budget,
        s.token_budget,
        s.max_attempts,
    ] {
        h.update(n.to_be_bytes());
    }
    h.update([
        u8::from(s.paused),
        if s.missed == MissedPolicy::Skip { 0 } else { 1 },
    ]);
    h.update(s.policy);
    match &s.rule {
        ScheduleRule::Once => h.update([0]),
        ScheduleRule::Recurring(r) => {
            h.update([1]);
            field(&mut h, r);
        }
    }
    artifact_hash(&mut h, &s.prompt);
    match &s.snapshot {
        None => h.update([0]),
        Some(a) => {
            h.update([1]);
            artifact_hash(&mut h, a);
        }
    }
    match &s.target {
        ScheduleTarget::Local(m) => {
            h.update([0]);
            field(&mut h, m);
        }
        ScheduleTarget::Provider { model, account } => {
            h.update([1]);
            field(&mut h, model);
            field(&mut h, account);
        }
    }
    h.update((s.occurrences.len() as u64).to_be_bytes());
    for o in &s.occurrences {
        for n in [o.due, o.latest, o.expires, o.created, o.attempts] {
            h.update(n.to_be_bytes());
        }
        field(&mut h, &o.key);
        field(&mut h, &o.state);
        option_number(&mut h, o.last_attempt);
        option_number(&mut h, o.lease);
    }
    h.finalize().into()
}
fn timing(
    s: &Snapshot,
    scope: &PreferenceScope,
    job: &JobId,
    now: u64,
) -> Result<ScheduleTimingReview> {
    let recurring = matches!(&s.rule, ScheduleRule::Recurring(_));
    // Include terminal occurrences: never revive older due work if a newer
    // occurrence has already completed, expired or been cancelled.
    let latest_due = s
        .occurrences
        .iter()
        .filter(|o| o.due <= now)
        .map(|o| o.due)
        .max();
    let mut entries = Vec::with_capacity(s.occurrences.len());
    let mut next = None;
    let mut active = 0u64;
    let mut consider = |t: u64| {
        if t > now {
            next = Some(next.map_or(t, |old: u64| old.min(t)));
        }
    };
    for o in &s.occurrences {
        let window = match o.state.as_str() {
            "reserved" | "running" | "cancel_requested" | "unknown" => {
                active += 1;
                // Unknown cannot be reawakened by an expiry alone.
                if o.state != "unknown" {
                    consider(o.lease.ok_or(StoreError::Integrity)?);
                }
                ScheduleWindow::InFlight
            }
            "succeeded" | "failed" | "cancelled" | "skipped" | "expired" => {
                ScheduleWindow::Terminal
            }
            "pending" => {
                consider(o.expires);
                if now < o.due {
                    consider(o.due);
                }
                if let Some(after) = o.latest.checked_add(1) {
                    consider(after);
                }
                if now >= o.expires {
                    ScheduleWindow::Expired
                } else if now < o.due {
                    ScheduleWindow::Upcoming
                } else if o.attempts >= s.max_attempts {
                    ScheduleWindow::AttemptsExhausted
                } else if o.attempts > 0 && now > o.latest {
                    ScheduleWindow::RetryWindowMissed
                } else if recurring
                    && s.missed == MissedPolicy::RunOnce
                    && latest_due != Some(o.due)
                {
                    ScheduleWindow::Superseded
                } else if now <= o.latest {
                    ScheduleWindow::DueWindow
                } else if !recurring {
                    ScheduleWindow::MissedManual
                } else if s.missed == MissedPolicy::Skip {
                    ScheduleWindow::SkipCandidate
                } else {
                    ScheduleWindow::CatchUpReview
                }
            }
            _ => return Err(StoreError::Integrity),
        };
        entries.push(ScheduleWindowEntry {
            due_ms: o.due,
            latest_start_ms: o.latest,
            expires_ms: o.expires,
            attempts: o.attempts,
            durable_state: o.state.clone(),
            window,
        });
    }
    if active > 1 {
        return Err(StoreError::Integrity);
    }
    Ok(ScheduleTimingReview {
        revision: s.revision,
        observed_ms: now,
        paused: s.paused,
        digest: digest(s, scope, job, now),
        next_wakeup_ms: next,
        active_attempts: active,
        entries,
    })
}
impl Instance {
    /// Exact current revision, no mutations. Future wakeup is a hint, not an
    /// active timer. A due window is never permission or dispatch readiness.
    pub async fn review_schedule_timing(
        &self,
        uid: u32,
        scope: &PreferenceScope,
        job: &JobId,
        expected: u64,
        now: u64,
    ) -> Result<ScheduleTimingReview> {
        let mut tx = self.pool.begin().await?;
        let s = snapshot_on(&mut tx, uid, scope, job, expected, now).await?;
        let review = timing(&s, scope, job, now)?;
        tx.commit().await?;
        Ok(review)
    }
    /// Explicit exact reviewed closure of metadata only. Never claim a
    /// catch-up, close an active attempt, or release a worker.
    pub async fn close_reviewed_missed_occurrences(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        job: &JobId,
        expected: u64,
        now: u64,
        review_digest: [u8; 32],
    ) -> Result<ScheduleMissedClosure> {
        if !valid_hash(&review_digest) {
            return Err(StoreError::ScheduleTransition);
        }
        let mut tx = self.pool.begin().await?;
        let s = snapshot_on(&mut tx, uid, scope, job, expected, now).await?;
        let review = timing(&s, scope, job, now)?;
        if review.digest != review_digest {
            return Err(StoreError::ScheduleTransition);
        }
        let mut result = ScheduleMissedClosure {
            skipped: 0,
            expired: 0,
        };
        for e in review.entries {
            let reason = match e.window {
                ScheduleWindow::SkipCandidate | ScheduleWindow::Superseded => "skipped",
                ScheduleWindow::Expired => "expired",
                _ => continue,
            };
            let n=sqlx::query("UPDATE scheduled_occurrence SET close_reason=?,closed_ms=? WHERE owner_id=? AND job_id=? AND revision_no=? AND due_ms=? AND closed_ms IS NULL AND EXISTS(SELECT 1 FROM scheduled_occurrence_status st WHERE st.owner_id=scheduled_occurrence.owner_id AND st.job_id=scheduled_occurrence.job_id AND st.due_ms=scheduled_occurrence.due_ms AND st.state='pending')")
                .bind(reason).bind(int(now)?).bind(&s.owner).bind(job.as_str()).bind(int(expected)?).bind(int(e.due_ms)?).execute(&mut *tx).await?.rows_affected();
            if n != 1 {
                return Err(StoreError::ScheduleTransition);
            }
            if reason == "skipped" {
                result.skipped += 1;
            } else {
                result.expired += 1;
            }
        }
        tx.commit().await?;
        Ok(result)
    }
    /// Offline payload preflight for a local paused draft, with the exact
    /// review and current workspace (if any). A snapshot digest is checked,
    /// not interpreted as a filesystem manifest or permission to access it.
    /// No plaintext is returned, and no authorization/arming is produced.
    pub async fn verify_schedule_payload(
        &self,
        uid: u32,
        scope: &PreferenceScope,
        job: &JobId,
        expected: u64,
        now: u64,
        review_digest: [u8; 32],
        workspace: Option<&WorkspaceSnapshot>,
        max_prompt: u64,
        max_snapshot: u64,
    ) -> Result<SchedulePayloadProof> {
        if !valid_hash(&review_digest)
            || !(1..=MAX_PROMPT).contains(&max_prompt)
            || max_snapshot > MAX_CAS_INLINE_BYTES
        {
            return Err(StoreError::ScheduleTransition);
        }
        let mut tx = self.pool.begin().await?;
        let s = snapshot_on(&mut tx, uid, scope, job, expected, now).await?;
        let current_workspace = current_workspace_snapshot_on(&mut tx, &s.owner, scope).await?;
        if !s.paused
            || !matches!(&s.target, ScheduleTarget::Local(_))
            || digest(&s, scope, job, now) != review_digest
            || current_workspace.as_ref() != workspace
            || (!matches!(scope, PreferenceScope::Global) && workspace.is_none())
        {
            return Err(StoreError::ScheduleTransition);
        }
        tx.commit().await?;
        let prompt = self
            .read_cas_bytes(
                uid,
                scope,
                &CasObject {
                    namespace: CasNamespace::Artifact,
                    id: s.prompt.id.clone(),
                },
                s.prompt.hash,
                max_prompt,
            )
            .await?;
        let text = std::str::from_utf8(&prompt).map_err(|_| StoreError::ScheduleTransition)?;
        if text.trim().is_empty() || text.contains('\0') {
            return Err(StoreError::ScheduleTransition);
        }
        let snapshot_bytes = if let Some(a) = &s.snapshot {
            let blob = self
                .verify_cas_blob(
                    uid,
                    scope,
                    &CasObject {
                        namespace: CasNamespace::Revision,
                        id: a.id.clone(),
                    },
                    a.hash,
                    max_snapshot,
                )
                .await?;
            if blob.bytes == 0 {
                return Err(StoreError::ScheduleTransition);
            }
            Some(blob.bytes)
        } else {
            None
        };
        let mut tx = self.pool.begin().await?;
        let current = snapshot_on(&mut tx, uid, scope, job, expected, now).await?;
        if current != s
            || current_workspace_snapshot_on(&mut tx, &current.owner, scope).await?
                != current_workspace
        {
            return Err(StoreError::ScheduleTransition);
        }
        tx.commit().await?;
        Ok(SchedulePayloadProof {
            revision: expected,
            review_digest,
            prompt_bytes: prompt.len() as u64,
            snapshot_bytes,
            workspace: current_workspace,
        })
    }
}
