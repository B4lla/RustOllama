//! Principal-local persistent identity registry for the credential control
//! plane. Linux private directory + exclusive lease, crash recovery only.
//! No trust-on-first-use, pairing codes from the wire, CA issuance, or grant
//! authorization. The operator reviews both pins out of band. Protect this
//! directory against backup rollback independently; the digest is not a MAC.
use crate::{control::{self, Coordinator, Heartbeat, Session}, credential_receipts::durable};
use ai_ipc::credential_result::{Hash, control::{Proof, Proposal, Purpose}};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fs::{self, File}, io::{self, Read, Write}, path::{Path, PathBuf}};

const NAME: &str = "credential-pairing.v2.json";
const LOCK: &str = "credential-pairing.lock";
const MAX_PEERS: usize = 256;
const MAX_BYTES: usize = 1024 * 1024;

#[derive(Debug)]
pub enum Error { Scope, Integrity, Recovery, Capacity, Entropy, Storage(io::Error),
    Directory(durable::Error), Control(control::Error), Wire(ai_ipc::credential_result::Error) }
impl From<io::Error> for Error { fn from(e: io::Error) -> Self { Self::Storage(e) } }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum State { Paired, Active, Suspended, Revoking, Revoked }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity { pub node: Hash, pub pin: Hash, pub epoch: u64, pub state: State }
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Peer { identity: Identity, sequence: u64 }
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved { version: u8, installation: Hash, coordinator: Hash, revision: u64, floor: u64, peers: Vec<Peer> }
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope { digest: Hash, payload: String }

fn validate(s: &Saved) -> Result<(), Error> {
    if s.version != 2 || s.installation == [0;32] || s.coordinator == [0;32] || s.revision == 0 || s.peers.len() > MAX_PEERS {
        return Err(Error::Integrity);
    }
    let mut ids = std::collections::BTreeSet::new();
    let mut pins = std::collections::BTreeSet::new();
    for p in &s.peers {
        let i = p.identity;
        if i.node == [0;32] || i.pin == [0;32] || i.pin == s.coordinator
            || !ids.insert(i.node) || !pins.insert(i.pin) || i.epoch > s.floor
            || (i.state == State::Paired && (i.epoch != 0 || p.sequence != 0))
            || (i.state == State::Active && i.epoch == 0)
            || (i.epoch == 0 && p.sequence != 0) { return Err(Error::Integrity); }
    }
    Ok(())
}
fn read(root: &Path, uid: u32) -> Result<Saved, Error> {
    let f = durable::open_checked(&root.join(NAME), uid, false).map_err(Error::Directory)?;
    let mut bytes = Vec::new();
    f.take((MAX_BYTES + 1) as u64).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_BYTES { return Err(Error::Capacity); }
    let env: Envelope = serde_json::from_slice(&bytes).map_err(|_| Error::Integrity)?;
    let digest: Hash = Sha256::digest(env.payload.as_bytes()).into();
    if env.digest != digest { return Err(Error::Integrity); }
    let s = serde_json::from_str(&env.payload).map_err(|_| Error::Integrity)?;
    validate(&s)?;
    Ok(s)
}
fn write(root: &Path, uid: u32, s: &Saved, initial: bool) -> Result<(), Error> {
    validate(s)?;
    let path = root.join(NAME);
    if !initial { durable::regular(&fs::symlink_metadata(&path)?, uid).map_err(Error::Directory)?; }
    let payload = serde_json::to_string(s).map_err(|_| Error::Integrity)?;
    let digest = Sha256::digest(payload.as_bytes()).into();
    let bytes = serde_json::to_vec(&Envelope { digest, payload }).map_err(|_| Error::Integrity)?;
    if bytes.len() > MAX_BYTES { return Err(Error::Capacity); }
    let mut temp = tempfile::NamedTempFile::new_in(root)?;
    durable::regular(&temp.as_file().metadata()?, uid).map_err(Error::Directory)?;
    temp.write_all(&bytes)?;
    temp.as_file().sync_all()?;
    if initial { temp.persist_noclobber(path).map_err(|e| e.error)?; }
    else { temp.persist(path).map_err(|e| e.error)?; }
    File::open(root)?.sync_all()?;
    Ok(())
}

