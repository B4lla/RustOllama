//! Bounded multi-file unified diff snapshot for the synthetic UI lab; never applies patches.
use super::{invalid, MAX_FILE_BYTES, MAX_LINE_BYTES, PAGE_SIZE, DIFF_LINES};
use std::{io, ops::Range, sync::atomic::AtomicBool};
use crate::chat_index::check_cancel;

pub const MAX_DIFF_FILES: usize = 64;
const MAX_ROWS: usize = DIFF_LINES + MAX_DIFF_FILES * 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiffKind { Header, Hunk, Context, Added, Removed, Marker }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DiffLine {
    pub kind: DiffKind,
    pub old: Option<usize>,
    pub new: Option<usize>,
}
impl DiffLine {
    pub fn body(self, formatted: &str) -> Option<&str> {
        let prefix = self.format("");
        formatted.strip_prefix(&prefix)
    }
    pub fn format(self, text: &str) -> String {
        let old = self.old.map_or_else(String::new, |n| n.to_string());
        let new = self.new.map_or_else(String::new, |n| n.to_string());
        format!("{old:>6} {new:>6}  {text}")
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DiffSummary {
    pub added: usize,
    pub removed: usize,
    pub hunks: usize,
    pub blocks: usize,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiffJump { PreviousBlock, NextBlock, PreviousHunk, NextHunk }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DiffMode { #[default] Unified, SideBySide }
/// Classification of the supported review syntax, not a verified Git object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiffFileKind { Text, ModeOnly, RenameOnly, CopyOnly, RenameText, CopyText, EmptyAdded, EmptyDeleted, Binary, BinaryPatch }

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffFile {
    pub kind: DiffFileKind,
    pub old: String,
    pub new: String,
    pub start: usize,
    pub end: usize,
    pub summary: DiffSummary,
}
impl DiffFileKind {
    fn has_text(self) -> bool { matches!(self, Self::Text | Self::RenameText | Self::CopyText) }
}
impl DiffFile {
    pub fn name(&self) -> &str { if self.new == "/dev/null" { &self.old } else { &self.new } }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DiffCopyToken { pub generation: u64, pub start: usize }
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum DiffCopyScope { File(usize), Hunk(usize) }
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub struct DiffSectionToken { pub page:DiffCopyToken,pub scope:DiffCopyScope }

struct IndexedLine { bytes: Range<usize>, line: DiffLine }

pub(crate) struct Diff {
    text: String,
    rows: Vec<IndexedLine>,
    blocks: Vec<usize>,
    hunks: Vec<usize>,
    review: ReviewIndex,
    pub files: Vec<DiffFile>,
    pub summary: DiffSummary,
}

// Compact snapshot-wide physical index. No duplicated source strings.
struct ReviewIndex {
    partner: Vec<Option<usize>>,
    hidden: Vec<bool>,
}
impl ReviewIndex {
    fn build(rows: &[IndexedLine], cancel: Option<&AtomicBool>) -> io::Result<Self> {
        let mut index = Self { partner: vec![None;rows.len()], hidden: vec![false;rows.len()] };
        let mut i=0;
        while i<rows.len() {
            check_cancel(cancel)?;
            let start=i;
            match rows[i].line.kind {
                DiffKind::Context => {
                    while i<rows.len() && rows[i].line.kind==DiffKind::Context { i+=1; }
                    if i-start>7 { index.hidden[start+3..i-3].fill(true); }
                }
                DiffKind::Added | DiffKind::Removed => {
                    let mut old=Vec::new(); let mut new=Vec::new();
                    while i<rows.len() {
                        match rows[i].line.kind {
                            DiffKind::Added=>new.push(i),
                            DiffKind::Removed=>old.push(i),
                            _=>break,
                        }
                        i+=1;
                    }
                    for (a,b) in old.into_iter().zip(new) {
                        check_cancel(cancel)?;
                        index.partner[a]=Some(b); index.partner[b]=Some(a);
                    }
                }
                _=>i+=1,
            }
        }
        check_cancel(cancel)?;
        Ok(index)
    }
}

struct Hunk { old: usize, new: usize, old_left: usize, new_left: usize }
impl Hunk {
    fn done(&self) -> bool { self.old_left == 0 && self.new_left == 0 }
    fn take(&mut self, kind: DiffKind) -> io::Result<DiffLine> {
        let old = if matches!(kind, DiffKind::Removed | DiffKind::Context) {
            self.old_left = self.old_left.checked_sub(1).ok_or_else(|| invalid("old hunk count exceeded"))?;
            let n = self.old;
            self.old = n.checked_add(1).ok_or_else(|| invalid("line overflow"))?;
            Some(n)
        } else { None };
        let new = if matches!(kind, DiffKind::Added | DiffKind::Context) {
            self.new_left = self.new_left.checked_sub(1).ok_or_else(|| invalid("new hunk count exceeded"))?;
            let n = self.new;
            self.new = n.checked_add(1).ok_or_else(|| invalid("line overflow"))?;
            Some(n)
        } else { None };
        Ok(DiffLine { kind, old, new })
    }
}

fn number(s: &str) -> io::Result<usize> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) { return Err(invalid("invalid hunk number")); }
    s.parse().map_err(|_| invalid("hunk number overflow"))
}
fn range(s: &str, sign: char) -> io::Result<(usize, usize)> {
    let s = s.strip_prefix(sign).ok_or_else(|| invalid("invalid hunk sign"))?;
    let (start, count) = match s.split_once(',') {
        Some((a,b)) => (number(a)?, number(b)?),
        None => (number(s)?, 1),
    };
    if (start == 0 && count != 0) || start.checked_add(count).is_none() {
        return Err(invalid("invalid hunk range"));
    }
    Ok((start, count))
}
fn hunk_header(s: &str) -> io::Result<Hunk> {
    let s = s.strip_prefix("@@ ").ok_or_else(|| invalid("missing hunk header"))?;
    let (ranges, suffix) = s.split_once(" @@").ok_or_else(|| invalid("missing closing hunk marker"))?;
    if !suffix.is_empty() && !suffix.starts_with(' ') { return Err(invalid("invalid hunk suffix")); }
    let (old, new) = ranges.split_once(' ').ok_or_else(|| invalid("missing hunk range"))?;
    let (old, old_left) = range(old, '-')?;
    let (new, new_left) = range(new, '+')?;
    if old_left == 0 && new_left == 0 { return Err(invalid("empty hunk")); }
    Ok(Hunk { old, new, old_left, new_left })
}

// Paths are inert UTF-8 labels, never filesystem paths. Git C-quoted
// labels are decoded for display/comparison; clipboard remains raw.
fn label(raw: &str) -> io::Result<String> {
    let value = if raw.starts_with('"') {
        let body = raw.strip_prefix('"').and_then(|s| s.strip_suffix('"'))
            .ok_or_else(|| invalid("unclosed quoted git path"))?;
        let mut bytes = Vec::with_capacity(body.len());
        let mut iter = body.bytes();
        while let Some(b) = iter.next() {
            match b {
                b'"' => return Err(invalid("unexpected quote in git path")),
                b'\\' => match iter.next() {
                    Some(b'\\') => bytes.push(b'\\'),
                    Some(b'"') => bytes.push(b'"'),
                    Some(a @ b'0'..=b'3') => {
                        let b = iter.next().filter(|&b| matches!(b, b'0'..=b'7')).ok_or_else(|| invalid("invalid octal path escape"))?;
                        let c = iter.next().filter(|&b| matches!(b, b'0'..=b'7')).ok_or_else(|| invalid("invalid octal path escape"))?;
                        bytes.push((a-b'0')*64+(b-b'0')*8+(c-b'0'));
                    }
                    _ => return Err(invalid("unsupported git path escape")),
                },
                _ => bytes.push(b),
            }
        }
        String::from_utf8(bytes).map_err(|_| invalid("non UTF-8 git path"))?
    } else {
        if raw.contains('"') || raw.contains('\\') { return Err(invalid("unquoted git path escape")); }
        raw.to_owned()
    };
    if value.is_empty() || value.chars().any(|c| c.is_control())
        || value.contains('\\') || value.split('/').any(|p| matches!(p, "." | "..")) {
        return Err(invalid("unsafe or empty display label"));
    }
    Ok(value)
}
fn relative(label: &str, prefix: &str) -> bool {
    label.strip_prefix(prefix).is_some_and(|s| !s.is_empty() && s.split('/').all(|part| !part.is_empty()))
}
fn git_labels(header: &str, expected: Option<(&str, &str)>) -> io::Result<(String,String)> {
    let body = header.strip_prefix("diff --git ").ok_or_else(|| invalid("missing git header"))?;
    let mut result = None;
    // Unquoted Git paths can contain spaces. Only candidates whose second
    // path begins with b/ (or its quoted form) are considered. Independent
    // headers or metadata disambiguate; never choose an arbitrary split.
    for (i, _) in body.match_indices(' ') {
        let (left, right) = (&body[..i], &body[i+1..]);
        if !right.starts_with("b/") && !right.starts_with('"') { continue; }
        let (Ok(old), Ok(new)) = (label(left), label(right)) else { continue; };
        if !relative(&old, "a/") || !relative(&new, "b/") { continue; }
        if let Some((a,b)) = expected {
            if old != a || new != b { continue; }
        }
        if result.is_some() { return Err(invalid("ambiguous git path pair")); }
        result = Some((old,new));
    }
    result.ok_or_else(|| invalid("missing or inconsistent git path pair"))
}
fn git_mode(line: &str, prefix: &str) -> io::Result<u32> {
    let mode = line.strip_prefix(prefix).ok_or_else(|| invalid("missing git mode"))?;
    if !matches!(mode, "100644" | "100755" | "120000" | "160000") {
        return Err(invalid("unsupported git mode"));
    }
    u32::from_str_radix(mode, 8).map_err(|_| invalid("invalid git mode"))
}
fn git_index(line: &str) -> io::Result<(&str,&str)> {
    let value = line.strip_prefix("index ").ok_or_else(|| invalid("missing git index"))?;
    let (hashes, mode) = value.split_once(' ').map_or((value,None), |(h,m)| (h,Some(m)));
    if let Some(mode) = mode {
        if !matches!(mode, "100644" | "100755" | "120000" | "160000") { return Err(invalid("invalid index mode")); }
    }
    let (a,b) = hashes.split_once("..").ok_or_else(|| invalid("missing index pair"))?;
    if a.len() != b.len() || !(2..=64).contains(&a.len()) || !a.bytes().chain(b.bytes()).all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid("invalid git index pair"));
    }
    Ok((a,b))
}
fn move_metadata(lines: &[&str]) -> io::Result<(bool,usize,String,String)> {
    let [similarity, from, to] = lines else { return Err(invalid("incomplete move metadata")); };
    let percent = similarity.strip_prefix("similarity index ").and_then(|s|s.strip_suffix('%'))
        .ok_or_else(||invalid("missing similarity"))?;
    let percent = number(percent)?;
    if percent > 100 { return Err(invalid("similarity outside range")); }
    let (copy, old, new) = if let (Some(a),Some(b)) = (from.strip_prefix("rename from "),to.strip_prefix("rename to ")) {
        (false,label(a)?,label(b)?)
    } else if let (Some(a),Some(b)) = (from.strip_prefix("copy from "),to.strip_prefix("copy to ")) {
        (true,label(a)?,label(b)?)
    } else { return Err(invalid("inconsistent move metadata")); };
    if old == new || old.starts_with('/') || new.starts_with('/') || old.split('/').chain(new.split('/')).any(str::is_empty) {
        return Err(invalid("invalid move labels"));
    }
    Ok((copy,percent,format!("a/{old}"),format!("b/{new}")))
}
fn text_label(raw: &str) -> io::Result<String> {
    // Git uses a trailing tab on some space-containing patch headers.
    label(raw.strip_suffix('\t').unwrap_or(raw))
}
fn optional_mode_pair<'a,'b>(lines: &'a [&'b str]) -> io::Result<&'a [&'b str]> {
    if lines.first().is_some_and(|s|s.starts_with("old mode ")) {
        let a=git_mode(lines[0],"old mode ")?;
        let b=git_mode(lines.get(1).ok_or_else(||invalid("missing new mode"))?,"new mode ")?;
        if a==b {return Err(invalid("unchanged mode pair"));}
        Ok(&lines[2..])
    } else {Ok(lines)}
}
fn ordinary_metadata(lines: &[&str], old: &str, new: &str) -> io::Result<()> {
    let tail=optional_mode_pair(lines)?;
    let mode=tail.first().copied().filter(|s|s.starts_with("new file mode ")||s.starts_with("deleted file mode "));
    let rest=if let Some(mode)=mode {
        if tail.len()==lines.len() {
            let added=mode.starts_with("new file mode ");
            if (added && old!="/dev/null") || (!added && new!="/dev/null") {return Err(invalid("file mode contradicts labels"));}
            git_mode(mode,if added {"new file mode "}else{"deleted file mode "})?;
            &tail[1..]
        }else{return Err(invalid("conflicting mode metadata"));}
    }else{tail};
    match rest {
        []=>Ok(()),
        [index]=>{git_index(index)?;Ok(())},
        _=>Err(invalid("unsupported textual metadata combination")),
    }
}
fn textual_file(lines: &[&str], old: String, new: String, start: usize) -> io::Result<DiffFile> {
    let mut kind = DiffFileKind::Text;
    let (old,new) = if let Some((header,metadata)) = lines.split_first() {
        let old = text_label(&old)?;
        let new = text_label(&new)?;
        if metadata.iter().any(|line| standalone_marker(line)) {
            let (move_lines,index) = metadata.split_last().ok_or_else(||invalid("missing move index"))?;
            git_index(move_lines)?;
            let (copy,percent,a,b) = move_metadata(optional_mode_pair(index)?)?;
            if percent == 100 || old != a || new != b { return Err(invalid("inconsistent textual move")); }
            git_labels(header,Some((&a,&b)))?;
            kind = if copy { DiffFileKind::CopyText } else { DiffFileKind::RenameText };
        } else {
            // Preserve ordinary textual metadata compatibility; validate the
            // independently supplied path labels against the Git header.
            let a = if old == "/dev/null" { format!("a/{}",new.strip_prefix("b/").ok_or_else(||invalid("new path prefix"))?) } else { old.clone() };
            let b = if new == "/dev/null" { format!("b/{}",old.strip_prefix("a/").ok_or_else(||invalid("old path prefix"))?) } else { new.clone() };
            git_labels(header,Some((&a,&b)))?;
            ordinary_metadata(metadata,&old,&new)?;
        }
        (old,new)
    } else { (old,new) };
    Ok(DiffFile { kind, old, new, start, end: 0, summary: DiffSummary::default() })
}
fn binary_labels(header: &str, metadata: &[&str]) -> io::Result<(String,String)> {
    let (old,new)=git_labels(header,None)?;
    let tail=optional_mode_pair(metadata)?;
    if old.strip_prefix("a/")!=new.strip_prefix("b/") {return Err(invalid("unsupported binary move"));}
    match tail {
        [index]=>{git_index(index)?;Ok((old,new))},
        [mode,index] if tail.len()==metadata.len() && mode.starts_with("new file mode ")=>{
            git_mode(mode,"new file mode ")?;
            let (a,b)=git_index(index)?;
            if !a.bytes().all(|c|c==b'0') || b.bytes().all(|c|c==b'0') {return Err(invalid("invalid binary creation index"));}
            Ok(("/dev/null".into(),new))
        }
        [mode,index] if tail.len()==metadata.len() && mode.starts_with("deleted file mode ")=>{
            git_mode(mode,"deleted file mode ")?;
            let (a,b)=git_index(index)?;
            if !b.bytes().all(|c|c==b'0') || a.bytes().all(|c|c==b'0') {return Err(invalid("invalid binary deletion index"));}
            Ok((old,"/dev/null".into()))
        }
        _=>Err(invalid("unsupported binary metadata")),
    }
}
// Validate only the bounded Git binary patch *framing*, never decode,
// decompress, apply, or claim to verify the represented object.
fn binary_framing(lines: &[&str]) -> io::Result<()> {
    const ALPHABET:&[u8]=b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz!#$%&()*+-;<=>?@^_\x60{|}~";
    let mut i=0;
    let mut sections=0;
    while i<lines.len() {
        let size=lines[i].strip_prefix("literal ").or_else(||lines[i].strip_prefix("delta "))
            .ok_or_else(||invalid("missing binary section header"))?;
        let _declared=number(size)?;
        sections+=1;
        if sections>2 {return Err(invalid("binary section limit"));}
        i+=1;
        let start=i;
        while i<lines.len() && !lines[i].is_empty() {
            let bytes=lines[i].as_bytes();
            let n=match bytes.first().copied(){
                Some(c @ b'A'..=b'Z')=>usize::from(c-b'A'+1),
                Some(c @ b'a'..=b'z')=>usize::from(c-b'a'+27),
                _=>return Err(invalid("invalid binary line length prefix")),
            };
            if bytes.len()!=1+5*((n+3)/4) || !bytes[1..].iter().all(|b|ALPHABET.contains(b)) {
                return Err(invalid("invalid binary base85 framing"));
            }
            i+=1;
        }
        if i==start || i==lines.len() {return Err(invalid("unterminated or empty binary section"));}
        i+=1;
    }
    if sections==0 {return Err(invalid("missing binary sections"));}
    Ok(())
}
fn standalone_file(lines: &[&str], start: usize, end: usize) -> io::Result<DiffFile> {
    let (header, metadata) = lines.split_first().ok_or_else(|| invalid("empty git preamble"))?;
    let (kind,old,new) = if let Some(at)=metadata.iter().position(|&s|s=="GIT binary patch") {
        let (old,new)=binary_labels(header,&metadata[..at])?;
        binary_framing(&metadata[at+1..])?;
        (DiffFileKind::BinaryPatch,old,new)
    } else if metadata.first().is_some_and(|s|s.starts_with("old mode ")) && metadata.len()>2
        && metadata.get(2).is_some_and(|s|s.starts_with("similarity index ")) {
        let (copy,percent,old,new)=move_metadata(optional_mode_pair(metadata)?)?;
        if percent!=100 {return Err(invalid("standalone move requires 100% similarity"));}
        git_labels(header,Some((&old,&new)))?;
        (if copy {DiffFileKind::CopyOnly}else{DiffFileKind::RenameOnly},old,new)
    } else {match metadata {
        [a,b] if a.starts_with("old mode ") => {
            let (old,new) = git_labels(header,None)?;
            if old.strip_prefix("a/") != new.strip_prefix("b/") || git_mode(a,"old mode ")? == git_mode(b,"new mode ")? {
                return Err(invalid("inconsistent mode change"));
            }
            (DiffFileKind::ModeOnly,old,new)
        }
        [similarity,_,_] if similarity.starts_with("similarity index ") => {
            let (copy,percent,old,new) = move_metadata(metadata)?;
            if percent != 100 { return Err(invalid("standalone move requires 100% similarity")); }
            git_labels(header,Some((&old,&new)))?;
            (if copy {DiffFileKind::CopyOnly} else {DiffFileKind::RenameOnly},old,new)
        }
        [mode,index] if mode.starts_with("new file mode ") || mode.starts_with("deleted file mode ") => {
            let added = mode.starts_with("new file mode ");
            let mode = git_mode(mode,if added {"new file mode "} else {"deleted file mode "})?;
            if !matches!(mode,0o100644 | 0o100755) { return Err(invalid("unsupported empty file mode")); }
            let (a,b) = git_index(index)?;
            let (zero,empty) = if added {(a,b)} else {(b,a)};
            // Recognize canonical empty blob abbreviations for SHA-1 or
            // SHA-256, never infer emptiness from absence of hunks alone.
            if !zero.bytes().all(|b|b==b'0') || empty.len()<7
                || !["e69de29bb2d1d6434b8b29ae775ad8c2e48c5391",
                    "473a0f4c3be8a93681a267e3b1e9a7dcda1185436fe141f7749120a303721813"]
                    .iter().any(|id| id.starts_with(empty)) {
                return Err(invalid("unrecognized empty blob metadata"));
            }
            let (old,new) = git_labels(header,None)?;
            if old.strip_prefix("a/") != new.strip_prefix("b/") { return Err(invalid("inconsistent empty file paths")); }
            if added {(DiffFileKind::EmptyAdded,"/dev/null".into(),new)}
            else {(DiffFileKind::EmptyDeleted,old,"/dev/null".into())}
        }
        [.., notice] if notice.starts_with("Binary files ") => {
            let prefix = &metadata[..metadata.len()-1];
            let (a,b)=binary_labels(header,prefix)?;
            let body = notice.strip_prefix("Binary files ").and_then(|s|s.strip_suffix(" differ"))
                .ok_or_else(||invalid("invalid binary notice"))?;
            let mut matches = 0;
            for (i,_) in body.match_indices(" and ") {
                if label(&body[..i]).ok().as_deref()==Some(a.as_str())
                    && label(&body[i+5..]).ok().as_deref()==Some(b.as_str()) { matches += 1; }
            }
            if matches != 1 { return Err(invalid("inconsistent binary paths")); }
            (DiffFileKind::Binary,a,b)
        }
        _ => return Err(invalid("unsupported or incomplete standalone git metadata")),
    }};
    Ok(DiffFile { kind, old, new, start, end, summary: DiffSummary::default() })
}
fn standalone_marker(line: &str) -> bool {
    ["similarity index ", "rename from ", "rename to ", "copy from ", "copy to "]
        .iter().any(|prefix| line.starts_with(prefix))
}

