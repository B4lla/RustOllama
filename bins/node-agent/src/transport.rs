//! Opt-in host composition; no listener, authenticated control or daemon startup.
use crate::control::{self, Coordinator, DataLease, Objective};
use ai_runtime_llamacpp::{
    distributed::Digest,
    rpc_inventory::{Observation, Query},
    rpc_journal::{Event, Journal},
    rpc_mtls::{Admission, Request, TrustReview},
    rpc_relay::{Budget, RateLimits, Report},
    rpc_route_ledger::{self, Custody, Ledger},
    rpc_route_policy::{Candidate, Policy},
    rpc_sessions::Usage,
    rpc_supervisor::{Absence, NodeState, Participant},
};
use std::collections::BTreeMap;

const MAX_TRACKED: usize = 1024;

#[derive(Debug)]
pub enum Error {
    Control(control::Error),
    Ledger(rpc_route_ledger::Error),
    Journal(ai_runtime_llamacpp::rpc_journal::Error),
    Binding,
    Busy,
    Recovery,
    Trust(ai_runtime_llamacpp::rpc_mtls::Error),
}

#[derive(Clone)]
struct Tracked {
    lease: DataLease,
    participant: Participant,
    stop_requested: bool,
    candidate: Candidate,
    query: Query,
    baseline: Observation,
    trust: Option<TrustReview>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    pub tracked: usize,
    pub stopping: usize,
    pub local: Usage,
}

/// Single host owner per ledger/interface. Inputs are authenticated externally.
pub struct TransportHost {
    ledger: Ledger,
    buffers: Budget,
    tracked: BTreeMap<Digest, Tracked>,
    sealed: bool,
}

fn check(
    control: &Coordinator,
    lease: DataLease,
    request: &Request,
    selected: Candidate,
    policy: Policy,
) -> Result<(), Error> {
    let (endpoint, measured_at, metrics) =
        control.leased_route(lease).map_err(Error::Control)?;
    let participant = request.participant;
    let data = participant.data.ok_or(Error::Binding)?;
    if lease.objective != Objective::Activations
        || request.now_ms != control.clock()
        || policy.now != control.clock()
        || lease.session.peer != selected.peer
        || request.binding.peer != lease.session.peer
        || participant.fence.peer_epoch != lease.session.epoch
        || participant.expires_at > lease.expires_at
        || data.link != lease.route
        || selected.id != lease.route
        || selected.interface != endpoint.interface
        || selected.source != endpoint.source
        || selected.destination != endpoint.destination.ip()
        || request.route.local.ip() != endpoint.source
        || request.route.peer != endpoint.destination
        || selected.observed_at != measured_at
        || selected.outbound_bps != metrics.outbound_bps
        || selected.inbound_bps != metrics.inbound_bps
        || selected.rtt_micros != metrics.rtt_micros
    {
        return Err(Error::Binding);
    }
    Ok(())
}

impl TransportHost {
    /// Host must reconcile prior epochs externally before construction.
    pub fn new(ledger: Ledger, buffers: Budget) -> Result<Self, Error> {
        if !ledger.pending_cleanup().map_err(Error::Ledger)?.is_empty() {
            return Err(Error::Recovery);
        }
        Ok(Self {
            ledger,
            buffers,
            tracked: BTreeMap::new(),
            sealed: false,
        })
    }

    /// Exact local tracking lookup, not a release or admission receipt.
    pub fn tracks(&self, participant: Participant) -> bool {
        self.tracked.values().any(|entry| entry.participant == participant)
    }

    /// Fence the exact tracked attempt, retain its F19 reservation as
    /// uncertain, and observe the local registry after all leases drop.
    /// No remote absence or capacity release is inferred here.
    pub fn observe_local_grant_closed(
        &mut self, control: &mut Coordinator, participant: Participant,
    ) -> Result<Option<rpc_route_ledger::LocalGrantClosed>, Error> {
        let grant = participant.data.ok_or(Error::Binding)?.grant;
        let entry = self.tracked.get_mut(&grant).filter(|e| e.participant == participant)
            .ok_or(Error::Binding)?;
        entry.stop_requested = true;
        let observation = self.ledger.observe_local_grant_closed(participant);
        control.mark_uncertain(entry.lease).map_err(Error::Control)?;
        observation.map_err(Error::Ledger)
    }

