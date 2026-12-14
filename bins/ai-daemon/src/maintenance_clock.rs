//! Process-local observation for the fixed maintenance check.
//! Not an authoritative UTC source or a guarantee of suspend detection.
use ai_persistence::StoreError;
use std::time::{Duration, Instant};

// Defensive lab allowance for normal slewing and sampling jitter.
const MAX_SKEW_MS: u128 = 2_000;

#[derive(Clone, Copy, Debug)]
struct Sample {
    utc_ms: u64,
    elapsed: Duration,
}

impl Sample {
    fn follows(self, earlier: Self) -> bool {
        self.utc_ms
            .checked_sub(earlier.utc_ms)
            .zip(self.elapsed.checked_sub(earlier.elapsed))
            .is_some_and(|(wall, mono)| u128::from(wall).abs_diff(mono.as_millis()) <= MAX_SKEW_MS)
    }
}

#[derive(Debug)]
pub(crate) struct ClockGuard {
    epoch: Instant,
    observations: Option<(Sample, Sample)>,
    blocked: bool,
}

impl ClockGuard {
    pub(crate) fn new() -> Self {
        Self {
            epoch: Instant::now(),
            observations: None,
            blocked: false,
        }
    }

    pub(crate) fn observe(&mut self, utc_ms: u64) -> Result<(), StoreError> {
        self.observe_at(utc_ms, self.epoch.elapsed())
    }

    fn observe_at(&mut self, utc_ms: u64, elapsed: Duration) -> Result<(), StoreError> {
        if self.blocked {
            return Err(StoreError::MaintenanceClock);
        }
        let current = Sample { utc_ms, elapsed };
        let (origin, previous) = self.observations.unwrap_or((current, current));
        // Compare both: the previous sample catches backward steps; the
        // origin prevents several sub-threshold shifts from adding up unseen.
        if !current.follows(origin) || !current.follows(previous) {
            self.blocked = true;
            return Err(StoreError::MaintenanceClock);
        }
        self.observations = Some((origin, current));
        Ok(())
    }

    pub(crate) fn sample(&mut self) -> Result<u64, StoreError> {
        let now = super::now_ms().map_err(|_| {
            self.blocked = true;
            StoreError::MaintenanceClock
        })?;
        self.observe(now)?;
        Ok(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    #[test]
    fn small_slew_and_exact_skew_limit_are_accepted() -> Result<(), StoreError> {
        let mut clock = ClockGuard::new();
        clock.observe_at(10_000, ms(0))?;
        clock.observe_at(11_001, ms(1_000))?;
        clock.observe_at(14_000, ms(2_000))?;
        clock.observe_at(14_000, ms(2_000))?;
        Ok(())
    }

    #[test]
    fn backward_utc_latches_even_if_clock_recovers() -> Result<(), StoreError> {
        let mut clock = ClockGuard::new();
        clock.observe_at(10_000, ms(0))?;
        assert!(matches!(
            clock.observe_at(9_999, ms(1)),
            Err(StoreError::MaintenanceClock)
        ));
        assert!(matches!(
            clock.observe_at(12_000, ms(2_000)),
            Err(StoreError::MaintenanceClock)
        ));
        Ok(())
    }

    #[test]
    fn forward_jump_or_stalled_wall_is_rejected() -> Result<(), StoreError> {
        let mut clock = ClockGuard::new();
        clock.observe_at(10_000, ms(0))?;
        assert!(matches!(
            clock.observe_at(13_001, ms(1_000)),
            Err(StoreError::MaintenanceClock)
        ));
        let mut stalled = ClockGuard::new();
        stalled.observe_at(10_000, ms(0))?;
        assert!(matches!(
            stalled.observe_at(10_000, ms(2_001)),
            Err(StoreError::MaintenanceClock)
        ));
        Ok(())
    }

    #[test]
    fn reversed_monotonic_is_rejected() -> Result<(), StoreError> {
        let mut clock = ClockGuard::new();
        clock.observe_at(10_000, ms(1_000))?;
        assert!(matches!(
            clock.observe_at(10_001, ms(999)),
            Err(StoreError::MaintenanceClock)
        ));
        Ok(())
    }

    #[test]
    fn sub_threshold_steps_cannot_accumulate() -> Result<(), StoreError> {
        let mut clock = ClockGuard::new();
        clock.observe_at(10_000, ms(0))?;
        clock.observe_at(12_000, ms(1_000))?;
        clock.observe_at(14_000, ms(2_000))?;
        assert!(matches!(
            clock.observe_at(15_001, ms(3_000)),
            Err(StoreError::MaintenanceClock)
        ));
        Ok(())
    }
}
