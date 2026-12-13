//! Crash-durable coordinator routing metadata for exact F20 stops.
//! No automatic dispatch, secrets, process absence or rollback protection.
use super::{attempt, stop_intent};
use crate::credential_receipts::durable;
use ai_ipc::credential_result::Hash;
use ai_runtime_llamacpp::rpc_supervisor::Participant;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

const NAME: &str = "inference-stop-mappings.v1.json";
const LOCK: &str = "inference-stop-mappings.lock";
const MAX_BYTES: usize = 2 * 1024 * 1024;
const MAX_CHALLENGES: usize = 4096;
const MAX_ENTRIES: usize = 384;

#[derive(Debug)]
pub enum Error {
    Binding,
    Integrity,
    Capacity,
    Recovery,
    Storage(io::Error),
    Directory(durable::Error),
}
impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self { Self::Storage(error) }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mapping {
    pub node: Hash,
    pub pin: Hash,
    pub participant: Participant,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    version: u8,
    revision: u64,
    installation: Hash,
    coordinator: Hash,
    max: usize,
    entries: Vec<Mapping>,
    #[serde(default)]
    challenges: Vec<Hash>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope { digest: Hash, payload: String }

fn validate(saved: &Saved) -> Result<(), Error> {
    if saved.version != 1 || saved.revision == 0
        || saved.installation == [0; 32] || saved.coordinator == [0; 32]
        || saved.max == 0 || saved.max > MAX_ENTRIES || saved.entries.len() > saved.max
    {
        return Err(Error::Integrity);
    }
    let mut challenges = std::collections::BTreeSet::new();
    if saved.challenges.len() > MAX_CHALLENGES || saved.challenges.iter().any(|c| {
        *c == [0;32] || !challenges.insert(*c)
    }) { return Err(Error::Integrity); }
    for (i, entry) in saved.entries.iter().enumerate() {
        let p = entry.participant;
        if entry.node == [0; 32] || entry.pin == [0; 32] || entry.pin == saved.coordinator
            || p.expires_at == 0 || attempt(stop_intent(p)).is_err()
            || saved.entries[..i].iter().any(|old| {
                old.participant.fence == p.fence
                    || old.participant.data.zip(p.data).is_some_and(|(a, b)| a.grant == b.grant)
                    || (old.node == entry.node && old.pin != entry.pin)
                    || (old.node != entry.node && old.pin == entry.pin)
            })
        {
            return Err(Error::Integrity);
        }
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
    if !initial {
        durable::regular(&fs::symlink_metadata(&path)?, uid).map_err(Error::Directory)?;
    }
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

/// Use the OS CSPRNG; no fallback to time, counter or peer-provided data.
pub fn fresh_challenge() -> Result<Hash, Error> {
    let mut challenge = [0;32];
    getrandom::fill(&mut challenge).map_err(|_| Error::Binding)?;
    if challenge == [0;32] { return Err(Error::Binding); }
    Ok(challenge)
}

pub struct Store {
    root: PathBuf,
    uid: u32,
    saved: Saved,
    poisoned: bool,
    _lease: File,
}

impl Store {
    pub fn provision(root: &Path, installation: Hash, coordinator: Hash,
        max: usize, confirmed: bool) -> Result<Self, Error> {
        if !confirmed { return Err(Error::Binding); }
        let (root, uid) = durable::directory(root).map_err(Error::Directory)?;
        let saved = Saved { version: 1, revision: 1, installation, coordinator, max, entries: Vec::new(), challenges: Vec::new() };
        validate(&saved)?;
        if fs::symlink_metadata(root.join(NAME)).is_ok() { return Err(Error::Recovery); }
        let lease = durable::lease_named(&root, uid, true, LOCK).map_err(Error::Directory)?;
        write(&root, uid, &saved, true)?;
        Ok(Self { root, uid, saved, poisoned: false, _lease: lease })
    }

    pub fn recover(root: &Path, installation: Hash, coordinator: Hash) -> Result<Self, Error> {
        let (root, uid) = durable::directory(root).map_err(Error::Directory)?;
        let lease = durable::lease_named(&root, uid, false, LOCK).map_err(Error::Directory)?;
        let saved = read(&root, uid)?;
        if saved.installation != installation || saved.coordinator != coordinator {
            return Err(Error::Binding);
        }
        Ok(Self { root, uid, saved, poisoned: false, _lease: lease })
    }

    pub fn matches(&self, installation: Hash, coordinator: Hash) -> bool {
        !self.poisoned && self.saved.installation == installation && self.saved.coordinator == coordinator
    }

    pub fn max(&self) -> usize { self.saved.max }

    pub fn entries(&self) -> Result<&[Mapping], Error> {
        if self.poisoned { return Err(Error::Recovery); }
        Ok(&self.saved.entries)
    }

    pub fn challenge_used(&self, challenge: Hash) -> Result<bool, Error> {
        if self.poisoned { return Err(Error::Recovery); }
        Ok(self.saved.challenges.contains(&challenge))
    }

    /// Shared tombstones across Stop, Ready and absence. Reserve before
    /// any network await. A failed send or restart never makes it reusable.
    pub fn remember_challenge(&mut self, challenge: Hash) -> Result<(), Error> {
        if self.poisoned { return Err(Error::Recovery); }
        if challenge == [0;32] || self.saved.challenges.contains(&challenge) { return Err(Error::Binding); }
        if self.saved.challenges.len() >= MAX_CHALLENGES { return Err(Error::Capacity); }
        let mut next = self.saved.clone();
        next.challenges.push(challenge);
        self.commit(next)
    }

    fn commit(&mut self, mut next: Saved) -> Result<(), Error> {
        next.revision = next.revision.checked_add(1).ok_or(Error::Capacity)?;
        validate(&next)?;
        if let Err(error) = write(&self.root, self.uid, &next, false) {
            self.poisoned = true;
            return Err(error);
        }
        self.saved = next;
        Ok(())
    }

    /// Append before the participant is exposed to launch. Never remove
    /// tombstones or interpret the mapping as permission to send a Stop.
    pub fn append(&mut self, mapping: Mapping) -> Result<(), Error> {
        if self.poisoned { return Err(Error::Recovery); }
        if self.saved.entries.len() >= self.saved.max { return Err(Error::Capacity); }
        let mut next = self.saved.clone();
        next.entries.push(mapping);
        self.commit(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ai_runtime_llamacpp::rpc_supervisor::{Fence, RunId};
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test(flavor = "current_thread")]
    async fn exact_mapping_survives_restart_and_rejects_reuse() {
        let root = tempfile::tempdir().unwrap_or_else(|_| panic!("fixture"));
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700))
            .unwrap_or_else(|_| panic!("permissions"));
        let m = Mapping {
            node: [3; 32], pin: [4; 32],
            participant: Participant {
                fence: Fence { run: RunId { incarnation: 1, job: 1 }, node: 2, peer_epoch: 3, generation: 4 },
                reservation: [5; 32], expires_at: 100, data: None,
            },
        };
        let mut store = Store::provision(root.path(), [1; 32], [2; 32], 2, true)
            .unwrap_or_else(|_| panic!("provision"));
        assert!(store.append(m).is_ok());
        assert!(store.append(m).is_err());
        assert!(store.remember_challenge([7;32]).is_ok());
        assert!(store.remember_challenge([7;32]).is_err());
        assert!(store.remember_challenge([0;32]).is_err());
        assert!(Store::recover(root.path(), [1; 32], [2; 32]).is_err());
        drop(store);
        assert!(Store::recover(root.path(), [9; 32], [2; 32]).is_err());
        let mut store = Store::recover(root.path(), [1; 32], [2; 32])
            .unwrap_or_else(|_| panic!("recover"));
        assert_eq!(store.entries().ok(), Some([m].as_slice()));
        assert_eq!(store.challenge_used([7;32]).ok(), Some(true));
        assert!(store.remember_challenge([7;32]).is_err());
        assert!(store.remember_challenge([8;32]).is_ok());
    }
}
