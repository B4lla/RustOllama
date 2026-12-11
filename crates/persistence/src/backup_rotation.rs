//! Advisory D17 retention preview. The input describes a hypothetical complete
//! inventory; neither the JSON nor this planner can verify a backup or authorize
//! deletion. Never call a filesystem deletion operation from this module.
use serde::Deserialize;
use std::{collections::BTreeSet, error::Error, fmt};

pub const ROTATION_DAILY: usize = 7;
pub const ROTATION_WEEKLY: usize = 4;
pub const MAX_ROTATION_ENTRIES: usize = 4096;
pub const MAX_ROTATION_BYTES: usize = 1024 * 1024;
const DAY_MS: u64 = 86_400_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RotationError {
    Encoding,
    Version,
    Limit,
    InvalidId,
    Duplicate,
    Future,
}
impl fmt::Display for RotationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Encoding => "invalid rotation inventory encoding",
            Self::Version => "unsupported rotation preview version",
            Self::Limit => "rotation preview exceeds laboratory limit",
            Self::InvalidId => "invalid backup inventory identifier",
            Self::Duplicate => "duplicate backup inventory identifier",
            Self::Future => "backup completion is later than inventory observation",
        })
    }
}
impl Error for RotationError {}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    id: String,
    completed_ms: u64,
    // These are claims by the input author, never proof of encryption/health.
    claimed_verified: bool,
    protected: bool,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Inventory {
    version: u16,
    as_of_ms: u64,
    inventory_complete: bool,
    entries: Vec<Entry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RotationEntry {
    pub id: String,
    pub daily: bool,
    pub weekly: bool,
    pub protected: bool,
    pub claimed_verified: bool,
    /// A review candidate only, never a permission or a deletion command.
    pub review_candidate: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RotationPreview {
    pub daily_covered: usize,
    pub weekly_covered: usize,
    pub coverage_complete: bool,
    pub entries: Vec<RotationEntry>,
}
impl RotationPreview {
    pub const fn deletion_authorized(&self) -> bool {
        false
    }
}

// UTC day and Monday-based week, with 1970-01-01 (Thursday) at day 0.
// This calendar convention is provisional; D17 specifies counts, not timezone.
fn week(day: u64) -> u64 {
    (day + 3) / 7
}
fn slot(current: u64, previous: u64, slots: usize) -> Option<usize> {
    let age = usize::try_from(current.checked_sub(previous)?).ok()?;
    (age < slots).then_some(age)
}

/// Strict bounded fixture JSON. Unknown fields, duplicate IDs, future dates,
/// missing evidence and incomplete coverage never produce deletion authority.
/// Prefer the newest claimed-verified copy in each of the current seven UTC
/// days and four Monday-based UTC weeks. Keep the union; ties sort by ID.
/// Missing buckets or any unverified entry suppress all review candidates.
pub fn preview_lab_rotation(input: &[u8]) -> Result<RotationPreview, RotationError> {
    if input.len() > MAX_ROTATION_BYTES {
        return Err(RotationError::Limit);
    }
    let shape: serde_json::Value =
        serde_json::from_slice(input).map_err(|_| RotationError::Encoding)?;
    if !shape.is_object()
        || !shape["entries"]
            .as_array()
            .is_some_and(|entries| entries.iter().all(serde_json::Value::is_object))
    {
        return Err(RotationError::Encoding);
    }
    let mut inventory: Inventory =
        serde_json::from_slice(input).map_err(|_| RotationError::Encoding)?;
    if inventory.version != 1 {
        return Err(RotationError::Version);
    }
    if inventory.entries.len() > MAX_ROTATION_ENTRIES {
        return Err(RotationError::Limit);
    }
    let mut seen = BTreeSet::new();
    for entry in &inventory.entries {
        // Opaque ID only, not a path or a credential. Do not echo invalid input.
        if entry.id.is_empty()
            || entry.id.len() > 128
            || !entry
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(RotationError::InvalidId);
        }
        if !seen.insert(entry.id.as_str()) {
            return Err(RotationError::Duplicate);
        }
        if entry.completed_ms > inventory.as_of_ms {
            return Err(RotationError::Future);
        }
    }
    drop(seen);
    inventory.entries.sort_by(|a, b| {
        b.completed_ms
            .cmp(&a.completed_ms)
            .then_with(|| a.id.cmp(&b.id))
    });
    let current_day = inventory.as_of_ms / DAY_MS;
    let current_week = week(current_day);
    let mut days = [false; ROTATION_DAILY];
    let mut weeks = [false; ROTATION_WEEKLY];
    let all_verified = inventory.entries.iter().all(|entry| entry.claimed_verified);
    let mut entries = Vec::with_capacity(inventory.entries.len());
    for entry in inventory.entries {
        let mut daily = false;
        let mut weekly = false;
        if entry.claimed_verified {
            let day = entry.completed_ms / DAY_MS;
            if let Some(i) = slot(current_day, day, ROTATION_DAILY) {
                daily = !days[i];
                days[i] = true;
            }
            if let Some(i) = slot(current_week, week(day), ROTATION_WEEKLY) {
                weekly = !weeks[i];
                weeks[i] = true;
            }
        }
        entries.push(RotationEntry {
            id: entry.id,
            daily,
            weekly,
            protected: entry.protected,
            claimed_verified: entry.claimed_verified,
            review_candidate: false,
        });
    }
    let daily_covered = days.into_iter().filter(|covered| *covered).count();
    let weekly_covered = weeks.into_iter().filter(|covered| *covered).count();
    let coverage_complete = inventory.inventory_complete
        && all_verified
        && daily_covered == ROTATION_DAILY
        && weekly_covered == ROTATION_WEEKLY;
    if coverage_complete {
        for entry in &mut entries {
            entry.review_candidate = !entry.daily && !entry.weekly && !entry.protected;
        }
    }
    Ok(RotationPreview {
        daily_covered,
        weekly_covered,
        coverage_complete,
        entries,
    })
}
