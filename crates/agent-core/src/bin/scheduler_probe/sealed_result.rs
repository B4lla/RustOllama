//! Opt-in local result vault. XChaCha20-Poly1305 with random nonce and
//! attempt identity as associated data. A key holder can forge records;
//! this is not authenticated product identity, execution or release proof.
use super::{
    File, Path, PathBuf, Read, Result, Root, Scope, digest, directory, output, private_file,
};
use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit, Payload},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Write},
};
use zeroize::Zeroizing;
const MARKER: &str = "result-vault.v1";
const MAGIC: &[u8; 8] = b"RSRES001";
pub(super) const MAX_PLAIN: u64 = 6 * 1024 * 1024;
pub(super) const MAX_SEALED: u64 = MAX_PLAIN + 8 + 24 + 16;
pub(super) const SEALED_WORKER: &str = "local-probe-sealed";
pub(super) const LEGACY_WORKER: &str = "local-probe";
pub(super) const FENCED_WORKER: &str = "local-probe-fenced";
pub(super) const FENCED_SEALED_WORKER: &str = "local-probe-fenced-sealed";
pub(super) fn fenced_worker(worker: &str) -> bool {
    matches!(worker, FENCED_WORKER | FENCED_SEALED_WORKER)
}
pub(super) fn local_worker(worker: &str) -> bool {
    matches!(
        worker,
        LEGACY_WORKER | SEALED_WORKER | FENCED_WORKER | FENCED_SEALED_WORKER
    )
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct KeySpec {
    pub(super) path: PathBuf,
    pub(super) sha256: String,
}
#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Binding {
    version: u32,
    scheduler: PathBuf,
    results: PathBuf,
    owner: String,
    workspace: String,
    project: Option<String>,
    conversation: Option<String>,
    key_sha256: String,
}
fn sha(raw: &[u8]) -> String {
    format!("{:x}", Sha256::digest(raw))
}
fn present(p: &Path) -> Result<bool> {
    match fs::symlink_metadata(p) {
        Ok(_) => {
            private_file(p)?;
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}
fn read(p: &Path, max: u64) -> Result<Vec<u8>> {
    let m = private_file(p)?;
    if m.len() == 0 || m.len() > max {
        return Err("vault file size".into());
    }
    let mut raw = Vec::new();
    File::open(p)?.take(max + 1).read_to_end(&mut raw)?;
    if raw.len() as u64 != m.len() || raw.len() as u64 > max {
        return Err("vault file changed".into());
    }
    Ok(raw)
}
fn exclusive_parent(p: &Path, roots: &[&Path]) -> Result<PathBuf> {
    let parent = directory(
        p.parent()
            .filter(|x| !x.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )?;
    if roots
        .iter()
        .any(|r| parent.starts_with(r) || r.starts_with(&parent))
    {
        return Err("key directory overlaps data".into());
    }
    Ok(parent.join(p.file_name().ok_or("invalid key path")?))
}
fn publish(path: &Path, raw: &[u8]) -> Result<()> {
    let parent = path.parent().ok_or("invalid vault path")?;
    let mut t = tempfile::NamedTempFile::new_in(parent)?;
    t.write_all(raw)?;
    t.as_file().sync_all()?;
    t.persist_noclobber(path)
        .map_err(|_| "vault publication failed or exists")?;
    #[cfg(unix)]
    File::open(parent)?.sync_all()?;
    Ok(())
}
pub(super) fn key(spec: &KeySpec, roots: &[&Path]) -> Result<Zeroizing<[u8; 32]>> {
    digest(&spec.sha256)?;
    if let Some(id) = spec.path.to_str().and_then(|p| p.strip_prefix("keyring:")) {
        return os_key(id, &spec.sha256);
    }
    let p = exclusive_parent(&spec.path, roots)?;
    if private_file(&p)?.len() != 32 {
        return Err("key must be exactly 32 random bytes".into());
    }
    let mut k = Zeroizing::new([0_u8; 32]);
    let mut f = File::open(p)?;
    f.read_exact(k.as_mut())?;
    let mut tail = [0_u8; 1];
    if f.read(&mut tail)? != 0 || sha(k.as_ref()) != spec.sha256 {
        return Err("result key mismatch".into());
    }
    Ok(k)
}
pub(super) fn validate_key_location(spec: &KeySpec, roots: &[&Path]) -> Result<()> {
    if let Some(id) = spec.path.to_str().and_then(|p| p.strip_prefix("keyring:")) {
        if !valid_id(id) {
            return Err("invalid keyring reference".into());
        }
        return Ok(());
    }
    exclusive_parent(&spec.path, roots)?;
    Ok(())
}
fn valid_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
#[cfg(all(
    feature = "scheduler-lab-os-keyring",
    any(windows, target_os = "linux")
))]
const SERVICE: &str = "RustOllama.Scheduler.Lab.Keys.v1";
fn os_key(id: &str, expected: &str) -> Result<Zeroizing<[u8; 32]>> {
    if !valid_id(id) {
        return Err("invalid keyring reference".into());
    }
    #[cfg(all(
        feature = "scheduler-lab-os-keyring",
        any(windows, target_os = "linux")
    ))]
    {
        let entry = keyring::Entry::new(SERVICE, id).map_err(|_| "keyring unavailable")?;
        let raw = Zeroizing::new(
            entry
                .get_secret()
                .map_err(|_| "keyring secret unavailable")?,
        );
        if raw.len() != 32 || sha(&raw) != expected {
            return Err("keyring secret mismatch".into());
        }
        let mut k = Zeroizing::new([0_u8; 32]);
        k[..].copy_from_slice(&raw);
        Ok(k)
    }
    #[cfg(not(all(
        feature = "scheduler-lab-os-keyring",
        any(windows, target_os = "linux")
    )))]
    {
        let _ = expected;
        Err("OS keyring support not enabled".into())
    }
}
pub(super) fn create_os_key() -> Result<()> {
    #[cfg(all(
        feature = "scheduler-lab-os-keyring",
        any(windows, target_os = "linux")
    ))]
    {
        // Fresh random ID, no operator-chosen credential names, no overwrite.
        let mut id = [0_u8; 16];
        getrandom::fill(&mut id).map_err(|_| "OS randomness unavailable")?;
        let id: String = id.iter().map(|b| format!("{b:02x}")).collect();
        let entry = keyring::Entry::new(SERVICE, &id).map_err(|_| "keyring unavailable")?;
        match entry.get_secret() {
            Err(keyring::Error::NoEntry) => {}
            Ok(old) => {
                drop(Zeroizing::new(old));
                return Err("keyring ID already exists".into());
            }
            Err(_) => return Err("keyring unavailable".into()),
        }
        let mut k = Zeroizing::new([0_u8; 32]);
        getrandom::fill(&mut k[..]).map_err(|_| "OS randomness unavailable")?;
        entry
            .set_secret(&k[..])
            .map_err(|_| "keyring write failed")?;
        let fingerprint = sha(&k[..]);
        os_key(&id, &fingerprint)?;
        output(
            &serde_json::json!({"key_ref":format!("keyring:{id}"),"key_sha256":fingerprint,"key_material_printed":false}),
        )
    }
    #[cfg(not(all(
        feature = "scheduler-lab-os-keyring",
        any(windows, target_os = "linux")
    )))]
    {
        Err("OS keyring support not enabled".into())
    }
}
pub(super) fn create_key(root: &Path, path: &Path) -> Result<()> {
    let root = directory(root)?;
    let p = exclusive_parent(path, &[root.as_path()])?;
    let mut k = Zeroizing::new([0_u8; 32]);
    getrandom::fill(k.as_mut()).map_err(|_| "OS randomness unavailable")?;
    publish(&p, k.as_ref())?;
    output(
        &serde_json::json!({"key_sha256":sha(k.as_ref()),"created":true,"key_material_printed":false}),
    )
}
fn binding(root: &Root, results: &Root, scope: &Scope, spec: &KeySpec) -> Binding {
    Binding {
        version: 1,
        scheduler: root.path.clone(),
        results: results.path.clone(),
        owner: scope.owner.as_str().into(),
        workspace: scope.workspace.as_str().into(),
        project: scope.project.as_ref().map(|p| p.as_str().into()),
        conversation: scope.conversation.as_ref().map(|p| p.as_str().into()),
        key_sha256: spec.sha256.clone(),
    }
}
pub(super) fn init(root: &Root, results: &Root, scope: &Scope, spec: &KeySpec) -> Result<()> {
    let _key = key(spec, &[root.path.as_path(), results.path.as_path()])?;
    for entry in fs::read_dir(&results.path)? {
        let entry = entry?;
        private_file(&entry.path())?;
        if entry.file_name() != "scheduler-editor.lock" {
            return Err("sealed vault requires empty result directory".into());
        }
    }
    publish(
        &results.path.join(MARKER),
        &serde_json::to_vec(&binding(root, results, scope, spec))?,
    )?;
    output(
        &serde_json::json!({"sealed":true,"key_sha256":spec.sha256,"existing_results_migrated":false}),
    )
}
fn validate_inventory(root: &Path, sealed: bool) -> Result<()> {
    let mut count = 0;
    for entry in fs::read_dir(root)? {
        let e = entry?;
        let m = private_file(&e.path())?;
        let n = e
            .file_name()
            .into_string()
            .map_err(|_| "invalid vault name")?;
        if n == "scheduler-editor.lock" || sealed && n == MARKER {
            continue;
        }
        digest(
            n.strip_suffix(if sealed { ".sealed" } else { ".json" })
                .ok_or("mixed or incomplete result vault")?,
        )?;
        if m.len() == 0 || m.len() > if sealed { MAX_SEALED } else { MAX_PLAIN } {
            return Err("result record size".into());
        }
        count += 1;
        if count > 512 {
            return Err("result vault capacity".into());
        }
    }
    Ok(())
}
/// Exact bounded inventory, also prevents plaintext fallback into a partial
/// sealed copy. Never considers unexpected files to be absent results.
fn inventory(
    root: &Path,
    sealed: bool,
) -> Result<std::collections::BTreeMap<String, (String, u64)>> {
    let mut records = std::collections::BTreeMap::new();
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let p = entry.path();
        private_file(&p)?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| "invalid vault name")?;
        if name == "scheduler-editor.lock" || sealed && name == MARKER {
            continue;
        }
        let id = name
            .strip_suffix(if sealed { ".sealed" } else { ".json" })
            .ok_or("mixed or incomplete result vault")?;
        digest(id)?;
        let raw = read(&p, if sealed { MAX_SEALED } else { MAX_PLAIN })?;
        if records
            .insert(id.to_owned(), (sha(&raw), raw.len() as u64))
            .is_some()
            || records.len() > 512
        {
            return Err("result vault inventory limit".into());
        }
    }
    Ok(records)
}
#[derive(Serialize)]
pub(super) struct RotationReview {
    review_sha256: String,
    records: usize,
    bytes: u64,
    old_key_sha256: String,
    new_key_sha256: String,
}
/// Copy all authenticated envelopes. The filename ID is their exact AAD.
/// This is ciphertext migration, not proof of execution or checkpoint lineage.
pub(super) fn rotate_copy(
    root: &Root,
    source: &Root,
    target: &Root,
    scope: &Scope,
    old: &KeySpec,
    new: &KeySpec,
    expected: Option<&str>,
) -> Result<RotationReview> {
    if old.sha256 == new.sha256 {
        return Err("rotation requires a different key".into());
    }
    let dirs = [
        root.path.as_path(),
        source.path.as_path(),
        target.path.as_path(),
    ];
    for (i, p) in dirs.iter().enumerate() {
        for q in &dirs[i + 1..] {
            if p.starts_with(q) || q.starts_with(p) {
                return Err("distinct rotation roots required".into());
            }
        }
    }
    validate_key_location(old, &dirs)?;
    validate_key_location(new, &dirs)?;
    super::local_recovery::check_result_registry(&root.path, &target.path, scope)?;
    let source_vault = Vault::open(root, source, scope, Some(old))?;
    let target_vault = Vault {
        key: Some(key(new, &dirs)?),
    };
    for entry in fs::read_dir(&target.path)? {
        let e = entry?;
        private_file(&e.path())?;
        if e.file_name() != "scheduler-editor.lock" {
            return Err("rotation destination not empty".into());
        }
    }
    let old_binding = binding(root, source, scope, old);
    let new_binding = binding(root, target, scope, new);
    let records = inventory(&source.path, true)?;
    for (id, (fingerprint, _)) in &records {
        super::local_recovery::guard_result(&root.path, id)?;
        let raw = read(&source.path.join(source_vault.filename(id)), MAX_SEALED)?;
        if sha(&raw) != *fingerprint {
            return Err("source changed".into());
        }
        let plain = source_vault.decode(id, raw)?;
        let r: super::local_dispatch::ResultRecord =
            serde_json::from_slice(&plain).map_err(|_| "invalid result record")?;
        if !source_vault.accepts_worker(&r.lease.worker)
            || r.lease.attempt == 0
            || r.revision == [0; 32]
            || r.text.len() > 1024 * 1024
            || r.prompt_tokens.checked_add(r.completion_tokens) != Some(r.total_tokens)
            || !matches!(r.finish.as_str(), "stop" | "length")
        {
            return Err("invalid result material".into());
        }
    }
    let review = RotationReview {
        review_sha256: sha(&serde_json::to_vec(&(
            "rustollama-result-rotation-v1",
            &old_binding,
            &new_binding,
            &records,
        ))?),
        records: records.len(),
        bytes: records.values().map(|(_, len)| *len).sum(),
        old_key_sha256: old.sha256.clone(),
        new_key_sha256: new.sha256.clone(),
    };
    let Some(expected) = expected else {
        return Ok(review);
    };
    if expected != review.review_sha256 {
        return Err("rotation review changed".into());
    }
    for (id, (fingerprint, _)) in &records {
        super::local_recovery::guard_result(&root.path, id)?;
        let raw = read(&source.path.join(source_vault.filename(id)), MAX_SEALED)?;
        if sha(&raw) != *fingerprint {
            return Err("source changed".into());
        }
        let plain = source_vault.decode(id, raw)?;
        let material = target_vault.encode(id, &plain)?;
        let destination = target.path.join(target_vault.filename(id));
        publish(&destination, &material)?;
        let check = target_vault.decode(id, read(&destination, MAX_SEALED)?)?;
        if check.as_slice() != plain.as_slice() {
            return Err("rotation verification failed".into());
        }
    }
    if inventory(&target.path, true)?.keys().ne(records.keys()) {
        return Err("rotation inventory mismatch".into());
    }
    publish(
        &target.path.join(MARKER),
        &serde_json::to_vec(&new_binding)?,
    )?;
    Ok(review)
}
pub(super) struct Vault {
    key: Option<Zeroizing<[u8; 32]>>,
}
impl Vault {
    pub(super) fn open(
        root: &Root,
        results: &Root,
        scope: &Scope,
        spec: Option<&KeySpec>,
    ) -> Result<Self> {
        super::local_recovery::check_result_registry(&root.path, &results.path, scope)?;
        let marker = results.path.join(MARKER);
        match (present(&marker)?, spec) {
            (false, None) => {
                validate_inventory(&results.path, false)?;
                Ok(Self { key: None })
            }
            (true, Some(spec)) => {
                let b: Binding = serde_json::from_slice(&read(&marker, 16384)?)
                    .map_err(|_| "invalid vault binding")?;
                if b != binding(root, results, scope, spec) {
                    return Err("vault binding mismatch".into());
                }
                validate_inventory(&results.path, true)?;
                Ok(Self {
                    key: Some(key(spec, &[root.path.as_path(), results.path.as_path()])?),
                })
            }
            _ => Err("vault mode or key mismatch; no plaintext fallback".into()),
        }
    }
    pub(super) fn worker(&self) -> &'static str {
        if self.key.is_some() {
            SEALED_WORKER
        } else {
            LEGACY_WORKER
        }
    }
    pub(super) fn worker_for(&self, fenced: bool) -> &'static str {
        match (fenced, self.sealed()) {
            (true, true) => FENCED_SEALED_WORKER,
            (true, false) => FENCED_WORKER,
            (false, _) => self.worker(),
        }
    }
    pub(super) fn accepts_worker(&self, worker: &str) -> bool {
        worker == self.worker_for(fenced_worker(worker))
    }
    pub(super) fn sealed(&self) -> bool {
        self.key.is_some()
    }
    pub(super) fn filename(&self, id: &str) -> String {
        format!("{id}.{}", if self.sealed() { "sealed" } else { "json" })
    }
    pub(super) fn encode(&self, id: &str, raw: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        if raw.is_empty() || raw.len() as u64 > MAX_PLAIN {
            return Err("result size".into());
        }
        digest(id)?;
        let Some(k) = &self.key else {
            return Ok(Zeroizing::new(raw.to_vec()));
        };
        let cipher = XChaCha20Poly1305::new_from_slice(k.as_ref()).map_err(|_| "invalid key")?;
        let mut nonce = [0_u8; 24];
        getrandom::fill(&mut nonce).map_err(|_| "OS randomness unavailable")?;
        let aad = format!("rustollama-sealed-result-v1:{id}");
        let ct = cipher
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: raw,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| "result encryption failed")?;
        let mut envelope = Zeroizing::new(Vec::with_capacity(32 + ct.len()));
        envelope.extend_from_slice(MAGIC);
        envelope.extend_from_slice(&nonce);
        envelope.extend_from_slice(&ct);
        Ok(envelope)
    }
    pub(super) fn decode(&self, id: &str, raw: Vec<u8>) -> Result<Zeroizing<Vec<u8>>> {
        digest(id)?;
        let raw = Zeroizing::new(raw);
        let Some(k) = &self.key else {
            if raw.is_empty() || raw.len() as u64 > MAX_PLAIN {
                return Err("result size".into());
            }
            return Ok(raw);
        };
        if raw.len() < 49 || raw.len() as u64 > MAX_SEALED || &raw[..8] != MAGIC {
            return Err("invalid sealed envelope".into());
        }
        let cipher = XChaCha20Poly1305::new_from_slice(k.as_ref()).map_err(|_| "invalid key")?;
        let aad = format!("rustollama-sealed-result-v1:{id}");
        let plain = cipher
            .decrypt(
                XNonce::from_slice(&raw[8..32]),
                Payload {
                    msg: &raw[32..],
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| "sealed result authentication failed")?;
        if plain.is_empty() || plain.len() as u64 > MAX_PLAIN {
            return Err("result size".into());
        }
        Ok(Zeroizing::new(plain))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn encrypted_result_binds_attempt_and_rejects_tampering() -> Result<()> {
        let v = Vault {
            key: Some(Zeroizing::new([1; 32])),
        };
        let wrong = Vault {
            key: Some(Zeroizing::new([2; 32])),
        };
        let id = "a".repeat(64);
        let other = "b".repeat(64);
        let a = v.encode(&id, b"private result")?;
        let b = v.encode(&id, b"private result")?;
        assert_ne!(*a, *b);
        assert!(!a.windows(14).any(|s| s == b"private result"));
        assert_eq!(&*v.decode(&id, a.to_vec())?, b"private result");
        assert!(v.decode(&other, a.to_vec()).is_err());
        assert!(wrong.decode(&id, a.to_vec()).is_err());
        let mut changed = a.to_vec();
        let last = changed.len() - 1;
        changed[last] ^= 1;
        assert!(v.decode(&id, changed).is_err());
        assert!(v.decode(&id, b"private result".to_vec()).is_err());
        Ok(())
    }
    #[test]
    fn partial_sealed_copy_cannot_open_as_legacy() -> Result<()> {
        let d = tempfile::tempdir()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(d.path(), fs::Permissions::from_mode(0o700))?;
        }
        let id = "a".repeat(64);
        publish(&d.path().join(format!("{id}.sealed")), b"partial")?;
        assert!(validate_inventory(d.path(), false).is_err());
        Ok(())
    }
    #[test]
    fn legacy_mode_is_not_sealed() -> Result<()> {
        let v = Vault { key: None };
        let id = "a".repeat(64);
        assert_eq!(v.worker(), LEGACY_WORKER);
        assert!(!v.sealed());
        assert_eq!(
            &*v.decode(&id, v.encode(&id, b"legacy")?.to_vec())?,
            b"legacy"
        );
        Ok(())
    }
}
