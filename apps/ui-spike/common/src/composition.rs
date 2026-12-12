//! Preedit is transient and never enters history or the fixture buffer.
use crate::{EditError, Selection, SourceToken};
pub const MAX_PREEDIT_BYTES: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Composition {
    pub token: SourceToken,
    pub original: Selection,
    pub text: String,
    pub cursor: Option<(usize, usize)>,
}
impl Composition {
    pub(crate) fn update(&mut self, value: &str, cursor: Option<(usize, usize)>) -> Result<(), EditError> {
        if value.len() > MAX_PREEDIT_BYTES { return Err(EditError::Limit); }
        if value.chars().any(char::is_control) { return Err(EditError::InvalidQuery); }
        if cursor.is_some_and(|(a,b)| a > value.len() || b > value.len()
            || !value.is_char_boundary(a) || !value.is_char_boundary(b)) {
            return Err(EditError::InvalidRange);
        }
        self.text = value.to_owned();
        self.cursor = cursor;
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_preedit_never_replaces_valid_preview() {
        let mut c = Composition { token: SourceToken { tab: 1, revision: 0 },
            original: Selection::default(), text: String::new(), cursor: None };
        assert_eq!(c.update("日本", Some((0,3))), Ok(()));
        assert_eq!(c.update("日", Some((1,3))), Err(EditError::InvalidRange));
        assert_eq!(c.update("\n", None), Err(EditError::InvalidQuery));
        assert_eq!(c.update(&"x".repeat(MAX_PREEDIT_BYTES+1), None), Err(EditError::Limit));
        assert_eq!(c.text, "日本");
        assert_eq!(c.cursor, Some((0,3)));
        assert_eq!(c.update("", None), Ok(()));
        assert!(c.text.is_empty());
    }
}
