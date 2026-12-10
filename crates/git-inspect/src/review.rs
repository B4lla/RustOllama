//! Bounded offline review projections. Captures are data, not Git authority.
use crate::{
    Change, EntryKind, LineCount, MAX_BYTES, MAX_RECORDS, Numstat, ParseError, Snapshot,
    parse_changes, parse_numstat, parse_status,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewError {
    Parse(ParseError),
    Limit,
    Duplicate,
    Mismatch,
    Drift,
    Framing,
    Range,
    Marker,
    Unsupported,
}
impl From<ParseError> for ReviewError {
    fn from(value: ParseError) -> Self {
        Self::Parse(value)
    }
}
impl std::fmt::Display for ReviewError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Git review rejected: {self:?}")
    }
}
impl std::error::Error for ReviewError {}

type PathKey = (Vec<u8>, Option<Vec<u8>>);
fn key(path: &[u8], original: &Option<Vec<u8>>) -> PathKey {
    (path.to_vec(), original.clone())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileReview {
    pub change: Change,
    pub lines: LineCount,
}

/// Join captures of the same comparison, preserving raw path bytes and rename direction.
/// Never silently omit a missing or extra record. No assertion of capture authenticity.
pub fn correlate(changes: &[u8], stats: &[u8]) -> Result<Vec<FileReview>, ReviewError> {
    let changes = parse_changes(changes)?;
    let mut by_path = BTreeMap::<PathKey, Numstat>::new();
    for stat in parse_numstat(stats)? {
        if by_path
            .insert(key(&stat.path, &stat.original_path), stat)
            .is_some()
        {
            return Err(ReviewError::Duplicate);
        }
    }
    let mut seen = BTreeSet::new();
    let mut files = Vec::with_capacity(changes.len());
    for change in changes {
        let k = key(&change.path, &change.original_path);
        if !seen.insert(k.clone()) {
            return Err(ReviewError::Duplicate);
        }
        let stat = by_path.remove(&k).ok_or(ReviewError::Mismatch)?;
        files.push(FileReview {
            change,
            lines: stat.count,
        });
    }
    if !by_path.is_empty() {
        return Err(ReviewError::Mismatch);
    }
    Ok(files)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalReview {
    pub observed_status: Snapshot,
    pub staged: Vec<FileReview>,
    pub working: Vec<FileReview>,
    pub untracked: Vec<Vec<u8>>,
    pub conflicts: Vec<Vec<u8>>,
}
/// Status bookends detect observable drift only; equal metadata does not prove that
/// file content or index remained stable. Do not use this as a mutation precondition.
pub fn local_review(
    before: &[u8],
    staged: (&[u8], &[u8]),
    working: (&[u8], &[u8]),
    after: &[u8],
) -> Result<LocalReview, ReviewError> {
    let total = [before, staged.0, staged.1, working.0, working.1, after]
        .iter()
        .try_fold(0usize, |n, b| n.checked_add(b.len()))
        .ok_or(ReviewError::Limit)?;
    if total > 4 * MAX_BYTES {
        return Err(ReviewError::Limit);
    }
    let status = parse_status(before)?;
    if status != parse_status(after)? {
        return Err(ReviewError::Drift);
    }
    let mut seen = BTreeSet::new();
    let mut conflicts = Vec::new();
    let mut untracked = Vec::new();
    for e in &status.entries {
        if !seen.insert(&e.path) {
            return Err(ReviewError::Duplicate);
        }
        match e.kind {
            EntryKind::Untracked => untracked.push(e.path.clone()),
            EntryKind::Unmerged => conflicts.push(e.path.clone()),
            _ => {}
        }
    }
    Ok(LocalReview {
        staged: correlate(staged.0, staged.1)?,
        working: correlate(working.0, working.1)?,
        observed_status: status,
        untracked,
        conflicts,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexEntry {
    pub mode: String,
    pub oid: String,
    pub stage: u8,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexPath {
    pub path: Vec<u8>,
    pub entries: Vec<IndexEntry>,
}
impl IndexPath {
    pub fn conflicted(&self) -> bool {
        self.entries.iter().any(|e| e.stage != 0)
    }
    pub fn at_stage(&self, stage: u8) -> Option<&IndexEntry> {
        self.entries.iter().find(|e| e.stage == stage)
    }
}
/// Decode git ls-files --stage -z. Stage 1/2/3 are base/ours/theirs.
/// Missing stages are meaningful (e.g. delete/modify), not empty blobs.
pub fn parse_index(raw: &[u8]) -> Result<Vec<IndexPath>, ReviewError> {
    let mut groups = BTreeMap::<Vec<u8>, BTreeMap<u8, IndexEntry>>::new();
    let mut width = None;
    for (i, record) in crate::records(raw)?.enumerate() {
        if i >= MAX_RECORDS {
            return Err(ReviewError::Limit);
        }
        let split = record
            .iter()
            .position(|b| *b == b'\t')
            .ok_or(ReviewError::Framing)?;
        let fields = crate::fields(&record[..split], 3)?;
        let mode = crate::mode(fields[0])?;
        if !matches!(mode.as_str(), "100644" | "100755" | "120000" | "160000") {
            return Err(ReviewError::Unsupported);
        }
        let oid = crate::oid(fields[1])?;
        if oid.bytes().all(|b| b == b'0') || width.is_some_and(|w| w != oid.len()) {
            return Err(ReviewError::Mismatch);
        }
        width = Some(oid.len());
        let stage = match fields[2] {
            b"0" => 0,
            b"1" => 1,
            b"2" => 2,
            b"3" => 3,
            _ => return Err(ReviewError::Framing),
        };
        let group = groups
            .entry(crate::path(&record[split + 1..])?)
            .or_default();
        if group.contains_key(&stage) {
            return Err(ReviewError::Duplicate);
        }
        if (stage == 0 && !group.is_empty()) || group.contains_key(&0) {
            return Err(ReviewError::Mismatch);
        }
        group.insert(stage, IndexEntry { mode, oid, stage });
    }
    Ok(groups
        .into_iter()
        .map(|(path, entries)| IndexPath {
            path,
            entries: entries.into_values().collect(),
        })
        .collect())
}

pub const MAX_HUNKS: usize = 4096;
pub const MAX_LINES: usize = 65536;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    Context,
    Removed,
    Added,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: LineKind,
    pub old: Option<u64>,
    pub new: Option<u64>,
    pub bytes: Vec<u8>,
    pub no_newline: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Range {
    pub start: u64,
    pub count: u64,
}
impl Range {
    fn offset(self) -> Result<u64, ReviewError> {
        if self.count == 0 {
            Ok(self.start)
        } else {
            self.start.checked_sub(1).ok_or(ReviewError::Range)
        }
    }
    fn end(self) -> Result<u64, ReviewError> {
        self.offset()?
            .checked_add(self.count)
            .ok_or(ReviewError::Range)
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    pub old: Range,
    pub new: Range,
    pub section: Vec<u8>,
    pub lines: Vec<DiffLine>,
}

fn range(raw: &[u8], sign: u8) -> Result<Range, ReviewError> {
    if raw.first() != Some(&sign) {
        return Err(ReviewError::Framing);
    }
    let mut fields = raw[1..].split(|b| *b == b',');
    let start = crate::number(fields.next().ok_or(ReviewError::Framing)?)?;
    let count = fields.next().map(crate::number).transpose()?.unwrap_or(1);
    if fields.next().is_some() {
        return Err(ReviewError::Framing);
    }
    let r = Range { start, count };
    r.end()?;
    Ok(r)
}
fn header(raw: &[u8]) -> Result<Hunk, ReviewError> {
    let rest = raw.strip_prefix(b"@@ ").ok_or(ReviewError::Unsupported)?;
    let mut fields = rest.splitn(3, |b| *b == b' ');
    let old = range(fields.next().ok_or(ReviewError::Framing)?, b'-')?;
    let new = range(fields.next().ok_or(ReviewError::Framing)?, b'+')?;
    let section = fields
        .next()
        .ok_or(ReviewError::Framing)?
        .strip_prefix(b"@@")
        .ok_or(ReviewError::Framing)?;
    let section = if section.is_empty() {
        section
    } else {
        section.strip_prefix(b" ").ok_or(ReviewError::Framing)?
    };
    if old.count == 0 && new.count == 0 {
        return Err(ReviewError::Range);
    }
    if old.count > MAX_LINES as u64 || new.count > MAX_LINES as u64 {
        return Err(ReviewError::Limit);
    }
    Ok(Hunk {
        old,
        new,
        section: section.to_vec(),
        lines: Vec::new(),
    })
}
fn complete(h: &Hunk, old: u64, new: u64) -> Result<(), ReviewError> {
    if old != h.old.count || new != h.new.count {
        return Err(ReviewError::Range);
    }
    Ok(())
}
/// Parse only the hunk body of a single normal textual file diff, beginning at @@.
/// File headers, binary patches and combined diffs are deliberately not accepted.
/// Preserve CR, NUL and non-UTF8 payload as bytes; LF is the framing delimiter.
pub fn parse_hunks(raw: &[u8]) -> Result<Vec<Hunk>, ReviewError> {
    if raw.len() > MAX_BYTES {
        return Err(ReviewError::Limit);
    }
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    if raw.last() != Some(&b'\n') {
        return Err(ReviewError::Framing);
    }
    let mut hunks: Vec<Hunk> = Vec::new();
    let (mut old, mut new, mut total) = (0u64, 0u64, 0usize);
    let (mut old_eof, mut new_eof) = (false, false);
    for line in raw[..raw.len() - 1].split(|b| *b == b'\n') {
        if line.starts_with(b"@@") {
            if hunks.len() >= MAX_HUNKS {
                return Err(ReviewError::Limit);
            }
            let h = header(line)?;
            if let Some(prev) = hunks.last() {
                complete(prev, old, new)?;
                if h.old.offset()? < prev.old.end()? || h.new.offset()? < prev.new.end()? {
                    return Err(ReviewError::Range);
                }
            }
            if (old_eof && h.old.count != 0) || (new_eof && h.new.count != 0) {
                return Err(ReviewError::Marker);
            }
            old = 0;
            new = 0;
            hunks.push(h);
            continue;
        }
        let h = hunks.last_mut().ok_or(ReviewError::Framing)?;
        if line == b"\\ No newline at end of file" {
            let prev = h.lines.last_mut().ok_or(ReviewError::Marker)?;
            if prev.no_newline {
                return Err(ReviewError::Marker);
            }
            prev.no_newline = true;
            old_eof |= prev.old.is_some();
            new_eof |= prev.new.is_some();
            continue;
        }
        let (kind, on_old, on_new) = match line.first() {
            Some(b' ') => (LineKind::Context, true, true),
            Some(b'-') => (LineKind::Removed, true, false),
            Some(b'+') => (LineKind::Added, false, true),
            _ => return Err(ReviewError::Framing),
        };
        if (on_old && old_eof) || (on_new && new_eof) {
            return Err(ReviewError::Marker);
        }
        if (on_old && old >= h.old.count) || (on_new && new >= h.new.count) {
            return Err(ReviewError::Range);
        }
        if total >= MAX_LINES {
            return Err(ReviewError::Limit);
        }
        let old_line = if on_old {
            let n = h.old.start.checked_add(old).ok_or(ReviewError::Range)?;
            old += 1;
            Some(n)
        } else {
            None
        };
        let new_line = if on_new {
            let n = h.new.start.checked_add(new).ok_or(ReviewError::Range)?;
            new += 1;
            Some(n)
        } else {
            None
        };
        h.lines.push(DiffLine {
            kind,
            old: old_line,
            new: new_line,
            bytes: line[1..].to_vec(),
            no_newline: false,
        });
        total += 1;
    }
    complete(hunks.last().ok_or(ReviewError::Framing)?, old, new)?;
    Ok(hunks)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SideRow {
    pub old: Option<usize>,
    pub new: Option<usize>,
}
/// Indices into a parsed hunk. Context appears on both sides; a contiguous
/// edit block pairs removals/additions by order, not semantic similarity.
pub fn side_by_side(hunk: &Hunk) -> Result<Vec<SideRow>, ReviewError> {
    if hunk.lines.len() > MAX_LINES {
        return Err(ReviewError::Limit);
    }
    let mut rows = Vec::new();
    let mut i = 0;
    while i < hunk.lines.len() {
        if hunk.lines[i].kind == LineKind::Context {
            rows.push(SideRow {
                old: Some(i),
                new: Some(i),
            });
            i += 1;
            continue;
        }
        let (mut removed, mut added) = (Vec::new(), Vec::new());
        while i < hunk.lines.len() && hunk.lines[i].kind != LineKind::Context {
            match hunk.lines[i].kind {
                LineKind::Removed => removed.push(i),
                LineKind::Added => added.push(i),
                LineKind::Context => return Err(ReviewError::Mismatch),
            }
            i += 1;
        }
        for j in 0..removed.len().max(added.len()) {
            rows.push(SideRow {
                old: removed.get(j).copied(),
                new: added.get(j).copied(),
            });
        }
    }
    Ok(rows)
}
