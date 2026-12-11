use ai_runtime::accelerator::*;

fn key() -> Key {
    Key {
        node: 1,
        device_id: [1; 32],
        device: Device::IntelNpu,
        backend: Backend::OpenVinoGenAi,
        format: Format::OpenVinoIr,
        model: [2; 32],
        runtime: [3; 32],
        driver: [4; 32],
        configuration: [5; 32],
        task: Task::Embedding,
    }
}
fn cpu() -> Key {
    Key {
        device: Device::Cpu,
        device_id: [6; 32],
        ..key()
    }
}
fn arc() -> Key {
    Key {
        device: Device::IntelArc,
        device_id: [7; 32],
        ..key()
    }
}
fn observation(key: Key) -> Observation {
    Observation {
        key,
        detected: true,
        support: Support::Verified,
        observed_at: 90,
        evidence: [8; 32],
    }
}
fn receipt(key: Key) -> Receipt {
    Receipt {
        requested: key,
        effective: Some(key),
        workload: [9; 32],
        quality: Some(Quality {
            policy: [17; 32],
            evidence: [10; 32],
            accepted: true,
        }),
        outcome: Outcome::Completed,
        cleanup_confirmed: true,
        observed_at: 90,
        elapsed_ns: 100,
        cache: CacheState::Cold,
        shared_peak_bytes: Some(50),
    }
}
fn failed() -> Receipt {
    Receipt {
        outcome: Outcome::Timeout,
        ..receipt(key())
    }
}

