use ai_performance::experiments::campaign::{self, capacity as c, registry as r, *};
use ai_performance::experiments::{self, Experiment, Measurement, Strategy, Workload};
use ai_performance::transport::{Digest, Policy, Trial};

fn d(n: u8) -> Digest {
    [n; 32]
}
fn manifest(goal: Goal) -> Manifest {
    Manifest {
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
        goal,
    }
}
fn support(m: Manifest) -> Capability {
    Capability {
        key: m.key,
        support: Support::Physical,
        upstream: d(17),
        physical: d(18),
        observed_at: 95,
    }
}
fn sample(id: u8, elapsed: u64) -> Sample {
    Sample {
        trace: d(id),
        observed_at: 96,
        elapsed_micros: elapsed,
        committed_tokens: 10,
        wire_bytes: 20,
        peak_ram_bytes: 50,
        peak_vram_bytes: 40,
        quality_passed: true,
        cleanup_confirmed: true,
    }
}
fn measurement(m: Manifest, candidate: bool) -> Measurement {
    Measurement {
        trial: Trial {
            scenario: m.scenario,
            variant: if candidate {
                m.key.variant
            } else {
                m.baseline_variant
            },
            evidence: d(if candidate { 19 } else { 20 }),
            observed_at: 96,
            completed: 5,
            attempted: 5,
            elapsed_micros: if candidate { 400 } else { 500 },
            energy_millijoules: Some(50),
            quality_passed: Some(true),
            stability_passed: Some(true),
        },
        workload: Workload::SingleGeneration,
        generated_tokens: 50,
        prefill_wire_bytes: 20,
        decode_wire_bytes: 80,
        prefill_micros: 50,
        decode_micros: 100,
        ttft_p95_micros: 10,
    }
}
fn experiment(m: Manifest) -> Experiment {
    Experiment {
        strategy: Strategy::Layer,
        runtime_supported: Some(true),
        model_compatible: Some(true),
        support_evidence: d(18),
        candidate: measurement(m, true),
    }
}
fn soak(m: Manifest) -> Soak {
    Soak {
        key: m.key,
        scenario: m.scenario,
        trace: d(21),
        observed_at: 97,
        elapsed_micros: MIN_SOAK_MICROS,
        stable: true,
        quality_passed: true,
        cleanup_confirmed: true,
        peak_ram_bytes: 60,
        peak_vram_bytes: 40,
    }
}
fn speed_policy() -> experiments::ExperimentPolicy {
    experiments::ExperimentPolicy {
        comparison: Policy {
            min_runs: 5,
            min_time_gain_bps: 1000,
            max_energy_increase_bps: 0,
            max_age: 20,
        },
        max_ttft_increase_bps: 0,
        require_kv_transfer_gain: true,
    }
}
fn budget() -> Budget {
    Budget {
        ram_bytes: 100,
        vram_bytes: 100,
        wire_bytes_per_token: 3,
        repeats: 5,
        max_age: 20,
        noise_bps: 100,
    }
}
fn pairs() -> Vec<Pair> {
    (0..5)
        .map(|i| Pair {
            baseline: sample(30 + i, 100),
            candidate: sample(40 + i, 80),
        })
        .collect()
}
fn speed(m: Manifest) -> Result<Eligible, campaign::Error> {
    campaign::assess(
        m,
        support(m),
        budget(),
        speed_policy(),
        measurement(m, false),
        experiment(m),
        d(22),
        soak(m),
        &pairs(),
        d(23),
        100,
    )
}
fn shortfall(m: Manifest) -> c::LocalShortfall {
    c::LocalShortfall {
        scenario: m.scenario,
        variant: m.baseline_variant,
        domain: d(50),
        required_bytes: 120,
        safely_available_bytes: 100,
        evidence: d(24),
        observed_at: 95,
    }
}
fn quality(m: Manifest) -> c::QualityReference {
    c::QualityReference {
        scenario: m.scenario,
        model: m.key.model,
        quantization: m.key.quantization,
        corpus: m.quality_corpus,
        evidence: d(25),
        observed_at: 95,
    }
}
fn limits() -> c::Limits {
    c::Limits {
        repeats: 5,
        max_age: 20,
        max_elapsed_micros: 100,
        max_ttft_p95_micros: 20,
        max_wire_bytes_per_token: 3,
        max_energy_millijoules_per_run: Some(10),
        require_kv_transfer_gain: true,
    }
}
fn domains() -> [c::Limit; 2] {
    [
        c::Limit {
            domain: d(51),
            bytes: 100,
        },
        c::Limit {
            domain: d(52),
            bytes: 100,
        },
    ]
}
fn peaks() -> Vec<c::Limit> {
    vec![
        c::Limit {
            domain: d(51),
            bytes: 60,
        },
        c::Limit {
            domain: d(52),
            bytes: 40,
        },
    ]
}
fn runs() -> Vec<c::Run> {
    (0..5)
        .map(|i| c::Run {
            sample: sample(40 + i, 80),
            peaks: peaks(),
            ttft_p95_micros: 10,
            energy_millijoules: Some(10),
        })
        .collect()
}
fn capacity(
    m: Manifest,
    short: c::LocalShortfall,
    runs: &[c::Run],
) -> Result<c::Eligible, campaign::Error> {
    c::assess(
        m,
        support(m),
        short,
        quality(m),
        experiment(m),
        limits(),
        &domains(),
        d(22),
        soak(m),
        &peaks(),
        runs,
        d(23),
        100,
    )
}
#[test]
fn speed_requires_repeated_gain_and_exact_totals() -> Result<(), campaign::Error> {
    let m = manifest(Goal::Speed);
    assert_eq!(speed(m)?.report().candidate_median_micros, 80);
    let mut p = pairs();
    p[0].candidate.elapsed_micros = 100;
    p[1].candidate.elapsed_micros = 60;
    assert!(matches!(
        campaign::assess(
            m,
            support(m),
            budget(),
            speed_policy(),
            measurement(m, false),
            experiment(m),
            d(22),
            soak(m),
            &p,
            d(23),
            100
        ),
        Err(campaign::Error::NoiseOrPerformance)
    ));
    p[1].candidate.elapsed_micros = 59;
    assert!(matches!(
        campaign::assess(
            m,
            support(m),
            budget(),
            speed_policy(),
            measurement(m, false),
            experiment(m),
            d(22),
            soak(m),
            &p,
            d(23),
            100
        ),
        Err(campaign::Error::WorkMismatch)
    ));
    Ok(())
}
#[test]
fn speed_rejects_repeated_trace_and_stale_soak() {
    let m = manifest(Goal::Speed);
    let mut p = pairs();
    p[1].baseline.trace = p[0].baseline.trace;
    assert!(matches!(
        campaign::assess(
            m,
            support(m),
            budget(),
            speed_policy(),
            measurement(m, false),
            experiment(m),
            d(22),
            soak(m),
            &p,
            d(23),
            100
        ),
        Err(campaign::Error::DuplicateEvidence)
    ));
    let mut s = soak(m);
    s.observed_at = 79;
    assert!(matches!(
        campaign::assess(
            m,
            support(m),
            budget(),
            speed_policy(),
            measurement(m, false),
            experiment(m),
            d(22),
            s,
            &pairs(),
            d(23),
            100
        ),
        Err(campaign::Error::Stale)
    ));
}
#[test]
fn capacity_reports_shortfall_without_fabricated_speed() -> Result<(), campaign::Error> {
    let m = manifest(Goal::Capacity);
    let a = capacity(m, shortfall(m), &runs())?.report();
    assert_eq!(a.missing_local_bytes, 20);
    assert_eq!(a.committed_tokens, 50);
    assert_eq!(a.total_energy_millijoules, Some(50));
    assert!(matches!(
        speed(m),
        Err(campaign::Error::CapacityNeedsSeparateBaseline)
    ));
    Ok(())
}
#[test]
fn capacity_requires_local_shortfall_and_full_domain_evidence() {
    let m = manifest(Goal::Capacity);
    let mut short = shortfall(m);
    short.safely_available_bytes = 120;
    assert!(matches!(
        capacity(m, short, &runs()),
        Err(campaign::Error::CapacityNeedsSeparateBaseline)
    ));
    let mut rr = runs();
    rr[0].peaks[1].bytes = 101;
    assert!(matches!(
        capacity(m, shortfall(m), &rr),
        Err(campaign::Error::BudgetExceeded)
    ));
    rr[0].peaks.pop();
    assert!(matches!(
        capacity(m, shortfall(m), &rr),
        Err(campaign::Error::WorkMismatch)
    ));
}
#[test]
fn capacity_rejects_missing_energy_under_budget_and_duplicate_trace() {
    let m = manifest(Goal::Capacity);
    let mut rr = runs();
    rr[0].energy_millijoules = None;
    assert!(matches!(
        capacity(m, shortfall(m), &rr),
        Err(campaign::Error::BudgetExceeded)
    ));
    rr = runs();
    rr[1].sample.trace = rr[0].sample.trace;
    assert!(matches!(
        capacity(m, shortfall(m), &rr),
        Err(campaign::Error::DuplicateEvidence)
    ));
}
#[derive(Default)]
struct Memory {
    events: Vec<r::Event>,
    uncertain: bool,
}
impl r::Store for Memory {
    fn load(&mut self, max: usize) -> Result<Vec<r::Event>, r::StoreError> {
        if self.events.len() > max {
            return Err(r::StoreError::Corrupt);
        }
        Ok(self.events.clone())
    }
    fn append(&mut self, expected: u64, e: r::Event) -> Result<(), r::StoreError> {
        if self.events.len() as u64 != expected {
            return Err(r::StoreError::Conflict);
        }
        self.events.push(e);
        if self.uncertain {
            return Err(r::StoreError::Uncertain);
        }
        Ok(())
    }
}
fn review(m: Manifest, attempt: u8, approval: u8) -> Review {
    Review {
        manifest: m,
        evidence: d(23),
        attempt: d(attempt),
        approval: d(approval),
        expires_at: 110,
    }
}
#[test]
fn journal_defaults_off_and_consumes_review() -> Result<(), String> {
    let m = manifest(Goal::Speed);
    let mut reg = r::Registry::open(Memory::default()).map_err(|e| format!("{e:?}"))?;
    reg.register_speed(d(60), speed(m).map_err(|e| format!("{e:?}"))?)
        .map_err(|e| format!("{e:?}"))?;
    assert_eq!(
        reg.admit(review(m, 60, 61), m, support(m), d(62), false, 100),
        Err(r::Error::Disabled)
    );
    assert_eq!(
        reg.admit(review(m, 60, 61), m, support(m), d(62), true, 99),
        Err(r::Error::Expired)
    );
    let permit = reg
        .admit(review(m, 60, 61), m, support(m), d(62), true, 100)
        .map_err(|e| format!("{e:?}"))?;
    assert_eq!(permit.scheduler_receipt(), d(62));
    assert_eq!(
        reg.admit(review(m, 60, 61), m, support(m), d(62), true, 100),
        Err(r::Error::WrongState)
    );
    Ok(())
}
#[test]
fn journal_restart_quarantines_and_never_reissues_permit() -> Result<(), String> {
    let m = manifest(Goal::Speed);
    let mut reg = r::Registry::open(Memory::default()).map_err(|e| format!("{e:?}"))?;
    reg.register_speed(d(60), speed(m).map_err(|e| format!("{e:?}"))?)
        .map_err(|e| format!("{e:?}"))?;
    reg.admit(review(m, 60, 61), m, support(m), d(62), true, 100)
        .map_err(|e| format!("{e:?}"))?;
    let mut reg = r::Registry::open(reg.into_store()).map_err(|e| format!("{e:?}"))?;
    assert_eq!(
        reg.entries().map_err(|e| format!("{e:?}"))?[0].state,
        State::Unknown
    );
    reg.register_speed(d(63), speed(m).map_err(|e| format!("{e:?}"))?)
        .map_err(|e| format!("{e:?}"))?;
    assert_eq!(
        reg.admit(review(m, 63, 64), m, support(m), d(65), true, 100),
        Err(r::Error::Busy)
    );
    assert_eq!(
        reg.confirm_rollback(d(60), m.stable_config, d(66), false),
        Err(r::Error::Invalid)
    );
    reg.confirm_rollback(d(60), m.stable_config, d(66), true)
        .map_err(|e| format!("{e:?}"))?;
    reg.admit(review(m, 63, 64), m, support(m), d(65), true, 100)
        .map_err(|e| format!("{e:?}"))?;
    Ok(())
}
#[test]
fn journal_ambiguous_write_requires_reload() -> Result<(), String> {
    let m = manifest(Goal::Capacity);
    let mut reg = r::Registry::open(Memory {
        events: vec![],
        uncertain: true,
    })
    .map_err(|e| format!("{e:?}"))?;
    assert_eq!(
        reg.register_capacity(
            d(60),
            capacity(m, shortfall(m), &runs()).map_err(|e| format!("{e:?}"))?
        ),
        Err(r::Error::Storage(r::StoreError::Uncertain))
    );
    assert_eq!(reg.entries(), Err(r::Error::ReloadRequired));
    let mut store = reg.into_store();
    store.uncertain = false;
    let reg = r::Registry::open(store).map_err(|e| format!("{e:?}"))?;
    assert_eq!(
        reg.entries().map_err(|e| format!("{e:?}"))?[0].state,
        State::AwaitingReview
    );
    Ok(())
}
#[test]
fn journal_discard_is_terminal_and_replay_rejects_corruption() -> Result<(), String> {
    let m = manifest(Goal::Speed);
    let mut reg = r::Registry::open(Memory::default()).map_err(|e| format!("{e:?}"))?;
    reg.record_discard(d(60), m, d(23), r::DiscardReason::Performance)
        .map_err(|e| format!("{e:?}"))?;
    assert_eq!(
        reg.admit(review(m, 60, 61), m, support(m), d(62), true, 100),
        Err(r::Error::WrongState)
    );
    let mut store = reg.into_store();
    store.events[0].revision = 2;
    assert!(matches!(r::Registry::open(store), Err(r::Error::Corrupt)));
    Ok(())
}

use ai_performance::experiments::campaign::{integration as i, runner as w};
use ai_performance::planning as pl;

