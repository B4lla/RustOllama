//! F01 metadata registration after the official Codex login receipt.
//! The existing onboarding authority still owns the claim, native registry,
//! physical isolation and final activation. No OAuth secret is copied.
use ai_domain::{EvidenceId, OwnerId};
use ai_persistence::{BillingKind, Instance, ProviderAccountKey, ProviderKind, StoreError};
use ai_provider_gateway as pg;
use pg::codex::{
    profile_journal::{AnchorStore, Error as JournalError, Journal, Status},
    wire_v2::Decoder,
};
use pg::lifecycle::process::{
    self,
    onboarding::{Host, JournalLogin, Registration},
};
use pg::lifecycle::{
    Pool,
    process::{cgroup, logout},
};
use pg::{AccountKey, credential_broker::host, credential_vault::OsStore};
use serde::Serialize;

#[derive(Debug)]
pub enum Error {
    Persistence(StoreError),
    Broker(host::Error),
    Journal(JournalError),
    Logout(logout::Error),
    Review,
    Busy,
    ReconciliationRequired,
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
impl From<logout::Error> for Error {
    fn from(e: logout::Error) -> Self {
        Self::Logout(e)
    }
}

/// Supplied by the existing independent native registrar, not by a client.
/// The opaque reference must already name the exact staged central record;
/// it is not an OAuth token, path, email or invented vault locator.
pub struct RegistryReview {
    pub account: AccountKey,
    pub profile: [u8; 32],
    pub identity: [u8; 32],
    pub claim: EvidenceId,
    pub receipt_evidence: EvidenceId,
    pub staged: EvidenceId,
    pub observed_ms: u64,
    pub expires_ms: u64,
}
fn check(registration: &Registration, review: &RegistryReview, owner: &OwnerId, now: u64) -> bool {
    let receipt = &registration.receipt;
    receipt.account() == &review.account
        && &review.account.owner == owner
        && review.account.provider.as_str() == "codex"
        && receipt.profile_root() == review.profile
        && receipt.identity() == review.identity
        && registration.claim == review.claim
        && receipt.evidence() == &review.receipt_evidence
        && receipt.verified_ms() <= review.observed_ms
        && review.observed_ms <= now
        && now < review.expires_ms
        && review.expires_ms.saturating_sub(review.observed_ms) <= 60_000
        && review
            .staged
            .as_str()
            .strip_prefix("reg-")
            .is_some_and(|s| {
                s.len() == 64
                    && s.bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
}
/// Stage the reviewed external registry receipt, not a live F01 account.
/// Canonical publication is a distinct step after native activation.
/// The host must independently read back the central record and anchor.
/// F18 revocation is permanent for the internal ID; no epoch recycling.
pub async fn stage<B: OsStore>(
    db: &Instance,
    uid: u32,
    broker: &mut host::Service<B>,
    registration: &Registration,
    review: &RegistryReview,
    mut clock: impl FnMut() -> u64,
) -> Result<EvidenceId, Error> {
    let owner = db.local_owner_id(uid).await?.ok_or(Error::Review)?;
    let checked = clock();
    if !check(registration, review, &owner, checked) {
        return Err(Error::Review);
    }
    let inventory = broker
        .account_inventory(checked, &review.account, 0)
        .await?;
    let now = clock();
    if now < checked || !check(registration, review, &owner, now) {
        return Err(Error::Review);
    }
    if inventory.revoked || !inventory.available || broker.dispatch_held() {
        return Err(Error::Review);
    }
    let key = ProviderAccountKey {
        id: review.account.account.as_str().to_owned(),
        epoch: 1,
    };
    if db.provider_account(uid, &key).await?.is_some() {
        return Err(Error::Review);
    }
    let final_now = clock();
    if final_now < now || !check(registration, review, &owner, final_now) {
        return Err(Error::ReconciliationRequired);
    }
    Ok(review.staged.clone())
}

/// Compose the official owner with the asynchronous external stage.
/// This no longer inserts a generic live F01 account before activation.
/// The native registrar must first durably stage the exact central mapping,
/// and Host::confirm_registration must independently read it back with the
/// published journal anchor. These host functions are not supplied here.
/// Caller must serialize the authority and retain its durable claim.
pub async fn finish<B: OsStore, H: Host, S: AnchorStore>(
    login: &mut JournalLogin<'_, H, S>,
    db: &mut Instance,
    uid: u32,
    broker: &mut host::Service<B>,
    register: impl std::ops::AsyncFnOnce(&Registration, u64) -> Result<RegistryReview, process::Error>,
    timeout_ms: u64,
    clock: impl Fn() -> u64,
) -> Result<(), process::Error> {
    let shared_clock = &clock;
    login
        .finish_async(timeout_ms, shared_clock, async move |registration, now| {
            // The receipt is produced only after verified exit. Do not expect
            // the UI or registrar to know its evidence ID before this callback.
            let review = register(registration, now).await?;
            stage(db, uid, broker, registration, &review, shared_clock)
                .await
                .map_err(|_| process::Error::Review)
        })
        .await
}

/// Only redacted state from F01, the protected profile journal and F18.
/// "Ready" is local metadata, never a current network-login assertion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountState {
    ReadyProfile,
    Held,
    Onboarding,
    Revoked,
    LoggedOut,
    Removed,
    Unavailable,
    ReconciliationRequired,
}
fn state(
    saved_revoked: bool,
    broker_revoked: bool,
    available: bool,
    status: Option<Status>,
    held: bool,
) -> AccountState {
    use AccountState::*;
    if saved_revoked != broker_revoked {
        return ReconciliationRequired;
    }
    if !available {
        return Unavailable;
    }
    match (saved_revoked, status, held) {
        (false, Some(Status::Ready), false) => ReadyProfile,
        (false, Some(Status::Enrolling | Status::RegistrationPending), true) => Onboarding,
        (false, Some(Status::InUse | Status::Parked), true) => Held,
        (true, Some(Status::Revoked | Status::LoggingOut), _) => Revoked,
        (true, Some(Status::LoggedOut), false) => LoggedOut,
        (true, Some(Status::Removed), false) => Removed,
        _ => ReconciliationRequired,
    }
}
#[derive(Debug, Serialize)]
pub struct AccountView {
    pub account: String,
    pub epoch: u64,
    pub generation: Option<u64>,
    pub state: AccountState,
    pub observed_ms: u64,
}

/// Resolve exactly one F01 account; don't trust labels, search results or
/// account selection as authority. Only the first epoch of each internal
/// Codex ID is supported by this native profile integration.
async fn account_key(
    db: &Instance,
    uid: u32,
    key: &ProviderAccountKey,
) -> Result<(AccountKey, bool), Error> {
    if key.epoch != 1 || !db.is_latest_provider_epoch(uid, key).await? {
        return Err(Error::Review);
    }
    let owner = db.local_owner_id(uid).await?.ok_or(Error::Review)?;
    let saved = db.provider_account(uid, key).await?.ok_or(Error::Review)?;
    if saved.provider != ProviderKind::Codex || saved.billing != BillingKind::Subscription {
        return Err(Error::Review);
    }
    let account = AccountKey {
        owner,
        provider: pg::ProviderId::parse("codex").map_err(|_| Error::Review)?,
        account: pg::AccountId::parse(&key.id).map_err(|_| Error::Review)?,
    };
    Ok((account, saved.revoked_ms.is_some()))
}
pub async fn inspect<B: OsStore>(
    db: &Instance,
    uid: u32,
    key: &ProviderAccountKey,
    broker: &mut host::Service<B>,
    journal: &Journal,
    store: &mut impl AnchorStore,
    now: u64,
) -> Result<AccountView, Error> {
    let (account, saved_revoked) = account_key(db, uid, key).await?;
    let inventory = broker.account_inventory(now, &account, 0).await?;
    journal.require_published(store)?;
    let profile = journal.view(&account)?;
    let available = inventory.available && !broker.dispatch_held();
    let status = state(
        saved_revoked,
        inventory.revoked,
        available,
        profile.as_ref().map(|p| p.status),
        profile.as_ref().is_some_and(|p| p.held),
    );
    Ok(AccountView {
        account: key.id.clone(),
        epoch: key.epoch,
        generation: profile.map(|p| p.generation),
        state: status,
        observed_ms: now,
    })
}

fn no_workers(pool: &Pool, account: &AccountKey) -> bool {
    !pool
        .views()
        .iter()
        .any(|w| &w.thread.binding().selection().account == account)
        && !pool.retired().any(|w| &w.account == account)
}
/// Confirmation and evidence must originate from the trusted principal
/// action. Revoke only an idle, unheld exact profile; running or uncertain
/// workers must go through the existing retirement coordinator instead.
pub struct RevokeReview {
    pub generation: u64,
    pub profile: [u8; 32],
    pub observed_ms: u64,
    pub expires_ms: u64,
    pub confirmed: bool,
    pub evidence: EvidenceId,
}
fn valid_review(r: &RevokeReview, now: u64) -> bool {
    r.confirmed
        && r.generation > 0
        && r.profile != [0; 32]
        && r.observed_ms <= now
        && now < r.expires_ms
        && r.expires_ms.saturating_sub(r.observed_ms) <= 60_000
}

/// First central F18 revocation, then F01 metadata, then local journal.
/// After the first effect any failure requires explicit reconciliation.
/// Do not retry the whole operation, erase credentials or claim logout.
/// The shared service signals registered grants; this path does not retire
/// physical workers, so it rejects any owned/retired worker for this account.
pub async fn revoke_idle<B: OsStore>(
    db: &mut Instance,
    uid: u32,
    key: &ProviderAccountKey,
    broker: &mut host::Service<B>,
    journal: &mut Journal,
    store: &mut impl AnchorStore,
    pool: &Pool,
    review: &RevokeReview,
    mut clock: impl FnMut() -> u64,
) -> Result<AccountView, Error> {
    let (account, saved_revoked) = account_key(db, uid, key).await?;
    let start = clock();
    let inventory = broker.account_inventory(start, &account, 0).await?;
    let now = clock();
    journal.require_published(store)?;
    let profile = journal.view(&account)?.ok_or(Error::Review)?;
    if now < start
        || !db.is_latest_provider_epoch(uid, key).await?
        || !valid_review(review, now)
        || saved_revoked
        || inventory.revoked
        || !inventory.available
        || broker.dispatch_held()
        || profile.generation != review.generation
        || profile.profile != review.profile
    {
        return Err(Error::Review);
    }
    if profile.status != Status::Ready || profile.held || !no_workers(pool, &account) {
        return Err(Error::Busy);
    }
    let stops = broker
        .revoke_account(now, &account)
        .await
        .map_err(|_| Error::ReconciliationRequired)?;
    // Registered workers outside this Pool may need to stop. Central
    // revocation is irreversible here; never continue to native logout.
    if !stops.is_empty() {
        return Err(Error::ReconciliationRequired);
    }
    let at = clock();
    if at < now || !valid_review(review, at) {
        return Err(Error::ReconciliationRequired);
    }
    let inventory = broker
        .account_inventory(at, &account, 0)
        .await
        .map_err(|_| Error::ReconciliationRequired)?;
    if !inventory.revoked {
        return Err(Error::ReconciliationRequired);
    }
    let bound = clock();
    if bound < at || !valid_review(review, bound) {
        return Err(Error::ReconciliationRequired);
    }
    if !db.is_latest_provider_epoch(uid, key).await? {
        return Err(Error::ReconciliationRequired);
    }
    db.revoke_provider_account(uid, key, bound)
        .await
        .map_err(|_| Error::ReconciliationRequired)?;
    let final_now = clock();
    if final_now < bound || !valid_review(review, final_now) {
        return Err(Error::ReconciliationRequired);
    }
    journal
        .commit_revoke(
            store,
            final_now,
            &account,
            review.generation,
            true,
            &review.evidence,
        )
        .map_err(|_| Error::ReconciliationRequired)?;
    inspect(db, uid, key, broker, journal, store, final_now)
        .await
        .map_err(|_| Error::ReconciliationRequired)
}

/// The official logout process can only be launched after matching F18,
/// F01 and published journal revocation. The existing physical host still
/// checks the exact profile, child tree, effects and credential readback.
pub async fn logout_revoked<B: OsStore, H: logout::Host, S: AnchorStore>(
    db: &Instance,
    uid: u32,
    key: &ProviderAccountKey,
    broker: &mut host::Service<B>,
    journal: &mut Journal,
    store: &mut S,
    pool: &Pool,
    prepared: logout::Prepared,
    decoder: &Decoder,
    authority: &mut H,
    group: cgroup::Group,
    timeout_ms: u64,
    mut clock: impl FnMut() -> u64,
) -> Result<EvidenceId, Error> {
    let (account, saved_revoked) = account_key(db, uid, key).await?;
    let now = clock();
    let inventory = broker.account_inventory(now, &account, 0).await?;
    journal.require_published(store)?;
    let profile = journal.view(&account)?.ok_or(Error::Review)?;
    let review = prepared.review();
    if !saved_revoked
        || !db.is_latest_provider_epoch(uid, key).await?
        || !inventory.revoked
        || !inventory.available
        || broker.dispatch_held()
        || profile.status != Status::Revoked
        || profile.held
        || !no_workers(pool, &account)
        || review.account != account
        || review.generation != profile.generation
        || review.profile != profile.profile
    {
        return Err(Error::Review);
    }
    Ok(logout::execute_with_cgroup(
        prepared, journal, store, decoder, authority, timeout_ms, group, clock,
    )
    .await?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_never_reports_ready_on_disagreement_or_uncertainty() {
        assert_eq!(
            state(false, false, true, Some(Status::Ready), false),
            AccountState::ReadyProfile
        );
        assert_eq!(
            state(false, false, true, Some(Status::RegistrationPending), true),
            AccountState::Onboarding
        );
        assert_eq!(
            state(false, false, true, Some(Status::InUse), true),
            AccountState::Held
        );
        assert_eq!(
            state(false, true, true, Some(Status::Ready), false),
            AccountState::ReconciliationRequired
        );
        assert_eq!(
            state(false, false, true, Some(Status::Ready), true),
            AccountState::ReconciliationRequired
        );
        assert_eq!(
            state(false, false, true, None, false),
            AccountState::ReconciliationRequired
        );
        assert_eq!(
            state(false, false, false, Some(Status::Ready), false),
            AccountState::Unavailable
        );
        assert_eq!(
            state(true, true, true, Some(Status::LoggedOut), false),
            AccountState::LoggedOut
        );
        assert_eq!(
            state(true, true, true, Some(Status::Uncertain), true),
            AccountState::ReconciliationRequired
        );
    }
}
