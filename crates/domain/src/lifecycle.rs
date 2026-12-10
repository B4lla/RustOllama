//! A5/D18 daemon lifecycle policy. Pure monotonic-clock decisions only. The host
//! supplies an authoritative complete activity observation; this does not grant
//! execution, authenticate a lease, cancel tasks or start an OS service.
use std::{error::Error, fmt, time::Duration};

pub const IDLE_GRACE: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Activity {
    pub leases: u64,
    pub active_chats: u64,
    pub active_jobs: u64,
    pub terminals: u64,
    /// Monotonic deadline, including work due immediately. None means a trusted
    /// scheduler explicitly reports that no future work is scheduled.
    pub next_event: Option<Duration>,
}
impl Activity {
    fn active(self) -> bool {
        self.leases != 0 || self.active_chats != 0 || self.active_jobs != 0 || self.terminals != 0
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Sleep until an activity notification. No polling interval implied.
    WaitForChange,
    /// Wake on an activity notification or at this absolute monotonic tick.
    WakeAt(Duration),
    /// Ask the scheduler to re-evaluate due work; not permission to dispatch it.
    EventDue,
    /// Host must re-check its leases/queue and serialize shutdown with admission.
    ShutdownEligible,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClockError {
    Reversed,
    Overflow,
}
impl fmt::Display for ClockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Reversed => "monotonic lifecycle clock reversed",
            Self::Overflow => "lifecycle deadline overflow",
        })
    }
}
impl Error for ClockError {}

#[derive(Debug)]
pub struct IdlePolicy {
    grace: Duration,
    last: Option<Duration>,
    idle_since: Option<Duration>,
}
impl Default for IdlePolicy {
    fn default() -> Self {
        Self::new(IDLE_GRACE)
    }
}
impl IdlePolicy {
    /// Configurable for a test harness; the approved product target is IDLE_GRACE.
    pub fn new(grace: Duration) -> Self {
        Self {
            grace,
            last: None,
            idle_since: None,
        }
    }
    /// Observe activity on every admission/release, scheduler change and timer
    /// wake. None means incomplete inventory, not zero activity: fail closed.
    /// No state is committed for an invalid clock or unrepresentable deadline.
    pub fn observe(
        &mut self,
        now: Duration,
        activity: Option<Activity>,
    ) -> Result<Decision, ClockError> {
        if self.last.is_some_and(|last| now < last) {
            return Err(ClockError::Reversed);
        }
        let (decision, idle_since) = match activity {
            None => (Decision::WaitForChange, None),
            Some(activity) if activity.next_event.is_some() => {
                let due = activity.next_event.ok_or(ClockError::Overflow)?;
                (
                    if due <= now {
                        Decision::EventDue
                    } else {
                        Decision::WakeAt(due)
                    },
                    None,
                )
            }
            Some(activity) if activity.active() => (Decision::WaitForChange, None),
            Some(_) => {
                let since = self.idle_since.unwrap_or(now);
                let deadline = since.checked_add(self.grace).ok_or(ClockError::Overflow)?;
                (
                    if now >= deadline {
                        Decision::ShutdownEligible
                    } else {
                        Decision::WakeAt(deadline)
                    },
                    Some(since),
                )
            }
        };
        self.last = Some(now);
        self.idle_since = idle_since;
        Ok(decision)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sec(n: u64) -> Duration {
        Duration::from_secs(n)
    }
    #[test]
    fn closing_ui_does_not_cancel_or_stop_active_work() -> Result<(), ClockError> {
        let mut policy = IdlePolicy::default();
        let active = Activity {
            leases: 1,
            active_jobs: 1,
            ..Activity::default()
        };
        assert_eq!(
            policy.observe(sec(0), Some(active))?,
            Decision::WaitForChange
        );
        assert_eq!(
            policy.observe(
                sec(1),
                Some(Activity {
                    leases: 0,
                    ..active
                })
            )?,
            Decision::WaitForChange
        );
        assert_eq!(
            policy.observe(
                sec(1000),
                Some(Activity {
                    leases: 0,
                    ..active
                })
            )?,
            Decision::WaitForChange
        );
        assert_eq!(
            policy.observe(sec(1001), Some(Activity::default()))?,
            Decision::WakeAt(sec(1061))
        );
        assert_eq!(
            policy.observe(sec(1061), Some(Activity::default()))?,
            Decision::ShutdownEligible
        );
        Ok(())
    }
    #[test]
    fn scheduled_event_replaces_idle_timer_without_polling() -> Result<(), ClockError> {
        let mut policy = IdlePolicy::default();
        assert_eq!(
            policy.observe(sec(0), Some(Activity::default()))?,
            Decision::WakeAt(sec(60))
        );
        let work = Activity {
            next_event: Some(sec(600)),
            ..Activity::default()
        };
        assert_eq!(
            policy.observe(sec(59), Some(work))?,
            Decision::WakeAt(sec(600))
        );
        assert_eq!(policy.observe(sec(600), Some(work))?, Decision::EventDue);
        assert_eq!(
            policy.observe(sec(600), Some(Activity::default()))?,
            Decision::WakeAt(sec(660))
        );
        Ok(())
    }
    #[test]
    fn unknown_and_reopened_ui_reset_grace_and_clock_errors_do_not_advance_it()
    -> Result<(), ClockError> {
        let mut policy = IdlePolicy::default();
        assert_eq!(
            policy.observe(sec(0), Some(Activity::default()))?,
            Decision::WakeAt(sec(60))
        );
        assert_eq!(policy.observe(sec(59), None)?, Decision::WaitForChange);
        assert_eq!(
            policy.observe(sec(60), Some(Activity::default()))?,
            Decision::WakeAt(sec(120))
        );
        assert_eq!(
            policy.observe(sec(59), Some(Activity::default())),
            Err(ClockError::Reversed)
        );
        assert_eq!(
            policy.observe(
                sec(119),
                Some(Activity {
                    terminals: 1,
                    ..Activity::default()
                })
            )?,
            Decision::WaitForChange
        );
        assert_eq!(
            policy.observe(sec(120), Some(Activity::default()))?,
            Decision::WakeAt(sec(180))
        );
        assert_eq!(
            policy.observe(sec(180), Some(Activity::default()))?,
            Decision::ShutdownEligible
        );
        let mut overflow = IdlePolicy::default();
        assert_eq!(
            overflow.observe(Duration::MAX, Some(Activity::default())),
            Err(ClockError::Overflow)
        );
        assert_eq!(
            overflow.observe(sec(0), Some(Activity::default()))?,
            Decision::WakeAt(sec(60))
        );
        Ok(())
    }
}

/// The host must explicitly report scheduler inventory. Unknown is never empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Schedule {
    Unknown,
    Empty,
    Next(Duration),
}

