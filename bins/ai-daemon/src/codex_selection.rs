//! Explicit account selection and no-transfer switching for the principal
//! Codex owner. This composes existing F01, F18 and protected journal APIs;
//! never creates a provider process or grants a run from a selected label.
use ai_domain::{EvidenceId, SessionId};
use ai_persistence::{
    BillingKind, BrowserSessionScope, CapabilityRecord, Instance, ProviderAccountKey, ProviderKind,
    StoreError,
};
use ai_provider_gateway as pg;
use pg::codex::{
    checkpoint::Anchor,
    profile_journal::{
        AnchorStore, Error as JournalError, Journal, ManualSwitchReview, SelectionReview,
    },
};
use pg::credential_broker::host;
use pg::credential_vault::OsStore;
use pg::lifecycle::{
    Error as LifeError, Pool,
    sessions::{Book, Kind, Segment},
};
use pg::{AccountKey, Billing, Mode, Negotiated, Scope, Selection, ThreadOrigin};

#[derive(Debug)]
pub enum Error {
    Persistence(StoreError),
    Broker(host::Error),
    Journal(JournalError),
    Lifecycle(LifeError),
    Review,
    Busy,
}
impl From<StoreError> for Error {
    fn from(e: StoreError) -> Self {
        Self::Persistence(e)
    }
}
impl From<host::Error> for Error {
    fn from(e: host::Error) -> Self {
        Self::Broker(e)
    }
}
impl From<JournalError> for Error {
    fn from(e: JournalError) -> Self {
        Self::Journal(e)
    }
}
impl From<LifeError> for Error {
    fn from(e: LifeError) -> Self {
        Self::Lifecycle(e)
    }
}

/// Independent canonical mapping of the negotiated capabilities at
/// admission; the caller must produce this from verified host observations.
pub struct CapabilityReview {
    pub revision: u64,
    pub digest: [u8; 32],
    pub negotiation: pg::NegotiationId,
}
fn capability_matches(
    c: &CapabilityRecord,
    r: &CapabilityReview,
    n: &Negotiated,
    now: u64,
) -> bool {
    r.revision > 0
        && r.digest != [0; 32]
        && c.revision == r.revision
        && c.hash == r.digest
        && r.digest == crate::canonical_provider::negotiation_digest(n)
        && r.negotiation == n.revision
        && c.observed_ms <= now
        && c.expires_ms.is_none_or(|t| t > now)
        && now < n.valid_until_ms
}
fn scope_matches(s: &BrowserSessionScope, target: &Scope) -> bool {
    s.owner == target.owner
        && s.workspace == target.workspace
        && Some(&s.project) == target.project.as_ref()
        && s.conversation == target.conversation
}
fn fresh_target(s: &Segment) -> bool {
    s.generation == 1 && matches!(s.thread.origin(), ThreadOrigin::New)
}
fn no_workers(pool: &Pool, account: &AccountKey) -> bool {
    !pool
        .views()
        .iter()
        .any(|w| &w.thread.binding().selection().account == account)
        && !pool
            .retired()
            .any(|w| &w.account == account && w.reconciliation.is_none())
}
async fn verify_target<B: OsStore>(
    db: &Instance,
    uid: u32,
    session: &SessionId,
    key: &ProviderAccountKey,
    broker: &mut host::Service<B>,
    journal: &Journal,
    store: &mut impl AnchorStore,
    pool: &Pool,
    target: &Segment,
    review: &SelectionReview,
    negotiated: &Negotiated,
    capability: &CapabilityReview,
    clock: &mut impl FnMut() -> u64,
) -> Result<(), Error> {
    let scope = db
        .browser_session_scope(uid, session)
        .await?
        .ok_or(Error::Review)?;
    let selection: &Selection = target.thread.binding().selection();
    if key.epoch != 1
        || !db.is_latest_provider_epoch(uid, key).await?
        || !scope_matches(&scope, &selection.scope)
        || selection.account.owner != scope.owner
        || selection.account.provider.as_str() != "codex"
        || selection.account.account.as_str() != key.id
        || selection.mode != Mode::NativeAgent
        || target.thread.binding().billing() != Billing::Subscription
        || review.snapshot.key != selection.account
        || review.scope != selection.scope
        || review.policy != target.policy_revision
        || negotiated.account != selection.account
        || !review.confirmed
        || !db.unused_provider_session(uid, session).await?
    {
        return Err(Error::Review);
    }
    let saved = db.provider_account(uid, key).await?.ok_or(Error::Review)?;
    if saved.provider != ProviderKind::Codex
        || saved.billing != BillingKind::Subscription
        || saved.revoked_ms.is_some()
    {
        return Err(Error::Review);
    }
    let observed = clock();
    let current = db
        .current_provider_capability(uid, key, observed)
        .await?
        .ok_or(Error::Review)?;
    let inventory = broker
        .account_inventory(observed, &selection.account, 0)
        .await?;
    if !db.is_latest_provider_epoch(uid, key).await?
        || db.provider_account(uid, key).await?.as_ref() != Some(&saved)
        || !db.unused_provider_session(uid, session).await?
    {
        return Err(Error::Review);
    }
    let now = clock();
    if now < observed
        || saved.bound_ms > now
        || !capability_matches(&current, capability, negotiated, now)
        || inventory.account != selection.account
        || inventory.revoked
        || !inventory.available
        || broker.dispatch_held()
        || !no_workers(pool, &selection.account)
    {
        return Err(Error::Review);
    }
    target
        .thread
        .binding()
        .revalidate(&review.snapshot, negotiated, now)
        .map_err(|_| Error::Review)?;
    journal.review_idle_selection(store, now, review)?;
    crate::canonical_auth::review_codex_epoch(db, journal, store, review, key, now)
        .await.map_err(|_| Error::Review)?;
    let checked = clock();
    if checked < now { return Err(Error::Review); }
    crate::canonical_auth::check_native_broker(broker, &selection.account, checked)
        .await.map_err(|_| Error::Review)?;
    let final_now = clock();
    if final_now < checked { return Err(Error::Review); }
    journal.review_idle_selection(store, final_now, review)?;
    target.thread.binding().revalidate(&review.snapshot, negotiated, final_now)
        .map_err(|_| Error::Review)?;
    Ok(())
}

