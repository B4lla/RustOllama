//! Host bridge from F19 cooperative RAM leases to F20 durable admission.
//! Only reviewed CPU/RAM workers are supported here. The host must authenticate
//! peers, allocate physical memory and enforce the separately approved transport.
use crate::{
    distributed::{Backend, Digest, LinkReceipt, Node},
    rpc_admission::{ActiveSnapshot, NodeAllocation, Peer, ReservationReceipt, ReviewedPlan},
    rpc_journal::{DispatchUnconfirmed, DriveReport, Event, Journal},
    rpc_store::{self, PendingRun},
    rpc_supervisor::{
        Absence, DataGrant, Fence, Intent, NodeState, Participant, Phase, Policy, View,
    },
};
use ai_node_agent::control::{
    self, Coordinator, DataLease, MemoryLease, MemoryRequest, Objective, Session,
};

#[derive(Debug)]
pub enum Error {
    Binding,
    Control(control::Error),
    Store(rpc_store::Error),
    Journal(crate::rpc_journal::Error),
}

impl From<control::Error> for Error {
    fn from(error: control::Error) -> Self {
        Self::Control(error)
    }
}

/// Host-reviewed mapping of a remote node to one physical RAM pool.
#[derive(Debug, Clone, Copy)]
pub struct RamBinding {
    pub node: Node,
    pub session: Session,
    pub pool: u64,
}

fn allocation(plan: &ReviewedPlan, binding: RamBinding) -> Result<&NodeAllocation, Error> {
    let placement = plan.expected();
    let allocation = plan
        .allocations()
        .iter()
        .find(|a| a.node == binding.node)
        .ok_or(Error::Binding)?;
    if binding.node == placement.coordinator
        || binding.session.peer != allocation.peer_evidence
        || binding.session.epoch != allocation.peer_epoch
        || allocation.pools.len() != 1
        || allocation.pools[0].0 != binding.pool
        || !placement
            .devices
            .iter()
            .filter(|device| device.node == binding.node)
            .all(|device| device.backend == Backend::Cpu)
    {
        return Err(Error::Binding);
    }
    Ok(allocation)
}

/// Obtain a cooperative lease only after the durable attempt marker exists.
/// A failed subsequent step does not release this lease automatically.
pub fn reserve_remote_ram(
    pending: &PendingRun<'_>,
    control: &mut Coordinator,
    binding: RamBinding,
    expires_at: u64,
) -> Result<MemoryLease, Error> {
    let plan = pending.reviewed_plan();
    let allocation = allocation(plan, binding)?;
    let id = plan.id();
    Ok(control.reserve_memory(
        binding.session,
        MemoryRequest {
            incarnation: id.incarnation,
            job: id.job,
            review: plan.review(),
            pool: binding.pool,
            bytes: allocation.pools[0].1,
            expires_at,
        },
    )?)
}

/// Host-supplied evidence from actual allocator and restricted transport.
/// Digests are not derived from cooperative lease IDs: those alone cannot
/// attest physical allocation or authenticated isolation.
#[derive(Debug, Clone, Copy)]
pub struct RemoteReceipt {
    pub binding: RamBinding,
    pub memory: MemoryLease,
    pub data: DataLease,
    pub physical_reservation: Digest,
    pub transport_grant: Digest,
    pub isolation_review: Digest,
}