#[test]
fn exact_positive_evidence() {
    assert_eq!(eligible(key(), observation(key()), 100, 10), Ok(()));
}
#[test]
fn scope_not_support_table() {
    let k = Key {
        backend: Backend::OpenVinoGguf,
        format: Format::Gguf,
        ..key()
    };
    assert_eq!(
        eligible(
            k,
            Observation {
                support: Support::Unknown,
                ..observation(k)
            },
            100,
            10
        ),
        Err(Error::Unverified)
    );
    let invalid = Key {
        backend: Backend::LlamaVulkan,
        ..k
    };
    assert_eq!(invalid.validate(), Err(Error::UnsupportedRoute));
    assert_eq!(
        Key {
            backend: Backend::OpenVinoGenAi,
            ..k
        }
        .validate(),
        Err(Error::UnsupportedRoute)
    );
}
#[test]
fn unknown_rejected_and_undetected() {
    for (support, error) in [
        (Support::Unknown, Error::Unverified),
        (Support::Rejected, Error::Unsupported),
    ] {
        assert_eq!(
            eligible(
                key(),
                Observation {
                    support,
                    ..observation(key())
                },
                100,
                10
            ),
            Err(error)
        );
    }
    assert_eq!(
        eligible(
            key(),
            Observation {
                detected: false,
                ..observation(key())
            },
            100,
            10
        ),
        Err(Error::Undetected)
    );
}
#[test]
fn exact_driver_model_and_task_binding() {
    for k in [
        Key {
            driver: [11; 32],
            ..key()
        },
        Key {
            model: [11; 32],
            ..key()
        },
        Key {
            task: Task::Reranking,
            ..key()
        },
    ] {
        assert_eq!(
            eligible(k, observation(key()), 100, 10),
            Err(Error::KeyMismatch)
        );
    }
}
#[test]
fn stale_future_and_missing_evidence() {
    assert_eq!(
        eligible(key(), observation(key()), 101, 10),
        Err(Error::Stale)
    );
    assert_eq!(
        eligible(key(), observation(key()), 89, 10),
        Err(Error::Stale)
    );
    assert_eq!(
        eligible(key(), observation(key()), 90, 0),
        Err(Error::Stale)
    );
    assert_eq!(
        eligible(
            key(),
            Observation {
                evidence: [0; 32],
                ..observation(key())
            },
            100,
            10
        ),
        Err(Error::Unverified)
    );
}
#[test]
fn invalid_identity() {
    assert_eq!(Key { node: 0, ..key() }.validate(), Err(Error::InvalidKey));
    assert_eq!(
        Key {
            device_id: [0; 32],
            ..key()
        }
        .validate(),
        Err(Error::InvalidKey)
    );
}
#[test]
fn actual_npu_not_cpu_or_unknown() {
    assert_eq!(completed(receipt(key()), 100, 10), Ok(()));
    assert_eq!(
        completed(
            Receipt {
                effective: Some(cpu()),
                ..receipt(key())
            },
            100,
            10
        ),
        Err(Error::DeviceMismatch)
    );
    assert_eq!(
        completed(
            Receipt {
                effective: None,
                ..receipt(key())
            },
            100,
            10
        ),
        Err(Error::DeviceMismatch)
    );
}
#[test]
fn failed_or_no_quality_or_cleanup() {
    assert_eq!(completed(failed(), 100, 10), Err(Error::Failed));
    assert_eq!(
        completed(
            Receipt {
                quality: None,
                ..receipt(key())
            },
            100,
            10
        ),
        Err(Error::Quality)
    );
    assert_eq!(
        completed(
            Receipt {
                cleanup_confirmed: false,
                ..receipt(key())
            },
            100,
            10
        ),
        Err(Error::Cleanup)
    );
}
#[test]
fn fallback_explicit_and_evidenced() {
    assert_eq!(
        fallback(failed(), Some(cpu()), observation(cpu()), 100, 10),
        Ok(cpu())
    );
    assert_eq!(
        fallback(failed(), Some(arc()), observation(arc()), 100, 10),
        Ok(arc())
    );
    assert_eq!(
        fallback(failed(), None, observation(cpu()), 100, 10),
        Err(Error::FallbackNotAllowed)
    );
    assert_eq!(
        fallback(failed(), Some(cpu()), observation(arc()), 100, 10),
        Err(Error::KeyMismatch)
    );
}
#[test]
fn fallback_no_cancel_success_or_unreleased() {
    for outcome in [Outcome::Cancelled, Outcome::Completed] {
        assert_eq!(
            fallback(
                Receipt {
                    outcome,
                    ..failed()
                },
                Some(cpu()),
                observation(cpu()),
                100,
                10
            ),
            Err(Error::FallbackNotAllowed)
        );
    }
    assert_eq!(
        fallback(
            Receipt {
                cleanup_confirmed: false,
                ..failed()
            },
            Some(cpu()),
            observation(cpu()),
            100,
            10
        ),
        Err(Error::Cleanup)
    );
}
#[test]
fn fallback_no_model_config_node_switch() {
    for target in [
        Key {
            model: [12; 32],
            ..cpu()
        },
        Key {
            configuration: [12; 32],
            ..cpu()
        },
        Key { node: 2, ..cpu() },
        Key {
            task: Task::Classification,
            ..cpu()
        },
        key(),
    ] {
        assert_eq!(
            fallback(failed(), Some(target), observation(target), 100, 10),
            Err(Error::FallbackNotAllowed)
        );
    }
}
#[test]
fn comparisons_require_same_work_and_cache() {
    let a = receipt(key());
    let b = Receipt {
        elapsed_ns: 200,
        ..receipt(cpu())
    };
    assert_eq!(comparable(a, b, 100, 10), Ok((100, 200)));
    assert_eq!(
        comparable(
            a,
            Receipt {
                cache: CacheState::Warm,
                ..b
            },
            100,
            10
        ),
        Err(Error::Incomparable)
    );
    assert_eq!(
        comparable(
            a,
            Receipt {
                workload: [13; 32],
                ..b
            },
            100,
            10
        ),
        Err(Error::Incomparable)
    );
    assert_eq!(comparable(a, a, 100, 10), Err(Error::Incomparable));
}
#[test]
fn comparison_does_not_count_silent_fallback() {
    assert_eq!(
        comparable(
            receipt(key()),
            Receipt {
                effective: Some(arc()),
                ..receipt(cpu())
            },
            100,
            10
        ),
        Err(Error::DeviceMismatch)
    );
}
#[test]
fn compile_cache_exact_identity() {
    let k = CompileCacheKey {
        target: key(),
        compiler: [14; 32],
        options: [15; 32],
    };
    assert!(cache_matches(k, k));
    assert!(!cache_matches(
        k,
        CompileCacheKey {
            target: Key {
                driver: [16; 32],
                ..key()
            },
            ..k
        }
    ));
    assert!(!cache_matches(k, CompileCacheKey { target: arc(), ..k }));
    assert!(!cache_matches(
        k,
        CompileCacheKey {
            options: [16; 32],
            ..k
        }
    ));
    let missing = CompileCacheKey {
        compiler: [0; 32],
        ..k
    };
    assert!(!cache_matches(missing, missing));
}
#[test]
fn shared_ram_single_budget_and_fail_closed() {
    let b = SharedBudget {
        budget_bytes: 100,
        reserve_bytes: 20,
        margin_bytes: 10,
        active: false,
    };
    assert_eq!(serial_memory_check(b, Some(70)), Ok(()));
    assert_eq!(
        serial_memory_check(b, Some(71)),
        Err(Error::InsufficientMemory)
    );
    assert_eq!(serial_memory_check(b, None), Err(Error::MissingMemory));
    assert_eq!(serial_memory_check(b, Some(0)), Err(Error::MissingMemory));
    assert_eq!(
        serial_memory_check(
            SharedBudget {
                reserve_bytes: u64::MAX,
                ..b
            },
            Some(1)
        ),
        Err(Error::InsufficientMemory)
    );
    assert_eq!(
        serial_memory_check(SharedBudget { active: true, ..b }, Some(1)),
        Err(Error::SharedResourceBusy)
    );
}