fn catalog(m: Manifest) -> Result<i::Catalog, String> {
    i::Catalog::new(1, vec![support(m)]).map_err(|e| format!("{e:?}"))
}
fn settings(m: Manifest, c: &i::Catalog, mode: i::Mode) -> Result<i::Settings, String> {
    let mut s = i::Settings::default();
    s.update(
        0,
        i::Setting {
            key: m.key,
            mode,
            catalog_revision: c.revision(),
            review: d(80),
            expires_at: 120,
        },
        c,
        100,
        20,
    )
    .map_err(|e| format!("{e:?}"))?;
    Ok(s)
}
fn ledger() -> Result<pl::Ledger, String> {
    pl::Ledger::new(
        &[pl::Pool {
            id: 1,
            node: 1,
            kind: pl::PoolKind::HostRam,
            budget: 100,
            os_reserve: 10,
            margin: 10,
        }],
        pl::Limits {
            pools: 1,
            demands: 4,
            candidates: 4,
            jobs: 8,
        },
    )
    .map_err(|e| format!("{e:?}"))
}
fn plan(m: Manifest, attempt: u8, job: u64, settings_revision: u64) -> i::ReservationPlan {
    i::ReservationPlan {
        review: i::ReservationReview {
            attempt: d(attempt),
            key: m.key,
            catalog_revision: 1,
            settings_revision,
            pool_snapshot: d(81),
            plan: d(82),
            scheduler_receipt: d(attempt + 10),
            job,
            expires_at: 112,
        },
        demands: vec![pl::Demand {
            pool: 1,
            weights: 30,
            kv: 10,
            scratch: 5,
            other: 5,
        }],
    }
}
#[test]
fn catalog_and_flags_are_exact_and_default_off() -> Result<(), String> {
    let m = manifest(Goal::Speed);
    let mut c = catalog(m)?;
    let s = settings(m, &c, i::Mode::ReviewedUse)?;
    assert_eq!(
        i::Settings::default().effective(m.key, &c, 100, 20),
        i::Mode::Off
    );
    assert_eq!(s.effective(m.key, &c, 100, 20), i::Mode::ReviewedUse);
    let mut key = m.key;
    key.driver = d(99);
    assert_eq!(s.effective(key, &c, 100, 20), i::Mode::Off);
    assert_eq!(s.effective(m.key, &c, 116, 20), i::Mode::Off);
    c.replace(
        1,
        i::Catalog::new(2, vec![support(m)]).map_err(|e| format!("{e:?}"))?,
    )
    .map_err(|e| format!("{e:?}"))?;
    assert_eq!(s.effective(m.key, &c, 100, 20), i::Mode::Off);
    Ok(())
}
#[test]
fn upstream_only_is_trial_not_activation() -> Result<(), String> {
    let m = manifest(Goal::Speed);
    let mut u = support(m);
    u.support = Support::UpstreamOnly;
    u.physical = d(0);
    let c = i::Catalog::new(1, vec![u]).map_err(|e| format!("{e:?}"))?;
    assert!(settings(m, &c, i::Mode::ReviewedUse).is_err());
    let s = settings(m, &c, i::Mode::TrialOnly)?;
    assert_eq!(s.effective(m.key, &c, 100, 20), i::Mode::TrialOnly);
    Ok(())
}
#[test]
fn legacy_scheduler_and_driver_refuse_unbound_hybrid_or_tensor() -> Result<(), String> {
    for kind in [Kind::HybridPlacement, Kind::Tensor] {
        let mut m = manifest(Goal::Capacity);
        m.key.kind = kind;
        let c = catalog(m)?;
        let s = settings(m, &c, i::Mode::ReviewedUse)?;
        let reg = r::Registry::open(Memory::default()).map_err(|e| format!("{e:?}"))?;
        let mut sched = i::Scheduler::new(reg, ledger()?, d(81)).map_err(|e| format!("{e:?}"))?;
        let p = plan(m, 60, 1, s.revision());
        assert_eq!(
            sched.admit(&c, &s, m, review(m, 60, 61), &p, 100, 20),
            Err(i::Error::Unsupported)
        );
        assert_eq!(sched.available(1), Ok(80));
        let s = settings(m, &c, i::Mode::TrialOnly)?;
        assert!(matches!(
            ad::Driver::new(
                FixtureAdapter {
                    unknown: false,
                    no_effect: false,
                    wrong: false,
                },
                campaign(m, &c, &s)?,
            ),
            Err(ad::Error::Invalid)
        ));
    }
    Ok(())
}
#[test]
fn scheduler_reserves_real_f21_ledger_and_releases_only_after_cleanup() -> Result<(), String> {
    let m = manifest(Goal::Speed);
    let c = catalog(m)?;
    let mut s = settings(m, &c, i::Mode::ReviewedUse)?;
    let mut reg = r::Registry::open(Memory::default()).map_err(|e| format!("{e:?}"))?;
    reg.register_speed(d(60), speed(m).map_err(|e| format!("{e:?}"))?)
        .map_err(|e| format!("{e:?}"))?;
    let mut sched = i::Scheduler::new(reg, ledger()?, d(81)).map_err(|e| format!("{e:?}"))?;
    let p = plan(m, 60, 1, s.revision());
    sched
        .admit(&c, &s, m, review(m, 60, 61), &p, 100, 20)
        .map_err(|e| format!("{e:?}"))?;
    assert_eq!(sched.available(1), Ok(30));
    s.update(
        1,
        i::Setting {
            key: m.key,
            mode: i::Mode::Off,
            catalog_revision: 1,
            review: d(83),
            expires_at: 120,
        },
        &c,
        100,
        20,
    )
    .map_err(|e| format!("{e:?}"))?;
    assert_eq!(sched.invalidated(&c, &s, 100, 20), Ok(vec![d(60)]));
    sched.stop(d(60)).map_err(|e| format!("{e:?}"))?;
    let mut clean = i::Cleanup {
        attempt: d(60),
        job: 1,
        pool_snapshot: d(81),
        stable_config: m.stable_config,
        receipt: d(84),
        physical_released: false,
    };
    assert_eq!(sched.confirm_cleanup(clean), Err(i::Error::Invalid));
    assert_eq!(sched.available(1), Ok(30));
    clean.physical_released = true;
    sched.confirm_cleanup(clean).map_err(|e| format!("{e:?}"))?;
    assert_eq!(sched.available(1), Ok(80));
    Ok(())
}
#[test]
fn scheduler_rejects_insufficient_memory_without_journal_admit() -> Result<(), String> {
    let m = manifest(Goal::Speed);
    let c = catalog(m)?;
    let s = settings(m, &c, i::Mode::ReviewedUse)?;
    let mut reg = r::Registry::open(Memory::default()).map_err(|e| format!("{e:?}"))?;
    reg.register_speed(d(60), speed(m).map_err(|e| format!("{e:?}"))?)
        .map_err(|e| format!("{e:?}"))?;
    let mut sched = i::Scheduler::new(reg, ledger()?, d(81)).map_err(|e| format!("{e:?}"))?;
    let mut p = plan(m, 60, 1, s.revision());
    p.demands[0].weights = 90;
    assert_eq!(
        sched.admit(&c, &s, m, review(m, 60, 61), &p, 100, 20),
        Err(i::Error::Ledger(pl::Error::Insufficient))
    );
    assert_eq!(
        sched.entries().map_err(|e| format!("{e:?}"))?[0].state,
        State::AwaitingReview
    );
    assert_eq!(sched.available(1), Ok(80));
    Ok(())
}
#[test]
fn scheduler_deterministic_rejection_releases_accounting() -> Result<(), String> {
    let m = manifest(Goal::Speed);
    let c = catalog(m)?;
    let s = settings(m, &c, i::Mode::ReviewedUse)?;
    let mut reg = r::Registry::open(Memory::default()).map_err(|e| format!("{e:?}"))?;
    reg.register_speed(d(60), speed(m).map_err(|e| format!("{e:?}"))?)
        .map_err(|e| format!("{e:?}"))?;
    let mut sched = i::Scheduler::new(reg, ledger()?, d(81)).map_err(|e| format!("{e:?}"))?;
    let p = plan(m, 60, 1, s.revision());
    let mut bad = review(m, 60, 61);
    bad.evidence = d(99);
    assert_eq!(
        sched.admit(&c, &s, m, bad, &p, 100, 20),
        Err(i::Error::Journal(r::Error::Drift))
    );
    assert_eq!(sched.available(1), Ok(80));
    assert_eq!(
        sched.admit(&c, &s, m, review(m, 60, 61), &p, 100, 20),
        Err(i::Error::Duplicate)
    );
    Ok(())
}
#[test]
fn rows_filter_scope_and_do_not_mix_capacity_with_speed() -> Result<(), String> {
    let m = manifest(Goal::Capacity);
    let c = catalog(m)?;
    let s = settings(m, &c, i::Mode::ReviewedUse)?;
    let mut reg = r::Registry::open(Memory::default()).map_err(|e| format!("{e:?}"))?;
    reg.register_capacity(
        d(60),
        capacity(m, shortfall(m), &runs()).map_err(|e| format!("{e:?}"))?,
    )
    .map_err(|e| format!("{e:?}"))?;
    let entries = reg.entries().map_err(|e| format!("{e:?}"))?;
    let rows =
        i::rows(entries, &c, &s, m.key.scope, 100, 20, 0, 10).map_err(|e| format!("{e:?}"))?;
    assert!(matches!(
        rows[0].metrics,
        i::Metrics::Capacity {
            missing_local_bytes: 20,
            ..
        }
    ));
    assert!(
        i::rows(entries, &c, &s, d(99), 100, 20, 0, 10)
            .map_err(|e| format!("{e:?}"))?
            .is_empty()
    );
    Ok(())
}
fn campaign(m: Manifest, c: &i::Catalog, s: &i::Settings) -> Result<w::Campaign, String> {
    let spec = w::Spec {
        campaign: d(90),
        manifest: m,
        repeats: 5,
        work: d(91),
        catalog_revision: c.revision(),
        settings_revision: s.revision(),
        deadline: 115,
    };
    w::Campaign::new(
        spec,
        w::Review {
            spec,
            approval: d(92),
        },
        c,
        s,
        100,
        20,
    )
    .map_err(|e| format!("{e:?}"))
}
#[test]
fn worklist_alternates_and_capacity_never_fabricates_baseline() -> Result<(), String> {
    let m = manifest(Goal::Speed);
    let c = catalog(m)?;
    let s = settings(m, &c, i::Mode::TrialOnly)?;
    let r = campaign(m, &c, &s)?;
    assert_eq!(r.steps().len(), 13);
    assert_eq!(r.steps()[2].phase, w::Phase::Baseline(0));
    assert_eq!(r.steps()[4].phase, w::Phase::Candidate(1));
    let m = manifest(Goal::Capacity);
    let r = campaign(m, &c, &s)?;
    assert_eq!(r.steps().len(), 7);
    assert!(
        !r.steps()
            .iter()
            .any(|s| matches!(s.phase, w::Phase::Baseline(_) | w::Phase::WarmupBaseline))
    );
    Ok(())
}
#[test]
fn worklist_uncertain_cleanup_blocks_replay_and_reconciles() -> Result<(), String> {
    let m = manifest(Goal::Speed);
    let c = catalog(m)?;
    let s = settings(m, &c, i::Mode::TrialOnly)?;
    let mut run = campaign(m, &c, &s)?;
    let step = run
        .dispatch(&c, &s, m, 100, 20)
        .map_err(|e| format!("{e:?}"))?;
    assert_eq!(run.dispatch(&c, &s, m, 100, 20), Err(w::Error::WrongState));
    let receipt = w::Receipt {
        step,
        trace: d(93),
        observed_at: 101,
        elapsed_micros: 100,
        completed: true,
        quality_passed: true,
        cleanup_confirmed: false,
    };
    assert_eq!(run.finish(receipt, 101), Err(w::Error::Unconfirmed));
    assert_eq!(run.state(), w::State::Unknown);
    run.reconcile(step, d(94)).map_err(|e| format!("{e:?}"))?;
    assert_eq!(run.state(), w::State::Cancelled);
    Ok(())
}
#[test]
fn worklist_rejects_wrong_step_and_stops_on_failed_quality() -> Result<(), String> {
    let m = manifest(Goal::Speed);
    let c = catalog(m)?;
    let s = settings(m, &c, i::Mode::TrialOnly)?;
    let mut run = campaign(m, &c, &s)?;
    let step = run
        .dispatch(&c, &s, m, 100, 20)
        .map_err(|e| format!("{e:?}"))?;
    let mut receipt = w::Receipt {
        step,
        trace: d(93),
        observed_at: 101,
        elapsed_micros: 100,
        completed: true,
        quality_passed: false,
        cleanup_confirmed: true,
    };
    receipt.step.sequence += 1;
    assert_eq!(run.finish(receipt, 101), Err(w::Error::Drift));
    receipt.step = step;
    run.finish(receipt, 101).map_err(|e| format!("{e:?}"))?;
    assert_eq!(run.state(), w::State::Failed);
    Ok(())
}

use ai_performance::experiments::campaign::{adapter as ad, collector as col};

struct Verifier(bool);
impl col::Verify for Verifier {
    fn verify(&mut self, _: &col::Bundle, _: &[col::Raw]) -> bool {
        self.0
    }
}
fn raw_for(step: w::Step, id: u8, at: u64) -> col::Raw {
    let baseline = matches!(step.phase, w::Phase::Baseline(_) | w::Phase::WarmupBaseline);
    let elapsed = if step.phase == w::Phase::Soak {
        MIN_SOAK_MICROS
    } else if baseline {
        100
    } else {
        80
    };
    let candidate = matches!(step.phase, w::Phase::Candidate(_) | w::Phase::Soak);
    col::Raw {
        receipt: w::Receipt {
            step,
            trace: d(id),
            observed_at: at,
            elapsed_micros: elapsed,
            completed: true,
            quality_passed: true,
            cleanup_confirmed: true,
        },
        actual_variant: step.variant,
        counter_scope: d(5),
        placement_evidence: d(6),
        quality_evidence: d(7),
        committed_tokens: 10,
        prefill_wire_bytes: 4,
        decode_wire_bytes: 16,
        prefill_micros: 10,
        decode_micros: 20,
        ttft_samples_micros: vec![10; 20],
        peak_ram_bytes: 50,
        peak_vram_bytes: 40,
        peaks: peaks(),
        energy_millijoules: Some(10),
        strategy: if candidate {
            Some(Strategy::Layer)
        } else {
            None
        },
        strategy_evidence: if candidate { Some(d(id + 50)) } else { None },
    }
}
fn completed(m: Manifest) -> Result<(w::Campaign, Vec<col::Raw>), String> {
    let c = catalog(m)?;
    let s = settings(m, &c, i::Mode::TrialOnly)?;
    let mut run = campaign(m, &c, &s)?;
    let mut raw = Vec::new();
    while run.state() == w::State::Ready {
        let step = run
            .dispatch(&c, &s, m, 100, 20)
            .map_err(|e| format!("{e:?}"))?;
        let r = raw_for(step, 100 + step.sequence as u8, 100);
        run.finish(r.receipt, 100).map_err(|e| format!("{e:?}"))?;
        raw.push(r);
    }
    Ok((run, raw))
}
fn bundle(m: Manifest) -> col::Bundle {
    col::Bundle {
        campaign: d(90),
        manifest: m,
        workload: Workload::SingleGeneration,
        support: support(m),
        baseline_aggregate: if m.goal == Goal::Speed {
            Some(d(20))
        } else {
            None
        },
        candidate_aggregate: d(19),
        evidence: d(23),
    }
}
fn collection_policy() -> col::CollectionPolicy {
    col::CollectionPolicy {
        min_ttft_samples: 20,
        max_age: 20,
    }
}
#[test]
fn raw_collector_derives_speed_and_pooled_ttft() -> Result<(), String> {
    let m = manifest(Goal::Speed);
    let (run, mut raw) = completed(m)?;
    let idx = raw
        .iter()
        .position(|r| r.receipt.step.phase == w::Phase::Candidate(0))
        .ok_or("missing candidate")?;
    raw[idx].ttft_samples_micros = vec![5; 20];
    let collected = col::collect(
        &run,
        bundle(m),
        &raw,
        collection_policy(),
        &mut Verifier(true),
        100,
    )
    .map_err(|e| format!("{e:?}"))?;
    assert_eq!(collected.candidate().candidate.generated_tokens, 50);
    assert_eq!(collected.candidate().candidate.ttft_p95_micros, 10);
    assert_eq!(collected.pairs().len(), 5);
    let eligible = collected
        .assess_speed(budget(), speed_policy(), 100)
        .map_err(|e| format!("{e:?}"))?;
    assert_eq!(eligible.report().candidate_median_micros, 80);
    Ok(())
}
#[test]
fn raw_collector_capacity_has_no_synthetic_baseline() -> Result<(), String> {
    let m = manifest(Goal::Capacity);
    let (run, raw) = completed(m)?;
    let collected = col::collect(
        &run,
        bundle(m),
        &raw,
        collection_policy(),
        &mut Verifier(true),
        100,
    )
    .map_err(|e| format!("{e:?}"))?;
    assert!(collected.baseline().is_none());
    let eligible = collected
        .assess_capacity(shortfall(m), quality(m), limits(), &domains(), 100)
        .map_err(|e| format!("{e:?}"))?;
    assert_eq!(eligible.report().missing_local_bytes, 20);
    Ok(())
}
#[test]
fn raw_collector_rejects_tampering_and_unverified_bundle() -> Result<(), String> {
    let m = manifest(Goal::Speed);
    let (run, mut raw) = completed(m)?;
    assert!(matches!(
        col::collect(
            &run,
            bundle(m),
            &raw,
            collection_policy(),
            &mut Verifier(false),
            100
        ),
        Err(col::Error::Unauthenticated)
    ));
    raw[0].receipt.elapsed_micros += 1;
    assert!(matches!(
        col::collect(
            &run,
            bundle(m),
            &raw,
            collection_policy(),
            &mut Verifier(true),
            100
        ),
        Err(col::Error::Drift)
    ));
    Ok(())
}
#[test]
fn raw_collector_requires_samples_and_strategy_receipts() -> Result<(), String> {
    let m = manifest(Goal::Speed);
    let (run, mut raw) = completed(m)?;
    let idx = raw
        .iter()
        .position(|r| r.receipt.step.phase == w::Phase::Candidate(0))
        .ok_or("missing candidate")?;
    raw[idx].ttft_samples_micros.pop();
    assert!(matches!(
        col::collect(
            &run,
            bundle(m),
            &raw,
            collection_policy(),
            &mut Verifier(true),
            100
        ),
        Err(col::Error::InsufficientSamples)
    ));
    raw[idx].ttft_samples_micros.push(10);
    raw[idx].strategy = None;
    assert!(matches!(
        col::collect(
            &run,
            bundle(m),
            &raw,
            collection_policy(),
            &mut Verifier(true),
            100
        ),
        Err(col::Error::Strategy)
    ));
    Ok(())
}
#[test]
fn raw_collector_preserves_unknown_energy() -> Result<(), String> {
    let m = manifest(Goal::Speed);
    let (run, mut raw) = completed(m)?;
    let idx = raw
        .iter()
        .position(|r| r.receipt.step.phase == w::Phase::Candidate(0))
        .ok_or("missing candidate")?;
    raw[idx].energy_millijoules = None;
    assert!(matches!(
        col::collect(
            &run,
            bundle(m),
            &raw,
            collection_policy(),
            &mut Verifier(true),
            100
        ),
        Err(col::Error::Drift)
    ));
    for r in &mut raw {
        r.energy_millijoules = None;
    }
    let collected = col::collect(
        &run,
        bundle(m),
        &raw,
        collection_policy(),
        &mut Verifier(true),
        100,
    )
    .map_err(|e| format!("{e:?}"))?;
    let eligible = collected
        .assess_speed(budget(), speed_policy(), 100)
        .map_err(|e| format!("{e:?}"))?;
    assert_eq!(eligible.report().comparison.energy_millijoules, None);
    Ok(())
}
struct FixtureAdapter {
    unknown: bool,
    no_effect: bool,
    wrong: bool,
}
impl ad::Adapter for FixtureAdapter {
    fn start(&mut self, step: w::Step, reservation: Digest) -> Result<ad::Ticket, ad::StartError> {
        if self.no_effect {
            return Err(ad::StartError::NoEffect);
        }
        if self.unknown {
            return Err(ad::StartError::Unknown);
        }
        Ok(ad::Ticket {
            step,
            execution: d(70),
            reservation,
        })
    }
    fn poll(&mut self, t: ad::Ticket) -> ad::Poll {
        let mut r = raw_for(t.step, 100 + t.step.sequence as u8, 100);
        if self.wrong {
            r.receipt.step.sequence += 1;
        }
        ad::Poll::Finished(Box::new(r))
    }
    fn request_stop(&mut self, _: ad::Ticket) {}
}
#[test]
fn driver_collects_one_step_at_a_time() -> Result<(), String> {
    let m = manifest(Goal::Speed);
    let c = catalog(m)?;
    let s = settings(m, &c, i::Mode::TrialOnly)?;
    let mut driver = ad::Driver::new(
        FixtureAdapter {
            unknown: false,
            no_effect: false,
            wrong: false,
        },
        campaign(m, &c, &s)?,
    )
    .map_err(|e| format!("{e:?}"))?;
    driver
        .start(&c, &s, m, d(71), 100, 20)
        .map_err(|e| format!("{e:?}"))?;
    assert_eq!(
        driver.start(&c, &s, m, d(71), 100, 20),
        Err(ad::Error::Busy)
    );
    assert_eq!(driver.poll(100), Ok(true));
    assert_eq!(driver.raw().len(), 1);
    assert_eq!(driver.campaign().state(), w::State::Ready);
    Ok(())
}
#[test]
fn driver_pending_clock_regression_and_expiry_fence_before_poll() -> Result<(), String> {
    use std::cell::Cell;
    struct Pending<'a> {
        polls: &'a Cell<u32>,
        stops: &'a Cell<u32>,
    }
    impl ad::Adapter for Pending<'_> {
        fn start(&mut self, step: w::Step, reservation: Digest) -> Result<ad::Ticket, ad::StartError> {
            Ok(ad::Ticket {
                step,
                reservation,
                execution: d(70),
            })
        }
        fn poll(&mut self, _: ad::Ticket) -> ad::Poll {
            self.polls.set(self.polls.get() + 1);
            ad::Poll::Pending
        }
        fn request_stop(&mut self, _: ad::Ticket) {
            self.stops.set(self.stops.get() + 1);
        }
    }
    for rejected_at in [100, 115] {
        let m = manifest(Goal::Speed);
        let c = catalog(m)?;
        let s = settings(m, &c, i::Mode::TrialOnly)?;
        let polls = Cell::new(0);
        let stops = Cell::new(0);
        let mut driver = ad::Driver::new(
            Pending {
                polls: &polls,
                stops: &stops,
            },
            campaign(m, &c, &s)?,
        )
        .map_err(|e| format!("{e:?}"))?;
        driver
            .start(&c, &s, m, d(71), 100, 20)
            .map_err(|e| format!("{e:?}"))?;
        assert_eq!(driver.poll(101), Ok(false));
        assert_eq!(
            driver.poll(rejected_at),
            Err(ad::Error::Runner(w::Error::Expired))
        );
        assert_eq!(polls.get(), 1);
        assert_eq!(stops.get(), 1);
        assert_eq!(driver.campaign().state(), w::State::Unknown);
        assert!(driver.raw().is_empty());
        assert_eq!(driver.poll(102), Err(ad::Error::Unknown));
    }
    Ok(())
}

