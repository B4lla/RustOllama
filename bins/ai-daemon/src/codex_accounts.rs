//! Authenticated principal-local account facade. The storage lease and
//! exact UID/owner are checked before calling the real broker and OAuth
//! driver. No direct public IPC, token export or automatic account fallback.
use ai_domain::{EvidenceId, OwnerId};
use ai_persistence::{Instance, StoreError};
use ai_provider_gateway::{
    AccountId, AccountKey, Negotiated,
    codex::{checkpoint::Anchor, profile_journal::{AnchorStore, Journal, ManualSwitchReview, RemovalReview}, wire_v2},
    credential_broker::host::{Clock, Service, codex_accounts::{self, AccountEntry, AccountPage, enrollment}},
    credential_vault::OsStore,
    lifecycle::{Pool, sessions::Book, process::{cgroup, logout, onboarding}},
};
use tokio::sync::watch;

#[derive(Debug)]
pub enum Error { Storage(StoreError), Account(codex_accounts::Error), Principal }
impl From<StoreError> for Error {
    fn from(e: StoreError) -> Self { Self::Storage(e) }
}
impl From<codex_accounts::Error> for Error {
    fn from(e: codex_accounts::Error) -> Self { Self::Account(e) }
}

/// Own the existing Instance lease borrow during the account operation.
/// Only a trusted OS identity adapter may supply uid.
pub struct Accounts<'a, B, S> {
    db: &'a mut Instance,
    uid: u32,
    owner: OwnerId,
    service: &'a mut Service<B>,
    journal: &'a mut Journal,
    store: &'a mut S,
    pool: &'a mut Pool,
}
impl<'a, B: OsStore, S: AnchorStore> Accounts<'a, B, S> {
    pub async fn attach(db: &'a mut Instance, uid: u32, owner: OwnerId,
        service: &'a mut Service<B>, journal: &'a mut Journal, store: &'a mut S,
        pool: &'a mut Pool,
    ) -> Result<Self, Error> {
        if !db.local_owner_matches(uid, &owner).await? { return Err(Error::Principal); }
        Ok(Self { db, uid, owner, service, journal, store, pool })
    }
    async fn review_owner(&self, account: Option<&AccountKey>) -> Result<(), Error> {
        if account.is_some_and(|key| key.owner != self.owner || key.provider.as_str() != "codex")
            || !self.db.local_owner_matches(self.uid, &self.owner).await? {
            return Err(Error::Principal);
        }
        Ok(())
    }
    pub async fn page(&mut self, after: Option<&AccountId>, limit: usize) -> Result<AccountPage, Error> {
        self.review_owner(None).await?;
        Ok(self.service.codex_account_page(self.journal, self.store, &self.owner, after, limit).await?)
    }
    pub async fn enroll<H: onboarding::Host>(&mut self, clock: &impl Clock,
        request: enrollment::Request, decoder: &wire_v2::Decoder, host: &mut H,
        cancel: &watch::Receiver<bool>, progress: &watch::Sender<enrollment::Progress>,
    ) -> Result<AccountEntry, Error> {
        self.review_owner(Some(&request.prepared.review().account)).await?;
        Ok(self.service.enroll_codex(self.journal, self.store, self.pool, clock,
            request, decoder, host, cancel, progress).await?)
    }
    pub async fn switch(&mut self, book: &mut Book, clock: &impl Clock,
        review: &ManualSwitchReview, negotiated: &Negotiated,
    ) -> Result<Anchor, Error> {
        self.review_owner(Some(&review.target.snapshot.key)).await?;
        Ok(self.service.switch_codex_profile(self.journal, self.store, self.pool, book,
            clock, review, negotiated).await?)
    }
    pub async fn revoke_idle(&mut self, clock: &impl Clock, account: &AccountKey,
        generation: u64, confirmed: bool, evidence: &EvidenceId,
    ) -> Result<Anchor, Error> {
        self.review_owner(Some(account)).await?;
        Ok(self.service.revoke_idle_codex_profile(self.journal, self.store, self.pool,
            clock, account, generation, confirmed, evidence).await?)
    }
    pub async fn logout(&mut self, clock: &impl Clock, prepared: logout::Prepared,
        decoder: &wire_v2::Decoder, host: &mut impl logout::Host,
        timeout_ms: u64, group: cgroup::Group,
    ) -> Result<EvidenceId, Error> {
        self.review_owner(Some(&prepared.review().account)).await?;
        Ok(self.service.logout_codex_with_cgroup(self.journal, self.store, self.pool,
            clock, prepared, decoder, host, timeout_ms, group).await?)
    }
    pub async fn remove(&mut self, clock: &impl Clock, review: &RemovalReview) -> Result<Anchor, Error> {
        self.review_owner(Some(&review.account)).await?;
        Ok(self.service.remove_codex_profile(self.journal, self.store, self.pool, clock, review).await?)
    }
}
