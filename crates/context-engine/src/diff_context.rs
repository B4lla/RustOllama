//! @diff handoff for a trusted host's complete per-file Git hunk capture.
//! This is not a Git parser, checkout, diff generator or authorization service.
//! The F08 review parser supplies validated hunk boundaries; no Git execution.
use crate::retrieval::{Label, SourceRef, content_hash};
use crate::{Category, Confidentiality, Hash, Item, Scope};
use ai_domain::{EvidenceId, Observation};
use sha2::{Digest, Sha256};
use std::ops::Range;
const MAX_CAPTURE: usize = 1024 * 1024;
const MAX_HUNKS: usize = 4096;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Denied,
    Stale,
    Capacity,
    Missing,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Comparison {
    Staged,
    Working,
    Commits,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub repository: Hash,
    pub base_snapshot: Hash,
    pub target_snapshot: Hash,
    pub comparison: Comparison,
    pub old_path: Option<Label>,
    pub new_path: Option<Label>,
    pub capture: Hash,
}
pub struct Grant<'a> {
    pub scope: &'a Scope,
    pub revision: u64,
    pub identity: &'a Identity,
    pub approved_local: bool,
}
/// Exact half-open range into raw UTF-8 capture, supplied by reviewed parser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    pub bytes: Range<usize>,
    pub old_start: u64,
    pub old_count: u64,
    pub new_start: u64,
    pub new_count: u64,
}
pub struct Capture {
    scope: Scope,
    revision: u64,
    identity: Identity,
    hunks: Vec<Hunk>,
}
fn field(h: &mut Sha256, b: &[u8]) {
    h.update((b.len() as u64).to_le_bytes());
    h.update(b);
}
impl Capture {
    pub fn new(
        scope: &Scope,
        revision: u64,
        identity: &Identity,
        g: &Grant<'_>,
        raw: &str,
        hunks: Vec<Hunk>,
    ) -> Result<Self, Error> {
        if scope != g.scope || !g.approved_local {
            return Err(Error::Denied);
        }
        if revision != g.revision
            || identity != g.identity
            || content_hash(raw.as_bytes()) != identity.capture
        {
            return Err(Error::Stale);
        }
        if [
            identity.repository,
            identity.base_snapshot,
            identity.target_snapshot,
        ]
        .contains(&[0; 32])
            || (identity.old_path.is_none() && identity.new_path.is_none())
            || hunks.is_empty()
        {
            return Err(Error::Invalid);
        }
        if raw.len() > MAX_CAPTURE || hunks.len() > MAX_HUNKS {
            return Err(Error::Capacity);
        }
        if raw
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        {
            return Err(Error::Invalid);
        }
        let mut end = 0;
        for h in &hunks {
            if h.bytes.start != end
                || h.bytes.is_empty()
                || (h.old_count == 0 && h.new_count == 0)
                || (h.old_count > 0 && h.old_start == 0)
                || (h.new_count > 0 && h.new_start == 0)
                || h.old_start.checked_add(h.old_count).is_none()
                || h.new_start.checked_add(h.new_count).is_none()
            {
                return Err(Error::Invalid);
            }
            let part = raw.get(h.bytes.clone()).ok_or(Error::Invalid)?;
            if !part.starts_with("@@ ") || (h.bytes.end < raw.len() && !part.ends_with('\n')) {
                return Err(Error::Invalid);
            }
            end = h.bytes.end;
        }
        // Per-file hunk-only capture, no headers/binary/combined hunks.
        // Host parser must verify contents/counts; framing check alone is not proof.
        if end != raw.len() {
            return Err(Error::Invalid);
        }
        Ok(Self {
            scope: scope.clone(),
            revision,
            identity: identity.clone(),
            hunks,
        })
    }
    fn check(&self, g: &Grant<'_>, raw: &str) -> Result<(), Error> {
        if g.scope != &self.scope || !g.approved_local {
            return Err(Error::Denied);
        }
        if g.revision != self.revision
            || g.identity != &self.identity
            || content_hash(raw.as_bytes()) != self.identity.capture
        {
            return Err(Error::Stale);
        }
        Ok(())
    }
    /// Full hunks only. Preserve caller order and never silently truncate.
    /// No implicit inclusion of all changed files.
    pub fn select<'a>(
        &self,
        g: &Grant<'_>,
        raw: &'a str,
        indices: &[usize],
        max_bytes: usize,
        max_hunks: usize,
        evidence: EvidenceId,
    ) -> Result<Vec<Prepared<'a>>, Error> {
        self.check(g, raw)?;
        if max_bytes == 0
            || max_bytes > MAX_CAPTURE
            || max_hunks == 0
            || max_hunks > MAX_HUNKS
            || indices.is_empty()
        {
            return Err(Error::Invalid);
        }
        if indices.len() > max_hunks {
            return Err(Error::Capacity);
        }
        let mut seen = std::collections::BTreeSet::new();
        let mut total = 0usize;
        let mut result = Vec::new();
        for &idx in indices {
            if !seen.insert(idx) {
                return Err(Error::Invalid);
            }
            let h = self.hunks.get(idx).ok_or(Error::Missing)?;
            let text = raw.get(h.bytes.clone()).ok_or(Error::Invalid)?;
            total = total.checked_add(text.len()).ok_or(Error::Capacity)?;
            if total > max_bytes {
                return Err(Error::Capacity);
            }
            let mut digest = Sha256::new();
            digest.update(b"f09-diff-context-v1");
            for id in [
                self.scope.owner.as_str(),
                self.scope.workspace.as_str(),
                self.scope.project.as_ref().map_or("", |p| p.as_str()),
                self.scope.conversation.as_str(),
            ] {
                field(&mut digest, id.as_bytes());
            }
            digest.update(self.revision.to_le_bytes());
            digest.update(self.identity.repository);
            digest.update(self.identity.base_snapshot);
            digest.update(self.identity.target_snapshot);
            digest.update([match self.identity.comparison {
                Comparison::Staged => 1,
                Comparison::Working => 2,
                Comparison::Commits => 3,
            }]);
            for path in [&self.identity.old_path, &self.identity.new_path] {
                field(
                    &mut digest,
                    path.as_ref().map_or("", Label::as_str).as_bytes(),
                );
            }
            digest.update(self.identity.capture);
            digest.update((h.bytes.start as u64).to_le_bytes());
            digest.update((h.bytes.end as u64).to_le_bytes());
            let item = Item {
                id: format!("diff-{:x}", digest.finalize()),
                category: Category::File,
                content: content_hash(text.as_bytes()),
                origin: evidence.clone(),
                bytes: text.len() as u64,
                pinned: false,
                critical: false,
                confidentiality: Confidentiality::LocalOnly,
                sources: Vec::new(),
                tokens: Observation::Unknown,
            };
            result.push(Prepared {
                identity: self.identity.clone(),
                hunk: h.clone(),
                item,
                text,
            });
        }
        Ok(result)
    }
    pub fn reference(&self, label: Label) -> SourceRef {
        SourceRef {
            label,
            hash: self.identity.capture,
        }
    }
}
pub struct Prepared<'a> {
    identity: Identity,
    hunk: Hunk,
    item: Item,
    text: &'a str,
}
impl<'a> Prepared<'a> {
    pub fn identity(&self) -> &Identity {
        &self.identity
    }
    pub fn hunk(&self) -> &Hunk {
        &self.hunk
    }
    pub fn item(&self) -> &Item {
        &self.item
    }
    pub fn text(&self) -> &'a str {
        self.text
    }
    pub fn into_item(self) -> Item {
        self.item
    }
}
