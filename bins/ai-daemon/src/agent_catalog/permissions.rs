//! Owner-managed profile settings, not execution grants.
use super::{AgentProfile, Error, ToolKind, kernel_uid, load, lock, revision, save};
use ai_tool_broker::Scope;
use serde::Serialize;
use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    path::Path,
};

pub struct PermissionCommand {
    revision: u64,
    agent: String,
    replace: Option<BTreeSet<ToolKind>>,
}

#[derive(Serialize)]
pub struct PermissionView {
    revision: u64,
    agent: String,
    configured: Vec<&'static str>,
    selected_context_read_configured: bool,
    local_worker_tools: [&'static str; 0],
}

impl PermissionCommand {
    pub fn parse(command: &OsStr, args: &[OsString]) -> Result<Self, Error> {
        let (rev, agent, replace) = match args {
            [rev, agent] if command == "permissions" => (rev, agent, None),
            [rev, agent, confirmation, values @ ..]
                if command == "set-permissions" && confirmation == "--confirm" =>
            {
                (rev, agent, Some(parse_tools(values)?))
            }
            _ => return Err(Error::Invalid),
        };
        let agent = agent
            .to_str()
            .filter(|value| ai_ipc::delegation::valid_task_id(value))
            .ok_or(Error::Invalid)?;
        Ok(Self {
            revision: revision(rev)?,
            agent: agent.into(),
            replace,
        })
    }

    /// The caller holds the instance lease and scoped, authenticated owner.
    /// No implicit creation, user/tool execution, or path grants.
    pub fn apply(self, dir: &Path, scope: &Scope) -> Result<PermissionView, Error> {
        let uid = kernel_uid();
        let _lease = lock(dir, uid)?;
        let mut catalog = load(dir, uid, scope)?;
        let mut profile = catalog
            .profile_at(scope, self.revision, &self.agent)?
            .clone();
        let mut current = self.revision;
        if let Some(replace) = self.replace.filter(|value| *value != profile.tools) {
            profile.tools = replace;
            current = catalog.update(scope, self.revision, profile.clone())?;
            save(dir, uid, &catalog, scope, false)?;
        }
        let configured = [(ToolKind::Read, "read"), (ToolKind::Search, "search")]
            .into_iter()
            .filter_map(|(tool, name)| profile.tools.contains(&tool).then_some(name))
            .collect();
        Ok(PermissionView {
            revision: current,
            agent: self.agent,
            configured,
            selected_context_read_configured: require_context_read(&profile).is_ok(),
            local_worker_tools: [],
        })
    }
}

/// A profile cannot obtain selected conversation content unless it opted in
/// to read, even when the owner can read that conversation directly. It
/// still takes an explicit host-approved exact slice, not a worker tool.
pub fn require_context_read(profile: &AgentProfile) -> Result<(), Error> {
    if !profile.tools.contains(&ToolKind::Read) {
        return Err(Error::ContextReadDenied);
    }
    Ok(())
}

fn parse_tools(values: &[OsString]) -> Result<BTreeSet<ToolKind>, Error> {
    if values == ["none"] {
        return Ok(BTreeSet::new());
    }
    if !(1..=2).contains(&values.len()) {
        return Err(Error::Invalid);
    }
    let mut tools = BTreeSet::new();
    for value in values {
        let kind = match value.to_str() {
            Some("read") => ToolKind::Read,
            Some("search") => ToolKind::Search,
            _ => return Err(Error::Invalid),
        };
        if !tools.insert(kind) {
            return Err(Error::Invalid);
        }
    }
    Ok(tools)
}
