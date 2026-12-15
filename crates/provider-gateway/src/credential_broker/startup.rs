//! Principal-local startup composition. Requires an authenticated owner,
//! a provisioned per-principal directory with OS ACLs, and an external
//! rollback-protected anchor. The cooperative file lease is NOT an ACL,
//! OS identity proof, protection against a malicious same-user process,
//! or substitute for an external monotonic store. Never run this as IPC.
use super::{
    Hash, anchor, host,
    journal::{DurableBroker, JournalError, SqliteAuthorityJournal},
    recovery,
};
use crate::credential_vault::{
    BackendError, OsStore,
    journal::{DurableVault, SqliteJournal},
};
use ai_domain::OwnerId;
use sqlx::SqlitePool;
use std::{
    fs::OpenOptions,
    path::Path,
    sync::Arc,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Lease,
    Anchor,
    Entropy,
    Storage,
    Backend,
    Authority(JournalError),
    Vault(crate::credential_vault::journal::Error),
    Host(host::Error),
    Recovery(recovery::Error),
}
impl From<JournalError> for Error {
    fn from(error: JournalError) -> Self {
        Self::Authority(error)
    }
}
impl From<crate::credential_vault::journal::Error> for Error {
    fn from(error: crate::credential_vault::journal::Error) -> Self {
        Self::Vault(error)
    }
}

/// Own the open file for the entire service/recovery lifetime. All
/// cooperating processes MUST use the same preprovisioned file in the
/// authenticated user's ACL-protected directory. Never create, truncate,
/// unlink or replace it at runtime. Reject symlinks, relative paths and
/// non-regular files; this is not a race-proof path check without ACLs.
pub struct Lease {
    // The guard owns the canonical writer lease, directly or through F01.
    _guard: Box<dyn Send + Sync>,
}
impl Lease {
    pub fn acquire(path: &Path) -> Result<Self, Error> {
        if !path.is_absolute() {
            return Err(Error::Invalid);
        }
        let metadata = std::fs::symlink_metadata(path).map_err(|_| Error::Lease)?;
        if !metadata.file_type().is_file() {
            return Err(Error::Lease);
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .map_err(|_| Error::Lease)?;
        if !file.metadata().map_err(|_| Error::Lease)?.is_file() {
            return Err(Error::Lease);
        }
        fs2::FileExt::try_lock_exclusive(&file).map_err(|_| Error::Lease)?;
        Ok(Self { _guard: Box::new(file) })
    }

    /// Transfer ownership of the already acquired canonical host lease.
    /// Trusted in-process composition only: the guard MUST own the same
    /// exclusive instance lock used by all SQLite writers, and its last
    /// drop must release that lock. Never pass a request, marker, or bool
    /// as proof. This function does not authenticate a principal or acquire
    /// a lock; F01 validates the principal and owns the locked instance.
    pub fn retain_host_guard<T: Send + Sync + 'static>(guard: Arc<T>) -> Self {
        Self {
            _guard: Box::new(guard),
        }
    }
}

/// Keep the lease inside the backend, including across recovery -> service,
/// shared Arc/Mutex and shutdown. Backend is dropped before lease (field
/// order). No accessor may release the lease while the backend is live.
pub struct LeasedStore<B> {
    backend: B,
    _lease: Lease,
}
impl<B: OsStore> OsStore for LeasedStore<B> {
    fn read(&mut self, target: &str) -> Result<Vec<u8>, BackendError> {
        self.backend.read(target)
    }
    fn write(&mut self, target: &str, secret: &[u8]) -> Result<(), BackendError> {
        self.backend.write(target, secret)
    }
    fn delete(&mut self, target: &str) -> Result<(), BackendError> {
        self.backend.delete(target)
    }
}

struct SharedAnchor(Arc<dyn anchor::Store>);
impl anchor::Store for SharedAnchor {
    fn read(&self, key: &anchor::Key) -> Result<Option<anchor::Stamp>, anchor::Error> {
        self.0.read(key)
    }
    fn compare_exchange(
        &self,
        key: &anchor::Key,
        expected: Option<anchor::Stamp>,
        next: anchor::Stamp,
    ) -> Result<(), anchor::Error> {
        self.0.compare_exchange(key, expected, next)
    }
}

