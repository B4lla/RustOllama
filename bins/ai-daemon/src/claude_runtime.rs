//! The registered Claude owner hosts this metadata sidecar; actual terminal
//! gestures still go through the native authenticated control surface.
use crate::{
    claude_observations,
    claude_service::{Error as ServiceError, LifecycleView, RegisteredService},
};
use ai_ipc::{
    claude_runtime as protocol,
    control::ControlError,
    linux::{self, Listener},
};
use ai_provider_gateway::{
    claude::manual::{
        authorization,
        dispatch::control::wire::{self, worker::linux::Admission},
        host::Platform,
    },
    credential_vault::OsStore,
};
use std::{future::Future, time::Duration};
#[derive(Debug)]
pub enum Error {
    Service(ServiceError),
    Control(ControlError),
    Denied,
}
impl From<ServiceError> for Error {
    fn from(e: ServiceError) -> Self {
        Self::Service(e)
    }
}
impl From<ControlError> for Error {
    fn from(e: ControlError) -> Self {
        Self::Control(e)
    }
}
/// Preserve both the original fault and failed cleanup; the borrowed host
/// remains owned by the caller until physical release is independently proved.
#[derive(Debug)]
pub struct RunFailure {
    pub cause: Option<Error>,
    pub cleanup: Option<Error>,
}
pub struct NoObservation;
impl claude_observations::Observer for NoObservation {
    fn current(
        &mut self,
        _: &claude_observations::Request<'_>,
    ) -> Result<claude_observations::Batch, claude_observations::Error> {
        Err(claude_observations::Error::Unavailable)
    }
}
#[derive(Clone, PartialEq, Eq)]
pub struct StopIntent {
    session: String,
    account: String,
    revision: u64,
    expires_ms: u64,
}
impl StopIntent {
    pub fn session(&self) -> &str {
        &self.session
    }
    pub fn account(&self) -> &str {
        &self.account
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn expires_ms(&self) -> u64 {
        self.expires_ms
    }
}
pub trait Confirmation {
    fn confirm_stop(&mut self, intent: &StopIntent, now: u64) -> bool;
}
#[cfg(feature = "canonical-provider-host")]
struct LocalStopApproval(Option<StopIntent>);
#[cfg(feature = "canonical-provider-host")]
impl Confirmation for LocalStopApproval {
    fn confirm_stop(&mut self, intent: &StopIntent, now: u64) -> bool {
        self.0.take().is_some_and(|p| &p == intent && now < p.expires_ms)
    }
}
#[derive(PartialEq, Eq)]
struct Sample {
    stage: protocol::Stage,
    stopping: bool,
    recovery: bool,
    quiescent: bool,
    reselect: bool,
    observation: Option<protocol::Observation>,
    attempt: Option<ai_provider_gateway::claude::manual::AttemptId>,
}
fn project(v: claude_observations::View) -> protocol::Observation {
    protocol::Observation {
        observed_ms: v.observed_ms,
        expires_ms: v.expires_ms,
        release: v.release,
        capabilities: v
            .capabilities
            .into_iter()
            .map(|c| protocol::Capability {
                feature: c.feature.into(),
                availability: match c.availability {
                    "native_human_only" => protocol::Availability::NativeHumanOnly,
                    "unsupported" => protocol::Availability::Unsupported,
                    "blocked" => protocol::Availability::Blocked,
                    _ => protocol::Availability::Unknown,
                } as i32,
            })
            .collect(),
        windows: v
            .windows
            .into_iter()
            .map(|w| protocol::Window {
                kind: w.kind.into(),
                used_basis_points: w.used_basis_points,
                reset_unix_ms: w.reset_unix_ms,
            })
            .collect(),
        context: v.context.map(|c| protocol::Context {
            used_tokens: c.used_tokens,
            max_tokens: c.max_tokens,
        }),
    }
}
fn stage(v: &LifecycleView) -> protocol::Stage {
    match v.stage {
        "idle" => protocol::Stage::Idle,
        "review" => protocol::Stage::Review,
        "preparing" => protocol::Stage::Preparing,
        "suspended" => protocol::Stage::Suspended,
        "interactive" => protocol::Stage::Interactive,
        "stopping" => protocol::Stage::Stopping,
        "uncertain" => protocol::Stage::Uncertain,
        _ => protocol::Stage::RecoveryRequired,
    }
}
struct Queue {
    uid: u32,
    session: String,
    account: String,
    conversation:String,
    revision: u64,
    last_now: u64,
    sample: Option<Sample>,
    expires: u64,
    pending: Option<StopIntent>,
}
impl Queue {
    fn advance(&mut self) -> Result<(), Error> {
        self.revision = self.revision.checked_add(1).ok_or(Error::Denied)?;
        Ok(())
    }
    fn clear(&mut self) -> Result<(), Error> {
        self.sample = None;
        self.pending = None;
        self.advance()
    }
    fn update(&mut self, sample: Sample, now: u64, expires: u64) -> Result<(), Error> {
        if now < self.last_now || now >= expires {
            self.clear()?;
            return Err(Error::Denied);
        }
        if self.sample.as_ref() != Some(&sample) || now >= self.expires {
            self.clear()?;
        }
        if self
            .pending
            .as_ref()
            .is_some_and(|p| sample.stopping || now >= p.expires_ms)
        {
            self.pending = None;
            self.advance()?;
        }
        self.last_now = now;
        self.expires = expires;
        self.sample = Some(sample);
        Ok(())
    }
    fn request(
        &mut self,
        uid: u32,
        q: &protocol::Request,
        now: u64,
    ) -> Result<protocol::Reply, Error> {
        if uid != self.uid || q.session != self.session || q.account != self.account || q.epoch != 1
            ||(!q.conversation.is_empty()&&q.conversation!=self.conversation)
        {
            return Err(Error::Denied);
        }
        let op = protocol::validate_request(q)?;
        if now < self.last_now || now >= self.expires {
            self.clear()?;
            return Err(Error::Denied);
        }
        self.last_now = now;
        if self.pending.as_ref().is_some_and(|p| now >= p.expires_ms) {
            self.pending = None;
            self.advance()?;
        }
        let s = self.sample.as_ref().ok_or(Error::Denied)?;
        let can_stop = !s.stopping;
        match op {
            protocol::Operation::Status => {}
            protocol::Operation::ReadObservation
                if q.revision == self.revision && s.observation.is_some() => {}
            protocol::Operation::ProposeStop
                if q.revision == self.revision && can_stop && self.pending.is_none() =>
            {
                self.advance()?;
                self.pending = Some(StopIntent {
                    session: self.session.clone(),
                    account: self.account.clone(),
                    revision: self.revision,
                    expires_ms: self.expires,
                });
            }
            protocol::Operation::WithdrawStop
                if q.revision == self.revision && self.pending.is_some() =>
            {
                self.advance()?;
                self.pending = None;
            }
            _ => return Err(Error::Denied),
        }
        let s = self.sample.as_ref().ok_or(Error::Denied)?;
        Ok(protocol::Reply {
            version: protocol::VERSION,
            sequence: q.sequence,
            code: protocol::Code::Ok as i32,
            session: self.session.clone(),
            account: self.account.clone(),
            conversation:self.conversation.clone(),
            epoch: 1,
            revision: self.revision,
            observed_ms: now,
            expires_ms: self.expires,
            stage: s.stage as i32,
            stopping: s.stopping,
            recovery_required: s.recovery,
            quiescent: s.quiescent,
            can_reselect: s.reselect,
            can_stop: can_stop && self.pending.is_none(),
            stop_pending: self.pending.is_some(),
            observation_available: s.observation.is_some(),
            observation: if op == protocol::Operation::ReadObservation {
                s.observation.clone()
            } else {
                None
            },
        })
    }
}
/// Owns the listener and registered native owner together. No alternate
/// mutable Service escape hatch. Host drives tick explicitly and performs
/// native local-terminal actions through the guarded owner.
pub struct HostedClaude<
    P: Platform,
    A: authorization::Authority,
    B: wire::Authority,
    C: Admission,
    V: OsStore,
> {
    listener: Listener,
    catalog_listener: Listener,
    owner: RegisteredService<P, A, B, C, V>,
    queue: Queue,
}
impl<P: Platform, A: authorization::Authority, B: wire::Authority, C: Admission, V: OsStore>
    HostedClaude<P, A, B, C, V>
{
    #[cfg(all(feature="linux-product-credentials",feature="claude-native-linux-lab"))]
    pub(crate) fn same_product(&self,instance:&std::sync::Arc<ai_persistence::Instance>,
        credentials:&crate::claude_service::SharedCredentials<V>)->bool{
        self.owner.same_product(instance,credentials)
    }
    pub fn new(
        mut owner: RegisteredService<P, A, B, C, V>,
        revision: u64,
    ) -> Result<Self, (RegisteredService<P, A, B, C, V>, Error)> {
        if revision == 0 || revision == u64::MAX {
            return Err((owner, Error::Denied));
        }
        let uid = match linux::local_uid() {
            Ok(v) => v,
            Err(e) => return Err((owner, e.into())),
        };
        let now = match owner.runtime_now() {
            Ok(v) => v,
            Err(e) => return Err((owner, e.into())),
        };
        let listener = match Listener::bind_claude_runtime(owner.instance_directory()) {
            Ok(v) => v,
            Err(e) => return Err((owner, e.into())),
        };
        let catalog_listener = match Listener::bind_claude_catalog(owner.instance_directory()) {
            Ok(v) => v,
            Err(e) => {
                drop(listener);
                return Err((owner, e.into()));
            }
        };
        let queue = Queue {
            uid,
            session: owner.logical_session().as_str().into(),
            account: owner.account_id().into(),
            conversation:owner.logical_conversation().as_str().into(),
            revision,
            last_now: now,
            sample: None,
            expires: 0,
            pending: None,
        };
        Ok(Self {
            listener,
            catalog_listener,
            owner,
            queue,
        })
    }
    /// Immutable local identity of this registered owner, never a native
    /// thread ID or a claim that the provider is currently logged in.
    pub(crate) fn registered_identity(&self)->(&ai_domain::SessionId,&str,&ai_domain::ConversationId){
        (self.owner.logical_session(),self.owner.account_id(),self.owner.logical_conversation())
    }
    pub(crate) fn review_feed(&self)->Result<(claude_observations::ReviewPublisher,claude_observations::ReviewFeed),Error>{
        Ok(self.owner.review_feed()?)
    }
    /// Refresh only from the same authorized owner. Unknown observations
    /// are omitted, never synthesized. Cleanup does not require credentials.
    pub async fn sample(
        &mut self,
        source: Option<&mut impl claude_observations::Observer>,
    ) -> Result<(), Error> {
        let mut retain=true;
        let observation = if self.owner.stopping() {
            None
        } else {
            if let Err(e) = self.owner.review_metadata().await {
                self.queue.clear()?;
                return Err(e.into());
            }
            match source {
                Some(s) => match self.owner.observe(s).await {
                    Ok(v) => Some(project(v)),
                    Err(ServiceError::Observation(claude_observations::Error::Unavailable)) => None,
                    Err(ServiceError::Observation(claude_observations::Error::Withdrawn|claude_observations::Error::Expired))=>{
                        retain=false;None
                    }
                    Err(e) => {
                        self.queue.clear()?;
                        return Err(e.into());
                    }
                },
                None => None,
            }
        };
        self.publish_sample(observation, retain)
    }
    fn publish_sample(
        &mut self,
        mut observation: Option<protocol::Observation>,
        retain: bool,
    ) -> Result<(), Error> {
        let now = match self.owner.runtime_now() {
            Ok(v) => v,
            Err(e) => {
                self.queue.clear()?;
                return Err(e.into());
            }
        };
        let view = self.owner.lifecycle_view();
        let stage = stage(&view);
        // Status and ReadObservation are separate exchanges. Retain the
        // reviewed sample between them only under the same live identity.
        if retain && observation.is_none() && !view.stopping {
            observation = self
                .queue
                .sample
                .as_ref()
                .filter(|s| {
                    now >= self.queue.last_now
                        && now < self.queue.expires
                        && s.stage == stage
                        && s.recovery == view.recovery_required
                        && s.quiescent == view.quiescent
                        && s.reselect == view.can_reselect
                        && s.attempt.as_ref() == self.owner.runtime_attempt()
                })
                .and_then(|s| s.observation.clone())
                .filter(|o| now < o.expires_ms);
        }
        if stage != protocol::Stage::Interactive {
            if let Some(o) = observation.as_mut() {
                o.context = None;
            }
        }
        let expires = now
            .checked_add(15_000)
            .ok_or(Error::Denied)?
            .min(observation.as_ref().map_or(u64::MAX, |o| o.expires_ms));
        self.queue.update(
            Sample {
                stage,
                stopping: view.stopping,
                recovery: view.recovery_required,
                quiescent: view.quiescent,
                reselect: view.can_reselect,
                observation,
                attempt: self.owner.runtime_attempt().cloned(),
            },
            now,
            expires,
        )
    }
    /// Trusted local review entry point. Never exposed as an IPC mutation.
    /// Failed review removes the old snapshot and pending stop intent.
    pub async fn publish_reviewed(
        &mut self,
        batch: claude_observations::Batch,
    ) -> Result<(), Error> {
        let observation = match self.owner.observe_reviewed(batch).await {
            Ok(v) => project(v),
            Err(e) => {
                self.queue.clear()?;
                return Err(e.into());
            }
        };
        self.publish_sample(Some(observation), false)
    }
    /// Drive one bounded host cycle; no provider action is performed by IPC.
    /// Refresh lifecycle metadata even when no native observation is available.
    pub async fn drive_cycle(
        &mut self,
        source: Option<&mut impl claude_observations::Observer>,
        wait_ms: u64,
    ) -> Result<bool, Error> {
        if wait_ms == 0 || wait_ms > 20 {
            return Err(Error::Denied);
        }
        self.tick().await?;
        self.sample(source).await?;
        self.serve_one(wait_ms).await
    }
    pub fn stopping(&self) -> bool {
        self.owner.stopping()
    }
    pub fn quiescent(&self) -> bool {
        self.owner.quiescent()
    }
    /// Foreground loop for an explicitly selected registered native owner.
    /// Shutdown is observed between bounded cycles; do not cancel a tick
    /// or authority review in progress to race a shutdown future.
    /// IPC stop intents still require a separate trusted human confirmation.
    pub async fn run_until(
        &mut self,
        source: &mut impl claude_observations::Observer,
        stop: impl Future<Output = ()>,
    ) -> Result<(), RunFailure> {
        tokio::pin!(stop);
        let mut ticks = tokio::time::interval(Duration::from_millis(20));
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let cause = loop {
            if self.stopping() {
                break None;
            }
            tokio::select! {
                biased;
                _=&mut stop=>break None,
                _=ticks.tick()=>{}
            }
            if let Err(e) = self.drive_cycle(Some(&mut *source), 20).await {
                break Some(e);
            }
        };
        let cleanup = self.drain().await.err();
        if cause.is_some() || cleanup.is_some() {
            Err(RunFailure { cause, cleanup })
        } else {
            Ok(())
        }
    }
    /// Product foreground loop with independent local terminal approval.
    /// Keep polling physical custody and serving withdrawal while the human
    /// reads the challenge. Never freeze native supervision for a prompt,
    /// never read provider terminal input, and never approve a new revision
    /// from a response to an old challenge.
    #[cfg(feature = "canonical-provider-host")]
    pub async fn run_until_terminal(
        &mut self,
        source: &mut impl claude_observations::Observer,
        terminal: &mut crate::provider_auth_launcher::Terminal,
        stop: impl Future<Output = ()>,
    ) -> Result<(), RunFailure> {
        self.run_until_terminal_guarded(source,terminal,stop,async ||Ok(()),||{}).await
    }
    /// A product owner services its shared broker and optional inventory
    /// between native cycles. The shutdown callback revokes the exact
    /// physical UI principal before drain; no native tick is cancelled.
    #[cfg(feature = "canonical-provider-host")]
    pub async fn run_until_terminal_guarded(
        &mut self,
        source:&mut impl claude_observations::Observer,
        terminal:&mut crate::provider_auth_launcher::Terminal,
        stop:impl Future<Output=()>,
        mut gate:impl std::ops::AsyncFnMut()->Result<(),Error>,
        before_drain:impl FnOnce(),
    )->Result<(),RunFailure>{
        tokio::pin!(stop);
        let mut ticks = tokio::time::interval(Duration::from_millis(20));
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let cause = 'service: loop {
            if self.stopping() { break None; }
            tokio::select! {
                biased;
                _ = &mut stop => break None,
                _ = ticks.tick() => {}
            }
            if let Err(e)=gate().await{break Some(e);}
            if let Err(e) = self.drive_cycle(Some(&mut *source), 20).await {
                break Some(e);
            }
            let Some(intent) = self.pending().cloned() else {continue;};
            let now = match self.owner.runtime_now() {
                Ok(v) => v,
                Err(e) => break Some(e.into()),
            };
            let remaining = intent.expires_ms().saturating_sub(now);
            if remaining == 0 {continue;}
            let description = format!(
                "Stop native Claude session {} for account {}\nExact revision: {}\nThis stops local admission and requests native cleanup; it is not provider logout.",
                intent.session(), intent.account(), intent.revision()
            );
            let review = terminal.challenge(&description, Duration::from_millis(remaining.min(15_000)));
            tokio::pin!(review);
            let accepted = loop {
                // Withdrawals, expiration, changed physical state or owner
                // loss invalidate the challenge before it can have an effect.
                if source.invalidated(){
                    if let Err(e)=self.queue.clear(){break 'service Some(e);}
                    continue 'service;
                }
                if self.pending() != Some(&intent) {continue 'service;}
                tokio::select! {
                    biased;
                    _ = &mut stop => break 'service None,
                    // Ready terminal replies must not starve if every
                    // bounded supervisor cycle overruns the tick interval.
                    answer = &mut review => match answer {
                        Ok(approved) => break approved,
                        Err(_) => break 'service Some(Error::Denied),
                    },
                    _ = ticks.tick() => {
                        // Do not publish a new observation while a review is
                        // active. Its old snapshot remains bounded by its TTL.
                        // tick fences changed lifecycle/attempt before serving.
                        if let Err(e)=gate().await{break 'service Some(e);}
                        if let Err(e) = self.tick().await {break 'service Some(e);}
                        if source.invalidated(){
                            if let Err(e)=self.queue.clear(){break 'service Some(e);}
                            continue 'service;
                        }
                        if let Err(e) = self.serve_one(20).await {break 'service Some(e);}
                    }
                }
            };
            // Fresh custody check after the local reply and before any effect.
            if let Err(e)=gate().await{break Some(e);}
            if let Err(e) = self.tick().await {break Some(e);}
            if source.invalidated(){
                if let Err(e)=self.queue.clear(){break Some(e);}
                continue;
            }
            if self.pending() != Some(&intent) {continue;}
            let at = match self.owner.runtime_now() {
                Ok(v) => v,
                Err(e) => break Some(e.into()),
            };
            if at < now || at >= intent.expires_ms() {continue;}
            let mut authority = LocalStopApproval(accepted.then_some(intent.clone()));
            match self.confirm_stop(&intent, &mut authority) {
                Ok(()) => break None,
                Err(Error::Denied) if !accepted => continue,
                Err(e) => break Some(e),
            }
        };
        before_drain();
        let cleanup = self.drain().await.err();
        if cause.is_some() || cleanup.is_some() {
            Err(RunFailure {cause, cleanup})
        } else {
            Ok(())
        }
    }
    /// One short bounded exchange; call tick between exchanges. Never
    /// execute terminal input or a provider action within the socket stack.
    pub async fn serve_one(&mut self, wait_ms: u64) -> Result<bool, Error> {
        if wait_ms == 0 || wait_ms > 20 {
            return Err(Error::Denied);
        }
        let accepted = tokio::time::timeout(Duration::from_millis(wait_ms), async {
            tokio::select! {
                p=self.listener.accept()=>p.map(|peer|(false,peer)),
                p=self.catalog_listener.accept()=>p.map(|peer|(true,peer)),
            }
        })
        .await;
        let (catalog, peer) = match accepted {
            Err(_) => return Ok(false),
            Ok(Ok(p)) => p,
            Ok(Err(e)) => return Err(e.into()),
        };
        if catalog {
            return self.serve_catalog(peer).await;
        }
        let owner = &mut self.owner;
        let queue = &mut self.queue;
        match tokio::time::timeout(
            Duration::from_millis(20),
            linux::claude_runtime_session(peer, |uid, q| {
                let seq = q.sequence;
                match owner
                    .runtime_now()
                    .map_err(Error::from)
                    .and_then(|now| queue.request(uid, &q, now))
                {
                    Ok(r) => r,
                    Err(_) => protocol::Reply {
                        version: protocol::VERSION,
                        sequence: seq,
                        code: protocol::Code::Unavailable as i32,
                        ..Default::default()
                    },
                }
            }),
        )
        .await
        {
            Ok(Ok(())) => Ok(true),
            Ok(Err(_)) | Err(_) => Ok(false),
        }
    }
    async fn serve_catalog(&mut self, peer: linux::AuthenticatedPeer) -> Result<bool, Error> {
        // Bound both the transport and authority work; no native effect in
        // this handler. A failed or cancelled review publishes no page.
        let result = tokio::time::timeout(
            Duration::from_millis(1000),
            linux::claude_catalog_session(peer, move |uid, q| async move {
                let denied = || protocol::CatalogReply {
                    version: protocol::VERSION,
                    sequence: q.sequence,
                    code: protocol::Code::Unavailable as i32,
                    ..Default::default()
                };
                if uid != self.queue.uid
                    || q.session != self.queue.session
                    || q.account != self.queue.account
                    || self.owner.stopping()
                {
                    return denied();
                }
                let Ok(before) = self.owner.runtime_now() else {
                    return denied();
                };
                let Ok(page) = self.registered_accounts(q.after.as_deref(), q.limit).await else {
                    return denied();
                };
                let Ok(now) = self.owner.runtime_now() else {
                    return denied();
                };
                if now < before || now - before > 1000 || self.owner.stopping() {
                    return denied();
                }
                let Some(expires_ms) = now.checked_add(15_000) else {
                    return denied();
                };
                protocol::CatalogReply {
                    version: protocol::VERSION,
                    sequence: q.sequence,
                    code: protocol::Code::Ok as i32,
                    session: q.session.clone(),
                    account: q.account.clone(),
                    epoch: q.epoch,
                    after: q.after.clone(),
                    accounts: page
                        .accounts
                        .into_iter()
                        .map(|row| protocol::CatalogAccount {
                            account: row.account,
                            epoch: row.epoch,
                            subscription: row.subscription,
                            revoked: row.revoked,
                        })
                        .collect(),
                    next: page.next,
                    observed_ms: now,
                    expires_ms,
                }
            }),
        )
        .await;
        match result {
            Ok(Ok(())) => Ok(true),
            Ok(Err(_)) | Err(_) => Ok(false),
        }
    }
    /// Trusted local host API, not an IPC discovery request. No mutable
    /// access to the owner or other account credentials is exposed.
    pub async fn registered_accounts(
        &mut self,
        after: Option<&str>,
        limit: u32,
    ) -> Result<crate::claude_accounts::RegisteredAccountPage, Error> {
        match self.owner.registered_accounts(after, limit).await {
            Ok(page) => Ok(page),
            Err(e) => {
                self.queue.clear()?;
                Err(e.into())
            }
        }
    }
    pub fn pending(&self) -> Option<&StopIntent> {
        self.queue.pending.as_ref()
    }
    pub fn confirm_stop(
        &mut self,
        intent: &StopIntent,
        authority: &mut impl Confirmation,
    ) -> Result<(), Error> {
        let now = self.owner.runtime_now()?;
        if self.owner.stopping()
            || self.queue.pending.as_ref() != Some(intent)
            || intent.revision != self.queue.revision
            || now < self.queue.last_now
            || now >= intent.expires_ms
            || now >= self.queue.expires
        {
            return Err(Error::Denied);
        }
        self.queue.clear()?;
        if !authority.confirm_stop(intent, now) {
            return Err(Error::Denied);
        }
        let at = self.owner.runtime_now()?;
        if at < now || at >= intent.expires_ms {
            return Err(Error::Denied);
        }
        self.owner.stop_admission()?;
        Ok(())
    }
    pub async fn tick(&mut self) -> Result<(), Error> {
        if let Err(e) = self.owner.tick().await {
            self.queue.clear()?;
            return Err(e.into());
        }
        // A metadata snapshot describes its original observation time;
        // it remains readable during routine authenticated polling only
        // while the same attempt and lifecycle identity are retained.
        let now = self.owner.runtime_now()?;
        let view = self.owner.lifecycle_view();
        if now < self.queue.last_now {
            self.queue.clear()?;
            return Err(Error::Denied);
        }
        if self.queue.sample.as_ref().is_some_and(|s| {
            now >= self.queue.expires
                || s.stopping != view.stopping
                || s.stage != stage(&view)
                || s.recovery != view.recovery_required
                || s.quiescent != view.quiescent
                || s.reselect != view.can_reselect
                || s.attempt.as_ref() != self.owner.runtime_attempt()
        }) {
            self.queue.clear()?;
        }
        if self
            .queue
            .pending
            .as_ref()
            .is_some_and(|p| now >= p.expires_ms)
        {
            self.queue.pending = None;
            self.queue.advance()?;
        }
        self.queue.last_now = now;
        Ok(())
    }
    pub async fn local_terminal(
        &mut self,
        key: &ai_provider_gateway::claude::manual::dispatch::control::SessionKey,
        sequence: u64,
        action: ai_provider_gateway::claude::manual::live_surface::local_panel::LocalAction,
    ) -> Result<ai_provider_gateway::claude::manual::live_surface::local_panel::LocalResult, Error>
    {
        self.queue.clear()?;
        Ok(self.owner.local_terminal(key, sequence, action).await?)
    }
    pub async fn revoke_and_stop(&mut self, confirmed: bool) -> Result<(), Error> {
        self.queue.clear()?;
        self.owner.revoke_and_stop(confirmed).await?;
        Ok(())
    }
    pub fn stop_admission(&mut self) -> Result<(), Error> {
        // Queue revision exhaustion must not prevent physical shutdown.
        let retired = self.queue.clear();
        let stopped = self.owner.stop_admission().map_err(Error::from);
        retired.and(stopped)
    }
    pub async fn drain(&mut self) -> Result<(), Error> {
        let stopped = self.stop_admission();
        let drained = self.owner.drain().await.map_err(Error::from);
        stopped.and(drained)
    }
    pub fn recover(&mut self) -> Result<(), Error> {
        let retired = self.queue.clear();
        let recovered = self.owner.recover().map_err(Error::from);
        retired.and(recovered)
    }
    /// Drop both read-only sockets before releasing the native/database
    /// owner. On refusal return the retained owner, never fake release.
    pub async fn close(self) -> Result<(), RegisteredService<P, A, B, C, V>> {
        self.into_owner().close().await
    }
    pub fn into_owner(self) -> RegisteredService<P, A, B, C, V> {
        let Self {
            listener,
            catalog_listener,
            owner,
            ..
        } = self;
        drop(listener);
        drop(catalog_listener);
        owner
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "canonical-provider-host")]
    #[test]
    fn stop_approval_is_single_use_and_exact() {
        let intent=StopIntent{session:"s".into(),account:"a".into(),revision:2,expires_ms:10};
        let mut wrong=intent.clone();wrong.account="b".into();
        let mut a=LocalStopApproval(Some(intent.clone()));
        assert!(!a.confirm_stop(&wrong,1));
        assert!(!a.confirm_stop(&intent,1));
        let mut a=LocalStopApproval(Some(intent.clone()));
        assert!(a.confirm_stop(&intent,9));
        assert!(!a.confirm_stop(&intent,9));
        assert!(!LocalStopApproval(Some(intent.clone())).confirm_stop(&intent,10));
    }

    fn sample() -> Sample {
        Sample {
            stage: protocol::Stage::Interactive,
            stopping: false,
            recovery: false,
            quiescent: false,
            reselect: false,
            observation: Some(protocol::Observation {
                observed_ms: 1,
                expires_ms: 100,
                release: "fixture".into(),
                ..Default::default()
            }),
            attempt: None,
        }
    }
    fn request(op: protocol::Operation, revision: u64) -> protocol::Request {
        protocol::Request {
            version: protocol::VERSION,
            sequence: 1,
            session: "s".into(),
            account: "a".into(),
            epoch: 1,
            operation: op as i32,
            revision,
            conversation:"chat".into(),
        }
    }
    #[test]
    fn queue_exhaustion_still_retires_observation_and_intent() {
        let mut q = Queue {
            uid: 7,
            session: "s".into(),
            account: "a".into(),
            conversation:"chat".into(),
            revision: u64::MAX,
            last_now: 1,
            sample: Some(sample()),
            expires: 50,
            pending: Some(StopIntent {
                session: "s".into(),
                account: "a".into(),
                revision: u64::MAX,
                expires_ms: 50,
            }),
        };
        assert!(q.clear().is_err());
        assert!(q.sample.is_none());
        assert!(q.pending.is_none());
    }
    #[test]
    fn stable_sample_preserves_revision_and_changed_sample_retires_stop() {
        let mut q = Queue {
            uid: 7,
            session: "s".into(),
            account: "a".into(),
            conversation:"chat".into(),
            revision: 1,
            last_now: 1,
            sample: None,
            expires: 0,
            pending: None,
        };
        assert!(q.update(sample(), 2, 50).is_ok());
        let rev = q.revision;
        let mut wrong=request(protocol::Operation::ProposeStop,rev);
        wrong.conversation="other".into();
        assert!(q.request(7,&wrong,3).is_err());
        assert!(q.pending.is_none());
        assert_eq!(q.revision,rev);
        assert!(q.update(sample(), 3, 50).is_ok());
        assert_eq!(q.revision, rev);
        assert!(
            q.request(7, &request(protocol::Operation::ReadObservation, rev), 4)
                .is_ok()
        );
        assert!(
            q.request(7, &request(protocol::Operation::ProposeStop, rev), 5)
                .is_ok()
        );
        let mut changed = sample();
        changed.observation = None;
        assert!(q.update(changed, 6, 50).is_ok());
        assert!(q.pending.is_none());
        assert!(
            q.request(7, &request(protocol::Operation::ReadObservation, rev), 7)
                .is_err()
        );
    }
}
