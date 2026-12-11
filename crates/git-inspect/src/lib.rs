//! F08 isolated, read-only decoding of Git machine output. No process or file access.
//! Bytes are preserved: a path is not a trusted filesystem target or UI string.
use std::{error::Error, fmt};

// Laboratory limits, not product defaults. Reject incomplete captures, never truncate.
pub const MAX_BYTES: usize = 1024 * 1024;
pub const MAX_RECORDS: usize = 16_384;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseError {
    Limit,
    Framing,
    Header,
    Duplicate,
    Record,
    ObjectId,
    Mode,
    Status,
    Path,
    Number,
}
impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid Git capture: {self:?}")
    }
}
impl Error for ParseError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Head {
    Unborn,
    Commit(String),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Branch {
    Detached,
    Named(Vec<u8>),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tracking {
    pub upstream: Vec<u8>,
    pub ahead: Option<u64>,
    pub behind: Option<u64>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    Ordinary,
    Rename,
    Copy,
    Unmerged,
    Untracked,
    Ignored,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Submodule {
    pub commit_changed: bool,
    pub tracked_dirty: bool,
    pub untracked_dirty: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub kind: EntryKind,
    pub path: Vec<u8>,
    pub original_path: Option<Vec<u8>>,
    pub xy: Option<[u8; 2]>,
    pub submodule: Option<Submodule>,
    pub similarity: Option<u8>,
    /// Git modes and object IDs, in the porcelain record order (stage order for conflicts).
    pub modes: Vec<String>,
    pub objects: Vec<String>,
}
impl Entry {
    pub fn staged(&self) -> bool {
        matches!(
            self.kind,
            EntryKind::Ordinary | EntryKind::Rename | EntryKind::Copy
        ) && self.xy.is_some_and(|xy| xy[0] != b'.')
    }
    pub fn unstaged(&self) -> bool {
        matches!(
            self.kind,
            EntryKind::Ordinary | EntryKind::Rename | EntryKind::Copy
        ) && self.xy.is_some_and(|xy| xy[1] != b'.')
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub head: Head,
    pub branch: Branch,
    pub tracking: Option<Tracking>,
    pub entries: Vec<Entry>,
}

fn records(raw: &[u8]) -> Result<impl Iterator<Item = &[u8]>, ParseError> {
    if raw.len() > MAX_BYTES {
        return Err(ParseError::Limit);
    }
    if !raw.is_empty() && raw.last() != Some(&0) {
        return Err(ParseError::Framing);
    }
    let body = if raw.is_empty() {
        raw
    } else {
        &raw[..raw.len() - 1]
    };
    Ok(body
        .split(|b| *b == 0)
        .take(if raw.is_empty() { 0 } else { usize::MAX }))
}
fn ascii(raw: &[u8]) -> Result<&str, ParseError> {
    std::str::from_utf8(raw).map_err(|_| ParseError::Record)
}
fn oid(raw: &[u8]) -> Result<String, ParseError> {
    if !matches!(raw.len(), 40 | 64)
        || !raw
            .iter()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    {
        return Err(ParseError::ObjectId);
    }
    Ok(ascii(raw)?.to_owned())
}
fn mode(raw: &[u8]) -> Result<String, ParseError> {
    if raw.len() != 6 || !raw.iter().all(|b| matches!(b, b'0'..=b'7')) {
        return Err(ParseError::Mode);
    }
    Ok(ascii(raw)?.to_owned())
}
fn number(raw: &[u8]) -> Result<u64, ParseError> {
    if raw.is_empty() || !raw.iter().all(u8::is_ascii_digit) {
        return Err(ParseError::Number);
    }
    ascii(raw)?.parse().map_err(|_| ParseError::Number)
}
fn path(raw: &[u8]) -> Result<Vec<u8>, ParseError> {
    // Reject malformed relative Git paths; preserve spaces, tabs, LF and non-UTF8.
    // Not containment: Windows aliases, symlinks, .git, etc. must be checked by F04.
    if raw.is_empty()
        || raw
            .split(|b| *b == b'/')
            .any(|p| p.is_empty() || p == b"." || p == b"..")
    {
        return Err(ParseError::Path);
    }
    Ok(raw.to_vec())
}
fn submodule(raw: &[u8]) -> Result<Option<Submodule>, ParseError> {
    match raw {
        b"N..." => Ok(None),
        [b'S', c, m, u]
            if matches!(c, b'.' | b'C') && matches!(m, b'.' | b'M') && matches!(u, b'.' | b'U') =>
        {
            Ok(Some(Submodule {
                commit_changed: *c == b'C',
                tracked_dirty: *m == b'M',
                untracked_dirty: *u == b'U',
            }))
        }
        _ => Err(ParseError::Record),
    }
}
fn similarity(raw: &[u8]) -> Result<(EntryKind, u8), ParseError> {
    let (kind, digits) = match raw {
        [b'R', tail @ ..] => (EntryKind::Rename, tail),
        [b'C', tail @ ..] => (EntryKind::Copy, tail),
        _ => return Err(ParseError::Status),
    };
    let n = number(digits)?;
    if n > 100 {
        return Err(ParseError::Number);
    }
    Ok((kind, n as u8))
}
fn fields(raw: &[u8], count: usize) -> Result<Vec<&[u8]>, ParseError> {
    let f: Vec<_> = raw.splitn(count, |b| *b == b' ').collect();
    if f.len() != count || f.iter().any(|v| v.is_empty()) {
        return Err(ParseError::Record);
    }
    Ok(f)
}
fn entry<'a>(
    raw: &[u8],
    remaining: &mut impl Iterator<Item = &'a [u8]>,
) -> Result<Entry, ParseError> {
    let tag = raw.first().copied().ok_or(ParseError::Record)?;
    if matches!(tag, b'?' | b'!') {
        if raw.get(1) != Some(&b' ') {
            return Err(ParseError::Record);
        }
        return Ok(Entry {
            kind: if tag == b'?' {
                EntryKind::Untracked
            } else {
                EntryKind::Ignored
            },
            path: path(&raw[2..])?,
            original_path: None,
            xy: None,
            submodule: None,
            similarity: None,
            modes: vec![],
            objects: vec![],
        });
    }
    let (count, mode_end, object_end) = match tag {
        b'1' => (9, 6, 8),
        b'2' => (10, 6, 8),
        b'u' => (11, 7, 10),
        _ => return Err(ParseError::Record),
    };
    let f = fields(raw, count)?;
    if f[0].len() != 1 || f[1].len() != 2 {
        return Err(ParseError::Status);
    }
    let xy = [f[1][0], f[1][1]];
    if tag == b'u' {
        if !matches!(&xy, b"DD" | b"AU" | b"UD" | b"UA" | b"DU" | b"AA" | b"UU") {
            return Err(ParseError::Status);
        }
    } else if xy == *b".."
        || !xy
            .iter()
            .all(|b| matches!(b, b'.' | b'M' | b'T' | b'A' | b'D' | b'R' | b'C'))
    {
        return Err(ParseError::Status);
    }
    let (kind, score, original_path) = match tag {
        b'2' => {
            let (kind, score) = similarity(f[8])?;
            let marker = if kind == EntryKind::Rename {
                b'R'
            } else {
                b'C'
            };
            if !xy.contains(&marker) {
                return Err(ParseError::Status);
            }
            (
                kind,
                Some(score),
                Some(path(remaining.next().ok_or(ParseError::Framing)?)?),
            )
        }
        b'u' => (EntryKind::Unmerged, None, None),
        _ => {
            if xy.contains(&b'R') || xy.contains(&b'C') {
                return Err(ParseError::Status);
            }
            (EntryKind::Ordinary, None, None)
        }
    };
    let modes = f[3..mode_end]
        .iter()
        .map(|v| mode(v))
        .collect::<Result<Vec<_>, _>>()?;
    let objects = f[mode_end..object_end]
        .iter()
        .map(|v| oid(v))
        .collect::<Result<Vec<_>, _>>()?;
    if objects.windows(2).any(|p| p[0].len() != p[1].len()) {
        return Err(ParseError::ObjectId);
    }
    let current = path(f[count - 1])?;
    if original_path.as_ref() == Some(&current) {
        return Err(ParseError::Path);
    }
    Ok(Entry {
        kind,
        path: current,
        original_path,
        xy: Some(xy),
        submodule: submodule(f[2])?,
        similarity: score,
        modes,
        objects,
    })
}

/// Decode successful, complete `git status --porcelain=v2 --branch -z --untracked-files=all`.
/// Unknown headers are ignored per Git's extensible header contract. Missing mandatory
/// headers or inconsistent known fields are rejected. No freshness/atomicity guarantee.
pub fn parse_status(raw: &[u8]) -> Result<Snapshot, ParseError> {
    let mut remaining = records(raw)?;
    let (mut head, mut branch, mut upstream, mut ab) = (None, None, None, None);
    let mut entries = Vec::new();
    let mut oid_width = None;
    while let Some(record) = remaining.next() {
        if let Some(header) = record.strip_prefix(b"# ") {
            if !entries.is_empty() {
                return Err(ParseError::Header);
            }
            let key = header
                .split(|b| *b == b' ')
                .next()
                .ok_or(ParseError::Header)?;
            if !matches!(
                key,
                b"branch.oid" | b"branch.head" | b"branch.upstream" | b"branch.ab"
            ) {
                continue;
            }
            let f = fields(header, 2)?;
            match f[0] {
                b"branch.oid" => {
                    if head.is_some() {
                        return Err(ParseError::Duplicate);
                    }
                    head = Some(if f[1] == b"(initial)" {
                        Head::Unborn
                    } else {
                        let id = oid(f[1])?;
                        oid_width = Some(id.len());
                        Head::Commit(id)
                    });
                }
                b"branch.head" => {
                    if branch.is_some() {
                        return Err(ParseError::Duplicate);
                    }
                    branch = Some(if f[1] == b"(detached)" {
                        Branch::Detached
                    } else {
                        Branch::Named(f[1].to_vec())
                    });
                }
                b"branch.upstream" => {
                    if upstream.replace(f[1].to_vec()).is_some() {
                        return Err(ParseError::Duplicate);
                    }
                }
                b"branch.ab" => {
                    if ab.is_some() {
                        return Err(ParseError::Duplicate);
                    }
                    let n = fields(f[1], 2)?;
                    let ahead = n[0].strip_prefix(b"+").ok_or(ParseError::Header)?;
                    let behind = n[1].strip_prefix(b"-").ok_or(ParseError::Header)?;
                    ab = Some(if ahead == b"?" && behind == b"?" {
                        None
                    } else {
                        Some((number(ahead)?, number(behind)?))
                    });
                }
                _ => {}
            }
        } else {
            if entries.len() >= MAX_RECORDS {
                return Err(ParseError::Limit);
            }
            let e = entry(record, &mut remaining)?;
            for id in &e.objects {
                if oid_width.is_some_and(|w| w != id.len()) {
                    return Err(ParseError::ObjectId);
                }
                oid_width = Some(id.len());
            }
            entries.push(e);
        }
    }
    let head = head.ok_or(ParseError::Header)?;
    let branch = branch.ok_or(ParseError::Header)?;
    if ab.is_some() && upstream.is_none() {
        return Err(ParseError::Header);
    }
    if branch == Branch::Detached && (head == Head::Unborn || upstream.is_some()) {
        return Err(ParseError::Header);
    }
    let tracking = upstream.map(|upstream| Tracking {
        upstream,
        ahead: ab.flatten().map(|a| a.0),
        behind: ab.flatten().map(|a| a.1),
    });
    Ok(Snapshot {
        head,
        branch,
        tracking,
        entries,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    Added,
    Deleted,
    Modified,
    TypeChanged,
    Unmerged,
    Rename,
    Copy,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub kind: ChangeKind,
    pub path: Vec<u8>,
    pub original_path: Option<Vec<u8>>,
    pub score: Option<u8>,
}
/// Decode `git diff --name-status -z` with optional rename/copy detection.
/// For a rename, Git emits status, old path, new path (different from status v2).
pub fn parse_changes(raw: &[u8]) -> Result<Vec<Change>, ParseError> {
    let mut remaining = records(raw)?;
    let mut changes = Vec::new();
    while let Some(status) = remaining.next() {
        if changes.len() >= MAX_RECORDS {
            return Err(ParseError::Limit);
        }
        let (kind, score) = match status {
            b"A" => (ChangeKind::Added, None),
            b"D" => (ChangeKind::Deleted, None),
            b"M" => (ChangeKind::Modified, None),
            b"T" => (ChangeKind::TypeChanged, None),
            b"U" => (ChangeKind::Unmerged, None),
            [b'R' | b'C', ..] => {
                let (k, s) = similarity(status)?;
                (
                    if k == EntryKind::Rename {
                        ChangeKind::Rename
                    } else {
                        ChangeKind::Copy
                    },
                    Some(s),
                )
            }
            [b'M', n @ ..] => {
                let n = number(n)?;
                if n > 100 {
                    return Err(ParseError::Number);
                }
                (ChangeKind::Modified, Some(n as u8))
            }
            _ => return Err(ParseError::Status),
        };
        let first = path(remaining.next().ok_or(ParseError::Framing)?)?;
        let (path, original_path) = if matches!(kind, ChangeKind::Rename | ChangeKind::Copy) {
            let second = path(remaining.next().ok_or(ParseError::Framing)?)?;
            if first == second {
                return Err(ParseError::Path);
            }
            (second, Some(first))
        } else {
            (first, None)
        };
        changes.push(Change {
            kind,
            path,
            original_path,
            score,
        });
    }
    Ok(changes)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LineCount {
    Text { added: u64, deleted: u64 },
    Binary,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Numstat {
    pub path: Vec<u8>,
    pub original_path: Option<Vec<u8>>,
    pub count: LineCount,
}
/// Decode `git diff --numstat -z`. Binary is unknown line count, not zero lines.
pub fn parse_numstat(raw: &[u8]) -> Result<Vec<Numstat>, ParseError> {
    let mut remaining = records(raw)?;
    let mut result = Vec::new();
    while let Some(record) = remaining.next() {
        if result.len() >= MAX_RECORDS {
            return Err(ParseError::Limit);
        }
        let mut f = record.splitn(3, |b| *b == b'\t');
        let a = f.next().ok_or(ParseError::Record)?;
        let d = f.next().ok_or(ParseError::Record)?;
        let p = f.next().ok_or(ParseError::Record)?;
        let count = if a == b"-" && d == b"-" {
            LineCount::Binary
        } else {
            LineCount::Text {
                added: number(a)?,
                deleted: number(d)?,
            }
        };
        let (path, original_path) = if p.is_empty() {
            let first = path(remaining.next().ok_or(ParseError::Framing)?)?;
            let second = path(remaining.next().ok_or(ParseError::Framing)?)?;
            if first == second {
                return Err(ParseError::Path);
            }
            (second, Some(first))
        } else {
            (path(p)?, None)
        };
        result.push(Numstat {
            path,
            original_path,
            count,
        });
    }
    Ok(result)
}

/// F08a read-only review and conflict projections.
pub mod review;
