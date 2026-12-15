//! Registered lifecycle for the principal-side Git and native supervisors.
//! No caller-supplied completion flags, no mutex held across collection,
//! no release of a durable hold on stop, cancellation, or dropped handles.
use super::*;

/// A trusted physical supervisor owns its terminal and stop channel.
/// The collection future must be cancellation-safe and single-consumer.
/// A process exit alone is not evidence that external effects are resolved.
pub trait RegisteredCollector {
    fn collect_terminal(
        &mut self,
        grant: Grant,
        handle: Hash,
    ) -> impl std::future::Future<Output = Result<supervised::Observation, Error>> + '_;

    fn stop_signal(&self) -> Result<StopSignal, Error>;

    /// After verified terminal/recovery evidence and before durable close,
    /// retain a closure witness in the original daemon-owned custody.
    fn prepare_durable_close(&mut self,_grant:&Grant,_handle:Hash)->Result<(),Error>{
        Ok(())
    }

    /// Called only after durable closure and exact stop-registry release.
    /// No new effects or secret use. Supervisors without external custody
    /// have nothing further to release. Error suppresses the receipt.
    fn release_after_close(&mut self,_grant:&Grant,_handle:Hash)->Result<(),Error>{
        Ok(())
    }
}

/// Trusted physical recovery route for Git only. A successful return
/// means the exact stopped execution and all its effects were reconciled.
/// No grant replay, process launch, new credential use or result receipt.
pub trait RegisteredGitRecovery: RegisteredCollector {
    fn recover_stopped<'a>(&'a mut self, plan: &'a RegisteredRecoveryPlan)
        -> impl std::future::Future<Output = Result<(), Error>> + 'a;
}

/// Linear host-only session. The caller must await all journal operations.
/// Cancellation of collect is safe; dropping a session requests stop and
/// leaves the exact durable hold for explicit reconciliation.
pub struct RegisteredRun<B, S> {
    stop: StopOnDrop,
    service: Arc<Mutex<Service<B>>>,
    dispatch: Dispatch,
    ticket: supervised::Ticket,
    supervisor: S,
    terminal: Option<supervised::Observation>,
    collection_failed: bool,
    registry: StopRegistry,
}

impl<B: OsStore, S: RegisteredCollector> RegisteredRun<B, S> {
    async fn begin(
        authority: &mut Service<B>,
        clock: &impl Clock,
        grant: Grant,
        peer: Node,
        live: &Live,
    ) -> Result<(Dispatch, u64), Error> {
        if !authority.stop_registry.empty()? {
            return Err(Error::Recovery);
        }
        let now = Self::sample(authority, clock)?;
        let dispatch = authority.redeem(now, grant, peer, live).await?;
        let now = Self::sample(authority, clock)?;
        Ok((dispatch, now))
    }

    fn sample(authority: &mut Service<B>, clock: &impl Clock) -> Result<u64, Error> {
        clock.now_ms().map_err(|_| {
            authority.fail_closed();
            Error::Clock
        })
    }

    async fn register(
        authority: &mut Service<B>,
        now: u64,
        grant: Grant,
        launch: Result<supervised::Ticket, Error>,
        supervisor: &S,
    ) -> Result<(supervised::Ticket, StopRegistry, StopOnDrop), Error> {
        let ticket = match launch {
            Ok(ticket) => ticket,
            Err(error) => {
                if authority.interrupt(now, &grant).await.is_err() {
                    authority.fail_closed();
                }
                return Err(error);
            }
        };
        let registry = authority.stop_registry();
        let signal = match supervisor.stop_signal() {
            Ok(signal) if signal.matches(&grant, ticket.handle) => signal,
            _ => {
                let _ = authority.interrupt(now, &grant).await;
                authority.fail_closed();
                return Err(Error::StopFailed);
            }
        };
        let stop = StopOnDrop(Some(signal.clone()));
        if let Err(error) = registry.register(&grant, ticket.handle, signal) {
            let _ = authority.interrupt(now, &grant).await;
            authority.fail_closed();
            return Err(error);
        }
        Ok((ticket, registry, stop))
    }

    fn assembled(
        service: Arc<Mutex<Service<B>>>,
        dispatch: Dispatch,
        supervisor: S,
        (ticket, registry, stop): (supervised::Ticket, StopRegistry, StopOnDrop),
    ) -> Self {
        Self {
            stop, service, dispatch, ticket, supervisor, terminal: None,
            collection_failed: false, registry,
        }
    }

    /// Read-only Git operations. Push uses its separately reviewed plan.
    pub async fn start_git(
        service: Arc<Mutex<Service<B>>>,
        clock: &impl Clock,
        grant: Grant,
        peer: Node,
        live: &Live,
        repository: &git_adapter::Repository,
        request: &git_adapter::Request,
        host: &git_adapter::HostObservation,
        mut supervisor: S,
    ) -> Result<Self, Error>
    where S: supervised::GitSupervisor {
        let mut authority = service.lock().await;
        let (dispatch, now) = Self::begin(&mut authority, clock, grant, peer, live).await?;
        let launch = authority.launch_git(now, &dispatch, live, repository, request, host,
            &mut supervisor).await;
        let registered = Self::register(&mut authority, now, grant, launch, &supervisor).await?;
        drop(authority);
        Ok(Self::assembled(service, dispatch, supervisor, registered))
    }

