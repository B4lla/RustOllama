//! Linux principal-local F23/F20 lifecycle composition. No public IPC,
//! implicit startup, pairing authentication, remote process or listener.
//! Caller owns authenticated control, OS isolation and the stop adapter.
use ai_node_agent::{
    control::Coordinator,
    transport::{self, TransportHost},
    transport_monitor::{self, Clock, LinuxCollector},
};
use ai_runtime_llamacpp::{
    rpc_journal::{self, DispatchUnconfirmed, Event, Journal},
    rpc_relay::{Budget, Report},
    rpc_route_ledger::{self, Ledger},
    rpc_supervisor::{Absence, Intent, NodeState, Participant, Phase, RunId, View},
};
use std::{path::{Path, PathBuf}, time::Duration};
use tokio::sync::oneshot;

#[cfg(feature = "credential-result-host")]
use ai_node_agent::{control::{DataLease, Session, Endpoint}, credential_pairing::{self, Registry}};
#[cfg(feature = "credential-result-host")]
use ai_runtime_llamacpp::{
    distributed::Digest,
    rpc_inventory::Observation,
    rpc_mtls::{Admission, Request, TrustReview},
    rpc_relay::RateLimits,
    rpc_route_policy::{Candidate, Policy},
};

const MAX_RUNS: usize = 128;

#[derive(Debug)]
pub enum Error {
    Config,
    Binding,
    Recovery,
    StartForbidden,
    Dispatch,
    #[cfg(feature = "credential-result-host")]
    Pairing(credential_pairing::Error),
    Ledger(rpc_route_ledger::Error),
    Journal(rpc_journal::Error),
    Host(transport::Error),
    Monitor(transport_monitor::Error),
}

/// Only Stop reaches this adapter. Acknowledgement is not proof of absence.
pub trait StopAdapter {
    fn dispatch_stop(&mut self, intent: Intent) -> Result<(), DispatchUnconfirmed>;
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct StopProgress {
    pub requested: usize,
    pub unconfirmed: usize,
}

/// Principal-local aggregate only. No pins, grants, routes or keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServiceStatus {
    pub sealed: bool,
    pub runs: usize,
    pub stopping_runs: usize,
    pub terminal_runs: usize,
    pub pending_cleanup: usize,
    pub transport: transport::Status,
}

/// A durable receipt can be recorded before the local relay has dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AbsenceProgress {
    Recorded,
    AwaitingLocalDrop,
}

fn journal_index(journals: &[Journal], run: RunId) -> Result<usize, Error> {
    let mut found = None;
    for (index, journal) in journals.iter().enumerate() {
        if journal.view().map_err(Error::Journal)?.id == run && found.replace(index).is_some() {
            return Err(Error::Binding);
        }
    }
    found.ok_or(Error::Binding)
}

fn exact_node(view: &View, participant: Participant) -> bool {
    view.nodes.iter().any(|node| node.participant == participant)
}

// Admission/monitoring never treats Reserved, Stopping or Absent as live.
fn active_participant(view: &View, participant: Participant) -> bool {
    !matches!(view.phase, Phase::Preparing | Phase::Stopping | Phase::Terminal)
        && view.nodes.iter().any(|node| {
            node.participant == participant
                && matches!(node.state, NodeState::Starting | NodeState::Ready)
        })
}

fn fence_journals(
    host: &mut TransportHost,
    control: &mut Coordinator,
    journals: &mut [Journal],
    now: u64,
) -> Result<usize, Error> {
    let mut views = Vec::with_capacity(journals.len());
    let mut failure = None;
    for journal in journals {
        match journal.tick(now).and_then(|()| journal.view()) {
            Ok(view) => views.push(view),
            Err(error) => failure = Some(Error::Journal(error)),
        }
    }
    // A missing or unreadable journal cannot authorize continued transfer.
    let count = host.fence_unverified(control, |participant, _| {
        views.iter().any(|view| view.id == participant.fence.run
            && active_participant(view, participant))
    }).map_err(Error::Host)?;
    match failure {
        Some(error) => Err(error),
        None => Ok(count),
    }
}

