//! Aggregate existing F20 full-model single-node receipts into one F24
//! independent-job batch. Never claim data parallelism from layer shards or
//! sum concurrent wall-clock durations. The host authenticates the common
//! clock, reviewed workload list, placement, actual dispatch and all evidence.
use super::{
    Cache, Cleanup, Error, Observation, Outcome, Phase, present, rpc, validate_observation,
};
use ai_performance::{
    experiments::{
        Strategy,
        campaign::{Kind, Manifest, Temperature, collector::Raw, runner::Receipt},
        strategy_state::Session,
    },
    transport::Digest,
};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_JOBS: usize = 64;

#[derive(Debug)]
pub struct JobRun<'a> {
    /// Distinct authenticated request, not the digest of a potentially repeated prompt.
    pub request: Digest,
    pub session: Session,
    pub run: &'a rpc::RunReceipt,
    pub ttft_micros: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Batch {
    pub observation: Observation,
    pub trace: Digest,
    pub placement: Digest,
    /// F20 boundary timestamps are in this same trusted host clock domain.
    /// Node-local monotonic timestamps cannot be compared directly.
    pub clock: Digest,
    pub start_micros: u64,
    pub end_micros: u64,
    /// Authenticated aggregate coordinator-observed wire counters, including
    /// job dispatch traffic in the agreed scope. Local F20 receipts have no
    /// remote link counters and cannot establish these totals.
    pub prefill_wire_bytes: u64,
    pub decode_wire_bytes: u64,
}

