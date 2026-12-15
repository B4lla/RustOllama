//! Canonical, content-addressed remote configuration. The manifest hash is
//! SHA-256 of exact versioned bytes, not a provider signature or trust grant.
//! The digest field is zero on the wire, avoiding self-referential hashing.
use super::{Channel, Entry, Error, Hash, entry_digest};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const MAX_BYTES: usize = 16 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    format: u16,
    entry: Entry,
}

fn encode_unsealed(entry: &Entry) -> Result<Vec<u8>, Error> {
    if entry.channel != Channel::RemoteHttp
        || !entry.key.id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err(Error::Invalid);
    }
    let mut normalized = entry.clone();
    // Validate all non-hash fields using the catalog's exact grammar.
    normalized.manifest_sha256 = [1; 32];
    entry_digest(&normalized)?;
    normalized.manifest_sha256 = [0; 32];
    let bytes = serde_json::to_vec(&Wire { format: 1, entry: normalized })
        .map_err(|_| Error::Parse)?;
    if bytes.len() > MAX_BYTES { return Err(Error::Capacity); }
    Ok(bytes)
}

/// Explicit draft only. Do not call on existing installed revisions to
/// silently upgrade their identity; a new review and version are required.
pub fn seal(mut entry: Entry) -> Result<Entry, Error> {
    if entry.manifest_sha256 != [0; 32] { return Err(Error::Denied); }
    entry.manifest_sha256 = Sha256::digest(encode_unsealed(&entry)?).into();
    Ok(entry)
}

/// Exact bytes to write to the artifact CAS under the reviewed hash.
pub fn bytes(entry: &Entry) -> Result<Vec<u8>, Error> {
    let bytes = encode_unsealed(entry)?;
    let hash: Hash = Sha256::digest(&bytes).into();
    if hash != entry.manifest_sha256 { return Err(Error::Stale); }
    Ok(bytes)
}

/// Stable scoped CAS reference proposal for newly reviewed manifests.
/// Does not reserve the reference or write bytes. An existing reference
/// must be verified by the host; a tombstone must never be recreated.
pub fn reference(entry: &Entry) -> Result<String, Error> {
    bytes(entry)?;
    use std::fmt::Write as _;
    let mut name = String::from("mcp-manifest-");
    for byte in entry.manifest_sha256 {
        write!(&mut name, "{byte:02x}").map_err(|_| Error::Invalid)?;
    }
    Ok(name)
}

/// Strict canonical decode, checking physical hash, syntax, format, and
/// normalized representation. Never promotes trust or restores accounts.
pub fn decode(bytes: &[u8], expected: Hash) -> Result<Entry, Error> {
    if bytes.is_empty() || bytes.len() > MAX_BYTES { return Err(Error::Capacity); }
    let hash: Hash = Sha256::digest(bytes).into();
    if hash != expected || expected == [0; 32] { return Err(Error::Stale); }
    let wire: Wire = serde_json::from_slice(bytes).map_err(|_| Error::Parse)?;
    if wire.format != 1 || wire.entry.manifest_sha256 != [0; 32] { return Err(Error::Invalid); }
    let entry = seal(wire.entry)?;
    if entry.manifest_sha256 != expected || self::bytes(&entry)?.as_slice() != bytes {
        return Err(Error::Stale);
    }
    Ok(entry)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_bytes_round_trip_and_tampering_is_rejected() -> Result<(), Error> {
        let entry = super::super::initial::draft("stripe")?;
        let original = bytes(&entry)?;
        assert_eq!(decode(&original, entry.manifest_sha256)?, entry);
        assert_eq!(reference(&entry)?.len(), "mcp-manifest-".len() + 64);
        let mut changed = entry.clone();
        changed.endpoint = Some("https://example.com/mcp".into());
        assert!(bytes(&changed).is_err());
        let mut padded = original.clone();
        padded.push(b' ');
        let padded_hash: Hash = Sha256::digest(&padded).into();
        assert!(decode(&padded, padded_hash).is_err());
        assert!(decode(&original, [2; 32]).is_err());
        Ok(())
    }
}
