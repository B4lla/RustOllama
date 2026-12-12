//! Concrete admission-store host for F24 layer candidates, Unix only.
//! The existing F20 RunStore owns the pre-effect marker and journal; the
//! F21 allocation is borrowed, not duplicated. Actual OS/peer allocation,
//! authentication and process control remain the daemon's Physical service.
use super::{Binding, Host, HostAuthority, HostEvent, JointLayer, Observation, Prepared};
use crate::{
    distributed::{LinkReceipt, RunReceipt},
    rpc_admission::{ActiveSnapshot, NodeAllocation, Peer, ReservationReceipt, ReviewedPlan},
    rpc_journal::DispatchUnconfirmed,
    rpc_store::{PendingRun, RunStore},
    rpc_supervisor::{Intent, Policy, Quality, Spec, View},
};
use ai_performance::{
    experiments::campaign::{Manifest, adapter::{StartError, Ticket}, runner::Step},
    planning::ActiveAllocation,
    transport::Digest,
};
use std::collections::BTreeMap;

#[cfg(feature = "rpc-node-control")]
pub mod node;

pub struct Reviewed {
    pub binding: Binding,
    pub plan: ReviewedPlan,
    pub policy: Policy,
}
pub struct Acquired {
    pub receipts: Vec<ReservationReceipt>,
    pub peers: Vec<Peer>,
    pub links: Vec<LinkReceipt>,
}

/// Trusted physical service. plan is read-only. acquire may have effects
/// only after RunStore::prepare, against the borrowed existing F21 credits.
/// No second F21 reserve/release, no peer-provided authorization. After any
/// acquisition failure the store remains blocked for physical reconciliation.
pub trait Physical: HostAuthority {
    fn clock(&mut self) -> u64;
    fn plan(
        &mut self, manifest: Manifest, step: Step, reservation: Digest,
    ) -> Result<Reviewed, StartError>;
    /// Authenticate the exact review and live global F24/F21 grant before
    /// acquisition, both before and after the durable marker is written.
    fn authorize_acquisition(
        &mut self, manifest: Manifest, binding: Binding, plan: &ReviewedPlan,
        allocation: &ActiveAllocation<'_>,
    ) -> bool;
    fn acquire(
        &mut self, binding: Binding, pending: &PendingRun<'_>, allocation: &ActiveAllocation<'_>,
        policy: Policy,
    ) -> Result<Acquired, DispatchUnconfirmed>;
    fn dispatch(&mut self, binding: Binding, intent: Intent) -> Result<(), DispatchUnconfirmed>;
    fn next_event(&mut self, binding: Binding) -> Result<Option<HostEvent>, DispatchUnconfirmed>;
    fn next_event_for(&mut self, binding: Binding, _view: &View)
        -> Result<Option<HostEvent>, DispatchUnconfirmed> {
        self.next_event(binding)
    }
    fn observation(&mut self, binding: Binding, view: &View)
        -> Result<Option<Observation>, DispatchUnconfirmed>;
}

pub struct StoreHost<P> {
    store: RunStore,
    physical: P,
}
impl<P: Physical> StoreHost<P> {
    pub fn new(store: RunStore, physical: P) -> Self {
        Self { store, physical }
    }
}

impl<P: Physical, B: ai_performance::experiments::campaign::adapter::Adapter>
    super::Recovery<StoreHost<P>, B>
{
    /// Recover a candidate that failed after its durable reservation marker,
    /// before the outer trial received a ticket. The existing RunStore lock
    /// stays held. A live JointLayer must use drain instead.
    pub fn recover_unacknowledged(
        &self,
        key: &crate::rpc_store::f24::RecoveryKey,
        now: u64,
        host: &mut impl crate::rpc_store::f24::BoundRecoveryHost,
    ) -> Result<crate::rpc_recovery::Report, crate::rpc_recovery::Error> {
        let mut core = self.core.lock().map_err(|_| crate::rpc_recovery::Error::Binding)?;
        if !core.blocked || core.active.is_some() || core.manifest != key.manifest
            || core.unacknowledged != Some((key.step, key.reservation))
        {
            return Err(crate::rpc_recovery::Error::Binding);
        }
        // Do not clear the fence, even after positive recovery.
        crate::rpc_store::f24::recover_bound(&mut core.host.store, key, now, host)
    }
}

