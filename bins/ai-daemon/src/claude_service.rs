//! Local human-only Claude control service. Selection, storage leases,
//! native lifecycle and actual Linux IPC are composed in one owner.
//! No default login, authority, platform, remote/model route or auto-start.
use ai_persistence::{Instance, StoreError};
use ai_provider_gateway::{
    AccountId, AccountKey, ProviderId, Scope,
    claude::manual::{
        EpochId,
        authorization::{self, AuthorizedHost},
        config_review,
        dispatch::{
            self,
            control::{
                self, Control,
                wire::{
                    self,
                    worker::{
                        self, Worker,
                        linux::{self, Admission, Endpoint, Listener},
                    },
                },
            },
        },
        host::{Platform, PreparedHost},
        journal::{self, Journal},
        native::catalog::{self, Catalog},
        observed::ObservedHost,
    },
};
use std::{future::Future, path::Path, sync::Arc, time::Duration};
use tokio::time::{Instant, MissedTickBehavior, interval};

const TICK: Duration = Duration::from_millis(20);
const DRAIN_LIMIT: Duration = Duration::from_secs(10);
type NativeHost<P, A> = AuthorizedHost<ObservedHost<PreparedHost<P>>, A>;

#[derive(Debug)]
pub enum Error {
    Directory,
    Owner,
    Store(StoreError),
    Journal(journal::Error),
    Catalog(catalog::Error),
    Dispatch(dispatch::Error),
    Control(control::Error),
    Endpoint(linux::Error),
    Broker(wire::Error),
    Clock,
    Unresolved,
}
/// Parameters supplied by trusted application code after explicit account
/// selection. No network request decoder or caller-supplied identity grant.
pub struct Request {
    pub account: AccountId,
    pub scope: Scope,
    pub epoch: EpochId,
}
/// Owns both the SQLite instance lease and the journal lease (inside the
/// dispatcher). The endpoint is dropped before the instance. A caller must
/// retain this service when shutdown reports Unresolved, and continue
/// privileged cleanup. A drop is not a release proof.
pub struct Service<P: Platform, A: authorization::Authority, B: wire::Authority, C: Admission> {
    endpoint: Endpoint<NativeHost<P, A>, B, C>,
    instance: Arc<Instance>,
    stopping: bool,
}
impl<P: Platform, A: authorization::Authority, B: wire::Authority, C: Admission>
    Service<P, A, B, C>
{
    /// Explicit activation; the caller must supply independently authenticated
    /// human admission/approval and physical native platform. The platform
    /// and broker must use the same monotonic time domain and bounded effects.
    /// No default, mock, or unauthenticated fallback can be constructed here.
    pub async fn open(
        dir: &Path,
        request: Request,
        platform: P,
        authority: A,
        observer: Box<dyn config_review::Observer>,
        broker: B,
        admission: C,
    ) -> Result<Self, Error> {
        let dir = ai_ipc::linux::checked_directory(dir).map_err(|_| Error::Directory)?;
        let uid = ai_ipc::linux::local_uid().map_err(|_| Error::Owner)?;
        let instance = Instance::open(&dir).await.map_err(Error::Store)?;
        Self::open_instance(
            dir.as_path(),
            uid,
            Arc::new(instance),
            request,
            platform,
            authority,
            observer,
            broker,
            admission,
        )
        .await
    }
    async fn open_instance(
        dir: &Path,
        uid: u32,
        instance: Arc<Instance>,
        request: Request,
        platform: P,
        authority: A,
        observer: Box<dyn config_review::Observer>,
        broker: B,
        admission: C,
    ) -> Result<Self, Error> {
        if instance.instance_directory() != dir {
            return Err(Error::Directory);
        }
        let owner = instance
            .local_owner_id(uid)
            .await
            .map_err(Error::Store)?
            .ok_or(Error::Owner)?;
        if owner != request.scope.owner {
            return Err(Error::Owner);
        }
        // F01 is the canonical live project/conversation catalog. Never
        // admit a native session solely on a caller-supplied scope.
        let (live_owner, reference) = instance
            .live_subagent_scope(uid, &request.scope.conversation)
            .await
            .map_err(Error::Store)?
            .ok_or(Error::Owner)?;
        if live_owner != owner
            || reference.workspace != request.scope.workspace
            || request.scope.project.as_ref() != Some(&reference.project)
        {
            return Err(Error::Owner);
        }
        let key = AccountKey {
            owner: owner.clone(),
            provider: ProviderId::parse("claude").map_err(|_| Error::Owner)?,
            account: request.account,
        };
        let journal = Journal::open(dir).map_err(Error::Journal)?;
        let catalog = Catalog::open(journal, owner).map_err(Error::Catalog)?;
        // Selection takes the same lease into the dispatcher. It rejects
        // pending reservations; never select a new account during recovery.
        let selection = catalog
            .select(&key, &request.scope, authority, || Ok(platform.now_ms()))
            .map_err(Error::Catalog)?;
        let before = platform.now_ms();
        let dispatcher = selection
            .into_dispatcher(platform, observer, request.epoch.clone())
            .map_err(Error::Dispatch)?;
        let now = broker.now_ms().map_err(|_| Error::Clock)?;
        if now < before {
            return Err(Error::Clock);
        }
        let control = Control::new(dispatcher, request.epoch, now).map_err(Error::Control)?;
        let worker = Worker::new(control, broker);
        // Bind only after account, storage and control are ready. Failed bind
        // cannot leave an externally reachable half-configured service.
        let listener = Listener::bind(dir).map_err(Error::Endpoint)?;
        let endpoint = Endpoint::new(listener, worker, admission);
        Ok(Self {
            endpoint,
            instance,
            stopping: false,
        })
    }
    pub fn quiescent(&self) -> bool {
        self.endpoint.quiescent()
    }
    pub fn stopping(&self) -> bool {
        self.stopping
    }
    /// Trusted local UI event only, not a daemon IPC or tool action.
    /// Broker authenticates the exact physical gesture and session.
    pub fn local_terminal(
        &mut self,
        key: &control::SessionKey,
        sequence: u64,
        action: ai_provider_gateway::claude::manual::live_surface::local_panel::LocalAction,
    ) -> Result<ai_provider_gateway::claude::manual::live_surface::local_panel::LocalResult, Error>
    {
        if self.stopping {
            return Err(Error::Unresolved);
        }
        self.endpoint
            .local_terminal(key, sequence, action)
            .map_err(Error::Endpoint)
    }
    /// Poll one bounded unit of work. A socket or ownership error closes
    /// admission; cleanup can continue through the same retained service.
    pub fn tick(&mut self) -> Result<worker::Progress, Error> {
        match self.endpoint.tick() {
            Ok(progress) => Ok(progress),
            Err(error) => {
                let _ = self.stop_admission();
                Err(Error::Endpoint(error))
            }
        }
    }
    pub fn stop_admission(&mut self) -> Result<(), Error> {
        self.stopping = true;
        self.endpoint.shutdown().map_err(Error::Endpoint)
    }
    /// Privileged host recovery, never a request exposed on the socket.
    /// No new account or session may be admitted after shutdown.
    pub fn recover(&mut self) -> Result<(), Error> {
        if !self.stopping {
            return Err(Error::Unresolved);
        }
        self.endpoint.recover().map_err(Error::Endpoint)
    }
    /// Drive the actual socket and independent ownership polling until an
    /// external shutdown future resolves or an error occurs. Skip missed
    /// ticks rather than burst; a stalled caller cannot create a catch-up
    /// loop. Cancelling this borrowed future does not drop the service.
    pub async fn serve_until(&mut self, stop: impl Future<Output = ()>) -> Result<(), Error> {
        if self.stopping {
            return Err(Error::Unresolved);
        }
        tokio::pin!(stop);
        let mut ticks = interval(TICK);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                biased;
                _=&mut stop=>{
                    let stopped=self.stop_admission();
                    let drained=self.drain().await;
                    stopped?;
                    return drained;
                }
                _=ticks.tick()=>{
                    if let Err(error)=self.tick(){
                        let _=self.drain().await;
                        return Err(error);
                    }
                }
            }
        }
    }
    /// Bounded drain attempt. On timeout, keep leases and native ownership
    /// in self, report Unresolved and let the trusted host reconcile. A
    /// successful return means worker quiescence, not completion of a task.
    pub async fn drain(&mut self) -> Result<(), Error> {
        if !self.stopping {
            return Err(Error::Unresolved);
        }
        let until = Instant::now() + DRAIN_LIMIT;
        let mut ticks = interval(TICK);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            if self.quiescent() {
                return Ok(());
            }
            if Instant::now() >= until {
                return Err(Error::Unresolved);
            }
            tokio::select! {
                biased;
                _=tokio::time::sleep_until(until)=>return Err(Error::Unresolved),
                _=ticks.tick()=>{let _=self.endpoint.tick();}
            }
        }
    }
    /// Only release both leases when shutdown has been requested and all
    /// ownership has been proved released. On refusal return the owner.
    pub async fn close(self) -> Result<(), Self> {
        if !self.stopping || !self.quiescent() {
            return Err(self);
        }
        let Self {
            endpoint, instance, ..
        } = self;
        drop(endpoint);
        // A shared product lease belongs to the broker/recovery owner too.
        // Never close its pool or release its lock from this service.
        if let Ok(instance) = Arc::try_unwrap(instance) {
            instance.close().await;
        }
        Ok(())
    }
}

