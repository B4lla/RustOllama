//! F09 rebuildable persistent search index for one trusted local scope.
//! Caller supplies a dedicated private SQLite connection and fresh grants.
//! Not CAS, an authenticated authority, encrypted storage or secure erasure.
use crate::retrieval::{
    self, Admission, Chunking, Label, Limits, QueryBudget, SourceRef, content_hash,
};
use crate::{Hash, Scope};
use sha2::{Digest, Sha256};
use sqlx::{Connection, Sqlite, SqliteConnection, Transaction};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

pub const CONTRACT_VERSION: u16 = 3;
const SCHEMA: &str = include_str!("fts_schema.sql");
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Denied,
    Stale,
    Capacity,
    Cancelled,
    Sql,
    Integrity,
    Unsupported,
    Retrieval(retrieval::Error),
}
impl From<sqlx::Error> for Error {
    fn from(_: sqlx::Error) -> Self {
        Self::Sql
    }
}
type Result<T> = std::result::Result<T, Error>;
type Tx<'a> = Transaction<'a, Sqlite>;
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reference {
    pub indexed: SourceRef,
    pub original: SourceRef,
    /// Host-defined exact version/method/location binding for a derivative.
    pub provenance: Hash,
}
impl Reference {
    pub fn direct(source: SourceRef) -> Self {
        Self {
            original: source.clone(),
            indexed: source,
            provenance: [0; 32],
        }
    }
    pub fn document(d: &crate::document_attachments::Derivative) -> Self {
        Self {
            indexed: d.reference.clone(),
            original: d.original.clone(),
            provenance: crate::attachment_context::document_provenance(d),
        }
    }
    pub fn text(l: &crate::text_attachments::Lineage) -> Self {
        Self {
            indexed: l.derivative.clone(),
            original: l.original.clone(),
            provenance: crate::attachment_context::text_provenance(l),
        }
    }
    fn valid(&self) -> bool {
        self.provenance != [0; 32] || self.original == self.indexed
    }
}
/// Host must authenticate both the original and the indexed derivative, not
/// derive permission from this reference. No serialized capability token.
pub struct Grant<'a> {
    pub scope: &'a Scope,
    pub reference: &'a Reference,
    pub admission: Admission,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    reference: Reference,
    bytes: Range<usize>,
    lines: (usize, usize),
    columns: (usize, usize),
    hash: Hash,
}
impl Hit {
    pub fn reference(&self) -> &Reference {
        &self.reference
    }
    pub fn bytes(&self) -> Range<usize> {
        self.bytes.clone()
    }
    pub fn lines(&self) -> (usize, usize) {
        self.lines
    }
    pub fn columns(&self) -> (usize, usize) {
        self.columns
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ordering {
    Bm25FullCorpus,
    StableAuthorizedSubset,
}
#[derive(Debug)]
pub struct Selection {
    scope: Scope,
    binding: Hash,
    revision: u64,
    hits: Vec<Hit>,
    bytes: usize,
    omitted: usize,
    ordering: Ordering,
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
    pub fn ordering(&self) -> Ordering {
        self.ordering
    }
}
/// Private, parser-produced metadata. SQL-only builds can reopen and read it
/// without loading the grammars. Grammar IDs record candidate versions.
struct SyntaxData {
    grammar: &'static str,
    partial: bool,
    symbols: Vec<StoredSymbol>,
}
struct StoredSymbol {
    name: String,
    kind: &'static str,
    bytes: Range<usize>,
    lines: (usize, usize),
    columns: (usize, usize),
    hash: Hash,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolHit {
    hit: Hit,
    name: String,
    kind: String,
    grammar: String,
    partial: bool,
}
impl SymbolHit {
    pub fn hit(&self) -> &Hit {
        &self.hit
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn kind(&self) -> &str {
        &self.kind
    }
    pub fn grammar(&self) -> &str {
        &self.grammar
    }
    pub fn partial(&self) -> bool {
        self.partial
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymbolMatch {
    Exact,
    Prefix,
}
#[derive(Debug)]
pub struct SymbolSelection {
    scope: Scope,
    binding: Hash,
    revision: u64,
    hits: Vec<SymbolHit>,
    bytes: usize,
    omitted: usize,
}
impl SymbolSelection {
    pub fn hits(&self) -> &[SymbolHit] {
        &self.hits
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn bytes(&self) -> usize {
        self.bytes
    }
    pub fn omitted(&self) -> usize {
        self.omitted
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CombinedHit {
    Symbol(usize),
    Text(usize),
}
#[derive(Debug)]
pub struct CombinedSelection {
    symbols: SymbolSelection,
    text: Selection,
    order: Vec<CombinedHit>,
    bytes: usize,
    omitted: usize,
    redundant: usize,
}
impl CombinedSelection {
    pub fn order(&self) -> &[CombinedHit] {
        &self.order
    }
    pub fn symbol(&self, i: usize) -> Option<&SymbolHit> {
        if self.order.contains(&CombinedHit::Symbol(i)) {
            self.symbols.hits.get(i)
        } else {
            None
        }
    }
    pub fn text(&self, i: usize) -> Option<&Hit> {
        if self.order.contains(&CombinedHit::Text(i)) {
            self.text.hits.get(i)
        } else {
            None
        }
    }
    pub fn bytes(&self) -> usize {
        self.bytes
    }
    pub fn omitted(&self) -> usize {
        self.omitted
    }
    pub fn redundant(&self) -> usize {
        self.redundant
    }
    pub fn revision(&self) -> u64 {
        self.text.revision
    }
}
#[cfg(feature = "embedding-lab")]
mod embeddings;
#[cfg(feature = "embedding-lab")]
pub use embeddings::{Candidate, HybridHit, HybridSelection, Missing, SemanticSelection, Write};
mod attachments;
mod reconcile;
pub use attachments::AttachmentError;
pub use reconcile::{Applied, IndexMode, Scan, Snapshot};
pub struct IndexDb {
    conn: SqliteConnection,
    scope: Scope,
    limits: Limits,
    binding: Hash,
}
fn field(h: &mut Sha256, b: &[u8]) {
    h.update((b.len() as u64).to_le_bytes());
    h.update(b);
}
fn binding(scope: &Scope, l: Limits) -> Hash {
    let mut h = Sha256::new();
    field(&mut h, b"f09-fts5-v3");
    for id in [
        scope.owner.as_str(),
        scope.workspace.as_str(),
        scope.project.as_ref().map_or("", |p| p.as_str()),
        scope.conversation.as_str(),
    ] {
        field(&mut h, id.as_bytes());
    }
    for n in [
        l.source_bytes,
        l.index_bytes,
        l.chunk_bytes,
        l.chunk_lines,
        l.sources,
        l.chunks,
    ] {
        h.update((n as u64).to_le_bytes());
    }
    h.finalize().into()
}
fn num(n: usize) -> Result<i64> {
    i64::try_from(n).map_err(|_| Error::Capacity)
}
fn size(n: i64) -> Result<usize> {
    usize::try_from(n).map_err(|_| Error::Integrity)
}
fn hash(v: Vec<u8>) -> Result<Hash> {
    v.try_into().map_err(|_| Error::Integrity)
}
fn mode(c: Chunking) -> i64 {
    match c {
        Chunking::WholeLines => 0,
        Chunking::SplitLongLines => 1,
    }
}
fn grant(scope: &Scope, g: &Grant<'_>) -> Result<()> {
    if scope != g.scope || g.admission != Admission::ApprovedLocalText {
        return Err(Error::Denied);
    }
    if !g.reference.valid() {
        return Err(Error::Invalid);
    }
    Ok(())
}
async fn revision(tx: &mut Tx<'_>, binding: Hash) -> Result<u64> {
    let row: Option<(i64, Vec<u8>, i64)> =
        sqlx::query_as("SELECT version,binding,revision FROM f09_meta WHERE id=1")
            .fetch_optional(&mut **tx)
            .await?;
    let (version, b, r) = row.ok_or(Error::Integrity)?;
    if version != 3 {
        return Err(Error::Unsupported);
    }
    if hash(b)? != binding {
        return Err(Error::Denied);
    }
    u64::try_from(r).map_err(|_| Error::Integrity)
}
async fn expect_revision(tx: &mut Tx<'_>, binding: Hash, expected: u64) -> Result<()> {
    if revision(tx, binding).await? != expected {
        return Err(Error::Stale);
    }
    Ok(())
}
async fn bump(tx: &mut Tx<'_>, old: u64) -> Result<u64> {
    let next = old.checked_add(1).ok_or(Error::Capacity)?;
    let result = sqlx::query("UPDATE f09_meta SET revision=? WHERE id=1 AND revision=?")
        .bind(i64::try_from(next).map_err(|_| Error::Capacity)?)
        .bind(i64::try_from(old).map_err(|_| Error::Capacity)?)
        .execute(&mut **tx)
        .await?;
    if result.rows_affected() != 1 {
        return Err(Error::Stale);
    }
    Ok(next)
}
type SourceRow = (String, Vec<u8>, String, Vec<u8>, Vec<u8>, i64, i64);
fn decode(row: SourceRow) -> Result<(Reference, usize, i64)> {
    let (label, h, orig, oh, p, b, m) = row;
    let r = Reference {
        indexed: SourceRef {
            label: Label::parse(&label).map_err(|_| Error::Integrity)?,
            hash: hash(h)?,
        },
        original: SourceRef {
            label: Label::parse(&orig).map_err(|_| Error::Integrity)?,
            hash: hash(oh)?,
        },
        provenance: hash(p)?,
    };
    if !r.valid() || !matches!(m, 0 | 1) {
        return Err(Error::Integrity);
    }
    Ok((r, size(b)?, m))
}
async fn get(tx: &mut Tx<'_>, label: &Label) -> Result<Option<(Reference, usize, i64)>> {
    sqlx::query_as::<_,SourceRow>("SELECT label,hash,original_label,original_hash,provenance,bytes,chunking FROM f09_source WHERE label=?")
        .bind(label.as_str()).fetch_optional(&mut **tx).await?.map(decode).transpose()
}
async fn erase(tx: &mut Tx<'_>, label: &Label) -> Result<()> {
    sqlx::query(
        "DELETE FROM f09_embedding WHERE chunk_id IN (SELECT id FROM f09_chunk WHERE label=?)",
    )
    .bind(label.as_str())
    .execute(&mut **tx)
    .await?;
    sqlx::query("DELETE FROM f09_symbol WHERE label=?")
        .bind(label.as_str())
        .execute(&mut **tx)
        .await?;
    sqlx::query("DELETE FROM f09_syntax WHERE label=?")
        .bind(label.as_str())
        .execute(&mut **tx)
        .await?;
    sqlx::query("DELETE FROM f09_fts WHERE rowid IN (SELECT id FROM f09_chunk WHERE label=?)")
        .bind(label.as_str())
        .execute(&mut **tx)
        .await?;
    sqlx::query("DELETE FROM f09_chunk WHERE label=?")
        .bind(label.as_str())
        .execute(&mut **tx)
        .await?;
    sqlx::query("DELETE FROM f09_source WHERE label=?")
        .bind(label.as_str())
        .execute(&mut **tx)
        .await?;
    Ok(())
}
fn expression(query: &str) -> Result<String> {
    if query.is_empty() || query.len() > 1024 || query.chars().any(char::is_control) {
        return Err(Error::Invalid);
    }
    let terms: BTreeSet<_> = query
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|w| !w.is_empty())
        .collect();
    if terms.is_empty() || terms.len() > 32 {
        return Err(Error::Invalid);
    }
    // No FTS operators from user input: quote each plain term.
    Ok(terms
        .into_iter()
        .map(|t| format!("\"{t}\""))
        .collect::<Vec<_>>()
        .join(" OR "))
}
impl IndexDb {
    /// Explicit initialization, only on an empty, trusted database. Never
    /// apply this schema to the primary persistence database.
    pub async fn create(mut conn: SqliteConnection, scope: Scope, limits: Limits) -> Result<Self> {
        if !limits.valid() {
            return Err(Error::Invalid);
        }
        let b = binding(&scope, limits);
        let mut tx = conn.begin().await?;
        let n: i64 =
            sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%'")
                .fetch_one(&mut *tx)
                .await?;
        if n != 0 {
            return Err(Error::Invalid);
        }
        sqlx::raw_sql(SCHEMA).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO f09_meta(id,version,binding,revision) VALUES(1,3,?,0)")
            .bind(b.as_slice())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(Self {
            conn,
            scope,
            limits,
            binding: b,
        })
    }
    /// Reopen existing private index; no implicit rebuild or migration.
    pub async fn open(mut conn: SqliteConnection, scope: Scope, limits: Limits) -> Result<Self> {
        if !limits.valid() {
            return Err(Error::Invalid);
        }
        let b = binding(&scope, limits);
        let mut tx = conn.begin().await?;
        revision(&mut tx, b).await?;
        tx.commit().await?;
        Ok(Self {
            conn,
            scope,
            limits,
            binding: b,
        })
    }
    pub async fn close(self) -> Result<()> {
        self.conn.close().await?;
        Ok(())
    }
    pub async fn revision(&mut self, scope: &Scope) -> Result<u64> {
        if scope != &self.scope {
            return Err(Error::Denied);
        }
        let mut tx = self.conn.begin().await?;
        let r = revision(&mut tx, self.binding).await?;
        tx.commit().await?;
        Ok(r)
    }
    /// Incremental replacement with exact prior reference (None=create-only).
    /// Source, chunks, FTS postings and revision commit together. No automatic
    /// retry on an uncertain SQL error. Cancellation before commit rolls back.
    pub async fn replace(
        &mut self,
        g: &Grant<'_>,
        expected: u64,
        previous: Option<&Reference>,
        text: &str,
        chunking: Chunking,
        cancelled: impl FnMut() -> bool,
    ) -> Result<u64> {
        self.replace_inner(g, expected, previous, text, chunking, None, cancelled)
            .await
    }
    /// Parse and persist lexical chunks and syntactic declarations together.
    /// Full file reparse, no LSP or semantic inference. Partial trees are
    /// explicitly labelled. No parsing for document/OCR derivatives.
    #[cfg(feature = "syntax-lab")]
    pub async fn replace_structured(
        &mut self,
        g: &Grant<'_>,
        expected: u64,
        previous: Option<&Reference>,
        text: &str,
        chunking: Chunking,
        limits: crate::structural_retrieval::Limits,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<u64> {
        if text.len() > self.limits.source_bytes {
            return Err(Error::Capacity);
        }
        let data = prepare_syntax(&self.scope, g, text, limits, &mut cancelled)?;
        self.replace_inner(g, expected, previous, text, chunking, Some(data), cancelled)
            .await
    }
    async fn replace_inner(
        &mut self,
        g: &Grant<'_>,
        expected: u64,
        previous: Option<&Reference>,
        text: &str,
        chunking: Chunking,
        syntax: Option<SyntaxData>,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<u64> {
        let prepared = prepare_source(
            &self.scope,
            self.limits,
            g,
            text,
            chunking,
            syntax,
            &mut cancelled,
        )?;
        let r = g.reference;
        let chunks = &prepared.chunks;
        let syntax = &prepared.syntax;
        let mut tx = self.conn.begin().await?;
        expect_revision(&mut tx, self.binding, expected).await?;
        let old = get(&mut tx, &r.indexed.label).await?;
        if old.as_ref().map(|(r, _, _)| r) != previous {
            return Err(Error::Stale);
        }
        if syntax.is_none()
            && old
                .as_ref()
                .is_some_and(|(o, b, m)| o == r && *b == text.len() && *m == mode(chunking))
        {
            tx.commit().await?;
            return Ok(expected);
        }
        let (sources, bytes): (i64, i64) =
            sqlx::query_as("SELECT count(*),coalesce(sum(bytes),0) FROM f09_source WHERE label<>?")
                .bind(r.indexed.label.as_str())
                .fetch_one(&mut *tx)
                .await?;
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM f09_chunk WHERE label<>?")
            .bind(r.indexed.label.as_str())
            .fetch_one(&mut *tx)
            .await?;
        if size(sources)? >= self.limits.sources
            || size(bytes)?
                .checked_add(text.len())
                .is_none_or(|n| n > self.limits.index_bytes)
            || size(count)?
                .checked_add(chunks.len())
                .is_none_or(|n| n > self.limits.chunks)
        {
            return Err(Error::Capacity);
        }
        if let Some(data) = syntax {
            let count: i64 = sqlx::query_scalar("SELECT count(*) FROM f09_symbol WHERE label<>?")
                .bind(r.indexed.label.as_str())
                .fetch_one(&mut *tx)
                .await?;
            if size(count)?
                .checked_add(data.symbols.len())
                .is_none_or(|n| n > self.limits.chunks)
            {
                return Err(Error::Capacity);
            }
        }
        erase(&mut tx, &r.indexed.label).await?;
        insert_prepared(&mut tx, prepared, &mut cancelled).await?;
        if cancelled() {
            return Err(Error::Cancelled);
        }
        let next = bump(&mut tx, expected).await?;
        tx.commit().await?;
        Ok(next)
    }
    /// Withdrawal of an exact set by the trusted host. Logical deletion only;
    /// SQLite pages/WAL/FTS remnants are not a secure-erasure guarantee.
    pub async fn withdraw(
        &mut self,
        scope: &Scope,
        expected: u64,
        refs: &[Reference],
    ) -> Result<u64> {
        if scope != &self.scope {
            return Err(Error::Denied);
        }
        if refs.is_empty() || refs.len() > self.limits.sources {
            return Err(Error::Invalid);
        }
        let mut tx = self.conn.begin().await?;
        expect_revision(&mut tx, self.binding, expected).await?;
        let mut labels = BTreeSet::new();
        for r in refs {
            if !labels.insert(&r.indexed.label) {
                return Err(Error::Invalid);
            }
            if get(&mut tx, &r.indexed.label)
                .await?
                .as_ref()
                .map(|(r, _, _)| r)
                != Some(r)
            {
                return Err(Error::Stale);
            }
        }
        for r in refs {
            erase(&mut tx, &r.indexed.label).await?;
        }
        let next = bump(&mut tx, expected).await?;
        tx.commit().await?;
        Ok(next)
    }
    /// Trusted host inventory for reconciliation. No source text or FTS
    /// contents; never expose this to a model as an authorization list.
    pub async fn inventory(&mut self, scope: &Scope, expected: u64) -> Result<Vec<Reference>> {
        if scope != &self.scope {
            return Err(Error::Denied);
        }
        let mut tx = self.conn.begin().await?;
        expect_revision(&mut tx, self.binding, expected).await?;
        let rows:Vec<SourceRow>=sqlx::query_as("SELECT label,hash,original_label,original_hash,provenance,bytes,chunking FROM f09_source ORDER BY label LIMIT ?")
            .bind(num(self.limits.sources+1)?).fetch_all(&mut *tx).await?;
        if rows.len() > self.limits.sources {
            return Err(Error::Integrity);
        }
        let refs = rows
            .into_iter()
            .map(|row| decode(row).map(|(r, _, _)| r))
            .collect::<Result<Vec<_>>>()?;
        tx.commit().await?;
        Ok(refs)
    }
    /// Cache-side cleanup after the host has revoked the exact original.
    /// Does not acknowledge context detachment or CAS reference release.
    pub async fn cleanup_withdrawal(
        &mut self,
        scope: &Scope,
        expected: u64,
        registry: &crate::attachment_lifecycle::Registry,
        ticket: &crate::attachment_lifecycle::Withdrawal,
    ) -> Result<(u64, usize)> {
        registry.state(scope, ticket).map_err(|_| Error::Denied)?;
        self.withdraw_original(scope, expected, ticket.source())
            .await
    }
    /// Withdraw every indexed derivative of an exact original snapshot in one
    /// transaction. A newer hash at the same original label is not removed.
    /// Trusted host operation, not a permission from the reference itself.
    pub async fn withdraw_original(
        &mut self,
        scope: &Scope,
        expected: u64,
        original: &SourceRef,
    ) -> Result<(u64, usize)> {
        if scope != &self.scope {
            return Err(Error::Denied);
        }
        let mut tx = self.conn.begin().await?;
        expect_revision(&mut tx, self.binding, expected).await?;
        let rows:Vec<String>=sqlx::query_scalar("SELECT label FROM f09_source WHERE original_label=? AND original_hash=? ORDER BY label LIMIT ?")
            .bind(original.label.as_str()).bind(original.hash.as_slice()).bind(num(self.limits.sources+1)?).fetch_all(&mut *tx).await?;
        if rows.len() > self.limits.sources {
            return Err(Error::Integrity);
        }
        if rows.is_empty() {
            tx.commit().await?;
            return Ok((expected, 0));
        }
        for label in &rows {
            erase(&mut tx, &Label::parse(label).map_err(|_| Error::Integrity)?).await?;
        }
        let next = bump(&mut tx, expected).await?;
        tx.commit().await?;
        Ok((next, rows.len()))
    }
    /// Exact or prefix symbol search. No SQL wildcard syntax, no semantic
    /// ranking. Every returned declaration is bound to the granted source.
    pub async fn search_symbols(
        &mut self,
        scope: &Scope,
        expected: u64,
        allowed: &[Grant<'_>],
        folder: Option<&Label>,
        query: &str,
        mode: SymbolMatch,
        budget: QueryBudget,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<SymbolSelection> {
        if scope != &self.scope {
            return Err(Error::Denied);
        }
        budget.validate(self.limits).map_err(Error::Retrieval)?;
        if query.is_empty() || query.len() > 256 || query.chars().any(char::is_control) {
            return Err(Error::Invalid);
        }
        if allowed.len() > self.limits.sources {
            return Err(Error::Capacity);
        }
        let mut tx = self.conn.begin().await?;
        expect_revision(&mut tx, self.binding, expected).await?;
        let mut refs = BTreeMap::new();
        for g in allowed {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            grant(scope, g)?;
            if refs
                .insert(&g.reference.indexed.label, g.reference)
                .is_some()
            {
                return Err(Error::Invalid);
            }
            if get(&mut tx, &g.reference.indexed.label)
                .await?
                .as_ref()
                .map(|(r, _, _)| r)
                != Some(g.reference)
            {
                return Err(Error::Stale);
            }
        }
        let total: i64 = sqlx::query_scalar("SELECT count(*) FROM f09_symbol")
            .fetch_one(&mut *tx)
            .await?;
        if size(total)? > self.limits.chunks {
            return Err(Error::Integrity);
        }
        let mut result = SymbolSelection {
            scope: scope.clone(),
            binding: self.binding,
            revision: expected,
            hits: Vec::new(),
            bytes: 0,
            omitted: 0,
        };
        type Row = (
            String,
            String,
            i64,
            i64,
            i64,
            i64,
            i64,
            i64,
            Vec<u8>,
            String,
            i64,
        );
        let sql = "SELECT y.name,y.kind,y.start_byte,y.end_byte,y.first_line,y.last_line,y.first_column,y.end_column,y.hash,s.grammar,s.partial FROM f09_symbol y JOIN f09_syntax s ON s.label=y.label WHERE y.label=? AND ((?=0 AND y.name=? COLLATE BINARY) OR (?=1 AND substr(y.name,1,length(?))=? COLLATE BINARY)) ORDER BY y.start_byte,y.end_byte,y.name,y.kind LIMIT ?";
        let prefix = match mode {
            SymbolMatch::Exact => 0_i64,
            SymbolMatch::Prefix => 1_i64,
        };
        for (label, r) in refs {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            if folder.is_some_and(|f| {
                !label
                    .as_str()
                    .strip_prefix(f.as_str())
                    .is_some_and(|s| s.starts_with('/'))
            }) {
                continue;
            }
            let rows: Vec<Row> = sqlx::query_as(sql)
                .bind(label.as_str())
                .bind(prefix)
                .bind(query)
                .bind(prefix)
                .bind(query)
                .bind(query)
                .bind(num(self.limits.chunks + 1)?)
                .fetch_all(&mut *tx)
                .await?;
            for (name, kind, start, end, first, last, c1, c2, digest, grammar, partial) in rows {
                if cancelled() {
                    return Err(Error::Cancelled);
                }
                let bytes = size(start)?..size(end)?;
                if bytes.is_empty()
                    || bytes.end > self.limits.source_bytes
                    || first < 1
                    || last < first
                    || c1 < 1
                    || c2 < 1
                    || !matches!(partial, 0 | 1)
                {
                    return Err(Error::Integrity);
                }
                if result.hits.len() >= budget.chunks || bytes.len() > budget.bytes - result.bytes {
                    result.omitted += 1;
                    continue;
                }
                result.bytes += bytes.len();
                result.hits.push(SymbolHit {
                    hit: Hit {
                        reference: r.clone(),
                        bytes,
                        lines: (size(first)?, size(last)?),
                        columns: (size(c1)?, size(c2)?),
                        hash: hash(digest)?,
                    },
                    name,
                    kind,
                    grammar,
                    partial: partial == 1,
                });
            }
        }
        if cancelled() {
            return Err(Error::Cancelled);
        }
        tx.commit().await?;
        Ok(result)
    }
    pub async fn materialize_symbol<'a>(
        &mut self,
        scope: &Scope,
        g: &Grant<'_>,
        selection: &SymbolSelection,
        hit_index: usize,
        current: &'a str,
        max_bytes: usize,
    ) -> Result<&'a str> {
        if scope != &self.scope || &selection.scope != scope {
            return Err(Error::Denied);
        }
        grant(scope, g)?;
        if selection.binding != self.binding {
            return Err(Error::Stale);
        }
        let symbol = selection.hits.get(hit_index).ok_or(Error::Invalid)?;
        let hit = &symbol.hit;
        if g.reference != &hit.reference {
            return Err(Error::Denied);
        }
        if max_bytes == 0 || hit.bytes.len() > max_bytes || current.len() > self.limits.source_bytes
        {
            return Err(Error::Capacity);
        }
        if content_hash(current.as_bytes()) != hit.reference.indexed.hash {
            return Err(Error::Stale);
        }
        let mut tx = self.conn.begin().await?;
        expect_revision(&mut tx, self.binding, selection.revision).await?;
        if get(&mut tx, &hit.reference.indexed.label)
            .await?
            .as_ref()
            .map(|(r, _, _)| r)
            != Some(&hit.reference)
        {
            return Err(Error::Stale);
        }
        let row:Option<(i64,i64,i64,i64,Vec<u8>,String,i64)>=sqlx::query_as("SELECT y.first_line,y.last_line,y.first_column,y.end_column,y.hash,s.grammar,s.partial FROM f09_symbol y JOIN f09_syntax s ON s.label=y.label WHERE y.label=? AND y.start_byte=? AND y.end_byte=? AND y.name=? AND y.kind=?")
            .bind(hit.reference.indexed.label.as_str()).bind(num(hit.bytes.start)?).bind(num(hit.bytes.end)?).bind(&symbol.name).bind(&symbol.kind).fetch_optional(&mut *tx).await?;
        let (l, h, c1, c2, d, grammar, partial) = row.ok_or(Error::Stale)?;
        if (size(l)?, size(h)?) != hit.lines
            || (size(c1)?, size(c2)?) != hit.columns
            || hash(d)? != hit.hash
            || grammar != symbol.grammar
            || partial != i64::from(symbol.partial)
        {
            return Err(Error::Stale);
        }
        let part = current.get(hit.bytes.clone()).ok_or(Error::Integrity)?;
        if content_hash(part.as_bytes()) != hit.hash {
            return Err(Error::Integrity);
        }
        tx.commit().await?;
        Ok(part)
    }
    /// Combine syntactic declarations and lexical FTS matches at the same
    /// revision. Symbols first; suppress lexical chunks fully contained in
    /// selected symbols, retaining partial overlaps. No embedding claim.
    pub async fn search_combined(
        &mut self,
        scope: &Scope,
        expected: u64,
        allowed: &[Grant<'_>],
        folder: Option<&Label>,
        symbol_query: &str,
        symbol_mode: SymbolMatch,
        text_query: &str,
        budget: QueryBudget,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<CombinedSelection> {
        budget.validate(self.limits).map_err(Error::Retrieval)?;
        let symbols = self
            .search_symbols(
                scope,
                expected,
                allowed,
                folder,
                symbol_query,
                symbol_mode,
                budget,
                &mut cancelled,
            )
            .await?;
        let text = self
            .search(
                scope,
                expected,
                allowed,
                folder,
                text_query,
                budget,
                &mut cancelled,
            )
            .await?;
        let mut order = Vec::new();
        let mut bytes = 0;
        let mut omitted = symbols.omitted + text.omitted;
        let mut redundant = 0;
        for (i, s) in symbols.hits.iter().enumerate() {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            bytes += s.hit.bytes.len();
            order.push(CombinedHit::Symbol(i));
        }
        for (i, h) in text.hits.iter().enumerate() {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            if symbols.hits.iter().any(|s| {
                s.hit.reference == h.reference
                    && s.hit.bytes.start <= h.bytes.start
                    && s.hit.bytes.end >= h.bytes.end
            }) {
                redundant += 1;
                continue;
            }
            if order.len() >= budget.chunks || h.bytes.len() > budget.bytes - bytes {
                omitted += 1;
                continue;
            }
            bytes += h.bytes.len();
            order.push(CombinedHit::Text(i));
        }
        if cancelled() {
            return Err(Error::Cancelled);
        }
        if self.revision(scope).await? != expected {
            return Err(Error::Stale);
        }
        Ok(CombinedSelection {
            symbols,
            text,
            order,
            bytes,
            omitted,
            redundant,
        })
    }
    pub async fn materialize_combined<'a>(
        &mut self,
        scope: &Scope,
        g: &Grant<'_>,
        selection: &CombinedSelection,
        index: usize,
        current: &'a str,
        max_bytes: usize,
    ) -> Result<&'a str> {
        match selection.order.get(index).ok_or(Error::Invalid)? {
            CombinedHit::Symbol(i) => {
                self.materialize_symbol(scope, g, &selection.symbols, *i, current, max_bytes)
                    .await
            }
            CombinedHit::Text(i) => {
                self.materialize(scope, g, &selection.text, *i, current, max_bytes)
                    .await
            }
        }
    }
    /// Recheck every supplied grant and scope. BM25 is used only if the
    /// query covers the entire authorized indexed corpus without a folder
    /// filter; otherwise no global corpus statistics are exposed in ranking.
    pub async fn search(
        &mut self,
        scope: &Scope,
        expected: u64,
        allowed: &[Grant<'_>],
        folder: Option<&Label>,
        query: &str,
        budget: QueryBudget,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<Selection> {
        if scope != &self.scope {
            return Err(Error::Denied);
        }
        budget.validate(self.limits).map_err(Error::Retrieval)?;
        if allowed.len() > self.limits.sources {
            return Err(Error::Capacity);
        }
        let query = expression(query)?;
        let mut tx = self.conn.begin().await?;
        expect_revision(&mut tx, self.binding, expected).await?;
        let mut refs = BTreeMap::new();
        for g in allowed {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            grant(scope, g)?;
            if refs
                .insert(&g.reference.indexed.label, g.reference)
                .is_some()
            {
                return Err(Error::Invalid);
            }
            if get(&mut tx, &g.reference.indexed.label)
                .await?
                .as_ref()
                .map(|(r, _, _)| r)
                != Some(g.reference)
            {
                return Err(Error::Stale);
            }
        }
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM f09_source")
            .fetch_one(&mut *tx)
            .await?;
        let total: i64 = sqlx::query_scalar("SELECT count(*) FROM f09_chunk")
            .fetch_one(&mut *tx)
            .await?;
        if size(count)? > self.limits.sources || size(total)? > self.limits.chunks {
            return Err(Error::Integrity);
        }
        let full = folder.is_none() && size(count)? == refs.len();
        let ordering = if full {
            Ordering::Bm25FullCorpus
        } else {
            Ordering::StableAuthorizedSubset
        };
        let mut hits = Vec::new();
        type Row = (i64, i64, i64, i64, i64, i64, Vec<u8>, f64);
        let sql = if full {
            "SELECT c.start_byte,c.end_byte,c.first_line,c.last_line,c.first_column,c.end_column,c.hash,bm25(f09_fts) FROM f09_fts JOIN f09_chunk c ON c.id=f09_fts.rowid WHERE f09_fts MATCH ? AND c.label=? LIMIT ?"
        } else {
            "SELECT c.start_byte,c.end_byte,c.first_line,c.last_line,c.first_column,c.end_column,c.hash,0.0 FROM f09_fts JOIN f09_chunk c ON c.id=f09_fts.rowid WHERE f09_fts MATCH ? AND c.label=? LIMIT ?"
        };
        for (label, r) in refs {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            if folder.is_some_and(|f| {
                !label
                    .as_str()
                    .strip_prefix(f.as_str())
                    .is_some_and(|s| s.starts_with('/'))
            }) {
                continue;
            }
            let rows: Vec<Row> = sqlx::query_as(sql)
                .bind(&query)
                .bind(label.as_str())
                .bind(num(self.limits.chunks + 1)?)
                .fetch_all(&mut *tx)
                .await?;
            for (s, e, l, h, c1, c2, d, score) in rows {
                if hits.len() >= self.limits.chunks || !score.is_finite() {
                    return Err(Error::Integrity);
                }
                let bytes = size(s)?..size(e)?;
                if bytes.is_empty()
                    || bytes.len() > self.limits.chunk_bytes
                    || size(l)? == 0
                    || h < l
                    || c1 < 1
                    || c2 < 1
                {
                    return Err(Error::Integrity);
                }
                hits.push((
                    Hit {
                        reference: r.clone(),
                        bytes,
                        lines: (size(l)?, size(h)?),
                        columns: (size(c1)?, size(c2)?),
                        hash: hash(d)?,
                    },
                    score,
                ));
            }
        }
        hits.sort_by(|(a, x), (b, y)| {
            x.total_cmp(y)
                .then_with(|| a.reference.indexed.label.cmp(&b.reference.indexed.label))
                .then_with(|| a.bytes.start.cmp(&b.bytes.start))
        });
        let mut selection = Selection {
            scope: scope.clone(),
            binding: self.binding,
            revision: expected,
            hits: Vec::new(),
            bytes: 0,
            omitted: 0,
            ordering,
        };
        for (hit, _) in hits {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            if selection.hits.len() >= budget.chunks
                || hit.bytes.len() > budget.bytes - selection.bytes
            {
                selection.omitted += 1;
                continue;
            }
            selection.bytes += hit.bytes.len();
            selection.hits.push(hit);
        }
        if cancelled() {
            return Err(Error::Cancelled);
        }
        tx.commit().await?;
        Ok(selection)
    }
    /// Return only bytes from a freshly supplied authoritative UTF-8 snapshot,
    /// never directly from the FTS payload. Scope, revision, reference, chunk
    /// range and digest must match. Host rechecks original/derivative grants.
    pub async fn materialize<'a>(
        &mut self,
        scope: &Scope,
        g: &Grant<'_>,
        selection: &Selection,
        hit_index: usize,
        current_text: &'a str,
        max_bytes: usize,
    ) -> Result<&'a str> {
        if scope != &self.scope || &selection.scope != scope {
            return Err(Error::Denied);
        }
        grant(scope, g)?;
        if selection.binding != self.binding {
            return Err(Error::Stale);
        }
        let hit = selection.hits.get(hit_index).ok_or(Error::Invalid)?;
        if g.reference != &hit.reference {
            return Err(Error::Denied);
        }
        if max_bytes == 0
            || hit.bytes.len() > max_bytes
            || current_text.len() > self.limits.source_bytes
        {
            return Err(Error::Capacity);
        }
        if content_hash(current_text.as_bytes()) != hit.reference.indexed.hash {
            return Err(Error::Stale);
        }
        let mut tx = self.conn.begin().await?;
        expect_revision(&mut tx, self.binding, selection.revision).await?;
        if get(&mut tx, &hit.reference.indexed.label)
            .await?
            .as_ref()
            .map(|(r, _, _)| r)
            != Some(&hit.reference)
        {
            return Err(Error::Stale);
        }
        let row:Option<(i64,i64,i64,i64,i64,Vec<u8>)>=sqlx::query_as("SELECT end_byte,first_line,last_line,first_column,end_column,hash FROM f09_chunk WHERE label=? AND start_byte=?")
            .bind(hit.reference.indexed.label.as_str()).bind(num(hit.bytes.start)?).fetch_optional(&mut *tx).await?;
        let (e, l, h, c1, c2, d) = row.ok_or(Error::Stale)?;
        if size(e)? != hit.bytes.end
            || (size(l)?, size(h)?) != hit.lines
            || (size(c1)?, size(c2)?) != hit.columns
            || hash(d)? != hit.hash
        {
            return Err(Error::Stale);
        }
        let part = current_text
            .get(hit.bytes.clone())
            .ok_or(Error::Integrity)?;
        if content_hash(part.as_bytes()) != hit.hash {
            return Err(Error::Integrity);
        }
        tx.commit().await?;
        Ok(part)
    }
    /// Explicit maintenance; verify FTS internal structure and row mapping.
    /// No repair, hidden rebuild or claim of authenticated DB integrity.
    pub async fn audit(&mut self, scope: &Scope, expected: u64) -> Result<()> {
        if scope != &self.scope {
            return Err(Error::Denied);
        }
        let mut tx = self.conn.begin().await?;
        expect_revision(&mut tx, self.binding, expected).await?;
        let bad:i64=sqlx::query_scalar("SELECT (SELECT count(*) FROM f09_chunk c LEFT JOIN f09_fts f ON f.rowid=c.id WHERE f.rowid IS NULL)+(SELECT count(*) FROM f09_fts f LEFT JOIN f09_chunk c ON c.id=f.rowid WHERE c.id IS NULL)+(SELECT count(*) FROM f09_chunk c LEFT JOIN f09_source s ON s.label=c.label WHERE s.label IS NULL OR c.end_byte>s.bytes)").fetch_one(&mut *tx).await?;
        let syntax_bad:i64=sqlx::query_scalar("SELECT (SELECT count(*) FROM f09_syntax y LEFT JOIN f09_source s ON s.label=y.label WHERE s.label IS NULL)+(SELECT count(*) FROM f09_symbol y LEFT JOIN f09_syntax t ON t.label=y.label LEFT JOIN f09_source s ON s.label=y.label WHERE t.label IS NULL OR s.label IS NULL OR y.end_byte>s.bytes)").fetch_one(&mut *tx).await?;
        let vector_bad:i64=sqlx::query_scalar("SELECT count(*) FROM f09_embedding e LEFT JOIN f09_chunk c ON e.chunk_id=c.id WHERE c.id IS NULL OR e.chunk_hash<>c.hash OR length(e.vector)<>e.dimensions*4").fetch_one(&mut *tx).await?;
        if bad != 0 || syntax_bad != 0 || vector_bad != 0 {
            return Err(Error::Integrity);
        }
        sqlx::query("INSERT INTO f09_fts(f09_fts) VALUES('integrity-check')")
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
}

// Shared preparation and insertion for direct updates and reconciliation.
#[cfg(feature = "syntax-lab")]
fn prepare_syntax(
    scope: &Scope,
    g: &Grant<'_>,
    text: &str,
    limits: crate::structural_retrieval::Limits,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<SyntaxData> {
    use crate::structural_retrieval as s;
    grant(scope, g)?;
    if g.reference.original != g.reference.indexed || g.reference.provenance != [0; 32] {
        return Err(Error::Unsupported);
    }
    let sg = s::Grant {
        scope: scope,
        source: &g.reference.indexed,
        admission: g.admission,
    };
    let convert = |e| match e {
        s::Error::Denied => Error::Denied,
        s::Error::Stale => Error::Stale,
        s::Error::Capacity => Error::Capacity,
        s::Error::Cancelled => Error::Cancelled,
        s::Error::Unsupported => Error::Unsupported,
        _ => Error::Invalid,
    };
    let analysis = s::analyze(
        scope,
        &g.reference.indexed,
        &sg,
        text,
        limits,
        &mut *cancelled,
    )
    .map_err(convert)?;
    let grammar = match analysis.language() {
        s::Language::Rust => "rust@0.24.2",
        s::Language::Python => "python@0.25.0",
        s::Language::JavaScript => "javascript@0.25.0",
        s::Language::TypeScript => "typescript@0.23.2",
        s::Language::Tsx => "tsx@0.23.2",
    };
    let mut symbols = Vec::new();
    for sym in analysis.symbols(&sg).map_err(convert)? {
        let kind = match sym.kind() {
            s::Kind::Function => "function",
            s::Kind::Method => "method",
            s::Kind::Class => "class",
            s::Kind::Struct => "struct",
            s::Kind::Enum => "enum",
            s::Kind::Trait => "trait",
            s::Kind::Interface => "interface",
            s::Kind::Type => "type",
            s::Kind::Module => "module",
            s::Kind::Constant => "constant",
            s::Kind::Variable => "variable",
        };
        let bytes = sym.bytes();
        let body = text.get(bytes.clone()).ok_or(Error::Integrity)?;
        symbols.push(StoredSymbol {
            name: sym.name().to_owned(),
            kind,
            bytes,
            lines: sym.lines(),
            columns: sym.columns(),
            hash: content_hash(body.as_bytes()),
        });
    }
    let data = SyntaxData {
        grammar,
        partial: analysis.partial(),
        symbols,
    };
    Ok(data)
}
struct Prepared<'a> {
    reference: &'a Reference,
    text: &'a str,
    chunking: Chunking,
    chunks: Vec<retrieval::ChunkRef>,
    syntax: Option<SyntaxData>,
}
fn prepare_source<'a>(
    scope: &Scope,
    limits: Limits,
    g: &Grant<'a>,
    text: &'a str,
    chunking: Chunking,
    syntax: Option<SyntaxData>,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<Prepared<'a>> {
    grant(scope, g)?;
    let r = g.reference;
    if text.len() > limits.source_bytes {
        return Err(Error::Capacity);
    }
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(Error::Invalid);
    }
    if content_hash(text.as_bytes()) != r.indexed.hash {
        return Err(Error::Stale);
    }
    if cancelled() {
        return Err(Error::Cancelled);
    }
    // Structured mode uses declaration boundaries only when explicitly
    // requested with SplitLongLines. WholeLines remains unchanged.
    #[cfg(feature = "syntax-lab")]
    let chunks = if let Some(data) = syntax
        .as_ref()
        .filter(|_| chunking == Chunking::SplitLongLines)
    {
        retrieval::split_structured(
            text,
            &r.indexed,
            limits,
            limits.chunks,
            data.symbols.iter().map(|s| s.bytes.clone()).collect(),
            &mut *cancelled,
        )
    } else {
        retrieval::split(text, &r.indexed, limits, limits.chunks, chunking)
    };
    #[cfg(not(feature = "syntax-lab"))]
    let chunks = retrieval::split(text, &r.indexed, limits, limits.chunks, chunking);
    let chunks = chunks.map_err(|e| {
        if e == retrieval::Error::Cancelled {
            Error::Cancelled
        } else {
            Error::Retrieval(e)
        }
    })?;
    Ok(Prepared {
        reference: r,
        text,
        chunking,
        chunks,
        syntax,
    })
}
async fn insert_prepared(
    tx: &mut Tx<'_>,
    prepared: Prepared<'_>,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<()> {
    let Prepared {
        reference: r,
        text,
        chunking,
        chunks,
        syntax,
    } = prepared;
    sqlx::query("INSERT INTO f09_source(label,hash,original_label,original_hash,provenance,bytes,chunking) VALUES(?,?,?,?,?,?,?)")
            .bind(r.indexed.label.as_str()).bind(r.indexed.hash.as_slice()).bind(r.original.label.as_str())
            .bind(r.original.hash.as_slice()).bind(r.provenance.as_slice()).bind(num(text.len())?).bind(mode(chunking)).execute(&mut **tx).await?;
    for c in chunks {
        if cancelled() {
            return Err(Error::Cancelled);
        }
        let b = c.byte_range();
        let (l, h) = c.lines();
        let (c1, c2) = c.byte_columns();
        let part = text.get(b.clone()).ok_or(Error::Integrity)?;
        let digest = content_hash(part.as_bytes());
        let row=sqlx::query("INSERT INTO f09_chunk(label,start_byte,end_byte,first_line,last_line,first_column,end_column,hash) VALUES(?,?,?,?,?,?,?,?)")
                .bind(r.indexed.label.as_str()).bind(num(b.start)?).bind(num(b.end)?).bind(num(l)?).bind(num(h)?)
                .bind(num(c1)?).bind(num(c2)?).bind(digest.as_slice()).execute(&mut **tx).await?;
        sqlx::query("INSERT INTO f09_fts(rowid,body) VALUES(?,?)")
            .bind(row.last_insert_rowid())
            .bind(part)
            .execute(&mut **tx)
            .await?;
    }
    if let Some(data) = syntax {
        sqlx::query("INSERT INTO f09_syntax(label,grammar,partial) VALUES(?,?,?)")
            .bind(r.indexed.label.as_str())
            .bind(data.grammar)
            .bind(i64::from(data.partial))
            .execute(&mut **tx)
            .await?;
        for sym in data.symbols {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            sqlx::query("INSERT INTO f09_symbol(label,name,kind,start_byte,end_byte,first_line,last_line,first_column,end_column,hash) VALUES(?,?,?,?,?,?,?,?,?,?)")
                    .bind(r.indexed.label.as_str()).bind(sym.name).bind(sym.kind).bind(num(sym.bytes.start)?).bind(num(sym.bytes.end)?)
                    .bind(num(sym.lines.0)?).bind(num(sym.lines.1)?).bind(num(sym.columns.0)?).bind(num(sym.columns.1)?)
                    .bind(sym.hash.as_slice()).execute(&mut **tx).await?;
        }
    }
    Ok(())
}
