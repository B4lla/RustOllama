//! Map native text hit tests to real buffer bytes, never synthetic caret bytes.
use crate::{CodeSpan, Selection, SourceToken};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerSelection { Caret, Extend, Word, Line }
impl PointerSelection {
    pub fn from_click(shift: bool, count: usize) -> Self {
        if shift { Self::Extend } else if count >= 3 { Self::Line }
        else if count == 2 { Self::Word } else { Self::Caret }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpanHit { pub start: usize, pub len: usize, pub synthetic: bool, pub expanded_tab: bool }
impl SpanHit {
    /// The toolkit reports a byte index into its shaped text. Reject invalid
    /// boundaries rather than approximating an offset inside a UTF-8 scalar.
    pub fn offset(self, displayed: &str, index: usize) -> Option<usize> {
        if self.expanded_tab {
            if self.len != 1 || displayed.is_empty() || displayed.len() > 4
                || !displayed.bytes().all(|b| b == b' ') || index > displayed.len() { return None; }
            return self.start.checked_add(usize::from(index * 2 >= displayed.len()));
        }
        if displayed.len() != self.len || index > self.len || !displayed.is_char_boundary(index) {
            return None;
        }
        self.start.checked_add(if self.synthetic { 0 } else { index })
    }
}
pub fn span_hits(spans: &[CodeSpan]) -> impl Iterator<Item = SpanHit> + '_ {
    let mut start = 0usize;
    spans.iter().map(move |span| {
        let hit = SpanHit { start, len: span.text.len(), synthetic: span.caret, expanded_tab: false };
        if !span.caret { start += span.text.len(); }
        hit
    })
}
/// Render tab stops as spaces without altering the buffer. A placeholder
/// space makes a truly empty non-active row hittable at byte zero.
pub fn display_spans(spans: &[CodeSpan]) -> Vec<(CodeSpan, SpanHit)> {
    let mut out = Vec::new();
    let mut column = 0usize;
    for (span, hit) in spans.iter().zip(span_hits(spans)) {
        if span.caret {
            out.push((span.clone(), hit));
            continue;
        }
        let mut start = 0usize;
        for (i, _) in span.text.match_indices('\t') {
            if i > start {
                let mut part = span.clone();
                part.text = span.text[start..i].to_owned();
                column += crate::unicode::column(&part.text);
                out.push((part, SpanHit { start: hit.start+start, len: i-start, synthetic: false, expanded_tab: false }));
            }
            let width = 4-column%4;
            let mut part = span.clone();
            part.text = " ".repeat(width);
            out.push((part, SpanHit { start: hit.start+i, len: 1, synthetic: false, expanded_tab: true }));
            column += width;
            start = i+1;
        }
        if start < span.text.len() {
            let mut part = span.clone();
            part.text = span.text[start..].to_owned();
            column += crate::unicode::column(&part.text);
            out.push((part, SpanHit { start: hit.start+start, len: span.text.len()-start, synthetic: false, expanded_tab: false }));
        }
    }
    if out.is_empty() {
        out.push((CodeSpan { text: " ".into(), kind: crate::CodeKind::Plain,
            selected: false, matched: false, caret: false },
            SpanHit { start: 0, len: 1, synthetic: true, expanded_tab: false }));
    }
    out
}
pub(crate) fn class(c: char) -> u8 {
    if c.is_alphanumeric() || c == '_' { 1 } else if c.is_whitespace() { 2 } else { 0 }
}
fn word(line: &str, at: usize) -> std::ops::Range<usize> {
    if line.is_empty() { return 0..0; }
    let at = if at == line.len() { line.char_indices().next_back().map_or(0, |(i,_)| i) } else { at };
    let Some(c) = line[at..].chars().next() else { return at..at; };
    let kind = class(c);
    let mut start = at;
    let base = at + c.len_utf8();
    let mut end = base;
    if kind != 0 {
        for (i,c) in line[..at].char_indices().rev() {
            if class(c) != kind { break; }
            start = i;
        }
        for (i,c) in line[base..].char_indices() {
            if class(c) != kind { break; }
            end = base + i + c.len_utf8();
        }
    }
    crate::unicode::floor(line, start)..crate::unicode::ceil(line, end)
}

/// Physical line-relative byte to a validated document selection. CRLF is
/// excluded from line hits; extension can include it between physical lines.
pub(crate) fn selection_at(text: &str, current: Selection, line: usize, byte: usize,
    mode: PointerSelection) -> Option<Selection> {
    let start = crate::input::line_start(text, line)?;
    let raw_end = text[start..].find('\n').map_or(text.len(), |i| start+i);
    let end = if raw_end > start && text.as_bytes()[raw_end-1] == b'\r' { raw_end-1 } else { raw_end };
    let content = &text[start..end];
    if byte > content.len() || !content.is_char_boundary(byte) || !current.valid(text) { return None; }
    let byte = crate::unicode::nearest(content, byte);
    let pos = start.checked_add(byte)?;
    Some(match mode {
        PointerSelection::Caret => Selection::collapsed(pos),
        PointerSelection::Extend => Selection { anchor: current.anchor, head: pos },
        PointerSelection::Word => {
            let r = word(content, byte);
            Selection { anchor: start+r.start, head: start+r.end }
        }
        PointerSelection::Line => Selection { anchor: start, head: end },
    })
}

/// Retain the initial selection unit throughout a single gesture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PointerDrag {
    pub token: SourceToken,
    pub initial: Selection,
    pub mode: PointerSelection,
}
impl PointerDrag {
    pub fn target(self, text: &str, line: usize, byte: usize) -> Option<Selection> {
        let target = selection_at(text, self.initial, line, byte, self.mode)?;
        if matches!(self.mode, PointerSelection::Caret | PointerSelection::Extend) {
            return Some(Selection { anchor: self.initial.anchor, head: target.head });
        }
        let origin = self.initial.range();
        let other = target.range();
        Some(if other.start < origin.start {
            Selection { anchor: origin.end, head: other.start }
        } else if other.end > origin.end {
            Selection { anchor: origin.start, head: other.end }
        } else { self.initial })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CodeKind;
    fn span(text: &str, caret: bool) -> CodeSpan {
        CodeSpan { text: text.into(), kind: CodeKind::Plain, selected: false, matched: false, caret }
    }
    #[test]
    fn synthetic_caret_does_not_shift_following_utf8_bytes() {
        let spans = [span("é", false), span("│", true), span("日本", false)];
        let hits: Vec<_> = span_hits(&spans).collect();
        assert_eq!(hits[0].offset("é", 2), Some(2));
        assert_eq!(hits[0].offset("é", 1), None);
        assert_eq!(hits[1].offset("│", 3), Some(2));
        assert_eq!(hits[2].offset("日本", 3), Some(5));
        assert_eq!(hits[2].offset("日本", 7), None);
    }
    #[test]
    fn word_line_and_extend_preserve_crlf_and_unicode() {
        let text = "é_名 + x\r\n次 行\n";
        let initial = Selection::default();
        let word = selection_at(text, initial, 1, 2, PointerSelection::Word).unwrap();
        assert_eq!(&text[word.range()], "é_名");
        let punct = selection_at(text, initial, 1, 7, PointerSelection::Word).unwrap();
        assert_eq!(&text[punct.range()], "+");
        let line = selection_at(text, initial, 1, 0, PointerSelection::Line).unwrap();
        assert_eq!(&text[line.range()], "é_名 + x");
        let extend = selection_at(text, word, 2, 3, PointerSelection::Extend).unwrap();
        assert_eq!(&text[extend.range()], "é_名 + x\r\n次");
        assert!(selection_at(text, initial, 1, 1, PointerSelection::Caret).is_none());
        assert!(selection_at(text, initial, 1, 100, PointerSelection::Caret).is_none());
    }
    #[test]
    fn tabs_and_empty_placeholders_map_back_to_original_bytes() {
        let displayed = display_spans(&[span("é\t日", false)]);
        assert_eq!(displayed.iter().map(|(s,_)| s.text.as_str()).collect::<Vec<_>>(), vec!["é", "   ", "日"]);
        let (tab, hit) = &displayed[1];
        assert_eq!(hit.offset(&tab.text, 1), Some(2));
        assert_eq!(hit.offset(&tab.text, 2), Some(3));
        assert_eq!(displayed[2].1.offset("日", 3), Some(6));
        let empty = display_spans(&[]);
        assert_eq!(empty[0].1.offset(" ", 1), Some(0));
    }
    #[test]
    fn pointer_hits_snap_to_grapheme_boundaries() {
        let text = "e\u{301}👩‍💻";
        let s = selection_at(text, Selection::default(), 1, 1, PointerSelection::Caret).unwrap();
        assert_eq!(s.head, 0);
        let s = selection_at(text, Selection::default(), 1, 3, PointerSelection::Word).unwrap();
        assert_eq!(&text[s.range()], "👩‍💻");
    }
    #[test]
    fn drag_reverses_across_words_without_losing_initial_word() {
        let text = "one two three";
        let initial = selection_at(text, Selection::default(), 1, 5, PointerSelection::Word).unwrap();
        let drag = PointerDrag { token: SourceToken { tab: 1, revision: 0 }, initial, mode: PointerSelection::Word };
        assert_eq!(drag.target(text, 1, 1), Some(Selection { anchor: 7, head: 0 }));
        assert_eq!(&text[drag.target(text, 1, 9).unwrap().range()], "two three");
        assert_eq!(drag.target(text, 1, 5), Some(initial));
    }
    #[test]
    fn line_drag_includes_intervening_crlf_but_not_final_ending() {
        let text = "a\r\né\r\nc\r\n";
        let initial = selection_at(text, Selection::default(), 2, 0, PointerSelection::Line).unwrap();
        let drag = PointerDrag { token: SourceToken { tab: 1, revision: 0 }, initial, mode: PointerSelection::Line };
        assert_eq!(&text[drag.target(text, 1, 0).unwrap().range()], "a\r\né");
        assert_eq!(&text[drag.target(text, 3, 0).unwrap().range()], "é\r\nc");
    }
    #[test]
    fn shift_drag_retains_anchor_and_rejects_invalid_bytes() {
        let text = "aé\n日";
        let drag = PointerDrag { token: SourceToken { tab: 1, revision: 0 },
            initial: Selection { anchor: 3, head: 0 }, mode: PointerSelection::Extend };
        assert_eq!(drag.target(text, 2, 3), Some(Selection { anchor: 3, head: 7 }));
        assert!(drag.target(text, 1, 2).is_none());
    }
    #[test]
    fn empty_lines_and_click_modifiers_are_deterministic() {
        assert_eq!(selection_at("\n", Selection::default(), 1, 0, PointerSelection::Word), Some(Selection::default()));
        assert_eq!(PointerSelection::from_click(false, 1), PointerSelection::Caret);
        assert_eq!(PointerSelection::from_click(false, 2), PointerSelection::Word);
        assert_eq!(PointerSelection::from_click(false, 3), PointerSelection::Line);
        assert_eq!(PointerSelection::from_click(true, 3), PointerSelection::Extend);
    }
}