/// Linear host-side proposal. Every completion also requires a fresh mTLS
/// Proof for this exact random challenge. It cannot be decoded from the wire.
pub struct Pending { proposal: Proposal, revision: u64 }
impl Pending { pub fn proposal(&self) -> Proposal { self.proposal } }

pub struct Registry {
    root: PathBuf, uid: u32, saved: Saved, poisoned: bool,
    // Independent authenticated heartbeat, never restored from disk.
    verified: std::collections::BTreeMap<Hash, (u64, u64)>,
    _lease: File,
}
impl Registry {
    pub fn provision(root: &Path, installation: Hash, coordinator: Hash, confirmed: bool) -> Result<Self, Error> {
        if !confirmed { return Err(Error::Scope); }
        let (root, uid) = durable::directory(root).map_err(Error::Directory)?;
        let saved = Saved { version: 2, installation, coordinator, revision: 1, floor: 0, peers: Vec::new() };
        validate(&saved)?;
        if fs::symlink_metadata(root.join(NAME)).is_ok() || fs::symlink_metadata(root.join("credential-pairing.v1.json")).is_ok() { return Err(Error::Recovery); }
        let lock = durable::lease_named(&root, uid, true, LOCK).map_err(Error::Directory)?;
        write(&root, uid, &saved, true)?;
        Ok(Self { root, uid, saved, poisoned: false, verified: Default::default(), _lease: lock })
    }
    pub fn recover(root: &Path, installation: Hash, coordinator: Hash) -> Result<Self, Error> {
        let (root, uid) = durable::directory(root).map_err(Error::Directory)?;
        let lock = durable::lease_named(&root, uid, false, LOCK).map_err(Error::Directory)?;
        let saved = read(&root, uid)?;
        if saved.installation != installation || saved.coordinator != coordinator { return Err(Error::Scope); }
        let mut this = Self { root, uid, saved, poisoned: false, verified: Default::default(), _lease: lock };
        let mut next = this.saved.clone();
        for p in &mut next.peers {
            if p.identity.state == State::Active { p.identity.state = State::Suspended; }
        }
        this.commit(next)?;
        Ok(this)
    }
    fn healthy(&self) -> Result<(), Error> {
        if self.poisoned { Err(Error::Recovery) } else { Ok(()) }
    }
    fn commit(&mut self, mut next: Saved) -> Result<(), Error> {
        self.healthy()?;
        next.revision = self.saved.revision.checked_add(1).ok_or(Error::Capacity)?;
        if let Err(e) = write(&self.root, self.uid, &next, false) {
            self.poisoned = true;
            return Err(e);
        }
        self.saved = next;
        Ok(())
    }
    fn peer(&self, node: Hash) -> Result<&Peer, Error> {
        self.healthy()?;
        self.saved.peers.iter().find(|p| p.identity.node == node).ok_or(Error::Scope)
    }
    pub fn identity(&self, node: Hash) -> Result<Identity, Error> { Ok(self.peer(node)?.identity) }
    pub fn coordinator_pin(&self) -> Hash { self.saved.coordinator }
    pub fn installation(&self) -> Hash { self.saved.installation }
    fn pending(&self, node: Hash, pin: Hash, epoch: u64, sequence: u64,
        purpose: Purpose) -> Result<Pending, Error> {
        self.healthy()?;
        let mut challenge = [0;32];
        getrandom::fill(&mut challenge).map_err(|_| Error::Entropy)?;
        if challenge == [0;32] { return Err(Error::Entropy); }
        Ok(Pending { proposal: Proposal { coordinator_pin: self.saved.coordinator,
            worker_pin: pin, node, challenge, epoch, sequence, purpose },
            revision: self.saved.revision })
    }
    fn verify(&self, pending: Pending, proof: Proof, purpose: Purpose) -> Result<Proposal, Error> {
        self.healthy()?;
        let p = pending.proposal;
        if pending.revision != self.saved.revision || p.purpose != purpose
            || p.coordinator_pin != self.saved.coordinator { return Err(Error::Scope); }
        proof.consume(p).map_err(Error::Wire)?;
        Ok(p)
    }

