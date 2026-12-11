//! Linux-only crash-durable receipt admission. Metadata only; a trusted
//! operator provisions the private directory outside rollback/restore.
//! A digest detects corruption, NOT malicious edits or filesystem rollback.
//! Recovery always closes the old epoch; no receipt is replayed.
use super::{Error as BookError, MAX_RECEIPTS, MAX_TTL_MS, MAX_NETWORK_MS};
use ai_ipc::credential_result::{Action, Binding, Client, Hash, ResultMetadata, Route, Status};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fs::{self, File, OpenOptions}, io::{self, Read, Write},
    os::unix::{fs::{MetadataExt, OpenOptionsExt}},
    path::{Path, PathBuf}};
use tokio::net::TcpStream;

const NAME: &str = "credential-receipts.v1.json";
const LOCK: &str = "credential-receipts.lock";
const MAX_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug)]
pub enum Error { Scope, Storage(io::Error), Busy, Integrity, Recovery, Capacity, Book(BookError), Wire(ai_ipc::credential_result::Error) }
impl From<io::Error> for Error { fn from(e: io::Error) -> Self { Self::Storage(e) } }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
enum SavedState { Expected, Uncertain, Received(u8), Cancelled }
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry { correlation: Hash, epoch: u64, action: u8, expires_ms: u64, state: SavedState }
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    version: u8, revision: u64, worker: Hash, coordinator: Hash,
    epoch: u64, suspended: bool, max: usize, entries: Vec<Entry>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope { digest: Hash, payload: String }

fn current_uid() -> Result<u32, Error> {
    let (a, _) = tokio::net::UnixStream::pair()?;
    Ok(a.peer_cred()?.uid())
}
pub(crate) fn directory(root: &Path) -> Result<(PathBuf, u32), Error> {
    let uid = current_uid()?;
    let root = std::path::absolute(root)?;
    if root.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return Err(Error::Scope);
    }
    for ancestor in root.ancestors() {
        let m = fs::symlink_metadata(ancestor)?;
        let sticky_root = m.uid() == 0 && m.mode() & 0o1000 != 0;
        if !m.is_dir() || (m.uid() != uid && m.uid() != 0)
            || (m.mode() & 0o022 != 0 && !sticky_root) { return Err(Error::Scope); }
    }
    let m = fs::symlink_metadata(&root)?;
    if m.uid() != uid || m.mode() & 0o077 != 0 { return Err(Error::Scope); }
    Ok((root, uid))
}
pub(crate) fn regular(meta: &fs::Metadata, uid: u32) -> Result<(), Error> {
    if !meta.is_file() || meta.uid() != uid || meta.nlink() != 1 || meta.mode() & 0o077 != 0 {
        return Err(Error::Scope);
    }
    Ok(())
}
pub(crate) fn open_checked(path: &Path, uid: u32, write: bool) -> Result<File, Error> {
    let before = fs::symlink_metadata(path)?;
    regular(&before, uid)?;
    let f = OpenOptions::new().read(true).write(write).open(path)?;
    let after = f.metadata()?;
    regular(&after, uid)?;
    if (before.dev(), before.ino()) != (after.dev(), after.ino()) { return Err(Error::Scope); }
    Ok(f)
}
fn lease(root: &Path, uid: u32, provision: bool) -> Result<File, Error> {
    lease_named(root, uid, provision, LOCK)
}
pub(crate) fn lease_named(root: &Path, uid: u32, provision: bool, name: &str) -> Result<File, Error> {
    let path = root.join(name);
    let f = if provision {
        OpenOptions::new().read(true).write(true).create_new(true).mode(0o600).open(&path)?
    } else { open_checked(&path, uid, true)? };
    regular(&f.metadata()?, uid)?;
    FileExt::try_lock_exclusive(&f).map_err(|e| {
        if e.raw_os_error() == fs2::lock_contended_error().raw_os_error() { Error::Busy } else { Error::Storage(e) }
    })?;
    Ok(f)
}
fn validate(s: &Saved) -> Result<(), Error> {
    if s.version != 1 || s.revision == 0 || s.worker == [0; 32] || s.coordinator == [0; 32]
        || s.worker == s.coordinator || s.epoch == 0 || s.max == 0
        || s.max > MAX_RECEIPTS || s.entries.len() > s.max { return Err(Error::Integrity); }
    let mut ids = std::collections::BTreeSet::new();
    for e in &s.entries {
        if e.correlation == [0; 32] || e.epoch == 0 || e.epoch > s.epoch
            || !(1..=6).contains(&e.action) || e.expires_ms == 0
            || !ids.insert(e.correlation)
            || (matches!(e.state, SavedState::Expected) && (s.suspended || e.epoch != s.epoch))
            || matches!(e.state, SavedState::Received(v) if !(1..=3).contains(&v)) {
            return Err(Error::Integrity);
        }
    }
    Ok(())
}
fn read(root: &Path, uid: u32) -> Result<Saved, Error> {
    let f = open_checked(&root.join(NAME), uid, false)?;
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
    if !initial { regular(&fs::symlink_metadata(&path)?, uid)?; }
    let payload = serde_json::to_string(s).map_err(|_| Error::Integrity)?;
    let digest = Sha256::digest(payload.as_bytes()).into();
    let bytes = serde_json::to_vec(&Envelope { digest, payload }).map_err(|_| Error::Integrity)?;
    if bytes.len() > MAX_BYTES { return Err(Error::Capacity); }
    let mut temp = tempfile::NamedTempFile::new_in(root)?;
    regular(&temp.as_file().metadata()?, uid)?;
    temp.write_all(&bytes)?;
    temp.as_file().sync_all()?;
    if initial { temp.persist_noclobber(path).map_err(|e| e.error)?; }
    else { temp.persist(path).map_err(|e| e.error)?; }
    File::open(root)?.sync_all()?;
    Ok(())
}
fn action(a: u8) -> Result<Action, Error> {
    match a {
        1 => Ok(Action::GitClone), 2 => Ok(Action::GitFetch), 3 => Ok(Action::GitPullRequestRead),
        4 => Ok(Action::GitPush), 5 => Ok(Action::NativeProvider), 6 => Ok(Action::ConnectorRead),
        _ => Err(Error::Integrity),
    }
}
fn status(s: u8) -> Result<Status, Error> {
    match s { 1 => Ok(Status::Completed), 2 => Ok(Status::Failed), 3 => Ok(Status::Cancelled),
        _ => Err(Error::Integrity) }
}

