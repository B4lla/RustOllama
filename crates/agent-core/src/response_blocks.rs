//! F06b: bounded declarative blocks; never evaluate model-supplied code.
//! Host assigns identity, reviews evidence and resolves question state.
//! No HTML renderer, network, filesystem, grant, or executable action.
pub mod archive;
pub mod client;
pub mod code;
pub mod consumer;
pub mod conversation;
pub mod delivery;
pub mod diagram;
pub mod presentation;
pub mod stream;
use crate::{Harness, Revision, questions, tools::digest};
use ai_domain::{EvidenceId, RunId};
use ai_tool_broker::Scope;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const MAX_WIRE: usize = 64 * 1024;
const MAX_BLOCKS: usize = 128;
const MAX_EVENTS: usize = 512;
const MAX_RETAINED: usize = 4 * 1024 * 1024;
const MAX_ROWS: usize = 256;
const MAX_COLUMNS: usize = 16;
const MAX_NUMBER: i64 = 1_000_000_000_000;
pub(super) fn id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}
pub(super) fn text(s: &str, max: usize) -> bool {
    !s.trim().is_empty()
        && s.len() <= max
        && !s.chars().any(|c| {
            c.is_control() && !matches!(c, '\n' | '\t')
                || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
}
fn number(n: i64) -> bool {
    (-MAX_NUMBER..=MAX_NUMBER).contains(&n)
}
fn valid(h: Revision) -> bool {
    h != [0; 32]
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Size,
    Schema,
    Bounds,
    Reference,
    Scope,
    Stale,
    Conflict,
    Capacity,
    Question,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Provenance {
    Example,
    Proposal,
    Estimated,
    Reported,
    Measured,
}
impl Provenance {
    fn needs_evidence(self) -> bool {
        matches!(self, Self::Estimated | Self::Reported | Self::Measured)
    }
    fn label(self) -> &'static str {
        match self {
            Self::Example => "example",
            Self::Proposal => "proposal",
            Self::Estimated => "estimated",
            Self::Reported => "reported",
            Self::Measured => "measured",
        }
    }
}
/// Trusted host catalog entry. It binds a reviewed exact typed body to
/// evidence, not merely an evidence ID supplied by the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Evidence {
    pub id: EvidenceId,
    pub scope: Scope,
    pub revision: Revision,
    pub reviewed_body: Revision,
    pub provenance: Provenance,
    pub observed_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(
    tag = "type",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Cell {
    Text(String),
    Integer(i64),
    Boolean(bool),
    Unknown,
}
impl Cell {
    fn valid(&self) -> bool {
        match self {
            Self::Text(s) => text(s, 1024),
            Self::Integer(n) => number(*n),
            _ => true,
        }
    }
    fn plain(&self) -> String {
        match self {
            Self::Text(s) => s.clone(),
            Self::Integer(n) => n.to_string(),
            Self::Boolean(b) => b.to_string(),
            Self::Unknown => "unknown".into(),
        }
    }
    fn order(&self, other: &Self) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        match (self, other) {
            (Self::Integer(a), Self::Integer(b)) => a.cmp(b),
            (Self::Text(a), Self::Text(b)) => a.cmp(b),
            (Self::Boolean(a), Self::Boolean(b)) => a.cmp(b),
            (Self::Unknown, Self::Unknown) => Ordering::Equal,
            (Self::Unknown, _) => Ordering::Greater,
            (_, Self::Unknown) => Ordering::Less,
            _ => self.plain().cmp(&other.plain()),
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ColumnType {
    Text,
    Integer,
    Boolean,
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Column {
    pub id: String,
    pub label: String,
    pub kind: ColumnType,
    pub unit: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    pub id: String,
    pub cells: Vec<Cell>,
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Table {
    pub columns: Vec<Column>,
    pub rows: Vec<Row>,
}
impl Table {
    fn validate(&self) -> Result<(), Error> {
        if self.columns.is_empty() || self.columns.len() > MAX_COLUMNS || self.rows.len() > MAX_ROWS
        {
            return Err(Error::Bounds);
        }
        let mut ids = BTreeSet::new();
        for c in &self.columns {
            if !id(&c.id)
                || !ids.insert(&c.id)
                || !text(&c.label, 160)
                || c.unit.as_ref().is_some_and(|s| !text(s, 32))
                || c.kind != ColumnType::Integer && c.unit.is_some()
            {
                return Err(Error::Schema);
            }
        }
        let mut rows = BTreeSet::new();
        for r in &self.rows {
            if !id(&r.id) || !rows.insert(&r.id) || r.cells.len() != self.columns.len() {
                return Err(Error::Schema);
            }
            for (c, v) in self.columns.iter().zip(&r.cells) {
                if !v.valid()
                    || !matches!(
                        (c.kind, v),
                        (_, Cell::Unknown)
                            | (ColumnType::Text, Cell::Text(_))
                            | (ColumnType::Integer, Cell::Integer(_))
                            | (ColumnType::Boolean, Cell::Boolean(_))
                    )
                {
                    return Err(Error::Schema);
                }
            }
        }
        Ok(())
    }
    /// Local stable sorting/filtering only; unknown cells always last.
    /// No new prompt or provider call. Returns row indices, not a mutation.
    pub fn view(
        &self,
        column: &str,
        descending: bool,
        filter: Option<&str>,
        offset: usize,
        limit: usize,
    ) -> Result<Vec<usize>, Error> {
        self.validate()?;
        if !(1..=128).contains(&limit) || offset > MAX_ROWS || filter.is_some_and(|s| !text(s, 128))
        {
            return Err(Error::Bounds);
        }
        let col = self
            .columns
            .iter()
            .position(|c| c.id == column)
            .ok_or(Error::Reference)?;
        let mut rows: Vec<_> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| {
                filter.is_none_or(|f| {
                    r.cells
                        .iter()
                        .any(|c| c.plain().to_lowercase().contains(&f.to_lowercase()))
                })
            })
            .map(|(i, _)| i)
            .collect();
        rows.sort_by(|a, b| {
            let x = &self.rows[*a].cells[col];
            let y = &self.rows[*b].cells[col];
            let ord = x.order(y);
            if descending && !matches!(x, Cell::Unknown) && !matches!(y, Cell::Unknown) {
                ord.reverse()
            } else {
                ord
            }
        });
        Ok(rows.into_iter().skip(offset).take(limit).collect())
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Metric {
    pub label: String,
    pub value: Option<i64>,
    pub unit: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChartKind {
    Bar,
    Line,
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Point {
    pub label: String,
    pub value: Option<i64>,
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Series {
    pub id: String,
    pub label: String,
    pub points: Vec<Point>,
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Chart {
    pub kind: ChartKind,
    pub unit: String,
    pub series: Vec<Series>,
}
impl Chart {
    fn validate(&self) -> Result<(), Error> {
        if !text(&self.unit, 32) || self.series.is_empty() || self.series.len() > 8 {
            return Err(Error::Bounds);
        }
        let mut ids = BTreeSet::new();
        let first = &self.series[0].points;
        if first.is_empty() || first.len() > 128 {
            return Err(Error::Bounds);
        }
        let mut labels = BTreeSet::new();
        for p in first {
            if !text(&p.label, 160) || !labels.insert(&p.label) {
                return Err(Error::Schema);
            }
        }
        for s in &self.series {
            if !id(&s.id)
                || !ids.insert(&s.id)
                || !text(&s.label, 160)
                || s.points.len() != first.len()
            {
                return Err(Error::Schema);
            }
            for (p, f) in s.points.iter().zip(first) {
                if p.label != f.label || p.value.is_some_and(|v| !number(v)) {
                    return Err(Error::Schema);
                }
            }
        }
        Ok(())
    }
    /// Integer chart domain; unknown points are gaps, never zero.
    pub fn domain(&self) -> Result<Option<(i64, i64)>, Error> {
        self.validate()?;
        let mut it = self
            .series
            .iter()
            .flat_map(|s| s.points.iter().filter_map(|p| p.value));
        let Some(first) = it.next() else {
            return Ok(None);
        };
        let (mut lo, mut hi) = it.fold((first, first), |(a, b), n| (a.min(n), b.max(n)));
        if self.kind == ChartKind::Bar {
            lo = lo.min(0);
            hi = hi.max(0);
        }
        if lo == hi {
            lo -= 1;
            hi += 1;
        }
        Ok(Some((lo, hi)))
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub id: String,
    pub label: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(
    tag = "kind",
    content = "payload",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Body {
    Markdown { source: String },
    Diagram(diagram::Spec),
    Table(Table),
    Checklist { items: Vec<Check> },
    Metric(Metric),
    Chart(Chart),
    Code(code::Code),
    FileChanges(code::FileChanges),
}
impl Body {
    pub fn fingerprint(&self) -> Result<Revision, Error> {
        self.validate()?;
        let bytes = serde_json::to_vec(self).map_err(|_| Error::Schema)?;
        if bytes.len() > MAX_WIRE {
            return Err(Error::Size);
        }
        let mut input = b"rustollama-response-body-v1\0".to_vec();
        input.extend_from_slice(&bytes);
        Ok(digest(&input))
    }
    fn validate(&self) -> Result<(), Error> {
        match self {
            Self::Markdown { source } if text(source, 32 * 1024) => Ok(()),
            Self::Markdown { .. } => Err(Error::Bounds),
            Self::Diagram(d) => d.validate(),
            Self::Table(t) => t.validate(),
            Self::Checklist { items } => {
                let mut ids = BTreeSet::new();
                if items.is_empty()
                    || items.len() > 64
                    || items
                        .iter()
                        .any(|i| !id(&i.id) || !ids.insert(&i.id) || !text(&i.label, 512))
                {
                    return Err(Error::Schema);
                }
                Ok(())
            }
            Self::Metric(m)
                if text(&m.label, 160) && text(&m.unit, 32) && m.value.is_none_or(number) =>
            {
                Ok(())
            }
            Self::Metric(_) => Err(Error::Bounds),
            Self::Chart(c) => c.validate(),
            Self::Code(c) => c.validate(),
            Self::FileChanges(c) => c.validate(),
        }
    }
    /// Always plain text, never an HTML/Markdown interpretation of model
    /// markup. Native renderer may implement an explicitly safe subset.
    fn fallback(&self) -> String {
        match self {
            Self::Markdown { source } => source.clone(),
            Self::Diagram(d) => d.plain(),
            Self::Code(c) => c.source.clone(),
            Self::FileChanges(c) => c.plain(),
            Self::Table(t) => {
                let mut out = t
                    .columns
                    .iter()
                    .map(|c| match &c.unit {
                        Some(u) => format!("{} ({})", c.label, u),
                        None => c.label.clone(),
                    })
                    .collect::<Vec<_>>()
                    .join("\t");
                for r in &t.rows {
                    out.push('\n');
                    out.push_str(
                        &r.cells
                            .iter()
                            .map(Cell::plain)
                            .collect::<Vec<_>>()
                            .join("\t"),
                    );
                }
                out
            }
            Self::Checklist { items } => items
                .iter()
                .map(|i| format!("[ ] {}", i.label))
                .collect::<Vec<_>>()
                .join("\n"),
            Self::Metric(m) => format!(
                "{}: {} {}",
                m.label,
                m.value.map_or("unknown".into(), |v| v.to_string()),
                m.unit
            ),
            Self::Chart(c) => c
                .series
                .iter()
                .map(|s| {
                    format!(
                        "{} ({}):\n{}",
                        s.label,
                        c.unit,
                        s.points
                            .iter()
                            .map(|p| format!(
                                "{}: {}",
                                p.label,
                                p.value.map_or("unknown".into(), |v| v.to_string())
                            ))
                            .collect::<Vec<_>>()
                            .join("\n")
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    pub schema_version: u32,
    pub provenance: Provenance,
    pub evidence: Vec<String>,
    pub body: Body,
}
impl Proposal {
    pub fn parse(raw: &str) -> Result<Self, Error> {
        if raw.is_empty() || raw.len() > MAX_WIRE {
            return Err(Error::Size);
        }
        let p: Self = serde_json::from_str(raw).map_err(|_| Error::Schema)?;
        if p.schema_version != 1
            || p.evidence.len() > 32
            || p.evidence.iter().any(|e| !id(e))
            || p.evidence.iter().collect::<BTreeSet<_>>().len() != p.evidence.len()
        {
            return Err(Error::Schema);
        }
        p.body.fingerprint()?;
        Ok(p)
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Context {
    pub scope: Scope,
    pub run: RunId,
    pub turn: u32,
    pub workspace_revision: Revision,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    pub context: Context,
    pub block: String,
    pub revision: u32,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    Visual(Body),
    Question {
        key: Box<questions::Key>,
        spec: questions::Spec,
    },
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub key: Key,
    pub provenance: Provenance,
    pub evidence: Vec<EvidenceId>,
    pub content: Content,
    pub fallback: String,
    pub fingerprint: Revision,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventKind {
    Created,
    Validated,
    Updated,
    Rejected,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub sequence: u64,
    pub kind: EventKind,
    pub key: Key,
    pub error: Option<Error>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Receipt {
    Accepted(Key),
    Rejected(Error),
}
struct Seen {
    key: Key,
    input: Revision,
    receipt: Receipt,
}
pub struct Store {
    context: Context,
    blocks: BTreeMap<String, Block>,
    seen: BTreeMap<String, Seen>,
    events: Vec<Event>,
    bytes: usize,
    checks: BTreeMap<String, BTreeSet<String>>,
    order: Vec<String>,
}
impl Store {
    pub fn new(context: Context) -> Result<Self, Error> {
        if context.scope.conversation.is_none()
            || context.turn == 0
            || !valid(context.workspace_revision)
        {
            return Err(Error::Scope);
        }
        Ok(Self {
            context,
            blocks: BTreeMap::new(),
            seen: BTreeMap::new(),
            events: Vec::new(),
            bytes: 0,
            checks: BTreeMap::new(),
            order: Vec::new(),
        })
    }
    pub fn blocks(&self) -> impl Iterator<Item = &Block> {
        self.order.iter().filter_map(|id| self.blocks.get(id))
    }
    pub fn events(&self) -> &[Event] {
        &self.events
    }
    fn check_key(&self, k: &Key) -> Result<(), Error> {
        if k.context != self.context || !id(&k.block) || k.revision == 0 {
            return Err(Error::Scope);
        }
        Ok(())
    }
    fn preflight(&self, k: &Key, event: &str, input: Revision) -> Result<Option<Receipt>, Error> {
        self.check_key(k)?;
        if !id(event) {
            return Err(Error::Schema);
        }
        if let Some(old) = self.seen.get(event) {
            return if old.key == *k && old.input == input {
                Ok(Some(old.receipt.clone()))
            } else {
                Err(Error::Conflict)
            };
        }
        if self.seen.len() >= MAX_EVENTS / 2 || self.events.len() + 2 > MAX_EVENTS {
            return Err(Error::Capacity);
        }
        let expected = match self.blocks.get(&k.block) {
            Some(b) => b.key.revision.checked_add(1).ok_or(Error::Capacity)?,
            None => {
                if self.blocks.len() >= MAX_BLOCKS {
                    return Err(Error::Capacity);
                }
                1
            }
        };
        if k.revision != expected {
            return Err(Error::Stale);
        }
        Ok(None)
    }
    fn push(&mut self, kind: EventKind, key: &Key, error: Option<Error>) {
        self.events.push(Event {
            sequence: self.events.len() as u64 + 1,
            kind,
            key: key.clone(),
            error,
        });
    }
    fn record(
        &mut self,
        event: &str,
        key: Key,
        input: Revision,
        result: Result<Block, Error>,
    ) -> Receipt {
        let receipt = match result {
            Ok(b) => {
                // Fingerprint, fallback and typed payload are all retained;
                // bound cumulative bytes as well as the number of blocks.
                let size = match &b.content {
                    Content::Visual(x) => serde_json::to_vec(x).map(|v| v.len()),
                    Content::Question { spec, .. } => serde_json::to_vec(spec).map(|v| v.len()),
                }
                .unwrap_or(MAX_RETAINED);
                let old = self.blocks.get(&key.block).map_or(0, |b| {
                    b.fallback.len()
                        + match &b.content {
                            Content::Visual(x) => serde_json::to_vec(x)
                                .map(|v| v.len())
                                .unwrap_or(MAX_RETAINED),
                            Content::Question { spec, .. } => serde_json::to_vec(spec)
                                .map(|v| v.len())
                                .unwrap_or(MAX_RETAINED),
                        }
                });
                let next = self
                    .bytes
                    .saturating_sub(old)
                    .saturating_add(size)
                    .saturating_add(b.fallback.len());
                if next > MAX_RETAINED {
                    self.push(EventKind::Rejected, &key, Some(Error::Capacity));
                    Receipt::Rejected(Error::Capacity)
                } else {
                    let update = self.blocks.contains_key(&key.block);
                    if !update {
                        self.order.push(key.block.clone());
                    }
                    self.push(
                        if update {
                            EventKind::Updated
                        } else {
                            EventKind::Created
                        },
                        &key,
                        None,
                    );
                    self.push(EventKind::Validated, &key, None);
                    self.checks.remove(&key.block);
                    self.bytes = next;
                    self.blocks.insert(key.block.clone(), b);
                    Receipt::Accepted(key.clone())
                }
            }
            Err(e) => {
                self.push(EventKind::Rejected, &key, Some(e));
                Receipt::Rejected(e)
            }
        };
        self.seen.insert(
            event.into(),
            Seen {
                key,
                input,
                receipt: receipt.clone(),
            },
        );
        receipt
    }
    /// Complete frame only. Invalid payloads emit a bounded error, not
    /// the raw model output; previous valid block remains unchanged.
    pub fn ingest(
        &mut self,
        key: Key,
        event: &str,
        raw: &str,
        catalog: &[Evidence],
        now: u64,
    ) -> Result<Receipt, Error> {
        if raw.len() > MAX_WIRE || catalog.len() > 256 {
            return Err(Error::Size);
        }
        let input = digest(raw.as_bytes());
        if let Some(r) = self.preflight(&key, event, input)? {
            return Ok(r);
        }
        let result = (|| {
            if matches!(
                self.blocks.get(&key.block).map(|b| &b.content),
                Some(Content::Question { .. })
            ) {
                return Err(Error::Question);
            }
            let p = Proposal::parse(raw)?;
            let fingerprint = p.body.fingerprint()?;
            if p.provenance.needs_evidence() == p.evidence.is_empty() {
                return Err(Error::Reference);
            }
            let mut evidence = Vec::new();
            for id in &p.evidence {
                let mut found = catalog.iter().filter(|e| e.id.as_str() == id);
                let e = found.next().ok_or(Error::Reference)?;
                if found.next().is_some()
                    || e.scope != key.context.scope
                    || e.revision != key.context.workspace_revision
                    || e.reviewed_body != fingerprint
                    || e.provenance != p.provenance
                    || e.observed_ms > now
                {
                    return Err(Error::Reference);
                }
                evidence.push(e.id.clone());
            }
            let fallback = format!("[{}]\n{}", p.provenance.label(), p.body.fallback());
            Ok(Block {
                key: key.clone(),
                provenance: p.provenance,
                evidence,
                content: Content::Visual(p.body),
                fallback,
                fingerprint,
            })
        })();
        Ok(self.record(event, key, input, result))
    }
    /// Transport failures carry only a constant reason, never raw bytes.
    pub(crate) fn reject_frame(
        &mut self,
        key: Key,
        event: &str,
        input: Revision,
        error: Error,
    ) -> Result<Receipt, Error> {
        if let Some(r) = self.preflight(&key, event, input)? {
            return Ok(r);
        }
        Ok(self.record(event, key, input, Err(error)))
    }
    pub fn rejection_text(&self, event: &str) -> Option<&'static str> {
        match &self.seen.get(event)?.receipt {
            Receipt::Rejected(_) => Some(
                "Structured response unavailable; the previous valid content, if any, is unchanged.",
            ),
            _ => None,
        }
    }
    pub fn diagram_svg(&self, key: &Key) -> Result<String, Error> {
        self.check_key(key)?;
        let b = self
            .blocks
            .get(&key.block)
            .filter(|b| b.key == *key)
            .ok_or(Error::Stale)?;
        let Content::Visual(Body::Diagram(d)) = &b.content else {
            return Err(Error::Schema);
        };
        d.svg(b.provenance.label())
    }
    /// Trusted host supplies the exact reviewed source binding and live
    /// authorization; this function never opens a file.
    pub fn source(
        &self,
        key: &Key,
        link: &diagram::SourceRef,
        current: Revision,
        observed_file: Option<Revision>,
        authorized: bool,
    ) -> Result<diagram::SourceState, Error> {
        self.check_key(key)?;
        let b = self
            .blocks
            .get(&key.block)
            .filter(|b| b.key == *key)
            .ok_or(Error::Stale)?;
        let Content::Visual(Body::Diagram(d)) = &b.content else {
            return Err(Error::Schema);
        };
        if !authorized {
            return Err(Error::Scope);
        }
        if link.key != *key
            || link.body != b.fingerprint
            || !d.nodes.iter().any(|n| n.id == link.node)
        {
            return Err(Error::Reference);
        }
        link.validate()?;
        Ok(
            if current != key.context.workspace_revision
                || observed_file.is_some_and(|h| h != link.file_sha256)
            {
                diagram::SourceState::Stale
            } else if observed_file.is_none() {
                diagram::SourceState::Unknown
            } else {
                diagram::SourceState::Current
            },
        )
    }
    /// Questions originate exclusively from the existing broker. Model
    /// JSON cannot create a question block or invoke an answer callback.
    pub fn attach_question(
        &mut self,
        key: Key,
        event: &str,
        harness: &Harness,
    ) -> Result<Receipt, Error> {
        self.check_key(&key)?;
        let (request, status, _, _) = harness.question().ok_or(Error::Question)?;
        let q = &request.key;
        if status != questions::Status::Pending
            || q.scope != key.context.scope
            || q.run != key.context.run
            || q.turn != key.context.turn
            || q.revision != key.context.workspace_revision
        {
            return Err(Error::Scope);
        }
        // This digest and incarnation come from the broker, never model IDs.
        let mut input = q.spec_sha256.to_vec();
        input.extend_from_slice(&q.incarnation.to_be_bytes());
        let input = digest(&input);
        if let Some(r) = self.preflight(&key, event, input)? {
            return Ok(r);
        }
        if self.blocks.contains_key(&key.block)
            || self
                .blocks
                .values()
                .any(|b| matches!(&b.content,Content::Question{key,..} if key.as_ref()==q))
        {
            return Err(Error::Conflict);
        }
        let fallback = format!(
            "{}\n{}",
            request.spec.reason,
            request
                .spec
                .questions
                .iter()
                .map(|x| x.prompt.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        );
        let block = Block {
            key: key.clone(),
            provenance: Provenance::Proposal,
            evidence: vec![],
            content: Content::Question {
                key: Box::new(q.clone()),
                spec: request.spec.clone(),
            },
            fallback,
            fingerprint: q.spec_sha256,
        };
        Ok(self.record(event, key, input, Ok(block)))
    }
    /// A native view resolves the live broker state, never cached answers.
    /// An expired/answered/stale question is not an interactive request.
    pub fn question_active(&self, key: &Key, h: &Harness, elapsed_ms: u64) -> Result<bool, Error> {
        self.check_key(key)?;
        let block = self
            .blocks
            .get(&key.block)
            .filter(|b| b.key == *key)
            .ok_or(Error::Stale)?;
        let Content::Question { key: q, .. } = &block.content else {
            return Err(Error::Question);
        };
        Ok(h.question().is_some_and(|(r, status, _, _)| {
            &r.key == q.as_ref()
                && status == questions::Status::Pending
                && elapsed_ms >= r.created_ms
                && elapsed_ms < r.expires_ms
        }))
    }
    /// Local presentation state only. It never certifies completion of a
    /// task, modifies a tool policy or inserts a user/model message.
    pub fn check(&mut self, key: &Key, item: &str, checked: bool) -> Result<(), Error> {
        self.check_key(key)?;
        let b = self
            .blocks
            .get(&key.block)
            .filter(|b| b.key == *key)
            .ok_or(Error::Stale)?;
        let Content::Visual(Body::Checklist { items }) = &b.content else {
            return Err(Error::Schema);
        };
        if !items.iter().any(|i| i.id == item) {
            return Err(Error::Reference);
        }
        let set = self.checks.entry(key.block.clone()).or_default();
        if checked {
            set.insert(item.into());
        } else {
            set.remove(item);
        }
        Ok(())
    }
    pub fn checked(&self, key: &Key) -> Result<Vec<String>, Error> {
        self.check_key(key)?;
        let b = self
            .blocks
            .get(&key.block)
            .filter(|b| b.key == *key)
            .ok_or(Error::Stale)?;
        if !matches!(&b.content, Content::Visual(Body::Checklist { .. })) {
            return Err(Error::Schema);
        }
        Ok(self
            .checks
            .get(&key.block)
            .into_iter()
            .flatten()
            .cloned()
            .collect())
    }
}
