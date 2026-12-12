//! Deterministic, byte-exact laboratory quality policy. The approved
//! corpus commits to a bounded set of expected output hashes for one
//! reviewed model/workload. No LLM judge, fuzzy match or semantic claim.
use super::*;
use super::endpoint::InferenceEvidence;
use crate::{distributed::{RunReceipt, Phase}, rpc_supervisor::Quality};

pub(super) const RECORD: &str = "f24-local-quality.json";
pub(super) const COMPLETION: &str = "f24-local-quality-completion.json";
const MAX_ANSWERS: usize = 32;
const MAX_OUTPUT: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Review {
    version: u16,
    model: [u8; 32],
    work: [u8; 32],
    outputs: Vec<[u8; 32]>,
}
impl Review {
    /// Hashes must come from the approved reference corpus, not the
    /// candidate's generated answer. Canonical sorted unique set.
    pub fn new(model: [u8; 32], work: [u8; 32], mut outputs: Vec<[u8; 32]>)
        -> Result<Self, Error> {
        if outputs.len() > MAX_ANSWERS { return Err(Error::Limit); }
        outputs.sort_unstable();
        let r = Self { version: 1, model, work, outputs };
        if !r.valid() { return Err(Error::Invalid); }
        Ok(r)
    }
    fn valid(&self) -> bool {
        self.version == 1 && self.model != [0; 32] && self.work != [0; 32]
            && !self.outputs.is_empty() && self.outputs.len() <= MAX_ANSWERS
            && self.outputs.iter().all(|d| *d != [0; 32])
            && self.outputs.windows(2).all(|w| w[0] < w[1])
    }
    pub fn digest(&self) -> Result<[u8; 32], Error> {
        if !self.valid() { return Err(Error::Invalid); }
        hash(&("f24-exact-output-corpus-v1", self))
    }
    pub fn matches(&self, manifest: Manifest, step: Step, policy: [u8; 32]) -> bool {
        self.model == manifest.key.model && self.work == step.work
            && self.digest().is_ok_and(|d| d == manifest.quality_corpus && d == policy)
    }
    fn accepted_output(&self, output: &str) -> Option<[u8; 32]> {
        if output.is_empty() || output.len() > MAX_OUTPUT { return None; }
        let digest: [u8; 32] = Sha256::digest(output.as_bytes()).into();
        self.outputs.binary_search(&digest).ok().map(|_| digest)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u16,
    plan: [u8; 32],
    review: Review,
    execution: [u8; 32],
    reservation: [u8; 32],
    output: [u8; 32],
    endpoint: [u8; 32],
    process: [u8; 32],
    observed_at: u64,
    elapsed_micros: u64,
    prompt_tokens: u64,
    generated_tokens: u64,
}
impl Record {
    fn valid(&self, plan: &Plan) -> Result<bool, Error> {
        let c = &plan.bound.custody.correlation;
        Ok(self.version == 1 && self.plan == hash(plan)?
            && self.review.matches(c.manifest, c.step, c.manifest.quality_corpus)
            && self.execution == c.execution && self.reservation == c.reservation
            && self.review.outputs.binary_search(&self.output).is_ok()
            && self.endpoint != [0; 32] && self.process != [0; 32]
            && self.observed_at > 0 && self.observed_at < c.deadline
            && self.observed_at < plan.bound.custody.participant.expires_at
            && self.elapsed_micros > 0 && self.prompt_tokens > 0
            && (1..=8192).contains(&self.generated_tokens))
    }
}
pub(super) fn check_records(dir: &Path, plan: &Plan, entered: bool) -> Result<(), Error> {
    if let Some(q) = &plan.quality {
        let c = &plan.bound.custody.correlation;
        if plan.model.is_none() || !q.matches(c.manifest, c.step, c.manifest.quality_corpus) {
            return Err(Error::Invalid);
        }
    }
    let record = read::<Record>(dir, RECORD)?;
    if let Some(r) = &record {
        if !entered || !r.valid(plan)? || plan.quality.as_ref() != Some(&r.review) {
            return Err(Error::Invalid);
        }
    }
    if let Some(completion) = read::<Completion>(dir, COMPLETION)? {
        if !completion.valid(plan, record.as_ref().ok_or(Error::Invalid)?)? {
            return Err(Error::Invalid);
        }
    }
    Ok(())
}

/// Only produced after the observed output passes the reviewed policy and
/// the record is durable. Digest is the record's canonical hash, not a
/// caller-supplied quality label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accepted {
    policy: [u8; 32],
    evidence: [u8; 32],
    execution: [u8; 32],
    reservation: [u8; 32],
    work: [u8; 32],
    generated_tokens: u64,
}
impl Accepted {
    pub fn quality(&self) -> Quality {
        Quality { policy: self.policy, evidence: self.evidence, accepted: true }
    }
    pub fn matches_completion(&self, b: crate::f24_receipts::joint::Binding,
        receipt: &RunReceipt, quality: Quality) -> bool {
        b.ticket.execution == self.execution && b.ticket.reservation == self.reservation
            && b.ticket.step.work == self.work && receipt.id == b.run.job
            && receipt.workload.configuration == self.work && quality == self.quality()
            && receipt.phases.iter().filter(|p| p.phase == Phase::Decode).count() == 1
            && receipt.phases.iter().any(|p| p.phase == Phase::Decode && p.tokens == self.generated_tokens)
    }
}

