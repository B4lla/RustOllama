//! Publish only the sealed, owner-authorized terminal quality artifact
//! produced by persistence. No arbitrary bytes or digest-only grants.
//! Keep the Instance borrow alive while the existing SharedCas performs I/O.
use super::*;
use ai_performance::experiments::campaign::codec;
use ai_persistence::f24::quality_export::QualityExport;

const MAX_QUALITY_BYTES: usize = 64 * 1024;

fn quality_key(d: Digest) -> RefKey {
    RefKey { namespace: Namespace::Artifact, id: format!("f24-quality-{}", hex(d)) }
}
fn scope(identity: &CasScope) -> Scope {
    Scope {
        owner: identity.owner().as_str().into(),
        workspace: identity.workspace().as_str().into(),
        project: Some(identity.project().as_str().into()),
        conversation: None,
    }
}
fn checked(export: &QualityExport<'_>) -> Result<(Scope, RefKey, Payload), Error> {
    let identity = export.identity();
    if identity.digest() == [0; 32] || export.reservation() == [0; 32]
        || export.execution() == [0; 32] || export.execution() == export.reservation() {
        return Err(Error::Scope);
    }
    let bytes = export.bytes();
    if bytes.is_empty() || bytes.len() > MAX_QUALITY_BYTES {
        return Err(Error::Limit);
    }
    let digest = export.digest();
    if digest == [0; 32] || codec::hash(bytes) != digest { return Err(Error::Integrity); }
    Ok((scope(identity), quality_key(digest),
        Payload { sha256: hex(digest), bytes: bytes.len() as u64 }))
}

/// Verify through the exact live scoped reference and compare the actual
/// bytes with the independently resolved terminal artifact. No global
/// hash lookup, reference creation, resurrection or garbage collection.
pub async fn read_verified(cas: &mut SharedCas, export: &QualityExport<'_>)
    -> Result<Vec<u8>, Error> {
    let (scope, key, payload) = checked(export)?;
    let existing = cas.reference(&scope, &key).await?;
    if existing.key != key || existing.payload != payload || existing.retired_ms.is_some() {
        return Err(Error::Integrity);
    }
    let file = cas.read_verified(&scope, &key).await?;
    let mut bytes = Vec::new();
    file.take(payload.bytes + 1).read_to_end(&mut bytes)
        .map_err(|e| Error::Cas(CasError::Io(e)))?;
    if bytes != export.bytes() || codec::hash(&bytes) != export.digest() {
        return Err(Error::Integrity);
    }
    Ok(bytes)
}

/// Explicit historical publication. Requires the live-only exclusive
/// Instance capability, not a read export or an owner ID supplied by IPC.
/// Retry of an existing exact reference is idempotent; a retired or
/// conflicting reference cannot be revived. F03 retains quota enforcement.
pub async fn publish(cas: &mut SharedCas, export: &QualityExport<'_>,
    created_ms: u64, limits: Limits) -> Result<(), Error> {
    if !export.may_publish() { return Err(Error::Scope); }
    let (scope, key, payload) = checked(export)?;
    if created_ms == 0 || limits.max_blob_bytes == 0 || limits.max_library_bytes == 0
        || payload.bytes > limits.max_blob_bytes {
        return Err(Error::Limit);
    }
    match cas.reference(&scope, &key).await {
        Ok(existing) => {
            if existing.key != key || existing.payload != payload || existing.retired_ms.is_some() {
                return Err(Error::Integrity);
            }
        }
        Err(CasError::Missing) => {
            let receipt = cas.put(&scope, &key, &payload, created_ms, limits,
                export.bytes(), |_| true).await?;
            if receipt.reference.key != key || receipt.reference.payload != payload
                || receipt.reference.created_ms != created_ms || receipt.reference.retired_ms.is_some() {
                return Err(Error::Integrity);
            }
        }
        Err(e) => return Err(e.into()),
    }
    read_verified(cas, export).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quality_reference_separated_from_raw_and_other_digest() {
        let q = quality_key([3;32]);
        assert_eq!(q.namespace, Namespace::Artifact);
        assert_eq!(q.id, format!("f24-quality-{}", "03".repeat(32)));
        assert_ne!(q, super::super::key([3;32]));
        assert_ne!(q, quality_key([4;32]));
    }
}