/// Always suspended on successful startup. Recovery cannot be converted to
/// a service without explicit recovery approval. Caller must authenticate
/// and explicitly re-enable the service after checking product supervisors.
pub enum Started<B> {
    Suspended(host::Service<LeasedStore<B>>),
    Recovery(recovery::Session<LeasedStore<B>>),
}

impl<B:OsStore> Started<B> {
    /// Local management can inspect the anchored pending recovery without
    /// enabling the service or relinquishing the canonical writer lease.
    pub async fn recovery_plan(&self) -> Result<Option<recovery::Plan>,Error>{
        match self {
            Self::Suspended(_) => Ok(None),
            Self::Recovery(session) => session.plan().await.map(Some).map_err(Error::Recovery),
        }
    }

    /// Recover a reservation interrupted BEFORE a durable redemption.
    /// This path is only for a suspended startup with no pending hold or
    /// vault intent. The original slot must be unclaimed and empty of
    /// secret bytes; an ambiguous claimed slot is never discarded.
    #[cfg(target_os="linux")]
    pub async fn discard_unstarted_git_slot(
        &mut self,slot:&host::contained_git::staging::cleanup::restart::CustodySlot,
        grant:&super::Grant,confirmed:bool,
    )->Result<(),Error>{
        let Self::Suspended(service)=self else {return Err(Error::Invalid);};
        service.restore_unstarted_git_custody(slot,grant,confirmed)
            .await.map_err(Error::Host)
    }

    /// Finish a physically verified close if its final journal CAS
    /// committed but in-memory release failed. The original slot must
    /// survive; unsealed claims or pending journals remain blocked.
    #[cfg(target_os="linux")]
    pub async fn release_closed_git_slot(
        &mut self,slot:&host::contained_git::staging::cleanup::restart::CustodySlot,
        grant:&super::Grant,confirmed:bool,
    )->Result<(),Error>{
        let Self::Suspended(service)=self else {return Err(Error::Invalid);};
        service.restore_closed_git_custody(slot,grant,confirmed)
            .await.map_err(Error::Host)
    }

    /// Daemon-facing single-slot recovery. Retain the slot on error or
    /// cancellation; only a successfully reconciled suspended service
    /// allows it to be reused. No release of the original writer lease
    /// during the awaited recovery.
    #[cfg(target_os="linux")]
    pub async fn reconcile_git_slot(
        self,clock:&impl host::Clock,approval:recovery::Approval,
        slot:&host::contained_git::staging::cleanup::restart::CustodySlot,
        boundary:&mut impl host::contained_git::staging::cleanup::restart::Boundary,
    )->Result<Self,Error>{
        let Self::Recovery(session)=self else {return Err(Error::Invalid);};
        let now=clock.now_ms().map_err(Error::Host)?;
        let service=slot.reconcile(session,now,approval,boundary).await.map_err(Error::Recovery)?;
        Ok(Self::Suspended(service))
    }

    /// Compose retained Git custody with startup recovery; on success
    /// return the same leased store in a suspended service. This is not
    /// a way to recreate custody after the owning daemon has exited.
    #[cfg(target_os="linux")]
    pub async fn reconcile_retained_git(
        self, clock:&impl host::Clock, approval:recovery::Approval,
        custody:&mut host::contained_git::staging::cleanup::restart::Custody,
        boundary:&mut impl host::contained_git::staging::cleanup::restart::Boundary,
    ) -> Result<Self,Error>{
        let Self::Recovery(session)=self else {return Err(Error::Invalid);};
        let now=clock.now_ms().map_err(Error::Host)?;
        let mut observer=custody.observer(boundary);
        let service=session.reconcile_git_inventory(now,approval,&mut observer)
            .await.map_err(Error::Recovery)?;
        Ok(Self::Suspended(service))
    }
}

pub struct Configuration {
    pool: SqlitePool,
    owner: OwnerId,
    installation: Hash,
    anchor: Arc<dyn anchor::Store>,
    lease: Lease,
}
impl Configuration {
    pub fn new(
        pool: SqlitePool,
        owner: OwnerId,
        installation: Hash,
        anchor: Arc<dyn anchor::Store>,
        lease: Lease,
    ) -> Result<Self, Error> {
        if installation == [0; 32] {
            return Err(Error::Invalid);
        }
        Ok(Self {
            pool,
            owner,
            installation,
            anchor,
            lease,
        })
    }

