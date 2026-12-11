//! F22 offline contracts. Observations must come from a future trusted collector.
//! No device discovery, driver loading, cache I/O, dispatch or authorization.

use sha2::{Digest as Hash, Sha256};

pub type Digest = [u8; 32];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Cpu,
    LlamaVulkan,
    LlamaSycl,
    OpenVinoGenAi,
    OpenVinoGguf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Device {
    Cpu,
    IntelArc,
    IntelNpu,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Gguf,
    OpenVinoIr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Task {
    Generation,
    Embedding,
    Reranking,
    Classification,
    ToolSelection,
    Subagent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InvalidKey,
    UnsupportedRoute,
    KeyMismatch,
    Undetected,
    Stale,
    Unsupported,
    Unverified,
    DeviceMismatch,
    Failed,
    Quality,
    Cleanup,
    FallbackNotAllowed,
    Incomparable,
    MissingMemory,
    InsufficientMemory,
    SharedResourceBusy,
}

/// IDs and digests are opaque, not authenticated. `configuration` binds task-specific
/// parameters (including tokenizer, context, quantization and conversion as applicable).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    pub node: u64,
    pub device_id: Digest,
    pub device: Device,
    pub backend: Backend,
    pub format: Format,
    pub model: Digest,
    pub runtime: Digest,
    pub driver: Digest,
    pub configuration: Digest,
    pub task: Task,
}

impl Key {
    pub fn validate(self) -> Result<(), Error> {
        if self.node == 0
            || [
                self.device_id,
                self.model,
                self.runtime,
                self.driver,
                self.configuration,
            ]
            .iter()
            .any(|d| *d == [0; 32])
        {
            return Err(Error::InvalidKey);
        }
        // This is the scope of the lab, NOT a support table. Each candidate also
        // needs exact positive evidence; no generic NPU/GGUF or SYCL claim.
        let in_scope = match self.backend {
            Backend::Cpu => self.device == Device::Cpu && self.format == Format::Gguf,
            Backend::LlamaVulkan | Backend::LlamaSycl => {
                self.device == Device::IntelArc && self.format == Format::Gguf
            }
            Backend::OpenVinoGenAi => self.format == Format::OpenVinoIr,
            Backend::OpenVinoGguf => self.format == Format::Gguf,
        };
        if !in_scope {
            return Err(Error::UnsupportedRoute);
        }
        Ok(())
    }

    /// Stable, domain-separated full identity; no Rust enum layout or Debug
    /// strings. This is not a signature or an authorization credential.
    pub fn digest(self) -> Result<Digest, Error> {
        self.validate()?;
        let mut hash = Sha256::new();
        hash.update(b"rustollama:accelerator-key:v1\0");
        hash.update(self.node.to_be_bytes());
        hash.update([
            match self.device {
                Device::Cpu => 1,
                Device::IntelArc => 2,
                Device::IntelNpu => 3,
            },
            match self.backend {
                Backend::Cpu => 1,
                Backend::LlamaVulkan => 2,
                Backend::LlamaSycl => 3,
                Backend::OpenVinoGenAi => 4,
                Backend::OpenVinoGguf => 5,
            },
            match self.format {
                Format::Gguf => 1,
                Format::OpenVinoIr => 2,
            },
            match self.task {
                Task::Generation => 1,
                Task::Embedding => 2,
                Task::Reranking => 3,
                Task::Classification => 4,
                Task::ToolSelection => 5,
                Task::Subagent => 6,
            },
        ]);
        for value in [
            self.device_id,
            self.model,
            self.runtime,
            self.driver,
            self.configuration,
        ] {
            hash.update(value);
        }
        Ok(hash.finalize().into())
    }

