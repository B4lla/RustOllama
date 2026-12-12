//! Append-only acquisition records in the existing F20 private attempt directory.
//! Handles are correlation evidence only; never restore them as live leases.
use super::*;
use crate::rpc_supervisor::Participant;
use ai_node_agent::control::{DataLease, MemoryLease, Objective};
use std::collections::BTreeMap;

pub mod recovery;

const PREFIX: &str = "f24-lease-";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub version: u16,
    pub id: RunId,
    pub reservation: crate::distributed::Digest,
    pub node: u64,
    pub memory: MemoryLease,
    pub data: Option<DataLease>,
    pub participant: Option<Participant>,
}

impl Entry {
    fn stage(&self) -> u8 {
        if self.participant.is_some() { 3 }
        else if self.data.is_some() { 2 } else { 1 }
    }
    fn valid(&self, correlation: &Correlation, intent: &ReservationIntent) -> bool {
        let m = self.memory;
        let r = m.request;
        let Some(a) = intent.allocations.iter().find(|a| a.node == self.node) else {
            return false;
        };
        if self.version != 1 || self.id != correlation.id
            || self.reservation != correlation.reservation
            || r.incarnation != self.id.incarnation || r.job != self.id.job
            || r.review != intent.review || m.session.peer != a.peer_evidence
            || m.session.epoch != a.peer_epoch || m.generation == 0
            || r.pool == 0 || r.bytes == 0 || a.pools.as_slice() != [(r.pool, r.bytes)]
            || r.expires_at == 0 || r.expires_at > correlation.deadline
        {
            return false;
        }
        if let Some(d) = self.data {
            if d.session != m.session || d.route == 0 || d.generation == 0
                || d.objective != Objective::Activations || d.expires_at != r.expires_at {
                return false;
            }
        }
        if let Some(p) = self.participant {
            let Some(d) = self.data else { return false; };
            let Some(g) = p.data else { return false; };
            if p.fence.run != self.id || p.fence.node != self.node
                || p.fence.peer_epoch != m.session.epoch || p.fence.generation != m.generation
                || p.reservation == [0; 32] || p.expires_at != r.expires_at
                || g.link != d.route || [g.route_evidence, g.grant, g.isolation_review]
                    .into_iter().any(|e| e == [0; 32])
            {
                return false;
            }
        }
        true
    }
    fn follows(&self, previous: &Entry) -> bool {
        self.stage() == previous.stage() + 1
            && self.id == previous.id && self.reservation == previous.reservation
            && self.node == previous.node && self.memory == previous.memory
            && (previous.data.is_none() || self.data == previous.data)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    entry: Entry,
    sha256: [u8; 32],
}
fn checksum(entry: &Entry) -> Result<[u8; 32], Error> {
    Ok(Sha256::digest(serde_json::to_vec(entry).map_err(|_| Error::Invalid)?).into())
}
fn filename(node: u64, stage: u8) -> String {
    format!("{PREFIX}{node}-{stage}.json")
}
fn read(path: &Path) -> Result<Entry, Error> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.permissions().mode() & 0o077 != 0 {
        return Err(Error::Invalid);
    }
    let mut bytes = Vec::new();
    File::open(path)?.take(MAX_MARKER_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_MARKER_BYTES { return Err(Error::Limit); }
    let env: Envelope = serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)?;
    if env.sha256 != checksum(&env.entry)? { return Err(Error::Invalid); }
    Ok(env.entry)
}

/// Every planned allocation remains in the intent, including nodes for which
/// no handle was durably recorded. Recovery must fence ALL of them.
#[derive(Debug, Clone)]
pub struct History {
    pub correlation: Correlation,
    pub intent: ReservationIntent,
    /// Latest known acquisition stage for each remote node, sorted by node.
    pub entries: Vec<Entry>,
}

pub(super) fn history(path: &Path, id: RunId) -> Result<Option<History>, Error> {
    let correlation = inspect(path, id)?;
    let mut records = BTreeMap::new();
    let mut count = 0;
    for file in fs::read_dir(path)? {
        let file = file?;
        let name = file.file_name();
        let name = name.to_str().ok_or(Error::Invalid)?;
        if !name.starts_with(PREFIX) { continue; }
        count += 1;
        if count > 3 * crate::rpc_supervisor::MAX_NODES { return Err(Error::Limit); }
        let entry = read(&file.path())?;
        if name != filename(entry.node, entry.stage()) || correlation.is_none()
            || records.insert((entry.node, entry.stage()), entry).is_some() {
            return Err(Error::Invalid);
        }
    }
    let Some(correlation) = correlation else { return Ok(None); };
    let intent = inspect_intent(path, id)?;
    let mut latest: BTreeMap<u64, Entry> = BTreeMap::new();
    for ((node, stage), entry) in records {
        if !entry.valid(&correlation, &intent) { return Err(Error::Invalid); }
        match latest.get(&node) {
            None if stage == 1 => {}
            Some(previous) if entry.follows(previous) => {}
            _ => return Err(Error::Invalid),
        }
        latest.insert(node, entry);
    }
    Ok(Some(History { correlation, intent, entries: latest.into_values().collect() }))
}

pub(in crate::rpc_store) fn inspect_if_bound(path: &Path, id: RunId) -> Result<(), Error> {
    history(path, id).map(|_| ())
}

