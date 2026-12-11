//! Automatic selection among a small owner-approved SSH inventory.
//! Probes reserve capacity but do not disclose the prompt or opening.
use super::{
    Failure, HANDSHAKE, ModelPin, NodePreference, Offer, Peer, PreparedPeer, SEALED_VERSION, Scope,
    TOTAL, bad, operator_prompt, random_key, saved_profile, sealed_prompt, valid_hash,
};
use serde::Deserialize;
use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    fs::OpenOptions,
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
use tokio::time::timeout;

const INVENTORY_LIMIT: usize = 16 * 1024;
const MAX_NODES: usize = 4;

pub(crate) struct ProfileAuto {
    revision: u64,
    agent: String,
    inventory: PathBuf,
    tokens: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Inventory {
    version: u8,
    nodes: Vec<Node>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Node {
    priority: u8,
    host: String,
    port: u16,
    user: String,
    known_hosts: PathBuf,
    identity: PathBuf,
    endpoint: String,
    bridge_sha256: String,
}

struct Candidate {
    priority: u8,
    peer: Peer,
    endpoint: String,
    bridge: String,
}

impl ProfileAuto {
    pub(crate) fn parse(args: &[OsString]) -> Result<Self, Failure> {
        let [rev, agent, inventory, tokens, consent] = args else {
            return Err(bad(
                "usage: run-auto REV AGENT PRIVATE_INVENTORY TOKENS --confirm-auto-remote",
            )
            .into());
        };
        let tokens = crate::parse_number(tokens)?;
        let agent = agent
            .to_str()
            .filter(|s| ai_ipc::delegation::valid_task_id(s))
            .ok_or_else(|| bad("invalid subagent identifier"))?;
        if consent != "--confirm-auto-remote"
            || !(2..=512).contains(&tokens)
            || !Path::new(inventory).is_absolute()
        {
            return Err(bad(
                "expected explicit auto-remote confirmation, absolute inventory and 2–512 tokens",
            )
            .into());
        }
        Ok(Self {
            revision: crate::parse_number(rev)?,
            agent: agent.into(),
            inventory: inventory.into(),
            tokens,
        })
    }

    pub(crate) async fn run(self, catalog: &Path, scope: &Scope) -> Result<String, Failure> {
        let profile = saved_profile(catalog, scope, self.revision, &self.agent)?;
        if profile.node != NodePreference::Automatic {
            return Err(
                bad("cannot use automatic placement for a profile with a pinned node").into(),
            );
        }
        let model = ModelPin::parse(&profile.local_model)
            .ok_or_else(|| bad("select and verify the profile model before automatic placement"))?;
        let candidates = inventory(&self.inventory)?;
        let prompt = operator_prompt().await?;
        let mut skipped = Vec::new();
        for candidate in candidates {
            let attempt = random_key()?;
            let opening = random_key()?;
            let offer = Offer {
                version: SEALED_VERSION,
                endpoint: candidate.endpoint.clone(),
                prompt_sha256: sealed_prompt(&attempt, &opening, &prompt),
                attempt,
                executable_sha256: candidate.bridge,
                model_sha256: model.blob_sha256.into(),
                tokens: self.tokens,
                require_distinct_host: false,
            };
            let prepared = timeout(
                HANDSHAKE,
                PreparedPeer::connect(candidate.peer.command(), offer),
            )
            .await;
            let Ok(Ok(peer)) = prepared else {
                skipped.push(candidate.endpoint);
                continue;
            };
            eprintln!(
                "F15 selected SSH endpoint {}; attempt {}",
                candidate.endpoint, peer.offer.attempt
            );
            // After this call we cannot know whether a lost connection
            // delivered the prompt. Never try another candidate afterward.
            let reply = timeout(
                TOTAL,
                peer.launch_profile(
                    catalog,
                    scope,
                    self.revision,
                    &self.agent,
                    prompt,
                    Some(opening),
                ),
            )
            .await
            .map_err(|_| bad("selected remote outcome unknown; no retry or fallback"))??;
            return Ok(serde_json::to_string(&serde_json::json!({
                "profile":self.agent, "revision":self.revision,
                "selected":{"endpoint":candidate.endpoint,"priority":candidate.priority},
                "unavailable":skipped, "remote":reply,
            }))?);
        }
        Err(
            bad("no approved SSH endpoint prepared the exact model and slot; no prompt sent")
                .into(),
        )
    }
}

fn inventory(path: &Path) -> Result<Vec<Candidate>, Failure> {
    let parent = path
        .parent()
        .ok_or_else(|| bad("inventory needs a private parent directory"))?;
    let dir = ai_ipc::linux::checked_directory(parent)?;
    let name = path
        .file_name()
        .ok_or_else(|| bad("invalid inventory filename"))?;
    let path = dir.join(name);
    let file = OpenOptions::new()
        .read(true)
        .custom_flags((rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits() as i32)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.mode() & 0o077 != 0
        || meta.uid() != rustix::process::geteuid().as_raw()
        || meta.nlink() != 1
        || meta.len() > INVENTORY_LIMIT as u64
    {
        return Err(bad("remote inventory must be a bounded private regular file").into());
    }
    let mut bytes = Vec::new();
    file.take((INVENTORY_LIMIT + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > INVENTORY_LIMIT {
        return Err(bad("remote inventory exceeds its limit").into());
    }
    let parsed: Inventory = serde_json::from_slice(&bytes)?;
    if parsed.version != 1 || !(1..=MAX_NODES).contains(&parsed.nodes.len()) {
        return Err(bad("expected a v1 inventory with one to four SSH endpoints").into());
    }
    let mut endpoints = BTreeSet::new();
    let mut addresses = BTreeSet::new();
    let mut entries = Vec::with_capacity(parsed.nodes.len());
    for node in parsed.nodes {
        if !valid_hash(&node.endpoint)
            || !valid_hash(&node.bridge_sha256)
            || !endpoints.insert(node.endpoint.clone())
            || !addresses.insert((node.host.clone(), node.port, node.user.clone()))
        {
            return Err(bad("invalid or duplicate SSH endpoint in inventory").into());
        }
        let port = node.port.to_string();
        let peer = Peer::parse(
            OsStr::new(&node.host),
            OsStr::new(&port),
            OsStr::new(&node.user),
            node.known_hosts.as_os_str(),
            node.identity.as_os_str(),
        )?;
        entries.push(Candidate {
            priority: node.priority,
            peer,
            endpoint: node.endpoint,
            bridge: node.bridge_sha256,
        });
    }
    entries.sort_unstable_by(|a, b| {
        a.priority
            .cmp(&b.priority)
            .then_with(|| a.endpoint.cmp(&b.endpoint))
    });
    Ok(entries)
}
