//! F09 opt-in structural analysis. Only trusted, already approved UTF-8
//! snapshots enter the parser. No filesystem discovery, execution, or LSP.
use crate::retrieval::{Admission, Label, SourceRef, Target, content_hash};
use crate::{Hash, Scope};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};
use tree_sitter::{Node, Parser};

pub const CONTRACT_VERSION: u16 = 1;
const MAX_INPUT: usize = 4 * 1024 * 1024;
const MAX_NODES: usize = 1_000_000;
const MAX_SYMBOLS: usize = 16_384;
const MAX_FILES: usize = 4096;
const MAX_TOTAL_SYMBOLS: usize = 65_536;
const MAX_NAME: usize = 256;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Denied,
    Stale,
    Capacity,
    Cancelled,
    Unsupported,
    Parse,
    Missing,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Rust,
    Python,
    JavaScript,
    TypeScript,
    Tsx,
}
impl Language {
    pub fn from_label(label: &Label) -> Result<Self, Error> {
        let ext = label
            .as_str()
            .rsplit_once('.')
            .map(|(_, e)| e.to_ascii_lowercase());
        match ext.as_deref() {
            Some("rs") => Ok(Self::Rust),
            Some("py" | "pyi") => Ok(Self::Python),
            Some("js" | "jsx" | "mjs" | "cjs") => Ok(Self::JavaScript),
            Some("ts" | "mts" | "cts") => Ok(Self::TypeScript),
            Some("tsx") => Ok(Self::Tsx),
            _ => Err(Error::Unsupported),
        }
    }
    fn grammar(self) -> tree_sitter::Language {
        match self {
            Self::Rust => tree_sitter_rust::LANGUAGE.into(),
            Self::Python => tree_sitter_python::LANGUAGE.into(),
            Self::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
            Self::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Self::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
        }
    }
}
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub input_bytes: usize,
    pub nodes: usize,
    pub symbols: usize,
}
impl Limits {
    fn valid(self) -> bool {
        (1..=MAX_INPUT).contains(&self.input_bytes)
            && (1..=MAX_NODES).contains(&self.nodes)
            && (1..=MAX_SYMBOLS).contains(&self.symbols)
    }
}
pub struct Grant<'a> {
    pub scope: &'a Scope,
    pub source: &'a SourceRef,
    pub admission: Admission,
}
fn authorize(scope: &Scope, source: &SourceRef, g: &Grant<'_>) -> Result<(), Error> {
    if scope != g.scope || g.admission != Admission::ApprovedLocalText {
        return Err(Error::Denied);
    }
    if source != g.source {
        return Err(Error::Stale);
    }
    Ok(())
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Function,
    Method,
    Class,
    Struct,
    Enum,
    Trait,
    Interface,
    Type,
    Module,
    Constant,
    Variable,
}
/// Syntactic declaration only; not semantic resolution or type inference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    name: String,
    kind: Kind,
    bytes: Range<usize>,
    name_bytes: Range<usize>,
    lines: (usize, usize),
    columns: (usize, usize),
    hash: Hash,
}
impl Symbol {
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn kind(&self) -> Kind {
        self.kind
    }
    pub fn bytes(&self) -> Range<usize> {
        self.bytes.clone()
    }
    pub fn name_bytes(&self) -> Range<usize> {
        self.name_bytes.clone()
    }
    pub fn lines(&self) -> (usize, usize) {
        self.lines
    }
    /// One-based UTF-8 byte column; end is exclusive.
    pub fn columns(&self) -> (usize, usize) {
        self.columns
    }
}
/// Stores metadata, not source text or parser tree. No cross-file inference.
pub struct Analysis {
    scope: Scope,
    source: SourceRef,
    language: Language,
    partial: bool,
    symbols: Vec<Symbol>,
}
impl Analysis {
    pub fn source(&self, g: &Grant<'_>) -> Result<&SourceRef, Error> {
        authorize(&self.scope, &self.source, g)?;
        Ok(&self.source)
    }
    pub fn language(&self) -> Language {
        self.language
    }
    pub fn partial(&self) -> bool {
        self.partial
    }
    pub fn symbols(&self, g: &Grant<'_>) -> Result<&[Symbol], Error> {
        self.source(g)?;
        Ok(&self.symbols)
    }
}
fn classify(language: Language, node: Node<'_>) -> Option<Kind> {
    use Kind::*;
    match language {
        Language::Rust => match node.kind() {
            "function_item" | "function_signature_item" => Some(
                if node
                    .parent()
                    .and_then(|p| p.parent())
                    .is_some_and(|p| matches!(p.kind(), "impl_item" | "trait_item"))
                {
                    Method
                } else {
                    Function
                },
            ),
            "struct_item" | "union_item" => Some(Struct),
            "enum_item" => Some(Enum),
            "trait_item" => Some(Trait),
            "type_item" => Some(Type),
            "mod_item" => Some(Module),
            "const_item" | "static_item" => Some(Constant),
            _ => None,
        },
        Language::Python => match node.kind() {
            "function_definition" => Some(
                if node
                    .parent()
                    .and_then(|p| p.parent())
                    .is_some_and(|p| p.kind() == "class_definition")
                {
                    Method
                } else {
                    Function
                },
            ),
            "class_definition" => Some(Class),
            _ => None,
        },
        Language::JavaScript | Language::TypeScript | Language::Tsx => match node.kind() {
            "function_declaration" | "generator_function_declaration" | "function_signature" => {
                Some(Function)
            }
            "method_definition" | "method_signature" => Some(Method),
            "class_declaration" | "abstract_class_declaration" => Some(Class),
            "interface_declaration" => Some(Interface),
            "type_alias_declaration" => Some(Type),
            "enum_declaration" => Some(Enum),
            "internal_module" => Some(Module),
            "variable_declarator" => Some(
                if node.child_by_field_name("value").is_some_and(|v| {
                    matches!(
                        v.kind(),
                        "arrow_function" | "function_expression" | "generator_function"
                    )
                }) {
                    Function
                } else {
                    Variable
                },
            ),
            _ => None,
        },
    }
}
fn symbol(language: Language, node: Node<'_>, text: &str) -> Result<Option<Symbol>, Error> {
    let Some(kind) = classify(language, node) else {
        return Ok(None);
    };
    if node.has_error() {
        return Ok(None);
    }
    let Some(name) = node.child_by_field_name("name") else {
        return Ok(None);
    };
    // Skip destructuring/computed names; don't invent a symbol identity.
    if !matches!(
        name.kind(),
        "identifier"
            | "type_identifier"
            | "property_identifier"
            | "private_property_identifier"
            | "field_identifier"
    ) {
        return Ok(None);
    }
    let name_bytes = name.byte_range();
    let bytes = node.byte_range();
    let value = text.get(name_bytes.clone()).ok_or(Error::Parse)?;
    if value.is_empty() || value.len() > MAX_NAME || value.chars().any(char::is_control) {
        return Ok(None);
    }
    if name_bytes.start < bytes.start || name_bytes.end > bytes.end {
        return Err(Error::Parse);
    }
    let body = text.get(bytes.clone()).ok_or(Error::Parse)?;
    if body.is_empty() {
        return Ok(None);
    }
    let first = node.start_position();
    let last = node.end_position();
    // Tree-sitter end point is exclusive, including on the next LF row.
    let (last_line, last_col) = if last.column == 0 && last.row > first.row {
        let prefix = text.get(..bytes.end).ok_or(Error::Parse)?;
        let line = prefix
            .strip_suffix('\n')
            .ok_or(Error::Parse)?
            .rsplit('\n')
            .next()
            .ok_or(Error::Parse)?;
        (last.row, line.len() + 2)
    } else {
        (last.row + 1, last.column + 1)
    };
    Ok(Some(Symbol {
        name: value.to_owned(),
        kind,
        bytes,
        name_bytes,
        lines: (first.row + 1, last_line),
        columns: (first.column + 1, last_col),
        hash: content_hash(body.as_bytes()),
    }))
}
/// Full parse of one changed file, not incremental edit-tree reuse. Walk
/// cursor without recursion or a width-sized pending stack. Syntax errors
/// are explicitly partial; damaged declarations are not advertised.
pub fn analyze(
    scope: &Scope,
    source: &SourceRef,
    g: &Grant<'_>,
    text: &str,
    limits: Limits,
    mut cancelled: impl FnMut() -> bool,
) -> Result<Analysis, Error> {
    authorize(scope, source, g)?;
    if !limits.valid() {
        return Err(Error::Invalid);
    }
    if text.len() > limits.input_bytes {
        return Err(Error::Capacity);
    }
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(Error::Invalid);
    }
    if content_hash(text.as_bytes()) != source.hash {
        return Err(Error::Stale);
    }
    if cancelled() {
        return Err(Error::Cancelled);
    }
    let language = Language::from_label(&source.label)?;
    let mut parser = Parser::new();
    parser
        .set_language(&language.grammar())
        .map_err(|_| Error::Unsupported)?;
    // Input callback bounds cancellation latency at input reads, but not
    // inside a native parse computation. Never treat a cancelled tree as valid.
    let mut interrupted = false;
    let tree = parser.parse_with_options(
        &mut |offset, _| {
            if cancelled() {
                interrupted = true;
                return &[][..];
            }
            let bytes = text.as_bytes();
            bytes
                .get(offset..)
                .map_or(&[][..], |b| &b[..b.len().min(4096)])
        },
        None,
        None,
    );
    if interrupted || cancelled() {
        return Err(Error::Cancelled);
    }
    let tree = tree.ok_or(Error::Parse)?;
    let root = tree.root_node();
    let partial = root.has_error();
    let mut cursor = root.walk();
    let mut visited = 0usize;
    let mut symbols = Vec::new();
    loop {
        visited += 1;
        if visited > limits.nodes {
            return Err(Error::Capacity);
        }
        if visited % 128 == 0 && cancelled() {
            return Err(Error::Cancelled);
        }
        if let Some(s) = symbol(language, cursor.node(), text)? {
            if symbols.len() >= limits.symbols {
                return Err(Error::Capacity);
            }
            symbols.push(s);
        }
        if cursor.goto_first_child() {
            continue;
        }
        loop {
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                if cancelled() {
                    return Err(Error::Cancelled);
                }
                symbols.sort_by(|a, b| {
                    a.bytes
                        .start
                        .cmp(&b.bytes.start)
                        .then_with(|| b.bytes.end.cmp(&a.bytes.end))
                        .then_with(|| a.name.cmp(&b.name))
                });
                return Ok(Analysis {
                    scope: scope.clone(),
                    source: source.clone(),
                    language,
                    partial,
                    symbols,
                });
            }
        }
    }
}
#[derive(Debug, Clone, Copy)]
pub struct CatalogLimits {
    pub files: usize,
    pub symbols: usize,
}
pub struct Catalog {
    scope: Scope,
    revision: u64,
    limits: CatalogLimits,
    count: usize,
    files: BTreeMap<Label, Analysis>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Match {
    Exact,
    Prefix,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    source: SourceRef,
    symbol: Symbol,
    partial: bool,
}
impl Hit {
    pub fn source(&self) -> &SourceRef {
        &self.source
    }
    pub fn symbol(&self) -> &Symbol {
        &self.symbol
    }
    pub fn partial(&self) -> bool {
        self.partial
    }
    /// Bridge to line-based retrieval (may include adjacent whole chunks).
    pub fn target(&self) -> Target {
        Target::Lines {
            source: self.source.clone(),
            first: self.symbol.lines.0,
            last: self.symbol.lines.1,
        }
    }
}
#[derive(Debug)]
pub struct Selection {
    scope: Scope,
    revision: u64,
    hits: Vec<Hit>,
    bytes: usize,
    omitted: usize,
}
impl Selection {
    pub fn hits(&self) -> &[Hit] {
        &self.hits
    }
    pub fn bytes(&self) -> usize {
        self.bytes
    }
    pub fn omitted(&self) -> usize {
        self.omitted
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
}
impl Catalog {
    pub fn new(scope: Scope, limits: CatalogLimits) -> Result<Self, Error> {
        if !(1..=MAX_FILES).contains(&limits.files)
            || !(1..=MAX_TOTAL_SYMBOLS).contains(&limits.symbols)
        {
            return Err(Error::Invalid);
        }
        Ok(Self {
            scope,
            revision: 0,
            limits,
            count: 0,
            files: BTreeMap::new(),
        })
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    fn check(&self, scope: &Scope, revision: u64) -> Result<(), Error> {
        if scope != &self.scope {
            return Err(Error::Denied);
        }
        if revision != self.revision {
            return Err(Error::Stale);
        }
        Ok(())
    }
    /// Exact prior reference for replacement. Unchanged files are not parsed
    /// here; caller uses reconcile plan to decide which snapshots to analyze.
    pub fn replace(
        &mut self,
        scope: &Scope,
        expected: u64,
        previous: Option<&SourceRef>,
        g: &Grant<'_>,
        analysis: Analysis,
    ) -> Result<u64, Error> {
        self.check(scope, expected)?;
        authorize(scope, &analysis.source, g)?;
        if analysis.scope != *scope {
            return Err(Error::Denied);
        }
        let old = self.files.get(&analysis.source.label);
        if old.map(|a| &a.source) != previous {
            return Err(Error::Stale);
        }
        let next_count = self.count - old.map_or(0, |a| a.symbols.len()) + analysis.symbols.len();
        if next_count > self.limits.symbols
            || (old.is_none() && self.files.len() >= self.limits.files)
        {
            return Err(Error::Capacity);
        }
        if old.is_some_and(|a| {
            a.source == analysis.source
                && a.symbols == analysis.symbols
                && a.partial == analysis.partial
        }) {
            return Ok(expected);
        }
        let next = expected.checked_add(1).ok_or(Error::Capacity)?;
        self.files.insert(analysis.source.label.clone(), analysis);
        self.count = next_count;
        self.revision = next;
        Ok(next)
    }
    pub fn withdraw(
        &mut self,
        scope: &Scope,
        expected: u64,
        refs: &[SourceRef],
    ) -> Result<u64, Error> {
        self.check(scope, expected)?;
        if refs.is_empty() || refs.len() > self.limits.files {
            return Err(Error::Invalid);
        }
        let mut labels = BTreeSet::new();
        for r in refs {
            if !labels.insert(&r.label) {
                return Err(Error::Invalid);
            }
            if self.files.get(&r.label).map(|a| &a.source) != Some(r) {
                return Err(Error::Stale);
            }
        }
        let next = expected.checked_add(1).ok_or(Error::Capacity)?;
        for label in labels {
            if let Some(a) = self.files.remove(label) {
                self.count -= a.symbols.len();
            }
        }
        self.revision = next;
        Ok(next)
    }
    /// Trusted host inventory for reconciliation, not a model search API.
    pub fn inventory(&self, scope: &Scope, expected: u64) -> Result<Vec<SourceRef>, Error> {
        self.check(scope, expected)?;
        Ok(self.files.values().map(|a| a.source.clone()).collect())
    }
    pub fn search(
        &self,
        scope: &Scope,
        expected: u64,
        allowed: &[Grant<'_>],
        query: &str,
        mode: Match,
        max_hits: usize,
        max_bytes: usize,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<Selection, Error> {
        self.check(scope, expected)?;
        if query.is_empty()
            || query.len() > MAX_NAME
            || query.chars().any(char::is_control)
            || max_hits == 0
            || max_hits > self.limits.symbols
            || max_bytes == 0
            || max_bytes > 16 * 1024 * 1024
        {
            return Err(Error::Invalid);
        }
        if allowed.len() > self.limits.files {
            return Err(Error::Capacity);
        }
        let mut refs = BTreeMap::new();
        for g in allowed {
            authorize(scope, g.source, g)?;
            if self.files.get(&g.source.label).map(|a| &a.source) != Some(g.source) {
                return Err(Error::Stale);
            }
            if refs.insert(&g.source.label, g.source).is_some() {
                return Err(Error::Invalid);
            }
        }
        let mut result = Selection {
            scope: scope.clone(),
            revision: expected,
            hits: Vec::new(),
            bytes: 0,
            omitted: 0,
        };
        if cancelled() {
            return Err(Error::Cancelled);
        }
        for label in refs.keys() {
            let file = self.files.get(*label).ok_or(Error::Stale)?;
            for s in &file.symbols {
                if cancelled() {
                    return Err(Error::Cancelled);
                }
                if !match mode {
                    Match::Exact => s.name == query,
                    Match::Prefix => s.name.starts_with(query),
                } {
                    continue;
                }
                let len = s.bytes.len();
                if result.hits.len() >= max_hits || len > max_bytes - result.bytes {
                    result.omitted += 1;
                    continue;
                }
                result.bytes += len;
                result.hits.push(Hit {
                    source: file.source.clone(),
                    symbol: s.clone(),
                    partial: file.partial,
                });
            }
        }
        Ok(result)
    }
    /// Revalidate exact source/hash/revision and grant before exposing text.
    /// No implicit truncation. Caller obtains current authoritative bytes.
    pub fn materialize<'a>(
        &self,
        scope: &Scope,
        g: &Grant<'_>,
        selection: &Selection,
        hit_index: usize,
        current: &'a str,
        max_bytes: usize,
    ) -> Result<&'a str, Error> {
        self.check(scope, selection.revision)?;
        if &selection.scope != scope {
            return Err(Error::Denied);
        }
        let hit = selection.hits.get(hit_index).ok_or(Error::Missing)?;
        authorize(scope, &hit.source, g)?;
        if max_bytes == 0 || hit.symbol.bytes.len() > max_bytes || current.len() > MAX_INPUT {
            return Err(Error::Capacity);
        }
        let file = self.files.get(&hit.source.label).ok_or(Error::Stale)?;
        if file.source != hit.source
            || !file.symbols.contains(&hit.symbol)
            || content_hash(current.as_bytes()) != hit.source.hash
        {
            return Err(Error::Stale);
        }
        let text = current.get(hit.symbol.bytes.clone()).ok_or(Error::Parse)?;
        if content_hash(text.as_bytes()) != hit.symbol.hash {
            return Err(Error::Stale);
        }
        Ok(text)
    }
}
