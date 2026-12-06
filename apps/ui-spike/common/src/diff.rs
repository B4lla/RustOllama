//! Single-file unified diff snapshot for the synthetic UI lab, never applies patches.
use super::{invalid, MAX_FILE_BYTES, MAX_LINE_BYTES, PAGE_SIZE, DIFF_LINES};
use std::{io, ops::Range};

const MAX_ROWS: usize = DIFF_LINES + 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiffKind { Header, Hunk, Context, Added, Removed, Marker }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DiffLine {
    pub kind: DiffKind,
    pub old: Option<usize>,
    pub new: Option<usize>,
}
impl DiffLine {
    pub fn format(self, text: &str) -> String {
        let old = self.old.map_or_else(String::new, |n| n.to_string());
        let new = self.new.map_or_else(String::new, |n| n.to_string());
        format!("{old:>6} {new:>6}  {text}")
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DiffSummary {
    pub added: usize,
    pub removed: usize,
    pub hunks: usize,
    pub blocks: usize,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiffJump { PreviousBlock, NextBlock, PreviousHunk, NextHunk }

struct IndexedLine { bytes: Range<usize>, line: DiffLine }

pub(crate) struct Diff {
    text: String,
    rows: Vec<IndexedLine>,
    blocks: Vec<usize>,
    hunks: Vec<usize>,
    pub summary: DiffSummary,
}

struct Hunk { old: usize, new: usize, old_left: usize, new_left: usize }
impl Hunk {
    fn done(&self) -> bool { self.old_left == 0 && self.new_left == 0 }
    fn take(&mut self, kind: DiffKind) -> io::Result<DiffLine> {
        let old = if matches!(kind, DiffKind::Removed | DiffKind::Context) {
            self.old_left = self.old_left.checked_sub(1).ok_or_else(|| invalid("old hunk count exceeded"))?;
            let n = self.old;
            self.old = n.checked_add(1).ok_or_else(|| invalid("line overflow"))?;
            Some(n)
        } else { None };
        let new = if matches!(kind, DiffKind::Added | DiffKind::Context) {
            self.new_left = self.new_left.checked_sub(1).ok_or_else(|| invalid("new hunk count exceeded"))?;
            let n = self.new;
            self.new = n.checked_add(1).ok_or_else(|| invalid("line overflow"))?;
            Some(n)
        } else { None };
        Ok(DiffLine { kind, old, new })
    }
}

fn number(s: &str) -> io::Result<usize> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) { return Err(invalid("invalid hunk number")); }
    s.parse().map_err(|_| invalid("hunk number overflow"))
}
fn range(s: &str, sign: char) -> io::Result<(usize, usize)> {
    let s = s.strip_prefix(sign).ok_or_else(|| invalid("invalid hunk sign"))?;
    let (start, count) = match s.split_once(',') {
        Some((a,b)) => (number(a)?, number(b)?),
        None => (number(s)?, 1),
    };
    if (start == 0 && count != 0) || start.checked_add(count).is_none() {
        return Err(invalid("invalid hunk range"));
    }
    Ok((start, count))
}
fn hunk_header(s: &str) -> io::Result<Hunk> {
    let s = s.strip_prefix("@@ ").ok_or_else(|| invalid("missing hunk header"))?;
    let (ranges, suffix) = s.split_once(" @@").ok_or_else(|| invalid("missing closing hunk marker"))?;
    if !suffix.is_empty() && !suffix.starts_with(' ') { return Err(invalid("invalid hunk suffix")); }
    let (old, new) = ranges.split_once(' ').ok_or_else(|| invalid("missing hunk range"))?;
    let (old, old_left) = range(old, '-')?;
    let (new, new_left) = range(new, '+')?;
    if old_left == 0 && new_left == 0 { return Err(invalid("empty hunk")); }
    Ok(Hunk { old, new, old_left, new_left })
}

impl Diff {
    /// Immutable snapshot: retain raw UTF-8 once and compact metadata, render
    /// only one page. No assumptions about the filesystem after acquisition.
    pub fn parse(text: String) -> io::Result<Self> {
        if text.len() as u64 > MAX_FILE_BYTES { return Err(invalid("diff too large")); }
        let mut rows = Vec::new();
        let mut blocks = Vec::new();
        let mut hunks = Vec::new();
        let mut summary = DiffSummary::default();
        let mut current: Option<Hunk> = None;
        let mut in_change = false;
        let mut marker_allowed = false;
        let mut offset = 0;
        for raw in text.split_inclusive('\n') {
            if rows.len() >= MAX_ROWS || raw.len() > MAX_LINE_BYTES { return Err(invalid("diff row limit")); }
            let start = offset;
            offset += raw.len();
            let line = raw.strip_suffix('\n').unwrap_or(raw);
            let line = line.strip_suffix('\r').unwrap_or(line);
            if line.chars().any(|c| c.is_control() && c != '\t') { return Err(invalid("diff control character")); }
            let i = rows.len();
            let meta = if i < 2 {
                let prefix = if i == 0 { "--- " } else { "+++ " };
                if !line.strip_prefix(prefix).is_some_and(|s| !s.is_empty()) {
                    return Err(invalid("missing file header"));
                }
                DiffLine { kind: DiffKind::Header, old: None, new: None }
            } else if line.starts_with("@@ ") {
                if current.as_ref().is_some_and(|h| !h.done()) { return Err(invalid("incomplete hunk")); }
                let next = hunk_header(line)?;
                // Nonzero ranges cannot overlap the preceding consumed ranges.
                // Zero-count ranges use the unified diff anchor convention.
                if let Some(prev) = &current {
                    let old_begin = next.old.checked_add(usize::from(next.old_left == 0)).ok_or_else(|| invalid("range overflow"))?;
                    let new_begin = next.new.checked_add(usize::from(next.new_left == 0)).ok_or_else(|| invalid("range overflow"))?;
                    if old_begin < prev.old || new_begin < prev.new { return Err(invalid("overlapping hunks")); }
                }
                current = Some(next);
                hunks.push(i);
                summary.hunks += 1;
                in_change = false;
                marker_allowed = false;
                DiffLine { kind: DiffKind::Hunk, old: None, new: None }
            } else if line == "\\ No newline at end of file" {
                if !marker_allowed { return Err(invalid("orphan newline marker")); }
                marker_allowed = false;
                DiffLine { kind: DiffKind::Marker, old: None, new: None }
            } else {
                let hunk = current.as_mut().ok_or_else(|| invalid("missing hunk"))?;
                let kind = match line.as_bytes().first() {
                    Some(b' ') => DiffKind::Context,
                    Some(b'+') => DiffKind::Added,
                    Some(b'-') => DiffKind::Removed,
                    _ => return Err(invalid("unsupported diff row")),
                };
                let meta = hunk.take(kind)?;
                let changed = matches!(kind, DiffKind::Added | DiffKind::Removed);
                if changed && !in_change { blocks.push(i); summary.blocks += 1; }
                in_change = changed;
                marker_allowed = true;
                match kind {
                    DiffKind::Added => summary.added += 1,
                    DiffKind::Removed => summary.removed += 1,
                    _ => {}
                }
                meta
            };
            rows.push(IndexedLine { bytes: start..start + line.len(), line: meta });
        }
        if rows.len() < 3 || !current.as_ref().is_some_and(Hunk::done) {
            return Err(invalid("truncated diff"));
        }
        Ok(Self { text, rows, blocks, hunks, summary })
    }

