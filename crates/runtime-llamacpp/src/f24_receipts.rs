//! F24 bridge over the existing F20 distributed receipt. Does not launch a
//! model or infer metrics from request parameters. The host must authenticate
//! actual runtime, ticket, measurement scope, memory, quality and cleanup.
use crate::distributed::{self as rpc, Cache, Cleanup, Outcome, Phase};
use ai_performance::{
    experiments::{
        Strategy,
        campaign::{
            Kind, Manifest, Temperature,
            capacity::Limit,
            collector::{MAX_DOMAINS, MAX_TTFT_PER_RUN, Raw},
            runner::{Phase as StepPhase, Receipt},
        },
    },
    transport::Digest,
};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Drift,
    Unsupported,
    Incomplete,
    Overflow,
    Unauthenticated,
    Runtime(rpc::Error),
}

/// Measurements unavailable from F20 phase counters must come from the
/// authenticated host. No zero/default substitutes for missing memory or TTFT.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observation {
    pub ticket_execution: Digest,
    pub reservation: Digest,
    pub step: ai_performance::experiments::campaign::runner::Step,
    pub actual_variant: Digest,
    pub counter_scope: Digest,
    pub quality_evidence: Digest,
    /// Independent per-run strategy artifact, absent for baseline/warmup.
    pub strategy_evidence: Option<Digest>,
    pub observed_at: u64,
    pub elapsed_micros: u64,
    pub ttft_samples_micros: Vec<u64>,
    pub peak_ram_bytes: u64,
    pub peak_vram_bytes: u64,
    pub peaks: Vec<Limit>,
    pub energy_millijoules: Option<u64>,
    pub quality_passed: bool,
    pub cleanup_evidence: Digest,
}

pub trait Authority {
    /// Resolve scope, exact ticket/step/reservation, runtime/model/workload,
    /// variant, effective placement, phase counters, independent measurements,
    /// quality and process/lease cleanup. No trust in remote self-assertions.
    fn verify(
        &mut self,
        manifest: Manifest,
        receipt: &rpc::RunReceipt,
        observation: &Observation,
    ) -> bool;
}

fn present(d: Digest) -> bool {
    d != [0; 32]
}

fn wire(phase: &rpc::PhaseSummary) -> Result<u64, Error> {
    phase.traffic.iter().try_fold(0u64, |sum, t| {
        sum.checked_add(t.sent)
            .and_then(|v| v.checked_add(t.received))
            .ok_or(Error::Overflow)
    })
}

/// Common F24 observation gates for layer and independent-job batches.
fn validate_observation(
    manifest: Manifest,
    observation: &Observation,
    trace: Digest,
    placement: Digest,
) -> Result<(bool, bool), Error> {
    let step = observation.step;
    let baseline = matches!(
        step.phase,
        StepPhase::WarmupBaseline | StepPhase::Baseline(_)
    );
    let measured_candidate = matches!(step.phase, StepPhase::Candidate(_) | StepPhase::Soak);
    let expected_variant = if baseline {
        manifest.baseline_variant
    } else {
        manifest.key.variant
    };
    if baseline && manifest.goal != ai_performance::experiments::campaign::Goal::Speed {
        return Err(Error::Drift);
    }
    if ![
        step.campaign,
        step.work,
        observation.ticket_execution,
        observation.reservation,
        observation.counter_scope,
        observation.quality_evidence,
        observation.cleanup_evidence,
        trace,
        placement,
    ]
    .into_iter()
    .all(present)
        || step.sequence == 0
        || observation.observed_at == 0
        || observation.elapsed_micros == 0
        || observation.ttft_samples_micros.is_empty()
        || observation.ttft_samples_micros.len() > MAX_TTFT_PER_RUN
        || observation
            .ttft_samples_micros
            .iter()
            .any(|t| *t == 0 || *t > observation.elapsed_micros)
        || observation.peaks.is_empty()
        || observation.peaks.len() > MAX_DOMAINS
        || observation.peak_ram_bytes == 0
        || observation.energy_millijoules == Some(0)
    {
        return Err(Error::Invalid);
    }
    let mut domains = BTreeSet::new();
    let mut total_peak = 0u64;
    for peak in &observation.peaks {
        if !present(peak.domain) || peak.bytes == 0 || !domains.insert(peak.domain) {
            return Err(Error::Invalid);
        }
        total_peak = total_peak.checked_add(peak.bytes).ok_or(Error::Overflow)?;
    }
    let aggregate_peak = observation
        .peak_ram_bytes
        .checked_add(observation.peak_vram_bytes)
        .ok_or(Error::Overflow)?;
    if total_peak < aggregate_peak {
        return Err(Error::Drift);
    }
    if measured_candidate != observation.strategy_evidence.is_some() {
        return Err(Error::Drift);
    }
    let mut proof = vec![
        trace,
        placement,
        observation.quality_evidence,
        observation.cleanup_evidence,
        observation.ticket_execution,
        observation.reservation,
        observation.counter_scope,
    ];
    if let Some(evidence) = observation.strategy_evidence {
        if !present(evidence) {
            return Err(Error::Invalid);
        }
        proof.push(evidence);
    }
    for (i, d) in proof.iter().enumerate() {
        if proof[..i].contains(d) {
            return Err(Error::Drift);
        }
    }
    if step.temperature != manifest.temperature
        || step.variant != expected_variant
        || observation.actual_variant != expected_variant
    {
        return Err(Error::Drift);
    }
    Ok((baseline, measured_candidate))
}

