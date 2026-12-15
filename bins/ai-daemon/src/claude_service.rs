//! Local human-only Claude control service. Selection, storage leases,
//! native lifecycle and actual Linux IPC are composed in one owner.
//! No default login, authority, platform, remote/model route or auto-start.
use crate::{claude_accounts, claude_observations};
use ai_domain::SessionId;
use ai_persistence::{BillingKind, Instance, ProviderAccountKey, ProviderKind, StoreError};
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
use ai_provider_gateway::{credential_broker::host as credentials, credential_vault::OsStore};
use serde::Serialize;
use std::{future::Future, path::Path, sync::Arc, time::Duration};
use tokio::sync::Mutex;
use tokio::time::{Instant, MissedTickBehavior, interval};

const TICK: Duration = Duration::from_millis(20);
const DRAIN_LIMIT: Duration = Duration::from_secs(10);
const AUTHORITY_BUDGET: Duration = Duration::from_millis(250);
fn within_review_budget(before: u64, after: u64, elapsed: Duration) -> bool {
    after
        .checked_sub(before)
        .is_some_and(|delta| delta < AUTHORITY_BUDGET.as_millis() as u64)
        && elapsed < AUTHORITY_BUDGET
}
pub type SharedCredentials<V> = Arc<Mutex<credentials::Service<V>>>;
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
    Canonical(claude_accounts::Error),
    AuthorityTimeout,
    Observation(claude_observations::Error),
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
    local_session: Option<SessionId>,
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
        Self::finish_open(
            dir,
            instance,
            request.epoch,
            selection,
            platform,
            observer,
            broker,
            admission,
            None,
        )
    }
    /// Product-oriented entry point: require the exact canonical logical
    /// session and registered native login generation before binding IPC.
    /// The caller still supplies a real independent authority for all
    /// subsequent effects. Retain the same anchored F18 owner for the
    /// entire lifetime; the returned wrapper has no unguarded input/tick.
    pub async fn open_registered<V: OsStore>(
        dir: &Path,
        request: Request,
        session: &SessionId,
        credentials: SharedCredentials<V>,
        platform: P,
        authority: A,
        observer: Box<dyn config_review::Observer>,
        broker: B,
        admission: C,
    ) -> Result<RegisteredService<P, A, B, C, V>, Error> {
        let dir = ai_ipc::linux::checked_directory(dir).map_err(|_| Error::Directory)?;
        let instance = Arc::new(Instance::open(&dir).await.map_err(Error::Store)?);
        Self::open_registered_shared(
            instance,
            request,
            session,
            credentials,
            platform,
            authority,
            observer,
            broker,
            admission,
        )
        .await
    }
    /// Reuse the canonical instance lease held by the product host.
    pub async fn open_registered_shared<V: OsStore>(
        instance: Arc<Instance>,
        request: Request,
        session: &SessionId,
        credentials: SharedCredentials<V>,
        platform: P,
        authority: A,
        observer: Box<dyn config_review::Observer>,
        broker: B,
        admission: C,
    ) -> Result<RegisteredService<P, A, B, C, V>, Error> {
        let dir = ai_ipc::linux::checked_directory(instance.instance_directory())
            .map_err(|_| Error::Directory)?;
        if instance.instance_directory() != dir {
            return Err(Error::Directory);
        }
        let uid = ai_ipc::linux::local_uid().map_err(|_| Error::Owner)?;
        let owner = instance
            .local_owner_id(uid)
            .await
            .map_err(Error::Store)?
            .ok_or(Error::Owner)?;
        if owner != request.scope.owner {
            return Err(Error::Owner);
        }
        let key = AccountKey {
            owner: owner.clone(),
            provider: ProviderId::parse("claude").map_err(|_| Error::Owner)?,
            account: request.account,
        };
        let journal = Journal::open(&dir).map_err(Error::Journal)?;
        let catalog = Catalog::open(journal, owner).map_err(Error::Catalog)?;
        let selection = catalog
            .select(&key, &request.scope, authority, || Ok(platform.now_ms()))
            .map_err(Error::Catalog)?;
        let mut lease = tokio::time::timeout(AUTHORITY_BUDGET, credentials.lock())
            .await
            .map_err(|_| Error::AuthorityTimeout)?;
        let mut selection = tokio::time::timeout(
            AUTHORITY_BUDGET,
            claude_accounts::select_registered(
                &instance,
                uid,
                session,
                &mut *lease,
                selection,
                || platform.now_ms(),
            ),
        )
        .await
        .map_err(|_| Error::AuthorityTimeout)?
        .map_err(Error::Canonical)?;
        let binding = claude_accounts::registered_binding(&instance, uid, session, &selection)
            .await
            .map_err(Error::Canonical)?;
        selection
            .revalidate(|| Ok(platform.now_ms()))
            .map_err(Error::Catalog)?;
        selection
            .bind_local_session(session.clone(), request.epoch.clone())
            .map_err(Error::Catalog)?;
        let inner = Self::finish_open(
            dir.as_path(),
            instance,
            request.epoch,
            selection,
            platform,
            observer,
            broker,
            admission,
            Some(session.clone()),
        )?;
        drop(lease);
        Ok(RegisteredService {
            inner,
            credentials,
            binding,
        })
    }
    fn finish_open(
        dir: &Path,
        instance: Arc<Instance>,
        epoch: EpochId,
        selection: catalog::Selection<A>,
        platform: P,
        observer: Box<dyn config_review::Observer>,
        broker: B,
        admission: C,
        local_session: Option<SessionId>,
    ) -> Result<Self, Error> {
        let before = platform.now_ms();
        let dispatcher = selection
            .into_dispatcher(platform, observer, epoch.clone())
            .map_err(Error::Dispatch)?;
        let now = broker.now_ms().map_err(|_| Error::Clock)?;
        if now < before {
            return Err(Error::Clock);
        }
        let control = Control::new(dispatcher, epoch, now).map_err(Error::Control)?;
        let worker = Worker::new(control, broker);
        // Bind only after account, storage and control are ready. Failed bind
        // cannot leave an externally reachable half-configured service.
        let listener = Listener::bind(&dir).map_err(Error::Endpoint)?;
        let endpoint = Endpoint::new(listener, worker, admission);
        Ok(Self {
            endpoint,
            instance,
            stopping: false,
            local_session,
        })
    }
    pub fn quiescent(&self) -> bool {
        self.endpoint.quiescent()
    }
    pub fn stopping(&self) -> bool {
        self.stopping
    }
    /// Trusted owner view, not a wire response or a terminal grant.
    pub fn lifecycle_view(&self) -> LifecycleView {
        let s = self.endpoint.owner_status();
        LifecycleView {
            session: self.local_session.as_ref().map(|id| id.as_str().to_owned()),
            stage: stage_label(s.stage),
            sampled_at_ms: s.sampled_at_ms,
            controller_session: s.has_controller_session,
            recovery_required: s.recovery_required,
            direct_child_exited: s.direct_child_exited,
            quiescent: self.quiescent(),
            stopping: self.stopping,
            can_reselect: self.stopping && self.quiescent() && s.can_reselect,
        }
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

/// Product-facing registered owner. Native authority callbacks must not
/// recursively acquire this F18 mutex. Holding it through each bounded
/// synchronous effect serializes in-process F18 revocation with that effect;
/// external OS/official-provider revocation remains independently checked by
/// AuthorizedHost and the native platform. No task is spawned in background.
pub struct RegisteredService<
    P: Platform,
    A: authorization::Authority,
    B: wire::Authority,
    C: Admission,
    V: OsStore,
> {
    inner: Service<P, A, B, C>,
    credentials: SharedCredentials<V>,
    binding: claude_accounts::RegisteredBinding,
}
impl<P: Platform, A: authorization::Authority, B: wire::Authority, C: Admission, V: OsStore>
    RegisteredService<P, A, B, C, V>
{
    pub fn lifecycle_view(&self) -> LifecycleView {
        self.inner.lifecycle_view()
    }
    #[cfg(all(feature="linux-product-credentials",feature="claude-native-linux-lab"))]
    pub(crate) fn same_product(&self,instance:&Arc<Instance>,credentials:&SharedCredentials<V>)->bool{
        Arc::ptr_eq(&self.inner.instance,instance)&&Arc::ptr_eq(&self.credentials,credentials)
    }
    pub(crate) fn logical_session(&self) -> &SessionId {
        self.binding.session()
    }
    pub(crate) fn logical_conversation(&self)->&ai_domain::ConversationId{
        self.binding.conversation()
    }
    pub(crate) fn review_feed(&self)->Result<(claude_observations::ReviewPublisher,claude_observations::ReviewFeed),Error>{
        if self.stopping(){return Err(Error::Unresolved);}
        claude_observations::review_feed(self.binding.session(),self.binding.pin(),self.runtime_attempt().cloned()).map_err(Error::Observation)
    }
    pub(crate) fn account_id(&self) -> &str {
        self.binding.pin().verified().account.key.account.as_str()
    }
    pub(crate) fn runtime_attempt(
        &self,
    ) -> Option<&ai_provider_gateway::claude::manual::AttemptId> {
        self.inner.endpoint.owner_attempt()
    }
    pub(crate) fn instance_directory(&self) -> &Path {
        self.inner.instance.instance_directory()
    }
    pub(crate) fn runtime_now(&mut self) -> Result<u64, Error> {
        self.inner.endpoint.owner_now().map_err(Error::Endpoint)
    }
    /// Fresh local metadata authority, not a native input or effect grant.
    pub(crate) async fn review_metadata(&mut self) -> Result<(), Error> {
        if self.stopping() {
            return Err(Error::Unresolved);
        }
        let start = Instant::now();
        let shared = Arc::clone(&self.credentials);
        let mut broker = match tokio::time::timeout(AUTHORITY_BUDGET, shared.lock()).await {
            Ok(b) => b,
            Err(_) => return Err(self.denied(Error::AuthorityTimeout)),
        };
        if let Err(e) = self.review(&mut *broker, start).await {
            drop(broker);
            return Err(self.denied(e));
        }
        Ok(())
    }
    pub fn quiescent(&self) -> bool {
        self.inner.quiescent()
    }
    pub fn stopping(&self) -> bool {
        self.inner.stopping()
    }
    fn denied(&mut self, error: Error) -> Error {
        // Irreversibly close the listener and request native cleanup even
        // when metadata or the broker are unavailable. Keep both leases.
        let _ = self.inner.stop_admission();
        error
    }
    async fn review(
        &mut self,
        broker: &mut credentials::Service<V>,
        start: Instant,
    ) -> Result<(), Error> {
        let before = self.inner.endpoint.owner_now().map_err(Error::Endpoint)?;
        let remaining = AUTHORITY_BUDGET
            .checked_sub(start.elapsed())
            .ok_or(Error::AuthorityTimeout)?;
        tokio::time::timeout(
            remaining,
            self.binding.verify(&self.inner.instance, broker, claude_accounts::storage_now().map_err(Error::Canonical)?),
        )
        .await
        .map_err(|_| Error::AuthorityTimeout)?
        .map_err(Error::Canonical)?;
        let after = self.inner.endpoint.owner_now().map_err(Error::Endpoint)?;
        if !within_review_budget(before, after, start.elapsed()) {
            return Err(Error::AuthorityTimeout);
        }
        Ok(())
    }
    /// Explicit principal-local metadata catalogue. Review the current
    /// registered service before and after the paginated database read.
    /// Other rows remain unverified; this never switches the live owner.
    pub async fn registered_accounts(
        &mut self,
        after: Option<&str>,
        limit: u32,
    ) -> Result<claude_accounts::RegisteredAccountPage, Error> {
        self.review_metadata().await?;
        let start = Instant::now();
        let uid = ai_ipc::linux::local_uid().map_err(|_| Error::Owner)?;
        let page = tokio::time::timeout(
            AUTHORITY_BUDGET,
            claude_accounts::registered_catalog(&self.inner.instance, uid, after, limit),
        )
        .await
        .map_err(|_| Error::AuthorityTimeout)?
        .map_err(Error::Canonical)?;
        if start.elapsed() >= AUTHORITY_BUDGET {
            return Err(Error::AuthorityTimeout);
        }
        self.review_metadata().await?;
        Ok(page)
    }
    /// Accept a typed batch only from the trusted local reviewer, then
    /// apply the same live broker and attempt checks as other observations.
    pub async fn observe_reviewed(
        &mut self,
        batch: claude_observations::Batch,
    ) -> Result<claude_observations::View, Error> {
        let now = self.runtime_now()?;
        let mut source = claude_observations::ReviewedObserver::default();
        let request = claude_observations::Request {
            session: self.binding.session(),
            pin: self.binding.pin(),
            attempt: self.runtime_attempt(),
        };
        source
            .replace(&request, batch, now)
            .map_err(Error::Observation)?;
        self.observe(&mut source).await
    }
    /// Explicit local metadata refresh. No provider command, process
    /// mutation, background polling or terminal scraping. The trusted
    /// observer must independently establish native login and attribution.
    pub async fn observe(
        &mut self,
        source: &mut impl claude_observations::Observer,
    ) -> Result<claude_observations::View, Error> {
        if self.stopping() {
            return Err(Error::Unresolved);
        }
        let start = Instant::now();
        let shared = Arc::clone(&self.credentials);
        let mut broker = match tokio::time::timeout(AUTHORITY_BUDGET, shared.lock()).await {
            Ok(b) => b,
            Err(_) => return Err(self.denied(Error::AuthorityTimeout)),
        };
        if let Err(e) = self.review(&mut *broker, start).await {
            drop(broker);
            return Err(self.denied(e));
        }
        let before = self.inner.endpoint.owner_now().map_err(Error::Endpoint)?;
        let attempt = self.inner.endpoint.owner_attempt().cloned();
        // Observation sources never run under the shared credential
        // mutex. A fresh review on the same budget follows the handoff.
        drop(broker);
        let batch=source.current(&claude_observations::Request{
            session:self.binding.session(),pin:self.binding.pin(),attempt:attempt.as_ref(),
        });
        let remaining=AUTHORITY_BUDGET.checked_sub(start.elapsed()).ok_or(Error::AuthorityTimeout)?;
        let mut broker=match tokio::time::timeout(remaining,shared.lock()).await{
            Ok(b)=>b,Err(_)=>return Err(self.denied(Error::AuthorityTimeout)),
        };
        if let Err(e)=self.review(&mut *broker,start).await{
            drop(broker);return Err(self.denied(e));
        }
        let after = self.inner.endpoint.owner_now().map_err(Error::Endpoint)?;
        if !within_review_budget(before, after, start.elapsed())
            || self.inner.endpoint.owner_attempt() != attempt.as_ref()
        {
            return Err(Error::AuthorityTimeout);
        }
        let request=claude_observations::Request{
            session:self.binding.session(),pin:self.binding.pin(),attempt:attempt.as_ref(),
        };
        claude_observations::project(&request,batch.map_err(Error::Observation)?,after).map_err(Error::Observation)
    }
    pub async fn tick(&mut self) -> Result<worker::Progress, Error> {
        // Cleanup is intentionally independent of live credentials.
        if self.inner.stopping() {
            return self.inner.tick();
        }
        let start = Instant::now();
        let shared = Arc::clone(&self.credentials);
        let mut broker = match tokio::time::timeout(AUTHORITY_BUDGET, shared.lock()).await {
            Ok(b) => b,
            Err(_) => return Err(self.denied(Error::AuthorityTimeout)),
        };
        if let Err(e) = self.review(&mut *broker, start).await {
            drop(broker);
            return Err(self.denied(e));
        }
        let progress = self.inner.tick();
        drop(broker);
        progress
    }
    /// Physical local gesture only, on the same registered owner.
    pub async fn local_terminal(
        &mut self,
        key: &control::SessionKey,
        sequence: u64,
        action: ai_provider_gateway::claude::manual::live_surface::local_panel::LocalAction,
    ) -> Result<ai_provider_gateway::claude::manual::live_surface::local_panel::LocalResult, Error>
    {
        if self.inner.stopping() {
            return Err(Error::Unresolved);
        }
        let start = Instant::now();
        let shared = Arc::clone(&self.credentials);
        let mut broker = match tokio::time::timeout(AUTHORITY_BUDGET, shared.lock()).await {
            Ok(b) => b,
            Err(_) => return Err(self.denied(Error::AuthorityTimeout)),
        };
        if let Err(e) = self.review(&mut *broker, start).await {
            drop(broker);
            return Err(self.denied(e));
        }
        let result = self.inner.local_terminal(key, sequence, action);
        drop(broker);
        if matches!(
            &result,
            Err(Error::Endpoint(linux::Error::Worker(
                worker::Error::Uncertain | worker::Error::Clock
            )))
        ) {
            let _ = self.inner.stop_admission();
        }
        result
    }
    /// Irreversibly stop admission first, then fence the same canonical
    /// account in F01 and F18. Neither successful write proves physical exit.
    pub async fn revoke_and_stop(&mut self, confirmed: bool) -> Result<(), Error> {
        if !confirmed {
            return Err(Error::Canonical(claude_accounts::Error::Review));
        }
        let stopped = self.inner.stop_admission();
        let now = claude_accounts::storage_now().map_err(Error::Canonical)?;
        let shared = Arc::clone(&self.credentials);
        let mut broker = tokio::time::timeout(AUTHORITY_BUDGET, shared.lock())
            .await
            .map_err(|_| Error::AuthorityTimeout)?;
        let revoked = match tokio::time::timeout(
            AUTHORITY_BUDGET,
            self.binding.revoke(&self.inner.instance, &mut *broker, now),
        ).await {
            Ok(result) => result.map_err(Error::Canonical),
            Err(_) => {
                // A cancelled durable write can have queued emergency
                // stops. Deliver known stops without replaying revocation.
                let _ = broker.deliver_registered_stops();
                Err(Error::Canonical(claude_accounts::Error::ReconciliationRequired))
            }
        };
        stopped.and(revoked)
    }
    pub fn stop_admission(&mut self) -> Result<(), Error> {
        self.inner.stop_admission()
    }
    pub fn recover(&mut self) -> Result<(), Error> {
        self.inner.recover()
    }
    pub async fn drain(&mut self) -> Result<(), Error> {
        self.inner.drain().await
    }
    pub async fn serve_until(&mut self, stop: impl Future<Output = ()>) -> Result<(), Error> {
        if self.stopping() {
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
                    stopped?;return drained;
                }
                _=ticks.tick()=>{
                    if let Err(e)=self.tick().await{
                        let _=self.drain().await;return Err(e);
                    }
                }
            }
        }
    }
    pub async fn close(self) -> Result<(), Self> {
        let Self {
            inner,
            credentials,
            binding,
        } = self;
        match inner.close().await {
            Ok(()) => Ok(()),
            Err(inner) => Err(Self {
                inner,
                credentials,
                binding,
            }),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct LifecycleView {
    pub session: Option<String>,
    pub stage: &'static str,
    pub sampled_at_ms: u64,
    pub controller_session: bool,
    pub recovery_required: bool,
    pub direct_child_exited: bool,
    pub quiescent: bool,
    pub stopping: bool,
    pub can_reselect: bool,
}
fn stage_label(stage: control::Stage) -> &'static str {
    use control::Stage::*;
    match stage {
        Idle => "idle",
        Review => "review",
        Preparing => "preparing",
        Suspended => "suspended",
        Interactive => "interactive",
        Stopping => "stopping",
        Uncertain => "uncertain",
        RecoveryRequired => "recovery_required",
    }
}
/// Separate offline startup recovery owner. It does not construct a selected
/// dispatcher or bind a listener, and does not require the old account to
/// be logged in. Native release must still be independently established.
pub struct RecoveryService<P: Platform> {
    recovery: ai_provider_gateway::claude::manual::recovery::Recovery<P>,
    instance: Instance,
    uid: u32,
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
        Ok(Self {
            recovery,
            instance,
            uid,
        })
    }
    pub fn status(&self) -> ai_provider_gateway::claude::manual::recovery::Status {
        self.recovery.status()
    }
    /// Correlation is diagnostic. Revocation, closed sessions and catalogue
    /// absence never prevent privileged physical cleanup.
    pub async fn correlation(&self) -> Result<Option<RecoveryCorrelation>, RecoveryError> {
        let Some(c) = self.recovery.correlation() else {
            return Ok(None);
        };
        let account = ProviderAccountKey {
            id: c.account.account.as_str().into(),
            epoch: c.local.account_epoch,
        };
        let saved = self
            .instance
            .provider_account(self.uid, &account)
            .await
            .map_err(RecoveryError::Store)?;
        let live = self
            .instance
            .browser_session_scope(self.uid, &c.local.session)
            .await
            .map_err(RecoveryError::Store)?;
        let account_matches = saved.as_ref().is_some_and(|s| {
            s.provider == ProviderKind::Claude && s.billing == BillingKind::Subscription
        });
        let scope_matches = live.as_ref().is_some_and(|s| {
            s.owner == c.scope.owner
                && s.workspace == c.scope.workspace
                && Some(&s.project) == c.scope.project.as_ref()
                && s.conversation == c.scope.conversation
        });
        Ok(Some(RecoveryCorrelation {
            session: c.local.session.as_str().into(),
            account: account.id,
            account_epoch: account.epoch,
            account_matches,
            account_revoked: saved.is_some_and(|s| s.revoked_ms.is_some()),
            live_scope_matches: scope_matches,
            recovery_required: self.status().recovery_required,
        }))
    }
    pub fn reconcile(&mut self) -> Result<(), RecoveryError> {
        self.recovery.reconcile().map_err(RecoveryError::Native)
    }
    pub async fn close(self) -> Result<(), Self> {
        if !self.recovery.resolved() {
            return Err(self);
        }
        let Self {
            recovery, instance, ..
        } = self;
        drop(recovery);
        instance.close().await;
        Ok(())
    }
}

