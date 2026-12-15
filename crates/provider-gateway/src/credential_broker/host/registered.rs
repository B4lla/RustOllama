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
}

/// Signal the exact launched supervisor on drop, even if the registry
/// retains its sender. This never removes the registration or the hold.
struct StopOnDrop(Option<StopSignal>);
impl Drop for StopOnDrop {
    fn drop(&mut self) {
        if let Some(signal) = &self.0 {
            signal.sender.send_replace(true);
        }
    }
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
    native_host: Option<native_adapter::HostObservation>,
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
            stop, service, dispatch, ticket, supervisor, terminal: None, native_host: None,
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

    /// Used by the principal-owned native driver before further provider
    /// I/O and periodically while waiting for an official terminal event.
    /// The observations must come from the trusted registry and actual
    /// supervisor, never from chat IPC. Failure is sticky: even a later
    /// terminal cannot be published through this run.
    pub async fn review_native_checkpoint(
        &mut self,
        clock: &impl Clock,
        live: &Live,
        host: &native_adapter::HostObservation,
    ) -> Result<(), Error> {
        if self.collection_failed || self.terminal.is_some()
            || self.ticket.kind() != supervised::Kind::Native
        {
            return Err(Error::Recovery);
        }
        // A cancelled review must not permit later writes or leave the
        // physical supervisor running just because this future was dropped.
        self.collection_failed = true;
        let mut checkpoint_stop = StopOnDrop(self.stop.0.clone());
        let result = {
            let mut authority = self.service.lock().await;
            async {
                let before = Self::sample(&mut authority, clock)?;
                authority.verify().await?;
                let now = Self::sample(&mut authority, clock)?;
                if now < before {
                    authority.fail_closed();
                    return Err(Error::Clock);
                }
                authority.admit(now, self.dispatch.access())?;
                authority.broker.review_native_flight(
                    now, &self.dispatch, live, &self.ticket, host)?;
                Ok::<(), Error>(())
            }.await
        };
        if result.is_err() {
            drop(checkpoint_stop);
            let mut authority = self.service.lock().await;
            match Self::sample(&mut authority, clock) {
                Ok(now) => {
                    if authority.interrupt(now, &self.dispatch.grant()).await.is_err() {
                        authority.fail_closed();
                    }
                }
                Err(_) => authority.fail_closed(),
            }
        } else {
            checkpoint_stop.0 = None;
            self.collection_failed = false;
        }
        result
    }

    /// Native collection performs a bounded authority review before the
    /// first wait and every subsequent wait. The observer is principal-local
    /// and must obtain its inputs independently of the worker/provider text.
    /// The physical stop timer remains authoritative even if this task stalls.
    /// On cancellation the stop signal is sent and the durable hold remains.
    pub async fn collect_native<F, Fut>(
        &mut self,
        clock: &impl Clock,
        mut observe: F,
    ) -> Result<(), Error>
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = Result<(Live, native_adapter::HostObservation), Error>>,
    {
        self.collect_native_inner(clock, &mut ClosureObserver(&mut observe)).await
    }

    #[cfg(any(target_os = "linux", windows))]
    pub async fn collect_native_observed<O: super::codex_runner::Observer>(
        &mut self, clock: &impl Clock, observer: &mut O,
    ) -> Result<(), Error> {
        self.collect_native_inner(clock, &mut DriverObserver(observer)).await
    }

    async fn collect_native_inner<O: NativeObservation>(
        &mut self, clock: &impl Clock, observer: &mut O,
    ) -> Result<(), Error> {
        if self.collection_failed || self.terminal.is_some()
            || self.ticket.kind() != supervised::Kind::Native
        {
            return Err(Error::Recovery);
        }
        let mut stop = StopOnDrop(self.stop.0.clone());
        loop {
            self.collection_failed = true;
            let (live, host) = tokio::time::timeout(
                Duration::from_secs(1), observer.observe(),
            ).await.map_err(|_| Error::Recovery)??;
            self.collection_failed = false;
            self.review_native_checkpoint(clock, &live, &host).await?;
            // The collector contract requires cancellation-safe waits. The
            // registry stays unlocked while waiting on the physical process.
            self.collection_failed = true;
            let result = tokio::time::timeout(
                Duration::from_millis(250),
                self.supervisor.collect_terminal(self.dispatch.grant(), self.ticket.handle),
            ).await;
            match result {
                Ok(Ok(terminal)) => {
                    // Recheck the host after observing the terminal, before
                    // storing it for finish. A late terminal cannot undo a fence.
                    let (live, host) = tokio::time::timeout(
                        Duration::from_secs(1), observer.observe_terminal(),
                    ).await.map_err(|_| Error::Recovery)??;
                    self.collection_failed = false;
                    self.review_native_checkpoint(clock, &live, &host).await?;
                    self.native_host = Some(host);
                    self.terminal = Some(terminal);
                    stop.0 = None;
                    return Ok(());
                }
                Ok(Err(error)) => return Err(error),
                Err(_) => {
                    // Only the wait timed out, not the native operation.
                    // Renew the proof, never the deadline or selected account.
                }
            }
        }
    }

