//! Versioned, serializable native-panel projection. This is a read-only
//! presentation contract, not an IPC endpoint or an authorization grant.
//! Hosts must authenticate the session and all metadata in its snapshot.
use super::{
    Availability, Session,
    panel::{Cursor, Filter, Sort},
};
use crate::{Binding, Budget, Category, Error, Hash, Headroom, Item, Scope};
use ai_domain::{EvidenceId, Observation};
use serde::Serialize;
use std::collections::BTreeMap;

pub const CONTRACT_VERSION: u16 = 1;

/// Read-only verified runtime facts supplied by the host. This type is
/// not used for dispatch admission. A missing report stays unknown.
#[derive(Clone, PartialEq, Eq)]
pub struct CapacityReport {
    pub binding: Binding,
    pub budget: Budget,
    pub reported_slot_tokens: u64,
    pub declared_model_tokens: Option<u64>,
    pub configured_cap: u64,
    pub runtime_evidence: EvidenceId,
    pub declared_evidence: Option<EvidenceId>,
}
impl CapacityReport {
    fn validate(&self, binding: Binding, budget: Budget) -> Result<(), Error> {
        if self.binding != binding || self.budget != budget {
            return Err(Error::Stale);
        }
        if self.reported_slot_tokens == 0
            || self.configured_cap == 0
            || self.declared_model_tokens == Some(0)
            || self.declared_model_tokens.is_some() != self.declared_evidence.is_some()
        {
            return Err(Error::Invalid);
        }
        let max = self
            .reported_slot_tokens
            .min(self.configured_cap)
            .min(self.declared_model_tokens.unwrap_or(u64::MAX));
        if budget.window > max {
            return Err(Error::OverBudget);
        }
        budget.input_limit()?;
        Ok(())
    }
}
/// Source information obtained from the host's immutable metadata catalog,
/// not parsed from arbitrary prompt text or guessed from an item ID.
#[derive(Clone, PartialEq, Eq)]
pub struct OriginRecord {
    pub content: Hash,
    pub origin: EvidenceId,
    pub revision: Option<Hash>,
    pub detail: Origin,
}
#[derive(Clone, PartialEq, Eq)]
pub enum Origin {
    File {
        relative_label: String,
        lines: Option<(u64, u64)>,
    },
    Attachment {
        label: String,
    },
    Skill {
        name: String,
        version: Option<String>,
    },
    SkillResource {
        name: String,
        relative_label: String,
        version: Option<String>,
    },
    Instruction {
        label: String,
    },
}
pub trait PanelAccess {
    /// Must authorize ALL aggregate metadata for this exact snapshot,
    /// including archived rows, or deny the entire operation.
    fn authorize_snapshot(
        &mut self,
        scope: &Scope,
        snapshot: Hash,
        instance: u64,
    ) -> Result<EvidenceId, Error>;
    /// Check current item-level metadata access before returning an origin.
    /// None means unknown, not a synthetic file or skill name.
    fn origin(&mut self, scope: &Scope, item: &Item) -> Result<Option<OriginRecord>, Error>;
}
#[derive(Serialize)]
pub struct Header {
    pub version: u16,
    pub revision: u64,
    pub snapshot: Hash,
    pub metadata_evidence: String,
    pub context: Context,
    pub categories: Vec<CategoryRow>,
    pub archived_count: usize,
    pub can_undo: bool,
    pub event_count: usize,
}
#[derive(Serialize)]
pub struct Context {
    pub session_window: u64,
    pub effective_input: u64,
    pub output_reserve: u64,
    pub safety_margin: u64,
    pub measured_input: Option<u64>,
    /// Decimal string to avoid losing u128 precision in a JS/IPC consumer.
    /// May exceed 10000 if the current context is over budget.
    pub occupancy_basis_points: Option<String>,
    pub measurement_evidence: Option<String>,
    pub status: ContextStatus,
    pub available_input: Option<u64>,
    pub excess_input: Option<u64>,
    pub declared_model_window: Option<u64>,
    pub reported_runtime_window: Option<u64>,
    pub configured_cap: Option<u64>,
    pub runtime_evidence: Option<String>,
    pub declared_evidence: Option<String>,
}
#[derive(Serialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum ContextStatus {
    Unknown,
    WithinBudget,
    OverBudget,
}
#[derive(Serialize)]
pub struct CategoryRow {
    pub category: &'static str,
    pub active: usize,
    pub archived: usize,
    pub pinned: usize,
    pub stale: usize,
    /// Independent fragment attribution, NOT part of an exact additive
    /// partition of prompt tokens. Absent if no fragment counts exist.
    pub estimated_attribution: Option<u64>,
    pub unknown_active_items: usize,
}
#[derive(Serialize)]
pub struct Entry {
    pub id: String,
    pub category: &'static str,
    pub availability: &'static str,
    pub active: bool,
    pub pinned: bool,
    pub critical: bool,
    pub bytes: u64,
    pub estimated_tokens: Option<u64>,
    pub source_ids: Vec<String>,
    pub origin_evidence: String,
    pub provenance: Provenance,
}
#[derive(Serialize, Debug, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Provenance {
    Unknown,
    File {
        relative_label: String,
        first_line: Option<u64>,
        last_line: Option<u64>,
        revision: Hash,
    },
    Attachment {
        label: String,
    },
    Skill {
        name: String,
        version: Option<String>,
    },
    SkillResource {
        name: String,
        relative_label: String,
        version: Option<String>,
    },
    Instruction {
        label: String,
    },
}
#[derive(Serialize)]
pub struct Page {
    pub version: u16,
    pub revision: u64,
    pub snapshot: Hash,
    pub metadata_evidence: String,
    pub total: usize,
    pub entries: Vec<Entry>,
    pub has_more: bool,
}
/// Keep the cursor opaque in the host, never deserialize user-controlled
/// offsets into a trusted Cursor.
pub struct PageResult {
    pub page: Page,
    pub next: Option<Cursor>,
}
fn category(c: Category) -> &'static str {
    use Category::*;
    match c {
        System => "system",
        Policy => "policy",
        Objective => "objective",
        User => "user",
        ProjectInstructions => "project_instructions",
        Skill => "skill",
        ToolSchema => "tool_schema",
        History => "history",
        File => "file",
        Attachment => "attachment",
        ToolCall => "tool_call",
        ToolResult => "tool_result",
        Memory => "memory",
        Summary => "summary",
        Overhead => "overhead",
        Decision => "decision",
        Pending => "pending",
        Evidence => "evidence",
        Approval => "approval",
        Revision => "revision",
    }
}
fn availability(a: Availability) -> &'static str {
    match a {
        Availability::Active => "active",
        Availability::Archived => "archived",
        Availability::Summarized => "summarized",
        Availability::Stale => "stale",
        Availability::Protected => "protected",
    }
}
fn label(text: &str) -> bool {
    !text.trim().is_empty() && text.len() <= 256 && !text.chars().any(char::is_control)
}
fn provenance(
    item: &Item,
    hint_revision: Option<Hash>,
    record: Option<OriginRecord>,
) -> Result<Provenance, Error> {
    let Some(record) = record else {
        return Ok(Provenance::Unknown);
    };
    if record.content != item.content
        || record.origin != item.origin
        || record.revision == Some([0; 32])
        || hint_revision.is_some_and(|r| record.revision != Some(r))
    {
        return Err(Error::Stale);
    }
    match (item.category, record.detail) {
        (
            Category::File,
            Origin::File {
                relative_label,
                lines,
            },
        ) => {
            // Reuse the repository's existing normalized relative label
            // validation. No filesystem lookup from these labels.
            crate::retrieval::Label::parse(&relative_label).map_err(|_| Error::Invalid)?;
            if lines.is_some_and(|(first, last)| first == 0 || last < first) {
                return Err(Error::Invalid);
            }
            let revision = record.revision.ok_or(Error::Invalid)?;
            Ok(Provenance::File {
                relative_label,
                first_line: lines.map(|p| p.0),
                last_line: lines.map(|p| p.1),
                revision,
            })
        }
        (Category::Attachment, Origin::Attachment { label: text }) if label(&text) => {
            Ok(Provenance::Attachment { label: text })
        }
        (Category::Skill, Origin::Skill { name, version })
            if crate::valid_id(&name) && version.as_deref().is_none_or(label) =>
        {
            Ok(Provenance::Skill { name, version })
        }
        (
            Category::Skill,
            Origin::SkillResource {
                name,
                relative_label,
                version,
            },
        ) if crate::valid_id(&name) && version.as_deref().is_none_or(label) => {
            crate::retrieval::Label::parse(&relative_label).map_err(|_| Error::Invalid)?;
            Ok(Provenance::SkillResource {
                name,
                relative_label,
                version,
            })
        }
        (
            Category::System | Category::Policy | Category::ProjectInstructions,
            Origin::Instruction { label: text },
        ) if label(&text) => Ok(Provenance::Instruction { label: text }),
        _ => Err(Error::Invalid),
    }
}
impl Session {
    pub fn dashboard_header(
        &self,
        scope: &Scope,
        access: &mut impl PanelAccess,
        capacity: Option<&CapacityReport>,
    ) -> Result<Header, Error> {
        if scope != &self.ledger.scope {
            return Err(Error::Protected);
        }
        let auth = access.authorize_snapshot(scope, self.current().fingerprint(), self.instance)?;
        if let Some(report) = capacity {
            report.validate(self.ledger.binding, self.ledger.budget)?;
        }
        let panel = self.panel(scope)?;
        let budget = panel.occupancy.budget;
        let (status, available_input, excess_input) = match panel.view.headroom {
            Headroom::Available(n) => (ContextStatus::WithinBudget, Some(n), None),
            Headroom::Exceeded(n) => (ContextStatus::OverBudget, None, Some(n)),
            Headroom::Unknown => (ContextStatus::Unknown, None, None),
        };
        let measurement_evidence = match &panel.view.prompt {
            Observation::Measured { evidence, .. } => Some(evidence.as_str().into()),
            _ => None,
        };
        let context = Context {
            session_window: budget.window,
            effective_input: panel.occupancy.effective_input,
            output_reserve: budget.output_reserve,
            safety_margin: budget.margin,
            measured_input: panel.occupancy.measured_input,
            occupancy_basis_points: panel.occupancy.basis_points.map(|n| n.to_string()),
            measurement_evidence,
            status,
            available_input,
            excess_input,
            declared_model_window: capacity.and_then(|r| r.declared_model_tokens),
            reported_runtime_window: capacity.map(|r| r.reported_slot_tokens),
            configured_cap: capacity.map(|r| r.configured_cap),
            runtime_evidence: capacity.map(|r| r.runtime_evidence.as_str().into()),
            declared_evidence: capacity
                .and_then(|r| r.declared_evidence.as_ref())
                .map(|e| e.as_str().into()),
        };
        let categories = panel
            .categories
            .into_iter()
            .map(|(key, count)| {
                let attribution = panel.view.attribution_estimated.get(&key);
                let unknown = attribution.map_or(count.active, |a| a.unknown_items);
                CategoryRow {
                    category: category(key),
                    active: count.active,
                    archived: count.archived,
                    pinned: count.pinned,
                    stale: count.stale,
                    estimated_attribution: attribution
                        .filter(|_| unknown < count.active)
                        .map(|a| a.sum),
                    unknown_active_items: unknown,
                }
            })
            .collect();
        Ok(Header {
            version: CONTRACT_VERSION,
            revision: panel.view.revision,
            snapshot: panel.view.fingerprint,
            metadata_evidence: auth.as_str().into(),
            context,
            categories,
            archived_count: panel.view.archived_count,
            can_undo: panel.can_undo,
            event_count: panel.event_count,
        })
    }
    /// Reauthorize on every page, even when the cursor remains valid.
    #[allow(clippy::too_many_arguments)]
    pub fn dashboard_page(
        &self,
        scope: &Scope,
        access: &mut impl PanelAccess,
        filter: Filter,
        sort: Sort,
        limit: usize,
        cursor: Option<Cursor>,
    ) -> Result<PageResult, Error> {
        if scope != &self.ledger.scope {
            return Err(Error::Protected);
        }
        let auth = access.authorize_snapshot(scope, self.current().fingerprint(), self.instance)?;
        let page = self.panel_page(scope, filter, sort, limit, cursor)?;
        let mut entries = Vec::with_capacity(page.rows.len());
        for row in page.rows {
            let item = self.ledger.items.get(&row.id).ok_or(Error::Missing)?;
            let hint = self.hints.get(&row.id).ok_or(Error::Missing)?;
            let origin = access.origin(scope, item)?;
            let provenance = provenance(item, hint.revision, origin)?;
            entries.push(Entry {
                id: row.id,
                category: category(row.category),
                availability: availability(row.availability),
                active: row.active,
                pinned: row.pinned,
                critical: row.critical,
                bytes: row.bytes,
                estimated_tokens: row.estimated_tokens,
                source_ids: row.source_ids,
                origin_evidence: row.origin.as_str().into(),
                provenance,
            });
        }
        Ok(PageResult {
            page: Page {
                version: CONTRACT_VERSION,
                revision: self.current().revision(),
                snapshot: self.current().fingerprint(),
                metadata_evidence: auth.as_str().into(),
                total: page.total,
                entries,
                has_more: page.next.is_some(),
            },
            next: page.next,
        })
    }
}

