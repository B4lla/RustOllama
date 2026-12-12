//! Owner-scoped F24 SQL recovery over the existing F20 admission lock.
//! Explicit trusted in-process operation. No automatic startup, IPC, or launch.
use super::{Error as MetadataError, Instance, present, trial};
pub mod audit;

use ai_domain::ProjectId;
use ai_performance::{experiments::campaign::Kind, transport::Digest};
use ai_runtime_llamacpp::{
    rpc_recovery,
    rpc_store::{self, RunStore, f24::{self, BoundRecoveryHost, RecoveryKey, evidence::CleanupEvidence}},
};

#[derive(Debug)]
pub enum Error {
    Metadata(MetadataError),
    Store(rpc_store::Error),
    Recovery(rpc_recovery::Error),
    Binding,
    Unconfirmed,
}
impl From<MetadataError> for Error {
    fn from(e: MetadataError) -> Self { Self::Metadata(e) }
}
impl From<rpc_store::Error> for Error {
    fn from(e: rpc_store::Error) -> Self { Self::Store(e) }
}
impl From<rpc_recovery::Error> for Error {
    fn from(e: rpc_recovery::Error) -> Self { Self::Recovery(e) }
}
impl From<trial::Error> for Error {
    fn from(e: trial::Error) -> Self { Self::Metadata(MetadataError::Trial(e)) }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Pending { stop_requests: usize, confirmed_absences: usize },
    Cancelled { cleanup: Digest },
}

/// Physical recovery and F24 cleanup authorization remain independent.
/// A digest is not a bearer token. The host must authenticate every release,
/// including previously completed F20 records, and retain any external CAS
/// objects it relies on before accepting the exact cleanup evidence.
pub trait CleanupAuthority: trial::Authority {
    fn accept_cleanup_evidence(&mut self, record: &trial::Record, boot: Digest,
        evidence: &CleanupEvidence) -> bool;
}

fn recovery_key(record: &trial::Record, scope: Digest, boot: Digest, reservation: Digest)
    -> Result<RecoveryKey, Error>
{
    if !present(boot) || !present(reservation) || record.plan.boot == boot
        || record.plan.scope != scope || record.reservation != reservation
        || record.plan.digest()? != reservation
        || record.plan.route()? != trial::Route::Experimental(Kind::Layer)
        || !matches!(record.state, trial::State::Intent | trial::State::Running | trial::State::Unknown)
    {
        return Err(Error::Binding);
    }
    Ok(RecoveryKey {
        manifest: record.plan.manifest, step: record.plan.step, reservation,
        execution: record.execution, job: record.plan.job, deadline: record.plan.deadline,
    })
}

