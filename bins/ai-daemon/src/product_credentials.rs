//! Concrete Linux credential startup for the product provider hosts.
//! Uses the existing F01 exclusive lease, authenticated local session bus,
//! independent application-backup witness and native Secret Service store.
//! Trusted local composition only; never expose parameters as IPC authority.
use ai_persistence::{Instance, ProviderAccountKey, ProviderAccountPage, StoreError};
use ai_provider_gateway::credential_broker::{
    Hash,
    host::{self, Clock, SystemClock},
    recovery,
    startup::{self, LeasedStore, Started},
};
use ai_provider_gateway::credential_vault::linux_store::LinuxStore;
use std::{path::Path, sync::Arc};

pub mod codex_runtime;
pub mod codex_physical;
#[cfg(feature="claude-native-linux-lab")]
pub mod claude;
#[cfg(feature="codex-attachment-service")]
pub mod codex_files;

pub type Broker = host::Service<LeasedStore<LinuxStore>>;

#[derive(Debug)]
pub enum Error {
    Store(StoreError),
    Startup(startup::Error),
    Recovery(recovery::Error),
    Host(host::Error),
    Directory,
    Denied,
    CodexJournal(ai_provider_gateway::codex::profile_journal::Error),
}
/// Keep the exact originating instance and broker together across startup
/// and recovery. No second database open or synthetic credential backend.
pub struct ProductCredentials {
    state: Started<LinuxStore>,
    instance: Arc<Instance>,
    installation: Hash,
    witness_collection: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Summary {
    pub recovery_required: bool,
    pub available: bool,
    pub dispatch_held: Option<bool>,
}
impl ProductCredentials {
    /// Reopen existing authority only. Neither a missing witness nor a
    /// missing OS vault is permission to provision a new authority.
    /// The caller independently authenticates the persistent, non-synced
    /// collection boundary and stable installation ID outside app backups.
    pub async fn reopen(
        dir: &Path,
        installation: Hash,
        witness_collection: &str,
        vault_collection: &str,
        boundary_confirmed: bool,
    ) -> Result<Self, Error> {
        Self::start(
            dir,
            installation,
            witness_collection,
            vault_collection,
            boundary_confirmed,
            false,
        )
        .await
    }
    /// Explicit first provisioning only. The existing startup authority
    /// rejects nonempty journals or preexisting witness stamps.
    pub async fn provision(
        dir: &Path,
        installation: Hash,
        witness_collection: &str,
        vault_collection: &str,
        boundary_confirmed: bool,
        provision_confirmed: bool,
    ) -> Result<Self, Error> {
        if !provision_confirmed {
            return Err(Error::Denied);
        }
        Self::start(
            dir,
            installation,
            witness_collection,
            vault_collection,
            boundary_confirmed,
            true,
        )
        .await
    }
    async fn start(
        dir: &Path,
        installation: Hash,
        witness_collection: &str,
        vault_collection: &str,
        boundary_confirmed: bool,
        provision: bool,
    ) -> Result<Self, Error> {
        if !configuration_valid(
            installation,
            witness_collection,
            vault_collection,
            boundary_confirmed,
        ) {
            return Err(Error::Denied);
        }
        let dir = ai_ipc::linux::checked_directory(dir).map_err(|_| Error::Directory)?;
        let db = Instance::open(&dir).await.map_err(Error::Store)?;
        let (instance, configuration) = db
            .attach_linux_credential_host(
                installation,
                witness_collection,
                vault_collection,
                boundary_confirmed,
            )
            .await
            .map_err(Error::Store)?;
        let state = if provision {
            configuration
                .provision_linux(&SystemClock, true, vault_collection, true)
                .await
        } else {
            configuration
                .reopen_linux(&SystemClock, vault_collection, true)
                .await
        }
        .map_err(Error::Startup)?;
        Ok(Self { state, instance, installation, witness_collection: witness_collection.to_owned() })
    }
    pub fn recovery_required(&self) -> bool {
        matches!(&self.state, Started::Recovery(_))
    }
    /// Bounded historical account metadata, never a native login claim.
    /// The caller can inspect the catalog even during startup recovery.
    pub async fn accounts(
        &self,
        after: Option<&ProviderAccountKey>,
        limit: u32,
    ) -> Result<ProviderAccountPage, Error> {
        let uid = ai_ipc::linux::local_uid().map_err(|_| Error::Denied)?;
        self.instance
            .list_provider_accounts(uid, after, limit)
            .await
            .map_err(Error::Store)
    }
    /// One latest epoch per account, including revoked latest epochs.
    pub async fn current_accounts(&self, after: Option<&str>, limit: u32) -> Result<ProviderAccountPage, Error> {
        let uid = linux::local_uid().map_err(|_| Error::Denied)?;
        self.instance.list_current_provider_accounts(uid, None, after, limit).await.map_err(Error::Store)
    }
    /// Exact historical account lookup under the original local owner.
    pub async fn account(
        &self,
        key: &ProviderAccountKey,
    ) -> Result<Option<ai_persistence::ProviderAccountSummary>, Error> {
        let uid = ai_ipc::linux::local_uid().map_err(|_| Error::Denied)?;
        self.instance.provider_account(uid, key).await.map_err(Error::Store)
    }
    pub fn summary(&self) -> Summary {
        match &self.state {
            Started::Recovery(_) => Summary {
                recovery_required: true,
                available: false,
                dispatch_held: None,
            },
            Started::Suspended(broker) => Summary {
                recovery_required: false,
                available: broker.available(),
                dispatch_held: Some(broker.dispatch_held()),
            },
        }
    }
    pub async fn recovery_plan(&self) -> Result<recovery::Plan, Error> {
        match &self.state {
            Started::Recovery(session) => session.plan().await.map_err(Error::Recovery),
            _ => Err(Error::Denied),
        }
    }
    /// Consumes the owner on reconciliation failure, as required by the
    /// durable recovery protocol. A successful result remains suspended.
    /// Approval must come from independent physical recovery review.
    pub async fn reconcile(self, approval: recovery::Approval) -> Result<Self, Error> {
        let Self { state, instance, installation, witness_collection } = self;
        let Started::Recovery(session) = state else {
            return Err(Error::Denied);
        };
        let now = SystemClock.now_ms().map_err(Error::Host)?;
        let broker = session
            .reconcile(now, approval)
            .await
            .map_err(Error::Recovery)?;
        Ok(Self {
            state: Started::Suspended(broker),
            instance,
            installation,
            witness_collection,
        })
    }
    /// One complete foreground cycle. Recovery has no maintenance mutation;
    /// recheck the independent anchors/plan instead.
    pub async fn maintain_once(&mut self) -> Result<(), Error> {
        match &mut self.state {
            Started::Recovery(session) => session.plan().await.map(|_| ()).map_err(Error::Recovery),
            Started::Suspended(broker) => broker
                .maintain_once(&SystemClock, 0)
                .await
                .map_err(Error::Host),
        }
    }
    /// Trusted operator action only, after independently verifying product
    /// supervisors and cleanup. Recovery cannot be bypassed by enabling.
    pub async fn enable(&mut self, confirmed: bool) -> Result<(), Error> {
        if !confirmed {
            return Err(Error::Denied);
        }
        let Started::Suspended(broker) = &mut self.state else {
            return Err(Error::Denied);
        };
        if broker.dispatch_held() {
            return Err(Error::Denied);
        }
        broker.maintain_once(&SystemClock, 0).await.map_err(Error::Host)?;
        let result = match SystemClock.now_ms() {
            Ok(now) => broker.set_available(now, true, true).await.map(|_| ()),
            Err(error) => Err(error),
        };
        if let Err(error) = result {
            let _ = broker.suspend_registered(&SystemClock).await;
            return Err(Error::Host(error));
        }
        if let Err(error) = broker.maintain_once(&SystemClock, 0).await {
            let _ = broker.suspend_registered(&SystemClock).await;
            return Err(Error::Host(error));
        }
        if !broker.available() || broker.dispatch_held() {
            let _ = broker.suspend_registered(&SystemClock).await;
            return Err(Error::Denied);
        }
        Ok(())
    }
    /// Explicit shutdown fence. Even an anchor failure may queue emergency
    /// stops, so attempt registered delivery before reporting the error.
    /// Delivery is not terminal evidence; the owner remains available for
    /// independent reconciliation.
    pub async fn suspend(&mut self) -> Result<(), Error> {
        let Started::Suspended(broker) = &mut self.state else {
            return Err(Error::Denied);
        };
        broker.suspend_registered(&SystemClock).await.map_err(Error::Host)
    }
    /// Privileged cleanup/recovery access for a retained service even when
    /// suspended or holding a dispatch. This is not a launch authorization.
    /// The native launchers still enforce their own anchored live gates.
    pub fn management_parts(&mut self) -> Result<(&Arc<Instance>, &mut Broker), Error> {
        match &mut self.state {
            Started::Suspended(broker) => Ok((&self.instance, broker)),
            _ => Err(Error::Denied),
        }
    }
    /// Initialize only the non-secret native registration directory under
    /// the original F01 lease. Never create a vault or enable the broker.
    pub async fn initialize_native_registry(&mut self, confirmed: bool) -> Result<(), Error> {
        if !confirmed || self.recovery_required() || self.summary().available
            || self.summary().dispatch_held != Some(false) {
            return Err(Error::Denied);
        }
        self.maintain_once().await?;
        if self.summary().available || self.summary().dispatch_held != Some(false) {
            return Err(Error::Denied);
        }
        crate::native_registration::Registry::initialize(self.instance.as_ref())
            .await.map_err(|_| Error::Directory)?;
        self.maintain_once().await
    }
    /// Exact pair for the Codex/Claude product library launchers. Retain
    /// this owner throughout all native work and do not substitute a broker.
    /// A clone of the Arc does not authorize dispatch by itself.
    pub fn ready_parts(&mut self) -> Result<(&Arc<Instance>, &mut Broker), Error> {
        match &mut self.state {
            Started::Suspended(broker) if broker.available() && !broker.dispatch_held() => {
                Ok((&self.instance, broker))
            }
            _ => Err(Error::Denied),
        }
    }
}
/// Locked native journal plus its independent OS witness. The private
/// owner reference prevents use with another product installation/lease.
pub struct ProductCodexJournal {
    journal: ai_provider_gateway::codex::profile_journal::Journal,
    anchor: ai_provider_gateway::credential_vault::linux_store::LinuxCodexAnchor,
    instance: Arc<Instance>,
    path: std::path::PathBuf,
    uid: u32,
}
/// Restricted recovery handle: no launch, selection or ordinary lifecycle
/// methods accept this type. Drop and reopen the normal journal after a
/// successful independently authorized restrictive roll-forward.
pub struct ProductCodexRecovery {
    inner: ProductCodexJournal,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum CodexJournalMode { Create, Open, Recovery }
fn codex_journal_id(installation: Hash, owner: &ai_domain::OwnerId) -> Hash {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(b"rustollama.product.codex.journal.v1");
    h.update(installation);
    let name = owner.as_str().as_bytes();
    h.update((name.len() as u64).to_be_bytes());
    h.update(name);
    h.finalize().into()
}
impl ProductCodexJournal {
    fn check_path(&mut self, instance: &Arc<Instance>) -> Result<(), Error> {
        if !Arc::ptr_eq(&self.instance, instance) { return Err(Error::Denied); }
        self.journal.bind_private_path(&self.path, self.uid).map_err(Error::CodexJournal)
    }
    fn check(&mut self, instance: &Arc<Instance>) -> Result<(), Error> {
        self.check_path(instance)?;
        self.journal.require_published(&mut self.anchor).map_err(Error::CodexJournal)?;
        Ok(())
    }
}
impl ProductCredentials {
    /// Explicit new journal only. Existing journal/witness mismatches are
    /// recovery cases, never permission to recreate an authority.
    pub async fn initialize_codex_journal(&mut self, confirmed: bool) -> Result<(), Error> {
        if !confirmed || self.recovery_required() || self.summary().available
            || self.summary().dispatch_held != Some(false) { return Err(Error::Denied); }
        let _journal = self.open_codex_journal_inner(CodexJournalMode::Create).await?;
        Ok(())
    }
    pub async fn open_codex_journal(&mut self) -> Result<ProductCodexJournal, Error> {
        self.open_codex_journal_inner(CodexJournalMode::Open).await
    }
    /// Only a published witness one step behind an allowlisted restrictive
    /// record can open this recovery path. No auto-repair or admission.
    pub async fn open_codex_recovery(&mut self, confirmed: bool) -> Result<ProductCodexRecovery, Error> {
        if !confirmed || self.recovery_required() || self.summary().available
            || self.summary().dispatch_held != Some(false) { return Err(Error::Denied); }
        let inner = self.open_codex_journal_inner(CodexJournalMode::Recovery).await?;
        Ok(ProductCodexRecovery { inner })
    }
    pub async fn codex_anchor_recovery_plan(
        &mut self, recovery: &mut ProductCodexRecovery,
    ) -> Result<ai_provider_gateway::codex::profile_journal::AnchorRecoveryPlan, Error> {
        if self.recovery_required() || self.summary().available
            || self.summary().dispatch_held != Some(false) { return Err(Error::Denied); }
        self.maintain_once().await?;
        recovery.inner.check_path(&self.instance)?;
        recovery.inner.journal.anchor_recovery_plan(&mut recovery.inner.anchor)
            .map_err(Error::CodexJournal)
    }
    pub async fn recover_codex_anchor(
        &mut self, recovery: &mut ProductCodexRecovery,
        review: &ai_provider_gateway::codex::profile_journal::AnchorRecoveryReview,
        authority: &mut impl ai_provider_gateway::codex::profile_journal::AnchorRecoveryAuthority,
        confirmed: bool,
    ) -> Result<ai_provider_gateway::codex::checkpoint::Anchor, Error> {
        if !confirmed { return Err(Error::Denied); }
        self.codex_anchor_recovery_plan(recovery).await?;
        let now = SystemClock.now_ms().map_err(Error::Host)?;
        let result = recovery.inner.journal.recover_anchor(
            &mut recovery.inner.anchor, now, review, authority,
        ).map_err(Error::CodexJournal);
        let suspended = self.suspend().await;
        match (result, suspended) {
            (Ok(head), Ok(())) => {
                recovery.inner.check(&self.instance)?;
                Ok(head)
            }
            (Err(error), _) | (_, Err(error)) => Err(error),
        }
    }
    async fn open_codex_journal_inner(&mut self, mode: CodexJournalMode) -> Result<ProductCodexJournal, Error> {
        use ai_provider_gateway::{codex::profile_journal::Journal,
            credential_vault::linux_store::LinuxCodexAnchor};
        if self.recovery_required() || self.summary().dispatch_held != Some(false) {
            return Err(Error::Denied);
        }
        self.maintain_once().await?;
        let result = async {
            let uid = linux::local_uid().map_err(|_| Error::Denied)?;
            let owner = self.instance.local_owner_id(uid).await.map_err(Error::Store)?
                .ok_or(Error::Denied)?;
            let dir = linux::checked_directory(self.instance.instance_directory())
                .map_err(|_| Error::Directory)?;
            let path = dir.join("codex-profile-journal-v1.jsonl");
            let id = codex_journal_id(self.installation, &owner);
            let mut anchor = LinuxCodexAnchor::open(&owner, self.installation, id,
                &self.witness_collection, true).map_err(Error::CodexJournal)?;
            let journal = if mode == CodexJournalMode::Create {
                if self.summary().available || !anchor.absent().map_err(Error::CodexJournal)? {
                    return Err(Error::Denied);
                }
                // Refuse existing paths, including dangling aliases.
                match std::fs::symlink_metadata(&path) {
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    _ => return Err(Error::Denied),
                }
                let journal = Journal::create(&path, id).map_err(Error::CodexJournal)?;
                journal.check_private_path(&path, uid).map_err(Error::CodexJournal)?;
                std::fs::File::open(&dir).and_then(|f| f.sync_all()).map_err(|_| Error::Directory)?;
                anchor.provision(journal.anchor().map_err(Error::CodexJournal)?)
                    .map_err(Error::CodexJournal)?;
                journal
            } else {
                Journal::open(&path, id).map_err(Error::CodexJournal)?
            };
            let mut opened = ProductCodexJournal { journal, anchor, instance: Arc::clone(&self.instance), path, uid };
            if mode == CodexJournalMode::Recovery {
                if self.summary().available { return Err(Error::Denied); }
                opened.check_path(&self.instance)?;
                opened.journal.anchor_recovery_plan(&mut opened.anchor).map_err(Error::CodexJournal)?;
            } else {
                opened.check(&self.instance)?;
            }
            Ok(opened)
        }.await;
        if result.is_err() { let _ = self.suspend().await; }
        let maintained = self.maintain_once().await;
        match (result, maintained) {
            (Ok(journal), Ok(())) => Ok(journal),
            (Err(error), _) | (_, Err(error)) => Err(error),
        }
    }

