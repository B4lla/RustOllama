//! Immutable, host-defined profile metadata. No executable resolution or
//! shell interpolation. Hashes are binding data, not proof of isolation.
use crate::Error;
use crate::tools::{ToolKind, profile_ok};
use std::collections::BTreeMap;

pub const MAX_PROFILES: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub kind: ToolKind,
    pub name: String,
    /// Digest of the canonical effective configuration, including trusted
    /// binary identity, argv, cwd/scope, policy, environment and limits.
    pub fingerprint: [u8; 32],
}

pub struct ProfileCatalog {
    entries: BTreeMap<(ToolKind, String), Profile>,
}
impl ProfileCatalog {
    pub fn new(profiles: Vec<Profile>) -> Result<Self, Error> {
        if profiles.len() > MAX_PROFILES {
            return Err(Error::Configuration);
        }
        let mut entries = BTreeMap::new();
        for profile in profiles {
            if !matches!(
                profile.kind,
                ToolKind::Command | ToolKind::GitInspect | ToolKind::GitMutation
            ) || !profile_ok(&profile.name)
                || profile.fingerprint == [0; 32]
            {
                return Err(Error::Configuration);
            }
            let key = (profile.kind, profile.name.clone());
            if entries.insert(key, profile).is_some() {
                return Err(Error::Configuration);
            }
        }
        Ok(Self { entries })
    }
    pub fn resolve(&self, kind: ToolKind, name: &str) -> Option<&Profile> {
        self.entries.get(&(kind, name.to_owned()))
    }
    pub fn iter(&self) -> impl Iterator<Item = &Profile> {
        self.entries.values()
    }
}
