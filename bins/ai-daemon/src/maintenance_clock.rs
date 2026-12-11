//! Process-local clock discontinuity guard for daemon startup and fixed maintenance.
//! No authoritative UTC source, suspend detection guarantee or product policy.
use ai_persistence::{Instance, RecoveryReport, StoreError};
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
    #[cfg(any(target_os = "linux", windows))]
    boot: BootGuard,
    #[cfg(windows)]
    awake_epoch: suspend_time::SuspendUnawareInstant,
    #[cfg(windows)]
    awake_last: suspend_time::SuspendUnawareInstant,
}

impl ClockGuard {
    pub fn new() -> Self {
        // Capture the inclusive epoch first. A suspension between the
        // epoch reads must not disappear into the initial relative sample.
        let epoch = Instant::now();
        #[cfg(windows)]
        let awake = suspend_time::SuspendUnawareInstant::now();
        Self {
            epoch,
            anchor: None,
            last: None,
            blocked: false,
            #[cfg(target_os = "linux")]
            boot: BootGuard::default(),
            #[cfg(windows)]
            boot: BootGuard::relative(),
            #[cfg(windows)]
            awake_epoch: awake,
            #[cfg(windows)]
            awake_last: awake,
        }
    }

    pub fn observe(&mut self, utc_ms: u64) -> Result<(), StoreError> {
        let monotonic = self.epoch.elapsed();
        #[cfg(target_os = "linux")]
        {
            if self.blocked {
                return Err(StoreError::MaintenanceClock);
            }
            let boot = read_boot_time().and_then(|boot| self.boot.observe(boot, monotonic));
            if let Err(error) = boot {
                self.blocked = true;
                return Err(error);
            }
        }
        #[cfg(windows)]
        {
            if self.blocked {
                return Err(StoreError::MaintenanceClock);
            }
            // QPC (std Instant) includes sleep on Windows. The unbiased
            // interrupt clock excludes it. Check ordering before subtraction,
            // since the wrapper saturates reversed subtraction to zero.
            let awake = suspend_time::SuspendUnawareInstant::now();
            let checked = if awake < self.awake_last || awake < self.awake_epoch {
                Err(StoreError::MaintenanceClock)
            } else {
                self.boot.observe(monotonic, awake - self.awake_epoch)
            };
            if let Err(error) = checked {
                self.blocked = true;
                return Err(error);
            }
            self.awake_last = awake;
        }
        self.observe_at(utc_ms, monotonic)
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

/// Shared one-shot startup gate for foreground daemon, diagnostic IPC,
/// supervised worker and explicit manual maintenance. A recovery commit is
/// not readiness: the clock and combined durable floor are checked again.
/// No admission after a failed or repeated attempt, no external authority.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StartupPhase {
    Fresh,
    Attempted,
    Recovered,
    Ready,
    Blocked,
}

pub(crate) struct StartupRecovery {
    clock: ClockGuard,
    phase: StartupPhase,
}

impl StartupRecovery {
    pub(crate) fn begin() -> Self {
        let mut clock = ClockGuard::new();
        // An invalid initial sample must not prevent classification of old
        // claims. The guard remains latched; admission will be denied.
        let _ = clock.sample();
        Self {
            clock,
            phase: StartupPhase::Fresh,
        }
    }

    pub(crate) async fn recover(
        &mut self,
        db: &mut Instance,
    ) -> Result<RecoveryReport, StoreError> {
        if self.phase != StartupPhase::Fresh {
            return Err(StoreError::JobTransition);
        }
        self.phase = StartupPhase::Attempted;
        let result = db
            .recover_interrupted_guarded(|| self.clock.sample())
            .await?;
        if result.clock_blocked {
            self.phase = StartupPhase::Blocked;
            eprintln!(
                "startup recovery completed; clock blocked; recovered={} unknown_maintenance_jobs={}",
                result.report.interrupted, result.report.unknown_maintenance_jobs
            );
            return Err(StoreError::MaintenanceClock);
        }
        self.phase = StartupPhase::Recovered;
        Ok(result.report)
    }

