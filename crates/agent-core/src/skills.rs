//! F10 laboratory: exact-scope metadata catalog and explicit, hash-bound loading.
//! Host parses/validates portable SKILL.md frontmatter outside this module.
//! No file access, script execution, automatic activation, or authority changes.
#[cfg(feature = "skill-studio-lab")]
pub mod studio;
#[cfg(feature = "skill-studio-lab")]
pub mod library;
pub mod instructions;

use ai_tool_broker::Scope;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

const MAX_SKILLS: usize = 128;
const MAX_DESCRIPTION: usize = 1024;
const MAX_SOURCE: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillMode {
    Off,
    Manual,
    Auto,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activation {
    Manual,
    Suggested,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Limit,
    Collision,
    Unavailable,
    Stale,
    Integrity,
}

/// Origin is an opaque host ID, never a path that this module opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillMetadata {
    pub name: String,
    pub description: String,
    pub origin: String,
    pub source_sha256: [u8; 32],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillRef {
    scope: Scope,
    revision: u64,
    name: String,
    origin: String,
    source_sha256: [u8; 32],
}

#[derive(Debug, Clone)]
pub struct Discovery {
    pub metadata: SkillMetadata,
    pub reference: SkillRef,
    pub mode: SkillMode,
}

pub struct SkillCatalog {
    scope: Scope,
    revision: u64,
    entries: BTreeMap<String, (SkillMetadata, SkillMode)>,
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('-')
        && !name.ends_with('-')
        && !name.contains("--")
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

impl SkillCatalog {
    pub fn new(scope: Scope) -> Result<Self, Error> {
        if scope.conversation.is_none() {
            return Err(Error::Invalid);
        }
        Ok(Self {
            scope,
            revision: 0,
            entries: BTreeMap::new(),
        })
    }

    fn next_revision(&self) -> Result<u64, Error> {
        self.revision.checked_add(1).ok_or(Error::Limit)
    }

    /// Host must resolve global/project overrides explicitly. Ambiguous names
    /// revoke the catalog instead of merging instructions. Replacements reset modes.
    pub fn replace(&mut self, metadata: Vec<SkillMetadata>) -> Result<(), Error> {
        self.revision = self.next_revision()?;
        self.entries.clear();
        if metadata.len() > MAX_SKILLS {
            return Err(Error::Limit);
        }
        let mut next = BTreeMap::new();
        for item in metadata {
            if !valid_name(&item.name)
                || item.description.trim().is_empty()
                || item.description.len() > MAX_DESCRIPTION
                || item.description.chars().any(char::is_control)
                || item.origin.is_empty()
                || item.origin.len() > 128
                || !item
                    .origin
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            {
                return Err(Error::Invalid);
            }
            if next
                .insert(item.name.clone(), (item, SkillMode::Off))
                .is_some()
            {
                return Err(Error::Collision);
            }
        }
        self.entries = next;
        Ok(())
    }

    /// Trusted host only; activating a skill cannot modify broker policy.
    pub fn select(&mut self, name: &str, mode: SkillMode) -> Result<(), Error> {
        let revision = self.next_revision()?;
        let entry = self.entries.get_mut(name).ok_or(Error::Unavailable)?;
        if entry.1 != mode {
            entry.1 = mode;
            self.revision = revision;
        }
        Ok(())
    }

    /// No source bodies or assets are stored or returned by discovery.
    pub fn discover(&self) -> Vec<Discovery> {
        self.entries
            .values()
            .filter(|(_, mode)| *mode != SkillMode::Off)
            .map(|(item, mode)| Discovery {
                metadata: item.clone(),
                mode: *mode,
                reference: SkillRef {
                    scope: self.scope.clone(),
                    revision: self.revision,
                    name: item.name.clone(),
                    origin: item.origin.clone(),
                    source_sha256: item.source_sha256,
                },
            })
            .collect()
    }

    /// Source must be read only after host permission and metadata review. The
    /// returned Markdown is untrusted instruction data, not a policy or tool grant.
    /// Suggested activation is allowed only for Auto and still needs host approval
    /// of the read. No references/scripts/assets are loaded by this method.
    pub fn activate<'a>(
        &self,
        reference: &SkillRef,
        activation: Activation,
        source: &'a str,
    ) -> Result<&'a str, Error> {
        if reference.scope != self.scope {
            return Err(Error::Unavailable);
        }
        let (item, mode) = self
            .entries
            .get(&reference.name)
            .ok_or(Error::Unavailable)?;
        if *mode == SkillMode::Off
            || (*mode == SkillMode::Manual && activation == Activation::Suggested)
        {
            return Err(Error::Unavailable);
        }
        if reference.revision != self.revision
            || reference.origin != item.origin
            || reference.source_sha256 != item.source_sha256
        {
            return Err(Error::Stale);
        }
        if source.is_empty() || source.len() > MAX_SOURCE {
            return Err(Error::Limit);
        }
        let digest: [u8; 32] = Sha256::digest(source.as_bytes()).into();
        if digest != item.source_sha256 {
            return Err(Error::Integrity);
        }
        Ok(source)
    }
}
