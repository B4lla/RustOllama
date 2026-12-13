//! F07 laboratory: metadata-only context accounting. No tokenizer, prompt
//! assembly, model, persistence or provider calls. Receipts and classification
//! must come from a trusted host, never from model output.
use ai_domain::{ConversationId, EvidenceId, Observation, OwnerId, ProjectId, WorkspaceId};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub mod attachment_context;
pub mod attachment_draft;
#[cfg(feature = "export-lab")]
pub mod attachment_export;
#[cfg(feature = "journal-lab")]
pub mod attachment_journal;
pub mod attachment_lifecycle;
#[cfg(feature = "browser-context-lab")]
pub mod browser_ledger;
#[cfg(feature = "browser-context-lab")]
pub mod browser_session;
#[cfg(all(windows, feature = "browser-context-lab"))]
pub mod native_browser_confirmation;
pub mod diff_context;
pub mod document_attachments;
#[cfg(feature = "embedding-lab")]
pub mod embedding_vectors;
#[cfg(feature = "execution-attachments-lab")]
pub mod execution_attachments;
#[cfg(feature = "image-lab")]
pub mod image_attachments;
pub mod index_reconcile;
#[cfg(feature = "image-lab")]
pub mod multimodal_context;
#[cfg(feature = "watcher-lab")]
pub mod native_watcher;
#[cfg(feature = "ocr-lab")]
pub mod ocr_extractor;
#[cfg(feature = "document-lab")]
pub mod pdf_extractor;
#[cfg(feature = "fts-lab")]
pub mod persistent_retrieval;
pub mod policy;
pub mod retrieval;
pub mod selection;
#[cfg(feature = "syntax-lab")]
pub mod structural_retrieval;
pub mod text_attachments;
pub mod token_cache;
#[cfg(feature = "workspace-attachments-lab")]
pub mod workspace_attachments;
pub type Hash = [u8; 32];
pub const MAX_ITEMS: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Duplicate,
    Capacity,
    Overflow,
    Stale,
    Busy,
    Protected,
    UnknownCount,
    NoReduction,
    OverBudget,
    Missing,
    Storage,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    pub owner: OwnerId,
    pub workspace: WorkspaceId,
    pub project: Option<ProjectId>,
    pub conversation: ConversationId,
}
/// Exact versions/configuration, not model names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Binding {
    pub model: Hash,
    pub tokenizer: Hash,
    pub template_and_tools: Hash,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum Category {
    System,
    Policy,
    Objective,
    User,
    ProjectInstructions,
    Skill,
    ToolSchema,
    History,
    File,
    Attachment,
    ToolCall,
    ToolResult,
    Memory,
    Summary,
    Overhead,
    Decision,
    Pending,
    Evidence,
    Approval,
    Revision,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confidentiality {
    LocalOnly,
    ExportAuthorized,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub id: String,
    pub category: Category,
    pub content: Hash,
    pub origin: EvidenceId,
    pub bytes: u64,
    pub pinned: bool,
    pub critical: bool,
    pub confidentiality: Confidentiality,
    /// Original item IDs, in order, for a summary. Metadata only.
    pub sources: Vec<String>,
    pub tokens: Observation<u64>,
}
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}
fn valid_item(item: &Item) -> bool {
    valid_id(&item.id)
        && item.bytes > 0
        && item.sources.len() <= MAX_ITEMS
        && item.sources.iter().all(|s| valid_id(s))
        && (item.category == Category::Summary) != item.sources.is_empty()
}
fn removable(item: &Item) -> bool {
    item.category == Category::History && !item.pinned && !item.critical
}
fn amount(value: &Observation<u64>) -> Option<u64> {
    match value {
        Observation::Estimated { value, .. }
        | Observation::Measured { value, .. }
        | Observation::Reported { value, .. } => Some(*value),
        _ => None,
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    pub window: u64,
    pub output_reserve: u64,
    pub margin: u64,
}
impl Budget {
    pub fn input_limit(self) -> Result<u64, Error> {
        self.window
            .checked_sub(self.output_reserve)
            .and_then(|v| v.checked_sub(self.margin))
            .filter(|v| *v > 0 && self.output_reserve > 0)
            .ok_or(Error::Invalid)
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    revision: u64,
    fingerprint: Hash,
    active: Vec<String>,
}
impl Snapshot {
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn fingerprint(&self) -> Hash {
        self.fingerprint
    }
    pub fn active(&self) -> &[String] {
        &self.active
    }
}
/// Actual serialized prompt count, not the sum of item estimates.
/// The trusted host must attest the exact rendered prompt and tokenizer.
#[derive(Debug, Clone)]
pub struct Receipt {
    pub snapshot: Hash,
    pub serialized_prompt: Hash,
    pub total: Observation<u64>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Headroom {
    Available(u64),
    Exceeded(u64),
    Unknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemState {
    Active,
    Pinned,
    Summarized,
    Archived,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activity {
    Idle,
    Model,
    Tool,
    Approval,
    Reconciliation,
}
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Attribution {
    pub sum: u64,
    pub unknown_items: usize,
}
#[derive(Debug, Clone)]
pub struct View {
    pub revision: u64,
    pub fingerprint: Hash,
    pub budget: Budget,
    pub prompt: Observation<u64>,
    pub headroom: Headroom,
    /// Non-additive attribution, always labeled as an estimate.
    pub attribution_estimated: BTreeMap<Category, Attribution>,
    pub archived_count: usize,
}
#[derive(Debug)]
pub struct Preview {
    base: Hash,
    next: Snapshot,
    summary: Option<Item>,
    review: Option<EvidenceId>,
}
impl Preview {
    pub fn snapshot(&self) -> &Snapshot {
        &self.next
    }
    pub fn summary(&self) -> Option<&Item> {
        self.summary.as_ref()
    }
}
#[derive(Debug, Clone)]
pub struct CompactionEvent {
    pub before: Hash,
    pub after: Hash,
    pub before_prompt: Hash,
    pub after_prompt: Hash,
    pub before_tokens: u64,
    pub after_tokens: u64,
    pub review: Option<EvidenceId>,
    pub undo: bool,
}
/// Immutable item metadata and one undo target. Host must archive original
/// content separately. No secrets or raw prompts are stored.
pub struct Ledger {
    scope: Scope,
    binding: Binding,
    budget: Budget,
    items: BTreeMap<String, Item>,
    current: Snapshot,
    receipt: Option<Receipt>,
    undo: Option<Snapshot>,
}
fn field(hasher: &mut Sha256, value: &[u8]) {
    hasher.update((value.len() as u64).to_le_bytes());
    hasher.update(value);
}
fn snapshot(
    scope: &Scope,
    binding: Binding,
    budget: Budget,
    revision: u64,
    active: Vec<String>,
    items: &BTreeMap<String, Item>,
    extra: Option<&Item>,
) -> Result<Snapshot, Error> {
    let mut h = Sha256::new();
    field(&mut h, b"ai-context-snapshot-v1");
    for id in [
        scope.owner.as_str(),
        scope.workspace.as_str(),
        scope.project.as_ref().map_or("", |p| p.as_str()),
        scope.conversation.as_str(),
    ] {
        field(&mut h, id.as_bytes());
    }
    for hash in [binding.model, binding.tokenizer, binding.template_and_tools] {
        h.update(hash);
    }
    for n in [
        budget.window,
        budget.output_reserve,
        budget.margin,
        revision,
        active.len() as u64,
    ] {
        h.update(n.to_le_bytes());
    }
    for id in &active {
        let item = extra
            .filter(|i| i.id.as_str() == id.as_str())
            .or_else(|| items.get(id))
            .ok_or(Error::Missing)?;
        field(&mut h, id.as_bytes());
        h.update([
            item.category as u8,
            u8::from(item.pinned),
            u8::from(item.critical),
            u8::from(item.confidentiality == Confidentiality::LocalOnly),
        ]);
        h.update(item.content);
        h.update(item.bytes.to_le_bytes());
        field(&mut h, item.origin.as_str().as_bytes());
        h.update((item.sources.len() as u64).to_le_bytes());
        for source in &item.sources {
            field(&mut h, source.as_bytes());
        }
    }
    Ok(Snapshot {
        revision,
        fingerprint: h.finalize().into(),
        active,
    })
}
fn measured(receipt: &Receipt, snap: &Snapshot) -> Result<u64, Error> {
    if receipt.snapshot != snap.fingerprint {
        return Err(Error::Stale);
    }
    match &receipt.total {
        Observation::Measured { value, .. } => Ok(*value),
        _ => Err(Error::UnknownCount),
    }
}
fn idle(activity: Activity) -> Result<(), Error> {
    if activity == Activity::Idle {
        Ok(())
    } else {
        Err(Error::Busy)
    }
}
impl Ledger {
    pub fn new(
        scope: Scope,
        binding: Binding,
        budget: Budget,
        items: Vec<Item>,
    ) -> Result<Self, Error> {
        budget.input_limit()?;
        if items.len() > MAX_ITEMS {
            return Err(Error::Capacity);
        }
        let mut map = BTreeMap::new();
        let mut active = Vec::with_capacity(items.len());
        for item in items {
            // Restore of saved summaries needs a future validated persistence adapter.
            if !valid_item(&item) || item.category == Category::Summary {
                return Err(Error::Invalid);
            }
            active.push(item.id.clone());
            if map.insert(item.id.clone(), item).is_some() {
                return Err(Error::Duplicate);
            }
        }
        let current = snapshot(&scope, binding, budget, 1, active, &map, None)?;
        Ok(Self {
            scope,
            binding,
            budget,
            items: map,
            current,
            receipt: None,
            undo: None,
        })
    }
    pub fn current(&self) -> &Snapshot {
        &self.current
    }
    pub fn item(&self, id: &str) -> Option<&Item> {
        self.items.get(id)
    }
    pub fn item_state(&self, id: &str) -> Option<ItemState> {
        let item = self.items.get(id)?;
        if self.current.active.iter().any(|a| a == id) {
            Some(if item.pinned {
                ItemState::Pinned
            } else {
                ItemState::Active
            })
        } else if self
            .current
            .active
            .iter()
            .filter_map(|a| self.items.get(a))
            .any(|a| a.sources.iter().any(|s| s == id))
        {
            Some(ItemState::Summarized)
        } else {
            Some(ItemState::Archived)
        }
    }
    pub fn record_count(&mut self, receipt: Receipt) -> Result<(), Error> {
        if receipt.snapshot != self.current.fingerprint {
            return Err(Error::Stale);
        }
        self.receipt = Some(receipt);
        Ok(())
    }
    pub fn view(&self) -> Result<View, Error> {
        let mut breakdown: BTreeMap<Category, Attribution> = BTreeMap::new();
        for id in &self.current.active {
            let item = self.items.get(id).ok_or(Error::Missing)?;
            let category = breakdown.entry(item.category).or_default();
            if let Some(n) = amount(&item.tokens) {
                category.sum = category.sum.checked_add(n).ok_or(Error::Overflow)?;
            } else {
                category.unknown_items += 1;
            }
        }
        let prompt = self
            .receipt
            .as_ref()
            .map_or(Observation::Unknown, |r| r.total.clone());
        let limit = self.budget.input_limit()?;
        let headroom = match &prompt {
            Observation::Measured { value, .. } if *value <= limit => {
                Headroom::Available(limit - *value)
            }
            Observation::Measured { value, .. } => Headroom::Exceeded(*value - limit),
            _ => Headroom::Unknown,
        };
        Ok(View {
            revision: self.current.revision,
            fingerprint: self.current.fingerprint,
            budget: self.budget,
            prompt,
            headroom,
            attribution_estimated: breakdown,
            archived_count: self.items.len() - self.current.active.len(),
        })
    }
    /// A later message must not silently disappear on rollback.
    pub fn append(&mut self, item: Item, activity: Activity) -> Result<(), Error> {
        idle(activity)?;
        if self.items.len() >= MAX_ITEMS {
            return Err(Error::Capacity);
        }
        if !valid_item(&item) || item.category == Category::Summary {
            return Err(Error::Invalid);
        }
        if self.items.contains_key(&item.id) {
            return Err(Error::Duplicate);
        }
        let mut active = self.current.active.clone();
        active.push(item.id.clone());
        let next = snapshot(
            &self.scope,
            self.binding,
            self.budget,
            self.next_revision()?,
            active,
            &self.items,
            Some(&item),
        )?;
        self.items.insert(item.id.clone(), item);
        self.current = next;
        self.receipt = None;
        self.undo = None;
        Ok(())
    }
    /// Irreversible logical removal of explicitly selected, unreferenced
    /// local tool results. Only the browser ledger may call this path;
    /// history/summary/pinned/critical items are never removed here.
    #[cfg(feature = "browser-context-lab")]
    pub(crate) fn remove_browser_results(
        &mut self,
        expected: Hash,
        ids: &[String],
        activity: Activity,
    ) -> Result<(), Error> {
        idle(activity)?;
        if expected != self.current.fingerprint {
            return Err(Error::Stale);
        }
        if ids.is_empty() {
            return Err(Error::Invalid);
        }
        let unique: BTreeSet<_> = ids.iter().collect();
        if unique.len() != ids.len() {
            return Err(Error::Duplicate);
        }
        for id in ids {
            let item = self.items.get(id).ok_or(Error::Missing)?;
            if item.category != Category::ToolResult
                || item.confidentiality != Confidentiality::LocalOnly
                || item.pinned
                || item.critical
                || !self.current.active.contains(id)
                || self.items.values().any(|other| other.sources.contains(id))
            {
                return Err(Error::Protected);
            }
        }
        let active = self
            .current
            .active
            .iter()
            .filter(|id| !unique.contains(id))
            .cloned()
            .collect();
        let next = snapshot(
            &self.scope,
            self.binding,
            self.budget,
            self.next_revision()?,
            active,
            &self.items,
            None,
        )?;
        for id in ids {
            self.items.remove(id);
        }
        self.current = next;
        self.receipt = None;
        self.undo = None;
        Ok(())
    }

    fn next_revision(&self) -> Result<u64, Error> {
        self.current.revision.checked_add(1).ok_or(Error::Overflow)
    }
    /// Only a contiguous block of unpinned, noncritical original history may
    /// be replaced. All other categories and order remain intact. No recursive
    /// summaries; exact sources and most restrictive confidentiality required.
    pub fn preview(
        &self,
        summary: Item,
        review: EvidenceId,
        activity: Activity,
    ) -> Result<Preview, Error> {
        idle(activity)?;
        if self.items.len() >= MAX_ITEMS {
            return Err(Error::Capacity);
        }
        if !valid_item(&summary)
            || summary.category != Category::Summary
            || summary.pinned
            || summary.critical
        {
            return Err(Error::Invalid);
        }
        if self.items.contains_key(&summary.id) {
            return Err(Error::Duplicate);
        }
        let unique: BTreeSet<_> = summary.sources.iter().collect();
        if unique.len() != summary.sources.len() {
            return Err(Error::Duplicate);
        }
        let start = self
            .current
            .active
            .windows(summary.sources.len())
            .position(|w| w == summary.sources.as_slice())
            .ok_or(Error::Missing)?;
        for id in &summary.sources {
            let item = self.items.get(id).ok_or(Error::Missing)?;
            if !removable(item) {
                return Err(Error::Protected);
            }
            if item.confidentiality == Confidentiality::LocalOnly
                && summary.confidentiality != Confidentiality::LocalOnly
            {
                return Err(Error::Protected);
            }
        }
        let mut active = self.current.active.clone();
        drop(active.splice(
            start..start + summary.sources.len(),
            std::iter::once(summary.id.clone()),
        ));
        let next = snapshot(
            &self.scope,
            self.binding,
            self.budget,
            self.next_revision()?,
            active,
            &self.items,
            Some(&summary),
        )?;
        Ok(Preview {
            base: self.current.fingerprint,
            next,
            summary: Some(summary),
            review: Some(review),
        })
    }
    pub fn preview_undo(&self, activity: Activity) -> Result<Preview, Error> {
        idle(activity)?;
        let old = self.undo.as_ref().ok_or(Error::Missing)?;
        let next = snapshot(
            &self.scope,
            self.binding,
            self.budget,
            self.next_revision()?,
            old.active.clone(),
            &self.items,
            None,
        )?;
        Ok(Preview {
            base: self.current.fingerprint,
            next,
            summary: None,
            review: None,
        })
    }
    /// Host must hold a per-chat lease across preview, tokenization and commit.
    /// No state change on failure. Counts must be measured, not estimated.
    pub fn commit(
        &mut self,
        preview: Preview,
        after: Receipt,
        min_reduction: u64,
        activity: Activity,
    ) -> Result<CompactionEvent, Error> {
        idle(activity)?;
        if preview.base != self.current.fingerprint {
            return Err(Error::Stale);
        }
        let before_receipt = self.receipt.as_ref().ok_or(Error::UnknownCount)?;
        let before = measured(before_receipt, &self.current)?;
        let after_tokens = measured(&after, &preview.next)?;
        if after_tokens > self.budget.input_limit()? {
            return Err(Error::OverBudget);
        }
        let undo = preview.summary.is_none();
        if !undo {
            if min_reduction == 0 {
                return Err(Error::Invalid);
            }
            if before
                .checked_sub(after_tokens)
                .is_none_or(|n| n < min_reduction)
            {
                return Err(Error::NoReduction);
            }
        }
        let event = CompactionEvent {
            before: self.current.fingerprint,
            after: preview.next.fingerprint,
            before_prompt: before_receipt.serialized_prompt,
            after_prompt: after.serialized_prompt,
            before_tokens: before,
            after_tokens,
            review: preview.review,
            undo,
        };
        if let Some(summary) = preview.summary {
            self.items.insert(summary.id.clone(), summary);
        }
        let previous = std::mem::replace(&mut self.current, preview.next);
        self.undo = if undo { None } else { Some(previous) };
        self.receipt = Some(after);
        Ok(event)
    }
    /// Rebinding invalidates all attribution and exact counts, even when model
    /// name is unchanged. No reuse of an old preview or undo across bindings.
    pub fn rebind(
        &mut self,
        binding: Binding,
        budget: Budget,
        activity: Activity,
    ) -> Result<(), Error> {
        idle(activity)?;
        budget.input_limit()?;
        let next = snapshot(
            &self.scope,
            binding,
            budget,
            self.next_revision()?,
            self.current.active.clone(),
            &self.items,
            None,
        )?;
        for item in self.items.values_mut() {
            item.tokens = Observation::Unknown;
        }
        self.binding = binding;
        self.budget = budget;
        self.current = next;
        self.receipt = None;
        self.undo = None;
        Ok(())
    }
}
