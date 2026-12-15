//! F01-owned remote credential host. This is a trusted in-process
//! composition, never an IPC endpoint. All admission/launch/publication
//! methods share the canonical leased broker, registry and monotonic clock.
//! No default activation, raw grant redemption, automatic retry or fallback.
use crate::{credential_runtime::{Runtime, Shutdown}, credential_transport as transport};
use ai_domain::EvidenceId;
use ai_ipc::credential_result::{Sender, control::Proof};
use ai_node_agent::{control::{self, Coordinator, Limits, Session}, credential_pairing::{self, Identity, Pending, Registry}};
use ai_provider_gateway::{
    credential_broker::{Access, Grant, Hash, Live, Review, host, startup, git_adapter, native_adapter,
        connector_adapter, supervised, remote_result::PendingReceipt},
    credential_vault::OsStore,
};
use std::{sync::Arc, time::{Duration, Instant}};
use tokio::sync::{Mutex, watch};

#[cfg(target_os = "linux")]
use ai_provider_gateway::credential_broker::host::contained_git::{
    ContainedGit,
    staging::{ReadVerifier, graph::GraphAttestor,
        cleanup::{BoundaryObserver, EphemeralCleanup, restart::Boundary, https::SupervisorReview}},
};

#[cfg(target_os = "linux")]
pub type HttpsGit<B> = ContainedGit<ReadVerifier<GraphAttestor<EphemeralCleanup<B>>>>;

#[derive(Debug)]
pub enum Error { Scope, Clock, Recovery, Entropy, Control(control::Error),
    Pairing(credential_pairing::Error), Transport(transport::Error), Authority(host::Error) }

/// Short-lived clock bounds all downstream broker samples to the verified
/// heartbeat and original host observation, even across a durable redeem.
/// Monotonic expiry is independent of wall-clock adjustments.
struct BoundClock<'a, C> {
    clock: &'a C,
    until: Instant,
    wall_until: u64,
    wall_floor: u64,
}
impl<C: host::Clock> host::Clock for BoundClock<'_, C> {
    fn now_ms(&self) -> Result<u64, host::Error> {
        let now = self.clock.now_ms()?;
        if Instant::now() >= self.until || now < self.wall_floor || now >= self.wall_until {
            return Err(host::Error::Clock);
        }
        Ok(now)
    }
}

