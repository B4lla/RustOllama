//! Windows Credential Manager adapter, explicitly machine-local persistence.
//! No global keyring defaults, generic target lookup, enumeration, fallback,
//! or serialization of errors. The F01 host must retain its authenticated
//! Windows user token and an exclusive per-user writer lease for the whole
//! lifetime. This module cannot establish that identity or lease by itself.
//! Other programs running as the same Windows user remain trusted.
use super::{BackendError, MAX_SECRET, OsStore, Secret};
use crate::credential_broker::{Hash, anchor};
use ai_domain::OwnerId;
use keyring_core::{Entry, Error as KeyringError, api::CredentialStoreApi};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use windows_native_keyring_store::Store;

const PREFIX: &str = "RustOllama.v1.";
const LABEL: &str = "RustOllama";
const USER: &str = "local-vault";
const ANCHOR_USER: &str = "local-anchor";
const ANCHOR_PREFIX: &str = "RustOllama.Anchor.v1.";
const ANCHOR_MAGIC: &[u8; 8] = b"RUSTANC1";

/// Only opaque generated vault locators. No arbitrary credential targets.
fn valid_target(target: &str) -> bool {
    target.strip_prefix(PREFIX).is_some_and(|id| {
        id.len() == 64
            && id
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            && id.bytes().any(|b| b != b'0')
    })
}

fn map_error(error: KeyringError) -> BackendError {
    match error {
        KeyringError::NoEntry => BackendError::NotFound,
        KeyringError::NoStorageAccess(_) | KeyringError::NoDefaultStore => {
            BackendError::Unavailable
        }
        KeyringError::BadEncoding(bytes) | KeyringError::BadDataFormat(bytes, _) => {
            drop(Secret(bytes));
            BackendError::Failed
        }
        _ => BackendError::Failed,
    }
}

/// A concrete OS backend. No Clone or Debug; all access is serialized by
/// the vault. Creating a Store object does not validate the current logon
/// session, so open() performs an explicit OS round-trip with random data.
/// The probe is restricted to a fresh owned target and never retries.
pub struct WindowsStore {
    store: Arc<Store>,
}

impl WindowsStore {
    /// Call only after F01 verifies current user and exclusive writer lease.
    /// A failed probe is a startup blocker, not a reason to use another
    /// backend. A failed cleanup may leave an inert random probe credential;
    /// no user secret is involved and no unknown target is deleted.
    pub fn open() -> Result<Self, BackendError> {
        let store = Store::new().map_err(map_error)?;
        let mut this = Self { store };
        let mut locator = [0u8; 32];
        getrandom::fill(&mut locator).map_err(|_| BackendError::Unavailable)?;
        let mut target = String::from(PREFIX);
        use std::fmt::Write;
        for byte in locator {
            let _ = write!(&mut target, "{byte:02x}");
        }
        let mut secret = Secret(vec![0u8; 32]);
        getrandom::fill(&mut secret.0).map_err(|_| BackendError::Unavailable)?;
        match this.read(&target) {
            Err(BackendError::NotFound) => {}
            Ok(bytes) => {
                drop(Secret(bytes));
                return Err(BackendError::Failed);
            }
            Err(error) => return Err(error),
        }
        // Do not compensate a failed/ambiguous create by deleting a target
        // whose ownership has not been proven.
        this.write(&target, &secret.0)?;
        let observed = Secret(this.read(&target)?);
        if observed.0 != secret.0 {
            return Err(BackendError::Failed);
        }
        this.delete(&target)?;
        match this.read(&target) {
            Err(BackendError::NotFound) => Ok(this),
            Ok(bytes) => {
                drop(Secret(bytes));
                Err(BackendError::Failed)
            }
            Err(error) => Err(error),
        }
    }

    fn entry(&self, target: &str) -> Result<Entry, BackendError> {
        if !valid_target(target) {
            return Err(BackendError::Failed);
        }
        let modifiers = HashMap::from([("target", target), ("persistence", "Local")]);
        self.store
            .build(LABEL, USER, Some(&modifiers))
            .map_err(map_error)
    }

