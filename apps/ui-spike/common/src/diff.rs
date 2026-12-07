//! Bounded multi-file unified diff snapshot for the synthetic UI lab; never applies patches.
use super::{invalid, MAX_FILE_BYTES, MAX_LINE_BYTES, PAGE_SIZE, DIFF_LINES};
use std::{io, ops::Range, sync::atomic::AtomicBool};
use crate::chat_index::check_cancel;

pub const MAX_DIFF_FILES: usize = 64;
const MAX_ROWS: usize = DIFF_LINES + MAX_DIFF_FILES * 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiffKind { Header, Hunk, Context, Added, Removed, Marker }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DiffLine {
    pub kind: DiffKind,
    pub old: Option<usize>,
    pub new: Option<usize>,
}
impl DiffLine {
    pub fn body(self, formatted: &str) -> Option<&str> {
        let prefix = self.format("");
        formatted.strip_prefix(&prefix)
    }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DiffMode { #[default] Unified, SideBySide }
/// Classification of the supported review syntax, not a verified Git object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiffFileKind { Text, ModeOnly, RenameOnly, CopyOnly }

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffFile {
    pub kind: DiffFileKind,
    pub old: String,
    pub new: String,
    pub start: usize,
    pub end: usize,
    pub summary: DiffSummary,
}
impl DiffFile {
    pub fn name(&self) -> &str { if self.new == "/dev/null" { &self.old } else { &self.new } }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DiffCopyToken { pub generation: u64, pub start: usize }
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum DiffCopyScope { File(usize), Hunk(usize) }
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub struct DiffSectionToken { pub page:DiffCopyToken,pub scope:DiffCopyScope }

struct IndexedLine { bytes: Range<usize>, line: DiffLine }

pub(crate) struct Diff {
    text: String,
    rows: Vec<IndexedLine>,
    blocks: Vec<usize>,
    hunks: Vec<usize>,
    pub files: Vec<DiffFile>,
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

// Standalone metadata is accepted only for an unambiguous, bounded Git
// subset. Paths are inert display labels; they are never opened or resolved.
fn git_labels(header: &str) -> io::Result<(&str, &str)> {
    let labels = header.strip_prefix("diff --git ").ok_or_else(|| invalid("missing git header"))?;
    let (old, new) = labels.split_once(' ').ok_or_else(|| invalid("missing git path pair"))?;
    let valid = |path: &str, prefix: &str| path.strip_prefix(prefix).is_some_and(|name|
        !name.is_empty() && !name.chars().any(|c| c.is_whitespace() || c.is_control() || c == '"' || c == '\\')
        && name.split('/').all(|part| !matches!(part, "" | "." | "..")));
    if !valid(old, "a/") || !valid(new, "b/") { return Err(invalid("unsupported standalone git path")); }
    Ok((old, new))
}
fn git_mode(line: &str, prefix: &str) -> io::Result<u32> {
    let mode = line.strip_prefix(prefix).ok_or_else(|| invalid("missing git mode"))?;
    if !matches!(mode, "100644" | "100755" | "120000" | "160000") {
        return Err(invalid("unsupported git mode"));
    }
    u32::from_str_radix(mode, 8).map_err(|_| invalid("invalid git mode"))
}
fn standalone_file(lines: &[&str], start: usize, end: usize) -> io::Result<DiffFile> {
    let (header, metadata) = lines.split_first().ok_or_else(|| invalid("empty git preamble"))?;
    let (old, new) = git_labels(header)?;
    let old_name = old.strip_prefix("a/").ok_or_else(|| invalid("old path prefix"))?;
    let new_name = new.strip_prefix("b/").ok_or_else(|| invalid("new path prefix"))?;
    let kind = match metadata {
        [a, b] if old_name == new_name => {
            if git_mode(a, "old mode ")? == git_mode(b, "new mode ")? {
                return Err(invalid("unchanged git mode"));
            }
            DiffFileKind::ModeOnly
        }
        ["similarity index 100%", from, to] if old_name != new_name => {
            if from.strip_prefix("rename from ") == Some(old_name) && to.strip_prefix("rename to ") == Some(new_name) {
                DiffFileKind::RenameOnly
            } else if from.strip_prefix("copy from ") == Some(old_name) && to.strip_prefix("copy to ") == Some(new_name) {
                DiffFileKind::CopyOnly
            } else { return Err(invalid("inconsistent standalone path metadata")); }
        }
        _ => return Err(invalid("unsupported or incomplete standalone git metadata")),
    };
    Ok(DiffFile { kind, old: old.to_owned(), new: new.to_owned(), start, end, summary: DiffSummary::default() })
}
fn standalone_marker(line: &str) -> bool {
    ["similarity index ", "rename from ", "rename to ", "copy from ", "copy to "]
        .iter().any(|prefix| line.starts_with(prefix))
}

impl Diff {
    /// Immutable snapshot: retain raw UTF-8 once and compact metadata, render
    /// only one page. No assumptions about the filesystem after acquisition.
    pub fn parse(text: String) -> io::Result<Self> { Self::parse_cancel(text, None) }
    pub fn parse_cancel(text: String, cancel: Option<&AtomicBool>) -> io::Result<Self> {
        if text.len() as u64 > MAX_FILE_BYTES { return Err(invalid("diff too large")); }
        let mut rows = Vec::new();
        let mut blocks = Vec::new();
        let mut hunks = Vec::new();
        let mut files: Vec<DiffFile> = Vec::new();
        let mut summary = DiffSummary::default();
        let mut current: Option<Hunk> = None;
        let mut pending_old: Option<(String, usize)> = None;
        let mut preamble: Option<usize> = None;
        let mut preamble_lines: Vec<&str> = Vec::new();
        let mut in_change = false;
        let mut marker_allowed = false;
        let mut offset = 0;
        for raw in text.split_inclusive('\n') {
            check_cancel(cancel)?;
            if rows.len() >= MAX_ROWS || raw.len() > MAX_LINE_BYTES { return Err(invalid("diff row limit")); }
            let start = offset;
            offset += raw.len();
            let line = raw.strip_suffix('\n').unwrap_or(raw);
            let line = line.strip_suffix('\r').unwrap_or(line);
            if line.chars().any(|c| c.is_control() && c != '\t') { return Err(invalid("diff control character")); }
            let i = rows.len();
            let header = DiffLine { kind: DiffKind::Header, old: None, new: None };
            // A new Git header is the only mid-stream delimiter for a
            // standalone metadata record. Never reinterpret unfinished hunks.
            if line.starts_with("diff --git ") && pending_old.is_none() {
                if let Some(file_start) = preamble.take() {
                    files.push(standalone_file(&preamble_lines, file_start, i)?);
                    preamble_lines.clear();
                }
            }
            let boundary = current.as_ref().is_some_and(Hunk::done)
                || (current.is_none() && (files.is_empty() || files.last().is_some_and(|f| f.end == i)));
            let meta = if let Some((old, file_start)) = pending_old.take() {
                let new = line.strip_prefix("+++ ").filter(|s| !s.is_empty())
                    .ok_or_else(|| invalid("missing new file header"))?;
                if old == "/dev/null" && new == "/dev/null" { return Err(invalid("invalid null file pair")); }
                files.push(DiffFile { kind: DiffFileKind::Text, old, new: new.to_owned(), start: file_start, end: 0, summary: DiffSummary::default() });
                preamble = None;
                preamble_lines.clear();
                header
            } else if line.starts_with("diff --git ") && boundary && preamble.is_none() {
                if line.len() <= "diff --git ".len() || files.len() >= MAX_DIFF_FILES {
                    return Err(invalid("diff file limit or empty preamble"));
                }
                if let Some(file) = files.last_mut() { file.end = i; }
                current = None;
                preamble = Some(i);
                preamble_lines.clear();
                preamble_lines.push(line);
                in_change = false;
                marker_allowed = false;
                header
            } else if line.starts_with("--- ") && (boundary || preamble.is_some()) {
                if files.len() >= MAX_DIFF_FILES { return Err(invalid("diff file limit")); }
                if preamble_lines.iter().any(|line| standalone_marker(line)) {
                    return Err(invalid("rename or copy with textual edits is unsupported"));
                }
                let old = line.strip_prefix("--- ").filter(|s| !s.is_empty())
                    .ok_or_else(|| invalid("missing old file header"))?;
                if preamble.is_none() {
                    if let Some(file) = files.last_mut() { file.end = i; }
                }
                pending_old = Some((old.to_owned(), preamble.unwrap_or(i)));
                current = None;
                in_change = false;
                marker_allowed = false;
                header
            } else if preamble.is_some() {
                // A narrow Git textual preamble subset. Never interpret these
                // fields as paths or authorize a filesystem operation.
                if preamble_lines.len() >= 6 || !["index ", "new file mode ", "deleted file mode ",
                    "old mode ", "new mode ", "similarity index ", "rename from ", "rename to ",
                    "copy from ", "copy to "].iter().any(|prefix| line.strip_prefix(prefix).is_some_and(|s| !s.is_empty())) {
                    return Err(invalid("unsupported git diff metadata"));
                }
                preamble_lines.push(line);
                header
            } else if line.starts_with("@@ ") {
                let file = files.last_mut().ok_or_else(|| invalid("missing file header"))?;
                if current.as_ref().is_some_and(|h| !h.done()) { return Err(invalid("incomplete hunk")); }
                let next = hunk_header(line)?;
                // Nonzero ranges cannot overlap the preceding consumed ranges
                // of this file; zero-count anchors are kept separate.
                if let Some(prev) = &current {
                    let old_begin = next.old.checked_add(usize::from(next.old_left == 0)).ok_or_else(|| invalid("range overflow"))?;
                    let new_begin = next.new.checked_add(usize::from(next.new_left == 0)).ok_or_else(|| invalid("range overflow"))?;
                    if old_begin < prev.old || new_begin < prev.new { return Err(invalid("overlapping hunks")); }
                }
                current = Some(next);
                hunks.push(i);
                summary.hunks += 1;
                file.summary.hunks += 1;
                in_change = false;
                marker_allowed = false;
                DiffLine { kind: DiffKind::Hunk, old: None, new: None }
            } else if line == "\\ No newline at end of file" {
                if !marker_allowed { return Err(invalid("orphan newline marker")); }
                marker_allowed = false;
                DiffLine { kind: DiffKind::Marker, old: None, new: None }
            } else {
                let file = files.last_mut().ok_or_else(|| invalid("missing file header"))?;
                let hunk = current.as_mut().ok_or_else(|| invalid("missing hunk"))?;
                let kind = match line.as_bytes().first() {
                    Some(b' ') => DiffKind::Context,
                    Some(b'+') => DiffKind::Added,
                    Some(b'-') => DiffKind::Removed,
                    _ => return Err(invalid("unsupported diff row")),
                };
                let meta = hunk.take(kind)?;
                let changed = matches!(kind, DiffKind::Added | DiffKind::Removed);
                if changed && !in_change { blocks.push(i); summary.blocks += 1; file.summary.blocks += 1; }
                in_change = changed;
                marker_allowed = true;
                match kind {
                    DiffKind::Added => { summary.added += 1; file.summary.added += 1; }
                    DiffKind::Removed => { summary.removed += 1; file.summary.removed += 1; }
                    _ => {}
                }
                meta
            };
            rows.push(IndexedLine { bytes: start..start + line.len(), line: meta });
        }
        check_cancel(cancel)?;
        if pending_old.is_some() || current.as_ref().is_some_and(|h| !h.done()) {
            return Err(invalid("truncated diff"));
        }
        if let Some(file_start) = preamble {
            files.push(standalone_file(&preamble_lines, file_start, rows.len())?);
        }
        let file = files.last_mut().ok_or_else(|| invalid("missing diff file"))?;
        file.end = rows.len();
        if files.iter().any(|f| (f.kind == DiffFileKind::Text && f.summary.hunks == 0) || f.end <= f.start) {
            return Err(invalid("file without complete textual hunk"));
        }
        Ok(Self { text, rows, blocks, hunks, files, summary })
    }

    pub fn file_at(&self, row: usize) -> Option<usize> {
        if row >= self.rows.len() { return None; }
        self.files.partition_point(|f| f.start <= row).checked_sub(1)
    }
    fn copy_rows(&self,start:usize,end:usize)->Option<&str>{
        if start>=end||end>self.rows.len(){return None;}
        let first=self.rows.get(start)?.bytes.start;
        let end=self.rows.get(end).map_or(self.text.len(),|r|r.bytes.start);
        self.text.get(first..end)
    }
    pub fn copy_file(&self,index:usize)->Option<&str>{
        let file=self.files.get(index)?;
        self.copy_rows(file.start,file.end)
    }
    /// Return the hunk covering a physical row, or the first hunk of that
    /// same file on the accepted page when the row is a file header.
    pub fn hunk_for(&self,row:usize,page:usize)->Option<usize>{
        let file=self.files.get(self.file_at(row)?)?;
        let i=self.hunks.partition_point(|&h|h<=row);
        if let Some(h)=i.checked_sub(1).and_then(|i|self.hunks.get(i)).copied().filter(|&h|h>=file.start){
            return Some(h);
        }
        self.hunks.get(i).copied().filter(|&h|h<file.end&&h>=page&&h<page.saturating_add(PAGE_SIZE))
    }
    pub fn hunk_ordinal(&self,start:usize)->Option<(usize,usize)>{
        let file=self.files.get(self.file_at(start)?)?;
        let first=self.hunks.partition_point(|&h|h<file.start);
        let i=self.hunks.binary_search(&start).ok()?;
        Some((i.checked_sub(first)?+1,file.summary.hunks))
    }
    /// Original hunk bytes only, including any newline markers, without
    /// inventing file headers or a standalone applicable patch.
    pub fn copy_hunk(&self,start:usize)->Option<&str>{
        let i=self.hunks.binary_search(&start).ok()?;
        let file=self.files.get(self.file_at(start)?)?;
        let end=self.hunks.get(i+1).copied().unwrap_or(file.end).min(file.end);
        self.copy_rows(start,end)
    }
    /// Exact physical page bytes including the last row's original ending.
    pub fn copy_page(&self, start: usize) -> Option<&str> {
        let first = self.rows.get(start)?.bytes.start;
        let end = self.rows.get(start.saturating_add(PAGE_SIZE)).map_or(self.text.len(), |r| r.bytes.start);
        self.text.get(first..end)
    }

    pub fn page(&self, start: usize) -> io::Result<(Vec<super::Row>, bool)> {
        if start >= self.rows.len() { return Err(invalid("diff page outside snapshot")); }
        let end = (start + PAGE_SIZE).min(self.rows.len());
        let rows = self.rows[start..end].iter().enumerate().map(|(i, row)| super::Row {
            index: start+i, text: row.line.format(&self.text[row.bytes.clone()]),
            action: None, diff: Some(row.line), diff_pair: None, terminal: None, chat: None, code: None, fold_action: None,
        }).collect();
        Ok((rows, end < self.rows.len()))
    }

    /// Exact physical anchor, independent of presentation and page size.
    /// With no focus, forward includes the first anchor on the current page;
    /// backward starts before the page. A focused anchor is strictly excluded.
    /// No wrap and no scan of diff text.
    pub fn anchor(&self, start: usize, focused: Option<usize>, command: DiffJump) -> Option<usize> {
        if start >= self.rows.len() { return None; }
        let (anchors, forward) = match command {
            DiffJump::PreviousBlock => (&self.blocks, false),
            DiffJump::NextBlock => (&self.blocks, true),
            DiffJump::PreviousHunk => (&self.hunks, false),
            DiffJump::NextHunk => (&self.hunks, true),
        };
        if focused.is_some_and(|row| row < start || row >= start.saturating_add(PAGE_SIZE) || row >= self.rows.len()) {
            return None;
        }
        let origin = focused.unwrap_or(start);
        if forward {
            let at = anchors.partition_point(|&row| row < origin || (focused.is_some() && row == origin));
            anchors.get(at).copied()
        } else {
            let at = anchors.partition_point(|&row| row < origin).checked_sub(1)?;
            anchors.get(at).copied()
        }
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
    fn file_and_hunk_copy_preserve_boundaries_preamble_and_missing_final_newline()->io::Result<()>{
        let h1="@@ -1 +1 @@\r\n-a\r\n+b\r\n";
        let h2="@@ -5 +5 @@\r\n-c\r\n+d\r\n\\ No newline at end of file\r\n";
        let pre="diff --git a/x b/x\r\nindex aa..bb 100644\r\n--- a/x\r\n+++ b/x\r\n";
        let other="--- a/y\n+++ /dev/null\n@@ -1 +0,0 @@\n-z";
        let first=format!("{pre}{h1}{h2}");
        let d=Diff::parse(format!("{first}{other}"))?;
        assert_eq!(d.copy_file(0),Some(first.as_str()));
        assert_eq!(d.copy_file(1),Some(other));
        assert_eq!(d.copy_file(2),None);
        assert_eq!(d.hunk_for(0,0),Some(4));
        assert_eq!(d.copy_hunk(4),Some(h1));
        assert_eq!(d.copy_hunk(7),Some(h2));
        assert_eq!(d.hunk_ordinal(7),Some((2,2)));
        let last=d.files[1].start+2;
        assert_eq!(d.hunk_for(d.files[1].start,0),Some(last));
        assert_eq!(d.copy_hunk(last),Some("@@ -1 +0,0 @@\n-z"));
        assert_eq!(d.copy_hunk(last+1),None);
        Ok(())
    }
    #[test]
    fn multi_file_git_and_plain_headers_reset_line_ranges_and_track_summaries() -> io::Result<()> {
        let text = "diff --git a/x b/x\r\nindex 0123..4567 100644\r\n--- a/x\r\n+++ b/x\r\n@@ -9 +9 @@\r\n-a\r\n+b\r\n--- a/y\n+++ /dev/null\n@@ -1 +0,0 @@\n-z";
        let d = Diff::parse(text.into())?;
        assert_eq!(d.files.len(), 2);
        assert_eq!(d.files[0].start, 0);
        assert_eq!(d.files[0].end, 7);
        assert_eq!(d.files[1].name(), "a/y");
        assert_eq!(d.files[1].summary.removed, 1);
        assert_eq!(d.summary, DiffSummary { added: 1, removed: 2, hunks: 2, blocks: 2 });
        assert_eq!(d.file_at(6), Some(0));
        assert_eq!(d.file_at(7), Some(1));
        assert_eq!(d.file_at(11), None);
        assert_eq!(d.copy_page(0), Some(text));
        let (rows, _) = d.page(0)?;
        assert_eq!(rows[10].diff.and_then(|m| m.old), Some(1));
        Ok(())
    }
    #[test]
    fn header_like_removed_content_is_not_a_file_boundary_inside_hunk() -> io::Result<()> {
        let d = Diff::parse(patch("@@ -1,2 +1,2 @@\n--- literal\n+++ literal\n a\n"))?;
        assert_eq!(d.files.len(), 1);
        assert_eq!(d.summary.removed, 1);
        assert_eq!(d.summary.added, 1);
        Ok(())
    }
    #[test]
    fn incomplete_file_metadata_binary_and_file_budget_fail_closed() {
        for text in [
            "--- a/x\n+++ b/x\n--- a/y\n+++ b/y\n@@ -1 +1 @@\n-a\n+b\n",
            "diff --git a/x b/x\nBinary files a/x and b/x differ\n",
            "--- a/x\n+++ b/x\n@@ -1,2 +1 @@\n-a\n+b\n--- a/y\n+++ b/y\n@@ -1 +1 @@\n-c\n+d\n",
            "diff --git a/x b/x\nindex a..b\n",
        ] { assert!(Diff::parse(text.into()).is_err(), "{text:?}"); }
        assert!(Diff::parse(patch("@@ -1 +1 @@\n-a\n+b\n").repeat(MAX_DIFF_FILES+1)).is_err());
    }
    #[test]
    fn cancelled_parse_is_not_published_and_copy_preserves_page_boundaries() -> io::Result<()> {
        let cancel = AtomicBool::new(true);
        assert!(Diff::parse_cancel(patch("@@ -1 +1 @@\n-a\n+b\n"), Some(&cancel)).is_err());
        let text = patch(&format!("@@ -1,100 +1,100 @@\r\n{}-last\r\n+last", " x\r\n".repeat(99)));
        let d = Diff::parse(text.clone())?;
        let first = d.copy_page(0).ok_or_else(|| invalid("page"))?;
        let second = d.copy_page(PAGE_SIZE).ok_or_else(|| invalid("page"))?;
        assert_eq!(format!("{first}{second}"), text);
        assert!(d.copy_page(200).is_none());
        Ok(())
    }
    #[test]
    fn exact_anchors_do_not_skip_same_page_or_wrap() -> io::Result<()> {
        let d = Diff::parse(patch("@@ -1,3 +1,3 @@\n-a\n+b\n x\n-c\n+d\n@@ -8 +8 @@\n-e\n+f\n"))?;
        assert_eq!(d.anchor(0, None, DiffJump::NextHunk), Some(2));
        assert_eq!(d.anchor(0, Some(2), DiffJump::NextHunk), Some(8));
        assert_eq!(d.anchor(0, Some(8), DiffJump::NextHunk), None);
        assert_eq!(d.anchor(0, Some(8), DiffJump::PreviousHunk), Some(2));
        assert_eq!(d.anchor(0, Some(2), DiffJump::PreviousHunk), None);
        assert_eq!(d.anchor(0, None, DiffJump::NextBlock), Some(3));
        assert_eq!(d.anchor(0, Some(3), DiffJump::NextBlock), Some(6));
        assert_eq!(d.anchor(0, Some(6), DiffJump::NextBlock), Some(9));
        assert_eq!(d.anchor(0, Some(99), DiffJump::NextBlock), None);
        Ok(())
    }

    #[test]
    fn standalone_metadata_mixed_with_text_preserves_exact_bytes_and_scope() -> io::Result<()> {
        let mode = "diff --git a/x b/x\r\nold mode 100644\r\nnew mode 100755\r\n";
        let rename = "diff --git a/old b/new\nsimilarity index 100%\nrename from old\nrename to new\n";
        let text = "diff --git a/z b/z\n--- a/z\n+++ b/z\n@@ -1 +1 @@\n-a\n+b\n";
        let copy = "diff --git a/src b/dst\nsimilarity index 100%\ncopy from src\ncopy to dst";
        let all = format!("{mode}{rename}{text}{copy}");
        let d = Diff::parse(all.clone())?;
        assert_eq!(d.files.iter().map(|f| f.kind).collect::<Vec<_>>(),
            vec![DiffFileKind::ModeOnly, DiffFileKind::RenameOnly, DiffFileKind::Text, DiffFileKind::CopyOnly]);
        for (i, section) in [mode, rename, text, copy].into_iter().enumerate() {
            assert_eq!(d.copy_file(i), Some(section));
            assert_eq!(d.file_at(d.files[i].start), Some(i));
            assert_eq!(d.file_at(d.files[i].end - 1), Some(i));
        }
        assert_eq!(d.copy_page(0), Some(all.as_str()));
        assert_eq!(d.summary, DiffSummary { added: 1, removed: 1, hunks: 1, blocks: 1 });
        assert_eq!(d.hunk_for(0, 0), None);
        assert_eq!(d.hunk_for(d.files[1].start, 0), None);
        let h = d.files[2].start + 3;
        assert_eq!(d.anchor(0, None, DiffJump::NextHunk), Some(h));
        assert_eq!(d.hunk_for(d.files[3].start, 0), None);
        assert_eq!(d.copy_hunk(h), Some("@@ -1 +1 @@\n-a\n+b\n"));
        Ok(())
    }

    #[test]
    fn standalone_metadata_never_fabricates_hunks_or_changed_lines() -> io::Result<()> {
        let raw = "diff --git a/a b/b\nsimilarity index 100%\nrename from a\nrename to b";
        let d = Diff::parse(raw.into())?;
        assert_eq!(d.summary, DiffSummary::default());
        let (rows, more) = d.page(0)?;
        assert!(!more);
        assert_eq!(rows.len(), 4);
        assert!(rows.iter().all(|r| r.diff == Some(DiffLine { kind: DiffKind::Header, old: None, new: None })));
        assert_eq!(d.anchor(0, None, DiffJump::NextBlock), None);
        assert_eq!(d.hunk_for(0, 0), None);
        Ok(())
    }

    #[test]
    fn standalone_metadata_rejects_mismatches_partial_and_unsupported_forms() {
        for raw in [
            "diff --git a/x b/x\nold mode 100644\nnew mode 100644\n",
            "diff --git a/x b/y\nold mode 100644\nnew mode 100755\n",
            "diff --git a/x b/x\nold mode 100644\nnew mode 999999\n",
            "diff --git a/x b/y\nsimilarity index 99%\nrename from x\nrename to y\n",
            "diff --git a/x b/y\nsimilarity index 100%\nrename from other\nrename to y\n",
            "diff --git a/x b/y\nsimilarity index 100%\nrename from x\ncopy to y\n",
            "diff --git a/x b/y\nsimilarity index 100%\nrename from x\n",
            "diff --git a/../x b/y\nsimilarity index 100%\nrename from ../x\nrename to y\n",
            "diff --git a/x b/x\nold mode 100644\nnew mode 100755\nindex a..b\n",
            "diff --git a/x b/y\nsimilarity index 100%\nrename from x\nrename to y\n--- a/x\n+++ b/y\n@@ -1 +1 @@\n-a\n+b\n",
            "diff --git a/x b/x\nold mode 100644\ndiff --git a/y b/y\nold mode 100644\nnew mode 100755\n",
        ] { assert!(Diff::parse(raw.into()).is_err(), "{raw:?}"); }
    }

    #[test]
    fn metadata_file_limit_and_textual_mode_changes_remain_checked() -> io::Result<()> {
        let mode = "diff --git a/x b/x\nold mode 100644\nnew mode 100755\n";
        assert_eq!(Diff::parse(mode.repeat(MAX_DIFF_FILES))?.files.len(), MAX_DIFF_FILES);
        assert!(Diff::parse(mode.repeat(MAX_DIFF_FILES + 1)).is_err());
        let raw = format!("{mode}--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n");
        let d = Diff::parse(raw.clone())?;
        assert_eq!(d.files[0].kind, DiffFileKind::Text);
        assert_eq!(d.copy_file(0), Some(raw.as_str()));
        Ok(())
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
        assert_eq!(d.anchor(5000, None, DiffJump::PreviousBlock), Some(3));
        let d = Diff::parse(patch(&format!("@@ -1,102 +1,102 @@\n-a\n+b\n{}-c\n+d\n", " x\n".repeat(100))))?;
        assert_eq!(d.summary.blocks, 2);
        assert_eq!(d.anchor(0, None, DiffJump::NextBlock), Some(3));
        assert_eq!(d.anchor(0, Some(3), DiffJump::NextBlock), Some(105));
        assert_eq!(d.anchor(100, None, DiffJump::PreviousBlock), Some(3));
        Ok(())
    }
}
