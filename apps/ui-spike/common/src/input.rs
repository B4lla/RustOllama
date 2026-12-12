//! Shared keyboard editing semantics; no OS events or clipboard access here.
use crate::{EditCommand, EditError, MAX_QUERY_BYTES};
use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InputMode { #[default] Edit, Find, Line, Replace }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Motion { Left, Right, Up, Down, Home, End, DocumentStart, DocumentEnd, WordLeft, WordRight, PageUp, PageDown }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key<'a> {
    Insert(&'a str), Paste(&'a str), Move(Motion, bool), Backspace, Delete,
    SelectAll, Undo, Redo, Find, Line, Replace, Enter, Escape, Copy, Cut, PasteRequest, Indent, Outdent, DeleteWordBackward, DeleteWordForward,
}

pub fn keyboard<'a>(name: &str, text: Option<&'a str>, shift: bool, primary: bool, alt: bool) -> Option<Key<'a>> {
    if alt { return None; }
    if primary {
        return match name.to_ascii_lowercase().as_str() {
            "]" => Some(Key::Indent), "[" => Some(Key::Outdent),
            "a" => Some(Key::SelectAll), "c" => Some(Key::Copy), "x" => Some(Key::Cut),
            "v" => Some(Key::PasteRequest), "f" => Some(Key::Find), "g" => Some(Key::Line), "h" => Some(Key::Replace),
            "z" if shift => Some(Key::Redo), "z" => Some(Key::Undo), "y" => Some(Key::Redo),
            "left" => Some(Key::Move(Motion::WordLeft, shift)),
            "right" => Some(Key::Move(Motion::WordRight, shift)),
            "backspace" => Some(Key::DeleteWordBackward),
            "delete" => Some(Key::DeleteWordForward),
            "home" => Some(Key::Move(Motion::DocumentStart, shift)),
            "end" => Some(Key::Move(Motion::DocumentEnd, shift)),
            _ => None,
        };
    }
    match name {
        "left" => Some(Key::Move(Motion::Left, shift)), "right" => Some(Key::Move(Motion::Right, shift)),
        "up" => Some(Key::Move(Motion::Up, shift)), "down" => Some(Key::Move(Motion::Down, shift)),
        "home" => Some(Key::Move(Motion::Home, shift)), "end" => Some(Key::Move(Motion::End, shift)),
        "pageup" => Some(Key::Move(Motion::PageUp, shift)), "pagedown" => Some(Key::Move(Motion::PageDown, shift)),
        "backspace" => Some(Key::Backspace), "delete" => Some(Key::Delete),
        "enter" => Some(Key::Enter), "escape" => Some(Key::Escape),
        "tab" => None, // keep keyboard focus traversal
        _ => text.filter(|t| !t.is_empty() && !t.chars().any(char::is_control)).map(Key::Insert),
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Selection { pub anchor: usize, pub head: usize }
impl Selection {
    pub fn range(self) -> Range<usize> { self.anchor.min(self.head)..self.anchor.max(self.head) }
    pub fn collapsed(at: usize) -> Self { Self { anchor: at, head: at } }
    pub fn valid(self, text: &str) -> bool {
        self.anchor <= text.len() && self.head <= text.len()
            && text.is_char_boundary(self.anchor) && text.is_char_boundary(self.head)
    }
    pub fn moved(self, text: &str, motion: Motion, extend: bool) -> Self {
        let range = self.range();
        let head = if !extend && !range.is_empty() && matches!(motion, Motion::Left | Motion::WordLeft) { range.start }
            else if !extend && !range.is_empty() && matches!(motion, Motion::Right | Motion::WordRight) { range.end }
            else { target(text, self.head, motion) };
        Self { anchor: if extend { self.anchor } else { head }, head }
    }
    pub fn word_deletion(self, text: &str, backwards: bool) -> Range<usize> {
        let range = self.range();
        if !range.is_empty() { return range; }
        if backwards { word_left(text, self.head)..self.head } else { self.head..word_right(text, self.head) }
    }
    pub fn deletion(self, text: &str, backwards: bool) -> Range<usize> {
        let range = self.range();
        if !range.is_empty() { return range; }
        if !crate::unicode::boundary(text, self.head) {
            return crate::unicode::floor(text, self.head)..crate::unicode::ceil(text, self.head);
        }
        if backwards { previous(text, self.head)..self.head } else { self.head..next(text, self.head) }
    }
}
fn previous(text: &str, at: usize) -> usize { crate::unicode::previous(text, at) }
fn next(text: &str, at: usize) -> usize { crate::unicode::next(text, at) }
fn start_of(text: &str, at: usize) -> usize { text[..at].rfind('\n').map_or(0, |i| i+1) }
fn end_of(text: &str, at: usize) -> usize {
    let end = text[at..].find('\n').map_or(text.len(), |i| at+i);
    if end > at && text.as_bytes()[end-1] == b'\r' { end-1 } else { end }
}
fn at_column(text: &str, start: usize, column: usize) -> usize {
    let end = end_of(text, start);
    start + crate::unicode::at_column(&text[start..end], column)
}
fn word_left(text: &str, at: usize) -> usize {
    let mut pos = at;
    while pos > 0 {
        let p = previous(text, pos);
        if !text[p..pos].chars().all(char::is_whitespace) { break; }
        pos = p;
    }
    if pos == 0 { return 0; }
    let p = previous(text, pos);
    let kind = text[p..pos].chars().next().map(crate::pointer::class).unwrap_or(0);
    pos = p;
    if kind == 0 { return pos; }
    while pos > 0 {
        let p = previous(text, pos);
        if text[p..pos].chars().next().map(crate::pointer::class) != Some(kind) { break; }
        pos = p;
    }
    pos
}
fn word_right(text: &str, at: usize) -> usize {
    let mut pos = at;
    let Some(c) = text[pos..].chars().next() else { return pos; };
    let kind = crate::pointer::class(c);
    if kind != 2 {
        pos = next(text, pos);
        if kind != 0 {
            while let Some(c) = text[pos..].chars().next() {
                if crate::pointer::class(c) != kind { break; }
                pos = next(text, pos);
            }
        }
    }
    while text[pos..].chars().next().is_some_and(char::is_whitespace) { pos = next(text, pos); }
    pos
}
fn target(text: &str, at: usize, motion: Motion) -> usize {
    target_with_column(text, at, motion, None)
}
fn target_with_column(text: &str, at: usize, motion: Motion, preferred: Option<usize>) -> usize {
    let start = start_of(text, at);
    let column = preferred.unwrap_or_else(|| crate::unicode::column(&text[start..at]));
    match motion {
        Motion::Left => previous(text, at), Motion::Right => next(text, at),
        Motion::Home => start, Motion::End => end_of(text, at),
        Motion::DocumentStart => 0, Motion::DocumentEnd => text.len(),
        Motion::WordLeft => word_left(text, at), Motion::WordRight => word_right(text, at),
        Motion::PageUp | Motion::PageDown => {
            let line = text[..start].bytes().filter(|&b| b == b'\n').count() + 1;
            let last = text.bytes().filter(|&b| b == b'\n').count() + 1;
            let destination = if motion == Motion::PageUp { line.saturating_sub(crate::PAGE_SIZE).max(1) }
                else { line.saturating_add(crate::PAGE_SIZE).min(last) };
            line_start(text, destination).map_or(at, |start| at_column(text, start, column))
        },
        Motion::Up if start > 0 => at_column(text, start_of(text, start-1), column),
        Motion::Down => text[at..].find('\n').map_or(at, |i| at_column(text, at+i+1, column)),
        _ => at,
    }
}
/// Retain the original grapheme column through repeated vertical movement.
pub(crate) fn vertical_move(selection: Selection, text: &str, motion: Motion,
    extend: bool, column: &mut Option<usize>) -> Selection {
    let start = start_of(text, selection.head);
    let preferred = *column.get_or_insert_with(|| crate::unicode::column(&text[start..selection.head]));
    let head = target_with_column(text, selection.head, motion, Some(preferred));
    Selection { anchor: if extend { selection.anchor } else { head }, head }
}
pub(crate) fn line_start(text: &str, line: usize) -> Option<usize> {
    if line == 0 { return None; }
    if line == 1 { return Some(0); }
    text.match_indices('\n').nth(line-2).map(|(i,_)| i+1)
}
pub(crate) fn editor_line_count(text: &str) -> usize { text.bytes().filter(|&b| b == b'\n').count()+1 }
pub(crate) fn page_line(text: &str, head: usize) -> usize {
    text[..head].bytes().filter(|&b| b == b'\n').count()+1
}
pub(crate) fn cursor_line(text: &str, selection: Selection) -> String {
    let at = selection.head;
    let start = start_of(text, at);
    let end = end_of(text, at).max(at);
    format!("{}│{}", &text[start..at], &text[at..end])
}


#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub(crate) struct ReplacementReview {
    pub search: u64,
    pub selected: usize,
    pub current: Option<(usize,usize)>, // replacements, resulting bytes
    pub all: Option<(usize,usize)>,
}
#[derive(Default)]
pub(crate) struct Input {
    pub mode: InputMode,
    pub draft: String,
    pub generation:u64,
    pub replacement:Option<ReplacementReview>,
}
impl Input {
    fn invalidate(&mut self) {
        self.generation=self.generation.saturating_add(1);
        self.replacement=None;
    }
    pub fn reset(&mut self) { self.invalidate(); self.mode = InputMode::Edit; self.draft.clear(); }
    pub fn open(&mut self, mode: InputMode) { self.invalidate(); self.mode = mode; self.draft.clear(); }
    pub fn backspace(&mut self) {
        if !self.draft.is_empty(){
            let at=crate::unicode::previous(&self.draft,self.draft.len());
            self.draft.truncate(at);self.invalidate();
        }
    }
    pub fn review(&mut self,review:ReplacementReview)->Result<(),EditError>{
        if self.mode!=InputMode::Replace || self.generation>=u64::MAX-1{return Err(EditError::Stale);}
        self.invalidate();self.replacement=Some(review);Ok(())
    }
    /// Bounded query selection replacement; text changes invalidate review.
    pub(crate) fn replace_range(&mut self, range:Range<usize>, value:&str)->Result<bool,EditError>{
        if self.mode==InputMode::Edit||value.chars().any(char::is_control)
            ||(self.mode==InputMode::Line&&!value.bytes().all(|b|b.is_ascii_digit())){
            return Err(EditError::InvalidQuery);
        }
        let current=self.draft.get(range.clone()).ok_or(EditError::InvalidRange)?;
        let max=if self.mode==InputMode::Line{10}else{MAX_QUERY_BYTES};
        let retained=self.draft.len()-current.len();
        if value.len()>max.saturating_sub(retained){return Err(EditError::Limit);}
        if current==value{return Ok(false);}
        if self.generation==u64::MAX{return Err(EditError::Limit);}
        self.invalidate();self.draft.replace_range(range,value);Ok(true)
    }
    pub fn insert(&mut self, value: &str) -> Result<(), EditError> {
        if self.mode == InputMode::Edit || value.chars().any(char::is_control)
            || (self.mode == InputMode::Line && !value.bytes().all(|b| b.is_ascii_digit())) {
            return Err(EditError::InvalidQuery);
        }
        let max = if self.mode == InputMode::Line { 10 } else { MAX_QUERY_BYTES };
        if value.len() > max - self.draft.len() { return Err(EditError::Limit); }
        if !value.is_empty(){self.invalidate();self.draft.push_str(value);}
        Ok(())
    }
}
/// Keep leading whitespace and the current line ending when inserting a line.
pub(crate) fn newline_indent(text: &str, at: usize) -> String {
    let start = start_of(text, at);
    let prefix: String = text[start..at].chars().take_while(|c| matches!(c, ' ' | '\t')).collect();
    let ending = if text[at..].find('\n').is_some_and(|i| i > 0 && text.as_bytes()[at+i-1] == b'\r')
        || (text[at..].find('\n').is_none() && text.contains("\r\n")) { "\r\n" } else { "\n" };
    format!("{ending}{prefix}")
}

