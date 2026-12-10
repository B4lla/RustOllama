//! Bounded, authenticated backup lab format. Encryption does not authorize an
//! export or prove that the payload was assembled from eligible data.
use ring::{
    aead::{Aad, CHACHA20_POLY1305, LessSafeKey, Nonce, UnboundKey},
    hkdf::{HKDF_SHA256, Salt},
    rand::{SecureRandom, SystemRandom},
};
use sha2::{Digest, Sha256};
use std::ops::Range;
use zeroize::Zeroizing;

const MAGIC: &[u8; 8] = b"RAIBK\x01\0\0";
const SALT_LEN: usize = 32;
const RANDOM_HEADER_LEN: usize = SALT_LEN + ring::aead::NONCE_LEN;
#[cfg(test)]
const HEADER: usize = MAGIC.len() + RANDOM_HEADER_LEN;
pub(super) const VERSIONED_MAGIC: &[u8; 8] = b"RAIBK\x02\0\0";
pub(super) const VERSIONED_PREFIX_LEN: usize = 8 + 8 + 16;
const TAG: usize = ring::aead::MAX_TAG_LEN;
const INNER_HEADER: usize = 12;
const BLOB_HEADER: usize = 36;
const SQLITE_MAGIC: &[u8; 16] = b"SQLite format 3\0";
pub const MAX_LAB_BACKUP_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_LAB_BACKUP_BLOBS: usize = 4096;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BackupEnvelopeError {
    Format,
    Limit,
    Authentication,
    Payload,
    RandomUnavailable,
}

impl std::fmt::Display for BackupEnvelopeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Format => "unsupported backup envelope",
            Self::Limit => "backup envelope limit exceeded",
            Self::Authentication => "backup authentication failed",
            Self::Payload => "invalid backup payload",
            Self::RandomUnavailable => "system randomness unavailable",
        })
    }
}
impl std::error::Error for BackupEnvelopeError {}

/// A dedicated high-entropy secret, not a passphrase or a provider token.
/// This type owns and clears its copy. Storage and rotation belong to callers.
pub struct BackupLabKey(Zeroizing<[u8; 32]>);

impl BackupLabKey {
    pub fn from_secret(secret: Zeroizing<[u8; 32]>) -> Self {
        Self(secret)
    }

    pub fn generate_ephemeral() -> Result<Self, BackupEnvelopeError> {
        let mut bytes = Zeroizing::new([0; 32]);
        SystemRandom::new()
            .fill(&mut bytes[..])
            .map_err(|_| BackupEnvelopeError::RandomUnavailable)?;
        Ok(Self(bytes))
    }
}

/// Authenticated, structurally checked payload. Private buffers are cleared
/// on drop. SQLite semantic integrity and restore authority are not implied.
pub struct OpenedLabBackup {
    data: Zeroizing<Vec<u8>>,
    schema: u32,
    sqlite: Range<usize>,
    blobs: Vec<([u8; 32], Range<usize>)>,
}

impl OpenedLabBackup {
    pub fn schema(&self) -> u32 {
        self.schema
    }

    pub fn sqlite_bytes(&self) -> &[u8] {
        &self.data[self.sqlite.clone()]
    }

    pub fn blobs(&self) -> impl ExactSizeIterator<Item = (&[u8; 32], &[u8])> + '_ {
        self.blobs
            .iter()
            .map(|(hash, range)| (hash, &self.data[range.clone()]))
    }

    pub fn restore_authorized(&self) -> bool {
        false
    }
}

fn crypto(key: &BackupLabKey, header: &[u8]) -> Result<(LessSafeKey, Nonce), BackupEnvelopeError> {
    let salt_offset = header
        .len()
        .checked_sub(RANDOM_HEADER_LEN)
        .ok_or(BackupEnvelopeError::Format)?;
    let salt = Salt::new(HKDF_SHA256, &header[salt_offset..salt_offset + SALT_LEN]);
    let prk = salt.extract(&key.0[..]);
    let mut derived = Zeroizing::new([0; 32]);
    let context = if header.starts_with(VERSIONED_MAGIC) {
        [b"RustOllama/lab-backup/v2/ChaCha20-Poly1305".as_slice()]
    } else {
        [b"RustOllama/lab-backup/v1/ChaCha20-Poly1305".as_slice()]
    };
    prk.expand(&context, &CHACHA20_POLY1305)
        .and_then(|okm| okm.fill(&mut derived[..]))
        .map_err(|_| BackupEnvelopeError::Authentication)?;
    let nonce = Nonce::try_assume_unique_for_key(&header[salt_offset + SALT_LEN..])
        .map_err(|_| BackupEnvelopeError::Format)?;
    let unbound = UnboundKey::new(&CHACHA20_POLY1305, &derived[..])
        .map_err(|_| BackupEnvelopeError::Authentication)?;
    Ok((LessSafeKey::new(unbound), nonce))
}