    /// The persistence modifier only controls future writes. Existing
    /// credentials must be checked independently on every operation.
    fn local(entry: &Entry) -> Result<(), BackendError> {
        require_local(entry, USER)
    }
}

fn require_local(entry: &Entry, username: &str) -> Result<(), BackendError> {
    let attrs = entry.get_attributes().map_err(map_error)?;
    if attrs
        .get("persistence")
        .is_some_and(|value| value.eq_ignore_ascii_case("Local"))
        && attrs.get("username").is_some_and(|value| value == username)
    {
        Ok(())
    } else {
        Err(BackendError::Failed)
    }
}

impl OsStore for WindowsStore {
    fn read(&mut self, target: &str) -> Result<Vec<u8>, BackendError> {
        let entry = self.entry(target)?;
        Self::local(&entry)?;
        let bytes = Secret(entry.get_secret().map_err(|error| {
            // Once existence was observed, a disappearance is ambiguous,
            // not an authoritative absence for the vault create gate.
            match map_error(error) {
                BackendError::NotFound => BackendError::Failed,
                error => error,
            }
        })?);
        if bytes.0.is_empty() || bytes.0.len() > MAX_SECRET {
            return Err(BackendError::Failed);
        }
        // Recheck local persistence after retrieval. The host lease is
        // essential: these separate observations are not atomic.
        Self::local(&entry).map_err(|_| BackendError::Failed)?;
        let mut bytes = bytes;
        Ok(std::mem::take(&mut bytes.0))
    }

    fn write(&mut self, target: &str, secret: &[u8]) -> Result<(), BackendError> {
        if secret.is_empty() || secret.len() > MAX_SECRET {
            return Err(BackendError::Failed);
        }
        let entry = self.entry(target)?;
        // Credential Manager's set_secret is an upsert; refuse replacement.
        // This is safe only under the trusted exclusive writer contract.
        match entry.get_attributes().map_err(map_error) {
            Err(BackendError::NotFound) => {}
            Ok(_) => return Err(BackendError::Failed),
            Err(error) => return Err(error),
        }
        entry
            .set_secret(secret)
            .map_err(|error| match map_error(error) {
                BackendError::NotFound => BackendError::Failed,
                error => error,
            })?;
        Self::local(&entry).map_err(|_| BackendError::Failed)
    }

    fn delete(&mut self, target: &str) -> Result<(), BackendError> {
        let entry = self.entry(target)?;
        Self::local(&entry)?;
        entry.delete_credential().map_err(map_error)
    }
}

/// Separate machine-local TLS namespace, never the provider vault user.
pub struct WindowsTlsStore {
    store: Arc<Store>,
}
const TLS_USER: &str = "local-rpc-tls";

impl WindowsTlsStore {
    pub fn open() -> Result<Self, BackendError> {
        Ok(Self { store: Store::new().map_err(map_error)? })
    }
    fn entry(&self, id: super::tls_keys::KeyId) -> Result<Entry, BackendError> {
        let target = id.target();
        let modifiers = HashMap::from([("target", target.as_str()), ("persistence", "Local")]);
        self.store.build(LABEL, TLS_USER, Some(&modifiers)).map_err(map_error)
    }
}
impl super::tls_keys::TlsKeyStore for WindowsTlsStore {
    fn create(&mut self, id: super::tls_keys::KeyId, key: &super::tls_keys::KeyMaterial)
        -> Result<(), BackendError> {
        let entry = self.entry(id)?;
        match entry.get_attributes().map_err(map_error) {
            Err(BackendError::NotFound) => {}
            Ok(_) => return Err(BackendError::Failed),
            Err(error) => return Err(error),
        }
        key.with_pkcs8(|bytes| {
            entry.set_secret(bytes).map_err(map_error)?;
            require_local(&entry, TLS_USER)?;
            let observed = Secret(entry.get_secret().map_err(map_error)?);
            if observed.0.len() != bytes.len()
                || observed.0.iter().zip(bytes).fold(0u8, |d, (a, b)| d | (*a ^ *b)) != 0
            {
                return Err(BackendError::Failed);
            }
            require_local(&entry, TLS_USER)
        })
    }
    fn load(&mut self, id: super::tls_keys::KeyId)
        -> Result<super::tls_keys::KeyMaterial, BackendError> {
        let entry = self.entry(id)?;
        require_local(&entry, TLS_USER)?;
        let mut secret = Secret(entry.get_secret().map_err(|error| {
            match map_error(error) {
                BackendError::NotFound => BackendError::Failed,
                error => error,
            }
        })?);
        require_local(&entry, TLS_USER).map_err(|_| BackendError::Failed)?;
        super::tls_keys::KeyMaterial::new(std::mem::take(&mut secret.0))
    }
    fn delete(&mut self, id: super::tls_keys::KeyId) -> Result<(), BackendError> {
        let entry = self.entry(id)?;
        require_local(&entry, TLS_USER)?;
        entry.delete_credential().map_err(map_error)?;
        match entry.get_attributes().map_err(map_error) {
            Err(BackendError::NotFound) => Ok(()),
            Ok(_) => Err(BackendError::Failed),
            Err(error) => Err(error),
        }
    }
}

