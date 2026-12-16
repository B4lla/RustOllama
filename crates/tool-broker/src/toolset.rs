//! F10 laboratory: metadata-only discovery and a revocable exposure gate.
//! No transport, credential access, schema interpreter, or invocation adapter.
use crate::{Action, Scope};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicU64, Ordering},
};

// Process-local incarnation, never a durable identity or credential.
static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(1);

const MAX_ENTRIES: usize = 256;
const MAX_DESCRIPTION: usize = 512;
const MAX_SCHEMA: usize = 64 * 1024;
const MAX_RESULTS: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ToolKey {
    pub connector: String,
    pub account: String,
    pub name: String,
    pub version: String,
}

fn valid_part(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        && value != "."
        && value != ".."
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolExposureMode {
    Off,
    OnDemand,
    AlwaysExposed,
}

/// Supplied and reviewed by the trusted host; server text remains untrusted data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolDescriptor {
    pub key: ToolKey,
    pub description: String,
    pub schema_sha256: [u8; 32],
    pub action: Action,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Duplicate,
    Limit,
    Unavailable,
    Stale,
    Clock,
    Integrity,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Handle {
    scope: Scope,
    instance: u64,
    revision: u64,
    key: ToolKey,
    schema_sha256: [u8; 32],
    action: Action,
}

#[derive(Debug, Clone)]
pub struct Candidate {
    pub handle: Handle,
    pub descriptor: ToolDescriptor,
    pub mode: ToolExposureMode,
}

/// One exact conversation. Host must enforce upper-scope grants before selecting
/// a mode, supply a monotonic clock, and invalidate on disconnect/permission change.
/// No entry is exposed by discovery alone; all replacements reset selections.
pub struct ToolRegistry {
    scope: Scope,
    instance: u64,
    revision: u64,
    observed_ms: u64,
    expires_ms: u64,
    entries: BTreeMap<ToolKey, (ToolDescriptor, ToolExposureMode)>,
}

impl ToolRegistry {
    pub fn new(scope: Scope) -> Result<Self, Error> {
        if scope.conversation.is_none() {
            return Err(Error::Invalid);
        }
        let instance = NEXT_INSTANCE
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| Error::Limit)?;
        Ok(Self {
            scope,
            instance,
            revision: 0,
            observed_ms: 0,
            expires_ms: 0,
            entries: BTreeMap::new(),
        })
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub(crate) fn scope(&self) -> &Scope {
        &self.scope
    }
    pub(crate) fn instance(&self) -> u64 {
        self.instance
    }
    pub(crate) fn expires_ms(&self) -> u64 {
        self.expires_ms
    }

    fn next_revision(&self) -> Result<u64, Error> {
        self.revision.checked_add(1).ok_or(Error::Limit)
    }

    fn observe(&mut self, now_ms: u64) -> Result<(), Error> {
        if now_ms < self.observed_ms {
            return Err(Error::Clock);
        }
        self.observed_ms = now_ms;
        Ok(())
    }

    fn fresh(&mut self, now_ms: u64) -> Result<(), Error> {
        self.observe(now_ms)?;
        if now_ms >= self.expires_ms {
            return Err(Error::Unavailable);
        }
        Ok(())
    }

    /// A refresh attempt revokes the old catalog even on invalid input.
    /// No partial replacement and no stale-cache fallback.
    pub fn replace(
        &mut self,
        descriptors: Vec<ToolDescriptor>,
        now_ms: u64,
        expires_ms: u64,
    ) -> Result<(), Error> {
        self.disconnect()?;
        self.observe(now_ms)?;
        if expires_ms <= now_ms {
            return Err(Error::Invalid);
        }
        if descriptors.len() > MAX_ENTRIES {
            return Err(Error::Limit);
        }
        let mut next = BTreeMap::new();
        for item in descriptors {
            let key = &item.key;
            if ![&key.connector, &key.account, &key.name, &key.version]
                .iter()
                .all(|part| valid_part(part))
                || item.description.trim().is_empty()
                || item.description.len() > MAX_DESCRIPTION
                || item.description.chars().any(char::is_control)
            {
                return Err(Error::Invalid);
            }
            if next
                .insert(item.key.clone(), (item, ToolExposureMode::Off))
                .is_some()
            {
                return Err(Error::Duplicate);
            }
        }
        self.entries = next;
        self.expires_ms = expires_ms;
        Ok(())
    }

    /// Trusted host only. Exposure is not authorization to execute.
    pub fn select(
        &mut self,
        key: &ToolKey,
        mode: ToolExposureMode,
        now_ms: u64,
    ) -> Result<(), Error> {
        self.fresh(now_ms)?;
        let revision = self.next_revision()?;
        let entry = self.entries.get_mut(key).ok_or(Error::Unavailable)?;
        if entry.1 != mode {
            entry.1 = mode;
            self.revision = revision;
        }
        Ok(())
    }

    pub fn disconnect(&mut self) -> Result<(), Error> {
        self.revision = self.next_revision()?;
        self.entries.clear();
        self.expires_ms = 0;
        Ok(())
    }

    fn candidate(&self, item: &ToolDescriptor, mode: ToolExposureMode) -> Candidate {
        Candidate {
            handle: Handle {
                scope: self.scope.clone(),
                instance: self.instance,
                revision: self.revision,
                key: item.key.clone(),
                schema_sha256: item.schema_sha256,
                action: item.action,
            },
            descriptor: item.clone(),
            mode,
        }
    }

    /// Only always-exposed entries, without schema bodies. Host materializes them
    /// separately and measures the final serialized prompt (not this metadata).
    pub fn prompt_entries(&mut self, now_ms: u64) -> Result<Vec<Candidate>, Error> {
        self.fresh(now_ms)?;
        Ok(self
            .entries
            .values()
            .filter(|(_, mode)| *mode == ToolExposureMode::AlwaysExposed)
            .map(|(item, mode)| self.candidate(item, *mode))
            .collect())
    }

    pub fn selected(&mut self, key: &ToolKey, now_ms: u64) -> Result<Candidate, Error> {
        self.fresh(now_ms)?;
        let (descriptor, mode) = self.entries.get(key).ok_or(Error::Unavailable)?;
        if *mode == ToolExposureMode::Off { return Err(Error::Unavailable); }
        Ok(self.candidate(descriptor, *mode))
    }

    pub fn search(
        &mut self,
        query: &str,
        limit: usize,
        now_ms: u64,
    ) -> Result<Vec<Candidate>, Error> {
        self.fresh(now_ms)?;
        if query.trim().is_empty()
            || query.len() > MAX_DESCRIPTION
            || !(1..=MAX_RESULTS).contains(&limit)
        {
            return Err(Error::Invalid);
        }
        let query = query.to_ascii_lowercase();
        Ok(self
            .entries
            .values()
            .filter(|(item, mode)| {
                *mode != ToolExposureMode::Off
                    && (item.key.name.to_ascii_lowercase().contains(&query)
                        || item.key.connector.to_ascii_lowercase().contains(&query)
                        || item.description.to_ascii_lowercase().contains(&query))
            })
            .take(limit)
            .map(|(item, mode)| self.candidate(item, *mode))
            .collect())
    }

    /// Must be rechecked immediately before any future adapter call. This gate
    /// deliberately does NOT issue an Authorized ticket or validate JSON arguments.
    /// A real adapter must also use Policy::authorize with the exact request and
    /// enforce schema, account, environment, approval and sandbox requirements.
    pub fn check_call(&mut self, handle: &Handle, now_ms: u64) -> Result<Action, Error> {
        self.fresh(now_ms)?;
        if handle.scope != self.scope {
            return Err(Error::Unavailable);
        }
        if handle.instance != self.instance {
            return Err(Error::Stale);
        }
        let (item, mode) = self.entries.get(&handle.key).ok_or(Error::Unavailable)?;
        if *mode == ToolExposureMode::Off {
            return Err(Error::Unavailable);
        }
        if handle.revision != self.revision
            || handle.schema_sha256 != item.schema_sha256
            || handle.action != item.action
        {
            return Err(Error::Stale);
        }
        Ok(item.action)
    }

    /// Body must be supplied on demand by the host. A digest verifies bytes,
    /// not safety or authenticity of the schema. No remote reference resolution.
    pub fn describe<'a>(
        &mut self,
        handle: &Handle,
        schema: &'a str,
        now_ms: u64,
    ) -> Result<&'a str, Error> {
        self.check_call(handle, now_ms)?;
        if schema.is_empty() || schema.len() > MAX_SCHEMA {
            return Err(Error::Limit);
        }
        let digest: [u8; 32] = Sha256::digest(schema.as_bytes()).into();
        if digest != handle.schema_sha256 {
            return Err(Error::Integrity);
        }
        Ok(schema)
    }
}