    pub(crate) async fn admit(&mut self, db: &Instance) -> Result<(), StoreError> {
        if self.phase != StartupPhase::Recovered {
            return Err(StoreError::JobTransition);
        }
        self.phase = StartupPhase::Blocked;
        db.verify_recovery_clock(|| self.clock.sample()).await?;
        self.clock.sample()?;
        self.phase = StartupPhase::Ready;
        Ok(())
    }

    pub(crate) fn clock(&mut self) -> Result<&mut ClockGuard, StoreError> {
        if self.phase != StartupPhase::Ready {
            return Err(StoreError::JobTransition);
        }
        Ok(&mut self.clock)
    }

    pub(crate) fn admitted(&self) -> bool {
        self.phase == StartupPhase::Ready
    }
}

// Linux /proc/uptime includes suspension, unlike CLOCK_MONOTONIC. Comparing
// these two clocks gives a third independent signal without unsafe FFI or a
// background polling thread. A missing/malformed source fails closed on Linux.
#[cfg(any(target_os = "linux", windows, test))]
#[derive(Debug, Default)]
struct BootGuard {
    first: Option<(Duration, Duration)>,
    last: Option<(Duration, Duration)>,
}

#[cfg(any(target_os = "linux", windows, test))]
impl BootGuard {
    // Windows samples are relative to two captured epochs, unlike the
    // absolute Linux boot counter. Seed zero so the first sample is checked.
    #[cfg(any(windows, test))]
    fn relative() -> Self {
        Self {
            first: Some((Duration::ZERO, Duration::ZERO)),
            last: Some((Duration::ZERO, Duration::ZERO)),
        }
    }

