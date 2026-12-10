use ai_performance::transport::*;

fn link() -> LinkTrial {
    LinkTrial {
        peer_pair: [1; 32],
        route: [2; 32],
        method: [3; 32],
        evidence: [4; 32],
        observed_at: 10,
        streams: 1,
        outbound_bps: 100,
        inbound_bps: 80,
        rtt_micros: 10,
        both_endpoints_bound: true,
    }
}
fn other_link() -> LinkTrial {
    LinkTrial {
        route: [5; 32],
        evidence: [6; 32],
        outbound_bps: 400,
        inbound_bps: 60,
        ..link()
    }
}
fn trial() -> Trial {
    Trial {
        scenario: [1; 32],
        variant: [2; 32],
        evidence: [3; 32],
        observed_at: 10,
        completed: 3,
        attempted: 3,
        elapsed_micros: 1000,
        energy_millijoules: Some(100),
        quality_passed: Some(true),
        stability_passed: Some(true),
    }
}
fn candidate() -> Trial {
    Trial {
        variant: [4; 32],
        evidence: [5; 32],
        elapsed_micros: 900,
        ..trial()
    }
}
fn policy() -> Policy {
    Policy {
        min_runs: 3,
        min_time_gain_bps: 1000,
        max_energy_increase_bps: 0,
        max_age: 20,
    }
}
#[test]
fn asymmetric_link() -> Result<(), Error> {
    let result = compare_links(link(), other_link(), 11, 20)?;
    assert_eq!(result.baseline_bottleneck_bps, 80);
    assert_eq!(result.candidate_bottleneck_bps, 60);
    Ok(())
}
#[test]
fn link_requires_both_endpoints() {
    assert_eq!(
        compare_links(
            link(),
            LinkTrial {
                both_endpoints_bound: false,
                ..other_link()
            },
            11,
            20
        ),
        Err(Error::MissingEvidence)
    );
}
#[test]
fn link_methods_and_streams_must_match() {
    for bad in [
        LinkTrial {
            streams: 4,
            ..other_link()
        },
        LinkTrial {
            method: [9; 32],
            ..other_link()
        },
        LinkTrial {
            peer_pair: [9; 32],
            ..other_link()
        },
        link(),
    ] {
        assert_eq!(
            compare_links(link(), bad, 11, 20),
            Err(Error::NotComparable)
        );
    }
}
#[test]
fn link_rejects_stale_and_future() {
    assert_eq!(
        compare_links(link(), other_link(), 31, 20),
        Err(Error::Stale)
    );
    assert_eq!(
        compare_links(link(), other_link(), 9, 20),
        Err(Error::Stale)
    );
}
#[test]
fn disabled_by_default() {
    assert_eq!(
        evaluate(trial(), candidate(), policy(), 11, false),
        Ok(Decision::KeepDisabled)
    );
}
#[test]
fn exact_gain_is_review_only() {
    assert_eq!(
        evaluate(trial(), candidate(), policy(), 11, true),
        Ok(Decision::EligibleForReview)
    );
    assert_eq!(
        evaluate(
            trial(),
            Trial {
                elapsed_micros: 901,
                ..candidate()
            },
            policy(),
            11,
            true
        ),
        Ok(Decision::RejectPerformance)
    );
}
#[test]
fn quality_and_stability_rejection() {
    for bad in [
        Trial {
            quality_passed: Some(false),
            ..candidate()
        },
        Trial {
            stability_passed: Some(false),
            ..candidate()
        },
        Trial {
            completed: 2,
            ..candidate()
        },
    ] {
        assert_eq!(
            evaluate(trial(), bad, policy(), 11, true),
            Ok(Decision::RejectQualityOrStability)
        );
    }
}
#[test]
fn missing_measurements_not_zero() {
    for bad in [
        Trial {
            energy_millijoules: None,
            ..candidate()
        },
        Trial {
            stability_passed: None,
            ..candidate()
        },
    ] {
        assert_eq!(
            evaluate(trial(), bad, policy(), 11, true),
            Err(Error::MissingEvidence)
        );
    }
}
#[test]
fn energy_regression() {
    assert_eq!(
        evaluate(
            trial(),
            Trial {
                energy_millijoules: Some(101),
                ..candidate()
            },
            policy(),
            11,
            true
        ),
        Ok(Decision::RejectEnergy)
    );
}
#[test]
fn different_scenario_and_counts() {
    for bad in [
        Trial {
            scenario: [9; 32],
            ..candidate()
        },
        Trial {
            attempted: 4,
            completed: 4,
            ..candidate()
        },
        Trial {
            evidence: trial().evidence,
            ..candidate()
        },
        trial(),
    ] {
        assert_eq!(
            evaluate(trial(), bad, policy(), 11, true),
            Err(Error::NotComparable)
        );
    }
}
#[test]
fn large_values_do_not_overflow() {
    let base = Trial {
        elapsed_micros: u64::MAX,
        energy_millijoules: Some(u64::MAX),
        ..trial()
    };
    let next = Trial {
        elapsed_micros: u64::MAX / 2,
        energy_millijoules: Some(u64::MAX),
        ..candidate()
    };
    assert_eq!(
        evaluate(base, next, policy(), 11, true),
        Ok(Decision::EligibleForReview)
    );
}
#[test]
fn credits_enforce_bytes_and_count() -> Result<(), Error> {
    let mut window = CreditWindow::new(10, 2, 8)?;
    let a = window.reserve(8)?;
    assert_eq!(window.reserve(3), Err(Error::Backpressure));
    let b = window.reserve(1)?;
    assert_eq!(window.reserve(1), Err(Error::Backpressure));
    window.release(a, true)?;
    assert_eq!(window.used_bytes(), 1);
    assert_ne!(window.reserve(8)?, a);
    assert_eq!(window.release(a, true), Err(Error::UnknownTicket));
    window.release(b, true)?;
    Ok(())
}
#[test]
fn stop_retains_credits_until_confirmation() -> Result<(), Error> {
    let mut window = CreditWindow::new(10, 1, 10)?;
    let ticket = window.reserve(10)?;
    window.stop();
    assert_eq!(window.reserve(1), Err(Error::Busy));
    assert_eq!(
        window.release(ticket, false),
        Err(Error::CleanupUnconfirmed)
    );
    assert_eq!(window.used_bytes(), 10);
    assert!(!window.drained());
    window.release(ticket, true)?;
    assert!(window.drained());
    assert_eq!(window.reserve(1), Err(Error::Busy));
    Ok(())
}
#[test]
fn chunk_limits_and_zero() -> Result<(), Error> {
    assert!(CreditWindow::new(5, 1, 6).is_err());
    let mut window = CreditWindow::new(5, 1, 4)?;
    assert_eq!(window.reserve(0), Err(Error::Invalid));
    assert_eq!(window.reserve(5), Err(Error::Invalid));
    Ok(())
}