/// Reconcile reviewed hybrid placement with effective F20 layer ranges.
pub mod hybrid;
/// Independent full-replica job batches, not distributed single-generation layers.
pub mod independent;
/// Durable F20 joint-run completion, with exact F24 ticket and cleanup binding.
#[cfg(feature = "rpc-journal")]
pub mod joint;
/// Verified speculative and MoE receipts (no inferred strategy support).
pub mod specialized;

/// Converts only F20 layer receipts (and stable baselines for a layer
/// campaign). F20's contiguous observed ranges are not evidence of pipeline,
/// tensor, MoE, draft/target or KV transfer support.
pub fn collect_layer(
    manifest: Manifest,
    receipt: &rpc::RunReceipt,
    observation: Observation,
    limits: rpc::Limits,
    authority: &mut impl Authority,
) -> Result<Raw, Error> {
    if manifest.key.kind != Kind::Layer || manifest.custom_stage {
        return Err(Error::Unsupported);
    }
    collect_single(
        manifest,
        receipt,
        observation,
        limits,
        Strategy::Layer,
        authority,
    )
}

/// Shared converter for the specific supported single-generation strategies.
/// Public entry points enforce the exact strategy and observed topology.
fn collect_single(
    manifest: Manifest,
    receipt: &rpc::RunReceipt,
    observation: Observation,
    limits: rpc::Limits,
    strategy: Strategy,
    authority: &mut impl Authority,
) -> Result<Raw, Error> {
    let (baseline, measured_candidate) = validate_observation(
        manifest,
        &observation,
        receipt.evidence,
        receipt.placement.evidence,
    )?;
    let step = observation.step;
    let expected_cache = match manifest.temperature {
        Temperature::Cold => Cache::Cold,
        Temperature::Warm => Cache::Warm,
    };
    if receipt.workload.model != manifest.key.model
        || receipt.workload.runtime_revision != manifest.key.runtime
        || receipt.workload.configuration != step.work
        || receipt.cache.condition != expected_cache
    {
        return Err(Error::Drift);
    }
    if receipt.outcome != Outcome::Completed
        || receipt.cleanup != Cleanup::ConfirmedByHost
        || !observation.quality_passed
    {
        return Err(Error::Incomplete);
    }
    let summary = receipt.summarize(limits).map_err(Error::Runtime)?;
    if !summary.placement.contiguous_per_device
        || (baseline && summary.placement.nodes != 1)
        || (!baseline
            && match strategy {
                Strategy::Layer => summary.placement.nodes < 2,
                Strategy::HybridPlacement => summary.placement.layer_devices < 2,
                Strategy::Speculative { .. } | Strategy::Moe { .. } => false,
                _ => true,
            })
    {
        return Err(Error::Drift);
    }
    let [load, prefill, decode] = summary.phases.as_slice() else {
        return Err(Error::Incomplete);
    };
    if load.phase != Phase::Load || prefill.phase != Phase::Prefill || decode.phase != Phase::Decode
    {
        return Err(Error::Drift);
    }
    let phase_time = load
        .elapsed_micros
        .checked_add(prefill.elapsed_micros)
        .and_then(|t| t.checked_add(decode.elapsed_micros))
        .ok_or(Error::Overflow)?;
    if phase_time > observation.elapsed_micros {
        return Err(Error::Drift);
    }
    let prefill_bytes = wire(prefill)?;
    let decode_bytes = wire(decode)?;
    if !authority.verify(manifest, receipt, &observation) {
        return Err(Error::Unauthenticated);
    }
    // Only the measured decode phase reports generated tokens. Model-load
    // traffic is intentionally excluded from F24's per-token counters.
    Ok(Raw {
        receipt: Receipt {
            step,
            trace: receipt.evidence,
            observed_at: observation.observed_at,
            elapsed_micros: observation.elapsed_micros,
            completed: true,
            quality_passed: true,
            cleanup_confirmed: true,
        },
        actual_variant: observation.actual_variant,
        counter_scope: observation.counter_scope,
        placement_evidence: receipt.placement.evidence,
        quality_evidence: observation.quality_evidence,
        committed_tokens: decode.tokens,
        prefill_wire_bytes: prefill_bytes,
        decode_wire_bytes: decode_bytes,
        prefill_micros: prefill.elapsed_micros,
        decode_micros: decode.elapsed_micros,
        ttft_samples_micros: observation.ttft_samples_micros,
        peak_ram_bytes: observation.peak_ram_bytes,
        peak_vram_bytes: observation.peak_vram_bytes,
        peaks: observation.peaks,
        energy_millijoules: observation.energy_millijoules,
        strategy: measured_candidate.then_some(strategy),
        strategy_evidence: observation.strategy_evidence,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ai_performance::experiments::campaign::{Goal, Key};
    pub(super) fn d(n: u8) -> Digest {
        [n; 32]
    }
    pub(crate) fn fixture(baseline: bool) -> (Manifest, rpc::RunReceipt, Observation) {
        let m = Manifest {
            key: Key {
                scope: d(1),
                kind: Kind::Layer,
                model: d(2),
                architecture: d(3),
                quantization: d(4),
                runtime: d(5),
                driver: d(6),
                placement: d(7),
                route: d(8),
                variant: d(9),
            },
            scenario: d(10),
            baseline_variant: d(11),
            stable_config: d(12),
            methodology: d(13),
            quality_corpus: d(14),
            f21_gate: d(15),
            f23_gate: d(16),
            f23a_failure: None,
            custom_stage: false,
            temperature: Temperature::Warm,
            goal: Goal::Speed,
        };
        let device = |id, node| rpc::DeviceReceipt {
            id,
            node,
            backend: rpc::Backend::Cpu,
            runtime_revision: d(5),
            protocol_revision: d(17),
            build_evidence: d(18),
        };
        let (devices, ranges, links) = if baseline {
            (
                vec![device(1, 1)],
                vec![rpc::LayerRange {
                    start: 0,
                    end: 4,
                    device: 1,
                }],
                vec![],
            )
        } else {
            (
                vec![device(1, 1), device(2, 2)],
                vec![
                    rpc::LayerRange {
                        start: 0,
                        end: 2,
                        device: 1,
                    },
                    rpc::LayerRange {
                        start: 2,
                        end: 4,
                        device: 2,
                    },
                ],
                vec![rpc::LinkReceipt {
                    id: 1,
                    remote: 2,
                    route_evidence: d(19),
                }],
            )
        };
        let snapshot = |micros, sent, received| rpc::Snapshot {
            micros,
            counters: if baseline {
                vec![]
            } else {
                vec![rpc::Counter {
                    link: 1,
                    epoch: 1,
                    sent,
                    received,
                }]
            },
        };
        let r = rpc::RunReceipt {
            id: 1,
            workload: rpc::Workload {
                model: d(2),
                runtime_revision: d(5),
                protocol_revision: d(17),
                configuration: d(20),
                layer_count: 4,
            },
            placement: rpc::Placement {
                coordinator: 1,
                devices,
                ranges,
                links,
                evidence: d(21),
            },
            cache: rpc::CacheReceipt {
                condition: Cache::Warm,
                evidence: d(22),
                hit_bytes: None,
            },
            evidence: d(23),
            outcome: Outcome::Completed,
            cleanup: Cleanup::ConfirmedByHost,
            boundaries: vec![
                snapshot(0, 0, 0),
                snapshot(10, 1000, 1000),
                snapshot(30, 1010, 1020),
                snapshot(70, 1050, 1080),
            ],
            phases: vec![
                rpc::PhaseReceipt {
                    phase: Phase::Load,
                    tokens: 0,
                },
                rpc::PhaseReceipt {
                    phase: Phase::Prefill,
                    tokens: 12,
                },
                rpc::PhaseReceipt {
                    phase: Phase::Decode,
                    tokens: 5,
                },
            ],
        };
        let variant = if baseline {
            m.baseline_variant
        } else {
            m.key.variant
        };
        let o = Observation {
            ticket_execution: d(24),
            reservation: d(25),
            step: ai_performance::experiments::campaign::runner::Step {
                campaign: d(26),
                sequence: 1,
                phase: if baseline {
                    StepPhase::Baseline(0)
                } else {
                    StepPhase::Candidate(0)
                },
                variant,
                work: d(20),
                temperature: Temperature::Warm,
            },
            actual_variant: variant,
            counter_scope: d(27),
            quality_evidence: d(28),
            strategy_evidence: (!baseline).then_some(d(31)),
            observed_at: 100,
            elapsed_micros: 80,
            ttft_samples_micros: vec![25],
            peak_ram_bytes: 50,
            peak_vram_bytes: 0,
            peaks: vec![Limit {
                domain: d(29),
                bytes: 50,
            }],
            energy_millijoules: None,
            quality_passed: true,
            cleanup_evidence: d(30),
        };
        (m, r, o)
    }
    pub(super) fn limits() -> rpc::Limits {
        rpc::Limits {
            devices: 4,
            ranges: 8,
            links: 4,
        }
    }
    struct Auth(bool);
    impl Authority for Auth {
        fn verify(&mut self, _: Manifest, _: &rpc::RunReceipt, _: &Observation) -> bool {
            self.0
        }
    }
    #[test]
    fn exact_phase_counters_exclude_load_and_preserve_missing_energy() -> Result<(), Error> {
        let (m, r, o) = fixture(false);
        let raw = collect_layer(m, &r, o, limits(), &mut Auth(true))?;
        assert_eq!(
            (
                raw.committed_tokens,
                raw.prefill_wire_bytes,
                raw.decode_wire_bytes
            ),
            (5, 30, 100)
        );
        assert_eq!((raw.prefill_micros, raw.decode_micros), (20, 40));
        assert_eq!(raw.strategy, Some(Strategy::Layer));
        assert_eq!(raw.strategy_evidence, Some(d(31)));
        assert_eq!(raw.energy_millijoules, None);
        Ok(())
    }
    #[test]
    fn baseline_never_reports_candidate_strategy() -> Result<(), Error> {
        let (m, r, o) = fixture(true);
        let raw = collect_layer(m, &r, o, limits(), &mut Auth(true))?;
        assert_eq!(raw.strategy, None);
        assert_eq!(raw.strategy_evidence, None);
        assert_eq!(raw.decode_wire_bytes, 0);
        Ok(())
    }
    #[test]
    fn rejects_drift_unconfirmed_cleanup_and_unauthenticated_metrics() {
        let (m, mut r, o) = fixture(false);
        assert_eq!(
            collect_layer(m, &r, o.clone(), limits(), &mut Auth(false)),
            Err(Error::Unauthenticated)
        );
        r.cleanup = Cleanup::Unconfirmed;
        assert_eq!(
            collect_layer(m, &r, o.clone(), limits(), &mut Auth(true)),
            Err(Error::Incomplete)
        );
        r.cleanup = Cleanup::ConfirmedByHost;
        r.workload.configuration = d(99);
        assert_eq!(
            collect_layer(m, &r, o, limits(), &mut Auth(true)),
            Err(Error::Drift)
        );
    }
    #[test]
    fn rejects_strategy_artifact_alias_and_absent_ram_measurement() {
        let (m, r, mut o) = fixture(false);
        o.strategy_evidence = Some(r.placement.evidence);
        assert_eq!(
            collect_layer(m, &r, o.clone(), limits(), &mut Auth(true)),
            Err(Error::Drift)
        );
        o.strategy_evidence = None;
        assert_eq!(
            collect_layer(m, &r, o.clone(), limits(), &mut Auth(true)),
            Err(Error::Drift)
        );
        o.strategy_evidence = Some(d(31));
        o.peak_ram_bytes = 0;
        assert_eq!(
            collect_layer(m, &r, o, limits(), &mut Auth(true)),
            Err(Error::Invalid)
        );
    }
    #[test]
    fn refuses_unsupported_strategy_and_missing_host_observations() {
        let (mut m, r, mut o) = fixture(false);
        m.key.kind = Kind::Tensor;
        assert_eq!(
            collect_layer(m, &r, o.clone(), limits(), &mut Auth(true)),
            Err(Error::Unsupported)
        );
        m.key.kind = Kind::Layer;
        o.ttft_samples_micros.clear();
        assert_eq!(
            collect_layer(m, &r, o, limits(), &mut Auth(true)),
            Err(Error::Invalid)
        );
    }
}
