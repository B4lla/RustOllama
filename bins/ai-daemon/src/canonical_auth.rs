//! Trusted local composition of native provider journals and F01 account
//! epochs. No caller-supplied IPC identity, password, token or fallback API.
use crate::canonical_provider::{self, Review};
use ai_domain::EvidenceId;
use ai_persistence::{
    Instance, ProviderAccountKey, ProviderKind, ProviderSessionState, StoreError,
};
use ai_provider_gateway::{
    AccountKey, AccountState, Billing, Scope,
    claude::manual::authorization::{AccountObservation, Authority, Pin},
    codex::{
        checkpoint::RestoreReview,
        profile_journal::{AnchorStore, Journal, SelectionReview, Status, View},
        wire_v2,
    },
    lifecycle::{
        Pool,
        process::{cgroup, logout},
        sessions::{Book, Segment},
    },
};
use sha2::{Digest, Sha256};

#[derive(Debug)]
pub enum Error {
    Store(StoreError),
    Journal(ai_provider_gateway::codex::profile_journal::Error),
    Provider(canonical_provider::Error),
    Claude(ai_provider_gateway::claude::manual::authorization::Error),
    Logout(logout::Error),
    Mismatch,
    Broker(ai_provider_gateway::credential_broker::host::Error),
    PartialRevocation {
        broker_fenced: bool,
        journal_fenced: bool,
    },
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("native provider authentication lifecycle refused")
    }
}
impl std::error::Error for Error {}
impl From<StoreError> for Error {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}
impl From<ai_provider_gateway::codex::profile_journal::Error> for Error {
    fn from(e: ai_provider_gateway::codex::profile_journal::Error) -> Self {
        Self::Journal(e)
    }
}
impl From<canonical_provider::Error> for Error {
    fn from(e: canonical_provider::Error) -> Self {
        Self::Provider(e)
    }
}
impl From<ai_provider_gateway::claude::manual::authorization::Error> for Error {
    fn from(e: ai_provider_gateway::claude::manual::authorization::Error) -> Self {
        Self::Claude(e)
    }
}
impl From<logout::Error> for Error {
    fn from(e: logout::Error) -> Self {
        Self::Logout(e)
    }
}
type Result<T> = std::result::Result<T, Error>;
fn field(h: &mut Sha256, b: &[u8]) {
    h.update((b.len() as u64).to_be_bytes());
    h.update(b);
}
fn account_digest(key: &AccountKey, provider: &str, generation: u64) -> Result<Sha256> {
    if key.provider.as_str() != provider || generation == 0 {
        return Err(Error::Mismatch);
    }
    let mut h = Sha256::new();
    h.update(b"rustollama/f01/native-login/v1");
    for s in [
        key.owner.as_str(),
        key.provider.as_str(),
        key.account.as_str(),
    ] {
        field(&mut h, s.as_bytes());
    }
    h.update(generation.to_be_bytes());
    Ok(h)
}
fn codex_proof(key: &AccountKey, v: &View, generation: u64) -> Result<[u8; 32]> {
    let mut h = account_digest(key, "codex", generation)?;
    let identity = v.identity.ok_or(Error::Mismatch)?;
    for value in [v.profile, v.release, v.schema, v.policy, identity] {
        if value == [0; 32] {
            return Err(Error::Mismatch);
        }
        field(&mut h, &value);
    }
    Ok(h.finalize().into())
}
fn claude_proof(o: &AccountObservation) -> Result<[u8; 32]> {
    ai_provider_gateway::claude::manual::authorization::native_account_proof(o)
        .map_err(Error::Claude)
}
async fn owner(db: &Instance, key: &AccountKey) -> Result<u32> {
    let uid = ai_ipc::linux::local_uid().map_err(|_| Error::Mismatch)?;
    if db.local_owner_id(uid).await?.as_ref() != Some(&key.owner) {
        return Err(Error::Mismatch);
    }
    Ok(uid)
}
pub(super) async fn scope(db: &Instance, key: &AccountKey, s: &Scope) -> Result<u32> {
    let uid = owner(db, key).await?;
    if s.owner != key.owner {
        return Err(Error::Mismatch);
    }
    let (who, p) = db
        .live_subagent_scope(uid, &s.conversation)
        .await?
        .ok_or(Error::Mismatch)?;
    if who != s.owner || p.workspace != s.workspace || Some(&p.project) != s.project.as_ref() {
        return Err(Error::Mismatch);
    }
    Ok(uid)
}
fn codex_review(
    journal: &Journal,
    store: &mut impl AnchorStore,
    r: &SelectionReview,
    now: u64,
) -> Result<View> {
    journal.require_published(store)?;
    let v = journal.view(&r.snapshot.key)?.ok_or(Error::Mismatch)?;
    validate_codex_view(&v, r, now)?;
    Ok(v)
}
fn validate_codex_view(v: &View, r: &SelectionReview, now: u64) -> Result<()> {
    if r.snapshot.key.provider.as_str() != "codex"
        || r.snapshot.scope != r.scope
        || r.snapshot.state != AccountState::Active
        || r.snapshot.billing != Billing::Subscription
        || now >= r.snapshot.valid_until_ms
        || r.observed_ms > now
        || now >= r.expires_ms
        || r.expires_ms.saturating_sub(r.observed_ms) > 60_000
        || !r.confirmed
        || !r.registry_verified
        || !r.official_route_verified
        || !r.zero_additional_api_cost
        || v.status != Status::Ready
        || v.held
        || v.generation != r.generation
        || v.profile != r.profile
        || v.identity != Some(r.identity)
        || v.release != r.release
        || v.policy != r.policy
    {
        return Err(Error::Mismatch);
    }
    Ok(())
}
/// Call after the existing JournalLogin.finish and independent registry
/// readback complete. Unpublished/staged/uncertain enrollment cannot bind F01.
pub async fn register_codex(
    db: &Instance,
    journal: &Journal,
    store: &mut impl AnchorStore,
    review: &SelectionReview,
    expected_epoch: u64,
    now: u64,
) -> Result<ProviderAccountKey> {
    let v = codex_review(journal, store, review, now)?;
    register_codex_view(db, &v, review, expected_epoch, now).await
}
pub(super) async fn register_codex_view(
    db: &Instance,
    v: &View,
    review: &SelectionReview,
    expected_epoch: u64,
    now: u64,
) -> Result<ProviderAccountKey> {
    validate_codex_view(v, review, now)?;
    let key = &review.snapshot.key;
    let uid = scope(db, key, &review.scope).await?;
    let proof = codex_proof(key, v, v.generation)?;
    Ok(db
        .record_native_provider_account(
            uid,
            key.account.as_str(),
            ProviderKind::Codex,
            expected_epoch,
            proof,
            now,
        )
        .await?)
}
async fn match_codex(
    db: &Instance,
    uid: u32,
    key: &AccountKey,
    epoch: &ProviderAccountKey,
    v: &View,
    generation: u64,
) -> Result<ai_persistence::ProviderAccountSummary> {
    if epoch.id != key.account.as_str() {
        return Err(Error::Mismatch);
    }
    db.match_native_provider_account(
        uid,
        epoch,
        ProviderKind::Codex,
        codex_proof(key, v, generation)?,
    )
    .await?
    .ok_or(Error::Mismatch)
}
/// Local metadata only. ReadyProfile does not assert live login, quota,
/// entitlement or permission to launch. F01 remains the account catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CodexAccountState {
    ReadyProfile, Held, Revoked, LoggedOut, Removed, Unavailable, ReconciliationRequired,
}
#[derive(Debug, serde::Serialize)]
pub struct CodexAccountView {
    pub account: String,
    pub epoch: u64,
    pub generation: Option<u64>,
    pub state: CodexAccountState,
    pub observed_ms: u64,
}
fn catalog_state(saved_revoked: bool, broker_revoked: bool, available: bool,
    profile: Option<&View>, proof_matches: bool) -> CodexAccountState {
    use CodexAccountState::*;
    if saved_revoked != broker_revoked || !proof_matches { return ReconciliationRequired; }
    let Some(p) = profile else { return ReconciliationRequired; };
    match (saved_revoked, p.status, p.held) {
        (true, Status::Revoked | Status::LoggingOut, _) => Revoked,
        (true, Status::LoggedOut, false) => LoggedOut,
        (true, Status::Removed, false) => Removed,
        (false, Status::Ready, false) if available => ReadyProfile,
        (false, Status::Ready, false) => Unavailable,
        (false, Status::InUse | Status::Parked, true) => Held,
        _ => ReconciliationRequired,
    }
}
/// Correlate the existing F01, F18 and published native journal, with no
/// mutation or independent account registry.
pub async fn inspect_codex_account<B: ai_provider_gateway::credential_vault::OsStore>(
    db: &Instance,
    broker: &mut ai_provider_gateway::credential_broker::host::Service<B>,
    journal: &Journal,
    store: &mut impl AnchorStore,
    epoch: &ProviderAccountKey,
    mut clock: impl FnMut() -> std::result::Result<u64, ai_provider_gateway::credential_broker::host::Error>,
) -> Result<CodexAccountView> {
    let uid = ai_ipc::linux::local_uid().map_err(|_| Error::Mismatch)?;
    let owner = db.local_owner_id(uid).await?.ok_or(Error::Mismatch)?;
    let saved = db.provider_account(uid, epoch).await?.ok_or(Error::Mismatch)?;
    if epoch.epoch != 1 || saved.provider != ProviderKind::Codex
        || saved.billing != ai_persistence::BillingKind::Subscription
        || !db.is_latest_provider_epoch(uid, epoch).await? {
        return Err(Error::Mismatch);
    }
    let key = AccountKey {
        owner,
        provider: ai_provider_gateway::ProviderId::parse("codex").map_err(|_| Error::Mismatch)?,
        account: ai_provider_gateway::AccountId::parse(&epoch.id).map_err(|_| Error::Mismatch)?,
    };
    let before = clock().map_err(Error::Broker)?;
    journal.require_published(store)?;
    let profile = journal.view(&key)?;
    let mut proof_matches = false;
    if let Some(p) = &profile {
        // Original enrollment proof is generation one; tombstones retain
        // the original identity. Do not invent later enrollment epochs.
        match match_codex(db, uid, &key, epoch, p, 1).await {
            Ok(row) => { proof_matches = row == saved; }
            Err(Error::Mismatch) => {}
            Err(error) => return Err(error),
        }
        if saved.revoked_ms.is_none() && proof_matches {
            let receipt = journal.published_registration_receipt(store, &key)?;
            let registry = crate::native_registration::Registry::open(db).await;
            proof_matches = p.generation == 1
                && receipt.as_ref().zip(registry.as_ref().ok())
                    .is_some_and(|(receipt, registry)| registry.verify_catalog_view(&key, receipt, p).is_ok());
        }
    }
    let observed = clock().map_err(Error::Broker)?;
    if observed < before { return Err(Error::Mismatch); }
    let inventory = broker.account_inventory(observed, &key, 0).await.map_err(Error::Broker)?;
    if inventory.account != key
        || db.provider_account(uid, epoch).await?.as_ref() != Some(&saved)
        || !db.is_latest_provider_epoch(uid, epoch).await? {
        return Err(Error::Mismatch);
    }
    journal.require_published(store)?;
    if journal.view(&key)? != profile { return Err(Error::Mismatch); }
    let now = clock().map_err(Error::Broker)?;
    if now < observed || saved.bound_ms > now || saved.revoked_ms.is_some_and(|at| at > now) {
        return Err(Error::Mismatch);
    }
    Ok(CodexAccountView {
        account: epoch.id.clone(), epoch: epoch.epoch,
        generation: profile.as_ref().map(|p| p.generation),
        state: catalog_state(saved.revoked_ms.is_some(), inventory.revoked,
            inventory.available && !broker.dispatch_held(), profile.as_ref(), proof_matches),
        observed_ms: observed,
    })
}

