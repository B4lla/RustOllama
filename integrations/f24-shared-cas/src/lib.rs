//! F24 raw evidence in the existing F03 SharedCas; no new DB, CAS root or
//! synchronous block_on. The host supplies the already-open shared store
//! and an identity obtained through Instance::f24_cas_scope.
use ai_model_store::{Error as CasError, shared::{SharedCas, Scope, RefKey, Namespace, Payload, Limits}};
use ai_performance::{experiments::campaign::{provenance, trial::evidence::{Object, Store, Root, RootStore}}, transport::Digest};
use ai_persistence::f24::CasScope;
use std::io::Read;

#[cfg(target_os = "linux")]
pub mod quality;

#[derive(Debug)]
pub enum Error { Scope, Integrity, Limit, Cas(CasError) }
impl From<CasError> for Error {
    fn from(e: CasError) -> Self { Self::Cas(e) }
}
fn hex(d: Digest) -> String {
    use std::fmt::Write as _;
    let mut value = String::with_capacity(64);
    for b in d { let _ = write!(&mut value, "{b:02x}"); }
    value
}
fn key(d: Digest) -> RefKey {
    RefKey { namespace: Namespace::Artifact, id: format!("f24-raw-{}", hex(d)) }
}
fn root_key(d: Digest) -> RefKey {
    RefKey { namespace: Namespace::Artifact, id: format!("f24-root-{}", hex(d)) }
}
pub struct Evidence<'a> {
    cas: &'a mut SharedCas,
    scope: Scope,
    digest: Digest,
    limits: Limits,
    /// Host CAS timestamp, not a peer's clock or F20 monotonic deadline.
    created_ms: u64,
    last_error: Option<Error>,
}
impl<'a> Evidence<'a> {
    pub fn new(cas: &'a mut SharedCas, identity: &CasScope, limits: Limits, created_ms: u64) -> Result<Self, Error> {
        if identity.digest() == [0; 32] || created_ms == 0
            || limits.max_blob_bytes == 0 || limits.max_library_bytes == 0 {
            return Err(Error::Limit);
        }
        let scope = Scope {
            owner: identity.owner().as_str().into(),
            workspace: identity.workspace().as_str().into(),
            project: Some(identity.project().as_str().into()),
            conversation: None,
        };
        Ok(Self { cas, scope, digest: identity.digest(), limits, created_ms, last_error: None })
    }
    pub fn last_error(&self) -> Option<&Error> { self.last_error.as_ref() }
    pub async fn read_raw(&mut self, scope: Digest, digest: Digest, limit: usize) -> Result<Vec<u8>, Error> {
        if scope != self.digest || digest == [0; 32] { return Err(Error::Scope); }
        let limit = limit.min(provenance::MAX_ARTIFACT_BYTES);
        if limit == 0 { return Err(Error::Limit); }
        let k = key(digest);
        let expected = hex(digest);
        let reference = self.cas.reference(&self.scope, &k).await?;
        if reference.key != k || reference.retired_ms.is_some() || reference.payload.sha256 != expected {
            return Err(Error::Integrity);
        }
        if reference.payload.bytes == 0 || reference.payload.bytes > limit as u64 {
            return Err(Error::Limit);
        }
        let file = self.cas.read_verified(&self.scope, &k).await?;
        let mut bytes = Vec::new();
        file.take(reference.payload.bytes + 1).read_to_end(&mut bytes)
            .map_err(|e| Error::Cas(CasError::Io(e)))?;
        if bytes.len() as u64 != reference.payload.bytes
            || provenance::decode_raw(&bytes, digest).is_err() {
            return Err(Error::Integrity);
        }
        Ok(bytes)
    }
    async fn read_bundle(&mut self, scope: Digest, digest: Digest, limit: usize) -> Result<Vec<u8>, Error> {
        if scope != self.digest || digest == [0; 32] { return Err(Error::Scope); }
        let limit = limit.min(ai_performance::experiments::campaign::codec::MAX_BUNDLE_BYTES);
        if limit == 0 { return Err(Error::Limit); }
        let k = root_key(digest);
        let reference = self.cas.reference(&self.scope, &k).await?;
        if reference.key != k || reference.retired_ms.is_some()
            || reference.payload.sha256 != hex(digest) {
            return Err(Error::Integrity);
        }
        if reference.payload.bytes == 0 || reference.payload.bytes > limit as u64 {
            return Err(Error::Limit);
        }
        let file = self.cas.read_verified(&self.scope, &k).await?;
        let mut bytes = Vec::new();
        file.take(reference.payload.bytes + 1).read_to_end(&mut bytes)
            .map_err(|e| Error::Cas(CasError::Io(e)))?;
        if bytes.len() as u64 != reference.payload.bytes
            || ai_performance::experiments::campaign::codec::hash(&bytes) != digest {
            return Err(Error::Integrity);
        }
        Ok(bytes)
    }
    async fn write_root(&mut self, root: &Root) -> Result<(), Error> {
        if root.scope() != self.digest { return Err(Error::Scope); }
        let bytes = root.bytes();
        if bytes.is_empty() || bytes.len() > ai_performance::experiments::campaign::codec::MAX_BUNDLE_BYTES
            || bytes.len() as u64 > self.limits.max_blob_bytes {
            return Err(Error::Limit);
        }
        let d = root.digest();
        if ai_performance::experiments::campaign::codec::hash(bytes) != d {
            return Err(Error::Integrity);
        }
        let k = root_key(d);
        let payload = Payload { sha256: hex(d), bytes: bytes.len() as u64 };
        match self.cas.reference(&self.scope, &k).await {
            Ok(existing) => {
                if existing.key != k || existing.payload != payload || existing.retired_ms.is_some() {
                    return Err(Error::Integrity);
                }
            }
            Err(CasError::Missing) => {
                let receipt = self.cas.put(&self.scope, &k, &payload, self.created_ms,
                    self.limits, bytes, |_| true).await?;
                if receipt.reference.key != k || receipt.reference.payload != payload
                    || receipt.reference.created_ms != self.created_ms || receipt.reference.retired_ms.is_some() {
                    return Err(Error::Integrity);
                }
            }
            Err(e) => return Err(e.into()),
        }
        if self.read_bundle(root.scope(), d, bytes.len()).await? != bytes {
            return Err(Error::Integrity);
        }
        Ok(())
    }
    async fn write(&mut self, object: &Object) -> Result<(), Error> {
        if object.scope() != self.digest { return Err(Error::Scope); }
        let bytes = object.bytes();
        if bytes.is_empty() || bytes.len() > provenance::MAX_ARTIFACT_BYTES
            || bytes.len() as u64 > self.limits.max_blob_bytes {
            return Err(Error::Limit);
        }
        let d = object.digest();
        provenance::decode_raw(bytes, d).map_err(|_| Error::Integrity)?;
        let k = key(d);
        let payload = Payload { sha256: hex(d), bytes: bytes.len() as u64 };
        match self.cas.reference(&self.scope, &k).await {
            Ok(existing) => {
                // Retry a prior exact reference, not a new created_ms.
                if existing.key != k || existing.payload != payload || existing.retired_ms.is_some() {
                    return Err(Error::Integrity);
                }
            }
            Err(CasError::Missing) => {
                let receipt = self.cas.put(&self.scope, &k, &payload, self.created_ms,
                    self.limits, bytes, |_| true).await?;
                if receipt.reference.key != k || receipt.reference.payload != payload
                    || receipt.reference.created_ms != self.created_ms || receipt.reference.retired_ms.is_some() {
                    return Err(Error::Integrity);
                }
            }
            Err(e) => return Err(e.into()),
        }
        // Verify bytes through the scope's live reference, never by global hash.
        let stored = self.read_raw(object.scope(), d, bytes.len()).await?;
        if stored != bytes { return Err(Error::Integrity); }
        Ok(())
    }
}
impl Store for Evidence<'_> {
    async fn persist(&mut self, object: &Object) -> bool {
        self.last_error = self.write(object).await.err();
        self.last_error.is_none()
    }
}

