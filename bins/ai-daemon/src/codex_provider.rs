//! F01/F13 host service for live Codex observations and explicit quota refresh.
//! Call only from the principal supervisor with its authenticated OS UID and
//! canonical runtime binding. No IPC endpoint or provider process is started.
use ai_domain::{EvidenceId, MessageId, Observation, RunId, RunState, SessionId};
use ai_persistence::{
    BillingKind, CapabilityRecord, HistoryDraft, Instance, MessageRole, ProviderAccountKey,
    ProviderKind, ProviderSessionState, ProviderTerminalDraft, StoreError,
};
use ai_provider_gateway as pg;
use pg::codex::{
    Phase, Ticket,
    profile_journal::AnchorStore,
    wire_v2::{Decoder, journal_host::Authority},
};
use pg::lifecycle::dispatch::transport::Error as WireError;
use pg::lifecycle::process::{
    ReadProgress,
    managed::{ActiveRun, Error as RunError, LiveUsage, RetainedRoute, TextRoute},
};
use serde::Serialize;
use sha2::{Digest, Sha256};
#[cfg(feature = "codex-attachment-service")]
pub mod attachments;
pub mod controls;
mod history;
pub mod maintenance;
pub mod runtime_host;

#[derive(Debug)]
pub enum Error {
    Persistence(StoreError),
    Run(RunError),
    Scope,
    Binding,
    Busy,
    ReconciliationRequired,
}
impl From<StoreError> for Error {
    fn from(e: StoreError) -> Self {
        Self::Persistence(e)
    }
}
impl From<RunError> for Error {
    fn from(e: RunError) -> Self {
        Self::Run(e)
    }
}

/// Must originate from the trusted owner that established the canonical
/// session/run mapping and broker account epoch, not from an IPC request.
/// The account name alone cannot prove a particular credential epoch.
#[derive(Clone, PartialEq, Eq)]
pub struct ExpectedBinding {
    pub session: SessionId,
    pub run: RunId,
    pub account: ProviderAccountKey,
    pub capability_revision: u64,
    pub capability_hash: [u8; 32],
    pub negotiation: pg::NegotiationId,
    pub runtime_generation: u64,
    pub profile_root: [u8; 32],
}

fn capability_matches(
    capability: &CapabilityRecord,
    revision: u64,
    hash: [u8; 32],
    now: u64,
) -> bool {
    revision != 0
        && hash != [0; 32]
        && capability.revision == revision
        && capability.hash == hash
        && capability.observed_ms <= now
        && capability.expires_ms.is_none_or(|t| t > now)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "state", content = "value", rename_all = "snake_case")]
pub enum Count {
    Reported(u64),
    Unknown,
    NotApplicable,
}

fn count(value: &Observation<u64>) -> Count {
    match value {
        Observation::Reported { value, .. } => Count::Reported(*value),
        Observation::NotApplicable => Count::NotApplicable,
        _ => Count::Unknown,
    }
}

