//! Principal-only credential lifecycle. No IPC or worker-facing secret API.
//! The backend must use an authenticated, non-roaming OS store. No default
//! backend or plaintext fallback is supplied. Use journal::DurableVault for
//! metadata journaling; Vault::new is an isolated volatile laboratory.
pub mod journal;
pub mod lifecycle;
pub mod redaction;
pub mod tls_keys;
#[cfg(all(windows, feature = "windows-credential-store"))]
pub mod windows_store;
#[cfg(all(target_os = "linux", feature = "linux-credential-store"))]
pub mod linux_store;
use crate::{
    AccountKey,
    credential_broker::{Broker, CredentialRef, Dispatch, Hash, Live, Service},
};
use std::{collections::BTreeMap, fmt};

const MAX_SLOTS: usize = 4096;
const MAX_SECRET: usize = 2560;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Git,
    Connector,
    NativeProvider,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    pub locator: Hash,
    pub generation: u64,
    pub account: AccountKey,
    pub purpose: Purpose,
    pub expires_ms: u64,
}

impl Slot {
    fn valid(&self, now: u64) -> bool {
        self.locator != [0; 32] && self.generation != 0 && now < self.expires_ms
    }
    fn matches(&self, credential: &CredentialRef) -> bool {
        self.locator == credential.id
            && self.generation == credential.generation
            && self.account == credential.account
            && matches!(
                (self.purpose, credential.service),
                (Purpose::Git, Service::Git)
                    | (Purpose::NativeProvider, Service::NativeProvider)
                    | (Purpose::Connector, Service::Connector)
            )
    }
    fn target(&self) -> String {
        use std::fmt::Write;
        let mut name = String::from("RustOllama.v1.");
        for byte in self.locator {
            // Writing to a String cannot fail.
            let _ = write!(&mut name, "{byte:02x}");
        }
        name
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Pending,
    Active,
    Revoked,
    Uncertain,
    Deleted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Limit,
    Exists,
    Missing,
    Denied,
    Expired,
    Busy,
    Backend,
    Uncertain,
    Clock,
    Broker,
}

/// Redacted Debug only; no Clone, Serialize or general secret accessor.
/// Best-effort clearing only; OS pages and backend copies need separate hardening.
pub struct Secret(Vec<u8>);
impl Secret {
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self, Error> {
        let secret = Self(bytes);
        if secret.0.is_empty() || secret.0.len() > MAX_SECRET {
            return Err(Error::Limit);
        }
        Ok(secret)
    }
}
impl Drop for Secret {
    fn drop(&mut self) {
        self.0.fill(0);
        std::hint::black_box(&mut self.0);
    }
}
impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret([REDACTED])")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendError {
    NotFound,
    Unavailable,
    Failed,
}

/// Trusted local adapter only. Target is a generated opaque ID, never a
/// user name, token, external path or service URL. Implementations must not
/// persist plaintext, roam credentials, log payloads, or use mock fallbacks.
/// Read must observe the authoritative OS store, never a cache. NotFound
/// means verified absence, not locked/unavailable/permission denied.
/// The trusted host must hold an exclusive lease for the complete sequence;
/// readback is not an atomic create-if-absent or protection from other apps.
pub trait OsStore {
    fn read(&mut self, target: &str) -> Result<Vec<u8>, BackendError>;
    fn write(&mut self, target: &str, secret: &[u8]) -> Result<(), BackendError>;
    fn delete(&mut self, target: &str) -> Result<(), BackendError>;
}

/// Verify the authoritative store before committing Active. A successful
/// write with a mismatching/unavailable readback is uncertain, not a reason
/// to repeat the write or delete an unknown credential. Never persist a
/// digest of secret bytes or expose readback data to an adapter or log.
fn write_verified(backend: &mut impl OsStore, target: &str, secret: &Secret) -> Result<(), Error> {
    backend
        .write(target, &secret.0)
        .map_err(|_| Error::Uncertain)?;
    let observed = backend
        .read(target)
        .map(Secret)
        .map_err(|_| Error::Uncertain)?;
    if observed.0.len() != secret.0.len() {
        return Err(Error::Uncertain);
    }
    // Visit all bytes for equal-length inputs; no claim of formal constant
    // time under optimization. Both buffers are cleared on drop.
    let mut difference = 0u8;
    for (a, b) in observed.0.iter().zip(&secret.0) {
        difference |= a ^ b;
    }
    if difference != 0 {
        return Err(Error::Uncertain);
    }
    Ok(())
}

/// A backend's delete acknowledgement (even NotFound) is insufficient:
/// independently check the authoritative target is absent. Fail closed
/// on inconsistent observations, never automatically retry.
fn delete_verified(backend: &mut impl OsStore, target: &str) -> Result<(), Error> {
    match backend.delete(target) {
        Ok(()) | Err(BackendError::NotFound) => {}
        Err(_) => return Err(Error::Uncertain),
    }
    match backend.read(target) {
        Err(BackendError::NotFound) => Ok(()),
        Ok(bytes) => {
            drop(Secret(bytes));
            Err(Error::Uncertain)
        }
        Err(_) => Err(Error::Uncertain),
    }
}

struct Record {
    slot: Slot,
    state: State,
}

/// One trusted owner must serialize this registry, broker and OS effects.
/// Process restart still requires a durable registry/reconciliation gate.
pub struct Vault<B> {
    backend: B,
    now: u64,
    records: BTreeMap<Hash, Record>,
}

impl<B: OsStore> Vault<B> {
    pub fn new(backend: B, now: u64) -> Self {
        Self {
            backend,
            now,
            records: BTreeMap::new(),
        }
    }

    fn advance(&mut self, now: u64) -> Result<(), Error> {
        if now < self.now {
            return Err(Error::Clock);
        }
        self.now = now;
        Ok(())
    }

