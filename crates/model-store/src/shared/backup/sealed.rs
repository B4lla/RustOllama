//! Authenticated encrypted full backup, opt-in laboratory. The host supplies
//! a high-entropy 256-bit key from its own approved key broker. No password
//! KDF, key persistence, auto-unlock, or key bytes in serde/Debug/logs.
//! XChaCha20-Poly1305 per 64 KiB frame; random 128-bit nonce prefix per file,
//! 64-bit frame counter. AAD binds header, bundle/role and sequence.
//! No plaintext archive is created. Restore/preview may decrypt the SQLite
//! index into an explicitly approved private scratch/destination directory.
use super::incremental::{RestoreReview, readonly, review_restore};
use super::*;
use chacha20poly1305::{
    Tag, XChaCha20Poly1305, XNonce,
    aead::{AeadInPlace, KeyInit},
};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use zeroize::Zeroizing;
pub(in crate::shared) mod authority;
pub(in crate::shared) mod delta;
pub(in crate::shared) mod journal;
pub(in crate::shared) mod key_recovery;

const MAGIC: &[u8; 8] = b"RAICAS01";
const HEADER: usize = 32;
const CHUNK: usize = 64 * 1024;
const TAG_BYTES: u64 = 16;
const MANIFEST: &str = "manifest.enc";