    fn same_work(self, other: Self) -> bool {
        self.node == other.node
            && self.model == other.model
            && self.format == other.format
            && self.configuration == other.configuration
            && self.task == other.task
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Support {
    Unknown,
    Rejected,
    Verified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Observation {
    pub key: Key,
    pub detected: bool,
    pub support: Support,
    pub observed_at: u64,
    pub evidence: Digest,
}

fn fresh(at: u64, now: u64, max_age: u64) -> bool {
    max_age != 0 && at != 0 && now.checked_sub(at).is_some_and(|age| age <= max_age)
}

/// A host-reviewed compatibility result for the full model/task key, separate
/// from enumeration or a synthetic graph. The host authenticates the evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskReview {
    pub key: Key,
    pub inventory_evidence: Digest,
    pub task_evidence: Digest,
    pub observed_at: u64,
    pub support: Support,
}

pub fn reviewed_task(
    detection: Observation,
    review: TaskReview,
    now: u64,
    max_age: u64,
) -> Result<Observation, Error> {
    let identity = detection.key.digest()?;
    if detection.key != review.key {
        return Err(Error::KeyMismatch);
    }
    if detection.support != Support::Unknown
        || !detection.detected
        || detection.evidence == [0; 32]
        || review.inventory_evidence != detection.evidence
        || review.task_evidence == [0; 32]
        || review.support == Support::Unknown
    {
        return Err(Error::Unverified);
    }
    if review.observed_at < detection.observed_at
        || !fresh(detection.observed_at, now, max_age)
        || !fresh(review.observed_at, now, max_age)
    {
        return Err(Error::Stale);
    }
    let mut hash = Sha256::new();
    hash.update(b"rustollama:accelerator-task-review:v1\0");
    hash.update(identity);
    hash.update(detection.evidence);
    hash.update(review.task_evidence);
    hash.update(detection.observed_at.to_be_bytes());
    hash.update(review.observed_at.to_be_bytes());
    hash.update([match review.support {
        Support::Verified => 1,
        Support::Rejected => 2,
        Support::Unknown => return Err(Error::Unverified),
    }]);
    // The oldest observation determines expiry, not the most recent review.
    Ok(Observation {
        support: review.support,
        evidence: hash.finalize().into(),
        ..detection
    })
}

/// Eligibility for a lab candidate only, never permission to start a runtime.
pub fn eligible(key: Key, observation: Observation, now: u64, max_age: u64) -> Result<(), Error> {
    key.validate()?;
    if key != observation.key {
        return Err(Error::KeyMismatch);
    }
    if !observation.detected {
        return Err(Error::Undetected);
    }
    if !fresh(observation.observed_at, now, max_age) {
        return Err(Error::Stale);
    }
    match observation.support {
        Support::Unknown => return Err(Error::Unverified),
        Support::Rejected => return Err(Error::Unsupported),
        Support::Verified => {}
    }
    if observation.evidence == [0; 32] {
        return Err(Error::Unverified);
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Completed,
    Timeout,
    Cancelled,
    RuntimeFailure,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheState {
    Cold,
    Warm,
}

/// Host-reported quality decision and its policy/evidence references.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Quality {
    pub policy: Digest,
    pub evidence: Digest,
    pub accepted: bool,
}

/// A host-reported measurement. `effective` must be the *actual* device and
/// backend, not the requested device. Multi-device placement is outside scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Receipt {
    pub requested: Key,
    pub effective: Option<Key>,
    pub workload: Digest,
    pub quality: Option<Quality>,
    pub outcome: Outcome,
    pub cleanup_confirmed: bool,
    pub observed_at: u64,
    pub elapsed_ns: u64,
    pub cache: CacheState,
    pub shared_peak_bytes: Option<u64>,
}

pub fn completed(receipt: Receipt, now: u64, max_age: u64) -> Result<(), Error> {
    receipt.requested.validate()?;
    if receipt.outcome != Outcome::Completed {
        return Err(Error::Failed);
    }
    if receipt.effective != Some(receipt.requested) {
        return Err(Error::DeviceMismatch);
    }
    if !fresh(receipt.observed_at, now, max_age) {
        return Err(Error::Stale);
    }
    if receipt.elapsed_ns == 0 || receipt.workload == [0; 32] {
        return Err(Error::Unverified);
    }
    if receipt
        .quality
        .is_none_or(|q| !q.accepted || q.policy == [0; 32] || q.evidence == [0; 32])
    {
        return Err(Error::Quality);
    }
    if !receipt.cleanup_confirmed {
        return Err(Error::Cleanup);
    }
    Ok(())
}

pub(crate) fn validate_fallback(primary: Key, target: Key) -> Result<(), Error> {
    primary.validate()?;
    target.validate()?;
    if target == primary
        || !primary.same_work(target)
        || !matches!(target.device, Device::Cpu | Device::IntelArc)
    {
        return Err(Error::FallbackNotAllowed);
    }
    Ok(())
}

/// Exact, explicitly approved alternate candidate, after a failed attempt.
/// No fallback after cancellation or success, no model/task/config change, no
/// cross-node transfer, and no retry before physical cleanup is confirmed.
pub fn fallback(
    failed: Receipt,
    approved: Option<Key>,
    alternative: Observation,
    now: u64,
    max_age: u64,
) -> Result<Key, Error> {
    failed.requested.validate()?;
    if !matches!(failed.outcome, Outcome::Timeout | Outcome::RuntimeFailure) {
        return Err(Error::FallbackNotAllowed);
    }
    if !failed.cleanup_confirmed {
        return Err(Error::Cleanup);
    }
    if !fresh(failed.observed_at, now, max_age) {
        return Err(Error::Stale);
    }
    let target = approved.ok_or(Error::FallbackNotAllowed)?;
    validate_fallback(failed.requested, target)?;
    eligible(target, alternative, now, max_age)?;
    Ok(target)
}

/// Compare like-for-like raw durations, not a performance recommendation.
/// Cross-format conversions need a separate equivalence protocol (not defined).
pub fn comparable(a: Receipt, b: Receipt, now: u64, max_age: u64) -> Result<(u64, u64), Error> {
    completed(a, now, max_age)?;
    completed(b, now, max_age)?;
    if !a.requested.same_work(b.requested)
        || a.workload != b.workload
        || a.cache != b.cache
        || a.requested == b.requested
        || a.quality.map(|q| q.policy) != b.quality.map(|q| q.policy)
    {
        return Err(Error::Incomparable);
    }
    Ok((a.elapsed_ns, b.elapsed_ns))
}

/// Compilation cache identity only; no cache is opened or trusted by this module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompileCacheKey {
    pub target: Key,
    pub compiler: Digest,
    pub options: Digest,
}

pub fn cache_matches(request: CompileCacheKey, stored: CompileCacheKey) -> bool {
    request.target.validate().is_ok()
        && matches!(
            request.target.backend,
            Backend::OpenVinoGenAi | Backend::OpenVinoGguf
        )
        && request.compiler != [0; 32]
        && request.options != [0; 32]
        && request == stored
}

/// Shared host RAM (not a sum of CPU/iGPU/NPU capacity). No parallel work in
/// this lab: the caller must use a single physical pool and serialize while
/// concurrency evidence and the unified F21 admission gate are unavailable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SharedBudget {
    pub budget_bytes: u64,
    pub reserve_bytes: u64,
    pub margin_bytes: u64,
    pub active: bool,
}

pub fn serial_memory_check(budget: SharedBudget, measured_peak: Option<u64>) -> Result<(), Error> {
    if budget.active {
        return Err(Error::SharedResourceBusy);
    }
    let peak = measured_peak
        .filter(|p| *p != 0)
        .ok_or(Error::MissingMemory)?;
    let free = budget
        .budget_bytes
        .checked_sub(budget.reserve_bytes)
        .and_then(|v| v.checked_sub(budget.margin_bytes))
        .ok_or(Error::InsufficientMemory)?;
    if peak > free {
        return Err(Error::InsufficientMemory);
    }
    Ok(())
}