/// Verify the exact selected native generation against the latest live F01
/// epoch. Historical, replaced or non-subscription records cannot be used.
pub async fn review_codex_epoch(
    db: &Instance,
    journal: &Journal,
    store: &mut impl AnchorStore,
    selection: &SelectionReview,
    epoch: &ProviderAccountKey,
    now: u64,
) -> Result<()> {
    let v = codex_review(journal, store, selection, now)?;
    review_codex_view_epoch(db, &v, selection, epoch, now).await
}

/// Shared F01 readback for an already reviewed anchored native view.
/// Never inserts, renews or changes an account.
pub(super) async fn review_codex_view_epoch(
    db: &Instance,
    v: &View,
    selection: &SelectionReview,
    epoch: &ProviderAccountKey,
    now: u64,
) -> Result<()> {
    validate_codex_view(v, selection, now)?;
    let key = &selection.snapshot.key;
    let uid = scope(db, key, &selection.scope).await?;
    let record = match_codex(db, uid, key, epoch, v, v.generation).await?;
    if record.revoked_ms.is_some()
        || record.bound_ms > now
        || record.billing != ai_persistence::BillingKind::Subscription
        || !db.is_latest_provider_epoch(uid, epoch).await?
    {
        return Err(Error::Mismatch);
    }
    Ok(())
}

