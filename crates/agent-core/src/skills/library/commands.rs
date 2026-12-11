//! Explicit slash commands owned by the authenticated host. A command only
//! selects reviewed skill context and carries user text separately; no shell,
//! variable expansion, automatic tool call or privilege grant.
use super::{Library, Result, Selection};
use crate::skills::{Error, valid_name};
use ai_tool_broker::Scope;
#[cfg(feature = "skill-studio-storage")]
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const MAX_COMMANDS: usize = 128;
const MAX_INPUT: usize = 16 * 1024;
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "skill-studio-storage",
    derive(Serialize, Deserialize),
    serde(deny_unknown_fields)
)]
pub struct Definition {
    pub name: String,
    pub aliases: Vec<String>,
    pub description: String,
    pub skill: String,
    pub review_sha256: String,
}
#[derive(Debug, Clone)]
pub struct Invocation {
    pub command: String,
    pub selection: Selection,
    pub user_text: String,
}
pub struct Commands {
    scope: Scope,
    revision: u64,
    entries: BTreeMap<String, Definition>,
    aliases: BTreeMap<String, String>,
}
fn token(name: &str) -> bool {
    valid_name(name)
        && !matches!(
            name,
            "help" | "clear" | "exit" | "compact" | "model" | "settings"
        )
}
impl Commands {
    pub fn new(scope: Scope) -> Result<Self> {
        if scope.project.is_some() || scope.conversation.is_some() {
            return Err(Error::Invalid);
        }
        Ok(Self {
            scope,
            revision: 0,
            entries: BTreeMap::new(),
            aliases: BTreeMap::new(),
        })
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    fn check(&self, library: &Library, scope: &Scope) -> Result<()> {
        library.check_scope(scope)?;
        if self.scope.owner != scope.owner || self.scope.workspace != scope.workspace {
            return Err(Error::Unavailable);
        }
        Ok(())
    }
    fn next(&self, expected: u64) -> Result<u64> {
        if self.revision != expected {
            return Err(Error::Stale);
        }
        self.revision.checked_add(1).ok_or(Error::Limit)
    }
    /// Create or edit atomically, reserving names and aliases across all entries.
    pub fn put(&mut self, library: &Library, expected: u64, definition: Definition) -> Result<()> {
        self.check(library, &self.scope)?;
        let revision = self.next(expected)?;
        if !token(&definition.name)
            || definition.aliases.len() > 8
            || definition.description.trim().is_empty()
            || definition.description.len() > 512
            || definition.description.chars().any(char::is_control)
        {
            return Err(Error::Invalid);
        }
        let entry = library
            .entries
            .get(&definition.skill)
            .ok_or(Error::Unavailable)?;
        if entry.review.review_sha256 != definition.review_sha256 {
            return Err(Error::Stale);
        }
        if !self.entries.contains_key(&definition.name) && self.entries.len() >= MAX_COMMANDS {
            return Err(Error::Limit);
        }
        let mut names = BTreeSet::new();
        names.insert(definition.name.as_str());
        for alias in &definition.aliases {
            if !token(alias) {
                return Err(Error::Invalid);
            }
            if !names.insert(alias.as_str()) {
                return Err(Error::Collision);
            }
        }
        for name in names {
            if self.entries.contains_key(name) && name != definition.name
                || self
                    .aliases
                    .get(name)
                    .is_some_and(|owner| owner != &definition.name)
            {
                return Err(Error::Collision);
            }
        }
        self.aliases.retain(|_, owner| owner != &definition.name);
        for alias in &definition.aliases {
            self.aliases.insert(alias.clone(), definition.name.clone());
        }
        self.entries.insert(definition.name.clone(), definition);
        self.revision = revision;
        Ok(())
    }
    pub fn remove(&mut self, expected: u64, name: &str) -> Result<()> {
        let revision = self.next(expected)?;
        if self.entries.remove(name).is_none() {
            return Err(Error::Unavailable);
        }
        self.aliases.retain(|_, owner| owner != name);
        self.revision = revision;
        Ok(())
    }

    #[cfg(feature = "skill-studio-storage")]
    pub(super) fn definitions(&self) -> impl Iterator<Item = &Definition> {
        self.entries.values()
    }
    /// Remove links on edit/delete, including identical re-import after delete.
    #[cfg(feature = "skill-studio-storage")]
    pub(super) fn revoke_skill(&mut self, skill: &str) -> Result<()> {
        if !self.entries.values().any(|d| d.skill == skill) {
            return Ok(());
        }
        let revision = self.next(self.revision)?;
        self.entries.retain(|_, d| d.skill != skill);
        self.aliases
            .retain(|_, name| self.entries.contains_key(name));
        self.revision = revision;
        Ok(())
    }
    #[cfg(feature = "skill-studio-storage")]
    pub(super) fn restore_definitions(
        scope: Scope,
        library: &Library,
        revision: u64,
        definitions: Vec<Definition>,
    ) -> Result<Self> {
        if definitions.len() > MAX_COMMANDS || revision < definitions.len() as u64 {
            return Err(Error::Invalid);
        }
        let mut commands = Self::new(scope)?;
        for definition in definitions {
            if commands.entries.contains_key(&definition.name) {
                return Err(Error::Collision);
            }
            commands.put(library, commands.revision, definition)?;
        }
        commands.revision = revision;
        Ok(commands)
    }
    /// Only commands whose exact reviewed skill is currently enabled.
    pub fn available<'a>(
        &'a self,
        library: &Library,
        scope: &Scope,
    ) -> Result<Vec<&'a Definition>> {
        self.check(library, scope)?;
        let selected = library.discover(scope)?;
        Ok(self
            .entries
            .values()
            .filter(|d| {
                selected.iter().any(|(review, _)| {
                    review.header.name == d.skill && review.review_sha256 == d.review_sha256
                })
            })
            .collect())
    }
    /// Called only on explicit user submission, never on generated model text.
    /// The remainder is literal user text, not an executable argument string.
    pub fn invoke(&self, library: &Library, scope: &Scope, input: &str) -> Result<Invocation> {
        self.check(library, scope)?;
        if input.len() > MAX_INPUT
            || input
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
        {
            return Err(Error::Invalid);
        }
        let raw = input.strip_prefix('/').ok_or(Error::Invalid)?;
        let end = raw.find(char::is_whitespace).unwrap_or(raw.len());
        let name = &raw[..end];
        if !token(name) {
            return Err(Error::Invalid);
        }
        let canonical = self.aliases.get(name).map(String::as_str).unwrap_or(name);
        let definition = self.entries.get(canonical).ok_or(Error::Unavailable)?;
        let (review, selection) = library
            .discover(scope)?
            .into_iter()
            .find(|(review, _)| review.header.name == definition.skill)
            .ok_or(Error::Unavailable)?;
        if review.review_sha256 != definition.review_sha256 {
            return Err(Error::Stale);
        }
        Ok(Invocation {
            command: canonical.into(),
            selection,
            user_text: raw[end..].trim_start().into(),
        })
    }
}
