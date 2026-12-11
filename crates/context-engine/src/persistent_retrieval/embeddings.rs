//! Optional vector storage/retrieval for the existing private FTS cache.
//! Vectors supplied by a trusted local producer; receipts are not authentication.
use super::*;
use crate::embedding_vectors::{Binding, Receipt, Vector};

const MAX_VECTOR_BYTES: usize = 64 * 1024 * 1024;
const MAX_VECTOR_ROWS: usize = 32768;
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    hit: Hit,
}
impl Candidate {
    pub fn hit(&self) -> &Hit {
        &self.hit
    }
}
#[derive(Debug)]
pub struct Missing {
    revision: u64,
    candidates: Vec<Candidate>,
    omitted: usize,
}
impl Missing {
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn candidates(&self) -> &[Candidate] {
        &self.candidates
    }
    pub fn omitted(&self) -> usize {
        self.omitted
    }
}
#[derive(Debug)]
pub struct SemanticSelection {
    inner: Selection,
    matched: usize,
    missing: usize,
    binding: Binding,
}
impl SemanticSelection {
    pub fn hits(&self) -> &[Hit] {
        self.inner.hits()
    }
    pub fn bytes(&self) -> usize {
        self.inner.bytes()
    }
    pub fn omitted(&self) -> usize {
        self.inner.omitted()
    }
    pub fn matched(&self) -> usize {
        self.matched
    }
    pub fn missing(&self) -> usize {
        self.missing
    }
    pub fn binding(&self) -> Binding {
        self.binding
    }
    pub fn revision(&self) -> u64 {
        self.inner.revision()
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HybridHit {
    Symbol(usize),
    Lexical(usize),
    Semantic(usize),
}
#[derive(Debug)]
pub struct HybridSelection {
    lexical: Selection,
    semantic: SemanticSelection,
    symbols: Option<SymbolSelection>,
    order: Vec<HybridHit>,
    bytes: usize,
    omitted: usize,
    redundant: usize,
}
impl HybridSelection {
    pub fn order(&self) -> &[HybridHit] {
        &self.order
    }
    pub fn hit(&self, position: usize) -> Option<&Hit> {
        match self.order.get(position)? {
            HybridHit::Symbol(i) => self.symbols.as_ref()?.hits.get(*i).map(|s| &s.hit),
            HybridHit::Lexical(i) => self.lexical.hits.get(*i),
            HybridHit::Semantic(i) => self.semantic.inner.hits.get(*i),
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
    pub fn semantic_missing(&self) -> usize {
        self.semantic.missing
    }
    pub fn revision(&self) -> u64 {
        self.lexical.revision
    }
}
/// Separate trusted local generation from storage. No model chosen or invoked.
pub struct Write<'a> {
    pub candidate: &'a Candidate,
    pub receipt: &'a Receipt,
}
fn check_binding(binding: Binding) -> Result<()> {
    binding.validate().map_err(|_| Error::Invalid)
}
async fn authorized<'a>(
    tx: &mut Tx<'_>,
    scope: &Scope,
    allowed: &[Grant<'a>],
    limits: Limits,
) -> Result<BTreeMap<Label, &'a Reference>> {
    if allowed.len() > limits.sources {
        return Err(Error::Capacity);
    }
    let mut result = BTreeMap::new();
    for g in allowed {
        grant(scope, g)?;
        if result
            .insert(g.reference.indexed.label.clone(), g.reference)
            .is_some()
        {
            return Err(Error::Invalid);
        }
        if get(tx, &g.reference.indexed.label)
            .await?
            .as_ref()
            .map(|(r, _, _)| r)
            != Some(g.reference)
        {
            return Err(Error::Stale);
        }
    }
    Ok(result)
}
type ChunkRow = (i64, i64, i64, i64, i64, i64, i64, Vec<u8>);
fn chunk(row: ChunkRow, r: &Reference, limits: Limits) -> Result<(i64, Hit)> {
    let (id, s, e, l, h, c1, c2, d) = row;
    let bytes = size(s)?..size(e)?;
    if bytes.is_empty()
        || bytes.len() > limits.chunk_bytes
        || bytes.end > limits.source_bytes
        || l < 1
        || h < l
        || c1 < 1
        || c2 < 1
    {
        return Err(Error::Integrity);
    }
    Ok((
        id,
        Hit {
            reference: r.clone(),
            bytes,
            lines: (size(l)?, size(h)?),
            columns: (size(c1)?, size(c2)?),
            hash: hash(d)?,
        },
    ))
}
async fn chunks(tx: &mut Tx<'_>, r: &Reference, limits: Limits) -> Result<Vec<(i64, Hit)>> {
    let rows:Vec<ChunkRow>=sqlx::query_as("SELECT id,start_byte,end_byte,first_line,last_line,first_column,end_column,hash FROM f09_chunk WHERE label=? ORDER BY start_byte LIMIT ?")
        .bind(r.indexed.label.as_str()).bind(num(limits.chunks+1)?).fetch_all(&mut **tx).await?;
    if rows.len() > limits.chunks {
        return Err(Error::Integrity);
    }
    rows.into_iter().map(|row| chunk(row, r, limits)).collect()
}
async fn blob(tx: &mut Tx<'_>, id: i64, binding: Binding) -> Result<Option<(Vec<u8>, Vec<u8>)>> {
    Ok(sqlx::query_as("SELECT chunk_hash,vector FROM f09_embedding WHERE chunk_id=? AND model=? AND configuration=? AND dimensions=?")
        .bind(id).bind(binding.model.as_slice()).bind(binding.configuration.as_slice()).bind(num(binding.dimensions)?).fetch_optional(&mut **tx).await?)
}
impl IndexDb {
    /// Lazy candidate enumeration. Exact source grants required. No text
    /// leaves the DB, and no generation begins automatically.
    pub async fn missing_embeddings(
        &mut self,
        scope: &Scope,
        expected: u64,
        allowed: &[Grant<'_>],
        binding: Binding,
        budget: QueryBudget,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<Missing> {
        if scope != &self.scope {
            return Err(Error::Denied);
        }
        check_binding(binding)?;
        budget.validate(self.limits).map_err(Error::Retrieval)?;
        let mut tx = self.conn.begin().await?;
        expect_revision(&mut tx, self.binding, expected).await?;
        let refs = authorized(&mut tx, scope, allowed, self.limits).await?;
        let mut result = Missing {
            revision: expected,
            candidates: Vec::new(),
            omitted: 0,
        };
        let mut bytes = 0;
        for r in refs.values() {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            for (id, hit) in chunks(&mut tx, r, self.limits).await? {
                if cancelled() {
                    return Err(Error::Cancelled);
                }
                if let Some((d, v)) = blob(&mut tx, id, binding).await? {
                    if hash(d)? != hit.hash || Vector::from_bytes(binding, &v).is_err() {
                        return Err(Error::Integrity);
                    }
                    continue;
                }
                if result.candidates.len() >= budget.chunks
                    || hit.bytes.len() > budget.bytes - bytes
                {
                    result.omitted += 1;
                    continue;
                }
                bytes += hit.bytes.len();
                result.candidates.push(Candidate { hit });
            }
        }
        if cancelled() {
            return Err(Error::Cancelled);
        }
        tx.commit().await?;
        Ok(result)
    }
    /// Exact current source bytes are supplied by the authorized host.
    pub async fn embedding_input<'a>(
        &mut self,
        scope: &Scope,
        g: &Grant<'_>,
        missing: &Missing,
        index: usize,
        current: &'a str,
        max_bytes: usize,
    ) -> Result<&'a str> {
        let hit = missing
            .candidates
            .get(index)
            .ok_or(Error::Invalid)?
            .hit
            .clone();
        let selection = Selection {
            scope: scope.clone(),
            binding: self.binding,
            revision: missing.revision,
            bytes: hit.bytes.len(),
            hits: vec![hit],
            omitted: 0,
            ordering: Ordering::StableAuthorizedSubset,
        };
        self.materialize(scope, g, &selection, 0, current, max_bytes)
            .await
    }
    /// Commit a bounded batch at one revision. Each receipt must match
    /// the exact currently indexed chunk, model and configuration. No partial
    /// write on denied/stale/cancelled or capacity errors. No auto retries.
    pub async fn store_embeddings(
        &mut self,
        scope: &Scope,
        expected: u64,
        allowed: &[Grant<'_>],
        binding: Binding,
        missing: &Missing,
        writes: &[Write<'_>],
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<u64> {
        if scope != &self.scope {
            return Err(Error::Denied);
        }
        check_binding(binding)?;
        if missing.revision != expected {
            return Err(Error::Stale);
        }
        if writes.is_empty() || writes.len() > self.limits.chunks {
            return Err(Error::Invalid);
        }
        let mut tx = self.conn.begin().await?;
        expect_revision(&mut tx, self.binding, expected).await?;
        let refs = authorized(&mut tx, scope, allowed, self.limits).await?;
        let mut seen = BTreeSet::new();
        let (rows, used): (i64, i64) =
            sqlx::query_as("SELECT count(*),coalesce(sum(length(vector)),0) FROM f09_embedding")
                .fetch_one(&mut *tx)
                .await?;
        let mut bytes = size(used)?;
        let mut total = size(rows)?;
        for w in writes {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            if !missing.candidates.contains(w.candidate) {
                return Err(Error::Stale);
            }
            let h = &w.candidate.hit;
            if refs.get(&h.reference.indexed.label).copied() != Some(&h.reference) {
                return Err(Error::Denied);
            }
            if w.receipt.input() != h.hash || w.receipt.vector().binding() != binding {
                return Err(Error::Stale);
            }
            if !seen.insert((h.reference.indexed.label.clone(), h.bytes.start)) {
                return Err(Error::Invalid);
            }
            let row:Option<ChunkRow>=sqlx::query_as("SELECT id,start_byte,end_byte,first_line,last_line,first_column,end_column,hash FROM f09_chunk WHERE label=? AND start_byte=?")
                .bind(h.reference.indexed.label.as_str()).bind(num(h.bytes.start)?).fetch_optional(&mut *tx).await?;
            let (id, current) = chunk(row.ok_or(Error::Stale)?, &h.reference, self.limits)?;
            if &current != h {
                return Err(Error::Stale);
            }
            if blob(&mut tx, id, binding).await?.is_some() {
                return Err(Error::Stale);
            }
            let v = w.receipt.vector().to_bytes();
            bytes = bytes.checked_add(v.len()).ok_or(Error::Capacity)?;
            total = total.checked_add(1).ok_or(Error::Capacity)?;
            if bytes > MAX_VECTOR_BYTES || total > MAX_VECTOR_ROWS {
                return Err(Error::Capacity);
            }
            sqlx::query("INSERT INTO f09_embedding(chunk_id,model,configuration,dimensions,chunk_hash,vector) VALUES(?,?,?,?,?,?)")
                .bind(id).bind(binding.model.as_slice()).bind(binding.configuration.as_slice()).bind(num(binding.dimensions)?)
                .bind(h.hash.as_slice()).bind(v).execute(&mut *tx).await?;
        }
        if cancelled() {
            return Err(Error::Cancelled);
        }
        let next = bump(&mut tx, expected).await?;
        tx.commit().await?;
        Ok(next)
    }
    /// Exact cosine retrieval over granted chunks only. Missing vectors
    /// are reported, not synthesized. Work cap counts actual components.
    pub async fn search_semantic(
        &mut self,
        scope: &Scope,
        expected: u64,
        allowed: &[Grant<'_>],
        folder: Option<&Label>,
        query: &Receipt,
        query_input: &[u8],
        budget: QueryBudget,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<SemanticSelection> {
        if scope != &self.scope {
            return Err(Error::Denied);
        }
        if query_input.is_empty()
            || query_input.len() > 64 * 1024
            || !query.matches_input(query_input)
        {
            return Err(Error::Invalid);
        }
        let binding = query.vector().binding();
        check_binding(binding)?;
        budget.validate(self.limits).map_err(Error::Retrieval)?;
        let mut tx = self.conn.begin().await?;
        expect_revision(&mut tx, self.binding, expected).await?;
        let refs = authorized(&mut tx, scope, allowed, self.limits).await?;
        let mut ranked = Vec::new();
        let mut missing = 0;
        let mut work = 0usize;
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
            for (id, hit) in chunks(&mut tx, r, self.limits).await? {
                if cancelled() {
                    return Err(Error::Cancelled);
                }
                let Some((digest, v)) = blob(&mut tx, id, binding).await? else {
                    missing += 1;
                    continue;
                };
                if hash(digest)? != hit.hash {
                    return Err(Error::Integrity);
                }
                work = work
                    .checked_add(binding.dimensions)
                    .ok_or(Error::Capacity)?;
                if work > MAX_VECTOR_BYTES / 4 {
                    return Err(Error::Capacity);
                }
                let vector = Vector::from_bytes(binding, &v).map_err(|_| Error::Integrity)?;
                let score = query
                    .vector()
                    .cosine(&vector)
                    .map_err(|_| Error::Integrity)?;
                if ranked.len() >= self.limits.chunks {
                    return Err(Error::Integrity);
                }
                ranked.push((hit, score));
            }
        }
        ranked.sort_by(|(a, x), (b, y)| {
            y.total_cmp(x)
                .then_with(|| a.reference.indexed.label.cmp(&b.reference.indexed.label))
                .then_with(|| a.bytes.start.cmp(&b.bytes.start))
        });
        let matched = ranked.len();
        let mut inner = Selection {
            scope: scope.clone(),
            binding: self.binding,
            revision: expected,
            hits: Vec::new(),
            bytes: 0,
            omitted: 0,
            ordering: Ordering::StableAuthorizedSubset,
        };
        for (hit, _) in ranked {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            if inner.hits.len() >= budget.chunks || hit.bytes.len() > budget.bytes - inner.bytes {
                inner.omitted += 1;
                continue;
            }
            inner.bytes += hit.bytes.len();
            inner.hits.push(hit);
        }
        if cancelled() {
            return Err(Error::Cancelled);
        }
        tx.commit().await?;
        Ok(SemanticSelection {
            inner,
            matched,
            missing,
            binding,
        })
    }
    pub async fn materialize_semantic<'a>(
        &mut self,
        scope: &Scope,
        g: &Grant<'_>,
        selection: &SemanticSelection,
        index: usize,
        current: &'a str,
        max_bytes: usize,
    ) -> Result<&'a str> {
        self.materialize(scope, g, &selection.inner, index, current, max_bytes)
            .await
    }
    /// Explicit removal of a model/configuration vector cache; lexical and
    /// structural data remain. Global revision changes only on mutation.
    pub async fn purge_embeddings(
        &mut self,
        scope: &Scope,
        expected: u64,
        binding: Binding,
    ) -> Result<(u64, u64)> {
        if scope != &self.scope {
            return Err(Error::Denied);
        }
        check_binding(binding)?;
        let mut tx = self.conn.begin().await?;
        expect_revision(&mut tx, self.binding, expected).await?;
        let rows = sqlx::query(
            "DELETE FROM f09_embedding WHERE model=? AND configuration=? AND dimensions=?",
        )
        .bind(binding.model.as_slice())
        .bind(binding.configuration.as_slice())
        .bind(num(binding.dimensions)?)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        let rev = if rows == 0 {
            expected
        } else {
            bump(&mut tx, expected).await?
        };
        tx.commit().await?;
        Ok((rev, rows))
    }
    /// RRF for lexical and semantic candidate ranks; explicit symbol hits
    /// first. k=60 is a candidate, not an empirically tuned product value.
    /// No vector generation, model choice, reranker or calibrated scores.
    pub async fn search_hybrid(
        &mut self,
        scope: &Scope,
        expected: u64,
        allowed: &[Grant<'_>],
        folder: Option<&Label>,
        text_query: &str,
        symbol_query: Option<(&str, SymbolMatch)>,
        query: &Receipt,
        query_input: &[u8],
        budget: QueryBudget,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<HybridSelection> {
        budget.validate(self.limits).map_err(Error::Retrieval)?;
        let lexical = self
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
        let semantic = self
            .search_semantic(
                scope,
                expected,
                allowed,
                folder,
                query,
                query_input,
                budget,
                &mut cancelled,
            )
            .await?;
        let symbols = if let Some((q, m)) = symbol_query {
            Some(
                self.search_symbols(
                    scope,
                    expected,
                    allowed,
                    folder,
                    q,
                    m,
                    budget,
                    &mut cancelled,
                )
                .await?,
            )
        } else {
            None
        };
        let mut order = Vec::new();
        let mut bytes = 0usize;
        let mut redundant = 0;
        let mut omitted = lexical.omitted()
            + semantic.omitted()
            + symbols.as_ref().map_or(0, SymbolSelection::omitted);
        let mut selected: Vec<&Hit> = Vec::new();
        if let Some(s) = &symbols {
            for (i, h) in s.hits.iter().enumerate() {
                if cancelled() {
                    return Err(Error::Cancelled);
                }
                if selected.iter().any(|p| contains(p, &h.hit)) {
                    redundant += 1;
                    continue;
                }
                bytes += h.hit.bytes.len();
                selected.push(&h.hit);
                order.push(HybridHit::Symbol(i));
            }
        }
        let mut ranks = BTreeMap::<(Label, usize, usize), (f64, HybridHit, &Hit)>::new();
        for (i, h) in lexical.hits.iter().enumerate() {
            ranks.insert(
                (
                    h.reference.indexed.label.clone(),
                    h.bytes.start,
                    h.bytes.end,
                ),
                (1.0 / (61.0 + i as f64), HybridHit::Lexical(i), h),
            );
        }
        for (i, h) in semantic.hits().iter().enumerate() {
            let key = (
                h.reference.indexed.label.clone(),
                h.bytes.start,
                h.bytes.end,
            );
            if let Some(v) = ranks.get_mut(&key) {
                if v.2 != h {
                    return Err(Error::Integrity);
                }
                v.0 += 1.0 / (61.0 + i as f64);
                redundant += 1;
            } else {
                ranks.insert(key, (1.0 / (61.0 + i as f64), HybridHit::Semantic(i), h));
            }
        }
        let mut ranked = ranks.into_iter().collect::<Vec<_>>();
        ranked.sort_by(|(a, x), (b, y)| y.0.total_cmp(&x.0).then_with(|| a.cmp(b)));
        for (_, (_, kind, h)) in ranked {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            if selected.iter().any(|p| contains(p, h)) {
                redundant += 1;
                continue;
            }
            if order.len() >= budget.chunks || h.bytes.len() > budget.bytes - bytes {
                omitted += 1;
                continue;
            }
            bytes += h.bytes.len();
            selected.push(h);
            order.push(kind);
        }
        if cancelled() {
            return Err(Error::Cancelled);
        }
        if self.revision(scope).await? != expected {
            return Err(Error::Stale);
        }
        Ok(HybridSelection {
            lexical,
            semantic,
            symbols,
            order,
            bytes,
            omitted,
            redundant,
        })
    }
    pub async fn materialize_hybrid<'a>(
        &mut self,
        scope: &Scope,
        g: &Grant<'_>,
        selection: &HybridSelection,
        position: usize,
        current: &'a str,
        max_bytes: usize,
    ) -> Result<&'a str> {
        match selection.order.get(position).ok_or(Error::Invalid)? {
            HybridHit::Symbol(i) => {
                self.materialize_symbol(
                    scope,
                    g,
                    selection.symbols.as_ref().ok_or(Error::Integrity)?,
                    *i,
                    current,
                    max_bytes,
                )
                .await
            }
            HybridHit::Lexical(i) => {
                self.materialize(scope, g, &selection.lexical, *i, current, max_bytes)
                    .await
            }
            HybridHit::Semantic(i) => {
                self.materialize_semantic(scope, g, &selection.semantic, *i, current, max_bytes)
                    .await
            }
        }
    }
}
fn contains(a: &Hit, b: &Hit) -> bool {
    a.reference == b.reference && a.bytes.start <= b.bytes.start && a.bytes.end >= b.bytes.end
}