pub struct RemoteRuntime<B> {
    runtime: Runtime<B>,
    registry: Registry,
    control: Coordinator,
    origin: Instant,
    enabled: bool,
}
impl<B: OsStore> RemoteRuntime<B> {
    /// Consume the suspended F01 runtime. Recover persisted revocations
    /// before admitting any job. Never reopen a parallel F01 instance.
    pub async fn attach(runtime: Runtime<B>, registry: Registry, limits: Limits,
        clock: &impl host::Clock) -> Result<Self, Error> {
        if runtime.installation() != registry.installation() { return Err(Error::Scope); }
        let mut this = Self { runtime, registry,
            control: Coordinator::new(limits).map_err(Error::Control)?,
            origin: Instant::now(), enabled: false };
        {
            let service = this.runtime.service();
            let mut authority = service.lock().await;
            if !authority.shutdown_ready().await.map_err(Error::Authority)? {
                return Err(Error::Recovery);
            }
            transport::recover_revocations(&mut authority, &mut this.registry,
                &mut this.control, clock).await.map_err(Error::Transport)?;
        }
        Ok(this)
    }
    pub fn shared(self) -> Arc<Mutex<Self>> { Arc::new(Mutex::new(self)) }
    fn monotonic(&self) -> Result<u64, Error> {
        u64::try_from(self.origin.elapsed().as_millis()).map_err(|_| Error::Clock)
    }
    pub fn prepare_pair(&self, node: Hash, pin: Hash, confirmed: bool) -> Result<Pending, Error> {
        self.registry.prepare_pair(node, pin, confirmed).map_err(Error::Pairing)
    }
    pub fn finish_pair(&mut self, pending: Pending, proof: Proof) -> Result<Identity, Error> {
        self.registry.finish_pair(pending, proof).map_err(Error::Pairing)
    }
    pub fn prepare_open(&self, node: Hash, reconciled: bool) -> Result<Pending, Error> {
        self.registry.prepare_open(&self.control, node, reconciled).map_err(Error::Pairing)
    }
    pub fn finish_open(&mut self, pending: Pending, proof: Proof) -> Result<Session, Error> {
        let now = self.monotonic()?;
        self.registry.finish_open(&mut self.control, pending, proof, now).map_err(Error::Pairing)
    }
    pub fn prepare_heartbeat(&self, node: Hash, session: Session) -> Result<Pending, Error> {
        self.registry.prepare_heartbeat(node, session).map_err(Error::Pairing)
    }
    pub fn finish_heartbeat(&mut self, pending: Pending, proof: Proof) -> Result<(), Error> {
        let now = self.monotonic()?;
        self.registry.finish_heartbeat(&mut self.control, pending, proof, now).map_err(Error::Pairing)
    }
    fn gate<'a, C: host::Clock>(&mut self, session: Session, live: &mut Live, clock: &'a C)
        -> Result<BoundClock<'a, C>, Error> {
        if !self.enabled { return Err(Error::Recovery); }
        let started = Instant::now();
        let mono = self.monotonic()?;
        let left = transport::authenticate_live(&self.registry, &mut self.control, session, live, mono)
            .map_err(Error::Transport)?;
        let wall = clock.now_ms().map_err(Error::Authority)?;
        let wall_until = wall.checked_add(left).ok_or(Error::Clock)?
            .min(live.valid_until_ms).min(live.access.job.deadline_ms);
        if wall >= wall_until { return Err(Error::Clock); }
        live.valid_until_ms = wall_until;
        let until = started.checked_add(Duration::from_millis(left)).ok_or(Error::Clock)?;
        if Instant::now() >= until { return Err(Error::Clock); }
        Ok(BoundClock { clock, until, wall_until, wall_floor: wall })
    }
    /// Explicit local opt-in only after a real authenticated heartbeat.
    /// The caller must have installed physical registered supervisors and
    /// the maintenance loop. This is not a default daemon startup path.
    pub async fn enable(&mut self, node: Hash, session: Session, confirmed: bool,
        clock: &impl host::Clock) -> Result<(), Error> {
        if !confirmed || !self.registry.pending_revocations().map_err(Error::Pairing)?.is_empty() {
            return Err(Error::Recovery);
        }
        let mono = self.monotonic()?;
        self.control.tick(mono).map_err(Error::Control)?;
        self.registry.verified_deadline(node, session, mono).map_err(Error::Pairing)?;
        self.control.credential_session_deadline(session).map_err(Error::Control)?;
        let now = clock.now_ms().map_err(Error::Authority)?;
        let service = self.runtime.service();
        let mut authority = service.lock().await;
        if authority.reconciliation_required() { return Err(Error::Recovery); }
        authority.set_available(now, true, true).await.map_err(Error::Authority)?;
        self.enabled = true;
        Ok(())
    }
    pub async fn review(&mut self, session: Session, access: Access, mut live: Live,
        evidence: EvidenceId, ttl: u64, clock: &impl host::Clock) -> Result<Review, Error> {
        if access != live.access { return Err(Error::Scope); }
        let bounded = self.gate(session, &mut live, clock)?;
        let service = self.runtime.service();
        let mut authority = service.lock().await;
        let now = host::Clock::now_ms(&bounded).map_err(Error::Authority)?;
        authority.review(now, access, &live, evidence, ttl).await.map_err(Error::Authority)
    }
    pub async fn issue(&mut self, session: Session, review: Review, mut live: Live,
        confirmed: bool, push_confirmed: bool, clock: &impl host::Clock) -> Result<Grant, Error> {
        if review.access() != &live.access { return Err(Error::Scope); }
        let bounded = self.gate(session, &mut live, clock)?;
        let mut nonce = [0;32];
        getrandom::fill(&mut nonce).map_err(|_| Error::Entropy)?;
        if nonce == [0;32] { return Err(Error::Entropy); }
        let service = self.runtime.service();
        let mut authority = service.lock().await;
        let now = host::Clock::now_ms(&bounded).map_err(Error::Authority)?;
        authority.issue(now, review, &live, nonce, confirmed, push_confirmed).await.map_err(Error::Authority)
    }

    /// The only remote launch entrypoints: registered principal-local
    /// supervisors. No raw Dispatch or service handle is returned.
    pub async fn start_git<S: host::RegisteredCollector + supervised::GitSupervisor>(
        &mut self, session: Session, grant: Grant, mut live: Live,
        repository: &git_adapter::Repository, request: &git_adapter::Request,
        observed: &git_adapter::HostObservation, supervisor: S, clock: &impl host::Clock,
    ) -> Result<Run<B,S>, Error> {
        if grant.audience != live.access.node { return Err(Error::Scope); }
        let bounded = self.gate(session, &mut live, clock)?;
        let inner = host::RegisteredRun::start_git(self.runtime.service(), &bounded,
            grant, grant.audience, &live, repository, request, observed, supervisor).await.map_err(Error::Authority)?;
        Ok(Run { inner, grant, session })
    }
    /// Concrete credential-vault HTTPS clone/fetch. Authenticate the
    /// same remote peer/heartbeat and use only the runtime's canonical
    /// custody slot. The supervisor is built by trusted local review,
    /// never deserialized from a worker request or arbitrary argv.
    #[cfg(target_os = "linux")]
    pub async fn start_git_https<C: BoundaryObserver>(
        &mut self, session: Session, grant: Grant, mut live: Live,
        repository: &git_adapter::Repository, request: &git_adapter::Request,
        observed: &git_adapter::HostObservation, review: SupervisorReview,
        boundary: C, clock: &impl host::Clock,
    ) -> Result<Run<B,HttpsGit<C>>, Error> {
        // Authenticate before provisioning any physical inventory.
        if grant.audience != live.access.node || review.lease.grant != grant
            || review.lease.access != live.access
            || review.https.repository.repository_id() != repository.repository_id()
            || review.https.repository.remote_id() != repository.remote_id()
        { return Err(Error::Scope); }
        let bounded = self.gate(session, &mut live, clock)?;
        let custody = self.runtime.retained_git_custody();
        if custody.occupied() { return Err(Error::Recovery); }
        let supervisor = HttpsGit::<C>::from_https_review(review, request, boundary)
            .map_err(Error::Authority)?;
        // Local physical preparation is bounded; recheck peer validity
        // before consuming the grant, not just before preparation.
        host::Clock::now_ms(&bounded).map_err(Error::Authority)?;
        let inner = supervisor.start_vault_read(self.runtime.service(), &bounded,
            grant, grant.audience, &live, repository, request, observed, custody.slot())
            .await.map_err(Error::Authority)?;
        Ok(Run { inner, grant, session })
    }

    pub async fn start_push<S: host::RegisteredCollector + supervised::PushSupervisor>(
        &mut self, session: Session, grant: Grant, mut live: Live,
        repository: &git_adapter::Repository, plan: &git_adapter::PushPlan,
        observed: &git_adapter::PushObservation, supervisor: S, clock: &impl host::Clock,
    ) -> Result<Run<B,S>, Error> {
        if grant.audience != live.access.node { return Err(Error::Scope); }
        let bounded = self.gate(session, &mut live, clock)?;
        let inner = host::RegisteredRun::start_push(self.runtime.service(), &bounded,
            grant, grant.audience, &live, repository, plan, observed, supervisor).await.map_err(Error::Authority)?;
        Ok(Run { inner, grant, session })
    }
    pub async fn start_native<S: host::RegisteredCollector + supervised::NativeSupervisor>(
        &mut self, session: Session, grant: Grant, mut live: Live, request: &[u8],
        observed: &native_adapter::HostObservation, supervisor: S, clock: &impl host::Clock,
    ) -> Result<Run<B,S>, Error> {
        if grant.audience != live.access.node { return Err(Error::Scope); }
        let bounded = self.gate(session, &mut live, clock)?;
        let inner = host::RegisteredRun::start_native(self.runtime.service(), &bounded,
            grant, grant.audience, &live, request, observed, supervisor).await.map_err(Error::Authority)?;
        Ok(Run { inner, grant, session })
    }
    pub async fn start_connector<S: host::ConnectorCollector>(
        &mut self, session: Session, grant: Grant, mut live: Live,
        request: &connector_adapter::Request, observed: &connector_adapter::HostObservation,
        supervisor: S, clock: &impl host::Clock,
    ) -> Result<Connector<B,S>, Error> {
        if grant.audience != live.access.node { return Err(Error::Scope); }
        let bounded = self.gate(session, &mut live, clock)?;
        let service = self.runtime.service();
        let registry = service.lock().await.stop_registry();
        let inner = host::ConnectorRun::start_registered(service, &bounded, grant, grant.audience,
            &live, request, observed, supervisor, registry).await.map_err(Error::Authority)?;
        Ok(Connector { inner, grant, session })
    }
    /// Concrete read-only HTTPS consumer. The trusted marketplace/host
    /// registry supplies the exact target and independently verified
    /// account, scope, cost and egress observation, never a worker URL.
    #[cfg(feature = "credential-connector-https")]
    pub async fn start_https(
        &mut self, session: Session, grant: Grant, mut live: Live,
        target: ai_provider_gateway::credential_broker::connector_https::Target,
        observed: &connector_adapter::HostObservation, clock: &impl host::Clock,
    ) -> Result<Connector<B, ai_provider_gateway::credential_broker::connector_https::HttpsSupervisor>, Error> {
        use ai_provider_gateway::credential_broker::connector_https::HttpsSupervisor;
        if grant.audience != live.access.node || !target.matches_live(&live) {
            return Err(Error::Scope);
        }
        let bounded = self.gate(session, &mut live, clock)?;
        let service = self.runtime.service();
        let registry = service.lock().await.stop_registry();
        let inner = HttpsSupervisor::start_registered(service, &bounded, grant,
            grant.audience, &live, observed, target, registry).await.map_err(Error::Authority)?;
        Ok(Connector { inner, grant, session })
    }

    /// Local administrative recovery, not an incoming remote command.
    pub async fn plan_registered_recovery(&self, clock: &impl host::Clock)
        -> Result<host::RegisteredRecoveryPlan, Error> {
        self.runtime.plan_registered_recovery(clock).await.map_err(Error::Authority)
    }

    /// Local recovery remains available after peer expiry. No remote
    /// admission gate, no result publication, and no new Git execution.
    #[cfg(target_os = "linux")]
    pub async fn plan_unregistered_git_recovery(&self, grant: &Grant)
        -> Result<host::UnregisteredGitRecoveryPlan, Error> {
        if self.enabled { return Err(Error::Recovery); }
        self.runtime.plan_unregistered_git_recovery(grant).await.map_err(Error::Authority)
    }

    #[cfg(target_os = "linux")]
    pub async fn reconcile_unregistered_git(&self, clock: &impl host::Clock,
        plan: host::UnregisteredGitRecoveryPlan, evidence: EvidenceId, confirmed: bool,
        boundary: &mut impl Boundary,
    ) -> Result<(), Error> {
        if self.enabled { return Err(Error::Recovery); }
        self.runtime.reconcile_unregistered_git(clock, plan, evidence, confirmed, boundary)
            .await.map_err(Error::Authority)
    }

    #[cfg(target_os = "linux")]
    pub async fn discard_unstarted_git(&self, grant: &Grant, confirmed: bool)
        -> Result<(), Error> {
        if self.enabled { return Err(Error::Recovery); }
        self.runtime.discard_unstarted_git(grant, confirmed).await.map_err(Error::Authority)
    }

    #[cfg(target_os = "linux")]
    pub fn retained_git_custody(&self) -> crate::credential_runtime::RetainedGitCustody {
        self.runtime.retained_git_custody()
    }

    pub async fn reconcile_registered(&self, clock: &impl host::Clock,
        plan: host::RegisteredRecoveryPlan, evidence: EvidenceId, confirmed: bool,
        effects_resolved: bool, zero_additional_cost: bool) -> Result<(), Error> {
        if self.enabled { return Err(Error::Recovery); }
        self.runtime.reconcile_registered(clock, plan, evidence, confirmed,
            effects_resolved, zero_additional_cost).await.map_err(Error::Authority)
    }

    pub async fn finish<S: host::RegisteredCollector>(&mut self, run: Run<B,S>,
        mut live: Live, evidence: EvidenceId, clock: &impl host::Clock) -> Result<PendingReceipt, Error> {
        if run.grant.audience != live.access.node { return Err(Error::Scope); }
        let bounded = self.gate(run.session, &mut live, clock)?;
        run.inner.finish(&bounded, &live, evidence).await.map_err(Error::Authority)
    }
    pub async fn finish_connector<S: host::ConnectorCollector>(&mut self, run: Connector<B,S>,
        mut live: Live, evidence: EvidenceId, clock: &impl host::Clock) -> Result<PendingReceipt, Error> {
        if run.grant.audience != live.access.node { return Err(Error::Scope); }
        let bounded = self.gate(run.session, &mut live, clock)?;
        run.inner.finish(&bounded, &live, evidence).await.map_err(Error::Authority)
    }
    pub async fn publish(&mut self, session: Session, grant: Grant, receipt: PendingReceipt,
        live: Live, channel: Sender, clock: &impl host::Clock) -> Result<(), Error> {
        if !self.enabled { return Err(Error::Recovery); }
        let origin = self.origin;
        let service = self.runtime.service();
        let mut authority = service.lock().await;
        transport::publish(&mut authority, &self.registry, &mut self.control, session,
            grant, receipt, live, channel, clock,
            || u64::try_from(origin.elapsed().as_millis()).map_err(|_| transport::Error::Clock))
            .await.map_err(Error::Transport)
    }
    pub async fn revoke(&mut self, node: Hash, pin: Hash, confirmed: bool,
        clock: &impl host::Clock) -> Result<Vec<Grant>, Error> {
        let service = self.runtime.service();
        let mut authority = service.lock().await;
        transport::revoke_peer(&mut authority, &mut self.registry, &mut self.control,
            node, pin, confirmed, clock).await.map_err(Error::Transport)
    }
    /// Stop the authority using the actual service registry, even if the
    /// clock is invalid. No assertion that physical effects have stopped.
    async fn suspend_authority(&mut self, clock: &impl host::Clock) -> Result<Shutdown, Error> {
        self.enabled = false;
        let schedule = host::Schedule::new(100, 0).map_err(Error::Authority)?;
        let (_tx, rx) = watch::channel(true);
        self.runtime.maintain_until_shutdown(clock, schedule, rx).await.map_err(Error::Authority)
    }
    /// Disconnect a current identity first, then conservatively stop all
    /// credential dispatch. Other nodes must be explicitly re-enabled.
    pub async fn disconnect(&mut self, node: Hash, session: Session, clock: &impl host::Clock)
        -> Result<Shutdown, Error> {
        self.registry.active(node, session).map_err(Error::Pairing)?;
        let suspended = self.registry.suspend(node, session.epoch);
        let disconnected = self.control.disconnected(session);
        let stopped = self.suspend_authority(clock).await;
        suspended.map_err(Error::Pairing)?;
        disconnected.map_err(Error::Control)?;
        stopped
    }
    async fn poll(&mut self, clock: &impl host::Clock) -> Result<(), Error> {
        if !self.enabled { return Ok(()); }
        let checked = (|| {
            let now = self.monotonic()?;
            self.control.tick(now).map_err(Error::Control)?;
            for identity in self.registry.active_identities().map_err(Error::Pairing)? {
                let session = Session { peer: identity.pin, epoch: identity.epoch };
                self.registry.verified_deadline(identity.node, session, now).map_err(Error::Pairing)?;
                self.control.credential_session_deadline(session).map_err(Error::Control)?;
            }
            Ok::<(), Error>(())
        })();
        if checked.is_err() {
            let _ = self.shutdown(clock).await?;
            return checked;
        }
        Ok(())
    }
    pub async fn shutdown(&mut self, clock: &impl host::Clock) -> Result<Shutdown, Error> {
        // Always stop the authority, even when the identity journal fails.
        let stopped = self.suspend_authority(clock).await;
        for identity in self.registry.active_identities().map_err(Error::Pairing)? {
            self.registry.suspend(identity.node, identity.epoch).map_err(Error::Pairing)?;
            let _ = self.control.disconnected(Session { peer: identity.pin, epoch: identity.epoch });
        }
        stopped
    }
    /// Run both actual broker maintenance and heartbeat expiry monitoring.
    /// Await through completion. Neither future is aborted on peer failure
    /// or shutdown; both receive a stop request and finish durable writes.
    pub async fn maintain(shared: Arc<Mutex<Self>>, clock: &impl host::Clock,
        schedule: host::Schedule, mut shutdown: watch::Receiver<bool>) -> Result<Shutdown, Error> {
        let service = shared.lock().await.runtime.service();
        let (stop, local) = watch::channel(false);
        let mut monitor_stop = local.clone();
        let broker_stop = stop.clone();
        let broker = async {
            let outcome = host::maintain_registered(service, clock, schedule, local).await;
            broker_stop.send_replace(true);
            outcome.map_err(Error::Authority)
        };
        let monitor = async {
            let mut interval = tokio::time::interval(Duration::from_millis(100));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let result = loop {
                if *shutdown.borrow() || *monitor_stop.borrow() { break Ok(()); }
                tokio::select! {
                    changed = shutdown.changed() => if changed.is_err() { break Ok(()); },
                    changed = monitor_stop.changed() => if changed.is_err() { break Ok(()); },
                    _ = interval.tick() => {
                        if let Err(e) = shared.lock().await.poll(clock).await { break Err(e); }
                    }
                }
            };
            stop.send_replace(true);
            result
        };
        let (broker_result, monitor_result) = tokio::join!(broker, monitor);
        let stopped = shared.lock().await.shutdown(clock).await;
        broker_result?;
        monitor_result?;
        stopped
    }
}

