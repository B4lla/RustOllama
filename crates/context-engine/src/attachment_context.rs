//! Explicit local context handoff for verified attachment derivatives.
//! Content remains untrusted data; no prompt construction, tokenizer, export
//! consent, or automatic ledger mutation.
use crate::retrieval::{SourceRef, content_hash};
use crate::{
    Category, Confidentiality, Hash, Item, Scope, document_attachments as d, text_attachments as t,
};
use ai_domain::{EvidenceId, Observation};
use sha2::{Digest, Sha256};
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Denied,
    Stale,
    Capacity,
    Document(d::Error),
    Text(t::Error),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    DecodedText(t::Encoding),
    PdfPageText(u32),
    PageOcr(u32),
    ImageOcr,
    ImageCaption,
    TerminalOutput(Stream),
    GitDiff,
}
/// No Debug: text is confidential. Hash and range refer to derivative UTF-8,
/// never PDF coordinates or original UTF-16 bytes. Caption is not OCR.
pub struct Prepared<'a> {
    scope: Scope,
    revision: u64,
    original: SourceRef,
    derivative: SourceRef,
    origin: Origin,
    provenance: Hash,
    text: &'a str,
    item: Item,
}
impl<'a> Prepared<'a> {
    pub fn scope(&self) -> &Scope {
        &self.scope
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn original(&self) -> &SourceRef {
        &self.original
    }
    pub fn derivative(&self) -> &SourceRef {
        &self.derivative
    }
    pub fn origin(&self) -> Origin {
        self.origin
    }
    pub fn provenance(&self) -> Hash {
        self.provenance
    }
    pub fn item(&self) -> &Item {
        &self.item
    }
    pub fn text(&self) -> &'a str {
        self.text
    }
    pub fn into_item(self) -> Item {
        self.item
    }
}
fn field(h: &mut Sha256, b: &[u8]) {
    h.update((b.len() as u64).to_le_bytes());
    h.update(b);
}
pub(crate) fn document_provenance(d: &d::Derivative) -> Hash {
    let mut h = Sha256::new();
    h.update(b"f09-document-provenance-v1");
    match d.location {
        d::Location::Page(n) => {
            h.update([1]);
            h.update(n.to_le_bytes());
        }
        d::Location::Image => h.update([2]),
    }
    h.update([match d.extractor.method {
        d::Method::PdfText => 1,
        d::Method::Ocr => 2,
        d::Method::Caption => 3,
    }]);
    h.update(d.extractor.executable_hash);
    h.update(d.extractor.configuration_hash);
    h.finalize().into()
}
pub(crate) fn text_provenance(l: &t::Lineage) -> Hash {
    let mut h = Sha256::new();
    h.update(b"f09-text-provenance-v1");
    h.update([match l.encoding {
        t::Encoding::Utf8 => 1,
        t::Encoding::Utf8Bom => 2,
        t::Encoding::Utf16Le => 3,
        t::Encoding::Utf16Be => 4,
    }]);
    h.update([match l.kind {
        t::Kind::Text => 1,
        t::Kind::Code => 2,
        t::Kind::Log => 3,
    }]);
    h.update((l.input_bytes as u64).to_le_bytes());
    h.update((l.output_bytes as u64).to_le_bytes());
    h.finalize().into()
}
// Preserve explicit provenance, scope, range and budget at the trust boundary.
#[allow(clippy::too_many_arguments)]
fn prepare<'a>(
    scope: &Scope,
    revision: u64,
    original: &SourceRef,
    derivative: &SourceRef,
    origin: Origin,
    provenance: Hash,
    text: &'a str,
    range: std::ops::Range<usize>,
    max_bytes: usize,
    evidence: EvidenceId,
) -> Result<Prepared<'a>, Error> {
    if content_hash(text.as_bytes()) != derivative.hash {
        return Err(Error::Stale);
    }
    let fragment = text.get(range.clone()).ok_or(Error::Invalid)?;
    if fragment.is_empty() || max_bytes == 0 {
        return Err(Error::Invalid);
    }
    if fragment.len() > max_bytes {
        return Err(Error::Capacity);
    }
    let hash = content_hash(fragment.as_bytes());
    let mut h = Sha256::new();
    h.update(b"f09-attachment-context-v1");
    for id in [
        scope.owner.as_str(),
        scope.workspace.as_str(),
        scope.project.as_ref().map_or("", |p| p.as_str()),
        scope.conversation.as_str(),
    ] {
        field(&mut h, id.as_bytes());
    }
    field(&mut h, original.label.as_str().as_bytes());
    h.update(original.hash);
    field(&mut h, derivative.label.as_str().as_bytes());
    h.update(derivative.hash);
    h.update(provenance);
    h.update(revision.to_le_bytes());
    h.update((range.start as u64).to_le_bytes());
    h.update((range.end as u64).to_le_bytes());
    let id = format!("attachment-{:x}", h.finalize());
    let item = Item {
        id,
        category: Category::Attachment,
        content: hash,
        origin: evidence,
        bytes: fragment.len() as u64,
        pinned: false,
        critical: false,
        confidentiality: Confidentiality::LocalOnly,
        sources: Vec::new(),
        tokens: Observation::Unknown,
    };
    Ok(Prepared {
        scope: scope.clone(),
        revision,
        original: original.clone(),
        derivative: derivative.clone(),
        origin,
        provenance,
        text: fragment,
        item,
    })
}
pub fn document<'a>(
    doc: &'a d::Document,
    grant: &d::Grant<'_>,
    location: d::Location,
    range: std::ops::Range<usize>,
    max_bytes: usize,
    evidence: EvidenceId,
) -> Result<Prepared<'a>, Error> {
    let part = doc.derivative(grant, location).map_err(Error::Document)?;
    let origin = match (location, part.extractor.method) {
        (d::Location::Page(n), d::Method::PdfText) => Origin::PdfPageText(n),
        (d::Location::Page(n), d::Method::Ocr) => Origin::PageOcr(n),
        (d::Location::Image, d::Method::Ocr) => Origin::ImageOcr,
        (d::Location::Image, d::Method::Caption) => Origin::ImageCaption,
        _ => return Err(Error::Invalid),
    };
    let text = doc
        .preview(grant, location, doc.limits().page_bytes)
        .map_err(Error::Document)?;
    prepare(
        doc.scope(grant).map_err(Error::Document)?,
        doc.revision(),
        &part.original,
        &part.reference,
        origin,
        document_provenance(part),
        text,
        range,
        max_bytes,
        evidence,
    )
}
pub fn decoded_text<'a>(
    attachment: &'a t::TextAttachment,
    grant: &t::Grant<'_>,
    range: std::ops::Range<usize>,
    max_bytes: usize,
    evidence: EvidenceId,
) -> Result<Prepared<'a>, Error> {
    let l = attachment.lineage(grant).map_err(Error::Text)?;
    let text = attachment
        .verified_text(grant, l.output_bytes.max(1))
        .map_err(Error::Text)?;
    prepare(
        grant.scope,
        grant.revision,
        &l.original,
        &l.derivative,
        Origin::DecodedText(l.encoding),
        text_provenance(l),
        text,
        range,
        max_bytes,
        evidence,
    )
}

