//! Versioned, non-authoritative placement preferences. A saved profile never
//! stores live calibration, reservations, credentials or runtime endpoints.
use crate::distributed::{Device, LayerRange, Node, Workload};
use crate::placement_search::{
    Budget, Candidate, DeviceCost, MAX_DEVICES, MAX_LAYERS, Policy, RemoteOverhead, RouteCost,
    SelectionError, SelectionMode, select,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;

pub const MAX_PROFILE_BYTES: usize = 64 * 1024;
pub const PROFILE_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Mode {
    Automatic,
    LocalOnly,
    Manual { ranges: Vec<LayerRange> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub version: u32,
    pub workload: Workload,
    pub coordinator: Node,
    pub allowed_devices: Vec<Device>,
    pub mode: Mode,
}

#[derive(Debug)]
pub enum ProfileError {
    Invalid,
    Version,
    Limit,
    Mismatch,
    Io(std::io::Error),
    Json(serde_json::Error),
    Selection(SelectionError),
}

impl Profile {
    pub fn validate(&self) -> Result<(), ProfileError> {
        if self.version != PROFILE_VERSION {
            return Err(ProfileError::Version);
        }
        if self.allowed_devices.is_empty()
            || self.allowed_devices.len() > MAX_DEVICES
            || self.workload.layer_count == 0
            || self.workload.layer_count as usize > MAX_LAYERS
        {
            return Err(ProfileError::Limit);
        }
        let allowed: BTreeSet<_> = self.allowed_devices.iter().copied().collect();
        if self.coordinator == 0
            || allowed.contains(&0)
            || allowed.len() != self.allowed_devices.len()
            || [
                self.workload.model,
                self.workload.runtime_revision,
                self.workload.protocol_revision,
                self.workload.configuration,
            ]
            .contains(&[0; 32])
        {
            return Err(ProfileError::Invalid);
        }
        if let Mode::Manual { ranges } = &self.mode {
            if ranges.is_empty() || ranges.len() > 3 {
                return Err(ProfileError::Limit);
            }
            let mut cursor = 0;
            let mut used = BTreeSet::new();
            for range in ranges {
                if range.start != cursor
                    || range.end <= range.start
                    || range.end > self.workload.layer_count
                    || !allowed.contains(&range.device)
                    || !used.insert(range.device)
                {
                    return Err(ProfileError::Invalid);
                }
                cursor = range.end;
            }
            if cursor != self.workload.layer_count {
                return Err(ProfileError::Invalid);
            }
        }
        Ok(())
    }

    /// The caller controls the destination path and serializes concurrent writers.
    /// Replace the file only after validation, serialization and writing succeed.
    /// This does not claim directory-level power-loss durability.
    pub fn save(&self, path: &Path) -> Result<(), ProfileError> {
        self.validate()?;
        let data = serde_json::to_vec(self).map_err(ProfileError::Json)?;
        if data.len() > MAX_PROFILE_BYTES {
            return Err(ProfileError::Limit);
        }
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(ProfileError::Io)?;
        temp.write_all(&data).map_err(ProfileError::Io)?;
        temp.as_file().sync_all().map_err(ProfileError::Io)?;
        temp.persist(path)
            .map_err(|error| ProfileError::Io(error.error))?;
        Ok(())
    }

    /// Read at most the configured bound even if the file grows during reading.
    pub fn load(path: &Path) -> Result<Self, ProfileError> {
        let file = File::open(path).map_err(ProfileError::Io)?;
        if !file.metadata().map_err(ProfileError::Io)?.is_file() {
            return Err(ProfileError::Invalid);
        }
        let mut data = Vec::new();
        file.take(MAX_PROFILE_BYTES as u64 + 1)
            .read_to_end(&mut data)
            .map_err(ProfileError::Io)?;
        if data.len() > MAX_PROFILE_BYTES {
            return Err(ProfileError::Limit);
        }
        let profile: Self = serde_json::from_slice(&data).map_err(ProfileError::Json)?;
        profile.validate()?;
        Ok(profile)
    }

    /// Resolve against freshly collected inputs. Exact workload and coordinator
    /// identity must still match; a saved preference cannot bypass live checks.
    pub fn plan(
        &self,
        workload: Workload,
        devices: &[DeviceCost],
        budgets: &[Budget],
        routes: &[RouteCost],
        remote: &[RemoteOverhead],
        policy: Policy,
    ) -> Result<Candidate, ProfileError> {
        self.validate()?;
        if self.workload != workload || self.coordinator != policy.coordinator {
            return Err(ProfileError::Mismatch);
        }
        let mode = match &self.mode {
            Mode::Automatic => SelectionMode::Automatic,
            Mode::LocalOnly => SelectionMode::LocalOnly,
            Mode::Manual { ranges } => SelectionMode::Manual(ranges),
        };
        select(
            workload,
            devices,
            budgets,
            routes,
            remote,
            policy,
            &self.allowed_devices,
            mode,
        )
        .map_err(ProfileError::Selection)
    }
}