/// Restore the existing checkpoint through the native journal's exact
/// restore gate. No new native process, thread, account or grant is created.
pub async fn reconnect_codex(
    db: &Instance,
    journal: &Journal,
    store: &mut impl AnchorStore,
    selection: &SelectionReview,
    review: &Review<'_>,
    revision: u64,
    checkpoint: &RestoreReview,
    segment: Segment,
    pool: &mut Pool,
    book: &mut Book,
    now: u64,
) -> Result<()> {
    let v = codex_review(journal, store, selection, now)?;
    let key = &selection.snapshot.key;
    let uid = scope(db, key, &selection.scope).await?;
    review_codex_epoch(db, journal, store, selection, review.account, now).await?;
    if review.profile != &selection.snapshot
        || &segment.thread != review.thread
        || checkpoint.generation != v.generation
    {
        return Err(Error::Mismatch);
    }
    canonical_provider::current(db, uid, review, revision, now).await?;
    let saved = db
        .inspect_provider_session(uid, review.session, now)
        .await?
        .ok_or(Error::Mismatch)?;
    if saved.state != ProviderSessionState::Saved
        || saved.binding.account != *review.account
        || saved.binding.capability_revision != revision
        || saved.binding.thread_ref != review.thread.id().as_str()
    {
        return Err(Error::Mismatch);
    }
    journal.require_published(store)?;
    journal.restore_checkpoint(
        now,
        checkpoint,
        segment,
        review.profile,
        review.negotiated,
        pool,
        book,
    )?;
    Ok(())
}
/// Fence canonical admission first, then the native journal. If the second
/// publication fails the F01 epoch stays revoked. Exact review can reconcile
/// a still-unpublished native fence, never restore the account to live.
async fn fence_codex(
    db: &Instance,
    journal: &Journal,
    store: &mut impl AnchorStore,
    key: &AccountKey,
    epoch: &ProviderAccountKey,
    generation: u64,
    now: u64,
    confirmed: bool,
) -> Result<bool> {
    if !confirmed {
        return Err(Error::Mismatch);
    }
    let uid = owner(db, key).await?;
    journal.require_published(store)?;
    let v = journal.view(key)?.ok_or(Error::Mismatch)?;
    let successor = generation.checked_add(1).ok_or(Error::Mismatch)?;
    let already = v.status == Status::Revoked && v.generation == successor;
    if !already
        && (v.generation != generation
            || !matches!(
                v.status,
                Status::Ready | Status::InUse | Status::Parked | Status::Uncertain
            ))
    {
        return Err(Error::Mismatch);
    }
    let record = match_codex(db, uid, key, epoch, &v, generation).await?;
    if !db.is_latest_provider_epoch(uid, epoch).await? {
        return Err(Error::Mismatch);
    }
    if record.bound_ms > now || record.revoked_ms.is_some_and(|at| at > now) {
        return Err(Error::Mismatch);
    }
    if record.revoked_ms.is_none() {
        db.revoke_provider_account(uid, epoch, now).await?;
    }
    Ok(already)
}
/// Local native journal fence, retained for the isolated laboratory host.
pub async fn revoke_codex(
    db: &Instance,
    journal: &mut Journal,
    store: &mut impl AnchorStore,
    key: &AccountKey,
    epoch: &ProviderAccountKey,
    generation: u64,
    now: u64,
    confirmed: bool,
    evidence: &EvidenceId,
) -> Result<()> {
    let already = fence_codex(db, journal, store, key, epoch, generation, now, confirmed).await?;
    if !already {
        journal.commit_revoke(store, now, key, generation, true, evidence)?;
    }
    Ok(())
}
// Always attempt emergency delivery even when durable revocation fails:
// verify() can itself queue emergency stops before returning an error.
async fn revoke_and_deliver<B: ai_provider_gateway::credential_vault::OsStore>(
    broker: &mut ai_provider_gateway::credential_broker::host::Service<B>,
    now: u64,
    key: &AccountKey,
) -> std::result::Result<
    Vec<ai_provider_gateway::credential_broker::Grant>,
    ai_provider_gateway::credential_broker::host::Error,