    pub fn state(&self, slot: &Slot) -> Option<State> {
        self.records
            .get(&slot.locator)
            .filter(|r| &r.slot == slot)
            .map(|r| r.state)
    }

    /// Called only by trusted local management after authenticating the
    /// owner and reviewing the exact slot. Never overwrite an existing
    /// target or silently replace a credential. Rotation uses a new locator.
    pub fn create(
        &mut self,
        now: u64,
        slot: Slot,
        secret: Secret,
        confirmed: bool,
    ) -> Result<(), Error> {
        self.advance(now)?;
        if !confirmed {
            return Err(Error::Denied);
        }
        if !slot.valid(now) {
            return Err(Error::Invalid);
        }
        if self.records.contains_key(&slot.locator) {
            return Err(Error::Exists);
        }
        if self.records.len() >= MAX_SLOTS {
            return Err(Error::Limit);
        }
        // Refuse concurrent generations of one account and purpose, and
        // reject generation rollback even after a successful deletion.
        for r in self
            .records
            .values()
            .filter(|r| r.slot.account == slot.account && r.slot.purpose == slot.purpose)
        {
            if r.state != State::Deleted {
                return Err(Error::Busy);
            }
            if slot.generation <= r.slot.generation {
                return Err(Error::Invalid);
            }
        }
        let target = slot.target();
        match self.backend.read(&target) {
            Err(BackendError::NotFound) => {}
            Ok(bytes) => {
                drop(Secret(bytes));
                return Err(Error::Exists);
            }
            Err(_) => return Err(Error::Backend),
        }
        let id = slot.locator;
        self.records.insert(
            id,
            Record {
                slot,
                state: State::Pending,
            },
        );
        let result = write_verified(&mut self.backend, &target, &secret);
        let record = self.records.get_mut(&id).ok_or(Error::Uncertain)?;
        record.state = if result.is_ok() {
            State::Active
        } else {
            State::Uncertain
        };
        result
    }

    pub fn is_current(&self, credential: &CredentialRef, now: u64) -> bool {
        now >= self.now
            && self.records.get(&credential.id).is_some_and(|r| {
                r.state == State::Active && r.slot.matches(credential) && now < r.slot.expires_ms
            })
    }

    /// A one-shot dispatched operation is required. Only a trusted local
    /// adapter receives the borrowed bytes. This method returns no payload,
    /// never a token, and cannot be invoked using a grant alone.
    /// The caller still owns authenticated live observation, durable intent,
    /// process supervision and broker finish/reconciliation.
    pub fn with_dispatched_secret(
        &mut self,
        now: u64,
        authority: &mut Broker,
        dispatch: &Dispatch,
        live: &Live,
        consume: impl FnOnce(&[u8]) -> Result<(), ()>,
    ) -> Result<(), Error> {
        self.advance(now)?;
        authority
            .revalidate(now, dispatch, live)
            .map_err(|_| Error::Broker)?;
        let credential = &dispatch.access().credential;
        if !self.is_current(credential, now) {
            authority
                .interrupt(now, &dispatch.grant())
                .map_err(|_| Error::Broker)?;
            return Err(Error::Denied);
        }
        let target = self
            .records
            .get(&credential.id)
            .ok_or(Error::Missing)?
            .slot
            .target();
        // Claim this local access before reading. Repeated reads of the
        // same dispatched operation must not invoke an effect again.
        if !authority
            .claim_local_secret(now, dispatch)
            .map_err(|_| Error::Broker)?
        {
            return Err(Error::Denied);
        }
        let result = self
            .backend
            .read(&target)
            .map_err(|_| Error::Backend)
            .and_then(Secret::from_bytes)
            .and_then(|secret| consume(&secret.0).map_err(|_| Error::Uncertain));
        if result.is_err() {
            authority
                .interrupt(now, &dispatch.grant())
                .map_err(|_| Error::Broker)?;
        }
        result
    }

    /// Revocation precedes physical deletion, including on failure. Never
    /// delete while a dispatched or uncertain effect still owns the slot.
    /// All services use the same locator revocation and deletion boundary.
    pub fn remove(
        &mut self,
        now: u64,
        authority: &mut Broker,
        slot: &Slot,
        confirmed: bool,
    ) -> Result<(), Error> {
        self.advance(now)?;
        if !confirmed {
            return Err(Error::Denied);
        }
        let record = self.records.get_mut(&slot.locator).ok_or(Error::Missing)?;
        if &record.slot != slot {
            return Err(Error::Denied);
        }
        if record.state == State::Deleted {
            return Ok(());
        }
        record.state = State::Revoked;
        authority
            .revoke_credential(now, slot.locator)
            .map_err(|_| Error::Broker)?;
        if authority.has_unresolved_credential(slot.locator) {
            return Err(Error::Busy);
        }
        let result = delete_verified(&mut self.backend, &slot.target());
        match result {
            Ok(()) => {
                record.state = State::Deleted;
                Ok(())
            }
            Err(_) => {
                record.state = State::Uncertain;
                Err(Error::Uncertain)
            }
        }
    }
}

/// Fail-closed log projection for secret-bearing operations. Raw stdout,
/// stderr, headers and errors are deliberately not published: transformed,
/// split or unknown secrets cannot be reliably detected by substring filters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogStatus {
    Suppressed,
    Completed,
    Failed,
    Cancelled,
    Unknown,
}
impl LogStatus {
    pub fn public_message(self) -> &'static str {
        match self {
            Self::Suppressed => "credential-bearing output suppressed",
            Self::Completed => "operation completed",
            Self::Failed => "operation failed",
            Self::Cancelled => "operation cancelled",
            Self::Unknown => "operation outcome unknown",
        }
    }
}