/// Process-local activity, not an authorization or persisted session identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaseKind {
    Client,
    Chat,
    Job,
    Terminal,
}

/// An opaque correlation handle for an already authorized admission. A handle
/// from another gate or a released handle cannot affect live activity.
#[derive(Debug)]
pub struct ActivityLease {
    instance: std::sync::Arc<()>,
    serial: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdmissionError {
    Closed,
    Stale,
    Limit,
    Clock(ClockError),
}
impl fmt::Display for AdmissionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Closed => f.write_str("lifecycle admission closed"),
            Self::Stale => f.write_str("activity lease unavailable"),
            Self::Limit => f.write_str("activity lease limit reached"),
            Self::Clock(error) => fmt::Display::fmt(error, f),
        }
    }
}
impl Error for AdmissionError {}
impl From<ClockError> for AdmissionError {
    fn from(error: ClockError) -> Self {
        Self::Clock(error)
    }
}

// A defensive bound for this local host, not a product quota or SLA.
const MAX_ACTIVITY_LEASES: usize = 4096;

/// Single-owner lifecycle gate. Admission, release, scheduler observations and
/// the final shutdown decision must run on one serialized host (or under one
/// lock). Do not carry a ShutdownEligible observation across an unlocked gap.
/// All live activities must be represented before reporting Schedule::Empty;
/// this is not an OS lease, a product identity check or a durable scheduler.
#[derive(Debug)]
pub struct AdmissionGate {
    instance: std::sync::Arc<()>,
    leases: std::collections::BTreeMap<u64, LeaseKind>,
    next_serial: u64,
    schedule: Schedule,
    policy: IdlePolicy,
    sealed: bool,
}
impl AdmissionGate {
    pub fn new(grace: Duration) -> Self {
        Self {
            instance: std::sync::Arc::new(()),
            leases: Default::default(),
            next_serial: 0,
            schedule: Schedule::Unknown,
            policy: IdlePolicy::new(grace),
            sealed: false,
        }
    }
    fn activity(
        &self,
        schedule: Schedule,
        exclude: Option<u64>,
        include: Option<LeaseKind>,
    ) -> Option<Activity> {
        let next_event = match schedule {
            Schedule::Unknown => return None,
            Schedule::Empty => None,
            Schedule::Next(at) => Some(at),
        };
        let mut activity = Activity {
            next_event,
            ..Activity::default()
        };
        for kind in self
            .leases
            .iter()
            .filter(|(serial, _)| Some(**serial) != exclude)
            .map(|(_, kind)| *kind)
            .chain(include)
        {
            match kind {
                LeaseKind::Client => activity.leases += 1,
                LeaseKind::Chat => activity.active_chats += 1,
                LeaseKind::Job => activity.active_jobs += 1,
                LeaseKind::Terminal => activity.terminals += 1,
            }
        }
        Some(activity)
    }
    fn ensure_open(&self) -> Result<(), AdmissionError> {
        if self.sealed {
            Err(AdmissionError::Closed)
        } else {
            Ok(())
        }
    }
    /// Update the next monotonic scheduler deadline on every trusted change.
    /// Due events are retained until the scheduler reports a fresh inventory.
    pub fn set_schedule(
        &mut self,
        now: Duration,
        schedule: Schedule,
    ) -> Result<(), AdmissionError> {
        self.ensure_open()?;
        let activity = self.activity(schedule, None, None);
        self.policy.observe(now, activity)?;
        self.schedule = schedule;
        Ok(())
    }
    /// Call only after the actual operation has independently been authorized.
    /// If this wins serialization before shutdown, its activity resets grace.
    pub fn admit(
        &mut self,
        now: Duration,
        kind: LeaseKind,
    ) -> Result<ActivityLease, AdmissionError> {
        self.ensure_open()?;
        if self.leases.len() >= MAX_ACTIVITY_LEASES {
            return Err(AdmissionError::Limit);
        }
        let serial = self
            .next_serial
            .checked_add(1)
            .ok_or(AdmissionError::Limit)?;
        let activity = self.activity(self.schedule, None, Some(kind));
        self.policy.observe(now, activity)?;
        let _ = self.leases.insert(serial, kind);
        self.next_serial = serial;
        Ok(ActivityLease {
            instance: self.instance.clone(),
            serial,
        })
    }
    /// Call only after the represented activity has actually ceased. Releasing
    /// a client lease never releases a chat/job/terminal lease. Failed clock
    /// validation leaves the lease in place so the host can retry safely.
    pub fn release(&mut self, now: Duration, lease: &ActivityLease) -> Result<(), AdmissionError> {
        self.ensure_open()?;
        if !std::sync::Arc::ptr_eq(&self.instance, &lease.instance)
            || !self.leases.contains_key(&lease.serial)
        {
            return Err(AdmissionError::Stale);
        }
        let activity = self.activity(self.schedule, Some(lease.serial), None);
        self.policy.observe(now, activity)?;
        let _ = self.leases.remove(&lease.serial);
        Ok(())
    }
    /// Re-evaluate the authoritative inventory after a wake. Shutdown is
    /// irrevocably sealed in the same mutation as the final eligibility check.
    pub fn evaluate(&mut self, now: Duration) -> Result<Decision, AdmissionError> {
        if self.sealed {
            return Ok(Decision::ShutdownEligible);
        }
        let activity = self.activity(self.schedule, None, None);
        let decision = self.policy.observe(now, activity)?;
        if decision == Decision::ShutdownEligible {
            self.sealed = true;
        }
        Ok(decision)
    }
}

