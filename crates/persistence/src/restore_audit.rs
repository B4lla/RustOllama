//! Offline two-instance comparison. Labels and UID equality are not proof of
//! common lineage. Results never authorize restore or publication.
use crate::{
    CheckJob, CheckJobState, Instance, Result, StoreError, maintenance::decode_job,
    storage::integrity_on,
};
use std::collections::{BTreeMap, BTreeSet};

// Laboratory ceiling; reject rather than silently truncate either inventory.
pub const MAX_RESTORE_AUDIT_ROWS: usize = 4096;
type Terminal = (String, String, String, String, i64, i64);
type Preference = (String, i64, String, String, String);
type RunJournalEvent = (i64, i64, i64, i64, String, String);
type JobJournalEvent = (i64, String, String, i64, Option<i64>);
type RunJournalRow = (String, i64, i64, i64, i64, String, String);
type JobJournalRow = (String, i64, String, String, i64, Option<i64>);
type RunRow = (String, String, String, i64, i64, i64, Option<String>);
#[derive(Debug, PartialEq, Eq)]
struct RunProjection {
    correlation: String,
    state: String,
    created_ms: i64,
    last_ms: i64,
    last_seq: i64,
    session: Option<String>,
}
impl RunProjection {
    fn terminal(&self) -> bool {
        matches!(
            self.state.as_str(),
            "completed" | "failed" | "cancelled" | "interrupted"
        )
    }
    fn expected_quarantine(&self, candidate: &Self) -> bool {
        !self.terminal()
            && candidate.state == "interrupted"
            && self.correlation == candidate.correlation
            && self.created_ms == candidate.created_ms
            && self.last_ms == candidate.last_ms
            && self.last_seq.checked_add(1) == Some(candidate.last_seq)
            && self.session == candidate.session
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestoreAudit {
    pub missing_terminal: usize,
    pub unexpected_terminal: usize,
    pub stale_preferences: usize,
    pub active_grants: u64,
    pub pending_jobs: u64,
    pub job_terminal_mismatches: usize,
    pub run_terminal_mismatches: usize,
    pub missing_preferences: usize,
    pub run_history_mismatches: usize,
    pub job_history_mismatches: usize,
    pub unfinished_runs: u64,
    pub autostart_requested: bool,
}
impl RestoreAudit {
    /// A zero report is only agreement for the inspected metadata.
    pub fn metadata_clear(&self) -> bool {
        self.missing_terminal == 0
            && self.unexpected_terminal == 0
            && self.stale_preferences == 0
            && self.active_grants == 0
            && self.pending_jobs == 0
            && self.job_terminal_mismatches == 0
            && self.run_terminal_mismatches == 0
            && self.missing_preferences == 0
            && self.run_history_mismatches == 0
            && self.job_history_mismatches == 0
            && self.unfinished_runs == 0
            && !self.autostart_requested
    }
    pub fn restore_authorized(&self) -> bool {
        false
    }
}
struct Inventory {
    binding: (i64, String),
    terminals: BTreeSet<Terminal>,
    preferences: BTreeSet<Preference>,
    pending: (i64, i64, i64, i64),
    jobs: BTreeMap<String, CheckJob>,
    job_causes: BTreeMap<String, Option<String>>,
    runs: BTreeMap<String, RunProjection>,
    active_grant_ids: BTreeSet<Terminal>,
    run_history: BTreeMap<String, Vec<RunJournalEvent>>,
    job_history: BTreeMap<String, Vec<JobJournalEvent>>,
}
fn label(id: &str) -> bool {
    ai_domain::OwnerId::parse(id).is_ok()
}
async fn inventory(instance: &mut Instance) -> Result<Inventory> {
    // Both instances already hold their own cooperative directory leases.
    // Verify known tables and semantic integrity before capturing metadata.
    let mut tx = instance.pool.begin().await?;
    integrity_on(&mut tx).await?;
    let schema: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&mut *tx)
        .await?;
    if schema != crate::storage::SCHEMA {
        return Err(StoreError::UnsupportedSchema(schema));
    }
    crate::backup_inventory::verify_inventory(&mut tx, schema).await?;
    // Until authenticated schedule reconciliation exists, refuse to claim agreement.
    let schedules: i64 = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM maintenance_window)")
        .fetch_one(&mut *tx)
        .await?;
    if schedules != 0 {
        return Err(StoreError::RestoreAuditUnavailable);
    }
    // Until logical CAS history is reconciled with physical CAS and tombstones,
    // a nonempty ledger cannot be declared equivalent by this fixture audit.
    if crate::backup_inventory::canonical_metadata_present(&mut tx, schema).await? {
        return Err(StoreError::RestoreAuditUnavailable);
    }
    let binding: (i64, String) =
        sqlx::query_as("SELECT linux_uid,owner_id FROM local_owner WHERE singleton=1")
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(StoreError::RestoreAuditUnavailable)?;
    if u32::try_from(binding.0).is_err() || !label(&binding.1) {
        return Err(StoreError::Integrity);
    }
    // Do not infer identity or ignore foreign records even if terminal rows are empty.
    let foreign: i64 = sqlx::query_scalar("SELECT EXISTS(SELECT owner_id FROM conversation WHERE owner_id<>?1 UNION ALL SELECT owner_id FROM owner_workspace WHERE owner_id<>?1 UNION ALL SELECT owner_id FROM run WHERE owner_id<>?1)")
        .bind(&binding.1).fetch_one(&mut *tx).await?;
    if foreign != 0 {
        return Err(StoreError::RestoreAuditUnavailable);
    }
    let limit = (MAX_RESTORE_AUDIT_ROWS + 1) as i64;
    let terminals: Vec<Terminal> =
        sqlx::query_as(include_str!("../queries/restore_terminal_inventory.sql"))
            .bind(limit)
            .fetch_all(&mut *tx)
            .await?;
    let preferences: Vec<Preference> =
        sqlx::query_as(include_str!("../queries/restore_preference_inventory.sql"))
            .bind(limit)
            .fetch_all(&mut *tx)
            .await?;
    if terminals.len() > MAX_RESTORE_AUDIT_ROWS || preferences.len() > MAX_RESTORE_AUDIT_ROWS {
        return Err(StoreError::RestoreAuditUnavailable);
    }
    if terminals
        .iter()
        .any(|(kind, owner, id, parent, created, terminal)| {
            owner != &binding.1
                || !label(id)
                || *created < 0
                || terminal < created
                || match kind.as_str() {
                    "conversation" => !parent.is_empty(),
                    "session" => !label(parent),
                    "workspace" => !parent.is_empty() || *created != 0 || *terminal != 0,
                    "project" | "grant" => !label(parent) || *created != 0 || *terminal != 0,
                    _ => true,
                }
        })
        || preferences.iter().any(|(owner, kind, id, key, value)| {
            owner != &binding.1
                || !(0..=3).contains(kind)
                || !label(id)
                || !matches!(
                    (key.as_str(), value.as_str()),
                    ("theme", "system" | "light" | "dark") | ("language", "en" | "es")
                )
        })
    {
        return Err(StoreError::Integrity);
    }
    let job_rows: Vec<(String, String, i64, i64, Option<i64>, Option<String>)> =
        sqlx::query_as(include_str!("../queries/restore_job_inventory.sql"))
            .bind(limit)
            .fetch_all(&mut *tx)
            .await?;
    if job_rows.len() > MAX_RESTORE_AUDIT_ROWS {
        return Err(StoreError::RestoreAuditUnavailable);
    }
    let mut jobs = BTreeMap::new();
    let mut job_causes = BTreeMap::new();
    for (id, state, created, updated, started, cause) in job_rows {
        if job_causes.insert(id.clone(), cause).is_some() {
            return Err(StoreError::Integrity);
        }
        if ai_domain::JobId::parse(&id).is_err() {
            return Err(StoreError::Integrity);
        }
        if jobs
            .insert(id, decode_job(&state, created, updated, started)?)
            .is_some()
        {
            return Err(StoreError::Integrity);
        }
    }
    let run_rows: Vec<RunRow> =
        sqlx::query_as(include_str!("../queries/restore_run_inventory.sql"))
            .bind(limit)
            .fetch_all(&mut *tx)
            .await?;
    let grant_rows: Vec<Terminal> =
        sqlx::query_as(include_str!("../queries/restore_active_grants.sql"))
            .bind(limit)
            .fetch_all(&mut *tx)
            .await?;
    if run_rows.len() > MAX_RESTORE_AUDIT_ROWS || grant_rows.len() > MAX_RESTORE_AUDIT_ROWS {
        return Err(StoreError::RestoreAuditUnavailable);
    }
    let mut runs = BTreeMap::new();
    for (id, correlation, state, created_ms, last_ms, last_seq, session) in run_rows {
        if ai_domain::RunId::parse(&id).is_err()
            || ai_domain::CorrelationId::parse(&correlation).is_err()
            || created_ms < 0
            || last_ms < created_ms
            || last_seq < 1
            || session
                .as_ref()
                .is_some_and(|id| ai_domain::SessionId::parse(id).is_err())
            || !matches!(
                state.as_str(),
                "queued"
                    | "preparing"
                    | "model"
                    | "tool_request"
                    | "approval"
                    | "running_tool"
                    | "completed"
                    | "failed"
                    | "cancelled"
                    | "interrupted"
            )
        {
            return Err(StoreError::Integrity);
        }
        if runs
            .insert(
                id,
                RunProjection {
                    correlation,
                    state,
                    created_ms,
                    last_ms,
                    last_seq,
                    session,
                },
            )
            .is_some()
        {
            return Err(StoreError::Integrity);
        }
    }
    if grant_rows
        .iter()
        .any(|(kind, owner, id, parent, created, terminal)| {
            kind != "grant"
                || owner != &binding.1
                || !label(id)
                || !runs.contains_key(parent)
                || *created != 0
                || *terminal != 0
        })
    {
        return Err(StoreError::Integrity);
    }
    let grant_count = grant_rows.len();
    let active_grant_ids: BTreeSet<_> = grant_rows.into_iter().collect();
    if active_grant_ids.len() != grant_count {
        return Err(StoreError::Integrity);
    }
    // Full stored metadata journals, not just the final projection. Bound the
    // entire inventory; never report agreement on a truncated prefix.
    let run_events: Vec<RunJournalRow> = sqlx::query_as(
        "SELECT run_id,seq,timestamp_ms,version_major,version_minor,origin,state FROM run_event ORDER BY run_id,seq LIMIT ?")
        .bind(limit).fetch_all(&mut *tx).await?;
    let job_events: Vec<JobJournalRow> = sqlx::query_as(
        "SELECT job_id,seq,source,state,recorded_ms,started_ms FROM maintenance_history ORDER BY job_id,seq LIMIT ?")
        .bind(limit).fetch_all(&mut *tx).await?;
    if run_events.len() > MAX_RESTORE_AUDIT_ROWS || job_events.len() > MAX_RESTORE_AUDIT_ROWS {
        return Err(StoreError::RestoreAuditUnavailable);
    }
    let mut run_history: BTreeMap<String, Vec<RunJournalEvent>> = BTreeMap::new();
    let mut job_history: BTreeMap<String, Vec<JobJournalEvent>> = BTreeMap::new();
    for (id, seq, time, major, minor, origin, state) in run_events {
        if !runs.contains_key(&id) {
            return Err(StoreError::Integrity);
        }
        run_history
            .entry(id)
            .or_default()
            .push((seq, time, major, minor, origin, state));
    }
    for (id, seq, source, state, time, started) in job_events {
        if !jobs.contains_key(&id) {
            return Err(StoreError::Integrity);
        }
        job_history
            .entry(id)
            .or_default()
            .push((seq, source, state, time, started));
    }
    if run_history.len() != runs.len() || job_history.len() != jobs.len() {
        return Err(StoreError::Integrity);
    }
    let pending: (i64, i64, i64, i64) =
        sqlx::query_as(include_str!("../queries/restore_pending_counts.sql"))
            .fetch_one(&mut *tx)
            .await?;
    if usize::try_from(pending.0).ok() != Some(grant_count) {
        return Err(StoreError::Integrity);
    }
    tx.commit().await?;
    let sizes = (terminals.len(), preferences.len());
    let terminals: BTreeSet<_> = terminals.into_iter().collect();
    let preferences: BTreeSet<_> = preferences.into_iter().collect();
    if sizes != (terminals.len(), preferences.len()) {
        return Err(StoreError::Integrity);
    }
    Ok(Inventory {
        binding,
        terminals,
        preferences,
        pending,
        jobs,
        job_causes,
        runs,
        active_grant_ids,
        run_history,
        job_history,
    })
}
fn terminal(job: &CheckJob) -> bool {
    matches!(
        job.state,
        CheckJobState::Passed
            | CheckJobState::Failed
            | CheckJobState::Cancelled
            | CheckJobState::Unknown
    )
}
/// Compare terminal projections only. A matching quarantine transition is
/// expected when the authority still records that exact pending projection.
/// This is conservative metadata agreement, never proof of common lineage.
fn quarantine_cause(old: &CheckJob, new: &CheckJob, cause: Option<&str>) -> bool {
    matches!(
        (old.state, new.state, cause),
        (
            CheckJobState::Queued,
            CheckJobState::Cancelled,
            Some("restore_quarantine")
        ) | (CheckJobState::Running, CheckJobState::Unknown, None)
    )
}
fn job_terminal_mismatches(current: &Inventory, candidate: &Inventory) -> usize {
    let ids: BTreeSet<_> = current.jobs.keys().chain(candidate.jobs.keys()).collect();
    ids.into_iter()
        .filter(
            |id| match (current.jobs.get(*id), candidate.jobs.get(*id)) {
                (Some(a), Some(b)) if terminal(a) => {
                    a != b || current.job_causes.get(*id) != candidate.job_causes.get(*id)
                }
                (Some(a), Some(b)) if terminal(b) => {
                    let expected = quarantine_cause(
                        a,
                        b,
                        candidate.job_causes.get(*id).and_then(|v| v.as_deref()),
                    );
                    !expected
                        || a.created_ms != b.created_ms
                        || a.updated_ms != b.updated_ms
                        || a.started_ms != b.started_ms
                }
                (Some(a), None) => terminal(a),
                (None, Some(b)) => terminal(b),
                _ => false,
            },
        )
        .count()
}
/// Compare terminal projections, allowing only the existing deterministic
/// quarantine transformation of an exact current pending run. This does not
/// compare full event histories or authenticate lineage.
fn run_terminal_mismatches(
    current: &BTreeMap<String, RunProjection>,
    candidate: &BTreeMap<String, RunProjection>,
) -> usize {
    let ids: BTreeSet<_> = current.keys().chain(candidate.keys()).collect();
    ids.into_iter()
        .filter(|id| match (current.get(*id), candidate.get(*id)) {
            (Some(a), Some(b)) if a.terminal() => a != b,
            (Some(a), Some(b)) if b.terminal() => !a.expected_quarantine(b),
            (Some(a), None) => a.terminal(),
            (None, Some(b)) => b.terminal(),
            _ => false,
        })
        .count()
}
/// A quarantined run may append exactly the event emitted by restore SQL.
/// Any changed prefix, missing identity (even pending) or extra row counts.
fn run_history_mismatches(current: &Inventory, candidate: &Inventory) -> usize {
    let ids: BTreeSet<_> = current
        .run_history
        .keys()
        .chain(candidate.run_history.keys())
        .collect();
    ids.into_iter()
        .filter(|id| {
            let (Some(a), Some(b), Some(old), Some(new)) = (
                current.run_history.get(*id),
                candidate.run_history.get(*id),
                current.runs.get(*id),
                candidate.runs.get(*id),
            ) else {
                return true;
            };
            if a == b {
                return old != new;
            }
            if !old.expected_quarantine(new) || b.len() != a.len() + 1 || !b.starts_with(a) {
                return true;
            }
            b.last()
                != Some(&(
                    new.last_seq,
                    old.last_ms,
                    1,
                    0,
                    "local".to_owned(),
                    "interrupted".to_owned(),
                ))
        })
        .count()
}
fn job_history_mismatches(current: &Inventory, candidate: &Inventory) -> usize {
    let ids: BTreeSet<_> = current
        .job_history
        .keys()
        .chain(candidate.job_history.keys())
        .collect();
    ids.into_iter()
        .filter(|id| {
            let (Some(a), Some(b), Some(old), Some(new)) = (
                current.job_history.get(*id),
                candidate.job_history.get(*id),
                current.jobs.get(*id),
                candidate.jobs.get(*id),
            ) else {
                return true;
            };
            if a == b {
                return old != new || current.job_causes.get(*id) != candidate.job_causes.get(*id);
            }
            if !quarantine_cause(
                old,
                new,
                candidate.job_causes.get(*id).and_then(|v| v.as_deref()),
            ) || old.created_ms != new.created_ms
                || old.updated_ms != new.updated_ms
                || old.started_ms != new.started_ms
                || b.len() != a.len() + 1
                || !b.starts_with(a)
            {
                return true;
            }
            let seq = i64::try_from(b.len()).ok();
            !b.last().is_some_and(|(n, source, state, time, started)| {
                Some(*n) == seq
                    && source == "transition"
                    && state == new.state.as_str()
                    && u64::try_from(*time).ok() == Some(old.updated_ms)
                    && match started {
                        Some(t) => u64::try_from(*t)
                            .ok()
                            .is_some_and(|v| Some(v) == old.started_ms),
                        None => old.started_ms.is_none(),
                    }
            })
        })
        .count()
}
impl Instance {
    /// Inspect a trusted, isolated candidate against an explicitly supplied
    /// current authority. No writes, repairs, or claims of complete coverage.
    /// Missing terminal identities (including absent objects) block agreement.
    pub async fn audit_restore_candidate(
        &mut self,
        candidate: &mut Instance,
    ) -> Result<RestoreAudit> {
        if crate::physical_cas::cas_layout_present(&self.directory)?
            || crate::physical_cas::cas_layout_present(&candidate.directory)?
            || crate::storage::native_registry_present(&self.directory)?
            || crate::storage::native_registry_present(&candidate.directory)?
        {
            return Err(StoreError::RestoreAuditUnavailable);
        }
        let authority = inventory(self).await?;
        let candidate = inventory(candidate).await?;
        if authority.binding != candidate.binding {
            return Err(StoreError::RestoreAuditUnavailable);
        }
        let (grants, jobs, runs, autostart) = candidate.pending;
        if !matches!(autostart, 0 | 1) {
            return Err(StoreError::Integrity);
        }
        Ok(RestoreAudit {
            missing_terminal: authority.terminals.difference(&candidate.terminals).count(),
            // Only a previously active exact grant is an expected extra
            // revocation. An unrelated terminal identity still needs review.
            unexpected_terminal: candidate
                .terminals
                .difference(&authority.terminals)
                .filter(|row| !authority.active_grant_ids.contains(*row))
                .count(),
            stale_preferences: candidate
                .preferences
                .difference(&authority.preferences)
                .count(),
            missing_preferences: authority
                .preferences
                .difference(&candidate.preferences)
                .count(),
            active_grants: u64::try_from(grants).map_err(|_| StoreError::Integrity)?,
            pending_jobs: u64::try_from(jobs).map_err(|_| StoreError::Integrity)?,
            job_terminal_mismatches: job_terminal_mismatches(&authority, &candidate),
            run_terminal_mismatches: run_terminal_mismatches(&authority.runs, &candidate.runs),
            run_history_mismatches: run_history_mismatches(&authority, &candidate),
            job_history_mismatches: job_history_mismatches(&authority, &candidate),
            unfinished_runs: u64::try_from(runs).map_err(|_| StoreError::Integrity)?,
            autostart_requested: autostart == 1,
        })
    }
}
