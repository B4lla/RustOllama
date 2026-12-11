//! Host-managed, in-memory configuration. Neither an agent definition nor a
//! matching revision grants permission to run, use tools or contact a node.
use super::{Coordinator, Digest, Error};
use crate::{
    delegation::{
        Access, Agent, Delegation, Error as DagError, Limits, Model, Role, id_ok, text_ok,
    },
    tools::ToolKind,
};
use ai_domain::RunId;
use ai_tool_broker::Scope;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU64,
};

const MAX_AGENTS: usize = 128;
pub const MAX_SNAPSHOT_BYTES: usize = 128 * 1024;
const SCHEMA_VERSION: u16 = 1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodePreference {
    #[default]
    Automatic,
    /// Exact node identity from the trusted host inventory. Not an endpoint.
    Pinned(NonZeroU64),
    /// Owner-selected local Linux installation, independent of boot epoch.
    LocalCpu { host: Digest },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentProfile {
    pub id: String,
    pub role: Role,
    pub local_model: String,
    #[serde(with = "profile_tools")]
    pub tools: BTreeSet<ToolKind>,
    pub node: NodePreference,
}

/// Versioned content pin. The manifest identifies the selected record;
/// the blob digest is also checked against host observations at admission.
/// An older free-form model label is not an immutable pin.
pub struct ModelPin<'a> {
    pub manifest_sha256: &'a str,
    pub blob_sha256: &'a str,
    pub blob_digest: Digest,
}

impl<'a> ModelPin<'a> {
    pub const PREFIX: &'static str = "gguf-v1:";

    pub fn parse(value: &'a str) -> Option<Self> {
        fn sha(s: &str) -> bool {
            s.len() == 64
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        }

        let (manifest_sha256, blob_sha256) = value.strip_prefix(Self::PREFIX)?.split_once(':')?;
        if !sha(manifest_sha256) || !sha(blob_sha256) {
            return None;
        }
        let mut blob_digest = [0; 32];
        for (i, byte) in blob_digest.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&blob_sha256[i * 2..i * 2 + 2], 16).ok()?;
        }
        (blob_digest != [0; 32]).then_some(Self {
            manifest_sha256,
            blob_sha256,
            blob_digest,
        })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    version: u16,
    scope: Digest,
    revision: u64,
    profiles: Vec<AgentProfile>,
}

/// A trusted supervisor owns each catalog and must authenticate callers before
/// handing them a reference. Scope and revision checks prevent accidental
/// cross-session or stale updates; neither constitutes authentication.
pub struct AgentCatalog {
    scope: Scope,
    revision: u64,
    allowed: BTreeSet<ToolKind>,
    entries: BTreeMap<String, AgentProfile>,
}

impl AgentCatalog {
    pub fn new(scope: Scope, allowed: BTreeSet<ToolKind>) -> Result<Self, Error> {
        if scope.project.is_none() || scope.conversation.is_none() || !read_only(&allowed) {
            return Err(Error::Denied);
        }
        Ok(Self {
            scope,
            revision: 0,
            allowed,
            entries: BTreeMap::new(),
        })
    }

    /// Store configuration only, not current runs, permissions from the
    /// host, handles, grants or active model sessions.
    pub fn encode(&self, scope: &Scope) -> Result<Vec<u8>, Error> {
        self.check_scope(scope)?;
        let bytes = serde_json::to_vec(&Snapshot {
            version: SCHEMA_VERSION,
            scope: scope_digest(scope)?,
            revision: self.revision,
            profiles: self.entries.values().cloned().collect(),
        })
        .map_err(|_| Error::Invalid)?;
        if bytes.len() > MAX_SNAPSHOT_BYTES {
            return Err(Error::Limit);
        }
        Ok(bytes)
    }

