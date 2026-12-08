//! Immutable, bounded playback index. Escape sequences never reach clipboard.
use std::{io::{self, Read}, ops::Range, path::Path, sync::atomic::AtomicBool};
use crate::{invalid, regular_file, Row, PAGE_SIZE, MAX_FILE_BYTES, MAX_LINE_BYTES, TERMINAL_LINES,
    terminal::{parse_state, TerminalStyle, TerminalSpan}, chat_index::check_cancel};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TerminalRecording { #[default] Main, Build, Test }
impl TerminalRecording {
    pub(crate) fn filename(self) -> &'static str {
        match self { Self::Main => "terminal.ansi", Self::Build => "terminal-build.ansi", Self::Test => "terminal-test.ansi" }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TerminalToken { pub generation: u64, pub start: usize, pub recording: TerminalRecording }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TerminalCopyToken {
    pub page: TerminalToken,
    pub selection: Option<(usize,usize)>,
    pub selection_revision: Option<u64>,
}

#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum TerminalExportKind{Recording,MatchingLines}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub struct TerminalExportToken{
    pub page:TerminalToken,
    pub kind:TerminalExportKind,
    pub search:Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TerminalCommand {
    First, Last, ClearSelection, ToggleRange, SelectPage, ClearSearch,
    ToggleLineInput, GoToLine { line:usize },
    Step { search: u64, selected: usize, forward: bool },
    Row { index: usize, selected: bool, matched: bool },
}

struct Line { raw: Range<usize>, plain: Range<usize>, initial: TerminalStyle }
pub(crate) struct TerminalIndex { raw: String, plain: String, lines: Vec<Line> }
impl TerminalIndex {
    pub fn load(root: &Path, recording: TerminalRecording, cancel: Option<&AtomicBool>) -> io::Result<Self> {
        check_cancel(cancel)?;
        let mut raw = String::new();
        regular_file(&root.join(recording.filename()), MAX_FILE_BYTES)?.take(MAX_FILE_BYTES+1).read_to_string(&mut raw)?;
        Self::parse(raw,cancel)
    }
    pub fn parse(raw: String, cancel: Option<&AtomicBool>) -> io::Result<Self> {
        if raw.len() as u64 > MAX_FILE_BYTES { return Err(invalid("terminal file budget")); }
        let mut lines = Vec::new();
        let mut plain = String::with_capacity(raw.len());
        let mut state = TerminalStyle::default();
        let mut offset = 0;
        for physical in raw.split_inclusive('\n') {
            check_cancel(cancel)?;
            if lines.len() >= TERMINAL_LINES || physical.len() > MAX_LINE_BYTES { return Err(invalid("terminal row budget")); }
            let body = physical.strip_suffix('\n').unwrap_or(physical);
            let body = if physical.ends_with('\n') { body.strip_suffix('\r').unwrap_or(body) } else { body };
            let initial = state;
            let (spans, next) = parse_state(body,state)?;
            state = next;
            let begin = plain.len();
            for span in spans { plain.push_str(&span.text); }
            plain.push_str(&physical[body.len()..]);
            lines.push(Line { raw: offset..offset+body.len(), plain: begin..plain.len(), initial });
            offset += physical.len();
        }
        check_cancel(cancel)?;
        Ok(Self { raw,plain,lines })
    }
    pub fn count(&self) -> usize { self.lines.len() }
    pub fn last_start(&self) -> usize { self.count().saturating_sub(1)/PAGE_SIZE*PAGE_SIZE }
    pub fn plain(&self) -> &str { &self.plain }
    /// Export each matched physical line once, in source order. No ANSI.
    pub fn copy_matching(&self,lines:&[usize])->Option<String>{
        if lines.is_empty()||lines.len()>self.count(){return None;}
        let mut bytes=0usize;
        let mut prev=0;
        for &line in lines{
            if line<=prev{return None;}
            let span=&self.lines.get(line.checked_sub(1)?)?.plain;
            bytes=bytes.checked_add(span.len())?;
            if bytes as u64>MAX_FILE_BYTES{return None;}
            prev=line;
        }
        let mut result=String::with_capacity(bytes);
        for &line in lines{
            result.push_str(self.plain.get(self.lines.get(line-1)?.plain.clone())?);
        }
        Some(result)
    }
    pub fn copy(&self, first: usize, end: usize) -> Option<&str> {
        if first == end && first == 0 && self.lines.is_empty() { return Some(""); }
        if first >= end { return None; }
        let start = self.lines.get(first)?.plain.start;
        let end = self.lines.get(end-1)?.plain.end;
        self.plain.get(start..end)
    }
    pub fn page(&self, start: usize, cancel: Option<&AtomicBool>) -> io::Result<(Vec<Row>,bool)> {
        if (self.count() == 0 && start != 0) || (self.count() != 0 && start >= self.count()) {
            return Err(invalid("terminal page outside snapshot"));
        }
        let end = start.saturating_add(PAGE_SIZE).min(self.count());
        let mut rows = Vec::with_capacity(end-start);
        for (i,line) in self.lines[start..end].iter().enumerate() {
            check_cancel(cancel)?;
            let index = start+i;
            let (mut spans,_) = parse_state(&self.raw[line.raw.clone()],line.initial)?;
            spans.insert(0,TerminalSpan::plain(format!("{:05}  ",index+1)));
            let text = spans.iter().map(|s| s.text.as_str()).collect::<String>();
            rows.push(Row { index,text,action:None,diff:None,diff_pair:None,terminal:Some(spans),chat:None,code:None,fold_action:None });
        }
        Ok((rows,end < self.count()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TerminalColor;
    #[test]
    fn state_survives_direct_page_jump_and_plain_copy_preserves_endings() -> io::Result<()> {
        let raw = format!("\x1b[1;32mstart\r\n{}last\x1b[0m", "next\r\n".repeat(99));
        let index = TerminalIndex::parse(raw,None)?;
        assert_eq!(index.count(),101);
        assert_eq!(index.last_start(),100);
        let (rows,more) = index.page(100,None)?;
        assert!(!more);
        assert!(rows[0].terminal.as_ref().is_some_and(|s| s[1].style.bold && s[1].color == TerminalColor::Green));
        assert_eq!(index.copy(99,101),Some("next\r\nlast"));
        assert!(!index.plain().contains('\x1b'));
        Ok(())
    }
    #[test]
    fn invalid_offpage_rows_and_cancellation_reject_entire_snapshot() {
        assert!(TerminalIndex::parse(format!("{}\x1b[2J\n","ok\n".repeat(100)),None).is_err());
        assert!(TerminalIndex::parse("ok\n".into(),Some(&AtomicBool::new(true))).is_err());
        assert!(TerminalIndex::parse("x\n".repeat(TERMINAL_LINES+1),None).is_err());
    }
    #[test]
    fn matching_export_uses_physical_ids_without_duplicates()->io::Result<()>{
        let i=TerminalIndex::parse("\x1b[38:5:10mone needle needle\r\nskip\n\x1b[0mthree needle".into(),None)?;
        assert_eq!(i.copy_matching(&[1,3]).as_deref(),Some("one needle needle\r\nthree needle"));
        for ids in [&[][..],&[0],&[1,1],&[3,1],&[4]]{assert!(i.copy_matching(ids).is_none());}
        Ok(())
    }
    #[test]
    fn empty_rows_and_empty_file_are_distinct_and_bounded() -> io::Result<()> {
        let i = TerminalIndex::parse("\n\r\nx".into(),None)?;
        assert_eq!(i.count(),3);
        assert_eq!(i.copy(0,2),Some("\n\r\n"));
        assert_eq!(i.copy(2,3),Some("x"));
        assert!(i.copy(3,4).is_none());
        let empty = TerminalIndex::parse(String::new(),None)?;
        assert_eq!(empty.page(0,None)?,(Vec::new(),false));
        assert_eq!(empty.copy(0,0),Some(""));
        Ok(())
    }
}