impl Diff {
    /// Immutable snapshot: retain raw UTF-8 once and compact metadata, render
    /// only one page. No assumptions about the filesystem after acquisition.
    pub fn parse(text: String) -> io::Result<Self> { Self::parse_cancel(text, None) }
    pub fn parse_cancel(text: String, cancel: Option<&AtomicBool>) -> io::Result<Self> {
        if text.len() as u64 > MAX_FILE_BYTES { return Err(invalid("diff too large")); }
        let mut rows = Vec::new();
        let mut blocks = Vec::new();
        let mut hunks = Vec::new();
        let mut files: Vec<DiffFile> = Vec::new();
        let mut summary = DiffSummary::default();
        let mut current: Option<Hunk> = None;
        let mut pending_old: Option<(String, usize)> = None;
        let mut preamble: Option<usize> = None;
        let mut preamble_lines: Vec<&str> = Vec::new();
        let mut in_change = false;
        let mut marker_allowed = false;
        let mut offset = 0;
        for raw in text.split_inclusive('\n') {
            check_cancel(cancel)?;
            if rows.len() >= MAX_ROWS || raw.len() > MAX_LINE_BYTES { return Err(invalid("diff row limit")); }
            let start = offset;
            offset += raw.len();
            let line = raw.strip_suffix('\n').unwrap_or(raw);
            let line = line.strip_suffix('\r').unwrap_or(line);
            if line.chars().any(|c| c.is_control() && c != '\t') { return Err(invalid("diff control character")); }
            let i = rows.len();
            let header = DiffLine { kind: DiffKind::Header, old: None, new: None };
            // A new Git header is the only mid-stream delimiter for a
            // standalone metadata record. Never reinterpret unfinished hunks.
            if line.starts_with("diff --git ") && pending_old.is_none() {
                if let Some(file_start) = preamble.take() {
                    files.push(standalone_file(&preamble_lines, file_start, i)?);
                    preamble_lines.clear();
                }
            }
            let boundary = current.as_ref().is_some_and(Hunk::done)
                || (current.is_none() && (files.is_empty() || files.last().is_some_and(|f| f.end == i)));
            let meta = if let Some((old, file_start)) = pending_old.take() {
                let new = line.strip_prefix("+++ ").filter(|s| !s.is_empty())
                    .ok_or_else(|| invalid("missing new file header"))?;
                if old == "/dev/null" && new == "/dev/null" { return Err(invalid("invalid null file pair")); }
                files.push(textual_file(&preamble_lines, old, new.to_owned(), file_start)?);
                preamble = None;
                preamble_lines.clear();
                header
            } else if line.starts_with("diff --git ") && boundary && preamble.is_none() {
                if line.len() <= "diff --git ".len() || files.len() >= MAX_DIFF_FILES {
                    return Err(invalid("diff file limit or empty preamble"));
                }
                if let Some(file) = files.last_mut() { file.end = i; }
                current = None;
                preamble = Some(i);
                preamble_lines.clear();
                preamble_lines.push(line);
                in_change = false;
                marker_allowed = false;
                header
            } else if line.starts_with("--- ") && (boundary || preamble.is_some()) {
                if files.len() >= MAX_DIFF_FILES { return Err(invalid("diff file limit")); }
                if preamble_lines.iter().any(|line| line.starts_with("Binary files ") || *line=="GIT binary patch") {
                    return Err(invalid("binary notice cannot introduce a textual hunk"));
                }
                let old = line.strip_prefix("--- ").filter(|s| !s.is_empty())
                    .ok_or_else(|| invalid("missing old file header"))?;
                if preamble.is_none() {
                    if let Some(file) = files.last_mut() { file.end = i; }
                }
                pending_old = Some((old.to_owned(), preamble.unwrap_or(i)));
                current = None;
                in_change = false;
                marker_allowed = false;
                header
            } else if preamble.is_some() {
                // A narrow Git textual preamble subset. Never interpret these
                // fields as paths or authorize a filesystem operation.
                if preamble_lines.contains(&"GIT binary patch") {
                    // Payload is only retained as bounded opaque physical rows.
                } else if line=="GIT binary patch" {
                    if preamble_lines.len()>8 {return Err(invalid("binary preamble limit"));}
                } else if preamble_lines.len() >= 8 || !["index ", "new file mode ", "deleted file mode ",
                    "old mode ", "new mode ", "similarity index ", "rename from ", "rename to ",
                    "copy from ", "copy to ", "Binary files "].iter().any(|prefix| line.strip_prefix(prefix).is_some_and(|s| !s.is_empty())) {
                    return Err(invalid("unsupported git diff metadata"));
                }
                preamble_lines.push(line);
                header
            } else if line.starts_with("@@ ") {
                let file = files.last_mut().ok_or_else(|| invalid("missing file header"))?;
                if current.as_ref().is_some_and(|h| !h.done()) { return Err(invalid("incomplete hunk")); }
                let next = hunk_header(line)?;
                // Nonzero ranges cannot overlap the preceding consumed ranges
                // of this file; zero-count anchors are kept separate.
                if let Some(prev) = &current {
                    let old_begin = next.old.checked_add(usize::from(next.old_left == 0)).ok_or_else(|| invalid("range overflow"))?;
                    let new_begin = next.new.checked_add(usize::from(next.new_left == 0)).ok_or_else(|| invalid("range overflow"))?;
                    if old_begin < prev.old || new_begin < prev.new { return Err(invalid("overlapping hunks")); }
                }
                current = Some(next);
                hunks.push(i);
                summary.hunks += 1;
                file.summary.hunks += 1;
                in_change = false;
                marker_allowed = false;
                DiffLine { kind: DiffKind::Hunk, old: None, new: None }
            } else if line == "\\ No newline at end of file" {
                if !marker_allowed { return Err(invalid("orphan newline marker")); }
                marker_allowed = false;
                DiffLine { kind: DiffKind::Marker, old: None, new: None }
            } else {
                let file = files.last_mut().ok_or_else(|| invalid("missing file header"))?;
                let hunk = current.as_mut().ok_or_else(|| invalid("missing hunk"))?;
                let kind = match line.as_bytes().first() {
                    Some(b' ') => DiffKind::Context,
                    Some(b'+') => DiffKind::Added,
                    Some(b'-') => DiffKind::Removed,
                    _ => return Err(invalid("unsupported diff row")),
                };
                let meta = hunk.take(kind)?;
                let changed = matches!(kind, DiffKind::Added | DiffKind::Removed);
                if changed && !in_change { blocks.push(i); summary.blocks += 1; file.summary.blocks += 1; }
                in_change = changed;
                marker_allowed = true;
                match kind {
                    DiffKind::Added => { summary.added += 1; file.summary.added += 1; }
                    DiffKind::Removed => { summary.removed += 1; file.summary.removed += 1; }
                    _ => {}
                }
                meta
            };
            rows.push(IndexedLine { bytes: start..start + line.len(), line: meta });
        }
        check_cancel(cancel)?;
        if pending_old.is_some() || current.as_ref().is_some_and(|h| !h.done()) {
            return Err(invalid("truncated diff"));
        }
        if let Some(file_start) = preamble {
            files.push(standalone_file(&preamble_lines, file_start, rows.len())?);
        }
        let file = files.last_mut().ok_or_else(|| invalid("missing diff file"))?;
        file.end = rows.len();
        if files.iter().any(|f| (f.kind.has_text() && f.summary.hunks == 0) || f.end <= f.start) {
            return Err(invalid("file without complete textual hunk"));
        }
        let review=ReviewIndex::build(&rows,cancel)?;
        Ok(Self { text, rows, blocks, hunks, review, files, summary })
    }

