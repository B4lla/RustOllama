//! F20/F20a joint-run coordinator. Commands are intents for an authorized host,
//! not RPC, process launch, reservation or security proof. No automatic replay.
use crate::distributed::{
    self, Cleanup, Digest, Limits, Link, Node, Outcome, Placement, RunReceipt, Workload,
};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_NODES: usize = 3;
pub const MAX_DEVICES: usize = 8;
pub const MAX_RANGES: usize = 1024;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Limit,
    Duplicate,
    Placement,
    Binding,
    Stale,
    Clock,
    State,
    Expired,
    Sequence,
    Evidence,
    Receipt(distributed::Error),
}
impl From<distributed::Error> for Error {
    fn from(e: distributed::Error) -> Self {
        Self::Receipt(e)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "rpc-journal", derive(serde::Serialize, serde::Deserialize))]
pub struct RunId {
    pub incarnation: u64,
    pub job: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "rpc-journal", derive(serde::Serialize, serde::Deserialize))]
pub struct Fence {
    pub run: RunId,
    pub node: Node,
    pub peer_epoch: u64,
    pub generation: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "rpc-journal", derive(serde::Serialize, serde::Deserialize))]
pub struct DataGrant {
    pub link: Link,
    pub route_evidence: Digest,
    pub grant: Digest,
    /// Host must actually enforce a separate authenticated restricted data plane.
    pub isolation_review: Digest,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "rpc-journal", derive(serde::Serialize, serde::Deserialize))]
pub struct Participant {
    pub fence: Fence,
    pub reservation: Digest,
    pub expires_at: u64,
    pub data: Option<DataGrant>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "rpc-journal", derive(serde::Serialize, serde::Deserialize))]
pub struct Policy {
    pub start_deadline: u64,
    pub run_deadline: u64,
    pub heartbeat_ttl: u64,
    pub placement_limits: Limits,
    pub quality_policy: Digest,
}
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "rpc-journal", derive(serde::Serialize, serde::Deserialize))]
pub struct Spec {
    pub id: RunId,
    pub workload: Workload,
    /// Reviewed requested topology, not an observation of runtime placement.
    pub expected: Placement,
    pub participants: Vec<Participant>,
    pub policy: Policy,
}
fn valid(d: Digest) -> bool {
    d != [0; 32]
}
impl Spec {
    pub fn validate(&self, now: u64) -> Result<(), Error> {
        let p = self.policy;
        if self.id.incarnation == 0
            || self.id.job == 0
            || p.start_deadline <= now
            || p.run_deadline <= p.start_deadline
            || p.heartbeat_ttl == 0
            || !valid(p.quality_policy)
        {
            return Err(Error::Invalid);
        }
        if self.participants.len() < 2
            || self.participants.len() > MAX_NODES
            || p.placement_limits.devices > MAX_DEVICES
            || p.placement_limits.ranges > MAX_RANGES
            || p.placement_limits.links > MAX_NODES - 1
        {
            return Err(Error::Limit);
        }
        let summary = self.expected.validate(self.workload, p.placement_limits)?;
        if !summary.contiguous_per_device || summary.nodes != self.participants.len() {
            return Err(Error::Placement);
        }
        let nodes: BTreeSet<_> = self.expected.devices.iter().map(|d| d.node).collect();
        let mut seen = BTreeSet::new();
        let mut reservations = BTreeSet::new();
        let mut grants = BTreeSet::new();
        for n in &self.participants {
            let f = n.fence;
            if f.run != self.id
                || f.peer_epoch == 0
                || f.generation == 0
                || !nodes.contains(&f.node)
                || !valid(n.reservation)
                || n.expires_at <= now
                || n.expires_at > p.run_deadline
            {
                return Err(Error::Binding);
            }
            if !seen.insert(f.node) || !reservations.insert(n.reservation) {
                return Err(Error::Duplicate);
            }
            if f.node == self.expected.coordinator {
                if n.data.is_some() {
                    return Err(Error::Binding);
                }
            } else {
                let g = n.data.ok_or(Error::Binding)?;
                let link = self
                    .expected
                    .links
                    .iter()
                    .find(|l| l.remote == f.node)
                    .ok_or(Error::Binding)?;
                if g.link != link.id
                    || g.route_evidence != link.route_evidence
                    || !valid(g.grant)
                    || !valid(g.isolation_review)
                {
                    return Err(Error::Binding);
                }
                if !grants.insert(g.grant) {
                    return Err(Error::Duplicate);
                }
            }
        }
        Ok(())
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "rpc-journal", derive(serde::Serialize, serde::Deserialize))]
pub enum Phase {
    Preparing,
    StartingWorkers,
    StartingCoordinator,
    VerifyingPlacement,
    Running,
    Stopping,
    Terminal,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "rpc-journal", derive(serde::Serialize, serde::Deserialize))]
