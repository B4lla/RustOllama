//! Single-use review of local-only context data. The trusted host supplies
//! authenticated scope, current policy revision, monotonic clock and consent.
//! No provider invocation, prompt construction, network or filesystem I/O.
use super::super::{failure, sha};
use super::{Snapshot, Workbench};
use crate::web_policy::browser::local_view::digest;
use crate::{Action, Approval, Decision, Policy, Request, Scope};
use serde_json::json;
use std::io;
use std::sync::atomic::{AtomicU64, Ordering};

const MAX_TTL_MS: u64 = 60_000;
const MAX_PAYLOAD_BYTES: usize = 96 * 1024;
static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextSelection {
    Fragment(usize),
    Lines { start: usize, count: usize },
}

/// A review descriptor, not a grant. No model or provider may mint consent.
/// The UI can display the selected text through the existing read-only view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextIntent {
    request: Request,
    payload_sha256: [u8; 32],
    bytes: usize,
    issued_ms: u64,
    expires_ms: u64,
    selection: ContextSelection,
}

impl ContextIntent {
    pub fn request(&self) -> &Request {
        &self.request
    }
    pub fn payload_sha256(&self) -> [u8; 32] {
        self.payload_sha256
    }
    pub fn bytes(&self) -> usize {
        self.bytes
    }
    pub fn expires_ms(&self) -> u64 {
        self.expires_ms
    }
    pub fn selection(&self) -> ContextSelection {
        self.selection
    }
}

struct Pending {
    intent: ContextIntent,
    policy_revision: [u8; 32],
    payload: Vec<u8>,
}

pub(super) struct Gate {
    instance: Option<u64>,
    nonce: u64,
    last_ms: Option<u64>,
    pending: Option<Pending>,
}

impl Gate {
    pub(super) fn new() -> Self {
        Self {
            instance: NEXT_INSTANCE
                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
                .ok(),
            nonce: 0,
            last_ms: None,
            pending: None,
        }
    }

    pub(super) fn cancel(&mut self) {
        self.pending = None;
    }

    fn clock(&mut self, now: u64) -> io::Result<()> {
        if self.last_ms.is_some_and(|last| now < last) {
            self.cancel();
            return Err(failure("browser context clock regressed"));
        }
        self.last_ms = Some(now);
        Ok(())
    }
}

impl Workbench {
    /// Stage a bounded exact source selection for the current conversation.
    /// Search snippets are intentionally not treated as retrieved page text.
    /// A new preview invalidates the previous pending selection.
    pub fn preview_context(
        &mut self,
        scope: &Scope,
        revision: u64,
        selection: ContextSelection,
        policy_revision: [u8; 32],
        now_ms: u64,
        ttl_ms: u64,
    ) -> io::Result<ContextIntent> {
        self.check(scope, revision)?;
        self.context.cancel();
        self.context.clock(now_ms)?;
        if scope.conversation.is_none()
            || policy_revision == [0; 32]
            || ttl_ms == 0
            || ttl_ms > MAX_TTL_MS
        {
            return Err(failure("invalid local context review binding"));
        }
        let expires_ms = now_ms
            .checked_add(ttl_ms)
            .ok_or_else(|| failure("context deadline overflow"))?;
        let source = match selection {
            ContextSelection::Fragment(index) => self.fragment(scope, revision, index)?,
            ContextSelection::Lines { start, count } => {
                let Some(Snapshot::Page { panel, origin, tab }) = &self.snapshot else {
                    return Err(failure("no reviewed page"));
                };
                let metadata = origin.metadata();
                let path = metadata["path"]
                    .as_str()
                    .ok_or_else(|| failure("missing reviewed path"))?;
                let hash = sha(metadata["document_sha256"]
                    .as_str()
                    .ok_or_else(|| failure("missing source digest"))?)?;
                let excerpt = panel
                    .excerpt(*tab, path, hash, start, count)
                    .map_err(|e| failure(e.code()))?;
                json!({
                    "schema":1,"type":if metadata["type"] == "imported_local_source" { "imported_local_excerpt" } else { "imported_remote_excerpt" },"trust":"untrusted_data",
                    "origin":metadata,"first_line":excerpt.first_line,"last_line":excerpt.last_line,
                    "start_byte":excerpt.start_byte,"end_byte":excerpt.end_byte,
                    "excerpt_sha256":hex(excerpt.excerpt_sha256),"text":excerpt.text
                })
            }
        };
        let payload = serde_json::to_vec(&json!({
            "schema":1,"type":"local_browser_context","trust":"untrusted_data",
            "confidentiality":"local_only","network_authorized":false,
            "provider_export_authorized":false,"source":source
        }))
        .map_err(|_| failure("context serialization failed"))?;
        if payload.len() > MAX_PAYLOAD_BYTES {
            return Err(failure("context payload too large"));
        }
        let instance = self
            .context
            .instance
            .ok_or_else(|| failure("browser review instances exhausted"))?;
        let nonce = self
            .context
            .nonce
            .checked_add(1)
            .ok_or_else(|| failure("browser review nonce exhausted"))?;
        self.context.nonce = nonce;
        let payload_sha256 = digest(&payload);
        let mut binding = b"rustollama-local-browser-context-v1".to_vec();
        for value in [instance, revision, nonce, now_ms, expires_ms] {
            binding.extend_from_slice(&value.to_le_bytes());
        }
        binding.extend_from_slice(&policy_revision);
        binding.extend_from_slice(&payload_sha256);
        let intent = ContextIntent {
            request: Request {
                scope: scope.clone(),
                action: Action::Read,
                fingerprint: digest(&binding),
            },
            payload_sha256,
            bytes: payload.len(),
            issued_ms: now_ms,
            expires_ms,
            selection,
        };
        self.context.pending = Some(Pending {
            intent: intent.clone(),
            policy_revision,
            payload,
        });
        Ok(intent)
    }

