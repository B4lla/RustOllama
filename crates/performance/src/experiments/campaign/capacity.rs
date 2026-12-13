//! Capacity is not acceleration. A local configuration that cannot fit is not
//! assigned a fabricated latency, throughput or energy measurement.
use super::*;
use std::collections::BTreeMap;

pub const MAX_DOMAINS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Limit {
    pub domain: Digest,
    pub bytes: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalShortfall {
    pub scenario: Digest,
    pub variant: Digest,
    pub domain: Digest,
    pub required_bytes: u64,
    pub safely_available_bytes: u64,
    pub evidence: Digest,
    pub observed_at: u64,
}
/// Independent reference execution of the same model/quant/corpus (may be on
/// other hardware). The host verifies provenance and comparison methodology.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QualityReference {
    pub scenario: Digest,
    pub model: Digest,
    pub quantization: Digest,
    pub corpus: Digest,
    pub evidence: Digest,
    pub observed_at: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub repeats: usize,
    pub max_age: u64,
    pub max_elapsed_micros: u64,
    pub max_ttft_p95_micros: u64,
    pub max_wire_bytes_per_token: u64,
    /// Optional only with explicit policy; missing measurements remain unknown.
    pub max_energy_millijoules_per_run: Option<u64>,
    pub require_kv_transfer_gain: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub sample: Sample,
    pub peaks: Vec<Limit>,
    pub ttft_p95_micros: u64,
    pub energy_millijoules: Option<u64>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Report {
    pub repeats: usize,
    pub missing_local_bytes: u64,
    pub committed_tokens: u64,
    pub total_wire_bytes: u64,
    pub median_elapsed_micros: u64,
    pub worst_elapsed_micros: u64,
    pub worst_reported_ttft_p95_micros: u64,
    pub total_energy_millijoules: Option<u64>,
}
#[derive(Debug, PartialEq, Eq)]
pub struct Eligible {
    pub(super) manifest: Manifest,
    pub(super) support: Capability,
    pub(super) evidence: Digest,
    pub(super) assessed_at: u64,
    pub(super) valid_until: u64,
    pub(super) report: Report,
}
impl Eligible {
    pub fn report(&self) -> Report {
        self.report
    }
    pub fn manifest(&self) -> Manifest {
        self.manifest
    }
    pub fn valid_until(&self) -> u64 {
        self.valid_until
    }
}
fn check_domains(limits: &BTreeMap<Digest, u64>, peaks: &[Limit]) -> Result<(), Error> {
    if peaks.len() != limits.len() {
        return Err(Error::WorkMismatch);
    }
    let mut seen = BTreeSet::new();
    for p in peaks {
        if !seen.insert(p.domain) {
            return Err(Error::DuplicateEvidence);
        }
        let max = limits.get(&p.domain).ok_or(Error::Drift)?;
        if p.bytes > *max {
            return Err(Error::BudgetExceeded);
        }
    }
    Ok(())
}
/// A capacity-only review may be eligible even if speed cannot be compared.
/// Does not authorize a run, reserve memory, authenticate traces or activate.
#[allow(clippy::too_many_arguments)]
pub fn assess(
    manifest: Manifest,
    support: Capability,
    shortfall: LocalShortfall,
    quality: QualityReference,
    candidate: Experiment,
    limits: Limits,
    domains: &[Limit],
    warmup: Digest,
    soak: Soak,
    soak_peaks: &[Limit],
    runs: &[Run],
    evidence: Digest,
    now: u64,
) -> Result<Eligible, Error> {
    if !manifest.valid()
        || manifest.goal != Goal::Capacity
        || !(MIN_REPEATS..=MAX_REPEATS).contains(&limits.repeats)
        || runs.len() != limits.repeats
        || limits.max_age == 0
        || limits.max_elapsed_micros == 0
        || limits.max_ttft_p95_micros == 0
        || limits.max_energy_millijoules_per_run == Some(0)
        || domains.is_empty()
        || domains.len() > MAX_DOMAINS
    {
        return Err(Error::Invalid);
    }
    capability(manifest.key, support, now, limits.max_age)?;
    let m = candidate.candidate;
    let t = m.trial;
    if shortfall.scenario != manifest.scenario
        || shortfall.variant != manifest.baseline_variant
        || quality.scenario != manifest.scenario
        || quality.model != manifest.key.model
        || quality.quantization != manifest.key.quantization
        || quality.corpus != manifest.quality_corpus
        || t.scenario != manifest.scenario
        || t.variant != manifest.key.variant
        || candidate.support_evidence != support.physical
        || Kind::from(candidate.strategy) != manifest.key.kind
        || soak.key != manifest.key
        || soak.scenario != manifest.scenario
    {
        return Err(Error::Drift);
    }
    if !present(shortfall.domain) || shortfall.required_bytes <= shortfall.safely_available_bytes {
        return Err(Error::CapacityNeedsSeparateBaseline);
    }
    match (candidate.runtime_supported, candidate.model_compatible) {
        (Some(false), _) | (_, Some(false)) => return Err(Error::Unsupported),
        (Some(true), Some(true)) => (),
        _ => return Err(Error::MissingSupport),
    }
    if manifest.custom_stage
        && !matches!(candidate.strategy,
        Strategy::Pipeline { rpc_gate_failed, .. } if Some(rpc_gate_failed) == manifest.f23a_failure)
    {
        return Err(Error::Drift);
    }
    if !crate::experiments::measured(m)
        || t.attempted != runs.len() as u32
        || t.completed != t.attempted
        || t.quality_passed != Some(true)
        || t.stability_passed != Some(true)
        || t.energy_millijoules == Some(0)
        || matches!(candidate.strategy, Strategy::Speculative { accepted, .. }
            if accepted > m.generated_tokens)
    {
        return Err(Error::WorkMismatch);
    }
    crate::experiments::strategy_gate(candidate.strategy, m.workload)
        .map_err(|rejection| Error::Evaluation(rejection.into()))?;
    if limits.require_kv_transfer_gain
        && matches!(candidate.strategy,
        Strategy::DistributedKv { transfer_micros, rebuild_micros, .. }
        if transfer_micros >= rebuild_micros)
    {
        return Err(Error::Evaluation(Outcome::RejectPerformance));
    }
    if soak.elapsed_micros < MIN_SOAK_MICROS
        || !soak.stable
        || !soak.quality_passed
        || !soak.cleanup_confirmed
        || soak.peak_ram_bytes == 0
    {
        return Err(Error::QualityOrCleanup);
    }
    let mut oldest = now;
    for at in [
        shortfall.observed_at,
        quality.observed_at,
        support.observed_at,
        t.observed_at,
        soak.observed_at,
    ] {
        if !fresh(at, now, limits.max_age) {
            return Err(Error::Stale);
        }
        oldest = oldest.min(at);
    }
    let mut seen = BTreeSet::new();
    for d in [
        evidence,
        warmup,
        shortfall.evidence,
        quality.evidence,
        support.upstream,
        support.physical,
        t.evidence,
        soak.trace,
    ] {
        if !present(d) {
            return Err(Error::Invalid);
        }
        if !seen.insert(d) {
            return Err(Error::DuplicateEvidence);
        }
    }
    let mut domain_limits = BTreeMap::new();
    for d in domains {
        if !present(d.domain) || d.bytes == 0 {
            return Err(Error::Invalid);
        }
        if domain_limits.insert(d.domain, d.bytes).is_some() {
            return Err(Error::DuplicateEvidence);
        }
    }
    check_domains(&domain_limits, soak_peaks)?;
    let mut times = Vec::with_capacity(runs.len());
    let mut energy = Some(0u64);
    let mut worst_ttft = 0;
    for r in runs {
        let s = r.sample;
        if !present(s.trace)
            || s.elapsed_micros == 0
            || s.committed_tokens == 0
            || s.peak_ram_bytes == 0
            || r.ttft_p95_micros == 0
            || r.energy_millijoules == Some(0)
        {
            return Err(Error::Invalid);
        }
        if !seen.insert(s.trace) {
            return Err(Error::DuplicateEvidence);
        }
        if !fresh(s.observed_at, now, limits.max_age) {
            return Err(Error::Stale);
        }
        oldest = oldest.min(s.observed_at);
        if !s.quality_passed || !s.cleanup_confirmed {
            return Err(Error::QualityOrCleanup);
        }
        check_domains(&domain_limits, &r.peaks)?;
        if s.elapsed_micros > limits.max_elapsed_micros
            || r.ttft_p95_micros > limits.max_ttft_p95_micros
            || u128::from(s.wire_bytes)
                > u128::from(s.committed_tokens) * u128::from(limits.max_wire_bytes_per_token)
        {
            return Err(Error::BudgetExceeded);
        }
        if let Some(max) = limits.max_energy_millijoules_per_run {
            if r.energy_millijoules.is_none_or(|v| v > max) {
                return Err(Error::BudgetExceeded);
            }
        }
        energy = match (energy, r.energy_millijoules) {
            (Some(a), Some(b)) => Some(a.checked_add(b).ok_or(Error::Invalid)?),
            _ => None,
        };
        times.push(s.elapsed_micros);
        worst_ttft = worst_ttft.max(r.ttft_p95_micros);
    }
    check_totals(m, runs.iter().map(|r| r.sample))?;
    if energy != t.energy_millijoules
        || m.ttft_p95_micros > worst_ttft
        || m.ttft_p95_micros > limits.max_ttft_p95_micros
    {
        return Err(Error::WorkMismatch);
    }
    times.sort_unstable();
    Ok(Eligible {
        manifest,
        support,
        evidence,
        assessed_at: now,
        valid_until: oldest.checked_add(limits.max_age).ok_or(Error::Invalid)?,
        report: Report {
            repeats: runs.len(),
            missing_local_bytes: shortfall.required_bytes - shortfall.safely_available_bytes,
            committed_tokens: m.generated_tokens,
            total_wire_bytes: m
                .prefill_wire_bytes
                .checked_add(m.decode_wire_bytes)
                .ok_or(Error::Invalid)?,
            median_elapsed_micros: times[runs.len() / 2],
            worst_elapsed_micros: times[runs.len() - 1],
            worst_reported_ttft_p95_micros: worst_ttft,
            total_energy_millijoules: energy,
        },
    })
}
