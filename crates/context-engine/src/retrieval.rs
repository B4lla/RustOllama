//! F09 laboratory: in-memory, local-only text references. The trusted host
//! supplies already-authorized bytes, classification and current grants.
//! No filesystem, MIME sniffer, tokenizer, secret scanner or model access.
use crate::{Hash, Scope};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, ops::Range};

pub const CONTRACT_VERSION: u16 = 1;
const MAX_INDEX_BYTES: usize = 16 * 1024 * 1024;
const MAX_SOURCES: usize = 4096;
const MAX_CHUNKS: usize = 32768;
const MAX_PATH_BYTES: usize = 1024;
const MAX_QUERY_BYTES: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Denied,
    Stale,
    Missing,
    Capacity,
    UnsupportedText,
}

/// These are lab ceilings, not product defaults. The caller must set limits.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub source_bytes: usize,
    pub index_bytes: usize,
    pub chunk_bytes: usize,
    pub chunk_lines: usize,
    pub sources: usize,
    pub chunks: usize,
}

impl Limits {
    fn valid(self) -> bool {
        self.chunk_bytes > 0
            && self.chunk_bytes <= self.source_bytes
            && self.source_bytes <= self.index_bytes
            && self.index_bytes <= MAX_INDEX_BYTES
            && (1..=MAX_CHUNKS).contains(&self.chunk_lines)
            && (1..=MAX_SOURCES).contains(&self.sources)
            && (1..=MAX_CHUNKS).contains(&self.chunks)
    }
}

/// Opaque normalized relative label, NOT a filesystem path or permission.
/// Conservative subset until platform-specific path identity is defined.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Label(String);

