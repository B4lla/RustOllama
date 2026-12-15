//! External authenticated monotonic anchor contract shared by both journals.
//! The store MUST be outside SQLite/backups, bound to the authenticated
//! principal and protected against rollback. A plain file/DB is insufficient.
//! The host must enforce a single exclusive lease across journals and effects.
//! No fallback, auto-repair, or secret storage is provided by this module.
use super::Hash;
use ai_domain::OwnerId;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Authority,
    Vault,
    CodexProfiles,
    CodexRegistry,
}
impl Kind {
    /// Stable namespace tags; existing authority/vault stamps remain valid.
    pub fn tag(self) -> u8 {
        match self { Self::Authority => 1, Self::Vault => 2,
            Self::CodexProfiles => 3, Self::CodexRegistry => 4 }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    installation: Hash,
    owner: OwnerId,
    kind: Kind,
}
impl Key {
    pub fn new(installation: Hash, owner: OwnerId, kind: Kind) -> Result<Self, Error> {
        if installation == [0; 32] {
            return Err(Error::Invalid);
        }
        Ok(Self {
            installation,
            owner,
            kind,
        })
    }
    pub fn installation(&self) -> Hash {
        self.installation
    }
    pub fn owner(&self) -> &OwnerId {
        &self.owner
    }
    pub fn kind(&self) -> Kind {
        self.kind
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    pub revision: u64,
    pub digest: Hash,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Unavailable,
    Conflict,
    Mismatch,
}

/// Trusted local backend. Compare-and-exchange must be durable, atomic and
/// reject rollback; None means absent, not unavailable. Do not implement
/// this using the same SQLite database, restored backups or worker claims.
/// A failure or cancellation can have advanced the anchor: fail closed.
pub trait Store: Send + Sync {
    fn read(&self, key: &Key) -> Result<Option<Stamp>, Error>;
    fn compare_exchange(
        &self,
        key: &Key,
        expected: Option<Stamp>,
        next: Stamp,
    ) -> Result<(), Error>;
}

pub struct Binding {
    key: Key,
    store: Box<dyn Store>,
}
impl Binding {
    pub fn new(key: Key, store: Box<dyn Store>) -> Self {
        Self { key, store }
    }
    pub(crate) fn installation(&self) -> Hash {
        self.key.installation()
    }
    pub fn matches(&self, owner: &OwnerId, kind: Kind) -> bool {
        self.key.owner() == owner && self.key.kind() == kind
    }
    fn stamp(&self, revision: u64, raw: &str) -> Stamp {
        let mut h = Sha256::new();
        h.update(b"rustollama.credential.anchor.v1");
        h.update(self.key.installation);
        h.update([self.key.kind.tag()]);
        let owner = self.key.owner.as_str().as_bytes();
        h.update((owner.len() as u64).to_be_bytes());
        h.update(owner);
        h.update(revision.to_be_bytes());
        h.update((raw.len() as u64).to_be_bytes());
        h.update(raw.as_bytes());
        Stamp {
            revision,
            digest: h.finalize().into(),
        }
    }
    pub(crate) fn verify(&self, revision: u64, raw: &str) -> Result<(), Error> {
        if self.store.read(&self.key)? != Some(self.stamp(revision, raw)) {
            return Err(Error::Mismatch);
        }
        Ok(())
    }
    pub(crate) fn provision(&self, raw: &str) -> Result<(), Error> {
        let stamp = self.stamp(0, raw);
        self.store.compare_exchange(&self.key, None, stamp)?;
        // An acknowledgement without independent observation is not enough
        // to authorize a subsequent database write or effect.
        if self.store.read(&self.key)? != Some(stamp) {
            return Err(Error::Mismatch);
        }
        Ok(())
    }
    /// Advance BEFORE the database CAS. A crash in between produces a
    /// mismatch and blocks reopening. Never roll the external anchor back.
    pub(crate) fn advance(&self, revision: u64, previous: &str, next: &str) -> Result<(), Error> {
        let next_revision = revision.checked_add(1).ok_or(Error::Invalid)?;
        self.verify(revision, previous)?;
        let stamp = self.stamp(next_revision, next);
        self.store
            .compare_exchange(&self.key, Some(self.stamp(revision, previous)), stamp)?;
        if self.store.read(&self.key)? != Some(stamp) {
            return Err(Error::Mismatch);
        }
        Ok(())
    }
}