#[test]
fn driver_unknown_start_does_not_retry() -> Result<(), String> {
    let m = manifest(Goal::Speed);
    let c = catalog(m)?;
    let s = settings(m, &c, i::Mode::TrialOnly)?;
    let mut driver = ad::Driver::new(
        FixtureAdapter {
            unknown: true,
            no_effect: false,
            wrong: false,
        },
        campaign(m, &c, &s)?,
    )
    .map_err(|e| format!("{e:?}"))?;
    let step = driver.campaign().steps()[0];
    assert_eq!(
        driver.start(&c, &s, m, d(71), 100, 20),
        Err(ad::Error::Unknown)
    );
    assert_eq!(
        driver.start(&c, &s, m, d(72), 100, 20),
        Err(ad::Error::Unknown)
    );
    driver
        .reconcile(step, d(73))
        .map_err(|e| format!("{e:?}"))?;
    assert_eq!(driver.campaign().state(), w::State::Cancelled);
    Ok(())
}
#[test]
fn driver_confirmed_no_effect_and_wrong_receipt_are_distinct() -> Result<(), String> {
    let m = manifest(Goal::Speed);
    let c = catalog(m)?;
    let s = settings(m, &c, i::Mode::TrialOnly)?;
    let mut driver = ad::Driver::new(
        FixtureAdapter {
            unknown: false,
            no_effect: true,
            wrong: false,
        },
        campaign(m, &c, &s)?,
    )
    .map_err(|e| format!("{e:?}"))?;
    assert_eq!(
        driver.start(&c, &s, m, d(71), 100, 20),
        Err(ad::Error::Invalid)
    );
    assert_eq!(driver.campaign().state(), w::State::Cancelled);
    let mut driver = ad::Driver::new(
        FixtureAdapter {
            unknown: false,
            no_effect: false,
            wrong: true,
        },
        campaign(m, &c, &s)?,
    )
    .map_err(|e| format!("{e:?}"))?;
    driver
        .start(&c, &s, m, d(71), 100, 20)
        .map_err(|e| format!("{e:?}"))?;
    assert_eq!(driver.poll(100), Err(ad::Error::Drift));
    assert_eq!(driver.campaign().state(), w::State::Unknown);
    assert!(driver.raw().is_empty());
    Ok(())
}

use ai_performance::experiments::campaign::codec as cod;
struct Authority(bool);
impl cod::Authority for Authority {
    fn authorize(
        &mut self,
        _: Digest,
        _: Digest,
        _: Digest,
        _: &col::Bundle,
        _: &[col::Raw],
    ) -> bool {
        self.0
    }
}
#[test]
fn canonical_evidence_checks_bytes_scope_and_authority() -> Result<(), String> {
    let m = manifest(Goal::Speed);
    let (run, raw) = completed(m)?;
    let (b, bytes) = cod::seal_bundle(bundle(m), &raw).map_err(|e| format!("{e:?}"))?;
    let mut verifier = cod::CasVerifier::new(
        m.key.scope,
        b.evidence,
        d(98),
        bytes.clone(),
        Authority(true),
    )
    .map_err(|e| format!("{e:?}"))?;
    let collected = col::collect(&run, b, &raw, collection_policy(), &mut verifier, 100)
        .map_err(|e| format!("{e:?}"))?;
    assert_eq!(collected.candidate().candidate.generated_tokens, 50);
    let mut changed = raw.clone();
    changed[0].quality_evidence = d(99);
    assert!(matches!(
        col::collect(&run, b, &changed, collection_policy(), &mut verifier, 100),
        Err(col::Error::Unauthenticated)
    ));
    assert!(matches!(
        cod::CasVerifier::new(d(99), b.evidence, d(98), bytes.clone(), Authority(true)),
        Err(cod::Error::Scope)
    ));
    let mut verifier =
        cod::CasVerifier::new(m.key.scope, b.evidence, d(98), bytes, Authority(false))
            .map_err(|e| format!("{e:?}"))?;
    assert!(matches!(
        col::collect(&run, b, &raw, collection_policy(), &mut verifier, 100),
        Err(col::Error::Unauthenticated)
    ));
    Ok(())
}
#[test]
fn canonical_journal_rejects_noncanonical_and_wrong_scope() -> Result<(), String> {
    let m = manifest(Goal::Speed);
    let event = r::Event {
        version: r::JOURNAL_VERSION,
        revision: 1,
        action: r::Action::Register {
            attempt: d(60),
            decision: r::Decision::Discarded {
                manifest: m,
                evidence: d(23),
                reason: r::DiscardReason::Quality,
            },
        },
    };
    let bytes = cod::encode_event(m.key.scope, event).map_err(|e| format!("{e:?}"))?;
    assert_eq!(
        cod::decode_event(m.key.scope, &bytes, cod::hash(&bytes)),
        Ok(event)
    );
    assert_eq!(
        cod::decode_event(d(99), &bytes, cod::hash(&bytes)),
        Err(cod::Error::Scope)
    );
    assert_eq!(
        cod::decode_event(m.key.scope, &bytes, d(99)),
        Err(cod::Error::Integrity)
    );
    let mut changed = bytes;
    changed.push(b' ');
    assert_eq!(
        cod::decode_event(m.key.scope, &changed, cod::hash(&changed)),
        Err(cod::Error::NonCanonical)
    );
    Ok(())
}
#[test]
fn persisted_settings_restore_off_and_keep_revision() -> Result<(), String> {
    let m = manifest(Goal::Speed);
    let c = catalog(m)?;
    let s = settings(m, &c, i::Mode::ReviewedUse)?;
    let doc =
        cod::SettingsDocument::from_settings(m.key.scope, &s, &c).map_err(|e| format!("{e:?}"))?;
    let bytes = cod::encode_settings(&doc).map_err(|e| format!("{e:?}"))?;
    let decoded = cod::decode_settings(m.key.scope, &bytes, cod::hash(&bytes))
        .map_err(|e| format!("{e:?}"))?;
    assert_eq!(doc, decoded);
    let restored = decoded.restore_disabled().map_err(|e| format!("{e:?}"))?;
    assert_eq!(restored.effective(m.key, &c, 100, 20), i::Mode::Off);
    assert_eq!(restored.revision(), s.revision());
    Ok(())
}
#[test]
fn catalog_snapshot_preserves_exact_support_and_scope() -> Result<(), String> {
    let m = manifest(Goal::Speed);
    let c = catalog(m)?;
    let doc = cod::CatalogDocument::from_catalog(m.key.scope, &c).map_err(|e| format!("{e:?}"))?;
    let bytes = cod::encode_catalog(&doc).map_err(|e| format!("{e:?}"))?;
    assert_eq!(
        cod::decode_catalog(m.key.scope, &bytes, cod::hash(&bytes)),
        Ok(doc.clone())
    );
    assert_eq!(
        cod::decode_catalog(d(99), &bytes, cod::hash(&bytes)),
        Err(cod::Error::Scope)
    );
    let restored = doc.inspection_catalog().map_err(|e| format!("{e:?}"))?;
    assert_eq!(
        restored.availability(m.key, 100, 20),
        i::Availability::Stale
    );
    assert_eq!(
        restored.capability(m.key).map(|c| c.support),
        Some(Support::Unknown)
    );
    assert_eq!(doc.entries, vec![support(m)]);
    Ok(())
}
#[cfg(feature = "sqlite-experiments")]
mod sqlite_tests {
    use super::*;
    use ai_performance::experiments::campaign::sqlite as db;
    async fn pool() -> Result<sqlx::SqlitePool, String> {
        let p = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .map_err(|e| e.to_string())?;
        sqlx::raw_sql(include_str!("fixtures/f24_schema.sql"))
            .execute(&p)
            .await
            .map_err(|e| e.to_string())?;
        Ok(p)
    }
    #[tokio::test]
    async fn durable_journal_reopens_and_quarantines() -> Result<(), String> {
        let p = pool().await?;
        let m = manifest(Goal::Speed);
        let mut j = db::Journal::open(p.clone(), m.key.scope)
            .await
            .map_err(|e| format!("{e:?}"))?;
        j.register_speed(d(60), speed(m).map_err(|e| format!("{e:?}"))?)
            .await
            .map_err(|e| format!("{e:?}"))?;
        j.admit(review(m, 60, 61), m, support(m), d(62), true, 100)
            .await
            .map_err(|e| format!("{e:?}"))?;
        drop(j);
        let mut j = db::Journal::open(p.clone(), m.key.scope)
            .await
            .map_err(|e| format!("{e:?}"))?;
        assert_eq!(
            j.entries().map_err(|e| format!("{e:?}"))?[0].state,
            State::Unknown
        );
        j.rollback(d(60), m.stable_config, d(63), true)
            .await
            .map_err(|e| format!("{e:?}"))?;
        assert_eq!(
            j.entries().map_err(|e| format!("{e:?}"))?[0].state,
            State::RolledBack
        );
        Ok(())
    }

    #[tokio::test]
    async fn result_registration_open_does_not_quarantine_live_admission() -> Result<(), String> {
        let p = pool().await?;
        let m = manifest(Goal::Speed);
        let mut live = db::Journal::open(p.clone(), m.key.scope)
            .await.map_err(|e| format!("{e:?}"))?;
        live.register_speed(d(60), speed(m).map_err(|e| format!("{e:?}"))?)
            .await.map_err(|e| format!("{e:?}"))?;
        live.admit(review(m, 60, 61), m, support(m), d(62), true, 100)
            .await.map_err(|e| format!("{e:?}"))?;
        let before: i64 = sqlx::query_scalar("SELECT count(*) FROM f24_journal_events")
            .fetch_one(&p).await.map_err(|e| e.to_string())?;
        assert!(matches!(db::Journal::open_quiescent(p.clone(), m.key.scope).await,
            Err(db::Error::ReloadRequired)));
        let inspected = db::Journal::inspect(&p, m.key.scope)
            .await.map_err(|e| format!("{e:?}"))?;
        assert_eq!(inspected.len(), 1);
        assert_eq!(inspected[0].state, State::Admitted);
        let after: i64 = sqlx::query_scalar("SELECT count(*) FROM f24_journal_events")
            .fetch_one(&p).await.map_err(|e| e.to_string())?;
        assert_eq!(before, after);
        assert_eq!(live.entries().map_err(|e| format!("{e:?}"))?[0].state, State::Admitted);
        drop(live);
        let recovered = db::Journal::open(p.clone(), m.key.scope)
            .await.map_err(|e| format!("{e:?}"))?;
        assert_eq!(recovered.entries().map_err(|e| format!("{e:?}"))?[0].state, State::Unknown);
        let inspected = db::Journal::inspect(&p, m.key.scope)
            .await.map_err(|e| format!("{e:?}"))?;
        assert_eq!(inspected[0].state, State::Unknown);
        assert!(matches!(db::Journal::open_quiescent(p, m.key.scope).await,
            Err(db::Error::ReloadRequired)));
        Ok(())
    }

    #[tokio::test]
    async fn sqlite_conflict_poison_and_scope_isolation() -> Result<(), String> {
        let p = pool().await?;
        let m = manifest(Goal::Speed);
        let mut a = db::Journal::open(p.clone(), m.key.scope)
            .await
            .map_err(|e| format!("{e:?}"))?;
        let mut b = db::Journal::open(p.clone(), m.key.scope)
            .await
            .map_err(|e| format!("{e:?}"))?;
        a.discard(d(60), m, d(23), r::DiscardReason::Quality)
            .await
            .map_err(|e| format!("{e:?}"))?;
        assert_eq!(
            b.discard(d(61), m, d(24), r::DiscardReason::Other).await,
            Err(db::Error::Conflict)
        );
        assert_eq!(b.entries(), Err(db::Error::ReloadRequired));
        let other = db::Journal::open(p.clone(), d(99))
            .await
            .map_err(|e| format!("{e:?}"))?;
        assert!(other.entries().map_err(|e| format!("{e:?}"))?.is_empty());
        Ok(())
    }
    #[tokio::test]
    async fn sqlite_detects_tampered_payload_and_settings_cas() -> Result<(), String> {
        let p = pool().await?;
        let m = manifest(Goal::Speed);
        let c = catalog(m)?;
        let s = settings(m, &c, i::Mode::ReviewedUse)?;
        let doc = cod::SettingsDocument::from_settings(m.key.scope, &s, &c)
            .map_err(|e| format!("{e:?}"))?;
        db::save_settings(&p, m.key.scope, 0, &doc)
            .await
            .map_err(|e| format!("{e:?}"))?;
        assert_eq!(
            db::save_settings(&p, m.key.scope, 0, &doc).await,
            Err(db::Error::Conflict)
        );
        let (_, restored) = db::load_settings(&p, m.key.scope)
            .await
            .map_err(|e| format!("{e:?}"))?
            .ok_or("missing")?;
        assert_eq!(restored.effective(m.key, &c, 100, 20), i::Mode::Off);
        let mut j = db::Journal::open(p.clone(), m.key.scope)
            .await
            .map_err(|e| format!("{e:?}"))?;
        j.discard(d(60), m, d(23), r::DiscardReason::Other)
            .await
            .map_err(|e| format!("{e:?}"))?;
        drop(j);
        sqlx::query("UPDATE f24_journal_events SET digest=zeroblob(32)")
            .execute(&p)
            .await
            .map_err(|e| e.to_string())?;
        assert!(matches!(
            db::Journal::open(p, m.key.scope).await,
            Err(db::Error::Codec(cod::Error::Integrity))
        ));
        Ok(())
    }
}

#[cfg(feature = "sqlite-experiments")]
mod backend_tests {
    use super::*;
    use ai_performance::experiments::campaign::{backend as be, sqlite as db};
    struct Authority {
        ready: bool,
        allow: bool,
    }
    impl be::Authority for Authority {
        fn global_ready(&mut self, _: Digest, _: Digest) -> bool {
            self.ready
        }
        fn authorize(&mut self, _: &be::Authorization, _: &be::Plan, _: Manifest) -> bool {
            self.allow
        }
        fn cleanup(&mut self, _: &be::Cleanup, _: Digest) -> bool {
            self.allow
        }
    }
    async fn pool() -> Result<sqlx::SqlitePool, String> {
        let p = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .map_err(|e| e.to_string())?;
        sqlx::raw_sql(include_str!("fixtures/f24_schema.sql"))
            .execute(&p)
            .await
            .map_err(|e| e.to_string())?;
        Ok(p)
    }
    use ai_performance::experiments::strategy_state::{Error as StrategyError, placement as place};