#[derive(Debug, Serialize)]
pub struct RecoveryCorrelation {
    pub session: String,
    pub account: String,
    pub account_epoch: u64,
    pub account_matches: bool,
    pub account_revoked: bool,
    pub live_scope_matches: bool,
    pub recovery_required: bool,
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
    pub type RegisteredPinnedService<L, V, A, U, S> = RegisteredService<
        LinuxPlatform<L, SessionClock, V>,
        A,
        Broker<SessionClock, U>,
        Admit<SessionClock, U>,
        S,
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
    /// Registered-account counterpart of the laboratory entry point.
    /// The OS-pinned human broker is reused; no unauthenticated input path.
    pub async fn open_registered<
        L: AtomicLauncher,
        V: Painter,
        A: authorization::Authority,
        U: NativeUi,
        S: OsStore,
    >(
        dir: &Path,
        request: NativeRequest,
        session: &SessionId,
        credentials: SharedCredentials<S>,
        clock: SessionClock,
        launcher: L,
        painter: V,
        authority: A,
        observer: Box<dyn config_review::Observer>,
        ui: U,
    ) -> Result<
        (
            RegisteredPinnedService<L, V, A, U, S>,
            Revocation<SessionClock, U>,
        ),
        Error,
    > {
        let (admit, broker, revoke) = broker::bind(
            clock.clone(),
            ui,
            request.session.scope.owner.clone(),
            request.ui_process,
            request.ui_executable,
        )
        .map_err(Error::Broker)?;
        let platform = LinuxPlatform::new(
            launcher,
            clock,
            painter,
            request.delegated_parent,
            request.size,
        );
        let service = Service::open_registered(
            dir,
            request.session,
            session,
            credentials,
            platform,
            authority,
            observer,
            broker,
            admit,
        )
        .await?;
        Ok((service, revoke))
    }
    /// Same physical composition, but retain the product's canonical lease.
    pub async fn open_registered_shared<
        L: AtomicLauncher,
        V: Painter,
        A: authorization::Authority,
        U: NativeUi,
        S: OsStore,
    >(
        instance: Arc<Instance>,
        request: NativeRequest,
        session: &SessionId,
        credentials: SharedCredentials<S>,
        clock: SessionClock,
        launcher: L,
        painter: V,
        authority: A,
        observer: Box<dyn config_review::Observer>,
        ui: U,
    ) -> Result<
        (
            RegisteredPinnedService<L, V, A, U, S>,
            Revocation<SessionClock, U>,
        ),
        Error,
    > {
        let (admit, broker, revoke) = broker::bind(
            clock.clone(),
            ui,
            request.session.scope.owner.clone(),
            request.ui_process,
            request.ui_executable,
        )
        .map_err(Error::Broker)?;
        let platform = LinuxPlatform::new(
            launcher,
            clock,
            painter,
            request.delegated_parent,
            request.size,
        );
        let service = Service::open_registered_shared(
            instance,
            request.session,
            session,
            credentials,
            platform,
            authority,
            observer,
            broker,
            admit,
        )
        .await?;
        Ok((service, revoke))
    }
    pub type HostedPinnedService<L, V, A, U, S> = crate::claude_runtime::HostedClaude<
        LinuxPlatform<L, SessionClock, V>,
        A,
        Broker<SessionClock, U>,
        Admit<SessionClock, U>,
        S,
    >;
    /// If either metadata listener fails, return the native owner and
    /// revocation handle so the application can stop, drain and reconcile.
    pub enum HostedOpenError<T, R> {
        Open(Error),
        Bind {
            owner: T,
            revocation: R,
            error: crate::claude_runtime::Error,
        },
    }
    pub async fn open_hosted<
        L: AtomicLauncher,
        V: Painter,
        A: authorization::Authority,
        U: NativeUi,
        S: OsStore,
    >(
        dir: &Path,
        request: NativeRequest,
        account: &ProviderAccountKey,
        session: &SessionId,
        credentials: SharedCredentials<S>,
        clock: SessionClock,
        launcher: L,
        painter: V,
        authority: A,
        observer: Box<dyn config_review::Observer>,
        ui: U,
        revision: u64,
    ) -> Result<
        (
            HostedPinnedService<L, V, A, U, S>,
            Revocation<SessionClock, U>,
        ),
        HostedOpenError<RegisteredPinnedService<L, V, A, U, S>, Revocation<SessionClock, U>>,
    > {
        if account.epoch != 1
            || account.id != request.session.account.as_str()
            || revision == 0
            || revision == u64::MAX
        {
            return Err(HostedOpenError::Open(Error::Canonical(
                claude_accounts::Error::Review,
            )));
        }
        let (owner, revocation) = open_registered(
            dir,
            request,
            session,
            credentials,
            clock,
            launcher,
            painter,
            authority,
            observer,
            ui,
        )
        .await
        .map_err(HostedOpenError::Open)?;
        match crate::claude_runtime::HostedClaude::new(owner, revision) {
            Ok(host) => Ok((host, revocation)),
            Err((mut owner, error)) => {
                let _ = revocation.revoke();
                let _ = owner.stop_admission();
                Err(HostedOpenError::Bind {
                    owner,
                    revocation,
                    error,
                })
            }
        }
    }
    /// Product counterpart: keep F01 and F18 leases together instead of reopening the DB.
    pub async fn open_hosted_shared<
        L: AtomicLauncher,
        V: Painter,
        A: authorization::Authority,
        U: NativeUi,
        S: OsStore,
    >(
        instance: Arc<Instance>,
        request: NativeRequest,
        account: &ProviderAccountKey,
        session: &SessionId,
        credentials: SharedCredentials<S>,
        clock: SessionClock,
        launcher: L,
        painter: V,
        authority: A,
        observer: Box<dyn config_review::Observer>,
        ui: U,
        revision: u64,
    ) -> Result<
        (
            HostedPinnedService<L, V, A, U, S>,
            Revocation<SessionClock, U>,
        ),
        HostedOpenError<RegisteredPinnedService<L, V, A, U, S>, Revocation<SessionClock, U>>,
    > {
        if account.epoch != 1
            || account.id != request.session.account.as_str()
            || revision == 0
            || revision == u64::MAX
        {
            return Err(HostedOpenError::Open(Error::Canonical(
                claude_accounts::Error::Review,
            )));
        }
        let (owner, revocation) = open_registered_shared(
            instance,
            request,
            session,
            credentials,
            clock,
            launcher,
            painter,
            authority,
            observer,
            ui,
        )
        .await
        .map_err(HostedOpenError::Open)?;
        match crate::claude_runtime::HostedClaude::new(owner, revision) {
            Ok(host) => Ok((host, revocation)),
            Err((mut owner, error)) => {
                let _ = revocation.revoke();
                let _ = owner.stop_admission();
                Err(HostedOpenError::Bind {
                    owner,
                    revocation,
                    error,
                })
            }
        }
    }
    /// Local UI owner loss is not provider logout. Stop even if revoking
    /// the UI handle fails, and leave the caller responsible for close.
    pub async fn revoke_hosted_and_drain<
        L: AtomicLauncher,
        V: Painter,
        A: authorization::Authority,
        U: NativeUi,
        S: OsStore,
    >(
        service: &mut HostedPinnedService<L, V, A, U, S>,
        revoke: &Revocation<SessionClock, U>,
    ) -> Result<(), crate::claude_runtime::RunFailure> {
        let cause = revoke
            .revoke()
            .err()
            .map(|e| crate::claude_runtime::Error::Service(Error::Broker(e)));
        let cleanup = service.drain().await.err();
        if cause.is_some() || cleanup.is_some() {
            Err(crate::claude_runtime::RunFailure { cause, cleanup })
        } else {
            Ok(())
        }
    }
    pub fn revoke_registered_and_stop<
        L: AtomicLauncher,
        V: Painter,
        A: authorization::Authority,
        U: NativeUi,
        S: OsStore,
    >(
        service: &mut RegisteredPinnedService<L, V, A, U, S>,
        revoke: &Revocation<SessionClock, U>,
    ) -> Result<(), Error> {
        let denied = revoke.revoke().map_err(Error::Broker);
        let stopped = service.stop_admission();
        stopped.and(denied)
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

#[cfg(test)]
mod registered_review_tests {
    use super::*;
    #[test]
    fn authority_budget_requires_monotonic_clock_and_elapsed_budget() {
        assert!(within_review_budget(10, 259, Duration::from_millis(249)));
        assert!(!within_review_budget(10, 260, Duration::from_millis(249)));
        assert!(!within_review_budget(10, 11, Duration::from_millis(250)));
        assert!(!within_review_budget(10, 9, Duration::ZERO));
        assert!(!within_review_budget(0, u64::MAX, Duration::ZERO));
    }
}

#[cfg(feature = "canonical-provider-host")]
pub mod canonical {
    //! Single registered service owner, no alternate unguarded tick path.
    use super::*;
    pub type CanonicalService<P, A, B, C, V> = RegisteredService<P, A, B, C, V>;
    /// Explicit account epoch and canonical logical session are required.
    /// Currently only the first epoch of each internal account is admitted:
    /// F18 revocation permanently fences that ID.
    pub async fn open<
        P: Platform,
        A: authorization::Authority,
        B: wire::Authority,
        C: Admission,
        V: OsStore,
    >(
        dir: &Path,
        request: Request,
        epoch: &ProviderAccountKey,
        session: &SessionId,
        credentials: SharedCredentials<V>,
        platform: P,
        authority: A,
        observer: Box<dyn config_review::Observer>,
        broker: B,
        admission: C,
    ) -> Result<CanonicalService<P, A, B, C, V>, Error> {
        if epoch.epoch != 1 || epoch.id != request.account.as_str() {
            return Err(Error::Canonical(claude_accounts::Error::Review));
        }
        Service::open_registered(
            dir,
            request,
            session,
            credentials,
            platform,
            authority,
            observer,
            broker,
            admission,
        )
        .await
    }
}
