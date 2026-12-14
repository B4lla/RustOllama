//! F11/F07 local context bridge. Owns the ledger so callers cannot substitute
//! a ledger belonging to another conversation. This is in-memory and trusted
//! host only: no prompt assembly, external export, IPC or provider calls.
use crate::{Activity, Binding, Budget, Category, Confidentiality, Item, Ledger};
use ai_domain::{EvidenceId, Observation};
use ai_tool_broker::web_policy::browser::{
    local_view::digest,
    reviewed::workbench::{ContextIntent, ContextSelection, Workbench},
};
use ai_tool_broker::{Approval, Policy, Scope};
use std::collections::BTreeMap;
use std::io;
use std::sync::atomic::{AtomicU64, Ordering};

fn failure(message: &str) -> io::Error {
    io::Error::other(message)
}

const MAX_BROWSER_ITEMS: usize = 64;
const MAX_BROWSER_BYTES: usize = 4 * 1024 * 1024;
static NEXT_LEDGER: AtomicU64 = AtomicU64::new(1);

/// One ledger snapshot plus one F11 review; neither is an authorization.
pub struct LedgerReview {
    instance: u64,
    ledger_snapshot: [u8; 32],
    browser: ContextIntent,
}

impl LedgerReview {
    pub fn intent(&self) -> &ContextIntent {
        &self.browser
    }
    pub fn ledger_snapshot(&self) -> [u8; 32] {
        self.ledger_snapshot
    }
}

pub struct LocalLedger {
    scope: Scope,
    instance: u64,
    binding: Binding,
    ledger: Ledger,
    payloads: BTreeMap<String, Vec<u8>>,
    payload_bytes: usize,
}