/// Linear host-only runs. Collection does not hold the RemoteRuntime lock.
pub struct Run<B,S> {
    inner: host::RegisteredRun<startup::LeasedStore<B>,S>,
    grant: Grant, session: Session,
}
impl<B: OsStore,S: host::RegisteredCollector> Run<B,S> {
    /// Local stop must remain available after heartbeat or peer expiry.
    pub async fn request_stop(&self, clock: &impl host::Clock) -> Result<(), Error> {
        self.inner.request_stop(clock).await.map_err(Error::Authority)
    }
    pub async fn collect(&mut self) -> Result<(), Error> {
        self.inner.collect().await.map_err(Error::Authority)
    }

    /// Explicit recovery by the actual registered supervisor, even
    /// after the authenticated peer session has expired.
    pub async fn recover_git(&mut self, clock: &impl host::Clock,
        evidence: EvidenceId, confirmed: bool,
    ) -> Result<(), Error>
    where S: host::RegisteredGitRecovery {
        self.inner.recover_git(clock, evidence, confirmed).await.map_err(Error::Authority)
    }
}
pub struct Connector<B,S> {
    inner: host::ConnectorRun<startup::LeasedStore<B>,S>,
    grant: Grant, session: Session,
}
impl<B: OsStore,S: host::ConnectorCollector> Connector<B,S> {
    /// Local stop must remain available after heartbeat or peer expiry.
    pub async fn request_stop(&self, clock: &impl host::Clock) -> Result<(), Error> {
        self.inner.request_stop(clock).await.map_err(Error::Authority)
    }
    pub async fn collect(&mut self) -> Result<(), Error> {
        self.inner.collect().await.map_err(Error::Authority)
    }
}