    struct PlacementAuthority(bool);
    impl place::Authority for PlacementAuthority {
        fn verify(
            &mut self,
            _: place::Binding,
            _: &[place::Device],
            _: &[pl::Pool],
            _: &place::Topology,
            _: &i::ReservationPlan,
        ) -> bool {
            self.0
        }
    }

    fn hybrid_fixture(m: Manifest) -> Result<place::Placement, String> {
        let binding = place::Binding {
            key: m.key,
            snapshot: d(81),
            plan_digest: d(90),
            review: d(61),
            upstream: d(91),
            quality: d(92),
            observed_at: 95,
            expires_at: 120,
            opt_in: true,
        };
        let r = i::ReservationReview {
            attempt: d(60),
            key: m.key,
            catalog_revision: 1,
            settings_revision: 1,
            pool_snapshot: d(81),
            plan: d(90),
            scheduler_receipt: d(62),
            job: 1,
            expires_at: 112,
        };
        let devices = [
            place::Device {
                id: d(93),
                node: 1,
                kind: place::DeviceKind::Cpu,
                pool: 1,
                driver: d(94),
                effective_support: d(95),
            },
            place::Device {
                id: d(96),
                node: 1,
                kind: place::DeviceKind::IntegratedGpu,
                pool: 1,
                driver: d(97),
                effective_support: d(98),
            },
        ];
        let pools = [pl::Pool {
            id: 1,
            node: 1,
            kind: pl::PoolKind::HostRam,
            budget: 100,
            os_reserve: 10,
            margin: 10,
        }];
        let mem = place::Memory {
            weights: 15,
            kv: 5,
            scratch: 2,
            other: 3,
        };
        let topology = place::Topology::Hybrid {
            total_layers: 4,
            segments: vec![
                place::Segment {
                    device: d(93),
                    first_layer: 0,
                    end_layer: 2,
                    tensor_manifest: d(101),
                    support: d(102),
                    memory: mem,
                },
                place::Segment {
                    device: d(96),
                    first_layer: 2,
                    end_layer: 4,
                    tensor_manifest: d(103),
                    support: d(104),
                    memory: mem,
                },
            ],
        };
        place::prepare(
            binding,
            &devices,
            &pools,
            topology,
            r,
            100,
            20,
            &mut PlacementAuthority(true),
        )
        .map_err(|e| format!("{e:?}"))
    }
    fn hybrid_speed(m: Manifest) -> Result<Eligible, String> {
        let mut e = experiment(m);
        e.strategy = Strategy::HybridPlacement;
        campaign::assess(
            m,
            support(m),
            budget(),
            speed_policy(),
            measurement(m, false),
            e,
            d(22),
            soak(m),
            &pairs(),
            d(23),
            100,
        )
        .map_err(|e| format!("{e:?}"))
    }

    #[tokio::test]
    async fn hybrid_admission_consumes_exact_placement_and_persists_one_reservation()
    -> Result<(), String> {
        let p = pool().await?;
        let mut m = manifest(Goal::Speed);
        m.key.kind = Kind::HybridPlacement;
        let c = catalog(m)?;
        let s = settings(m, &c, i::Mode::ReviewedUse)?;
        let j = db::Journal::open(p.clone(), m.key.scope)
            .await
            .map_err(|e| format!("{e:?}"))?;
        let mut b = be::Coordinator::new(j, d(70), d(81)).map_err(|e| format!("{e:?}"))?;
        b.register_speed(d(60), hybrid_speed(m)?)
            .await
            .map_err(|e| format!("{e:?}"))?;
        let mut l = ledger()?;
        let placement = hybrid_fixture(m)?;
        let plan = placement
            .durable_plan(d(70))
            .map_err(|e| format!("{e:?}"))?;
        let a = authorization(m, &plan)?;
        let mut authority = Authority {
            ready: true,
            allow: true,
        };
        assert_eq!(
            b.admit(&mut l, &c, &s, m, a, &plan, &mut authority, 100, 20)
                .await,
            Err(be::Error::Unauthorized)
        );
        assert_eq!(l.available(1), Ok(80));
        b.admit_placement(
            &mut l,
            &c,
            &s,
            m,
            a,
            placement,
            &mut PlacementAuthority(true),
            &mut authority,
            100,
            20,
        )
        .await
        .map_err(|e| format!("{e:?}"))?;
        assert_eq!(l.available(1), Ok(30));
        let res = b.entries().map_err(|e| format!("{e:?}"))?[0]
            .reservation
            .ok_or("missing")?;
        assert_eq!(res.plan, a.plan);
        b.stop(d(60)).await.map_err(|e| format!("{e:?}"))?;
        b.finish(
            &mut l,
            be::Cleanup {
                attempt: d(60),
                scope: m.key.scope,
                stable_config: m.stable_config,
                reservation: res,
                receipt: d(85),
                physical_released: true,
            },
            &mut authority,
        )
        .await
        .map_err(|e| format!("{e:?}"))?;
        assert_eq!(l.available(1), Ok(80));
        drop(b);
        let j = db::Journal::open(p, m.key.scope)
            .await
            .map_err(|e| format!("{e:?}"))?;
        assert_eq!(
            j.entries().map_err(|e| format!("{e:?}"))?[0].state,
            State::RolledBack
        );
        Ok(())
    }

    #[tokio::test]
    async fn hybrid_admission_rejects_revocation_and_receipt_drift_before_reserve()
    -> Result<(), String> {
        let p = pool().await?;
        let mut m = manifest(Goal::Speed);
        m.key.kind = Kind::HybridPlacement;
        let c = catalog(m)?;
        let s = settings(m, &c, i::Mode::ReviewedUse)?;
        let j = db::Journal::open(p, m.key.scope)
            .await
            .map_err(|e| format!("{e:?}"))?;
        let mut b = be::Coordinator::new(j, d(70), d(81)).map_err(|e| format!("{e:?}"))?;
        b.register_speed(d(60), hybrid_speed(m)?)
            .await
            .map_err(|e| format!("{e:?}"))?;
        let mut l = ledger()?;
        let placement = hybrid_fixture(m)?;
        let plan = placement
            .durable_plan(d(70))
            .map_err(|e| format!("{e:?}"))?;
        let mut a = authorization(m, &plan)?;
        let mut authority = Authority {
            ready: true,
            allow: true,
        };
        assert_eq!(
            b.admit_placement(
                &mut l,
                &c,
                &s,
                m,
                a,
                placement,
                &mut PlacementAuthority(false),
                &mut authority,
                100,
                20
            )
            .await,
            Err(be::Error::Placement(StrategyError::Unconfirmed))
        );
        a.receipt = d(99);
        assert_eq!(
            b.admit_placement(
                &mut l,
                &c,
                &s,
                m,
                a,
                hybrid_fixture(m)?,
                &mut PlacementAuthority(true),
                &mut authority,
                100,
                20
            )
            .await,
            Err(be::Error::Drift)
        );
        a.receipt = d(62);
        a.review.approval = d(99);
        assert_eq!(
            b.admit_placement(
                &mut l,
                &c,
                &s,
                m,
                a,
                hybrid_fixture(m)?,
                &mut PlacementAuthority(true),
                &mut authority,
                100,
                20
            )
            .await,
            Err(be::Error::Drift)
        );
        assert_eq!(l.available(1), Ok(80));
        assert_eq!(
            b.entries().map_err(|e| format!("{e:?}"))?[0].state,
            State::AwaitingReview
        );
        Ok(())
    }

    fn reservation_plan() -> be::Plan {
        be::Plan {
            attempt: d(60),
            boot: d(70),
            pool_snapshot: d(81),
            job: 1,
            catalog_revision: 1,
            settings_revision: 1,
            expires_at: 112,
            demands: vec![pl::Demand {
                pool: 1,
                weights: 30,
                kv: 10,
                scratch: 5,
                other: 5,
            }],
            topology: None,
        }
    }
    fn authorization(m: Manifest, p: &be::Plan) -> Result<be::Authorization, String> {
        Ok(be::Authorization {
            receipt: d(62),
            plan: p.digest().map_err(|e| format!("{e:?}"))?,
            boot: p.boot,
            setting_review: d(80),
            review: review(m, 60, 61),
            support: support(m),
        })
    }
    #[test]
    fn topology_digest_cannot_alias_a_memory_only_reservation() -> Result<(), String> {
        let mut p = reservation_plan();
        let legacy = p.digest().map_err(|e| format!("{e:?}"))?;
        p.topology = Some(d(90));
        let first = p.digest().map_err(|e| format!("{e:?}"))?;
        assert_ne!(first, legacy);
        p.topology = Some(d(91));
        assert_ne!(p.digest(), Ok(first));
        p.topology = Some(d(0));
        assert_eq!(p.digest(), Err(be::Error::Invalid));
        Ok(())
    }
    #[tokio::test]
    async fn hybrid_launch_revalidates_exact_topology_after_admission() -> Result<(), String> {
        let p = pool().await?;
        let mut m = manifest(Goal::Speed);
        m.key.kind = Kind::HybridPlacement;
        let c = catalog(m)?;
        let s = settings(m, &c, i::Mode::ReviewedUse)?;
        let j = db::Journal::open(p, m.key.scope)
            .await
            .map_err(|e| format!("{e:?}"))?;
        let mut b = be::Coordinator::new(j, d(70), d(81)).map_err(|e| format!("{e:?}"))?;
        b.register_speed(d(60), hybrid_speed(m)?)
            .await
            .map_err(|e| format!("{e:?}"))?;
        let mut l = ledger()?;
        let pl = hybrid_fixture(m)?;
        let plan = pl.durable_plan(d(70)).map_err(|e| format!("{e:?}"))?;
        assert_eq!(plan.topology, Some(d(90)));
        let a = authorization(m, &plan)?;
        let mut auth = Authority {
            ready: true,
            allow: true,
        };
        let admission = b
            .admit_placement(
                &mut l,
                &c,
                &s,
                m,
                a,
                pl,
                &mut PlacementAuthority(true),
                &mut auth,
                100,
                20,
            )
            .await
            .map_err(|e| format!("{e:?}"))?;
        let mut sup = Supervisor(true);
        assert_eq!(
            b.prepare_placement_launch(
                admission,
                d(86),
                m,
                &c,
                &s,
                &mut auth,
                &mut PlacementAuthority(false),
                &mut sup,
                101,
                20
            )
            .await,
            Err(be::Error::Placement(StrategyError::Unconfirmed))
        );
        let e = b.entries().map_err(|e| format!("{e:?}"))?[0];
        assert_eq!(e.launch, None);
        assert_eq!(l.available(1), Ok(30));
        b.stop(d(60)).await.map_err(|e| format!("{e:?}"))?;
        b.finish(
            &mut l,
            be::Cleanup {
                attempt: d(60),
                scope: m.key.scope,
                stable_config: m.stable_config,
                reservation: e.reservation.ok_or("missing")?,
                receipt: d(85),
                physical_released: true,
            },
            &mut auth,
        )
        .await
        .map_err(|e| format!("{e:?}"))?;
        assert_eq!(l.available(1), Ok(80));
        Ok(())
    }
    #[tokio::test]
    async fn hybrid_cannot_use_generic_launch_and_valid_launch_is_time_bound() -> Result<(), String>
    {
        for (bypass, ack_at) in [(true, 102), (false, 110), (false, 100)] {
            let p = pool().await?;
            let mut m = manifest(Goal::Speed);
            m.key.kind = Kind::HybridPlacement;
            let c = catalog(m)?;
            let s = settings(m, &c, i::Mode::ReviewedUse)?;
            let j = db::Journal::open(p, m.key.scope)
                .await
                .map_err(|e| format!("{e:?}"))?;
            let mut b = be::Coordinator::new(j, d(70), d(81)).map_err(|e| format!("{e:?}"))?;
            b.register_speed(d(60), hybrid_speed(m)?)
                .await
                .map_err(|e| format!("{e:?}"))?;
            let mut l = ledger()?;
            let pl = hybrid_fixture(m)?;
            let plan = pl.durable_plan(d(70)).map_err(|e| format!("{e:?}"))?;
            let a = authorization(m, &plan)?;
            let mut auth = Authority {
                ready: true,
                allow: true,
            };
            let mut sup = Supervisor(true);
            let admission = b
                .admit_placement(
                    &mut l,
                    &c,
                    &s,
                    m,
                    a,
                    pl,
                    &mut PlacementAuthority(true),
                    &mut auth,
                    100,
                    20,
                )
                .await
                .map_err(|e| format!("{e:?}"))?;
            if bypass {
                assert_eq!(
                    b.prepare_launch(admission, d(86), m, &c, &s, &mut auth, &mut sup, 101, 20)
                        .await,
                    Err(be::Error::Unauthorized)
                );
                assert_eq!(b.entries().map_err(|e| format!("{e:?}"))?[0].launch, None);
            } else {
                let permit = b
                    .prepare_placement_launch(
                        admission,
                        d(86),
                        m,
                        &c,
                        &s,
                        &mut auth,
                        &mut PlacementAuthority(true),
                        &mut sup,
                        101,
                        20,
                    )
                    .await
                    .map_err(|e| format!("{e:?}"))?;
                assert_eq!(
                    permit.reservation().plan,
                    plan.digest().map_err(|e| format!("{e:?}"))?
                );
                assert_eq!(
                    b.confirm_started(permit, d(87), &mut sup, ack_at).await,
                    Err(be::Error::Unauthorized)
                );
                assert_eq!(
                    b.entries().map_err(|e| format!("{e:?}"))?[0].state,
                    State::Unknown
                );
            }
            assert_eq!(l.available(1), Ok(30));
        }
        Ok(())
    }
    #[test]
    fn canonical_plan_digest_binds_memory_and_boot() -> Result<(), String> {
        let mut p = reservation_plan();
        let h = p.digest().map_err(|e| format!("{e:?}"))?;
        p.demands[0].kv += 1;
        assert_ne!(p.digest(), Ok(h));
        p.demands.push(p.demands[0]);
        assert_eq!(p.digest(), Err(be::Error::Invalid));
        Ok(())
    }
    #[tokio::test]
    async fn backend_persists_reservation_and_releases_after_cleanup() -> Result<(), String> {
        let p = pool().await?;
        let m = manifest(Goal::Speed);
        let c = catalog(m)?;
        let s = settings(m, &c, i::Mode::ReviewedUse)?;
        let j = db::Journal::open(p.clone(), m.key.scope)
            .await
            .map_err(|e| format!("{e:?}"))?;
        let mut b = be::Coordinator::new(j, d(70), d(81)).map_err(|e| format!("{e:?}"))?;
        b.register_speed(d(60), speed(m).map_err(|e| format!("{e:?}"))?)
            .await
            .map_err(|e| format!("{e:?}"))?;
        let mut l = ledger()?;
        let plan = reservation_plan();
        let a = authorization(m, &plan)?;
        let mut authority = Authority {
            ready: true,
            allow: true,
        };
        b.admit(&mut l, &c, &s, m, a, &plan, &mut authority, 100, 20)
            .await
            .map_err(|e| format!("{e:?}"))?;
        assert_eq!(l.available(1), Ok(30));
        let res = b.entries().map_err(|e| format!("{e:?}"))?[0]
            .reservation
            .ok_or("missing reservation")?;
        assert_eq!(res.plan, a.plan);
        b.stop(d(60)).await.map_err(|e| format!("{e:?}"))?;
        let mut clean = be::Cleanup {
            attempt: d(60),
            scope: m.key.scope,
            stable_config: m.stable_config,
            reservation: res,
            receipt: d(85),
            physical_released: false,
        };
        assert_eq!(
            b.finish(&mut l, clean, &mut authority).await,
            Err(be::Error::Unauthorized)
        );
        assert_eq!(l.available(1), Ok(30));
        clean.physical_released = true;
        b.finish(&mut l, clean, &mut authority)
            .await
            .map_err(|e| format!("{e:?}"))?;
        assert_eq!(l.available(1), Ok(80));
        drop(b);
        let j = db::Journal::open(p, m.key.scope)
            .await
            .map_err(|e| format!("{e:?}"))?;
        let e = j.entries().map_err(|e| format!("{e:?}"))?[0];
        assert_eq!(e.state, State::RolledBack);
        assert_eq!(e.reservation, Some(res));
        Ok(())
    }
    #[tokio::test]
    async fn backend_recovery_requires_exact_durable_binding() -> Result<(), String> {
        let p = pool().await?;
        let m = manifest(Goal::Speed);
        let c = catalog(m)?;
        let s = settings(m, &c, i::Mode::ReviewedUse)?;
        let j = db::Journal::open(p.clone(), m.key.scope)
            .await
            .map_err(|e| format!("{e:?}"))?;
        let mut b = be::Coordinator::new(j, d(70), d(81)).map_err(|e| format!("{e:?}"))?;
        b.register_speed(d(60), speed(m).map_err(|e| format!("{e:?}"))?)
            .await
            .map_err(|e| format!("{e:?}"))?;
        let mut l = ledger()?;
        let plan = reservation_plan();
        let a = authorization(m, &plan)?;
        let mut authority = Authority {
            ready: true,
            allow: true,
        };
        b.admit(&mut l, &c, &s, m, a, &plan, &mut authority, 100, 20)
            .await
            .map_err(|e| format!("{e:?}"))?;
        let res = b.entries().map_err(|e| format!("{e:?}"))?[0]
            .reservation
            .ok_or("missing")?;
        drop(b);
        let j = db::Journal::open(p, m.key.scope)
            .await
            .map_err(|e| format!("{e:?}"))?;
        let mut b = be::Coordinator::new(j, d(71), d(82)).map_err(|e| format!("{e:?}"))?;
        assert_eq!(
            b.entries().map_err(|e| format!("{e:?}"))?[0].state,
            State::Unknown
        );
        let mut clean = be::Cleanup {
            attempt: d(60),
            scope: m.key.scope,
            stable_config: m.stable_config,
            reservation: res,
            receipt: d(85),
            physical_released: true,
        };
        clean.reservation.job = 2;
        assert_eq!(
            b.reconcile_reopened(clean, &mut authority).await,
            Err(be::Error::Drift)
        );
        clean.reservation = res;
        authority.allow = false;
        assert_eq!(
            b.reconcile_reopened(clean, &mut authority).await,
            Err(be::Error::Unauthorized)
        );
        authority.allow = true;
        b.reconcile_reopened(clean, &mut authority)
            .await
            .map_err(|e| format!("{e:?}"))?;
        assert_eq!(
            b.entries().map_err(|e| format!("{e:?}"))?[0].state,
            State::RolledBack
        );
        Ok(())
    }
    #[tokio::test]
    async fn backend_rejects_global_recovery_and_untrusted_plan_before_reserve()
    -> Result<(), String> {
        let p = pool().await?;
        let m = manifest(Goal::Speed);
        let c = catalog(m)?;
        let s = settings(m, &c, i::Mode::ReviewedUse)?;
        let j = db::Journal::open(p, m.key.scope)
            .await
            .map_err(|e| format!("{e:?}"))?;
        let mut b = be::Coordinator::new(j, d(70), d(81)).map_err(|e| format!("{e:?}"))?;
        b.register_speed(d(60), speed(m).map_err(|e| format!("{e:?}"))?)
            .await
            .map_err(|e| format!("{e:?}"))?;
        let mut l = ledger()?;
        let plan = reservation_plan();
        let mut a = authorization(m, &plan)?;
        let mut authority = Authority {
            ready: false,
            allow: true,
        };
        assert_eq!(
            b.admit(&mut l, &c, &s, m, a, &plan, &mut authority, 100, 20)
                .await,
            Err(be::Error::RecoveryRequired)
        );
        authority.ready = true;
        authority.allow = false;
        assert_eq!(
            b.admit(&mut l, &c, &s, m, a, &plan, &mut authority, 100, 20)
                .await,
            Err(be::Error::Unauthorized)
        );
        authority.allow = true;
        a.plan = d(99);
        assert_eq!(
            b.admit(&mut l, &c, &s, m, a, &plan, &mut authority, 100, 20)
                .await,
            Err(be::Error::Drift)
        );
        assert_eq!(l.available(1), Ok(80));
        Ok(())
    }