fn append(path: &Path, entry: Entry) -> Result<(), Error> {
    no_journal(path)?;
    let h = history(path, entry.id)?.ok_or(Error::Invalid)?;
    if !entry.valid(&h.correlation, &h.intent) { return Err(Error::Invalid); }
    match h.entries.iter().find(|e| e.node == entry.node) {
        None if entry.stage() == 1 => {}
        Some(previous) if *previous == entry => {
            // A previous attempt could have failed after rename, before sync.
            File::open(path.join(filename(entry.node, entry.stage())))?.sync_all()?;
            File::open(path)?.sync_all()?;
            return Ok(());
        }
        Some(previous) if entry.follows(previous) => {}
        _ => return Err(Error::Invalid),
    }
    let sha256 = checksum(&entry)?;
    let bytes = serde_json::to_vec(&Envelope { entry, sha256 }).map_err(|_| Error::Invalid)?;
    if bytes.len() > MAX_MARKER_BYTES { return Err(Error::Limit); }
    let mut file = tempfile::NamedTempFile::new_in(path)?;
    file.write_all(&bytes)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(path.join(filename(entry.node, entry.stage())))
        .map_err(|e| e.error)?;
    File::open(path)?.sync_all()?;
    Ok(())
}

impl PendingRun<'_> {
    fn record_f24_lease(&self, node: u64, memory: MemoryLease, data: Option<DataLease>,
        participant: Option<Participant>) -> Result<(), Error> {
        let id = self.plan.id();
        if node == self.plan.expected().coordinator
            || data.is_some_and(|d| !self.plan.expected().links.iter()
                .any(|l| l.remote == node && l.id == d.route
                    && participant.is_none_or(|p| p.data.is_some_and(|g| g.route_evidence == l.route_evidence))))
        {
            return Err(Error::Invalid);
        }
        let c = inspect(&self.path, id)?.ok_or(Error::Invalid)?;
        append(&self.path, Entry { version: 1, id, reservation: c.reservation,
            node, memory, data, participant })
    }
    pub fn record_f24_memory(&self, node: u64, memory: MemoryLease) -> Result<(), Error> {
        self.record_f24_lease(node, memory, None, None)
    }
    pub fn record_f24_data(&self, node: u64, memory: MemoryLease, data: DataLease) -> Result<(), Error> {
        self.record_f24_lease(node, memory, Some(data), None)
    }
    pub fn record_f24_remote(&self, node: u64, memory: MemoryLease, data: DataLease,
        participant: Participant) -> Result<(), Error> {
        self.record_f24_lease(node, memory, Some(data), Some(participant))
    }
}

impl RunStore {
    pub fn f24_lease_history(&self, id: RunId) -> Result<History, Error> {
        history(&self.runs.join(component(id)?), id)?.ok_or(Error::Invalid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ai_node_agent::control::{MemoryRequest, Session};
    use crate::f24_receipts::tests::fixture;

    #[test]
    fn acquisition_prefix_survives_partial_failure_and_rejects_rebinding() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))
            .map_err(|e| e.to_string())?;
        let (manifest, _, observation) = fixture(false);
        let id = RunId { incarnation: 7, job: 1 };
        let c = Correlation { version: 1, id, review: [44; 32], manifest,
            step: observation.step, reservation: observation.reservation,
            execution: observation.ticket_execution, deadline: 120 };
        let intent = ReservationIntent { version: 1, id, review: c.review, allocations: vec![
            NodeAllocation { node: 1, peer_epoch: 1, peer_evidence: [1; 32], pools: vec![(1, 25)] },
            NodeAllocation { node: 2, peer_epoch: 2, peer_evidence: [2; 32], pools: vec![(2, 35)] },
        ] };
        write_intent(dir.path(), &intent).map_err(|e| format!("{e:?}"))?;
        persist(dir.path(), c.clone()).map_err(|e| format!("{e:?}"))?;
        let memory = MemoryLease { session: Session { peer: [2; 32], epoch: 2 },
            request: MemoryRequest { incarnation: 7, job: 1, review: c.review, pool: 2,
                bytes: 35, expires_at: 110 }, generation: 3 };
        let first = Entry { version: 1, id, reservation: c.reservation, node: 2,
            memory, data: None, participant: None };
        let data = DataLease { session: memory.session, route: 9, objective: Objective::Activations,
            generation: 4, expires_at: 110 };
        let second = Entry { data: Some(data), ..first };
        assert!(append(dir.path(), second).is_err());
        append(dir.path(), first).map_err(|e| format!("{e:?}"))?;
        assert_eq!(history(dir.path(), id).map_err(|e| format!("{e:?}"))?
            .ok_or("missing history")?.entries, vec![first]);
        assert!(append(dir.path(), Entry { memory: MemoryLease { generation: 99, ..memory }, ..second }).is_err());
        append(dir.path(), second).map_err(|e| format!("{e:?}"))?;
        append(dir.path(), second).map_err(|e| format!("{e:?}"))?;
        let h = history(dir.path(), id).map_err(|e| format!("{e:?}"))?.ok_or("missing history")?;
        assert_eq!(h.entries, vec![second]);
        assert_eq!(h.intent.allocations.len(), 2);
        fs::remove_file(dir.path().join(filename(2, 1))).map_err(|e| e.to_string())?;
        assert!(history(dir.path(), id).is_err());
        Ok(())
    }
}
