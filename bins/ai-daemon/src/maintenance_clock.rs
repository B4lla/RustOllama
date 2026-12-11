//! Process-local clock discontinuity guard for the fixed maintenance worker.
//! No authoritative UTC source, suspend detection guarantee or product policy.
use ai_persistence::StoreError;
use std::time::{Duration, Instant};

// Defensive laboratory allowance for sampling jitter and normal clock slewing.
// Not a product SLA or a guarantee of detecting suspension on every OS.
const MAX_SKEW_MS: u128 = 2_000;

#[derive(Debug)]
pub struct ClockGuard {
    epoch: Instant,
    anchor: Option<(u64, Duration)>,
    last: Option<(u64, Duration)>,
    blocked: bool,
}

impl ClockGuard {
    pub fn new() -> Self {
        Self {
            epoch: Instant::now(),
            anchor: None,
            last: None,
            blocked: false,
        }
    }

    pub fn observe(&mut self, utc_ms: u64) -> Result<(), StoreError> {
        self.observe_at(utc_ms, self.epoch.elapsed())
    }

    fn observe_at(&mut self, utc_ms: u64, monotonic: Duration) -> Result<(), StoreError> {
        if self.blocked {
            return Err(StoreError::MaintenanceClock);
        }
        let consistent =
            [self.last, self.anchor]
                .into_iter()
                .flatten()
                .all(|(previous_utc, previous_mono)| {
                    utc_ms
                        .checked_sub(previous_utc)
                        .zip(monotonic.checked_sub(previous_mono))
                        .is_some_and(|(wall, elapsed)| {
                            u128::from(wall).abs_diff(elapsed.as_millis()) <= MAX_SKEW_MS
                        })
                });
        if !consistent {
            self.blocked = true;
            return Err(StoreError::MaintenanceClock);
        }
        self.anchor.get_or_insert((utc_ms, monotonic));
        self.last = Some((utc_ms, monotonic));
        Ok(())
    }

    /// A late wake is evidence of an unobserved gap, not proof of suspension.
    /// Use the same laboratory tolerance as the wall/monotonic comparison.
    pub fn verify_wake(&mut self, lateness: Duration) -> Result<(), StoreError> {
        if self.blocked || lateness > Duration::from_millis(MAX_SKEW_MS as u64) {
            self.blocked = true;
            return Err(StoreError::MaintenanceClock);
        }
        Ok(())
    }

    pub fn sample(&mut self) -> Result<u64, StoreError> {
        let now = match super::now_ms() {
            Ok(now) => now,
            Err(error) => {
                self.blocked = true;
                return Err(error);
            }
        };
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
    fn normal_progress_and_small_slew_are_accepted() -> Result<(), StoreError> {
        let mut clock = ClockGuard::new();
        clock.observe_at(10000, ms(0))?;
        clock.observe_at(11000, ms(1000))?;
        clock.observe_at(12001, ms(2000))?;
        clock.observe_at(12001, ms(2000))?;
        Ok(())
    }

    #[test]
    fn backward_utc_latches_even_if_clock_recovers() -> Result<(), StoreError> {
        let mut clock = ClockGuard::new();
        clock.observe_at(10000, ms(0))?;
        assert!(matches!(
            clock.observe_at(9999, ms(1)),
            Err(StoreError::MaintenanceClock)
        ));
        assert!(matches!(
            clock.observe_at(12000, ms(2000)),
            Err(StoreError::MaintenanceClock)
        ));
        Ok(())
    }

    #[test]
    fn forward_jump_or_stalled_wall_is_rejected() -> Result<(), StoreError> {
        let mut forward = ClockGuard::new();
        forward.observe_at(10000, ms(0))?;
        assert!(matches!(
            forward.observe_at(13001, ms(1000)),
            Err(StoreError::MaintenanceClock)
        ));
        let mut stalled = ClockGuard::new();
        stalled.observe_at(10000, ms(0))?;
        assert!(matches!(
            stalled.observe_at(10000, ms(2001)),
            Err(StoreError::MaintenanceClock)
        ));
        Ok(())
    }

    #[test]
    fn small_forward_steps_cannot_accumulate_past_anchor() -> Result<(), StoreError> {
        let mut clock = ClockGuard::new();
        clock.observe_at(10000, ms(0))?;
        clock.observe_at(12000, ms(1000))?;
        clock.observe_at(14000, ms(2000))?;
        assert!(matches!(
            clock.observe_at(15001, ms(3000)),
            Err(StoreError::MaintenanceClock)
        ));
        assert!(matches!(
            clock.observe_at(14000, ms(4000)),
            Err(StoreError::MaintenanceClock)
        ));
        Ok(())
    }

    #[test]
    fn slow_wall_cannot_accumulate_past_anchor() -> Result<(), StoreError> {
        let mut clock = ClockGuard::new();
        clock.observe_at(10000, ms(0))?;
        clock.observe_at(10500, ms(1000))?;
        clock.observe_at(12000, ms(4000))?;
        assert!(matches!(
            clock.observe_at(12499, ms(4500)),
            Err(StoreError::MaintenanceClock)
        ));
        Ok(())
    }

    #[test]
    fn late_wake_blocks_even_with_matching_wall_and_monotonic() -> Result<(), StoreError> {
        let mut clock = ClockGuard::new();
        clock.observe_at(10000, ms(0))?;
        clock.observe_at(20000, ms(10000))?;
        clock.verify_wake(ms(2000))?;
        assert!(matches!(
            clock.verify_wake(ms(2001)),
            Err(StoreError::MaintenanceClock)
        ));
        assert!(matches!(
            clock.observe_at(21000, ms(11000)),
            Err(StoreError::MaintenanceClock)
        ));
        assert!(matches!(
            clock.verify_wake(ms(0)),
            Err(StoreError::MaintenanceClock)
        ));
        Ok(())
    }

    #[test]
    fn reversed_monotonic_and_exact_skew_boundary() -> Result<(), StoreError> {
        let mut clock = ClockGuard::new();
        clock.observe_at(10000, ms(1000))?;
        clock.observe_at(13000, ms(2000))?;
        assert!(matches!(
            clock.observe_at(13000, ms(1999)),
            Err(StoreError::MaintenanceClock)
        ));
        Ok(())
    }
}