/// Read-only, bounded initial capture for the native panel. Subsequent
/// pages use the original opaque cursor and the same included-only filter.
/// All three projections share the exact borrowed session snapshot.
/// An authorization failure returns no partial capture.
pub struct IncludedCapture {
    pub header: Header,
    pub files: PageResult,
    pub instructions: PageResult,
}
impl Session {
    pub fn capture_included(
        &self,
        scope: &Scope,
        access: &mut impl PanelAccess,
        capacity: Option<&CapacityReport>,
        page_size: usize,
    ) -> Result<IncludedCapture, Error> {
        if !(1..=256).contains(&page_size) {
            return Err(Error::Invalid);
        }
        let header = self.dashboard_header(scope, access, capacity)?;
        let files = self.dashboard_page(
            scope,
            access,
            Filter::IncludedFiles,
            Sort::LedgerOrder,
            page_size,
            None,
        )?;
        let instructions = self.dashboard_page(
            scope,
            access,
            Filter::IncludedInstructions,
            Sort::LedgerOrder,
            page_size,
            None,
        )?;
        // Recheck aggregate authorization after assembling both lists.
        access.authorize_snapshot(scope, self.current().fingerprint(), self.instance)?;
        Ok(IncludedCapture {
            header,
            files,
            instructions,
        })
    }
}

