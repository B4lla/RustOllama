//! Read-only comparison projection helpers. Raw physical rows remain the
//! sole navigation and clipboard source of truth.
use crate::{DiffKind, Row};
#[cfg(test)]
use crate::{Locale,Text};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DiffCell {
    pub index: usize,
    pub line: usize,
    pub kind: DiffKind,
    pub text: String,
    pub changed: Option<Range<usize>>,
}
impl DiffCell {
    pub fn segments(&self) -> [(&str, bool); 3] {
        let Some(range) = &self.changed else { return [(&self.text,false), ("",false), ("",false)]; };
        match (self.text.get(..range.start), self.text.get(range.clone()), self.text.get(range.end..)) {
            (Some(a),Some(b),Some(c)) => [(a,false),(b,true),(c,false)],
            _ => [(&self.text,false), ("",false), ("",false)],
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DiffPair { pub old: Option<DiffCell>, pub new: Option<DiffCell> }

fn cell(row: &Row, old: bool) -> Option<DiffCell> {
    let line = row.diff?;
    let number = if old { line.old? } else { line.new? };
    let body = line.body(&row.text)?;
    let text = body.get(1..)?.to_owned();
    Some(DiffCell { index: row.index, line: number, kind: line.kind, text, changed: None })
}
/// Equal grapheme prefix/suffix, never byte-split emoji or combining marks.
/// Not a semantic line-matching algorithm; bounded by physical line length.
fn changed_ranges(a: &str, b: &str) -> (Range<usize>, Range<usize>) {
    let mut prefix = 0;
    for (x,y) in a.graphemes(true).zip(b.graphemes(true)) {
        if x != y { break; }
        prefix += x.len();
    }
    let mut suffix = 0;
    for (x,y) in a[prefix..].graphemes(true).rev().zip(b[prefix..].graphemes(true).rev()) {
        if x != y { break; }
        suffix += x.len();
    }
    (prefix..a.len()-suffix, prefix..b.len()-suffix)
}
fn make_pair(mut old: Option<DiffCell>, mut new: Option<DiffCell>) -> DiffPair {
    if let (Some(a), Some(b)) = (&mut old, &mut new) {
        if a.kind == DiffKind::Removed && b.kind == DiffKind::Added {
            let (left,right) = changed_ranges(&a.text, &b.text);
            a.changed = Some(left);
            b.changed = Some(right);
        }
    }
    DiffPair { old, new }
}
pub(crate) fn context_pair(row:&Row)->Row {
    paired_row(row,make_pair(cell(row,true),cell(row,false)))
}
pub(crate) fn change_pair(base:&Row,old:Option<&Row>,new:Option<&Row>)->Row {
    paired_row(base,make_pair(old.and_then(|r|cell(r,true)),new.and_then(|r|cell(r,false))))
}
pub(crate) fn review_marker(mut row:Row,text:String)->Row {
    row.text=text;row.diff=None;row.diff_pair=None;row.action=None;row.fold_action=None;row
}
fn paired_row(base: &Row, pair: DiffPair) -> Row {
    let mut row = base.clone();
    row.diff_pair = Some(pair);
    row
}
/// Keep three context lines at each edge of a long physical run and
/// replace its middle with one explicitly non-diff, read-only marker.
/// Never fold headers, markers, changes or rows from a neighboring page.
#[cfg(test)]
pub(crate) fn fold_context(rows: &[Row], locale: Locale) -> Vec<Row> {
    const EDGE: usize = 3;
    let mut out = Vec::with_capacity(rows.len());
    let mut i = 0;
    while i < rows.len() {
        let start = i;
        if !rows[i].diff.is_some_and(|line| line.kind == DiffKind::Context) {
            out.push(rows[i].clone());
            i += 1;
            continue;
        }
        while i < rows.len() && rows[i].diff.is_some_and(|line| line.kind == DiffKind::Context) {
            i += 1;
        }
        let run = &rows[start..i];
        // Replacing a single line would not reduce the displayed row count.
        if run.len() <= 2 * EDGE + 1 {
            out.extend_from_slice(run);
            continue;
        }
        out.extend_from_slice(&run[..EDGE]);
        let mut marker = run[EDGE].clone();
        marker.text = format!("… {} {} …", run.len() - 2 * EDGE, locale.text(Text::DiffHiddenContext));
        marker.diff = None;
        marker.diff_pair = None;
        marker.action = None;
        marker.fold_action = None;
        out.push(marker);
        out.extend_from_slice(&run[run.len() - EDGE..]);
    }
    out
}

#[cfg(test)]
pub(crate) fn project(rows: &[Row]) -> Vec<Row> {
    let mut out = Vec::with_capacity(rows.len());
    let mut i = 0;
    while i < rows.len() {
        let row = &rows[i];
        match row.diff.map(|d| d.kind) {
            Some(DiffKind::Context) => {
                out.push(paired_row(row, make_pair(cell(row,true), cell(row,false))));
                i += 1;
            }
            Some(DiffKind::Added | DiffKind::Removed) => {
                let start = i;
                while i < rows.len() && rows[i].diff.is_some_and(|d| matches!(d.kind, DiffKind::Added | DiffKind::Removed)) {
                    i += 1;
                }
                let run = &rows[start..i];
                let removed: Vec<_> = run.iter().filter(|r| r.diff.is_some_and(|d| d.kind == DiffKind::Removed)).collect();
                let added: Vec<_> = run.iter().filter(|r| r.diff.is_some_and(|d| d.kind == DiffKind::Added)).collect();
                for slot in 0..removed.len().max(added.len()) {
                    let old = removed.get(slot).copied();
                    let new = added.get(slot).copied();
                    let base = match (old,new) {
                        (Some(a),Some(b)) => if a.index < b.index { a } else { b },
                        (Some(a),None) | (None,Some(a)) => a,
                        (None,None) => continue,
                    };
                    out.push(paired_row(base, make_pair(old.and_then(|r| cell(r,true)),new.and_then(|r| cell(r,false)))));
                }
            }
            _ => { out.push(row.clone()); i += 1; }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{diff::Diff, PAGE_SIZE};
    use std::io;
    #[test]
    fn pairs_unequal_runs_context_and_headers_without_losing_source_indices() -> io::Result<()> {
        let diff = Diff::parse("--- a/x\n+++ b/x\n@@ -1,3 +1,2 @@\n a\n-old\n-extra\n+new\n".into())?;
        let (raw, _) = diff.page(0)?;
        let rows = project(&raw);
        assert_eq!(rows.len(), 6);
        assert!(rows[..3].iter().all(|r| r.diff_pair.is_none()));
        let context = rows[3].diff_pair.as_ref().expect("context");
        assert_eq!(context.old.as_ref().map(|c| c.line), Some(1));
        assert_eq!(context.new.as_ref().map(|c| c.line), Some(1));
        let pair = rows[4].diff_pair.as_ref().expect("pair");
        assert_eq!(pair.old.as_ref().map(|c| c.text.as_str()), Some("old"));
        assert_eq!(pair.new.as_ref().map(|c| c.text.as_str()), Some("new"));
        let extra = rows[5].diff_pair.as_ref().expect("extra");
        assert!(extra.new.is_none());
        assert_eq!(extra.old.as_ref().map(|c| c.index), Some(5));
        assert_eq!(raw.len(), 7);
        Ok(())
    }
    #[test]
    fn highlights_are_grapheme_safe_and_no_newline_marker_breaks_pairing() -> io::Result<()> {
        let (a,b) = changed_ranges("a👩‍💻z", "a👩‍🔬z");
        assert_eq!(&"a👩‍💻z"[a], "👩‍💻");
        assert_eq!(&"a👩‍🔬z"[b], "👩‍🔬");
        let (a,b) = changed_ranges("e\u{301}", "e");
        assert_eq!(a, 0..3);
        assert_eq!(b, 0..1);
        let diff = Diff::parse("--- a/x\n+++ b/x\n@@ -1 +1 @@\n-x\n\\ No newline at end of file\n+y\n".into())?;
        let (raw, _) = diff.page(0)?;
        let rows = project(&raw);
        assert_eq!(rows.len(), raw.len());
        assert!(rows[3].diff_pair.as_ref().is_some_and(|p| p.new.is_none()));
        assert!(rows[4].diff_pair.is_none());
        assert!(rows[5].diff_pair.as_ref().is_some_and(|p| p.old.is_none()));
        Ok(())
    }
    #[test]
    fn folding_keeps_edges_changes_and_exact_physical_indices() -> io::Result<()> {
        let patch = format!("--- a/x\n+++ b/x\n@@ -1,12 +1,12 @@\n{}-old\n+new\n", " x\n".repeat(11));
        let diff = Diff::parse(patch.clone())?;
        let (raw, _) = diff.page(0)?;
        let folded = fold_context(&raw, Locale::En);
        assert_eq!(folded.len(), raw.len() - 4);
        let marker = &folded[6];
        assert_eq!(marker.index, 6);
        assert!(marker.diff.is_none() && marker.action.is_none());
        assert!(marker.text.contains("5"));
        assert!(marker.text.contains(Locale::En.text(Text::DiffHiddenContext)));
        assert_eq!(folded[7].index, 11);
        assert_eq!(folded.last().map(|r| r.index), raw.last().map(|r| r.index));
        let paired = project(&folded);
        assert_eq!(paired.iter().filter(|r| r.diff.is_none()).count(), 1);
        assert!(paired.last().is_some_and(|r| r.diff_pair.as_ref().is_some_and(|p| p.old.is_some() && p.new.is_some())));
        assert_eq!(diff.copy_page(0), Some(patch.as_str()));
        Ok(())
    }

    #[test]
    fn folding_is_page_local_and_leaves_short_runs_unchanged() -> io::Result<()> {
        let patch = format!("--- a/x\n+++ b/x\n@@ -1,106 +1,106 @@\n{}-old\n+new\n", " x\n".repeat(105));
        let d = Diff::parse(patch)?;
        let (first, _) = d.page(0)?;
        let (second, _) = d.page(PAGE_SIZE)?;
        let folded = fold_context(&first, Locale::Es);
        assert_eq!(folded.first().map(|r| r.index), Some(0));
        assert_eq!(folded.last().map(|r| r.index), Some(PAGE_SIZE - 1));
        assert!(folded.iter().any(|r| r.text.contains(Locale::Es.text(Text::DiffHiddenContext))));
        // The second page has eight context lines; the first hidden index is local.
        let tail = fold_context(&second, Locale::Es);
        assert_eq!(tail.first().map(|r| r.index), Some(PAGE_SIZE));
        assert_eq!(tail.iter().filter(|r| r.diff.is_none()).count(), 1);
        assert_eq!(fold_context(&second[..7], Locale::Es), second[..7]);
        Ok(())
    }

    #[test]
    fn metadata_headers_remain_flat_in_paired_and_folded_views() -> io::Result<()> {
        let raw = "diff --git a/x b/x\nold mode 100644\nnew mode 100755\n";
        let d = Diff::parse(raw.into())?;
        let (page, _) = d.page(0)?;
        assert_eq!(project(&page), page);
        assert_eq!(fold_context(&page, Locale::Es), page);
        assert_eq!(d.copy_file(0), Some(raw));
        Ok(())
    }

    #[test]
    fn projection_is_page_local_and_never_uses_an_off_page_partner() -> io::Result<()> {
        let text = format!("--- a/x\n+++ b/x\n@@ -1,97 +1,97 @@\n{}{}", "-x\n".repeat(97), "+y\n".repeat(97));
        let d = Diff::parse(text)?;
        let (first, _) = d.page(0)?;
        let (second, _) = d.page(PAGE_SIZE)?;
        let a = project(&first);
        let b = project(&second);
        assert_eq!(a.len(), PAGE_SIZE);
        assert!(a[3..].iter().all(|r| r.diff_pair.as_ref().is_some_and(|p| p.new.is_none())));
        assert!(b.iter().all(|r| r.diff_pair.as_ref().is_some_and(|p| p.old.is_none())));
        Ok(())
    }
}
