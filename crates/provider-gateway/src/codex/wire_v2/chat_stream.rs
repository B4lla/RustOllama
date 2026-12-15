//! Explicit local assistant-message capture. Stage before protocol
//! correlation, release only the exact accepted evidence after the entire
//! read batch succeeds. Never capture private reasoning, command/file output,
//! plan text or provider identifiers. Text is tentative until final receipt.
use super::{events::Key, Error};
use ai_domain::EvidenceId;
use std::collections::{HashMap, HashSet};

const MAX_MESSAGE_BYTES: usize = 65_536;
const MAX_TURN_BYTES: usize = 4 * 1024 * 1024;
const MAX_EVENTS: usize = 65_536;
const MAX_MESSAGES: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind { Delta, Completed }
/// No Debug/Serialize. Only an authenticated local chat consumer may read.
pub struct Update {
    pub evidence: EvidenceId,
    pub item: Key,
    pub kind: Kind,
    pub text: String,
}
#[derive(Default)]
pub(crate) struct Capture {
    staged: Vec<Update>,
    seen: HashSet<EvidenceId>,
    partial: HashMap<Key, usize>,
    complete: HashSet<Key>,
    messages: Vec<String>,
    bytes: usize,
}
impl Capture {
    pub(crate) fn stage(&mut self, evidence: EvidenceId, item: Key, kind: Kind, text: &str)
        -> Result<(), Error> {
        if text.contains('\0') || text.len() > MAX_MESSAGE_BYTES
            || self.seen.len() + self.staged.len() >= MAX_EVENTS
            || self.seen.contains(&evidence) || self.staged.iter().any(|e| e.evidence == evidence) {
            return Err(Error::Limit);
        }
        self.bytes = self.bytes.checked_add(text.len()).filter(|n| *n <= MAX_TURN_BYTES)
            .ok_or(Error::Limit)?;
        self.staged.push(Update { evidence, item, kind, text: text.to_owned() });
        Ok(())
    }

    /// The successful transport callback is the only commit authority.
    /// No partial batch output on duplicate, missing, or reordered evidence.
    pub(crate) fn commit(&mut self, accepted: &[EvidenceId]) -> Result<Vec<Update>, Error> {
        let mut cursor = 0usize;
        for update in &self.staged {
            let at = accepted[cursor..].iter().position(|id| id == &update.evidence)
                .ok_or(Error::Correlation)?;
            cursor += at + 1;
            if accepted.iter().filter(|id| *id == &update.evidence).count() != 1 {
                return Err(Error::Correlation);
            }
        }
        let updates = std::mem::take(&mut self.staged);
        for update in &updates {
            if !self.seen.insert(update.evidence.clone()) || self.complete.contains(&update.item) {
                return Err(Error::Correlation);
            }
            match update.kind {
                Kind::Delta => {
                    let bytes = self.partial.entry(update.item).or_default();
                    *bytes = bytes.checked_add(update.text.len()).filter(|n| *n <= MAX_MESSAGE_BYTES)
                        .ok_or(Error::Limit)?;
                }
                Kind::Completed => {
                    self.partial.remove(&update.item);
                    self.complete.insert(update.item);
                    // The pinned final item is authoritative. Do not append
                    // its text to earlier streamed deltas a second time.
                    if !update.text.is_empty() {
                        if self.messages.len() >= MAX_MESSAGES { return Err(Error::Limit); }
                        self.messages.push(update.text.clone());
                    }
                }
            }
        }
        Ok(updates)
    }
    pub(crate) fn finish(self) -> Result<Vec<String>, Error> {
        if !self.staged.is_empty() || !self.partial.is_empty() { return Err(Error::Correlation); }
        Ok(self.messages)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    fn e(s: &str) -> EvidenceId { EvidenceId::parse(s).unwrap() }
    #[test]
    fn only_correlated_final_message_is_saved_once() {
        let mut capture = Capture::default();
        let item = Key::new("one").unwrap();
        capture.stage(e("delta"), item, Kind::Delta, "hel").unwrap();
        capture.stage(e("done"), item, Kind::Completed, "hello").unwrap();
        assert_eq!(capture.commit(&[e("delta"), e("other"), e("done")]).unwrap().len(), 2);
        assert_eq!(capture.finish().unwrap(), vec!["hello"]);
    }
    #[test]
    fn missing_or_duplicate_evidence_and_unfinished_text_are_rejected() {
        let mut capture = Capture::default();
        let item = Key::new("one").unwrap();
        capture.stage(e("delta"), item, Kind::Delta, "hi").unwrap();
        assert!(capture.commit(&[e("other")]).is_err());
        assert!(capture.commit(&[e("delta"), e("delta")]).is_err());
        assert!(capture.commit(&[e("delta")]).is_ok());
        assert!(capture.finish().is_err());
    }
}
