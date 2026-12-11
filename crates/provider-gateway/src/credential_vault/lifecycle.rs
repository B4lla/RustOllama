//! Local credential management projections. No secret bytes or remote
//! interface. Official provider session renewal remains F13/F14-owned.
use super::{Purpose, Slot, State};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rotation {
    Replace,
    Renew,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Health {
    Active,
    Expiring,
    Expired,
    Revoked,
    Uncertain,
    Deleted,
}

/// Local management only. Never serialize this projection to a worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub slot: Slot,
    pub health: Health,
}

impl Status {
    pub(super) fn from_state(slot: &Slot, state: State, now: u64, warning_ms: u64) -> Self {
        let health = match state {
            State::Active if now >= slot.expires_ms => Health::Expired,
            State::Active if slot.expires_ms.saturating_sub(now) <= warning_ms => Health::Expiring,
            State::Active => Health::Active,
            State::Revoked => Health::Revoked,
            State::Pending | State::Uncertain => Health::Uncertain,
            State::Deleted => Health::Deleted,
        };
        Self {
            slot: slot.clone(),
            health,
        }
    }
}

/// A replacement must have a fresh opaque locator and exactly the next
/// generation. A renewal also extends the deadline; it never edits the
/// existing record or silently reuses its secret. Native OAuth/session
/// material must be renewed by the official provider supervisor instead.
pub(super) fn valid_replacement(old: &Slot, new: &Slot, mode: Rotation, now: u64) -> bool {
    old.purpose != Purpose::NativeProvider
        && new.account == old.account
        && new.purpose == old.purpose
        && new.locator != old.locator
        && new.locator != [0; 32]
        && old.generation.checked_add(1) == Some(new.generation)
        && new.valid(now)
        && (mode != Rotation::Renew || new.expires_ms > old.expires_ms)
}