/// Independent witness for application-database rollback on Windows.
///
/// This is NOT a TPM counter or protection against restoration of Windows
/// itself, Credential Manager backup, malicious same-user code or a
/// compromised OS. The host MUST establish the authenticated Windows
/// principal, keep the installation identifier outside application backups,
/// exclude the witness from backup/restore, and hold the one canonical
/// per-principal writer lease. Without those properties use a stronger
/// external anchor; there is no automatic fallback.
///
/// Credential Manager has no native compare-and-exchange API. Serialization
/// here is local to this instance; cross-process serialization depends on
/// the retained host lease. Never expose the store or writes over IPC.
pub(crate) struct WindowsApplicationAnchor {
    owner: OwnerId,
    installation: Hash,
    store: Mutex<Arc<Store>>,
}

fn anchor_error(error: BackendError) -> anchor::Error {
    match error {
        BackendError::Unavailable => anchor::Error::Unavailable,
        BackendError::NotFound | BackendError::Failed => anchor::Error::Mismatch,
    }
}

fn anchor_key_digest(key: &anchor::Key) -> Hash {
    let mut hash = Sha256::new();
    hash.update(b"rustollama.windows.application.anchor.v1");
    hash.update(key.installation());
    hash.update([match key.kind() {
        anchor::Kind::Authority => 1,
        anchor::Kind::Vault => 2,
    }]);
    let owner = key.owner().as_str().as_bytes();
    hash.update((owner.len() as u64).to_be_bytes());
    hash.update(owner);
    hash.finalize().into()
}

fn anchor_target(key_digest: Hash) -> String {
    use std::fmt::Write;
    let mut target = String::from(ANCHOR_PREFIX);
    for byte in key_digest {
        let _ = write!(&mut target, "{byte:02x}");
    }
    target
}

fn encode_stamp(key_digest: Hash, stamp: anchor::Stamp) -> [u8; 80] {
    let mut bytes = [0; 80];
    bytes[..8].copy_from_slice(ANCHOR_MAGIC);
    bytes[8..40].copy_from_slice(&key_digest);
    bytes[40..48].copy_from_slice(&stamp.revision.to_be_bytes());
    bytes[48..].copy_from_slice(&stamp.digest);
    bytes
}

fn decode_stamp(key_digest: Hash, bytes: &[u8]) -> Result<anchor::Stamp, anchor::Error> {
    if bytes.len() != 80 || &bytes[..8] != ANCHOR_MAGIC || bytes[8..40] != key_digest {
        return Err(anchor::Error::Mismatch);
    }
    let revision = u64::from_be_bytes(
        bytes[40..48]
            .try_into()
            .map_err(|_| anchor::Error::Mismatch)?,
    );
    let digest: Hash = bytes[48..]
        .try_into()
        .map_err(|_| anchor::Error::Mismatch)?;
    if digest == [0; 32] {
        return Err(anchor::Error::Mismatch);
    }
    Ok(anchor::Stamp { revision, digest })
}

