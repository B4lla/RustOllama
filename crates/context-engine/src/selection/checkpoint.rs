//! Versioned, metadata-only checkpoint codec and storage CAS contract.
//! The authorized host must own the per-chat lease, durable head, ACL,
//! retention, encrypted storage as appropriate, and original content CAS.
//! A digest detects corruption relative to a trusted head; it is not a MAC.
use super::{Event, Hint, NEXT, Priority, Session, Undo, nonzero, validate_hint};
use crate::{
    Activity, Binding, Budget, Category, Confidentiality, Error, Hash, Item, Ledger, MAX_ITEMS,
    Scope, idle, snapshot, valid_item,
};
use ai_domain::{EvidenceId, Observation};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Write},
    sync::atomic::Ordering,
};

const VERSION: u16 = 1;
pub const MAX_CHECKPOINT_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Head {
    pub revision: u64,
    pub digest: Hash,
}

/// No Debug: metadata can identify private conversations and documents.
pub struct Record {
    pub head: Head,
    bytes: Vec<u8>,
}
impl Record {
    pub fn from_parts(head: Head, bytes: Vec<u8>) -> Self {
        Self { head, bytes }
    }
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }
}

/// Expected identity, configuration and latest head from the authorized
/// host, never from the checkpoint being recovered.
pub struct Recovery {
    pub scope: Scope,
    pub binding: Binding,
    pub budget: Budget,
    pub workspace_revision: Hash,
    pub policy_revision: Hash,
    pub head: Head,
}

