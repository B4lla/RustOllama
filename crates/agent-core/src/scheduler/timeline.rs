//! F16 persistent calendar metadata and explicit horizon/recovery operations.
//! No timer, external effect, grant issuance, or product authorization.
use super::{Entry, Error, Job, Missed, Occurrence, Record, Scheduler, State};
use crate::Revision;
use ai_tool_broker::Scope;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LinkKind {
    Replacement,
    ManualMissed,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lineage {
    pub predecessor: String,
    pub predecessor_revision: Revision,
    pub kind: LinkKind,
}

/// Stored regardless of feature flags. A binary without calendar support
/// refuses to reconstruct a checkpoint containing this metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CalendarPlan {
    start_local: String,
    zone: String,
    rule: Option<String>,
    gap: GapChoice,
    overlap: OverlapChoice,
    tz_provider: String,
    tzdb_version: String,
    from_ms: u64,
    initial_until_ms: u64,
    through_ms: u64,
    start_window_ms: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GapChoice {
    Skip,
    Reject,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OverlapChoice {
    First,
    Last,
    Reject,
}

/// Exact immutable definition and initial window, excluding the moving cursor.
impl CalendarPlan {
    pub fn through_ms(&self) -> u64 {
        self.through_ms
    }
    pub fn initial_until_ms(&self) -> u64 {
        self.initial_until_ms
    }
    pub fn from_ms(&self) -> u64 {
        self.from_ms
    }
    pub fn start_local(&self) -> &str {
        &self.start_local
    }
    pub fn zone(&self) -> &str {
        &self.zone
    }
    pub fn rule(&self) -> Option<&str> {
        self.rule.as_deref()
    }
    pub fn tzdb_version(&self) -> &str {
        &self.tzdb_version
    }
    pub fn tz_provider(&self) -> &str {
        &self.tz_provider
    }
    pub fn start_window_ms(&self) -> u64 {
        self.start_window_ms
    }
    pub fn gap(&self) -> GapChoice {
        self.gap
    }
    pub fn overlap(&self) -> OverlapChoice {
        self.overlap
    }

    #[cfg(feature = "scheduler-lab-sqlite")]
    pub(super) fn can_extend_to(&self, next: &Self) -> bool {
        let mut expected = self.clone();
        expected.through_ms = next.through_ms;
        next.through_ms >= self.through_ms && expected == *next
    }

    /// Checkpoint reconstruction must verify the exact initial and extended
    /// occurrence set against the same embedded TZDB, not trust raw JSON.
    pub(super) fn validate(&self, job: &Job) -> Result<Vec<Occurrence>, Error> {
        #[cfg(not(feature = "scheduler-lab-calendar"))]
        {
            let _ = job;
            Err(Error::Denied)
        }
        #[cfg(feature = "scheduler-lab-calendar")]
        {
            if self.from_ms >= self.initial_until_ms
                || self.initial_until_ms > self.through_ms
                || self.through_ms > job.expires_ms
                || self.zone != job.timezone
                || self.rule.is_some() != job.recurring
                || (!job.recurring && self.initial_until_ms != self.through_ms)
                || matches!(
                    job.missed,
                    Missed::RunOnce | Missed::RunOnceWithin { grace_ms: 0 }
                )
                || (!job.recurring && job.missed != Missed::Skip)
            {
                return Err(Error::Invalid);
            }
            let initial = self.occurrences(job, self.initial_until_ms)?;
            if initial != job.occurrences {
                return Err(Error::Invalid);
            }
            let all = self.occurrences(job, self.through_ms)?;
            if !all.starts_with(&initial) {
                return Err(Error::Invalid);
            }
            Ok(all)
        }
    }

    #[cfg(feature = "scheduler-lab-calendar")]
    fn calendar(&self) -> Result<super::calendar::Calendar, Error> {
        use super::calendar::{Calendar, DstPolicy, Gap, Overlap, Rule, TZ_PROVIDER, TZDB_VERSION};
        if self.tz_provider != TZ_PROVIDER || self.tzdb_version != TZDB_VERSION {
            return Err(Error::Stale);
        }
        let rule = match &self.rule {
            Some(raw) => Rule::parse(raw).map_err(calendar_error)?,
            None => Rule::once(),
        };
        let dst = DstPolicy {
            gap: match self.gap {
                GapChoice::Skip => Gap::Skip,
                GapChoice::Reject => Gap::Reject,
            },
            overlap: match self.overlap {
                OverlapChoice::First => Overlap::First,
                OverlapChoice::Last => Overlap::Last,
                OverlapChoice::Reject => Overlap::Reject,
            },
        };
        Calendar::new(&self.start_local, &self.zone, rule, dst).map_err(calendar_error)
    }

    #[cfg(feature = "scheduler-lab-calendar")]
    fn occurrences(&self, job: &Job, to: u64) -> Result<Vec<Occurrence>, Error> {
        use super::calendar::MAX_PREVIEW;
        if to > job.expires_ms || to <= self.from_ms {
            return Err(Error::Invalid);
        }
        let preview = self
            .calendar()?
            .preview(self.from_ms, to, MAX_PREVIEW)
            .map_err(calendar_error)?;
        if preview.truncated {
            return Err(Error::Limit);
        }
        preview
            .instants
            .into_iter()
            .map(|instant| {
                let due = instant.due_ms;
                let latest = due
                    .checked_add(self.start_window_ms)
                    .ok_or(Error::Invalid)?
                    .min(job.expires_ms - 1);
                if let Missed::RunOnceWithin { grace_ms } = job.missed {
                    due.checked_add(grace_ms).ok_or(Error::Invalid)?;
                }
                Ok(Occurrence {
                    due_ms: due,
                    latest_start_ms: latest,
                })
            })
            .collect()
    }
    #[cfg(feature = "scheduler-lab-calendar")]
    fn apply(&self, job: &mut Job, missed: Missed) -> Result<(), Error> {
        if self.initial_until_ms != self.through_ms {
            return Err(Error::Invalid);
        }
        let calendar = self.calendar()?;
        calendar
            .fill_job(
                job,
                self.from_ms,
                self.initial_until_ms,
                self.start_window_ms,
                missed,
            )
            .map_err(calendar_error)?;
        self.validate(job)?;
        Ok(())
    }
}

#[cfg(feature = "scheduler-lab-calendar")]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CalendarDraft {
    pub start_local: String,
    pub zone: String,
    pub rule: Option<String>,
    pub gap: GapChoice,
    pub overlap: OverlapChoice,
    pub from_ms: u64,
    pub until_ms: u64,
    pub start_window_ms: u64,
}
#[cfg(feature = "scheduler-lab-calendar")]
impl CalendarDraft {
    fn plan(self) -> Result<CalendarPlan, Error> {
        use super::calendar::{TZ_PROVIDER, TZDB_VERSION};
        if self.from_ms >= self.until_ms {
            return Err(Error::Invalid);
        }
        let mut p = CalendarPlan {
            start_local: self.start_local,
            zone: self.zone,
            rule: self.rule,
            gap: self.gap,
            overlap: self.overlap,
            tz_provider: TZ_PROVIDER.into(),
            tzdb_version: TZDB_VERSION.into(),
            from_ms: self.from_ms,
            initial_until_ms: self.until_ms,
            through_ms: self.until_ms,
            start_window_ms: self.start_window_ms,
        };
        p.zone = p.calendar()?.zone().into();
        Ok(p)
    }
}
#[cfg(feature = "scheduler-lab-calendar")]
fn calendar_error(e: super::calendar::CalendarError) -> Error {
    use super::calendar::CalendarError::*;
    match e {
        Limit | Truncated => Error::Limit,
        _ => Error::Invalid,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimelineInfo {
    pub job: String,
    pub revision: Revision,
    pub plan: Option<CalendarPlan>,
    pub lineage: Option<Lineage>,
    pub successor: Option<String>,
    pub occurrence_count: usize,
    pub paused: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HorizonUpdate {
    pub previous_through_ms: u64,
    pub through_ms: u64,
    pub added: Vec<Occurrence>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManualRecovery {
    pub new_job: String,
    pub new_revision: Revision,
    pub due_ms: u64,
    pub latest_start_ms: u64,
    pub expires_ms: u64,
}

fn pending(o: Occurrence) -> Record {
    Record {
        occurrence: o,
        state: State::Pending,
        attempt: 0,
        retry_at: o.due_ms,
        lease: None,
        lease_until: 0,
        run_until: 0,
    }
}
impl Scheduler {
    pub(super) fn has_successor(&self, id: &str) -> bool {
        self.jobs
            .values()
            .any(|e| e.lineage.as_ref().is_some_and(|l| l.predecessor == id))
    }
    pub(super) fn ancestor_has_due(&self, id: &str, due: u64) -> bool {
        let mut current = self.jobs.get(id);
        // All links are acyclic under register/restore. Defensive bound too.
        for _ in 0..128 {
            let Some(link) = current.and_then(|e| e.lineage.as_ref()) else {
                return false;
            };
            current = self.jobs.get(&link.predecessor);
            if current.is_some_and(|e| e.records.contains_key(&due)) {
                return true;
            }
        }
        true
    }

    /// On restore verify parent revision, no forks/cycles, retirement and
    /// provenance of a manual missed run. No lineage inferred for legacy jobs.
    pub(super) fn validate_lineage(&self) -> Result<(), Error> {
        let mut parents = BTreeSet::new();
        for (id, e) in &self.jobs {
            if let Some(link) = &e.lineage {
                let parent = self.jobs.get(&link.predecessor).ok_or(Error::Invalid)?;
                if !parents.insert(link.predecessor.as_str())
                    || link.predecessor == *id
                    || parent.job.revision != link.predecessor_revision
                    || e.job.revision == parent.job.revision
                    || !parent.paused
                    || parent.control.is_some()
                    || parent
                        .records
                        .values()
                        .any(|r| r.state == State::Pending || r.state.occupies_slot())
                {
                    return Err(Error::Invalid);
                }
                if link.kind == LinkKind::ManualMissed {
                    if parent.job.recurring
                        || parent.job.missed != Missed::Skip
                        || parent
                            .lineage
                            .as_ref()
                            .is_some_and(|l| l.kind == LinkKind::ManualMissed)
                        || e.job.recurring
                        || e.job.missed != Missed::Skip
                        || e.plan.is_some()
                        || !parent.records.values().all(|r| {
                            r.attempt == 0 && matches!(r.state, State::Skipped | State::Expired)
                        })
                    {
                        return Err(Error::Invalid);
                    }
                    // Verify inherited execution configuration (not approval).
                    let mut expected = parent.job.clone();
                    expected.id = e.job.id.clone();
                    expected.revision = e.job.revision;
                    expected.occurrences = e.job.occurrences.clone();
                    expected.expires_ms = e.job.expires_ms;
                    if serde_json::to_vec(&expected).map_err(|_| Error::Invalid)?
                        != serde_json::to_vec(&e.job).map_err(|_| Error::Invalid)?
                    {
                        return Err(Error::Invalid);
                    }
                }
                // Initial replacement may reuse an immediately retired pending date.
                // Appended dates never reuse any ancestor date; the initial list
                // also must not overlap earlier (non-parent) ancestors.
                if e.records.values().any(|r| {
                    !e.job.occurrences.contains(&r.occurrence)
                        && self.ancestor_has_due(id, r.occurrence.due_ms)
                }) {
                    return Err(Error::Invalid);
                }
                if parent.lineage.is_some()
                    && e.job
                        .occurrences
                        .iter()
                        .any(|o| self.ancestor_has_due(&link.predecessor, o.due_ms))
                {
                    return Err(Error::Invalid);
                }
                let mut seen = BTreeSet::new();
                let mut node = id.as_str();
                loop {
                    if !seen.insert(node) {
                        return Err(Error::Invalid);
                    }
                    let entry = self.jobs.get(node).ok_or(Error::Invalid)?;
                    let Some(next) = &entry.lineage else {
                        break;
                    };
                    node = &next.predecessor;
                }
            }
        }
        Ok(())
    }
    pub fn timeline(&self, scope: &Scope, id: &str) -> Result<TimelineInfo, Error> {
        self.check(scope)?;
        let e = self.jobs.get(id).ok_or(Error::Missing)?;
        let successor = self
            .jobs
            .iter()
            .find(|(_, v)| v.lineage.as_ref().is_some_and(|l| l.predecessor == id))
            .map(|(k, _)| k.clone());
        Ok(TimelineInfo {
            job: id.into(),
            revision: e.job.revision,
            plan: e.plan.clone(),
            lineage: e.lineage.clone(),
            successor,
            occurrence_count: e.records.len(),
            paused: e.paused,
        })
    }
    #[cfg(feature = "scheduler-lab-calendar")]
    pub fn register_calendar(
        &mut self,
        scope: &Scope,
        mut job: Job,
        draft: CalendarDraft,
        missed: Missed,
    ) -> Result<(), Error> {
        self.check(scope)?;
        let plan = draft.plan()?;
        plan.apply(&mut job, missed)?;
        let id = job.id.clone();
        self.register(scope, job)?;
        // Register has already established the ID. No fallible work follows.
        if let Some(e) = self.jobs.get_mut(&id) {
            e.plan = Some(plan);
        }
        Ok(())
    }
    #[cfg(feature = "scheduler-lab-calendar")]
    pub fn replace_calendar(
        &mut self,
        scope: &Scope,
        old: &str,
        expected: Revision,
        mut job: Job,
        draft: CalendarDraft,
        missed: Missed,
    ) -> Result<super::ReplacementPreview, Error> {
        self.check(scope)?;
        let plan = draft.plan()?;
        plan.apply(&mut job, missed)?;
        let id = job.id.clone();
        let preview = self.replace_pending(scope, old, expected, job)?;
        if let Some(e) = self.jobs.get_mut(&id) {
            e.plan = Some(plan);
        }
        Ok(preview)
    }

    /// Explicit host-triggered append. Cursor and revision are optimistic
    /// preconditions; no dates are removed, regenerated differently, or
    /// implicitly granted. Empty segments advance coverage without inventing jobs.
    #[cfg(feature = "scheduler-lab-calendar")]
    pub fn preview_horizon(
        &self,
        scope: &Scope,
        id: &str,
        expected: Revision,
        expected_through: u64,
        through: u64,
    ) -> Result<HorizonUpdate, Error> {
        self.check(scope)?;
        if self.clock_blocked {
            return Err(Error::Clock);
        }
        if self.has_successor(id) {
            return Err(Error::State);
        }
        let e = self.jobs.get(id).ok_or(Error::Missing)?;
        if e.job.revision != expected {
            return Err(Error::Stale);
        }
        let plan = e.plan.as_ref().ok_or(Error::State)?;
        if expected_through != plan.through_ms {
            return Err(Error::Stale);
        }
        if !e.job.recurring
            || e.records.values().any(|r| r.state.occupies_slot())
            || self.now >= e.job.expires_ms
        {
            return Err(Error::State);
        }
        if through <= expected_through || through > e.job.expires_ms {
            return Err(Error::Invalid);
        }
        let all = plan.occurrences(&e.job, through)?;
        let previous: Vec<_> = e.records.values().map(|r| r.occurrence).collect();
        if !all.starts_with(&previous) || all.len() > 128 {
            return Err(Error::Invalid);
        }
        let added = all[previous.len()..].to_vec();
        if added
            .iter()
            .any(|o| o.due_ms < expected_through || self.ancestor_has_due(id, o.due_ms))
        {
            return Err(Error::Invalid);
        }
        Ok(HorizonUpdate {
            previous_through_ms: expected_through,
            through_ms: through,
            added,
        })
    }

    /// Apply only after validating the exact unchanged prefix.
    #[cfg(feature = "scheduler-lab-calendar")]
    pub fn extend_horizon(
        &mut self,
        scope: &Scope,
        id: &str,
        expected: Revision,
        expected_through: u64,
        through: u64,
    ) -> Result<HorizonUpdate, Error> {
        let update = self.preview_horizon(scope, id, expected, expected_through, through)?;
        let e = self.jobs.get_mut(id).ok_or(Error::Missing)?;
        let mut next = e.plan.clone().ok_or(Error::State)?;
        next.through_ms = through;
        for o in &update.added {
            e.records.insert(o.due_ms, pending(*o));
        }
        e.plan = Some(next);
        self.refresh();
        Ok(update)
    }

    /// A missed one-shot with NO attempt can be explicitly rescheduled once
    /// from that identity. It stays terminal; the new job is paused and needs
    /// fresh exact authorization. This is not a retry of an uncertain effect.
    pub fn recover_missed(
        &mut self,
        scope: &Scope,
        id: &str,
        expected: Revision,
        request: ManualRecovery,
    ) -> Result<Lineage, Error> {
        self.check(scope)?;
        if self.clock_blocked {
            return Err(Error::Clock);
        }
        let e = self.jobs.get(id).ok_or(Error::Missing)?;
        if e.job.revision != expected {
            return Err(Error::Stale);
        }
        if self.has_successor(id)
            || e.control.is_some()
            || e.job.recurring
            || e.job.missed != Missed::Skip
            || e.lineage
                .as_ref()
                .is_some_and(|l| l.kind == LinkKind::ManualMissed)
            || e.records.len() != 1
            || !e
                .records
                .values()
                .all(|r| r.attempt == 0 && matches!(r.state, State::Skipped | State::Expired))
        {
            return Err(Error::State);
        }
        if request.new_job == id || request.new_revision == expected || request.due_ms <= self.now {
            return Err(Error::Invalid);
        }
        if self.jobs.contains_key(&request.new_job) {
            return Err(Error::Duplicate);
        }
        if self.jobs.len() >= 128 {
            return Err(Error::Limit);
        }
        let mut job = e.job.clone();
        job.id = request.new_job;
        job.revision = request.new_revision;
        job.expires_ms = request.expires_ms;
        let occurrence = Occurrence {
            due_ms: request.due_ms,
            latest_start_ms: request.latest_start_ms,
        };
        job.occurrences = vec![occurrence];
        if !job.valid(self.now) || self.ancestor_has_due(id, occurrence.due_ms) {
            return Err(Error::Invalid);
        }
        let link = Lineage {
            predecessor: id.into(),
            predecessor_revision: expected,
            kind: LinkKind::ManualMissed,
        };
        let records = [(occurrence.due_ms, pending(occurrence))]
            .into_iter()
            .collect();
        self.jobs.get_mut(id).ok_or(Error::Missing)?.paused = true;
        self.jobs.insert(
            job.id.clone(),
            Entry {
                job,
                paused: true,
                records,
                plan: None,
                lineage: Some(link.clone()),
                control: None,
            },
        );
        Ok(link)
    }
}
