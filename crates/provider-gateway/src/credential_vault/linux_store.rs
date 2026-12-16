//! Linux Secret Service adapter. Trusted, pre-provisioned, local session
//! only. Never selects a default collection, creates a collection, unlocks
//! a collection, enumerates secrets or uses a plaintext/mock fallback.
//! A trusted host must authenticate the D-Bus service and verify that the
//! chosen collection is persistent, private and excluded from sync/backup.
//! Synchronous D-Bus operations belong on a dedicated host runtime.
use super::{BackendError, MAX_SECRET, OsStore, Secret};
use crate::credential_broker::{Hash, anchor};
use ai_domain::OwnerId;
use dbus_secret_service::{Collection, EncryptionType, Item, SecretService};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, sync::Mutex};

const VAULT: &str = "RustOllama.v1.";
const WITNESS: &str = "RustOllama.Anchor.v1.";
const COLLECTION_PREFIX: &str = "/org/freedesktop/secrets/collection/";
const CONTENT_TYPE: &str = "application/octet-stream";
const MAGIC: &[u8; 8] = b"RUSTANC1";

fn valid_collection(path: &str) -> bool {
    path.strip_prefix(COLLECTION_PREFIX).is_some_and(|id| {
        !id.is_empty()
            && id.len() <= 160
            && id != "session"
            && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    })
}
fn valid_target(target: &str, prefix: &str) -> bool {
    target.strip_prefix(prefix).is_some_and(|id| {
        id.len() == 64
            && id.bytes().any(|b| b != b'0')
            && id
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}
fn opaque(prefix: &str, id: Hash) -> String {
    use std::fmt::Write;
    let mut target = String::from(prefix);
    for b in id {
        let _ = write!(&mut target, "{b:02x}");
    }
    target
}
fn attributes(target: &str) -> HashMap<&str, &str> {
    HashMap::from([("application", "RustOllama"), ("opaque_target", target)])
}

struct Session {
    service: SecretService,
    path: String,
    label: &'static str,
}

impl Session {
    fn open(
        path: &str,
        label: &'static str,
        local_collection_verified: bool,
    ) -> Result<Self, BackendError> {
        if !local_collection_verified || !valid_collection(path) {
            return Err(BackendError::Unavailable);
        }
        let service = SecretService::connect_with_max_prompt_timeout(EncryptionType::Dh, 0)
            .map_err(|_| BackendError::Unavailable)?;
        let this = Self {
            service,
            path: path.into(),
            label,
        };
        this.collection()?;
        Ok(this)
    }

    fn collection(&self) -> Result<Collection<'_>, BackendError> {
        let collections = self
            .service
            .get_all_collections()
            .map_err(|_| BackendError::Unavailable)?;
        let mut matches = collections
            .into_iter()
            .filter(|c| c.path.to_string() == self.path);
        let collection = matches.next().ok_or(BackendError::Unavailable)?;
        if matches.next().is_some()
            || collection
                .get_label()
                .map_err(|_| BackendError::Unavailable)?
                != self.label
            || collection
                .is_locked()
                .map_err(|_| BackendError::Unavailable)?
        {
            return Err(BackendError::Unavailable);
        }
        Ok(collection)
    }

    fn item<'a>(
        collection: &'a Collection<'_>,
        target: &str,
    ) -> Result<Option<Item<'a>>, BackendError> {
        let mut items = collection
            .search_items(attributes(target))
            .map_err(|_| BackendError::Unavailable)?
            .into_iter();
        let item = items.next();
        if items.next().is_some() {
            return Err(BackendError::Failed);
        }
        if let Some(item) = &item {
            Self::verify_item(item, target)?;
        }
        Ok(item)
    }

    fn verify_item(item: &Item<'_>, target: &str) -> Result<(), BackendError> {
        if item.is_locked().map_err(|_| BackendError::Unavailable)? {
            return Err(BackendError::Unavailable);
        }
        let attrs = item.get_attributes().map_err(|_| BackendError::Failed)?;
        if attrs.get("application").map(String::as_str) != Some("RustOllama")
            || attrs.get("opaque_target").map(String::as_str) != Some(target)
            || item
                .get_secret_content_type()
                .map_err(|_| BackendError::Failed)?
                != CONTENT_TYPE
        {
            return Err(BackendError::Failed);
        }
        Ok(())
    }

    fn read(&self, target: &str) -> Result<Option<Secret>, BackendError> {
        let collection = self.collection()?;
        let Some(item) = Self::item(&collection, target)? else {
            return Ok(None);
        };
        let secret = Secret(item.get_secret().map_err(|_| BackendError::Failed)?);
        if secret.0.is_empty() || secret.0.len() > MAX_SECRET {
            return Err(BackendError::Failed);
        }
        Self::verify_item(&item, target)?;
        if collection.is_locked().map_err(|_| BackendError::Failed)? {
            return Err(BackendError::Failed);
        }
        Ok(Some(secret))
    }

    fn create(&self, target: &str, secret: &[u8]) -> Result<(), BackendError> {
        if secret.is_empty() || secret.len() > MAX_SECRET {
            return Err(BackendError::Failed);
        }
        let collection = self.collection()?;
        if Self::item(&collection, target)?.is_some() {
            return Err(BackendError::Failed);
        }
        let item = collection
            .create_item(
                "RustOllama",
                attributes(target),
                secret,
                false,
                CONTENT_TYPE,
            )
            .map_err(|_| BackendError::Failed)?;
        Self::verify_item(&item, target)?;
        self.verify_readback(target, secret)
    }

    fn verify_readback(&self, target: &str, expected: &[u8]) -> Result<(), BackendError> {
        let observed = self.read(target)?.ok_or(BackendError::Failed)?;
        if observed.0.len() != expected.len() {
            return Err(BackendError::Failed);
        }
        let difference = observed
            .0
            .iter()
            .zip(expected)
            .fold(0u8, |d, (a, b)| d | (*a ^ *b));
        if difference != 0 {
            return Err(BackendError::Failed);
        }
        Ok(())
    }

    fn delete(&self, target: &str) -> Result<(), BackendError> {
        let collection = self.collection()?;
        let item = Self::item(&collection, target)?.ok_or(BackendError::NotFound)?;
        item.delete().map_err(|_| BackendError::Failed)?;
        if self.read(target)?.is_some() {
            return Err(BackendError::Failed);
        }
        Ok(())
    }
}

