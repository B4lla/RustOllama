//! F01-owned Codex startup. All state and the actual OS witness remain
//! under one authenticated principal's Instance lease. No direct IPC
//! construction, no automatic provisioning or enabling after restart.
use ai_domain::{EvidenceId, OwnerId};
use ai_persistence::{Instance, StoreError};
use ai_provider_gateway::{
    codex::{account_registry::{self, PrivateOwnerProtection, Registry}, anchor_store::Protection,
        profile_journal::{self, Journal}, protected_anchor::ProtectedAnchor},
    credential_broker::{anchor::{Kind, Store}, host::{self, Clock, Service},
        startup::{self, Configuration, Lease, LeasedStore, Started}},
    credential_vault::{BackendError, OsStore},
    lifecycle::{self, Pool, Limits, sessions::Book},
};
use sha2::{Digest, Sha256};
use std::{fs, path::{Path, PathBuf}, sync::Arc};
use tokio::sync::Mutex;

type Profiles = Registry<PrivateOwnerProtection, ProtectedAnchor>;
#[derive(Debug)]
pub enum Error {
    Storage(StoreError), SchemaPending, Principal, Path, Entropy,
    Profile(profile_journal::Error), Registry(lifecycle::process::Error),
    Startup(startup::Error), Broker(host::Error), Lifecycle(lifecycle::Error),
    Sessions(lifecycle::sessions::Error), RecoveryRequired,
}
impl From<StoreError> for Error { fn from(e: StoreError) -> Self { Self::Storage(e) } }
impl From<profile_journal::Error> for Error { fn from(e: profile_journal::Error) -> Self { Self::Profile(e) } }
impl From<startup::Error> for Error { fn from(e: startup::Error) -> Self { Self::Startup(e) } }
impl From<host::Error> for Error { fn from(e: host::Error) -> Self { Self::Broker(e) } }