    /// Explicit local review of stable node ID and SPKI. A previously used
    /// node or pin (including revoked peers) cannot be re-enrolled.
    pub fn prepare_pair(&self, node: Hash, pin: Hash, confirmed: bool) -> Result<Pending, Error> {
        self.healthy()?;
        if !confirmed || node == [0;32] || pin == [0;32] || pin == self.saved.coordinator
            || self.saved.peers.iter().any(|p| p.identity.node == node || p.identity.pin == pin) {
            return Err(Error::Scope);
        }
        if self.saved.peers.len() >= MAX_PEERS { return Err(Error::Capacity); }
        self.pending(node, pin, 0, 0, Purpose::Pair)
    }
    pub fn finish_pair(&mut self, pending: Pending, proof: Proof) -> Result<Identity, Error> {
        let p = self.verify(pending, proof, Purpose::Pair)?;
        let identity = Identity { node: p.node, pin: p.worker_pin, epoch: 0, state: State::Paired };
        let mut next = self.saved.clone();
        next.peers.push(Peer { identity, sequence: 0 });
        self.commit(next)?;
        Ok(identity)
    }

    /// A recovered/suspended node requires explicit positive reconciliation
    /// by the host. A fresh epoch is reserved durably before exposure.
    pub fn prepare_open(&self, control: &Coordinator, node: Hash,
        reconciled: bool) -> Result<Pending, Error> {
        let i = self.identity(node)?;
        if !(i.state == State::Paired || (i.state == State::Suspended && reconciled)) {
            return Err(Error::Recovery);
        }
        let epoch = self.saved.floor.max(control.credential_epoch_floor())
            .checked_add(1).ok_or(Error::Capacity)?;
        self.pending(node, i.pin, epoch, 0, Purpose::Open)
    }
    pub fn finish_open(&mut self, control: &mut Coordinator, pending: Pending,
        proof: Proof, now: u64) -> Result<Session, Error> {
        let p = self.verify(pending, proof, Purpose::Open)?;
        if p.epoch <= self.saved.floor || p.epoch <= control.credential_epoch_floor() {
            return Err(Error::Recovery);
        }
        control.tick(now).map_err(Error::Control)?;
        control.restore_credential_peer(p.worker_pin).map_err(Error::Control)?;
        let mut next = self.saved.clone();
        next.floor = p.epoch;
        let peer = next.peers.iter_mut().find(|peer| peer.identity.node == p.node).ok_or(Error::Scope)?;
        peer.identity.epoch = p.epoch;
        peer.identity.state = State::Active;
        peer.sequence = 0;
        self.commit(next)?;
        match control.open_credential_epoch(p.worker_pin, p.epoch) {
            Ok(session) => Ok(session),
            Err(error) => {
                self.suspend(p.node, p.epoch)?;
                Err(Error::Control(error))
            }
        }
    }
    pub fn active(&self, node: Hash, session: Session) -> Result<(), Error> {
        let i = self.identity(node)?;
        if i.state != State::Active || i.pin != session.peer || i.epoch != session.epoch {
            return Err(Error::Scope);
        }
        Ok(())
    }
    pub fn verified_deadline(&self, node: Hash, session: Session, now: u64) -> Result<u64, Error> {
        self.active(node, session)?;
        let (epoch, until) = self.verified.get(&node).copied().ok_or(Error::Scope)?;
        if epoch != session.epoch || now >= until { return Err(Error::Scope); }
        Ok(until)
    }

