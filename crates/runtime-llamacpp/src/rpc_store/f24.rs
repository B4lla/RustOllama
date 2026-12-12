//! Durable correlation between F24 reservation and F20 run. Never authorizes
//! a launch or releases the F21 ledger; recovery is explicitly stop-only.
use super::*;
use crate::{
    f24_receipts::joint::Binding,
    rpc_recovery::{self, RecoveryHost},
};
use ai_performance::experiments::campaign::{Kind, Manifest, MAX_REPEATS, runner::{Phase as StepPhase, Step}};
use sha2::{Digest as _, Sha256};

#[cfg(feature = "rpc-node-control")]
pub mod leases;

pub mod evidence;
pub mod inventory;
#[cfg(target_os = "linux")]
pub mod linux_cgroup;

const FILE: &str = "f24-binding.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Correlation {
    pub version: u16,
    pub id: RunId,
    pub review: crate::distributed::Digest,
    pub manifest: Manifest,
    pub step: Step,
    pub reservation: crate::distributed::Digest,
    pub execution: crate::distributed::Digest,
    pub deadline: u64,
}

impl Correlation {
    fn valid(&self, intent: &ReservationIntent) -> bool {
        self.version == 1 && self.id == intent.id && self.review == intent.review
            && self.manifest.key.kind == Kind::Layer && !self.manifest.custom_stage
            && self.step.variant == self.manifest.key.variant
            && self.step.temperature == self.manifest.temperature
            && matches!(self.step.phase, StepPhase::WarmupCandidate | StepPhase::Candidate(_) | StepPhase::Soak)
            && self.step.sequence > 0 && self.step.sequence as usize <= 2 * MAX_REPEATS + 3
            && self.deadline > 0
            && [self.manifest.key.scope, self.step.campaign, self.step.work, self.reservation,
                self.execution].into_iter().all(|d| d != [0; 32])
            && self.execution != self.reservation
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    record: Correlation,
    sha256: [u8; 32],
}
fn digest(record: &Correlation) -> Result<[u8; 32], Error> {
    let bytes = serde_json::to_vec(record).map_err(|_| Error::Invalid)?;
    Ok(Sha256::digest(bytes).into())
}

pub(super) fn inspect(path: &Path, id: RunId) -> Result<Option<Correlation>, Error> {
    private_dir(path)?;
    let file = path.join(FILE);
    let meta = match fs::symlink_metadata(&file) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    if !meta.is_file() || meta.permissions().mode() & 0o077 != 0 {
        return Err(Error::Invalid);
    }
    let mut bytes = Vec::new();
    File::open(file)?.take(MAX_MARKER_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_MARKER_BYTES { return Err(Error::Limit); }
    let env: Envelope = serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)?;
    if digest(&env.record)? != env.sha256 || !env.record.valid(&inspect_intent(path, id)?) {
        return Err(Error::Invalid);
    }
    Ok(Some(env.record))
}

fn persist(path: &Path, record: Correlation) -> Result<(), Error> {
    if !record.valid(&inspect_intent(path, record.id)?) {
        return Err(Error::Invalid);
    }
    let sha256 = digest(&record)?;
    let bytes = serde_json::to_vec(&Envelope { record, sha256 }).map_err(|_| Error::Invalid)?;
    if bytes.len() > MAX_MARKER_BYTES { return Err(Error::Limit); }
    let mut file = tempfile::NamedTempFile::new_in(path)?;
    file.write_all(&bytes)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(path.join(FILE)).map_err(|e| e.error)?;
    File::open(path)?.sync_all()?;
    Ok(())
}

impl RunStore {
    /// Lookup under the exclusive admission lock. A malformed record or
    /// duplicate reservation is an error, never a choice between candidates.
    pub fn f24_correlation(&self, reservation: crate::distributed::Digest)
        -> Result<Option<Correlation>, Error>
    {
        if reservation == [0; 32] { return Err(Error::Invalid); }
        let mut found = None;
        for (index, entry) in fs::read_dir(&self.runs)?.enumerate() {
            if index >= MAX_RUNS { return Err(Error::Limit); }
            let entry = entry?;
            let name = entry.file_name();
            let id = parse(name.to_str().ok_or(Error::Invalid)?)?;
            if let Some(record) = inspect(&entry.path(), id)? {
                if record.reservation == reservation {
                    if found.is_some() { return Err(Error::Invalid); }
                    found = Some(record);
                }
            }
        }
        Ok(found)
    }

