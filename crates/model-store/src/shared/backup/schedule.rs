//! Pure due-slot decision for a local backup scheduler. No timer, secrets,
//! filesystem, network, automatic catch-up loop or implicit consent.
use crate::{Error, Result};
use serde::{Deserialize, Serialize};

const DAY: u64 = 86_400_000;
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupSchedule {
    pub enabled: bool,
    /// Host-configured minute of day UTC. No timezone/DST inference.
    pub minute_utc: u16,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum BackupDue {
    Disabled,
    NotDue { next_ms: u64 },
    AlreadyCaptured { slot_ms: u64, next_ms: u64 },
    Due { slot_ms: u64, next_ms: u64 },
}
/// Last capture must be an authenticated, verified encrypted backup from
/// the selected root, supplied by the host. One current slot only; do not
/// enqueue past days. Failure never manufactures a successful receipt.
pub fn backup_due(
    policy: BackupSchedule,
    now_ms: u64,
    last_verified_capture_ms: Option<u64>,
) -> Result<BackupDue> {
    if policy.minute_utc >= 1440 || last_verified_capture_ms.is_some_and(|t| t > now_ms) {
        return Err(Error::Stale);
    }
    if !policy.enabled {
        return Ok(BackupDue::Disabled);
    }
    let day = (now_ms / DAY) * DAY;
    let slot = day
        .checked_add(u64::from(policy.minute_utc) * 60_000)
        .ok_or(Error::Limit)?;
    if now_ms < slot {
        return Ok(BackupDue::NotDue { next_ms: slot });
    }
    let next = slot.checked_add(DAY).ok_or(Error::Limit)?;
    if last_verified_capture_ms.is_some_and(|t| t >= slot) {
        Ok(BackupDue::AlreadyCaptured {
            slot_ms: slot,
            next_ms: next,
        })
    } else {
        Ok(BackupDue::Due {
            slot_ms: slot,
            next_ms: next,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn schedule_is_current_slot_only() -> Result<()> {
        let p = BackupSchedule {
            enabled: true,
            minute_utc: 60,
        };
        let slot = 5 * DAY + 3_600_000;
        assert_eq!(
            backup_due(p, slot - 1, Some(DAY))?,
            BackupDue::NotDue { next_ms: slot }
        );
        assert_eq!(
            backup_due(p, slot, None)?,
            BackupDue::Due {
                slot_ms: slot,
                next_ms: slot + DAY
            }
        );
        assert_eq!(
            backup_due(p, slot + 1, Some(slot))?,
            BackupDue::AlreadyCaptured {
                slot_ms: slot,
                next_ms: slot + DAY
            }
        );
        assert!(backup_due(p, slot, Some(slot + 1)).is_err());
        Ok(())
    }
    #[test]
    fn disabled_and_invalid_policy() -> Result<()> {
        assert_eq!(
            backup_due(
                BackupSchedule {
                    enabled: false,
                    minute_utc: 0
                },
                0,
                None
            )?,
            BackupDue::Disabled
        );
        assert!(
            backup_due(
                BackupSchedule {
                    enabled: true,
                    minute_utc: 1440
                },
                0,
                None
            )
            .is_err()
        );
        Ok(())
    }
}
