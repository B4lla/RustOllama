use ai_performance::experiments::{self, Strategy, Workload, Measurement, Experiment};
use ai_performance::experiments::campaign::{self, *, capacity as c, registry as r};
use ai_performance::transport::{Digest, Policy, Trial};

fn d(n: u8) -> Digest { [n; 32] }
fn manifest(goal: Goal) -> Manifest {
    Manifest { key: Key { scope: d(1), kind: Kind::Layer, model: d(2), architecture: d(3),
        quantization: d(4), runtime: d(5), driver: d(6), placement: d(7), route: d(8),
        variant: d(9) }, scenario: d(10), baseline_variant: d(11), stable_config: d(12),
        methodology: d(13), quality_corpus: d(14), f21_gate: d(15), f23_gate: d(16),
        f23a_failure: None, custom_stage: false, temperature: Temperature::Warm, goal }
}
fn support(m: Manifest) -> Capability {
    Capability { key: m.key, support: Support::Physical, upstream: d(17), physical: d(18),
        observed_at: 95 }
}
fn sample(id: u8, elapsed: u64) -> Sample {
    Sample { trace: d(id), observed_at: 96, elapsed_micros: elapsed, committed_tokens: 10,
        wire_bytes: 20, peak_ram_bytes: 50, peak_vram_bytes: 40, quality_passed: true,
        cleanup_confirmed: true }
}
fn measurement(m: Manifest, candidate: bool) -> Measurement {
    Measurement { trial: Trial { scenario: m.scenario,
        variant: if candidate { m.key.variant } else { m.baseline_variant },
        evidence: d(if candidate { 19 } else { 20 }), observed_at: 96, completed: 5, attempted: 5,
        elapsed_micros: if candidate { 400 } else { 500 },
        energy_millijoules: Some(50), quality_passed: Some(true), stability_passed: Some(true) },
        workload: Workload::SingleGeneration, generated_tokens: 50,
        prefill_wire_bytes: 20, decode_wire_bytes: 80,
        prefill_micros: 50, decode_micros: 100, ttft_p95_micros: 10 }
}
fn experiment(m: Manifest) -> Experiment {
    Experiment { strategy: Strategy::Layer, runtime_supported: Some(true),
        model_compatible: Some(true), support_evidence: d(18), candidate: measurement(m, true) }
}
fn soak(m: Manifest) -> Soak {
    Soak { key: m.key, scenario: m.scenario, trace: d(21), observed_at: 97,
        elapsed_micros: MIN_SOAK_MICROS, stable: true, quality_passed: true,
        cleanup_confirmed: true, peak_ram_bytes: 60, peak_vram_bytes: 40 }
}
fn speed_policy() -> experiments::ExperimentPolicy {
    experiments::ExperimentPolicy { comparison: Policy { min_runs: 5, min_time_gain_bps: 1000,
        max_energy_increase_bps: 0, max_age: 20 }, max_ttft_increase_bps: 0,
        require_kv_transfer_gain: true }
}
fn budget() -> Budget {
    Budget { ram_bytes: 100, vram_bytes: 100, wire_bytes_per_token: 3, repeats: 5,
        max_age: 20, noise_bps: 100 }
}
fn pairs() -> Vec<Pair> {
    (0..5).map(|i| Pair { baseline: sample(30+i, 100), candidate: sample(40+i, 80) }).collect()
}
fn speed(m: Manifest) -> Result<Eligible, campaign::Error> {
    campaign::assess(m, support(m), budget(), speed_policy(), measurement(m,false),
        experiment(m), d(22), soak(m), &pairs(), d(23), 100)
}
fn shortfall(m: Manifest) -> c::LocalShortfall {
    c::LocalShortfall { scenario: m.scenario, variant: m.baseline_variant, domain: d(50),
        required_bytes: 120, safely_available_bytes: 100, evidence: d(24), observed_at: 95 }
}
fn quality(m: Manifest) -> c::QualityReference {
    c::QualityReference { scenario: m.scenario, model: m.key.model, quantization: m.key.quantization,
        corpus: m.quality_corpus, evidence: d(25), observed_at: 95 }
}
fn limits() -> c::Limits {
    c::Limits { repeats: 5, max_age: 20, max_elapsed_micros: 100,
        max_ttft_p95_micros: 20, max_wire_bytes_per_token: 3,
        max_energy_millijoules_per_run: Some(10), require_kv_transfer_gain: true }
}
fn domains() -> [c::Limit; 2] {
    [c::Limit { domain: d(51), bytes: 100 }, c::Limit { domain: d(52), bytes: 100 }]
}
fn peaks() -> Vec<c::Limit> {
    vec![c::Limit { domain: d(51), bytes: 60 }, c::Limit { domain: d(52), bytes: 40 }]
}
fn runs() -> Vec<c::Run> {
    (0..5).map(|i| c::Run { sample: sample(40+i,80), peaks: peaks(),
        ttft_p95_micros: 10, energy_millijoules: Some(10) }).collect()
}
fn capacity(m: Manifest, short: c::LocalShortfall, runs: &[c::Run]) -> Result<c::Eligible, campaign::Error> {
    c::assess(m, support(m), short, quality(m), experiment(m), limits(),
        &domains(), d(22), soak(m), &peaks(), runs, d(23), 100)
}
#[test]
fn speed_requires_repeated_gain_and_exact_totals() -> Result<(), campaign::Error> {
    let m = manifest(Goal::Speed);
    assert_eq!(speed(m)?.report().candidate_median_micros, 80);
    let mut p = pairs(); p[0].candidate.elapsed_micros = 100;
    p[1].candidate.elapsed_micros = 60;
    assert!(matches!(campaign::assess(m, support(m), budget(), speed_policy(),
        measurement(m,false), experiment(m), d(22), soak(m), &p, d(23), 100),
        Err(campaign::Error::NoiseOrPerformance)));
    p[1].candidate.elapsed_micros = 59;
    assert!(matches!(campaign::assess(m, support(m), budget(), speed_policy(),
        measurement(m,false), experiment(m), d(22), soak(m), &p, d(23), 100),
        Err(campaign::Error::WorkMismatch)));
    Ok(())
}
#[test]
fn speed_rejects_repeated_trace_and_stale_soak() {
    let m = manifest(Goal::Speed); let mut p = pairs(); p[1].baseline.trace = p[0].baseline.trace;
    assert!(matches!(campaign::assess(m,support(m),budget(),speed_policy(),measurement(m,false),
        experiment(m),d(22),soak(m),&p,d(23),100),Err(campaign::Error::DuplicateEvidence)));
    let mut s = soak(m); s.observed_at = 79;
    assert!(matches!(campaign::assess(m,support(m),budget(),speed_policy(),measurement(m,false),
        experiment(m),d(22),s,&pairs(),d(23),100),Err(campaign::Error::Stale)));
}
#[test]
fn capacity_reports_shortfall_without_fabricated_speed() -> Result<(), campaign::Error> {
    let m = manifest(Goal::Capacity);
    let a = capacity(m, shortfall(m), &runs())?.report();
    assert_eq!(a.missing_local_bytes, 20);
    assert_eq!(a.committed_tokens, 50);
    assert_eq!(a.total_energy_millijoules, Some(50));
    assert!(matches!(speed(m),Err(campaign::Error::CapacityNeedsSeparateBaseline)));
    Ok(())
}
#[test]
fn capacity_requires_local_shortfall_and_full_domain_evidence() {
    let m = manifest(Goal::Capacity); let mut short = shortfall(m);
    short.safely_available_bytes = 120;
    assert!(matches!(capacity(m,short,&runs()),Err(campaign::Error::CapacityNeedsSeparateBaseline)));
    let mut rr = runs(); rr[0].peaks[1].bytes = 101;
    assert!(matches!(capacity(m,shortfall(m),&rr),Err(campaign::Error::BudgetExceeded)));
    rr[0].peaks.pop();
    assert!(matches!(capacity(m,shortfall(m),&rr),Err(campaign::Error::WorkMismatch)));
}
#[test]
fn capacity_rejects_missing_energy_under_budget_and_duplicate_trace() {
    let m = manifest(Goal::Capacity); let mut rr = runs();
    rr[0].energy_millijoules = None;
    assert!(matches!(capacity(m,shortfall(m),&rr),Err(campaign::Error::BudgetExceeded)));
    rr = runs(); rr[1].sample.trace = rr[0].sample.trace;
    assert!(matches!(capacity(m,shortfall(m),&rr),Err(campaign::Error::DuplicateEvidence)));
}
#[derive(Default)]
struct Memory { events: Vec<r::Event>, uncertain: bool }
impl r::Store for Memory {
    fn load(&mut self,max:usize) -> Result<Vec<r::Event>,r::StoreError> {
        if self.events.len()>max { return Err(r::StoreError::Corrupt); }
        Ok(self.events.clone())
    }
    fn append(&mut self,expected:u64,e:r::Event) -> Result<(),r::StoreError> {
        if self.events.len() as u64 != expected { return Err(r::StoreError::Conflict); }
        self.events.push(e);
        if self.uncertain { return Err(r::StoreError::Uncertain); }
        Ok(())
    }
}
fn review(m:Manifest,attempt:u8,approval:u8)->Review {
    Review { manifest:m,evidence:d(23),attempt:d(attempt),approval:d(approval),expires_at:110 }
}
#[test]
fn journal_defaults_off_and_consumes_review() -> Result<(),String> {
    let m=manifest(Goal::Speed);
    let mut reg=r::Registry::open(Memory::default()).map_err(|e|format!("{e:?}"))?;
    reg.register_speed(d(60),speed(m).map_err(|e|format!("{e:?}"))?).map_err(|e|format!("{e:?}"))?;
    assert_eq!(reg.admit(review(m,60,61),m,support(m),d(62),false,100),Err(r::Error::Disabled));
    assert_eq!(reg.admit(review(m,60,61),m,support(m),d(62),true,99),Err(r::Error::Expired));
    let permit=reg.admit(review(m,60,61),m,support(m),d(62),true,100).map_err(|e|format!("{e:?}"))?;
    assert_eq!(permit.scheduler_receipt(),d(62));
    assert_eq!(reg.admit(review(m,60,61),m,support(m),d(62),true,100),Err(r::Error::WrongState));
    Ok(())
}
#[test]
fn journal_restart_quarantines_and_never_reissues_permit() -> Result<(),String> {
    let m=manifest(Goal::Speed);
    let mut reg=r::Registry::open(Memory::default()).map_err(|e|format!("{e:?}"))?;
    reg.register_speed(d(60),speed(m).map_err(|e|format!("{e:?}"))?).map_err(|e|format!("{e:?}"))?;
    reg.admit(review(m,60,61),m,support(m),d(62),true,100).map_err(|e|format!("{e:?}"))?;
    let mut reg=r::Registry::open(reg.into_store()).map_err(|e|format!("{e:?}"))?;
    assert_eq!(reg.entries().map_err(|e|format!("{e:?}"))?[0].state,State::Unknown);
    reg.register_speed(d(63),speed(m).map_err(|e|format!("{e:?}"))?).map_err(|e|format!("{e:?}"))?;
    assert_eq!(reg.admit(review(m,63,64),m,support(m),d(65),true,100),Err(r::Error::Busy));
    assert_eq!(reg.confirm_rollback(d(60),m.stable_config,d(66),false),Err(r::Error::Invalid));
    reg.confirm_rollback(d(60),m.stable_config,d(66),true).map_err(|e|format!("{e:?}"))?;
    reg.admit(review(m,63,64),m,support(m),d(65),true,100).map_err(|e|format!("{e:?}"))?;
    Ok(())
}
#[test]
fn journal_ambiguous_write_requires_reload() -> Result<(),String> {
    let m=manifest(Goal::Capacity);
    let mut reg=r::Registry::open(Memory { events:vec![], uncertain:true }).map_err(|e|format!("{e:?}"))?;
    assert_eq!(reg.register_capacity(d(60),capacity(m,shortfall(m),&runs()).map_err(|e|format!("{e:?}"))?),
        Err(r::Error::Storage(r::StoreError::Uncertain)));
    assert_eq!(reg.entries(),Err(r::Error::ReloadRequired));
    let mut store=reg.into_store(); store.uncertain=false;
    let reg=r::Registry::open(store).map_err(|e|format!("{e:?}"))?;
    assert_eq!(reg.entries().map_err(|e|format!("{e:?}"))?[0].state,State::AwaitingReview);
    Ok(())
}
#[test]
fn journal_discard_is_terminal_and_replay_rejects_corruption() -> Result<(),String> {
    let m=manifest(Goal::Speed);
    let mut reg=r::Registry::open(Memory::default()).map_err(|e|format!("{e:?}"))?;
    reg.record_discard(d(60),m,d(23),r::DiscardReason::Performance).map_err(|e|format!("{e:?}"))?;
    assert_eq!(reg.admit(review(m,60,61),m,support(m),d(62),true,100),Err(r::Error::WrongState));
    let mut store=reg.into_store(); store.events[0].revision=2;
    assert!(matches!(r::Registry::open(store),Err(r::Error::Corrupt)));
    Ok(())
}
