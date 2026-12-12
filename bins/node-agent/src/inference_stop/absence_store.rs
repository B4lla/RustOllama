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
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    version: u8,
    revision: u64,
    identity: Identity,
    entries: Vec<Entry>,
    challenges: Vec<Hash>,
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
            || entry.absence.is_some_and(|a| !receipt_matches(p, a))
            || saved.entries[..i].iter().any(|old| {
                old.participant.fence == p.fence
                    || old.participant.data.zip(p.data).is_some_and(|(a, b)| a.grant == b.grant)
            })
        { return Err(Error::Integrity); }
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
    _lease: File,
}

impl Store {
    pub fn provision(root: &Path, identity: Identity, confirmed: bool) -> Result<Self, Error> {
        if !confirmed { return Err(Error::Binding); }
        let (root, uid) = durable::directory(root).map_err(Error::Directory)?;
        let saved = Saved { version: 1, revision: 1, identity, entries: Vec::new(), challenges: Vec::new() };
        validate(&saved)?;
        if fs::symlink_metadata(root.join(NAME)).is_ok() { return Err(Error::Recovery); }
        let lease = durable::lease_named(&root, uid, true, LOCK).map_err(Error::Directory)?;
        write(&root, uid, &saved, true)?;
        Ok(Self { root, uid, saved, poisoned: false, _lease: lease })
    }

    pub fn recover(root: &Path, identity: Identity) -> Result<Self, Error> {
        let (root, uid) = durable::directory(root).map_err(Error::Directory)?;
        let lease = durable::lease_named(&root, uid, false, LOCK).map_err(Error::Directory)?;
        let saved = read(&root, uid)?;
        if saved.identity != identity { return Err(Error::Binding); }
        Ok(Self { root, uid, saved, poisoned: false, _lease: lease })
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

    /// Register from the authenticated owned launch boundary before effects.
    /// No duplicate fence or grant can be registered after restart.
    pub fn register(&mut self, participant: Participant) -> Result<(), Error> {
        self.healthy()?;
        if self.saved.entries.len() >= MAX_ENTRIES { return Err(Error::Capacity); }
        let mut next = self.saved.clone();
        next.entries.push(Entry { participant, absence: None });
        self.commit(next)
    }

    /// The caller must positively verify the actual process tree/launch,
    /// grant closure and reservation return. This only records that evidence.
    pub fn record(&mut self, participant: Participant, absence: Absence) -> Result<(), Error> {
        self.healthy()?;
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

    pub fn unresolved(&self) -> Result<Vec<Participant>, Error> {
        self.healthy()?;
        Ok(self.saved.entries.iter().filter(|e| e.absence.is_none()).map(|e| e.participant).collect())
    }

    pub fn receipt(&self, participant: Participant) -> Result<Option<Absence>, Error> {
        self.healthy()?;
        Ok(self.saved.entries.iter().find(|e| e.participant == participant).ok_or(Error::Binding)?.absence)
    }

    fn consume_challenge(&mut self, scope: Scope, participant: Participant) -> Result<Absence, Error> {
        let identity = self.saved.identity;
        if scope.node != identity.node || scope.worker_pin != identity.worker
            || scope.coordinator_pin != identity.coordinator || scope.epoch != participant.fence.peer_epoch
            || scope.attempt != attempt(stop_intent(participant)).map_err(Error::Wire)?
            || scope.challenge == [0; 32]
        { return Err(Error::Binding); }
        let absence = self.receipt(participant)?.ok_or(Error::Recovery)?;
        if self.saved.challenges.contains(&scope.challenge) { return Err(Error::Conflict); }
        if self.saved.challenges.len() >= MAX_CHALLENGES { return Err(Error::Capacity); }
        let mut next = self.saved.clone();
        next.challenges.push(scope.challenge);
        self.commit(next)?;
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