    /// The concrete product path uses the protected journal and its OS
    /// witness instead of accepting a caller-provided anchor store.
    pub async fn launch_codex_anchored<'a, H>(
        &'a mut self,
        journal: &'a mut ProductCodexJournal,
        physical: codex_physical::PhysicalBoundary,
        prepared: ai_provider_gateway::lifecycle::process::onboarding::Prepared,
        scope: ai_provider_gateway::Scope,
        decoder: &ai_provider_gateway::codex::wire_v2::Decoder,
        authority: &'a mut H,
        group: ai_provider_gateway::lifecycle::process::cgroup::Group,
        terminal: &mut crate::provider_auth_launcher::Terminal,
        clock: impl FnMut() -> u64,
    ) -> Result<ProductCodexLogin<'a, H, ai_provider_gateway::credential_vault::linux_store::LinuxCodexAnchor>, crate::provider_auth_launcher::Error>
    where H: ai_provider_gateway::lifecycle::process::onboarding::Host {
        if journal.check(&self.instance).is_err()
            || physical.check_launch(prepared.executable(), prepared.binary(), prepared.profile(),
                prepared.cwd(), &group).is_err() {
            let _ = self.suspend().await;
            return Err(crate::provider_auth_launcher::Error::Denied);
        }
        self.launch_codex_checked(prepared, scope, &mut journal.journal, &mut journal.anchor,
            decoder, authority, group, terminal, clock, Some(physical)).await
    }
}
/// Concrete product lifecycle operations. The supplied journal must belong
/// to the retained owner and its OS witness must match before and after each
/// operation. Generic laboratory helpers remain separate.
impl ProductCredentials {
    async fn check_codex_anchored(&mut self, journal: &mut ProductCodexJournal)
        -> Result<(), crate::canonical_auth::Error> {
        if journal.check(&self.instance).is_err() {
            let _ = self.suspend().await;
            return Err(crate::canonical_auth::Error::Mismatch);
        }
        Ok(())
    }

    pub async fn recover_codex_registration_anchored<V>(
        &mut self,
        journal: &mut ProductCodexJournal,
        key: &ai_provider_gateway::AccountKey,
        scope: &ai_provider_gateway::Scope,
        source: &mut V,
        confirmed: bool,
        clock: impl FnMut() -> u64,
    ) -> Result<ProviderAccountKey, crate::provider_auth_launcher::Error>
    where V: crate::native_registration::PendingRecoverySource + crate::native_registration::SelectionSource {
        use crate::provider_auth_launcher::Error as LaunchError;
        if !confirmed { return Err(LaunchError::Denied); }
        self.check_codex_anchored(journal).await.map_err(LaunchError::Authority)?;
        let result = self.recover_codex_registration(&mut journal.journal, &mut journal.anchor,
            key, scope, source, true, clock).await;
        let checked = self.check_codex_anchored(journal).await.map_err(LaunchError::Authority);
        match (result, checked) {
            (Ok(epoch), Ok(())) => Ok(epoch),
            (Err(error), _) | (_, Err(error)) => Err(error),
        }
    }

    /// Read one current F01 account with the retained product journal
    /// and broker. Do not conflate this with metadata-only IPC inventory.
    pub async fn inspect_codex_account_anchored(
        &mut self,
        journal: &mut ProductCodexJournal,
        epoch: &ProviderAccountKey,
    ) -> Result<crate::canonical_auth::CodexAccountView, crate::canonical_auth::Error> {
        use crate::canonical_auth::{self, Error as AuthError};
        self.check_codex_anchored(journal).await?;
        let (instance, broker) = self.management_parts().map_err(|_| AuthError::Mismatch)?;
        broker.maintain_once(&SystemClock, 0).await.map_err(AuthError::Broker)?;
        let result = canonical_auth::inspect_codex_account(
            instance.as_ref(), broker, &journal.journal, &mut journal.anchor,
            epoch, || SystemClock.now_ms(),
        ).await;
        let maintained = broker.maintain_once(&SystemClock, 0).await.map_err(AuthError::Broker);
        let checked = self.check_codex_anchored(journal).await;
        match (result, maintained, checked) {
            (Ok(view), Ok(()), Ok(())) => Ok(view),
            (Err(error), _, _) | (_, Err(error), _) | (_, _, Err(error)) => Err(error),
        }
    }

    pub async fn review_codex_selection_anchored<V: crate::native_registration::SelectionSource>(
        &mut self,
        journal: &mut ProductCodexJournal,
        key: &ai_provider_gateway::AccountKey,
        scope: &ai_provider_gateway::Scope,
        epoch: &ProviderAccountKey,
        source: &mut V,
        confirmed: bool,
    ) -> Result<ai_provider_gateway::codex::profile_journal::SelectionReview, crate::provider_auth_launcher::Error> {
        use crate::provider_auth_launcher::Error as LaunchError;
        if !confirmed { return Err(LaunchError::Denied); }
        self.check_codex_anchored(journal).await.map_err(LaunchError::Authority)?;
        let result = self.review_codex_selection(&journal.journal, &mut journal.anchor,
            key, scope, epoch, source, true).await;
        let checked = self.check_codex_anchored(journal).await.map_err(LaunchError::Authority);
        match (result, checked) {
            (Ok(review), Ok(())) => Ok(review),
            (Err(error), _) | (_, Err(error)) => Err(error),
        }
    }

    pub async fn reconnect_codex_anchored(
        &mut self,
        journal: &mut ProductCodexJournal,
        selection: &ai_provider_gateway::codex::profile_journal::SelectionReview,
        review: &crate::canonical_provider::Review<'_>,
        revision: u64,
        checkpoint: &ai_provider_gateway::codex::checkpoint::RestoreReview,
        segment: ai_provider_gateway::lifecycle::sessions::Segment,
        pool: &mut ai_provider_gateway::lifecycle::Pool,
        book: &mut ai_provider_gateway::lifecycle::sessions::Book,
    ) -> Result<(), crate::canonical_auth::Error> {
        self.check_codex_anchored(journal).await?;
        let result = self.reconnect_codex(&journal.journal, &mut journal.anchor,
            selection, review, revision, checkpoint, segment, pool, book).await;
        let checked = self.check_codex_anchored(journal).await;
        result.and(checked)
    }

