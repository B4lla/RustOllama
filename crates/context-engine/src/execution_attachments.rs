//! Explicit adapters for completed terminal results and per-file Git captures.
//! No process launch, Git invocation, checkout, automatic attachment or export.
//! Host supplies authenticated capture provenance and holds the scope fence.
use crate::{
    Activity, Hash, Ledger, Scope, attachment_context as c, attachment_journal as j,
    attachment_lifecycle as life, diff_context as d,
    retrieval::{Label, SourceRef, content_hash},
};
use ai_domain::EvidenceId;
use ai_terminal::{ExecResult, Outcome};
use ai_tool_broker::{Action, Request};
use sha2::{Digest, Sha256};
use std::ops::Range;

const MAX_BYTES: usize = 1024 * 1024;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Denied,
    Stale,
    Capacity,
    Journal(j::Error),
    Context(c::LedgerError),
    Prepare(c::Error),
    Diff(d::Error),
}
fn field(h: &mut Sha256, b: &[u8]) {
    h.update((b.len() as u64).to_le_bytes());
    h.update(b);
}
fn hex(h: Hash) -> String {
    h.iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join("")
}
fn source(label: String, raw: &str) -> Result<SourceRef, Error> {
    if raw.is_empty() || raw.len() > MAX_BYTES {
        return Err(Error::Capacity);
    }
    Ok(SourceRef {
        label: Label::parse(&label).map_err(|_| Error::Invalid)?,
        hash: content_hash(raw.as_bytes()),
    })
}
fn valid_request(s: &Scope, r: &Request) -> bool {
    r.action == Action::Execute
        && r.fingerprint != [0; 32]
        && r.scope.owner == s.owner
        && r.scope.workspace == s.workspace
        && r.scope.project == s.project
        && r.scope.conversation.as_ref() == Some(&s.conversation)
}
/// Borrow only one stream from an already executed, trusted result. The host
/// must bind the run ID and request to this exact execution receipt; the
/// terminal crate does not authenticate that association itself.
pub struct Terminal<'a> {
    scope: Scope,
    revision: u64,
    run: Hash,
    command: Hash,
    stream: c::Stream,
    completion: c::Completion,
    truncated: bool,
    text: &'a str,
    source: SourceRef,
}
impl<'a> Terminal<'a> {
    pub fn from_result(
        scope: &Scope,
        revision: u64,
        run: Hash,
        request: &Request,
        result: &'a ExecResult,
        stream: c::Stream,
        host_verified: bool,
    ) -> Result<Self, Error> {
        if !host_verified || !valid_request(scope, request) {
            return Err(Error::Denied);
        }
        if run == [0; 32] || !result.spawned || !result.direct_child_reaped {
            return Err(Error::Invalid);
        }
        if result
            .stdout
            .len()
            .checked_add(result.stderr.len())
            .is_none_or(|n| n > MAX_BYTES)
        {
            return Err(Error::Capacity);
        }
        let completion = match result.outcome {
            Outcome::Exited => match result.exit_code {
                Some(n) => c::Completion::Exited(n),
                None => c::Completion::ExitedWithoutCode,
            },
            Outcome::TimedOut => c::Completion::TimedOut,
            Outcome::Cancelled => c::Completion::Cancelled,
            Outcome::OutputLimit => c::Completion::OutputLimit,
            Outcome::IoFailure => return Err(Error::Invalid),
        };
        if result.success != (result.outcome == Outcome::Exited && result.exit_code == Some(0)) {
            return Err(Error::Invalid);
        }
        let (name, bytes) = match stream {
            c::Stream::Stdout => ("stdout", &result.stdout),
            c::Stream::Stderr => ("stderr", &result.stderr),
        };
        let text = std::str::from_utf8(bytes).map_err(|_| Error::Invalid)?;
        if text
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
        {
            return Err(Error::Invalid);
        }
        let source = source(format!("terminal/{}/{name}.log", hex(run)), text)?;
        Ok(Self {
            scope: scope.clone(),
            revision,
            run,
            command: request.fingerprint,
            stream,
            completion,
            truncated: result.outcome != Outcome::Exited,
            text,
            source,
        })
    }
    pub fn source(&self) -> &SourceRef {
        &self.source
    }
    pub fn truncated(&self) -> bool {
        self.truncated
    }
    pub fn completion(&self) -> c::Completion {
        self.completion
    }
    pub fn prepare(
        &self,
        range: Range<usize>,
        limit: usize,
        evidence: EvidenceId,
        approved: bool,
    ) -> Result<c::Prepared<'_>, Error> {
        let capture = c::TerminalCapture {
            source: &self.source,
            run: self.run,
            command: self.command,
            stream: self.stream,
            completion: self.completion,
            truncated: self.truncated,
            text: self.text,
        };
        c::terminal(
            &self.scope,
            self.revision,
            &capture,
            approved,
            range,
            limit,
            evidence,
        )
        .map_err(Error::Prepare)
    }
}
fn number(s: &str) -> Result<u64, Error> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Error::Invalid);
    }
    s.parse().map_err(|_| Error::Invalid)
}
fn coordinates(s: &str, sign: char) -> Result<(u64, u64), Error> {
    let s = s.strip_prefix(sign).ok_or(Error::Invalid)?;
    let (start, count) = match s.split_once(',') {
        Some((a, b)) => (number(a)?, number(b)?),
        None => (number(s)?, 1),
    };
    if (count > 0 && start == 0) || start.checked_add(count).is_none() {
        return Err(Error::Invalid);
    }
    Ok((start, count))
}
/// Validate the host-provided hunk range against exact unified text framing
/// and line counts. Not a complete Git patch parser: no headers, quoted
/// paths, binary patches, submodules, combined diffs or mode-only changes.
fn verify_hunk(raw: &str, h: &d::Hunk) -> Result<(), Error> {
    let part = raw.get(h.bytes.clone()).ok_or(Error::Invalid)?;
    if !part.ends_with('\n') {
        return Err(Error::Invalid);
    }
    let mut lines = part.split_terminator('\n');
    let header = lines.next().ok_or(Error::Invalid)?;
    let header = header.strip_prefix("@@ ").ok_or(Error::Invalid)?;
    let (coords, suffix) = header.split_once(" @@").ok_or(Error::Invalid)?;
    if !suffix.is_empty() && !suffix.starts_with(' ') {
        return Err(Error::Invalid);
    }
    let (old, new) = coords.split_once(' ').ok_or(Error::Invalid)?;
    if coordinates(old, '-')? != (h.old_start, h.old_count)
        || coordinates(new, '+')? != (h.new_start, h.new_count)
    {
        return Err(Error::Invalid);
    }
    let (mut old_count, mut new_count) = (0u64, 0u64);
    let mut marker_allowed = false;
    for line in lines {
        match line.as_bytes().first() {
            Some(b' ') => {
                old_count += 1;
                new_count += 1;
                marker_allowed = true;
            }
            Some(b'-') => {
                old_count += 1;
                marker_allowed = true;
            }
            Some(b'+') => {
                new_count += 1;
                marker_allowed = true;
            }
            Some(b'\\') if line == "\\ No newline at end of file" && marker_allowed => {
                marker_allowed = false;
            }
            _ => return Err(Error::Invalid),
        }
        if old_count > h.old_count || new_count > h.new_count {
            return Err(Error::Invalid);
        }
    }
    if (old_count, new_count) != (h.old_count, h.new_count) {
        return Err(Error::Invalid);
    }
    Ok(())
}
/// Bind one explicitly selected UTF-8 textual file diff to existing F08
/// machine-readable name-status output and exact reviewed hunk bytes.
pub struct Git<'a> {
    scope: Scope,
    revision: u64,
    identity: d::Identity,
    raw: &'a str,
    capture: d::Capture,
    source: SourceRef,
    provenance: Hash,
}
impl<'a> Git<'a> {
    pub fn from_capture(
        scope: &Scope,
        revision: u64,
        identity: &d::Identity,
        changes: &[u8],
        raw: &'a str,
        hunks: Vec<d::Hunk>,
        host_verified: bool,
    ) -> Result<Self, Error> {
        use ai_git_inspect::ChangeKind;
        if !host_verified {
            return Err(Error::Denied);
        }
        if raw.len() > MAX_BYTES || hunks.len() > 4096 {
            return Err(Error::Capacity);
        }
        let parsed = ai_git_inspect::parse_changes(changes).map_err(|_| Error::Invalid)?;
        let mut matches = 0usize;
        for entry in parsed {
            let path = std::str::from_utf8(&entry.path)
                .ok()
                .and_then(|p| Label::parse(p).ok());
            let Some(path) = path else {
                continue;
            };
            let pair = match entry.kind {
                ChangeKind::Added => (None, Some(path)),
                ChangeKind::Deleted => (Some(path), None),
                ChangeKind::Modified => (Some(path.clone()), Some(path)),
                ChangeKind::Rename | ChangeKind::Copy => {
                    let old = entry
                        .original_path
                        .as_deref()
                        .and_then(|p| std::str::from_utf8(p).ok())
                        .and_then(|p| Label::parse(p).ok());
                    if old.is_none() {
                        continue;
                    }
                    (old, Some(path))
                }
                _ => continue,
            };
            if pair.0 == identity.old_path && pair.1 == identity.new_path {
                matches += 1;
            }
        }
        if matches != 1 {
            return Err(Error::Stale);
        }
        let g = d::Grant {
            scope,
            revision,
            identity,
            approved_local: true,
        };
        for h in &hunks {
            verify_hunk(raw, h)?;
        }
        let capture =
            d::Capture::new(scope, revision, identity, &g, raw, hunks).map_err(Error::Diff)?;
        let mut h = Sha256::new();
        h.update(b"f09-git-attachment-v1");
        h.update(identity.repository);
        h.update(identity.base_snapshot);
        h.update(identity.target_snapshot);
        h.update([match identity.comparison {
            d::Comparison::Staged => 1,
            d::Comparison::Working => 2,
            d::Comparison::Commits => 3,
        }]);
        for p in [&identity.old_path, &identity.new_path] {
            field(&mut h, p.as_ref().map_or("", Label::as_str).as_bytes());
        }
        h.update(content_hash(changes));
        h.update(identity.capture);
        let provenance: Hash = h.finalize().into();
        let source = source(format!("git/{}.diff", hex(provenance)), raw)?;
        Ok(Self {
            scope: scope.clone(),
            revision,
            identity: identity.clone(),
            raw,
            capture,
            source,
            provenance,
        })
    }
    pub fn source(&self) -> &SourceRef {
        &self.source
    }
    pub fn prepare(
        &self,
        indices: &[usize],
        max_bytes: usize,
        max_hunks: usize,
        evidence: EvidenceId,
        approved: bool,
    ) -> Result<Vec<c::Prepared<'a>>, Error> {
        let g = d::Grant {
            scope: &self.scope,
            revision: self.revision,
            identity: &self.identity,
            approved_local: approved,
        };
        let chosen = self
            .capture
            .select(
                &g,
                self.raw,
                indices,
                max_bytes,
                max_hunks,
                evidence.clone(),
            )
            .map_err(Error::Diff)?;
        chosen
            .iter()
            .map(|p| {
                c::git_fragment(
                    &self.scope,
                    self.revision,
                    &self.source,
                    self.provenance,
                    self.raw,
                    p.hunk().bytes.clone(),
                    max_bytes,
                    evidence.clone(),
                )
                .map_err(Error::Prepare)
            })
            .collect()
    }
}
/// Commit a reviewed exact local selection of one original. Caller supplies
/// live ACL and holds the scope fence across the journal check and commit.
/// No automatic process execution or authorization from capture metadata.
pub async fn attach_reviewed(
    scope: &Scope,
    revision: u64,
    parts: Vec<c::Prepared<'_>>,
    reviewed: bool,
    registry: &life::Registry,
    log: &mut j::Journal,
    journal_rev: u64,
    ledger: &mut Ledger,
    expected: Hash,
    activity: Activity,
    mut approved: impl FnMut(&SourceRef) -> bool,
    mut live: impl FnMut() -> bool,
) -> Result<c::Attached, Error> {
    if !reviewed || !live() {
        return Err(Error::Denied);
    }
    let source = parts.first().ok_or(Error::Invalid)?.original().clone();
    if parts
        .iter()
        .any(|p| p.scope() != scope || p.revision() != revision || p.original() != &source)
    {
        return Err(Error::Stale);
    }
    let lease = registry.lease(scope, &source).map_err(|_| Error::Denied)?;
    log.check_lease(scope, journal_rev, registry, &lease, approved(&source))
        .await
        .map_err(Error::Journal)?;
    if !live() {
        return Err(Error::Stale);
    }
    c::attach(
        ledger,
        expected,
        revision,
        registry,
        &lease,
        parts,
        activity,
        |s| live() && approved(s),
    )
    .map_err(Error::Context)
}