    #[tokio::test]
    async fn backend_denied_start_is_durable_unknown_and_cleanup_remains_possible()
    -> Result<(), String> {
        let p = pool().await?;
        let m = manifest(Goal::Speed);
        let c = catalog(m)?;
        let s = settings(m, &c, i::Mode::ReviewedUse)?;
        let j = db::Journal::open(p, m.key.scope)
            .await
            .map_err(|e| format!("{e:?}"))?;
        let mut b = be::Coordinator::new(j, d(70), d(81)).map_err(|e| format!("{e:?}"))?;
        b.register_speed(d(60), speed(m).map_err(|e| format!("{e:?}"))?)
            .await
            .map_err(|e| format!("{e:?}"))?;
        let mut l = ledger()?;
        let plan = reservation_plan();
        let a = authorization(m, &plan)?;
        let mut auth = Authority {
            ready: true,
            allow: true,
        };
        let mut sup = Supervisor(true);
        let admission = b
            .admit(&mut l, &c, &s, m, a, &plan, &mut auth, 100, 20)
            .await
            .map_err(|e| format!("{e:?}"))?;
        let res = b.entries().map_err(|e| format!("{e:?}"))?[0]
            .reservation
            .ok_or("missing")?;
        let clean = be::Cleanup {
            attempt: d(60),
            scope: m.key.scope,
            stable_config: m.stable_config,
            reservation: res,
            receipt: d(85),
            physical_released: true,
        };
        assert_eq!(
            b.finish(&mut l, clean, &mut auth).await,
            Err(be::Error::Busy)
        );
        let permit = b
            .prepare_launch(admission, d(86), m, &c, &s, &mut auth, &mut sup, 101, 20)
            .await
            .map_err(|e| format!("{e:?}"))?;
        sup.0 = false;
        assert_eq!(
            b.confirm_started(permit, d(87), &mut sup, 102).await,
            Err(be::Error::Unauthorized)
        );
        assert_eq!(
            b.entries().map_err(|e| format!("{e:?}"))?[0].state,
            State::Unknown
        );
        assert_eq!(l.available(1), Ok(30));
        b.finish(&mut l, clean, &mut auth)
            .await
            .map_err(|e| format!("{e:?}"))?;
        assert_eq!(l.available(1), Ok(80));
        Ok(())
    }
    struct Supervisor(bool);
    impl be::LaunchAuthority for Supervisor {
        fn authorize_launch(
            &mut self,
            _: Digest,
            _: Digest,
            _: r::Reservation,
            _: Manifest,
        ) -> bool {
            self.0
        }
        fn confirm_started(&mut self, _: Digest, _: Digest, _: Digest, _: r::Reservation) -> bool {
            self.0
        }
    }
    #[tokio::test]
    async fn dispatch_intent_is_durable_and_not_replayed_after_restart() -> Result<(), String> {
        let p = pool().await?;
        let m = manifest(Goal::Speed);
        let c = catalog(m)?;
        let s = settings(m, &c, i::Mode::ReviewedUse)?;
        let j = db::Journal::open(p.clone(), m.key.scope)
            .await
            .map_err(|e| format!("{e:?}"))?;
        let mut b = be::Coordinator::new(j, d(70), d(81)).map_err(|e| format!("{e:?}"))?;
        b.register_speed(d(60), speed(m).map_err(|e| format!("{e:?}"))?)
            .await
            .map_err(|e| format!("{e:?}"))?;
        let mut l = ledger()?;
        let plan = reservation_plan();
        let a = authorization(m, &plan)?;
        let mut authority = Authority {
            ready: true,
            allow: true,
        };
        let mut supervisor = Supervisor(true);
        let admission = b
            .admit(&mut l, &c, &s, m, a, &plan, &mut authority, 100, 20)
            .await
            .map_err(|e| format!("{e:?}"))?;
        let permit = b
            .prepare_launch(
                admission,
                d(86),
                m,
                &c,
                &s,
                &mut authority,
                &mut supervisor,
                101,
                20,
            )
            .await
            .map_err(|e| format!("{e:?}"))?;
        assert_eq!(
            b.entries().map_err(|e| format!("{e:?}"))?[0].launch,
            Some(d(86))
        );
        b.confirm_started(permit, d(87), &mut supervisor, 102)
            .await
            .map_err(|e| format!("{e:?}"))?;
        drop(b);
        let j = db::Journal::open(p, m.key.scope)
            .await
            .map_err(|e| format!("{e:?}"))?;
        let e = j.entries().map_err(|e| format!("{e:?}"))?[0];
        assert_eq!(e.state, State::Unknown);
        assert_eq!(e.launch, Some(d(86)));
        assert_eq!(e.execution, Some(d(87)));
        Ok(())
    }
    #[tokio::test]
    async fn revoked_dispatch_is_denied_before_intent() -> Result<(), String> {
        let p = pool().await?;
        let m = manifest(Goal::Speed);
        let c = catalog(m)?;
        let mut s = settings(m, &c, i::Mode::ReviewedUse)?;
        let j = db::Journal::open(p, m.key.scope)
            .await
            .map_err(|e| format!("{e:?}"))?;
        let mut b = be::Coordinator::new(j, d(70), d(81)).map_err(|e| format!("{e:?}"))?;
        b.register_speed(d(60), speed(m).map_err(|e| format!("{e:?}"))?)
            .await
            .map_err(|e| format!("{e:?}"))?;
        let mut l = ledger()?;
        let plan = reservation_plan();
        let a = authorization(m, &plan)?;
        let mut authority = Authority {
            ready: true,
            allow: true,
        };
        let mut supervisor = Supervisor(true);
        let admission = b
            .admit(&mut l, &c, &s, m, a, &plan, &mut authority, 100, 20)
            .await
            .map_err(|e| format!("{e:?}"))?;
        s.update(
            1,
            i::Setting {
                key: m.key,
                mode: i::Mode::Off,
                catalog_revision: 1,
                review: d(88),
                expires_at: 120,
            },
            &c,
            100,
            20,
        )
        .map_err(|e| format!("{e:?}"))?;
        assert_eq!(
            b.prepare_launch(
                admission,
                d(86),
                m,
                &c,
                &s,
                &mut authority,
                &mut supervisor,
                101,
                20
            )
            .await,
            Err(be::Error::Drift)
        );
        assert_eq!(b.entries().map_err(|e| format!("{e:?}"))?[0].launch, None);
        assert_eq!(l.available(1), Ok(30));
        Ok(())
    }
}

use ai_performance::experiments::campaign::provenance as prov;
use std::collections::BTreeMap as ProofMap;
struct ProofSource {
    blobs: ProofMap<Digest, Vec<u8>>,
    claims: ProofMap<Digest, prov::Attestation>,
    peer: prov::Peer,
    deny: bool,
}
impl prov::Source for ProofSource {
    fn expected_peers(&mut self, _: prov::Context, _: w::Step) -> Option<Vec<prov::Peer>> {
        Some(vec![self.peer])
    }
    fn authenticated(&mut self, _: Digest, id: Digest) -> Option<prov::Attestation> {
        self.claims.get(&id).copied()
    }
    fn read_scoped(&mut self, _: Digest, id: Digest, max: usize) -> Option<Vec<u8>> {
        self.blobs.get(&id).filter(|v| v.len() <= max).cloned()
    }
    fn validate_artifact(
        &mut self,
        _: prov::Artifact,
        _: prov::Context,
        _: Digest,
        _: &[u8],
    ) -> bool {
        !self.deny
    }
}
fn proof_blob(s: &mut ProofSource, label: &str) -> Digest {
    let bytes = label.as_bytes().to_vec();
    let id = cod::hash(&bytes);
    s.blobs.insert(id, bytes);
    id
}
fn proof_fixture() -> Result<(ProofSource, col::Bundle, Vec<col::Raw>, Digest), String> {
    let m = manifest(Goal::Capacity);
    let (_, mut raw) = completed(m)?;
    let mut s = ProofSource {
        blobs: ProofMap::new(),
        claims: ProofMap::new(),
        peer: prov::Peer {
            node: d(200),
            epoch: 1,
            spki: d(201),
            channel: d(202),
        },
        deny: false,
    };
    let mut b = bundle(m);
    b.support.upstream = proof_blob(&mut s, "upstream");
    b.support.physical = proof_blob(&mut s, "physical");
    b.manifest.f21_gate = proof_blob(&mut s, "f21");
    b.manifest.f23_gate = proof_blob(&mut s, "f23");
    b.manifest.methodology = proof_blob(&mut s, "method");
    b.manifest.quality_corpus = proof_blob(&mut s, "corpus");
    b.candidate_aggregate = proof_blob(&mut s, "aggregate");
    for r in &mut raw {
        let n = r.receipt.step.sequence;
        r.receipt.trace = proof_blob(&mut s, &format!("trace-{n}"));
        r.counter_scope = proof_blob(&mut s, &format!("counter-{n}"));
        r.placement_evidence = proof_blob(&mut s, &format!("placement-{n}"));
        r.quality_evidence = proof_blob(&mut s, &format!("quality-{n}"));
        if r.strategy_evidence.is_some() {
            r.strategy_evidence = Some(proof_blob(&mut s, &format!("strategy-{n}")));
        }
    }
    let (b, _) = cod::seal_bundle(b, &raw).map_err(|e| format!("{e:?}"))?;
    let mut claims = Vec::new();
    for r in &raw {
        let id = d(210 + r.receipt.step.sequence as u8);
        let a = prov::Attestation {
            scope: b.manifest.key.scope,
            campaign: b.campaign,
            root: b.evidence,
            clock: d(203),
            peer: s.peer,
            step: r.receipt.step,
            raw_digest: prov::raw_digest(r).map_err(|e| format!("{e:?}"))?,
            trace: r.receipt.trace,
            received_at: 100,
            receipt: id,
        };
        s.claims.insert(id, a);
        claims.push(prov::ClaimRef {
            sequence: r.receipt.step.sequence,
            peer: s.peer,
            receipt: id,
        });
    }
    let doc = prov::Document {
        scope: b.manifest.key.scope,
        campaign: b.campaign,
        root: b.evidence,
        clock: d(203),
        claims,
    };
    let bytes = prov::encode(&doc).map_err(|e| format!("{e:?}"))?;
    let id = cod::hash(&bytes);
    s.blobs.insert(id, bytes);
    Ok((s, b, raw, id))
}
#[test]
fn provenance_requires_exact_authenticated_peers_and_scoped_bytes() -> Result<(), String> {
    let (s, b, raw, id) = proof_fixture()?;
    let mut v = prov::Verifier::new(s, d(203), 100, 20, prov::MAX_TOTAL_BYTES)
        .map_err(|e| format!("{e:?}"))?;
    assert_eq!(
        v.verify(b.manifest.key.scope, b.evidence, id, &b, &raw),
        Ok(())
    );
    let mut s = v.into_source();
    s.peer.epoch += 1;
    let mut v = prov::Verifier::new(s, d(203), 100, 20, prov::MAX_TOTAL_BYTES)
        .map_err(|e| format!("{e:?}"))?;
    assert_eq!(
        v.verify(b.manifest.key.scope, b.evidence, id, &b, &raw),
        Err(prov::Error::Drift)
    );
    Ok(())
}
#[test]
fn provenance_rejects_modified_raw_and_revoked_attestation() -> Result<(), String> {
    let (s, b, mut raw, id) = proof_fixture()?;
    let mut v = prov::Verifier::new(s, d(203), 100, 20, prov::MAX_TOTAL_BYTES)
        .map_err(|e| format!("{e:?}"))?;
    raw[0].peak_ram_bytes += 1;
    assert_eq!(
        v.verify(b.manifest.key.scope, b.evidence, id, &b, &raw),
        Err(prov::Error::Drift)
    );
    raw[0].peak_ram_bytes -= 1;
    let mut s = v.into_source();
    s.claims.remove(&d(211));
    let mut v = prov::Verifier::new(s, d(203), 100, 20, prov::MAX_TOTAL_BYTES)
        .map_err(|e| format!("{e:?}"))?;
    assert_eq!(
        v.verify(b.manifest.key.scope, b.evidence, id, &b, &raw),
        Err(prov::Error::Unauthorized)
    );
    Ok(())
}
#[test]
fn provenance_rejects_corruption_and_semantic_denial() -> Result<(), String> {
    let (mut s, b, raw, id) = proof_fixture()?;
    s.blobs.insert(b.support.upstream, b"corrupt".to_vec());
    let mut v = prov::Verifier::new(s, d(203), 100, 20, prov::MAX_TOTAL_BYTES)
        .map_err(|e| format!("{e:?}"))?;
    assert_eq!(
        v.verify(b.manifest.key.scope, b.evidence, id, &b, &raw),
        Err(prov::Error::Integrity)
    );
    let (mut s, b, raw, id) = proof_fixture()?;
    s.deny = true;
    let mut v = prov::Verifier::new(s, d(203), 100, 20, prov::MAX_TOTAL_BYTES)
        .map_err(|e| format!("{e:?}"))?;
    assert_eq!(
        v.verify(b.manifest.key.scope, b.evidence, id, &b, &raw),
        Err(prov::Error::Unauthorized)
    );
    Ok(())
}
#[test]
fn provenance_rejects_other_boot_and_bounded_reads() -> Result<(), String> {
    let (s, b, raw, id) = proof_fixture()?;
    let mut v = prov::Verifier::new(s, d(204), 100, 20, prov::MAX_TOTAL_BYTES)
        .map_err(|e| format!("{e:?}"))?;
    assert_eq!(
        v.verify(b.manifest.key.scope, b.evidence, id, &b, &raw),
        Err(prov::Error::Drift)
    );
    let s = v.into_source();
    let mut v = prov::Verifier::new(s, d(203), 100, 20, 1).map_err(|e| format!("{e:?}"))?;
    assert!(
        v.verify(b.manifest.key.scope, b.evidence, id, &b, &raw)
            .is_err()
    );
    Ok(())
}