> {
    let revoked = broker.revoke_account(now, key).await;
    finish_revocation(revoked, || broker.deliver_registered_stops())
}
fn finish_revocation<T, E>(
    revoked: std::result::Result<T, E>,
    deliver: impl FnOnce() -> std::result::Result<(), E>,
) -> std::result::Result<T, E> {
    let delivered = deliver();
    match (revoked, delivered) {
        (Ok(value), Ok(())) => Ok(value),
        (Err(e), _) | (_, Err(e)) => Err(e),
    }
}
/// Principal-wide product revocation: exact current epoch first; then
/// attempt BOTH durable native/broker fences, including supervisor stops.
/// No rollback to a live account if either publication is uncertain.
pub async fn revoke_codex_with_broker<B: ai_provider_gateway::credential_vault::OsStore>(
    db: &Instance,
    journal: &mut Journal,
    store: &mut impl AnchorStore,
    broker: &mut ai_provider_gateway::credential_broker::host::Service<B>,
    key: &AccountKey,
    epoch: &ProviderAccountKey,
    generation: u64,
    now: u64,
    confirmed: bool,
    evidence: &EvidenceId,
) -> Result<Vec<ai_provider_gateway::credential_broker::Grant>> {
    let already = fence_codex(db, journal, store, key, epoch, generation, now, confirmed).await?;
    let stops = revoke_and_deliver(broker, now, key).await;
    let native = if already {
        Ok(())
    } else {
        journal
            .commit_revoke(store, now, key, generation, true, evidence)
            .map(|_| ())
    };
    match (stops, native) {
        (Ok(stops), Ok(())) => Ok(stops),
        (b, n) => Err(Error::PartialRevocation {
            broker_fenced: b.is_ok(),
            journal_fenced: n.is_ok(),
        }),
    }
}
/// Stop-only recovery of an uncertain native slot. No path to Ready.
/// The independent source must verify worker exit and resolved effects
/// after the principal-wide broker fence, not before it.
pub trait UncertainRecoverySource {
    fn review(
        &mut self,
        key: &AccountKey,
        generation: u64,
        anchor: ai_provider_gateway::codex::checkpoint::Anchor,
        now: u64,
    ) -> Result<ai_provider_gateway::codex::profile_journal::ReconcileReview>;
}
pub async fn reconcile_uncertain_codex<B: ai_provider_gateway::credential_vault::OsStore>(
    db: &Instance,
    journal: &mut Journal,
    store: &mut impl AnchorStore,
    broker: &mut ai_provider_gateway::credential_broker::host::Service<B>,
    key: &AccountKey,
    epoch: Option<&ProviderAccountKey>,
    source: &mut impl UncertainRecoverySource,
    confirmed: bool,
    mut clock: impl FnMut() -> u64,
) -> Result<()> {
    if !confirmed || key.provider.as_str() != "codex" {
        return Err(Error::Mismatch);
    }
    let uid = owner(db, key).await?;
    let anchor = journal.require_published(store)?;
    let v = journal.view(key)?.ok_or(Error::Mismatch)?;
    if v.status != Status::Uncertain {
        return Err(Error::Mismatch);
    }
    let now = clock();
    // Fresh onboarding slots may not yet have a canonical epoch. Never
    // silently treat an existing account as an unpublished onboarding.
    let first = ProviderAccountKey {
        id: key.account.as_str().into(),
        epoch: 1,
    };
    match epoch {
        Some(e) => {
            if e.id != first.id || !db.is_latest_provider_epoch(uid, e).await? {
                return Err(Error::Mismatch);
            }
            let row = match_codex(db, uid, key, e, &v, v.generation).await?;
            if row.bound_ms > now || row.revoked_ms.is_some_and(|at| at > now) {
                return Err(Error::Mismatch);
            }
            if row.revoked_ms.is_none() {
                db.revoke_provider_account(uid, e, now).await?;
            }
        }
        None => {
            if db.provider_account(uid, &first).await?.is_some() {
                return Err(Error::Mismatch);
            }
        }
    }
    let stops = revoke_and_deliver(broker, now, key)
        .await
        .map_err(Error::Broker)?;
    // Stop signals are not proof of process exit. Do not discard them and
    // reconcile in the same call; supervisor must resolve them first.
    if !stops.is_empty() {
        return Err(Error::Mismatch);
    }
    let before = clock();
    if before < now {
        return Err(Error::Mismatch);
    }
    let inventory = broker
        .account_inventory(before, key, 0)
        .await
        .map_err(Error::Broker)?;
    if inventory.account != *key || !inventory.revoked || broker.dispatch_held() {
        return Err(Error::Mismatch);
    }
    let revisions = broker.revisions();
    let review = source.review(key, v.generation, anchor, before)?;
    let observed = clock();
    if !recovery_window(before, observed)
        || review.account != *key
        || review.generation != v.generation
    {
        return Err(Error::Mismatch);
    }
    // The independent review may outlive authority changes. Recheck the
    // canonical fence and both broker anchors before publishing a terminal
    // native state; never treat an old review as authority for a new epoch.
    match epoch {
        Some(e) => {
            let row = match_codex(db, uid, key, e, &v, v.generation).await?;
            if !db.is_latest_provider_epoch(uid, e).await?
                || row.revoked_ms.is_none_or(|at| at > observed)
            {
                return Err(Error::Mismatch);
            }
        }
        None => {
            if db.provider_account(uid, &first).await?.is_some() {
                return Err(Error::Mismatch);
            }
        }
    }
    let inventory = broker
        .account_inventory(observed, key, 0)
        .await
        .map_err(Error::Broker)?;
    let after = clock();
    if after < observed
        || !recovery_window(before, after)
        || inventory.account != *key
        || !inventory.revoked
        || broker.dispatch_held()
        || broker.revisions() != revisions
        || journal.require_published(store)? != anchor
    {
        return Err(Error::Mismatch);
    }
    journal.commit_reconcile(store, after, &review)?;
    Ok(())
}
fn recovery_window(start: u64, end: u64) -> bool {
    end.checked_sub(start)
        .is_some_and(|elapsed| elapsed < 30_000)
}
/// Read actual anchored central authority without accessing secret bytes.
/// An allowed result is only a deny-list/availability gate, not evidence
/// of subscription entitlement or a fresh native login.
pub async fn check_native_broker<B: ai_provider_gateway::credential_vault::OsStore>(
    broker: &mut ai_provider_gateway::credential_broker::host::Service<B>,
    key: &AccountKey,
    now: u64,
) -> Result<()> {
    if !matches!(key.provider.as_str(), "codex" | "claude") {
        return Err(Error::Mismatch);
    }
    let inventory = broker
        .account_inventory(now, key, 0)
        .await
        .map_err(Error::Broker)?;
    if inventory.account != *key
        || inventory.revoked
        || !inventory.available
        || broker.dispatch_held()
    {
        return Err(Error::Mismatch);
    }
    Ok(())
}
/// Execute the existing dedicated Codex logout child only after BOTH durable
/// fences, with an independently reviewed cgroup gate and no held worker.
pub async fn logout_codex(
    db: &Instance,
    journal: &mut Journal,
    store: &mut impl AnchorStore,
    epoch: &ProviderAccountKey,
    original_generation: u64,
    prepared: logout::Prepared,
    decoder: &wire_v2::Decoder,
    host: &mut impl logout::Host,
    group: cgroup::Group,
    timeout_ms: u64,
    mut clock: impl FnMut() -> u64,
) -> Result<EvidenceId> {
    let now = clock();
    let r = prepared.review();
    let uid = owner(db, &r.account).await?;
    journal.require_published(store)?;
    let v = journal.view(&r.account)?.ok_or(Error::Mismatch)?;
    if v.status != Status::Revoked
        || v.held
        || v.generation != r.generation
        || original_generation.checked_add(1) != Some(v.generation)
        || v.profile != r.profile
        || v.identity != Some(r.identity)
        || v.release != r.release
        || v.schema != r.schema
        || v.policy != r.policy
    {
        return Err(Error::Mismatch);
    }
    let account = match_codex(db, uid, &r.account, epoch, &v, original_generation).await?;
    if account.revoked_ms.is_none_or(|at| at > now)
        || !db.is_latest_provider_epoch(uid, epoch).await?
    {
        return Err(Error::Mismatch);
    }
    Ok(logout::execute_with_cgroup(
        prepared, journal, store, decoder, host, timeout_ms, group, clock,
    )
    .await?)
}
/// Product logout requires a verified principal-wide broker fence as well
/// as the exact F01/native fences. A held dispatch cannot be ignored.
pub async fn logout_codex_with_broker<B: ai_provider_gateway::credential_vault::OsStore>(
    db: &Instance,
    journal: &mut Journal,
    store: &mut impl AnchorStore,
    broker: &mut ai_provider_gateway::credential_broker::host::Service<B>,
    epoch: &ProviderAccountKey,
    original_generation: u64,
    prepared: logout::Prepared,
    decoder: &wire_v2::Decoder,
    host: &mut impl logout::Host,
    group: cgroup::Group,
    timeout_ms: u64,
    mut clock: impl FnMut() -> u64,
) -> Result<EvidenceId> {
    let now = clock();
    let key = prepared.review().account.clone();
    let inventory = broker.account_inventory(now, &key, 0).await.map_err(Error::Broker)?;
    if inventory.account != key || !inventory.revoked || broker.dispatch_held() {
        return Err(Error::Mismatch);
    }
    let checked = clock();
    if checked < now || checked >= prepared.review().expires_ms {
        return Err(Error::Mismatch);
    }
    let evidence = logout_codex(
        db,
        journal,
        store,
        epoch,
        original_generation,
        prepared,
        decoder,
        host,
        group,
        timeout_ms,
        &mut clock,
    )
    .await?;
    let after = clock();
    if after < checked { return Err(Error::Mismatch); }
    let inventory = broker.account_inventory(after, &key, 0).await.map_err(Error::Broker)?;
    journal.require_published(store)?;
    let view = journal.view(&key)?.ok_or(Error::Mismatch)?;
    if inventory.account != key || !inventory.revoked || broker.dispatch_held()
        || view.status != Status::LoggedOut || view.held
        || original_generation.checked_add(2) != Some(view.generation)
    {
        return Err(Error::Mismatch);
    }
    Ok(evidence)
}
/// Claude login is human-driven in its isolated native profile. The existing
/// Authority must independently verify official login and no extra charge.
/// Do not infer identity or entitlement from CLI text.
pub async fn register_claude(
    db: &Instance,
    key: &AccountKey,
    requested_scope: &Scope,
    authority: &mut impl Authority,
    expected_epoch: u64,
    now: u64,
    confirmed: bool,
) -> Result<ProviderAccountKey> {
    register_claude_at(
        db,
        key,
        requested_scope,
        authority,
        expected_epoch,
        || now,
        now,
        confirmed,
    )
    .await
}
/// Native leases use the platform's monotonic clock; persisted account
/// epochs use the canonical host's wall clock. Do not compare the two.
pub async fn register_claude_at(
    db: &Instance,
    key: &AccountKey,
    requested_scope: &Scope,
    authority: &mut impl Authority,
    expected_epoch: u64,
    native_clock: impl FnOnce() -> u64,
    storage_now: u64,
    confirmed: bool,
) -> Result<ProviderAccountKey> {
    if !confirmed {
        return Err(Error::Mismatch);
    }
    let uid = scope(db, key, requested_scope).await?;
    let o = authority.current(key, requested_scope)?;
    if &o.verified.account.key != key || &o.verified.account.scope != requested_scope {
        return Err(Error::Mismatch);
    }
    let _pin = Pin::new(o.clone(), native_clock())?;
    Ok(db
        .record_native_provider_account(
            uid,
            key.account.as_str(),
            ProviderKind::Claude,
            expected_epoch,
            claude_proof(&o)?,
            storage_now,
        )
        .await?)
}
fn registration_window(
    native_before: u64,
    native_after: u64,
    observation: u64,
    storage_before: u64,
    storage_after: u64,
) -> bool {
    native_before <= observation && observation <= native_after
        && recovery_window(storage_before, storage_after)
}

