//! Bounded BM25 over host-authorized text in the current conversation.
//! No persistent plaintext index, embeddings, export or automatic inclusion.
//! Search/recovery metadata is private to the authorized host.
use super::{Availability, Change, Grant, Preview, Session, assembly::ContentSource};
use crate::{Activity, Category, Error, Hash, Scope, idle};
use ai_domain::EvidenceId;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

const MAX_QUERY_BYTES: usize = 4096;
const MAX_TERM_BYTES: usize = 128;
const MAX_QUERY_TERMS: usize = 64;
const MAX_CORPUS_BYTES: usize = 16 * 1024 * 1024;
const MAX_DOCUMENTS: usize = crate::MAX_ITEMS;
const MAX_HITS: usize = 256;

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub document_bytes: usize,
    pub corpus_bytes: usize,
    pub documents: usize,
    pub hits: usize,
}
impl Limits {
    fn validate(self) -> Result<(), Error> {
        if self.document_bytes == 0
            || self.document_bytes > self.corpus_bytes
            || self.corpus_bytes > MAX_CORPUS_BYTES
            || !(1..=MAX_DOCUMENTS).contains(&self.documents)
            || !(1..=MAX_HITS).contains(&self.hits)
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}
#[derive(Debug, Clone)]
pub struct Hit {
    pub id: String,
    pub content: Hash,
    pub availability: Availability,
    /// Lexical relevance only, not a model score or authority.
    pub bm25: f64,
    pub matched_terms: usize,
}
pub struct Results {
    scope: Scope,
    instance: u64,
    snapshot: Hash,
    hits: Vec<Hit>,
    omitted: usize,
}
impl Results {
    pub fn hits(&self) -> &[Hit] {
        &self.hits
    }
    pub fn omitted(&self) -> usize {
        self.omitted
    }
}
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|w| !w.is_empty())
}
fn normalized(word: &str) -> Option<String> {
    if word.len() > MAX_TERM_BYTES {
        return None;
    }
    let lower = word.to_lowercase();
    (lower.len() <= MAX_TERM_BYTES).then_some(lower)
}
fn query_terms(query: &str) -> Result<BTreeSet<String>, Error> {
    if query.len() > MAX_QUERY_BYTES || query.chars().any(|c| c.is_control() && !c.is_whitespace())
    {
        return Err(Error::Invalid);
    }
    let terms: BTreeSet<_> = words(query)
        .map(|w| normalized(w).ok_or(Error::Invalid))
        .collect::<Result<_, _>>()?;
    if terms.is_empty() || terms.len() > MAX_QUERY_TERMS {
        return Err(Error::Invalid);
    }
    Ok(terms)
}
struct Document {
    id: String,
    length: usize,
    frequency: BTreeMap<String, usize>,
}
fn text_category(category: Category) -> bool {
    matches!(
        category,
        Category::History
            | Category::File
            | Category::Memory
            | Category::Summary
            | Category::ProjectInstructions
            | Category::Skill
            | Category::User
            | Category::Objective
    )
}
impl Session {
    fn recall_grants(&self, grants: &[Grant]) -> Result<BTreeSet<String>, Error> {
        if grants.len() > MAX_DOCUMENTS {
            return Err(Error::Capacity);
        }
        let mut ids = BTreeSet::new();
        let mut evidence = BTreeSet::new();
        for grant in grants {
            let item = self.ledger.items.get(&grant.id).ok_or(Error::Missing)?;
            if item.content != grant.content || self.stale(&grant.id)? {
                return Err(Error::Stale);
            }
            if !ids.insert(grant.id.clone()) || !evidence.insert(grant.evidence.as_str()) {
                return Err(Error::Duplicate);
            }
        }
        Ok(ids)
    }

