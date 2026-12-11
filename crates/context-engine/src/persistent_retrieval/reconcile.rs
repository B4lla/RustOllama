//! Host-driven atomic workspace cache reconciliation. The managed namespace
//! must be reserved by the host; attachment namespaces are not implicitly
//! managed. Input is a complete authorized scan for the batch coverage.
use super::*;
use crate::index_reconcile::{Batch, Work};

#[derive(Debug, Clone, Copy)]
pub enum IndexMode {
    Text(Chunking),
    #[cfg(feature = "syntax-lab")]
    Structured(Chunking, crate::structural_retrieval::Limits),
}
impl IndexMode {
    fn chunking(self) -> Chunking {
        match self {
            Self::Text(c) => c,
            #[cfg(feature = "syntax-lab")]
            Self::Structured(c, _) => c,
        }
    }
    fn structured(self) -> bool {
        match self {
            Self::Text(_) => false,
            #[cfg(feature = "syntax-lab")]
            Self::Structured(_, _) => true,
        }
    }
}
/// Relative label from a complete authoritative scan, exact indexed source
/// and current approved bytes. No Debug to avoid accidental payload logging.
pub struct Snapshot<'a> {
    pub relative: &'a Label,
    pub grant: Grant<'a>,
    pub text: &'a str,
    pub mode: IndexMode,
}
/// A complete scan of the requested coverage; never pass a failed/partial
/// read as a missing file. The namespace is a reserved logical prefix, not
/// an OS directory or an authorization credential.
pub struct Scan<'a> {
    pub scope: &'a Scope,
    pub namespace: &'a Label,
    pub batch: &'a Batch,
    pub snapshots: &'a [Snapshot<'a>],
}
#[derive(Debug)]
pub struct Applied {
    scope: Scope,
    batch: Batch,
    namespace: Label,
    revision: u64,
    known: Vec<Label>,
    inserted: usize,
    replaced: usize,
    withdrawn: usize,
    unchanged: usize,
}
impl Applied {
    pub fn scope(&self) -> &Scope {
        &self.scope
    }
    pub fn batch(&self) -> &Batch {
        &self.batch
    }
    pub fn namespace(&self) -> &Label {
        &self.namespace
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn known(&self) -> &[Label] {
        &self.known
    }
    pub fn inserted(&self) -> usize {
        self.inserted
    }
    pub fn replaced(&self) -> usize {
        self.replaced
    }
    /// Number of index rows removed, including stale derivatives but not
    /// direct rows replaced by a new snapshot.
    pub fn withdrawn(&self) -> usize {
        self.withdrawn
    }
    pub fn unchanged(&self) -> usize {
        self.unchanged
    }
}
fn qualified(namespace: &Label, relative: &Label) -> Result<Label> {
    Label::parse(&format!("{}/{}", namespace.as_str(), relative.as_str())).map_err(Error::Retrieval)
}
fn relative(namespace: &Label, label: &Label) -> Result<Option<Label>> {
    let Some(s) = label
        .as_str()
        .strip_prefix(namespace.as_str())
        .and_then(|s| s.strip_prefix('/'))
    else {
        return Ok(None);
    };
    Ok(Some(Label::parse(s).map_err(Error::Retrieval)?))
}
fn gate(
    cancelled: &mut impl FnMut() -> bool,
    still_current: &mut impl FnMut() -> bool,
) -> Result<()> {
    if cancelled() {
        return Err(Error::Cancelled);
    }
    if !still_current() {
        return Err(Error::Stale);
    }
    Ok(())
}
impl IndexDb {
    /// Apply all changes in one SQLite transaction. The host must attest
    /// scan coverage and recheck live grants/generation through still_current.
    /// Callback is a cooperative fence, not an OS/authenticated lease.
    /// Revocations outside this DB cannot be made atomic by this method.
    pub async fn reconcile_scan(
        &mut self,
        expected: u64,
        scan: Scan<'_>,
        mut still_current: impl FnMut() -> bool,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<Applied> {
        if scan.scope != &self.scope || scan.batch.scope() != scan.scope {
            return Err(Error::Denied);
        }
        if scan.snapshots.len() > self.limits.sources {
            return Err(Error::Capacity);
        }
        gate(&mut cancelled, &mut still_current)?;
        let dirty = match scan.batch.work() {
            Work::FullRescan => None,
            Work::Dirty(labels) => {
                if labels.len() > self.limits.sources {
                    return Err(Error::Capacity);
                }
                let set: BTreeSet<_> = labels.iter().cloned().collect();
                if set.len() != labels.len() {
                    return Err(Error::Invalid);
                }
                Some(set)
            }
        };
        let covered = |l: &Label| dirty.as_ref().is_none_or(|d| d.contains(l));
        let mut current = BTreeMap::new();
        let mut scanned_bytes = 0usize;
        for s in scan.snapshots {
            gate(&mut cancelled, &mut still_current)?;
            grant(scan.scope, &s.grant)?;
            let r = s.grant.reference;
            if !covered(s.relative)
                || r.indexed.label != qualified(scan.namespace, s.relative)?
                || r.indexed != r.original
                || r.provenance != [0; 32]
            {
                return Err(Error::Invalid);
            }
            if s.text.len() > self.limits.source_bytes {
                return Err(Error::Capacity);
            }
            scanned_bytes = scanned_bytes
                .checked_add(s.text.len())
                .ok_or(Error::Capacity)?;
            if scanned_bytes > self.limits.index_bytes {
                return Err(Error::Capacity);
            }
            if content_hash(s.text.as_bytes()) != r.indexed.hash {
                return Err(Error::Stale);
            }
            if s.text
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
            {
                return Err(Error::Invalid);
            }
            if current.insert(s.relative.clone(), s).is_some() {
                return Err(Error::Invalid);
            }
        }
        let mut tx = self.conn.begin().await?;
        expect_revision(&mut tx, self.binding, expected).await?;
        let rows:Vec<SourceRow>=sqlx::query_as("SELECT label,hash,original_label,original_hash,provenance,bytes,chunking FROM f09_source ORDER BY label LIMIT ?")
            .bind(num(self.limits.sources+1)?).fetch_all(&mut *tx).await?;
        if rows.len() > self.limits.sources {
            return Err(Error::Integrity);
        }
        let mut old = BTreeMap::new();
        let mut known = BTreeSet::new();
        let mut remove = BTreeSet::new();
        for row in rows {
            gate(&mut cancelled, &mut still_current)?;
            let (r, bytes, m) = decode(row)?;
            let Some(rel) = relative(scan.namespace, &r.original.label)? else {
                continue;
            };
            let direct = r.indexed == r.original && r.provenance == [0; 32];
            if direct {
                if !known.insert(rel.clone()) {
                    return Err(Error::Integrity);
                }
                if old.insert(rel.clone(), (r.clone(), bytes, m)).is_some() {
                    return Err(Error::Integrity);
                }
            }
            if covered(&rel)
                && current
                    .get(&rel)
                    .is_none_or(|s| s.grant.reference.original != r.original)
            {
                remove.insert(r.indexed.label.clone());
            }
        }
        // Keep unmanaged and unscanned direct labels; known contains the
        // complete managed direct inventory after this transaction.
        known.retain(|l| !covered(l) || current.contains_key(l));
        let mut prepared = Vec::new();
        let (mut inserted, mut replaced, mut unchanged) = (0, 0, 0);
        let mut replaced_labels = BTreeSet::new();
        for (rel, s) in &current {
            gate(&mut cancelled, &mut still_current)?;
            known.insert(rel.clone());
            let prior = old.get(rel);
            let mode = s.mode.chunking();
            if let Some((r, bytes, m)) = prior {
                let has_syntax: i64 =
                    sqlx::query_scalar("SELECT count(*) FROM f09_syntax WHERE label=?")
                        .bind(r.indexed.label.as_str())
                        .fetch_one(&mut *tx)
                        .await?;
                if r == s.grant.reference
                    && *bytes == s.text.len()
                    && *m == super::mode(mode)
                    && ((has_syntax == 1) == s.mode.structured())
                {
                    unchanged += 1;
                    continue;
                }
                remove.insert(r.indexed.label.clone());
                replaced_labels.insert(r.indexed.label.clone());
                replaced += 1;
            } else {
                // Do not overwrite a derivative or another namespace.
                if get(&mut tx, &s.grant.reference.indexed.label)
                    .await?
                    .is_some()
                {
                    return Err(Error::Stale);
                }
                inserted += 1;
            }
            let syntax = match s.mode {
                IndexMode::Text(_) => None,
                #[cfg(feature = "syntax-lab")]
                IndexMode::Structured(_, limits) => Some(prepare_syntax(
                    scan.scope,
                    &s.grant,
                    s.text,
                    limits,
                    &mut cancelled,
                )?),
            };
            prepared.push(prepare_source(
                scan.scope,
                self.limits,
                &s.grant,
                s.text,
                mode,
                syntax,
                &mut cancelled,
            )?);
        }
        let withdrawn = remove
            .len()
            .checked_sub(replaced_labels.len())
            .ok_or(Error::Integrity)?;
        if remove.is_empty() && prepared.is_empty() {
            gate(&mut cancelled, &mut still_current)?;
            tx.commit().await?;
            return Ok(Applied {
                scope: scan.scope.clone(),
                batch: scan.batch.clone(),
                namespace: scan.namespace.clone(),
                revision: expected,
                known: known.into_iter().collect(),
                inserted,
                replaced,
                withdrawn,
                unchanged,
            });
        }
        // Remove first so final-state capacities, not intermediate growth,
        // decide whether a complete replacement is possible.
        for label in &remove {
            gate(&mut cancelled, &mut still_current)?;
            erase(&mut tx, label).await?;
        }
        let (sources, bytes): (i64, i64) =
            sqlx::query_as("SELECT count(*),coalesce(sum(bytes),0) FROM f09_source")
                .fetch_one(&mut *tx)
                .await?;
        let chunks: i64 = sqlx::query_scalar("SELECT count(*) FROM f09_chunk")
            .fetch_one(&mut *tx)
            .await?;
        let symbols: i64 = sqlx::query_scalar("SELECT count(*) FROM f09_symbol")
            .fetch_one(&mut *tx)
            .await?;
        let (mut sources, mut bytes, mut chunks, mut symbols) =
            (size(sources)?, size(bytes)?, size(chunks)?, size(symbols)?);
        for item in &prepared {
            sources = sources.checked_add(1).ok_or(Error::Capacity)?;
            bytes = bytes.checked_add(item.text.len()).ok_or(Error::Capacity)?;
            chunks = chunks
                .checked_add(item.chunks.len())
                .ok_or(Error::Capacity)?;
            symbols = symbols
                .checked_add(item.syntax.as_ref().map_or(0, |s| s.symbols.len()))
                .ok_or(Error::Capacity)?;
            if sources > self.limits.sources
                || bytes > self.limits.index_bytes
                || chunks > self.limits.chunks
                || symbols > self.limits.chunks
            {
                return Err(Error::Capacity);
            }
        }
        for item in prepared {
            gate(&mut cancelled, &mut still_current)?;
            insert_prepared(&mut tx, item, &mut cancelled).await?;
        }
        gate(&mut cancelled, &mut still_current)?;
        let revision = bump(&mut tx, expected).await?;
        gate(&mut cancelled, &mut still_current)?;
        tx.commit().await?;
        Ok(Applied {
            scope: scan.scope.clone(),
            batch: scan.batch.clone(),
            namespace: scan.namespace.clone(),
            revision,
            known: known.into_iter().collect(),
            inserted,
            replaced,
            withdrawn,
            unchanged,
        })
    }
}