    pub fn file_at(&self, row: usize) -> Option<usize> {
        if row >= self.rows.len() { return None; }
        self.files.partition_point(|f| f.start <= row).checked_sub(1)
    }
    fn copy_rows(&self,start:usize,end:usize)->Option<&str>{
        if start>=end||end>self.rows.len(){return None;}
        let first=self.rows.get(start)?.bytes.start;
        let end=self.rows.get(end).map_or(self.text.len(),|r|r.bytes.start);
        self.text.get(first..end)
    }
    pub fn copy_file(&self,index:usize)->Option<&str>{
        let file=self.files.get(index)?;
        self.copy_rows(file.start,file.end)
    }
    /// Return the hunk covering a physical row, or the first hunk of that
    /// same file on the accepted page when the row is a file header.
    pub fn hunk_for(&self,row:usize,page:usize)->Option<usize>{
        let file=self.files.get(self.file_at(row)?)?;
        let i=self.hunks.partition_point(|&h|h<=row);
        if let Some(h)=i.checked_sub(1).and_then(|i|self.hunks.get(i)).copied().filter(|&h|h>=file.start){
            return Some(h);
        }
        self.hunks.get(i).copied().filter(|&h|h<file.end&&h>=page&&h<page.saturating_add(PAGE_SIZE))
    }
    pub fn hunk_ordinal(&self,start:usize)->Option<(usize,usize)>{
        let file=self.files.get(self.file_at(start)?)?;
        let first=self.hunks.partition_point(|&h|h<file.start);
        let i=self.hunks.binary_search(&start).ok()?;
        Some((i.checked_sub(first)?+1,file.summary.hunks))
    }
    /// Original hunk bytes only, including any newline markers, without
    /// inventing file headers or a standalone applicable patch.
    pub fn copy_hunk(&self,start:usize)->Option<&str>{
        let i=self.hunks.binary_search(&start).ok()?;
        let file=self.files.get(self.file_at(start)?)?;
        let end=self.hunks.get(i+1).copied().unwrap_or(file.end).min(file.end);
        self.copy_rows(start,end)
    }
    /// Exact physical page bytes including the last row's original ending.
    pub fn copy_page(&self, start: usize) -> Option<&str> {
        if start % PAGE_SIZE != 0 { return None; }
        let first = self.rows.get(start)?.bytes.start;
        let end = self.rows.get(start.saturating_add(PAGE_SIZE)).map_or(self.text.len(), |r| r.bytes.start);
        self.text.get(first..end)
    }