    /// The caller supplies the current trusted ceiling. Serialized profiles
    /// cannot grant any permission or authorize reactivation of work.
    pub fn decode(scope: Scope, allowed: BTreeSet<ToolKind>, bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_SNAPSHOT_BYTES {
            return Err(Error::Limit);
        }
        let stored: Snapshot = serde_json::from_slice(bytes).map_err(|_| Error::Invalid)?;
        if stored.version != SCHEMA_VERSION {
            return Err(Error::Invalid);
        }
        if stored.scope != scope_digest(&scope)? {
            return Err(DagError::Scope.into());
        }
        if stored.profiles.len() > MAX_AGENTS {
            return Err(Error::Limit);
        }
        if stored.revision < stored.profiles.len() as u64 {
            return Err(Error::Invalid);
        }
        let mut catalog = Self::new(scope, allowed)?;
        for profile in stored.profiles {
            catalog.validate(&profile)?;
            if catalog
                .entries
                .insert(profile.id.clone(), profile)
                .is_some()
            {
                return Err(DagError::Duplicate.into());
            }
        }
        catalog.revision = stored.revision;
        Ok(catalog)
    }

    pub fn list(&self, scope: &Scope) -> Result<(u64, Vec<AgentProfile>), Error> {
        self.check_scope(scope)?;
        Ok((self.revision, self.entries.values().cloned().collect()))
    }

    /// Read exactly the profile revision displayed to the local owner.
    pub fn profile_at(
        &self,
        scope: &Scope,
        revision: u64,
        id: &str,
    ) -> Result<&AgentProfile, Error> {
        self.check_revision(scope, revision)?;
        self.entries.get(id).ok_or(DagError::Missing.into())
    }

    pub fn create(
        &mut self,
        scope: &Scope,
        revision: u64,
        profile: AgentProfile,
    ) -> Result<u64, Error> {
        let next = self.next(scope, revision)?;
        self.validate(&profile)?;
        if self.entries.contains_key(&profile.id) {
            return Err(DagError::Duplicate.into());
        }
        if self.entries.len() >= MAX_AGENTS {
            return Err(Error::Limit);
        }
        self.entries.insert(profile.id.clone(), profile);
        self.revision = next;
        Ok(next)
    }

    pub fn update(
        &mut self,
        scope: &Scope,
        revision: u64,
        profile: AgentProfile,
    ) -> Result<u64, Error> {
        let next = self.next(scope, revision)?;
        self.validate(&profile)?;
        let entry = self.entries.get_mut(&profile.id).ok_or(DagError::Missing)?;
        *entry = profile;
        self.revision = next;
        Ok(next)
    }

    pub fn remove(&mut self, scope: &Scope, revision: u64, id: &str) -> Result<u64, Error> {
        let next = self.next(scope, revision)?;
        self.entries.remove(id).ok_or(DagError::Missing)?;
        self.revision = next;
        Ok(next)
    }

    /// Build a new run from an explicitly selected subset. Later edits or
    /// deletions affect future runs only. Revoking a running run is separate.
    pub fn open_run(
        &self,
        scope: &Scope,
        revision: u64,
        spec: RunConfig,
    ) -> Result<Coordinator, Error> {
        self.check_revision(scope, revision)?;
        if spec.agent_ids.is_empty() || spec.agent_ids.len() > MAX_AGENTS {
            return Err(Error::Limit);
        }
        if !spec.parent_tools.is_subset(&self.allowed) {
            return Err(Error::Denied);
        }
        let mut agents = Vec::with_capacity(spec.agent_ids.len());
        let mut routes = BTreeMap::new();
        for id in spec.agent_ids {
            let profile = self.entries.get(&id).ok_or(DagError::Missing)?;
            if routes.insert(id.clone(), profile.node).is_some() {
                return Err(DagError::Duplicate.into());
            }
            // Parenthood can restrict a configured agent further; nothing in
            // the stored profile or its role can grant an extra tool.
            let tools = profile
                .tools
                .intersection(&spec.parent_tools)
                .copied()
                .collect();
            agents.push(Agent {
                id,
                role: profile.role,
                model: Model::Local {
                    model: profile.local_model.clone(),
                },
                tools,
                access: Access::ReadOnly,
            });
        }
        let dag = Delegation::new(
            scope.clone(),
            spec.parent,
            spec.limits,
            spec.parent_tools,
            Access::ReadOnly,
            agents,
        )?;
        let mut coordinator = Coordinator::new(dag, spec.epoch)?;
        coordinator.agent_routes = routes;
        coordinator.catalog_revision = Some(revision);
        Ok(coordinator)
    }