    pub fn pending_cleanup_count(&self) -> Result<usize, Error> {
        self.ledger.pending_cleanup().map(|pending| pending.len()).map_err(Error::Ledger)
    }

    pub fn is_sealed(&self) -> bool {
        self.sealed
    }

    pub fn status(&self) -> Result<Status, Error> {
        Ok(Status {
            tracked: self.tracked.len(),
            stopping: self.tracked.values().filter(|s| s.stop_requested).count(),
            local: self.ledger.local_usage().map_err(Error::Ledger)?,
        })
    }

    /// Register an externally authenticated trust review.
    pub fn register_trust(&mut self, review: TrustReview, now: u64) -> Result<(), Error> {
        if self.sealed { return Err(Error::Busy); }
        self.ledger.register_trust(review, now).map_err(Error::Ledger)
    }

    /// Trusted host metadata; no secret material.
    pub fn custody_inventory(&self) -> Result<Vec<(TrustReview, Custody, bool)>, Error> {
        self.ledger.custody_inventory().map_err(Error::Ledger)
    }

    #[cfg(feature = "rpc-tls-custody")]
    pub(crate) fn confirm_key_ready(&mut self, review: TrustReview, now: u64) -> Result<(), Error> {
        if self.sealed { return Err(Error::Busy); }
        self.ledger.confirm_key_ready(review, now).map_err(Error::Ledger)
    }

    #[cfg(feature = "rpc-tls-custody")]
    pub(crate) fn begin_key_delete(&mut self, review: TrustReview) -> Result<(), Error> {
        self.ledger.begin_key_delete(review).map_err(Error::Ledger)
    }

    #[cfg(feature = "rpc-tls-custody")]
    pub(crate) fn confirm_key_deleted(&mut self, review: TrustReview) -> Result<(), Error> {
        self.ledger.confirm_key_deleted(review).map_err(Error::Ledger)
    }

    /// One F19 lease maps to one F20 attempt. Their generations are independent.
    #[allow(clippy::too_many_arguments)]
    fn admit_inner(
        &mut self,
        control: &Coordinator,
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
    ) -> Result<Admission, Error> {
        check(control, lease, &request, selected, policy)?;
        let participant = request.participant;
        let grant = participant.data.ok_or(Error::Binding)?.grant;
        if self.sealed || self.tracked.len() >= MAX_TRACKED
            || self.tracked.contains_key(&grant)
            || self.tracked.values().any(|s| s.lease == lease)
        {
            return Err(Error::Busy);
        }
        let query = Query { local: request.route.local, peer: request.route.peer };
        let result = self.ledger.issue_scoped(
            request, routes, policy, selected, &self.buffers, rate, reviewed, latest, max_age, trust,
        );
        let consumed = match self.ledger.pending_cleanup() {
            Ok(pending) => pending.contains(&participant),
            Err(_) => true,
        };
        if result.is_ok() || consumed {
            self.tracked.insert(
                grant,
                Tracked {
                    lease,
                    participant,
                    stop_requested: result.is_err(),
                    candidate: selected,
                    query,
                    baseline: latest.clone(),
                    trust: Some(trust),
                },
            );
        }
        result.map_err(Error::Ledger)
    }

    /// Reviewed credential path for the host, with an explicit data-plane
    /// CA set and local/remote pins. No provider credential substitution.
    #[allow(clippy::too_many_arguments)]
    pub fn admit_scoped(
        &mut self,
        control: &Coordinator,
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
    ) -> Result<Admission, Error> {
        trust.validate_request(&request).map_err(Error::Trust)?;
        self.admit_inner(
            control, lease, request, routes, policy, selected, rate, reviewed, latest, max_age, trust,
        )
    }

    /// Cancel all live uses of an explicitly retired trust generation.
    /// Persist retirement before cancellation.
    /// Does not lift peer/route revocations or assert cleanup.
    pub fn retire_trust(
        &mut self,
        control: &mut Coordinator,
        evidence: Digest,
        generation: u64,
    ) -> Result<usize, Error> {
        if evidence == [0; 32] || generation == 0 {
            return Err(Error::Binding);
        }
        self.ledger.retire_trust(evidence, generation).map_err(Error::Ledger)?;
        let mut count = 0;
        let mut failure = None;
        for tracked in self.tracked.values_mut().filter(|s| {
            s.trust.is_some_and(|t| t.evidence == evidence && t.generation == generation)
        }) {
            if !tracked.stop_requested {
                count += 1;
            }
            tracked.stop_requested = true;
            if let Err(error) = self.ledger.stop_attempt(tracked.participant) {
                failure = Some(Error::Ledger(error));
            }
            if let Err(error) = control.mark_uncertain(tracked.lease) {
                failure = Some(Error::Control(error));
            }
        }
        match failure {
            Some(error) => Err(error),
            None => Ok(count),
        }
    }

