//! Explicit key recovery capsule under a separate high-entropy wrapping
//! key. No passphrase KDF, plaintext export, network, OS credential write
//! or automatic key deletion. Host must keep wrapping key independently.
use super::*;
const CAPSULE: &str = "recovery.enc";
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyRecoveryReceipt {
    pub key_id: String,
    pub wrapping_key_id: String,
    pub capsule_sha256: String,
    pub encrypted_bytes: u64,
    pub key_material_exposed: bool,
}
fn context(id: &str, wrapping: &BackupKey) -> Result<[u8; 32]> {
    super::super::super::id(id)?;
    if id == wrapping.id() {
        return Err(Error::State);
    }
    Ok(Sha256::digest(serde_json::to_vec(&(
        "rust-ai-backup-key-recovery-v1",
        id,
        wrapping.id(),
    ))?)
    .into())
}
fn inspect(root: &Path, id: &str, wrapping: &BackupKey) -> Result<(BackupKey, KeyRecoveryReceipt)> {
    for x in fs::read_dir(root)? {
        let x = x?;
        match x.file_name().to_str().ok_or(Error::UnsafePath)? {
            CAPSULE | "shared-cas.lock" => {
                existing(&x.path())?;
            }
            _ => return Err(Error::UnsafePath),
        }
    }
    let path = root.join(CAPSULE);
    let bytes = existing(&path)?.len();
    if bytes != encoded_len(32)? {
        return Err(Error::Integrity);
    }
    let mut raw = Zeroizing::new(Vec::new());
    open_stream(
        wrapping,
        &context(id, wrapping)?,
        File::open(&path)?,
        &mut *raw,
        32,
        Some(32),
        |_| true,
    )?;
    if raw.len() != 32 || raw.as_slice() == &wrapping.bytes[..] {
        return Err(Error::Integrity);
    }
    let mut recovered = Zeroizing::new([0_u8; 32]);
    recovered.copy_from_slice(&raw);
    let k = BackupKey::from_key_material(id, recovered)?;
    let p = fingerprint(&path, bytes, |_| true)?;
    Ok((
        k,
        KeyRecoveryReceipt {
            key_id: id.into(),
            wrapping_key_id: wrapping.id().into(),
            capsule_sha256: p.sha256,
            encrypted_bytes: p.bytes,
            key_material_exposed: false,
        },
    ))
}
impl BackupKey {
    /// Explicit export only to an empty private directory; never writes
    /// plaintext key material. IDs are bound as AEAD associated data.
    pub fn export_recovery_capsule(
        &self,
        destination: &Path,
        wrapping: &BackupKey,
        confirmed: bool,
    ) -> Result<KeyRecoveryReceipt> {
        if !confirmed || self.bytes[..] == wrapping.bytes[..] {
            return Err(Error::State);
        }
        let c = context(self.id(), wrapping)?;
        let (root, _lock) = lock(destination)?;
        empty_locked(&root)?;
        let mut tmp = NamedTempFile::new_in(&root)?;
        let _ = seal_stream(wrapping, &c, &self.bytes[..], tmp.as_file_mut(), 32, |_| {
            true
        })?;
        publish(tmp, &root.join(CAPSULE))?;
        let (key, receipt) = inspect(&root, self.id(), wrapping)?;
        if key.bytes[..] != self.bytes[..] {
            return Err(Error::Integrity);
        }
        Ok(receipt)
    }
    /// Verify and recover an opaque in-memory key. The user must know the
    /// exact receipt/IDs and possess the independent wrapping key. Host
    /// can use the result to verify/restore a backup; no OS overwrite.
    pub fn recover_capsule(
        bundle: &Path,
        wrapping: &BackupKey,
        expected: &KeyRecoveryReceipt,
        confirmed: bool,
    ) -> Result<Self> {
        if !confirmed || expected.key_material_exposed || expected.wrapping_key_id != wrapping.id()
        {
            return Err(Error::State);
        }
        let (root, _lock) = lock(bundle)?;
        let (key, receipt) = inspect(&root, &expected.key_id, wrapping)?;
        if &receipt != expected {
            return Err(Error::Stale);
        }
        Ok(key)
    }
}
