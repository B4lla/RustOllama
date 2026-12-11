//! F09 laboratory: in-memory, local-only text references. The trusted host
//! supplies already-authorized bytes, classification and current grants.
//! No filesystem, MIME sniffer, tokenizer, secret scanner or model access.
use crate::{Hash, Scope};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

pub const CONTRACT_VERSION: u16 = 1;
const MAX_INDEX_BYTES: usize = 16 * 1024 * 1024;
const MAX_SOURCES: usize = 4096;
const MAX_CHUNKS: usize = 32768;
const MAX_PATH_BYTES: usize = 1024;
const MAX_QUERY_BYTES: usize = 1024;
const MAX_QUERY_TERMS: usize = 32;
const MAX_RANK_WORK: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Denied,
    Stale,
    Missing,
    Capacity,
    Cancelled,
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
    pub(super) fn valid(self) -> bool {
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
    first_byte_column: usize,
    last_byte_column_exclusive: usize,
}

impl ChunkRef {
    pub fn source(&self) -> &SourceRef {
        &self.source
    }

    /// One-based, inclusive, physical LF-delimited lines.
    pub fn lines(&self) -> (usize, usize) {
        (self.first_line, self.last_line)
    }

    /// One-based UTF-8 byte column of the first byte and exclusive end column
    /// on the final physical line. Not display columns or original UTF-16 offsets.
    pub fn byte_columns(&self) -> (usize, usize) {
        (self.first_byte_column, self.last_byte_column_exclusive)
    }