impl LocalLedger {
    /// Initialize the F07 ledger for this exact conversation. Other initial
    /// metadata is supplied by the trusted host; only F11 payloads live here.
    pub fn new(
        scope: Scope,
        binding: Binding,
        budget: Budget,
        initial: Vec<Item>,
    ) -> io::Result<Self> {
        let conversation = scope
            .conversation
            .clone()
            .ok_or_else(|| failure("conversation required"))?;
        let instance = NEXT_LEDGER
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| failure("local ledger instance exhausted"))?;
        let ledger = Ledger::new(
            crate::Scope {
                owner: scope.owner.clone(),
                workspace: scope.workspace.clone(),
                project: scope.project.clone(),
                conversation,
            },
            binding,
            budget,
            initial,
        )
        .map_err(|_| failure("invalid context ledger"))?;
        Ok(Self {
            scope,
            instance,
            binding,
            ledger,
            payloads: BTreeMap::new(),
            payload_bytes: 0,
        })
    }

    pub fn ledger(&self) -> &Ledger {
        &self.ledger
    }

    fn check(&self, scope: &Scope, activity: Activity) -> io::Result<()> {
        if scope != &self.scope || activity != Activity::Idle {
            return Err(failure("foreign or busy local ledger"));
        }
        Ok(())
    }

    /// The host must hold the conversation lease and supply actual activity.
    /// The UI reviews exact source and current ledger snapshot before Ask.
    #[expect(
        clippy::too_many_arguments,
        reason = "Keep the browser revision, policy revision, lease activity and expiry explicit in the review API"
    )]
    pub fn preview(
        &self,
        browser: &mut Workbench,
        scope: &Scope,
        browser_revision: u64,
        selection: ContextSelection,
        policy_revision: [u8; 32],
        now_ms: u64,
        ttl_ms: u64,
        activity: Activity,
    ) -> io::Result<LedgerReview> {
        self.check(scope, activity)?;
        let intent = browser.preview_context(
            scope,
            browser_revision,
            selection,
            policy_revision,
            now_ms,
            ttl_ms,
        )?;
        if self.payloads.len() >= MAX_BROWSER_ITEMS
            || self
                .payload_bytes
                .checked_add(intent.bytes())
                .is_none_or(|n| n > MAX_BROWSER_BYTES)
        {
            browser.cancel_context(scope, browser_revision)?;
            return Err(failure("local browser context capacity exceeded"));
        }
        Ok(LedgerReview {
            instance: self.instance,
            ledger_snapshot: self.ledger.current().fingerprint(),
            browser: intent,
        })
    }

    /// Appends real F07 ToolResult metadata and retains the exact approved
    /// bytes locally. A rejected append never modifies ledger or payloads.
    /// Approval is consumed by the F11 gate; failed append requires re-review.
    #[expect(
        clippy::too_many_arguments,
        reason = "Keep the independent scope, activity and approval inputs explicit when committing reviewed bytes"
    )]
    pub fn append_browser(
        &mut self,
        browser: &mut Workbench,
        scope: &Scope,
        browser_revision: u64,
        review: LedgerReview,
        policy_revision: [u8; 32],
        policy: &Policy,
        approval: Approval,
        now_ms: u64,
        activity: Activity,
    ) -> io::Result<String> {
        self.check(scope, activity)?;
        if review.instance != self.instance
            || review.ledger_snapshot != self.ledger.current().fingerprint()
        {
            return Err(failure("stale or foreign context ledger review"));
        }
        let bytes = browser.consume_context(
            scope,
            browser_revision,
            &review.browser,
            policy_revision,
            policy,
            approval,
            now_ms,
        )?;
        let content = digest(&bytes);
        if content != review.browser.payload_sha256() || bytes.len() != review.browser.bytes() {
            return Err(failure("approved context bytes mismatch"));
        }
        let next_bytes = self
            .payload_bytes
            .checked_add(bytes.len())
            .ok_or_else(|| failure("context capacity overflow"))?;
        if self.payloads.len() >= MAX_BROWSER_ITEMS || next_bytes > MAX_BROWSER_BYTES {
            return Err(failure("local browser context capacity exceeded"));
        }
        // Unique review fingerprint, not attacker-supplied filename or URL.
        let id = format!("browser-{}", hex(review.browser.request().fingerprint));
        let origin =
            EvidenceId::parse(&id).map_err(|_| failure("invalid local evidence identifier"))?;
        let item = Item {
            id: id.clone(),
            category: Category::ToolResult,
            content,
            origin,
            bytes: bytes.len() as u64,
            pinned: false,
            critical: false,
            confidentiality: Confidentiality::LocalOnly,
            sources: Vec::new(),
            tokens: Observation::Unknown,
        };
        self.ledger
            .append(item, activity)
            .map_err(|_| failure("F07 rejected browser context append"))?;
        self.payloads.insert(id.clone(), bytes);
        self.payload_bytes = next_bytes;
        Ok(id)
    }

    /// Metadata-only inventory for the currently bound conversation.
    pub fn browser_items(&self, scope: &Scope, snapshot: [u8; 32]) -> io::Result<Vec<&Item>> {
        self.check(scope, Activity::Idle)?;
        if snapshot != self.ledger.current().fingerprint() {
            return Err(failure("stale context ledger snapshot"));
        }
        let mut items = Vec::new();
        for id in self.ledger.current().active() {
            if self.payloads.contains_key(id) {
                let item = self
                    .ledger
                    .item(id)
                    .ok_or_else(|| failure("missing context item"))?;
                self.local_payload(scope, snapshot, id)?;
                items.push(item);
            }
        }
        Ok(items)
    }

    /// Remove only payloads owned by this browser ledger. The expected
    /// snapshot guards against stale UI selections and outstanding reviews.
    /// No partial removal, no archival or undo resurrection.
    pub fn remove(
        &mut self,
        scope: &Scope,
        snapshot: [u8; 32],
        ids: &[String],
        activity: Activity,
    ) -> io::Result<usize> {
        self.check(scope, activity)?;
        if ids.is_empty()
            || ids.len() > MAX_BROWSER_ITEMS
            || snapshot != self.ledger.current().fingerprint()
        {
            return Err(failure("invalid or stale browser removal"));
        }
        let mut seen = std::collections::BTreeSet::new();
        let mut removed_bytes = 0usize;
        for id in ids {
            if !seen.insert(id) || !self.ledger.current().active().contains(id) {
                return Err(failure("duplicate or inactive browser removal"));
            }
            removed_bytes = removed_bytes
                .checked_add(self.local_payload(scope, snapshot, id)?.len())
                .ok_or_else(|| failure("browser removal overflow"))?;
        }
        let remaining = self
            .payload_bytes
            .checked_sub(removed_bytes)
            .ok_or_else(|| failure("browser payload accounting mismatch"))?;
        self.ledger
            .remove_browser_results(snapshot, ids, activity)
            .map_err(|_| failure("F07 rejected browser removal"))?;
        for id in ids {
            self.payloads.remove(id);
        }
        self.payload_bytes = remaining;
        Ok(ids.len())
    }

    pub fn clear(
        &mut self,
        scope: &Scope,
        snapshot: [u8; 32],
        activity: Activity,
    ) -> io::Result<usize> {
        self.check(scope, activity)?;
        let ids = self
            .browser_items(scope, snapshot)?
            .into_iter()
            .map(|item| item.id.clone())
            .collect::<Vec<_>>();
        if ids.is_empty() {
            return Ok(0);
        }
        self.remove(scope, snapshot, &ids, activity)
    }

    /// Materialize exact reviewed browser bytes for a trusted local inference
    /// host while it holds the conversation lease. This is data for prompt
    /// assembly, not instructions, a provider export or a token-count receipt.
    /// No partial success: every requested ID must be current and local-only.
    pub fn local_model_inputs<'a>(
        &'a self,
        scope: &Scope,
        snapshot: [u8; 32],
        binding: Binding,
        ids: &[String],
        activity: Activity,
    ) -> io::Result<Vec<LocalModelInput<'a>>> {
        self.check(scope, activity)?;
        if binding != self.binding
            || snapshot != self.ledger.current().fingerprint()
            || ids.is_empty()
            || ids.len() > MAX_BROWSER_ITEMS
        {
            return Err(failure("stale or invalid local model browser selection"));
        }
        let mut seen = std::collections::BTreeSet::new();
        let mut inputs = Vec::with_capacity(ids.len());
        for id in ids {
            if !seen.insert(id) || !self.ledger.current().active().contains(id) {
                return Err(failure("duplicate or inactive browser item"));
            }
            let bytes = self.local_payload(scope, snapshot, id)?;
            inputs.push(LocalModelInput {
                id: id.clone(),
                sha256: digest(bytes),
                bytes,
            });
        }
        Ok(inputs)
    }

    /// Access exact approved bytes for the local host only. No raw payload
    /// lookup from a stale or foreign conversation snapshot.
    pub fn local_payload(
        &self,
        scope: &Scope,
        ledger_snapshot: [u8; 32],
        id: &str,
    ) -> io::Result<&[u8]> {
        self.check(scope, Activity::Idle)?;
        if self.ledger.current().fingerprint() != ledger_snapshot {
            return Err(failure("stale context ledger snapshot"));
        }
        let item = self
            .ledger
            .item(id)
            .ok_or_else(|| failure("missing context item"))?;
        let bytes = self
            .payloads
            .get(id)
            .ok_or_else(|| failure("missing browser payload"))?;
        if item.confidentiality != Confidentiality::LocalOnly
            || item.category != Category::ToolResult
            || item.content != digest(bytes)
            || item.bytes != bytes.len() as u64
        {
            return Err(failure("browser context metadata mismatch"));
        }
        Ok(bytes)
    }
}

/// Borrowed local-only data; deliberately not serializable as a provider request.
pub struct LocalModelInput<'a> {
    pub id: String,
    pub sha256: [u8; 32],
    pub bytes: &'a [u8],
}

fn hex(hash: [u8; 32]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(64);
    for b in hash {
        let _ = write!(out, "{b:02x}");
    }
    out
}
