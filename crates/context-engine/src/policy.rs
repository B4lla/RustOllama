//! Pure local trigger policy; does not execute compaction or issue provider calls.
use crate::{Activity, Budget, Error, Hash, View};
use ai_domain::{Observation, Support};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Native,
    Manual,
    Absolute(u64),
    Percent(u8),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Authority {
    Local,
    ProviderNative,
    External(Support),
}
#[derive(Debug, Clone, Copy)]
pub struct Policy {
    pub mode: Mode,
    pub cooldown_ms: u64,
    pub min_reduction: u64,
    pub max_attempts: u32,
}
impl Policy {
    /// Percentage uses effective window, including output reservation; reject
    /// unreachable thresholds instead of silently clamping a user setting.
    pub fn threshold(self, budget: Budget) -> Result<Option<u64>, Error> {
        let limit = budget.input_limit()?;
        if self.cooldown_ms == 0 || self.min_reduction == 0 || self.max_attempts == 0 {
            return Err(Error::Invalid);
        }
        let value = match self.mode {
            Mode::Native | Mode::Manual => return Ok(None),
            Mode::Absolute(n) => n,
            Mode::Percent(p) if (1..=100).contains(&p) => {
                ((u128::from(budget.window) * u128::from(p)) / 100) as u64
            }
            Mode::Percent(_) => return Err(Error::Invalid),
        };
        if value == 0 || value > limit {
            return Err(Error::Invalid);
        }
        Ok(Some(value))
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    Ready,
    NativeOnly,
    ExternalNotIntegrated,
    Busy,
    Unknown,
    BelowThreshold,
    ManualOnly,
    Cooldown,
    Exhausted,
    AlreadyAttempted,
    Clock,
}
/// A local per-chat gate. The host owns the lease and must persist attempts
/// before effects. No automatic retries of failed or ambiguous attempts.
#[derive(Debug, Default)]
pub struct Gate {
    last: Option<(Hash, u64)>,
    attempts: u32,
}
impl Gate {
    pub fn check(
        &self,
        policy: Policy,
        authority: Authority,
        view: &View,
        activity: Activity,
        now_ms: u64,
        manual: bool,
    ) -> Result<Trigger, Error> {
        let threshold = policy.threshold(view.budget)?;
        match authority {
            Authority::ProviderNative => return Ok(Trigger::NativeOnly),
            Authority::External(_) => return Ok(Trigger::ExternalNotIntegrated),
            Authority::Local => {}
        }
        if policy.mode == Mode::Native {
            return Ok(Trigger::NativeOnly);
        }
        if activity != Activity::Idle {
            return Ok(Trigger::Busy);
        }
        let count = match &view.prompt {
            Observation::Measured { value, .. } => *value,
            _ => return Ok(Trigger::Unknown),
        };
        if self.attempts >= policy.max_attempts {
            return Ok(Trigger::Exhausted);
        }
        if let Some((previous, time)) = self.last {
            let Some(elapsed) = now_ms.checked_sub(time) else {
                return Ok(Trigger::Clock);
            };
            if previous == view.fingerprint {
                return Ok(Trigger::AlreadyAttempted);
            }
            if elapsed < policy.cooldown_ms {
                return Ok(Trigger::Cooldown);
            }
        }
        if !manual {
            match threshold {
                None => return Ok(Trigger::ManualOnly),
                Some(n) if count < n => return Ok(Trigger::BelowThreshold),
                Some(_) => {}
            }
        }
        Ok(Trigger::Ready)
    }
    /// Evaluate and reserve one attempt atomically in memory; no effect is run.
    /// A future host must persist the reservation before starting compaction.
    pub fn begin(
        &mut self,
        policy: Policy,
        authority: Authority,
        view: &View,
        activity: Activity,
        now_ms: u64,
        manual: bool,
    ) -> Result<Trigger, Error> {
        let decision = self.check(policy, authority, view, activity, now_ms, manual)?;
        if decision == Trigger::Ready {
            self.attempts = self.attempts.checked_add(1).ok_or(Error::Overflow)?;
            self.last = Some((view.fingerprint, now_ms));
        }
        Ok(decision)
    }
}