fn read_u32(data: &[u8], offset: usize) -> Result<u32, BackupEnvelopeError> {
    let field: [u8; 4] = data
        .get(offset..offset + 4)
        .ok_or(BackupEnvelopeError::Payload)?
        .try_into()
        .map_err(|_| BackupEnvelopeError::Payload)?;
    Ok(u32::from_be_bytes(field))
}

fn sqlite_schema(bytes: &[u8]) -> Result<u32, BackupEnvelopeError> {
    // This is only a typed payload check, never a substitute for SQLite
    // integrity or for vetting a database as a permitted export.
    if bytes.len() < 100 || !bytes.starts_with(SQLITE_MAGIC) {
        return Err(BackupEnvelopeError::Payload);
    }
    let schema = read_u32(bytes, 60)?;
    if schema == 0 || schema > crate::CURRENT_SCHEMA_VERSION as u32 {
        return Err(BackupEnvelopeError::Payload);
    }
    Ok(schema)
}

/// Inspect and seal a synthetic/test SQLite snapshot and blob set in memory.
/// No plaintext staging, externally supplied nonce, or persistence side effect.
pub fn seal_lab_backup(
    key: &BackupLabKey,
    sqlite: &[u8],
    blobs: &[&[u8]],
) -> Result<Vec<u8>, BackupEnvelopeError> {
    seal_with_prefix(key, sqlite, blobs, MAGIC)
}

pub(super) fn seal_with_prefix(
    key: &BackupLabKey,
    sqlite: &[u8],
    blobs: &[&[u8]],
    prefix: &[u8],
) -> Result<Vec<u8>, BackupEnvelopeError> {
    if blobs.len() > MAX_LAB_BACKUP_BLOBS || sqlite.len() > MAX_LAB_BACKUP_BYTES {
        return Err(BackupEnvelopeError::Limit);
    }
    let mut body_len = INNER_HEADER + sqlite.len();
    for blob in blobs {
        body_len = body_len
            .checked_add(BLOB_HEADER)
            .and_then(|n| n.checked_add(blob.len()))
            .filter(|n| *n <= MAX_LAB_BACKUP_BYTES)
            .ok_or(BackupEnvelopeError::Limit)?;
    }
    if body_len > MAX_LAB_BACKUP_BYTES {
        return Err(BackupEnvelopeError::Limit);
    }
    let schema = sqlite_schema(sqlite)?;
    let mut sorted: Vec<([u8; 32], &[u8])> = blobs
        .iter()
        .map(|&bytes| (Sha256::digest(bytes).into(), bytes))
        .collect();
    sorted.sort_unstable_by_key(|(hash, _)| *hash);
    if sorted.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        return Err(BackupEnvelopeError::Payload);
    }
    let mut header = vec![0; prefix.len() + RANDOM_HEADER_LEN];
    header[..prefix.len()].copy_from_slice(prefix);
    SystemRandom::new()
        .fill(&mut header[prefix.len()..])
        .map_err(|_| BackupEnvelopeError::RandomUnavailable)?;
    let (cipher, nonce) = crypto(key, &header)?;
    let mut body = Zeroizing::new(Vec::with_capacity(body_len + TAG));
    body.extend(schema.to_be_bytes());
    body.extend((sqlite.len() as u32).to_be_bytes());
    body.extend((sorted.len() as u32).to_be_bytes());
    body.extend_from_slice(sqlite);
    for (hash, bytes) in sorted {
        body.extend_from_slice(&hash);
        body.extend((bytes.len() as u32).to_be_bytes());
        body.extend_from_slice(bytes);
    }
    cipher
        .seal_in_place_append_tag(nonce, Aad::from(&header), &mut *body)
        .map_err(|_| BackupEnvelopeError::Authentication)?;
    let mut output = Vec::with_capacity(header.len() + body.len());
    output.extend_from_slice(&header);
    output.extend_from_slice(&body);
    Ok(output)
}

/// Authenticate the whole frame before any SQLite/blob bytes can be observed.
pub fn open_lab_backup(
    key: &BackupLabKey,
    input: &[u8],
) -> Result<OpenedLabBackup, BackupEnvelopeError> {
    open_with_prefix(key, input, MAGIC, MAGIC.len())
}

/// Validate shape and size before a vault backend is contacted.
pub(super) fn check_shape(
    input: &[u8],
    magic: &[u8; 8],
    prefix_len: usize,
) -> Result<usize, BackupEnvelopeError> {
    let header_len = prefix_len + RANDOM_HEADER_LEN;
    if input.len() > header_len + MAX_LAB_BACKUP_BYTES + TAG {
        return Err(BackupEnvelopeError::Limit);
    }
    if input.len() < header_len + TAG || !input.starts_with(magic) {
        return Err(BackupEnvelopeError::Format);
    }
    Ok(header_len)
}

