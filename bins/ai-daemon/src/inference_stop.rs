//! Local stop dispatch for an owned direct child. No PID lookup, shell,
//! process-tree proof, remote execution, or synthetic cleanup receipts.
use crate::inference_transport::StopAdapter;
use ai_runtime_llamacpp::{
    rpc_journal::{DispatchUnconfirmed, Journal},
    rpc_supervisor::{Absence, Intent, NodeState, Participant},
};
use std::{io, process::ExitStatus, time::Duration};
use tokio::{process::Child, sync::watch, time::timeout};

const MAX_REGISTRATIONS: usize = 384;
const REAP_LIMIT: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub enum Error {
    Binding,
    Capacity,
    Duplicate,
    Recovery,
    Io(io::Error),
    ReapTimeout,
}

struct Entry {
    participant: Participant,
    stop: watch::Sender<bool>,
    retired: bool,
}

/// Exact local registrations. Never evict consumed fences or grants to make
/// room. A fresh registry requires independently fenced old host epochs.
pub struct LocalStops {
    entries: Vec<Entry>,
    max: usize,
}

impl LocalStops {
    pub fn new(max: usize) -> Result<Self, Error> {
        if max == 0 || max > MAX_REGISTRATIONS {
            return Err(Error::Capacity);
        }
        Ok(Self {
            entries: Vec::new(),
            max,
        })
    }

    /// Register before handing off any launch. The returned linear receiver
    /// must accompany the exact owned execution, not a peer-supplied PID.
    pub fn register(&mut self, participant: Participant) -> Result<StopRegistration, Error> {
        let f = participant.fence;
        if f.run.incarnation == 0
            || f.run.job == 0
            || f.node == 0
            || f.peer_epoch == 0
            || f.generation == 0
            || participant.reservation == [0; 32]
            || participant.expires_at == 0
            || participant.data.is_some_and(|d| d.grant == [0; 32])
        {
            return Err(Error::Binding);
        }
        if self.entries.iter().any(|e| {
            e.participant.fence == f
                || participant
                    .data
                    .is_some_and(|d| e.participant.data.is_some_and(|old| old.grant == d.grant))
        }) {
            return Err(Error::Duplicate);
        }
        if self.entries.len() >= self.max {
            return Err(Error::Capacity);
        }
        let (stop, receiver) = watch::channel(false);
        self.entries.push(Entry {
            participant,
            stop,
            retired: false,
        });
        Ok(StopRegistration {
            participant,
            receiver,
        })
    }

    /// Retire the signal only after an exact positive F20 receipt has been
    /// persisted and the local execution receiver has dropped. Keep tombstones.
    /// The caller must independently verify process-tree/data/reservation absence.
    pub fn reconcile(&mut self, journal: &Journal, absence: Absence) -> Result<(), Error> {
        let entry = self
            .entries
            .iter_mut()
            .find(|e| {
                e.participant.fence == absence.fence
                    && e.participant.reservation == absence.reservation
                    && e.participant.data == absence.data
            })
            .ok_or(Error::Binding)?;
        let view = journal.view().map_err(|_| Error::Recovery)?;
        if !view.nodes.iter().any(|n| {
            n.participant == entry.participant
                && n.state == NodeState::Absent
                && n.absence == Some(absence)
        }) || entry.stop.receiver_count() != 0
        {
            return Err(Error::Recovery);
        }
        entry.retired = true;
        Ok(())
    }
}

impl StopAdapter for LocalStops {
    fn dispatch_stop(&mut self, intent: Intent) -> Result<(), DispatchUnconfirmed> {
        let Intent::Stop {
            fence,
            reservation,
            data,
        } = intent
        else {
            return Err(DispatchUnconfirmed);
        };
        let entry = self
            .entries
            .iter()
            .find(|e| {
                e.participant.fence == fence
                    && e.participant.reservation == reservation
                    && e.participant.data == data
                    && !e.retired
            })
            .ok_or(DispatchUnconfirmed)?;
        // A dropped receiver is not proof of process absence. A successful
        // signal only acknowledges a stop request, never physical completion.
        entry.stop.send(true).map_err(|_| DispatchUnconfirmed)
    }
}

impl Drop for LocalStops {
    fn drop(&mut self) {
        for entry in self.entries.iter().filter(|e| !e.retired) {
            entry.stop.send_replace(true);
        }
    }
}

/// Single-use local cancellation channel. Do not copy or reuse for a new run.
pub struct StopRegistration {
    participant: Participant,
    receiver: watch::Receiver<bool>,
}

#[derive(Debug)]
pub struct ChildExit {
    pub participant: Participant,
    pub status: ExitStatus,
    pub stop_requested: bool,
}