pub struct Journal {
    root: PathBuf, uid: u32, saved: Saved, now_ms: u64,
    poisoned: bool, _lease: File,
}
impl Journal {
    /// Explicit first installation, not a fallback from recover.
    pub fn provision(root: &Path, worker: Hash, coordinator: Hash, epoch: u64,
        max: usize, now_ms: u64, confirmed: bool) -> Result<Self, Error> {
        if !confirmed { return Err(Error::Scope); }
        let (root, uid) = directory(root)?;
        let saved = Saved { version: 1, revision: 1, worker, coordinator, epoch,
            suspended: true, max, entries: Vec::new() };
        validate(&saved)?;
        if fs::symlink_metadata(root.join(NAME)).is_ok() { return Err(Error::Recovery); }
        let lock = lease(&root, uid, true)?;
        write(&root, uid, &saved, true)?;
        Ok(Self { root, uid, saved, now_ms, poisoned: false, _lease: lock })
    }
    /// Restart always durably cancels unconsumed expectations; an uncertain
    /// prior attempt is not proof of receipt delivery or effect cleanup.
    pub fn recover(root: &Path, worker: Hash, coordinator: Hash, now_ms: u64)
        -> Result<Self, Error> {
        let (root, uid) = directory(root)?;
        let lock = lease(&root, uid, false)?;
        let saved = read(&root, uid)?;
        if saved.worker != worker || saved.coordinator != coordinator { return Err(Error::Scope); }
        let mut this = Self { root, uid, saved, now_ms, poisoned: false, _lease: lock };
        let mut next = this.saved.clone();
        next.suspended = true;
        for e in &mut next.entries {
            if e.state == SavedState::Expected { e.state = SavedState::Cancelled; }
        }
        this.commit(next)?;
        Ok(this)
    }
    fn commit(&mut self, mut next: Saved) -> Result<(), Error> {
        if self.poisoned { return Err(Error::Recovery); }
        next.revision = self.saved.revision.checked_add(1).ok_or(Error::Capacity)?;
        if let Err(e) = write(&self.root, self.uid, &next, false) {
            self.poisoned = true;
            return Err(e);
        }
        self.saved = next;
        Ok(())
    }
    fn advance(&mut self, now: u64) -> Result<(), Error> {
        if self.poisoned { return Err(Error::Recovery); }
        if now < self.now_ms { return Err(Error::Book(BookError::Clock)); }
        self.now_ms = now;
        let mut next = self.saved.clone();
        let mut changed = false;
        for e in &mut next.entries {
            if e.state == SavedState::Expected && now >= e.expires_ms {
                e.state = SavedState::Cancelled;
                changed = true;
            }
        }
        if changed { self.commit(next)?; }
        Ok(())
    }
    /// The authenticated host must explicitly fence the prior epoch and
    /// confirm uncertainty reconciliation. Never reuse an epoch, even if
    /// it was provisioned but never used. Old correlations remain tombstones.
    pub fn open_epoch(&mut self, epoch: u64, now: u64, reconciled: bool) -> Result<(), Error> {
        self.advance(now)?;
        if !reconciled || !self.saved.suspended || epoch <= self.saved.epoch { return Err(Error::Recovery); }
        let mut next = self.saved.clone();
        next.epoch = epoch;
        next.suspended = false;
        self.commit(next)
    }
    pub fn expect(&mut self, epoch: u64, binding: Binding, expires: u64, now: u64) -> Result<(), Error> {
        self.advance(now)?;
        if self.saved.suspended || epoch != self.saved.epoch || binding.worker_pin != self.saved.worker
            || binding.coordinator_pin != self.saved.coordinator || binding.correlation == [0; 32] {
            return Err(Error::Scope);
        }
        expires.checked_sub(now).filter(|v| *v > 0 && *v <= MAX_TTL_MS)
            .ok_or(Error::Book(BookError::Expired))?;
        if self.saved.entries.iter().any(|e| e.correlation == binding.correlation) {
            return Err(Error::Book(BookError::Duplicate));
        }
        if self.saved.entries.len() >= self.saved.max { return Err(Error::Capacity); }
        let mut next = self.saved.clone();
        next.entries.push(Entry { correlation: binding.correlation, epoch,
            action: binding.action as u8, expires_ms: expires, state: SavedState::Expected });
        self.commit(next)
    }
    fn consume(&mut self, epoch: u64, correlation: Hash, now: u64) -> Result<(Binding,u64), Error> {
        self.advance(now)?;
        if self.saved.suspended || epoch != self.saved.epoch { return Err(Error::Scope); }
        let mut next = self.saved.clone();
        let e = next.entries.iter_mut().find(|e| e.correlation == correlation)
            .ok_or(Error::Book(BookError::Unknown))?;
        if e.epoch != epoch || e.state != SavedState::Expected { return Err(Error::Book(BookError::Consumed)); }
        let left = e.expires_ms.checked_sub(now).filter(|v| *v > 0).ok_or(Error::Book(BookError::Expired))?;
        let binding = Binding { worker_pin: next.worker, coordinator_pin: next.coordinator,
            correlation, action: action(e.action)? };
        e.state = SavedState::Uncertain;
        self.commit(next)?;
        Ok((binding, left.min(MAX_NETWORK_MS)))
    }
    /// Persist the attempt BEFORE the handshake and persist the result
    /// BEFORE returning it. No retry on write/transport/cancellation error.
    pub async fn receive(&mut self, epoch: u64, correlation: Hash, now: u64,
        client: &Client, socket: TcpStream, route: Route) -> Result<ResultMetadata, Error> {
        let (binding, timeout) = self.consume(epoch, correlation, now)?;
        let result = client.receive(socket, route, binding, timeout).await.map_err(Error::Wire)?;
        if result.action != binding.action { return Err(Error::Scope); }
        let mut next = self.saved.clone();
        let e = next.entries.iter_mut().find(|e| e.correlation == correlation).ok_or(Error::Integrity)?;
        if e.state != SavedState::Uncertain { return Err(Error::Integrity); }
        e.state = SavedState::Received(result.status as u8);
        self.commit(next)?;
        Ok(result)
    }
    pub fn suspend(&mut self, epoch: u64, now: u64) -> Result<(), Error> {
        self.advance(now)?;
        if epoch != self.saved.epoch { return Err(Error::Scope); }
        let mut next = self.saved.clone();
        next.suspended = true;
        for e in &mut next.entries { if e.state == SavedState::Expected { e.state = SavedState::Cancelled; } }
        self.commit(next)
    }
    /// Historical projection only. Never returns an authorization or permits
    /// retransmission of a result.
    pub fn state(&self, correlation: Hash) -> Result<Option<super::State>, Error> {
        if self.poisoned { return Err(Error::Recovery); }
        self.saved.entries.iter().find(|e| e.correlation == correlation).map(|e| {
            Ok(match e.state {
                SavedState::Expected => super::State::Expected,
                SavedState::Uncertain => super::State::Uncertain,
                SavedState::Cancelled => super::State::Cancelled,
                SavedState::Received(v) => super::State::Received(ResultMetadata {
                    action: action(e.action)?, status: status(v)? }),
            })
        }).transpose()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn ok<T>(r: Result<T, Error>) -> T { r.unwrap_or_else(|_| panic!("fixture operation failed")) }
    #[tokio::test]
    async fn restart_fences_epoch_and_preserves_attempts() {
        let d = tempfile::tempdir().unwrap_or_else(|_| panic!("fixture directory"));
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(d.path(), fs::Permissions::from_mode(0o700))
            .unwrap_or_else(|_| panic!("fixture permissions"));
        let mut j = ok(Journal::provision(d.path(), [1;32], [2;32], 1, 4, 1, true));
        ok(j.open_epoch(2, 2, true));
        let b = Binding { worker_pin: [1;32], coordinator_pin: [2;32], correlation: [3;32], action: Action::GitFetch };
        ok(j.expect(2, b, 100, 3));
        ok(j.consume(2, b.correlation, 4));
        let pending = Binding { correlation: [4;32], ..b };
        ok(j.expect(2, pending, 100, 5));
        assert!(Journal::recover(d.path(), [1;32], [2;32], 1).is_err());
        drop(j);
        let mut j = ok(Journal::recover(d.path(), [1;32], [2;32], 1));
        assert_eq!(ok(j.state(b.correlation)), Some(super::super::State::Uncertain));
        assert_eq!(ok(j.state(pending.correlation)), Some(super::super::State::Cancelled));
        assert!(j.open_epoch(2, 2, true).is_err());
        assert!(j.open_epoch(3, 2, false).is_err());
        ok(j.open_epoch(3, 2, true));
        assert!(j.expect(3, b, 100, 3).is_err());
        assert!(j.expect(3, pending, 100, 3).is_err());
    }
}