fn receipt(
    plan: &ReviewedPlan,
    control: &Coordinator,
    remote: RemoteReceipt,
) -> Result<(Peer, ReservationReceipt), Error> {
    let allocation = allocation(plan, remote.binding)?;
    let id = plan.id();
    let memory = remote.memory;
    let data = remote.data;
    let link = plan
        .expected()
        .links
        .iter()
        .find(|link| link.remote == remote.binding.node)
        .ok_or(Error::Binding)?;
    if memory.session != remote.binding.session
        || data.session != memory.session
        || data.objective != Objective::Activations
        || data.route != link.id
        || memory.request.incarnation != id.incarnation
        || memory.request.job != id.job
        || memory.request.review != plan.review()
        || memory.request.pool != remote.binding.pool
        || memory.request.bytes != allocation.pools[0].1
        || remote.physical_reservation == [0; 32]
        || remote.transport_grant == [0; 32]
        || remote.isolation_review == [0; 32]
    {
        return Err(Error::Binding);
    }
    control.validate_memory(memory)?;
    control.validate_data(data)?;
    let peer = Peer {
        node: allocation.node,
        epoch: memory.session.epoch,
        observed_at: control.session_observed_at(memory.session)?,
        evidence: memory.session.peer,
    };
    let receipt = ReservationReceipt {
        participant: Participant {
            fence: Fence {
                run: id,
                node: allocation.node,
                peer_epoch: memory.session.epoch,
                generation: memory.generation,
            },
            reservation: remote.physical_reservation,
            expires_at: memory.request.expires_at.min(data.expires_at),
            data: Some(DataGrant {
                link: data.route,
                route_evidence: link.route_evidence,
                grant: remote.transport_grant,
                isolation_review: remote.isolation_review,
            }),
        },
        review: plan.review(),
        peer_evidence: peer.evidence,
        pools: allocation.pools.clone(),
    };
    Ok((peer, receipt))
}

/// Local allocation still comes from the host's local resource authority.
/// This consumes the pending marker and writes the journal before any Start.
pub fn admit(
    pending: PendingRun<'_>,
    control: &Coordinator,
    local_peer: Peer,
    local: ReservationReceipt,
    remotes: &[RemoteReceipt],
    active_links: &[LinkReceipt],
    policy: Policy,
) -> Result<Journal, Error> {
    let plan = pending.reviewed_plan();
    if local_peer.node != plan.expected().coordinator
        || local.participant.fence.node != local_peer.node
        || remotes.len() + 1 != plan.allocations().len()
        || remotes.len() >= crate::rpc_supervisor::MAX_NODES
    {
        return Err(Error::Binding);
    }
    let mut peers = vec![local_peer];
    let mut receipts = vec![local];
    for remote in remotes {
        let (peer, receipt) = receipt(plan, control, *remote)?;
        peers.push(peer);
        receipts.push(receipt);
    }
    pending
        .admit(
            &receipts,
            ActiveSnapshot {
                peers: &peers,
                links: active_links,
            },
            policy,
            control.now(),
        )
        .map_err(Error::Store)
}

/// Revalidate the exact admitted worker against live F19 state. On loss,
/// persist a stop transition before returning an error. The caller must
/// poll and dispatch Stop intents and obtain actual absence/release proof.
/// This is not a heartbeat renewal or automatic recovery/physical cleanup.
pub fn revalidate_remote(
    journal: &mut Journal,
    control: &Coordinator,
    remote: RemoteReceipt,
) -> Result<(), Error> {
    let view = journal.view().map_err(Error::Journal)?;
    let memory = remote.memory;
    let data = remote.data;
    let node = view
        .nodes
        .iter()
        .find(|node| node.participant.fence.node == remote.binding.node)
        .ok_or(Error::Binding)?;
    let participant = node.participant;
    let grant = participant.data.ok_or(Error::Binding)?;
    if node.state == NodeState::Absent
        || view.id.incarnation != memory.request.incarnation
        || view.id.job != memory.request.job
        || memory.session != remote.binding.session
        || data.session != memory.session
        || memory.request.pool != remote.binding.pool
        || participant.fence.peer_epoch != memory.session.epoch
        || participant.fence.generation != memory.generation
        || participant.reservation != remote.physical_reservation
        || grant.link != data.route
        || grant.grant != remote.transport_grant
        || grant.isolation_review != remote.isolation_review
        || data.objective != Objective::Activations
        || participant.expires_at != memory.request.expires_at.min(data.expires_at)
    {
        return Err(Error::Binding);
    }
    let live = control
        .validate_memory(memory)
        .and_then(|()| control.validate_data(data));
    if let Err(error) = live {
        let event = if control.health(memory.session.peer) == Some(control::Health::Revoked) {
            Event::Revoked(participant.fence)
        } else {
            Event::Disconnected(participant.fence)
        };
        journal
            .event(event, control.now())
            .map_err(Error::Journal)?;
        return Err(Error::Control(error));
    }
    Ok(())
}