    pub fn page(&self, start: usize) -> io::Result<(Vec<super::Row>, bool)> {
        if start % PAGE_SIZE != 0 || start >= self.rows.len() { return Err(invalid("diff page outside snapshot")); }
        let end = (start + PAGE_SIZE).min(self.rows.len());
        let rows = (start..end).map(|i|self.row(i)).collect();
        Ok((rows, end < self.rows.len()))
    }

    fn row(&self,i:usize)->super::Row {
        let row=&self.rows[i];
        super::Row {
            index:i, text:row.line.format(&self.text[row.bytes.clone()]),
            action:None,diff:Some(row.line),diff_pair:None,terminal:None,chat:None,code:None,fold_action:None,
        }
    }

    /// Physical pages remain the clipboard/navigation authority. A paired
    /// row belongs to its earliest physical member. Later-page members get
    /// an explicit continuation marker, not duplicate code or empty pages.
    pub(crate) fn review_page(&self,start:usize,paired:bool,collapsed:bool,locale:super::Locale)->Vec<super::Row>{
        use crate::diff_review::{context_pair,change_pair,review_marker};
        let end=start.saturating_add(PAGE_SIZE).min(self.rows.len());
        let mut out=Vec::with_capacity(end.saturating_sub(start));
        let mut i=start;
        while i<end {
            if collapsed && self.review.hidden[i] {
                let first=i;
                while i<end && self.review.hidden[i] {i+=1;}
                out.push(review_marker(self.row(first),format!("… {} {} …",i-first,locale.text(super::Text::DiffHiddenContext))));
                continue;
            }
            if paired && self.review.partner[i].is_some_and(|other|other<i) {
                // In-page secondary members are already visible. For
                // off-page secondary members, retain a localized notice.
                if self.review.partner[i].is_some_and(|other|other<start) {
                    let first=i;
                    let mut earliest=start;
                    let mut latest=0;
                    while i<end {
                        let Some(other)=self.review.partner[i].filter(|&other|other<start) else {break;};
                        earliest=earliest.min(other);latest=latest.max(other);i+=1;
                    }
                    let a=earliest/PAGE_SIZE+1;let b=latest/PAGE_SIZE+1;
                    let pages=if a==b {a.to_string()}else{format!("{a}–{b}")};
                    let msg=match locale {
                        super::Locale::Es=>format!("… {} líneas emparejadas en páginas anteriores ({pages}) …",i-first),
                        _=>format!("… {} lines paired on earlier pages ({pages}) …",i-first),
                    };
                    out.push(review_marker(self.row(first),msg));
                    continue;
                }
                i+=1;continue;
            }
            let row=self.row(i);
            if paired {
                match self.rows[i].line.kind {
                    DiffKind::Context=>out.push(context_pair(&row)),
                    DiffKind::Added|DiffKind::Removed=>{
                        let other=self.review.partner[i].map(|n|self.row(n));
                        let (old,new)=if self.rows[i].line.kind==DiffKind::Removed {
                            (Some(&row),other.as_ref())
                        }else{(other.as_ref(),Some(&row))};
                        out.push(change_pair(&row,old,new));
                    }
                    _=>out.push(row),
                }
            }else{out.push(row);}
            i+=1;
        }
        out
    }