/// The trusted host authorizes metadata access and registration separately.
/// Registering a provenance label must never confer content or tool access.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CatalogOperation {
    Register,
    Read,
}
pub trait CatalogAuthorization {
    fn snapshot(
        &mut self,
        scope: &Scope,
        snapshot: Hash,
        instance: u64,
    ) -> Result<EvidenceId, Error>;
    fn item(
        &mut self,
        scope: &Scope,
        item: &Item,
        operation: CatalogOperation,
    ) -> Result<(), Error>;
    /// Verify the actual F09 source identity (label, whole-file digest,
    /// chunk range and lines) and its relationship to the item's origin.
    /// This is distinct from authorization of the item itself.
    fn file(
        &mut self,
        scope: &Scope,
        item: &Item,
        reference: &crate::retrieval::ChunkRef,
        operation: CatalogOperation,
    ) -> Result<(), Error>;
    /// A persistent index hit is not a grant. The host checks both the exact
    /// source/range and current index revision under its live lease at read
    /// and registration. Existing hosts fail closed until implemented.
    #[cfg(feature = "fts-lab")]
    fn indexed_file(
        &mut self,
        _scope: &Scope,
        _item: &Item,
        _reference: &IndexedFile,
        _operation: CatalogOperation,
    ) -> Result<(), Error> {
        Err(Error::Protected)
    }
}
#[cfg(feature = "fts-lab")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexedFile {
    hit: crate::persistent_retrieval::Hit,
    revision: u64,
}
#[cfg(feature = "fts-lab")]
impl IndexedFile {
    pub fn hit(&self) -> &crate::persistent_retrieval::Hit {
        &self.hit
    }
    pub fn index_revision(&self) -> u64 {
        self.revision
    }
}
#[derive(PartialEq, Eq)]
struct CatalogEntry {
    record: OriginRecord,
    file: Option<crate::retrieval::ChunkRef>,
    #[cfg(feature = "fts-lab")]
    indexed: Option<IndexedFile>,
}

