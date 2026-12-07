//! Bounded message-level review of the trusted fixture history.
//! Search retains IDs only; the original pages remain the source of truth.
use crate::{chat_index::{ChatIndex, check_cancel}, message_row, ChatRole, Text, Locale, MAX_MATCHES, MAX_QUERY_BYTES, PAGE_SIZE};
use std::{io, sync::atomic::AtomicBool};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ChatScope { #[default] All, User, Assistant }
impl ChatScope {
    pub fn label(self) -> Text {
        match self { Self::All => Text::ChatAll, Self::User => Text::ChatUser, Self::Assistant => Text::ChatAssistant }
    }
    fn accepts(self, role: ChatRole) -> bool {
        matches!((self,role), (Self::All,_) | (Self::User,ChatRole::User) | (Self::Assistant,ChatRole::Assistant))
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ChatToken { pub generation: u64, pub start: usize }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChatCommand {
    Scope(ChatScope), Clear, Step { generation: u64, selected: usize, forward: bool },
}
pub(crate) struct ChatReview {
    pub generation: u64,
    pub selected: usize,
    pub ids: Vec<usize>,
    total: usize,
}
impl ChatReview {
    pub fn scan(index: &ChatIndex, query: &str, scope: ChatScope, generation: u64) -> io::Result<Self> {
        Self::scan_cancel(index, query, scope, generation, None)
    }
    pub fn scan_cancel(index: &ChatIndex, query: &str, scope: ChatScope, generation: u64,
        cancel: Option<&AtomicBool>) -> io::Result<Self> {
        check_cancel(cancel)?;
        if query.len() > MAX_QUERY_BYTES || query.chars().any(char::is_control) ||
            (query.is_empty() && scope == ChatScope::All) {
            return Err(crate::invalid("invalid chat search"));
        }
        let mut result = Self { generation, selected: 0, ids: Vec::new(), total: 0 };
        // At most one page of decoded rows is retained during the scan.
        // The indexed page checks the stamp and cancellation per physical row.
        for start in (0..index.count()).step_by(PAGE_SIZE) {
            let (rows, _) = index.page_for(start, message_row, cancel)?;
            for row in rows {
                check_cancel(cancel)?;
                let message = row.chat.ok_or_else(|| crate::invalid("missing indexed message"))?;
                if scope.accepts(message.role) && message.source.contains(query) {
                    result.total += 1;
                    if result.ids.len() < MAX_MATCHES { result.ids.push(row.index); }
                }
            }
        }
        // Also check the stamp for an empty fixture.
        if index.count() == 0 { let _ = index.page_for(0, message_row, cancel)?; }
        check_cancel(cancel)?;
        Ok(result)
    }
    pub fn current(&self) -> Option<usize> { self.ids.get(self.selected).copied() }
    pub fn step(&mut self, forward: bool) -> Option<usize> {
        let n = self.ids.len();
        if n == 0 { return None; }
        self.selected = if forward { (self.selected + 1) % n } else { (self.selected + n - 1) % n };
        self.current()
    }
    pub fn status(&self, locale: Locale) -> String {
        if self.total == 0 { return locale.text(Text::NoMatches).into(); }
        format!("{}: {} · {}/{}{}", locale.text(Text::ChatMatching), self.total,
            self.selected+1, self.ids.len(),
            if self.total > self.ids.len() { format!(" · {}",locale.text(Text::ChatLimited)) } else { String::new() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    #[test]
    fn matches_message_ids_once_and_filters_roles() -> io::Result<()> {
        let mut file = tempfile::tempfile()?;
        writeln!(file,r#"{{"id":0,"role":"user","text":"á á"}}"#)?;
        writeln!(file,r#"{{"id":1,"role":"assistant","text":"á"}}"#)?;
        writeln!(file,r#"{{"id":2,"role":"user","text":"other"}}"#)?;
        let index = ChatIndex::build(file)?;
        let mut all = ChatReview::scan(&index,"á",ChatScope::All,1)?;
        assert_eq!(all.ids,vec![0,1]);
        assert_eq!(all.step(false),Some(1));
        assert_eq!(all.step(true),Some(0));
        assert_eq!(ChatReview::scan(&index,"á",ChatScope::User,2)?.ids,vec![0]);
        assert_eq!(ChatReview::scan(&index,"",ChatScope::Assistant,3)?.ids,vec![1]);
        assert!(ChatReview::scan(&index,"",ChatScope::All,4).is_err());
        Ok(())
    }
    #[test]
    fn cancelled_scan_never_returns_partial_or_empty_success() -> io::Result<()> {
        let cancelled = AtomicBool::new(true);
        let empty = ChatIndex::build(tempfile::tempfile()?)?;
        assert_eq!(ChatReview::scan_cancel(&empty, "x", ChatScope::All, 1, Some(&cancelled))
            .err().map(|e| e.kind()), Some(io::ErrorKind::Interrupted));
        let mut file = tempfile::tempfile()?;
        writeln!(file,r#"{{"id":0,"role":"user","text":"x"}}"#)?;
        let index = ChatIndex::build(file)?;
        assert_eq!(ChatReview::scan_cancel(&index, "x", ChatScope::All, 2, Some(&cancelled))
            .err().map(|e| e.kind()), Some(io::ErrorKind::Interrupted));
        Ok(())
    }

    #[test]
    fn truncation_is_explicit_and_malformed_offpage_rejects_all() -> io::Result<()> {
        let mut file = tempfile::tempfile()?;
        for i in 0..MAX_MATCHES+1 { writeln!(file,r#"{{"id":{i},"role":"user","text":"yes"}}"#)?; }
        let index = ChatIndex::build(file)?;
        let review = ChatReview::scan(&index,"yes",ChatScope::All,1)?;
        assert_eq!(review.total,MAX_MATCHES+1);
        assert_eq!(review.ids.len(),MAX_MATCHES);
        assert!(review.status(Locale::En).contains(Locale::En.text(Text::ChatLimited)));
        let mut file = tempfile::tempfile()?;
        for i in 0..PAGE_SIZE { writeln!(file,r#"{{"id":{i},"role":"user","text":"yes"}}"#)?; }
        writeln!(file,"bad")?;
        assert!(ChatReview::scan(&ChatIndex::build(file)?,"yes",ChatScope::All,1).is_err());
        Ok(())
    }
}
