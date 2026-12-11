//! Stop-only host recovery. The authority must authenticate and fence physical
//! effects, including starts in flight. A timeout is not release evidence.
use crate::{
    distributed::Digest,
    rpc_journal::{self, Event},
    rpc_store::{self, RecoveryTarget, ReservationIntent, ReservationRelease, RunStore},
    rpc_supervisor::{Absence, DataGrant, Fence, Intent, Phase, RunId},
};

#[derive(Debug)]
pub enum Error {
    Store(rpc_store::Error),
    Journal(rpc_journal::Error),
    Binding,
}

impl From<rpc_store::Error> for Error {
    fn from(error: rpc_store::Error) -> Self {
        Self::Store(error)
    }
}

impl From<rpc_journal::Error> for Error {
    fn from(error: rpc_journal::Error) -> Self {
        Self::Journal(error)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StopRequest {
    pub fence: Fence,
    pub reservation: Digest,
    pub data: Option<DataGrant>,
}

/// Trusted physical host adapter. Returning None leaves the attempt
/// quarantined. No Start API is exposed by this recovery path.
pub trait RecoveryHost {
    fn stop(&mut self, request: StopRequest) -> Option<Absence>;

    fn reconcile_acquisition(&mut self, intent: &ReservationIntent) -> Option<ReservationRelease>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Report {
    pub id: RunId,
    pub released: bool,
    pub stop_requests: usize,
    pub confirmed_absences: usize,
}

/// One bounded recovery step. Hold the store's exclusive admission lock
/// throughout. Process every Stop once; unconfirmed results remain blocked
/// for another explicit step, with no sleep or automatic retry.
pub fn step(
    store: &mut RunStore,
    id: RunId,
    now: u64,
    host: &mut impl RecoveryHost,
) -> Result<Report, Error> {
    let mut report = Report {
        id,
        released: false,
        stop_requests: 0,
        confirmed_absences: 0,
    };
    match store.recovery_target(id)? {
        RecoveryTarget::Released => report.released = true,
        RecoveryTarget::Pending(intent) => {
            if let Some(release) = host.reconcile_acquisition(&intent) {
                if release.id != id || release.review != intent.review {
                    return Err(Error::Binding);
                }
                store.reconcile_pending(&release)?;
                report.released = true;
            }
        }
        RecoveryTarget::Journal => {
            let mut journal = store.recover(id, now)?;
            let now = journal.view()?.now;
            let batch = journal.poll(now)?;
            for intent in batch.intents {
                let Intent::Stop {
                    fence,
                    reservation,
                    data,
                } = intent
                else {
                    return Err(Error::Binding);
                };
                report.stop_requests += 1;
                let request = StopRequest {
                    fence,
                    reservation,
                    data,
                };
                if let Some(absence) = host.stop(request) {
                    if absence.fence != fence
                        || absence.reservation != reservation
                        || absence.data != data
                    {
                        return Err(Error::Binding);
                    }
                    journal.event(Event::Absent(absence), now)?;
                    report.confirmed_absences += 1;
                }
            }
            report.released = journal.view()?.phase == Phase::Terminal;
        }
    }
    Ok(report)
}
