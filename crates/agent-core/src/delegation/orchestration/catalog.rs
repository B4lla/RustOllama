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
use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU64,
};

const MAX_AGENTS: usize = 128;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NodePreference {
    #[default]
    Automatic,
    /// Exact node identity from the trusted host inventory. Not an endpoint.
    Pinned(NonZeroU64),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentProfile {
    pub id: String,
    pub role: Role,
    pub local_model: String,
    pub tools: BTreeSet<ToolKind>,
    pub node: NodePreference,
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

    pub fn list(&self, scope: &Scope) -> Result<(u64, Vec<AgentProfile>), Error> {
        self.check_scope(scope)?;
        Ok((self.revision, self.entries.values().cloned().collect()))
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
            || !text_ok(&profile.local_model, 256)
            || profile.local_model.chars().any(char::is_control)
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
