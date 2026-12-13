//! Host-driven horizon maintenance. No OS timer, grant issuance, execution,
//! pruning or inferred product defaults. Pure planning plus explicit commit.
use super::timeline::HorizonUpdate;
use super::{Error, Scheduler};
use crate::Revision;
use ai_tool_broker::Scope;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenewalPolicy {
    /// Renew when coverage remaining is at most this amount.
    pub lead_ms: u64,
    /// Aim for this much coverage after the observed UTC instant.
    pub lookahead_ms: u64,
}
impl RenewalPolicy {
    fn validate(self) -> Result<(), Error> {
        if self.lead_ms == 0 || self.lookahead_ms <= self.lead_ms {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenewalCandidate {
    pub job: String,
    pub revision: Revision,
    pub previous_through_ms: u64,
    pub through_ms: u64,
    pub additions: usize,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenewalBlocked {
    Paused,
    Occupied,
    Draining,
    CapacityOrScan,
    Calendar,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenewalIssue {
    pub job: String,
    pub reason: RenewalBlocked,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenewalPlan {
    pub selected: Option<RenewalCandidate>,
    pub blocked: Vec<RenewalIssue>,
    /// Strictly future time. Blocked jobs wait for an external state/policy event.
    pub next_wall_ms: Option<u64>,
    pub more_due: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedRenewal {
    pub generation: u64,
    pub plan: RenewalPlan,
}

impl Scheduler {
    pub fn renewal_plan(&self, scope: &Scope, policy: RenewalPolicy) -> Result<RenewalPlan, Error> {
        self.check(scope)?;
        policy.validate()?;
        if self.clock_blocked {
            return Err(Error::Clock);
        }
        let mut out = RenewalPlan {
            selected: None,
            blocked: vec![],
            next_wall_ms: None,
            more_due: false,
        };
        let mut due = Vec::new();
        for (id, e) in &self.jobs {
            let Some(p) = &e.plan else {
                continue;
            };
            if !e.job.recurring
                || p.through_ms() >= e.job.expires_ms
                || self.now >= e.job.expires_ms
                || self.has_successor(id)
            {
                continue;
            }
            let reason = if self.shared.as_ref().is_some_and(|s| s.draining) {
                Some(RenewalBlocked::Draining)
            } else if e.paused {
                Some(RenewalBlocked::Paused)
            } else if e.records.values().any(|r| r.state.occupies_slot()) {
                Some(RenewalBlocked::Occupied)
            } else {
                None
            };
            if let Some(reason) = reason {
                out.blocked.push(RenewalIssue {
                    job: id.clone(),
                    reason,
                });
                continue;
            }
            let at = p.through_ms().saturating_sub(policy.lead_ms);
            if at > self.now {
                out.next_wall_ms = Some(out.next_wall_ms.map_or(at, |n| n.min(at)));
                continue;
            }
            due.push((
                p.through_ms(),
                id.as_str(),
                e.job.revision,
                e.job.expires_ms,
            ));
        }
        due.sort_unstable();
        // One successful extension per event/CAS. Failed previews do not
        // prevent another eligible job from advancing.
        for (cursor, id, revision, expires) in due {
            if out.selected.is_some() {
                out.more_due = true;
                break;
            }
            let target = self.now.saturating_add(policy.lookahead_ms).min(expires);
            match self.preview_horizon(scope, id, revision, cursor, target) {
                Ok(p) => {
                    out.selected = Some(RenewalCandidate {
                        job: id.into(),
                        revision,
                        previous_through_ms: cursor,
                        through_ms: target,
                        additions: p.added.len(),
                    })
                }
                Err(Error::Limit) => out.blocked.push(RenewalIssue {
                    job: id.into(),
                    reason: RenewalBlocked::CapacityOrScan,
                }),
                Err(_) => out.blocked.push(RenewalIssue {
                    job: id.into(),
                    reason: RenewalBlocked::Calendar,
                }),
            }
        }
        Ok(out)
    }
    /// Replan from current time/configuration before materialization. No
    /// authorization is copied to newly created occurrences.
    pub fn renew_selected(
        &mut self,
        scope: &Scope,
        policy: RenewalPolicy,
        selected: &RenewalCandidate,
    ) -> Result<HorizonUpdate, Error> {
        if self.renewal_plan(scope, policy)?.selected.as_ref() != Some(selected) {
            return Err(Error::Stale);
        }
        self.extend_horizon(
            scope,
            &selected.job,
            selected.revision,
            selected.previous_through_ms,
            selected.through_ms,
        )
    }
}