    /// Existing branch update only, with the broker's exact old/new SHA
    /// and second confirmation checks. No generic mutation or retry.
    pub async fn start_push(
        service: Arc<Mutex<Service<B>>>,
        clock: &impl Clock,
        grant: Grant,
        peer: Node,
        live: &Live,
        repository: &git_adapter::Repository,
        plan: &git_adapter::PushPlan,
        host: &git_adapter::PushObservation,
        mut supervisor: S,
    ) -> Result<Self, Error>
    where S: supervised::PushSupervisor {
        let mut authority = service.lock().await;
        let (dispatch, now) = Self::begin(&mut authority, clock, grant, peer, live).await?;
        let launch = authority.launch_push(now, &dispatch, live, repository, plan, host,
            &mut supervisor).await;
        let registered = Self::register(&mut authority, now, grant, launch, &supervisor).await?;
        drop(authority);
        Ok(Self::assembled(service, dispatch, supervisor, registered))
    }

    /// Explicit vault-backed Git read route. The durable Use intent
    /// remains held until exact terminal publication or reconciliation.
    pub async fn start_vault_git(
        service: Arc<Mutex<Service<B>>>,
        clock: &impl Clock,
        grant: Grant,
        peer: Node,
        live: &Live,
        repository: &git_adapter::Repository,
        request: &git_adapter::Request,
        host: &git_adapter::HostObservation,
        mut supervisor: S,
    ) -> Result<Self, Error>
    where S: supervised::VaultGitSupervisor {
        let mut authority = service.lock().await;
        let (dispatch, now) = Self::begin(&mut authority, clock, grant, peer, live).await?;
        let launch = authority.launch_vault_git(now, &dispatch, live, repository, request,
            host, &mut supervisor).await;
        let registered = Self::register(&mut authority, now, grant, launch, &supervisor).await?;
        drop(authority);
        Ok(Self::assembled(service, dispatch, supervisor, registered))
    }

    /// Internal route for the exact, authority-owned custody slot.
    #[cfg(target_os = "linux")]
    pub(in crate::credential_broker::host) async fn start_custodied_vault_git(
        service:Arc<Mutex<Service<B>>>,clock:&impl Clock,grant:Grant,peer:Node,
        live:&Live,repository:&git_adapter::Repository,request:&git_adapter::Request,
        host:&git_adapter::HostObservation,mut supervisor:S,
        slot:&super::contained_git::staging::cleanup::restart::CustodySlot,
    )->Result<Self,Error>
    where S:supervised::VaultGitSupervisor {
        let mut authority=service.lock().await;
        let now=Self::sample(&mut authority,clock)?;
        let dispatch=authority.redeem_custodied_git(now,grant,peer,live,slot).await?;
        let now=Self::sample(&mut authority,clock)?;
        let launch=authority.launch_vault_git(now,&dispatch,live,repository,request,
            host,&mut supervisor).await;
        let registered=Self::register(&mut authority,now,grant,launch,&supervisor).await?;
        drop(authority);
        Ok(Self::assembled(service,dispatch,supervisor,registered))
    }

    /// Explicit vault-backed push, never a fallback for read operations.
    pub async fn start_vault_push(
        service: Arc<Mutex<Service<B>>>,
        clock: &impl Clock,
        grant: Grant,
        peer: Node,
        live: &Live,
        repository: &git_adapter::Repository,
        plan: &git_adapter::PushPlan,
        host: &git_adapter::PushObservation,
        mut supervisor: S,
    ) -> Result<Self, Error>
    where S: supervised::VaultPushSupervisor {
        let mut authority = service.lock().await;
        let (dispatch, now) = Self::begin(&mut authority, clock, grant, peer, live).await?;
        let launch = authority.launch_vault_push(now, &dispatch, live, repository, plan,
            host, &mut supervisor).await;
        let registered = Self::register(&mut authority, now, grant, launch, &supervisor).await?;
        drop(authority);
        Ok(Self::assembled(service, dispatch, supervisor, registered))
    }

    /// Only the already authenticated official provider session. No API
    /// credentials or alternate provider may be substituted by a collector.
    pub async fn start_native(
        service: Arc<Mutex<Service<B>>>,
        clock: &impl Clock,
        grant: Grant,
        peer: Node,
        live: &Live,
        request: &[u8],
        host: &native_adapter::HostObservation,
        mut supervisor: S,
    ) -> Result<Self, Error>
    where S: supervised::NativeSupervisor {
        let mut authority = service.lock().await;
        let (dispatch, now) = Self::begin(&mut authority, clock, grant, peer, live).await?;
        let launch = authority.launch_native(now, &dispatch, live, request, host,
            &mut supervisor).await;
        let registered = Self::register(&mut authority, now, grant, launch, &supervisor).await?;
        drop(authority);
        Ok(Self::assembled(service, dispatch, supervisor, registered))
    }

