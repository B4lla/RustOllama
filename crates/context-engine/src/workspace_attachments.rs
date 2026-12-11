//! Explicit workspace attachment adapter over the existing F04 workspace API.
//! Only private, quiescent workspaces supported by that API. The trusted host
//! must authenticate scope/root identity, hold a workspace/authority fence,
//! and supply live per-file decisions. No OS sandbox, automatic discovery,
//! raw binary reads, CAS writes, auto-indexing or provider transport.
use crate::{
    Hash, Scope, attachment_draft as draft, attachment_journal as journal,
    index_reconcile as cycle, persistent_retrieval as index,
    retrieval::{Admission, Label, SourceRef, content_hash},
    text_attachments as text,
};
use ai_workspace::Workspace;
use sha2::Digest;
use std::collections::BTreeSet;

const MAX_FILES: usize = 128;
const MAX_FILE: usize = ai_workspace::MAX_FILE;
const MAX_TOTAL: usize = 16 * 1024 * 1024;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Denied,
    Stale,
    Capacity,
    Cancelled,
    Workspace,
    Journal(journal::Error),
    Index(index::Error),
    Text(text::Error),
    Draft(draft::Error),
    Context(crate::attachment_context::LedgerError),
}
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub files: usize,
    pub file_bytes: usize,
    pub total_bytes: usize,
}
impl Limits {
    fn valid(self) -> bool {
        (1..=MAX_FILES).contains(&self.files)
            && (1..=MAX_FILE).contains(&self.file_bytes)
            && self.total_bytes >= self.file_bytes
            && self.total_bytes <= MAX_TOTAL
    }
}
/// Host identity and ACL are not derived from paths, hashes or the workspace
/// object. Use one explicit immutable namespace reserved for this workspace.
pub struct Session<'a> {
    workspace: &'a Workspace,
    scope: Scope,
    revision: u64,
    namespace: Label,
    root_binding: Hash,
    limits: Limits,
}
/// Metadata only, no file reads or automatic descendant admission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub relative: Label,
    pub directory: bool,
    pub bytes: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Directory {
    pub entries: Vec<Entry>,
    pub omitted: usize,
}
/// No Debug: text bytes must never be logged. Snapshot valid only for the
/// exact workspace/session revision and original hash.
pub struct Captured {
    scope: Scope,
    revision: u64,
    root_binding: Hash,
    relative: Label,
    source: SourceRef,
    text: String,
}
impl Captured {
    pub fn source(&self) -> &SourceRef {
        &self.source
    }
    pub fn relative(&self) -> &Label {
        &self.relative
    }
    pub fn bytes(&self) -> usize {
        self.text.len()
    }
    pub fn candidate(&self) -> draft::Candidate {
        draft::Candidate {
            id: self.relative.clone(),
            source: self.source.clone(),
            origin: draft::Origin::Workspace,
            media: draft::Media::Text,
            bytes: Some(self.text.len() as u64),
            status: draft::Status::ApprovedLocal,
        }
    }
}
fn qualified(namespace: &Label, relative: &Label) -> Result<Label, Error> {
    Label::parse(&format!("{}/{}", namespace.as_str(), relative.as_str()))
        .map_err(|_| Error::Invalid)
}
fn gate(
    cancelled: &mut impl FnMut() -> bool,
    live: &mut impl FnMut() -> bool,
) -> Result<(), Error> {
    if cancelled() {
        return Err(Error::Cancelled);
    }
    if !live() {
        return Err(Error::Stale);
    }
    Ok(())
}
impl<'a> Session<'a> {
    pub fn new(
        workspace: &'a Workspace,
        scope: Scope,
        revision: u64,
        namespace: Label,
        root_binding: Hash,
        limits: Limits,
        host_authenticated: bool,
    ) -> Result<Self, Error> {
        if !host_authenticated {
            return Err(Error::Denied);
        }
        if root_binding == [0; 32] || !limits.valid() {
            return Err(Error::Invalid);
        }
        Ok(Self {
            workspace,
            scope,
            revision,
            namespace,
            root_binding,
            limits,
        })
    }
    fn check(&self, scope: &Scope, revision: u64, root_binding: Hash) -> Result<(), Error> {
        if scope != &self.scope {
            return Err(Error::Denied);
        }
        if revision != self.revision || root_binding != self.root_binding {
            return Err(Error::Stale);
        }
        Ok(())
    }
    /// List one explicitly approved directory. Hidden/excluded paths follow
    /// workspace policy; host must also authorize the directory itself and
    /// each returned child. Omitted entries do NOT imply deletion.
    pub fn directory(
        &self,
        scope: &Scope,
        revision: u64,
        root_binding: Hash,
        folder: Option<&Label>,
        mut approved: impl FnMut(Option<&Label>) -> bool,
        mut live: impl FnMut() -> bool,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<Directory, Error> {
        self.check(scope, revision, root_binding)?;
        gate(&mut cancelled, &mut live)?;
        if !approved(folder) {
            return Err(Error::Denied);
        }
        let listing = self
            .workspace
            .list(folder.map(Label::as_str))
            .map_err(|_| Error::Workspace)?;
        let mut entries = Vec::new();
        let mut omitted = listing.skipped;
        for e in listing.entries {
            gate(&mut cancelled, &mut live)?;
            let relative = match folder {
                Some(f) => Label::parse(&format!("{}/{}", f.as_str(), e.name)),
                None => Label::parse(&e.name),
            };
            let Ok(relative) = relative else {
                omitted += 1;
                continue;
            };
            if !approved(Some(&relative)) {
                omitted += 1;
                continue;
            }
            if entries.len() >= self.limits.files {
                return Err(Error::Capacity);
            }
            entries.push(Entry {
                relative,
                directory: e.directory,
                bytes: e.bytes,
            });
        }
        gate(&mut cancelled, &mut live)?;
        Ok(Directory { entries, omitted })
    }
    /// Explicit path selection, no folder recursion. Authorize the path
    /// before the read and the exact hash/qualified label afterwards.
    /// The existing workspace API is UTF-8 only; no lossy transcoding.
    pub fn capture(
        &self,
        scope: &Scope,
        revision: u64,
        root_binding: Hash,
        relative: &Label,
        expected_hash: Option<Hash>,
        mut approved_path: impl FnMut(&Label) -> bool,
        mut approved_source: impl FnMut(&SourceRef) -> bool,
        mut live: impl FnMut() -> bool,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<Captured, Error> {
        self.check(scope, revision, root_binding)?;
        gate(&mut cancelled, &mut live)?;
        if !approved_path(relative) {
            return Err(Error::Denied);
        }
        let label = qualified(&self.namespace, relative)?;
        let view = self
            .workspace
            .read(relative.as_str(), 0, self.limits.file_bytes)
            .map_err(|_| Error::Workspace)?;
        if view.total_bytes == 0 || view.total_bytes > self.limits.file_bytes {
            return Err(Error::Capacity);
        }
        if view.offset != 0 || view.text.len() != view.total_bytes {
            return Err(Error::Stale);
        }
        let hash = content_hash(view.text.as_bytes());
        if view.sha256 != format!("{:x}", sha2::Sha256::digest(view.text.as_bytes()))
            || expected_hash.is_some_and(|h| h != hash)
        {
            return Err(Error::Stale);
        }
        let source = SourceRef { label, hash };
        if !approved_source(&source) {
            return Err(Error::Denied);
        }
        // Reuse text ingest's format allowlist and binary/control validation.
        let g = text::Grant {
            scope,
            revision,
            original: &source,
            admission: Admission::ApprovedLocalText,
        };
        let verified = text::ingest(
            scope,
            revision,
            &source,
            &g,
            view.text.as_bytes(),
            text::Limits {
                input_bytes: self.limits.file_bytes,
                output_bytes: self.limits.file_bytes,
            },
            &mut cancelled,
        )
        .map_err(Error::Text)?;
        let lineage = verified.lineage(&g).map_err(Error::Text)?;
        // Index original UTF-8 only; BOM/converted data requires derivative
        // ingestion, not a direct workspace index reference.
        if lineage.original != lineage.derivative {
            return Err(Error::Invalid);
        }
        gate(&mut cancelled, &mut live)?;
        Ok(Captured {
            scope: scope.clone(),
            revision,
            root_binding,
            relative: relative.clone(),
            source,
            text: view.text,
        })
    }
    fn current(&self, c: &Captured) -> Result<(), Error> {
        self.check(&c.scope, c.revision, c.root_binding)?;
        if c.source.label != qualified(&self.namespace, &c.relative)?
            || content_hash(c.text.as_bytes()) != c.source.hash
        {
            return Err(Error::Stale);
        }
        Ok(())
    }
    /// Construct a local attachment from exact captured bytes, rechecking
    /// the authenticated path/source and durable journal before materializing.
    pub async fn materialize(
        &self,
        c: &Captured,
        log: &mut journal::Journal,
        journal_rev: u64,
        mut approved: impl FnMut(&SourceRef) -> bool,
        mut live: impl FnMut() -> bool,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<text::TextAttachment, Error> {
        self.current(c)?;
        gate(&mut cancelled, &mut live)?;
        if !approved(&c.source) {
            return Err(Error::Denied);
        }
        log.check_source(&self.scope, journal_rev, &c.source, true)
            .await
            .map_err(Error::Journal)?;
        gate(&mut cancelled, &mut live)?;
        let fresh = self.capture(
            &self.scope,
            self.revision,
            self.root_binding,
            &c.relative,
            Some(c.source.hash),
            |_| true,
            |s| approved(s),
            &mut live,
            &mut cancelled,
        )?;
        if fresh.source != c.source || fresh.text != c.text {
            return Err(Error::Stale);
        }
        let g = text::Grant {
            scope: &self.scope,
            revision: self.revision,
            original: &c.source,
            admission: Admission::ApprovedLocalText,
        };
        let result = text::ingest(
            &self.scope,
            self.revision,
            &c.source,
            &g,
            c.text.as_bytes(),
            text::Limits {
                input_bytes: self.limits.file_bytes,
                output_bytes: self.limits.file_bytes,
            },
            &mut cancelled,
        )
        .map_err(Error::Text)?;
        if !approved(&c.source) {
            return Err(Error::Denied);
        }
        gate(&mut cancelled, &mut live)?;
        Ok(result)
    }
    /// Apply only reviewed exact file selections, using the existing
    /// transactional incremental reconciler. Never use a partial listing as
    /// FullRescan or claim that absent files are deleted. Caller holds the
    /// workspace/journal/authority fence until the transaction commits.
    pub async fn index_selected(
        &self,
        draft: &draft::Draft,
        reviewed: draft::Reviewed,
        captures: &[Captured],
        log: &mut journal::Journal,
        journal_rev: u64,
        db: &mut index::IndexDb,
        index_rev: u64,
        mode: index::IndexMode,
        mut approved: impl FnMut(&SourceRef) -> bool,
        mut live: impl FnMut() -> bool,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<index::Applied, Error> {
        gate(&mut cancelled, &mut live)?;
        if reviewed.token().revision != self.revision {
            return Err(Error::Stale);
        }
        if captures.is_empty() || captures.len() > self.limits.files {
            return Err(Error::Capacity);
        }
        let choices = draft
            .consume(&self.scope, reviewed, |c| approved(&c.candidate.source))
            .map_err(Error::Draft)?;
        if choices.len() != captures.len() {
            return Err(Error::Invalid);
        }
        let mut names = BTreeSet::new();
        let mut total = 0usize;
        for c in captures {
            gate(&mut cancelled, &mut live)?;
            self.current(c)?;
            if !names.insert(c.relative.clone()) {
                return Err(Error::Invalid);
            }
            if !choices
                .iter()
                .any(|x| x.intent == draft::Intent::LocalIndex && x.candidate == c.candidate())
            {
                return Err(Error::Denied);
            }
            total = total.checked_add(c.bytes()).ok_or(Error::Capacity)?;
            if total > self.limits.total_bytes {
                return Err(Error::Capacity);
            }
            log.check_source(&self.scope, journal_rev, &c.source, approved(&c.source))
                .await
                .map_err(Error::Journal)?;
            // Read again under the host fence; a stale selection is never
            // silently replaced by newer bytes at the same path.
            let fresh = self.capture(
                &self.scope,
                self.revision,
                self.root_binding,
                &c.relative,
                Some(c.source.hash),
                |_| true,
                |s| approved(s),
                &mut live,
                &mut cancelled,
            )?;
            if fresh.source != c.source || fresh.text != c.text {
                return Err(Error::Stale);
            }
        }
        let mut queue = cycle::Queue::new(self.scope.clone(), self.limits.files, 0)
            .map_err(|_| Error::Invalid)?;
        for (i, c) in captures.iter().enumerate() {
            queue
                .push(
                    &self.scope,
                    cycle::Hint {
                        sequence: (i + 1) as u64,
                        kind: cycle::HintKind::Changed,
                        label: Some(&c.relative),
                        renamed_to: None,
                    },
                )
                .map_err(|_| Error::Invalid)?;
        }
        let batch = queue.pending(&self.scope).map_err(|_| Error::Invalid)?;
        if !matches!(batch.work(), cycle::Work::Dirty(_)) {
            return Err(Error::Invalid);
        }
        let refs: Vec<_> = captures
            .iter()
            .map(|c| index::Reference::direct(c.source.clone()))
            .collect();
        let snapshots: Vec<_> = captures
            .iter()
            .zip(&refs)
            .map(|(c, r)| index::Snapshot {
                relative: &c.relative,
                grant: index::Grant {
                    scope: &self.scope,
                    reference: r,
                    admission: Admission::ApprovedLocalText,
                },
                text: &c.text,
                mode,
            })
            .collect();
        gate(&mut cancelled, &mut live)?;
        db.reconcile_scan(
            index_rev,
            index::Scan {
                scope: &self.scope,
                namespace: &self.namespace,
                batch: &batch,
                snapshots: &snapshots,
            },
            || live() && captures.iter().all(|c| approved(&c.source)),
            &mut cancelled,
        )
        .await
        .map_err(Error::Index)
    }
}

/// Bounded, explicit recursive discovery of metadata only. Every returned
/// file remains a separate candidate requiring path/hash review.
#[derive(Debug, Clone, Copy)]
pub struct WalkLimits {
    pub depth: usize,
    pub directories: usize,
    pub entries: usize,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tree {
    pub files: Vec<Entry>,
    pub directories: usize,
    pub omitted: usize,
}

/// Typed targets from the host reference parser, not free-form prompt text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    File(Label),
    Folder(Label),
    Lines {
        file: Label,
        first: usize,
        last: usize,
    },
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fragment {
    source: SourceRef,
    relative: Label,
    range: std::ops::Range<usize>,
}
impl Fragment {
    pub fn source(&self) -> &SourceRef {
        &self.source
    }
    pub fn relative(&self) -> &Label {
        &self.relative
    }
    pub fn range(&self) -> std::ops::Range<usize> {
        self.range.clone()
    }
}
/// Non-serializable review plan: no read grant or automatic file discovery.
pub struct ReferencePlan {
    scope: Scope,
    revision: u64,
    root_binding: Hash,
    fragments: Vec<Fragment>,
    bytes: usize,
}
impl ReferencePlan {
    pub fn fragments(&self) -> &[Fragment] {
        &self.fragments
    }
    pub fn bytes(&self) -> usize {
        self.bytes
    }
}
fn beneath(folder: &Label, file: &Label) -> bool {
    file.as_str()
        .strip_prefix(folder.as_str())
        .is_some_and(|tail| tail.starts_with('/'))
}
fn line_range(text: &str, first: usize, last: usize) -> Result<std::ops::Range<usize>, Error> {
    if first == 0 || last < first {
        return Err(Error::Invalid);
    }
    let mut pos = 0;
    let mut start = None;
    for (i, line) in text.split_inclusive('\n').enumerate() {
        if i + 1 == first {
            start = Some(pos);
        }
        pos += line.len();
        if i + 1 == last {
            return Ok(start.ok_or(Error::Invalid)?..pos);
        }
    }
    Err(Error::Invalid)
}
impl Session<'_> {
    /// Explicit bounded walk, without reading files or inferring authority
    /// from folder approval. Incomplete/denied children count as omitted;
    /// limit or I/O errors return no result, never a FullRescan.
    pub fn walk(
        &self,
        scope: &Scope,
        revision: u64,
        root_binding: Hash,
        folder: &Label,
        limits: WalkLimits,
        mut approved: impl FnMut(Option<&Label>) -> bool,
        mut live: impl FnMut() -> bool,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<Tree, Error> {
        self.check(scope, revision, root_binding)?;
        if !(1..=16).contains(&limits.depth)
            || !(1..=128).contains(&limits.directories)
            || !(1..=4096).contains(&limits.entries)
        {
            return Err(Error::Invalid);
        }
        let mut pending = vec![(folder.clone(), 0usize)];
        let mut seen = BTreeSet::new();
        let mut tree = Tree {
            files: Vec::new(),
            directories: 0,
            omitted: 0,
        };
        let mut entries = 0usize;
        while let Some((dir, depth)) = pending.pop() {
            gate(&mut cancelled, &mut live)?;
            if depth >= limits.depth || tree.directories >= limits.directories {
                return Err(Error::Capacity);
            }
            if !seen.insert(dir.clone()) {
                return Err(Error::Invalid);
            }
            let listing = self.directory(
                scope,
                revision,
                root_binding,
                Some(&dir),
                &mut approved,
                &mut live,
                &mut cancelled,
            )?;
            tree.directories += 1;
            entries = entries
                .checked_add(listing.entries.len())
                .and_then(|n| n.checked_add(listing.omitted))
                .ok_or(Error::Capacity)?;
            if entries > limits.entries {
                return Err(Error::Capacity);
            }
            tree.omitted = tree
                .omitted
                .checked_add(listing.omitted)
                .ok_or(Error::Capacity)?;
            for e in listing.entries {
                gate(&mut cancelled, &mut live)?;
                if !beneath(&dir, &e.relative) {
                    return Err(Error::Invalid);
                }
                if e.directory {
                    pending.push((e.relative, depth + 1));
                } else {
                    if tree.files.len() >= self.limits.files {
                        return Err(Error::Capacity);
                    }
                    tree.files.push(e);
                }
            }
        }
        tree.files.sort_by(|a, b| a.relative.cmp(&b.relative));
        gate(&mut cancelled, &mut live)?;
        Ok(tree)
    }
    /// Resolve file/folder/line targets against the reviewed candidate
    /// snapshot only. No globs, filesystem reads, or implicit folder expansion.
    /// Overlapping references are rejected rather than silently duplicating
    /// text or choosing an ambiguous precedence.
    pub fn resolve(
        &self,
        targets: &[Target],
        captures: &[Captured],
        max_bytes: usize,
        mut approved: impl FnMut(&SourceRef) -> bool,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<ReferencePlan, Error> {
        if targets.is_empty()
            || targets.len() > MAX_FILES
            || captures.is_empty()
            || captures.len() > self.limits.files
            || max_bytes == 0
            || max_bytes > self.limits.total_bytes
        {
            return Err(Error::Capacity);
        }
        let mut by_path = std::collections::BTreeMap::new();
        for c in captures {
            self.current(c)?;
            if by_path.insert(&c.relative, c).is_some() {
                return Err(Error::Invalid);
            }
        }
        let mut plan = ReferencePlan {
            scope: self.scope.clone(),
            revision: self.revision,
            root_binding: self.root_binding,
            fragments: Vec::new(),
            bytes: 0,
        };
        for target in targets {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            let selected: Vec<_> = match target {
                Target::File(f) | Target::Lines { file: f, .. } => {
                    vec![*by_path.get(f).ok_or(Error::Invalid)?]
                }
                Target::Folder(f) => by_path
                    .values()
                    .copied()
                    .filter(|c| beneath(f, &c.relative))
                    .collect(),
            };
            if selected.is_empty() {
                return Err(Error::Invalid);
            }
            for c in selected {
                if cancelled() {
                    return Err(Error::Cancelled);
                }
                if !approved(&c.source) {
                    return Err(Error::Denied);
                }
                let range = match target {
                    Target::Lines { first, last, .. } => line_range(&c.text, *first, *last)?,
                    _ => 0..c.text.len(),
                };
                if range.is_empty() {
                    return Err(Error::Invalid);
                }
                if plan.fragments.iter().any(|f| {
                    f.source == c.source && f.range.start < range.end && range.start < f.range.end
                }) {
                    return Err(Error::Invalid);
                }
                plan.bytes = plan.bytes.checked_add(range.len()).ok_or(Error::Capacity)?;
                if plan.bytes > max_bytes || plan.fragments.len() >= MAX_FILES {
                    return Err(Error::Capacity);
                }
                plan.fragments.push(Fragment {
                    source: c.source.clone(),
                    relative: c.relative.clone(),
                    range,
                });
            }
        }
        Ok(plan)
    }
    /// Review is an exact UI draft with Reference intent for each source.
    /// Materialize only the selected spans after fresh file/ACL/journal
    /// checks; commit all source groups to the ledger or none.
    pub async fn attach_references(
        &self,
        plan: ReferencePlan,
        draft: &draft::Draft,
        reviewed: draft::Reviewed,
        captures: &[Captured],
        log: &mut journal::Journal,
        journal_rev: u64,
        registry: &crate::attachment_lifecycle::Registry,
        ledger: &mut crate::Ledger,
        expected: Hash,
        activity: crate::Activity,
        evidence: ai_domain::EvidenceId,
        mut approved: impl FnMut(&SourceRef) -> bool,
        mut live: impl FnMut() -> bool,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<Vec<crate::attachment_context::Attached>, Error> {
        use crate::attachment_context as context;
        self.check(&plan.scope, plan.revision, plan.root_binding)?;
        gate(&mut cancelled, &mut live)?;
        if reviewed.token().revision != self.revision {
            return Err(Error::Stale);
        }
        let choices = draft
            .consume(&self.scope, reviewed, |x| approved(&x.candidate.source))
            .map_err(Error::Draft)?;
        if captures.len() > self.limits.files {
            return Err(Error::Capacity);
        }
        let mut selected = Vec::new();
        let mut seen = BTreeSet::new();
        for f in &plan.fragments {
            if !seen.insert(f.relative.clone()) {
                continue;
            }
            let mut matching = captures.iter().filter(|c| c.relative == f.relative);
            let c = matching.next().ok_or(Error::Stale)?;
            if matching.next().is_some() || c.source != f.source {
                return Err(Error::Stale);
            }
            if !choices
                .iter()
                .any(|x| x.intent == draft::Intent::Reference && x.candidate == c.candidate())
            {
                return Err(Error::Denied);
            }
            selected.push(c);
        }
        if selected.len() != choices.len() {
            return Err(Error::Invalid);
        }
        let mut materialized = Vec::new();
        let mut leases = Vec::new();
        for c in &selected {
            gate(&mut cancelled, &mut live)?;
            let lease = registry
                .lease(&self.scope, &c.source)
                .map_err(|_| Error::Denied)?;
            log.check_lease(
                &self.scope,
                journal_rev,
                registry,
                &lease,
                approved(&c.source),
            )
            .await
            .map_err(Error::Journal)?;
            materialized.push(
                self.materialize(
                    c,
                    log,
                    journal_rev,
                    &mut approved,
                    &mut live,
                    &mut cancelled,
                )
                .await?,
            );
            leases.push(lease);
        }
        // Preserve reference order even when ranges from a source interleave.
        let mut parts = Vec::new();
        for f in &plan.fragments {
            gate(&mut cancelled, &mut live)?;
            let i = selected
                .iter()
                .position(|c| c.relative == f.relative && c.source == f.source)
                .ok_or(Error::Stale)?;
            let g = text::Grant {
                scope: &self.scope,
                revision: self.revision,
                original: &f.source,
                admission: Admission::ApprovedLocalText,
            };
            let p = context::decoded_text(
                &materialized[i],
                &g,
                f.range.clone(),
                plan.bytes,
                evidence.clone(),
            )
            .map_err(|_| Error::Invalid)?;
            parts.push((&leases[i], p));
        }
        gate(&mut cancelled, &mut live)?;
        context::attach_many(
            ledger,
            expected,
            self.revision,
            registry,
            parts,
            activity,
            |source| !cancelled() && live() && approved(source),
        )
        .map_err(Error::Context)
    }
}
