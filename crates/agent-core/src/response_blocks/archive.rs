//! Versioned historical projection, never a live Store or broker restore.
//! The caller owns authenticated storage and supplies an independent digest.
use super::conversation::Conversation;
use super::{Body, Content, Error, Provenance, id, text, valid};
use crate::{Revision, tools::digest};
use ai_domain::{OwnerId, RunId};
use ai_tool_broker::Scope;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const MAX_ARCHIVE: usize = 16 * 1024 * 1024;
const MAX_TURNS: usize = 32;
const MAX_BLOCKS: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Identity {
    owner: String,
    workspace: String,
    project: Option<String>,
    conversation: String,
    run: String,
}
impl Identity {
    fn new(scope: &Scope, run: &RunId) -> Result<Self, Error> {
        let conversation = scope.conversation.as_ref().ok_or(Error::Scope)?;
        Ok(Self {
            owner: scope.owner.as_str().into(),
            workspace: scope.workspace.as_str().into(),
            project: scope.project.as_ref().map(|p| p.as_str().to_owned()),
            conversation: conversation.as_str().into(),
            run: run.as_str().into(),
        })
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum HistoricalContent {
    Visual {
        body: Body,
        original_provenance: Provenance,
        original_evidence: Vec<String>,
    },
    /// No answer values, provider request IDs, policy keys or live callbacks.
    Question {
        reason: String,
        prompts: Vec<String>,
    },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoricalBlock {
    pub turn: u32,
    pub workspace_revision: Revision,
    pub block: String,
    pub revision: u32,
    pub content: HistoricalContent,
}
impl HistoricalBlock {
    /// Explicitly distinguish original provenance from a fresh observation.
    pub fn literal(&self) -> String {
        match &self.content {
            HistoricalContent::Visual {
                body,
                original_provenance,
                ..
            } => format!(
                "[archived; original provenance: {}; not reverified]\n{}",
                original_provenance.label(),
                body.fallback()
            ),
            HistoricalContent::Question { reason, prompts } => format!(
                "[historical question; not interactive]\n{}\n{}",
                reason,
                prompts.join("\n")
            ),
        }
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    version: u32,
    identity: Identity,
    blocks: Vec<HistoricalBlock>,
}

pub struct Export {
    pub bytes: Vec<u8>,
    pub digest: Revision,
}
pub struct Archive {
    blocks: Vec<HistoricalBlock>,
}
fn checksum(bytes: &[u8]) -> Revision {
    let mut input = b"rustollama-historical-blocks-v1\0".to_vec();
    input.extend_from_slice(bytes);
    digest(&input)
}
impl Conversation {
    /// Explicit host export. Model text may contain sensitive content; host
    /// must apply storage consent, retention and confidentiality policy.
    pub fn export_history(&self, user: &OwnerId) -> Result<Export, Error> {
        if &self.scope.owner != user {
            return Err(Error::Scope);
        }
        let mut blocks = Vec::new();
        for b in self.blocks(user, 0, MAX_TURNS)? {
            let content = match &b.content {
                Content::Visual(body) => HistoricalContent::Visual {
                    body: body.clone(),
                    original_provenance: b.provenance,
                    original_evidence: b.evidence.iter().map(|e| e.as_str().to_owned()).collect(),
                },
                Content::Question { spec, .. } => HistoricalContent::Question {
                    reason: spec.reason.clone(),
                    prompts: spec.questions.iter().map(|q| q.prompt.clone()).collect(),
                },
            };
            blocks.push(HistoricalBlock {
                turn: b.key.context.turn,
                workspace_revision: b.key.context.workspace_revision,
                block: b.key.block.clone(),
                revision: b.key.revision,
                content,
            });
        }
        let wire = Wire {
            version: 1,
            identity: Identity::new(&self.scope, &self.run)?,
            blocks,
        };
        validate(&wire)?;
        let bytes = serde_json::to_vec(&wire).map_err(|_| Error::Schema)?;
        if bytes.len() > MAX_ARCHIVE {
            return Err(Error::Size);
        }
        Ok(Export {
            digest: checksum(&bytes),
            bytes,
        })
    }
}
fn validate(w: &Wire) -> Result<(), Error> {
    if w.version != 1 || w.blocks.len() > MAX_TURNS * MAX_BLOCKS {
        return Err(Error::Bounds);
    }
    let mut seen = BTreeSet::new();
    let mut turns: BTreeMap<u32, (Revision, usize)> = BTreeMap::new();
    let mut last_turn = 0;
    for b in &w.blocks {
        if b.turn == 0
            || b.turn < last_turn
            || b.revision == 0
            || !valid(b.workspace_revision)
            || !id(&b.block)
            || !seen.insert((b.turn, &b.block))
        {
            return Err(Error::Schema);
        }
        last_turn = b.turn;
        let entry = turns.entry(b.turn).or_insert((b.workspace_revision, 0));
        entry.1 += 1;
        if entry.0 != b.workspace_revision || entry.1 > MAX_BLOCKS || turns.len() > MAX_TURNS {
            return Err(Error::Bounds);
        }
        match &b.content {
            HistoricalContent::Visual {
                body,
                original_provenance,
                original_evidence,
            } => {
                body.fingerprint()?;
                if original_evidence.len() > 32
                    || original_provenance.needs_evidence() != !original_evidence.is_empty()
                    || original_evidence.iter().any(|e| !id(e))
                    || original_evidence.iter().collect::<BTreeSet<_>>().len()
                        != original_evidence.len()
                {
                    return Err(Error::Reference);
                }
            }
            HistoricalContent::Question { reason, prompts } => {
                if !text(reason, 2048)
                    || prompts.is_empty()
                    || prompts.len() > 8
                    || prompts.iter().any(|p| !text(p, 1024))
                {
                    return Err(Error::Schema);
                }
            }
        }
    }
    Ok(())
}
impl Archive {
    /// Digest detects corruption only; it is not authentication. Caller must
    /// authenticate the independent digest and bind the actual storage row.
    pub fn decode(
        bytes: &[u8],
        expected_digest: Revision,
        scope: &Scope,
        run: &RunId,
        user: &OwnerId,
    ) -> Result<Self, Error> {
        if &scope.owner != user {
            return Err(Error::Scope);
        }
        if bytes.is_empty() || bytes.len() > MAX_ARCHIVE {
            return Err(Error::Size);
        }
        if checksum(bytes) != expected_digest {
            return Err(Error::Reference);
        }
        let wire: Wire = serde_json::from_slice(bytes).map_err(|_| Error::Schema)?;
        if wire.identity != Identity::new(scope, run)? {
            return Err(Error::Scope);
        }
        validate(&wire)?;
        Ok(Self {
            blocks: wire.blocks,
        })
    }
    /// Read-only, bounded page. No conversion into Store, question key or
    /// active tool/clipboard action exists.
    pub fn page(&self, offset: usize, limit: usize) -> Result<&[HistoricalBlock], Error> {
        if !(1..=128).contains(&limit) || offset > self.blocks.len() {
            return Err(Error::Bounds);
        }
        Ok(&self.blocks[offset..offset.saturating_add(limit).min(self.blocks.len())])
    }
    pub fn len(&self) -> usize {
        self.blocks.len()
    }
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }
}