/// Concrete bounded metadata catalog. No source body or absolute file path
/// is retained. It can be reused by native projections while the host
/// maintains a live lease and checks authorization on every operation.
pub struct OriginCatalog<A> {
    scope: Scope,
    records: BTreeMap<String, CatalogEntry>,
    authorization: A,
}
impl<A: CatalogAuthorization> OriginCatalog<A> {
    pub fn new(scope: Scope, authorization: A) -> Self {
        Self {
            scope,
            records: BTreeMap::new(),
            authorization,
        }
    }
    fn check(&self, scope: &Scope) -> Result<(), Error> {
        if scope != &self.scope {
            return Err(Error::Protected);
        }
        Ok(())
    }
    fn insert(&mut self, item: &Item, entry: CatalogEntry) -> Result<(), Error> {
        if let Some(existing) = self.records.get(&item.id) {
            return if existing == &entry {
                Ok(())
            } else {
                Err(Error::Stale)
            };
        }
        if self.records.len() >= crate::MAX_ITEMS {
            return Err(Error::Capacity);
        }
        self.records.insert(item.id.clone(), entry);
        Ok(())
    }
    /// Register the origin of a file fragment using F09's actual index and
    /// exact grants. The fragment must match the immutable F07 item bytes
    /// and current workspace revision; a caller-provided label is not used.
    #[allow(clippy::too_many_arguments)]
    pub fn bind_file(
        &mut self,
        session: &Session,
        id: &str,
        index: &crate::retrieval::Index,
        allowed: &[crate::retrieval::SourceRef],
        selection: &crate::retrieval::Selection,
        chunk: usize,
        budget: crate::retrieval::QueryBudget,
    ) -> Result<(), Error> {
        self.check(&session.ledger.scope)?;
        let item = session.item(id).ok_or(Error::Missing)?;
        let hint = session.hints.get(id).ok_or(Error::Missing)?;
        if item.category != Category::File {
            return Err(Error::Invalid);
        }
        if hint.revision != Some(session.workspace_revision) {
            return Err(Error::Stale);
        }
        self.authorization
            .item(&self.scope, item, CatalogOperation::Register)?;
        let fragments = index
            .materialize(&self.scope, allowed, selection, budget)
            .map_err(|e| match e {
                crate::retrieval::Error::Denied => Error::Protected,
                crate::retrieval::Error::Stale => Error::Stale,
                crate::retrieval::Error::Missing => Error::Missing,
                crate::retrieval::Error::Capacity => Error::Capacity,
                _ => Error::Invalid,
            })?;
        let fragment = fragments.get(chunk).ok_or(Error::Missing)?;
        if crate::retrieval::content_hash(fragment.text.as_bytes()) != item.content
            || u64::try_from(fragment.text.len()).map_err(|_| Error::Overflow)? != item.bytes
        {
            return Err(Error::Stale);
        }
        self.authorization.file(
            &self.scope,
            item,
            fragment.reference,
            CatalogOperation::Register,
        )?;
        let (first, last) = fragment.reference.lines();
        let record = OriginRecord {
            content: item.content,
            origin: item.origin.clone(),
            revision: hint.revision,
            detail: Origin::File {
                relative_label: fragment.reference.source().label.as_str().to_owned(),
                lines: Some((
                    u64::try_from(first).map_err(|_| Error::Overflow)?,
                    u64::try_from(last).map_err(|_| Error::Overflow)?,
                )),
            },
        };
        provenance(item, hint.revision, Some(record.clone()))?;
        self.insert(
            item,
            CatalogEntry {
                record,
                file: Some(fragment.reference.clone()),
                #[cfg(feature = "fts-lab")]
                indexed: None,
            },
        )
    }