/// Separate offline startup recovery owner. It does not construct a selected
/// dispatcher or bind a listener, and does not require the old account to
/// be logged in. Native release must still be independently established.
pub struct RecoveryService<P: Platform> {
    recovery: ai_provider_gateway::claude::manual::recovery::Recovery<P>,
    instance: Instance,
}
#[derive(Debug)]
pub enum RecoveryError {
    Directory,
    Owner,
    Store(StoreError),
    Journal(journal::Error),
    Native(ai_provider_gateway::claude::manual::recovery::Error),
}
impl<P: Platform> RecoveryService<P> {
    pub async fn open(dir: &Path, epoch: EpochId, platform: P) -> Result<Self, RecoveryError> {
        let dir = ai_ipc::linux::checked_directory(dir).map_err(|_| RecoveryError::Directory)?;
        let uid = ai_ipc::linux::local_uid().map_err(|_| RecoveryError::Owner)?;
        let instance = Instance::open(&dir).await.map_err(RecoveryError::Store)?;
        let owner = instance
            .local_owner_id(uid)
            .await
            .map_err(RecoveryError::Store)?
            .ok_or(RecoveryError::Owner)?;
        let journal = Journal::open(&dir).map_err(RecoveryError::Journal)?;
        let recovery = ai_provider_gateway::claude::manual::recovery::Recovery::open(
            journal, &owner, epoch, platform,
        )
        .map_err(RecoveryError::Native)?;
        Ok(Self { recovery, instance })
    }
    pub fn status(&self) -> ai_provider_gateway::claude::manual::recovery::Status {
        self.recovery.status()
    }
    pub fn reconcile(&mut self) -> Result<(), RecoveryError> {
        self.recovery.reconcile().map_err(RecoveryError::Native)
    }
    pub async fn close(self) -> Result<(), Self> {
        if !self.recovery.resolved() {
            return Err(self);
        }
        let Self { recovery, instance } = self;
        drop(recovery);
        instance.close().await;
        Ok(())
    }
}