/// Installation identity is provided by the independent provisioning
/// authority outside application backups. Not read from state.sqlite3.
pub struct Installation {
    pub owner: OwnerId,
    pub installation: [u8;32],
    pub witness: Arc<dyn Store>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode { ProvisionConfirmed, Reopen }
fn local_uid() -> Result<u32, Error> {
    let (a, _b) = tokio::net::UnixStream::pair().map_err(|_| Error::Principal)?;
    Ok(a.peer_cred().map_err(|_| Error::Principal)?.uid())
}
fn id(installation: [u8;32], owner: &OwnerId, purpose: &[u8]) -> [u8;32] {
    let mut h = Sha256::new();
    h.update(b"rust-ai/codex-runtime/v1");
    h.update(installation);
    h.update((owner.as_str().len() as u64).to_le_bytes());
    h.update(owner.as_str().as_bytes());
    h.update(purpose);
    h.finalize().into()
}
fn directory(path: &Path, uid: u32) -> Result<(), Error> {
    use std::os::unix::fs::MetadataExt;
    let m = fs::symlink_metadata(path).map_err(|_| Error::Path)?;
    if !path.is_absolute() || fs::canonicalize(path).map_err(|_| Error::Path)? != path
        || !m.is_dir() || m.uid() != uid || m.mode() & 0o077 != 0 { return Err(Error::Path); }
    Ok(())
}
fn sync_directory(path: &Path) -> Result<(), Error> {
    fs::File::open(path).and_then(|f| f.sync_all()).map_err(|_| Error::Path)
}
fn fresh_epoch() -> Result<[u8;32], Error> {
    let mut epoch = [0;32];
    getrandom::fill(&mut epoch).map_err(|_| Error::Entropy)?;
    if epoch == [0;32] { return Err(Error::Entropy); }
    Ok(epoch)
}

/// Keeps the exclusive F01 Instance and dependent service alive in the
/// correct drop order; only borrows are provided to internal handlers.
pub struct Runtime<B> {
    service: Arc<Mutex<Service<LeasedStore<B>>>>,
    registry: Profiles,
    journal: Journal,
    profile_anchor: ProtectedAnchor,
    pool: Pool,
    book: Book,
    db: Instance,
    uid: u32,
    owner: OwnerId,
    profile_path: PathBuf,
}
pub enum Opened<B> {
    Suspended(Runtime<B>),
    BrokerRecovery { session: ai_provider_gateway::credential_broker::recovery::Session<LeasedStore<B>>, db: Instance },
}
impl<B: OsStore> Runtime<B> {
    /// F01 migration 0044 is a dependency; deliberately do not create
    /// private shadow tables, infer a schema or repair a missing witness.
    pub async fn open(db: Instance, install: Installation, mode: Mode, limits: Limits,
        clock: &impl Clock, backend: impl FnOnce() -> Result<B, BackendError>) -> Result<Opened<B>, Error> {
        let uid = local_uid()?;
        if install.installation == [0;32] || !db.local_owner_matches(uid, &install.owner).await? {
            return Err(Error::Principal);
        }
        if !db.provider_schema_ready().await? { return Err(Error::SchemaPending); }
        let root = db.directory().join("codex-authority");
        let profile_path = root.join("profiles.journal");
        let registry_path = root.join("accounts.journal");
        let profile_id = id(install.installation, &install.owner, b"profile");
        let registry_id = id(install.installation, &install.owner, b"registry");
        let now = clock.now_ms()?;
        let epoch = fresh_epoch()?;
        let pool = Pool::new(epoch, limits, now).map_err(Error::Lifecycle)?;
        let book = Book::new(epoch, now).map_err(Error::Sessions)?;

        // Explicit new directory only. Partial provisioning is never
        // repeated by deleting it or deriving a witness from local files.
        let (journal, mut profile_anchor, registry) = match mode {
            Mode::ProvisionConfirmed => {
                for kind in [Kind::CodexProfiles, Kind::CodexRegistry] {
                    let key = ai_provider_gateway::credential_broker::anchor::Key::new(
                        install.installation, install.owner.clone(), kind).map_err(|_| Error::Principal)?;
                    if install.witness.read(&key).map_err(|_| Error::RecoveryRequired)?.is_some() {
                        return Err(Error::RecoveryRequired);
                    }
                }
                use std::os::unix::fs::DirBuilderExt;
                let mut builder = fs::DirBuilder::new(); builder.mode(0o700);
                builder.create(&root).map_err(|_| Error::Path)?;
                directory(&root, uid)?;
                sync_directory(db.directory())?;
                let journal = Journal::create(&profile_path, profile_id)?;
                journal.review_file(&profile_path, &mut PrivateOwnerProtection::new(uid))?;
                sync_directory(&root)?;
                let profile_anchor = ProtectedAnchor::provision(install.witness.clone(),
                    install.installation, install.owner.clone(), Kind::CodexProfiles, journal.anchor()?, true)?;
                let initial = account_registry::initial_anchor(&install.owner, registry_id).map_err(Error::Registry)?;
                let reg_anchor = ProtectedAnchor::provision(install.witness.clone(),
                    install.installation, install.owner.clone(), Kind::CodexRegistry, initial, true)?;
                let registry = Registry::create(&registry_path, install.owner.clone(), registry_id,
                    PrivateOwnerProtection::new(uid), reg_anchor).map_err(Error::Registry)?;
                (journal, profile_anchor, registry)
            }
            Mode::Reopen => {
                directory(&root, uid)?;
                let profile_anchor = ProtectedAnchor::open(install.witness.clone(), install.installation,
                    install.owner.clone(), Kind::CodexProfiles)?;
                let reg_anchor = ProtectedAnchor::open(install.witness.clone(), install.installation,
                    install.owner.clone(), Kind::CodexRegistry)?;
                let journal = Journal::open(&profile_path, profile_id)?;
                journal.review_file(&profile_path, &mut PrivateOwnerProtection::new(uid))?;
                let registry = Registry::open(&registry_path, install.owner.clone(), registry_id,
                    PrivateOwnerProtection::new(uid), reg_anchor).map_err(Error::Registry)?;
                (journal, profile_anchor, registry)
            }
        };
        journal.require_published(&mut profile_anchor)?;
        let (sql, guard) = db.provider_storage();
        let configuration = Configuration::new(sql, install.owner.clone(), install.installation,
            install.witness, Lease::retain_host_guard(guard))?;
        let started = match mode {
            Mode::ProvisionConfirmed => configuration.provision(clock, true, backend).await?,
            Mode::Reopen => configuration.reopen(clock, backend).await?,
        };
        match started {
            Started::Recovery(session) => Ok(Opened::BrokerRecovery { session, db }),
            Started::Suspended(service) => Ok(Opened::Suspended(Self {
                service: service.shared(), registry, journal, profile_anchor, pool, book,
                db, uid, owner: install.owner, profile_path,
            })),
        }
    }

