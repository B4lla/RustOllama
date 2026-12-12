//! Content-addressed cleanup evidence derived from the durable F20 state.
//! This is correlation data, NOT authentication or launch permission.
use super::*;
use crate::rpc_supervisor::Absence;

const MAX_EVIDENCE: usize = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
enum Release {
    Partial(ReservationRelease),
    Journal(Vec<Absence>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u16,
    correlation: Correlation,
    intent: ReservationIntent,
    release: Release,
}

/// Immutable canonical bytes and digest. Only RunStore creates this value
/// after checking terminal state and matching the exact outer trial.
pub struct CleanupEvidence {
    bytes: Vec<u8>,
    digest: [u8; 32],
}
impl CleanupEvidence {
    pub fn bytes(&self) -> &[u8] { &self.bytes }
    pub fn digest(&self) -> [u8; 32] { self.digest }
}

fn encode(document: &Document) -> Result<CleanupEvidence, Error> {
    let bytes = serde_json::to_vec(document).map_err(|_| Error::Invalid)?;
    if bytes.len() > MAX_EVIDENCE { return Err(Error::Limit); }
    let digest = Sha256::digest(&bytes).into();
    Ok(CleanupEvidence { bytes, digest })
}

fn collect(path: &Path, correlation: Correlation) -> Result<CleanupEvidence, Error> {
    let id = correlation.id;
    let intent = inspect_intent(path, id)?;
    let release = if let Some(mut partial) = inspect_release(path, id)? {
        partial.released.sort_by_key(|r| r.allocation.node);
        Release::Partial(partial)
    } else {
        let (_, view) = rpc_journal::inspect(path).map_err(Error::Journal)?;
        if view.id != id || view.phase != Phase::Terminal
            || view.nodes.len() != intent.allocations.len()
        {
            return Err(Error::Unresolved);
        }
        let mut absences = Vec::with_capacity(view.nodes.len());
        let mut seen = std::collections::BTreeSet::new();
        for node in view.nodes {
            let p = node.participant;
            let a = node.absence.ok_or(Error::Unresolved)?;
            if node.state != NodeState::Absent || p.fence.run != id
                || !seen.insert(p.fence.node)
                || !intent.allocations.iter().any(|n| n.node == p.fence.node
                    && n.peer_epoch == p.fence.peer_epoch)
                || a.fence != p.fence || a.reservation != p.reservation || a.data != p.data
                || a.process_absence == [0; 32] || a.reservation_release == [0; 32]
                || match (a.data, a.data_closed) {
                    (Some(_), Some(d)) => d == [0; 32],
                    (None, None) => false,
                    _ => true,
                }
            {
                return Err(Error::Invalid);
            }
            absences.push(a);
        }
        absences.sort_by_key(|a| a.fence.node);
        Release::Journal(absences)
    };
    #[cfg(feature = "rpc-node-control")]
    {
        // Check the acquisition records against final journal participants.
        // Old attempts may lack sidecars; an authenticated host must still
        // approve the complete intent before SQL reconciliation.
        let history = leases::history(path, id)?.ok_or(Error::Invalid)?;
        if let Release::Journal(absences) = &release {
            for entry in history.entries {
                let p = entry.participant.ok_or(Error::Invalid)?;
                if !absences.iter().any(|a| a.fence == p.fence
                    && a.reservation == p.reservation && a.data == p.data) {
                    return Err(Error::Invalid);
                }
            }
        }
    }
    encode(&Document { version: 1, correlation, intent, release })
}

fn filename(digest: [u8; 32]) -> String {
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("f24-cleanup-{hex}.json")
}

fn persist(path: &Path, evidence: &CleanupEvidence) -> Result<(), Error> {
    let target = path.join(filename(evidence.digest));
    match fs::symlink_metadata(&target) {
        Ok(meta) => {
            if !meta.is_file() || meta.permissions().mode() & 0o077 != 0
                || meta.len() != evidence.bytes.len() as u64 {
                return Err(Error::Invalid);
            }
            let mut stored = Vec::new();
            let file = File::open(&target)?;
            (&file).take(MAX_EVIDENCE as u64 + 1).read_to_end(&mut stored)?;
            if stored != evidence.bytes { return Err(Error::Invalid); }
            file.sync_all()?;
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let mut file = tempfile::NamedTempFile::new_in(path)?;
            file.write_all(&evidence.bytes)?;
            file.as_file().sync_all()?;
            file.persist_noclobber(&target).map_err(|e| e.error)?;
        }
        Err(e) => return Err(e.into()),
    }
    File::open(path)?.sync_all()?;
    Ok(())
}

impl RunStore {
    /// Persist the exact content-addressed cleanup document under the existing
    /// private run directory. Repeated recovery returns identical bytes/digest.
    /// No new SQL schema, general CAS, or accounting release is introduced.
    pub fn f24_cleanup_evidence(&self, key: &RecoveryKey) -> Result<CleanupEvidence, Error> {
        let correlation = self.f24_correlation(key.reservation)?.ok_or(Error::Invalid)?;
        if !key.matches(&correlation)
            || self.recovery_target(correlation.id)? != RecoveryTarget::Released
        {
            return Err(Error::Unresolved);
        }
        let path = self.runs.join(component(correlation.id)?);
        let evidence = collect(&path, correlation)?;
        persist(&path, &evidence)?;
        Ok(evidence)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::f24_receipts::tests::fixture;

    #[test]
    fn partial_release_evidence_stable_and_corruption_fails_closed() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))
            .map_err(|e| e.to_string())?;
        let (manifest, _, o) = fixture(false);
        let id = RunId { incarnation: 7, job: 1 };
        let c = Correlation { version: 1, id, review: [44; 32], manifest, step: o.step,
            reservation: o.reservation, execution: o.ticket_execution, deadline: 120 };
        let intent = ReservationIntent { version: 1, id, review: c.review, allocations: vec![
            NodeAllocation { node: 1, peer_epoch: 1, peer_evidence: [1; 32], pools: vec![(1, 25)] },
            NodeAllocation { node: 2, peer_epoch: 1, peer_evidence: [2; 32], pools: vec![(2, 35)] },
        ] };
        write_intent(dir.path(), &intent).map_err(|e| format!("{e:?}"))?;
        super::super::persist(dir.path(), c.clone()).map_err(|e| format!("{e:?}"))?;
        assert!(collect(dir.path(), c.clone()).is_err());
        let release = ReservationRelease { version: 1, id, review: c.review,
            released: intent.allocations.iter().cloned().rev().map(|allocation| ReleasedAllocation {
                allocation, reservation_absence: [51; 32], grant_absence: [52; 32],
                acquisition_fenced: [53; 32],
            }).collect() };
        let target = dir.path().join(RELEASE);
        let mut file = OpenOptions::new().create_new(true).write(true).mode(0o600)
            .open(&target).map_err(|e| e.to_string())?;
        file.write_all(&serde_json::to_vec(&release).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        file.sync_all().map_err(|e| e.to_string())?;
        let e = collect(dir.path(), c.clone()).map_err(|e| format!("{e:?}"))?;
        persist(dir.path(), &e).map_err(|e| format!("{e:?}"))?;
        let again = collect(dir.path(), c).map_err(|e| format!("{e:?}"))?;
        assert_eq!(e.digest(), again.digest());
        assert_eq!(e.bytes(), again.bytes());
        persist(dir.path(), &again).map_err(|e| format!("{e:?}"))?;
        fs::write(dir.path().join(filename(e.digest())), b"bad").map_err(|e| e.to_string())?;
        assert!(persist(dir.path(), &e).is_err());
        Ok(())
    }
}