    /// Explicit alternative for application-only backup rollback. It is
    /// valid only when Credential Manager and installation identity are
    /// excluded from all application backups and restores, and F01 has
    /// authenticated the Windows principal and canonical writer lease.
    /// Full OS/profile rollback is NOT covered. No automatic fallback.
    #[cfg(all(windows, feature = "windows-credential-store"))]
    pub fn windows_application_backup_anchor(
        pool: SqlitePool,
        owner: OwnerId,
        installation: Hash,
        lease: Lease,
        independent_backup_boundary_confirmed: bool,
    ) -> Result<Self, Error> {
        if !independent_backup_boundary_confirmed {
            return Err(Error::Invalid);
        }
        let witness = crate::credential_vault::windows_store::WindowsApplicationAnchor::new(
            owner.clone(),
            installation,
        )
        .map_err(|_| Error::Anchor)?;
        Self::new(pool, owner, installation, Arc::new(witness), lease)
    }

    /// Application-backup witness only; caller authenticates the local
    /// session and verifies the persistent independent collection boundary.
    #[cfg(all(target_os = "linux", feature = "linux-credential-store"))]
    pub fn linux_application_backup_anchor(
        pool: SqlitePool, owner: OwnerId, installation: Hash, lease: Lease,
        collection: &str, boundary_verified: bool,
    ) -> Result<Self, Error> {
        let witness = crate::credential_vault::linux_store::LinuxApplicationAnchor::open(
            owner.clone(), installation, collection, boundary_verified,
        ).map_err(|_| Error::Anchor)?;
        Self::new(pool, owner, installation, Arc::new(witness), lease)
    }

    #[cfg(all(target_os = "linux", feature = "linux-credential-store"))]
    pub async fn reopen_linux(self, clock: &impl host::Clock, collection: &str,
        local_verified: bool,
    ) -> Result<Started<crate::credential_vault::linux_store::LinuxStore>, Error> {
        self.reopen(clock, || crate::credential_vault::linux_store::LinuxStore::open(collection, local_verified)).await
    }

    #[cfg(all(target_os = "linux", feature = "linux-credential-store"))]
    pub async fn provision_linux(self, clock: &impl host::Clock, confirmed: bool,
        collection: &str, local_verified: bool,
    ) -> Result<Started<crate::credential_vault::linux_store::LinuxStore>, Error> {
        self.provision(clock, confirmed, || crate::credential_vault::linux_store::LinuxStore::open(collection, local_verified)).await
    }

    fn keys(&self) -> Result<(anchor::Key, anchor::Key), Error> {
        let authority = anchor::Key::new(
            self.installation,
            self.owner.clone(),
            anchor::Kind::Authority,
        )
        .map_err(|_| Error::Invalid)?;
        let vault = anchor::Key::new(self.installation, self.owner.clone(), anchor::Kind::Vault)
            .map_err(|_| Error::Invalid)?;
        Ok((authority, vault))
    }

    fn journals(
        &self,
        a: anchor::Key,
        v: anchor::Key,
    ) -> Result<(SqliteAuthorityJournal, SqliteJournal), Error> {
        let authority = SqliteAuthorityJournal::anchored(
            self.pool.clone(),
            self.owner.clone(),
            anchor::Binding::new(a, Box::new(SharedAnchor(self.anchor.clone()))),
        )?;
        let vault = SqliteJournal::anchored(
            self.pool.clone(),
            self.owner.clone(),
            anchor::Binding::new(v, Box::new(SharedAnchor(self.anchor.clone()))),
        )?;
        Ok((authority, vault))
    }

    /// Check both external stamps before opening either journal. Never infer
    /// a trusted revision from SQLite or silently provision a missing anchor.
    /// The vault is checked/opened before the authority increments its epoch.
    /// A partial operation is fail-closed and needs fresh recovery, not retry.
    pub async fn reopen<B: OsStore>(
        self,
        clock: &impl host::Clock,
        backend: impl FnOnce() -> Result<B, BackendError>,
    ) -> Result<Started<B>, Error> {
        let (a, v) = self.keys()?;
        let ar = self
            .anchor
            .read(&a)
            .map_err(|_| Error::Anchor)?
            .ok_or(Error::Anchor)?
            .revision;
        let vr = self
            .anchor
            .read(&v)
            .map_err(|_| Error::Anchor)?
            .ok_or(Error::Anchor)?
            .revision;
        let (aj, vj) = self.journals(a, v)?;
        let now = clock.now_ms().map_err(Error::Host)?;
        let epoch = fresh_epoch()?;
        // Backend::open may perform a real OS probe. Authenticate BOTH
        // journals before that side effect, not merely their revisions.
        aj.preflight(ar, epoch, now).await?;
        vj.preflight(vr, now).await?;
        let backend = LeasedStore {
            backend: backend().map_err(|_| Error::Backend)?,
            _lease: self.lease,
        };
        let fresh = clock.now_ms().map_err(Error::Host)?;
        if fresh < now {
            return Err(Error::Host(host::Error::Clock));
        }
        let vault = DurableVault::open(backend, vj, vr, fresh).await?;
        let authority = DurableBroker::open_suspended(aj, ar, epoch, fresh).await?;
        classify(authority, vault).await
    }

