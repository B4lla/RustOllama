//! Worker-owned positive cleanup receipts. A receipt is immutable once
//! committed; neither an ack nor timeout can generate one. Linux only.
use super::{absence_from_evidence, attempt, publish_absence, stop_intent};
use crate::credential_receipts::durable;
use ai_ipc::credential_result::{inference_stop::{Evidence, Scope}, Client, Error as WireError, Hash, Route};
use ai_runtime_llamacpp::rpc_supervisor::{Absence, Participant};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fs::{self, File}, io::{self, Read, Write}, path::{Path, PathBuf}};
use tokio::net::TcpStream;

const NAME: &str = "inference-absence.v1.json";
const LOCK: &str = "inference-absence.lock";
const MAX_BYTES: usize = 2 * 1024 * 1024;
const MAX_ENTRIES: usize = 384;
const MAX_CHALLENGES: usize = 4096;
const MAX_POOLS: usize = 32;

#[derive(Debug)]
pub enum Error {
    Binding, Integrity, Capacity, Recovery, Conflict, Storage(io::Error),
    Directory(durable::Error), Wire(WireError),
}
impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self { Self::Storage(error) }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub installation: Hash,
    pub node: Hash,
    pub coordinator: Hash,
    pub worker: Hash,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    participant: Participant,
    absence: Option<Absence>,
    #[serde(default)]
    allocation: Vec<PoolBytes>,
    #[serde(default)]
    group: Option<super::cleanup::GroupIdentity>,
}
/// Explicit, independently reviewed F20 memory-pool capacity, not OS
/// telemetry. Unified memory must use the same pool on every device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PoolBytes {
    pub pool: u64,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReservationPolicy {
    pub node: u64,
    pub max_active: usize,
    pub pools: Vec<PoolBytes>,
    pub review: Hash,
}