    /// Exact physical anchor, independent of presentation and page size.
    /// With no focus, forward includes the first anchor on the current page;
    /// backward starts before the page. A focused anchor is strictly excluded.
    /// No wrap and no scan of diff text.
    pub fn anchor(&self, start: usize, focused: Option<usize>, command: DiffJump) -> Option<usize> {
        if start >= self.rows.len() { return None; }
        let (anchors, forward) = match command {
            DiffJump::PreviousBlock => (&self.blocks, false),
            DiffJump::NextBlock => (&self.blocks, true),
            DiffJump::PreviousHunk => (&self.hunks, false),
            DiffJump::NextHunk => (&self.hunks, true),
        };
        if focused.is_some_and(|row| row < start || row >= start.saturating_add(PAGE_SIZE) || row >= self.rows.len()) {
            return None;
        }
        let origin = focused.unwrap_or(start);
        if forward {
            let at = anchors.partition_point(|&row| row < origin || (focused.is_some() && row == origin));
            anchors.get(at).copied()
        } else {
            let at = anchors.partition_point(|&row| row < origin).checked_sub(1)?;
            anchors.get(at).copied()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn patch(body: &str) -> String { format!("--- a/x\n+++ b/x\n{body}") }

    #[test]
    fn line_numbers_and_change_groups() -> io::Result<()> {
        let d = Diff::parse(patch("@@ -3,4 +8,4 @@ heading\n a\n-old\n+new\n b\n c\n@@ -10 +15 @@\n-x\n+y\n"))?;
        assert_eq!(d.summary, DiffSummary { added: 2, removed: 2, hunks: 2, blocks: 2 });
        let (rows, more) = d.page(0)?;
        assert!(!more);
        assert_eq!(rows[3].diff, Some(DiffLine { kind: DiffKind::Context, old: Some(3), new: Some(8) }));
        assert_eq!(rows[4].diff, Some(DiffLine { kind: DiffKind::Removed, old: Some(4), new: None }));
        assert_eq!(rows[5].diff, Some(DiffLine { kind: DiffKind::Added, old: None, new: Some(9) }));
        assert!(rows[5].text.ends_with("+new"));
        Ok(())
    }
    #[test]
    fn zero_count_crlf_and_no_newline_marker() -> io::Result<()> {
        let d = Diff::parse("--- /dev/null\r\n+++ b/x\r\n@@ -0,0 +1 @@\r\n+é\r\n\\ No newline at end of file\r\n".into())?;
        assert_eq!(d.summary.added, 1);
        let (rows, _) = d.page(0)?;
        assert_eq!(rows[3].diff.and_then(|m| m.new), Some(1));
        assert_eq!(rows[4].diff.map(|m| m.kind), Some(DiffKind::Marker));
        assert!(rows[3].text.ends_with("+é"));
        Ok(())
    }
    #[test]
    fn malformed_counts_headers_controls_and_overlaps_rejected() {
        for body in [
            "@@ -1,2 +1 @@\n-a\n+b\n",
            "@@ -1 +1 @@\n-a\n+b\n+c\n",
            "@@ -0 +1 @@\n-a\n+b\n",
            "@@ -1 +1 @@\n\\ No newline at end of file\n-a\n+b\n",
            "@@ -1 +1 @@\n-a\n+\0\n",
            "@@ -1 +1 @@\n-a\n+b\n@@ -1 +1 @@\n-c\n+d\n",
            "@@ -1 +1 @@\n-a\n+b\n--- a/z\n+++ b/z\n",
        ] { assert!(Diff::parse(patch(body)).is_err(), "{body:?}"); }
        assert!(Diff::parse("not a diff\n".into()).is_err());
    }
    #[test]
    fn file_and_hunk_copy_preserve_boundaries_preamble_and_missing_final_newline()->io::Result<()>{
        let h1="@@ -1 +1 @@\r\n-a\r\n+b\r\n";
        let h2="@@ -5 +5 @@\r\n-c\r\n+d\r\n\\ No newline at end of file\r\n";
        let pre="diff --git a/x b/x\r\nindex aa..bb 100644\r\n--- a/x\r\n+++ b/x\r\n";
        let other="--- a/y\n+++ /dev/null\n@@ -1 +0,0 @@\n-z";
        let first=format!("{pre}{h1}{h2}");
        let d=Diff::parse(format!("{first}{other}"))?;
        assert_eq!(d.copy_file(0),Some(first.as_str()));
        assert_eq!(d.copy_file(1),Some(other));
        assert_eq!(d.copy_file(2),None);
        assert_eq!(d.hunk_for(0,0),Some(4));
        assert_eq!(d.copy_hunk(4),Some(h1));
        assert_eq!(d.copy_hunk(7),Some(h2));
        assert_eq!(d.hunk_ordinal(7),Some((2,2)));
        let last=d.files[1].start+2;
        assert_eq!(d.hunk_for(d.files[1].start,0),Some(last));
        assert_eq!(d.copy_hunk(last),Some("@@ -1 +0,0 @@\n-z"));
        assert_eq!(d.copy_hunk(last+1),None);
        Ok(())
    }
    #[test]
    fn multi_file_git_and_plain_headers_reset_line_ranges_and_track_summaries() -> io::Result<()> {
        let text = "diff --git a/x b/x\r\nindex 0123..4567 100644\r\n--- a/x\r\n+++ b/x\r\n@@ -9 +9 @@\r\n-a\r\n+b\r\n--- a/y\n+++ /dev/null\n@@ -1 +0,0 @@\n-z";
        let d = Diff::parse(text.into())?;
        assert_eq!(d.files.len(), 2);
        assert_eq!(d.files[0].start, 0);
        assert_eq!(d.files[0].end, 7);
        assert_eq!(d.files[1].name(), "a/y");
        assert_eq!(d.files[1].summary.removed, 1);
        assert_eq!(d.summary, DiffSummary { added: 1, removed: 2, hunks: 2, blocks: 2 });
        assert_eq!(d.file_at(6), Some(0));
        assert_eq!(d.file_at(7), Some(1));
        assert_eq!(d.file_at(11), None);
        assert_eq!(d.copy_page(0), Some(text));
        let (rows, _) = d.page(0)?;
        assert_eq!(rows[10].diff.and_then(|m| m.old), Some(1));
        Ok(())
    }
    #[test]
    fn header_like_removed_content_is_not_a_file_boundary_inside_hunk() -> io::Result<()> {
        let d = Diff::parse(patch("@@ -1,2 +1,2 @@\n--- literal\n+++ literal\n a\n"))?;
        assert_eq!(d.files.len(), 1);
        assert_eq!(d.summary.removed, 1);
        assert_eq!(d.summary.added, 1);
        Ok(())
    }
    #[test]
    fn incomplete_file_metadata_binary_and_file_budget_fail_closed() {
        for text in [
            "--- a/x\n+++ b/x\n--- a/y\n+++ b/y\n@@ -1 +1 @@\n-a\n+b\n",
            "diff --git a/x b/x\nBinary files a/x and b/x differ\n",
            "--- a/x\n+++ b/x\n@@ -1,2 +1 @@\n-a\n+b\n--- a/y\n+++ b/y\n@@ -1 +1 @@\n-c\n+d\n",
            "diff --git a/x b/x\nindex a..b\n",
        ] { assert!(Diff::parse(text.into()).is_err(), "{text:?}"); }
        assert!(Diff::parse(patch("@@ -1 +1 @@\n-a\n+b\n").repeat(MAX_DIFF_FILES+1)).is_err());
    }
    #[test]
    fn cancelled_parse_is_not_published_and_copy_preserves_page_boundaries() -> io::Result<()> {
        let cancel = AtomicBool::new(true);
        assert!(Diff::parse_cancel(patch("@@ -1 +1 @@\n-a\n+b\n"), Some(&cancel)).is_err());
        let text = patch(&format!("@@ -1,100 +1,100 @@\r\n{}-last\r\n+last", " x\r\n".repeat(99)));
        let d = Diff::parse(text.clone())?;
        let first = d.copy_page(0).ok_or_else(|| invalid("page"))?;
        let second = d.copy_page(PAGE_SIZE).ok_or_else(|| invalid("page"))?;
        assert_eq!(format!("{first}{second}"), text);
        assert!(d.copy_page(200).is_none());
        Ok(())
    }
    #[test]
    fn exact_anchors_do_not_skip_same_page_or_wrap() -> io::Result<()> {
        let d = Diff::parse(patch("@@ -1,3 +1,3 @@\n-a\n+b\n x\n-c\n+d\n@@ -8 +8 @@\n-e\n+f\n"))?;
        assert_eq!(d.anchor(0, None, DiffJump::NextHunk), Some(2));
        assert_eq!(d.anchor(0, Some(2), DiffJump::NextHunk), Some(8));
        assert_eq!(d.anchor(0, Some(8), DiffJump::NextHunk), None);
        assert_eq!(d.anchor(0, Some(8), DiffJump::PreviousHunk), Some(2));
        assert_eq!(d.anchor(0, Some(2), DiffJump::PreviousHunk), None);
        assert_eq!(d.anchor(0, None, DiffJump::NextBlock), Some(3));
        assert_eq!(d.anchor(0, Some(3), DiffJump::NextBlock), Some(6));
        assert_eq!(d.anchor(0, Some(6), DiffJump::NextBlock), Some(9));
        assert_eq!(d.anchor(0, Some(99), DiffJump::NextBlock), None);
        Ok(())
    }

    #[test]
    fn standalone_metadata_mixed_with_text_preserves_exact_bytes_and_scope() -> io::Result<()> {
        let mode = "diff --git a/x b/x\r\nold mode 100644\r\nnew mode 100755\r\n";
        let rename = "diff --git a/old b/new\nsimilarity index 100%\nrename from old\nrename to new\n";
        let text = "diff --git a/z b/z\n--- a/z\n+++ b/z\n@@ -1 +1 @@\n-a\n+b\n";
        let copy = "diff --git a/src b/dst\nsimilarity index 100%\ncopy from src\ncopy to dst";
        let all = format!("{mode}{rename}{text}{copy}");
        let d = Diff::parse(all.clone())?;
        assert_eq!(d.files.iter().map(|f| f.kind).collect::<Vec<_>>(),
            vec![DiffFileKind::ModeOnly, DiffFileKind::RenameOnly, DiffFileKind::Text, DiffFileKind::CopyOnly]);
        for (i, section) in [mode, rename, text, copy].into_iter().enumerate() {
            assert_eq!(d.copy_file(i), Some(section));
            assert_eq!(d.file_at(d.files[i].start), Some(i));
            assert_eq!(d.file_at(d.files[i].end - 1), Some(i));
        }
        assert_eq!(d.copy_page(0), Some(all.as_str()));
        assert_eq!(d.summary, DiffSummary { added: 1, removed: 1, hunks: 1, blocks: 1 });
        assert_eq!(d.hunk_for(0, 0), None);
        assert_eq!(d.hunk_for(d.files[1].start, 0), None);
        let h = d.files[2].start + 3;
        assert_eq!(d.anchor(0, None, DiffJump::NextHunk), Some(h));
        assert_eq!(d.hunk_for(d.files[3].start, 0), None);
        assert_eq!(d.copy_hunk(h), Some("@@ -1 +1 @@\n-a\n+b\n"));
        Ok(())
    }

    #[test]
    fn standalone_metadata_never_fabricates_hunks_or_changed_lines() -> io::Result<()> {
        let raw = "diff --git a/a b/b\nsimilarity index 100%\nrename from a\nrename to b";
        let d = Diff::parse(raw.into())?;
        assert_eq!(d.summary, DiffSummary::default());
        let (rows, more) = d.page(0)?;
        assert!(!more);
        assert_eq!(rows.len(), 4);
        assert!(rows.iter().all(|r| r.diff == Some(DiffLine { kind: DiffKind::Header, old: None, new: None })));
        assert_eq!(d.anchor(0, None, DiffJump::NextBlock), None);
        assert_eq!(d.hunk_for(0, 0), None);
        Ok(())
    }

    #[test]
    fn standalone_metadata_rejects_mismatches_partial_and_unsupported_forms() {
        for raw in [
            "diff --git a/x b/x\nold mode 100644\nnew mode 100644\n",
            "diff --git a/x b/y\nold mode 100644\nnew mode 100755\n",
            "diff --git a/x b/x\nold mode 100644\nnew mode 999999\n",
            "diff --git a/x b/y\nsimilarity index 99%\nrename from x\nrename to y\n",
            "diff --git a/x b/y\nsimilarity index 100%\nrename from other\nrename to y\n",
            "diff --git a/x b/y\nsimilarity index 100%\nrename from x\ncopy to y\n",
            "diff --git a/x b/y\nsimilarity index 100%\nrename from x\n",
            "diff --git a/../x b/y\nsimilarity index 100%\nrename from ../x\nrename to y\n",
            "diff --git a/x b/x\nold mode 100644\nnew mode 100755\nindex a..b\n",
            "diff --git a/x b/y\nsimilarity index 100%\nrename from x\nrename to y\n--- a/x\n+++ b/y\n@@ -1 +1 @@\n-a\n+b\n",
            "diff --git a/x b/x\nold mode 100644\ndiff --git a/y b/y\nold mode 100644\nnew mode 100755\n",
        ] { assert!(Diff::parse(raw.into()).is_err(), "{raw:?}"); }
    }

    #[test]
    fn metadata_file_limit_and_textual_mode_changes_remain_checked() -> io::Result<()> {
        let mode = "diff --git a/x b/x\nold mode 100644\nnew mode 100755\n";
        assert_eq!(Diff::parse(mode.repeat(MAX_DIFF_FILES))?.files.len(), MAX_DIFF_FILES);
        assert!(Diff::parse(mode.repeat(MAX_DIFF_FILES + 1)).is_err());
        let raw = format!("{mode}--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n");
        let d = Diff::parse(raw.clone())?;
        assert_eq!(d.files[0].kind, DiffFileKind::Text);
        assert_eq!(d.copy_file(0), Some(raw.as_str()));
        Ok(())
    }

    #[test]
    fn git_labels_accept_spaces_and_octal_utf8_only_with_consistent_headers() -> io::Result<()> {
        let mode = "diff --git a/a b/file b/a b/file\nold mode 100644\nnew mode 100755\n";
        assert!(Diff::parse(mode.into()).is_err()); // ambiguous delimiter
        let text = "diff --git a/old file b/new file\nsimilarity index 80%\nrename from old file\nrename to new file\nindex aa..bb 100644\n--- a/old file\t\n+++ b/new file\t\n@@ -1 +1 @@\n-a\n+b\n";
        let d = Diff::parse(text.into())?;
        assert_eq!(d.files[0].kind, DiffFileKind::RenameText);
        assert_eq!(d.files[0].old,"a/old file");
        assert_eq!(d.files[0].new,"b/new file");
        assert_eq!(d.copy_file(0),Some(text));
        let raw = "diff --git \"a/\\303\\251\" \"b/new name\"\nsimilarity index 100%\ncopy from \"\\303\\251\"\ncopy to new name\n";
        let d=Diff::parse(raw.into())?;
        assert_eq!(d.files[0].kind,DiffFileKind::CopyOnly);
        assert_eq!(d.files[0].old,"a/é");
        assert_eq!(d.copy_file(0),Some(raw));
        for raw in ["\"a/\\000\"", "\"a/\\377\"", "\"a/\\400\"", "\"a/\\n\"", "\"a/../x\""] {
            assert!(label(raw).is_err(),"{raw}");
        }
        Ok(())
    }

    #[test]
    fn textual_copy_requires_consistent_move_metadata_and_real_hunks() -> io::Result<()> {
        let pre="diff --git a/x b/y\nsimilarity index 90%\ncopy from x\ncopy to y\nindex aa..bb\n--- a/x\n+++ b/y\n";
        let h="@@ -1 +1 @@\n-old\n+new\n";
        let raw=format!("{pre}{h}");
        let d=Diff::parse(raw.clone())?;
        assert_eq!(d.files[0].kind,DiffFileKind::CopyText);
        assert_eq!(d.summary,DiffSummary{added:1,removed:1,hunks:1,blocks:1});
        assert_eq!(d.copy_hunk(7),Some(h));
        assert_eq!(d.copy_file(0),Some(raw.as_str()));
        assert!(Diff::parse(pre.into()).is_err());
        assert!(Diff::parse(raw.replace("copy to y","copy to z")).is_err());
        assert!(Diff::parse(raw.replace("index aa..bb","index aa..zz")).is_err());
        assert!(Diff::parse(raw.replace("90%","101%")).is_err());
        Ok(())
    }

    #[test]
    fn empty_sha1_records_and_binary_notices_are_inert_and_exact() -> io::Result<()> {
        let added="diff --git a/a b/a\nnew file mode 100644\nindex 0000000..e69de29\n";
        let removed="diff --git a/b b/b\ndeleted file mode 100755\nindex e69de29..0000000\n";
        let binary="diff --git a/c b/c\nindex aa..bb 100644\nBinary files a/c and b/c differ\n";
        let created="diff --git a/d b/d\nnew file mode 100644\nindex 0000000..abcdef0\nBinary files /dev/null and b/d differ\n";
        let raw=format!("{added}{removed}{binary}{created}");
        let d=Diff::parse(raw.clone())?;
        assert_eq!(d.files.iter().map(|f| f.kind).collect::<Vec<_>>(),
            vec![DiffFileKind::EmptyAdded,DiffFileKind::EmptyDeleted,DiffFileKind::Binary,DiffFileKind::Binary]);
        assert_eq!(d.files[0].old,"/dev/null");
        assert_eq!(d.files[1].new,"/dev/null");
        assert_eq!(d.files[3].old,"/dev/null");
        assert_eq!(d.summary,DiffSummary::default());
        for (i,section) in [added,removed,binary,created].into_iter().enumerate() {
            assert_eq!(d.copy_file(i),Some(section));
            assert_eq!(d.hunk_for(d.files[i].start,0),None);
        }
        assert_eq!(d.copy_page(0),Some(raw.as_str()));
        assert!(d.page(1).is_err());
        assert!(d.copy_page(1).is_none());
        Ok(())
    }

    #[test]
    fn incomplete_empty_and_binary_forms_are_not_treated_as_text_or_empty() {
        for raw in [
            "diff --git a/x b/x\nnew file mode 100644\nindex 0000000..abcdef0\n",
            "diff --git a/x b/x\nnew file mode 100644\nindex 00..e6\n",
            "diff --git a/x b/y\nnew file mode 100644\nindex 0000000..e69de29\n",
            "diff --git a/x b/x\nindex aa..bb\nBinary files a/y and b/x differ\n",
            "diff --git a/x b/x\nindex aa..bb\nGIT binary patch\nliteral 5\nabc\n",
            "diff --git a/x b/x\nindex aa..bb\nBinary files a/x and b/x differ\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n",
        ] { assert!(Diff::parse(raw.into()).is_err(),"{raw}"); }
    }

    #[test]
    fn global_pairing_retains_every_member_once_and_raw_pages_exactly() -> io::Result<()> {
        let raw=format!("--- a/x\n+++ b/x\n@@ -1,97 +1,97 @@\n{}{}", "-old\n".repeat(97),"+new\n".repeat(97));
        let d=Diff::parse(raw.clone())?;
        let first=d.review_page(0,true,false,super::super::Locale::En);
        let last=d.review_page(100,true,false,super::super::Locale::Es);
        assert_eq!(first.len(),100);
        assert_eq!(last.len(),1);
        assert!(last[0].text.contains("97 líneas emparejadas"));
        for (i,row) in first[3..].iter().enumerate(){
            let pair=row.diff_pair.as_ref().ok_or_else(||invalid("pair"))?;
            assert_eq!(pair.old.as_ref().map(|c|c.index),Some(i+3));
            assert_eq!(pair.new.as_ref().map(|c|c.index),Some(i+100));
        }
        assert_eq!(format!("{}{}",d.copy_page(0).ok_or_else(||invalid("first"))?,
            d.copy_page(100).ok_or_else(||invalid("last"))?),raw);
        Ok(())
    }

    #[test]
    fn global_context_folding_keeps_only_global_edges_and_page_markers() -> io::Result<()> {
        let raw=format!("--- a/x\n+++ b/x\n@@ -1,206 +1,206 @@\n{}-old\n+new\n"," x\n".repeat(205));
        let d=Diff::parse(raw)?;
        let locale=super::super::Locale::En;
        let a=d.review_page(0,false,true,locale);
        let b=d.review_page(100,false,true,locale);
        let c=d.review_page(200,true,true,locale);
        assert_eq!(a.len(),7); // 3 headers, 3 edge rows, marker
        assert_eq!(b.len(),1);
        assert!(b[0].text.contains("100"));
        assert_eq!(c.len(),5); // marker, 3 edge rows, paired change
        assert_eq!(c[4].diff_pair.as_ref().and_then(|p|p.old.as_ref()).map(|r|r.index),Some(208));
        assert_eq!(d.page(100)?.0.len(),100);
        Ok(())
    }

    #[test]
    fn global_pairing_respects_markers_hunks_files_and_unequal_runs() -> io::Result<()> {
        let raw="--- a/x\n+++ b/x\n@@ -1,2 +1 @@\n-a\n-b\n\\ No newline at end of file\n+c\n--- a/y\n+++ b/y\n@@ -1 +1,2 @@\n-d\n+e\n+f\n";
        let d=Diff::parse(raw.into())?;
        let page=d.review_page(0,true,false,super::super::Locale::En);
        assert_eq!(page.iter().filter(|r|r.diff_pair.as_ref().is_some_and(|p|p.old.is_some()&&p.new.is_some())).count(),1);
        assert!(page.iter().any(|r|r.diff.is_some_and(|l|l.kind==DiffKind::Marker)));
        assert_eq!(page.iter().filter(|r|r.diff_pair.as_ref().is_some_and(|p|p.old.is_none())).count(),2);
        Ok(())
    }

    #[test]
    fn sha256_empty_and_combined_move_modes_are_supported_without_hunks() -> io::Result<()> {
        let empty="diff --git a/x b/x\nnew file mode 100644\nindex 0000000..473a0f4\n";
        let moved="diff --git a/a b/b\nold mode 100644\nnew mode 100755\nsimilarity index 100%\nrename from a\nrename to b\n";
        let d=Diff::parse(format!("{empty}{moved}"))?;
        assert_eq!(d.files[0].kind,DiffFileKind::EmptyAdded);
        assert_eq!(d.files[1].kind,DiffFileKind::RenameOnly);
        assert_eq!(d.summary,DiffSummary::default());
        let changed="diff --git a/a b/b\nold mode 100644\nnew mode 100755\nsimilarity index 80%\nrename from a\nrename to b\nindex aa..bb\n--- a/a\n+++ b/b\n@@ -1 +1 @@\n-a\n+b\n";
        assert_eq!(Diff::parse(changed.into())?.files[0].kind,DiffFileKind::RenameText);
        assert!(Diff::parse(changed.replace("new mode 100755","new mode 100644")).is_err());
        assert!(Diff::parse(changed.replace("new mode 100755","new mode garbage")).is_err());
        Ok(())
    }

    #[test]
    fn binary_payload_is_opaque_bounded_and_framing_checked() -> io::Result<()> {
        // Synthetic base85 framing, intentionally not asserted to be zlib.
        let raw="diff --git a/a b/a\nindex aa..bb\nGIT binary patch\nliteral 5\nA00000\n\ndelta 0\nA00000\n\n";
        let d=Diff::parse(raw.into())?;
        assert_eq!(d.files[0].kind,DiffFileKind::BinaryPatch);
        assert_eq!(d.summary,DiffSummary::default());
        assert_eq!(d.copy_file(0),Some(raw));
        assert_eq!(d.hunk_for(0,0),None);
        for bad in [raw.replace("A00000","B0000"),raw.replace("A00000","A0000/"),raw.replace("literal 5","literal x"),raw.trim_end().to_owned(),format!("{raw}literal 1\nA00000\n\n")] {
            assert!(Diff::parse(bad).is_err());
        }
        let cancel=AtomicBool::new(true);
        assert!(Diff::parse_cancel(raw.into(),Some(&cancel)).is_err());
        Ok(())
    }

    #[test]
    fn page_navigation_and_real_fixture_size() -> io::Result<()> {
        let body = format!("@@ -1,2500 +1,2500 @@\n{}{}", "-old\n".repeat(2500), "+new\n".repeat(2500));
        let d = Diff::parse(patch(&body))?;
        assert_eq!(d.summary, DiffSummary { added: 2500, removed: 2500, hunks: 1, blocks: 1 });
        let (rows, more) = d.page(5000)?;
        assert_eq!(rows.len(), 3);
        assert!(!more);
        assert_eq!(rows[2].diff.and_then(|m| m.new), Some(2500));
        assert_eq!(d.anchor(5000, None, DiffJump::PreviousBlock), Some(3));
        let d = Diff::parse(patch(&format!("@@ -1,102 +1,102 @@\n-a\n+b\n{}-c\n+d\n", " x\n".repeat(100))))?;
        assert_eq!(d.summary.blocks, 2);
        assert_eq!(d.anchor(0, None, DiffJump::NextBlock), Some(3));
        assert_eq!(d.anchor(0, Some(3), DiffJump::NextBlock), Some(105));
        assert_eq!(d.anchor(100, None, DiffJump::PreviousBlock), Some(3));
        Ok(())
    }
}