/// Explicit offline socket cleanup. It is intentionally forbidden while
/// a native reservation is pending, even if the old socket is unreachable.
pub async fn remove_stale_socket(dir: &Path) -> Result<bool, Error> {
    let dir = ai_ipc::linux::checked_directory(dir).map_err(|_| Error::Directory)?;
    let uid = ai_ipc::linux::local_uid().map_err(|_| Error::Owner)?;
    let instance = Instance::open(&dir).await.map_err(Error::Store)?;
    instance
        .local_owner_id(uid)
        .await
        .map_err(Error::Store)?
        .ok_or(Error::Owner)?;
    let journal = Journal::open(&dir).map_err(Error::Journal)?;
    if journal.pending().map_err(Error::Journal)? {
        return Err(Error::Unresolved);
    }
    let result = linux::remove_abandoned_socket(&dir)
        .await
        .map_err(Error::Endpoint);
    drop(journal);
    instance.close().await;
    result
}

/// Composition helper for the actual Linux platform adapters. This does
/// not instantiate an AtomicLauncher, authorization broker or GUI.
#[cfg(feature = "claude-native-linux-lab")]
pub async fn open_native_linux<L, C, V, A, B, D>(
    dir: &Path,
    request: Request,
    launcher: L,
    clock: C,
    painter: V,
    parent: std::path::PathBuf,
    size: ai_provider_gateway::claude::manual::live_surface::linux_pty::Size,
    authority: A,
    observer: Box<dyn config_review::Observer>,
    broker: B,
    admission: D,
) -> Result<
    Service<ai_provider_gateway::claude::manual::linux_platform::LinuxPlatform<L, C, V>, A, B, D>,
    Error,
