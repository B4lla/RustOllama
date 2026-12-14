//! Local CPU inventory and a revisioned profile pin. The raw machine ID
//! remains in the host process. This is not cluster discovery or attestation.
use super::{AgentProfile, Error, kernel_uid, load, lock, revision, save};
use ai_agent_core::delegation::orchestration::{Digest, catalog::NodePreference};
use ai_tool_broker::Scope;
use serde::Serialize;
use sha2::{Digest as _, Sha256};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Read},
    path::Path,
};

/// Keep the same durable journal slot as the original CPU-only CLI.
pub const LOCAL_CPU_SLOT: u64 = 1;

pub enum NodeCommand {
    Inventory,
    Inspect {
        revision: u64,
        agent: String,
    },
    Select {
        revision: u64,
        agent: String,
        local_key: Option<String>,
    },
}

#[derive(Serialize)]
struct LocalNode {
    slot: u64,
    location: &'static str,
    backend: &'static str,
    host_key: String,
}

impl NodeCommand {
    pub fn parse(command: &OsStr, args: &[OsString]) -> Result<Self, Error> {
        fn id(arg: &OsStr) -> Result<String, Error> {
            arg.to_str()
                .filter(|s| ai_ipc::delegation::valid_task_id(s))
                .map(str::to_owned)
                .ok_or(Error::Invalid)
        }
        match args {
            [] if command == "nodes" => Ok(Self::Inventory),
            [rev, agent] if command == "node" => Ok(Self::Inspect {
                revision: revision(rev)?,
                agent: id(agent)?,
            }),
            [rev, agent, confirm, mode]
                if command == "select-node" && confirm == "--confirm" && mode == "automatic" =>
            {
                Ok(Self::Select {
                    revision: revision(rev)?,
                    agent: id(agent)?,
                    local_key: None,
                })
            }
            [rev, agent, confirm, mode, key]
                if command == "select-node" && confirm == "--confirm" && mode == "local-cpu" =>
            {
                let key = key
                    .to_str()
                    .filter(|s| s.len() == 64 && s.bytes().all(lower_hex))
                    .ok_or(Error::Invalid)?;
                Ok(Self::Select {
                    revision: revision(rev)?,
                    agent: id(agent)?,
                    local_key: Some(key.into()),
                })
            }
            _ => Err(Error::Invalid),
        }
    }

    /// The caller authenticated the owner and live conversation under its
    /// instance lease. Inventory does not grant capacity or start a worker.
    pub fn apply(self, dir: &Path, scope: &Scope) -> Result<String, Error> {
        let uid = kernel_uid();
        let _lease = lock(dir, uid)?;
        let mut catalog = load(dir, uid, scope)?;
        let (expected, agent, change) = match self {
            Self::Inventory => {
                let host = local_host_key(scope).map_err(|_| Error::NodeUnavailable)?;
                return json_string(serde_json::json!({"version":1,"nodes":[LocalNode {
                    slot: LOCAL_CPU_SLOT, location: "local_secondary", backend: "cpu",
                    host_key: hex(host),
                }]}));
            }
            Self::Inspect { revision, agent } => (revision, agent, None),
            Self::Select {
                revision,
                agent,
                local_key,
            } => (revision, agent, Some(local_key)),
        };
        let mut profile = catalog.profile_at(scope, expected, &agent)?.clone();
        let mut revision = expected;
        if let Some(key) = change {
            let node = if let Some(key) = key {
                let host = local_host_key(scope).map_err(|_| Error::NodeUnavailable)?;
                if key != hex(host) {
                    return Err(Error::NodeUnavailable);
                }
                NodePreference::LocalCpu { host }
            } else {
                NodePreference::Automatic
            };
            if node != profile.node {
                profile.node = node;
                revision = catalog.update(scope, expected, profile.clone())?;
                save(dir, uid, &catalog, scope, false)?;
            }
        }
        let (mode, key) = match profile.node {
            NodePreference::Automatic => ("automatic", None),
            NodePreference::Pinned(_) => ("legacy_slot", None),
            NodePreference::LocalCpu { host } => ("local_cpu", Some(hex(host))),
        };
        let legacy = match profile.node {
            NodePreference::Pinned(slot) => Some(slot.get()),
            _ => None,
        };
        json_string(serde_json::json!({
            "version":1,"revision":revision,"agent":agent,"mode":mode,
            "host_key":key,"legacy_slot":legacy,
            "matches_local_route":cpu_route(&profile, scope).is_ok(),
            "capacity_checked":false,
        }))
    }
}

