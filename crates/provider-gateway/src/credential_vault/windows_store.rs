//! Windows Credential Manager adapter, explicitly machine-local persistence.
//! No global keyring defaults, generic target lookup, enumeration, fallback,
//! or serialization of errors. The F01 host must retain its authenticated
//! Windows user token and an exclusive per-user writer lease for the whole
//! lifetime. This module cannot establish that identity or lease by itself.
//! Other programs running as the same Windows user remain trusted.
use super::{BackendError, MAX_SECRET, OsStore, Secret};
use keyring_core::{Entry, Error as KeyringError, api::CredentialStoreApi};
use std::{collections::HashMap, sync::Arc};
use windows_native_keyring_store::Store;

const PREFIX: &str = "RustOllama.v1.";
const LABEL: &str = "RustOllama";
const USER: &str = "local-vault";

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
        let attrs = entry.get_attributes().map_err(map_error)?;
        if attrs
            .get("persistence")
            .is_some_and(|value| value.eq_ignore_ascii_case("Local"))
            && attrs.get("username").is_some_and(|value| value == USER)
        {
            Ok(())
        } else {
            Err(BackendError::Failed)
        }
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