#[cfg(feature = "sqlite-experiments")]
mod trial_supervisor_tests {
    use super::*;
    use ai_performance::experiments::campaign::{adapter as ad, trial as tr};
    struct Runtime {
        unknown: bool,
        stopped: bool,
    }
    impl ad::Adapter for Runtime {
        fn start(
            &mut self,
            step: w::Step,
            reservation: Digest,
        ) -> Result<ad::Ticket, ad::StartError> {
            if self.unknown {
                return Err(ad::StartError::Unknown);
            }
            Ok(ad::Ticket {
                step,
                reservation,
                execution: d(150 + step.sequence as u8),
            })
        }
        fn poll(&mut self, t: ad::Ticket) -> ad::Poll {
            ad::Poll::Finished(Box::new(raw_for(t.step, 100 + t.step.sequence as u8, 101)))
        }
        fn request_stop(&mut self, _: ad::Ticket) {
            self.stopped = true;
        }
    }
    struct Authority(bool);
    impl tr::Authority for Authority {
        fn global_ready(&mut self, _: Digest, _: Digest) -> bool {
            self.0
        }
        fn authorize(&mut self, _: &tr::Plan, _: tr::Route, _: Digest) -> bool {
            self.0
        }
        fn started(&mut self, _: &tr::Record, _: ad::Ticket) -> bool {
            self.0
        }
        fn no_effect(&mut self, _: &tr::Record) -> Option<Digest> {
            self.0.then_some(d(170))
        }
        fn finished(
            &mut self,
            r: &tr::Record,
            _: ad::Ticket,
            _: &col::Raw,
            _: Digest,
        ) -> Option<Digest> {
            self.0.then_some(d(170 + r.plan.step.sequence as u8))
        }
        fn verify_finished_for_storage(
            &mut self, r: &tr::Record, _: ad::Ticket, _: &col::Raw, _: Digest,
        ) -> Option<Digest> {
            self.0.then_some(d(170 + r.plan.step.sequence as u8))
        }
        fn cleanup(&mut self, _: &tr::Record, _: Digest, _: Digest) -> bool {
            self.0
        }
    }
    async fn pool() -> Result<sqlx::SqlitePool, String> {
        let p = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .map_err(|e| e.to_string())?;
        sqlx::raw_sql(include_str!("fixtures/f24_schema.sql"))
            .execute(&p)
            .await
            .map_err(|e| e.to_string())?;
        Ok(p)
    }
    fn plan(run: &w::Campaign) -> tr::Plan {
        let s = run.spec();
        tr::Plan {
            scope: s.manifest.key.scope,
            boot: d(140),
            pool_snapshot: d(141),
            step: run.steps()[0],
            manifest: s.manifest,
            job: 1,
            deadline: 114,
            catalog_revision: s.catalog_revision,
            settings_revision: s.settings_revision,
            approval: d(92),
            demands: vec![tr::Demand {
                pool: 1,
                weights: 30,
                kv: 10,
                scratch: 5,
                other: 5,
            }],
            placement: None,
        }
    }

    use ai_performance::experiments::strategy_state::{Error as StrategyError, placement as place};

    struct PlacementAuthority(bool);
    impl place::Authority for PlacementAuthority {
        fn verify(
            &mut self,
            _: place::Binding,
            _: &[place::Device],
            _: &[pl::Pool],
            _: &place::Topology,
            _: &i::ReservationPlan,
        ) -> bool {
            self.0
        }
    }
    fn placement_for(p: &tr::Plan) -> Result<place::Placement, String> {
        placement_for_with_age(p, 20)
    }

    fn placement_for_with_age(p: &tr::Plan, max_age: u64) -> Result<place::Placement, String> {
        let binding = place::Binding {
            key: p.manifest.key,
            snapshot: p.pool_snapshot,
            plan_digest: d(180),
            review: p.approval,
            upstream: d(181),
            quality: d(182),
            observed_at: 95,
            expires_at: 120,
            opt_in: true,
        };
        let review = i::ReservationReview {
            attempt: p.step.campaign,
            key: p.manifest.key,
            catalog_revision: p.catalog_revision,
            settings_revision: p.settings_revision,
            pool_snapshot: p.pool_snapshot,
            plan: d(180),
            scheduler_receipt: d(183),
            job: p.job,
            expires_at: p.deadline.min(binding.observed_at + max_age),
        };
        let devices = [
            place::Device {
                id: d(184),
                node: 1,
                kind: place::DeviceKind::Cpu,
                pool: 1,
                driver: d(185),
                effective_support: d(186),
            },
            place::Device {
                id: d(187),
                node: 1,
                kind: place::DeviceKind::IntegratedGpu,
                pool: 1,
                driver: d(188),
                effective_support: d(189),
            },
        ];
        let pools = [pl::Pool {
            id: 1,
            node: 1,
            kind: pl::PoolKind::HostRam,
            budget: 100,
            os_reserve: 10,
            margin: 10,
        }];
        let topology = place::Topology::Hybrid {
            total_layers: 4,
            segments: vec![
                place::Segment {
                    device: d(184),
                    first_layer: 0,
                    end_layer: 2,
                    tensor_manifest: d(190),
                    support: d(191),
                    memory: place::Memory {
                        weights: 15,
                        kv: 5,
                        scratch: 2,
                        other: 2,
                    },
                },
                place::Segment {
                    device: d(187),
                    first_layer: 2,
                    end_layer: 4,
                    tensor_manifest: d(192),
                    support: d(193),
                    memory: place::Memory {
                        weights: 15,
                        kv: 5,
                        scratch: 3,
                        other: 3,
                    },
                },
            ],
        };
        place::prepare(
            binding,
            &devices,
            &pools,
            topology,
            review,
            100,
            max_age,
            &mut PlacementAuthority(true),
        )
        .map_err(|e| format!("{e:?}"))
    }

    #[tokio::test]
    async fn trial_deadline_cannot_exceed_effective_topology_lifetime() -> Result<(), String> {
        let p = pool().await?;
        let mut m = manifest(Goal::Capacity);
        m.key.kind = Kind::HybridPlacement;
        let c = catalog(m)?;
        let s = settings(m, &c, i::Mode::TrialOnly)?;
        let run = campaign(m, &c, &s)?;
        let mut plan = plan(&run);
        plan.placement = Some(d(180));
        let reviewed = placement_for_with_age(&plan, 12)?;
        assert_eq!(reviewed.valid_until(), 107);
        let j = tr::Journal::new(p, m.key.scope, d(140)).map_err(|e| format!("{e:?}"))?;
        let mut sup = tr::Supervisor::new(
            j,
            run,
            Runtime {
                unknown: false,
                stopped: false,
            },
            d(92),
            d(141),
        )
        .map_err(|e| format!("{e:?}"))?;
        let mut l = ledger()?;
        assert_eq!(
            sup.start_placement(
                &mut l,
                &c,
                &s,
                m,
                plan,
                reviewed,
                &mut PlacementAuthority(true),
                &mut Authority(true),
                100,
                20,
            )
            .await,
            Err(tr::Error::Expired)
        );
        assert!(sup.active().is_none());
        assert_eq!(l.available(1), Ok(80));
        Ok(())
    }

    #[tokio::test]
    async fn hybrid_trial_persists_topology_digest_and_reserves_only_once() -> Result<(), String> {
        let p = pool().await?;
        let mut m = manifest(Goal::Capacity);
        m.key.kind = Kind::HybridPlacement;
        let c = catalog(m)?;
        let s = settings(m, &c, i::Mode::TrialOnly)?;
        let run = campaign(m, &c, &s)?;
        let mut plan = plan(&run);
        let j = tr::Journal::new(p.clone(), m.key.scope, d(140)).map_err(|e| format!("{e:?}"))?;
        let mut sup = tr::Supervisor::new(
            j,
            run,
            Runtime {
                unknown: false,
                stopped: false,
            },
            d(92),
            d(141),
        )
        .map_err(|e| format!("{e:?}"))?;
        let mut l = ledger()?;
        let mut a = Authority(true);
        assert_eq!(
            sup.start(&mut l, &c, &s, m, plan.clone(), &mut a, 100, 20)
                .await,
            Err(tr::Error::Unauthorized)
        );
        assert_eq!(l.available(1), Ok(80));
        let legacy = plan.digest().map_err(|e| format!("{e:?}"))?;
        plan.placement = Some(d(180));
        assert_ne!(plan.digest(), Ok(legacy));
        let t = sup
            .start_placement(
                &mut l,
                &c,
                &s,
                m,
                plan.clone(),
                placement_for(&plan)?,
                &mut PlacementAuthority(true),
                &mut a,
                100,
                20,
            )
            .await
            .map_err(|e| format!("{e:?}"))?;
        assert_eq!(t.reservation, plan.digest().map_err(|e| format!("{e:?}"))?);
        assert_eq!(l.available(1), Ok(30));
        let inspect = tr::Journal::new(p, m.key.scope, d(140)).map_err(|e| format!("{e:?}"))?;
        let pending = inspect.unresolved().await.map_err(|e| format!("{e:?}"))?;
        assert_eq!(pending[0].plan.placement, Some(d(180)));
        assert!(
            sup.poll(&mut l, &c, &s, m, &mut a, 101, 20)
                .await
                .map_err(|e| format!("{e:?}"))?
        );
        assert_eq!(l.available(1), Ok(80));
        assert!(
            inspect
                .unresolved()
                .await
                .map_err(|e| format!("{e:?}"))?
                .is_empty()
        );
        Ok(())
    }

    #[tokio::test]
    async fn hybrid_trial_rejects_revocation_and_memory_drift_before_dispatch() -> Result<(), String>
    {
        let p = pool().await?;
        let mut m = manifest(Goal::Capacity);
        m.key.kind = Kind::HybridPlacement;
        let c = catalog(m)?;
        let s = settings(m, &c, i::Mode::TrialOnly)?;
        let run = campaign(m, &c, &s)?;
        let mut plan = plan(&run);
        plan.placement = Some(d(180));
        let j = tr::Journal::new(p, m.key.scope, d(140)).map_err(|e| format!("{e:?}"))?;
        let mut sup = tr::Supervisor::new(
            j,
            run,
            Runtime {
                unknown: false,
                stopped: false,
            },
            d(92),
            d(141),
        )
        .map_err(|e| format!("{e:?}"))?;
        let mut l = ledger()?;
        let mut a = Authority(true);
        assert_eq!(
            sup.start_placement(
                &mut l,
                &c,
                &s,
                m,
                plan.clone(),
                placement_for(&plan)?,
                &mut PlacementAuthority(false),
                &mut a,
                100,
                20
            )
            .await,
            Err(tr::Error::Placement(StrategyError::Unconfirmed))
        );
        let reviewed = placement_for(&plan)?;
        plan.demands[0].kv += 1;
        assert_eq!(
            sup.start_placement(
                &mut l,
                &c,
                &s,
                m,
                plan.clone(),
                reviewed,
                &mut PlacementAuthority(true),
                &mut a,
                100,
                20
            )
            .await,
            Err(tr::Error::Drift)
        );
        assert_eq!(l.available(1), Ok(80));
        assert!(sup.active().is_none());
        assert_eq!(sup.campaign().state(), w::State::Ready);
        Ok(())
    }

