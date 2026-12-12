//! Stop-only reconciliation of persisted F19 handles. Physical evidence comes
//! from an authenticated host, not from disk metadata or absence in RAM.
use super::{Entry, History};
use crate::{
    rpc_recovery::{RecoveryHost, StopRequest},
    rpc_store::{ReservationIntent, ReservationRelease, f24::{BoundRecoveryHost, Correlation}},
    rpc_supervisor::Absence,
};
use ai_node_agent::control::{Coordinator, PeerId};
use std::sync::{Arc, Mutex};

/// Wrap a physical recovery authority and reconcile the existing cooperative
/// coordinator only for the incarnation that owns its handles. The caller
/// must supply the actual current coordinator incarnation, not a run's value.
pub struct NodeRecovery<P> {
    control: Arc<Mutex<Coordinator>>,
    current_incarnation: u64,
    physical: P,
    authorized: Option<Correlation>,
    history: Option<History>,
}
impl<P: BoundRecoveryHost> NodeRecovery<P> {
    pub fn new(control: Arc<Mutex<Coordinator>>, current_incarnation: u64, physical: P)
        -> Option<Self> {
        (current_incarnation != 0).then_some(Self {
            control, current_incarnation, physical, authorized: None, history: None,
        })
    }
}

/// A missing stage never authorizes release of an unrecorded or newer lease.
/// A retry after successful cooperative release is harmless; it still needs
/// fresh authenticated physical proof from the caller.
fn release_known(control: &mut Coordinator, peer: PeerId, known: Option<&Entry>,
    proof: [u8; 32]) -> bool {
    if proof == [0; 32] { return false; }
    let (memory, data) = control.recovery_leases(peer);
    if memory.is_none() && data.is_none() { return true; }
    let Some(known) = known else { return false; };
    if memory != Some(known.memory) || data != known.data { return false; }
    match known.data {
        Some(data) => control.confirmed_joint_release(known.memory, data, proof).is_ok(),
        None => control.confirmed_memory_released(known.memory, proof).is_ok(),
    }
}

impl<P: BoundRecoveryHost> BoundRecoveryHost for NodeRecovery<P> {
    fn authorize_recovery(&mut self, correlation: &Correlation) -> bool {
        self.authorized = None;
        self.history = None;
        if !self.physical.authorize_recovery(correlation) { return false; }
        self.authorized = Some(correlation.clone());
        true
    }
    #[cfg(target_os = "linux")]
    fn local_cgroup_root(&mut self, c: &Correlation, p: crate::rpc_supervisor::Participant)
        -> Option<crate::rpc_store::f24::linux_cgroup::Root> {
        self.physical.local_cgroup_root(c, p)
    }
    #[cfg(target_os = "linux")]
    fn fence_local_launch(&mut self, p: crate::rpc_supervisor::Participant, path: &std::path::Path)
        -> Option<[u8; 32]> {
        self.physical.fence_local_launch(p, path)
    }
    #[cfg(target_os = "linux")]
    fn accept_local_absence(&mut self, proof: &crate::rpc_store::f24::linux_cgroup::LocalAbsence) -> bool {
        self.physical.accept_local_absence(proof)
    }
    fn accept_lease_history(&mut self, history: &History) -> bool {
        if self.authorized.as_ref() != Some(&history.correlation)
            || !self.physical.accept_lease_history(history)
        {
            return false;
        }
        self.history = Some(history.clone());
        true
    }
}