pub enum NodeState {
    Reserved,
    Starting,
    Ready,
    Stopping,
    Uncertain,
    Absent,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "rpc-journal", derive(serde::Serialize, serde::Deserialize))]
pub enum End {
    Completed,
    Cancelled,
    Deadline,
    LeaseExpired,
    HeartbeatLost,
    Disconnected,
    Revoked,
    LaunchFailed,
    PlacementMismatch,
    Failed,
    RecoveredUnknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Worker,
    Coordinator,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Intent {
    Start {
        participant: Participant,
        role: Role,
    },
    /// The host must fence starts still in flight, stop the owned process tree
    /// and close the exact data grant. Repeated stop intent is idempotent.
    Stop {
        fence: Fence,
        reservation: Digest,
        data: Option<DataGrant>,
    },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ready {
    pub fence: Fence,
    pub reservation: Digest,
    pub data: Option<DataGrant>,
    pub runtime_revision: Digest,
    pub protocol_revision: Digest,
    pub process_evidence: Digest,
    pub data_ready_evidence: Option<Digest>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pulse {
    pub fence: Fence,
    pub sequence: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Renewal {
    pub fence: Fence,
    pub reservation: Digest,
    pub data: Option<DataGrant>,
    pub new_expiry: u64,
    pub evidence: Digest,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "rpc-journal", derive(serde::Serialize, serde::Deserialize))]
pub struct Absence {
    pub fence: Fence,
    pub reservation: Digest,
    pub data: Option<DataGrant>,
    /// Positive host observations of no process tree or pending launch, closed
    /// grant (if remote), and reservation returned. Timeout is insufficient.
    pub process_absence: Digest,
    pub data_closed: Option<Digest>,
    pub reservation_release: Digest,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Quality {
    pub policy: Digest,
    pub evidence: Digest,
    pub accepted: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "rpc-journal", derive(serde::Serialize, serde::Deserialize))]
pub struct NodeView {
    pub participant: Participant,
    pub state: NodeState,
    pub last_pulse: u64,
    pub sequence: u64,
    pub ready_evidence: Option<Digest>,
    pub absence: Option<Absence>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    pub id: RunId,
    pub phase: Phase,
    pub end: Option<End>,
    pub now: u64,
    pub nodes: Vec<NodeView>,
    pub placement_evidence: Option<Digest>,
    pub completion_evidence: Option<Digest>,
}
#[derive(Debug, Clone)]
#[cfg_attr(feature = "rpc-journal", derive(serde::Serialize, serde::Deserialize))]
pub struct Supervisor {
    spec: Spec,
    phase: Phase,
    end: Option<End>,
    now: u64,
    nodes: BTreeMap<Node, NodeView>,
    placement: Option<Placement>,
    completion: Option<Digest>,
}
/// Opaque coordinator state. The independent durable host adapter is behind
/// the rpc-journal feature; this state by itself does not authorize dispatch.
#[derive(Debug, Clone)]
#[cfg_attr(feature = "rpc-journal", derive(serde::Serialize, serde::Deserialize))]
pub struct Checkpoint {
    inner: Supervisor,
}
#[cfg(feature = "rpc-journal")]
impl Checkpoint {
    pub(crate) fn saved_now(&self) -> u64 {
        self.inner.now
    }
    pub(crate) fn saved_view(&self) -> View {
        self.inner.view()
    }
}
impl Supervisor {
    pub fn new(spec: Spec, now: u64) -> Result<Self, Error> {
        spec.validate(now)?;
        let nodes = spec
            .participants
            .iter()
            .map(|p| {
                (
                    p.fence.node,
                    NodeView {
                        participant: *p,
                        state: NodeState::Reserved,
                        last_pulse: now,
                        sequence: 0,
                        ready_evidence: None,
                        absence: None,
                    },
                )
            })
            .collect();
        Ok(Self {
            spec,
            phase: Phase::Preparing,
            end: None,
            now,
            nodes,
            placement: None,
            completion: None,
        })
    }
    pub fn view(&self) -> View {
        View {
            id: self.spec.id,
            phase: self.phase,
            end: self.end,
            now: self.now,
            nodes: self.nodes.values().cloned().collect(),
            placement_evidence: self.placement.as_ref().map(|p| p.evidence),
            completion_evidence: self.completion,
        }
    }
    /// Read-only execution heartbeat schedule from the exact live node.
    /// No new lease or heartbeat is granted by inspecting this window.
    #[cfg(feature = "rpc-journal")]
    pub(crate) fn execution_heartbeat_window(&self, participant: Participant) -> Result<(u64, u64), Error> {
        let n = self.node(participant.fence)?;
        if n.participant != participant || !matches!(n.state, NodeState::Starting | NodeState::Ready)
            || matches!(self.phase, Phase::Preparing | Phase::Stopping | Phase::Terminal)
        { return Err(Error::State); }
        let mut until = n.last_pulse.checked_add(self.spec.policy.heartbeat_ttl)
            .ok_or(Error::Clock)?.min(participant.expires_at).min(self.spec.policy.run_deadline);
        if self.phase != Phase::Running { until = until.min(self.spec.policy.start_deadline); }
        let due = n.last_pulse.checked_add(self.spec.policy.heartbeat_ttl / 2)
            .ok_or(Error::Clock)?.min(until.saturating_sub(1));
        Ok((due, until))
    }

    pub fn checkpoint(&self) -> Checkpoint {
        Checkpoint {
            inner: self.clone(),
        }
    }
    /// Do not resume a launch, run or generation after host restart. Every
    /// participant without positive release remains fenced for reconciliation.
    pub fn recover(checkpoint: Checkpoint, now: u64) -> Result<Self, Error> {
        let mut s = checkpoint.inner;
        if now < s.now {
            return Err(Error::Clock);
        }
        s.now = now;
        if s.phase != Phase::Terminal {
            s.end = Some(End::RecoveredUnknown);
            s.phase = Phase::Stopping;
            for n in s.nodes.values_mut() {
                if n.state != NodeState::Absent {
                    n.state = NodeState::Uncertain;
                }
            }
            s.maybe_terminal();
        }
        Ok(s)
    }
    fn node(&self, f: Fence) -> Result<&NodeView, Error> {
        let n = self.nodes.get(&f.node).ok_or(Error::Binding)?;
        if n.participant.fence != f {
            return Err(Error::Stale);
        }
        Ok(n)
    }
    fn node_mut(&mut self, f: Fence) -> Result<&mut NodeView, Error> {
        let n = self.nodes.get_mut(&f.node).ok_or(Error::Binding)?;
        if n.participant.fence != f {
            return Err(Error::Stale);
        }
        Ok(n)
    }
    pub(crate) fn advance(&mut self, now: u64) -> Result<(), Error> {
        if now < self.now {
            return Err(Error::Clock);
        }
        self.now = now;
        if matches!(self.phase, Phase::Stopping | Phase::Terminal) {
            return Ok(());
        }
        if now >= self.spec.policy.run_deadline
            || (self.phase != Phase::Running && now >= self.spec.policy.start_deadline)
        {
            self.abort(End::Deadline);
        } else if self.nodes.values().any(|n| now >= n.participant.expires_at) {
            self.abort(End::LeaseExpired);
        } else if self.nodes.values().any(|n| {
            matches!(n.state, NodeState::Starting | NodeState::Ready)
                && now - n.last_pulse >= self.spec.policy.heartbeat_ttl
        }) {
            self.abort(End::HeartbeatLost);
        }
        Ok(())
    }
    fn abort(&mut self, end: End) {
        if matches!(self.phase, Phase::Stopping | Phase::Terminal) {
            return;
        }
        self.end = Some(end);
        self.phase = Phase::Stopping;
        // Even a never-started participant needs reservation release evidence.
        for n in self.nodes.values_mut() {
            if n.state != NodeState::Absent && n.state != NodeState::Uncertain {
                n.state = NodeState::Stopping;
            }
        }
        self.maybe_terminal();
    }
    fn maybe_terminal(&mut self) {
        if self.phase == Phase::Stopping
            && self.nodes.values().all(|n| n.state == NodeState::Absent)
        {
            self.phase = Phase::Terminal;
        }
    }
    /// Start intents are issued once and only after all worker readiness.
    /// The host must checkpoint before dispatch; stop is repeatable and fenced.
    pub fn poll(&mut self, now: u64) -> Result<Vec<Intent>, Error> {
        self.advance(now)?;
        let mut intents = Vec::new();
        if self.phase == Phase::Preparing {
            for n in self
                .nodes
                .values_mut()
                .filter(|n| n.participant.fence.node != self.spec.expected.coordinator)
            {
                n.state = NodeState::Starting;
                n.last_pulse = now;
                intents.push(Intent::Start {
                    participant: n.participant,
                    role: Role::Worker,
                });
            }
            self.phase = Phase::StartingWorkers;
        } else if self.phase == Phase::StartingWorkers
            && self
                .nodes
                .values()
                .filter(|n| n.participant.fence.node != self.spec.expected.coordinator)
                .all(|n| n.state == NodeState::Ready)
        {
            let coordinator = self
                .nodes
                .get_mut(&self.spec.expected.coordinator)
                .ok_or(Error::Binding)?;
            coordinator.state = NodeState::Starting;
            coordinator.last_pulse = now;
            intents.push(Intent::Start {
                participant: coordinator.participant,
                role: Role::Coordinator,
            });
            self.phase = Phase::StartingCoordinator;
        } else if self.phase == Phase::Stopping {
            for n in self.nodes.values().filter(|n| n.state != NodeState::Absent) {
                intents.push(Intent::Stop {
                    fence: n.participant.fence,
                    reservation: n.participant.reservation,
                    data: n.participant.data,
                });
            }
        }
        Ok(intents)
    }
    pub fn ready(&mut self, r: Ready, now: u64) -> Result<(), Error> {
        self.advance(now)?;
        let n = self.node(r.fence)?;
        if n.state != NodeState::Starting
            || !matches!(
                self.phase,
                Phase::StartingWorkers | Phase::StartingCoordinator
            )
        {
            return Err(Error::State);
        }
        if n.participant.reservation != r.reservation
            || n.participant.data != r.data
            || r.runtime_revision != self.spec.workload.runtime_revision
            || r.protocol_revision != self.spec.workload.protocol_revision
            || !valid(r.process_evidence)
            || match (r.data, r.data_ready_evidence) {
                (Some(_), Some(d)) => !valid(d),
                (None, None) => false,
                _ => true,
            }
        {
            self.abort(End::LaunchFailed);
            return Err(Error::Evidence);
        }
        let coordinator = r.fence.node == self.spec.expected.coordinator;
        let n = self.node_mut(r.fence)?;
        n.state = NodeState::Ready;
        n.last_pulse = now;
        n.ready_evidence = Some(r.process_evidence);
        if coordinator {
            self.phase = Phase::VerifyingPlacement;
        }
        Ok(())
    }
    pub fn heartbeat(&mut self, p: Pulse, now: u64) -> Result<(), Error> {
        self.advance(now)?;
        let n = self.node_mut(p.fence)?;
        if !matches!(n.state, NodeState::Starting | NodeState::Ready) {
            return Err(Error::State);
        }
        if p.sequence == 0 || p.sequence <= n.sequence {
            return Err(Error::Sequence);
        }
        n.sequence = p.sequence;
        n.last_pulse = now;
        Ok(())
    }
    /// Same exact generation, reservation and data grant; no route migration.
    /// Old lease must still be valid. This does not renew host leases itself.
    pub fn renew(&mut self, r: Renewal, now: u64) -> Result<(), Error> {
        self.advance(now)?;
        let deadline = self.spec.policy.run_deadline;
        let n = self.node_mut(r.fence)?;
        if !matches!(
            n.state,
            NodeState::Reserved | NodeState::Starting | NodeState::Ready
        ) {
            return Err(Error::State);
        }
        if r.reservation != n.participant.reservation
            || r.data != n.participant.data
            || !valid(r.evidence)
        {
            return Err(Error::Binding);
        }
        if r.new_expiry <= n.participant.expires_at || r.new_expiry > deadline {
            return Err(Error::Expired);
        }
        n.participant.expires_at = r.new_expiry;
        Ok(())
    }
    /// All nodes ready is insufficient: require the actual placement separately.
    pub fn observe_placement(&mut self, observed: Placement, now: u64) -> Result<(), Error> {
        self.advance(now)?;
        if self.phase != Phase::VerifyingPlacement
            || self.nodes.values().any(|n| n.state != NodeState::Ready)
        {
            return Err(Error::State);
        }
        let valid_observed =
            observed.validate(self.spec.workload, self.spec.policy.placement_limits);
        let expected = &self.spec.expected;
        if !valid_observed.is_ok_and(|s| s.contiguous_per_device)
            || observed.coordinator != expected.coordinator
            || observed.devices != expected.devices
            || observed.ranges != expected.ranges
            || observed.links != expected.links
            || observed.evidence == expected.evidence
        {
            self.abort(End::PlacementMismatch);
            return Err(Error::Placement);
        }
        self.placement = Some(observed);
        self.phase = Phase::Running;
        Ok(())
    }
    /// A valid generation result begins cleanup; never declares terminal
    /// success or releases resources until all participant absence receipts.
    pub fn completed(
        &mut self,
        receipt: &RunReceipt,
        quality: Quality,
        now: u64,
    ) -> Result<(), Error> {
        self.advance(now)?;
        if self.phase != Phase::Running {
            return Err(Error::State);
        }
        let result = receipt.summarize(self.spec.policy.placement_limits);
        if receipt.id != self.spec.id.job
            || receipt.workload != self.spec.workload
            || self.placement.as_ref() != Some(&receipt.placement)
            || receipt.outcome != Outcome::Completed
            || receipt.cleanup != Cleanup::Unconfirmed
            || !quality.accepted
            || quality.policy != self.spec.policy.quality_policy
            || !valid(quality.evidence)
            || result.is_err()
        {
            self.abort(End::Failed);
            return Err(Error::Evidence);
        }
        self.completion = Some(receipt.evidence);
        self.abort(End::Completed);
        Ok(())
    }
    pub fn cancel(&mut self, now: u64) -> Result<(), Error> {
        self.advance(now)?;
        self.abort(End::Cancelled);
        Ok(())
    }
    pub fn launch_failed(&mut self, f: Fence, now: u64) -> Result<(), Error> {
        self.advance(now)?;
        if !matches!(self.node(f)?.state, NodeState::Starting | NodeState::Ready) {
            return Err(Error::State);
        }
        self.abort(End::LaunchFailed);
        Ok(())
    }
    pub fn lost(&mut self, f: Fence, now: u64) -> Result<(), Error> {
        self.advance(now)?;
        if self.node(f)?.state == NodeState::Absent {
            return Err(Error::State);
        }
        if self.phase == Phase::Terminal {
            return Err(Error::State);
        }
        self.abort(End::Disconnected);
        self.node_mut(f)?.state = NodeState::Uncertain;
        Ok(())
    }
    pub fn revoked(&mut self, f: Fence, now: u64) -> Result<(), Error> {
        self.advance(now)?;
        if self.node(f)?.state == NodeState::Absent || self.phase == Phase::Terminal {
            return Err(Error::State);
        }
        self.abort(End::Revoked);
        self.node_mut(f)?.state = NodeState::Uncertain;
        Ok(())
    }
    /// Positive, exactly bound release receipt; idempotent only for exact
    /// duplicate evidence. A disconnected peer remains fenced indefinitely.
    pub fn absent(&mut self, a: Absence, now: u64) -> Result<(), Error> {
        self.advance(now)?;
        let n = self.node(a.fence)?;
        if n.state == NodeState::Absent {
            return if n.absence == Some(a) {
                Ok(())
            } else {
                Err(Error::Evidence)
            };
        }
        if self.phase != Phase::Stopping
            || !matches!(n.state, NodeState::Stopping | NodeState::Uncertain)
        {
            return Err(Error::State);
        }
        if n.participant.reservation != a.reservation
            || n.participant.data != a.data
            || !valid(a.process_absence)
            || !valid(a.reservation_release)
            || match (a.data, a.data_closed) {
                (Some(_), Some(d)) => !valid(d),
                (None, None) => false,
                _ => true,
            }
        {
            return Err(Error::Evidence);
        }
        let n = self.node_mut(a.fence)?;
        n.state = NodeState::Absent;
        n.absence = Some(a);
        self.maybe_terminal();
        Ok(())
    }
}
