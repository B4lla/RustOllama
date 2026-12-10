//! Framework-neutral native presentation contract for F16. No rendering,
//! IPC, authorization, dispatch, OS notifications or provider calls.
use super::coordinator::{Availability, Inventory};
use super::{Context, Error, Job, Missed, Scheduler, State, Target, id_ok};
use crate::Revision;
use ai_tool_broker::Scope;

pub const MAX_PAGE: u32 = 32;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    All,
    Upcoming,
    Active,
    NeedsAttention,
    Finished,
    Paused,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobStatus {
    Scheduled,
    Paused,
    Active,
    NeedsAttention,
    CoveragePending,
    Finished,
    Retired,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextMode {
    Live,
    Snapshot,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetKind {
    Local,
    Provider,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CostStatus {
    LocalNoApiConfigured,
    RequiresLiveVerification,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionStatus {
    NotConfigured,
    Missing,
    Future,
    Expired,
    Revoked,
    ReferencePresent,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkerStatus {
    Unobserved,
    BrokerOffline,
    NoCompatibleWorker,
    Offline,
    Busy,
    Available,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReservationView {
    pub tokens: u64,
    pub runtime_ms: u64,
    pub token_limit: u64,
    pub runtime_limit_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobRow {
    pub id: String,
    pub revision: Revision,
    pub status: JobStatus,
    pub next_due_ms: Option<u64>,
    pub timezone: String,
    pub recurring: bool,
    pub context: ContextMode,
    pub target: TargetKind,
    pub model: String,
    pub cost: CostStatus,
    pub permission: PermissionStatus,
    pub worker: WorkerStatus,
    pub pending: u32,
    pub active: u32,
    pub uncertain: u32,
    pub terminal: u32,
    pub reservations: Option<ReservationView>,
    pub notify_local: bool,
    pub can_pause: bool,
    pub can_resume: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobList {
    pub observed_ms: u64,
    pub clock_blocked: bool,
    pub rows: Vec<JobRow>,
    pub next: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OccurrenceRow {
    pub due_ms: u64,
    pub latest_start_ms: u64,
    pub state: State,
    pub attempts: u32,
    pub can_request_cancel: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobDetail {
    pub job: JobRow,
    pub occurrences: Vec<OccurrenceRow>,
    pub next: Option<u64>,
    pub predecessor: Option<String>,
    pub successor: Option<String>,
    pub coverage_until_ms: Option<u64>,
    pub rule: Option<String>,
    pub tzdb_version: Option<String>,
    pub max_tokens: u64,
    pub max_runtime_ms: u64,
    pub missed: Missed,
    pub expires_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarRow {
    pub job: String,
    pub due_ms: u64,
    pub state: State,
}
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct CalendarCursor {
    pub due_ms: u64,
    pub job: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarPage {
    pub rows: Vec<CalendarRow>,
    pub next: Option<CalendarCursor>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observed<T> {
    pub generation: u64,
    pub value: T,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub enum UiAction {
    Pause,
    Resume,
    RequestCancel { due_ms: u64 },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionEffect {
    StopNewClaims,
    AllowFutureClaimsSubjectToPolicy,
    CancelPending,
    RequestWorkerCancellation,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionReview {
    pub job: String,
    pub revision: Revision,
    pub action: UiAction,
    pub effect: ActionEffect,
    /// Never implies process exit or permission to execute.
    pub retains_active_slot: bool,
}
fn page(limit: u32) -> Result<usize, Error> {
    if !(1..=MAX_PAGE).contains(&limit) {
        return Err(Error::Limit);
    }
    Ok(limit as usize)
}
fn terminal(s: State) -> bool {
    matches!(
        s,
        State::Succeeded | State::Failed | State::Skipped | State::Cancelled | State::Expired
    )
}
fn context(j: &Job) -> ContextMode {
    match j.context {
        Context::Live => ContextMode::Live,
        Context::Snapshot(_) => ContextMode::Snapshot,
    }
}

impl Scheduler {
    fn job_row(&self, id: &str, inventory: Option<&Inventory>) -> Result<JobRow, Error> {
        let e = self.jobs.get(id).ok_or(Error::Missing)?;
        let retired = self.has_successor(id);
        let pending = e
            .records
            .values()
            .filter(|r| r.state == State::Pending)
            .count() as u32;
        let active = e
            .records
            .values()
            .filter(|r| r.state.occupies_slot())
            .count() as u32;
        let uncertain = e
            .records
            .values()
            .filter(|r| r.state == State::Unknown)
            .count() as u32;
        let finished = e.records.values().filter(|r| terminal(r.state)).count() as u32;
        let next_due = e
            .records
            .values()
            .filter(|r| r.state == State::Pending)
            .map(|r| r.occurrence.due_ms)
            .min();
        let coverage_pending = e.job.recurring
            && self.now < e.job.expires_ms
            && e.plan
                .as_ref()
                .is_some_and(|p| p.through_ms() < e.job.expires_ms);
        let status = if uncertain > 0 {
            JobStatus::NeedsAttention
        } else if active > 0 {
            JobStatus::Active
        } else if retired {
            JobStatus::Retired
        } else if e.paused && (pending > 0 || coverage_pending) {
            JobStatus::Paused
        } else if pending == 0 && coverage_pending {
            JobStatus::CoveragePending
        } else if pending == 0 {
            JobStatus::Finished
        } else {
            JobStatus::Scheduled
        };
        let (target, model, cost) = match &e.job.target {
            Target::Local { model } => (
                TargetKind::Local,
                model.clone(),
                CostStatus::LocalNoApiConfigured,
            ),
            Target::Provider { model, .. } => (
                TargetKind::Provider,
                model.clone(),
                CostStatus::RequiresLiveVerification,
            ),
        };
        let worker = match inventory {
            None => WorkerStatus::Unobserved,
            Some(i) if !i.broker_online => WorkerStatus::BrokerOffline,
            Some(i) => {
                let compatible: Vec<_> = i
                    .workers
                    .iter()
                    .filter(|w| w.targets.contains(&e.job.target))
                    .collect();
                if compatible.is_empty() {
                    WorkerStatus::NoCompatibleWorker
                } else if compatible
                    .iter()
                    .any(|w| w.availability == Availability::Idle)
                {
                    WorkerStatus::Available
                } else if compatible
                    .iter()
                    .any(|w| w.availability == Availability::Busy)
                {
                    WorkerStatus::Busy
                } else if compatible
                    .iter()
                    .all(|w| w.availability == Availability::Offline)
                {
                    WorkerStatus::Offline
                } else {
                    WorkerStatus::Unobserved
                }
            }
        };
        let (permission, reservations) = if e.control.is_some() {
            let c = self.control_info(&self.scope, id)?;
            let due = c.active.as_ref().map(|f| f.lease.due_ms).or(next_due);
            let grants: Vec<_> = c
                .grants
                .iter()
                .filter(|(g, _)| Some(g.due_ms) == due)
                .collect();
            let permission = if grants
                .iter()
                .any(|(g, r)| !*r && g.valid_from_ms <= self.now && self.now < g.valid_until_ms)
            {
                PermissionStatus::ReferencePresent
            } else if grants
                .iter()
                .any(|(g, r)| !*r && g.valid_from_ms > self.now)
            {
                PermissionStatus::Future
            } else if grants.iter().any(|(_, r)| !*r) {
                PermissionStatus::Expired
            } else if !grants.is_empty() {
                PermissionStatus::Revoked
            } else {
                PermissionStatus::Missing
            };
            (
                permission,
                Some(ReservationView {
                    tokens: c.charged_tokens,
                    runtime_ms: c.charged_runtime_ms,
                    token_limit: c.budget.total_tokens,
                    runtime_limit_ms: c.budget.total_runtime_ms,
                }),
            )
        } else {
            (PermissionStatus::NotConfigured, None)
        };
        Ok(JobRow {
            id: id.into(),
            revision: e.job.revision,
            status,
            next_due_ms: next_due,
            timezone: e.job.timezone.clone(),
            recurring: e.job.recurring,
            context: context(&e.job),
            target,
            model,
            cost,
            permission,
            worker,
            pending,
            active,
            uncertain,
            terminal: finished,
            reservations,
            notify_local: e.job.notify_local,
            can_pause: !retired && !e.paused && (pending > 0 || coverage_pending),
            can_resume: !retired
                && e.paused
                && (pending > 0 || coverage_pending)
                && active == 0
                && !self.clock_blocked,
        })
    }
    fn check_inventory(&self, inventory: Option<&Inventory>) -> Result<(), Error> {
        if let Some(i) = inventory {
            if i.wall_ms != self.now {
                return Err(Error::Stale);
            }
            i.validate()?;
        }
        Ok(())
    }
    pub fn ui_jobs(
        &self,
        scope: &Scope,
        filter: Filter,
        after: Option<&str>,
        limit: u32,
        inventory: Option<&Inventory>,
    ) -> Result<JobList, Error> {
        self.check(scope)?;
        self.check_inventory(inventory)?;
        if after.is_some_and(|id| !id_ok(id)) {
            return Err(Error::Invalid);
        }
        let limit = page(limit)?;
        let mut rows = Vec::new();
        for id in self
            .jobs
            .keys()
            .filter(|id| after.is_none_or(|a| id.as_str() > a))
        {
            let row = self.job_row(id, inventory)?;
            let keep = match filter {
                Filter::All => true,
                Filter::Upcoming => matches!(
                    row.status,
                    JobStatus::Scheduled | JobStatus::CoveragePending
                ),
                Filter::Active => row.active > 0,
                Filter::NeedsAttention => {
                    row.uncertain > 0
                        || row.status == JobStatus::CoveragePending
                        || (row.pending > 0
                            && matches!(
                                row.worker,
                                WorkerStatus::BrokerOffline
                                    | WorkerStatus::Offline
                                    | WorkerStatus::NoCompatibleWorker
                            ))
                        || (row.pending > 0
                            && matches!(
                                row.permission,
                                PermissionStatus::Missing
                                    | PermissionStatus::Expired
                                    | PermissionStatus::Revoked
                            ))
                }
                Filter::Finished => matches!(row.status, JobStatus::Finished | JobStatus::Retired),
                Filter::Paused => row.status == JobStatus::Paused,
            };
            if keep {
                rows.push(row);
                if rows.len() > limit {
                    break;
                }
            }
        }
        let next = if rows.len() > limit {
            let _ = rows.pop();
            rows.last().map(|r| r.id.clone())
        } else {
            None
        };
        Ok(JobList {
            observed_ms: self.now,
            clock_blocked: self.clock_blocked,
            rows,
            next,
        })
    }
    pub fn ui_detail(
        &self,
        scope: &Scope,
        id: &str,
        after: Option<u64>,
        limit: u32,
        inventory: Option<&Inventory>,
    ) -> Result<JobDetail, Error> {
        self.check(scope)?;
        self.check_inventory(inventory)?;
        let limit = page(limit)?;
        let e = self.jobs.get(id).ok_or(Error::Missing)?;
        let job = self.job_row(id, inventory)?;
        let mut occurrences: Vec<_> = e
            .records
            .values()
            .filter(|r| after.is_none_or(|a| r.occurrence.due_ms > a))
            .take(limit + 1)
            .map(|r| OccurrenceRow {
                due_ms: r.occurrence.due_ms,
                latest_start_ms: r.occurrence.latest_start_ms,
                state: r.state,
                attempts: r.attempt,
                can_request_cancel: matches!(
                    r.state,
                    State::Pending | State::Claimed | State::Running
                ),
            })
            .collect();
        let next = if occurrences.len() > limit {
            let _ = occurrences.pop();
            occurrences.last().map(|r| r.due_ms)
        } else {
            None
        };
        let timeline = self.timeline(scope, id)?;
        Ok(JobDetail {
            job,
            occurrences,
            next,
            predecessor: timeline.lineage.map(|l| l.predecessor),
            successor: timeline.successor,
            coverage_until_ms: e.plan.as_ref().map(|p| p.through_ms()),
            rule: e.plan.as_ref().and_then(|p| p.rule().map(str::to_owned)),
            tzdb_version: e.plan.as_ref().map(|p| p.tzdb_version().to_owned()),
            max_tokens: e.job.max_tokens,
            max_runtime_ms: e.job.max_runtime_ms,
            missed: e.job.missed,
            expires_ms: e.job.expires_ms,
        })
    }
    /// UTC half-open calendar window; sorted by time and stable ID. A bounded
    /// prefix is retained rather than copying all occurrence records.
    pub fn ui_calendar(
        &self,
        scope: &Scope,
        from: u64,
        to: u64,
        after: Option<&CalendarCursor>,
        limit: u32,
    ) -> Result<CalendarPage, Error> {
        self.check(scope)?;
        let limit = page(limit)?;
        if from >= to || after.is_some_and(|c| c.due_ms < from || c.due_ms >= to || !id_ok(&c.job))
        {
            return Err(Error::Invalid);
        }
        let mut rows: Vec<CalendarRow> = Vec::new();
        for (id, e) in &self.jobs {
            for (&due, r) in e.records.range(from..to) {
                if after.is_some_and(|c| (due, id.as_str()) <= (c.due_ms, c.job.as_str())) {
                    continue;
                }
                let pos = rows.partition_point(|x| (x.due_ms, x.job.as_str()) < (due, id.as_str()));
                if pos <= limit {
                    rows.insert(
                        pos,
                        CalendarRow {
                            job: id.clone(),
                            due_ms: due,
                            state: r.state,
                        },
                    );
                    if rows.len() > limit + 1 {
                        let _ = rows.pop();
                    }
                }
            }
        }
        let next = if rows.len() > limit {
            let _ = rows.pop();
            rows.last().map(|r| CalendarCursor {
                due_ms: r.due_ms,
                job: r.job.clone(),
            })
        } else {
            None
        };
        Ok(CalendarPage { rows, next })
    }
    pub fn ui_review(
        &self,
        scope: &Scope,
        id: &str,
        revision: Revision,
        action: UiAction,
    ) -> Result<ActionReview, Error> {
        self.check(scope)?;
        let e = self.jobs.get(id).ok_or(Error::Missing)?;
        if revision != e.job.revision {
            return Err(Error::Stale);
        }
        let row = self.job_row(id, None)?;
        let (effect, retains) = match &action {
            UiAction::Pause if row.can_pause => (ActionEffect::StopNewClaims, row.active > 0),
            UiAction::Resume if row.can_resume => {
                (ActionEffect::AllowFutureClaimsSubjectToPolicy, false)
            }
            UiAction::RequestCancel { due_ms } => {
                match e.records.get(due_ms).ok_or(Error::Missing)?.state {
                    State::Pending => (ActionEffect::CancelPending, false),
                    State::Claimed | State::Running => {
                        (ActionEffect::RequestWorkerCancellation, true)
                    }
                    _ => return Err(Error::State),
                }
            }
            _ => return Err(Error::State),
        };
        Ok(ActionReview {
            job: id.into(),
            revision,
            action,
            effect,
            retains_active_slot: retains,
        })
    }
}

/// A notification is only a generic local presentation message, not delivery.
/// No model, account, job ID, workspace, prompt, output, path or worker identity.
/// Deduplication/delivery receipt belongs to the host, not this function.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Notice {
    Completed,
    Failed,
    Skipped,
    Expired,
    Cancelled,
    NeedsReview,
}
pub fn notice(enabled: bool, previous: State, current: State) -> Option<Notice> {
    if !enabled || previous == current || terminal(previous) {
        return None;
    }
    match current {
        State::Succeeded => Some(Notice::Completed),
        State::Failed => Some(Notice::Failed),
        State::Skipped => Some(Notice::Skipped),
        State::Expired => Some(Notice::Expired),
        State::Cancelled => Some(Notice::Cancelled),
        State::Unknown => Some(Notice::NeedsReview),
        _ => None,
    }
}
impl Notice {
    pub fn text(self) -> &'static str {
        match self {
            Self::Completed => "A scheduled task completed.",
            Self::Failed => "A scheduled task failed.",
            Self::Skipped => "A scheduled task was skipped.",
            Self::Expired => "A scheduled task expired.",
            Self::Cancelled => "A scheduled task was cancelled.",
            Self::NeedsReview => "A scheduled task needs review.",
        }
    }
}

#[cfg(feature = "scheduler-lab-calendar")]
pub mod editor;
