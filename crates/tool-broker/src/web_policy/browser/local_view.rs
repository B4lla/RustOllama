//! Human local-source panel. No HTML evaluation, links, OS paths, I/O or IPC.
use super::artifact::{self, Kind};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_DOCUMENTS: usize = 64;
pub const MAX_FILE_BYTES: usize = 512 * 1024;
pub const MAX_BUNDLE_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_PAGE_LINES: usize = 64;
const MAX_TABS: usize = 16;
const MAX_HISTORY: usize = 64;
const MAX_HITS: usize = 32;
const MAX_EXCERPT_BYTES: usize = 8192;
const MAX_STATIC_BYTES: usize = 32 * 1024;
const MAX_EXCERPT_LINES: usize = 32;
const MAX_DISPLAY_CHARS: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InvalidDocument,
    DuplicatePath,
    Integrity,
    Limit,
    UnknownDocument,
    UnknownTab,
    HistoryBoundary,
    InvalidRange,
    InvalidQuery,
}

impl Error {
    pub fn code(self) -> &'static str {
        match self {
            Self::InvalidDocument => "invalid_document",
            Self::DuplicatePath => "duplicate_path",
            Self::Integrity => "integrity",
            Self::Limit => "limit",
            Self::UnknownDocument => "unknown_document",
            Self::UnknownTab => "unknown_tab",
            Self::HistoryBoundary => "history_boundary",
            Self::InvalidRange => "invalid_range",
            Self::InvalidQuery => "invalid_query",
        }
    }
}