    /// Apply a trusted host's additional authorization gate to existing
    /// attempts. A denied session is fenced, never released or readmitted.
    pub fn fence_unverified(
        &mut self,
        control: &mut Coordinator,
        mut verified: impl FnMut(Participant, DataLease) -> bool,
    ) -> Result<usize, Error> {
        let mut count = 0;
        let mut failure = None;
        for tracked in self.tracked.values_mut() {
            if verified(tracked.participant, tracked.lease) {
                continue;
            }
            if !tracked.stop_requested {
                count += 1;
            }
            tracked.stop_requested = true;
            if let Err(error) = self.ledger.stop_attempt(tracked.participant) {
                failure = Some(Error::Ledger(error));
            }
            if let Err(error) = control.mark_uncertain(tracked.lease) {
                failure = Some(Error::Control(error));
            }
        }
        match failure {
            Some(error) => Err(error),
            None => Ok(count),
        }
    }

    /// Heartbeat/measurement/lease expiration cancels but does not release.
    pub fn tick(&mut self, control: &mut Coordinator, now: u64) -> Result<usize, Error> {
        let clock = control.tick(now);
        let mut count = 0;
        let mut failure = None;
        let mut control_failure = None;
        for tracked in self.tracked.values_mut() {
            if tracked.stop_requested || clock.is_err() || control.leased_route(tracked.lease).is_err()
                || tracked.trust.is_some_and(|t| now >= t.expires_at)
            {
                if let Err(error) = self.ledger.stop_attempt(tracked.participant) {
                    failure = Some(error);
                }
                if let Err(error) = control.mark_uncertain(tracked.lease) {
                    // Keep the mapping, but surface failure to fence control.
                    control_failure = Some(error);
                }
                if !tracked.stop_requested {
                    tracked.stop_requested = true;
                    count += 1;
                }
            }
        }
        if let Some(error) = failure {
            return Err(Error::Ledger(error));
        }
        clock.map_err(Error::Control)?;
        if let Some(error) = control_failure {
            return Err(Error::Control(error));
        }
        Ok(count)
    }

    /// Capture targets are derived only from already admitted exact tuples.
    #[cfg(target_os = "linux")]
    pub(crate) fn capture_targets(&self) -> Vec<(Digest, Query)> {
        self.tracked.iter().filter(|(_, s)| !s.stop_requested)
            .map(|(grant, s)| (*grant, s.query)).collect()
    }

    /// No capture or a changed live observation fences the route and lease.
    #[cfg(target_os = "linux")]
    pub(crate) fn observe_route(
        &mut self,
        control: &mut Coordinator,
        grant: Digest,
        latest: Option<&Observation>,
        now: u64,
        max_age: u64,
    ) -> Result<bool, Error> {
        let tracked = self.tracked.get(&grant).ok_or(Error::Binding)?;
        if tracked.stop_requested {
            return Ok(false);
        }
        if latest.is_some_and(|latest| tracked.baseline.check_live(
            latest, tracked.candidate, tracked.query, now, max_age,
        ).is_ok()) {
            return Ok(false);
        }
        let route = tracked.candidate.id;
        // Mark every affected local lease before making the durable change.
        let mut failure = None;
        for session in self.tracked.values_mut().filter(|s| s.candidate.id == route) {
            session.stop_requested = true;
            if let Err(error) = control.mark_uncertain(session.lease) {
                failure = Some(error);
            }
        }
        self.ledger.revoke_route(route).map_err(Error::Ledger)?;
        if let Some(error) = failure {
            return Err(Error::Control(error));
        }
        Ok(true)
    }

