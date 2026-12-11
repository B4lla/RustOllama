//! Extended grapheme boundaries for bounded in-memory source buffers.
//! Byte positions remain the source of truth; no normalization is performed.
use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};

pub(crate) fn boundary(text: &str, at: usize) -> bool {
    at <= text.len() && text.is_char_boundary(at) &&
        GraphemeCursor::new(at, text.len(), true).is_boundary(text, 0).unwrap_or(false)
}
pub(crate) fn previous(text: &str, at: usize) -> usize {
    GraphemeCursor::new(at, text.len(), true).prev_boundary(text, 0).ok().flatten().unwrap_or(0)
}
pub(crate) fn next(text: &str, at: usize) -> usize {
    GraphemeCursor::new(at, text.len(), true).next_boundary(text, 0).ok().flatten().unwrap_or(text.len())
}
pub(crate) fn floor(text: &str, at: usize) -> usize {
    if boundary(text, at) { at } else { previous(text, at) }
}
pub(crate) fn ceil(text: &str, at: usize) -> usize {
    if boundary(text, at) { at } else { next(text, at) }
}
pub(crate) fn nearest(text: &str, at: usize) -> usize {
    let a = floor(text, at);
    let b = ceil(text, at);
    if at-a < b-at { a } else { b }
}
pub(crate) fn column(text: &str) -> usize { text.graphemes(true).count() }
pub(crate) fn at_column(text: &str, column: usize) -> usize {
    text.grapheme_indices(true).nth(column).map_or(text.len(), |(i,_)| i)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn extended_clusters_are_atomic_without_normalization() {
        let clusters = ["e\u{301}", "👩‍💻", "🇪🇸", "👍🏽", "\r\n", "क्\u{200d}ष"];
        for cluster in clusters {
            let text = format!("a{cluster}z");
            assert_eq!(next(&text, 1), 1+cluster.len(), "{cluster}");
            assert_eq!(previous(&text, 1+cluster.len()), 1);
            for (at, _) in cluster.char_indices().skip(1) {
                assert!(!boundary(&text, 1+at));
                assert_eq!(floor(&text, 1+at), 1);
                assert_eq!(ceil(&text, 1+at), 1+cluster.len());
            }
        }
    }
    #[test]
    fn grapheme_columns_clamp_and_preserve_original_bytes() {
        let text = "e\u{301}👩‍💻日";
        assert_eq!(column(text), 3);
        assert_eq!(at_column(text, 1), 3);
        assert_eq!(at_column(text, 2), 14);
        assert_eq!(at_column(text, 100), text.len());
    }
}