#[cfg(test)]
mod admission_tests {
    use super::*;
    fn sec(n: u64) -> Duration {
        Duration::from_secs(n)
    }
    #[test]
    fn closing_client_keeps_independent_work_alive() -> Result<(), AdmissionError> {
        let mut gate = AdmissionGate::new(IDLE_GRACE);
        gate.set_schedule(sec(0), Schedule::Empty)?;
        let client = gate.admit(sec(1), LeaseKind::Client)?;
        let job = gate.admit(sec(2), LeaseKind::Job)?;
        let chat = gate.admit(sec(2), LeaseKind::Chat)?;
        let terminal = gate.admit(sec(2), LeaseKind::Terminal)?;
        gate.release(sec(3), &client)?;
        gate.release(sec(4), &chat)?;
        gate.release(sec(5), &terminal)?;
        assert_eq!(gate.evaluate(sec(600))?, Decision::WaitForChange);
        gate.release(sec(601), &job)?;
        assert_eq!(gate.evaluate(sec(660))?, Decision::WakeAt(sec(661)));
        assert_eq!(gate.evaluate(sec(661))?, Decision::ShutdownEligible);
        assert!(matches!(
            gate.admit(sec(661), LeaseKind::Client),
            Err(AdmissionError::Closed)
        ));
        Ok(())
    }
    #[test]
    fn admission_winning_before_final_timer_revalidation_resets_grace() -> Result<(), AdmissionError>
    {
        let mut gate = AdmissionGate::new(IDLE_GRACE);
        gate.set_schedule(sec(0), Schedule::Empty)?;
        assert_eq!(gate.evaluate(sec(0))?, Decision::WakeAt(sec(60)));
        let lease = gate.admit(sec(60), LeaseKind::Client)?;
        assert_eq!(gate.evaluate(sec(60))?, Decision::WaitForChange);
        gate.release(sec(61), &lease)?;
        assert_eq!(gate.evaluate(sec(120))?, Decision::WakeAt(sec(121)));
        assert_eq!(gate.evaluate(sec(121))?, Decision::ShutdownEligible);
        assert!(matches!(
            gate.set_schedule(sec(121), Schedule::Next(sec(122))),
            Err(AdmissionError::Closed)
        ));
        Ok(())
    }
    #[test]
    fn unknown_and_due_schedule_cannot_be_interpreted_as_empty() -> Result<(), AdmissionError> {
        let mut gate = AdmissionGate::new(IDLE_GRACE);
        assert_eq!(gate.evaluate(sec(1000))?, Decision::WaitForChange);
        gate.set_schedule(sec(1000), Schedule::Next(sec(1100)))?;
        assert_eq!(gate.evaluate(sec(1050))?, Decision::WakeAt(sec(1100)));
        assert_eq!(gate.evaluate(sec(1100))?, Decision::EventDue);
        assert_eq!(gate.evaluate(sec(1200))?, Decision::EventDue);
        gate.set_schedule(sec(1200), Schedule::Unknown)?;
        assert_eq!(gate.evaluate(sec(1300))?, Decision::WaitForChange);
        gate.set_schedule(sec(1300), Schedule::Empty)?;
        assert_eq!(gate.evaluate(sec(1300))?, Decision::WakeAt(sec(1360)));
        Ok(())
    }
    #[test]
    fn foreign_and_duplicate_release_do_not_change_activity() -> Result<(), AdmissionError> {
        let mut a = AdmissionGate::new(IDLE_GRACE);
        let mut b = AdmissionGate::new(IDLE_GRACE);
        a.set_schedule(sec(0), Schedule::Empty)?;
        b.set_schedule(sec(0), Schedule::Empty)?;
        let first = a.admit(sec(1), LeaseKind::Client)?;
        let second = b.admit(sec(1), LeaseKind::Client)?;
        assert_eq!(a.release(sec(2), &second), Err(AdmissionError::Stale));
        assert_eq!(
            a.release(sec(0), &first),
            Err(AdmissionError::Clock(ClockError::Reversed))
        );
        assert_eq!(a.evaluate(sec(2))?, Decision::WaitForChange);
        a.release(sec(3), &first)?;
        assert_eq!(a.release(sec(4), &first), Err(AdmissionError::Stale));
        assert_eq!(a.evaluate(sec(4))?, Decision::WakeAt(sec(63)));
        assert_eq!(b.evaluate(sec(4))?, Decision::WaitForChange);
        Ok(())
    }
    #[test]
    fn limit_and_clock_failures_do_not_partially_admit() -> Result<(), AdmissionError> {
        let mut gate = AdmissionGate::new(IDLE_GRACE);
        gate.set_schedule(sec(0), Schedule::Empty)?;
        let mut leases = Vec::new();
        for _ in 0..MAX_ACTIVITY_LEASES {
            leases.push(gate.admit(sec(1), LeaseKind::Job)?);
        }
        assert!(matches!(
            gate.admit(sec(1), LeaseKind::Job),
            Err(AdmissionError::Limit)
        ));
        for lease in leases {
            gate.release(sec(2), &lease)?;
        }
        assert!(matches!(
            gate.admit(sec(1), LeaseKind::Job),
            Err(AdmissionError::Clock(ClockError::Reversed))
        ));
        assert_eq!(gate.evaluate(sec(62))?, Decision::ShutdownEligible);
        Ok(())
    }
}