/// Product registration of an already authenticated isolated Claude profile.
/// Separate native monotonic and durable clocks; the broker deny-list is
/// checked before and after independent login/entitlement observation.
pub async fn register_claude_with_broker<B: ai_provider_gateway::credential_vault::OsStore>(
    db: &Instance,
    broker: &mut ai_provider_gateway::credential_broker::host::Service<B>,
    key: &AccountKey,
    requested_scope: &Scope,
    authority: &mut impl Authority,
    expected_epoch: u64,
    mut native_clock: impl FnMut() -> u64,
    mut storage_clock: impl FnMut() -> Result<u64>,
    confirmed: bool,
) -> Result<ProviderAccountKey> {
    if !confirmed || key.provider.as_str() != "claude" {
        return Err(Error::Mismatch);
    }
    let uid = scope(db, key, requested_scope).await?;
    let before = storage_clock()?;
    check_native_broker(broker, key, before).await?;
    let native_before = native_clock();
    let observation = authority.current(key, requested_scope)?;
    let native_after = native_clock();
    let observed = storage_clock()?;
    if !registration_window(native_before, native_after, observation.observed_at_ms, before, observed)
        || &observation.verified.account.key != key
        || &observation.verified.account.scope != requested_scope
    {
        return Err(Error::Mismatch);
    }
    let pin = Pin::new(observation.clone(), native_after)?;
    check_native_broker(broker, key, observed).await?;
    if scope(db, key, requested_scope).await? != uid {
        return Err(Error::Mismatch);
    }
    let final_native = native_clock();
    let final_storage = storage_clock()?;
    if final_native < native_after || final_storage < observed
        || final_storage.saturating_sub(before) >= 30_000
    {
        return Err(Error::Mismatch);
    }
    pin.matches(&observation, final_native)?;
    Ok(db.record_native_provider_account(
        uid, key.account.as_str(), ProviderKind::Claude, expected_epoch,
        claude_proof(&observation)?, final_storage,
    ).await?)
}