    /// Irreversibly seal this host instance and signal every outstanding grant.
    /// Retain the mappings and quotas until positive reconciliation.
    pub fn request_shutdown(&mut self, control: &mut Coordinator) -> Result<(), Error> {
        self.sealed = true;
        let mut failure = None;
        for tracked in self.tracked.values_mut() {
            tracked.stop_requested = true;
            if let Err(error) = self.ledger.stop_attempt(tracked.participant) {
                failure = Some(Error::Ledger(error));
            }
            if let Err(error) = control.mark_uncertain(tracked.lease) {
                failure = Some(Error::Control(error));
            }
        }
        match failure {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// Caller routes each run to its own F20 journal and dispatches stop effects.
    pub fn propagate_stops(&self, journal: &mut Journal, now: u64) -> Result<usize, Error> {
        let view = journal.view().map_err(Error::Journal)?;
        let mut count = 0;
        for tracked in self.tracked.values().filter(|s| s.stop_requested) {
            if tracked.participant.fence.run != view.id {
                continue;
            }
            let node = view.nodes.iter().find(|n| n.participant.fence == tracked.participant.fence
                && n.participant.reservation == tracked.participant.reservation
                && n.participant.data == tracked.participant.data).ok_or(Error::Binding)?;
            if !matches!(node.state, NodeState::Absent | NodeState::Stopping | NodeState::Uncertain) {
                journal.event(Event::Revoked(tracked.participant.fence), now).map_err(Error::Journal)?;
                count += 1;
            }
        }
        Ok(count)
    }

    pub fn observe_relay(&mut self, journal: &mut Journal, report: &Report, now: u64) -> Result<(), Error> {
        let tracked = self.tracked.values_mut().find(|s| s.participant.fence == report.fence)
            .ok_or(Error::Binding)?;
        self.ledger.observe_relay(journal, report, now).map_err(Error::Ledger)?;
        if report.end != ai_runtime_llamacpp::rpc_relay::End::Complete {
            tracked.stop_requested = true;
        }
        Ok(())
    }

    /// Only a positive receipt already persisted by F20 can release F19.
    pub fn reconcile(
        &mut self,
        control: &mut Coordinator,
        journal: &Journal,
        absence: Absence,
    ) -> Result<(), Error> {
        let grant = absence.data.ok_or(Error::Binding)?.grant;
        let tracked = self.tracked.get(&grant).ok_or(Error::Binding)?.clone();
        let view = journal.view().map_err(Error::Journal)?;
        if !view.nodes.iter().any(|n| n.participant.fence == tracked.participant.fence
            && n.participant.reservation == tracked.participant.reservation
            && n.participant.data == tracked.participant.data
            && n.absence == Some(absence)
            && n.state == NodeState::Absent)
        {
            return Err(Error::Binding);
        }
        match self.ledger.confirm_absence(absence) {
            Ok(()) => {}
            Err(rpc_route_ledger::Error::Recovery) => {
                // A durable remote receipt is not evidence that the local
                // relay has dropped. Fence it immediately and retain quotas.
                if let Some(entry) = self.tracked.get_mut(&grant) {
                    entry.stop_requested = true;
                }
                let stopped = self.ledger.stop_attempt(tracked.participant);
                let fenced = control.mark_uncertain(tracked.lease);
                stopped.map_err(Error::Ledger)?;
                fenced.map_err(Error::Control)?;
                return Err(Error::Recovery);
            }
            Err(error) => return Err(Error::Ledger(error)),
        }
        control.confirmed_stopped(tracked.lease).map_err(Error::Control)?;
        self.tracked.remove(&grant);
        Ok(())
    }

    /// Retry only exact positive receipts already persisted by F20. A grant
    /// that has not dropped remains fenced; no new remote receipt is needed.
    /// Other failures are surfaced after attempting all matching receipts.
    pub fn reconcile_journal(
        &mut self,
        control: &mut Coordinator,
        journal: &Journal,
    ) -> Result<usize, Error> {
        let view = journal.view().map_err(Error::Journal)?;
        let mut count = 0;
        let mut failure = None;
        for node in view.nodes {
            if node.state != NodeState::Absent || !self.tracks(node.participant) {
                continue;
            }
            let Some(absence) = node.absence else {
                failure = Some(Error::Binding);
                continue;
            };
            match self.reconcile(control, journal, absence) {
                Ok(()) => count += 1,
                Err(Error::Recovery) => {}
                Err(error) => failure = Some(error),
            }
        }
        match failure {
            Some(error) => Err(error),
            None => Ok(count),
        }
    }
}
