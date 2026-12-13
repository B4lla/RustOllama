//! F16 trusted-host worker protocol. Pre-provisioned per-session secret
//! authenticates frames; a distinct host key authenticates journal records.
//! Not a transport, peer discovery, or proof of OS/process release.
use super::{
    CheckpointStore, CommitMetadata, DurableError, DurableScheduler, Operation, ScopeWire,
    broker_dispatch::{BrokerError, CompletionEvidence},
    decode, encode,
    messages::{self, MessageError, MessageStore, ResolvedMessage},
};
use crate::scheduler::{
    Outcome, State,
    control::{ClockSample, Fence, LiveEvidence, TokenUsage},
};
use ai_tool_broker::{Approval, Policy, Request, Scope};
use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit, Payload},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

const LOCK: &str = "worker-journal.lock";
const ANCHOR: &str = "worker-journal.v1";
const MAX_RECORD: u64 = 64 * 1024;
const MAX_RESULT: usize = 1024 * 1024;
const MAX_FILES: usize = 8192;
const MAX_EVENTS: u64 = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkerError {
    Denied,
    Invalid,
    Conflict,
    Limit,
    Io,
    Uncertain,
    Broker(BrokerError),
    Scheduler(DurableError),
    Storage(MessageError),
}
impl From<BrokerError> for WorkerError {
    fn from(e: BrokerError) -> Self {
        Self::Broker(e)
    }
}
impl From<DurableError> for WorkerError {
    fn from(e: DurableError) -> Self {
        Self::Scheduler(e)
    }
}
impl From<MessageError> for WorkerError {
    fn from(e: MessageError) -> Self {
        Self::Storage(e)
    }
}
impl From<std::io::Error> for WorkerError {
    fn from(_: std::io::Error) -> Self {
        Self::Io
    }
}
pub type Result<T> = std::result::Result<T, WorkerError>;
fn bytes<T: Serialize>(v: &T) -> Result<Vec<u8>> {
    serde_json::to_vec(v).map_err(|_| WorkerError::Invalid)
}
fn hash(raw: &[u8]) -> [u8; 32] {
    Sha256::digest(raw).into()
}
fn hex(raw: &[u8]) -> String {
    raw.iter().map(|b| format!("{b:02x}")).collect()
}
fn valid_hex(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
fn randomness<const N: usize>() -> Result<[u8; N]> {
    let mut r = [0; N];
    getrandom::fill(&mut r).map_err(|_| WorkerError::Io)?;
    Ok(r)
}
fn cipher(key: &[u8; 32]) -> Result<XChaCha20Poly1305> {
    XChaCha20Poly1305::new_from_slice(key).map_err(|_| WorkerError::Invalid)
}
fn tag<T: Serialize>(domain: &str, body: &T, key: &[u8; 32], nonce: &[u8; 24]) -> Result<[u8; 16]> {
    cipher(key)?
        .encrypt(
            XNonce::from_slice(nonce),
            Payload {
                msg: &[],
                aad: &bytes(&(domain, body))?,
            },
        )
        .map_err(|_| WorkerError::Denied)?
        .try_into()
        .map_err(|_| WorkerError::Invalid)
}
fn verify<T: Serialize>(
    domain: &str,
    body: &T,
    key: &[u8; 32],
    nonce: &[u8; 24],
    tag: &[u8; 16],
) -> Result<()> {
    let raw = cipher(key)?
        .decrypt(
            XNonce::from_slice(nonce),
            Payload {
                msg: tag,
                aad: &bytes(&(domain, body))?,
            },
        )
        .map_err(|_| WorkerError::Denied)?;
    if !raw.is_empty() {
        return Err(WorkerError::Invalid);
    }
    Ok(())
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Signed<T> {
    body: T,
    nonce: [u8; 24],
    tag: [u8; 16],
}
impl<T: Serialize> Signed<T> {
    fn new(domain: &str, body: T, key: &[u8; 32]) -> Result<Self> {
        let nonce = randomness()?;
        let tag = tag(domain, &body, key, &nonce)?;
        Ok(Self { body, nonce, tag })
    }
    fn verify(&self, domain: &str, key: &[u8; 32]) -> Result<()> {
        verify(domain, &self.body, key, &self.nonce, &self.tag)
    }
}
#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Anchor {
    version: u32,
    root: PathBuf,
    scope: ScopeWire,
    host_key_sha256: [u8; 32],
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerTicket {
    pub attempt: [u8; 32],
    pub challenge: [u8; 32],
    pub worker: String,
    pub session: String,
    pub expires_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum WorkerEvent {
    Ready,
    Heartbeat {
        tokens: u64,
    },
    LocalLiveness {
        reserved_cap: u64,
    },
    Result {
        tokens: u64,
        payload_sha256: [u8; 32],
    },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Frame {
    ticket: WorkerTicket,
    sequence: u64,
    event: WorkerEvent,
}
/// An authenticated, versioned frame. Keys are never serialized.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerProof {
    frame: Frame,
    nonce: [u8; 24],
    tag: [u8; 16],
}
impl WorkerProof {
    pub fn sign(
        ticket: &WorkerTicket,
        sequence: u64,
        event: WorkerEvent,
        key: &[u8; 32],
    ) -> Result<Self> {
        if sequence == 0 || sequence > MAX_EVENTS {
            return Err(WorkerError::Limit);
        }
        let frame = Frame {
            ticket: ticket.clone(),
            sequence,
            event,
        };
        let nonce = randomness()?;
        let tag = tag("rustollama-worker-frame-v1", &frame, key, &nonce)?;
        Ok(Self { frame, nonce, tag })
    }
    pub(super) fn event(&self) -> &WorkerEvent {
        &self.frame.event
    }
    pub(super) fn verify(
        &self,
        ticket: &WorkerTicket,
        sequence: u64,
        key: &[u8; 32],
    ) -> Result<()> {
        if &self.frame.ticket != ticket
            || self.frame.sequence != sequence
            || sequence == 0
            || sequence > MAX_EVENTS
        {
            return Err(WorkerError::Conflict);
        }
        verify(
            "rustollama-worker-frame-v1",
            &self.frame,
            key,
            &self.nonce,
            &self.tag,
        )
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Intent {
    version: u32,
    scope: ScopeWire,
    fence: Fence,
    ticket: WorkerTicket,
    job_sha256: [u8; 32],
    worker_key_sha256: [u8; 32],
    generation: u64,
    max_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    local_cap: Option<u64>,
}
fn attempt_id(scope: &ScopeWire, f: &Fence) -> Result<[u8; 32]> {
    Ok(hash(&bytes(&("rustollama-worker-attempt-v1", scope, f))?))
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Accepted {
    attempt: [u8; 32],
    proof: WorkerProof,
    observed_ms: u64,
}
#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Release {
    attempt: [u8; 32],
    result_sha256: [u8; 32],
    ciphertext_sha256: [u8; 32],
    tokens: u64,
    host_evidence_sha256: [u8; 32],
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Completed {
    attempt: [u8; 32],
    release_sha256: [u8; 32],
    generation: u64,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CompletionRepair {
    attempt: [u8; 32],
    release_sha256: [u8; 32],
    observed_generation: u64,
    checkpoint_sha256: String,
    review_sha256: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryAction {
    Quarantine,
    Fail,
    Cancel,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RecoveryIntent {
    attempt: [u8; 32],
    action: RecoveryAction,
    generation: u64,
    next_generation: u64,
    checkpoint_sha256: String,
    next_checkpoint_sha256: String,
    review_sha256: String,
    independent_evidence_sha256: Option<String>,
    fence_observation_sha256: String,
}
fn filename(id: &[u8; 32], part: &str) -> String {
    format!("attempt-{}-{part}", hex(id))
}
pub struct WorkerJournal {
    root: PathBuf,
    scope: ScopeWire,
    key: Zeroizing<[u8; 32]>,
    _lease: File,
}
impl WorkerJournal {
    /// Explicit empty-root initialization or exact existing anchor. The key
    /// must be supplied by a trusted host; not the worker or a model.
    pub fn open(
        root: &Path,
        scope: &Scope,
        key: Zeroizing<[u8; 32]>,
        initialize: bool,
    ) -> Result<Self> {
        let root = messages::directory(root)?;
        let lock = root.join(LOCK);
        messages::present(&lock)?;
        let mut opts = OpenOptions::new();
        opts.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let lease = opts.open(&lock)?;
        messages::checked_file(&lock)?;
        fs2::FileExt::try_lock_exclusive(&lease).map_err(|_| WorkerError::Conflict)?;
        let binding = Anchor {
            version: 1,
            root: root.clone(),
            scope: ScopeWire::from(scope),
            host_key_sha256: hash(&key[..]),
        };
        let marker = root.join(ANCHOR);
        if initialize {
            for e in fs::read_dir(&root)? {
                if e?.file_name() != LOCK {
                    return Err(WorkerError::Conflict);
                }
            }
            let signed = Signed::new("rustollama-worker-anchor-v1", binding, &key)?;
            messages::write_new(&root, &marker, &bytes(&signed)?)?;
        } else {
            let signed: Signed<Anchor> =
                serde_json::from_slice(&messages::read_bytes(&marker, MAX_RECORD)?)
                    .map_err(|_| WorkerError::Invalid)?;
            signed.verify("rustollama-worker-anchor-v1", &key)?;
            if signed.body != binding {
                return Err(WorkerError::Denied);
            }
        }
        let j = Self {
            root,
            scope: ScopeWire::from(scope),
            key,
            _lease: lease,
        };
        j.capacity(0)?;
        Ok(j)
    }
    /// Same-process local adapters must not reuse a session key already
    /// present in this journal. Call before consuming the launch ticket.
    pub(crate) fn check_fresh_worker_key(&self, key: &[u8; 32]) -> Result<()> {
        let fingerprint = hash(key);
        if fingerprint == hash(&self.key[..]) {
            return Err(WorkerError::Denied);
        }
        self.capacity(MAX_EVENTS as usize + 4)?;
        for item in fs::read_dir(&self.root)? {
            let item = item?;
            let name = item
                .file_name()
                .into_string()
                .map_err(|_| WorkerError::Invalid)?;
            if name.starts_with("attempt-") && name.ends_with("-intent.json") {
                let raw = messages::read_bytes(&item.path(), MAX_RECORD)?;
                let prior: Signed<Intent> =
                    serde_json::from_slice(&raw).map_err(|_| WorkerError::Invalid)?;
                prior.verify("rustollama-worker-intent-v1", &self.key)?;
                if prior.body.worker_key_sha256 == fingerprint {
                    return Err(WorkerError::Conflict);
                }
            }
        }
        Ok(())
    }
    pub(crate) fn capacity(&self, additional: usize) -> Result<()> {
        let mut count = 0usize;
        for e in fs::read_dir(&self.root)? {
            let e = e?;
            messages::checked_file(&e.path())?;
            let n = e
                .file_name()
                .into_string()
                .map_err(|_| WorkerError::Invalid)?;
            if n == LOCK || n == ANCHOR {
                continue;
            }
            if !n.starts_with("attempt-") {
                return Err(WorkerError::Conflict);
            }
            count += 1;
            if count > MAX_FILES {
                return Err(WorkerError::Limit);
            }
        }
        if count.checked_add(additional).is_none_or(|n| n > MAX_FILES) {
            return Err(WorkerError::Limit);
        }
        Ok(())
    }
    fn write<T: Serialize>(
        &self,
        id: &[u8; 32],
        part: &str,
        domain: &str,
        body: T,
    ) -> Result<[u8; 32]> {
        self.capacity(1)?;
        let raw = bytes(&Signed::new(domain, body, &self.key)?)?;
        if raw.len() as u64 > MAX_RECORD {
            return Err(WorkerError::Limit);
        }
        messages::write_new(&self.root, &self.root.join(filename(id, part)), &raw)?;
        Ok(hash(&raw))
    }
    fn read<T: Serialize + serde::de::DeserializeOwned>(
        &self,
        id: &[u8; 32],
        part: &str,
        domain: &str,
    ) -> Result<(T, [u8; 32])> {
        let raw = messages::read_bytes(&self.root.join(filename(id, part)), MAX_RECORD)?;
        let signed: Signed<T> = serde_json::from_slice(&raw).map_err(|_| WorkerError::Invalid)?;
        signed.verify(domain, &self.key)?;
        Ok((signed.body, hash(&raw)))
    }
    fn persist_result(
        &self,
        id: &[u8; 32],
        payload: &[u8],
        expected: [u8; 32],
    ) -> Result<[u8; 32]> {
        if payload.is_empty() || payload.len() > MAX_RESULT || hash(payload) != expected {
            return Err(WorkerError::Invalid);
        }
        self.capacity(1)?;
        let nonce: [u8; 24] = randomness()?;
        let aad = bytes(&("rustollama-worker-result-v1", &self.scope, id, expected))?;
        let ct = cipher(&self.key)?
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: payload,
                    aad: &aad,
                },
            )
            .map_err(|_| WorkerError::Denied)?;
        let mut raw = Vec::with_capacity(24 + ct.len());
        raw.extend_from_slice(&nonce);
        raw.extend_from_slice(&ct);
        messages::write_new(
            &self.root,
            &self.root.join(filename(id, "result.sealed")),
            &raw,
        )?;
        let digest = hash(&raw);
        self.verify_result(id, expected, digest)?;
        Ok(digest)
    }
    fn verify_result(&self, id: &[u8; 32], expected: [u8; 32], ciphertext: [u8; 32]) -> Result<()> {
        self.decrypt_result(id, expected, ciphertext).map(|_| ())
    }
    fn decrypt_result(
        &self,
        id: &[u8; 32],
        expected: [u8; 32],
        ciphertext: [u8; 32],
    ) -> Result<Zeroizing<Vec<u8>>> {
        let raw = messages::read_bytes(
            &self.root.join(filename(id, "result.sealed")),
            (MAX_RESULT + 40) as u64,
        )?;
        if raw.len() <= 40 || hash(&raw) != ciphertext {
            return Err(WorkerError::Conflict);
        }
        let aad = bytes(&("rustollama-worker-result-v1", &self.scope, id, expected))?;
        let plain = Zeroizing::new(
            cipher(&self.key)?
                .decrypt(
                    XNonce::from_slice(&raw[..24]),
                    Payload {
                        msg: &raw[24..],
                        aad: &aad,
                    },
                )
                .map_err(|_| WorkerError::Denied)?,
        );
        if hash(&plain) != expected {
            return Err(WorkerError::Conflict);
        }
        Ok(plain)
    }
    /// List host-authenticated attempt identities, never plaintext. A
    /// historical worker key is still required for full event authentication.
    pub fn attempts(&self, scope: &Scope) -> Result<serde_json::Value> {
        if self.scope != ScopeWire::from(scope) {
            return Err(WorkerError::Denied);
        }
        self.capacity(0)?;
        let mut rows = std::collections::BTreeMap::new();
        let mut parts = Vec::new();
        for entry in fs::read_dir(&self.root)? {
            let entry = entry?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| WorkerError::Invalid)?;
            if name == LOCK || name == ANCHOR {
                continue;
            }
            let rest = name.strip_prefix("attempt-").ok_or(WorkerError::Invalid)?;
            let (id, part) = rest.split_once('-').ok_or(WorkerError::Invalid)?;
            if !valid_hex(id) {
                return Err(WorkerError::Invalid);
            }
            if part == "intent.json" {
                let raw = messages::read_bytes(&entry.path(), MAX_RECORD)?;
                let signed: Signed<Intent> =
                    serde_json::from_slice(&raw).map_err(|_| WorkerError::Invalid)?;
                signed.verify("rustollama-worker-intent-v1", &self.key)?;
                let i = signed.body;
                if i.version != 1
                    || i.scope != self.scope
                    || hex(&attempt_id(&self.scope, &i.fence)?) != id
                    || i.ticket.attempt != attempt_id(&self.scope, &i.fence)?
                    || i.ticket.worker != i.fence.lease.worker
                    || i.ticket.session != i.fence.session
                {
                    return Err(WorkerError::Conflict);
                }
                if rows
                    .insert(
                        id.to_owned(),
                        serde_json::json!({"attempt":id,"fence":i.fence,
                    "worker_key_sha256":hex(&i.worker_key_sha256),"intent_generation":i.generation,
                    "intent_sha256":hex(&hash(&raw)),"worker_events_verified":false}),
                    )
                    .is_some()
                {
                    return Err(WorkerError::Conflict);
                }
            } else {
                let event = part
                    .strip_prefix("event-")
                    .and_then(|v| v.strip_suffix(".json"))
                    .and_then(|v| v.parse::<u64>().ok())
                    .is_some_and(|n| {
                        n > 0 && n <= MAX_EVENTS && part == format!("event-{n:03}.json")
                    });
                if !event
                    && !matches!(
                        part,
                        "result.sealed"
                            | "release.json"
                            | "completed.json"
                            | "completion-repair.json"
                            | "recovery-intent.json"
                    )
                {
                    return Err(WorkerError::Invalid);
                }
                parts.push(id.to_owned());
            }
        }
        if parts.iter().any(|id| !rows.contains_key(id)) {
            return Err(WorkerError::Conflict);
        }
        Ok(
            serde_json::json!({"attempts":rows.into_values().collect::<Vec<_>>(),
            "host_intents_verified":true,"checkpoint_correlated":false,"payloads_disclosed":false}),
        )
    }
    /// Retrieve only a fully authenticated terminal result matching the
    /// current checkpoint and an exact metadata review. No implicit display.
    pub async fn read_completed<S: CheckpointStore>(
        &self,
        store: S,
        scope: &Scope,
        fence: &Fence,
        worker_key: &[u8; 32],
        expected: &str,
    ) -> Result<Zeroizing<Vec<u8>>> {
        if !valid_hex(expected) {
            return Err(WorkerError::Invalid);
        }
        let report = self
            .checkpoint_review(store, scope, fence, worker_key)
            .await?;
        if report["review_sha256"].as_str() != Some(expected)
            || report["disposition"].as_str() != Some("completed_consistent")
            || report["retained_lease"] != false
        {
            return Err(WorkerError::Denied);
        }
        let id = attempt_id(&self.scope, fence)?;
        let (r, _): (Release, _) =
            self.read(&id, "release.json", "rustollama-worker-release-v1")?;
        self.decrypt_result(&id, r.result_sha256, r.ciphertext_sha256)
    }
    /// Read-only audit of a known attempt. Never resumes an old session,
    /// never returns payloads, and never authorizes a scheduler transition.
    /// Inspect the journal and the exact durable checkpoint without Restore
    /// (which mutates live attempts). A missing or mismatched receipt is
    /// never sufficient to release a fence or replay an execution.
    pub async fn checkpoint_review<S: CheckpointStore>(
        &self,
        mut store: S,
        scope: &Scope,
        fence: &Fence,
        worker_key: &[u8; 32],
    ) -> Result<serde_json::Value> {
        let raw = store
            .load()
            .await
            .map_err(DurableError::Store)?
            .ok_or(DurableError::Missing)?;
        self.checkpoint_review_bytes(scope, fence, worker_key, &raw)
    }
    fn checkpoint_review_bytes(
        &self,
        scope: &Scope,
        fence: &Fence,
        worker_key: &[u8; 32],
        raw: &[u8],
    ) -> Result<serde_json::Value> {
        let audit = self.audit(scope, fence, worker_key)?;
        let id = attempt_id(&self.scope, fence)?;
        let (intent, intent_sha): (Intent, _) =
            self.read(&id, "intent.json", "rustollama-worker-intent-v1")?;
        let (q, generation) = decode(scope, raw)?;
        if generation < intent.generation {
            return Err(WorkerError::Conflict);
        }
        let entry = q.jobs.get(&fence.lease.job).ok_or(WorkerError::Conflict)?;
        let record = entry
            .records
            .get(&fence.lease.due_ms)
            .ok_or(WorkerError::Conflict)?;
        let control = entry.control.as_ref().ok_or(WorkerError::Conflict)?;
        if hash(&bytes(&entry.job)?) != intent.job_sha256 || record.attempt != fence.lease.attempt {
            return Err(WorkerError::Conflict);
        }
        let active = control.active_fence();
        let occupied = record.state.occupies_slot();
        if occupied && (record.lease.as_ref() != Some(&fence.lease) || active != Some(fence)) {
            return Err(WorkerError::Conflict);
        }
        if !occupied && (record.lease.is_some() || active == Some(fence)) {
            return Err(WorkerError::Conflict);
        }
        let complete = audit["completion_record"]
            .as_bool()
            .ok_or(WorkerError::Invalid)?;
        let release = audit["host_release_record"]
            .as_bool()
            .ok_or(WorkerError::Invalid)?;
        let result = audit["result_authenticated"]
            .as_bool()
            .ok_or(WorkerError::Invalid)?;
        let repaired = audit["completion_repair"]
            .as_bool()
            .ok_or(WorkerError::Invalid)?;
        if complete {
            let (c, _): (Completed, _) =
                self.read(&id, "completed.json", "rustollama-worker-completed-v1")?;
            if c.generation > generation || record.state != State::Succeeded {
                return Err(WorkerError::Conflict);
            }
        }
        if repaired {
            let (r, _): (CompletionRepair, _) = self.read(
                &id,
                "completion-repair.json",
                "rustollama-worker-completion-repair-v1",
            )?;
            if r.observed_generation > generation
                || record.state != State::Succeeded
                || (r.observed_generation == generation && r.checkpoint_sha256 != hex(&hash(&raw)))
            {
                return Err(WorkerError::Conflict);
            }
        }
        let recovery_present = audit["recovery_intent"]
            .as_bool()
            .ok_or(WorkerError::Invalid)?;
        let recovery_status = if recovery_present {
            let (r, _): (RecoveryIntent, _) = self.read(
                &id,
                "recovery-intent.json",
                "rustollama-worker-recovery-intent-v1",
            )?;
            if generation < r.generation {
                return Err(WorkerError::Conflict);
            }
            if generation == r.generation {
                if r.checkpoint_sha256 != hex(&hash(raw)) || record.state != State::Unknown {
                    return Err(WorkerError::Conflict);
                }
                "intent_only_requires_review"
            } else {
                let target = match r.action {
                    RecoveryAction::Fail => State::Failed,
                    RecoveryAction::Cancel => State::Cancelled,
                    RecoveryAction::Quarantine => return Err(WorkerError::Conflict),
                };
                if record.state != target
                    || occupied
                    || (generation == r.next_generation
                        && r.next_checkpoint_sha256 != hex(&hash(raw)))
                {
                    return Err(WorkerError::Conflict);
                }
                "resolution_consistent"
            }
        } else {
            "none"
        };
        let disposition = match (record.state, complete || repaired, release, result) {
            (State::Succeeded, true, true, true) => "completed_consistent",
            (State::Succeeded, false, true, true) => "completion_marker_missing_review",
            (State::Unknown, _, _, _) => "quarantined_review",
            (State::Claimed | State::Running | State::CancelRequested, _, _, _) => {
                "retained_lease_review"
            }
            (State::Succeeded, _, _, _) => "success_without_complete_evidence_review",
            _ => "other_terminal_or_retry_review",
        };
        let mut files = std::collections::BTreeMap::new();
        let prefix = filename(&id, "");
        for item in fs::read_dir(&self.root)? {
            let item = item?;
            let name = item
                .file_name()
                .into_string()
                .map_err(|_| WorkerError::Invalid)?;
            if name.starts_with(&prefix) {
                let cap = if name == filename(&id, "result.sealed") {
                    (MAX_RESULT + 40) as u64
                } else {
                    MAX_RECORD
                };
                let data = messages::read_bytes(&item.path(), cap)?;
                files.insert(name, hex(&hash(&data)));
            }
        }
        let checkpoint_sha = hash(&raw);
        let review = hash(&bytes(&(
            "rustollama-worker-checkpoint-review-v1",
            intent_sha,
            generation,
            checkpoint_sha,
            record.state,
            disposition,
            &files,
            &audit,
        ))?);
        Ok(
            serde_json::json!({"review_sha256":hex(&review),"checkpoint_sha256":hex(&checkpoint_sha),
            "generation":generation,"state":record.state,"disposition":disposition,"journal":audit,
            "record_hashes":files,"recovery_status":recovery_status,"retained_lease":occupied,"restore_performed":false,
            "reconcile_authorized":false,"replay_authorized":false,"physical_release_proven":false}),
        )
    }
    pub(crate) async fn local_fence_id<S: CheckpointStore>(
        &self,
        mut store: S,
        scope: &Scope,
        fence: &Fence,
        worker_key: &[u8; 32],
    ) -> Result<String> {
        let raw = store
            .load()
            .await
            .map_err(DurableError::Store)?
            .ok_or(DurableError::Missing)?;
        self.checkpoint_review_bytes(scope, fence, worker_key, &raw)?;
        let (q, _) = decode(scope, &raw)?;
        let entry = q.jobs.get(&fence.lease.job).ok_or(WorkerError::Conflict)?;
        let binding =
            super::dispatch::job_binding(scope, &entry.job).map_err(|_| WorkerError::Denied)?;
        Ok(hex(&hash(&bytes(&(
            "rustollama-local-result-v1",
            &binding.sha256,
            &fence.lease,
            entry.job.revision,
        ))?)))
    }
    /// A strictly offline recovery path. Caller must hold the scheduler
    /// lock, obtain independent release evidence, and reject a live fence.
    /// A digest is an operator attestation, not a physical certificate.
    /// No success resolution, result deletion, retry, refund, or replay.
    pub async fn recover<S: CheckpointStore>(
        &self,
        mut store: S,
        scope: &Scope,
        fence: &Fence,
        worker_key: &[u8; 32],
        action: RecoveryAction,
        observation_sha: &str,
        independent: Option<&str>,
        expected: Option<&str>,
    ) -> Result<serde_json::Value> {
        if !valid_hex(observation_sha) || expected.is_some_and(|x| !valid_hex(x)) {
            return Err(WorkerError::Invalid);
        }
        let raw = store
            .load()
            .await
            .map_err(DurableError::Store)?
            .ok_or(DurableError::Missing)?;
        let report = self.checkpoint_review_bytes(scope, fence, worker_key, &raw)?;
        let (mut q, generation) = decode(scope, &raw)?;
        if q.shared.is_some()
            || q.jobs
                .values()
                .flat_map(|e| e.records.values())
                .filter(|r| r.state.occupies_slot())
                .count()
                != 1
            || fence.lease.worker != "local-controlled"
            || report["retained_lease"] != true
        {
            return Err(WorkerError::Denied);
        }
        let id = attempt_id(&self.scope, fence)?;
        let (intent, _): (Intent, _) =
            self.read(&id, "intent.json", "rustollama-worker-intent-v1")?;
        if intent.local_cap.is_none() {
            return Err(WorkerError::Denied);
        }
        let before = q
            .state(scope, &fence.lease.job, fence.lease.due_ms)
            .map_err(DurableError::Scheduler)?;
        let info = q
            .control_info(scope, &fence.lease.job)
            .map_err(DurableError::Scheduler)?;
        let operation = match action {
            RecoveryAction::Quarantine => {
                if independent.is_some()
                    || !matches!(
                        before,
                        State::Claimed | State::Running | State::CancelRequested
                    )
                    || report["journal"]["recovery_intent"] == true
                {
                    return Err(WorkerError::Denied);
                }
                q.worker_lost(scope, fence)
                    .map_err(DurableError::Scheduler)?;
                Operation::WorkerLost
            }
            RecoveryAction::Fail | RecoveryAction::Cancel => {
                if before != State::Unknown
                    || independent.is_none_or(|x| !valid_hex(x) || x == "0".repeat(64))
                    || report["journal"]["result_present"] != false
                    || report["journal"]["host_release_record"] != false
                    || report["journal"]["completion_record"] != false
                    || report["journal"]["completion_repair"] != false
                    || report["journal"]["recovery_intent"] == true
                {
                    return Err(WorkerError::Denied);
                }
                let outcome = if action == RecoveryAction::Fail {
                    Outcome::Failure
                } else {
                    Outcome::Cancelled
                };
                q.controlled_reconcile(scope, fence, outcome, true)
                    .map_err(DurableError::Scheduler)?;
                Operation::ControlledReconcile
            }
        };
        let after = q
            .control_info(scope, &fence.lease.job)
            .map_err(DurableError::Scheduler)?;
        if info.budget != after.budget
            || info.charged_tokens != after.charged_tokens
            || info.charged_runtime_ms != after.charged_runtime_ms
            || info.epoch != after.epoch
            || info.grants != after.grants
        {
            return Err(WorkerError::Conflict);
        }
        let next_generation = generation
            .checked_add(1)
            .ok_or(DurableError::GenerationExhausted)?;
        let next = encode(&q, next_generation)?;
        let old_sha = hex(&hash(&raw));
        let next_sha = hex(&hash(&next));
        let digest = hex(&hash(&bytes(&(
            "rustollama-controlled-recovery-v1",
            &report,
            action,
            observation_sha,
            independent,
            &next_sha,
        ))?));
        if let Some(expected) = expected {
            if expected != digest {
                return Err(WorkerError::Conflict);
            }
            // Record the exact human-reviewed terminal resolution before
            // CAS. An interrupted write/CAS is not retried automatically.
            if action != RecoveryAction::Quarantine {
                self.write(
                    &id,
                    "recovery-intent.json",
                    "rustollama-worker-recovery-intent-v1",
                    RecoveryIntent {
                        attempt: id,
                        action,
                        generation,
                        next_generation,
                        checkpoint_sha256: old_sha.clone(),
                        next_checkpoint_sha256: next_sha.clone(),
                        review_sha256: digest.clone(),
                        independent_evidence_sha256: independent.map(str::to_owned),
                        fence_observation_sha256: observation_sha.into(),
                    },
                )?;
            }
            store
                .commit(
                    Some(&raw),
                    &next,
                    CommitMetadata {
                        operation,
                        rejection: None,
                    },
                )
                .await
                .map_err(DurableError::Store)?;
        }
        Ok(
            serde_json::json!({"review_sha256":digest,"generation":generation,"next_generation":next_generation,
            "checkpoint_sha256":old_sha,"next_checkpoint_sha256":next_sha,"action":action,"before":before,
            "after":q.state(scope,&fence.lease.job,fence.lease.due_ms).map_err(DurableError::Scheduler)?,
            "charged_tokens":after.charged_tokens,"charged_runtime_ms":after.charged_runtime_ms,
            "independent_evidence_sha256":independent,"fence_observation_sha256":observation_sha,
            "applied":expected.is_some(),"replay_authorized":false,"physical_release_proven":false}),
        )
    }
    /// Repair only the missing post-CAS completion marker. Caller holds
    /// exclusive scheduler lock throughout; no checkpoint writes or release
    /// of retained fences, no inference from a result alone.
    pub async fn repair_completion<S: CheckpointStore>(
        &self,
        store: S,
        scope: &Scope,
        fence: &Fence,
        worker_key: &[u8; 32],
        expected: &str,
    ) -> Result<serde_json::Value> {
        if !valid_hex(expected) {
            return Err(WorkerError::Invalid);
        }
        let report = self
            .checkpoint_review(store, scope, fence, worker_key)
            .await?;
        if report["review_sha256"].as_str() != Some(expected)
            || report["disposition"].as_str() != Some("completion_marker_missing_review")
        {
            return Err(WorkerError::Conflict);
        }
        let generation = report["generation"].as_u64().ok_or(WorkerError::Invalid)?;
        let checkpoint = report["checkpoint_sha256"]
            .as_str()
            .ok_or(WorkerError::Invalid)?
            .to_owned();
        let id = attempt_id(&self.scope, fence)?;
        let (_, release_sha256): (Release, _) =
            self.read(&id, "release.json", "rustollama-worker-release-v1")?;
        self.write(
            &id,
            "completion-repair.json",
            "rustollama-worker-completion-repair-v1",
            CompletionRepair {
                attempt: id,
                release_sha256,
                observed_generation: generation,
                checkpoint_sha256: checkpoint,
                review_sha256: expected.into(),
            },
        )?;
        let audit = self.audit(scope, fence, worker_key)?;
        if audit["completion_repair"] != true {
            return Err(WorkerError::Conflict);
        }
        Ok(
            serde_json::json!({"repair_published":true,"observed_generation":generation,
            "original_completion_generation_known":false,"checkpoint_modified":false,
            "replay_authorized":false,"physical_release_proven":false,"journal":audit}),
        )
    }
    pub fn audit(
        &self,
        scope: &Scope,
        fence: &Fence,
        worker_key: &[u8; 32],
    ) -> Result<serde_json::Value> {
        if self.scope != ScopeWire::from(scope) {
            return Err(WorkerError::Denied);
        }
        let id = attempt_id(&self.scope, fence)?;
        let (intent, _): (Intent, _) =
            self.read(&id, "intent.json", "rustollama-worker-intent-v1")?;
        if intent.version != 1
            || intent.scope != self.scope
            || &intent.fence != fence
            || intent.ticket.attempt != id
            || intent.ticket.worker != fence.lease.worker
            || intent.ticket.session != fence.session
            || intent.worker_key_sha256 != hash(worker_key)
            || hash(worker_key) == hash(&self.key[..])
        {
            return Err(WorkerError::Denied);
        }
        let mut count = 0;
        let mut result = None;
        let mut tokens = 0;
        let mut last_ms = 0;
        for seq in 1..=MAX_EVENTS {
            let part = format!("event-{seq:03}.json");
            if !messages::present(&self.root.join(filename(&id, &part)))? {
                break;
            }
            let (event, _): (Accepted, _) =
                self.read(&id, &part, "rustollama-worker-accepted-v1")?;
            if event.attempt != id
                || event.observed_ms < last_ms
                || event.observed_ms >= intent.ticket.expires_ms
            {
                return Err(WorkerError::Conflict);
            }
            event.proof.verify(&intent.ticket, seq, worker_key)?;
            match event.proof.frame.event {
                WorkerEvent::Ready if seq == 1 => {}
                WorkerEvent::Heartbeat { tokens: n }
                    if seq > 1 && result.is_none() && n >= tokens && n <= intent.max_tokens =>
                {
                    tokens = n
                }
                WorkerEvent::LocalLiveness { reserved_cap }
                    if seq > 1
                        && result.is_none()
                        && reserved_cap > 0
                        && reserved_cap <= intent.max_tokens
                        && intent.local_cap == Some(reserved_cap) => {}
                WorkerEvent::Result {
                    tokens: n,
                    payload_sha256,
                } if seq > 1
                    && result.is_none()
                    && n >= tokens
                    && n <= intent.max_tokens
                    && intent.local_cap.is_none_or(|cap| n <= cap) =>
                {
                    tokens = n;
                    result = Some(payload_sha256);
                }
                _ => return Err(WorkerError::Conflict),
            }
            last_ms = event.observed_ms;
            count = seq;
        }
        // Reject gaps or extra events, including malformed names.
        let prefix = filename(&id, "event-");
        for e in fs::read_dir(&self.root)? {
            let n = e?
                .file_name()
                .into_string()
                .map_err(|_| WorkerError::Invalid)?;
            if let Some(s) = n.strip_prefix(&prefix) {
                let seq = s
                    .strip_suffix(".json")
                    .and_then(|v| v.parse::<u64>().ok())
                    .ok_or(WorkerError::Invalid)?;
                if seq == 0 || seq > count || s != format!("{seq:03}.json") {
                    return Err(WorkerError::Conflict);
                }
            }
        }
        let result_present = messages::present(&self.root.join(filename(&id, "result.sealed")))?;
        let release_present = messages::present(&self.root.join(filename(&id, "release.json")))?;
        let completed_present =
            messages::present(&self.root.join(filename(&id, "completed.json")))?;
        let repair_present =
            messages::present(&self.root.join(filename(&id, "completion-repair.json")))?;
        if completed_present && repair_present {
            return Err(WorkerError::Conflict);
        }
        let recovery_present =
            messages::present(&self.root.join(filename(&id, "recovery-intent.json")))?;
        if recovery_present {
            let (r, _): (RecoveryIntent, _) = self.read(
                &id,
                "recovery-intent.json",
                "rustollama-worker-recovery-intent-v1",
            )?;
            if r.attempt != id
                || r.action == RecoveryAction::Quarantine
                || r.generation < intent.generation
                || r.generation.checked_add(1) != Some(r.next_generation)
                || !valid_hex(&r.checkpoint_sha256)
                || !valid_hex(&r.next_checkpoint_sha256)
                || !valid_hex(&r.review_sha256)
                || !valid_hex(&r.fence_observation_sha256)
                || r.independent_evidence_sha256
                    .as_deref()
                    .is_none_or(|x| !valid_hex(x))
                || result_present
                || release_present
                || completed_present
                || repair_present
            {
                return Err(WorkerError::Conflict);
            }
        }
        let mut payload_authenticated = false;
        if let Some(expected) = result {
            let raw = messages::read_bytes(
                &self.root.join(filename(&id, "result.sealed")),
                (MAX_RESULT + 40) as u64,
            )?;
            self.verify_result(&id, expected, hash(&raw))?;
            payload_authenticated = true;
        }
        if release_present {
            let (r, rsha): (Release, _) =
                self.read(&id, "release.json", "rustollama-worker-release-v1")?;
            if r.attempt != id
                || result != Some(r.result_sha256)
                || r.tokens != tokens
                || r.host_evidence_sha256 == [0; 32]
            {
                return Err(WorkerError::Conflict);
            }
            self.verify_result(&id, r.result_sha256, r.ciphertext_sha256)?;
            if completed_present {
                let (c, _): (Completed, _) =
                    self.read(&id, "completed.json", "rustollama-worker-completed-v1")?;
                if c.attempt != id || c.release_sha256 != rsha || c.generation <= intent.generation
                {
                    return Err(WorkerError::Conflict);
                }
            }
            if repair_present {
                let (r, _): (CompletionRepair, _) = self.read(
                    &id,
                    "completion-repair.json",
                    "rustollama-worker-completion-repair-v1",
                )?;
                if r.attempt != id
                    || r.release_sha256 != rsha
                    || r.observed_generation <= intent.generation
                    || !valid_hex(&r.checkpoint_sha256)
                    || !valid_hex(&r.review_sha256)
                {
                    return Err(WorkerError::Conflict);
                }
            }
        } else if completed_present || repair_present {
            return Err(WorkerError::Conflict);
        }
        Ok(
            serde_json::json!({"attempt":hex(&id),"accepted_events":count,"worker_tags_verified":true,
            "result_present":result_present,"result_authenticated":payload_authenticated,"host_release_record":release_present,
            "completion_record":completed_present,"completion_repair":repair_present,"recovery_intent":recovery_present,"physical_release_proven":false,"scheduler_reconciled_by_audit":false,
            "resume_authorized":false}),
        )
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Claimed,
    Running,
    Result,
    Closed,
    Uncertain,
}
pub struct WorkerRun<'a> {
    journal: &'a WorkerJournal,
    intent: Intent,
    key: Zeroizing<[u8; 32]>,
    next: u64,
    stage: Stage,
    tokens: u64,
    last_ms: u64,
    result: Option<([u8; 32], [u8; 32])>,
    channel_issued: bool,
}
impl WorkerRun<'_> {
    pub fn ticket(&self) -> &WorkerTicket {
        &self.intent.ticket
    }
    /// Trusted same-process adapter, not an independent remote peer.
    pub(crate) fn local_proof(&self, event: WorkerEvent) -> Result<WorkerProof> {
        if self.intent.local_cap.is_none() {
            return Err(WorkerError::Denied);
        }
        WorkerProof::sign(&self.intent.ticket, self.next, event, &self.key)
    }
    /// Creates a host stream exactly once, while still Claimed. The
    /// endpoint cannot reopen or resume a stream with this run.
    pub fn host_channel<T>(
        &mut self,
        stream: T,
    ) -> Result<super::worker_transport::WorkerChannel<T>> {
        if self.stage != Stage::Claimed || self.channel_issued || self.intent.local_cap.is_some() {
            return Err(WorkerError::Denied);
        }
        self.channel_issued = true;
        Ok(super::worker_transport::WorkerChannel::host(
            stream,
            self.intent.ticket.clone(),
            self.intent.fence.lease.clone(),
            self.intent.job_sha256,
            Zeroizing::new(*self.key),
        ))
    }
    fn check(
        &self,
        scope: &Scope,
        clock: &ClockSample,
        proof: &WorkerProof,
        stage: Stage,
    ) -> Result<()> {
        if self.stage != stage
            || self.journal.scope != ScopeWire::from(scope)
            || clock.session != self.intent.fence.session
            || clock.wall_ms < self.last_ms
            || clock.wall_ms >= self.intent.ticket.expires_ms
        {
            return Err(WorkerError::Denied);
        }
        proof.verify(&self.intent.ticket, self.next, &self.key)
    }
    fn record(&mut self, proof: WorkerProof, now: u64) -> Result<()> {
        self.journal.write(
            &self.intent.ticket.attempt,
            &format!("event-{:03}.json", self.next),
            "rustollama-worker-accepted-v1",
            Accepted {
                attempt: self.intent.ticket.attempt,
                proof,
                observed_ms: now,
            },
        )?;
        self.next = self.next.checked_add(1).ok_or(WorkerError::Limit)?;
        self.last_ms = now;
        Ok(())
    }
    fn completion(&self, host_evidence: [u8; 32]) -> Result<(CompletionEvidence, Release)> {
        if self.stage != Stage::Result || host_evidence == [0; 32] {
            return Err(WorkerError::Denied);
        }
        let (result, ciphertext) = self.result.ok_or(WorkerError::Invalid)?;
        self.journal
            .verify_result(&self.intent.ticket.attempt, result, ciphertext)?;
        Ok((
            CompletionEvidence {
                result_sha256: result,
                cumulative_tokens: self.tokens,
                result_persisted: true,
                worker_released: true,
                release_evidence_sha256: Some(host_evidence),
            },
            Release {
                attempt: self.intent.ticket.attempt,
                result_sha256: result,
                ciphertext_sha256: ciphertext,
                tokens: self.tokens,
                host_evidence_sha256: host_evidence,
            },
        ))
    }
}
impl<S: CheckpointStore> DurableScheduler<S> {
    /// Creates a single durable intent for an already claimed fence. The
    /// trusted host must provision a fresh worker key on a secure channel.
    /// No resume constructor: after loss use broker_lost and recovery review.
    pub fn worker_begin<'a>(
        &self,
        scope: &Scope,
        f: &Fence,
        journal: &'a WorkerJournal,
        key: Zeroizing<[u8; 32]>,
        now: u64,
        expires_ms: u64,
    ) -> Result<WorkerRun<'a>> {
        self.worker_begin_inner(scope, f, journal, key, now, expires_ms, None)
    }
    pub(crate) fn worker_begin_local<'a>(
        &self,
        scope: &Scope,
        f: &Fence,
        journal: &'a WorkerJournal,
        key: Zeroizing<[u8; 32]>,
        now: u64,
        expires_ms: u64,
        cap: u64,
    ) -> Result<WorkerRun<'a>> {
        let job = self.broker_fenced_job(scope, f)?;
        if !matches!(job.target, crate::scheduler::Target::Local { .. })
            || job.cost.is_some()
            || cap == 0
            || cap > job.max_tokens
        {
            return Err(WorkerError::Denied);
        }
        self.worker_begin_inner(scope, f, journal, key, now, expires_ms, Some(cap))
    }
    fn worker_begin_inner<'a>(
        &self,
        scope: &Scope,
        f: &Fence,
        journal: &'a WorkerJournal,
        key: Zeroizing<[u8; 32]>,
        now: u64,
        expires_ms: u64,
        local_cap: Option<u64>,
    ) -> Result<WorkerRun<'a>> {
        let job = self.broker_fenced_job(scope, f)?;
        if journal.scope != ScopeWire::from(scope)
            || self.state(scope, &f.lease.job, f.lease.due_ms)? != State::Claimed
            || hash(&key[..]) == hash(&journal.key[..])
            || expires_ms <= now
            || expires_ms > job.expires_ms
        {
            return Err(WorkerError::Denied);
        }
        if local_cap.is_some() {
            journal.check_fresh_worker_key(&key)?;
        }
        let attempt = attempt_id(&journal.scope, f)?;
        let ticket = WorkerTicket {
            attempt,
            challenge: randomness()?,
            worker: f.lease.worker.clone(),
            session: f.session.clone(),
            expires_ms,
        };
        let intent = Intent {
            version: 1,
            scope: journal.scope.clone(),
            fence: f.clone(),
            ticket,
            job_sha256: hash(&bytes(&job)?),
            worker_key_sha256: hash(&key[..]),
            generation: self.generation()?,
            max_tokens: job.max_tokens,
            local_cap,
        };
        journal.write(
            &attempt,
            "intent.json",
            "rustollama-worker-intent-v1",
            &intent,
        )?;
        Ok(WorkerRun {
            journal,
            intent,
            key,
            next: 1,
            stage: Stage::Claimed,
            tokens: 0,
            last_ms: now,
            result: None,
            channel_issued: false,
        })
    }
    async fn worker_uncertain(&mut self, scope: &Scope, run: &mut WorkerRun<'_>) -> Result<()> {
        run.stage = Stage::Uncertain;
        if self.healthy().is_ok() {
            self.broker_lost(scope, &run.intent.fence).await?;
        }
        Ok(())
    }
    pub async fn worker_start(
        &mut self,
        scope: &Scope,
        run: &mut WorkerRun<'_>,
        proof: WorkerProof,
        clock: &ClockSample,
        e: LiveEvidence,
        messages: &MessageStore,
        policy: &Policy,
        approval: Option<Approval>,
    ) -> Result<ResolvedMessage> {
        self.broker_fenced_job(scope, &run.intent.fence)?;
        // Unauthenticated or replayed frames are rejected without changing
        // scheduler state; the host decides when to quarantine the peer.
        run.check(scope, clock, &proof, Stage::Claimed)?;
        if proof.frame.event != WorkerEvent::Ready {
            return Err(WorkerError::Conflict);
        }
        if let Err(err) = run.record(proof, clock.wall_ms) {
            self.worker_uncertain(scope, run).await?;
            return Err(err);
        }
        run.stage = Stage::Uncertain;
        let message = self
            .broker_start(
                scope,
                &run.intent.fence,
                clock,
                e,
                messages,
                policy,
                approval,
            )
            .await?;
        run.stage = Stage::Running;
        Ok(message)
    }
    pub async fn worker_heartbeat(
        &mut self,
        scope: &Scope,
        run: &mut WorkerRun<'_>,
        proof: WorkerProof,
        clock: &ClockSample,
        e: LiveEvidence,
        policy: &Policy,
        approval: Option<Approval>,
    ) -> Result<()> {
        self.broker_fenced_job(scope, &run.intent.fence)?;
        run.check(scope, clock, &proof, Stage::Running)?;
        let WorkerEvent::Heartbeat { tokens } = &proof.frame.event else {
            return Err(WorkerError::Conflict);
        };
        let tokens = *tokens;
        if tokens < run.tokens || tokens > run.intent.max_tokens {
            self.worker_uncertain(scope, run).await?;
            return Err(WorkerError::Denied);
        }
        if let Err(err) = run.record(proof, clock.wall_ms) {
            self.worker_uncertain(scope, run).await?;
            return Err(err);
        }
        run.stage = Stage::Uncertain;
        self.broker_heartbeat(
            scope,
            &run.intent.fence,
            clock,
            e,
            TokenUsage::Known(tokens),
            policy,
            approval,
        )
        .await?;
        run.tokens = tokens;
        run.stage = Stage::Running;
        Ok(())
    }
    pub(crate) fn worker_local_liveness_request(
        &self,
        scope: &Scope,
        run: &WorkerRun<'_>,
        clock: &ClockSample,
        e: LiveEvidence,
    ) -> Result<Request> {
        let cap = run.intent.local_cap.ok_or(WorkerError::Denied)?;
        let proof = run.local_proof(WorkerEvent::LocalLiveness { reserved_cap: cap })?;
        run.check(scope, clock, &proof, Stage::Running)?;
        Ok(self.local_liveness_request(scope, &run.intent.fence, clock, e, cap)?)
    }
    pub(crate) async fn worker_local_liveness(
        &mut self,
        scope: &Scope,
        run: &mut WorkerRun<'_>,
        clock: &ClockSample,
        e: LiveEvidence,
        policy: &Policy,
        approval: Option<Approval>,
    ) -> Result<()> {
        let cap = run.intent.local_cap.ok_or(WorkerError::Denied)?;
        let proof = run.local_proof(WorkerEvent::LocalLiveness { reserved_cap: cap })?;
        run.check(scope, clock, &proof, Stage::Running)?;
        if let Err(err) = run.record(proof, clock.wall_ms) {
            self.worker_uncertain(scope, run).await?;
            return Err(err);
        }
        run.stage = Stage::Uncertain;
        self.local_liveness(scope, &run.intent.fence, clock, e, cap, policy, approval)
            .await?;
        run.stage = Stage::Running;
        Ok(())
    }
    /// A frame binds payload hash and cumulative usage. Encrypt and
    /// authenticate persisted bytes before allowing completion review.
    pub async fn worker_result(
        &mut self,
        scope: &Scope,
        run: &mut WorkerRun<'_>,
        proof: WorkerProof,
        clock: &ClockSample,
        payload: Zeroizing<Vec<u8>>,
    ) -> Result<()> {
        self.broker_fenced_job(scope, &run.intent.fence)?;
        run.check(scope, clock, &proof, Stage::Running)?;
        let WorkerEvent::Result {
            tokens,
            payload_sha256,
        } = &proof.frame.event
        else {
            return Err(WorkerError::Conflict);
        };
        let (tokens, payload_sha256) = (*tokens, *payload_sha256);
        if self.state(
            scope,
            &run.intent.fence.lease.job,
            run.intent.fence.lease.due_ms,
        )? != State::Running
            || tokens < run.tokens
            || tokens > run.intent.max_tokens
            || run.intent.local_cap.is_some_and(|cap| tokens > cap)
            || hash(&payload) != payload_sha256
        {
            self.worker_uncertain(scope, run).await?;
            return Err(WorkerError::Denied);
        }
        let persisted = (|| {
            let ct =
                run.journal
                    .persist_result(&run.intent.ticket.attempt, &payload, payload_sha256)?;
            run.record(proof, clock.wall_ms)?;
            Ok(ct)
        })();
        let ct = match persisted {
            Ok(ct) => ct,
            Err(err) => {
                self.worker_uncertain(scope, run).await?;
                return Err(err);
            }
        };
        run.result = Some((payload_sha256, ct));
        run.tokens = tokens;
        run.stage = Stage::Result;
        Ok(())
    }
    /// Trusted host supplies the digest of independently verified release
    /// evidence. A worker frame can NEVER create this host receipt.
    pub fn worker_completion_request(
        &self,
        scope: &Scope,
        run: &WorkerRun<'_>,
        clock: &ClockSample,
        e: LiveEvidence,
        host_evidence: [u8; 32],
    ) -> Result<Request> {
        if run.journal.scope != ScopeWire::from(scope)
            || clock.wall_ms < run.last_ms
            || clock.wall_ms >= run.intent.ticket.expires_ms
        {
            return Err(WorkerError::Denied);
        }
        let (result, _) = run.completion(host_evidence)?;
        Ok(self.broker_completion_request(scope, &run.intent.fence, clock, e, &result)?)
    }
    /// Persist independent host release observation, reconcile through
    /// the broker, then append completion receipt. An interrupted write
    /// cannot grant another attempt; audit exposes incomplete evidence.
    pub async fn worker_complete(
        &mut self,
        scope: &Scope,
        run: &mut WorkerRun<'_>,
        clock: &ClockSample,
        e: LiveEvidence,
        host_evidence: [u8; 32],
        policy: &Policy,
        approval: Option<Approval>,
    ) -> Result<()> {
        self.worker_completion_request(scope, run, clock, e, host_evidence)?;
        let (result, release) = run.completion(host_evidence)?;
        let receipt = match run.journal.write(
            &run.intent.ticket.attempt,
            "release.json",
            "rustollama-worker-release-v1",
            release,
        ) {
            Ok(d) => d,
            Err(err) => {
                self.worker_uncertain(scope, run).await?;
                return Err(err);
            }
        };
        run.stage = Stage::Uncertain;
        self.broker_complete(
            scope,
            &run.intent.fence,
            clock,
            e,
            &result,
            policy,
            approval,
        )
        .await?;
        run.journal.write(
            &run.intent.ticket.attempt,
            "completed.json",
            "rustollama-worker-completed-v1",
            Completed {
                attempt: run.intent.ticket.attempt,
                release_sha256: receipt,
                generation: self.generation()?,
            },
        )?;
        run.stage = Stage::Closed;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_ticket_sequence_and_payload_are_authenticated() -> Result<()> {
        let ticket = WorkerTicket {
            attempt: [1; 32],
            challenge: [2; 32],
            worker: "worker".into(),
            session: "session".into(),
            expires_ms: 100,
        };
        let mut proof = WorkerProof::sign(&ticket, 1, WorkerEvent::Ready, &[3; 32])?;
        proof.verify(&ticket, 1, &[3; 32])?;
        assert!(proof.verify(&ticket, 2, &[3; 32]).is_err());
        assert!(proof.verify(&ticket, 1, &[4; 32]).is_err());
        let mut other = ticket.clone();
        other.challenge = [4; 32];
        assert!(proof.verify(&other, 1, &[3; 32]).is_err());
        proof.frame.event = WorkerEvent::Heartbeat { tokens: 1 };
        assert!(proof.verify(&ticket, 1, &[3; 32]).is_err());
        Ok(())
    }
}

