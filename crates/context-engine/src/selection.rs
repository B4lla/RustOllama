//! F07a opt-in selection over the original Ledger. No tokenizer, prompt
//! bytes, provider, filesystem, persistence, secret scanner or authorization.
//! All metadata, classification and content receipts must be host-verified.
//! The caller owns a per-chat lease across preview, render and commit.
use super::{
    Activity, Binding, Budget, Category, Error, Hash, Item, Ledger, MAX_ITEMS, Receipt, Scope,
    Snapshot, View, idle, measured, snapshot, valid_item,
};
use ai_domain::EvidenceId;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::atomic::{AtomicU64, Ordering},
};

pub mod assembly;
pub mod checkpoint;
pub mod compaction;
pub mod configuration;
#[cfg(feature = "sqlite-store")]
pub mod content_store;
pub mod dashboard;
pub mod durable;
#[cfg(feature = "llama-http")]
pub mod llama_codec;
pub mod panel;
pub mod panel_view;
pub mod recall;
#[cfg(feature = "skill-panel")]
pub mod skill_panel;
#[cfg(feature = "sqlite-store")]
pub mod sqlite_store;

const MAX_DEPS: usize = 32;
const MAX_CHANGES: usize = 256;
const MAX_TERMS: usize = 64;
static NEXT: AtomicU64 = AtomicU64::new(1);