    pub async fn revoke_codex_anchored(
        &mut self,
        journal: &mut ProductCodexJournal,
        key: &ai_provider_gateway::AccountKey,
        epoch: &ProviderAccountKey,
        generation: u64,
        confirmed: bool,
        evidence: &ai_domain::EvidenceId,
    ) -> Result<Vec<ai_provider_gateway::credential_broker::Grant>, crate::canonical_auth::Error> {
        if !confirmed { return Err(crate::canonical_auth::Error::Mismatch); }
        self.check_codex_anchored(journal).await?;
        let result = self.revoke_codex(&mut journal.journal, &mut journal.anchor,
            key, epoch, generation, true, evidence).await;
        let checked = self.check_codex_anchored(journal).await;
        match (result, checked) {
            (Ok(stops), Ok(())) => Ok(stops),
            (Err(error), _) | (_, Err(error)) => Err(error),
        }
    }

    pub async fn logout_codex_anchored(
        &mut self,
        journal: &mut ProductCodexJournal,
        epoch: &ProviderAccountKey,
        original_generation: u64,
        prepared: ai_provider_gateway::lifecycle::process::logout::Prepared,
        decoder: &ai_provider_gateway::codex::wire_v2::Decoder,
        host: &mut impl ai_provider_gateway::lifecycle::process::logout::Host,
        group: ai_provider_gateway::lifecycle::process::cgroup::Group,
        timeout_ms: u64,
        clock: impl FnMut() -> u64,
    ) -> Result<ai_domain::EvidenceId, crate::canonical_auth::Error> {
        self.check_codex_anchored(journal).await?;
        let result = self.logout_codex(&mut journal.journal, &mut journal.anchor,
            epoch, original_generation, prepared, decoder, host, group, timeout_ms, clock).await;
        let checked = self.check_codex_anchored(journal).await;
        match (result, checked) {
            (Ok(evidence), Ok(())) => Ok(evidence),
            (Err(error), _) | (_, Err(error)) => Err(error),
        }
    }

    pub async fn reconcile_codex_uncertain_anchored(
        &mut self,
        journal: &mut ProductCodexJournal,
        key: &ai_provider_gateway::AccountKey,
        epoch: Option<&ProviderAccountKey>,
        source: &mut impl crate::canonical_auth::UncertainRecoverySource,
        confirmed: bool,
        clock: impl FnMut() -> u64,
    ) -> Result<(), crate::canonical_auth::Error> {
        if !confirmed { return Err(crate::canonical_auth::Error::Mismatch); }
        self.check_codex_anchored(journal).await?;
        let result = self.reconcile_codex_uncertain(&mut journal.journal, &mut journal.anchor,
            key, epoch, source, true, clock).await;
        let checked = self.check_codex_anchored(journal).await;
        result.and(checked)
    }
}

/// Foreground native login retains both the hosted endpoint and the exact
/// broker from the originating credential owner. A failed or paused drive
/// does not consume either; the caller can explicitly suspend or reconcile.
/// No new SQLite lease, implicit enablement or substitute vault.
pub struct ProductCodexLogin<'a, H: ai_provider_gateway::lifecycle::process::onboarding::Host, S: ai_provider_gateway::codex::profile_journal::AnchorStore> {
    hosted: crate::provider_auth_launcher::HostedLogin<'a, H, S>,
    broker: &'a mut Broker,
    physical: Option<codex_physical::PhysicalBoundary>,
}

impl ProductCredentials {
    pub async fn launch_codex<'a, H, S>(
        &'a mut self,
        prepared: ai_provider_gateway::lifecycle::process::onboarding::Prepared,
        scope: ai_provider_gateway::Scope,
        journal: &'a mut ai_provider_gateway::codex::profile_journal::Journal,
        store: &'a mut S,
        decoder: &ai_provider_gateway::codex::wire_v2::Decoder,
        authority: &'a mut H,
        group: ai_provider_gateway::lifecycle::process::cgroup::Group,
        terminal: &mut crate::provider_auth_launcher::Terminal,
        clock: impl FnMut() -> u64,
    ) -> Result<ProductCodexLogin<'a, H, S>, crate::provider_auth_launcher::Error>
    where
        H: ai_provider_gateway::lifecycle::process::onboarding::Host,
        S: ai_provider_gateway::codex::profile_journal::AnchorStore,
    {
        self.launch_codex_checked(prepared, scope, journal, store, decoder, authority,
            group, terminal, clock, None).await
    }

    async fn launch_codex_checked<'a, H, S>(
        &'a mut self,
        prepared: ai_provider_gateway::lifecycle::process::onboarding::Prepared,
        scope: ai_provider_gateway::Scope,
        journal: &'a mut ai_provider_gateway::codex::profile_journal::Journal,
        store: &'a mut S,
        decoder: &ai_provider_gateway::codex::wire_v2::Decoder,
        authority: &'a mut H,
        group: ai_provider_gateway::lifecycle::process::cgroup::Group,
        terminal: &mut crate::provider_auth_launcher::Terminal,
        clock: impl FnMut() -> u64,
        physical: Option<codex_physical::PhysicalBoundary>,
    ) -> Result<ProductCodexLogin<'a, H, S>, crate::provider_auth_launcher::Error>
    where
        H: ai_provider_gateway::lifecycle::process::onboarding::Host,
        S: ai_provider_gateway::codex::profile_journal::AnchorStore,
    {
        use crate::provider_auth_launcher::{Error as LaunchError, HostedLogin};
        let (instance, broker) = self.ready_parts().map_err(|_| LaunchError::Denied)?;
        broker.maintain_once(&SystemClock, 0).await.map_err(LaunchError::Broker)?;
        let result = HostedLogin::launch_product(
            instance.as_ref(), prepared, scope, journal, store, decoder,
            authority, broker, group, terminal, clock,
            || physical.as_ref().is_none_or(|b| b.check().is_ok()),
        ).await;
        match result {
            Ok(hosted) => Ok(ProductCodexLogin { hosted, broker, physical }),
            Err(error) => {
                // A failed launch may have changed native state. Fence the
                // broker and retain the original failure, never auto-retry.
                let _ = broker.suspend_registered(&SystemClock).await;
                Err(error)
            }
        }
    }
}

impl<H, S> ProductCodexLogin<'_, H, S>
where
    H: ai_provider_gateway::lifecycle::process::onboarding::Host,
    S: ai_provider_gateway::codex::profile_journal::AnchorStore,
{
    pub fn state(&self) -> crate::canonical_onboarding::State {
        self.hosted.state()
    }

    pub fn epoch(&self) -> Option<&ProviderAccountKey> {
        self.hosted.epoch()
    }

    /// The caller retains the session on failure and can decide whether to
    /// perform independently approved cleanup. Never retry native effects.
    pub async fn drive(
        &mut self,
        terminal: &mut crate::provider_auth_launcher::Terminal,
        registry: &mut impl crate::provider_auth_launcher::RegistrationAuthority,
        max_ticks: u32,
        clock: impl FnMut() -> u64,
    ) -> Result<crate::provider_auth_launcher::DriveOutcome, crate::provider_auth_launcher::Error> {
        use crate::provider_auth_launcher::Error as LaunchError;
        // A failed boundary closes admission, but the retained login must
        // still be able to receive independently reviewed Cancel/Abort.
        if self.physical.as_ref().is_some_and(|b| b.check().is_err()) {
            let _ = self.broker.suspend_registered(&SystemClock).await;
        }
        let physical = &self.physical;
        let result = self.hosted.drive_product(terminal, self.broker, registry, max_ticks, clock,
            || physical.as_ref().is_none_or(|b| b.check().is_ok())).await;
        if self.physical.as_ref().is_some_and(|b| b.check().is_err()) {
            let _ = self.broker.suspend_registered(&SystemClock).await;
            return match result {
                Ok(crate::provider_auth_launcher::DriveOutcome::Aborted) => Ok(crate::provider_auth_launcher::DriveOutcome::Aborted),
                Ok(_) => Err(LaunchError::Denied),
                Err(error) => Err(error),
            };
        }
        result
    }

    /// Drive until completion, explicit shutdown or error. Sample the stop
    /// future only between complete foreground cycles so that cancellation
    /// never interrupts journal writes or independent terminal review.
    /// A shutdown fences the broker and retains the native controller.
    pub async fn drive_until(
        &mut self,
        terminal: &mut crate::provider_auth_launcher::Terminal,
        registry: &mut impl crate::provider_auth_launcher::RegistrationAuthority,
        stop: impl std::future::Future<Output = ()>,
        mut clock: impl FnMut() -> u64,
    ) -> Result<crate::provider_auth_launcher::DriveOutcome, crate::provider_auth_launcher::Error> {
        use crate::provider_auth_launcher::{DriveOutcome, Error as LaunchError};
        tokio::pin!(stop);
        loop {
            let stopping = tokio::select! {
                biased;
                _ = &mut stop => true,
                _ = std::future::ready(()) => false,
            };
            if stopping {
                self.broker.suspend_registered(&SystemClock).await.map_err(LaunchError::Broker)?;
                return Ok(DriveOutcome::Paused);
            }
            match self.drive(terminal, registry, 1, &mut clock).await {
                Ok(DriveOutcome::Paused) => {}
                Ok(outcome) => return Ok(outcome),
                Err(error) => {
                    let _ = self.broker.suspend_registered(&SystemClock).await;
                    return Err(error);
                }
            }
        }
    }

    /// Close admission and request registered stops; not proof of logout or
    /// process exit. The hosted login is retained for explicit cleanup.
    pub async fn suspend(&mut self) -> Result<(), Error> {
        self.broker.suspend_registered(&SystemClock).await.map_err(Error::Host)
    }
}

/// Recovery and registration operate under the original credential owner;
/// they never reopen SQLite or accept an alternate broker.
impl ProductCredentials {
    pub async fn recover_codex_registration<V>(
        &mut self,
        journal: &mut ai_provider_gateway::codex::profile_journal::Journal,
        store: &mut impl ai_provider_gateway::codex::profile_journal::AnchorStore,
        key: &ai_provider_gateway::AccountKey,
        scope: &ai_provider_gateway::Scope,
        source: &mut V,
        confirmed: bool,
        clock: impl FnMut() -> u64,
    ) -> Result<ProviderAccountKey, crate::provider_auth_launcher::Error>
    where
        V: crate::native_registration::PendingRecoverySource + crate::native_registration::SelectionSource,
    {
        use crate::{native_registration::Registry, provider_auth_launcher::Error as LaunchError};
        if !confirmed { return Err(LaunchError::Denied); }
        let (instance, broker) = self.ready_parts().map_err(|_| LaunchError::Denied)?;
        broker.maintain_once(&SystemClock, 0).await.map_err(LaunchError::Broker)?;
        let registry = Registry::open(instance.as_ref()).await.map_err(LaunchError::Registry)?;
        let result = registry.recover_account(journal, store, broker, key, scope, source, true, clock)
            .await.map_err(LaunchError::Registry);
        let maintained = broker.maintain_once(&SystemClock, 0).await.map_err(LaunchError::Broker);
        match (result, maintained) {
            (Ok(epoch), Ok(())) => Ok(epoch),
            (Err(error), _) | (_, Err(error)) => Err(error),
        }
    }