    fn observe(&mut self, boot: Duration, mono: Duration) -> Result<(), StoreError> {
        for (prior_boot, prior_mono) in [self.first, self.last].into_iter().flatten() {
            let boot_delta = boot
                .checked_sub(prior_boot)
                .ok_or(StoreError::MaintenanceClock)?;
            let mono_delta = mono
                .checked_sub(prior_mono)
                .ok_or(StoreError::MaintenanceClock)?;
            if boot_delta.as_millis().abs_diff(mono_delta.as_millis()) > MAX_SKEW_MS {
                return Err(StoreError::MaintenanceClock);
            }
        }
        self.first.get_or_insert((boot, mono));
        self.last = Some((boot, mono));
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn parse_boot_time(text: &str) -> Result<Duration, StoreError> {
    let invalid = || StoreError::MaintenanceClock;
    let field = text.split_ascii_whitespace().next().ok_or_else(invalid)?;
    let (seconds, fraction) = field.split_once('.').ok_or_else(invalid)?;
    if seconds.is_empty()
        || fraction.len() != 2
        || !seconds.bytes().all(|b| b.is_ascii_digit())
        || !fraction.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(invalid());
    }
    let seconds: u64 = seconds.parse().map_err(|_| invalid())?;
    let centis: u32 = fraction.parse().map_err(|_| invalid())?;
    Ok(Duration::new(seconds, centis * 10_000_000))
}

#[cfg(target_os = "linux")]
fn read_boot_time() -> Result<Duration, StoreError> {
    use std::io::Read;
    let mut text = String::new();
    std::fs::File::open("/proc/uptime")
        .map_err(|_| StoreError::MaintenanceClock)?
        .take(128)
        .read_to_string(&mut text)
        .map_err(|_| StoreError::MaintenanceClock)?;
    parse_boot_time(&text)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn boot_clock_parser_is_integer_and_rejects_malformed_input() -> Result<(), StoreError> {
        assert_eq!(parse_boot_time("123.45 88.00\n")?, ms(123450));
        assert_eq!(parse_boot_time("0.00 0.00")?, ms(0));
        for value in [
            "",
            "-1.00 0.00",
            "1.2",
            "1.234",
            "NaN",
            "18446744073709551616.00",
            "1.xx",
        ] {
            assert!(parse_boot_time(value).is_err());
        }
        Ok(())
    }

    #[test]
    fn boot_clock_detects_suspend_and_cumulative_discontinuity() -> Result<(), StoreError> {
        let mut boot = BootGuard::default();
        boot.observe(ms(100000), ms(0))?;
        boot.observe(ms(102000), ms(1000))?;
        boot.observe(ms(104000), ms(2000))?;
        assert!(boot.observe(ms(105001), ms(3000)).is_err());
        let mut suspended = BootGuard::default();
        suspended.observe(ms(100000), ms(0))?;
        assert!(suspended.observe(ms(110000), ms(1000)).is_err());
        let mut reversed = BootGuard::default();
        reversed.observe(ms(100000), ms(1000))?;
        assert!(reversed.observe(ms(99999), ms(1001)).is_err());
        Ok(())
    }

    #[test]
    fn paired_clock_detects_sleep_with_both_clock_directions() -> Result<(), StoreError> {
        // Linux: boot advances while Instant pauses. Windows: Instant
        // advances while the unbiased interrupt clock pauses.
        for (elapsed_including, elapsed_awake) in [(10000, 1000), (1000, 10000)] {
            let mut pair = BootGuard::default();
            pair.observe(ms(0), ms(0))?;
            pair.observe(ms(1000), ms(1000))?;
            assert!(matches!(
                pair.observe(ms(elapsed_including + 1000), ms(elapsed_awake + 1000)),
                Err(StoreError::MaintenanceClock)
            ));
        }
        Ok(())
    }

    #[test]
    fn relative_clock_checks_first_sample_and_exact_tolerance() -> Result<(), StoreError> {
        let mut pair = BootGuard::relative();
        pair.observe(ms(3000), ms(1000))?;
        assert!(matches!(
            pair.observe(ms(3001), ms(1000)),
            Err(StoreError::MaintenanceClock)
        ));
        let mut suspended = BootGuard::relative();
        assert!(matches!(
            suspended.observe(ms(10000), ms(1000)),
            Err(StoreError::MaintenanceClock)
        ));
        let mut reversed = BootGuard::relative();
        assert!(matches!(
            reversed.observe(ms(1000), ms(10000)),
            Err(StoreError::MaintenanceClock)
        ));
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn windows_native_clock_can_be_sampled() -> Result<(), StoreError> {
        let mut clock = ClockGuard::new();
        clock.sample()?;
        clock.sample()?;
        Ok(())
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

#[cfg(test)]
mod startup_tests {
    use super::*;
    use std::error::Error;

    fn private_dir() -> std::io::Result<tempfile::TempDir> {
        let dir = tempfile::tempdir()?;
        #[cfg(unix)]
        {
            use std::{fs, os::unix::fs::PermissionsExt};
            fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
        }
        Ok(dir)
    }

    #[tokio::test]
    async fn gate_requires_recovery_before_admission_and_clock_access() -> Result<(), Box<dyn Error>>
    {
        let dir = private_dir()?;
        let mut db = Instance::initialize(dir.path()).await?;
        let mut startup = StartupRecovery::begin();
        assert!(matches!(
            startup.admit(&db).await,
            Err(StoreError::JobTransition)
        ));
        assert!(startup.clock().is_err());
        startup.recover(&mut db).await?;
        assert!(startup.clock().is_err());
        startup.admit(&db).await?;
        assert!(startup.admitted());
        startup.clock()?.sample()?;
        assert!(startup.admit(&db).await.is_err());
        assert!(startup.recover(&mut db).await.is_err());
        db.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn gate_blocks_if_floor_changes_after_recovery() -> Result<(), Box<dyn Error>> {
        let dir = private_dir()?;
        let mut db = Instance::initialize(dir.path()).await?;
        let mut startup = StartupRecovery::begin();
        startup.recover(&mut db).await?;
        db.queue_check_job(&ai_domain::JobId::parse("future")?, i64::MAX as u64)
            .await?;
        assert!(matches!(
            startup.admit(&db).await,
            Err(StoreError::MaintenanceClock)
        ));
        assert!(!startup.admitted());
        assert!(startup.clock().is_err());
        assert!(startup.admit(&db).await.is_err());
        assert!(startup.recover(&mut db).await.is_err());
        db.close().await;
        Ok(())
    }
}