fn nonzero(h: Hash) -> bool {
    h != [0; 32]
}
fn optional(item: &Item, hint: &Hint) -> bool {
    hint.may_exclude
        && !item.critical
        && !item.pinned
        && matches!(
            item.category,
            Category::History
                | Category::File
                | Category::Attachment
                | Category::Memory
                | Category::Summary
        )
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    Low,
    Normal,
    High,
}
/// Relevance is not authority. Terms are host-supplied normalized labels
/// from the eligible content, not raw prompt or secrets. Dependencies refer
/// only to preceding original items and bind their immutable identities.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hint {
    pub id: String,
    pub content: Hash,
    pub revision: Option<Hash>,
    pub priority: Priority,
    pub last_used_turn: u64,
    pub dependencies: Vec<String>,
    pub terms: Vec<String>,
    pub may_exclude: bool,
    pub evidence: EvidenceId,
}
fn term(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && !s.chars().any(|c| c.is_control() || c.is_whitespace())
        && s.to_lowercase() == s
}
fn validate_hint(
    item: &Item,
    h: &Hint,
    preceding: &BTreeSet<String>,
    turn: u64,
) -> Result<(), Error> {
    if item.id != h.id
        || item.content != h.content
        || !nonzero(h.content)
        || h.revision.is_some_and(|r| !nonzero(r))
        || h.last_used_turn > turn
        || h.dependencies.len() > MAX_DEPS
        || h.terms.len() > MAX_TERMS
        || h.dependencies.iter().any(|d| !preceding.contains(d))
        || h.dependencies.iter().collect::<BTreeSet<_>>().len() != h.dependencies.len()
        || h.terms.iter().any(|s| !term(s))
        || h.terms.iter().collect::<BTreeSet<_>>().len() != h.terms.len()
        || (matches!(
            item.category,
            Category::File | Category::Evidence | Category::Revision
        ) && h.revision.is_none())
    {
        return Err(Error::Invalid);
    }
    Ok(())
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Availability {
    Active,
    Archived,
    Summarized,
    Stale,
    Protected,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ranked {
    pub id: String,
    pub category: Category,
    pub availability: Availability,
    pub matches: usize,
    pub priority: Priority,
    pub last_used_turn: u64,
    pub estimated_tokens: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Exclude(String),
    Restore(String),
    Pin(String),
    Unpin(String),
    ExpandSummary(String),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    pub base: Hash,
    pub instance: u64,
    pub revision: Hash,
    pub policy_revision: Hash,
    pub changes: Vec<Change>,
    pub evidence: EvidenceId,
}
#[derive(Debug)]
pub struct Preview {
    review: Review,
    next: Snapshot,
    pins: BTreeMap<String, bool>,
    excluded: Vec<String>,
    restored: Vec<String>,
    undo: bool,
}
impl Preview {
    pub fn snapshot(&self) -> &Snapshot {
        &self.next
    }
    pub fn excluded(&self) -> &[String] {
        &self.excluded
    }
    pub fn restored(&self) -> &[String] {
        &self.restored
    }
}
#[derive(Debug, Clone)]
pub struct Event {
    pub summary: Option<String>,
    pub before: Hash,
    pub after: Hash,
    pub before_tokens: Option<u64>,
    pub after_tokens: u64,
    pub excluded: Vec<String>,
    pub restored: Vec<String>,
    pub evidence: EvidenceId,
    pub undo: bool,
}
/// Private candidate from the existing summary engine, bound to this
/// session and its reviewed selection state.
#[derive(Debug)]
pub struct SummaryPreview {
    review: Review,
    inner: super::Preview,
    hint: Hint,
    position: usize,
}
impl SummaryPreview {
    pub fn snapshot(&self) -> &Snapshot {
        self.inner.snapshot()
    }
    pub fn summary(&self) -> Option<&Item> {
        self.inner.summary()
    }
}
struct Undo {
    active: Vec<String>,
    pins: BTreeMap<String, bool>,
}
/// Ordered immutable originals remain in the existing Ledger. This wrapper
/// deliberately protects non-optional categories and all tool call/results,
/// even closed ones. Reviewed summaries reuse Ledger; no automatic summary
/// generation or deletion of original content.
pub struct Session {
    ledger: Ledger,
    instance: u64,
    workspace_revision: Hash,
    policy_revision: Hash,
    turn: u64,
    order: Vec<String>,
    hints: BTreeMap<String, Hint>,
    undo: Option<Undo>,
    events: Vec<Event>,
}
impl Session {
    pub fn new(
        ledger: Ledger,
        workspace_revision: Hash,
        policy_revision: Hash,
        turn: u64,
        hints: Vec<Hint>,
    ) -> Result<Self, Error> {
        if !nonzero(workspace_revision)
            || !nonzero(policy_revision)
            || turn == 0
            || ledger.items.len() != ledger.current.active.len()
            || hints.len() != ledger.items.len()
        {
            return Err(Error::Invalid);
        }
        let mut map = BTreeMap::new();
        for hint in hints {
            if map.insert(hint.id.clone(), hint).is_some() {
                return Err(Error::Duplicate);
            }
        }
        let mut preceding = BTreeSet::new();
        for id in &ledger.current.active {
            let item = ledger.items.get(id).ok_or(Error::Missing)?;
            if item.category == Category::Summary {
                return Err(Error::Invalid);
            }
            validate_hint(item, map.get(id).ok_or(Error::Missing)?, &preceding, turn)?;
            preceding.insert(id.clone());
        }
        let instance = NEXT
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| Error::Overflow)?;
        let order = ledger.current.active.clone();
        Ok(Self {
            ledger,
            instance,
            workspace_revision,
            policy_revision,
            turn,
            order,
            hints: map,
            undo: None,
            events: Vec::new(),
        })
    }
    pub fn current(&self) -> &Snapshot {
        self.ledger.current()
    }
    pub fn view(&self) -> Result<View, Error> {
        self.ledger.view()
    }
    pub fn item(&self, id: &str) -> Option<&Item> {
        self.ledger.item(id)
    }
    pub fn history(&self) -> &[Event] {
        &self.events
    }
    pub fn instance(&self) -> u64 {
        self.instance
    }
    pub fn record_count(&mut self, receipt: Receipt) -> Result<(), Error> {
        self.ledger.record_count(receipt)
    }
    fn stale(&self, id: &str) -> Result<bool, Error> {
        Ok(self
            .hints
            .get(id)
            .ok_or(Error::Missing)?
            .revision
            .is_some_and(|r| r != self.workspace_revision))
    }
    fn active_set(&self) -> BTreeSet<String> {
        self.ledger.current.active.iter().cloned().collect()
    }
    /// Close all active dependencies in one pass over the exact ordered DAG.
    /// No implicit restore or removal: caller must review the entire change.
    fn covered(&self, active: &BTreeSet<String>) -> Result<BTreeSet<String>, Error> {
        let mut covered = BTreeSet::new();
        for id in active {
            let item = self.ledger.items.get(id).ok_or(Error::Missing)?;
            if item.category == Category::Summary {
                for source in &item.sources {
                    if active.contains(source)
                        || !covered.insert(source.clone())
                        || self
                            .ledger
                            .items
                            .get(source)
                            .is_none_or(|i| i.category != Category::History)
                        || self.stale(source)?
                    {
                        return Err(Error::Protected);
                    }
                }
            }
        }
        Ok(covered)
    }
    fn validate_active(
        &self,
        active: &BTreeSet<String>,
        pins: &BTreeMap<String, bool>,
    ) -> Result<(), Error> {
        self.covered(active)?;
        for id in &self.order {
            let item = self.ledger.items.get(id).ok_or(Error::Missing)?;
            let h = self.hints.get(id).ok_or(Error::Missing)?;
            let pinned = pins.get(id).copied().unwrap_or(item.pinned);
            if active.contains(id) {
                if self.stale(id)? {
                    return Err(Error::Stale);
                }
                if h.dependencies.iter().any(|d| !active.contains(d)) {
                    return Err(Error::Protected);
                }
            } else if pinned
                || item.critical
                || !h.may_exclude
                || !matches!(
                    item.category,
                    Category::History
                        | Category::File
                        | Category::Attachment
                        | Category::Memory
                        | Category::Summary
                )
            {
                return Err(Error::Protected);
            }
        }
        Ok(())
    }
    /// Stable ranking, not a token budget or an eviction decision. Exact
    /// normalized term matches, host priority, recency, then original order.
    /// Dependency-required items are marked protected regardless of score.
    pub fn rank(&self, terms: &[String]) -> Result<Vec<Ranked>, Error> {
        if terms.len() > MAX_TERMS
            || terms.iter().any(|s| !term(s))
            || terms.iter().collect::<BTreeSet<_>>().len() != terms.len()
        {
            return Err(Error::Invalid);
        }
        let query: BTreeSet<_> = terms.iter().collect();
        let active = self.active_set();
        // Ranking is useful even for a stale snapshot; do not make the
        // UI depend on successful prompt admission.
        let covered: BTreeSet<_> = active
            .iter()
            .filter_map(|id| self.ledger.items.get(id))
            .filter(|item| item.category == Category::Summary)
            .flat_map(|item| item.sources.iter().cloned())
            .collect();
        let mut required = BTreeSet::new();
        for id in self.order.iter().rev() {
            let item = self.ledger.items.get(id).ok_or(Error::Missing)?;
            let h = self.hints.get(id).ok_or(Error::Missing)?;
            if active.contains(id) && (!optional(item, h) || required.contains(id)) {
                required.insert(id.clone());
                required.extend(h.dependencies.iter().cloned());
            }
        }
        let mut rows = Vec::with_capacity(self.order.len());
        for id in &self.order {
            let item = self.ledger.items.get(id).ok_or(Error::Missing)?;
            let h = self.hints.get(id).ok_or(Error::Missing)?;
            let availability = if self.stale(id)? {
                Availability::Stale
            } else if required.contains(id) {
                Availability::Protected
            } else if active.contains(id) {
                Availability::Active
            } else if covered.contains(id) {
                Availability::Summarized
            } else {
                Availability::Archived
            };
            rows.push(Ranked {
                id: id.clone(),
                category: item.category,
                availability,
                matches: h.terms.iter().filter(|s| query.contains(s)).count(),
                priority: h.priority,
                last_used_turn: h.last_used_turn,
                estimated_tokens: super::amount(&item.tokens),
            });
        }
        rows.sort_by(|a, b| {
            let tier = |r: &Ranked| match r.availability {
                Availability::Protected => 0,
                Availability::Active | Availability::Archived | Availability::Summarized => 1,
                Availability::Stale => 2,
            };
            tier(a)
                .cmp(&tier(b))
                .then_with(|| b.matches.cmp(&a.matches))
                .then_with(|| b.priority.cmp(&a.priority))
                .then_with(|| b.last_used_turn.cmp(&a.last_used_turn))
        });
        Ok(rows)
    }
    pub fn review(&self, changes: Vec<Change>, evidence: EvidenceId) -> Result<Review, Error> {
        if changes.is_empty() || changes.len() > MAX_CHANGES {
            return Err(Error::Capacity);
        }
        Ok(Review {
            base: self.current().fingerprint(),
            instance: self.instance,
            revision: self.workspace_revision,
            policy_revision: self.policy_revision,
            changes,
            evidence,
        })
    }
    fn check_review(&self, r: &Review) -> Result<(), Error> {
        if r.base != self.current().fingerprint()
            || r.instance != self.instance
            || r.revision != self.workspace_revision
            || r.policy_revision != self.policy_revision
        {
            return Err(Error::Stale);
        }
        if self.events.iter().any(|e| e.evidence == r.evidence) {
            return Err(Error::Stale);
        }
        Ok(())
    }
    fn candidate(
        &self,
        review: Review,
        active: BTreeSet<String>,
        pins: BTreeMap<String, bool>,
        undo: bool,
    ) -> Result<Preview, Error> {
        self.validate_active(&active, &pins)?;
        let mut items = self.ledger.items.clone();
        for (id, pin) in &pins {
            items.get_mut(id).ok_or(Error::Missing)?.pinned = *pin;
        }
        let ordered = self
            .order
            .iter()
            .filter(|id| active.contains(*id))
            .cloned()
            .collect();
        let next = snapshot(
            &self.ledger.scope,
            self.ledger.binding,
            self.ledger.budget,
            self.ledger.next_revision()?,
            ordered,
            &items,
            None,
        )?;
        let old = self.active_set();
        let excluded = self
            .order
            .iter()
            .filter(|id| old.contains(*id) && !active.contains(*id))
            .cloned()
            .collect();
        let restored = self
            .order
            .iter()
            .filter(|id| !old.contains(*id) && active.contains(*id))
            .cloned()
            .collect();
        Ok(Preview {
            review,
            next,
            pins,
            excluded,
            restored,
            undo,
        })
    }
    /// Manual selection only, at most one selection and one pin operation
    /// per item; original order and all dependencies are preserved.
    pub fn preview(&self, review: Review, activity: Activity) -> Result<Preview, Error> {
        idle(activity)?;
        self.check_review(&review)?;
        if review.changes.is_empty() || review.changes.len() > MAX_CHANGES {
            return Err(Error::Capacity);
        }
        let mut active = self.active_set();
        let mut pins = BTreeMap::new();
        let mut selections = BTreeSet::new();
        for change in &review.changes {
            let id = match change {
                Change::Exclude(id)
                | Change::Restore(id)
                | Change::Pin(id)
                | Change::Unpin(id)
                | Change::ExpandSummary(id) => id,
            };
            let item = self.ledger.items.get(id).ok_or(Error::Missing)?;
            let hint = self.hints.get(id).ok_or(Error::Missing)?;
            match change {
                Change::Exclude(_) => {
                    if !selections.insert(id.clone()) || !active.remove(id) {
                        return Err(Error::Invalid);
                    }
                    if item.critical
                        || !hint.may_exclude
                        || !matches!(
                            item.category,
                            Category::History
                                | Category::File
                                | Category::Attachment
                                | Category::Memory
                                | Category::Summary
                        )
                    {
                        return Err(Error::Protected);
                    }
                }
                Change::Restore(_) => {
                    if !selections.insert(id.clone()) || !active.insert(id.clone()) {
                        return Err(Error::Invalid);
                    }
                }
                Change::ExpandSummary(_) => {
                    if item.category != Category::Summary
                        || !selections.insert(id.clone())
                        || !active.remove(id)
                    {
                        return Err(Error::Invalid);
                    }
                    for source in &item.sources {
                        if !selections.insert(source.clone()) || !active.insert(source.clone()) {
                            return Err(Error::Protected);
                        }
                    }
                }
                Change::Pin(_) | Change::Unpin(_) => {
                    let pin = matches!(change, Change::Pin(_));
                    if pin == item.pinned || pins.insert(id.clone(), pin).is_some() {
                        return Err(Error::Invalid);
                    }
                    if !pin && item.critical {
                        return Err(Error::Protected);
                    }
                }
            }
        }
        self.candidate(review, active, pins, false)
    }
    pub fn preview_undo(&self, evidence: EvidenceId, activity: Activity) -> Result<Preview, Error> {
        idle(activity)?;
        let u = self.undo.as_ref().ok_or(Error::Missing)?;
        let review = Review {
            base: self.current().fingerprint(),
            instance: self.instance,
            revision: self.workspace_revision,
            policy_revision: self.policy_revision,
            changes: Vec::new(),
            evidence,
        };
        self.check_review(&review)?;
        self.candidate(
            review,
            u.active.iter().cloned().collect(),
            u.pins.clone(),
            true,
        )
    }
    /// Exact rendered prompt receipt; never add estimated fragment counts.
    /// Exclusion-only reduction requires an actual decrease when a current
    /// measured receipt exists. Restoration must fit, including template.
    /// Host must separately revalidate access before actual assembly.
    pub fn commit(
        &mut self,
        p: Preview,
        after: Receipt,
        confirmed: bool,
        activity: Activity,
    ) -> Result<Event, Error> {
        idle(activity)?;
        self.check_review(&p.review)?;
        if !confirmed {
            return Err(Error::Protected);
        }
        if self.events.len() >= MAX_ITEMS {
            return Err(Error::Capacity);
        }
        if !nonzero(after.serialized_prompt) {
            return Err(Error::Invalid);
        }
        let after_tokens = measured(&after, &p.next)?;
        if after_tokens > self.ledger.budget.input_limit()? {
            return Err(Error::OverBudget);
        }
        let before_tokens = self
            .ledger
            .receipt
            .as_ref()
            .and_then(|r| measured(r, &self.ledger.current).ok());
        if !p.undo
            && !p.excluded.is_empty()
            && p.restored.is_empty()
            && before_tokens.is_some_and(|n| after_tokens >= n)
        {
            return Err(Error::NoReduction);
        }
        let mut old_pins = BTreeMap::new();
        for (id, pin) in &p.pins {
            let item = self.ledger.items.get_mut(id).ok_or(Error::Missing)?;
            old_pins.insert(id.clone(), item.pinned);
            item.pinned = *pin;
        }
        let event = Event {
            summary: None,
            before: self.current().fingerprint(),
            after: p.next.fingerprint(),
            before_tokens,
            after_tokens,
            excluded: p.excluded,
            restored: p.restored,
            evidence: p.review.evidence,
            undo: p.undo,
        };
        let previous = std::mem::replace(&mut self.ledger.current, p.next);
        self.undo = if p.undo {
            None
        } else {
            Some(Undo {
                active: previous.active,
                pins: old_pins,
            })
        };
        self.ledger.undo = None;
        self.ledger.receipt = Some(after);
        self.events.push(event.clone());
        Ok(event)
    }
    /// Reuse the legacy contiguous-history summary review. Additional
    /// dependency checks ensure no retained item loses a prerequisite.
    /// The host reviews summary content, confidentiality and semantic
    /// retention independently; this module never generates the summary.
    pub fn preview_summary(
        &self,
        summary: Item,
        evidence: EvidenceId,
        activity: Activity,
    ) -> Result<SummaryPreview, Error> {
        idle(activity)?;
        if !nonzero(summary.content) {
            return Err(Error::Invalid);
        }
        let review = Review {
            base: self.current().fingerprint(),
            instance: self.instance,
            revision: self.workspace_revision,
            policy_revision: self.policy_revision,
            changes: Vec::new(),
            evidence: evidence.clone(),
        };
        self.check_review(&review)?;
        self.validate_active(&self.active_set(), &BTreeMap::new())?;
        let sources: BTreeSet<_> = summary.sources.iter().cloned().collect();
        let first = summary.sources.first().ok_or(Error::Invalid)?;
        let position = self
            .order
            .iter()
            .position(|id| id == first)
            .ok_or(Error::Missing)?;
        let mut dependencies = BTreeSet::new();
        let mut revision = None;
        let mut priority = Priority::Low;
        let mut last_used_turn = 0;
        for id in &summary.sources {
            let item = self.ledger.items.get(id).ok_or(Error::Missing)?;
            let h = self.hints.get(id).ok_or(Error::Missing)?;
            if !optional(item, h) || item.category != Category::History || self.stale(id)? {
                return Err(Error::Protected);
            }
            if h.revision.is_some() {
                revision = h.revision;
            }
            priority = priority.max(h.priority);
            last_used_turn = last_used_turn.max(h.last_used_turn);
            dependencies.extend(
                h.dependencies
                    .iter()
                    .filter(|d| !sources.contains(*d))
                    .cloned(),
            );
        }
        for id in self.current().active() {
            if !sources.contains(id)
                && self
                    .hints
                    .get(id)
                    .ok_or(Error::Missing)?
                    .dependencies
                    .iter()
                    .any(|d| sources.contains(d))
            {
                return Err(Error::Protected);
            }
        }
        if dependencies.len() > MAX_DEPS {
            return Err(Error::Capacity);
        }
        let hint = Hint {
            id: summary.id.clone(),
            content: summary.content,
            revision,
            priority,
            last_used_turn,
            dependencies: dependencies.into_iter().collect(),
            terms: Vec::new(),
            may_exclude: true,
            evidence,
        };
        let inner = self
            .ledger
            .preview(summary, review.evidence.clone(), activity)?;
        Ok(SummaryPreview {
            review,
            inner,
            hint,
            position,
        })
    }
    /// Single commit path through Ledger for summary insertion, with one
    /// unified undo target. Original sources remain immutable and may be
    /// expanded explicitly later, even after append invalidates undo.
    pub fn commit_summary(
        &mut self,
        p: SummaryPreview,
        after: Receipt,
        min_reduction: u64,
        confirmed: bool,
        activity: Activity,
    ) -> Result<Event, Error> {
        idle(activity)?;
        self.check_review(&p.review)?;
        if !confirmed {
            return Err(Error::Protected);
        }
        if self.events.len() >= MAX_ITEMS {
            return Err(Error::Capacity);
        }
        if !nonzero(after.serialized_prompt) {
            return Err(Error::Invalid);
        }
        let summary = p.inner.summary().ok_or(Error::Missing)?;
        let id = summary.id.clone();
        let sources = summary.sources.clone();
        let previous = self.current().active.clone();
        let e = self
            .ledger
            .commit(p.inner, after, min_reduction, activity)?;
        self.order.insert(p.position, id.clone());
        self.hints.insert(id.clone(), p.hint);
        self.undo = Some(Undo {
            active: previous,
            pins: BTreeMap::new(),
        });
        self.ledger.undo = None;
        let event = Event {
            summary: Some(id.clone()),
            before: e.before,
            after: e.after,
            before_tokens: Some(e.before_tokens),
            after_tokens: e.after_tokens,
            excluded: sources,
            restored: vec![id],
            evidence: p.review.evidence,
            undo: false,
        };
        self.events.push(event.clone());
        Ok(event)
    }
    /// Append never discards later messages on undo. Keep dependency order
    /// even if a predecessor was archived; assembly will require recovery.
    pub fn append(
        &mut self,
        item: Item,
        hint: Hint,
        turn: u64,
        activity: Activity,
    ) -> Result<(), Error> {
        idle(activity)?;
        if turn < self.turn || !valid_item(&item) || item.category == Category::Summary {
            return Err(Error::Invalid);
        }
        let preceding = self.order.iter().cloned().collect();
        validate_hint(&item, &hint, &preceding, turn)?;
        let active = self.active_set();
        if hint.dependencies.iter().any(|d| !active.contains(d))
            || hint.revision.is_some_and(|r| r != self.workspace_revision)
        {
            return Err(Error::Stale);
        }
        self.ledger.append(item, activity)?;
        self.order.push(hint.id.clone());
        self.hints.insert(hint.id.clone(), hint);
        self.turn = turn;
        self.undo = None;
        Ok(())
    }
    /// A workspace/policy change invalidates all prior reviews and exact
    /// counts. Revision-scoped references are never relabeled current.
    /// Existing stale protected evidence blocks assembly rather than vanishes.
    pub fn update_revision(
        &mut self,
        workspace: Hash,
        policy: Hash,
        turn: u64,
        activity: Activity,
    ) -> Result<(), Error> {
        idle(activity)?;
        if !nonzero(workspace) || !nonzero(policy) || turn < self.turn {
            return Err(Error::Invalid);
        }
        if workspace == self.workspace_revision
            && policy == self.policy_revision
            && turn == self.turn
        {
            return Err(Error::Invalid);
        }
        let next = snapshot(
            &self.ledger.scope,
            self.ledger.binding,
            self.ledger.budget,
            self.ledger.next_revision()?,
            self.ledger.current.active.clone(),
            &self.ledger.items,
            None,
        )?;
        self.ledger.current = next;
        self.ledger.receipt = None;
        self.ledger.undo = None;
        self.undo = None;
        self.workspace_revision = workspace;
        self.policy_revision = policy;
        self.turn = turn;
        Ok(())
    }
    pub fn rebind(
        &mut self,
        binding: Binding,
        budget: Budget,
        activity: Activity,
    ) -> Result<(), Error> {
        self.ledger.rebind(binding, budget, activity)?;
        self.undo = None;
        Ok(())
    }
}
/// Host attests exact eligible content and current authorization, including
/// redaction and absence of secrets. Labels alone never authorize export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    pub id: String,
    pub content: Hash,
    pub evidence: EvidenceId,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssemblyReview {
    pub scope: Scope,
    pub instance: u64,
    pub snapshot: Hash,
    pub workspace_revision: Hash,
    pub policy_revision: Hash,
    pub binding: Binding,
    pub grants: Vec<Grant>,
    pub serialized_prompt: Hash,
    pub input_tokens: u64,
    pub count_evidence: EvidenceId,
    pub evidence: EvidenceId,
    pub issued_ms: u64,
    pub expires_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reference {
    pub id: String,
    pub content: Hash,
    pub category: Category,
    pub origin: EvidenceId,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assembly {
    pub snapshot: Hash,
    pub serialized_prompt: Hash,
    pub input_tokens: u64,
    pub output_reserve: u64,
    pub references: Vec<Reference>,
}
impl Session {
    /// Local-only reference plan. No external-provider export or prompt
    /// assembly here. Host must verify these grants and the rendered prompt
    /// atomically with dispatch; no plaintext is retained by this module.
    pub fn admit_local(
        &self,
        r: &AssemblyReview,
        now: u64,
        confirmed: bool,
        activity: Activity,
    ) -> Result<Assembly, Error> {
        idle(activity)?;
        if !confirmed
            || now < r.issued_ms
            || now >= r.expires_ms
            || r.expires_ms.saturating_sub(r.issued_ms) > 60_000
        {
            return Err(Error::Protected);
        }
        if r.scope != self.ledger.scope
            || r.instance != self.instance
            || r.snapshot != self.current().fingerprint()
            || r.workspace_revision != self.workspace_revision
            || r.policy_revision != self.policy_revision
            || r.binding != self.ledger.binding
        {
            return Err(Error::Stale);
        }
        let active = self.active_set();
        self.validate_active(&active, &BTreeMap::new())?;
        if r.grants.len() != active.len() {
            return Err(Error::Protected);
        }
        let mut seen = BTreeSet::new();
        let mut references = Vec::with_capacity(active.len());
        for (id, grant) in self.current().active().iter().zip(&r.grants) {
            let item = self.ledger.items.get(id).ok_or(Error::Missing)?;
            if &grant.id != id
                || grant.content != item.content
                || !seen.insert(grant.evidence.as_str())
                || grant.evidence == r.evidence
            {
                return Err(Error::Protected);
            }
            references.push(Reference {
                id: id.clone(),
                content: item.content,
                category: item.category,
                origin: item.origin.clone(),
            });
        }
        let receipt = self.ledger.receipt.as_ref().ok_or(Error::UnknownCount)?;
        let input_tokens = measured(receipt, self.current())?;
        if !nonzero(receipt.serialized_prompt) || input_tokens > self.ledger.budget.input_limit()? {
            return Err(Error::OverBudget);
        }
        if receipt.serialized_prompt != r.serialized_prompt
            || input_tokens != r.input_tokens
            || !matches!(&receipt.total,ai_domain::Observation::Measured{evidence,..} if evidence==&r.count_evidence)
        {
            return Err(Error::Stale);
        }
        Ok(Assembly {
            snapshot: r.snapshot,
            serialized_prompt: receipt.serialized_prompt,
            input_tokens,
            output_reserve: self.ledger.budget.output_reserve,
            references,
        })
    }
}