    /// Display the exact staged bytes to the trusted human approval UI.
    /// This is not a grant; it never exposes bytes for another review/scope.
    pub fn reviewed_context_payload(
        &self,
        scope: &Scope,
        revision: u64,
        intent: &ContextIntent,
        policy_revision: [u8; 32],
        now_ms: u64,
    ) -> io::Result<&[u8]> {
        self.check(scope, revision)?;
        let pending = self.context.pending.as_ref()
            .ok_or_else(|| failure("no pending context review"))?;
        if pending.intent != *intent
            || pending.policy_revision != policy_revision
            || self.context.last_ms.is_some_and(|last| now_ms < last)
            || now_ms < intent.issued_ms
            || now_ms >= intent.expires_ms
            || digest(&pending.payload) != intent.payload_sha256
        {
            return Err(failure("stale browser context review"));
        }
        Ok(&pending.payload)
    }

    /// The caller must display the reviewed payload/source and issue an
    /// actual Ask approval using Policy::approve. Even Allow is insufficient.
    /// Consumes the staged selection on success or failure; no retry/replay.
    pub fn consume_context(
        &mut self,
        scope: &Scope,
        revision: u64,
        intent: &ContextIntent,
        policy_revision: [u8; 32],
        policy: &Policy,
        approval: Approval,
        now_ms: u64,
    ) -> io::Result<Vec<u8>> {
        self.check(scope, revision)?;
        self.context.clock(now_ms)?;
        let pending = self
            .context
            .pending
            .take()
            .ok_or_else(|| failure("no pending context review"))?;
        if pending.intent != *intent
            || pending.policy_revision != policy_revision
            || now_ms < intent.issued_ms
            || now_ms >= intent.expires_ms
            || policy.decide(intent.request()) != Decision::Ask
        {
            return Err(failure("browser context review denied or stale"));
        }
        let authorized = policy
            .authorize(intent.request(), Some(approval), now_ms)
            .map_err(|_| failure("browser context approval rejected"))?;
        if !authorized.matches(intent.request(), now_ms) {
            return Err(failure("browser context authorization mismatch"));
        }
        Ok(pending.payload)
    }

    /// Explicit revoke. Import/replace and close revoke automatically.
    pub fn cancel_context(&mut self, scope: &Scope, revision: u64) -> io::Result<()> {
        self.check(scope, revision)?;
        self.context.cancel();
        Ok(())
    }
}

fn hex(hash: [u8; 32]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(64);
    for b in hash {
        let _ = write!(out, "{b:02x}");
    }
    out
}