/// Exact immutable set of schemas selected for a single model turn.
/// Contents are not serialized into a prompt here; bytes are not tokens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptTool {
    pub descriptor: ToolDescriptor,
    pub handle: Handle,
    pub schema: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptSnapshot {
    scope: Scope,
    instance: u64,
    revision: u64,
    turn: u64,
    tools: Vec<PromptTool>,
    schema_bytes: usize,
    max_bytes: usize,
}
impl PromptSnapshot {
    pub fn turn(&self) -> u64 {
        self.turn
    }
    pub fn tools(&self) -> &[PromptTool] {
        &self.tools
    }
    pub fn schema_bytes(&self) -> usize {
        self.schema_bytes
    }
}
impl ToolRegistry {
    pub(crate) fn exact_descriptor(
        &mut self,
        handle: &Handle,
        scope: &Scope,
        descriptor: &ToolDescriptor,
        now: u64,
    ) -> Result<(), Error> {
        self.check_call(handle, now)?;
        if &self.scope != scope
            || handle.key != descriptor.key
            || self
                .entries
                .get(&handle.key)
                .is_none_or(|(d, _)| d != descriptor)
        {
            return Err(Error::Integrity);
        }
        Ok(())
    }
    /// Materialize all AlwaysExposed and explicitly discovered OnDemand
    /// schemas, in stable key order, without including Off tools. All
    /// input schema bodies are supplied by the trusted host on demand.
    pub fn snapshot(
        &mut self,
        turn: u64,
        supplied: Vec<(Handle, String)>,
        max_bytes: usize,
        now: u64,
    ) -> Result<PromptSnapshot, Error> {
        self.fresh(now)?;
        if turn == 0 || max_bytes == 0 || max_bytes > 256 * 1024 || supplied.len() > MAX_ENTRIES {
            return Err(Error::Limit);
        }
        let mut tools = BTreeMap::new();
        let mut bytes = 0_usize;
        for (handle, schema) in supplied {
            self.describe(&handle, &schema, now)?;
            crate::schema::Schema::parse(&schema).map_err(|_| Error::Invalid)?;
            bytes = bytes.checked_add(schema.len()).ok_or(Error::Limit)?;
            if bytes > max_bytes {
                return Err(Error::Limit);
            }
            let descriptor = self
                .entries
                .get(&handle.key)
                .ok_or(Error::Unavailable)?
                .0
                .clone();
            if tools
                .insert(
                    handle.key.clone(),
                    PromptTool {
                        descriptor,
                        handle,
                        schema,
                    },
                )
                .is_some()
            {
                return Err(Error::Duplicate);
            }
        }
        if self.entries.iter().any(|(k, (_, mode))| {
            *mode == ToolExposureMode::AlwaysExposed && !tools.contains_key(k)
        }) {
            return Err(Error::Unavailable);
        }
        Ok(PromptSnapshot {
            scope: self.scope.clone(),
            instance: self.instance,
            revision: self.revision,
            turn,
            tools: tools.into_values().collect(),
            schema_bytes: bytes,
            max_bytes,
        })
    }
    pub fn check_snapshot(&mut self, snapshot: &PromptSnapshot, now: u64) -> Result<(), Error> {
        self.fresh(now)?;
        if snapshot.scope != self.scope
            || snapshot.instance != self.instance
            || snapshot.revision != self.revision
        {
            return Err(Error::Stale);
        }
        // Public presentation fields must not become an alternative source
        // of authority; recheck every body, key, and aggregate on use.
        let rebuilt = self.snapshot(
            snapshot.turn,
            snapshot
                .tools
                .iter()
                .map(|t| (t.handle.clone(), t.schema.clone()))
                .collect(),
            snapshot.max_bytes,
            now,
        )?;
        if rebuilt != *snapshot {
            return Err(Error::Integrity);
        }
        Ok(())
    }
}