/// Owns the exact remote lease bindings accepted at durable admission.
/// A trusted host must serialize F19 changes and dispatch against this handle.
/// No raw journal access, renewal, implicit release or replay of Starts.
pub struct ManagedRun {
    journal: Journal,
    remotes: Vec<RemoteReceipt>,
}

impl ManagedRun {
    pub fn begin(
        pending: PendingRun<'_>,
        control: &Coordinator,
        local_peer: Peer,
        local: ReservationReceipt,
        remotes: &[RemoteReceipt],
        active_links: &[LinkReceipt],
        policy: Policy,
    ) -> Result<Self, Error> {
        let journal = admit(
            pending,
            control,
            local_peer,
            local,
            remotes,
            active_links,
            policy,
        )?;
        Ok(Self {
            journal,
            remotes: remotes.to_vec(),
        })
    }

    pub fn view(&self) -> Result<View, Error> {
        self.journal.view().map_err(Error::Journal)
    }

    fn guard(&mut self, control: &Coordinator) -> Result<(), Error> {
        let view = self.view()?;
        if matches!(view.phase, Phase::Stopping | Phase::Terminal) {
            return Ok(());
        }
        for remote in &self.remotes {
            match revalidate_remote(&mut self.journal, control, *remote) {
                Ok(()) => {}
                // Loss already committed the stop transition.
                Err(Error::Control(_)) => return Ok(()),
                // A binding mismatch is not a valid live run either.
                Err(Error::Binding) => {
                    self.journal
                        .event(Event::Cancel, control.now())
                        .map_err(Error::Journal)?;
                    return Ok(());
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// Revalidate all remote leases before each batch. A stale remote
    /// prevents Starts for the entire run. Stop dispatch is still allowed
    /// when a peer is offline, and an unconfirmed Stop is never a release.
    pub fn drive(
        &mut self,
        control: &Coordinator,
        dispatch: impl FnMut(Intent) -> Result<(), DispatchUnconfirmed>,
    ) -> Result<DriveReport, Error> {
        self.guard(control)?;
        self.journal
            .drive(control.now(), dispatch)
            .map_err(Error::Journal)
    }

    /// Trusted physical/transport events only. Renew is intentionally
    /// unsupported until the F19 lease renewal is connected.
    pub fn event(&mut self, control: &Coordinator, event: Event<'_>) -> Result<(), Error> {
        if matches!(&event, Event::Renew(_))
            || matches!(&event, Event::Absent(a) if self.remotes.iter().any(|r| r.binding.node == a.fence.node))
        {
            return Err(Error::Binding);
        }
        self.guard(control)?;
        self.journal
            .event(event, control.now())
            .map_err(Error::Journal)
    }

    /// The host proves physical process absence, grant closure and returned
    /// allocation first. Clear the exact cooperative leases, then durably
    /// acknowledge the same participant. A failed write leaves admission
    /// blocked by the journal; retry only with the same trusted evidence.
    pub fn remote_absent(
        &mut self,
        control: &mut Coordinator,
        absence: Absence,
    ) -> Result<(), Error> {
        let view = self.view()?;
        if view.phase != Phase::Stopping {
            return Err(Error::Binding);
        }
        let remote = self
            .remotes
            .iter()
            .find(|remote| remote.binding.node == absence.fence.node)
            .ok_or(Error::Binding)?;
        let node = view
            .nodes
            .iter()
            .find(|node| node.participant.fence == absence.fence)
            .ok_or(Error::Binding)?;
        if node.state == NodeState::Absent {
            return if node.absence == Some(absence) {
                Ok(())
            } else {
                Err(Error::Binding)
            };
        }
        if node.participant.reservation != absence.reservation
            || node.participant.data != absence.data
            || absence.process_absence == [0; 32]
            || absence.data_closed.is_none_or(|value| value == [0; 32])
            || absence.reservation_release == [0; 32]
            || remote.memory.generation != absence.fence.generation
        {
            return Err(Error::Binding);
        }
        // Exact active/uncertain leases must be returned, not a new session's
        // resources. If either call fails, do not acknowledge journal absence.
        control.confirmed_stopped(remote.data)?;
        control.confirmed_memory_released(remote.memory, absence.reservation_release)?;
        self.journal
            .event(Event::Absent(absence), control.now())
            .map_err(Error::Journal)
    }
}