    /// The F20 marker and immutable F24 correlation both reach disk before
    /// acquisition. A crash between writes blocks admission; absence of the
    /// second marker is not a physical-release receipt.
    pub fn prepare_f24(&mut self, plan: &ReviewedPlan, manifest: Manifest, binding: Binding)
        -> Result<PendingRun<'_>, Error>
    {
        if binding.run != plan.id() || self.f24_correlation(binding.ticket.reservation)?.is_some()
            || manifest.key.model != plan.workload().model
            || manifest.key.runtime != plan.workload().runtime_revision
            || binding.ticket.step.work != plan.workload().configuration
        {
            return Err(Error::Invalid);
        }
        let record = Correlation {
            version: 1, id: binding.run, review: plan.review(), manifest,
            step: binding.ticket.step, reservation: binding.ticket.reservation,
            execution: binding.ticket.execution, deadline: binding.deadline,
        };
        let pending = self.prepare(plan)?;
        persist(&pending.path, record)?;
        Ok(pending)
    }
}

/// Values read from the authenticated outer F24 trial, never from IPC or a
/// model. Intent/Unknown without a known execution can still be recovered.
pub struct RecoveryKey {
    pub manifest: Manifest,
    pub step: Step,
    pub reservation: crate::distributed::Digest,
    pub execution: Option<crate::distributed::Digest>,
    pub job: u64,
    pub deadline: u64,
}
impl RecoveryKey {
    pub fn matches(&self, record: &Correlation) -> bool {
        self.manifest == record.manifest && self.step == record.step
            && self.reservation == record.reservation && self.job == record.id.job
            && self.execution.is_none_or(|e| e == record.execution)
            && record.deadline <= self.deadline
    }
}

pub trait BoundRecoveryHost: RecoveryHost {
    /// Verify owner, physical fencing and authority for this exact old run.
    fn authorize_recovery(&mut self, correlation: &Correlation) -> bool;

    /// Local custody is explicitly opt-in. The host chooses the already
    /// configured root; a path from the wire or model is never accepted.
    #[cfg(target_os = "linux")]
    fn local_cgroup_root(&mut self, _c: &Correlation, _p: crate::rpc_supervisor::Participant)
        -> Option<linux_cgroup::Root> { None }

    #[cfg(target_os = "linux")]
    fn fence_local_launch(&mut self, _p: crate::rpc_supervisor::Participant, _path: &Path)
        -> Option<[u8; 32]> { None }

    #[cfg(target_os = "linux")]
    fn accept_local_absence(&mut self, _proof: &linux_cgroup::LocalAbsence) -> bool { false }
    /// Read-only acquisition history is not proof of absence. The host must
    /// fence every requested allocation, even if a handle was never recorded.
    #[cfg(feature = "rpc-node-control")]
    fn accept_lease_history(&mut self, _history: &leases::History) -> bool {
        false
    }
}

/// Only stop/reconcile using the existing F20 recovery path. No new run,
/// no resumed campaign, no automatic F24 state update or ledger release.
pub fn recover_bound(store: &mut RunStore, key: &RecoveryKey, now: u64,
    host: &mut impl BoundRecoveryHost) -> Result<rpc_recovery::Report, rpc_recovery::Error>
{
    let record = store.f24_correlation(key.reservation)?
        .ok_or(rpc_recovery::Error::Binding)?;
    if !key.matches(&record) || !host.authorize_recovery(&record) {
        return Err(rpc_recovery::Error::Binding);
    }
    #[cfg(feature = "rpc-node-control")]
    {
        let history = store.f24_lease_history(record.id)?;
        if !host.accept_lease_history(&history) {
            return Err(rpc_recovery::Error::Binding);
        }
    }
    #[cfg(target_os = "linux")]
    { linux_cgroup::recover(store, key, &record, now, host) }
    #[cfg(not(target_os = "linux"))]
    { rpc_recovery::step(store, record.id, now, host) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::f24_receipts::tests::fixture;

    #[test]
    fn correlation_is_immutable_and_requires_exact_outer_trial() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))
            .map_err(|e| e.to_string())?;
        let (manifest, _, observation) = fixture(false);
        let id = RunId { incarnation: 7, job: 1 };
        let record = Correlation {
            version: 1, id, review: [44; 32], manifest, step: observation.step,
            reservation: observation.reservation, execution: observation.ticket_execution,
            deadline: 120,
        };
        let intent = ReservationIntent { version: 1, id, review: record.review,
            allocations: vec![
                NodeAllocation { node: 1, peer_epoch: 1, peer_evidence: [1; 32], pools: vec![(1, 25)] },
                NodeAllocation { node: 2, peer_epoch: 1, peer_evidence: [2; 32], pools: vec![(2, 35)] },
            ],
        };
        write_intent(dir.path(), &intent).map_err(|e| format!("{e:?}"))?;
        assert!(inspect(dir.path(), id).map_err(|e| format!("{e:?}"))?.is_none());
        persist(dir.path(), record.clone()).map_err(|e| format!("{e:?}"))?;
        assert_eq!(inspect(dir.path(), id).map_err(|e| format!("{e:?}"))?, Some(record.clone()));
        assert!(persist(dir.path(), record.clone()).is_err());
        let mut key = RecoveryKey { manifest, step: record.step, reservation: record.reservation,
            execution: None, job: id.job, deadline: 120 };
        assert!(key.matches(&record));
        key.execution = Some([99; 32]);
        assert!(!key.matches(&record));
        key.execution = Some(record.execution);
        key.deadline = 119;
        assert!(!key.matches(&record));
        key.deadline = 120;
        key.job = 2;
        assert!(!key.matches(&record));
        fs::write(dir.path().join(FILE), b"corrupt").map_err(|e| e.to_string())?;
        assert!(inspect(dir.path(), id).is_err());
        Ok(())
    }
}