/// Real OS custody for opaque credential locators only. No raw collection
/// path or secret is exposed after construction.
pub struct LinuxStore(Session);
impl LinuxStore {
    pub fn open(path: &str, local_collection_verified: bool) -> Result<Self, BackendError> {
        let this = Self(Session::open(
            path,
            "RustOllama",
            local_collection_verified,
        )?);
        let mut id = [0; 32];
        getrandom::fill(&mut id).map_err(|_| BackendError::Unavailable)?;
        let target = opaque(VAULT, id);
        if !valid_target(&target, VAULT) {
            return Err(BackendError::Failed);
        }
        let mut secret = Secret(vec![0; 32]);
        getrandom::fill(&mut secret.0).map_err(|_| BackendError::Unavailable)?;
        // Never delete a target on an ambiguous create/readback.
        this.0.create(&target, &secret.0)?;
        this.0.delete(&target)?;
        Ok(this)
    }
}
impl OsStore for LinuxStore {
    fn read(&mut self, target: &str) -> Result<Vec<u8>, BackendError> {
        if !valid_target(target, VAULT) {
            return Err(BackendError::Failed);
        }
        let mut secret = self.0.read(target)?.ok_or(BackendError::NotFound)?;
        Ok(std::mem::take(&mut secret.0))
    }
    fn write(&mut self, target: &str, secret: &[u8]) -> Result<(), BackendError> {
        if !valid_target(target, VAULT) {
            return Err(BackendError::Failed);
        }
        self.0.create(target, secret)
    }
    fn delete(&mut self, target: &str) -> Result<(), BackendError> {
        if !valid_target(target, VAULT) {
            return Err(BackendError::Failed);
        }
        self.0.delete(target)
    }
}

