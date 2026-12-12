//! Local Linux lifecycle wrapper for the existing F19/F20 NodePhysical.
//! Launch and stop are real kernel-backed local operations; the remote
//! transport, authorization, readiness/placement and reservation authority
//! remain the trusted backend. No duplicated accounting or fake telemetry.
use super::*;
use crate::rpc_store::f24::linux_cgroup::{
    Root, LocalAbsence, launcher::{Launcher, Review, ram, quality, telemetry::Sample},
};
use std::{path::PathBuf, process::Child};

pub mod model_io;
use model_io::{IoState, InferenceRequest, Operation};
use crate::{inference_probe::Endpoint,
    rpc_store::f24::linux_cgroup::launcher::endpoint::{ReadyEvidence, InferenceEvidence}};

/// Only the trusted host may implement this interface. The supplied review
/// fixes the runtime, helper, setpriv, arguments and unprivileged identity.
/// No launch from a model, IPC command or remote claim.
pub trait Backend: NodeService {
    fn reviewed_local_launch(&mut self, b: Binding, pending: &PendingRun<'_>) -> Option<Review>;
    /// Return the sealed model pin preverified outside scheduler locks.
    /// No hashing multi-GB files inside acquisition or telemetry.
    fn reviewed_local_model(&mut self, _b: Binding, _pending: &PendingRun<'_>)
        -> Option<crate::rpc_store::f24::linux_cgroup::launcher::model::VerifiedModel> { None }
    fn permit_local_start(&mut self, b: Binding, p: Participant) -> bool;
    /// Register the actual child for monitoring. PID is NOT readiness or
    /// absence evidence. Backend must not spawn another process here.
    fn local_spawned(&mut self, b: Binding, p: Participant, pid: u32) -> bool;
    /// Authenticate model/runtime readiness independently of kernel process
    /// identity. Sample is local evidence, not proof of serving requests.
    /// Implementations must not substitute a remote self-assertion.
    fn verify_local_ready(&mut self, _b: Binding, _ready: &crate::rpc_supervisor::Ready,
        _sample: &Sample) -> bool { false }
    /// Receive actual cgroup metrics associated with the exact owned process.
    /// Default deny: no heartbeat from unimplemented telemetry authority.
    fn accept_local_sample(&mut self, _b: Binding, _sample: &Sample) -> bool { false }
    /// Supply the already reviewed local endpoint and key. No URL or
    /// request from IPC/model output. Default deny until real authority exists.
    fn local_endpoint(&mut self, _b: Binding, _p: Participant) -> Option<Arc<Endpoint>> { None }
    fn authorize_model_io(&mut self, _b: Binding, _view: &View, _op: Operation) -> bool { false }
    fn accept_model_probe(&mut self, _b: Binding, _proof: &ReadyEvidence) -> bool { false }
    /// Resolve exact canonical workload, not an arbitrary prompt supplied
    /// by the caller of the orchestration handle.
    fn local_inference_request(&mut self, _b: Binding, _view: &View) -> Option<InferenceRequest> { None }
    fn accept_inference(&mut self, _b: Binding, _proof: &InferenceEvidence, _output: &str) -> bool { false }
    /// Explicit exact-output lab corpus, independently approved before any
    /// physical acquisition. Default deny. No candidate-derived answer hash.
    fn reviewed_quality(&mut self, _m: Manifest, _step: Step) -> Option<quality::Review> { None }
    fn accept_quality(&mut self, _b: Binding, _quality: Quality) -> bool { false }
    /// Physical local reservation authority (not F21 Ledger release).
    /// Must be idempotent and authenticate the exact kernel-backed proof.
    fn release_local(&mut self, b: Binding, proof: &LocalAbsence) -> Option<Digest>;
}

struct Attempt {
    binding: Binding,
    launcher: Launcher,
    child: Option<Child>,
    sample: Option<Sample>,
    model_io: IoState,
    quality_review: quality::Review,
    quality: Option<quality::Accepted>,
    deferred_ready: Option<crate::rpc_supervisor::Ready>,
    stopping: bool,
    absence: Option<Absence>,
    terminal: bool,
}

pub struct LocalService<S> {
    root: PathBuf,
    backend: S,
    reviewed_quality: Option<(Binding, quality::Review)>,
    active: Option<Attempt>,
}
impl<S: Backend> LocalService<S> {
    /// Explicit operator configuration; root must be a dedicated subtree.
    /// No default path, directory creation, elevation or background service.
    pub fn new(root: PathBuf, backend: S) -> Self {
        Self { root, backend, reviewed_quality: None, active: None }
    }

    fn local_stop(&mut self, b: Binding, intent: Intent) -> Result<(), DispatchUnconfirmed> {
        let a = self.active.as_mut().ok_or(DispatchUnconfirmed)?;
        if a.binding != b { return Err(DispatchUnconfirmed); }
        let p = a.launcher.participant();
        if !matches!(intent, Intent::Stop { fence, reservation, data }
            if fence == p.fence && reservation == p.reservation && data == p.data) {
            return Err(DispatchUnconfirmed);
        }
        a.stopping = true;
        a.model_io.cancel();
        a.deferred_ready = None;
        if a.absence.is_some() { return Ok(()); }
        let Some(proof) = a.launcher.stop().map_err(|_| DispatchUnconfirmed)? else {
            return Ok(());
        };
        // Reap the directly owned helper as well. A delayed pre-entry child
        // is fenced and cannot exec, but its process handle remains owned.
        if let Some(child) = &mut a.child {
            if child.try_wait().map_err(|_| DispatchUnconfirmed)?.is_none() {
                return Ok(());
            }
        }
        a.child = None;
        let release = self.backend.release_local(b, &proof)
            .filter(|d| *d != [0; 32]).ok_or(DispatchUnconfirmed)?;
        a.absence = Some(Absence {
            fence: p.fence, reservation: p.reservation, data: None,
            process_absence: proof.digest(), data_closed: None, reservation_release: release,
        });
        Ok(())
    }
}
fn defer_ready(slot: &mut Option<crate::rpc_supervisor::Ready>, p: Participant,
    ready: crate::rpc_supervisor::Ready) -> bool {
    if ready.fence != p.fence || ready.reservation != p.reservation
        || ready.data.is_some() || ready.data_ready_evidence.is_some()
        || ready.runtime_revision == [0; 32] || ready.protocol_revision == [0; 32]
    {
        return false;
    }
    match slot {
        Some(previous) => *previous == ready,
        None => { *slot = Some(ready); true }
    }
}

impl<S: Backend> Authority for LocalService<S> {
    fn verify(&mut self, m: Manifest, r: &RunReceipt, o: &Observation) -> bool {
        self.backend.verify(m, r, o)
    }
}
impl<S: Backend> HostAuthority for LocalService<S> {
    fn authorize(&mut self, m: Manifest, b: Binding, spec: &Spec) -> bool {
        self.active.as_ref().is_some_and(|a| a.binding == b && !a.stopping
            && spec.expected.coordinator == a.launcher.participant().fence.node
            && spec.participants.contains(&a.launcher.participant()))
            && self.backend.authorize(m, b, spec)
    }
    fn live(&mut self, m: Manifest, b: Binding, view: &View) -> bool {
        self.active.as_ref().is_some_and(|a| a.binding == b && view.id == b.run)
            && self.backend.live(m, b, view)
    }
    fn verify_terminal(&mut self, m: Manifest, b: Binding, view: &View,
        r: &RunReceipt, q: Quality, o: &Observation) -> bool {
        let Some(a) = self.active.as_mut() else { return false; };
        if a.binding != b || view.id != b.run || view.phase != Phase::Terminal
            || a.child.is_some() || !a.absence.is_some_and(|absence|
                view.nodes.iter().any(|n| n.participant == a.launcher.participant()
                    && n.state == NodeState::Absent && n.absence == Some(absence)))
        { return false; }
        if !a.quality.is_some_and(|proof| proof.matches_completion(b, r, q)
            && o.quality_evidence == proof.quality().evidence && o.quality_passed)
            || !self.backend.verify_terminal(m, b, view, r, q, o) { return false; }
        a.terminal = true;
        true
    }
}
impl<S: Backend> NodeService for LocalService<S> {
    fn clock(&mut self) -> u64 { self.backend.clock() }
    fn plan(&mut self, m: Manifest, step: Step, reservation: Digest) -> Result<Reviewed, StartError> {
        if self.active.as_ref().is_some_and(|a| !a.terminal) {
            return Err(StartError::Unknown);
        }
        self.reviewed_quality = None;
        let reviewed = self.backend.plan(m, step, reservation)?;
        let quality = self.backend.reviewed_quality(m, step).ok_or(StartError::NoEffect)?;
        if !quality.matches(m, step, reviewed.policy.quality_policy) {
            return Err(StartError::NoEffect);
        }
        // This lab service only enforces host RAM for CPU placements. GPU
        // and shared accelerator pools need a separate physical authority.
        if !ram::cpu_only(&reviewed.plan) { return Err(StartError::NoEffect); }
        // Read-only preflight; root privileges are never acquired here.
        Root::open(&self.root).map_err(|_| StartError::NoEffect)?;
        self.active = None;
        self.reviewed_quality = Some((reviewed.binding, quality));
        Ok(reviewed)
    }
    fn authorize_acquisition(&mut self, m: Manifest, b: Binding, plan: &ReviewedPlan,
        allocation: &ActiveAllocation<'_>) -> bool {
        self.active.is_none() && self.reviewed_quality.as_ref().is_some_and(|(binding, q)|
            *binding == b && q.matches(m, b.ticket.step, m.quality_corpus))
            && ram::approved_budget(plan, allocation).is_ok()
            && self.backend.authorize_acquisition(m, b, plan, allocation)
    }
    fn acquire_local(&mut self, b: Binding, pending: &PendingRun<'_>,
        allocation: &ActiveAllocation<'_>) -> Result<(Peer, ReservationReceipt), DispatchUnconfirmed> {
        if self.active.is_some() || pending.reviewed_plan().id() != b.run {
            return Err(DispatchUnconfirmed);
        }
        ram::approved_budget(pending.reviewed_plan(), allocation)
            .map_err(|_| DispatchUnconfirmed)?;
        let (binding, quality_review) = self.reviewed_quality.take().ok_or(DispatchUnconfirmed)?;
        if binding != b { return Err(DispatchUnconfirmed); }
        let review = self.backend.reviewed_local_launch(b, pending).ok_or(DispatchUnconfirmed)?;
        review.check().map_err(|_| DispatchUnconfirmed)?;
        let model = self.backend.reviewed_local_model(b, pending).ok_or(DispatchUnconfirmed)?;
        if model.digest() != pending.reviewed_plan().workload().model {
            return Err(DispatchUnconfirmed);
        }
        let root = Root::open(&self.root).map_err(|_| DispatchUnconfirmed)?;
        let (peer, receipt) = self.backend.acquire_local(b, pending, allocation)?;
        let p = receipt.participant;
        if p.fence.run != b.run || p.fence.node != pending.reviewed_plan().expected().coordinator
            || p.fence.node != peer.node || p.data.is_some() {
            return Err(DispatchUnconfirmed);
        }
        let target = pending.prepare_local_cgroup(&root, p).map_err(|_| DispatchUnconfirmed)?;
        let launcher = Launcher::prepare_reviewed_cpu(target, root, review, pending, allocation, model, quality_review.clone())
            .map_err(|_| DispatchUnconfirmed)?;
        self.active = Some(Attempt { binding: b, launcher, child: None, sample: None, model_io: IoState::default(), quality_review, quality: None, deferred_ready: None, stopping: false,
            absence: None, terminal: false });
        Ok((peer, receipt))
    }
    fn remember_lease(&mut self, b: Binding, m: MemoryLease, d: Option<DataLease>)
        -> Result<(), DispatchUnconfirmed> {
        self.backend.remember_lease(b, m, d)
    }
    fn acquire_remote(&mut self, b: Binding, pending: &PendingRun<'_>, m: MemoryLease, d: DataLease)
        -> Result<RemoteEffects, DispatchUnconfirmed> {
        self.backend.acquire_remote(b, pending, m, d)
    }
    fn active_links(&mut self, b: Binding) -> Result<Vec<LinkReceipt>, DispatchUnconfirmed> {
        self.backend.active_links(b)
    }
    fn dispatch(&mut self, b: Binding, intent: Intent) -> Result<(), DispatchUnconfirmed> {
        let a = self.active.as_mut().ok_or(DispatchUnconfirmed)?;
        if a.binding != b { return Err(DispatchUnconfirmed); }
        let p = a.launcher.participant();
        match intent {
            Intent::Start { participant, .. } if participant.fence.node == p.fence.node => {
                if participant != p || a.stopping || a.child.is_some()
                    || self.backend.clock() >= b.deadline
                    || !self.backend.permit_local_start(b, p) {
                    return Err(DispatchUnconfirmed);
                }
                let child = a.launcher.start(intent).map_err(|_| DispatchUnconfirmed)?;
                let pid = child.id();
                // Own handle before any callback that can reject launch.
                a.child = Some(child);
                if !self.backend.local_spawned(b, p, pid) { return Err(DispatchUnconfirmed); }
                Ok(())
            }
            Intent::Stop { fence, .. } if fence.node == p.fence.node => self.local_stop(b, intent),
            _ => self.backend.dispatch(b, intent),
        }
    }
    fn next_event(&mut self, _: Binding) -> Result<Option<HostEvent>, DispatchUnconfirmed> {
        // A View is required to suppress already journaled local proof.
        Err(DispatchUnconfirmed)
    }
    fn next_event_for(&mut self, b: Binding, view: &View)
        -> Result<Option<HostEvent>, DispatchUnconfirmed> {
        let a = self.active.as_mut().ok_or(DispatchUnconfirmed)?;
        if a.binding != b || view.id != b.run { return Err(DispatchUnconfirmed); }
        let p = a.launcher.participant();
        let n = view.nodes.iter().find(|n| n.participant == p).ok_or(DispatchUnconfirmed)?;
        if let Some(absence) = a.absence {
            if n.state != NodeState::Absent {
                return Ok(Some(HostEvent::Lifecycle(Event::Absent(absence))));
            }
            if n.absence != Some(absence) { return Err(DispatchUnconfirmed); }
        }
        if !a.stopping && matches!(n.state, NodeState::Starting | NodeState::Ready)
            && !matches!(view.phase, Phase::Stopping | Phase::Terminal) {
            if let Some(child) = &mut a.child {
                if child.try_wait().map_err(|_| DispatchUnconfirmed)?.is_some() {
                    // Unexpected exit triggers cleanup; never infer tree absence.
                    a.child = None;
                    return Ok(Some(HostEvent::Lifecycle(Event::LaunchFailed(p.fence))));
                }
            }
        }
        if !a.stopping && a.model_io.abandoned() {
            return Err(DispatchUnconfirmed);
        }
        let stopping = a.stopping || matches!(view.phase, Phase::Stopping | Phase::Terminal);
        if stopping {
            a.model_io.cancel();
            a.deferred_ready = None;
            // Do not let stale Ready/Heartbeat/Completion events obstruct
            // stop-only reconciliation. Only positive absence may progress.
            return match self.backend.next_event_for(b, view)? {
                Some(HostEvent::Lifecycle(Event::Absent(x))) if x.fence.node == p.fence.node =>
                    Err(DispatchUnconfirmed),
                Some(event @ HostEvent::Lifecycle(Event::Absent(_))) => Ok(Some(event)),
                _ => Ok(None),
            };
        }
        let event = if a.model_io.ready() && a.deferred_ready.is_some() {
            a.deferred_ready.take().map(|ready| HostEvent::Lifecycle(Event::Ready(ready)))
        } else {
            self.backend.next_event_for(b, view)?
        };
        // One exact local Ready may arrive before the asynchronous probe.
        // Retain it without advancing the journal; keep polling other events.
        // A conflicting claim is never silently overwritten.
        if let Some(HostEvent::Lifecycle(Event::Ready(ready))) = &event {
            if ready.fence.node == p.fence.node && !a.model_io.ready() {
                if n.state != NodeState::Starting || view.phase != Phase::StartingCoordinator
                    || !defer_ready(&mut a.deferred_ready, p, *ready) {
                    return Err(DispatchUnconfirmed);
                }
                return Ok(None);
            }
        }
        // Completion cannot bypass the explicitly authorized inference path.
        if let Some(HostEvent::Completion { receipt, quality }) = &event {
            if !a.model_io.measured() || !a.quality.is_some_and(|q|
                q.matches_completion(b, receipt, *quality)) {
                return Err(DispatchUnconfirmed);
            }
        }
        // Backend is not allowed to bypass local kernel proof with a generic
        // absence. Ready, telemetry, placement and quality remain independent.
        if matches!(&event, Some(HostEvent::Lifecycle(Event::Absent(x))) if x.fence.node == p.fence.node) {
            return Err(DispatchUnconfirmed);
        }
        // Never translate PID existence into readiness or heartbeats. Require
        // a fresh kernel sample in the owned child, then independent backend
        // acceptance. Replace only process identity in Ready; preserve the
        // authenticated workload/protocol evidence and supervisor checks.
        let local_ready = matches!(&event, Some(HostEvent::Lifecycle(Event::Ready(r)))
            if r.fence.node == p.fence.node);
        let local_pulse = matches!(&event, Some(HostEvent::Lifecycle(Event::Heartbeat(r)))
            if r.fence.node == p.fence.node);
        if local_ready || local_pulse {
            if a.stopping || !matches!(n.state, NodeState::Starting | NodeState::Ready) {
                return Err(DispatchUnconfirmed);
            }
            let child = a.child.as_mut().ok_or(DispatchUnconfirmed)?;
            let now = self.backend.clock();
            let sample = a.launcher.sample(child, now).map_err(|_| DispatchUnconfirmed)?
                .ok_or(DispatchUnconfirmed)?;
            if a.sample.as_ref().is_some_and(|previous| !sample.follows(previous))
                || !self.backend.accept_local_sample(b, &sample) {
                return Err(DispatchUnconfirmed);
            }
            match event {
                Some(HostEvent::Lifecycle(Event::Ready(mut ready))) => {
                if !a.model_io.verify_ready(&a.launcher, child, now, &sample)
                    || ready.fence != p.fence || ready.reservation != p.reservation
                    || ready.data.is_some() || ready.data_ready_evidence.is_some()
                    || !self.backend.verify_local_ready(b, &ready, &sample) {
                    return Err(DispatchUnconfirmed);
                }
                ready.process_evidence = sample.process_evidence();
                a.sample = Some(sample);
                return Ok(Some(HostEvent::Lifecycle(Event::Ready(ready))));
                }
                Some(HostEvent::Lifecycle(Event::Heartbeat(pulse))) => {
                if pulse.fence != p.fence || pulse.sequence <= n.sequence {
                    return Err(DispatchUnconfirmed);
                }
                a.sample = Some(sample);
                return Ok(Some(HostEvent::Lifecycle(Event::Heartbeat(pulse))));
                }
                _ => return Err(DispatchUnconfirmed),
            }
        }
        Ok(event)
    }
    fn verify_absence(&mut self, b: Binding, p: Participant, absence: Absence) -> bool {
        let Some(a) = self.active.as_ref() else { return false; };
        if a.binding != b { return false; }
        if p.fence.node == a.launcher.participant().fence.node
            && (p != a.launcher.participant() || a.absence != Some(absence)) {
            return false;
        }
        self.backend.verify_absence(b, p, absence)
    }
    fn observation(&mut self, b: Binding, view: &View) -> Result<Option<Observation>, DispatchUnconfirmed> {
        self.backend.observation(b, view)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rpc_supervisor::{Fence, Ready, RunId};
    #[test]
    fn early_ready_is_single_exact_claim_not_admission() {
        let p = Participant { fence: Fence { run: RunId { incarnation: 1, job: 2 },
            node: 1, peer_epoch: 2, generation: 3 }, reservation: [1;32],
            data: None, expires_at: 20 };
        let r = Ready { fence: p.fence, reservation: p.reservation, data: None,
            runtime_revision: [2;32], protocol_revision: [3;32],
            process_evidence: [4;32], data_ready_evidence: None };
        let mut slot = None;
        assert!(defer_ready(&mut slot,p,r));
        assert!(defer_ready(&mut slot,p,r));
        assert!(!defer_ready(&mut slot,p,Ready { process_evidence: [5;32], ..r }));
        assert!(!defer_ready(&mut slot,p,Ready { reservation: [6;32], ..r }));
        assert_eq!(slot, Some(r));
    }
}
