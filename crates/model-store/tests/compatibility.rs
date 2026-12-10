use ai_model_store::compatibility::*;
fn profile() -> Profile {
    Profile {
        manifest_sha256: [1; 32],
        runtime_sha256: [2; 32],
        context_tokens: 4096,
    }
}
fn measurement() -> Measurement {
    Measurement {
        profile: profile(),
        evidence_sha256: [3; 32],
        peak_host_bytes: 100,
        peak_device_bytes: 200,
    }
}
fn capacity() -> Capacity {
    Capacity {
        runtime_sha256: [2; 32],
        host_bytes: 100,
        device_bytes: 200,
    }
}
#[test]
fn exact_benchmark_required() {
    assert_eq!(
        assess(profile(), Some(4096), Some(measurement()), Some(capacity())),
        Fit::MeasuredFit
    );
    assert_eq!(
        assess(profile(), Some(4096), None, Some(capacity())),
        Fit::Unknown
    );
    assert_eq!(
        assess(profile(), None, Some(measurement()), Some(capacity())),
        Fit::Unknown
    );
    assert_eq!(
        assess(profile(), Some(4096), Some(measurement()), None),
        Fit::Unknown
    );
}
#[test]
fn mismatched_manifest_context_or_runtime_unknown() {
    for p in [
        Profile {
            context_tokens: 2048,
            ..profile()
        },
        Profile {
            manifest_sha256: [4; 32],
            ..profile()
        },
        Profile {
            runtime_sha256: [4; 32],
            ..profile()
        },
    ] {
        assert_eq!(
            assess(p, Some(4096), Some(measurement()), Some(capacity())),
            Fit::Unknown
        );
    }
}
#[test]
fn context_and_independent_pools_explain_incompatibility() {
    assert_eq!(
        assess(profile(), Some(2048), None, None),
        Fit::ContextExceedsManifest
    );
    assert_eq!(
        assess(
            profile(),
            Some(4096),
            Some(measurement()),
            Some(Capacity {
                host_bytes: 99,
                device_bytes: 500,
                ..capacity()
            })
        ),
        Fit::HostMemoryInsufficient
    );
    assert_eq!(
        assess(
            profile(),
            Some(4096),
            Some(measurement()),
            Some(Capacity {
                host_bytes: 500,
                device_bytes: 199,
                ..capacity()
            })
        ),
        Fit::DeviceMemoryInsufficient
    );
}
