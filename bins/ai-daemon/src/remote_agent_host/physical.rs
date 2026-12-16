//! Physical-driver contract. The digests below bind independently reviewed
//! host observations; they are not signatures, OS probes or authentication.
//! Do not deserialize these host-only reviews from a peer request.
use super::Error;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

type Hash = [u8; 32];

/// Exact physical slot and reservation, established by the host before
/// launch. The reservation binding is the F19b job's reservation hash,
/// not a second accounting ledger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DispatchReview {
    pub supervisor: Hash,
    pub reservation: Hash,
    pub reservation_binding: Hash,
    pub admission_evidence: Hash,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DispatchRef {
    pub checkpoint: Hash,
    pub supervisor: Hash,
    pub reservation: Hash,
    pub reservation_binding: Hash,
    pub admission_evidence: Hash,
}
impl DispatchRef {
    pub(super) fn valid(&self) -> bool {
        [self.checkpoint, self.supervisor, self.reservation, self.reservation_binding,
            self.admission_evidence].iter().all(|h| *h != [0; 32])
    }
}
impl DispatchReview {
    pub(super) fn bind(self, checkpoint: Hash, reservation_binding: Hash) -> Result<DispatchRef, Error> {
        let d = DispatchRef {
            checkpoint, supervisor: self.supervisor, reservation: self.reservation,
            reservation_binding: self.reservation_binding, admission_evidence: self.admission_evidence,
        };
        if !d.valid() || self.reservation_binding != reservation_binding {
            return Err(Error::Binding);
        }
        Ok(d)
    }
}

/// A missing observation after launch is NOT NeverLaunched. That variant
/// requires a positive independent supervisor confirmation of no dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProcessObservation {
    Observed(Hash),
    NeverLaunched,
}
impl ProcessObservation {
    pub(super) fn valid(self) -> bool {
        !matches!(self, Self::Observed(id) if id == [0; 32])
    }
}
/// Process-tree absence, physical capacity release and resolved effects
/// are three independent facts. Direct child exit, directory absence,
/// request_stop or an expired lease are not positive proofs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CleanupReview {
    pub dispatch: DispatchRef,
    pub process: ProcessObservation,
    pub tree_evidence: Hash,
    pub reservation_evidence: Hash,
    pub effects_evidence: Hash,
}
impl CleanupReview {
    pub(super) fn digest(&self) -> Result<Hash, Error> {
        let proofs = [self.tree_evidence, self.reservation_evidence, self.effects_evidence];
        if !self.dispatch.valid() || !self.process.valid()
            || proofs.contains(&[0; 32]) || proofs[0] == proofs[1] || proofs[0] == proofs[2]
            || proofs[1] == proofs[2] || proofs.contains(&self.dispatch.admission_evidence) {
            return Err(Error::Binding);
        }
        let mut h = Sha256::new();
        h.update(b"rustollama/f19b/physical-cleanup/v1\0");
        for value in [self.dispatch.checkpoint, self.dispatch.supervisor, self.dispatch.reservation,
            self.dispatch.reservation_binding, self.dispatch.admission_evidence] { h.update(value); }
        match self.process {
            ProcessObservation::Observed(id) => { h.update([1]); h.update(id); }
            ProcessObservation::NeverLaunched => h.update([2]),
        }
        for proof in proofs { h.update(proof); }
        Ok(h.finalize().into())
    }
}

/// Reuse the F18 cgroup descriptor witness for a local Linux supervisor.
/// It deliberately does not spawn, move or kill a worker. For a remote
/// peer the independent authenticated driver must supply its own review.
pub struct LocalTreeCustody {
    witness: ai_provider_gateway::credential_broker::local_process::linux_tree::EmptyGroupWitness,
    supervisor: Hash,
}
impl LocalTreeCustody {
    /// Pin the original empty cgroup before dispatch, never a path
    /// supplied by a worker. Exclusive migration control remains the
    /// physical supervisor's responsibility throughout the attempt.
    pub fn pin(path: &std::path::Path) -> Result<Self, Error> {
        let witness = ai_provider_gateway::credential_broker::local_process::linux_tree::EmptyGroupWitness::pin(path)?;
        let supervisor = witness.identity()?.fingerprint()?;
        Ok(Self { witness, supervisor })
    }
    pub fn supervisor(&self) -> Hash { self.supervisor }

    /// Confirm empty original control descriptors after the physical
    /// driver has independently fenced pending launch and reaped its gate
    /// or proved no launch. The fence evidence must be verified by that
    /// driver; cgroup emptiness alone cannot certify either fact.
    pub fn confirm_tree_absent(&mut self, dispatch: DispatchRef, process: ProcessObservation,
        gate_fenced_evidence: Hash) -> Result<Hash, Error> {
        if !dispatch.valid() || dispatch.supervisor != self.supervisor || !process.valid()
            || gate_fenced_evidence == [0; 32] || gate_fenced_evidence == dispatch.admission_evidence {
            return Err(Error::Binding);
        }
        self.witness.require_empty()?;
        if self.witness.identity()?.fingerprint()? != self.supervisor { return Err(Error::Binding); }
        let mut h = Sha256::new();
        h.update(b"rustollama/f19b/local-tree-absent/v1\0");
        h.update(dispatch.checkpoint);
        h.update(self.supervisor);
        h.update(dispatch.reservation);
        match process {
            ProcessObservation::Observed(id) => { h.update([1]); h.update(id); }
            ProcessObservation::NeverLaunched => h.update([2]),
        }
        h.update(gate_fenced_evidence);
        Ok(h.finalize().into())
    }
}
