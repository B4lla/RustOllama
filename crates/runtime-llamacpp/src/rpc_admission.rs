//! Host-side admission bridge. Inputs must come from a trusted inventory and
//! reservation authority. This module checks binding, not authentication.
use crate::distributed::{Device, DeviceReceipt, Digest, LinkReceipt, Node, Placement, Workload};
use crate::placement_search::{
    self, Budget, Candidate, DeviceCost, MAX_DEVICES, Policy, Pool, RemoteOverhead, RouteCost,
    SelectionMode,
};
use crate::rpc_supervisor::{self, Participant, RunId, Spec};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Identity,
    Route,
    Reservation,
    LocalOnly,
    Selection(placement_search::SelectionError),
    Supervisor(rpc_supervisor::Error),
}

/// Current authenticated session identity as reported by the host authority.
/// Numeric IDs alone are not authentication or a certificate verifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Peer {
    pub node: Node,
    pub epoch: u64,
    pub observed_at: u64,
    pub evidence: Digest,
}

pub struct Inputs<'a> {
    pub workload: Workload,
    pub devices: &'a [DeviceCost],
    pub budgets: &'a [Budget],
    pub routes: &'a [RouteCost],
    pub overhead: &'a [RemoteOverhead],
    pub peers: &'a [Peer],
    pub links: &'a [LinkReceipt],
    pub policy: Policy,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "rpc-journal", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "rpc-journal", serde(deny_unknown_fields))]
pub struct NodeAllocation {
    pub node: Node,
    pub peer_epoch: u64,
    pub peer_evidence: Digest,
    pub pools: Vec<(Pool, u64)>,
}

/// A receipt supplied by the actual reservation authority. It is not created
/// by the planner. Its allocation and review must match this exact attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReservationReceipt {
    pub participant: Participant,
    pub review: Digest,
    pub peer_evidence: Digest,
    pub pools: Vec<(Pool, u64)>,
}

#[derive(Debug, Clone)]
pub struct ReviewedPlan {
    id: RunId,
    workload: Workload,
    candidate: Candidate,
    expected: Placement,
    allocations: Vec<NodeAllocation>,
    planned_at: u64,
    valid_until: u64,
    max_age: u64,
}

fn nonzero(digest: Digest) -> bool {
    digest != [0; 32]
}

/// Re-read the active sessions and reviewed routes while admitting the run.
/// The caller serializes this check with the authority's reservation/revocation
/// transaction; a disconnected or revoked peer must not appear in this snapshot.
pub struct ActiveSnapshot<'a> {
    pub peers: &'a [Peer],
    pub links: &'a [LinkReceipt],
}

impl ReviewedPlan {
    pub fn id(&self) -> RunId {
        self.id
    }

    pub fn workload(&self) -> Workload {
        self.workload
    }

    pub fn candidate(&self) -> &Candidate {
        &self.candidate
    }

    pub fn expected(&self) -> &Placement {
        &self.expected
    }

    pub fn allocations(&self) -> &[NodeAllocation] {
        &self.allocations
    }

    pub fn is_local(&self) -> bool {
        self.allocations.len() == 1
    }

    pub fn review(&self) -> Digest {
        self.expected.evidence
    }

    /// Build a distributed supervisor spec only when the exact planned pools,
    /// peer sessions, route grants and run fences are covered. No local
    /// placement is sent through the distributed supervisor.
    pub fn admit(
        &self,
        receipts: &[ReservationReceipt],
        active: ActiveSnapshot<'_>,
        policy: rpc_supervisor::Policy,
        now: u64,
    ) -> Result<Spec, Error> {
        if self.is_local() {
            return Err(Error::LocalOnly);
        }
        if now < self.planned_at || now > self.valid_until {
            return Err(Error::Identity);
        }
        if active.peers.len() > MAX_DEVICES || active.links.len() > MAX_DEVICES {
            return Err(Error::Invalid);
        }
        let mut current = BTreeMap::new();
        for peer in active.peers {
            if current.insert(peer.node, peer).is_some() {
                return Err(Error::Identity);
            }
        }
        for allocation in &self.allocations {
            let peer = current.get(&allocation.node).ok_or(Error::Identity)?;
            if peer.epoch != allocation.peer_epoch
                || peer.evidence != allocation.peer_evidence
                || peer.observed_at < self.planned_at
                || now
                    .checked_sub(peer.observed_at)
                    .is_none_or(|age| age > self.max_age)
            {
                return Err(Error::Identity);
            }
        }
        let mut current_links = BTreeMap::new();
        let mut link_ids = BTreeSet::new();
        for link in active.links {
            if !link_ids.insert(link.id) || current_links.insert(link.remote, link).is_some() {
                return Err(Error::Route);
            }
        }
        for link in &self.expected.links {
            if current_links.get(&link.remote).copied() != Some(link) {
                return Err(Error::Route);
            }
        }
        if receipts.len() != self.allocations.len() {
            return Err(Error::Reservation);
        }
        let mut participants = Vec::with_capacity(receipts.len());
        let mut seen = BTreeSet::new();
        for receipt in receipts {
            let participant = receipt.participant;
            let fence = participant.fence;
            let allocation = self
                .allocations
                .iter()
                .find(|a| a.node == fence.node)
                .ok_or(Error::Reservation)?;
            if receipt.pools.len() != allocation.pools.len() {
                return Err(Error::Reservation);
            }
            let pools: BTreeMap<_, _> = receipt.pools.iter().copied().collect();
            let expected: BTreeMap<_, _> = allocation.pools.iter().copied().collect();
            if fence.run != self.id
                || fence.peer_epoch != allocation.peer_epoch
                || receipt.peer_evidence != allocation.peer_evidence
                || receipt.review != self.review()
                || pools.len() != receipt.pools.len()
                || pools != expected
                || !seen.insert(fence.node)
            {
                return Err(Error::Reservation);
            }
            participants.push(participant);
        }
        participants.sort_by_key(|p| p.fence.node);
        let spec = Spec {
            id: self.id,
            workload: self.workload,
            expected: self.expected.clone(),
            participants,
            policy,
        };
        spec.validate(now).map_err(Error::Supervisor)?;
        Ok(spec)
    }
}