impl WindowsApplicationAnchor {
    pub(crate) fn new(owner: OwnerId, installation: Hash) -> Result<Self, anchor::Error> {
        if installation == [0; 32] {
            return Err(anchor::Error::Invalid);
        }
        let store = Store::new().map_err(map_error).map_err(anchor_error)?;
        Ok(Self {
            owner,
            installation,
            store: Mutex::new(store),
        })
    }

    fn entry(&self, store: &Arc<Store>, key: &anchor::Key) -> Result<Entry, anchor::Error> {
        if key.owner() != &self.owner || key.installation() != self.installation {
            return Err(anchor::Error::Invalid);
        }
        let target = anchor_target(anchor_key_digest(key));
        let modifiers = HashMap::from([("target", target.as_str()), ("persistence", "Local")]);
        store
            .build(LABEL, ANCHOR_USER, Some(&modifiers))
            .map_err(map_error)
            .map_err(anchor_error)
    }

    fn read_entry(entry: &Entry, key_digest: Hash) -> Result<Option<anchor::Stamp>, anchor::Error> {
        match require_local(entry, ANCHOR_USER) {
            Err(BackendError::NotFound) => return Ok(None),
            Err(error) => return Err(anchor_error(error)),
            Ok(()) => {}
        }
        // Once observed, disappearance is a mismatch, never a new slot.
        let bytes = Secret(
            entry
                .get_secret()
                .map_err(map_error)
                .map_err(anchor_error)?,
        );
        require_local(entry, ANCHOR_USER).map_err(anchor_error)?;
        Ok(Some(decode_stamp(key_digest, &bytes.0)?))
    }
}