/// Opaque caller-owned key material. No Debug, Clone, Serialize or accessor.
/// The caller is responsible for durable key custody, OS keyring integration,
/// recovery, rotation, authorization and revocation. A key ID is not a secret.
pub struct BackupKey {
    id: String,
    bytes: Zeroizing<[u8; 32]>,
}
impl BackupKey {
    pub fn from_key_material(id: &str, bytes: Zeroizing<[u8; 32]>) -> Result<Self> {
        super::super::id(id)?;
        // A zero key is an obvious configuration error, not a general entropy test.
        if bytes.iter().all(|b| *b == 0) {
            return Err(Error::State);
        }
        Ok(Self {
            id: id.into(),
            bytes,
        })
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    fn cipher(&self) -> Result<XChaCha20Poly1305> {
        XChaCha20Poly1305::new_from_slice(&self.bytes[..]).map_err(|_| Error::Integrity)
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SealedManifest {
    version: u32,
    bundle_id: String,
    key_id: String,
    logical: BackupPlan,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EncryptedBackup {
    pub bundle_id: String,
    pub key_id: String,
    pub logical_plan_sha256: String,
    pub recorded_ms: u64,
    pub source_root_sha256: String,
    pub encrypted_bytes: u64,
    pub plaintext_bytes: u64,
    pub object_count: u64,
    pub authenticated_frames: bool,
    pub sqlite_semantics_checked: bool,
    pub routing_reactivated: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EncryptedRestoreReview {
    pub backup: EncryptedBackup,
    pub authority: RestoreReview,
    pub review_sha256: String,
}
fn random<const N: usize>() -> Result<[u8; N]> {
    let mut b = [0_u8; N];
    getrandom::fill(&mut b).map_err(|_| Error::State)?;
    Ok(b)
}
fn frames(n: u64) -> Result<u64> {
    Ok(if n == 0 {
        1
    } else {
        (n - 1)
            .checked_div(CHUNK as u64)
            .ok_or(Error::Limit)?
            .checked_add(1)
            .ok_or(Error::Limit)?
    })
}
fn encoded_len(n: u64) -> Result<u64> {
    n.checked_add(HEADER as u64)
        .and_then(|v| {
            frames(n)
                .ok()
                .and_then(|f| f.checked_mul(TAG_BYTES))
                .and_then(|t| v.checked_add(t))
        })
        .ok_or(Error::Limit)
}
fn make_header(n: u64) -> Result<[u8; HEADER]> {
    let mut h = [0_u8; HEADER];
    h[..8].copy_from_slice(MAGIC);
    h[8..24].copy_from_slice(&random::<16>()?);
    h[24..32].copy_from_slice(&n.to_le_bytes());
    Ok(h)
}
fn plain_len(h: &[u8; HEADER]) -> Result<u64> {
    if &h[..8] != MAGIC {
        return Err(Error::Schema);
    }
    let mut n = [0_u8; 8];
    n.copy_from_slice(&h[24..32]);
    Ok(u64::from_le_bytes(n))
}
fn nonce(h: &[u8; HEADER], index: u64) -> [u8; 24] {
    let mut n = [0_u8; 24];
    n[..16].copy_from_slice(&h[8..24]);
    n[16..].copy_from_slice(&index.to_le_bytes());
    n
}
fn aad(h: &[u8; HEADER], context: &[u8; 32], index: u64) -> [u8; 72] {
    let mut a = [0_u8; 72];
    a[..HEADER].copy_from_slice(h);
    a[HEADER..64].copy_from_slice(context);
    a[64..].copy_from_slice(&index.to_le_bytes());
    a
}
fn manifest_context() -> [u8; 32] {
    Sha256::digest(b"rust-ai-cas-sealed-manifest-v1").into()
}
fn object_context(bundle: &str, ordinal: usize) -> Result<[u8; 32]> {
    require_id(bundle)?;
    let b = serde_json::to_vec(&("rust-ai-cas-sealed-object-v1", bundle, ordinal))?;
    Ok(Sha256::digest(b).into())
}
fn object_name(ordinal: usize) -> String {
    format!("object-{ordinal:05}.enc")
}
fn eof(r: &mut impl Read) -> Result<()> {
    let mut b = [0_u8; 1];
    if r.read(&mut b)? != 0 {
        return Err(Error::Integrity);
    }
    Ok(())
}
fn seal_stream(
    key: &BackupKey,
    context: &[u8; 32],
    mut src: impl Read,
    mut dst: impl Write,
    bytes: u64,
    mut progress: impl FnMut(u64) -> bool,
) -> Result<Payload> {
    if !progress(0) {
        return Err(Error::Cancelled);
    }
    let cipher = key.cipher()?;
    let h = make_header(bytes)?;
    dst.write_all(&h)?;
    let mut buf = Zeroizing::new(vec![0_u8; CHUNK]);
    let mut hash = Sha256::new();
    let mut offset = 0_u64;
    for index in 0..frames(bytes)? {
        let take = usize::try_from((bytes - offset).min(CHUNK as u64)).map_err(|_| Error::Limit)?;
        let block = &mut buf[..take];
        src.read_exact(block)?;
        hash.update(&*block);
        let n = nonce(&h, index);
        let a = aad(&h, context, index);
        let tag = cipher
            .encrypt_in_place_detached(XNonce::from_slice(&n), &a, block)
            .map_err(|_| Error::Integrity)?;
        dst.write_all(block)?;
        dst.write_all(&tag)?;
        offset = offset.checked_add(take as u64).ok_or(Error::Limit)?;
        if !progress(offset) {
            return Err(Error::Cancelled);
        }
    }
    eof(&mut src)?;
    Ok(Payload {
        sha256: format!("{:x}", hash.finalize()),
        bytes: offset,
    })
}
fn open_stream(
    key: &BackupKey,
    context: &[u8; 32],
    mut src: impl Read,
    mut dst: impl Write,
    max: u64,
    exact: Option<u64>,
    mut progress: impl FnMut(u64) -> bool,
) -> Result<Payload> {
    if !progress(0) {
        return Err(Error::Cancelled);
    }
    let mut h = [0_u8; HEADER];
    src.read_exact(&mut h)?;
    let bytes = plain_len(&h)?;
    if bytes > max || exact.is_some_and(|n| n != bytes) {
        return Err(Error::Limit);
    }
    let cipher = key.cipher()?;
    let mut buf = Zeroizing::new(vec![0_u8; CHUNK]);
    let mut hash = Sha256::new();
    let mut offset = 0_u64;
    for index in 0..frames(bytes)? {
        let take = usize::try_from((bytes - offset).min(CHUNK as u64)).map_err(|_| Error::Limit)?;
        let block = &mut buf[..take];
        src.read_exact(block)?;
        let mut tag = [0_u8; 16];
        src.read_exact(&mut tag)?;
        let n = nonce(&h, index);
        let a = aad(&h, context, index);
        cipher
            .decrypt_in_place_detached(XNonce::from_slice(&n), &a, block, Tag::from_slice(&tag))
            .map_err(|_| Error::Integrity)?;
        // No unauthenticated frame leaves this function.
        hash.update(&*block);
        dst.write_all(block)?;
        offset = offset.checked_add(take as u64).ok_or(Error::Limit)?;
        if !progress(offset) {
            return Err(Error::Cancelled);
        }
    }
    eof(&mut src)?;
    Ok(Payload {
        sha256: format!("{:x}", hash.finalize()),
        bytes: offset,
    })
}
fn validate_manifest(m: &SealedManifest, key: &BackupKey, max: u64) -> Result<()> {
    if m.version != 1 || m.key_id != key.id() {
        return Err(Error::State);
    }
    require_id(&m.bundle_id)?;
    validate(&m.logical, max)?;
    if m.logical.schema_version != SCHEMA_VERSION {
        return Err(Error::Schema);
    }
    Ok(())
}
fn object_payloads(m: &SealedManifest) -> impl Iterator<Item = &Payload> {
    std::iter::once(&m.logical.database).chain(m.logical.blobs.iter())
}
fn load_manifest(root: &Path, key: &BackupKey, max: u64) -> Result<(SealedManifest, u64)> {
    let path = root.join(MANIFEST);
    let n = existing(&path)?.len();
    if n > encoded_len(MAX_MANIFEST)? {
        return Err(Error::Limit);
    }
    let mut raw = Zeroizing::new(Vec::new());
    let p = open_stream(
        key,
        &manifest_context(),
        File::open(path)?,
        &mut *raw,
        MAX_MANIFEST,
        None,
        |_| true,
    )?;
    if n != encoded_len(p.bytes)? {
        return Err(Error::Integrity);
    }
    let m: SealedManifest = serde_json::from_slice(&raw)?;
    validate_manifest(&m, key, max)?;
    Ok((m, n))
}
fn observation(m: &SealedManifest, encrypted_bytes: u64, semantic: bool) -> EncryptedBackup {
    EncryptedBackup {
        bundle_id: m.bundle_id.clone(),
        key_id: m.key_id.clone(),
        logical_plan_sha256: m.logical.plan_sha256.clone(),
        recorded_ms: m.logical.recorded_ms,
        source_root_sha256: m.logical.source_root_sha256.clone(),
        encrypted_bytes,
        plaintext_bytes: m.logical.total_bytes,
        object_count: m.logical.blobs.len() as u64 + 1,
        authenticated_frames: true,
        sqlite_semantics_checked: semantic,
        routing_reactivated: false,
    }
}
fn check_objects(root: &Path, m: &SealedManifest) -> Result<()> {
    let mut allowed: BTreeSet<String> = object_payloads(m)
        .enumerate()
        .map(|(i, _)| object_name(i))
        .collect();
    allowed.insert(MANIFEST.into());
    allowed.insert("shared-cas.lock".into());
    for e in fs::read_dir(root)? {
        let e = e?;
        let name = e.file_name().into_string().map_err(|_| Error::UnsafePath)?;
        if !allowed.remove(&name) {
            return Err(Error::UnsafePath);
        }
        existing(&e.path())?;
    }
    if !allowed.is_empty() {
        return Err(Error::Missing);
    }
    Ok(())
}
fn decode_object(
    root: &Path,
    key: &BackupKey,
    m: &SealedManifest,
    ordinal: usize,
    p: &Payload,
    dst: impl Write,
    progress: impl FnMut(u64) -> bool,
) -> Result<()> {
    let path = root.join(object_name(ordinal));
    if existing(&path)?.len() != encoded_len(p.bytes)? {
        return Err(Error::Integrity);
    }
    let actual = open_stream(
        key,
        &object_context(&m.bundle_id, ordinal)?,
        File::open(path)?,
        dst,
        p.bytes,
        Some(p.bytes),
        progress,
    )?;
    if &actual != p {
        return Err(Error::Integrity);
    }
    Ok(())
}
fn verify_encrypted_locked(
    root: &Path,
    key: &BackupKey,
    max: u64,
    mut progress: impl FnMut(usize, u64) -> bool,
) -> Result<(SealedManifest, EncryptedBackup)> {
    let (m, mut stored) = load_manifest(root, key, max)?;
    check_objects(root, &m)?;
    for (i, p) in object_payloads(&m).enumerate() {
        decode_object(root, key, &m, i, p, io::sink(), |n| progress(i, n))?;
        stored = stored
            .checked_add(encoded_len(p.bytes)?)
            .ok_or(Error::Limit)?;
    }
    let report = observation(&m, stored, false);
    Ok((m, report))
}
fn write_object(
    src: &Path,
    root: &Path,
    key: &BackupKey,
    m: &SealedManifest,
    ordinal: usize,
    p: &Payload,
    progress: impl FnMut(u64) -> bool,
) -> Result<()> {
    if existing(src)?.len() != p.bytes {
        return Err(Error::Stale);
    }
    let mut temp = NamedTempFile::new_in(root)?;
    let actual = seal_stream(
        key,
        &object_context(&m.bundle_id, ordinal)?,
        File::open(src)?,
        temp.as_file_mut(),
        p.bytes,
        progress,
    )?;
    if &actual != p {
        return Err(Error::Integrity);
    }
    publish(temp, &root.join(object_name(ordinal)))
}
async fn checked_index(path: &Path, m: &SealedManifest) -> Result<()> {
    let mut conn = readonly(path).await?;
    quiescent(&mut conn, m.logical.schema_version).await?;
    if registered_blobs(&mut conn).await? != m.logical.blobs {
        return Err(Error::Integrity);
    }
    conn.close().await.map_err(db)?;
    Ok(())
}
fn sealed_review(
    backup: EncryptedBackup,
    authority: RestoreReview,
) -> Result<EncryptedRestoreReview> {
    let review_sha256 = digest(&serde_json::to_vec(&(
        "rust-ai-sealed-restore-review-v1",
        &backup,
        &authority.review_sha256,
    ))?);
    Ok(EncryptedRestoreReview {
        backup,
        authority,
        review_sha256,
    })
}
impl SharedCas {
    /// Direct streaming encryption from the locked quiescent CAS. The logical
    /// plan's plaintext flag describes the inner unencrypted inventory, not
    /// an on-disk export. All objects and manifest are encrypted.
    pub async fn export_encrypted_backup(
        &mut self,
        destination: &Path,
        expected: &BackupPlan,
        key: &BackupKey,
        max_bytes: u64,
        margin: u64,
        confirmed: bool,
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<EncryptedBackup> {
        if !confirmed {
            return Err(Error::State);
        }
        private_dir(destination)?;
        let dst = destination.canonicalize()?;
        separate(&self.root, &dst)?;
        let (dst, _dl) = lock(&dst)?;
        empty_locked(&dst)?;
        let current = self
            .preview_backup(expected.recorded_ms, max_bytes, &mut progress)
            .await?;
        if &current != expected {
            return Err(Error::Stale);
        }
        let m = SealedManifest {
            version: 1,
            bundle_id: digest(&random::<32>()?),
            key_id: key.id().into(),
            logical: current,
        };
        validate_manifest(&m, key, max_bytes)?;
        let raw = Zeroizing::new(serde_json::to_vec(&m)?);
        if raw.len() as u64 > MAX_MANIFEST {
            return Err(Error::Limit);
        }
        let mut stored = encoded_len(raw.len() as u64)?;
        for p in object_payloads(&m) {
            stored = stored
                .checked_add(encoded_len(p.bytes)?)
                .ok_or(Error::Limit)?;
        }
        if fs2::available_space(&dst)? < stored.checked_add(margin).ok_or(Error::Limit)? {
            return Err(Error::Quota);
        }
        write_object(
            &self.root.join("index.sqlite"),
            &dst,
            key,
            &m,
            0,
            &m.logical.database,
            |n| progress(0, n),
        )?;
        for (i, p) in m.logical.blobs.iter().enumerate() {
            write_object(
                &blob_path(&self.root, &p.sha256)?,
                &dst,
                key,
                &m,
                i + 1,
                p,
                |n| progress(i + 1, n),
            )?;
        }
        // Verify each ciphertext before making the manifest visible.
        for (i, p) in object_payloads(&m).enumerate() {
            decode_object(&dst, key, &m, i, p, io::sink(), |n| progress(i, n))?;
        }
        let mut temp = NamedTempFile::new_in(&dst)?;
        seal_stream(
            key,
            &manifest_context(),
            raw.as_slice(),
            temp.as_file_mut(),
            raw.len() as u64,
            |_| true,
        )?;
        publish(temp, &dst.join(MANIFEST))?;
        let (observed, report) = verify_encrypted_locked(&dst, key, max_bytes, |_, _| true)?;
        if observed != m || report.encrypted_bytes != stored {
            return Err(Error::Integrity);
        }
        Ok(observation(&m, stored, true))
    }
    /// Cryptographic verification only, never decrypt to a plaintext archive.
    /// Full SQLite semantic verification occurs during explicit restore review.
    pub fn verify_encrypted_backup(
        bundle: &Path,
        key: &BackupKey,
        max_bytes: u64,
        progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<EncryptedBackup> {
        let (root, _l) = lock(bundle)?;
        Ok(verify_encrypted_locked(&root, key, max_bytes, progress)?.1)
    }
    /// The caller explicitly authorizes temporary plaintext SQLite in a
    /// separate private scratch root. NamedTempFile unlinks on normal drop;
    /// crash remnants/secure erasure and Windows ACL are not guaranteed.
    pub async fn preview_encrypted_restore_against(
        &mut self,
        bundle: &Path,
        scratch: &Path,
        key: &BackupKey,
        max_bytes: u64,
        confirmed_plaintext_scratch: bool,
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<EncryptedRestoreReview> {
        if !confirmed_plaintext_scratch {
            return Err(Error::State);
        }
        private_dir(bundle)?;
        private_dir(scratch)?;
        let src = bundle.canonicalize()?;
        let scratch = scratch.canonicalize()?;
        separate(&self.root, &src)?;
        separate(&self.root, &scratch)?;
        separate(&src, &scratch)?;
        let (src, _sl) = lock(&src)?;
        let (scratch, _tl) = lock(&scratch)?;
        empty_locked(&scratch)?;
        let (m, b) = verify_encrypted_locked(&src, key, max_bytes, &mut progress)?;
        if fs2::available_space(&scratch)? < m.logical.database.bytes {
            return Err(Error::Quota);
        }
        let mut temp = NamedTempFile::new_in(&scratch)?;
        decode_object(
            &src,
            key,
            &m,
            0,
            &m.logical.database,
            temp.as_file_mut(),
            |n| progress(0, n),
        )?;
        temp.as_file().sync_all()?;
        checked_index(temp.path(), &m).await?;
        let authority = review_restore(
            self,
            temp.path(),
            m.logical.schema_version,
            &m.logical.plan_sha256,
            |n| progress(0, n),
        )
        .await?;
        sealed_review(observation(&m, b.encrypted_bytes, true), authority)
    }
    /// Revalidate exact review under source/authority/destination locks.
    /// Decrypt index to private temp, check schema and tombstones, then
    /// publish verified blobs; index is published last. No in-place restore.
    pub async fn restore_encrypted_against(
        &mut self,
        bundle: &Path,
        destination: &Path,
        key: &BackupKey,
        expected: &EncryptedRestoreReview,
        max_bytes: u64,
        margin: u64,
        confirmed: bool,
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<Self> {
        if !confirmed || !expected.authority.known_tombstones_preserved {
            return Err(Error::State);
        }
        private_dir(bundle)?;
        private_dir(destination)?;
        let src = bundle.canonicalize()?;
        let dst = destination.canonicalize()?;
        separate(&self.root, &src)?;
        separate(&self.root, &dst)?;
        separate(&src, &dst)?;
        let (src, _sl) = lock(&src)?;
        let (dst, dest_lock) = lock(&dst)?;
        empty_locked(&dst)?;
        let (m, b) = verify_encrypted_locked(&src, key, max_bytes, &mut progress)?;
        capacity(&dst, &m.logical, margin)?;
        let mut temp = NamedTempFile::new_in(&dst)?;
        decode_object(
            &src,
            key,
            &m,
            0,
            &m.logical.database,
            temp.as_file_mut(),
            |n| progress(0, n),
        )?;
        temp.as_file().sync_all()?;
        checked_index(temp.path(), &m).await?;
        let authority = review_restore(
            self,
            temp.path(),
            m.logical.schema_version,
            &m.logical.plan_sha256,
            |n| progress(0, n),
        )
        .await?;
        let fresh = sealed_review(observation(&m, b.encrypted_bytes, true), authority)?;
        if &fresh != expected || !fresh.authority.known_tombstones_preserved {
            return Err(Error::Stale);
        }
        ensure_dir(&dst.join("blobs"))?;
        ensure_dir(&dst.join("staging"))?;
        for (i, p) in m.logical.blobs.iter().enumerate() {
            let out = create_blob_dir(&dst, &p.sha256)?;
            let mut object = NamedTempFile::new_in(out.parent().ok_or(Error::UnsafePath)?)?;
            decode_object(&src, key, &m, i + 1, p, object.as_file_mut(), |n| {
                progress(i + 1, n)
            })?;
            publish(object, &out)?;
        }
        #[cfg(unix)]
        {
            File::open(dst.join("blobs"))?.sync_all()?;
            File::open(&dst)?.sync_all()?;
        }
        publish(temp, &dst.join("index.sqlite"))?;
        let mut conn = connect(&dst).await?;
        quiescent(&mut conn, SCHEMA_VERSION).await?;
        if expected_blobs(&mut conn, &dst).await? != m.logical.blobs {
            return Err(Error::Integrity);
        }
        Ok(Self {
            _lock: dest_lock,
            root: dst,
            conn,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn key() -> Result<BackupKey> {
        BackupKey::from_key_material("test", Zeroizing::new([7; 32]))
    }
    #[test]
    fn frames_roundtrip_empty_and_multiple() -> Result<()> {
        let k = key()?;
        for len in [0, 1, CHUNK, CHUNK + 13] {
            let plain = vec![42; len];
            let mut encrypted = Vec::new();
            let p = seal_stream(
                &k,
                &manifest_context(),
                plain.as_slice(),
                &mut encrypted,
                len as u64,
                |_| true,
            )?;
            assert_eq!(encrypted.len() as u64, encoded_len(len as u64)?);
            let mut decoded = Vec::new();
            assert_eq!(
                open_stream(
                    &k,
                    &manifest_context(),
                    encrypted.as_slice(),
                    &mut decoded,
                    len as u64,
                    Some(len as u64),
                    |_| true
                )?,
                p
            );
            assert_eq!(decoded, plain);
        }
        Ok(())
    }
    #[test]
    fn frames_reject_wrong_key_tamper_truncate_append_and_context() -> Result<()> {
        let k = key()?;
        let wrong = BackupKey::from_key_material("test", Zeroizing::new([8; 32]))?;
        let plain = vec![12; CHUNK + 1];
        let mut enc = Vec::new();
        seal_stream(
            &k,
            &manifest_context(),
            plain.as_slice(),
            &mut enc,
            plain.len() as u64,
            |_| true,
        )?;
        let verify = |key: &BackupKey, ctx: &[u8; 32], bytes: &[u8]| {
            open_stream(
                key,
                ctx,
                bytes,
                io::sink(),
                plain.len() as u64,
                Some(plain.len() as u64),
                |_| true,
            )
        };
        assert!(verify(&wrong, &manifest_context(), &enc).is_err());
        assert!(verify(&k, &[3; 32], &enc).is_err());
        let mut bad = enc.clone();
        bad[HEADER + 10] ^= 1;
        assert!(verify(&k, &manifest_context(), &bad).is_err());
        assert!(verify(&k, &manifest_context(), &enc[..enc.len() - 1]).is_err());
        let mut bad = enc.clone();
        bad.push(0);
        assert!(verify(&k, &manifest_context(), &bad).is_err());
        // Header modification (nonce) must fail authentication, not decode.
        let mut bad = enc;
        bad[8] ^= 1;
        assert!(verify(&k, &manifest_context(), &bad).is_err());
        Ok(())
    }
    #[test]
    fn frames_use_fresh_prefix_and_fail_closed_on_cancel() -> Result<()> {
        let k = key()?;
        let mut a = Vec::new();
        let mut b = Vec::new();
        seal_stream(&k, &manifest_context(), b"x".as_slice(), &mut a, 1, |_| {
            true
        })?;
        seal_stream(&k, &manifest_context(), b"x".as_slice(), &mut b, 1, |_| {
            true
        })?;
        assert_ne!(&a[8..24], &b[8..24]);
        assert!(matches!(
            open_stream(
                &k,
                &manifest_context(),
                a.as_slice(),
                io::sink(),
                1,
                Some(1),
                |n| n == 0
            ),
            Err(Error::Cancelled)
        ));
        assert!(BackupKey::from_key_material("bad", Zeroizing::new([0; 32])).is_err());
        Ok(())
    }
}
