//! Offline two-instance comparison. Labels and UID equality are not proof of
//! common lineage. Results never authorize restore or publication.
use crate::{CheckJob, CheckJobState, Instance, Result, StoreError, maintenance::decode_job, storage::integrity};
use std::collections::{BTreeMap, BTreeSet};

// Laboratory ceiling; reject rather than silently truncate either inventory.
pub const MAX_RESTORE_AUDIT_ROWS: usize = 4096;
type Terminal = (String, String, String, String, i64, i64);
type Preference = (String, i64, String, String, String);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestoreAudit {
    pub missing_terminal: usize,
    pub unexpected_terminal: usize,
    pub stale_preferences: usize,
    pub active_grants: u64,
    pub pending_jobs: u64,
    pub job_terminal_mismatches: usize,
    pub unfinished_runs: u64,
    pub autostart_requested: bool,
}
impl RestoreAudit {
    /// A zero report is only agreement for the inspected metadata.
    pub fn metadata_clear(&self) -> bool {
        self.missing_terminal == 0 && self.unexpected_terminal == 0
            && self.stale_preferences == 0 && self.active_grants == 0
            && self.pending_jobs == 0 && self.unfinished_runs == 0 && !self.autostart_requested
    }
    pub fn restore_authorized(&self) -> bool { false }
}
struct Inventory {
    binding: (i64, String),
    terminals: BTreeSet<Terminal>,
    preferences: BTreeSet<Preference>,
    pending: (i64, i64, i64, i64),
    jobs: BTreeMap<String, CheckJob>,
}
fn label(id: &str) -> bool { ai_domain::OwnerId::parse(id).is_ok() }
async fn inventory(instance: &mut Instance) -> Result<Inventory> {
    // Both instances already hold their own cooperative directory leases.
    // Verify known tables and semantic integrity before capturing metadata.
    integrity(&instance.pool).await?;
    let mut tx = instance.pool.begin().await?;
    let schema: i64 = sqlx::query_scalar("PRAGMA user_version").fetch_one(&mut *tx).await?;
    if schema != crate::storage::SCHEMA { return Err(StoreError::UnsupportedSchema(schema)); }
    let binding: (i64, String) = sqlx::query_as("SELECT linux_uid,owner_id FROM local_owner WHERE singleton=1")
        .fetch_optional(&mut *tx).await?.ok_or(StoreError::RestoreAuditUnavailable)?;
    if u32::try_from(binding.0).is_err() || !label(&binding.1) { return Err(StoreError::Integrity); }
    // Do not infer identity or ignore foreign records even if terminal rows are empty.
    let foreign: i64 = sqlx::query_scalar("SELECT EXISTS(SELECT owner_id FROM conversation WHERE owner_id<>?1 UNION ALL SELECT owner_id FROM owner_workspace WHERE owner_id<>?1 UNION ALL SELECT owner_id FROM run WHERE owner_id<>?1)")
        .bind(&binding.1).fetch_one(&mut *tx).await?;
    if foreign != 0 { return Err(StoreError::RestoreAuditUnavailable); }
    let limit = (MAX_RESTORE_AUDIT_ROWS + 1) as i64;
    let terminals: Vec<Terminal> = sqlx::query_as(include_str!("../queries/restore_terminal_inventory.sql"))
        .bind(limit).fetch_all(&mut *tx).await?;
    let preferences: Vec<Preference> = sqlx::query_as(include_str!("../queries/restore_preference_inventory.sql"))
        .bind(limit).fetch_all(&mut *tx).await?;
    if terminals.len() > MAX_RESTORE_AUDIT_ROWS || preferences.len() > MAX_RESTORE_AUDIT_ROWS {
        return Err(StoreError::RestoreAuditUnavailable);
    }
    if terminals.iter().any(|(kind,owner,id,parent,created,terminal)| {
        owner != &binding.1 || !label(id) || *created < 0 || terminal < created
        || match kind.as_str() {
            "conversation" => !parent.is_empty(),
            "session" => !label(parent),
            "workspace" => !parent.is_empty() || *created != 0 || *terminal != 0,
            "project" | "grant" => !label(parent) || *created != 0 || *terminal != 0,
            _ => true,
        }
    }) || preferences.iter().any(|(owner,kind,id,key,value)| {
        owner != &binding.1 || !(0..=3).contains(kind) || !label(id)
        || !matches!((key.as_str(),value.as_str()), ("theme","system" | "light" | "dark") | ("language","en" | "es"))
    }) { return Err(StoreError::Integrity); }
    let job_rows: Vec<(String, String, i64, i64, Option<i64>)> = sqlx::query_as(include_str!("../queries/restore_job_inventory.sql"))
        .bind(limit).fetch_all(&mut *tx).await?;
    if job_rows.len() > MAX_RESTORE_AUDIT_ROWS { return Err(StoreError::RestoreAuditUnavailable); }
    let mut jobs = BTreeMap::new();
    for (id, state, created, updated, started) in job_rows {
        if ai_domain::JobId::parse(&id).is_err() { return Err(StoreError::Integrity); }
        if jobs.insert(id, decode_job(&state, created, updated, started)?).is_some() { return Err(StoreError::Integrity); }
    }
    let pending = sqlx::query_as(include_str!("../queries/restore_pending_counts.sql")).fetch_one(&mut *tx).await?;
    tx.commit().await?;
    let sizes = (terminals.len(), preferences.len());
    let terminals: BTreeSet<_> = terminals.into_iter().collect();
    let preferences: BTreeSet<_> = preferences.into_iter().collect();
    if sizes != (terminals.len(), preferences.len()) { return Err(StoreError::Integrity); }
    Ok(Inventory { binding, terminals, preferences, pending, jobs })
}
fn terminal(job: &CheckJob) -> bool {
    matches!(job.state, CheckJobState::Passed | CheckJobState::Failed | CheckJobState::Cancelled | CheckJobState::Unknown)
}
/// Compare terminal projections only. A matching quarantine transition is
/// expected when the authority still records that exact pending projection.
/// This is conservative metadata agreement, never proof of common lineage.
fn job_terminal_mismatches(current: &BTreeMap<String, CheckJob>, candidate: &BTreeMap<String, CheckJob>) -> usize {
    let ids: BTreeSet<_> = current.keys().chain(candidate.keys()).collect();
    ids.into_iter().filter(|id| {
        match (current.get(*id), candidate.get(*id)) {
            (Some(a), Some(b)) if terminal(a) => a != b,
            (Some(a), Some(b)) if terminal(b) => {
                let expected = matches!((a.state,b.state),
                    (CheckJobState::Queued,CheckJobState::Cancelled) | (CheckJobState::Running,CheckJobState::Unknown));
                !expected || a.created_ms != b.created_ms || a.updated_ms != b.updated_ms || a.started_ms != b.started_ms
            }
            (Some(a), None) => terminal(a),
            (None, Some(b)) => terminal(b),
            _ => false,
        }
    }).count()
}
impl Instance {
    /// Inspect a trusted, isolated candidate against an explicitly supplied
    /// current authority. No writes, repairs, or claims of complete coverage.
    /// Missing terminal identities (including absent objects) block agreement.
    pub async fn audit_restore_candidate(&mut self, candidate: &mut Instance) -> Result<RestoreAudit> {
        let authority = inventory(self).await?;
        let candidate = inventory(candidate).await?;
        if authority.binding != candidate.binding { return Err(StoreError::RestoreAuditUnavailable); }
        let (grants, jobs, runs, autostart) = candidate.pending;
        if !matches!(autostart, 0 | 1) { return Err(StoreError::Integrity); }
        Ok(RestoreAudit {
            missing_terminal: authority.terminals.difference(&candidate.terminals).count(),
            // Extra revoked grants are expected after quarantine. They are not
            // resurrection; all other extra terminal identities require review.
            unexpected_terminal: candidate.terminals.difference(&authority.terminals).filter(|row| row.0 != "grant").count(),
            stale_preferences: candidate.preferences.difference(&authority.preferences).count(),
            active_grants: u64::try_from(grants).map_err(|_| StoreError::Integrity)?,
            pending_jobs: u64::try_from(jobs).map_err(|_| StoreError::Integrity)?,
            job_terminal_mismatches: job_terminal_mismatches(&authority.jobs, &candidate.jobs),
            unfinished_runs: u64::try_from(runs).map_err(|_| StoreError::Integrity)?,
            autostart_requested: autostart == 1,
        })
    }
}