fn witness_error(error: BackendError) -> anchor::Error {
    match error {
        BackendError::Unavailable => anchor::Error::Unavailable,
        _ => anchor::Error::Mismatch,
    }
}
fn digest_key(key: &anchor::Key) -> Hash {
    let mut h = Sha256::new();
    h.update(b"rustollama.linux.application.anchor.v1");
    h.update(key.installation());
    h.update([match key.kind() {
        anchor::Kind::Authority => 1,
        anchor::Kind::Vault => 2,
    }]);
    let owner = key.owner().as_str().as_bytes();
    h.update((owner.len() as u64).to_be_bytes());
    h.update(owner);
    h.finalize().into()
}
fn encode(key: Hash, stamp: anchor::Stamp) -> [u8; 80] {
    let mut raw = [0; 80];
    raw[..8].copy_from_slice(MAGIC);
    raw[8..40].copy_from_slice(&key);
    raw[40..48].copy_from_slice(&stamp.revision.to_be_bytes());
    raw[48..].copy_from_slice(&stamp.digest);
    raw
}
fn decode(key: Hash, raw: &[u8]) -> Result<anchor::Stamp, anchor::Error> {
    if raw.len() != 80 || &raw[..8] != MAGIC || raw[8..40] != key {
        return Err(anchor::Error::Mismatch);
    }
    let revision = u64::from_be_bytes(
        raw[40..48]
            .try_into()
            .map_err(|_| anchor::Error::Mismatch)?,
    );
    let digest: Hash = raw[48..].try_into().map_err(|_| anchor::Error::Mismatch)?;
    if digest == [0; 32] {
        return Err(anchor::Error::Mismatch);
    }
    Ok(anchor::Stamp { revision, digest })
}

/// Witness for application-only backup rollback. Not a TPM, not protection
/// from rollback of the user keyring or OS. Separate pre-provisioned
/// collection, stable installation identity outside backups, canonical host
/// lease and authenticated non-synced D-Bus session are mandatory.
pub struct LinuxApplicationAnchor {
    owner: OwnerId,
    installation: Hash,
    session: Mutex<Session>,
}
impl LinuxApplicationAnchor {
    pub(crate) fn open(
        owner: OwnerId,
        installation: Hash,
        path: &str,
        boundary_verified: bool,
    ) -> Result<Self, anchor::Error> {
        if installation == [0; 32] || !boundary_verified {
            return Err(anchor::Error::Invalid);
        }
        Ok(Self {
            owner,
            installation,
            session: Mutex::new(
                Session::open(path, "RustOllama Anchor", true).map_err(witness_error)?,
            ),
        })
    }
    fn target(&self, key: &anchor::Key) -> Result<(Hash, String), anchor::Error> {
        if key.owner() != &self.owner || key.installation() != self.installation {
            return Err(anchor::Error::Invalid);
        }
        let digest = digest_key(key);
        Ok((digest, opaque(WITNESS, digest)))
    }
    fn read_locked(
        session: &Session,
        digest: Hash,
        target: &str,
    ) -> Result<Option<anchor::Stamp>, anchor::Error> {
        session
            .read(target)
            .map_err(witness_error)?
            .map(|secret| decode(digest, &secret.0))
            .transpose()
    }
}
impl anchor::Store for LinuxApplicationAnchor {
    fn read(&self, key: &anchor::Key) -> Result<Option<anchor::Stamp>, anchor::Error> {
        let (digest, target) = self.target(key)?;
        let session = self
            .session
            .lock()
            .map_err(|_| anchor::Error::Unavailable)?;
        Self::read_locked(&session, digest, &target)
    }
    fn compare_exchange(
        &self,
        key: &anchor::Key,
        expected: Option<anchor::Stamp>,
        next: anchor::Stamp,
    ) -> Result<(), anchor::Error> {
        if next.digest == [0; 32]
            || match expected {
                None => next.revision != 0,
                Some(old) => old.revision.checked_add(1) != Some(next.revision),
            }
        {
            return Err(anchor::Error::Invalid);
        }
        let (digest, target) = self.target(key)?;
        let session = self
            .session
            .lock()
            .map_err(|_| anchor::Error::Unavailable)?;
        if Self::read_locked(&session, digest, &target)? != expected {
            return Err(anchor::Error::Conflict);
        }
        let raw = encode(digest, next);
        if expected.is_none() {
            session.create(&target, &raw).map_err(witness_error)?;
        } else {
            let collection = session.collection().map_err(witness_error)?;
            let item = Session::item(&collection, &target)
                .map_err(witness_error)?
                .ok_or(anchor::Error::Mismatch)?;
            item.set_secret(&raw, CONTENT_TYPE)
                .map_err(|_| anchor::Error::Mismatch)?;
        }
        if Self::read_locked(&session, digest, &target)? != Some(next) {
            return Err(anchor::Error::Mismatch);
        }
        Ok(())
    }
}