/// Best-effort kill on cancellation of the future itself. Only the directly
/// owned child can be targeted; descendants and external reservations are
/// outside this contract and still need positive evidence.
struct OwnedChild {
    child: Child,
    reaped: bool,
}

impl Drop for OwnedChild {
    fn drop(&mut self) {
        if !self.reaped {
            let _ = self.child.start_kill();
        }
    }
}

impl StopRegistration {
    pub fn participant(&self) -> Participant {
        self.participant
    }

    pub fn stop_requested(&self) -> bool {
        *self.receiver.borrow() || self.receiver.has_changed().is_err()
    }

    async fn wait_stop(&mut self) {
        loop {
            if *self.receiver.borrow() {
                return;
            }
            if self.receiver.changed().await.is_err() {
                return;
            }
        }
    }

    /// Attach only an already owned, directly spawned child. Its output
    /// must be independently drained or redirected by the launch adapter.
    /// Exit status is local observation, not an Absence receipt.
    pub async fn supervise(mut self, child: Child) -> Result<ChildExit, Error> {
        let mut owned = OwnedChild {
            child,
            reaped: false,
        };
        let natural = tokio::select! {
            biased;
            _ = self.wait_stop() => None,
            result = owned.child.wait() => Some(result),
        };
        let (status, stop_requested) = match natural {
            Some(result) => (result.map_err(Error::Io)?, false),
            None => {
                if let Err(error) = owned.child.start_kill() {
                    if let Some(status) = owned.child.try_wait().map_err(Error::Io)? {
                        owned.reaped = true;
                        return Ok(ChildExit {
                            participant: self.participant,
                            status,
                            stop_requested: true,
                        });
                    }
                    return Err(Error::Io(error));
                }
                let status = timeout(REAP_LIMIT, owned.child.wait())
                    .await
                    .map_err(|_| Error::ReapTimeout)?
                    .map_err(Error::Io)?;
                (status, true)
            }
        };
        owned.reaped = true;
        Ok(ChildExit {
            participant: self.participant,
            status,
            stop_requested,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ai_runtime_llamacpp::rpc_supervisor::{DataGrant, Fence, RunId};

    fn participant() -> Participant {
        Participant {
            fence: Fence {
                run: RunId {
                    incarnation: 1,
                    job: 1,
                },
                node: 1,
                peer_epoch: 2,
                generation: 3,
            },
            reservation: [1; 32],
            expires_at: 100,
            data: Some(DataGrant {
                link: 1,
                route_evidence: [2; 32],
                grant: [3; 32],
                isolation_review: [4; 32],
            }),
        }
    }

    fn stop(p: Participant) -> Intent {
        Intent::Stop {
            fence: p.fence,
            reservation: p.reservation,
            data: p.data,
        }
    }

    #[test]
    fn exact_stop_only_and_duplicate_registration_denied() {
        let mut registry = LocalStops::new(2).unwrap_or_else(|_| panic!("fixture"));
        let p = participant();
        let receiver = registry.register(p).unwrap_or_else(|_| panic!("fixture"));
        let wrong = Participant {
            reservation: [9; 32],
            ..p
        };
        assert!(registry.dispatch_stop(stop(wrong)).is_err());
        assert!(!receiver.stop_requested());
        assert!(registry.register(p).is_err());
        assert!(registry.dispatch_stop(stop(p)).is_ok());
        assert!(receiver.stop_requested());
        assert!(registry.dispatch_stop(stop(p)).is_ok());
        drop(receiver);
        assert!(registry.dispatch_stop(stop(p)).is_err());
    }

    #[test]
    fn owner_drop_signals_existing_registration() {
        let mut registry = LocalStops::new(1).unwrap_or_else(|_| panic!("fixture"));
        let receiver = registry
            .register(participant())
            .unwrap_or_else(|_| panic!("fixture"));
        drop(registry);
        assert!(receiver.stop_requested());
    }

    #[test]
    fn start_intents_and_exhaustion_are_denied() {
        let mut registry = LocalStops::new(1).unwrap_or_else(|_| panic!("fixture"));
        let p = participant();
        let _receiver = registry.register(p).unwrap_or_else(|_| panic!("fixture"));
        assert!(
            registry
                .dispatch_stop(Intent::Start {
                    participant: p,
                    role: ai_runtime_llamacpp::rpc_supervisor::Role::Worker,
                })
                .is_err()
        );
        let next = Participant {
            fence: Fence {
                generation: 4,
                ..p.fence
            },
            data: None,
            ..p
        };
        assert!(matches!(registry.register(next), Err(Error::Capacity)));
    }
}