#[test]
fn quality_policy_and_result_must_match() {
    let bad = Quality {
        policy: [17; 32],
        evidence: [10; 32],
        accepted: false,
    };
    assert_eq!(
        completed(
            Receipt {
                quality: Some(bad),
                ..receipt(key())
            },
            100,
            10
        ),
        Err(Error::Quality)
    );
    let other = Quality {
        policy: [18; 32],
        accepted: true,
        ..bad
    };
    assert_eq!(
        comparable(
            receipt(key()),
            Receipt {
                quality: Some(other),
                ..receipt(cpu())
            },
            100,
            10
        ),
        Err(Error::Incomparable)
    );
}

#[test]
fn full_key_digest_changes_for_every_review_dimension() -> Result<(), Error> {
    let original = key();
    let digest = original.digest()?;
    for changed in [
        Key {
            node: 2,
            ..original
        },
        Key {
            device_id: [42; 32],
            ..original
        },
        Key {
            model: [42; 32],
            ..original
        },
        Key {
            driver: [42; 32],
            ..original
        },
        Key {
            runtime: [42; 32],
            ..original
        },
        Key {
            configuration: [42; 32],
            ..original
        },
        Key {
            task: Task::Classification,
            ..original
        },
        Key {
            device: Device::Cpu,
            ..original
        },
        Key {
            format: Format::Gguf,
            backend: Backend::OpenVinoGguf,
            ..original
        },
    ] {
        assert_ne!(changed.digest()?, digest);
    }
    assert_eq!(
        Key {
            node: 0,
            ..original
        }
        .digest(),
        Err(Error::InvalidKey)
    );
    Ok(())
}

#[test]
fn common_task_review_binds_result_timestamp_and_exact_key() -> Result<(), Error> {
    let detected = Observation {
        support: Support::Unknown,
        ..observation(key())
    };
    let review = TaskReview {
        key: key(),
        inventory_evidence: detected.evidence,
        task_evidence: [20; 32],
        observed_at: 95,
        support: Support::Verified,
    };
    let accepted = reviewed_task(detected, review, 100, 10)?;
    assert_eq!(eligible(key(), accepted, 100, 10), Ok(()));
    assert_eq!(accepted.observed_at, 90);
    let rejected = reviewed_task(
        detected,
        TaskReview {
            support: Support::Rejected,
            ..review
        },
        100,
        10,
    )?;
    assert_ne!(accepted.evidence, rejected.evidence);
    let later = reviewed_task(
        detected,
        TaskReview {
            observed_at: 96,
            ..review
        },
        100,
        10,
    )?;
    assert_ne!(accepted.evidence, later.evidence);
    assert_eq!(
        reviewed_task(
            detected,
            TaskReview {
                key: cpu(),
                ..review
            },
            100,
            10
        ),
        Err(Error::KeyMismatch)
    );
    assert_eq!(reviewed_task(detected, review, 101, 10), Err(Error::Stale));
    Ok(())
}