pub(super) fn open_with_prefix(
    key: &BackupLabKey,
    input: &[u8],
    magic: &[u8; 8],
    prefix_len: usize,
) -> Result<OpenedLabBackup, BackupEnvelopeError> {
    let header_len = check_shape(input, magic, prefix_len)?;
    let (header, encrypted) = input.split_at(header_len);
    let (cipher, nonce) = crypto(key, header)?;
    let mut data = Zeroizing::new(encrypted.to_vec());
    let size = cipher
        .open_in_place(nonce, Aad::from(header), &mut data)
        .map_err(|_| BackupEnvelopeError::Authentication)?
        .len();
    // Do not truncate before clearing: retain the entire allocation for Drop.
    let bytes = &data[..size];
    let schema = read_u32(bytes, 0)?;
    let sqlite_size = read_u32(bytes, 4)? as usize;
    let count = read_u32(bytes, 8)? as usize;
    if count > MAX_LAB_BACKUP_BLOBS {
        return Err(BackupEnvelopeError::Limit);
    }
    let end = INNER_HEADER
        .checked_add(sqlite_size)
        .ok_or(BackupEnvelopeError::Payload)?;
    let sqlite = INNER_HEADER..end;
    if sqlite_schema(
        bytes
            .get(sqlite.clone())
            .ok_or(BackupEnvelopeError::Payload)?,
    )? != schema
    {
        return Err(BackupEnvelopeError::Payload);
    }
    let mut blobs = Vec::with_capacity(count);
    let mut pos = end;
    let mut previous_hash = None;
    for _ in 0..count {
        let head_end = pos
            .checked_add(BLOB_HEADER)
            .filter(|n| *n <= size)
            .ok_or(BackupEnvelopeError::Payload)?;
        let hash: [u8; 32] = bytes[pos..pos + 32]
            .try_into()
            .map_err(|_| BackupEnvelopeError::Payload)?;
        let len = read_u32(bytes, pos + 32)? as usize;
        let payload_end = head_end
            .checked_add(len)
            .filter(|n| *n <= size)
            .ok_or(BackupEnvelopeError::Payload)?;
        let range = head_end..payload_end;
        let actual: [u8; 32] = Sha256::digest(&bytes[range.clone()]).into();
        if previous_hash.is_some_and(|prev| prev >= hash) || actual != hash {
            return Err(BackupEnvelopeError::Payload);
        }
        blobs.push((hash, range));
        previous_hash = Some(hash);
        pos = payload_end;
    }
    if pos != size {
        return Err(BackupEnvelopeError::Payload);
    }
    Ok(OpenedLabBackup {
        data,
        schema,
        sqlite,
        blobs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authenticated_but_inconsistent_content_is_still_rejected() -> Result<(), BackupEnvelopeError>
    {
        let key = BackupLabKey::generate_ephemeral()?;
        let mut sqlite = [0; 100];
        sqlite[..16].copy_from_slice(SQLITE_MAGIC);
        sqlite[60..64].copy_from_slice(&1_u32.to_be_bytes());
        let sealed = seal_lab_backup(&key, &sqlite, &[b"fixture"])?;
        let (header, encrypted) = sealed.split_at(HEADER);
        let (cipher, nonce) = crypto(&key, header)?;
        let mut original = Zeroizing::new(encrypted.to_vec());
        let length = cipher
            .open_in_place(nonce, Aad::from(header), &mut original)
            .map_err(|_| BackupEnvelopeError::Authentication)?
            .len();
        for index in [0, INNER_HEADER + sqlite.len(), length - 1] {
            let mut corrupted = Zeroizing::new(Vec::with_capacity(length + TAG));
            corrupted.extend_from_slice(&original[..length]);
            corrupted[index] ^= 1;
            // Each deliberately malformed test frame uses fresh randomness,
            // not the nonce of the known-good frame.
            let mut test_header = [0; HEADER];
            test_header[..MAGIC.len()].copy_from_slice(MAGIC);
            SystemRandom::new()
                .fill(&mut test_header[MAGIC.len()..])
                .map_err(|_| BackupEnvelopeError::RandomUnavailable)?;
            let (cipher, nonce) = crypto(&key, &test_header)?;
            cipher
                .seal_in_place_append_tag(nonce, Aad::from(test_header), &mut *corrupted)
                .map_err(|_| BackupEnvelopeError::Authentication)?;
            let mut frame = test_header.to_vec();
            frame.extend_from_slice(&corrupted);
            assert!(matches!(
                open_lab_backup(&key, &frame),
                Err(BackupEnvelopeError::Payload)
            ));
        }
        Ok(())
    }
}