    /// Connect the F09 SQLite/FTS index to the F07 included-file panel.
    /// F09 revalidates the live DB revision, source digest, exact row/range
    /// and current approved source bytes before we bind metadata. This path
    /// is for direct files only: a PDF/OCR derivative must not be presented
    /// as physical source-file lines.
    #[cfg(feature = "fts-lab")]
    #[allow(clippy::too_many_arguments)]
    pub async fn bind_indexed_file(
        &mut self,
        session: &Session,
        id: &str,
        index: &mut crate::persistent_retrieval::IndexDb,
        grant: &crate::persistent_retrieval::Grant<'_>,
        selection: &crate::persistent_retrieval::Selection,
        hit_index: usize,
        current_text: &str,
        max_bytes: usize,
    ) -> Result<(), Error> {
        use crate::persistent_retrieval::Error as IndexError;
        self.check(&session.ledger.scope)?;
        let item = session.item(id).ok_or(Error::Missing)?;
        let hint = session.hints.get(id).ok_or(Error::Missing)?;
        if item.category != Category::File {
            return Err(Error::Invalid);
        }
        if hint.revision != Some(session.workspace_revision) {
            return Err(Error::Stale);
        }
        let hit = selection.hits().get(hit_index).ok_or(Error::Missing)?;
        let reference = hit.reference();
        if grant.scope != &self.scope
            || grant.reference != reference
            || reference.original != reference.indexed
            || reference.provenance != [0; 32]
        {
            return Err(Error::Protected);
        }
        let indexed = IndexedFile {
            hit: hit.clone(),
            revision: selection.revision(),
        };
        self.authorization
            .item(&self.scope, item, CatalogOperation::Register)?;
        self.authorization
            .indexed_file(&self.scope, item, &indexed, CatalogOperation::Register)?;
        let fragment = index
            .materialize(
                &self.scope,
                grant,
                selection,
                hit_index,
                current_text,
                max_bytes,
            )
            .await
            .map_err(|e| match e {
                IndexError::Denied => Error::Protected,
                IndexError::Stale | IndexError::Integrity => Error::Stale,
                IndexError::Capacity => Error::Capacity,
                IndexError::Sql => Error::Storage,
                _ => Error::Invalid,
            })?;
        if crate::retrieval::content_hash(fragment.as_bytes()) != item.content
            || u64::try_from(fragment.len()).map_err(|_| Error::Overflow)? != item.bytes
        {
            return Err(Error::Stale);
        }
        // The metadata grant may be revoked while SQLite was being read.
        self.authorization
            .item(&self.scope, item, CatalogOperation::Register)?;
        self.authorization
            .indexed_file(&self.scope, item, &indexed, CatalogOperation::Register)?;
        let (first, last) = hit.lines();
        let record = OriginRecord {
            content: item.content,
            origin: item.origin.clone(),
            revision: hint.revision,
            detail: Origin::File {
                relative_label: reference.original.label.as_str().to_owned(),
                lines: Some((
                    u64::try_from(first).map_err(|_| Error::Overflow)?,
                    u64::try_from(last).map_err(|_| Error::Overflow)?,
                )),
            },
        };
        provenance(item, hint.revision, Some(record.clone()))?;
        self.insert(
            item,
            CatalogEntry {
                record,
                file: None,
                indexed: Some(indexed),
            },
        )
    }