/// Explicit terminal transcript captured by a trusted host, not a live shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    Stdout,
    Stderr,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Completion {
    Exited(i32),
    Cancelled,
    TimedOut,
    OutputLimit,
    ExitedWithoutCode,
}
pub struct TerminalCapture<'a> {
    pub source: &'a SourceRef,
    pub run: Hash,
    pub command: Hash,
    pub stream: Stream,
    pub completion: Completion,
    pub truncated: bool,
    pub text: &'a str,
}
/// Accept only exact, bounded, plain UTF-8 output. The host must explicitly
/// authorize this capture; never include command/environment or the other
/// stream implicitly. Truncation and completion are part of provenance.
pub fn terminal<'a>(
    scope: &Scope,
    revision: u64,
    capture: &TerminalCapture<'a>,
    approved_local: bool,
    range: std::ops::Range<usize>,
    max_bytes: usize,
    evidence: EvidenceId,
) -> Result<Prepared<'a>, Error> {
    if !approved_local {
        return Err(Error::Denied);
    }
    if capture.run == [0; 32]
        || capture.command == [0; 32]
        || capture
            .text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(Error::Invalid);
    }
    const MAX_CAPTURE: usize = 1024 * 1024;
    if capture.text.len() > MAX_CAPTURE || max_bytes > MAX_CAPTURE {
        return Err(Error::Capacity);
    }
    let mut h = Sha256::new();
    h.update(b"f09-terminal-context-v1");
    h.update(capture.run);
    h.update(capture.command);
    h.update([match capture.stream {
        Stream::Stdout => 1,
        Stream::Stderr => 2,
    }]);
    match capture.completion {
        Completion::Exited(n) => {
            h.update([1]);
            h.update(n.to_le_bytes());
        }
        Completion::Cancelled => h.update([2]),
        Completion::TimedOut => h.update([3]),
        Completion::OutputLimit => h.update([4]),
        Completion::ExitedWithoutCode => h.update([5]),
    }
    h.update([u8::from(capture.truncated)]);
    prepare(
        scope,
        revision,
        capture.source,
        capture.source,
        Origin::TerminalOutput(capture.stream),
        h.finalize().into(),
        capture.text,
        range,
        max_bytes,
        evidence,
    )
}

