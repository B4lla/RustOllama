//! Bounded Rust-oriented lexical presentation for small fixture buffers.
//! This is not a compiler, language server, or parser.
use crate::{Palette, Selection, PAGE_SIZE};
use std::ops::Range;

const MAX_TOKENS: usize = 8192;
const MAX_DEPTH: usize = 128;
const MAX_FOLDS: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CodeKind { Plain, Keyword, Number, String, Comment }
impl CodeKind {
    pub fn foreground(self, p: Palette) -> u32 {
        match self { Self::Plain => p.text, Self::Keyword => p.accent,
            Self::Number => p.terminal_yellow, Self::String => p.added, Self::Comment => p.muted }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CodeSpan { pub text: String, pub kind: CodeKind, pub selected: bool, pub matched: bool, pub caret: bool }
impl CodeSpan {
    pub fn colors(&self, p: Palette) -> (u32, u32) {
        if self.caret { return (p.accent, p.surface); }
        if self.selected { return (p.text, p.selected); }
        if self.matched { return (p.text, p.control); }
        (self.kind.foreground(p), p.surface)
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CodeLine {
    pub number: usize,
    pub spans: Vec<CodeSpan>,
    pub active: bool,
    pub fold_end: Option<usize>,
    pub collapsed: bool,
    pub lexical_limited: bool,
}
impl CodeLine {
    pub fn gutter(&self) -> String {
        format!("{:05} {}", self.number, match (self.fold_end, self.collapsed) {
            (Some(_), true) => "▸", (Some(_), false) => "▾", _ => " ",
        })
    }
    pub fn folded_count(&self) -> usize {
        if self.collapsed { self.fold_end.unwrap_or(self.number)-self.number } else { 0 }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Fold { pub start: usize, pub end: usize }
#[derive(Debug)]
struct Token { bytes: Range<usize>, kind: CodeKind }
#[derive(Debug, Default)]
pub(crate) struct Syntax { tokens: Vec<Token>, folds: Vec<Fold>, limited: bool }

fn keyword(s: &str) -> bool {
    matches!(s, "as"|"async"|"await"|"break"|"const"|"continue"|"crate"|"dyn"|"else"|"enum"|
        "extern"|"false"|"fn"|"for"|"if"|"impl"|"in"|"let"|"loop"|"match"|"mod"|"move"|
        "mut"|"pub"|"ref"|"return"|"Self"|"self"|"static"|"struct"|"super"|"trait"|"true"|
        "type"|"unsafe"|"use"|"where"|"while")
}
fn ident(c: char) -> bool { c == '_' || c.is_alphanumeric() }
fn char_at(s: &str, at: usize) -> Option<char> { s.get(at..)?.chars().next() }

/// Recognize bounded raw string openers, including byte and C-string prefixes.
/// The original token range includes the prefix and all matching hash markers.
fn raw_prefix(bytes:&[u8])->Option<(usize,usize)>{
    let prefix=usize::from(matches!(bytes.first(),Some(b'b'|b'c')));
    let (length,hashes)=raw_start(bytes.get(prefix..)?)?;
    Some((prefix+length,hashes))
}
fn digit_run(bytes:&[u8],mut at:usize,radix:u32)->usize{
    while let Some(&b)=bytes.get(at){
        if b!=b'_'&&!(b as char).is_digit(radix){break;}
        at+=1;
    }
    at
}
/// Numeric decoration only. Do not consume range operators or field access;
/// do not claim that a suffix or a partial literal is valid Rust.
fn number_end(bytes:&[u8],start:usize)->usize{
    let radix=if bytes.get(start)==Some(&b'0'){
        match bytes.get(start+1){Some(b'x')=>16,Some(b'o')=>8,Some(b'b')=>2,_=>10}
    }else{10};
    let mut at=if radix==10{digit_run(bytes,start,10)}else{digit_run(bytes,start+2,radix)};
    if radix==10{
        if bytes.get(at)==Some(&b'.')&&bytes.get(at+1).is_some_and(u8::is_ascii_digit){
            at=digit_run(bytes,at+1,10);
        }
        if matches!(bytes.get(at),Some(b'e'|b'E')){
            let mut first=at+1;
            if matches!(bytes.get(first),Some(b'+'|b'-')){first+=1;}
            if bytes.get(first).is_some_and(u8::is_ascii_digit){
                at=digit_run(bytes,first,10);
            }
        }
    }
    while bytes.get(at).is_some_and(|b|b.is_ascii_alphanumeric()||*b==b'_'){at+=1;}
    at
}

impl Syntax {
    pub(crate) fn build(text: &str) -> Self {
        Self::scan(text).unwrap_or_else(|| Self { limited: true, ..Self::default() })
    }

    fn scan(text: &str) -> Option<Self> {
        let bytes = text.as_bytes();
        let mut out = Self::default();
        let mut stack: Vec<usize> = Vec::new();
        let mut line = 1usize;
        let mut i = 0;
        while i < bytes.len() {
            let start = i;
            let c = char_at(text, i)?;
            let mut kind = CodeKind::Plain;
            if bytes[i..].starts_with(b"//") {
                i = text[i..].find('\n').map_or(bytes.len(), |n| i+n);
                kind = CodeKind::Comment;
            } else if bytes[i..].starts_with(b"/*") {
                let mut depth = 1usize;
                i += 2;
                while i < bytes.len() && depth != 0 {
                    if bytes[i..].starts_with(b"/*") { depth += 1; i += 2; }
                    else if bytes[i..].starts_with(b"*/") { depth -= 1; i += 2; }
                    else { i += char_at(text, i)?.len_utf8(); }
                    if depth > MAX_DEPTH { return None; }
                }
                if depth != 0 { return None; }
                kind = CodeKind::Comment;
            } else if let Some((prefix,hashes))=raw_prefix(&bytes[i..]){
                i+=prefix;
                let end=format!("\"{}","#".repeat(hashes));
                i+=text[i..].find(&end)?+end.len();
                kind=CodeKind::String;
            } else if matches!(c,'b'|'c')&&bytes.get(i+1)==Some(&b'"'){
                i=quoted_end(text,i+1,'"')?;
                kind=CodeKind::String;
            } else if c=='b'&&bytes.get(i+1)==Some(&b'\''){
                i=quoted_end(text,i+1,'\'')?;
                kind=CodeKind::String;
            } else if c=='r'&&bytes[i..].starts_with(b"r#")&&char_at(text,i+2).is_some_and(|ch|ident(ch)&&!ch.is_numeric()){
                // Raw identifiers are deliberately plain, even if the body
                // is a reserved keyword (r#type, r#match).
                i+=2;
                while let Some(ch)=char_at(text,i){
                    if !ident(ch){break;}
                    i+=ch.len_utf8();
                }
            } else if c == '"' {
                i = quoted_end(text, i, '"')?;
                kind = CodeKind::String;
            } else if c == '\'' {
                // Lifetimes are left plain; simple character literals are opaque.
                let next = char_at(text, i+1);
                if next == Some('\\') {
                    i = quoted_end(text, i, '\'')?;
                    kind = CodeKind::String;
                } else if let Some(ch) = next {
                    let end = i+1+ch.len_utf8();
                    if bytes.get(end) == Some(&b'\'') { i = end+1; kind = CodeKind::String; }
                    else { i += 1; }
                } else { i += 1; }
            } else if c.is_ascii_digit() {
                i=number_end(bytes,i);
                kind=CodeKind::Number;
            } else if ident(c) {
                i += c.len_utf8();
                while let Some(ch) = char_at(text, i) {
                    if !ident(ch) { break; }
                    i += ch.len_utf8();
                }
                if keyword(&text[start..i]) { kind = CodeKind::Keyword; }
            } else {
                if c == '{' {
                    if stack.len() >= MAX_DEPTH { return None; }
                    stack.push(line);
                } else if c == '}' {
                    let open = stack.pop()?;
                    // Keep the outer closing line visible and collapse only its
                    // body. Physical page navigation skips wholly hidden pages.
                    if line > open+1 {
                        if out.folds.len() == MAX_FOLDS { return None; }
                        out.folds.push(Fold { start: open, end: line-1 });
                    }
                }
                i += c.len_utf8();
            }
            line += bytes[start..i].iter().filter(|&&b| b == b'\n').count();
            if kind != CodeKind::Plain {
                if out.tokens.len() == MAX_TOKENS { return None; }
                out.tokens.push(Token { bytes: start..i, kind });
            }
        }
        // Incomplete edits still remain editable. Do not invent folding ranges.
        if !stack.is_empty() { out.folds.clear(); }
        out.folds.sort_unstable_by_key(|f| (f.start, std::cmp::Reverse(f.end)));
        out.folds.dedup_by_key(|f| f.start);
        Some(out)
    }

    pub(crate) fn fold(&self, line: usize) -> Option<Fold> {
        self.folds.binary_search_by_key(&line, |f| f.start).ok().map(|i| self.folds[i])
    }
    pub(crate) fn folds(&self)->&[Fold]{&self.folds}
    /// Return the furthest end of any collapsed body covering a physical line.
    fn covered_end(&self,collapsed:&[usize],line:usize)->Option<usize>{
        collapsed.iter().filter_map(|&s|self.fold(s))
            .filter(|f|f.start<line&&line<=f.end).map(|f|f.end).max()
    }
    pub(crate) fn page_has_visible(&self,collapsed:&[usize],start:usize,count:usize)->bool{
        self.page_has_visible_with_size(collapsed,start,count,PAGE_SIZE)
    }
    pub(crate) fn page_has_visible_with_size(&self,collapsed:&[usize],start:usize,count:usize,size:usize)->bool{
        if start>=count||size==0{return false;}
        let end=start.saturating_add(size).min(count);
        let mut line=start+1;
        while line<=end{
            match self.covered_end(collapsed,line){
                Some(hidden)=>line=hidden.saturating_add(1),
                None=>return true,
            }
        }
        false
    }
    pub(crate) fn adjacent_page(&self,collapsed:&[usize],start:usize,count:usize,forward:bool)->Option<usize>{
        self.adjacent_page_with_size(collapsed,start,count,forward,PAGE_SIZE)
    }
    pub(crate) fn adjacent_page_with_size(&self,collapsed:&[usize],start:usize,count:usize,forward:bool,size:usize)->Option<usize>{
        if size==0{return None;}
        let mut page=start;
        loop {
            page=if forward{page.checked_add(size)?}else{page.checked_sub(size)?};
            if page>=count{return None;}
            if self.page_has_visible_with_size(collapsed,page,count,size){return Some(page);}
        }
    }
    pub(crate) fn hiding(&self, collapsed: &[usize], line: usize) -> bool {
        collapsed.iter().any(|&s| self.fold(s).is_some_and(|f| f.start < line && line <= f.end))
    }
    pub(crate) fn reveal(&self, collapsed: &mut Vec<usize>, line: usize) {
        collapsed.retain(|&s| !self.fold(s).is_some_and(|f| f.start < line && line <= f.end));
    }
    pub(crate) fn line(&self, number: usize, start: usize, value: &str, selection: Option<Selection>,
        matches: &[Range<usize>], collapsed: &[usize]) -> CodeLine {
        let end = start+value.len();
        let range = selection.map(Selection::range);
        let caret = selection.map(|s| s.head).filter(|&h| start <= h && h <= end)
            .map(|h| start + crate::unicode::floor(value, h-start));
        let mut cuts = vec![start, end];
        let first = self.tokens.partition_point(|t| t.bytes.end <= start);
        let tokens = &self.tokens[first..];
        for t in tokens.iter().take_while(|t| t.bytes.start < end) {
            cuts.extend([t.bytes.start.max(start), t.bytes.end.min(end)]);
        }
        if let Some(r) = &range { cuts.extend([r.start.clamp(start,end), r.end.clamp(start,end)]); }
        for r in matches { cuts.extend([r.start.clamp(start,end), r.end.clamp(start,end)]); }
        if let Some(h) = caret { cuts.push(h); }
        // Remove duplicate boundaries before grapheme lookup (selection,
        // matches and lexical tokens often share endpoints).
        cuts.sort_unstable();
        cuts.dedup();
        // Do not shape half of a grapheme in different toolkit spans.
        // Partial search/lexical boundaries remain exact in the model; the
        // visual cluster takes the conservative style covering its start.
        for cut in &mut cuts { *cut = start + crate::unicode::floor(value, *cut-start); }
        cuts.sort_unstable();
        cuts.dedup();
        let mut spans:Vec<CodeSpan> = Vec::new();
        let caret_span = || CodeSpan { text: "│".into(), kind: CodeKind::Plain, selected: false, matched: false, caret: true };
        let mut token_index = 0;
        let mut match_index = 0;
        for pair in cuts.windows(2) {
            let (a,b) = (pair[0],pair[1]);
            if caret == Some(a) { spans.push(caret_span()); }
            while tokens.get(token_index).is_some_and(|t| t.bytes.end <= a) { token_index += 1; }
            while matches.get(match_index).is_some_and(|r| r.end <= a) { match_index += 1; }
            let kind = tokens.get(token_index).filter(|t| t.bytes.start <= a && b <= t.bytes.end).map_or(CodeKind::Plain, |t| t.kind);
            let selected = range.as_ref().is_some_and(|r| r.start <= a && b <= r.end);
            let matched = matches.get(match_index).is_some_and(|r| r.start <= a && b <= r.end);
            if let Some(s) = value.get(a-start..b-start) {
                // A caret is a distinct fragment and never merged away.
                if let Some(last)=spans.last_mut().filter(|last|
                    !last.caret&&last.kind==kind&&last.selected==selected&&last.matched==matched){
                    last.text.push_str(s);
                }else{spans.push(CodeSpan{text:s.to_owned(),kind,selected,matched,caret:false});}
            }
        }
        if caret == Some(end) { spans.push(caret_span()); }
        CodeLine { number, spans, active: caret.is_some(), fold_end: self.fold(number).map(|f| f.end),
            collapsed: collapsed.contains(&number), lexical_limited: self.limited }
    }
}

fn raw_start(bytes: &[u8]) -> Option<(usize, usize)> {
    if bytes.first() != Some(&b'r') { return None; }
    let count = bytes[1..].iter().take_while(|&&b| b == b'#').count();
    (count <= 255 && bytes.get(1+count) == Some(&b'"')).then_some((2+count,count))
}
fn quoted_end(text: &str, at: usize, quote: char) -> Option<usize> {
    let mut escaped = false;
    for (i,c) in text[at+1..].char_indices() {
        if escaped { escaped = false; }
        else if c == '\\' { escaped = true; }
        else if c == quote { return Some(at+1+i+c.len_utf8()); }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prefixed_literals_and_raw_identifiers_do_not_create_false_folds(){
        let text="fn x() {\n let r#type = br#\"a\" } { b\"#;\n let z = cr#\"c\" { d\"#;\n let x = b'{' ; let y = c\"}\";\n}\n";
        let s=Syntax::build(text);
        assert!(!s.limited);
        assert_eq!(s.fold(1),Some(Fold{start:1,end:4}));
        let strings=s.tokens.iter().filter(|t|t.kind==CodeKind::String).map(|t|&text[t.bytes.clone()]).collect::<Vec<_>>();
        assert_eq!(strings,vec!["br#\"a\" } { b\"#","cr#\"c\" { d\"#","b'{'","c\"}\""]);
        assert!(!s.tokens.iter().any(|t|t.kind==CodeKind::Keyword&&&text[t.bytes.clone()]=="type"));
        assert!(Syntax::build("br#\"unterminated").limited);
    }
    #[test]
    fn numbers_include_fraction_exponent_and_suffix_without_eating_operators(){
        let text="0xff_u8 0b1010 0o17 1.25e-3f64 1..=2 3.field 4E+2 42usize 5.0";
        let s=Syntax::build(text);
        let numbers=s.tokens.iter().filter(|t|t.kind==CodeKind::Number).map(|t|&text[t.bytes.clone()]).collect::<Vec<_>>();
        assert_eq!(numbers,vec!["0xff_u8","0b1010","0o17","1.25e-3f64","1","2","3","4E+2","42usize","5.0"]);
        let line=s.line(1,0,text,None,&[],&[]);
        assert_eq!(line.spans.iter().map(|s|s.text.as_str()).collect::<String>(),text);
    }
    #[test]
    fn adjacent_same_style_fragments_merge_but_never_cross_caret_or_selection(){
        let text="abcd";
        let s=Syntax::build(text);
        let line=s.line(1,0,text,None,&[0..1,1..2,2..3,3..4],&[]);
        assert_eq!(line.spans.len(),1);
        assert_eq!(line.spans[0].text,text);
        assert!(line.spans[0].matched);
        let line=s.line(1,0,text,Some(Selection{anchor:1,head:3}),&[0..1,1..2,2..3,3..4],&[]);
        assert_eq!(line.spans.iter().filter(|s|!s.caret).map(|s|s.text.as_str()).collect::<String>(),text);
        assert_eq!(line.spans.iter().filter(|s|s.caret).count(),1);
        assert!(line.spans.iter().any(|s|s.selected&&s.matched&&s.text=="bc"));
    }
    #[test]
    fn lexical_ranges_preserve_text_and_ignore_braces_in_strings_and_comments() {
        let text = "fn main() {\n  let n = 42; /* { */\n  let x = r#\"}\"#;\n}\n";
        let s = Syntax::build(text);
        assert_eq!(s.fold(1), Some(Fold { start: 1, end: 3 }));
        let line = s.line(1, 0, "fn main() {", None, &[], &[]);
        assert_eq!(line.spans[0].kind, CodeKind::Keyword);
        assert_eq!(line.spans.iter().map(|s| s.text.as_str()).collect::<String>(), "fn main() {");
    }
    #[test]
    fn decoration_never_splits_a_grapheme_at_search_boundary() {
        let text = "e\u{301}x";
        let syntax = Syntax::build(text);
        let line = syntax.line(1, 0, text, Some(Selection::collapsed(1)), &[0..1], &[]);
        let spans = line.spans.iter().filter(|s| !s.caret).map(|s| s.text.as_str()).collect::<Vec<_>>();
        assert_eq!(spans.concat(), text);
        assert!(spans.iter().all(|s| *s != "e" && *s != "\u{301}"));
    }
    #[test]
    fn incomplete_or_excessive_lexical_state_is_safe() {
        assert!(Syntax::build("fn x() {\n x();\n").fold(1).is_none());
        assert!(Syntax::build("/* never closes").limited);
        assert!(Syntax::build(&"{".repeat(MAX_DEPTH+1)).limited);
    }
    #[test]
    fn unicode_selection_search_and_caret_share_byte_boundaries() {
        let text = "let 日本 = 2;";
        let s = Syntax::build(text);
        let line = s.line(1, 0, text, Some(Selection { anchor: 4, head: 10 }), &[4..10], &[]);
        assert!(line.spans.iter().any(|s| s.selected && s.matched && s.text == "日本"));
        assert!(line.spans.iter().any(|s| s.caret));
        assert_eq!(line.spans.iter().filter(|s| !s.caret).map(|s| s.text.as_str()).collect::<String>(), text);
    }
    #[test]
    fn wholly_hidden_pages_are_skipped_in_both_directions(){
        let text=format!("{{\n{}\n}}\nend", "x\n".repeat(350));
        let s=Syntax::build(&text);
        assert!(s.page_has_visible(&[1],0,354));
        assert!(!s.page_has_visible(&[1],100,354));
        assert!(!s.page_has_visible(&[1],200,354));
        assert!(s.page_has_visible(&[1],300,354));
        assert_eq!(s.adjacent_page(&[1],0,354,true),Some(300));
        assert_eq!(s.adjacent_page(&[1],300,354,false),Some(0));
        assert_eq!(s.adjacent_page(&[1],300,354,true),None);
    }
    #[test]
    fn nested_and_cross_page_folds_and_reveal() {
        let s = Syntax::build("{\n{\n x\n}\n}\n");
        assert!(s.hiding(&[1,2], 3));
        let mut collapsed = vec![1,2];
        s.reveal(&mut collapsed, 3);
        assert!(collapsed.is_empty());
        let cross = format!("{}{{\nx\n}}\n", "\n".repeat(PAGE_SIZE-1));
        let cross=Syntax::build(&cross);
        assert_eq!(cross.fold(PAGE_SIZE),Some(Fold{start:PAGE_SIZE,end:PAGE_SIZE+1}));
        assert!(cross.hiding(&[PAGE_SIZE],PAGE_SIZE+1));
        assert!(!cross.hiding(&[PAGE_SIZE],PAGE_SIZE+2));
    }
}
