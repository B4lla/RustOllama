//! Immutable private local message material. Checkpoint stores only digest.
//! Not encrypted at rest; trusted operator/cooperating local writers only.
//! Never expose material by a hash-only lookup, in diagnostics, or on stdout.
use super::{CheckpointStore, DurableError, DurableScheduler, ScopeWire};
use crate::{
    Revision,
    scheduler::{Authorization, Context, Error, Job, Lease, Target},
};
use ai_tool_broker::Scope;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
};
use tempfile::NamedTempFile;

pub const MAX_MESSAGE_BYTES: usize = 64 * 1024;
const MAX_RECORD_BYTES: u64 = 512 * 1024;
const MAX_RECORDS: usize = 512;
const LOCK: &str = "messages.lock";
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
    text: String,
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
fn directory(p: &Path) -> Result<PathBuf> {
    let p = std::path::absolute(p)?;
    if p.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(MessageError::Denied);
    }
    for a in p.ancestors() {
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
fn checked_file(p: &Path) -> Result<fs::Metadata> {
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
fn present(p: &Path) -> Result<bool> {
    match fs::symlink_metadata(p) {
        Ok(_) => {
            checked_file(p)?;
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}
fn read(p: &Path) -> Result<Record> {
    let m = checked_file(p)?;
    if m.len() == 0 || m.len() > MAX_RECORD_BYTES {
        return Err(MessageError::Limit);
    }
    let mut raw = Vec::new();
    File::open(p)?
        .take(MAX_RECORD_BYTES + 1)
        .read_to_end(&mut raw)?;
    if raw.len() as u64 != m.len() || raw.len() as u64 > MAX_RECORD_BYTES {
        return Err(MessageError::Invalid);
    }
    let r: Record = serde_json::from_slice(&raw).map_err(|_| MessageError::Invalid)?;
    if r.version != 1 {
        return Err(MessageError::Invalid);
    }
    receipt(&r.binding, &r.text, false)?;
    Ok(r)
}
pub struct MessageStore {
    root: PathBuf,
    _lease: File,
}
impl MessageStore {
    /// Explicit existing private directory, distinct from scheduler root.
    /// No implicit directory provisioning; Windows ACL is operator-managed.
    pub fn open(root: &Path) -> Result<Self> {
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
        let s = Self {
            root,
            _lease: lease,
        };
        s.inventory()?;
        Ok(s)
    }
    fn inventory(&self) -> Result<usize> {
        let mut count = 0;
        for e in fs::read_dir(&self.root)? {
            let e = e?;
            let n = e
                .file_name()
                .into_string()
                .map_err(|_| MessageError::Invalid)?;
            checked_file(&e.path())?;
            if n == LOCK {
                continue;
            }
            let key = n.strip_suffix(".json").ok_or(MessageError::Invalid)?;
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
            if e.metadata()?.len() > MAX_RECORD_BYTES {
                return Err(MessageError::Limit);
            }
        }
        Ok(count)
    }
    fn path(&self, b: &Binding) -> Result<PathBuf> {
        Ok(self.root.join(format!("{}.json", id(b)?)))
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
        let b = binding(scope, job)?;
        let mut result = receipt(&b, text, false)?;
        let path = self.path(&b)?;
        if present(&path)? {
            let old = read(&path)?;
            if old.binding != b || old.text != text {
                return Err(MessageError::Conflict);
            }
            result.reused = true;
            return Ok(result);
        }
        if self.inventory()? >= MAX_RECORDS {
            return Err(MessageError::Limit);
        }
        let raw = encoded(&Record {
            version: 1,
            binding: b,
            text: text.into(),
        })?;
        if raw.len() as u64 > MAX_RECORD_BYTES {
            return Err(MessageError::Limit);
        }
        let mut tmp = NamedTempFile::new_in(&self.root)?;
        tmp.write_all(&raw)?;
        tmp.as_file().sync_all()?;
        tmp.persist_noclobber(path)
            .map_err(|_| MessageError::Conflict)?;
        #[cfg(unix)]
        File::open(&self.root)?.sync_all()?;
        Ok(result)
    }
    fn resolve(&self, scope: &Scope, job: &Job) -> Result<String> {
        let b = binding(scope, job)?;
        let path = self.path(&b)?;
        if !present(&path)? {
            return Err(MessageError::Missing);
        }
        let r = read(&path)?;
        if r.binding != b {
            return Err(MessageError::Conflict);
        }
        Ok(r.text)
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