    /// The caller explicitly grants the entire eligible corpus. All grants
    /// and byte ceilings are checked before reading any document. A failure
    /// returns no partial results, and non-granted items cannot affect IDF.
    pub fn search_recall(
        &self,
        scope: &Scope,
        grants: &[Grant],
        query: &str,
        source: &mut impl ContentSource,
        limits: Limits,
        activity: Activity,
    ) -> Result<Results, Error> {
        idle(activity)?;
        if scope != &self.ledger.scope {
            return Err(Error::Protected);
        }
        limits.validate()?;
        let terms = query_terms(query)?;
        let allowed = self.recall_grants(grants)?;
        if allowed.len() > limits.documents {
            return Err(Error::Capacity);
        }
        let mut total_bytes = 0usize;
        for id in &allowed {
            let item = self.ledger.items.get(id).ok_or(Error::Missing)?;
            if !text_category(item.category) {
                return Err(Error::Protected);
            }
            let size = usize::try_from(item.bytes).map_err(|_| Error::Capacity)?;
            total_bytes = total_bytes.checked_add(size).ok_or(Error::Overflow)?;
            if size > limits.document_bytes || total_bytes > limits.corpus_bytes {
                return Err(Error::Capacity);
            }
        }
        let mut docs = Vec::with_capacity(allowed.len());
        let mut df: BTreeMap<String, usize> = BTreeMap::new();
        let mut total_length = 0usize;
        for id in self.order.iter().filter(|id| allowed.contains(*id)) {
            let item = self.ledger.items.get(id).ok_or(Error::Missing)?;
            let size = usize::try_from(item.bytes).map_err(|_| Error::Capacity)?;
            let bytes = source.read(scope, item, size)?;
            let hash: Hash = Sha256::digest(&bytes).into();
            if bytes.len() != size || hash != item.content {
                return Err(Error::Stale);
            }
            let text = std::str::from_utf8(&bytes).map_err(|_| Error::Invalid)?;
            let mut frequency = BTreeMap::new();
            let mut length = 0usize;
            for word in words(text) {
                length += 1;
                if let Some(term) = normalized(word) {
                    if terms.contains(&term) {
                        *frequency.entry(term).or_insert(0usize) += 1;
                    }
                }
            }
            for term in frequency.keys() {
                *df.entry(term.clone()).or_default() += 1;
            }
            total_length = total_length.checked_add(length).ok_or(Error::Overflow)?;
            docs.push(Document {
                id: id.clone(),
                length,
                frequency,
            });
        }
        let n = docs.len() as f64;
        let avg = if docs.is_empty() {
            1.0
        } else {
            (total_length as f64 / n).max(1.0)
        };
        let ranks: BTreeMap<_, _> = self
            .rank(&[])?
            .into_iter()
            .map(|r| (r.id.clone(), r))
            .collect();
        let mut hits = Vec::new();
        // Standard BM25, fixed local laboratory parameters.
        let (k1, b) = (1.2, 0.75);
        for doc in docs {
            if doc.frequency.is_empty() {
                continue;
            }
            let mut score = 0.0;
            for (term, frequency) in &doc.frequency {
                let d = *df.get(term).ok_or(Error::Missing)? as f64;
                let idf = (1.0 + (n - d + 0.5) / (d + 0.5)).ln();
                let tf = *frequency as f64;
                score +=
                    idf * tf * (k1 + 1.0) / (tf + k1 * (1.0 - b + b * doc.length as f64 / avg));
            }
            let item = self.ledger.items.get(&doc.id).ok_or(Error::Missing)?;
            let rank = ranks.get(&doc.id).ok_or(Error::Missing)?;
            hits.push((
                Hit {
                    id: doc.id,
                    content: item.content,
                    availability: rank.availability,
                    bm25: score,
                    matched_terms: doc.frequency.len(),
                },
                rank.priority,
                rank.last_used_turn,
            ));
        }
        // Stable sort preserves original ledger order for equal scores.
        hits.sort_by(|a, b| {
            b.0.bm25
                .total_cmp(&a.0.bm25)
                .then_with(|| b.1.cmp(&a.1))
                .then_with(|| b.2.cmp(&a.2))
        });
        let omitted = hits.len().saturating_sub(limits.hits);
        hits.truncate(limits.hits);
        Ok(Results {
            scope: scope.clone(),
            instance: self.instance,
            snapshot: self.current().fingerprint(),
            hits: hits.into_iter().map(|(hit, _, _)| hit).collect(),
            omitted,
        })
    }

    /// Explicit selection only. Expanding one summarized source restores
    /// its entire original summary group; all dependencies and restored
    /// originals must have fresh grants. No automatic eviction to make room.
    /// The returned ordinary Preview still requires a measured commit.
    pub fn preview_recall(
        &self,
        results: &Results,
        ids: &[String],
        grants: &[Grant],
        evidence: EvidenceId,
        activity: Activity,
    ) -> Result<Preview, Error> {
        idle(activity)?;
        if results.scope != self.ledger.scope
            || results.instance != self.instance
            || results.snapshot != self.current().fingerprint()
        {
            return Err(Error::Stale);
        }
        if ids.is_empty() || ids.len() > MAX_HITS {
            return Err(Error::Capacity);
        }
        let granted = self.recall_grants(grants)?;
        let active = self.active_set();
        let mut coverage = BTreeMap::new();
        for id in &active {
            let item = self.ledger.items.get(id).ok_or(Error::Missing)?;
            if item.category == Category::Summary {
                for source in &item.sources {
                    if coverage.insert(source.clone(), id.clone()).is_some() {
                        return Err(Error::Protected);
                    }
                }
            }
        }
        let mut selected = BTreeSet::new();
        let mut queue = Vec::new();
        for id in ids {
            let hit = results
                .hits
                .iter()
                .find(|h| &h.id == id)
                .ok_or(Error::Missing)?;
            if !selected.insert(id.clone()) {
                return Err(Error::Duplicate);
            }
            if active.contains(id)
                || !granted.contains(id)
                || self.stale(id)?
                || self
                    .ledger
                    .items
                    .get(id)
                    .is_none_or(|i| i.content != hit.content)
            {
                return Err(Error::Protected);
            }
            queue.push(id.clone());
        }
        let mut restored = BTreeSet::new();
        let mut expanded = BTreeSet::new();
        while let Some(id) = queue.pop() {
            if active.contains(&id) || !restored.insert(id.clone()) {
                continue;
            }
            if !granted.contains(&id) || self.stale(&id)? {
                return Err(Error::Protected);
            }
            let item = self.ledger.items.get(&id).ok_or(Error::Missing)?;
            if item.category == Category::Summary {
                return Err(Error::Protected);
            }
            let hint = self.hints.get(&id).ok_or(Error::Missing)?;
            queue.extend(hint.dependencies.iter().cloned());
            if let Some(summary_id) = coverage.get(&id) {
                if expanded.insert(summary_id.clone()) {
                    let summary = self.ledger.items.get(summary_id).ok_or(Error::Missing)?;
                    queue.extend(summary.sources.iter().cloned());
                }
            }
        }
        let mut changes = Vec::new();
        for id in &self.order {
            if expanded.contains(id) {
                changes.push(Change::ExpandSummary(id.clone()));
            }
            if restored.contains(id) && !coverage.contains_key(id) {
                changes.push(Change::Restore(id.clone()));
            }
        }
        self.preview(self.review(changes, evidence)?, activity)
    }
}