/// Fresh native Claude observation and canonical account epoch are both
/// required before admission/reconnect. This does not start the native UI.
pub async fn review_claude(
    db: &Instance,
    key: &AccountKey,
    requested_scope: &Scope,
    authority: &mut impl Authority,
    epoch: &ProviderAccountKey,
    now: u64,
) -> Result<(Pin, AccountObservation)> {
    review_claude_at(db, key, requested_scope, authority, epoch, || now, now).await
}
pub async fn review_claude_at(
    db: &Instance,
    key: &AccountKey,
    requested_scope: &Scope,
    authority: &mut impl Authority,
    epoch: &ProviderAccountKey,
    native_clock: impl FnOnce() -> u64,
    storage_now: u64,
) -> Result<(Pin, AccountObservation)> {
    let o = authority.current(key, requested_scope)?;
    if &o.verified.account.key != key || &o.verified.account.scope != requested_scope {
        return Err(Error::Mismatch);
    }
    let pin = Pin::new(o.clone(), native_clock())?;
    check_claude_epoch(db, epoch, &o, storage_now).await?;
    Ok((pin, o))
}
/// Exact current canonical epoch and live scope, without reading secrets
/// or extending the native lease. This also fences superseded live epochs.
pub(super) async fn check_claude_epoch(
    db: &Instance,
    epoch: &ProviderAccountKey,
    previous: &AccountObservation,
    storage_now: u64,
) -> Result<()> {
    let key = &previous.verified.account.key;
    let uid = scope(db, key, &previous.verified.account.scope).await?;
    if epoch.id != key.account.as_str() {
        return Err(Error::Mismatch);
    }
    let a = db
        .match_native_provider_account(uid, epoch, ProviderKind::Claude, claude_proof(previous)?)
        .await?
        .ok_or(Error::Mismatch)?;
    if !db.is_latest_provider_epoch(uid, epoch).await?
        || a.revoked_ms.is_some()
        || a.bound_ms > storage_now
    {
        return Err(Error::Mismatch);
    }
    Ok(())
}
/// A previously reviewed native observation identifies the exact epoch even
/// when login has expired. Local fence only: supervisor stop and native
/// logout still require independent confirmation and cleanup.
pub async fn revoke_claude(
    db: &Instance,
    epoch: &ProviderAccountKey,
    previous: &AccountObservation,
    now: u64,
    confirmed: bool,
) -> Result<()> {
    if !confirmed {
        return Err(Error::Mismatch);
    }
    let key = &previous.verified.account.key;
    let uid = owner(db, key).await?;
    if epoch.id != key.account.as_str() {
        return Err(Error::Mismatch);
    }
    let a = db
        .match_native_provider_account(uid, epoch, ProviderKind::Claude, claude_proof(previous)?)
        .await?
        .ok_or(Error::Mismatch)?;
    if !db.is_latest_provider_epoch(uid, epoch).await?
        || a.bound_ms > now
        || a.revoked_ms.is_some_and(|at| at > now)
    {
        return Err(Error::Mismatch);
    }
    if a.revoked_ms.is_none() {
        db.revoke_provider_account(uid, epoch, now).await?;
    }
    Ok(())
}

