//! F09 host-fed change hints and deterministic reconciliation. No OS watcher,
//! filesystem paths, authority issuance, automatic indexing or background work.
use crate::{
    Scope,
    retrieval::{Label, SourceRef},
};
use std::collections::{BTreeMap, BTreeSet};
const MAX_ITEMS: usize = 4096;
pub const CONTRACT_VERSION: u16 = 1;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Denied,
    Stale,
    Capacity,
    Overflow,
    Cancelled,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HintKind {
    Changed,
    Removed,
    Renamed,
    Overflow,
}
pub struct Hint<'a> {
    pub sequence: u64,
    pub kind: HintKind,
    pub label: Option<&'a Label>,
    pub renamed_to: Option<&'a Label>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Work {
    Dirty(Vec<Label>),
    FullRescan,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Batch {
    scope: Scope,
    generation: u64,
    work: Work,
}
impl Batch {
    pub fn scope(&self) -> &Scope {
        &self.scope
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn work(&self) -> &Work {
        &self.work
    }
}
pub struct Queue {
    scope: Scope,
    cap: usize,
    last_sequence: u64,
    generation: u64,
    dirty: BTreeSet<Label>,
    rescan: bool,
}
impl Queue {
    pub fn new(scope: Scope, cap: usize, last_sequence: u64) -> Result<Self, Error> {
        if !(1..=MAX_ITEMS).contains(&cap) {
            return Err(Error::Invalid);
        }
        Ok(Self {
            scope,
            cap,
            last_sequence,
            generation: 0,
            dirty: BTreeSet::new(),
            rescan: false,
        })
    }
    /// Only hints. A gap or overflow invalidates the incremental inventory.
    /// Rename dirties both old and new labels; no guessed identity continuity.
    pub fn push(&mut self, scope: &Scope, h: Hint<'_>) -> Result<(), Error> {
        if scope != &self.scope {
            return Err(Error::Denied);
        }
        if h.sequence <= self.last_sequence {
            return Err(Error::Stale);
        }
        match h.kind {
            HintKind::Changed | HintKind::Removed
                if h.label.is_some() && h.renamed_to.is_none() => {}
            HintKind::Renamed
                if h.label.is_some() && h.renamed_to.is_some() && h.label != h.renamed_to => {}
            HintKind::Overflow if h.label.is_none() && h.renamed_to.is_none() => {}
            _ => return Err(Error::Invalid),
        }
        let next = self.generation.checked_add(1).ok_or(Error::Overflow)?;
        if self.last_sequence.checked_add(1) != Some(h.sequence) || h.kind == HintKind::Overflow {
            self.rescan = true;
            self.dirty.clear();
        }
        if !self.rescan {
            if let Some(l) = h.label {
                self.dirty.insert(l.clone());
            }
            if let Some(l) = h.renamed_to {
                self.dirty.insert(l.clone());
            }
            if self.dirty.len() > self.cap {
                self.dirty.clear();
                self.rescan = true;
            }
        }
        self.generation = next;
        self.last_sequence = h.sequence;
        Ok(())
    }
    pub fn pending(&self, scope: &Scope) -> Result<Batch, Error> {
        if scope != &self.scope {
            return Err(Error::Denied);
        }
        Ok(Batch {
            scope: self.scope.clone(),
            generation: self.generation,
            work: if self.rescan {
                Work::FullRescan
            } else {
                Work::Dirty(self.dirty.iter().cloned().collect())
            },
        })
    }
    /// Acknowledge only after authoritative reconciliation and successful
    /// index updates. New hints during processing invalidate the old batch.
    pub fn acknowledge(&mut self, scope: &Scope, batch: &Batch) -> Result<(), Error> {
        if self.pending(scope)? != *batch {
            return Err(Error::Stale);
        }
        self.dirty.clear();
        self.rescan = false;
        Ok(())
    }
}
/// Host must attest a complete inventory of this exact scope for Full, or
/// a complete inventory for the exact dirty labels for Incremental.
#[derive(Debug, Clone, Copy)]
pub enum Coverage<'a> {
    Full,
    Incremental(&'a [Label]),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Add(SourceRef),
    Replace { old: SourceRef, new: SourceRef },
    Withdraw(SourceRef),
}
#[derive(Debug)]
pub struct Plan {
    pub changes: Vec<Change>,
    pub unchanged: usize,
}
fn map(input: &[SourceRef]) -> Result<BTreeMap<&Label, &SourceRef>, Error> {
    if input.len() > MAX_ITEMS {
        return Err(Error::Capacity);
    }
    let mut m = BTreeMap::new();
    for r in input {
        if m.insert(&r.label, r).is_some() {
            return Err(Error::Invalid);
        }
    }
    Ok(m)
}
/// Compare exact hashes, not mtimes. Missing from a *complete covered* scan
/// means withdrawal. Partial/unavailable scan must not call this function.
/// Result is a plan, not a transaction or a grant; recheck source hashes,
/// revisions and authority when applying to each index.
pub fn reconcile(
    scope: &Scope,
    inventory_scope: &Scope,
    coverage: Coverage<'_>,
    indexed: &[SourceRef],
    current: &[SourceRef],
    mut cancelled: impl FnMut() -> bool,
) -> Result<Plan, Error> {
    if scope != inventory_scope {
        return Err(Error::Denied);
    }
    let old = map(indexed)?;
    let new = map(current)?;
    let labels: BTreeSet<&Label> = match coverage {
        Coverage::Full => old.keys().chain(new.keys()).copied().collect(),
        Coverage::Incremental(dirty) => {
            if dirty.len() > MAX_ITEMS {
                return Err(Error::Capacity);
            }
            let set: BTreeSet<_> = dirty.iter().collect();
            if set.len() != dirty.len() || new.keys().any(|l| !set.contains(l)) {
                return Err(Error::Invalid);
            }
            set
        }
    };
    if labels.len() > MAX_ITEMS * 2 {
        return Err(Error::Capacity);
    }
    let mut plan = Plan {
        changes: Vec::new(),
        unchanged: 0,
    };
    if cancelled() {
        return Err(Error::Cancelled);
    }
    for label in labels {
        if cancelled() {
            return Err(Error::Cancelled);
        }
        match (old.get(label), new.get(label)) {
            (None, Some(n)) => plan.changes.push(Change::Add((*n).clone())),
            (Some(o), None) => plan.changes.push(Change::Withdraw((*o).clone())),
            (Some(o), Some(n)) if o != n => plan.changes.push(Change::Replace {
                old: (*o).clone(),
                new: (*n).clone(),
            }),
            (Some(_), Some(_)) => plan.unchanged += 1,
            (None, None) => {}
        }
    }
    Ok(plan)
}