    pub fn page(&self, start: usize) -> io::Result<(Vec<super::Row>, bool)> {
        if start >= self.rows.len() { return Err(invalid("diff page outside snapshot")); }
        let end = (start + PAGE_SIZE).min(self.rows.len());
        let rows = self.rows[start..end].iter().enumerate().map(|(i, row)| super::Row {
            index: start+i, text: row.line.format(&self.text[row.bytes.clone()]),
            action: None, diff: Some(row.line), terminal: None, chat: None, code: None, fold_action: None,
        }).collect();
        Ok((rows, end < self.rows.len()))
    }

    /// Jump to the page containing a hunk or contiguous modification block.
    /// Ignore anchors already inside the current page; no wrap.
    pub fn target(&self, start: usize, command: DiffJump) -> Option<usize> {
        let (anchors, forward) = match command {
            DiffJump::PreviousBlock => (&self.blocks, false),
            DiffJump::NextBlock => (&self.blocks, true),
            DiffJump::PreviousHunk => (&self.hunks, false),
            DiffJump::NextHunk => (&self.hunks, true),
        };
        let anchor = if forward { anchors.iter().find(|&&i| i >= start + PAGE_SIZE) }
            else { anchors.iter().rev().find(|&&i| i < start) }?;
        Some(*anchor / PAGE_SIZE * PAGE_SIZE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn patch(body: &str) -> String { format!("--- a/x\n+++ b/x\n{body}") }

    #[test]
    fn line_numbers_and_change_groups() -> io::Result<()> {
        let d = Diff::parse(patch("@@ -3,4 +8,4 @@ heading\n a\n-old\n+new\n b\n c\n@@ -10 +15 @@\n-x\n+y\n"))?;
        assert_eq!(d.summary, DiffSummary { added: 2, removed: 2, hunks: 2, blocks: 2 });
        let (rows, more) = d.page(0)?;
        assert!(!more);
        assert_eq!(rows[3].diff, Some(DiffLine { kind: DiffKind::Context, old: Some(3), new: Some(8) }));
        assert_eq!(rows[4].diff, Some(DiffLine { kind: DiffKind::Removed, old: Some(4), new: None }));
        assert_eq!(rows[5].diff, Some(DiffLine { kind: DiffKind::Added, old: None, new: Some(9) }));
        assert!(rows[5].text.ends_with("+new"));
        Ok(())
    }
    #[test]
    fn zero_count_crlf_and_no_newline_marker() -> io::Result<()> {
        let d = Diff::parse("--- /dev/null\r\n+++ b/x\r\n@@ -0,0 +1 @@\r\n+é\r\n\\ No newline at end of file\r\n".into())?;
        assert_eq!(d.summary.added, 1);
        let (rows, _) = d.page(0)?;
        assert_eq!(rows[3].diff.and_then(|m| m.new), Some(1));
        assert_eq!(rows[4].diff.map(|m| m.kind), Some(DiffKind::Marker));
        assert!(rows[3].text.ends_with("+é"));
        Ok(())
    }
    #[test]
    fn malformed_counts_headers_controls_and_overlaps_rejected() {
        for body in [
            "@@ -1,2 +1 @@\n-a\n+b\n",
            "@@ -1 +1 @@\n-a\n+b\n+c\n",
            "@@ -0 +1 @@\n-a\n+b\n",
            "@@ -1 +1 @@\n\\ No newline at end of file\n-a\n+b\n",
            "@@ -1 +1 @@\n-a\n+\0\n",
            "@@ -1 +1 @@\n-a\n+b\n@@ -1 +1 @@\n-c\n+d\n",
            "@@ -1 +1 @@\n-a\n+b\n--- a/z\n+++ b/z\n",
        ] { assert!(Diff::parse(patch(body)).is_err(), "{body:?}"); }
        assert!(Diff::parse("not a diff\n".into()).is_err());
    }
    #[test]
    fn page_navigation_and_real_fixture_size() -> io::Result<()> {
        let body = format!("@@ -1,2500 +1,2500 @@\n{}{}", "-old\n".repeat(2500), "+new\n".repeat(2500));
        let d = Diff::parse(patch(&body))?;
        assert_eq!(d.summary, DiffSummary { added: 2500, removed: 2500, hunks: 1, blocks: 1 });
        let (rows, more) = d.page(5000)?;
        assert_eq!(rows.len(), 3);
        assert!(!more);
        assert_eq!(rows[2].diff.and_then(|m| m.new), Some(2500));
        assert_eq!(d.target(5000, DiffJump::PreviousBlock), Some(0));
        let d = Diff::parse(patch(&format!("@@ -1,102 +1,102 @@\n-a\n+b\n{}-c\n+d\n", " x\n".repeat(100))))?;
        assert_eq!(d.summary.blocks, 2);
        assert_eq!(d.target(0, DiffJump::NextBlock), Some(100));
        assert_eq!(d.target(100, DiffJump::PreviousBlock), Some(0));
        Ok(())
    }
}
