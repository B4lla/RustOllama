//! Host-side orchestration of F11 browser context and F07 ledger.
//! No authentication or runtime inference here: a daemon must establish
//! scope, hold the conversation lease and supply actual activity/policy.
use crate::browser_ledger::{LocalLedger, LocalModelInput};
use crate::{Activity, Binding, Budget, Item};
use ai_tool_broker::web_policy::browser::reviewed::workbench::{ContextSelection, Workbench};
use ai_tool_broker::{Decision, Policy, Request, Scope};
use std::io;

fn failure(message: &'static str) -> io::Error {
    io::Error::other(message)
}

/// Exact source bytes shown to the human by a trusted confirmation host.
/// The request is not a grant. No remote/client-supplied approval accepted.
pub struct HumanReview<'a> {
    pub request: &'a Request,
    pub payload: &'a [u8],
    pub payload_sha256: [u8; 32],
    pub ledger_snapshot: [u8; 32],
    pub expires_ms: u64,
}

pub struct BrowserContext {
    scope: Scope,
    ledger: LocalLedger,
}

impl BrowserContext {
    pub fn new(
        scope: Scope,
        binding: Binding,
        budget: Budget,
        initial: Vec<Item>,
    ) -> io::Result<Self> {
        let ledger = LocalLedger::new(scope.clone(), binding, budget, initial)?;
        Ok(Self { scope, ledger })
    }

    /// Exact conversation identity; the caller must authenticate it independently.
    pub fn scope(&self) -> &Scope {
        &self.scope
    }

    pub fn snapshot(&self) -> [u8; 32] {
        self.ledger.ledger().current().fingerprint()
    }

    pub fn items(&self, scope: &Scope, snapshot: [u8; 32]) -> io::Result<Vec<&Item>> {
        self.ledger.browser_items(scope, snapshot)
    }

    /// The caller holds the conversation lease throughout this operation.
    /// The callback must be a trusted human UI, never an agent/tool response.
    /// A monotonic clock is sampled again after the UI returns, so elapsed
    /// time during a modal review cannot silently extend approval.
    #[expect(
        clippy::too_many_arguments,
        reason = "Keep the independent human confirmation and clock alongside the reviewed scope and policy inputs"
    )]
    pub fn review_and_append(
        &mut self,
        browser: &mut Workbench,
        scope: &Scope,
        browser_revision: u64,
        selection: ContextSelection,
        policy_revision: [u8; 32],
        policy: &Policy,
        activity: Activity,
        mut clock: impl FnMut() -> u64,
        confirm: impl FnOnce(HumanReview<'_>) -> io::Result<bool>,
    ) -> io::Result<String> {
        if scope != &self.scope || activity != Activity::Idle {
            return Err(failure("foreign or busy browser context"));
        }
        let result = (|| {
            let now = clock();
            let review = self.ledger.preview(
                browser,
                scope,
                browser_revision,
                selection,
                policy_revision,
                now,
                60_000,
                activity,
            )?;
            if policy.decide(review.intent().request()) != Decision::Ask {
                return Err(failure("browser context requires Ask"));
            }
            let payload = browser.reviewed_context_payload(
                scope,
                browser_revision,
                review.intent(),
                policy_revision,
                now,
            )?;
            let yes = confirm(HumanReview {
                request: review.intent().request(),
                payload,
                payload_sha256: review.intent().payload_sha256(),
                ledger_snapshot: review.ledger_snapshot(),
                expires_ms: review.intent().expires_ms(),
            })?;
            let after = clock();
            if !yes || after < now || after >= review.intent().expires_ms() {
                return Err(failure("context confirmation denied or expired"));
            }
            let approval = policy
                .approve(
                    review.intent().request(),
                    after,
                    review.intent().expires_ms(),
                )
                .map_err(|_| failure("context approval rejected"))?;
            self.ledger.append_browser(
                browser,
                scope,
                browser_revision,
                review,
                policy_revision,
                policy,
                approval,
                after,
                activity,
            )
        })();
        if result.is_err() {
            // Cancel only for the exact scope/revision, never another review.
            let _ = browser.cancel_context(scope, browser_revision);
        }
        result
    }

    /// Host must hold the idle conversation lease. Invalidate staged
    /// browser approval before changing the ledger; removed bytes cannot
    /// be selected with either the old or the new snapshot.
    pub fn remove(
        &mut self,
        browser: &mut Workbench,
        scope: &Scope,
        revision: u64,
        snapshot: [u8; 32],
        ids: &[String],
        activity: Activity,
    ) -> io::Result<usize> {
        if scope != &self.scope || activity != Activity::Idle || snapshot != self.snapshot() {
            return Err(failure("foreign, busy or stale browser context"));
        }
        browser.cancel_context(scope, revision)?;
        self.ledger.remove(scope, snapshot, ids, activity)
    }

    pub fn clear(
        &mut self,
        browser: &mut Workbench,
        scope: &Scope,
        revision: u64,
        snapshot: [u8; 32],
        activity: Activity,
    ) -> io::Result<usize> {
        if scope != &self.scope || activity != Activity::Idle || snapshot != self.snapshot() {
            return Err(failure("foreign, busy or stale browser context"));
        }
        browser.cancel_context(scope, revision)?;
        self.ledger.clear(scope, snapshot, activity)
    }

    pub fn local_model_inputs<'a>(
        &'a self,
        scope: &Scope,
        snapshot: [u8; 32],
        binding: Binding,
        ids: &[String],
        activity: Activity,
    ) -> io::Result<Vec<LocalModelInput<'a>>> {
        self.ledger
            .local_model_inputs(scope, snapshot, binding, ids, activity)
    }
}