/// The host implements this as a single transaction: compare the full
/// current head (or absence), write the record and publish the new head.
/// Conflicts must return Stale without replacing the winner. Loading must
/// return a consistent record/head pair, not independently read columns.
/// This contract is not itself a durable database implementation.
pub trait Store {
    fn compare_and_swap(
        &mut self,
        scope: &Scope,
        expected: Option<Head>,
        next: &Record,
    ) -> Result<(), Error>;
    fn load(&mut self, scope: &Scope) -> Result<Option<Record>, Error>;
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    version: u16,
    scope: [String; 4],
    binding: [Hash; 3],
    budget: [u64; 3],
    workspace_revision: Hash,
    policy_revision: Hash,
    turn: u64,
    revision: u64,
    fingerprint: Hash,
    active: Vec<String>,
    items: Vec<Row>,
    events: Vec<EventRow>,
    undo: Option<UndoRow>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    id: String,
    category: u8,
    content: Hash,
    origin: String,
    bytes: u64,
    pinned: bool,
    critical: bool,
    local_only: bool,
    sources: Vec<String>,
    revision: Option<Hash>,
    priority: u8,
    last_used_turn: u64,
    dependencies: Vec<String>,
    terms: Vec<String>,
    may_exclude: bool,
    evidence: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct EventRow {
    summary: Option<String>,
    before: Hash,
    after: Hash,
    before_tokens: Option<u64>,
    after_tokens: u64,
    excluded: Vec<String>,
    restored: Vec<String>,
    evidence: String,
    undo: bool,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct UndoRow {
    active: Vec<String>,
    // Pairs rather than a JSON map, so duplicate pins can be rejected.
    pins: Vec<(String, bool)>,
}
fn evidence(value: &str) -> Result<EvidenceId, Error> {
    EvidenceId::parse(value).map_err(|_| Error::Invalid)
}
fn scope_fields(scope: &Scope) -> [String; 4] {
    [
        scope.owner.as_str().into(),
        scope.workspace.as_str().into(),
        scope.project.as_ref().map_or("", |p| p.as_str()).into(),
        scope.conversation.as_str().into(),
    ]
}
fn binding_fields(b: Binding) -> [Hash; 3] {
    [b.model, b.tokenizer, b.template_and_tools]
}
fn budget_fields(b: Budget) -> [u64; 3] {
    [b.window, b.output_reserve, b.margin]
}
fn digest(bytes: &[u8]) -> Hash {
    Sha256::digest(bytes).into()
}

fn category(value: u8) -> Result<Category, Error> {
    // Explicit V1 mapping, independent of future enum insertion order.
    use Category::*;
    const VALUES: [Category; 20] = [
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
    ];
    VALUES
        .get(usize::from(value))
        .copied()
        .ok_or(Error::Invalid)
}
fn row(item: &Item, hint: &Hint) -> Row {
    Row {
        id: item.id.clone(),
        category: item.category as u8,
        content: item.content,
        origin: item.origin.as_str().into(),
        bytes: item.bytes,
        pinned: item.pinned,
        critical: item.critical,
        local_only: item.confidentiality == Confidentiality::LocalOnly,
        sources: item.sources.clone(),
        revision: hint.revision,
        priority: match hint.priority {
            Priority::Low => 0,
            Priority::Normal => 1,
            Priority::High => 2,
        },
        last_used_turn: hint.last_used_turn,
        dependencies: hint.dependencies.clone(),
        terms: hint.terms.clone(),
        may_exclude: hint.may_exclude,
        evidence: hint.evidence.as_str().into(),
    }
}
impl Row {
    fn into_parts(self) -> Result<(Item, Hint), Error> {
        let item = Item {
            id: self.id.clone(),
            category: category(self.category)?,
            content: self.content,
            origin: evidence(&self.origin)?,
            bytes: self.bytes,
            pinned: self.pinned,
            critical: self.critical,
            confidentiality: if self.local_only {
                Confidentiality::LocalOnly
            } else {
                Confidentiality::ExportAuthorized
            },
            sources: self.sources,
            tokens: Observation::Unknown,
        };
        let hint = Hint {
            id: self.id,
            content: self.content,
            revision: self.revision,
            priority: match self.priority {
                0 => Priority::Low,
                1 => Priority::Normal,
                2 => Priority::High,
                _ => return Err(Error::Invalid),
            },
            last_used_turn: self.last_used_turn,
            dependencies: self.dependencies,
            terms: self.terms,
            may_exclude: self.may_exclude,
            evidence: evidence(&self.evidence)?,
        };
        Ok((item, hint))
    }
}
impl From<&Event> for EventRow {
    fn from(e: &Event) -> Self {
        Self {
            summary: e.summary.clone(),
            before: e.before,
            after: e.after,
            before_tokens: e.before_tokens,
            after_tokens: e.after_tokens,
            excluded: e.excluded.clone(),
            restored: e.restored.clone(),
            evidence: e.evidence.as_str().into(),
            undo: e.undo,
        }
    }
}

/// Keep serialized allocations bounded even for a long history.
#[derive(Default)]
struct BoundedWriter {
    bytes: Vec<u8>,
    overflow: bool,
}
impl Write for BoundedWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > MAX_CHECKPOINT_BYTES.saturating_sub(self.bytes.len()) {
            self.overflow = true;
            return Err(io::Error::other("checkpoint capacity"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn ordered_set(order: &[String], active: &[String]) -> Result<BTreeSet<String>, Error> {
    let set: BTreeSet<_> = active.iter().cloned().collect();
    if set.len() != active.len()
        || !order
            .iter()
            .filter(|id| set.contains(*id))
            .eq(active.iter())
    {
        return Err(Error::Invalid);
    }
    Ok(set)
}
fn validate_sources(order: &[String], items: &BTreeMap<String, Item>) -> Result<(), Error> {
    let positions: BTreeMap<_, _> = order
        .iter()
        .enumerate()
        .map(|(i, id)| (id.as_str(), i))
        .collect();
    for item in items.values().filter(|i| i.category == Category::Summary) {
        if item.critical {
            return Err(Error::Invalid);
        }
        let mut last = *positions.get(item.id.as_str()).ok_or(Error::Missing)?;
        for source in &item.sources {
            let at = *positions.get(source.as_str()).ok_or(Error::Missing)?;
            let original = items.get(source).ok_or(Error::Missing)?;
            if at <= last
                || original.category != Category::History
                || original.critical
                || (original.confidentiality == Confidentiality::LocalOnly
                    && item.confidentiality != Confidentiality::LocalOnly)
            {
                return Err(Error::Protected);
            }
            last = at;
        }
    }
    Ok(())
}
fn restore_events(
    rows: Vec<EventRow>,
    items: &BTreeMap<String, Item>,
    revision: u64,
) -> Result<Vec<Event>, Error> {
    if rows.len() > MAX_ITEMS || rows.len() as u64 >= revision {
        return Err(Error::Capacity);
    }
    let mut seen = BTreeSet::new();
    let mut events = Vec::with_capacity(rows.len());
    for r in rows {
        let review = evidence(&r.evidence)?;
        if !seen.insert(r.evidence)
            || !nonzero(r.before)
            || !nonzero(r.after)
            || r.before == r.after
        {
            return Err(Error::Invalid);
        }
        let mut changed = BTreeSet::new();
        for id in r.excluded.iter().chain(&r.restored) {
            if !items.contains_key(id) || !changed.insert(id) {
                return Err(Error::Invalid);
            }
        }
        if let Some(id) = &r.summary {
            let summary = items.get(id).ok_or(Error::Missing)?;
            if summary.category != Category::Summary
                || r.undo
                || r.excluded != summary.sources
                || r.restored.as_slice() != [id.clone()]
            {
                return Err(Error::Invalid);
            }
        }
        events.push(Event {
            summary: r.summary,
            before: r.before,
            after: r.after,
            before_tokens: r.before_tokens,
            after_tokens: r.after_tokens,
            excluded: r.excluded,
            restored: r.restored,
            evidence: review,
            undo: r.undo,
        });
    }
    Ok(events)
}

impl Session {
    /// Capture only metadata; no prompt, content bytes, grants, receipts,
    /// live process identity or cached counts are persisted.
    pub fn checkpoint(&self, activity: Activity) -> Result<Record, Error> {
        idle(activity)?;
        self.validate_active(&self.active_set(), &BTreeMap::new())?;
        let mut items = Vec::with_capacity(self.order.len());
        for id in &self.order {
            items.push(row(
                self.ledger.items.get(id).ok_or(Error::Missing)?,
                self.hints.get(id).ok_or(Error::Missing)?,
            ));
        }
        let wire = Wire {
            version: VERSION,
            scope: scope_fields(&self.ledger.scope),
            binding: binding_fields(self.ledger.binding),
            budget: budget_fields(self.ledger.budget),
            workspace_revision: self.workspace_revision,
            policy_revision: self.policy_revision,
            turn: self.turn,
            revision: self.current().revision(),
            fingerprint: self.current().fingerprint(),
            active: self.current().active().to_vec(),
            items,
            events: self.events.iter().map(EventRow::from).collect(),
            undo: self.undo.as_ref().map(|u| UndoRow {
                active: u.active.clone(),
                pins: u.pins.iter().map(|(id, pin)| (id.clone(), *pin)).collect(),
            }),
        };
        let mut writer = BoundedWriter::default();
        if serde_json::to_writer(&mut writer, &wire).is_err() {
            return Err(if writer.overflow {
                Error::Capacity
            } else {
                Error::Invalid
            });
        }
        Ok(Record {
            head: Head {
                revision: wire.revision,
                digest: digest(&writer.bytes),
            },
            bytes: writer.bytes,
        })
    }

    pub fn save_checkpoint(
        &self,
        store: &mut impl Store,
        expected: Option<Head>,
        activity: Activity,
    ) -> Result<Head, Error> {
        let next = self.checkpoint(activity)?;
        if let Some(previous) = expected {
            if previous.revision >= next.head.revision || !nonzero(previous.digest) {
                return Err(Error::Stale);
            }
        }
        store.compare_and_swap(&self.ledger.scope, expected, &next)?;
        Ok(next.head)
    }

    pub fn load_checkpoint(
        store: &mut impl Store,
        expected: &Recovery,
        activity: Activity,
    ) -> Result<Self, Error> {
        idle(activity)?;
        let record = store.load(&expected.scope)?.ok_or(Error::Missing)?;
        Self::recover_checkpoint(&record, expected, activity)
    }

    /// Rebuild with a fresh process instance and no old receipt or token
    /// attribution. A recovered undo still needs a newly measured candidate.
    pub fn recover_checkpoint(
        record: &Record,
        expected: &Recovery,
        activity: Activity,
    ) -> Result<Self, Error> {
        idle(activity)?;
        if record.bytes.len() > MAX_CHECKPOINT_BYTES {
            return Err(Error::Capacity);
        }
        if record.head != expected.head || digest(&record.bytes) != expected.head.digest {
            return Err(Error::Stale);
        }
        let wire: Wire = serde_json::from_slice(&record.bytes).map_err(|_| Error::Invalid)?;
        if wire.version != VERSION
            || wire.turn == 0
            || wire.revision == 0
            || wire.revision != record.head.revision
            || !nonzero(wire.workspace_revision)
            || !nonzero(wire.policy_revision)
        {
            return Err(Error::Invalid);
        }
        if wire.scope != scope_fields(&expected.scope) {
            return Err(Error::Protected);
        }
        if wire.binding != binding_fields(expected.binding)
            || wire.budget != budget_fields(expected.budget)
            || wire.workspace_revision != expected.workspace_revision
            || wire.policy_revision != expected.policy_revision
        {
            return Err(Error::Stale);
        }
        expected.budget.input_limit()?;
        if wire.items.len() > MAX_ITEMS || wire.active.len() > wire.items.len() {
            return Err(Error::Capacity);
        }
        let mut items = BTreeMap::new();
        let mut hints = BTreeMap::new();
        let mut order = Vec::with_capacity(wire.items.len());
        let mut preceding = BTreeSet::new();
        for row in wire.items {
            let (item, hint) = row.into_parts()?;
            if !valid_item(&item) {
                return Err(Error::Invalid);
            }
            validate_hint(&item, &hint, &preceding, wire.turn)?;
            let id = item.id.clone();
            if !preceding.insert(id.clone()) {
                return Err(Error::Duplicate);
            }
            order.push(id.clone());
            items.insert(id.clone(), item);
            hints.insert(id, hint);
        }
        validate_sources(&order, &items)?;
        let active = ordered_set(&order, &wire.active)?;
        let current = snapshot(
            &expected.scope,
            expected.binding,
            expected.budget,
            wire.revision,
            wire.active,
            &items,
            None,
        )?;
        if current.fingerprint() != wire.fingerprint {
            return Err(Error::Stale);
        }
        let events = restore_events(wire.events, &items, wire.revision)?;
        let instance = NEXT
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| Error::Overflow)?;
        let mut session = Self {
            ledger: Ledger {
                scope: expected.scope.clone(),
                binding: expected.binding,
                budget: expected.budget,
                items,
                current,
                receipt: None,
                undo: None,
            },
            instance,
            workspace_revision: wire.workspace_revision,
            policy_revision: wire.policy_revision,
            turn: wire.turn,
            order,
            hints,
            undo: None,
            events,
        };
        session.validate_active(&active, &BTreeMap::new())?;
        if let Some(undo) = wire.undo {
            let last = session.events.last().ok_or(Error::Invalid)?;
            if last.undo || last.after != session.current().fingerprint() {
                return Err(Error::Stale);
            }
            let old_active = ordered_set(&session.order, &undo.active)?;
            let mut pins = BTreeMap::new();
            for (id, pin) in undo.pins {
                let item = session.ledger.items.get(&id).ok_or(Error::Missing)?;
                if item.pinned == pin || pins.insert(id, pin).is_some() {
                    return Err(Error::Invalid);
                }
            }
            session.validate_active(&old_active, &pins)?;
            let mut old_items = session.ledger.items.clone();
            for (id, pin) in &pins {
                old_items.get_mut(id).ok_or(Error::Missing)?.pinned = *pin;
            }
            let old = snapshot(
                &expected.scope,
                expected.binding,
                expected.budget,
                wire.revision.checked_sub(1).ok_or(Error::Invalid)?,
                undo.active.clone(),
                &old_items,
                None,
            )?;
            if old.fingerprint() != last.before {
                return Err(Error::Stale);
            }
            session.undo = Some(Undo {
                active: undo.active,
                pins,
            });
        }
        Ok(session)
    }
}

/// Metadata-only checkpoint review. The caller must independently bind the
/// digest/revision and authorize the exact scope. Configuration inside this
/// record is historical, not proof of current runtime policy or compatibility.
/// No Session, prompt, source content, grants or mutation capability escapes.
pub struct CheckpointReview {
    pub panel: super::panel::Panel,
    pub items: Vec<CheckpointItem>,
    pub events: Vec<CheckpointEvent>,
}
pub struct CheckpointItem {
    pub id: String,
    pub category: Category,
    pub bytes: u64,
    pub active: bool,
    pub pinned: bool,
    pub critical: bool,
}
pub struct CheckpointEvent {
    pub before_tokens: Option<u64>,
    pub after_tokens: u64,
    pub excluded: usize,
    pub restored: usize,
    pub undo: bool,
    pub summarized: bool,
}
pub fn review_checkpoint(record: &Record, scope: &Scope) -> Result<CheckpointReview, Error> {
    if record.as_bytes().len() > MAX_CHECKPOINT_BYTES {
        return Err(Error::Capacity);
    }
    if digest(record.as_bytes()) != record.head.digest {
        return Err(Error::Stale);
    }
    let wire: Wire = serde_json::from_slice(record.as_bytes()).map_err(|_| Error::Invalid)?;
    if wire.scope != scope_fields(scope) {
        return Err(Error::Protected);
    }
    let expected = Recovery {
        scope: scope.clone(),
        binding: Binding {
            model: wire.binding[0],
            tokenizer: wire.binding[1],
            template_and_tools: wire.binding[2],
        },
        budget: Budget {
            window: wire.budget[0],
            output_reserve: wire.budget[1],
            margin: wire.budget[2],
        },
        workspace_revision: wire.workspace_revision,
        policy_revision: wire.policy_revision,
        head: record.head,
    };
    drop(wire);
    // Idle here is only the pure decoder's structural validation input.
    // The returned projection cannot be used to resume a live session.
    let session = Session::recover_checkpoint(record, &expected, Activity::Idle)?;
    let panel = session.panel(scope)?;
    let active = session.active_set();
    let mut items = Vec::with_capacity(session.order.len());
    for id in &session.order {
        let item = session.ledger.items.get(id).ok_or(Error::Missing)?;
        items.push(CheckpointItem {
            id: id.clone(),
            category: item.category,
            bytes: item.bytes,
            active: active.contains(id),
            pinned: item.pinned,
            critical: item.critical,
        });
    }
    let events = session
        .history()
        .iter()
        .map(|e| CheckpointEvent {
            before_tokens: e.before_tokens,
            after_tokens: e.after_tokens,
            excluded: e.excluded.len(),
            restored: e.restored.len(),
            undo: e.undo,
            summarized: e.summary.is_some(),
        })
        .collect();
    Ok(CheckpointReview {
        panel,
        items,
        events,
    })
}

#[cfg(feature = "sqlite-store")]
pub(super) fn verify_storage_record(record: &Record, scope: &Scope) -> Result<(), Error> {
    if record.as_bytes().len() > MAX_CHECKPOINT_BYTES {
        return Err(Error::Capacity);
    }
    if digest(record.as_bytes()) != record.head.digest {
        return Err(Error::Stale);
    }
    let wire: Wire = serde_json::from_slice(record.as_bytes()).map_err(|_| Error::Invalid)?;
    if wire.version != VERSION || wire.revision == 0 || wire.revision != record.head.revision {
        return Err(Error::Invalid);
    }
    if wire.scope != scope_fields(scope) {
        return Err(Error::Protected);
    }
    Ok(())
}
