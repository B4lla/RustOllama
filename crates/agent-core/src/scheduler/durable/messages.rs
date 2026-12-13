//! Immutable private local message material. Checkpoint stores only digest.
//! Optional authenticated encryption; legacy mode is explicit. Trusted local operator only.
//! Never expose material by a hash-only lookup, in diagnostics, or on stdout.
use super::{CheckpointStore, DurableError, DurableScheduler, ScopeWire};
use crate::{
    Revision,
    scheduler::{Authorization, Context, Error, Job, Lease, Target},
};
use ai_tool_broker::Scope;
use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit, Payload},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
};
use tempfile::NamedTempFile;
use zeroize::Zeroizing;
const MARKER: &str = "message-vault.v1";
const MAGIC: &[u8; 8] = b"RSPRM001";
const OVERHEAD: u64 = 48;
#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct VaultBinding {
    version: u32,
    root: PathBuf,
    scope: ScopeWire,
    key_sha256: String,
}
struct Sealed {
    binding: VaultBinding,
    key: Zeroizing<[u8; 32]>,
}

pub const MAX_MESSAGE_BYTES: usize = 64 * 1024;
const MAX_RECORD_BYTES: u64 = 512 * 1024;
const MAX_RECORDS: usize = 512;
const LOCK: &str = "messages.lock";
const DELETED_PREFIX: &str = "message-deleted-";
const MAX_DELETED: usize = 4096;
const MAX_DELETED_BYTES: u64 = 16384;
const REGISTRY_ANCHOR: &str = "message-deletion-registry.v1";
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RegistryBinding {
    version: u32,
    registry: PathBuf,
    scope: ScopeWire,
}
struct Registry {
    binding: RegistryBinding,
    _lease: Option<File>,
}
fn separate(a: &Path, b: &Path) -> Result<()> {
    if a.starts_with(b) || b.starts_with(a) {
        return Err(MessageError::Denied);
    }
    Ok(())
}
fn marker_name(name: &str) -> Result<&str> {
    let id = name
        .strip_prefix(DELETED_PREFIX)
        .and_then(|v| v.strip_suffix(".json"))
        .ok_or(MessageError::Invalid)?;
    if !valid_digest(id) {
        return Err(MessageError::Invalid);
    }
    Ok(id)
}
fn read_anchor(root: &Path) -> Result<Option<RegistryBinding>> {
    let p = root.join(REGISTRY_ANCHOR);
    if !present(&p)? {
        return Ok(None);
    }
    Ok(Some(
        serde_json::from_slice(&read_bytes(&p, MAX_DELETED_BYTES)?)
            .map_err(|_| MessageError::Invalid)?,
    ))
}
fn put_exact(root: &Path, path: &Path, raw: &[u8]) -> Result<()> {
    if present(path)? {
        if read_bytes(path, MAX_DELETED_BYTES)? != raw {
            return Err(MessageError::Conflict);
        }
        Ok(())
    } else {
        write_new(root, path, raw)
    }
}
fn registry_lock(path: &Path, scope: &Scope) -> Result<Registry> {
    let root = directory(path)?;
    let p = root.join(LOCK);
    present(&p)?;
    let mut opts = OpenOptions::new();
    opts.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let f = opts.open(&p)?;
    checked_file(&p)?;
    fs2::FileExt::try_lock_exclusive(&f).map_err(|_| MessageError::Busy)?;
    Ok(Registry {
        binding: RegistryBinding {
            version: 1,
            registry: root,
            scope: ScopeWire::from(scope),
        },
        _lease: Some(f),
    })
}
fn validate_deleted(p: &DeletePlan, name: &str, scope: &ScopeWire) -> Result<()> {
    if p.version != 1
        || p.id != name
        || &p.scope != scope
        || !super::id_ok(&p.job)
        || p.revision == [0; 32]
        || !valid_digest(&p.key_sha256)
        || !valid_digest(&p.ciphertext_sha256)
        || p.bytes == 0
        || p.bytes > MAX_RECORD_BYTES + OVERHEAD
        || p.id
            != hex(&Sha256::digest(encoded(&(
                "rustollama-message-key-v1",
                &p.scope,
                &p.job,
                p.revision,
            ))?))
    {
        return Err(MessageError::Conflict);
    }
    Ok(())
}
fn registry_records(b: &RegistryBinding) -> Result<BTreeMap<String, Vec<u8>>> {
    let mut out = BTreeMap::new();
    for e in fs::read_dir(&b.registry)? {
        let e = e?;
        let n = e
            .file_name()
            .into_string()
            .map_err(|_| MessageError::Invalid)?;
        checked_file(&e.path())?;
        if n == LOCK || n == REGISTRY_ANCHOR {
            continue;
        }
        let id = marker_name(&n)?;
        let raw = read_bytes(&e.path(), MAX_DELETED_BYTES)?;
        let t: Deleted = serde_json::from_slice(&raw).map_err(|_| MessageError::Invalid)?;
        validate_deleted(&t.plan, id, &b.scope)?;
        if out.insert(id.to_owned(), raw).is_some() || out.len() > MAX_DELETED {
            return Err(MessageError::Limit);
        }
    }
    Ok(out)
}
fn union_records(
    a: &BTreeMap<String, Vec<u8>>,
    b: &BTreeMap<String, Vec<u8>>,
) -> Result<BTreeMap<String, Vec<u8>>> {
    let mut out = a.clone();
    for (id, raw) in b {
        if let Some(old) = out.get(id) {
            if old != raw {
                return Err(MessageError::Conflict);
            }
        } else {
            out.insert(id.clone(), raw.clone());
        }
    }
    if out.len() > MAX_DELETED {
        return Err(MessageError::Limit);
    }
    Ok(out)
}
fn fingerprints(rows: &BTreeMap<String, Vec<u8>>) -> BTreeMap<String, String> {
    rows.iter()
        .map(|(id, raw)| (id.clone(), hex(&Sha256::digest(raw))))
        .collect()
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DeletePlan {
    version: u32,
    root: PathBuf,
    scope: ScopeWire,
    job: String,
    revision: Revision,
    id: String,
    key_sha256: String,
    generation: u64,
    ciphertext_sha256: String,
    bytes: u64,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Deleted {
    plan: DeletePlan,
    nonce: [u8; 24],
    tag: [u8; 16],
}
fn valid_digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn deletion_review(p: &DeletePlan) -> Result<String> {
    Ok(hex(&Sha256::digest(encoded(&(
        "rustollama-message-deletion-review-v1",
        p,
    ))?)))
}
impl Deleted {
    fn aad(p: &DeletePlan) -> Result<Vec<u8>> {
        encoded(&("rustollama-message-deletion-intent-v1", p))
    }
    fn create(plan: DeletePlan, key: &[u8; 32]) -> Result<Self> {
        let cipher = XChaCha20Poly1305::new_from_slice(key).map_err(|_| MessageError::Invalid)?;
        let mut nonce = [0_u8; 24];
        getrandom::fill(&mut nonce).map_err(|_| MessageError::Io)?;
        let tag = cipher
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: &[],
                    aad: &Self::aad(&plan)?,
                },
            )
            .map_err(|_| MessageError::Invalid)?;
        Ok(Self {
            plan,
            nonce,
            tag: tag.try_into().map_err(|_| MessageError::Invalid)?,
        })
    }
    fn verify(&self, key: &[u8; 32]) -> Result<()> {
        let cipher = XChaCha20Poly1305::new_from_slice(key).map_err(|_| MessageError::Invalid)?;
        let plain = cipher
            .decrypt(
                XNonce::from_slice(&self.nonce),
                Payload {
                    msg: &self.tag,
                    aad: &Self::aad(&self.plan)?,
                },
            )
            .map_err(|_| MessageError::Conflict)?;
        if !plain.is_empty() {
            return Err(MessageError::Conflict);
        }
        Ok(())
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageError {
    Invalid,
    Denied,
    Missing,
    Conflict,
    Limit,
    Io,
    Busy,
    Scheduler(DurableError),
}
impl From<io::Error> for MessageError {
    fn from(_: io::Error) -> Self {
        Self::Io
    }
}
impl From<DurableError> for MessageError {
    fn from(e: DurableError) -> Self {
        Self::Scheduler(e)
    }
}
pub type Result<T> = std::result::Result<T, MessageError>;
#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Binding {
    scope: ScopeWire,
    job: String,
    revision: Revision,
    prompt: Revision,
    policy: Revision,
    target: Target,
    context: Context,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u32,
    binding: Binding,
    text: String,
}
/// Safe to display: no prompt text. A digest is not a permission grant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MessageReceipt {
    pub binding_sha256: String,
    pub bytes: usize,
    pub prompt_sha256: String,
    pub reused: bool,
}
/// No Debug/Serialize; caller must not log or persist the text elsewhere.
pub struct ResolvedMessage {
    pub lease: Lease,
    pub revision: Revision,
    pub target: Target,
    text: Zeroizing<String>,
}
impl ResolvedMessage {
    pub fn text(&self) -> &str {
        &self.text
    }
}
fn hex(b: &[u8]) -> String {
    b.iter().map(|n| format!("{n:02x}")).collect()
}
pub fn prompt_digest(text: &str) -> Result<Revision> {
    if text.trim().is_empty() || text.len() > MAX_MESSAGE_BYTES || text.contains('\0') {
        return Err(MessageError::Invalid);
    }
    Ok(Sha256::digest(text.as_bytes()).into())
}
fn binding(scope: &Scope, job: &Job) -> Result<Binding> {
    if !super::id_ok(&job.id)
        || job.revision == [0; 32]
        || job.prompt == [0; 32]
        || job.policy == [0; 32]
    {
        return Err(MessageError::Invalid);
    }
    Ok(Binding {
        scope: ScopeWire::from(scope),
        job: job.id.clone(),
        revision: job.revision,
        prompt: job.prompt,
        policy: job.policy,
        target: job.target.clone(),
        context: job.context,
    })
}
fn encoded<T: Serialize>(v: &T) -> Result<Vec<u8>> {
    serde_json::to_vec(v).map_err(|_| MessageError::Invalid)
}
fn id(b: &Binding) -> Result<String> {
    // One immutable record per exact scope + job + revision. Different
    // policy/target/text under the same revision cannot create another record.
    Ok(hex(&Sha256::digest(encoded(&(
        "rustollama-message-key-v1",
        &b.scope,
        &b.job,
        b.revision,
    ))?)))
}
fn receipt(b: &Binding, text: &str, reused: bool) -> Result<MessageReceipt> {
    let d = prompt_digest(text)?;
    if d != b.prompt {
        return Err(MessageError::Conflict);
    }
    Ok(MessageReceipt {
        binding_sha256: hex(&Sha256::digest(encoded(&(
            "rustollama-message-binding-v1",
            b,
        ))?)),
        bytes: text.len(),
        prompt_sha256: hex(&d),
        reused,
    })
}
pub fn preview_message(scope: &Scope, job: &Job, text: &str) -> Result<MessageReceipt> {
    receipt(&binding(scope, job)?, text, false)
}
fn no_link(m: &fs::Metadata) -> Result<()> {
    if m.file_type().is_symlink() {
        return Err(MessageError::Denied);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return Err(MessageError::Denied);
        }
    }
    Ok(())
}
pub(super) fn directory(p: &Path) -> Result<PathBuf> {
    let p = std::path::absolute(p)?;
    if p.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(MessageError::Denied);
    }
    for a in p.ancestors() {
        if !a.has_root() {
            continue;
        }
        let m = fs::symlink_metadata(a)?;
        no_link(&m)?;
        if !m.is_dir() {
            return Err(MessageError::Denied);
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if fs::symlink_metadata(&p)?.mode() & 0o077 != 0 {
            return Err(MessageError::Denied);
        }
    }
    Ok(p.canonicalize()?)
}
pub(super) fn checked_file(p: &Path) -> Result<fs::Metadata> {
    let m = fs::symlink_metadata(p)?;
    no_link(&m)?;
    if !m.is_file() {
        return Err(MessageError::Denied);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if m.nlink() != 1 || m.mode() & 0o077 != 0 {
            return Err(MessageError::Denied);
        }
    }
    Ok(m)
}
pub(super) fn present(p: &Path) -> Result<bool> {
    match fs::symlink_metadata(p) {
        Ok(_) => {
            checked_file(p)?;
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}
pub(super) fn read_bytes(p: &Path, max: u64) -> Result<Vec<u8>> {
    let m = checked_file(p)?;
    if m.len() == 0 || m.len() > max {
        return Err(MessageError::Limit);
    }
    let mut raw = Vec::new();
    File::open(p)?.take(max + 1).read_to_end(&mut raw)?;
    if raw.len() as u64 != m.len() || raw.len() as u64 > max {
        return Err(MessageError::Invalid);
    }
    Ok(raw)
}
pub(super) fn write_new(root: &Path, path: &Path, raw: &[u8]) -> Result<()> {
    let mut tmp = NamedTempFile::new_in(root)?;
    tmp.write_all(raw)?;
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(path)
        .map_err(|_| MessageError::Conflict)?;
    #[cfg(unix)]
    File::open(root)?.sync_all()?;
    Ok(())
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RotationReview {
    pub review_sha256: String,
    pub records: usize,
    pub bytes: u64,
    pub old_key_sha256: String,
    pub new_key_sha256: String,
}
pub struct MessageStore {
    root: PathBuf,
    _lease: File,
    sealed: Option<Sealed>,
    registry: Option<Registry>,
}
impl MessageStore {
    fn lock(root: &Path) -> Result<Self> {
        let root = directory(root)?;
        let p = root.join(LOCK);
        present(&p)?;
        let mut opts = OpenOptions::new();
        opts.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let lease = opts.open(&p)?;
        checked_file(&p)?;
        fs2::FileExt::try_lock_exclusive(&lease).map_err(|_| MessageError::Busy)?;
        Ok(Self {
            root,
            _lease: lease,
            sealed: None,
            registry: None,
        })
    }
    /// Legacy only; never silently open a sealed root.
    pub fn open(root: &Path) -> Result<Self> {
        let s = Self::lock(root)?;
        if present(&s.root.join(MARKER))? || present(&s.root.join(REGISTRY_ANCHOR))? {
            return Err(MessageError::Denied);
        }
        s.inventory()?;
        Ok(s)
    }
    fn vault_binding(&self, scope: &Scope, key: &[u8; 32]) -> VaultBinding {
        VaultBinding {
            version: 1,
            root: self.root.clone(),
            scope: ScopeWire::from(scope),
            key_sha256: hex(&Sha256::digest(key)),
        }
    }
    /// New, empty private root only. No overwrite or automatic conversion.
    pub fn initialize_sealed(
        root: &Path,
        scope: &Scope,
        key: Zeroizing<[u8; 32]>,
        confirmed: bool,
    ) -> Result<Self> {
        if !confirmed {
            return Err(MessageError::Denied);
        }
        let mut s = Self::lock(root)?;
        for e in fs::read_dir(&s.root)? {
            let e = e?;
            checked_file(&e.path())?;
            if e.file_name() != LOCK {
                return Err(MessageError::Conflict);
            }
        }
        let binding = s.vault_binding(scope, &key);
        let raw = encoded(&binding)?;
        if raw.len() > 16384 {
            return Err(MessageError::Limit);
        }
        write_new(&s.root, &s.root.join(MARKER), &raw)?;
        s.sealed = Some(Sealed { binding, key });
        Ok(s)
    }
    pub fn open_sealed(root: &Path, scope: &Scope, key: Zeroizing<[u8; 32]>) -> Result<Self> {
        Self::open_sealed_with_registry(root, scope, key, None)
    }
    fn open_material(root: &Path, scope: &Scope, key: Zeroizing<[u8; 32]>) -> Result<Self> {
        let mut s = Self::lock(root)?;
        let binding = s.vault_binding(scope, &key);
        let stored: VaultBinding =
            serde_json::from_slice(&read_bytes(&s.root.join(MARKER), 16384)?)
                .map_err(|_| MessageError::Invalid)?;
        if stored != binding {
            return Err(MessageError::Denied);
        }
        s.sealed = Some(Sealed { binding, key });
        Ok(s)
    }
    pub fn open_sealed_with_registry(
        root: &Path,
        scope: &Scope,
        key: Zeroizing<[u8; 32]>,
        registry: Option<&Path>,
    ) -> Result<Self> {
        let mut s = Self::open_material(root, scope, key)?;
        match (read_anchor(&s.root)?, registry) {
            (None, None) => {}
            (Some(local), Some(path)) => {
                let path = directory(path)?;
                separate(&s.root, &path)?;
                let r = registry_lock(&path, scope)?;
                if local != r.binding || read_anchor(&path)? != Some(r.binding.clone()) {
                    return Err(MessageError::Conflict);
                }
                s.registry = Some(r);
                // All locally authenticated markers must be in the external
                // ledger. Missing copies require explicit reconciliation.
                let local = s.local_marker_bytes()?;
                let remote = s.external_records()?;
                if union_records(&local, &remote)? != remote {
                    return Err(MessageError::Conflict);
                }
            }
            _ => return Err(MessageError::Denied),
        }
        s.inventory()?;
        Ok(s)
    }
    /// Explicit initial binding or repair after restoring an older vault.
    /// The external registry is not recreated if a local anchor existed.
    pub fn reconcile_registry(
        root: &Path,
        scope: &Scope,
        key: Zeroizing<[u8; 32]>,
        registry: &Path,
        expected: Option<&str>,
    ) -> Result<serde_json::Value> {
        let s = Self::open_material(root, scope, key)?;
        let registry = directory(registry)?;
        separate(&s.root, &registry)?;
        let r = registry_lock(&registry, scope)?;
        let local_anchor = read_anchor(&s.root)?;
        let remote_anchor = read_anchor(&registry)?;
        for anchor in [&local_anchor, &remote_anchor].into_iter().flatten() {
            if anchor != &r.binding {
                return Err(MessageError::Conflict);
            }
        }
        if local_anchor.is_some() && remote_anchor.is_none() {
            return Err(MessageError::Conflict);
        }
        let local = s.local_marker_bytes()?;
        let remote = registry_records(&r.binding)?;
        if remote_anchor.is_none() && !remote.is_empty() {
            return Err(MessageError::Conflict);
        }
        let union = union_records(&local, &remote)?;
        let sealed = s.sealed.as_ref().ok_or(MessageError::Denied)?;
        let review = hex(&Sha256::digest(encoded(&(
            "rustollama-message-registry-reconcile-v1",
            &sealed.binding,
            &r.binding,
            local_anchor.is_some(),
            remote_anchor.is_some(),
            fingerprints(&local),
            fingerprints(&remote),
        ))?));
        if let Some(expected) = expected {
            if expected != review {
                return Err(MessageError::Conflict);
            }
            let anchor = encoded(&r.binding)?;
            if anchor.len() as u64 > MAX_DELETED_BYTES {
                return Err(MessageError::Limit);
            }
            put_exact(&registry, &registry.join(REGISTRY_ANCHOR), &anchor)?;
            for (id, raw) in &union {
                put_exact(
                    &registry,
                    &registry.join(format!("{DELETED_PREFIX}{id}.json")),
                    raw,
                )?;
            }
            put_exact(&s.root, &s.root.join(REGISTRY_ANCHOR), &anchor)?;
            if registry_records(&r.binding)? != union {
                return Err(MessageError::Conflict);
            }
        }
        Ok(
            serde_json::json!({"review_sha256":review,"local_records":local.len(),"external_records":remote.len(),
            "union_records":union.len(),"applied":expected.is_some(),"local_tags_verified":true,
            "external_historical_tags_verified":false,"deletion_authorized":false}),
        )
    }
    fn local_marker_bytes(&self) -> Result<BTreeMap<String, Vec<u8>>> {
        self.deleted_inventory()?
            .keys()
            .map(|id| {
                Ok((
                    id.clone(),
                    read_bytes(&self.deletion_path(id)?, MAX_DELETED_BYTES)?,
                ))
            })
            .collect()
    }
    fn external_records(&self) -> Result<BTreeMap<String, Vec<u8>>> {
        match &self.registry {
            Some(r) => registry_records(&r.binding),
            None => Ok(BTreeMap::new()),
        }
    }
    fn registry_marker(&self, id: &str) -> Result<Option<PathBuf>> {
        if !valid_digest(id) {
            return Err(MessageError::Invalid);
        }
        Ok(self.registry.as_ref().map(|r| {
            r.binding
                .registry
                .join(format!("{DELETED_PREFIX}{id}.json"))
        }))
    }
    pub fn is_sealed(&self) -> bool {
        self.sealed.is_some()
    }
    fn check_scope(&self, scope: &Scope) -> Result<()> {
        if self
            .sealed
            .as_ref()
            .is_some_and(|s| s.binding.scope != ScopeWire::from(scope))
        {
            return Err(MessageError::Denied);
        }
        Ok(())
    }
    fn aad(b: &Binding) -> Result<Vec<u8>> {
        encoded(&("rustollama-sealed-message-v1", b))
    }
    fn seal(&self, b: &Binding, raw: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        if raw.is_empty() || raw.len() as u64 > MAX_RECORD_BYTES {
            return Err(MessageError::Limit);
        }
        let Some(s) = &self.sealed else {
            return Ok(Zeroizing::new(raw.to_vec()));
        };
        let cipher =
            XChaCha20Poly1305::new_from_slice(&s.key[..]).map_err(|_| MessageError::Invalid)?;
        let mut nonce = [0_u8; 24];
        getrandom::fill(&mut nonce).map_err(|_| MessageError::Io)?;
        let ct = cipher
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: raw,
                    aad: &Self::aad(b)?,
                },
            )
            .map_err(|_| MessageError::Invalid)?;
        let mut out = Zeroizing::new(Vec::with_capacity(32 + ct.len()));
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ct);
        Ok(out)
    }
    fn read(&self, p: &Path, b: &Binding) -> Result<Record> {
        let raw = Zeroizing::new(read_bytes(p, MAX_RECORD_BYTES + OVERHEAD)?);
        let plain = if let Some(s) = &self.sealed {
            if raw.len() < 49 || &raw[..8] != MAGIC {
                return Err(MessageError::Invalid);
            }
            let cipher =
                XChaCha20Poly1305::new_from_slice(&s.key[..]).map_err(|_| MessageError::Invalid)?;
            Zeroizing::new(
                cipher
                    .decrypt(
                        XNonce::from_slice(&raw[8..32]),
                        Payload {
                            msg: &raw[32..],
                            aad: &Self::aad(b)?,
                        },
                    )
                    .map_err(|_| MessageError::Conflict)?,
            )
        } else {
            raw
        };
        if plain.len() as u64 > MAX_RECORD_BYTES {
            return Err(MessageError::Limit);
        }
        let r: Record = serde_json::from_slice(&plain).map_err(|_| MessageError::Invalid)?;
        if r.version != 1 || r.binding != *b {
            return Err(MessageError::Conflict);
        }
        receipt(&r.binding, &r.text, false)?;
        Ok(r)
    }
    fn deletion_path(&self, name: &str) -> Result<PathBuf> {
        if !valid_digest(name) {
            return Err(MessageError::Invalid);
        }
        Ok(self.root.join(format!("{DELETED_PREFIX}{name}.json")))
    }
    fn guard(&self, b: &Binding) -> Result<()> {
        let name = id(b)?;
        if present(&self.deletion_path(&name)?)? {
            return Err(MessageError::Denied);
        }
        if let Some(p) = self.registry_marker(&name)? {
            if present(&p)? {
                return Err(MessageError::Denied);
            }
        }
        Ok(())
    }
    fn deleted_inventory(&self) -> Result<BTreeMap<String, Deleted>> {
        let mut records = BTreeMap::new();
        for e in fs::read_dir(&self.root)? {
            let e = e?;
            let n = e
                .file_name()
                .into_string()
                .map_err(|_| MessageError::Invalid)?;
            if !n.starts_with(DELETED_PREFIX) {
                continue;
            }
            let name = n
                .strip_prefix(DELETED_PREFIX)
                .and_then(|n| n.strip_suffix(".json"))
                .ok_or(MessageError::Invalid)?;
            if !valid_digest(name) {
                return Err(MessageError::Invalid);
            }
            let s = self.sealed.as_ref().ok_or(MessageError::Denied)?;
            let t: Deleted = serde_json::from_slice(&read_bytes(&e.path(), MAX_DELETED_BYTES)?)
                .map_err(|_| MessageError::Invalid)?;
            t.verify(&s.key)?;
            let p = &t.plan;
            if p.version != 1
                || p.id != name
                || p.root != self.root
                || p.scope != s.binding.scope
                || p.key_sha256 != s.binding.key_sha256
                || !super::id_ok(&p.job)
                || p.revision == [0; 32]
                || !valid_digest(&p.ciphertext_sha256)
                || p.bytes == 0
                || p.bytes > MAX_RECORD_BYTES + OVERHEAD
                || p.id
                    != hex(&Sha256::digest(encoded(&(
                        "rustollama-message-key-v1",
                        &p.scope,
                        &p.job,
                        p.revision,
                    ))?))
            {
                return Err(MessageError::Conflict);
            }
            if records.insert(name.to_owned(), t).is_some() || records.len() > MAX_DELETED {
                return Err(MessageError::Limit);
            }
        }
        Ok(records)
    }
    fn inventory(&self) -> Result<usize> {
        let _deleted = self.deleted_inventory()?;
        let mut count = 0;
        for e in fs::read_dir(&self.root)? {
            let e = e?;
            let n = e
                .file_name()
                .into_string()
                .map_err(|_| MessageError::Invalid)?;
            checked_file(&e.path())?;
            if n == LOCK
                || self.is_sealed()
                    && (n == MARKER || n == REGISTRY_ANCHOR || n.starts_with(DELETED_PREFIX))
            {
                continue;
            }
            let key = n
                .strip_suffix(if self.is_sealed() { ".sealed" } else { ".json" })
                .ok_or(MessageError::Invalid)?;
            if key.len() != 64
                || !key
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err(MessageError::Invalid);
            }
            count += 1;
            if count > MAX_RECORDS {
                return Err(MessageError::Limit);
            }
            if e.metadata()?.len() > MAX_RECORD_BYTES + if self.is_sealed() { OVERHEAD } else { 0 }
            {
                return Err(MessageError::Limit);
            }
        }
        Ok(count)
    }
    fn path(&self, b: &Binding) -> Result<PathBuf> {
        Ok(self.root.join(format!(
            "{}.{}",
            id(b)?,
            if self.is_sealed() { "sealed" } else { "json" }
        )))
    }
    /// Publish message before admitting its checkpoint reference. Idempotent
    /// exact retry; never overwrite. An interrupted edit may leave an inert
    /// orphan; no automatic removal or execution from the message store.
    pub fn publish(
        &self,
        scope: &Scope,
        job: &Job,
        text: &str,
        confirmed: bool,
    ) -> Result<MessageReceipt> {
        if !confirmed {
            return Err(MessageError::Denied);
        }
        self.check_scope(scope)?;
        let b = binding(scope, job)?;
        self.guard(&b)?;
        let mut result = receipt(&b, text, false)?;
        let path = self.path(&b)?;
        if present(&path)? {
            let old = self.read(&path, &b)?;
            if old.binding != b || old.text != text {
                return Err(MessageError::Conflict);
            }
            result.reused = true;
            return Ok(result);
        }
        if self.inventory()? >= MAX_RECORDS {
            return Err(MessageError::Limit);
        }
        let record = Record {
            version: 1,
            binding: b,
            text: text.into(),
        };
        let raw = Zeroizing::new(encoded(&record)?);
        let material = self.seal(&record.binding, &raw)?;
        write_new(&self.root, &path, &material)?;
        Ok(result)
    }
    fn resolve(&self, scope: &Scope, job: &Job) -> Result<Zeroizing<String>> {
        self.check_scope(scope)?;
        let b = binding(scope, job)?;
        self.guard(&b)?;
        let path = self.path(&b)?;
        if !present(&path)? {
            return Err(MessageError::Missing);
        }
        let r = self.read(&path, &b)?;
        if r.binding != b {
            return Err(MessageError::Conflict);
        }
        Ok(Zeroizing::new(r.text))
    }
    /// Verify a complete inventory using exact historical job revisions.
    /// No text or plaintext digest is returned to the caller.
    fn rotation_inventory(
        &self,
        scope: &Scope,
        jobs: &[Job],
    ) -> Result<BTreeMap<String, (Binding, String, u64)>> {
        self.check_scope(scope)?;
        let local = self.local_marker_bytes()?;
        let remote = self.external_records()?;
        if !self.is_sealed()
            || jobs.len() > MAX_RECORDS
            || (!local.is_empty() && self.registry.is_none())
        {
            return Err(MessageError::Denied);
        }
        let mut inventory = BTreeMap::new();
        let mut seen = std::collections::BTreeSet::new();
        for job in jobs {
            let b = binding(scope, job)?;
            let name = id(&b)?;
            if !seen.insert(name.clone()) {
                return Err(MessageError::Conflict);
            }
            let p = self.path(&b)?;
            if remote.contains_key(&name) {
                // Refuse to migrate a resurrected payload, even if authentic.
                if present(&p)? {
                    return Err(MessageError::Denied);
                }
                continue;
            }
            // Authenticate using the full v1 AAD, not just the filename.
            let r = self.read(&p, &b)?;
            let raw = read_bytes(&p, MAX_RECORD_BYTES + OVERHEAD)?;
            if r.binding != b {
                return Err(MessageError::Conflict);
            }
            if inventory
                .insert(name, (b, hex(&Sha256::digest(&raw)), raw.len() as u64))
                .is_some()
            {
                return Err(MessageError::Conflict);
            }
        }
        // Reject unlisted files (including orphaned material), duplicates
        // and absent references; never silently omit historical records.
        if self.inventory()? != inventory.len() || local.keys().any(|id| !seen.contains(id)) {
            return Err(MessageError::Conflict);
        }
        Ok(inventory)
    }
    /// Only EditorSession may call after checking a terminal reference.
    pub(super) fn delete_terminal(
        &self,
        scope: &Scope,
        job: &Job,
        generation: u64,
        expected: Option<&str>,
        status_only: bool,
    ) -> Result<serde_json::Value> {
        self.check_scope(scope)?;
        let s = self.sealed.as_ref().ok_or(MessageError::Denied)?;
        let b = binding(scope, job)?;
        let name = id(&b)?;
        let path = self.path(&b)?;
        let marker = self.deletion_path(&name)?;
        let records = self.deleted_inventory()?;
        let remote = self.external_records()?;
        let remote_marker = self.registry_marker(&name)?;
        let exists = present(&path)?;
        // A historical external marker may belong to a prior vault/key.
        // Never reinterpret it as permission to delete another ciphertext.
        if let Some(raw) = remote.get(&name) {
            let t: Deleted = serde_json::from_slice(raw).map_err(|_| MessageError::Invalid)?;
            if t.plan.root != self.root || t.plan.key_sha256 != s.binding.key_sha256 {
                if status_only && expected.is_none() {
                    return Ok(serde_json::json!({"id":name,"tombstoned":true,
                    "payload_present":exists,"external_tombstone":true,"historical_key_required":t.plan.key_sha256}));
                }
                return Err(MessageError::Denied);
            }
            t.verify(&s.key)?;
        }
        let external_intent = remote
            .get(&name)
            .map(|raw| serde_json::from_slice::<Deleted>(raw).map_err(|_| MessageError::Invalid))
            .transpose()?;
        let material = || -> Result<(String, u64)> {
            let r = self.read(&path, &b)?;
            if r.binding != b {
                return Err(MessageError::Conflict);
            }
            let raw = read_bytes(&path, MAX_RECORD_BYTES + OVERHEAD)?;
            Ok((hex(&Sha256::digest(&raw)), raw.len() as u64))
        };
        let plan = if let Some(t) = records.get(&name).or(external_intent.as_ref()) {
            let p = &t.plan;
            if p.job != job.id || p.revision != job.revision || generation < p.generation {
                return Err(MessageError::Conflict);
            }
            if exists && material()? != (p.ciphertext_sha256.clone(), p.bytes) {
                return Err(MessageError::Conflict);
            }
            p.clone()
        } else {
            if status_only {
                return Ok(
                    serde_json::json!({"id":name,"tombstoned":false,"payload_present":exists}),
                );
            }
            if !exists {
                return Err(MessageError::Missing);
            }
            if records.len() >= MAX_DELETED || remote.len() >= MAX_DELETED {
                return Err(MessageError::Limit);
            }
            let (ciphertext_sha256, bytes) = material()?;
            DeletePlan {
                version: 1,
                root: self.root.clone(),
                scope: ScopeWire::from(scope),
                job: job.id.clone(),
                revision: job.revision,
                id: name.clone(),
                key_sha256: s.binding.key_sha256.clone(),
                generation,
                ciphertext_sha256,
                bytes,
            }
        };
        let review = deletion_review(&plan)?;
        if let Some(expected) = expected {
            if expected != review {
                return Err(MessageError::Conflict);
            }
            let raw = if let Some(raw) = remote.get(&name) {
                raw.clone()
            } else if records.contains_key(&name) {
                read_bytes(&marker, MAX_DELETED_BYTES)?
            } else {
                encoded(&Deleted::create(plan.clone(), &s.key)?)?
            };
            if raw.len() as u64 > MAX_DELETED_BYTES {
                return Err(MessageError::Limit);
            }
            if let Some(p) = &remote_marker {
                let registry = self.registry.as_ref().ok_or(MessageError::Denied)?;
                put_exact(&registry.binding.registry, p, &raw)?;
            }
            put_exact(&self.root, &marker, &raw)?;
            let t: Deleted = serde_json::from_slice(&read_bytes(&marker, MAX_DELETED_BYTES)?)
                .map_err(|_| MessageError::Invalid)?;
            t.verify(&s.key)?;
            if t.plan != plan {
                return Err(MessageError::Conflict);
            }
            if present(&path)? {
                if material()? != (plan.ciphertext_sha256.clone(), plan.bytes) {
                    return Err(MessageError::Conflict);
                }
                fs::remove_file(&path)?;
                #[cfg(unix)]
                File::open(&self.root)?.sync_all()?;
                if present(&path)? {
                    return Err(MessageError::Conflict);
                }
            }
        }
        Ok(
            serde_json::json!({"review_sha256":review,"id":name,"generation":plan.generation,
            "ciphertext_sha256":plan.ciphertext_sha256,"key_sha256":plan.key_sha256,"bytes":plan.bytes,
            "tombstoned":present(&marker)?||remote_marker.as_ref().map(|p|present(p)).transpose()?.unwrap_or(false),
            "payload_present":present(&path)?,"applied":expected.is_some(),
            "history_preserved":true,"external_copies_removed":false,"secure_erase":false}),
        )
    }
    /// Inspect a staged vault's filenames without opening or decrypting it.
    /// Scope and external anchor must be current; no permission to restore.
    pub fn restore_review(&self, scope: &Scope, candidate: &Path) -> Result<serde_json::Value> {
        self.check_scope(scope)?;
        let registry = self.registry.as_ref().ok_or(MessageError::Denied)?;
        let candidate = directory(candidate)?;
        separate(&candidate, &self.root)?;
        separate(&candidate, &registry.binding.registry)?;
        let staged = Self::lock(&candidate)?;
        let remote = self.external_records()?;
        let mut files = BTreeMap::new();
        for e in fs::read_dir(&staged.root)? {
            let e = e?;
            let n = e
                .file_name()
                .into_string()
                .map_err(|_| MessageError::Invalid)?;
            let m = checked_file(&e.path())?;
            if n == LOCK || n == MARKER || n == REGISTRY_ANCHOR {
                continue;
            }
            if n.starts_with(DELETED_PREFIX) {
                marker_name(&n)?;
                continue;
            }
            let id = n
                .strip_suffix(".sealed")
                .or_else(|| n.strip_suffix(".json"))
                .ok_or(MessageError::Invalid)?;
            if !valid_digest(id) || m.len() == 0 || m.len() > MAX_RECORD_BYTES + OVERHEAD {
                return Err(MessageError::Invalid);
            }
            let raw = read_bytes(&e.path(), MAX_RECORD_BYTES + OVERHEAD)?;
            if raw.len() as u64 != m.len() {
                return Err(MessageError::Conflict);
            }
            if files
                .insert(
                    id.to_owned(),
                    (m.len(), hex(&Sha256::digest(&raw)), remote.contains_key(id)),
                )
                .is_some()
                || files.len() > MAX_RECORDS
            {
                return Err(MessageError::Conflict);
            }
        }
        let blocked: Vec<_> = files
            .iter()
            .filter(|(_, (_, _, blocked))| *blocked)
            .map(|(id, _)| id)
            .collect();
        let review = hex(&Sha256::digest(encoded(&(
            "rustollama-message-restore-review-v2",
            &registry.binding,
            &staged.root,
            &files,
            fingerprints(&remote),
        ))?));
        Ok(
            serde_json::json!({"review_sha256":review,"records":files.len(),"blocked_ids":blocked,
            "blocked_count":blocked.len(),"ciphertext_bytes_hashed":true,"payloads_verified":false,"restore_authorized":false,"cutover":false}),
        )
    }
    /// Authenticate all available local/external deletion evidence against
    /// exact historical key fingerprints. Missing keys block the review;
    /// supplied keys are never serialized and no key retirement is allowed.
    pub fn audit_deleted(
        &self,
        scope: &Scope,
        keys: &BTreeMap<String, Zeroizing<[u8; 32]>>,
    ) -> Result<serde_json::Value> {
        self.check_scope(scope)?;
        let s = self.sealed.as_ref().ok_or(MessageError::Denied)?;
        let registry = self.registry.as_ref().ok_or(MessageError::Denied)?;
        let local = self.local_marker_bytes()?;
        let remote = self.external_records()?;
        if union_records(&local, &remote)? != remote {
            return Err(MessageError::Conflict);
        }
        let mut dependencies: BTreeMap<String, Vec<String>> = BTreeMap::new();
        dependencies
            .entry(s.binding.key_sha256.clone())
            .or_default()
            .push("active-message-vault".into());
        for (name, raw) in &remote {
            let t: Deleted = serde_json::from_slice(raw).map_err(|_| MessageError::Invalid)?;
            validate_deleted(&t.plan, name, &registry.binding.scope)?;
            let key = keys.get(&t.plan.key_sha256).ok_or(MessageError::Missing)?;
            if hex(&Sha256::digest(&key[..])) != t.plan.key_sha256 {
                return Err(MessageError::Denied);
            }
            t.verify(key)?;
            dependencies
                .entry(t.plan.key_sha256)
                .or_default()
                .push(format!("message:{name}"));
        }
        let hashes = fingerprints(&remote);
        let review = hex(&Sha256::digest(encoded(&(
            "rustollama-message-history-audit-v1",
            &s.binding,
            &registry.binding,
            &hashes,
            &dependencies,
        ))?));
        Ok(
            serde_json::json!({"review_sha256":review,"record_hashes":hashes,"dependencies":dependencies,
            "external_tags_verified":true,"key_retirement_authorized":false}),
        )
    }
    pub fn deleted_review(&self, scope: &Scope) -> Result<serde_json::Value> {
        self.check_scope(scope)?;
        let s = self.sealed.as_ref().ok_or(MessageError::Denied)?;
        let records = self.deleted_inventory()?;
        let mut rows = Vec::new();
        for (id, t) in &records {
            let p = &t.plan;
            rows.push(serde_json::json!({"id":id,"job":p.job,"revision":p.revision,"generation":p.generation,
                "key_sha256":p.key_sha256,"ciphertext_sha256":p.ciphertext_sha256,
                "payload_present":present(&self.root.join(format!("{id}.sealed")))?}));
        }
        let remote = self.external_records()?;
        let mut external_keys: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (id, raw) in &remote {
            let t: Deleted = serde_json::from_slice(raw).map_err(|_| MessageError::Invalid)?;
            external_keys
                .entry(t.plan.key_sha256)
                .or_default()
                .push(id.clone());
        }
        let review = hex(&Sha256::digest(encoded(&(
            "rustollama-message-deleted-review-v2",
            &s.binding,
            &rows,
            fingerprints(&remote),
        ))?));
        Ok(
            serde_json::json!({"review_sha256":review,"records":rows,"required_key_sha256":s.binding.key_sha256,
            "key_retirement_authorized":false,"historical_tags_verified":true,"external_copies_reviewed":false,
            "external_required_keys":external_keys,"external_historical_tags_verified":false}),
        )
    }
    /// A4 retention inventory. Complete exact historical bindings are mandatory;
    /// absence of a known reference is not permission to remove any record.
    pub fn retention_review(&self, scope: &Scope, jobs: &[Job]) -> Result<serde_json::Value> {
        let sealed = self.sealed.as_ref().ok_or(MessageError::Denied)?;
        let inventory = self.rotation_inventory(scope, jobs)?;
        let records:Vec<_>=inventory.iter().map(|(id,(binding,hash,len))|
            serde_json::json!({"id":id,"job":binding.job,"revision":binding.revision,
                "ciphertext_sha256":hash,"bytes":len,"disposition":"protected_historical_reference"})).collect();
        let deleted = fingerprints(&self.external_records()?);
        let review = hex(&Sha256::digest(encoded(&(
            "rustollama-message-retention-v2",
            &sealed.binding,
            &records,
            &deleted,
        ))?));
        Ok(
            serde_json::json!({"review_sha256":review,"key_sha256":sealed.binding.key_sha256,
            "records":records,"bytes":inventory.values().map(|(_,_,n)|*n).sum::<u64>(),
            "inventory_complete":true,"deletion_authorized":false,"retention":"until_manual_deletion","external_tombstone_hashes":deleted}),
        )
    }
    /// Read-only preview except for cooperative destination lock creation.
    /// Apply writes only to a separate empty root, publishes marker last.
    /// No cutover, overwrite or deletion of original records/keys.
    pub fn rotate_copy(
        &self,
        scope: &Scope,
        jobs: &[Job],
        destination: &Path,
        new_key: Zeroizing<[u8; 32]>,
        expected: Option<&str>,
    ) -> Result<RotationReview> {
        let old = self.sealed.as_ref().ok_or(MessageError::Denied)?;
        let destination = directory(destination)?;
        if destination.starts_with(&self.root) || self.root.starts_with(&destination) {
            return Err(MessageError::Denied);
        }
        let mut target = Self::lock(&destination)?;
        for e in fs::read_dir(&target.root)? {
            let e = e?;
            checked_file(&e.path())?;
            if e.file_name() != LOCK {
                return Err(MessageError::Conflict);
            }
        }
        if let Some(registry) = &self.registry {
            separate(&target.root, &registry.binding.registry)?;
        }
        let new_binding = target.vault_binding(scope, &new_key);
        if old.binding.key_sha256 == new_binding.key_sha256 {
            return Err(MessageError::Denied);
        }
        let inventory = self.rotation_inventory(scope, jobs)?;
        let external = self.external_records()?;
        let evidence: Vec<_> = inventory
            .iter()
            .map(|(id, (_, hash, len))| (id, hash, len))
            .collect();
        let registry_binding = self.registry.as_ref().map(|r| &r.binding);
        let review = RotationReview {
            review_sha256: hex(&Sha256::digest(encoded(&(
                "rustollama-message-rotation-v2",
                &old.binding,
                &new_binding,
                &evidence,
                registry_binding,
                fingerprints(&external),
            ))?)),
            records: inventory.len(),
            bytes: inventory.values().map(|(_, _, n)| *n).sum(),
            old_key_sha256: old.binding.key_sha256.clone(),
            new_key_sha256: new_binding.key_sha256.clone(),
        };
        let Some(expected) = expected else {
            return Ok(review);
        };
        if expected != review.review_sha256 {
            return Err(MessageError::Conflict);
        }
        target.sealed = Some(Sealed {
            binding: new_binding,
            key: new_key,
        });
        for (name, (b, source_hash, _)) in &inventory {
            let p = self.path(b)?;
            let source = read_bytes(&p, MAX_RECORD_BYTES + OVERHEAD)?;
            if hex(&Sha256::digest(&source)) != *source_hash {
                return Err(MessageError::Conflict);
            }
            let record = self.read(&p, b)?;
            let raw = Zeroizing::new(encoded(&record)?);
            let material = target.seal(b, &raw)?;
            let output = target.root.join(format!("{name}.sealed"));
            write_new(&target.root, &output, &material)?;
            let check = target.read(&output, b)?;
            if check.binding != record.binding || check.text != record.text {
                return Err(MessageError::Conflict);
            }
        }
        if target.inventory()? != inventory.len() {
            return Err(MessageError::Conflict);
        }
        // Source holds the external lock. Bind destination before its
        // live marker; an old reader rejects the extra anchor.
        if let Some(registry) = &self.registry {
            separate(&target.root, &registry.binding.registry)?;
            let anchor = encoded(&registry.binding)?;
            if anchor.len() as u64 > MAX_DELETED_BYTES {
                return Err(MessageError::Limit);
            }
            write_new(&target.root, &target.root.join(REGISTRY_ANCHOR), &anchor)?;
            if self.external_records()? != external {
                return Err(MessageError::Conflict);
            }
        }
        let sealed = target.sealed.as_ref().ok_or(MessageError::Denied)?;
        let marker = encoded(&sealed.binding)?;
        if marker.len() > 16384 {
            return Err(MessageError::Limit);
        }
        write_new(&target.root, &target.root.join(MARKER), &marker)?;
        Ok(review)
    }
    /// Sibling controlled dispatcher may stage a prompt before Start.
    /// No public accessor before the scheduler CAS acknowledges Start.
    pub(super) fn stage(&self, scope: &Scope, job: &Job, lease: &Lease) -> Result<ResolvedMessage> {
        if lease.job != job.id {
            return Err(MessageError::Denied);
        }
        let text = self.resolve(scope, job)?;
        Ok(ResolvedMessage {
            lease: lease.clone(),
            revision: job.revision,
            target: job.target.clone(),
            text,
        })
    }
    pub fn verify(&self, scope: &Scope, job: &Job) -> Result<MessageReceipt> {
        let text = self.resolve(scope, job)?;
        receipt(&binding(scope, job)?, &text, true)
    }
}
impl<S: CheckpointStore> DurableScheduler<S> {
    /// Trusted host entry point for simple (non-coordinated) model dispatch.
    /// Requires exact claimed lease and current host-supplied authorization.
    /// Preview start on a clone BEFORE reading the material; expose text
    /// only after the actual durable Start CAS succeeds. No external effect,
    /// permission issuance, worker fencing or provider invocation here.
    pub async fn start_with_message(
        &mut self,
        scope: &Scope,
        lease: &Lease,
        auth: &Authorization,
        messages: &MessageStore,
    ) -> Result<ResolvedMessage> {
        self.healthy()?;
        let mut candidate = self.state.clone();
        candidate
            .start(scope, lease, auth)
            .map_err(DurableError::Scheduler)?;
        let job = candidate
            .jobs
            .get(&lease.job)
            .ok_or(MessageError::Scheduler(DurableError::Scheduler(
                Error::Missing,
            )))?
            .job
            .clone();
        let text = messages.resolve(scope, &job)?;
        self.start(scope, lease, auth).await?;
        Ok(ResolvedMessage {
            lease: lease.clone(),
            revision: job.revision,
            target: job.target,
            text,
        })
    }
}