    /// Independent principal-owned startup review; incomplete registry
    /// claims and unverified previous child cleanup keep dispatch closed.
    pub async fn activate(&mut self, clock: &impl Clock, confirmed: bool,
        authority: &mut impl StartupAuthority) -> Result<(), Error> {
        if !confirmed || local_uid()? != self.uid || !self.db.local_owner_matches(self.uid, &self.owner).await? {
            return Err(Error::Principal);
        }
        self.journal.review_file(&self.profile_path, &mut PrivateOwnerProtection::new(self.uid))?;
        let anchor = self.journal.require_published(&mut self.profile_anchor)?;
        if !self.registry.startup_ready(&self.journal, &mut self.profile_anchor).map_err(Error::Registry)? {
            return Err(Error::RecoveryRequired);
        }
        let now = clock.now_ms()?;
        let evidence = authority.verify_no_old_workers(&self.owner, anchor, now)?;
        let after = clock.now_ms()?;
        if after < now || after.saturating_sub(now) > 10_000 || evidence.as_str().is_empty()
            || self.journal.require_published(&mut self.profile_anchor)? != anchor {
            return Err(Error::RecoveryRequired);
        }
        self.service.lock().await.set_available(after, true, true).await?;
        Ok(())
    }
    pub async fn suspend(&mut self, clock: &impl Clock) -> Result<(), Error> {
        self.service.lock().await.set_available(clock.now_ms()?, false, true).await?;
        Ok(())
    }
    /// Real account service, authenticated against F01's owner on each use.
    pub async fn account_page(&mut self, after: Option<&ai_provider_gateway::AccountId>, limit: usize)
        -> Result<ai_provider_gateway::credential_broker::host::codex_accounts::AccountPage, crate::codex_accounts::Error> {
        let mut broker = self.service.lock().await;
        let mut accounts = crate::codex_accounts::Accounts::attach(&mut self.db, self.uid, self.owner.clone(),
            &mut *broker, &mut self.journal, &mut self.profile_anchor, &mut self.pool).await?;
        accounts.page(&mut self.registry, after, limit).await
    }
    /// Close never implicitly activates or removes credentials.
    pub async fn shutdown(self, clock: &impl Clock) -> Result<(), Error> {
        let Self { service, registry, journal, profile_anchor, pool, book, db, .. } = self;
        let result = service.lock().await.set_available(clock.now_ms()?, false, true).await;
        drop(service); drop(registry); drop(journal); drop(profile_anchor); drop(pool); drop(book);
        db.close().await;
        result?;
        Ok(())
    }
}
pub trait StartupAuthority {
    /// Inspect actual process containment, previous profile claims and
    /// pending callbacks for the exact principal. No boolean supplied by
    /// an IPC requester can satisfy this check.
    fn verify_no_old_workers(&mut self, owner: &OwnerId,
        profile_anchor: ai_provider_gateway::codex::checkpoint::Anchor, now: u64) -> Result<EvidenceId, Error>;
}

#[cfg(feature = "linux-codex-store")]
impl Installation {
    /// Real Linux Secret Service witness; boundary review is provided by
    /// authenticated host configuration, not the model or an IPC flag.
    pub fn linux(owner: OwnerId, installation: [u8;32], collection: &str,
        boundary_verified: bool) -> Result<Self, Error> {
        let witness = Configuration::linux_anchor_store(owner.clone(), installation, collection, boundary_verified)?;
        Ok(Self { owner, installation, witness })
    }
}
