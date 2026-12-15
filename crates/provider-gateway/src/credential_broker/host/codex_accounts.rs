//! Principal-local account management over the existing Codex profile
//! journal and central Credential Broker. No token access, browser automation,
//! untrusted IPC inputs, provider fallback, or implicit account selection.
//! The daemon must own the exclusive F01 lease and serialize all consumers.
use super::{Clock, Error as BrokerHostError, JournalError, Service, OsStore};
use crate::{AccountId, AccountKey, Negotiated, ProviderId,
    codex::{checkpoint::Anchor, profile_journal::{self as profiles, AnchorStore, Journal,
        ManualSwitchReview, RemovalReview, SelectionReview, Status, View},
        wire_v2::{self, auth}},
    credential_broker::{Access, CredentialRef, Grant, Hash, Live, Operation},
    lifecycle::{Pool, process::logout, sessions::Book}};
use ai_domain::{EvidenceId, OwnerId};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Broker(BrokerHostError),
    Profile(profiles::Error),
    Logout(logout::Error),
    Enrollment(crate::lifecycle::process::Error),
    EnrollmentCancelled,
    Registry(crate::lifecycle::process::Error),
    /// The central revocation is durable; the local profile must be
    /// reconciled. This must not be presented as a completed logout.
    LocalAfterRevocation(profiles::Error),
    Stale,
    Busy,
    Denied,
}
impl From<BrokerHostError> for Error {
    fn from(e: BrokerHostError) -> Self { Self::Broker(e) }
}
impl From<JournalError> for Error {
    fn from(e: JournalError) -> Self { Self::Broker(e.into()) }
}
impl From<profiles::Error> for Error {
    fn from(e: profiles::Error) -> Self { Self::Profile(e) }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountEntry {
    pub account: AccountId,
    pub generation: u64,
    pub status: Status,
    pub held: bool,
    pub centrally_revoked: bool,
    /// Metadata only: a fresh authenticated selection review is mandatory.
    pub selectable: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountPage {
    pub entries: Vec<AccountEntry>,
    pub next_after: Option<AccountId>,
    pub broker_available: bool,
    pub dispatch_held: bool,
}

fn codex_key(owner: &OwnerId, account: AccountId) -> Result<AccountKey, Error> {
    Ok(AccountKey { owner: owner.clone(),
        provider: ProviderId::parse("codex").map_err(|_| Error::Denied)?, account })
}

// No provider identity or token bytes enter the locator. The credential
// broker keeps any already-known exact locator; do not rotate around a
// revoked locator or conflicting generation.
fn proposed_locator(account: &AccountKey, profile: Hash) -> Hash {
    let mut h = Sha256::new();
    for field in [b"rust-ai/codex-native-profile/v1".as_slice(),
        account.owner.as_str().as_bytes(), account.provider.as_str().as_bytes(),
        account.account.as_str().as_bytes(), profile.as_slice()] {
        h.update((field.len() as u64).to_le_bytes());
        h.update(field);
    }
    h.finalize().into()
}
fn idle(pool: &mut Pool, account: &AccountKey, now: u64) -> Result<(), Error> {
    pool.advance(now).map_err(|_| Error::Stale)?;
    if pool.views().iter().any(|w| &w.thread.binding().selection().account == account)
        || pool.retired().any(|r| &r.account == account && r.reconciliation.is_none())
    {
        return Err(Error::Busy);
    }
    Ok(())
}
fn check_access(access: &Access, live: &Live, selection: &SelectionReview,
    reference: &CredentialRef, now: u64) -> Result<(), Error> {
    let Operation::Native(native) = &access.operation else { return Err(Error::Denied); };
    let provider = live.provider.as_ref().ok_or(Error::Denied)?;
    if &live.access != access || &access.credential != reference
        || access.job.run != selection.run || access.job.scope != selection.scope
        || access.policy_revision != selection.policy
        || native.thread.binding().selection().account != selection.snapshot.key
        || provider.profile != selection.snapshot
        || !provider.native_use_authorized || !provider.zero_additional_cost_confirmed
    {
        return Err(Error::Denied);
    }
    native.thread.binding().revalidate(&provider.profile, &provider.negotiated, now)
        .map_err(|_| Error::Stale)
}

impl<B: OsStore> Service<B> {
    fn check_codex_owner(&self, account: &AccountKey) -> Result<(), Error> {
        self.check_account(account)?;
        if account.provider.as_str() != "codex" { return Err(Error::Denied); }
        Ok(())
    }

    /// Bounded account picker read model. An unavailable broker or an
    /// unresolved global native hold makes every entry non-selectable.
    /// No account identity, profile path, locator or credential is returned.
    pub async fn codex_account_page(&mut self, journal: &Journal, store: &mut impl AnchorStore,
        owner: &OwnerId, after: Option<&AccountId>, limit: usize,
    ) -> Result<AccountPage, Error> {
        if owner != self.broker.owner() { return Err(Error::Denied); }
        self.verify().await?;
        let rows = journal.list_accounts(store, owner, after, limit)?;
        let available = self.available();
        let held = self.dispatch_held() || !self.stop_registry.empty()?;
        let mut entries = Vec::with_capacity(rows.len());
        for row in rows {
            let key = codex_key(owner, row.account.clone())?;
            let view = journal.view(&key)?.ok_or(Error::Stale)?;
            let centrally_revoked = self.broker.account_revoked(&key);
            let locator_ok = self.broker.native_reference(&key, row.generation,
                proposed_locator(&key, view.profile)).is_ok();
            entries.push(AccountEntry {
                account: row.account, generation: row.generation, status: row.status,
                held: row.held, centrally_revoked,
                selectable: available && !held && !centrally_revoked && locator_ok
                    && row.status == Status::Ready && !row.held && view.identity.is_some(),
            });
        }
        journal.require_published(store)?;
        let next_after = if entries.len() == limit {
            entries.last().map(|row| row.account.clone())
        } else { None };
        Ok(AccountPage { entries, next_after, broker_available: available, dispatch_held: held })
    }

    fn ready_codex_reference(&self, journal: &Journal, store: &mut impl AnchorStore,
        now: u64, review: &SelectionReview) -> Result<(View, CredentialRef), Error> {
        self.check_codex_owner(&review.snapshot.key)?;
        if !self.available() || self.dispatch_held() || !self.stop_registry.empty()? {
            return Err(Error::Busy);
        }
        let view = journal.review_ready_profile(store, now, review)?;
        let reference = self.broker.native_reference(&review.snapshot.key, view.generation,
            proposed_locator(&review.snapshot.key, view.profile))?;
        Ok((view, reference))
    }

    /// Metadata-only credential reference for the explicitly selected
    /// Codex account. It is not a bearer grant and may not be sent over IPC.
    pub async fn select_codex_profile(&mut self, journal: &Journal, store: &mut impl AnchorStore,
        clock: &impl Clock, review: &SelectionReview,
    ) -> Result<CredentialRef, Error> {
        self.verify().await?;
        let now = clock.now_ms()?;
        let (_, reference) = self.ready_codex_reference(journal, store, now, review)?;
        Ok(reference)
    }

    /// Review and issue the actual broker grant for an exact Codex turn.
    /// The registered supervisor still has to redeem it and verify official
    /// native identity, prompt hash, containment and terminal evidence.
    /// Issuing a grant is not a journal reservation or physical launch.
    pub async fn issue_codex_turn(&mut self, journal: &Journal, store: &mut impl AnchorStore,
        clock: &impl Clock, selection: &SelectionReview, access: Access, live: &Live,
        evidence: EvidenceId, nonce: Hash, confirmed: bool,
    ) -> Result<Grant, Error> {
        if !confirmed || evidence == selection.evidence { return Err(Error::Denied); }
        self.verify().await?;
        let now = clock.now_ms()?;
        let anchor = journal.require_published(store)?;
        let (_, reference) = self.ready_codex_reference(journal, store, now, selection)?;
        check_access(&access, live, selection, &reference, now)?;
        let ttl = selection.expires_ms.min(selection.snapshot.valid_until_ms)
            .checked_sub(now).ok_or(Error::Stale)?;
        let reviewed = self.review(now, access.clone(), live, evidence, ttl).await?;
        self.verify().await?;
        let current = clock.now_ms()?;
        if current < now || journal.require_published(store)? != anchor {
            return Err(Error::Stale);
        }
        let (_, again) = self.ready_codex_reference(journal, store, current, selection)?;
        check_access(&access, live, selection, &again, current)?;
        let grant = self.issue(current, reviewed, live, nonce, true, false).await?;
        // Never hand a grant to the dispatcher if publication/clock changes
        // made the selected profile stale while the central write was pending.
        let check = (|| {
            let after = clock.now_ms()?;
            if after < current || after >= grant.expires_ms
                || journal.require_published(store)? != anchor {
                return Err(Error::Stale);
            }
            self.ready_codex_reference(journal, store, after, selection)?;
            check_access(&access, live, selection, &reference, after)
        })();
        if let Err(error) = check {
            let time = clock.now_ms().unwrap_or(current).max(current);
            if self.interrupt(time, &grant).await.is_err() { self.fail_closed(); }
            return Err(error);
        }
        Ok(grant)
    }

    /// Before launching an OAuth child, require a new unrevoked account ID
    /// and a verified local journal. The official onboarding host remains
    /// responsible for browser, registry identity and physical ownership.
    pub async fn check_codex_enrollment(&mut self, journal: &Journal,
        store: &mut impl AnchorStore, pool: &mut Pool, clock: &impl Clock,
        review: &auth::Review,
    ) -> Result<Anchor, Error> {
        self.check_codex_owner(&review.account)?;
        self.verify().await?;
        let now = clock.now_ms()?;
        if !self.available() || self.dispatch_held() || !self.stop_registry.empty()?
            || self.broker.account_revoked(&review.account)
            || !review.confirmed || !review.principal_local || !review.fresh_exclusive_profile
            || !review.no_active_runs || !review.official_config_verified
            || now < review.observed_ms || now >= review.expires_ms
            || review.expires_ms.saturating_sub(review.observed_ms) > 600_000
            || journal.view(&review.account)?.is_some()
        {
            return Err(Error::Denied);
        }
        idle(pool, &review.account, now)?;
        // Native authentication has its own exclusive OS child and profile
        // claim. Do not overlap it with any live native process or unresolved
        // retirement, even if the account ID is different.
        if !pool.views().is_empty() || pool.retired().any(|r| r.reconciliation.is_none()) {
            return Err(Error::Busy);
        }
        self.broker.native_reference(&review.account, 1,
            proposed_locator(&review.account, review.profile_root))?;
        Ok(journal.require_published(store)?)
    }

    /// Connect manual account switching to the verified broker. The source
    /// may be revoked; only the destination has to be currently eligible.
    /// Existing journal/Book code enforces no transfer and no active workers.
    pub async fn switch_codex_profile(&mut self, journal: &mut Journal,
        store: &mut impl AnchorStore, pool: &mut Pool, book: &mut Book,
        clock: &impl Clock, review: &ManualSwitchReview, negotiated: &Negotiated,
    ) -> Result<Anchor, Error> {
        self.verify().await?;
        let now = clock.now_ms()?;
        self.ready_codex_reference(journal, store, now, &review.target)?;
        self.check_codex_owner(&review.handoff.source.thread.binding().selection().account)?;
        Ok(journal.commit_manual_switch(store, pool, book, now, review, negotiated)?)
    }

    /// Recover only a previously published account switch; never reissue
    /// a grant, recreate native state or copy the previous transcript.
    pub async fn recover_codex_switch(&mut self, journal: &Journal,
        store: &mut impl AnchorStore, pool: &mut Pool, book: &mut Book,
        clock: &impl Clock, review: &ManualSwitchReview, negotiated: &Negotiated,
    ) -> Result<(), Error> {
        self.verify().await?;
        let now = clock.now_ms()?;
        self.ready_codex_reference(journal, store, now, &review.target)?;
        self.check_codex_owner(&review.handoff.source.thread.binding().selection().account)?;
        Ok(journal.recover_manual_switch(store, pool, book, now, review, negotiated)?)
    }

    /// Revoke an idle exact-generation account in the central broker first,
    /// then publish local revocation. No logout or credential deletion is
    /// inferred. Active/uncertain runs use the physical retirement path.
    /// If publication fails the central revocation remains effective.
    pub async fn revoke_idle_codex_profile(&mut self, journal: &mut Journal,
        store: &mut impl AnchorStore, pool: &mut Pool, clock: &impl Clock,
        account: &AccountKey, generation: u64, confirmed: bool, evidence: &EvidenceId,
    ) -> Result<Anchor, Error> {
        self.check_codex_owner(account)?;
        if !confirmed { return Err(Error::Denied); }
        self.verify().await?;
        let now = clock.now_ms()?;
        if self.dispatch_held() || !self.stop_registry.empty()? { return Err(Error::Busy); }
        idle(pool, account, now)?;
        let anchor = journal.require_published(store)?;
        let view = journal.view(account)?.ok_or(Error::Stale)?;
        if view.generation != generation || view.held || view.status != Status::Ready {
            return Err(Error::Stale);
        }
        if !self.broker.account_revoked(account) {
            self.revoke_account(now, account).await?;
        }
        // Verify readback of durable central revocation before local change.
        self.verify().await?;
        if !self.broker.account_revoked(account) { return Err(Error::Denied); }
        let after = clock.now_ms()?;
        if after < now { return Err(Error::LocalAfterRevocation(profiles::Error::Stale)); }
        let published = journal.require_published(store).map_err(Error::LocalAfterRevocation)?;
        if published != anchor { return Err(Error::LocalAfterRevocation(profiles::Error::Stale)); }
        journal.commit_revoke(store, after, account, generation, true, evidence)
            .map_err(Error::LocalAfterRevocation)
    }

    async fn revoked_codex_view(&mut self, journal: &Journal, store: &mut impl AnchorStore,
        pool: &mut Pool, clock: &impl Clock, account: &AccountKey,
        generation: u64, status: Status,
    ) -> Result<(u64, Anchor, View), Error> {
        self.check_codex_owner(account)?;
        self.verify().await?;
        let now = clock.now_ms()?;
        if self.dispatch_held() || !self.stop_registry.empty()? { return Err(Error::Busy); }
        if !self.broker.account_revoked(account) { return Err(Error::Denied); }
        idle(pool, account, now)?;
        let anchor = journal.require_published(store)?;
        let view = journal.view(account)?.ok_or(Error::Stale)?;
        if view.generation != generation || view.status != status || view.held {
            return Err(Error::Stale);
        }
        Ok((now, anchor, view))
    }

    async fn check_logout(&mut self, journal: &Journal, store: &mut impl AnchorStore,
        pool: &mut Pool, clock: &impl Clock, prepared: &logout::Prepared,
    ) -> Result<(), Error> {
        let r = prepared.review();
        let (now, _, view) = self.revoked_codex_view(journal, store, pool, clock,
            &r.account, r.generation, Status::Revoked).await?;
        if !r.valid_at(now) || view.profile != r.profile || view.identity != Some(r.identity)
            || view.release != r.release || view.schema != r.schema || view.policy != r.policy
        {
            return Err(Error::Stale);
        }
        Ok(())
    }

    // Only physical logout with the reviewed OS containment gate is exposed.
    // The central service is exclusively borrowed for the operation; a
    // supervisor must still independently attest identity, cleanup and exit.
    #[cfg(target_os = "linux")]
    pub async fn logout_codex_with_cgroup(&mut self, journal: &mut Journal,
        store: &mut impl AnchorStore, pool: &mut Pool, clock: &impl Clock,
        prepared: logout::Prepared, decoder: &wire_v2::Decoder, host: &mut impl logout::Host,
        timeout_ms: u64, group: crate::lifecycle::process::cgroup::Group,
    ) -> Result<EvidenceId, Error> {
        self.check_logout(journal, store, pool, clock, &prepared).await?;
        let account = prepared.review().account.clone();
        let evidence = logout::execute_with_cgroup(prepared, journal, store, decoder, host,
            timeout_ms, group, || clock.now_ms().unwrap_or(u64::MAX)).await.map_err(Error::Logout)?;
        self.verify().await?;
        if !self.broker.account_revoked(&account) { return Err(Error::Denied); }
        journal.require_published(store)?;
        Ok(evidence)
    }

    #[cfg(windows)]
    pub async fn logout_codex_with_job(&mut self, journal: &mut Journal,
        store: &mut impl AnchorStore, pool: &mut Pool, clock: &impl Clock,
        prepared: logout::Prepared, decoder: &wire_v2::Decoder, host: &mut impl logout::Host,
        timeout_ms: u64, job: crate::lifecycle::process::job::Group,
    ) -> Result<EvidenceId, Error> {
        self.check_logout(journal, store, pool, clock, &prepared).await?;
        let account = prepared.review().account.clone();
        let evidence = logout::execute_with_job(prepared, journal, store, decoder, host,
            timeout_ms, job, || clock.now_ms().unwrap_or(u64::MAX)).await.map_err(Error::Logout)?;
        self.verify().await?;
        if !self.broker.account_revoked(&account) { return Err(Error::Denied); }
        journal.require_published(store)?;
        Ok(evidence)
    }

    /// Windows owner is derived from the authenticated local SID. The
    /// caller cannot select a different F01 owner or install a custom
    /// verification host for this concrete route.
    #[cfg(windows)]
    pub async fn enroll_codex_windows<P: crate::codex::anchor_store::Protection, R: AnchorStore, S: AnchorStore>(
        &mut self, registry: &mut crate::codex::account_registry::Registry<P,R>,
        journal: &mut Journal, store: &mut S, pool: &mut Pool, clock: &impl Clock,
        request: enrollment::Request, decoder: &wire_v2::Decoder,
        principal: crate::lifecycle::process::windows_identity::Principal,
        policy: crate::lifecycle::process::windows_enrollment::Policy,
        cancel: &tokio::sync::watch::Receiver<bool>, progress: &tokio::sync::watch::Sender<enrollment::Progress>,
    ) -> Result<AccountEntry, Error> {
        principal.revalidate().map_err(Error::Registry)?;
        let owner = principal.owner().map_err(Error::Registry)?;
        let account = request.prepared.review().account.clone();
        if owner != account.owner || &owner != registry.owner() || &owner != self.broker.owner()
            || policy.account != account { return Err(Error::Denied); }
        self.check_codex_enrollment(journal, store, pool, clock, request.prepared.review()).await?;
        let witness = request.containment.witness().map_err(Error::Registry)?;
        let mut platform = crate::lifecycle::process::windows_enrollment::WindowsEnrollment::new(
            &request.prepared, principal, policy, witness).map_err(Error::Registry)?;
        let entry = {
            let mut authority = crate::codex::account_registry::EnrollmentHost::new(registry, &mut platform);
            self.enroll_codex(journal, store, pool, clock, request, decoder,
                &mut authority, cancel, progress).await?
        };
        if !registry.review_ready(journal, store, &account).map_err(Error::Registry)? {
            progress.send_replace(enrollment::Progress::RecoveryRequired);
            return Err(Error::Denied);
        }
        Ok(entry)
    }

    /// Real official Windows logout, verified job drain and registry
    /// retirement. The caller must revoke the current generation first.
    #[cfg(windows)]
    pub async fn logout_codex_windows<P: crate::codex::anchor_store::Protection, R: AnchorStore>(
        &mut self, registry: &mut crate::codex::account_registry::Registry<P,R>,
        journal: &mut Journal, store: &mut impl AnchorStore, pool: &mut Pool, clock: &impl Clock,
        prepared: logout::Prepared, decoder: &wire_v2::Decoder,
        principal: crate::lifecycle::process::windows_identity::Principal,
        policy: crate::lifecycle::process::windows_enrollment::Policy,
        timeout_ms: u64, job: crate::lifecycle::process::job::Group,
    ) -> Result<EvidenceId, Error> {
        principal.revalidate().map_err(Error::Registry)?;
        let owner = principal.owner().map_err(Error::Registry)?;
        let account = prepared.review().account.clone();
        if owner != account.owner || &owner != registry.owner() || &owner != self.broker.owner()
            || policy.account != account { return Err(Error::Denied); }
        self.check_logout(journal, store, pool, clock, &prepared).await?;
        let witness = job.witness().map_err(Error::Registry)?;
        let mut platform = crate::lifecycle::process::windows_enrollment::WindowsLogout::new(
            &prepared, principal, policy, witness).map_err(Error::Registry)?;
        let evidence = self.logout_codex_with_job(journal, store, pool, clock,
            prepared, decoder, &mut platform, timeout_ms, job).await?;
        self.retire_logged_out_codex(registry, journal, store, pool, clock, &account, &evidence).await?;
        Ok(evidence)
    }

    /// Complete the separate registry tombstone after actual native logout.
    /// No new enrollment of that identity until this readback has succeeded.
    pub async fn retire_logged_out_codex<P: crate::codex::anchor_store::Protection, R: AnchorStore>(
        &mut self, registry: &mut crate::codex::account_registry::Registry<P,R>,
        journal: &Journal, store: &mut impl AnchorStore, pool: &mut Pool, clock: &impl Clock,
        account: &AccountKey, logout_evidence: &EvidenceId,
    ) -> Result<(), Error> {
        self.check_codex_owner(account)?;
        self.verify().await?;
        let now = clock.now_ms()?;
        if self.dispatch_held() || !self.stop_registry.empty()? || !self.broker.account_revoked(account) {
            return Err(Error::Busy);
        }
        idle(pool, account, now)?;
        registry.retire_verified(journal, store, account, logout_evidence, now, false).map_err(Error::Registry)
    }

    /// Explicit recovery of an abandoned/cancelled enrollment. Never
    /// recreate its credentials, run another login or clear an active hold.
    /// Independent OS/native cleanup precedes irreversible revocation.
    pub async fn recover_codex_enrollment<P: crate::codex::anchor_store::Protection, R: AnchorStore>(
        &mut self, registry: &mut crate::codex::account_registry::Registry<P,R>,
        journal: &mut Journal, store: &mut impl AnchorStore, pool: &mut Pool,
        clock: &impl Clock, account: &AccountKey, confirmed: bool, revoke_evidence: &EvidenceId,
        authority: &mut impl crate::codex::account_registry::CleanupAuthority,
    ) -> Result<(), Error> {
        self.check_codex_owner(account)?;
        if !confirmed { return Err(Error::Denied); }
        self.verify().await?;
        let now = clock.now_ms()?;
        pool.advance(now).map_err(|_| Error::Stale)?;
        if self.dispatch_held() || !self.stop_registry.empty()? || !pool.views().is_empty()
            || pool.retired().any(|r| r.reconciliation.is_none()) { return Err(Error::Busy); }
        let target = registry.cleanup_target(account).map_err(Error::Registry)?;
        let anchor = journal.require_published(store)?;
        let view = journal.view(account)?;
        if view.as_ref().is_some_and(|v| v.profile != target.profile
            || matches!(v.status, Status::InUse | Status::Parked | Status::LoggingOut)) {
            return Err(Error::Denied);
        }
        let proof = authority.verify_cleanup(&target, now).map_err(Error::Registry)?;
        if proof == target.claim || &proof == revoke_evidence || revoke_evidence == &target.claim {
            return Err(Error::Denied);
        }
        let after = clock.now_ms()?;
        if after < now || after.saturating_sub(now) > 10_000 || journal.require_published(store)? != anchor {
            return Err(Error::Stale);
        }
        if !self.broker.account_revoked(account) { self.revoke_account(after, account).await?; }
        self.verify().await?;
        if !self.broker.account_revoked(account) { return Err(Error::Denied); }
        let current = clock.now_ms()?;
        if current < after || current.saturating_sub(now) > 10_000 || journal.require_published(store)? != anchor {
            return Err(Error::Stale);
        }
        if let Some(view) = view {
            if !matches!(view.status, Status::LoggedOut | Status::Removed) {
                if !matches!(view.status, Status::Revoked | Status::Uncertain) {
                    journal.commit_revoke(store, current, account, view.generation, true, revoke_evidence)?;
                }
                let revoked = journal.view(account)?.ok_or(Error::Stale)?;
                journal.commit_reconcile(store, current, &profiles::ReconcileReview {
                    account: account.clone(), generation: revoked.generation, evidence: proof.clone(),
                    confirmed: true, exit_verified: true, effects_resolved: true,
                    registry_revocation_verified: true, logout_verified: true,
                })?;
            }
        }
        registry.retire_verified(journal, store, account, &proof, current, true).map_err(Error::Registry)
    }

    /// Only remove the logical account after official logout, permanent
    /// central revocation and independently verified physical cleanup.
    /// No generic vault read or arbitrary profile-directory deletion.
    pub async fn remove_codex_profile(&mut self, journal: &mut Journal,
        store: &mut impl AnchorStore, pool: &mut Pool, clock: &impl Clock,
        review: &RemovalReview,
    ) -> Result<Anchor, Error> {
        let (now, anchor, _) = self.revoked_codex_view(journal, store, pool, clock,
            &review.account, review.generation, Status::LoggedOut).await?;
        if review.anchor != anchor { return Err(Error::Stale); }
        Ok(journal.commit_remove(store, now, review)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_locator_is_stable_and_separates_accounts_and_profiles() {
        let owner = OwnerId::parse("owner").unwrap();
        let a = codex_key(&owner, AccountId::parse("a").unwrap()).unwrap();
        let b = codex_key(&owner, AccountId::parse("b").unwrap()).unwrap();
        let other = codex_key(&OwnerId::parse("other").unwrap(), a.account.clone()).unwrap();
        let first = proposed_locator(&a, [1; 32]);
        assert_eq!(first, proposed_locator(&a, [1; 32]));
        assert_ne!(first, proposed_locator(&b, [1; 32]));
        assert_ne!(first, proposed_locator(&other, [1; 32]));
        assert_ne!(first, proposed_locator(&a, [2; 32]));
    }
}

#[cfg(any(target_os = "linux", windows))]
pub mod enrollment {
    use super::*;
    use crate::lifecycle::process::{self, onboarding::{self, JournalLogin, Action}};
    use tokio::sync::watch;

    #[cfg(target_os = "linux")]
    pub type Containment = process::cgroup::Group;
    #[cfg(windows)]
    pub type Containment = process::job::Group;

    /// Signals contain only a phase, not URLs, native IDs, identity or tokens.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Progress { Initializing, CheckingProfile, WaitingForBrowser, WaitingForLogin,
        VerifyingAccount, Registering, Ready, RecoveryRequired }

    pub struct Request {
        pub prepared: onboarding::Prepared,
        pub containment: Containment,
        pub timeout_ms: u64,
    }

    fn cancelled(cancel: &watch::Receiver<bool>) -> bool {
        *cancel.borrow() || cancel.has_changed().is_err()
    }

    async fn drive<H: onboarding::Host, S: AnchorStore>(
        login: &mut JournalLogin<'_, H, S>, clock: &impl Clock, timeout: u64,
        cancel: &watch::Receiver<bool>, progress: &watch::Sender<Progress>,
    ) -> Result<(), Error> {
        let stamp = || clock.now_ms().unwrap_or(u64::MAX);
        progress.send_replace(Progress::Initializing);
        if cancelled(cancel) { return Err(Error::EnrollmentCancelled); }
        login.initialize(timeout, stamp).await.map_err(Error::Enrollment)?;
        loop {
            let now = clock.now_ms()?;
            if cancelled(cancel) {
                if matches!(login.phase(), auth::Phase::BrowserReady | auth::Phase::AwaitingLogin) {
                    // Cancellation RPC is best effort; never interpret an ACK
                    // as cleanup or permit the cancelled login to register.
                    let _ = login.send(Action::Cancel, timeout.min(1_000), stamp).await;
                }
                return Err(Error::EnrollmentCancelled);
            }
            match login.phase() {
                auth::Phase::Fresh => {
                    progress.send_replace(Progress::CheckingProfile);
                    login.send(Action::ReadAccount, timeout, stamp).await.map_err(Error::Enrollment)?;
                }
                auth::Phase::Empty => {
                    progress.send_replace(Progress::WaitingForBrowser);
                    login.send(Action::StartConfirmed, timeout, stamp).await.map_err(Error::Enrollment)?;
                }
                auth::Phase::BrowserReady => {
                    // Confirmation is part of the authenticated enrollment
                    // request. The host independently verifies the official
                    // URL and launches the system browser, never a scraper.
                    login.open_confirmed_browser(now, true).map_err(Error::Enrollment)?;
                    progress.send_replace(Progress::WaitingForLogin);
                }
                auth::Phase::LoginSucceeded => {
                    progress.send_replace(Progress::VerifyingAccount);
                    login.send(Action::ReadAccount, timeout, stamp).await.map_err(Error::Enrollment)?;
                }
                auth::Phase::Verified => {
                    progress.send_replace(Progress::Registering);
                    if cancelled(cancel) { return Err(Error::EnrollmentCancelled); }
                    login.finish_registered(timeout, stamp).await.map_err(Error::Enrollment)?;
                    return Ok(());
                }
                auth::Phase::Reconcile | auth::Phase::Cancelling => return Err(Error::Denied),
                auth::Phase::CheckingEmpty | auth::Phase::Starting | auth::Phase::AwaitingLogin |
                auth::Phase::CheckingAccount => {
                    login.poll(timeout.min(250), stamp).await.map_err(Error::Enrollment)?;
                }
            }
        }
    }

    impl<B: OsStore> Service<B> {
        /// Whole native login route under the exclusive principal Service
        /// borrow and F01 lease. A user cancellation signal is independent
        /// of that borrow, so it remains usable while the browser is open.
        /// Host still owns the durable external claim, identity and OS proof.
        pub async fn enroll_codex<H: onboarding::Host, S: AnchorStore>(
            &mut self, journal: &mut Journal, store: &mut S, pool: &mut Pool,
            clock: &impl Clock, request: Request, decoder: &wire_v2::Decoder,
            host: &mut H, cancel: &watch::Receiver<bool>, progress: &watch::Sender<Progress>,
        ) -> Result<AccountEntry, Error> {
            if request.timeout_ms == 0 || request.timeout_ms > 30_000 || cancelled(cancel) {
                return Err(Error::EnrollmentCancelled);
            }
            let review = request.prepared.review().clone();
            self.check_codex_enrollment(journal, store, pool, clock, &review).await?;
            let stamp = || clock.now_ms().unwrap_or(u64::MAX);
            #[cfg(target_os = "linux")]
            let mut login = JournalLogin::launch_with_cgroup(request.prepared, journal, store,
                decoder, host, request.containment, stamp).map_err(Error::Enrollment)?;
            #[cfg(windows)]
            let mut login = JournalLogin::launch_with_job(request.prepared, journal, store,
                decoder, host, request.containment, stamp).map_err(Error::Enrollment)?;
            let result = drive(&mut login, clock, request.timeout_ms, cancel, progress).await;
            if let Err(error) = result {
                let _ = login.abort(request.timeout_ms).await;
                progress.send_replace(Progress::RecoveryRequired);
                return Err(error);
            }
            drop(login);
            let final_check = async {
                self.verify().await?;
                journal.require_published(store)?;
                let view = journal.view(&review.account)?.ok_or(Error::Stale)?;
                if view.status != Status::Ready || view.held || view.generation != 1
                    || view.profile != review.profile_root || view.identity.is_none()
                    || self.broker.account_revoked(&review.account) || !self.available()
                    || self.dispatch_held() || !self.stop_registry.empty()?
                {
                    return Err(Error::Denied);
                }
                self.broker.native_reference(&review.account, view.generation,
                    proposed_locator(&review.account, view.profile))?;
                Ok(AccountEntry { account: review.account.account, generation: view.generation,
                    status: view.status, held: false, centrally_revoked: false, selectable: true })
            }.await;
            progress.send_replace(if final_check.is_ok() { Progress::Ready } else { Progress::RecoveryRequired });
            final_check
        }
    }
}