pub fn safe_path(path: &str) -> bool {
    artifact::path(path)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderKind {
    Text,
    MarkdownSource,
    CodeSource,
}

impl RenderKind {
    pub fn from_label(s: &str) -> Option<Self> {
        match s {
            "text" => Some(Self::Text),
            "markdown_source" => Some(Self::MarkdownSource),
            "code_source" => Some(Self::CodeSource),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::MarkdownSource => "markdown_source",
            Self::CodeSource => "code_source",
        }
    }
}

pub fn digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

pub struct Document {
    path: String,
    kind: RenderKind,
    content: String,
    digest: [u8; 32],
}

impl Document {
    pub fn reviewed(
        path: String,
        kind: RenderKind,
        data: Vec<u8>,
        expected: [u8; 32],
    ) -> Result<Self, Error> {
        if !safe_path(&path) || expected == [0; 32] {
            return Err(Error::InvalidDocument);
        }
        if data.len() > MAX_FILE_BYTES {
            return Err(Error::Limit);
        }
        let inert = match kind {
            RenderKind::Text => Kind::Text,
            RenderKind::MarkdownSource => Kind::Markdown,
            RenderKind::CodeSource => Kind::Code,
        };
        artifact::inert_text(inert, &data, expected).map_err(|e| match e {
            super::Error::Denied => Error::Integrity,
            _ => Error::InvalidDocument,
        })?;
        let content = String::from_utf8(data).map_err(|_| Error::InvalidDocument)?;
        Ok(Self {
            path,
            kind,
            content,
            digest: expected,
        })
    }

    pub fn byte_len(&self) -> usize {
        self.content.len()
    }

    pub fn path(&self) -> &str {
        &self.path
    }
    pub fn kind(&self) -> RenderKind {
        self.kind
    }
    pub fn hash(&self) -> [u8; 32] {
        self.digest
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabView<'a> {
    pub id: u64,
    pub path: &'a str,
    pub active: bool,
    pub can_back: bool,
    pub can_forward: bool,
}

struct Tab {
    history: Vec<usize>,
    cursor: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub number: usize,
    pub text: String,
    pub clipped: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page<'a> {
    pub path: &'a str,
    pub kind: RenderKind,
    pub total_lines: usize,
    pub lines: Vec<Line>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Matches {
    pub lines: Vec<usize>,
    pub more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit<'a> {
    pub path: &'a str,
    pub sha256: [u8; 32],
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleMatches<'a> {
    pub hits: Vec<SearchHit<'a>>,
    pub more: bool,
}

/// Exact original bytes, not the clipped or escaped screen representation.
/// Content is untrusted data and never grants execution or model authority.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Excerpt<'a> {
    pub path: &'a str,
    pub kind: RenderKind,
    pub document_sha256: [u8; 32],
    pub excerpt_sha256: [u8; 32],
    pub start_byte: usize,
    pub end_byte: usize,
    pub first_line: usize,
    pub last_line: usize,
    pub text: &'a str,
}

/// In-memory panel over one immutable operator-reviewed snapshot. The host
/// creates one panel per workbench scope; it is not an authorization service.
pub struct Panel {
    documents: Vec<Document>,
    tabs: BTreeMap<u64, Tab>,
    active: Option<u64>,
    next: u64,
}

impl Panel {
    pub fn load(documents: Vec<Document>) -> Result<Self, Error> {
        if documents.is_empty()
            || documents.len() > MAX_DOCUMENTS
            || documents.iter().map(|doc| doc.content.len()).sum::<usize>() > MAX_BUNDLE_BYTES
        {
            return Err(Error::Limit);
        }
        let mut files = BTreeSet::new();
        let mut directories = BTreeMap::new();
        for doc in &documents {
            if !files.insert(doc.path.to_ascii_lowercase()) {
                return Err(Error::DuplicatePath);
            }
            for (i, _) in doc.path.match_indices('/') {
                let prefix = &doc.path[..i];
                if directories
                    .insert(prefix.to_ascii_lowercase(), prefix)
                    .is_some_and(|p| p != prefix)
                {
                    return Err(Error::DuplicatePath);
                }
            }
        }
        if directories.keys().any(|d| files.contains(d)) {
            return Err(Error::DuplicatePath);
        }
        Ok(Self {
            documents,
            tabs: BTreeMap::new(),
            active: None,
            next: 0,
        })
    }

    pub fn documents(&self) -> impl Iterator<Item = &Document> {
        self.documents.iter()
    }

    fn document_id(&self, path: &str) -> Result<usize, Error> {
        self.documents
            .iter()
            .position(|doc| doc.path == path)
            .ok_or(Error::UnknownDocument)
    }

    fn current(&self, tab: u64) -> Result<&Document, Error> {
        let t = self.tabs.get(&tab).ok_or(Error::UnknownTab)?;
        Ok(&self.documents[t.history[t.cursor]])
    }

    /// Return a complete reviewed HTML source for the separate static renderer.
    /// No HTML validation or rendering here; the consumer must reconstruct
    /// a restricted document and never pass these bytes to a browser directly.
    pub fn static_source(&self, tab: u64, path: &str, hash: [u8; 32]) -> Result<&str, Error> {
        self.verify_selection(tab, path, hash)?;
        let doc = self.current(tab)?;
        if doc.kind != RenderKind::CodeSource
            || !doc.path.ends_with(".html")
            || doc.content.is_empty()
        {
            return Err(Error::InvalidDocument);
        }
        if doc.content.len() > MAX_STATIC_BYTES {
            return Err(Error::Limit);
        }
        Ok(&doc.content)
    }

    /// Exact HTML bytes for a disposable offline OS sandbox only.
    /// This does not authorize script execution, network or host rendering.
    pub fn isolated_html_source(
        &self,
        tab: u64,
        path: &str,
        hash: [u8; 32],
    ) -> Result<&str, Error> {
        self.verify_selection(tab, path, hash)?;
        let doc = self.current(tab)?;
        if doc.kind != RenderKind::CodeSource
            || !(doc.path.ends_with(".html") || doc.path.ends_with(".htm"))
            || doc.content.is_empty()
        {
            return Err(Error::InvalidDocument);
        }
        if doc.content.len() > 256 * 1024 {
            return Err(Error::Limit);
        }
        Ok(&doc.content)
    }

    /// Bind an explicit refresh to the existing tab before the host performs I/O.
    pub fn verify_selection(&self, tab: u64, path: &str, hash: [u8; 32]) -> Result<(), Error> {
        let doc = self.current(tab)?;
        if doc.path != path || doc.digest != hash {
            return Err(Error::Integrity);
        }
        Ok(())
    }

    /// Replace the reviewed snapshot only if its entire catalog is identical.
    /// The host must independently reload from the original authorized source.
    /// Tab IDs, selection and forward/back history remain unchanged.
    pub fn reload_from(&mut self, fresh: Panel) -> Result<(), Error> {
        if self.documents.len() != fresh.documents.len()
            || self.documents.iter().zip(&fresh.documents).any(|(a, b)| {
                a.path != b.path
                    || a.kind != b.kind
                    || a.digest != b.digest
                    || a.content != b.content
            })
        {
            return Err(Error::Integrity);
        }
        self.documents = fresh.documents;
        Ok(())
    }

    pub fn open(&mut self, path: &str) -> Result<u64, Error> {
        let doc = self.document_id(path)?;
        if self.tabs.len() >= MAX_TABS {
            return Err(Error::Limit);
        }
        self.next = self.next.checked_add(1).ok_or(Error::Limit)?;
        self.tabs.insert(
            self.next,
            Tab {
                history: vec![doc],
                cursor: 0,
            },
        );
        self.active = Some(self.next);
        Ok(self.next)
    }

    pub fn navigate(&mut self, tab: u64, path: &str) -> Result<(), Error> {
        let doc = self.document_id(path)?;
        let t = self.tabs.get_mut(&tab).ok_or(Error::UnknownTab)?;
        if t.history[t.cursor] != doc {
            t.history.truncate(t.cursor + 1);
            if t.history.len() >= MAX_HISTORY {
                t.history.remove(0);
            }
            t.history.push(doc);
            t.cursor = t.history.len() - 1;
        }
        Ok(())
    }

    pub fn back(&mut self, tab: u64) -> Result<(), Error> {
        let t = self.tabs.get_mut(&tab).ok_or(Error::UnknownTab)?;
        t.cursor = t.cursor.checked_sub(1).ok_or(Error::HistoryBoundary)?;
        Ok(())
    }

    pub fn forward(&mut self, tab: u64) -> Result<(), Error> {
        let t = self.tabs.get_mut(&tab).ok_or(Error::UnknownTab)?;
        if t.cursor + 1 >= t.history.len() {
            return Err(Error::HistoryBoundary);
        }
        t.cursor += 1;
        Ok(())
    }

    pub fn select(&mut self, tab: u64) -> Result<(), Error> {
        if !self.tabs.contains_key(&tab) {
            return Err(Error::UnknownTab);
        }
        self.active = Some(tab);
        Ok(())
    }

    pub fn close(&mut self, tab: u64) -> Result<(), Error> {
        if self.tabs.remove(&tab).is_none() {
            return Err(Error::UnknownTab);
        }
        if self.active == Some(tab) {
            self.active = self.tabs.keys().next_back().copied();
        }
        Ok(())
    }

    pub fn views(&self) -> impl Iterator<Item = TabView<'_>> {
        self.tabs.iter().map(|(&id, tab)| TabView {
            id,
            path: &self.documents[tab.history[tab.cursor]].path,
            active: self.active == Some(id),
            can_back: tab.cursor > 0,
            can_forward: tab.cursor + 1 < tab.history.len(),
        })
    }

    pub fn page(&self, tab: u64, start: usize, count: usize) -> Result<Page<'_>, Error> {
        let doc = self.current(tab)?;
        if start == 0 || count == 0 || count > MAX_PAGE_LINES {
            return Err(Error::InvalidRange);
        }
        let total_lines = doc.content.split('\n').count();
        if start > total_lines {
            return Err(Error::InvalidRange);
        }
        let lines = doc
            .content
            .split('\n')
            .skip(start - 1)
            .take(count)
            .enumerate()
            .map(|(i, line)| {
                let line = line.strip_suffix('\r').unwrap_or(line);
                let mut chars = line.chars();
                let mut text = String::new();
                for ch in chars.by_ref().take(MAX_DISPLAY_CHARS) {
                    append_visible(&mut text, ch);
                }
                Line {
                    number: start + i,
                    text,
                    clipped: chars.next().is_some(),
                }
            })
            .collect();
        Ok(Page {
            path: &doc.path,
            kind: doc.kind,
            total_lines,
            lines,
        })
    }

    pub fn find(&self, tab: u64, query: &str) -> Result<Matches, Error> {
        validate_query(query)?;
        let doc = self.current(tab)?;
        let mut matches = doc
            .content
            .split('\n')
            .enumerate()
            .filter(|(_, l)| l.contains(query))
            .map(|(i, _)| i + 1);
        let lines = matches.by_ref().take(MAX_HITS).collect();
        Ok(Matches {
            lines,
            more: matches.next().is_some(),
        })
    }

    /// Literal search across the already-reviewed catalog, without I/O.
    /// Stable catalog order, then line order; bounded result metadata only.
    pub fn find_all(&self, query: &str) -> Result<BundleMatches<'_>, Error> {
        validate_query(query)?;
        let mut matches = self.documents.iter().flat_map(|doc| {
            doc.content
                .split('\n')
                .enumerate()
                .filter_map(move |(i, line)| {
                    line.contains(query).then_some(SearchHit {
                        path: &doc.path,
                        sha256: doc.digest,
                        line: i + 1,
                    })
                })
        });
        let hits = matches.by_ref().take(MAX_HITS).collect();
        Ok(BundleMatches {
            hits,
            more: matches.next().is_some(),
        })
    }

    /// Caller explicitly binds the current tab to the reviewed path and hash.
    /// Returns exact UTF-8 bytes with end-exclusive offsets. Never reopens a
    /// path or changes the tab. Reject a stale selection or oversized range
    /// instead of silently clipping or substituting different content.
    pub fn excerpt(
        &self,
        tab: u64,
        expected_path: &str,
        expected_hash: [u8; 32],
        start: usize,
        count: usize,
    ) -> Result<Excerpt<'_>, Error> {
        let doc = self.current(tab)?;
        if doc.path != expected_path || doc.digest != expected_hash {
            return Err(Error::Integrity);
        }
        if start == 0 || count == 0 || count > MAX_EXCERPT_LINES {
            return Err(Error::InvalidRange);
        }
        let last = start.checked_add(count - 1).ok_or(Error::InvalidRange)?;
        let mut offset = 0;
        let mut begin = None;
        let mut end = None;
        for (i, line) in doc.content.split_inclusive('\n').enumerate() {
            if i + 1 == start {
                begin = Some(offset);
            }
            offset += line.len();
            if i + 1 == last {
                end = Some(offset);
                break;
            }
        }
        // split_inclusive omits the final empty display line after LF.
        // Allow a selection ending there only when it also includes bytes.
        if end.is_none() && doc.content.ends_with('\n') && last == doc.content.split('\n').count() {
            end = Some(doc.content.len());
        }
        let (begin, end) = begin.zip(end).ok_or(Error::InvalidRange)?;
        if begin >= end {
            return Err(Error::InvalidRange);
        }
        if end - begin > MAX_EXCERPT_BYTES {
            return Err(Error::Limit);
        }
        let text = doc.content.get(begin..end).ok_or(Error::InvalidRange)?;
        Ok(Excerpt {
            path: &doc.path,
            kind: doc.kind,
            document_sha256: doc.digest,
            excerpt_sha256: digest(text.as_bytes()),
            start_byte: begin,
            end_byte: end,
            first_line: start,
            last_line: last,
            text,
        })
    }
}

fn validate_query(query: &str) -> Result<(), Error> {
    if query.trim().is_empty() || query.len() > 128 || query.chars().any(char::is_control) {
        return Err(Error::InvalidQuery);
    }
    Ok(())
}

/// Make directional controls and inline CR visible rather than letting them
/// alter the display of neighbouring source. This does not mutate the snapshot.
fn append_visible(out: &mut String, c: char) {
    use std::fmt::Write as _;
    match c {
        '\r' => out.push_str("\\r"),
        '\u{061c}'
        | '\u{200e}'
        | '\u{200f}'
        | '\u{202a}'..='\u{202e}'
        | '\u{2066}'..='\u{2069}' => {
            let _ = write!(out, "\\u{{{:04x}}}", c as u32);
        }
        _ => out.push(c),
    }
}