fn exact_allocation(allocation: &ActiveAllocation<'_>, nodes: &[NodeAllocation]) -> bool {
    let mut expected = BTreeMap::new();
    for n in nodes {
        for &(pool, bytes) in &n.pools {
            if bytes == 0 || expected.insert(pool, (n.node, bytes)).is_some() {
                return false;
            }
        }
    }
    let actual: BTreeMap<_, _> = allocation.pools()
        .map(|(node, pool, bytes)| (pool, (node, bytes))).collect();
    !expected.is_empty() && actual == expected
}

impl<P: Physical> super::super::Authority for StoreHost<P> {
    fn verify(&mut self, m: Manifest, receipt: &RunReceipt, observation: &Observation) -> bool {
        self.physical.verify(m, receipt, observation)
    }
}
impl<P: Physical> HostAuthority for StoreHost<P> {
    fn authorize(&mut self, m: Manifest, binding: Binding, spec: &Spec) -> bool {
        self.physical.authorize(m, binding, spec)
    }
    fn live(&mut self, m: Manifest, binding: Binding, view: &View) -> bool {
        self.physical.live(m, binding, view)
    }
    fn verify_terminal(
        &mut self, m: Manifest, binding: Binding, view: &View, receipt: &RunReceipt,
        quality: Quality, observation: &Observation,
    ) -> bool {
        self.physical.verify_terminal(m, binding, view, receipt, quality, observation)
    }
}