impl ai_performance::experiments::campaign::trial::evidence::Reader for Evidence<'_> {
    async fn read(&mut self, scope: Digest, digest: Digest, max: usize) -> Option<Vec<u8>> {
        match self.read_raw(scope, digest, max).await {
            Ok(bytes) => { self.last_error = None; Some(bytes) }
            Err(error) => { self.last_error = Some(error); None }
        }
    }
}

impl RootStore for Evidence<'_> {
    async fn persist_root(&mut self, root: &Root) -> bool {
        self.last_error = self.write_root(root).await.err();
        self.last_error.is_none()
    }
    async fn read_root(&mut self, scope: Digest, digest: Digest, max: usize) -> Option<Vec<u8>> {
        match self.read_bundle(scope, digest, max).await {
            Ok(bytes) => { self.last_error = None; Some(bytes) }
            Err(error) => { self.last_error = Some(error); None }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn raw_reference_has_separate_artifact_namespace_and_full_digest() {
        let a = key([1; 32]);
        let b = key([2; 32]);
        assert_eq!(a.namespace, Namespace::Artifact);
        assert_eq!(a.id, format!("f24-raw-{}", "01".repeat(32)));
        assert_ne!(a, b);
        assert_ne!(a, root_key([1; 32]));
        assert_eq!(root_key([1; 32]).id, format!("f24-root-{}", "01".repeat(32)));
    }
}