#[derive(Debug, Serialize)]
pub struct TokenCounts {
    pub input: Count,
    pub output: Count,
    pub total: Count,
}
impl From<&pg::TokenUsage> for TokenCounts {
    fn from(v: &pg::TokenUsage) -> Self {
        Self {
            input: count(&v.input),
            output: count(&v.output),
            total: count(&v.total),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct TokenView {
    pub observed_ms: u64,
    /// Provider thread cumulative counters, not total for this run.
    pub thread_total: TokenCounts,
    /// Most recent model call as reported; not necessarily a complete turn.
    pub last_reported: TokenCounts,
    pub thread_cached_input: Count,
    pub thread_reasoning_output: Count,
    /// Maximum context window, not current occupied context.
    pub model_context_window: Count,
}

#[derive(Debug, Serialize)]
pub struct Window {
    pub bucket: String,
    pub used_percent: Count,
    pub duration_minutes: Count,
    pub reset_unix_ms: Count,
}

#[derive(Debug, Serialize)]
pub struct QuotaView {
    pub observed_ms: u64,
    pub expires_ms: u64,
    pub ordinary_usage_allowed: Option<bool>,
    pub windows: Vec<Window>,
}

#[derive(Debug, Serialize)]
pub struct UsageView {
    pub account: String,
    pub account_epoch: u64,
    pub session: String,
    pub run: String,
    pub model: String,
    pub phase: &'static str,
    pub turn_outcome: Option<&'static str>,
    pub tokens: Option<TokenView>,
    /// None means missing or stale, not unlimited or zero.
    pub quota: Option<QuotaView>,
    pub refresh_available: bool,
}

fn project(usage: &LiveUsage, expected: &ExpectedBinding) -> UsageView {
    let selection = usage.route().binding().selection();
    let tokens = usage.tokens.as_ref().map(|t| TokenView {
        observed_ms: t.observed_ms,
        thread_total: (&t.thread_total).into(),
        last_reported: (&t.last_reported).into(),
        thread_cached_input: count(&t.cached_input),
        thread_reasoning_output: count(&t.reasoning_output),
        model_context_window: count(&t.model_context_window),
    });
    let quota = usage.quota.as_ref().map(|q| QuotaView {
        observed_ms: q.projection().observed_ms,
        expires_ms: q.projection().expires_ms,
        ordinary_usage_allowed: q.ordinary_usage_allowed,
        windows: q
            .projection()
            .windows
            .iter()
            .map(|w| Window {
                bucket: w.bucket.as_str().to_owned(),
                used_percent: count(&w.used_percent),
                duration_minutes: count(&w.duration_minutes),
                reset_unix_ms: count(&w.reset_unix_ms),
            })
            .collect(),
    });
    UsageView {
        account: expected.account.id.clone(),
        account_epoch: expected.account.epoch,
        session: expected.session.as_str().to_owned(),
        run: expected.run.as_str().to_owned(),
        model: selection.model.as_str().to_owned(),
        phase: match usage.phase {
            Phase::ThreadReady => "thread_ready",
            Phase::Running => "running",
            _ => "unavailable",
        },
        turn_outcome: usage.receipt().and_then(|r| r.terminal()).map(
            |(outcome, _)| match outcome {
                pg::codex::Outcome::Completed => "completed",
                pg::codex::Outcome::Interrupted => "interrupted",
                pg::codex::Outcome::Failed => "failed",
                pg::codex::Outcome::Unknown => "unknown",
            },
        ),
        tokens,
        quota,
        refresh_available: usage.refresh_available,
    }
}

/// Project-bound sessions only, with the exact canonical account epoch,
/// capability and native reference. Existing F01 instance lease is retained
/// by the caller; this is not a second instance or vault.
async fn resolve<A: Authority, S: AnchorStore>(
    db: &Instance,
    uid: u32,
    expected: &ExpectedBinding,
    run: &mut ActiveRun<'_, A, S>,
    decoder: &Decoder,
    clock: &mut impl FnMut() -> u64,
    require_saved: bool,
) -> Result<LiveUsage, Error> {
    let scope = db
        .browser_session_scope(uid, &expected.session)
        .await?
        .ok_or(Error::Scope)?;
    let link = db
        .run_session(uid, &expected.run)
        .await?
        .ok_or(Error::Scope)?;
    if link.session != expected.session
        || link.conversation != scope.conversation
        || link
            .project
            .as_ref()
            .is_none_or(|p| p.workspace != scope.workspace || p.project != scope.project)
    {
        return Err(Error::Scope);
    }
    let saved = db
        .inspect_provider_session(uid, &expected.session, clock())
        .await?;
    if require_saved && saved.is_none() {
        return Err(Error::Binding);
    }
    if saved.as_ref().is_some_and(|s| {
        s.state != ProviderSessionState::Saved
            || s.provider != ProviderKind::Codex
            || s.binding.account != expected.account
            || s.binding.capability_revision != expected.capability_revision
    }) {
        return Err(Error::Binding);
    }
    let account = db
        .provider_account(uid, &expected.account)
        .await?
        .ok_or(Error::Binding)?;
    if expected.account.epoch != 1
        || account.provider != ProviderKind::Codex
        || account.billing != BillingKind::Subscription
        || account.revoked_ms.is_some()
        || account.bound_ms > clock()
        || !db.is_latest_provider_epoch(uid, &expected.account).await?
    {
        return Err(Error::Binding);
    }
    let capability = db
        .current_provider_capability(uid, &expected.account, clock())
        .await?
        .ok_or(Error::Binding)?;
    let now = clock();
    if !capability_matches(
        &capability,
        expected.capability_revision,
        expected.capability_hash,
        now,
    ) || saved.as_ref().is_some_and(|s| s.binding.created_ms > now)
        || expected.profile_root == [0; 32]
    {
        return Err(Error::Binding);
    }
    let usage = run.review_live_usage(now, decoder)?;
    let route = usage.route();
    let selection = route.binding().selection();
    if route.lease().run != expected.run
        || selection.scope.owner != scope.owner
        || selection.scope.workspace != scope.workspace
        || selection.scope.project.as_ref() != Some(&scope.project)
        || selection.scope.conversation != scope.conversation
        || selection.account.owner != scope.owner
        || selection.account.provider.as_str() != "codex"
        || selection.account.account.as_str() != expected.account.id.as_str()
        || saved
            .as_ref()
            .is_some_and(|s| route.native().as_str() != s.binding.thread_ref.as_str())
        || route.binding().revision() != &expected.negotiation
        || crate::canonical_provider::negotiation_digest(route.negotiated()) != expected.capability_hash
        || route.segment().generation != expected.runtime_generation
        || route.profile() != expected.profile_root
        || route.binding().billing() != pg::Billing::Subscription
    {
        return Err(Error::Binding);
    }
    // The F01 numerical revision is not the gateway negotiation ID.
    // The principal must establish their mapping at admission; both sides
    // are checked against the exact runtime generation and profile above.
    Ok(usage)
}

/// Establish the canonical binding only after the actual pinned native
/// thread and independently reviewed Book mapping exist. The owner must
/// invoke this before sending the first turn. This is not a new native RPC.
pub async fn bind_session<A: Authority, S: AnchorStore>(
    db: &Instance,
    uid: u32,
    expected: &ExpectedBinding,
    run: &mut ActiveRun<'_, A, S>,
    decoder: &Decoder,
    mut clock: impl FnMut() -> u64,
) -> Result<(), Error> {
    let usage = resolve(db, uid, expected, run, decoder, &mut clock, false).await?;
    let now = clock();
    // Require a quiet reviewed thread, not an already running first turn.
    let route = run.review_text_route(now, decoder)?;
    if &route != usage.route() {
        return Err(Error::Binding);
    }
    db.bind_provider_session(
        uid,
        &expected.session,
        &expected.account,
        expected.capability_revision,
        route.native().as_str(),
        now,
    )
    .await?;
    Ok(())
}

/// First native publication is fenced by the canonical first-run slot
/// and exact scope in the same transaction. The caller has already
/// obtained the acknowledged native thread and reviewed Book mapping.
pub async fn bind_first_session_until<A:Authority,S:AnchorStore>(
    db:&Instance,uid:u32,expected:&ExpectedBinding,run:&mut ActiveRun<'_,A,S>,
    decoder:&Decoder,review_expires_ms:u64,mut clock:impl FnMut()->u64,
)->Result<(),Error>{
    let usage=resolve(db,uid,expected,run,decoder,&mut clock,false).await?;
    let scope=db.browser_session_scope(uid,&expected.session).await?.ok_or(Error::Scope)?;
    let now=clock();
    let route=run.review_text_route(now,decoder)?;
    let selected=&route.binding().selection().scope;
    if &route!=usage.route()||selected.owner!=scope.owner||selected.workspace!=scope.workspace
        ||selected.project.as_ref()!=Some(&scope.project)||selected.conversation!=scope.conversation{
        return Err(Error::Binding);
    }
    let deadline=review_expires_ms.min(route.lease().deadline_ms)
        .min(route.account().valid_until_ms).min(route.negotiated().valid_until_ms)
        .min(now.checked_add(5_000).ok_or(Error::Binding)?);
    if now>=deadline{return Err(Error::Binding);}
    tokio::time::timeout(std::time::Duration::from_millis(deadline-now),
        db.bind_first_codex_session(uid,&scope,&expected.run,&expected.account,
            expected.capability_revision,expected.capability_hash,route.native().as_str(),deadline,&mut clock))
        .await.map_err(|_|Error::ReconciliationRequired)??;
    if clock()>=deadline{return Err(Error::ReconciliationRequired);}
    Ok(())
}

/// Frozen exact text already written by the canonical composer. No
/// implicit sending on history append, and no retry on uncertain I/O.
pub struct SavedPrompt {
    expected: ExpectedBinding,
    route: TextRoute,
    id: MessageId,
    sequence: u64,
    body: String,
    digest: [u8; 32],
    created_ms: u64,
    expires_ms: u64,
}
impl SavedPrompt {
    pub fn preview(&self) -> &str {
        &self.body
    }
    pub fn message_id(&self) -> &MessageId {
        &self.id
    }
    pub fn sequence(&self) -> u64 {
        self.sequence
    }
    pub fn digest(&self) -> [u8; 32] {
        self.digest
    }
    pub fn expires_ms(&self) -> u64 {
        self.expires_ms
    }
}
/// A host-generated confirmation after displaying the full text and
/// destination. No IPC deserializer, token, or generic execution grant.
pub struct PromptConfirmation {
    pub digest: [u8; 32],
    pub confirmed: bool,
    pub reviewed_ms: u64,
}
fn prompt_digest(
    expected: &ExpectedBinding,
    route: &TextRoute,
    id: &MessageId,
    sequence: u64,
    text: &str,
    created: u64,
    expires: u64,
    nonce: [u8; 32],
) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"rustollama/f01/saved-codex-prompt/v1");
    fn field(h: &mut Sha256, b: &[u8]) {
        h.update((b.len() as u64).to_le_bytes());
        h.update(b);
    }
    for s in [
        expected.session.as_str(),
        expected.run.as_str(),
        expected.account.id.as_str(),
        route.connection().as_str(),
        route.native().as_str(),
        route.binding().selection().model.as_str(),
        expected.negotiation.as_str(),
        id.as_str(),
        text,
    ] {
        field(&mut h, s.as_bytes());
    }
    for v in [
        sequence,
        expected.account.epoch,
        expected.capability_revision,
        expected.runtime_generation,
        route.lease().deadline_ms,
        created,
        expires,
    ] {
        h.update(v.to_le_bytes());
    }
    h.update(expected.capability_hash);
    h.update(expected.profile_root);
    h.update(route.release());
    h.update(route.segment().policy_revision);
    h.update(route.segment().workspace_revision);
    h.update(route.segment().history);
    h.update([u8::from(route.auto_compaction())]);
    h.update(route.lease().worker.epoch);
    h.update(route.lease().worker.id.to_le_bytes());
    h.update(nonce);
    h.finalize().into()
}
fn prompt_confirmation_valid(
    digest: [u8; 32],
    created: u64,
    expires: u64,
    now: u64,
    c: &PromptConfirmation,
) -> bool {
    c.confirmed
        && c.digest == digest
        && created <= c.reviewed_ms
        && c.reviewed_ms <= now
        && now < expires
}
fn prompt_allowed(usage: &LiveUsage) -> bool {
    usage.text_available
        && usage.phase == Phase::ThreadReady
        && usage.receipt().is_none()
        && !usage
            .quota
            .as_ref()
            .is_some_and(|q| q.ordinary_usage_allowed == Some(false))
}
/// Select a canonical user-message receipt, not a raw client body. Quota
/// denial is respected; unknown quota/context never becomes a token estimate.
pub async fn prepare_saved_prompt<A: Authority, S: AnchorStore>(
    db: &Instance,
    uid: u32,
    expected: &ExpectedBinding,
    run: &mut ActiveRun<'_, A, S>,
    decoder: &Decoder,
    id: &MessageId,
    sequence: u64,
    nonce: [u8; 32],
    clock: impl FnMut() -> u64,
) -> Result<SavedPrompt, Error> {
    prepare_saved_prompt_until(
        db,
        uid,
        expected,
        run,
        decoder,
        id,
        sequence,
        nonce,
        u64::MAX,
        clock,
    )
    .await
}
/// Bound a saved-text review to an already consumed local intent.
pub async fn prepare_saved_prompt_until<A: Authority, S: AnchorStore>(
    db: &Instance,
    uid: u32,
    expected: &ExpectedBinding,
    run: &mut ActiveRun<'_, A, S>,
    decoder: &Decoder,
    id: &MessageId,
    sequence: u64,
    nonce: [u8; 32],
    intent_expires: u64,
    mut clock: impl FnMut() -> u64,
) -> Result<SavedPrompt, Error> {
    if nonce == [0; 32] || clock() >= intent_expires {
        return Err(Error::Binding);
    }
    let usage = resolve(db, uid, expected, run, decoder, &mut clock, true).await?;
    if !prompt_allowed(&usage) {
        return Err(Error::Busy);
    }
    let route = run.review_text_route(clock(), decoder)?;
    if &route != usage.route() {
        return Err(Error::Binding);
    }
    let max = pg::codex::wire_v2::requests::MAX_TEXT_BYTES;
    let chat = &route.binding().selection().scope.conversation;
    let saved = db.read_selected_message(uid, chat, sequence, max).await?;
    let now = clock();
    let fresh = resolve(db, uid, expected, run, decoder, &mut clock, true).await?;
    if fresh.route() != &route
        || !prompt_allowed(&fresh)
        || saved.id != *id
        || saved.sequence != sequence
        || saved.role != MessageRole::User
        || saved.created_ms > now
    {
        return Err(Error::Binding);
    }
    pg::codex::wire_v2::requests::validate_text(&saved.body).map_err(|_| Error::Binding)?;
    let expires = now
        .checked_add(120_000)
        .ok_or(Error::Binding)?
        .min(route.lease().deadline_ms)
        .min(route.account().valid_until_ms)
        .min(route.negotiated().valid_until_ms)
        .min(intent_expires);
    if clock() >= expires {
        return Err(Error::Binding);
    }
    let digest = prompt_digest(
        expected,
        &route,
        id,
        sequence,
        &saved.body,
        now,
        expires,
        nonce,
    );
    Ok(SavedPrompt {
        expected: expected.clone(),
        route,
        id: id.clone(),
        sequence,
        body: saved.body,
        digest,
        created_ms: now,
        expires_ms: expires,
    })
}
/// Consume the frozen review, re-read the exact receipt and revalidate the
/// physical route immediately before the single pinned turn write.
pub async fn send_saved_prompt<A: Authority, S: AnchorStore>(
    db: &Instance,
    uid: u32,
    plan: SavedPrompt,
    confirmation: PromptConfirmation,
    run: &mut ActiveRun<'_, A, S>,
    decoder: &Decoder,
    timeout_ms: u64,
    mut clock: impl FnMut() -> u64,
) -> Result<Ticket, Error> {
    let now = clock();
    if !prompt_confirmation_valid(
        plan.digest,
        plan.created_ms,
        plan.expires_ms,
        now,
        &confirmation,
    ) {
        return Err(Error::Binding);
    }
    let usage = resolve(db, uid, &plan.expected, run, decoder, &mut clock, true).await?;
    if usage.route() != &plan.route || !prompt_allowed(&usage) {
        return Err(Error::Binding);
    }
    let chat = &plan.route.binding().selection().scope.conversation;
    let saved = db
        .read_selected_message(
            uid,
            chat,
            plan.sequence,
            pg::codex::wire_v2::requests::MAX_TEXT_BYTES,
        )
        .await?;
    if saved.id != plan.id || saved.role != MessageRole::User || saved.body != plan.body {
        return Err(Error::Binding);
    }
    let fresh = resolve(db, uid, &plan.expected, run, decoder, &mut clock, true).await?;
    let now = clock();
    if now >= plan.expires_ms
        || fresh.route() != &plan.route
        || !prompt_allowed(&fresh)
        || run.review_text_route(now, decoder)? != plan.route
    {
        return Err(Error::Binding);
    }
    let budget = timeout_ms.min(plan.expires_ms - now);
    if budget == 0 {
        return Err(Error::Binding);
    }
    run.send_reviewed_text_until(
        &plan.route,
        &plan.body,
        plan.expires_ms,
        decoder,
        budget,
        clock,
    )
    .await
    .map_err(|_| Error::ReconciliationRequired)
}

/// Persist an acknowledged turn from the pinned decoder. Receipt survives
/// terminal in the same read; a fresh route is still required. The canonical
/// run must remain nonterminal until this write succeeds.
async fn persist_receipt<A: Authority, S: AnchorStore>(
    db: &Instance,
    uid: u32,
    expected: &ExpectedBinding,
    run: &mut ActiveRun<'_, A, S>,
    decoder: &Decoder,
    usage: &LiveUsage,
    clock: &mut impl FnMut() -> u64,
) -> Result<(), Error> {
    let receipt = usage.receipt().ok_or(Error::Busy)?;
    let turn = receipt.turn();
    if db
        .matches_provider_turn(
            uid,
            &expected.session,
            &expected.run,
            &expected.account,
            expected.capability_revision,
            turn.as_str(),
        )
        .await?
    {
        return Ok(());
    }
    let now = clock();
    let fresh = run.review_live_usage(now, decoder)?;
    if fresh.route() != usage.route()
        || fresh.receipt() != Some(receipt)
        || receipt.accepted_ms() > now
        || receipt.terminal().is_some_and(|(_, at)| at > now)
    {
        return Err(Error::Binding);
    }
    db.bind_provider_turn(
        uid,
        &expected.session,
        &expected.run,
        &expected.account,
        expected.capability_revision,
        turn.as_str(),
        now,
    )
    .await?;
    Ok(())
}

pub async fn bind_active_turn<A: Authority, S: AnchorStore>(
    db: &Instance,
    uid: u32,
    expected: &ExpectedBinding,
    run: &mut ActiveRun<'_, A, S>,
    decoder: &Decoder,
    mut clock: impl FnMut() -> u64,
) -> Result<(), Error> {
    let usage = resolve(db, uid, expected, run, decoder, &mut clock, true).await?;
    persist_receipt(db, uid, expected, run, decoder, &usage, &mut clock).await
}

/// Accepted evidence references are returned only after successful native
/// receipt persistence. No raw text, reasoning or unverified delta is copied.
pub struct RecordedPoll {
    pub progress: ReadProgress,
    /// Replace the previous preview for this run, never append deltas.
    pub public_text: Vec<PublicMessage>,
    pub omitted_completed_messages: usize,
    pub usage: UsageView,
    pub evidence: Vec<EvidenceId>,
}

/// Sanitized assistant text only. Deliberately no Debug.
#[derive(Serialize, PartialEq, Eq)]
pub struct PublicMessage {
    pub id: String,
    pub text: String,
    pub complete: bool,
}
fn public_messages(usage: &LiveUsage) -> Vec<PublicMessage> {
    usage
        .public_text()
        .iter()
        .map(|message| PublicMessage {
            id: message.id().as_str().to_owned(),
            text: message.body().to_owned(),
            complete: message.complete(),
        })
        .collect()
}

/// One bounded poll for an already bound session, before the owner applies
/// a canonical terminal event. If anything after I/O fails, reconcile;
/// never automatically re-read/replay or finalize the run as successful.
pub async fn poll_recorded<A: Authority, S: AnchorStore>(
    db: &Instance,
    uid: u32,
    expected: &ExpectedBinding,
    run: &mut ActiveRun<'_, A, S>,
    decoder: &mut Decoder,
    timeout_ms: u64,
    mut clock: impl FnMut() -> u64,
) -> Result<RecordedPoll, Error> {
    resolve(db, uid, expected, run, decoder, &mut clock, true).await?;
    let mut evidence = Vec::new();
    let progress = run
        .poll(decoder, timeout_ms, &mut clock, |id| {
            if evidence.len() >= 1024 {
                return Err(WireError::Limit);
            }
            evidence.push(id);
            Ok(())
        })
        .await
        .map_err(|_| Error::ReconciliationRequired)?;
    let usage = resolve(db, uid, expected, run, decoder, &mut clock, true)
        .await
        .map_err(|_| Error::ReconciliationRequired)?;
    if usage.receipt().is_some() {
        persist_receipt(db, uid, expected, run, decoder, &usage, &mut clock)
            .await
            .map_err(|_| Error::ReconciliationRequired)?;
    } else if !evidence.is_empty() {
        return Err(Error::ReconciliationRequired);
    }
    Ok(RecordedPoll {
        progress,
        usage: project(&usage, expected),
        evidence,
        public_text: public_messages(&usage),
        omitted_completed_messages: usage.omitted_public_text(),
    })
}

/// A separate local-storage review, not merely permission to display text.
/// The trusted principal binds confirmation to the exact final batch digest.
/// Neither the review nor the digest is a permission to start another turn.
pub struct CompletedTextReview {
    pub digest: [u8; 32],
    pub expires_ms: u64,
    pub confirmed_local_copy: bool,
}
fn completed_digest(usage: &LiveUsage) -> Result<[u8; 32], Error> {
    let receipt = usage.receipt().ok_or(Error::Busy)?;
    if receipt
        .terminal()
        .is_none_or(|(outcome, _)| outcome != pg::codex::Outcome::Completed)
        || usage.public_text().iter().any(|m| !m.complete())
    {
        return Err(Error::Busy);
    }
    let mut h = Sha256::new();
    h.update(b"rustollama/completed-visible-text/v1");
    fn field(h: &mut Sha256, v: &[u8]) {
        h.update((v.len() as u64).to_le_bytes());
        h.update(v);
    }
    let route = usage.route();
    field(&mut h, route.lease().run.as_str().as_bytes());
    field(&mut h, route.native().as_str().as_bytes());
    field(&mut h, receipt.turn().as_str().as_bytes());
    h.update((usage.omitted_public_text() as u64).to_le_bytes());
    h.update((usage.public_text().len() as u64).to_le_bytes());
    for m in usage.public_text() {
        field(&mut h, m.id().as_str().as_bytes());
        field(&mut h, m.body().as_bytes());
    }
    Ok(h.finalize().into())
}
/// Get the digest of the final reviewed assistant text for a principal
/// storage confirmation. Omitted items are included in the digest count.
pub async fn review_completed_text<A: Authority, S: AnchorStore>(
    db: &Instance,
    uid: u32,
    expected: &ExpectedBinding,
    run: &mut ActiveRun<'_, A, S>,
    decoder: &Decoder,
    mut clock: impl FnMut() -> u64,
) -> Result<[u8; 32], Error> {
    let usage = resolve(db, uid, expected, run, decoder, &mut clock, true).await?;
    completed_digest(&usage)
}
/// Persist final reviewed assistant messages only after native completion
/// and exact local-storage confirmation. No partial previews are stored.
pub async fn persist_completed_text<A: Authority, S: AnchorStore>(
    db: &Instance,
    uid: u32,
    expected: &ExpectedBinding,
    run: &mut ActiveRun<'_, A, S>,
    decoder: &Decoder,
    review: &CompletedTextReview,
    mut clock: impl FnMut() -> u64,
) -> Result<ImportedHistory, Error> {
    let usage = resolve(db, uid, expected, run, decoder, &mut clock, true).await?;
    let now = clock();
    if !review.confirmed_local_copy
        || now >= review.expires_ms
        || review.expires_ms > usage.route().lease().deadline_ms
        || review.expires_ms - now > 120_000
        || completed_digest(&usage)? != review.digest
    {
        return Err(Error::Binding);
    }
    persist_receipt(db, uid, expected, run, decoder, &usage, &mut clock)
        .await
        .map_err(|_| Error::ReconciliationRequired)?;
    let at = clock();
    let fresh = run.review_live_usage(at, decoder)?;
    if at < now
        || at >= review.expires_ms
        || fresh.route() != usage.route()
        || completed_digest(&fresh)? != review.digest
    {
        return Err(Error::Binding);
    }
    let entries: Vec<_> = fresh
        .public_text()
        .iter()
        .map(|message| HistoryDraft {
            id: message.id(),
            role: MessageRole::Assistant,
            body: message.body(),
        })
        .collect();
    let receipt = fresh.receipt().ok_or(Error::Binding)?;
    let route = fresh.route();
    let sequences = tokio::time::timeout(
        std::time::Duration::from_millis(review.expires_ms - at),
        db.append_provider_turn_text(
            uid,
            &expected.session,
            &route.binding().selection().scope.conversation,
            &expected.account,
            expected.capability_revision,
            route.native().as_str(),
            &expected.run,
            receipt.turn().as_str(),
            &entries,
            at,
        ),
    )
    .await
    .map_err(|_| Error::ReconciliationRequired)??;
    let final_now = clock();
    if final_now < at || final_now >= review.expires_ms {
        return Err(Error::ReconciliationRequired);
    }
    Ok(ImportedHistory {
        messages: sequences.len(),
        omitted: fresh.omitted_public_text(),
        last_sequence: sequences.last().copied(),
    })
}

/// Frozen metadata/response review of the exact native terminal. The
/// trusted host chooses whether to retain final reviewed text. A failure
/// or cancellation never stores partial previews as completed messages.
pub struct TerminalPlan {
    expected: ExpectedBinding,
    route: TextRoute,
    turn: pg::codex::NativeTurnRef,
    state: RunState,
    observed_ms: u64,
    expected_sequence: u64,
    store_text: bool,
    text_digest: Option<[u8; 32]>,
    digest: [u8; 32],
    created_ms: u64,
    expires_ms: u64,
}
impl TerminalPlan {
    pub fn digest(&self) -> [u8; 32] {
        self.digest
    }
    pub fn expires_ms(&self) -> u64 {
        self.expires_ms
    }
    pub fn state(&self) -> RunState {
        self.state
    }
    pub fn stores_text(&self) -> bool {
        self.store_text
    }
}
fn terminal_state(outcome: pg::codex::Outcome) -> Result<RunState, Error> {
    match outcome {
        pg::codex::Outcome::Completed => Ok(RunState::Completed),
        pg::codex::Outcome::Failed => Ok(RunState::Failed),
        pg::codex::Outcome::Interrupted => Ok(RunState::Cancelled),
        pg::codex::Outcome::Unknown => Err(Error::ReconciliationRequired),
    }
}
/// Review the actual decoded terminal and bind the local storage choice.
pub async fn prepare_terminal<A: Authority, S: AnchorStore>(
    db: &Instance,
    uid: u32,
    expected: &ExpectedBinding,
    run: &mut ActiveRun<'_, A, S>,
    decoder: &Decoder,
    expected_sequence: u64,
    store_text: bool,
    nonce: [u8; 32],
    mut clock: impl FnMut() -> u64,
) -> Result<TerminalPlan, Error> {
    if expected_sequence == 0 || nonce == [0; 32] {
        return Err(Error::Binding);
    }
    let live = resolve(db, uid, expected, run, decoder, &mut clock, true).await?;
    let receipt = live.receipt().ok_or(Error::Busy)?;
    let (outcome, observed_ms) = receipt.terminal().ok_or(Error::Busy)?;
    let state = terminal_state(outcome)?;
    if store_text && state != RunState::Completed {
        return Err(Error::Binding);
    }
    let text_digest = if store_text {
        Some(completed_digest(&live)?)
    } else {
        None
    };
    let now = clock();
    let route = live.route().clone();
    let expires_ms = now
        .checked_add(60_000)
        .ok_or(Error::Binding)?
        .min(route.lease().deadline_ms)
        .min(route.account().valid_until_ms)
        .min(route.negotiated().valid_until_ms);
    if observed_ms > now || now >= expires_ms {
        return Err(Error::Binding);
    }
    let mut h = Sha256::new();
    h.update(b"rustollama/f01/native-terminal/v1");
    h.update(nonce);
    for id in [
        expected.session.as_str(),
        expected.run.as_str(),
        expected.account.id.as_str(),
        route.native().as_str(),
        receipt.turn().as_str(),
        route.connection().as_str(),
    ] {
        h.update((id.len() as u64).to_le_bytes());
        h.update(id.as_bytes());
    }
    for n in [
        expected.account.epoch,
        expected_sequence,
        expected.capability_revision,
        expected.runtime_generation,
        observed_ms,
        now,
        expires_ms,
    ] {
        h.update(n.to_le_bytes());
    }
    h.update(expected.capability_hash);
    h.update(expected.profile_root);
    h.update(route.lease().worker.epoch);
    h.update(route.lease().worker.id.to_le_bytes());
    h.update([
        match state {
            RunState::Completed => 1,
            RunState::Failed => 2,
            RunState::Cancelled => 3,
            _ => 0,
        },
        u8::from(store_text),
    ]);
    if let Some(d) = text_digest {
        h.update(d);
    }
    Ok(TerminalPlan {
        expected: expected.clone(),
        route,
        turn: receipt.turn().clone(),
        state,
        observed_ms,
        expected_sequence,
        store_text,
        text_digest,
        digest: h.finalize().into(),
        created_ms: now,
        expires_ms,
    })
}
/// Single transaction for completed text and canonical terminal, after
/// exact native receipt persistence. Uncertain writes require reconciliation.
pub async fn persist_terminal<A: Authority, S: AnchorStore>(
    db: &Instance,
    uid: u32,
    plan: TerminalPlan,
    confirmation: PromptConfirmation,
    run: &mut ActiveRun<'_, A, S>,
    decoder: &Decoder,
    mut clock: impl FnMut() -> u64,
) -> Result<ImportedHistory, Error> {
    let now = clock();
    if !prompt_confirmation_valid(
        plan.digest,
        plan.created_ms,
        plan.expires_ms,
        now,
        &confirmation,
    ) {
        return Err(Error::Binding);
    }
    let live = resolve(db, uid, &plan.expected, run, decoder, &mut clock, true).await?;
    let matches = |l: &LiveUsage| -> Result<bool, Error> {
        let r = l.receipt().ok_or(Error::Binding)?;
        let (o, at) = r.terminal().ok_or(Error::Binding)?;
        Ok(l.route() == &plan.route
            && r.turn() == &plan.turn
            && at == plan.observed_ms
            && terminal_state(o)? == plan.state
            && (!plan.store_text || Some(completed_digest(l)?) == plan.text_digest))
    };
    if !matches(&live)? {
        return Err(Error::Binding);
    }
    persist_receipt(db, uid, &plan.expected, run, decoder, &live, &mut clock)
        .await
        .map_err(|_| Error::ReconciliationRequired)?;
    let at = clock();
    let fresh = run.review_live_usage(at, decoder)?;
    if at < now || at >= plan.expires_ms || !matches(&fresh)? {
        return Err(Error::Binding);
    }
    let entries: Vec<_> = if plan.store_text {
        fresh
            .public_text()
            .iter()
            .map(|m| HistoryDraft {
                id: m.id(),
                role: MessageRole::Assistant,
                body: m.body(),
            })
            .collect()
    } else {
        Vec::new()
    };
    let terminal = ProviderTerminalDraft {
        expected_sequence: plan.expected_sequence,
        state: plan.state,
        native_observed_ms: plan.observed_ms,
        expires_ms: plan.expires_ms,
    };
    let sequences = tokio::time::timeout(
        std::time::Duration::from_millis(plan.expires_ms - at),
        db.append_provider_terminal(
            uid,
            &plan.expected.session,
            &plan.route.binding().selection().scope.conversation,
            &plan.expected.account,
            plan.expected.capability_revision,
            plan.route.native().as_str(),
            &plan.expected.run,
            plan.turn.as_str(),
            &entries,
            terminal,
            &mut clock,
        ),
    )
    .await
    .map_err(|_| Error::ReconciliationRequired)?
    .map_err(|_| Error::ReconciliationRequired)?;
    let after = clock();
    if after < at || after >= plan.expires_ms {
        return Err(Error::ReconciliationRequired);
    }
    Ok(ImportedHistory {
        messages: sequences.len(),
        omitted: fresh.omitted_public_text(),
        last_sequence: sequences.last().copied(),
    })
}

/// Metadata receipt for an explicitly reviewed local history copy.
#[derive(Debug, Serialize)]
pub struct ImportedHistory {
    pub messages: usize,
    pub omitted: usize,
    pub last_sequence: Option<u64>,
}
/// Copy only the complete independently reviewed native history revision.
/// No raw reasoning/tool output, provider replay or implicit transfer.
/// Preserve deterministic message IDs.
pub async fn import_reviewed_history<A: Authority, S: AnchorStore>(
    db: &Instance,
    uid: u32,
    expected: &ExpectedBinding,
    run: &mut ActiveRun<'_, A, S>,
    decoder: &Decoder,
    mut clock: impl FnMut() -> u64,
) -> Result<ImportedHistory, Error> {
    let usage = resolve(db, uid, expected, run, decoder, &mut clock, true).await?;
    let now = clock();
    let route = run.review_text_route(now, decoder)?;
    if &route != usage.route() {
        return Err(Error::Binding);
    }
    let (review, batch) = run.history_text(now).ok_or(Error::Busy)?;
    if review.local_session != expected.session
        || &review.lease != route.lease()
        || &review.connection != route.connection()
        || &review.binding != &route.segment().thread
        || &review.native != route.native()
        || !review.confirmed_local_copy
    {
        return Err(Error::Binding);
    }
    let expires = review.expires_ms.min(route.lease().deadline_ms);
    let entries: Vec<_> = batch
        .messages()
        .iter()
        .map(|message| HistoryDraft {
            id: &message.id,
            role: match message.role {
                pg::codex::wire_v2::history_text::Role::User => MessageRole::User,
                pg::codex::wire_v2::history_text::Role::Assistant => MessageRole::Assistant,
            },
            body: message.body(),
        })
        .collect();
    let omitted = batch.omitted_messages();
    let at = clock();
    if at < now || at >= expires {
        return Err(Error::Binding);
    }
    let sequences = tokio::time::timeout(
        std::time::Duration::from_millis(expires - at),
        db.append_provider_history(
            uid,
            &expected.session,
            &route.binding().selection().scope.conversation,
            &expected.account,
            expected.capability_revision,
            route.native().as_str(),
            &entries,
            at,
        ),
    )
    .await
    .map_err(|_| Error::ReconciliationRequired)??;
    let final_now = clock();
    if final_now < at || final_now >= expires {
        return Err(Error::ReconciliationRequired);
    }
    Ok(ImportedHistory {
        messages: sequences.len(),
        omitted,
        last_sequence: sequences.last().copied(),
    })
}

/// Frozen explicit maintenance review. Does not grant a worker or dispatch.
pub struct ManualCompactPlan {
    expected: ExpectedBinding,
    route: RetainedRoute,
    maintenance: RunId,
    // A proposed local run, not an admitted run or provider effect.
    deferred: Option<ai_domain::CorrelationId>,
    digest: [u8; 32],
    created_ms: u64,
    expires_ms: u64,
}
impl ManualCompactPlan {
    pub fn digest(&self) -> [u8; 32] {
        self.digest
    }
    pub fn expires_ms(&self) -> u64 {
        self.expires_ms
    }
}
#[derive(Debug, Serialize)]
pub struct CompactPreview {
    pub account: String,
    pub session: String,
    pub model: String,
    pub maintenance_run: String,
    pub expires_ms: u64,
    pub occupied_context_tokens: Option<u64>,
}
#[derive(Debug, Serialize)]
pub struct CompactResult {
    pub outcome: &'static str,
    pub before: Option<u64>,
    pub after: Option<u64>,
    pub completed_ms: u64,
    pub runtime_generation: u64,
    pub requires_terminal_record: bool,
}
async fn retained_binding(
    db: &Instance,
    uid: u32,
    expected: &ExpectedBinding,
    route: &RetainedRoute,
    maintenance: &RunId,
    now: u64,
) -> Result<(), Error> {
    retained_binding_inner(db,uid,expected,route,maintenance,now,true).await
}
async fn retained_binding_inner(
    db:&Instance,uid:u32,expected:&ExpectedBinding,route:&RetainedRoute,
    maintenance:&RunId,now:u64,admitted:bool,
)->Result<(),Error>{
    let scope=retained_owner_binding(db,uid,expected,route,now).await?;
    if maintenance==&expected.run
        ||route.retention.segment.thread.binding().capabilities().compaction!=ai_domain::Support::Supported{
        return Err(Error::Binding);
    }
    let link=db.run_session(uid,maintenance).await?;
    if admitted{
        let link=link.ok_or(Error::Scope)?;
        if link.session!=expected.session||link.conversation!=scope.conversation
            ||link.project.as_ref().is_none_or(|p|p.workspace!=scope.workspace||p.project!=scope.project){
            return Err(Error::Scope);
        }
    }else if link.is_some(){return Err(Error::Binding);}
    Ok(())
}
/// Shared canonical check for the exact retained native owner, independent
/// of whether compaction is supported or an offer is present.
async fn retained_owner_binding(
    db:&Instance,uid:u32,expected:&ExpectedBinding,route:&RetainedRoute,now:u64,
)->Result<ai_persistence::BrowserSessionScope,Error>{
    let scope = db
        .browser_session_scope(uid, &expected.session)
        .await?
        .ok_or(Error::Scope)?;
    let selection = route.retention.segment.thread.binding().selection();
    if route.retention.previous.run != expected.run
        || selection.scope.owner != scope.owner
        || selection.scope.workspace != scope.workspace
        || selection.scope.project.as_ref() != Some(&scope.project)
        || selection.scope.conversation != scope.conversation
        || selection.account.provider.as_str() != "codex"
        || selection.account.account.as_str() != expected.account.id
        || selection.account.owner != scope.owner
        || route.account.key != selection.account
        || route.retention.segment.generation != expected.runtime_generation
        || route.mapping.profile != expected.profile_root
        || route.negotiated.revision != expected.negotiation
        || route.account.billing != pg::Billing::Subscription
    {
        return Err(Error::Binding);
    }
    let link=db.run_session(uid,&expected.run).await?.ok_or(Error::Scope)?;
    if link.session!=expected.session||link.conversation!=scope.conversation
        ||link.project.as_ref().is_none_or(|p|p.workspace!=scope.workspace||p.project!=scope.project){
        return Err(Error::Scope);
    }
    let saved = db
        .inspect_provider_session(uid, &expected.session, now)
        .await?
        .ok_or(Error::Binding)?;
    if saved.state != ProviderSessionState::Saved
        || saved.provider != ProviderKind::Codex
        || saved.binding.account != expected.account
        || saved.binding.capability_revision != expected.capability_revision
        || saved.binding.thread_ref != route.native.as_str()
        || saved.binding.created_ms > now
    {
        return Err(Error::Binding);
    }
    let account = db
        .provider_account(uid, &expected.account)
        .await?
        .ok_or(Error::Binding)?;
    if expected.account.epoch != 1
        || account.revoked_ms.is_some()
        || account.bound_ms > now
        || account.provider != ProviderKind::Codex
        || account.billing != BillingKind::Subscription
        || !db.is_latest_provider_epoch(uid, &expected.account).await?
    {
        return Err(Error::Binding);
    }
    let c = db
        .current_provider_capability(uid, &expected.account, now)
        .await?
        .ok_or(Error::Binding)?;
    if !capability_matches(
        &c,
        expected.capability_revision,
        expected.capability_hash,
        now,
    ) {
        return Err(Error::Binding);
    }
    Ok(scope)
}
/// Prepare a confirmed maintenance operation for an already registered
/// separate F01 run. No context occupancy is inferred from cumulative tokens.
pub async fn prepare_manual_compact<A: Authority, S: AnchorStore>(
    db: &Instance,
    uid: u32,
    expected: &ExpectedBinding,
    maintenance: RunId,
    run: &mut ActiveRun<'_, A, S>,
    decoder: &Decoder,
    nonce: [u8; 32],
    clock: impl FnMut() -> u64,
) -> Result<(ManualCompactPlan, CompactPreview), Error> {
    prepare_manual_compact_inner(db,uid,expected,maintenance,run,decoder,nonce,None,clock).await
}
#[allow(clippy::too_many_arguments)]
async fn prepare_manual_compact_inner<A:Authority,S:AnchorStore>(
    db:&Instance,uid:u32,expected:&ExpectedBinding,maintenance:RunId,
    run:&mut ActiveRun<'_,A,S>,decoder:&Decoder,nonce:[u8;32],
    deferred:Option<ai_domain::CorrelationId>,mut clock:impl FnMut()->u64,
)->Result<(ManualCompactPlan,CompactPreview),Error>{
    if nonce == [0; 32] {
        return Err(Error::Binding);
    }
    let before = clock();
    let route = run.review_retained_route(before, decoder)?;
    retained_binding_inner(db,uid,expected,&route,&maintenance,before,deferred.is_none()).await?;
    let now = clock();
    if now < before || run.review_retained_route(now, decoder)? != route {
        return Err(Error::Binding);
    }
    let expires = now
        .checked_add(60_000)
        .ok_or(Error::Binding)?
        .min(route.account.valid_until_ms)
        .min(route.negotiated.valid_until_ms);
    if now >= expires {
        return Err(Error::Binding);
    }
    let mut h = Sha256::new();
    h.update(b"rustollama/f01/manual-compact/v1");
    h.update(nonce);
    if let Some(correlation)=&deferred{
        h.update(b"deferred-admission");
        h.update((correlation.as_str().len() as u64).to_le_bytes());
        h.update(correlation.as_str().as_bytes());
    }
    for id in [
        expected.session.as_str(),
        expected.run.as_str(),
        maintenance.as_str(),
        expected.account.id.as_str(),
        route.native.as_str(),
        expected.negotiation.as_str(),
    ] {
        h.update((id.len() as u64).to_le_bytes());
        h.update(id.as_bytes());
    }
    h.update(route.retention.checkpoint);
    h.update(route.retention.segment.history);
    h.update(route.retention.segment.workspace_revision);
    h.update(route.retention.segment.policy_revision);
    h.update(route.retention.previous.worker.epoch);
    h.update(route.retention.previous.worker.id.to_le_bytes());
    h.update(route.release);
    h.update(expected.profile_root);
    h.update(expected.capability_hash);
    for n in [
        expected.account.epoch,
        expected.runtime_generation,
        expected.capability_revision,
        now,
        expires,
    ] {
        h.update(n.to_le_bytes());
    }
    let digest = h.finalize().into();
    let preview = CompactPreview {
        account: expected.account.id.clone(),
        session: expected.session.as_str().into(),
        model: route
            .retention
            .segment
            .thread
            .binding()
            .selection()
            .model
            .as_str()
            .into(),
        maintenance_run: maintenance.as_str().into(),
        expires_ms: expires,
        occupied_context_tokens: None,
    };
    Ok((
        ManualCompactPlan {
            expected: expected.clone(),
            route,
            maintenance,
            deferred,
            digest,
            created_ms: now,
            expires_ms: expires,
        },
        preview,
    ))
}
/// Consume the explicit confirmation; use the existing native Gate/Book
/// maintenance route with independent host reviews. Never retry ambiguous I/O.
pub async fn compact_saved<A: Authority + pg::lifecycle::process::compact::Host, S: AnchorStore>(
    db: &Instance,
    uid: u32,
    plan: ManualCompactPlan,
    confirmation: PromptConfirmation,
    run: &mut ActiveRun<'_, A, S>,
    gate: &mut pg::compaction::Gate,
    access: pg::lifecycle::AccessReview,
    resume: pg::lifecycle::sessions::ResumeReview,
    decoder: &Decoder,
    timeout_ms: u64,
    mut clock: impl FnMut() -> u64,
    review: impl FnOnce(
        &pg::lifecycle::process::reuse::Retention,
        &pg::lifecycle::Lease,
    ) -> Result<
        (
            pg::lifecycle::process::reuse::Review,
            pg::compaction::Live,
            pg::compaction::Review,
        ),
        pg::lifecycle::process::Error,
    >,
) -> Result<CompactResult, Error> {
    let now = clock();
    if !prompt_confirmation_valid(
        plan.digest,
        plan.created_ms,
        plan.expires_ms,
        now,
        &confirmation,
    ) {
        return Err(Error::Binding);
    }
    let fresh = run.review_retained_route(now, decoder)?;
    if fresh != plan.route
        || resume.segment != fresh.retention.segment
        || resume.native != fresh.mapping
        || access.binding != *fresh.retention.segment.thread.binding()
    {
        return Err(Error::Binding);
    }
    retained_binding(db, uid, &plan.expected, &fresh, &plan.maintenance, now).await?;
    let at = clock();
    if at < now || at >= plan.expires_ms || run.review_retained_route(at, decoder)? != fresh {
        return Err(Error::Binding);
    }
    let expires = plan.expires_ms;
    let budget = timeout_ms.min(expires - at);
    if budget == 0 {
        return Err(Error::Binding);
    }
    let event = run
        .compact_manual(
            gate,
            plan.maintenance.clone(),
            access,
            resume,
            fresh.account.clone(),
            fresh.negotiated.clone(),
            decoder,
            budget,
            &mut clock,
            |retention, lease| {
                if retention != &fresh.retention {
                    return Err(pg::lifecycle::process::Error::Review);
                }
                let (reuse, live, mut approved) = review(retention, lease)?;
                if approved.plan.trigger != pg::compaction::Trigger::Manual
                    || approved.plan.action != Some(pg::compaction::Action::Compact)
                    || !approved.confirmed
                {
                    return Err(pg::lifecycle::process::Error::Review);
                }
                approved.expires_ms = approved.expires_ms.min(expires);
                Ok((reuse, live, approved))
            },
        )
        .await
        .map_err(|_| Error::ReconciliationRequired)?;
    let after = clock();
    let route = run
        .review_retained_route(after, decoder)
        .map_err(|_| Error::ReconciliationRequired)?;
    if after < at
        || after >= expires
        || route.retention.previous.run != plan.maintenance
        || route.native != fresh.native
        || route.mapping.checkpoint == fresh.mapping.checkpoint
    {
        return Err(Error::ReconciliationRequired);
    }
    let saved = db
        .inspect_provider_session(uid, &plan.expected.session, after)
        .await
        .map_err(|_| Error::ReconciliationRequired)?
        .ok_or(Error::ReconciliationRequired)?;
    if saved.state != ProviderSessionState::Saved
        || saved.binding.account != plan.expected.account
        || saved.binding.thread_ref != route.native.as_str()
        || saved.binding.capability_revision != plan.expected.capability_revision
    {
        return Err(Error::ReconciliationRequired);
    }
    use pg::compaction::Outcome::*;
    Ok(CompactResult {
        outcome: match event.outcome {
            Completed => "completed",
            CompletedUnmeasured => "completed_unmeasured",
            NoReduction => "no_reduction",
            Configured => "configured",
            AppliedDifferent => "applied_different",
            FailedClean => "failed_clean",
            Unknown => "unknown",
            Reconciled => "reconciled",
        },
        before: event.before,
        after: event.after,
        completed_ms: event.at_ms,
        runtime_generation: route.retention.segment.generation,
        requires_terminal_record: true,
    })
}

/// Returns redacted observations without network traffic or secret references.
pub async fn read<A: Authority, S: AnchorStore>(
    db: &Instance,
    uid: u32,
    expected: &ExpectedBinding,
    run: &mut ActiveRun<'_, A, S>,
    decoder: &Decoder,
    mut clock: impl FnMut() -> u64,
) -> Result<UsageView, Error> {
    let usage = resolve(db, uid, expected, run, decoder, &mut clock, true).await?;
    Ok(project(&usage, expected))
}

/// The selected owner sends one existing account/rateLimits request. No
/// implicit retries, account switching or polling; the owner polls its
/// normal event stream and read() projects the accepted result afterwards.
pub async fn refresh<A: Authority, S: AnchorStore>(
    db: &Instance,
    uid: u32,
    expected: &ExpectedBinding,
    run: &mut ActiveRun<'_, A, S>,
    decoder: &Decoder,
    timeout_ms: u64,
    mut clock: impl FnMut() -> u64,
) -> Result<Ticket, Error> {
    let usage = resolve(db, uid, expected, run, decoder, &mut clock, true).await?;
    if !usage.refresh_available {
        return Err(Error::Busy);
    }
    Ok(run
        .refresh_reviewed_quota(usage.route(), decoder, timeout_ms, clock)
        .await?)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use ai_domain::EvidenceId;
    #[test]
    fn exact_saved_prompt_confirmation_cannot_replay_after_expiry() {
        let mut c = PromptConfirmation {
            digest: [1; 32],
            confirmed: true,
            reviewed_ms: 11,
        };
        assert!(prompt_confirmation_valid([1; 32], 10, 20, 11, &c));
        assert!(!prompt_confirmation_valid([1; 32], 10, 20, 20, &c));
        assert!(!prompt_confirmation_valid([2; 32], 10, 20, 11, &c));
        assert!(!prompt_confirmation_valid([1; 32], 10, 20, 10, &c));
        c.reviewed_ms = 9;
        assert!(!prompt_confirmation_valid([1; 32], 10, 20, 11, &c));
        c.reviewed_ms = 11;
        c.confirmed = false;
        assert!(!prompt_confirmation_valid([1; 32], 10, 20, 11, &c));
    }
    #[test]
    fn capability_revision_digest_and_time_are_all_required() {
        let c = CapabilityRecord {
            revision: 3,
            hash: [5; 32],
            adapter_version: "pinned".into(),
            observed_ms: 10,
            expires_ms: Some(20),
        };
        assert!(capability_matches(&c, 3, [5; 32], 10));
        assert!(capability_matches(&c, 3, [5; 32], 19));
        assert!(!capability_matches(&c, 3, [5; 32], 20));
        assert!(!capability_matches(&c, 3, [5; 32], 9));
        assert!(!capability_matches(&c, 4, [5; 32], 15));
        assert!(!capability_matches(&c, 3, [6; 32], 15));
        assert!(!capability_matches(&c, 3, [0; 32], 15));
    }
    #[test]
    fn observations_never_turn_unknown_into_zero_or_clamp_percent() {
        assert_eq!(count(&Observation::Unknown), Count::Unknown);
        assert_eq!(count(&Observation::NotApplicable), Count::NotApplicable);
        let evidence = EvidenceId::parse("test").unwrap();
        assert_eq!(
            count(&Observation::Reported {
                value: 0,
                evidence: evidence.clone()
            }),
            Count::Reported(0)
        );
        assert_eq!(
            count(&Observation::Reported {
                value: 125,
                evidence
            }),
            Count::Reported(125)
        );
    }
}