    /// Non-native collection. Native runs must use the reviewed loop above.
    pub async fn collect(&mut self) -> Result<(), Error> {
        if self.collection_failed || self.terminal.is_some()
            || self.ticket.kind() == supervised::Kind::Native {
            return Err(Error::Recovery);
        }
        match self.supervisor.collect_terminal(self.dispatch.grant(), self.ticket.handle).await {
            Ok(terminal) => {
                self.terminal = Some(terminal);
                Ok(())
            }
            Err(error) => {
                self.collection_failed = true;
                Err(error)
            }
        }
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
        self.finish_inner(clock, live, None, evidence).await
    }

    /// Final independently authenticated observation, reviewed under the
    /// same central lock that consumes the terminal and durable completion.
    pub async fn finish_native(self, clock: &impl Clock, live: &Live,
        host: &native_adapter::HostObservation, evidence: EvidenceId,
    ) -> Result<remote_result::PendingReceipt, Error> {
        if self.ticket.kind() != supervised::Kind::Native { return Err(Error::Recovery); }
        self.finish_inner(clock, live, Some(host), evidence).await
    }

    async fn finish_inner(self, clock: &impl Clock, live: &Live,
        final_host: Option<&native_adapter::HostObservation>, evidence: EvidenceId,
    ) -> Result<remote_result::PendingReceipt, Error> {
        let Self { mut stop, service, dispatch, ticket, supervisor: _supervisor,
            terminal, native_host, collection_failed, registry } = self;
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
        if ticket.kind() == supervised::Kind::Native {
            let reviewed = async {
                let proof = final_host.or(native_host.as_ref()).ok_or(Error::Recovery)?;
                authority.verify().await?;
                let after = Self::sample(&mut authority, clock)?;
                if after < now { return Err(Error::Clock); }
                authority.admit(after, dispatch.access())?;
                authority.broker.review_native_flight(after, &dispatch, live, &ticket, proof)?;
                Ok::<u64, Error>(after)
            }.await;
            if let Err(error) = reviewed {
                let time = Self::sample(&mut authority, clock)?.max(now);
                if authority.interrupt(time, &grant).await.is_err() { authority.fail_closed(); }
                return Err(error);
            }
        }
        let now = Self::sample(&mut authority, clock)?;
        let (tokens, zero_additional_cost) = match &event.terminal {
            supervised::Terminal::Native(terminal) => (terminal.tokens, terminal.zero_additional_cost),
            _ => (None, false),
        };
        let handle = ticket.handle;
        let outcome = authority.accept_terminal(now, &dispatch, live, ticket, event).await?;
        let now = Self::sample(&mut authority, clock)?;
        let receipt = authority.complete(now, dispatch, evidence, remote_result::Completion {
            outcome, tokens, zero_additional_cost, effects_resolved: true,
        }, live).await?;
        if let Err(error) = registry.release(&grant, handle) {
            authority.fail_closed();
            return Err(error);
        }
        stop.0 = None;
        Ok(receipt)
    }
}

trait NativeObservation {
    fn observe(&mut self) -> impl std::future::Future<
        Output = Result<(Live, native_adapter::HostObservation), Error>> + '_;
    fn observe_terminal(&mut self) -> impl std::future::Future<
        Output = Result<(Live,native_adapter::HostObservation),Error>> + '_ { self.observe() }
}
struct ClosureObserver<'a, F>(&'a mut F);
impl<F, Fut> NativeObservation for ClosureObserver<'_, F>
where F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<(Live, native_adapter::HostObservation), Error>>,
{
    async fn observe(&mut self) -> Result<(Live, native_adapter::HostObservation), Error> {
        (self.0)().await
    }
}
#[cfg(any(target_os = "linux", windows))]
struct DriverObserver<'a, O>(&'a mut O);
#[cfg(any(target_os = "linux", windows))]
impl<O: super::codex_runner::Observer> NativeObservation for DriverObserver<'_, O> {
    async fn observe(&mut self) -> Result<(Live, native_adapter::HostObservation), Error> {
        self.0.observe().await
    }
    async fn observe_terminal(&mut self)->Result<(Live,native_adapter::HostObservation),Error>{
        self.0.observe_terminal().await
    }
}