/// A single contiguous replacement for the selected physical lines. A range
/// ending exactly at the next line start excludes that line.
pub(crate) fn indent_change(text: &str, selection: Selection, outdent: bool) -> (Range<usize>, String, Selection) {
    let r = selection.range();
    let start = start_of(text, r.start);
    let last = if !r.is_empty() && r.end == start_of(text, r.end) { r.end-1 } else { r.end };
    let end = text[last..].find('\n').map_or(text.len(), |i| last+i+1);
    let mut replacement = String::new();
    let mut edits = Vec::new();
    let mut offset = start;
    let original = &text[start..end];
    for line in original.split_inclusive('\n').chain(original.is_empty().then_some("")) {
        let removed = if outdent { if line.starts_with('\t') { 1 } else { line.bytes().take(4).take_while(|&b| b == b' ').count() } } else { 0 };
        let added = if outdent { 0 } else { 4 };
        if added != 0 { replacement.push_str("    "); }
        replacement.push_str(&line[removed..]);
        edits.push((offset, removed, added));
        offset += line.len();
    }
    let remap = |pos: usize| {
        let mut mapped = pos as isize;
        for &(at, removed, added) in &edits {
            if pos < at { break; }
            mapped += added as isize - removed.min(pos-at) as isize;
        }
        mapped.max(0) as usize
    };
    (start..end, replacement, Selection { anchor: remap(selection.anchor), head: remap(selection.head) })
}