impl<P: Physical> Host for StoreHost<P> {
    fn clock(&mut self) -> u64 { self.physical.clock() }
    fn prepare(
        &mut self, _: Manifest, _: Step, _: Digest,
    ) -> Result<Prepared, StartError> {
        // The legacy start path has no live F21 reservation borrow.
        Err(StartError::NoEffect)
    }
    fn begin_reserved(
        &mut self,
        manifest: Manifest,
        step: Step,
        reservation: Digest,
        allocation: &ActiveAllocation<'_>,
        deadline: u64,
        accept: impl FnOnce(Ticket) -> bool,
    ) -> Result<JointLayer, StartError> {
        let reviewed = self.physical.plan(manifest, step, reservation)?;
        let b = reviewed.binding;
        let plan = reviewed.plan;
        let policy = reviewed.policy;
        let workload = plan.workload();
        let now = self.physical.clock();
        if !accept(b.ticket) || b.ticket.step != step || b.ticket.reservation != reservation
            || b.run != plan.id() || b.run.job != allocation.job()
            || plan.is_local() || workload.model != manifest.key.model
            || workload.runtime_revision != manifest.key.runtime
            || workload.configuration != step.work
            || policy.run_deadline > b.deadline || b.deadline > deadline || now >= b.deadline
            || !exact_allocation(allocation, plan.allocations())
            || !self.physical.authorize_acquisition(manifest, b, &plan, allocation)
        {
            return Err(StartError::NoEffect);
        }
        // The global F20 barrier is checked and the marker persisted before
        // physical acquisition. Any subsequent error is uncertain, not NoEffect.
        // Reject replay of an already recorded F24 reservation, even when
        // the earlier F20 run was fully released.
        let pending = self.store.prepare_f24(&plan, manifest, b)
            .map_err(|_| StartError::Unknown)?;
        if self.physical.clock() >= b.deadline
            || !self.physical.authorize_acquisition(manifest, b, pending.reviewed_plan(), allocation)
        {
            return Err(StartError::Unknown);
        }
        let acquired = self.physical.acquire(b, &pending, allocation, policy)
            .map_err(|_| StartError::Unknown)?;
        let now = self.physical.clock();
        let active = || ActiveSnapshot { peers: &acquired.peers, links: &acquired.links };
        let spec = plan.admit(&acquired.receipts, active(), policy, now)
            .map_err(|_| StartError::Unknown)?;
        JointLayer::validate(manifest, b, &spec, now).map_err(|_| StartError::Unknown)?;
        if !self.physical.authorize(manifest, b, &spec) {
            return Err(StartError::Unknown);
        }
        let journal = pending.admit(&acquired.receipts, active(), policy, now)
            .map_err(|_| StartError::Unknown)?;
        JointLayer::from_admitted(manifest, b, &spec, journal, now)
            .map_err(|_| StartError::Unknown)
    }
    fn dispatch(&mut self, b: Binding, intent: Intent) -> Result<(), DispatchUnconfirmed> {
        self.physical.dispatch(b, intent)
    }
    fn next_event(&mut self, b: Binding) -> Result<Option<HostEvent>, DispatchUnconfirmed> {
        self.physical.next_event(b)
    }
    fn next_event_for(&mut self, b: Binding, view: &View)
        -> Result<Option<HostEvent>, DispatchUnconfirmed> {
        self.physical.next_event_for(b, view)
    }
    fn observation(&mut self, b: Binding, view: &View)
        -> Result<Option<Observation>, DispatchUnconfirmed> {
        self.physical.observation(b, view)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ai_performance::planning::{Demand, Ledger, Limits, Pool, PoolKind};

    #[test]
    fn exact_existing_f21_credits_not_free_memory_or_second_reservation() -> Result<(), String> {
        let pools = [
            Pool { id: 1, node: 1, kind: PoolKind::HostRam, budget: 100, os_reserve: 0, margin: 0 },
            Pool { id: 2, node: 2, kind: PoolKind::HostRam, budget: 100, os_reserve: 0, margin: 0 },
        ];
        let demands = [
            Demand { pool: 1, weights: 20, kv: 5, scratch: 0, other: 0 },
            Demand { pool: 2, weights: 30, kv: 5, scratch: 0, other: 0 },
        ];
        let mut ledger = Ledger::new(&pools, Limits { pools: 2, demands: 2, candidates: 2, jobs: 2 })
            .map_err(|e| format!("{e:?}"))?;
        assert!(ledger.active_allocation(7, &demands).is_err());
        ledger.reserve(7, &demands).map_err(|e| format!("{e:?}"))?;
        let mut wrong = demands;
        wrong[0].kv += 1;
        assert!(ledger.active_allocation(7, &wrong).is_err());
        let mut nodes = vec![
            NodeAllocation { node: 1, peer_epoch: 1, peer_evidence: [1; 32], pools: vec![(1, 25)] },
            NodeAllocation { node: 2, peer_epoch: 1, peer_evidence: [2; 32], pools: vec![(2, 35)] },
        ];
        {
            let allocation = ledger.active_allocation(7, &demands).map_err(|e| format!("{e:?}"))?;
            assert!(exact_allocation(&allocation, &nodes));
            nodes[1].pools[0].1 = 34;
            assert!(!exact_allocation(&allocation, &nodes));
            nodes[1].pools[0].1 = 35;
            nodes[1].node = 1;
            assert!(!exact_allocation(&allocation, &nodes));
            nodes[1].node = 2;
            nodes[1].pools.push((1, 25));
            assert!(!exact_allocation(&allocation, &nodes));
        }
        assert_eq!(ledger.available(1), Ok(75));
        assert_eq!(ledger.available(2), Ok(65));
        ledger.release(7, true).map_err(|e| format!("{e:?}"))?;
        assert!(ledger.active_allocation(7, &demands).is_err());
        Ok(())
    }
}