    /// Windows product entrypoint: the OS store opens only after the
    /// same preflight and while the cooperative lease is already owned.
    #[cfg(all(windows, feature = "windows-credential-store"))]
    pub async fn reopen_windows(
        self,
        clock: &impl host::Clock,
    ) -> Result<Started<crate::credential_vault::windows_store::WindowsStore>, Error> {
        self.reopen(
            clock,
            crate::credential_vault::windows_store::WindowsStore::open,
        )
        .await
    }

    #[cfg(all(windows, feature = "windows-credential-store"))]
    pub async fn provision_windows(
        self,
        clock: &impl host::Clock,
        confirmed: bool,
    ) -> Result<Started<crate::credential_vault::windows_store::WindowsStore>, Error> {
        self.provision(
            clock,
            confirmed,
            crate::credential_vault::windows_store::WindowsStore::open,
        )
        .await
    }

    /// Explicit first installation only. Both external stamps and both
    /// tables must be empty BEFORE backend or journal effects. Partial
    /// provisioning never auto-repairs; an operator must investigate.
    /// The database schema must already have been applied by F01.
    pub async fn provision<B: OsStore>(
        self,
        clock: &impl host::Clock,
        confirmed: bool,
        backend: impl FnOnce() -> Result<B, BackendError>,
    ) -> Result<Started<B>, Error> {
        if !confirmed {
            return Err(Error::Invalid);
        }
        let (a, v) = self.keys()?;
        if self.anchor.read(&a).map_err(|_| Error::Anchor)?.is_some()
            || self.anchor.read(&v).map_err(|_| Error::Anchor)?.is_some()
        {
            return Err(Error::Anchor);
        }
        let authority_rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM credential_authority")
            .fetch_one(&self.pool)
            .await
            .map_err(|_| Error::Storage)?;
        let vault_rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM credential_registry")
            .fetch_one(&self.pool)
            .await
            .map_err(|_| Error::Storage)?;
        if authority_rows != 0 || vault_rows != 0 {
            return Err(Error::Invalid);
        }
        let (aj, vj) = self.journals(a, v)?;
        let now = clock.now_ms().map_err(Error::Host)?;
        let epoch = fresh_epoch()?;
        let backend = LeasedStore {
            backend: backend().map_err(|_| Error::Backend)?,
            _lease: self.lease,
        };
        let fresh = clock.now_ms().map_err(Error::Host)?;
        if fresh < now {
            return Err(Error::Host(host::Error::Clock));
        }
        let vault = DurableVault::initialize(backend, vj, fresh).await?;
        let authority = DurableBroker::initialize_suspended(aj, epoch, fresh).await?;
        classify(authority, vault).await
    }
}

fn fresh_epoch() -> Result<Hash, Error> {
    let mut epoch = [0; 32];
    getrandom::fill(&mut epoch).map_err(|_| Error::Entropy)?;
    if epoch == [0; 32] {
        return Err(Error::Entropy);
    }
    Ok(epoch)
}

async fn classify<B: OsStore>(
    authority: DurableBroker,
    vault: DurableVault<LeasedStore<B>>,
) -> Result<Started<B>, Error> {
    authority.verify_current().await?;
    vault.verify_current().await?;
    if authority.recovery_required() || vault.pending().is_some() {
        let session = recovery::Session::new(authority, vault).map_err(Error::Recovery)?;
        // A contradictory recovery state is not a usable session.
        session.plan().await.map_err(Error::Recovery)?;
        Ok(Started::Recovery(session))
    } else {
        Ok(Started::Suspended(
            host::Service::new(authority, vault).map_err(Error::Host)?,
        ))
    }
}