    pub fn deadline_ms(&self) -> u64 { self.ticket.deadline_ms() }

    /// Explicit cancellation of this exact registered execution; leave
    /// physical cleanup and collection outside the service mutex.
    pub async fn request_stop(&self, clock: &impl Clock) -> Result<(), Error> {
        self.stop.request();
        let mut authority = self.service.lock().await;
        let now = Self::sample(&mut authority, clock)?;
        authority.request_registered_stop(now, &self.dispatch.grant(), self.ticket.handle).await
    }

    pub async fn collect(&mut self) -> Result<(), Error> {
        if self.collection_failed || self.terminal.is_some() {
            return Err(Error::Recovery);
        }
        match self.supervisor.collect_terminal(self.dispatch.grant(), self.ticket.handle).await {
            Ok(terminal) => {
                self.terminal = Some(terminal);
                Ok(())
            }
            Err(error) => {
                self.collection_failed = true;
                self.stop.request();
                Err(error)
            }
        }
    }

    /// Explicit recovery while the original physical supervisor is still
    /// owned by this run. Keep it on errors/cancelled waits. No service
    /// mutex across physical cleanup; recheck journal revisions before
    /// consuming the independently observed evidence.
    pub async fn recover_git(
        &mut self, clock: &impl Clock, evidence: EvidenceId, confirmed: bool,
    ) -> Result<(), Error>
    where S: RegisteredGitRecovery {
        if !confirmed || !matches!(&self.dispatch.access().operation, Operation::Git(_)) {
            return Err(Error::Configuration);
        }
        // Never subsequently publish a normal receipt from this run.
        self.collection_failed = true;
        self.terminal = None;
        self.request_stop(clock).await?;
        let plan = {
            let mut authority = self.service.lock().await;
            let now = Self::sample(&mut authority, clock)?;
            authority.plan_registered_recovery(now).await?
        };
        if plan.grant() != self.dispatch.grant() || plan.handle() != self.ticket.handle {
            return Err(Error::Recovery);
        }
        // Do not impose a new execution deadline or retry the Git effect.
        // Recovery can occur after the old grant has expired. The physical
        // collector must bound its own cleanup and observations.
        self.supervisor.recover_stopped(&plan).await?;
        let mut authority = self.service.lock().await;
        let now = Self::sample(&mut authority, clock)?;
        self.supervisor.prepare_durable_close(&self.dispatch.grant(),self.ticket.handle)?;
        authority.reconcile_registered_checked(now, plan, evidence, confirmed, true, false, true).await?;
        self.stop.disarm();
        if let Err(error)=self.supervisor.release_after_close(&self.dispatch.grant(),self.ticket.handle){
            authority.fail_closed();
            return Err(error);
        }
        Ok(())
    }

    /// Revalidate the fresh host observation and derive native usage from
    /// the exact terminal that the broker verifies. The caller cannot
    /// replace usage, cleanup or cost evidence after collecting a result.
    pub async fn finish(
        self,
        clock: &impl Clock,
        live: &Live,
        evidence: EvidenceId,
    ) -> Result<remote_result::PendingReceipt, Error> {
        let Self { mut stop, service, dispatch, ticket, mut supervisor,
            terminal, collection_failed, registry } = self;
        let mut authority = service.lock().await;
        let now = Self::sample(&mut authority, clock)?;
        let grant = dispatch.grant();
        let event = match terminal {
            Some(event) if !collection_failed => event,
            _ => {
                if authority.interrupt(now, &grant).await.is_err() {
                    authority.fail_closed();
                }
                return Err(Error::Recovery);
            }
        };
        let (tokens, zero_additional_cost) = match &event.terminal {
            supervised::Terminal::Native(terminal) => (terminal.tokens, terminal.zero_additional_cost),
            _ => (None, false),
        };
        let handle = ticket.handle;
        let outcome = authority.accept_terminal(now, &dispatch, live, ticket, event).await?;
        if let Err(error)=supervisor.prepare_durable_close(&grant,handle){
            authority.fail_closed();
            return Err(error);
        }
        let now = Self::sample(&mut authority, clock)?;
        let receipt = authority.complete(now, dispatch, evidence, remote_result::Completion {
            outcome, tokens, zero_additional_cost, effects_resolved: true,
        }, live).await?;
        if let Err(error) = registry.release_completed(&grant, handle) {
            authority.fail_closed();
            return Err(error);
        }
        stop.disarm();
        if let Err(error)=supervisor.release_after_close(&grant,handle){
            authority.fail_closed();
            return Err(error);
        }
        Ok(receipt)
    }
}
