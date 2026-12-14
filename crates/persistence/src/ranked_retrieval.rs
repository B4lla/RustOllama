//! Bounded offline BM25 over an explicit list of exact current physical
//! sources. No plaintext index, embedding, tokenizer or permission grant.
use crate::cas_metadata::{decode_hash, valid_hash, valid_id};
use crate::revision_metadata::current_workspace_snapshot_on;
use crate::scheduled_jobs::{int, owner, uint};
use crate::{
    CasNamespace, CasObject, Instance, MAX_CAS_INLINE_BYTES, PreferenceScope, Result,
    RetrievalChunk, RetrievalHead, StoreError, WorkspaceSnapshot,
};
use sha2::{Digest, Sha256};
use sqlx::{Sqlite, Transaction};
use std::collections::{BTreeMap, BTreeSet};

const MAX_SOURCES: usize = 64;
const MAX_CHUNKS: usize = 4096;
const MAX_TERMS: usize = 16;
const MAX_HITS: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetrievalSearchLimits {
    pub scan_bytes: u64,
    pub scan_chunks: usize,
    pub result_bytes: u64,
    pub result_chunks: usize,
}
impl RetrievalSearchLimits {
    fn validate(self) -> Result<()> {
        if self.scan_bytes == 0
            || self.scan_bytes > MAX_CAS_INLINE_BYTES
            || self.result_bytes == 0
            || self.result_bytes > self.scan_bytes
            || !(1..=MAX_CHUNKS).contains(&self.scan_chunks)
            || !(1..=MAX_HITS).contains(&self.result_chunks)
            || self.result_chunks > self.scan_chunks
        {
            return Err(StoreError::CasLimit);
        }
        Ok(())
    }
}
#[derive(Debug, Clone, PartialEq)]
pub struct RankedHit {
    pub source: RetrievalHead,
    pub ordinal: u64,
    pub chunk: RetrievalChunk,
    pub score: f64,
}
/// Metadata only. Private scope and allowlist prevent caller substitution.
#[derive(Debug)]
pub struct RankedSelection {
    uid: u32,
    owner_id: String,
    scope: PreferenceScope,
    workspace: WorkspaceSnapshot,
    allowed: Vec<RetrievalHead>,
    limits: RetrievalSearchLimits,
    hits: Vec<RankedHit>,
    scanned_chunks: usize,
    selected_bytes: u64,
    omitted: usize,
}
impl RankedSelection {
    pub fn hits(&self) -> &[RankedHit] {
        &self.hits
    }
    pub fn selected_bytes(&self) -> u64 {
        self.selected_bytes
    }
    pub fn scanned_chunks(&self) -> usize {
        self.scanned_chunks
    }
    pub fn omitted_matches(&self) -> usize {
        self.omitted
    }
    pub fn workspace(&self) -> &WorkspaceSnapshot {
        &self.workspace
    }
}
/// Plaintext deliberately has no Debug/Clone/serde.
pub struct RankedFragment {
    pub hit: RankedHit,
    text: String,
}
impl RankedFragment {
    pub fn text(&self) -> &str {
        &self.text
    }
}
struct SourceMeta {
    attachment: String,
    derivative: Option<String>,
    chunks: Vec<RetrievalChunk>,
}
fn words(s: &str) -> impl Iterator<Item = &str> {
    s.split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|w| !w.is_empty())
}
fn query_terms(query: &str) -> Result<Vec<String>> {
    if query.len() > 1024 || query.chars().any(char::is_control) {
        return Err(StoreError::RetrievalTransition);
    }
    let terms: BTreeSet<_> = words(query).map(str::to_lowercase).collect();
    if terms.is_empty() || terms.len() > MAX_TERMS {
        return Err(StoreError::RetrievalTransition);
    }
    Ok(terms.into_iter().collect())
}
fn check_allowlist(
    allowed: &[RetrievalHead],
    snapshot: &WorkspaceSnapshot,
    limits: RetrievalSearchLimits,
) -> Result<()> {
    limits.validate()?;
    if allowed.len() > MAX_SOURCES {
        return Err(StoreError::CasLimit);
    }
    let mut ids = BTreeSet::new();
    let mut bytes = 0u64;
    for h in allowed {
        if !valid_id(&h.source_id)
            || h.revision == 0
            || !valid_hash(&h.source_hash)
            || h.workspace_revision_hash != snapshot.manifest_hash
            || !ids.insert(&h.source_id)
        {
            return Err(StoreError::RetrievalTransition);
        }
        bytes = bytes.checked_add(h.bytes).ok_or(StoreError::CasLimit)?;
        if bytes > limits.scan_bytes {
            return Err(StoreError::CasLimit);
        }
    }
    Ok(())
}
async fn source_meta_on(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    scope: &PreferenceScope,
    snapshot: &WorkspaceSnapshot,
    head: &RetrievalHead,
) -> Result<SourceMeta> {
    let (kind, id) = scope.parts();
    let row:Option<(String,Option<String>,i64)>=sqlx::query_as("SELECT r.attachment_id,r.derivative_id,z.chunk_count FROM retrieval_bound_current_source c JOIN retrieval_source_revision r USING(owner_id,scope_kind,scope_id,source_id,revision_no) JOIN retrieval_source_seal z USING(owner_id,scope_kind,scope_id,source_id,revision_no) WHERE c.owner_id=? AND c.scope_kind=? AND c.scope_id=? AND c.source_id=? AND c.revision_no=? AND c.source_hash=? AND c.workspace_revision_hash=? AND c.bytes=? AND c.workspace_id=? AND c.workspace_revision_id=?")
        .bind(owner).bind(kind).bind(id).bind(&head.source_id).bind(int(head.revision)?).bind(head.source_hash.as_slice()).bind(head.workspace_revision_hash.as_slice()).bind(int(head.bytes)?).bind(&snapshot.workspace_id).bind(&snapshot.head.id).fetch_optional(&mut **tx).await?;
    let (attachment, derivative, count) = row.ok_or(StoreError::RetrievalTransition)?;
    if !(0..=1024).contains(&count)
        || !valid_id(&attachment)
        || derivative.as_deref().is_some_and(|s| !valid_id(s))
    {
        return Err(StoreError::Integrity);
    }
    let rows:Vec<(i64,i64,i64,i64,i64,Vec<u8>)>=sqlx::query_as("SELECT ordinal,start_byte,end_byte,start_line,end_line,chunk_hash FROM retrieval_chunk WHERE owner_id=? AND scope_kind=? AND scope_id=? AND source_id=? AND revision_no=? ORDER BY ordinal LIMIT 1025")
        .bind(owner).bind(kind).bind(id).bind(&head.source_id).bind(int(head.revision)?).fetch_all(&mut **tx).await?;
    if rows.len() != count as usize || (head.bytes == 0) != rows.is_empty() {
        return Err(StoreError::Integrity);
    }
    let mut chunks = Vec::with_capacity(rows.len());
    let mut offset = 0u64;
    let mut line = 1u64;
    for (ordinal, start, end, first, last, hash) in rows {
        let c = RetrievalChunk {
            start_byte: uint(start)?,
            end_byte: uint(end)?,
            start_line: uint(first)?,
            end_line: uint(last)?,
            hash: decode_hash(hash)?,
        };
        if ordinal != chunks.len() as i64 + 1
            || c.start_byte != offset
            || c.end_byte <= offset
            || c.end_byte > head.bytes
            || c.start_line != line
            || c.end_line < line
        {
            return Err(StoreError::Integrity);
        }
        offset = c.end_byte;
        line = c.end_line.checked_add(1).ok_or(StoreError::Integrity)?;
        chunks.push(c);
    }
    if offset != head.bytes {
        return Err(StoreError::Integrity);
    }
    Ok(SourceMeta {
        attachment,
        derivative,
        chunks,
    })
}
async fn validate_sources(
    db: &Instance,
    uid: u32,
    scope: &PreferenceScope,
    snapshot: &WorkspaceSnapshot,
    allowed: &[RetrievalHead],
    limits: RetrievalSearchLimits,
) -> Result<(String, Vec<SourceMeta>)> {
    if matches!(scope, PreferenceScope::Global) {
        return Err(StoreError::RetrievalTransition);
    }
    check_allowlist(allowed, snapshot, limits)?;
    let mut tx = db.pool.begin().await?;
    let owner_id = owner(&mut tx, uid, scope).await?;
    if current_workspace_snapshot_on(&mut tx, &owner_id, scope)
        .await?
        .as_ref()
        != Some(snapshot)
    {
        return Err(StoreError::RetrievalTransition);
    }
    let mut metas = Vec::with_capacity(allowed.len());
    let mut count = 0usize;
    for head in allowed {
        let m = source_meta_on(&mut tx, &owner_id, scope, snapshot, head).await?;
        count = count
            .checked_add(m.chunks.len())
            .ok_or(StoreError::CasLimit)?;
        if count > limits.scan_chunks {
            return Err(StoreError::CasLimit);
        }
        metas.push(m);
    }
    tx.commit().await?;
    Ok((owner_id, metas))
}
fn chunk_text<'a>(text: &'a str, c: &RetrievalChunk) -> Result<&'a str> {
    let start = usize::try_from(c.start_byte).map_err(|_| StoreError::AttachmentContent)?;
    let end = usize::try_from(c.end_byte).map_err(|_| StoreError::AttachmentContent)?;
    let part = text.get(start..end).ok_or(StoreError::AttachmentContent)?;
    let digest: [u8; 32] = Sha256::digest(part.as_bytes()).into();
    if digest != c.hash
        || part.is_empty()
        || (start > 0 && text.as_bytes().get(start - 1) != Some(&b'\n'))
        || (end < text.len() && !part.ends_with('\n'))
        || part.split_inclusive('\n').count() as u64 != c.end_line - c.start_line + 1
    {
        return Err(StoreError::AttachmentContent);
    }
    Ok(part)
}
async fn read_source(
    db: &Instance,
    uid: u32,
    scope: &PreferenceScope,
    head: &RetrievalHead,
    meta: &SourceMeta,
) -> Result<String> {
    // Read and hash each complete source once, not once per chunk.
    let (reference, hash) = db
        .attachment_blob(
            uid,
            scope,
            &meta.attachment,
            meta.derivative.as_deref(),
            true,
        )
        .await?;
    if hash != head.source_hash {
        return Err(StoreError::RetrievalTransition);
    }
    let data = db
        .read_attachment_cas_bytes(
            uid,
            scope,
            &CasObject {
                namespace: CasNamespace::Attachment,
                id: reference,
            },
            hash,
            head.bytes,
        )
        .await?;
    if data.len() as u64 != head.bytes {
        return Err(StoreError::AttachmentContent);
    }
    let text = String::from_utf8(data).map_err(|_| StoreError::AttachmentContent)?;
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(StoreError::AttachmentContent);
    }
    // Full contiguous coverage was checked in SQL metadata. This verifies
    // every physical digest and line boundary with linear work in source bytes.
    for c in &meta.chunks {
        chunk_text(&text, c)?;
    }
    Ok(text)
}
struct Doc {
    source: usize,
    chunk: usize,
    len: u64,
    tf: Vec<u64>,
}
fn score(doc: &Doc, df: &[u64], n: u64, average: f64) -> f64 {
    // Standard BM25, fixed laboratory constants k1=1.2 and b=0.75.
    // These are not learned or benchmarked ranking parameters.
    let norm = 1.2 * (0.25 + 0.75 * (doc.len as f64 / average));
    doc.tf
        .iter()
        .zip(df)
        .filter(|(tf, _)| **tf > 0)
        .map(|(tf, df)| {
            let idf = (1.0 + ((n - *df) as f64 + 0.5) / (*df as f64 + 0.5)).ln();
            let tf = *tf as f64;
            idf * (tf * 2.2) / (tf + norm)
        })
        .sum()
}
impl Instance {
    /// Search only the supplied exact source heads. Empty list searches
    /// nothing; invalid, missing, revoked or replaced sources fail the whole
    /// request. Scores describe this corpus only. Results contain no text.
    pub async fn search_ranked_text(
        &self,
        uid: u32,
        scope: &PreferenceScope,
        snapshot: &WorkspaceSnapshot,
        allowed: &[RetrievalHead],
        query: &str,
        limits: RetrievalSearchLimits,
    ) -> Result<RankedSelection> {
        let terms = query_terms(query)?;
        let (owner_id, metas) =
            validate_sources(self, uid, scope, snapshot, allowed, limits).await?;
        let mut docs = Vec::new();
        let mut total_words = 0u64;
        let mut df = vec![0u64; terms.len()];
        let term_index: BTreeMap<&str, usize> = terms
            .iter()
            .enumerate()
            .map(|(i, s)| (s.as_str(), i))
            .collect();
        for (source, (head, meta)) in allowed.iter().zip(&metas).enumerate() {
            let text = read_source(self, uid, scope, head, meta).await?;
            for (chunk, c) in meta.chunks.iter().enumerate() {
                let part = chunk_text(&text, c)?;
                let mut len = 0u64;
                let mut tf = vec![0u64; terms.len()];
                for w in words(part) {
                    len += 1;
                    if let Some(i) = term_index.get(w.to_lowercase().as_str()) {
                        tf[*i] += 1;
                    }
                }
                total_words += len;
                for (i, t) in tf.iter().enumerate() {
                    if *t > 0 {
                        df[i] += 1;
                    }
                }
                docs.push(Doc {
                    source,
                    chunk,
                    len,
                    tf,
                });
            }
        }
        let scanned_chunks = docs.len();
        let average = if docs.is_empty() || total_words == 0 {
            1.0
        } else {
            total_words as f64 / docs.len() as f64
        };
        let n = docs.len() as u64;
        let mut candidates = Vec::new();
        for d in &docs {
            if d.tf.iter().all(|n| *n == 0) {
                continue;
            }
            let value = score(d, &df, n, average);
            if !value.is_finite() || value <= 0.0 {
                return Err(StoreError::Integrity);
            }
            candidates.push(RankedHit {
                source: allowed[d.source].clone(),
                ordinal: d.chunk as u64 + 1,
                chunk: metas[d.source].chunks[d.chunk].clone(),
                score: value,
            });
        }
        candidates.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.source.source_id.cmp(&b.source.source_id))
                .then_with(|| a.ordinal.cmp(&b.ordinal))
        });
        let mut hits = Vec::new();
        let mut selected_bytes = 0u64;
        let mut omitted = 0usize;
        for hit in candidates {
            let size = hit.chunk.end_byte - hit.chunk.start_byte;
            if hits.len() >= limits.result_chunks || size > limits.result_bytes - selected_bytes {
                omitted += 1;
                continue;
            }
            selected_bytes += size;
            hits.push(hit);
        }
        let (current_owner, _) =
            validate_sources(self, uid, scope, snapshot, allowed, limits).await?;
        if current_owner != owner_id {
            return Err(StoreError::RetrievalTransition);
        }
        Ok(RankedSelection {
            uid,
            owner_id,
            scope: scope.clone(),
            workspace: snapshot.clone(),
            allowed: allowed.to_vec(),
            limits,
            hits,
            scanned_chunks,
            selected_bytes,
            omitted,
        })
    }
    /// Recheck entire corpus identity (including unselected sources), exact
    /// scope and workspace before and after reads. No fallback or implicit
    /// permission; caller must use current grants and not cache as authority.
    pub async fn materialize_ranked_text(
        &self,
        uid: u32,
        scope: &PreferenceScope,
        allowed: &[RetrievalHead],
        selection: &RankedSelection,
    ) -> Result<Vec<RankedFragment>> {
        if uid != selection.uid
            || scope != &selection.scope
            || allowed != selection.allowed.as_slice()
        {
            return Err(StoreError::RetrievalTransition);
        }
        let (owner_id, metas) = validate_sources(
            self,
            uid,
            scope,
            &selection.workspace,
            allowed,
            selection.limits,
        )
        .await?;
        if owner_id != selection.owner_id {
            return Err(StoreError::RetrievalTransition);
        }
        let mut result: BTreeMap<usize, RankedFragment> = BTreeMap::new();
        for (head, meta) in allowed.iter().zip(&metas) {
            if !selection.hits.iter().any(|h| &h.source == head) {
                continue;
            }
            let text = read_source(self, uid, scope, head, meta).await?;
            for (i, hit) in selection
                .hits
                .iter()
                .enumerate()
                .filter(|(_, h)| h.source == *head)
            {
                let index =
                    usize::try_from(hit.ordinal.checked_sub(1).ok_or(StoreError::Integrity)?)
                        .map_err(|_| StoreError::Integrity)?;
                if meta.chunks.get(index) != Some(&hit.chunk) {
                    return Err(StoreError::RetrievalTransition);
                }
                let fragment = chunk_text(&text, &hit.chunk)?;
                result.insert(
                    i,
                    RankedFragment {
                        hit: hit.clone(),
                        text: fragment.to_owned(),
                    },
                );
            }
        }
        let (current_owner, _) = validate_sources(
            self,
            uid,
            scope,
            &selection.workspace,
            allowed,
            selection.limits,
        )
        .await?;
        if current_owner != owner_id || result.len() != selection.hits.len() {
            return Err(StoreError::RetrievalTransition);
        }
        Ok(result.into_values().collect())
    }
}