impl<P: BoundRecoveryHost> RecoveryHost for NodeRecovery<P> {
    fn stop(&mut self, request: StopRequest) -> Option<Absence> {
        let history = self.history.as_ref()?;
        if request.fence.run != history.correlation.id { return None; }
        let allocation = history.intent.allocations.iter().find(|a| a.node == request.fence.node)?;
        let known = history.entries.iter().find(|e| e.node == allocation.node);
        let same_boot = request.fence.run.incarnation == self.current_incarnation;
        if let Some(known) = known {
            let p = known.participant?;
            if p.fence != request.fence || p.reservation != request.reservation || p.data != request.data {
                return None;
            }
        } else if same_boot && request.data.is_some() {
            // Old or interrupted metadata cannot identify a live remote handle.
            return None;
        }
        let proof = self.physical.stop(request)?;
        if proof.fence != request.fence || proof.reservation != request.reservation
            || proof.data != request.data || proof.process_absence == [0; 32]
            || proof.reservation_release == [0; 32]
            || match (request.data, proof.data_closed) {
                (Some(_), Some(d)) => d == [0; 32],
                (None, None) => false,
                _ => true,
            }
        { return None; }
        if same_boot {
            let mut control = self.control.lock().ok()?;
            if !release_known(&mut control, allocation.peer_evidence, known, proof.reservation_release) {
                return None;
            }
        }
        // Old incarnations never mutate the new coordinator, even if a
        // recycled peer/generation number happens to match.
        Some(proof)
    }

    fn reconcile_acquisition(&mut self, intent: &ReservationIntent) -> Option<ReservationRelease> {
        let history = self.history.as_ref()?;
        if &history.intent != intent { return None; }
        let proof = self.physical.reconcile_acquisition(intent)?;
        if !proof.valid(intent) { return None; }
        if intent.id.incarnation == self.current_incarnation {
            let mut control = self.control.lock().ok()?;
            for released in &proof.released {
                let known = history.entries.iter().find(|e| e.node == released.allocation.node);
                if !release_known(&mut control, released.allocation.peer_evidence, known,
                    released.reservation_absence) {
                    // Earlier exact releases may already be done. Retry is
                    // idempotent and F20 remains blocked until all are proved.
                    return None;
                }
            }
        }
        Some(proof)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ai_node_agent::control::{Heartbeat, Limits, MemoryRequest, Metrics};
    use crate::rpc_supervisor::RunId;

    #[test]
    fn exact_recovery_does_not_release_unrecorded_or_newer_memory() -> Result<(), String> {
        let mut c = Coordinator::new(Limits {
            peers: 2, pending: 2, routes_per_peer: 2,
            pairing_ttl: 10, heartbeat_ttl: 20, measurement_ttl: 10,
        }).map_err(|e| format!("{e:?}"))?;
        let peer = [7; 32];
        let challenge = c.begin_pairing(peer).map_err(|e| format!("{e:?}"))?;
        c.confirm_pairing(challenge, peer).map_err(|e| format!("{e:?}"))?;
        let session = c.open_session(peer).map_err(|e| format!("{e:?}"))?;
        let beat = |sequence| Heartbeat { sequence, metrics: Some(Metrics {
            cpu_basis_points: None, ram_installed_bytes: Some(100),
            ram_available_bytes: Some(100), ram_reservable_bytes: Some(80),
            gpu_vram_bytes: None, uptime_seconds: None,
        }) };
        c.heartbeat(session, beat(1)).map_err(|e| format!("{e:?}"))?;
        let request = MemoryRequest {
            incarnation: 7, job: 1, review: [8; 32], pool: 2, bytes: 35, expires_at: 15,
        };
        let memory = c.reserve_memory(session, request).map_err(|e| format!("{e:?}"))?;
        let entry = Entry { version: 1, id: RunId { incarnation: 7, job: 1 },
            reservation: [9; 32], node: 2, memory, data: None, participant: None };
        assert!(!release_known(&mut c, peer, None, [10; 32]));
        assert!(!release_known(&mut c, peer, Some(&entry), [0; 32]));
        assert!(c.validate_memory(memory).is_ok());
        c.tick(15).map_err(|e| format!("{e:?}"))?;
        assert_eq!(c.recovery_leases(peer), (Some(memory), None));
        assert!(release_known(&mut c, peer, Some(&entry), [10; 32]));
        assert!(release_known(&mut c, peer, Some(&entry), [10; 32]));
        c.heartbeat(session, beat(2)).map_err(|e| format!("{e:?}"))?;
        let newer = c.reserve_memory(session, MemoryRequest { job: 2, expires_at: 30, ..request })
            .map_err(|e| format!("{e:?}"))?;
        assert!(!release_known(&mut c, peer, Some(&entry), [10; 32]));
        assert_eq!(c.recovery_leases(peer), (Some(newer), None));
        Ok(())
    }
}