impl anchor::Store for WindowsApplicationAnchor {
    fn read(&self, key: &anchor::Key) -> Result<Option<anchor::Stamp>, anchor::Error> {
        let store = self.store.lock().map_err(|_| anchor::Error::Unavailable)?;
        let entry = self.entry(&store, key)?;
        Self::read_entry(&entry, anchor_key_digest(key))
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
                Some(previous) => previous.revision.checked_add(1) != Some(next.revision),
            }
        {
            return Err(anchor::Error::Invalid);
        }
        let store = self.store.lock().map_err(|_| anchor::Error::Unavailable)?;
        let entry = self.entry(&store, key)?;
        let digest = anchor_key_digest(key);
        if Self::read_entry(&entry, digest)? != expected {
            return Err(anchor::Error::Conflict);
        }
        entry
            .set_secret(&encode_stamp(digest, next))
            .map_err(map_error)
            .map_err(anchor_error)?;
        if Self::read_entry(&entry, digest)? != Some(next) {
            return Err(anchor::Error::Mismatch);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_opaque_nonzero_lowercase_targets_are_accepted() {
        assert!(valid_target(&format!("{PREFIX}{}", "a".repeat(64))));
        for target in [
            "other".to_owned(),
            format!("{PREFIX}{}", "0".repeat(64)),
            format!("{PREFIX}{}", "A".repeat(64)),
            format!("{PREFIX}{}", "a".repeat(63)),
            format!("{PREFIX}{}\\x", "a".repeat(64)),
        ] {
            assert!(!valid_target(&target));
        }
    }

    #[test]
    fn error_mapping_never_treats_invalid_or_locked_as_missing() {
        assert_eq!(map_error(KeyringError::NoEntry), BackendError::NotFound);
        assert_eq!(
            map_error(KeyringError::Invalid(
                "fixture".to_owned(),
                "fixture".to_owned()
            )),
            BackendError::Failed
        );
        assert_eq!(
            map_error(KeyringError::NoDefaultStore),
            BackendError::Unavailable
        );
        assert_eq!(
            map_error(KeyringError::BadEncoding(vec![1, 2, 3])),
            BackendError::Failed
        );
    }

    #[test]
    fn application_anchor_encoding_binds_owner_installation_and_kind() {
        let owner =
            OwnerId::parse("fixture-owner").unwrap_or_else(|_| panic!("fixture operation failed"));
        let authority = anchor::Key::new([1; 32], owner.clone(), anchor::Kind::Authority)
            .unwrap_or_else(|_| panic!("fixture operation failed"));
        let vault = anchor::Key::new([1; 32], owner.clone(), anchor::Kind::Vault)
            .unwrap_or_else(|_| panic!("fixture operation failed"));
        let other = anchor::Key::new([2; 32], owner, anchor::Kind::Authority)
            .unwrap_or_else(|_| panic!("fixture operation failed"));
        let stamp = anchor::Stamp {
            revision: 23,
            digest: [3; 32],
        };
        let key = anchor_key_digest(&authority);
        let mut bytes = encode_stamp(key, stamp);
        assert_eq!(decode_stamp(key, &bytes), Ok(stamp));
        assert_ne!(anchor_target(key), anchor_target(anchor_key_digest(&vault)));
        assert!(decode_stamp(anchor_key_digest(&vault), &bytes).is_err());
        assert!(decode_stamp(anchor_key_digest(&other), &bytes).is_err());
        assert!(decode_stamp(key, &bytes[..79]).is_err());
        bytes[48..].fill(0);
        assert!(decode_stamp(key, &bytes).is_err());
    }

    /// Real persistent Windows witness and SQLite rollback, with synthetic
    /// credentials and a disposable runner. No personal account or tokens.
    #[tokio::test]
    #[ignore = "requires disposable Windows logon and exclusive writer"]
    async fn windows_application_anchor_rejects_restored_sqlite() {
        use super::super::{Purpose, Slot};
        use crate::credential_broker::{host, startup};
        use crate::{AccountId, AccountKey, ProviderId};
        use sqlx::sqlite::SqlitePoolOptions;

        struct Clock(u64);
        impl host::Clock for Clock {
            fn now_ms(&self) -> Result<u64, host::Error> {
                Ok(self.0)
            }
        }

        async fn pool() -> sqlx::SqlitePool {
            let pool = SqlitePoolOptions::new()
                .max_connections(1)
                .connect("sqlite::memory:")
                .await
                .unwrap_or_else(|_| panic!("fixture operation failed"));
            sqlx::raw_sql(include_str!(
                "../../../../docs/evidence/f12a-f19e-credential-broker/credential-journal-candidate.sql"
            ))
            .execute(&pool)
            .await
            .unwrap_or_else(|_| panic!("fixture operation failed"));
            pool
        }

        let db = pool().await;
        let restored = pool().await;
        let owner =
            OwnerId::parse("fixture-owner").unwrap_or_else(|_| panic!("fixture operation failed"));
        let mut installation = [0; 32];
        getrandom::fill(&mut installation).unwrap_or_else(|_| panic!("fixture operation failed"));
        let dir = tempfile::tempdir().unwrap_or_else(|_| panic!("fixture operation failed"));
        let path = dir.path().join("credential.lease");
        std::fs::File::create(&path).unwrap_or_else(|_| panic!("fixture operation failed"));
        let config = |db: &sqlx::SqlitePool| {
            startup::Configuration::windows_application_backup_anchor(
                db.clone(),
                owner.clone(),
                installation,
                startup::Lease::acquire(&path)
                    .unwrap_or_else(|_| panic!("fixture operation failed")),
                true,
            )
            .unwrap_or_else(|_| panic!("fixture operation failed"))
        };
        let startup::Started::Suspended(mut service) = config(&db)
            .provision_windows(&Clock(1), true)
            .await
            .unwrap_or_else(|_| panic!("fixture operation failed"))
        else {
            panic!("unexpected recovery");
        };
        // Restore candidate contains the authentic older metadata, not a
        // malformed or fabricated snapshot.
        let (a_rev, a_raw): (i64, String) =
            sqlx::query_as("SELECT revision,snapshot FROM credential_authority")
                .fetch_one(&db)
                .await
                .unwrap_or_else(|_| panic!("fixture operation failed"));
        let (v_rev, v_raw): (i64, String) =
            sqlx::query_as("SELECT revision,snapshot FROM credential_registry")
                .fetch_one(&db)
                .await
                .unwrap_or_else(|_| panic!("fixture operation failed"));
        sqlx::query("INSERT INTO credential_authority VALUES (1,?,?,?)")
            .bind(owner.as_str())
            .bind(a_rev)
            .bind(a_raw)
            .execute(&restored)
            .await
            .unwrap_or_else(|_| panic!("fixture operation failed"));
        sqlx::query("INSERT INTO credential_registry VALUES (?,?,?)")
            .bind(owner.as_str())
            .bind(v_rev)
            .bind(v_raw)
            .execute(&restored)
            .await
            .unwrap_or_else(|_| panic!("fixture operation failed"));
        service
            .set_available(2, true, true)
            .await
            .unwrap_or_else(|_| panic!("fixture operation failed"));
        let mut locator = [0; 32];
        getrandom::fill(&mut locator).unwrap_or_else(|_| panic!("fixture operation failed"));
        let slot = Slot {
            locator,
            generation: 1,
            account: AccountKey {
                owner: owner.clone(),
                provider: ProviderId::parse("fixture")
                    .unwrap_or_else(|_| panic!("fixture operation failed")),
                account: AccountId::parse("fixture-account")
                    .unwrap_or_else(|_| panic!("fixture operation failed")),
            },
            purpose: Purpose::Git,
            expires_ms: 100,
        };
        service
            .create(
                3,
                slot.clone(),
                Secret::from_bytes(vec![7; 32])
                    .unwrap_or_else(|_| panic!("fixture operation failed")),
                true,
            )
            .await
            .unwrap_or_else(|_| panic!("fixture operation failed"));
        service
            .remove(4, &slot, true)
            .await
            .unwrap_or_else(|_| panic!("fixture operation failed"));
        let revisions = service.revisions();
        assert!(revisions.0 > 0 && revisions.1 > 0);
        drop(service);
        assert!(
            config(&restored)
                .reopen(&Clock(5), || -> Result<WindowsStore, BackendError> {
                    panic!("rollback must fail before OS probe")
                })
                .await
                .is_err()
        );
        let startup::Started::Suspended(service) = config(&db)
            .reopen_windows(&Clock(6))
            .await
            .unwrap_or_else(|_| panic!("fixture operation failed"))
        else {
            panic!("unexpected recovery");
        };
        assert!(!service.available());
        drop(service);
        // Fixture cleanup only: never expose deletion of real stamps.
        let _lease =
            startup::Lease::acquire(&path).unwrap_or_else(|_| panic!("fixture operation failed"));
        let witness = WindowsApplicationAnchor::new(owner.clone(), installation)
            .unwrap_or_else(|_| panic!("fixture operation failed"));
        let store = witness
            .store
            .lock()
            .unwrap_or_else(|_| panic!("fixture operation failed"));
        for kind in [anchor::Kind::Authority, anchor::Kind::Vault] {
            let key = anchor::Key::new(installation, owner.clone(), kind)
                .unwrap_or_else(|_| panic!("fixture operation failed"));
            let entry = witness
                .entry(&store, &key)
                .unwrap_or_else(|_| panic!("fixture operation failed"));
            require_local(&entry, ANCHOR_USER)
                .unwrap_or_else(|_| panic!("fixture operation failed"));
            entry
                .delete_credential()
                .unwrap_or_else(|_| panic!("fixture operation failed"));
        }
    }

    /// Explicit opt-in under a disposable Windows user, never run in the
    /// ordinary suite. The probe itself exercises actual OS write/read/delete.
    #[test]
    #[ignore = "requires authenticated Windows test user and exclusive lease"]
    fn windows_credential_manager_roundtrip() {
        let Ok(_store) = WindowsStore::open() else {
            panic!("Windows vault probe failed");
        };
    }
}