    pub fn prepare_heartbeat(&self, node: Hash, session: Session) -> Result<Pending, Error> {
        self.active(node, session)?;
        let sequence = self.peer(node)?.sequence.checked_add(1).ok_or(Error::Capacity)?;
        self.pending(node, session.peer, session.epoch, sequence, Purpose::Heartbeat)
    }
    pub fn finish_heartbeat(&mut self, control: &mut Coordinator, pending: Pending,
        proof: Proof, now: u64) -> Result<(), Error> {
        let p = self.verify(pending, proof, Purpose::Heartbeat)?;
        let session = Session { peer: p.worker_pin, epoch: p.epoch };
        self.active(p.node, session)?;
        control.tick(now).map_err(Error::Control)?;
        let mut next = self.saved.clone();
        let peer = next.peers.iter_mut().find(|peer| peer.identity.node == p.node).ok_or(Error::Scope)?;
        if peer.sequence.checked_add(1) != Some(p.sequence) { return Err(Error::Scope); }
        peer.sequence = p.sequence;
        self.commit(next)?;
        // Metrics are deliberately absent. A proof is only a heartbeat.
        if let Err(e) = control.heartbeat(session, Heartbeat { sequence: p.sequence, metrics: None }) {
            self.suspend(p.node, p.epoch)?;
            return Err(Error::Control(e));
        }
        let until = control.credential_session_deadline(session).map_err(Error::Control)?;
        self.verified.insert(p.node, (p.epoch, until));
        Ok(())
    }
    pub fn suspend(&mut self, node: Hash, epoch: u64) -> Result<(), Error> {
        let i = self.identity(node)?;
        if i.state != State::Active || i.epoch != epoch { return Err(Error::Scope); }
        self.verified.remove(&node);
        let mut next = self.saved.clone();
        let peer = next.peers.iter_mut().find(|peer| peer.identity.node == node).ok_or(Error::Scope)?;
        peer.identity.state = State::Suspended;
        self.commit(next)
    }
    /// Durable revocation intent precedes all external effects. Revoking
    /// identities never authenticate, even if broker revocation fails.
    pub fn begin_revoke(&mut self, node: Hash, pin: Hash, confirmed: bool) -> Result<Identity, Error> {
        let i = self.identity(node)?;
        if !confirmed || i.pin != pin || i.state == State::Revoked { return Err(Error::Scope); }
        self.verified.remove(&node);
        if i.state == State::Revoking { return Ok(i); }
        let mut next = self.saved.clone();
        let peer = next.peers.iter_mut().find(|peer| peer.identity.node == node).ok_or(Error::Scope)?;
        peer.identity.state = State::Revoking;
        let identity = peer.identity;
        self.commit(next)?;
        Ok(identity)
    }
    pub fn finish_revoke(&mut self, node: Hash, pin: Hash) -> Result<(), Error> {
        let i = self.identity(node)?;
        if i.pin != pin || i.state != State::Revoking { return Err(Error::Scope); }
        let mut next = self.saved.clone();
        let peer = next.peers.iter_mut().find(|peer| peer.identity.node == node).ok_or(Error::Scope)?;
        peer.identity.state = State::Revoked;
        self.commit(next)
    }
    pub fn active_identities(&self) -> Result<Vec<Identity>, Error> {
        self.healthy()?;
        Ok(self.saved.peers.iter().filter(|p| p.identity.state == State::Active)
            .map(|p| p.identity).collect())
    }

    pub fn pending_revocations(&self) -> Result<Vec<Identity>, Error> {
        self.healthy()?;
        Ok(self.saved.peers.iter().filter(|p| p.identity.state == State::Revoking)
            .map(|p| p.identity).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn recover_requires_exact_installation_and_pin() {
        let d = tempfile::tempdir().unwrap_or_else(|_| panic!("fixture directory"));
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(d.path(), fs::Permissions::from_mode(0o700))
            .unwrap_or_else(|_| panic!("fixture permissions"));
        let registry = Registry::provision(d.path(), [1;32], [2;32], true)
            .unwrap_or_else(|_| panic!("fixture registry"));
        assert_eq!(registry.installation(), [1;32]);
        drop(registry);
        assert!(Registry::recover(d.path(), [3;32], [2;32]).is_err());
        assert!(Registry::recover(d.path(), [1;32], [3;32]).is_err());
        assert!(Registry::recover(d.path(), [1;32], [2;32]).is_ok());
    }
    #[test]
    fn registry_schema_rejects_duplicate_ids_pins_and_epoch_overflow() {
        let peer = Peer { identity: Identity { node: [1;32], pin: [2;32], epoch: 4, state: State::Active }, sequence: 1 };
        let mut s = Saved { version: 2, installation: [4;32], coordinator: [3;32], revision: 1, floor: 4, peers: vec![peer.clone()] };
        assert!(validate(&s).is_ok());
        s.peers.push(peer);
        assert!(validate(&s).is_err());
        s.peers.pop();
        s.floor = 3;
        assert!(validate(&s).is_err());
        s.floor = 4;
        s.installation = [0;32];
        assert!(validate(&s).is_err());
    }
}