/// Select a first account for a new conversation segment. A fresh logical
/// session must already exist in F01. No native reference is invented.
/// The selection is only in Book until a real admission and native binding.
pub async fn select_new<B: OsStore>(
    db: &Instance,
    uid: u32,
    session: &SessionId,
    key: &ProviderAccountKey,
    broker: &mut host::Service<B>,
    journal: &Journal,
    store: &mut impl AnchorStore,
    pool: &mut Pool,
    book: &mut Book,
    target: Segment,
    review: &SelectionReview,
    negotiated: &Negotiated,
    capability: &CapabilityReview,
    evidence: EvidenceId,
    mut clock: impl FnMut() -> u64,
) -> Result<(), Error> {
    if !fresh_target(&target) || evidence == review.evidence {
        return Err(Error::Review);
    }
    verify_target(
        db, uid, session, key, broker, journal, store, pool, &target, review, negotiated,
        capability, &mut clock,
    )
    .await?;
    if !db.is_latest_provider_epoch(uid, key).await?
        || !db.unused_provider_session(uid, session).await?
    {
        return Err(Error::Review);
    }
    let checked = clock();
    crate::canonical_auth::check_native_broker(broker, &review.snapshot.key, checked)
        .await.map_err(|_| Error::Review)?;
    let now = clock();
    if now < checked { return Err(Error::Review); }
    journal.review_idle_selection(store, now, review)?;
    target
        .thread
        .binding()
        .revalidate(&review.snapshot, negotiated, now)
        .map_err(|_| Error::Review)?;
    if book.view(&review.scope).is_some() {
        return Err(Error::Busy);
    }
    book.register(pool, now, target, evidence, true)?;
    Ok(())
}

/// Old native binding stays historical and immutable. The new logical
/// session remains unbound until the actual native thread is established.
/// The supplied old native reference must come from the trusted owner
/// checkpoint, not a UI assertion. No context or credentials transfer.
pub async fn switch<B: OsStore>(
    db: &Instance,
    uid: u32,
    source_session: &SessionId,
    source_key: &ProviderAccountKey,
    source_native: &pg::codex::NativeThreadRef,
    target_session: &SessionId,
    target_key: &ProviderAccountKey,
    broker: &mut host::Service<B>,
    journal: &mut Journal,
    store: &mut impl AnchorStore,
    pool: &mut Pool,
    book: &mut Book,
    review: &ManualSwitchReview,
    negotiated: &Negotiated,
    capability: &CapabilityReview,
    mut clock: impl FnMut() -> u64,
) -> Result<Anchor, Error> {
    let h = &review.handoff;
    let a = h.source.thread.binding().selection();
    let b = h.target.thread.binding().selection();
    if source_session == target_session
        || source_key == target_key
        || h.kind != Kind::Switch
        || !h.confirmed
        || !h.selected.is_empty()
        || a.scope != b.scope
        || a.account == b.account
        || source_key.epoch != 1
        || a.account.provider.as_str() != "codex"
        || a.account.account.as_str() != source_key.id
        || a.account.owner != a.scope.owner
    {
        return Err(Error::Review);
    }
    let source_scope = db
        .browser_session_scope(uid, source_session)
        .await?
        .ok_or(Error::Review)?;
    if !scope_matches(&source_scope, &a.scope) {
        return Err(Error::Review);
    }
    let previous = db
        .inspect_provider_session(uid, source_session, clock())
        .await?
        .ok_or(Error::Review)?;
    if previous.provider != ProviderKind::Codex
        || previous.binding.account != *source_key
        || previous.binding.thread_ref != source_native.as_str()
    {
        return Err(Error::Review);
    }
    let source_account = db
        .provider_account(uid, source_key)
        .await?
        .ok_or(Error::Review)?;
    let inventory = broker.account_inventory(clock(), &a.account, 0).await?;
    if source_account.provider != ProviderKind::Codex
        || source_account.billing != BillingKind::Subscription
        || inventory.account != a.account
        || !db.is_latest_provider_epoch(uid, source_key).await?
        || source_account.revoked_ms.is_some() != inventory.revoked
        || !inventory.available
        || !no_workers(pool, &a.account)
    {
        return Err(Error::Review);
    }
    verify_target(
        db,
        uid,
        target_session,
        target_key,
        broker,
        journal,
        store,
        pool,
        &h.target,
        &review.target,
        negotiated,
        capability,
        &mut clock,
    )
    .await?;
    if !db.is_latest_provider_epoch(uid, target_key).await?
        || !db.unused_provider_session(uid, target_session).await?
        || db.provider_account(uid, source_key).await?.as_ref() != Some(&source_account)
    {
        return Err(Error::Review);
    }
    let checked = clock();
    crate::canonical_auth::check_native_broker(broker, &review.target.snapshot.key, checked)
        .await.map_err(|_| Error::Review)?;
    let now = clock();
    if now < checked || now >= h.expires_ms || !no_workers(pool, &a.account) {
        return Err(Error::Review);
    }
    // The existing journal transaction also verifies generation, source
    // checkpoint review, current Book, empty target, and durable anchor.
    Ok(journal.commit_manual_switch(store, pool, book, now, review, negotiated)?)
}