>
where
    L: ai_provider_gateway::claude::manual::linux_platform::AtomicLauncher,
    C: ai_provider_gateway::claude::manual::live_surface::Clock + Clone,
    V: ai_provider_gateway::claude::manual::live_surface::local_panel::Painter,
    A: authorization::Authority,
    B: wire::Authority,
    D: Admission,
{
    let platform = ai_provider_gateway::claude::manual::linux_platform::LinuxPlatform::new(
        launcher, clock, painter, parent, size,
    );
    Service::open(
        dir, request, platform, authority, observer, broker, admission,
    )
    .await
}

/// Concrete process-pinned broker composition for the trusted application.
/// The same clock must have been supplied to account/config observers before
/// selection. No default launcher, approval UI or synthetic event source.
#[cfg(feature = "claude-native-linux-lab")]
pub mod pinned {
    use super::*;
    use ai_provider_gateway::claude::manual::{
        ProcessRef,
        dispatch::control::wire::worker::linux::broker::{
            self, Admit, Broker, NativeUi, Revocation,
        },
        linux_platform::{AtomicLauncher, LinuxPlatform},
        live_surface::{SessionClock, linux_pty::Size, local_panel::Painter},
    };
    pub type PinnedService<L, V, A, U> = Service<
        LinuxPlatform<L, SessionClock, V>,
        A,
        Broker<SessionClock, U>,
        Admit<SessionClock, U>,
    >;
    pub struct NativeRequest {
        pub session: Request,
        pub ui_process: ProcessRef,
        pub ui_executable: std::path::PathBuf,
        pub delegated_parent: std::path::PathBuf,
        pub size: Size,
    }
    /// The caller obtains UI process identity from its trusted launcher,
    /// not from an IPC request. Service::open verifies the persisted owner.
    pub async fn open<L: AtomicLauncher, V: Painter, A: authorization::Authority, U: NativeUi>(
        dir: &Path,
        request: NativeRequest,
        clock: SessionClock,
        launcher: L,
        painter: V,
        authority: A,
        observer: Box<dyn config_review::Observer>,
        ui: U,
    ) -> Result<(PinnedService<L, V, A, U>, Revocation<SessionClock, U>), Error> {
        let (admit, broker, revoke) = broker::bind(
            clock.clone(),
            ui,
            request.session.scope.owner.clone(),
            request.ui_process,
            request.ui_executable,
        )
        .map_err(Error::Broker)?;
        let service = open_native_linux(
            dir,
            request.session,
            launcher,
            clock,
            painter,
            request.delegated_parent,
            request.size,
            authority,
            observer,
            broker,
            admit,
        )
        .await?;
        Ok((service, revoke))
    }
    /// Explicit owner loss/shutdown. Do not rely on the next poll alone.
    /// Both revocation and stop admission run even if one of them fails.
    /// The caller still owns service and must drain/reconcile before close.
    pub fn revoke_and_stop<
        L: AtomicLauncher,
        V: Painter,
        A: authorization::Authority,
        U: NativeUi,
    >(
        service: &mut PinnedService<L, V, A, U>,
        revoke: &Revocation<SessionClock, U>,
    ) -> Result<(), Error> {
        let denied = revoke.revoke().map_err(Error::Broker);
        let stopped = service.stop_admission();
        stopped.and(denied)
    }
}