impl Label {
    pub fn parse(label: &str) -> Result<Self, Error> {
        if label.is_empty()
            || label.len() > MAX_PATH_BYTES
            || label
                .chars()
                .any(|c| c.is_control() || matches!(c, '\\' | ':'))
            || label.split('/').any(|p| {
                p.is_empty() || p == "." || p == ".." || p.ends_with(' ') || p.ends_with('.')
            })
        {
            return Err(Error::Invalid);
        }
        Ok(Self(label.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Host classification only. Unclassified, ignored and sensitive input fails closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admission {
    ApprovedLocalText,
    Unknown,
    Ignored,
    Sensitive,
}

/// Hash of exact bytes (including CRLF), not of a normalized rendering.
pub fn content_hash(bytes: &[u8]) -> Hash {
    Sha256::digest(bytes).into()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceRef {
    pub label: Label,
    pub hash: Hash,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkRef {
    source: SourceRef,
    first_line: usize,
    last_line: usize,
    bytes: Range<usize>,
}

impl ChunkRef {
    pub fn source(&self) -> &SourceRef {
        &self.source
    }

    /// One-based, inclusive, physical LF-delimited lines.
    pub fn lines(&self) -> (usize, usize) {
        (self.first_line, self.last_line)
    }

    /// Zero-based half-open range of original UTF-8 bytes.
    pub fn byte_range(&self) -> Range<usize> {
        self.bytes.clone()
    }
}

struct Source {
    hash: Hash,
    text: String,
    chunks: Vec<ChunkRef>,
}

#[derive(Debug, Clone, Copy)]
pub struct QueryBudget {
    pub bytes: usize,
    pub chunks: usize,
}

impl QueryBudget {
    fn validate(self, limits: Limits) -> Result<(), Error> {
        if self.bytes == 0
            || self.bytes > limits.index_bytes
            || self.chunks == 0
            || self.chunks > limits.chunks
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}

/// Metadata only: search results don't include source text.
#[derive(Debug)]
pub struct Selection {
    scope: Scope,
    revision: u64,
    refs: Vec<ChunkRef>,
    bytes: usize,
    omitted: usize,
}

impl Selection {
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn references(&self) -> &[ChunkRef] {
        &self.refs
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Matching chunks omitted by the byte/chunk budget, authorized sources only.
    pub fn omitted(&self) -> usize {
        self.omitted
    }
}

/// No Debug: source payload must not be logged accidentally.
pub struct Fragment<'a> {
    pub reference: &'a ChunkRef,
    pub text: &'a str,
}

pub struct Index {
    scope: Scope,
    limits: Limits,
    revision: u64,
    bytes: usize,
    chunks: usize,
    sources: BTreeMap<Label, Source>,
}

impl Index {
    pub fn new(scope: Scope, limits: Limits) -> Result<Self, Error> {
        if !limits.valid() {
            return Err(Error::Invalid);
        }
        Ok(Self {
            scope,
            limits,
            revision: 0,
            bytes: 0,
            chunks: 0,
            sources: BTreeMap::new(),
        })
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    fn check(&self, scope: &Scope, revision: u64) -> Result<(), Error> {
        if scope != &self.scope {
            return Err(Error::Denied);
        }
        if revision != self.revision {
            return Err(Error::Stale);
        }
        Ok(())
    }

    /// Insert or replace a single host-approved text snapshot. No partial
    /// update on capacity, stale revision, or invalid text. A rejected update
    /// leaves old data intact; host must revoke its grant/remove it on changes.
    pub fn upsert(
        &mut self,
        scope: &Scope,
        revision: u64,
        label: Label,
        admission: Admission,
        bytes: &[u8],
    ) -> Result<SourceRef, Error> {
        self.check(scope, revision)?;
        if admission != Admission::ApprovedLocalText {
            return Err(Error::Denied);
        }
        if bytes.len() > self.limits.source_bytes {
            return Err(Error::Capacity);
        }
        let text = std::str::from_utf8(bytes).map_err(|_| Error::UnsupportedText)?;
        if text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
        {
            return Err(Error::UnsupportedText);
        }
        let old = self.sources.get(&label);
        let hash = content_hash(bytes);
        let reference = SourceRef {
            label: label.clone(),
            hash,
        };
        if old.is_some_and(|s| s.hash == hash && s.text == text) {
            return Ok(reference);
        }
        if old.is_none() && self.sources.len() >= self.limits.sources {
            return Err(Error::Capacity);
        }
        let next_bytes = self.bytes - old.map_or(0, |s| s.text.len()) + bytes.len();
        if next_bytes > self.limits.index_bytes {
            return Err(Error::Capacity);
        }
        let remaining_chunks =
            self.limits.chunks - (self.chunks - old.map_or(0, |s| s.chunks.len()));
        let chunks = split(text, &reference, self.limits, remaining_chunks)?;
        let next_chunks = self.chunks - old.map_or(0, |s| s.chunks.len()) + chunks.len();
        let next_revision = self.revision.checked_add(1).ok_or(Error::Capacity)?;
        self.sources.insert(
            label,
            Source {
                hash,
                text: text.to_owned(),
                chunks,
            },
        );
        self.bytes = next_bytes;
        self.chunks = next_chunks;
        self.revision = next_revision;
        Ok(reference)
    }

    /// Remove on file change/revocation even if the new version is invalid.
    pub fn remove(&mut self, scope: &Scope, revision: u64, label: &Label) -> Result<(), Error> {
        self.check(scope, revision)?;
        let next_revision = self.revision.checked_add(1).ok_or(Error::Capacity)?;
        let old = self.sources.remove(label).ok_or(Error::Missing)?;
        self.bytes -= old.text.len();
        self.chunks -= old.chunks.len();
        self.revision = next_revision;
        Ok(())
    }

    /// Validate every exact label+hash grant before exposing any result.
    fn grants<'a>(
        &'a self,
        allowed: &[SourceRef],
    ) -> Result<BTreeMap<&'a Label, &'a Source>, Error> {
        if allowed.len() > self.limits.sources {
            return Err(Error::Capacity);
        }
        let mut sources = BTreeMap::new();
        for grant in allowed {
            let (label, source) = self
                .sources
                .get_key_value(&grant.label)
                .ok_or(Error::Stale)?;
            if source.hash != grant.hash {
                return Err(Error::Stale);
            }
            if sources.insert(label, source).is_some() {
                return Err(Error::Invalid);
            }
        }
        Ok(sources)
    }

    /// Literal case-sensitive search within chunks, deterministic label/line order.
    /// No ranking or cross-chunk matches. Empty allowlist yields no results.
    pub fn search(
        &self,
        scope: &Scope,
        revision: u64,
        allowed: &[SourceRef],
        query: &str,
        budget: QueryBudget,
    ) -> Result<Selection, Error> {
        self.check(scope, revision)?;
        budget.validate(self.limits)?;
        if query.trim().is_empty()
            || query.len() > MAX_QUERY_BYTES
            || query.chars().any(char::is_control)
        {
            return Err(Error::Invalid);
        }
        let sources = self.grants(allowed)?;
        let mut selection = Selection {
            scope: scope.clone(),
            revision,
            refs: Vec::new(),
            bytes: 0,
            omitted: 0,
        };
        for source in sources.values() {
            for chunk in &source.chunks {
                let text = source.text.get(chunk.bytes.clone()).ok_or(Error::Invalid)?;
                if !text.contains(query) {
                    continue;
                }
                if selection.refs.len() >= budget.chunks
                    || text.len() > budget.bytes - selection.bytes
                {
                    selection.omitted += 1;
                    continue;
                }
                selection.bytes += text.len();
                selection.refs.push(chunk.clone());
            }
        }
        Ok(selection)
    }

    /// Recheck current grants, scope, revision and references. Borrows bytes
    /// so the index cannot be mutated while the caller holds these fragments.
    /// Host must still revalidate external file state and measure final tokens.
    pub fn materialize<'a>(
        &'a self,
        scope: &Scope,
        allowed: &[SourceRef],
        selection: &'a Selection,
        budget: QueryBudget,
    ) -> Result<Vec<Fragment<'a>>, Error> {
        self.check(scope, selection.revision)?;
        if &selection.scope != scope {
            return Err(Error::Denied);
        }
        budget.validate(self.limits)?;
        if selection.bytes > budget.bytes || selection.refs.len() > budget.chunks {
            return Err(Error::Capacity);
        }
        let sources = self.grants(allowed)?;
        let mut result = Vec::with_capacity(selection.refs.len());
        for reference in &selection.refs {
            let source = sources.get(&reference.source.label).ok_or(Error::Denied)?;
            if source.hash != reference.source.hash {
                return Err(Error::Stale);
            }
            let pos = source
                .chunks
                .binary_search_by_key(&reference.first_line, |c| c.first_line)
                .map_err(|_| Error::Stale)?;
            if source.chunks.get(pos) != Some(reference) {
                return Err(Error::Stale);
            }
            let text = source
                .text
                .get(reference.bytes.clone())
                .ok_or(Error::Invalid)?;
            result.push(Fragment { reference, text });
        }
        Ok(result)
    }
}

fn split(
    text: &str,
    source: &SourceRef,
    limits: Limits,
    cap: usize,
) -> Result<Vec<ChunkRef>, Error> {
    let mut chunks = Vec::new();
    let (mut start, mut end, mut first, mut count) = (0, 0, 1, 0);
    for line in text.split_inclusive('\n') {
        if line.len() > limits.chunk_bytes {
            return Err(Error::Capacity);
        }
        if count == limits.chunk_lines || end - start + line.len() > limits.chunk_bytes {
            push(&mut chunks, source, start..end, first, count, cap)?;
            first += count;
            start = end;
            count = 0;
        }
        end += line.len();
        count += 1;
    }
    if count > 0 {
        push(&mut chunks, source, start..end, first, count, cap)?;
    }
    Ok(chunks)
}

fn push(
    chunks: &mut Vec<ChunkRef>,
    source: &SourceRef,
    bytes: Range<usize>,
    first: usize,
    count: usize,
    cap: usize,
) -> Result<(), Error> {
    if chunks.len() >= cap {
        return Err(Error::Capacity);
    }
    chunks.push(ChunkRef {
        source: source.clone(),
        first_line: first,
        last_line: first + count - 1,
        bytes,
    });
    Ok(())
}