    /// Zero-based half-open range of indexed UTF-8 bytes.
    pub fn byte_range(&self) -> Range<usize> {
        self.bytes.clone()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chunking {
    WholeLines,
    SplitLongLines,
}

struct Source {
    hash: Hash,
    text: String,
    chunks: Vec<ChunkRef>,
    chunking: Chunking,
}

#[derive(Debug, Clone, Copy)]
pub struct QueryBudget {
    pub bytes: usize,
    pub chunks: usize,
}

impl QueryBudget {
    pub(super) fn validate(self, limits: Limits) -> Result<(), Error> {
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

/// Exact, already resolved local references. Folder labels are segment
/// prefixes, not path globs. No filesystem discovery or implied authority.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    File(SourceRef),
    Folder(Label),
    Lines {
        source: SourceRef,
        first: usize,
        last: usize,
    },
}
const MAX_TARGETS: usize = 128;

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
        self.upsert_with_chunking(
            scope,
            revision,
            label,
            admission,
            bytes,
            Chunking::WholeLines,
        )
    }

    /// Explicit opt-in for oversized lines. No change to legacy whole-line
    /// callers. Each fragment has exact nonoverlapping UTF-8 byte coordinates.
    pub fn upsert_with_chunking(
        &mut self,
        scope: &Scope,
        revision: u64,
        label: Label,
        admission: Admission,
        bytes: &[u8],
        chunking: Chunking,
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
        if old.is_some_and(|s| s.hash == hash && s.text == text && s.chunking == chunking) {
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
        let chunks = split(text, &reference, self.limits, remaining_chunks, chunking)?;
        let next_chunks = self.chunks - old.map_or(0, |s| s.chunks.len()) + chunks.len();
        let next_revision = self.revision.checked_add(1).ok_or(Error::Capacity)?;
        self.sources.insert(
            label,
            Source {
                hash,
                text: text.to_owned(),
                chunks,
                chunking,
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

    /// Atomically withdraw exact references on a trusted host's invalidation
    /// request. Revocation does not require the read grant being withdrawn.
    /// No partial deletion on stale, duplicate or wrong-scope inputs.
    pub fn invalidate_sources(
        &mut self,
        scope: &Scope,
        revision: u64,
        sources: &[SourceRef],
    ) -> Result<usize, Error> {
        self.check(scope, revision)?;
        if sources.is_empty() || sources.len() > self.limits.sources {
            return Err(Error::Invalid);
        }
        let mut labels = BTreeSet::new();
        for r in sources {
            if !labels.insert(r.label.clone()) {
                return Err(Error::Invalid);
            }
            let source = self.sources.get(&r.label).ok_or(Error::Stale)?;
            if source.hash != r.hash {
                return Err(Error::Stale);
            }
        }
        let next = self.revision.checked_add(1).ok_or(Error::Capacity)?;
        // All referenced entries were checked under this exclusive borrow.
        for label in &labels {
            if let Some(old) = self.sources.remove(label) {
                self.bytes -= old.text.len();
                self.chunks -= old.chunks.len();
            }
        }
        self.revision = next;
        Ok(labels.len())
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

    /// Preview explicit @file, @folder and line selections. All exact file
    /// targets must have a current grant; folder targets see only authorized
    /// descendants. Deduplicate overlapping targets before applying budgets.
    /// Line targets select intersecting whole chunks (context may include
    /// adjacent lines); returned metadata discloses the actual range.
    pub fn select_targets(
        &self,
        scope: &Scope,
        revision: u64,
        allowed: &[SourceRef],
        targets: &[Target],
        budget: QueryBudget,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<Selection, Error> {
        self.check(scope, revision)?;
        budget.validate(self.limits)?;
        if targets.is_empty() || targets.len() > MAX_TARGETS {
            return Err(Error::Invalid);
        }
        let sources = self.grants(allowed)?;
        if cancelled() {
            return Err(Error::Cancelled);
        }
        for target in targets {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            let exact = match target {
                Target::File(r) => Some((r, None)),
                Target::Lines {
                    source,
                    first,
                    last,
                } => {
                    if *first == 0 || last < first {
                        return Err(Error::Invalid);
                    }
                    Some((source, Some((*first, *last))))
                }
                Target::Folder(_) => None,
            };
            if let Some((r, lines)) = exact {
                let s = sources.get(&r.label).ok_or(Error::Denied)?;
                if s.hash != r.hash {
                    return Err(Error::Stale);
                }
                if let Some((_, last)) = lines {
                    if s.chunks.last().is_none_or(|c| last > c.last_line) {
                        return Err(Error::Missing);
                    }
                }
            }
        }
        let mut selection = Selection {
            scope: scope.clone(),
            revision,
            refs: Vec::new(),
            bytes: 0,
            omitted: 0,
        };
        for (label, source) in sources {
            for chunk in &source.chunks {
                if cancelled() {
                    return Err(Error::Cancelled);
                }
                let selected = targets.iter().any(|target| match target {
                    Target::File(r) => &r.label == label,
                    Target::Folder(f) => label
                        .as_str()
                        .strip_prefix(f.as_str())
                        .is_some_and(|p| p.starts_with('/')),
                    Target::Lines {
                        source,
                        first,
                        last,
                    } => {
                        &source.label == label
                            && chunk.first_line <= *last
                            && chunk.last_line >= *first
                    }
                });
                if !selected {
                    continue;
                }
                let len = chunk.bytes.len();
                if selection.refs.len() >= budget.chunks || len > budget.bytes - selection.bytes {
                    selection.omitted += 1;
                    continue;
                }
                selection.bytes += len;
                selection.refs.push(chunk.clone());
            }
        }
        Ok(selection)
    }

    /// Local BM25 candidate over authorized chunks only, with deterministic
    /// ties and cooperative cancellation. Not FTS5, embeddings, or token counts.
    // Keep scope, revision, grants, budget and cancellation explicit.
    #[allow(clippy::too_many_arguments)]
    pub fn search_ranked(
        &self,
        scope: &Scope,
        revision: u64,
        allowed: &[SourceRef],
        folder: Option<&Label>,
        query: &str,
        budget: QueryBudget,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<Selection, Error> {
        self.check(scope, revision)?;
        budget.validate(self.limits)?;
        if query.len() > MAX_QUERY_BYTES || query.chars().any(char::is_control) {
            return Err(Error::Invalid);
        }
        let terms: BTreeSet<String> = words(query).map(str::to_lowercase).collect();
        if terms.is_empty() || terms.len() > MAX_QUERY_TERMS {
            return Err(Error::Invalid);
        }
        let sources = self.grants(allowed)?;
        if cancelled() {
            return Err(Error::Cancelled);
        }
        let mut documents = Vec::new();
        let mut df = BTreeMap::<&str, usize>::new();
        let mut total_words = 0usize;
        let mut work = 0usize;
        for (label, source) in sources {
            if folder.is_some_and(|f| {
                !label
                    .as_str()
                    .strip_prefix(f.as_str())
                    .is_some_and(|p| p.starts_with('/'))
            }) {
                continue;
            }
            for chunk in &source.chunks {
                if cancelled() {
                    return Err(Error::Cancelled);
                }
                let text = source.text.get(chunk.bytes.clone()).ok_or(Error::Invalid)?;
                let mut counts = BTreeMap::<&str, usize>::new();
                let mut length = 0usize;
                for word in words(text) {
                    work = work.checked_add(word.len()).ok_or(Error::Capacity)?;
                    if work > MAX_RANK_WORK {
                        return Err(Error::Capacity);
                    }
                    if length % 256 == 0 && cancelled() {
                        return Err(Error::Cancelled);
                    }
                    length += 1;
                    if let Some(term) = terms.get(&word.to_lowercase()) {
                        *counts.entry(term.as_str()).or_default() += 1;
                    }
                }
                total_words += length;
                for term in counts.keys() {
                    *df.entry(term).or_default() += 1;
                }
                documents.push((chunk, length, counts));
            }
        }
        let mut selection = Selection {
            scope: scope.clone(),
            revision,
            refs: Vec::new(),
            bytes: 0,
            omitted: 0,
        };
        if documents.is_empty() || total_words == 0 {
            return Ok(selection);
        }
        let n = documents.len() as f64;
        let avg = total_words as f64 / n;
        let mut ranked = Vec::new();
        // BM25 k1=1.2, b=0.75: provisional ranking parameters.
        for (chunk, length, counts) in documents {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            let mut score = 0.0;
            for (term, tf) in counts {
                let freq = *df.get(term).ok_or(Error::Invalid)? as f64;
                let idf = (1.0 + (n - freq + 0.5) / (freq + 0.5)).ln();
                let tf = tf as f64;
                score += idf * tf * 2.2 / (tf + 1.2 * (0.25 + 0.75 * length as f64 / avg));
            }
            if score > 0.0 {
                ranked.push((chunk, score));
            }
        }
        ranked.sort_by(|(a, x), (b, y)| {
            y.total_cmp(x)
                .then_with(|| a.source.label.cmp(&b.source.label))
                .then_with(|| a.bytes.start.cmp(&b.bytes.start))
        });
        for (chunk, _) in ranked {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            let len = chunk.bytes.len();
            if selection.refs.len() >= budget.chunks || len > budget.bytes - selection.bytes {
                selection.omitted += 1;
                continue;
            }
            selection.bytes += len;
            selection.refs.push(chunk.clone());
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
                .binary_search_by_key(&reference.bytes.start, |c| c.bytes.start)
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

fn words(text: &str) -> impl Iterator<Item = &str> + '_ {
    text.split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|w| !w.is_empty())
}

pub(super) fn split(
    text: &str,
    source: &SourceRef,
    limits: Limits,
    cap: usize,
    mode: Chunking,
) -> Result<Vec<ChunkRef>, Error> {
    let mut chunks = Vec::new();
    let (mut start, mut end, mut first, mut count, mut last_len) = (0, 0, 1, 0, 0);
    for line in text.split_inclusive('\n') {
        if line.len() > limits.chunk_bytes {
            if mode == Chunking::WholeLines {
                return Err(Error::Capacity);
            }
            if count > 0 {
                push(
                    &mut chunks,
                    source,
                    start..end,
                    first,
                    count,
                    (1, last_len + 1),
                    cap,
                )?;
                first += count;
                count = 0;
            }
            let mut offset = 0;
            while offset < line.len() {
                let mut next = (offset + limits.chunk_bytes).min(line.len());
                while next > offset && !line.is_char_boundary(next) {
                    next -= 1;
                }
                if next == offset {
                    return Err(Error::Capacity);
                }
                push(
                    &mut chunks,
                    source,
                    (end + offset)..(end + next),
                    first,
                    1,
                    (offset + 1, next + 1),
                    cap,
                )?;
                offset = next;
            }
            end += line.len();
            start = end;
            first += 1;
            continue;
        }
        if count == limits.chunk_lines || end - start + line.len() > limits.chunk_bytes {
            push(
                &mut chunks,
                source,
                start..end,
                first,
                count,
                (1, last_len + 1),
                cap,
            )?;
            first += count;
            start = end;
            count = 0;
        }
        end += line.len();
        last_len = line.len();
        count += 1;
    }
    if count > 0 {
        push(
            &mut chunks,
            source,
            start..end,
            first,
            count,
            (1, last_len + 1),
            cap,
        )?;
    }
    Ok(chunks)
}

fn push(
    chunks: &mut Vec<ChunkRef>,
    source: &SourceRef,
    bytes: Range<usize>,
    first: usize,
    count: usize,
    columns: (usize, usize),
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
        first_byte_column: columns.0,
        last_byte_column_exclusive: columns.1,
    });
    Ok(())
}

/// Prefer complete non-overlapping declarations that fit the existing caps.
/// Oversized parents are skipped so fitting nested declarations can be used.
/// Gaps and oversized declarations use normal UTF-8 fragmentation. No bytes
/// are omitted or duplicated; coordinates remain absolute in the source.
#[cfg(all(feature = "fts-lab", feature = "syntax-lab"))]
pub(super) fn split_structured(
    text: &str,
    source: &SourceRef,
    limits: Limits,
    cap: usize,
    mut ranges: Vec<Range<usize>>,
    mut cancelled: impl FnMut() -> bool,
) -> Result<Vec<ChunkRef>, Error> {
    if !limits.valid() || ranges.len() > 32768 {
        return Err(Error::Capacity);
    }
    ranges.sort_by(|a, b| a.start.cmp(&b.start).then_with(|| b.end.cmp(&a.end)));
    let mut result = Vec::new();
    let (mut offset, mut line, mut column) = (0usize, 1usize, 1usize);
    for range in ranges {
        if cancelled() {
            return Err(Error::Cancelled);
        }
        let body = text.get(range.clone()).ok_or(Error::Invalid)?;
        if range.is_empty() {
            return Err(Error::Invalid);
        }
        if range.start < offset
            || body.len() > limits.chunk_bytes
            || body
                .split_inclusive('\n')
                .take(limits.chunk_lines + 1)
                .count()
                > limits.chunk_lines
        {
            continue;
        }
        append_region(
            text,
            source,
            limits,
            cap,
            offset..range.start,
            &mut line,
            &mut column,
            &mut result,
        )?;
        append_region(
            text,
            source,
            limits,
            cap,
            range.clone(),
            &mut line,
            &mut column,
            &mut result,
        )?;
        offset = range.end;
    }
    append_region(
        text,
        source,
        limits,
        cap,
        offset..text.len(),
        &mut line,
        &mut column,
        &mut result,
    )?;
    if cancelled() {
        return Err(Error::Cancelled);
    }
    Ok(result)
}
#[cfg(all(feature = "fts-lab", feature = "syntax-lab"))]
fn append_region(
    text: &str,
    source: &SourceRef,
    limits: Limits,
    cap: usize,
    range: Range<usize>,
    line: &mut usize,
    column: &mut usize,
    out: &mut Vec<ChunkRef>,
) -> Result<(), Error> {
    let region = text.get(range.clone()).ok_or(Error::Invalid)?;
    let pieces = split(
        region,
        source,
        limits,
        cap.checked_sub(out.len()).ok_or(Error::Capacity)?,
        Chunking::SplitLongLines,
    )?;
    for mut piece in pieces {
        let body = region.get(piece.bytes.clone()).ok_or(Error::Invalid)?;
        piece.bytes = (range.start + piece.bytes.start)..(range.start + piece.bytes.end);
        piece.first_line = *line;
        piece.first_byte_column = *column;
        for b in body.bytes() {
            piece.last_line = *line;
            piece.last_byte_column_exclusive = *column + 1;
            if b == b'\n' {
                *line += 1;
                *column = 1;
            } else {
                *column += 1;
            }
        }
        out.push(piece);
    }
    Ok(())
}