/// Principal-wide Claude denial and stop signals, not native sign-out.
/// Local epoch stays revoked if broker persistence fails.
pub async fn revoke_claude_with_broker<B: ai_provider_gateway::credential_vault::OsStore>(
    db: &Instance,
    broker: &mut ai_provider_gateway::credential_broker::host::Service<B>,
    epoch: &ProviderAccountKey,
    previous: &AccountObservation,
    now: u64,
    confirmed: bool,
) -> Result<Vec<ai_provider_gateway::credential_broker::Grant>> {
    revoke_claude(db, epoch, previous, now, confirmed).await?;
    revoke_and_deliver(broker, now, &previous.verified.account.key)
        .await
        .map_err(Error::Broker)
}
#[cfg(test)]
mod tests {
    use super::*;
    use ai_domain::OwnerId;
    use ai_provider_gateway::{AccountId, ProviderId};
    #[test]
    fn revocation_always_attempts_stop_delivery_and_preserves_first_error() {
        let mut calls = 0;
        let result = finish_revocation(Err::<(), _>("fence"), || {
            calls += 1;
            Err("stop")
        });
        assert_eq!(result, Err("fence"));
        assert_eq!(calls, 1);
        assert_eq!(finish_revocation(Ok(7), || Err("stop")), Err("stop"));
        assert_eq!(finish_revocation(Ok(7), || Ok::<(), &str>(())), Ok(7));
    }
    #[test]
    fn registration_requires_fresh_observation_in_separate_clock_domains() {
        assert!(registration_window(10, 12, 11, 1_000_000, 1_000_001));
        assert!(!registration_window(10, 12, 9, 1_000_000, 1_000_001));
        assert!(!registration_window(10, 12, 13, 1_000_000, 1_000_001));
        assert!(!registration_window(12, 10, 11, 1_000_000, 1_000_001));
        assert!(!registration_window(10, 12, 11, 1_000_001, 1_000_000));
        assert!(!registration_window(10, 12, 11, 1_000_000, 1_030_000));
    }
    #[test]
    fn recovery_window_rejects_regression_and_expiry() {
        assert!(!recovery_window(100, 99));
        assert!(recovery_window(100, 100));
        assert!(recovery_window(100, 30_099));
        assert!(!recovery_window(100, 30_100));
        assert!(recovery_window(u64::MAX - 1, u64::MAX));
    }
    #[test]
    fn native_proof_is_account_generation_and_provider_specific()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let key = AccountKey {
            owner: OwnerId::parse("owner")?,
            provider: ProviderId::parse("codex")?,
            account: AccountId::parse("a")?,
        };
        let view = View {
            profile: [1; 32],
            release: [2; 32],
            schema: [3; 32],
            policy: [4; 32],
            identity: Some([5; 32]),
            generation: 1,
            status: Status::Ready,
            held: false,
        };
        let p = codex_proof(&key, &view, 1)?;
        assert_ne!(p, codex_proof(&key, &view, 2)?);
        let mut other = key.clone();
        other.account = AccountId::parse("b")?;
        assert_ne!(p, codex_proof(&other, &view, 1)?);
        other.provider = ProviderId::parse("claude")?;
        assert!(codex_proof(&other, &view, 1).is_err());
        assert!(codex_proof(&key, &view, 0).is_err());
        Ok(())
    }
}