impl Launcher {
    /// Evaluate the actual complete HTTP output once; store only hashes
    /// and counters, not the prompt, output or API key. The outer authority
    /// must still independently approve placement, timings and cleanup.
    pub(crate) fn accept_quality(&self, review: &Review, proof: &InferenceEvidence, output: &str)
        -> Result<Accepted, Error> {
        let launch = load(&self.dir, &self.bound)?;
        let c = &launch.plan.bound.custody.correlation;
        if !launch.entered || launch.stopped || read::<Record>(&self.dir, RECORD)?.is_some()
            || launch.plan.quality.as_ref() != Some(review)
            || !review.matches(c.manifest, c.step, c.manifest.quality_corpus)
            || proof.before().participant() != self.participant()
            || proof.after().participant() != self.participant()
            || !proof.after().follows(&proof.before()) {
            return Err(Error::Invalid);
        }
        let output = review.accepted_output(output).ok_or(Error::Unresolved)?;
        let measurement = proof.measurement();
        let (prompt_tokens, generated_tokens) = measurement.complete_usage().ok_or(Error::Invalid)?;
        let record = Record { version: 1, plan: hash(&launch.plan)?, review: review.clone(),
            execution: c.execution, reservation: c.reservation, output,
            endpoint: proof.endpoint_evidence(), process: proof.after().process_evidence(),
            observed_at: proof.after().observed_at(), elapsed_micros: measurement.elapsed_micros,
            prompt_tokens, generated_tokens };
        if !record.valid(&launch.plan)? { return Err(Error::Invalid); }
        write(&self.dir, RECORD, &record)?;
        Ok(Accepted { policy: review.digest()?, evidence: hash(&record)?,
            execution: c.execution, reservation: c.reservation, work: c.step.work, generated_tokens })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Completion {
    version: u16,
    plan: [u8; 32],
    quality: [u8; 32],
    trace: [u8; 32],
    placement: [u8; 32],
}
impl Completion {
    fn valid(&self, plan: &Plan, record: &Record) -> Result<bool, Error> {
        Ok(self.version == 1 && self.plan == hash(plan)? && self.quality == hash(record)?
            && self.trace != [0; 32] && self.placement != [0; 32])
    }
}

/// Journal calls this before committing a Completed transition. Keep the
/// exact mapping to the durable quality artifact even after a crash. A
/// sidecar alone is never evidence of journal completion or cleanup.
pub(in crate::rpc_store::f24::linux_cgroup) fn bind_completion(
    dir: &Path, bound: &Bound, receipt: &RunReceipt, quality: Quality,
) -> Result<(), Error> {
    let s = load(dir, bound)?;
    if s.plan.quality.is_none() { return Ok(()); } // legacy lab attempt
    let r = read::<Record>(dir, RECORD)?.ok_or(Error::Unresolved)?;
    let c = &bound.custody.correlation;
    if s.stopped || receipt.id != c.id.job || receipt.workload.model != c.manifest.key.model
        || receipt.workload.configuration != c.step.work
        || quality.policy != r.review.digest()? || !quality.accepted
        || quality.evidence != hash(&r)?
        || receipt.phases.iter().filter(|p| p.phase == Phase::Decode).count() != 1
        || !receipt.phases.iter().any(|p| p.phase == Phase::Decode && p.tokens == r.generated_tokens)
    { return Err(Error::Invalid); }
    let completion = Completion { version: 1, plan: hash(&s.plan)?, quality: quality.evidence,
        trace: receipt.evidence, placement: receipt.placement.evidence };
    if !completion.valid(&s.plan, &r)? { return Err(Error::Invalid); }
    match read::<Completion>(dir, COMPLETION)? {
        Some(old) if old == completion => {
            File::open(dir.join(COMPLETION))?.sync_all()?;
            File::open(dir)?.sync_all()?;
            Ok(())
        }
        Some(_) => Err(Error::Invalid),
        None => write(dir, COMPLETION, &completion),
    }
}

/// Immutable quality artifact for explicit export by an authorized host.
/// No output/prompt/key bytes. Digest is the SHA-256 of canonical JSON bytes.
pub struct Artifact {
    bytes: Vec<u8>,
    digest: [u8; 32],
    trace: [u8; 32],
    placement: [u8; 32],
    committed_tokens: u64,
    observed_at: u64,
}
impl Artifact {
    pub fn bytes(&self) -> &[u8] { &self.bytes }
    pub fn digest(&self) -> [u8; 32] { self.digest }
    pub fn trace(&self) -> [u8; 32] { self.trace }
    pub fn placement(&self) -> [u8; 32] { self.placement }
    pub fn committed_tokens(&self) -> u64 { self.committed_tokens }
    pub fn observed_at(&self) -> u64 { self.observed_at }
}

pub(in crate::rpc_store::f24::linux_cgroup) fn terminal_artifact(
    dir: &Path, bound: &Bound, view: &crate::rpc_supervisor::View,
) -> Result<Option<Artifact>, Error> {
    let s = load(dir, bound)?;
    if s.plan.quality.is_none() { return Ok(None); }
    if view.id != bound.custody.correlation.id || view.phase != crate::rpc_supervisor::Phase::Terminal
        || view.end != Some(crate::rpc_supervisor::End::Completed) {
        return Err(Error::Unresolved);
    }
    let record = read::<Record>(dir, RECORD)?.ok_or(Error::Unresolved)?;
    let completion = read::<Completion>(dir, COMPLETION)?.ok_or(Error::Unresolved)?;
    if !completion.valid(&s.plan, &record)?
        || view.completion_evidence != Some(completion.trace)
        || view.placement_evidence != Some(completion.placement) {
        return Err(Error::Invalid);
    }
    let bytes = serde_json::to_vec(&record).map_err(|_| Error::Invalid)?;
    if bytes.len() > MAX_MARKER_BYTES { return Err(Error::Limit); }
    Ok(Some(Artifact { bytes, digest: completion.quality, trace: completion.trace,
        placement: completion.placement, committed_tokens: record.generated_tokens,
        observed_at: record.observed_at }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_output_policy_is_canonical_and_rejects_mismatch() -> Result<(), String> {
        let a: [u8; 32] = Sha256::digest(b"answer").into();
        let b: [u8; 32] = Sha256::digest(b"alternative").into();
        let r = Review::new([1;32], [2;32], vec![a,b]).map_err(|e|format!("{e:?}"))?;
        let reversed = Review::new([1;32], [2;32], vec![b,a]).map_err(|e|format!("{e:?}"))?;
        assert_eq!(r, reversed);
        assert_eq!(r.accepted_output("answer"), Some(a));
        assert_eq!(r.accepted_output("answer\n"), None);
        assert_eq!(r.accepted_output("Answer"), None);
        assert!(Review::new([1;32], [2;32], vec![a,a]).is_err());
        assert!(Review::new([1;32], [2;32], vec![]).is_err());
        assert!(Review::new([0;32], [2;32], vec![a]).is_err());
        Ok(())
    }
}
