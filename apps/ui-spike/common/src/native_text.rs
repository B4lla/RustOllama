//! Bounded projection of a memory-only buffer for native UTF-16 text input.
//! Offsets are exact, not Unicode scalar counts or approximate byte positions.
use crate::{Composition, Selection};
use std::ops::Range;

pub fn utf16_to_byte(text: &str, units: usize) -> Option<usize> {
    let mut count = 0usize;
    for (offset, ch) in text.char_indices() {
        if count == units { return Some(offset); }
        count += ch.len_utf16();
        if count > units { return None; } // half of a surrogate pair
    }
    (count == units).then_some(text.len())
}
pub fn byte_to_utf16(text: &str, byte: usize) -> Option<usize> {
    Some(text.get(..byte)?.encode_utf16().count())
}
pub fn byte_range(text: &str, units: Range<usize>) -> Option<Range<usize>> {
    if units.start > units.end { return None; }
    Some(utf16_to_byte(text, units.start)?..utf16_to_byte(text, units.end)?)
}
pub fn utf16_range(text: &str, bytes: Range<usize>) -> Option<Range<usize>> {
    if bytes.start > bytes.end { return None; }
    Some(byte_to_utf16(text, bytes.start)?..byte_to_utf16(text, bytes.end)?)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeText {
    pub text: String,
    pub selected: Range<usize>,
    pub reversed: bool,
    pub marked: Option<Range<usize>>,
}
impl NativeText {
    /// A marked span exists only in this projection until commit.
    pub(crate) fn new(text: &str, selection: Selection, composition: Option<&Composition>) -> Option<Self> {
        if !selection.valid(text) { return None; }
        let range = selection.range();
        let Some(c) = composition else {
            return Some(Self { text: text.to_owned(), selected: utf16_range(text, range)?,
                reversed: selection.head < selection.anchor, marked: None });
        };
        if c.original != selection { return None; }
        let start = range.start;
        let mut projected = text.to_owned();
        projected.replace_range(range, &c.text);
        let end = start.checked_add(c.text.len())?;
        let (a,b) = c.cursor.unwrap_or((c.text.len(), c.text.len()));
        let selected = utf16_range(&projected, start.checked_add(a.min(b))?..start.checked_add(a.max(b))?)?;
        let marked = utf16_range(&projected, start..end)?;
        Some(Self { text: projected, selected, reversed: b < a, marked: Some(marked) })
    }
    pub fn text_for_range(&self, range: Range<usize>) -> Option<&str> {
        self.text.get(byte_range(&self.text, range)?)
    }
    /// This prototype supports whole-mark updates only, not a platform
    /// request to replace an arbitrary subrange of an active composition.
    pub fn accepts_mark(&self, range: Option<&Range<usize>>) -> bool {
        range.is_none_or(|r| r == self.marked.as_ref().unwrap_or(&self.selected))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SourceToken;
    #[test]
    fn exact_conversion_rejects_half_surrogate_and_invalid_utf8_byte() {
        let s = "a😀é\r\n";
        assert_eq!(utf16_to_byte(s, 1), Some(1));
        assert_eq!(utf16_to_byte(s, 2), None);
        assert_eq!(utf16_to_byte(s, 3), Some(5));
        assert_eq!(byte_to_utf16(s, 2), None);
        assert_eq!(byte_to_utf16(s, 7), Some(4));
        assert_eq!(byte_range(s, 1..3), Some(1..5));
        assert_eq!(utf16_range(s, 1..5), Some(1..3));
        assert_eq!(byte_range(s, 3..1), None);
        assert_eq!(utf16_to_byte(s, 99), None);
    }
    #[test]
    fn projected_marked_text_and_reversed_selection_keep_document_unchanged() {
        let base = "a😀bc";
        let selection = Selection { anchor: 5, head: 1 };
        let plain = NativeText::new(base, selection, None);
        assert!(plain.is_some_and(|p| p.selected == (1..3) && p.reversed));
        let c = Composition { token: SourceToken { tab: 1, revision: 0 }, original: selection,
            text: "日本😀".into(), cursor: Some((10,6)) };
        let p = NativeText::new(base, selection, Some(&c));
        assert!(p.is_some_and(|p| p.text == "a日本😀bc" && p.marked == Some(1..5)
            && p.selected == (3..5) && p.reversed
            && p.text_for_range(3..5) == Some("😀")
            && p.text_for_range(3..4).is_none()
            && !p.accepts_mark(Some(&(2..4)))
            && p.accepts_mark(Some(&(1..5)))));
        assert_eq!(base, "a😀bc");
    }
}