pub trait Authority {
    /// Verify the actual ordered reviewed job list (bound by step.work),
    /// each request/session/workload/node/receipt and full-replica allocation,
    /// common clock, variant, parent ticket, all batch metrics, quality,
    /// aggregate memory and cleanup. No trust in self-reported booleans.
    fn verify(&mut self, manifest: Manifest, batch: &Batch, jobs: &[JobRun<'_>]) -> bool;
}

fn union_micros(mut intervals: Vec<(u64, u64)>) -> Result<u64, Error> {
    intervals.sort_unstable();
    let mut total = 0u64;
    let mut active: Option<(u64, u64)> = None;
    for (start, end) in intervals {
        if start >= end {
            return Err(Error::Invalid);
        }
        match active {
            Some((a, b)) if start <= b => active = Some((a, b.max(end))),
            Some((a, b)) => {
                total = total.checked_add(b - a).ok_or(Error::Overflow)?;
                active = Some((start, end));
            }
            None => active = Some((start, end)),
        }
    }
    if let Some((a, b)) = active {
        total = total.checked_add(b - a).ok_or(Error::Overflow)?;
    }
    Ok(total)
}

/// Baseline is deliberately conservative: same node, serial independent
/// jobs. Candidate requires real overlap of inference on distinct nodes.
/// Both must execute the identical reviewed list and quality policy, which
/// the host binds to step.work. No fallback, no dispatch, no inferred speedup.
pub fn collect(
    manifest: Manifest,
    batch: Batch,
    jobs: &[JobRun<'_>],
    limits: rpc::Limits,
    authority: &mut impl Authority,
) -> Result<Raw, Error> {
    if manifest.key.kind != Kind::DataParallel || manifest.custom_stage {
        return Err(Error::Unsupported);
    }
    let obs = &batch.observation;
    if !obs.quality_passed {
        return Err(Error::Incomplete);
    }
    let (baseline, measured_candidate) =
        validate_observation(manifest, obs, batch.trace, batch.placement)?;
    if !(2..=MAX_JOBS).contains(&jobs.len())
        || obs.ttft_samples_micros.len() != jobs.len()
        || !present(batch.clock)
        || batch.end_micros.checked_sub(batch.start_micros) != Some(obs.elapsed_micros)
    {
        return Err(Error::Invalid);
    }
    batch
        .prefill_wire_bytes
        .checked_add(batch.decode_wire_bytes)
        .ok_or(Error::Overflow)?;
    let expected_cache = match manifest.temperature {
        Temperature::Cold => Cache::Cold,
        Temperature::Warm => Cache::Warm,
    };
    let mut requests = BTreeSet::new();
    let mut sessions = BTreeSet::new();
    let mut ids = BTreeSet::new();
    let mut proofs = BTreeSet::from([
        batch.trace,
        batch.placement,
        obs.ticket_execution,
        obs.reservation,
        obs.counter_scope,
        obs.quality_evidence,
        obs.cleanup_evidence,
    ]);
    if let Some(d) = obs.strategy_evidence {
        proofs.insert(d);
    }
    let mut full_intervals: BTreeMap<u64, Vec<(u64, u64)>> = BTreeMap::new();
    let mut inference = Vec::new();
    let mut prefill = Vec::new();
    let mut decode = Vec::new();
    let mut tokens = 0u64;
    for (index, job) in jobs.iter().enumerate() {
        let run = job.run;
        if ![
            job.request,
            job.session.session,
            job.session.placement,
            run.evidence,
            run.placement.evidence,
            run.cache.evidence,
        ]
        .into_iter()
        .all(present)
            || job.session.generation == 0
        {
            return Err(Error::Invalid);
        }
        if !requests.insert(job.request)
            || !sessions.insert(job.session.session)
            || !ids.insert(run.id)
            || !proofs.insert(run.evidence)
            || !proofs.insert(run.placement.evidence)
            || !proofs.insert(run.cache.evidence)
        {
            return Err(Error::Drift);
        }
        if job.session.scope != manifest.key.scope
            || job.session.model != manifest.key.model
            || job.session.runtime != manifest.key.runtime
            || run.workload.model != job.session.model
            || run.workload.runtime_revision != job.session.runtime
            || run.cache.condition != expected_cache
            || job.ttft_micros != obs.ttft_samples_micros[index]
        {
            return Err(Error::Drift);
        }
        if run.outcome != Outcome::Completed || run.cleanup != Cleanup::ConfirmedByHost {
            return Err(Error::Incomplete);
        }
        let summary = run.summarize(limits).map_err(Error::Runtime)?;
        if summary.placement.nodes != 1
            || !summary.placement.contiguous_per_device
            || !run.placement.links.is_empty()
        {
            return Err(Error::Drift);
        }
        let [load, p, d] = summary.phases.as_slice() else {
            return Err(Error::Incomplete);
        };
        if (load.phase, p.phase, d.phase) != (Phase::Load, Phase::Prefill, Phase::Decode) {
            return Err(Error::Drift);
        }
        let [a, b, c, e] = run.boundaries.as_slice() else {
            return Err(Error::Incomplete);
        };
        if a.micros < batch.start_micros
            || e.micros > batch.end_micros
            || job.ttft_micros == 0
            || job.ttft_micros > e.micros - b.micros
        {
            return Err(Error::Drift);
        }
        full_intervals
            .entry(run.placement.coordinator)
            .or_default()
            .push((a.micros, e.micros));
        inference.push((b.micros, e.micros));
        prefill.push((b.micros, c.micros));
        decode.push((c.micros, e.micros));
        tokens = tokens.checked_add(d.tokens).ok_or(Error::Overflow)?;
    }
    // One active full replica/job per node. Distinct jobs on the same node
    // may run sequentially but cannot be mislabelled as parallel nodes.
    for intervals in full_intervals.values_mut() {
        intervals.sort_unstable();
        if intervals.windows(2).any(|w| w[0].1 > w[1].0) {
            return Err(Error::Drift);
        }
    }
    if baseline {
        if full_intervals.len() != 1 {
            return Err(Error::Drift);
        }
    } else {
        if full_intervals.len() < 2 {
            return Err(Error::Drift);
        }
        inference.sort_unstable();
        let mut end = 0;
        let mut overlaps = false;
        for (start, stop) in inference {
            if start < end {
                overlaps = true;
            }
            end = end.max(stop);
        }
        if !overlaps {
            return Err(Error::Drift);
        }
    }
    let prefill_micros = union_micros(prefill)?;
    let decode_micros = union_micros(decode)?;
    if !authority.verify(manifest, &batch, jobs) {
        return Err(Error::Unauthenticated);
    }
    // Aggregate phase unions may overlap with one another; the measured
    // batch wall-clock is the comparison denominator, not their sum.
    let obs = batch.observation;
    Ok(Raw {
        receipt: Receipt {
            step: obs.step,
            trace: batch.trace,
            observed_at: obs.observed_at,
            elapsed_micros: obs.elapsed_micros,
            completed: true,
            quality_passed: true,
            cleanup_confirmed: true,
        },
        actual_variant: obs.actual_variant,
        counter_scope: obs.counter_scope,
        placement_evidence: batch.placement,
        quality_evidence: obs.quality_evidence,
        committed_tokens: tokens,
        prefill_wire_bytes: batch.prefill_wire_bytes,
        decode_wire_bytes: batch.decode_wire_bytes,
        prefill_micros,
        decode_micros,
        ttft_samples_micros: obs.ttft_samples_micros,
        peak_ram_bytes: obs.peak_ram_bytes,
        peak_vram_bytes: obs.peak_vram_bytes,
        peaks: obs.peaks,
        energy_millijoules: obs.energy_millijoules,
        strategy: measured_candidate.then_some(Strategy::DataParallel),
        strategy_evidence: obs.strategy_evidence,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ai_performance::experiments::campaign::{
        Goal, Key,
        capacity::Limit,
        runner::{Phase as StepPhase, Step},
    };
    fn d(n: u8) -> Digest {
        [n; 32]
    }
    fn fixture(baseline: bool) -> (Manifest, Batch) {
        let m = Manifest {
            key: Key {
                scope: d(1),
                kind: Kind::DataParallel,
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
        let variant = if baseline {
            m.baseline_variant
        } else {
            m.key.variant
        };
        let observation = Observation {
            ticket_execution: d(17),
            reservation: d(18),
            step: Step {
                campaign: d(19),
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
            counter_scope: d(21),
            quality_evidence: d(22),
            strategy_evidence: (!baseline).then_some(d(23)),
            observed_at: 100,
            elapsed_micros: if baseline { 140 } else { 90 },
            ttft_samples_micros: vec![25, 25],
            peak_ram_bytes: 80,
            peak_vram_bytes: 0,
            peaks: vec![Limit {
                domain: d(24),
                bytes: 80,
            }],
            energy_millijoules: None,
            quality_passed: true,
            cleanup_evidence: d(25),
        };
        (
            m,
            Batch {
                observation,
                trace: d(26),
                placement: d(27),
                clock: d(28),
                start_micros: 0,
                end_micros: if baseline { 140 } else { 90 },
                prefill_wire_bytes: 20,
                decode_wire_bytes: 40,
            },
        )
    }
    fn run(n: u8, node: u64, start: u64) -> rpc::RunReceipt {
        let dev = u64::from(n);
        rpc::RunReceipt {
            id: dev,
            workload: rpc::Workload {
                model: d(2),
                runtime_revision: d(5),
                protocol_revision: d(30),
                configuration: d(n + 40),
                layer_count: 4,
            },
            placement: rpc::Placement {
                coordinator: node,
                devices: vec![rpc::DeviceReceipt {
                    id: dev,
                    node,
                    backend: rpc::Backend::Cpu,
                    runtime_revision: d(5),
                    protocol_revision: d(30),
                    build_evidence: d(31),
                }],
                ranges: vec![rpc::LayerRange {
                    start: 0,
                    end: 4,
                    device: dev,
                }],
                links: vec![],
                evidence: d(n + 50),
            },
            cache: rpc::CacheReceipt {
                condition: Cache::Warm,
                evidence: d(n + 60),
                hit_bytes: None,
            },
            evidence: d(n + 70),
            outcome: Outcome::Completed,
            cleanup: Cleanup::ConfirmedByHost,
            boundaries: [0, 10, 30, 70]
                .into_iter()
                .map(|t| rpc::Snapshot {
                    micros: start + t,
                    counters: vec![],
                })
                .collect(),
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
        }
    }
    fn job<'a>(n: u8, run: &'a rpc::RunReceipt) -> JobRun<'a> {
        JobRun {
            request: d(n + 80),
            session: Session {
                scope: d(1),
                session: d(n + 90),
                model: d(2),
                runtime: d(5),
                placement: d(n + 100),
                generation: 1,
            },
            run,
            ttft_micros: 25,
        }
    }
    fn limits() -> rpc::Limits {
        rpc::Limits {
            devices: 4,
            ranges: 4,
            links: 4,
        }
    }
    struct Auth(bool);
    impl Authority for Auth {
        fn verify(&mut self, _: Manifest, _: &Batch, _: &[JobRun<'_>]) -> bool {
            self.0
        }
    }
    #[test]
    fn concurrent_batch_uses_wall_time_and_phase_unions() -> Result<(), Error> {
        let (m, b) = fixture(false);
        let a = run(1, 1, 0);
        let c = run(2, 2, 20);
        let raw = collect(m, b, &[job(1, &a), job(2, &c)], limits(), &mut Auth(true))?;
        assert_eq!(raw.receipt.elapsed_micros, 90);
        assert_eq!(raw.committed_tokens, 10);
        assert_eq!((raw.prefill_micros, raw.decode_micros), (40, 60));
        assert_eq!((raw.prefill_wire_bytes, raw.decode_wire_bytes), (20, 40));
        assert_eq!(raw.strategy, Some(Strategy::DataParallel));
        Ok(())
    }
    #[test]
    fn serial_baseline_does_not_report_parallel_strategy() -> Result<(), Error> {
        let (m, b) = fixture(true);
        let a = run(1, 1, 0);
        let c = run(2, 1, 70);
        let raw = collect(m, b, &[job(1, &a), job(2, &c)], limits(), &mut Auth(true))?;
        assert_eq!(raw.receipt.elapsed_micros, 140);
        assert_eq!((raw.prefill_micros, raw.decode_micros), (40, 80));
        assert_eq!(raw.strategy, None);
        Ok(())
    }
    #[test]
    fn rejects_same_node_overlap_and_serial_candidate() {
        let (m, b) = fixture(false);
        let a = run(1, 1, 0);
        let c = run(2, 1, 20);
        assert_eq!(
            collect(
                m,
                b.clone(),
                &[job(1, &a), job(2, &c)],
                limits(),
                &mut Auth(true)
            ),
            Err(Error::Drift)
        );
        let c = run(2, 2, 70);
        let mut b = b;
        b.end_micros = 140;
        b.observation.elapsed_micros = 140;
        assert_eq!(
            collect(m, b, &[job(1, &a), job(2, &c)], limits(), &mut Auth(true)),
            Err(Error::Drift)
        );
    }
    #[test]
    fn rejects_reused_request_or_session_and_bad_clock() {
        let (m, b) = fixture(false);
        let a = run(1, 1, 0);
        let c = run(2, 2, 20);
        let mut j = job(2, &c);
        j.request = job(1, &a).request;
        assert_eq!(
            collect(m, b.clone(), &[job(1, &a), j], limits(), &mut Auth(true)),
            Err(Error::Drift)
        );
        let mut j = job(2, &c);
        j.session.session = job(1, &a).session.session;
        assert_eq!(
            collect(m, b.clone(), &[job(1, &a), j], limits(), &mut Auth(true)),
            Err(Error::Drift)
        );
        let mut b = b;
        b.end_micros = 89;
        assert_eq!(
            collect(m, b, &[job(1, &a), job(2, &c)], limits(), &mut Auth(true)),
            Err(Error::Invalid)
        );
    }
    #[test]
    fn refuses_unverified_batch_and_failed_cleanup() {
        let (m, b) = fixture(false);
        let a = run(1, 1, 0);
        let mut c = run(2, 2, 20);
        assert_eq!(
            collect(
                m,
                b.clone(),
                &[job(1, &a), job(2, &c)],
                limits(),
                &mut Auth(false)
            ),
            Err(Error::Unauthenticated)
        );
        let mut bad = b.clone();
        bad.observation.quality_passed = false;
        assert_eq!(
            collect(m, bad, &[job(1, &a), job(2, &c)], limits(), &mut Auth(true)),
            Err(Error::Incomplete)
        );
        c.cleanup = Cleanup::Unconfirmed;
        assert_eq!(
            collect(m, b, &[job(1, &a), job(2, &c)], limits(), &mut Auth(true)),
            Err(Error::Incomplete)
        );
    }
}