/// Review against a fresh host snapshot. The review digest identifies external
/// review evidence; it is not generated or authenticated by this module.
/// Retain the returned plan privately until the authority confirms reservations.
pub fn review(
    inputs: Inputs<'_>,
    id: RunId,
    allowed: &[Device],
    mode: SelectionMode<'_>,
    review_evidence: Digest,
) -> Result<ReviewedPlan, Error> {
    let p = inputs.policy;
    if id.incarnation == 0
        || id.job == 0
        || !nonzero(review_evidence)
        || inputs.peers.len() > MAX_DEVICES
        || inputs.links.len() > MAX_DEVICES
    {
        return Err(Error::Invalid);
    }
    let candidate = placement_search::select(
        inputs.workload,
        inputs.devices,
        inputs.budgets,
        inputs.routes,
        inputs.overhead,
        p,
        allowed,
        mode,
    )
    .map_err(Error::Selection)?;
    let mut peers = BTreeMap::new();
    for peer in inputs.peers {
        if peer.node == 0 || peers.insert(peer.node, peer).is_some() {
            return Err(Error::Identity);
        }
    }
    let mut links = BTreeMap::new();
    let mut link_ids = BTreeSet::new();
    for link in inputs.links {
        if link.id == 0 || !link_ids.insert(link.id) || links.insert(link.remote, link).is_some() {
            return Err(Error::Route);
        }
    }
    let mut valid_until = u64::MAX;
    let mut bound = |at: u64| -> Result<(), Error> {
        if at == 0 || p.now.checked_sub(at).is_none_or(|age| age > p.max_age) {
            return Err(Error::Identity);
        }
        valid_until = valid_until.min(at.saturating_add(p.max_age));
        Ok(())
    };
    let mut devices = Vec::with_capacity(candidate.ranges.len());
    let mut nodes = BTreeMap::new();
    for range in &candidate.ranges {
        let device = inputs
            .devices
            .iter()
            .find(|d| d.id == range.device)
            .ok_or(Error::Identity)?;
        let peer = peers.get(&device.node).ok_or(Error::Identity)?;
        if peer.epoch == 0 || !nonzero(peer.evidence) {
            return Err(Error::Identity);
        }
        bound(peer.observed_at)?;
        bound(device.observed_at)?;
        nodes.entry(device.node).or_insert_with(|| NodeAllocation {
            node: device.node,
            peer_epoch: peer.epoch,
            peer_evidence: peer.evidence,
            pools: Vec::new(),
        });
        devices.push(DeviceReceipt {
            id: device.id,
            node: device.node,
            backend: device.backend,
            runtime_revision: inputs.workload.runtime_revision,
            protocol_revision: inputs.workload.protocol_revision,
            build_evidence: device.build_evidence,
        });
    }
    for &(pool, bytes) in &candidate.pools {
        let budget = inputs
            .budgets
            .iter()
            .find(|b| b.pool == pool)
            .ok_or(Error::Reservation)?;
        bound(budget.observed_at)?;
        nodes
            .get_mut(&budget.node)
            .ok_or(Error::Reservation)?
            .pools
            .push((pool, bytes));
    }
    let mut used_links = Vec::new();
    for &node in nodes.keys().filter(|&&node| node != p.coordinator) {
        let route = inputs
            .routes
            .iter()
            .find(|r| r.remote == node)
            .ok_or(Error::Route)?;
        let link = links.get(&node).ok_or(Error::Route)?;
        if route.evidence != link.route_evidence {
            return Err(Error::Route);
        }
        bound(route.observed_at)?;
        used_links.push(**link);
    }
    let expected = Placement {
        coordinator: p.coordinator,
        devices,
        ranges: candidate.ranges.clone(),
        links: used_links,
        evidence: review_evidence,
    };
    Ok(ReviewedPlan {
        id,
        workload: inputs.workload,
        candidate,
        expected,
        allocations: nodes.into_values().collect(),
        planned_at: p.now,
        valid_until,
        max_age: p.max_age,
    })
}