/// Receipt of an exact attachment batch committed to the local context ledger.
/// Host retains it until withdrawal, including across UI refresh. Not durable
/// authority, not a CAS reference and not proof of physical erasure.
pub struct Attached {
    scope: Scope,
    source: SourceRef,
    items: Vec<(String, Hash)>,
}
impl Attached {
    pub fn source(&self) -> &SourceRef {
        &self.source
    }
    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.items.iter().map(|(id, _)| id.as_str())
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LedgerError {
    Denied,
    Stale,
    Invalid,
    Lifecycle(crate::attachment_lifecycle::Error),
    Context(crate::Error),
}
/// Atomically append a batch from one exact original. The host must hold the
/// per-conversation/authority fence and supply the live workspace revision.
/// No prompt serialization, persistence, token count or provider effect.
#[allow(clippy::too_many_arguments)]
pub fn attach(
    ledger: &mut crate::Ledger,
    expected: Hash,
    revision: u64,
    registry: &crate::attachment_lifecycle::Registry,
    lease: &crate::attachment_lifecycle::Lease,
    parts: Vec<Prepared<'_>>,
    activity: crate::Activity,
    authorized: impl FnOnce(&SourceRef) -> bool,
) -> Result<Attached, LedgerError> {
    crate::idle(activity).map_err(LedgerError::Context)?;
    if ledger.current.fingerprint != expected {
        return Err(LedgerError::Stale);
    }
    registry
        .validate(&ledger.scope, lease)
        .map_err(LedgerError::Lifecycle)?;
    if parts.is_empty() {
        return Err(LedgerError::Invalid);
    }
    if ledger
        .items
        .len()
        .checked_add(parts.len())
        .is_none_or(|n| n > crate::MAX_ITEMS)
    {
        return Err(LedgerError::Context(crate::Error::Capacity));
    }
    if parts.iter().any(|p| {
        p.scope != ledger.scope
            || p.revision != revision
            || &p.original != lease.source()
            || p.item.confidentiality != Confidentiality::LocalOnly
            || p.item.category != Category::Attachment
            || !crate::valid_item(&p.item)
    }) {
        return Err(LedgerError::Stale);
    }
    let mut items = ledger.items.clone();
    let mut active = ledger.current.active.clone();
    let mut ids = Vec::with_capacity(parts.len());
    for p in parts {
        let item = p.into_item();
        ids.push((item.id.clone(), item.content));
        active.push(item.id.clone());
        if items.insert(item.id.clone(), item).is_some() {
            return Err(LedgerError::Context(crate::Error::Duplicate));
        }
    }
    let next = crate::snapshot(
        &ledger.scope,
        ledger.binding,
        ledger.budget,
        ledger.next_revision().map_err(LedgerError::Context)?,
        active,
        &items,
        None,
    )
    .map_err(LedgerError::Context)?;
    if !authorized(lease.source()) {
        return Err(LedgerError::Denied);
    }
    ledger.items = items;
    ledger.current = next;
    ledger.receipt = None;
    ledger.undo = None;
    Ok(Attached {
        scope: ledger.scope.clone(),
        source: lease.source().clone(),
        items: ids,
    })
}
/// Revoke first in Registry, then remove the exact attached metadata. The
/// receipt must originate from this attach path. Retry is idempotent when
/// every item is already absent; mixed/mismatched state fails closed.
/// Host must additionally withdraw index/CAS references before ACK.
pub fn detach(
    ledger: &mut crate::Ledger,
    expected: Hash,
    registry: &crate::attachment_lifecycle::Registry,
    ticket: &crate::attachment_lifecycle::Withdrawal,
    attached: &Attached,
    activity: crate::Activity,
) -> Result<bool, LedgerError> {
    crate::idle(activity).map_err(LedgerError::Context)?;
    if ledger.current.fingerprint != expected {
        return Err(LedgerError::Stale);
    }
    registry
        .state(&ledger.scope, ticket)
        .map_err(LedgerError::Lifecycle)?;
    if attached.scope != ledger.scope || &attached.source != ticket.source() {
        return Err(LedgerError::Denied);
    }
    let mut present = 0;
    for (id, hash) in &attached.items {
        if let Some(item) = ledger.items.get(id) {
            if item.category != Category::Attachment
                || item.content != *hash
                || item.confidentiality != Confidentiality::LocalOnly
                || !ledger.current.active.contains(id)
                || ledger.items.values().any(|i| i.sources.contains(id))
            {
                return Err(LedgerError::Stale);
            }
            present += 1;
        } else if ledger.current.active.contains(id) {
            return Err(LedgerError::Stale);
        }
    }
    if present == 0 {
        return Ok(false);
    }
    if present != attached.items.len() {
        return Err(LedgerError::Stale);
    }
    let mut items = ledger.items.clone();
    let mut active = ledger.current.active.clone();
    for (id, _) in &attached.items {
        items.remove(id);
    }
    active.retain(|id| !attached.items.iter().any(|(x, _)| x == id));
    let next = crate::snapshot(
        &ledger.scope,
        ledger.binding,
        ledger.budget,
        ledger.next_revision().map_err(LedgerError::Context)?,
        active,
        &items,
        None,
    )
    .map_err(LedgerError::Context)?;
    ledger.items = items;
    ledger.current = next;
    ledger.receipt = None;
    ledger.undo = None;
    Ok(true)
}

/// Multi-source atomic local attachment commit. Preserves caller order in
/// the context, returns one receipt per original for exact later withdrawal.
/// Every fragment has a live lease and a final per-source authority check.
/// Host must hold a fence across journal checks and this synchronous commit.
pub fn attach_many(
    ledger: &mut crate::Ledger,
    expected: Hash,
    revision: u64,
    registry: &crate::attachment_lifecycle::Registry,
    parts: Vec<(&crate::attachment_lifecycle::Lease, Prepared<'_>)>,
    activity: crate::Activity,
    mut authorized: impl FnMut(&SourceRef) -> bool,
) -> Result<Vec<Attached>, LedgerError> {
    crate::idle(activity).map_err(LedgerError::Context)?;
    if ledger.current.fingerprint != expected {
        return Err(LedgerError::Stale);
    }
    if parts.is_empty() {
        return Err(LedgerError::Invalid);
    }
    if ledger
        .items
        .len()
        .checked_add(parts.len())
        .is_none_or(|n| n > crate::MAX_ITEMS)
    {
        return Err(LedgerError::Context(crate::Error::Capacity));
    }
    let mut items = ledger.items.clone();
    let mut active = ledger.current.active.clone();
    let mut receipts: Vec<Attached> = Vec::new();
    for (lease, p) in parts {
        registry
            .validate(&ledger.scope, lease)
            .map_err(LedgerError::Lifecycle)?;
        if p.scope != ledger.scope
            || p.revision != revision
            || &p.original != lease.source()
            || p.item.confidentiality != Confidentiality::LocalOnly
            || p.item.category != Category::Attachment
            || !crate::valid_item(&p.item)
        {
            return Err(LedgerError::Stale);
        }
        let item = p.into_item();
        let key = (item.id.clone(), item.content);
        active.push(item.id.clone());
        if items.insert(item.id.clone(), item).is_some() {
            return Err(LedgerError::Context(crate::Error::Duplicate));
        }
        if let Some(r) = receipts.iter_mut().find(|r| &r.source == lease.source()) {
            r.items.push(key);
        } else {
            receipts.push(Attached {
                scope: ledger.scope.clone(),
                source: lease.source().clone(),
                items: vec![key],
            });
        }
    }
    let next = crate::snapshot(
        &ledger.scope,
        ledger.binding,
        ledger.budget,
        ledger.next_revision().map_err(LedgerError::Context)?,
        active,
        &items,
        None,
    )
    .map_err(LedgerError::Context)?;
    if receipts.iter().any(|r| !authorized(&r.source)) {
        return Err(LedgerError::Denied);
    }
    ledger.items = items;
    ledger.current = next;
    ledger.receipt = None;
    ledger.undo = None;
    Ok(receipts)
}

/// Convert selected verified diff hunks to local attachment metadata.
/// Caller must first verify parser boundaries, repository identity and ACL.
#[cfg(feature = "execution-attachments-lab")]
#[allow(clippy::too_many_arguments)]
pub(crate) fn git_fragment<'a>(
    scope: &Scope,
    revision: u64,
    source: &SourceRef,
    provenance: Hash,
    raw: &'a str,
    range: std::ops::Range<usize>,
    limit: usize,
    evidence: EvidenceId,
) -> Result<Prepared<'a>, Error> {
    if provenance == [0; 32] {
        return Err(Error::Invalid);
    }
    prepare(
        scope,
        revision,
        source,
        source,
        Origin::GitDiff,
        provenance,
        raw,
        range,
        limit,
        evidence,
    )
}