/// Check the saved route before reading prompts or model files; return a
/// scoped observation for planner admission, never an address or reservation.
pub fn cpu_route(profile: &AgentProfile, scope: &Scope) -> Result<Option<Digest>, Error> {
    match profile.node {
        NodePreference::Automatic => Ok(None),
        NodePreference::Pinned(slot) if slot.get() == LOCAL_CPU_SLOT => Ok(None),
        NodePreference::LocalCpu { host }
            if local_host_key(scope).is_ok_and(|observed| observed == host) =>
        {
            Ok(Some(host))
        }
        _ => Err(Error::NodeUnavailable),
    }
}

pub fn local_host_key(scope: &Scope) -> io::Result<Digest> {
    let mut machine = String::new();
    File::open("/etc/machine-id")?
        .take(64)
        .read_to_string(&mut machine)?;
    scoped_host_key(scope, machine.trim_end())
        .ok_or_else(|| io::Error::other("no stable Linux machine identity"))
}

fn scoped_host_key(scope: &Scope, machine: &str) -> Option<Digest> {
    if machine.len() != 32 || !machine.bytes().all(lower_hex) || machine.bytes().all(|b| b == b'0')
    {
        return None;
    }
    let mut hasher = Sha256::new();
    hasher.update(b"rustollama/f15/local-machine/v1");
    for id in [
        scope.owner.as_str(),
        scope.workspace.as_str(),
        scope.project.as_ref()?.as_str(),
        scope.conversation.as_ref()?.as_str(),
        machine,
    ] {
        hasher.update([0]);
        hasher.update(id.as_bytes());
    }
    Some(hasher.finalize().into())
}

fn lower_hex(byte: u8) -> bool {
    byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
}

fn hex(hash: Digest) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for byte in hash {
        out.push(char::from(DIGITS[usize::from(byte >> 4)]));
        out.push(char::from(DIGITS[usize::from(byte & 15)]));
    }
    out
}

fn json_string(value: serde_json::Value) -> Result<String, Error> {
    serde_json::to_string(&value).map_err(|_| Error::Invalid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ai_domain::{ConversationId, OwnerId, ProjectId, WorkspaceId};

    #[test]
    fn host_key_is_stable_and_scoped_and_unknown_identity_is_rejected()
    -> Result<(), Box<dyn std::error::Error>> {
        let scope = Scope {
            owner: OwnerId::parse("owner")?,
            workspace: WorkspaceId::parse("workspace")?,
            project: Some(ProjectId::parse("project")?),
            conversation: Some(ConversationId::parse("chat")?),
        };
        let id = "1234567890abcdef1234567890abcdef";
        let key = scoped_host_key(&scope, id);
        assert!(key.is_some());
        assert_eq!(key, scoped_host_key(&scope, id));
        assert_ne!(
            key,
            scoped_host_key(&scope, "2234567890abcdef1234567890abcdef")
        );
        let foreign = Scope {
            conversation: Some(ConversationId::parse("other")?),
            ..scope.clone()
        };
        assert_ne!(key, scoped_host_key(&foreign, id));
        assert!(scoped_host_key(&scope, &"0".repeat(32)).is_none());
        assert!(scoped_host_key(&scope, "").is_none());
        Ok(())
    }
}