    #[tokio::test]
    async fn completed_trial_archive_and_replay_fence_survive_restart() -> Result<(), String> {
        use ai_performance::experiments::campaign::provenance;
        let p = pool().await?;
        let m = manifest(Goal::Capacity);
        let c = catalog(m)?;
        let s = settings(m, &c, i::Mode::TrialOnly)?;
        let run = campaign(m, &c, &s)?;
        let review = run.review();
        let mut plan = plan(&run);
        let j = tr::Journal::new(p.clone(), m.key.scope, d(140)).map_err(|e| format!("{e:?}"))?;
        let mut sup = tr::Supervisor::new(
            j,
            run,
            Runtime {
                unknown: false,
                stopped: false,
            },
            d(92),
            d(141),
        )
        .map_err(|e| format!("{e:?}"))?;
        let mut l = ledger()?;
        let mut a = Authority(true);
        while sup.campaign().state() == w::State::Ready {
            plan.step = sup.campaign().steps()[sup.raw().len()];
            plan.job = u64::from(plan.step.sequence);
            sup.start(&mut l, &c, &s, m, plan.clone(), &mut a, 101, 20)
                .await
                .map_err(|e| format!("{e:?}"))?;
            assert!(
                sup.poll(&mut l, &c, &s, m, &mut a, 101, 20)
                    .await
                    .map_err(|e| format!("{e:?}"))?
            );
        }
        assert_eq!(sup.campaign().state(), w::State::Complete);
        assert_eq!(l.available(1), Ok(80));
        let (_, sealed) = sup.seal(bundle(m)).await.map_err(|e| format!("{e:?}"))?;
        assert!(!sealed.is_empty());
        let mut blobs = std::collections::BTreeMap::new();
        for r in sup.raw() {
            let b = provenance::encode_raw(r).map_err(|e| format!("{e:?}"))?;
            blobs.insert(cod::hash(&b), b);
        }
        drop(sup);
        let new = tr::Journal::new(p.clone(), m.key.scope, d(142)).map_err(|e| format!("{e:?}"))?;
        let archive = new
            .archive(review, |scope, id, max| {
                if scope != m.key.scope {
                    return None;
                }
                blobs.get(&id).filter(|v| v.len() <= max).cloned()
            })
            .await
            .map_err(|e| format!("{e:?}"))?;
        assert_eq!(archive.boot, d(140));
        assert_eq!(archive.records.len(), 7);
        assert_eq!(archive.raw.len(), 7);
        struct AsyncRead<'a> {
            scope: Digest,
            blobs: &'a std::collections::BTreeMap<Digest, Vec<u8>>,
        }
        impl tr::evidence::Reader for AsyncRead<'_> {
            async fn read(&mut self, scope: Digest, digest: Digest, max: usize) -> Option<Vec<u8>> {
                if scope != self.scope { return None; }
                self.blobs.get(&digest).filter(|v| v.len() <= max).cloned()
            }
        }
        let restored = new.archive_stored(review, &mut AsyncRead { scope: m.key.scope, blobs: &blobs })
            .await.map_err(|e| format!("{e:?}"))?;
        assert_eq!(restored.records, archive.records);
        assert_eq!(restored.raw.len(), archive.raw.len());
        assert!(matches!(new.archive_stored(review,
            &mut AsyncRead { scope: d(99), blobs: &blobs }).await, Err(tr::Error::Storage)));
        assert!(matches!(
            new.archive(review, |_, _, _| Some(vec![0])).await,
            Err(tr::Error::Corrupt)
        ));
        let run = campaign(m, &c, &s)?;
        let mut retry = self::plan(&run);
        retry.boot = d(142);
        let mut sup = tr::Supervisor::new(
            new,
            run,
            Runtime {
                unknown: false,
                stopped: false,
            },
            d(92),
            d(141),
        )
        .map_err(|e| format!("{e:?}"))?;
        let mut fresh = ledger()?;
        assert_eq!(
            sup.start(&mut fresh, &c, &s, m, retry, &mut a, 101, 20)
                .await,
            Err(tr::Error::Conflict)
        );
        assert_eq!(fresh.available(1), Ok(80));
        assert_eq!(sup.campaign().state(), w::State::Ready);
        Ok(())
    }
    #[tokio::test]
    async fn partial_history_is_inspectable_but_not_archivable_or_replayed() -> Result<(), String> {
        let p = pool().await?;
        let m = manifest(Goal::Speed);
        let c = catalog(m)?;
        let s = settings(m, &c, i::Mode::TrialOnly)?;
        let run = campaign(m, &c, &s)?;
        let review = run.review();
        let plan = plan(&run);
        let j = tr::Journal::new(p.clone(), m.key.scope, d(140)).map_err(|e| format!("{e:?}"))?;
        let mut sup = tr::Supervisor::new(
            j,
            run,
            Runtime {
                unknown: false,
                stopped: false,
            },
            d(92),
            d(141),
        )
        .map_err(|e| format!("{e:?}"))?;
        let mut l = ledger()?;
        let mut a = Authority(true);
        sup.start(&mut l, &c, &s, m, plan.clone(), &mut a, 100, 20)
            .await
            .map_err(|e| format!("{e:?}"))?;
        sup.poll(&mut l, &c, &s, m, &mut a, 101, 20)
            .await
            .map_err(|e| format!("{e:?}"))?;
        drop(sup);
        let j = tr::Journal::new(p, m.key.scope, d(140)).map_err(|e| format!("{e:?}"))?;
        assert_eq!(
            j.history(review).await.map_err(|e| format!("{e:?}"))?.len(),
            1
        );
        assert!(matches!(
            j.archive(review, |_, _, _| None).await,
            Err(tr::Error::Busy)
        ));
        let mut wrong = review;
        wrong.approval = d(99);
        assert_eq!(j.history(wrong).await, Err(tr::Error::Corrupt));
        let run = campaign(m, &c, &s)?;
        let mut sup = tr::Supervisor::new(
            j,
            run,
            Runtime {
                unknown: false,
                stopped: false,
            },
            d(92),
            d(141),
        )
        .map_err(|e| format!("{e:?}"))?;
        assert_eq!(
            sup.start(&mut l, &c, &s, m, plan, &mut a, 101, 20).await,
            Err(tr::Error::Conflict)
        );
        assert_eq!(l.available(1), Ok(80));
        Ok(())
    }
    #[tokio::test]
    async fn incomplete_campaign_cannot_seal_or_read_completed_history() -> Result<(), String> {
        let p = pool().await?;
        let m = manifest(Goal::Speed);
        let c = catalog(m)?;
        let s = settings(m, &c, i::Mode::TrialOnly)?;
        let run = campaign(m, &c, &s)?;
        let j = tr::Journal::new(p.clone(), m.key.scope, d(140)).map_err(|e| format!("{e:?}"))?;
        let inspect = tr::Journal::new(p, m.key.scope, d(140)).map_err(|e| format!("{e:?}"))?;
        assert_eq!(inspect.completed(&run).await, Err(tr::Error::Busy));
        let sup = tr::Supervisor::new(
            j,
            run,
            Runtime {
                unknown: false,
                stopped: false,
            },
            d(92),
            d(141),
        )
        .map_err(|e| format!("{e:?}"))?;
        assert_eq!(sup.seal(bundle(m)).await, Err(tr::Error::Busy));
        Ok(())
    }
    #[tokio::test]
    async fn trial_supervisor_rejects_approval_substitution() -> Result<(), String> {
        let p = pool().await?;
        let m = manifest(Goal::Speed);
        let c = catalog(m)?;
        let s = settings(m, &c, i::Mode::TrialOnly)?;
        let run = campaign(m, &c, &s)?;
        assert_eq!(run.approval(), d(92));
        let j = tr::Journal::new(p, m.key.scope, d(140)).map_err(|e| format!("{e:?}"))?;
        assert!(matches!(
            tr::Supervisor::new(
                j,
                run,
                Runtime {
                    unknown: false,
                    stopped: false
                },
                d(99),
                d(141)
            ),
            Err(tr::Error::Invalid)
        ));
        Ok(())
    }
    #[tokio::test]
    async fn trial_supervisor_records_intent_and_releases_only_after_result() -> Result<(), String>
    {
        let p = pool().await?;
        let m = manifest(Goal::Speed);
        let c = catalog(m)?;
        let s = settings(m, &c, i::Mode::TrialOnly)?;
        let run = campaign(m, &c, &s)?;
        let plan = plan(&run);
        assert_eq!(plan.route(), Ok(tr::Route::StableBaseline));
        let j = tr::Journal::new(p.clone(), m.key.scope, d(140)).map_err(|e| format!("{e:?}"))?;
        let mut sup = tr::Supervisor::new(
            j,
            run,
            Runtime {
                unknown: false,
                stopped: false,
            },
            d(92),
            d(141),
        )
        .map_err(|e| format!("{e:?}"))?;
        let mut l = ledger()?;
        let mut a = Authority(true);
        sup.start(&mut l, &c, &s, m, plan, &mut a, 100, 20)
            .await
            .map_err(|e| format!("{e:?}"))?;
        assert_eq!(l.available(1), Ok(30));
        let inspect = tr::Journal::new(p, m.key.scope, d(140)).map_err(|e| format!("{e:?}"))?;
        assert_eq!(
            inspect.unresolved().await.map_err(|e| format!("{e:?}"))?[0].state,
            tr::State::Running
        );
        assert!(
            sup.poll(&mut l, &c, &s, m, &mut a, 101, 20)
                .await
                .map_err(|e| format!("{e:?}"))?
        );
        assert_eq!(l.available(1), Ok(80));
        assert_eq!(sup.raw().len(), 1);
        assert!(
            inspect
                .unresolved()
                .await
                .map_err(|e| format!("{e:?}"))?
                .is_empty()
        );
        Ok(())
    }
    #[tokio::test]
    async fn rejected_correlated_start_ack_stops_and_persists_ticket() -> Result<(), String> {
        use std::{cell::Cell, rc::Rc};

        struct RuntimeWithStop(Rc<Cell<Option<ad::Ticket>>>);
        impl ad::Adapter for RuntimeWithStop {
            fn start(&mut self, step: w::Step, reservation: Digest) -> Result<ad::Ticket, ad::StartError> {
                Ok(ad::Ticket { step, reservation, execution: d(151) })
            }
            fn poll(&mut self, _: ad::Ticket) -> ad::Poll { ad::Poll::Unknown }
            fn request_stop(&mut self, ticket: ad::Ticket) { self.0.set(Some(ticket)); }
        }
        struct RejectAck;
        impl tr::Authority for RejectAck {
            fn global_ready(&mut self, _: Digest, _: Digest) -> bool { true }
            fn authorize(&mut self, _: &tr::Plan, _: tr::Route, _: Digest) -> bool { true }
            fn started(&mut self, _: &tr::Record, _: ad::Ticket) -> bool { false }
            fn no_effect(&mut self, _: &tr::Record) -> Option<Digest> { None }
            fn finished(&mut self, _: &tr::Record, _: ad::Ticket, _: &col::Raw, _: Digest)
                -> Option<Digest> { None }
            fn cleanup(&mut self, _: &tr::Record, _: Digest, _: Digest) -> bool { false }
        }
        let p = pool().await?;
        let m = manifest(Goal::Speed);
        let c = catalog(m)?;
        let s = settings(m, &c, i::Mode::TrialOnly)?;
        let run = campaign(m, &c, &s)?;
        let plan = plan(&run);
        let expected = ad::Ticket {
            step: plan.step,
            reservation: plan.digest().map_err(|e| format!("{e:?}"))?,
            execution: d(151),
        };
        let j = tr::Journal::new(p.clone(), m.key.scope, d(140)).map_err(|e| format!("{e:?}"))?;
        let stopped = Rc::new(Cell::new(None));
        let mut sup = tr::Supervisor::new(
            j, run, RuntimeWithStop(Rc::clone(&stopped)), d(92), d(141),
        ).map_err(|e| format!("{e:?}"))?;
        let mut l = ledger()?;
        assert_eq!(
            sup.start(&mut l, &c, &s, m, plan, &mut RejectAck, 100, 20).await,
            Err(tr::Error::Uncertain)
        );
        assert_eq!(stopped.get(), Some(expected));
        assert_eq!(l.available(1), Ok(30));
        assert_eq!(sup.campaign().state(), w::State::Unknown);
        let inspect = tr::Journal::new(p, m.key.scope, d(140)).map_err(|e| format!("{e:?}"))?;
        let rows = inspect.unresolved().await.map_err(|e| format!("{e:?}"))?;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].state, tr::State::Unknown);
        assert_eq!(rows[0].execution, Some(expected.execution));
        assert_eq!(rows[0].reservation, expected.reservation);
        assert!(sup.raw().is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn stored_poll_denied_retains_credits_and_durable_unknown() -> Result<(), String> {
        use ai_performance::experiments::campaign::trial::evidence;
        struct Denied { observed: Option<Digest> }
        impl evidence::Store for Denied {
            async fn persist(&mut self, object: &evidence::Object) -> bool {
                assert_eq!(ai_performance::experiments::campaign::codec::hash(object.bytes()), object.digest());
                self.observed = Some(object.reservation());
                false
            }
        }
        let p = pool().await?;
        let m = manifest(Goal::Speed);
        let c = catalog(m)?;
        let s = settings(m, &c, i::Mode::TrialOnly)?;
        let run = campaign(m, &c, &s)?;
        let plan = plan(&run);
        let j = tr::Journal::new(p.clone(), m.key.scope, d(140)).map_err(|e| format!("{e:?}"))?;
        let mut sup = tr::Supervisor::new(j, run, Runtime { unknown: false, stopped: false },
            d(92), d(141)).map_err(|e| format!("{e:?}"))?;
        let mut l = ledger()?;
        let mut a = Authority(true);
        let ticket = sup.start(&mut l, &c, &s, m, plan, &mut a, 100, 20)
            .await.map_err(|e| format!("{e:?}"))?;
        let mut store = Denied { observed: None };
        assert_eq!(sup.poll_stored(&mut l, &c, &s, m, &mut a, &mut store, &mut || 102, 20).await,
            Err(tr::Error::Unauthorized));
        assert_eq!(store.observed, Some(ticket.reservation));
        assert_eq!(l.available(1), Ok(30));
        assert!(sup.raw().is_empty());
        let inspect = tr::Journal::new(p, m.key.scope, d(140)).map_err(|e| format!("{e:?}"))?;
        let rows = inspect.unresolved().await.map_err(|e| format!("{e:?}"))?;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].state, tr::State::Unknown);
        Ok(())
    }


    #[tokio::test]
    async fn stored_poll_refreshes_after_successful_cas_before_releasing_credits() -> Result<(), String> {
        use ai_performance::experiments::campaign::trial::evidence;
        use std::{cell::Cell, rc::Rc};

        struct Stored(Rc<Cell<bool>>);
        impl evidence::Store for Stored {
            async fn persist(&mut self, _: &evidence::Object) -> bool {
                self.0.set(true);
                true
            }
        }
        // Unavailable/cancelled snapshot, revoked settings, changed manifest,
        // and a valid fresh snapshot. A successful CAS alone is insufficient.
        for scenario in 0..4 {
            let p = pool().await?;
            let m = manifest(Goal::Speed);
            let c = catalog(m)?;
            let s = settings(m, &c, i::Mode::TrialOnly)?;
            let run = campaign(m, &c, &s)?;
            let plan = plan(&run);
            let j = tr::Journal::new(p.clone(), m.key.scope, d(140))
                .map_err(|e| format!("{e:?}"))?;
            let mut sup = tr::Supervisor::new(j, run, Runtime { unknown: false, stopped: false },
                d(92), d(141)).map_err(|e| format!("{e:?}"))?;
            let mut l = ledger()?;
            let mut a = Authority(true);
            sup.start(&mut l, &c, &s, m, plan, &mut a, 100, 20)
                .await.map_err(|e| format!("{e:?}"))?;
            let initial = tr::PollSnapshot { catalog: c, settings: s, manifest: m };
            let persisted = Rc::new(Cell::new(false));
            let mut store = Stored(Rc::clone(&persisted));
            let mut calls = 0;
            let mut refresh = || {
                assert!(persisted.get());
                calls += 1;
                if scenario == 0 { return None; }
                let catalog = catalog(m).ok()?;
                let settings = if scenario == 1 { i::Settings::default() }
                    else { settings(m, &catalog, i::Mode::TrialOnly).ok()? };
                let manifest = if scenario == 2 { manifest(Goal::Capacity) } else { m };
                Some(tr::PollSnapshot { catalog, settings, manifest })
            };
            let outcome = sup.poll_stored_refreshed(&mut l, &initial, &mut a,
                &mut store, &mut || 102, 20, &mut refresh).await;
            assert_eq!(calls, 1);
            let inspect = tr::Journal::new(p, m.key.scope, d(140))
                .map_err(|e| format!("{e:?}"))?;
            let rows = inspect.unresolved().await.map_err(|e| format!("{e:?}"))?;
            if scenario == 3 {
                assert_eq!(outcome, Ok(true));
                assert!(rows.is_empty());
                assert_eq!(l.available(1), Ok(80));
                assert_eq!(sup.raw().len(), 1);
            } else {
                assert_eq!(outcome, Err(tr::Error::Unauthorized));
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0].state, tr::State::Unknown);
                assert_eq!(l.available(1), Ok(30));
                assert!(sup.raw().is_empty());
            }
        }
        Ok(())
    }


    #[tokio::test]
    async fn refreshed_start_fences_preflight_intent_and_ack_boundaries() -> Result<(), String> {
        use std::{cell::Cell, rc::Rc};
        struct Tracked {
            started: Rc<Cell<bool>>,
            stopped: Rc<Cell<bool>>,
        }
        impl ad::Adapter for Tracked {
            fn start(&mut self, step: w::Step, reservation: Digest) -> Result<ad::Ticket, ad::StartError> {
                self.started.set(true);
                Ok(ad::Ticket { step, reservation, execution: d(151) })
            }
            fn poll(&mut self, _: ad::Ticket) -> ad::Poll { ad::Poll::Pending }
            fn request_stop(&mut self, _: ad::Ticket) { self.stopped.set(true); }
        }
        // Reject after preflight, after intent, after Running ACK, clock
        // expiry after intent, and a fully authorized start.
        for scenario in 0..5 {
            let p = pool().await?;
            let m = manifest(Goal::Speed);
            let c = catalog(m)?;
            let s = settings(m, &c, i::Mode::TrialOnly)?;
            let run = campaign(m, &c, &s)?;
            let plan = plan(&run);
            let j = tr::Journal::new(p.clone(), m.key.scope, d(140))
                .map_err(|e| format!("{e:?}"))?;
            let started = Rc::new(Cell::new(false));
            let stopped = Rc::new(Cell::new(false));
            let mut sup = tr::Supervisor::new(j, run, Tracked {
                started: Rc::clone(&started), stopped: Rc::clone(&stopped),
            }, d(92), d(141)).map_err(|e| format!("{e:?}"))?;
            let mut l = ledger()?;
            let mut auth = Authority(true);
            let initial = tr::PollSnapshot { catalog: c, settings: s, manifest: m };
            let phase = Cell::new(0);
            let mut refresh = || {
                let next = phase.get() + 1;
                phase.set(next);
                if scenario < 3 && next == scenario + 1 { return None; }
                let catalog = catalog(m).ok()?;
                let settings = settings(m, &catalog, i::Mode::TrialOnly).ok()?;
                Some(tr::PollSnapshot { catalog, settings, manifest: m })
            };
            let mut clock = || if scenario == 3 && phase.get() >= 2 { 114 } else { 100 };
            let result = sup.start_refreshed(&mut l, &initial, plan, &mut auth,
                &mut clock, 20, &mut refresh).await;
            let inspect = tr::Journal::new(p, m.key.scope, d(140))
                .map_err(|e| format!("{e:?}"))?;
            let rows = inspect.unresolved().await.map_err(|e| format!("{e:?}"))?;
            match scenario {
                0 => {
                    assert_eq!(result, Err(tr::Error::Unauthorized));
                    assert!(rows.is_empty());
                    assert_eq!(l.available(1), Ok(80));
                }
                1 | 3 => {
                    assert_eq!(result, Err(if scenario == 3 { tr::Error::Expired } else { tr::Error::Unauthorized }));
                    assert_eq!(rows.len(), 1);
                    assert_eq!(rows[0].state, tr::State::Unknown);
                    assert_eq!(rows[0].execution, None);
                    assert_eq!(l.available(1), Ok(30));
                }
                2 => {
                    assert_eq!(result, Err(tr::Error::Unauthorized));
                    assert_eq!(rows.len(), 1);
                    assert_eq!(rows[0].state, tr::State::Unknown);
                    assert_eq!(rows[0].execution, Some(d(151)));
                    assert_eq!(l.available(1), Ok(30));
                }
                _ => {
                    assert!(result.is_ok());
                    assert_eq!(rows.len(), 1);
                    assert_eq!(rows[0].state, tr::State::Running);
                    assert_eq!(l.available(1), Ok(30));
                }
            }
            assert_eq!(started.get(), scenario == 2 || scenario == 4);
            assert_eq!(stopped.get(), scenario == 2);
        }
        Ok(())
    }


    #[tokio::test]
    async fn campaign_worklist_preflight_rejects_late_drift_before_effects() -> Result<(), String> {
        let p = pool().await?;
        let m = manifest(Goal::Speed);
        let c = catalog(m)?;
        let s = settings(m, &c, i::Mode::TrialOnly)?;
        let run = campaign(m, &c, &s)?;
        let template = plan(&run);
        let plans: Vec<_> = run.steps().iter().map(|step| {
            let mut item = template.clone();
            item.step = *step;
            item.job = u64::from(step.sequence);
            item
        }).collect();
        let j = tr::Journal::new(p.clone(), m.key.scope, d(140))
            .map_err(|e| format!("{e:?}"))?;
        let sup = tr::Supervisor::new(j, run, Runtime { unknown: false, stopped: false },
            d(92), d(141)).map_err(|e| format!("{e:?}"))?;
        assert_eq!(sup.validate_worklist(&plans), Ok(()));
        assert_eq!(sup.validate_worklist(&plans[..plans.len()-1]), Err(tr::Error::Drift));
        let last = plans.len()-1;
        let mut changed = plans.clone();
        changed[last].job = plans[0].job;
        assert_eq!(sup.validate_worklist(&changed), Err(tr::Error::Drift));
        changed = plans.clone();
        changed[last].approval = d(199);
        assert_eq!(sup.validate_worklist(&changed), Err(tr::Error::Drift));
        changed = plans.clone();
        changed.swap(0, last);
        assert_eq!(sup.validate_worklist(&changed), Err(tr::Error::Drift));
        assert!(sup.active().is_none());
        assert!(!sup.requires_recovery());
        let inspect = tr::Journal::new(p, m.key.scope, d(140))
            .map_err(|e| format!("{e:?}"))?;
        assert!(inspect.unresolved().await.map_err(|e| format!("{e:?}"))?.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn stop_only_keeps_unknown_and_ledger_fenced() -> Result<(), String> {
        use std::{cell::RefCell, rc::Rc};
        struct Tracked(Rc<RefCell<Vec<ad::Ticket>>>);
        impl ad::Adapter for Tracked {
            fn start(&mut self, step: w::Step, reservation: Digest) -> Result<ad::Ticket, ad::StartError> {
                Ok(ad::Ticket { step, reservation, execution: d(151) })
            }
            fn poll(&mut self, _: ad::Ticket) -> ad::Poll { ad::Poll::Pending }
            fn request_stop(&mut self, t: ad::Ticket) { self.0.borrow_mut().push(t); }
        }
        let p = pool().await?;
        let m = manifest(Goal::Speed);
        let c = catalog(m)?;
        let s = settings(m, &c, i::Mode::TrialOnly)?;
        let run = campaign(m, &c, &s)?;
        let plan = plan(&run);
        let j = tr::Journal::new(p.clone(), m.key.scope, d(140))
            .map_err(|e| format!("{e:?}"))?;
        let stops = Rc::new(RefCell::new(Vec::new()));
        let mut sup = tr::Supervisor::new(j, run, Tracked(Rc::clone(&stops)),
            d(92), d(141)).map_err(|e| format!("{e:?}"))?;
        let mut l = ledger()?;
        let mut a = Authority(true);
        assert_eq!(sup.request_stop_only(), None);
        let ticket = sup.start(&mut l, &c, &s, m, plan, &mut a, 100, 20)
            .await.map_err(|e| format!("{e:?}"))?;
        sup.stop().await.map_err(|e| format!("{e:?}"))?;
        assert!(sup.requires_recovery());
        assert_eq!(sup.request_stop_only(), Some(ticket));
        assert_eq!(sup.stop().await, Err(tr::Error::RecoveryRequired));
        assert_eq!(&*stops.borrow(), &[ticket, ticket, ticket]);
        assert_eq!(l.available(1), Ok(30));
        let inspect = tr::Journal::new(p, m.key.scope, d(140))
            .map_err(|e| format!("{e:?}"))?;
        let rows = inspect.unresolved().await.map_err(|e| format!("{e:?}"))?;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].state, tr::State::Unknown);
        assert_eq!(rows[0].execution, Some(ticket.execution));
        Ok(())
    }


    #[tokio::test]
    async fn finalize_stored_requires_exact_raw_root_and_independent_authority() -> Result<(), String> {
        use ai_performance::experiments::campaign::{trial::evidence as ev, provenance, sqlite};
        use std::{cell::Cell, collections::BTreeMap};
        struct Cas {
            raw: BTreeMap<Digest, Vec<u8>>,
            root: Option<(Digest, Vec<u8>)>,
            corrupt_root: bool,
        }
        impl ev::Reader for Cas {
            async fn read(&mut self, scope: Digest, digest: Digest, max: usize) -> Option<Vec<u8>> {
                if scope != d(1) { return None; }
                self.raw.get(&digest).filter(|v| v.len() <= max).cloned()
            }
        }
        impl ev::RootStore for Cas {
            async fn persist_root(&mut self, root: &ev::Root) -> bool {
                if root.scope() != d(1) || root.campaign() != d(90) { return false; }
                self.root = Some((root.digest(), root.bytes().to_vec()));
                true
            }
            async fn read_root(&mut self, scope: Digest, digest: Digest, max: usize) -> Option<Vec<u8>> {
                let (id, bytes) = self.root.as_ref()?;
                if scope != d(1) || *id != digest || bytes.len() > max { return None; }
                let mut bytes = bytes.clone();
                if self.corrupt_root { bytes[0] ^= 1; }
                Some(bytes)
            }
        }
        let p = pool().await?;
        let m = manifest(Goal::Speed);
        let c = catalog(m)?;
        let s = settings(m, &c, i::Mode::TrialOnly)?;
        let run = campaign(m, &c, &s)?;
        let template = plan(&run);
        let plans: Vec<_> = run.steps().iter().map(|step| {
            let mut item = template.clone();
            item.step = *step;
            item.job = u64::from(step.sequence);
            item
        }).collect();
        let j = tr::Journal::new(p.clone(), m.key.scope, d(140))
            .map_err(|e| format!("{e:?}"))?;
        let mut sup = tr::Supervisor::new(j, run, Runtime { unknown: false, stopped: false },
            d(92), d(141)).map_err(|e| format!("{e:?}"))?;
        let mut l = pl::Ledger::new(&[pl::Pool {
            id: 1, node: 1, kind: pl::PoolKind::HostRam, budget: 100, os_reserve: 10, margin: 10,
        }], pl::Limits { pools: 1, demands: 4, candidates: 4, jobs: 32 })
            .map_err(|e| format!("{e:?}"))?;
        let mut a = Authority(true);
        for plan in plans {
            sup.start(&mut l, &c, &s, m, plan, &mut a, 101, 20)
                .await.map_err(|e| format!("{e:?}"))?;
            assert!(sup.poll(&mut l, &c, &s, m, &mut a, 101, 20)
                .await.map_err(|e| format!("{e:?}"))?);
        }
        assert_eq!(sup.campaign().state(), w::State::Complete);
        assert_eq!(l.available(1), Ok(80));
        let raw: BTreeMap<_, _> = sup.raw().iter().map(|r| {
            let bytes = provenance::encode_raw(r).map_err(|e| format!("{e:?}"))?;
            Ok::<_, String>((cod::hash(&bytes), bytes))
        }).collect::<Result<_, _>>()?;
        for scenario in 0..8 {
            let mut cas = Cas { raw: raw.clone(), root: None, corrupt_root: scenario == 1 };
            if scenario == 0 { cas.raw.clear(); }
            let reads = Cell::new(0);
            let mut refresh = || {
                reads.set(reads.get() + 1);
                if scenario == 3 && reads.get() == 3 { return None; }
                let catalog = catalog(m).ok()?;
                let settings = settings(m, &catalog, i::Mode::TrialOnly).ok()?;
                Some(tr::PollSnapshot { catalog, settings, manifest: m })
            };
            let result = sup.finalize_stored(bundle(m), d(200), &mut cas, &mut a,
                super::Authority(scenario != 2), collection_policy(),
                ev::Assessment::Speed { budget: budget(), policy: speed_policy() },
                &mut || 102, &mut refresh).await;
            match scenario {
                0 => { assert!(matches!(result, Err(ev::FinalizeError::Trial(tr::Error::Storage)))); assert!(cas.root.is_none()); }
                1 => assert!(matches!(result, Err(ev::FinalizeError::Integrity))),
                2 => assert!(matches!(result, Err(ev::FinalizeError::Collection(col::Error::Unauthenticated)))),
                3 => assert!(matches!(result, Err(ev::FinalizeError::Trial(tr::Error::Unauthorized)))),
                _ => {
                    let finalized = result.map_err(|e| format!("{e:?}"))?;
                    assert_eq!(finalized.campaign(), d(90));
                    assert_eq!(cas.root.as_ref().map(|(id, _)| *id), Some(finalized.root()));
                    let mut journal = sqlite::Journal::open_quiescent(p.clone(), m.key.scope)
                        .await.map_err(|e| format!("{e:?}"))?;
                    assert!(journal.entries().map_err(|e| format!("{e:?}"))?.is_empty());
                    let boot = if scenario == 4 { d(141) } else { d(140) };
                    let at = if scenario == 5 { 115 } else { 102 };
                    let mut registration_snapshot = || {
                        if scenario == 6 { return None; }
                        let catalog = catalog(m).ok()?;
                        let settings = settings(m, &catalog, i::Mode::TrialOnly).ok()?;
                        Some(tr::PollSnapshot { catalog, settings, manifest: m })
                    };
                    let registered = finalized.register(&mut journal, boot, &mut a,
                        &mut || at, &mut registration_snapshot).await;
                    let entries = journal.entries().map_err(|e| format!("{e:?}"))?;
                    if scenario < 7 {
                        assert!(entries.is_empty());
                        assert_eq!(registered, Err(match scenario {
                            4 => ev::FinalizeError::Binding,
                            5 => ev::FinalizeError::Expired,
                            _ => ev::FinalizeError::Trial(tr::Error::Unauthorized),
                        }));
                        continue;
                    }
                    registered.map_err(|e| format!("{e:?}"))?;
                    assert_eq!(entries.len(), 1);
                    assert_eq!(entries[0].attempt, d(90));
                    assert!(matches!(entries[0].decision, r::Decision::Speed { .. }));
                    assert!(entries[0].reservation.is_none());
                    assert!(entries[0].launch.is_none());
                }
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn trial_supervisor_unknown_start_keeps_reservation() -> Result<(), String> {
        let p = pool().await?;
        let m = manifest(Goal::Speed);
        let c = catalog(m)?;
        let s = settings(m, &c, i::Mode::TrialOnly)?;
        let run = campaign(m, &c, &s)?;
        let plan = plan(&run);
        let j = tr::Journal::new(p, m.key.scope, d(140)).map_err(|e| format!("{e:?}"))?;
        let mut sup = tr::Supervisor::new(
            j,
            run,
            Runtime {
                unknown: true,
                stopped: false,
            },
            d(92),
            d(141),
        )
        .map_err(|e| format!("{e:?}"))?;
        let mut l = ledger()?;
        let mut a = Authority(true);
        assert_eq!(
            sup.start(&mut l, &c, &s, m, plan, &mut a, 100, 20).await,
            Err(tr::Error::Uncertain)
        );
        assert_eq!(l.available(1), Ok(30));
        a.0 = false;
        assert_eq!(
            sup.reconcile(&mut l, d(172), &mut a).await,
            Err(tr::Error::Unauthorized)
        );
        a.0 = true;
        sup.reconcile(&mut l, d(172), &mut a)
            .await
            .map_err(|e| format!("{e:?}"))?;
        assert_eq!(l.available(1), Ok(80));
        assert_eq!(sup.campaign().state(), w::State::Cancelled);
        Ok(())
    }
    #[tokio::test]
    async fn trial_supervisor_restart_never_reissues_old_step() -> Result<(), String> {
        let p = pool().await?;
        let m = manifest(Goal::Speed);
        let c = catalog(m)?;
        let s = settings(m, &c, i::Mode::TrialOnly)?;
        let run = campaign(m, &c, &s)?;
        let plan = plan(&run);
        let j = tr::Journal::new(p.clone(), m.key.scope, d(140)).map_err(|e| format!("{e:?}"))?;
        let mut sup = tr::Supervisor::new(
            j,
            run,
            Runtime {
                unknown: false,
                stopped: false,
            },
            d(92),
            d(141),
        )
        .map_err(|e| format!("{e:?}"))?;
        let mut l = ledger()?;
        let mut a = Authority(true);
        sup.start(&mut l, &c, &s, m, plan, &mut a, 100, 20)
            .await
            .map_err(|e| format!("{e:?}"))?;
        drop(sup);
        let new = tr::Journal::new(p, m.key.scope, d(142)).map_err(|e| format!("{e:?}"))?;
        let records = new.unresolved().await.map_err(|e| format!("{e:?}"))?;
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].state, tr::State::Running);
        a.0 = false;
        assert_eq!(
            new.reconcile_old(&records[0], d(172), &mut a).await,
            Err(tr::Error::Unauthorized)
        );
        a.0 = true;
        new.reconcile_old(&records[0], d(172), &mut a)
            .await
            .map_err(|e| format!("{e:?}"))?;
        assert!(
            new.unresolved()
                .await
                .map_err(|e| format!("{e:?}"))?
                .is_empty()
        );
        // Old ledger remains untouched; host rebuilds accounting only after physical reconciliation.
        assert_eq!(l.available(1), Ok(30));
        Ok(())
    }
    #[tokio::test]
    async fn trial_supervisor_clock_or_deadline_fences_durable_reservation() -> Result<(), String> {
        for rejected_at in [99, 114] {
            let p = pool().await?;
            let m = manifest(Goal::Speed);
            let c = catalog(m)?;
            let s = settings(m, &c, i::Mode::TrialOnly)?;
            let run = campaign(m, &c, &s)?;
            let plan = plan(&run);
            let j = tr::Journal::new(p.clone(), m.key.scope, d(140))
                .map_err(|e| format!("{e:?}"))?;
            let mut sup = tr::Supervisor::new(
                j,
                run,
                Runtime {
                    unknown: false,
                    stopped: false,
                },
                d(92),
                d(141),
            )
            .map_err(|e| format!("{e:?}"))?;
            let mut l = ledger()?;
            let mut a = Authority(true);
            sup.start(&mut l, &c, &s, m, plan, &mut a, 100, 20)
                .await
                .map_err(|e| format!("{e:?}"))?;
            assert_eq!(
                sup.poll(&mut l, &c, &s, m, &mut a, rejected_at, 20).await,
                Err(tr::Error::Uncertain)
            );
            assert_eq!(l.available(1), Ok(30));
            assert!(sup.raw().is_empty());
            assert_eq!(sup.campaign().state(), w::State::Unknown);
            let inspect = tr::Journal::new(p, m.key.scope, d(140))
                .map_err(|e| format!("{e:?}"))?;
            assert_eq!(
                inspect.unresolved().await.map_err(|e| format!("{e:?}"))?[0].state,
                tr::State::Unknown
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn trial_supervisor_revoked_flag_stops_and_fences() -> Result<(), String> {
        let p = pool().await?;
        let m = manifest(Goal::Speed);
        let c = catalog(m)?;
        let mut s = settings(m, &c, i::Mode::TrialOnly)?;
        let run = campaign(m, &c, &s)?;
        let plan = plan(&run);
        let j = tr::Journal::new(p, m.key.scope, d(140)).map_err(|e| format!("{e:?}"))?;
        let mut sup = tr::Supervisor::new(
            j,
            run,
            Runtime {
                unknown: false,
                stopped: false,
            },
            d(92),
            d(141),
        )
        .map_err(|e| format!("{e:?}"))?;
        let mut l = ledger()?;
        let mut a = Authority(true);
        sup.start(&mut l, &c, &s, m, plan, &mut a, 100, 20)
            .await
            .map_err(|e| format!("{e:?}"))?;
        s.update(
            1,
            i::Setting {
                key: m.key,
                mode: i::Mode::Off,
                catalog_revision: 1,
                review: d(80),
                expires_at: 120,
            },
            &c,
            100,
            20,
        )
        .map_err(|e| format!("{e:?}"))?;
        assert_eq!(
            sup.poll(&mut l, &c, &s, m, &mut a, 101, 20).await,
            Err(tr::Error::Uncertain)
        );
        assert_eq!(l.available(1), Ok(30));
        assert_eq!(sup.campaign().state(), w::State::Unknown);
        assert!(sup.raw().is_empty());
        Ok(())
    }
}

#[test]
fn collector_expiry_includes_oldest_warmup_for_speed_and_capacity() -> Result<(), String> {
    for goal in [Goal::Speed, Goal::Capacity] {
        let m = manifest(goal);
        let c = catalog(m)?;
        let s = settings(m, &c, i::Mode::TrialOnly)?;
        let mut run = campaign(m, &c, &s)?;
        let mut raw = Vec::new();
        while run.state() == w::State::Ready {
            let at = if raw.is_empty() { 100 } else { 101 };
            let step = run
                .dispatch(&c, &s, m, at, 20)
                .map_err(|e| format!("{e:?}"))?;
            let r = raw_for(step, 100 + step.sequence as u8, at);
            run.finish(r.receipt, at).map_err(|e| format!("{e:?}"))?;
            raw.push(r);
        }
        let mut b = bundle(m);
        b.support.observed_at = 101;
        let v = col::collect(&run, b, &raw, collection_policy(), &mut Verifier(true), 110)
            .map_err(|e| format!("{e:?}"))?;
        let expiry = if goal == Goal::Speed {
            v.assess_speed(budget(), speed_policy(), 110)
                .map_err(|e| format!("{e:?}"))?
                .valid_until()
        } else {
            let mut short = shortfall(m);
            short.observed_at = 101;
            let mut q = quality(m);
            q.observed_at = 101;
            v.assess_capacity(short, q, limits(), &domains(), 110)
                .map_err(|e| format!("{e:?}"))?
                .valid_until()
        };
        assert_eq!(expiry, 120);
    }
    Ok(())
}

#[test]
fn adapter_rejects_repeated_reservation_and_execution() -> Result<(), String> {
    let m = manifest(Goal::Speed);
    let c = catalog(m)?;
    let s = settings(m, &c, i::Mode::TrialOnly)?;
    let mut driver = ad::Driver::new(
        FixtureAdapter {
            unknown: false,
            no_effect: false,
            wrong: false,
        },
        campaign(m, &c, &s)?,
    )
    .map_err(|e| format!("{e:?}"))?;
    driver
        .start(&c, &s, m, d(71), 100, 20)
        .map_err(|e| format!("{e:?}"))?;
    assert_eq!(driver.poll(100), Ok(true));
    assert_eq!(
        driver.start(&c, &s, m, d(71), 100, 20),
        Err(ad::Error::Invalid)
    );
    // Fixture deliberately reuses the same execution identity.
    assert_eq!(
        driver.start(&c, &s, m, d(72), 100, 20),
        Err(ad::Error::Unknown)
    );
    assert_eq!(driver.campaign().state(), w::State::Unknown);
    Ok(())
}

#[test]
fn independent_strategy_selection_and_disable_preserve_other_flags() -> Result<(), String> {
    let m = manifest(Goal::Speed);
    let a = support(m);
    let mut b = a;
    b.key.kind = if a.key.kind == Kind::Speculative {
        Kind::Moe
    } else {
        Kind::Speculative
    };
    b.key.variant = d(99);
    let catalog = i::Catalog::new(1, vec![a, b]).map_err(|e| format!("{e:?}"))?;
    let mut settings = i::Settings::default();
    let setting = |key, mode, review| i::Setting {
        key,
        mode,
        catalog_revision: 1,
        review,
        expires_at: 120,
    };
    settings
        .update(
            0,
            setting(a.key, i::Mode::TrialOnly, d(80)),
            &catalog,
            100,
            20,
        )
        .map_err(|e| format!("{e:?}"))?;
    assert_eq!(settings.effective(b.key, &catalog, 100, 20), i::Mode::Off);
    settings
        .update(
            1,
            setting(b.key, i::Mode::ReviewedUse, d(81)),
            &catalog,
            100,
            20,
        )
        .map_err(|e| format!("{e:?}"))?;
    settings
        .update(2, setting(a.key, i::Mode::Off, d(82)), &catalog, 100, 20)
        .map_err(|e| format!("{e:?}"))?;
    assert_eq!(settings.effective(a.key, &catalog, 100, 20), i::Mode::Off);
    assert_eq!(
        settings.effective(b.key, &catalog, 100, 20),
        i::Mode::ReviewedUse
    );
    Ok(())
}