pub(crate) fn history_command(key: Key<'_>) -> Option<EditCommand> {
    match key { Key::Undo => Some(EditCommand::Undo), Key::Redo => Some(EditCommand::Redo), _ => None }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unicode_crlf_motion_and_deletion() {
        let t = "aé\r\n日";
        let s = Selection::collapsed(3);
        assert_eq!(s.moved(t, Motion::Right, false).head, 5);
        assert_eq!(s.deletion(t, true), 1..3);
        assert_eq!(s.deletion(t, false), 3..5);
        assert_eq!(Selection::collapsed(5).moved(t, Motion::Left, false).head, 3);
    }
    #[test]
    fn grapheme_navigation_and_deletion_keep_combined_emoji_intact() {
        let text = "e\u{301}👩‍💻🇪🇸";
        let a = Selection::collapsed(0).moved(text, Motion::Right, false);
        assert_eq!(a.head, 3);
        let b = a.moved(text, Motion::Right, false);
        assert_eq!(&text[a.head..b.head], "👩‍💻");
        assert_eq!(&text[b.deletion(text, true)], "👩‍💻");
        assert_eq!(&text[Selection::collapsed(1).deletion(text, false)], "e\u{301}");
        assert_eq!(b.moved(text, Motion::Right, false).head, text.len());
    }
    #[test]
    fn reversed_selection_and_collapse() {
        let s = Selection::collapsed(4).moved("abcd", Motion::Left, true);
        assert_eq!(s.range(), 3..4);
        assert_eq!(s.moved("abcd", Motion::Right, false), Selection::collapsed(4));
        assert_eq!(s.moved("abcd", Motion::Left, false), Selection::collapsed(3));
    }
    #[test]
    fn vertical_navigation_and_trailing_line() {
        let t = "abc\né\n";
        let s = Selection::collapsed(2).moved(t, Motion::Down, false);
        assert_eq!(s.head, 6);
        assert_eq!(s.moved(t, Motion::Down, false).head, 7);
        assert_eq!(page_line(t, 7), 3);
        assert_eq!(cursor_line(t, Selection::collapsed(7)), "│");
        assert_eq!(line_start(t, 2), Some(4));
    }
    #[test]
    fn keymap_keeps_tab_and_unknown_modifiers_unhandled() {
        assert_eq!(keyboard("tab", Some("\t"), false, false, false), None);
        assert_eq!(keyboard("f", Some("f"), false, true, false), Some(Key::Find));
        assert_eq!(keyboard("z", None, true, true, false), Some(Key::Redo));
        assert_eq!(keyboard("x", Some("x"), false, false, true), None);
        assert_eq!(keyboard("é", Some("é"), false, false, false), Some(Key::Insert("é")));
    }
    #[test]
    fn newline_indentation_preserves_whitespace_and_crlf() {
        assert_eq!(newline_indent("  foo\r\nbar", 5), "\r\n  ");
        assert_eq!(newline_indent("\tfoo", 4), "\n\t");
        assert_eq!(newline_indent("  foo", 1), "\n ");
    }
    #[test]
    fn indent_and_outdent_multiline_selection_are_atomic_ranges() {
        let text = "a\n  b\nc";
        let s = Selection { anchor: 0, head: 6 };
        let (r, changed, selected) = indent_change(text, s, false);
        assert_eq!(r, 0..6);
        assert_eq!(changed, "    a\n      b\n");
        assert_eq!(selected.head, 14);
        let (r, changed, _) = indent_change("    a\n\tb\nc", Selection { anchor: 0, head: 9 }, true);
        assert_eq!(r, 0..9);
        assert_eq!(changed, "a\nb\n");
    }
    #[test]
    fn word_movement_and_deletion_use_unicode_and_atomic_crlf() {
        let text = "é_名  +\r\nnext";
        let start = Selection::collapsed(0);
        let plus = start.moved(text, Motion::WordRight, false);
        assert_eq!(plus.head, 8);
        let next = plus.moved(text, Motion::WordRight, false);
        assert_eq!(&text[next.head..], "next");
        assert_eq!(next.moved(text, Motion::WordLeft, false), plus);
        assert_eq!(&text[next.word_deletion(text, true)], "+\r\n");
        assert_eq!(&text[start.word_deletion(text, false)], "é_名  ");
    }
    #[test]
    fn preferred_column_survives_short_lines_and_shift_selection() {
        let text = "abcdef\nx\n123456";
        let mut column = None;
        let s = vertical_move(Selection::collapsed(5), text, Motion::Down, false, &mut column);
        assert_eq!(s.head, 8);
        let t = vertical_move(s, text, Motion::Down, true, &mut column);
        assert_eq!(t, Selection { anchor: 8, head: 14 });
        assert_eq!(column, Some(5));
    }
    #[test]
    fn page_navigation_clamps_at_document_edges() {
        let text = "abc\n".repeat(205);
        let s = Selection::collapsed(2);
        let t = s.moved(&text, Motion::PageDown, true);
        assert_eq!(t, Selection { anchor: 2, head: 402 });
        assert_eq!(t.moved(&text, Motion::PageUp, false), s);
        assert_eq!(s.moved(&text, Motion::PageUp, false), s);
        assert_eq!(Selection::collapsed(818).moved(&text, Motion::PageDown, false).head, text.len());
    }
    #[test]
    fn extended_keymap_preserves_modifiers_and_unknown_keys() {
        assert_eq!(keyboard("left", None, true, true, false), Some(Key::Move(Motion::WordLeft, true)));
        assert_eq!(keyboard("backspace", None, false, true, false), Some(Key::DeleteWordBackward));
        assert_eq!(keyboard("delete", None, false, true, false), Some(Key::DeleteWordForward));
        assert_eq!(keyboard("pagedown", None, true, false, false), Some(Key::Move(Motion::PageDown, true)));
        assert_eq!(keyboard("pageup", None, false, false, true), None);
    }
    #[test]
    fn bounded_drafts_are_validated_without_mutation() {
        let mut d = Input::default();
        d.open(InputMode::Line);
        assert!(d.insert("abc").is_err());
        assert_eq!(d.draft, "");
        assert!(d.insert("123").is_ok());
        assert!(d.insert("12345678").is_err());
        assert_eq!(d.draft, "123");
        d.open(InputMode::Find);
        assert!(d.insert(&"a".repeat(MAX_QUERY_BYTES+1)).is_err());
        assert!(d.insert("日本語").is_ok());
        d.reset();
        assert_eq!(d.mode, InputMode::Edit);
        assert!(d.draft.is_empty());
    }
}
