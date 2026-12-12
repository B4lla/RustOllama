//! F19 cooperative memory and activation control for F24/F20.
//! Actual OS/transport effects and authentication are supplied by NodeService.
use super::{Acquired, Binding, HostAuthority, HostEvent, Observation, Physical, Reviewed};
use crate::{
    distributed::{Backend, LinkReceipt, RunReceipt},
    f24_receipts::Authority,
    rpc_admission::{Peer, ReservationReceipt, ReviewedPlan},
    rpc_journal::{DispatchUnconfirmed, Event},
    rpc_node_control::{self, RamBinding, RemoteReceipt},
    rpc_store::PendingRun,
    rpc_supervisor::{Absence, Intent, NodeState, Participant, Phase, Policy, Quality, Spec, View},
};
use ai_node_agent::control::{Coordinator, DataLease, MemoryLease, Objective, Session};
use ai_performance::{
    experiments::campaign::{Manifest, adapter::StartError, runner::Step},
    planning::ActiveAllocation,
    transport::Digest,
};
use std::sync::{Arc, Mutex};

#[cfg(target_os = "linux")]
pub mod local;

pub struct RemoteEffects {
    pub reservation: Digest,
    pub transport_grant: Digest,
    pub isolation_review: Digest,
}

/// Trusted, bounded physical service. The caller must retain durable evidence
/// of partial acquisition before external effects, even if a call fails.
/// Implementations must not re-enter the coordinator mutex from dispatch.
pub trait NodeService: HostAuthority {
    fn clock(&mut self) -> u64;
    fn plan(&mut self, m: Manifest, step: Step, reservation: Digest)
        -> Result<Reviewed, StartError>;
    fn authorize_acquisition(&mut self, m: Manifest, b: Binding, plan: &ReviewedPlan,
        allocation: &ActiveAllocation<'_>) -> bool;
    fn acquire_local(&mut self, b: Binding, pending: &PendingRun<'_>,
        allocation: &ActiveAllocation<'_>)
        -> Result<(Peer, ReservationReceipt), DispatchUnconfirmed>;
    /// Record exact cooperative handles before physical acquisition.
    fn remember_lease(&mut self, b: Binding, memory: MemoryLease, data: Option<DataLease>)
        -> Result<(), DispatchUnconfirmed>;
    fn acquire_remote(&mut self, b: Binding, pending: &PendingRun<'_>,
        memory: MemoryLease, data: DataLease) -> Result<RemoteEffects, DispatchUnconfirmed>;
    fn active_links(&mut self, b: Binding) -> Result<Vec<LinkReceipt>, DispatchUnconfirmed>;
    fn dispatch(&mut self, b: Binding, intent: Intent) -> Result<(), DispatchUnconfirmed>;
    fn next_event(&mut self, b: Binding) -> Result<Option<HostEvent>, DispatchUnconfirmed>;
    fn next_event_for(&mut self, b: Binding, _view: &View) -> Result<Option<HostEvent>, DispatchUnconfirmed> {
        self.next_event(b)
    }
    fn verify_absence(&mut self, b: Binding, participant: Participant, absence: Absence) -> bool;
    fn observation(&mut self, b: Binding, view: &View)
        -> Result<Option<Observation>, DispatchUnconfirmed>;
}

struct Remote {
    receipt: RemoteReceipt,
    participant: Participant,
    released: Option<Absence>,
}
struct Attempt {
    binding: Binding,
    local: Option<Participant>,
    remotes: Vec<Remote>,
    complete: bool,
}
pub struct NodePhysical<S> {
    control: Arc<Mutex<Coordinator>>,
    service: S,
    attempt: Option<Attempt>,
}
impl<S: NodeService> NodePhysical<S> {
    /// Use the daemon's existing coordinator, never a new ledger.
    pub fn new(control: Arc<Mutex<Coordinator>>, service: S) -> Self {
        Self { control, service, attempt: None }
    }
}

fn matches_absence(p: Participant, a: Absence) -> bool {
    p.fence == a.fence && p.reservation == a.reservation && p.data == a.data
        && a.process_absence != [0; 32] && a.reservation_release != [0; 32]
        && match (p.data, a.data_closed) {
            (Some(_), Some(d)) => d != [0; 32],
            (None, None) => true,
            _ => false,
        }
}

impl<S: NodeService> Authority for NodePhysical<S> {
    fn verify(&mut self, m: Manifest, r: &RunReceipt, o: &Observation) -> bool {
        self.service.verify(m, r, o)
    }
}
impl<S: NodeService> HostAuthority for NodePhysical<S> {
    fn authorize(&mut self, m: Manifest, b: Binding, spec: &Spec) -> bool {
        self.attempt.as_ref().is_some_and(|a| a.binding == b && a.complete
            && a.local.is_some_and(|p| spec.participants.contains(&p))
            && spec.participants.len() == a.remotes.len() + 1
            && a.remotes.iter().all(|r| spec.participants.contains(&r.participant)))
            && self.service.authorize(m, b, spec)
    }
    fn live(&mut self, m: Manifest, b: Binding, view: &View) -> bool {
        let Some(a) = self.attempt.as_ref() else { return false };
        if a.binding != b || !a.complete || view.id != b.run { return false; }
        let now = self.service.clock();
        let Ok(mut control) = self.control.lock() else { return false };
        if control.tick(now).is_err() { return false; }
        let valid = a.remotes.iter().all(|r| {
            let Some(node) = view.nodes.iter().find(|n| n.participant == r.participant)
                else { return false };
            if node.state == NodeState::Absent {
                return r.released.is_some() && node.absence == r.released;
            }
            r.released.is_none()
                && control.validate_memory(r.receipt.memory).is_ok()
                && control.validate_data(r.receipt.data).is_ok()
        });
        drop(control);
        valid && self.service.live(m, b, view)
    }
    fn verify_terminal(&mut self, m: Manifest, b: Binding, view: &View,
        r: &RunReceipt, q: Quality, o: &Observation) -> bool {
        self.attempt.as_ref().is_some_and(|a| a.binding == b && a.complete
            && a.remotes.iter().all(|r| r.released.is_some()
                && view.nodes.iter().any(|n| n.participant == r.participant
                    && n.state == NodeState::Absent && n.absence == r.released)))
            && self.service.verify_terminal(m, b, view, r, q, o)
    }
}
impl<S: NodeService> Physical for NodePhysical<S> {
    fn clock(&mut self) -> u64 { self.service.clock() }
    fn plan(&mut self, m: Manifest, step: Step, reservation: Digest)
        -> Result<Reviewed, StartError> {
        if self.attempt.as_ref().is_some_and(|a| !a.complete
            || a.remotes.iter().any(|r| r.released.is_none())) {
            return Err(StartError::Unknown);
        }
        self.service.plan(m, step, reservation)
    }
    fn authorize_acquisition(&mut self, m: Manifest, b: Binding, plan: &ReviewedPlan,
        allocation: &ActiveAllocation<'_>) -> bool {
        self.service.authorize_acquisition(m, b, plan, allocation)
    }
    fn acquire(&mut self, b: Binding, pending: &PendingRun<'_>,
        allocation: &ActiveAllocation<'_>, policy: Policy) -> Result<Acquired, DispatchUnconfirmed> {
        let plan = pending.reviewed_plan();
        let now = self.service.clock();
        if now >= policy.run_deadline || policy.run_deadline > b.deadline || plan.id() != b.run {
            return Err(DispatchUnconfirmed);
        }
        // Resolve all remote bindings before effects. Only reviewed CPU/RAM
        // placements and exact activation routes are eligible.
        let mut bindings = Vec::new();
        let mut sessions = std::collections::BTreeSet::new();
        for a in plan.allocations().iter().filter(|a| a.node != plan.expected().coordinator) {
            if !sessions.insert(a.peer_evidence) || a.pools.len() != 1
                || !plan.expected().devices.iter()
                .filter(|d| d.node == a.node).all(|d| d.backend == Backend::Cpu) {
                return Err(DispatchUnconfirmed);
            }
            let link = plan.expected().links.iter().find(|l| l.remote == a.node)
                .ok_or(DispatchUnconfirmed)?;
            bindings.push((RamBinding {
                node: a.node, session: Session { peer: a.peer_evidence, epoch: a.peer_epoch },
                pool: a.pools[0].0,
            }, link.id));
        }
        if bindings.is_empty() { return Err(DispatchUnconfirmed); }
        self.attempt = Some(Attempt { binding: b, local: None, remotes: Vec::new(), complete: false });
        let (local_peer, local) = self.service.acquire_local(b, pending, allocation)?;
        if local_peer.node != plan.expected().coordinator
            || local.participant.fence.node != local_peer.node {
            return Err(DispatchUnconfirmed);
        }
        let attempt = self.attempt.as_mut().ok_or(DispatchUnconfirmed)?;
        attempt.local = Some(local.participant);
        let mut peers = vec![local_peer];
        let mut receipts = vec![local];
        for (binding, route) in bindings {
            let now = self.service.clock();
            let memory = {
                let mut control = self.control.lock().map_err(|_| DispatchUnconfirmed)?;
                control.tick(now).map_err(|_| DispatchUnconfirmed)?;
                rpc_node_control::reserve_remote_ram(
                    pending, &mut control, binding, policy.run_deadline)
                    .map_err(|_| DispatchUnconfirmed)?
            };
            pending.record_f24_memory(binding.node, memory)
                .map_err(|_| DispatchUnconfirmed)?;
            self.service.remember_lease(b, memory, None)?;
            let data = {
                let mut control = self.control.lock().map_err(|_| DispatchUnconfirmed)?;
                control.tick(self.service.clock()).map_err(|_| DispatchUnconfirmed)?;
                control.validate_memory(memory).map_err(|_| DispatchUnconfirmed)?;
                control.grant_data(binding.session, route, Objective::Activations,
                    policy.run_deadline).map_err(|_| DispatchUnconfirmed)?
            };
            pending.record_f24_data(binding.node, memory, data)
                .map_err(|_| DispatchUnconfirmed)?;
            self.service.remember_lease(b, memory, Some(data))?;
            let effects = self.service.acquire_remote(b, pending, memory, data)?;
            let remote = RemoteReceipt {
                binding, memory, data, physical_reservation: effects.reservation,
                transport_grant: effects.transport_grant, isolation_review: effects.isolation_review,
            };
            let (peer, receipt) = {
                let mut control = self.control.lock().map_err(|_| DispatchUnconfirmed)?;
                control.tick(self.service.clock()).map_err(|_| DispatchUnconfirmed)?;
                rpc_node_control::receipt(plan, &control, remote).map_err(|_| DispatchUnconfirmed)?
            };
            pending.record_f24_remote(binding.node, memory, data, receipt.participant)
                .map_err(|_| DispatchUnconfirmed)?;
            attempt.remotes.push(Remote { receipt: remote, participant: receipt.participant, released: None });
            peers.push(peer);
            receipts.push(receipt);
        }
        let links = self.service.active_links(b)?;
        attempt.complete = true;
        Ok(Acquired { receipts, peers, links })
    }
    fn dispatch(&mut self, b: Binding, intent: Intent) -> Result<(), DispatchUnconfirmed> {
        let a = self.attempt.as_ref().ok_or(DispatchUnconfirmed)?;
        if a.binding != b { return Err(DispatchUnconfirmed); }
        match intent {
            Intent::Start { participant, .. } => {
                if !a.complete || self.service.clock() >= b.deadline
                    || !(a.local == Some(participant)
                        || a.remotes.iter().any(|r| r.participant == participant)) {
                    return Err(DispatchUnconfirmed);
                }
                let mut control = self.control.lock().map_err(|_| DispatchUnconfirmed)?;
                control.tick(self.service.clock()).map_err(|_| DispatchUnconfirmed)?;
                for remote in &a.remotes {
                    control.validate_memory(remote.receipt.memory).map_err(|_| DispatchUnconfirmed)?;
                    control.validate_data(remote.receipt.data).map_err(|_| DispatchUnconfirmed)?;
                }
                // Serialize F19 revocation with every bounded Start handoff.
                self.service.dispatch(b, intent)
            }
            Intent::Stop { fence, reservation, data } => {
                let known = |p: Participant| p.fence == fence && p.reservation == reservation && p.data == data;
                if !a.local.is_some_and(known)
                    && !a.remotes.iter().any(|r| known(r.participant)) {
                    return Err(DispatchUnconfirmed);
                }
                self.service.dispatch(b, intent)
            }
        }
    }
    fn next_event(&mut self, _: Binding) -> Result<Option<HostEvent>, DispatchUnconfirmed> {
        Err(DispatchUnconfirmed)
    }
    fn next_event_for(&mut self, b: Binding, view: &View)
        -> Result<Option<HostEvent>, DispatchUnconfirmed> {
        let a = self.attempt.as_mut().ok_or(DispatchUnconfirmed)?;
        if a.binding != b || view.id != b.run { return Err(DispatchUnconfirmed); }
        let event = self.service.next_event_for(b, view)?;
        if matches!(&event, Some(HostEvent::Lifecycle(Event::Renew(_)))) {
            return Err(DispatchUnconfirmed);
        }
        if let Some(HostEvent::Lifecycle(Event::Absent(absence))) = &event {
            let absence = *absence;
            if !matches!(view.phase, Phase::Stopping | Phase::Terminal) {
                return Err(DispatchUnconfirmed);
            }
            let node = view.nodes.iter().find(|n| n.participant.fence == absence.fence)
                .ok_or(DispatchUnconfirmed)?;
            if !matches_absence(node.participant, absence)
                || !matches!(node.state, NodeState::Stopping | NodeState::Uncertain | NodeState::Absent)
                || !self.service.verify_absence(b, node.participant, absence) {
                return Err(DispatchUnconfirmed);
            }
            if let Some(r) = a.remotes.iter_mut().find(|r| r.participant == node.participant) {
                if let Some(previous) = r.released {
                    if previous != absence { return Err(DispatchUnconfirmed); }
                } else {
                    if node.state == NodeState::Absent { return Err(DispatchUnconfirmed); }
                    let mut control = self.control.lock().map_err(|_| DispatchUnconfirmed)?;
                    control.confirmed_joint_release(r.receipt.memory, r.receipt.data, absence.reservation_release)
                        .map_err(|_| DispatchUnconfirmed)?;
                    r.released = Some(absence);
                }
            } else if a.local != Some(node.participant) {
                return Err(DispatchUnconfirmed);
            }
        }
        Ok(event)
    }
    fn observation(&mut self, b: Binding, view: &View)
        -> Result<Option<Observation>, DispatchUnconfirmed> {
        self.service.observation(b, view)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rpc_supervisor::{DataGrant, Fence, RunId};
    #[test]
    fn release_requires_exact_generation_grant_and_positive_evidence() {
        let p = Participant {
            fence: Fence { run: RunId { incarnation: 1, job: 2 }, node: 3, peer_epoch: 4, generation: 5 },
            reservation: [6; 32], expires_at: 20,
            data: Some(DataGrant { link: 7, route_evidence: [8; 32], grant: [9; 32], isolation_review: [10; 32] }),
        };
        let a = Absence { fence: p.fence, reservation: p.reservation, data: p.data,
            process_absence: [11; 32], data_closed: Some([12; 32]), reservation_release: [13; 32] };
        assert!(matches_absence(p, a));
        assert!(!matches_absence(p, Absence { fence: Fence { generation: 6, ..a.fence }, ..a }));
        assert!(!matches_absence(p, Absence { data_closed: None, ..a }));
        assert!(!matches_absence(p, Absence { reservation_release: [0; 32], ..a }));
        assert!(!matches_absence(p, Absence { data: None, ..a }));
    }
}
