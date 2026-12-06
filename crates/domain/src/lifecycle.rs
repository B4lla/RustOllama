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
pub enum ClockError { Reversed, Overflow }
impl fmt::Display for ClockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self { Self::Reversed => "monotonic lifecycle clock reversed", Self::Overflow => "lifecycle deadline overflow" })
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
    fn default() -> Self { Self::new(IDLE_GRACE) }
}
impl IdlePolicy {
    /// Configurable for a test harness; the approved product target is IDLE_GRACE.
    pub fn new(grace: Duration) -> Self { Self { grace, last: None, idle_since: None } }
    /// Observe activity on every admission/release, scheduler change and timer
    /// wake. None means incomplete inventory, not zero activity: fail closed.
    /// No state is committed for an invalid clock or unrepresentable deadline.
    pub fn observe(&mut self, now: Duration, activity: Option<Activity>) -> Result<Decision, ClockError> {
        if self.last.is_some_and(|last| now < last) { return Err(ClockError::Reversed); }
        let (decision, idle_since) = match activity {
            None => (Decision::WaitForChange, None),
            Some(activity) if activity.next_event.is_some() => {
                let due = activity.next_event.ok_or(ClockError::Overflow)?;
                (if due <= now { Decision::EventDue } else { Decision::WakeAt(due) }, None)
            }
            Some(activity) if activity.active() => (Decision::WaitForChange, None),
            Some(_) => {
                let since = self.idle_since.unwrap_or(now);
                let deadline = since.checked_add(self.grace).ok_or(ClockError::Overflow)?;
                (if now >= deadline { Decision::ShutdownEligible } else { Decision::WakeAt(deadline) }, Some(since))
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
    fn sec(n: u64) -> Duration { Duration::from_secs(n) }
    #[test]
    fn closing_ui_does_not_cancel_or_stop_active_work() -> Result<(), ClockError> {
        let mut policy = IdlePolicy::default();
        let active = Activity { leases: 1, active_jobs: 1, ..Activity::default() };
        assert_eq!(policy.observe(sec(0), Some(active))?, Decision::WaitForChange);
        assert_eq!(policy.observe(sec(1), Some(Activity { leases: 0, ..active }))?, Decision::WaitForChange);
        assert_eq!(policy.observe(sec(1000), Some(Activity { leases: 0, ..active }))?, Decision::WaitForChange);
        assert_eq!(policy.observe(sec(1001), Some(Activity::default()))?, Decision::WakeAt(sec(1061)));
        assert_eq!(policy.observe(sec(1061), Some(Activity::default()))?, Decision::ShutdownEligible);
        Ok(())
    }
    #[test]
    fn scheduled_event_replaces_idle_timer_without_polling() -> Result<(), ClockError> {
        let mut policy = IdlePolicy::default();
        assert_eq!(policy.observe(sec(0), Some(Activity::default()))?, Decision::WakeAt(sec(60)));
        let work = Activity { next_event: Some(sec(600)), ..Activity::default() };
        assert_eq!(policy.observe(sec(59), Some(work))?, Decision::WakeAt(sec(600)));
        assert_eq!(policy.observe(sec(600), Some(work))?, Decision::EventDue);
        assert_eq!(policy.observe(sec(600), Some(Activity::default()))?, Decision::WakeAt(sec(660)));
        Ok(())
    }
    #[test]
    fn unknown_and_reopened_ui_reset_grace_and_clock_errors_do_not_advance_it() -> Result<(), ClockError> {
        let mut policy = IdlePolicy::default();
        assert_eq!(policy.observe(sec(0), Some(Activity::default()))?, Decision::WakeAt(sec(60)));
        assert_eq!(policy.observe(sec(59), None)?, Decision::WaitForChange);
        assert_eq!(policy.observe(sec(60), Some(Activity::default()))?, Decision::WakeAt(sec(120)));
        assert_eq!(policy.observe(sec(59), Some(Activity::default())), Err(ClockError::Reversed));
        assert_eq!(policy.observe(sec(119), Some(Activity { terminals: 1, ..Activity::default() }))?, Decision::WaitForChange);
        assert_eq!(policy.observe(sec(120), Some(Activity::default()))?, Decision::WakeAt(sec(180)));
        assert_eq!(policy.observe(sec(180), Some(Activity::default()))?, Decision::ShutdownEligible);
        let mut overflow = IdlePolicy::default();
        assert_eq!(overflow.observe(Duration::MAX, Some(Activity::default())), Err(ClockError::Overflow));
        assert_eq!(overflow.observe(sec(0), Some(Activity::default()))?, Decision::WakeAt(sec(60)));
        Ok(())
    }
}
