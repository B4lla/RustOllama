use ai_performance::planning::*;

fn limits() -> Limits {
    Limits {
        pools: 4,
        demands: 8,
        candidates: 8,
        jobs: 8,
    }
}
fn ledger() -> Result<Ledger, Error> {
    Ledger::new(
        &[
            Pool {
                id: 1,
                node: 1,
                kind: PoolKind::DedicatedVram,
                budget: 100,
                os_reserve: 10,
                margin: 10,
            },
            Pool {
                id: 2,
                node: 2,
                kind: PoolKind::HostRam,
                budget: 100,
                os_reserve: 20,
                margin: 10,
            },
        ],
        limits(),
    )
}
fn demand(pool: u64, weights: u64) -> Demand {
    Demand {
        pool,
        weights,
        kv: 5,
        scratch: 5,
        other: 0,
    }
}
fn request() -> Request {
    Request {
        workload: [1; 32],
        context: 4096,
        cache: Cache::Cold,
        output_tokens: 32,
        now: 100,
        max_age: 20,
        amortize_over: 2,
        top_k: 2,
        profile: Profile::Balanced,
    }
}
fn candidate(id: u64, remote: bool, decode: u64) -> Candidate {
    let key = Key {
        workload: [1; 32],
        environment: [2; 32],
        context: 4096,
    };
    Candidate {
        id,
        key,
        coordinator: 1,
        nodes: if remote { vec![1, 2] } else { vec![1] },
        demands: if remote {
            vec![demand(1, 30), demand(2, 30)]
        } else {
            vec![demand(1, 50)]
        },
        receipt: Some(Receipt {
            key,
            evidence: [3; 32],
            quality_evidence: [4; 32],
            observed_at: 90,
            completed_and_cleaned: true,
            quality_accepted_by_host: true,
            cache: Cache::Cold,
            timing: Timing {
                load_us: 20,
                prefill_us: 10,
                decode_us: decode,
                output_tokens: 32,
                average_power_mw: Some(50),
            },
            peaks: if remote {
                vec![(1, 40), (2, 40)]
            } else {
                vec![(1, 60)]
            },
        }),
    }
}
#[test]
fn shared_ram_is_one_budget() -> Result<(), Error> {
    let mut l = ledger()?;
    assert_eq!(
        l.reserve(1, &[demand(2, 30), demand(2, 30)]),
        Err(Error::Insufficient)
    );
    assert_eq!(l.available(2)?, 70);
    Ok(())
}
#[test]
fn reservations_are_atomic_and_fenced() -> Result<(), Error> {
    let mut l = ledger()?;
    l.reserve(1, &[demand(1, 50)])?;
    assert_eq!(
        l.reserve(2, &[demand(2, 10), demand(1, 20)]),
        Err(Error::Insufficient)
    );
    assert_eq!(l.available(2)?, 70);
    assert_eq!(l.release(1, false), Err(Error::ReleaseUnconfirmed));
    assert_eq!(l.available(1)?, 20);
    l.release(1, true)?;
    assert_eq!(l.available(1)?, 80);
    assert_eq!(l.reserve(1, &[demand(1, 10)]), Err(Error::Duplicate));
    Ok(())
}
#[test]
fn overflow_and_unknown_pool_are_rejected() -> Result<(), Error> {
    let mut l = ledger()?;
    assert!(l.reserve(1, &[demand(1, u64::MAX)]).is_err());
    assert_eq!(l.reserve(1, &[demand(9, 10)]), Err(Error::UnknownPool));
    Ok(())
}
#[test]
fn balanced_prefers_faster_local_and_local_ties() -> Result<(), Error> {
    let l = ledger()?;
    let p = rank(
        &l,
        &[candidate(1, true, 30), candidate(2, false, 20)],
        request(),
    )?;
    assert_eq!(p.ranked.first().map(|x| x.id), Some(2));
    let p = rank(
        &l,
        &[candidate(1, true, 20), candidate(2, false, 20)],
        request(),
    )?;
    assert_eq!(p.ranked.first().map(|x| x.id), Some(2));
    Ok(())
}
#[test]
fn faster_remote_can_win_and_top_k_is_bounded() -> Result<(), Error> {
    let p = rank(
        &ledger()?,
        &[candidate(1, true, 10), candidate(2, false, 20)],
        Request {
            top_k: 1,
            ..request()
        },
    )?;
    assert_eq!(p.ranked.len(), 1);
    assert_eq!(p.ranked.first().map(|x| x.id), Some(1));
    Ok(())
}
#[test]
fn manual_cannot_bypass_memory() -> Result<(), Error> {
    let mut l = ledger()?;
    l.reserve(1, &[demand(1, 60)])?;
    let p = rank(
        &l,
        &[candidate(1, false, 10)],
        Request {
            profile: Profile::Manual(1),
            ..request()
        },
    )?;
    assert!(p.ranked.is_empty());
    assert_eq!(
        p.excluded,
        vec![(1, Exclusion::Memory(Error::Insufficient))]
    );
    Ok(())
}
#[test]
fn stale_changed_and_missing_evidence() -> Result<(), Error> {
    let mut a = candidate(1, false, 10);
    a.key.environment = [9; 32];
    let mut b = candidate(2, false, 10);
    if let Some(r) = &mut b.receipt {
        r.observed_at = 79;
    }
    let mut c = candidate(3, false, 10);
    c.receipt = None;
    let p = rank(&ledger()?, &[a, b, c], request())?;
    assert_eq!(
        p.excluded,
        vec![
            (1, Exclusion::ChangedEnvironment),
            (2, Exclusion::StaleEvidence),
            (3, Exclusion::MissingEvidence)
        ]
    );
    Ok(())
}
#[test]
fn quality_and_cleanup_are_independent_gates() -> Result<(), Error> {
    let mut a = candidate(1, false, 10);
    if let Some(r) = &mut a.receipt {
        r.quality_accepted_by_host = false;
    }
    let mut b = candidate(2, false, 10);
    if let Some(r) = &mut b.receipt {
        r.completed_and_cleaned = false;
    }
    let p = rank(&ledger()?, &[a, b], request())?;
    assert_eq!(
        p.excluded,
        vec![(1, Exclusion::Quality), (2, Exclusion::Incomplete)]
    );
    Ok(())
}
#[test]
fn capacity_uses_tested_context_not_sum_of_ram() -> Result<(), Error> {
    let mut a = candidate(1, false, 20);
    a.key.context = 8192;
    if let Some(r) = &mut a.receipt {
        r.key = a.key;
    }
    let b = candidate(2, true, 10);
    let p = rank(
        &ledger()?,
        &[a, b],
        Request {
            profile: Profile::MaximumCapacity,
            ..request()
        },
    )?;
    assert_eq!(p.ranked.first().map(|x| x.id), Some(1));
    Ok(())
}
#[test]
fn no_power_evidence_no_low_power_rank() -> Result<(), Error> {
    let mut a = candidate(1, false, 20);
    if let Some(r) = &mut a.receipt {
        r.timing.average_power_mw = None;
    }
    let p = rank(
        &ledger()?,
        &[a],
        Request {
            profile: Profile::LowPower,
            ..request()
        },
    )?;
    assert_eq!(p.excluded, vec![(1, Exclusion::MissingPower)]);
    Ok(())
}
#[test]
fn cache_and_token_counts_must_match() -> Result<(), Error> {
    let mut a = candidate(1, false, 20);
    if let Some(r) = &mut a.receipt {
        r.cache = Cache::Warm;
    }
    let mut b = candidate(2, false, 20);
    if let Some(r) = &mut b.receipt {
        r.timing.output_tokens = 31;
    }
    let p = rank(&ledger()?, &[a, b], request())?;
    assert_eq!(
        p.excluded,
        vec![(1, Exclusion::NotComparable), (2, Exclusion::NotComparable)]
    );
    Ok(())
}
#[test]
fn topology_must_match_pool_nodes() -> Result<(), Error> {
    let mut a = candidate(1, true, 20);
    let _ = a.demands.pop();
    let p = rank(&ledger()?, &[a], request())?;
    assert_eq!(p.excluded, vec![(1, Exclusion::InvalidTopology)]);
    Ok(())
}
#[test]
fn duplicate_ids_are_rejected() -> Result<(), Error> {
    assert_eq!(
        rank(
            &ledger()?,
            &[candidate(1, true, 10), candidate(1, false, 20)],
            request()
        ),
        Err(Error::Duplicate)
    );
    Ok(())
}

#[test]
fn measured_peak_cannot_be_underreserved() -> Result<(), Error> {
    let mut a = candidate(1, false, 10);
    a.demands[0].weights = 20;
    let p = rank(&ledger()?, &[a], request())?;
    assert_eq!(p.excluded, vec![(1, Exclusion::PeakMismatch)]);
    Ok(())
}
#[test]
fn duplicate_host_ram_pools_are_rejected() {
    let p = Pool {
        id: 1,
        node: 1,
        kind: PoolKind::HostRam,
        budget: 100,
        os_reserve: 10,
        margin: 10,
    };
    assert!(matches!(
        Ledger::new(&[p, Pool { id: 2, ..p }], limits()),
        Err(Error::Duplicate)
    ));
}
#[test]
fn changed_context_requires_matching_receipt() -> Result<(), Error> {
    let mut a = candidate(1, false, 10);
    a.key.context = 8192;
    let p = rank(
        &ledger()?,
        &[a],
        Request {
            context: 8192,
            ..request()
        },
    )?;
    assert_eq!(p.excluded, vec![(1, Exclusion::ChangedEnvironment)]);
    Ok(())
}