/// Explicit canonical account mode. The same F01 lease is retained through
/// catalog selection, endpoint activation, stop and credential revocation.
#[cfg(feature = "canonical-provider-host")]
pub mod canonical {
    use super::*;
    use crate::canonical_auth;
    use ai_persistence::ProviderAccountKey;
    use ai_provider_gateway::{
        credential_broker::host::{Clock, Service as CredentialService, StopRegistry, SystemClock},
        credential_vault::OsStore,
    };
    use authorization::{AccountObservation, Pin};
    #[derive(Debug)]
    pub enum CanonicalError {
        Service(Error),
        Auth(canonical_auth::Error),
        Credential(ai_provider_gateway::credential_broker::host::Error),
    }
    /// Every native authority read must match the initial canonical pin.
    /// The existing AuthorizedHost additionally checks the actual platform clock.
    pub struct PinnedAuthority<A> {
        inner: A,
        pin: Pin,
    }
    impl<A: authorization::Authority> authorization::Authority for PinnedAuthority<A> {
        fn current(
            &mut self,
            account: &AccountKey,
            scope: &Scope,
        ) -> Result<AccountObservation, authorization::Error> {
            let current = self.inner.current(account, scope)?;
            self.pin.matches(&current, current.observed_at_ms)?;
            Ok(current)
        }
    }
    pub struct CanonicalService<
        P: Platform,
        A: authorization::Authority,
        B: wire::Authority,
        C: Admission,
    > {
        service: Service<P, PinnedAuthority<A>, B, C>,
        epoch: ProviderAccountKey,
        previous: AccountObservation,
        credential_registry: Option<StopRegistry>,
        last_storage_ms: u64,
    }
    impl<P: Platform, A: authorization::Authority, B: wire::Authority, C: Admission>
        CanonicalService<P, A, B, C>
    {
        pub async fn open(
            dir: &Path,
            request: Request,
            epoch: ProviderAccountKey,
            platform: P,
            authority: A,
            observer: Box<dyn config_review::Observer>,
            broker: B,
            admission: C,
        ) -> Result<Self, CanonicalError> {
            let dir = ai_ipc::linux::checked_directory(dir)
                .map_err(|_| CanonicalError::Service(Error::Directory))?;
            let uid =
                ai_ipc::linux::local_uid().map_err(|_| CanonicalError::Service(Error::Owner))?;
            let instance = Instance::open(&dir)
                .await
                .map_err(|e| CanonicalError::Service(Error::Store(e)))?;
            Self::open_leased(
                dir.as_path(),
                uid,
                Arc::new(instance),
                request,
                epoch,
                platform,
                authority,
                observer,
                broker,
                admission,
                None,
            )
            .await
        }
        /// Product composition on the SAME retained instance returned by
        /// attach_credential_host. The trusted caller must pass its broker,
        /// not another principal/installation's service. No second open.
        pub async fn open_shared<V: OsStore>(
            instance: Arc<Instance>,
            request: Request,
            epoch: ProviderAccountKey,
            platform: P,
            authority: A,
            observer: Box<dyn config_review::Observer>,
            broker: B,
            admission: C,
            credentials: &mut CredentialService<V>,
        ) -> Result<Self, CanonicalError> {
            let dir = ai_ipc::linux::checked_directory(instance.instance_directory())
                .map_err(|_| CanonicalError::Service(Error::Directory))?;
            let uid =
                ai_ipc::linux::local_uid().map_err(|_| CanonicalError::Service(Error::Owner))?;
            let key = AccountKey {
                owner: request.scope.owner.clone(),
                provider: ProviderId::parse("claude")
                    .map_err(|_| CanonicalError::Service(Error::Owner))?,
                account: request.account.clone(),
            };
            credentials.maintain_once(&SystemClock, 0).await
                .map_err(CanonicalError::Credential)?;
            canonical_auth::scope(&instance, &key, &request.scope)
                .await
                .map_err(CanonicalError::Auth)?;
            canonical_auth::check_native_broker(credentials, &key, Self::storage_now()?)
                .await
                .map_err(CanonicalError::Auth)?;
            Self::open_leased(
                dir.as_path(),
                uid,
                instance,
                request,
                epoch,
                platform,
                authority,
                observer,
                broker,
                admission,
                Some(credentials.stop_registry()),
            )
            .await
        }
        async fn open_leased(
            dir: &Path,
            uid: u32,
            instance: Arc<Instance>,
            request: Request,
            epoch: ProviderAccountKey,
            platform: P,
            mut authority: A,
            observer: Box<dyn config_review::Observer>,
            broker: B,
            admission: C,
            credential_registry: Option<StopRegistry>,
        ) -> Result<Self, CanonicalError> {
            let key = AccountKey {
                owner: request.scope.owner.clone(),
                provider: ProviderId::parse("claude")
                    .map_err(|_| CanonicalError::Service(Error::Owner))?,
                account: request.account.clone(),
            };
            let now = Self::storage_now()?;
            let (pin, previous) = canonical_auth::review_claude_at(
                &instance,
                &key,
                &request.scope,
                &mut authority,
                &epoch,
                || platform.now_ms(),
                now,
            )
            .await
            .map_err(CanonicalError::Auth)?;
            let service = Service::open_instance(
                dir,
                uid,
                instance,
                request,
                platform,
                PinnedAuthority {
                    inner: authority,
                    pin,
                },
                observer,
                broker,
                admission,
            )
            .await
            .map_err(CanonicalError::Service)?;
            Ok(Self {
                service,
                epoch,
                previous,
                credential_registry,
                last_storage_ms: now,
            })
        }
        fn storage_now() -> Result<u64, CanonicalError> {
            SystemClock
                .now_ms()
                .map_err(|_| CanonicalError::Service(Error::Clock))
        }
        async fn check_epoch(&mut self) -> Result<(), CanonicalError> {
            if self.service.stopping() {
                return Err(CanonicalError::Service(Error::Unresolved));
            }
            let now = Self::storage_now()?;
            if now < self.last_storage_ms {
                return Err(CanonicalError::Service(Error::Clock));
            }
            canonical_auth::check_claude_epoch(
                &self.service.instance,
                &self.epoch,
                &self.previous,
                now,
            )
            .await
            .map_err(CanonicalError::Auth)?;
            let after = Self::storage_now()?;
            if after < now {
                return Err(CanonicalError::Service(Error::Clock));
            }
            self.last_storage_ms = after;
            Ok(())
        }
        fn deny<T>(&mut self, error: CanonicalError) -> Result<T, CanonicalError> {
            let _ = self.service.stop_admission();
            Err(error)
        }
        async fn guard_local(&mut self) -> Result<(), CanonicalError> {
            if self.credential_registry.is_some() {
                return self.deny(CanonicalError::Auth(canonical_auth::Error::Mismatch));
            }
            if let Err(e) = self.check_epoch().await {
                return self.deny(e);
            }
            Ok(())
        }
        fn matches_broker<V: OsStore>(&self, credentials: &CredentialService<V>) -> bool {
            self.credential_registry
                .as_ref()
                .is_some_and(|registry| registry.same_instance(&credentials.stop_registry()))
        }
        async fn guard_shared<V: OsStore>(
            &mut self,
            credentials: &mut CredentialService<V>,
        ) -> Result<(), CanonicalError> {
            if !self.matches_broker(credentials) {
                return self.deny(CanonicalError::Auth(canonical_auth::Error::Mismatch));
            }
            if let Err(e) = self.check_epoch().await {
                return self.deny(e);
            }
            let now = match Self::storage_now() {
                Ok(now) if now >= self.last_storage_ms => now,
                _ => return self.deny(CanonicalError::Service(Error::Clock)),
            };
            if let Err(e) = canonical_auth::check_native_broker(
                credentials,
                &self.previous.verified.account.key,
                now,
            )
            .await
            {
                return self.deny(CanonicalError::Auth(e));
            }
            if let Err(e) = self.check_epoch().await {
                return self.deny(e);
            }
            Ok(())
        }
        /// No raw mutable service escape: admission is fenced before each
        /// bounded IPC tick and terminal gesture. Cleanup remains explicit.
        pub async fn tick(&mut self) -> Result<worker::Progress, CanonicalError> {
            self.guard_local().await?;
            self.service.tick().map_err(CanonicalError::Service)
        }
        pub async fn tick_with_broker<V: OsStore>(
            &mut self,
            credentials: &mut CredentialService<V>,
        ) -> Result<worker::Progress, CanonicalError> {
            if !self.matches_broker(credentials) {
                return self.deny(CanonicalError::Auth(canonical_auth::Error::Mismatch));
            }
            if let Err(e) = credentials.maintain_once(&SystemClock, 0).await {
                return self.deny(CanonicalError::Credential(e));
            }
            let result = async {
                self.guard_shared(credentials).await?;
                self.service.tick().map_err(CanonicalError::Service)
            }.await;
            let maintenance = credentials.maintain_once(&SystemClock, 0).await;
            if let Err(e) = maintenance {
                let _ = self.service.stop_admission();
                return result.and(Err(CanonicalError::Credential(e)));
            }
            result
        }
        pub async fn local_terminal(
            &mut self,
            key: &control::SessionKey,
            sequence: u64,
            action: ai_provider_gateway::claude::manual::live_surface::local_panel::LocalAction,
        ) -> Result<
            ai_provider_gateway::claude::manual::live_surface::local_panel::LocalResult,
            CanonicalError,
        > {
            self.guard_local().await?;
            self.service
                .local_terminal(key, sequence, action)
                .map_err(CanonicalError::Service)
        }
        pub async fn local_terminal_with_broker<V: OsStore>(
            &mut self,
            credentials: &mut CredentialService<V>,
            key: &control::SessionKey,
            sequence: u64,
            action: ai_provider_gateway::claude::manual::live_surface::local_panel::LocalAction,
        ) -> Result<
            ai_provider_gateway::claude::manual::live_surface::local_panel::LocalResult,
            CanonicalError,
        > {
            if !self.matches_broker(credentials) {
                return self.deny(CanonicalError::Auth(canonical_auth::Error::Mismatch));
            }
            if let Err(e) = credentials.maintain_once(&SystemClock, 0).await {
                return self.deny(CanonicalError::Credential(e));
            }
            let result = async {
                self.guard_shared(credentials).await?;
                self.service.local_terminal(key, sequence, action)
                    .map_err(CanonicalError::Service)
            }.await;
            let maintenance = credentials.maintain_once(&SystemClock, 0).await;
            if let Err(e) = maintenance {
                let _ = self.service.stop_admission();
                return result.and(Err(CanonicalError::Credential(e)));
            }
            result
        }
        pub fn stopping(&self) -> bool {
            self.service.stopping()
        }
        pub fn quiescent(&self) -> bool {
            self.service.quiescent()
        }
        pub fn stop_admission(&mut self) -> Result<(), CanonicalError> {
            self.service
                .stop_admission()
                .map_err(CanonicalError::Service)
        }
        pub fn recover(&mut self) -> Result<(), CanonicalError> {
            self.service.recover().map_err(CanonicalError::Service)
        }
        pub async fn drain(&mut self) -> Result<(), CanonicalError> {
            self.service.drain().await.map_err(CanonicalError::Service)
        }
        /// Local-only fence; product mode must also revoke the broker.
        pub async fn revoke_and_stop(
            &mut self,
            now: u64,
            confirmed: bool,
        ) -> Result<(), CanonicalError> {
            if !confirmed || self.credential_registry.is_some() {
                return Err(CanonicalError::Auth(canonical_auth::Error::Mismatch));
            }
            let stopped = self.service.stop_admission();
            let revoked = canonical_auth::revoke_claude(
                &self.service.instance,
                &self.epoch,
                &self.previous,
                now,
                true,
            )
            .await;
            revoked.map_err(CanonicalError::Auth)?;
            stopped.map_err(CanonicalError::Service)
        }
        /// Close admission BEFORE an await. Attempt the durable principal
        /// fences even if stopping fails; retain ownership until drain/close.
        pub async fn revoke_and_stop_with_broker<V: OsStore>(
            &mut self,
            credentials: &mut CredentialService<V>,
            confirmed: bool,
        ) -> Result<(), CanonicalError> {
            if !confirmed {
                return Err(CanonicalError::Auth(canonical_auth::Error::Mismatch));
            }
            if !self.matches_broker(credentials) {
                return self.deny(CanonicalError::Auth(canonical_auth::Error::Mismatch));
            }
            let stopped = self.service.stop_admission();
            let now = match Self::storage_now() {
                Ok(now) if now >= self.last_storage_ms => now,
                _ => {
                    let _ = credentials.suspend_registered(&SystemClock).await;
                    return Err(CanonicalError::Service(Error::Clock));
                }
            };
            let revoked = canonical_auth::revoke_claude_with_broker(
                &self.service.instance,
                credentials,
                &self.epoch,
                &self.previous,
                now,
                true,
            )
            .await
            .map_err(CanonicalError::Auth);
            if revoked.is_err() || stopped.is_err() {
                let _ = credentials.suspend_registered(&SystemClock).await;
            }
            revoked?;
            stopped.map_err(CanonicalError::Service)
        }
        pub async fn close(self) -> Result<(), Self> {
            let Self {
                service,
                epoch,
                previous,
                credential_registry,
                last_storage_ms,
            } = self;
            match service.close().await {
                Ok(()) => Ok(()),
                Err(service) => Err(Self {
                    service,
                    epoch,
                    previous,
                    credential_registry,
                    last_storage_ms,
                }),
            }
        }
    }
}