impl Instance {
    /// Recover one old owned trial. The caller supplies the real daemon boot,
    /// authenticated UID and monotonic F20 clock. Retired scopes are permitted
    /// solely for cleanup. The actual row is re-read from SQL, not supplied by
    /// the caller. Lock order: Instance first, RunStore second.
    ///
    /// The F20 evidence is fsynced before SQL cancellation. A crash between
    /// the two leaves an unresolved SQL row that can be reconciled explicitly
    /// again from the same immutable terminal evidence. No old F21 job is
    /// released in the new ledger, and no global launch gate is opened here.
    pub async fn recover_f24_distributed_trial(
        &mut self,
        uid: u32,
        project: &ProjectId,
        boot: Digest,
        reservation: Digest,
        now: u64,
        physical: &mut impl BoundRecoveryHost,
        authority: &mut impl CleanupAuthority,
    ) -> Result<Outcome, Error> {
        if !present(boot) || !present(reservation) {
            return Err(Error::Binding);
        }
        self.f24_schema().await?;
        let scope = self.f24_scope(uid, project, false).await?;
        let journal = trial::Journal::new(self.pool.clone(), scope, boot)?;
        let mut matching = journal.unresolved().await?.into_iter()
            .filter(|r| r.reservation == reservation);
        let record = matching.next().ok_or(Error::Binding)?;
        if matching.next().is_some() { return Err(Error::Binding); }
        let key = recovery_key(&record, scope, boot, reservation)?;
        let mut store = RunStore::open(self.instance_directory())?;
        let report = f24::recover_bound(&mut store, &key, now, physical)?;
        if !report.released {
            return Ok(Outcome::Pending {
                stop_requests: report.stop_requests,
                confirmed_absences: report.confirmed_absences,
            });
        }
        let evidence = store.f24_cleanup_evidence(&key)?;
        if !authority.accept_cleanup_evidence(&record, boot, &evidence) {
            return Err(Error::Unconfirmed);
        }
        // reconcile_old still checks trial::Authority::cleanup and exact SQL
        // compare-and-swap. No raw UPDATE or bypass of journal invariants.
        journal.reconcile_old(&record, evidence.digest(), authority).await?;
        // Keep the exclusive F20 lock through the durable SQL transition.
        drop(store);
        Ok(Outcome::Cancelled { cleanup: evidence.digest() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ai_performance::experiments::campaign::{adapter, collector::Raw};
    use ai_runtime_llamacpp::{
        rpc_recovery::{RecoveryHost, StopRequest},
        rpc_store::{ReservationIntent, ReservationRelease, f24::Correlation},
        rpc_supervisor::Absence,
    };

    // No physical or accounting call is permitted on failed SQL preflight.
    struct Never;
    impl RecoveryHost for Never {
        fn stop(&mut self, _: StopRequest) -> Option<Absence> { panic!("unexpected stop") }
        fn reconcile_acquisition(&mut self, _: &ReservationIntent) -> Option<ReservationRelease> {
            panic!("unexpected reconciliation")
        }
    }
    impl BoundRecoveryHost for Never {
        fn authorize_recovery(&mut self, _: &Correlation) -> bool { panic!("unexpected authority") }
    }
    impl trial::Authority for Never {
        fn global_ready(&mut self, _: Digest, _: Digest) -> bool { panic!("unexpected admission") }
        fn authorize(&mut self, _: &trial::Plan, _: trial::Route, _: Digest) -> bool { panic!("unexpected admission") }
        fn started(&mut self, _: &trial::Record, _: adapter::Ticket) -> bool { panic!("unexpected launch") }
        fn no_effect(&mut self, _: &trial::Record) -> Option<Digest> { panic!("unexpected launch") }
        fn finished(&mut self, _: &trial::Record, _: adapter::Ticket, _: &Raw, _: Digest)
            -> Option<Digest> { panic!("unexpected completion") }
        fn cleanup(&mut self, _: &trial::Record, _: Digest, _: Digest) -> bool { panic!("unexpected cleanup") }
    }
    impl CleanupAuthority for Never {
        fn accept_cleanup_evidence(&mut self, _: &trial::Record, _: Digest, _: &CleanupEvidence)
            -> bool { panic!("unexpected evidence") }
    }

    #[tokio::test]
    async fn recovery_preflight_never_touches_f20_for_unowned_or_missing_record() -> Result<(), Box<dyn std::error::Error>> {
        let (dir, mut db, _, _, project) = super::super::tests::fixture(true).await?;
        let handle = db.f24_project(42, &project, [1; 32]).await?;
        drop(handle);
        assert!(matches!(db.recover_f24_distributed_trial(
            43, &project, [2; 32], [3; 32], 1, &mut Never, &mut Never,
        ).await, Err(Error::Metadata(MetadataError::Owner))));
        assert!(matches!(db.recover_f24_distributed_trial(
            42, &project, [2; 32], [3; 32], 1, &mut Never, &mut Never,
        ).await, Err(Error::Binding)));
        assert!(!dir.path().join("rpc-runs").exists());
        db.close().await;
        Ok(())
    }
}