    fn check_scope(&self, scope: &Scope) -> Result<(), Error> {
        if scope != &self.scope {
            return Err(DagError::Scope.into());
        }
        Ok(())
    }

    fn check_revision(&self, scope: &Scope, revision: u64) -> Result<(), Error> {
        self.check_scope(scope)?;
        if revision != self.revision {
            return Err(Error::Stale);
        }
        Ok(())
    }

    fn next(&self, scope: &Scope, revision: u64) -> Result<u64, Error> {
        self.check_revision(scope, revision)?;
        self.revision.checked_add(1).ok_or(Error::Overflow)
    }

    fn validate(&self, profile: &AgentProfile) -> Result<(), Error> {
        if !id_ok(&profile.id)
            || matches!(profile.node, NodePreference::LocalCpu { host } if host == [0; 32])
            || !text_ok(&profile.local_model, 256)
            || profile.local_model.chars().any(char::is_control)
            || (profile.local_model.starts_with(ModelPin::PREFIX)
                && ModelPin::parse(&profile.local_model).is_none())
        {
            return Err(Error::Invalid);
        }
        if !profile.tools.is_subset(&self.allowed) {
            return Err(Error::Denied);
        }
        Ok(())
    }
}

pub struct RunConfig {
    pub parent: RunId,
    /// The host must allocate a fresh epoch per run instance.
    pub epoch: Digest,
    pub limits: Limits,
    pub parent_tools: BTreeSet<ToolKind>,
    pub agent_ids: Vec<String>,
}

fn read_only(tools: &BTreeSet<ToolKind>) -> bool {
    tools
        .iter()
        .all(|tool| matches!(tool, ToolKind::Read | ToolKind::Search))
}

pub(super) fn scope_digest(scope: &Scope) -> Result<Digest, Error> {
    let project = scope.project.as_ref().ok_or(DagError::Scope)?;
    let conversation = scope.conversation.as_ref().ok_or(DagError::Scope)?;
    let mut sha = Sha256::new();
    sha.update(b"rustollama/f15/catalog-scope/v1");
    for id in [
        scope.owner.as_str(),
        scope.workspace.as_str(),
        project.as_str(),
        conversation.as_str(),
    ] {
        sha.update([0]);
        sha.update(id.as_bytes());
    }
    Ok(sha.finalize().into())
}

mod profile_tools {
    use super::*;
    use serde::{Deserializer, Serializer, de, ser};

    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum Tool {
        Read,
        Search,
    }

    pub(super) fn serialize<S: Serializer>(
        values: &BTreeSet<ToolKind>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let wire: Vec<_> = values
            .iter()
            .map(|value| match value {
                ToolKind::Read => Ok(Tool::Read),
                ToolKind::Search => Ok(Tool::Search),
                _ => Err(ser::Error::custom("only read and search are allowed")),
            })
            .collect::<Result<_, _>>()?;
        wire.serialize(serializer)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<BTreeSet<ToolKind>, D::Error> {
        let tools = Vec::<Tool>::deserialize(deserializer)?;
        let mut result = BTreeSet::new();
        for tool in tools {
            let item = match tool {
                Tool::Read => ToolKind::Read,
                Tool::Search => ToolKind::Search,
            };
            if !result.insert(item) {
                return Err(de::Error::custom("duplicate profile tool"));
            }
        }
        Ok(result)
    }
}
