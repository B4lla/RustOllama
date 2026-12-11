//! Deliberately bounded, non-executable Markdown subset for the UI laboratory.
//! Unsupported syntax is literal; incomplete fences and budget overruns use source view.
use crate::{invalid, Locale, Text, MAX_LINE_BYTES, ChatToken};
use std::io;

const MAX_LINES: usize = 128;
const MAX_SPANS: usize = 128;
const MAX_TABLE_COLUMNS: usize = 6;
const MAX_TABLE_ROWS: usize = 16;
const MAX_CELL_BYTES: usize = 160;
const MAX_INDENT:usize=12;
const MAX_QUOTE_DEPTH:usize=4;
const MAX_FENCE:usize=8;

/// The rendered code excerpt is an inert clipboard value, never a command.
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub struct ChatCodeToken{pub page:ChatToken,pub index:usize,pub block:usize}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ChatMode { #[default] Rendered, Source }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChatRole { User, Assistant }
impl ChatRole {
    pub fn label(self, locale: Locale) -> &'static str {
        locale.text(match self { Self::User => Text::ChatUser, Self::Assistant => Text::ChatAssistant })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InlineKind { Plain, Strong, Emphasis, Code }
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct InlineSpan { pub kind: InlineKind, pub text: String }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BlockKind { Paragraph, Heading(u8), Quote, Unordered, Ordered, Code, Blank, Task(bool), TableHeader, TableRow }
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Block {
    pub kind: BlockKind,
    pub language: Option<String>,
    pub spans: Vec<InlineSpan>,
    // Table cell spans live in the same budgeted vector. Ranges preserve
    // cell boundaries even when adjacent cells have identical styles.
    cells:Vec<TableCell>,
}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum CellAlign{Left,Center,Right}
#[derive(Debug,Clone,PartialEq,Eq,Hash)]
struct TableCell{align:CellAlign,spans:std::ops::Range<usize>}
impl Block {
    pub fn table_cells(&self)->impl Iterator<Item=(CellAlign,&[InlineSpan])>{
        self.cells.iter().filter_map(|cell|self.spans.get(cell.spans.clone()).map(|spans|(cell.align,spans)))
    }
    pub fn code_text(&self)->Option<&str>{
        if self.kind!=BlockKind::Code{return None;}
        match self.spans.as_slice(){
            [span] if span.kind==InlineKind::Code=>Some(span.text.as_str()),
            _=>None,
        }
    }
    pub fn is_table_row(&self) -> bool {
        matches!(self.kind, BlockKind::TableHeader | BlockKind::TableRow)
    }
    pub fn font_size(&self) -> f32 {
        match self.kind { BlockKind::Heading(1) => 21., BlockKind::Heading(2) => 18.,
            BlockKind::Heading(_) => 16., _ => 14. }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Markdown { Rendered(Vec<Block>), SourceOnly }
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ChatMessage {
    pub role: ChatRole,
    pub source: String,
    pub markdown: Markdown,
}

impl ChatMessage {
    pub(crate) fn new(role: ChatRole, source: &str) -> io::Result<Self> {
        if source.len() > MAX_LINE_BYTES { return Err(invalid("message exceeds byte budget")); }
        let normalized = source.replace("\r\n", "\n");
        if normalized.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\t')) {
            return Err(invalid("unsupported message control"));
        }
        let markdown = parse(&normalized).map_or(Markdown::SourceOnly, Markdown::Rendered);
        Ok(Self { role, source: source.to_owned(), markdown })
    }
}

fn push(spans: &mut Vec<InlineSpan>, kind: InlineKind, text: &str) {
    if text.is_empty() { return; }
    if let Some(last) = spans.last_mut().filter(|s| s.kind == kind) { last.text.push_str(text); }
    else { spans.push(InlineSpan { kind, text: text.to_owned() }); }
}

// No recursive/nested inline parsing. Escaped or complex link/HTML-like lines
// are retained literally, and backticks protect their contents from emphasis.
fn inline(line: &str, prefix: &str) -> Vec<InlineSpan> {
    let mut spans = Vec::new();
    push(&mut spans, InlineKind::Plain, prefix);
    if line.contains(['\\', '[', '<']) {
        push(&mut spans, InlineKind::Plain, line);
        return spans;
    }
    let mut rest = line;
    while let Some(at) = rest.find(['*', '`']) {
        push(&mut spans, InlineKind::Plain, &rest[..at]);
        rest = &rest[at..];
        let marker = rest.as_bytes()[0];
        let run = rest.bytes().take_while(|&b| b == marker).count();
        let kind = match (marker, run) {
            (b'*', 1) => Some(InlineKind::Emphasis),
            (b'*', 2) => Some(InlineKind::Strong),
            (b'`', 1) => Some(InlineKind::Code),
            _ => None,
        };
        let open = &rest[..run];
        let after = &rest[run..];
        let mut matched = false;
        if let Some(kind) = kind {
            if let Some(end) = after.find(char::from(marker)) {
                let body = &after[..end];
                let closing = after[end..].bytes().take_while(|&b| b == marker).count();
                if closing == run && !body.is_empty() && body.trim() == body
                    && (kind == InlineKind::Code || !body.contains('`')) {
                    push(&mut spans, kind, body);
                    rest = &after[end + closing..];
                    matched = true;
                }
            }
        }
        if !matched {
            push(&mut spans, InlineKind::Plain, open);
            rest = after;
        }
    }
    push(&mut spans, InlineKind::Plain, rest);
    spans
}

// A small explicit nesting grammar: up to 12 leading spaces for
// list/task items, and up to four successive quote markers. We preserve
// unsupported indentation literally instead of guessing an AST.
fn nested_line(line:&str)->Option<Block>{
    let indent=line.bytes().take_while(|&b|b==b' ').count();
    if indent>0&&indent<=MAX_INDENT&&indent%2==0{
        let body=&line[indent..];
        let block=flat_line(body);
        if matches!(block.kind,BlockKind::Unordered|BlockKind::Ordered|BlockKind::Task(_)){
            let mut spans=Vec::new();
            push(&mut spans,InlineKind::Plain,&line[..indent]);
            for span in block.spans{push(&mut spans,span.kind,&span.text);}
            return Some(Block{kind:block.kind,language:None,spans,cells:Vec::new()});
        }
    }
    let mut body=line;
    let mut depth=0;
    while let Some(rest)=body.strip_prefix("> "){
        depth+=1;body=rest;
        if depth>MAX_QUOTE_DEPTH{return None;}
    }
    if depth>1{
        return Some(Block{kind:BlockKind::Quote,language:None,spans:inline(body,&"│ ".repeat(depth)),cells:Vec::new()});
    }
    None
}
fn block_line(line:&str)->Block{
    if let Some(block)=nested_line(line){return block;}
    // An unsupported deep quote must not silently lose its first marker.
    let indent=line.bytes().take_while(|&b|b==b' ').count();
    let unsupported_list=indent>0&&matches!(flat_line(&line[indent..]).kind,
        BlockKind::Unordered|BlockKind::Ordered|BlockKind::Task(_));
    if line.starts_with("> > > > > ")||unsupported_list{
        return Block{kind:BlockKind::Paragraph,language:None,cells:Vec::new(),
            spans:vec![InlineSpan{kind:InlineKind::Plain,text:line.to_owned()}]};
    }
    flat_line(line)
}
fn flat_line(line: &str) -> Block {
    let hashes = line.bytes().take_while(|&b| b == b'#').count();
    let (kind, prefix, body) = if line.trim().is_empty() {
        (BlockKind::Blank, "", line)
    } else if (1..=6).contains(&hashes) && line[hashes..].starts_with(' ') {
        (BlockKind::Heading(hashes as u8), "", &line[hashes+1..])
    } else if let Some(body) = line.strip_prefix("> ") {
        (BlockKind::Quote, "│ ", body)
    } else if let Some(body) = line.strip_prefix("- [ ] ") {
        (BlockKind::Task(false), "☐ ", body)
    } else if let Some(body) = line.strip_prefix("- [x] ").or_else(|| line.strip_prefix("- [X] ")) {
        (BlockKind::Task(true), "☑ ", body)
    } else if let Some(body) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")).or_else(|| line.strip_prefix("+ ")) {
        (BlockKind::Unordered, "• ", body)
    } else if let Some((number, body)) = line.split_once(". ").filter(|(n,_)|
        !n.is_empty() && n.len() <= 9 && n.bytes().all(|b| b.is_ascii_digit())) {
        (BlockKind::Ordered, &line[..number.len()+2], body)
    } else { (BlockKind::Paragraph, "", line) };
    Block { kind, language: None, spans: inline(body, prefix),cells:Vec::new() }
}

// Intentionally small table grammar: outer pipes and bounded inert inline
// formatting. Escaped pipes, HTML, links and malformed widths remain fallback.
fn cells(line: &str) -> Option<Vec<&str>> {
    let body = line.trim().strip_prefix('|')?.strip_suffix('|')?;
    Some(body.split('|').map(str::trim).collect())
}
fn separator(line: &str) -> bool {
    cells(line).is_some_and(|parts| !parts.is_empty() && parts.iter().all(|cell| {
        let middle = cell.trim_matches(':');
        middle.len() >= 3 && middle.bytes().all(|b| b == b'-')
    }))
}
fn alignment(cell:&str)->Option<CellAlign>{
    let left=cell.starts_with(':');
    let right=cell.ends_with(':');
    let body=if left{cell.strip_prefix(':')?}else{cell};
    let body=if right{body.strip_suffix(':')?}else{body};
    if body.len()<3||!body.bytes().all(|b|b==b'-'){return None;}
    Some(match (left,right){
        (true,true)=>CellAlign::Center,
        (false,true)=>CellAlign::Right,
        _=>CellAlign::Left,
    })
}
fn table_row(line:&str,alignments:&[CellAlign],kind:BlockKind)->Option<Block>{
    let parts=cells(line)?;
    if parts.len()!=alignments.len()||parts.iter().any(|cell|
        cell.len()>MAX_CELL_BYTES||cell.contains(['\\','\t','<','['])){return None;}
    let mut spans=Vec::new();
    let mut cells=Vec::with_capacity(parts.len());
    for (part,&align) in parts.into_iter().zip(alignments){
        let start=spans.len();
        let mut cell=inline(part,"");
        if cell.is_empty(){cell.push(InlineSpan{kind:InlineKind::Plain,text:String::new()});}
        spans.extend(cell);
        if spans.len()>MAX_SPANS{return None;}
        cells.push(TableCell{align,spans:start..spans.len()});
    }
    Some(Block{kind,language:None,spans,cells})
}

// Fences use the same marker for open/close; shorter internal runs are
// literal code. No info-string attributes, links or execution.
fn fence(line:&str)->Option<(u8,usize,&str)>{
    let marker=*line.as_bytes().first()?;
    if !matches!(marker,b'`'|b'~'){return None;}
    let count=line.bytes().take_while(|&b|b==marker).count();
    (count>=3).then(||(marker,count,&line[count..]))
}
fn closes_fence(line:&str,marker:u8,count:usize)->bool{
    fence(line).is_some_and(|(m,n,rest)|m==marker&&n>=count&&n<=MAX_FENCE&&rest.trim().is_empty())
}
fn parse(source: &str) -> Option<Vec<Block>> {
    let mut blocks = Vec::new();
    let mut total_spans = 0;
    let mut lines = source.split('\n').peekable();
    if lines.clone().count() > MAX_LINES { return None; }
    while let Some(line) = lines.next() {
        if cells(line).is_some() && lines.peek().is_some_and(|next| separator(next)) {
            let divider = cells(lines.next()?)?;
            let columns=divider.len();
            if !(2..=MAX_TABLE_COLUMNS).contains(&columns){return None;}
            let alignments=divider.into_iter().map(alignment).collect::<Option<Vec<_>>>()?;
            let header=table_row(line,&alignments,BlockKind::TableHeader)?;
            total_spans += header.spans.len();
            if total_spans > MAX_SPANS { return None; }
            blocks.push(header);
            let mut rows = 0;
            while lines.peek().is_some_and(|next| cells(next).is_some()) {
                rows += 1;
                if rows > MAX_TABLE_ROWS { return None; }
                let row=table_row(lines.next()?,&alignments,BlockKind::TableRow)?;
                total_spans += row.spans.len();
                if total_spans > MAX_SPANS { return None; }
                blocks.push(row);
            }
            continue;
        }
        let block = if let Some((marker,count,info))=fence(line){
            let info=info.trim();
            if count>MAX_FENCE||info.len()>24||!info.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'_'|b'-'|b'+')){
                return None;
            }
            let mut code=Vec::new();
            while lines.peek().is_some_and(|s|!closes_fence(s,marker,count)){
                if let Some(s)=lines.next(){code.push(s);}
            }
            if !lines.next().is_some_and(|s|closes_fence(s,marker,count)){return None;}
            Block{kind:BlockKind::Code,language:(!info.is_empty()).then(||info.to_owned()),cells:Vec::new(),
                spans:vec![InlineSpan{kind:InlineKind::Code,text:code.join("\n")}]}
        }else{block_line(line)};
        total_spans += block.spans.len();
        if total_spans > MAX_SPANS { return None; }
        blocks.push(block);
    }
    Some(blocks)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rendered(source: &str) -> io::Result<Vec<Block>> {
        match ChatMessage::new(ChatRole::Assistant, source)?.markdown {
            Markdown::Rendered(blocks) => Ok(blocks),
            Markdown::SourceOnly => Err(invalid("unexpected fallback")),
        }
    }
    fn text(block: &Block) -> String { block.spans.iter().map(|s| s.text.as_str()).collect() }
    #[test]
    fn nested_list_and_quote_rendering_is_bounded_and_inert()->io::Result<()>{
        let source="- parent\n  - **child**\n    2. ordered\n      - [x] done\n> > 日本語\n> > > > > deep\n              - **literal**\n   - *odd*";
        let blocks=rendered(source)?;
        assert_eq!(text(&blocks[0]),"• parent");
        assert_eq!(text(&blocks[1]),"  • child");
        assert_eq!(blocks[1].kind,BlockKind::Unordered);
        assert!(blocks[1].spans.iter().any(|s|s.kind==InlineKind::Strong&&s.text=="child"));
        assert_eq!(text(&blocks[2]),"    2. ordered");
        assert_eq!(text(&blocks[3]),"      ☑ done");
        assert_eq!(text(&blocks[4]),"│ │ 日本語");
        assert_eq!(text(&blocks[5]),"> > > > > deep");
        assert_eq!(text(&blocks[6]),"              - **literal**");
        assert_eq!(text(&blocks[7]),"   - *odd*");
        Ok(())
    }
    #[test]
    fn fences_support_tildes_longer_runs_and_literal_inner_fences()->io::Result<()>{
        let source="~~~~ rust\n  x\n~~~\n```\n~~~~~  \nend";
        let blocks=rendered(source)?;
        assert_eq!(blocks[0].kind,BlockKind::Code);
        assert_eq!(blocks[0].language.as_deref(),Some("rust"));
        assert_eq!(blocks[0].code_text(),Some("  x\n~~~\n```"));
        assert_eq!(text(&blocks[1]),"end");
        let blocks=rendered("````text\n```\n````")?;
        assert_eq!(blocks[0].code_text(),Some("```"));
        for source in ["~~~~\nwrong\n~~~","~~~~~~~~~\nx\n~~~~~~~~~","~~~rust attrs\nx\n~~~"]{
            let msg=ChatMessage::new(ChatRole::Assistant,source)?;
            assert_eq!(msg.markdown,Markdown::SourceOnly);
            assert_eq!(msg.source,source);
        }
        Ok(())
    }
    #[test]
    fn headings_quotes_lists_blank_and_unicode() -> io::Result<()> {
        let blocks = rendered("# título\n\n> 日本語\n- uno\n2. dos\ntexto")?;
        assert_eq!(blocks.iter().map(|b| b.kind).collect::<Vec<_>>(), vec![
            BlockKind::Heading(1), BlockKind::Blank, BlockKind::Quote,
            BlockKind::Unordered, BlockKind::Ordered, BlockKind::Paragraph]);
        assert_eq!(text(&blocks[2]), "│ 日本語");
        assert_eq!(text(&blocks[3]), "• uno");
        assert_eq!(text(&blocks[4]), "2. dos");
        Ok(())
    }
    #[test]
    fn inline_styles_are_utf8_safe_and_code_is_literal() -> io::Result<()> {
        let blocks = rendered("á **fuerte** *日本語* `a*b` fin")?;
        assert_eq!(text(&blocks[0]), "á fuerte 日本語 a*b fin");
        assert!(blocks[0].spans.iter().any(|s| s.kind == InlineKind::Strong && s.text == "fuerte"));
        assert!(blocks[0].spans.iter().any(|s| s.kind == InlineKind::Emphasis && s.text == "日本語"));
        assert!(blocks[0].spans.iter().any(|s| s.kind == InlineKind::Code && s.text == "a*b"));
        Ok(())
    }
    #[test]
    fn fenced_code_preserves_indentation_and_language() -> io::Result<()> {
        let blocks = rendered("```rust\n  let x = **raw**;\n\n```\nend")?;
        assert_eq!(blocks[0].kind, BlockKind::Code);
        assert_eq!(blocks[0].language.as_deref(), Some("rust"));
        assert_eq!(text(&blocks[0]), "  let x = **raw**;\n");
        assert_eq!(text(&blocks[1]), "end");
        Ok(())
    }
    #[test]
    fn unsupported_markup_is_text_not_actions() -> io::Result<()> {
        let source = "<img src=x> **raw**\n[click](https://example.test) ![image](file:///x)\n\\*escaped*\n**unterminated\n***nested***";
        let blocks = rendered(source)?;
        assert_eq!(blocks.iter().map(text).collect::<Vec<_>>().join("\n"), source);
        Ok(())
    }
    #[test]
    fn source_is_preserved_on_fallback_and_crlf() -> io::Result<()> {
        for source in ["```rust\nlet a = 1;", &"x\n".repeat(MAX_LINES), &"**x** ".repeat(MAX_SPANS)] {
            let msg = ChatMessage::new(ChatRole::User, source)?;
            assert_eq!(msg.markdown, Markdown::SourceOnly);
            assert_eq!(msg.source, source);
        }
        let msg = ChatMessage::new(ChatRole::User, "a\r\nb")?;
        assert_eq!(msg.source, "a\r\nb");
        assert!(matches!(msg.markdown, Markdown::Rendered(_)));
        Ok(())
    }
    #[test]
    fn tables_preserve_columns_unicode_and_empty_cells() -> io::Result<()> {
        let blocks = rendered("| Name | Value |\n| --- | --- |\n| 日本語 | |\n| á | 2 |\n\nend")?;
        assert_eq!(blocks[0].kind, BlockKind::TableHeader);
        assert_eq!(blocks[1].kind, BlockKind::TableRow);
        assert_eq!(blocks[1].spans.len(), 2);
        assert_eq!(blocks[1].spans[0].text, "日本語");
        assert!(blocks[1].spans[1].text.is_empty());
        assert_eq!(blocks[2].spans[1].text, "2");
        assert_eq!(blocks[3].kind, BlockKind::Blank);
        assert_eq!(text(&blocks[4]), "end");
        Ok(())
    }
    #[test]
    fn table_alignment_and_inline_spans_keep_independent_cell_boundaries()->io::Result<()>{
        let source="| **Name** | Center | Number |\n| :--- | :---: | ---: |\n| a **b** | *日本語* | `42` |\n| | same | same |";
        let blocks=rendered(source)?;
        let header=blocks[0].table_cells().collect::<Vec<_>>();
        let row=blocks[1].table_cells().collect::<Vec<_>>();
        let last=blocks[2].table_cells().collect::<Vec<_>>();
        assert_eq!(header.iter().map(|(a,_)|*a).collect::<Vec<_>>(),vec![CellAlign::Left,CellAlign::Center,CellAlign::Right]);
        assert_eq!(header[0].1[0].kind,InlineKind::Strong);
        assert_eq!(row[0].1.iter().map(|s|s.text.as_str()).collect::<String>(),"a b");
        assert_eq!(row[0].1[1].kind,InlineKind::Strong);
        assert_eq!(row[1].1[0].kind,InlineKind::Emphasis);
        assert_eq!(row[2].1[0].kind,InlineKind::Code);
        assert_eq!(last[0].1[0].text,"");
        assert_eq!(last[1].1[0].text,"same");
        assert_eq!(last[2].1[0].text,"same");
        assert_eq!(last[1].0,CellAlign::Center);
        assert_eq!(last[2].0,CellAlign::Right);
        Ok(())
    }
    #[test]
    fn table_formatting_consumes_the_global_span_budget_and_preserves_source()->io::Result<()>{
        let body=format!("| {} | {} |", "**x** ".repeat(20),"*y* ".repeat(20));
        let source=format!("| A | B |\n| --- | --- |\n{body}\n{body}\n{body}");
        let msg=ChatMessage::new(ChatRole::Assistant,&source)?;
        assert_eq!(msg.markdown,Markdown::SourceOnly);
        assert_eq!(msg.source,source);
        Ok(())
    }
    #[test]
    fn unsupported_tables_preserve_original_instead_of_losing_cells() -> io::Result<()> {
        let long = format!("| A | B |\n| --- | --- |\n| {} | b |", "x".repeat(MAX_CELL_BYTES+1));
        let many = format!("| A | B |\n| --- | --- |\n{}", "| a | b |\n".repeat(MAX_TABLE_ROWS+1));
        for source in ["| A | B |\n| --- | --- |\n| a |",
            "| A | B |\n| ::--- | ---: |\n| a | b |",
            "| A | B |\n| --- | --- |\n| a\\|b | c |",
            "| A | B |\n| --- | --- |\n| [a](https://example.test) | b |", &long, &many] {
            let msg = ChatMessage::new(ChatRole::Assistant, source)?;
            assert_eq!(msg.markdown, Markdown::SourceOnly);
            assert_eq!(msg.source, source);
        }
        Ok(())
    }
    #[test]
    fn task_lists_are_read_only_and_fences_remain_literal() -> io::Result<()> {
        let blocks = rendered("- [ ] pending\n- [X] done\n- [x] **done**\n\u{60}\u{60}\u{60}text\n- [ ] raw\n\u{60}\u{60}\u{60}")?;
        assert_eq!(blocks[0].kind, BlockKind::Task(false));
        assert_eq!(text(&blocks[0]), "☐ pending");
        assert_eq!(blocks[1].kind, BlockKind::Task(true));
        assert_eq!(text(&blocks[2]), "☑ done");
        assert_eq!(blocks[3].kind, BlockKind::Code);
        assert_eq!(text(&blocks[3]), "- [ ] raw");
        Ok(())
    }
    #[test]
    fn message_controls_and_byte_overflow_are_rejected() {
        for source in ["a\u{0000}b", "\x1b[2J", "a\rb"] {
            assert!(ChatMessage::new(ChatRole::User, source).is_err());
        }
        assert!(ChatMessage::new(ChatRole::User, &"x".repeat(MAX_LINE_BYTES+1)).is_err());
    }
}