    /// Non-file metadata must come from the trusted skill/instruction or
    /// attachment catalog. Files can only be bound via the exact F09 path.
    pub fn bind_metadata(
        &mut self,
        session: &Session,
        id: &str,
        record: OriginRecord,
    ) -> Result<(), Error> {
        self.check(&session.ledger.scope)?;
        let item = session.item(id).ok_or(Error::Missing)?;
        let hint = session.hints.get(id).ok_or(Error::Missing)?;
        if item.category == Category::File {
            return Err(Error::Protected);
        }
        self.authorization
            .item(&self.scope, item, CatalogOperation::Register)?;
        provenance(item, hint.revision, Some(record.clone()))?;
        self.insert(
            item,
            CatalogEntry {
                record,
                file: None,
                #[cfg(feature = "fts-lab")]
                indexed: None,
            },
        )
    }
}
impl<A: CatalogAuthorization> PanelAccess for OriginCatalog<A> {
    fn authorize_snapshot(
        &mut self,
        scope: &Scope,
        snapshot: Hash,
        instance: u64,
    ) -> Result<EvidenceId, Error> {
        self.check(scope)?;
        self.authorization.snapshot(scope, snapshot, instance)
    }
    fn origin(&mut self, scope: &Scope, item: &Item) -> Result<Option<OriginRecord>, Error> {
        self.check(scope)?;
        self.authorization
            .item(scope, item, CatalogOperation::Read)?;
        let Some(entry) = self.records.get(&item.id) else {
            return Ok(None);
        };
        if entry.record.content != item.content || entry.record.origin != item.origin {
            return Err(Error::Stale);
        }
        if let Some(reference) = &entry.file {
            self.authorization
                .file(scope, item, reference, CatalogOperation::Read)?;
        }
        #[cfg(feature = "fts-lab")]
        if let Some(reference) = &entry.indexed {
            self.authorization
                .indexed_file(scope, item, reference, CatalogOperation::Read)?;
        }
        Ok(Some(entry.record.clone()))
    }
}
