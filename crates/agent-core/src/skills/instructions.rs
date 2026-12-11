//! Pure host-reviewed AGENTS.md resolution. No file discovery or policy
//! mutation; every candidate is untrusted repository instruction data.
use super::Error;
use ai_tool_broker::Scope;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

const MAX_CANDIDATES: usize = 128;
const MAX_TEXT: usize = 64 * 1024;
const MAX_TOTAL: usize = 256 * 1024;
type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Global,
    Workspace,
    Project,
    Directory,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstructionRef {
    pub level: Level,
    /// Host-defined source identifier, never opened as a path.
    pub origin: String,
    /// Directory relative to the single reviewed project root; "" is root.
    pub directory: String,
    pub sha256: [u8; 32],
}
pub struct Candidate<'a> {
    pub reference: InstructionRef,
    pub text: &'a str,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstructionPlan {
    pub scope: Scope,
    pub target: String,
    /// Broad-to-specific precedence; never concatenated automatically.
    pub ordered: Vec<InstructionRef>,
    pub total_bytes: usize,
    pub plan_sha256: [u8; 32],
}
fn path(s: &str, root_ok: bool) -> bool {
    if s.is_empty() {
        return root_ok;
    }
    s.len() <= 1024
        && s.split('/').count() <= 64
        && s.split('/').all(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && !part.ends_with(['.', ' '])
                && !part.chars().any(|c| {
                    c.is_control() || matches!(c, '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
                })
        })
}
fn applies(dir: &str, target: &str) -> bool {
    dir.is_empty()
        || target
            .strip_prefix(dir)
            .is_some_and(|tail| tail.starts_with('/'))
}
fn digest(text: &str) -> [u8; 32] {
    Sha256::digest(text.as_bytes()).into()
}
fn field(h: &mut Sha256, data: &[u8]) {
    h.update((data.len() as u64).to_le_bytes());
    h.update(data);
}
fn plan_hash(scope: &Scope, target: &str, ordered: &[InstructionRef]) -> [u8; 32] {
    let mut h = Sha256::new();
    field(&mut h, b"rust-ai-agents-plan-v1");
    // IDs have canonical as_str (same exact-scope contract as tool broker).
    field(&mut h, scope.owner.as_str().as_bytes());
    field(&mut h, scope.workspace.as_str().as_bytes());
    for id in [
        scope.project.as_ref().map(|x| x.as_str()),
        scope.conversation.as_ref().map(|x| x.as_str()),
    ] {
        field(&mut h, if id.is_some() { b"some" } else { b"none" });
        if let Some(id) = id {
            field(&mut h, id.as_bytes());
        }
    }
    field(&mut h, target.as_bytes());
    for r in ordered {
        field(
            &mut h,
            match r.level {
                Level::Global => b"global",
                Level::Workspace => b"workspace",
                Level::Project => b"project",
                Level::Directory => b"directory",
            },
        );
        field(&mut h, r.origin.as_bytes());
        field(&mut h, r.directory.as_bytes());
        field(&mut h, &r.sha256);
    }
    h.finalize().into()
}
/// Scope and approved candidate list are supplied by the trusted host.
/// Does not infer authorization from a path, source name, or text. Reject
/// ambiguous same-precedence sources; no semantic conflict resolution.
pub fn resolve(
    scope: &Scope,
    target: &str,
    candidates: &[Candidate<'_>],
) -> Result<InstructionPlan> {
    if scope.project.is_none() || scope.conversation.is_none() || !path(target, false) {
        return Err(Error::Invalid);
    }
    if candidates.len() > MAX_CANDIDATES {
        return Err(Error::Limit);
    }
    let mut seen = BTreeSet::new();
    let mut ordered = Vec::new();
    let mut total_bytes = 0_usize;
    let mut scanned_bytes = 0_usize;
    for candidate in candidates {
        let r = &candidate.reference;
        if r.origin.is_empty()
            || r.origin.len() > 128
            || !r
                .origin
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            || !path(&r.directory, true)
            || (r.level != Level::Directory && !r.directory.is_empty())
        {
            return Err(Error::Invalid);
        }
        if candidate.text.len() > MAX_TEXT {
            return Err(Error::Limit);
        }
        scanned_bytes = scanned_bytes
            .checked_add(candidate.text.len())
            .ok_or(Error::Limit)?;
        if scanned_bytes > MAX_TOTAL {
            return Err(Error::Limit);
        }
        if candidate.text.trim().is_empty()
            || candidate.text.contains('\0')
            || digest(candidate.text) != r.sha256
        {
            return Err(Error::Integrity);
        }
        if r.level == Level::Directory && !applies(&r.directory, target) {
            continue;
        }
        if !seen.insert((r.level, r.directory.to_lowercase())) {
            return Err(Error::Collision);
        }
        total_bytes = total_bytes
            .checked_add(candidate.text.len())
            .ok_or(Error::Limit)?;
        ordered.push(r.clone());
    }
    ordered.sort_by(|a, b| {
        a.level
            .cmp(&b.level)
            .then_with(|| a.directory.len().cmp(&b.directory.len()))
            .then_with(|| a.directory.cmp(&b.directory))
    });
    let plan_sha256 = plan_hash(scope, target, &ordered);
    Ok(InstructionPlan {
        scope: scope.clone(),
        target: target.into(),
        ordered,
        total_bytes,
        plan_sha256,
    })
}
/// Caller chooses whether to materialize these exact reviewed instruction
/// bodies. Return separate slices, not policy grants, not a joined prompt.
pub fn materialize<'a>(
    expected: &InstructionPlan,
    scope: &Scope,
    target: &str,
    candidates: &[Candidate<'a>],
) -> Result<Vec<&'a str>> {
    let fresh = resolve(scope, target, candidates)?;
    if &fresh != expected {
        return Err(Error::Stale);
    }
    fresh
        .ordered
        .iter()
        .map(|r| {
            candidates
                .iter()
                .find(|c| &c.reference == r)
                .map(|c| c.text)
                .ok_or(Error::Integrity)
        })
        .collect()
}