    /// Review one explicitly selected Codex account using its anchored
    /// registration and a fresh independent native observation. The return
    /// value is not a reusable grant; every later effect must revalidate.
    pub async fn review_codex_selection<V: crate::native_registration::SelectionSource>(
        &mut self,
        journal: &ai_provider_gateway::codex::profile_journal::Journal,
        store: &mut impl ai_provider_gateway::codex::profile_journal::AnchorStore,
        key: &ai_provider_gateway::AccountKey,
        scope: &ai_provider_gateway::Scope,
        epoch: &ProviderAccountKey,
        source: &mut V,
        confirmed: bool,
    ) -> Result<ai_provider_gateway::codex::profile_journal::SelectionReview, crate::provider_auth_launcher::Error> {
        use crate::{canonical_auth, native_registration::Registry, provider_auth_launcher::Error as LaunchError};
        if !confirmed || key.account.as_str() != epoch.id.as_str() {
            return Err(LaunchError::Denied);
        }
        let (instance, broker) = self.ready_parts().map_err(|_| LaunchError::Denied)?;
        broker.maintain_once(&SystemClock, 0).await.map_err(LaunchError::Broker)?;
        let result = async {
            let registry = Registry::open(instance.as_ref()).await.map_err(LaunchError::Registry)?;
            canonical_auth::scope(instance.as_ref(), key, scope).await.map_err(LaunchError::Authority)?;
            let before = SystemClock.now_ms().map_err(LaunchError::Broker)?;
            canonical_auth::check_native_broker(broker, key, before).await.map_err(LaunchError::Authority)?;
            let observed = SystemClock.now_ms().map_err(LaunchError::Broker)?;
            if observed < before { return Err(LaunchError::Denied); }
            let review = source.review(key, scope, observed).map_err(LaunchError::Registry)?;
            let now = SystemClock.now_ms().map_err(LaunchError::Broker)?;
            if now < observed || review.observed_ms < observed || review.observed_ms > now
                || &review.snapshot.key != key || &review.scope != scope || now >= review.expires_ms
            {
                return Err(LaunchError::Denied);
            }
            canonical_auth::check_native_broker(broker, key, now).await.map_err(LaunchError::Authority)?;
            let after = SystemClock.now_ms().map_err(LaunchError::Broker)?;
            if after < now || after >= review.expires_ms { return Err(LaunchError::Denied); }
            registry.review_existing(journal, store, &review, epoch, after)
                .await.map_err(LaunchError::Registry)?;
            let end = SystemClock.now_ms().map_err(LaunchError::Broker)?;
            if end < after || end >= review.expires_ms || end >= review.snapshot.valid_until_ms {
                return Err(LaunchError::Denied);
            }
            Ok(review)
        }.await;
        let maintained = broker.maintain_once(&SystemClock, 0).await.map_err(LaunchError::Broker);
        match (result, maintained) {
            (Ok(review), Ok(())) => Ok(review),
            (Err(error), _) | (_, Err(error)) => Err(error),
        }
    }

    /// Restore a saved native checkpoint only for the exact live account
    /// and retained broker. No new native process or session is started.
    pub async fn reconnect_codex(
        &mut self,
        journal: &ai_provider_gateway::codex::profile_journal::Journal,
        store: &mut impl ai_provider_gateway::codex::profile_journal::AnchorStore,
        selection: &ai_provider_gateway::codex::profile_journal::SelectionReview,
        review: &crate::canonical_provider::Review<'_>,
        revision: u64,
        checkpoint: &ai_provider_gateway::codex::checkpoint::RestoreReview,
        segment: ai_provider_gateway::lifecycle::sessions::Segment,
        pool: &mut ai_provider_gateway::lifecycle::Pool,
        book: &mut ai_provider_gateway::lifecycle::sessions::Book,
    ) -> Result<(), crate::canonical_auth::Error> {
        use crate::canonical_auth::{self, Error as AuthError};
        let (instance, broker) = self.ready_parts().map_err(|_| AuthError::Mismatch)?;
        broker.maintain_once(&SystemClock, 0).await.map_err(AuthError::Broker)?;
        let before = SystemClock.now_ms().map_err(AuthError::Broker)?;
        canonical_auth::check_native_broker(broker, &selection.snapshot.key, before).await?;
        let now = SystemClock.now_ms().map_err(AuthError::Broker)?;
        if now < before || now >= selection.expires_ms {
            return Err(AuthError::Mismatch);
        }
        let result = async {
            let registry = crate::native_registration::Registry::open(instance.as_ref())
                .await.map_err(|_| AuthError::Mismatch)?;
            registry.review_existing(journal, store, selection, review.account, now)
                .await.map_err(|_| AuthError::Mismatch)?;
            let fresh = SystemClock.now_ms().map_err(AuthError::Broker)?;
            if fresh < now || fresh >= selection.expires_ms {
                return Err(AuthError::Mismatch);
            }
            canonical_auth::check_native_broker(broker, &selection.snapshot.key, fresh).await?;
            let at = SystemClock.now_ms().map_err(AuthError::Broker)?;
            if at < fresh || at >= selection.expires_ms {
                return Err(AuthError::Mismatch);
            }
            canonical_auth::reconnect_codex(
                instance.as_ref(), journal, store, selection, review, revision,
                checkpoint, segment, pool, book, at,
            ).await
        }.await;
        let maintained = broker.maintain_once(&SystemClock, 0).await.map_err(AuthError::Broker);
        result.and(maintained)
    }

    /// Revoke the exact current account across F01, the native journal and
    /// the broker. Keep the owner available for explicit physical logout.
    pub async fn revoke_codex(
        &mut self,
        journal: &mut ai_provider_gateway::codex::profile_journal::Journal,
        store: &mut impl ai_provider_gateway::codex::profile_journal::AnchorStore,
        key: &ai_provider_gateway::AccountKey,
        epoch: &ProviderAccountKey,
        generation: u64,
        confirmed: bool,
        evidence: &ai_domain::EvidenceId,
    ) -> Result<Vec<ai_provider_gateway::credential_broker::Grant>, crate::canonical_auth::Error> {
        use crate::canonical_auth::{self, Error as AuthError};
        if !confirmed { return Err(AuthError::Mismatch); }
        let (instance, broker) = self.management_parts().map_err(|_| AuthError::Mismatch)?;
        let now = match SystemClock.now_ms() {
            Ok(now) => now,
            Err(error) => {
                let _ = broker.suspend_registered(&SystemClock).await;
                return Err(AuthError::Broker(error));
            }
        };
        let result = canonical_auth::revoke_codex_with_broker(
            instance.as_ref(), journal, store, broker, key, epoch, generation,
            now, true, evidence,
        ).await;
        if result.is_err() {
            let _ = broker.suspend_registered(&SystemClock).await;
        }
        let maintained = broker.maintain_once(&SystemClock, 0).await.map_err(AuthError::Broker);
        match (result, maintained) {
            (Ok(stops), Ok(())) => Ok(stops),
            (Err(error), _) | (_, Err(error)) => Err(error),
        }
    }

    /// Physical native logout is a distinct, explicitly reviewed operation
    /// after all durable fences and supervisor release. No automatic retry.
    pub async fn logout_codex(
        &mut self,
        journal: &mut ai_provider_gateway::codex::profile_journal::Journal,
        store: &mut impl ai_provider_gateway::codex::profile_journal::AnchorStore,
        epoch: &ProviderAccountKey,
        original_generation: u64,
        prepared: ai_provider_gateway::lifecycle::process::logout::Prepared,
        decoder: &ai_provider_gateway::codex::wire_v2::Decoder,
        host: &mut impl ai_provider_gateway::lifecycle::process::logout::Host,
        group: ai_provider_gateway::lifecycle::process::cgroup::Group,
        timeout_ms: u64,
        clock: impl FnMut() -> u64,
    ) -> Result<ai_domain::EvidenceId, crate::canonical_auth::Error> {
        use crate::canonical_auth::{self, Error as AuthError};
        let (instance, broker) = self.management_parts().map_err(|_| AuthError::Mismatch)?;
        broker.maintain_once(&SystemClock, 0).await.map_err(AuthError::Broker)?;
        let result = canonical_auth::logout_codex_with_broker(
            instance.as_ref(), journal, store, broker, epoch, original_generation,
            prepared, decoder, host, group, timeout_ms, clock,
        ).await;
        if result.is_err() {
            let _ = broker.suspend_registered(&SystemClock).await;
        }
        let maintained = broker.maintain_once(&SystemClock, 0).await.map_err(AuthError::Broker);
        match (result, maintained) {
            (Ok(evidence), Ok(())) => Ok(evidence),
            (Err(error), _) | (_, Err(error)) => Err(error),
        }
    }

    /// An uncertain native effect is reconciled under the management gate,
    /// even when the broker is suspended. This cannot reactivate an epoch.
    pub async fn reconcile_codex_uncertain(
        &mut self,
        journal: &mut ai_provider_gateway::codex::profile_journal::Journal,
        store: &mut impl ai_provider_gateway::codex::profile_journal::AnchorStore,
        key: &ai_provider_gateway::AccountKey,
        epoch: Option<&ProviderAccountKey>,
        source: &mut impl crate::canonical_auth::UncertainRecoverySource,
        confirmed: bool,
        clock: impl FnMut() -> u64,
    ) -> Result<(), crate::canonical_auth::Error> {
        use crate::canonical_auth::{self, Error as AuthError};
        if !confirmed { return Err(AuthError::Mismatch); }
        let (instance, broker) = self.management_parts().map_err(|_| AuthError::Mismatch)?;
        let result = canonical_auth::reconcile_uncertain_codex(
            instance.as_ref(), journal, store, broker, key, epoch, source, true, clock,
        ).await;
        let maintained = broker.maintain_once(&SystemClock, 0).await.map_err(AuthError::Broker);
        result.and(maintained)
    }
}