fn stop_batch(
    journal: &mut Journal,
    now: u64,
    adapter: &mut impl StopAdapter,
) -> Result<StopProgress, Error> {
    let view = journal.view().map_err(Error::Journal)?;
    match view.phase {
        Phase::Terminal => return Ok(StopProgress::default()),
        Phase::Stopping => {}
        _ => return Err(Error::StartForbidden),
    }
    let batch = journal.poll(now).map_err(Error::Journal)?;
    if batch.intents.iter().any(|intent| !matches!(intent, Intent::Stop { .. })) {
        return Err(Error::StartForbidden);
    }
    let mut progress = StopProgress::default();
    for intent in batch.intents {
        progress.requested += 1;
        if adapter.dispatch_stop(intent).is_err() {
            progress.unconfirmed += 1;
        }
    }
    Ok(progress)
}

fn reconcile_journals(
    host: &mut TransportHost,
    control: &mut Coordinator,
    journals: &[Journal],
) -> Result<usize, Error> {
    let mut count = 0;
    let mut failure = None;
    for journal in journals {
        match host.reconcile_journal(control, journal) {
            Ok(released) => count += released,
            Err(error) => failure = Some(Error::Host(error)),
        }
    }
    match failure {
        Some(error) => Err(error),
        None => Ok(count),
    }
}

fn drive_stops(
    journals: &mut [Journal],
    now: u64,
    adapter: &mut impl StopAdapter,
) -> Result<StopProgress, Error> {
    let mut progress = StopProgress::default();
    let mut failure = None;
    for journal in journals {
        let result = (|| {
            if journal.view().map_err(Error::Journal)?.phase != Phase::Stopping {
                return Ok(StopProgress::default());
            }
            stop_batch(journal, now, adapter)
        })();
        match result {
            Ok(p) => {
                progress.requested += p.requested;
                progress.unconfirmed += p.unconfirmed;
            }
            Err(error) => failure = Some(error),
        }
    }
    match failure {
        Some(error) => Err(error),
        None => Ok(progress),
    }
}

// Cancel every readable run even if an earlier journal is damaged. Stop
// dispatch only follows a successful persisted transition.
fn cancel_journals(journals: &mut [Journal], now: u64) -> Result<(), Error> {
    let mut failure = None;
    for journal in journals {
        let result = journal.view().and_then(|view| {
            if matches!(view.phase, Phase::Stopping | Phase::Terminal) {
                Ok(())
            } else {
                journal.event(Event::Cancel, now)
            }
        });
        if let Err(error) = result {
            failure = Some(Error::Journal(error));
        }
    }
    failure.map_or(Ok(()), Err)
}

/// Recovery retains exclusive leases and never exposes admission. Journals
/// are explicitly supplied by the authenticated host.
pub struct Recovery {
    ledger: Ledger,
    journals: Vec<Journal>,
    clock_floor: u64,
}

impl Recovery {
    pub fn open(ledger_dir: &Path, run_dirs: &[PathBuf], now: u64) -> Result<Self, Error> {
        if run_dirs.len() > MAX_RUNS {
            return Err(Error::Config);
        }
        let ledger = Ledger::recover(ledger_dir).map_err(Error::Ledger)?;
        let mut journals: Vec<Journal> = Vec::new();
        let mut clock_floor = now;
        for path in run_dirs {
            let journal = Journal::recover(path, now).map_err(Error::Journal)?;
            let view = journal.view().map_err(Error::Journal)?;
            if !matches!(view.phase, Phase::Stopping | Phase::Terminal) {
                return Err(Error::StartForbidden);
            }
            for existing in &journals {
                if existing.view().map_err(Error::Journal)?.id == view.id {
                    return Err(Error::Binding);
                }
            }
            clock_floor = clock_floor.max(view.now);
            journals.push(journal);
        }
        for participant in ledger.pending_cleanup().map_err(Error::Ledger)? {
            let index = journal_index(&journals, participant.fence.run)?;
            if !exact_node(&journals[index].view().map_err(Error::Journal)?, participant) {
                return Err(Error::Binding);
            }
        }
        Ok(Self { ledger, journals, clock_floor })
    }

    pub fn clock_floor(&self) -> u64 {
        self.clock_floor
    }

    pub fn pending(&self) -> Result<Vec<Participant>, Error> {
        self.ledger.pending_cleanup().map_err(Error::Ledger)
    }

    pub fn step(&mut self, now: u64, adapter: &mut impl StopAdapter) -> Result<StopProgress, Error> {
        if now < self.clock_floor {
            return Err(Error::Recovery);
        }
        self.clock_floor = now;
        for journal in &self.journals {
            self.ledger.reconcile_journal(journal).map_err(Error::Ledger)?;
        }
        drive_stops(&mut self.journals, now, adapter)
    }