/// Codex profile journal witness, deliberately separate from both broker
/// anchors and credential locators. The caller must retain the originating
/// exclusive F01 lease and independently verify the collection boundary.
/// This protects application-only rollback, not rollback of the OS keyring.
pub struct LinuxCodexAnchor {
    session: Session,
    digest: Hash,
    target: String,
    poisoned: bool,
}
fn codex_anchor_digest(owner: &OwnerId, installation: Hash, journal: Hash) -> Hash {
    let mut h = Sha256::new();
    h.update(b"rustollama.linux.codex.profile.anchor.v1");
    h.update(installation);
    h.update(journal);
    let name = owner.as_str().as_bytes();
    h.update((name.len() as u64).to_be_bytes());
    h.update(name);
    h.finalize().into()
}
impl LinuxCodexAnchor {
    pub fn open(
        owner: &OwnerId, installation: Hash, journal: Hash, path: &str,
        boundary_verified: bool,
    ) -> Result<Self, crate::codex::profile_journal::Error> {
        use crate::codex::profile_journal::Error;
        if installation == [0; 32] || journal == [0; 32] || !boundary_verified {
            return Err(Error::Review);
        }
        let digest = codex_anchor_digest(owner, installation, journal);
        let target = opaque("RustOllama.CodexAnchor.v1.", digest);
        let session = Session::open(path, "RustOllama Anchor", true).map_err(|_| Error::Io)?;
        Ok(Self { session, digest, target, poisoned: false })
    }
    fn read_head(&self) -> Result<Option<crate::codex::checkpoint::Anchor>, crate::codex::profile_journal::Error> {
        use crate::codex::{checkpoint::Anchor, profile_journal::Error};
        self.session.read(&self.target).map_err(|_| Error::Io)?
            .map(|raw| {
                let stamp = decode(self.digest, &raw.0).map_err(|_| Error::Integrity)?;
                Ok(Anchor { sequence: stamp.revision, tail: stamp.digest })
            }).transpose()
    }
    /// Distinguish an absent witness from unavailable or malformed storage.
    /// No implicit creation during open or current().
    pub fn absent(&mut self) -> Result<bool, crate::codex::profile_journal::Error> {
        use crate::codex::profile_journal::Error;
        if self.poisoned { return Err(Error::Uncertain); }
        match self.read_head() {
            Ok(head) => Ok(head.is_none()),
            Err(e) => { self.poisoned = true; Err(e) }
        }
    }
    pub fn provision(&mut self, genesis: crate::codex::checkpoint::Anchor)
        -> Result<(), crate::codex::profile_journal::Error> {
        use crate::codex::profile_journal::Error;
        if genesis.sequence != 0 || genesis.tail == [0; 32] || !self.absent()? {
            return Err(Error::Review);
        }
        self.poisoned = true;
        let raw = encode(self.digest, anchor::Stamp { revision: 0, digest: genesis.tail });
        self.session.create(&self.target, &raw).map_err(|_| Error::Uncertain)?;
        if self.read_head()? != Some(genesis) { return Err(Error::Uncertain); }
        self.poisoned = false;
        Ok(())
    }
}
impl crate::codex::profile_journal::AnchorStore for LinuxCodexAnchor {
    fn current(&mut self) -> Result<crate::codex::checkpoint::Anchor, crate::codex::profile_journal::Error> {
        use crate::codex::profile_journal::Error;
        if self.poisoned { return Err(Error::Uncertain); }
        match self.read_head() {
            Ok(Some(head)) => Ok(head),
            Ok(None) => { self.poisoned = true; Err(Error::Stale) }
            Err(e) => { self.poisoned = true; Err(e) }
        }
    }
    fn compare_and_swap(&mut self, previous: crate::codex::checkpoint::Anchor,
        next: crate::codex::checkpoint::Anchor) -> Result<(), crate::codex::profile_journal::Error> {
        use crate::codex::profile_journal::Error;
        if previous.sequence.checked_add(1) != Some(next.sequence)
            || next.tail == previous.tail || next.tail == [0; 32] { return Err(Error::Review); }
        if self.current()? != previous { self.poisoned = true; return Err(Error::Stale); }
        self.poisoned = true;
        let raw = encode(self.digest, anchor::Stamp { revision: next.sequence, digest: next.tail });
        {
            let collection = self.session.collection().map_err(|_| Error::Uncertain)?;
            let item = Session::item(&collection, &self.target)
                .map_err(|_| Error::Uncertain)?.ok_or(Error::Uncertain)?;
            item.set_secret(&raw, CONTENT_TYPE).map_err(|_| Error::Uncertain)?;
        }
        if self.read_head()? != Some(next) { return Err(Error::Uncertain); }
        self.poisoned = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn codex_witness_is_bound_to_owner_installation_and_journal() {
        let owner = OwnerId::parse("owner").expect("owner");
        let other = OwnerId::parse("other").expect("other");
        let digest = codex_anchor_digest(&owner, [1; 32], [2; 32]);
        assert_ne!(digest, codex_anchor_digest(&other, [1; 32], [2; 32]));
        assert_ne!(digest, codex_anchor_digest(&owner, [3; 32], [2; 32]));
        assert_ne!(digest, codex_anchor_digest(&owner, [1; 32], [3; 32]));
        let authority = anchor::Key::new([1; 32], owner.clone(), anchor::Kind::Authority).expect("key");
        let vault = anchor::Key::new([1; 32], owner, anchor::Kind::Vault).expect("key");
        assert_ne!(digest, digest_key(&authority));
        assert_ne!(digest, digest_key(&vault));
        let stamp = anchor::Stamp { revision: 1, digest: [4; 32] };
        let raw = encode(digest, stamp);
        assert_eq!(decode(digest, &raw), Ok(stamp));
        assert!(decode(digest_key(&authority), &raw).is_err());
    }
    #[test]
    fn rejects_alias_session_and_unscoped_targets() {
        for path in [
            "default",
            "/org/freedesktop/secrets/aliases/default",
            "/org/freedesktop/secrets/collection/session",
            "/org/freedesktop/secrets/collection/a/b",
        ] {
            assert!(!valid_collection(path));
        }
        assert!(valid_collection(
            "/org/freedesktop/secrets/collection/rustollama"
        ));
        assert!(valid_target(&opaque(VAULT, [1; 32]), VAULT));
        assert!(!valid_target(&opaque(WITNESS, [1; 32]), VAULT));
        assert!(!valid_target(&opaque(VAULT, [0; 32]), VAULT));
    }
    #[test]
    fn witness_serialization_binds_owner_installation_and_kind() {
        let owner = OwnerId::parse("owner").unwrap_or_else(|_| panic!("fixture owner"));
        let a = anchor::Key::new([1; 32], owner.clone(), anchor::Kind::Authority)
            .unwrap_or_else(|_| panic!("fixture key"));
        let v = anchor::Key::new([1; 32], owner, anchor::Kind::Vault)
            .unwrap_or_else(|_| panic!("fixture key"));
        let stamp = anchor::Stamp {
            revision: 1,
            digest: [3; 32],
        };
        let raw = encode(digest_key(&a), stamp);
        assert_eq!(decode(digest_key(&a), &raw), Ok(stamp));
        assert!(decode(digest_key(&v), &raw).is_err());
        assert!(decode(digest_key(&a), &raw[..79]).is_err());
    }
}