impl ProductCredentials {
    #[cfg(feature = "claude-profile-lab")]
    pub async fn register_claude<A: ai_provider_gateway::claude::manual::authorization::Authority>(
        &mut self,
        session: &ai_domain::SessionId,
        selection: &mut ai_provider_gateway::claude::manual::native::catalog::Selection<A>,
        terminal: &mut crate::provider_auth_launcher::Terminal,
        native_clock: impl FnMut() -> u64,
    ) -> Result<ProviderAccountKey, crate::claude_accounts::Error> {
        let (db, broker) = self.ready_parts().map_err(|_| crate::claude_accounts::Error::Review)?;
        let uid = linux::local_uid().map_err(|_| crate::claude_accounts::Error::Review)?;
        let description = format!(
            "Register native Claude subscription account {} / owner {} / session {}",
            selection.account().account.as_str(), selection.account().owner.as_str(), session.as_str()
        );
        let approved = terminal.challenge(&description, std::time::Duration::from_secs(20))
            .await.map_err(|_| crate::claude_accounts::Error::Review)?;
        if !approved{return Err(crate::claude_accounts::Error::Review);}
        broker.maintain_once(&SystemClock,0).await.map_err(crate::claude_accounts::Error::Broker)?;
        let result=crate::claude_accounts::register(db,uid,session,broker,selection,true,native_clock).await;
        let maintained=broker.maintain_once(&SystemClock,0).await;
        if matches!(&result,Err(crate::claude_accounts::Error::ReconciliationRequired))||maintained.is_err(){
            let _=broker.suspend_registered(&SystemClock).await;
        }
        match(result,maintained){
            (Ok(account),Ok(()))=>Ok(account),
            (Err(error),_)=>Err(error),
            (Ok(_),Err(_))=>Err(crate::claude_accounts::Error::ReconciliationRequired),
        }
    }
    /// Transfer the exact broker and database to the shared registered
    /// Claude host. No second database open, vault or credential startup.
    /// On refusal return the original owner (including recovery state).
    #[cfg(feature = "claude-native-linux-lab")]
    pub fn into_shared(self) -> Result<SharedProductCredentials, Self> {
        if !self.summary().available || self.summary().dispatch_held != Some(false) {
            return Err(self);
        }
        let Self { state, instance, installation, witness_collection } = self;
        match state {
            Started::Suspended(broker) => Ok(SharedProductCredentials {
                instance, installation, witness_collection,
                credentials: Arc::new(tokio::sync::Mutex::new(broker)),
            }),
            state @ Started::Recovery(_) => Err(Self {state, instance, installation, witness_collection}),
        }
    }
}
#[cfg(feature = "claude-native-linux-lab")]
pub struct SharedProductCredentials {
    instance: Arc<Instance>,
    installation: Hash,
    witness_collection: String,
    credentials: crate::claude_service::SharedCredentials<LeasedStore<LinuxStore>>,
}
#[cfg(feature = "claude-native-linux-lab")]
impl SharedProductCredentials {
    /// Require suspension as well as exclusive ownership. A reference
    /// count alone is not evidence that a dropped native owner cleaned up.
    /// The returned owner must independently review cleanup before enabling.
    pub fn try_into_exclusive(self) -> Result<ProductCredentials, Self> {
        let suspended = self.credentials.try_lock().is_ok_and(|broker| !broker.available() && !broker.dispatch_held());
        if !suspended {return Err(self);}
        let Self {instance, credentials, installation, witness_collection} = self;
        match Arc::try_unwrap(credentials) {
            Ok(broker) => Ok(ProductCredentials {instance, installation, witness_collection, state: Started::Suspended(broker.into_inner())}),
            Err(credentials) => Err(Self {instance, credentials, installation, witness_collection}),
        }
    }
    /// Maintain the same durable broker, even when the native host is idle.
    pub async fn maintain_once(&self) -> Result<(), Error> {
        let mut broker = tokio::time::timeout(std::time::Duration::from_millis(250), self.credentials.lock())
            .await.map_err(|_| Error::Denied)?;
        broker.maintain_once(&SystemClock, 0).await.map_err(Error::Host)
    }
    /// Suspend the original durable broker and deliver registered stops.
    pub async fn suspend(&self)->Result<(),Error>{
        let mut broker=tokio::time::timeout(std::time::Duration::from_millis(250),self.credentials.lock())
            .await.map_err(|_|Error::Denied)?;
        broker.suspend_registered(&SystemClock).await.map_err(Error::Host)
    }
    pub fn bind_inventory(&self)->Result<CredentialInventory,ControlError>{
        Ok(CredentialInventory{
            instance:Arc::clone(&self.instance),
            listener:linux::Listener::bind_product_credentials(self.instance.instance_directory())?,
        })
    }
    /// Physical authority/launcher and authenticated UI are mandatory.
    /// The native host opens from the existing F01 and F18 owners; failure
    /// after a partial listener bind returns the retained service for drain.
    pub async fn open_claude<L, V, A, U>(
        &self,
        request: crate::claude_service::pinned::NativeRequest,
        account: &ProviderAccountKey,
        session: &ai_domain::SessionId,
        clock: ai_provider_gateway::claude::manual::live_surface::SessionClock,
        launcher: L,
        painter: V,
        authority: A,
        observer: Box<dyn ai_provider_gateway::claude::manual::config_review::Observer>,
        ui: U,
        revision: u64,
    ) -> Result<
        (crate::claude_service::pinned::HostedPinnedService<L,V,A,U,LeasedStore<LinuxStore>>,
         ai_provider_gateway::claude::manual::dispatch::control::wire::worker::linux::broker::Revocation<ai_provider_gateway::claude::manual::live_surface::SessionClock,U>),
        crate::claude_service::pinned::HostedOpenError<
          crate::claude_service::pinned::RegisteredPinnedService<L,V,A,U,LeasedStore<LinuxStore>>,
          ai_provider_gateway::claude::manual::dispatch::control::wire::worker::linux::broker::Revocation<ai_provider_gateway::claude::manual::live_surface::SessionClock,U>>,
    >
    where
        L: ai_provider_gateway::claude::manual::linux_platform::AtomicLauncher,
        V: ai_provider_gateway::claude::manual::live_surface::local_panel::Painter,
        A: ai_provider_gateway::claude::manual::authorization::Authority,
        U: ai_provider_gateway::claude::manual::dispatch::control::wire::worker::linux::broker::NativeUi,
    {
        crate::claude_service::pinned::open_hosted_shared(
            Arc::clone(&self.instance), request, account, session, Arc::clone(&self.credentials),
            clock, launcher, painter, authority, observer, ui, revision,
        ).await
    }
}
fn configuration_valid(installation: Hash, witness: &str, vault: &str, confirmed: bool) -> bool {
    confirmed
        && installation != [0; 32]
        && !witness.trim().is_empty()
        && !vault.trim().is_empty()
        && witness != vault
}
/// Explicit daemon entrypoint. Startup commands change startup journals.
/// Serve retains the same lease and exposes only read-only metadata.
/// Never accept credentials or provider secrets here.
pub const CLI_HELP: &str = "\nLinux product credential startup (opt-in, offline exclusive lease):\n  ai-daemon product-credentials reopen <dir> <installation-hex> <witness-collection> <vault-collection> --reviewed-boundary\n  ai-daemon product-credentials provision <dir> <installation-hex> <witness-collection> <vault-collection> --reviewed-boundary\n  ai-daemon product-credentials serve <dir> <installation-hex> <witness-collection> <vault-collection> --reviewed-boundary\n  ai-daemon product-credentials registry-init <dir> <installation-hex> <witness-collection> <vault-collection> --reviewed-boundary\n  ai-daemon product-credentials codex-journal-init <dir> <installation-hex> <witness-collection> <vault-collection> --reviewed-boundary\n  ai-daemon product-credentials codex-journal-check <dir> <installation-hex> <witness-collection> <vault-collection> --reviewed-boundary\n  ai-daemon product-credentials codex-account-check <dir> <installation-hex> <witness-collection> <vault-collection> --reviewed-boundary <id> <epoch> (offline anchored inspection; no login)\n  ai-daemon product-credentials status <dir>\n  ai-daemon product-credentials recover-socket <dir> --confirm (offline only)\n  ai-daemon product-credentials accounts <dir> [<after-id> <after-epoch>]\n  ai-daemon product-credentials account <dir> <id> <epoch>\n  ai-daemon product-credentials current-accounts <dir> [<after-id>]\n  ai-daemon product-credentials codex-host-review <codex> <binary-sha> <gate> <gate-sha> <profile> <config-sha> <workspace> <cgroup>\n  ai-daemon product-credentials claude-external-preview <dir> <installation-hex> <witness-collection> <vault-collection> --reviewed-boundary <account> <executable> <workspace|-> <open|resume|auth-status|auth-login|auth-logout>\n  ai-daemon product-credentials claude-external-run <dir> <installation-hex> <witness-collection> <vault-collection> --reviewed-boundary <account> <executable> <workspace|-> <open|resume|auth-status|auth-login|auth-logout> <sha256>\n  ai-daemon product-credentials claude-external-review <dir> <installation-hex> <witness-collection> <vault-collection> --reviewed-boundary\n  ai-daemon product-credentials claude-external-release <dir> <installation-hex> <witness-collection> <vault-collection> --reviewed-boundary <review-token>\n  Claude external commands are local human-only, unmanaged official CLI use. No provider routing, prompt capture, account registration or automatic release.\n  ai-daemon product-credentials claude-diagnostic <dir> <profile-id> (read-only, explicitly published sample)\n  ai-daemon product-credentials claude-profiles <dir> [<after-profile-id>] (native metadata only)\n  Startup requires fresh controlling-terminal confirmation. Serve keeps the broker suspended and publishes read-only IPC until SIGINT/SIGTERM. Status/accounts do not reopen the database.\n";
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StartupAction {
    Reopen,
    Provision,
    Serve,
    RegistryInit,
    CodexJournalInit,
    CodexJournalCheck,
    CodexAccountCheck,
}
fn installation_hex(raw: &str) -> Option<Hash> {
    if raw.len() != 64
        || !raw
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    let mut result = [0; 32];
    for (i, pair) in raw.as_bytes().chunks_exact(2).enumerate() {
        let text = std::str::from_utf8(pair).ok()?;
        result[i] = u8::from_str_radix(text, 16).ok()?;
    }
    (result != [0; 32]).then_some(result)
}
fn collection_path(raw: &str) -> bool {
    raw.strip_prefix("/org/freedesktop/secrets/collection/")
        .is_some_and(|id| {
            !id.is_empty()
                && id.len() <= 160
                && id != "session"
                && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
}
fn cli_error() -> std::io::Error {
    std::io::Error::other("product credential startup refused")
}
pub async fn run_cli(args: &[std::ffi::OsString]) -> Result<bool, std::io::Error> {
    if !args.first().is_some_and(|a| a == "product-credentials") {
        return Ok(false);
    }
    if args.len() == 2 && args[1] == "--help" {
        print!("{CLI_HELP}");
        #[cfg(feature="linux-mcp-oauth")]
        println!("  ai-daemon product-credentials connector-consent <dir> <owner> <workspace> <project> <conversation> (foreground review only)");
        #[cfg(feature="claude-native-linux-lab")]
        print!("{}",claude::NATIVE_CLI_HELP);
        return Ok(true);
    }
    #[cfg(feature="linux-mcp-oauth")]
    if args.get(1).is_some_and(|a|a=="connector-consent"){
        return connector_consent::run_client_cli(args).await;
    }
    if args.get(1).is_some_and(|a| a == "codex-host-review") {
        return codex_physical::review_cli(args);
    }
    if args.get(1).is_some_and(|a| a == "recover-socket") {
        let [_, _, dir, confirm] = args else {
            return Err(cli_error());
        };
        if confirm != "--confirm" {
            return Err(cli_error());
        }
        let dir = linux::checked_directory(Path::new(dir)).map_err(|_| cli_error())?;
        let instance = Instance::open(&dir).await.map_err(|_| cli_error())?;
        let uid = linux::local_uid().map_err(|_| cli_error())?;
        if instance
            .local_owner_id(uid)
            .await
            .map_err(|_| cli_error())?
            .is_none()
        {
            return Err(cli_error());
        }
        let removed = linux::remove_abandoned_product_credentials_socket(&dir)
            .await
            .map_err(|_| cli_error())?;
        instance.close().await;
        println!("credential_inventory_socket_removed={removed}");
        return Ok(true);
    }
    if args
        .get(1)
        .is_some_and(|a| a == "status" || a == "accounts" || a == "account" || a == "current-accounts" || a == "claude-diagnostic" || a == "claude-profiles")
    {
        return inventory_cli(args).await;
    }
    // Normalize legacy external commands to the single reviewed native owner.
    #[cfg(feature="claude-native-linux-lab")]
    let legacy_args=match args.get(1).and_then(|a|a.to_str()){
        Some("claude-external-preview"|"claude-external-run"|"claude-external-review"|"claude-external-release")=>{
            let op=args[1].to_str().ok_or_else(cli_error)?.strip_prefix("claude-external-").ok_or_else(cli_error)?;
            let mut normalized=args.get(..7).ok_or_else(cli_error)?.to_vec();
            normalized[1]="claude-native".into();
            normalized.push(op.into());
            normalized.extend_from_slice(&args[7..]);
            Some(normalized)
        }
        _=>None,
    };
    #[cfg(feature="claude-native-linux-lab")]
    let args=legacy_args.as_deref().unwrap_or(args);
    #[cfg(feature="claude-native-linux-lab")]
    let native_action=if args.get(1).is_some_and(|a|a=="claude-native"){
        Some(claude::NativeCli::parse(args.get(7..).ok_or_else(cli_error)?).ok_or_else(cli_error)?)
    }else{None};
    #[cfg(feature="claude-native-linux-lab")]
    let args=if native_action.is_some(){&args[..7]}else{args};
    let inspection = if args.get(1).is_some_and(|a| a == "codex-account-check") {
        let [_, _, _, _, _, _, _, id, epoch] = args else { return Err(cli_error()); };
        let id = id.to_str().ok_or_else(cli_error)?;
        let epoch = epoch.to_str().ok_or_else(cli_error)?.parse::<u64>().map_err(|_| cli_error())?;
        if ai_domain::JobId::parse(id).is_err() || epoch != 1 {
            return Err(cli_error());
        }
        Some(ProviderAccountKey { id: id.into(), epoch })
    } else { None };
    let args = if inspection.is_some() { &args[..7] } else { args };
    let [_, action, dir, installation, witness, vault, confirmation] = args else {
        return Err(cli_error());
    };
    let action = match action.to_str() {
        #[cfg(feature="claude-native-linux-lab")]
        Some("claude-native") => StartupAction::Reopen,
        Some("reopen") => StartupAction::Reopen,
        Some("provision") => StartupAction::Provision,
        Some("serve") => StartupAction::Serve,
        Some("registry-init") => StartupAction::RegistryInit,
        Some("codex-journal-init") => StartupAction::CodexJournalInit,
        Some("codex-journal-check") => StartupAction::CodexJournalCheck,
        Some("codex-account-check") => StartupAction::CodexAccountCheck,
        _ => return Err(cli_error()),
    };
    if confirmation != "--reviewed-boundary" {
        return Err(cli_error());
    }
    let installation_text = installation.to_str().ok_or_else(cli_error)?;
    let installation = installation_hex(installation_text).ok_or_else(cli_error)?;
    let witness = witness
        .to_str()
        .filter(|s| collection_path(s))
        .ok_or_else(cli_error)?;
    let vault = vault
        .to_str()
        .filter(|s| collection_path(s))
        .ok_or_else(cli_error)?;
    if witness == vault {
        return Err(cli_error());
    }
    let dir = ai_ipc::linux::checked_directory(Path::new(dir)).map_err(|_| cli_error())?;
    // Escape the displayed local path; an operator-visible confirmation must
    // not include terminal control sequences from filesystem names.
    let description = format!(
        "Credential authority {:?}\nDirectory: {:?}\nInstallation: {}\nWitness: {}\nVault: {}\nConfirm that the installation identity is stable outside app backups, both collections are private, persistent and excluded from backup/sync. This changes startup journals and leaves the broker suspended.",
        action, dir, installation_text, witness, vault
    );
    // Register before the startup effect so termination during confirmation
    // or a durable reopen is observed before the endpoint is published.
    let mut signals = if action == StartupAction::Serve {
        Some(ServiceSignals::register()?)
    } else {
        None
    };
    let mut terminal = crate::provider_auth_launcher::Terminal::open().map_err(|_| cli_error())?;
    if !terminal
        .challenge(&description, std::time::Duration::from_secs(20))
        .await
        .map_err(|_| cli_error())?
    {
        return Err(cli_error());
    }
    if let Some(signals) = signals.as_mut() {
        if signals.pending().await {
            return Err(cli_error());
        }
    }
    let mut owner = match action {
        StartupAction::Reopen | StartupAction::Serve | StartupAction::RegistryInit
        | StartupAction::CodexJournalInit | StartupAction::CodexJournalCheck | StartupAction::CodexAccountCheck => {
            ProductCredentials::reopen(&dir, installation, witness, vault, true).await
        }
        StartupAction::Provision => {
            ProductCredentials::provision(&dir, installation, witness, vault, true, true).await
        }
    }
    .map_err(|_| cli_error())?;
    let status = owner.summary();
    if status.available {
        return Err(cli_error());
    }
    // No raw recovery plan, vault locator, installation or provider identity
    // is printed. Recovery stays pending for an independent trusted host.
    println!(
        "credential_startup={:?} recovery_required={} available=false dispatch_held={}",
        action,
        status.recovery_required,
        status
            .dispatch_held
            .map_or("unknown", |v| if v { "true" } else { "false" })
    );
    #[cfg(feature="claude-native-linux-lab")]
    if let Some(native_action)=native_action{
        claude::run_native_cli(owner,native_action,&mut terminal).await?;
        return Ok(true);
    }
    if action == StartupAction::RegistryInit {
        let prompt = format!("Initialize the private non-secret native registration directory under {:?}. Existing registry paths will not be overwritten. No login or broker enablement.", dir);
        if !terminal.challenge(&prompt, std::time::Duration::from_secs(20))
            .await.map_err(|_| cli_error())? {
            return Err(cli_error());
        }
        let result = owner.initialize_native_registry(true).await.map_err(|_| cli_error());
        let suspended = owner.suspend().await.map_err(|_| cli_error());
        result.and(suspended)?;
        println!("native_registry_initialized=true authentication_enabled=false");
    }
    if action == StartupAction::CodexJournalInit {
        let prompt = format!("Initialize the private Codex journal under {:?} and its independent OS witness. Existing files or witness records will not be overwritten. No login or broker enablement.", dir);
        if !terminal.challenge(&prompt, std::time::Duration::from_secs(20))
            .await.map_err(|_| cli_error())? { return Err(cli_error()); }
        let result = owner.initialize_codex_journal(true).await.map_err(|_| cli_error());
        let suspended = owner.suspend().await.map_err(|_| cli_error());
        result.and(suspended)?;
        println!("codex_journal_initialized=true authentication_enabled=false");
    }
    if action == StartupAction::CodexJournalCheck {
        let result = owner.open_codex_journal().await.map(|_| ()).map_err(|_| cli_error());
        let suspended = owner.suspend().await.map_err(|_| cli_error());
        result.and(suspended)?;
        println!("codex_journal_published=true authentication_enabled=false");
    }
    if let Some(epoch) = inspection {
        // Use the existing offline owner and anchor, never a second lease or
        // a broker enablement to make the inspection appear more successful.
        let result = async {
            owner.require_external_idle().await?;
            let mut journal = owner.open_codex_journal().await.map_err(|_| cli_error())?;
            owner.inspect_codex_account_anchored(&mut journal, &epoch).await.map_err(|_| cli_error())
        }.await;
        let suspended = owner.suspend().await.map_err(|_| cli_error());
        let view = match (result, suspended) {
            (Ok(view), Ok(())) => view,
            (Err(error), _) | (_, Err(error)) => return Err(error),
        };
        println!("codex_account={} epoch={} profile_generation={} state={:?} observed_ms={} authorization=unverified",
            view.account.escape_default(), view.epoch,
            view.generation.map_or_else(|| "unknown".into(), |v| v.to_string()),
            view.state, view.observed_ms);
    }
    if let Some(signals) = signals.as_mut() {
        serve_inventory(&mut owner, &dir, signals).await?;
    }
    Ok(true)
}
impl ProductCredentials {
    async fn require_external_idle(&mut self) -> Result<(), std::io::Error> {
        if self.recovery_required() || self.summary().available
            || self.summary().dispatch_held != Some(false) { return Err(cli_error()); }
        self.maintain_once().await.map_err(|_| cli_error())?;
        if self.summary().available || self.summary().dispatch_held != Some(false) {
            return Err(cli_error());
        }
        Ok(())
    }
}

use ai_ipc::{control::ControlError, linux, product_credentials as wire};
struct ServiceSignals {
    interrupt: tokio::signal::unix::Signal,
    terminate: tokio::signal::unix::Signal,
}
impl ServiceSignals {
    fn register() -> Result<Self, std::io::Error> {
        use tokio::signal::unix::{SignalKind, signal};
        Ok(Self {
            interrupt: signal(SignalKind::interrupt())?,
            terminate: signal(SignalKind::terminate())?,
        })
    }
    async fn wait(&mut self) {
        tokio::select! {_=self.interrupt.recv()=>{},_=self.terminate.recv()=>{}}
    }
    async fn pending(&mut self) -> bool {
        tokio::select! {biased;_=self.wait()=>true,_=std::future::ready(())=>false}
    }
}
fn wire_account(r: ai_persistence::ProviderAccountSummary) -> wire::Account {
    wire::Account {
        id: r.key.id,
        epoch: r.key.epoch,
        provider: r.provider.as_str().into(),
        billing: match r.billing {
            ai_persistence::BillingKind::Subscription => "subscription",
            ai_persistence::BillingKind::Local => "local",
            ai_persistence::BillingKind::Api => "api",
        }.into(),
        bound_ms: r.bound_ms,
        revoked_ms: r.revoked_ms,
    }
}
async fn inventory_reply(
    db: &Instance,
    summary: Summary,
    uid: u32,
    request: wire::Request,
) -> wire::Reply {
    let mut reply = wire::Reply {
        version: wire::VERSION,
        sequence: request.sequence,
        state: wire::State::Unavailable as i32,
        ..Default::default()
    };
    if linux::local_uid().ok() != Some(uid) {
        return reply;
    }
    let state = if summary.recovery_required {
        wire::State::Recovery
    } else if summary.available && summary.dispatch_held == Some(false) {
        wire::State::Ready
    } else {
        wire::State::Suspended
    };
    match wire::validate_request(&request) {
        Ok(wire::Operation::Status) => {}
        #[cfg(feature="claude-native-linux-lab")]
        Ok(wire::Operation::ClaudeProfiles)=>{
            if state!=wire::State::Suspended||summary.dispatch_held!=Some(false){return reply;}
            let Ok((rows,more))=claude::native_profile_page(db,uid,&request.after_id).await else{return reply;};
            reply.claude_profiles=rows;
            reply.more=more;
        }
        Ok(wire::Operation::Accounts) => {
            let cursor = (!request.after_id.is_empty()).then_some(ProviderAccountKey {
                id: request.after_id,
                epoch: request.after_epoch,
            });
            let Ok(page) = db.list_provider_accounts(uid,cursor.as_ref(), wire::PAGE_LIMIT).await else {
                return reply;
            };
            reply.more = page.next.is_some();
            reply.accounts = page.records.into_iter().map(wire_account).collect();
        }
        Ok(wire::Operation::CurrentAccounts) => {
            let cursor = (!request.after_id.is_empty()).then_some(request.after_id.as_str());
            let Ok(page) = db.list_current_provider_accounts(uid,None,cursor,wire::PAGE_LIMIT).await else { return reply; };
            reply.more = page.next.is_some();
            reply.accounts = page.records.into_iter().map(wire_account).collect();
        }
        Ok(wire::Operation::Account) => {
            let key = ProviderAccountKey { id: request.after_id, epoch: request.after_epoch };
            let Ok(account) = db.provider_account(uid,&key).await else { return reply; };
            reply.accounts = account.into_iter().map(wire_account).collect();
        }
        _ => return reply,
    }
    reply.state = state as i32;
    reply
}
/// A read-only inventory listener that can be retained alongside an
/// admitted runtime, without opening a second instance or broker.
pub struct CredentialInventory {
    instance: Arc<Instance>,
    listener: linux::Listener,
}
impl ProductCredentials {
    pub fn bind_inventory(&self) -> Result<CredentialInventory, ControlError> {
        Ok(CredentialInventory {
            instance: Arc::clone(&self.instance),
            listener: linux::Listener::bind_product_credentials(self.instance.instance_directory())?,
        })
    }
}
impl CredentialInventory {
    /// Only read-only exchanges are subject to a short timeout. Neither
    /// socket requests nor client errors grant admission or alter the broker.
    pub async fn serve_once(&self, owner: &ProductCredentials) -> Result<bool, ControlError> {
        if !Arc::ptr_eq(&self.instance, &owner.instance) {
            return Err(ControlError::Identity);
        }
        self.serve_summary(owner.summary()).await
    }
    #[cfg(feature="claude-native-linux-lab")]
    pub async fn serve_shared_once(&self,owner:&SharedProductCredentials)->Result<bool,ControlError>{
        if !Arc::ptr_eq(&self.instance,&owner.instance){return Err(ControlError::Identity);}
        let summary={
            let broker=owner.credentials.try_lock().map_err(|_|ControlError::Unavailable)?;
            Summary{recovery_required:false,available:broker.available(),dispatch_held:Some(broker.dispatch_held())}
        };
        self.serve_summary(summary).await
    }
    async fn serve_summary(&self,summary:Summary)->Result<bool,ControlError>{
        self.serve_with(|uid,request|inventory_reply(&self.instance,summary,uid,request)).await
    }
    async fn serve_with<F,Fut>(&self,handler:F)->Result<bool,ControlError>
    where F:FnOnce(u32,wire::Request)->Fut,Fut:std::future::Future<Output=wire::Reply>{
        let peer = match tokio::time::timeout(std::time::Duration::from_millis(5), self.listener.accept()).await {
            Err(_) => return Ok(false),
            Ok(Err(ControlError::Identity)) => return Ok(false),
            Ok(Err(error)) => return Err(error),
            Ok(Ok(peer)) => peer,
        };
        match tokio::time::timeout(std::time::Duration::from_millis(20),
            linux::product_credentials_session(peer,handler)).await {
            Ok(Ok(())) => Ok(true),
            _ => Ok(false),
        }
    }
}
/// Only metadata reads may be cancelled by shutdown. Journal maintenance
/// runs outside select, so a signal cannot interrupt its durable writes.
/// No spawned/unbounded task, no auto-enable, no retry after anchor failure.
async fn serve_inventory(
    owner: &mut ProductCredentials,
    dir: &Path,
    signals: &mut ServiceSignals,
) -> Result<(), std::io::Error> {
    // All exits, including pre-bind failures and early termination, pass
    // through the shutdown fence. The listener is scoped to the admission
    // future and is dropped before that fence runs.
    let result=async{
        if signals.pending().await{return Ok(());}
        owner.maintain_once().await.map_err(|_|cli_error())?;
        if signals.pending().await{return Ok(());}
        let listener=linux::Listener::bind_product_credentials(dir).map_err(|_|cli_error())?;
        println!("product_credentials_ready=true authentication_enabled=false");
        let mut next=tokio::time::Instant::now()+std::time::Duration::from_secs(1);
        loop{
            if signals.pending().await{break;}
            if tokio::time::Instant::now()>=next{
                owner.maintain_once().await.map_err(|_|cli_error())?;
                next=tokio::time::Instant::now()+std::time::Duration::from_secs(1);
                continue;
            }
            tokio::select!{
                biased;
                _=signals.wait()=>break,
                _=tokio::time::sleep_until(next)=>{},
                peer=listener.accept()=>{
                    match peer{
                        Ok(peer)=>{
                            // A single slow peer is bounded by the earlier
                            // maintenance deadline and transport deadline.
                            let stopped=tokio::select!{
                                biased;
                                _=signals.wait()=>true,
                                _=tokio::time::sleep_until(next)=>false,
                                _=linux::product_credentials_session(peer,|uid,request|inventory_reply(&owner.instance,owner.summary(),uid,request))=>false,
                            };
                            if stopped{break;}
                        }
                        Err(ControlError::Identity)=>{},
                        Err(_)=>return Err(cli_error()),
                    }
                }
            }
        }
        Ok(())
    }.await;
    // Remove endpoint before shutdown fencing. Recovery owner is already
    // suspended and must not reconcile without separate physical evidence.
    let stopped = if owner.recovery_required() {
        Ok(())
    } else {
        owner.suspend().await.map_err(|_| cli_error())
    };
    result.and(stopped)
}
async fn inventory_cli(args: &[std::ffi::OsString]) -> Result<bool, std::io::Error> {
    if let [_,cmd,dir,id]=args{
        if cmd=="claude-diagnostic"{
            let id=id.to_str().ok_or_else(cli_error)?;
            let snapshot=linux::product_claude_diagnostic_request(Path::new(dir),id,1)
                .await.map_err(|_|cli_error())?;
            let report=snapshot.current(id).ok_or_else(cli_error)?;
            println!("profile={} reported_login={} reported_plan={} identity_present={} expiry_present={} authorization=unverified",
                report.profile_id.escape_default(),report.login,report.plan,report.identity_present,report.expiry_present);
            return Ok(true);
        }
    }
    let native=match args{
        [_,cmd,dir] if cmd=="claude-profiles"=>Some((dir,"")),
        [_,cmd,dir,id] if cmd=="claude-profiles"=>Some((dir,id.to_str().ok_or_else(cli_error)?)),
        _=>None,
    };
    if let Some((dir,after))=native{
        let page=linux::product_claude_profiles_request(Path::new(dir),after,1)
            .await.map_err(|_|cli_error())?;
        println!("native_profiles_only=true authorization=unverified");
        for row in page.profiles(){
            println!("profile={} paths_available={} private_paths_ready={}",
                row.profile_id.escape_default(),row.paths_available,row.private_paths_ready);
        }
        if let Some(cursor)=page.next_after(){println!("next_profile={}",cursor.escape_default());}
        return Ok(true);
    }
    let (dir, operation, after_id, after_epoch) = match args {
        [_, cmd, dir] if cmd == "status" => (dir, wire::Operation::Status, String::new(), 0),
        [_, cmd, dir] if cmd == "accounts" => (dir, wire::Operation::Accounts, String::new(), 0),
        [_, cmd, dir] if cmd == "current-accounts" => (dir, wire::Operation::CurrentAccounts, String::new(), 0),
        [_, cmd, dir, id] if cmd == "current-accounts" => (dir, wire::Operation::CurrentAccounts,
            id.to_str().ok_or_else(cli_error)?.to_owned(), 0),
        [_, cmd, dir, id, epoch] if cmd == "accounts" || cmd == "account" => (
            dir,
            if cmd == "account" { wire::Operation::Account } else { wire::Operation::Accounts },
            id.to_str().ok_or_else(cli_error)?.to_owned(),
            epoch
                .to_str()
                .ok_or_else(cli_error)?
                .parse::<u64>()
                .map_err(|_| cli_error())?,
        ),
        _ => return Err(cli_error()),
    };
    let request = wire::Request {
        version: wire::VERSION,
        sequence: 1,
        operation: operation as i32,
        after_id,
        after_epoch,
    };
    let reply = linux::product_credentials_request(Path::new(dir), request)
        .await
        .map_err(|_| cli_error())?;
    let state = wire::State::try_from(reply.state).map_err(|_| cli_error())?;
    if state == wire::State::Unavailable {
        return Err(cli_error());
    }
    println!("credential_state={state:?} broker_ready={} provider_login_verified=false", state == wire::State::Ready);
    if operation == wire::Operation::Account {
        println!("account_found={}", !reply.accounts.is_empty());
    }
    for account in &reply.accounts {
        println!(
            "account={} epoch={} provider={} billing={} bound_ms={} revoked_ms={}",
            account.id,
            account.epoch,
            account.provider,
            account.billing,
            account.bound_ms,
            account
                .revoked_ms
                .map_or_else(|| "none".into(), |v| v.to_string())
        );
    }
    if reply.more {
        let last = reply.accounts.last().ok_or_else(cli_error)?;
        if operation == wire::Operation::CurrentAccounts { println!("next_account={}", last.id); }
        else { println!("next_account={} next_epoch={}", last.id, last.epoch); }
    }
    Ok(true)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cli_identifiers_are_canonical_and_nonzero() {
        assert_eq!(installation_hex(&"01".repeat(32)), Some([1; 32]));
        assert!(installation_hex(&"00".repeat(32)).is_none());
        assert!(installation_hex(&"AA".repeat(32)).is_none());
        assert!(installation_hex("123").is_none());
        assert!(collection_path(
            "/org/freedesktop/secrets/collection/rustollama"
        ));
        for bad in [
            "default",
            "/org/freedesktop/secrets/collection/session",
            "/org/freedesktop/secrets/collection/a/b",
            "/org/freedesktop/secrets/collection/a\n",
        ] {
            assert!(!collection_path(bad));
        }
    }
    #[test]
    fn refuses_implicit_or_shared_collection_boundary() {
        assert!(!configuration_valid([0; 32], "w", "v", true));
        assert!(!configuration_valid([1; 32], "same", "same", true));
        assert!(!configuration_valid([1; 32], " ", "v", true));
        assert!(!configuration_valid([1; 32], "w", "v", false));
        assert!(configuration_valid([1; 32], "w", "v", true));
    }
}

impl ProductCredentials {
    /// Stage inert reviewed bytes while retaining the same F01 lease as
    /// final commit. This does not change installation or account metadata.
    pub async fn stage_connector_installation(
        &mut self,scope:&ai_tool_broker::Scope,
        catalog:&ai_tool_broker::marketplace_catalog::Catalog,
        manager:&ai_tool_broker::connectors::ConnectorManager,
        change:&ai_tool_broker::marketplace_catalog::Change,
        plan:&ai_tool_broker::installation_journal::Plan,
        policy:&ai_tool_broker::Policy,
        review:ai_tool_broker::marketplace_catalog::Review,
        journal_review:ai_tool_broker::Approval,deadline:u64,limits:ai_persistence::CasPhysicalLimits,
    )->Result<(),crate::connector_installation::Error>{
        let uid=ai_ipc::linux::local_uid().map_err(|_|crate::connector_installation::Error::Denied)?;
        let (instance,broker)=self.management_parts().map_err(|_|crate::connector_installation::Error::Denied)?;
        if broker.available()||broker.dispatch_held(){return Err(crate::connector_installation::Error::Denied);}
        crate::connector_installation::stage_f01(instance.as_ref(),uid,scope,catalog,manager,change,
            plan,policy,review,journal_review,deadline,limits).await
    }

    /// Compose marketplace lifecycle with the exact leased F01/F18 pair.
    /// Broker must already be suspended and accounts separately retired.
    /// Does not turn on the broker, reconnect accounts or expose an IPC action.
    pub async fn commit_connector_installation(
        &mut self,scope:&ai_tool_broker::Scope,
        catalog:&mut ai_tool_broker::marketplace_catalog::Catalog,
        manager:&mut ai_tool_broker::connectors::ConnectorManager,
        book:&mut ai_tool_broker::connector_oauth::custody::Book,
        change:ai_tool_broker::marketplace_catalog::Change,
        plan:ai_tool_broker::installation_journal::Plan,
        policy:&ai_tool_broker::Policy,
        review:ai_tool_broker::marketplace_catalog::Review,
        journal_review:ai_tool_broker::Approval,deadline:u64,
    )->Result<u64,crate::connector_installation::Error>{
        let uid=ai_ipc::linux::local_uid().map_err(|_|crate::connector_installation::Error::Denied)?;
        let (instance,broker)=self.management_parts().map_err(|_|crate::connector_installation::Error::Denied)?;
        crate::connector_installation::commit_f01(instance.as_ref(),uid,broker,scope,catalog,manager,
            book,change,plan,policy,review,journal_review,deadline).await
    }
}

impl ProductCredentials {
    pub async fn restore_connector_installations(&mut self,scope:&ai_tool_broker::Scope,
        catalog:&mut ai_tool_broker::marketplace_catalog::Catalog,
        manager:&mut ai_tool_broker::connectors::ConnectorManager,expected:u64,deadline:u64)
        ->Result<u64,crate::connector_installation::Error>{
        let uid=ai_ipc::linux::local_uid().map_err(|_|crate::connector_installation::Error::Denied)?;
        let (instance,broker)=self.management_parts().map_err(|_|crate::connector_installation::Error::Denied)?;
        if broker.available()||broker.dispatch_held(){return Err(crate::connector_installation::Error::Denied);}
        crate::connector_installation::restore_f01(instance.as_ref(),uid,scope,catalog,manager,expected,deadline).await
    }
    pub async fn preview_connector_retirement(&mut self,scope:&ai_tool_broker::Scope,provider:&str,deadline:u64)
        ->Result<crate::connector_installation::RetirementReview,crate::connector_installation::Error>{
        let uid=ai_ipc::linux::local_uid().map_err(|_|crate::connector_installation::Error::Denied)?;
        let (instance,broker)=self.management_parts().map_err(|_|crate::connector_installation::Error::Denied)?;
        crate::connector_installation::preview_retirement(instance.as_ref(),uid,broker,scope,provider,deadline).await
    }
    pub async fn retire_connector_accounts(&mut self,scope:&ai_tool_broker::Scope,
        manager:&mut ai_tool_broker::connectors::ConnectorManager,book:&mut ai_tool_broker::connector_oauth::custody::Book,
        review:crate::connector_installation::RetirementReview,policy:&ai_tool_broker::Policy,
        approval:ai_tool_broker::Approval)->Result<usize,crate::connector_installation::Error>{
        let uid=ai_ipc::linux::local_uid().map_err(|_|crate::connector_installation::Error::Denied)?;
        let (instance,broker)=self.management_parts().map_err(|_|crate::connector_installation::Error::Denied)?;
        crate::connector_installation::retire_reviewed(instance.as_ref(),uid,broker,scope,manager,book,review,policy,approval).await
    }
}

impl ProductCredentials {
    /// Resolve F13's projection through the actual F01 lease and F18 vault
    /// inventory. Only trusted foreground host code may call this; it does
    /// not reserve an intent or issue a grant, and returns no credential ref.
    pub async fn project_connector_dispatch(
        &mut self,intent:&ai_tool_broker::connectors::invocation::dispatcher::Intent,
        session:&ai_tool_broker::connectors::invocation::dispatcher::mcp::Session,
        catalog:&ai_persistence::CatalogKey,tool_id:&str,reviewed:&ai_persistence::DispatchIdentity,
        actor_ref:&str,
    )->Result<ai_tool_broker::connectors::invocation::dispatcher::f01::Projection,
        ai_tool_broker::connectors::invocation::dispatcher::JournalError>{
        use ai_tool_broker::connectors::invocation::dispatcher::JournalError;
        let uid=ai_ipc::linux::local_uid().map_err(|_|JournalError)?;
        let (instance,broker)=self.ready_parts().map_err(|_|JournalError)?;
        crate::connector_dispatch_backend::project(instance.as_ref(),uid,broker,intent,session,catalog,
            tool_id,reviewed,actor_ref).await
    }
}

#[cfg(feature="linux-mcp-oauth")]
impl ProductCredentials {
    /// Seal an already independently reviewed discovery; never run discovery
    /// on behalf of a model or automatically expose a tool. Same owner lease.
    pub async fn seal_connector_discovery(&mut self,scope:&ai_persistence::PreferenceScope,
        session:&ai_domain::SessionId,key:&ai_persistence::ConnectorAccountKey,
        record:&ai_tool_broker::connector_oauth::broker_record::Record,
        environment:ai_persistence::ConnectorEnvironment,expected:u64,
        target:&ai_tool_broker::mcp_discovery::Target,
        discovery:&ai_tool_broker::connectors::invocation::dispatcher::mcp::discovery::Discovery,
        catalog:&ai_tool_broker::connectors::invocation::dispatcher::mcp::ReviewedCatalog,
        policy:&ai_tool_broker::Policy,approval:ai_tool_broker::Approval,deadline:u64,
        limits:ai_persistence::CasPhysicalLimits)->Result<ai_persistence::CatalogKey,Error>{
        let uid=ai_ipc::linux::local_uid().map_err(|_|Error::Denied)?;
        let (db,broker)=self.ready_parts()?;
        let now=SystemClock.now_ms().map_err(Error::Host)?;
        if now>=deadline||deadline-now>60_000||deadline>approval.expires_ms()
            ||deadline>record.expires_ms()||deadline>discovery.snapshot().expires_ms(){
            return Err(Error::Denied);
        }
        let request=connector_discovery_review(scope,session,key,record,environment,expected,discovery,catalog,deadline);
        ai_tool_broker::installation_journal::require_review(&request,policy,approval,now).map_err(|_|Error::Denied)?;
        db.verify_live_tool_scope(uid,&record.binding().scope).await.map_err(Error::Store)?;
        let b=record.binding();
        let account=ai_provider_gateway::AccountKey{owner:b.scope.owner.clone(),
            provider:ai_provider_gateway::ProviderId::parse(&b.connector).map_err(|_|Error::Denied)?,
            account:ai_provider_gateway::AccountId::parse(&b.account).map_err(|_|Error::Denied)?};
        let credential=broker.select_credential(now,&account,ai_provider_gateway::credential_vault::Purpose::Connector)
            .await.map_err(Error::Host)?;
        if credential.id!=record.locator()||credential.generation!=record.generation(){return Err(Error::Denied);}
        let fresh=SystemClock.now_ms().map_err(Error::Host)?;
        if fresh<now||fresh>=deadline{return Err(Error::Denied);}
        let result=db.seal_brokered_mcp_catalog(uid,scope,session,key,record,environment,expected,target,discovery,catalog,
            fresh,limits).await.map_err(Error::Store)?;
        // Do not automatically replay an uncertain publication.
        let after=SystemClock.now_ms().map_err(Error::Host)?;
        if after<fresh||after>=deadline{return Err(Error::Denied);}
        db.verify_live_tool_scope(uid,&b.scope).await.map_err(Error::Store)?;
        Ok(result)
    }
}
/// Non-secret review identity for the exact discovery publication. The
/// provider response itself cannot mint this approval.
#[cfg(feature="linux-mcp-oauth")]
pub fn connector_discovery_review(scope:&ai_persistence::PreferenceScope,
    session:&ai_domain::SessionId,key:&ai_persistence::ConnectorAccountKey,
    record:&ai_tool_broker::connector_oauth::broker_record::Record,
    environment:ai_persistence::ConnectorEnvironment,expected:u64,
    discovery:&ai_tool_broker::connectors::invocation::dispatcher::mcp::discovery::Discovery,
    catalog:&ai_tool_broker::connectors::invocation::dispatcher::mcp::ReviewedCatalog,
    deadline:u64)->ai_tool_broker::Request{
    use sha2::{Digest,Sha256};
    let mut h=Sha256::new();h.update(b"rustollama.product.mcp.discovery-review.v1");
    fn field(h:&mut Sha256,s:&str){h.update((s.len() as u64).to_be_bytes());h.update(s.as_bytes());}
    match scope{
        ai_persistence::PreferenceScope::Global=>h.update([0]),
        ai_persistence::PreferenceScope::Workspace(id)=>{h.update([1]);field(&mut h,id.as_str());},
        ai_persistence::PreferenceScope::Project(id)=>{h.update([2]);field(&mut h,id.as_str());},
        ai_persistence::PreferenceScope::Session(id)=>{h.update([3]);field(&mut h,id.as_str());},
    }
    for s in [session.as_str(),key.installation.as_str(),key.account.as_str()]{field(&mut h,s);}
    h.update(key.epoch.to_be_bytes());h.update(expected.to_be_bytes());h.update(deadline.to_be_bytes());
    h.update(record.fingerprint());h.update(discovery.reviewed_digest(catalog));
    h.update(catalog.session().incarnation);
    h.update([match environment{ai_persistence::ConnectorEnvironment::Development=>1,
        ai_persistence::ConnectorEnvironment::Test=>2,ai_persistence::ConnectorEnvironment::Production=>3}]);
    ai_tool_broker::Request{scope:record.binding().scope.clone(),action:ai_tool_broker::Action::Install,
        fingerprint:h.finalize().into()}
}

#[cfg(feature="linux-mcp-oauth")]
pub mod connector_oauth_adoption;
#[cfg(feature="linux-mcp-oauth")]
impl ProductCredentials{
    pub async fn adopt_connector_oauth(&mut self,scope:&ai_persistence::PreferenceScope,
        session:&ai_domain::SessionId,binding:&ai_tool_broker::connector_oauth::Binding,
        manager:&mut ai_tool_broker::connectors::ConnectorManager,book:&mut ai_tool_broker::connector_oauth::custody::Book,
        slot:ai_provider_gateway::credential_vault::Slot,environment:ai_persistence::ConnectorEnvironment,
        policy:&ai_tool_broker::Policy,approval:ai_tool_broker::Approval,deadline:u64,limits:ai_persistence::CasPhysicalLimits,
    )->Result<(ai_persistence::ConnectorAccountKey,ai_tool_broker::connector_oauth::broker_record::Record),
        connector_oauth_adoption::Error>{
        let uid=ai_ipc::linux::local_uid().map_err(|_|connector_oauth_adoption::Error::Denied)?;
        let (db,broker)=self.ready_parts().map_err(|_|connector_oauth_adoption::Error::Denied)?;
        connector_oauth_adoption::adopt(db.as_ref(),uid,broker,scope,session,binding,manager,book,slot,
            environment,policy,approval,deadline,limits).await
    }
}

#[cfg(feature="linux-mcp-oauth")]
impl ProductCredentials{
    /// Mount for a synchronous authenticated host operation under the same
    /// leased Instance and broker. The service cannot outlive this borrow
    /// or be transferred to another thread. Never clone or reopen the vault.
    pub fn with_mounted_connector_service<H,A,T>(
        &mut self,scope:ai_tool_broker::Scope,run:ai_domain::RunId,epoch:[u8;32],
        host:H,accounts:Vec<crate::connector_dispatch_backend::resident::oauth_authority::RemoteAccount<A>>,
        consume:impl for<'a> FnOnce(&mut crate::connector_dispatch_backend::resident::oauth_authority::LocalService<'a,LeasedStore<LinuxStore>,H>)
            ->Result<T,ai_tool_broker::connectors::invocation::dispatcher::JournalError>,
    )->Result<T,ai_tool_broker::connectors::invocation::dispatcher::JournalError>
    where H:crate::connector_dispatch_backend::resident::oauth_authority::LocalHost,
        A:ai_tool_broker::connectors::invocation::dispatcher::mcp::remote::Authority+'static{
        use crate::connector_dispatch_backend::resident::oauth_authority::{LocalOAuthAuthority,mount};
        use ai_tool_broker::connectors::invocation::dispatcher::JournalError;
        if tokio::runtime::Handle::try_current().is_ok(){return Err(JournalError);}
        let uid=ai_ipc::linux::local_uid().map_err(|_|JournalError)?;
        let (db,broker)=self.ready_parts().map_err(|_|JournalError)?;
        let lease=tokio::sync::Mutex::new(broker);
        let authority=LocalOAuthAuthority::new(db.as_ref(),uid,scope,&lease,host)?;
        let now=SystemClock.now_ms().map_err(|_|JournalError)?;
        let mut service=mount(authority,run,epoch,accounts,now)?;
        consume(&mut service)
    }
}

#[cfg(feature="linux-mcp-oauth")]
pub mod connector_selection;

#[cfg(feature="linux-mcp-oauth")]
pub mod connector_login;

#[cfg(feature="linux-mcp-oauth")]
pub mod connector_orphan;

#[cfg(feature="linux-mcp-oauth")]
pub mod connector_consent;

#[cfg(feature="linux-mcp-oauth")]
pub mod connector_execution_consent;
