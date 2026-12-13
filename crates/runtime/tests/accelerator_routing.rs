#![allow(clippy::unwrap_used)]
use ai_runtime::accelerator::{self, Backend, Device, Format, Key, Observation, Support, Task};
use ai_runtime::accelerator_routing::{Candidate, Catalog, Error, PeakReview, Plan};
use ai_runtime::accelerator_session::{self, MemoryObservation, PoolCoordinator, State};

const WORK: [u8; 32] = [8; 32];
const POOL: [u8; 32] = [9; 32];

fn key(device: Device) -> Key {
    Key {
        node: 1,
        device_id: match device {
            Device::Cpu => [1; 32],
            Device::IntelArc => [2; 32],
            Device::IntelNpu => [3; 32],
        },
        device,
        backend: Backend::OpenVinoGenAi,
        format: Format::OpenVinoIr,
        model: [4; 32],
        runtime: [5; 32],
        driver: [6; 32],
        configuration: [7; 32],
        task: Task::Embedding,
    }
}

fn candidate(device: Device, at: u64) -> Candidate {
    let key = key(device);
    Candidate {
        observation: Observation {
            key,
            detected: true,
            support: Support::Verified,
            evidence: [10; 32],
            observed_at: at,
        },
        peak: Some(PeakReview {
            key,
            workload: WORK,
            pool: POOL,
            bytes: 40,
            evidence: [11; 32],
            observed_at: at,
        }),
        memory: Some(MemoryObservation {
            node: 1,
            pool: POOL,
            evidence: [12; 32],
            observed_at: at,
            budget: accelerator::SharedBudget {
                budget_bytes: 100,
                reserve_bytes: 20,
                margin_bytes: 10,
                active: false,
            },
        }),
    }
}

fn plan() -> Plan {
    Plan {
        job: 1,
        workload: WORK,
        policy: [13; 32],
        deadline: 100,
        attempt_timeout: 20,
        max_age: 10,
        primary: key(Device::IntelNpu),
        fallback: Some(key(Device::Cpu)),
    }
}

#[test]
fn explicit_primary_never_uses_available_cpu_as_substitute() {
    let mut npu = candidate(Device::IntelNpu, 10);
    npu.observation.support = Support::Unknown;
    let routes = [npu, candidate(Device::Cpu, 10)];
    let catalog = Catalog::new(&routes).unwrap();
    let statuses = catalog.inspect(WORK, 11, 10);
    assert_eq!(
        statuses[0].result,
        Err(Error::Compatibility(accelerator::Error::Unverified))
    );
    assert_eq!(statuses[1].result, Ok(()));
    let mut pool = PoolCoordinator::new(1, POOL).unwrap();
    assert_eq!(
        catalog.begin(&mut pool, 1, plan(), 11),
        Err(Error::Compatibility(accelerator::Error::Unverified))
    );
    assert_eq!(pool.state(), None);
}

#[test]
fn peak_is_bound_to_exact_task_and_workload() {
    let mut npu = candidate(Device::IntelNpu, 10);
    let mut peak = npu.peak.unwrap();
    peak.key.task = Task::Classification;
    npu.peak = Some(peak);
    let routes = [npu];
    let mut pool = PoolCoordinator::new(1, POOL).unwrap();
    let catalog = Catalog::new(&routes).unwrap();
    assert_eq!(
        catalog.begin(&mut pool, 1, plan(), 11),
        Err(Error::PeakMismatch)
    );
    peak.key = key(Device::IntelNpu);
    peak.workload = [99; 32];
    npu.peak = Some(peak);
    let routes = [npu];
    assert_eq!(
        Catalog::new(&routes).unwrap().inspect(WORK, 11, 10)[0].result,
        Err(Error::PeakMismatch)
    );
}

#[test]
fn stale_and_unknown_memory_are_distinct() {
    let mut route = candidate(Device::IntelNpu, 20);
    let mut peak = route.peak.unwrap();
    peak.observed_at = 9;
    route.peak = Some(peak);
    let routes = [route];
    assert_eq!(
        Catalog::new(&routes).unwrap().inspect(WORK, 20, 10)[0].result,
        Err(Error::StalePeak)
    );
    route.peak = candidate(Device::IntelNpu, 20).peak;
    route.memory = None;
    let routes = [route];
    assert_eq!(
        Catalog::new(&routes).unwrap().inspect(WORK, 20, 10)[0].result,
        Err(Error::MissingMemory)
    );
}

#[test]
fn duplicate_routes_and_conflicting_pool_aliases_are_rejected() {
    let route = candidate(Device::IntelNpu, 10);
    assert!(matches!(
        Catalog::new(&[route, route]),
        Err(Error::Duplicate)
    ));
    let mut other = route;
    other.observation.key.task = Task::Classification;
    other.memory.as_mut().unwrap().pool = [99; 32];
    assert!(matches!(
        Catalog::new(&[route, other]),
        Err(Error::ConflictingPool)
    ));
}

#[test]
fn admission_rechecks_budget_and_reserves_only_the_approved_route() {
    let route = candidate(Device::IntelNpu, 10);
    let mut pool = PoolCoordinator::new(1, POOL).unwrap();
    let mut busy = route;
    busy.memory.as_mut().unwrap().budget.active = true;
    let routes = [busy];
    assert_eq!(
        Catalog::new(&routes)
            .unwrap()
            .begin(&mut pool, 1, plan(), 11),
        Err(Error::Compatibility(accelerator::Error::SharedResourceBusy))
    );
    let routes = [route];
    let catalog = Catalog::new(&routes).unwrap();
    let launch = catalog.begin(&mut pool, 1, plan(), 11).unwrap();
    assert_eq!(launch.key, plan().primary);
    assert_eq!(launch.peak, 40);
    assert_eq!(pool.state(), Some(State::Starting(launch)));
    assert_eq!(
        catalog.begin(&mut pool, 2, plan(), 12),
        Err(Error::Session(accelerator_session::Error::Busy))
    );
}

#[test]
fn fallback_uses_original_approved_key_and_new_observations() {
    let primary = candidate(Device::IntelNpu, 10);
    let mut pool = PoolCoordinator::new(1, POOL).unwrap();
    let routes = [primary];
    let launch = Catalog::new(&routes)
        .unwrap()
        .begin(&mut pool, 1, plan(), 11)
        .unwrap();
    pool.started(launch.fence, launch.key, 12).unwrap();
    pool.report(
        launch.fence,
        accelerator::Receipt {
            requested: launch.key,
            effective: Some(launch.key),
            workload: WORK,
            quality: None,
            outcome: accelerator::Outcome::RuntimeFailure,
            cleanup_confirmed: true,
            observed_at: 13,
            elapsed_ns: 1,
            cache: accelerator::CacheState::Cold,
            shared_peak_bytes: None,
        },
        13,
    )
    .unwrap();
    let routes = [candidate(Device::IntelArc, 14)];
    assert_eq!(
        Catalog::new(&routes).unwrap().fallback(&mut pool, 1, 14),
        Err(Error::MissingRoute)
    );
    let routes = [candidate(Device::Cpu, 12)];
    assert_eq!(
        Catalog::new(&routes).unwrap().fallback(&mut pool, 1, 14),
        Err(Error::Session(accelerator_session::Error::Stale))
    );
    let routes = [candidate(Device::Cpu, 14)];
    let fallback = Catalog::new(&routes)
        .unwrap()
        .fallback(&mut pool, 1, 14)
        .unwrap();
    assert_eq!(fallback.key, key(Device::Cpu));
    assert_eq!(fallback.fence.attempt, 2);
}
