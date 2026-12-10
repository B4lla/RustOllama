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

use ai_performance::experiments::campaign::{integration as i, runner as w};
use ai_performance::planning as pl;

fn catalog(m: Manifest) -> Result<i::Catalog,String> {
    i::Catalog::new(1,vec![support(m)]).map_err(|e|format!("{e:?}"))
}
fn settings(m: Manifest,c:&i::Catalog,mode:i::Mode) -> Result<i::Settings,String> {
    let mut s=i::Settings::default();
    s.update(0,i::Setting {key:m.key,mode,catalog_revision:c.revision(),review:d(80),
        expires_at:120},c,100,20).map_err(|e|format!("{e:?}"))?;
    Ok(s)
}
fn ledger() -> Result<pl::Ledger,String> {
    pl::Ledger::new(&[pl::Pool{id:1,node:1,kind:pl::PoolKind::HostRam,budget:100,
        os_reserve:10,margin:10}],pl::Limits{pools:1,demands:4,candidates:4,jobs:8})
        .map_err(|e|format!("{e:?}"))
}
fn plan(m:Manifest,attempt:u8,job:u64,settings_revision:u64)->i::ReservationPlan {
    i::ReservationPlan {review:i::ReservationReview{attempt:d(attempt),key:m.key,
        catalog_revision:1,settings_revision,pool_snapshot:d(81),plan:d(82),
        scheduler_receipt:d(attempt+10),job,expires_at:112},
        demands:vec![pl::Demand{pool:1,weights:30,kv:10,scratch:5,other:5}]}
}
#[test]
fn catalog_and_flags_are_exact_and_default_off() -> Result<(),String> {
    let m=manifest(Goal::Speed);let mut c=catalog(m)?;
    let s=settings(m,&c,i::Mode::ReviewedUse)?;
    assert_eq!(i::Settings::default().effective(m.key,&c,100,20),i::Mode::Off);
    assert_eq!(s.effective(m.key,&c,100,20),i::Mode::ReviewedUse);
    let mut key=m.key;key.driver=d(99);
    assert_eq!(s.effective(key,&c,100,20),i::Mode::Off);
    assert_eq!(s.effective(m.key,&c,116,20),i::Mode::Off);
    c.replace(1,i::Catalog::new(2,vec![support(m)]).map_err(|e|format!("{e:?}"))?)
        .map_err(|e|format!("{e:?}"))?;
    assert_eq!(s.effective(m.key,&c,100,20),i::Mode::Off);
    Ok(())
}
#[test]
fn upstream_only_is_trial_not_activation() -> Result<(),String> {
    let m=manifest(Goal::Speed);let mut u=support(m);u.support=Support::UpstreamOnly;u.physical=d(0);
    let c=i::Catalog::new(1,vec![u]).map_err(|e|format!("{e:?}"))?;
    assert!(settings(m,&c,i::Mode::ReviewedUse).is_err());
    let s=settings(m,&c,i::Mode::TrialOnly)?;
    assert_eq!(s.effective(m.key,&c,100,20),i::Mode::TrialOnly);
    Ok(())
}
#[test]
fn scheduler_reserves_real_f21_ledger_and_releases_only_after_cleanup() -> Result<(),String> {
    let m=manifest(Goal::Speed);let c=catalog(m)?;let mut s=settings(m,&c,i::Mode::ReviewedUse)?;
    let mut reg=r::Registry::open(Memory::default()).map_err(|e|format!("{e:?}"))?;
    reg.register_speed(d(60),speed(m).map_err(|e|format!("{e:?}"))?).map_err(|e|format!("{e:?}"))?;
    let mut sched=i::Scheduler::new(reg,ledger()?,d(81)).map_err(|e|format!("{e:?}"))?;
    let p=plan(m,60,1,s.revision());
    sched.admit(&c,&s,m,review(m,60,61),&p,100,20).map_err(|e|format!("{e:?}"))?;
    assert_eq!(sched.available(1),Ok(30));
    s.update(1,i::Setting{key:m.key,mode:i::Mode::Off,catalog_revision:1,review:d(83),
        expires_at:120},&c,100,20).map_err(|e|format!("{e:?}"))?;
    assert_eq!(sched.invalidated(&c,&s,100,20),Ok(vec![d(60)]));
    sched.stop(d(60)).map_err(|e|format!("{e:?}"))?;
    let mut clean=i::Cleanup{attempt:d(60),job:1,pool_snapshot:d(81),stable_config:m.stable_config,
        receipt:d(84),physical_released:false};
    assert_eq!(sched.confirm_cleanup(clean),Err(i::Error::Invalid));
    assert_eq!(sched.available(1),Ok(30));
    clean.physical_released=true;
    sched.confirm_cleanup(clean).map_err(|e|format!("{e:?}"))?;
    assert_eq!(sched.available(1),Ok(80));
    Ok(())
}
#[test]
fn scheduler_rejects_insufficient_memory_without_journal_admit() -> Result<(),String> {
    let m=manifest(Goal::Speed);let c=catalog(m)?;let s=settings(m,&c,i::Mode::ReviewedUse)?;
    let mut reg=r::Registry::open(Memory::default()).map_err(|e|format!("{e:?}"))?;
    reg.register_speed(d(60),speed(m).map_err(|e|format!("{e:?}"))?).map_err(|e|format!("{e:?}"))?;
    let mut sched=i::Scheduler::new(reg,ledger()?,d(81)).map_err(|e|format!("{e:?}"))?;
    let mut p=plan(m,60,1,s.revision());p.demands[0].weights=90;
    assert_eq!(sched.admit(&c,&s,m,review(m,60,61),&p,100,20),
        Err(i::Error::Ledger(pl::Error::Insufficient)));
    assert_eq!(sched.entries().map_err(|e|format!("{e:?}"))?[0].state,State::AwaitingReview);
    assert_eq!(sched.available(1),Ok(80));
    Ok(())
}
#[test]
fn scheduler_deterministic_rejection_releases_accounting() -> Result<(),String> {
    let m=manifest(Goal::Speed);let c=catalog(m)?;let s=settings(m,&c,i::Mode::ReviewedUse)?;
    let mut reg=r::Registry::open(Memory::default()).map_err(|e|format!("{e:?}"))?;
    reg.register_speed(d(60),speed(m).map_err(|e|format!("{e:?}"))?).map_err(|e|format!("{e:?}"))?;
    let mut sched=i::Scheduler::new(reg,ledger()?,d(81)).map_err(|e|format!("{e:?}"))?;
    let p=plan(m,60,1,s.revision());let mut bad=review(m,60,61);bad.evidence=d(99);
    assert_eq!(sched.admit(&c,&s,m,bad,&p,100,20),Err(i::Error::Journal(r::Error::Drift)));
    assert_eq!(sched.available(1),Ok(80));
    assert_eq!(sched.admit(&c,&s,m,review(m,60,61),&p,100,20),Err(i::Error::Duplicate));
    Ok(())
}
#[test]
fn rows_filter_scope_and_do_not_mix_capacity_with_speed() -> Result<(),String> {
    let m=manifest(Goal::Capacity);let c=catalog(m)?;let s=settings(m,&c,i::Mode::ReviewedUse)?;
    let mut reg=r::Registry::open(Memory::default()).map_err(|e|format!("{e:?}"))?;
    reg.register_capacity(d(60),capacity(m,shortfall(m),&runs()).map_err(|e|format!("{e:?}"))?)
        .map_err(|e|format!("{e:?}"))?;
    let entries=reg.entries().map_err(|e|format!("{e:?}"))?;
    let rows=i::rows(entries,&c,&s,m.key.scope,100,20,0,10).map_err(|e|format!("{e:?}"))?;
    assert!(matches!(rows[0].metrics,i::Metrics::Capacity{missing_local_bytes:20,..}));
    assert!(i::rows(entries,&c,&s,d(99),100,20,0,10).map_err(|e|format!("{e:?}"))?.is_empty());
    Ok(())
}
fn campaign(m:Manifest,c:&i::Catalog,s:&i::Settings)->Result<w::Campaign,String>{
    let spec=w::Spec{campaign:d(90),manifest:m,repeats:5,work:d(91),
        catalog_revision:c.revision(),settings_revision:s.revision(),deadline:115};
    w::Campaign::new(spec,w::Review{spec,approval:d(92)},c,s,100,20).map_err(|e|format!("{e:?}"))
}
#[test]
fn worklist_alternates_and_capacity_never_fabricates_baseline() -> Result<(),String> {
    let m=manifest(Goal::Speed);let c=catalog(m)?;let s=settings(m,&c,i::Mode::TrialOnly)?;
    let r=campaign(m,&c,&s)?;
    assert_eq!(r.steps().len(),13);
    assert_eq!(r.steps()[2].phase,w::Phase::Baseline(0));
    assert_eq!(r.steps()[4].phase,w::Phase::Candidate(1));
    let m=manifest(Goal::Capacity);let r=campaign(m,&c,&s)?;
    assert_eq!(r.steps().len(),7);
    assert!(!r.steps().iter().any(|s|matches!(s.phase,w::Phase::Baseline(_)|w::Phase::WarmupBaseline)));
    Ok(())
}
#[test]
fn worklist_uncertain_cleanup_blocks_replay_and_reconciles() -> Result<(),String> {
    let m=manifest(Goal::Speed);let c=catalog(m)?;let s=settings(m,&c,i::Mode::TrialOnly)?;
    let mut run=campaign(m,&c,&s)?;
    let step=run.dispatch(&c,&s,m,100,20).map_err(|e|format!("{e:?}"))?;
    assert_eq!(run.dispatch(&c,&s,m,100,20),Err(w::Error::WrongState));
    let receipt=w::Receipt{step,trace:d(93),observed_at:101,elapsed_micros:100,
        completed:true,quality_passed:true,cleanup_confirmed:false};
    assert_eq!(run.finish(receipt,101),Err(w::Error::Unconfirmed));
    assert_eq!(run.state(),w::State::Unknown);
    run.reconcile(step,d(94)).map_err(|e|format!("{e:?}"))?;
    assert_eq!(run.state(),w::State::Cancelled);
    Ok(())
}
#[test]
fn worklist_rejects_wrong_step_and_stops_on_failed_quality() -> Result<(),String> {
    let m=manifest(Goal::Speed);let c=catalog(m)?;let s=settings(m,&c,i::Mode::TrialOnly)?;
    let mut run=campaign(m,&c,&s)?;
    let step=run.dispatch(&c,&s,m,100,20).map_err(|e|format!("{e:?}"))?;
    let mut receipt=w::Receipt{step,trace:d(93),observed_at:101,elapsed_micros:100,
        completed:true,quality_passed:false,cleanup_confirmed:true};
    receipt.step.sequence+=1;
    assert_eq!(run.finish(receipt,101),Err(w::Error::Drift));
    receipt.step=step;run.finish(receipt,101).map_err(|e|format!("{e:?}"))?;
    assert_eq!(run.state(),w::State::Failed);
    Ok(())
}