impl ReservationPolicy {
    /// Convert only explicitly reviewed, fresh F20 budgets for one node.
    /// Pool IDs must denote distinct physical allocation domains.
    pub fn from_reviewed_budgets(
        node: u64, max_active: usize,
        budgets: &[ai_runtime_llamacpp::placement_search::Budget],
        now: u64, max_age: u64,
    ) -> Result<Self, Error> {
        if node == 0 || max_active == 0 || max_active > MAX_ENTRIES || max_age == 0
            || budgets.is_empty() || budgets.len() > MAX_POOLS
        { return Err(Error::Binding); }
        let mut ordered = budgets.to_vec();
        ordered.sort_by_key(|b| b.pool);
        let mut pools = Vec::with_capacity(ordered.len());
        let mut h = Sha256::new();
        h.update(b"rustollama.f23.reservation-budget-review.v1");
        h.update(node.to_be_bytes());
        h.update((max_active as u64).to_be_bytes());
        for b in ordered {
            if b.node != node || b.pool == 0 || b.available_bytes == 0 || b.evidence == [0; 32]
                || b.observed_at == 0 || !now.checked_sub(b.observed_at).is_some_and(|age| age <= max_age)
            { return Err(Error::Binding); }
            pools.push(PoolBytes { pool: b.pool, bytes: b.available_bytes });
            h.update(b.pool.to_be_bytes());
            h.update(b.available_bytes.to_be_bytes());
            h.update(b.observed_at.to_be_bytes());
            h.update(b.evidence);
        }
        if !valid_pools(&pools) { return Err(Error::Binding); }
        Ok(Self { node, max_active, pools, review: h.finalize().into() })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReservationStatus {
    pub held: usize,
    pub pools: Vec<PoolBytes>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    version: u8,
    revision: u64,
    identity: Identity,
    entries: Vec<Entry>,
    challenges: Vec<Hash>,
    #[serde(default)]
    policy: Option<ReservationPolicy>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope { digest: Hash, payload: String }

fn receipt_matches(participant: Participant, absence: Absence) -> bool {
    absence_from_evidence(stop_intent(participant), Evidence {
        process_absence: absence.process_absence,
        data_closed: absence.data_closed,
        reservation_release: absence.reservation_release,
    }).is_ok_and(|expected| expected == absence)
}

fn valid_pools(pools: &[PoolBytes]) -> bool {
    !pools.is_empty() && pools.len() <= MAX_POOLS
        && pools.iter().all(|p| p.pool != 0 && p.bytes != 0)
        && pools.windows(2).all(|p| p[0].pool < p[1].pool)
}

fn reservation_status(saved: &Saved) -> Result<ReservationStatus, Error> {
    let policy = saved.policy.as_ref().ok_or(Error::Binding)?;
    if policy.node == 0 || policy.max_active == 0 || policy.max_active > MAX_ENTRIES
        || policy.review == [0; 32] || !valid_pools(&policy.pools)
    { return Err(Error::Integrity); }
    let mut pools: Vec<PoolBytes> = policy.pools.iter().map(|p| PoolBytes { pool: p.pool, bytes: 0 }).collect();
    let mut held = 0usize;
    for (i, entry) in saved.entries.iter().enumerate() {
        if entry.participant.fence.node != policy.node || !valid_pools(&entry.allocation)
            || saved.entries[..i].iter().any(|e| e.participant.reservation == entry.participant.reservation)
        { return Err(Error::Integrity); }
        if entry.absence.is_none() { held += 1; }
        for allocation in &entry.allocation {
            let at = policy.pools.binary_search_by_key(&allocation.pool, |p| p.pool)
                .map_err(|_| Error::Binding)?;
            if allocation.bytes > policy.pools[at].bytes { return Err(Error::Capacity); }
            if entry.absence.is_none() {
                pools[at].bytes = pools[at].bytes.checked_add(allocation.bytes).ok_or(Error::Capacity)?;
                if pools[at].bytes > policy.pools[at].bytes { return Err(Error::Capacity); }
            }
        }
        if let Some(absence) = entry.absence {
            if absence.reservation_release != release_digest(saved.identity, policy, entry)? {
                return Err(Error::Integrity);
            }
        }
    }
    if held > policy.max_active { return Err(Error::Capacity); }
    Ok(ReservationStatus { held, pools })
}

fn release_digest(identity: Identity, policy: &ReservationPolicy, entry: &Entry) -> Result<Hash, Error> {
    let mut h = Sha256::new();
    h.update(b"rustollama.f23.worker-reservation-release.v1");
    h.update(identity.installation);
    h.update(identity.node);
    h.update(identity.coordinator);
    h.update(identity.worker);
    h.update(policy.review);
    h.update(attempt(stop_intent(entry.participant)).map_err(Error::Wire)?);
    for p in &entry.allocation {
        h.update(p.pool.to_be_bytes());
        h.update(p.bytes.to_be_bytes());
    }
    Ok(h.finalize().into())
}

fn validate(saved: &Saved) -> Result<(), Error> {
    let identity = saved.identity;
    if saved.version != 1 || saved.revision == 0
        || [identity.installation, identity.node, identity.coordinator, identity.worker].contains(&[0; 32])
        || identity.coordinator == identity.worker || saved.entries.len() > MAX_ENTRIES
        || saved.challenges.len() > MAX_CHALLENGES
    { return Err(Error::Integrity); }
    let mut challenges = std::collections::BTreeSet::new();
    if saved.challenges.iter().any(|c| *c == [0; 32] || !challenges.insert(*c)) {
        return Err(Error::Integrity);
    }
    for (i, entry) in saved.entries.iter().enumerate() {
        let p = entry.participant;
        if p.expires_at == 0 || attempt(stop_intent(p)).is_err()
            || entry.group.as_ref().is_some_and(|g| !g.valid() || g.participant() != p
                || saved.entries[..i].iter().any(|old| old.group.as_ref().is_some_and(|x| x.path() == g.path())))
            || entry.absence.is_some_and(|a| !receipt_matches(p, a))
            || saved.entries[..i].iter().any(|old| {
                old.participant.fence == p.fence
                    || old.participant.data.zip(p.data).is_some_and(|(a, b)| a.grant == b.grant)
            })
        { return Err(Error::Integrity); }
    }
    if saved.policy.is_some() {
        reservation_status(saved)?;
    } else if saved.entries.iter().any(|e| !e.allocation.is_empty() || e.group.is_some()) {
        return Err(Error::Integrity);
    }
    Ok(())
}

fn read(root: &Path, uid: u32) -> Result<Saved, Error> {
    let file = durable::open_checked(&root.join(NAME), uid, false).map_err(Error::Directory)?;
    let mut raw = Vec::new();
    file.take((MAX_BYTES + 1) as u64).read_to_end(&mut raw)?;
    if raw.len() > MAX_BYTES { return Err(Error::Capacity); }
    let envelope: Envelope = serde_json::from_slice(&raw).map_err(|_| Error::Integrity)?;
    let actual: Hash = Sha256::digest(envelope.payload.as_bytes()).into();
    if actual != envelope.digest { return Err(Error::Integrity); }
    let saved = serde_json::from_str(&envelope.payload).map_err(|_| Error::Integrity)?;
    validate(&saved)?;
    Ok(saved)
}

fn write(root: &Path, uid: u32, saved: &Saved, initial: bool) -> Result<(), Error> {
    validate(saved)?;
    let path = root.join(NAME);
    if !initial { durable::regular(&fs::symlink_metadata(&path)?, uid).map_err(Error::Directory)?; }
    let payload = serde_json::to_string(saved).map_err(|_| Error::Integrity)?;
    let digest: Hash = Sha256::digest(payload.as_bytes()).into();
    let raw = serde_json::to_vec(&Envelope { digest, payload }).map_err(|_| Error::Integrity)?;
    if raw.len() > MAX_BYTES { return Err(Error::Capacity); }
    let mut stage = tempfile::NamedTempFile::new_in(root)?;
    durable::regular(&stage.as_file().metadata()?, uid).map_err(Error::Directory)?;
    stage.write_all(&raw)?;
    stage.as_file().sync_all()?;
    if initial { stage.persist_noclobber(path).map_err(|e| e.error)?; }
    else { stage.persist(path).map_err(|e| e.error)?; }
    File::open(root)?.sync_all()?;
    Ok(())
}

pub struct Store {
    root: PathBuf,
    uid: u32,
    saved: Saved,
    poisoned: bool,
    recovering: bool,
    _lease: File,
}

impl Store {
    pub fn provision(root: &Path, identity: Identity, confirmed: bool) -> Result<Self, Error> {
        Self::provision_inner(root, identity, None, confirmed)
    }

    /// The caller reviews one fixed capacity budget per independent physical
    /// pool, after OS/driver headroom. No automatic expansion from telemetry.
    pub fn provision_managed(root: &Path, identity: Identity, policy: ReservationPolicy,
        confirmed: bool) -> Result<Self, Error> {
        Self::provision_inner(root, identity, Some(policy), confirmed)
    }

    fn provision_inner(root: &Path, identity: Identity, policy: Option<ReservationPolicy>,
        confirmed: bool) -> Result<Self, Error> {
        if !confirmed { return Err(Error::Binding); }
        let (root, uid) = durable::directory(root).map_err(Error::Directory)?;
        let saved = Saved { version: 1, revision: 1, identity, entries: Vec::new(), challenges: Vec::new(), policy };
        validate(&saved)?;
        if fs::symlink_metadata(root.join(NAME)).is_ok() { return Err(Error::Recovery); }
        let lease = durable::lease_named(&root, uid, true, LOCK).map_err(Error::Directory)?;
        write(&root, uid, &saved, true)?;
        Ok(Self { root, uid, saved, poisoned: false, recovering: false, _lease: lease })
    }

    pub fn recover(root: &Path, identity: Identity) -> Result<Self, Error> {
        let (root, uid) = durable::directory(root).map_err(Error::Directory)?;
        let lease = durable::lease_named(&root, uid, false, LOCK).map_err(Error::Directory)?;
        let saved = read(&root, uid)?;
        if saved.identity != identity { return Err(Error::Binding); }
        Ok(Self { root, uid, saved, poisoned: false, recovering: true, _lease: lease })
    }

    /// Product callers must not silently recover a legacy/unmanaged store
    /// or accept a different reviewed capacity configuration.
    pub fn recover_managed(root: &Path, identity: Identity, expected: &ReservationPolicy) -> Result<Self, Error> {
        let store = Self::recover(root, identity)?;
        if store.saved.policy.as_ref() != Some(expected) { return Err(Error::Binding); }
        Ok(store)
    }

    fn healthy(&self) -> Result<(), Error> {
        if self.poisoned { Err(Error::Recovery) } else { Ok(()) }
    }

    fn commit(&mut self, mut next: Saved) -> Result<(), Error> {
        self.healthy()?;
        next.revision = next.revision.checked_add(1).ok_or(Error::Capacity)?;
        validate(&next)?;
        if let Err(error) = write(&self.root, self.uid, &next, false) {
            self.poisoned = true;
            return Err(error);
        }
        self.saved = next;
        Ok(())
    }

    pub fn reservation_status(&self) -> Result<ReservationStatus, Error> {
        self.healthy()?;
        reservation_status(&self.saved)
    }

    /// Recovery never enables launch automatically. The host must fence
    /// old launch authority and resolve all outstanding attempts first.
    pub fn enable_managed_after_recovery(&mut self, prior_launch_fenced: bool) -> Result<(), Error> {
        self.healthy()?;
        if !prior_launch_fenced || self.saved.policy.is_none()
            || self.saved.entries.iter().any(|e| e.absence.is_none())
        { return Err(Error::Recovery); }
        self.recovering = false;
        Ok(())
    }

    /// Reserve exact memory pools BEFORE launch. A failed launch or expired
    /// lease still holds its budget until a positive receipt is committed.
    pub fn reserve(&mut self, participant: Participant, allocation: Vec<PoolBytes>,
        now: u64) -> Result<(), Error> {
        self.reserve_inner(participant, allocation, None, now)
    }

    /// Persist the exact reviewed group with the reservation before any
    /// launch effects. No path reuse, even after positive release.
    pub fn reserve_group(&mut self, participant: Participant, allocation: Vec<PoolBytes>,
        group: &super::cleanup::OwnedGroup, now: u64) -> Result<(), Error> {
        let identity = group.identity();
        if identity.participant() != participant { return Err(Error::Binding); }
        self.reserve_inner(participant, allocation, Some(identity), now)
    }

    fn reserve_inner(&mut self, participant: Participant, allocation: Vec<PoolBytes>,
        group: Option<super::cleanup::GroupIdentity>, now: u64) -> Result<(), Error> {
        self.healthy()?;
        if self.recovering { return Err(Error::Recovery); }
        if self.saved.policy.is_none() || now >= participant.expires_at || !valid_pools(&allocation) {
            return Err(Error::Binding);
        }
        if self.saved.entries.len() >= MAX_ENTRIES { return Err(Error::Capacity); }
        let mut next = self.saved.clone();
        next.entries.push(Entry { participant, absence: None, allocation, group });
        self.commit(next)
    }

    /// Register from the authenticated owned launch boundary before effects.
    /// No duplicate fence or grant can be registered after restart.
    pub fn register(&mut self, participant: Participant) -> Result<(), Error> {
        self.healthy()?;
        if self.saved.entries.len() >= MAX_ENTRIES { return Err(Error::Capacity); }
        let mut next = self.saved.clone();
        if self.saved.policy.is_some() { return Err(Error::Binding); }
        next.entries.push(Entry { participant, absence: None, allocation: Vec::new(), group: None });
        self.commit(next)
    }

    /// The caller must positively verify the actual process tree/launch,
    /// grant closure and reservation return. This only records that evidence.
    pub fn record(&mut self, participant: Participant, absence: Absence) -> Result<(), Error> {
        self.healthy()?;
        if self.saved.policy.is_some() { return Err(Error::Binding); }
        self.record_inner(participant, absence)
    }

    fn record_inner(&mut self, participant: Participant, absence: Absence) -> Result<(), Error> {
        if !receipt_matches(participant, absence) { return Err(Error::Binding); }
        let mut next = self.saved.clone();
        let entry = next.entries.iter_mut().find(|e| e.participant == participant).ok_or(Error::Binding)?;
        if let Some(old) = entry.absence {
            return if old == absence { Ok(()) } else { Err(Error::Conflict) };
        }
        entry.absence = Some(absence);
        self.commit(next)
    }

    /// Persist only observations bound to this exact registered participant.
    /// The caller still supplies a positive reservation-owner receipt.
    pub fn record_observed(
        &mut self, participant: Participant, process: &super::cleanup::ProcessClosed,
        grant: Option<&ai_runtime_llamacpp::rpc_route_ledger::LocalGrantClosed>,
        reservation_release: Hash,
    ) -> Result<Absence, Error> {
        let absence = super::cleanup::compose_absence(participant, process, grant, reservation_release)
            .map_err(|_| Error::Binding)?;
        self.record(participant, absence)?;
        Ok(absence)
    }

    /// One atomic durable transition returns the logical pool capacity AND
    /// stores its exact positive receipt. There is no separate release/write
    /// crash window. Process and local grant observations are mandatory.
    pub fn release_reserved(
        &mut self, participant: Participant, process: &super::cleanup::ProcessClosed,
        grant: Option<&ai_runtime_llamacpp::rpc_route_ledger::LocalGrantClosed>,
    ) -> Result<Absence, Error> {
        self.healthy()?;
        let policy = self.saved.policy.as_ref().ok_or(Error::Binding)?;
        let entry = self.saved.entries.iter().find(|e| e.participant == participant).ok_or(Error::Binding)?;
        let digest = release_digest(self.saved.identity, policy, entry)?;
        let absence = super::cleanup::compose_absence(participant, process, grant, digest)
            .map_err(|_| Error::Binding)?;
        self.record_inner(participant, absence)?;
        Ok(absence)
    }

    pub fn unresolved_group(&self, participant: Participant) -> Result<Option<&super::cleanup::GroupIdentity>, Error> {
        self.healthy()?;
        let entry = self.saved.entries.iter().find(|e| e.participant == participant && e.absence.is_none())
            .ok_or(Error::Binding)?;
        Ok(entry.group.as_ref())
    }

    pub fn unresolved(&self) -> Result<Vec<Participant>, Error> {
        self.healthy()?;
        Ok(self.saved.entries.iter().filter(|e| e.absence.is_none()).map(|e| e.participant).collect())
    }

    pub fn receipt(&self, participant: Participant) -> Result<Option<Absence>, Error> {
        self.healthy()?;
        Ok(self.saved.entries.iter().find(|e| e.participant == participant).ok_or(Error::Binding)?.absence)
    }

    /// Persist the reviewed Stop challenge before it is exposed to the
    /// ephemeral expectation book. A crash cancels the expectation but
    /// cannot make the same challenge reusable for Stop or absence.
    pub(super) fn remember_stop_challenge(&mut self, scope: Scope, participant: Participant) -> Result<(), Error> {
        self.healthy()?;
        let identity = self.saved.identity;
        if self.saved.policy.is_none() || scope.node != identity.node || scope.worker_pin != identity.worker
            || scope.coordinator_pin != identity.coordinator || scope.epoch != participant.fence.peer_epoch
            || scope.attempt != attempt(stop_intent(participant)).map_err(Error::Wire)?
            || scope.challenge == [0; 32] || self.receipt(participant)?.is_some()
        { return Err(Error::Binding); }
        self.remember_challenge(scope.challenge)
    }

    /// An authenticated offer of an already stored absence reserves the
    /// same tombstone namespace as live Stop/Ready offers.
    pub(super) fn remember_absence_offer(&mut self, scope: Scope, participant: Participant) -> Result<(), Error> {
        self.consume_challenge(scope, participant).map(|_| ())
    }

    fn remember_challenge(&mut self, challenge: Hash) -> Result<(), Error> {
        if self.saved.challenges.contains(&challenge) { return Err(Error::Conflict); }
        if self.saved.challenges.len() >= MAX_CHALLENGES { return Err(Error::Capacity); }
        let mut next = self.saved.clone();
        next.challenges.push(challenge);
        self.commit(next)
    }

    fn consume_challenge(&mut self, scope: Scope, participant: Participant) -> Result<Absence, Error> {
        let identity = self.saved.identity;
        if scope.node != identity.node || scope.worker_pin != identity.worker
            || scope.coordinator_pin != identity.coordinator || scope.epoch != participant.fence.peer_epoch
            || scope.attempt != attempt(stop_intent(participant)).map_err(Error::Wire)?
            || scope.challenge == [0; 32]
        { return Err(Error::Binding); }
        let absence = self.receipt(participant)?.ok_or(Error::Recovery)?;
        self.remember_challenge(scope.challenge)?;
        Ok(absence)
    }

    /// Scope comes from independent authenticated control, not the socket.
    /// Consume it durably before I/O. Only stored evidence may be sent.
    /// Fresh reviewed challenges can re-present the exact immutable receipt.
    pub async fn publish(&mut self, scope: Scope, participant: Participant,
        client: &Client, socket: TcpStream, route: Route, timeout_ms: u64,
    ) -> Result<(), Error> {
        let absence = self.consume_challenge(scope, participant)?;
        publish_absence(client, socket, route, scope, participant, absence, timeout_ms)
            .await.map_err(Error::Wire)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ai_runtime_llamacpp::rpc_supervisor::{Fence, RunId};
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn reviewed_budgets_reject_stale_duplicate_and_foreign_node() {
        use ai_runtime_llamacpp::placement_search::Budget;
        let b = Budget { pool: 1, node: 2, available_bytes: 100, evidence: [1; 32], observed_at: 10 };
        assert!(ReservationPolicy::from_reviewed_budgets(2, 1, &[b], 20, 10).is_ok());
        assert!(ReservationPolicy::from_reviewed_budgets(2, 1, &[b], 21, 10).is_err());
        assert!(ReservationPolicy::from_reviewed_budgets(3, 1, &[b], 20, 10).is_err());
        assert!(ReservationPolicy::from_reviewed_budgets(2, 1, &[b, b], 20, 10).is_err());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn managed_capacity_is_held_until_exact_durable_release() {
        let root = tempfile::tempdir().unwrap_or_else(|_| panic!("fixture"));
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700))
            .unwrap_or_else(|_| panic!("permissions"));
        let identity = Identity { installation: [1; 32], node: [2; 32], coordinator: [3; 32], worker: [4; 32] };
        let policy = ReservationPolicy { node: 2, max_active: 2, pools: vec![PoolBytes { pool: 1, bytes: 100 }], review: [8; 32] };
        let p = Participant {
            fence: Fence { run: RunId { incarnation: 1, job: 1 }, node: 2, peer_epoch: 3, generation: 4 },
            reservation: [5; 32], expires_at: 100, data: None,
        };
        let q = Participant { fence: Fence { generation: 5, ..p.fence }, reservation: [6; 32], expires_at: 300, ..p };
        let allocation = vec![PoolBytes { pool: 1, bytes: 70 }];
        let mut store = Store::provision_managed(root.path(), identity, policy.clone(), true)
            .unwrap_or_else(|_| panic!("provision"));
        assert!(store.register(p).is_err());
        assert!(store.reserve(p, allocation.clone(), 10).is_ok());
        let stop_scope = Scope { node: identity.node, coordinator_pin: identity.coordinator, worker_pin: identity.worker,
            epoch: p.fence.peer_epoch, attempt: attempt(stop_intent(p)).unwrap_or_else(|_| panic!("scope")),
            challenge: [11; 32] };
        assert!(store.remember_stop_challenge(stop_scope, p).is_ok());
        assert!(matches!(store.remember_stop_challenge(stop_scope, p), Err(Error::Conflict)));
        assert!(store.reserve(q, allocation.clone(), 110).is_err());
        assert_eq!(store.reservation_status().ok(), Some(ReservationStatus { held: 1, pools: allocation.clone() }));
        let a = Absence { fence: p.fence, reservation: p.reservation, data: None,
            process_absence: [9; 32], data_closed: None, reservation_release: [10; 32] };
        assert!(store.record(p, a).is_err());
        drop(store);
        let mut store = Store::recover_managed(root.path(), identity, &policy)
            .unwrap_or_else(|_| panic!("recover"));
        assert!(store.enable_managed_after_recovery(true).is_err());
        assert!(matches!(store.remember_stop_challenge(stop_scope, p), Err(Error::Conflict)));
        assert!(store.reserve(q, allocation.clone(), 110).is_err());
        let wrong = super::super::cleanup::fixture_process_closed(q);
        assert!(store.release_reserved(p, &wrong, None).is_err());
        let closed = super::super::cleanup::fixture_process_closed(p);
        let receipt = store.release_reserved(p, &closed, None).unwrap_or_else(|_| panic!("release"));
        assert_eq!(store.release_reserved(p, &closed, None).ok(), Some(receipt));
        assert!(matches!(store.consume_challenge(stop_scope, p), Err(Error::Conflict)));
        assert_eq!(store.reservation_status().ok(), Some(ReservationStatus { held: 0, pools: vec![PoolBytes { pool: 1, bytes: 0 }] }));
        drop(store);
        let mut store = Store::recover_managed(root.path(), identity, &policy).unwrap_or_else(|_| panic!("recover"));
        assert_eq!(store.receipt(p).ok(), Some(Some(receipt)));
        assert!(store.enable_managed_after_recovery(false).is_err());
        assert!(store.enable_managed_after_recovery(true).is_ok());
        assert!(store.reserve(Participant { expires_at: 300, ..p }, allocation.clone(), 110).is_err());
        assert!(store.reserve(q, allocation, 110).is_ok());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn immutable_receipt_and_consumed_challenge_survive_restart() {
        let root = tempfile::tempdir().unwrap_or_else(|_| panic!("fixture"));
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700))
            .unwrap_or_else(|_| panic!("permissions"));
        let identity = Identity { installation: [1; 32], node: [2; 32], coordinator: [3; 32], worker: [4; 32] };
        let p = Participant {
            fence: Fence { run: RunId { incarnation: 1, job: 1 }, node: 2, peer_epoch: 3, generation: 4 },
            reservation: [5; 32], expires_at: 100, data: None,
        };
        let a = Absence { fence: p.fence, reservation: p.reservation, data: p.data,
            process_absence: [6; 32], data_closed: None, reservation_release: [7; 32] };
        let scope = Scope { node: identity.node, coordinator_pin: identity.coordinator, worker_pin: identity.worker,
            epoch: p.fence.peer_epoch, attempt: attempt(stop_intent(p)).unwrap_or_else(|_| panic!("scope")),
            challenge: [8; 32] };
        let mut store = Store::provision(root.path(), identity, true).unwrap_or_else(|_| panic!("provision"));
        assert!(store.register(p).is_ok());
        assert!(store.consume_challenge(scope, p).is_err());
        assert_eq!(store.unresolved().ok(), Some(vec![p]));
        assert!(store.record(p, a).is_ok());
        assert!(store.record(p, a).is_ok());
        assert!(matches!(store.record(p, Absence { process_absence: [9; 32], ..a }), Err(Error::Conflict)));
        assert_eq!(store.consume_challenge(scope, p).ok(), Some(a));
        drop(store);
        let mut store = Store::recover(root.path(), identity).unwrap_or_else(|_| panic!("recover"));
        assert_eq!(store.receipt(p).ok(), Some(Some(a)));
        assert!(matches!(store.consume_challenge(scope, p), Err(Error::Conflict)));
        assert_eq!(store.consume_challenge(Scope { challenge: [10; 32], ..scope }, p).ok(), Some(a));
        assert!(store.register(p).is_err());
    }
}
