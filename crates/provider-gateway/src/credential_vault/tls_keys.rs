//! Trusted in-process inference-key namespace, separate from provider vaults.
use super::{BackendError, MAX_SECRET, Secret};
use crate::credential_broker::Hash;

pub(crate) const PREFIX: &str = "RustOllama.RpcTls.v1.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyId(Hash);

impl KeyId {
    pub fn new(value: Hash) -> Result<Self, BackendError> {
        if value == [0; 32] {
            return Err(BackendError::Failed);
        }
        Ok(Self(value))
    }

    pub(crate) fn target(self) -> String {
        use std::fmt::Write;
        let mut target = String::from(PREFIX);
        for byte in self.0 {
            let _ = write!(&mut target, "{byte:02x}");
        }
        target
    }
}

/// Best-effort clearing of the temporary host buffer, not the TLS provider.
pub struct KeyMaterial(Secret);

impl KeyMaterial {
    pub fn new(bytes: Vec<u8>) -> Result<Self, BackendError> {
        let secret = Secret(bytes);
        if secret.0.is_empty() || secret.0.len() > MAX_SECRET {
            return Err(BackendError::Failed);
        }
        Ok(Self(secret))
    }

    /// Trusted local code only; never use to export or log keys.
    pub fn with_pkcs8<T>(&self, consume: impl FnOnce(&[u8]) -> T) -> T {
        consume(&self.0.0)
    }
}

/// Requires authenticated host principal and exclusive writer lease.
/// No replacement, implicit retry, provider target or plaintext fallback.
pub trait TlsKeyStore {
    fn create(&mut self, id: KeyId, key: &KeyMaterial) -> Result<(), BackendError>;
    fn load(&mut self, id: KeyId) -> Result<KeyMaterial, BackendError>;
    fn delete(&mut self, id: KeyId) -> Result<(), BackendError>;
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn separate_namespace_and_bounded_material() {
        let id = KeyId::new([1; 32]).unwrap_or_else(|_| panic!("fixture id"));
        assert!(id.target().starts_with(PREFIX));
        assert!(!id.target().starts_with("RustOllama.v1."));
        assert!(KeyId::new([0; 32]).is_err());
        assert!(KeyMaterial::new(vec![0; MAX_SECRET + 1]).is_err());
        assert!(KeyMaterial::new(Vec::new()).is_err());
    }
}