    /// Caller must authenticate this exact positive receipt externally.
    pub fn absent(&mut self, absence: Absence, now: u64) -> Result<(), Error> {
        if now < self.clock_floor {
            return Err(Error::Recovery);
        }
        self.clock_floor = now;
        let index = journal_index(&self.journals, absence.fence.run)?;
        let journal = &mut self.journals[index];
        journal.event(Event::Absent(absence), now).map_err(Error::Journal)?;
        self.ledger.reconcile_journal(journal).map_err(Error::Ledger)?;
        Ok(())
    }

    pub fn ready(&self) -> Result<bool, Error> {
        if !self.pending()?.is_empty() {
            return Ok(false);
        }
        for journal in &self.journals {
            if journal.view().map_err(Error::Journal)?.phase != Phase::Terminal {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Caller independently fences prior F19 epochs and authenticates the
    /// new control owner. No recovery method issues a Start.
    pub fn finish(mut self, buffers: Budget, mut control: Coordinator) -> Result<DaemonTransport, Error> {
        if !self.ready()? {
            return Err(Error::Recovery);
        }
        control.tick(self.clock_floor).map_err(|e| Error::Host(transport::Error::Control(e)))?;
        self.ledger.enable_after_recovery().map_err(Error::Ledger)?;
        let host = TransportHost::new(self.ledger, buffers).map_err(Error::Host)?;
        Ok(DaemonTransport { host, control, journals: self.journals })
    }
}

/// Only trusted local orchestration may use parts().
pub struct DaemonTransport {
    host: TransportHost,
    control: Coordinator,
    journals: Vec<Journal>,
}

impl DaemonTransport {
    pub fn new(host: TransportHost, control: Coordinator) -> Self {
        Self { host, control, journals: Vec::new() }
    }

    pub fn parts(&mut self) -> (&mut TransportHost, &mut Coordinator) {
        (&mut self.host, &mut self.control)
    }

    pub fn add_journal(&mut self, journal: Journal) -> Result<(), Error> {
        if self.host.is_sealed() || self.journals.len() >= MAX_RUNS {
            return Err(Error::Config);
        }
        let view = journal.view().map_err(Error::Journal)?;
        for existing in &self.journals {
            if existing.view().map_err(Error::Journal)?.id == view.id {
                return Err(Error::Binding);
            }
        }
        self.journals.push(journal);
        Ok(())
    }

    /// A relay submitted to the foreground service must belong to this
    /// exact owner, not merely hold a tunnel from another ledger.
    #[cfg(feature = "credential-result-host")]
    pub(crate) fn tracks_participant(&self, participant: Participant) -> bool {
        self.host.tracks(participant)
    }

    pub fn status(&self) -> Result<ServiceStatus, Error> {
        let mut stopping_runs = 0;
        let mut terminal_runs = 0;
        for journal in &self.journals {
            match journal.view().map_err(Error::Journal)?.phase {
                Phase::Stopping => stopping_runs += 1,
                Phase::Terminal => terminal_runs += 1,
                _ => {}
            }
        }
        Ok(ServiceStatus {
            sealed: self.host.is_sealed(),
            runs: self.journals.len(),
            stopping_runs,
            terminal_runs,
            pending_cleanup: self.host.pending_cleanup_count().map_err(Error::Host)?,
            transport: self.host.status().map_err(Error::Host)?,
        })
    }

    /// Cancel only the selected run. The durable F20 transition precedes
    /// fencing the exact local grants and the repeatable Stop dispatch.
    pub fn cancel_run(
        &mut self,
        run: RunId,
        now: u64,
        adapter: &mut impl StopAdapter,
    ) -> Result<StopProgress, Error> {
        let index = journal_index(&self.journals, run)?;
        let journal = &mut self.journals[index];
        let cancelled = journal.event(Event::Cancel, now).map_err(Error::Journal);
        let fenced = self.host.fence_unverified(&mut self.control, |participant, _| {
            participant.fence.run != run
        }).map_err(Error::Host);
        cancelled?;
        let stopped = stop_batch(journal, now, adapter);
        fenced?;
        stopped
    }

    /// Irreversibly close admission, persist cancellation for every run,
    /// dispatch repeatable stops and reconcile positive receipts. Keep the
    /// service owner until status proves all journals and grants are drained.
    /// All stages are attempted even if an earlier one fails.
    pub fn shutdown_step(
        &mut self,
        now: u64,
        adapter: &mut impl StopAdapter,
    ) -> Result<StopProgress, Error> {
        let sealed = self.host.request_shutdown(&mut self.control).map_err(Error::Host);
        let cancelled = cancel_journals(&mut self.journals, now);
        let stopped = drive_stops(&mut self.journals, now, adapter);
        let reconciled = self.reconcile_pending();
        sealed?;
        cancelled?;
        let progress = stopped?;
        reconciled?;
        Ok(progress)
    }

    pub fn drained(&self) -> Result<bool, Error> {
        let status = self.status()?;
        Ok(status.sealed
            && status.runs == status.terminal_runs
            && status.pending_cleanup == 0
            && status.transport.tracked == 0
            && status.transport.local.sessions == 0)
    }

    /// The caller holds the same principal-local registry used by F18.
    /// No peer-supplied identity, heartbeat or raw trust flag is accepted.
    /// The exact F20 participant must already have a persisted Start state.
    #[cfg(feature = "credential-result-host")]
    #[allow(clippy::too_many_arguments)]
    pub fn admit_authenticated(
        &mut self,
        registry: &Registry,
        node: Digest,
        lease: DataLease,
        request: Request,
        routes: &[Candidate],
        policy: Policy,
        selected: Candidate,
        rate: RateLimits,
        reviewed: &Observation,
        latest: &Observation,
        max_age: u64,
        trust: TrustReview,
        now: u64,
    ) -> Result<Admission, Error> {
        if request.now_ms != now {
            return Err(Error::Binding);
        }
        self.control.tick(now).map_err(|e| Error::Host(transport::Error::Control(e)))?;
        registry.verified_deadline(node, lease.session, now).map_err(Error::Pairing)?;
        self.control.credential_session_deadline(lease.session)
            .map_err(|e| Error::Host(transport::Error::Control(e)))?;
        let index = journal_index(&self.journals, request.participant.fence.run)?;
        let journal = &mut self.journals[index];
        journal.tick(now).map_err(Error::Journal)?;
        if !active_participant(&journal.view().map_err(Error::Journal)?, request.participant) {
            return Err(Error::Binding);
        }
        self.host.admit_scoped(
            &self.control, lease, request, routes, policy, selected, rate,
            reviewed, latest, max_age, trust,
        ).map_err(Error::Host)
    }

    /// Acquire F19 and F23 in the same synchronous owner boundary. A
    /// rejected admission that never consumed a durable grant may undo
    /// its *unexposed local lease* only; it cannot establish worker absence.
    #[cfg(feature = "credential-result-host")]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn grant_and_admit_authenticated(
        &mut self, registry: &Registry, node: Digest, session: Session,
        request: Request, routes: &[Candidate], policy: Policy, selected: Candidate,
        rate: RateLimits, reviewed: &Observation, latest: &Observation,
        max_age: u64, trust: TrustReview, now: u64,
    ) -> Result<Admission, Error> {
        let participant = request.participant;
        self.require_starting(participant, now)?;
        if self.host.tracks(participant) || request.now_ms != now || policy.now != now
            || participant.data.is_none_or(|d| d.link != selected.id || d.route_evidence != selected.review)
            || session.peer != selected.peer || session.peer != request.binding.peer
            || session.epoch != participant.fence.peer_epoch
            || selected.source != request.route.local.ip()
            || selected.destination != request.route.peer.ip()
        { return Err(Error::Binding); }
        registry.verified_deadline(node, session, now).map_err(Error::Pairing)?;
        self.control.tick(now).map_err(|e| Error::Host(transport::Error::Control(e)))?;
        self.control.credential_session_deadline(session)
            .map_err(|e| Error::Host(transport::Error::Control(e)))?;
        // Obtain the existing measured link, not metrics synthesized from
        // a peer or a candidate. Exact candidate fields must match it.
        let (endpoint, at, metrics) = self.control.reviewed_route(session, selected.id)
            .map_err(|e| Error::Host(transport::Error::Control(e)))?;
        if endpoint != (Endpoint { interface: selected.interface, source: selected.source,
            destination: request.route.peer }) || at != selected.observed_at
            || metrics.outbound_bps != selected.outbound_bps
            || metrics.inbound_bps != selected.inbound_bps || metrics.rtt_micros != selected.rtt_micros
        { return Err(Error::Binding); }
        let lease = self.control.grant_reviewed_activations(session, selected.id, endpoint, at,
            metrics, participant.expires_at).map_err(|e| Error::Host(transport::Error::Control(e)))?;
        let result = self.admit_authenticated(registry, node, lease, request, routes, policy, selected,
            rate, reviewed, latest, max_age, trust, now);
        if result.is_err() {
            if self.host.tracks(participant) {
                self.control.mark_uncertain(lease).map_err(|e| Error::Host(transport::Error::Control(e)))?;
            } else {
                // No admission escaped this synchronous call; the host
                // tracks even ambiguous durable writes. Only local unused
                // F19 lease is undone, never F20 reservation/remote state.
                self.control.confirmed_stopped(lease).map_err(|e| Error::Host(transport::Error::Control(e)))?;
            }
        }
        result
    }

    /// Recheck the durable pairing registry, including independent verified
    /// heartbeat, before continuing existing F23 transfers. A failed registry
    /// read denies all tracked sessions. No release without positive absence.
    #[cfg(feature = "credential-result-host")]
    pub fn fence_pairing(&mut self, registry: &Registry, now: u64) -> Result<usize, Error> {
        let identities = registry.active_identities();
        let result = self.host.fence_unverified(&mut self.control, |_, lease| {
            identities.as_ref().is_ok_and(|peers| peers.iter().any(|identity| {
                identity.pin == lease.session.peer && identity.epoch == lease.session.epoch
                    && registry.verified_deadline(identity.node, lease.session, now).is_ok()
            }))
        }).map_err(Error::Host);
        let count = result?;
        identities.map_err(Error::Pairing)?;
        Ok(count)
    }

    /// The host event loop must use this variant for authenticated inference
    /// and keep the shared registry stable across the bounded observation.
    #[cfg(feature = "credential-result-host")]
    pub async fn monitor_authenticated_step(
        &mut self,
        registry: &Registry,
        collector: &LinuxCollector,
        clock: &Clock,
        max_age_ms: u64,
        adapter: &mut impl StopAdapter,
    ) -> Result<StopProgress, Error> {
        let result = async {
            self.fence_pairing(registry, clock.now().map_err(Error::Monitor)?)?;
            let mut progress = self.monitor_step(collector, clock, max_age_ms, adapter).await?;
            let now = clock.now().map_err(Error::Monitor)?;
            if self.fence_pairing(registry, now)? != 0 {
                for journal in &mut self.journals {
                    self.host.propagate_stops(journal, now).map_err(Error::Host)?;
                }
                let more = drive_stops(&mut self.journals, now, adapter)?;
                progress.requested += more.requested;
                progress.unconfirmed += more.unconfirmed;
            }
            Ok(progress)
        }.await;
        if result.is_err() {
            if let Ok(now) = clock.now() {
                let _ = self.shutdown_step(now, adapter);
            } else {
                let _ = self.host.request_shutdown(&mut self.control);
            }
        }
        result
    }

    /// Trusted local control can inspect whether the exact remote Ready
    /// is durable and still active before authorizing a one-shot pump.
    /// This does not deliver an authenticated acknowledgement to the worker.
    #[cfg(feature = "credential-result-host")]
    pub fn remote_ready_committed(&mut self, participant: Participant, process_evidence: Digest,
        now: u64) -> Result<bool, Error> {
        if self.host.is_sealed() || process_evidence == [0;32] { return Ok(false); }
        let index = journal_index(&self.journals, participant.fence.run)?;
        let journal = &mut self.journals[index];
        journal.tick(now).map_err(Error::Journal)?;
        let view = journal.view().map_err(Error::Journal)?;
        Ok(active_participant(&view, participant) && view.nodes.iter().any(|n| {
            n.participant == participant && n.state == NodeState::Ready && n.ready_evidence == Some(process_evidence)
        }))
    }

    #[cfg(feature = "credential-result-host")]
    pub(crate) fn participant_active(&self, participant: Participant) -> Result<bool, Error> {
        if self.host.is_sealed() { return Ok(false); }
        let index = journal_index(&self.journals, participant.fence.run)?;
        let view = self.journals[index].view().map_err(Error::Journal)?;
        Ok(active_participant(&view, participant))
    }

    #[cfg(feature = "credential-result-host")]
    pub(crate) fn execution_heartbeat_window(&self, participant: Participant) -> Result<(u64,u64), Error> {
        if self.host.is_sealed() { return Err(Error::Binding); }
        let index = journal_index(&self.journals, participant.fence.run)?;
        self.journals[index].execution_heartbeat_window(participant).map_err(Error::Journal)
    }

    /// Get the next execution sequence from the durable F20 state, not
    /// the pairing heartbeat counter. Expired execution cannot revive.
    #[cfg(feature = "credential-result-host")]
    pub(crate) fn next_execution_pulse(&mut self, participant: Participant, now: u64) -> Result<u64, Error> {
        if self.host.is_sealed() { return Err(Error::Binding); }
        let index = journal_index(&self.journals, participant.fence.run)?;
        let journal = &mut self.journals[index];
        journal.tick(now).map_err(Error::Journal)?;
        let view = journal.view().map_err(Error::Journal)?;
        if !active_participant(&view, participant) { return Err(Error::Binding); }
        let node = view.nodes.iter().find(|n| n.participant == participant).ok_or(Error::Binding)?;
        node.sequence.checked_add(1).ok_or(Error::Binding)
    }

    #[cfg(feature = "credential-result-host")]
    pub(crate) fn record_execution_pulse(&mut self, participant: Participant, sequence: u64, now: u64)
        -> Result<(), Error> {
        if self.next_execution_pulse(participant, now)? != sequence { return Err(Error::Binding); }
        let index = journal_index(&self.journals, participant.fence.run)?;
        self.journals[index].event(Event::Heartbeat(ai_runtime_llamacpp::rpc_supervisor::Pulse {
            fence: participant.fence, sequence
        }), now).map_err(Error::Journal)
    }

    /// Only a live durable Stopping journal can authorize the managed
    /// two-socket Stop/Absence exchange. A queued adapter intent alone is
    /// insufficient. Recovery uses its separate stop-only owner.
    #[cfg(feature = "credential-result-host")]
    pub(crate) fn require_stopping(&mut self, participant: Participant, now: u64) -> Result<(), Error> {
        let index = journal_index(&self.journals, participant.fence.run)?;
        let journal = &mut self.journals[index];
        journal.tick(now).map_err(Error::Journal)?;
        let view = journal.view().map_err(Error::Journal)?;
        if view.phase != Phase::Stopping || !view.nodes.iter().any(|n| {
            n.participant == participant && matches!(n.state, NodeState::Stopping | NodeState::Uncertain)
        }) { return Err(Error::Binding); }
        Ok(())
    }

    /// Only authenticated, exact remote receipt ingestion calls these
    /// helpers. No Start is dispatched, and a stale/terminal node cannot
    /// be promoted by a late network response.
    #[cfg(feature = "credential-result-host")]
    pub(crate) fn require_starting(&mut self, participant: Participant, now: u64) -> Result<(), Error> {
        if self.host.is_sealed() { return Err(Error::Binding); }
        let index = journal_index(&self.journals, participant.fence.run)?;
        let journal = &mut self.journals[index];
        journal.tick(now).map_err(Error::Journal)?;
        let view = journal.view().map_err(Error::Journal)?;
        if !matches!(view.phase, Phase::StartingWorkers | Phase::StartingCoordinator)
            || !view.nodes.iter().any(|n| n.participant == participant && n.state == NodeState::Starting)
        { return Err(Error::Binding); }
        Ok(())
    }

    #[cfg(feature = "credential-result-host")]
    pub(crate) fn record_remote_ready(&mut self, participant: Participant,
        ready: ai_runtime_llamacpp::rpc_supervisor::Ready, now: u64) -> Result<(), Error> {
        self.require_starting(participant, now)?;
        if ready.fence != participant.fence || ready.reservation != participant.reservation
            || ready.data != participant.data { return Err(Error::Binding); }
        let index = journal_index(&self.journals, participant.fence.run)?;
        let result = self.journals[index].event(Event::Ready(ready), now).map_err(Error::Journal);
        // F20 may persist an abort even for a rejected Ready (e.g. wrong
        // revision). Fence all affected data grants before returning.
        let fenced = fence_journals(&mut self.host, &mut self.control, &mut self.journals, now);
        result?;
        fenced?;
        Ok(())
    }

    pub fn observe_relay(&mut self, report: &Report, now: u64) -> Result<(), Error> {
        let index = journal_index(&self.journals, report.fence.run)?;
        self.host.observe_relay(&mut self.journals[index], report, now).map_err(Error::Host)
    }

    /// Persist authenticated absence first, then reconcile the exact local
    /// tracked participant. If the grant is active the receipt may be
    /// presented again after it drops; no release is inferred.
    pub fn absent(&mut self, absence: Absence, now: u64) -> Result<(), Error> {
        match self.record_absence(absence, now)? {
            AbsenceProgress::Recorded => Ok(()),
            AbsenceProgress::AwaitingLocalDrop => Err(Error::Host(transport::Error::Recovery)),
        }
    }

    /// Trusted receipt ingestion with an explicit deferred-local-drop result.
    pub fn record_absence(&mut self, absence: Absence, now: u64) -> Result<AbsenceProgress, Error> {
        let index = journal_index(&self.journals, absence.fence.run)?;
        let journal = &mut self.journals[index];
        journal.event(Event::Absent(absence), now).map_err(Error::Journal)?;
        let view = journal.view().map_err(Error::Journal)?;
        let participant = view.nodes.iter().find(|node| {
            node.state == NodeState::Absent && node.absence == Some(absence)
        }).ok_or(Error::Binding)?.participant;
        if self.host.tracks(participant) {
            match self.host.reconcile(&mut self.control, journal, absence) {
                Ok(()) => {}
                Err(transport::Error::Recovery) => return Ok(AbsenceProgress::AwaitingLocalDrop),
                Err(error) => return Err(Error::Host(error)),
            }
        }
        Ok(AbsenceProgress::Recorded)
    }

    /// Retry previously persisted receipts after the local relay drops.
    /// A deferred receipt is not counted as released. No remote replay.
    pub fn reconcile_pending(&mut self) -> Result<usize, Error> {
        reconcile_journals(&mut self.host, &mut self.control, &self.journals)
    }

    /// One cycle for a trusted host event loop. Unlike the foreground loop,
    /// this returns ownership to the orchestrator between observations, so
    /// authenticated receipts and relay reports can be processed.
    pub async fn monitor_step(
        &mut self,
        collector: &LinuxCollector,
        clock: &Clock,
        max_age_ms: u64,
        adapter: &mut impl StopAdapter,
    ) -> Result<StopProgress, Error> {
        let result = async {
            if max_age_ms == 0 || max_age_ms > 10_000 {
                return Err(Error::Config);
            }
            self.reconcile_pending()?;
            fence_journals(&mut self.host, &mut self.control, &mut self.journals,
                clock.now().map_err(Error::Monitor)?)?;
            transport_monitor::cycle(&mut self.host, &mut self.control, collector, clock, max_age_ms)
                .await.map_err(Error::Monitor)?;
            let now = clock.now().map_err(Error::Monitor)?;
            fence_journals(&mut self.host, &mut self.control, &mut self.journals, now)?;
            for journal in &mut self.journals {
                self.host.propagate_stops(journal, now).map_err(Error::Host)?;
            }
            let progress = drive_stops(&mut self.journals, now, adapter)?;
            self.reconcile_pending()?;
            Ok(progress)
        }.await;
        if result.is_err() {
            // Persist stop intent as well as fencing local grants.
            if let Ok(now) = clock.now() {
                let _ = self.shutdown_step(now, adapter);
            } else {
                let _ = self.host.request_shutdown(&mut self.control);
            }
        }
        result
    }

    /// Explicit foreground monitoring; no Start dispatch or admission retry.
    /// Callback must be a trusted, bounded adapter. Retain the journals if
    /// any stop is unconfirmed. Shutdown does not prove remote absence.
    pub async fn monitor(
        &mut self,
        collector: &LinuxCollector,
        clock: &Clock,
        period: Duration,
        max_age_ms: u64,
        shutdown: oneshot::Receiver<()>,
        adapter: &mut impl StopAdapter,
    ) -> Result<(), Error> {
        let journals = &mut self.journals;
        let result = transport_monitor::run(
            &mut self.host, &mut self.control, collector, clock, period, max_age_ms,
            shutdown,
            |host, control, now| {
                reconcile_journals(host, control, journals)
                    .map_err(|_| transport_monitor::Error::Dispatch)?;
                fence_journals(host, control, journals, now)
                    .map_err(|_| transport_monitor::Error::Dispatch)?;
                for journal in journals.iter_mut() {
                    host.propagate_stops(journal, now).map_err(transport_monitor::Error::Host)?;
                }
                drive_stops(journals, now, adapter).map_err(|_| transport_monitor::Error::Dispatch)?;
                Ok(())
            },
        ).await;
        // Seal even if configuration was invalid before entering the loop.
        let drained = match clock.now() {
            Ok(now) => self.shutdown_step(now, adapter),
            Err(error) => {
                let _ = self.host.request_shutdown(&mut self.control);
                Err(Error::Monitor(error))
            }
        };
        result.map_err(Error::Monitor)?;
        let progress = drained?;
        if progress.unconfirmed != 0 || !self.drained()? {
            return Err(Error::Dispatch);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_run_is_not_inferred_from_empty_journal_set() {
        assert!(matches!(
            journal_index(&[], RunId { incarnation: 1, job: 1 }),
            Err(Error::Binding)
        ));
    }
    #[test]
    fn admission_requires_exact_started_participant_and_live_run() {
        use ai_runtime_llamacpp::rpc_supervisor::{DataGrant, Fence, NodeView};
        let run = RunId { incarnation: 1, job: 1 };
        let participant = Participant {
            fence: Fence { run, node: 2, peer_epoch: 3, generation: 4 },
            reservation: [1; 32],
            expires_at: 100,
            data: Some(DataGrant { link: 1, route_evidence: [2; 32], grant: [3; 32], isolation_review: [4; 32] }),
        };
        let mut view = View {
            id: run,
            phase: Phase::Preparing,
            end: None,
            now: 1,
            nodes: vec![NodeView {
                participant,
                state: NodeState::Reserved,
                last_pulse: 1,
                sequence: 0,
                ready_evidence: None,
                absence: None,
            }],
            placement_evidence: None,
            completion_evidence: None,
        };
        assert!(!active_participant(&view, participant));
        view.phase = Phase::StartingWorkers;
        assert!(!active_participant(&view, participant));
        view.nodes[0].state = NodeState::Starting;
        assert!(active_participant(&view, participant));
        assert!(!active_participant(&view, Participant { reservation: [9; 32], ..participant }));
        assert!(!active_participant(&view, Participant { expires_at: 101, ..participant }));
        view.nodes[0].state = NodeState::Ready;
        assert!(active_participant(&view, participant));
        view.phase = Phase::Stopping;
        assert!(!active_participant(&view, participant));
    }

    #[test]
    fn shutdown_seals_empty_service_and_is_idempotent() {
        use ai_node_agent::control::Limits;
        use ai_runtime_llamacpp::{rpc_route_ledger::RouteReview, rpc_sessions::InterfaceBudget};
        use std::{fs, os::unix::fs::PermissionsExt};

        let dir = tempfile::tempdir().unwrap_or_else(|_| panic!("fixture directory"));
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))
            .unwrap_or_else(|_| panic!("fixture permissions"));
        let ledger = Ledger::begin(dir.path(), InterfaceBudget {
            interface: 2, max_sessions: 2,
            outbound_bytes_per_sec: 1000, inbound_bytes_per_sec: 1000,
        }, vec![RouteReview {
            id: 1, interface: 2, peer: [1; 32],
            source: std::net::Ipv4Addr::new(192, 168, 10, 1).into(),
            destination: std::net::Ipv4Addr::new(192, 168, 10, 2).into(),
            review: [2; 32],
        }]).unwrap_or_else(|_| panic!("fixture ledger"));
        let buffers = Budget::new(2, 1024).unwrap_or_else(|_| panic!("fixture budget"));
        let host = TransportHost::new(ledger, buffers).unwrap_or_else(|_| panic!("fixture host"));
        let control = Coordinator::new(Limits {
            peers: 2, pending: 2, routes_per_peer: 2,
            pairing_ttl: 10, heartbeat_ttl: 10, measurement_ttl: 10,
        }).unwrap_or_else(|_| panic!("fixture control"));
        let mut service = DaemonTransport::new(host, control);
        struct NoDispatch;
        impl StopAdapter for NoDispatch {
            fn dispatch_stop(&mut self, _: Intent) -> Result<(), DispatchUnconfirmed> {
                panic!("unexpected dispatch")
            }
        }
        let mut adapter = NoDispatch;
        assert!(matches!(service.drained(), Ok(false)));
        assert_eq!(service.shutdown_step(1, &mut adapter).ok(), Some(StopProgress::default()));
        assert!(matches!(service.drained(), Ok(true)));
        assert_eq!(service.shutdown_step(2, &mut adapter).ok(), Some(StopProgress::default()));
        assert!(matches!(service.drained(), Ok(true)));
    }

    #[test]
    fn empty_stop_set_has_no_dispatch_or_release() {
        struct NoDispatch;
        impl StopAdapter for NoDispatch {
            fn dispatch_stop(&mut self, _: Intent) -> Result<(), DispatchUnconfirmed> {
                panic!("unexpected dispatch")
            }
        }
        let mut adapter = NoDispatch;
        let result = drive_stops(&mut [], 1, &mut adapter);
        assert!(matches!(result, Ok(StopProgress { requested: 0, unconfirmed: 0 })));
    }
}
