//! Bounded literal search over a single buffer revision.
use super::{EditError, Locale, Text};
use std::sync::atomic::AtomicBool;

pub const MAX_QUERY_BYTES: usize = 256;
pub const MAX_MATCHES: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SourceToken { pub tab: u64, pub revision: u64 }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FixtureQuery { Fixture, Comment, Const }
impl FixtureQuery {
    pub const fn text(self) -> &'static str {
        match self { Self::Fixture => "fixture", Self::Comment => "UI spike edit", Self::Const => "const" }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Match {
    pub line: usize, // one-based physical line
    pub start: usize, // UTF-8 bytes relative to line
    pub end: usize,
}

pub(crate) struct Search {
    pub query: String,
    pub generation: u64,
    pub matches: Vec<Match>,
    pub matching_lines: Vec<usize>, // unique physical lines, independent of offset cap
    pub total: usize,
    pub selected: usize,
}

impl Search {
    pub(crate) fn validate_query(query: &str) -> Result<(), EditError> {
        if query.is_empty() || query.len() > MAX_QUERY_BYTES || query.chars().any(char::is_control) {
            return Err(EditError::InvalidQuery);
        }
        Ok(())
    }
    pub fn new(text: &str, query: &str, generation: u64) -> Result<Self, EditError> {
        Self::new_cancel(text, query, generation, None)
    }
    pub fn new_cancel(text: &str, query: &str, generation: u64, cancel: Option<&AtomicBool>) -> Result<Self, EditError> {
        Self::validate_query(query)?;
        let check = || crate::chat_index::check_cancel(cancel).map_err(|_| EditError::Stale);
        check()?;
        let mut matches = Vec::new();
        let mut matching_lines=Vec::new();
        let mut total = 0;
        for (index, line) in text.split_terminator('\n').enumerate() {
            check()?;
            let line = line.strip_suffix('\r').unwrap_or(line);
            for (start, value) in line.match_indices(query) {
                check()?;
                total += 1;
                if matching_lines.last().copied()!=Some(index+1){matching_lines.push(index+1);}
                if matches.len() < MAX_MATCHES {
                    matches.push(Match { line: index + 1, start, end: start + value.len() });
                }
            }
        }
        check()?;
        Ok(Self { query: query.to_owned(), generation, matches, matching_lines, total, selected: 0 })
    }
    pub fn current(&self) -> Option<Match> { self.matches.get(self.selected).copied() }
    pub fn step(&mut self, forward: bool) -> Option<Match> {
        let count = self.matches.len();
        if count <= 1 { return None; }
        self.selected = if forward { (self.selected + 1) % count }
            else { (self.selected + count - 1) % count };
        self.current()
    }
    pub fn contains_line(&self, line: usize) -> bool {
        self.matching_lines.binary_search(&line).is_ok()
    }
    #[cfg(test)]
    pub fn status(&self) -> String { self.status_for(Locale::En) }
    pub fn status_for(&self, locale: Locale) -> String {
        let find = locale.text(Text::Find);
        if self.total == 0 { return format!("{find} {:?}: {}", self.query, locale.text(Text::NoMatches)); }
        let location = self.current().map_or_else(String::new, |m|
            format!(" · {} {}, {} {}–{}", locale.text(Text::Line), m.line, locale.text(Text::Bytes), m.start, m.end));
        let limited = if self.total > self.matches.len() {
            format!(" · {}", locale.text(Text::FirstNavigable).replace("{count}", &self.matches.len().to_string()))
        } else { String::new() };
        format!("{find} {:?}: {} / {}{}{}", self.query, self.selected + 1, self.total, limited, location)
    }
}
pub(crate) fn line_count(text: &str) -> usize { text.split_terminator('\n').count() }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unicode_crlf_and_nonoverlap() -> Result<(), EditError> {
        let s = Search::new("é日本 é\r\néé\nx", "é", 1)?;
        assert_eq!(s.total, 4);
        assert_eq!(s.matches[0], Match { line: 1, start: 0, end: 2 });
        assert_eq!(s.matches[1], Match { line: 1, start: 9, end: 11 });
        assert_eq!(s.matches[3], Match { line: 2, start: 2, end: 4 });
        assert_eq!(Search::new("aaaa", "aa", 1)?.total, 2);
        assert!(!s.contains_line(3));
        assert_eq!(line_count("a\n\n"), 2);
        assert_eq!(line_count(""), 0);
        Ok(())
    }
    #[test]
    fn cancelled_search_returns_no_result_even_for_empty_text() {
        let flag = AtomicBool::new(true);
        assert!(matches!(Search::new_cancel("", "x", 1, Some(&flag)), Err(EditError::Stale)));
        assert!(matches!(Search::new_cancel("x\nx", "x", 1, Some(&flag)), Err(EditError::Stale)));
    }
    #[test]
    fn reject_invalid_queries() {
        for query in ["", "a\nb", "\0"] {
            assert!(matches!(Search::new("a", query, 1), Err(EditError::InvalidQuery)));
        }
        assert!(matches!(Search::new("a", &"x".repeat(MAX_QUERY_BYTES+1), 1), Err(EditError::InvalidQuery)));
    }
    #[test]
    fn bounded_navigation_and_wrap() -> Result<(), EditError> {
        let mut s = Search::new(&"a".repeat(MAX_MATCHES+3), "a", 9)?;
        assert_eq!(s.total, MAX_MATCHES+3);
        assert_eq!(s.matches.len(), MAX_MATCHES);
        assert!(s.status().contains("first 1024 navigable"));
        assert_eq!(s.step(false).map(|m| m.start), Some(MAX_MATCHES-1));
        assert_eq!(s.step(true).map(|m| m.start), Some(0));
        Ok(())
    }
    #[test]
    fn line_index_is_complete_beyond_offset_cap()->Result<(),EditError>{
        let input=format!("{}skip\nneedle","needle needle\r\n".repeat(MAX_MATCHES));
        let s=Search::new(&input,"needle",3)?;
        assert_eq!(s.total,2*MAX_MATCHES+1);
        assert_eq!(s.matches.len(),MAX_MATCHES);
        assert_eq!(s.matching_lines.len(),MAX_MATCHES+1);
        assert!(s.contains_line(MAX_MATCHES+2));
        assert!(!s.contains_line(MAX_MATCHES+1));
        Ok(())
    }
    #[test]
    fn zero_or_single_match_is_not_a_step() -> Result<(), EditError> {
        let mut empty = Search::new("x", "z", 1)?;
        assert!(empty.current().is_none() && empty.step(true).is_none());
        let mut single = Search::new("x", "x", 2)?;
        assert!(single.current().is_some() && single.step(false).is_none());
        Ok(())
    }
}