#[cfg(all(test, feature = "scheduler-lab-sqlite"))]
mod recovery_tests {
    use super::*;
    use crate::scheduler::durable::sqlite::SqliteCheckpointStore;
    use crate::scheduler::{
        Context, Job, Missed, Occurrence, Target,
        control::{Budget, ClaimRequest, CostEvidence, Effect, GrantRef},
    };
    use ai_domain::{OwnerId, WorkspaceId};
    use sqlx::{Connection, SqliteConnection};
    #[tokio::test]
    async fn reviewed_local_recovery_preserves_charges_and_blocks_replay() {
        let s = Scope {
            owner: OwnerId::parse("owner").unwrap(),
            workspace: WorkspaceId::parse("ws").unwrap(),
            project: None,
            conversation: None,
        };
        let j = Job {
            id: "j".into(),
            revision: [1; 32],
            policy: [2; 32],
            prompt: [3; 32],
            target: Target::Local {
                model: "fixture".into(),
            },
            context: Context::Live,
            timezone: "UTC".into(),
            recurring: false,
            occurrences: vec![Occurrence {
                due_ms: 10,
                latest_start_ms: 20,
            }],
            missed: Missed::Skip,
            expires_ms: 100,
            max_tokens: 100,
            max_runtime_ms: 10,
            cost: None,
            max_attempts: 1,
            retry_delay_ms: 1,
            notify_local: false,
        };
        let d = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(d.path(), fs::Permissions::from_mode(0o700)).unwrap();
        }
        let journal = WorkerJournal::open(d.path(), &s, Zeroizing::new([8; 32]), true).unwrap();
        let mut conn = SqliteConnection::connect(":memory:").await.unwrap();
        let mut q = DurableScheduler::initialize(
            SqliteCheckpointStore::install(&mut conn).await.unwrap(),
            s.clone(),
            0,
            1,
        )
        .await
        .unwrap();
        q.register(&s, j.clone()).await.unwrap();
        q.enable_control(
            &s,
            &j.id,
            j.revision,
            Budget {
                total_tokens: 100,
                total_runtime_ms: 10,
            },
        )
        .await
        .unwrap();
        q.add_grant_ref(
            &s,
            &j.id,
            GrantRef {
                id: "g".into(),
                due_ms: 10,
                revision: j.revision,
                policy: j.policy,
                target: j.target.clone(),
                valid_from_ms: 0,
                valid_until_ms: 90,
            },
        )
        .await
        .unwrap();
        let f = q
            .controlled_claim(
                &s,
                ClaimRequest {
                    job: j.id.clone(),
                    due_ms: 10,
                    worker: "local-controlled".into(),
                    grant: "g".into(),
                    clock: ClockSample {
                        session: "host".into(),
                        monotonic_ms: 10,
                        wall_ms: 10,
                    },
                    evidence: LiveEvidence {
                        account_valid: true,
                        broker_valid: true,
                        cost: CostEvidence::LocalNoExtra,
                        effect: Effect::ModelOnly,
                        interactive_waiting: false,
                    },
                },
            )
            .await
            .unwrap();
        let run = q
            .worker_begin_local(&s, &f, &journal, Zeroizing::new([7; 32]), 10, 90, 100)
            .unwrap();
        drop(run);
        drop(q);
        let observation = "a".repeat(64);
        let evidence = "b".repeat(64);
        let r = journal
            .recover(
                SqliteCheckpointStore::open(&mut conn).await.unwrap(),
                &s,
                &f,
                &[7; 32],
                RecoveryAction::Quarantine,
                &observation,
                None,
                None,
            )
            .await
            .unwrap();
        assert_eq!(r["after"], "Unknown");
        journal
            .recover(
                SqliteCheckpointStore::open(&mut conn).await.unwrap(),
                &s,
                &f,
                &[7; 32],
                RecoveryAction::Quarantine,
                &observation,
                None,
                r["review_sha256"].as_str(),
            )
            .await
            .unwrap();
        assert!(
            journal
                .recover(
                    SqliteCheckpointStore::open(&mut conn).await.unwrap(),
                    &s,
                    &f,
                    &[7; 32],
                    RecoveryAction::Fail,
                    &observation,
                    None,
                    None
                )
                .await
                .is_err()
        );
        let r = journal
            .recover(
                SqliteCheckpointStore::open(&mut conn).await.unwrap(),
                &s,
                &f,
                &[7; 32],
                RecoveryAction::Fail,
                &observation,
                Some(&evidence),
                None,
            )
            .await
            .unwrap();
        assert!(
            journal
                .recover(
                    SqliteCheckpointStore::open(&mut conn).await.unwrap(),
                    &s,
                    &f,
                    &[7; 32],
                    RecoveryAction::Fail,
                    &observation,
                    Some(&evidence),
                    Some(&"0".repeat(64))
                )
                .await
                .is_err()
        );
        journal
            .recover(
                SqliteCheckpointStore::open(&mut conn).await.unwrap(),
                &s,
                &f,
                &[7; 32],
                RecoveryAction::Fail,
                &observation,
                Some(&evidence),
                r["review_sha256"].as_str(),
            )
            .await
            .unwrap();
        let report = journal
            .checkpoint_review(
                SqliteCheckpointStore::open(&mut conn).await.unwrap(),
                &s,
                &f,
                &[7; 32],
            )
            .await
            .unwrap();
        assert_eq!(report["state"], "Failed");
        assert_eq!(report["recovery_status"], "resolution_consistent");
        assert_eq!(r["charged_tokens"], 100);
        assert_eq!(r["charged_runtime_ms"], 10);
        assert_eq!(report["replay_authorized"], false);
    }
}
